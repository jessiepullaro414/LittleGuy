//! Little Guy model layer: an OpenAI-compatible chat client with streaming,
//! cancellation, typed errors, context budgeting, a connection test, and a
//! blocking-friendly facade ([`AgentHandle`]) for the Win32 UI thread.
//!
//! Tool calling is a loop here ([`ToolExecutor`], ADR 0005); the tools
//! themselves belong to the app. Summaries of dropped turns come from
//! [`build_summary_request`]. No UI. Never retries automatically and never
//! falls back to another provider.

mod budget;
mod client;
mod error;
mod handle;
mod policy;
mod runner;
mod sse;
mod tools;

pub use budget::{
    build_request, build_summary_request, build_summary_request_keeping, estimate_tokens,
    ChatMessage, Request, Role, ToolCallMsg, Turn, TurnId, IMAGE_TOKENS, PER_MESSAGE_OVERHEAD,
    REPLY_PRIMING, SUMMARY_LABEL, SUMMARY_MAX_TOKENS,
};
pub use client::{Client, ClientOptions, ConnectionReport, Sink};
pub use error::{classify_status, AgentError, BudgetError, TimeoutKind};
pub use handle::{AgentEvent, AgentHandle, ChatJob, JobId, MAX_CONCURRENT_JOBS, QUEUE_CAP};
pub use policy::{compose_system, SYSTEM_POLICY};
pub use sse::{Delta, SseParser, StreamDecoder, Usage};
pub use tokio_util::sync::CancellationToken;
pub use tools::{
    estimate_tools_tokens, ToolExecutor, ToolResult, ToolSpec, DEFAULT_MAX_TOOL_RESULT_BYTES,
    DEFAULT_MAX_TOOL_STEPS,
};

use littleguy_core::config::ModelProfile;
use littleguy_core::Secret;

/// Test a profile: model list, then a tiny fixed completion. See [`ConnectionReport`].
pub async fn test_connection(
    profile: &ModelProfile,
    key: Option<Secret>,
) -> Result<ConnectionReport, AgentError> {
    let client = Client::new(profile, key)?;
    client
        .test_connection(profile, &CancellationToken::new())
        .await
}
