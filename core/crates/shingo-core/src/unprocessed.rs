//! Envelopes taken from the server but not yet handled, like
//! Signal-Desktop's `unprocessed` table (`decryptAndCacheBatch`,
//! `getAllUnprocessedAndIncrementAttempts`): what decrypted is kept with
//! the session state it moved, before the server is told it arrived, so a
//! message whose handling failed is tried again rather than lost.

use rusqlite::{OptionalExtension as _, params};

use crate::store::{Result, Store};

/// Tries before an envelope is given up, Signal-Desktop's
/// `MAX_UNPROCESSED_ATTEMPTS`.
pub const MAX_ATTEMPTS: u32 = 10;
/// How old one gets before it's given up, as Signal-Desktop's cutoff.
pub const MAX_AGE: u64 = 45 * 24 * 60 * 60 * 1000;

/// An envelope kept to handle again.
#[derive(Debug, PartialEq)]
pub struct Unprocessed {
    pub id: i64,
    /// As the server sent it.
    pub envelope: Vec<u8>,
    /// What it decrypted to: its sender, device, number and `Content`;
    /// none when it didn't get that far.
    pub decrypted: Option<(String, u32, Option<String>, Vec<u8>)>,
}

const QUERY: &str =
    "SELECT id, envelope, sender, sender_device, sender_e164, content FROM unprocessed";

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Unprocessed> {
    let sender: Option<String> = row.get(2)?;
    let content: Option<Vec<u8>> = row.get(5)?;
    Ok(Unprocessed {
        id: row.get(0)?,
        envelope: row.get(1)?,
        decrypted: match (sender, content) {
            (Some(sender), Some(content)) => Some((sender, row.get(3)?, row.get(4)?, content)),
            _ => None,
        },
    })
}

impl Store {
    pub fn keep_unprocessed(
        &self,
        envelope: &[u8],
        decrypted: Option<(&str, u32, Option<&str>, &[u8])>,
        now: u64,
    ) -> Result<i64> {
        let connection = self.connection();
        let (sender, device, e164, content) = match decrypted {
            Some((sender, device, e164, content)) => {
                (Some(sender), Some(device), e164, Some(content))
            }
            None => (None, None, None, None),
        };
        connection.execute(
            "INSERT INTO unprocessed (envelope, sender, sender_device, sender_e164, content,
                 received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![envelope, sender, device, e164, content, now as i64],
        )?;
        Ok(connection.last_insert_rowid())
    }

    /// It decrypted when tried again: kept as what it decrypted to.
    pub fn set_unprocessed_decrypted(
        &self,
        id: i64,
        sender: &str,
        device: u32,
        e164: Option<&str>,
        content: &[u8],
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE unprocessed SET sender = ?2, sender_device = ?3, sender_e164 = ?4,
                 content = ?5
             WHERE id = ?1",
            params![id, sender, device, e164, content],
        )?;
        Ok(())
    }

    pub fn forget_unprocessed(&self, id: i64) -> Result<()> {
        self.connection()
            .execute("DELETE FROM unprocessed WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The ones to try again, oldest first, each counted as tried; those
    /// tried too often or kept too long are given up.
    pub fn take_unprocessed(&self, now: u64) -> Result<Vec<Unprocessed>> {
        let connection = self.connection();
        let given_up = connection.execute(
            "DELETE FROM unprocessed WHERE attempts >= ?1 OR received_at < ?2",
            params![MAX_ATTEMPTS, now.saturating_sub(MAX_AGE) as i64],
        )?;
        if given_up > 0 {
            log::warn!("gave up {given_up} envelopes that couldn't be handled");
        }
        connection.execute("UPDATE unprocessed SET attempts = attempts + 1", [])?;
        let mut statement = connection.prepare(&format!("{QUERY} ORDER BY id"))?;
        let rows = statement
            .query_map([], from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// One that was kept, unless it's gone.
    pub fn unprocessed(&self, id: i64) -> Result<Option<Unprocessed>> {
        Ok(self
            .connection()
            .query_row(&format!("{QUERY} WHERE id = ?1"), [id], from_row)
            .optional()?)
    }

    /// Whether any wait, for tests.
    #[cfg(test)]
    pub fn unprocessed_count(&self) -> Result<i64> {
        Ok(self
            .connection()
            .query_row("SELECT COUNT(*) FROM unprocessed", [], |row| row.get(0))?)
    }
}
