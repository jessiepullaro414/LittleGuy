use std::io;

/// Errors returned by the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Underlying SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem error (creating the parent directory, backup rename).
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    /// The database was written by a newer build of the app.
    #[error(
        "database schema version {found} is newer than this build supports ({supported}); \
         refusing to open it"
    )]
    SchemaTooNew {
        /// `user_version` found in the file.
        found: u32,
        /// Highest version this binary knows.
        supported: u32,
    },
    /// A migration failed; its transaction was rolled back.
    #[error("migration {version} ({name}) failed: {source}")]
    Migration {
        /// Migration version.
        version: u32,
        /// Migration name.
        name: &'static str,
        /// Cause.
        source: rusqlite::Error,
    },
    /// A record the caller named does not exist in this workspace.
    #[error("{0} not found")]
    NotFound(&'static str),
    /// The request breaks a rule of the data model (empty title, a
    /// dependency cycle, ...). The message is safe to show to the user.
    #[error("{0}")]
    Invalid(String),
    /// JSON (de)serialisation of a stored column failed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// The migration list itself is malformed (not contiguous from 1).
    #[error("invalid migration list: {0}")]
    InvalidMigrations(String),
}

/// Result alias for the store.
pub type Result<T> = std::result::Result<T, StoreError>;
