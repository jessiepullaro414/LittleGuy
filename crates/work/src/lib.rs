//! Little Guy's local productivity logic (phase 4): slash commands, the
//! built-in tools a model may call, agenda, reports and the context block,
//! all over [`littleguy_store::Store`].
//!
//! Everything here is synchronous and pure apart from the database (and the
//! one file `/memories export` writes). Time is injected: callers pass `now`
//! and a time zone, so every rule is testable. Every function works inside
//! one workspace and never reads or writes another's records.
//!
//! - [`run_command`] handles text starting with `/`; anything else returns
//!   `None` and goes to the model.
//! - [`tool_specs`] and [`run_tool`] are the model's local tools; every write
//!   is audited in `tool_calls` with an undo payload that `/undo` applies.
//! - [`context_block`] is the compact, data-labelled workspace summary for
//!   the system prompt.

pub mod agenda;
mod commands;
mod context;
pub mod digest;
pub mod fmt;
pub mod report;
pub mod schema;
mod tools;
mod undo;
pub mod when;

pub use commands::{execute, parse_command, run_command, Command, TasksView};
pub use context::context_block;
pub use tools::{run_tool, tool_specs, ToolOutcome, ToolSpec};
pub use undo::undo_last;

/// Re-exported so the app uses the same time types.
pub use jiff;

use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::StoreError;
use std::path::{Path, PathBuf};

/// Where a command runs.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    /// Current workspace id.
    pub workspace_id: &'a str,
    /// The current instant.
    pub now: Timestamp,
    /// The user's time zone (`TimeZone::system()` in the app).
    pub tz: &'a TimeZone,
    /// Folder `/memories export` writes into; `None` disables export.
    pub export_dir: Option<&'a Path>,
}

impl Ctx<'_> {
    pub(crate) fn now_ms(&self) -> i64 {
        self.now.as_millisecond()
    }
}

/// Something the app should do after a command or tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Make this the current workspace (and remember it).
    SwitchWorkspace {
        /// Workspace id.
        id: String,
        /// Display name.
        name: String,
    },
    /// A task was completed: celebrate (and award XP, deduplicated by id).
    TaskCompleted {
        /// Task id.
        task_id: String,
    },
    /// A file was written (e.g. a memories export).
    FileWritten {
        /// Where.
        path: PathBuf,
    },
    /// A journal entry was added (`/journal`, triage, or the model's tool):
    /// award XP (`littleguy_rewards`, capped per day, deduplicated by id).
    JournalAdded {
        /// Journal entry id.
        entry_id: String,
    },
    /// A report was drafted (`/report` or the model's report tool): award
    /// XP (`littleguy_rewards`, once a day).
    ReportDrafted,
    /// What a character wears changed (`/wear`, `/unwear`): rebuild its
    /// outfit and redraw.
    WardrobeChanged {
        /// Character pack id.
        character_id: String,
    },
    /// The user asked for a job to run now (`/job run`): a manual run is
    /// queued, so call `littleguy_jobs::due` and run what it claims.
    RunJob {
        /// Job id.
        job_id: String,
    },
    /// The user asked for an approved script to run now (`/script run`).
    /// Load it with `littleguy_jobs::ApprovedScript::load` (which checks
    /// the approval again) and run it off the UI thread.
    RunScript {
        /// Script id.
        script_id: String,
    },
    /// The user gave the character a treat (`/treat`): celebrate, and say
    /// the character's own thanks if its pack has a `treat` line.
    Treat {
        /// Character pack id.
        character_id: String,
        /// How many treats it has had now (1 for the first).
        count: u64,
    },
    /// Jobs were added, changed, approved, paused or deleted: ask
    /// `littleguy_jobs::next_wake` again and reset the timer.
    JobsChanged,
}

/// A button under a reply. Clicking it sends `command` exactly as if the
/// user had typed it, so a button can do nothing a typed command can't. Only
/// the app's own command code makes buttons: text from the model, a tool or a
/// server never becomes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// Short label ("Approve and run").
    pub label: String,
    /// The command it sends ("/script approve 2 1a2b3c4d run").
    pub command: String,
}

impl Button {
    pub fn new(label: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            command: command.into(),
        }
    }
}

/// What a command shows in the bubble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Short Markdown for a narrow bubble. User text inside is escaped.
    pub markdown: String,
    /// Follow-up actions for the app.
    pub actions: Vec<Action>,
    /// The command failed or was not understood (nothing was changed).
    pub is_error: bool,
    /// Buttons under the reply (the first is the main one). One click and
    /// they go away.
    pub buttons: Vec<Button>,
}

impl Reply {
    pub(crate) fn ok(markdown: impl Into<String>) -> Self {
        Self {
            markdown: markdown.into(),
            actions: Vec::new(),
            is_error: false,
            buttons: Vec::new(),
        }
    }

    pub(crate) fn err(markdown: impl Into<String>) -> Self {
        Self {
            markdown: markdown.into(),
            actions: Vec::new(),
            is_error: true,
            buttons: Vec::new(),
        }
    }

    pub(crate) fn with(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }
}

/// Errors inside this crate.
#[derive(Debug)]
pub enum WorkError {
    /// A message for the user (or the model): bad input, not found, ...
    User(String),
    /// Database failure.
    Store(StoreError),
}

impl From<StoreError> for WorkError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Invalid(m) => WorkError::User(m),
            StoreError::NotFound(what) => {
                WorkError::User(format!("That {what} doesn't exist here."))
            }
            e => WorkError::Store(e),
        }
    }
}

impl WorkError {
    /// Text safe to show: user errors verbatim, store failures generic
    /// (logged with details).
    pub fn message(&self) -> String {
        match self {
            WorkError::User(m) => m.clone(),
            WorkError::Store(e) => {
                tracing::warn!(error = %e, "work: database error");
                "Something went wrong with the local database; nothing was changed.".into()
            }
        }
    }
}

pub(crate) fn user(msg: impl Into<String>) -> WorkError {
    WorkError::User(msg.into())
}
