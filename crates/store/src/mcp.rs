//! Store API for MCP tool calls and approvals (phase 5, migration 0003).
//!
//! Callers pass arguments already redacted; nothing here sees a secret. An
//! approval row is written when the user is asked (`pending`) and decided
//! exactly once. Every MCP call is one `tool_calls` row plus one `mcp_calls`
//! row with the structured decision, written together.

use crate::error::{Result, StoreError};
use crate::model::ToolCallRecord;
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

/// Where an approval stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
    /// The answer named other arguments or another request.
    Mismatch,
    /// The chat was stopped while waiting.
    Cancelled,
}

impl ApprovalStatus {
    /// The value stored in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalStatus::Pending => "pending",
            ApprovalStatus::Approved => "approved",
            ApprovalStatus::Denied => "denied",
            ApprovalStatus::Expired => "expired",
            ApprovalStatus::Mismatch => "mismatch",
            ApprovalStatus::Cancelled => "cancelled",
        }
    }

    /// Parse a stored value.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => ApprovalStatus::Pending,
            "approved" => ApprovalStatus::Approved,
            "denied" => ApprovalStatus::Denied,
            "expired" => ApprovalStatus::Expired,
            "mismatch" => ApprovalStatus::Mismatch,
            "cancelled" => ApprovalStatus::Cancelled,
            _ => return None,
        })
    }
}

/// How an MCP call was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpDecision {
    /// Policy let it run without asking.
    Allowed,
    /// The user approved this exact call.
    Approved,
    /// The user said no.
    Denied,
    /// The approval came too late (or never).
    Expired,
    /// The approval named other arguments or another request.
    Mismatch,
    /// Stopped while waiting.
    Cancelled,
    /// The arguments failed the tool's schema.
    Rejected,
    /// No such tool for this workspace.
    UnknownTool,
    /// Policy refused it (server off, other workspace, blocked tool).
    PolicyDenied,
    /// The server could not be reached or needs sign-in; nothing was sent.
    Unavailable,
}

impl McpDecision {
    /// The value stored in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            McpDecision::Allowed => "allowed",
            McpDecision::Approved => "approved",
            McpDecision::Denied => "denied",
            McpDecision::Expired => "expired",
            McpDecision::Mismatch => "mismatch",
            McpDecision::Cancelled => "cancelled",
            McpDecision::Rejected => "rejected",
            McpDecision::UnknownTool => "unknown_tool",
            McpDecision::PolicyDenied => "policy_denied",
            McpDecision::Unavailable => "unavailable",
        }
    }

    /// Parse a stored value.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "allowed" => McpDecision::Allowed,
            "approved" => McpDecision::Approved,
            "denied" => McpDecision::Denied,
            "expired" => McpDecision::Expired,
            "mismatch" => McpDecision::Mismatch,
            "cancelled" => McpDecision::Cancelled,
            "rejected" => McpDecision::Rejected,
            "unknown_tool" => McpDecision::UnknownTool,
            "policy_denied" => McpDecision::PolicyDenied,
            "unavailable" => McpDecision::Unavailable,
            _ => return None,
        })
    }
}

/// A new approval request (see `littleguy_mcp::ApprovalRequest`).
#[derive(Debug, Clone)]
pub struct NewApproval<'a> {
    /// Workspace the chat is in.
    pub workspace_id: &'a str,
    /// Conversation, if any.
    pub conversation_id: Option<&'a str>,
    /// MCP server id.
    pub server_id: &'a str,
    /// Tool name on the server.
    pub tool: &'a str,
    /// `read`, `write`, `destructive` or `unknown`.
    pub class: &'a str,
    /// SHA-256 hex of the canonical arguments.
    pub args_hash: &'a str,
    /// Redacted arguments as JSON.
    pub args_redacted: &'a str,
    /// Human preview (built from redacted arguments).
    pub preview: &'a str,
    /// Consequence line.
    pub consequence: &'a str,
    /// When the user was asked, unix ms.
    pub requested_ms: i64,
    /// When the request stops counting, unix ms.
    pub expires_ms: i64,
}

/// A stored approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRecord {
    /// Id.
    pub id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Conversation, if any.
    pub conversation_id: Option<String>,
    /// MCP server id.
    pub server_id: String,
    /// Tool name on the server.
    pub tool: String,
    /// Tool class.
    pub class: String,
    /// SHA-256 hex of the canonical arguments.
    pub args_hash: String,
    /// Redacted arguments as JSON.
    pub args_redacted: String,
    /// Preview shown to the user.
    pub preview: String,
    /// Consequence line shown to the user.
    pub consequence: String,
    /// Current status.
    pub status: ApprovalStatus,
    /// Asked, unix ms.
    pub requested_ms: i64,
    /// Expiry, unix ms.
    pub expires_ms: i64,
    /// Decided, unix ms.
    pub decided_ms: Option<i64>,
}

const AP_COLS: &str = "id, workspace_id, conversation_id, server_id, tool, class, args_hash, \
     args_redacted, preview, consequence, status, requested_ms, expires_ms, decided_ms";

fn ap_row(r: &Row<'_>) -> rusqlite::Result<ApprovalRecord> {
    let status: String = r.get(10)?;
    Ok(ApprovalRecord {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        conversation_id: r.get(2)?,
        server_id: r.get(3)?,
        tool: r.get(4)?,
        class: r.get(5)?,
        args_hash: r.get(6)?,
        args_redacted: r.get(7)?,
        preview: r.get(8)?,
        consequence: r.get(9)?,
        status: ApprovalStatus::parse(&status).unwrap_or(ApprovalStatus::Denied),
        requested_ms: r.get(11)?,
        expires_ms: r.get(12)?,
        decided_ms: r.get(13)?,
    })
}

/// One MCP call to record.
#[derive(Debug, Clone)]
pub struct NewMcpCall<'a> {
    /// Workspace.
    pub workspace_id: &'a str,
    /// Conversation, if any.
    pub conversation_id: Option<&'a str>,
    /// The name the model used (`server__tool`), stored as `tool_calls.name`.
    pub model_name: &'a str,
    /// MCP server id (as claimed by the name, for unknown tools).
    pub server_id: &'a str,
    /// Tool name on the server (empty if unknown).
    pub tool: &'a str,
    /// Tool class, if the tool was known.
    pub class: Option<&'a str>,
    /// How it was decided.
    pub decision: McpDecision,
    /// The approval row, if the user was asked.
    pub approval_id: Option<&'a str>,
    /// Redacted arguments as JSON.
    pub args_redacted: &'a str,
    /// SHA-256 hex of the canonical arguments, if they were valid.
    pub args_hash: Option<&'a str>,
    /// Short result summary (no content).
    pub result_summary: &'a str,
    /// Whether the call reached the server.
    pub executed: bool,
    /// Whether it ended in an error.
    pub is_error: bool,
    /// How long the server took, if it ran.
    pub duration_ms: Option<i64>,
}

/// A recorded MCP call: the `tool_calls` row plus the MCP details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCallRecord {
    /// The general tool-call audit row.
    pub call: ToolCallRecord,
    /// MCP server id.
    pub server_id: String,
    /// Tool name on the server.
    pub tool: String,
    /// Tool class.
    pub class: Option<String>,
    /// How it was decided.
    pub decision: McpDecision,
    /// Linked approval.
    pub approval_id: Option<String>,
    /// Argument hash.
    pub args_hash: Option<String>,
    /// Reached the server.
    pub executed: bool,
    /// Ended in an error.
    pub is_error: bool,
    /// Server time.
    pub duration_ms: Option<i64>,
}

impl Store {
    /// Record that the user is being asked. Returns the stored row (status
    /// `pending`, id from [`Store::new_id`]).
    pub fn record_approval(&self, a: &NewApproval<'_>) -> Result<ApprovalRecord> {
        let id = self.new_id()?;
        self.conn().execute(
            &format!(
                "INSERT INTO approvals ({AP_COLS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', ?11, ?12, NULL)"
            ),
            params![
                id,
                a.workspace_id,
                a.conversation_id,
                a.server_id,
                a.tool,
                a.class,
                a.args_hash,
                a.args_redacted,
                a.preview,
                a.consequence,
                a.requested_ms,
                a.expires_ms
            ],
        )?;
        tracing::debug!(
            workspace = a.workspace_id,
            server = a.server_id,
            "approval requested"
        );
        self.get_approval(a.workspace_id, &id)?
            .ok_or(StoreError::NotFound("approval"))
    }

    /// Decide a pending approval. `Invalid` if it was already decided or the
    /// status is `Pending`; `NotFound` if it is not in this workspace. An
    /// approval after the expiry is refused by the database.
    pub fn decide_approval(
        &self,
        workspace_id: &str,
        id: &str,
        status: ApprovalStatus,
        now_ms: i64,
    ) -> Result<()> {
        if status == ApprovalStatus::Pending {
            return Err(crate::model::invalid("a decision cannot be 'pending'"));
        }
        let n = self.conn().execute(
            "UPDATE approvals SET status = ?3, decided_ms = ?4
             WHERE workspace_id = ?1 AND id = ?2 AND status = 'pending'",
            params![workspace_id, id, status.as_str(), now_ms],
        )?;
        if n == 0 {
            return match self.get_approval(workspace_id, id)? {
                None => Err(StoreError::NotFound("approval")),
                Some(_) => Err(crate::model::invalid("that approval is already decided")),
            };
        }
        Ok(())
    }

    /// One approval.
    pub fn get_approval(&self, workspace_id: &str, id: &str) -> Result<Option<ApprovalRecord>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {AP_COLS} FROM approvals WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                ap_row,
            )
            .optional()?)
    }

    /// Recent approvals, newest first.
    pub fn list_approvals(&self, workspace_id: &str, limit: u32) -> Result<Vec<ApprovalRecord>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {AP_COLS} FROM approvals WHERE workspace_id = ?1
             ORDER BY requested_ms DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![workspace_id, limit], ap_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Mark every approval still pending as expired (in all workspaces), for
    /// app start: a request left open by a crash never turns into a run.
    /// Returns how many were closed.
    pub fn expire_pending_approvals(&self, now_ms: i64) -> Result<usize> {
        Ok(self.conn().execute(
            "UPDATE approvals SET status = 'expired', decided_ms = max(?1, requested_ms)
             WHERE status = 'pending'",
            [now_ms],
        )?)
    }

    /// Record one MCP call: a `tool_calls` row and its `mcp_calls` details,
    /// in one transaction.
    pub fn record_mcp_call(&self, c: &NewMcpCall<'_>, now_ms: i64) -> Result<McpCallRecord> {
        self.atomically(|s| -> Result<McpCallRecord> {
            let call = s.record_tool_call(
                c.workspace_id,
                c.conversation_id,
                c.model_name,
                c.args_redacted,
                c.result_summary,
                None,
                now_ms,
            )?;
            s.conn().execute(
                "INSERT INTO mcp_calls (tool_call_id, workspace_id, server_id, tool, class, decision,
                     approval_id, args_hash, executed, is_error, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    call.id,
                    c.workspace_id,
                    c.server_id,
                    c.tool,
                    c.class,
                    c.decision.as_str(),
                    c.approval_id,
                    c.args_hash,
                    c.executed,
                    c.is_error,
                    c.duration_ms
                ],
            )?;
            Ok(McpCallRecord {
                call,
                server_id: c.server_id.to_owned(),
                tool: c.tool.to_owned(),
                class: c.class.map(str::to_owned),
                decision: c.decision,
                approval_id: c.approval_id.map(str::to_owned),
                args_hash: c.args_hash.map(str::to_owned),
                executed: c.executed,
                is_error: c.is_error,
                duration_ms: c.duration_ms,
            })
        })
    }

    /// Recent MCP calls of a workspace, newest first.
    pub fn list_mcp_calls(&self, workspace_id: &str, limit: u32) -> Result<Vec<McpCallRecord>> {
        let mut stmt = self.conn().prepare(
            "SELECT t.id, t.workspace_id, t.conversation_id, t.name, t.args, t.result_summary,
                    t.created_ms, t.undo, t.undone,
                    m.server_id, m.tool, m.class, m.decision, m.approval_id, m.args_hash,
                    m.executed, m.is_error, m.duration_ms
             FROM mcp_calls m JOIN tool_calls t ON t.id = m.tool_call_id
             WHERE m.workspace_id = ?1 AND t.workspace_id = ?1
             ORDER BY t.created_ms DESC, t.rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![workspace_id, limit], |r| {
            let decision: String = r.get(12)?;
            Ok(McpCallRecord {
                call: ToolCallRecord {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    conversation_id: r.get(2)?,
                    name: r.get(3)?,
                    args: r.get(4)?,
                    result_summary: r.get(5)?,
                    created_ms: r.get(6)?,
                    undo: r.get(7)?,
                    undone: r.get::<_, i64>(8)? != 0,
                },
                server_id: r.get(9)?,
                tool: r.get(10)?,
                class: r.get(11)?,
                decision: McpDecision::parse(&decision).unwrap_or(McpDecision::Denied),
                approval_id: r.get(13)?,
                args_hash: r.get(14)?,
                executed: r.get::<_, i64>(15)? != 0,
                is_error: r.get::<_, i64>(16)? != 0,
                duration_ms: r.get(17)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GENERAL_WORKSPACE as WS;

    const H: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const H2: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn approval<'a>(ws: &'a str, hash: &'a str) -> NewApproval<'a> {
        NewApproval {
            workspace_id: ws,
            conversation_id: None,
            server_id: "tracker",
            tool: "update_issue",
            class: "write",
            args_hash: hash,
            args_redacted: r#"{"id":7}"#,
            preview: "tracker / update_issue\n  id: 7",
            consequence: "This changes data on tracker.",
            requested_ms: 1_000,
            expires_ms: 2_000,
        }
    }

    fn call<'a>(
        decision: McpDecision,
        approval_id: Option<&'a str>,
        executed: bool,
    ) -> NewMcpCall<'a> {
        NewMcpCall {
            workspace_id: WS,
            conversation_id: None,
            model_name: "tracker__update_issue",
            server_id: "tracker",
            tool: "update_issue",
            class: Some("write"),
            decision,
            approval_id,
            args_redacted: r#"{"id":7}"#,
            args_hash: Some(H),
            result_summary: "ok",
            executed,
            is_error: false,
            duration_ms: Some(5),
        }
    }

    #[test]
    fn approvals_are_decided_once_and_in_time() {
        let s = Store::open_in_memory().unwrap();
        let a = s.record_approval(&approval(WS, H)).unwrap();
        assert_eq!(a.status, ApprovalStatus::Pending);
        assert_eq!(a.id.len(), 32);
        assert!(s
            .decide_approval(WS, &a.id, ApprovalStatus::Pending, 1_500)
            .is_err());
        // An approval recorded after the expiry is refused by the schema.
        assert!(s
            .decide_approval(WS, &a.id, ApprovalStatus::Approved, 2_500)
            .is_err());
        s.decide_approval(WS, &a.id, ApprovalStatus::Approved, 1_500)
            .unwrap();
        assert!(matches!(
            s.decide_approval(WS, &a.id, ApprovalStatus::Denied, 1_600),
            Err(StoreError::Invalid(_))
        ));
        let got = s.get_approval(WS, &a.id).unwrap().unwrap();
        assert_eq!(got.status, ApprovalStatus::Approved);
        assert_eq!(got.decided_ms, Some(1_500));
        assert!(s
            .conn()
            .execute("UPDATE approvals SET args_hash = ?1", [H2])
            .is_err());
        assert!(matches!(
            s.decide_approval(WS, "nope", ApprovalStatus::Denied, 1),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn workspace_isolation() {
        let s = Store::open_in_memory().unwrap();
        s.create_workspace("other", "Other").unwrap();
        let a = s.record_approval(&approval(WS, H)).unwrap();
        assert!(s.get_approval("other", &a.id).unwrap().is_none());
        assert!(matches!(
            s.decide_approval("other", &a.id, ApprovalStatus::Denied, 1_500),
            Err(StoreError::NotFound(_))
        ));
        assert!(s.list_approvals("other", 10).unwrap().is_empty());
        // An MCP call in another workspace cannot point at this approval.
        s.decide_approval(WS, &a.id, ApprovalStatus::Approved, 1_500)
            .unwrap();
        let mut c = call(McpDecision::Approved, Some(&a.id), true);
        c.workspace_id = "other";
        assert!(s.record_mcp_call(&c, 3_000).is_err());
        assert!(
            s.list_tool_calls("other", 10).unwrap().is_empty(),
            "rolled back"
        );
    }

    #[test]
    fn mcp_calls_record_decisions_with_invariants() {
        let s = Store::open_in_memory().unwrap();
        let denied = s
            .record_mcp_call(&call(McpDecision::Denied, None, false), 3_000)
            .unwrap();
        assert_eq!(denied.call.name, "tracker__update_issue");
        // A denied call cannot be marked as executed.
        assert!(s
            .record_mcp_call(&call(McpDecision::Denied, None, true), 3_000)
            .is_err());
        // "approved" needs a matching approved approval.
        assert!(s
            .record_mcp_call(&call(McpDecision::Approved, None, true), 3_000)
            .is_err());
        let a = s.record_approval(&approval(WS, H)).unwrap();
        assert!(
            s.record_mcp_call(&call(McpDecision::Approved, Some(&a.id), true), 3_000)
                .is_err(),
            "still pending"
        );
        s.decide_approval(WS, &a.id, ApprovalStatus::Approved, 1_500)
            .unwrap();
        let b = s.record_approval(&approval(WS, H2)).unwrap();
        s.decide_approval(WS, &b.id, ApprovalStatus::Approved, 1_500)
            .unwrap();
        assert!(
            s.record_mcp_call(&call(McpDecision::Approved, Some(&b.id), true), 3_000)
                .is_err(),
            "approval for other arguments"
        );
        let ok = s
            .record_mcp_call(&call(McpDecision::Approved, Some(&a.id), true), 4_000)
            .unwrap();
        let list = s.list_mcp_calls(WS, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], ok);
        assert_eq!(list[1].decision, McpDecision::Denied);
        assert!(!list[1].executed);
        assert_eq!(s.list_tool_calls(WS, 10).unwrap().len(), 2);
        assert!(s
            .conn()
            .execute("UPDATE mcp_calls SET executed = 1", [])
            .is_err());
    }

    #[test]
    fn pending_approvals_expire_at_start() {
        let s = Store::open_in_memory().unwrap();
        let a = s.record_approval(&approval(WS, H)).unwrap();
        let b = s.record_approval(&approval(WS, H2)).unwrap();
        s.decide_approval(WS, &b.id, ApprovalStatus::Denied, 1_100)
            .unwrap();
        assert_eq!(s.expire_pending_approvals(9_000).unwrap(), 1);
        assert_eq!(
            s.get_approval(WS, &a.id).unwrap().unwrap().status,
            ApprovalStatus::Expired
        );
        assert_eq!(
            s.get_approval(WS, &b.id).unwrap().unwrap().status,
            ApprovalStatus::Denied
        );
    }

    #[test]
    fn deleting_a_conversation_keeps_the_audit() {
        let s = Store::open_in_memory().unwrap();
        let conv = s.create_conversation(WS, "c", 1).unwrap();
        let mut ap = approval(WS, H);
        ap.conversation_id = Some(&conv.id);
        let a = s.record_approval(&ap).unwrap();
        s.decide_approval(WS, &a.id, ApprovalStatus::Denied, 1_200)
            .unwrap();
        assert!(s.delete_conversation(WS, &conv.id).unwrap());
        let got = s.get_approval(WS, &a.id).unwrap().unwrap();
        assert_eq!(got.conversation_id, None);
        assert_eq!(got.status, ApprovalStatus::Denied);
    }
}
