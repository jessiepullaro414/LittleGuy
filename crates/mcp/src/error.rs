//! Errors. Every message here is safe to log and to show: none carries a
//! token, a password or a full server response. Text that comes from a server
//! (an error message, an OAuth `error_description`) is cut short and stripped
//! of control characters first ([`clean_server_text`]).

/// What went wrong talking to an MCP server or signing in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    #[error("there is no MCP server named {0:?}")]
    UnknownServer(String),
    #[error("this server is turned off")]
    Disabled,
    #[error("this server is not available in the current workspace")]
    NotInWorkspace,
    #[error("sign in to this server first")]
    NeedsSignIn,
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("the server did not answer in time")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
    #[error("the server broke the MCP protocol: {0}")]
    Protocol(String),
    #[error("the server returned an error ({code}): {message}")]
    Rpc { code: i64, message: String },
    #[error("the server answered HTTP {status}{}", detail_suffix(.detail))]
    Http { status: u16, detail: String },
    #[error("the server only speaks MCP version {0}, which Little Guy does not support")]
    Version(String),
    /// The server dropped the session; reconnecting starts a new one.
    #[error("the server ended the session")]
    SessionExpired,
    /// The connection broke after a request was sent: it may or may not have
    /// run on the server. Never retried automatically.
    #[error("the connection was lost before the result arrived; the action may or may not have happened")]
    Ambiguous,
    #[error("sign-in failed: {0}")]
    Auth(String),
    #[error("sign-in failed: the reply did not match the request (state check)")]
    StateMismatch,
    #[error("sign-in timed out; try again")]
    SignInTimeout,
    #[error("{0}")]
    Config(String),
    #[error("Credential Manager: {0}")]
    Credentials(String),
    #[error("could not start the server program: {0}")]
    Process(String),
}

fn detail_suffix(d: &str) -> String {
    if d.is_empty() {
        String::new()
    } else {
        format!(" ({d})")
    }
}

impl McpError {
    /// Errors worth another connection attempt (network trouble), as opposed
    /// to ones that need the user (sign-in, config) or a different server.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            McpError::Connect(_)
                | McpError::Timeout
                | McpError::SessionExpired
                | McpError::Ambiguous
                | McpError::Process(_)
        ) || matches!(self, McpError::Http { status, .. } if *status >= 500 || *status == 429)
    }
}

/// Server-supplied text made safe for a message: one line, no control
/// characters, at most `max` characters.
pub fn clean_server_text(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n >= max {
            out.push_str("...");
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out.trim().to_string()
}

/// A reqwest error as a short message without the URL.
pub(crate) fn net_error(e: reqwest::Error) -> McpError {
    if e.is_timeout() {
        return McpError::Timeout;
    }
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        msg = format!("{msg}: {s}");
        src = s.source();
    }
    McpError::Connect(clean_server_text(&msg, 300))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_text_is_one_short_line() {
        assert_eq!(clean_server_text("a\nb\tc", 10), "a b c");
        assert_eq!(clean_server_text(&"x".repeat(20), 5), "xxxxx...");
    }

    #[test]
    fn transient_errors() {
        assert!(McpError::Timeout.is_transient());
        assert!(McpError::Http {
            status: 503,
            detail: String::new()
        }
        .is_transient());
        assert!(!McpError::NeedsSignIn.is_transient());
        assert!(!McpError::Http {
            status: 400,
            detail: String::new()
        }
        .is_transient());
    }
}
