//! What we sent, kept a while so a message someone couldn't decrypt can go
//! to them again; Signal-Desktop's sendLog (`insertSentProto`,
//! `getSentProtoByRecipient`) and `onRetryRequest` in
//! `ts/util/handleRetry.preload.ts`.

use rusqlite::{OptionalExtension as _, params};

use crate::store::{Result, Store};

/// How long sent messages are kept for answering retry requests,
/// Signal-Desktop's `desktop.retryRespondMaxAge` default.
pub const MAX_AGE: u64 = 14 * 24 * 60 * 60 * 1000;

/// A message to send again.
#[derive(Debug, PartialEq)]
pub struct Sent {
    pub conversation_id: String,
    /// The `Content`, unpadded.
    pub content: Vec<u8>,
    pub urgent: bool,
}

impl Store {
    /// Keeps what was sent at `timestamp` to `recipients` in a chat, if
    /// there are any. Returns its id.
    pub fn log_sent(
        &self,
        timestamp: u64,
        conversation_id: &str,
        content: &[u8],
        urgent: bool,
        recipients: &[String],
        now: u64,
    ) -> Result<Option<i64>> {
        if recipients.is_empty() {
            return Ok(None);
        }
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        transaction.execute(
            "INSERT INTO send_log (timestamp, conversation_id, content, urgent, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![timestamp as i64, conversation_id, content, urgent, now as i64],
        )?;
        let id = transaction.last_insert_rowid();
        for recipient in recipients {
            transaction.execute(
                "INSERT OR IGNORE INTO send_log_recipients (log_id, recipient) VALUES (?1, ?2)",
                params![id, recipient],
            )?;
        }
        transaction.commit()?;
        Ok(Some(id))
    }

    /// What we sent `recipient` at `timestamp`, if we kept it.
    pub fn sent_to(&self, recipient: &str, timestamp: u64) -> Result<Option<Sent>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT l.conversation_id, l.content, l.urgent FROM send_log l
                 JOIN send_log_recipients r ON r.log_id = l.id
                 WHERE r.recipient = ?1 AND l.timestamp = ?2
                 ORDER BY l.id DESC LIMIT 1",
                params![recipient, timestamp as i64],
                |row| {
                    Ok(Sent {
                        conversation_id: row.get(0)?,
                        content: row.get(1)?,
                        urgent: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Forgets what was sent at `timestamp`, as when it was deleted for
    /// everyone and mustn't go again.
    pub fn forget_sent(&self, timestamp: u64) -> Result<()> {
        self.connection()
            .execute("DELETE FROM send_log WHERE timestamp = ?1", [timestamp as i64])?;
        Ok(())
    }

    /// Forgets a message we kept, as it reached nobody.
    pub(crate) fn forget_logged(&self, id: i64) -> Result<()> {
        self.connection().execute("DELETE FROM send_log WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Drops what was sent before `before`.
    pub fn prune_send_log(&self, before: u64) -> Result<()> {
        self.connection()
            .execute("DELETE FROM send_log WHERE created_at < ?1", [before as i64])?;
        Ok(())
    }
}

/// Forgets what was sent of a message and its edits, as it's gone,
/// Signal-Desktop's `deleteSentProtoByMessageId`. Before the message goes.
pub(crate) fn forget_sent_message(
    connection: &rusqlite::Connection,
    message_id: i64,
) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM send_log WHERE id IN (
            SELECT l.id FROM send_log l JOIN messages m ON m.conversation_id = l.conversation_id
            WHERE m.id = ?1 AND (l.timestamp = m.sent_at OR l.timestamp IN (
                SELECT sent_at FROM message_revisions WHERE message_id = ?1)))",
        [message_id],
    )?;
    Ok(())
}

/// The same for a chat's messages sent up to `until`.
pub(crate) fn forget_sent_in(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    until: i64,
) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM send_log WHERE conversation_id = ?1 AND timestamp IN (
            SELECT sent_at FROM messages WHERE conversation_id = ?1 AND sent_at <= ?2
            UNION SELECT r.sent_at FROM message_revisions r JOIN messages m ON m.id = r.message_id
            WHERE m.conversation_id = ?1 AND m.sent_at <= ?2)",
        params![conversation_id, until],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_messages_are_kept_for_their_recipients() {
        let store = Store::open_in_memory().unwrap();
        let recipients = ["alice".to_owned(), "bob".to_owned()];
        store.log_sent(100, "group", b"hello", true, &recipients, 1000).unwrap();
        let sent = Sent {
            conversation_id: "group".into(),
            content: b"hello".to_vec(),
            urgent: true,
        };
        assert_eq!(store.sent_to("bob", 100).unwrap(), Some(sent));
        assert_eq!(store.sent_to("carol", 100).unwrap(), None);
        assert_eq!(store.sent_to("bob", 101).unwrap(), None);
        store.prune_send_log(1000).unwrap();
        assert!(store.sent_to("alice", 100).unwrap().is_some());
        store.prune_send_log(1001).unwrap();
        assert!(store.sent_to("alice", 100).unwrap().is_none());
        store.log_sent(200, "alice", b"hi", false, &recipients[..1], 2000).unwrap();
        store.forget_sent(200).unwrap();
        assert!(store.sent_to("alice", 200).unwrap().is_none());
    }
}
