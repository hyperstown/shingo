//! Turns envelopes from the server into stored messages. Mirrors the
//! decryption half of Signal-Desktop's `ts/textsecure/MessageReceiver.preload.ts`.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use base64::Engine as _;
use libsignal_core::{Aci, DeviceId, Pni, ServiceId};
use libsignal_protocol::{
    CiphertextMessageType, ContentHint, DecryptionErrorMessage, IdentityKey, IdentityKeyPair,
    GenericSignedPreKey as _, KyberPreKeyRecord, PlaintextContent, PreKeySignalMessage,
    ProtocolAddress, PublicKey, SenderKeyDistributionMessage, SessionStore as _, SignalMessage,
    SignedPreKeyRecord, Timestamp, group_decrypt, message_decrypt_prekey, message_decrypt_signal,
    process_sender_key_distribution_message, sealed_sender_decrypt_to_usmc,
};
use prost::Message as _;

use crate::account::{self, Account};
use crate::decryption_errors::{DecryptionError, RETRY_LIMIT};
use crate::disappearing::Timer;
use crate::early_changes::{self, EarlyChange};
use crate::link_previews::{self, NewLinkPreview};
use crate::receipts::ReceiptKind;
use crate::safety::VerifiedState;
use crate::text;
use crate::polls::NewPoll;
use crate::pins;
use crate::shared_contacts::SharedContact;
use crate::view_once;
use crate::unprocessed::Unprocessed;
use crate::{long_text, send_log, unprocessed, unsupported};
use crate::messages::{
    AttachmentKind, AttachmentState, ConversationKind, MessageStatus, NewAttachment, NewMessage,
    NewQuote, StoredMessage,
};
use crate::proto::{self, envelope, receipt_message, sync_message};
use crate::{Event, Wanted, groups};
use crate::protocol_store::ProtocolStore;
use crate::store::{Store, StoreError};

/// Edits and deletes of messages older than this are ignored: Signal's
/// one day limit and a day of grace for delivery.
const MAX_REMOTE_CHANGE_AGE: u64 = 2 * 24 * 60 * 60 * 1000;

/// The device number that phones have.
const PHONE: u32 = 1;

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
    /// The message a change is for isn't here, or not yet: who sent it,
    /// and when.
    #[error("the message it's for isn't here")]
    NoMessage(String, u64),
    /// It's from a newer revision of a group than we know, if we `know` it
    /// at all, and that decides whether its sender may write there.
    #[error("the group has to be fetched first")]
    GroupBehind { id: String, known: bool },
}

impl ReceiveError {
    /// Whether it's not the message but our storage that failed, also in
    /// the middle of decrypting (`protocol_store::store_error`).
    fn is_ours(&self) -> bool {
        match self {
            Self::Store(_) => true,
            Self::Protocol(error) => crate::protocol_store::is_store_error(error),
            _ => false,
        }
    }
}

type Result<T> = std::result::Result<T, ReceiveError>;

pub struct Receiver {
    store: Arc<Store>,
    wanted: Arc<Wanted>,
    aci: Aci,
    device_id: DeviceId,
    aci_store: ProtocolStore,
    /// What goes with our number, and changes with it.
    pni: std::sync::Mutex<Option<(Pni, ProtocolStore)>>,
    trust_roots: Vec<PublicKey>,
    /// Our ACI identity key without its type byte, for calls.
    identity_key: Vec<u8>,
    /// Chats with new messages, whose updates go once for all of them.
    changed: std::sync::Mutex<Vec<String>>,
    /// How often a device asked for a message of ours again, as (who,
    /// device, when it was sent).
    asked: std::sync::Mutex<HashMap<(String, u32, u64), u32>>,
}

struct GroupContext {
    change: Option<groups::GroupChange>,
}

/// A chat's update carries all of it, so of those a batch brings only the
/// last one goes, in its place after the messages it counts.
fn last_updates_only(events: Vec<Event>) -> Vec<Event> {
    let mut seen = std::collections::HashSet::new();
    let mut kept = events
        .into_iter()
        .rev()
        .filter(|event| match event {
            Event::ConversationUpdated { conversation } => seen.insert(conversation.id.clone()),
            _ => true,
        })
        .collect::<Vec<_>>();
    kept.reverse();
    kept
}

/// Who sent a decrypted message, and how.
struct Sender {
    service_id: String,
    device: DeviceId,
    e164: Option<String>,
    /// The id kept for the message, if it came before and didn't decrypt.
    place: Option<i64>,
    newer: Newer,
}

/// What we did about something from a newer revision of a group than we
/// know, whose sender can't write in the one we know.
#[derive(Clone, Copy, PartialEq)]
enum Newer {
    /// Nothing yet: it waits until the group is fetched.
    Waits,
    /// The group couldn't be fetched, so it counts.
    Unfetched,
    /// We fetched the group for the first time. They may have left it since.
    Fetched,
    /// We fetched the group again. They're in neither.
    Refetched,
}

/// A message that waits for its group.
pub struct Waiting {
    pub group: String,
    /// Whether we knew the group.
    known: bool,
    /// Where it's kept, `Unprocessed::id`.
    kept: i64,
}

/// What came of an envelope.
enum Outcome {
    Handled(Vec<Event>),
    Waits(Waiting),
}

/// What came of envelopes that arrived together.
#[derive(Default)]
pub struct Batch {
    pub events: Vec<Event>,
    /// How many of them are done with, or kept.
    pub taken: usize,
    /// The last of those, which the rest wait for too.
    pub waiting: Option<Waiting>,
}

/// Group call updates only mean something in groups.
pub(crate) fn group_conversation(conversation_id: &str) -> bool {
    conversation_id.starts_with("group:")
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

/// What an envelope has to decrypt.
struct Ciphertext {
    kind: CiphertextMessageType,
    contents: Vec<u8>,
    /// What it is, when its sender said.
    hint: Option<ContentHint>,
    group_id: Option<Vec<u8>>,
}

/// Takes a message out of its session or sender key.
async fn decrypt(
    ciphertext: &Ciphertext,
    sender: &ProtocolAddress,
    local: &ProtocolAddress,
    store: &ProtocolStore,
) -> Result<Vec<u8>> {
    let contents = ciphertext.contents.as_slice();
    let plaintext = match ciphertext.kind {
        CiphertextMessageType::Whisper => {
            message_decrypt_signal(
                &SignalMessage::try_from(contents)?,
                sender,
                local,
                &mut store.clone(),
                &mut store.clone(),
                &mut rand::rng(),
            )
            .await?
        }
        CiphertextMessageType::PreKey => {
            message_decrypt_prekey(
                &PreKeySignalMessage::try_from(contents)?,
                sender,
                local,
                &mut store.clone(),
                &mut store.clone(),
                &mut store.clone(),
                store,
                &mut store.clone(),
                &mut rand::rng(),
            )
            .await?
        }
        CiphertextMessageType::SenderKey => {
            group_decrypt(contents, &mut store.clone(), sender).await?
        }
        CiphertextMessageType::Plaintext => {
            PlaintextContent::try_from(contents)?.body().to_vec()
        }
    };
    unpad(plaintext)
}

/// The server's id for an envelope, which spam reports name messages by.
fn server_guid(envelope: &proto::Envelope) -> Option<String> {
    envelope
        .server_guid
        .clone()
        .filter(|guid| !guid.is_empty())
        .or_else(|| {
            let bytes = <[u8; 16]>::try_from(envelope.server_guid_binary.as_deref()?).ok()?;
            Some(uuid::Uuid::from_bytes(bytes).to_string())
        })
}

fn parse_service_id(binary: Option<&[u8]>, text: Option<&str>) -> Option<ServiceId> {
    binary
        .filter(|bytes| !bytes.is_empty())
        .and_then(ServiceId::parse_from_service_id_binary)
        .or_else(|| text.and_then(ServiceId::parse_from_service_id_string))
}


/// The message a reply quotes.
fn quote(message: &proto::DataMessage) -> Option<NewQuote> {
    let quote = message.quote.as_ref()?;
    let author = parse_service_id(quote.author_aci_binary.as_deref(), quote.author_aci.as_deref())?;
    let first = quote.attachments.first();
    let text = quote.text.clone().unwrap_or_default();
    Some(NewQuote {
        sent_at: quote.id?,
        author: author.service_id_string(),
        ranges: text::ranges_of(&text, &quote.body_ranges),
        text,
        content_type: first
            .and_then(|attachment| attachment.content_type.clone())
            .filter(|content_type| !content_type.is_empty()),
        file_name: first
            .and_then(|attachment| attachment.file_name.clone())
            .filter(|file_name| !file_name.is_empty()),
    })
}

/// The attachments and sticker of a message, ready to store. Small media
/// is queued for download right away.
fn attachments(message: &proto::DataMessage) -> Vec<NewAttachment> {
    let sticker = message
        .sticker
        .as_ref()
        .and_then(|sticker| sticker.data.as_ref())
        .map(|pointer| (pointer, true));
    message
        .attachments
        .iter()
        .map(|pointer| (pointer, false))
        .chain(sticker)
        .map(|(pointer, sticker)| attachment(pointer, sticker))
        .collect()
}

fn attachment(pointer: &proto::AttachmentPointer, sticker: bool) -> NewAttachment {
    let content_type = pointer
        .content_type
        .clone()
        .filter(|content_type| !content_type.is_empty())
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    let kind = if sticker {
        AttachmentKind::Sticker
    } else {
        AttachmentKind::classify(&content_type, pointer.flags())
    };
    let size = u64::from(pointer.size());
    let state = if long_text::is_content_type(&content_type) {
        long_text::download_state(size)
    } else if kind.downloads_automatically(size) {
        AttachmentState::Queued
    } else {
        AttachmentState::Pending
    };
    NewAttachment {
        kind,
        content_type,
        file_name: pointer.file_name.clone().filter(|name| !name.is_empty()),
        size,
        width: pointer.width(),
        height: pointer.height(),
        blur_hash: pointer.blur_hash.clone().filter(|hash| !hash.is_empty()),
        pointer: Some(pointer.encode_to_vec()),
        plaintext_hash: None,
        file: None,
        state,
        waveform: pointer.audio_waveform.clone().filter(|waveform| !waveform.is_empty()),
        duration: pointer
            .audio_duration_seconds
            .filter(|seconds| seconds.is_finite() && *seconds > 0.)
            .map(f64::from),
    }
}

fn link_preview(message: &proto::DataMessage) -> Option<NewLinkPreview> {
    link_previews::of_message(message, |pointer| attachment(pointer, false))
}

/// A message's formatting; with a long text it may reach past the body.
fn body_ranges(message: &proto::DataMessage) -> Vec<text::BodyRange> {
    let long = message.attachments.iter().any(|pointer| {
        pointer
            .content_type
            .as_deref()
            .is_some_and(long_text::is_content_type)
    });
    if long {
        text::all_ranges(&message.body_ranges)
    } else {
        text::ranges_of(message.body(), &message.body_ranges)
    }
}

/// What a message shows: its text, files and preview, or what it has
/// that we can't show yet, in words.
struct Content {
    body: String,
    ranges: Vec<text::BodyRange>,
    attachments: Vec<NewAttachment>,
    preview: Option<NewLinkPreview>,
    unsupported: bool,
    /// A poll, whose question is the body.
    poll: Option<NewPoll>,
    /// A shared contact, whose name is the body, and its photo.
    contact: Option<(SharedContact, Option<NewAttachment>)>,
    /// A photo or video to open once: the attachment, or none when it's
    /// erased already.
    view_once: bool,
}

/// Doesn't download a message request's files before it's accepted.
fn hold<'a>(attachments: impl IntoIterator<Item = &'a mut NewAttachment>) {
    for attachment in attachments {
        if attachment.state == AttachmentState::Queued {
            attachment.state = AttachmentState::Held;
        }
    }
}

impl Content {
    fn hold_downloads(&mut self) {
        let preview = self.preview.as_mut().and_then(|preview| preview.image.as_mut());
        let avatar = self.contact.as_mut().and_then(|(_, avatar)| avatar.as_mut());
        hold(self.attachments.iter_mut().chain(preview).chain(avatar));
    }
}

fn content(message: &proto::DataMessage, outgoing: bool) -> Content {
    if let Some(notice) = unsupported::of_message(message, outgoing) {
        return Content {
            body: notice.body,
            ranges: notice.ranges,
            attachments: Vec::new(),
            preview: None,
            unsupported: true,
            poll: None,
            contact: None,
            view_once: false,
        };
    }
    if message.is_view_once() {
        // Ours are erased as they're sent, and so are invalid ones.
        let mut attachments = if !outgoing && view_once::is_valid(message) {
            attachments(message)
        } else {
            Vec::new()
        };
        for attachment in &mut attachments {
            if attachment.state == AttachmentState::Pending {
                attachment.state = AttachmentState::Queued;
            }
        }
        return Content {
            body: String::new(),
            ranges: Vec::new(),
            attachments,
            preview: None,
            unsupported: false,
            poll: None,
            contact: None,
            view_once: true,
        };
    }
    if let Some(poll) = message.poll_create.as_ref().and_then(NewPoll::from_proto) {
        return Content {
            body: poll.question.clone(),
            ranges: Vec::new(),
            attachments: Vec::new(),
            preview: None,
            unsupported: false,
            poll: Some(poll),
            contact: None,
            view_once: false,
        };
    }
    if let Some(contact) = message.contact.first() {
        let shared = SharedContact::from_proto(contact);
        let avatar = contact
            .avatar
            .as_ref()
            .and_then(|avatar| avatar.avatar.as_ref())
            .map(|pointer| attachment(pointer, false))
            .and_then(link_previews::preview_image);
        return Content {
            body: shared.name.clone(),
            ranges: Vec::new(),
            attachments: Vec::new(),
            preview: None,
            unsupported: false,
            poll: None,
            contact: Some((shared, avatar)),
            view_once: false,
        };
    }
    Content {
        body: message.body().to_owned(),
        ranges: body_ranges(message),
        attachments: attachments(message),
        preview: link_preview(message),
        unsupported: false,
        poll: None,
        contact: None,
        view_once: false,
    }
}

impl Receiver {
    pub fn new(
        store: Arc<Store>,
        wanted: Arc<Wanted>,
        account: &Account,
        aci_store: ProtocolStore,
        pni_store: Option<ProtocolStore>,
    ) -> Self {
        let aci = Aci::parse_from_service_id_string(&account.aci).expect("stored ACI is valid");
        let pni = account
            .pni
            .as_deref()
            .and_then(Pni::parse_from_service_id_string)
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
        let identity_key = IdentityKeyPair::try_from(account.aci_identity.as_slice())
            .map(|pair| pair.identity_key().serialize()[1..].to_vec())
            .unwrap_or_default();
        Self {
            store,
            wanted,
            aci,
            device_id: DeviceId::try_from(account.device_id).expect("valid device id"),
            aci_store,
            pni: std::sync::Mutex::new(pni),
            trust_roots,
            identity_key,
            changed: Default::default(),
            asked: Default::default(),
        }
    }

    /// Handles one envelope on its own, with no way to fetch groups.
    #[cfg(test)]
    pub fn process(&self, bytes: &[u8]) -> Result<Vec<Event>> {
        let lock = self.store.protocol_lock();
        let result = futures::executor::block_on(self.process_async(bytes));
        let changed = self.changed_conversations();
        drop(lock);
        match result? {
            Outcome::Handled(events) => Ok(events.into_iter().chain(changed).collect()),
            Outcome::Waits(waiting) => Ok(self.handle_waiting(&waiting, false)?),
        }
    }

    /// Handles envelopes that arrived together in one transaction, like
    /// Signal-Desktop's decryptAndCacheBatch: their events once it's
    /// committed, or the error that kept it from the disk. An envelope that
    /// fails is logged and skipped; one that waits for its group ends the
    /// batch. The protocol lock is held throughout, like Desktop's zone: a
    /// message sent meanwhile would leave with session state that isn't on
    /// the disk yet. Blocking: call it off the async runtime.
    pub fn process_batch<B: AsRef<[u8]>>(
        &self,
        envelopes: &[B],
    ) -> std::result::Result<Batch, StoreError> {
        let _lock = self.store.protocol_lock();
        self.store.in_transaction(|| {
            let mut batch = Batch::default();
            for bytes in envelopes {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    futures::executor::block_on(self.process_async(bytes.as_ref()))
                }));
                batch.taken += 1;
                match result {
                    Ok(Ok(Outcome::Handled(events))) => batch.events.extend(events),
                    Ok(Ok(Outcome::Waits(waiting))) => {
                        batch.waiting = Some(waiting);
                        break;
                    }
                    Ok(Err(error)) => log::error!("failed to process envelope: {error}"),
                    Err(_) => log::error!("envelope processing panicked"),
                }
            }
            batch.events.extend(self.changed_conversations());
            batch.events = last_updates_only(batch.events);
            batch
        })
    }

    /// Handles what waited for its group, which we know now as the server
    /// does if it was `fetched`. Blocking, like `process_batch`.
    pub fn handle_waiting(
        &self,
        waiting: &Waiting,
        fetched: bool,
    ) -> std::result::Result<Vec<Event>, StoreError> {
        let newer = match (fetched, waiting.known) {
            (false, _) => Newer::Unfetched,
            (true, false) => Newer::Fetched,
            (true, true) => Newer::Refetched,
        };
        let _lock = self.store.protocol_lock();
        self.store.in_transaction(|| {
            let kept = self.store.unprocessed(waiting.kept)?;
            self.handle_kept(kept, newer)
        })?
    }

    /// Handles again what was kept from before, ahead of what comes new:
    /// what failed for a reason that may have passed, like
    /// Signal-Desktop's queueAllCached at startup. Blocking, like
    /// `process_batch`.
    pub fn retry_unprocessed(&self) -> std::result::Result<Vec<Event>, StoreError> {
        let _lock = self.store.protocol_lock();
        self.store.in_transaction(|| {
            let kept = self.store.take_unprocessed(now_millis())?;
            self.handle_kept(kept, Newer::Unfetched)
        })?
    }

    fn handle_kept(
        &self,
        kept: impl IntoIterator<Item = Unprocessed>,
        newer: Newer,
    ) -> std::result::Result<Vec<Event>, StoreError> {
        let mut events = Vec::new();
        for item in kept {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                futures::executor::block_on(self.retry(&item, newer))
            }));
            match result {
                Ok(Ok(more)) => {
                    events.extend(more);
                    self.store.forget_unprocessed(item.id)?;
                }
                Ok(Err(error)) => log::error!("failed again to handle an envelope: {error}"),
                Err(_) => log::error!("handling an envelope again panicked"),
            }
        }
        events.extend(self.changed_conversations());
        Ok(last_updates_only(events))
    }

    async fn retry(&self, item: &Unprocessed, newer: Newer) -> Result<Vec<Event>> {
        let envelope = proto::Envelope::decode(item.envelope.as_slice())?;
        let (sender, content) = match &item.decrypted {
            Some((service_id, device, e164, content)) => (
                Sender {
                    service_id: service_id.clone(),
                    device: DeviceId::try_from(*device)
                        .map_err(|_| ReceiveError::Malformed("device"))?,
                    e164: e164.clone(),
                    place: None,
                    newer,
                },
                proto::Content::decode(content.as_slice())?,
            ),
            None => match self.open(&envelope).await {
                Ok(Some((sender, plaintext, content))) => {
                    self.store.set_unprocessed_decrypted(
                        item.id,
                        &sender.service_id,
                        u32::from(sender.device),
                        sender.e164.as_deref(),
                        &plaintext,
                    )?;
                    (Sender { newer, ..sender }, content)
                }
                Ok(None) => return Ok(Vec::new()),
                Err(error) if error.is_ours() => return Err(error),
                // It never will.
                Err(error) => {
                    log::warn!("an envelope kept to decrypt again didn't: {error}");
                    return Ok(Vec::new());
                }
            },
        };
        self.handle_content(&envelope, &sender, content)
    }

    async fn process_async(&self, bytes: &[u8]) -> Result<Outcome> {
        let envelope = proto::Envelope::decode(bytes)?;
        // The server's own word that something sent unsealed arrived.
        if envelope.r#type() == envelope::Type::ServerDeliveryReceipt {
            let recipient = parse_service_id(
                envelope.source_service_id_binary.as_deref(),
                envelope.source_service_id.as_deref(),
            )
            .ok_or(ReceiveError::Malformed("receipt source"))?;
            let events = self.handle_receipts(
                &recipient.service_id_string(),
                &[envelope.client_timestamp()],
                MessageStatus::Delivered,
                envelope.server_timestamp(),
            )?;
            return Ok(Outcome::Handled(events));
        }
        let (sender, plaintext, content) = match self.open(&envelope).await {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(Outcome::Handled(Vec::new())),
            // Not a message that can't be read but one we couldn't keep:
            // kept to decrypt again, like those Signal-Desktop's
            // decryptAndCacheBatch fails on.
            Err(error) if error.is_ours() => {
                self.store.keep_unprocessed(bytes, None, now_millis())?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        // Kept with the session state its decryption moved, until it's
        // handled: if that fails, it's tried again instead of lost.
        let kept = self.store.keep_unprocessed(
            bytes,
            Some((
                &sender.service_id,
                u32::from(sender.device),
                sender.e164.as_deref(),
                &plaintext,
            )),
            now_millis(),
        )?;
        match self.handle_content(&envelope, &sender, content) {
            Err(ReceiveError::GroupBehind { id: group, known }) => {
                Ok(Outcome::Waits(Waiting { group, known, kept }))
            }
            result => {
                let events = result?;
                self.store.forget_unprocessed(kept)?;
                Ok(Outcome::Handled(events))
            }
        }
    }

    /// Decrypts an envelope, handling what's only for the protocol: the
    /// sender and content to handle next, or none when that was all.
    async fn open(
        &self,
        envelope: &proto::Envelope,
    ) -> Result<Option<(Sender, Vec<u8>, proto::Content)>> {
        let kind = envelope.r#type();
        let destination = parse_service_id(
            envelope.destination_service_id_binary.as_deref(),
            envelope.destination_service_id.as_deref(),
        );
        let (local, mut store) = match destination {
            Some(ServiceId::Pni(destination)) => {
                let ours = self.pni.lock().expect("not poisoned").clone();
                match ours {
                    Some((pni, store)) if pni == destination => (ServiceId::from(pni), store),
                    _ => {
                        log::warn!("dropping an envelope for a number that isn't ours");
                        return Ok(None);
                    }
                }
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

        if matches!(local, ServiceId::Pni(_)) && kind != envelope::Type::PrekeyMessage {
            log::warn!("dropping non-prekey envelope sent to our PNI");
            return Ok(None);
        }

        let (mut sender, ciphertext) = match kind {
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
                    place: None,
                    newer: Newer::Waits,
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
                let ciphertext = Ciphertext {
                    kind: usmc.msg_type()?,
                    contents: usmc.contents()?.to_vec(),
                    hint: Some(usmc.content_hint()?),
                    group_id: usmc.group_id()?.map(<[u8]>::to_vec),
                };
                (sender, ciphertext)
            }
            envelope::Type::DoubleRatchet
            | envelope::Type::PrekeyMessage
            | envelope::Type::PlaintextContent => {
                let (Some(source), Some(device)) = (source, source_device) else {
                    return Err(ReceiveError::Malformed("missing source"));
                };
                if matches!(source, ServiceId::Pni(_)) {
                    log::warn!("dropping non-receipt envelope from a PNI");
                    return Ok(None);
                }
                let sender = Sender {
                    service_id: source.service_id_string(),
                    device,
                    e164: None,
                    place: None,
                    newer: Newer::Waits,
                };
                let ciphertext = Ciphertext {
                    kind: match kind {
                        envelope::Type::DoubleRatchet => CiphertextMessageType::Whisper,
                        envelope::Type::PrekeyMessage => CiphertextMessageType::PreKey,
                        _ => CiphertextMessageType::Plaintext,
                    },
                    contents: content.to_vec(),
                    hint: None,
                    group_id: None,
                };
                (sender, ciphertext)
            }
            _ => return Err(ReceiveError::Malformed("unknown envelope type")),
        };
        let address = ProtocolAddress::new(sender.service_id.clone(), sender.device);
        let plaintext = match decrypt(&ciphertext, &address, &local_address, &store).await {
            Ok(plaintext) => plaintext,
            Err(error) if error.is_ours() => return Err(error),
            Err(error) => {
                match local {
                    ServiceId::Aci(_) => {
                        self.ask_for_resend(envelope, &sender, &ciphertext, &error)?;
                    }
                    // Like Signal-Desktop, only our number's identity is
                    // checked then.
                    ServiceId::Pni(_) => self.wanted.number_check.store(true, Relaxed),
                }
                return Err(error);
            }
        };
        sender.place = self.store.forget_decryption_error(
            &sender.service_id,
            sender.device.into(),
            envelope.client_timestamp(),
        )?;
        // Whether it came out of a session or sender key, or was sent as it
        // is, like Signal-Desktop's `wasEncrypted`.
        let was_encrypted = ciphertext.kind != CiphertextMessageType::Plaintext;
        let content = proto::Content::decode(plaintext.as_slice())?;
        // Content sent as it is can only ask for a message again, like in
        // Signal-Desktop's MessageReceiver: anything else must come out of
        // a session, or anyone could send it.
        if !was_encrypted
            && !matches!(
                &content.content,
                Some(proto::content::Content::DecryptionErrorMessage(request))
                    if !request.is_empty()
            )
        {
            log::warn!("dropping unencrypted content that isn't a retry request");
            return Ok(None);
        }
        if let Some(distribution) = content
            .sender_key_distribution_message
            .as_deref()
            .filter(|bytes| was_encrypted && !bytes.is_empty())
        {
            process_sender_key_distribution_message(
                &address,
                &SenderKeyDistributionMessage::try_from(distribution)?,
                &mut store,
            )
            .await?;
        }
        if let Some(proto::content::Content::DecryptionErrorMessage(request)) = &content.content {
            self.handle_retry_request(&mut store, &sender, request).await?;
            return Ok(None);
        }
        if let Some(token) = envelope.report_spam_token.as_deref().filter(|token| !token.is_empty())
            && sender.service_id != self.aci.service_id_string()
        {
            self.store
                .ensure_conversation(&sender.service_id, ConversationKind::Direct)?;
            self.store.set_report_spam_token(&sender.service_id, token)?;
        }
        Ok(Some((sender, plaintext, content)))
    }

    /// A message to us didn't decrypt: its sender will be asked for it
    /// again (`run_decryption_errors`), like the end of Signal-Desktop's
    /// `#decrypt`. Not for one we have already, nor someone blocked.
    fn ask_for_resend(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        ciphertext: &Ciphertext,
        error: &ReceiveError,
    ) -> Result<()> {
        use libsignal_protocol::SignalProtocolError::DuplicatedMessage;
        if matches!(error, ReceiveError::Protocol(DuplicatedMessage(..))) {
            return Ok(());
        }
        let group = ciphertext.group_id.as_deref().map(groups::conversation_id_of);
        let conversation_id = match group {
            Some(group) if self.store.group(&group)?.is_some() => group,
            _ => sender.service_id.clone(),
        };
        if self.is_blocked(&sender.service_id, &conversation_id)? {
            return Ok(());
        }
        let device = u32::from(sender.device);
        let sent_at = envelope.client_timestamp();
        // Fails for what's no message at all, or wasn't encrypted.
        let request = match DecryptionErrorMessage::for_original(
            &ciphertext.contents,
            ciphertext.kind,
            Timestamp::from_epoch_millis(sent_at),
            device,
        ) {
            Ok(request) => PlaintextContent::from(request),
            Err(error) => {
                log::warn!("can't ask for a message again: {error}");
                return Ok(());
            }
        };
        let ours = sender.service_id == self.aci.service_id_string();
        self.store.add_decryption_error(&DecryptionError {
            sender: sender.service_id.clone(),
            device,
            sent_at,
            conversation_id,
            hint: ciphertext.hint.unwrap_or(if ours {
                ContentHint::Resendable
            } else {
                ContentHint::Default
            }),
            request: request.serialized().to_vec(),
            since: now_millis(),
            attempts: 0,
        })?;
        self.wanted.decryption_errors.notify_one();
        Ok(())
    }

    /// Someone couldn't decrypt a message of ours, like Signal-Desktop's
    /// `onRetryRequest`: their device gets our sender keys again with the
    /// next message to a group, a session of theirs that broke is closed,
    /// and the message goes to them again if we still have it, or else an
    /// empty one with the new session.
    async fn handle_retry_request(
        &self,
        store: &mut ProtocolStore,
        sender: &Sender,
        request: &[u8],
    ) -> Result<()> {
        let request = DecryptionErrorMessage::try_from(request)?;
        if request.device_id() != u32::from(self.device_id) {
            return Ok(());
        }
        let device = u32::from(sender.device);
        let sent_at = request.timestamp().epoch_millis();
        let times = {
            let mut asked = self.asked.lock().expect("not poisoned");
            let times = asked.entry((sender.service_id.clone(), device, sent_at)).or_default();
            *times += 1;
            *times
        };
        log::info!("a message of ours didn't decrypt for one of someone's devices");
        if times > RETRY_LIMIT {
            log::warn!("not sending it again, they asked {times} times");
            return Ok(());
        }
        self.store.forget_sender_key_device(&sender.service_id, device)?;
        let mut closed = false;
        if let Some(ratchet_key) = request.ratchet_key() {
            let address = ProtocolAddress::new(sender.service_id.clone(), sender.device);
            if let Some(mut session) = store.load_session(&address).await?
                && session.current_ratchet_key_matches(ratchet_key)?
            {
                // What they sent with it may still be on its way.
                session.archive_current_state()?;
                store.store_session(&address, &session).await?;
                closed = true;
            }
        }
        let now = now_millis();
        // However long it's kept, like the retryRespondMaxAge check.
        let logged = if now.saturating_sub(sent_at) > send_log::MAX_AGE {
            None
        } else {
            self.store.logged_for(&sender.service_id, sent_at)?
        };
        if let Some(logged) = logged {
            self.store.add_undelivered(logged, &sender.service_id, None, now)?;
        } else {
            log::info!("they asked for a message we no longer have");
            if closed {
                self.store.queue_null_message(&sender.service_id, now)?;
            }
        }
        self.wanted.outbox.notify_one();
        Ok(())
    }

    /// Handles what an envelope carried. A change to a message that isn't
    /// here waits for it.
    fn handle_content(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        content: proto::Content,
    ) -> Result<Vec<Event>> {
        match self.dispatch(envelope, sender, &content) {
            Err(ReceiveError::NoMessage(author, sent_at)) => {
                self.wait_for_message(envelope, sender, &author, sent_at, content)?;
                Ok(Vec::new())
            }
            result => result,
        }
    }

    /// Keeps a change to the message `author` sent at `sent_at` for when
    /// that comes, as long as Signal-Desktop would.
    fn wait_for_message(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        author: &str,
        sent_at: u64,
        mut change: proto::Content,
    ) -> Result<()> {
        use proto::content::Content;
        use sync_message::Content::{Sent, ViewOnceOpen};

        log::info!("a change to a message that isn't here waits for it");
        let max_age = match &mut change.content {
            Some(Content::SyncMessage(sync))
                if !matches!(sync.content, Some(Sent(_) | ViewOnceOpen(_))) =>
            {
                early_changes::SYNC_MAX_AGE
            }
            // Taken already; they may have a newer one by then.
            Some(Content::DataMessage(message)) => {
                message.profile_key = None;
                unprocessed::MAX_AGE
            }
            _ => unprocessed::MAX_AGE,
        };
        let envelope = proto::Envelope {
            content: None,
            ..envelope.clone()
        };
        self.store.keep_early_change(
            author,
            sent_at,
            &EarlyChange {
                sender: sender.service_id.clone(),
                device: sender.device.into(),
                envelope: envelope.encode_to_vec(),
                content: change.encode_to_vec(),
            },
            now_millis() + max_age,
        )?;
        Ok(())
    }

    /// What waited for a message, or a version of one, that's here now;
    /// none when nothing did.
    fn apply_early_changes(&self, author: &str, sent_at: u64) -> Result<Option<Vec<Event>>> {
        let changes = self.store.take_early_changes(author, sent_at)?;
        if changes.is_empty() {
            return Ok(None);
        }
        let mut events = Vec::new();
        for change in changes {
            let sender = Sender {
                service_id: change.sender,
                device: DeviceId::try_from(change.device)
                    .map_err(|_| ReceiveError::Malformed("device"))?,
                e164: None,
                place: None,
                newer: Newer::Unfetched,
            };
            let envelope = proto::Envelope::decode(change.envelope.as_slice())?;
            let content = proto::Content::decode(change.content.as_slice())?;
            match self.handle_content(&envelope, &sender, content) {
                Ok(more) => events.extend(more),
                Err(error) => log::warn!("a change that came early failed: {error}"),
            }
        }
        Ok(Some(events))
    }

    fn dispatch(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        content: &proto::Content,
    ) -> Result<Vec<Event>> {
        use proto::content::Content;

        match &content.content {
            Some(Content::DataMessage(message)) => {
                self.handle_data_message(envelope, sender, message)
            }
            Some(Content::EditMessage(edit)) => {
                let Some(message) = edit.data_message.as_ref() else {
                    return Ok(Vec::new());
                };
                let (conversation_id, _) = self.conversation_for(
                    message.group_v2.as_ref(),
                    || Ok(sender.service_id.clone()),
                    Some(&sender.service_id),
                )?;
                if self.is_blocked(&sender.service_id, &conversation_id)? {
                    return Ok(Vec::new());
                }
                let events = self.apply_edit(
                    &conversation_id,
                    &sender.service_id,
                    edit.target_sent_timestamp(),
                    message,
                    envelope.server_timestamp(),
                )?;
                if !events.is_empty() {
                    self.confirm_delivery(envelope, sender, &conversation_id, message.timestamp())?;
                }
                Ok(events)
            }
            Some(Content::SyncMessage(sync)) if sender.service_id == self.aci.service_id_string() => {
                let mut events = self.handle_read_sync(envelope, sender, &sync.read)?;
                events.extend(self.handle_viewed_sync(envelope, sender, &sync.viewed)?);
                match &sync.content {
                    Some(sync_message::Content::ViewOnceOpen(open)) => {
                        events.extend(self.handle_view_once_open(open)?);
                    }
                    Some(sync_message::Content::Sent(sent)) => {
                        events.extend(self.handle_sent_transcript(envelope, sender, sent)?);
                    }
                    Some(sync_message::Content::DeleteForMe(delete)) => {
                        events.extend(self.handle_delete_for_me(envelope, sender, delete)?);
                    }
                    Some(sync_message::Content::Verified(verified)) => {
                        events.extend(self.handle_verified_sync(verified)?);
                    }
                    Some(sync_message::Content::MessageRequestResponse(response)) => {
                        let from_phone = u32::from(sender.device) == PHONE;
                        events.extend(self.handle_message_request_response(response, from_phone)?);
                    }
                    Some(sync_message::Content::Blocked(blocked)) => {
                        events.extend(self.handle_blocked_sync(blocked)?);
                    }
                    Some(sync_message::Content::CallEvent(event)) => {
                        events.extend(self.handle_call_event(event)?);
                    }
                    Some(sync_message::Content::CallLogEvent(event)) => {
                        events.extend(self.handle_call_log_event(event)?);
                    }
                    // Like Signal-Desktop's onCallLinkUpdateSync; what the
                    // link is called the UI asks the call server.
                    Some(sync_message::Content::CallLinkUpdate(update)) => {
                        if let Some(root_key) = &update.root_key
                            && self
                                .store
                                .remember_call_link(
                                    root_key,
                                    update.admin_passkey.as_deref(),
                                    now_millis(),
                                )?
                                .is_some()
                        {
                            events.push(Event::CallLinks {
                                links: self.store.call_links()?,
                            });
                        }
                    }
                    Some(sync_message::Content::Contacts(contacts)) => {
                        // Downloaded by the contacts worker, off this thread.
                        if let Some(blob) = &contacts.blob {
                            self.store
                                .put_item(crate::contacts::PENDING_ITEM, &blob.encode_to_vec())?;
                            self.wanted.contacts.notify_one();
                        }
                    }
                    Some(sync_message::Content::Keys(keys)) => {
                        // Taken over by the storage worker, which reads
                        // what they open.
                        self.store
                            .put_item(crate::account::NEW_KEYS_ITEM, &keys.encode_to_vec())?;
                        self.wanted.storage.notify_one();
                    }
                    Some(sync_message::Content::PniChangeNumber(change)) => {
                        self.handle_number_change(envelope, change)?;
                    }
                    // The phone renamed us; the name is fetched, like
                    // Signal-Desktop's onDeviceNameChangeSync.
                    Some(sync_message::Content::DeviceNameChange(_)) => {
                        self.wanted.device_name.notify_one();
                    }
                    Some(sync_message::Content::Configuration(configuration)) => {
                        if let Some(enabled) = configuration.read_receipts {
                            log::info!("read receipts turned {}", if enabled { "on" } else { "off" });
                            crate::account::set_read_receipts(&self.store, enabled)?;
                        }
                        if let Some(enabled) = configuration.typing_indicators {
                            crate::account::set_typing_indicators(&self.store, enabled)?;
                        }
                        if let Some(enabled) = configuration.link_previews {
                            crate::account::set_link_previews(&self.store, enabled)?;
                            events.push(Event::phone_settings(&self.store));
                        }
                    }
                    Some(sync_message::Content::FetchLatest(fetch))
                        if fetch.r#type() == sync_message::fetch_latest::Type::StorageManifest =>
                    {
                        self.wanted.storage.notify_one();
                    }
                    Some(sync_message::Content::FetchLatest(fetch))
                        if fetch.r#type() == sync_message::fetch_latest::Type::LocalProfile =>
                    {
                        self.wanted
                            .own_profile
                            .store(true, Relaxed);
                        self.wanted.profiles.notify_one();
                    }
                    _ => {}
                }
                Ok(events)
            }
            Some(Content::SyncMessage(_)) => {
                log::warn!("dropping sync message from someone else");
                Ok(Vec::new())
            }
            Some(Content::CallMessage(message)) => {
                self.handle_call_message(envelope, sender, message)
            }
            Some(Content::ReceiptMessage(receipt)) => {
                let status = match receipt.r#type() {
                    receipt_message::Type::Delivery => MessageStatus::Delivered,
                    receipt_message::Type::Read | receipt_message::Type::Viewed => {
                        MessageStatus::Read
                    }
                };
                self.handle_receipts(
                    &sender.service_id,
                    &receipt.timestamp,
                    status,
                    envelope.server_timestamp(),
                )
            }
            Some(Content::TypingMessage(typing)) => self.handle_typing(sender, typing),
            _ => Ok(Vec::new()),
        }
    }

    /// The phone changed our number: the keys of the identity that goes
    /// with it open what comes for it from now on, and our account follows
    /// once they're stored (`Shared::take_new_number`). Mirrors
    /// Signal-Desktop's `#handlePNIChangeNumber`.
    fn handle_number_change(
        &self,
        envelope: &proto::Envelope,
        change: &sync_message::PniChangeNumber,
    ) -> Result<()> {
        fn given(bytes: &Option<Vec<u8>>) -> Option<&[u8]> {
            bytes.as_deref().filter(|bytes| !bytes.is_empty())
        }
        // Here it's a plain UUID.
        let pni = match given(&envelope.updated_pni_binary) {
            Some(bytes) => uuid::Uuid::from_slice(bytes).ok(),
            None => envelope.updated_pni().parse().ok(),
        };
        let (Some(pni), Some(identity), Some(signed), Some(registration_id), Some(number)) = (
            pni.map(Pni::from),
            given(&change.identity_key_pair),
            given(&change.signed_pre_key),
            change.registration_id,
            change.new_e164.clone().filter(|number| !number.is_empty()),
        ) else {
            log::warn!("dropping a change of our number that lacks something");
            return Ok(());
        };
        let key_pair = IdentityKeyPair::try_from(identity)?;
        let signed = SignedPreKeyRecord::deserialize(signed)?;
        let last_resort = given(&change.last_resort_kyber_pre_key)
            .map(KyberPreKeyRecord::deserialize)
            .transpose()?;
        self.store.set_new_numbers_keys(&signed, last_resort.as_ref())?;
        self.store.put_item(
            account::NEW_NUMBER_ITEM,
            &account::NewNumber {
                number,
                pni: pni.service_id_string(),
                identity: identity.to_vec(),
                registration_id,
            },
        )?;
        let store = self.aci_store.for_number(key_pair, registration_id);
        *self.pni.lock().expect("not poisoned") = Some((pni, store));
        self.wanted.number_check.store(false, Relaxed);
        self.wanted.keys.notify_one();
        Ok(())
    }

    /// `recipient` got or read what we sent at these times.
    fn handle_receipts(
        &self,
        recipient: &str,
        sent_at: &[u64],
        status: MessageStatus,
        at: u64,
    ) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        for &sent_at in sent_at {
            if let Some(message) = self.store.record_receipt(recipient, sent_at, status, at)? {
                events.push(Event::MessageUpdated { message });
            }
        }
        Ok(events)
    }

    /// Someone started or stopped typing to us or in a group. Mirrors
    /// Signal-Desktop's `onTyping`: nothing shows when our setting is off,
    /// or for our own devices, the blocked and people outside the group.
    fn handle_typing(&self, sender: &Sender, typing: &proto::TypingMessage) -> Result<Vec<Event>> {
        if !crate::account::typing_indicators(&self.store)
            || sender.service_id == self.aci.service_id_string()
        {
            return Ok(Vec::new());
        }
        let conversation_id = match typing.group_id.as_deref().filter(|id| !id.is_empty()) {
            Some(group_id) => {
                let id = groups::conversation_id_of(group_id);
                let Some(group) = self.store.group(&id)? else {
                    return Ok(Vec::new());
                };
                if !group.is_member || !group.members.contains(&sender.service_id) {
                    log::warn!("dropping typing from outside a group");
                    return Ok(Vec::new());
                }
                id
            }
            None => sender.service_id.clone(),
        };
        if self.is_blocked(&sender.service_id, &conversation_id)? {
            return Ok(Vec::new());
        }
        Ok(vec![Event::Typing {
            conversation_id,
            sender: sender.service_id.clone(),
            device: sender.device.into(),
            started: typing.action() == proto::typing_message::Action::Started,
        }])
    }

    /// A 1:1 call's signaling, for the calls library. Mirrors
    /// Signal-Desktop's `handleCallingMessage` (MessageReceiver.preload.ts
    /// and calling.preload.ts).
    fn handle_call_message(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        message: &proto::CallMessage,
    ) -> Result<Vec<Event>> {
        let ours = sender.service_id == self.aci.service_id_string();
        // Group calls' own messages, also from our other devices, as when
        // a ring was answered there.
        if let Some(opaque) = &message.opaque {
            let (Some(data), Some(aci)) = (
                opaque.data.clone(),
                Aci::parse_from_service_id_string(&sender.service_id),
            ) else {
                return Ok(Vec::new());
            };
            if !ours && self.is_blocked(&sender.service_id, &sender.service_id)? {
                return Ok(Vec::new());
            }
            use proto::call_message::opaque::Urgency;
            return Ok(vec![Event::CallOpaque {
                sender: serde_bytes::ByteBuf::from(aci.service_id_binary()),
                sender_device: sender.device.into(),
                receiver_device: self.device_id.into(),
                age_secs: now_millis().saturating_sub(envelope.server_timestamp()) / 1000,
                data: serde_bytes::ByteBuf::from(data),
                urgent: opaque.urgency() == Urgency::HandleImmediately,
            }]);
        }
        if ours
            || message
                .destination_device_id
                .is_some_and(|device| device != u32::from(self.device_id))
        {
            return Ok(Vec::new());
        }
        let Some((call_id, signal)) = crate::calls::from_proto(message) else {
            return Ok(Vec::new());
        };
        if self.is_blocked(&sender.service_id, &sender.service_id)? {
            return Ok(Vec::new());
        }
        let Some((identity, _)) = self.store.identity(&sender.service_id)? else {
            log::warn!("dropping call signaling from someone without an identity key");
            return Ok(Vec::new());
        };
        self.store
            .ensure_conversation(&sender.service_id, ConversationKind::Direct)?;
        Ok(vec![Event::CallSignal {
            peer: sender.service_id.clone(),
            call_id,
            sender_device: sender.device.into(),
            receiver_device: self.device_id.into(),
            age_secs: now_millis().saturating_sub(envelope.server_timestamp()) / 1000,
            signal,
            sender_identity_key: identity.serialize()[1..].to_vec(),
            receiver_identity_key: self.identity_key.clone(),
            accepted: self.store.is_trusted(&sender.service_id)?,
        }])
    }

    /// A call as it went on another of our devices, for the history here.
    /// Mirrors Signal-Desktop's `updateCallHistoryFromRemoteEvent`.
    fn handle_call_event(&self, event: &proto::sync_message::CallEvent) -> Result<Vec<Event>> {
        let Some(details) = crate::call_history::from_sync(event) else {
            log::warn!("dropping a call event we can't read");
            return Ok(Vec::new());
        };
        match details.mode {
            crate::call_history::CallMode::Direct => self
                .store
                .ensure_conversation(&details.peer_id, ConversationKind::Direct)?,
            _ if self.store.conversation(&details.peer_id)?.is_none() => {
                return Ok(Vec::new());
            }
            _ => {}
        }
        let update = self.store.apply_call_event(&details)?;
        self.call_update_events(&details.peer_id, update)
    }

    fn call_update_events(
        &self,
        peer_id: &str,
        update: crate::call_history::CallUpdate,
    ) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let changed = update.added.is_some() || update.updated.is_some() || update.removed.is_some();
        if let Some(message) = update.added {
            events.push(Event::MessageAdded { message });
        }
        if let Some(message) = update.updated {
            events.push(Event::MessageUpdated { message });
        }
        if let Some(message_id) = update.removed {
            events.push(Event::MessageRemoved {
                conversation_id: peer_id.to_owned(),
                message_id,
            });
        }
        if changed && let Some(conversation) = self.store.conversation(peer_id)? {
            events.push(Event::ConversationUpdated { conversation });
        }
        Ok(events)
    }

    /// Call history cleared or read on another of our devices. Mirrors
    /// Signal-Desktop's `onCallLogEventSync`.
    fn handle_call_log_event(
        &self,
        event: &proto::sync_message::CallLogEvent,
    ) -> Result<Vec<Event>> {
        use proto::sync_message::call_log_event::Type;
        let before = event.timestamp();
        // 16 bytes are a person's ACI, 32 a group's id or a call link's room.
        let peer = event.conversation_id.as_deref().map(|bytes| {
            if let Some(aci) = Aci::parse_from_service_id_binary(bytes) {
                ServiceId::from(aci).service_id_string()
            } else {
                let group = crate::groups::conversation_id_of(bytes);
                match self.store.conversation(&group) {
                    Ok(Some(_)) => group,
                    _ => hex::encode(bytes),
                }
            }
        });
        let mut events = Vec::new();
        match event.r#type() {
            Type::Clear | Type::ClearInConversation => {
                let peer = (event.r#type() == Type::ClearInConversation)
                    .then_some(peer)
                    .flatten();
                let removed = self.store.clear_call_history(before, peer.as_deref())?;
                let mut chats = Vec::new();
                for (conversation_id, message_id) in removed {
                    events.push(Event::MessageRemoved {
                        conversation_id: conversation_id.clone(),
                        message_id,
                    });
                    if !chats.contains(&conversation_id) {
                        chats.push(conversation_id);
                    }
                }
                for id in chats {
                    if let Some(conversation) = self.store.conversation(&id)? {
                        events.push(Event::ConversationUpdated { conversation });
                    }
                }
            }
            Type::MarkedAsRead | Type::MarkedAsReadInConversation => {
                let peer = (event.r#type() == Type::MarkedAsReadInConversation)
                    .then_some(peer)
                    .flatten();
                for id in self.store.mark_calls_read(before, peer.as_deref())? {
                    if let Some(conversation) = self.store.conversation(&id)? {
                        events.push(Event::ConversationUpdated { conversation });
                    }
                }
            }
        }
        Ok(events)
    }

    /// The conversation a message belongs to. Groups are remembered with
    /// the revision the message was sent at, so the group state is fetched
    /// when we're behind.
    /// The chat a message is in. A group first heard of from `author` is
    /// one they brought us into.
    fn conversation_for(
        &self,
        group: Option<&proto::GroupContextV2>,
        direct: impl FnOnce() -> Result<String>,
        author: Option<&str>,
    ) -> Result<(String, Option<GroupContext>)> {
        let Some(group) = group else {
            let id = direct()?;
            self.store.ensure_conversation(&id, ConversationKind::Direct)?;
            return Ok((id, None));
        };
        let master_key = group.master_key.as_deref().unwrap_or_default();
        let secret =
            groups::secret_params(master_key).ok_or(ReceiveError::Malformed("group context"))?;
        let id = groups::conversation_id(&secret);
        let known = self.store.has_group(&id)?;
        self.store.ensure_group(&id, master_key, group.revision())?;
        if !known && let Some(author) = author {
            self.store.set_group_added_by(&id, author)?;
        }
        self.wanted.groups.notify_one();
        let change = group
            .group_change
            .as_deref()
            .filter(|change| !change.is_empty())
            .and_then(|change| groups::decode_change(&secret, change));
        Ok((id, Some(GroupContext { change })))
    }

    /// Why `sender` can't send a message to a group at a revision, or with
    /// `any_member` a reaction or a vote. If that's newer than the group we
    /// know, it has to be fetched before we can tell, as in
    /// Signal-Desktop's `handleDataMessage`; if it's older and we fetched
    /// ahead of the messages, things may have been different.
    fn group_refuses(
        &self,
        conversation_id: &str,
        sender: &Sender,
        revision: u32,
        any_member: bool,
    ) -> Result<Option<&'static str>> {
        let Some(group) = self.store.group_sender(conversation_id, &sender.service_id)? else {
            return Ok(None);
        };
        let Some(why) = group.refused(any_member) else {
            return Ok(None);
        };
        let revision = i64::from(revision);
        let behind = revision > group.revision
            && revision > self.store.followed_revision(conversation_id)?;
        match sender.newer {
            Newer::Waits if behind => Err(ReceiveError::GroupBehind {
                id: conversation_id.to_owned(),
                known: group.revision >= 0,
            }),
            Newer::Unfetched if behind => Ok(None),
            Newer::Refetched => Ok(Some(why)),
            _ if group.ahead && !behind => Ok(None),
            _ => Ok(Some(why)),
        }
    }

    /// Tells someone their message got here when it came sealed, as the
    /// server that would doesn't know who sent it; not before we accept
    /// their chat. Like Signal-Desktop's handleDataMessage and
    /// handleEditMessage.
    fn confirm_delivery(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        conversation_id: &str,
        sent_at: u64,
    ) -> Result<()> {
        if envelope.r#type() == envelope::Type::UnidentifiedSender
            && self.store.is_accepted(conversation_id)?
        {
            self.store.queue_receipt(
                ReceiptKind::Delivered,
                conversation_id,
                &sender.service_id,
                sent_at,
            )?;
            self.wanted.receipts.notify_one();
        }
        Ok(())
    }

    fn handle_data_message(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        message: &proto::DataMessage,
    ) -> Result<Vec<Event>> {
        self.store
            .ensure_conversation(&sender.service_id, ConversationKind::Direct)?;
        if let Some(e164) = &sender.e164 {
            self.store.set_conversation_e164(&sender.service_id, e164)?;
        }
        if let Some(profile_key) = message.profile_key.as_deref().filter(|key| key.len() == 32) {
            self.store
                .set_conversation_profile_key(&sender.service_id, profile_key)?;
        }
        let (conversation_id, group) =
            self.conversation_for(
                message.group_v2.as_ref(),
                || Ok(sender.service_id.clone()),
                Some(&sender.service_id),
            )?;
        if self.is_blocked(&sender.service_id, &conversation_id)? {
            return Ok(Vec::new());
        }
        // Someone joined the group's call: a nudge to look who's in it,
        // not a message; mirrors Signal-Desktop's
        // handleGroupCallUpdateMessage.
        if let Some(update) = &message.group_call_update
            && group_conversation(&conversation_id)
        {
            return Ok(vec![Event::GroupCallUpdate {
                conversation_id,
                era_id: update.era_id.clone(),
            }]);
        }
        if let Some(delete) = &message.delete {
            return self.apply_remote_delete(
                &conversation_id,
                &sender.service_id,
                delete.target_sent_timestamp(),
                envelope.server_timestamp(),
            );
        }
        if let Some(changed) =
            self.apply_pin_or_admin_delete(&conversation_id, sender, message, envelope)?
        {
            return Ok(changed);
        }
        if about_a_story(message) {
            return Ok(Vec::new());
        }
        if (message.reaction.is_some() || message.poll_vote.is_some())
            && let Some(context) = &message.group_v2
            && let Some(why) =
                self.group_refuses(&conversation_id, sender, context.revision(), true)?
        {
            log::warn!("dropping a reaction or vote: {why}");
            return Ok(Vec::new());
        }
        let timestamp = message.timestamp.unwrap_or(envelope.client_timestamp());
        if let Some(reaction) = &message.reaction {
            return self.apply_reaction(
                &conversation_id,
                &sender.service_id,
                reaction,
                timestamp,
            );
        }
        if let Some(vote) = &message.poll_vote {
            return self.apply_poll_vote(&conversation_id, &sender.service_id, vote, timestamp, false);
        }
        if let Some(terminate) = &message.poll_terminate {
            return self.apply_poll_terminate(
                &conversation_id,
                sender,
                terminate.target_sent_timestamp(),
                timestamp,
            );
        }
        let sent_at = timestamp;
        let direct = group.is_none();
        let change = match group.and_then(|group| group.change) {
            Some(change) if self.store.follow_group_change(&conversation_id, &change)? => {
                Some(change)
            }
            _ => None,
        };
        let mut content = content(message, false);
        let empty =
            content.body.is_empty() && content.attachments.is_empty() && !content.view_once;
        // It may have to wait for its group, so before anything shows.
        let refused = match &message.group_v2 {
            Some(context) if !empty => {
                self.group_refuses(&conversation_id, sender, context.revision(), false)?
            }
            _ => None,
        };
        let mut events = Vec::new();
        if let Some(change) = change {
            // An admin answered our request to join.
            let us = self.aci.service_id_string();
            let answered = change.updates.iter().any(|update| {
                matches!(
                    update,
                    groups::GroupUpdate::JoinApproved { member }
                        | groups::GroupUpdate::JoinDenied { member }
                        if *member == us
                )
            });
            if answered {
                self.store.clear_join_request(&conversation_id)?;
            }
            let mut stored = self.store.insert_group_change(
                &conversation_id,
                &sender.service_id,
                sender.device.into(),
                sent_at,
                now_millis(),
                &change,
            )?;
            // Like in Signal-Desktop's extractDiffs, that someone ended the
            // group is news, unlike other changes.
            if change.updates.contains(&groups::GroupUpdate::Terminated)
                && change.actor.as_ref() != Some(&us)
                && let Some(notice) = stored
            {
                stored = Some(self.store.mark_notice_unread(notice)?);
            }
            events.extend(self.message_events(&conversation_id, stored)?);
        }
        if direct {
            events.extend(self.apply_timer(&conversation_id, &sender.service_id, message, sent_at)?);
        }
        if let Some(why) = refused {
            log::warn!("dropping a group message: {why}");
        }
        if empty || refused.is_some() {
            return Ok(events);
        }
        if !self.store.is_trusted(&conversation_id)? {
            content.hold_downloads();
        }
        // The countdown starts once we read it.
        let quoted = quote(message);
        let new = NewMessage {
            conversation_id: &conversation_id,
            author: &sender.service_id,
            author_device: sender.device.into(),
            sent_at,
            received_at: now_millis(),
            outgoing: false,
            body: &content.body,
            status: MessageStatus::Delivered,
            attachments: &content.attachments,
            quote: quoted.as_ref(),
            expire_timer: message.expire_timer(),
            expires_at: None,
            body_ranges: &content.ranges,
            link_preview: content.preview.as_ref(),
        };
        let mut stored = self.store.insert_message_at(&new, sender.place)?;
        self.mark_unsupported(&content, &mut stored)?;
        self.mark_view_once(&content, &mut stored)?;
        self.attach_poll(&content, &mut stored)?;
        self.attach_contact(&content, &mut stored)?;
        if let Some(message) = &stored {
            self.store.unarchive_for_message(&conversation_id)?;
            if let Some(guid) = server_guid(envelope) {
                self.store.set_server_guid(message.id, &guid)?;
            }
            self.confirm_delivery(envelope, sender, &conversation_id, sent_at)?;
        }
        self.queue_downloads(&content.attachments);
        self.queue_preview_download(content.preview.as_ref());
        events.extend(self.new_message_events(&conversation_id, stored)?);
        Ok(events)
    }

    /// A message we sent from another of our devices.
    fn handle_sent_transcript(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        sent: &proto::sync_message::Sent,
    ) -> Result<Vec<Event>> {
        let destination = || {
            let destination = parse_service_id(
                sent.destination_service_id_binary.as_deref(),
                sent.destination_service_id.as_deref(),
            )
            .ok_or(ReceiveError::Malformed("sent transcript destination"))?;
            Ok(destination.service_id_string())
        };
        if let Some(edit) = &sent.edit_message
            && let Some(message) = edit.data_message.as_ref()
        {
            let (conversation_id, _) =
                self.conversation_for(message.group_v2.as_ref(), destination, None)?;
            return self.apply_edit(
                &conversation_id,
                &sender.service_id,
                edit.target_sent_timestamp(),
                message,
                envelope.server_timestamp(),
            );
        }
        let Some(message) = sent.message.as_ref() else {
            return Ok(Vec::new());
        };
        let (conversation_id, group) =
            self.conversation_for(message.group_v2.as_ref(), destination, None)?;
        if let Some(delete) = &message.delete {
            return self.apply_remote_delete(
                &conversation_id,
                &sender.service_id,
                delete.target_sent_timestamp(),
                envelope.server_timestamp(),
            );
        }
        if let Some(changed) =
            self.apply_pin_or_admin_delete(&conversation_id, sender, message, envelope)?
        {
            return Ok(changed);
        }
        if about_a_story(message) {
            return Ok(Vec::new());
        }
        let timestamp = sent.timestamp.or(message.timestamp).unwrap_or_default();
        if let Some(reaction) = &message.reaction {
            return self.apply_reaction(
                &conversation_id,
                &sender.service_id,
                reaction,
                timestamp,
            );
        }
        if let Some(vote) = &message.poll_vote {
            return self.apply_poll_vote(&conversation_id, &sender.service_id, vote, timestamp, true);
        }
        if let Some(terminate) = &message.poll_terminate {
            return self.apply_poll_terminate(
                &conversation_id,
                sender,
                terminate.target_sent_timestamp(),
                timestamp,
            );
        }
        if group.is_none()
            && let Some(e164) = sent.destination_e164.as_deref().filter(|e164| !e164.is_empty())
        {
            self.store.set_conversation_e164(&conversation_id, e164)?;
        }
        let sent_at = timestamp;
        let mut events = Vec::new();
        let direct = group.is_none();
        if let Some(change) = group.and_then(|group| group.change)
            && self.store.follow_group_change(&conversation_id, &change)?
        {
            let stored = self.store.insert_group_change(
                &conversation_id,
                &sender.service_id,
                sender.device.into(),
                sent_at,
                now_millis(),
                &change,
            )?;
            events.extend(self.message_events(&conversation_id, stored)?);
        }
        if direct {
            events.extend(self.apply_timer(&conversation_id, &sender.service_id, message, sent_at)?);
        }
        let content = content(message, true);
        if content.body.is_empty() && content.attachments.is_empty() && !content.view_once {
            return Ok(events);
        }
        // Our messages count down from when they were sent.
        let timer = Timer {
            seconds: message.expire_timer(),
            version: None,
        };
        let start = sent.expiration_start_timestamp.unwrap_or(sent_at).min(now_millis());
        let quoted = quote(message);
        let new = NewMessage {
            conversation_id: &conversation_id,
            author: &sender.service_id,
            author_device: sender.device.into(),
            sent_at,
            received_at: now_millis(),
            outgoing: true,
            body: &content.body,
            status: MessageStatus::Sent,
            attachments: &content.attachments,
            quote: quoted.as_ref(),
            expire_timer: timer.seconds,
            expires_at: timer.expires_at(start),
            body_ranges: &content.ranges,
            link_preview: content.preview.as_ref(),
        };
        let mut stored = self.store.insert_message_at(&new, sender.place)?;
        self.mark_unsupported(&content, &mut stored)?;
        self.mark_view_once(&content, &mut stored)?;
        self.attach_poll(&content, &mut stored)?;
        self.attach_contact(&content, &mut stored)?;
        self.wanted.expiry.notify_one();
        if stored.is_some() {
            self.store.unarchive_for_message(&conversation_id)?;
            // Writing there accepts it.
            self.wanted.accepted();
        }
        self.queue_downloads(&content.attachments);
        self.queue_preview_download(content.preview.as_ref());
        events.extend(self.new_message_events(&conversation_id, stored)?);
        Ok(events)
    }

    /// Messages from someone blocked, or in a blocked group, are dropped,
    /// like Signal-Desktop's `MessageReceiver` does.
    fn is_blocked(&self, sender: &str, conversation_id: &str) -> Result<bool> {
        let blocked = self.store.is_blocked(sender)?
            || (conversation_id != sender && self.store.is_blocked(conversation_id)?);
        if blocked {
            log::info!("dropping a message from someone blocked");
        }
        Ok(blocked)
    }

    /// A message request answered on another of our devices: blocking
    /// and accepting (which unblocks) apply here too. Mirrors
    /// Signal-Desktop's `onMessageRequestResponse`.
    fn handle_message_request_response(
        &self,
        response: &proto::sync_message::MessageRequestResponse,
        from_phone: bool,
    ) -> Result<Vec<Event>> {
        use sync_message::message_request_response::Type;
        let group_id = response.group_id.as_deref().filter(|id| !id.is_empty());
        let id = match group_id {
            Some(group_id) => groups::conversation_id_of(group_id),
            None => {
                let Some(thread) = parse_service_id(
                    response.thread_aci_binary.as_deref(),
                    response.thread_aci.as_deref(),
                ) else {
                    return Ok(Vec::new());
                };
                thread.service_id_string()
            }
        };
        let (blocked, delete) = match response.r#type() {
            Type::Accept => (Some(false), false),
            Type::Block | Type::BlockAndSpam => (Some(true), false),
            Type::BlockAndDelete => (Some(true), true),
            Type::Delete => (None, true),
            _ => return Ok(Vec::new()),
        };
        let kind = if group_id.is_some() {
            ConversationKind::Group
        } else {
            ConversationKind::Direct
        };
        self.store.ensure_conversation(&id, kind)?;
        if let Some(blocked) = blocked {
            if from_phone {
                self.store.apply_phone_blocked(&id, blocked)?;
            } else {
                self.store.set_blocked(&id, blocked)?;
            }
            self.wanted.accepted();
        }
        if delete {
            self.store.stop_sharing_profile(&id)?;
            self.store.delete_conversation_messages(&id, None, false)?;
            return self.cleared_conversation_events(id);
        }
        Ok(self
            .store
            .conversation(&id)?
            .map(|conversation| Event::ConversationUpdated { conversation })
            .into_iter()
            .collect())
    }

    /// Everyone the phone has blocked, which it sends when that changes
    /// and when we ask. Mirrors Signal-Desktop's `_handleBlocked`: older
    /// phones say it in other fields, where no people at all means
    /// nothing. Groups we don't know of can't be blocked.
    fn handle_blocked_sync(&self, blocked: &sync_message::Blocked) -> Result<Vec<Event>> {
        let modern = !blocked.blocked_e164s.is_empty()
            || !blocked.blocked_acis.is_empty()
            || !blocked.blocked_groups.is_empty();
        let (numbers, people, groups): (Vec<_>, Vec<_>, Vec<_>) = if modern {
            (
                blocked.blocked_e164s.iter().filter_map(|item| item.e164.as_ref()).collect(),
                blocked
                    .blocked_acis
                    .iter()
                    .filter_map(|item| parse_service_id(item.aci_binary.as_deref(), None))
                    .collect(),
                blocked.blocked_groups.iter().filter_map(|item| item.group_id.as_ref()).collect(),
            )
        } else {
            let mut people: Vec<_> = blocked
                .acis_binary
                .iter()
                .filter_map(|aci| parse_service_id(Some(aci), None))
                .collect();
            if people.is_empty() {
                people = blocked
                    .acis
                    .iter()
                    .filter_map(|aci| parse_service_id(None, Some(aci)))
                    .collect();
            }
            (blocked.numbers.iter().collect(), people, blocked.group_ids.iter().collect())
        };
        let lists_people = modern || !people.is_empty() || groups.is_empty();
        let mut listed = BTreeSet::new();
        for person in people {
            let id = person.service_id_string();
            self.store.ensure_conversation(&id, ConversationKind::Direct)?;
            listed.insert(id);
        }
        for number in numbers {
            listed.extend(self.store.conversation_with_number(number)?);
        }
        for group in groups {
            let id = groups::conversation_id_of(group);
            if self.store.group(&id)?.is_some() {
                listed.insert(id);
            }
        }
        let mut events = Vec::new();
        for id in self.store.apply_phone_blocks(&listed, lists_people)? {
            events.extend(
                self.store
                    .conversation(&id)?
                    .map(|conversation| Event::ConversationUpdated { conversation }),
            );
        }
        if !events.is_empty() {
            self.wanted.accepted();
        }
        Ok(events)
    }

    /// We verified a contact's safety number on another device.
    fn handle_verified_sync(&self, verified: &proto::Verified) -> Result<Vec<Event>> {
        let Some(contact) = parse_service_id(
            verified.destination_aci_binary.as_deref(),
            verified.destination_aci.as_deref(),
        ) else {
            return Ok(Vec::new());
        };
        let Some(key) = verified
            .identity_key
            .as_deref()
            .and_then(|key| IdentityKey::decode(key).ok())
        else {
            return Ok(Vec::new());
        };
        let id = contact.service_id_string();
        let notice = self.store.apply_verified_elsewhere(
            &id,
            &key,
            VerifiedState::from_proto(verified.state()),
            true,
            now_millis(),
        )?;
        let mut events = self.message_events(&id, notice)?;
        if events.is_empty()
            && let Some(conversation) = self.store.conversation(&id)?
        {
            events.push(Event::ConversationUpdated { conversation });
        }
        Ok(events)
    }

    /// A 1:1 message brings its sender's timer, which replaces ours unless
    /// it's older. Mirrors `handleDataMessage` in Signal-Desktop's
    /// `ts/messages/handleDataMessage.preload.ts`.
    fn apply_timer(
        &self,
        conversation_id: &str,
        actor: &str,
        message: &proto::DataMessage,
        sent_at: u64,
    ) -> Result<Vec<Event>> {
        let notice = self.store.apply_timer(
            conversation_id,
            actor,
            message.expire_timer(),
            message.expire_timer_version(),
            sent_at,
        )?;
        self.message_events(conversation_id, notice)
    }

    /// `author` deleted their message sent at `target` for everyone.
    /// Mirrors `canReceiveDeleteForEveryone` in Signal-Desktop's
    /// `ts/util/canDeleteForEveryone.preload.ts`.
    fn apply_remote_delete(
        &self,
        conversation_id: &str,
        author: &str,
        target: u64,
        server_timestamp: u64,
    ) -> Result<Vec<Event>> {
        let message = self.changed_message(author, target)?;
        if message.conversation_id != conversation_id || message.service || message.deleted {
            log::warn!("dropping a delete that doesn't match its message");
            return Ok(Vec::new());
        }
        if server_timestamp.saturating_sub(message.sent_at) > MAX_REMOTE_CHANGE_AGE {
            log::warn!("dropping a delete for an old message");
            return Ok(Vec::new());
        }
        let pinned = self.store.unpin_message(message.id)?;
        self.store.mark_deleted(message.id)?;
        let mut events = self.updated_message_events(conversation_id, message.id)?;
        if pinned {
            events.extend(self.pins_event(conversation_id)?);
        }
        Ok(events)
    }

    /// A group admin's delete, or a pin or unpin, from someone or from us
    /// on another device. None when the message is none of those.
    fn apply_pin_or_admin_delete(
        &self,
        conversation_id: &str,
        sender: &Sender,
        message: &proto::DataMessage,
        envelope: &proto::Envelope,
    ) -> Result<Option<Vec<Event>>> {
        let target = |author: Option<&[u8]>, sent_at: u64| -> Result<Option<StoredMessage>> {
            let Some(author) = parse_service_id(author, None) else {
                return Err(ReceiveError::Malformed("target author"));
            };
            let found = match self.changed_message(&author.service_id_string(), sent_at) {
                // Pins don't wait, like in Signal-Desktop's
                // PinnedMessages.
                Err(ReceiveError::NoMessage(..)) if message.admin_delete.is_none() => {
                    log::info!("dropping a pin of a message we don't have");
                    return Ok(None);
                }
                found => found?,
            };
            if found.conversation_id != conversation_id || found.service || found.deleted {
                log::warn!("dropping a change that doesn't match its message");
                return Ok(None);
            }
            Ok(Some(found))
        };
        let rights = if group_conversation(conversation_id) {
            self.store.member_rights(conversation_id, &sender.service_id)?
        } else {
            // Anyone in a 1:1 chat.
            Some(pins::MemberRights {
                admin: false,
                can_pin: true,
            })
        };
        if let Some(delete) = &message.admin_delete {
            // canReceiveDeleteForEveryone: only a group's admins, within
            // a day and the grace period.
            let Some(found) = target(
                delete.target_author_aci_binary.as_deref(),
                delete.target_sent_timestamp(),
            )?
            else {
                return Ok(Some(Vec::new()));
            };
            if !group_conversation(conversation_id) || !rights.is_some_and(|rights| rights.admin) {
                log::warn!("dropping a delete by someone who isn't an admin");
                return Ok(Some(Vec::new()));
            }
            if envelope.server_timestamp().saturating_sub(found.sent_at) > MAX_REMOTE_CHANGE_AGE {
                log::warn!("dropping an admin's delete of an old message");
                return Ok(Some(Vec::new()));
            }
            let pinned = self.store.unpin_message(found.id)?;
            self.store.mark_deleted_by(found.id, &sender.service_id)?;
            let mut events = self.updated_message_events(conversation_id, found.id)?;
            if pinned {
                events.extend(self.pins_event(conversation_id)?);
            }
            return Ok(Some(events));
        }
        if let Some(pin) = &message.pin_message {
            let Some(found) =
                target(pin.target_author_aci_binary.as_deref(), pin.target_sent_timestamp())?
            else {
                return Ok(Some(Vec::new()));
            };
            if !rights.is_some_and(|rights| rights.can_pin) {
                log::warn!("dropping a pin by someone who may not pin");
                return Ok(Some(Vec::new()));
            }
            use proto::data_message::pin_message::PinDuration;
            let now = now_millis();
            let expires_at = match pin.pin_duration {
                Some(PinDuration::PinDurationSeconds(seconds)) => {
                    Some(now + u64::from(seconds) * 1000)
                }
                _ => None,
            };
            if !self
                .store
                .pin_message(found.id, conversation_id, now, expires_at)?
            {
                return Ok(Some(Vec::new()));
            }
            self.wanted.expiry.notify_one();
            let notice = self.store.insert_group_change(
                conversation_id,
                &sender.service_id,
                sender.device.into(),
                message.timestamp.unwrap_or(envelope.client_timestamp()),
                now,
                &groups::GroupChange {
                    actor: Some(sender.service_id.clone()),
                    revision: 0,
                    updates: vec![groups::GroupUpdate::Pinned {
                        target_author: found.author.clone(),
                        target_sent_at: found.sent_at,
                    }],
                },
            )?;
            let mut events = self.message_events(conversation_id, notice)?;
            events.extend(self.pins_event(conversation_id)?);
            return Ok(Some(events));
        }
        if let Some(unpin) = &message.unpin_message {
            let Some(found) =
                target(unpin.target_author_aci_binary.as_deref(), unpin.target_sent_timestamp())?
            else {
                return Ok(Some(Vec::new()));
            };
            if !rights.is_some_and(|rights| rights.can_pin) {
                log::warn!("dropping an unpin by someone who may not pin");
                return Ok(Some(Vec::new()));
            }
            if !self.store.unpin_message(found.id)? {
                return Ok(Some(Vec::new()));
            }
            return Ok(Some(self.pins_event(conversation_id)?));
        }
        Ok(None)
    }

    /// The message `author` sent at `sent_at`, for a change to it.
    fn changed_message(&self, author: &str, sent_at: u64) -> Result<StoredMessage> {
        self.store
            .find_message(author, sent_at)?
            .ok_or_else(|| ReceiveError::NoMessage(author.to_owned(), sent_at))
    }

    fn pins_event(&self, conversation_id: &str) -> Result<Vec<Event>> {
        Ok(vec![Event::PinnedMessages {
            conversation_id: conversation_id.to_owned(),
            pins: self.store.pinned_messages(conversation_id, now_millis())?,
        }])
    }

    /// `reactor` reacted to a message, or took their reaction back.
    /// Mirrors Signal-Desktop's `ts/messageModifiers/Reactions.preload.ts`.
    fn apply_reaction(
        &self,
        conversation_id: &str,
        reactor: &str,
        reaction: &proto::data_message::Reaction,
        sent_at: u64,
    ) -> Result<Vec<Event>> {
        let Some(author) = parse_service_id(
            reaction.target_author_aci_binary.as_deref(),
            reaction.target_author_aci.as_deref(),
        ) else {
            return Err(ReceiveError::Malformed("reaction target"));
        };
        let Some(emoji) = reaction.emoji.as_deref().filter(|emoji| text::is_emoji(emoji)) else {
            log::warn!("dropping a reaction that isn't an emoji");
            return Ok(Vec::new());
        };
        let message =
            self.changed_message(&author.service_id_string(), reaction.target_sent_timestamp())?;
        if message.conversation_id != conversation_id || message.service || message.deleted {
            log::warn!("dropping a reaction that doesn't match its message");
            return Ok(Vec::new());
        }
        let emoji = (!reaction.remove()).then_some(emoji);
        if !self.store.set_reaction(message.id, reactor, emoji, sent_at)? {
            return Ok(Vec::new());
        }
        let mut events = self.updated_message_events(conversation_id, message.id)?;
        if let Some(emoji) = emoji
            && message.outgoing
            && reactor != self.aci.service_id_string()
            && crate::account::reaction_notifications(&self.store)
            && let Some(target) = self.store.message(message.id)?
        {
            events.push(Event::Reacted {
                conversation_id: conversation_id.to_owned(),
                reactor: reactor.to_owned(),
                emoji: emoji.to_owned(),
                message: target,
            });
        }
        Ok(events)
    }

    /// `author` edited their message sent at `target`. Mirrors
    /// Signal-Desktop's `ts/util/handleEditMessage.preload.ts`.
    fn apply_edit(
        &self,
        conversation_id: &str,
        author: &str,
        target: u64,
        edit: &proto::DataMessage,
        server_timestamp: u64,
    ) -> Result<Vec<Event>> {
        let message = self.changed_message(author, target)?;
        if message.conversation_id != conversation_id || message.service || message.deleted {
            log::warn!("dropping an edit that doesn't match its message");
            return Ok(Vec::new());
        }
        let note_to_self = conversation_id == self.aci.service_id_string();
        if !note_to_self && server_timestamp.saturating_sub(message.sent_at) > MAX_REMOTE_CHANGE_AGE
        {
            log::warn!("dropping an edit of an old message");
            return Ok(Vec::new());
        }
        if message.unsupported {
            log::warn!("dropping an edit of a message we can't show");
            return Ok(Vec::new());
        }
        if self.store.find_message(author, edit.timestamp())?.is_some() {
            log::info!("dropping an edit we have");
            return Ok(Vec::new());
        }
        self.store.edit_message(message.id, edit.body(), &body_ranges(edit), edit.timestamp())?;
        // The quote can be taken away, not changed.
        if edit.quote.is_none() {
            self.store.remove_quote(message.id)?;
        }
        // An edit's long text takes the place of the message's.
        let mut long_text = attachments(edit).into_iter().find(long_text::is_long_text);
        // An edit comes with the preview of its text, like Signal-Desktop's
        // handleEditMessage takes it.
        let mut preview = link_preview(edit);
        if !message.outgoing && !self.store.is_trusted(conversation_id)? {
            let image = preview.as_mut().and_then(|preview| preview.image.as_mut());
            hold(long_text.as_mut().into_iter().chain(image));
        }
        self.store.replace_long_text(message.id, long_text.as_ref())?;
        if let Some(long_text) = &long_text {
            self.queue_downloads(std::slice::from_ref(long_text));
        }
        self.store.replace_link_preview(message.id, preview.as_ref())?;
        self.queue_preview_download(preview.as_ref());
        // What changes this version may have come before it.
        let changes = self.apply_early_changes(author, edit.timestamp())?;
        let mut events = self.updated_message_events(conversation_id, message.id)?;
        events.extend(changes.unwrap_or_default());
        Ok(events)
    }

    /// Messages and chats we deleted on another device. Mirrors
    /// Signal-Desktop's `ts/util/deleteForMe.preload.ts`.
    fn handle_delete_for_me(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        delete: &proto::sync_message::DeleteForMe,
    ) -> Result<Vec<Event>> {
        use sync_message::DeleteForMe;
        use sync_message::delete_for_me::MessageDeletes;
        let wait = |author: &str, sent_at, alone: DeleteForMe| {
            let change = sync(proto::SyncMessage {
                content: Some(sync_message::Content::DeleteForMe(alone)),
                ..Default::default()
            });
            self.wait_for_message(envelope, sender, author, sent_at, change)
        };
        let mut events = Vec::new();
        for deletes in &delete.message_deletes {
            for message in &deletes.messages {
                let Some((author, sent_at)) = addressable(message) else {
                    continue;
                };
                let Some(stored) = self.store.find_message(&author, sent_at)? else {
                    let alone = DeleteForMe {
                        message_deletes: vec![MessageDeletes {
                            conversation: deletes.conversation.clone(),
                            messages: vec![message.clone()],
                        }],
                        ..Default::default()
                    };
                    wait(&author, sent_at, alone)?;
                    continue;
                };
                if let Some(conversation_id) = self.store.delete_message(stored.id)? {
                    events.push(Event::MessageRemoved {
                        conversation_id: conversation_id.clone(),
                        message_id: stored.id,
                    });
                    if let Some(conversation) = self.store.conversation(&conversation_id)? {
                        events.push(Event::ConversationUpdated { conversation });
                    }
                }
            }
        }
        for delete in &delete.attachment_deletes {
            let Some((author, sent_at)) = delete.target_message.as_ref().and_then(addressable)
            else {
                continue;
            };
            let Some(stored) = self.store.find_message(&author, sent_at)? else {
                let alone = DeleteForMe {
                    attachment_deletes: vec![delete.clone()],
                    ..Default::default()
                };
                wait(&author, sent_at, alone)?;
                continue;
            };
            if self.store.delete_attachment(stored.id, delete)? {
                events.extend(self.updated_message_events(&stored.conversation_id, stored.id)?);
            }
        }
        for delete in &delete.conversation_deletes {
            let Some(conversation_id) = self.deleted_conversation(delete.conversation.as_ref())?
            else {
                continue;
            };
            let named = |messages: &[proto::AddressableMessage]| {
                messages.iter().filter_map(addressable).collect::<Vec<_>>()
            };
            let mut until = self
                .store
                .newest_of(&conversation_id, &named(&delete.most_recent_messages))?;
            if until.is_none() {
                until = self.store.newest_of(
                    &conversation_id,
                    &named(&delete.most_recent_non_expiring_messages),
                )?;
            }
            let full = delete.is_full_delete();
            match until {
                Some(until) => {
                    self.store
                        .delete_conversation_messages(&conversation_id, Some(until), !full)?;
                }
                None => log::warn!("a chat delete names no message we have"),
            }
            if full {
                self.delete_local_only_conversation(&conversation_id)?;
            }
            events.extend(self.cleared_conversation_events(conversation_id)?);
        }
        for delete in &delete.local_only_conversation_deletes {
            let Some(conversation_id) = self.deleted_conversation(delete.conversation.as_ref())?
            else {
                continue;
            };
            self.delete_local_only_conversation(&conversation_id)?;
            events.extend(self.cleared_conversation_events(conversation_id)?);
        }
        Ok(events)
    }

    /// Our id of a chat a sync message names, if we have it.
    fn deleted_conversation(
        &self,
        identifier: Option<&proto::ConversationIdentifier>,
    ) -> Result<Option<String>> {
        use proto::conversation_identifier::Identifier;
        let id = match identifier.and_then(|identifier| identifier.identifier.as_ref()) {
            Some(Identifier::ThreadServiceId(id)) => ServiceId::parse_from_service_id_string(id)
                .map(|id| id.service_id_string()),
            Some(Identifier::ThreadServiceIdBinary(id)) => {
                ServiceId::parse_from_service_id_binary(id).map(|id| id.service_id_string())
            }
            Some(Identifier::ThreadGroupId(id)) => Some(groups::conversation_id_of(id)),
            Some(Identifier::ThreadE164(_)) | None => None,
        };
        let Some(id) = id else {
            log::warn!("a chat delete names a chat we can't tell");
            return Ok(None);
        };
        Ok(self.store.conversation(&id)?.map(|_| id))
    }

    /// Takes a chat out of the list if nothing in it is a message other
    /// devices could have, like Signal-Desktop's
    /// `deleteLocalOnlyConversation`.
    fn delete_local_only_conversation(&self, conversation_id: &str) -> Result<()> {
        if self.store.addressable_messages(conversation_id, 1, false)?.is_empty() {
            self.store
                .delete_conversation_messages(conversation_id, None, false)?;
        } else {
            log::warn!("not deleting a chat that has newer messages");
        }
        Ok(())
    }

    fn cleared_conversation_events(&self, conversation_id: String) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        if let Some(conversation) = self.store.conversation(&conversation_id)? {
            events.push(Event::ConversationUpdated { conversation });
        }
        events.push(Event::ConversationCleared { conversation_id });
        Ok(events)
    }

    fn updated_message_events(&self, conversation_id: &str, id: i64) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        if let Some(message) = self.store.message(id)? {
            events.push(Event::MessageUpdated { message });
        }
        if let Some(conversation) = self.store.conversation(conversation_id)? {
            events.push(Event::ConversationUpdated { conversation });
        }
        Ok(events)
    }

    fn queue_preview_download(&self, preview: Option<&NewLinkPreview>) {
        if let Some(image) = preview.and_then(|preview| preview.image.as_ref()) {
            self.queue_downloads(std::slice::from_ref(image));
        }
    }

    fn queue_downloads(&self, attachments: &[NewAttachment]) {
        if attachments
            .iter()
            .any(|attachment| attachment.state == AttachmentState::Queued)
        {
            self.wanted.attachments.notify_one();
        }
    }

    /// Messages our other devices read, when they told us; Signal-Desktop's
    /// `onReadSync` (ts/messageModifiers/ReadSyncs.preload.ts).
    fn handle_read_sync(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        read: &[proto::sync_message::Read],
    ) -> Result<Vec<Event>> {
        let read_at = envelope.client_timestamp().min(now_millis());
        let mut conversations = Vec::new();
        for read in read {
            let Some(author) = parse_service_id(
                read.sender_aci_binary.as_deref(),
                read.sender_aci.as_deref(),
            ) else {
                continue;
            };
            let author = author.service_id_string();
            let Some(message) = self.store.find_message(&author, read.timestamp())? else {
                let change = sync(proto::SyncMessage {
                    read: vec![read.clone()],
                    ..Default::default()
                });
                self.wait_for_message(envelope, sender, &author, read.timestamp(), change)?;
                continue;
            };
            self.store.read_elsewhere(&message, read_at)?;
            if !conversations.contains(&message.conversation_id) {
                conversations.push(message.conversation_id);
            }
        }
        if !conversations.is_empty() {
            self.wanted.expiry.notify_one();
        }
        let mut events = Vec::new();
        for conversation_id in conversations {
            if let Some(conversation) = self.store.conversation(&conversation_id)? {
                events.push(Event::ConversationUpdated { conversation });
            }
        }
        Ok(events)
    }

    /// Voice messages our other devices played; Signal-Desktop's
    /// `onViewSync` (ts/messageModifiers/ViewSyncs.preload.ts).
    fn handle_viewed_sync(
        &self,
        envelope: &proto::Envelope,
        sender: &Sender,
        viewed: &[proto::sync_message::Viewed],
    ) -> Result<Vec<Event>> {
        let viewed_at = envelope.client_timestamp().min(now_millis());
        let mut events = Vec::new();
        for viewed in viewed {
            let Some(author) = parse_service_id(
                viewed.sender_aci_binary.as_deref(),
                viewed.sender_aci.as_deref(),
            ) else {
                continue;
            };
            let author = author.service_id_string();
            let Some(message) = self.store.find_message(&author, viewed.timestamp())? else {
                let change = sync(proto::SyncMessage {
                    viewed: vec![viewed.clone()],
                    ..Default::default()
                });
                self.wait_for_message(envelope, sender, &author, viewed.timestamp(), change)?;
                continue;
            };
            if self.store.mark_viewed(message.id)?.is_some() {
                // It was read by then, too.
                self.store.read_alone(message.id, viewed_at)?;
                self.wanted.expiry.notify_one();
                events.extend(self.updated_message_events(&message.conversation_id, message.id)?);
            }
        }
        Ok(events)
    }

    /// A view-once photo or video we opened on another device is erased
    /// here too, like Signal-Desktop's `ViewOnceOpenSyncs`.
    fn handle_view_once_open(
        &self,
        open: &proto::sync_message::ViewOnceOpen,
    ) -> Result<Vec<Event>> {
        let Some(author) = parse_service_id(
            open.sender_aci_binary.as_deref(),
            open.sender_aci.as_deref(),
        ) else {
            return Ok(Vec::new());
        };
        let author = author.service_id_string();
        let message = self.changed_message(&author, open.timestamp())?;
        if self.store.open_view_once_by(&author, open.timestamp())?.is_none() {
            return Ok(Vec::new());
        }
        self.updated_message_events(&message.conversation_id, message.id)
    }

    /// Keeps a shared contact's card and fetches its photo.
    fn attach_contact(
        &self,
        content: &Content,
        stored: &mut Option<crate::messages::Message>,
    ) -> Result<()> {
        let (Some((contact, avatar)), Some(message)) = (&content.contact, stored.as_mut()) else {
            return Ok(());
        };
        self.store.insert_shared_contact(message.id, contact, avatar.as_ref())?;
        if let Some(avatar) = avatar {
            self.queue_downloads(std::slice::from_ref(avatar));
        }
        if let Some(reloaded) = self.store.message(message.id)? {
            *message = reloaded;
        }
        Ok(())
    }

    fn attach_poll(
        &self,
        content: &Content,
        stored: &mut Option<crate::messages::Message>,
    ) -> Result<()> {
        if let (Some(poll), Some(message)) = (&content.poll, stored.as_mut()) {
            self.store.insert_poll(message.id, poll)?;
            if let Some(reloaded) = self.store.message(message.id)? {
                *message = reloaded;
            }
        }
        Ok(())
    }

    /// The poll `author` sent at `sent_at`, for a change to it; none when
    /// that's another kind of message, or in another chat.
    fn changed_poll(
        &self,
        conversation_id: &str,
        author: &str,
        sent_at: u64,
    ) -> Result<Option<i64>> {
        let poll = self.store.find_poll(conversation_id, author, sent_at)?;
        if poll.is_none() {
            self.changed_message(author, sent_at)?;
            log::warn!("dropping a change to a poll for what isn't one");
        }
        Ok(poll)
    }

    /// Someone's vote, or ours from another device, on a poll in the chat
    /// it came in. Mirrors Signal-Desktop's `onPollVote`.
    fn apply_poll_vote(
        &self,
        conversation_id: &str,
        voter: &str,
        vote: &proto::data_message::PollVote,
        timestamp: u64,
        from_sync: bool,
    ) -> Result<Vec<Event>> {
        let Some(author) = parse_service_id(vote.target_author_aci_binary.as_deref(), None) else {
            return Ok(Vec::new());
        };
        let Some(message_id) = self.changed_poll(
            conversation_id,
            &author.service_id_string(),
            vote.target_sent_timestamp(),
        )?
        else {
            return Ok(Vec::new());
        };
        let changed = self.store.apply_vote(
            message_id,
            &crate::polls::NewVote {
                voter,
                options: &vote.option_indexes,
                count: vote.vote_count(),
                timestamp,
                from_sync,
            },
        )?;
        if !changed {
            return Ok(Vec::new());
        }
        Ok(self
            .store
            .message(message_id)?
            .map(|message| Event::MessageUpdated { message })
            .into_iter()
            .collect())
    }

    /// A poll's author ended it, leaving a notice; Signal-Desktop's
    /// `onPollTerminate`.
    fn apply_poll_terminate(
        &self,
        conversation_id: &str,
        sender: &Sender,
        target_sent_at: u64,
        timestamp: u64,
    ) -> Result<Vec<Event>> {
        let Some(message_id) =
            self.changed_poll(conversation_id, &sender.service_id, target_sent_at)?
        else {
            return Ok(Vec::new());
        };
        let Some(question) = self.store.end_poll(message_id)? else {
            return Ok(Vec::new());
        };
        let mut events: Vec<Event> = self
            .store
            .message(message_id)?
            .map(|message| Event::MessageUpdated { message })
            .into_iter()
            .collect();
        let notice = self.store.insert_group_change(
            conversation_id,
            &sender.service_id,
            sender.device.into(),
            timestamp,
            now_millis(),
            &groups::GroupChange {
                actor: Some(sender.service_id.clone()),
                revision: 0,
                updates: vec![groups::GroupUpdate::PollEnded { question }],
            },
        )?;
        events.extend(self.message_events(conversation_id, notice)?);
        Ok(events)
    }

    fn mark_view_once(
        &self,
        content: &Content,
        stored: &mut Option<crate::messages::Message>,
    ) -> Result<()> {
        if let Some(message) = stored.as_mut().filter(|_| content.view_once) {
            self.store.mark_view_once(message.id)?;
            message.view_once = true;
        }
        Ok(())
    }

    fn mark_unsupported(
        &self,
        content: &Content,
        stored: &mut Option<crate::messages::Message>,
    ) -> Result<()> {
        if let Some(message) = stored.as_mut().filter(|_| content.unsupported) {
            self.store.mark_unsupported(message.id)?;
            message.unsupported = true;
        }
        Ok(())
    }

    /// A new message, with what changed it before it came, like
    /// Signal-Desktop's `modifyTargetMessage`: it shows as it is by now,
    /// or not at all if it's gone.
    fn new_message_events(
        &self,
        conversation_id: &str,
        stored: Option<crate::messages::Message>,
    ) -> Result<Vec<Event>> {
        let Some(message) = &stored else {
            return Ok(Vec::new());
        };
        let Some(changes) = self.apply_early_changes(&message.author, message.sent_at)? else {
            return self.message_events(conversation_id, stored);
        };
        let mut events = self.message_events(conversation_id, self.store.message(message.id)?)?;
        events.extend(changes);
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
        let mut changed = self.changed.lock().expect("not poisoned");
        if !changed.iter().any(|id| id == conversation_id) {
            changed.push(conversation_id.to_owned());
        }
        Ok(vec![Event::MessageAdded { message }])
    }

    /// The updates of chats that got messages, after them: catching up
    /// brings many to the same chats, and counting their unread ones again
    /// for each would take longer the more there are.
    fn changed_conversations(&self) -> Vec<Event> {
        let changed = std::mem::take(&mut *self.changed.lock().expect("not poisoned"));
        changed
            .iter()
            .filter_map(|id| {
                self.store
                    .conversation(id)
                    .inspect_err(|error| log::error!("database error: {error}"))
                    .ok()
                    .flatten()
            })
            .map(|conversation| Event::ConversationUpdated { conversation })
            .collect()
    }
}

/// Whether a message goes with a story, which we don't have: reactions to
/// them, and replies in groups, which only show with the story.
/// Signal-Desktop drops those to stories it doesn't know; a reply to one
/// person is a message like any other.
fn about_a_story(message: &proto::DataMessage) -> bool {
    message.story_context.is_some()
        && (message.reaction.is_some() || message.group_v2.is_some())
}

fn sync(message: proto::SyncMessage) -> proto::Content {
    proto::Content {
        content: Some(proto::content::Content::SyncMessage(message)),
        ..Default::default()
    }
}

/// The author and sent time a sync message names a message by.
fn addressable(message: &proto::AddressableMessage) -> Option<(String, u64)> {
    use proto::addressable_message::Author;
    let author = match &message.author {
        Some(Author::AuthorServiceId(id)) => ServiceId::parse_from_service_id_string(id),
        Some(Author::AuthorServiceIdBinary(id)) => ServiceId::parse_from_service_id_binary(id),
        _ => None,
    }?;
    Some((author.service_id_string(), message.sent_timestamp?))
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use libsignal_protocol::{
        CiphertextMessage, IdentityKeyPair, InMemSignalProtocolStore, KeyPair, PreKeyBundle,
        SenderCertificate, ServerCertificate, message_encrypt, process_prekey_bundle,
        sealed_sender_encrypt,
    };

    use sha2::{Digest as _, Sha256};

    use super::*;
    use crate::connection::Incoming;
    use crate::fake_server::{self, Us, until};
    use crate::proto::group_change::Actions;
    use crate::store::{ATTACHMENTS_DIR, IdentityKind};

    const OUR_DEVICE: u32 = 2;

    struct Alice {
        aci: Aci,
        identity: IdentityKeyPair,
        address: ProtocolAddress,
        store: InMemSignalProtocolStore,
    }

    /// What others get to write to an identity of ours.
    struct Published {
        address: ProtocolAddress,
        identity: IdentityKeyPair,
        registration_id: u32,
        signed: SignedPreKeyRecord,
        kyber: KyberPreKeyRecord,
    }

    impl Published {
        fn new(id: ServiceId, registration_id: u32) -> Self {
            let device = DeviceId::try_from(OUR_DEVICE).unwrap();
            let identity = IdentityKeyPair::generate(&mut rand::rng());
            Self {
                address: ProtocolAddress::new(id.service_id_string(), device),
                identity,
                registration_id,
                signed: account::generate_signed_prekey(&identity).unwrap(),
                kyber: account::generate_last_resort_kyber_prekey(&identity).unwrap(),
            }
        }
    }

    impl Alice {
        /// Starts a session with us.
        fn meet(&mut self, us: &Published) {
            let bundle = PreKeyBundle::new(
                us.registration_id,
                us.address.device_id(),
                None,
                us.signed.id().unwrap(),
                us.signed.public_key().unwrap(),
                us.signed.signature().unwrap(),
                us.kyber.id().unwrap(),
                us.kyber.public_key().unwrap(),
                us.kyber.signature().unwrap(),
                *us.identity.identity_key(),
            )
            .unwrap();
            futures::executor::block_on(process_prekey_bundle(
                &us.address,
                &self.address,
                &mut self.store.session_store,
                &mut self.store.identity_store,
                &bundle,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .unwrap();
        }
    }

    fn pad(content: &proto::Content) -> Vec<u8> {
        let mut bytes = content.encode_to_vec();
        bytes.push(0x80);
        bytes.resize(bytes.len().next_multiple_of(160), 0);
        bytes
    }

    /// A data message sent at `timestamp` with what `fill` puts in it.
    fn data(timestamp: u64, fill: impl FnOnce(&mut proto::DataMessage)) -> proto::Content {
        let mut message = proto::DataMessage {
            timestamp: Some(timestamp),
            ..Default::default()
        };
        fill(&mut message);
        proto::Content {
            content: Some(proto::content::Content::DataMessage(message)),
            ..Default::default()
        }
    }

    fn text(body: &str, timestamp: u64) -> proto::Content {
        data(timestamp, |message| message.body = Some(body.into()))
    }

    fn edit(target: u64, body: &str, timestamp: u64) -> proto::Content {
        proto::Content {
            content: Some(proto::content::Content::EditMessage(proto::EditMessage {
                target_sent_timestamp: Some(target),
                data_message: Some(proto::DataMessage {
                    body: Some(body.into()),
                    timestamp: Some(timestamp),
                    ..Default::default()
                }),
            })),
            ..Default::default()
        }
    }

    fn delete(target: u64, timestamp: u64) -> proto::Content {
        data(timestamp, |message| {
            message.delete = Some(proto::data_message::Delete {
                target_sent_timestamp: Some(target),
            });
        })
    }

    fn react(author: Aci, target: u64, emoji: &str, timestamp: u64) -> proto::Content {
        data(timestamp, |message| {
            message.reaction = Some(proto::data_message::Reaction {
                emoji: Some(emoji.into()),
                target_author_aci_binary: Some(author.service_id_binary()),
                target_sent_timestamp: Some(target),
                ..Default::default()
            });
        })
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
        let our_aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
        let us = Published::new(our_aci.into(), 1234);
        store.save_signed_prekey(IdentityKind::Aci, &us.signed).unwrap();
        store.save_kyber_prekey(IdentityKind::Aci, &us.kyber, true).unwrap();
        let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, us.identity, 1234);
        let receiver = Receiver::new(
            store,
            Arc::default(),
            &account(our_aci, &us.identity),
            protocol,
            None,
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
        alice.meet(&us);
        (receiver, us.address, alice)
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
    fn envelopes_arriving_together_are_stored_together() {
        let (receiver, our_address, mut alice) = setup();
        let mut envelopes = Vec::new();
        for (index, body) in ["one", "two", "three"].into_iter().enumerate() {
            let timestamp = 1000 + index as u64;
            let encrypted = futures::executor::block_on(message_encrypt(
                &pad(&text(body, timestamp)),
                &our_address,
                &alice.address,
                &mut alice.store.session_store,
                &mut alice.store.identity_store,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .unwrap();
            envelopes.push(
                proto::Envelope {
                    r#type: Some(envelope::Type::PrekeyMessage.into()),
                    source_service_id: Some(alice.aci.service_id_string()),
                    source_device_id: Some(1),
                    destination_service_id: Some(our_address.name().to_owned()),
                    client_timestamp: Some(timestamp),
                    server_timestamp: Some(timestamp + 1),
                    content: Some(encrypted.serialize().to_vec()),
                    ..Default::default()
                }
                .encode_to_vec(),
            );
        }
        // One that can't be read doesn't keep the others out.
        envelopes.insert(1, b"not an envelope".to_vec());

        let batch = receiver.process_batch(&envelopes).unwrap();
        assert_eq!(batch.taken, 4);
        let events = batch.events;
        assert_eq!(added_bodies(&events), ["one", "two", "three"]);
        // The chat's update comes once, after its messages.
        assert!(matches!(
            &events[..],
            [
                Event::MessageAdded { .. },
                Event::MessageAdded { .. },
                Event::MessageAdded { .. },
                Event::ConversationUpdated { conversation },
            ] if conversation.unread == 3
        ));
        assert!(receiver.store.connection().is_autocommit());
        // Handled, so nothing is kept to try again.
        assert_eq!(receiver.store.unprocessed_count().unwrap(), 0);
        let conversations = receiver.store.conversations().unwrap();
        assert_eq!(conversations[0].unread, 3);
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

        // The server can't tell her that a sealed one got here, so we do,
        // once we accepted her chat.
        let confirmed = || -> Vec<u64> {
            let connection = receiver.store.connection();
            let mut statement =
                connection.prepare("SELECT sent_at FROM receipts_to_send ORDER BY id").unwrap();
            let rows = statement.query_map([], |row| row.get::<_, i64>(0)).unwrap();
            rows.map(|sent_at| sent_at.unwrap() as u64).collect()
        };
        assert!(confirmed().is_empty());
        receiver.store.accept(&alice.aci.service_id_string()).unwrap();
        let mut sealed = |content: proto::Content, timestamp: u64| {
            let sealed = futures::executor::block_on(sealed_sender_encrypt(
                &our_address,
                &sender_certificate,
                &pad(&content),
                &mut alice.store.session_store,
                &mut alice.store.identity_store,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .unwrap();
            let envelope = proto::Envelope {
                r#type: Some(envelope::Type::UnidentifiedSender.into()),
                destination_service_id: Some(our_address.name().to_owned()),
                client_timestamp: Some(timestamp),
                server_timestamp: Some(timestamp + 1),
                content: Some(sealed),
                ..Default::default()
            };
            receiver.process(&envelope.encode_to_vec()).unwrap()
        };
        sealed(text("accepted", 3000), 3000);
        assert_eq!(confirmed(), [3000]);
        // An edit is confirmed by its own time, once.
        sealed(edit(3000, "edited", 3010), 3010);
        sealed(edit(3000, "edited", 3010), 3010);
        assert_eq!(confirmed(), [3000, 3010]);
        // One the server knows the sender of isn't.
        deliver(&receiver, &our_address, &mut alice, &text("unsealed", 4000), 4000);
        assert_eq!(confirmed(), [3000, 3010]);
    }

    #[test]
    fn blocked_people_are_dropped_and_reportable() {
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let encrypted = futures::executor::block_on(message_encrypt(
            &pad(&text("buy now", 1000)),
            &our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PrekeyMessage.into()),
            source_service_id: Some(alice_id.clone()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(1000),
            server_timestamp: Some(1001),
            server_guid_binary: Some(vec![7; 16]),
            report_spam_token: Some(vec![9; 8]),
            content: Some(encrypted.serialize().to_vec()),
            ..Default::default()
        };
        let events = receiver.process(&envelope.encode_to_vec()).unwrap();
        assert_eq!(added_bodies(&events), ["buy now"]);
        let (token, guids) = receiver.store.spam_report(&alice_id).unwrap();
        assert_eq!(token, Some(vec![9; 8]));
        assert_eq!(guids, ["07070707-0707-0707-0707-070707070707"]);

        // Blocked on the phone: what they send next is dropped.
        let block = proto::sync_message::MessageRequestResponse {
            thread_aci: Some(alice_id.clone()),
            r#type: Some(sync_message::message_request_response::Type::Block.into()),
            ..Default::default()
        };
        let events = receiver.handle_message_request_response(&block, true).unwrap();
        assert!(matches!(&events[..], [Event::ConversationUpdated { conversation }]
            if conversation.blocked && !conversation.contact));
        let events = deliver(&receiver, &our_address, &mut alice, &text("again", 2000), 2000);
        assert!(added_bodies(&events).is_empty());

        let accept = proto::sync_message::MessageRequestResponse {
            r#type: Some(sync_message::message_request_response::Type::Accept.into()),
            ..block
        };
        receiver.handle_message_request_response(&accept, true).unwrap();
        let events = deliver(&receiver, &our_address, &mut alice, &text("sorry", 3000), 3000);
        assert_eq!(added_bodies(&events), ["sorry"]);
        assert!(receiver.store.conversation(&alice_id).unwrap().unwrap().contact);
    }

    #[test]
    fn the_phone_says_whom_it_blocked() {
        let (receiver, ..) = setup();
        let store = &receiver.store;
        let person = |digit: u8| Aci::from_uuid_bytes([digit; 16]);
        let [alice, bob, carol] = [1, 2, 3].map(|digit| person(digit).service_id_string());
        for id in [&bob, &carol] {
            store.ensure_conversation(id, ConversationKind::Direct).unwrap();
        }
        store.set_conversation_e164(&bob, "+15550000002").unwrap();
        let group = [7u8; 32];
        let group_chat = groups::conversation_id_of(&group);
        store.ensure_group(&group_chat, &[9; 32], 0).unwrap();
        let send = |blocked: sync_message::Blocked| {
            let content = sync(proto::SyncMessage {
                content: Some(sync_message::Content::Blocked(blocked)),
                ..Default::default()
            });
            from_phone(&receiver, content, 1000).len()
        };
        let blocked = || {
            [&alice, &bob, &carol, &group_chat].map(|id| store.is_blocked(id).unwrap())
        };

        // Carol was blocked here, which the phone doesn't know yet.
        store.set_blocked(&carol, true).unwrap();
        let everyone = sync_message::Blocked {
            blocked_acis: vec![sync_message::blocked::BlockedAci {
                aci_binary: Some(person(1).service_id_binary()),
                timestamp: Some(500),
            }],
            blocked_e164s: ["+15550000002", "+15550000009"]
                .map(|number| sync_message::blocked::BlockedE164 {
                    e164: Some(number.into()),
                    timestamp: None,
                })
                .to_vec(),
            blocked_groups: [group, [8; 32]]
                .map(|id| sync_message::blocked::BlockedGroup {
                    group_id: Some(id.to_vec()),
                    timestamp: None,
                })
                .to_vec(),
            ..Default::default()
        };
        assert_eq!(send(everyone.clone()), 3);
        assert_eq!(blocked(), [true; 4]);
        assert_eq!(send(everyone.clone()), 0);

        // What we unblock here stays so while the phone has yet to hear.
        store.set_blocked(&bob, false).unwrap();
        assert_eq!(send(everyone), 0);
        assert_eq!(blocked(), [true, false, true, true]);

        // An older phone that unblocked the group: without any people it
        // may not know how to list them.
        let older = |numbers: &[&str], people: &[&str], groups: &[[u8; 32]]| sync_message::Blocked {
            numbers: numbers.iter().map(|number| (*number).to_owned()).collect(),
            acis: people.iter().map(|aci| (*aci).to_owned()).collect(),
            group_ids: groups.iter().map(|id| id.to_vec()).collect(),
            ..Default::default()
        };
        assert_eq!(send(older(&[], &[], &[[8; 32]])), 1);
        assert_eq!(blocked(), [true, false, true, false]);
        assert_eq!(send(older(&[], &[&alice], &[group])), 2);
        assert_eq!(blocked(), [true, false, true, true]);
        assert!(!store.is_trusted(&alice).unwrap());

        // Nobody anymore.
        assert_eq!(send(sync_message::Blocked::default()), 2);
        assert_eq!(blocked(), [false, false, true, false]);
        assert!(store.is_trusted(&alice).unwrap());
    }

    #[test]
    fn call_signaling_goes_to_the_calls_library() {
        use crate::calls::Signal;
        use libsignal_protocol::IdentityKeyStore as _;
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let alice_key = futures::executor::block_on(alice.store.get_identity_key_pair())
            .unwrap()
            .identity_key()
            .serialize()[1..]
            .to_vec();
        let offer = |id: u64, destination: Option<u32>| proto::Content {
            content: Some(proto::content::Content::CallMessage(proto::CallMessage {
                offer: Some(proto::call_message::Offer {
                    id: Some(id),
                    r#type: Some(proto::call_message::offer::Type::OfferVideoCall.into()),
                    opaque: Some(vec![1, 2, 3]),
                }),
                destination_device_id: destination,
                ..Default::default()
            })),
            ..Default::default()
        };

        let events = deliver(&receiver, &our_address, &mut alice, &offer(u64::MAX, None), 1000);
        let [Event::CallSignal {
            peer,
            call_id,
            sender_device,
            signal,
            sender_identity_key,
            receiver_identity_key,
            accepted,
            ..
        }] = &events[..]
        else {
            panic!("expected a call signal, got {events:?}");
        };
        assert_eq!(peer, &alice_id);
        assert_eq!(*call_id, -1);
        assert_eq!(*sender_device, 1);
        assert!(matches!(signal, Signal::Offer { video: true, .. }));
        assert_eq!(sender_identity_key, &alice_key);
        assert_eq!(receiver_identity_key.len(), 32);
        // A stranger's call doesn't ring.
        assert!(!accepted);
        assert!(receiver.store.messages(&alice_id, None, 10).unwrap().is_empty());

        // For another of our devices.
        let events = deliver(&receiver, &our_address, &mut alice, &offer(2, Some(9)), 2000);
        assert!(events.is_empty());

        let accept = proto::sync_message::MessageRequestResponse {
            thread_aci: Some(alice_id.clone()),
            r#type: Some(sync_message::message_request_response::Type::Accept.into()),
            ..Default::default()
        };
        receiver.handle_message_request_response(&accept, true).unwrap();
        let events = deliver(&receiver, &our_address, &mut alice, &offer(3, None), 3000);
        assert!(matches!(&events[..], [Event::CallSignal { accepted: true, .. }]));

        let block = proto::sync_message::MessageRequestResponse {
            r#type: Some(sync_message::message_request_response::Type::Block.into()),
            ..accept
        };
        receiver.handle_message_request_response(&block, true).unwrap();
        let events = deliver(&receiver, &our_address, &mut alice, &offer(4, None), 4000);
        assert!(events.is_empty());
    }

    #[test]
    fn group_call_messages_go_to_the_calls_library() {
        let (receiver, our_address, mut alice) = setup();
        let opaque = proto::Content {
            content: Some(proto::content::Content::CallMessage(proto::CallMessage {
                opaque: Some(proto::call_message::Opaque {
                    data: Some(vec![7, 8]),
                    urgency: Some(proto::call_message::opaque::Urgency::HandleImmediately.into()),
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        let events = deliver(&receiver, &our_address, &mut alice, &opaque, 1000);
        let [Event::CallOpaque { sender, data, urgent, .. }] = &events[..] else {
            panic!("expected a group call message, got {events:?}");
        };
        assert_eq!(sender.as_slice(), alice.aci.service_id_binary().as_slice());
        assert_eq!(data.as_slice(), [7, 8]);
        assert!(*urgent);

        // Someone joined a group's call: no message, a nudge to peek.
        let update = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                timestamp: Some(2000),
                group_call_update: Some(proto::data_message::GroupCallUpdate {
                    era_id: Some("abc".into()),
                }),
                group_v2: Some(proto::GroupContextV2 {
                    master_key: Some(vec![4u8; 32]),
                    revision: Some(1),
                    group_change: None,
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        let events = deliver(&receiver, &our_address, &mut alice, &update, 2000);
        assert!(matches!(&events[..], [Event::GroupCallUpdate { era_id: Some(era), .. }] if era == "abc"));
    }

    #[test]
    fn group_messages_remember_the_group() {
        let (receiver, our_address, mut alice) = setup();
        let master_key = vec![4u8; 32];
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some("hi group".into()),
                timestamp: Some(3000),
                profile_key: Some(vec![8; 32]),
                group_v2: Some(proto::GroupContextV2 {
                    master_key: Some(master_key.clone()),
                    revision: Some(5),
                    group_change: None,
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        let encrypted = futures::executor::block_on(message_encrypt(
            &pad(&content),
            &our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PrekeyMessage.into()),
            source_service_id: Some(alice.aci.service_id_string()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(3000),
            server_timestamp: Some(3001),
            content: Some(encrypted.serialize().to_vec()),
            ..Default::default()
        };
        let events = receiver.process(&envelope.encode_to_vec()).unwrap();
        assert_eq!(added_bodies(&events), ["hi group"]);

        let group_id = groups::conversation_id(&groups::secret_params(&master_key).unwrap());
        let conversation = receiver.store.conversation(&group_id).unwrap().unwrap();
        assert_eq!(conversation.kind, ConversationKind::Group);
        assert_eq!(conversation.preview_author.as_deref(), Some(alice.aci.service_id_string().as_str()));
        assert_eq!(receiver.store.groups_to_fetch(false).unwrap(), [(group_id, master_key)]);
        let sender = receiver.store.conversation(&alice.aci.service_id_string()).unwrap().unwrap();
        assert_eq!(sender.last_activity, 0, "the sender is a contact, not a chat");
        assert_eq!(receiver.store.profiles_to_fetch(0).unwrap().len(), 1, "authors get names");
    }

    /// Something our phone tells us, made at `timestamp`.
    fn from_phone(receiver: &Receiver, content: proto::Content, timestamp: u64) -> Vec<Event> {
        let envelope = proto::Envelope {
            client_timestamp: Some(timestamp),
            server_timestamp: Some(timestamp + 1),
            ..Default::default()
        };
        phone_sent(receiver, &envelope, content)
    }

    fn phone_sent(
        receiver: &Receiver,
        envelope: &proto::Envelope,
        content: proto::Content,
    ) -> Vec<Event> {
        let phone = Sender {
            service_id: receiver.aci.service_id_string(),
            device: DeviceId::try_from(1u32).unwrap(),
            e164: None,
            place: None,
            newer: Newer::Unfetched,
        };
        receiver.handle_content(envelope, &phone, content).unwrap()
    }

    /// Our phone changed our number to one with this identity.
    fn number_changed(receiver: &Receiver, number: &str, pni: Pni, keys: &Published) {
        let change = sync_message::PniChangeNumber {
            identity_key_pair: Some(keys.identity.serialize().into_vec()),
            signed_pre_key: Some(keys.signed.serialize().unwrap()),
            last_resort_kyber_pre_key: Some(keys.kyber.serialize().unwrap()),
            registration_id: Some(keys.registration_id),
            new_e164: Some(number.to_owned()),
        };
        let envelope = proto::Envelope {
            updated_pni_binary: Some(uuid::Uuid::from(pni).as_bytes().to_vec()),
            ..Default::default()
        };
        let change = sync(proto::SyncMessage {
            content: Some(sync_message::Content::PniChangeNumber(change)),
            ..Default::default()
        });
        assert!(phone_sent(receiver, &envelope, change).is_empty());
    }

    #[test]
    fn a_new_number_brings_the_keys_for_what_it_gets() {
        let (receiver, _, mut alice) = setup();
        let count = |table: &str| -> u32 {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            receiver.store.connection().query_row(&sql, [], |row| row.get(0)).unwrap()
        };
        let [first, second] = [1, 2].map(|id| Pni::from(uuid::Uuid::from_bytes([id; 16])));
        let [firsts, seconds] = [first, second].map(|pni| Published::new(pni.into(), 77));
        let mut write = |to: &Published, body: &str, timestamp: u64| {
            alice.meet(to);
            let text = text(body, timestamp);
            added_bodies(&deliver(&receiver, &to.address, &mut alice, &text, timestamp))
        };
        // Not ours yet.
        assert!(write(&firsts, "too early", 1000).is_empty());
        number_changed(&receiver, "+15550000001", first, &firsts);
        assert_eq!(write(&firsts, "hello", 2000), ["hello"]);
        number_changed(&receiver, "+15550000002", second, &seconds);
        assert!(write(&firsts, "too late", 3000).is_empty());
        assert_eq!(write(&seconds, "hello again", 4000), ["hello again"]);
        // What isn't for us isn't asked for again, and the old keys went.
        assert_eq!(count("decryption_errors"), 0);
        assert_eq!(count("signed_prekeys WHERE identity = 'pni'"), 1);
        assert_eq!(count("kyber_prekeys WHERE identity = 'pni'"), 1);
        assert_eq!(count("sessions WHERE identity = 'pni'"), 1);

        // One that doesn't decrypt says that ours may be another, until we
        // hear of it.
        let checking = || receiver.wanted.number_check.load(Relaxed);
        let mut broken = proto::Envelope {
            r#type: Some(envelope::Type::PrekeyMessage.into()),
            destination_service_id: Some(first.service_id_string()),
            source_service_id: Some(alice.address.name().to_owned()),
            source_device_id: Some(1),
            content: Some(vec![0x44; 20]),
            client_timestamp: Some(5000),
            ..Default::default()
        };
        assert!(receiver.process(&broken.encode_to_vec()).unwrap().is_empty());
        assert!(!checking());
        broken.destination_service_id = Some(second.service_id_string());
        receiver.process(&broken.encode_to_vec()).unwrap_err();
        assert!(checking());
        number_changed(&receiver, "+15550000002", second, &seconds);
        assert!(!checking());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn our_account_follows_our_number() {
        const CREDENTIALS: &str = "group_credentials";
        const CERTIFICATE: &str = "sender_certificate";
        let us = Us::new();
        let shared = &us.shared;
        let worker = tokio::spawn(shared.clone().refresh_keys());
        us.connect().await;
        shared.wanted.keys.notify_one();
        until(|| us.server.uploads().len() == 1).await;

        for item in [CREDENTIALS, CERTIFICATE] {
            shared.store.put_item(item, &"with the old number").unwrap();
        }
        let pni = Pni::from(uuid::Uuid::from_bytes([1; 16]));
        let keys = Published::new(pni.into(), 77);
        number_changed(&us.receiver(), "+15550000001", pni, &keys);
        // The phone's keys are replaced too.
        until(|| us.server.uploads().len() == 2).await;
        let (whose, uploaded) = us.server.uploads().remove(1);
        assert_eq!(whose, "pni");
        for kind in ["preKeys", "pqPreKeys", "signedPreKey", "pqLastResortPreKey"] {
            assert!(uploaded.get(kind).is_some(), "{kind}");
        }
        for account in [shared.account(), Account::load(&shared.store).unwrap()] {
            let account = account.unwrap();
            assert_eq!(account.number.as_deref(), Some("+15550000001"));
            assert_eq!(account.pni, Some(pni.service_id_string()));
            assert_eq!(account.pni_registration_id, Some(77));
            assert_eq!(account.pni_identity, Some(keys.identity.serialize().into_vec()));
        }
        assert_eq!(shared.store.local_pni(), pni.service_id_string());
        for item in [CREDENTIALS, CERTIFICATE, account::NEW_NUMBER_ITEM] {
            let left: Option<serde_json::Value> = shared.store.item(item).unwrap();
            assert!(left.is_none(), "{item}");
        }
        let told = shared.queue.events.lock().unwrap().iter().any(|event| {
            matches!(event, Event::AccountChanged { account }
                if account.number.as_deref() == Some("+15550000001"))
        });
        assert!(told);
        worker.abort();
    }

    /// Our phone read the message `author` sent at `sent_at`.
    fn read_sync(author: &str, sent_at: u64) -> proto::Content {
        sync(proto::SyncMessage {
            read: vec![sync_message::Read {
                sender_aci: Some(author.to_owned()),
                timestamp: Some(sent_at),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    /// Our phone sent something to `chat`.
    fn sent_sync(chat: &str, content: proto::Content, timestamp: u64) -> proto::Content {
        let mut sent = sync_message::Sent {
            destination_service_id: Some(chat.to_owned()),
            timestamp: Some(timestamp),
            ..Default::default()
        };
        match content.content {
            Some(proto::content::Content::DataMessage(message)) => sent.message = Some(message),
            Some(proto::content::Content::EditMessage(edit)) => sent.edit_message = Some(edit),
            _ => panic!("not something sent"),
        }
        sync(proto::SyncMessage {
            content: Some(sync_message::Content::Sent(sent)),
            ..Default::default()
        })
    }

    fn deliver(
        receiver: &Receiver,
        our_address: &ProtocolAddress,
        alice: &mut Alice,
        content: &proto::Content,
        timestamp: u64,
    ) -> Vec<Event> {
        let encrypted = futures::executor::block_on(message_encrypt(
            &pad(content),
            our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PrekeyMessage.into()),
            source_service_id: Some(alice.aci.service_id_string()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(timestamp),
            server_timestamp: Some(timestamp + 1),
            content: Some(encrypted.serialize().to_vec()),
            ..Default::default()
        };
        receiver.process(&envelope.encode_to_vec()).unwrap()
    }

    #[test]
    fn edits_and_deletes_apply_to_the_authors_messages() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        deliver(&receiver, &our_address, &mut alice, &text("frist", now), now);
        deliver(&receiver, &our_address, &mut alice, &edit(now, "first", now + 10), now + 10);
        let alice_id = alice.aci.service_id_string();
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, "first");
        assert!(messages[0].edited);

        // Someone else can't delete Alice's message: it's addressed by
        // author, so Alice's delete is the only one that finds it.
        deliver(&receiver, &our_address, &mut alice, &delete(now + 999, now + 20), now + 20);
        assert!(!receiver.store.messages(&alice_id, None, 10).unwrap()[0].deleted);
        deliver(&receiver, &our_address, &mut alice, &delete(now, now + 21), now + 21);
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        assert_eq!(messages.len(), 1, "the delete itself isn't a message");
        assert!(messages[0].deleted);
        assert_eq!(messages[0].body, "");
        let conversation = receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!(conversation.preview, "This message was deleted.");
    }

    /// Others name an edited message by the version they saw, mostly the
    /// newest: Signal-Desktop's getMessageSentTimestamp.
    #[test]
    fn changes_find_edited_messages_by_their_edits() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let alice_id = alice.aci.service_id_string();
        let message = || receiver.store.messages(&alice_id, None, 10).unwrap().remove(0);
        let aci = alice.aci;
        deliver(&receiver, &our_address, &mut alice, &text("one", now), now);
        deliver(&receiver, &our_address, &mut alice, &edit(now, "two", now + 10), now + 10);
        for _ in 0..2 {
            let three = edit(now + 10, "three", now + 20);
            deliver(&receiver, &our_address, &mut alice, &three, now + 20);
        }
        assert_eq!(message().body, "three");
        let versions = receiver.store.edit_history(message().id).unwrap();
        assert_eq!(versions.len(), 3, "the same edit twice is one");
        let reaction = react(aci, now + 20, "👍", now + 30);
        deliver(&receiver, &our_address, &mut alice, &reaction, now + 30);
        assert_eq!(message().reactions.len(), 1);
        deliver(&receiver, &our_address, &mut alice, &delete(now + 10, now + 40), now + 40);
        assert!(message().deleted);
    }

    /// What changes a message can come before it, as when that one is late
    /// or was asked for again.
    #[test]
    fn changes_wait_for_their_message() {
        let (receiver, our_address, mut alice) = setup();
        let now = now_millis();
        let alice_id = alice.aci.service_id_string();
        let aci = alice.aci;
        let message = |sent_at| {
            let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
            messages.into_iter().find(|message| message.sent_at == sent_at).unwrap()
        };
        let mut hers = |content: &proto::Content, timestamp| {
            deliver(&receiver, &our_address, &mut alice, content, timestamp)
        };

        // The second edit, a reaction to it, and only then the first.
        assert!(hers(&edit(now + 1, "three", now + 2), now + 2).is_empty());
        assert!(hers(&react(aci, now + 2, "👍", now + 3), now + 3).is_empty());
        assert!(hers(&edit(now, "two", now + 1), now + 1).is_empty());
        let events = hers(&text("one", now), now);
        assert_eq!(added_bodies(&events), ["three"], "it shows as it is by now");
        let changed = message(now);
        assert_eq!((changed.edited, changed.reactions.len()), (true, 1));
        assert_eq!(receiver.store.edit_history(changed.id).unwrap().len(), 3);

        // Deleted before it came: nothing it said shows.
        assert!(hers(&delete(now + 10, now + 11), now + 11).is_empty());
        let events = hers(&text("oops", now + 10), now + 10);
        assert_eq!(added_bodies(&events), [""]);
        assert!(message(now + 10).deleted);

        // They apply once.
        assert!(hers(&text("one", now), now).is_empty());
        assert!(receiver.store.take_early_changes(&alice_id, now).unwrap().is_empty());
        // Those for what never comes go after a while.
        hers(&react(aci, now + 50, "👍", now + 51), now + 51);
        receiver.store.prune_early_changes(now + unprocessed::MAX_AGE + 60_000).unwrap();
        hers(&text("late", now + 50), now + 50);
        assert!(message(now + 50).reactions.is_empty());
    }

    /// Our phone read, opened or deleted something before it came here.
    #[test]
    fn what_our_phone_did_waits_for_the_message() {
        use proto::sync_message::delete_for_me::MessageDeletes;
        let (receiver, our_address, mut alice) = setup();
        let now = now_millis() - 100_000;
        let alice_id = alice.aci.service_id_string();
        receiver.store.set_local_aci(our_address.name());
        let messages = || receiver.store.messages(&alice_id, None, 10).unwrap();
        let unread = || receiver.store.conversation(&alice_id).unwrap().unwrap().unread;
        let timed = |body: &str, sent_at| {
            data(sent_at, |message| {
                message.body = Some(body.into());
                message.expire_timer = Some(3600);
            })
        };

        from_phone(&receiver, read_sync(&alice_id, now), now + 1000);
        deliver(&receiver, &our_address, &mut alice, &timed("read", now), now);
        assert_eq!(unread(), 0);
        assert_eq!(messages()[0].expires_at, Some(now + 1000 + 3_600_000));

        // It isn't the only one waiting: each is for its own message.
        let named = |sent_at| proto::AddressableMessage {
            author: Some(proto::addressable_message::Author::AuthorServiceId(
                alice_id.clone(),
            )),
            sent_timestamp: Some(sent_at),
        };
        let delete = sync(proto::SyncMessage {
            content: Some(sync_message::Content::DeleteForMe(sync_message::DeleteForMe {
                message_deletes: vec![MessageDeletes {
                    conversation: Some(proto::ConversationIdentifier {
                        identifier: Some(
                            proto::conversation_identifier::Identifier::ThreadServiceId(
                                alice_id.clone(),
                            ),
                        ),
                    }),
                    messages: vec![named(now + 10), named(now + 20)],
                }],
                ..Default::default()
            })),
            ..Default::default()
        });
        from_phone(&receiver, delete, now + 2000);
        for sent_at in [now + 10, now + 20] {
            let events =
                deliver(&receiver, &our_address, &mut alice, &text("gone", sent_at), sent_at);
            assert!(added_bodies(&events).is_empty());
        }
        assert_eq!(messages().len(), 1);

        let open = sync(proto::SyncMessage {
            content: Some(sync_message::Content::ViewOnceOpen(sync_message::ViewOnceOpen {
                sender_aci: Some(alice_id.clone()),
                timestamp: Some(now + 30),
                ..Default::default()
            })),
            ..Default::default()
        });
        from_phone(&receiver, open, now + 3000);
        let photo = data(now + 30, |message| {
            message.is_view_once = Some(true);
            message.attachments = vec![proto::AttachmentPointer {
                content_type: Some("image/jpeg".into()),
                size: Some(10),
                key: Some(vec![1; 64]),
                digest: Some(vec![2; 32]),
                attachment_identifier: Some(
                    proto::attachment_pointer::AttachmentIdentifier::CdnKey("photo".into()),
                ),
                cdn_number: Some(3),
                ..Default::default()
            }];
        });
        deliver(&receiver, &our_address, &mut alice, &photo, now + 30);
        let photo = messages().into_iter().find(|message| message.view_once).unwrap();
        assert!(photo.viewed && photo.attachments.is_empty());

        // What they read of a message that never comes is forgotten.
        from_phone(&receiver, read_sync(&alice_id, now + 40), now + 4000);
        receiver
            .store
            .prune_early_changes(now_millis() + early_changes::SYNC_MAX_AGE + 60_000)
            .unwrap();
        let before = unread();
        deliver(&receiver, &our_address, &mut alice, &text("late", now + 40), now + 40);
        assert_eq!(unread(), before + 1);
    }

    /// Who got what our phone sent can tell us before the phone does.
    #[test]
    fn receipts_wait_for_what_our_phone_sent() {
        let (receiver, our_address, mut alice) = setup();
        let now = now_millis() - 100_000;
        let alice_id = alice.aci.service_id_string();
        receiver.store.set_local_aci(our_address.name());
        let receipt = |kind: receipt_message::Type, sent_at: u64| proto::Content {
            content: Some(proto::content::Content::ReceiptMessage(proto::ReceiptMessage {
                r#type: Some(kind.into()),
                timestamp: vec![sent_at],
            })),
            ..Default::default()
        };
        let mut hers = |kind, sent_at, at| {
            deliver(&receiver, &our_address, &mut alice, &receipt(kind, sent_at), at);
        };
        let ours = || receiver.store.messages(&alice_id, None, 10).unwrap().remove(0);
        hers(receipt_message::Type::Delivery, now, now + 100);
        hers(receipt_message::Type::Read, now, now + 200);
        let sent = from_phone(&receiver, sent_sync(&alice_id, text("hi", now), now), now);
        assert!(sent.iter().any(|event| matches!(
            event,
            Event::MessageAdded { message } if message.status == MessageStatus::Read
        )));
        let receipts = receiver.store.receipts(ours().id).unwrap();
        assert_eq!(receipts.len(), 1);
        let times = (receipts[0].delivered_at, receipts[0].read_at);
        assert_eq!(times, (Some(now + 101), Some(now + 201)));

        // The same for what it says after an edit.
        hers(receipt_message::Type::Delivery, now + 10, now + 300);
        let edited = sent_sync(&alice_id, edit(now, "hello", now + 10), now + 10);
        from_phone(&receiver, edited, now + 10);
        assert_eq!((ours().body.as_str(), ours().status), ("hello", MessageStatus::Delivered));
    }

    /// Messages read on our phone count down from then, not from when we
    /// hear of it.
    #[test]
    fn reads_on_our_phone_count_from_when_they_were_made() {
        let (receiver, our_address, mut alice) = setup();
        let now = now_millis() - 100_000;
        let hour = 3_600_000;
        let alice_id = alice.aci.service_id_string();
        receiver.store.set_local_aci(our_address.name());
        for offset in 0..4 {
            let timed = data(now + offset, |message| {
                message.body = Some("hi".into());
                message.expire_timer = Some(3600);
            });
            deliver(&receiver, &our_address, &mut alice, &timed, now + offset);
        }
        let ends = || {
            let mut messages = receiver.store.messages(&alice_id, None, 10).unwrap();
            messages.sort_by_key(|message| message.sent_at);
            messages.iter().map(|message| message.expires_at).collect::<Vec<_>>()
        };
        let unread = || receiver.store.conversation(&alice_id).unwrap().unwrap().unread;

        // With it, everything before.
        from_phone(&receiver, read_sync(&alice_id, now + 1), now + 5000);
        assert_eq!(ends(), [Some(now + 5000 + hour), Some(now + 5000 + hour), None, None]);
        assert_eq!(unread(), 2);
        // Already read, only that one can have been read before.
        from_phone(&receiver, read_sync(&alice_id, now + 1), now + 4000);
        assert_eq!(ends()[..2], [Some(now + 5000 + hour), Some(now + 4000 + hour)]);
        from_phone(&receiver, read_sync(&alice_id, now + 1), now + 9000);
        assert_eq!(ends()[1], Some(now + 4000 + hour));
        // What we read here later was read there first.
        receiver.store.mark_read(&alice_id, None).unwrap();
        assert!(ends()[2..].iter().all(|end| end.unwrap() > now + 90_000 + hour));
        from_phone(&receiver, read_sync(&alice_id, now + 2), now + 6000);
        assert_eq!(ends()[2], Some(now + 6000 + hour));
        assert!(ends()[3].unwrap() > now + 90_000 + hour);
        // A clock ahead of ours doesn't make them stay longer.
        let timed = data(now + 20, |message| {
            message.body = Some("hi".into());
            message.expire_timer = Some(3600);
        });
        deliver(&receiver, &our_address, &mut alice, &timed, now + 20);
        from_phone(&receiver, read_sync(&alice_id, now + 20), now_millis() + 500_000);
        assert!(ends()[4].unwrap() <= now_millis() + hour);
    }

    /// Read syncs for what we sent are about the reactions to it.
    #[test]
    fn our_phone_reads_reactions_to_ours() {
        let (receiver, our_address, mut alice) = setup();
        let now = now_millis() - 100_000;
        let alice_id = alice.aci.service_id_string();
        let us = our_address.name().to_owned();
        receiver.store.set_local_aci(&us);
        deliver(&receiver, &our_address, &mut alice, &text("hi", now), now);
        from_phone(&receiver, sent_sync(&alice_id, text("hey", now + 10), now + 10), now + 10);
        let reaction = react(receiver.aci, now + 10, "👍", now + 20);
        deliver(&receiver, &our_address, &mut alice, &reaction, now + 20);
        let chat = || receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!((chat().unread, chat().unread_reactions), (1, 1));
        from_phone(&receiver, read_sync(&us, now + 10), now + 30);
        assert_eq!((chat().unread, chat().unread_reactions), (1, 0));
    }

    /// Reactions are emoji, from people in the group; and what goes with a
    /// story isn't for the chat.
    #[test]
    fn reactions_and_replies_that_dont_belong_are_dropped() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let us = receiver.aci;
        receiver.store.set_local_aci(our_address.name());
        let master_key = vec![8u8; 32];
        let group = groups::conversation_id(&groups::secret_params(&master_key).unwrap());
        receiver.store.ensure_group(&group, &master_key, 1).unwrap();
        let alice_aci = alice.aci;
        let state = |revision, members: &[Aci]| groups::GroupState {
            revision,
            members: members
                .iter()
                .map(|aci| groups::Member { aci: *aci, admin: false, profile_key: [0; 32] })
                .collect(),
            ..Default::default()
        };
        receiver.store.apply_group_state(&group, &state(1, &[us, alice_aci])).unwrap();
        let context = |revision| {
            Some(proto::GroupContextV2 {
                master_key: Some(master_key.clone()),
                revision: Some(revision),
                group_change: None,
            })
        };
        let in_group = |mut content: proto::Content, revision| {
            if let Some(proto::content::Content::DataMessage(message)) = &mut content.content {
                message.group_v2 = context(revision);
            }
            content
        };
        let mut hers = |content: proto::Content, timestamp| {
            deliver(&receiver, &our_address, &mut alice, &content, timestamp)
        };
        hers(in_group(text("hi", now), 1), now);
        let reactions = || {
            let messages = receiver.store.messages(&group, None, 10).unwrap();
            let message = messages.iter().find(|message| message.sent_at == now).unwrap();
            message.reactions.iter().map(|reaction| reaction.emoji.clone()).collect::<Vec<_>>()
        };
        hers(in_group(react(alice_aci, now, "not an emoji", now + 1), 1), now + 1);
        assert!(reactions().is_empty());
        hers(in_group(react(alice_aci, now, "👍", now + 2), 1), now + 2);
        assert_eq!(reactions(), ["👍"]);
        // She left at revision 2, but may be back at 3.
        receiver.store.apply_group_state(&group, &state(2, &[us])).unwrap();
        hers(in_group(react(alice_aci, now, "🎉", now + 3), 2), now + 3);
        assert_eq!(reactions(), ["👍"]);
        hers(in_group(react(alice_aci, now, "🎉", now + 4), 3), now + 4);
        assert_eq!(reactions(), ["🎉"]);

        // A reply to a story in the group, and a reaction to one of ours.
        receiver.store.apply_group_state(&group, &state(3, &[us, alice_aci])).unwrap();
        let story = Some(proto::data_message::StoryContext {
            author_aci: Some(us.service_id_string()),
            sent_timestamp: Some(500),
            ..Default::default()
        });
        let about_story = |mut content: proto::Content| {
            if let Some(proto::content::Content::DataMessage(message)) = &mut content.content {
                message.story_context = story.clone();
            }
            content
        };
        assert!(hers(about_story(in_group(text("nice", now + 5), 3)), now + 5).is_empty());
        assert!(hers(about_story(react(us, 500, "👍", now + 6)), now + 6).is_empty());
        let us = us.service_id_string();
        assert!(receiver.store.take_early_changes(&us, 500).unwrap().is_empty());
        // One to a story shared with her alone is a message in her chat.
        assert_eq!(added_bodies(&hers(about_story(text("ha", now + 7)), now + 7)), ["ha"]);
    }

    #[test]
    fn strangers_and_their_groups_are_message_requests() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let alice_id = alice.aci.service_id_string();
        let accepted = |id: &str| receiver.store.conversation(id).unwrap().unwrap().accepted;

        // Nothing written yet is no request, but doesn't make calls ring.
        receiver.store.ensure_conversation(&alice_id, ConversationKind::Direct).unwrap();
        assert!(accepted(&alice_id));
        assert!(!receiver.store.is_trusted(&alice_id).unwrap());

        deliver(&receiver, &our_address, &mut alice, &text("hi, it's Alice", now), now);
        assert!(!accepted(&alice_id));
        receiver.store.accept(&alice_id).unwrap();
        assert!(accepted(&alice_id) && receiver.store.is_trusted(&alice_id).unwrap());

        // A group Alice brings us into while she's a stranger.
        receiver.store.apply_phone_contact_state(&alice_id, false, false, false).unwrap();
        let in_group = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some("welcome".into()),
                timestamp: Some(now + 10),
                group_v2: Some(proto::GroupContextV2 {
                    master_key: Some(vec![3; 32]),
                    revision: Some(0),
                    group_change: None,
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        deliver(&receiver, &our_address, &mut alice, &in_group, now + 10);
        let group_id = groups::conversation_id(&groups::secret_params(&[3; 32]).unwrap());
        assert!(!accepted(&group_id));
        // Once she's a contact, what she brought us into is accepted too.
        receiver.store.apply_phone_contact_state(&alice_id, true, false, false).unwrap();
        assert!(accepted(&group_id));
    }

    #[test]
    fn new_keys_wait_for_the_storage_worker() {
        let (receiver, _, _) = setup();
        let keys = sync_message::Keys {
            account_entropy_pool: Some("pool".into()),
            ..Default::default()
        };
        let content = sync(proto::SyncMessage {
            content: Some(sync_message::Content::Keys(keys.clone())),
            ..Default::default()
        });
        assert!(from_phone(&receiver, content, 1).is_empty());
        let kept: Vec<u8> = receiver.store.item(account::NEW_KEYS_ITEM).unwrap().unwrap();
        assert_eq!(sync_message::Keys::decode(kept.as_slice()).unwrap(), keys);
    }

    #[test]
    fn a_strangers_files_wait_for_us_to_accept() {
        let photo = |timestamp: u64| {
            data(timestamp, |message| {
                message.attachments = vec![proto::AttachmentPointer {
                    content_type: Some("image/jpeg".into()),
                    attachment_identifier: Some(
                        proto::attachment_pointer::AttachmentIdentifier::CdnKey("key".into()),
                    ),
                    size: Some(1000),
                    ..Default::default()
                }];
            })
        };
        // Accepted on the phone, or by writing back there.
        for answered in [true, false] {
            let (receiver, our_address, mut alice) = setup();
            let alice_id = alice.aci.service_id_string();
            let queued = || {
                receiver.store.queue_accepted_downloads().unwrap();
                receiver.store.attachments_to_download().unwrap().len()
            };
            deliver(&receiver, &our_address, &mut alice, &photo(1000), 1000);
            deliver(&receiver, &our_address, &mut alice, &photo(2000), 2000);
            assert_eq!(queued(), 0);
            // They show like something to ask for, which we can.
            let file = receiver.store.messages(&alice_id, None, 10).unwrap()[0].attachments[0].clone();
            assert_eq!(serde_json::to_value(file.state).unwrap(), "pending");
            receiver.store.queue_download(file.id).unwrap().unwrap();
            assert_eq!(queued(), 1);

            let accept = proto::sync_message::MessageRequestResponse {
                thread_aci: Some(alice_id.clone()),
                r#type: Some(sync_message::message_request_response::Type::Accept.into()),
                ..Default::default()
            };
            let ours = if answered {
                sync(proto::SyncMessage {
                    content: Some(sync_message::Content::MessageRequestResponse(accept)),
                    ..Default::default()
                })
            } else {
                sent_sync(&alice_id, text("hi", 3000), 3000)
            };
            from_phone(&receiver, ours, 3000);
            assert_eq!(queued(), 2);
            deliver(&receiver, &our_address, &mut alice, &photo(4000), 4000);
            assert_eq!(receiver.store.attachments_to_download().unwrap().len(), 3);
        }
    }

    #[test]
    fn pins_and_admin_deletes_follow_who_may() {
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let us = our_address.name().to_owned();
        let insert = |conversation: &str, author: &str, sent_at: u64| {
            receiver.store.ensure_conversation(conversation, ConversationKind::Direct).unwrap();
            receiver
                .store
                .insert_message(&NewMessage {
                    conversation_id: conversation,
                    author,
                    author_device: 1,
                    sent_at,
                    received_at: sent_at,
                    outgoing: author == us,
                    body: "hello",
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
        };
        let data = |data: proto::DataMessage| proto::Content {
            content: Some(proto::content::Content::DataMessage(data)),
            ..Default::default()
        };
        let our_aci = Aci::parse_from_service_id_string(&us).unwrap();

        // Alice pins our message in our chat for an hour, then unpins it.
        let ours = insert(&alice_id, &us, 500);
        let pin = data(proto::DataMessage {
            timestamp: Some(1000),
            pin_message: Some(proto::data_message::PinMessage {
                target_author_aci_binary: Some(our_aci.service_id_binary()),
                target_sent_timestamp: Some(500),
                pin_duration: Some(proto::data_message::pin_message::PinDuration::PinDurationSeconds(3600)),
            }),
            ..Default::default()
        });
        let events = deliver(&receiver, &our_address, &mut alice, &pin, 1000);
        let notice = events
            .iter()
            .find_map(|event| match event {
                Event::MessageAdded { message } => Some(message.clone()),
                _ => None,
            })
            .unwrap();
        assert!(notice.service && notice.body.ends_with("pinned a message."));
        assert_eq!(notice.notice_target, Some(ours));
        let pins = |events: &[Event]| {
            events
                .iter()
                .find_map(|event| match event {
                    Event::PinnedMessages { pins, .. } => Some(pins.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let pinned = pins(&events);
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].message.id, ours);
        assert!(pinned[0].expires_at.is_some());
        let unpin = data(proto::DataMessage {
            timestamp: Some(1100),
            unpin_message: Some(proto::data_message::UnpinMessage {
                target_author_aci_binary: Some(our_aci.service_id_binary()),
                target_sent_timestamp: Some(500),
            }),
            ..Default::default()
        });
        assert!(pins(&deliver(&receiver, &our_address, &mut alice, &unpin, 1100)).is_empty());

        // In a group, only an admin deletes someone else's message.
        let master_key = vec![6u8; 32];
        let secret = groups::secret_params(&master_key).unwrap();
        let group = groups::conversation_id(&secret);
        receiver.store.ensure_group(&group, &master_key, 1).unwrap();
        let carol = Aci::from_uuid_bytes([3; 16]);
        let carols = insert(&group, &carol.service_id_string(), 2000);
        let alice_aci = alice.aci;
        let members = |alice_admin| groups::GroupState {
            revision: 1,
            members: [(our_aci, false), (alice_aci, alice_admin), (carol, false)]
                .map(|(aci, admin)| groups::Member { aci, admin, profile_key: [0; 32] })
                .into(),
            ..Default::default()
        };
        receiver.store.apply_group_state(&group, &members(false)).unwrap();
        let delete = |timestamp| {
            data(proto::DataMessage {
                timestamp: Some(timestamp),
                admin_delete: Some(proto::data_message::AdminDelete {
                    target_author_aci_binary: Some(carol.service_id_binary()),
                    target_sent_timestamp: Some(2000),
                }),
                group_v2: Some(proto::GroupContextV2 {
                    master_key: Some(master_key.clone()),
                    revision: Some(1),
                    group_change: None,
                }),
                ..Default::default()
            })
        };
        deliver(&receiver, &our_address, &mut alice, &delete(2100), 2100);
        assert!(!receiver.store.message(carols).unwrap().unwrap().deleted);
        receiver.store.apply_group_state(&group, &members(true)).unwrap();
        deliver(&receiver, &our_address, &mut alice, &delete(2200), 2200);
        let deleted = receiver.store.message(carols).unwrap().unwrap();
        assert!(deleted.deleted);
        assert_eq!(deleted.deleted_by.as_deref(), Some(alice_id.as_str()));
    }

    #[test]
    fn reactions_to_ours_notify_and_are_read_with_the_chat() {
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let us = our_address.name().to_owned();
        receiver.store.set_local_aci(&us);
        receiver.store.ensure_conversation(&alice_id, ConversationKind::Direct).unwrap();
        receiver
            .store
            .insert_message(&NewMessage {
                conversation_id: &alice_id,
                author: &us,
                author_device: OUR_DEVICE,
                sent_at: 500,
                received_at: 500,
                outgoing: true,
                body: "hello",
                status: MessageStatus::Delivered,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })
            .unwrap();
        let our_aci = Aci::parse_from_service_id_string(&us).unwrap();
        let reaction = react(our_aci, 500, "👍", 1000);
        let events = deliver(&receiver, &our_address, &mut alice, &reaction, 1000);
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Reacted { emoji, message, .. } if emoji == "👍" && message.body == "hello"
        )));
        let chat = || receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!((chat().unread, chat().unread_reactions), (0, 1));
        // Reading the chat tells our phone, which stops notifying about it.
        let read = receiver.store.mark_read(&alice_id, None).unwrap();
        assert_eq!(read.reacted, [(us.clone(), 500)]);
        assert_eq!(chat().unread_reactions, 0);
    }

    /// A group, and what Alice writes there.
    struct GroupChat {
        receiver: Arc<Receiver>,
        our_address: ProtocolAddress,
        alice: Alice,
        id: String,
        master_key: Vec<u8>,
        sent_at: u64,
    }

    impl GroupChat {
        fn new() -> Self {
            let (receiver, our_address, alice) = setup();
            receiver.store.set_local_aci(our_address.name());
            let master_key = vec![8; 32];
            let id = groups::conversation_id(&groups::secret_params(&master_key).unwrap());
            receiver.store.ensure_group(&id, &master_key, 1).unwrap();
            Self {
                receiver: Arc::new(receiver),
                our_address,
                alice,
                id,
                master_key,
                sent_at: 1000,
            }
        }

        /// The server's state of it: with us and maybe Alice, as an admin
        /// or not.
        fn fetched(&self, revision: u32, alice: Option<bool>, announcements_only: bool) {
            let us = Aci::parse_from_service_id_string(self.our_address.name()).unwrap();
            let state = groups::GroupState {
                revision,
                members: [Some((us, false)), alice.map(|admin| (self.alice.aci, admin))]
                    .into_iter()
                    .flatten()
                    .map(|(aci, admin)| groups::Member { aci, admin, profile_key: [0; 32] })
                    .collect(),
                announcements_only,
                ..Default::default()
            };
            self.receiver.store.apply_group_state(&self.id, &state).unwrap();
        }

        /// Something Alice writes at a revision.
        fn writes(&mut self, body: &str, revision: u32) -> proto::Envelope {
            self.sends(Some(body), revision, None)
        }

        /// A change of the group that Alice tells us of.
        fn changes(&mut self, by: Aci, revision: u32, actions: Actions) -> Vec<Event> {
            let change = fake_server::group_change(&self.master_key, by, revision, actions);
            let envelope = self.sends(None, revision, Some(change));
            self.receiver.process(&envelope.encode_to_vec()).unwrap()
        }

        fn sends(
            &mut self,
            body: Option<&str>,
            revision: u32,
            change: Option<Vec<u8>>,
        ) -> proto::Envelope {
            self.sent_at += 100;
            let message = proto::DataMessage {
                body: body.map(Into::into),
                timestamp: Some(self.sent_at),
                group_v2: Some(proto::GroupContextV2 {
                    master_key: Some(self.master_key.clone()),
                    revision: Some(revision),
                    group_change: change,
                }),
                ..Default::default()
            };
            let content = proto::Content {
                content: Some(proto::content::Content::DataMessage(message)),
                ..Default::default()
            };
            let encrypted = encrypt(&self.our_address, &mut self.alice, &pad(&content));
            from_alice(&self.our_address, &self.alice, &encrypted, self.sent_at)
        }

        /// What shows of it.
        fn says(&mut self, body: &str, revision: u32) -> Vec<String> {
            let envelope = self.writes(body, revision);
            added_bodies(&self.receiver.process(&envelope.encode_to_vec()).unwrap())
        }

        /// Everything that's in the group, and how often it was fetched,
        /// when these come in and `fetch` is what the server says.
        async fn receives(
            &mut self,
            messages: &[(&str, u32)],
            fetch: impl Fn(&Self) -> bool,
        ) -> (Vec<String>, usize) {
            let (sender, incoming) = tokio::sync::mpsc::unbounded_channel();
            for (body, revision) in messages {
                let envelope = self.writes(body, *revision).encode_to_vec();
                assert!(sender.send(Incoming::Envelope(envelope.into(), None)).is_ok());
            }
            drop(sender);
            let fetches = std::cell::Cell::new(0);
            let fetch = |id: String| {
                assert_eq!(id, self.id);
                fetches.set(fetches.get() + 1);
                std::future::ready(fetch(self))
            };
            let us = Us::new();
            crate::connection::receive(&us.shared, &self.receiver, incoming, fetch).await;
            assert_eq!(self.receiver.store.unprocessed_count().unwrap(), 0);
            let messages = self.receiver.store.messages(&self.id, None, 100).unwrap();
            (messages.into_iter().map(|message| message.body).collect(), fetches.get())
        }
    }

    #[test]
    fn group_messages_need_members_and_admins_where_they_must_be() {
        let mut group = GroupChat::new();
        group.fetched(1, Some(false), false);
        assert_eq!(group.says("member", 1), ["member"]);
        // She left at revision 2.
        group.fetched(2, None, false);
        assert!(group.says("left", 2).is_empty());
        // From a newer revision that can't be fetched, it's taken.
        assert_eq!(group.says("back", 3), ["back"]);
        // Only admins send in an announcement group.
        group.fetched(4, Some(false), true);
        assert!(group.says("not admin", 4).is_empty());
        group.fetched(5, Some(true), true);
        assert_eq!(group.says("admin", 5), ["admin"]);
    }

    #[test]
    fn nothing_comes_from_a_group_that_ended() {
        let end = || Actions {
            terminate_group: Some(Default::default()),
            ..Default::default()
        };
        let mut group = GroupChat::new();
        let chat = |group: &GroupChat| group.receiver.store.conversation(&group.id).unwrap().unwrap();
        group.fetched(1, Some(true), false);
        // What the server never signed doesn't count.
        let mut forged = fake_server::group_change(&group.master_key, group.alice.aci, 2, end());
        let last = forged.len() - 1;
        forged[last] ^= 1;
        let forged = group.sends(None, 2, Some(forged)).encode_to_vec();
        assert!(added_bodies(&group.receiver.process(&forged).unwrap()).is_empty());
        assert_eq!(group.says("closing this soon", 1), ["closing this soon"]);
        assert!(!chat(&group).left);

        let events = group.changes(group.alice.aci, 2, end());
        let Event::MessageAdded { message } = &events[0] else {
            panic!("no notice");
        };
        assert!(message.service && message.unread && !message.alert);
        let ended = chat(&group);
        let role = ended.group.unwrap();
        assert!(ended.left && role.ended && !role.can_edit && !role.can_add_members);
        assert_eq!(ended.unread, 2);
        assert!(group.says("anyone still here?", 2).is_empty());
        let secret = groups::secret_params(&group.master_key).unwrap();
        let typing = proto::TypingMessage {
            action: Some(proto::typing_message::Action::Started.into()),
            group_id: Some(secret.get_group_identifier().to_vec()),
            ..Default::default()
        };
        let sender = Sender {
            service_id: group.alice.aci.service_id_string(),
            device: DeviceId::try_from(1u32).unwrap(),
            e164: None,
            place: None,
            newer: Newer::Unfetched,
        };
        assert!(group.receiver.handle_typing(&sender, &typing).unwrap().is_empty());

        // When we ended it ourselves, on another device, it's no news.
        let mut group = GroupChat::new();
        group.fetched(1, Some(true), false);
        let us = Aci::parse_from_service_id_string(group.our_address.name()).unwrap();
        assert_eq!(added_bodies(&group.changes(us, 2, end())), ["You ended the group."]);
        assert_eq!(chat(&group).unread, 0);
    }

    /// Coming back, we may fetch a group that ended while we were away
    /// before we have what was written there until then.
    #[test]
    fn what_came_before_the_end_of_a_group_is_kept() {
        let mut group = GroupChat::new();
        let us = Aci::parse_from_service_id_string(group.our_address.name()).unwrap();
        group.receiver.store.set_group_ahead(&group.id, true).unwrap();
        let state = groups::GroupState {
            revision: 3,
            members: [us, group.alice.aci]
                .map(|aci| groups::Member { aci, admin: false, profile_key: [0; 32] })
                .into(),
            ended: true,
            ..Default::default()
        };
        group.receiver.store.apply_group_state(&group.id, &state).unwrap();
        assert_eq!(group.says("so long everyone", 2), ["so long everyone"]);
        let end = Actions {
            terminate_group: Some(Default::default()),
            ..Default::default()
        };
        assert_eq!(added_bodies(&group.changes(group.alice.aci, 3, end)).len(), 1);
        assert!(group.says("too late", 2).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn messages_from_a_newer_group_wait_for_it() {
        let mut group = GroupChat::new();
        group.fetched(1, None, false);
        // Alice joined, and nobody told us.
        let (shown, fetches) = group
            .receives(&[("hello", 2), ("anyone here?", 2)], |group| {
                group.fetched(2, Some(false), false);
                true
            })
            .await;
        assert_eq!((&shown[..], fetches), (&["hello".into(), "anyone here?".into()][..], 1));
        // We know she's in it, whatever changed since.
        let (shown, fetches) = group.receives(&[("oh well", 4)], |_| false).await;
        assert_eq!((shown.len(), fetches), (3, 0));

        // Once she's removed there's nothing to ask for, unless she claims
        // to know more than we do.
        group.fetched(5, None, false);
        let (shown, fetches) = group.receives(&[("me again", 5)], |_| true).await;
        assert_eq!((shown.len(), fetches), (3, 0));
        let (shown, fetches) = group.receives(&[("me again", 900)], |_| true).await;
        assert_eq!((shown.len(), fetches), (3, 1));
        // When we can't tell, it isn't lost.
        let (shown, fetches) = group.receives(&[("no idea", 901)], |_| false).await;
        assert_eq!((shown.len(), fetches), (4, 1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn groups_that_arent_ours_show_nothing() {
        let mut group = GroupChat::new();
        let (shown, fetches) = group
            .receives(&[("you won a prize", 1)], |group| {
                group.receiver.store.set_group_left(&group.id, true).unwrap();
                true
            })
            .await;
        assert_eq!((shown.len(), fetches), (0, 1));
    }

    /// Catching up, someone goes on writing after they were removed, and
    /// others change the group after that.
    #[tokio::test(flavor = "multi_thread")]
    async fn being_away_lets_nobody_in() {
        let mut group = GroupChat::new();
        group.fetched(1, Some(false), false);
        let removed = groups::GroupChange {
            actor: None,
            revision: 2,
            updates: vec![groups::GroupUpdate::MemberRemoved {
                member: group.alice.aci.service_id_string(),
            }],
        };
        let store = group.receiver.store.clone();
        assert!(store.follow_group_change(&group.id, &removed).unwrap());
        store.insert_group_change(&group.id, "bob", 1, 1, 1, &removed).unwrap().unwrap();
        let ahead = |group: &GroupChat| {
            group.receiver.store.set_group_ahead(&group.id, true).unwrap();
            group.fetched(3, None, false);
            true
        };
        let messages = [("still here", 1), ("still here", 2), ("still here", 3)];
        let (shown, fetches) = group.receives(&messages, ahead).await;
        assert_eq!((shown.len(), fetches), (1, 1), "only the notice");

        // In a group we didn't know she may have left since.
        let mut group = GroupChat::new();
        let (shown, fetches) = group.receives(&[("welcome", 2), ("hm", 9)], ahead).await;
        assert_eq!((&shown[..], fetches), (&["welcome".into()][..], 2));
    }

    /// While what was sent when we were offline comes in, a group can be
    /// fetched as it is by now.
    #[test]
    fn what_someone_wrote_before_they_left_is_kept() {
        let mut group = GroupChat::new();
        group.fetched(1, Some(false), false);
        group.receiver.store.set_group_ahead(&group.id, true).unwrap();
        group.fetched(3, None, false);
        assert_eq!(group.says("before I left", 1), ["before I left"]);
        // From here on she was gone.
        assert!(group.says("gone", 3).is_empty());
        assert!(group.says("gone", 1).is_empty());

        // The same goes for us, until we have all there was.
        group.fetched(4, Some(false), false);
        group.receiver.store.ensure_group(&group.id, &group.master_key, 5).unwrap();
        group.receiver.store.set_group_left(&group.id, true).unwrap();
        assert_eq!(group.says("before you left", 4), ["before you left"]);
        group.receiver.store.groups_in_step().unwrap();
        assert!(group.says("you are gone", 4).is_empty());
    }

    #[test]
    fn unencrypted_content_is_dropped() {
        let (receiver, our_address, alice) = setup();
        // PlaintextContent's own framing around a message nobody encrypted.
        let mut content = vec![0xC0];
        content.extend(pad(&text("sneaky", 1000)));
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::PlaintextContent.into()),
            source_service_id: Some(alice.aci.service_id_string()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(1000),
            server_timestamp: Some(1001),
            content: Some(content),
            ..Default::default()
        };
        assert!(receiver.process(&envelope.encode_to_vec()).unwrap().is_empty());
        assert_eq!(receiver.store.unprocessed_count().unwrap(), 0);
    }

    #[test]
    fn kept_envelopes_are_handled_again() {
        let (receiver, our_address, alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let envelope = proto::Envelope {
            r#type: Some(envelope::Type::DoubleRatchet.into()),
            source_service_id: Some(alice_id.clone()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(1000),
            server_timestamp: Some(1001),
            ..Default::default()
        };
        let content = text("kept", 1000).encode_to_vec();
        receiver
            .store
            .keep_unprocessed(
                &envelope.encode_to_vec(),
                Some((&alice_id, 1, None, &content)),
                now_millis(),
            )
            .unwrap();
        let events = receiver.retry_unprocessed().unwrap();
        assert_eq!(added_bodies(&events), ["kept"]);
        assert_eq!(receiver.store.unprocessed_count().unwrap(), 0);
    }

    #[test]
    fn retry_requests_send_our_sender_key_again() {
        use libsignal_protocol::{DecryptionErrorMessage, PlaintextContent};

        let (receiver, our_address, alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let device = crate::group_send::KeyDevice {
            member: &alice_id,
            device: 1,
            registration_id: 5678,
        };
        receiver
            .store
            .reset_sender_key("group", uuid::Uuid::from_bytes([1; 16]), "us", 2, 0)
            .unwrap();
        receiver.store.add_sender_key_devices("group", &[device]).unwrap();
        let sent_at = now_millis() - 1000;
        let log = |sent_at| {
            let to = [alice_id.clone()];
            receiver.store.log_sent(sent_at, &alice_id, b"", true, &to, sent_at).unwrap()
        };
        let logged = log(sent_at);
        let goes_again = || -> Option<i64> {
            receiver
                .store
                .connection()
                .query_row("SELECT MAX(log_id) FROM undelivered", [], |row| row.get(0))
                .unwrap()
        };

        let request = |our_device, sent_at| {
            let error = DecryptionErrorMessage::for_original(
                &[],
                CiphertextMessageType::SenderKey,
                Timestamp::from_epoch_millis(sent_at),
                our_device,
            )
            .unwrap();
            proto::Envelope {
                r#type: Some(envelope::Type::PlaintextContent.into()),
                source_service_id: Some(alice_id.clone()),
                source_device_id: Some(1),
                destination_service_id: Some(our_address.name().to_owned()),
                client_timestamp: Some(1000),
                server_timestamp: Some(1001),
                content: Some(PlaintextContent::from(error).serialized().to_vec()),
                ..Default::default()
            }
        };
        // One for another of our devices changes nothing here.
        let ask = |our_device, sent_at| {
            let request = request(our_device, sent_at).encode_to_vec();
            assert!(receiver.process(&request).unwrap().is_empty());
        };
        ask(OUR_DEVICE + 1, sent_at);
        assert_eq!(receiver.store.sender_key_devices("group").unwrap().len(), 1);
        assert_eq!(goes_again(), None);
        ask(OUR_DEVICE, sent_at);
        assert!(receiver.store.sender_key_devices("group").unwrap().is_empty());
        // The message goes again, if we kept it, and it isn't too old.
        assert_eq!(goes_again(), logged);
        ask(OUR_DEVICE, sent_at + 1);
        let old = sent_at - send_log::MAX_AGE;
        log(old);
        ask(OUR_DEVICE, old);
        assert_eq!(goes_again(), logged);
        // Not again and again.
        let forget = || receiver.store.connection().execute("DELETE FROM undelivered", []).unwrap();
        for _ in 1..RETRY_LIMIT {
            forget();
            ask(OUR_DEVICE, sent_at);
            assert_eq!(goes_again(), logged);
        }
        forget();
        ask(OUR_DEVICE, sent_at);
        assert_eq!(goes_again(), None);
    }

    fn encrypt(our_address: &ProtocolAddress, alice: &mut Alice, padded: &[u8]) -> CiphertextMessage {
        futures::executor::block_on(message_encrypt(
            padded,
            our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap()
    }

    fn from_alice(
        our_address: &ProtocolAddress,
        alice: &Alice,
        message: &CiphertextMessage,
        timestamp: u64,
    ) -> proto::Envelope {
        let kind = match message {
            CiphertextMessage::SignalMessage(_) => envelope::Type::DoubleRatchet,
            CiphertextMessage::PreKeySignalMessage(_) => envelope::Type::PrekeyMessage,
            _ => envelope::Type::PlaintextContent,
        };
        proto::Envelope {
            r#type: Some(kind.into()),
            source_service_id: Some(alice.aci.service_id_string()),
            source_device_id: Some(1),
            destination_service_id: Some(our_address.name().to_owned()),
            client_timestamp: Some(timestamp),
            server_timestamp: Some(timestamp + 1),
            content: Some(message.serialize().to_vec()),
            ..Default::default()
        }
    }

    #[test]
    fn what_doesnt_decrypt_is_asked_for_again() {
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let asked = || -> Vec<(String, u32, i64, u32)> {
            let connection = receiver.store.connection();
            let mut statement = connection
                .prepare("SELECT sender, device, sent_at, hint FROM decryption_errors")
                .unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap()
        };
        let message = encrypt(&our_address, &mut alice, &pad(&text("hello", 1000)));
        let good = from_alice(&our_address, &alice, &message, 1000);
        let mut broken = good.clone();
        *broken.content.as_mut().unwrap().last_mut().unwrap() ^= 1;
        let process = |envelope: &proto::Envelope| receiver.process(&envelope.encode_to_vec());

        // Not someone blocked.
        receiver.store.ensure_conversation(&alice_id, ConversationKind::Direct).unwrap();
        receiver.store.set_blocked(&alice_id, true).unwrap();
        assert!(process(&broken).is_err());
        assert!(asked().is_empty());
        receiver.store.set_blocked(&alice_id, false).unwrap();

        assert!(process(&broken).is_err());
        assert_eq!(asked(), [(alice_id.clone(), 1, 1000, 0)]);
        let next = encrypt(&our_address, &mut alice, &pad(&text("there", 2000)));
        let next = from_alice(&our_address, &alice, &next, 2000);
        assert_eq!(added_bodies(&process(&next).unwrap()), ["there"]);
        // It came after all, and once more, which is no error.
        assert_eq!(added_bodies(&process(&good).unwrap()), ["hello"]);
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        let bodies: Vec<_> = messages.iter().map(|message| message.body.as_str()).collect();
        assert_eq!(bodies, ["hello", "there"]);
        assert!(asked().is_empty());
        assert!(process(&good).is_err());
        assert!(asked().is_empty());
        // What's no message can't be asked for.
        let nonsense = proto::Envelope {
            content: Some(b"nonsense".to_vec()),
            ..good
        };
        assert!(process(&nonsense).is_err());
        assert!(asked().is_empty());
    }

    /// Trouble with the database while decrypting is not the message's.
    #[test]
    fn a_message_waits_for_the_database() {
        let (receiver, our_address, mut alice) = setup();
        let message = encrypt(&our_address, &mut alice, &pad(&text("hello", 1000)));
        let envelope = from_alice(&our_address, &alice, &message, 1000).encode_to_vec();
        let rename = |from: &str, to: &str| {
            let connection = receiver.store.connection();
            connection.execute(&format!("ALTER TABLE {from} RENAME TO {to}"), []).unwrap();
        };
        rename("sessions", "gone");
        assert!(receiver.process(&envelope).is_err());
        assert_eq!(receiver.store.unprocessed_count().unwrap(), 1);
        rename("gone", "sessions");
        let events = receiver.retry_unprocessed().unwrap();
        assert_eq!(added_bodies(&events), ["hello"]);
        assert_eq!(receiver.store.unprocessed_count().unwrap(), 0);
    }

    /// Asked for a message again, we close the session it came from. What
    /// they sent with it before still decrypts.
    #[test]
    fn a_closed_session_still_decrypts() {
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let process = |envelope: &proto::Envelope| receiver.process(&envelope.encode_to_vec());
        let first = encrypt(&our_address, &mut alice, &pad(&text("one", 1000)));
        process(&from_alice(&our_address, &alice, &first, 1000)).unwrap();

        // Alice gets our answer, and writes again before she gets the next.
        let mut protocol = receiver.aci_store.clone();
        let mut answer = |body: &str| {
            let message = futures::executor::block_on(message_encrypt(
                &pad(&text(body, 1100)),
                &alice.address,
                &our_address,
                &mut protocol.clone(),
                &mut protocol,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .unwrap();
            let CiphertextMessage::SignalMessage(message) = message else {
                panic!("the session is known to work");
            };
            message
        };
        let answer_one = answer("answer");
        let answer_two = answer("lost");
        futures::executor::block_on(message_decrypt_signal(
            &answer_one,
            &our_address,
            &alice.address,
            &mut alice.store.session_store,
            &mut alice.store.identity_store,
            &mut rand::rng(),
        ))
        .unwrap();
        let second = encrypt(&our_address, &mut alice, &pad(&text("two", 1200)));
        assert!(matches!(second, CiphertextMessage::SignalMessage(_)));

        let request = DecryptionErrorMessage::for_original(
            answer_two.serialized(),
            CiphertextMessageType::Whisper,
            Timestamp::from_epoch_millis(1100),
            OUR_DEVICE,
        )
        .unwrap();
        let request = CiphertextMessage::PlaintextContent(PlaintextContent::from(request));
        process(&from_alice(&our_address, &alice, &request, 1150)).unwrap();
        let session = futures::executor::block_on(receiver.aci_store.load_session(&alice.address));
        assert!(!session.unwrap().unwrap().has_usable_sender_chain(
            SystemTime::now(),
            libsignal_protocol::SessionUsabilityRequirements::all(),
        ).unwrap());
        let events = process(&from_alice(&our_address, &alice, &second, 1200)).unwrap();
        assert_eq!(added_bodies(&events), ["two"]);
        // Without the message, an empty one takes the new session to her.
        let queued: String = receiver
            .store
            .connection()
            .query_row("SELECT recipient FROM undelivered", [], |row| row.get(0))
            .unwrap();
        assert_eq!(queued, alice_id);
    }

    #[test]
    fn shared_contacts_keep_their_card() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let alice_id = alice.aci.service_id_string();
        let dana = Aci::from_uuid_bytes([7; 16]);
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                timestamp: Some(now),
                contact: vec![proto::data_message::Contact {
                    name: Some(proto::data_message::contact::Name {
                        given_name: Some("Dana".into()),
                        family_name: Some("Scully".into()),
                        ..Default::default()
                    }),
                    number: vec![proto::data_message::contact::Phone {
                        value: Some("+15550000123".into()),
                        r#type: Some(proto::data_message::contact::phone::Type::Mobile.into()),
                        label: None,
                    }],
                    aci_binary: Some(dana.service_id_binary()),
                    ..Default::default()
                }],
                ..Default::default()
            })),
            ..Default::default()
        };
        deliver(&receiver, &our_address, &mut alice, &content, now);
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        let message = messages.iter().find(|message| message.contact.is_some()).unwrap();
        assert_eq!(message.body, "Dana Scully");
        assert!(!message.unsupported);
        let contact = message.contact.as_ref().unwrap();
        assert_eq!(contact.numbers[0].label, "mobile");
        // Someone on Signal can be messaged; the chat is made when that
        // happens, known by the sharer's name for them until we see their
        // profile.
        let dana_id = dana.service_id_string();
        assert_eq!(contact.chat.as_deref(), Some(dana_id.as_str()));
        assert!(receiver.store.conversation(&dana_id).unwrap().is_none());
        receiver.store.remember_shared_contact(contact).unwrap();
        let conversation = receiver.store.conversation(&dana_id).unwrap().unwrap();
        assert_eq!(conversation.title, "Dana Scully");
        let chat = receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!(chat.preview_media.as_deref(), Some("Contact"));
    }

    #[test]
    fn polls_take_votes_and_end_by_their_author() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let alice_id = alice.aci.service_id_string();
        let alice_aci = alice.aci;
        let data = |data: proto::DataMessage| proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                timestamp: Some(data.timestamp.unwrap_or(now)),
                ..data
            })),
            ..Default::default()
        };
        let create = |at| {
            data(proto::DataMessage {
                timestamp: Some(at),
                poll_create: Some(proto::data_message::PollCreate {
                    question: Some("Lunch?".into()),
                    allow_multiple: Some(false),
                    options: vec!["Pizza".into(), "Sushi".into()],
                }),
                required_protocol_version: Some(
                    proto::data_message::ProtocolVersion::Polls as u32,
                ),
                ..Default::default()
            })
        };
        deliver(&receiver, &our_address, &mut alice, &create(now), now);
        let poll = || {
            let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
            let message = messages.iter().find(|message| message.poll.is_some()).unwrap();
            (message.id, message.poll.clone().unwrap())
        };
        let (id, created) = poll();
        assert_eq!(created.question, "Lunch?");
        assert!(!created.ended);

        let vote = |author: Aci, sent_at: u64, options: Vec<u32>, count: u32, at: u64| {
            data(proto::DataMessage {
                timestamp: Some(at),
                poll_vote: Some(proto::data_message::PollVote {
                    target_author_aci_binary: Some(author.service_id_binary()),
                    target_sent_timestamp: Some(sent_at),
                    option_indexes: options,
                    vote_count: Some(count),
                }),
                ..Default::default()
            })
        };
        let first = vote(alice_aci, now, vec![1], 1, now + 1);
        let events = deliver(&receiver, &our_address, &mut alice, &first, now + 1);
        assert!(matches!(events.as_slice(), [Event::MessageUpdated { message }] if message.id == id));
        assert_eq!(poll().1.votes[0].options, [1]);
        // Two options in a poll of one, or a poll that isn't there, count nothing.
        let both = vote(alice_aci, now, vec![0, 1], 2, now + 2);
        deliver(&receiver, &our_address, &mut alice, &both, now + 2);
        let elsewhere = vote(alice_aci, now + 99, vec![0], 3, now + 3);
        deliver(&receiver, &our_address, &mut alice, &elsewhere, now + 3);
        assert_eq!(poll().1.votes[0].options, [1]);

        // Only its author ends a poll: Alice can't end ours.
        let ours = receiver
            .store
            .insert_message(&NewMessage {
                conversation_id: &alice_id,
                author: &receiver.aci.service_id_string(),
                author_device: 1,
                sent_at: now + 5,
                received_at: now + 5,
                outgoing: true,
                body: "Dinner?",
                status: MessageStatus::Sent,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })
            .unwrap()
            .unwrap();
        let dinner = crate::polls::NewPoll::to_send("Dinner?", &["A".into(), "B".into()], false)
            .unwrap();
        receiver.store.insert_poll(ours.id, &dinner).unwrap();
        let end = |sent_at: u64, at: u64| {
            data(proto::DataMessage {
                timestamp: Some(at),
                poll_terminate: Some(proto::data_message::PollTerminate {
                    target_sent_timestamp: Some(sent_at),
                }),
                ..Default::default()
            })
        };
        let not_hers = end(now + 5, now + 6);
        assert!(deliver(&receiver, &our_address, &mut alice, &not_hers, now + 6).is_empty());
        let hers = end(now, now + 7);
        let events = deliver(&receiver, &our_address, &mut alice, &hers, now + 7);
        assert!(poll().1.ended);
        assert!(events.iter().any(|event| matches!(
            event,
            Event::MessageAdded { message } if message.body.ends_with("ended the poll: Lunch?")
        )));
        // Votes after the end don't count.
        let late = vote(alice_aci, now, vec![0], 9, now + 8);
        deliver(&receiver, &our_address, &mut alice, &late, now + 8);
        assert_eq!(poll().1.votes[0].options, [1]);

        // The vote for a poll that wasn't there waited for it.
        let events = deliver(&receiver, &our_address, &mut alice, &create(now + 99), now + 99);
        assert!(events.iter().any(|event| matches!(
            event,
            Event::MessageAdded { message }
                if message.poll.as_ref().is_some_and(|poll| poll.votes[0].options == [0])
        )));
    }

    #[test]
    fn typing_shows_unless_turned_off() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let typing = proto::Content {
            content: Some(proto::content::Content::TypingMessage(proto::TypingMessage {
                timestamp: Some(now),
                action: Some(proto::typing_message::Action::Started.into()),
                group_id: None,
            })),
            ..Default::default()
        };
        let events = deliver(&receiver, &our_address, &mut alice, &typing, now);
        let alice_id = alice.aci.service_id_string();
        assert!(matches!(
            events.as_slice(),
            [Event::Typing { conversation_id, sender, started: true, .. }]
                if *conversation_id == alice_id && *sender == alice_id
        ));

        crate::account::set_typing_indicators(&receiver.store, false).unwrap();
        assert!(deliver(&receiver, &our_address, &mut alice, &typing, now + 1).is_empty());
    }

    #[test]
    fn long_texts_become_the_body_and_view_once_media_opens_once() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let pointer = |content_type: &str, key: u8, size: u32| proto::AttachmentPointer {
            content_type: Some(content_type.into()),
            attachment_identifier: Some(proto::attachment_pointer::AttachmentIdentifier::CdnKey(
                format!("key{key}"),
            )),
            key: Some(vec![key; 64]),
            digest: Some(vec![key; 32]),
            size: Some(size),
            ..Default::default()
        };
        let data = |body: String, attachments, timestamp| proto::DataMessage {
            body: Some(body),
            attachments,
            timestamp: Some(timestamp),
            ..Default::default()
        };
        let mut long = data(
            "a".repeat(long_text::MAX_BODY_BYTES),
            vec![pointer(long_text::CONTENT_TYPE, 1, 3_000)],
            now,
        );
        // Formatting in the part of the text still to come.
        long.body_ranges.push(proto::BodyRange {
            start: Some(2_500),
            length: Some(5),
            associated_value: Some(proto::body_range::AssociatedValue::Style(
                proto::body_range::Style::Italic.into(),
            )),
        });
        let content = |message| proto::Content {
            content: Some(proto::content::Content::DataMessage(message)),
            ..Default::default()
        };
        let alice_id = alice.aci.service_id_string();
        receiver.store.ensure_conversation(&alice_id, ConversationKind::Direct).unwrap();
        receiver.store.accept(&alice_id).unwrap();
        deliver(&receiver, &our_address, &mut alice, &content(long), now);
        let message = |index: usize| receiver.store.messages(&alice_id, None, 10).unwrap()[index].clone();
        assert!(message(0).attachments.is_empty());
        assert!(message(0).body_ranges.is_empty());
        let queued = receiver.store.attachments_to_download().unwrap();
        assert_eq!(queued.len(), 1);
        receiver.store.apply_long_text(queued[0], "b".repeat(3_000).as_bytes()).unwrap();
        assert_eq!(message(0).body, "b".repeat(3_000));
        assert_eq!(message(0).body_ranges.len(), 1);

        // An edit brings its own.
        let edit = proto::Content {
            content: Some(proto::content::Content::EditMessage(proto::EditMessage {
                target_sent_timestamp: Some(now),
                data_message: Some(data(
                    "c".repeat(long_text::MAX_BODY_BYTES),
                    vec![pointer(long_text::CONTENT_TYPE, 2, 4_000)],
                    now + 10,
                )),
            })),
            ..Default::default()
        };
        deliver(&receiver, &our_address, &mut alice, &edit, now + 10);
        assert_eq!(message(0).body, "c".repeat(long_text::MAX_BODY_BYTES));
        let edited = receiver.store.attachments_to_download().unwrap();
        assert_eq!(edited.len(), 1);
        assert_ne!(edited, queued);

        // A view-once photo downloads at once, whatever its size, and is
        // gone once opened.
        let mut view_once = data(String::new(), vec![pointer("image/jpeg", 3, 90_000_000)], now + 20);
        view_once.is_view_once = Some(true);
        deliver(&receiver, &our_address, &mut alice, &content(view_once), now + 20);
        let photo = message(1);
        assert!(photo.view_once && !photo.viewed && !photo.unsupported);
        assert_eq!(photo.attachments.len(), 1);
        assert_eq!(receiver.store.attachments_to_download().unwrap().len(), 2);
        let chat = receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!(chat.preview_media.as_deref(), Some("View-once photo"));
        receiver.store.open_view_once(photo.id).unwrap().unwrap();
        assert!(message(1).viewed && message(1).attachments.is_empty());
        assert_eq!(receiver.store.attachments_to_download().unwrap(), edited);

        // One that isn't a single photo or video is erased as it comes.
        let mut invalid = data("hi".into(), vec![pointer("image/jpeg", 4, 10)], now + 30);
        invalid.is_view_once = Some(true);
        deliver(&receiver, &our_address, &mut alice, &content(invalid), now + 30);
        let erased = message(2);
        assert!(erased.view_once && erased.body.is_empty() && erased.attachments.is_empty());
    }

    #[test]
    fn chats_deleted_on_our_other_devices() {
        use proto::sync_message::delete_for_me::{ConversationDelete, LocalOnlyConversationDelete};
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        for offset in 0..3 {
            let sent_at = now + offset;
            deliver(&receiver, &our_address, &mut alice, &text("hi", sent_at), sent_at);
        }
        let alice_id = alice.aci.service_id_string();
        let conversation = || {
            Some(proto::ConversationIdentifier {
                identifier: Some(proto::conversation_identifier::Identifier::ThreadServiceId(
                    alice_id.clone(),
                )),
            })
        };
        let named = |sent_at| proto::AddressableMessage {
            author: Some(proto::addressable_message::Author::AuthorServiceId(
                alice_id.clone(),
            )),
            sent_timestamp: Some(sent_at),
        };
        let delete_until = |sent_at| proto::sync_message::DeleteForMe {
            conversation_deletes: vec![ConversationDelete {
                conversation: conversation(),
                most_recent_messages: vec![named(sent_at), named(now)],
                most_recent_non_expiring_messages: Vec::new(),
                is_full_delete: Some(true),
            }],
            ..Default::default()
        };
        let count = || receiver.store.messages(&alice_id, None, 10).unwrap().len();
        let listed = || receiver.store.conversation(&alice_id).unwrap().unwrap().last_activity > 0;

        let from_phone = |delete| {
            let delete = sync(proto::SyncMessage {
                content: Some(sync_message::Content::DeleteForMe(delete)),
                ..Default::default()
            });
            from_phone(&receiver, delete, now + 10)
        };

        // The phone hadn't seen the newest message yet: it stays.
        let events = from_phone(delete_until(now + 1));
        assert!(events
            .iter()
            .any(|event| matches!(event, Event::ConversationCleared { .. })));
        assert_eq!(count(), 1);
        assert!(listed());

        let local_only = proto::sync_message::DeleteForMe {
            local_only_conversation_deletes: vec![LocalOnlyConversationDelete {
                conversation: conversation(),
            }],
            ..Default::default()
        };
        from_phone(local_only);
        assert_eq!(count(), 1, "a message the phone could have keeps the chat");

        from_phone(delete_until(now + 2));
        assert_eq!(count(), 0);
        assert!(!listed());
    }

    #[test]
    fn files_deleted_on_our_other_devices() {
        use proto::sync_message::delete_for_me::AttachmentDelete;
        let (receiver, our_address, mut alice) = setup();
        let alice_id = alice.aci.service_id_string();
        let photo = |id: u8| proto::AttachmentPointer {
            client_uuid: Some(vec![id; 16]),
            content_type: Some("image/jpeg".into()),
            digest: Some(vec![id; 32]),
            size: Some(id.into()),
            ..Default::default()
        };
        let album = |timestamp| {
            data(timestamp, |message| message.attachments = [1, 2, 3].map(photo).into())
        };
        let delete = |sent_at, named: AttachmentDelete| {
            let author = proto::addressable_message::Author::AuthorServiceId(alice_id.clone());
            let delete = AttachmentDelete {
                target_message: Some(proto::AddressableMessage {
                    author: Some(author),
                    sent_timestamp: Some(sent_at),
                }),
                ..named
            };
            sync(proto::SyncMessage {
                content: Some(sync_message::Content::DeleteForMe(sync_message::DeleteForMe {
                    attachment_deletes: vec![delete],
                    ..Default::default()
                })),
                ..Default::default()
            })
        };
        let last = || receiver.store.messages(&alice_id, None, 1).unwrap().remove(0);
        // Their sizes tell them apart.
        let left = || -> Vec<u64> {
            last().attachments.iter().map(|attachment| attachment.size).collect()
        };
        deliver(&receiver, &our_address, &mut alice, &album(1000), 1000);
        assert_eq!(left(), [1, 2, 3]);
        let by_id = AttachmentDelete {
            client_uuid: Some(vec![1; 16]),
            ..Default::default()
        };
        let events = from_phone(&receiver, delete(1000, by_id.clone()), 1001);
        assert!(events.iter().any(|event| matches!(event, Event::MessageUpdated { .. })));
        assert_eq!(left(), [2, 3]);
        // An app that knows no ids names what was uploaded.
        let by_digest = AttachmentDelete {
            fallback_digest: Some(vec![2; 32]),
            ..Default::default()
        };
        from_phone(&receiver, delete(1000, by_digest), 1002);
        assert_eq!(left(), [3]);
        assert!(from_phone(&receiver, delete(1000, by_id.clone()), 1003).is_empty());
        // Or the file itself, once we have it. The message stays.
        let photo = b"a photo";
        let by_hash = AttachmentDelete {
            fallback_plaintext_hash: Some(Sha256::digest(photo).to_vec()),
            ..Default::default()
        };
        from_phone(&receiver, delete(1000, by_hash.clone()), 1004);
        assert_eq!(left(), [3]);
        let file = receiver.store.write_file(ATTACHMENTS_DIR, "photo", photo).unwrap();
        receiver.store.set_attachment_file(last().attachments[0].id, &file).unwrap();
        from_phone(&receiver, delete(1000, by_hash), 1005);
        assert!(left().is_empty());
        assert!(receiver.store.read_file(&file).is_err());

        // Before the message came.
        from_phone(&receiver, delete(2000, by_id), 2001);
        deliver(&receiver, &our_address, &mut alice, &album(2000), 2000);
        assert_eq!(left(), [2, 3]);
    }

    #[test]
    fn messages_bring_their_timer() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let day = 24 * 60 * 60;
        let message = |body: &str, timestamp: u64, version: u32| proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some(body.into()),
                timestamp: Some(timestamp),
                expire_timer: Some(day),
                expire_timer_version: Some(version),
                ..Default::default()
            })),
            ..Default::default()
        };
        deliver(&receiver, &our_address, &mut alice, &message("psst", now, 2), now);
        let alice_id = alice.aci.service_id_string();
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        assert_eq!(messages.len(), 2);
        assert!(messages[0].service, "the notice comes first");
        assert!(messages[0].body.ends_with(" set the disappearing message time to 1 day."));
        assert_eq!(messages[1].expire_timer, day);
        assert_eq!(messages[1].expires_at, None, "it counts down once read");
        assert_eq!(receiver.store.conversation_timer(&alice_id).unwrap().seconds, day);

        deliver(&receiver, &our_address, &mut alice, &message("again", now + 5, 2), now + 5);
        assert_eq!(
            receiver.store.messages(&alice_id, None, 10).unwrap().len(),
            3,
            "the same timer adds no notice"
        );
    }

    #[test]
    fn mentions_keep_their_ranges_and_quotes_read_as_text() {
        let (receiver, our_address, mut alice) = setup();
        let now = 1_700_000_000_000;
        let alice_id = alice.aci.service_id_string();
        receiver
            .store
            .ensure_conversation(&alice_id, ConversationKind::Direct)
            .unwrap();
        receiver
            .store
            .set_conversation_title(&alice_id, "Alice")
            .unwrap();
        let mention = |start| proto::BodyRange {
            start: Some(start),
            length: Some(1),
            associated_value: Some(proto::body_range::AssociatedValue::MentionAci(
                alice_id.clone(),
            )),
        };
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some("hi \u{FFFC}".into()),
                body_ranges: vec![mention(3), mention(30)],
                timestamp: Some(now),
                quote: Some(proto::data_message::Quote {
                    id: Some(now - 100),
                    author_aci: Some(alice_id.clone()),
                    text: Some("\u{FFFC} said so".into()),
                    body_ranges: vec![mention(0)],
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        deliver(&receiver, &our_address, &mut alice, &content, now);
        let messages = receiver.store.messages(&alice_id, None, 10).unwrap();
        let message = messages.last().unwrap();
        assert_eq!(message.body_ranges.len(), 1, "a range past the body is dropped");
        assert_eq!(message.body_ranges[0].mention.as_deref(), Some(alice_id.as_str()));
        assert_eq!(message.quote.as_ref().unwrap().text, "@Alice said so");
        let conversation = receiver.store.conversation(&alice_id).unwrap().unwrap();
        assert_eq!(conversation.preview, "hi @Alice");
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
