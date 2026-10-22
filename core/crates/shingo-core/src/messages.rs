//! Conversations and messages as stored locally, and as shown to the UI.

use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;

use crate::store::{Result, Store};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
}

impl ConversationKind {
    fn from_column(value: i64) -> Self {
        if value == 1 { Self::Group } else { Self::Direct }
    }

    fn column(self) -> i64 {
        match self {
            Self::Direct => 0,
            Self::Group => 1,
        }
    }
}

/// Outgoing message progress; incoming messages are always `Delivered`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Sending,
    Failed,
    Sent,
    Delivered,
    Read,
}

impl MessageStatus {
    fn from_column(value: i64) -> Self {
        match value {
            0 => Self::Sending,
            1 => Self::Failed,
            2 => Self::Sent,
            4 => Self::Read,
            _ => Self::Delivered,
        }
    }

    fn column(self) -> i64 {
        match self {
            Self::Sending => 0,
            Self::Failed => 1,
            Self::Sent => 2,
            Self::Delivered => 3,
            Self::Read => 4,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub title: String,
    pub last_activity: u64,
    pub unread: u32,
    pub preview: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Message {
    pub id: i64,
    pub conversation_id: String,
    pub author: String,
    pub outgoing: bool,
    pub sent_at: u64,
    pub body: String,
    pub status: MessageStatus,
}

pub struct NewMessage<'a> {
    pub conversation_id: &'a str,
    pub author: &'a str,
    pub author_device: u32,
    pub sent_at: u64,
    pub received_at: u64,
    pub outgoing: bool,
    pub body: &'a str,
    pub status: MessageStatus,
}

fn fallback_title(id: &str, kind: ConversationKind, e164: Option<String>) -> String {
    match kind {
        ConversationKind::Group => "Group".to_owned(),
        ConversationKind::Direct => e164.unwrap_or_else(|| {
            let short: String = id.chars().take(8).collect();
            format!("Unknown ({short})")
        }),
    }
}

impl Store {
    pub fn ensure_conversation(&self, id: &str, kind: ConversationKind) -> Result<()> {
        self.connection().execute(
            "INSERT OR IGNORE INTO conversations (id, kind) VALUES (?1, ?2)",
            params![id, kind.column()],
        )?;
        Ok(())
    }

    pub fn set_conversation_e164(&self, id: &str, e164: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET e164 = ?2 WHERE id = ?1",
            params![id, e164],
        )?;
        Ok(())
    }

    pub fn set_conversation_title(&self, id: &str, title: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    /// Returns whether the key is new, in which case the profile needs
    /// fetching again.
    pub fn set_conversation_profile_key(&self, id: &str, profile_key: &[u8]) -> Result<bool> {
        let changed = self.connection().execute(
            "UPDATE conversations SET profile_key = ?2
             WHERE id = ?1 AND (profile_key IS NULL OR profile_key != ?2)",
            params![id, profile_key],
        )?;
        Ok(changed > 0)
    }

    /// Direct conversations whose profile we haven't fetched with the
    /// current profile key.
    pub fn profiles_to_fetch(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id, profile_key FROM conversations
             WHERE kind = 0 AND profile_key IS NOT NULL
                AND (profile_fetched_key IS NULL OR profile_fetched_key != profile_key)",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_profile_name(&self, id: &str, name: Option<&str>, fetched_with: &[u8]) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET profile_name = ?2, profile_fetched_key = ?3 WHERE id = ?1",
            params![id, name, fetched_with],
        )?;
        Ok(())
    }

    /// Stores a message unless we already have it, which happens when the
    /// server redelivers. Returns the stored message if it was new.
    pub fn insert_message(&self, message: &NewMessage<'_>) -> Result<Option<Message>> {
        let connection = self.connection();
        let inserted = connection.execute(
            "INSERT OR IGNORE INTO messages
                (conversation_id, author, author_device, sent_at, received_at,
                 outgoing, body, status, read)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?6)",
            params![
                message.conversation_id,
                message.author,
                message.author_device,
                message.sent_at as i64,
                message.received_at as i64,
                message.outgoing,
                message.body,
                message.status.column(),
            ],
        )?;
        if inserted == 0 {
            return Ok(None);
        }
        let id = connection.last_insert_rowid();
        connection.execute(
            "UPDATE conversations SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
            params![message.conversation_id, message.sent_at as i64],
        )?;
        Ok(Some(Message {
            id,
            conversation_id: message.conversation_id.to_owned(),
            author: message.author.to_owned(),
            outgoing: message.outgoing,
            sent_at: message.sent_at,
            body: message.body.to_owned(),
            status: message.status,
        }))
    }

    /// Raises the status of our messages with the given timestamps, returns
    /// the messages that changed.
    pub fn update_outgoing_status(
        &self,
        sent_at: &[u64],
        status: MessageStatus,
    ) -> Result<Vec<Message>> {
        let mut changed = Vec::new();
        for &timestamp in sent_at {
            let message = {
                let connection = self.connection();
                let updated = connection.execute(
                    "UPDATE messages SET status = ?2
                     WHERE outgoing = 1 AND sent_at = ?1 AND status < ?2",
                    params![timestamp as i64, status.column()],
                )?;
                if updated == 0 {
                    continue;
                }
                connection
                    .query_row(
                        "SELECT id, conversation_id, author, outgoing, sent_at, body, status
                         FROM messages WHERE outgoing = 1 AND sent_at = ?1",
                        [timestamp as i64],
                        message_from_row,
                    )
                    .optional()?
            };
            changed.extend(message);
        }
        Ok(changed)
    }

    pub fn conversation(&self, id: &str) -> Result<Option<Conversation>> {
        Ok(self
            .connection()
            .query_row(
                &format!("{CONVERSATION_QUERY} WHERE c.id = ?1"),
                [id],
                conversation_from_row,
            )
            .optional()?)
    }

    pub fn conversations(&self) -> Result<Vec<Conversation>> {
        let connection = self.connection();
        let mut statement = connection.prepare(&format!(
            "{CONVERSATION_QUERY} WHERE c.last_activity > 0 ORDER BY c.last_activity DESC"
        ))?;
        let rows = statement.query_map([], conversation_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Up to `limit` messages before `before_id` (or the newest ones),
    /// oldest first.
    pub fn messages(
        &self,
        conversation_id: &str,
        before_id: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id, conversation_id, author, outgoing, sent_at, body, status
             FROM messages
             WHERE conversation_id = ?1 AND id < ?2
             ORDER BY sent_at DESC, id DESC
             LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![conversation_id, before_id.unwrap_or(i64::MAX), limit],
            message_from_row,
        )?;
        let mut result: Vec<Message> = rows.collect::<std::result::Result<_, _>>()?;
        result.reverse();
        Ok(result)
    }

    pub fn set_message_status(&self, id: i64, status: MessageStatus) -> Result<()> {
        self.connection().execute(
            "UPDATE messages SET status = ?2 WHERE id = ?1",
            params![id, status.column()],
        )?;
        Ok(())
    }

    pub fn mark_read(&self, conversation_id: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE messages SET read = 1 WHERE conversation_id = ?1 AND read = 0",
            [conversation_id],
        )?;
        Ok(())
    }

    /// Our other device read the message `(author, sent_at)` and so
    /// everything before it in that conversation. Returns the conversation.
    pub fn mark_read_until(&self, author: &str, sent_at: u64) -> Result<Option<String>> {
        let connection = self.connection();
        let conversation_id: Option<String> = connection
            .query_row(
                "SELECT conversation_id FROM messages WHERE author = ?1 AND sent_at = ?2",
                params![author, sent_at as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(conversation_id) = &conversation_id {
            connection.execute(
                "UPDATE messages SET read = 1
                 WHERE conversation_id = ?1 AND sent_at <= ?2 AND read = 0",
                params![conversation_id, sent_at as i64],
            )?;
        }
        Ok(conversation_id)
    }
}

const CONVERSATION_QUERY: &str = "
    SELECT c.id, c.kind, COALESCE(NULLIF(c.title, ''), c.profile_name), c.e164,
        c.last_activity,
        (SELECT COUNT(*) FROM messages u WHERE u.conversation_id = c.id AND u.read = 0),
        (SELECT body FROM messages m
         WHERE m.conversation_id = c.id
         ORDER BY m.sent_at DESC, m.id DESC LIMIT 1)
    FROM conversations c";

fn conversation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Conversation> {
    let id: String = row.get(0)?;
    let kind = ConversationKind::from_column(row.get(1)?);
    let title: Option<String> = row.get(2)?;
    let e164: Option<String> = row.get(3)?;
    let title = title
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| fallback_title(&id, kind, e164));
    Ok(Conversation {
        title,
        kind,
        last_activity: row.get::<_, i64>(4)? as u64,
        unread: row.get(5)?,
        preview: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        id,
    })
}

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        author: row.get(2)?,
        outgoing: row.get(3)?,
        sent_at: row.get::<_, i64>(4)? as u64,
        body: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        status: MessageStatus::from_column(row.get(6)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message<'a>(conversation_id: &'a str, sent_at: u64, body: &'a str) -> NewMessage<'a> {
        NewMessage {
            conversation_id,
            author: "them",
            author_device: 1,
            sent_at,
            received_at: sent_at + 1,
            outgoing: false,
            body,
            status: MessageStatus::Delivered,
        }
    }

    #[test]
    fn messages_are_deduplicated_and_paged() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        for index in 0..5u64 {
            let body = format!("message {index}");
            assert!(store
                .insert_message(&message("them", 100 + index, &body))
                .unwrap()
                .is_some());
        }
        assert!(store.insert_message(&message("them", 100, "again")).unwrap().is_none());

        let newest = store.messages("them", None, 2).unwrap();
        assert_eq!(
            newest.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            ["message 3", "message 4"]
        );
        let older = store.messages("them", Some(newest[0].id), 10).unwrap();
        assert_eq!(older.len(), 3);
        assert_eq!(older[0].body, "message 0");

        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.unread, 5);
        assert_eq!(conversation.preview, "message 4");
        assert_eq!(conversation.last_activity, 104);
        store.mark_read("them").unwrap();
        assert_eq!(store.conversations().unwrap()[0].unread, 0);
    }
}
