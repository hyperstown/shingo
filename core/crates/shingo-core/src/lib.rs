//! Shingo's Signal service layer. Everything that talks to the Signal
//! servers or touches account state lives here; the UI only sends
//! [`Command`]s and receives [`Event`]s.

mod account;
mod attachments;
mod backup_import;
mod call_history;
mod call_links;
mod calls;
mod connection;
mod contacts;
#[cfg(feature = "dev")]
pub mod dev;
mod crypto;
mod database_key;
mod disappearing;
mod encoding;
mod export;
mod fake_backlog;
mod group_send;
mod groups;
mod https;
mod info;
mod keys;
mod link_previews;
pub mod local_files;
mod long_text;
mod messages;
mod net;
mod outgoing;
mod profiles;
mod pins;
mod polls;
mod proto;
mod protocol_store;
mod provisioning;
mod receiver;
mod safety;
mod sealed_sender;
mod send_log;
mod shared_contacts;
mod sqlcipher;
mod storage;
mod store;
mod text;
mod transfer;
mod unprocessed;
mod unsupported;
mod view_once;
mod voice;

use text::BodyRange;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_core::{Aci, ServiceId};
use serde_bytes::ByteBuf;
use libsignal_protocol::IdentityKeyPair;
use prost::Message as _;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::account::Account;
use crate::connection::ConnectionState;
use crate::link_previews::{NewLinkPreview, SignalLink};
use crate::messages::{AttachmentKind, AttachmentState, Conversation, Message, NewAttachment};
use crate::net::Network;
use crate::outgoing::{Destination, Outbound, Outgoing, SendError, Thread};
use crate::proto::receipt_message::Type as ReceiptType;
use crate::protocol_store::ProtocolStore;
use crate::receiver::Receiver;
use crate::store::{IdentityKind, Store};

pub trait Waker: Send + Sync {
    fn wake(&self);
}

/// What a group link shows before joining, Signal-Desktop's join prompt.
#[derive(Debug, Serialize)]
pub struct GroupLinkInfo {
    pub conversation_id: String,
    pub title: String,
    pub description: Option<String>,
    pub member_count: u32,
    /// An admin has to let us in.
    pub approval: bool,
    /// We asked to join already.
    pub requested: bool,
    /// We're in it already.
    pub member: bool,
    /// The avatar's file under tmp/.
    pub avatar: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRequestAnswer {
    Accept,
    Block,
    Delete,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    StartLinking {
        device_name: String,
    },
    CancelLinking,
    /// Tries the message transfer again after it failed.
    RetryTransfer,
    /// Blocks someone, or unblocks them.
    SetBlocked {
        conversation_id: String,
        blocked: bool,
    },
    /// Our nickname for someone and note about them; empty clears them.
    SetNickname {
        conversation_id: String,
        given: String,
        family: String,
        note: String,
    },
    /// Sends a 1:1 call's signaling from the calls library to `peer`, to
    /// `device` only if given; `call_signal_sent` tells how it went.
    SendCallSignal {
        peer: String,
        call_id: i64,
        device: Option<u32>,
        signal: calls::Signal,
    },
    /// Something happened to a call here, for its history; how long it
    /// went on, in milliseconds, once it ended.
    RecordCall {
        peer_id: String,
        call_id: i64,
        mode: call_history::CallMode,
        kind: call_history::CallType,
        direction: call_history::Direction,
        event: call_history::CallEvent,
        duration: Option<u64>,
        /// Who called; for 1:1 calls it follows from the direction.
        #[serde(default)]
        ringer: Option<String>,
    },
    /// A group call's message from the calls library, as CallMessage.opaque:
    /// to `recipients` (16-byte ACIs), or to every other member of the
    /// group when there are none.
    SendCallOpaque {
        #[serde(default)]
        recipients: Vec<ByteBuf>,
        #[serde(default)]
        group_id: Option<ByteBuf>,
        data: ByteBuf,
        urgent: bool,
    },
    /// What a group's call needs from the groups server: the members and,
    /// if `proof`, the token. Answered with `group_call_auth`.
    GetGroupCallAuth {
        conversation_id: String,
        proof: bool,
    },
    /// Tells the group we joined its call, so their apps look who's in it.
    SendGroupCallUpdate {
        conversation_id: String,
        era_id: Option<String>,
    },
    /// What a call link's requests to the call server prove, answered
    /// with `call_link_auth`: that we may use call links or, if `create`,
    /// that we may make this one.
    GetCallLinkAuth {
        room_id: String,
        root_key: ByteBuf,
        #[serde(default)]
        create: bool,
    },
    /// Keeps a call link with what the call server says of it; `sync`
    /// tells our other devices about one we made.
    SaveCallLink {
        link: call_links::CallLink,
        #[serde(default)]
        sync: bool,
    },
    /// Forgets a call link here; the call server's is the UI's to delete.
    DeleteCallLink {
        room_id: String,
    },
    /// Answered with `call_links`.
    LoadCallLinks,
    /// The newest calls, answered with `calls`.
    LoadCalls,
    /// Deletes every call from the history, on our other devices too.
    ClearCallHistory,
    /// The TURN relays for a call, answered with `ice_servers`.
    GetIceServers {
        call_id: i64,
    },
    /// We're calling someone: they get our profile key and we share our
    /// profile with them from now on, like Signal-Desktop's
    /// ProfileKeyForCall.
    ShareProfileForCall {
        conversation_id: String,
    },
    /// Reports someone's latest messages as spam, blocking them too if
    /// `block`.
    ReportSpam {
        conversation_id: String,
        block: bool,
    },
    /// Stops the message transfer and unlinks, like Desktop's "Cancel
    /// linking".
    CancelTransfer,
    LoadConversations,
    LoadMessages {
        conversation_id: String,
        before_id: Option<i64>,
        limit: u32,
    },
    MarkRead {
        conversation_id: String,
    },
    /// `quote` is the message this one replies to.
    SendText {
        conversation_id: String,
        body: String,
        /// Formatting and mentions in `body`.
        #[serde(default)]
        ranges: Vec<BodyRange>,
        #[serde(default)]
        quote: Option<i64>,
        #[serde(default)]
        quote_thumbnail: Option<String>,
        /// The preview of a link in `body`, as `LinkPreview` brought it.
        #[serde(default)]
        preview: Option<OutgoingPreview>,
    },
    /// What the website of a link says about it, for the preview over the
    /// composer; answered with `LinkPreview`.
    FetchLinkPreview {
        url: String,
    },
    /// Files sent as one message, with `body` as the caption.
    SendFiles {
        conversation_id: String,
        body: String,
        #[serde(default)]
        ranges: Vec<BodyRange>,
        files: Vec<OutgoingFile>,
        #[serde(default)]
        quote: Option<i64>,
        #[serde(default)]
        quote_thumbnail: Option<String>,
        /// A photo or video to open once, without a caption or quote.
        #[serde(default)]
        view_once: bool,
    },
    /// A voice message: what the microphone recorded as 16-bit mono
    /// samples in a file under tmp/, which is taken away.
    SendVoice {
        conversation_id: String,
        path: String,
        sample_rate: u32,
        #[serde(default)]
        quote: Option<i64>,
        #[serde(default)]
        quote_thumbnail: Option<String>,
    },
    ForwardMessages {
        message_ids: Vec<i64>,
        conversation_ids: Vec<String>,
    },
    DownloadAttachment {
        attachment_id: i64,
    },
    /// Deletes for everyone where Signal allows it (our own recent
    /// messages), for this account's devices otherwise.
    DeleteMessages {
        message_ids: Vec<i64>,
        for_everyone: bool,
    },
    EditMessage {
        message_id: i64,
        body: String,
        #[serde(default)]
        ranges: Vec<BodyRange>,
        /// The preview the composer has; none takes the message's away.
        #[serde(default)]
        preview: Option<OutgoingPreview>,
    },
    /// Who got and read one of our messages, answered with `Receipts`.
    LoadReceipts {
        message_id: i64,
    },
    /// Our reaction to a message, replacing the one we had; `None` takes
    /// it back.
    React {
        message_id: i64,
        emoji: Option<String>,
    },
    /// What the chat info panel shows, answered with `Info`.
    LoadInfo {
        conversation_id: String,
    },
    /// Answered with `Media`.
    LoadMedia {
        conversation_id: String,
        kind: info::MediaKind,
    },
    /// No notifications until `until` (milliseconds), 0 to unmute. Only
    /// on this computer: the storage service is read only for us.
    SetMuted {
        conversation_id: String,
        until: u64,
    },
    /// Archives a chat or brings it back. Like muting, only on this
    /// computer.
    SetArchived {
        conversation_id: String,
        archived: bool,
    },
    /// Pins a chat after the pinned ones, or unpins it; on this computer.
    SetPinned {
        conversation_id: String,
        pinned: bool,
    },
    /// Marks a chat unread until it's opened; on this computer.
    SetMarkedUnread {
        conversation_id: String,
        marked_unread: bool,
    },
    /// The disappearing message timer of a 1:1 chat, 0 to turn it off.
    SetTimer {
        conversation_id: String,
        seconds: u32,
    },
    /// How we answer a message request.
    AnswerMessageRequest {
        conversation_id: String,
        answer: MessageRequestAnswer,
    },
    /// We started or stopped typing in a chat; the UI keeps the timing of
    /// Signal-Desktop's bumpTyping.
    SendTyping {
        conversation_id: String,
        started: bool,
    },
    /// Leaves a group, or declines being invited to it. The last admin
    /// makes `new_admin` one first.
    LeaveGroup {
        conversation_id: String,
        #[serde(default)]
        new_admin: Option<String>,
    },
    /// Adds people to a group, or invites the ones it can't add yet.
    AddGroupMembers {
        conversation_id: String,
        members: Vec<String>,
    },
    /// Removes a member, or takes back an invitation.
    RemoveGroupMember {
        conversation_id: String,
        member: String,
    },
    SetGroupAdmin {
        conversation_id: String,
        member: String,
        admin: bool,
    },
    /// Who may edit the group, add members and send messages: what's
    /// given changes to only admins or all members.
    SetGroupPermissions {
        conversation_id: String,
        #[serde(default)]
        edit_admins_only: Option<bool>,
        #[serde(default)]
        add_admins_only: Option<bool>,
        #[serde(default)]
        send_admins_only: Option<bool>,
    },
    /// Lets someone who asked through the group link in, or not.
    AnswerJoinRequest {
        conversation_id: String,
        member: String,
        approve: bool,
    },
    /// Turns the group link on or off, with or without the admins'
    /// approval; `reset` makes a new link.
    SetGroupLink {
        conversation_id: String,
        enabled: bool,
        approval: bool,
        #[serde(default)]
        reset: bool,
    },
    /// Answered with `GroupLink`.
    LoadGroupLink {
        url: String,
    },
    /// Joins through a group link, or asks to; answered with `GroupJoined`.
    JoinGroup {
        url: String,
    },
    /// Changes what's given of a group's name, description (empty removes
    /// it) and avatar: an image file the UI made under tmp/, or an empty
    /// path to remove it.
    UpdateGroup {
        conversation_id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        avatar: Option<String>,
    },
    /// Sends a poll, Signal-Desktop's `enqueuePollCreateForSend`.
    SendPoll {
        conversation_id: String,
        question: String,
        options: Vec<String>,
        allow_multiple: bool,
    },
    /// Our vote in a poll: the options we chose, none to take it back.
    VotePoll {
        message_id: i64,
        options: Vec<u32>,
    },
    /// Ends a poll of ours.
    EndPoll {
        message_id: i64,
    },
    /// "Message" on a shared contact: makes the chat with them that the
    /// UI opens, if there is none yet.
    MessageSharedContact {
        message_id: i64,
    },
    /// Answered with `PinnedMessages`.
    LoadPinnedMessages {
        conversation_id: String,
    },
    /// Pins a message for this many seconds, or for good without them.
    PinMessage {
        message_id: i64,
        duration: Option<u32>,
    },
    UnpinMessage {
        message_id: i64,
    },
    /// What the UI found out playing an attachment, kept so that it needn't
    /// again.
    SetAttachmentMedia {
        attachment_id: i64,
        #[serde(flatten)]
        media: messages::AttachmentMedia,
    },
    /// We played a voice message.
    MarkViewed {
        message_id: i64,
    },
    /// We opened a view-once photo or video, which is erased now.
    OpenViewOnce {
        message_id: i64,
    },
    /// Answered with `EditHistory`.
    LoadEditHistory {
        message_id: i64,
    },
    /// Answered with `SearchResults`. Searches every chat, or only
    /// `conversation_id`.
    SearchMessages {
        query: String,
        #[serde(default)]
        conversation_id: Option<String>,
    },
    /// Answered with `SafetyNumber`.
    LoadSafetyNumber {
        conversation_id: String,
    },
    SetVerified {
        conversation_id: String,
        verified: bool,
    },
    /// The user saw that safety numbers in the chat changed and sends
    /// anyway.
    ApproveSafetyNumbers {
        conversation_id: String,
    },
    /// Deletes every message of a chat, here and on our other devices.
    /// The chat stays in the list with `keep_in_list` (Telegram's "Clear
    /// history"), otherwise it leaves it (Signal's "Delete chat").
    DeleteConversation {
        conversation_id: String,
        keep_in_list: bool,
    },
    /// Writes a chat's history into a new folder in `directory`, like
    /// Telegram's "Export chat history", downloading the files it should
    /// have first. Answered with `ExportProgress`, then `ExportFinished`
    /// or `ExportFailed`.
    ExportChat {
        conversation_id: String,
        directory: String,
        options: export::Options,
    },
    /// Stops the export, which leaves nothing behind.
    CancelExport,
    /// Creates a group with us as its admin and `members` (ACIs), and
    /// tells them; answered with `GroupCreated`.
    /// `avatar` is an image file the UI made under tmp/.
    CreateGroup {
        title: String,
        members: Vec<String>,
        #[serde(default)]
        avatar: Option<String>,
    },
    /// Changes our name and About line, on every device: the profile on
    /// the server, then a nudge to our other devices to fetch it.
    SetProfile {
        given_name: String,
        #[serde(default)]
        family_name: Option<String>,
        #[serde(default)]
        about: Option<String>,
    },
    /// Our profile picture: `path` is an image file under tmp/, square
    /// and at most 512 pixels a side, which is removed after; none
    /// removes the picture.
    SetAvatar {
        #[serde(default)]
        path: Option<String>,
    },
}

/// What a message we send replies to, and the picture of it the UI made
/// under tmp/ for the quote: Signal-Desktop's 150 pixel square PNG.
struct QuoteRef {
    id: i64,
    thumbnail: Option<String>,
}

const QUOTE_THUMBNAIL_TYPE: &str = "image/png";
const QUOTE_THUMBNAIL_SIZE: u32 = 150;

impl QuoteRef {
    fn new(id: Option<i64>, thumbnail: Option<String>) -> Option<Self> {
        match id {
            Some(id) => Some(Self { id, thumbnail }),
            None => {
                if let Some(path) = thumbnail {
                    let _ = std::fs::remove_file(path);
                }
                None
            }
        }
    }

    /// The picture's bytes; the file goes.
    fn take_thumbnail(&self) -> Option<Vec<u8>> {
        let path = self.thumbnail.as_ref()?;
        let data = std::fs::read(path)
            .inspect_err(|error| log::warn!("can't read a quote's thumbnail: {error}"))
            .ok();
        let _ = std::fs::remove_file(path);
        data
    }
}

/// An attachment of a message we're about to send: what we keep of it,
/// and the data to upload unless it's on the CDN already.
struct Upload {
    attachment: NewAttachment,
    data: Option<Vec<u8>>,
}

/// A file the user picked, described by the UI, which can look inside
/// images.
#[derive(Debug, Deserialize)]
pub struct OutgoingFile {
    pub path: String,
    pub content_type: String,
    pub file_name: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// A link preview the UI shows over the composer, to send with the text.
#[derive(Debug, Deserialize)]
pub struct OutgoingPreview {
    pub url: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub date: Option<u64>,
    /// The picture, made ready to send under tmp/.
    #[serde(default)]
    pub image: Option<OutgoingFile>,
    /// In an edit: the message's own preview, sent again as it is.
    #[serde(default)]
    pub existing: bool,
}

/// A link preview on its way, with its picture.
struct PreviewUpload {
    preview: NewLinkPreview,
    image: Option<Upload>,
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

/// A group member as the call server knows them.
#[derive(Debug, Serialize)]
pub struct GroupCallMember {
    pub user_id: ByteBuf,
    pub member_id: ByteBuf,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Sent once at startup: whether we still have to link to a phone.
    NeedsLinking,
    /// A 1:1 call's signaling from `peer`, for the calls library. Identity
    /// keys are the 32 bytes without the type byte. Offers from people we
    /// haven't `accepted` are turned down rather than ringing.
    CallSignal {
        peer: String,
        call_id: i64,
        sender_device: u32,
        receiver_device: u32,
        age_secs: u64,
        signal: calls::Signal,
        #[serde(with = "serde_bytes")]
        sender_identity_key: Vec<u8>,
        #[serde(with = "serde_bytes")]
        receiver_identity_key: Vec<u8>,
        accepted: bool,
    },
    CallSignalSent {
        call_id: i64,
        sent: bool,
    },
    /// A group call's message for the calls library.
    CallOpaque {
        sender: ByteBuf,
        sender_device: u32,
        receiver_device: u32,
        age_secs: u64,
        data: ByteBuf,
        urgent: bool,
    },
    /// See `GetGroupCallAuth`; `proof` is missing when it wasn't asked
    /// for, as `with_proof` says, or couldn't be had.
    GroupCallAuth {
        conversation_id: String,
        group_id: ByteBuf,
        with_proof: bool,
        proof: Option<ByteBuf>,
        members: Vec<GroupCallMember>,
    },
    /// Someone joined a group's call.
    GroupCallUpdate {
        conversation_id: String,
        era_id: Option<String>,
    },
    /// Someone started or stopped typing in a chat. Like Signal-Desktop,
    /// it shows until a stop, their next message or 15 seconds without
    /// another start, for each of their devices.
    Typing {
        conversation_id: String,
        sender: String,
        device: u32,
        started: bool,
    },
    Calls {
        calls: Vec<call_history::CallRecord>,
    },
    /// See `GetCallLinkAuth`; `presentation` is missing when it couldn't
    /// be had. Creating a link takes its `public_params` too.
    CallLinkAuth {
        room_id: String,
        create: bool,
        presentation: Option<ByteBuf>,
        public_params: Option<ByteBuf>,
        endorsement_key: ByteBuf,
    },
    /// Every call link, newest first.
    CallLinks {
        links: Vec<call_links::CallLink>,
    },
    /// The relays for a call; empty if they couldn't be fetched, then the
    /// call can still go directly.
    IceServers {
        call_id: i64,
        servers: Vec<calls::IceServer>,
    },
    LinkUrl { url: String },
    LinkFailed { expired: bool, reason: String },
    /// The phone's message history is coming: waiting for the phone,
    /// downloading or processing it, with how much of how many bytes.
    TransferProgress {
        step: transfer::Step,
        current: u64,
        total: u64,
    },
    /// The transfer stopped. If it's `retriable` it can be tried again;
    /// otherwise only linking again helps.
    TransferFailed { retriable: bool, reason: String },
    Linked { account: AccountInfo },
    /// Our device was renamed on the phone.
    DeviceName { name: String },
    /// What `FetchLinkPreview` found; `preview` is missing when the link
    /// has none.
    LinkPreview {
        url: String,
        preview: Option<link_previews::Fetched>,
    },
    /// Our own name and avatar, from the cache first and then the server.
    SelfProfile {
        name: Option<String>,
        given_name: Option<String>,
        family_name: Option<String>,
        about: Option<String>,
        about_emoji: Option<String>,
        /// Our Signal username, like "signalapp.123".
        username: Option<String>,
        number: Option<String>,
        #[serde(with = "serde_bytes")]
        avatar: Option<Vec<u8>>,
    },
    /// The quick reactions as picked on the phone, as stored there: the UI
    /// fills slots that aren't an emoji with Signal's defaults.
    PreferredReactions { emoji: Vec<String> },
    ConnectionState { state: ConnectionState },
    Conversations { conversations: Vec<Conversation> },
    ConversationUpdated { conversation: Conversation },
    /// New messages so far while catching up on the server's queue.
    CatchingUp { messages: usize },
    /// Someone reacted to a message of ours, to notify about like
    /// Signal-Desktop's maybeNotify for reactions.
    Reacted {
        conversation_id: String,
        reactor: String,
        emoji: String,
        message: Message,
    },
    Messages {
        conversation_id: String,
        before_id: Option<i64>,
        messages: Vec<Message>,
    },
    MessageAdded { message: Message },
    MessageUpdated { message: Message },
    /// Deleted for us, gone without a trace.
    MessageRemoved { conversation_id: String, message_id: i64 },
    /// Many of a chat's messages are gone at once: load it again.
    ConversationCleared { conversation_id: String },
    Receipts { message_id: i64, receipts: Vec<messages::Receipt> },
    Info { info: info::ConversationInfo },
    SearchResults {
        query: String,
        conversation_id: Option<String>,
        results: Vec<messages::SearchResult>,
    },
    /// `None` until we have the contact's key.
    SafetyNumber {
        conversation_id: String,
        number: Option<safety::SafetyNumber>,
    },
    Media {
        conversation_id: String,
        kind: info::MediaKind,
        items: Vec<info::MediaItem>,
    },
    ExportProgress {
        conversation_id: String,
        step: ExportStep,
        done: u32,
        total: u32,
    },
    ExportFinished {
        conversation_id: String,
        /// The page or file to open.
        path: String,
        folder: String,
        files: u32,
        size: u64,
    },
    ExportFailed { conversation_id: String, reason: String },
    /// A group we created, to open.
    GroupCreated { conversation_id: String },
    /// What a group link leads to, or why it doesn't.
    GroupLink {
        url: String,
        group: Option<GroupLinkInfo>,
        /// "revoked", "banned", "ended" or "failed".
        error: Option<String>,
    },
    /// We joined a group through its link, or asked to.
    GroupJoined { conversation_id: String },
    /// An edited message's versions, the newest first.
    EditHistory {
        message_id: i64,
        revisions: Vec<messages::Revision>,
    },
    /// A chat's pinned messages, the newest pin first: when asked for,
    /// and when they change.
    PinnedMessages {
        conversation_id: String,
        pins: Vec<pins::PinnedMessage>,
    },
    SendFailed { message_id: i64, reason: String },
    /// Something the user asked for didn't work; shown as a toast.
    Error { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportStep {
    Downloading,
    Copying,
    Writing,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("tokio runtime: {0}")]
    Runtime(std::io::Error),
    #[error("data directory: {0}")]
    DataDir(std::io::Error),
    #[error("database: {0}")]
    Store(#[from] store::StoreError),
    #[error("{0}")]
    Key(#[from] database_key::KeyError),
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

/// Background work that incoming messages and connection events can ask
/// for. Each is handled by its own task while a session runs.
#[derive(Default)]
pub(crate) struct Wanted {
    /// Profiles of people we talk to, whose key changed.
    pub profiles: tokio::sync::Notify,
    /// Groups whose state is behind.
    pub groups: tokio::sync::Notify,
    /// The storage service manifest.
    pub storage: tokio::sync::Notify,
    /// Attachments queued for download.
    pub attachments: tokio::sync::Notify,
    /// A disappearing message's countdown started.
    pub expiry: tokio::sync::Notify,
    /// The phone sent its contact list, or we're online to ask for it.
    pub contacts: tokio::sync::Notify,
    /// We're online, so our keys on the server can be checked.
    pub keys: tokio::sync::Notify,
    /// Our profile changed on another device; `profiles` wakes for it.
    pub own_profile: std::sync::atomic::AtomicBool,
    /// Our device's name, which the phone can change.
    pub device_name: tokio::sync::Notify,
    /// Messages of ours someone's device couldn't decrypt, as (who, when
    /// sent), to send again.
    pub resends: Mutex<Vec<(String, u64)>>,
    pub resend: tokio::sync::Notify,
}

struct Shared {
    runtime: tokio::runtime::Handle,
    queue: EventQueue,
    network: Arc<Network>,
    store: Arc<Store>,
    account: Mutex<Option<Account>>,
    chat: tokio::sync::RwLock<Option<Arc<AuthenticatedChatConnection>>>,
    connection_state: Mutex<ConnectionState>,
    session: Mutex<Option<JoinHandle<()>>>,
    outgoing: Mutex<Option<Arc<Outgoing>>>,
    /// Sends go out one at a time, in the order the user wrote them.
    send_queue: tokio::sync::Mutex<()>,
    /// When each group was last fetched for its send endorsements, so a
    /// server that sends none isn't asked on every message.
    endorsements_fetched: Mutex<HashMap<String, u64>>,
    /// Set as Shingo quits, when cut off work isn't a failure.
    quitting: std::sync::atomic::AtomicBool,
    /// The running export's stop flag.
    export: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
    /// The message transfer after linking, and its stop flag.
    transfer: Mutex<Option<(JoinHandle<()>, Arc<std::sync::atomic::AtomicBool>)>>,
    wanted: Arc<Wanted>,
    relays: calls::RelayCache,
}

const SELF_PROFILE_ITEM: &str = "self_profile";
/// Profiles of people we talk to are refreshed this often, to pick up new
/// names and avatars.
const PROFILE_MAX_AGE: u64 = 24 * 60 * 60 * 1000;
/// Opening a chat refreshes its profile if it's older than this.
const PROFILE_OPEN_AGE: u64 = 60 * 60 * 1000;
/// Signal's limits for deleting a message for everyone and editing it,
/// from Signal-Desktop's `ts/util/getDeleteMaxAgeMs.dom.ts` and
/// `ts/util/canEditMessage.dom.ts`.
const DELETE_FOR_EVERYONE_MAX_AGE: u64 = 24 * 60 * 60 * 1000;
const EDIT_MAX_AGE: u64 = 24 * 60 * 60 * 1000;
const MAX_EDITS: u32 = 10;
/// How often what's kept only so long is swept while Shingo runs, like
/// Signal-Desktop's interval for its sent messages.
const SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// How many calls the list of calls shows.
const CALLS_LIMIT: u32 = 200;

/// How many of a chat's newest messages a chat delete names, from
/// Signal-Desktop's `destroyMessagesInner`.
const DELETE_SYNC_MESSAGES: u32 = 5;

/// How other devices refer to a conversation in sync messages.
fn conversation_identifier(conversation_id: &str) -> proto::ConversationIdentifier {
    use proto::conversation_identifier::Identifier;
    let identifier = match conversation_id
        .strip_prefix("group:")
        .and_then(encoding::decode_base64)
    {
        Some(group_id) => Identifier::ThreadGroupId(group_id),
        None => Identifier::ThreadServiceId(conversation_id.to_owned()),
    };
    proto::ConversationIdentifier {
        identifier: Some(identifier),
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

#[derive(Default, Serialize, Deserialize)]
struct SelfProfile {
    name: Option<String>,
    #[serde(default)]
    given_name: Option<String>,
    #[serde(default)]
    family_name: Option<String>,
    #[serde(default)]
    about: Option<String>,
    #[serde(default)]
    about_emoji: Option<String>,
}

impl Shared {
    fn self_profile_event(&self, account: &Account) -> Event {
        let profile: SelfProfile = self
            .store
            .item(SELF_PROFILE_ITEM)
            .ok()
            .flatten()
            .unwrap_or_default();
        Event::SelfProfile {
            name: profile.name,
            given_name: profile.given_name,
            family_name: profile.family_name,
            about: profile.about,
            about_emoji: profile.about_emoji,
            username: self.store.item(storage::USERNAME_ITEM).ok().flatten(),
            number: account.number.clone(),
            avatar: self.store.avatar_image(&account.aci),
        }
    }

    fn preferred_reactions_event(&self) -> Event {
        Event::PreferredReactions {
            emoji: self
                .store
                .item(storage::PREFERRED_REACTIONS_ITEM)
                .ok()
                .flatten()
                .unwrap_or_default(),
        }
    }

    /// Note to Self is always there to open, like Signal's.
    fn ensure_note_to_self(&self, account: &Account) {
        if let Err(error) = self
            .store
            .ensure_conversation(&account.aci, messages::ConversationKind::Direct)
        {
            log::error!("database error: {error}");
        }
    }

    /// Where a linked account goes: first through the messages the phone
    /// sends while linking, if it does, then into the session.
    fn linked(self: &Arc<Self>, account: Account) {
        self.store.set_local_aci(&account.aci);
        if let Some(pni) = &account.pni {
            self.store.set_local_pni(pni);
        }
        match transfer::Pending::load(&self.store) {
            Ok(Some(_)) => self.start_transfer(account),
            Ok(None) => self.enter(account),
            Err(error) => {
                log::error!("database error: {error}");
                self.enter(account);
            }
        }
    }

    fn enter(self: &Arc<Self>, account: Account) {
        self.ensure_note_to_self(&account);
        self.queue.push(Event::Linked {
            account: (&account).into(),
        });
        self.queue.push(self.self_profile_event(&account));
        self.queue.push(self.preferred_reactions_event());
        if std::env::var_os("SHINGO_OFFLINE").is_some() {
            log::warn!("SHINGO_OFFLINE is set, not connecting");
            // Development aid for screenshots: shown as connected.
            if std::env::var_os("SHINGO_FAKE_ONLINE").is_some() {
                self.set_connection_state(ConnectionState::Online);
            }
            if let Ok(spec) = std::env::var("SHINGO_FAKE_BACKLOG") {
                fake_backlog::start(self, account.clone(), &spec);
            }
            // Development aids: "chat:sender,chat:sender" start typing, or
            // react to our newest message there, once the chats are shown.
            let typing = std::env::var("SHINGO_FAKE_TYPING").unwrap_or_default();
            let reacting = std::env::var("SHINGO_FAKE_REACTION").unwrap_or_default();
            let shared = self.clone();
            self.runtime.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                for pair in typing.split(',') {
                    if let Some((conversation_id, sender)) = pair.rsplit_once(':') {
                        shared.queue.push(Event::Typing {
                            conversation_id: conversation_id.to_owned(),
                            sender: sender.to_owned(),
                            device: 1,
                            started: true,
                        });
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                for pair in reacting.split(',') {
                    if let Some((conversation_id, sender)) = pair.rsplit_once(':')
                        && let Err(error) = shared.fake_reaction(conversation_id, sender)
                    {
                        log::error!("fake reaction: {error}");
                    }
                }
            });
        } else {
            self.start_session(account);
        }
    }

    /// For `SHINGO_FAKE_REACTION`, with the events the receiver has.
    fn fake_reaction(&self, conversation_id: &str, sender: &str) -> Result<(), store::StoreError> {
        let ours = self
            .store
            .messages(conversation_id, None, 100)?
            .into_iter()
            .rfind(|message| message.outgoing && !message.service && !message.deleted);
        let Some(message) = ours else {
            return Ok(());
        };
        self.store.set_reaction(message.id, sender, Some("👍"), now_millis())?;
        self.push_message(message.id);
        self.push_conversation(conversation_id);
        self.queue.push(Event::Reacted {
            conversation_id: conversation_id.to_owned(),
            reactor: sender.to_owned(),
            emoji: "👍".to_owned(),
            message,
        });
        Ok(())
    }

    fn start_transfer(self: &Arc<Self>, account: Account) {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shared = self.clone();
        let task = self.runtime.spawn(shared.transfer(account, stop.clone()));
        if let Some((old, old_stop)) = self.transfer.lock().expect("not poisoned").replace((task, stop))
        {
            old_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            old.abort();
        }
    }

    async fn transfer(self: Arc<Self>, account: Account, stop: Arc<std::sync::atomic::AtomicBool>) {
        // A tenth of a percent at most, so that big downloads don't flood
        // the UI.
        let last = Mutex::new((None, 0u64));
        let queue = self.clone();
        let progress: transfer::Progress = Arc::new(move |step, current, total| {
            let permille = (current * 1000).checked_div(total).unwrap_or_default();
            let mut last = last.lock().expect("not poisoned");
            if *last != (Some(step), permille) {
                *last = (Some(step), permille);
                queue.queue.push(Event::TransferProgress {
                    step,
                    current,
                    total,
                });
            }
        });
        let result =
            transfer::run(&self.network, self.store.clone(), &account, progress, stop).await;
        match result {
            Ok(outcome) => {
                if let transfer::Outcome::Imported {
                    counts,
                    profile: Some(profile),
                } = outcome
                {
                    log::info!("transferred {} messages", counts.messages);
                    self.save_transferred_profile(profile);
                }
                if let Err(error) = transfer::discard(&self.store) {
                    log::error!("database error: {error}");
                }
                self.enter(account);
            }
            Err(transfer::TransferError::Canceled) => {}
            Err(error) => {
                log::error!("transferring messages failed: {error}");
                self.queue.push(Event::TransferFailed {
                    retriable: error.retriable(),
                    reason: error.to_string(),
                });
            }
        }
    }

    /// Our name and About from the phone, until we fetch our profile.
    fn save_transferred_profile(&self, profile: backup_import::OwnProfile) {
        let name = format!("{} {}", profile.given_name.trim(), profile.family_name.trim());
        let filled = |text: String| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let saved = self.store.put_item(
            SELF_PROFILE_ITEM,
            &SelfProfile {
                name: filled(name),
                given_name: filled(profile.given_name),
                family_name: filled(profile.family_name),
                about: filled(profile.about),
                about_emoji: filled(profile.about_emoji),
            },
        );
        if let Err(error) = saved {
            log::error!("failed to store our profile: {error}");
        }
    }

    fn retry_transfer(self: &Arc<Self>) {
        match Account::load(&self.store) {
            Ok(Some(account)) => self.linked(account),
            Ok(None) => self.queue.push(Event::NeedsLinking),
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// Stops the transfer, takes this device off the account and forgets
    /// everything, then starts linking over.
    fn cancel_transfer(self: &Arc<Self>) {
        if let Some((task, stop)) = self.transfer.lock().expect("not poisoned").take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            task.abort();
        }
        let shared = self.clone();
        self.runtime.spawn(async move {
            if std::env::var_os("SHINGO_OFFLINE").is_some() {
                log::warn!("SHINGO_OFFLINE is set, not unlinking");
            } else if let Ok(Some(account)) = Account::load(&shared.store)
                && let Err(error) = account::unlink(&shared.network, &account).await
            {
                log::warn!("failed to unlink: {error}");
            }
            let store = shared.store.clone();
            match tokio::task::spawn_blocking(move || transfer::forget(&store)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::error!("database error: {error}"),
                Err(error) => log::error!("forgetting the account failed: {error}"),
            }
            shared.queue.push(Event::NeedsLinking);
        });
    }

    fn account(&self) -> Option<Account> {
        self.account.lock().expect("not poisoned").clone()
    }

    /// Our account even before the session starts, or without one.
    fn linked_account(&self) -> Option<Account> {
        self.account()
            .or_else(|| Account::load(&self.store).ok().flatten())
    }

    fn push_conversation(&self, id: &str) {
        match self.store.conversation(id) {
            Ok(Some(conversation)) => self.queue.push(Event::ConversationUpdated { conversation }),
            Ok(None) => {}
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// Downloads a profile avatar if its CDN path changed. Returns whether
    /// the stored avatar changed.
    /// Downloads a profile avatar if its CDN path changed. Returns whether
    /// the stored avatar changed, or `None` when it didn't decrypt.
    async fn update_profile_avatar(
        &self,
        id: &str,
        remote: Option<&str>,
        profile_key: &[u8],
    ) -> Option<bool> {
        let cached = self.store.avatar_remote(id).ok().flatten();
        let result = match (remote, cached.as_deref()) {
            (Some(remote), Some(cached)) if remote == cached => return Some(false),
            (Some(remote), _) => match profiles::download_avatar(remote, profile_key).await {
                Ok(image) => self.store.set_avatar(id, Some((remote, &image))),
                Err(profiles::ProfileError::AvatarDecryption) => {
                    log::warn!("a profile avatar didn't decrypt");
                    return None;
                }
                Err(error) => {
                    log::warn!("failed to download an avatar: {error}");
                    return Some(false);
                }
            },
            (None, Some(_)) => self.store.set_avatar(id, None),
            (None, None) => return Some(false),
        };
        match result {
            Ok(()) => Some(true),
            Err(error) => {
                log::error!("failed to store an avatar: {error}");
                Some(false)
            }
        }
    }

    /// Fetches someone's profile like Signal-Desktop's `doGetProfile`
    /// (`ts/services/profiles.preload.ts`): sealed with the access key
    /// their profile key gives; when that's refused, sealed messages to
    /// them stop and the last key their profile decrypted with asks
    /// signed in, or no key. What can't be read leaves what we had: a
    /// profile that isn't found, or a name that doesn't decrypt, never
    /// clears their name.
    async fn fetch_profile(
        &self,
        chat: &AuthenticatedChatConnection,
        id: &str,
        aci: Aci,
        key: &[u8],
        last_key: Option<&[u8]>,
    ) -> Result<(), profiles::ProfileError> {
        use crate::sealed_sender::SealedSender;
        use profiles::{ProfileAnswer, ProfileFetch};
        let offline = || profiles::ProfileError::Server("offline".into());
        let outgoing = self.outgoing.lock().expect("not poisoned").clone().ok_or_else(offline)?;
        let unauthenticated = outgoing.unauthenticated_chat().await.ok_or_else(offline)?;
        let sealed = profiles::request(
            &*unauthenticated,
            ProfileFetch {
                aci,
                profile_key: Some(key),
                sealed: true,
            },
        )
        .await;
        let sealed = match sealed {
            Ok(answer) => answer,
            Err(error) => {
                outgoing.reset_unauthenticated().await;
                return Err(error);
            }
        };
        let (answer, request_key) = match sealed {
            ProfileAnswer::Refused => {
                log::warn!("a profile's access key was refused");
                self.store.set_sealed_sender(id, SealedSender::Disabled)?;
                let answer = profiles::request(
                    chat,
                    ProfileFetch {
                        aci,
                        profile_key: last_key,
                        sealed: false,
                    },
                )
                .await?;
                (answer, last_key)
            }
            answer => (answer, Some(key)),
        };
        let now = now_millis();
        let profile = match answer {
            ProfileAnswer::Found(profile) => profile,
            ProfileAnswer::NotFound | ProfileAnswer::Refused => {
                self.store.mark_profile_fetched(id, key, now, None)?;
                return Ok(());
            }
        };
        if let Some(identity) = profile
            .identity_key
            .as_deref()
            .and_then(crate::encoding::decode_base64)
            .and_then(|bytes| libsignal_protocol::IdentityKey::decode(&bytes).ok())
            && let Err(error) = outgoing.update_identity(aci, identity).await
        {
            log::error!("failed to keep an identity key: {error}");
        }
        let verifier = profile
            .unidentified_access
            .as_deref()
            .and_then(crate::encoding::decode_base64);
        self.store.set_sealed_sender(
            id,
            SealedSender::from_profile(
                verifier.as_deref(),
                profile.unrestricted_unidentified_access,
                key,
            ),
        )?;
        // Read with their newest key, like `updatedDecryptionKey`.
        let about = |field: Option<&str>| field.and_then(|field| profiles::decrypt_text(field, key));
        self.store.set_profile_about(
            id,
            about(profile.about.as_deref()).as_deref(),
            about(profile.about_emoji.as_deref()).as_deref(),
        )?;
        let mut decrypted = true;
        if let (Some(name), Some(request_key)) = (profile.name.as_deref(), request_key) {
            match profiles::decrypt_name(name, request_key) {
                Some(name) if !name.trim().is_empty() => self.store.set_profile_name(id, &name)?,
                _ => {
                    log::warn!("a profile name didn't decrypt");
                    decrypted = false;
                }
            }
        }
        if let Some(request_key) = request_key
            && self
                .update_profile_avatar(id, profile.avatar.as_deref(), request_key)
                .await
                .is_none()
        {
            decrypted = false;
        }
        self.store.mark_profile_fetched(
            id,
            key,
            now,
            request_key.filter(|_| decrypted),
        )?;
        Ok(())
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
        self.update_profile_avatar(&account.aci, profile.avatar.as_deref(), &account.profile_key)
            .await;
        let saved = self.store.put_item(
            SELF_PROFILE_ITEM,
            &SelfProfile {
                name: profile.name,
                given_name: profile.given_name,
                family_name: profile.family_name,
                about: profile.about,
                about_emoji: profile.about_emoji,
            },
        );
        if let Err(error) = saved {
            log::error!("failed to store our profile: {error}");
        }
        self.queue.push(self.self_profile_event(account));
        true
    }

    /// Creates a group like Signal-Desktop's `createGroupV2`: members
    /// whose profile key we have join right away, the others are invited.
    /// Then the group is fetched like any other, and an empty message to
    /// it brings it to the members and, as its transcript, to our phone.
    async fn create_group(
        self: Arc<Self>,
        title: String,
        members: Vec<String>,
        avatar: Option<String>,
    ) {
        let avatar = avatar.and_then(|path| {
            let image = std::fs::read(&path)
                .inspect_err(|error| log::warn!("can't read a new group's avatar: {error}"))
                .ok();
            let _ = std::fs::remove_file(&path);
            image
        });
        let Some(account) = self.account() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't create a group while offline.");
            return;
        };
        let created = async {
            let our_aci = libsignal_core::Aci::parse_from_service_id_string(&account.aci)
                .ok_or(groups::GroupError::Malformed("ACI"))?;
            let ours =
                groups::profile_key_credential(&chat, our_aci, &account.profile_key).await?;
            let mut group = groups::NewGroup {
                title: &title,
                avatar: avatar.as_deref(),
                members: Vec::new(),
                invited: Vec::new(),
            };
            for id in &members {
                let Some(service_id) = ServiceId::parse_from_service_id_string(id) else {
                    continue;
                };
                let credential = match (service_id, self.store.profile_key(id)?) {
                    (ServiceId::Aci(aci), Some(key)) => {
                        match groups::profile_key_credential(&chat, aci, &key).await {
                            Ok(credential) => Some(credential),
                            Err(error) => {
                                log::warn!("inviting a member without a credential: {error}");
                                None
                            }
                        }
                    }
                    _ => None,
                };
                match credential {
                    Some(credential) => group.members.push(credential),
                    None => group.invited.push(service_id),
                }
            }
            let master_key = groups::create(&chat, &self.store, &account, ours, &group).await?;
            Ok::<_, groups::GroupError>((master_key, group.invited))
        }
        .await;
        let (master_key, invited) = match created {
            Ok(created) => created,
            Err(error) => {
                log::error!("failed to create a group: {error}");
                self.push_error("Couldn't create the group.");
                return;
            }
        };
        let Some(secret) = groups::secret_params(&master_key) else {
            return;
        };
        let id = groups::conversation_id(&secret);
        let stored = (|| {
            self.store.ensure_group(&id, &master_key, 0)?;
            let now = now_millis();
            self.store.insert_group_change(
                &id,
                &account.aci,
                account.device_id,
                now,
                now,
                &groups::GroupChange {
                    actor: Some(account.aci.clone()),
                    revision: 0,
                    updates: vec![groups::GroupUpdate::Created],
                },
            )
        })();
        if let Err(error) = stored {
            log::error!("database error: {error}");
        }
        if let Err(error) = self.refresh_group(&chat, &account, &id, &master_key).await {
            log::warn!("failed to fetch the new group: {error}");
        }
        self.queue.push(Event::GroupCreated {
            conversation_id: id.clone(),
        });

        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let result = match self.destination(&chat, &id).await {
            Ok(mut destination) => {
                // Invited people learn about the group from it too.
                if let Destination::Group { members, .. } = &mut destination {
                    members.extend(invited);
                }
                outgoing
                    .send(
                        &chat,
                        &destination,
                        now_millis(),
                        Outbound::Data(proto::DataMessage::default()),
                    )
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            log::warn!("failed to tell the new group's members: {error}");
        }
    }

    /// Writes our name and About line.
    async fn set_profile(
        self: Arc<Self>,
        given_name: String,
        family_name: Option<String>,
        about: Option<String>,
    ) {
        self.write_profile(move |current, share_phone_number| {
            let about_emoji = about
                .as_ref()
                .filter(|about| !about.trim().is_empty())
                .and(current.about_emoji.clone());
            Some(profiles::ProfileUpdate {
                given_name,
                family_name,
                about,
                about_emoji,
                share_phone_number,
                avatar: profiles::AvatarChange::Keep,
            })
        })
        .await;
    }

    /// Our new profile picture, an image file the UI made under tmp/, or
    /// none.
    async fn set_avatar(self: Arc<Self>, path: Option<String>) {
        let avatar = match path {
            Some(path) => {
                let read = std::fs::read(&path);
                let _ = std::fs::remove_file(&path);
                match read {
                    Ok(image) => profiles::AvatarChange::Set(image),
                    Err(error) => {
                        log::error!("can't read the new avatar: {error}");
                        self.push_error("Couldn't change your profile picture.");
                        return;
                    }
                }
            }
            None => profiles::AvatarChange::Remove,
        };
        self.write_profile(move |current, share_phone_number| {
            Some(profiles::ProfileUpdate {
                given_name: current.given_name.clone()?,
                family_name: current.family_name.clone(),
                about: current.about.clone(),
                about_emoji: current.about_emoji.clone(),
                share_phone_number,
                avatar,
            })
        })
        .await;
    }

    /// Writes our profile, keeping what we don't change as the server has
    /// it. Mirrors Signal-Desktop's `ts/services/writeProfile.preload.ts`.
    async fn write_profile(
        self: Arc<Self>,
        update: impl FnOnce(&profiles::Profile, Option<bool>) -> Option<profiles::ProfileUpdate>,
    ) {
        let Some(account) = self.account() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't change your profile while offline.");
            return;
        };
        let Some(aci) = libsignal_core::Aci::parse_from_service_id_string(&account.aci) else {
            return;
        };
        let share_phone_number = self
            .store
            .item(storage::SHARE_PHONE_NUMBER_ITEM)
            .ok()
            .flatten();
        let result = async {
            // The latest profile, so that what we keep is current.
            let current = profiles::fetch(&chat, aci, &account.profile_key).await?;
            let update = update(&current, share_phone_number)
                .ok_or(profiles::ProfileError::NoName)?;
            profiles::write(&chat, aci, &account.profile_key, &current, &update).await
        }
        .await;
        if let Err(error) = result {
            log::error!("failed to write our profile: {error}");
            self.push_error(match error {
                profiles::ProfileError::TooLong => "That's too long for your profile.",
                profiles::ProfileError::NoName => "Give yourself a name first.",
                _ => "Couldn't change your profile.",
            });
            return;
        }
        let outgoing = self.outgoing.lock().expect("not poisoned").clone();
        if let Some(outgoing) = outgoing
            && let Err(error) = outgoing.send_fetch_latest_profile(&chat).await
        {
            log::warn!("failed to tell our devices about our profile: {error}");
        }
        self.refresh_self_profile(&account).await;
    }

    /// Fetches names and avatars of people whose profile key we haven't
    /// used yet, whenever woken. Our own profile is refreshed once per
    /// session.
    async fn refresh_profiles(self: Arc<Self>, account: Account) {
        let mut self_refreshed = false;
        loop {
            self.wanted.profiles.notified().await;
            let changed = self
                .wanted
                .own_profile
                .swap(false, std::sync::atomic::Ordering::Relaxed);
            if !self_refreshed || changed {
                self_refreshed = self.refresh_self_profile(&account).await;
            }
            let pending = match self.store.profiles_to_fetch(now_millis() - PROFILE_MAX_AGE) {
                Ok(pending) => pending,
                Err(error) => {
                    log::error!("database error: {error}");
                    continue;
                }
            };
            for (id, key, last_key) in pending {
                let Some(chat) = self.chat.read().await.clone() else {
                    break;
                };
                let Some(aci) = libsignal_core::Aci::parse_from_service_id_string(&id) else {
                    continue;
                };
                match self.fetch_profile(&chat, &id, aci, &key, last_key.as_deref()).await {
                    Ok(()) => {}
                    Err(profiles::ProfileError::Server(error)) => {
                        // Likely rate limited; try the rest next time.
                        log::warn!("profile fetch failed: {error}");
                        break;
                    }
                    Err(error) => log::info!("no profile: {error}"),
                }
                self.push_conversation(&id);
            }
        }
    }

    /// Fetches the state of groups that are behind, whenever woken.
    async fn refresh_groups(self: Arc<Self>, account: Account) {
        loop {
            self.wanted.groups.notified().await;
            let pending = match self.store.groups_to_fetch() {
                Ok(pending) => pending,
                Err(error) => {
                    log::error!("database error: {error}");
                    continue;
                }
            };
            for (id, master_key) in pending {
                let Some(chat) = self.chat.read().await.clone() else {
                    break;
                };
                if let Err(error) = self.refresh_group(&chat, &account, &id, &master_key).await {
                    log::warn!("failed to fetch a group: {error}");
                }
            }
        }
    }

    async fn refresh_group(
        &self,
        chat: &AuthenticatedChatConnection,
        account: &Account,
        id: &str,
        master_key: &[u8],
    ) -> Result<(), groups::GroupError> {
        let secret =
            groups::secret_params(master_key).ok_or(groups::GroupError::Malformed("master key"))?;
        match groups::fetch(chat, &self.store, account, &secret).await {
            Ok(state) => {
                self.store.apply_group_state(id, &state)?;
                // Like Signal-Desktop's decodeGroupSendEndorsementsResponse.
                if !state.endorsements.is_empty() {
                    let members: Vec<Aci> = state.members.iter().map(|member| member.aci).collect();
                    match group_send::receive_endorsements(
                        &state.endorsements,
                        &members,
                        &secret,
                        groups::server_public_params(),
                        now_millis(),
                    ) {
                        Some(endorsements) => self.store.set_group_endorsements(id, &endorsements)?,
                        None => log::warn!("a group's send endorsements didn't verify"),
                    }
                }
                let cached = self.store.avatar_remote(id)?;
                match (&state.avatar, cached) {
                    (Some(key), Some(cached)) if *key == cached => {}
                    (Some(key), _) => match groups::download_avatar(&secret, key).await {
                        Ok(image) => self.store.set_avatar(id, Some((key, &image)))?,
                        Err(error) => log::warn!("failed to download a group avatar: {error}"),
                    },
                    (None, Some(_)) => self.store.set_avatar(id, None)?,
                    (None, None) => {}
                }
                self.wanted.profiles.notify_one();
            }
            Err(groups::GroupError::NotMember | groups::GroupError::NotFound) => {
                self.store.set_group_left(id)?;
            }
            Err(error) => return Err(error),
        }
        self.push_conversation(id);
        Ok(())
    }

    /// Reads contacts and groups from the storage service, whenever woken.
    async fn sync_storage(self: Arc<Self>, account: Account) {
        loop {
            self.wanted.storage.notified().await;
            let Some(chat) = self.chat.read().await.clone() else {
                continue;
            };
            match storage::sync(&chat, &self.store, &account).await {
                Ok(synced) => {
                    if synced.call_links > 0 {
                        self.push_call_links();
                    }
                    if synced.contacts + synced.groups == 0 && synced.read_receipts.is_none() {
                        continue;
                    }
                    log::info!(
                        "storage service: {} contacts, {} groups, read receipts {:?}",
                        synced.contacts,
                        synced.groups,
                        synced.read_receipts,
                    );
                    self.push_result(self.store.conversations(), |conversations| {
                        Event::Conversations { conversations }
                    });
                    if synced.read_receipts.is_some() {
                        self.queue.push(self.self_profile_event(&account));
                        self.queue.push(self.preferred_reactions_event());
                    }
                    self.wanted.groups.notify_one();
                    self.wanted.profiles.notify_one();
                }
                Err(error) => log::warn!("storage service sync failed: {error}"),
            }
        }
    }

    /// Who a message to `conversation_id` goes to. Groups are fetched first
    /// if we don't know their members yet.
    async fn destination(
        &self,
        chat: &AuthenticatedChatConnection,
        conversation_id: &str,
    ) -> Result<Destination, SendError> {
        let Some(group) = self.store.group(conversation_id)? else {
            return ServiceId::parse_from_service_id_string(conversation_id)
                .map(Destination::Direct)
                .ok_or(SendError::BadRecipient);
        };
        let group = if group.revision < 0 || group.members.is_empty() {
            let account = self.account().ok_or(SendError::Offline)?;
            self.refresh_group(chat, &account, conversation_id, &group.master_key)
                .await
                .map_err(|error| SendError::Group(error.to_string()))?;
            self.store.group(conversation_id)?.ok_or(SendError::BadRecipient)?
        } else if group.is_member
            && !self
                .store
                .group_endorsements(conversation_id)?
                .is_some_and(|endorsements| endorsements.valid(now_millis()))
            && self.endorsements_due(conversation_id)
        {
            // Like Signal-Desktop's maybeCreateGroupSendEndorsementState:
            // endorsements running out come again with the group.
            let account = self.account().ok_or(SendError::Offline)?;
            if let Err(error) = self
                .refresh_group(chat, &account, conversation_id, &group.master_key)
                .await
            {
                log::warn!("failed to fetch a group for its endorsements: {error}");
            }
            self.store.group(conversation_id)?.ok_or(SendError::BadRecipient)?
        } else {
            group
        };
        if !group.is_member {
            return Err(SendError::NotGroupMember);
        }
        Ok(Destination::Group {
            master_key: group.master_key,
            revision: u32::try_from(group.revision).unwrap_or_default(),
            members: group
                .members
                .iter()
                .filter_map(|member| ServiceId::parse_from_service_id_string(member))
                .collect(),
            change: None,
        })
    }

    /// Whether to fetch a group for its send endorsements now: not again
    /// within ten minutes.
    fn endorsements_due(&self, conversation_id: &str) -> bool {
        const INTERVAL: u64 = 10 * 60 * 1000;
        let now = now_millis();
        let mut fetched = self.endorsements_fetched.lock().expect("not poisoned");
        if fetched
            .get(conversation_id)
            .is_some_and(|&at| now.saturating_sub(at) < INTERVAL)
        {
            return false;
        }
        fetched.insert(conversation_id.to_owned(), now);
        true
    }

    /// Copies a file the user picked into our attachments folder.
    /// The preview the UI staged, if its link is still in the text; a
    /// picture that can't be read is left out.
    fn outgoing_preview(&self, body: &str, preview: OutgoingPreview) -> Option<PreviewUpload> {
        if !body.contains(&preview.url) || !link_previews::should_preview(&preview.url) {
            return None;
        }
        let image = preview.image.and_then(|image| {
            let upload = self.store_outgoing_file(&image);
            let _ = std::fs::remove_file(&image.path);
            match upload {
                Ok(mut upload) => {
                    upload.attachment.kind = AttachmentKind::Image;
                    Some(upload)
                }
                Err(error) => {
                    log::warn!("can't send a link preview's picture: {error}");
                    None
                }
            }
        });
        let clean = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        Some(PreviewUpload {
            preview: NewLinkPreview {
                url: preview.url,
                title: clean(preview.title),
                description: clean(preview.description),
                date: preview.date.filter(|date| *date > 0),
                image: None,
            },
            image,
        })
    }

    /// What a group's invite link shows before joining; mirrors
    /// Signal-Desktop's `getGroupPreview`.
    async fn group_link_preview(
        &self,
        url: &str,
        master_key: &[u8],
        password: &[u8],
    ) -> Option<(link_previews::Fetched, Option<link_previews::FetchedImage>)> {
        let chat = self.chat.read().await.clone()?;
        let account = self.account()?;
        let info = groups::join_info(&chat, &self.store, &account, master_key, password)
            .await
            .inspect_err(|error| log::warn!("can't preview a group link: {error}"))
            .ok()?;
        let title = if info.title.is_empty() {
            "Unknown group".to_owned()
        } else {
            info.title
        };
        let members = match info.member_count {
            1 => "1 member".to_owned(),
            count => format!("{count} members"),
        };
        let image = info.avatar.map(|data| link_previews::FetchedImage {
            data,
            content_type: "image/jpeg".to_owned(),
        });
        let fetched = link_previews::Fetched {
            url: url.to_owned(),
            title,
            description: Some(format!("Group · {members}")),
            date: None,
            image: None,
            image_content_type: image.as_ref().map(|image| image.content_type.clone()),
        };
        Some((fetched, image))
    }

    /// Fetches a link's preview from its website, for at most a minute,
    /// like Signal-Desktop's `LINK_PREVIEW_TIMEOUT`.
    async fn fetch_link_preview(self: Arc<Self>, url: String) {
        const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
        let fetch = async {
            match link_previews::signal_link(&url) {
                Some(SignalLink::Group {
                    master_key,
                    password,
                }) => self.group_link_preview(&url, &master_key, &password).await,
                Some(SignalLink::StickerPack { id, key }) => {
                    link_previews::sticker_pack(&url, &id, &key).await
                }
                // The UI reads call links with the calls library.
                Some(SignalLink::Call | SignalLink::Broken) => None,
                None => link_previews::fetch(&url).await,
            }
        };
        let fetched = tokio::time::timeout(TIMEOUT, fetch).await.ok().flatten();
        let preview = fetched.map(|(mut preview, image)| {
            if let Some(image) = image {
                let extension = attachments::extension(&image.content_type, None);
                let name = format!("link-{}{extension}", hex::encode(rand::random::<[u8; 8]>()));
                match self.store.write_temporary(&name, &image.data) {
                    Ok(path) => preview.image = Some(path.to_string_lossy().into_owned()),
                    Err(error) => log::warn!("can't keep a link preview's picture: {error}"),
                }
            }
            if preview.image.is_none() {
                preview.image_content_type = None;
            }
            preview
        });
        self.queue.push(Event::LinkPreview { url, preview });
    }

    fn store_outgoing_file(&self, file: &OutgoingFile) -> Result<Upload, String> {
        let data = std::fs::read(&file.path).map_err(|error| format!("{}: {error}", file.path))?;
        if data.len() > attachments::MAX_SIZE {
            return Err(format!("{} is larger than 100 MB", file.path));
        }
        let kind = AttachmentKind::classify(&file.content_type, 0);
        let extension = std::path::Path::new(&file.path)
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        let name = format!("{}{extension}", hex::encode(rand::random::<[u8; 16]>()));
        let stored = self
            .store
            .write_file(store::ATTACHMENTS_DIR, &name, &data)
            .map_err(|error| error.to_string())?;
        // Like Signal, don't tell recipients the names of photos and videos.
        let file_name = match kind {
            AttachmentKind::Image | AttachmentKind::Gif | AttachmentKind::Video => None,
            _ => file.file_name.clone().filter(|name| !name.is_empty()),
        };
        let attachment = NewAttachment {
            kind,
            content_type: file.content_type.clone(),
            file_name,
            size: data.len() as u64,
            width: file.width,
            height: file.height,
            blur_hash: None,
            pointer: None,
            plaintext_hash: None,
            file: Some(stored),
            state: AttachmentState::Uploading,
            waveform: None,
            duration: None,
        };
        Ok(Upload {
            attachment,
            data: Some(data),
        })
    }

    /// An attachment of a message we forward. Our copy of the file is
    /// copied and uploaded again; one we never downloaded is sent as the
    /// CDN pointer we got.
    fn forwarded_attachment(&self, source: NewAttachment) -> Result<Upload, String> {
        let Some(file) = &source.file else {
            return Ok(Upload {
                attachment: NewAttachment {
                    state: AttachmentState::Pending,
                    ..source
                },
                data: None,
            });
        };
        let data = self.store.read_file(file).map_err(|error| error.to_string())?;
        let name = format!(
            "{}{}",
            hex::encode(rand::random::<[u8; 16]>()),
            attachments::extension(&source.content_type, source.file_name.as_deref()),
        );
        let stored = self
            .store
            .write_file(store::ATTACHMENTS_DIR, &name, &data)
            .map_err(|error| error.to_string())?;
        Ok(Upload {
            attachment: NewAttachment {
                pointer: None,
                plaintext_hash: None,
                file: Some(stored),
                state: AttachmentState::Uploading,
                ..source
            },
            data: Some(data),
        })
    }

    async fn upload_attachments(
        &self,
        chat: &AuthenticatedChatConnection,
        stored: &[messages::Attachment],
        uploads: Vec<Upload>,
    ) -> Result<Vec<proto::AttachmentPointer>, SendError> {
        let mut pointers = Vec::with_capacity(uploads.len());
        for (upload, stored) in uploads.into_iter().zip(stored) {
            let forwarded = upload.data.is_none();
            let pointer = self.upload(chat, upload).await?;
            if !forwarded {
                self.store
                    .set_attachment_uploaded(stored.id, &pointer.encode_to_vec())?;
            }
            pointers.push(pointer);
        }
        Ok(pointers)
    }

    /// Puts a file on the CDN; one we forward without having it goes as
    /// the pointer it came with.
    async fn upload(
        &self,
        chat: &AuthenticatedChatConnection,
        upload: Upload,
    ) -> Result<proto::AttachmentPointer, SendError> {
        let attachment = &upload.attachment;
        let Some(data) = upload.data else {
            return attachment
                .pointer
                .as_deref()
                .and_then(|pointer| proto::AttachmentPointer::decode(pointer).ok())
                .ok_or(SendError::Attachment("no file to forward".into()));
        };
        let size = data.len() as u32;
        let encrypted = attachments::encrypt(&data);
        drop(data);
        let uploaded = attachments::upload(chat, encrypted.data)
            .await
            .map_err(|error| SendError::Attachment(error.to_string()))?;
        let pointer = proto::AttachmentPointer {
            attachment_identifier: Some(proto::attachment_pointer::AttachmentIdentifier::CdnKey(
                uploaded.key,
            )),
            cdn_number: Some(uploaded.cdn),
            client_uuid: Some(rand::random::<[u8; 16]>().to_vec()),
            content_type: Some(attachment.content_type.clone()),
            key: Some(encrypted.keys.to_vec()),
            size: Some(size),
            digest: Some(encrypted.digest.to_vec()),
            file_name: attachment.file_name.clone(),
            flags: match attachment.kind {
                AttachmentKind::Voice => Some(1),
                AttachmentKind::Gif => Some(8),
                _ => None,
            },
            // Signal-Desktop's uploadAttachment: only audio has these.
            audio_waveform: attachment.waveform.clone(),
            audio_duration_seconds: attachment
                .duration
                .filter(|_| attachment.content_type.starts_with("audio/"))
                .map(|seconds| seconds as f32),
            width: Some(attachment.width).filter(|width| *width > 0),
            height: Some(attachment.height).filter(|height| *height > 0),
            upload_timestamp: Some(now_millis()),
            ..Default::default()
        };
        Ok(pointer)
    }

    async fn send_files(
        self: Arc<Self>,
        conversation_id: String,
        body: String,
        ranges: Vec<BodyRange>,
        files: Vec<OutgoingFile>,
        quote: Option<QuoteRef>,
        view_once: bool,
    ) {
        // Signal-Desktop's isViewOnceEligible: one photo or video without
        // a quote, and its composer drops the text.
        let view_once = view_once
            && quote.is_none()
            && matches!(files.as_slice(), [file]
                if file.content_type.starts_with("image/")
                    || file.content_type.starts_with("video/"));
        let (body, ranges) = if view_once {
            (String::new(), Vec::new())
        } else {
            (body, ranges)
        };
        let mut uploads = Vec::with_capacity(files.len());
        for file in &files {
            match self.store_outgoing_file(file) {
                Ok(upload) => uploads.push(upload),
                Err(error) => {
                    log::error!("can't send a file: {error}");
                    self.push_error("Couldn't read the file to send.");
                    return;
                }
            }
        }
        self.send_message(conversation_id, body, ranges, uploads, quote, None, None, view_once)
            .await;
    }

    /// Encodes and sends a voice message like Signal-Desktop's
    /// completeRecording: MP3 with the waveform, flagged as a voice message.
    async fn send_voice(
        self: Arc<Self>,
        conversation_id: String,
        path: String,
        sample_rate: u32,
        quote: Option<QuoteRef>,
    ) {
        let encoded = tokio::task::spawn_blocking(move || {
            let data = std::fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
            let _ = std::fs::remove_file(&path);
            let samples: Vec<i16> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|bytes| i16::from_le_bytes(*bytes))
                .collect();
            voice::encode(&samples, sample_rate).map_err(|error| error.to_string())
        })
        .await;
        let note = match encoded {
            Ok(Ok(note)) => note,
            Ok(Err(error)) => {
                log::error!("can't encode a voice message: {error}");
                self.push_error("Couldn't send the voice message.");
                return;
            }
            Err(error) => {
                log::error!("voice message encoding panicked: {error}");
                return;
            }
        };
        let name = format!("{}.mp3", hex::encode(rand::random::<[u8; 16]>()));
        let stored = match self
            .store
            .write_file(store::ATTACHMENTS_DIR, &name, &note.mp3)
        {
            Ok(stored) => stored,
            Err(error) => {
                log::error!("can't store a voice message: {error}");
                self.push_error("Couldn't send the voice message.");
                return;
            }
        };
        let upload = Upload {
            attachment: NewAttachment {
                kind: AttachmentKind::Voice,
                content_type: "audio/mpeg".to_owned(),
                file_name: None,
                size: note.mp3.len() as u64,
                width: 0,
                height: 0,
                blur_hash: None,
                pointer: None,
                plaintext_hash: None,
                file: Some(stored),
                state: AttachmentState::Uploading,
                waveform: Some(note.waveform),
                duration: Some(note.duration),
            },
            data: Some(note.mp3),
        };
        self.send_message(
            conversation_id,
            String::new(),
            Vec::new(),
            vec![upload],
            quote,
            None,
            None,
            false,
        )
        .await;
    }

    /// Sends messages again to other conversations, like Signal does:
    /// as new messages with the same text and attachments.
    async fn forward(self: Arc<Self>, message_ids: Vec<i64>, conversation_ids: Vec<String>) {
        for conversation_id in conversation_ids {
            for &id in &message_ids {
                let source = match self.store.forward_source(id) {
                    Ok(Some(source)) => source,
                    Ok(None) => continue,
                    Err(error) => {
                        log::error!("database error: {error}");
                        continue;
                    }
                };
                let (body, ranges, attachments) = source;
                let uploads = attachments
                    .into_iter()
                    .map(|attachment| self.forwarded_attachment(attachment))
                    .collect::<Result<Vec<_>, _>>();
                // The preview goes along, as Signal-Desktop forwards it.
                let preview = match self.store.link_preview_to_send(id) {
                    Ok(preview) => preview,
                    Err(error) => {
                        log::error!("database error: {error}");
                        None
                    }
                };
                let preview = preview
                    .map(|mut preview| -> Result<_, String> {
                        let image = preview
                            .image
                            .take()
                            .map(|image| self.forwarded_attachment(image))
                            .transpose()?;
                        Ok(PreviewUpload { preview, image })
                    })
                    .transpose();
                match uploads.and_then(|uploads| Ok((uploads, preview?))) {
                    Ok((uploads, preview)) => {
                        self.clone()
                            .send_message(
                                conversation_id.clone(),
                                body,
                                ranges,
                                uploads,
                                None,
                                preview,
                                None,
                                false,
                            )
                            .await;
                    }
                    Err(error) => {
                        log::error!("can't forward a file: {error}");
                        self.push_error("Couldn't forward the message.");
                    }
                }
            }
        }
    }

    /// The body a message goes with: over 2 KiB, cut short, with the full
    /// text as an attachment to go ahead of the others, like
    /// Signal-Desktop's sendNormalMessage.
    async fn long_body(
        &self,
        chat: &AuthenticatedChatConnection,
        body: &str,
    ) -> Result<(String, Option<proto::AttachmentPointer>), SendError> {
        if !long_text::too_long(body) {
            return Ok((body.to_owned(), None));
        }
        let upload = Upload {
            attachment: long_text::attachment(body.len()),
            data: Some(body.as_bytes().to_vec()),
        };
        let pointer = self.upload(chat, upload).await?;
        Ok((long_text::trim(body), Some(pointer)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_message(
        self: Arc<Self>,
        conversation_id: String,
        body: String,
        ranges: Vec<BodyRange>,
        uploads: Vec<Upload>,
        quote: Option<QuoteRef>,
        preview: Option<PreviewUpload>,
        poll: Option<polls::NewPoll>,
        view_once: bool,
    ) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            log::error!("can't send before linking");
            return;
        };
        if body.len() > long_text::MAX_TEXT_BYTES {
            self.push_error("Message body is too long.");
            return;
        }
        // Writing somewhere shares our profile there, like Signal-Desktop's
        // mandatory profile sharing.
        if let Err(error) = self.store.share_profile(&conversation_id) {
            log::error!("database error: {error}");
        }
        let _queue = self.send_queue.lock().await;
        let thumbnail = quote.as_ref().and_then(QuoteRef::take_thumbnail);
        let quote = match quote.map(|quote| self.store.quote_of(quote.id)).transpose() {
            Ok(quote) => quote.flatten(),
            Err(error) => {
                log::error!("database error: {error}");
                None
            }
        };
        let attachments: Vec<NewAttachment> = uploads
            .iter()
            .map(|upload| upload.attachment.clone())
            .collect();
        let timer = match self.store.conversation_timer(&conversation_id) {
            Ok(timer) => timer,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let (preview, preview_image) = match preview {
            Some(PreviewUpload { mut preview, image }) => {
                preview.image = image.as_ref().map(|image| image.attachment.clone());
                (Some(preview), image)
            }
            None => (None, None),
        };
        let message = match outgoing.prepare(
            &conversation_id,
            &body,
            &ranges,
            &attachments,
            quote.as_ref(),
            timer,
            preview.as_ref(),
        ) {
            Ok(message) => message,
            Err(error) => {
                log::error!("failed to store outgoing message: {error}");
                return;
            }
        };
        let message = match &poll {
            Some(poll) => match self
                .store
                .insert_poll(message.id, poll)
                .and_then(|()| self.store.message(message.id))
            {
                Ok(Some(message)) => message,
                Ok(None) => return,
                Err(error) => {
                    log::error!("failed to store a poll: {error}");
                    return;
                }
            },
            None => message,
        };
        let message = if view_once {
            match self
                .store
                .mark_view_once(message.id)
                .and_then(|()| self.store.message(message.id))
            {
                Ok(Some(message)) => message,
                Ok(None) => return,
                Err(error) => {
                    log::error!("failed to store a view-once message: {error}");
                    return;
                }
            }
        } else {
            message
        };
        self.wanted.expiry.notify_one();
        if let Err(error) = self.store.unarchive_for_message(&conversation_id) {
            log::error!("database error: {error}");
        }
        // Writing to a chat reads it, like Signal-Desktop's composer.
        if let Err(error) = self.store.set_marked_unread(&conversation_id, false) {
            log::error!("database error: {error}");
        }
        self.queue.push(Event::MessageAdded {
            message: message.clone(),
        });
        self.push_conversation(&conversation_id);

        let chat = self.chat.read().await.clone();
        let result = match chat {
            Some(chat) => {
                let sent = async {
                    let destination = self.destination(&chat, &conversation_id).await?;
                    let pointers = self
                        .upload_attachments(&chat, &message.attachments, uploads)
                        .await?;
                    let stored_image = message
                        .link_preview
                        .as_ref()
                        .and_then(|preview| preview.image.as_ref());
                    let preview_pointer = match (stored_image, preview_image) {
                        (Some(stored), Some(upload)) => self
                            .upload_attachments(&chat, std::slice::from_ref(stored), vec![upload])
                            .await?
                            .pop(),
                        _ => None,
                    };
                    let (body, long_text) = self.long_body(&chat, &message.body).await?;
                    let thumbnail = match (&quote, thumbnail) {
                        (Some(_), Some(image)) => Some(
                            self.upload(
                                &chat,
                                Upload {
                                    attachment: NewAttachment {
                                        kind: AttachmentKind::Image,
                                        content_type: QUOTE_THUMBNAIL_TYPE.to_owned(),
                                        file_name: None,
                                        size: image.len() as u64,
                                        width: QUOTE_THUMBNAIL_SIZE,
                                        height: QUOTE_THUMBNAIL_SIZE,
                                        blur_hash: None,
                                        pointer: None,
                                        plaintext_hash: None,
                                        file: None,
                                        state: AttachmentState::Uploading,
                                        waveform: None,
                                        duration: None,
                                    },
                                    data: Some(image),
                                },
                            )
                            .await?,
                        ),
                        _ => None,
                    };
                    // A poll's question is its body only here: like
                    // Signal-Desktop's enqueuePollCreateForSend, it goes
                    // without one, or the phone shows just the text.
                    let data = proto::DataMessage {
                        body: Some(body).filter(|body| !body.is_empty() && poll.is_none()),
                        body_ranges: ranges.iter().map(BodyRange::to_proto).collect(),
                        attachments: long_text.into_iter().chain(pointers).collect(),
                        quote: quote.as_ref().map(|quote| proto::data_message::Quote {
                            id: Some(quote.sent_at),
                            author_aci: Some(quote.author.clone()),
                            text: Some(quote.text.clone()),
                            body_ranges: quote.ranges.iter().map(BodyRange::to_proto).collect(),
                            attachments: quote
                                .content_type
                                .iter()
                                .map(|content_type| {
                                    proto::data_message::quote::QuotedAttachment {
                                        content_type: Some(content_type.clone()),
                                        file_name: quote.file_name.clone(),
                                        thumbnail: thumbnail.clone(),
                                    }
                                })
                                .collect(),
                            r#type: Some(proto::data_message::quote::Type::Normal.into()),
                            ..Default::default()
                        }),
                        expire_timer: (timer.seconds > 0).then_some(timer.seconds),
                        expire_timer_version: timer.version,
                        preview: preview
                            .iter()
                            .map(|preview| link_previews::to_proto(preview, preview_pointer.clone()))
                            .collect(),
                        is_view_once: view_once.then_some(true),
                        poll_create: poll.as_ref().map(polls::NewPoll::to_proto),
                        required_protocol_version: poll.as_ref().map(|_| {
                            proto::data_message::ProtocolVersion::Polls as u32
                        }),
                        ..Default::default()
                    };
                    outgoing
                        .send(&chat, &destination, message.sent_at, Outbound::Data(data))
                        .await
                };
                sent.await
            }
            None => Err(SendError::Offline),
        };
        let status = match &result {
            Ok(()) => messages::MessageStatus::Sent,
            Err(_) => messages::MessageStatus::Failed,
        };
        if result.is_err() {
            let preview_image = message
                .link_preview
                .as_ref()
                .and_then(|preview| preview.image.as_ref());
            for attachment in message.attachments.iter().chain(preview_image) {
                if let Err(error) = self.store.set_attachment_state(attachment.id, AttachmentState::Failed) {
                    log::error!("database error: {error}");
                }
            }
        }
        // Ours are erased once they're sent, like Signal-Desktop's
        // sendNormalMessage does.
        if view_once
            && result.is_ok()
            && let Err(error) = self.store.remove_attachments(message.id)
        {
            log::error!("failed to erase a view-once message we sent: {error}");
        }
        if let Err(error) = outgoing.finish(&message, status) {
            log::error!("failed to update message status: {error}");
        }
        self.push_message(message.id);
        if let Err(error) = result {
            log::error!("failed to send message: {error}");
            self.queue.push(Event::SendFailed {
                message_id: message.id,
                reason: error.to_string(),
            });
        }
    }

    /// Tells the authors (if our account sends read receipts) and our other
    /// devices that we read these messages; the messages whose reactions
    /// we saw go to our devices only. Mirrors Signal-Desktop's
    /// `sendReadReceiptsFor` and read syncs.
    async fn send_read_receipts(&self, read: messages::ChatRead, receipts: bool) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let messages::ChatRead { messages: read, reacted } = read;
        let mut synced = read.clone();
        synced.extend(reacted.into_iter().filter(|target| !read.contains(target)));
        if synced.is_empty() {
            return;
        }
        let _queue = self.send_queue.lock().await;
        if let Err(error) = outgoing.send_read_sync(&chat, &synced).await {
            log::warn!("failed to sync read messages to our devices: {error}");
        }
        if !receipts {
            return;
        }
        let enabled = self
            .account()
            .is_some_and(|account| account::read_receipts(&self.store, &account));
        if !enabled {
            log::info!("not sending read receipts, they are turned off for this account");
            return;
        }
        let mut by_author = std::collections::BTreeMap::<String, Vec<u64>>::new();
        for (author, sent_at) in read {
            by_author.entry(author).or_default().push(sent_at);
        }
        for (author, timestamps) in by_author {
            let Some(author) = ServiceId::parse_from_service_id_string(&author) else {
                continue;
            };
            if let Err(error) = outgoing
                .send_receipt(&chat, author, timestamps, ReceiptType::Read)
                .await
            {
                log::warn!("failed to send a read receipt: {error}");
            }
        }
    }

    /// We played a voice message: tells its author (if our account sends
    /// read receipts) and our other devices. Mirrors Signal-Desktop's
    /// `markViewed` (ts/state/ducks/conversations.preload.ts).
    async fn mark_viewed(self: Arc<Self>, message_id: i64) {
        let message = match self.store.mark_viewed(message_id) {
            Ok(Some(message)) => message,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.push_message(message_id);
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        // Ours are synced with our own ACI as their author.
        let viewed = [(message.author.clone(), message.sent_at)];
        if let Err(error) = outgoing.send_viewed_sync(&chat, &viewed).await {
            log::warn!("failed to sync a played voice message to our devices: {error}");
        }
        if message.outgoing {
            return;
        }
        let enabled = self
            .account()
            .is_some_and(|account| account::read_receipts(&self.store, &account))
            && self
                .store
                .is_accepted(&message.conversation_id)
                .unwrap_or_default();
        let Some(author) = ServiceId::parse_from_service_id_string(&message.author) else {
            return;
        };
        if enabled
            && let Err(error) = outgoing
                .send_receipt(&chat, author, vec![message.sent_at], ReceiptType::Viewed)
                .await
        {
            log::warn!("failed to send a viewed receipt: {error}");
        }
    }

    /// Erases a view-once photo or video we opened, then tells its sender
    /// we viewed it and our other devices to erase it too, like
    /// Signal-Desktop's `markViewOnceMessageViewed`.
    async fn open_view_once(self: Arc<Self>, message_id: i64) {
        let message = match self.store.open_view_once(message_id) {
            Ok(Some(message)) => message,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.push_message(message_id);
        self.push_conversation(&message.conversation_id);
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let Some(author) = ServiceId::parse_from_service_id_string(&message.author) else {
            return;
        };
        let enabled = self
            .account()
            .is_some_and(|account| account::read_receipts(&self.store, &account))
            && self
                .store
                .is_accepted(&message.conversation_id)
                .unwrap_or_default();
        if enabled
            && let Err(error) = outgoing
                .send_receipt(&chat, author, vec![message.sent_at], ReceiptType::Viewed)
                .await
        {
            log::warn!("failed to send a viewed receipt: {error}");
        }
        if let Err(error) = outgoing
            .send_view_once_open_sync(&chat, &message.author, message.sent_at)
            .await
        {
            log::warn!("failed to sync an opened view-once message: {error}");
        }
    }

    /// Changes a group like Signal-Desktop's `modifyGroupV2`: the change is
    /// built against the group's newest state and uploaded, again when
    /// someone else changed the group meanwhile; then it shows in the chat
    /// and goes to everyone in the group before and after it, and to
    /// `also`, as Signal's group update. Without `tell_members` only our
    /// other devices get it. From outside the group, `via_link` is the
    /// group link's password, and the builder only gets the revision.
    async fn change_group(
        &self,
        conversation_id: &str,
        build: impl Fn(
            &zkgroup::groups::GroupSecretParams,
            &groups::GroupState,
        ) -> Result<proto::group_change::Actions, groups::GroupError>,
        also: Vec<ServiceId>,
        tell_members: bool,
        via_link: Option<&[u8]>,
    ) -> Result<(), groups::GroupError> {
        // Signal-Desktop's modifyGroupV2 tries this often.
        const ATTEMPTS: usize = 5;
        let offline = || groups::GroupError::Server("offline".into());
        let account = self.account().ok_or_else(offline)?;
        let chat = self.chat.read().await.clone().ok_or_else(offline)?;
        let group = self
            .store
            .group(conversation_id)?
            .ok_or(groups::GroupError::NotFound)?;
        let secret = groups::secret_params(&group.master_key)
            .ok_or(groups::GroupError::Malformed("master key"))?;
        let mut attempt = 1;
        let (signed, before) = loop {
            let state = match via_link {
                None => groups::fetch(&chat, &self.store, &account, &secret).await?,
                Some(password) => groups::GroupState {
                    revision: groups::join_info(
                        &chat,
                        &self.store,
                        &account,
                        &group.master_key,
                        password,
                    )
                    .await?
                    .revision,
                    ..Default::default()
                },
            };
            let mut actions = build(&secret, &state)?;
            actions.version = state.revision + 1;
            match groups::modify(&chat, &self.store, &account, &secret, &actions, via_link).await {
                Ok(signed) => break (signed, state),
                Err(groups::GroupError::Conflict) if attempt < ATTEMPTS => attempt += 1,
                Err(error) => return Err(error),
            }
        };
        let revision = before.revision + 1;

        self.store
            .ensure_group(conversation_id, &group.master_key, revision)?;
        if let Some(change) = groups::decode_change(&secret, &signed) {
            let now = now_millis();
            if let Some(message) = self.store.insert_group_change(
                conversation_id,
                &account.aci,
                account.device_id,
                now,
                now,
                &change,
            )? {
                self.queue.push(Event::MessageAdded { message });
            }
        }
        if let Err(error) = self
            .refresh_group(&chat, &account, conversation_id, &group.master_key)
            .await
        {
            log::warn!("failed to fetch a group we changed: {error}");
        }

        let mut recipients: Vec<ServiceId> = before
            .members
            .iter()
            .map(|member| ServiceId::from(member.aci))
            .chain(before.invited.iter().map(|invited| invited.service_id))
            .chain(also)
            .collect();
        if let Some(after) = self.store.group(conversation_id)? {
            recipients.extend(
                after
                    .members
                    .iter()
                    .filter_map(|member| ServiceId::parse_from_service_id_string(member)),
            );
        }
        recipients.sort();
        recipients.dedup();
        if !tell_members {
            recipients.clear();
        }
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return Ok(());
        };
        let destination = Destination::Group {
            master_key: group.master_key,
            revision,
            members: recipients,
            change: Some(signed),
        };
        let _queue = self.send_queue.lock().await;
        if let Err(error) = outgoing
            .send(
                &chat,
                &destination,
                now_millis(),
                Outbound::Data(proto::DataMessage::default()),
            )
            .await
        {
            log::warn!("failed to tell the group about our change: {error}");
        }
        Ok(())
    }

    /// Leaves a group, or declines being invited to it, like Signal-Desktop's
    /// `leaveGroupV2`. Returns whether we're out.
    async fn leave_group(&self, conversation_id: &str) -> bool {
        let Some(account) = self.account() else {
            return false;
        };
        if let Ok(Some(password)) = self.store.join_request(conversation_id) {
            return self.cancel_join_request(conversation_id, &password).await;
        }
        let aci = Aci::parse_from_service_id_string(&account.aci);
        let pni = account
            .pni
            .as_deref()
            .and_then(libsignal_core::Pni::parse_from_service_id_string);
        // Declining an invitation to our phone number tells only our
        // devices, or the group would learn whose number it is, like
        // Signal-Desktop's syncMessageOnly.
        let by_number = self
            .store
            .invited_by_number(conversation_id)
            .unwrap_or_default();
        let result = self
            .change_group(
                conversation_id,
                |secret, state| {
                    let member = state
                        .members
                        .iter()
                        .any(|member| Some(member.aci) == aci);
                    let invited = state.invited.iter().find(|invited| {
                        Some(invited.service_id) == aci.map(ServiceId::from)
                            || Some(invited.service_id) == pni.map(ServiceId::from)
                    });
                    match (member, invited, aci) {
                        (true, _, Some(aci)) => {
                            Ok(groups::leave_change(secret, aci.into(), false))
                        }
                        (false, Some(invited), _) => {
                            Ok(groups::leave_change(secret, invited.service_id, true))
                        }
                        _ => Err(groups::GroupError::NotMember),
                    }
                },
                Vec::new(),
                !by_number,
                None,
            )
            .await;
        match result {
            Ok(()) | Err(groups::GroupError::NotMember | groups::GroupError::NotFound) => {
                if let Err(error) = self.store.set_group_left(conversation_id) {
                    log::error!("database error: {error}");
                }
                self.push_conversation(conversation_id);
                self.push_info(conversation_id);
                true
            }
            Err(error) => {
                log::error!("failed to leave a group: {error}");
                self.push_error("Couldn't leave the group.");
                false
            }
        }
    }

    /// Changes a group's name, description or avatar, like Signal-Desktop's
    /// `updateGroupAttributes`.
    async fn update_group(
        self: Arc<Self>,
        conversation_id: String,
        title: Option<String>,
        description: Option<String>,
        avatar: Option<String>,
    ) {
        let image = match avatar.as_deref() {
            Some("") => Some(None),
            Some(path) => {
                let read = std::fs::read(path);
                let _ = std::fs::remove_file(path);
                match read {
                    Ok(image) => Some(Some(image)),
                    Err(error) => {
                        log::error!("can't read the new group avatar: {error}");
                        self.push_error("Couldn't read the image.");
                        return;
                    }
                }
            }
            None => None,
        };
        let title = title
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty());
        let description = description.map(|description| description.trim().to_owned());
        let Some(account) = self.account() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't change the group while offline.");
            return;
        };
        let result = async {
            // The avatar's key on the CDN doesn't change with the group.
            let avatar = match image {
                Some(Some(image)) => {
                    let group = self
                        .store
                        .group(&conversation_id)?
                        .ok_or(groups::GroupError::NotFound)?;
                    let secret = groups::secret_params(&group.master_key)
                        .ok_or(groups::GroupError::Malformed("master key"))?;
                    Some(
                        groups::upload_avatar(&chat, &self.store, &account, &secret, &image)
                            .await?,
                    )
                }
                Some(None) => Some(String::new()),
                None => None,
            };
            self.change_group(
                &conversation_id,
                |secret, _| {
                    Ok(groups::attributes_change(
                        secret,
                        title.as_deref(),
                        description.as_deref(),
                        avatar.as_deref(),
                    ))
                },
                Vec::new(),
                true,
                None,
            )
            .await
        }
        .await;
        self.finish_group_change(&conversation_id, result, "Couldn't change the group.");
    }

    /// Adds people to a group like Signal-Desktop's `addMembersToGroup`:
    /// the ones whose profile key we have as members, the rest invited.
    /// They get the group update too, which brings them the group.
    async fn add_group_members(self: Arc<Self>, conversation_id: String, members: Vec<String>) {
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't change the group while offline.");
            return;
        };
        let mut added = Vec::new();
        for id in &members {
            let Some(service_id) = ServiceId::parse_from_service_id_string(id) else {
                continue;
            };
            let credential = match (service_id, self.store.profile_key(id)) {
                (ServiceId::Aci(aci), Ok(Some(key))) => {
                    groups::profile_key_credential(&chat, aci, &key)
                        .await
                        .inspect_err(|error| {
                            log::warn!("inviting someone without a credential: {error}");
                        })
                        .ok()
                }
                _ => None,
            };
            added.push((service_id, credential));
        }
        let Some(us) = self
            .account()
            .and_then(|account| Aci::parse_from_service_id_string(&account.aci))
        else {
            return;
        };
        let also = added.iter().map(|(service_id, _)| *service_id).collect();
        let result = self
            .change_group(
                &conversation_id,
                |secret, state| Ok(groups::add_members_change(secret, state, us, &added)),
                also,
                true,
                None,
            )
            .await;
        self.finish_group_change(&conversation_id, result, "Couldn't add the members.");
    }

    /// Removes a member like Signal-Desktop's `removeFromGroupV2`, or
    /// takes back an invitation like its `revokePendingMembersFromGroupV2`.
    async fn remove_group_member(self: Arc<Self>, conversation_id: String, member: String) {
        let Some(service_id) = ServiceId::parse_from_service_id_string(&member) else {
            return;
        };
        let result = self
            .change_group(
                &conversation_id,
                |secret, state| {
                    let member = state
                        .members
                        .iter()
                        .find(|member| ServiceId::from(member.aci) == service_id);
                    if let Some(member) = member {
                        Ok(groups::remove_member_change(secret, state, member.aci))
                    } else if state
                        .invited
                        .iter()
                        .any(|invited| invited.service_id == service_id)
                    {
                        Ok(groups::revoke_invites_change(secret, &[service_id]))
                    } else {
                        Err(groups::GroupError::NotMember)
                    }
                },
                vec![service_id],
                true,
                None,
            )
            .await;
        self.finish_group_change(&conversation_id, result, "Couldn't remove them.");
    }

    /// Makes a member an admin or not, like Signal-Desktop's
    /// `toggleAdmin`. Returns whether it worked.
    async fn set_group_admin(&self, conversation_id: &str, member: &str, admin: bool) -> bool {
        let Some(aci) = Aci::parse_from_service_id_string(member) else {
            return false;
        };
        let result = self
            .change_group(
                conversation_id,
                |secret, state| {
                    if state.members.iter().any(|member| member.aci == aci) {
                        Ok(groups::role_change(secret, aci, admin))
                    } else {
                        Err(groups::GroupError::NotMember)
                    }
                },
                Vec::new(),
                true,
                None,
            )
            .await;
        let done = result.is_ok();
        self.finish_group_change(conversation_id, result, "Couldn't change their role.");
        done
    }

    /// Takes back our request to join, through the group link like
    /// Signal-Desktop's `cancelJoinRequest`.
    async fn cancel_join_request(&self, conversation_id: &str, password: &[u8]) -> bool {
        let Some(us) = self
            .account()
            .and_then(|account| Aci::parse_from_service_id_string(&account.aci))
        else {
            return false;
        };
        let result = self
            .change_group(
                conversation_id,
                |secret, state| Ok(groups::answer_request_change(secret, state, us, false, us)),
                Vec::new(),
                false,
                Some(password),
            )
            .await;
        if let Err(error) = &result {
            log::error!("failed to cancel a request to join: {error}");
            self.push_error("Couldn't cancel the request.");
            return false;
        }
        if let Err(error) = self.store.clear_join_request(conversation_id) {
            log::error!("database error: {error}");
        }
        self.push_conversation(conversation_id);
        true
    }

    /// Accepts an invitation to a group like Signal-Desktop's
    /// `applyMessageRequestResponse` with ACCEPT, as ourselves when it
    /// was to our phone number.
    async fn accept_group_invite(&self, conversation_id: &str) {
        let Some(account) = self.account() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't join the group while offline.");
            return;
        };
        let by_number = self
            .store
            .invited_by_number(conversation_id)
            .unwrap_or_default();
        let result = async {
            let us = Aci::parse_from_service_id_string(&account.aci)
                .ok_or(groups::GroupError::Malformed("ACI"))?;
            let ours = groups::profile_key_credential(&chat, us, &account.profile_key).await?;
            self.change_group(
                conversation_id,
                |secret, _| Ok(groups::accept_invite_change(secret, ours, by_number)),
                Vec::new(),
                true,
                None,
            )
            .await
        }
        .await;
        self.finish_group_change(conversation_id, result, "Couldn't join the group.");
    }

    /// Lets someone who asked through the group link in, or not, like
    /// Signal-Desktop's `approvePendingApprovalRequest` and
    /// `denyPendingApprovalRequest`.
    async fn answer_join_request(self: Arc<Self>, conversation_id: String, member: String, approve: bool) {
        let (Some(requesting), Some(us)) = (
            Aci::parse_from_service_id_string(&member),
            self.account()
                .and_then(|account| Aci::parse_from_service_id_string(&account.aci)),
        ) else {
            return;
        };
        let result = self
            .change_group(
                &conversation_id,
                |secret, state| {
                    if state.requesting.iter().any(|request| request.aci == requesting) {
                        Ok(groups::answer_request_change(secret, state, requesting, approve, us))
                    } else {
                        Err(groups::GroupError::NotMember)
                    }
                },
                vec![requesting.into()],
                true,
                None,
            )
            .await;
        self.finish_group_change(&conversation_id, result, "Couldn't answer the request.");
    }

    /// Turns the group link on or off, like Signal-Desktop's
    /// `toggleGroupLink`, `setAccessControlAddFromInviteLinkSetting` and
    /// `refreshGroupLink`: a link turned on for the first time, or reset,
    /// gets a new password.
    async fn set_group_link(
        self: Arc<Self>,
        conversation_id: String,
        enabled: bool,
        approval: bool,
        reset: bool,
    ) {
        let result = self
            .change_group(
                &conversation_id,
                |_, state| {
                    let access = match (enabled, approval) {
                        (false, _) => groups::Access::Nobody,
                        (true, false) => groups::Access::Any,
                        (true, true) => groups::Access::Admin,
                    };
                    let password = (enabled
                        && (reset || state.invite_link_password.is_empty()))
                    .then(rand::random::<[u8; 16]>);
                    Ok(groups::link_change(
                        Some(access).filter(|access| *access != state.link_access),
                        password,
                    ))
                },
                Vec::new(),
                true,
                None,
            )
            .await;
        self.finish_group_change(&conversation_id, result, "Couldn't change the group link.");
    }

    /// What a group link leads to, for the join prompt; mirrors
    /// Signal-Desktop's `joinViaLink` up to its prompt.
    async fn load_group_link(self: Arc<Self>, url: String) {
        let link = self.group_link(&url).await;
        let (group, error) = match link {
            Ok(info) => (Some(info), None),
            Err(error) => (None, Some(error)),
        };
        self.queue.push(Event::GroupLink { url, group, error });
    }

    async fn group_link(&self, url: &str) -> Result<GroupLinkInfo, String> {
        let failed = || "failed".to_owned();
        let Some(SignalLink::Group {
            master_key,
            password,
        }) = link_previews::signal_link(url)
        else {
            return Err(failed());
        };
        let secret = groups::secret_params(&master_key).ok_or_else(failed)?;
        let conversation_id = groups::conversation_id(&secret);
        let (Some(chat), Some(account)) = (self.chat.read().await.clone(), self.account()) else {
            return Err(failed());
        };
        let info = groups::join_info(&chat, &self.store, &account, &master_key, &password)
            .await
            .map_err(|error| match error {
                groups::GroupError::Banned => "banned".to_owned(),
                groups::GroupError::Ended => "ended".to_owned(),
                groups::GroupError::NotMember | groups::GroupError::NotFound => {
                    "revoked".to_owned()
                }
                error => {
                    log::warn!("can't read a group link: {error}");
                    failed()
                }
            })?;
        if info.link_access == groups::Access::Nobody {
            return Err("revoked".to_owned());
        }
        let member = self
            .store
            .group(&conversation_id)
            .ok()
            .flatten()
            .is_some_and(|group| group.is_member);
        let avatar = info.avatar.and_then(|image| {
            self.store
                .write_temporary(&format!("group-link-{}.jpg", hex::encode(rand::random::<[u8; 8]>())), &image)
                .inspect_err(|error| log::warn!("can't keep a group link's avatar: {error}"))
                .ok()
                .map(|path| path.to_string_lossy().into_owned())
        });
        Ok(GroupLinkInfo {
            conversation_id,
            title: info.title,
            description: info.description,
            member_count: info.member_count,
            approval: info.link_access == groups::Access::Admin,
            requested: info.requested,
            member,
            avatar,
        })
    }

    /// Joins a group through its link, or asks the admins to let us in,
    /// like Signal-Desktop's `joinGroupV2ViaLink`. Either way the chat
    /// shows, and we share our profile there.
    async fn join_group(self: Arc<Self>, url: String) {
        let Some(SignalLink::Group {
            master_key,
            password,
        }) = link_previews::signal_link(&url)
        else {
            return;
        };
        let Some(secret) = groups::secret_params(&master_key) else {
            return;
        };
        let conversation_id = groups::conversation_id(&secret);
        let (Some(chat), Some(account)) = (self.chat.read().await.clone(), self.account()) else {
            self.push_error("Can't join the group while offline.");
            return;
        };
        let result = async {
            let info =
                groups::join_info(&chat, &self.store, &account, &master_key, &password).await?;
            let approval = info.link_access == groups::Access::Admin;
            let us = Aci::parse_from_service_id_string(&account.aci)
                .ok_or(groups::GroupError::Malformed("ACI"))?;
            let ours = groups::profile_key_credential(&chat, us, &account.profile_key).await?;
            self.store.ensure_group(&conversation_id, &master_key, info.revision)?;
            self.store.set_group_preview(&conversation_id, &info.title)?;
            if approval {
                self.store.set_join_request(&conversation_id, &password)?;
            }
            self.change_group(
                &conversation_id,
                |secret, _| Ok(groups::join_change(secret, ours, approval)),
                Vec::new(),
                !approval,
                Some(&password),
            )
            .await
        }
        .await;
        if let Err(error) = result {
            log::error!("failed to join a group: {error}");
            let _ = self.store.clear_join_request(&conversation_id);
            self.push_error("Couldn't join the group. Try again later.");
            return;
        }
        if let Err(error) = self.store.accept(&conversation_id) {
            log::error!("database error: {error}");
        }
        self.push_conversation(&conversation_id);
        self.queue.push(Event::GroupJoined { conversation_id });
    }

    /// Shows the group as it is now, or why changing it failed.
    fn finish_group_change(
        &self,
        conversation_id: &str,
        result: Result<(), groups::GroupError>,
        failed: &str,
    ) {
        match result {
            Ok(()) => self.push_info(conversation_id),
            Err(groups::GroupError::NotAllowed) => {
                self.push_error("Only admins can do this in this group.");
            }
            Err(error) => {
                log::error!("failed to change a group: {error}");
                self.push_error(failed);
            }
        }
    }

    /// Votes in a poll like Signal-Desktop's `enqueuePollVoteForSend`: the
    /// vote counts here at once, then goes to the chat and our devices.
    async fn vote_poll(self: Arc<Self>, message_id: i64, options: Vec<u32>) {
        let (Some(account), Ok(Some(message))) =
            (self.linked_account(), self.store.message(message_id))
        else {
            return;
        };
        let Some(author) = ServiceId::parse_from_service_id_string(&message.author) else {
            return;
        };
        let timestamp = now_millis();
        let count = self.store.our_vote_count(message_id).unwrap_or_default() + 1;
        let vote = polls::NewVote {
            voter: &account.aci,
            options: &options,
            count,
            timestamp,
            from_sync: false,
        };
        match self.store.apply_vote(message_id, &vote) {
            Ok(true) => self.push_message(message_id),
            Ok(false) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        }
        let data = proto::DataMessage {
            poll_vote: Some(proto::data_message::PollVote {
                target_author_aci_binary: Some(author.service_id_binary()),
                target_sent_timestamp: Some(message.sent_at),
                option_indexes: options,
                vote_count: Some(count),
            }),
            ..Default::default()
        };
        if let Err(error) = self.send_to_chat(&message.conversation_id, timestamp, data).await {
            log::warn!("failed to send a poll vote: {error}");
            self.push_error("Couldn't send your vote.");
        }
    }

    /// Ends a poll of ours, Signal-Desktop's `enqueuePollTerminateForSend`,
    /// with the notice it leaves.
    async fn end_poll(self: Arc<Self>, message_id: i64) {
        let (Some(account), Ok(Some(message))) =
            (self.linked_account(), self.store.message(message_id))
        else {
            return;
        };
        if !message.outgoing {
            return;
        }
        let question = match self.store.end_poll(message_id) {
            Ok(Some(question)) => question,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.push_message(message_id);
        let timestamp = now_millis();
        match self.store.insert_group_change(
            &message.conversation_id,
            &account.aci,
            account.device_id,
            timestamp,
            timestamp,
            &groups::GroupChange {
                actor: Some(account.aci.clone()),
                revision: 0,
                updates: vec![groups::GroupUpdate::PollEnded { question }],
            },
        ) {
            Ok(Some(notice)) => self.queue.push(Event::MessageAdded { message: notice }),
            Ok(None) => {}
            Err(error) => log::error!("database error: {error}"),
        }
        self.push_conversation(&message.conversation_id);
        let data = proto::DataMessage {
            poll_terminate: Some(proto::data_message::PollTerminate {
                target_sent_timestamp: Some(message.sent_at),
            }),
            ..Default::default()
        };
        if let Err(error) = self.send_to_chat(&message.conversation_id, timestamp, data).await {
            log::warn!("failed to end a poll: {error}");
            self.push_error("Couldn't end the poll.");
        }
    }

    /// Pins a message for `pin`'s seconds or for good, or unpins it
    /// without `pin`, here and for everyone in the chat. Mirrors
    /// Signal-Desktop's sendPinMessage and sendUnpinMessage; pinning
    /// leaves a notice.
    async fn pin_message(self: Arc<Self>, message_id: i64, pin: Option<Option<u32>>) {
        let (Some(account), Ok(Some(message))) =
            (self.linked_account(), self.store.message(message_id))
        else {
            return;
        };
        let conversation_id = message.conversation_id.clone();
        let allowed = !receiver::group_conversation(&conversation_id)
            || self
                .store
                .member_rights(&conversation_id, &account.aci)
                .ok()
                .flatten()
                .is_some_and(|rights| rights.can_pin);
        let Some(author) = Aci::parse_from_service_id_string(&message.author)
            .filter(|_| allowed && !message.service && !message.deleted)
        else {
            return;
        };
        let timestamp = now_millis();
        let target_author_aci_binary = Some(author.service_id_binary());
        let target_sent_timestamp = Some(message.sent_at);
        let changed = match pin {
            Some(duration) => {
                let expires_at = duration.map(|seconds| timestamp + u64::from(seconds) * 1000);
                self.store
                    .pin_message(message_id, &conversation_id, timestamp, expires_at)
                    .and_then(|pinned| {
                        if pinned {
                            self.wanted.expiry.notify_one();
                            let notice = self.store.insert_group_change(
                                &conversation_id,
                                &account.aci,
                                account.device_id,
                                timestamp,
                                timestamp,
                                &groups::GroupChange {
                                    actor: Some(account.aci.clone()),
                                    revision: 0,
                                    updates: vec![groups::GroupUpdate::Pinned {
                                        target_author: message.author.clone(),
                                        target_sent_at: message.sent_at,
                                    }],
                                },
                            )?;
                            if let Some(notice) = notice {
                                self.queue.push(Event::MessageAdded { message: notice });
                            }
                        }
                        Ok(pinned)
                    })
            }
            None => self.store.unpin_message(message_id),
        };
        match changed {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        }
        self.push_pins(&conversation_id);
        self.push_conversation(&conversation_id);
        use proto::data_message::pin_message::PinDuration;
        let data = match pin {
            Some(duration) => proto::DataMessage {
                pin_message: Some(proto::data_message::PinMessage {
                    target_author_aci_binary,
                    target_sent_timestamp,
                    pin_duration: Some(match duration {
                        Some(seconds) => PinDuration::PinDurationSeconds(seconds),
                        None => PinDuration::PinDurationForever(true),
                    }),
                }),
                ..Default::default()
            },
            None => proto::DataMessage {
                unpin_message: Some(proto::data_message::UnpinMessage {
                    target_author_aci_binary,
                    target_sent_timestamp,
                }),
                ..Default::default()
            },
        };
        if let Err(error) = self.send_to_chat(&conversation_id, timestamp, data).await {
            log::warn!("failed to send a pin: {error}");
            self.push_error(if pin.is_some() {
                "Couldn't pin the message for everyone."
            } else {
                "Couldn't unpin the message for everyone."
            });
        }
    }

    /// Sends a message that changes another, like a vote, to everyone in
    /// the chat and our other devices, with the chat's timer.
    async fn send_to_chat(
        &self,
        conversation_id: &str,
        timestamp: u64,
        mut data: proto::DataMessage,
    ) -> Result<(), SendError> {
        let outgoing = self
            .outgoing
            .lock()
            .expect("not poisoned")
            .clone()
            .ok_or(SendError::Offline)?;
        let chat = self.chat.read().await.clone().ok_or(SendError::Offline)?;
        let timer = self.store.conversation_timer(conversation_id)?;
        data.expire_timer = (timer.seconds > 0).then_some(timer.seconds);
        data.expire_timer_version = timer.version;
        let _queue = self.send_queue.lock().await;
        let destination = self.destination(&chat, conversation_id).await?;
        outgoing
            .send(&chat, &destination, timestamp, Outbound::Data(data))
            .await
    }

    fn push_info(&self, conversation_id: &str) {
        self.push_result(self.store.conversation_info(conversation_id), |info| {
            Event::Info { info }
        });
    }

    fn push_error(&self, message: impl Into<String>) {
        self.queue.push(Event::Error {
            message: message.into(),
        });
    }

    /// Removes a message here, as if it never existed.
    fn remove_message(&self, id: i64) {
        match self.store.delete_message(id) {
            Ok(Some(conversation_id)) => {
                self.queue.push(Event::MessageRemoved {
                    conversation_id: conversation_id.clone(),
                    message_id: id,
                });
                self.push_conversation(&conversation_id);
            }
            Ok(None) => {}
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// Deletes messages. Ones that never reached anyone vanish without a
    /// trace. Our recent messages can go for everyone, which leaves a
    /// notice; the rest are deleted here and on our other devices.
    /// Mirrors Signal-Desktop's `ts/util/deleteForEveryone.preload.ts` and
    /// `ts/util/deleteForMe.preload.ts`.
    async fn delete_messages(self: Arc<Self>, ids: Vec<i64>, for_everyone: bool) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let chat = self.chat.read().await.clone();
        let mut synced = Vec::new();
        for id in ids {
            // A call leaves the call history, on our other devices too.
            match self.store.call_for_message(id) {
                Ok(Some(call)) => {
                    self.clone().record_call(call).await;
                    continue;
                }
                Ok(None) => {}
                Err(error) => log::error!("database error: {error}"),
            }
            let message = match self.store.stored_message(id) {
                Ok(Some(message)) => message,
                Ok(None) => continue,
                Err(error) => {
                    log::error!("database error: {error}");
                    continue;
                }
            };
            let never_sent = message.outgoing
                && matches!(
                    message.status,
                    messages::MessageStatus::Failed | messages::MessageStatus::Sending
                );
            if never_sent {
                self.remove_message(id);
                continue;
            }
            let age = now_millis().saturating_sub(message.sent_at);
            let deletable = for_everyone && !message.service && !message.deleted;
            let everyone = deletable && message.outgoing && age <= DELETE_FOR_EVERYONE_MAX_AGE;
            // Signal-Desktop's canSendDeleteForEveryone: a group's admins
            // may delete anyone's message, within a day.
            let admin = deletable
                && !message.outgoing
                && receiver::group_conversation(&message.conversation_id)
                && age <= pins::ADMIN_DELETE_MAX_AGE
                && self
                    .linked_account()
                    .and_then(|account| {
                        self.store
                            .member_rights(&message.conversation_id, &account.aci)
                            .ok()
                            .flatten()
                    })
                    .is_some_and(|rights| rights.admin);
            if everyone || admin {
                let Some(chat) = &chat else {
                    self.push_error("Can't delete for everyone while offline.");
                    continue;
                };
                let result = async {
                    let destination = self.destination(chat, &message.conversation_id).await?;
                    let data = if admin {
                        proto::DataMessage {
                            admin_delete: Some(proto::data_message::AdminDelete {
                                target_author_aci_binary: Aci::parse_from_service_id_string(
                                    &message.author,
                                )
                                .map(|aci| aci.service_id_binary()),
                                target_sent_timestamp: Some(message.sent_at),
                            }),
                            ..Default::default()
                        }
                    } else {
                        proto::DataMessage {
                            delete: Some(proto::data_message::Delete {
                                target_sent_timestamp: Some(message.sent_at),
                            }),
                            ..Default::default()
                        }
                    };
                    outgoing
                        .send(chat, &destination, now_millis(), Outbound::Data(data))
                        .await
                }
                .await;
                let deleted = result.map_err(|error| error.to_string()).and_then(|()| {
                    let deleted = match self.linked_account().filter(|_| admin) {
                        Some(account) => self.store.mark_deleted_by(id, &account.aci),
                        None => self.store.mark_deleted(id),
                    };
                    deleted.map_err(|error| error.to_string())
                });
                match deleted {
                    Ok(()) => {
                        // Never to be sent again on request.
                        if message.outgoing
                            && let Err(error) = self.store.forget_sent(message.sent_at)
                        {
                            log::error!("database error: {error}");
                        }
                        self.push_message(id);
                        self.push_conversation(&message.conversation_id);
                        // It's unpinned, if it was.
                        self.push_pins(&message.conversation_id);
                    }
                    Err(error) => {
                        log::error!("failed to delete a message for everyone: {error}");
                        self.push_error("Couldn't delete the message for everyone.");
                    }
                }
                continue;
            }
            synced.push((
                conversation_identifier(&message.conversation_id),
                message.author.clone(),
                message.sent_at,
            ));
            self.remove_message(id);
        }
        if !synced.is_empty()
            && let Some(chat) = &chat
            && let Err(error) = outgoing.send_delete_sync(chat, &synced).await
        {
            log::warn!("failed to sync deleted messages to our devices: {error}");
        }
    }

    /// Deletes a chat's messages here, then tells our other devices.
    /// Mirrors Signal-Desktop's `destroyMessagesInner` in
    /// `ts/models/conversations.preload.ts`.
    async fn delete_conversation(self: Arc<Self>, conversation_id: String, keep_in_list: bool) {
        let named = |messages: Vec<messages::AddressableMessage>| {
            messages
                .into_iter()
                .map(|message| (message.author, message.sent_at))
                .collect::<Vec<_>>()
        };
        let recent = match self
            .store
            .addressable_messages(&conversation_id, DELETE_SYNC_MESSAGES, false)
        {
            Ok(recent) => recent,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let lasting = if recent.iter().any(|message| message.disappearing) {
            self.store
                .addressable_messages(&conversation_id, DELETE_SYNC_MESSAGES, true)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Err(error) =
            self.store
                .delete_conversation_messages(&conversation_id, None, keep_in_list)
        {
            log::error!("failed to delete a chat: {error}");
            self.push_error("Couldn't delete the messages.");
            return;
        }
        self.push_conversation(&conversation_id);
        self.queue.push(Event::ConversationCleared {
            conversation_id: conversation_id.clone(),
        });

        // A cleared chat with nothing the phone could find stays as it is
        // there; Signal has no way to say "keep it" for that.
        if recent.is_empty() && keep_in_list {
            return;
        }
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let Some(chat) = self.chat.read().await.clone() else {
            log::warn!("offline, not syncing a deleted chat");
            return;
        };
        if let Err(error) = outgoing
            .send_conversation_delete_sync(
                &chat,
                conversation_identifier(&conversation_id),
                &named(recent),
                &named(lasting),
                !keep_in_list,
            )
            .await
        {
            log::warn!("failed to sync a deleted chat to our devices: {error}");
        }
    }

    /// Exports a chat; one export runs at a time. Mirrors what tdesktop's
    /// export/export_controller.cpp does for a single chat.
    async fn export_chat(
        self: Arc<Self>,
        conversation_id: String,
        directory: PathBuf,
        options: export::Options,
    ) {
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut running = self.export.lock().expect("not poisoned");
            if running.is_some() {
                self.queue.push(Event::ExportFailed {
                    conversation_id,
                    reason: "Another export is still running.".into(),
                });
                return;
            }
            *running = Some(cancelled.clone());
        }
        let result = self
            .clone()
            .run_export(&conversation_id, directory, options, cancelled)
            .await;
        *self.export.lock().expect("not poisoned") = None;
        match result {
            Ok(exported) => self.queue.push(Event::ExportFinished {
                conversation_id,
                path: exported.main.to_string_lossy().into_owned(),
                folder: exported.folder.to_string_lossy().into_owned(),
                files: exported.files,
                size: exported.size,
            }),
            Err(export::ExportError::Cancelled) => {}
            Err(error) => {
                log::error!("failed to export a chat: {error}");
                self.queue.push(Event::ExportFailed {
                    conversation_id,
                    reason: error.to_string(),
                });
            }
        }
    }

    async fn run_export(
        self: Arc<Self>,
        conversation_id: &str,
        directory: PathBuf,
        options: export::Options,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<export::Exported, export::ExportError> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        const PARALLEL: usize = 3;
        let database = |error: store::StoreError| std::io::Error::other(error.to_string());
        let conversation = self
            .store
            .conversation(conversation_id)
            .map_err(database)?
            .ok_or_else(|| std::io::Error::other("the chat is gone"))?;
        let mut messages = self
            .store
            .messages(conversation_id, None, u32::MAX)
            .map_err(database)?;
        // A view-once photo or video never leaves as a file.
        for message in &mut messages {
            if message.view_once {
                message.attachments.clear();
                message.body = "View-once media".to_owned();
            }
        }

        // Files we never downloaded come first, like Telegram's export
        // downloads what it includes.
        let missing: Vec<i64> = messages
            .iter()
            .flat_map(|message| &message.attachments)
            .filter(|attachment| attachment.path.is_none() && options.skip(attachment).is_none())
            .map(|attachment| attachment.id)
            .collect();
        let progress = |step, done: usize, total: usize| Event::ExportProgress {
            conversation_id: conversation_id.to_owned(),
            step,
            done: done as u32,
            total: total as u32,
        };
        if !missing.is_empty() {
            let total = missing.len();
            let done = &AtomicUsize::new(0);
            let (shared, stop, progress) = (&self, &*cancelled, &progress);
            shared.queue.push(progress(ExportStep::Downloading, 0, total));
            futures::stream::iter(missing)
                .for_each_concurrent(PARALLEL, |id| async move {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    match shared.store.claim_download(id) {
                        Ok(Some(attempts)) => shared.download_attachment(id, attempts).await,
                        Ok(None) => {}
                        Err(error) => log::error!("database error: {error}"),
                    }
                    let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                    shared.queue.push(progress(ExportStep::Downloading, done, total));
                })
                .await;
            if cancelled.load(Ordering::Relaxed) {
                return Err(export::ExportError::Cancelled);
            }
            messages = self
                .store
                .messages(conversation_id, None, u32::MAX)
                .map_err(database)?;
        }

        let account = self.linked_account();
        let our_aci = account.map(|account| account.aci).unwrap_or_default();
        let chat = export::Chat {
            id: conversation_id.to_owned(),
            title: conversation.title.clone(),
            kind: if conversation_id == our_aci {
                export::ChatKind::NoteToSelf
            } else if conversation.kind == messages::ConversationKind::Group {
                export::ChatKind::Group
            } else {
                export::ChatKind::Direct
            },
        };
        let our_name = self
            .store
            .item::<SelfProfile>(SELF_PROFILE_ITEM)
            .ok()
            .flatten()
            .and_then(|profile| profile.name)
            .unwrap_or_else(|| "You".to_owned());
        let shared = self.clone();
        let conversation_id = conversation_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let names = std::cell::RefCell::new(std::collections::HashMap::new());
            let name = |id: &str| -> String {
                if id == our_aci {
                    return our_name.clone();
                }
                names
                    .borrow_mut()
                    .entry(id.to_owned())
                    .or_insert_with(|| shared.store.display_name(id))
                    .clone()
            };
            let mut report = |progress: export::Progress| {
                let (step, done, total) = match progress {
                    export::Progress::Files { done, total } => (ExportStep::Copying, done, total),
                    export::Progress::Messages { done, total } => {
                        (ExportStep::Writing, done, total)
                    }
                };
                // Every file would be too many events for big chats.
                if done == total || done % 20 == 0 || step == ExportStep::Writing {
                    shared.queue.push(Event::ExportProgress {
                        conversation_id: conversation_id.clone(),
                        step,
                        done: done as u32,
                        total: total as u32,
                    });
                }
            };
            let reader = shared.store.file_reader();
            let read = |path: &std::path::Path| {
                reader.read(path).map_err(|error| match error {
                    local_files::FileError::Io(error) => error,
                    error => std::io::Error::other(error),
                })
            };
            export::write(
                &directory,
                &chat,
                &messages,
                &options,
                &name,
                &read,
                &mut report,
                &|| cancelled.load(Ordering::Relaxed),
            )
        })
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?
    }

    fn cancel_export(&self) {
        if let Some(cancelled) = self.export.lock().expect("not poisoned").as_ref() {
            cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Reacts to a message, replacing our earlier reaction, or takes it
    /// back. It shows right away and is undone if it can't be sent.
    /// Mirrors Signal-Desktop's `ts/reactions/enqueueReactionForSend.preload.ts`.
    async fn react(self: Arc<Self>, id: i64, emoji: Option<String>) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let message = match self.store.stored_message(id) {
            Ok(Some(message)) => message,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let never_sent = message.outgoing
            && matches!(
                message.status,
                messages::MessageStatus::Failed | messages::MessageStatus::Sending
            );
        if message.service || message.deleted || never_sent {
            return;
        }
        let previous = self.store.own_reaction(id).ok().flatten();
        // Taking a reaction back names the emoji being taken back.
        let (sent_emoji, remove) = match (&emoji, &previous) {
            (Some(emoji), _) => (emoji.clone(), false),
            (None, Some(previous)) => (previous.clone(), true),
            (None, None) => return,
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't react while offline.");
            return;
        };
        let local_aci = self.store.local_aci();
        let timestamp = now_millis();
        let applied = self
            .store
            .set_reaction(id, &local_aci, emoji.as_deref(), timestamp);
        if let Err(error) = applied {
            log::error!("database error: {error}");
            return;
        }
        self.push_message(id);

        let result = async {
            let destination = self.destination(&chat, &message.conversation_id).await?;
            let data = proto::DataMessage {
                reaction: Some(proto::data_message::Reaction {
                    emoji: Some(sent_emoji),
                    remove: Some(remove),
                    target_author_aci: Some(message.author.clone()),
                    target_sent_timestamp: Some(message.sent_at),
                    ..Default::default()
                }),
                ..Default::default()
            };
            outgoing
                .send(&chat, &destination, timestamp, Outbound::Data(data))
                .await
        }
        .await;
        if let Err(error) = result {
            log::error!("failed to send a reaction: {error}");
            let restored = self.store.set_reaction(
                id,
                &local_aci,
                previous.as_deref(),
                timestamp,
            );
            if let Err(error) = restored {
                log::error!("database error: {error}");
            }
            self.push_message(id);
            self.push_error("Couldn't send the reaction.");
        }
    }

    /// Sends a new version of one of our messages. Mirrors Signal-Desktop's
    /// `ts/util/sendEditedMessage.preload.ts`.
    async fn edit_message(
        self: Arc<Self>,
        id: i64,
        body: String,
        ranges: Vec<BodyRange>,
        preview: Option<OutgoingPreview>,
    ) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let message = match self.store.stored_message(id) {
            Ok(Some(message)) => message,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let note_to_self = self
            .account()
            .is_some_and(|account| account.aci == message.conversation_id);
        let editable = message.outgoing
            && !message.service
            && !message.deleted
            && !message.unsupported
            && !matches!(
                message.status,
                messages::MessageStatus::Failed | messages::MessageStatus::Sending
            )
            && (note_to_self
                || (now_millis().saturating_sub(message.sent_at) <= EDIT_MAX_AGE
                    && message.edit_count < MAX_EDITS));
        if !editable {
            self.push_error("This message can't be edited anymore.");
            return;
        } else if body.len() > long_text::MAX_TEXT_BYTES {
            self.push_error("Message body is too long.");
            return;
        }
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't edit messages while offline.");
            return;
        };
        let attachments: Vec<proto::AttachmentPointer> = match self.store.attachment_pointers(id) {
            Ok(pointers) => pointers
                .iter()
                .filter_map(|pointer| proto::AttachmentPointer::decode(pointer.as_slice()).ok())
                .collect(),
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        // The composer's preview: the message's own as it was, a new one
        // or none, as Signal-Desktop's sendEditedMessage takes it.
        let had_preview = match self.store.link_preview_to_send(id) {
            Ok(preview) => preview,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let had_one = had_preview.is_some();
        let keep = preview.as_ref().is_some_and(|staged| staged.existing);
        let (preview, upload) = match preview {
            Some(staged) if staged.existing => (
                had_preview
                    .filter(|preview| preview.url == staged.url && body.contains(&preview.url)),
                None,
            ),
            Some(staged) => match self.outgoing_preview(&body, staged) {
                Some(PreviewUpload { preview, image }) => (Some(preview), image),
                None => (None, None),
            },
            None => (None, None),
        };
        // A new preview takes the place of the message's once it's sent.
        let new_preview = !keep && preview.is_some();
        let uploaded_image = upload.as_ref().map(|upload| upload.attachment.clone());
        // The edit keeps the timer the message was sent with.
        let expire_timer = match self.store.message(id) {
            Ok(found) => found.map(|found| found.expire_timer).unwrap_or_default(),
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let timestamp = now_millis();
        let result = async {
            let destination = self.destination(&chat, &message.conversation_id).await?;
            let image = match upload {
                Some(upload) => Some(self.upload(&chat, upload).await?),
                None => preview
                    .as_ref()
                    .and_then(|preview| preview.image.as_ref())
                    .and_then(|image| image.pointer.as_deref())
                    .and_then(|pointer| proto::AttachmentPointer::decode(pointer).ok()),
            };
            let (sent_body, long_text) = self.long_body(&chat, &body).await?;
            let data = proto::DataMessage {
                body: Some(sent_body),
                body_ranges: ranges.iter().map(BodyRange::to_proto).collect(),
                attachments: long_text.into_iter().chain(attachments).collect(),
                expire_timer: (expire_timer > 0).then_some(expire_timer),
                preview: preview
                    .iter()
                    .map(|preview| link_previews::to_proto(preview, image.clone()))
                    .collect(),
                ..Default::default()
            };
            outgoing
                .send(
                    &chat,
                    &destination,
                    timestamp,
                    Outbound::Edit {
                        target: message.sent_at,
                        data,
                    },
                )
                .await?;
            Ok::<_, SendError>(image)
        }
        .await;
        match result {
            Ok(image) => {
                if let Err(error) = self.store.edit_message(id, &body, &ranges, timestamp) {
                    log::error!("database error: {error}");
                }
                // A long text the phone sent it with is no longer its text.
                if let Err(error) = self.store.replace_long_text(id, None) {
                    log::error!("database error: {error}");
                }
                let changed = new_preview || (had_one && preview.is_none());
                let replaced = if new_preview {
                    // Our copy of the new picture, now that it's sent.
                    let image = uploaded_image.zip(image).map(|(attachment, pointer)| {
                        NewAttachment {
                            pointer: Some(pointer.encode_to_vec()),
                            state: AttachmentState::Ready,
                            ..attachment
                        }
                    });
                    preview.map(|preview| NewLinkPreview { image, ..preview })
                } else {
                    None
                };
                if changed
                    && let Err(error) = self.store.replace_link_preview(id, replaced.as_ref())
                {
                    log::error!("database error: {error}");
                }
                self.push_message(id);
                self.push_conversation(&message.conversation_id);
            }
            Err(error) => {
                log::error!("failed to edit a message: {error}");
                if let Some(file) = uploaded_image.and_then(|image| image.file) {
                    self.store.remove_file(&file);
                }
                self.push_error("Couldn't edit the message.");
            }
        }
    }

    fn push_message(&self, id: i64) {
        match self.store.message(id) {
            Ok(Some(message)) => self.queue.push(Event::MessageUpdated { message }),
            Ok(None) => {}
            Err(error) => log::error!("database error: {error}"),
        }
    }

    /// Downloads queued attachments, a few at a time, whenever woken.
    /// Deletes disappearing messages when their time is up, sleeping until
    /// the next one is due or a countdown starts.
    async fn expire_messages(self: Arc<Self>) {
        if let Err(error) = self.store.start_pending_expiries(now_millis()) {
            log::error!("database error: {error}");
        }
        loop {
            // Pins that run out go the same way.
            let next = match (self.store.next_expiry(), self.store.next_pin_expiry()) {
                (Ok(message), Ok(pin)) => message.into_iter().chain(pin).min(),
                (Err(error), _) | (_, Err(error)) => {
                    log::error!("database error: {error}");
                    None
                }
            };
            let Some(next) = next else {
                self.wanted.expiry.notified().await;
                continue;
            };
            let wait = std::time::Duration::from_millis(next.saturating_sub(now_millis()));
            if !wait.is_zero() {
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = self.wanted.expiry.notified() => continue,
                }
            }
            let expired = match self.store.expired_messages(now_millis()) {
                Ok(expired) => expired,
                Err(error) => {
                    log::error!("database error: {error}");
                    continue;
                }
            };
            let mut conversations = match self.store.expire_pins(now_millis()) {
                Ok(conversations) => conversations,
                Err(error) => {
                    log::error!("database error: {error}");
                    Vec::new()
                }
            };
            for message_id in expired {
                match self.store.delete_message(message_id) {
                    Ok(Some(conversation_id)) => {
                        self.queue.push(Event::MessageRemoved {
                            conversation_id: conversation_id.clone(),
                            message_id,
                        });
                        if !conversations.contains(&conversation_id) {
                            conversations.push(conversation_id);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => log::error!("database error: {error}"),
                }
            }
            for conversation_id in conversations {
                self.push_conversation(&conversation_id);
                self.push_pins(&conversation_id);
            }
        }
    }

    /// What's kept only so long goes while Shingo runs too, not just when
    /// it starts: sent messages kept for retry requests, and view-once
    /// media left unopened.
    async fn sweep(self: Arc<Self>) {
        loop {
            tokio::time::sleep(SWEEP_INTERVAL).await;
            let now = now_millis();
            if let Err(error) = self.store.prune_send_log(now.saturating_sub(send_log::MAX_AGE)) {
                log::error!("database error: {error}");
            }
            match self
                .store
                .erase_expired_view_once(now.saturating_sub(view_once::MAX_AGE))
            {
                Ok(erased) => {
                    for id in erased {
                        self.push_message(id);
                    }
                }
                Err(error) => log::error!("database error: {error}"),
            }
        }
    }

    /// Sends again what someone's device couldn't decrypt, when we still
    /// have it and they're still in its group; Signal-Desktop's
    /// `onRetryRequest`.
    async fn answer_retry_requests(self: Arc<Self>) {
        loop {
            self.wanted.resend.notified().await;
            let requests = std::mem::take(&mut *self.wanted.resends.lock().expect("not poisoned"));
            let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
                continue;
            };
            let Some(chat) = self.chat.read().await.clone() else {
                continue;
            };
            for (requester, timestamp) in requests {
                // However long it's kept, like Signal-Desktop's
                // retryRespondMaxAge check.
                if now_millis().saturating_sub(timestamp) > send_log::MAX_AGE {
                    log::info!("not sending again a message older than two weeks");
                    continue;
                }
                let sent = match self.store.sent_to(&requester, timestamp) {
                    Ok(Some(sent)) => sent,
                    Ok(None) => {
                        log::info!("asked to send again a message we no longer have");
                        continue;
                    }
                    Err(error) => {
                        log::error!("database error: {error}");
                        continue;
                    }
                };
                let Some(recipient) = ServiceId::parse_from_service_id_string(&requester) else {
                    continue;
                };
                let group = self.store.group(&sent.conversation_id).ok().flatten();
                if group
                    .as_ref()
                    .is_some_and(|group| !group.members.contains(&requester))
                {
                    log::info!("not sending a message again to someone who left its group");
                    continue;
                }
                let master_key = group.map(|group| group.master_key);
                let _queue = self.send_queue.lock().await;
                if let Err(error) = outgoing
                    .resend(&chat, recipient, timestamp, sent, master_key.as_deref())
                    .await
                {
                    log::warn!("failed to send a message again: {error}");
                }
            }
        }
    }

    /// Tells the UI a chat's pinned messages.
    fn push_pins(&self, conversation_id: &str) {
        self.push_result(
            self.store.pinned_messages(conversation_id, now_millis()),
            |pins| Event::PinnedMessages {
                conversation_id: conversation_id.to_owned(),
                pins,
            },
        );
    }

    /// Marks a contact's safety number verified or not, and tells our
    /// other devices.
    async fn set_verified(self: Arc<Self>, conversation_id: String, verified: bool) {
        let notice = match self
            .store
            .set_verified(&conversation_id, verified, false, now_millis())
        {
            Ok(notice) => notice,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        if let Some(message) = notice {
            self.queue.push(Event::MessageAdded { message });
        }
        self.push_conversation(&conversation_id);
        self.push_safety_number(&conversation_id);

        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let (Ok(Some((key, state))), Some(contact)) = (
            self.store.identity(&conversation_id),
            ServiceId::parse_from_service_id_string(&conversation_id),
        ) else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        if let Err(error) = outgoing
            .send_verified_sync(&chat, contact, &key.serialize(), state.proto())
            .await
        {
            log::warn!("failed to sync the verification to our devices: {error}");
        }
    }

    /// Blocks or unblocks someone here and tells our other devices, like
    /// Signal-Desktop's `blockConversation` and `acceptConversation`.
    async fn set_blocked(self: Arc<Self>, conversation_id: String, blocked: bool) {
        use proto::sync_message::message_request_response::Type;
        if let Err(error) = self.store.set_blocked(&conversation_id, blocked) {
            log::error!("database error: {error}");
            return;
        }
        self.push_conversation(&conversation_id);
        let response = if blocked { Type::Block } else { Type::Accept };
        self.sync_message_request_response(&conversation_id, response)
            .await;
        // Blocking a group leaves it, Signal's "Block and Leave".
        if blocked {
            self.leave_group_if_in(&conversation_id).await;
        }
    }

    /// Leaves a group we're in or invited to; nothing for anything else.
    async fn leave_group_if_in(&self, conversation_id: &str) {
        let inside = self
            .store
            .group(conversation_id)
            .ok()
            .flatten()
            .is_some_and(|group| group.is_member || group.invited);
        if inside {
            self.leave_group(conversation_id).await;
        }
    }

    /// Answers a message request like Signal-Desktop's
    /// applyMessageRequestResponse: accepting shares our profile there
    /// and sends a person our profile key, blocking blocks, and deleting
    /// removes the chat; our other devices learn the answer.
    async fn answer_message_request(
        self: Arc<Self>,
        conversation_id: String,
        answer: MessageRequestAnswer,
    ) {
        use proto::sync_message::message_request_response::Type;
        // Blocking or deleting a group's request leaves it first, like
        // Signal-Desktop's "Block and Leave" and "Delete and Leave".
        if !matches!(answer, MessageRequestAnswer::Accept) {
            self.leave_group_if_in(&conversation_id).await;
        }
        // Accepting an invitation joins the group.
        if matches!(answer, MessageRequestAnswer::Accept)
            && self
                .store
                .group(&conversation_id)
                .ok()
                .flatten()
                .is_some_and(|group| group.invited)
        {
            self.accept_group_invite(&conversation_id).await;
        }
        let (stored, response) = match answer {
            MessageRequestAnswer::Accept => (self.store.accept(&conversation_id), Type::Accept),
            MessageRequestAnswer::Block => {
                (self.store.set_blocked(&conversation_id, true), Type::Block)
            }
            MessageRequestAnswer::Delete => (
                self.store
                    .delete_conversation_messages(&conversation_id, None, false),
                Type::Delete,
            ),
        };
        if let Err(error) = stored {
            log::error!("database error: {error}");
            self.push_error("Couldn't answer the message request.");
            return;
        }
        self.push_conversation(&conversation_id);
        if matches!(answer, MessageRequestAnswer::Delete) {
            self.queue.push(Event::ConversationCleared {
                conversation_id: conversation_id.clone(),
            });
        }
        self.sync_message_request_response(&conversation_id, response)
            .await;
        let outgoing = self.outgoing.lock().expect("not poisoned").clone();
        if matches!(answer, MessageRequestAnswer::Accept)
            && let Some(person) = ServiceId::parse_from_service_id_string(&conversation_id)
            && let Some(outgoing) = outgoing
            && let Some(chat) = self.chat.read().await.clone()
        {
            let _queue = self.send_queue.lock().await;
            if let Err(error) = outgoing.send_profile_key(&chat, person).await {
                log::warn!("failed to send our profile key: {error}");
            }
        }
    }

    /// Reports someone's newest messages as spam, and blocks them if
    /// `block`. Mirrors Signal-Desktop's `reportSpam`, `blockAndReportSpam`
    /// and `reportSpamJobQueue`.
    async fn report_spam(self: Arc<Self>, conversation_id: String, block: bool) {
        use proto::sync_message::message_request_response::Type;
        if block {
            if let Err(error) = self.store.set_blocked(&conversation_id, true) {
                log::error!("database error: {error}");
                return;
            }
            self.push_conversation(&conversation_id);
        }
        let response = if block { Type::BlockAndSpam } else { Type::Spam };
        self.sync_message_request_response(&conversation_id, response)
            .await;

        #[derive(Serialize)]
        struct Report {
            #[serde(skip_serializing_if = "Option::is_none")]
            token: Option<String>,
        }
        let (token, guids) = match self.store.spam_report(&conversation_id) {
            Ok(report) => report,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        if guids.is_empty() {
            // Messages from before we kept their GUIDs can't be reported.
            log::info!("no messages to report as spam");
            return;
        }
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        use base64::Engine as _;
        let report = Report {
            token: token.map(|token| base64::engine::general_purpose::STANDARD.encode(token)),
        };
        for guid in guids {
            let path = format!(
                "/v1/messages/report/{}/{}",
                attachments::encode_component(&conversation_id),
                attachments::encode_component(&guid)
            );
            let result: Result<serde::de::IgnoredAny, _> = net::send_json(
                &*chat,
                http::Method::POST,
                &path,
                http::HeaderMap::new(),
                &report,
            )
            .await;
            if let Err(error) = result {
                log::warn!("failed to report a message as spam: {error}");
            }
        }
    }

    async fn send_call_signal(
        self: Arc<Self>,
        peer: String,
        call_id: i64,
        device: Option<u32>,
        signal: calls::Signal,
    ) {
        let sent = async {
            let destination = ServiceId::parse_from_service_id_string(&peer)?;
            let outgoing = self.outgoing.lock().expect("not poisoned").clone()?;
            let chat = self.chat.read().await.clone()?;
            let (message, urgent) = calls::to_proto(call_id, device, &signal);
            // Not behind the send queue: a call can't wait for an upload.
            match outgoing
                .send_call_message(&chat, destination, message, urgent)
                .await
            {
                Ok(()) => Some(()),
                Err(error) => {
                    log::warn!("failed to send call signaling: {error}");
                    None
                }
            }
        }
        .await
        .is_some();
        self.queue.push(Event::CallSignalSent { call_id, sent });
    }

    /// Applies a call event from here to the history, and tells our other
    /// devices when that's something they keep too.
    async fn record_call(self: Arc<Self>, details: call_history::CallEventDetails) {
        let update = match self.store.apply_call_event(&details) {
            Ok(update) => update,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.push_call_update(&details.peer_id, &update);
        let Some(sync) = update.sync else {
            return;
        };
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        if let Err(error) = outgoing.send_call_event_sync(&chat, sync).await {
            log::warn!("failed to sync a call to our devices: {error}");
        }
    }

    fn push_call_update(&self, peer_id: &str, update: &call_history::CallUpdate) {
        if let Some(message) = &update.added {
            self.queue.push(Event::MessageAdded {
                message: message.clone(),
            });
        }
        if let Some(message) = &update.updated {
            self.queue.push(Event::MessageUpdated {
                message: message.clone(),
            });
        }
        if let Some(message_id) = update.removed {
            self.queue.push(Event::MessageRemoved {
                conversation_id: peer_id.to_owned(),
                message_id,
            });
        }
        if update.added.is_some() || update.updated.is_some() || update.removed.is_some() {
            self.push_conversation(peer_id);
        }
    }

    /// Fans a group call's message out to each recipient, as Shingo has
    /// no sender keys yet. One to us alone goes to our other devices, as
    /// when a group's ring was answered here.
    async fn send_call_opaque(
        self: Arc<Self>,
        recipients: Vec<ByteBuf>,
        group_id: Option<ByteBuf>,
        data: ByteBuf,
        urgent: bool,
    ) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let to_group = group_id.is_some();
        let destinations: Vec<ServiceId> = recipients
            .iter()
            .filter_map(|recipient| Aci::parse_from_service_id_binary(recipient))
            .map(ServiceId::from)
            .collect();
        // A group's call messages go like its other messages, with our
        // sender key, to everyone or to those RingRTC names; Signal-
        // Desktop's handleSendCallMessageToGroup.
        let mut group = None;
        if let Some(group_id) = group_id {
            let conversation_id = groups::conversation_id_of(&group_id);
            match self.destination(&chat, &conversation_id).await {
                Ok(destination @ Destination::Group { .. }) => group = Some(destination),
                Ok(Destination::Direct(_)) => {}
                Err(error) => {
                    log::warn!("no recipients for a group call message: {error}");
                    return;
                }
            }
        }
        let us = self.store.local_aci();
        use proto::call_message::opaque::Urgency;
        let message = proto::CallMessage {
            opaque: Some(proto::call_message::Opaque {
                data: Some(data.into_vec()),
                urgency: Some(if urgent {
                    Urgency::HandleImmediately
                } else {
                    Urgency::Droppable
                }
                .into()),
            }),
            ..Default::default()
        };
        if let Some(Destination::Group {
            master_key,
            revision,
            members,
            change,
        }) = group
        {
            let recipients = if destinations.is_empty() {
                members.clone()
            } else {
                destinations
            };
            let destination = Destination::Group {
                master_key,
                revision,
                members: recipients,
                change,
            };
            if let Err(error) = outgoing
                .send_call_message_to_group(&chat, &destination, message, urgent)
                .await
            {
                log::warn!("failed to send a group call message: {error}");
            }
            return;
        }
        for destination in destinations {
            if to_group && destination.service_id_string() == us {
                continue;
            }
            if let Err(error) = outgoing
                .send_call_message(&chat, destination, message.clone(), urgent)
                .await
            {
                log::warn!("failed to send a group call message: {error}");
            }
        }
    }

    /// Mirrors Signal-Desktop's `#getGroupCallMembers` and
    /// `fetchMembershipProof`.
    async fn group_call_auth(self: Arc<Self>, conversation_id: String, with_proof: bool) {
        let Ok(Some(group)) = self.store.group(&conversation_id) else {
            log::warn!("group call auth for an unknown group");
            return;
        };
        let Some(secret) = groups::secret_params(&group.master_key) else {
            log::warn!("group call auth for a group without a master key");
            return;
        };
        let members = group
            .members
            .iter()
            .filter_map(|member| Aci::parse_from_service_id_string(member))
            .map(|aci| {
                let (user_id, member_id) = groups::call_member(&secret, aci);
                GroupCallMember {
                    user_id: ByteBuf::from(user_id),
                    member_id: ByteBuf::from(member_id),
                }
            })
            .collect();
        let proof = if with_proof {
            async {
                let Some(account) = self.account() else {
                    log::warn!("no group call token without an account");
                    return None;
                };
                let Some(chat) = self.chat.read().await.clone() else {
                    log::warn!("no group call token while offline");
                    return None;
                };
                match groups::call_token(&chat, &self.store, &account, &secret).await {
                    Ok(token) => {
                        log::info!("got a group call token");
                        Some(ByteBuf::from(token.into_bytes()))
                    }
                    Err(error) => {
                        log::warn!("failed to get a group call token: {error}");
                        None
                    }
                }
            }
            .await
        } else {
            None
        };
        self.queue.push(Event::GroupCallAuth {
            conversation_id,
            group_id: ByteBuf::from(secret.get_group_identifier().to_vec()),
            with_proof,
            proof,
            members,
        });
    }

    async fn send_group_call_update(self: Arc<Self>, conversation_id: String, era_id: Option<String>) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let destination = match self.destination(&chat, &conversation_id).await {
            Ok(destination) => destination,
            Err(error) => {
                log::warn!("can't tell the group about its call: {error}");
                return;
            }
        };
        let data = proto::DataMessage {
            group_call_update: Some(proto::data_message::GroupCallUpdate { era_id }),
            ..Default::default()
        };
        if let Err(error) = outgoing
            .send(&chat, &destination, now_millis(), Outbound::Data(data))
            .await
        {
            log::warn!("failed to tell the group about its call: {error}");
        }
    }

    fn push_call_links(&self) {
        self.push_result(self.store.call_links(), |links| Event::CallLinks { links });
    }

    /// Mirrors Signal-Desktop's `getCallLinkAuthCredentialPresentation`
    /// and, for creating, the credential request of `createCallLink`.
    async fn call_link_auth(self: Arc<Self>, room_id: String, root_key: Vec<u8>, create: bool) {
        let mut presentation = None;
        let mut public_params = None;
        let account = self.account();
        let aci = account
            .as_ref()
            .and_then(|account| Aci::parse_from_service_id_string(&account.aci));
        if let (Some(account), Some(aci), Some(chat)) = (account, aci, self.chat.read().await.clone()) {
            if create {
                match hex::decode(&room_id) {
                    Ok(room) => {
                        match call_links::create_presentation(&chat, aci, &room, &root_key)
                            .await
                        {
                            Ok((proof, params)) => {
                                presentation = Some(ByteBuf::from(proof));
                                public_params = Some(ByteBuf::from(params));
                            }
                            Err(error) => log::warn!("can't create a call link: {error}"),
                        }
                    }
                    Err(_) => log::warn!("malformed call link room id"),
                }
            } else {
                match groups::call_link_credential(&chat, &self.store, &account).await {
                    Ok((credential, redemption_time)) => {
                        presentation = Some(ByteBuf::from(call_links::auth_presentation(
                            &credential,
                            redemption_time,
                            aci,
                            &root_key,
                        )));
                    }
                    Err(error) => log::warn!("no call link credential: {error}"),
                }
            }
        }
        self.queue.push(Event::CallLinkAuth {
            room_id,
            create,
            presentation,
            public_params,
            endorsement_key: ByteBuf::from(call_links::endorsement_public_key()),
        });
    }

    async fn save_call_link(self: Arc<Self>, link: call_links::CallLink, sync: bool) {
        if let Err(error) = self.store.save_call_link(&link, now_millis()) {
            log::error!("database error: {error}");
            return;
        }
        self.push_call_links();
        if !sync {
            return;
        }
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        if let Err(error) = outgoing
            .send_call_link_sync(
                &chat,
                link.root_key.into_vec(),
                link.admin_key.map(ByteBuf::into_vec),
            )
            .await
        {
            log::warn!("failed to tell our other devices about a call link: {error}");
        }
    }

    async fn clear_call_history(self: Arc<Self>) {
        let before = now_millis();
        let removed = match self.store.clear_call_history(before, None) {
            Ok(removed) => removed,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        let mut chats = Vec::new();
        for (conversation_id, message_id) in removed {
            self.queue.push(Event::MessageRemoved {
                conversation_id: conversation_id.clone(),
                message_id,
            });
            if !chats.contains(&conversation_id) {
                chats.push(conversation_id);
            }
        }
        for id in chats {
            self.push_conversation(&id);
        }
        self.queue.push(Event::Calls { calls: Vec::new() });
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        if let Err(error) = outgoing.send_call_log_clear(&chat, before).await {
            log::warn!("failed to sync clearing the call history: {error}");
        }
    }

    async fn share_profile_for_call(self: Arc<Self>, conversation_id: String) {
        if let Err(error) = self.store.share_profile(&conversation_id) {
            log::error!("database error: {error}");
            return;
        }
        self.push_conversation(&conversation_id);
        let Some(destination) = ServiceId::parse_from_service_id_string(&conversation_id) else {
            return;
        };
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        if let Err(error) = outgoing.send_profile_key(&chat, destination).await {
            log::warn!("failed to send our profile key: {error}");
        }
    }

    /// Mirrors Signal-Desktop's `#getIceServers` (calling.preload.ts).
    async fn get_ice_servers(self: Arc<Self>, call_id: i64) {
        let servers = match self.relays.get() {
            Some(servers) => servers,
            None => match self.fetch_relays().await {
                Ok(relays) => self.relays.put(&relays),
                Err(error) => {
                    log::warn!("failed to get call relays: {error}");
                    Vec::new()
                }
            },
        };
        self.queue.push(Event::IceServers { call_id, servers });
    }

    async fn fetch_relays(&self) -> Result<calls::Relays, net::NetError> {
        let chat = self.chat.read().await.clone().ok_or(net::NetError::Offline)?;
        net::get_json(&*chat, "/v2/calling/relays").await
    }

    async fn sync_message_request_response(
        &self,
        conversation_id: &str,
        response: proto::sync_message::message_request_response::Type,
    ) {
        let thread = match conversation_id
            .strip_prefix("group:")
            .and_then(encoding::decode_base64)
        {
            Some(group_id) => Thread::Group(group_id),
            None => match ServiceId::parse_from_service_id_string(conversation_id) {
                Some(person) => Thread::Person(person),
                None => return,
            },
        };
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        if let Err(error) = outgoing
            .send_message_request_response(&chat, thread, response)
            .await
        {
            log::warn!("failed to tell our devices about the chat: {error}");
        }
    }

    fn push_safety_number(&self, conversation_id: &str) {
        let Some(account) = self.linked_account() else {
            return;
        };
        let Ok(identity) = IdentityKeyPair::try_from(account.aci_identity.as_slice()) else {
            return;
        };
        let number =
            self.store
                .safety_number(conversation_id, &account.aci, identity.identity_key());
        self.push_result(number, |number| Event::SafetyNumber {
            conversation_id: conversation_id.to_owned(),
            number,
        });
    }

    /// A contact's identity key changed: notices where we talk with them.
    fn identity_changed(&self, address: &str) {
        let notices = match self.store.insert_key_change_notices(address, now_millis()) {
            Ok(notices) => notices,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        for message in notices {
            let conversation_id = message.conversation_id.clone();
            self.queue.push(Event::MessageAdded { message });
            self.push_conversation(&conversation_id);
        }
    }

    /// Keeps our keys on the server stocked and fresh, checking when we
    /// come online and every two days.
    /// Our device's name as the phone has it, whenever woken: on each
    /// connection and when the phone renames us, like Signal-Desktop's
    /// maybeQueueDeviceInfoFetch.
    async fn refresh_device_name(self: Arc<Self>) {
        loop {
            self.wanted.device_name.notified().await;
            let Some(chat) = self.chat.read().await.clone() else {
                continue;
            };
            let Some(mut account) = self.account() else {
                continue;
            };
            match account::fetch_device_name(&chat, &account).await {
                Ok(Some(name)) if name != account.device_name => {
                    account.device_name = name.clone();
                    if let Err(error) = account.save(&self.store) {
                        log::error!("database error: {error}");
                        continue;
                    }
                    *self.account.lock().expect("not poisoned") = Some(account);
                    self.queue.push(Event::DeviceName { name });
                }
                Ok(_) => {}
                Err(error) => log::warn!("failed to fetch our device name: {error}"),
            }
        }
    }

    async fn refresh_keys(self: Arc<Self>, account: Account) {
        loop {
            let wait = keys::until_next_check(&self.store, now_millis());
            tokio::select! {
                () = tokio::time::sleep(std::time::Duration::from_millis(wait)) => {}
                () = self.wanted.keys.notified() => {}
            }
            if keys::until_next_check(&self.store, now_millis()) > 0 {
                continue;
            }
            let Some(chat) = self.chat.read().await.clone() else {
                self.wanted.keys.notified().await;
                continue;
            };
            if let Err(error) = keys::refresh(&chat, &self.store, &account, now_millis()).await {
                log::warn!("failed to refresh our keys: {error}");
            }
        }
    }

    /// Asks the phone once for its contact list, which has each chat's
    /// disappearing message timer, and applies the lists it sends.
    async fn sync_contacts(self: Arc<Self>) {
        loop {
            self.wanted.contacts.notified().await;
            let Some(chat) = self.chat.read().await.clone() else {
                continue;
            };
            match self.store.item::<Vec<u8>>(contacts::PENDING_ITEM) {
                Ok(Some(pointer)) => self.apply_contacts(&pointer).await,
                Ok(None) => {}
                Err(error) => log::error!("database error: {error}"),
            }
            let requested = self
                .store
                .item::<bool>(contacts::REQUESTED_ITEM)
                .ok()
                .flatten()
                .unwrap_or_default();
            if requested {
                continue;
            }
            let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
                continue;
            };
            match outgoing.send_contacts_request(&chat).await {
                Ok(()) => {
                    if let Err(error) = self.store.put_item(contacts::REQUESTED_ITEM, &true) {
                        log::error!("database error: {error}");
                    }
                }
                Err(error) => log::warn!("failed to ask for the contact list: {error}"),
            }
        }
    }

    async fn apply_contacts(&self, pointer: &[u8]) {
        let partial = self.store.partial_download(0);
        let downloaded = match proto::AttachmentPointer::decode(pointer) {
            Ok(pointer) => attachments::download(&pointer, None, &partial)
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        match downloaded {
            Ok(data) => {
                let contacts = contacts::parse(&data);
                log::info!("the phone sent {} contacts", contacts.len());
                match contacts::apply(&self.store, &contacts) {
                    Ok(changed) => {
                        for id in changed {
                            self.push_conversation(&id);
                        }
                    }
                    Err(error) => log::error!("database error: {error}"),
                }
            }
            // The phone sends a new list when asked again; this one is gone.
            Err(error) => log::warn!("failed to download the contact list: {error}"),
        }
        if let Err(error) = self.store.remove_item(contacts::PENDING_ITEM) {
            log::error!("database error: {error}");
        }
    }

    /// Tells the chat we started or stopped typing, unless our setting is
    /// off. Mirrors Signal-Desktop's sendTypingMessage: not to our own
    /// devices, nor to a group we're not in.
    async fn send_typing(self: Arc<Self>, conversation_id: String, started: bool) {
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let note_to_self = self
            .account()
            .is_none_or(|account| account.aci == conversation_id);
        // Not where a message request waits, which they'd learn we saw.
        let accepted = self.store.is_accepted(&conversation_id).unwrap_or_default();
        if note_to_self || !accepted || !account::typing_indicators(&self.store) {
            return;
        }
        let Some(chat) = self.chat.read().await.clone() else {
            return;
        };
        let _queue = self.send_queue.lock().await;
        let result = async {
            let destination = self.destination(&chat, &conversation_id).await?;
            outgoing.send_typing(&chat, &destination, started).await
        }
        .await;
        if let Err(error) = result {
            log::info!("couldn't send typing: {error}");
        }
    }

    /// Changes a 1:1 chat's disappearing message timer and tells the other
    /// side and our devices. Mirrors Signal-Desktop's
    /// `sendDirectExpirationTimerUpdate`.
    async fn set_timer(self: Arc<Self>, conversation_id: String, seconds: u32) {
        let timer = match self.store.conversation_timer(&conversation_id) {
            Ok(timer) => timer,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        if timer.version.is_none() {
            // A group's timer is part of the group, Signal-Desktop's
            // updateExpirationTimer for groups.
            let result = self
                .change_group(
                    &conversation_id,
                    |secret, _| Ok(groups::timer_change(secret, seconds)),
                    Vec::new(),
                    true,
                    None,
                )
                .await;
            self.finish_group_change(&conversation_id, result, "Couldn't change the timer.");
            return;
        } else if timer.seconds == seconds {
            return;
        }
        let Some(outgoing) = self.outgoing.lock().expect("not poisoned").clone() else {
            return;
        };
        let Some(chat) = self.chat.read().await.clone() else {
            self.push_error("Can't change the timer while offline.");
            return;
        };
        let _queue = self.send_queue.lock().await;
        let timestamp = now_millis();
        let (version, notice) = match self.store.set_own_timer(&conversation_id, seconds, timestamp) {
            Ok(changed) => changed,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        if let Some(message) = notice {
            self.queue.push(Event::MessageAdded { message });
        }
        self.push_conversation(&conversation_id);
        let result = async {
            let destination = self.destination(&chat, &conversation_id).await?;
            let data = proto::DataMessage {
                flags: Some(proto::data_message::Flags::ExpirationTimerUpdate as u32),
                expire_timer: Some(seconds),
                expire_timer_version: Some(version),
                ..Default::default()
            };
            outgoing
                .send(&chat, &destination, timestamp, Outbound::Data(data))
                .await
        }
        .await;
        if let Err(error) = result {
            log::error!("failed to send a timer change: {error}");
            self.push_error("Couldn't tell the other side about the new timer.");
        }
    }

    /// Downloads queued attachments like Signal-Desktop's
    /// AttachmentDownloadManager (`ts/jobs/AttachmentDownloadManager.preload.ts`):
    /// a few at a time, the newest queued first and going on as each
    /// finishes, so a new message's photo doesn't wait behind older ones;
    /// failed ones wait to try again.
    async fn download_attachments(self: Arc<Self>) {
        /// Signal-Desktop's `MAX_CONCURRENT_JOBS`.
        const PARALLEL: usize = 6;
        // A session that ended stopped what it was downloading.
        if let Err(error) = self
            .store
            .requeue_downloads()
            .and_then(|()| self.store.prune_partial_downloads())
        {
            log::error!("database error: {error}");
        }
        let mut running = futures::stream::FuturesUnordered::new();
        loop {
            while running.len() < PARALLEL && !self.quitting() {
                match self.store.claim_next_download(now_millis()) {
                    Ok(Some((id, attempts))) => {
                        running.push(self.download_attachment(id, attempts));
                    }
                    Ok(None) => break,
                    Err(error) => {
                        log::error!("database error: {error}");
                        break;
                    }
                }
            }
            // Wakes for something newly queued, which may go before what's
            // waiting, or when a failed one may try again.
            let retry = self.store.next_download_retry().ok().flatten();
            let wait = retry.map(|at| std::time::Duration::from_millis(at.saturating_sub(now_millis())));
            let retry_due = async {
                match wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            };
            if running.is_empty() {
                tokio::select! {
                    () = self.wanted.attachments.notified() => {}
                    () = retry_due => {}
                }
                continue;
            }
            tokio::select! {
                _ = running.next() => {}
                () = self.wanted.attachments.notified() => {}
                () = retry_due => {}
            }
        }
    }

    fn quitting(&self) -> bool {
        self.quitting.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Downloads an attachment marked downloading, after `attempts`
    /// failed tries.
    async fn download_attachment(&self, id: i64, attempts: u32) {
        let download = match self.store.attachment_download(id) {
            Ok(Some(download)) => download,
            Ok(None) => return,
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.push_message(download.message_id);
        let partial = self.store.partial_download(id);
        // Whether trying again could help, as Signal-Desktop decides.
        let mut retry = true;
        let result = match proto::AttachmentPointer::decode(download.pointer.as_slice()) {
            Ok(pointer) => attachments::download(
                &pointer,
                download.plaintext_hash.as_deref(),
                &partial,
            )
            .await
            .map_err(|error| {
                retry = !error.is_final(pointer.cdn_number());
                error.to_string()
            }),
            Err(error) => {
                retry = false;
                Err(error.to_string())
            }
        };
        let stored = result.and_then(|data| {
            let name = format!(
                "{}{}",
                hex::encode(rand::random::<[u8; 16]>()),
                attachments::extension(&download.content_type, download.file_name.as_deref()),
            );
            let file = self
                .store
                .write_file(store::ATTACHMENTS_DIR, &name, &data)
                .map_err(|error| error.to_string())?;
            self.store
                .set_attachment_file(id, &file)
                .map_err(|error| error.to_string())?;
            if long_text::is_content_type(&download.content_type) {
                self.store
                    .apply_long_text(id, &data)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        });
        if let Err(error) = stored {
            // Shutting down cuts downloads off; they go on next time.
            let failed = if self.quitting() {
                self.store.requeue_download(id)
            } else if retry {
                log::info!("failed to download an attachment, try {}: {error}", attempts + 1);
                self.store.retry_download(id, attempts, now_millis()).map(|_| ())
            } else {
                log::warn!("failed to download an attachment: {error}");
                let _ = std::fs::remove_file(&partial);
                self.store.set_attachment_state(id, AttachmentState::Failed)
            };
            if let Err(error) = failed {
                log::error!("database error: {error}");
            }
            if self.quitting() {
                return;
            }
        }
        self.push_message(download.message_id);
    }

    /// Connects to the chat service as our linked device and starts
    /// receiving messages.
    fn start_session(self: &Arc<Self>, account: Account) {
        let weak = Arc::downgrade(self);
        let identity_changes: protocol_store::IdentityChanges = Arc::new(move |address| {
            if let Some(shared) = weak.upgrade() {
                shared.identity_changed(address);
            }
        });
        let stores = (|| {
            let aci = IdentityKeyPair::try_from(account.aci_identity.as_slice()).ok()?;
            let aci = ProtocolStore::new(
                self.store.clone(),
                IdentityKind::Aci,
                aci,
                account.registration_id,
            )
            .with_identity_changes(identity_changes.clone());
            let pni = match (&account.pni_identity, account.pni_registration_id) {
                (Some(identity), Some(registration_id)) => Some(
                    ProtocolStore::new(
                        self.store.clone(),
                        IdentityKind::Pni,
                        IdentityKeyPair::try_from(identity.as_slice()).ok()?,
                        registration_id,
                    )
                    .with_identity_changes(identity_changes.clone()),
                ),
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
            self.network.clone(),
        )));
        let receiver = Arc::new(Receiver::new(
            self.store.clone(),
            self.wanted.clone(),
            &account,
            aci_store,
            pni_store,
        ));
        *self.account.lock().expect("not poisoned") = Some(account.clone());
        let shared = self.clone();
        let task = self.runtime.spawn(async move {
            let workers = [
                tokio::spawn(shared.clone().refresh_profiles(account.clone())),
                tokio::spawn(shared.clone().refresh_groups(account.clone())),
                tokio::spawn(shared.clone().sync_storage(account.clone())),
                tokio::spawn(shared.clone().download_attachments()),
                tokio::spawn(shared.clone().expire_messages()),
                tokio::spawn(shared.clone().sync_contacts()),
                tokio::spawn(shared.clone().refresh_keys(account.clone())),
                tokio::spawn(shared.clone().refresh_device_name()),
                tokio::spawn(shared.clone().answer_retry_requests()),
                tokio::spawn(shared.clone().sweep()),
            ];
            shared.wanted.attachments.notify_one();
            connection::run(shared, account, receiver).await;
            for worker in workers {
                worker.abort();
            }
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
        let database = data_dir.join("shingo.db");
        // Development runs leave the keychain alone.
        let keychain = std::env::var_os("SHINGO_OFFLINE").is_none();
        let key =
            database_key::load_or_create(&data_dir, store::is_encrypted(&database)?, keychain)?;
        let store = Arc::new(Store::open(&database, &key)?);
        store.reset_interrupted_work()?;
        // Like Signal-Desktop, view-once media left unopened for a month
        // is erased.
        store.erase_expired_view_once(
            messages::now_millis().saturating_sub(view_once::MAX_AGE),
        )?;
        store.prune_send_log(messages::now_millis().saturating_sub(send_log::MAX_AGE))?;
        // What waits to download but can't be on Signal's servers anymore,
        // like most of a transferred history's media, waits for the user.
        let stale = store.unqueue_stale_downloads(
            messages::now_millis().saturating_sub(attachments::TRANSIT_MAX_AGE),
        )?;
        if stale > 0 {
            log::info!("{stale} attachments too old to download wait to be asked for");
        }
        let account = Account::load(&store)?;
        // Files kept before Shingo encrypted them; they read as they are
        // until then.
        let encrypting = store.clone();
        runtime.spawn_blocking(move || {
            let count = encrypting.encrypt_old_files();
            if count > 0 {
                log::info!("encrypted {count} files");
            }
        });

        let network = {
            let _entered = runtime.enter();
            Arc::new(Network::new())
        };
        let shared = Arc::new(Shared {
            runtime: runtime.handle().clone(),
            queue: EventQueue {
                events: Mutex::new(VecDeque::new()),
                waker,
            },
            network,
            store,
            account: Mutex::new(None),
            chat: tokio::sync::RwLock::new(None),
            connection_state: Mutex::new(ConnectionState::Offline),
            session: Mutex::new(None),
            outgoing: Mutex::new(None),
            send_queue: tokio::sync::Mutex::new(()),
            endorsements_fetched: Mutex::default(),
            quitting: Default::default(),
            export: Mutex::new(None),
            transfer: Mutex::new(None),
            wanted: Arc::default(),
            relays: calls::RelayCache::default(),
        });
        let core = Self {
            runtime,
            shared,
            linking: Mutex::new(None),
        };
        match account {
            Some(account) => core.shared.linked(account),
            None => core.shared.queue.push(Event::NeedsLinking),
        }
        Ok(core)
    }

    pub fn send(&self, command: Command) {
        match command {
            Command::StartLinking { device_name } => self.start_linking(device_name),
            Command::CancelLinking => self.cancel_linking(),
            Command::RetryTransfer => self.shared.retry_transfer(),
            Command::SetBlocked {
                conversation_id,
                blocked,
            } => {
                self.runtime
                    .spawn(self.shared.clone().set_blocked(conversation_id, blocked));
            }
            Command::SetNickname {
                conversation_id,
                given,
                family,
                note,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared
                        .store
                        .set_nickname(&conversation_id, &given, &family, &note)
                    {
                        Ok(()) => {
                            shared.push_conversation(&conversation_id);
                            shared.push_result(
                                shared.store.conversation_info(&conversation_id),
                                |info| Event::Info { info },
                            );
                        }
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::ReportSpam {
                conversation_id,
                block,
            } => {
                self.runtime
                    .spawn(self.shared.clone().report_spam(conversation_id, block));
            }
            Command::SendCallSignal {
                peer,
                call_id,
                device,
                signal,
            } => {
                self.runtime
                    .spawn(self.shared.clone().send_call_signal(peer, call_id, device, signal));
            }
            Command::RecordCall {
                peer_id,
                call_id,
                mode,
                kind,
                direction,
                event,
                duration,
                ringer,
            } => {
                let local_aci = self.shared.store.local_aci();
                // Call links' calls don't ring, so nobody rang.
                let ringer = ringer.or_else(|| {
                    (mode != call_history::CallMode::Adhoc).then(|| match direction {
                        call_history::Direction::Incoming => peer_id.clone(),
                        call_history::Direction::Outgoing => local_aci,
                    })
                });
                let details = call_history::CallEventDetails {
                    call_id,
                    ringer,
                    peer_id,
                    mode,
                    kind,
                    direction,
                    timestamp: now_millis(),
                    event,
                    duration,
                };
                self.runtime
                    .spawn(self.shared.clone().record_call(details));
            }
            Command::SendCallOpaque {
                recipients,
                group_id,
                data,
                urgent,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .send_call_opaque(recipients, group_id, data, urgent),
                );
            }
            Command::GetGroupCallAuth {
                conversation_id,
                proof,
            } => {
                self.runtime
                    .spawn(self.shared.clone().group_call_auth(conversation_id, proof));
            }
            Command::SendGroupCallUpdate {
                conversation_id,
                era_id,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .send_group_call_update(conversation_id, era_id),
                );
            }
            Command::GetCallLinkAuth {
                room_id,
                root_key,
                create,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .call_link_auth(room_id, root_key.into_vec(), create),
                );
            }
            Command::SaveCallLink { link, sync } => {
                self.runtime
                    .spawn(self.shared.clone().save_call_link(link, sync));
            }
            Command::DeleteCallLink { room_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    if let Err(error) = shared.store.delete_call_link(&room_id) {
                        log::error!("database error: {error}");
                    }
                    shared.push_call_links();
                });
            }
            Command::LoadCallLinks => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || shared.push_call_links());
            }
            Command::LoadCalls => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    shared.push_result(shared.store.recent_calls(CALLS_LIMIT), |calls| {
                        Event::Calls { calls }
                    });
                });
            }
            Command::ClearCallHistory => {
                self.runtime
                    .spawn(self.shared.clone().clear_call_history());
            }
            Command::GetIceServers { call_id } => {
                self.runtime
                    .spawn(self.shared.clone().get_ice_servers(call_id));
            }
            Command::ShareProfileForCall { conversation_id } => {
                self.runtime
                    .spawn(self.shared.clone().share_profile_for_call(conversation_id));
            }
            Command::CancelTransfer => self.shared.cancel_transfer(),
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
                    if before_id.is_none() {
                        let expired = shared
                            .store
                            .expire_profile(&conversation_id, now_millis() - PROFILE_OPEN_AGE);
                        if matches!(expired, Ok(true)) {
                            shared.wanted.profiles.notify_one();
                        }
                    }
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
                ranges,
                quote,
                quote_thumbnail,
                preview,
            } => {
                let quote = QuoteRef::new(quote, quote_thumbnail);
                let shared = self.shared.clone();
                self.runtime.spawn(async move {
                    let preview = preview.and_then(|preview| shared.outgoing_preview(&body, preview));
                    shared
                        .send_message(conversation_id, body, ranges, Vec::new(), quote, preview, None, false)
                        .await;
                });
            }
            Command::FetchLinkPreview { url } => {
                self.runtime.spawn(self.shared.clone().fetch_link_preview(url));
            }
            Command::SendFiles {
                conversation_id,
                body,
                ranges,
                files,
                quote,
                quote_thumbnail,
                view_once,
            } => {
                let quote = QuoteRef::new(quote, quote_thumbnail);
                self.runtime.spawn(self.shared.clone().send_files(
                    conversation_id,
                    body,
                    ranges,
                    files,
                    quote,
                    view_once,
                ));
            }
            Command::SendVoice {
                conversation_id,
                path,
                sample_rate,
                quote,
                quote_thumbnail,
            } => {
                let quote = QuoteRef::new(quote, quote_thumbnail);
                self.runtime.spawn(self.shared.clone().send_voice(
                    conversation_id,
                    path,
                    sample_rate,
                    quote,
                ));
            }
            Command::ForwardMessages {
                message_ids,
                conversation_ids,
            } => {
                self.runtime
                    .spawn(self.shared.clone().forward(message_ids, conversation_ids));
            }
            Command::DeleteMessages {
                message_ids,
                for_everyone,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .delete_messages(message_ids, for_everyone),
                );
            }
            Command::React { message_id, emoji } => {
                self.runtime
                    .spawn(self.shared.clone().react(message_id, emoji));
            }
            Command::LoadReceipts { message_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    shared.push_result(shared.store.receipts(message_id), |receipts| {
                        Event::Receipts {
                            message_id,
                            receipts,
                        }
                    });
                });
            }
            Command::LoadInfo { conversation_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    shared.push_result(shared.store.conversation_info(&conversation_id), |info| {
                        Event::Info { info }
                    });
                });
            }
            Command::LoadMedia {
                conversation_id,
                kind,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let items = shared.store.shared_media(&conversation_id, kind);
                    shared.push_result(items, |items| Event::Media {
                        conversation_id,
                        kind,
                        items,
                    });
                });
            }
            Command::SetMuted {
                conversation_id,
                until,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared.store.set_muted_until(&conversation_id, until) {
                        Ok(()) => shared.push_conversation(&conversation_id),
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::SetArchived {
                conversation_id,
                archived,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    // Archived chats aren't pinned, as in Signal-Desktop.
                    let result = shared
                        .store
                        .set_archived(&conversation_id, archived)
                        .and_then(|()| match archived {
                            true => shared.store.set_pinned(&conversation_id, false).map(drop),
                            false => Ok(()),
                        });
                    match result {
                        Ok(()) => shared.push_conversation(&conversation_id),
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::SetPinned {
                conversation_id,
                pinned,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared.store.set_pinned(&conversation_id, pinned) {
                        Ok(true) => shared.push_conversation(&conversation_id),
                        // Signal-Desktop's pinnedConversationsFull toast.
                        Ok(false) => shared.push_error(format!(
                            "You can only pin up to {} chats",
                            messages::MAX_PINNED
                        )),
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::SetMarkedUnread {
                conversation_id,
                marked_unread,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared.store.set_marked_unread(&conversation_id, marked_unread) {
                        Ok(()) => shared.push_conversation(&conversation_id),
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::SetTimer {
                conversation_id,
                seconds,
            } => {
                self.runtime
                    .spawn(self.shared.clone().set_timer(conversation_id, seconds));
            }
            Command::AnswerMessageRequest {
                conversation_id,
                answer,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .answer_message_request(conversation_id, answer),
                );
            }
            Command::SendTyping {
                conversation_id,
                started,
            } => {
                self.runtime
                    .spawn(self.shared.clone().send_typing(conversation_id, started));
            }
            Command::SetAttachmentMedia {
                attachment_id,
                media,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared.store.set_attachment_media(attachment_id, &media) {
                        Ok(Some(message_id)) => shared.push_message(message_id),
                        Ok(None) => {}
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::LeaveGroup {
                conversation_id,
                new_admin,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn(async move {
                    if let Some(new_admin) = new_admin
                        && !shared
                            .set_group_admin(&conversation_id, &new_admin, true)
                            .await
                    {
                        return;
                    }
                    shared.leave_group(&conversation_id).await;
                });
            }
            Command::AddGroupMembers {
                conversation_id,
                members,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .add_group_members(conversation_id, members),
                );
            }
            Command::RemoveGroupMember {
                conversation_id,
                member,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .remove_group_member(conversation_id, member),
                );
            }
            Command::SetGroupPermissions {
                conversation_id,
                edit_admins_only,
                add_admins_only,
                send_admins_only,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn(async move {
                    let result = shared
                        .change_group(
                            &conversation_id,
                            |_, _| {
                                Ok(groups::permissions_change(
                                    edit_admins_only,
                                    add_admins_only,
                                    send_admins_only,
                                ))
                            },
                            Vec::new(),
                            true,
                            None,
                        )
                        .await;
                    shared.finish_group_change(
                        &conversation_id,
                        result,
                        "Couldn't change the group's permissions.",
                    );
                });
            }
            Command::AnswerJoinRequest {
                conversation_id,
                member,
                approve,
            } => {
                self.runtime.spawn(self.shared.clone().answer_join_request(
                    conversation_id,
                    member,
                    approve,
                ));
            }
            Command::SetGroupLink {
                conversation_id,
                enabled,
                approval,
                reset,
            } => {
                self.runtime.spawn(self.shared.clone().set_group_link(
                    conversation_id,
                    enabled,
                    approval,
                    reset,
                ));
            }
            Command::LoadGroupLink { url } => {
                self.runtime
                    .spawn(self.shared.clone().load_group_link(url));
            }
            Command::JoinGroup { url } => {
                self.runtime.spawn(self.shared.clone().join_group(url));
            }
            Command::SetGroupAdmin {
                conversation_id,
                member,
                admin,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn(async move {
                    shared.set_group_admin(&conversation_id, &member, admin).await;
                });
            }
            Command::UpdateGroup {
                conversation_id,
                title,
                description,
                avatar,
            } => {
                self.runtime.spawn(self.shared.clone().update_group(
                    conversation_id,
                    title,
                    description,
                    avatar,
                ));
            }
            Command::SendPoll {
                conversation_id,
                question,
                options,
                allow_multiple,
            } => {
                let shared = self.shared.clone();
                match polls::NewPoll::to_send(&question, &options, allow_multiple) {
                    Some(poll) => {
                        self.runtime.spawn(shared.send_message(
                            conversation_id,
                            poll.question.clone(),
                            Vec::new(),
                            Vec::new(),
                            None,
                            None,
                            Some(poll),
                            false,
                        ));
                    }
                    None => shared.push_error("A poll needs a question and 2 to 10 options."),
                }
            }
            Command::VotePoll {
                message_id,
                options,
            } => {
                self.runtime
                    .spawn(self.shared.clone().vote_poll(message_id, options));
            }
            Command::EndPoll { message_id } => {
                self.runtime.spawn(self.shared.clone().end_poll(message_id));
            }
            Command::LoadPinnedMessages { conversation_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || shared.push_pins(&conversation_id));
            }
            Command::PinMessage {
                message_id,
                duration,
            } => {
                self.runtime
                    .spawn(self.shared.clone().pin_message(message_id, Some(duration)));
            }
            Command::UnpinMessage { message_id } => {
                self.runtime
                    .spawn(self.shared.clone().pin_message(message_id, None));
            }
            Command::MessageSharedContact { message_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let contact = shared
                        .store
                        .message(message_id)
                        .map(|message| message.and_then(|message| message.contact));
                    let result = contact.and_then(|contact| match contact {
                        Some(contact) => {
                            shared.store.remember_shared_contact(&contact)?;
                            Ok(contact.chat)
                        }
                        None => Ok(None),
                    });
                    match result {
                        Ok(Some(chat)) => shared.push_conversation(&chat),
                        Ok(None) => {}
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::LoadEditHistory { message_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    shared.push_result(shared.store.edit_history(message_id), |revisions| {
                        Event::EditHistory {
                            message_id,
                            revisions,
                        }
                    });
                });
            }
            Command::MarkViewed { message_id } => {
                self.runtime
                    .spawn(self.shared.clone().mark_viewed(message_id));
            }
            Command::OpenViewOnce { message_id } => {
                self.runtime
                    .spawn(self.shared.clone().open_view_once(message_id));
            }
            Command::SearchMessages {
                query,
                conversation_id,
            } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let results = shared
                        .store
                        .search_messages(&query, conversation_id.as_deref());
                    shared.push_result(results, |results| Event::SearchResults {
                        query,
                        conversation_id,
                        results,
                    });
                });
            }
            Command::DeleteConversation {
                conversation_id,
                keep_in_list,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .delete_conversation(conversation_id, keep_in_list),
                );
            }
            Command::ExportChat {
                conversation_id,
                directory,
                options,
            } => {
                self.runtime.spawn(self.shared.clone().export_chat(
                    conversation_id,
                    PathBuf::from(directory),
                    options,
                ));
            }
            Command::CancelExport => self.shared.cancel_export(),
            Command::CreateGroup {
                title,
                members,
                avatar,
            } => {
                self.runtime
                    .spawn(self.shared.clone().create_group(title, members, avatar));
            }
            Command::SetAvatar { path } => {
                self.runtime
                    .spawn(self.shared.clone().set_avatar(path));
            }
            Command::SetProfile {
                given_name,
                family_name,
                about,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .set_profile(given_name, family_name, about),
                );
            }

            Command::LoadSafetyNumber { conversation_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    let Some(account) = shared.linked_account() else {
                        return;
                    };
                    let Ok(identity) = IdentityKeyPair::try_from(account.aci_identity.as_slice())
                    else {
                        return;
                    };
                    let number = shared.store.safety_number(
                        &conversation_id,
                        &account.aci,
                        identity.identity_key(),
                    );
                    shared.push_result(number, |number| Event::SafetyNumber {
                        conversation_id,
                        number,
                    });
                });
            }
            Command::SetVerified {
                conversation_id,
                verified,
            } => {
                self.runtime
                    .spawn(self.shared.clone().set_verified(conversation_id, verified));
            }
            // Right away, since the send it allows comes next.
            Command::ApproveSafetyNumbers { conversation_id } => {
                match self.shared.store.approve_identities(&conversation_id) {
                    Ok(()) => self.shared.push_conversation(&conversation_id),
                    Err(error) => log::error!("database error: {error}"),
                }
            }
            Command::EditMessage {
                message_id,
                body,
                ranges,
                preview,
            } => {
                self.runtime.spawn(
                    self.shared
                        .clone()
                        .edit_message(message_id, body, ranges, preview),
                );
            }
            Command::DownloadAttachment { attachment_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn_blocking(move || {
                    match shared.store.queue_download(attachment_id) {
                        Ok(Some(message_id)) => {
                            shared.push_message(message_id);
                            shared.wanted.attachments.notify_one();
                        }
                        Ok(None) => {}
                        Err(error) => log::error!("database error: {error}"),
                    }
                });
            }
            Command::MarkRead { conversation_id } => {
                let shared = self.shared.clone();
                self.runtime.spawn(async move {
                    let read = match shared.store.mark_read(&conversation_id) {
                        Ok(read) => read,
                        Err(error) => {
                            log::error!("database error: {error}");
                            return;
                        }
                    };
                    shared.push_conversation(&conversation_id);
                    shared.wanted.expiry.notify_one();
                    if !read.messages.is_empty() || !read.reacted.is_empty() {
                        // A message request's senders don't learn we read
                        // it until it's accepted, like Signal-Desktop's
                        // markConversationRead.
                        let accepted =
                            shared.store.is_accepted(&conversation_id).unwrap_or_default();
                        shared.send_read_receipts(read, accepted).await;
                    }
                });
            }
        }
    }

    /// Reads the files of ours the UI has the paths of, decrypted.
    pub fn file_reader(&self) -> local_files::FileReader {
        self.shared.store.file_reader()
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
                Ok(account) => shared.linked(account),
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
        self.shared
            .quitting
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.cancel_linking();
        if let Some((task, stop)) = self.shared.transfer.lock().expect("not poisoned").take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            task.abort();
        }
        if let Some(session) = self.shared.session.lock().expect("not poisoned").take() {
            session.abort();
        }
    }
}
