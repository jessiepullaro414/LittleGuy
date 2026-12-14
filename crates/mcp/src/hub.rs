//! [`McpHub`]: every configured server, its connection and status, sign-in,
//! and the tool list the executor offers.
//!
//! Connections are made on demand ([`McpHub::warm`], a call, the Test
//! button), never on a timer: an idle hub costs nothing but memory. A
//! connection that fails is retried a few times with backoff, then left
//! alone for a cooldown that grows with each failure; the next use after the
//! cooldown tries again. Tool calls are never retried, except after the
//! server said the session was unknown (it never saw the call).
//!
//! All network work runs on one tokio runtime handed in by the app (the
//! agent worker's, see `AgentHandle::runtime`).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use littleguy_core::config::{McpServer, McpTransport};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::auth::{self, vault::SecretVault, AuthStatus, SignIn};
use crate::client::McpClient;
use crate::error::McpError;
use crate::names;
use crate::policy::{self, ToolClass};
use crate::protocol::Tool;
use crate::transport::http::HttpTransport;
use crate::transport::stdio::StdioTransport;
use crate::transport::{EventSink, ServerEvent, Transport};

/// Timeouts and retry pacing. The defaults suit the app; tests shorten them.
#[derive(Debug, Clone)]
pub struct HubOptions {
    /// TCP/TLS connect timeout for HTTP servers.
    pub connect_timeout: Duration,
    /// Handshake, tool list and ping.
    pub request_timeout: Duration,
    /// One `tools/call`.
    pub call_timeout: Duration,
    /// Connection attempts per use (with backoff between them).
    pub connect_attempts: u32,
    /// First backoff step; doubles each attempt and each failed use.
    pub backoff_base: Duration,
    /// Longest cooldown after repeated failures.
    pub backoff_max: Duration,
    /// How long a browser sign-in may take.
    pub sign_in_timeout: Duration,
    /// Working folder for stdio servers.
    pub stdio_workdir: PathBuf,
}

impl Default for HubOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            call_timeout: Duration::from_secs(120),
            connect_attempts: 3,
            backoff_base: Duration::from_millis(500),
            backoff_max: Duration::from_secs(300),
            sign_in_timeout: Duration::from_secs(300),
            stdio_workdir: std::env::temp_dir(),
        }
    }
}

/// A server's state, for its settings card and the tool list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStatus {
    /// Turned off in Settings.
    Disabled,
    /// On, not connected yet (connects when first needed).
    Idle,
    Connecting,
    /// Connected; `tools` is how many tools it offers (after `deny_tools`).
    Ready {
        tools: usize,
    },
    /// The server wants a sign-in (or the stored one was refused).
    NeedsSignIn,
    /// The last attempt failed; the message is safe to show.
    Error(String),
}

impl ServerStatus {
    /// A short label for a settings card.
    pub fn label(&self) -> String {
        match self {
            ServerStatus::Disabled => "Off".into(),
            ServerStatus::Idle => "Not connected".into(),
            ServerStatus::Connecting => "Connecting...".into(),
            ServerStatus::Ready { tools: 1 } => "Connected, 1 tool".into(),
            ServerStatus::Ready { tools } => format!("Connected, {tools} tools"),
            ServerStatus::NeedsSignIn => "Sign in needed".into(),
            ServerStatus::Error(e) => format!("Error: {e}"),
        }
    }
}

/// What the Test button reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestReport {
    pub server_name: String,
    pub server_version: String,
    pub protocol_version: String,
    /// Model-facing names of the tools offered.
    pub tools: Vec<String>,
    pub elapsed_ms: u64,
}

/// One remote tool as the executor offers it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteTool {
    pub server_id: String,
    /// `server__tool`, unique and valid for the model.
    pub model_name: String,
    pub tool: Tool,
    pub class: ToolClass,
}

/// Progress of [`McpHub::start_sign_in`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInEvent {
    /// Open this URL in the default browser (ShellExecute).
    OpenBrowser { url: String },
    /// Done: tokens stored (`Ok`) or why not.
    Finished(Result<(), McpError>),
}

struct Conn {
    client: McpClient,
    tools: Mutex<Arc<Vec<RemoteTool>>>,
}

struct Slot {
    cfg: McpServer,
    status: ServerStatus,
    conn: Option<Arc<Conn>>,
    /// Bumped whenever the connection is replaced or the config changes, so
    /// late events from an old connection are ignored.
    gen: u64,
    lock: Arc<tokio::sync::Mutex<()>>,
    failures: u32,
    retry_at: Option<Instant>,
    last_error: Option<McpError>,
}

impl Slot {
    fn new(cfg: McpServer) -> Slot {
        let status = if cfg.enabled {
            ServerStatus::Idle
        } else {
            ServerStatus::Disabled
        };
        Slot {
            cfg,
            status,
            conn: None,
            gen: 0,
            lock: Arc::new(tokio::sync::Mutex::new(())),
            failures: 0,
            retry_at: None,
            last_error: None,
        }
    }
}

type OnChange = Arc<dyn Fn() + Send + Sync>;

struct Inner {
    rt: tokio::runtime::Handle,
    opts: HubOptions,
    vault: Arc<dyn SecretVault>,
    slots: Mutex<BTreeMap<String, Slot>>,
    on_change: Mutex<Option<OnChange>>,
    gens: AtomicU64,
    /// `opts.call_timeout`, changeable while running (Settings).
    call_ms: AtomicU64,
}

/// All MCP servers of the app. Cheap to clone (shared state).
#[derive(Clone)]
pub struct McpHub {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for McpHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHub").finish_non_exhaustive()
    }
}

/// Why a model-facing tool name cannot be called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolveError {
    Unknown,
    Denied(String),
    Unavailable(McpError),
}

impl McpHub {
    /// A hub using Windows Credential Manager for tokens.
    pub fn new(rt: tokio::runtime::Handle, servers: Vec<McpServer>, opts: HubOptions) -> McpHub {
        Self::with_vault(rt, servers, opts, Arc::new(auth::vault::CredentialManager))
    }

    /// A hub with another secret store (tests use `MemoryVault`).
    pub fn with_vault(
        rt: tokio::runtime::Handle,
        servers: Vec<McpServer>,
        opts: HubOptions,
        vault: Arc<dyn SecretVault>,
    ) -> McpHub {
        let slots = servers
            .into_iter()
            .map(|s| (s.id.clone(), Slot::new(s)))
            .collect();
        McpHub {
            inner: Arc::new(Inner {
                rt,
                call_ms: AtomicU64::new(opts.call_timeout.as_millis() as u64),
                opts,
                vault,
                slots: Mutex::new(slots),
                on_change: Mutex::new(None),
                gens: AtomicU64::new(1),
            }),
        }
    }

    /// How long one `tools/call` may run from now on (calls already running
    /// keep theirs).
    pub fn set_call_timeout(&self, d: Duration) {
        let ms = (d.as_millis() as u64).max(1);
        self.inner.call_ms.store(ms, Ordering::Relaxed);
    }

    /// Called (from any thread) whenever a status or tool list changes. The
    /// app posts a message to its UI thread and reads [`McpHub::statuses`].
    pub fn set_on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.inner.on_change.lock().unwrap() = Some(Arc::new(f));
    }

    fn call_timeout(&self) -> Duration {
        Duration::from_millis(self.inner.call_ms.load(Ordering::Relaxed))
    }

    fn notify(&self) {
        let f = self.inner.on_change.lock().unwrap().clone();
        if let Some(f) = f {
            f();
        }
    }

    /// The runtime the hub runs on.
    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.inner.rt
    }

    /// Replace the server list (after Settings were saved). Servers whose
    /// entry changed are disconnected and reconnect on next use; removed
    /// ones are dropped (their stored sign-in stays until
    /// [`McpHub::forget_server`]).
    pub fn update_servers(&self, servers: Vec<McpServer>) {
        {
            let mut slots = self.inner.slots.lock().unwrap();
            slots.retain(|id, _| servers.iter().any(|s| &s.id == id));
            for s in servers {
                match slots.get_mut(&s.id) {
                    Some(slot) if slot.cfg == s => {}
                    Some(slot) => {
                        *slot = Slot::new(s);
                        slot.gen = self.inner.gens.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        slots.insert(s.id.clone(), Slot::new(s));
                    }
                }
            }
        }
        self.notify();
    }

    /// Every server's status, in id order.
    pub fn statuses(&self) -> Vec<(String, ServerStatus)> {
        self.inner
            .slots
            .lock()
            .unwrap()
            .iter()
            .map(|(id, s)| (id.clone(), s.status.clone()))
            .collect()
    }

    pub fn status(&self, id: &str) -> Option<ServerStatus> {
        self.inner
            .slots
            .lock()
            .unwrap()
            .get(id)
            .map(|s| s.status.clone())
    }

    /// The server's config entry, if any.
    pub fn config(&self, id: &str) -> Option<McpServer> {
        self.inner
            .slots
            .lock()
            .unwrap()
            .get(id)
            .map(|s| s.cfg.clone())
    }

    /// Sign-in state for the settings card. Reads Credential Manager.
    pub fn auth_status(&self, id: &str) -> Result<AuthStatus, McpError> {
        let cfg = self
            .config(id)
            .ok_or_else(|| McpError::UnknownServer(id.into()))?;
        auth::auth_status(&cfg, self.inner.vault.as_ref())
    }

    /// Start connecting, in the background, every server that is on, bound
    /// to `workspace_id` and not connected, waiting or needing sign-in. Call
    /// at start and on a workspace switch so the tools are ready for the
    /// first message. Never blocks.
    pub fn warm(&self, workspace_id: &str) {
        let now = Instant::now();
        let ids: Vec<String> = self
            .inner
            .slots
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| {
                s.cfg.allowed_in(workspace_id)
                    && s.conn.is_none()
                    && matches!(s.status, ServerStatus::Idle | ServerStatus::Error(_))
                    && s.retry_at.is_none_or(|t| t <= now)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let hub = self.clone();
            self.inner.rt.spawn(async move {
                let _ = hub.ensure_connected(&id, false).await;
            });
        }
    }

    /// Tools of the connected servers bound to `workspace_id`.
    pub fn tools_for(&self, workspace_id: &str) -> Vec<RemoteTool> {
        let slots = self.inner.slots.lock().unwrap();
        let mut out = Vec::new();
        for s in slots.values() {
            if !s.cfg.allowed_in(workspace_id) {
                continue;
            }
            if let Some(c) = &s.conn {
                out.extend(c.tools.lock().unwrap().iter().cloned());
            }
        }
        out
    }

    /// Run `fut` on the hub's runtime and wait for it from any async context.
    async fn on_rt<T: Send + 'static>(
        &self,
        fut: impl Future<Output = Result<T, McpError>> + Send + 'static,
    ) -> Result<T, McpError> {
        match self.inner.rt.spawn(fut).await {
            Ok(r) => r,
            Err(_) => Err(McpError::Cancelled),
        }
    }

    /// Run `fut` on the hub's runtime and block this thread until it ends or
    /// `cancel` fires. For worker threads only (the tool executor): never
    /// call it on the runtime's own thread.
    pub(crate) fn block<T: Send + 'static>(
        &self,
        fut: impl Future<Output = Result<T, McpError>> + Send + 'static,
        cancel: &CancellationToken,
    ) -> Result<T, McpError> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let cancel = cancel.clone();
        self.inner.rt.spawn(async move {
            let r = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(McpError::Cancelled),
                r = fut => r,
            };
            let _ = tx.send(r);
        });
        rx.recv().unwrap_or(Err(McpError::Cancelled))
    }

    /// Connect now (if not connected) and return the number of tools.
    pub async fn connect(&self, id: &str) -> Result<usize, McpError> {
        let hub = self.clone();
        let id = id.to_string();
        self.on_rt(async move {
            let c = hub.ensure_connected(&id, true).await?;
            let n = c.tools.lock().unwrap().len();
            Ok(n)
        })
        .await
    }

    /// The Test button: a fresh connection, the tool list and a ping.
    pub async fn test(&self, id: &str) -> Result<TestReport, McpError> {
        let hub = self.clone();
        let id = id.to_string();
        self.on_rt(async move {
            let start = Instant::now();
            hub.drop_connection(&id, None);
            let c = hub.ensure_connected(&id, true).await?;
            c.client.ping().await?;
            let tools = c
                .tools
                .lock()
                .unwrap()
                .iter()
                .map(|t| t.model_name.clone())
                .collect();
            Ok(TestReport {
                server_name: c.client.info.name.clone(),
                server_version: c.client.info.version.clone(),
                protocol_version: c.client.info.protocol_version.clone(),
                tools,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        })
        .await
    }

    /// [`McpHub::test`] for the UI thread: `done` runs on a worker thread.
    pub fn start_test(
        &self,
        id: &str,
        done: impl FnOnce(Result<TestReport, McpError>) + Send + 'static,
    ) {
        let hub = self.clone();
        let id = id.to_string();
        self.inner
            .rt
            .spawn(async move { done(hub.test(&id).await) });
    }

    fn set_status(&self, id: &str, gen: Option<u64>, status: ServerStatus) {
        let changed = {
            let mut slots = self.inner.slots.lock().unwrap();
            match slots.get_mut(id) {
                Some(s) if gen.is_none_or(|g| g == s.gen) && s.status != status => {
                    s.status = status;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.notify();
        }
    }

    /// Forget the current connection (if it is still generation `gen`).
    fn drop_connection(&self, id: &str, gen: Option<u64>) {
        let mut slots = self.inner.slots.lock().unwrap();
        if let Some(s) = slots.get_mut(id) {
            if gen.is_none_or(|g| g == s.gen) {
                s.conn = None;
                s.gen = self.inner.gens.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn record_failure(&self, id: &str, gen: u64, e: &McpError) {
        let changed = {
            let mut slots = self.inner.slots.lock().unwrap();
            let Some(s) = slots.get_mut(id) else { return };
            if s.gen != gen {
                return;
            }
            s.conn = None;
            s.failures = s.failures.saturating_add(1);
            let base = self.inner.opts.backoff_base;
            let wait = base
                .saturating_mul(1u32 << s.failures.min(20))
                .min(self.inner.opts.backoff_max);
            s.retry_at = Some(Instant::now() + wait);
            s.last_error = Some(e.clone());
            s.status = match e {
                McpError::NeedsSignIn => ServerStatus::NeedsSignIn,
                e => ServerStatus::Error(e.to_string()),
            };
            true
        };
        if changed {
            self.notify();
        }
    }

    /// The live connection, connecting first if needed. `force` ignores the
    /// cooldown (Test button, explicit connect).
    async fn ensure_connected(&self, id: &str, force: bool) -> Result<Arc<Conn>, McpError> {
        let lock = {
            let slots = self.inner.slots.lock().unwrap();
            let s = slots
                .get(id)
                .ok_or_else(|| McpError::UnknownServer(id.into()))?;
            if !s.cfg.enabled {
                return Err(McpError::Disabled);
            }
            if let Some(c) = &s.conn {
                if !c.client.is_closed() {
                    return Ok(c.clone());
                }
            }
            if !force && s.retry_at.is_some_and(|t| Instant::now() < t) {
                return Err(s
                    .last_error
                    .clone()
                    .unwrap_or_else(|| McpError::Connect("waiting before trying again".into())));
            }
            s.lock.clone()
        };
        let _guard = lock.lock().await;
        let (cfg, gen) = {
            let mut slots = self.inner.slots.lock().unwrap();
            let s = slots
                .get_mut(id)
                .ok_or_else(|| McpError::UnknownServer(id.into()))?;
            if let Some(c) = &s.conn {
                if !c.client.is_closed() {
                    return Ok(c.clone());
                }
            }
            s.conn = None;
            s.gen = self.inner.gens.fetch_add(1, Ordering::Relaxed);
            (s.cfg.clone(), s.gen)
        };
        self.set_status(id, Some(gen), ServerStatus::Connecting);
        let attempts = self.inner.opts.connect_attempts.max(1);
        let mut last = McpError::Connect("not tried".into());
        for attempt in 0..attempts {
            match self.connect_once(&cfg, gen).await {
                Ok(conn) => {
                    let conn = Arc::new(conn);
                    let n = conn.tools.lock().unwrap().len();
                    let stored = {
                        let mut slots = self.inner.slots.lock().unwrap();
                        match slots.get_mut(id) {
                            Some(s) if s.gen == gen => {
                                s.conn = Some(conn.clone());
                                s.failures = 0;
                                s.retry_at = None;
                                s.last_error = None;
                                s.status = ServerStatus::Ready { tools: n };
                                true
                            }
                            _ => false,
                        }
                    };
                    if !stored {
                        return Err(McpError::Connect("the server's settings changed".into()));
                    }
                    tracing::info!(server = %id, tools = n, "MCP server connected");
                    self.notify();
                    return Ok(conn);
                }
                Err(e) => {
                    tracing::info!(server = %id, attempt, "MCP connect failed: {e}");
                    let again = e.is_transient() && attempt + 1 < attempts;
                    last = e;
                    if !again {
                        break;
                    }
                    let wait = self.inner.opts.backoff_base.saturating_mul(1 << attempt);
                    tokio::time::sleep(wait).await;
                }
            }
        }
        self.record_failure(id, gen, &last);
        Err(last)
    }

    fn event_sink(&self, id: &str, gen: u64) -> EventSink {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let id = id.to_string();
        Arc::new(move |ev| {
            let Some(inner) = weak.upgrade() else { return };
            let hub = McpHub { inner };
            match ev {
                ServerEvent::ToolsChanged => {
                    let (hub2, id2) = (hub.clone(), id.clone());
                    hub.inner
                        .rt
                        .spawn(async move { hub2.refresh_tools(&id2, gen).await });
                }
                ServerEvent::Closed => {
                    hub.record_failure(
                        &id,
                        gen,
                        &McpError::Connect("the server program stopped".into()),
                    );
                }
            }
        })
    }

    async fn connect_once(&self, cfg: &McpServer, gen: u64) -> Result<Conn, McpError> {
        let sink = self.event_sink(&cfg.id, gen);
        let o = &self.inner.opts;
        let transport = match cfg.transport {
            McpTransport::StreamableHttp => {
                let url = cfg
                    .url
                    .as_deref()
                    .ok_or_else(|| McpError::Config("this server has no URL".into()))?;
                let creds = auth::credentials_for(cfg, &self.inner.vault)?;
                Transport::Http(HttpTransport::new(
                    url,
                    creds,
                    sink,
                    o.connect_timeout,
                    self.inner.rt.clone(),
                )?)
            }
            McpTransport::Stdio => {
                let secret = match &cfg.credential_ref {
                    Some(r) if cfg.token_env.is_some() => self.inner.vault.load(r)?,
                    _ => None,
                };
                Transport::Stdio(StdioTransport::spawn(cfg, secret, &o.stdio_workdir, sink)?)
            }
        };
        let client = McpClient::connect(transport, o.request_timeout).await?;
        let tools = client.list_tools().await?;
        Ok(Conn {
            tools: Mutex::new(Arc::new(build_tools(cfg, tools))),
            client,
        })
    }

    async fn refresh_tools(&self, id: &str, gen: u64) {
        let conn = {
            let slots = self.inner.slots.lock().unwrap();
            match slots.get(id) {
                Some(s) if s.gen == gen => s.conn.clone(),
                _ => None,
            }
        };
        let Some(conn) = conn else { return };
        let Some(cfg) = self.config(id) else { return };
        match conn.client.list_tools().await {
            Ok(tools) => {
                let tools = build_tools(&cfg, tools);
                let n = tools.len();
                *conn.tools.lock().unwrap() = Arc::new(tools);
                tracing::info!(server = %id, tools = n, "MCP tool list changed");
                self.set_status(id, Some(gen), ServerStatus::Ready { tools: n });
                self.notify();
            }
            Err(e) => self.record_failure(id, gen, &e),
        }
    }

    /// Resolve a model-facing name for `workspace_id`, connecting if needed.
    pub(crate) async fn resolve(
        &self,
        workspace_id: &str,
        model_name: &str,
    ) -> Result<(McpServer, RemoteTool), ResolveError> {
        let Some(server) = names::server_of(model_name) else {
            return Err(ResolveError::Unknown);
        };
        let Some(cfg) = self.config(server) else {
            return Err(ResolveError::Unknown);
        };
        if !cfg.enabled {
            return Err(ResolveError::Denied(format!(
                "the server {} is turned off",
                cfg.id
            )));
        }
        if !cfg.allowed_in(workspace_id) {
            return Err(ResolveError::Denied(format!(
                "the server {} is not available in this workspace",
                cfg.id
            )));
        }
        let conn = self
            .ensure_connected(server, false)
            .await
            .map_err(ResolveError::Unavailable)?;
        let tool = conn
            .tools
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.model_name == model_name)
            .cloned();
        match tool {
            Some(t) => Ok((cfg, t)),
            None => Err(ResolveError::Unknown),
        }
    }

    /// Call a tool on a server. Not retried, except once after the server
    /// said it did not know the session (so it never saw the call).
    pub(crate) async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<Value, McpError> {
        for round in 0..2 {
            let conn = self.ensure_connected(server, false).await?;
            let gen = self
                .inner
                .slots
                .lock()
                .unwrap()
                .get(server)
                .map(|s| s.gen)
                .unwrap_or(0);
            let r = conn
                .client
                .call_tool(tool, &args, self.call_timeout(), &cancel)
                .await;
            match &r {
                Err(McpError::SessionExpired) if round == 0 => {
                    self.drop_connection(server, Some(gen));
                    continue;
                }
                Err(
                    e @ (McpError::NeedsSignIn
                    | McpError::Connect(_)
                    | McpError::Ambiguous
                    | McpError::SessionExpired),
                ) => self.record_failure(server, gen, e),
                _ => {}
            }
            return r;
        }
        Err(McpError::SessionExpired)
    }

    /// Start a browser sign-in for an HTTP server: discovery, client
    /// registration, the loopback listener. Open `authorize_url`, then await
    /// [`SignIn::wait`]. On success the tokens are stored and the server
    /// reconnects.
    pub async fn begin_sign_in(&self, id: &str) -> Result<SignIn, McpError> {
        let cfg = self
            .config(id)
            .ok_or_else(|| McpError::UnknownServer(id.into()))?;
        let prepared = self.on_rt(async move { auth::prepare(&cfg).await }).await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let cancel = CancellationToken::new();
        let url = prepared.authorize_url.to_string();
        let redirect = prepared.redirect_uri.clone();
        let (hub, id, c2) = (self.clone(), id.to_string(), cancel.clone());
        let timeout = self.inner.opts.sign_in_timeout;
        self.inner.rt.spawn(async move {
            let r = async {
                let t = prepared.finish(timeout, &c2).await?;
                auth::store_tokens(hub.inner.vault.as_ref(), &id, &t)
            }
            .await;
            match &r {
                Ok(()) => {
                    tracing::info!(server = %id, "MCP sign-in finished");
                    hub.reset(&id);
                    hub.spawn_connect(&id);
                }
                Err(e) => tracing::info!(server = %id, "MCP sign-in failed: {e}"),
            }
            let _ = tx.send(r);
        });
        Ok(SignIn::new(url, redirect, rx, cancel))
    }

    /// [`McpHub::begin_sign_in`] for the UI thread. `on_event` runs on a
    /// worker thread: first `OpenBrowser` (open it with ShellExecute), then
    /// `Finished`. Cancel with the returned token (closes the listener).
    pub fn start_sign_in(
        &self,
        id: &str,
        on_event: impl Fn(SignInEvent) + Send + Sync + 'static,
    ) -> CancellationToken {
        let outer = CancellationToken::new();
        let (hub, id, c) = (self.clone(), id.to_string(), outer.clone());
        self.inner.rt.spawn(async move {
            let s = tokio::select! {
                _ = c.cancelled() => Err(McpError::Cancelled),
                s = hub.begin_sign_in(&id) => s,
            };
            match s {
                Err(e) => on_event(SignInEvent::Finished(Err(e))),
                Ok(s) => {
                    on_event(SignInEvent::OpenBrowser {
                        url: s.authorize_url.clone(),
                    });
                    let inner_cancel = s.canceller();
                    let r = tokio::select! {
                        _ = c.cancelled() => { inner_cancel.cancel(); Err(McpError::Cancelled) }
                        r = s.wait() => r,
                    };
                    on_event(SignInEvent::Finished(r));
                }
            }
        });
        outer
    }

    /// Sign out: revoke at the server where supported, delete the stored
    /// tokens, disconnect. Returns whether a sign-in was stored.
    pub async fn sign_out(&self, id: &str) -> Result<bool, McpError> {
        if self.config(id).is_none() {
            return Err(McpError::UnknownServer(id.into()));
        }
        let vault = self.inner.vault.clone();
        let id2 = id.to_string();
        let r = self
            .on_rt(async move { auth::sign_out(&vault, &id2).await })
            .await;
        self.reset(id);
        r
    }

    /// [`McpHub::sign_out`] for the UI thread.
    pub fn start_sign_out(
        &self,
        id: &str,
        done: impl FnOnce(Result<bool, McpError>) + Send + 'static,
    ) {
        let hub = self.clone();
        let id = id.to_string();
        self.inner
            .rt
            .spawn(async move { done(hub.sign_out(&id).await) });
    }

    /// Delete a server's stored sign-in without contacting it (the server was
    /// removed in Settings).
    pub fn forget_server(&self, id: &str) -> Result<bool, McpError> {
        auth::forget(self.inner.vault.as_ref(), id)
    }

    /// Disconnect and clear failures (after sign-in or sign-out).
    fn reset(&self, id: &str) {
        {
            let mut slots = self.inner.slots.lock().unwrap();
            if let Some(s) = slots.get_mut(id) {
                s.conn = None;
                s.gen = self.inner.gens.fetch_add(1, Ordering::Relaxed);
                s.failures = 0;
                s.retry_at = None;
                s.last_error = None;
                s.status = if s.cfg.enabled {
                    ServerStatus::Idle
                } else {
                    ServerStatus::Disabled
                };
            }
        }
        self.notify();
    }

    fn spawn_connect(&self, id: &str) {
        let hub = self.clone();
        let id = id.to_string();
        self.inner.rt.spawn(async move {
            let _ = hub.ensure_connected(&id, true).await;
        });
    }

    /// Disconnect every server (app exit, or the agent runtime going away).
    pub fn shutdown(&self) {
        let mut slots = self.inner.slots.lock().unwrap();
        for s in slots.values_mut() {
            s.conn = None;
            s.gen = self.inner.gens.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Map a server's tool list to what the model sees, minus `deny_tools`.
fn build_tools(cfg: &McpServer, tools: Vec<Tool>) -> Vec<RemoteTool> {
    let allowed: Vec<Tool> = tools
        .into_iter()
        .filter(|t| !policy::is_denied(cfg, &t.name))
        .collect();
    let map = names::map_server_tools(&cfg.id, allowed.iter().map(|t| t.name.as_str()));
    let mut out = Vec::with_capacity(map.len());
    for (model_name, orig) in map {
        if let Some(t) = allowed.iter().find(|t| t.name == orig) {
            out.push(RemoteTool {
                server_id: cfg.id.clone(),
                class: policy::classify(&t.name, &t.annotations),
                model_name,
                tool: t.clone(),
            });
        }
    }
    out
}
