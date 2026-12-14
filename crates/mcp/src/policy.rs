//! What a remote tool call needs before it runs (plan section 5, ADR 0006).
//!
//! Default: **reads run, changes ask.** A tool runs without a card when
//!
//! - it *looks read-only* and the server's "Let it read without asking"
//!   (`allow_reads`, on by default) is on. Read-only means: no write or
//!   destructive word in its name, no `destructiveHint: true`, no
//!   `readOnlyHint: false`, and either a read name (get, list, search, ...)
//!   or `readOnlyHint: true`; or
//! - the user listed it in `always_allow`, and it does not look destructive.
//!
//! Everything else asks: anything named like a write (create, update, send,
//! ...), anything the server marks as writing, and tools that give no clue
//! either way. Annotations can make a decision stricter (`destructiveHint:
//! true` makes a tool destructive, `readOnlyHint: false` a write), and
//! `readOnlyHint: true` never outweighs a write or delete word in the name.
//! (Changed 2026-12-10 at the owner's request; until then a read needed both
//! the hint and a read name, and `allow_reads` was off by default.) Destructive tools (delete,
//! remove, ... in the name, or `destructiveHint: true`) always ask, whatever
//! the config says. Tools in `deny_tools` are never offered or run. A server
//! that is off, or not bound to the current workspace, is denied outright.

use littleguy_core::config::McpServer;

use crate::protocol::ToolAnnotations;

/// What kind of effect a tool appears to have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolClass {
    /// Looks read-only: a read name or `readOnlyHint: true`, and nothing
    /// that says it writes.
    Read,
    /// Changes something (create, update, send, ...).
    Write,
    /// May delete or overwrite (delete, remove, ..., or `destructiveHint`).
    Destructive,
    /// Not enough to tell.
    Unknown,
}

impl ToolClass {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolClass::Read => "read",
            ToolClass::Write => "write",
            ToolClass::Destructive => "destructive",
            ToolClass::Unknown => "unknown",
        }
    }
}

/// The policy's answer for one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    /// Runs without asking.
    Allow,
    /// Runs only with the user's approval of this exact call.
    Ask,
    /// Never runs. The reason is shown to the model and the user.
    Deny(String),
}

const READ_WORDS: &[&str] = &[
    "get", "list", "search", "find", "read", "fetch", "query", "show", "view", "describe",
    "lookup", "count", "browse", "inspect", "retrieve", "whoami",
];

const DESTRUCTIVE_WORDS: &[&str] = &[
    "delete",
    "remove",
    "rm",
    "del",
    "destroy",
    "drop",
    "purge",
    "erase",
    "wipe",
    "truncate",
    "revoke",
    "reset",
    "overwrite",
    "clear",
    "kill",
    "terminate",
    "uninstall",
    "unpublish",
    "force",
    "prune",
    "expunge",
    "shred",
];

const WRITE_WORDS: &[&str] = &[
    "create",
    "add",
    "new",
    "insert",
    "update",
    "edit",
    "modify",
    "set",
    "put",
    "post",
    "patch",
    "write",
    "save",
    "upload",
    "push",
    "merge",
    "commit",
    "send",
    "publish",
    "assign",
    "unassign",
    "transition",
    "move",
    "rename",
    "copy",
    "comment",
    "reply",
    "approve",
    "reject",
    "close",
    "reopen",
    "open",
    "lock",
    "unlock",
    "label",
    "tag",
    "star",
    "fork",
    "run",
    "execute",
    "exec",
    "invoke",
    "trigger",
    "dispatch",
    "apply",
    "start",
    "stop",
    "restart",
    "deploy",
    "install",
    "enable",
    "disable",
    "grant",
    "share",
    "invite",
    "submit",
    "cancel",
    "resolve",
    "link",
    "archive",
];

/// Lower-case words of a tool name, split on `_ - . /`, spaces and camelCase.
pub fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Classify a tool by its name and annotations (see the module docs).
pub fn classify(name: &str, a: &ToolAnnotations) -> ToolClass {
    let words = name_words(name);
    let has = |set: &[&str]| words.iter().any(|w| set.contains(&w.as_str()));
    let destructive = has(DESTRUCTIVE_WORDS);
    let write = has(WRITE_WORDS);
    let read = has(READ_WORDS);
    if destructive || a.destructive_hint == Some(true) {
        ToolClass::Destructive
    } else if write || a.read_only_hint == Some(false) {
        ToolClass::Write
    } else if read || a.read_only_hint == Some(true) {
        ToolClass::Read
    } else {
        ToolClass::Unknown
    }
}

/// Whether an approval card may offer "always allow" for this tool: anything
/// that does not look destructive (2026-12-14, at the owner's request: after
/// the first approval, writes may run without asking too). Choosing it puts
/// the tool in the server's `always_allow`, which never covers a tool that
/// looks destructive, so those keep a card for every call. Settings lists the
/// always-allowed tools of each server and can make them ask again.
pub fn offers_always(class: ToolClass) -> bool {
    class != ToolClass::Destructive
}

/// Whether a tool looks like it only reads: it classified as
/// [`ToolClass::Read`], or nothing marks it as a write ([`ToolClass::Unknown`])
/// and its name is a read (get, list, search, ...). Used where "always" means
/// a whole place (a website or folder), which only reads may earn.
pub fn reads_only(tool: &str, class: ToolClass) -> bool {
    match class {
        ToolClass::Read => true,
        ToolClass::Unknown => name_words(tool)
            .iter()
            .any(|w| READ_WORDS.contains(&w.as_str())),
        ToolClass::Write | ToolClass::Destructive => false,
    }
}

/// Whether `tool` is hidden from the model by the server's config.
pub fn is_denied(cfg: &McpServer, tool: &str) -> bool {
    cfg.deny_tools.iter().any(|t| t == tool)
}

/// Decide one call. `workspace_id` is the workspace the chat is in.
pub fn decide(cfg: &McpServer, workspace_id: &str, tool: &str, class: ToolClass) -> PolicyDecision {
    if !cfg.enabled {
        return PolicyDecision::Deny(format!("the server {} is turned off", cfg.id));
    }
    if !cfg.allowed_in(workspace_id) {
        return PolicyDecision::Deny(format!(
            "the server {} is not available in this workspace",
            cfg.id
        ));
    }
    if is_denied(cfg, tool) {
        return PolicyDecision::Deny(format!("{} is blocked in Settings", tool));
    }
    match class {
        ToolClass::Destructive => PolicyDecision::Ask,
        ToolClass::Read if cfg.allow_reads => PolicyDecision::Allow,
        _ if cfg.always_allow.iter().any(|t| t == tool) => PolicyDecision::Allow,
        _ => PolicyDecision::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(ro: Option<bool>, destructive: Option<bool>) -> ToolAnnotations {
        ToolAnnotations {
            read_only_hint: ro,
            destructive_hint: destructive,
            ..Default::default()
        }
    }

    fn server() -> McpServer {
        McpServer {
            id: "tracker".into(),
            url: Some("https://mcp.example.invalid".into()),
            enabled: true,
            workspaces: vec!["general".into()],
            ..Default::default()
        }
    }

    #[test]
    fn always_is_offered_for_all_but_deletes() {
        assert!(offers_always(ToolClass::Read));
        assert!(offers_always(ToolClass::Unknown));
        assert!(offers_always(ToolClass::Write));
        assert!(!offers_always(ToolClass::Destructive));
        assert!(!offers_always(classify(
            "get_issue",
            &ann(None, Some(true))
        )));
    }

    #[test]
    fn reads_only_for_places() {
        assert!(reads_only("search_issues", ToolClass::Read));
        // No hint from the server, but a read name and no write word.
        assert!(reads_only("get_issue", ToolClass::Unknown));
        assert!(reads_only("listPullRequests", ToolClass::Unknown));
        assert!(!reads_only("frobnicate", ToolClass::Unknown));
        assert!(!reads_only("get_issue", ToolClass::Write));
        assert!(!reads_only("list_and_delete", ToolClass::Destructive));
        for (name, ann) in [
            ("get_or_create_issue", ann(None, None)),
            ("search_issues", ann(Some(false), None)),
            ("get_issue", ann(None, Some(true))),
        ] {
            assert!(!reads_only(name, classify(name, &ann)), "{name}");
        }
    }

    #[test]
    fn words() {
        assert_eq!(name_words("getIssue"), ["get", "issue"]);
        assert_eq!(
            name_words("list_pull-requests.v2"),
            ["list", "pull", "requests", "v2"]
        );
        assert_eq!(name_words("HTTPGet"), ["httpget"]);
    }

    #[test]
    fn classification_of_reads() {
        let ro = ann(Some(true), None);
        assert_eq!(classify("search_issues", &ro), ToolClass::Read);
        // A read name is enough, and so is the server's read-only hint.
        assert_eq!(classify("search_issues", &ann(None, None)), ToolClass::Read);
        assert_eq!(classify("weather", &ro), ToolClass::Read, "hint alone");
        // No clue either way: it asks.
        assert_eq!(classify("weather", &ann(None, None)), ToolClass::Unknown);
        // A lying hint cannot make a write or a delete a read.
        assert_eq!(classify("create_issue", &ro), ToolClass::Write);
        assert_eq!(classify("delete_issue", &ro), ToolClass::Destructive);
        assert_eq!(classify("get_and_update", &ro), ToolClass::Write);
        assert_eq!(
            classify("issueDelete", &ann(None, None)),
            ToolClass::Destructive
        );
        // Hints make things stricter.
        assert_eq!(
            classify("get_issue", &ann(Some(true), Some(true))),
            ToolClass::Destructive
        );
        assert_eq!(
            classify("frobnicate", &ann(Some(false), None)),
            ToolClass::Write
        );
        assert_eq!(
            classify("list_items", &ann(Some(false), None)),
            ToolClass::Write
        );
    }

    #[test]
    fn by_default_reads_run_and_everything_else_asks() {
        let s = server();
        assert!(s.allow_reads, "on by default");
        assert_eq!(
            decide(&s, "general", "search", ToolClass::Read),
            PolicyDecision::Allow
        );
        for c in [ToolClass::Write, ToolClass::Destructive, ToolClass::Unknown] {
            assert_eq!(decide(&s, "general", "t", c), PolicyDecision::Ask, "{c:?}");
        }
    }

    #[test]
    fn turning_reads_off_makes_them_ask() {
        let mut s = server();
        s.allow_reads = false;
        assert_eq!(
            decide(&s, "general", "search", ToolClass::Read),
            PolicyDecision::Ask
        );
        s.allow_reads = true;
        assert_eq!(
            decide(&s, "general", "search", ToolClass::Read),
            PolicyDecision::Allow
        );
        assert_eq!(
            decide(&s, "general", "x", ToolClass::Unknown),
            PolicyDecision::Ask
        );
        assert_eq!(
            decide(&s, "general", "x", ToolClass::Write),
            PolicyDecision::Ask
        );
    }

    #[test]
    fn always_allow_never_covers_destructive() {
        let mut s = server();
        s.always_allow = vec!["add_comment".into(), "delete_issue".into()];
        assert_eq!(
            decide(&s, "general", "add_comment", ToolClass::Write),
            PolicyDecision::Allow
        );
        assert_eq!(
            decide(&s, "general", "delete_issue", ToolClass::Destructive),
            PolicyDecision::Ask
        );
    }

    #[test]
    fn workspace_binding_and_deny_list() {
        let mut s = server();
        s.allow_reads = true;
        assert!(matches!(
            decide(&s, "other-ws", "search", ToolClass::Read),
            PolicyDecision::Deny(_)
        ));
        s.deny_tools = vec!["search".into()];
        assert!(matches!(
            decide(&s, "general", "search", ToolClass::Read),
            PolicyDecision::Deny(_)
        ));
        s.enabled = false;
        assert!(matches!(
            decide(&s, "general", "x", ToolClass::Read),
            PolicyDecision::Deny(_)
        ));
    }
}
