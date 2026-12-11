//! What a call to a connected tool server (Jira, GitHub, a wiki, ...) was,
//! worked out from the tool's name: servers name the same thing differently
//! (`create_pull_request`, `jira_transition_issue`, `addCommentToJiraIssue`).
//!
//! The name only decides how many points a call is worth. Whether a call
//! may run is decided elsewhere (the MCP policy), before any of this.

use littleguy_store::XpKind;

/// XP for one, and how many a day earn it (more are still counted).
pub(crate) fn worth(kind: XpKind) -> (u32, u64) {
    match kind {
        XpKind::PullRequest => (20, 5),
        XpKind::Merge => (20, 5),
        XpKind::Review => (15, 8),
        XpKind::Page => (10, 5),
        XpKind::Ticket => (8, 10),
        XpKind::Code => (6, 10),
        XpKind::TicketUpdate => (5, 15),
        XpKind::Comment => (4, 15),
        XpKind::Tool => (2, 20),
        _ => (1, 25), // Lookup
    }
}

/// The kind of thing a tool call did. `class` is the audit's (`read`,
/// `write`, ...) and `args` its arguments as JSON. `None` for a delete and
/// the like: nobody should be tempted to delete things for points.
pub fn kind_of(tool: &str, class: &str, args: &str) -> Option<XpKind> {
    match class {
        "read" => return Some(XpKind::Lookup),
        "destructive" => return None,
        _ => {}
    }
    let mut words = words(tool);
    let first = words.first().cloned().unwrap_or_default();
    // Some servers have one tool for several things, told apart by an
    // argument: `issue_write` with `"method":"create"`.
    words.extend(method(args).map(|m| self::words(&m)).unwrap_or_default());
    let has = |set: &[&str]| words.iter().any(|w| set.contains(&w.as_str()));

    let create = has(&["create", "new", "open", "raise"]);
    let pull_request =
        has(&["pr", "prs", "mr"]) || (has(&["pull", "merge"]) && has(&["request", "requests"]));

    Some(if first == "request" {
        // Asking for a review isn't giving one.
        XpKind::Tool
    } else if has(&["comment", "comments", "reply"]) {
        XpKind::Comment
    } else if has(&["review", "reviews"]) || (pull_request && has(&["approve"])) {
        XpKind::Review
    } else if pull_request {
        // "merge_pull_request", "accept_merge_request"; not
        // "create_merge_request".
        if first == "merge" || has(&["accept"]) || (has(&["merge"]) && has(&["pull", "pr"])) {
            XpKind::Merge
        } else if create {
            XpKind::PullRequest
        } else {
            XpKind::Code
        }
    } else if has(&[
        "issue", "issues", "ticket", "tickets", "jira", "story", "epic", "bug", "subtask",
    ]) {
        let side = [
            "link",
            "worklog",
            "attachment",
            "label",
            "watcher",
            "sprint",
            "transition",
        ];
        if create && !has(&side) {
            XpKind::Ticket
        } else {
            XpKind::TicketUpdate
        }
    } else if has(&["page", "pages", "confluence", "wiki", "document", "doc"]) {
        XpKind::Page
    } else if has(&[
        "file",
        "files",
        "branch",
        "commit",
        "push",
        "gist",
        "repo",
        "repository",
        "release",
        "tag",
    ]) {
        XpKind::Code
    } else {
        XpKind::Tool
    })
}

/// The `"method"` argument, if there is one.
fn method(args: &str) -> Option<String> {
    let (_, rest) = args.split_once("\"method\":\"")?;
    let (m, _) = rest.split_once('"')?;
    Some(m.to_string())
}

/// Lower-case words of a name, split on punctuation and camelCase.
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut lower = false;
    for c in name.chars() {
        let breaks = !c.is_alphanumeric() || (c.is_uppercase() && lower);
        if breaks && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
        if c.is_alphanumeric() {
            cur.extend(c.to_lowercase());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Whether a message mentions work by its number or address: a ticket key
/// (`ABC-123`), or a link to an issue or pull request.
pub fn mentions_work(text: &str) -> bool {
    let key = |w: &str| {
        let Some((a, b)) = w.split_once('-') else {
            return false;
        };
        let letters = (2..=10).contains(&a.len())
            && a.starts_with(|c: char| c.is_ascii_uppercase())
            && a.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        letters && (1..=6).contains(&b.len()) && b.chars().all(|c| c.is_ascii_digit())
    };
    let link = |w: &str| {
        w.starts_with("http")
            && ["/pull/", "/issues/", "/merge_requests/", "/browse/"]
                .iter()
                .any(|p| w.contains(p))
    };
    text.split_whitespace().any(|w| {
        link(w)
            || w.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .any(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_tool_names() {
        use XpKind::*;
        for (tool, want) in [
            // GitHub
            ("create_pull_request", PullRequest),
            ("merge_pull_request", Merge),
            ("pull_request_review_write", Review),
            ("create_pull_request_review", Review),
            ("add_comment_to_pending_review", Comment),
            ("request_copilot_review", Tool),
            ("update_pull_request", Code),
            ("create_issue", Ticket),
            ("add_issue_comment", Comment),
            ("update_issue", TicketUpdate),
            ("create_branch", Code),
            ("push_files", Code),
            ("create_or_update_file", Code),
            // GitLab
            ("create_merge_request", PullRequest),
            ("accept_merge_request", Merge),
            ("merge_merge_request", Merge),
            ("approve_merge_request", Review),
            // Jira and Confluence
            ("createJiraIssue", Ticket),
            ("jira_create_issue", Ticket),
            ("transitionJiraIssue", TicketUpdate),
            ("jira_transition_issue", TicketUpdate),
            ("editJiraIssue", TicketUpdate),
            ("addWorklogToJiraIssue", TicketUpdate),
            ("jira_create_issue_link", TicketUpdate),
            ("addCommentToJiraIssue", Comment),
            ("createConfluencePage", Page),
            ("updateConfluencePage", Page),
            ("createConfluenceFooterComment", Comment),
            // Something else
            ("send_invoice", Tool),
        ] {
            assert_eq!(kind_of(tool, "write", "{}"), Some(want), "{tool}");
        }
        assert_eq!(kind_of("getJiraIssue", "read", "{}"), Some(Lookup));
        assert_eq!(kind_of("delete_issue", "destructive", "{}"), None);
        // One tool, several uses.
        let m = |m: &str| {
            kind_of(
                "issue_write",
                "write",
                &format!(r#"{{"method":"{m}","x":1}}"#),
            )
        };
        assert_eq!(m("create"), Some(Ticket));
        assert_eq!(m("update"), Some(TicketUpdate));
    }

    #[test]
    fn work_by_its_number() {
        for yes in [
            "what's up with OPS-1234?",
            "(ABC2-7)",
            "https://example.com/org/repo/pull/12",
            "see https://example.com/browse/OPS-1",
        ] {
            assert!(mentions_work(yes), "{yes}");
        }
        for no in [
            "hello",
            "well-known",
            "A-1",
            "abc-12",
            "ABC-",
            "3-4",
            "/pull/1",
        ] {
            assert!(!mentions_work(no), "{no}");
        }
    }
}
