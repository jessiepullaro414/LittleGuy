//! Approval of one exact tool call.
//!
//! The executor builds an [`ApprovalRequest`] (normalized arguments, their
//! hash, a preview and a consequence line, an expiry) and hands it to the
//! app's [`ApprovalGate`], which asks the user. The answer only counts if it
//! names this request and this argument hash, and arrives before the expiry;
//! anything else is a denial. Nothing the model writes can produce a
//! [`Decision`]: the gate is the app's UI, and the executor never reuses an
//! approval for a later call.

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::policy::ToolClass;
use crate::util::{canonical_json, redact_json, sha256_hex};

/// Default time the user has to answer.
pub const DEFAULT_APPROVAL_TTL_MS: i64 = 5 * 60 * 1000;
const PREVIEW_VALUE_CHARS: usize = 300;
const PREVIEW_MAX_CHARS: usize = 2400;

/// One call waiting for the user.
#[derive(Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    /// Random id; the decision must name it.
    pub id: String,
    pub workspace_id: String,
    pub conversation_id: Option<String>,
    /// Server id from the config.
    pub server_id: String,
    /// The tool's name on the server.
    pub tool: String,
    /// The tool's display title, if the server gave one (untrusted text).
    pub tool_title: Option<String>,
    /// The name the model used (`server__tool`).
    pub model_name: String,
    pub class: ToolClass,
    /// The exact arguments that will be sent: canonical JSON (keys sorted,
    /// no whitespace). Not redacted: this is what the user approves.
    pub arguments: String,
    /// SHA-256 (hex) of `arguments`.
    pub args_hash: String,
    /// A readable summary: server and tool, then one line per argument,
    /// secrets hidden, long values cut (with a note saying so).
    pub preview: String,
    /// One sentence on what approving means.
    pub consequence: String,
    pub requested_ms: i64,
    /// After this instant an approval no longer counts.
    pub expires_ms: i64,
}

impl std::fmt::Debug for ApprovalRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Arguments can hold work data: show only their size and hash.
        f.debug_struct("ApprovalRequest")
            .field("id", &self.id)
            .field("server_id", &self.server_id)
            .field("tool", &self.tool)
            .field("class", &self.class)
            .field("arguments_len", &self.arguments.len())
            .field("args_hash", &self.args_hash)
            .field("expires_ms", &self.expires_ms)
            .finish_non_exhaustive()
    }
}

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Run this call: must echo the request's id and argument hash.
    Approve {
        request_id: String,
        args_hash: String,
    },
    /// Do not run it.
    Deny,
}

impl Decision {
    /// Approve exactly `req`.
    pub fn approve(req: &ApprovalRequest) -> Decision {
        Decision::Approve {
            request_id: req.id.clone(),
            args_hash: req.args_hash.clone(),
        }
    }
}

/// What the executor concluded from a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Approved,
    Denied,
    /// Answered (or still open) after `expires_ms`: treated as a denial.
    Expired,
    /// The approval named another request or other arguments.
    Mismatch,
    /// The chat was stopped while waiting.
    Cancelled,
}

impl ApprovalOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalOutcome::Approved => "approved",
            ApprovalOutcome::Denied => "denied",
            ApprovalOutcome::Expired => "expired",
            ApprovalOutcome::Mismatch => "mismatch",
            ApprovalOutcome::Cancelled => "cancelled",
        }
    }
}

/// Implemented by the app (a card in the chat bubble). Called on a worker
/// thread, blocking until the user answers. It must return by
/// `req.expires_ms` and as soon as `cancel` fires (the user pressed Stop);
/// an answer after the expiry is treated as a denial anyway.
pub trait ApprovalGate: Send + Sync {
    fn decide(&self, req: &ApprovalRequest, cancel: &CancellationToken) -> Decision;
}

/// A gate that refuses everything (no UI attached, or a background job).
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyAll;

impl ApprovalGate for DenyAll {
    fn decide(&self, _: &ApprovalRequest, _: &CancellationToken) -> Decision {
        Decision::Deny
    }
}

/// Judge a decision against its request.
pub fn judge(
    req: &ApprovalRequest,
    decision: &Decision,
    now_ms: i64,
    cancelled: bool,
) -> ApprovalOutcome {
    if cancelled {
        return ApprovalOutcome::Cancelled;
    }
    match decision {
        Decision::Deny => ApprovalOutcome::Denied,
        Decision::Approve {
            request_id,
            args_hash,
        } => {
            if now_ms > req.expires_ms {
                ApprovalOutcome::Expired
            } else if request_id != &req.id || args_hash != &req.args_hash {
                ApprovalOutcome::Mismatch
            } else {
                ApprovalOutcome::Approved
            }
        }
    }
}

/// The arguments as they will be sent, and their hash.
pub fn normalize(args: &Value) -> (String, String) {
    let c = canonical_json(args);
    let h = sha256_hex(c.as_bytes());
    (c, h)
}

/// A readable preview of a call (secrets hidden).
pub fn preview(server_id: &str, tool: &str, args: &Value) -> String {
    let mut out = format!("{server_id} / {tool}");
    let red = redact_json(args);
    if let Value::Object(m) = &red {
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        if keys.is_empty() {
            out.push_str("\n  (no arguments)");
        }
        for k in keys {
            let v = &m[k.as_str()];
            let text = match v {
                Value::String(s) => s.clone(),
                other => canonical_json(other),
            };
            let text: String = text
                .chars()
                .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                .collect::<String>()
                .replace('\n', " / ");
            let n = text.chars().count();
            let shown: String = text.chars().take(PREVIEW_VALUE_CHARS).collect();
            out.push_str(&format!("\n  {}: {shown}", k.replace(['\n', '\r'], " ")));
            if n > PREVIEW_VALUE_CHARS {
                out.push_str(&format!(
                    " (+{} more characters not shown)",
                    n - PREVIEW_VALUE_CHARS
                ));
            }
            if out.chars().count() > PREVIEW_MAX_CHARS {
                out.push_str("\n  ... (more arguments; see the full arguments)");
                break;
            }
        }
    }
    out
}

/// One sentence on what approving means.
pub fn consequence(server_id: &str, class: ToolClass) -> String {
    match class {
        ToolClass::Read => format!("This reads data from {server_id} and gives it to the model."),
        ToolClass::Write => format!("This changes data on {server_id}. Little Guy cannot undo it."),
        ToolClass::Destructive => {
            format!("This may delete or overwrite data on {server_id}. Little Guy cannot undo it.")
        }
        ToolClass::Unknown => format!(
            "Little Guy cannot tell what this does; it may change or delete data on {server_id}."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn req(args: &Value) -> ApprovalRequest {
        let (arguments, args_hash) = normalize(args);
        ApprovalRequest {
            id: "r1".into(),
            workspace_id: "general".into(),
            conversation_id: None,
            server_id: "tracker".into(),
            tool: "update_issue".into(),
            tool_title: None,
            model_name: "tracker__update_issue".into(),
            class: ToolClass::Write,
            arguments,
            args_hash,
            preview: String::new(),
            consequence: String::new(),
            requested_ms: 1_000,
            expires_ms: 2_000,
        }
    }

    #[test]
    fn approval_binds_to_request_hash_and_time() {
        let r = req(&json!({"id": 7, "status": "closed"}));
        assert_eq!(
            judge(&r, &Decision::approve(&r), 1_500, false),
            ApprovalOutcome::Approved
        );
        assert_eq!(
            judge(&r, &Decision::approve(&r), 2_001, false),
            ApprovalOutcome::Expired
        );
        assert_eq!(
            judge(&r, &Decision::Deny, 1_500, false),
            ApprovalOutcome::Denied
        );
        assert_eq!(
            judge(&r, &Decision::approve(&r), 1_500, true),
            ApprovalOutcome::Cancelled
        );
        let other = req(&json!({"id": 8, "status": "closed"}));
        assert_eq!(
            judge(&r, &Decision::approve(&other), 1_500, false),
            ApprovalOutcome::Mismatch
        );
        let mut wrong_id = Decision::approve(&r);
        if let Decision::Approve { request_id, .. } = &mut wrong_id {
            *request_id = "r2".into();
        }
        assert_eq!(
            judge(&r, &wrong_id, 1_500, false),
            ApprovalOutcome::Mismatch
        );
    }

    #[test]
    fn normalized_arguments_ignore_key_order() {
        let a = normalize(&json!({"b": 1, "a": [1, 2]}));
        let b = normalize(&serde_json::from_str::<Value>(r#"{ "a":[1,2], "b":1 }"#).unwrap());
        assert_eq!(a, b);
        assert_eq!(a.0, r#"{"a":[1,2],"b":1}"#);
        assert_ne!(a.1, normalize(&json!({"b": 1, "a": [2, 1]})).1);
    }

    #[test]
    fn preview_hides_secrets_and_marks_cuts() {
        let p = preview(
            "tracker",
            "update_issue",
            &json!({"id": 7, "api_token": "abc", "body": "x".repeat(400), "labels": ["a"]}),
        );
        assert!(p.starts_with("tracker / update_issue"));
        assert!(p.contains("id: 7"));
        assert!(p.contains("api_token: [redacted]") && !p.contains("abc"));
        assert!(p.contains("(+100 more characters not shown)"));
        assert!(p.contains(r#"labels: ["a"]"#));
        assert!(preview("s", "t", &json!({})).contains("(no arguments)"));
        assert!(!format!("{:?}", req(&json!({"secret_plan": "x"}))).contains("secret_plan"));
    }
}
