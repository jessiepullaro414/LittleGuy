//! stdio transport: a local server program, one JSON-RPC message per line.
//!
//! The program is started from an explicit argv (never through a shell),
//! with no console window, a small fixed environment and a fixed working
//! folder. Its stderr is logged redacted and capped. On Windows it runs in a
//! job object that kills the whole process tree when the transport is
//! dropped; elsewhere the direct child is killed.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use littleguy_core::config::McpServer;
use littleguy_core::Secret;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::{EventSink, ServerEvent};
use crate::error::McpError;
use crate::protocol::{self, Incoming};
use crate::util::redact_line;

/// Longest stdout line (one message) accepted.
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Longest stderr line logged (after redaction).
const MAX_STDERR_LINE: usize = 512;
/// Total stderr logged per process; the rest is dropped.
const MAX_STDERR_TOTAL: usize = 64 * 1024;

/// Variables copied from Little Guy's own environment; nothing else is.
const ENV_ALLOWLIST: [&str; 19] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, McpError>>>>>;

pub(crate) struct StdioTransport {
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    _child: Child,
    #[cfg(windows)]
    _job: Option<job::Job>,
    reader: JoinHandle<()>,
    stderr: JoinHandle<()>,
}

/// The environment the child gets: the allowlist, the server's `env`, and the
/// secret under `token_env`.
pub(crate) fn child_env(
    cfg: &McpServer,
    secret: Option<&Secret>,
    parent: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = ENV_ALLOWLIST
        .iter()
        .filter_map(|k| parent(k).map(|v| ((*k).to_string(), v)))
        .collect();
    for (k, v) in &cfg.env {
        env.retain(|(x, _)| !x.eq_ignore_ascii_case(k));
        env.push((k.clone(), v.clone()));
    }
    if let (Some(name), Some(s)) = (&cfg.token_env, secret) {
        env.retain(|(x, _)| !x.eq_ignore_ascii_case(name));
        env.push((name.clone(), s.expose().to_string()));
    }
    env
}

impl StdioTransport {
    /// Start the program. Must run inside the tokio runtime.
    pub(crate) fn spawn(
        cfg: &McpServer,
        secret: Option<Secret>,
        workdir: &Path,
        events: EventSink,
    ) -> Result<Self, McpError> {
        let argv = cfg
            .command
            .as_ref()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| McpError::Config("this server has no command".into()))?;
        let mut cmd = tokio::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .env_clear()
            .envs(child_env(cfg, secret.as_ref(), |k| std::env::var(k).ok()))
            .current_dir(workdir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        drop(secret);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            // The OS message names no secrets; the program path is the user's own config.
            McpError::Process(format!("{} ({})", argv[0], e.kind()))
        })?;
        #[cfg(windows)]
        let job = match child.raw_handle() {
            Some(h) => job::Job::for_process(h)
                .inspect_err(|e| tracing::warn!(server = %cfg.id, "no job object: {e}"))
                .ok(),
            None => None,
        };
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let stdin = Arc::new(tokio::sync::Mutex::new(stdin));
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let reader = tokio::spawn(read_loop(
            BufReader::new(stdout),
            stdin.clone(),
            pending.clone(),
            closed.clone(),
            events,
            cfg.id.clone(),
        ));
        let stderr = tokio::spawn(stderr_loop(BufReader::new(stderr), cfg.id.clone()));
        tracing::info!(server = %cfg.id, "MCP server process started");
        Ok(Self {
            stdin,
            pending,
            closed,
            _child: child,
            #[cfg(windows)]
            _job: job,
            reader,
            stderr,
        })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn write(&self, msg: &Value) -> Result<(), McpError> {
        if self.is_closed() {
            return Err(McpError::Connect("the server program has stopped".into()));
        }
        let mut line = msg.to_string();
        line.push('\n');
        let mut w = self.stdin.lock().await;
        w.write_all(line.as_bytes())
            .await
            .map_err(|_| McpError::Connect("the server program has stopped".into()))?;
        w.flush()
            .await
            .map_err(|_| McpError::Connect("the server program has stopped".into()))
    }

    pub(crate) async fn notify(&self, msg: Value) -> Result<(), McpError> {
        self.write(&msg).await
    }

    pub(crate) async fn request(&self, id: u64, msg: Value) -> Result<Value, McpError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        // Remove the entry if this future is dropped (timeout, Stop).
        struct Guard<'a>(&'a Pending, u64);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap().remove(&self.1);
            }
        }
        let _guard = Guard(&self.pending, id);
        self.write(&msg).await?;
        match rx.await {
            Ok(r) => r,
            Err(_) => Err(McpError::Ambiguous),
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        self.reader.abort();
        self.stderr.abort();
        // `_child` (kill_on_drop) and `_job` (kill on close) end the process tree.
    }
}

/// Read one line of at most `max` bytes (without the newline). `Ok(None)` at
/// end of input.
async fn read_line_capped<R: AsyncBufRead + Unpin>(
    r: &mut R,
    max: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let buf = r.fill_buf().await?;
        if buf.is_empty() {
            return Ok(if line.is_empty() { None } else { Some(line) });
        }
        if let Some(i) = buf.iter().position(|b| *b == b'\n') {
            line.extend_from_slice(&buf[..i]);
            r.consume(i + 1);
            return Ok(Some(line));
        }
        let n = buf.len();
        line.extend_from_slice(buf);
        r.consume(n);
        if line.len() > max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "line too long",
            ));
        }
    }
}

async fn read_loop<R: AsyncBufRead + Unpin>(
    mut out: R,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    events: EventSink,
    server: String,
) {
    loop {
        let line = match read_line_capped(&mut out, MAX_LINE_BYTES).await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!(server = %server, "MCP server output unreadable: {}", e.kind());
                break;
            }
        };
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let Ok(msgs) = protocol::parse_incoming(text) else {
            tracing::debug!(server = %server, "MCP server wrote a non-JSON line to stdout");
            continue;
        };
        for m in msgs {
            match m {
                Incoming::Response { id, result } => {
                    let Some(id) = id
                        .as_u64()
                        .or_else(|| id.as_str().and_then(|s| s.parse().ok()))
                    else {
                        continue;
                    };
                    if let Some(tx) = pending.lock().unwrap().remove(&id) {
                        let _ = tx.send(result);
                    }
                }
                Incoming::Notification { method } => {
                    if method == "notifications/tools/list_changed" {
                        events(ServerEvent::ToolsChanged);
                    }
                }
                Incoming::Request { id, method } => {
                    let mut line = protocol::answer_server_request(&id, &method).to_string();
                    line.push('\n');
                    let mut w = stdin.lock().await;
                    let _ = w.write_all(line.as_bytes()).await;
                    let _ = w.flush().await;
                }
            }
        }
    }
    closed.store(true, Ordering::SeqCst);
    // Whatever was in flight may or may not have run.
    for (_, tx) in pending.lock().unwrap().drain() {
        let _ = tx.send(Err(McpError::Ambiguous));
    }
    tracing::info!(server = %server, "MCP server process ended");
    events(ServerEvent::Closed);
}

async fn stderr_loop<R: AsyncBufRead + Unpin>(mut err: R, server: String) {
    let mut logged = 0usize;
    let mut warned = false;
    loop {
        let line = match read_line_capped(&mut err, 64 * 1024).await {
            Ok(Some(l)) => l,
            _ => break,
        };
        if logged >= MAX_STDERR_TOTAL {
            if !warned {
                tracing::debug!(server = %server, "further MCP server stderr not logged");
                warned = true;
            }
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let safe = redact_line(&text, MAX_STDERR_LINE);
        if safe.is_empty() {
            continue;
        }
        logged += safe.len();
        tracing::debug!(server = %server, "stderr: {safe}");
    }
}

#[cfg(windows)]
mod job {
    //! A job object that kills every process in it when its handle closes.

    use std::os::windows::io::RawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub(crate) struct Job(HANDLE);

    // SAFETY: a job handle is a kernel handle, usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub(crate) fn for_process(process: RawHandle) -> windows::core::Result<Job> {
            // SAFETY: plain Win32 calls on handles we own; `info` outlives the call.
            unsafe {
                let h = CreateJobObjectW(None, windows::core::PCWSTR::null())?;
                let job = Job(h);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )?;
                AssignProcessToJobObject(job.0, HANDLE(process))?;
                Ok(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: we own the handle; closing it kills the job's processes.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_is_an_allowlist_plus_config() {
        let mut cfg = McpServer {
            id: "x".into(),
            transport: littleguy_core::config::McpTransport::Stdio,
            command: Some(vec!["x.exe".into()]),
            credential_ref: Some("LittleGuy/mcp/x".into()),
            token_env: Some("X_TOKEN".into()),
            ..Default::default()
        };
        cfg.env.insert("X_MODE".into(), "read".into());
        let parent = |k: &str| match k {
            "PATH" => Some("C:\\Windows".to_string()),
            "SECRET_FROM_PARENT" => Some("no".to_string()),
            _ => None,
        };
        let secret = Secret::new("tok");
        let env = child_env(&cfg, Some(&secret), parent);
        let get = |k: &str| env.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str());
        assert_eq!(get("PATH"), Some("C:\\Windows"));
        assert_eq!(get("X_MODE"), Some("read"));
        assert_eq!(get("X_TOKEN"), Some("tok"));
        assert_eq!(get("SECRET_FROM_PARENT"), None);
        assert_eq!(env.len(), 3);
    }

    #[tokio::test]
    async fn line_reader_caps_length() {
        let data: &[u8] = b"short\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n";
        let mut r = BufReader::with_capacity(4, data);
        assert_eq!(
            read_line_capped(&mut r, 10).await.unwrap().unwrap(),
            b"short"
        );
        assert!(read_line_capped(&mut r, 10).await.is_err());
    }
}
