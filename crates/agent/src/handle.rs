//! Blocking-friendly facade for the Win32 UI thread.
//!
//! The UI never touches async: it calls [`AgentHandle::send_chat`] /
//! [`AgentHandle::cancel`] and drains [`AgentHandle::try_recv`].
//!
//! # Wake contract
//! `wake` runs on a background thread whenever the event queue goes from empty
//! to non-empty. The UI must respond by calling `try_recv` until it returns
//! `None`; events queued while it drains do not need another wake. (This keeps a
//! fast model from flooding the Win32 message queue with posts.)
//!
//! # Back-pressure
//! The queue holds at most [`QUEUE_CAP`] events. Adjacent `Text` (or adjacent
//! `Reasoning`) deltas of one job that the UI has not drained are merged into
//! one, so a fast model costs memory only in text, not in events. If the queue
//! is full of unmergeable events the producing task waits for the UI.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use littleguy_core::config::ModelProfile;
use littleguy_core::Secret;
use tokio_util::sync::CancellationToken;

use crate::budget::{ChatMessage, Request};
use crate::client::{Client, ConnectionReport};
use crate::error::AgentError;
use crate::runner;
use crate::sse::Delta;
use crate::tools::{ToolExecutor, DEFAULT_MAX_TOOL_RESULT_BYTES, DEFAULT_MAX_TOOL_STEPS};

pub const QUEUE_CAP: usize = 256;
pub const MAX_CONCURRENT_JOBS: usize = 8;
/// Stop merging into one text event beyond this size so one event stays bounded.
const MAX_MERGED_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobId(pub u64);

/// Everything a chat needs. The key is loaded by the caller from Credential Manager.
pub struct ChatJob {
    pub profile: ModelProfile,
    pub key: Option<Secret>,
    pub request: Request,
    /// Tools the model may call. Offered only if `profile.supports_tools`.
    pub tools: Option<Arc<dyn ToolExecutor>>,
    /// Most tool rounds one job may run (default 6); 0 turns tools off.
    pub max_tool_steps: u32,
    /// Cap on one tool result's content sent to the model (default 8 KB).
    pub max_tool_result_bytes: usize,
}

impl ChatJob {
    /// A job without tools; add them with [`ChatJob::with_tools`].
    pub fn new(profile: ModelProfile, key: Option<Secret>, request: Request) -> Self {
        Self {
            profile,
            key,
            request,
            tools: None,
            max_tool_steps: DEFAULT_MAX_TOOL_STEPS,
            max_tool_result_bytes: DEFAULT_MAX_TOOL_RESULT_BYTES,
        }
    }

    pub fn with_tools(mut self, tools: Arc<dyn ToolExecutor>) -> Self {
        self.tools = Some(tools);
        self
    }

    pub fn with_max_tool_steps(mut self, n: u32) -> Self {
        self.max_tool_steps = n;
        self
    }

    pub fn with_max_tool_result_bytes(mut self, n: usize) -> Self {
        self.max_tool_result_bytes = n;
        self
    }
}

#[derive(Debug)]
pub enum AgentEvent {
    Delta {
        job: JobId,
        delta: Delta,
    },
    /// A tool call is about to run ("Looking up tasks...").
    ToolStarted {
        job: JobId,
        name: String,
    },
    /// A tool call ended. `user_note` is one line for the UI.
    ToolFinished {
        job: JobId,
        name: String,
        user_note: Option<String>,
        is_error: bool,
    },
    /// The messages this job added after the request's own, for the app to
    /// persist: assistant tool-call messages, tool results and the final answer.
    /// Sent once, just before `Finished`, only for a job that succeeded.
    Transcript {
        job: JobId,
        messages: Vec<ChatMessage>,
        /// The job stopped at `max_tool_steps`; the last message says so.
        step_limit_reached: bool,
    },
    /// The job ended successfully (after `Delta::Done`). Always the last event
    /// of a job.
    Finished {
        job: JobId,
    },
    Failed {
        job: JobId,
        error: AgentError,
    },
    ConnectionTested {
        job: JobId,
        result: Result<ConnectionReport, AgentError>,
    },
    /// The answer to [`AgentHandle::send_summary`]: the summary text (thinking
    /// text excluded).
    Summary {
        job: JobId,
        result: Result<String, AgentError>,
    },
}

struct Queue {
    items: Mutex<VecDeque<AgentEvent>>,
    space: Condvar,
}

struct Shared {
    queue: Queue,
    jobs: Mutex<HashMap<JobId, CancellationToken>>,
    wake: Mutex<Box<dyn Fn() + Send>>,
    closed: Mutex<bool>,
}

impl Shared {
    /// Queue an event (merging text), waiting for room if the UI is behind.
    fn push(&self, ev: AgentEvent) {
        let was_empty;
        {
            let mut q = self.queue.items.lock().unwrap();
            loop {
                if *self.closed.lock().unwrap() {
                    return;
                }
                if try_merge(q.back_mut(), &ev) {
                    return; // a wake for the earlier event is already pending
                }
                if q.len() < QUEUE_CAP {
                    break;
                }
                let (g, _) = self
                    .queue
                    .space
                    .wait_timeout(q, std::time::Duration::from_millis(50))
                    .unwrap();
                q = g;
            }
            was_empty = q.is_empty();
            q.push_back(ev);
        }
        if was_empty {
            (self.wake.lock().unwrap())();
        }
    }
}

fn try_merge(back: Option<&mut AgentEvent>, ev: &AgentEvent) -> bool {
    let (Some(AgentEvent::Delta { job: bj, delta: bd }), AgentEvent::Delta { job, delta }) =
        (back, ev)
    else {
        return false;
    };
    if bj != job {
        return false;
    }
    match (bd, delta) {
        (Delta::Text(a), Delta::Text(b)) | (Delta::Reasoning(a), Delta::Reasoning(b))
            if a.len() + b.len() <= MAX_MERGED_BYTES =>
        {
            a.push_str(b);
            true
        }
        _ => false,
    }
}

pub struct AgentHandle {
    shared: Arc<Shared>,
    rt: Option<tokio::runtime::Handle>,
    stop: CancellationToken,
    thread: Option<JoinHandle<()>>,
    next: std::sync::atomic::AtomicU64,
}

impl AgentHandle {
    /// Start the background runtime thread. `wake` is called from that thread
    /// (see the module docs for when).
    pub fn spawn(wake: impl Fn() + Send + 'static) -> AgentHandle {
        let shared = Arc::new(Shared {
            queue: Queue {
                items: Mutex::new(VecDeque::new()),
                space: Condvar::new(),
            },
            jobs: Mutex::new(HashMap::new()),
            wake: Mutex::new(Box::new(wake)),
            closed: Mutex::new(false),
        });
        let stop = CancellationToken::new();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new()
            .name("littleguy-agent".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                let _ = tx.send(rt.handle().clone());
                rt.block_on(stop2.cancelled());
                // Dropping the runtime drops every in-flight request.
            })
            .expect("agent thread");
        let rt = rx.recv().expect("runtime handle");
        AgentHandle {
            shared,
            rt: Some(rt),
            stop,
            thread: Some(thread),
            next: std::sync::atomic::AtomicU64::new(1),
        }
    }

    fn new_job(&self) -> Result<(JobId, CancellationToken), JobId> {
        let id = JobId(self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let mut jobs = self.shared.jobs.lock().unwrap();
        if jobs.len() >= MAX_CONCURRENT_JOBS {
            return Err(id);
        }
        let tok = CancellationToken::new();
        jobs.insert(id, tok.clone());
        Ok((id, tok))
    }

    fn refuse(&self, id: JobId) {
        self.shared.push(AgentEvent::Failed {
            job: id,
            error: AgentError::Busy,
        });
    }

    /// Start a chat. Events for it arrive through `try_recv`, ending with
    /// `Finished` or `Failed` (including `Failed(Cancelled)` after `cancel`).
    pub fn send_chat(&self, job: ChatJob) -> JobId {
        let (id, tok) = match self.new_job() {
            Ok(x) => x,
            Err(id) => {
                self.refuse(id);
                return id;
            }
        };
        let shared = self.shared.clone();
        self.rt.as_ref().unwrap().spawn(async move {
            let sh = shared.clone();
            let emit = move |ev: AgentEvent| sh.push(ev);
            let result = async {
                let client = Client::new(&job.profile, job.key)?;
                runner::run(
                    &client,
                    runner::Params {
                        profile: job.profile,
                        request: job.request,
                        tools: job.tools,
                        max_tool_steps: job.max_tool_steps,
                        max_tool_result_bytes: job.max_tool_result_bytes,
                    },
                    id,
                    &tok,
                    &emit,
                )
                .await
            }
            .await;
            shared.jobs.lock().unwrap().remove(&id);
            match result {
                Ok(o) => {
                    shared.push(AgentEvent::Transcript {
                        job: id,
                        messages: o.transcript,
                        step_limit_reached: o.step_limit_reached,
                    });
                    shared.push(AgentEvent::Finished { job: id });
                }
                Err(error) => shared.push(AgentEvent::Failed { job: id, error }),
            }
        });
        id
    }

    /// Ask the model for a summary (see `build_summary_request`); the answer
    /// arrives as `Summary`. Only the answer text is kept, never thinking text.
    pub fn send_summary(
        &self,
        profile: ModelProfile,
        key: Option<Secret>,
        request: Request,
    ) -> JobId {
        let (id, tok) = match self.new_job() {
            Ok(x) => x,
            Err(id) => {
                self.refuse(id);
                return id;
            }
        };
        let shared = self.shared.clone();
        self.rt.as_ref().unwrap().spawn(async move {
            let result = async {
                let client = Client::new(&profile, key)?;
                let mut text = String::new();
                let mut sink = |d: Delta| {
                    if let Delta::Text(t) = d {
                        text.push_str(&t);
                    }
                };
                client.chat(&request, &tok, &mut sink).await?;
                let text = text.trim().to_string();
                if text.is_empty() {
                    Err(AgentError::Protocol(
                        "the model sent no summary text".into(),
                    ))
                } else {
                    Ok(text)
                }
            }
            .await;
            shared.jobs.lock().unwrap().remove(&id);
            shared.push(AgentEvent::Summary { job: id, result });
        });
        id
    }

    /// Run the connection test; the answer arrives as `ConnectionTested`.
    pub fn send_test_connection(&self, profile: ModelProfile, key: Option<Secret>) -> JobId {
        let (id, tok) = match self.new_job() {
            Ok(x) => x,
            Err(id) => {
                self.refuse(id);
                return id;
            }
        };
        let shared = self.shared.clone();
        self.rt.as_ref().unwrap().spawn(async move {
            let result = match Client::new(&profile, key) {
                Ok(c) => c.test_connection(&profile, &tok).await,
                Err(e) => Err(e),
            };
            shared.jobs.lock().unwrap().remove(&id);
            shared.push(AgentEvent::ConnectionTested { job: id, result });
        });
        id
    }

    /// The worker's tokio runtime, for other async parts of the app (MCP
    /// connections) that should share its thread instead of starting their
    /// own. Tasks spawned on it are dropped when this handle is dropped. Its
    /// I/O is driven by the worker thread, so never block that thread; from
    /// any other thread, spawn and wait on a channel.
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.rt.clone().expect("runtime is present until drop")
    }

    /// Cancel a running job. Harmless for an unknown or finished id.
    pub fn cancel(&self, id: JobId) {
        if let Some(t) = self.shared.jobs.lock().unwrap().get(&id) {
            t.cancel();
        }
    }

    /// Next queued event, if any. Never blocks.
    pub fn try_recv(&self) -> Option<AgentEvent> {
        let ev = self.shared.queue.items.lock().unwrap().pop_front();
        if ev.is_some() {
            self.shared.queue.space.notify_all();
        }
        ev
    }
}

impl Drop for AgentHandle {
    fn drop(&mut self) {
        *self.shared.closed.lock().unwrap() = true;
        for t in self.shared.jobs.lock().unwrap().values() {
            t.cancel();
        }
        self.stop.cancel();
        self.shared.queue.space.notify_all();
        self.rt = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
