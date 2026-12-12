//! EXPERIMENTAL. Read-only Teams chats through Microsoft Graph, as an MCP
//! server over stdio (`little-guy-teams.exe`).
//!
//! It signs in to Microsoft in the browser (authorization code with PKCE,
//! redirected to this computer) with an app the user registers, asks only
//! for `Chat.Read`, `User.Read` and `offline_access`, and keeps the tokens
//! in Windows Credential Manager. The tools list chats and read one chat's
//! messages; nothing here sends, edits, reacts or marks anything.
//!
//! [`server::Server`] speaks MCP and formats the answers; [`Teams`] is what
//! it reads from: [`graph::Graph`] in the program, a fake in tests.

pub mod auth;
pub mod graph;
pub mod html;
pub mod server;

/// One chat in a list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chat {
    /// Graph's id, for reading it later. Never shown.
    pub id: String,
    /// The chat's name, or who is in it.
    pub title: String,
    /// "1:1", "group" or "meeting".
    pub kind: &'static str,
    /// When the last message was sent (Unix seconds).
    pub last_at: Option<i64>,
    /// Who sent it ("You" for you).
    pub last_from: String,
    pub last_text: String,
    /// Someone else wrote since you last read it.
    pub unread: bool,
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Msg {
    pub at: i64,
    /// "You" for you.
    pub from: String,
    pub text: String,
    /// Files and cards it carries, by name.
    pub attachments: Vec<String>,
    pub important: bool,
    pub edited: bool,
}

/// Where the chats come from.
pub trait Teams {
    /// The most recently active chats, newest first.
    fn chats(&mut self, max: usize) -> Result<Vec<Chat>, String>;
    /// The newest `max` messages of a chat, newest first.
    fn messages(&mut self, chat: &str, max: usize) -> Result<Vec<Msg>, String>;
    /// Now, in Unix seconds.
    fn now(&self) -> i64;
}
