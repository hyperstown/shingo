//! Call history: every call of a chat, kept in `calls` and shown in the
//! chat as a call message, synced with our other devices through
//! SyncMessage.CallEvent. Mirrors Signal-Desktop's callDisposition.preload.ts
//! and CallDisposition.std.ts.

use base64::Engine as _;
use libsignal_core::{Aci, ServiceId};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::messages::{KIND_CALL, Message, MessageStatus, now_millis};
use crate::proto::{self, sync_message::call_event};
use crate::store::{Result, Store};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallMode {
    Direct,
    Group,
    /// A call link's call.
    Adhoc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallType {
    Audio,
    Video,
    Group,
    Adhoc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStatus {
    Pending,
    Accepted,
    Missed,
    Declined,
    Deleted,
    /// A group call that started without ringing us.
    GenericGroupCall,
    OutgoingRing,
    Ringing,
    /// We joined a group call that didn't ring.
    Joined,
    GenericAdhocCall,
    JoinedAdhoc,
}

/// What happened to a call: here, or on another of our devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallEvent {
    Started,
    Ringing,
    Accepted,
    Declined,
    /// We hung up: an incoming call was declined, an outgoing one missed.
    Hangup,
    /// They hung up: an incoming call was missed, an outgoing one declined.
    RemoteHangup,
    Missed,
    Delete,
    RemoteAccepted,
    RemoteNotAccepted,
    RemoteDelete,
    RemoteObserved,
}

/// What a call message shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallItem {
    pub call_id: i64,
    pub mode: CallMode,
    pub kind: CallType,
    pub direction: Direction,
    pub status: CallStatus,
    /// How long it went on here in milliseconds, if we took part.
    pub duration: Option<u64>,
}

/// A call in the list of all calls, Signal's Calls tab.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CallRecord {
    pub peer_id: String,
    pub timestamp: u64,
    pub call: CallItem,
}

/// A call event to apply. Call ids are the u64's bits.
#[derive(Clone, Debug)]
pub struct CallEventDetails {
    pub call_id: i64,
    /// The chat: a 1:1 conversation id, a group's, or a call link's room id.
    pub peer_id: String,
    pub ringer: Option<String>,
    pub mode: CallMode,
    pub kind: CallType,
    pub direction: Direction,
    pub timestamp: u64,
    pub event: CallEvent,
    pub duration: Option<u64>,
}

/// How applying an event changed the history.
#[derive(Debug, Default)]
pub struct CallUpdate {
    pub added: Option<Message>,
    pub updated: Option<Message>,
    pub removed: Option<i64>,
    /// What to tell our other devices, when the status changed into one
    /// they learn about.
    pub sync: Option<proto::sync_message::CallEvent>,
}

/// Mirrors `transitionDirectCallStatus`; None for events direct calls
/// don't get.
fn transition_direct(
    status: Option<CallStatus>,
    event: CallEvent,
    direction: Direction,
) -> Option<CallStatus> {
    use CallEvent as E;
    use CallStatus as S;
    Some(match event {
        E::Delete | E::RemoteDelete => S::Deleted,
        _ if status == Some(S::Deleted) => S::Deleted,
        E::Accepted | E::RemoteAccepted => S::Accepted,
        _ if status == Some(S::Accepted) => S::Accepted,
        E::RemoteNotAccepted if status == Some(S::Declined) => S::Declined,
        E::RemoteNotAccepted | E::Missed => S::Missed,
        E::RemoteObserved => return None,
        E::Declined => S::Declined,
        E::Hangup if direction == Direction::Incoming => S::Declined,
        E::Hangup => S::Missed,
        E::RemoteHangup if direction == Direction::Incoming => S::Missed,
        E::RemoteHangup => S::Declined,
        E::Started | E::Ringing => S::Pending,
    })
}

/// Mirrors `transitionGroupCallStatus`.
fn transition_group(
    status: Option<CallStatus>,
    event: CallEvent,
    direction: Direction,
) -> Option<CallStatus> {
    use CallEvent as E;
    use CallStatus as S;
    Some(match event {
        E::Delete | E::RemoteDelete => S::Deleted,
        _ if status == Some(S::Deleted) => S::Deleted,
        _ if status == Some(S::Accepted) => S::Accepted,
        E::RemoteNotAccepted | E::RemoteObserved => return None,
        // Seeing a call again doesn't undo joining or declining it.
        E::Started if status.is_some() => status?,
        E::Accepted | E::RemoteAccepted => match status {
            None | Some(S::GenericGroupCall) => S::Joined,
            Some(S::Ringing | S::Missed | S::Declined) => S::Accepted,
            Some(status) => status,
        },
        E::Started => S::GenericGroupCall,
        E::Ringing => S::Ringing,
        E::Missed => S::Missed,
        E::Declined => S::Declined,
        E::Hangup if direction == Direction::Incoming => S::Declined,
        E::Hangup => S::Missed,
        E::RemoteHangup if direction == Direction::Incoming => S::Missed,
        E::RemoteHangup => S::Declined,
    })
}

/// Mirrors `transitionAdhocCallStatus`.
fn transition_adhoc(status: Option<CallStatus>, event: CallEvent) -> CallStatus {
    use CallEvent as E;
    use CallStatus as S;
    match event {
        E::Delete | E::RemoteDelete => S::Deleted,
        _ if status == Some(S::Deleted) => S::Deleted,
        E::Accepted | E::RemoteAccepted => S::JoinedAdhoc,
        _ if status == Some(S::JoinedAdhoc) => S::JoinedAdhoc,
        E::RemoteObserved | E::Started => S::GenericAdhocCall,
        _ => S::Pending,
    }
}

/// Mirrors `transitionTimestamp`: devices asleep can be behind, so the
/// newest time wins, except where a call's state is settled.
fn transition_timestamp(previous: Option<(CallStatus, u64)>, event: &CallEventDetails) -> u64 {
    use CallStatus as S;
    let Some((status, timestamp)) = previous else {
        return event.timestamp;
    };
    let latest = event.timestamp.max(timestamp);
    match status {
        S::Deleted => timestamp,
        S::Accepted | S::Joined | S::JoinedAdhoc => {
            if event.event == CallEvent::RemoteAccepted {
                latest
            } else {
                timestamp
            }
        }
        S::GenericAdhocCall => {
            if event.event == CallEvent::RemoteObserved {
                latest
            } else {
                timestamp
            }
        }
        S::Declined => {
            if event.event == CallEvent::RemoteNotAccepted {
                latest
            } else {
                timestamp
            }
        }
        _ => latest,
    }
}

/// What our other devices are told for a status, as `statusToProto`.
fn sync_event(status: CallStatus) -> Option<call_event::Event> {
    match status {
        CallStatus::Accepted | CallStatus::JoinedAdhoc => Some(call_event::Event::Accepted),
        CallStatus::Declined => Some(call_event::Event::NotAccepted),
        CallStatus::Deleted => Some(call_event::Event::Delete),
        CallStatus::GenericAdhocCall => Some(call_event::Event::Observed),
        _ => None,
    }
}

/// Whether a call shows in its chat: incoming 1:1 calls once they're
/// decided, like Telegram's call messages, group calls from the start.
/// Call links have no chat; their calls show in the list of calls only.
fn shows_message(mode: CallMode, direction: Direction, status: CallStatus) -> bool {
    match mode {
        CallMode::Direct => {
            !matches!(status, CallStatus::Deleted | CallStatus::Ringing)
                && !(direction == Direction::Incoming && status == CallStatus::Pending)
        }
        CallMode::Group => status != CallStatus::Deleted,
        CallMode::Adhoc => false,
    }
}

/// The call's line in its chat, the chat list and notifications, in
/// Telegram's words like the call message shows it.
pub fn call_text(item: &CallItem) -> String {
    use CallStatus as S;
    let video = if item.kind == CallType::Video { "video " } else { "" };
    match (item.mode, item.direction, item.status) {
        (CallMode::Group, _, S::Missed) => "Missed group call".to_owned(),
        (CallMode::Group, _, S::Declined) => "Declined group call".to_owned(),
        (CallMode::Group | CallMode::Adhoc, _, _) => "Group call".to_owned(),
        (_, Direction::Incoming, S::Missed) => format!("Missed {video}call"),
        (_, _, S::Declined) => format!("Declined {video}call"),
        (_, Direction::Outgoing, S::Missed) => format!("Canceled {video}call"),
        (_, Direction::Incoming, _) => format!("Incoming {video}call"),
        (_, Direction::Outgoing, _) => format!("Outgoing {video}call"),
    }
}

fn column<T: Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn from_column<T: serde::de::DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).ok()
}

struct Stored {
    status: CallStatus,
    timestamp: u64,
    mode: CallMode,
    kind: CallType,
    direction: Direction,
    duration: Option<u64>,
    message_id: Option<i64>,
}

impl Store {
    fn stored_call(&self, call_id: i64, peer_id: &str) -> Result<Option<Stored>> {
        let row = self
            .connection()
            .query_row(
                "SELECT status, timestamp, mode, kind, direction, duration, message_id
                 FROM calls WHERE call_id = ?1 AND peer_id = ?2",
                params![call_id, peer_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)? as u64,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(
            |(status, timestamp, mode, kind, direction, duration, message_id)| {
                Some(Stored {
                    status: from_column(&status)?,
                    timestamp,
                    mode: from_column(&mode)?,
                    kind: from_column(&kind)?,
                    direction: from_column(&direction)?,
                    duration: duration.map(|duration| duration as u64),
                    message_id,
                })
            },
        ))
    }

    /// Records what happened to a call and updates its message; mirrors
    /// `updateLocalCallHistory`. Events that don't fit the call are left
    /// out.
    pub fn apply_call_event(&self, event: &CallEventDetails) -> Result<CallUpdate> {
        let previous = self.stored_call(event.call_id, &event.peer_id)?;
        if let Some(previous) = &previous
            && (previous.mode != event.mode
                || previous.kind != event.kind
                || previous.direction != event.direction)
        {
            log::warn!("call event doesn't match its call");
            return Ok(CallUpdate::default());
        }
        let previous_status = previous.as_ref().map(|previous| previous.status);
        let status = match event.mode {
            CallMode::Direct => transition_direct(previous_status, event.event, event.direction),
            CallMode::Group => transition_group(previous_status, event.event, event.direction),
            CallMode::Adhoc => Some(transition_adhoc(previous_status, event.event)),
        };
        let Some(status) = status else {
            log::warn!("dropping a {:?} event of a {:?} call", event.event, event.mode);
            return Ok(CallUpdate::default());
        };
        let timestamp = transition_timestamp(
            previous.as_ref().map(|previous| (previous.status, previous.timestamp)),
            event,
        );
        let duration = event
            .duration
            .or(previous.as_ref().and_then(|previous| previous.duration));
        let item = CallItem {
            call_id: event.call_id,
            mode: event.mode,
            kind: event.kind,
            direction: event.direction,
            status,
            duration,
        };

        let mut update = CallUpdate::default();
        let mut message_id = previous.as_ref().and_then(|previous| previous.message_id);
        if !shows_message(event.mode, event.direction, status) {
            if let Some(id) = message_id.take() {
                self.connection()
                    .execute("DELETE FROM messages WHERE id = ?1", [id])?;
                update.removed = Some(id);
            }
        } else if let Some(id) = message_id {
            self.update_call_message(id, &item)?;
            update.updated = self.message(id)?;
        } else {
            message_id = self.insert_call_message(event, &item, timestamp, None)?;
            update.added = message_id.map(|id| self.message(id)).transpose()?.flatten();
        }
        self.connection().execute(
            "INSERT INTO calls
                (call_id, peer_id, mode, kind, direction, status, timestamp,
                 ringer, duration, message_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (call_id, peer_id) DO UPDATE SET
                status = excluded.status,
                timestamp = excluded.timestamp,
                ringer = COALESCE(excluded.ringer, ringer),
                duration = excluded.duration,
                message_id = excluded.message_id",
            params![
                event.call_id,
                event.peer_id,
                column(event.mode),
                column(event.kind),
                column(event.direction),
                column(status),
                timestamp as i64,
                event.ringer,
                duration.map(|duration| duration as i64),
                message_id,
            ],
        )?;
        let synced_before = previous_status.and_then(sync_event);
        if let Some(sync) = sync_event(status)
            && synced_before != Some(sync)
        {
            update.sync = sync_proto(event, timestamp, sync);
        }
        Ok(update)
    }

    /// Stores a call as the phone had it in the message history it
    /// sent; mirrors Signal-Desktop's backup import of `individualCall`.
    /// Returns whether it was new.
    pub fn import_call(
        &self,
        call: &CallEventDetails,
        status: CallStatus,
        read: bool,
    ) -> Result<bool> {
        if self.stored_call(call.call_id, &call.peer_id)?.is_some() {
            return Ok(false);
        }
        let item = CallItem {
            call_id: call.call_id,
            mode: call.mode,
            kind: call.kind,
            direction: call.direction,
            status,
            duration: None,
        };
        let message_id = if shows_message(call.mode, call.direction, status) {
            self.insert_call_message(call, &item, call.timestamp, Some(read))?
        } else {
            None
        };
        self.connection().execute(
            "INSERT OR IGNORE INTO calls
                (call_id, peer_id, mode, kind, direction, status, timestamp, ringer, message_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                call.call_id,
                call.peer_id,
                column(call.mode),
                column(call.kind),
                column(call.direction),
                column(status),
                call.timestamp as i64,
                call.ringer,
                message_id,
            ],
        )?;
        Ok(true)
    }

    fn insert_call_message(
        &self,
        event: &CallEventDetails,
        item: &CallItem,
        timestamp: u64,
        read: Option<bool>,
    ) -> Result<Option<i64>> {
        let local_aci = self.local_aci();
        let outgoing = event.direction == Direction::Outgoing;
        let author = if outgoing {
            local_aci
        } else {
            event.ringer.clone().unwrap_or_else(|| event.peer_id.clone())
        };
        // Like a message they sent: a missed call counts as unread.
        let read = read.unwrap_or(
            !(event.direction == Direction::Incoming && item.status == CallStatus::Missed),
        );
        let connection = self.connection();
        let inserted = connection.execute(
            "INSERT OR IGNORE INTO messages
                (conversation_id, author, author_device, sent_at, received_at,
                 outgoing, body, status, read, kind, data)
             VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                event.peer_id,
                author,
                timestamp as i64,
                now_millis() as i64,
                outgoing,
                call_text(item),
                MessageStatus::Read.column(),
                read,
                KIND_CALL,
                serde_json::to_string(item)?,
            ],
        )?;
        if inserted == 0 {
            return Ok(None);
        }
        let id = connection.last_insert_rowid();
        connection.execute(
            "UPDATE conversations SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
            params![event.peer_id, timestamp as i64],
        )?;
        Ok(Some(id))
    }

    fn update_call_message(&self, id: i64, item: &CallItem) -> Result<()> {
        let missed = item.direction == Direction::Incoming && item.status == CallStatus::Missed;
        self.connection().execute(
            "UPDATE messages SET body = ?2, data = ?3, read = CASE WHEN ?4 THEN read ELSE 1 END
             WHERE id = ?1",
            params![id, call_text(item), serde_json::to_string(item)?, missed],
        )?;
        Ok(())
    }

    /// The call a call message shows, to delete it from the history.
    pub fn call_for_message(&self, message_id: i64) -> Result<Option<CallEventDetails>> {
        let row = self
            .connection()
            .query_row(
                "SELECT call_id, peer_id, mode, kind, direction, ringer FROM calls
                 WHERE message_id = ?1",
                [message_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(call_id, peer_id, mode, kind, direction, ringer)| {
            Some(CallEventDetails {
                call_id,
                peer_id,
                ringer,
                mode: from_column(&mode)?,
                kind: from_column(&kind)?,
                direction: from_column(&direction)?,
                timestamp: now_millis(),
                event: CallEvent::Delete,
                duration: None,
            })
        }))
    }

    /// The newest calls of every chat that shows them, newest first.
    pub fn recent_calls(&self, limit: u32) -> Result<Vec<CallRecord>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT peer_id, timestamp, call_id, mode, kind, direction, status, duration
             FROM calls
             WHERE message_id IS NOT NULL
                OR (mode = ?2 AND status IN (?3, ?4))
             ORDER BY timestamp DESC LIMIT ?1",
        )?;
        // Like Signal's Calls tab, call link calls we saw or took part in.
        let rows = statement.query_map(params![
            limit,
            column(CallMode::Adhoc),
            column(CallStatus::GenericAdhocCall),
            column(CallStatus::JoinedAdhoc),
        ], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<i64>>(7)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (peer_id, timestamp, call_id, mode, kind, direction, status, duration) = row?;
            let (Some(mode), Some(kind), Some(direction), Some(status)) = (
                from_column(&mode),
                from_column(&kind),
                from_column(&direction),
                from_column(&status),
            ) else {
                continue;
            };
            result.push(CallRecord {
                peer_id,
                timestamp,
                call: CallItem {
                    call_id,
                    mode,
                    kind,
                    direction,
                    status,
                    duration: duration.map(|duration| duration as u64),
                },
            });
        }
        Ok(result)
    }

    /// Our other device cleared its call history up to `before`, in one
    /// chat or everywhere: the messages go too. Returns the removed
    /// messages with their chats.
    pub fn clear_call_history(
        &self,
        before: u64,
        peer_id: Option<&str>,
    ) -> Result<Vec<(String, i64)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT peer_id, message_id FROM calls
             WHERE timestamp <= ?1 AND (?2 IS NULL OR peer_id = ?2)
                AND message_id IS NOT NULL",
        )?;
        let removed = statement
            .query_map(params![before as i64, peer_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (_, id) in &removed {
            connection.execute("DELETE FROM messages WHERE id = ?1", [id])?;
        }
        connection.execute(
            "UPDATE calls SET status = ?3, message_id = NULL
             WHERE timestamp <= ?1 AND (?2 IS NULL OR peer_id = ?2)",
            params![before as i64, peer_id, column(CallStatus::Deleted)],
        )?;
        Ok(removed)
    }

    /// Missed calls seen on another device: their messages are read.
    /// Returns the chats that changed.
    pub fn mark_calls_read(&self, before: u64, peer_id: Option<&str>) -> Result<Vec<String>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT DISTINCT m.conversation_id FROM messages m
             JOIN calls c ON c.message_id = m.id
             WHERE m.read = 0 AND c.timestamp <= ?1 AND (?2 IS NULL OR c.peer_id = ?2)",
        )?;
        let changed = statement
            .query_map(params![before as i64, peer_id], |row| row.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        connection.execute(
            "UPDATE messages SET read = 1 WHERE id IN (
                SELECT message_id FROM calls
                WHERE timestamp <= ?1 AND (?2 IS NULL OR peer_id = ?2))",
            params![before as i64, peer_id],
        )?;
        Ok(changed)
    }
}

/// The chat in a sync message's terms: a 1:1 chat's ACI, a group's id or a
/// call link's room id. Mirrors `getBytesForPeerId`.
fn peer_bytes(mode: CallMode, peer_id: &str) -> Option<Vec<u8>> {
    match mode {
        CallMode::Direct => Some(
            Aci::parse_from_service_id_string(peer_id)?
                .service_id_binary()
                .to_vec(),
        ),
        CallMode::Group => base64::engine::general_purpose::STANDARD
            .decode(peer_id.strip_prefix("group:")?)
            .ok(),
        CallMode::Adhoc => hex::decode(peer_id).ok(),
    }
}

fn sync_proto(
    event: &CallEventDetails,
    timestamp: u64,
    sync: call_event::Event,
) -> Option<proto::sync_message::CallEvent> {
    let kind = match event.kind {
        CallType::Audio => call_event::Type::AudioCall,
        CallType::Video => call_event::Type::VideoCall,
        CallType::Group => call_event::Type::GroupCall,
        CallType::Adhoc => call_event::Type::AdHocCall,
    };
    let direction = match event.direction {
        Direction::Incoming => call_event::Direction::Incoming,
        Direction::Outgoing => call_event::Direction::Outgoing,
    };
    Some(proto::sync_message::CallEvent {
        conversation_id: Some(peer_bytes(event.mode, &event.peer_id)?),
        call_id: Some(event.call_id as u64),
        timestamp: Some(timestamp),
        r#type: Some(kind.into()),
        direction: Some(direction.into()),
        event: Some(sync.into()),
    })
}

/// A CallEvent from another of our devices, mirroring
/// `getCallEventForProto`.
pub fn from_sync(event: &proto::sync_message::CallEvent) -> Option<CallEventDetails> {
    let bytes = event.conversation_id.as_deref()?;
    let (mode, kind, peer_id) = match event.r#type() {
        call_event::Type::AudioCall | call_event::Type::VideoCall => {
            let aci = Aci::parse_from_service_id_binary(bytes)?;
            let kind = if event.r#type() == call_event::Type::VideoCall {
                CallType::Video
            } else {
                CallType::Audio
            };
            (CallMode::Direct, kind, ServiceId::from(aci).service_id_string())
        }
        call_event::Type::GroupCall => (
            CallMode::Group,
            CallType::Group,
            crate::groups::conversation_id_of(bytes),
        ),
        call_event::Type::AdHocCall => (CallMode::Adhoc, CallType::Adhoc, hex::encode(bytes)),
        call_event::Type::UnknownType => return None,
    };
    let direction = match event.direction() {
        call_event::Direction::Incoming => Direction::Incoming,
        call_event::Direction::Outgoing => Direction::Outgoing,
        call_event::Direction::UnknownDirection => return None,
    };
    let event_kind = match event.event() {
        call_event::Event::Accepted => CallEvent::RemoteAccepted,
        call_event::Event::NotAccepted => CallEvent::RemoteNotAccepted,
        call_event::Event::Delete => CallEvent::RemoteDelete,
        call_event::Event::Observed => CallEvent::RemoteObserved,
        call_event::Event::UnknownEvent => return None,
    };
    Some(CallEventDetails {
        call_id: event.call_id? as i64,
        ringer: (mode == CallMode::Direct && direction == Direction::Incoming)
            .then(|| peer_id.clone()),
        peer_id,
        mode,
        kind,
        direction,
        timestamp: event.timestamp(),
        event: event_kind,
        duration: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(event: CallEvent, direction: Direction) -> CallEventDetails {
        CallEventDetails {
            call_id: -7,
            peer_id: "00000000-0000-4000-8000-0000000000a1".to_owned(),
            ringer: None,
            mode: CallMode::Direct,
            kind: CallType::Video,
            direction,
            timestamp: 1_000,
            event,
            duration: None,
        }
    }

    #[test]
    fn direct_calls_transition_like_signal() {
        use CallEvent as E;
        use CallStatus as S;
        use Direction::{Incoming, Outgoing};
        assert_eq!(transition_direct(None, E::Ringing, Incoming), Some(S::Pending));
        assert_eq!(transition_direct(Some(S::Pending), E::Hangup, Incoming), Some(S::Declined));
        assert_eq!(transition_direct(Some(S::Pending), E::Hangup, Outgoing), Some(S::Missed));
        assert_eq!(transition_direct(Some(S::Pending), E::RemoteHangup, Incoming), Some(S::Missed));
        assert_eq!(transition_direct(Some(S::Pending), E::RemoteHangup, Outgoing), Some(S::Declined));
        // Answered calls stay answered, however they end.
        assert_eq!(transition_direct(Some(S::Accepted), E::Hangup, Incoming), Some(S::Accepted));
        assert_eq!(transition_direct(Some(S::Declined), E::RemoteNotAccepted, Incoming), Some(S::Declined));
        assert_eq!(transition_direct(Some(S::Missed), E::RemoteAccepted, Incoming), Some(S::Accepted));
        assert_eq!(transition_direct(Some(S::Deleted), E::Accepted, Incoming), Some(S::Deleted));
        assert_eq!(transition_direct(None, E::RemoteObserved, Incoming), None);
    }

    #[test]
    fn group_calls_transition_like_signal() {
        use CallEvent as E;
        use CallStatus as S;
        use Direction::Incoming;
        assert_eq!(transition_group(None, E::Started, Incoming), Some(S::GenericGroupCall));
        assert_eq!(transition_group(Some(S::GenericGroupCall), E::Accepted, Incoming), Some(S::Joined));
        assert_eq!(transition_group(Some(S::Ringing), E::Accepted, Incoming), Some(S::Accepted));
        assert_eq!(transition_group(Some(S::Ringing), E::Hangup, Incoming), Some(S::Declined));
        assert_eq!(transition_group(None, E::RemoteNotAccepted, Incoming), None);
        // Peeking at a call again doesn't undo having joined it.
        assert_eq!(transition_group(Some(S::Joined), E::Started, Incoming), Some(S::Joined));
    }

    #[test]
    fn calls_show_once_decided_and_sync() {
        let store = Store::open_in_memory().unwrap();
        let mut ringing = event(CallEvent::Ringing, Direction::Incoming);
        ringing.ringer = Some(ringing.peer_id.clone());
        store
            .ensure_conversation(&ringing.peer_id, crate::messages::ConversationKind::Direct)
            .unwrap();
        // Ringing here shows nothing yet.
        let update = store.apply_call_event(&ringing).unwrap();
        assert!(update.added.is_none() && update.sync.is_none());

        let missed = CallEventDetails {
            event: CallEvent::RemoteHangup,
            timestamp: 2_000,
            ..ringing.clone()
        };
        let update = store.apply_call_event(&missed).unwrap();
        let message = update.added.expect("a missed call message");
        assert_eq!(message.body, "Missed video call");
        assert!(!message.outgoing);
        assert_eq!(message.call.as_ref().unwrap().status, CallStatus::Missed);
        // Missed calls aren't synced; the phone has its own.
        assert!(update.sync.is_none());
        let conversation = store.conversation(&ringing.peer_id).unwrap().unwrap();
        assert_eq!(conversation.unread, 1);

        // Answered on the phone after all.
        let accepted = CallEventDetails {
            event: CallEvent::RemoteAccepted,
            ..ringing.clone()
        };
        let update = store.apply_call_event(&accepted).unwrap();
        let message = update.updated.expect("the message changes");
        assert_eq!(message.body, "Incoming video call");
        let sync = update.sync.expect("accepting syncs");
        assert_eq!(sync.event(), call_event::Event::Accepted);
        assert_eq!(sync.call_id, Some(-7i64 as u64));
        let back = from_sync(&sync).unwrap();
        assert_eq!(back.peer_id, ringing.peer_id);
        assert_eq!(back.kind, CallType::Video);
        let conversation = store.conversation(&ringing.peer_id).unwrap().unwrap();
        assert_eq!(conversation.unread, 0);

        let delete = store.call_for_message(message.id).unwrap().unwrap();
        assert_eq!(delete.event, CallEvent::Delete);
        assert_eq!(delete.peer_id, ringing.peer_id);

        let recent = store.recent_calls(10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].peer_id, ringing.peer_id);
        assert_eq!(recent[0].call.status, CallStatus::Accepted);

        let removed = store.clear_call_history(5_000, None).unwrap();
        assert_eq!(removed, [(ringing.peer_id.clone(), message.id)]);
        assert!(store.message(message.id).unwrap().is_none());
        assert!(store.recent_calls(10).unwrap().is_empty());
    }

    #[test]
    fn call_link_calls_are_listed_without_a_chat() {
        let store = Store::open_in_memory().unwrap();
        let joined = CallEventDetails {
            peer_id: "ab12".into(),
            ringer: None,
            mode: CallMode::Adhoc,
            kind: CallType::Adhoc,
            ..event(CallEvent::Accepted, Direction::Outgoing)
        };
        let update = store.apply_call_event(&joined).unwrap();
        assert!(update.added.is_none());
        assert_eq!(
            update.sync.unwrap().event(),
            call_event::Event::Accepted
        );
        let recent = store.recent_calls(10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].call.status, CallStatus::JoinedAdhoc);
        store.clear_call_history(i64::MAX as u64, None).unwrap();
        assert!(store.recent_calls(10).unwrap().is_empty());
    }

    #[test]
    fn outgoing_calls_show_right_away() {
        let store = Store::open_in_memory().unwrap();
        let started = event(CallEvent::Started, Direction::Outgoing);
        store
            .ensure_conversation(&started.peer_id, crate::messages::ConversationKind::Direct)
            .unwrap();
        let message = store.apply_call_event(&started).unwrap().added.unwrap();
        assert_eq!(message.body, "Outgoing video call");
        assert!(message.outgoing);
        let ended = CallEventDetails {
            event: CallEvent::Accepted,
            duration: Some(65_000),
            ..started
        };
        let message = store.apply_call_event(&ended).unwrap().updated.unwrap();
        assert_eq!(message.call.unwrap().duration, Some(65_000));
    }
}
