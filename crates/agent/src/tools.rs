//! Tool calling types: the executor trait the app implements, and the limits
//! applied to what comes back (see ADR 0005).
//!
//! The trait is deliberately free of tokio types: `call` is plain blocking
//! code. The agent loop runs it on a blocking-pool thread so cancellation stays
//! responsive while a tool runs.

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::budget::estimate_tokens;

/// Default cap on one tool result's content, in bytes.
pub const DEFAULT_MAX_TOOL_RESULT_BYTES: usize = 8 * 1024;
/// Default number of tool rounds one job may run.
pub const DEFAULT_MAX_TOOL_STEPS: u32 = 6;

/// One tool the model may call (OpenAI function-tool shape).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing the arguments.
    pub parameters: Value,
}

impl ToolSpec {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.parameters,
            }
        })
    }
}

/// What a tool returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    /// Sent to the model (capped by the loop).
    pub content: String,
    /// One line for the UI, e.g. "Found 3 open tasks".
    pub user_note: Option<String>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            user_note: None,
            is_error: false,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            user_note: None,
            is_error: true,
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.user_note = Some(note.into());
        self
    }
}

/// Implemented by the app. Runs on a worker thread; may block briefly (local
/// SQLite). It never sees the key or the conversation, only the call.
pub trait ToolExecutor: Send + Sync {
    fn specs(&self) -> Vec<ToolSpec>;
    fn call(&self, name: &str, args: &Value) -> ToolResult;

    /// [`ToolExecutor::call`] with the job's cancellation token, which is
    /// cancelled when the user presses Stop. The loop calls this one; the
    /// default ignores the token. Executors that wait (an approval card, a
    /// remote server) override it and give up when the token fires: the loop
    /// has already moved on and drops whatever they return.
    fn call_cancellable(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolResult {
        let _ = cancel;
        self.call(name, args)
    }
}

/// Estimated prompt tokens the tool definitions cost. Callers building a
/// request for a job with tools may subtract this from their own budget; the
/// loop also counts it.
pub fn estimate_tools_tokens(specs: &[ToolSpec]) -> u32 {
    if specs.is_empty() {
        return 0;
    }
    let json = Value::Array(specs.iter().map(ToolSpec::to_json).collect()).to_string();
    estimate_tokens(&json)
}

/// Cut `s` to at most `max_bytes` (on a char boundary), appending a marker that
/// says how much was left out. Returns `s` unchanged when it fits.
pub(crate) fn cap_content(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[... truncated: {} more bytes not shown]",
        &s[..end],
        s.len() - end
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_keeps_short_and_marks_long() {
        assert_eq!(cap_content("abc", 10), "abc");
        let c = cap_content(&"x".repeat(100), 10);
        assert!(c.starts_with("xxxxxxxxxx\n[... truncated: 90 more bytes"));
    }

    #[test]
    fn cap_respects_char_boundaries() {
        let s = "\u{1f9ad}".repeat(10); // 4 bytes each
        let c = cap_content(&s, 6);
        assert!(c.starts_with('\u{1f9ad}'));
        assert!(c.contains("truncated: 36 more bytes"));
    }

    #[test]
    fn spec_json_shape() {
        let s = ToolSpec {
            name: "n".into(),
            description: "d".into(),
            parameters: json!({"type":"object","properties":{}}),
        };
        let j = s.to_json();
        assert_eq!(j["type"], "function");
        assert_eq!(j["function"]["name"], "n");
        assert!(estimate_tools_tokens(&[s]) > 4);
        assert_eq!(estimate_tools_tokens(&[]), 0);
    }
}
