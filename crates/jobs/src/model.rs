//! What a job does, which tools it may use, and what the app shows.

use littleguy_store::JobActionKind;
use serde::{Deserialize, Serialize};

/// Longest prompt a job may carry.
pub const MAX_PROMPT_CHARS: usize = 4000;

/// What a job does when it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum JobAction {
    /// The app sends this text to the model, with the job's tool scope.
    Prompt(String),
    /// Computed locally with `littleguy_work` (see [`crate::run_builtin`]).
    Builtin(Builtin),
    /// Run this script (id) from the library; it must be approved.
    Script(String),
}

/// A built-in job, computed without the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "range", rename_all = "snake_case")]
pub enum Builtin {
    /// The workspace agenda, as `/agenda` shows it.
    Agenda,
    /// A report draft, as `/report <range>` (week, last week, month, ...).
    Report(String),
    /// Today's digest saved in the journal, as `/digest save`.
    Digest,
}

impl JobAction {
    /// The stored kind.
    pub fn kind(&self) -> JobActionKind {
        match self {
            JobAction::Prompt(_) => JobActionKind::Prompt,
            JobAction::Builtin(_) => JobActionKind::Builtin,
            JobAction::Script(_) => JobActionKind::Script,
        }
    }

    /// The script id of a script action.
    pub fn script_id(&self) -> Option<&str> {
        match self {
            JobAction::Script(id) => Some(id),
            _ => None,
        }
    }

    /// Stored form.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Read a stored action.
    pub fn from_json(s: &str) -> Result<JobAction, String> {
        serde_json::from_str(s).map_err(|e| format!("damaged job action: {e}"))
    }
}

/// Which tools the model may call while running a prompt job. The app
/// filters the tool list with [`ToolScope::allows`]; calls that need
/// approval still need it (an unattended run stops there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", content = "tools", rename_all = "snake_case")]
pub enum ToolScope {
    /// No tools: the model only writes text.
    None,
    /// Tools the app classes as read-only (default).
    #[default]
    ReadOnly,
    /// Exactly these tool names (read-only or not).
    Tools(Vec<String>),
}

impl ToolScope {
    /// May the job's model call `name`? `read_only` is the app's own
    /// classification of that tool (never the tool's self-description).
    pub fn allows(&self, name: &str, read_only: bool) -> bool {
        match self {
            ToolScope::None => false,
            ToolScope::ReadOnly => read_only,
            ToolScope::Tools(list) => list.iter().any(|t| t == name),
        }
    }

    /// Stored form.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"kind":"none"}"#.into())
    }

    /// Read a stored scope; anything unreadable is [`ToolScope::None`].
    pub fn from_json(s: &str) -> ToolScope {
        serde_json::from_str(s).unwrap_or(ToolScope::None)
    }

    /// "no tools", "read-only tools", "tools: a, b".
    pub fn describe(&self) -> String {
        match self {
            ToolScope::None => "no tools".into(),
            ToolScope::ReadOnly => "read-only tools".into(),
            ToolScope::Tools(list) if list.is_empty() => "no tools".into(),
            ToolScope::Tools(list) => format!("tools: {}", list.join(", ")),
        }
    }
}

/// A notification the app may show for a finished run. The app decides how
/// (tray balloon, bubble); quiet mode has already been applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// One line, plain text.
    pub title: String,
    /// A few lines, plain text.
    pub body: String,
    /// Shown even in quiet mode.
    pub critical: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shapes() {
        let a = JobAction::Prompt("check PRs".into());
        assert_eq!(a.to_json(), r#"{"kind":"prompt","value":"check PRs"}"#);
        let b = JobAction::Builtin(Builtin::Report("last week".into()));
        assert_eq!(
            b.to_json(),
            r#"{"kind":"builtin","value":{"name":"report","range":"last week"}}"#
        );
        assert_eq!(JobAction::from_json(&b.to_json()).unwrap(), b);
        let c = JobAction::Builtin(Builtin::Agenda);
        assert_eq!(JobAction::from_json(&c.to_json()).unwrap(), c);
        let d = JobAction::Builtin(Builtin::Digest);
        assert_eq!(
            d.to_json(),
            r#"{"kind":"builtin","value":{"name":"digest"}}"#
        );
        assert_eq!(JobAction::from_json(&d.to_json()).unwrap(), d);
        assert_eq!(ToolScope::ReadOnly.to_json(), r#"{"kind":"read_only"}"#);
        assert_eq!(ToolScope::from_json("garbage"), ToolScope::None);
        let t = ToolScope::Tools(vec!["agenda".into()]);
        assert_eq!(ToolScope::from_json(&t.to_json()), t);
        assert!(t.allows("agenda", false));
        assert!(!t.allows("search", true));
        assert!(ToolScope::ReadOnly.allows("search", true));
        assert!(!ToolScope::ReadOnly.allows("task_create", false));
        assert!(!ToolScope::None.allows("search", true));
    }
}
