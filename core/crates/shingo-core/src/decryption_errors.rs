//! Messages that don't decrypt, like Signal-Desktop's
//! `ts/util/handleRetry.preload.ts`, `ts/jobs/helpers/sendResendRequest.preload.ts`
//! and `ts/services/retryPlaceholders.std.ts`. Their sender is asked to
//! send them again. One that could be sent again and doesn't come within an
//! hour gets a notice in its chat, one we can't tell gets it at once, and
//! one that only mattered then, like typing, gets none. Others ask us the
//! same way (`Receiver::handle_retry_request`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_core::ServiceId;
use libsignal_protocol::{ContentHint, PlaintextContent};
use rand::Rng as _;
use rusqlite::{OptionalExtension as _, params};

use crate::connection::ConnectionState;
use crate::groups::{GroupChange, GroupUpdate};
use crate::messages::{Message, keep_place};
use crate::outbox::next_try;
use crate::outgoing::SendError;
use crate::store::{self, Store};
use crate::{Event, Shared, now_millis};

const SECOND: u64 = 1000;
const HOUR: u64 = 60 * 60 * SECOND;
const DAY: u64 = 24 * HOUR;
/// How often one message is asked for, or sent again when others ask,
/// Signal-Desktop's `RETRY_LIMIT`.
pub(crate) const RETRY_LIMIT: u32 = 5;
/// How long a message asked for may take, Signal-Desktop's
/// `retryReceiptLifespan`.
const PATIENCE: u64 = HOUR;
/// How long asking is tried, as long as Signal-Desktop's jobs are.
const MAX_AGE: u64 = DAY;
/// Looked through again after this long at the latest.
const IDLE: u64 = HOUR;
/// When we last started a session anew with someone's device, at most
/// once an hour, Signal-Desktop's `sessionResets`.
const SESSION_RESETS_ITEM: &str = "session_resets";

/// A message that didn't decrypt.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecryptionError {
    pub sender: String,
    pub device: u32,
    pub sent_at: u64,
    /// The group it was for, or the chat with its sender.
    pub conversation_id: String,
    /// What it was, as far as its sender said.
    pub hint: ContentHint,
    /// The `PlaintextContent` that asks for it.
    pub request: Vec<u8>,
    /// When it came.
    pub since: u64,
    /// How often asking failed.
    pub attempts: u32,
}

impl Store {
    /// Remembers to ask for a message in a moment, as it may still decrypt
    /// when something that was on its way too has come.
    pub(crate) fn add_decryption_error(&self, error: &DecryptionError) -> store::Result<()> {
        let ask_at = error.since + SECOND + rand::rng().random_range(0..=5) * SECOND;
        let connection = self.connection();
        let place = keep_place(&connection)?;
        connection.execute(
            "INSERT INTO decryption_errors
                (sender, device, sent_at, conversation_id, hint, request, since, ask_at, place)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?10)
             ON CONFLICT (sender, device, sent_at) DO UPDATE SET
                conversation_id = excluded.conversation_id, hint = excluded.hint,
                request = excluded.request, since = excluded.since, attempts = 0,
                ask_at = excluded.ask_at, missing_at = NULL
             WHERE ask_at IS NULL AND asked < ?9",
            params![
                error.sender,
                error.device,
                error.sent_at as i64,
                error.conversation_id,
                error.hint.to_u32(),
                error.request,
                error.since as i64,
                ask_at as i64,
                RETRY_LIMIT,
                place,
            ],
        )?;
        Ok(())
    }

    /// A message decrypted: it isn't missing, if it was. Returns the place
    /// it had among the others then.
    pub(crate) fn forget_decryption_error(
        &self,
        sender: &str,
        device: u32,
        sent_at: u64,
    ) -> store::Result<Option<i64>> {
        let place: Option<i64> = self
            .connection()
            .prepare_cached(
                "DELETE FROM decryption_errors
                 WHERE sender = ?1 AND device = ?2 AND sent_at = ?3 RETURNING place",
            )?
            .query_row(params![sender, device, sent_at as i64], |row| row.get(0))
            .optional()?;
        Ok(place.filter(|place| *place > 0))
    }

    /// The ones to ask for now, or those asked for that should have come by
    /// now.
    fn decryption_errors(&self, due: Due, now: u64) -> store::Result<Vec<DecryptionError>> {
        let connection = self.connection();
        let column = due.column();
        let mut statement = connection.prepare(&format!(
            "SELECT sender, device, sent_at, conversation_id, hint, request, since, attempts
             FROM decryption_errors WHERE {column} <= ?1 ORDER BY since, sent_at"
        ))?;
        let rows = statement.query_map([now as i64], |row| {
            Ok(DecryptionError {
                sender: row.get(0)?,
                device: row.get(1)?,
                sent_at: row.get::<_, i64>(2)? as u64,
                conversation_id: row.get(3)?,
                hint: ContentHint::from(row.get::<_, u32>(4)?),
                request: row.get(5)?,
                since: row.get::<_, i64>(6)? as u64,
                attempts: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Asking failed: it's tried again at some time.
    fn ask_again_at(&self, error: &DecryptionError, at: u64) -> store::Result<()> {
        self.connection().execute(
            "UPDATE decryption_errors SET attempts = attempts + 1, ask_at = ?4
             WHERE sender = ?1 AND device = ?2 AND sent_at = ?3",
            params![error.sender, error.device, error.sent_at as i64, at as i64],
        )?;
        Ok(())
    }

    /// It was asked for, and is missing at some time if it hasn't come. It
    /// stays a while, so it isn't asked for without end.
    fn finish_asking(&self, error: &DecryptionError, missing_at: Option<u64>) -> store::Result<()> {
        self.connection().execute(
            "UPDATE decryption_errors SET asked = asked + 1, ask_at = NULL, missing_at = ?4
             WHERE sender = ?1 AND device = ?2 AND sent_at = ?3",
            params![
                error.sender,
                error.device,
                error.sent_at as i64,
                missing_at.map(|at| at as i64)
            ],
        )?;
        Ok(())
    }

    fn stop_waiting(&self, error: &DecryptionError) -> store::Result<()> {
        self.connection().execute(
            "UPDATE decryption_errors SET missing_at = NULL
             WHERE sender = ?1 AND device = ?2 AND sent_at = ?3",
            params![error.sender, error.device, error.sent_at as i64],
        )?;
        Ok(())
    }

    fn prune_decryption_errors(&self, before: u64) -> store::Result<()> {
        self.connection().execute(
            "DELETE FROM decryption_errors
             WHERE ask_at IS NULL AND missing_at IS NULL AND since < ?1",
            [before as i64],
        )?;
        Ok(())
    }

    /// When one is due next.
    fn next_decryption_error(&self) -> store::Result<Option<u64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT MIN(at) FROM (
                    SELECT MIN(ask_at) AS at FROM decryption_errors
                    UNION ALL SELECT MIN(missing_at) FROM decryption_errors)",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .map(|at| at as u64))
    }

    /// Tells about trouble with someone's messages in a chat, unread like a
    /// message, as Signal-Desktop's `addDeliveryIssue` and
    /// `addChatSessionRefreshed`. Nothing in a chat that was never used.
    fn insert_trouble(
        &self,
        conversation_id: &str,
        member: &str,
        update: &GroupUpdate,
    ) -> store::Result<Option<Message>> {
        let used = self
            .conversation(conversation_id)?
            .is_some_and(|conversation| conversation.last_activity > 0);
        if !used {
            return Ok(None);
        }
        let change = GroupChange {
            actor: None,
            revision: 0,
            updates: vec![update.clone()],
        };
        let now = now_millis();
        // Messages are unique by author and time.
        for at in now..now + SECOND {
            if let Some(notice) =
                self.insert_group_change(conversation_id, member, 0, at, at, &change)?
            {
                self.connection()
                    .execute("UPDATE messages SET read = 0 WHERE id = ?1", [notice.id])?;
                return Ok(Some(Message {
                    unread: true,
                    ..notice
                }));
            }
        }
        Ok(None)
    }

    /// Whether to start a session with someone's device anew: not when we
    /// just did.
    fn take_session_reset(&self, sender: &str, device: u32, now: u64) -> store::Result<bool> {
        let mut resets: HashMap<String, u64> = self.item(SESSION_RESETS_ITEM)?.unwrap_or_default();
        resets.retain(|_, at| now.saturating_sub(*at) < HOUR);
        let new = resets.insert(format!("{sender}.{device}"), now).is_none();
        if new {
            self.put_item(SESSION_RESETS_ITEM, &resets)?;
        }
        Ok(new)
    }
}

#[derive(Clone, Copy)]
enum Due {
    Ask,
    Missing,
}

impl Due {
    fn column(self) -> &'static str {
        match self {
            Self::Ask => "ask_at",
            Self::Missing => "missing_at",
        }
    }
}

impl Shared {
    /// Asks for what didn't decrypt, and tells what's still missing. Only
    /// once we have all the server had for us, like Signal-Desktop's
    /// `onDecryptionErrorQueue`: it may be in there.
    pub(crate) async fn run_decryption_errors(self: Arc<Self>) {
        loop {
            let mut wait = IDLE;
            if *self.connection_state.lock().expect("not poisoned") == ConnectionState::Online {
                if let Err(error) = self.handle_decryption_errors().await {
                    log::error!("database error: {error}");
                } else {
                    wait = self
                        .store
                        .next_decryption_error()
                        .inspect_err(|error| log::error!("database error: {error}"))
                        .unwrap_or_default()
                        .map_or(IDLE, |at| at.saturating_sub(now_millis()).clamp(1, IDLE));
                }
            }
            tokio::select! {
                () = self.wanted.decryption_errors.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(wait)) => {}
            }
        }
    }

    async fn handle_decryption_errors(&self) -> store::Result<()> {
        for error in self.store.decryption_errors(Due::Missing, now_millis())? {
            log::warn!("a message we asked for again didn't come");
            self.store.stop_waiting(&error)?;
            self.tell_missing(&error)?;
        }
        let Some(chat) = self.chat.read().await.clone() else {
            return Ok(());
        };
        for error in self.store.decryption_errors(Due::Ask, now_millis())? {
            let result = self.ask_for(&chat, &error).await;
            let now = now_millis();
            match result {
                Ok(()) => {
                    log::info!("asked for a message that didn't decrypt again");
                    match error.hint {
                        ContentHint::Resendable => {
                            self.store.finish_asking(&error, Some(error.since + PATIENCE))?;
                        }
                        ContentHint::Implicit => self.store.finish_asking(&error, None)?,
                        _ => {
                            self.store.finish_asking(&error, None)?;
                            self.tell_missing(&error)?;
                        }
                    }
                }
                // Signal-Desktop leaves these be.
                Err(SendError::Untrusted | SendError::Unregistered) => {
                    self.store.finish_asking(&error, None)?;
                }
                Err(reason) if reason.may_pass() && now.saturating_sub(error.since) < MAX_AGE => {
                    log::warn!("failed to ask for a message again: {reason}");
                    let at = now + next_try(error.attempts + 1, &reason);
                    self.store.ask_again_at(&error, at)?;
                }
                Err(reason) => {
                    log::warn!("can't ask for a message again: {reason}");
                    self.store.finish_asking(&error, None)?;
                    self.reset_session(&error).await?;
                }
            }
        }
        self.store
            .prune_decryption_errors(now_millis().saturating_sub(MAX_AGE))
    }

    async fn ask_for(
        &self,
        chat: &AuthenticatedChatConnection,
        error: &DecryptionError,
    ) -> Result<(), SendError> {
        let outgoing = self
            .outgoing
            .lock()
            .expect("not poisoned")
            .clone()
            .ok_or(SendError::Offline)?;
        let to = ServiceId::parse_from_service_id_string(&error.sender)
            .ok_or(SendError::BadRecipient)?;
        let request = PlaintextContent::try_from(error.request.as_slice())?;
        let master_key = self
            .store
            .group(&error.conversation_id)?
            .map(|group| group.master_key);
        let _queue = self.send_queue.lock().await;
        outgoing
            .ask_for_resend(chat, to, error.sent_at, request, master_key.as_deref())
            .await
    }

    /// Signal-Desktop's `addDeliveryIssue`.
    fn tell_missing(&self, error: &DecryptionError) -> store::Result<()> {
        let member = error.sender.clone();
        self.tell_trouble(
            &error.conversation_id,
            &error.sender,
            &GroupUpdate::DeliveryIssue { member },
        )
    }

    fn tell_trouble(
        &self,
        conversation_id: &str,
        member: &str,
        update: &GroupUpdate,
    ) -> store::Result<()> {
        if let Some(message) = self.store.insert_trouble(conversation_id, member, update)? {
            self.queue.push(Event::MessageAdded { message });
            self.push_conversation(conversation_id);
        }
        Ok(())
    }

    /// Starts a session with a device anew, as we couldn't even ask it for
    /// a message: Signal-Desktop's `startAutomaticSessionReset`.
    async fn reset_session(&self, error: &DecryptionError) -> store::Result<()> {
        let DecryptionError { sender, device, .. } = error;
        let outgoing = self.outgoing.lock().expect("not poisoned").clone();
        if let Some(outgoing) = outgoing
            && self.store.take_session_reset(sender, *device, now_millis())?
        {
            log::warn!("starting a session with someone's device anew");
            if let Err(error) = outgoing.archive_session(sender, *device).await {
                log::error!("failed to close a session: {error}");
            }
            self.store.queue_null_message(sender, now_millis())?;
            self.wanted.outbox.notify_one();
        }
        self.tell_trouble(sender, sender, &GroupUpdate::SessionRefreshed)
    }
}

#[cfg(test)]
mod tests {
    use libsignal_protocol::{CiphertextMessageType, DecryptionErrorMessage, Timestamp};

    use super::*;
    use crate::fake_server::{Us, a_moment, until};
    use crate::messages::MessageStatus;

    /// Something of theirs didn't decrypt here some time ago.
    fn lost(us: &Us, sender: &str, sent_at: u64, hint: ContentHint, ago: u64) -> DecryptionError {
        let request = DecryptionErrorMessage::for_original(
            &[],
            CiphertextMessageType::SenderKey,
            Timestamp::from_epoch_millis(sent_at),
            1,
        )
        .unwrap();
        let error = DecryptionError {
            sender: sender.to_owned(),
            device: 1,
            sent_at,
            conversation_id: sender.to_owned(),
            hint,
            request: PlaintextContent::from(request).serialized().to_vec(),
            since: now_millis() - ago,
            attempts: 0,
        };
        us.shared.store.add_decryption_error(&error).unwrap();
        us.shared.wanted.decryption_errors.notify_one();
        error
    }

    /// The notices in a chat, and how many are unread.
    fn notices(us: &Us, chat: &str) -> (Vec<String>, u64) {
        let messages = us.shared.store.messages(chat, None, 50).unwrap();
        let notices = messages.into_iter().filter(|message| message.service);
        let conversation = us.shared.store.conversation(chat).unwrap().unwrap();
        (notices.map(|message| message.body).collect(), conversation.unread.into())
    }

    async fn used_chat(us: &Us) -> String {
        let alice = us.meet(1);
        us.shared.store.set_conversation_title(&alice, "Alice").unwrap();
        us.connect().await;
        let id = us.write(&alice, "hi");
        us.settles_as(id, MessageStatus::Sent).await;
        alice
    }

    const LOST: &str = "A message from Alice couldn\u{2019}t be delivered.";

    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_asked_for_once_we_have_everything() {
        let us = Us::new();
        let alice = used_chat(&us).await;
        lost(&us, &alice, 1000, ContentHint::Default, 10 * SECOND);
        lost(&us, &alice, 2000, ContentHint::Resendable, 10 * SECOND);
        lost(&us, &alice, 3000, ContentHint::Implicit, 10 * SECOND);
        lost(&us, &alice, 4000, ContentHint::Default, 0);
        a_moment().await;
        assert!(us.server.asked_for(&alice).is_empty());
        us.catch_up();
        until(|| us.server.asked_for(&alice).len() == 3).await;
        // The last is given a moment, and only of the first we can't tell
        // what became of it.
        assert_eq!(us.server.asked_for(&alice), [(1000, 1), (2000, 1), (3000, 1)]);
        until(|| notices(&us, &alice) == (vec![LOST.to_owned()], 1)).await;
        assert!(us.last(&alice).alert);
        us.shared.store.forget_decryption_error(&alice, 1, 4000).unwrap();
        us.shared.store.mark_read(&alice, None).unwrap();
        assert_eq!(notices(&us, &alice).1, 0);

        // An hour later the second isn't there either.
        us.shared
            .store
            .connection()
            .execute("UPDATE decryption_errors SET missing_at = 1 WHERE missing_at > 0", [])
            .unwrap();
        us.catch_up();
        until(|| notices(&us, &alice).0.len() == 2).await;
        a_moment().await;
        assert_eq!(notices(&us, &alice), (vec![LOST.to_owned(); 2], 1));
        assert_eq!(us.server.asked_for(&alice).len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_not_missing_once_it_came() {
        let us = Us::new();
        let alice = used_chat(&us).await;
        us.catch_up();
        lost(&us, &alice, 1000, ContentHint::Resendable, HOUR - SECOND);
        until(|| !us.server.asked_for(&alice).is_empty()).await;
        us.shared.store.forget_decryption_error(&alice, 1, 1000).unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(notices(&us, &alice).0.is_empty());
        assert_eq!(us.shared.store.next_decryption_error().unwrap(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_not_asked_for_without_end() {
        let us = Us::new();
        let alice = used_chat(&us).await;
        us.catch_up();
        for times in 1..=RETRY_LIMIT as usize + 2 {
            lost(&us, &alice, 1000, ContentHint::Implicit, 10 * SECOND);
            let times = times.min(RETRY_LIMIT as usize);
            until(|| us.server.asked_for(&alice).len() == times).await;
            until(|| us.shared.store.next_decryption_error().unwrap().is_none()).await;
        }
        a_moment().await;
        assert_eq!(us.server.asked_for(&alice).len(), RETRY_LIMIT as usize);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn asking_is_tried_again_until_the_session_is_started_anew() {
        let us = Us::new();
        let alice = used_chat(&us).await;
        us.catch_up();
        // Trouble that passes.
        us.server.refuse(&alice, 500, &[]);
        lost(&us, &alice, 1000, ContentHint::Implicit, 10 * SECOND);
        until(|| us.server.tries(&alice) >= 3).await;
        assert!(us.server.asked_for(&alice).is_empty());
        us.server.accept(&alice);
        until(|| us.server.asked_for(&alice).len() == 1).await;

        // Trouble that doesn't: an empty message starts a new session.
        us.server.refuse(&alice, 400, &[]);
        let tries = us.server.tries(&alice);
        let error = lost(&us, &alice, 2000, ContentHint::Resendable, 10 * SECOND);
        until(|| notices(&us, &alice).0 == ["Chat session refreshed."]).await;
        until(|| us.server.tries(&alice) == tries + 2).await;
        us.server.accept(&alice);
        let anew = || {
            let inbox = us.server.inbox(&alice);
            inbox
                .iter()
                .filter(|received| {
                    use crate::proto::content::Content;
                    matches!(received.content.content, Some(Content::NullMessage(_)))
                })
                .count()
        };
        // The server's no to the empty message is final too.
        let null = us.shared.store.queue_null_message(&alice, now_millis());
        null.unwrap();
        us.shared.wanted.outbox.notify_one();
        until(|| anew() == 1).await;
        // At most once an hour.
        let now = now_millis();
        let store = &us.shared.store;
        assert!(!store.take_session_reset(&error.sender, 1, now).unwrap());
        assert!(store.take_session_reset(&error.sender, 2, now).unwrap());
        assert!(store.take_session_reset(&error.sender, 1, now + 2 * HOUR).unwrap());
    }

    /// Someone asks us, and gets the message again.
    #[tokio::test(flavor = "multi_thread")]
    async fn others_get_a_message_again() {
        use crate::proto::{self, envelope};
        use prost::Message as _;

        let us = Us::new();
        let alice = used_chat(&us).await;
        let sent_at = us.last(&alice).sent_at;
        let request = DecryptionErrorMessage::for_original(
            &[],
            CiphertextMessageType::SenderKey,
            Timestamp::from_epoch_millis(sent_at),
            crate::fake_server::OUR_DEVICE,
        )
        .unwrap();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PlaintextContent.into()),
            source_service_id: Some(alice.clone()),
            source_device_id: Some(1),
            destination_service_id: Some(crate::fake_server::OUR_ACI.into()),
            client_timestamp: Some(sent_at),
            server_timestamp: Some(sent_at + 1),
            content: Some(PlaintextContent::from(request).serialized().to_vec()),
            ..Default::default()
        };
        let receiver = us.receiver();
        tokio::task::spawn_blocking(move || receiver.process(&envelope.encode_to_vec()).unwrap())
            .await
            .unwrap();
        until(|| us.server.texts(&alice) == ["hi", "hi"]).await;
        let inbox = us.server.inbox(&alice);
        assert_eq!(inbox[0].timestamp, inbox[1].timestamp);
    }
}
