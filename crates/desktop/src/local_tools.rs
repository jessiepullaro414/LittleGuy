//! The model's built-in tools: Little Guy's own database, one workspace.
//!
//! The agent worker calls tools from tokio's blocking pool, so this executor
//! opens its own SQLite connection (WAL lets it sit beside the UI thread's)
//! and guards it with a mutex. Follow-up actions (a completed task to
//! celebrate) are handed back to the UI thread through `actions`.

use littleguy_agent::{ToolExecutor, ToolResult, ToolSpec};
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
}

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
        })
    }
}

/// The work crate's tool list in the agent crate's shape.
pub fn specs() -> Vec<ToolSpec> {
    littleguy_work::tool_specs()
        .into_iter()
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
        let Ok(store) = self.store.lock() else {
            return ToolResult::error("The local database is unavailable.");
        };
        let out = littleguy_work::run_tool(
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
        assert_eq!(t.specs().len(), littleguy_work::tool_specs().len());
        let r = t.call("task_create", &json!({ "title": "Renew the cert" }));
        assert!(!r.is_error, "{}", r.content);
        assert!(r.user_note.unwrap().contains("Renew the cert"));
        let r = t.call("no_such_tool", &json!({}));
        assert!(r.is_error);
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
