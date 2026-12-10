//! The two MCP transports behind one small interface.

pub(crate) mod http;
pub(crate) mod stdio;

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::error::McpError;

/// Things a server tells us without being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerEvent {
    /// `notifications/tools/list_changed`.
    ToolsChanged,
    /// The connection or the process ended.
    Closed,
}

pub(crate) type EventSink = Arc<dyn Fn(ServerEvent) + Send + Sync>;

pub(crate) enum Transport {
    Http(http::HttpTransport),
    Stdio(stdio::StdioTransport),
}

impl Transport {
    /// Send request `msg` (whose id is `id`) and wait for its response.
    pub(crate) async fn request(
        &self,
        id: u64,
        msg: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let fut = async {
            match self {
                Transport::Http(t) => t.request(id, msg).await,
                Transport::Stdio(t) => t.request(id, msg).await,
            }
        };
        match tokio::time::timeout(timeout, fut).await {
            Ok(r) => r,
            Err(_) => Err(McpError::Timeout),
        }
    }

    pub(crate) async fn notify(&self, msg: Value) -> Result<(), McpError> {
        match self {
            Transport::Http(t) => t.notify(msg).await,
            Transport::Stdio(t) => t.notify(msg).await,
        }
    }

    /// Remember the negotiated version (the HTTP transport sends it as a header).
    pub(crate) fn set_protocol_version(&self, v: &str) {
        if let Transport::Http(t) = self {
            t.set_protocol_version(v);
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        match self {
            Transport::Http(_) => false,
            Transport::Stdio(t) => t.is_closed(),
        }
    }
}
