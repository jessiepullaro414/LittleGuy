//! Audit of model tool calls, with what is needed to undo each write.

use crate::error::{Result, StoreError};
use crate::model::ToolCallRecord;
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

const TC_COLS: &str =
    "id, workspace_id, conversation_id, name, args, result_summary, created_ms, undo, undone";

fn tc_row(r: &Row<'_>) -> rusqlite::Result<ToolCallRecord> {
    Ok(ToolCallRecord {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        conversation_id: r.get(2)?,
        name: r.get(3)?,
        args: r.get(4)?,
        result_summary: r.get(5)?,
        created_ms: r.get(6)?,
        undo: r.get(7)?,
        undone: r.get::<_, i64>(8)? != 0,
    })
}

impl Store {
    /// Record one tool call. `args` and `undo` must be valid JSON. Call it in
    /// the same [`Store::atomically`] block as the write it describes.
    #[allow(clippy::too_many_arguments)]
    pub fn record_tool_call(
        &self,
        workspace_id: &str,
        conversation_id: Option<&str>,
        name: &str,
        args: &str,
        result_summary: &str,
        undo: Option<&str>,
        now_ms: i64,
    ) -> Result<ToolCallRecord> {
        let rec = ToolCallRecord {
            id: self.new_id()?,
            workspace_id: workspace_id.to_owned(),
            conversation_id: conversation_id.map(str::to_owned),
            name: name.to_owned(),
            args: args.to_owned(),
            result_summary: result_summary.to_owned(),
            created_ms: now_ms,
            undo: undo.map(str::to_owned),
            undone: false,
        };
        self.conn().execute(
            &format!(
                "INSERT INTO tool_calls ({TC_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)"
            ),
            params![
                rec.id,
                rec.workspace_id,
                rec.conversation_id,
                rec.name,
                rec.args,
                rec.result_summary,
                rec.created_ms,
                rec.undo
            ],
        )?;
        tracing::debug!(workspace = workspace_id, tool = name, "tool call recorded");
        Ok(rec)
    }

    /// The most recent tool call of this workspace that can still be undone.
    pub fn last_undoable_tool_call(&self, workspace_id: &str) -> Result<Option<ToolCallRecord>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {TC_COLS} FROM tool_calls
                     WHERE workspace_id = ?1 AND undo IS NOT NULL AND undone = 0
                     ORDER BY created_ms DESC, rowid DESC LIMIT 1"
                ),
                [workspace_id],
                tc_row,
            )
            .optional()?)
    }

    /// Mark a tool call undone.
    pub fn mark_tool_call_undone(&self, workspace_id: &str, id: &str) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE tool_calls SET undone = 1 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("tool call"));
        }
        Ok(())
    }

    /// Recent tool calls, newest first.
    pub fn list_tool_calls(&self, workspace_id: &str, limit: u32) -> Result<Vec<ToolCallRecord>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {TC_COLS} FROM tool_calls WHERE workspace_id = ?1
             ORDER BY created_ms DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![workspace_id, limit], tc_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}
