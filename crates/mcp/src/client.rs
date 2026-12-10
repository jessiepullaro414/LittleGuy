//! One MCP session over a transport: handshake, tools, calls, ping.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::error::McpError;
use crate::protocol::{self, ServerInfo, Tool, MAX_LIST_PAGES, MAX_TOOLS_PER_SERVER};
use crate::transport::Transport;

pub(crate) struct McpClient {
    transport: Transport,
    pub info: ServerInfo,
    next_id: AtomicU64,
    pub request_timeout: Duration,
}

impl McpClient {
    /// Run the handshake: `initialize`, check the version, `initialized`.
    pub(crate) async fn connect(
        transport: Transport,
        request_timeout: Duration,
    ) -> Result<McpClient, McpError> {
        let mut c = McpClient {
            transport,
            info: ServerInfo {
                protocol_version: String::new(),
                name: String::new(),
                version: String::new(),
            },
            next_id: AtomicU64::new(1),
            request_timeout,
        };
        let result = c
            .request_raw(
                "initialize",
                Some(protocol::initialize_params(env!("CARGO_PKG_VERSION"))),
                request_timeout,
            )
            .await
            .map_err(|e| match e {
                McpError::Ambiguous => McpError::Connect("the connection was lost".into()),
                e => e,
            })?;
        c.info = protocol::parse_initialize(&result)?;
        c.transport.set_protocol_version(&c.info.protocol_version);
        c.transport
            .notify(protocol::notification("notifications/initialized", None))
            .await?;
        Ok(c)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.transport.is_closed()
    }

    async fn request_raw(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = protocol::request(id, method, params);
        self.transport.request(id, msg, timeout).await
    }

    /// A request whose loss is harmless: a broken connection is a plain
    /// connection error, not an "it may have happened" one.
    async fn request_idempotent(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, McpError> {
        match self.request_raw(method, params, self.request_timeout).await {
            Err(McpError::Ambiguous) => Err(McpError::Connect("the connection was lost".into())),
            r => r,
        }
    }

    pub(crate) async fn ping(&self) -> Result<(), McpError> {
        self.request_idempotent("ping", None).await.map(|_| ())
    }

    /// Every tool, following `nextCursor` pages (bounded).
    pub(crate) async fn list_tools(&self) -> Result<Vec<Tool>, McpError> {
        let mut out: Vec<Tool> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut skipped = 0usize;
        for _ in 0..MAX_LIST_PAGES {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let r = self.request_idempotent("tools/list", params).await?;
            let tools = r
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| McpError::Protocol("tools/list returned no tools array".into()))?;
            for t in tools {
                match Tool::from_json(t) {
                    Some(t) if !out.iter().any(|x| x.name == t.name) => out.push(t),
                    _ => skipped += 1,
                }
            }
            cursor = r
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_string);
            if cursor.is_none() || out.len() >= MAX_TOOLS_PER_SERVER {
                break;
            }
        }
        if out.len() > MAX_TOOLS_PER_SERVER {
            skipped += out.len() - MAX_TOOLS_PER_SERVER;
            out.truncate(MAX_TOOLS_PER_SERVER);
        }
        if skipped > 0 {
            tracing::warn!(
                server = %self.info.name,
                skipped,
                "some MCP tools were left out (unusable, repeated or over the limit)"
            );
        }
        Ok(out)
    }

    /// Call a tool. Never retried: a lost answer is [`McpError::Ambiguous`].
    /// On cancellation the server is told (`notifications/cancelled`).
    pub(crate) async fn call_tool(
        &self,
        name: &str,
        args: &Value,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = protocol::request(
            id,
            "tools/call",
            Some(json!({ "name": name, "arguments": args })),
        );
        let r = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(McpError::Cancelled),
            r = self.transport.request(id, msg, timeout) => r,
        };
        if matches!(r, Err(McpError::Cancelled) | Err(McpError::Timeout)) {
            let reason = if matches!(r, Err(McpError::Cancelled)) {
                "The user stopped the request."
            } else {
                "Timed out."
            };
            let note = protocol::notification(
                "notifications/cancelled",
                Some(json!({ "requestId": id, "reason": reason })),
            );
            let _ = tokio::time::timeout(Duration::from_secs(2), self.transport.notify(note)).await;
        }
        r
    }
}
