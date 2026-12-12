//! Read-only mail and calendar from classic Outlook on this computer, as an
//! MCP server over stdio (`little-guy-mail.exe`).
//!
//! Outlook is reached through its own automation interface (COM), so there
//! is no sign-in and nothing new leaves the computer: the mail is only what
//! Outlook already holds. The tools list folders, list and search mail, read
//! one message, and list and read calendar entries. None of them sends,
//! answers, moves, deletes, flags or marks anything, and reading a message
//! does not mark it read.
//!
//! [`server::Server`] speaks MCP and formats the answers; [`Mailbox`] is what
//! it reads from: [`outlook::Outlook`] in the program, a fake in tests.

pub mod date;
pub mod rpc;
pub mod server;
pub mod text;

#[cfg(windows)]
mod disp;
#[cfg(windows)]
pub mod outlook;

/// What to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// A folder name or path (`inbox`, `sent`, `Inbox/Projects`); `None`
    /// is the inbox.
    pub folder: Option<String>,
    pub unread_only: bool,
    /// Only mail from the last this many days.
    pub days: u32,
    /// Only mail whose sender's name or address holds this (any case).
    pub from: Option<String>,
    /// Only mail with this in its subject, sender or text.
    pub search: Option<String>,
    /// At most this many, newest first.
    pub max: usize,
}

/// One message in a list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Summary {
    /// Outlook's ids, for reading it later. Never shown.
    pub entry: String,
    pub store: String,
    /// Local time, as an OLE date (days since 1899-12-30).
    pub received: f64,
    pub from: String,
    pub subject: String,
    pub unread: bool,
    pub attachments: u32,
    /// `None` for ordinary mail, else what it is ("meeting", "other").
    pub kind: Option<&'static str>,
}

/// One message, read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub summary: Summary,
    /// The sender's address, when Outlook gives a readable one.
    pub address: String,
    pub to: String,
    pub cc: String,
    pub body: String,
    pub attachments: Vec<String>,
    pub important: bool,
    pub categories: String,
}

/// A folder and its counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// `Mailbox name/Inbox/Projects`.
    pub path: String,
    pub unread: u32,
    pub total: u32,
}

/// One calendar entry (for a repeating one, one occurrence).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Event {
    /// Outlook's ids, for reading it later. Never shown.
    pub entry: String,
    pub store: String,
    /// OLE dates, local time.
    pub start: f64,
    pub end: f64,
    pub subject: String,
    pub location: String,
    pub all_day: bool,
    pub recurring: bool,
    /// "accepted", "tentative", "declined", "not answered", "organizer",
    /// "cancelled", or "" for your own appointment.
    pub response: &'static str,
    /// "free", "tentative", "out of office", "working elsewhere", or "" for
    /// busy.
    pub show_as: &'static str,
}

/// One calendar entry, read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventDetail {
    pub event: Event,
    pub organizer: String,
    pub required: String,
    pub optional: String,
    pub body: String,
    pub categories: String,
}

/// Where the mail comes from.
pub trait Mailbox {
    /// Every mail folder, at most a few levels down.
    fn folders(&mut self) -> Result<Vec<Folder>, String>;
    /// The folder's display name and its messages, newest first.
    fn list(&mut self, q: &Query) -> Result<(String, Vec<Summary>), String>;
    /// One message, by the ids from a [`Summary`].
    fn read(&mut self, entry: &str, store: &str) -> Result<Message, String>;
    /// Calendar entries that overlap `from`..`to` (OLE dates), by start time.
    fn events(&mut self, from: f64, to: f64, max: usize) -> Result<Vec<Event>, String>;
    /// One calendar entry from [`Mailbox::events`].
    fn event(&mut self, e: &Event) -> Result<EventDetail, String>;
    /// Now, local time, as an OLE date.
    fn now(&self) -> f64;
}
