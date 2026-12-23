//! What happens when this device isn't the account's anymore: the user took
//! it off on the phone, or moved the account to another one. What's here
//! stays to be read, while all that made us that device goes, like
//! Signal-Desktop's `unlinkAndDisconnect` (`ts/background.preload.ts`) with
//! its `removeAllConfiguration` (`ts/sql/Server.node.ts`). Linked to the
//! same account again, Shingo goes on with the same chats.

use std::sync::Arc;

use libsignal_bridge_types::net::chat::BridgeChatConnection as _;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::account::{self, Account};
use crate::connection::ConnectionState;
use crate::outgoing::SendError;
use crate::store::{self, Store};
use crate::{AccountInfo, Shared, messages, storage};

const FORMER_ITEM: &str = "former_account";

/// Where a device's keys, sessions and queues are. The other tables have
/// what the user sees.
const DEVICE_TABLES: [&str; 17] = [
    "decryption_errors",
    "early_changes",
    "early_receipts",
    "group_send_endorsements",
    "kyber_base_keys",
    "kyber_prekeys",
    "prekeys",
    "receipts_to_send",
    "send_log",
    "send_log_recipients",
    "sender_key_devices",
    "sender_key_info",
    "sender_keys",
    "sessions",
    "signed_prekeys",
    "undelivered",
    "unprocessed",
];

/// The items that stay, from Signal-Desktop's
/// `STORAGE_KEYS_TO_PRESERVE_AFTER_UNLINK`: settings and our profile.
const KEPT_ITEMS: [&str; 10] = [
    account::DEFAULT_TIMER_ITEM,
    account::REACTION_NOTIFICATIONS_ITEM,
    crate::SELF_PROFILE_ITEM,
    messages::KEEP_MUTED_ARCHIVED_ITEM,
    messages::NOTIFY_WHILE_MUTED_ITEMS[0],
    messages::NOTIFY_WHILE_MUTED_ITEMS[1],
    messages::NOTIFY_WHILE_MUTED_ITEMS[2],
    storage::PHONE_PINS_ITEM,
    storage::PREFERRED_REACTIONS_ITEM,
    storage::SHARE_PHONE_NUMBER_ITEM,
];

/// The account this device was linked to, whose chats are here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Former {
    pub aci: String,
    pub pni: Option<String>,
    pub number: Option<String>,
    pub device_id: u32,
    pub device_name: String,
}

impl From<&Account> for Former {
    fn from(account: &Account) -> Self {
        Self {
            aci: account.aci.clone(),
            pni: account.pni.clone(),
            number: account.number.clone(),
            device_id: account.device_id,
            device_name: account.device_name.clone(),
        }
    }
}

impl From<&Former> for AccountInfo {
    fn from(former: &Former) -> Self {
        Self {
            aci: former.aci.clone(),
            number: former.number.clone(),
            device_id: former.device_id,
            device_name: former.device_name.clone(),
        }
    }
}

impl Former {
    pub fn load(store: &Store) -> store::Result<Option<Self>> {
        store.item(FORMER_ITEM)
    }

    /// Once there's an account again.
    pub fn remove(store: &Store) -> store::Result<()> {
        store.remove_item(FORMER_ITEM)
    }
}

impl Store {
    /// Forgets all that made us a device of the account, but whose chats
    /// are here.
    pub fn forget_device(&self, former: &Former) -> store::Result<()> {
        let _lock = self.protocol_lock();
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        for table in DEVICE_TABLES {
            transaction.execute(&format!("DELETE FROM {table}"), [])?;
        }
        let kept = KEPT_ITEMS.map(|item| format!("'{item}'")).join(", ");
        transaction.execute(&format!("DELETE FROM items WHERE key NOT IN ({kept})"), [])?;
        // Our own can be another when we're linked again.
        transaction.execute(
            "DELETE FROM identities WHERE address IN (?1, ?2)",
            params![former.aci, former.pni],
        )?;
        // Every device counts the timer's changes from here.
        transaction.execute("UPDATE conversations SET expire_timer_version = 1", [])?;
        transaction.execute(
            "INSERT INTO items (key, value) VALUES (?1, ?2)",
            params![FORMER_ITEM, serde_json::to_string(former)?],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

impl Shared {
    /// Something other than connecting showed that this device has to be
    /// linked again, which ends its session.
    pub(crate) fn give_device_up(&self, reason: &str) {
        log::error!("this device has to be linked again: {reason}");
        self.given_up.send_replace(true);
    }

    /// What goes on without being linked: messages still disappear, and
    /// files need no account to download.
    pub(crate) fn keep_house(self: &Arc<Self>, workers: &mut JoinSet<()>) {
        workers.spawn(self.clone().download_attachments());
        workers.spawn(self.clone().expire_messages());
        workers.spawn(self.clone().sweep());
        self.wanted.attachments.notify_one();
    }

    /// Until we're linked again. What's written meanwhile fails right away.
    pub(crate) async fn stay_unlinked(self: Arc<Self>) {
        let mut workers = JoinSet::new();
        self.keep_house(&mut workers);
        loop {
            self.wanted.outbox.notified().await;
            if let Err(error) = self.give_up_all(&SendError::Unlinked) {
                log::error!("database error: {error}");
            }
        }
    }

    /// The session is over, and so is being this device.
    pub(crate) async fn unlinked(self: Arc<Self>) {
        // What's being sent right now fails without the connection.
        let chat = self.chat.write().await.take();
        if let Some(chat) = chat {
            chat.disconnect().await;
        }
        let _queue = self.send_queue.lock().await;
        *self.outgoing.lock().expect("not poisoned") = None;
        let account = self.account.lock().expect("not poisoned").take();
        if let Some(account) = account {
            log::warn!("this device isn't linked anymore");
            let shared = self.clone();
            let forgetting = tokio::task::spawn_blocking(move || {
                shared.give_up_all(&SendError::Unlinked)?;
                shared.store.forget_device(&Former::from(&account))
            });
            match forgetting.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::error!("database error: {error}"),
                Err(error) => log::error!("forgetting this device failed: {error}"),
            }
        }
        self.set_connection_state(ConnectionState::Unlinked);
    }

    /// Shows what's here from when this device was linked.
    pub(crate) fn show_former(self: &Arc<Self>, former: &Former) {
        self.store.set_local_aci(&former.aci);
        if let Some(pni) = &former.pni {
            self.store.set_local_pni(pni);
        }
        self.show_account(former.into());
        self.set_connection_state(ConnectionState::Unlinked);
        if crate::offline() {
            return;
        }
        let task = self.runtime.spawn(self.clone().stay_unlinked());
        *self.session.lock().expect("not poisoned") = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::{OUR_ACI, Us, key, until};
    use crate::messages::MessageStatus;
    use crate::store::tables;

    fn rows(store: &Store, table: &str) -> u32 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        store.connection().query_row(&sql, [], |row| row.get(0)).unwrap()
    }

    /// A new table has to be in one of the lists.
    #[test]
    fn every_table_is_a_devices_or_stays() {
        const KEPT_TABLES: [&str; 20] = [
            "attachments",
            "call_links",
            "calls",
            "conversations",
            "group_members",
            "group_pending",
            "groups",
            "identities",
            "items",
            "link_previews",
            "message_revisions",
            "messages",
            "messages_to_index",
            "outbox",
            "pinned_messages",
            "poll_votes",
            "polls",
            "reactions",
            "receipts",
            "shared_contacts",
        ];
        let store = Store::open_in_memory().unwrap();
        let mut tables = tables(&store.connection()).unwrap();
        tables.sort();
        let mut known: Vec<&str> = DEVICE_TABLES.iter().chain(&KEPT_TABLES).copied().collect();
        known.sort_unstable();
        assert_eq!(tables, known);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn chats_stay_when_we_are_unlinked() {
        const CREDENTIALS: &str = "group_credentials";
        let us = Us::new();
        let (shared, store) = (&us.shared, &us.shared.store);
        let alice = us.meet(1);
        us.connect().await;
        let sent = us.write(&alice, "sent");
        us.settles_as(sent, MessageStatus::Sent).await;
        us.disconnect().await;
        let waiting = us.write(&alice, "waiting");
        store.put_item(CREDENTIALS, &"ours").unwrap();
        account::set_default_timer(store, 60).unwrap();
        account::set_read_receipts(store, true).unwrap();
        assert!(rows(store, "sessions") > 0);

        shared.clone().unlinked().await;
        assert_eq!(us.message(sent).status, MessageStatus::Sent);
        assert_eq!(us.message(waiting).status, MessageStatus::Failed);
        assert_eq!(*shared.connection_state.lock().unwrap(), ConnectionState::Unlinked);
        assert!(shared.account().is_none() && shared.outgoing.lock().unwrap().is_none());
        assert!(Account::load(store).unwrap().is_none());
        assert_eq!(Former::load(store).unwrap().unwrap().aci, OUR_ACI);
        for table in DEVICE_TABLES {
            assert_eq!(rows(store, table), 0, "{table}");
        }
        assert!(store.item::<String>(CREDENTIALS).unwrap().is_none());
        assert_eq!(account::default_timer(store), 60);
        // What linking brings again.
        assert!(store.item::<bool>("read_receipts").unwrap().is_none());
        // Our phone may have another key when we're linked again.
        assert!(store.identity(OUR_ACI).unwrap().is_none());
        assert!(store.identity(&alice).unwrap().is_some());

        // Without an account, that's all that's left to do.
        shared.clone().unlinked().await;
        assert_eq!(Former::load(store).unwrap().unwrap().aci, OUR_ACI);

        let staying = tokio::spawn(shared.clone().stay_unlinked());
        let late = us.write(&alice, "late");
        us.settles_as(late, MessageStatus::Failed).await;
        staying.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refused_keys_of_our_number_end_the_session() {
        let us = Us::new();
        us.shared
            .update_account(|account| account.pni_identity = Some(key().serialize().into_vec()))
            .unwrap();
        us.server.refuse("pni", 422, &[]);
        let worker = tokio::spawn(us.shared.clone().refresh_keys());
        us.connect().await;
        us.shared.wanted.keys.notify_one();
        until(|| *us.shared.given_up.borrow()).await;
        worker.await.unwrap();
    }
}
