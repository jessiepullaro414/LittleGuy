//! Work journal and memories.

use crate::error::{Result, StoreError};
use crate::model::{invalid, Evidence, JournalEntry, JournalKind, Memory, MemorySource};
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

const JOURNAL_COLS: &str = "id, workspace_id, seq, kind, text, evidence, task_id, created_ms";
const MEMORY_COLS: &str = "id, workspace_id, seq, text, pinned, source, created_ms, updated_ms";

fn journal_row(r: &Row<'_>) -> rusqlite::Result<JournalEntry> {
    Ok(JournalEntry {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        seq: r.get(2)?,
        kind: r.get(3)?,
        text: r.get(4)?,
        evidence: r.get(5)?,
        task_id: r.get(6)?,
        created_ms: r.get(7)?,
    })
}

fn memory_row(r: &Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        seq: r.get(2)?,
        text: r.get(3)?,
        pinned: r.get::<_, i64>(4)? != 0,
        source: r.get(5)?,
        created_ms: r.get(6)?,
        updated_ms: r.get(7)?,
    })
}

fn check_text(text: &str, what: &str, max: usize) -> Result<String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(invalid(format!("the {what} is empty")));
    }
    if t.chars().count() > max {
        return Err(invalid(format!(
            "the {what} is too long ({max} characters at most)"
        )));
    }
    Ok(t.to_owned())
}

impl Store {
    // ---- journal ----

    /// Add a journal entry, optionally linked to a task of the same
    /// workspace.
    pub fn add_journal(
        &self,
        workspace_id: &str,
        kind: JournalKind,
        text: &str,
        evidence: Evidence,
        task_id: Option<&str>,
        now_ms: i64,
    ) -> Result<JournalEntry> {
        let text = check_text(text, "journal entry", 8000)?;
        if let Some(t) = task_id {
            if self.get_task(workspace_id, t)?.is_none() {
                return Err(StoreError::NotFound("task"));
            }
        }
        self.atomically(|s| {
            let e = JournalEntry {
                id: s.new_id()?,
                workspace_id: workspace_id.to_owned(),
                seq: s.next_seq(workspace_id, "journal")?,
                kind,
                text,
                evidence,
                task_id: task_id.map(str::to_owned),
                created_ms: now_ms,
            };
            s.conn().execute(
                &format!("INSERT INTO journal_entries ({JOURNAL_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
                params![e.id, e.workspace_id, e.seq, e.kind, e.text, e.evidence, e.task_id, e.created_ms],
            )?;
            Ok(e)
        })
    }

    /// One journal entry by id.
    pub fn get_journal(&self, workspace_id: &str, id: &str) -> Result<Option<JournalEntry>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {JOURNAL_COLS} FROM journal_entries WHERE workspace_id = ?1 AND id = ?2"
                ),
                params![workspace_id, id],
                journal_row,
            )
            .optional()?)
    }

    /// One journal entry by its `Jn`.
    pub fn get_journal_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<JournalEntry>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {JOURNAL_COLS} FROM journal_entries WHERE workspace_id = ?1 AND seq = ?2"
                ),
                params![workspace_id, seq],
                journal_row,
            )
            .optional()?)
    }

    /// Journal entries created in `[from_ms, to_ms)`, oldest first.
    pub fn list_journal_between(
        &self,
        workspace_id: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<JournalEntry>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {JOURNAL_COLS} FROM journal_entries
             WHERE workspace_id = ?1 AND created_ms >= ?2 AND created_ms < ?3
             ORDER BY created_ms, seq"
        ))?;
        let rows = stmt.query_map(params![workspace_id, from_ms, to_ms], journal_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Delete a journal entry (used to undo). Returns whether it existed.
    pub fn delete_journal(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM journal_entries WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    // ---- memories ----

    /// Save a memory.
    pub fn add_memory(
        &self,
        workspace_id: &str,
        text: &str,
        source: MemorySource,
        now_ms: i64,
    ) -> Result<Memory> {
        let text = check_text(text, "memory", 2000)?;
        self.atomically(|s| {
            let m = Memory {
                id: s.new_id()?,
                workspace_id: workspace_id.to_owned(),
                seq: s.next_seq(workspace_id, "memory")?,
                text,
                pinned: false,
                source,
                created_ms: now_ms,
                updated_ms: now_ms,
            };
            s.conn().execute(
                &format!(
                    "INSERT INTO memories ({MEMORY_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                ),
                params![
                    m.id,
                    m.workspace_id,
                    m.seq,
                    m.text,
                    i64::from(m.pinned),
                    m.source,
                    m.created_ms,
                    m.updated_ms
                ],
            )?;
            Ok(m)
        })
    }

    /// All memories of a workspace: pinned first, then by number.
    pub fn list_memories(&self, workspace_id: &str) -> Result<Vec<Memory>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {MEMORY_COLS} FROM memories WHERE workspace_id = ?1
             ORDER BY pinned DESC, seq"
        ))?;
        let rows = stmt.query_map([workspace_id], memory_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// One memory by id.
    pub fn get_memory(&self, workspace_id: &str, id: &str) -> Result<Option<Memory>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {MEMORY_COLS} FROM memories WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                memory_row,
            )
            .optional()?)
    }

    /// One memory by its `Mn`.
    pub fn get_memory_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<Memory>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {MEMORY_COLS} FROM memories WHERE workspace_id = ?1 AND seq = ?2"),
                params![workspace_id, seq],
                memory_row,
            )
            .optional()?)
    }

    /// Pin or unpin a memory.
    pub fn set_memory_pinned(
        &self,
        workspace_id: &str,
        id: &str,
        pinned: bool,
        now_ms: i64,
    ) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE memories SET pinned = ?3, updated_ms = ?4 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, i64::from(pinned), now_ms],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("memory"));
        }
        Ok(())
    }

    /// Replace a memory's text (user correction).
    pub fn update_memory_text(
        &self,
        workspace_id: &str,
        id: &str,
        text: &str,
        now_ms: i64,
    ) -> Result<()> {
        let text = check_text(text, "memory", 2000)?;
        let n = self.conn().execute(
            "UPDATE memories SET text = ?3, updated_ms = ?4 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, text, now_ms],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("memory"));
        }
        Ok(())
    }

    /// Delete a memory. Returns whether it existed.
    pub fn delete_memory(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM memories WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }
}
