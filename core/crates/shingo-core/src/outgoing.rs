//! Sending messages. Mirrors the 1:1 path of Signal-Desktop's
//! `ts/textsecure/OutgoingMessage.preload.ts`. Group messages go to the
//! members with group send endorsements at once with our sender key, and
//! to the rest one by one the same way as 1:1 messages, like
//! `sendToGroupViaSenderKey` in `ts/util/sendToGroup.preload.ts`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::StreamExt as _;
use http::{HeaderMap, Method};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::{Aci, DeviceId, ServiceId};
use libsignal_net::chat::Request;
use libsignal_net_chat::api::RequestError;
use libsignal_bridge_types::net::chat::UnauthenticatedChatConnection;
use libsignal_net_chat::api::UserBasedAuthorization;
use libsignal_net_chat::api::messages::{
    AuthenticatedChatApi as _, MismatchedDeviceError, MultiRecipientSendAuthorization,
    MultiRecipientSendFailure, SealedSendFailure, SingleOutboundSealedSenderMessage,
    SingleOutboundUnsealedMessage, UnauthenticatedChatApi as _, UnsealedSendFailure,
    UserBasedSendAuthorization,
};
use libsignal_protocol::{
    CiphertextMessage, CiphertextMessageType, ContentHint, IdentityKey, KyberPreKeyId,
    PreKeyBundle, PreKeyId, ProtocolAddress, PublicKey, SenderCertificate, SessionRecord,
    SessionStore as _, SignedPreKeyId, Timestamp, UnidentifiedSenderMessageContent,
    create_sender_key_distribution_message, group_encrypt, kem, message_encrypt,
    process_prekey_bundle, sealed_sender_encrypt_from_usmc, sealed_sender_multi_recipient_encrypt,
};
use zkgroup::groups::{GroupSecretParams, GroupSendFullToken};
use prost::Message as _;
use rand::Rng as _;
use serde::Deserialize;

use crate::account::Account;
use crate::net::Network;
use crate::sealed_sender::SealedSender;
use crate::disappearing::Timer;
use crate::group_send;
use crate::link_previews::NewLinkPreview;
use crate::text::BodyRange;
use crate::messages::{Message, MessageStatus, NewAttachment, NewMessage, NewQuote};
use crate::proto;
use crate::protocol_store::ProtocolStore;
use crate::store::{IdentityKind, Store, StoreError};

const MAX_ATTEMPTS: usize = 3;
/// How often a sender key send starts over after fixing what it found,
/// Signal-Desktop's `MAX_RECURSION`.
const SENDER_KEY_ATTEMPTS: usize = 10;
/// Group members sent to at the same time.
const GROUP_SEND_CONCURRENCY: usize = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const PADDING_BLOCK: usize = 160;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("not connected")]
    Offline,
    #[error("recipient is not a Signal user")]
    Unregistered,
    #[error("devices kept changing while sending")]
    TooManyRetries,
    #[error("bad recipient")]
    BadRecipient,
    #[error("you are not a member of this group")]
    NotGroupMember,
    #[error("group: {0}")]
    Group(String),
    #[error("attachment: {0}")]
    Attachment(String),
    #[error("server: {0}")]
    Server(String),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error(transparent)]
    Curve(#[from] libsignal_core::curve::CurveError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, SendError>;

/// Content is padded to a multiple of 160 bytes, ending in 0x80 0x00...

/// What a sealed message tells its recipients besides the content.
struct SealedHeader {
    certificate: SenderCertificate,
    hint: ContentHint,
    group_id: Vec<u8>,
}

/// Encrypts `padded` with our sender key for `distribution_id` and seals
/// it once for all `devices` (member, device, registration id), as the
/// server's multi-recipient endpoint takes it.
async fn seal_for_sender_key(
    protocol: &ProtocolStore,
    local: &ProtocolAddress,
    distribution_id: uuid::Uuid,
    mut devices: Vec<(String, u32, u32)>,
    padded: &[u8],
    header: SealedHeader,
) -> Result<Vec<u8>> {
    devices.sort();
    let message = group_encrypt(
        &mut protocol.clone(),
        local,
        distribution_id,
        padded,
        &mut rand::rng(),
    )
    .await?;
    let content = UnidentifiedSenderMessageContent::new(
        CiphertextMessageType::SenderKey,
        header.certificate,
        message.serialized().to_vec(),
        header.hint,
        Some(header.group_id),
    )?;
    let mut addresses = Vec::with_capacity(devices.len());
    let mut sessions: Vec<SessionRecord> = Vec::with_capacity(devices.len());
    for (name, device, _) in devices {
        let device = DeviceId::try_from(device).map_err(|_| SendError::BadRecipient)?;
        let address = ProtocolAddress::new(name, device);
        sessions.push(
            protocol
                .load_session(&address)
                .await?
                .ok_or(SendError::BadRecipient)?,
        );
        addresses.push(address);
    }
    Ok(sealed_sender_multi_recipient_encrypt(
        &addresses.iter().collect::<Vec<_>>(),
        &sessions.iter().collect::<Vec<_>>(),
        Vec::<ServiceId>::new(),
        &content,
        protocol,
        &mut rand::rng(),
    )
    .await?)
}

pub(crate) fn pad(content: &proto::Content) -> Vec<u8> {
    let mut bytes = content.encode_to_vec();
    bytes.push(0x80);
    bytes.resize(bytes.len().next_multiple_of(PADDING_BLOCK), 0);
    bytes
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerKey {
    key_id: u32,
    public_key: String,
    signature: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerDevice {
    device_id: u32,
    registration_id: u32,
    pre_key: Option<ServerKey>,
    signed_pre_key: ServerKey,
    pq_pre_key: ServerKey,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerKeys {
    identity_key: String,
    devices: Vec<ServerDevice>,
}

fn decode(text: &str, field: &str) -> Result<Vec<u8>> {
    crate::encoding::decode_base64(text)
        .ok_or_else(|| SendError::Server(format!("bad base64 in keys: {field}")))
}

fn parse_bundles(keys: ServerKeys) -> Result<Vec<PreKeyBundle>> {
    let identity = IdentityKey::decode(&decode(&keys.identity_key, "identityKey")?)?;
    keys.devices
        .into_iter()
        .map(|device| {
            let pre_key = device
                .pre_key
                .map(|key| {
                    Ok::<_, SendError>((
                        PreKeyId::from(key.key_id),
                        PublicKey::deserialize(&decode(&key.public_key, "preKey")?)?,
                    ))
                })
                .transpose()?;
            let signature = |key: &ServerKey, field: &str| {
                key.signature
                    .as_deref()
                    .map(|signature| decode(signature, field))
                    .transpose()?
                    .ok_or(SendError::Server(format!("unsigned {field}")))
            };
            Ok(PreKeyBundle::new(
                device.registration_id,
                DeviceId::try_from(device.device_id).map_err(|_| SendError::BadRecipient)?,
                pre_key,
                SignedPreKeyId::from(device.signed_pre_key.key_id),
                PublicKey::deserialize(&decode(&device.signed_pre_key.public_key, "signedPreKey")?)?,
                signature(&device.signed_pre_key, "signedPreKey")?,
                KyberPreKeyId::from(device.pq_pre_key.key_id),
                kem::PublicKey::deserialize(&decode(&device.pq_pre_key.public_key, "pqPreKey")?)?,
                signature(&device.pq_pre_key, "pqPreKey")?,
                identity,
            )?)
        })
        .collect()
}

pub struct Outgoing {
    store: Arc<Store>,
    protocol: ProtocolStore,
    aci: Aci,
    device_id: DeviceId,
    profile_key: Vec<u8>,
    network: Arc<Network>,
    /// What sealed messages go over, made when first needed and again
    /// when it went.
    unauthenticated: tokio::sync::Mutex<Option<Arc<UnauthenticatedChatConnection>>>,
}

pub enum Outbound {
    Data(proto::DataMessage),
    /// A new version of our message sent at `target`.
    Edit {
        target: u64,
        data: proto::DataMessage,
    },
}

/// Whose chat a sync message is about: a person's, or a group's by its id.
pub enum Thread {
    Person(ServiceId),
    Group(Vec<u8>),
}

pub enum Destination {
    Direct(ServiceId),
    Group {
        master_key: Vec<u8>,
        revision: u32,
        members: Vec<ServiceId>,
        /// The signed change a group update brings to the members.
        change: Option<Vec<u8>>,
    },
}

/// A group as sending to it needs it.
struct GroupTarget {
    conversation_id: String,
    secret: GroupSecretParams,
    /// The id sealed messages name.
    group_id: Vec<u8>,
}

impl GroupTarget {
    fn of(master_key: &[u8]) -> Option<Self> {
        let secret = crate::groups::secret_params(master_key)?;
        Some(Self {
            conversation_id: crate::groups::conversation_id(&secret),
            group_id: secret.get_group_identifier().to_vec(),
            secret,
        })
    }
}

/// What to send to one account's devices.
enum Payload<'a> {
    Message(&'a [u8]),
    /// A message in the group with this id, with the member's group send
    /// token for when there's no access key for them.
    Group {
        plaintext: &'a [u8],
        group_id: &'a [u8],
        token: Option<GroupSendFullToken>,
        online: bool,
        hint: ContentHint,
    },
    /// A data message, which we can send again when it doesn't decrypt.
    Data(&'a [u8]),
    SyncToOurDevices(&'a [u8]),
    /// Dropped by the server for devices that aren't connected.
    Online(&'a [u8]),
}

/// How a message goes: Signal's content hint, whether it's only for
/// devices that are connected, and whether it should wake them.
#[derive(Clone, Copy)]
struct Delivery {
    hint: ContentHint,
    online: bool,
    urgent: bool,
}

/// Why a sealed message didn't go.
enum SealedFailure {
    /// The server turned the access key down.
    Unauthorized,
    Mismatch(MismatchedDeviceError),
    /// The connection went; the next try makes a new one.
    Disconnected,
    Other(SendError),
}

impl From<SendError> for SealedFailure {
    fn from(error: SendError) -> Self {
        Self::Other(error)
    }
}

impl Outgoing {
    pub fn new(
        store: Arc<Store>,
        protocol: ProtocolStore,
        account: &Account,
        network: Arc<Network>,
    ) -> Self {
        Self {
            store,
            protocol,
            aci: Aci::parse_from_service_id_string(&account.aci).expect("stored ACI is valid"),
            device_id: DeviceId::try_from(account.device_id).expect("valid device id"),
            profile_key: account.profile_key.clone(),
            network,
            unauthenticated: tokio::sync::Mutex::new(None),
        }
    }

    fn local_address(&self) -> ProtocolAddress {
        ProtocolAddress::new(self.aci.service_id_string(), self.device_id)
    }

    /// Stores the message as sending; `send` then delivers it.
    /// Its countdown starts right away when it disappears.
    pub fn prepare(
        &self,
        conversation_id: &str,
        body: &str,
        body_ranges: &[BodyRange],
        attachments: &[NewAttachment],
        quote: Option<&NewQuote>,
        timer: Timer,
        link_preview: Option<&NewLinkPreview>,
    ) -> Result<Message> {
        let sent_at = now_millis();
        self.store
            .insert_message(&NewMessage {
                conversation_id,
                author: &self.aci.service_id_string(),
                author_device: self.device_id.into(),
                sent_at,
                received_at: sent_at,
                outgoing: true,
                body,
                status: MessageStatus::Sending,
                attachments,
                quote,
                expire_timer: timer.seconds,
                expires_at: timer.expires_at(sent_at),
                body_ranges,
                link_preview,
            })?
            .ok_or(SendError::Server("duplicate message timestamp".into()))
    }

    /// Sends a data message, or an edit of one, to everyone in the
    /// destination and a transcript of it to our other devices.
    /// `timestamp` is the new message's own timestamp.
    pub async fn send(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: &Destination,
        timestamp: u64,
        outbound: Outbound,
    ) -> Result<()> {
        let (mut data, edit_target) = match outbound {
            Outbound::Data(data) => (data, None),
            Outbound::Edit { target, data } => (data, Some(target)),
        };
        data.timestamp = Some(timestamp);
        data.profile_key = Some(self.profile_key.clone());
        // Note to Self only goes to our other devices, as the transcript.
        let recipients = match destination {
            Destination::Direct(recipient) if *recipient == ServiceId::from(self.aci) => {
                Vec::new()
            }
            Destination::Direct(recipient) => vec![*recipient],
            Destination::Group {
                master_key,
                revision,
                members,
                change,
            } => {
                data.group_v2 = Some(proto::GroupContextV2 {
                    master_key: Some(master_key.clone()),
                    revision: Some(*revision),
                    group_change: change.clone(),
                });
                members
                    .iter()
                    .copied()
                    .filter(|member| *member != ServiceId::from(self.aci))
                    .collect()
            }
        };
        let edit = edit_target.map(|target| proto::EditMessage {
            target_sent_timestamp: Some(target),
            data_message: Some(data.clone()),
        });
        let content = proto::Content {
            content: Some(match &edit {
                Some(edit) => proto::content::Content::EditMessage(edit.clone()),
                None => proto::content::Content::DataMessage(data.clone()),
            }),
            ..Default::default()
        };
        let padded = pad(&content);
        let group = match destination {
            Destination::Group { master_key, .. } => GroupTarget::of(master_key),
            Destination::Direct(_) => None,
        };
        // Kept to go again to whoever can't decrypt it, like
        // Signal-Desktop's insertSentProto.
        let conversation_id = match (&group, destination) {
            (Some(group), _) => Some(group.conversation_id.clone()),
            (None, Destination::Direct(recipient)) => Some(recipient.service_id_string()),
            (None, Destination::Group { .. }) => None,
        };
        if let Some(conversation_id) = conversation_id {
            let names: Vec<String> = recipients.iter().map(ServiceId::service_id_string).collect();
            if let Err(error) = self.store.log_sent(
                timestamp,
                &conversation_id,
                &content.encode_to_vec(),
                true,
                &names,
                now_millis(),
            ) {
                log::error!("database error: {error}");
            }
        }
        let results: Vec<(ServiceId, Result<()>)> = match &group {
            Some(group) => {
                let delivery = Delivery {
                    hint: ContentHint::Resendable,
                    online: false,
                    urgent: true,
                };
                self.send_to_group(chat, group, recipients, timestamp, &padded, delivery)
                    .await
            }
            None => {
                let mut results = Vec::new();
                for recipient in recipients {
                    let result = self
                        .send_to(chat, recipient, timestamp, Payload::Data(&padded), true)
                        .await;
                    results.push((recipient, result));
                }
                results
            }
        };
        let mut delivered = Vec::new();
        let mut first_error = None;
        for (recipient, result) in results {
            match result {
                Ok(()) => delivered.push(recipient),
                Err(error) => {
                    log::warn!("failed to send to a recipient: {error}");
                    first_error.get_or_insert(error);
                }
            }
        }
        // A group message counts as sent when it reached someone; members
        // who deleted their account will never get it.
        if let Some(error) = first_error
            && (delivered.is_empty() || matches!(destination, Destination::Direct(_)))
        {
            return Err(error);
        }

        let mut sent = proto::sync_message::Sent {
            destination_service_id: match destination {
                Destination::Direct(recipient) => Some(recipient.service_id_string()),
                Destination::Group { .. } => None,
            },
            timestamp: Some(timestamp),
            unidentified_status: delivered
                .iter()
                .map(|recipient| proto::sync_message::sent::UnidentifiedDeliveryStatus {
                    destination_service_id: Some(recipient.service_id_string()),
                    unidentified: Some(false),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        match edit {
            Some(edit) => sent.edit_message = Some(edit),
            None => sent.message = Some(data),
        }
        let transcript = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::Sent(sent)),
                ..Default::default()
            })),
            ..Default::default()
        };
        if let Err(error) = self
            .send_to(
                chat,
                self.aci.into(),
                timestamp,
                Payload::SyncToOurDevices(&pad(&transcript)),
                true,
            )
            .await
        {
            // The recipient has the message; only our other devices miss it.
            log::warn!("failed to sync sent message to our devices: {error}");
        }
        Ok(())
    }

    /// Tells our other devices we deleted these messages here, as
    /// (conversation, author, sent_at).
    pub async fn send_delete_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        deleted: &[(proto::ConversationIdentifier, String, u64)],
    ) -> Result<()> {
        let mut by_conversation: Vec<proto::sync_message::delete_for_me::MessageDeletes> =
            Vec::new();
        for (conversation, author, sent_at) in deleted {
            let message = addressable(author, *sent_at);
            match by_conversation
                .iter_mut()
                .find(|deletes| deletes.conversation.as_ref() == Some(conversation))
            {
                Some(deletes) => deletes.messages.push(message),
                None => by_conversation.push(proto::sync_message::delete_for_me::MessageDeletes {
                    conversation: Some(conversation.clone()),
                    messages: vec![message],
                }),
            }
        }
        self.send_delete_for_me(
            chat,
            proto::sync_message::DeleteForMe {
                message_deletes: by_conversation,
                ..Default::default()
            },
        )
        .await
    }

    /// Tells our other devices we deleted a chat's messages: the ones up
    /// to the newest of `recent` they have (or of `lasting`, the newest
    /// that don't disappear, if they have none of those). With `full` the
    /// chat leaves their chat list too; a chat with nothing they could
    /// find in it just goes. Mirrors Signal-Desktop's
    /// `destroyMessagesInner` in `ts/models/conversations.preload.ts`.
    pub async fn send_conversation_delete_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        conversation: proto::ConversationIdentifier,
        recent: &[(String, u64)],
        lasting: &[(String, u64)],
        full: bool,
    ) -> Result<()> {
        use proto::sync_message::delete_for_me::{ConversationDelete, LocalOnlyConversationDelete};
        let delete = if recent.is_empty() {
            proto::sync_message::DeleteForMe {
                local_only_conversation_deletes: vec![LocalOnlyConversationDelete {
                    conversation: Some(conversation),
                }],
                ..Default::default()
            }
        } else {
            let addressables = |messages: &[(String, u64)]| {
                messages
                    .iter()
                    .map(|(author, sent_at)| addressable(author, *sent_at))
                    .collect()
            };
            proto::sync_message::DeleteForMe {
                conversation_deletes: vec![ConversationDelete {
                    conversation: Some(conversation),
                    most_recent_messages: addressables(recent),
                    most_recent_non_expiring_messages: addressables(lasting),
                    is_full_delete: Some(full),
                }],
                ..Default::default()
            }
        };
        self.send_delete_for_me(chat, delete).await
    }

    async fn send_delete_for_me(
        &self,
        chat: &AuthenticatedChatConnection,
        delete: proto::sync_message::DeleteForMe,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::DeleteForMe(delete)),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices our profile changed, so they fetch it.
    pub async fn send_fetch_latest_profile(
        &self,
        chat: &AuthenticatedChatConnection,
    ) -> Result<()> {
        use proto::sync_message::fetch_latest::Type;
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::FetchLatest(
                    proto::sync_message::FetchLatest {
                        r#type: Some(Type::LocalProfile.into()),
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Our profile key alone, so someone we call sees who we are; mirrors
    /// Signal-Desktop's sendProfileKeyUpdate.
    pub async fn send_profile_key(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
    ) -> Result<()> {
        let timestamp = now_millis();
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                profile_key: Some(self.profile_key.clone()),
                flags: Some(proto::data_message::Flags::ProfileKeyUpdate as u32),
                timestamp: Some(timestamp),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(chat, destination, timestamp, Payload::Message(&pad(&content)), false)
            .await
    }

    /// Tells someone, or a group's members, that we started or stopped
    /// typing, like Signal-Desktop's sendTypingMessage: online only, so
    /// whoever isn't connected never gets it, and not urgent.
    pub async fn send_typing(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: &Destination,
        started: bool,
    ) -> Result<()> {
        use proto::typing_message::Action;
        let timestamp = now_millis();
        let (recipients, group) = match destination {
            Destination::Direct(recipient) => (vec![*recipient], None),
            Destination::Group {
                master_key,
                members,
                ..
            } => (
                members
                    .iter()
                    .copied()
                    .filter(|member| *member != ServiceId::from(self.aci))
                    .collect(),
                GroupTarget::of(master_key),
            ),
        };
        let content = proto::Content {
            content: Some(proto::content::Content::TypingMessage(proto::TypingMessage {
                timestamp: Some(timestamp),
                action: Some(if started { Action::Started } else { Action::Stopped }.into()),
                group_id: group.as_ref().map(|group| group.group_id.clone()),
            })),
            ..Default::default()
        };
        let padded = pad(&content);
        let Some(group) = group else {
            let mut result = Ok(());
            for recipient in recipients {
                result = result.and(
                    self.send_to(chat, recipient, timestamp, Payload::Online(&padded), false)
                        .await,
                );
            }
            return result;
        };
        let delivery = Delivery {
            hint: ContentHint::Implicit,
            online: true,
            urgent: false,
        };
        self.send_to_group(chat, &group, recipients, timestamp, &padded, delivery)
            .await
            .into_iter()
            .map(|(_, result)| result)
            .collect()
    }

    /// Sends to a group's members: those with group send endorsements at
    /// once with our sender key, the rest, or everyone when that fails,
    /// one by one. Like Signal-Desktop's `sendContentMessageToGroup`.
    async fn send_to_group(
        &self,
        chat: &AuthenticatedChatConnection,
        group: &GroupTarget,
        recipients: Vec<ServiceId>,
        timestamp: u64,
        padded: &[u8],
        delivery: Delivery,
    ) -> Vec<(ServiceId, Result<()>)> {
        let mut results = match self
            .send_with_sender_key(chat, group, &recipients, timestamp, padded, delivery)
            .await
        {
            Ok(results) => results,
            Err(error) => {
                log::info!("sending to the group one by one: {error}");
                Vec::new()
            }
        };
        let done: HashSet<ServiceId> = results.iter().map(|(recipient, _)| *recipient).collect();
        let endorsements = self
            .store
            .group_endorsements(&group.conversation_id)
            .ok()
            .flatten()
            .filter(|endorsements| endorsements.valid(now_millis()));
        let rest: Vec<(ServiceId, Option<GroupSendFullToken>)> = recipients
            .into_iter()
            .filter(|recipient| !done.contains(recipient))
            .map(|recipient| {
                let token = endorsements.as_ref().and_then(|endorsements| {
                    endorsements.token([recipient.service_id_string()], &group.secret)
                });
                (recipient, token)
            })
            .collect();
        let others: Vec<(ServiceId, Result<()>)> = futures::stream::iter(rest)
            .map(|(recipient, token)| {
                let payload = Payload::Group {
                    plaintext: padded,
                    group_id: &group.group_id,
                    token,
                    online: delivery.online,
                    hint: delivery.hint,
                };
                async move {
                    let result = self
                        .send_to(chat, recipient, timestamp, payload, delivery.urgent)
                        .await;
                    (recipient, result)
                }
            })
            .buffer_unordered(GROUP_SEND_CONCURRENCY)
            .collect()
            .await;
        results.extend(others);
        results
    }

    /// Sends one sealed message to the devices of every member with a
    /// group send endorsement, encrypted with our sender key, which goes
    /// to devices that don't have it first; Signal-Desktop's
    /// `sendToGroupViaSenderKey`. Returns how it went for those members,
    /// or why it couldn't be used.
    async fn send_with_sender_key(
        &self,
        chat: &AuthenticatedChatConnection,
        group: &GroupTarget,
        recipients: &[ServiceId],
        timestamp: u64,
        padded: &[u8],
        delivery: Delivery,
    ) -> Result<Vec<(ServiceId, Result<()>)>> {
        let id = &group.conversation_id;
        let now = now_millis();
        let endorsements = self
            .store
            .group_endorsements(id)?
            .filter(|endorsements| endorsements.valid(now))
            .ok_or_else(|| SendError::Group("no group send endorsements".into()))?;
        let members: HashSet<String> = self
            .store
            .group(id)?
            .map(|group| group.members.into_iter().collect())
            .unwrap_or_default();
        let our_name = self.aci.service_id_string();
        let our_device = u32::from(self.device_id);
        for _ in 0..SENDER_KEY_ATTEMPTS {
            // Our key, made anew after a while.
            let info = match self.store.sender_key_info(id)? {
                Some(info)
                    if now.saturating_sub(info.created_at) < group_send::SENDER_KEY_MAX_AGE =>
                {
                    info
                }
                old => {
                    let distribution_id =
                        old.map_or_else(
                            || uuid::Builder::from_random_bytes(rand::random()).into_uuid(),
                            |info| info.distribution_id,
                        );
                    self.store
                        .reset_sender_key(id, distribution_id, &our_name, our_device, now)?;
                    continue;
                }
            };

            // Members it can go to, with their devices, starting sessions
            // with those we have none with.
            let mut eligible = Vec::new();
            let mut devices = Vec::new();
            for &recipient in recipients {
                let name = recipient.service_id_string();
                if !members.contains(&name) || !endorsements.has(&name) {
                    continue;
                }
                let mut found = self.registrations(&name).await?;
                if found.is_empty() {
                    match self.fetch_sessions(chat, recipient, None).await {
                        Ok(()) => found = self.registrations(&name).await?,
                        Err(SendError::Unregistered) => continue,
                        Err(error) => return Err(error),
                    }
                }
                if found.is_empty() {
                    continue;
                }
                eligible.push(recipient);
                devices.extend(
                    found
                        .into_iter()
                        .map(|(device, registration_id)| (name.clone(), device, registration_id)),
                );
            }
            if eligible.len() < 2 {
                return Err(SendError::Group("too few members for a sender key".into()));
            }

            let have_key = self.store.sender_key_devices(id)?;
            let changes = group_send::device_changes(&have_key, &devices);
            // Someone left: they mustn't read what comes next.
            if changes.removed.iter().any(|device| !members.contains(device.member)) {
                self.store
                    .reset_sender_key(id, info.distribution_id, &our_name, our_device, now)?;
                continue;
            }
            if !changes.added.is_empty() {
                self.distribute_sender_key(chat, group, &endorsements, info.distribution_id, &changes.added, delivery)
                    .await?;
                self.store.add_sender_key_devices(id, &changes.added)?;
                continue;
            }
            if !changes.removed.is_empty() {
                let removed: Vec<(&str, u32)> = changes
                    .removed
                    .iter()
                    .map(|device| (device.member, device.device))
                    .collect();
                self.store.remove_sender_key_devices(id, &removed)?;
            }

            let token = endorsements
                .token(eligible.iter().map(ServiceId::service_id_string), &group.secret)
                .ok_or_else(|| SendError::Group("no group send token".into()))?;
            let payload = self
                .encrypt_for_sender_key(chat, info.distribution_id, &devices, padded, group, delivery.hint)
                .await?;
            let connection = self
                .unauthenticated()
                .await
                .map_err(|_| SendError::Server("no unauthenticated connection".into()))?;
            let sent = connection
                .as_typed(|chat| {
                    chat.send_multi_recipient_message(
                        payload.into(),
                        Timestamp::from_epoch_millis(timestamp),
                        MultiRecipientSendAuthorization::Group(token),
                        delivery.online,
                        delivery.urgent,
                    )
                })
                .await;
            match sent {
                Ok(response) => {
                    for &gone in &response.unregistered_ids {
                        self.forget_sessions(gone)?;
                    }
                    return Ok(eligible
                        .into_iter()
                        .map(|recipient| {
                            let result = if response.unregistered_ids.contains(&recipient) {
                                Err(SendError::Unregistered)
                            } else {
                                Ok(())
                            };
                            (recipient, result)
                        })
                        .collect());
                }
                Err(RequestError::Other(MultiRecipientSendFailure::MismatchedDevices(mismatches))) => {
                    for mismatch in mismatches {
                        // Re-registered or gone devices need our key again.
                        let name = mismatch.account.service_id_string();
                        let stale: Vec<(&str, u32)> = mismatch
                            .stale_devices
                            .iter()
                            .chain(&mismatch.extra_devices)
                            .map(|&device| (name.as_str(), u32::from(device)))
                            .collect();
                        self.store.remove_sender_key_devices(id, &stale)?;
                        self.handle_mismatch(chat, mismatch.account, mismatch).await?;
                    }
                }
                Err(RequestError::Other(MultiRecipientSendFailure::Unauthorized)) => {
                    return Err(SendError::Group("group send token turned down".into()));
                }
                Err(RequestError::Disconnected(_) | RequestError::Timeout) => {
                    self.unauthenticated.lock().await.take();
                    return Err(SendError::Server("disconnected".into()));
                }
                Err(error) => return Err(SendError::Server(error.to_string())),
            }
        }
        Err(SendError::TooManyRetries)
    }

    /// The devices we have sessions with for `name`, with their
    /// registration ids.
    async fn registrations(&self, name: &str) -> Result<Vec<(u32, u32)>> {
        let devices = self.store.session_devices(IdentityKind::Aci, name)?;
        let protocol = self.protocol.clone();
        let store = self.store.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(async {
                let mut result = Vec::with_capacity(devices.len());
                for device in devices {
                    let Ok(id) = DeviceId::try_from(device) else {
                        continue;
                    };
                    let session = protocol
                        .load_session(&ProtocolAddress::new(name.clone(), id))
                        .await?;
                    if let Some(session) = session {
                        result.push((device, session.remote_registration_id()?));
                    }
                }
                Ok(result)
            })
        })
        .await
        .expect("reading sessions does not panic")
    }

    /// Gives our sender key to the members whose devices don't have it,
    /// each in a message of its own, like Signal-Desktop's
    /// `sendSenderKeyDistributionMessage`.
    async fn distribute_sender_key(
        &self,
        chat: &AuthenticatedChatConnection,
        group: &GroupTarget,
        endorsements: &group_send::Endorsements,
        distribution_id: uuid::Uuid,
        devices: &[group_send::KeyDevice<'_>],
        delivery: Delivery,
    ) -> Result<()> {
        let protocol = self.protocol.clone();
        let store = self.store.clone();
        let local = self.local_address();
        let message = tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(create_sender_key_distribution_message(
                &local,
                distribution_id,
                &mut protocol.clone(),
                &mut rand::rng(),
            ))
        })
        .await
        .expect("making a sender key does not panic")?;
        let content = proto::Content {
            sender_key_distribution_message: Some(message.serialized().to_vec()),
            ..Default::default()
        };
        let padded = pad(&content);
        let members: HashSet<ServiceId> = devices
            .iter()
            .filter_map(|device| ServiceId::parse_from_service_id_string(device.member))
            .collect();
        let timestamp = now_millis();
        let results: Vec<(ServiceId, Result<()>)> = futures::stream::iter(members)
            .map(|member| {
                let payload = Payload::Group {
                    plaintext: &padded,
                    group_id: &group.group_id,
                    token: endorsements.token([member.service_id_string()], &group.secret),
                    online: false,
                    hint: delivery.hint,
                };
                async move {
                    let result = self
                        .send_to(chat, member, timestamp, payload, delivery.urgent)
                        .await;
                    (member, result)
                }
            })
            .buffer_unordered(GROUP_SEND_CONCURRENCY)
            .collect()
            .await;
        for (member, result) in results {
            match result {
                Ok(()) => {}
                // Gone from Signal: left out from now on.
                Err(SendError::Unregistered) => self.forget_sessions(member)?,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Drops our sessions with someone the server says isn't on Signal,
    /// like Signal-Desktop's `markServiceIdUnregistered`.
    fn forget_sessions(&self, recipient: ServiceId) -> Result<()> {
        let name = recipient.service_id_string();
        let devices = self.store.session_devices(IdentityKind::Aci, &name)?;
        self.store.delete_sessions(IdentityKind::Aci, &name, &devices)?;
        Ok(())
    }

    /// Encrypts with our sender key and seals it once for all `devices`,
    /// like Signal-Desktop's `encryptForSenderKey`. The certificate leaves
    /// our number out.
    async fn encrypt_for_sender_key(
        &self,
        chat: &AuthenticatedChatConnection,
        distribution_id: uuid::Uuid,
        devices: &[(String, u32, u32)],
        padded: &[u8],
        group: &GroupTarget,
        hint: ContentHint,
    ) -> Result<Vec<u8>> {
        let certificate = crate::sealed_sender::certificate(&self.store, chat, false)
            .await
            .map_err(|error| SendError::Server(format!("no sender certificate: {error}")))?;
        let protocol = self.protocol.clone();
        let store = self.store.clone();
        let local = self.local_address();
        let devices = devices.to_vec();
        let padded = padded.to_vec();
        let group_id = group.group_id.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(seal_for_sender_key(
                &protocol,
                &local,
                distribution_id,
                devices,
                &padded,
                SealedHeader {
                    certificate,
                    hint,
                    group_id,
                },
            ))
        })
        .await
        .expect("sender key encryption does not panic")
    }

    /// Sends a message we kept again to someone who couldn't decrypt it,
    /// with its own timestamp and, from a group, our sender key first;
    /// Signal-Desktop's `onRetryRequest` with
    /// `maybeAddSenderKeyDistributionMessage`.
    pub async fn resend(
        &self,
        chat: &AuthenticatedChatConnection,
        recipient: ServiceId,
        timestamp: u64,
        sent: crate::send_log::Sent,
        master_key: Option<&[u8]>,
    ) -> Result<()> {
        let mut content = proto::Content::decode(sent.content.as_slice())
            .map_err(|_| SendError::Server("a kept message doesn't decode".into()))?;
        let group = master_key.and_then(GroupTarget::of);
        if let Some(group) = &group
            && let Some(info) = self.store.sender_key_info(&group.conversation_id)?
        {
            let protocol = self.protocol.clone();
            let store = self.store.clone();
            let local = self.local_address();
            let distribution = tokio::task::spawn_blocking(move || {
                let _lock = store.protocol_lock();
                futures::executor::block_on(create_sender_key_distribution_message(
                    &local,
                    info.distribution_id,
                    &mut protocol.clone(),
                    &mut rand::rng(),
                ))
            })
            .await
            .expect("making a sender key does not panic")?;
            content.sender_key_distribution_message = Some(distribution.serialized().to_vec());
        }
        let padded = pad(&content);
        let payload = match &group {
            Some(group) => Payload::Group {
                plaintext: &padded,
                group_id: &group.group_id,
                token: self
                    .store
                    .group_endorsements(&group.conversation_id)?
                    .filter(|endorsements| endorsements.valid(now_millis()))
                    .and_then(|endorsements| {
                        endorsements.token([recipient.service_id_string()], &group.secret)
                    }),
                online: false,
                hint: ContentHint::Resendable,
            },
            None => Payload::Data(&padded),
        };
        self.send_to(chat, recipient, timestamp, payload, sent.urgent).await
    }

    /// A group call's message to the group's members in `destination`,
    /// with our sender key like the group's other messages.
    pub async fn send_call_message_to_group(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: &Destination,
        message: proto::CallMessage,
        urgent: bool,
    ) -> Result<()> {
        let Destination::Group {
            master_key,
            members,
            ..
        } = destination
        else {
            return Err(SendError::BadRecipient);
        };
        let group = GroupTarget::of(master_key).ok_or(SendError::BadRecipient)?;
        let content = proto::Content {
            content: Some(proto::content::Content::CallMessage(message)),
            ..Default::default()
        };
        let recipients = members
            .iter()
            .copied()
            .filter(|member| *member != ServiceId::from(self.aci))
            .collect();
        let delivery = Delivery {
            hint: ContentHint::Default,
            online: false,
            urgent,
        };
        let results = self
            .send_to_group(chat, &group, recipients, now_millis(), &pad(&content), delivery)
            .await;
        // Like a group message, it went if it reached someone.
        if !results.is_empty() && results.iter().all(|(_, result)| result.is_err()) {
            return results.into_iter().find_map(|(_, result)| result.err()).map_or(Ok(()), Err);
        }
        Ok(())
    }

    /// A 1:1 call's signaling to all of `destination`'s devices, as
    /// Signal-Desktop's sendCallingMessage does.
    pub async fn send_call_message(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
        message: proto::CallMessage,
        urgent: bool,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::CallMessage(message)),
            ..Default::default()
        };
        let content = pad(&content);
        // To ourselves, as a group call's ring answered here: our other
        // devices, like Signal-Desktop's send to our own conversation.
        let payload = if destination == ServiceId::from(self.aci) {
            Payload::SyncToOurDevices(&content)
        } else {
            Payload::Message(&content)
        };
        self.send_to(chat, destination, now_millis(), payload, urgent)
            .await
    }

    /// Tells `author` we read, or played, their messages sent at
    /// `timestamps`.
    pub async fn send_receipt(
        &self,
        chat: &AuthenticatedChatConnection,
        author: ServiceId,
        timestamps: Vec<u64>,
        kind: proto::receipt_message::Type,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::ReceiptMessage(proto::ReceiptMessage {
                r#type: Some(kind.into()),
                timestamp: timestamps,
            })),
            ..Default::default()
        };
        self.send_to(chat, author, now_millis(), Payload::Message(&pad(&content)), false)
            .await
    }

    /// Tells our other devices which messages we read here.
    pub async fn send_read_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        read: &[(String, u64)],
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                read: read
                    .iter()
                    .map(|(author, timestamp)| proto::sync_message::Read {
                        sender_aci: Some(author.clone()),
                        timestamp: Some(*timestamp),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices which voice messages we played here.
    pub async fn send_viewed_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        viewed: &[(String, u64)],
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                viewed: viewed
                    .iter()
                    .map(|(author, timestamp)| proto::sync_message::Viewed {
                        sender_aci: Some(author.clone()),
                        timestamp: Some(*timestamp),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices we opened a view-once photo or video, so
    /// they erase it too.
    pub async fn send_view_once_open_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        author: &str,
        timestamp: u64,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::ViewOnceOpen(
                    proto::sync_message::ViewOnceOpen {
                        sender_aci: Some(author.to_owned()),
                        timestamp: Some(timestamp),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices how a call went here, for their call
    /// history; mirrors Signal-Desktop's `updateRemoteCallHistory`.
    pub async fn send_call_event_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        event: proto::sync_message::CallEvent,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::CallEvent(event)),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices about a call link we made, like
    /// Signal-Desktop's `sendCallLinkUpdateSync`.
    pub async fn send_call_link_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        root_key: Vec<u8>,
        admin_key: Option<Vec<u8>>,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::CallLinkUpdate(
                    proto::sync_message::CallLinkUpdate {
                        root_key: Some(root_key),
                        admin_passkey: admin_key,
                        r#type: Some(proto::sync_message::call_link_update::Type::Update.into()),
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices we cleared the call history up to
    /// `before`, like Signal-Desktop's `clearCallHistoryDataAndSync`.
    pub async fn send_call_log_clear(
        &self,
        chat: &AuthenticatedChatConnection,
        before: u64,
    ) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::CallLogEvent(
                    proto::sync_message::CallLogEvent {
                        r#type: Some(proto::sync_message::call_log_event::Type::Clear.into()),
                        timestamp: Some(before),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Tells our other devices that we verified, or unverified, a
    /// contact's key. A null message of the same size goes to the contact
    /// first, so the server can't tell, like Signal-Desktop's
    /// `syncVerification`.
    pub async fn send_verified_sync(
        &self,
        chat: &AuthenticatedChatConnection,
        contact: ServiceId,
        identity_key: &[u8],
        state: proto::verified::State,
    ) -> Result<()> {
        let mut padding = vec![0; rand::rng().random_range(1..=512)];
        rand::rng().fill(padding.as_mut_slice());
        let null_message = proto::NullMessage {
            padding: Some(padding),
        };
        let content = proto::Content {
            content: Some(proto::content::Content::NullMessage(null_message.clone())),
            ..Default::default()
        };
        self.send_to(chat, contact, now_millis(), Payload::Message(&pad(&content)), false)
            .await?;
        let sync = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::Verified(proto::Verified {
                    destination_aci: Some(contact.service_id_string()),
                    identity_key: Some(identity_key.to_vec()),
                    state: Some(state.into()),
                    null_message: Some(null_message.encode_to_vec()),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&sync)),
            false,
        )
        .await
    }

    /// Tells our other devices how we answered a chat: blocking,
    /// unblocking (accepting) or reporting it, like Signal-Desktop's
    /// `syncMessageRequestResponse`.
    pub async fn send_message_request_response(
        &self,
        chat: &AuthenticatedChatConnection,
        thread: Thread,
        response: proto::sync_message::message_request_response::Type,
    ) -> Result<()> {
        let (thread_aci, thread_aci_binary, group_id) = match thread {
            Thread::Person(person) => (
                Some(person.service_id_string()),
                Some(person.service_id_binary()),
                None,
            ),
            Thread::Group(group_id) => (None, None, Some(group_id)),
        };
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::MessageRequestResponse(
                    proto::sync_message::MessageRequestResponse {
                        thread_aci,
                        thread_aci_binary,
                        group_id,
                        r#type: Some(response.into()),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    /// Asks our phone for its contact list.
    pub async fn send_contacts_request(&self, chat: &AuthenticatedChatConnection) -> Result<()> {
        let content = proto::Content {
            content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
                content: Some(proto::sync_message::Content::Request(
                    proto::sync_message::Request {
                        r#type: Some(proto::sync_message::request::Type::Contacts.into()),
                    },
                )),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.send_to(
            chat,
            self.aci.into(),
            now_millis(),
            Payload::SyncToOurDevices(&pad(&content)),
            false,
        )
        .await
    }

    async fn send_to(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
        timestamp: u64,
        payload: Payload<'_>,
        urgent: bool,
    ) -> Result<()> {
        // Typing doesn't matter if it fails; data messages go again from
        // the send log when asked to.
        let (plaintext, sync, online, group_id, mut token, hint) = match payload {
            Payload::Message(plaintext) => {
                (plaintext, false, false, None, None, ContentHint::Default)
            }
            Payload::Data(plaintext) => {
                (plaintext, false, false, None, None, ContentHint::Resendable)
            }
            Payload::Group {
                plaintext,
                group_id,
                token,
                online,
                hint,
            } => (plaintext, false, online, Some(group_id), token, hint),
            Payload::SyncToOurDevices(plaintext) => {
                (plaintext, true, false, None, None, ContentHint::Default)
            }
            Payload::Online(plaintext) => {
                (plaintext, false, true, None, None, ContentHint::Implicit)
            }
        };
        // Never to our own devices, like Signal-Desktop's getSendOptions.
        let mut sealed = if sync || destination == ServiceId::from(self.aci) {
            None
        } else {
            Some(self.store.sealed_sender(&destination.service_id_string())?)
        };
        let name = destination.service_id_string();
        for _ in 0..MAX_ATTEMPTS {
            let mut devices = self.store.session_devices(IdentityKind::Aci, &name)?;
            if sync {
                devices.retain(|&device| device != u32::from(self.device_id));
            }
            if devices.is_empty() {
                self.fetch_sessions(chat, destination, None).await?;
                devices = self.store.session_devices(IdentityKind::Aci, &name)?;
                if sync {
                    devices.retain(|&device| device != u32::from(self.device_id));
                    if devices.is_empty() {
                        return Ok(());
                    }
                }
                if devices.is_empty() {
                    return Err(SendError::Unregistered);
                }
            }

            let encrypted = self.encrypt(&name, &devices, plaintext).await?;
            let messages: Vec<_> = encrypted
                .iter()
                .map(|(device_id, registration_id, contents)| SingleOutboundUnsealedMessage {
                    device_id: *device_id,
                    registration_id: *registration_id,
                    contents,
                })
                .collect();
            // Without their access key, a group's members get it sealed
            // with the group's endorsement for them, like Signal-Desktop's
            // getSendOptionsForRecipients.
            let by_token = sealed.as_ref().is_some_and(|(state, profile_key)| {
                profile_key.is_none() || *state == SealedSender::Disabled
            }) && token.is_some();
            let authorization = if by_token {
                token.clone().map(UserBasedAuthorization::Group)
            } else {
                sealed
                    .as_ref()
                    .and_then(|(state, profile_key)| state.authorization(profile_key.as_deref()))
            };
            if let Some(authorization) = authorization {
                let sent = self
                    .send_sealed(
                        chat,
                        destination,
                        timestamp,
                        encrypted,
                        authorization,
                        (hint, group_id),
                        online,
                        urgent,
                    )
                    .await;
                match sent {
                    Ok(()) => return Ok(()),
                    Err(SealedFailure::Unauthorized) if by_token => {
                        log::info!("group send token turned down, sending it unsealed");
                        token = None;
                        sealed = None;
                    }
                    Err(SealedFailure::Unauthorized) => {
                        log::info!("sealed message turned down, sending it unsealed");
                        self.store.set_sealed_sender(&name, SealedSender::Disabled)?;
                        sealed = None;
                    }
                    Err(SealedFailure::Disconnected) => {
                        self.unauthenticated.lock().await.take();
                    }
                    Err(SealedFailure::Mismatch(mismatch)) => {
                        self.handle_mismatch(chat, destination, mismatch).await?;
                    }
                    Err(SealedFailure::Other(error)) => return Err(error),
                }
                continue;
            }
            let timestamp = Timestamp::from_epoch_millis(timestamp);
            let mismatch = if sync {
                match chat
                    .as_typed(|chat| chat.send_sync_message(timestamp, &messages, urgent))
                    .await
                {
                    Ok(()) => return Ok(()),
                    Err(RequestError::Other(mismatch)) => mismatch,
                    Err(error) => return Err(SendError::Server(format!("{error:?}"))),
                }
            } else {
                match chat
                    .as_typed(|chat| {
                        chat.send_message(destination, timestamp, &messages, online, urgent)
                    })
                    .await
                {
                    Ok(()) => return Ok(()),
                    Err(RequestError::Other(UnsealedSendFailure::ServiceIdNotFound)) => {
                        return Err(SendError::Unregistered);
                    }
                    Err(RequestError::Other(UnsealedSendFailure::MismatchedDevices(mismatch))) => {
                        mismatch
                    }
                    Err(error) => return Err(SendError::Server(error.to_string())),
                }
            };
            self.handle_mismatch(chat, destination, mismatch).await?;
        }
        Err(SendError::TooManyRetries)
    }

    /// Sends a message sealed, each device's encrypted message wrapped
    /// with our sender certificate. Without a certificate it goes
    /// unsealed, like Signal-Desktop's sendMessageProtoAndWait.
    #[allow(clippy::too_many_arguments)]
    async fn send_sealed(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
        timestamp: u64,
        encrypted: Vec<(DeviceId, u32, CiphertextMessage)>,
        authorization: UserBasedAuthorization,
        (hint, group_id): (ContentHint, Option<&[u8]>),
        online: bool,
        urgent: bool,
    ) -> std::result::Result<(), SealedFailure> {
        let with_number = self
            .store
            .item::<bool>(crate::storage::SHARE_PHONE_NUMBER_ITEM)
            .ok()
            .flatten()
            .unwrap_or_default();
        let certificate =
            match crate::sealed_sender::certificate(&self.store, chat, with_number).await {
                Ok(certificate) => certificate,
                Err(error) => {
                    log::warn!("no sender certificate: {error}");
                    return Err(SealedFailure::Unauthorized);
                }
            };
        let sealed = self
            .seal(
                &destination.service_id_string(),
                encrypted,
                certificate,
                hint,
                group_id.map(<[u8]>::to_vec),
            )
            .await?;
        let connection = self.unauthenticated().await?;
        let messages = sealed
            .iter()
            .map(|(device_id, registration_id, contents)| SingleOutboundSealedSenderMessage {
                device_id: *device_id,
                registration_id: *registration_id,
                contents: contents.as_slice().into(),
            })
            .collect();
        let sent = connection
            .as_typed(|chat| {
                chat.send_message(
                    destination,
                    Timestamp::from_epoch_millis(timestamp),
                    messages,
                    UserBasedSendAuthorization::User(authorization),
                    online,
                    urgent,
                )
            })
            .await;
        match sent {
            Ok(()) => Ok(()),
            Err(RequestError::Other(SealedSendFailure::Unauthorized)) => {
                Err(SealedFailure::Unauthorized)
            }
            Err(RequestError::Other(SealedSendFailure::ServiceIdNotFound)) => {
                Err(SendError::Unregistered.into())
            }
            Err(RequestError::Other(SealedSendFailure::MismatchedDevices(mismatch))) => {
                Err(SealedFailure::Mismatch(mismatch))
            }
            Err(RequestError::Disconnected(_) | RequestError::Timeout) => {
                Err(SealedFailure::Disconnected)
            }
            Err(error) => Err(SendError::Server(error.to_string()).into()),
        }
    }

    /// Wraps each device's encrypted message with our sender certificate,
    /// so only the device learns who it's from.
    async fn seal(
        &self,
        name: &str,
        encrypted: Vec<(DeviceId, u32, CiphertextMessage)>,
        certificate: SenderCertificate,
        hint: ContentHint,
        group_id: Option<Vec<u8>>,
    ) -> Result<Vec<(DeviceId, u32, Vec<u8>)>> {
        let protocol = self.protocol.clone();
        let store = self.store.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(async {
                let mut result = Vec::with_capacity(encrypted.len());
                for (device, registration_id, message) in encrypted {
                    let content = UnidentifiedSenderMessageContent::new(
                        message.message_type(),
                        certificate.clone(),
                        message.serialize().to_vec(),
                        hint,
                        group_id.clone(),
                    )?;
                    let address = ProtocolAddress::new(name.clone(), device);
                    let sealed = sealed_sender_encrypt_from_usmc(
                        &address,
                        &content,
                        &protocol,
                        &mut rand::rng(),
                    )
                    .await?;
                    result.push((device, registration_id, sealed));
                }
                Ok(result)
            })
        })
        .await
        .expect("sealing does not panic")
    }

    /// The unauthenticated connection, for sealed requests like profiles.
    pub async fn unauthenticated_chat(&self) -> Option<Arc<UnauthenticatedChatConnection>> {
        self.unauthenticated().await.ok()
    }

    /// Makes a new unauthenticated connection next time, as this one
    /// broke.
    pub async fn reset_unauthenticated(&self) {
        self.unauthenticated.lock().await.take();
    }

    /// Keeps the identity key someone's profile has, like Signal-Desktop's
    /// `updateIdentityKey` (`ts/services/profiles.preload.ts`): a new key
    /// replaces theirs, with the usual notice, and the session with their
    /// first device is archived.
    pub async fn update_identity(&self, aci: Aci, identity: IdentityKey) -> Result<()> {
        let mut protocol = self.protocol.clone();
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(async {
                use libsignal_protocol::{IdentityChange, IdentityKeyStore as _};
                let address =
                    ProtocolAddress::new(aci.service_id_string(), DeviceId::try_from(1u32).expect("valid"));
                let change = protocol.save_identity(&address, &identity).await?;
                if change == IdentityChange::ReplacedExisting
                    && let Some(mut session) = protocol.load_session(&address).await?
                {
                    session.archive_current_state()?;
                    protocol.store_session(&address, &session).await?;
                }
                Ok(())
            })
        })
        .await
        .expect("saving an identity does not panic")
    }

    /// The connection sealed messages go over.
    async fn unauthenticated(
        &self,
    ) -> std::result::Result<Arc<UnauthenticatedChatConnection>, SealedFailure> {
        let mut connection = self.unauthenticated.lock().await;
        if let Some(connection) = &*connection {
            return Ok(connection.clone());
        }
        let made = self
            .network
            .unauthenticated()
            .await
            .map_err(|error| SendError::Server(error.to_string()))?;
        Ok(connection.insert(Arc::new(made)).clone())
    }

    async fn handle_mismatch(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
        mismatch: MismatchedDeviceError,
    ) -> Result<()> {
        let name = destination.service_id_string();
        let stale: Vec<u32> = mismatch
            .extra_devices
            .iter()
            .chain(&mismatch.stale_devices)
            .map(|&device| device.into())
            .collect();
        self.store.delete_sessions(IdentityKind::Aci, &name, &stale)?;
        for device in mismatch.missing_devices.into_iter().chain(mismatch.stale_devices) {
            self.fetch_sessions(chat, destination, Some(device)).await?;
        }
        Ok(())
    }

    /// Fetches pre-keys for one or all devices and starts sessions with them.
    async fn fetch_sessions(
        &self,
        chat: &AuthenticatedChatConnection,
        destination: ServiceId,
        device: Option<DeviceId>,
    ) -> Result<()> {
        let path = format!(
            "/v2/keys/{}/{}",
            destination.service_id_string(),
            device.map_or("*".to_owned(), |device| u32::from(device).to_string()),
        );
        let request = Request {
            method: Method::GET,
            path: path.parse().expect("valid path"),
            headers: HeaderMap::new(),
            body: None,
        };
        let response = chat
            .send(request, REQUEST_TIMEOUT)
            .await
            .map_err(|error| SendError::Server(error.to_string()))?;
        if response.status == http::StatusCode::NOT_FOUND {
            return Err(SendError::Unregistered);
        }
        if !response.status.is_success() {
            return Err(SendError::Server(format!("keys: {}", response.status)));
        }
        let keys: ServerKeys = serde_json::from_slice(response.body.as_deref().unwrap_or_default())
            .map_err(|error| SendError::Server(error.to_string()))?;
        let bundles = parse_bundles(keys)?;

        let mut protocol = self.protocol.clone();
        let local = self.local_address();
        let name = destination.service_id_string();
        let own_device = self.device_id;
        let is_us = destination == ServiceId::from(self.aci);
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(async {
                for bundle in bundles {
                    let device = bundle.device_id()?;
                    if is_us && device == own_device {
                        continue;
                    }
                    let address = ProtocolAddress::new(name.clone(), device);
                    process_prekey_bundle(
                        &address,
                        &local,
                        &mut protocol.clone(),
                        &mut protocol,
                        &bundle,
                        SystemTime::now(),
                        &mut rand::rng(),
                    )
                    .await?;
                }
                Ok(())
            })
        })
        .await
        .expect("session setup does not panic")
    }

    async fn encrypt(
        &self,
        name: &str,
        devices: &[u32],
        plaintext: &[u8],
    ) -> Result<Vec<(DeviceId, u32, CiphertextMessage)>> {
        let mut protocol = self.protocol.clone();
        let local = self.local_address();
        let name = name.to_owned();
        let devices = devices.to_vec();
        let plaintext = plaintext.to_vec();
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = store.protocol_lock();
            futures::executor::block_on(async {
                let mut result = Vec::with_capacity(devices.len());
                for device in devices {
                    let device = DeviceId::try_from(device).map_err(|_| SendError::BadRecipient)?;
                    let address = ProtocolAddress::new(name.clone(), device);
                    let registration_id = protocol
                        .load_session(&address)
                        .await?
                        .ok_or(SendError::BadRecipient)?
                        .remote_registration_id()?;
                    let message = message_encrypt(
                        &plaintext,
                        &address,
                        &local,
                        &mut protocol.clone(),
                        &mut protocol,
                        SystemTime::now(),
                        &mut rand::rng(),
                    )
                    .await?;
                    result.push((device, registration_id, message));
                }
                Ok(result)
            })
        })
        .await
        .expect("encryption does not panic")
    }

    pub fn finish(&self, message: &Message, status: MessageStatus) -> Result<Message> {
        self.store.set_message_status(message.id, status)?;
        Ok(Message {
            status,
            ..message.clone()
        })
    }
}

/// A message as sync messages name it: by author and sent time.
fn addressable(author: &str, sent_at: u64) -> proto::AddressableMessage {
    proto::AddressableMessage {
        author: Some(proto::addressable_message::Author::AuthorServiceId(
            author.to_owned(),
        )),
        sent_timestamp: Some(sent_at),
    }
}

#[cfg(test)]
mod tests {
    use libsignal_protocol::{
        GenericSignedPreKey as _, IdentityKeyPair, InMemSignalProtocolStore, KeyPair,
        KyberPreKeyStore as _, PreKeySignalMessage, ServerCertificate, SignedPreKeyStore as _,
        message_decrypt_prekey, sealed_sender_decrypt_to_usmc,
    };

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    use super::*;
    use crate::account;

    fn unpadded(bytes: &[u8]) -> String {
        BASE64.encode(bytes).trim_end_matches('=').to_owned()
    }

    #[test]
    fn encrypts_for_bundle_from_server_json() {
        let runtime = tokio::runtime::Runtime::new().unwrap();

        let bob_identity = IdentityKeyPair::generate(&mut rand::rng());
        let bob_aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
        let mut bob = InMemSignalProtocolStore::new(bob_identity, 77).unwrap();
        let signed = account::generate_signed_prekey(&bob_identity).unwrap();
        let kyber = account::generate_last_resort_kyber_prekey(&bob_identity).unwrap();
        futures::executor::block_on(async {
            bob.save_signed_pre_key(signed.id().unwrap(), &signed).await.unwrap();
            bob.save_kyber_pre_key(kyber.id().unwrap(), &kyber).await.unwrap();
        });
        let json = serde_json::json!({
            "identityKey": unpadded(&bob_identity.identity_key().serialize()),
            "devices": [{
                "deviceId": 3,
                "registrationId": 77,
                "signedPreKey": {
                    "keyId": u32::from(signed.id().unwrap()),
                    "publicKey": unpadded(&signed.public_key().unwrap().serialize()),
                    "signature": unpadded(&signed.signature().unwrap()),
                },
                "pqPreKey": {
                    "keyId": u32::from(kyber.id().unwrap()),
                    "publicKey": unpadded(&kyber.public_key().unwrap().serialize()),
                    "signature": unpadded(&kyber.signature().unwrap()),
                },
            }],
        });
        let bundles = parse_bundles(serde_json::from_value(json).unwrap()).unwrap();
        assert_eq!(bundles.len(), 1);

        let store = Arc::new(Store::open_in_memory().unwrap());
        let our_identity = IdentityKeyPair::generate(&mut rand::rng());
        let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, our_identity, 1234);
        let mut account = crate::account::tests::sample(&our_identity);
        account.device_id = 2;
        let outgoing = Outgoing::new(
            store.clone(),
            protocol.clone(),
            &account,
            Arc::new(Network::new()),
        );
        let bob_address = ProtocolAddress::new(
            bob_aci.service_id_string(),
            DeviceId::try_from(3u32).unwrap(),
        );
        futures::executor::block_on(process_prekey_bundle(
            &bob_address,
            &outgoing.local_address(),
            &mut protocol.clone(),
            &mut protocol.clone(),
            &bundles[0],
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .unwrap();
        assert_eq!(
            store.session_devices(IdentityKind::Aci, &bob_aci.service_id_string()).unwrap(),
            [3]
        );

        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some("hi bob".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let padded = pad(&content);
        assert_eq!(padded.len() % PADDING_BLOCK, 0);
        let encrypted = runtime
            .block_on(outgoing.encrypt(&bob_aci.service_id_string(), &[3], &padded))
            .unwrap();
        let (device, registration_id, message) = &encrypted[0];
        assert_eq!((u32::from(*device), *registration_id), (3, 77));
        let CiphertextMessage::PreKeySignalMessage(message) = message else {
            panic!("first message starts the session");
        };

        let decrypted = futures::executor::block_on(message_decrypt_prekey(
            &PreKeySignalMessage::try_from(message.serialized()).unwrap(),
            &outgoing.local_address(),
            &bob_address,
            &mut bob.session_store,
            &mut bob.identity_store,
            &mut bob.pre_key_store,
            &bob.signed_pre_key_store,
            &mut bob.kyber_pre_key_store,
            &mut rand::rng(),
        ))
        .unwrap();
        let unpadded = &decrypted[..decrypted.iter().rposition(|&byte| byte == 0x80).unwrap()];
        assert_eq!(proto::Content::decode(unpadded).unwrap(), content);

        // Sealed, only Bob's device learns who it's from.
        let trust_root = KeyPair::generate(&mut rand::rng());
        let server_key = KeyPair::generate(&mut rand::rng());
        let server_certificate = ServerCertificate::new(
            1,
            server_key.public_key,
            &trust_root.private_key,
            &mut rand::rng(),
        )
        .unwrap();
        let certificate = SenderCertificate::new(
            account.aci.clone(),
            None,
            *our_identity.public_key(),
            DeviceId::try_from(2u32).unwrap(),
            Timestamp::from_epoch_millis(u64::MAX / 2),
            server_certificate,
            &server_key.private_key,
            &mut rand::rng(),
        )
        .unwrap();
        let bob_name = bob_aci.service_id_string();
        let encrypted = runtime.block_on(outgoing.encrypt(&bob_name, &[3], &padded)).unwrap();
        let sealed = runtime
            .block_on(outgoing.seal(
                &bob_name,
                encrypted,
                certificate,
                ContentHint::Implicit,
                Some(vec![9; 32]),
            ))
            .unwrap();
        let usmc = futures::executor::block_on(sealed_sender_decrypt_to_usmc(
            &sealed[0].2,
            &bob.identity_store,
        ))
        .unwrap();
        let sender = usmc.sender().unwrap();
        assert_eq!(sender.sender_uuid().unwrap(), account.aci);
        assert!(
            sender
                .validate(&trust_root.public_key, Timestamp::from_epoch_millis(now_millis()))
                .unwrap()
        );
        assert_eq!(usmc.content_hint().unwrap(), ContentHint::Implicit);
        assert_eq!(usmc.group_id().unwrap(), Some(&[9; 32][..]));
    }

    #[test]
    fn sender_key_messages_reach_each_member() {
        use libsignal_protocol::{
            SealedSenderV2SentMessage, group_decrypt, process_sender_key_distribution_message,
        };

        let store = Arc::new(Store::open_in_memory().unwrap());
        let our_identity = IdentityKeyPair::generate(&mut rand::rng());
        let protocol = ProtocolStore::new(store.clone(), IdentityKind::Aci, our_identity, 1234);
        let our_aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
        let local = ProtocolAddress::new(our_aci.service_id_string(), DeviceId::try_from(2u32).unwrap());

        // Bob and Carol, each with a session from us.
        let mut members = Vec::new();
        for registration_id in [77, 88] {
            let identity = IdentityKeyPair::generate(&mut rand::rng());
            let aci = Aci::from(uuid::Uuid::from_bytes(rand::random()));
            let store = InMemSignalProtocolStore::new(identity, registration_id).unwrap();
            let signed = account::generate_signed_prekey(&identity).unwrap();
            let kyber = account::generate_last_resort_kyber_prekey(&identity).unwrap();
            let address = ProtocolAddress::new(aci.service_id_string(), DeviceId::try_from(1u32).unwrap());
            let bundle = PreKeyBundle::new(
                registration_id,
                DeviceId::try_from(1u32).unwrap(),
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
                &address,
                &local,
                &mut protocol.clone(),
                &mut protocol.clone(),
                &bundle,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .unwrap();
            members.push((aci, address, store));
        }

        // They get our key first.
        let distribution_id = uuid::Uuid::from_bytes([5; 16]);
        let distribution = futures::executor::block_on(create_sender_key_distribution_message(
            &local,
            distribution_id,
            &mut protocol.clone(),
            &mut rand::rng(),
        ))
        .unwrap();
        for (_, _, store) in &mut members {
            futures::executor::block_on(process_sender_key_distribution_message(
                &local,
                &distribution,
                &mut store.sender_key_store,
            ))
            .unwrap();
        }

        let trust_root = KeyPair::generate(&mut rand::rng());
        let server_key = KeyPair::generate(&mut rand::rng());
        let server_certificate =
            ServerCertificate::new(1, server_key.public_key, &trust_root.private_key, &mut rand::rng())
                .unwrap();
        let certificate = SenderCertificate::new(
            our_aci.service_id_string(),
            None,
            *our_identity.public_key(),
            DeviceId::try_from(2u32).unwrap(),
            Timestamp::from_epoch_millis(u64::MAX / 2),
            server_certificate,
            &server_key.private_key,
            &mut rand::rng(),
        )
        .unwrap();
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some("hi all".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let padded = pad(&content);
        let devices = members
            .iter()
            .zip([77, 88])
            .map(|((aci, _, _), registration_id)| (aci.service_id_string(), 1, registration_id))
            .collect();
        let payload = futures::executor::block_on(seal_for_sender_key(
            &protocol,
            &local,
            distribution_id,
            devices,
            &padded,
            SealedHeader {
                certificate,
                hint: ContentHint::Default,
                group_id: vec![9; 32],
            },
        ))
        .unwrap();

        // The server hands each member their part.
        let sent = SealedSenderV2SentMessage::parse(&payload).unwrap();
        assert_eq!(sent.recipients.len(), 2);
        for (aci, _, store) in &mut members {
            let recipient = &sent.recipients[&ServiceId::from(*aci)];
            let received = sent.received_message_parts_for_recipient(recipient).as_ref().concat();
            let usmc = futures::executor::block_on(sealed_sender_decrypt_to_usmc(
                &received,
                &store.identity_store,
            ))
            .unwrap();
            assert_eq!(usmc.msg_type().unwrap(), CiphertextMessageType::SenderKey);
            assert_eq!(usmc.group_id().unwrap(), Some(&[9; 32][..]));
            let plaintext = futures::executor::block_on(group_decrypt(
                usmc.contents().unwrap(),
                &mut store.sender_key_store,
                &local,
            ))
            .unwrap();
            assert_eq!(plaintext, padded);
        }
    }
}
