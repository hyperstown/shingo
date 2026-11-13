//! Pinned messages and group admins' deletes. Mirrors Signal-Desktop's
//! `ts/messageModifiers/PinnedMessages.preload.ts`: up to three pins a
//! chat, the oldest giving way, for a while or for good, by anyone in a
//! 1:1 chat and in a group by those who may edit its details; and
//! `ts/util/canDeleteForEveryone.preload.ts`, by which a group's admins
//! may delete anyone's message for everyone within a day.

use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;

use crate::messages::Message;
use crate::store::{Result, Store};

/// Signal-Desktop's `global.pinnedMessageLimit` default.
pub const LIMIT: usize = 3;

/// How old a message an admin may still delete is, Signal-Desktop's
/// `global.adminDeleteMaxAgeInSeconds` default.
pub const ADMIN_DELETE_MAX_AGE: u64 = 24 * 60 * 60 * 1000;

/// A pinned message, as the bar over a chat shows it.
#[derive(Clone, Debug, Serialize)]
pub struct PinnedMessage {
    pub message: Message,
    pub pinned_at: u64,
    /// When it unpins itself; never without one.
    pub expires_at: Option<u64>,
}

/// What a group member may do, as far as pins and deletes go.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemberRights {
    pub admin: bool,
    /// May edit the group's details, and so pin.
    pub can_pin: bool,
}

impl Store {
    /// What `member` may do in group `group`, if they're in it.
    pub fn member_rights(&self, group: &str, member: &str) -> Result<Option<MemberRights>> {
        let connection = self.connection();
        let admin: Option<bool> = connection
            .query_row(
                "SELECT admin FROM group_members WHERE group_id = ?1 AND member = ?2",
                params![group, member],
                |row| row.get(0),
            )
            .optional()?;
        let Some(admin) = admin else {
            return Ok(None);
        };
        let access: i64 = connection
            .query_row(
                "SELECT attributes_access FROM groups WHERE id = ?1",
                [group],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default();
        Ok(Some(MemberRights {
            admin,
            can_pin: crate::groups::Access::from_column(access).allows(admin),
        }))
    }

    /// Pins a message until `expires_at`, or for good. A message pinned
    /// already takes the newer pin; the oldest pins beyond the limit are
    /// dropped. Returns whether it changed anything, like Signal-Desktop's
    /// `appendPinnedMessage`.
    pub fn pin_message(
        &self,
        message_id: i64,
        conversation_id: &str,
        pinned_at: u64,
        expires_at: Option<u64>,
    ) -> Result<bool> {
        let connection = self.connection();
        let existing: Option<i64> = connection
            .query_row(
                "SELECT pinned_at FROM pinned_messages WHERE message_id = ?1",
                [message_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some_and(|existing| existing as u64 > pinned_at) {
            return Ok(false);
        }
        connection.execute(
            "INSERT OR REPLACE INTO pinned_messages
                (message_id, conversation_id, pinned_at, expires_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                message_id,
                conversation_id,
                pinned_at as i64,
                expires_at.map(|at| at as i64)
            ],
        )?;
        connection.execute(
            "DELETE FROM pinned_messages WHERE conversation_id = ?1 AND message_id NOT IN (
                SELECT message_id FROM pinned_messages WHERE conversation_id = ?1
                ORDER BY pinned_at DESC, message_id DESC LIMIT ?2)",
            params![conversation_id, LIMIT as i64],
        )?;
        Ok(true)
    }

    /// Returns whether it was pinned.
    pub fn unpin_message(&self, message_id: i64) -> Result<bool> {
        Ok(self
            .connection()
            .execute("DELETE FROM pinned_messages WHERE message_id = ?1", [message_id])?
            > 0)
    }

    /// The chat's pinned messages that haven't run out at `now`, the
    /// newest pin first.
    pub fn pinned_messages(&self, conversation_id: &str, now: u64) -> Result<Vec<PinnedMessage>> {
        let pins: Vec<(i64, i64, Option<i64>)> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT message_id, pinned_at, expires_at FROM pinned_messages
                 WHERE conversation_id = ?1 AND (expires_at IS NULL OR expires_at > ?2)
                 ORDER BY pinned_at DESC, message_id DESC",
            )?;
            statement
                .query_map(params![conversation_id, now as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<std::result::Result<_, _>>()?
        };
        let mut result = Vec::with_capacity(pins.len());
        for (id, pinned_at, expires_at) in pins {
            if let Some(message) = self.message(id)? {
                result.push(PinnedMessage {
                    message,
                    pinned_at: pinned_at as u64,
                    expires_at: expires_at.map(|at| at as u64),
                });
            }
        }
        Ok(result)
    }

    /// Drops the pins that ran out by `now`. Returns their chats.
    pub fn expire_pins(&self, now: u64) -> Result<Vec<String>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "DELETE FROM pinned_messages WHERE expires_at IS NOT NULL AND expires_at <= ?1
             RETURNING conversation_id",
        )?;
        let mut chats: Vec<String> = statement
            .query_map([now as i64], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        chats.sort();
        chats.dedup();
        Ok(chats)
    }

    /// When the next pin runs out.
    pub fn next_pin_expiry(&self) -> Result<Option<u64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT MIN(expires_at) FROM pinned_messages WHERE expires_at IS NOT NULL",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .map(|at| at as u64))
    }

    /// Deletes a message for everyone as a group admin did: it shows who.
    pub fn mark_deleted_by(&self, id: i64, admin: &str) -> Result<()> {
        self.mark_deleted(id)?;
        self.connection()
            .execute("UPDATE messages SET deleted_by = ?2 WHERE id = ?1", params![id, admin])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ConversationKind, MessageStatus, NewMessage};

    fn insert(store: &Store, sent_at: u64) -> i64 {
        store
            .insert_message(&NewMessage {
                conversation_id: "chat",
                author: "them",
                author_device: 1,
                sent_at,
                received_at: sent_at,
                outgoing: false,
                body: "hi",
                status: MessageStatus::Delivered,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })
            .unwrap()
            .unwrap()
            .id
    }

    #[test]
    fn three_pins_at_most_and_they_run_out() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("chat", ConversationKind::Direct).unwrap();
        let ids: Vec<i64> = (1..=4).map(|at| insert(&store, at)).collect();
        for (at, &id) in ids.iter().enumerate() {
            assert!(store.pin_message(id, "chat", 100 + at as u64, None).unwrap());
        }
        let pinned = |now| {
            store
                .pinned_messages("chat", now)
                .unwrap()
                .into_iter()
                .map(|pin| pin.message.id)
                .collect::<Vec<_>>()
        };
        // The oldest pin gave way.
        assert_eq!(pinned(0), [ids[3], ids[2], ids[1]]);
        // An older pin of a pinned message changes nothing.
        assert!(!store.pin_message(ids[3], "chat", 50, Some(60)).unwrap());
        assert!(store.pin_message(ids[2], "chat", 200, Some(300)).unwrap());
        assert_eq!(pinned(0), [ids[2], ids[3], ids[1]]);
        assert_eq!(pinned(300), [ids[3], ids[1]]);
        assert_eq!(store.next_pin_expiry().unwrap(), Some(300));
        assert_eq!(store.expire_pins(300).unwrap(), ["chat"]);
        assert!(store.unpin_message(ids[3]).unwrap());
        assert!(!store.unpin_message(ids[3]).unwrap());
        // Deleted for everyone, it's unpinned and shows who deleted it.
        store.mark_deleted_by(ids[1], "admin").unwrap();
        assert!(pinned(0).is_empty());
        let deleted = store.message(ids[1]).unwrap().unwrap();
        assert!(deleted.deleted);
        assert_eq!(deleted.deleted_by.as_deref(), Some("admin"));
    }
}
