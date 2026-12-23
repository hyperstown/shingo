//! Messages waiting to be sent, like Signal-Desktop's conversation jobs
//! (`ts/jobs/conversationJobQueue.preload.ts`, with
//! `ts/jobs/helpers/sendNormalMessage.preload.ts`). A message is stored
//! with what to send and shown right away. It goes once we're connected,
//! after the ones before it in its chat, and is tried again for a day,
//! across restarts. When it reached someone it's sent, and those it didn't
//! reach, our other devices too, get it later the same way.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt as _;
use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_core::ServiceId;
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};

use crate::messages::{AttachmentKind, AttachmentState, MessageStatus, NewAttachment, NewQuote};
use crate::outgoing::{Outbound, SendError};
use crate::send_log::Sent;
use crate::store::{self, Store};
use crate::text::BodyRange;
use crate::{Event, QuoteRef, Shared, attachments, long_text, now_millis, polls, proto};

/// How long a message is tried, Signal-Desktop's `MAX_RETRY_TIME`.
const MAX_AGE: u64 = 24 * 60 * 60 * 1000;
/// Looked through again after this long at the latest.
const IDLE: u64 = 60 * 60 * 1000;
/// How long nothing is sent in a chat after our own trouble, a full disk
/// say: without knowing what was sent, it would all go again and again.
const TROUBLE: Duration = Duration::from_secs(60);
/// The chat that stands for messages on their way to those they missed.
const UNDELIVERED: &str = "";

const QUOTE_THUMBNAIL_TYPE: &str = "image/png";
const QUOTE_THUMBNAIL_SIZE: u32 = 150;

/// How long to wait before the next try after this many, in milliseconds:
/// Signal-Desktop's `exponentialBackoffSleepTime`.
fn backoff(attempts: u32) -> u64 {
    const MAX_BACKOFF: f64 = 15. * 60. * 1000.;
    (100. * 1.9_f64.powi(attempts.max(1).cast_signed())).min(MAX_BACKOFF) as u64
}

/// How long until trying again: longer when the server says so.
fn next_try(attempts: u32, error: &SendError) -> u64 {
    match error {
        SendError::RateLimited(seconds) => backoff(attempts).max(seconds.max(&1) * 1000),
        // Signal-Desktop waits a minute when it isn't told.
        SendError::Challenge => backoff(attempts).max(60 * 1000),
        _ => backoff(attempts),
    }
}

/// Runs a send, and rests after our own trouble with it.
async fn steadily(send: impl Future<Output = store::Result<()>>) {
    match std::panic::AssertUnwindSafe(send).catch_unwind().await {
        Ok(Ok(())) => return,
        Ok(Err(error)) => log::error!("database error: {error}"),
        Err(_) => log::error!("sending a message panicked"),
    }
    tokio::time::sleep(TROUBLE).await;
}

/// A message that's next in its chat.
#[derive(Debug, PartialEq)]
struct Queued {
    message_id: i64,
    conversation_id: String,
    sent_at: u64,
    /// The `DataMessage`, without what has to be uploaded.
    data: Vec<u8>,
    /// The picture of the quoted photo, to upload.
    thumbnail: Option<Vec<u8>>,
    attempts: u32,
}

/// Someone a message we sent hasn't reached.
#[derive(Debug, PartialEq)]
struct Undelivered {
    log_id: i64,
    recipient: String,
    timestamp: u64,
    sent: Sent,
    attempts: u32,
}

/// What a message to send has besides its text and files.
#[derive(Default)]
pub(crate) struct Extras {
    pub ranges: Vec<BodyRange>,
    pub quote: Option<QuoteRef>,
    pub preview: Option<crate::link_previews::NewLinkPreview>,
    pub poll: Option<polls::NewPoll>,
    pub view_once: bool,
}

impl Store {
    /// Puts a stored message in the queue.
    pub(crate) fn queue_message(
        &self,
        message_id: i64,
        data: &[u8],
        thumbnail: Option<&[u8]>,
        now: u64,
    ) -> store::Result<()> {
        self.connection().execute(
            "INSERT INTO outbox (message_id, data, thumbnail, queued_at) VALUES (?1, ?2, ?3, ?4)",
            params![message_id, data, thumbnail, now as i64],
        )?;
        Ok(())
    }

    /// The oldest message waiting in each chat, unless it waits for its
    /// next try.
    fn queued_messages(&self, now: u64) -> store::Result<Vec<Queued>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT o.message_id, m.conversation_id, m.sent_at, o.data, o.thumbnail, o.attempts
             FROM outbox o JOIN messages m ON m.id = o.message_id
             WHERE o.failed = 0 AND o.retry_at <= ?1 AND NOT EXISTS (
                SELECT 1 FROM outbox p JOIN messages q ON q.id = p.message_id
                WHERE p.failed = 0 AND p.message_id < o.message_id
                    AND q.conversation_id = m.conversation_id)
             ORDER BY o.message_id",
        )?;
        let rows = statement.query_map([now as i64], |row| {
            Ok(Queued {
                message_id: row.get(0)?,
                conversation_id: row.get(1)?,
                sent_at: row.get::<_, i64>(2)? as u64,
                data: row.get(3)?,
                thumbnail: row.get(4)?,
                attempts: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Its files and its link preview's picture, as (id, position, file):
    /// the picture is at position -1.
    fn queued_attachments(
        &self,
        message_id: i64,
    ) -> store::Result<Vec<(i64, i64, NewAttachment)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id, position, kind, content_type, file_name, size, width, height, blur_hash,
                pointer, plaintext_hash, file, state, waveform, duration
             FROM attachments WHERE message_id = ?1 AND position >= -1 ORDER BY position",
        )?;
        let rows = statement.query_map([message_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                NewAttachment {
                    kind: AttachmentKind::from_column(row.get(2)?),
                    content_type: row.get(3)?,
                    file_name: row.get(4)?,
                    size: row.get::<_, i64>(5)? as u64,
                    width: row.get(6)?,
                    height: row.get(7)?,
                    blur_hash: row.get(8)?,
                    pointer: row.get(9)?,
                    plaintext_hash: row.get(10)?,
                    file: row.get(11)?,
                    state: AttachmentState::from_column(row.get(12)?),
                    waveform: row.get(13)?,
                    duration: row.get(14)?,
                },
            ))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Whether a message still waits to be sent: it may have been deleted.
    fn is_queued(&self, message_id: i64) -> store::Result<bool> {
        Ok(self
            .connection()
            .query_row(
                "SELECT 1 FROM outbox WHERE message_id = ?1 AND failed = 0",
                [message_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Tries a message again `at` some time; `held` by a changed key,
    /// until the user agrees to it.
    fn retry_queued(&self, message_id: i64, at: u64, held: bool) -> store::Result<()> {
        self.connection().execute(
            "UPDATE outbox SET attempts = attempts + 1, retry_at = ?2, held = ?3
             WHERE message_id = ?1",
            params![message_id, at as i64, held],
        )?;
        Ok(())
    }

    /// A message was sent `at` some time, which its countdown starts from.
    /// Someone may have got and read it already.
    fn finish_queued(&self, message_id: i64, at: u64) -> store::Result<()> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        transaction.execute("DELETE FROM outbox WHERE message_id = ?1", [message_id])?;
        transaction.execute(
            "UPDATE messages SET status = MAX(status, ?2),
                expires_at = COALESCE(expires_at,
                    CASE WHEN expire_timer > 0 THEN ?3 + expire_timer * 1000 END)
             WHERE id = ?1",
            params![message_id, MessageStatus::Sent.column(), at as i64],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Gives a message up. What it was stays, for the user to send again.
    pub(crate) fn fail_queued(&self, message_id: i64) -> store::Result<()> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        transaction.execute(
            "UPDATE outbox SET failed = 1, held = 0 WHERE message_id = ?1",
            [message_id],
        )?;
        transaction.execute(
            "UPDATE messages SET status = ?2 WHERE id = ?1 AND status = ?3",
            params![
                message_id,
                MessageStatus::Failed.column(),
                MessageStatus::Sending.column()
            ],
        )?;
        transaction.execute(
            "UPDATE attachments SET state = ?2 WHERE message_id = ?1 AND state = ?3",
            params![
                message_id,
                AttachmentState::Failed.column(),
                AttachmentState::Uploading.column()
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Queues a message that was given up again, if we kept what it was.
    fn queue_again(&self, message_id: i64, now: u64) -> store::Result<bool> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        let queued = transaction.execute(
            "UPDATE outbox SET failed = 0, queued_at = ?2, attempts = 0, retry_at = 0
             WHERE message_id = ?1 AND failed = 1",
            params![message_id, now as i64],
        )?;
        if queued > 0 {
            transaction.execute(
                "UPDATE messages SET status = ?2 WHERE id = ?1",
                params![message_id, MessageStatus::Sending.column()],
            )?;
            transaction.execute(
                "UPDATE attachments SET state = ?2
                 WHERE message_id = ?1 AND state = ?3 AND file IS NOT NULL",
                params![
                    message_id,
                    AttachmentState::Uploading.column(),
                    AttachmentState::Failed.column()
                ],
            )?;
        }
        transaction.commit()?;
        Ok(queued > 0)
    }

    /// The messages waiting since before `before`, or all of a chat's.
    fn queued_since(
        &self,
        before: u64,
        conversation_id: Option<&str>,
    ) -> store::Result<Vec<i64>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT o.message_id FROM outbox o JOIN messages m ON m.id = o.message_id
             WHERE o.failed = 0 AND (o.queued_at < ?1 OR m.conversation_id = ?2)
             ORDER BY o.message_id",
        )?;
        let rows = statement.query_map(params![before as i64, conversation_id], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Remembers that a message we logged didn't reach `recipient`, `held`
    /// by a changed key of theirs.
    pub(crate) fn add_undelivered(
        &self,
        log_id: i64,
        recipient: &str,
        held: bool,
        now: u64,
    ) -> store::Result<()> {
        self.connection().execute(
            "INSERT OR IGNORE INTO undelivered (log_id, recipient, since, attempts, retry_at, held)
             VALUES (?1, ?2, ?3, 1, ?4, ?5)",
            params![log_id, recipient, now as i64, (now + backoff(1)) as i64, held],
        )?;
        Ok(())
    }

    /// What to send again now to those it didn't reach, oldest first.
    fn undelivered(&self, now: u64) -> store::Result<Vec<Undelivered>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT u.log_id, u.recipient, l.timestamp, l.conversation_id, l.content, l.urgent,
                u.attempts
             FROM undelivered u JOIN send_log l ON l.id = u.log_id
             WHERE u.retry_at <= ?1 ORDER BY u.log_id",
        )?;
        let rows = statement.query_map([now as i64], |row| {
            Ok(Undelivered {
                log_id: row.get(0)?,
                recipient: row.get(1)?,
                timestamp: row.get::<_, i64>(2)? as u64,
                sent: Sent {
                    conversation_id: row.get(3)?,
                    content: row.get(4)?,
                    urgent: row.get(5)?,
                },
                attempts: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn retry_undelivered(
        &self,
        log_id: i64,
        recipient: &str,
        at: u64,
        held: bool,
    ) -> store::Result<()> {
        self.connection().execute(
            "UPDATE undelivered SET attempts = attempts + 1, retry_at = ?3, held = ?4
             WHERE log_id = ?1 AND recipient = ?2",
            params![log_id, recipient, at as i64, held],
        )?;
        Ok(())
    }

    fn finish_undelivered(&self, log_id: i64, recipient: &str) -> store::Result<()> {
        self.connection().execute(
            "DELETE FROM undelivered WHERE log_id = ?1 AND recipient = ?2",
            params![log_id, recipient],
        )?;
        Ok(())
    }

    /// Stops trying to reach people with messages from before `before`.
    fn give_up_undelivered(&self, before: u64) -> store::Result<usize> {
        Ok(self
            .connection()
            .execute("DELETE FROM undelivered WHERE since < ?1", [before as i64])?)
    }

    /// Tries what changed keys held up now, as the user agreed to some.
    /// Returns the chats it's in.
    fn release_held(&self) -> store::Result<Vec<String>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT m.conversation_id FROM outbox o JOIN messages m ON m.id = o.message_id
             WHERE o.held = 1
             UNION SELECT l.conversation_id FROM undelivered u JOIN send_log l ON l.id = u.log_id
             WHERE u.held = 1",
        )?;
        let chats = statement
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        connection.execute("UPDATE outbox SET retry_at = 0, held = 0 WHERE held = 1", [])?;
        connection.execute("UPDATE undelivered SET retry_at = 0, held = 0 WHERE held = 1", [])?;
        Ok(chats)
    }

    /// The user won't send to those whose key changed in a chat: what they
    /// missed there doesn't go to them.
    fn leave_out_held(&self, conversation_id: &str) -> store::Result<()> {
        self.connection().execute(
            "DELETE FROM undelivered WHERE held = 1
                AND log_id IN (SELECT id FROM send_log WHERE conversation_id = ?1)",
            [conversation_id],
        )?;
        Ok(())
    }

    /// When to look again: the next time something may be tried.
    fn next_send(&self, now: u64) -> store::Result<Option<u64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT MIN(at) FROM (
                    SELECT retry_at AS at FROM outbox WHERE failed = 0
                    UNION ALL SELECT retry_at FROM undelivered)
                 WHERE at > ?1",
                [now as i64],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .map(|at| at as u64))
    }
}

/// Whether a message that wasn't sent can be sent again: whether we kept
/// what it was.
pub(crate) fn can_send_again(
    connection: &rusqlite::Connection,
    message_id: i64,
) -> rusqlite::Result<bool> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM outbox WHERE message_id = ?1 AND failed = 1",
            [message_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn quote_to_proto(quote: &NewQuote) -> proto::data_message::Quote {
    proto::data_message::Quote {
        id: Some(quote.sent_at),
        author_aci: Some(quote.author.clone()),
        text: Some(quote.text.clone()),
        body_ranges: quote.ranges.iter().map(BodyRange::to_proto).collect(),
        attachments: quote
            .content_type
            .iter()
            .map(|content_type| proto::data_message::quote::QuotedAttachment {
                content_type: Some(content_type.clone()),
                file_name: quote.file_name.clone(),
                thumbnail: None,
            })
            .collect(),
        r#type: Some(proto::data_message::quote::Type::Normal.into()),
        ..Default::default()
    }
}

impl Shared {
    /// Stores a message to send and shows it; `run_outbox` sends it.
    pub(crate) fn send_message(
        &self,
        conversation_id: &str,
        body: &str,
        files: &[NewAttachment],
        extras: Extras,
    ) {
        if body.len() > long_text::MAX_TEXT_BYTES {
            self.push_error("Message body is too long.");
            return;
        }
        match self.store_to_send(conversation_id, body, files, extras) {
            Ok(Some(message)) => {
                self.queue.push(Event::MessageAdded { message });
                self.push_conversation(conversation_id);
                self.wanted.outbox.notify_one();
            }
            Ok(None) => log::error!("can't send before linking"),
            Err(error) => {
                log::error!("failed to store a message to send: {error}");
                self.push_error("Couldn't send the message.");
            }
        }
    }

    fn store_to_send(
        &self,
        conversation_id: &str,
        body: &str,
        files: &[NewAttachment],
        extras: Extras,
    ) -> Result<Option<crate::messages::Message>, SendError> {
        let Some(account) = self.linked_account() else {
            return Ok(None);
        };
        let Extras {
            ranges,
            quote,
            preview,
            poll,
            view_once,
        } = extras;
        // Writing somewhere shares our profile there, like Signal-Desktop's
        // mandatory profile sharing; it also reads the chat, and brings it
        // back from the archive.
        self.store.share_profile(conversation_id)?;
        let thumbnail = quote.as_ref().and_then(QuoteRef::take_thumbnail);
        let quote = match quote {
            Some(quote) => self.store.quote_of(quote.id)?,
            None => None,
        };
        let timer = self.store.conversation_timer(conversation_id)?;
        let message = crate::outgoing::prepare(
            &self.store,
            &account,
            conversation_id,
            body,
            &ranges,
            files,
            quote.as_ref(),
            timer,
            preview.as_ref(),
        )?;
        if let Some(poll) = &poll {
            self.store.insert_poll(message.id, poll)?;
        }
        if view_once {
            self.store.mark_view_once(message.id)?;
        }
        let data = proto::DataMessage {
            // A poll's question is its body only here: like
            // Signal-Desktop's enqueuePollCreateForSend, it goes without
            // one, or the phone shows just the text.
            body: Some(body.to_owned()).filter(|body| !body.is_empty() && poll.is_none()),
            body_ranges: ranges.iter().map(BodyRange::to_proto).collect(),
            quote: quote.as_ref().map(quote_to_proto),
            expire_timer: (timer.seconds > 0).then_some(timer.seconds),
            expire_timer_version: timer.version,
            preview: preview
                .iter()
                .map(|preview| crate::link_previews::to_proto(preview, None))
                .collect(),
            is_view_once: view_once.then_some(true),
            poll_create: poll.as_ref().map(polls::NewPoll::to_proto),
            required_protocol_version: poll
                .as_ref()
                .map(|_| proto::data_message::ProtocolVersion::Polls as u32),
            ..Default::default()
        };
        self.store.queue_message(
            message.id,
            &data.encode_to_vec(),
            thumbnail.as_deref().filter(|_| quote.is_some()),
            now_millis(),
        )?;
        self.store.unarchive_for_message(conversation_id)?;
        self.store.set_marked_unread(conversation_id, false)?;
        Ok(self.store.message(message.id)?)
    }

    /// Sends a message that was given up again.
    pub(crate) fn send_again(&self, message_id: i64) {
        match self.store.queue_again(message_id, now_millis()) {
            Ok(true) => {
                self.push_message(message_id);
                self.wanted.outbox.notify_one();
            }
            Ok(false) => {}
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// The user agreed to changed keys: what they held up goes.
    pub(crate) fn release_held(&self) {
        match self.store.release_held() {
            Ok(chats) => {
                for chat in chats {
                    self.push_conversation(&chat);
                }
                self.wanted.outbox.notify_one();
            }
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// The user won't send to someone whose key changed: what waits in the
    /// chat isn't sent, like Signal-Desktop's canceled verification.
    pub(crate) fn give_up_chat(&self, conversation_id: &str) {
        let given_up = self
            .store
            .queued_since(0, Some(conversation_id))
            .and_then(|messages| {
                messages
                    .into_iter()
                    .try_for_each(|id| self.give_up(id, &SendError::Untrusted))
            })
            .and_then(|()| self.store.leave_out_held(conversation_id));
        if let Err(error) = given_up {
            log::error!("database error: {error}");
        }
        self.push_conversation(conversation_id);
    }

    fn give_up(&self, message_id: i64, error: &SendError) -> store::Result<()> {
        log::error!("giving up sending a message: {error}");
        self.store.fail_queued(message_id)?;
        self.push_message(message_id);
        self.queue.push(Event::SendFailed {
            message_id,
            reason: error.to_string(),
        });
        Ok(())
    }

    /// Sends what's queued while a session runs: a chat's messages one
    /// after the other, chats side by side.
    pub(crate) async fn run_outbox(self: Arc<Self>) {
        let mut sending = tokio::task::JoinSet::new();
        let mut busy = HashSet::new();
        loop {
            let now = now_millis();
            self.give_up_old(now);
            if let Some(chat) = self.chat.read().await.clone() {
                let queued = self
                    .store
                    .queued_messages(now)
                    .inspect_err(|error| log::error!("database error: {error}"))
                    .unwrap_or_default();
                for queued in queued {
                    if !busy.insert(queued.conversation_id.clone()) {
                        continue;
                    }
                    let (shared, chat) = (self.clone(), chat.clone());
                    let conversation_id = queued.conversation_id.clone();
                    sending.spawn(async move {
                        steadily(shared.send_queued(&chat, queued)).await;
                        conversation_id
                    });
                }
                let missed = self
                    .store
                    .undelivered(now)
                    .inspect_err(|error| log::error!("database error: {error}"))
                    .unwrap_or_default();
                if !missed.is_empty() && busy.insert(UNDELIVERED.to_owned()) {
                    let (shared, chat) = (self.clone(), chat.clone());
                    sending.spawn(async move {
                        steadily(shared.send_undelivered(&chat, missed)).await;
                        UNDELIVERED.to_owned()
                    });
                }
            }
            let next = self
                .store
                .next_send(now)
                .inspect_err(|error| log::error!("database error: {error}"))
                .unwrap_or_default();
            let wait = next.map_or(IDLE, |at| at.saturating_sub(now).clamp(1, IDLE));
            tokio::select! {
                Some(done) = sending.join_next(), if !sending.is_empty() => {
                    if let Ok(done) = done {
                        busy.remove(&done);
                    }
                }
                () = self.wanted.outbox.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(wait)) => {}
            }
        }
    }

    /// Messages that couldn't be sent for a day aren't anymore.
    fn give_up_old(&self, now: u64) {
        let before = now.saturating_sub(MAX_AGE);
        let given_up = self.store.queued_since(before, None).and_then(|old| {
            old.into_iter()
                .try_for_each(|id| self.give_up(id, &SendError::Expired))?;
            self.store.give_up_undelivered(before)
        });
        match given_up {
            Ok(0) => {}
            Ok(count) => log::warn!("gave up reaching someone with {count} messages"),
            Err(error) => log::error!("database error: {error}"),
        }
    }

    async fn send_queued(
        &self,
        chat: &AuthenticatedChatConnection,
        queued: Queued,
    ) -> store::Result<()> {
        let id = queued.message_id;
        match self.deliver_queued(chat, &queued).await {
            Ok(None) => return Ok(()),
            Ok(Some(at)) => {
                self.store.finish_queued(id, at)?;
                // Ours are erased once they're sent, like Signal-Desktop's
                // sendNormalMessage does.
                if self.store.message(id)?.is_some_and(|message| message.view_once) {
                    self.store.remove_attachments(id)?;
                }
                self.wanted.expiry.notify_one();
            }
            Err(error) if error.may_pass() => {
                let attempts = queued.attempts + 1;
                let wait = next_try(attempts, &error);
                log::warn!("failed to send a message, try {attempts}, again in {wait} ms: {error}");
                let held = matches!(error, SendError::Untrusted);
                self.store.retry_queued(id, now_millis() + wait, held)?;
            }
            Err(error) => self.give_up(id, &error)?,
        }
        self.push_message(id);
        self.push_conversation(&queued.conversation_id);
        Ok(())
    }

    /// Uploads what a queued message has and sends it. Returns when it was
    /// sent, or nothing when it was deleted meanwhile.
    async fn deliver_queued(
        &self,
        chat: &AuthenticatedChatConnection,
        queued: &Queued,
    ) -> Result<Option<u64>, SendError> {
        let outgoing = self
            .outgoing
            .lock()
            .expect("not poisoned")
            .clone()
            .ok_or(SendError::Offline)?;
        let mut data = proto::DataMessage::decode(queued.data.as_slice())
            .map_err(|_| SendError::Refused("a queued message doesn't decode".into()))?;
        self.upload_queued(chat, queued, &mut data).await?;
        let _queue = self.send_queue.lock().await;
        if !self.store.is_queued(queued.message_id)? {
            return Ok(None);
        }
        let destination = self.destination(chat, &queued.conversation_id).await?;
        outgoing
            .send(chat, &destination, queued.sent_at, Outbound::Data(data))
            .await
            .map(Some)
    }

    /// Puts a message's files on the CDN with its long text and the
    /// pictures of its link preview and quote, and points to them.
    async fn upload_queued(
        &self,
        chat: &AuthenticatedChatConnection,
        queued: &Queued,
        data: &mut proto::DataMessage,
    ) -> Result<(), SendError> {
        for (id, position, attachment) in self.store.queued_attachments(queued.message_id)? {
            let pointer = self.upload_file(chat, id, attachment).await?;
            if position >= 0 {
                data.attachments.push(pointer);
            } else if let Some(preview) = data.preview.first_mut() {
                preview.image = Some(pointer);
            }
        }
        // Over 2 KiB, a text goes cut short, with all of it as a file ahead
        // of the others, like Signal-Desktop's sendNormalMessage.
        if let Some(body) = data.body.take() {
            let (body, long_text) = self.long_body(chat, &body).await?;
            data.body = Some(body);
            data.attachments.splice(0..0, long_text);
        }
        let quoted = data.quote.as_mut().and_then(|quote| quote.attachments.first_mut());
        if let (Some(image), Some(quoted)) = (&queued.thumbnail, quoted) {
            let picture = NewAttachment {
                width: QUOTE_THUMBNAIL_SIZE,
                height: QUOTE_THUMBNAIL_SIZE,
                ..NewAttachment::file(AttachmentKind::Image, QUOTE_THUMBNAIL_TYPE, image.len())
            };
            quoted.thumbnail = Some(self.upload(chat, &picture, image.clone()).await?);
        }
        Ok(())
    }

    /// Where a message's file is on the CDN: where it went up lately, or
    /// after putting it there now. One forwarded without us having it
    /// comes from its old place first, like Signal-Desktop only passes on
    /// uploads it knows are still there.
    async fn upload_file(
        &self,
        chat: &AuthenticatedChatConnection,
        id: i64,
        attachment: NewAttachment,
    ) -> Result<proto::AttachmentPointer, SendError> {
        let known = attachment
            .pointer
            .as_deref()
            .and_then(|pointer| proto::AttachmentPointer::decode(pointer).ok());
        if let Some(pointer) = &known
            && attachments::is_reusable(pointer, now_millis())
        {
            return Ok(pointer.clone());
        }
        let data = match (&attachment.file, &known) {
            (Some(file), _) => self
                .store
                .read_file(file)
                .map_err(|error| SendError::Refused(format!("can't read a file: {error}")))?,
            (None, Some(pointer)) => {
                let partial = self.store.partial_download(id);
                let hash = attachment.plaintext_hash.as_deref();
                attachments::download(pointer, hash, &partial)
                    .await
                    .map_err(|error| {
                        if error.is_final(pointer.cdn_number()) {
                            SendError::Refused(format!("a forwarded file is gone: {error}"))
                        } else {
                            SendError::Attachment(error.to_string())
                        }
                    })?
            }
            (None, None) => return Err(SendError::Refused("a file to send is gone".into())),
        };
        let pointer = self.upload(chat, &attachment, data).await?;
        if attachment.file.is_some() {
            self.store.set_attachment_uploaded(id, &pointer.encode_to_vec())?;
        }
        Ok(pointer)
    }

    /// Sends messages to those they haven't reached yet, and what our
    /// other devices missed.
    async fn send_undelivered(
        &self,
        chat: &AuthenticatedChatConnection,
        missed: Vec<Undelivered>,
    ) -> store::Result<()> {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return Ok(());
        };
        for missed in missed {
            let Undelivered {
                log_id,
                recipient,
                timestamp,
                sent,
                attempts,
            } = missed;
            let conversation_id = sent.conversation_id.clone();
            let result = async {
                let to = ServiceId::parse_from_service_id_string(&recipient)
                    .ok_or(SendError::BadRecipient)?;
                let group = self.store.group(&conversation_id)?;
                let us = self.linked_account().is_some_and(|account| account.aci == recipient);
                if !us && group.as_ref().is_some_and(|group| !group.members.contains(&recipient)) {
                    return Err(SendError::NotGroupMember);
                }
                let master_key = group.map(|group| group.master_key);
                let _queue = self.send_queue.lock().await;
                outgoing
                    .resend(chat, to, timestamp, sent, master_key.as_deref())
                    .await
            }
            .await;
            match result {
                Ok(()) => self.store.finish_undelivered(log_id, &recipient)?,
                Err(error) if error.may_pass() => {
                    let wait = next_try(attempts + 1, &error);
                    log::warn!("a message still didn't reach someone: {error}");
                    let held = matches!(error, SendError::Untrusted);
                    let at = now_millis() + wait;
                    self.store.retry_undelivered(log_id, &recipient, at, held)?;
                    if held {
                        self.push_conversation(&conversation_id);
                    }
                }
                Err(error) => {
                    log::warn!("a message can't reach someone: {error}");
                    self.store.finish_undelivered(log_id, &recipient)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use libsignal_core::Aci;
    use libsignal_protocol::IdentityKeyPair;

    use super::*;
    use crate::account::{self, Account};
    use crate::fake_server::{FakeServer, OUR_ACI, OUR_DEVICE};
    use crate::groups;
    use crate::messages::{ConversationKind, Message};
    use crate::outgoing::Outgoing;
    use crate::protocol_store::ProtocolStore;
    use crate::sealed_sender::SealedSender;
    use crate::store::IdentityKind;

    struct Quiet;

    impl crate::Waker for Quiet {
        fn wake(&self) {}
    }

    fn key() -> IdentityKeyPair {
        IdentityKeyPair::generate(&mut rand::rng())
    }

    /// Shingo with an account, and a server that knows our phone.
    struct Us {
        shared: Arc<Shared>,
        server: FakeServer,
        account: Account,
        sending: tokio::task::JoinHandle<()>,
    }

    impl Us {
        fn new() -> Self {
            let identity = key();
            let mut account = account::tests::sample(&identity);
            account.aci = OUR_ACI.into();
            account.device_id = OUR_DEVICE;
            let server = FakeServer::default();
            server.register(OUR_ACI, identity, &[1]);
            let store = Arc::new(Store::open_in_memory().unwrap());
            account.save(&store).unwrap();
            Self::started(store, server, account)
        }

        fn started(store: Arc<Store>, server: FakeServer, account: Account) -> Self {
            let _ = env_logger::builder().is_test(true).try_init();
            store.reset_interrupted_work().unwrap();
            store.set_local_aci(&account.aci);
            let runtime = tokio::runtime::Handle::current();
            let shared = Shared::new(runtime, store.clone(), Arc::new(Quiet));
            let identity = IdentityKeyPair::try_from(account.aci_identity.as_slice()).unwrap();
            let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, identity, 1234);
            let outgoing = Outgoing::new(store, protocol, &account, shared.network.clone());
            *shared.account.lock().unwrap() = Some(account.clone());
            *shared.outgoing.lock().unwrap() = Some(Arc::new(outgoing));
            let sending = tokio::spawn(shared.clone().run_outbox());
            Self {
                shared,
                server,
                account,
                sending,
            }
        }

        /// Quits and starts Shingo again, not connected yet.
        fn restart(self) -> Self {
            self.sending.abort();
            Self::started(self.shared.store.clone(), self.server.clone(), self.account.clone())
        }

        async fn connect(&self) {
            *self.shared.chat.write().await = Some(Arc::new(self.server.connect()));
            self.shared.wanted.outbox.notify_one();
        }

        async fn disconnect(&self) {
            *self.shared.chat.write().await = None;
        }

        /// Someone with one device whose key we don't have yet.
        fn meet(&self, id: u8) -> String {
            let aci = Aci::from_uuid_bytes([id; 16]).service_id_string();
            self.server.register(&aci, key(), &[1]);
            self.shared.store.ensure_conversation(&aci, ConversationKind::Direct).unwrap();
            self.shared.store.set_sealed_sender(&aci, SealedSender::Disabled).unwrap();
            aci
        }

        fn group(&self, members: &[&str]) -> String {
            let master_key = vec![6; 32];
            let group = groups::conversation_id(&groups::secret_params(&master_key).unwrap());
            self.shared.store.ensure_group(&group, &master_key, 1).unwrap();
            let state = groups::GroupState {
                revision: 1,
                members: members
                    .iter()
                    .chain([&OUR_ACI])
                    .map(|aci| groups::Member {
                        aci: Aci::parse_from_service_id_string(aci).unwrap(),
                        admin: false,
                        profile_key: [0; 32],
                    })
                    .collect(),
                ..Default::default()
            };
            self.shared.store.apply_group_state(&group, &state).unwrap();
            for member in members {
                self.shared.store.set_sealed_sender(member, SealedSender::Disabled).unwrap();
            }
            // As if its endorsements were just asked for.
            self.shared.endorsements_due(&group);
            group
        }

        /// Writes something. Returns the message's id.
        fn write(&self, chat: &str, text: &str) -> i64 {
            self.shared.send_message(chat, text, &[], Extras::default());
            self.last(chat).id
        }

        fn last(&self, chat: &str) -> Message {
            self.shared.store.messages(chat, None, 1).unwrap().pop().unwrap()
        }

        fn message(&self, id: i64) -> Message {
            self.shared.store.message(id).unwrap().unwrap()
        }

        /// Whose changed key the user is asked about in a chat.
        fn untrusted(&self, chat: &str) -> Vec<String> {
            self.shared.store.conversation(chat).unwrap().unwrap().untrusted
        }

        fn held_up(&self, chat: &str) -> bool {
            self.shared.store.conversation(chat).unwrap().unwrap().held_up
        }

        fn undelivered(&self) -> usize {
            self.shared.store.undelivered(u64::MAX / 4).unwrap().len()
        }

        async fn settles_as(&self, id: i64, status: MessageStatus) {
            until(|| self.message(id).status == status).await;
        }
    }

    /// Waits for something that takes a moment.
    async fn until(done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it didn't happen in five seconds");
    }

    /// Gives something that mustn't happen the time to.
    async fn a_moment() {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn messages_wait_until_we_are_connected() {
        let us = Us::new();
        let alice = us.meet(1);
        let one = us.write(&alice, "one");
        let two = us.write(&alice, "two");
        a_moment().await;
        assert_eq!(us.message(one).status, MessageStatus::Sending);
        assert_eq!(us.message(two).status, MessageStatus::Sending);

        us.connect().await;
        us.settles_as(two, MessageStatus::Sent).await;
        assert_eq!(us.message(one).status, MessageStatus::Sent);
        assert_eq!(us.server.texts(&alice), ["one", "two"]);
        assert!(us.shared.store.next_send(0).unwrap().is_none());
        // Our phone learns of both.
        let transcripts = us.server.transcripts();
        let texts: Vec<&str> = transcripts
            .iter()
            .map(|sent| sent.message.as_ref().unwrap().body())
            .collect();
        assert_eq!(texts, ["one", "two"]);
        assert_eq!(transcripts[0].timestamp, Some(us.message(one).sent_at));
        assert_eq!(transcripts[0].destination_service_id.as_deref(), Some(alice.as_str()));
        assert_eq!(transcripts[0].unidentified_status.len(), 1);
        assert_eq!(transcripts[0].unidentified_status[0].unidentified, Some(false));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn messages_survive_a_restart() {
        let us = Us::new();
        let alice = us.meet(1);
        let id = us.write(&alice, "hello");
        let us = us.restart();
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        us.connect().await;
        us.settles_as(id, MessageStatus::Sent).await;
        // Once only.
        let us = us.restart();
        us.connect().await;
        a_moment().await;
        assert_eq!(us.server.texts(&alice), ["hello"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_busy_server_is_asked_again() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        us.server.refuse(&alice, 429, &["retry-after: 1"]);
        us.connect().await;
        let one = us.write(&alice, "one");
        let two = us.write(&alice, "two");
        // It doesn't hold up others.
        let bobs = us.write(&bob, "hi bob");
        us.settles_as(bobs, MessageStatus::Sent).await;
        until(|| us.server.tries(&alice) == 1).await;
        us.server.accept(&alice);
        a_moment().await;
        // The second waits behind the first, which waits as long as the
        // server said to.
        assert_eq!(us.server.tries(&alice), 1);
        assert_eq!(us.message(one).status, MessageStatus::Sending);
        us.settles_as(two, MessageStatus::Sent).await;
        assert_eq!(us.server.texts(&alice), ["one", "two"]);
        // The try that failed isn't kept twice.
        let sent_at = us.message(one).sent_at;
        let kept: i64 = us
            .shared
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM send_log l JOIN send_log_recipients r ON r.log_id = l.id
                 WHERE l.timestamp = ?1 AND r.recipient = ?2",
                params![sent_at as i64, alice],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_message_can_go_again() {
        let us = Us::new();
        let alice = us.meet(1);
        us.server.refuse(&alice, 400, &[]);
        us.connect().await;
        let one = us.write(&alice, "one");
        us.settles_as(one, MessageStatus::Failed).await;
        assert!(us.message(one).send_again);
        // It doesn't hold up the next.
        us.server.accept(&alice);
        let two = us.write(&alice, "two");
        us.settles_as(two, MessageStatus::Sent).await;
        assert!(!us.message(two).send_again);
        assert_eq!(us.server.texts(&alice), ["two"]);
        us.shared.send_again(one);
        us.settles_as(one, MessageStatus::Sent).await;
        assert!(!us.message(one).send_again);
        assert_eq!(us.server.texts(&alice), ["two", "one"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_day_is_as_long_as_a_message_waits() {
        let us = Us::new();
        let alice = us.meet(1);
        let id = us.write(&alice, "old");
        let yesterday = now_millis() - MAX_AGE - 1;
        us.shared
            .store
            .connection()
            .execute("UPDATE outbox SET queued_at = ?1", [yesterday as i64])
            .unwrap();
        us.connect().await;
        us.settles_as(id, MessageStatus::Failed).await;
        assert!(us.server.texts(&alice).is_empty());
        us.shared.send_again(id);
        us.settles_as(id, MessageStatus::Sent).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_deleted_message_isnt_sent() {
        let us = Us::new();
        let alice = us.meet(1);
        let one = us.write(&alice, "one");
        let two = us.write(&alice, "two");
        us.shared.store.delete_message(one).unwrap();
        us.connect().await;
        us.settles_as(two, MessageStatus::Sent).await;
        assert_eq!(us.server.texts(&alice), ["two"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn group_members_it_missed_get_it_later() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        us.server.refuse(&bob, 503, &[]);
        us.connect().await;
        let id = us.write(&group, "hello all");
        us.settles_as(id, MessageStatus::Sent).await;
        until(|| us.undelivered() == 1).await;
        assert_eq!(us.server.texts(&alice), ["hello all"]);
        assert!(us.server.texts(&bob).is_empty());
        us.server.accept(&bob);
        until(|| us.server.texts(&bob) == ["hello all"]).await;
        until(|| us.undelivered() == 0).await;
        assert_eq!(us.server.texts(&alice), ["hello all"]);
        assert_eq!(us.server.transcripts().len(), 1);
        assert_eq!(us.server.inbox(&bob)[0].timestamp, us.message(id).sent_at);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_message_nobody_got_isnt_sent() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        us.server.refuse(&alice, 503, &[]);
        us.server.refuse(&bob, 503, &[]);
        us.connect().await;
        let id = us.write(&group, "anyone?");
        until(|| us.server.tries(&alice) >= 2 && us.server.tries(&bob) >= 2).await;
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        assert!(us.server.transcripts().is_empty());
        us.server.accept(&alice);
        us.server.accept(&bob);
        us.settles_as(id, MessageStatus::Sent).await;
        assert_eq!(us.server.texts(&alice), ["anyone?"]);
        assert_eq!(us.server.texts(&bob), ["anyone?"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn note_to_self_reaches_the_phone() {
        let us = Us::new();
        us.shared.store.ensure_conversation(OUR_ACI, ConversationKind::Direct).unwrap();
        us.server.refuse(OUR_ACI, 503, &[]);
        us.connect().await;
        let id = us.write(OUR_ACI, "remember");
        until(|| us.server.tries(OUR_ACI) >= 2).await;
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        us.server.accept(OUR_ACI);
        us.settles_as(id, MessageStatus::Sent).await;
        assert_eq!(us.server.transcripts().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn our_phone_gets_missed_transcripts_later() {
        let us = Us::new();
        let alice = us.meet(1);
        us.server.refuse(OUR_ACI, 503, &[]);
        us.connect().await;
        let id = us.write(&alice, "hi");
        us.settles_as(id, MessageStatus::Sent).await;
        until(|| us.undelivered() == 1).await;
        us.server.accept(OUR_ACI);
        until(|| us.server.transcripts().len() == 1).await;
        assert_eq!(us.server.texts(&alice), ["hi"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_changed_key_waits_for_the_user() {
        let us = Us::new();
        let alice = us.meet(1);
        us.connect().await;
        let first = us.write(&alice, "first");
        us.settles_as(first, MessageStatus::Sent).await;

        // Someone else, or Alice on a new phone.
        us.server.register(&alice, key(), &[1]);
        let id = us.write(&alice, "secret");
        until(|| us.shared.store.needs_approval(&alice).unwrap()).await;
        a_moment().await;
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        assert_eq!(us.untrusted(&alice), [alice.as_str()]);
        assert!(us.held_up(&alice));
        assert!(us.server.texts(&alice).iter().all(|text| text != "secret"));
        // They don't want to: it isn't sent.
        us.shared.give_up_chat(&alice);
        us.settles_as(id, MessageStatus::Failed).await;
        assert!(!us.held_up(&alice));

        // They do.
        us.shared.send_again(id);
        until(|| us.held_up(&alice)).await;
        us.shared.store.approve_identities(&alice).unwrap();
        us.shared.release_held();
        us.settles_as(id, MessageStatus::Sent).await;
        assert!(!us.held_up(&alice));
        assert!(us.server.texts(&alice).contains(&"secret".to_owned()));
        assert!(us.untrusted(&alice).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_changed_key_holds_up_only_its_owner_in_a_group() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        us.connect().await;
        let first = us.write(&group, "first");
        us.settles_as(first, MessageStatus::Sent).await;

        us.server.register(&bob, key(), &[1]);
        let id = us.write(&group, "second");
        us.settles_as(id, MessageStatus::Sent).await;
        until(|| us.undelivered() == 1).await;
        assert_eq!(us.server.texts(&alice), ["first", "second"]);
        assert_eq!(us.untrusted(&group), [bob.as_str()]);
        assert!(us.held_up(&group));
        us.shared.store.approve_identities(&group).unwrap();
        us.shared.release_held();
        until(|| us.undelivered() == 0).await;
        assert!(us.server.texts(&bob).contains(&"second".to_owned()));
        assert_eq!(us.server.texts(&alice), ["first", "second"]);

        // Alone with someone whose key changed, it isn't tried in a rush.
        let couple = us.group(&[&bob]);
        us.server.register(&bob, key(), &[1]);
        let id = us.write(&couple, "third");
        until(|| us.shared.store.needs_approval(&bob).unwrap()).await;
        a_moment().await;
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        let attempts: i64 = us
            .shared
            .store
            .connection()
            .query_row("SELECT attempts FROM outbox", [], |row| row.get(0))
            .unwrap();
        assert!(attempts < 5, "{attempts} tries in a moment");
    }

    /// Their profile brings the new key before we write to them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_known_from_the_profile_works() {
        let us = Us::new();
        let alice = us.meet(1);
        us.connect().await;
        let first = us.write(&alice, "first");
        us.settles_as(first, MessageStatus::Sent).await;

        let new = key();
        us.server.register(&alice, new, &[1, 3]);
        let outgoing = us.shared.outgoing.lock().unwrap().clone().unwrap();
        let aci = Aci::parse_from_service_id_string(&alice).unwrap();
        outgoing.update_identity(aci, *new.identity_key()).await.unwrap();
        let id = us.write(&alice, "second");
        us.settles_as(id, MessageStatus::Sent).await;
        assert!(us.server.texts(&alice).contains(&"second".to_owned()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_countdown_starts_when_it_was_sent() {
        let us = Us::new();
        let alice = us.meet(1);
        us.shared.store.set_own_timer(&alice, 60, now_millis() - 1000).unwrap();
        let id = us.write(&alice, "gone soon");
        // Nothing starts it while it waits, not even a restart.
        us.shared.store.start_pending_expiries(now_millis()).unwrap();
        assert_eq!(us.message(id).expires_at, None);
        tokio::time::sleep(Duration::from_millis(50)).await;
        us.connect().await;
        us.settles_as(id, MessageStatus::Sent).await;
        let message = us.message(id);
        let started = us.server.transcripts()[0].expiration_start_timestamp.unwrap();
        assert!(started >= message.sent_at + 50);
        assert_eq!(message.expires_at, Some(started + 60_000));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_that_goes_isnt_a_failure() {
        let us = Us::new();
        let alice = us.meet(1);
        us.server.refuse(&alice, 500, &[]);
        us.connect().await;
        let id = us.write(&alice, "hello");
        until(|| us.server.tries(&alice) >= 1).await;
        us.disconnect().await;
        us.server.accept(&alice);
        a_moment().await;
        assert_eq!(us.message(id).status, MessageStatus::Sending);
        us.connect().await;
        us.settles_as(id, MessageStatus::Sent).await;
        assert_eq!(us.server.texts(&alice), ["hello"]);
    }

    #[test]
    fn waits_grow_like_signal_desktops() {
        assert_eq!([1, 2, 3].map(backoff), [190, 361, 685]);
        assert_eq!(backoff(30), 15 * 60 * 1000);
        assert_eq!(next_try(1, &SendError::RateLimited(7)), 7000);
        assert_eq!(next_try(1, &SendError::RateLimited(0)), 1000);
        assert_eq!(next_try(1, &SendError::Offline), 190);
    }
}
