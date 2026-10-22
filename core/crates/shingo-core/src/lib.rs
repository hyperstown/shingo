//! Shingo's Signal service layer. Everything that talks to the Signal
//! servers or touches account state lives here; the UI only sends
//! [`Command`]s and receives [`Event`]s.

mod account;
mod cdn;
mod connection;
#[cfg(feature = "dev")]
pub mod dev;
mod crypto;
mod encoding;
mod messages;
mod net;
mod outgoing;
mod profiles;
mod proto;
mod protocol_store;
mod provisioning;
mod receiver;
mod store;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_protocol::IdentityKeyPair;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::account::Account;
use crate::connection::ConnectionState;
use crate::messages::{Conversation, Message};
use crate::net::Network;
use crate::outgoing::{Outgoing, SendError};
use crate::protocol_store::ProtocolStore;
use crate::receiver::Receiver;
use crate::store::{IdentityKind, Store};

pub trait Waker: Send + Sync {
    fn wake(&self);
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    StartLinking {
        device_name: String,
    },
    CancelLinking,
    LoadConversations,
    LoadMessages {
        conversation_id: String,
        before_id: Option<i64>,
        limit: u32,
    },
    MarkRead {
        conversation_id: String,
    },
    SendText {
        conversation_id: String,
        body: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountInfo {
    pub aci: String,
    pub number: Option<String>,
    pub device_id: u32,
    pub device_name: String,
}

impl From<&Account> for AccountInfo {
    fn from(account: &Account) -> Self {
        Self {
            aci: account.aci.clone(),
            number: account.number.clone(),
            device_id: account.device_id,
            device_name: account.device_name.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Sent once at startup: whether we still have to link to a phone.
    NeedsLinking,
    LinkUrl { url: String },
    LinkFailed { expired: bool, reason: String },
    Linked { account: AccountInfo },
    /// Our own name and avatar, from the cache first and then the server.
    SelfProfile {
        name: Option<String>,
        number: Option<String>,
        #[serde(with = "serde_bytes")]
        avatar: Option<Vec<u8>>,
    },
    ConnectionState { state: ConnectionState },
    Conversations { conversations: Vec<Conversation> },
    ConversationUpdated { conversation: Conversation },
    Messages {
        conversation_id: String,
        before_id: Option<i64>,
        messages: Vec<Message>,
    },
    MessageAdded { message: Message },
    MessageUpdated { message: Message },
    SendFailed { message_id: i64, reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("tokio runtime: {0}")]
    Runtime(std::io::Error),
    #[error("data directory: {0}")]
    DataDir(std::io::Error),
    #[error("database: {0}")]
    Store(#[from] store::StoreError),
}

struct EventQueue {
    events: Mutex<VecDeque<Event>>,
    waker: Arc<dyn Waker>,
}

impl EventQueue {
    fn push(&self, event: Event) {
        let was_empty = {
            let mut events = self.events.lock().expect("not poisoned");
            let was_empty = events.is_empty();
            events.push_back(event);
            was_empty
        };
        if was_empty {
            self.waker.wake();
        }
    }
}

struct Shared {
    runtime: tokio::runtime::Handle,
    queue: EventQueue,
    network: Network,
    store: Arc<Store>,
    chat: tokio::sync::RwLock<Option<Arc<AuthenticatedChatConnection>>>,
    connection_state: Mutex<ConnectionState>,
    session: Mutex<Option<JoinHandle<()>>>,
    outgoing: Mutex<Option<Arc<Outgoing>>>,
    /// Sends go out one at a time, in the order the user wrote them.
    send_queue: tokio::sync::Mutex<()>,
    profiles_wanted: tokio::sync::Notify,
}

const SELF_PROFILE_ITEM: &str = "self_profile";

#[derive(Default, Serialize, Deserialize)]
struct SelfProfile {
    name: Option<String>,
}

impl Shared {
    fn self_profile_event(&self, account: &Account) -> Event {
        let profile: SelfProfile = self
            .store
            .item(SELF_PROFILE_ITEM)
            .ok()
            .flatten()
            .unwrap_or_default();
        let avatar = self.store.avatar(&account.aci).ok().flatten();
        Event::SelfProfile {
            name: profile.name,
            number: account.number.clone(),
            avatar: avatar.map(|(_, image)| image),
        }
    }

    async fn refresh_self_profile(&self, account: &Account) -> bool {
        let Some(chat) = self.chat.read().await.clone() else {
            return false;
        };
        let Some(aci) = libsignal_core::Aci::parse_from_service_id_string(&account.aci) else {
            return true;
        };
        let profile = match profiles::fetch(&chat, aci, &account.profile_key).await {
            Ok(profile) => profile,
            Err(error) => {
                log::warn!("failed to fetch our profile: {error}");
                return false;
            }
        };
        let cached = self.store.avatar(&account.aci).ok().flatten();
        let avatar_result = match (&profile.avatar, &cached) {
            (Some(path), Some((cached_path, _))) if path == cached_path => Ok(()),
            (Some(path), _) => match profiles::download_avatar(path, &account.profile_key).await {
                Ok(image) => self.store.set_avatar(&account.aci, Some((path, &image))),
                Err(error) => {
                    log::warn!("failed to download our avatar: {error}");
                    Ok(())
                }
            },
            (None, _) => self.store.set_avatar(&account.aci, None),
        };
        let saved = avatar_result.and_then(|()| {
            self.store.put_item(
                SELF_PROFILE_ITEM,
                &SelfProfile {
                    name: profile.name,
                },
            )
        });
        if let Err(error) = saved {
            log::error!("failed to store our profile: {error}");
        }
        self.queue.push(self.self_profile_event(account));
        true
    }

    /// Fetches names for conversations whose profile key we haven't used
    /// yet, whenever woken through `profiles_wanted`. Our own profile is
    /// refreshed once per session.
    async fn refresh_profiles(self: Arc<Self>, account: Account) {
        let mut self_refreshed = false;
        loop {
            self.profiles_wanted.notified().await;
            if !self_refreshed {
                self_refreshed = self.refresh_self_profile(&account).await;
            }
            let pending = match self.store.profiles_to_fetch() {
                Ok(pending) => pending,
                Err(error) => {
                    log::error!("database error: {error}");
                    continue;
                }
            };
            for (id, key) in pending {
                let Some(chat) = self.chat.read().await.clone() else {
                    break;
                };
                let Some(aci) = libsignal_core::Aci::parse_from_service_id_string(&id) else {
                    continue;
                };
                let name = match profiles::fetch(&chat, aci, &key).await {
                    Ok(profile) => profile.name,
                    Err(profiles::ProfileError::Server(error)) => {
                        log::warn!("profile fetch failed: {error}");
                        continue;
                    }
                    Err(error) => {
                        log::info!("no profile name: {error}");
                        None
                    }
                };
                let result = self
                    .store
                    .set_profile_name(&id, name.as_deref(), &key)
                    .and_then(|()| self.store.conversation(&id));
                if let Ok(Some(conversation)) = result {
                    self.queue.push(Event::ConversationUpdated { conversation });
                }
            }
        }
    }

    async fn send_text(self: Arc<Self>, conversation_id: String, body: String) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            log::error!("can't send before linking");
            return;
        };
        let _queue = self.send_queue.lock().await;
        let message = match outgoing.prepare_text(&conversation_id, &body) {
            Ok(message) => message,
            Err(error) => {
                log::error!("failed to store outgoing message: {error}");
                return;
            }
        };
        self.queue.push(Event::MessageAdded {
            message: message.clone(),
        });
        if let Ok(Some(conversation)) = self.store.conversation(&conversation_id) {
            self.queue.push(Event::ConversationUpdated { conversation });
        }

        let chat = self.chat.read().await.clone();
        let result = match chat {
            Some(chat) => outgoing.send_text(&chat, &message).await,
            None => Err(SendError::Offline),
        };
        let status = match &result {
            Ok(()) => messages::MessageStatus::Sent,
            Err(_) => messages::MessageStatus::Failed,
        };
        match outgoing.finish(&message, status) {
            Ok(message) => self.queue.push(Event::MessageUpdated { message }),
            Err(error) => log::error!("failed to update message status: {error}"),
        }
        if let Err(error) = result {
            log::error!("failed to send message: {error}");
            self.queue.push(Event::SendFailed {
                message_id: message.id,
                reason: error.to_string(),
            });
        }
    }

    /// Connects to the chat service as our linked device and starts
    /// receiving messages.
    fn start_session(self: &Arc<Self>, account: Account) {
        let stores = (|| {
            let aci = IdentityKeyPair::try_from(account.aci_identity.as_slice()).ok()?;
            let aci = ProtocolStore::new(
                self.store.clone(),
                IdentityKind::Aci,
                aci,
                account.registration_id,
            );
            let pni = match (&account.pni_identity, account.pni_registration_id) {
                (Some(identity), Some(registration_id)) => Some(ProtocolStore::new(
                    self.store.clone(),
                    IdentityKind::Pni,
                    IdentityKeyPair::try_from(identity.as_slice()).ok()?,
                    registration_id,
                )),
                _ => None,
            };
            Some((aci, pni))
        })();
        let Some((aci_store, pni_store)) = stores else {
            log::error!("stored identity keys are corrupt");
            return;
        };
        *self.outgoing.lock().expect("not poisoned") = Some(Arc::new(Outgoing::new(
            self.store.clone(),
            aci_store.clone(),
            &account,
        )));
        let receiver = Arc::new(Receiver::new(
            self.store.clone(),
            &account,
            aci_store,
            pni_store,
        ));
        let shared = self.clone();
        let task = self.runtime.spawn(async move {
            let profiles = tokio::spawn(shared.clone().refresh_profiles(account.clone()));
            connection::run(shared, account, receiver).await;
            profiles.abort();
        });
        if let Some(previous) = self.session.lock().expect("not poisoned").replace(task) {
            previous.abort();
        }
    }


    fn set_connection_state(&self, state: ConnectionState) {
        let changed = {
            let mut current = self.connection_state.lock().expect("not poisoned");
            std::mem::replace(&mut *current, state) != state
        };
        if changed {
            self.queue.push(Event::ConnectionState { state });
        }
    }

    fn push_result<T>(&self, result: Result<T, store::StoreError>, event: impl FnOnce(T) -> Event) {
        match result {
            Ok(value) => self.queue.push(event(value)),
            Err(error) => log::error!("database error: {error}"),
        }
    }
}

pub struct Core {
    runtime: tokio::runtime::Runtime,
    shared: Arc<Shared>,
    linking: Mutex<Option<JoinHandle<()>>>,
}

impl Core {
    pub fn start(data_dir: PathBuf, waker: Arc<dyn Waker>) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name("shingo-core")
            .enable_all()
            .build()
            .map_err(StartError::Runtime)?;
        std::fs::create_dir_all(&data_dir).map_err(StartError::DataDir)?;
        let store = Arc::new(Store::open(&data_dir.join("shingo.db"))?);
        let account = Account::load(&store)?;

        let network = {
            let _entered = runtime.enter();
            Network::new()
        };
        let shared = Arc::new(Shared {
            runtime: runtime.handle().clone(),
            queue: EventQueue {
                events: Mutex::new(VecDeque::new()),
                waker,
            },
            network,
            store,
            chat: tokio::sync::RwLock::new(None),
            connection_state: Mutex::new(ConnectionState::Offline),
            session: Mutex::new(None),
            outgoing: Mutex::new(None),
            send_queue: tokio::sync::Mutex::new(()),
            profiles_wanted: tokio::sync::Notify::new(),
        });
        let core = Self {
            runtime,
            shared,
            linking: Mutex::new(None),
        };
        match account {
            Some(account) => {
                core.shared.queue.push(Event::Linked {
                    account: (&account).into(),
                });
                core.shared
                    .queue
                    .push(core.shared.self_profile_event(&account));
                if std::env::var_os("SHINGO_OFFLINE").is_some() {
                    log::warn!("SHINGO_OFFLINE is set, not connecting");
                } else {
                    core.shared.start_session(account);
                }
            }
            None => core.shared.queue.push(Event::NeedsLinking),
        }
        Ok(core)
    }

    pub fn send(&self, command: Command) {
        match command {
            Command::StartLinking { device_name } => self.start_linking(device_name),
            Command::CancelLinking => self.cancel_linking(),
            Command::LoadConversations => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    shared.push_result(shared.store.conversations(), |conversations| {
                        Event::Conversations { conversations }
                    });
                });
            }
            Command::LoadMessages {
                conversation_id,
                before_id,
                limit,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let messages = shared.store.messages(&conversation_id, before_id, limit);
                    shared.push_result(messages, |messages| Event::Messages {
                        conversation_id,
                        before_id,
                        messages,
                    });
                });
            }
            Command::SendText {
                conversation_id,
                body,
            } => {
                self.runtime
                    .spawn(self.shared.clone().send_text(conversation_id, body));
            }
            Command::MarkRead { conversation_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let result = shared
                        .store
                        .mark_read(&conversation_id)
                        .and_then(|()| shared.store.conversation(&conversation_id));
                    if let Ok(Some(conversation)) = result {
                        shared.queue.push(Event::ConversationUpdated { conversation });
                    }
                });
            }
        }
    }

    pub fn take_events(&self) -> Vec<Event> {
        self.shared
            .queue
            .events
            .lock()
            .expect("not poisoned")
            .drain(..)
            .collect()
    }

    fn start_linking(&self, device_name: String) {
        self.cancel_linking();
        let shared = self.shared.clone();
        let task = self.runtime.spawn(async move {
            let queue = &shared.queue;
            let message = provisioning::provision(&shared.network, |url| {
                queue.push(Event::LinkUrl { url });
            })
            .await;
            let result = match message {
                Ok(message) => {
                    account::link_device(&shared.network, &shared.store, message, &device_name)
                        .await
                        .map_err(|error| (false, error.to_string()))
                }
                Err(provisioning::ProvisioningError::Expired) => {
                    Err((true, "the QR code expired".to_owned()))
                }
                Err(error) => Err((false, error.to_string())),
            };
            match result {
                Ok(account) => {
                    queue.push(Event::Linked {
                        account: (&account).into(),
                    });
                    queue.push(shared.self_profile_event(&account));
                    shared.start_session(account);
                }
                Err((expired, reason)) => {
                    log::error!("linking failed: {reason}");
                    queue.push(Event::LinkFailed { expired, reason });
                }
            }
        });
        *self.linking.lock().expect("not poisoned") = Some(task);
    }

    fn cancel_linking(&self) {
        if let Some(task) = self.linking.lock().expect("not poisoned").take() {
            task.abort();
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.cancel_linking();
        if let Some(session) = self.shared.session.lock().expect("not poisoned").take() {
            session.abort();
        }
    }
}
