//! Row types and the small string enums stored in CHECK-constrained columns.

use crate::error::StoreError;

macro_rules! str_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$vmeta:meta])* $variant:ident => $s:literal),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The stored spelling.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $s),+
                }
            }

            /// Parse the stored spelling (exact, lowercase).
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    $($s => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(
                v: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                let s = v.as_str()?;
                $name::parse(s).ok_or_else(|| {
                    rusqlite::types::FromSqlError::Other(
                        format!("bad {} value", stringify!($name)).into(),
                    )
                })
            }
        }
    };
}

str_enum! {
    /// Task lifecycle.
    TaskStatus {
        /// Not started.
        Open => "open",
        /// Being worked on.
        InProgress => "in_progress",
        /// Waiting on something.
        Blocked => "blocked",
        /// Finished.
        Done => "done",
        /// Dropped.
        Cancelled => "cancelled",
    }
}

impl TaskStatus {
    /// Open, in progress or blocked: still needs doing.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            TaskStatus::Open | TaskStatus::InProgress | TaskStatus::Blocked
        )
    }
}

str_enum! {
    /// Task priority.
    Priority {
        /// Low.
        Low => "low",
        /// Normal (default).
        Normal => "normal",
        /// High.
        High => "high",
        /// Urgent.
        Urgent => "urgent",
    }
}

str_enum! {
    /// Kind of journal entry.
    JournalKind {
        /// Something learned.
        Finding => "finding",
        /// Work completed.
        Done => "done",
        /// Troubleshooting steps.
        Troubleshooting => "troubleshooting",
        /// A decision taken.
        Decision => "decision",
        /// Something in the way.
        Blocker => "blocker",
        /// A link or document worth keeping.
        Reference => "reference",
        /// Anything else.
        Note => "note",
    }
}

str_enum! {
    /// Where a journal entry's claim comes from.
    Evidence {
        /// Stated or confirmed by the user.
        User => "user",
        /// Observed in tool output.
        Tool => "tool",
        /// Inferred by the model; unconfirmed.
        Inference => "inference",
    }
}

str_enum! {
    /// Who saved a memory.
    MemorySource {
        /// The user (`/remember`).
        User => "user",
        /// The model (`memory_save`).
        Model => "model",
    }
}

str_enum! {
    /// Chat message role.
    MessageRole {
        /// The user.
        User => "user",
        /// The model.
        Assistant => "assistant",
        /// A tool result.
        Tool => "tool",
        /// A local note shown in the transcript (command replies, notices).
        Note => "note",
    }
}

str_enum! {
    /// What an inbox item became when triaged.
    TriageTarget {
        /// A task.
        Task => "task",
        /// A journal entry.
        Journal => "journal",
        /// A journal note.
        Note => "note",
        /// Discarded (kept, hidden from the inbox).
        Drop => "drop",
    }
}

/// A due date: either a whole day or an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Due {
    /// For a whole day, the civil date at 00:00 UTC (time-zone independent);
    /// otherwise the instant, unix ms.
    pub ms: i64,
    /// Whole-day due.
    pub is_date: bool,
}

/// A task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Per-workspace number shown as `#n`.
    pub seq: i64,
    /// Title.
    pub title: String,
    /// Longer description (may be empty).
    pub description: String,
    /// Who asked for it.
    pub requester: Option<String>,
    /// Where it came from: chat, command, model, inbox, jira, ...
    pub source: String,
    /// Status.
    pub status: TaskStatus,
    /// Priority.
    pub priority: Priority,
    /// Due date, if any.
    pub due: Option<Due>,
    /// Tags, lowercase, without `#`.
    pub tags: Vec<String>,
    /// Linked external id (a Jira key, ...).
    pub external_id: Option<String>,
    /// Created, unix ms.
    pub created_ms: i64,
    /// Last change, unix ms.
    pub updated_ms: i64,
    /// When it was marked done (only while done).
    pub completed_ms: Option<i64>,
}

/// Fields for a new task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    /// Title (required, non-blank).
    pub title: String,
    /// Description.
    pub description: String,
    /// Requester.
    pub requester: Option<String>,
    /// Source label.
    pub source: String,
    /// Priority.
    pub priority: Priority,
    /// Due.
    pub due: Option<Due>,
    /// Tags.
    pub tags: Vec<String>,
    /// External id.
    pub external_id: Option<String>,
}

impl NewTask {
    /// A normal-priority task with just a title.
    pub fn titled(title: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: String::new(),
            requester: None,
            source: source.into(),
            priority: Priority::Normal,
            due: None,
            tags: Vec::new(),
            external_id: None,
        }
    }
}

/// A partial task update; `None` leaves a field alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskPatch {
    /// New title.
    pub title: Option<String>,
    /// New description.
    pub description: Option<String>,
    /// New due (`Some(None)` clears it).
    pub due: Option<Option<Due>>,
    /// New priority.
    pub priority: Option<Priority>,
    /// New status. Moving to done stamps `completed_ms`; leaving done
    /// clears it.
    pub status: Option<TaskStatus>,
    /// New tag list (replaces the old one).
    pub tags: Option<Vec<String>>,
    /// New requester (`Some(None)` clears it).
    pub requester: Option<Option<String>>,
}

impl TaskPatch {
    /// Whether the patch changes nothing.
    pub fn is_empty(&self) -> bool {
        *self == TaskPatch::default()
    }
}

/// Which tasks to list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskFilter {
    /// Allowed statuses; empty means all.
    pub statuses: Vec<TaskStatus>,
    /// Only tasks carrying this tag.
    pub tag: Option<String>,
}

impl TaskFilter {
    /// Open, in progress and blocked.
    pub fn active() -> Self {
        Self {
            statuses: vec![
                TaskStatus::Open,
                TaskStatus::InProgress,
                TaskStatus::Blocked,
            ],
            tag: None,
        }
    }
}

/// A dependency edge: `task_id` waits on `depends_on_id`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TaskDep {
    /// The waiting task.
    pub task_id: String,
    /// The task it waits on.
    pub depends_on_id: String,
}

/// A journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Per-workspace number shown as `Jn`.
    pub seq: i64,
    /// Kind.
    pub kind: JournalKind,
    /// Text.
    pub text: String,
    /// Where the claim comes from.
    pub evidence: Evidence,
    /// Linked task.
    pub task_id: Option<String>,
    /// Created, unix ms.
    pub created_ms: i64,
}

/// A memory: something Little Guy keeps in mind for this workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Per-workspace number shown as `Mn`.
    pub seq: i64,
    /// Text.
    pub text: String,
    /// Pinned memories go into every prompt.
    pub pinned: bool,
    /// Who saved it.
    pub source: MemorySource,
    /// Created, unix ms.
    pub created_ms: i64,
    /// Last change, unix ms.
    pub updated_ms: i64,
}

/// A tracked stretch of time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeEntry {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Task worked on, if any.
    pub task_id: Option<String>,
    /// Free note.
    pub note: String,
    /// Start, unix ms.
    pub start_ms: i64,
    /// End, unix ms; `None` while running.
    pub end_ms: Option<i64>,
    /// Entered as a duration rather than started and stopped.
    pub manual: bool,
}

/// A conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Title.
    pub title: String,
    /// Attributed summary of turns that no longer fit the context.
    pub summary: Option<String>,
    /// The last message the summary covers.
    pub summary_upto_message_id: Option<String>,
    /// Created, unix ms.
    pub created_ms: i64,
    /// Last change, unix ms.
    pub updated_ms: i64,
}

/// A chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Id.
    pub id: String,
    /// Conversation.
    pub conversation_id: String,
    /// Owning workspace (always the conversation's).
    pub workspace_id: String,
    /// Role.
    pub role: MessageRole,
    /// Text.
    pub text: String,
    /// Created, unix ms.
    pub created_ms: i64,
    /// Optional JSON metadata (tool call ids, model profile, ...).
    pub meta: Option<String>,
}

/// One audited model tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRecord {
    /// Id.
    pub id: String,
    /// Workspace the call ran in.
    pub workspace_id: String,
    /// Conversation it belongs to.
    pub conversation_id: Option<String>,
    /// Tool name.
    pub name: String,
    /// Arguments as JSON.
    pub args: String,
    /// One-line summary of the result.
    pub result_summary: String,
    /// Created, unix ms.
    pub created_ms: i64,
    /// JSON describing how to reverse the call; `None` for reads/failures.
    pub undo: Option<String>,
    /// Whether it has been undone.
    pub undone: bool,
}

/// What a search hit points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchKind {
    /// A task.
    Task,
    /// A journal entry.
    Journal,
    /// A memory.
    Memory,
    /// A chat message (user, assistant or note; tool output is not indexed).
    Message,
    /// An untriaged inbox item.
    Inbox,
}

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// Kind of record.
    pub kind: SearchKind,
    /// Record id.
    pub id: String,
    /// Per-workspace number for tasks, journal, memories and inbox.
    pub seq: Option<i64>,
    /// Short excerpt around the match (plain text).
    pub snippet: String,
    /// Record time, unix ms.
    pub created_ms: i64,
    /// bm25 rank; lower is better.
    pub rank: f64,
}

pub(crate) fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::Invalid(msg.into())
}
