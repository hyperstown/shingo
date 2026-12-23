//! A Signal server for tests, over libsignal's fake connection: people
//! with devices, whose keys it hands out and who decrypt what they get.
//! And Shingo with an account on it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::FutureExt as _;
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, FakeChatConnection};
use libsignal_core::{Aci, DeviceId};
use libsignal_net::chat::{RequestProto, ResponseProto};
use libsignal_protocol::{
    DecryptionErrorMessage, GenericSignedPreKey as _, IdentityKeyPair, InMemSignalProtocolStore,
    KyberPreKeyRecord, KyberPreKeyStore as _, PlaintextContent, PreKeySignalMessage,
    ProtocolAddress, SignalMessage, SignedPreKeyRecord, SignedPreKeyStore as _,
    message_decrypt_prekey, message_decrypt_signal,
};
use prost::Message as _;
use serde::Deserialize;
use serde_json::json;
use zkgroup::ServerSecretParams;

use crate::account::Account;
use crate::connection::ConnectionState;
use crate::messages::{ConversationKind, Message, MessageStatus};
use crate::outbox::Extras;
use crate::outgoing::Outgoing;
use crate::protocol_store::ProtocolStore;
use crate::receiver::Receiver;
use crate::sealed_sender::SealedSender;
use crate::store::{IdentityKind, Store};
use crate::{Shared, account, groups, proto};

/// The account libsignal's fake connections are for, and our device.
pub const OUR_ACI: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";
pub const OUR_DEVICE: u32 = 2;

/// The server of groups, whose changes it signs.
pub fn group_server() -> &'static ServerSecretParams {
    static SERVER: OnceLock<ServerSecretParams> = OnceLock::new();
    SERVER.get_or_init(|| ServerSecretParams::generate([4; 32]))
}

/// A change of a group as its server tells everyone in it.
pub fn group_change(
    master_key: &[u8],
    by: Aci,
    revision: u32,
    actions: proto::group_change::Actions,
) -> Vec<u8> {
    let secret = groups::secret_params(master_key).unwrap();
    let actions = proto::group_change::Actions {
        source_user_id: zkgroup::serialize(&secret.encrypt_service_id(by.into())),
        version: revision,
        ..actions
    }
    .encode_to_vec();
    proto::GroupChange {
        server_signature: group_server().sign([5; 32], &actions).to_vec(),
        actions,
        ..Default::default()
    }
    .encode_to_vec()
}

struct Device {
    store: InMemSignalProtocolStore,
    registration_id: u32,
    signed: SignedPreKeyRecord,
    kyber: KyberPreKeyRecord,
}

impl Device {
    fn new(identity: IdentityKeyPair) -> Self {
        let registration_id = rand::random::<u32>() % 16000 + 1;
        let mut store = InMemSignalProtocolStore::new(identity, registration_id).unwrap();
        let signed = account::generate_signed_prekey(&identity).unwrap();
        let kyber = account::generate_last_resort_kyber_prekey(&identity).unwrap();
        futures::executor::block_on(async {
            store.save_signed_pre_key(signed.id().unwrap(), &signed).await.unwrap();
            store.save_kyber_pre_key(kyber.id().unwrap(), &kyber).await.unwrap();
        });
        Self {
            store,
            registration_id,
            signed,
            kyber,
        }
    }
}

struct Person {
    identity: IdentityKeyPair,
    devices: BTreeMap<u32, Device>,
}

/// What someone's device got.
#[derive(Clone, Debug)]
pub struct Received {
    pub who: String,
    pub device: u32,
    pub timestamp: u64,
    pub content: proto::Content,
}

#[derive(Default)]
struct State {
    people: HashMap<String, Person>,
    received: Vec<Received>,
    /// What messages to someone, or keys of ours, are answered with
    /// instead of being taken: a status and headers.
    refused: HashMap<String, (u16, Vec<String>)>,
    /// How often a message to someone was tried.
    tries: HashMap<String, usize>,
    /// The keys we uploaded, for our ACI ("aci") or number ("pni").
    uploads: Vec<(String, serde_json::Value)>,
    /// Our answers when it asked for a captcha.
    captchas: Vec<serde_json::Value>,
    /// Our number's id, without its prefix.
    pni: Option<uuid::Uuid>,
}

#[derive(Clone, Default)]
pub struct FakeServer(Arc<Mutex<State>>);

impl FakeServer {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Someone with these devices registers, or again with a new key.
    pub fn register(&self, who: &str, identity: IdentityKeyPair, devices: &[u32]) {
        let person = Person {
            identity,
            devices: devices.iter().map(|&device| (device, Device::new(identity))).collect(),
        };
        self.state().people.insert(who.to_owned(), person);
    }

    /// Our account's number has this id.
    pub fn set_pni(&self, pni: Option<uuid::Uuid>) {
        self.state().pni = pni;
    }

    /// Answers messages to someone, our `keys` or those for our number
    /// (`pni`), or our answer to a `challenge`, with an error until
    /// `accept`. A 428 asks for a captcha.
    pub fn refuse(&self, who: &str, status: u16, headers: &[&str]) {
        let headers = headers.iter().map(|&header| header.to_owned()).collect();
        self.state().refused.insert(who.to_owned(), (status, headers));
    }

    pub fn accept(&self, who: &str) {
        self.state().refused.remove(who);
    }

    /// How often a message to someone was tried.
    pub fn tries(&self, who: &str) -> usize {
        self.state().tries.get(who).copied().unwrap_or_default()
    }

    /// Our answers when it asked for a captcha.
    pub fn captchas(&self) -> Vec<serde_json::Value> {
        self.state().captchas.clone()
    }

    /// The keys we uploaded, and for which identity.
    pub fn uploads(&self) -> Vec<(String, serde_json::Value)> {
        self.state().uploads.clone()
    }

    /// What someone's first device got, in order.
    pub fn inbox(&self, who: &str) -> Vec<Received> {
        let state = self.state();
        let first = state.people.get(who).and_then(|person| person.devices.keys().next());
        state
            .received
            .iter()
            .filter(|received| received.who == who && Some(&received.device) == first)
            .cloned()
            .collect()
    }

    /// The texts someone got.
    pub fn texts(&self, who: &str) -> Vec<String> {
        self.inbox(who)
            .into_iter()
            .filter_map(|received| match received.content.content {
                Some(proto::content::Content::DataMessage(data)) => data.body,
                _ => None,
            })
            .collect()
    }

    /// The messages we asked someone for again, as (when it was sent, by
    /// which of their devices).
    pub fn asked_for(&self, who: &str) -> Vec<(u64, u32)> {
        self.inbox(who)
            .into_iter()
            .filter_map(|received| match received.content.content {
                Some(proto::content::Content::DecryptionErrorMessage(request)) => {
                    let request = DecryptionErrorMessage::try_from(request.as_slice()).unwrap();
                    assert_eq!(received.timestamp, request.timestamp().epoch_millis());
                    Some((received.timestamp, request.device_id()))
                }
                _ => None,
            })
            .collect()
    }

    /// The sync messages our phone got.
    pub fn synced(&self) -> Vec<proto::SyncMessage> {
        self.inbox(OUR_ACI)
            .into_iter()
            .filter_map(|received| match received.content.content {
                Some(proto::content::Content::SyncMessage(sync)) => Some(sync),
                _ => None,
            })
            .collect()
    }

    /// The transcripts of what we sent that our phone got.
    pub fn transcripts(&self) -> Vec<proto::sync_message::Sent> {
        self.synced()
            .into_iter()
            .filter_map(|sync| match sync.content {
                Some(proto::sync_message::Content::Sent(sent)) => Some(sent),
                _ => None,
            })
            .collect()
    }

    /// Our connection to it, which has to be made on a runtime.
    pub fn connect(&self) -> AuthenticatedChatConnection {
        let runtime = tokio::runtime::Handle::current();
        // Which would go over gRPC otherwise.
        let over_websocket = ["MessagesSendMessage"];
        let (chat, remote) =
            FakeChatConnection::new(runtime, Box::new(|_| {}), over_websocket, []);
        let server = self.clone();
        tokio::spawn(async move {
            loop {
                // It panics when nothing comes for three seconds.
                let request = std::panic::AssertUnwindSafe(remote.receive_request())
                    .catch_unwind()
                    .await;
                match request {
                    Ok(Ok(Some(request))) => {
                        if remote.send_response(server.answer(&request)).is_err() {
                            return;
                        }
                    }
                    Ok(_) => return,
                    Err(_) => {}
                }
            }
        });
        chat.into_authenticated()
    }

    fn answer(&self, request: &RequestProto) -> ResponseProto {
        let path = request.path();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.split('/').collect();
        let (status, headers, body) = match (request.verb(), parts.as_slice()) {
            ("GET", ["", "v2", "keys", who, device]) => self.keys(who, device),
            ("GET", ["", "v2", "keys"]) => self.count_keys(query),
            ("PUT", ["", "v2", "keys"]) => self.take_keys(query, request.body()),
            ("GET", ["", "v1", "accounts", "whoami"]) => {
                let pni = self.state().pni;
                (200, Vec::new(), Some(json!({"uuid": OUR_ACI, "pni": pni})))
            }
            ("PUT", ["", "v1", "messages", who]) => self.take(who, request.body()),
            ("PUT", ["", "v1", "challenge"]) => self.take_captcha(request.body()),
            other => panic!("the fake server doesn't know {other:?}"),
        };
        ResponseProto {
            id: request.id,
            status: Some(status.into()),
            message: None,
            headers: headers
                .into_iter()
                .chain(body.iter().map(|_| "content-type: application/json".to_owned()))
                .collect(),
            body: body.map(|body| body.to_string().into_bytes().into()),
        }
    }

    fn keys(&self, who: &str, device: &str) -> Answer {
        let state = self.state();
        let Some(person) = state.people.get(who) else {
            return (404, Vec::new(), None);
        };
        let devices: Vec<serde_json::Value> = person
            .devices
            .iter()
            .filter(|(id, _)| device == "*" || id.to_string() == device)
            .map(|(id, device)| {
                json!({
                    "deviceId": id,
                    "registrationId": device.registration_id,
                    "signedPreKey": {
                        "keyId": u32::from(device.signed.id().unwrap()),
                        "publicKey": BASE64.encode(device.signed.public_key().unwrap().serialize()),
                        "signature": BASE64.encode(device.signed.signature().unwrap()),
                    },
                    "pqPreKey": {
                        "keyId": u32::from(device.kyber.id().unwrap()),
                        "publicKey": BASE64.encode(device.kyber.public_key().unwrap().serialize()),
                        "signature": BASE64.encode(device.kyber.signature().unwrap()),
                    },
                })
            })
            .collect();
        if devices.is_empty() {
            return (404, Vec::new(), None);
        }
        let identity = BASE64.encode(person.identity.identity_key().serialize());
        (200, Vec::new(), Some(json!({"identityKey": identity, "devices": devices})))
    }

    /// How many one-time keys of ours it has, which are all it got last.
    fn count_keys(&self, query: &str) -> Answer {
        let state = self.state();
        let count = |kind: &str| {
            state
                .uploads
                .iter()
                .rev()
                .filter(|(whose, _)| query == format!("identity={whose}"))
                .find_map(|(_, keys)| keys[kind].as_array().map(Vec::len))
                .unwrap_or_default()
        };
        let counts = json!({"count": count("preKeys"), "pqCount": count("pqPreKeys")});
        (200, Vec::new(), Some(counts))
    }

    fn take_keys(&self, query: &str, body: &[u8]) -> Answer {
        let mut state = self.state();
        let whose = query.strip_prefix("identity=").unwrap().to_owned();
        if let Some((status, headers)) =
            state.refused.get("keys").or_else(|| state.refused.get(&whose))
        {
            return (*status, headers.clone(), None);
        }
        state.uploads.push((whose, serde_json::from_slice(body).unwrap()));
        (200, Vec::new(), None)
    }

    /// With a captcha solved, it takes everything it asked for one for.
    fn take_captcha(&self, body: &[u8]) -> Answer {
        let mut state = self.state();
        state.captchas.push(serde_json::from_slice(body).unwrap());
        if let Some((status, headers)) = state.refused.get("challenge") {
            return (*status, headers.clone(), None);
        }
        state.refused.retain(|_, (status, _)| *status != 428);
        (200, Vec::new(), None)
    }

    /// Takes a message for someone, whose devices decrypt it, if it's for
    /// all of them.
    fn take(&self, who: &str, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Part {
            r#type: u8,
            destination_device_id: u32,
            destination_registration_id: u32,
            content: String,
        }
        #[derive(Deserialize)]
        struct Sent {
            messages: Vec<Part>,
            timestamp: u64,
        }

        let mut state = self.state();
        let state = &mut *state;
        let tries = state.tries.entry(who.to_owned()).or_default();
        *tries += 1;
        if let Some((status, headers)) = state.refused.get(who) {
            let challenge = json!({"token": format!("{who} {tries}"), "options": ["captcha"]});
            return (*status, headers.clone(), (*status == 428).then_some(challenge));
        }
        let Some(person) = state.people.get_mut(who) else {
            return (404, Vec::new(), None);
        };
        let sent: Sent = serde_json::from_slice(body).unwrap();
        let there: BTreeSet<u32> = person.devices.keys().copied().collect();
        let named: BTreeSet<u32> =
            sent.messages.iter().map(|part| part.destination_device_id).collect();
        if there != named {
            let missing: Vec<&u32> = there.difference(&named).collect();
            let extra: Vec<&u32> = named.difference(&there).collect();
            let body = json!({"missingDevices": missing, "extraDevices": extra});
            return (409, Vec::new(), Some(body));
        }
        let stale: Vec<u32> = sent
            .messages
            .iter()
            .filter(|part| {
                person.devices[&part.destination_device_id].registration_id
                    != part.destination_registration_id
            })
            .map(|part| part.destination_device_id)
            .collect();
        if !stale.is_empty() {
            return (410, Vec::new(), Some(json!({"staleDevices": stale})));
        }
        for part in sent.messages {
            let device = person.devices.get_mut(&part.destination_device_id).expect("is there");
            let address = ProtocolAddress::new(
                who.to_owned(),
                DeviceId::try_from(part.destination_device_id).unwrap(),
            );
            let encrypted = BASE64.decode(part.content).unwrap();
            let padded = decrypt(&mut device.store, &address, part.r#type, &encrypted);
            let end = padded.iter().rposition(|&byte| byte == 0x80).unwrap();
            state.received.push(Received {
                who: who.to_owned(),
                device: part.destination_device_id,
                timestamp: sent.timestamp,
                content: proto::Content::decode(&padded[..end]).unwrap(),
            });
        }
        (200, Vec::new(), Some(json!({"needsSync": false})))
    }
}

type Answer = (u16, Vec<String>, Option<serde_json::Value>);

fn decrypt(
    store: &mut InMemSignalProtocolStore,
    address: &ProtocolAddress,
    kind: u8,
    encrypted: &[u8],
) -> Vec<u8> {
    let us = ProtocolAddress::new(
        Aci::parse_from_service_id_string(OUR_ACI).unwrap().service_id_string(),
        DeviceId::try_from(OUR_DEVICE).unwrap(),
    );
    futures::executor::block_on(async {
        match kind {
            1 => message_decrypt_signal(
                &SignalMessage::try_from(encrypted).unwrap(),
                &us,
                address,
                &mut store.session_store,
                &mut store.identity_store,
                &mut rand::rng(),
            )
            .await
            .unwrap(),
            3 => message_decrypt_prekey(
                &PreKeySignalMessage::try_from(encrypted).unwrap(),
                &us,
                address,
                &mut store.session_store,
                &mut store.identity_store,
                &mut store.pre_key_store,
                &store.signed_pre_key_store,
                &mut store.kyber_pre_key_store,
                &mut rand::rng(),
            )
            .await
            .unwrap(),
            8 => PlaintextContent::try_from(encrypted).unwrap().body().to_vec(),
            other => panic!("the fake server doesn't know messages of type {other}"),
        }
    })
}

pub struct Quiet;

impl crate::Waker for Quiet {
    fn wake(&self) {}
}

pub fn key() -> IdentityKeyPair {
    IdentityKeyPair::generate(&mut rand::rng())
}

/// Shingo with an account, and a server that knows our phone.
pub struct Us {
    pub shared: Arc<Shared>,
    pub server: FakeServer,
    account: Account,
    workers: [tokio::task::JoinHandle<()>; 3],
}

impl Us {
    pub fn new() -> Self {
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
        let (network, queue) = (shared.network.clone(), shared.queue.clone());
        let outgoing = Outgoing::new(store, protocol, &account, network, queue);
        *shared.account.lock().unwrap() = Some(account.clone());
        *shared.outgoing.lock().unwrap() = Some(Arc::new(outgoing));
        let workers = [
            tokio::spawn(shared.clone().run_outbox()),
            tokio::spawn(shared.clone().run_decryption_errors()),
            tokio::spawn(shared.clone().run_receipts()),
        ];
        Self {
            shared,
            server,
            account,
            workers,
        }
    }

    /// Quits and starts Shingo again, not connected yet.
    pub fn restart(self) -> Self {
        self.workers.iter().for_each(tokio::task::JoinHandle::abort);
        let store = self.shared.store.clone();
        let account = Account::load(&store).unwrap().unwrap();
        Self::started(store, self.server.clone(), account)
    }

    pub async fn connect(&self) {
        *self.shared.chat.write().await = Some(Arc::new(self.server.connect()));
        self.shared.set_connection_state(ConnectionState::Updating);
        self.shared.wanted.outbox.notify_one();
        self.shared.wanted.receipts.notify_one();
    }

    /// We got all the server had for us.
    pub fn catch_up(&self) {
        self.shared.set_connection_state(ConnectionState::Online);
        self.shared.wanted.decryption_errors.notify_one();
        self.shared.wanted.receipts.notify_one();
    }

    pub async fn disconnect(&self) {
        *self.shared.chat.write().await = None;
        self.shared.set_connection_state(ConnectionState::Offline);
    }

    /// What handles messages to us.
    pub fn receiver(&self) -> Receiver {
        let store = self.shared.store.clone();
        let identity = IdentityKeyPair::try_from(self.account.aci_identity.as_slice()).unwrap();
        let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, identity, 1234);
        Receiver::new(store, self.shared.wanted.clone(), &self.account, protocol, None)
    }

    /// Someone with one device whose key we don't have yet.
    pub fn meet(&self, id: u8) -> String {
        let aci = Aci::from_uuid_bytes([id; 16]).service_id_string();
        self.server.register(&aci, key(), &[1]);
        self.shared.store.ensure_conversation(&aci, ConversationKind::Direct).unwrap();
        self.shared.store.set_sealed_sender(&aci, SealedSender::Disabled).unwrap();
        aci
    }

    pub fn group(&self, members: &[&str]) -> String {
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
    pub fn write(&self, chat: &str, text: &str) -> i64 {
        self.shared.send_message(chat, text, &[], Extras::default());
        self.last(chat).id
    }

    pub fn last(&self, chat: &str) -> Message {
        self.shared.store.messages(chat, None, 1).unwrap().pop().unwrap()
    }

    pub fn message(&self, id: i64) -> Message {
        self.shared.store.message(id).unwrap().unwrap()
    }

    /// Whose changed key the user is asked about in a chat.
    pub fn untrusted(&self, chat: &str) -> Vec<String> {
        self.shared.store.conversation(chat).unwrap().unwrap().untrusted
    }

    pub fn held_up(&self, chat: &str) -> bool {
        self.shared.store.conversation(chat).unwrap().unwrap().held_up
    }

    pub async fn settles_as(&self, id: i64, status: MessageStatus) {
        until(|| self.message(id).status == status).await;
    }
}

/// Waits for something that takes a moment.
pub async fn until(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it didn't happen in five seconds");
}

/// Gives something that mustn't happen the time to.
pub async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}
