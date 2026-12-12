//! Read-only mail from classic Outlook on this computer, as an MCP server
//! over stdio (`little-guy-mail.exe`).
//!
//! Outlook is reached through its own automation interface (COM), so there
//! is no sign-in and nothing new leaves the computer: the mail is only what
//! Outlook already holds. The tools list folders, list and search mail and
//! read one message. None of them sends, moves, deletes, flags or marks
//! anything, and reading a message does not mark it read.
//!
//! [`server::Server`] speaks MCP and formats the answers; [`Mailbox`] is what
//! it reads from: [`outlook::Outlook`] in the program, a fake in tests.

pub mod date;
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

/// Where the mail comes from.
pub trait Mailbox {
    /// Every mail folder, at most a few levels down.
    fn folders(&mut self) -> Result<Vec<Folder>, String>;
    /// The folder's display name and its messages, newest first.
    fn list(&mut self, q: &Query) -> Result<(String, Vec<Summary>), String>;
    /// One message, by the ids from a [`Summary`].
    fn read(&mut self, entry: &str, store: &str) -> Result<Message, String>;
    /// Now, local time, as an OLE date.
    fn now(&self) -> f64;
}
