//! A Signal server for tests, over libsignal's fake connection: people
//! with devices, whose keys it hands out and who decrypt what they get.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::FutureExt as _;
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, FakeChatConnection};
use libsignal_core::{Aci, DeviceId};
use libsignal_net::chat::{RequestProto, ResponseProto};
use libsignal_protocol::{
    GenericSignedPreKey as _, IdentityKeyPair, InMemSignalProtocolStore, KyberPreKeyRecord,
    KyberPreKeyStore as _, PreKeySignalMessage, ProtocolAddress, SignalMessage, SignedPreKeyRecord,
    SignedPreKeyStore as _, message_decrypt_prekey, message_decrypt_signal,
};
use prost::Message as _;
use serde::Deserialize;
use serde_json::json;

use crate::{account, proto};

/// The account libsignal's fake connections are for, and our device.
pub const OUR_ACI: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";
pub const OUR_DEVICE: u32 = 2;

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
    /// What messages to someone are answered with instead of being taken:
    /// a status and headers.
    refused: HashMap<String, (u16, Vec<String>)>,
    /// How often a message to someone was tried.
    tries: HashMap<String, usize>,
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

    /// Answers messages to someone with an error until `accept`.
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

    /// The transcripts of what we sent that our phone got.
    pub fn transcripts(&self) -> Vec<proto::sync_message::Sent> {
        self.inbox(OUR_ACI)
            .into_iter()
            .filter_map(|received| match received.content.content {
                Some(proto::content::Content::SyncMessage(sync)) => match sync.content {
                    Some(proto::sync_message::Content::Sent(sent)) => Some(sent),
                    _ => None,
                },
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
        let parts: Vec<&str> = path.split('?').next().unwrap_or_default().split('/').collect();
        let (status, headers, body) = match (request.verb(), parts.as_slice()) {
            ("GET", ["", "v2", "keys", who, device]) => self.keys(who, device),
            ("PUT", ["", "v1", "messages", who]) => self.take(who, request.body()),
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
        *state.tries.entry(who.to_owned()).or_default() += 1;
        if let Some((status, headers)) = state.refused.get(who) {
            return (*status, headers.clone(), None);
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
            other => panic!("the fake server doesn't know messages of type {other}"),
        }
    })
}
