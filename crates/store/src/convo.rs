//! Conversations and their messages.

use crate::error::{Result, StoreError};
use crate::model::{invalid, Conversation, Message, MessageRole};
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

const CONV_COLS: &str =
    "id, workspace_id, title, summary, summary_upto_message_id, created_ms, updated_ms";
const MSG_COLS: &str = "id, conversation_id, workspace_id, role, text, created_ms, meta";

fn conv_row(r: &Row<'_>) -> rusqlite::Result<Conversation> {
    Ok(Conversation {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        title: r.get(2)?,
        summary: r.get(3)?,
        summary_upto_message_id: r.get(4)?,
        created_ms: r.get(5)?,
        updated_ms: r.get(6)?,
    })
}

fn msg_row(r: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get(0)?,
        conversation_id: r.get(1)?,
        workspace_id: r.get(2)?,
        role: r.get(3)?,
        text: r.get(4)?,
        created_ms: r.get(5)?,
        meta: r.get(6)?,
    })
}

impl Store {
    /// Start a conversation.
    pub fn create_conversation(
        &self,
        workspace_id: &str,
        title: &str,
        now_ms: i64,
    ) -> Result<Conversation> {
        let c = Conversation {
            id: self.new_id()?,
            workspace_id: workspace_id.to_owned(),
            title: title.trim().to_owned(),
            summary: None,
            summary_upto_message_id: None,
            created_ms: now_ms,
            updated_ms: now_ms,
        };
        self.conn().execute(
            &format!(
                "INSERT INTO conversations ({CONV_COLS}) VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5)"
            ),
            params![c.id, c.workspace_id, c.title, c.created_ms, c.updated_ms],
        )?;
        Ok(c)
    }

    /// One conversation by id.
    pub fn get_conversation(&self, workspace_id: &str, id: &str) -> Result<Option<Conversation>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {CONV_COLS} FROM conversations WHERE workspace_id = ?1 AND id = ?2"
                ),
                params![workspace_id, id],
                conv_row,
            )
            .optional()?)
    }

    /// Most recently updated conversations first, at most `limit`.
    pub fn list_conversations(&self, workspace_id: &str, limit: u32) -> Result<Vec<Conversation>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {CONV_COLS} FROM conversations WHERE workspace_id = ?1
             ORDER BY updated_ms DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![workspace_id, limit], conv_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Rename a conversation.
    pub fn rename_conversation(
        &self,
        workspace_id: &str,
        id: &str,
        title: &str,
        now_ms: i64,
    ) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE conversations SET title = ?3, updated_ms = ?4 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, title.trim(), now_ms],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("conversation"));
        }
        Ok(())
    }

    /// Store the attributed summary of older turns, up to and including
    /// `upto_message_id` (which must belong to this conversation).
    pub fn set_conversation_summary(
        &self,
        workspace_id: &str,
        id: &str,
        summary: &str,
        upto_message_id: &str,
        now_ms: i64,
    ) -> Result<()> {
        let owned: bool = self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM messages
                            WHERE id = ?1 AND conversation_id = ?2 AND workspace_id = ?3)",
            params![upto_message_id, id, workspace_id],
            |r| r.get(0),
        )?;
        if !owned {
            return Err(invalid("that message is not part of this conversation"));
        }
        let n = self.conn().execute(
            "UPDATE conversations SET summary = ?3, summary_upto_message_id = ?4, updated_ms = ?5
             WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, summary, upto_message_id, now_ms],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("conversation"));
        }
        Ok(())
    }

    /// Delete a conversation and its messages. Returns whether it existed.
    pub fn delete_conversation(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM conversations WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    /// Append a message; bumps the conversation's `updated_ms`. `meta`, if
    /// given, must be valid JSON.
    pub fn add_message(
        &self,
        workspace_id: &str,
        conversation_id: &str,
        role: MessageRole,
        text: &str,
        meta: Option<&str>,
        now_ms: i64,
    ) -> Result<Message> {
        self.atomically(|s| {
            let n = s.conn().execute(
                "UPDATE conversations SET updated_ms = max(updated_ms, ?3)
                 WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, conversation_id, now_ms],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("conversation"));
            }
            let m = Message {
                id: s.new_id()?,
                conversation_id: conversation_id.to_owned(),
                workspace_id: workspace_id.to_owned(),
                role,
                text: text.to_owned(),
                created_ms: now_ms,
                meta: meta.map(str::to_owned),
            };
            s.conn().execute(
                &format!("INSERT INTO messages ({MSG_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
                params![
                    m.id,
                    m.conversation_id,
                    m.workspace_id,
                    m.role,
                    m.text,
                    m.created_ms,
                    m.meta
                ],
            )?;
            Ok(m)
        })
    }

    /// The last `limit` messages of a conversation, in chronological order.
    pub fn recent_messages(
        &self,
        workspace_id: &str,
        conversation_id: &str,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT * FROM (
                 SELECT {MSG_COLS}, rowid AS rid FROM messages
                 WHERE workspace_id = ?1 AND conversation_id = ?2
                 ORDER BY created_ms DESC, rowid DESC LIMIT ?3
             ) ORDER BY created_ms, rid"
        ))?;
        let rows = stmt.query_map(params![workspace_id, conversation_id, limit], msg_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Messages after `after_message_id` (exclusive; `None` = from the
    /// start), chronological. Used to rebuild context after a summary. An
    /// id that is not in this conversation yields no messages.
    pub fn messages_after(
        &self,
        workspace_id: &str,
        conversation_id: &str,
        after_message_id: Option<&str>,
    ) -> Result<Vec<Message>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {MSG_COLS} FROM messages
             WHERE workspace_id = ?1 AND conversation_id = ?2
               AND (?3 IS NULL OR (created_ms, rowid) > (
                   SELECT created_ms, rowid FROM messages
                   WHERE id = ?3 AND conversation_id = ?2))
             ORDER BY created_ms, rowid"
        ))?;
        let rows = stmt.query_map(
            params![workspace_id, conversation_id, after_message_id],
            msg_row,
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}
