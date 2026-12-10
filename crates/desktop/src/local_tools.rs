//! The model's built-in tools: Little Guy's own database, one workspace.
//!
//! The agent worker calls tools from tokio's blocking pool, so this executor
//! opens its own SQLite connection (WAL lets it sit beside the UI thread's)
//! and guards it with a mutex. Follow-up actions (a completed task to
//! celebrate) are handed back to the UI thread through `actions`.

use littleguy_agent::{ToolExecutor, ToolResult, ToolSpec};
use littleguy_jobs::ToolScope;
use littleguy_store::Store;
use littleguy_work::jiff::{tz::TimeZone, Timestamp};
use littleguy_work::Action;
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct LocalTools {
    store: Mutex<Store>,
    workspace: String,
    conversation: Option<String>,
    tz: TimeZone,
    specs: Vec<ToolSpec>,
    actions: Arc<Mutex<Vec<Action>>>,
    /// For a scheduled prompt: the tools it may use, and where to record a
    /// call that would have needed the user (the run then ends as blocked).
    scope: Option<(ToolScope, Arc<Mutex<Option<String>>>)>,
}

/// Tools that only read. A scheduled prompt with read-only tools gets these.
pub const READ_ONLY_TOOLS: &[&str] = &[
    "tasks_list",
    "inbox_list",
    "search",
    "agenda",
    "report_data",
    "jobs_list",
    "scripts_list",
];

impl LocalTools {
    pub fn open(
        db: &Path,
        workspace: &str,
        conversation: Option<&str>,
        tz: TimeZone,
        actions: Arc<Mutex<Vec<Action>>>,
    ) -> Result<Self, littleguy_store::StoreError> {
        Ok(Self {
            store: Mutex::new(Store::open(db)?),
            workspace: workspace.to_owned(),
            conversation: conversation.map(str::to_owned),
            tz,
            specs: specs(),
            actions,
            scope: None,
        })
    }

    /// Limit the tools to `scope`. A call outside it is refused and noted in
    /// `blocked`.
    pub fn scoped(mut self, scope: ToolScope, blocked: Arc<Mutex<Option<String>>>) -> Self {
        self.specs
            .retain(|s| scope.allows(&s.name, READ_ONLY_TOOLS.contains(&s.name.as_str())));
        self.scope = Some((scope, blocked));
        self
    }
}

/// The work and jobs tool lists in the agent crate's shape.
pub fn specs() -> Vec<ToolSpec> {
    littleguy_work::tool_specs()
        .into_iter()
        .chain(littleguy_jobs::tool_specs())
        .map(|s| ToolSpec {
            name: s.name,
            description: s.description,
            parameters: s.parameters,
        })
        .collect()
}

impl ToolExecutor for LocalTools {
    fn specs(&self) -> Vec<ToolSpec> {
        self.specs.clone()
    }

    fn call(&self, name: &str, args: &Value) -> ToolResult {
        if let Some((scope, blocked)) = &self.scope {
            if !scope.allows(name, READ_ONLY_TOOLS.contains(&name)) {
                if let Ok(mut b) = blocked.lock() {
                    b.get_or_insert_with(|| format!("`{name}` needs your approval"));
                }
                return ToolResult::error(
                    "This scheduled run may not use that tool; it needs the user's approval.                      Stop and say what you would have done.",
                );
            }
        }
        let Ok(store) = self.store.lock() else {
            return ToolResult::error("The local database is unavailable.");
        };
        let run = if littleguy_jobs::handles_tool(name) {
            littleguy_jobs::run_tool
        } else {
            littleguy_work::run_tool
        };
        let out = run(
            &store,
            &self.workspace,
            self.conversation.as_deref(),
            name,
            args,
            Timestamp::now(),
            &self.tz,
        );
        tracing::info!(tool = name, error = out.is_error, "local tool ran");
        if !out.actions.is_empty() {
            if let Ok(mut a) = self.actions.lock() {
                a.extend(out.actions);
            }
        }
        let r = if out.is_error {
            ToolResult::error(out.result_for_model)
        } else {
            ToolResult::ok(out.result_for_model)
        };
        if out.user_note.is_empty() {
            r
        } else {
            r.with_note(out.user_note)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn specs_match_the_work_crate_and_calls_write_to_the_workspace() {
        let dir = std::env::temp_dir().join(format!("lg-tools-{}", std::process::id()));
        let db = dir.join("t.db");
        let _ = std::fs::remove_dir_all(&dir);
        let actions = Arc::new(Mutex::new(Vec::new()));
        let t = LocalTools::open(
            &db,
            littleguy_core::GENERAL_WORKSPACE,
            None,
            TimeZone::UTC,
            actions.clone(),
        )
        .unwrap();
        assert_eq!(
            t.specs().len(),
            littleguy_work::tool_specs().len() + littleguy_jobs::tool_specs().len()
        );
        let r = t.call("task_create", &json!({ "title": "Renew the cert" }));
        assert!(!r.is_error, "{}", r.content);
        assert!(r.user_note.unwrap().contains("Renew the cert"));
        let r = t.call("no_such_tool", &json!({}));
        assert!(r.is_error);
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scoped_run_sees_and_runs_only_its_tools() {
        let dir = std::env::temp_dir().join(format!("lg-scope-{}", std::process::id()));
        let db = dir.join("t.db");
        let _ = std::fs::remove_dir_all(&dir);
        let blocked = Arc::new(Mutex::new(None));
        let t = LocalTools::open(
            &db,
            littleguy_core::GENERAL_WORKSPACE,
            None,
            TimeZone::UTC,
            Arc::new(Mutex::new(Vec::new())),
        )
        .unwrap()
        .scoped(ToolScope::ReadOnly, blocked.clone());
        let names: Vec<String> = t.specs().into_iter().map(|s| s.name).collect();
        assert!(names.iter().all(|n| READ_ONLY_TOOLS.contains(&n.as_str())));
        assert!(names.contains(&"agenda".to_string()));
        assert!(!t.call("agenda", &json!({})).is_error);
        assert!(blocked.lock().unwrap().is_none());
        let r = t.call("task_create", &json!({ "title": "nope" }));
        assert!(r.is_error);
        assert!(blocked
            .lock()
            .unwrap()
            .as_deref()
            .unwrap()
            .contains("task_create"));
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
