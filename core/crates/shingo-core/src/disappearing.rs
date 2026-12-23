//! Disappearing messages: each conversation's timer, and the countdown of
//! each message, which starts when it's read (when it's sent for ours).
//! Mirrors `updateExpirationTimer` in Signal-Desktop's
//! `ts/models/conversations.preload.ts` and its expiring messages deletion
//! service.

use rusqlite::{OptionalExtension as _, params};

use crate::groups::{GroupChange, GroupUpdate};
use crate::messages::Message;
use crate::store::{Result, Store};

/// What a 1:1 conversation starts with, from Signal-Desktop's
/// `INITIAL_EXPIRE_TIMER_VERSION`.
const INITIAL_VERSION: u32 = 1;

/// A conversation's timer for new messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    /// 0 when messages don't disappear.
    pub seconds: u32,
    /// 1:1 chats only: changes that come with an older version are stale.
    /// Groups change their timer through the group servers instead.
    pub version: Option<u32>,
}

impl Timer {
    /// When a message whose countdown starts at `start` disappears.
    pub fn expires_at(&self, start: u64) -> Option<u64> {
        (self.seconds > 0).then(|| start + u64::from(self.seconds) * 1000)
    }
}

/// Ours count down once they're sent, not while they wait or when they
/// failed.
macro_rules! sent_sql {
    () => {
        "status NOT IN (0, 1)"
    };
}

/// Starts the countdown of read messages in a conversation that have a
/// timer but no end yet, as of `start`.
pub(crate) fn start_expiry(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    start: u64,
) -> rusqlite::Result<usize> {
    connection.execute(
        concat!(
            "UPDATE messages INDEXED BY messages_expiry_unstarted
             SET expires_at = ?2 + expire_timer * 1000
             WHERE conversation_id = ?1 AND read = 1 AND expire_timer > 0 AND expires_at IS NULL
                AND ",
            sent_sql!()
        ),
        params![conversation_id, start as i64],
    )
}

/// Moves back the countdowns of a conversation's incoming messages up to
/// `until` that started after `start`, when our other device read them.
pub(crate) fn start_expiry_earlier(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    until: i64,
    start: u64,
) -> rusqlite::Result<usize> {
    connection.execute(
        "UPDATE messages INDEXED BY messages_by_expiry
         SET expires_at = ?3 + expire_timer * 1000
         WHERE expires_at > ?3 + expire_timer * 1000 AND expires_at > ?3
            AND conversation_id = ?1 AND outgoing = 0 AND id <= ?2",
        params![conversation_id, until, start as i64],
    )
}

impl Store {
    pub fn conversation_timer(&self, id: &str) -> Result<Timer> {
        let connection = self.connection();
        let group: Option<u32> = connection
            .query_row("SELECT timer FROM groups WHERE id = ?1", [id], |row| row.get(0))
            .optional()?;
        if let Some(seconds) = group {
            return Ok(Timer {
                seconds,
                version: None,
            });
        }
        let direct = connection
            .query_row(
                "SELECT expire_timer, expire_timer_version FROM conversations WHERE id = ?1",
                [id],
                |row| {
                    Ok(Timer {
                        seconds: row.get(0)?,
                        version: Some(row.get(1)?),
                    })
                },
            )
            .optional()?;
        Ok(direct.unwrap_or(Timer {
            seconds: 0,
            version: Some(INITIAL_VERSION),
        }))
    }

    /// `actor` sent a 1:1 message carrying a timer. Unless its version is
    /// older than ours, it becomes the chat's timer; returns the notice
    /// when that changed it.
    pub fn apply_timer(
        &self,
        id: &str,
        actor: &str,
        seconds: u32,
        version: u32,
        sent_at: u64,
    ) -> Result<Option<Message>> {
        if self.update_timer(id, seconds, version)? {
            self.insert_timer_notice(id, actor, seconds, sent_at)
        } else {
            Ok(None)
        }
    }

    /// The phone's contact list has a 1:1 chat's timer, which isn't in the
    /// storage service: applied like one from a message, without a notice.
    /// Returns whether it changed.
    pub fn sync_timer(&self, id: &str, seconds: u32, version: u32) -> Result<bool> {
        self.update_timer(id, seconds, version)
    }

    fn update_timer(&self, id: &str, seconds: u32, version: u32) -> Result<bool> {
        // Clients from before versions don't get to change timers.
        if version == 0 {
            return Ok(false);
        }
        let current = self.conversation_timer(id)?;
        let Some(local) = current.version else {
            return Ok(false);
        };
        if version < local {
            return Ok(false);
        } else if version > local {
            self.connection().execute(
                "UPDATE conversations SET expire_timer_version = ?2 WHERE id = ?1",
                params![id, version],
            )?;
        }
        if seconds == current.seconds {
            return Ok(false);
        }
        self.connection().execute(
            "UPDATE conversations SET expire_timer = ?2 WHERE id = ?1",
            params![id, seconds],
        )?;
        Ok(true)
    }

    /// We changed a 1:1 chat's timer. Returns the version to send with
    /// the change, and its notice.
    pub fn set_own_timer(
        &self,
        id: &str,
        seconds: u32,
        sent_at: u64,
    ) -> Result<(u32, Option<Message>)> {
        let current = self.conversation_timer(id)?;
        let version = current
            .version
            .unwrap_or(INITIAL_VERSION)
            .saturating_add(1);
        self.connection().execute(
            "UPDATE conversations SET expire_timer = ?2, expire_timer_version = ?3
             WHERE id = ?1",
            params![id, seconds, version],
        )?;
        let notice = self.insert_timer_notice(id, &self.local_aci(), seconds, sent_at)?;
        Ok((version, notice))
    }

    /// We write to someone. If nobody wrote there yet, the chat gets the
    /// default timer; returns its notice then. Like Signal-Desktop's
    /// `maybeApplyUniversalTimer`, where notices like that of a changed
    /// safety number don't count as writing either.
    pub fn apply_default_timer(&self, id: &str, sent_at: u64) -> Result<Option<Message>> {
        let seconds = crate::account::default_timer(self);
        if seconds == 0 {
            return Ok(None);
        }
        let new: bool = self
            .connection()
            .query_row(
                "SELECT c.expire_timer = 0 AND NOT EXISTS (
                    SELECT 1 FROM messages m WHERE m.conversation_id = c.id
                        AND COALESCE(json_extract(m.data, '$.updates[0].type'), '')
                            NOT IN ('safety_number_changed', 'verified'))
                 FROM conversations c WHERE c.id = ?1 AND c.kind = 0",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default();
        if !new {
            return Ok(None);
        }
        let (_, notice) = self.set_own_timer(id, seconds, sent_at)?;
        Ok(notice)
    }

    /// "Alice set the disappearing message time to 1 week.", shown above
    /// the message that changed it.
    fn insert_timer_notice(
        &self,
        id: &str,
        actor: &str,
        seconds: u32,
        sent_at: u64,
    ) -> Result<Option<Message>> {
        self.insert_group_change(
            id,
            actor,
            0,
            sent_at.saturating_sub(1),
            sent_at,
            &GroupChange {
                actor: Some(actor.to_owned()),
                revision: 0,
                updates: vec![GroupUpdate::Timer { seconds }],
            },
        )
    }

    /// Starts the countdowns that should be running: read messages that
    /// arrived while the countdown wasn't started on reading yet.
    pub fn start_pending_expiries(&self, now: u64) -> Result<()> {
        self.connection().execute(
            concat!(
                "UPDATE messages INDEXED BY messages_expiry_unstarted
                 SET expires_at = ?1 + expire_timer * 1000
                 WHERE read = 1 AND expire_timer > 0 AND expires_at IS NULL AND ",
                sent_sql!()
            ),
            [now as i64],
        )?;
        Ok(())
    }

    /// When the next message disappears.
    pub fn next_expiry(&self) -> Result<Option<u64>> {
        let next: Option<i64> = self.connection().query_row(
            "SELECT MIN(expires_at) FROM messages WHERE expires_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(next.map(|at| at.max(0) as u64))
    }

    /// Messages whose time is up.
    pub fn expired_messages(&self, now: u64) -> Result<Vec<i64>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id FROM messages WHERE expires_at IS NOT NULL AND expires_at <= ?1",
        )?;
        let rows = statement.query_map([now as i64], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ConversationKind, MessageStatus, NewMessage};

    fn incoming(store: &Store, sent_at: u64, expire_timer: u32) -> Message {
        store
            .insert_message(&NewMessage {
                conversation_id: "them",
                author: "them",
                author_device: 1,
                sent_at,
                received_at: sent_at,
                outgoing: false,
                body: "hi",
                status: MessageStatus::Delivered,
                attachments: &[],
                quote: None,
                expire_timer,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })
            .unwrap()
            .unwrap()
    }

    #[test]
    fn newer_versions_win() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let week = 7 * 24 * 60 * 60;

        assert!(store.apply_timer("them", "them", week, 0, 100).unwrap().is_none());
        let notice = store.apply_timer("them", "them", week, 2, 100).unwrap().unwrap();
        assert!(notice.service);
        assert_eq!(
            store.conversation_timer("them").unwrap(),
            Timer {
                seconds: week,
                version: Some(2)
            }
        );
        // A message from before the change doesn't undo it.
        assert!(store.apply_timer("them", "them", 0, 1, 200).unwrap().is_none());
        assert_eq!(store.conversation_timer("them").unwrap().seconds, week);

        let (version, notice) = store.set_own_timer("them", 0, 300).unwrap();
        assert_eq!(version, 3);
        assert!(notice.is_some());
        assert_eq!(store.conversation_timer("them").unwrap().seconds, 0);
    }

    #[test]
    fn chats_we_start_get_the_default_timer() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        assert!(store.apply_default_timer("them", 100).unwrap().is_none());

        crate::account::set_default_timer(&store, 60).unwrap();
        // Nobody wrote this.
        let update = GroupUpdate::SafetyNumberChanged {
            member: "them".into(),
        };
        let change = GroupChange {
            actor: None,
            revision: 0,
            updates: vec![update],
        };
        store.insert_group_change("them", "them", 0, 50, 50, &change).unwrap().unwrap();
        assert!(store.apply_default_timer("them", 100).unwrap().unwrap().service);
        let timer = Timer {
            seconds: 60,
            version: Some(2),
        };
        assert_eq!(store.conversation_timer("them").unwrap(), timer);
        // Turned off, it stays off.
        store.set_own_timer("them", 0, 200).unwrap();
        assert!(store.apply_default_timer("them", 300).unwrap().is_none());

        // They started this one.
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        crate::account::set_default_timer(&store, 60).unwrap();
        incoming(&store, 100, 0);
        assert!(store.apply_default_timer("them", 200).unwrap().is_none());
    }

    #[test]
    fn countdown_starts_when_read() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let message = incoming(&store, 100, 60);
        incoming(&store, 200, 0);
        assert_eq!(store.next_expiry().unwrap(), None);

        store.mark_read("them", None).unwrap();
        let expires_at = store.message(message.id).unwrap().unwrap().expires_at.unwrap();
        assert_eq!(store.next_expiry().unwrap(), Some(expires_at));
        assert!(store.expired_messages(expires_at - 1).unwrap().is_empty());
        assert_eq!(store.expired_messages(expires_at).unwrap(), [message.id]);
    }
}
