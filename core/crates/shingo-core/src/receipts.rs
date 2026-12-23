//! Receipts for what others sent, and what we read, played or opened here
//! for our other devices to know. They wait in the database until we're
//! connected, go out together and are tried for a day, like
//! Signal-Desktop's jobs for them (`ts/util/sendReceipts.preload.ts` and
//! `deliveryReceipt.preload.ts`, `ts/jobs/helpers/syncHelpers.preload.ts`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_core::ServiceId;
use rusqlite::params;

use crate::connection::ConnectionState;
use crate::messages::StoredMessage;
use crate::outbox::next_try;
use crate::outgoing::SendError;
use crate::proto::receipt_message;
use crate::store::{self, Store};
use crate::{Shared, account, now_millis};

/// How long they are tried, Signal-Desktop's `MAX_RETRY_TIME`.
const MAX_AGE: u64 = 24 * 60 * 60 * 1000;
/// How many go in one message, its `CHUNK_SIZE`.
const BATCH: usize = 100;
/// Those that come in this time go together, as in its
/// `deliveryReceiptBatcher`.
const WAIT: Duration = Duration::from_millis(500);
const IDLE: u64 = 60 * 60 * 1000;

/// What there is to tell about a message, and to whom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReceiptKind {
    /// Its author learns that it got here,
    Delivered,
    /// that we read it,
    Read,
    /// or that we played or opened it.
    Viewed,
    /// Our other devices learn that we read it, or the reactions to it,
    ReadSync,
    /// played it,
    ViewedSync,
    /// or opened a view-once photo or video.
    ViewOnceOpenSync,
}

impl ReceiptKind {
    const ALL: [Self; 6] = [
        Self::Delivered,
        Self::Read,
        Self::Viewed,
        Self::ReadSync,
        Self::ViewedSync,
        Self::ViewOnceOpenSync,
    ];

    fn column(self) -> i64 {
        self as i64
    }

    fn from_column(column: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.column() == column)
    }

    fn for_author(self) -> bool {
        matches!(self, Self::Delivered | Self::Read | Self::Viewed)
    }

    fn batch(self) -> usize {
        if self == Self::ViewOnceOpenSync { 1 } else { BATCH }
    }
}

/// Receipts that go in one message.
#[derive(Debug, PartialEq)]
struct Due {
    ids: Vec<i64>,
    kind: ReceiptKind,
    conversation_id: String,
    /// The messages, by author and time.
    messages: Vec<(String, u64)>,
    attempts: u32,
}

/// Queues receipts for messages in a chat, by author and time.
pub(crate) fn queue(
    connection: &rusqlite::Connection,
    kind: ReceiptKind,
    conversation_id: &str,
    messages: &[(String, u64)],
    now: u64,
) -> rusqlite::Result<()> {
    let mut statement = connection.prepare_cached(
        "INSERT OR IGNORE INTO receipts_to_send
            (kind, conversation_id, author, sent_at, queued_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (author, sent_at) in messages {
        statement.execute(params![
            kind.column(),
            conversation_id,
            author,
            *sent_at as i64,
            now as i64
        ])?;
    }
    Ok(())
}

impl Store {
    pub fn queue_receipt(
        &self,
        kind: ReceiptKind,
        conversation_id: &str,
        author: &str,
        sent_at: u64,
    ) -> store::Result<()> {
        let message = [(author.to_owned(), sent_at)];
        queue(&self.connection(), kind, conversation_id, &message, now_millis())?;
        Ok(())
    }

    /// What's to send now, put together. That messages got here waits
    /// until all of them did, like Signal-Desktop's
    /// `deliveryReceiptQueue`.
    fn receipts_due(&self, now: u64, caught_up: bool) -> store::Result<Vec<Due>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id, kind, conversation_id, author, sent_at, attempts FROM receipts_to_send
             WHERE retry_at <= ?1 AND (?2 OR kind != ?3) ORDER BY id",
        )?;
        let mut rows =
            statement.query(params![now as i64, caught_up, ReceiptKind::Delivered.column()])?;
        let mut due = Vec::<Due>::new();
        // The one being filled for each kind and recipient.
        let mut open = HashMap::<(ReceiptKind, String, String), usize>::new();
        while let Some(row) = rows.next()? {
            let Some(kind) = ReceiptKind::from_column(row.get(1)?) else {
                continue;
            };
            let conversation_id: String = row.get(2)?;
            let author: String = row.get(3)?;
            let key = if kind.for_author() {
                (kind, conversation_id.clone(), author.clone())
            } else {
                (kind, String::new(), String::new())
            };
            let index = match open.get(&key) {
                Some(&index) if due[index].ids.len() < kind.batch() => index,
                _ => {
                    due.push(Due {
                        ids: Vec::new(),
                        kind,
                        conversation_id,
                        messages: Vec::new(),
                        attempts: 0,
                    });
                    open.insert(key, due.len() - 1);
                    due.len() - 1
                }
            };
            let batch = &mut due[index];
            batch.ids.push(row.get(0)?);
            batch.messages.push((author, row.get::<_, i64>(4)? as u64));
            batch.attempts = batch.attempts.max(row.get(5)?);
        }
        Ok(due)
    }

    fn finish_receipts(&self, ids: &[i64]) -> store::Result<()> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        for id in ids {
            transaction
                .prepare_cached("DELETE FROM receipts_to_send WHERE id = ?1")?
                .execute([id])?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn retry_receipts(&self, ids: &[i64], at: u64) -> store::Result<()> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        for id in ids {
            transaction
                .prepare_cached(
                    "UPDATE receipts_to_send SET attempts = attempts + 1, retry_at = ?2
                     WHERE id = ?1",
                )?
                .execute(params![id, at as i64])?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// When there's something to send next.
    fn next_receipt(&self, caught_up: bool) -> store::Result<Option<u64>> {
        let at: Option<i64> = self.connection().query_row(
            "SELECT MIN(retry_at) FROM receipts_to_send WHERE ?1 OR kind != ?2",
            params![caught_up, ReceiptKind::Delivered.column()],
            |row| row.get(0),
        )?;
        Ok(at.map(|at| at as u64))
    }

    /// Gives up on what was queued before `before`.
    fn drop_old_receipts(&self, before: u64) -> store::Result<()> {
        self.connection()
            .execute("DELETE FROM receipts_to_send WHERE queued_at < ?1", [before as i64])?;
        Ok(())
    }
}

impl Shared {
    /// We played a message or opened its photo or video here: its author
    /// learns of it, and our other devices.
    pub(crate) fn queue_viewed(&self, message: &StoredMessage, sync: ReceiptKind) {
        let StoredMessage { conversation_id, author, sent_at, .. } = message;
        let queued = self
            .store
            .queue_receipt(sync, conversation_id, author, *sent_at)
            .and_then(|()| {
                if message.outgoing || !self.store.is_accepted(conversation_id)? {
                    return Ok(());
                }
                self.store.queue_receipt(ReceiptKind::Viewed, conversation_id, author, *sent_at)
            });
        if let Err(error) = queued {
            log::error!("database error: {error}");
        }
        self.wanted.receipts.notify_one();
    }

    /// Sends what's queued while a session runs.
    pub(crate) async fn run_receipts(self: Arc<Self>) {
        loop {
            let mut wait = IDLE;
            if let Some(chat) = self.chat.read().await.clone() {
                match self.send_receipts(&chat).await {
                    Ok(next) => {
                        wait = next.map_or(IDLE, |at| {
                            at.saturating_sub(now_millis()).clamp(1, IDLE)
                        });
                    }
                    Err(error) => log::error!("database error: {error}"),
                }
            }
            tokio::select! {
                () = self.wanted.receipts.notified() => tokio::time::sleep(WAIT).await,
                () = tokio::time::sleep(Duration::from_millis(wait)) => {}
            }
        }
    }

    /// Returns when there's more to send.
    async fn send_receipts(
        &self,
        chat: &AuthenticatedChatConnection,
    ) -> store::Result<Option<u64>> {
        let now = now_millis();
        self.store.drop_old_receipts(now.saturating_sub(MAX_AGE))?;
        let caught_up =
            *self.connection_state.lock().expect("not poisoned") == ConnectionState::Online;
        for due in self.store.receipts_due(now, caught_up)? {
            match self.send_batch(chat, &due).await {
                Ok(()) => self.store.finish_receipts(&due.ids)?,
                // Signal-Desktop doesn't wait for the user to agree to a
                // changed key here.
                Err(error) if error.may_pass() && !matches!(error, SendError::Untrusted) => {
                    log::warn!("receipts wait for another try: {error}");
                    let at = now_millis() + next_try(due.attempts + 1, &error);
                    self.store.retry_receipts(&due.ids, at)?;
                }
                Err(error) => {
                    log::warn!("receipts can't be sent: {error}");
                    self.store.finish_receipts(&due.ids)?;
                }
            }
        }
        self.store.next_receipt(caught_up)
    }

    async fn send_batch(
        &self,
        chat: &AuthenticatedChatConnection,
        due: &Due,
    ) -> Result<(), SendError> {
        use receipt_message::Type;

        let outgoing = self
            .outgoing
            .lock()
            .expect("not poisoned")
            .clone()
            .ok_or(SendError::Offline)?;
        let (author, sent_at) = due.messages.first().ok_or(SendError::BadRecipient)?;
        let kind = match due.kind {
            ReceiptKind::Delivered => Type::Delivery,
            ReceiptKind::Read => Type::Read,
            ReceiptKind::Viewed => Type::Viewed,
            ReceiptKind::ReadSync => {
                let _queue = self.send_queue.lock().await;
                return outgoing.send_read_sync(chat, &due.messages).await;
            }
            ReceiptKind::ViewedSync => {
                let _queue = self.send_queue.lock().await;
                return outgoing.send_viewed_sync(chat, &due.messages).await;
            }
            ReceiptKind::ViewOnceOpenSync => {
                let _queue = self.send_queue.lock().await;
                return outgoing.send_view_once_open_sync(chat, author, *sent_at).await;
            }
        };
        let enabled = kind == Type::Delivery
            || self
                .account()
                .is_some_and(|account| account::read_receipts(&self.store, &account));
        if !enabled {
            log::info!("read receipts are turned off for this account, not sending them");
            return Ok(());
        }
        if self.store.is_blocked(author)? || self.store.is_blocked(&due.conversation_id)? {
            return Ok(());
        }
        let to = ServiceId::parse_from_service_id_string(author).ok_or(SendError::BadRecipient)?;
        let master_key = self.store.group(&due.conversation_id)?.map(|group| group.master_key);
        let timestamps = due.messages.iter().map(|(_, sent_at)| *sent_at).collect();
        let _queue = self.send_queue.lock().await;
        outgoing
            .send_receipt(
                chat,
                to,
                timestamps,
                kind,
                &due.conversation_id,
                master_key.as_deref(),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::{OUR_ACI, Us, a_moment, until};
    use crate::messages::{ConversationKind, MessageStatus, NewMessage};
    use crate::proto;
    use crate::proto::content::Content;

    impl Us {
        /// Someone wrote in a chat.
        fn wrote(&self, chat: &str, author: &str, sent_at: u64) -> i64 {
            self.shared
                .store
                .insert_message(&NewMessage {
                    conversation_id: chat,
                    author,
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

        fn receive_receipts(&self, enabled: bool) {
            account::set_read_receipts(&self.shared.store, enabled).unwrap();
        }

        fn read(&self, chat: &str, until: Option<i64>) {
            self.shared.store.mark_read(chat, until).unwrap();
            self.shared.wanted.receipts.notify_one();
        }

        /// The receipts someone got from us, one list for each message.
        fn receipts(&self, who: &str) -> Vec<(receipt_message::Type, Vec<u64>)> {
            self.server
                .inbox(who)
                .into_iter()
                .filter_map(|received| match received.content.content {
                    Some(Content::ReceiptMessage(receipt)) => {
                        Some((receipt.r#type(), receipt.timestamp))
                    }
                    _ => None,
                })
                .collect()
        }

        /// What our phone learned from us.
        fn synced(&self) -> Vec<proto::SyncMessage> {
            self.server
                .inbox(OUR_ACI)
                .into_iter()
                .filter_map(|received| match received.content.content {
                    Some(Content::SyncMessage(sync)) => Some(sync),
                    _ => None,
                })
                .collect()
        }

        /// Those of one kind, in however many messages they came.
        fn told(&self, who: &str, kind: receipt_message::Type) -> Vec<u64> {
            self.receipts(who)
                .into_iter()
                .filter(|(told, _)| *told == kind)
                .flat_map(|(_, times)| times)
                .collect()
        }

        fn synced_reads(&self) -> Vec<(String, u64)> {
            self.synced()
                .into_iter()
                .flat_map(|sync| sync.read)
                .map(|read| (read.sender_aci().to_owned(), read.timestamp()))
                .collect()
        }

        fn waiting(&self) -> usize {
            self.shared.store.receipts_due(u64::MAX / 4, true).unwrap().len()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_we_read_offline_is_told_once_connected() {
        let us = Us::new();
        us.receive_receipts(true);
        let alice = us.meet(1);
        us.shared.store.accept(&alice).unwrap();
        us.wrote(&alice, &alice, 100);
        let second = us.wrote(&alice, &alice, 200);
        us.wrote(&alice, &alice, 300);
        // Up to the second.
        us.read(&alice, Some(second));
        let chat = us.shared.store.conversation(&alice).unwrap().unwrap();
        assert_eq!(chat.unread, 1);
        a_moment().await;

        let us = us.restart();
        us.connect().await;
        until(|| us.waiting() == 0).await;
        assert_eq!(us.receipts(&alice), [(receipt_message::Type::Read, vec![100, 200])]);
        assert_eq!(us.synced_reads(), [(alice.clone(), 100), (alice.clone(), 200)]);
        // Each once.
        us.read(&alice, None);
        until(|| us.receipts(&alice).len() == 2).await;
        until(|| us.waiting() == 0).await;
        assert_eq!(us.receipts(&alice)[1], (receipt_message::Type::Read, vec![300]));
        assert_eq!(us.synced_reads().len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn who_asks_to_write_learns_what_we_read_once_accepted() {
        let us = Us::new();
        us.receive_receipts(true);
        let alice = us.meet(1);
        us.connect().await;
        us.wrote(&alice, &alice, 100);
        let edited = us.wrote(&alice, &alice, 200);
        us.shared.store.edit_message(edited, "hello", &[], 210).unwrap();
        us.read(&alice, None);
        us.wrote(&alice, &alice, 300);
        until(|| us.synced_reads().len() == 3).await;
        until(|| us.waiting() == 0).await;
        assert!(us.receipts(&alice).is_empty());

        let accept = || {
            let shared = us.shared.clone();
            shared.answer_message_request(alice.clone(), crate::MessageRequestAnswer::Accept)
        };
        accept().await;
        until(|| us.receipts(&alice).len() == 1).await;
        assert_eq!(us.receipts(&alice), [(receipt_message::Type::Read, vec![100, 210])]);
        // Only the first time.
        accept().await;
        us.read(&alice, None);
        until(|| us.receipts(&alice).len() == 2).await;
        until(|| us.waiting() == 0).await;
        assert_eq!(us.receipts(&alice)[1], (receipt_message::Type::Read, vec![300]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_is_told_author_by_author() {
        let us = Us::new();
        us.receive_receipts(true);
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        us.shared.store.accept(&group).unwrap();
        us.connect().await;
        for sent_at in 0..150 {
            us.wrote(&group, &alice, 1000 + sent_at);
        }
        us.wrote(&group, &bob, 1050);
        us.read(&group, None);
        until(|| us.waiting() == 0).await;
        // A hundred in a message at most.
        let hers = us.receipts(&alice);
        assert!(hers.iter().all(|(_, times)| times.len() <= BATCH));
        assert_eq!(us.told(&alice, receipt_message::Type::Read).len(), 150);
        assert_eq!(us.receipts(&bob), [(receipt_message::Type::Read, vec![1050])]);
        assert_eq!(us.synced_reads().len(), 151);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_our_devices_learn_what_others_shouldnt() {
        let us = Us::new();
        us.receive_receipts(false);
        let (alice, bob) = (us.meet(1), us.meet(2));
        us.shared.store.accept(&alice).unwrap();
        us.connect().await;
        // Read receipts are off,
        us.wrote(&alice, &alice, 100);
        us.read(&alice, None);
        until(|| us.synced_reads().len() == 1).await;
        until(|| us.waiting() == 0).await;
        // or it's a message request.
        us.receive_receipts(true);
        us.wrote(&bob, &bob, 200);
        us.read(&bob, None);
        until(|| us.synced_reads().len() == 2).await;
        until(|| us.waiting() == 0).await;
        assert!(us.receipts(&alice).is_empty() && us.receipts(&bob).is_empty());
    }

    /// That messages got here is told whatever the settings, once all of
    /// them did.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_is_confirmed_once_caught_up() {
        let us = Us::new();
        us.receive_receipts(false);
        let alice = us.meet(1);
        us.connect().await;
        for sent_at in [100, 200] {
            us.shared
                .store
                .queue_receipt(ReceiptKind::Delivered, &alice, &alice, sent_at)
                .unwrap();
            us.shared.wanted.receipts.notify_one();
        }
        a_moment().await;
        a_moment().await;
        assert!(us.receipts(&alice).is_empty());
        us.catch_up();
        until(|| !us.receipts(&alice).is_empty()).await;
        assert_eq!(us.told(&alice, receipt_message::Type::Delivery), [100, 200]);
        // She can ask for it again when it doesn't decrypt.
        let receipt = us.server.inbox(&alice).pop().unwrap();
        until(|| us.shared.store.logged_for(&alice, receipt.timestamp).unwrap().is_some()).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_played_and_opened_is_told() {
        let us = Us::new();
        us.receive_receipts(true);
        let alice = us.meet(1);
        us.shared.store.accept(&alice).unwrap();
        us.connect().await;
        let voice = us.wrote(&alice, &alice, 100);
        us.shared.mark_viewed(voice);
        us.shared.mark_viewed(voice);
        let photo = us.wrote(&alice, &alice, 200);
        us.shared.store.mark_view_once(photo).unwrap();
        us.shared.open_view_once(photo);
        until(|| us.waiting() == 0).await;
        assert_eq!(us.told(&alice, receipt_message::Type::Viewed), [100, 200]);
        let synced = us.synced();
        let viewed: Vec<_> = synced.iter().flat_map(|sync| &sync.viewed).collect();
        assert_eq!(viewed.len(), 1);
        assert_eq!((viewed[0].sender_aci(), viewed[0].timestamp()), (alice.as_str(), 100));
        assert!(synced.iter().any(|sync| matches!(
            &sync.content,
            Some(proto::sync_message::Content::ViewOnceOpen(open)) if open.timestamp() == 200
        )));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn receipts_are_tried_for_a_day() {
        let us = Us::new();
        us.receive_receipts(true);
        let (alice, bob) = (us.meet(1), us.meet(2));
        us.shared.store.accept(&alice).unwrap();
        us.shared.store.accept(&bob).unwrap();
        us.server.refuse(&alice, 500, &[]);
        us.server.refuse(&bob, 404, &[]);
        us.connect().await;
        us.wrote(&alice, &alice, 100);
        us.wrote(&bob, &bob, 200);
        us.read(&alice, None);
        us.read(&bob, None);
        until(|| us.server.tries(&alice) >= 2).await;
        // Someone who left Signal gets none.
        until(|| us.waiting() == 1).await;
        us.server.accept(&alice);
        until(|| us.receipts(&alice).len() == 1).await;
        until(|| us.waiting() == 0).await;

        us.disconnect().await;
        us.wrote(&alice, &alice, 300);
        us.read(&alice, None);
        let yesterday = now_millis() - MAX_AGE - 1;
        us.shared
            .store
            .connection()
            .execute("UPDATE receipts_to_send SET queued_at = ?1", [yesterday as i64])
            .unwrap();
        us.connect().await;
        until(|| us.waiting() == 0).await;
        a_moment().await;
        assert_eq!(us.receipts(&alice).len(), 1);
    }

    /// Unlike a message, they don't wait for the user to agree to a new key.
    #[tokio::test(flavor = "multi_thread")]
    async fn receipts_dont_ask_about_changed_keys() {
        let us = Us::new();
        us.receive_receipts(true);
        let alice = us.meet(1);
        us.shared.store.accept(&alice).unwrap();
        us.connect().await;
        let id = us.write(&alice, "hello");
        us.settles_as(id, MessageStatus::Sent).await;
        us.server.register(&alice, crate::fake_server::key(), &[1]);
        us.wrote(&alice, &alice, 100);
        us.read(&alice, None);
        until(|| us.waiting() == 0).await;
        assert!(us.receipts(&alice).is_empty());
        assert!(!us.held_up(&alice));
    }

    #[test]
    fn kinds_keep_their_columns() {
        for (index, kind) in ReceiptKind::ALL.into_iter().enumerate() {
            assert_eq!(kind.column(), index as i64);
            assert_eq!(ReceiptKind::from_column(kind.column()), Some(kind));
        }
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        store.queue_receipt(ReceiptKind::Read, "them", "them", 1).unwrap();
        store.queue_receipt(ReceiptKind::Read, "them", "them", 1).unwrap();
        store.queue_receipt(ReceiptKind::Viewed, "them", "them", 1).unwrap();
        assert_eq!(store.receipts_due(now_millis(), true).unwrap().len(), 2);
    }
}
