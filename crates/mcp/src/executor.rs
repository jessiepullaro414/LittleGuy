//! The tool executor the agent loop calls: the app's own tools plus the
//! MCP tools of the servers bound to the current workspace, with the policy,
//! approvals and the audit applied to every remote call.
//!
//! Order for a remote call: resolve the name (unknown -> deny) -> workspace
//! and server checks -> schema check of the arguments -> normalize -> policy
//! -> approval card if needed (bound to the argument hash, with an expiry) ->
//! call -> result wrapped as untrusted data -> audit. Every remote call ends
//! in exactly one audit row, whatever happened.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use littleguy_agent::{ToolExecutor, ToolResult, ToolSpec};
use littleguy_store::{ApprovalStatus, McpDecision, NewApproval, NewMcpCall, Store};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::approval::{
    self, judge, normalize, ApprovalGate, ApprovalOutcome, ApprovalRequest, DEFAULT_APPROVAL_TTL_MS,
};
use crate::error::McpError;
use crate::hub::{McpHub, RemoteTool, ResolveError};
use crate::policy::{self, PolicyDecision};
use crate::result::{self, DEFAULT_MAX_RESULT_BYTES};
use crate::schema;
use crate::util::{canonical_json, now_ms, redact_json};

/// Where the executor writes its audit. Errors are short strings.
pub trait AuditSink: Send + Sync {
    /// Record a pending approval; returns its id.
    fn record_approval(&self, a: &NewApproval<'_>) -> Result<String, String>;
    fn decide_approval(
        &self,
        workspace_id: &str,
        id: &str,
        status: ApprovalStatus,
        now_ms: i64,
    ) -> Result<(), String>;
    fn record_call(&self, c: &NewMcpCall<'_>, now_ms: i64) -> Result<(), String>;
}

/// The audit in Little Guy's database (own connection; WAL lets it sit
/// beside the UI thread's).
pub struct StoreAudit {
    store: Mutex<Store>,
}

impl StoreAudit {
    pub fn new(store: Store) -> Self {
        Self {
            store: Mutex::new(store),
        }
    }

    pub fn open(db: &Path) -> Result<Self, littleguy_store::StoreError> {
        Ok(Self::new(Store::open(db)?))
    }

    /// Run `f` with the store (tests read the audit back).
    pub fn with_store<T>(&self, f: impl FnOnce(&Store) -> T) -> T {
        f(&self.store.lock().unwrap())
    }
}

impl AuditSink for StoreAudit {
    fn record_approval(&self, a: &NewApproval<'_>) -> Result<String, String> {
        let s = self
            .store
            .lock()
            .map_err(|_| "audit unavailable".to_string())?;
        s.record_approval(a)
            .map(|r| r.id)
            .map_err(|e| e.to_string())
    }
    fn decide_approval(
        &self,
        workspace_id: &str,
        id: &str,
        status: ApprovalStatus,
        now_ms: i64,
    ) -> Result<(), String> {
        let s = self
            .store
            .lock()
            .map_err(|_| "audit unavailable".to_string())?;
        s.decide_approval(workspace_id, id, status, now_ms)
            .map_err(|e| e.to_string())
    }
    fn record_call(&self, c: &NewMcpCall<'_>, now_ms: i64) -> Result<(), String> {
        let s = self
            .store
            .lock()
            .map_err(|_| "audit unavailable".to_string())?;
        s.record_mcp_call(c, now_ms)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// One call to ask the user about: what [`ApprovalRequest`] says, and the
/// arguments as they may be recorded.
pub struct Ask<'a> {
    pub workspace_id: &'a str,
    pub conversation_id: Option<&'a str>,
    pub server_id: &'a str,
    pub tool: &'a str,
    pub tool_title: Option<String>,
    pub model_name: &'a str,
    pub class: policy::ToolClass,
    pub canonical: &'a str,
    pub hash: &'a str,
    pub redacted: &'a str,
    pub preview: String,
    pub consequence: String,
    pub requested_ms: i64,
    pub expires_ms: i64,
}

/// Ask the user, on the record. The approval's id is for the audit. One that
/// can't be put on record doesn't count.
pub fn ask(
    gate: &dyn ApprovalGate,
    audit: &dyn AuditSink,
    a: Ask<'_>,
    clock: &dyn Fn() -> i64,
    cancel: &CancellationToken,
) -> (ApprovalOutcome, Option<String>) {
    let rec = NewApproval {
        workspace_id: a.workspace_id,
        conversation_id: a.conversation_id,
        server_id: a.server_id,
        tool: a.tool,
        class: a.class.as_str(),
        args_hash: a.hash,
        args_redacted: a.redacted,
        preview: &a.preview,
        consequence: &a.consequence,
        requested_ms: a.requested_ms,
        expires_ms: a.expires_ms,
    };
    let id = match audit.record_approval(&rec) {
        Ok(id) => id,
        Err(e) => {
            tracing::error!(
                server = a.server_id,
                "could not record an approval request: {e}"
            );
            return (ApprovalOutcome::Denied, None);
        }
    };
    let req = ApprovalRequest {
        id: id.clone(),
        workspace_id: a.workspace_id.to_string(),
        conversation_id: a.conversation_id.map(str::to_string),
        server_id: a.server_id.to_string(),
        tool: a.tool.to_string(),
        tool_title: a.tool_title,
        model_name: a.model_name.to_string(),
        class: a.class,
        arguments: a.canonical.to_string(),
        args_hash: a.hash.to_string(),
        preview: a.preview,
        consequence: a.consequence,
        requested_ms: a.requested_ms,
        expires_ms: a.expires_ms,
    };
    let decision = if cancel.is_cancelled() {
        approval::Decision::Deny
    } else {
        gate.decide(&req, cancel)
    };
    let decided = clock();
    let outcome = judge(&req, &decision, decided, cancel.is_cancelled());
    let status = match outcome {
        ApprovalOutcome::Approved => ApprovalStatus::Approved,
        ApprovalOutcome::Denied => ApprovalStatus::Denied,
        ApprovalOutcome::Expired => ApprovalStatus::Expired,
        ApprovalOutcome::Mismatch => ApprovalStatus::Mismatch,
        ApprovalOutcome::Cancelled => ApprovalStatus::Cancelled,
    };
    match audit.decide_approval(a.workspace_id, &id, status, decided) {
        Ok(()) => (outcome, Some(id)),
        Err(e) => {
            tracing::error!(
                server = a.server_id,
                "could not record an approval decision: {e}"
            );
            let o = match outcome {
                ApprovalOutcome::Approved => ApprovalOutcome::Denied,
                o => o,
            };
            (o, None)
        }
    }
}

/// See the module docs. Build one per chat job (cheap).
pub struct McpExecutor {
    hub: McpHub,
    base: Option<Arc<dyn ToolExecutor>>,
    gate: Arc<dyn ApprovalGate>,
    audit: Arc<dyn AuditSink>,
    workspace_id: String,
    conversation_id: Option<String>,
    approval_ttl_ms: i64,
    max_result_bytes: usize,
    clock: Clock,
}

impl McpExecutor {
    /// `base` is the app's own tools (they keep their own rules); MCP tools
    /// come from `hub` for `workspace_id`.
    pub fn new(
        hub: McpHub,
        base: Option<Arc<dyn ToolExecutor>>,
        gate: Arc<dyn ApprovalGate>,
        audit: Arc<dyn AuditSink>,
        workspace_id: &str,
        conversation_id: Option<&str>,
    ) -> Self {
        Self {
            hub,
            base,
            gate,
            audit,
            workspace_id: workspace_id.to_string(),
            conversation_id: conversation_id.map(str::to_string),
            approval_ttl_ms: DEFAULT_APPROVAL_TTL_MS,
            max_result_bytes: DEFAULT_MAX_RESULT_BYTES,
            clock: Arc::new(now_ms),
        }
    }

    /// How long the user has to answer an approval card (default 5 min).
    pub fn with_approval_ttl_ms(mut self, ms: i64) -> Self {
        self.approval_ttl_ms = ms.max(1);
        self
    }

    /// Cap on a result's text before labelling (default 7 KB).
    pub fn with_max_result_bytes(mut self, n: usize) -> Self {
        self.max_result_bytes = n.max(64);
        self
    }

    /// Replace the clock (unix ms); tests use it to pass an expiry.
    pub fn with_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    fn base_has(&self, name: &str) -> bool {
        self.base
            .as_ref()
            .is_some_and(|b| b.specs().iter().any(|s| s.name == name))
    }

    fn spec_of(t: &RemoteTool) -> ToolSpec {
        let title = t
            .tool
            .title
            .as_deref()
            .or(t.tool.annotations.title.as_deref())
            .unwrap_or(&t.tool.name);
        ToolSpec {
            name: t.model_name.clone(),
            description: format!(
                "[MCP server \"{}\", tool \"{}\"] {}{}",
                t.server_id,
                crate::error::clean_server_text(title, 100),
                t.tool.description,
                match t.class {
                    policy::ToolClass::Read => "",
                    _ => " (Runs only if the user approves it.)",
                }
            ),
            parameters: t.tool.input_schema.clone(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn audit_call(
        &self,
        model_name: &str,
        server_id: &str,
        tool: Option<&RemoteTool>,
        decision: McpDecision,
        approval_id: Option<&str>,
        args: &Value,
        args_hash: Option<&str>,
        summary: &str,
        executed: bool,
        is_error: bool,
        duration_ms: Option<i64>,
    ) {
        let redacted = canonical_json(&redact_json(args));
        let c = NewMcpCall {
            workspace_id: &self.workspace_id,
            conversation_id: self.conversation_id.as_deref(),
            model_name,
            server_id,
            tool: tool.map_or("", |t| t.tool.name.as_str()),
            class: tool.map(|t| t.class.as_str()),
            decision,
            approval_id,
            args_redacted: &redacted,
            args_hash,
            result_summary: summary,
            executed,
            is_error,
            duration_ms,
        };
        if let Err(e) = self.audit.record_call(&c, (self.clock)()) {
            tracing::error!(server = server_id, "could not audit an MCP call: {e}");
        }
        tracing::info!(
            server = server_id,
            tool = c.tool,
            decision = decision.as_str(),
            executed,
            "MCP call"
        );
    }

    /// Ask the user. Returns the approval id when approved.
    fn ask(
        &self,
        cfg_id: &str,
        t: &RemoteTool,
        args: &Value,
        canonical: &str,
        hash: &str,
        cancel: &CancellationToken,
    ) -> (ApprovalOutcome, Option<String>) {
        let now = (self.clock)();
        ask(
            &*self.gate,
            &*self.audit,
            Ask {
                workspace_id: &self.workspace_id,
                conversation_id: self.conversation_id.as_deref(),
                server_id: cfg_id,
                tool: &t.tool.name,
                tool_title: t.tool.title.clone(),
                model_name: &t.model_name,
                class: t.class,
                canonical,
                hash,
                redacted: &canonical_json(&redact_json(args)),
                preview: approval::preview(cfg_id, &t.tool.name, args),
                consequence: approval::consequence(cfg_id, t.class),
                requested_ms: now,
                expires_ms: now.saturating_add(self.approval_ttl_ms),
            },
            &*self.clock,
            cancel,
        )
    }

    fn call_remote(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolResult {
        let claimed = crate::names::server_of(name).unwrap_or("").to_string();
        // 1. Which tool, and may this workspace use it?
        let hub = self.hub.clone();
        let (ws, n) = (self.workspace_id.clone(), name.to_string());
        let resolved = self
            .hub
            .block(async move { Ok(hub.resolve(&ws, &n).await) }, cancel);
        let (cfg, tool) = match resolved {
            Err(_) => return ToolResult::error("Stopped.").with_note("Stopped"),
            Ok(Err(ResolveError::Unknown)) => {
                self.audit_call(
                    name,
                    &claimed,
                    None,
                    McpDecision::UnknownTool,
                    None,
                    args,
                    None,
                    "no such tool in this workspace",
                    false,
                    true,
                    None,
                );
                return ToolResult::error(format!(
                    "Error: there is no tool named '{name}' available here. Do not try other names for it."
                ))
                .with_note(format!("The model asked for an unknown tool ({name})"));
            }
            Ok(Err(ResolveError::Denied(reason))) => {
                self.audit_call(
                    name,
                    &claimed,
                    None,
                    McpDecision::PolicyDenied,
                    None,
                    args,
                    None,
                    &reason,
                    false,
                    true,
                    None,
                );
                return ToolResult::error(format!("Not allowed: {reason}. The call did not run."))
                    .with_note(format!("Blocked {name}: {reason}"));
            }
            Ok(Err(ResolveError::Unavailable(e))) => {
                let msg = match e {
                    McpError::NeedsSignIn => {
                        format!("the server {claimed} needs the user to sign in again (Settings)")
                    }
                    e => format!("the server {claimed} is unavailable: {e}"),
                };
                self.audit_call(
                    name,
                    &claimed,
                    None,
                    McpDecision::Unavailable,
                    None,
                    args,
                    None,
                    &msg,
                    false,
                    true,
                    None,
                );
                return ToolResult::error(format!("Error: {msg}. The call did not run."))
                    .with_note(msg);
            }
            Ok(Ok(x)) => x,
        };
        let label = format!("{}/{}", cfg.id, tool.tool.name);

        // 2. Arguments must fit the tool's schema.
        if let Err(why) = schema::validate(&tool.tool.input_schema, args) {
            self.audit_call(
                name,
                &cfg.id,
                Some(&tool),
                McpDecision::Rejected,
                None,
                args,
                None,
                &format!("arguments rejected: {why}"),
                false,
                true,
                None,
            );
            return ToolResult::error(format!(
                "Error: the arguments do not fit the tool: {why}. Fix them and call it again."
            ))
            .with_note(format!("The model sent bad arguments to {label}"));
        }
        let (canonical, hash) = normalize(args);
        let value: Value = serde_json::from_str(&canonical).unwrap_or(Value::Null);

        // 3. Policy, then the user if needed.
        let (decision, approval_id) = match policy::decide(
            &cfg,
            &self.workspace_id,
            &tool.tool.name,
            tool.class,
        ) {
            PolicyDecision::Deny(reason) => {
                self.audit_call(
                    name,
                    &cfg.id,
                    Some(&tool),
                    McpDecision::PolicyDenied,
                    None,
                    args,
                    Some(&hash),
                    &reason,
                    false,
                    true,
                    None,
                );
                return ToolResult::error(format!("Not allowed: {reason}. The call did not run."))
                    .with_note(format!("Blocked {label}: {reason}"));
            }
            PolicyDecision::Allow => (McpDecision::Allowed, None),
            PolicyDecision::Ask => {
                let (outcome, id) = self.ask(&cfg.id, &tool, args, &canonical, &hash, cancel);
                let (decision, text, note) = match outcome {
                    ApprovalOutcome::Approved => (McpDecision::Approved, "", ""),
                    ApprovalOutcome::Denied => (
                        McpDecision::Denied,
                        "The user did not approve this call, so it did not run. Do not call it again unless the user asks you to.",
                        "Not approved",
                    ),
                    ApprovalOutcome::Expired => (
                        McpDecision::Expired,
                        "The approval request expired before the user approved it, so the call did not run.",
                        "Approval expired",
                    ),
                    ApprovalOutcome::Mismatch => (
                        McpDecision::Mismatch,
                        "The approval did not match this exact call, so it did not run.",
                        "Approval did not match the call",
                    ),
                    ApprovalOutcome::Cancelled => (McpDecision::Cancelled, "Stopped.", "Stopped"),
                };
                if decision != McpDecision::Approved {
                    self.audit_call(
                        name,
                        &cfg.id,
                        Some(&tool),
                        decision,
                        id.as_deref(),
                        args,
                        Some(&hash),
                        note,
                        false,
                        true,
                        None,
                    );
                    return ToolResult::error(text).with_note(format!("{label}: {note}"));
                }
                (decision, id)
            }
        };

        // 4. Run exactly the approved arguments.
        if normalize(&value).1 != hash {
            self.audit_call(
                name,
                &cfg.id,
                Some(&tool),
                McpDecision::Mismatch,
                approval_id.as_deref(),
                args,
                Some(&hash),
                "arguments changed before sending",
                false,
                true,
                None,
            );
            return ToolResult::error(
                "Internal error: the arguments changed; the call did not run.",
            );
        }
        let start = Instant::now();
        let hub = self.hub.clone();
        let (server, tname, c2) = (cfg.id.clone(), tool.tool.name.clone(), cancel.clone());
        let r = self.hub.block(
            async move { hub.call_tool(&server, &tname, value, c2).await },
            cancel,
        );
        let ms = start.elapsed().as_millis() as i64;
        match r {
            Ok(res) => {
                let (text, is_error) =
                    result::for_model(&cfg.id, &tool.tool.name, &res, self.max_result_bytes);
                self.audit_call(
                    name,
                    &cfg.id,
                    Some(&tool),
                    decision,
                    approval_id.as_deref(),
                    args,
                    Some(&hash),
                    &result::summary(&res),
                    true,
                    is_error,
                    Some(ms),
                );
                let note = if is_error {
                    format!("{label} reported an error")
                } else {
                    format!("Ran {label}")
                };
                ToolResult {
                    content: text,
                    user_note: Some(note),
                    is_error,
                }
            }
            Err(McpError::Cancelled) => {
                self.audit_call(
                    name,
                    &cfg.id,
                    Some(&tool),
                    decision,
                    approval_id.as_deref(),
                    args,
                    Some(&hash),
                    "stopped by the user while running",
                    true,
                    true,
                    Some(ms),
                );
                ToolResult::error("Stopped. The call may or may not have finished on the server.")
                    .with_note("Stopped")
            }
            Err(e) => {
                self.audit_call(
                    name,
                    &cfg.id,
                    Some(&tool),
                    decision,
                    approval_id.as_deref(),
                    args,
                    Some(&hash),
                    &format!("failed: {e}"),
                    true,
                    true,
                    Some(ms),
                );
                let tail = if e == McpError::Ambiguous {
                    " Do not repeat it without checking first."
                } else {
                    ""
                };
                ToolResult::error(format!("Error: {label} failed: {e}.{tail}"))
                    .with_note(format!("{label} failed"))
            }
        }
    }
}

impl ToolExecutor for McpExecutor {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut out = self.base.as_ref().map(|b| b.specs()).unwrap_or_default();
        self.hub.warm(&self.workspace_id);
        for t in self.hub.tools_for(&self.workspace_id) {
            if out.iter().any(|s| s.name == t.model_name) {
                continue; // the app's own tool keeps its name
            }
            out.push(Self::spec_of(&t));
        }
        out
    }

    fn call(&self, name: &str, args: &Value) -> ToolResult {
        self.call_cancellable(name, args, &CancellationToken::new())
    }

    fn call_cancellable(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolResult {
        if self.base_has(name) {
            return self
                .base
                .as_ref()
                .expect("checked")
                .call_cancellable(name, args, cancel);
        }
        self.call_remote(name, args, cancel)
    }
}
