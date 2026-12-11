//! Little Guy: MCP servers, sign-in, permissions and approvals (phase 5).
//!
//! - [`McpHub`] holds every configured server (`[[mcp_servers]]`): its
//!   connection (Streamable HTTP or stdio), status, tool list, sign-in and
//!   Test button. It runs on a tokio runtime the app hands in, connects on
//!   demand and never polls.
//! - [`McpExecutor`] is the agent loop's `ToolExecutor`: the app's own tools
//!   plus the MCP tools of servers bound to the current workspace, with the
//!   permission policy ([`policy`]), approvals bound to the exact arguments
//!   ([`approval`]) and an audit row for every remote call.
//! - Sign-in follows the MCP authorization spec (OAuth 2.1, PKCE, dynamic
//!   registration, loopback redirect); tokens live in Credential Manager.
//!
//! See docs/mcp.md (user guide), docs/mcp-auth.md (sign-in) and
//! docs/adr/0006-mcp-permissions.md (decisions).

pub mod approval;
pub mod auth;
mod client;
mod error;
mod executor;
mod hub;
pub mod names;
pub mod policy;
pub mod protocol;
mod result;
pub mod schema;
mod transport;
mod util;

pub use approval::{
    ApprovalGate, ApprovalOutcome, ApprovalRequest, Decision, DenyAll, DEFAULT_APPROVAL_TTL_MS,
};
pub use auth::vault::{CredentialManager, MemoryVault, SecretVault};
pub use auth::{oauth_credential_base, AuthStatus, SignIn};
pub use error::McpError;
pub use executor::{ask, Ask, AuditSink, McpExecutor, StoreAudit};
pub use hub::{HubOptions, McpHub, RemoteTool, ServerStatus, SignInEvent, TestReport};
pub use policy::{PolicyDecision, ToolClass};
pub use result::{untrusted, DEFAULT_MAX_RESULT_BYTES};
pub use util::{canonical_json, redact_json, redact_line, sha256_hex};

/// Re-exported so the app's gate implementation needs no extra dependency.
pub use tokio_util::sync::CancellationToken;
