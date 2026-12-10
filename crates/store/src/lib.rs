//! SQLite persistence for Little Guy.
//!
//! [`Store`] owns one connection, applies ordered migrations tracked with
//! `PRAGMA user_version`, and exposes a typed API over: workspaces,
//! settings, window state, inbox (capture and triage), the append-only domain
//! event log, and (phase 4) conversations, tasks and their dependencies, the
//! work journal, memories, time entries, the model tool-call audit and
//! full-text search.
//!
//! Design notes:
//! - Timestamps are unix milliseconds (`INTEGER`). Phase 4 methods take the
//!   time as a `now_ms` argument so callers (and tests) control the clock.
//! - Every method that reads or writes project records takes a
//!   `workspace_id` and never touches another workspace's rows; references
//!   between records are checked to stay inside one workspace (SQL triggers).
//! - Multi-row writes run in one transaction (a savepoint, so they also
//!   compose inside [`Store::atomically`]).
//! - A database written by a newer build is refused and left untouched.
//! - Row contents (inbox text, event payloads, setting values) are never
//!   logged; only ids and counts.
//! - TODO(hardening phase): restrict file permissions on the database
//!   (user-only ACL under `%LOCALAPPDATA%\LittleGuy`) and evaluate encryption
//!   at rest. Nothing special is done today.

mod audit;
mod convo;
mod error;
mod jobs;
mod journal;
mod mcp;
mod migrate;
mod model;
mod rewards;
mod search;
mod tasks;
mod time;

pub use error::{Result, StoreError};
pub use migrate::{Migration, MIGRATIONS};
// Phases 5-7 each export their own types from their module.
#[allow(unused_imports)] // until the phase fills it
pub use jobs::*;
#[allow(unused_imports)] // until the phase fills it
pub use mcp::*;
pub use model::{
    Conversation, Due, Evidence, JournalEntry, JournalKind, Memory, MemorySource, Message,
    MessageRole, NewTask, Priority, SearchHit, SearchKind, Task, TaskDep, TaskFilter, TaskPatch,
    TaskStatus, TimeEntry, ToolCallRecord, TriageTarget,
};
#[allow(unused_imports)] // until the phase fills it
pub use rewards::*;

use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A workspace (project boundary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// Stable id; the built-in one is `"general"`.
    pub id: String,
    /// Unique display name.
    pub name: String,
    /// Creation time, unix ms.
    pub created_ms: i64,
    /// Whether the workspace is archived.
    pub archived: bool,
}

/// Id of the built-in General workspace.
pub const GENERAL_WORKSPACE: &str = "general";

/// Sprite position for one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowState {
    /// Monitor identifier chosen by the desktop layer.
    pub monitor_id: String,
    /// X position (physical pixels).
    pub x: i32,
    /// Y position (physical pixels).
    pub y: i32,
    /// Optional snapped corner name.
    pub corner: Option<String>,
    /// Last update, unix ms (set by the store on save).
    pub updated_ms: i64,
}

/// A captured inbox entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxItem {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Text exactly as captured.
    pub raw_text: String,
    /// Where it came from (hotkey, tray, ...).
    pub source: String,
    /// Capture time, unix ms.
    pub created_ms: i64,
    /// Whether it has been triaged.
    pub triaged: bool,
    /// Per-workspace number shown as `In`.
    pub seq: i64,
    /// What it became, once triaged.
    pub triaged_as: Option<TriageTarget>,
    /// Id of the record it became (task or journal entry), if any.
    pub triaged_ref: Option<String>,
    /// When it was triaged, unix ms.
    pub triaged_ms: Option<i64>,
}

const INBOX_COLS: &str =
    "id, workspace_id, raw_text, source, created_ms, triaged, seq, triaged_as, triaged_ref, triaged_ms";

fn inbox_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<InboxItem> {
    Ok(InboxItem {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        raw_text: r.get(2)?,
        source: r.get(3)?,
        created_ms: r.get(4)?,
        triaged: r.get::<_, i64>(5)? != 0,
        seq: r.get::<_, Option<i64>>(6)?.unwrap_or(0),
        triaged_as: r.get(7)?,
        triaged_ref: r.get(8)?,
        triaged_ms: r.get(9)?,
    })
}

/// Handle to the local database.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
}

/// Rolls a savepoint back unless released; see [`Store::atomically`].
struct Savepoint<'a> {
    conn: &'a Connection,
    done: bool,
}

impl Savepoint<'_> {
    fn release(mut self) -> Result<()> {
        self.conn.execute_batch("RELEASE lg_sp")?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Savepoint<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.conn.execute_batch("ROLLBACK TO lg_sp; RELEASE lg_sp");
        }
    }
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Store {
    /// Open (creating if needed) the database at `path` and migrate it.
    ///
    /// Creates the parent directory, enables foreign keys, WAL,
    /// `synchronous=NORMAL` and a 5 s busy timeout. A database whose schema
    /// is newer than this build is refused before anything is modified.
    pub fn open(path: &Path) -> Result<Store> {
        Self::open_with_migrations(path, MIGRATIONS)
    }

    /// Open a private in-memory database (tests, ephemeral use).
    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?, None, MIGRATIONS)
    }

    /// Like [`Store::open`] with an explicit migration list. Intended for
    /// tests.
    #[doc(hidden)]
    pub fn open_with_migrations(path: &Path, list: &[Migration]) -> Result<Store> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn, Some(path.to_path_buf()), list)
    }

    /// In-memory open with an explicit migration list. Intended for tests.
    #[doc(hidden)]
    pub fn open_in_memory_with_migrations(list: &[Migration]) -> Result<Store> {
        Self::init(Connection::open_in_memory()?, None, list)
    }

    fn init(mut conn: Connection, path: Option<PathBuf>, list: &[Migration]) -> Result<Store> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // Read-only version check first: WAL conversion rewrites the header,
        // and a too-new file must stay untouched.
        migrate::check_not_newer(&conn, list)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        if path.is_some() {
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        migrate::run(&mut conn, list)?;
        Ok(Store { conn, path })
    }

    /// Run `f` as one transaction: everything it writes commits together,
    /// or (on `Err` or panic) nothing does. Nests: store methods that write
    /// several rows use the same mechanism (named savepoints).
    ///
    /// The error type is the caller's, so domain code can abort with its own
    /// errors; it only has to accept [`StoreError`].
    pub fn atomically<T, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&Store) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        self.conn
            .execute_batch("SAVEPOINT lg_sp")
            .map_err(StoreError::from)?;
        let sp = Savepoint {
            conn: &self.conn,
            done: false,
        };
        let out = f(self)?;
        sp.release()?;
        Ok(out)
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Next per-workspace number for `kind` (task, journal, memory, inbox).
    /// Numbers are never reused. Call inside a transaction with the insert.
    pub(crate) fn next_seq(&self, workspace_id: &str, kind: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "INSERT INTO counters (workspace_id, kind, last) VALUES (?1, ?2, 1)
             ON CONFLICT (workspace_id, kind) DO UPDATE SET last = last + 1
             RETURNING last",
            params![workspace_id, kind],
            |r| r.get(0),
        )?)
    }

    /// Current schema version (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<u32> {
        migrate::user_version(&self.conn)
    }

    /// Current journal mode (`"wal"` for file databases).
    pub fn journal_mode(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    /// A random 128-bit id as 32 lowercase hex characters.
    pub fn new_id(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?)
    }

    // ---- settings ----

    /// Read a setting.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Insert or replace a setting. Non-sensitive preferences only.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value, updated_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                                            updated_ms = excluded.updated_ms",
            params![key, value, now_ms()],
        )?;
        Ok(())
    }

    /// Delete a setting; returns whether it existed.
    pub fn delete_setting(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?
            > 0)
    }

    // ---- window state ----

    /// Save (upsert) the sprite position for a monitor.
    pub fn save_window_state(
        &self,
        monitor_id: &str,
        x: i32,
        y: i32,
        corner: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO window_state (monitor_id, x, y, corner, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(monitor_id) DO UPDATE SET x = excluded.x, y = excluded.y,
                 corner = excluded.corner, updated_ms = excluded.updated_ms",
            params![monitor_id, x, y, corner, now_ms()],
        )?;
        Ok(())
    }

    /// Load the saved sprite position for a monitor.
    pub fn load_window_state(&self, monitor_id: &str) -> Result<Option<WindowState>> {
        Ok(self
            .conn
            .query_row(
                "SELECT monitor_id, x, y, corner, updated_ms FROM window_state
                 WHERE monitor_id = ?1",
                [monitor_id],
                |r| {
                    Ok(WindowState {
                        monitor_id: r.get(0)?,
                        x: r.get(1)?,
                        y: r.get(2)?,
                        corner: r.get(3)?,
                        updated_ms: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    // ---- workspaces ----

    /// All workspaces (including archived), ordered by name.
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, created_ms, archived FROM workspaces ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(Workspace {
                id: r.get(0)?,
                name: r.get(1)?,
                created_ms: r.get(2)?,
                archived: r.get::<_, i64>(3)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// One workspace by id.
    pub fn get_workspace(&self, id: &str) -> Result<Option<Workspace>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, created_ms, archived FROM workspaces WHERE id = ?1",
                [id],
                |r| {
                    Ok(Workspace {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        created_ms: r.get(2)?,
                        archived: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?)
    }

    /// One workspace by name, ignoring ASCII case.
    pub fn find_workspace_by_name(&self, name: &str) -> Result<Option<Workspace>> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM workspaces WHERE name = ?1 COLLATE NOCASE ORDER BY name LIMIT 1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        match id {
            Some(id) => self.get_workspace(&id),
            None => Ok(None),
        }
    }

    /// Create a workspace. Fails on duplicate id or name.
    pub fn create_workspace(&self, id: &str, name: &str) -> Result<Workspace> {
        self.create_workspace_at(id, name, now_ms())
    }

    /// [`Store::create_workspace`] with an explicit creation time.
    pub fn create_workspace_at(&self, id: &str, name: &str, created_ms: i64) -> Result<Workspace> {
        self.conn.execute(
            "INSERT INTO workspaces (id, name, created_ms, archived) VALUES (?1, ?2, ?3, 0)",
            params![id, name, created_ms],
        )?;
        tracing::debug!(workspace = id, "workspace created");
        Ok(Workspace {
            id: id.to_owned(),
            name: name.to_owned(),
            created_ms,
            archived: false,
        })
    }

    // ---- inbox ----

    /// Capture text into a workspace's inbox. Committed (durable under WAL
    /// `synchronous=NORMAL`: survives app crash; the last commits could be
    /// lost on sudden power loss) when this returns.
    pub fn capture_inbox(
        &self,
        workspace_id: &str,
        raw_text: &str,
        source: &str,
    ) -> Result<InboxItem> {
        self.capture_inbox_at(workspace_id, raw_text, source, now_ms())
    }

    /// [`Store::capture_inbox`] with an explicit capture time.
    pub fn capture_inbox_at(
        &self,
        workspace_id: &str,
        raw_text: &str,
        source: &str,
        now_ms: i64,
    ) -> Result<InboxItem> {
        let item = self.atomically(|s| -> Result<InboxItem> {
            let item = InboxItem {
                id: s.new_id()?,
                workspace_id: workspace_id.to_owned(),
                raw_text: raw_text.to_owned(),
                source: source.to_owned(),
                created_ms: now_ms,
                triaged: false,
                seq: s.next_seq(workspace_id, "inbox")?,
                triaged_as: None,
                triaged_ref: None,
                triaged_ms: None,
            };
            s.conn.execute(
                "INSERT INTO inbox (id, workspace_id, raw_text, source, created_ms, triaged, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                params![
                    item.id,
                    item.workspace_id,
                    item.raw_text,
                    item.source,
                    item.created_ms,
                    item.seq
                ],
            )?;
            Ok(item)
        })?;
        tracing::debug!(id = %item.id, workspace = workspace_id, "inbox captured");
        Ok(item)
    }

    /// Untriaged inbox items of one workspace, oldest first. Never returns
    /// other workspaces' rows.
    pub fn list_untriaged_inbox(&self, workspace_id: &str) -> Result<Vec<InboxItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {INBOX_COLS} FROM inbox
             WHERE workspace_id = ?1 AND triaged = 0 ORDER BY created_ms, rowid"
        ))?;
        let items: Vec<InboxItem> = stmt
            .query_map([workspace_id], inbox_row)?
            .collect::<std::result::Result<_, _>>()?;
        tracing::debug!(
            workspace = workspace_id,
            count = items.len(),
            "inbox listed"
        );
        Ok(items)
    }

    /// Number of untriaged items in a workspace.
    pub fn count_untriaged_inbox(&self, workspace_id: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT count(*) FROM inbox WHERE workspace_id = ?1 AND triaged = 0",
            [workspace_id],
            |r| r.get(0),
        )?)
    }

    /// One inbox item by id, within a workspace.
    pub fn get_inbox_item(&self, workspace_id: &str, id: &str) -> Result<Option<InboxItem>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {INBOX_COLS} FROM inbox WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                inbox_row,
            )
            .optional()?)
    }

    /// One inbox item by its per-workspace number.
    pub fn get_inbox_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<InboxItem>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {INBOX_COLS} FROM inbox WHERE workspace_id = ?1 AND seq = ?2"),
                params![workspace_id, seq],
                inbox_row,
            )
            .optional()?)
    }

    /// Mark an item triaged as `target`, optionally naming the record it
    /// became. Fails with `NotFound` if the item is not in this workspace and
    /// `Invalid` if it was already triaged.
    pub fn mark_inbox_triaged(
        &self,
        workspace_id: &str,
        id: &str,
        target: TriageTarget,
        triaged_ref: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE inbox SET triaged = 1, triaged_as = ?3, triaged_ref = ?4, triaged_ms = ?5
             WHERE workspace_id = ?1 AND id = ?2 AND triaged = 0",
            params![workspace_id, id, target, triaged_ref, now_ms],
        )?;
        if n == 0 {
            return match self.get_inbox_item(workspace_id, id)? {
                None => Err(StoreError::NotFound("inbox item")),
                Some(_) => Err(model::invalid("that inbox item is already triaged")),
            };
        }
        Ok(())
    }

    /// Put a triaged item back in the inbox (undo). Returns whether it was
    /// triaged.
    pub fn untriage_inbox(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE inbox SET triaged = 0, triaged_as = NULL, triaged_ref = NULL, triaged_ms = NULL
             WHERE workspace_id = ?1 AND id = ?2 AND triaged = 1",
            params![workspace_id, id],
        )? > 0)
    }

    /// Permanently delete an inbox item. Returns whether it existed.
    pub fn delete_inbox_item(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM inbox WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    // ---- events ----

    /// Append a domain event. `payload` must be valid JSON. Returns `false`
    /// (no error) if an event with this id already exists.
    pub fn record_event(
        &self,
        id: &str,
        workspace_id: Option<&str>,
        kind: &str,
        payload: &str,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT INTO events (id, workspace_id, kind, payload, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO NOTHING",
            params![id, workspace_id, kind, payload, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Number of events of a kind.
    pub fn count_events(&self, kind: &str) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM events WHERE kind = ?1", [kind], |r| {
                r.get(0)
            })?)
    }

    // ---- backup ----

    /// Copy the whole database to `dest` using SQLite's online backup API.
    /// Written to a temporary sibling and renamed into place, so a failed
    /// backup never clobbers an existing good one.
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp_name = dest.as_os_str().to_owned();
        tmp_name.push(".partial");
        let tmp = PathBuf::from(tmp_name);
        let _ = std::fs::remove_file(&tmp);
        let result = (|| -> Result<()> {
            let mut dst = Connection::open(&tmp)?;
            {
                let backup = rusqlite::backup::Backup::new(&self.conn, &mut dst)?;
                backup.run_to_completion(256, Duration::from_millis(5), None)?;
            }
            // Make the copy self-contained (single file, no -wal).
            dst.pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get::<_, String>(0))?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                std::fs::rename(&tmp, dest)?;
                tracing::info!(from_file = self.path.is_some(), "backup written");
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_append_only() {
        let s = Store::open_in_memory().unwrap();
        s.record_event("e1", None, "k", "{}").unwrap();
        assert!(s
            .conn
            .execute("UPDATE events SET kind = 'x' WHERE id = 'e1'", [])
            .is_err());
    }

    #[test]
    fn now_ms_is_plausible() {
        assert!(now_ms() > 1_700_000_000_000);
    }
}
