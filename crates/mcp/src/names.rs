//! Tool names the model sees: `<server>__<tool>`, matching
//! `^[a-zA-Z0-9_-]{1,64}$`.
//!
//! A tool whose name already fits keeps it (`jira__get_issue`). Any other
//! name (characters outside the set, or too long) becomes a sanitized prefix
//! plus 8 hex digits of the SHA-256 of the original name, so the mapping is
//! deterministic for the same name and different names stay different. In
//! the unlikely case that two tools of one server still end up with the same
//! name, the later one (by original name) gets a 16-digit hash, and if even
//! that collides it is dropped.

use std::collections::BTreeMap;

use crate::util::sha256_hex;

pub const MAX_NAME_LEN: usize = 64;
const SEP: &str = "__";

/// Whether `s` is a valid model-facing tool name.
pub fn is_valid_tool_name(s: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn hashed(server: &str, tool: &str, digits: usize) -> String {
    let h = &sha256_hex(tool.as_bytes())[..digits];
    let room = MAX_NAME_LEN - server.len() - SEP.len() - 1 - digits;
    let mut base = clean(tool);
    base.truncate(room);
    format!("{server}{SEP}{base}_{h}")
}

/// The preferred model-facing name for one tool of `server` (a config id,
/// `[a-z0-9_-]{1,32}`).
pub fn namespaced(server: &str, tool: &str) -> String {
    let direct = format!("{server}{SEP}{tool}");
    if is_valid_tool_name(&direct) {
        direct
    } else {
        hashed(server, tool, 8)
    }
}

/// Map every tool of one server to a unique model-facing name. Returns
/// (model name -> original name).
pub fn map_server_tools<'a>(
    server: &str,
    tools: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    let mut names: Vec<&str> = tools.into_iter().collect();
    names.sort_unstable();
    names.dedup();
    // Names that fit as they are first, so they never lose theirs.
    names.sort_by_key(|t| !is_valid_tool_name(&format!("{server}{SEP}{t}")));
    let mut out = BTreeMap::new();
    for t in names {
        let mut n = namespaced(server, t);
        if out.contains_key(&n) {
            n = hashed(server, t, 16);
        }
        if out.contains_key(&n) {
            tracing::warn!(server, "two MCP tools map to one name; one was left out");
            continue;
        }
        debug_assert!(is_valid_tool_name(&n));
        out.insert(n, t.to_string());
    }
    out
}

/// The server id a model-facing name claims (the part before `__`).
pub fn server_of(model_name: &str) -> Option<&str> {
    model_name.split_once(SEP).map(|(s, _)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_names_pass_through() {
        assert_eq!(namespaced("jira", "get_issue"), "jira__get_issue");
        assert_eq!(server_of("jira__get_issue"), Some("jira"));
        assert_eq!(server_of("task_create"), None);
    }

    #[test]
    fn odd_names_are_sanitized_hashed_and_stable() {
        let a = namespaced("gh", "repos.list/all");
        assert!(is_valid_tool_name(&a), "{a}");
        assert!(a.starts_with("gh__repos_list_all_"));
        assert_eq!(a, namespaced("gh", "repos.list/all"));
        // Two names that sanitize alike stay apart.
        assert_ne!(namespaced("gh", "a.b"), namespaced("gh", "a/b"));
        let long = "x".repeat(200);
        let l = namespaced(&"s".repeat(32), &long);
        assert!(is_valid_tool_name(&l) && l.len() <= 64, "{l}");
        let uni = namespaced("gh", "Suche\u{e4}ndern");
        assert!(is_valid_tool_name(&uni));
    }

    #[test]
    fn mapping_is_collision_free() {
        // A clean name that equals another tool's hashed name keeps its own.
        let hashed_ab = namespaced("gh", "a.b");
        let clean_twin = hashed_ab.trim_start_matches("gh__").to_string();
        let m = map_server_tools("gh", ["a.b", clean_twin.as_str(), "list", "list"]);
        assert_eq!(m.len(), 3);
        assert_eq!(m[&hashed_ab], clean_twin);
        let other = m.iter().find(|(_, v)| *v == "a.b").unwrap().0;
        assert!(is_valid_tool_name(other) && other != &hashed_ab);
        assert_eq!(m["gh__list"], "list");
    }
}
