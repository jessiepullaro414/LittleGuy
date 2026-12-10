//! Explicit time tracking: start/stop or a manual duration. Nothing passive.

use crate::error::{Result, StoreError};
use crate::model::{invalid, TimeEntry};
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

const TIME_COLS: &str = "id, workspace_id, task_id, note, start_ms, end_ms, manual";

fn time_row(r: &Row<'_>) -> rusqlite::Result<TimeEntry> {
    Ok(TimeEntry {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        task_id: r.get(2)?,
        note: r.get(3)?,
        start_ms: r.get(4)?,
        end_ms: r.get(5)?,
        manual: r.get::<_, i64>(6)? != 0,
    })
}

impl Store {
    /// The running entry of a workspace, if any (there is at most one).
    /// Survives restarts: a timer left running is still running on reopen.
    pub fn open_time_entry(&self, workspace_id: &str) -> Result<Option<TimeEntry>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {TIME_COLS} FROM time_entries
                     WHERE workspace_id = ?1 AND end_ms IS NULL"
                ),
                [workspace_id],
                time_row,
            )
            .optional()?)
    }

    /// Start a timer. A timer already running in this workspace is stopped
    /// at `now_ms` first, in the same transaction; it is returned as the
    /// second value.
    pub fn start_timer(
        &self,
        workspace_id: &str,
        task_id: Option<&str>,
        note: &str,
        now_ms: i64,
    ) -> Result<(TimeEntry, Option<TimeEntry>)> {
        if let Some(t) = task_id {
            if self.get_task(workspace_id, t)?.is_none() {
                return Err(StoreError::NotFound("task"));
            }
        }
        self.atomically(|s| {
            let stopped = s.stop_timer(workspace_id, now_ms)?;
            let e = TimeEntry {
                id: s.new_id()?,
                workspace_id: workspace_id.to_owned(),
                task_id: task_id.map(str::to_owned),
                note: note.trim().to_owned(),
                start_ms: now_ms,
                end_ms: None,
                manual: false,
            };
            s.insert_time(&e)?;
            Ok((e, stopped))
        })
    }

    /// Stop the running timer, if any, and return it. A clock that went
    /// backwards (end before start) stops it at its start.
    pub fn stop_timer(&self, workspace_id: &str, now_ms: i64) -> Result<Option<TimeEntry>> {
        let Some(mut e) = self.open_time_entry(workspace_id)? else {
            return Ok(None);
        };
        let end = now_ms.max(e.start_ms);
        self.conn().execute(
            "UPDATE time_entries SET end_ms = ?3 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, e.id, end],
        )?;
        e.end_ms = Some(end);
        Ok(Some(e))
    }

    /// Record a finished stretch of time entered by hand.
    pub fn add_manual_time(
        &self,
        workspace_id: &str,
        task_id: Option<&str>,
        note: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<TimeEntry> {
        if end_ms <= start_ms {
            return Err(invalid("a time entry must end after it starts"));
        }
        if let Some(t) = task_id {
            if self.get_task(workspace_id, t)?.is_none() {
                return Err(StoreError::NotFound("task"));
            }
        }
        let e = TimeEntry {
            id: self.new_id()?,
            workspace_id: workspace_id.to_owned(),
            task_id: task_id.map(str::to_owned),
            note: note.trim().to_owned(),
            start_ms,
            end_ms: Some(end_ms),
            manual: true,
        };
        self.insert_time(&e)?;
        Ok(e)
    }

    fn insert_time(&self, e: &TimeEntry) -> Result<()> {
        self.conn().execute(
            &format!("INSERT INTO time_entries ({TIME_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            params![
                e.id,
                e.workspace_id,
                e.task_id,
                e.note,
                e.start_ms,
                e.end_ms,
                i64::from(e.manual)
            ],
        )?;
        Ok(())
    }

    /// Entries overlapping `[from_ms, to_ms)` (a running entry counts as
    /// running until now), oldest first.
    pub fn list_time_entries_between(
        &self,
        workspace_id: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<TimeEntry>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {TIME_COLS} FROM time_entries
             WHERE workspace_id = ?1 AND start_ms < ?3 AND (end_ms IS NULL OR end_ms > ?2)
             ORDER BY start_ms, rowid"
        ))?;
        let rows = stmt.query_map(params![workspace_id, from_ms, to_ms], time_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Delete a time entry (user correction). Returns whether it existed.
    pub fn delete_time_entry(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM time_entries WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }
}
