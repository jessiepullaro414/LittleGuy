//! SQLite persistence for Little Guy.
//!
//! [`Store`] owns one connection, applies ordered migrations tracked with
//! `PRAGMA user_version`, and exposes a small typed API over the Phase 1
//! foundation tables: workspaces, settings, window state, inbox and the
//! append-only domain event log.
//!
//! Design notes:
//! - Timestamps are unix milliseconds (`INTEGER`).
//! - A database written by a newer build is refused and left untouched.
//! - Row contents (inbox text, event payloads, setting values) are never
//!   logged; only ids and counts.
//! - TODO(hardening phase): restrict file permissions on the database
//!   (user-only ACL under `%LOCALAPPDATA%\LittleGuy`) and evaluate encryption
//!   at rest. Nothing special is done today.

mod error;
mod migrate;

pub use error::{Result, StoreError};
pub use migrate::{Migration, MIGRATIONS};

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
}

/// Handle to the local database.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
}

fn now_ms() -> i64 {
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

    /// Create a workspace. Fails on duplicate id or name.
    pub fn create_workspace(&self, id: &str, name: &str) -> Result<Workspace> {
        let created_ms = now_ms();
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
        let item = InboxItem {
            id: self.new_id()?,
            workspace_id: workspace_id.to_owned(),
            raw_text: raw_text.to_owned(),
            source: source.to_owned(),
            created_ms: now_ms(),
            triaged: false,
        };
        // Single statement in autocommit mode: committed on return.
        self.conn.execute(
            "INSERT INTO inbox (id, workspace_id, raw_text, source, created_ms, triaged)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![
                item.id,
                item.workspace_id,
                item.raw_text,
                item.source,
                item.created_ms
            ],
        )?;
        tracing::debug!(id = %item.id, workspace = workspace_id, "inbox captured");
        Ok(item)
    }

    /// Untriaged inbox items of one workspace, oldest first. Never returns
    /// other workspaces' rows.
    pub fn list_untriaged_inbox(&self, workspace_id: &str) -> Result<Vec<InboxItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, raw_text, source, created_ms, triaged FROM inbox
             WHERE workspace_id = ?1 AND triaged = 0 ORDER BY created_ms, rowid",
        )?;
        let rows = stmt.query_map([workspace_id], |r| {
            Ok(InboxItem {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                raw_text: r.get(2)?,
                source: r.get(3)?,
                created_ms: r.get(4)?,
                triaged: r.get::<_, i64>(5)? != 0,
            })
        })?;
        let items: Vec<InboxItem> = rows.collect::<std::result::Result<_, _>>()?;
        tracing::debug!(
            workspace = workspace_id,
            count = items.len(),
            "inbox listed"
        );
        Ok(items)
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
