//! Typed, user-presentable errors. Nothing here ever contains the API key:
//! response excerpts are truncated and scrubbed of the key before they get in.

use std::time::Duration;

/// Longest response-body excerpt kept in an error.
pub const MAX_EXCERPT_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeoutKind {
    /// No connection within the connect timeout.
    Connect,
    /// No response (or, non-streaming, no complete reply) within `timeout_secs`.
    Response,
    /// A started stream went quiet for longer than the idle timeout.
    Idle,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum AgentError {
    #[error("could not reach the model server ({0}). Check the network and the base URL.")]
    Connect(String),
    #[error("secure connection failed ({0}). If your organisation inspects TLS, its root certificate must be in the Windows certificate store.")]
    Tls(String),
    #[error("{}", match .0 {
        TimeoutKind::Connect => "timed out connecting to the model server".to_string(),
        TimeoutKind::Response => "the model server took too long to answer".to_string(),
        TimeoutKind::Idle => "the model stopped sending data and the request was abandoned".to_string(),
    })]
    Timeout(TimeoutKind),
    #[error("the model server rejected the credentials (HTTP {status}). Check the API key.")]
    Unauthorized { status: u16 },
    #[error("rate limited by the model server{}", match .retry_after { Some(d) => format!("; retry in about {} s", d.as_secs().max(1)), None => String::new() })]
    RateLimited { retry_after: Option<Duration> },
    #[error("the conversation is longer than the model's context window")]
    ContextTooLong { excerpt: String },
    #[error("{}", http_text(*.status, .excerpt))]
    Http { status: u16, excerpt: String },
    #[error("unexpected reply from the model server: {0}")]
    Protocol(String),
    #[error("cancelled")]
    Cancelled,
    #[error("model profile problem: {0}")]
    Config(String),
    #[error("too many requests are already running")]
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BudgetError {
    #[error("max_output_tokens ({output}) leaves no room in a context of {context} tokens")]
    OutputExceedsContext { output: u32, context: u32 },
    #[error("this message is too long for the model: about {needed} tokens needed, {available} available")]
    MessageTooLong { needed: u32, available: u32 },
    #[error("your AGENTS.md instructions plus this message don't fit the model's context: about {needed} tokens needed, {available} available. Shorten AGENTS.md or raise context_tokens.")]
    InstructionsTooLong { needed: u32, available: u32 },
}

/// Cut `s` to at most `max` chars (on a char boundary), adding an ellipsis.
pub fn truncate_chars(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        None => s.to_string(),
        Some((i, _)) => format!("{}...", &s[..i]),
    }
}

/// How an [`AgentError::Http`] reads. 502/503/504 mean a gateway or server
/// that is down or overloaded, which is not the user's doing, so say so.
fn http_text(status: u16, excerpt: &str) -> String {
    let detail = if excerpt.is_empty() {
        String::new()
    } else {
        format!(": {excerpt}")
    };
    match status {
        502..=504 => format!(
            "the model server is busy or down right now (HTTP {status}){detail}. Try again in a bit."
        ),
        _ => format!("the model server returned HTTP {status}{detail}"),
    }
}

/// The human part of an error body. OpenAI-style servers and gateways send
/// `{"error":{"message":..}}`; others use `{"error":".."}`, `{"message":..}`
/// or `{"detail":..}`. Anything else is kept whole.
fn error_message(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
    let err = v.get("error");
    err.and_then(|e| e.get("message"))
        .and_then(text)
        .or_else(|| err.and_then(text))
        .or_else(|| v.get("message").and_then(text))
        .or_else(|| v.get("detail").and_then(text))
        .filter(|m| !m.trim().is_empty())
}

fn excerpt(body: &str, key: Option<&str>) -> String {
    let mut text = error_message(body).unwrap_or_else(|| body.to_string());
    if let Some(k) = key.filter(|k| k.len() >= 4) {
        text = text.replace(k, "[redacted]");
    }
    // Collapse whitespace so JSON error bodies read on one line.
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&flat, MAX_EXCERPT_CHARS)
}

/// True when an HTTP 400 body says the prompt did not fit the context window.
/// Covers llama.cpp ("request (N tokens) exceeds the available context size
/// (M tokens), try increasing it"), OpenAI (`context_length_exceeded`,
/// "maximum context length") and common gateway wordings.
pub fn looks_like_context_overflow(body: &str) -> bool {
    let b = body.to_ascii_lowercase();
    b.contains("exceeds the available context size")
        || b.contains("context_length_exceeded")
        || b.contains("maximum context length")
        || b.contains("context length exceeded")
        || b.contains("context window")
        || b.contains("too many tokens")
        || (b.contains("prompt is too long"))
        || (b.contains("exceed_context_size"))
}

/// Parse a `Retry-After` header: delay-seconds only (HTTP-dates are ignored).
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Turn a non-success HTTP reply into a typed error.
pub fn classify_status(
    status: u16,
    body: &str,
    retry_after: Option<&str>,
    key: Option<&str>,
) -> AgentError {
    match status {
        401 | 403 => AgentError::Unauthorized { status },
        429 => AgentError::RateLimited {
            retry_after: retry_after.and_then(parse_retry_after),
        },
        // llama.cpp answers 400 (older builds 500) for an oversized prompt.
        400 | 413 | 500 if looks_like_context_overflow(body) => AgentError::ContextTooLong {
            excerpt: excerpt(body, key),
        },
        _ => AgentError::Http {
            status,
            excerpt: excerpt(body, key),
        },
    }
}

/// Classify a transport-level failure from its message chain (reqwest does not
/// expose a typed TLS error, so look for the usual words).
pub fn classify_transport(chain: &str, is_connect: bool, is_timeout: bool) -> AgentError {
    let low = chain.to_ascii_lowercase();
    let tls = [
        "certificate",
        "tls",
        "ssl",
        "schannel",
        "sec_e_",
        "handshake",
    ]
    .iter()
    .any(|w| low.contains(w));
    if tls {
        AgentError::Tls(short(chain))
    } else if is_timeout && is_connect {
        AgentError::Timeout(TimeoutKind::Connect)
    } else if is_timeout {
        AgentError::Timeout(TimeoutKind::Response)
    } else if is_connect {
        AgentError::Connect(short(chain))
    } else {
        AgentError::Protocol(short(chain))
    }
}

fn short(s: &str) -> String {
    truncate_chars(s, 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LLAMA_OVERFLOW: &str = r#"{"error":{"code":400,"message":"the request exceeds the available context size (8192 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9000,"n_ctx":8192}}"#;

    #[test]
    fn llama_cpp_context_overflow() {
        let e = classify_status(400, LLAMA_OVERFLOW, None, None);
        assert!(matches!(e, AgentError::ContextTooLong { .. }), "{e:?}");
    }

    #[test]
    fn openai_context_overflow() {
        let body = r#"{"error":{"message":"This model's maximum context length is 8192 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#;
        assert!(matches!(
            classify_status(400, body, None, None),
            AgentError::ContextTooLong { .. }
        ));
    }

    #[test]
    fn other_400_is_http() {
        let e = classify_status(400, r#"{"error":"bad field"}"#, None, None);
        assert!(matches!(e, AgentError::Http { status: 400, .. }));
    }

    #[test]
    fn auth_and_rate_limit() {
        assert!(matches!(
            classify_status(401, "", None, None),
            AgentError::Unauthorized { status: 401 }
        ));
        assert!(matches!(
            classify_status(403, "", None, None),
            AgentError::Unauthorized { status: 403 }
        ));
        match classify_status(429, "slow down", Some("7"), None) {
            AgentError::RateLimited { retry_after } => {
                assert_eq!(retry_after, Some(Duration::from_secs(7)))
            }
            e => panic!("{e:?}"),
        }
        match classify_status(429, "", Some("Wed, 21 Oct 2026 07:28:00 GMT"), None) {
            AgentError::RateLimited { retry_after } => assert_eq!(retry_after, None),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn excerpt_truncated_and_key_scrubbed() {
        let body = format!("bad key sk-secret-123 {}", "x".repeat(1000));
        match classify_status(500, &body, None, Some("sk-secret-123")) {
            AgentError::Http { excerpt, .. } => {
                assert!(!excerpt.contains("sk-secret-123"));
                assert!(excerpt.contains("[redacted]"));
                assert!(excerpt.chars().count() <= MAX_EXCERPT_CHARS + 3);
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn gateway_json_shows_only_its_message() {
        let body = r#"{"is_gateway_error":false,"status_code":503,"error":{"type":"server_error","code":"503","message":"failed to find endpoint candidates for serving the request"},"extra_fields":{"routing_info":{"provider":"local-model","model":"some-model"}}}"#;
        let e = classify_status(503, body, None, None);
        assert_eq!(
            e.to_string(),
            "the model server is busy or down right now (HTTP 503): failed to find endpoint candidates for serving the request. Try again in a bit."
        );
    }

    #[test]
    fn other_error_body_shapes() {
        let msg = |b: &str| match classify_status(400, b, None, None) {
            AgentError::Http { excerpt, .. } => excerpt,
            e => panic!("{e:?}"),
        };
        assert_eq!(msg(r#"{"error":"bad field"}"#), "bad field");
        assert_eq!(msg(r#"{"message":"no such model"}"#), "no such model");
        assert_eq!(msg(r#"{"detail":"Not Found"}"#), "Not Found");
        // Unknown JSON and plain text are kept as they are.
        assert_eq!(msg(r#"{"oops":1}"#), r#"{"oops":1}"#);
        assert_eq!(msg("Bad   Gateway"), "Bad Gateway");
        assert_eq!(
            classify_status(500, "", None, None).to_string(),
            "the model server returned HTTP 500"
        );
    }

    #[test]
    fn key_scrubbed_from_a_json_message() {
        let body = r#"{"error":{"message":"key sk-secret-123 is not allowed"}}"#;
        let e = classify_status(400, body, None, Some("sk-secret-123")).to_string();
        assert!(
            !e.contains("sk-secret-123") && e.contains("[redacted]"),
            "{e}"
        );
    }

    #[test]
    fn transport_classes() {
        assert!(matches!(
            classify_transport(
                "error trying to connect: certificate verify failed",
                true,
                false
            ),
            AgentError::Tls(_)
        ));
        assert!(matches!(
            classify_transport("connection refused", true, false),
            AgentError::Connect(_)
        ));
        assert!(matches!(
            classify_transport("timed out", true, true),
            AgentError::Timeout(TimeoutKind::Connect)
        ));
    }

    #[test]
    fn truncate_is_char_safe() {
        let s = "é".repeat(400);
        let t = truncate_chars(&s, 300);
        assert!(t.ends_with("..."));
        assert_eq!(t.chars().count(), 303);
    }
}
