//! Turns envelopes from the server into stored messages. Mirrors the
//! decryption half of Signal-Desktop's `ts/textsecure/MessageReceiver.preload.ts`.

use std::sync::Arc;

use base64::Engine as _;
use libsignal_core::{Aci, DeviceId, ServiceId};
use libsignal_protocol::{
    CiphertextMessageType, PlaintextContent, PreKeySignalMessage, ProtocolAddress, PublicKey,
    SenderKeyDistributionMessage, SignalMessage, Timestamp, group_decrypt,
    message_decrypt_prekey, message_decrypt_signal, process_sender_key_distribution_message,
    sealed_sender_decrypt_to_usmc,
};
use prost::Message as _;

use crate::Event;
use crate::account::Account;
use crate::messages::{ConversationKind, MessageStatus, NewMessage};
use crate::proto::{self, envelope, receipt_message};
use crate::protocol_store::ProtocolStore;
use crate::store::{Store, StoreError};

/// Signal's production certificate roots for sealed sender, from
/// Signal-Desktop's `config/production.json`.
const SERVER_TRUST_ROOTS: [&str; 2] = [
    "BXu6QIKVz5MA8gstzfOgRQGqyLqOwNKHL6INkv3IHWMF",
    "BUkY0I+9+oPgDCn4+Ac6Iu813yvqkDr/ga8DzLxFxuk6",
];

#[derive(Debug, thiserror::Error)]
pub enum ReceiveError {
    #[error("malformed envelope: {0}")]
    Malformed(&'static str),
    #[error(transparent)]
    Decode(#[from] prost::DecodeError),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, ReceiveError>;

pub struct Receiver {
    store: Arc<Store>,
    aci: Aci,
    device_id: DeviceId,
    aci_store: ProtocolStore,
    pni: Option<(ServiceId, ProtocolStore)>,
    trust_roots: Vec<PublicKey>,
}

/// Who sent a decrypted message, and how.
struct Sender {
    service_id: String,
    device: DeviceId,
    e164: Option<String>,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

/// Message plaintext is padded with 0x80 followed by zeroes.
fn unpad(mut plaintext: Vec<u8>) -> Result<Vec<u8>> {
    while let Some(&last) = plaintext.last() {
        plaintext.pop();
        match last {
            0x00 => continue,
            0x80 => return Ok(plaintext),
            _ => return Err(ReceiveError::Malformed("padding")),
        }
    }
    Err(ReceiveError::Malformed("padding"))
}

fn parse_service_id(binary: Option<&[u8]>, text: Option<&str>) -> Option<ServiceId> {
    binary
        .filter(|bytes| !bytes.is_empty())
        .and_then(ServiceId::parse_from_service_id_binary)
        .or_else(|| text.and_then(ServiceId::parse_from_service_id_string))
}

fn group_conversation_id(group: &proto::GroupContextV2) -> Option<String> {
    let master_key: [u8; 32] = group.master_key.as_deref()?.try_into().ok()?;
    let params = zkgroup::groups::GroupSecretParams::derive_from_master_key(
        zkgroup::groups::GroupMasterKey::new(master_key),
    );
    Some(format!(
        "group:{}",
        base64::engine::general_purpose::STANDARD.encode(params.get_group_identifier())
    ))
}

/// Short text for messages we can't show yet.
fn describe(message: &proto::DataMessage) -> Option<String> {
    if let Some(body) = message.body.as_deref().filter(|body| !body.is_empty()) {
        return Some(body.to_owned());
    }
    if !message.attachments.is_empty() {
        return Some("\u{1F4CE} Attachment".to_owned());
    }
    if message.sticker.is_some() {
        return Some("Sticker".to_owned());
    }
    None
}

impl Receiver {
    pub fn new(
        store: Arc<Store>,
        account: &Account,
        aci_store: ProtocolStore,
        pni_store: Option<ProtocolStore>,
    ) -> Self {
        let aci = Aci::parse_from_service_id_string(&account.aci).expect("stored ACI is valid");
        let pni = account
            .pni
            .as_deref()
            .and_then(ServiceId::parse_from_service_id_string)
            .zip(pni_store);
        let trust_roots = SERVER_TRUST_ROOTS
            .iter()
            .map(|root| {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(root)
                    .expect("valid trust root");
                PublicKey::deserialize(&bytes).expect("valid trust root")
            })
            .collect();
        Self {
            store,
            aci,
            device_id: DeviceId::try_from(account.device_id).expect("valid device id"),
            aci_store,
            pni,
            trust_roots,
        }
    }

    /// Handles one envelope. Blocking: call it off the async runtime.
    pub fn process(&self, bytes: &[u8]) -> Result<Vec<Event>> {
        let _lock = self.store.protocol_lock();
        futures::executor::block_on(self.process_async(bytes))
    }

    async fn process_async(&self, bytes: &[u8]) -> Result<Vec<Event>> {
        let envelope = proto::Envelope::decode(bytes)?;
        let kind = envelope.r#type();
        let destination = parse_service_id(
            envelope.destination_service_id_binary.as_deref(),
            envelope.destination_service_id.as_deref(),
        );
        let (local, mut store) = match (&self.pni, destination) {
            (Some((pni, store)), Some(destination)) if *pni == destination => {
                (*pni, store.clone())
            }
            (None, Some(ServiceId::Pni(_))) => {
                log::info!("dropping envelope for our PNI, we have no PNI identity");
                return Ok(Vec::new());
            }
            _ => (ServiceId::from(self.aci), self.aci_store.clone()),
        };
        let local_address = ProtocolAddress::new(local.service_id_string(), self.device_id);
        let content = envelope.content.as_deref().unwrap_or_default();
        let source = parse_service_id(
            envelope.source_service_id_binary.as_deref(),
            envelope.source_service_id.as_deref(),
        );
        let source_device = envelope
            .source_device_id
            .and_then(|device| DeviceId::try_from(device).ok());

        if kind == envelope::Type::ServerDeliveryReceipt {
            let changed = self
                .store
                .update_outgoing_status(&[envelope.client_timestamp()], MessageStatus::Delivered)?;
            return Ok(changed
                .into_iter()
                .map(|message| Event::MessageUpdated { message })
                .collect());
        }
        if matches!(local, ServiceId::Pni(_)) && kind != envelope::Type::PrekeyMessage {
            log::warn!("dropping non-prekey envelope sent to our PNI");
            return Ok(Vec::new());
        }

        let (sender, plaintext) = match kind {
            envelope::Type::UnidentifiedSender => {
                if matches!(local, ServiceId::Pni(_)) {
                    return Err(ReceiveError::Malformed("sealed sender to PNI"));
                }
                let usmc = sealed_sender_decrypt_to_usmc(content, &store).await?;
                let certificate = usmc.sender()?;
                let sender = Sender {
                    service_id: certificate.sender_uuid()?.to_owned(),
                    device: certificate.sender_device_id()?,
                    e164: certificate.sender_e164()?.map(str::to_owned),
                };
                if sender.service_id == self.aci.service_id_string()
                    && sender.device == self.device_id
                {
                    return Err(ReceiveError::Malformed("sealed sender from this device"));
                }
                if !certificate.validate_with_trust_roots(
                    &self.trust_roots,
                    Timestamp::from_epoch_millis(envelope.server_timestamp()),
                )? {
                    return Err(ReceiveError::Malformed("sender certificate"));
                }
                let address = ProtocolAddress::new(sender.service_id.clone(), sender.device);
                let contents = usmc.contents()?;
                let plaintext = match usmc.msg_type()? {
                    CiphertextMessageType::Whisper => {
                        message_decrypt_signal(
                            &SignalMessage::try_from(contents)?,
                            &address,
                            &local_address,
                            &mut store.clone(),
                            &mut store.clone(),
                            &mut rand::rng(),
                        )
                        .await?
                    }
                    CiphertextMessageType::PreKey => {
                        message_decrypt_prekey(
                            &PreKeySignalMessage::try_from(contents)?,
                            &address,
                            &local_address,
                            &mut store.clone(),
                            &mut store.clone(),
                            &mut store.clone(),
                            &store.clone(),
                            &mut store.clone(),
                            &mut rand::rng(),
                        )
                        .await?
                    }
                    CiphertextMessageType::SenderKey => {
                        group_decrypt(contents, &mut store, &address).await?
                    }
                    CiphertextMessageType::Plaintext => {
                        PlaintextContent::try_from(contents)?.body().to_vec()
                    }
                };
                (sender, plaintext)
            }
            envelope::Type::DoubleRatchet
            | envelope::Type::PrekeyMessage
            | envelope::Type::PlaintextContent => {
                let (Some(source), Some(device)) = (source, source_device) else {
                    return Err(ReceiveError::Malformed("missing source"));
                };
                if matches!(source, ServiceId::Pni(_)) {
                    log::warn!("dropping non-receipt envelope from a PNI");
                    return Ok(Vec::new());
                }
                let sender = Sender {
                    service_id: source.service_id_string(),
                    device,
                    e164: None,
                };
                let address = ProtocolAddress::new(sender.service_id.clone(), device);
                let plaintext = match kind {
                    envelope::Type::DoubleRatchet => {
                        message_decrypt_signal(
                            &SignalMessage::try_from(content)?,
                            &address,
                            &local_address,
                            &mut store.clone(),
                            &mut store.clone(),
                            &mut rand::rng(),
                        )
                        .await?
                    }
                    envelope::Type::PrekeyMessage => {
                        message_decrypt_prekey(
                            &PreKeySignalMessage::try_from(content)?,
                            &address,
                            &local_address,
                            &mut store.clone(),
                            &mut store.clone(),
                            &mut store.clone(),
                            &store.clone(),
                            &mut store.clone(),
                            &mut rand::rng(),
                        )
                        .await?
                    }
                    _ => PlaintextContent::try_from(content)?.body().to_vec(),
                };
                (sender, plaintext)
            }
            _ => return Err(ReceiveError::Malformed("unknown envelope type")),
        };

        let content = proto::Content::decode(unpad(plaintext)?.as_slice())?;
        if let Some(distribution) = content
            .sender_key_distribution_message
            .as_deref()
            .filter(|bytes| !bytes.is_empty())
        {
            let address = ProtocolAddress::new(sender.service_id.clone(), sender.device);
            process_sender_key_distribution_message(
                &address,
                &SenderKeyDistributionMessage::try_from(distribution)?,
                &mut store,
            )
            .await?;
        }
        self.handle_content(&envelope, &sender, content)
    }

    fn handle_content(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        content: proto::Content,
    ) -> Result<Vec<Event>> {
        use proto::content::Content;

        match content.content {
            Some(Content::DataMessage(message)) => {
                self.handle_data_message(envelope, sender, &message)
            }
            Some(Content::SyncMessage(sync)) if sender.service_id == self.aci.service_id_string() => {
                let mut events = self.handle_read_sync(&sync.read)?;
                if let Some(proto::sync_message::Content::Sent(sent)) = &sync.content {
                    events.extend(self.handle_sent_transcript(sender, sent)?);
                }
                Ok(events)
            }
            Some(Content::SyncMessage(_)) => {
                log::warn!("dropping sync message from someone else");
                Ok(Vec::new())
            }
            Some(Content::ReceiptMessage(receipt)) => {
                let status = match receipt.r#type() {
                    receipt_message::Type::Delivery => MessageStatus::Delivered,
                    receipt_message::Type::Read | receipt_message::Type::Viewed => {
                        MessageStatus::Read
                    }
                };
                Ok(self
                    .store
                    .update_outgoing_status(&receipt.timestamp, status)?
                    .into_iter()
                    .map(|message| Event::MessageUpdated { message })
                    .collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn handle_data_message(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        message: &proto::DataMessage,
    ) -> Result<Vec<Event>> {
        let (conversation_id, kind) = match message.group_v2.as_ref() {
            Some(group) => (
                group_conversation_id(group).ok_or(ReceiveError::Malformed("group context"))?,
                ConversationKind::Group,
            ),
            None => (sender.service_id.clone(), ConversationKind::Direct),
        };
        self.store.ensure_conversation(&conversation_id, kind)?;
        if kind == ConversationKind::Direct {
            if let Some(e164) = &sender.e164 {
                self.store.set_conversation_e164(&conversation_id, e164)?;
            }
            if let Some(profile_key) = message.profile_key.as_deref().filter(|key| key.len() == 32) {
                self.store
                    .set_conversation_profile_key(&conversation_id, profile_key)?;
            }
        }
        let Some(body) = describe(message) else {
            return Ok(Vec::new());
        };
        let stored = self.store.insert_message(&NewMessage {
            conversation_id: &conversation_id,
            author: &sender.service_id,
            author_device: sender.device.into(),
            sent_at: message.timestamp.unwrap_or(envelope.client_timestamp()),
            received_at: now_millis(),
            outgoing: false,
            body: &body,
            status: MessageStatus::Delivered,
        })?;
        self.message_events(&conversation_id, stored)
    }

    /// A message we sent from another of our devices.
    fn handle_sent_transcript(
        &self,
        sender: &Sender,
        sent: &proto::sync_message::Sent,
    ) -> Result<Vec<Event>> {
        let Some(message) = sent.message.as_ref() else {
            return Ok(Vec::new());
        };
        let (conversation_id, kind) = match message.group_v2.as_ref() {
            Some(group) => (
                group_conversation_id(group).ok_or(ReceiveError::Malformed("group context"))?,
                ConversationKind::Group,
            ),
            None => {
                let destination = parse_service_id(
                    sent.destination_service_id_binary.as_deref(),
                    sent.destination_service_id.as_deref(),
                )
                .ok_or(ReceiveError::Malformed("sent transcript destination"))?;
                (destination.service_id_string(), ConversationKind::Direct)
            }
        };
        self.store.ensure_conversation(&conversation_id, kind)?;
        if let Some(e164) = sent.destination_e164.as_deref().filter(|e164| !e164.is_empty()) {
            self.store.set_conversation_e164(&conversation_id, e164)?;
        }
        let Some(body) = describe(message) else {
            return Ok(Vec::new());
        };
        let stored = self.store.insert_message(&NewMessage {
            conversation_id: &conversation_id,
            author: &sender.service_id,
            author_device: sender.device.into(),
            sent_at: sent.timestamp.or(message.timestamp).unwrap_or_default(),
            received_at: now_millis(),
            outgoing: true,
            body: &body,
            status: MessageStatus::Sent,
        })?;
        self.message_events(&conversation_id, stored)
    }

    fn handle_read_sync(&self, read: &[proto::sync_message::Read]) -> Result<Vec<Event>> {
        let mut conversations = Vec::new();
        for read in read {
            let Some(author) = parse_service_id(
                read.sender_aci_binary.as_deref(),
                read.sender_aci.as_deref(),
            ) else {
                continue;
            };
            if let Some(conversation_id) = self
                .store
                .mark_read_until(&author.service_id_string(), read.timestamp())?
                && !conversations.contains(&conversation_id)
            {
                conversations.push(conversation_id);
            }
        }
        let mut events = Vec::new();
        for conversation_id in conversations {
            if let Some(conversation) = self.store.conversation(&conversation_id)? {
                events.push(Event::ConversationUpdated { conversation });
            }
        }
        Ok(events)
    }

    fn message_events(
        &self,
        conversation_id: &str,
        stored: Option<crate::messages::Message>,
    ) -> Result<Vec<Event>> {
        let Some(message) = stored else {
            return Ok(Vec::new());
        };
        let mut events = vec![Event::MessageAdded { message }];
        if let Some(conversation) = self.store.conversation(conversation_id)? {
            events.push(Event::ConversationUpdated { conversation });
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use libsignal_protocol::{
        CiphertextMessage, GenericSignedPreKey as _, IdentityKeyPair, InMemSignalProtocolStore,
        KeyPair, PreKeyBundle, SenderCertificate, ServerCertificate, message_encrypt,
        process_prekey_bundle, sealed_sender_encrypt,
    };

    use super::*;
    use crate::account;
    use crate::store::IdentityKind;

    const OUR_DEVICE: u32 = 2;

    struct Alice {
        aci: Aci,
        identity: IdentityKeyPair,
        address: ProtocolAddress,
        store: InMemSignalProtocolStore,
    }

    fn pad(content: &proto::Content) -> Vec<u8> {
        let mut bytes = content.encode_to_vec();
        bytes.push(0x80);
        bytes.resize(bytes.len().next_multiple_of(160), 0);
        bytes
    }

    fn text(body: &str, timestamp: u64) -> proto::Content {
        proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some(body.into()),
                timestamp: Some(timestamp),
                ..Default::default()
            })),
            ..Default::default()
        }
    }

    fn account(aci: Aci, identity: &IdentityKeyPair) -> Account {
        let mut account = crate::account::tests::sample(identity);
        account.aci = aci.service_id_string();
        account.device_id = OUR_DEVICE;
        account
    }

    /// Our receiver with published keys, and Alice with a session to us.
    fn setup() -> (Receiver, ProtocolAddress, Alice) {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let identity = IdentityKeyPair::generate(&mut rand::rng());
        let our_aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
        let signed = account::generate_signed_prekey(&identity).unwrap();
        let kyber = account::generate_last_resort_kyber_prekey(&identity).unwrap();
        store.save_signed_prekey(IdentityKind::Aci, &signed).unwrap();
        store.save_kyber_prekey(IdentityKind::Aci, &kyber, true).unwrap();
        let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, identity, 1234);
        let receiver = Receiver::new(store, &account(our_aci, &identity), protocol, None);
        let our_address = ProtocolAddress::new(
            our_aci.service_id_string(),
            DeviceId::try_from(OUR_DEVICE).unwrap(),
        );

        let alice_aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
        let alice_identity = IdentityKeyPair::generate(&mut rand::rng());
        let mut alice = Alice {
            aci: alice_aci,
            identity: alice_identity,
            address: ProtocolAddress::new(
                alice_aci.service_id_string(),
                DeviceId::try_from(1u32).unwrap(),
            ),
            store: InMemSignalProtocolStore::new(alice_identity, 5678).unwrap(),
        };
        let bundle = PreKeyBundle::new(
            1234,
            DeviceId::try_from(OUR_DEVICE).unwrap(),
            None,
            signed.id().unwrap(),
            signed.public_key().unwrap(),
            signed.signature().unwrap(),
            kyber.id().unwrap(),
            kyber.public_key().unwrap(),
            kyber.signature().unwrap(),
            *identity.identity_key(),
        )
        .unwrap();
        futures::executor::block_on(process_prekey_bundle(
            &our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            &bundle,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        (receiver, our_address, alice)
    }

    fn added_bodies(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::MessageAdded { message } => Some(message.body.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn decrypts_prekey_and_sealed_sender_messages() {
        let (mut receiver, our_address, mut alice) = setup();

        let encrypted = futures::executor::block_on(message_encrypt(
            &pad(&text("hello", 1000)),
            &our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        assert!(matches!(encrypted, CiphertextMessage::PreKeySignalMessage(_)));
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PrekeyMessage.into()),
            source_service_id: Some(alice.aci.service_id_string()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(1000),
            server_timestamp: Some(1001),
            content: Some(encrypted.serialize().to_vec()),
            ..Default::default()
        };
        let events = receiver.process(&envelope.encode_to_vec()).unwrap();
        assert_eq!(added_bodies(&events), ["hello"]);
        assert!(receiver.process(&envelope.encode_to_vec()).is_err(), "replay is rejected");

        let trust_root = KeyPair::generate(&mut rand::rng());
        let server_key = KeyPair::generate(&mut rand::rng());
        receiver.trust_roots = vec![trust_root.public_key];
        let server_certificate = ServerCertificate::new(
            1,
            server_key.public_key,
            &trust_root.private_key,
            &mut rand::rng(),
        )
        .unwrap();
        let sender_certificate = SenderCertificate::new(
            alice.aci.service_id_string(),
            Some("+15550001111".into()),
            *alice.identity.public_key(),
            DeviceId::try_from(1u32).unwrap(),
            Timestamp::from_epoch_millis(u64::MAX / 2),
            server_certificate,
            &server_key.private_key,
            &mut rand::rng(),
        )
        .unwrap();
        let sealed = futures::executor::block_on(sealed_sender_encrypt(
            &our_address,
            &sender_certificate,
            &pad(&text("sealed hello", 2000)),
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::UnidentifiedSender.into()),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(2000),
            server_timestamp: Some(2001),
            content: Some(sealed),
            ..Default::default()
        };
        let events = receiver.process(&envelope.encode_to_vec()).unwrap();
        assert_eq!(added_bodies(&events), ["sealed hello"]);

        let conversations = receiver.store.conversations().unwrap();
        assert_eq!(conversations.len(), 1);
        assert_eq!(conversations[0].id, alice.aci.service_id_string());
        assert_eq!(conversations[0].title, "+15550001111");
        assert_eq!(conversations[0].unread, 2);
    }

    #[test]
    fn unpad_strips_padding() {
        assert_eq!(unpad(vec![1, 2, 0x80, 0, 0]).unwrap(), [1, 2]);
        assert_eq!(unpad(vec![1, 2, 0x80]).unwrap(), [1, 2]);
        assert!(unpad(vec![1, 2, 3]).is_err());
        assert!(unpad(vec![0, 0]).is_err());
    }

    #[test]
    fn trust_roots_parse() {
        for root in SERVER_TRUST_ROOTS {
            let bytes = base64::engine::general_purpose::STANDARD.decode(root).unwrap();
            PublicKey::deserialize(&bytes).unwrap();
        }
    }
}
