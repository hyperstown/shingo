//! What came before the message it's about, as when that one is late or
//! didn't decrypt and was asked for again: edits, reactions, votes and
//! deletes, what our other devices read, opened or deleted, and receipts
//! for what our phone sent. It waits here for the message, like in
//! Signal-Desktop's `ts/messageModifiers/`, which keep the envelopes of
//! the first as unprocessed and the rest as `syncTasks`.

use rusqlite::params;

use crate::messages::MessageStatus;
use crate::store::{Result, Store};

/// How long receipts and what our other devices did wait: when Desktop
/// drops its sync tasks (`dequeueOldestSyncTasks`).
pub const SYNC_MAX_AGE: u64 = 2 * 24 * 60 * 60 * 1000;

/// A change to a message that isn't here yet.
#[derive(Debug, PartialEq)]
pub struct EarlyChange {
    pub sender: String,
    pub device: u32,
    /// The envelope it came in, without what it carried.
    pub envelope: Vec<u8>,
    pub content: Vec<u8>,
}

impl Store {
    /// Keeps a change to the message `author` sent at `sent_at` until that
    /// comes, or the time `until`.
    pub fn keep_early_change(
        &self,
        author: &str,
        sent_at: u64,
        change: &EarlyChange,
        until: u64,
    ) -> Result<()> {
        self.connection().execute(
            "INSERT INTO early_changes
                (author, sent_at, sender, sender_device, envelope, content, until)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                author,
                sent_at as i64,
                change.sender,
                change.device,
                change.envelope,
                change.content,
                until as i64,
            ],
        )?;
        Ok(())
    }

    /// The changes that waited for a message that's here now, in the order
    /// they came. They don't wait any longer.
    pub fn take_early_changes(&self, author: &str, sent_at: u64) -> Result<Vec<EarlyChange>> {
        let connection = self.connection();
        let changes = connection
            .prepare_cached(
                "SELECT sender, sender_device, envelope, content FROM early_changes
                 WHERE author = ?1 AND sent_at = ?2 ORDER BY id",
            )?
            .query_map(params![author, sent_at as i64], |row| {
                Ok(EarlyChange {
                    sender: row.get(0)?,
                    device: row.get(1)?,
                    envelope: row.get(2)?,
                    content: row.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if !changes.is_empty() {
            connection.execute(
                "DELETE FROM early_changes WHERE author = ?1 AND sent_at = ?2",
                params![author, sent_at as i64],
            )?;
        }
        Ok(changes)
    }

    /// Gives up on messages that didn't come.
    pub fn prune_early_changes(&self, now: u64) -> Result<()> {
        let connection = self.connection();
        for table in ["early_changes", "early_receipts"] {
            connection
                .execute(&format!("DELETE FROM {table} WHERE until < ?1"), [now as i64])?;
        }
        Ok(())
    }
}

/// Keeps a receipt for something we sent at `sent_at` that isn't here: our
/// phone's copy of it may still come.
pub(crate) fn keep_receipt(
    connection: &rusqlite::Connection,
    recipient: &str,
    sent_at: u64,
    status: MessageStatus,
    at: u64,
    until: u64,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO early_receipts (sent_at, recipient, delivered_at, read_at, until)
         VALUES (?1, ?2, ?3, CASE WHEN ?4 THEN ?3 END, ?5)
         ON CONFLICT (sent_at, recipient) DO UPDATE SET
            read_at = COALESCE(read_at, excluded.read_at)",
        params![
            sent_at as i64,
            recipient,
            at as i64,
            status >= MessageStatus::Read,
            until as i64,
        ],
    )?;
    Ok(())
}

/// Counts the receipts that came before our message `id`, or the version of
/// it, sent at `sent_at`.
pub(crate) fn take_receipts(
    connection: &rusqlite::Connection,
    id: i64,
    sent_at: u64,
) -> rusqlite::Result<()> {
    let taken = connection
        .prepare_cached(
            "INSERT OR IGNORE INTO receipts (message_id, recipient, delivered_at, read_at)
             SELECT ?1, recipient, delivered_at, read_at FROM early_receipts WHERE sent_at = ?2",
        )?
        .execute(params![id, sent_at as i64])?;
    if taken == 0 {
        return Ok(());
    }
    connection.execute(
        "UPDATE messages SET status = MAX(status, CASE
            WHEN EXISTS (SELECT 1 FROM receipts WHERE message_id = ?1 AND read_at IS NOT NULL)
                THEN ?2 ELSE ?3 END)
         WHERE id = ?1",
        params![id, MessageStatus::Read.column(), MessageStatus::Delivered.column()],
    )?;
    connection.execute("DELETE FROM early_receipts WHERE sent_at = ?1", [sent_at as i64])?;
    Ok(())
}
