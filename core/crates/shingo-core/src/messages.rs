//! Conversations and messages as stored locally, and as shown to the UI.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use libsignal_core::ServiceId;
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::disappearing::{start_expiry, start_expiry_earlier};
use crate::early_changes;
use crate::groups::{GroupChange, GroupState, GroupUpdate, describe_change};
use crate::link_previews::{self, LinkPreview, NewLinkPreview};
use crate::long_text;
use crate::proto::AttachmentPointer;
use crate::proto::sync_message::delete_for_me::AttachmentDelete;
use crate::receipts::{self, ReceiptKind};
use crate::safety::VerifiedState;
use crate::sealed_sender::SealedSender;
use crate::call_history::CallItem;
use crate::text::BodyRange;
use crate::store::{Result, Store};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
}

impl ConversationKind {
    fn from_column(value: i64) -> Self {
        if value == 1 { Self::Group } else { Self::Direct }
    }

    fn column(self) -> i64 {
        match self {
            Self::Direct => 0,
            Self::Group => 1,
        }
    }
}

/// Outgoing message progress; incoming messages are always `Delivered`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Sending,
    Failed,
    Sent,
    Delivered,
    Read,
}

impl MessageStatus {
    fn from_column(value: i64) -> Self {
        match value {
            0 => Self::Sending,
            1 => Self::Failed,
            2 => Self::Sent,
            4 => Self::Read,
            _ => Self::Delivered,
        }
    }

    pub(crate) fn column(self) -> i64 {
        match self {
            Self::Sending => 0,
            Self::Failed => 1,
            Self::Sent => 2,
            Self::Delivered => 3,
            Self::Read => 4,
        }
    }
}

/// A conversation, or just a contact when `last_activity` is zero.
#[derive(Clone, Debug, Serialize)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub title: String,
    pub phone: Option<String>,
    /// Absolute path of the decrypted avatar image.
    pub avatar: Option<String>,
    pub last_activity: u64,
    pub unread: u32,
    /// Reactions someone else made here that we haven't seen yet.
    pub unread_reactions: u32,
    /// Edits of messages we read that we haven't seen yet.
    pub unread_edits: u32,
    pub preview: String,
    /// "Photo", "Voice message"... when the last message has media.
    pub preview_media: Option<String>,
    /// Who wrote the last message, for "Alice: hi" previews in groups.
    pub preview_author: Option<String>,
    pub members: u32,
    /// Groups we were removed from or left.
    pub left: bool,
    /// No notifications until `muted_until` (milliseconds).
    pub muted: bool,
    pub muted_until: u64,
    /// What comes through then nevertheless: calls and, in groups,
    /// mentions of us and replies to us.
    pub notify_calls: bool,
    pub notify_mentions: bool,
    pub notify_replies: bool,
    /// Seconds after which new messages disappear, 0 for never.
    pub expire_timer: u32,
    /// Whether we verified the contact's safety number.
    pub verified: VerifiedState,
    /// The contact, or the group's members, whose safety number changed
    /// after we verified it or as we were sending: that waits for the
    /// user's OK.
    pub untrusted: Vec<String>,
    /// Something we wrote here waits for that OK.
    pub held_up: bool,
    /// Archived here or on the phone, until a new message brings it back.
    pub archived: bool,
    /// Its place among the pinned chats, from 1; 0 when not pinned.
    pub pinned: u32,
    /// Marked unread until it's opened, read or written to.
    pub marked_unread: bool,
    /// Someone in our contacts: in the phone's address book or sharing our
    /// profile, and not blocked or hidden. Mirrors Signal-Desktop's
    /// `isSignalConnection`.
    pub contact: bool,
    /// Blocked here or on the phone: their messages are dropped.
    pub blocked: bool,
    /// No message request: until it's accepted, the chat asks to accept,
    /// block or delete it instead of having a composer, and we send no
    /// read receipts or typing there.
    pub accepted: bool,
    /// Our place in a group.
    pub group: Option<GroupRole>,
}

/// What we are and may do in a group.
#[derive(Clone, Debug, Default, Serialize)]
pub struct GroupRole {
    pub admin: bool,
    /// The only admin while others are in it: leaving takes choosing a new
    /// admin first, like Signal asks.
    pub last_admin: bool,
    /// Invited and not answered yet.
    pub invited: bool,
    /// Asked to join through the group link, waiting for an admin.
    pub requesting: bool,
    /// May change the name, avatar, description and timer.
    pub can_edit: bool,
    pub can_add_members: bool,
    /// Only admins may change the name, avatar, description and timer.
    pub edit_admins_only: bool,
    /// Only admins may add members.
    pub add_admins_only: bool,
    /// Only admins may send messages.
    pub announcements_only: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Message {
    pub id: i64,
    pub conversation_id: String,
    pub author: String,
    pub outgoing: bool,
    pub sent_at: u64,
    pub body: String,
    pub status: MessageStatus,
    /// It wasn't sent and can be tried again.
    pub send_again: bool,
    /// A centered notice, like a group change, instead of a bubble.
    pub service: bool,
    /// A notice to hear about like about a message: one that got lost.
    pub alert: bool,
    /// We hadn't read it yet.
    pub unread: bool,
    pub edited: bool,
    /// When the newest edit was sent.
    pub edited_at: Option<u64>,
    /// Deleted for everyone by its author; only a notice remains.
    pub deleted: bool,
    pub attachments: Vec<Attachment>,
    /// The message this one replies to.
    pub quote: Option<Quote>,
    /// One entry per emoji, in the order they were first used.
    pub reactions: Vec<Reaction>,
    /// Disappears this many seconds after it was read, or sent for ours.
    pub expire_timer: u32,
    /// When it disappears (milliseconds), once its countdown started.
    pub expires_at: Option<u64>,
    /// Formatting and mentions; a mention covers a U+FFFC in the body.
    pub body_ranges: Vec<BodyRange>,
    /// A call rather than something written; the body says it in words.
    pub call: Option<CallItem>,
    /// What a link in the body is, as the sender's app saw it.
    pub link_preview: Option<LinkPreview>,
    /// Something Shingo can't show yet, like a poll; the body says what.
    pub unsupported: bool,
    /// A voice message we played, here or on another device.
    pub viewed: bool,
    pub poll: Option<crate::polls::Poll>,
    /// A contact card, whose name is the body.
    pub contact: Option<crate::shared_contacts::SharedContact>,
    /// A photo or video that can be opened once; with `viewed` or without
    /// attachments it's gone.
    pub view_once: bool,
    /// The group admin who deleted it for everyone, when not its author.
    pub deleted_by: Option<String>,
    /// For a notice that a message was pinned: that message.
    pub notice_target: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reaction {
    pub emoji: String,
    /// Who reacted with it, oldest first.
    pub reactors: Vec<String>,
    /// Whether one of them is us.
    pub chosen: bool,
}

/// A reply's view of the message it quotes.
#[derive(Clone, Debug, Serialize)]
pub struct Quote {
    /// The quoted message here, if we have it.
    pub message_id: Option<i64>,
    pub author: String,
    pub text: String,
    /// "Photo", a file name... when the quoted message had an attachment.
    pub media: Option<String>,
    /// Absolute path of the quoted photo, when we have it.
    pub thumbnail: Option<String>,
}

/// A quote as other clients send it: the message's author and sent time,
/// and a snapshot of its text and first attachment.
#[derive(Clone, Debug, Default)]
pub struct NewQuote {
    pub sent_at: u64,
    pub author: String,
    pub text: String,
    /// Formatting and mentions in `text`; stored quotes keep plain text.
    pub ranges: Vec<BodyRange>,
    pub content_type: Option<String>,
    pub file_name: Option<String>,
}

/// One version of an edited message.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Revision {
    pub sent_at: u64,
    pub body: String,
    pub body_ranges: Vec<BodyRange>,
}

/// Which of a chat's messages to load: as many as asked for, or that many
/// on each side of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    /// Where a chat opens: at the oldest unread message, at the start of a
    /// message request, else at the newest. Mirrors Signal-Desktop's
    /// `loadNewestMessages`.
    Opening,
    Newest,
    Before(i64),
    After(i64),
    Around(i64),
}

/// Some of a chat's messages, oldest first.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Messages {
    pub messages: Vec<Message>,
    /// Whether the chat has older ones, or newer.
    pub older: bool,
    pub newer: bool,
    /// The oldest unread one in the chat, when it's opened or jumped in.
    pub unread: Option<i64>,
}

/// A message the chat list's search found.
#[derive(Clone, Debug, Serialize)]
pub struct SearchResult {
    pub message_id: i64,
    pub conversation_id: String,
    pub author: String,
    pub outgoing: bool,
    pub sent_at: u64,
    /// The text as shown, mentions spelled out and spoilers hidden.
    pub text: String,
}

/// A message our other devices can find, for syncing deletes.
#[derive(Clone, Debug, PartialEq)]
pub struct AddressableMessage {
    pub author: String,
    pub sent_at: u64,
    pub disappearing: bool,
}

/// The most messages a search finds, in all chats and in one.
const SEARCH_LIMIT: usize = 50;
const CHAT_SEARCH_LIMIT: usize = 500;

/// One recipient's receipts for one of our messages.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Receipt {
    pub recipient: String,
    pub delivered_at: Option<u64>,
    pub read_at: Option<u64>,
}

/// What we need to know to edit or delete a message.
pub struct StoredMessage {
    pub id: i64,
    pub conversation_id: String,
    pub author: String,
    pub outgoing: bool,
    pub sent_at: u64,
    pub edited_at: Option<u64>,
    pub status: MessageStatus,
    pub service: bool,
    pub deleted: bool,
    pub edit_count: u32,
    pub unsupported: bool,
}

impl StoredMessage {
    /// When what it says now was sent, which is how others know it:
    /// Signal-Desktop's `getMessageSentTimestamp`.
    pub fn version_sent_at(&self) -> u64 {
        self.edited_at.unwrap_or(self.sent_at)
    }
}

const KIND_GROUP_CHANGE: i64 = 1;
/// A call, with its `CallItem` as data.
pub(crate) const KIND_CALL: i64 = 2;

pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

pub struct NewMessage<'a> {
    pub conversation_id: &'a str,
    pub author: &'a str,
    pub author_device: u32,
    pub sent_at: u64,
    pub received_at: u64,
    pub outgoing: bool,
    pub body: &'a str,
    pub status: MessageStatus,
    pub attachments: &'a [NewAttachment],
    pub quote: Option<&'a NewQuote>,
    /// Seconds, 0 for a message that doesn't disappear.
    pub expire_timer: u32,
    pub expires_at: Option<u64>,
    pub body_ranges: &'a [BodyRange],
    pub link_preview: Option<&'a NewLinkPreview>,
}

/// How an attachment is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Gif,
    Sticker,
    Video,
    Voice,
    Audio,
    File,
}

impl NewAttachment {
    /// A file of ours to send, `size` bytes long.
    pub fn file(kind: AttachmentKind, content_type: &str, size: usize) -> Self {
        Self {
            kind,
            content_type: content_type.to_owned(),
            file_name: None,
            size: size as u64,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: None,
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Uploading,
            waveform: None,
            duration: None,
        }
    }
}

impl AttachmentKind {
    const ALL: [Self; 7] = [
        Self::Image,
        Self::Gif,
        Self::Sticker,
        Self::Video,
        Self::Voice,
        Self::Audio,
        Self::File,
    ];

    /// Images are only the formats we can show.
    pub fn classify(content_type: &str, flags: u32) -> Self {
        const VOICE_MESSAGE: u32 = 1;
        const GIF: u32 = 8;
        let content_type = content_type.to_ascii_lowercase();
        if flags & VOICE_MESSAGE != 0 {
            Self::Voice
        } else if flags & GIF != 0 || content_type == "image/gif" {
            Self::Gif
        } else if matches!(
            content_type.as_str(),
            "image/jpeg" | "image/jpg" | "image/png" | "image/webp" | "image/bmp"
        ) {
            Self::Image
        } else if content_type.starts_with("video/") {
            Self::Video
        } else if content_type.starts_with("audio/") {
            Self::Audio
        } else {
            Self::File
        }
    }

    /// Small media is downloaded as it arrives; the rest on request.
    pub fn downloads_automatically(self, size: u64) -> bool {
        const LIMIT: u64 = 20 * 1024 * 1024;
        matches!(
            self,
            Self::Image | Self::Gif | Self::Sticker | Self::Video | Self::Voice | Self::Audio
        ) && size <= LIMIT
    }

    fn label(self, file_name: Option<&str>) -> String {
        match self {
            Self::Image => "Photo".to_owned(),
            Self::Gif => "GIF".to_owned(),
            Self::Sticker => "Sticker".to_owned(),
            Self::Video => "Video".to_owned(),
            Self::Voice => "Voice message".to_owned(),
            Self::Audio => file_name.unwrap_or("Audio").to_owned(),
            Self::File => file_name.unwrap_or("File").to_owned(),
        }
    }

    pub(crate) fn column(self) -> i64 {
        Self::ALL.iter().position(|kind| *kind == self).unwrap_or_default() as i64
    }

    pub(crate) fn from_column(value: i64) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::File)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentState {
    /// Waiting for the user to ask for it.
    Pending,
    Queued,
    Downloading,
    Ready,
    Failed,
    Uploading,
    /// To be queued once its chat, a message request, is accepted. Until
    /// then the user can ask for it.
    #[serde(rename = "pending")]
    Held,
}

impl AttachmentState {
    const ALL: [Self; 7] = [
        Self::Pending,
        Self::Queued,
        Self::Downloading,
        Self::Ready,
        Self::Failed,
        Self::Uploading,
        Self::Held,
    ];

    pub(crate) fn column(self) -> i64 {
        Self::ALL.iter().position(|state| *state == self).unwrap_or_default() as i64
    }

    pub(crate) fn from_column(value: i64) -> Self {
        usize::try_from(value)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Failed)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Attachment {
    pub id: i64,
    pub kind: AttachmentKind,
    pub content_type: String,
    pub file_name: Option<String>,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub blur_hash: Option<String>,
    /// Absolute path of our copy, once we have it.
    pub path: Option<String>,
    pub state: AttachmentState,
    /// An audio attachment's loudness, a byte per bar.
    #[serde(with = "serde_bytes")]
    pub waveform: Option<Vec<u8>>,
    /// An audio or video attachment's length in seconds.
    pub duration: Option<f64>,
    /// Absolute path of a picture of a video's first frame.
    pub thumbnail: Option<String>,
}

/// What the UI found out playing an attachment.
#[derive(Debug, Default, Deserialize)]
pub struct AttachmentMedia {
    #[serde(default, with = "serde_bytes")]
    pub waveform: Option<Vec<u8>>,
    /// In seconds.
    pub duration: Option<f64>,
    /// A video's first frame, as a JPEG.
    #[serde(default, with = "serde_bytes")]
    pub thumbnail: Option<Vec<u8>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone)]
pub struct NewAttachment {
    pub kind: AttachmentKind,
    pub content_type: String,
    pub file_name: Option<String>,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub blur_hash: Option<String>,
    /// The encoded `AttachmentPointer`, once it's on the CDN.
    pub pointer: Option<Vec<u8>>,
    /// For pointers without a digest: the SHA-256 of the file, which
    /// attachments from the phone's message history come with instead.
    pub plaintext_hash: Option<Vec<u8>>,
    /// Our copy of the file, relative to the data directory.
    pub file: Option<String>,
    pub state: AttachmentState,
    /// An audio attachment's loudness, a byte per bar, as the sender's app
    /// measured it.
    pub waveform: Option<Vec<u8>>,
    /// An audio attachment's length in seconds.
    pub duration: Option<f64>,
}

/// What we need to download an attachment.
pub struct AttachmentDownload {
    pub message_id: i64,
    pub pointer: Vec<u8>,
    pub plaintext_hash: Option<Vec<u8>>,
    pub content_type: String,
    pub file_name: Option<String>,
}

fn fallback_title(id: &str, kind: ConversationKind) -> String {
    match kind {
        ConversationKind::Group => "Unnamed group".to_owned(),
        ConversationKind::Direct => {
            let short: String = id.chars().take(8).collect();
            format!("Unknown ({short})")
        }
    }
}

/// The name we show for a conversation or contact, as SQL over `c`: the
/// nickname first, like Signal-Desktop's `getTitleNoDefault`.
macro_rules! title_sql {
    () => {
        "COALESCE(
            NULLIF(TRIM(COALESCE(c.nickname_given, '') || ' ' || COALESCE(c.nickname_family, '')), ''),
            NULLIF(c.title, ''), NULLIF(c.contact_name, ''), NULLIF(c.profile_name, ''),
            c.e164, c.username)"
    };
}
const TITLE: &str = title_sql!();

/// Whether the conversation `c` is no message request, as SQL: we share
/// our profile there, have them in our contacts, wrote there, a contact
/// brought us into the group, or (`accepted_sql`) they wrote nothing yet.
/// Mirrors Signal-Desktop's `isConversationAccepted`, whose
/// `ignoreEmptyConvo` calls use; our own chat is accepted too, which
/// needs our ACI.
macro_rules! trusted_sql {
    () => {
        "(c.profile_sharing
            OR (c.kind = 0 AND c.contact_name IS NOT NULL)
            OR EXISTS (SELECT 1 FROM messages s
                WHERE s.conversation_id = c.id AND s.kind = 0 AND s.outgoing = 1)
            OR EXISTS (SELECT 1 FROM groups ag JOIN conversations a ON a.id = ag.added_by
                WHERE ag.id = c.id AND (a.profile_sharing OR a.contact_name IS NOT NULL)))"
    };
}
macro_rules! accepted_sql {
    () => {
        concat!(
            "(",
            trusted_sql!(),
            " OR (c.kind = 0 AND NOT EXISTS (SELECT 1 FROM messages r
                WHERE r.conversation_id = c.id AND r.kind = 0 AND r.outgoing = 0)))"
        )
    };
}
/// Whether `c` is someone we trust or share an accepted group with, or
/// such a group.
macro_rules! may_show_avatar_sql {
    () => {
        concat!(
            "((",
            trusted_sql!(),
            " AND (c.kind = 0 OR c.id IN (SELECT id FROM groups WHERE is_member)))
            OR c.id IN (SELECT gm.member FROM group_members gm
                JOIN groups g ON g.id = gm.group_id AND g.is_member
                JOIN conversations c ON c.id = g.id
                WHERE ",
            trusted_sql!(),
            "))"
        )
    };
}
/// Whether something comes through when `c` is muted, as SQL: as set for
/// the chat, or else for all of them. Signal-Desktop's
/// `getNotifyWhileMuted`.
macro_rules! notify_sql {
    ($column:literal, $default:literal) => {
        concat!(
            "COALESCE(c.",
            $column,
            ", (SELECT value = 'true' FROM items WHERE key = '",
            $column,
            "'), ",
            $default,
            ")"
        )
    };
}

fn display_name(connection: &rusqlite::Connection, id: &str) -> String {
    connection
        .query_row(
            &format!("SELECT {TITLE}, c.kind FROM conversations c WHERE c.id = ?1"),
            [id],
            |row| {
                let title: Option<String> = row.get(0)?;
                let kind = ConversationKind::from_column(row.get(1)?);
                Ok(title.unwrap_or_else(|| fallback_title(id, kind)))
            },
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| fallback_title(id, ConversationKind::Direct))
}

/// The text of a service message, with current names.
fn render_service(connection: &rusqlite::Connection, local_aci: &str, data: &str) -> String {
    match serde_json::from_str::<GroupChange>(data) {
        Ok(change) => describe_change(&change, |id| {
            (id != local_aci).then(|| display_name(connection, id))
        }),
        Err(_) => "The group was updated.".to_owned(),
    }
}

fn is_alert(change: &GroupChange) -> bool {
    change
        .updates
        .iter()
        .any(|update| matches!(update, GroupUpdate::DeliveryIssue { .. }))
}

/// Keeps the next id, for a message that didn't decrypt and may come
/// again: it's the counter Signal-Desktop's `received_at` is.
pub(crate) fn keep_place(connection: &rusqlite::Connection) -> rusqlite::Result<i64> {
    let place = connection
        .query_row(
            "UPDATE sqlite_sequence SET seq = seq + 1 WHERE name = 'messages' RETURNING seq",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(place) = place {
        return Ok(place);
    }
    connection.execute("INSERT INTO sqlite_sequence (name, seq) VALUES ('messages', 1)", [])?;
    Ok(1)
}

/// Whether a message that came again can still take its place: not when
/// what came after it was seen, or this one never would be. Mirrors the
/// `wasOpened` of Signal-Desktop's retryPlaceholders.
fn place_is_free(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    place: i64,
) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM messages WHERE id = ?2)
            AND NOT EXISTS (SELECT 1 FROM messages
                WHERE conversation_id = ?1 AND id > ?2 AND read = 1 AND kind != ?3)",
        params![conversation_id, place, KIND_GROUP_CHANGE],
        |row| row.get(0),
    )
}

/// Stores a message and its attachments unless we have it already, and
/// moves its chat up. Returns its id if it was new: the next one, or
/// `place`.
pub(crate) fn insert_message_row(
    connection: &rusqlite::Connection,
    message: &NewMessage<'_>,
    read: bool,
    place: Option<i64>,
) -> Result<Option<i64>> {
    let inserted = connection.execute(
        "INSERT OR IGNORE INTO messages
            (conversation_id, author, author_device, sent_at, received_at,
             outgoing, body, status, read, quote_sent_at, quote_author,
             quote_text, quote_content_type, quote_file_name, expire_timer, expires_at,
             body_ranges, id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
             ?18)",
        params![
            message.conversation_id,
            message.author,
            message.author_device,
            message.sent_at as i64,
            message.received_at as i64,
            message.outgoing,
            message.body,
            message.status.column(),
            read,
            message.quote.map(|quote| quote.sent_at as i64),
            message.quote.map(|quote| quote.author.as_str()),
            message.quote.map(|quote| {
                crate::text::plain(&quote.text, &quote.ranges, |id| display_name(connection, id))
            }),
            message.quote.and_then(|quote| quote.content_type.as_deref()),
            message.quote.and_then(|quote| quote.file_name.as_deref()),
            message.expire_timer,
            message.expires_at.map(|at| at as i64),
            ranges_column(message.body_ranges)?,
            place,
        ],
    )?;
    if inserted == 0 {
        return Ok(None);
    }
    let id = connection.last_insert_rowid();
    // The first long text is the body, any others go, like
    // Signal-Desktop's partitionBodyAndNormalAttachments.
    let (long_texts, files): (Vec<_>, Vec<_>) =
        message.attachments.iter().partition(|attachment| long_text::is_long_text(attachment));
    if let Some(long_text) = long_texts.first() {
        insert_attachment_row(connection, id, long_text::POSITION, long_text)?;
    }
    for (position, attachment) in files.into_iter().enumerate() {
        insert_attachment_row(connection, id, position as i64, attachment)?;
    }
    if let Some(preview) = message.link_preview {
        link_previews::insert(connection, id, preview)?;
    }
    connection.execute(
        "UPDATE conversations SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
        params![message.conversation_id, message.sent_at as i64],
    )?;
    Ok(Some(id))
}

/// Stores one of a message's attachments; a link preview's picture is at
/// position -1 and a long text at -2, out of the message's list.
pub(crate) fn insert_attachment_row(
    connection: &rusqlite::Connection,
    message_id: i64,
    position: i64,
    attachment: &NewAttachment,
) -> Result<()> {
    let queued_at = (attachment.state == AttachmentState::Queued).then(|| now_millis() as i64);
    connection.execute(
        "INSERT INTO attachments
            (message_id, position, kind, content_type, file_name, size,
             width, height, blur_hash, pointer, plaintext_hash, file, state,
             waveform, duration, queued_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            message_id,
            position,
            attachment.kind.column(),
            attachment.content_type,
            attachment.file_name,
            attachment.size as i64,
            attachment.width,
            attachment.height,
            attachment.blur_hash,
            attachment.pointer,
            attachment.plaintext_hash,
            attachment.file,
            attachment.state.column(),
            attachment.waveform,
            attachment.duration,
            queued_at,
        ],
    )?;
    Ok(())
}

impl Store {
    pub fn ensure_conversation(&self, id: &str, kind: ConversationKind) -> Result<()> {
        self.connection().execute(
            "INSERT OR IGNORE INTO conversations (id, kind) VALUES (?1, ?2)",
            params![id, kind.column()],
        )?;
        Ok(())
    }

    pub fn set_conversation_e164(&self, id: &str, e164: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET e164 = ?2 WHERE id = ?1",
            params![id, e164],
        )?;
        Ok(())
    }

    /// Someone's username, as the phone keeps it.
    pub fn set_username(&self, id: &str, username: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET username = NULLIF(?2, '') WHERE id = ?1",
            params![id, username],
        )?;
        Ok(())
    }

    pub fn set_conversation_title(&self, id: &str, title: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    /// Whether we share our profile with someone, or a group, and blocked
    /// or hid them, as the phone keeps it. Each only when it changed since
    /// the phone last said: the storage service is read only for us, so
    /// what we do here isn't in there until the phone has heard of it.
    pub fn apply_phone_contact_state(
        &self,
        id: &str,
        profile_sharing: bool,
        blocked: bool,
        hidden: bool,
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations
             SET profile_sharing = IIF(phone_profile_sharing IS ?2, profile_sharing, ?2),
                blocked = IIF(phone_blocked IS ?3, blocked, ?3),
                hidden = IIF(phone_hidden IS ?4, hidden, ?4),
                phone_profile_sharing = ?2, phone_blocked = ?3, phone_hidden = ?4
             WHERE id = ?1",
            params![id, profile_sharing, blocked, hidden],
        )?;
        Ok(())
    }

    /// Blocks someone or unblocks them. Like Signal's message request
    /// responses, blocking also stops sharing our profile with them and
    /// unblocking starts it again. Mirrors Signal-Desktop's
    /// `applyMessageRequestResponse`.
    pub fn set_blocked(&self, id: &str, blocked: bool) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations
             SET blocked = ?2, profile_sharing = NOT ?2, hidden = hidden AND ?2
             WHERE id = ?1",
            params![id, blocked],
        )?;
        Ok(())
    }

    /// Whether calls, mentions of us and replies to us come through when a
    /// chat is muted, or any chat (`None`), as set on the phone. What's not
    /// set for a chat goes by what is for all of them.
    pub fn set_notify_while_muted(
        &self,
        id: Option<&str>,
        calls: Option<bool>,
        mentions: Option<bool>,
        replies: Option<bool>,
    ) -> Result<()> {
        if let Some(id) = id {
            self.connection().execute(
                "UPDATE conversations
                 SET notify_calls = ?2, notify_mentions = ?3, notify_replies = ?4
                 WHERE id = ?1",
                params![id, calls, mentions, replies],
            )?;
            return Ok(());
        }
        for (item, value) in
            NOTIFY_WHILE_MUTED_ITEMS.into_iter().zip([calls, mentions, replies])
        {
            match value {
                Some(value) => self.put_item(item, &value)?,
                None => self.remove_item(item)?,
            }
        }
        Ok(())
    }

    /// The phone blocked someone, or unblocked them.
    pub fn apply_phone_blocked(&self, id: &str, blocked: bool) -> Result<()> {
        self.set_blocked(id, blocked)?;
        self.connection().execute(
            "UPDATE conversations SET phone_blocked = ?2 WHERE id = ?1",
            params![id, blocked],
        )?;
        Ok(())
    }

    /// The phone's list of the people and groups it blocked. Who it says
    /// something new about is blocked or unblocked, and returned: what we
    /// do here takes a while to be in its list. People that aren't in it
    /// stay blocked unless it `lists_people`.
    pub fn apply_phone_blocks(
        &self,
        listed: &BTreeSet<String>,
        lists_people: bool,
    ) -> Result<Vec<String>> {
        let known = {
            let connection = self.connection();
            let mut statement =
                connection.prepare("SELECT id, kind = 0 FROM conversations WHERE phone_blocked = 1")?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<std::result::Result<BTreeMap<String, bool>, _>>()?
        };
        let mut changed = Vec::new();
        for id in listed.iter().filter(|id| !known.contains_key(*id)) {
            self.apply_phone_blocked(id, true)?;
            changed.push(id.clone());
        }
        for (id, person) in known {
            if !listed.contains(&id) && (lists_people || !person) {
                self.apply_phone_blocked(&id, false)?;
                changed.push(id);
            }
        }
        Ok(changed)
    }

    /// Whose number this is, as far as we know.
    pub fn conversation_with_number(&self, e164: &str) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT id FROM conversations WHERE e164 = ?1 AND kind = 0",
                [e164],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn is_blocked(&self, id: &str) -> Result<bool> {
        Ok(self
            .connection()
            .query_row("SELECT blocked FROM conversations WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .unwrap_or_default())
    }

    /// Leaves out those we blocked, who get nothing from us, in groups
    /// neither: Signal-Desktop's `getValidRecipients`.
    pub fn without_blocked(&self, people: Vec<ServiceId>) -> Result<Vec<ServiceId>> {
        let connection = self.connection();
        let mut statement =
            connection.prepare("SELECT id FROM conversations WHERE blocked = 1")?;
        let blocked = statement
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<HashSet<String>, _>>()?;
        Ok(people
            .into_iter()
            .filter(|person| !blocked.contains(&person.service_id_string()))
            .collect())
    }

    /// We share our profile with someone from now on, as when calling
    /// them.
    pub fn share_profile(&self, id: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET profile_sharing = 1 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// We deleted a message request.
    pub fn stop_sharing_profile(&self, id: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET profile_sharing = 0 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// Whether a chat is no message request (`accepted_sql`).
    pub fn is_accepted(&self, id: &str) -> Result<bool> {
        self.check(id, concat!("SELECT ", accepted_sql!(), " FROM conversations c WHERE c.id = ?1"))
    }

    /// Whether someone's calls ring: their chat is accepted, not only empty.
    pub fn is_trusted(&self, id: &str) -> Result<bool> {
        self.check(id, concat!("SELECT ", trusted_sql!(), " FROM conversations c WHERE c.id = ?1"))
    }

    fn check(&self, id: &str, query: &str) -> Result<bool> {
        if id == self.local_aci() {
            return Ok(true);
        }
        Ok(self
            .connection()
            .query_row(query, [id], |row| row.get(0))
            .optional()?
            .unwrap_or_default())
    }

    /// We accepted a message request: we share our profile there and it's
    /// unblocked, like Signal-Desktop's applyMessageRequestResponse. Who
    /// wrote there learns now what we read of it.
    pub fn accept(&self, id: &str) -> Result<()> {
        let request = !self.is_accepted(id)?;
        let mut connection = self.connection();
        let connection = connection.savepoint()?;
        connection.execute(
            "UPDATE conversations SET profile_sharing = 1, blocked = 0, hidden = 0 WHERE id = ?1",
            [id],
        )?;
        if request {
            let mut statement = connection.prepare(
                "SELECT author, IIF(edit_unread, sent_at, COALESCE(edited_at, sent_at))
                 FROM messages
                 WHERE conversation_id = ?1 AND read = 1 AND outgoing = 0 AND kind = 0
                 ORDER BY id",
            )?;
            let read = statement
                .query_map([id], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(statement);
            receipts::queue(&connection, ReceiptKind::Read, id, &read, now_millis())?;
        }
        connection.commit()?;
        Ok(())
    }

    /// Whether someone's photo, or a group's, has to wait: until we accept
    /// them or share a group with them, like in Signal-Desktop's
    /// `setAndMaybeFetchProfileAvatar` and `applyNewAvatar`.
    pub fn hold_avatar(&self, id: &str, has_avatar: bool) -> Result<bool> {
        let hold = has_avatar
            && !self.check(
                id,
                concat!("SELECT ", may_show_avatar_sql!(), " FROM conversations c WHERE c.id = ?1"),
            )?;
        self.connection().execute(
            "UPDATE conversations SET avatar_waits = ?2 WHERE id = ?1 AND avatar_waits != ?2",
            params![id, hold],
        )?;
        Ok(hold)
    }

    pub fn has_group(&self, id: &str) -> Result<bool> {
        Ok(self.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM groups WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Who brought us into a group we first heard of from them.
    pub fn set_group_added_by(&self, id: &str, added_by: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE groups SET added_by = ?2 WHERE id = ?1 AND added_by IS NULL",
            params![id, added_by],
        )?;
        Ok(())
    }

    pub fn set_server_guid(&self, message_id: i64, guid: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE messages SET server_guid = ?2 WHERE id = ?1",
            params![message_id, guid],
        )?;
        Ok(())
    }

    /// The token the server sent with someone's latest message, which a
    /// spam report about them includes.
    pub fn set_report_spam_token(&self, id: &str, token: &[u8]) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET report_spam_token = ?2 WHERE id = ?1",
            params![id, token],
        )?;
        Ok(())
    }

    /// What a spam report about someone sends: their token and the server
    /// GUIDs of their newest messages, three like the server takes.
    /// Mirrors Signal-Desktop's `getMessageServerGuidsForSpam`.
    pub fn spam_report(&self, id: &str) -> Result<(Option<Vec<u8>>, Vec<String>)> {
        let connection = self.connection();
        let token = connection
            .query_row(
                "SELECT report_spam_token FROM conversations WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten();
        let mut statement = connection.prepare(
            "SELECT DISTINCT server_guid FROM messages
             WHERE conversation_id = ?1 AND outgoing = 0 AND server_guid IS NOT NULL
             ORDER BY id DESC
             LIMIT 3",
        )?;
        let guids = statement
            .query_map([id], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok((token, guids))
    }

    pub fn set_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET archived = ?2 WHERE id = ?1",
            params![id, archived],
        )?;
        Ok(())
    }

    /// Archives or brings back a chat from what the phone says, when that
    /// changed since it last said it.
    pub fn apply_phone_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET archived = ?2, phone_archived = ?2
             WHERE id = ?1 AND phone_archived IS NOT ?2",
            params![id, archived],
        )?;
        Ok(())
    }

    pub fn set_marked_unread(&self, id: &str, marked: bool) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET marked_unread = ?2 WHERE id = ?1",
            params![id, marked],
        )?;
        Ok(())
    }

    /// Like `apply_phone_archived`, for marking a chat unread.
    pub fn apply_phone_marked_unread(&self, id: &str, marked: bool) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET marked_unread = ?2, phone_marked_unread = ?2
             WHERE id = ?1 AND phone_marked_unread IS NOT ?2",
            params![id, marked],
        )?;
        Ok(())
    }

    /// Pins a chat after the pinned ones, which brings it back from the
    /// archive, or unpins it. False when as many chats as Signal allows are
    /// pinned already.
    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<bool> {
        let connection = self.connection();
        if !pinned {
            connection.execute(
                "UPDATE conversations SET pinned = NULL WHERE id = ?1",
                [id],
            )?;
            return Ok(true);
        }
        let (count, last): (u32, Option<u32>) = connection.query_row(
            "SELECT COUNT(*), MAX(pinned) FROM conversations
             WHERE pinned IS NOT NULL AND id != ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if count >= MAX_PINNED {
            return Ok(false);
        }
        connection.execute(
            "UPDATE conversations SET pinned = ?2, archived = 0 WHERE id = ?1 AND pinned IS NULL",
            params![id, last.unwrap_or_default() + 1],
        )?;
        Ok(true)
    }

    /// The chats pinned on the phone, in its order, instead of ours.
    pub fn apply_phone_pins(&self, ids: &[String]) -> Result<()> {
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        transaction.execute("UPDATE conversations SET pinned = NULL", [])?;
        for (index, id) in ids.iter().enumerate() {
            transaction.execute(
                "UPDATE conversations SET pinned = ?2, archived = 0 WHERE id = ?1",
                params![id, index as u32 + 1],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// A new message brings an archived chat back, unless it's muted and
    /// the phone keeps muted chats archived. Mirrors Signal-Desktop's
    /// `canConversationBeUnarchived`.
    pub fn unarchive_for_message(&self, id: &str) -> Result<()> {
        let keep_muted = self.item::<bool>(KEEP_MUTED_ARCHIVED_ITEM)?.unwrap_or_default();
        self.connection().execute(
            "UPDATE conversations SET archived = 0
             WHERE id = ?1 AND archived = 1 AND (muted_until <= ?2 OR NOT ?3)",
            params![id, now_millis() as i64, keep_muted],
        )?;
        Ok(())
    }

    /// The newest messages whose text has `query` in it, ignoring case,
    /// in every chat or in one. SQLite only folds ASCII case, so the
    /// matching happens here.
    pub fn search_messages(
        &self,
        query: &str,
        conversation_id: Option<&str>,
    ) -> Result<Vec<SearchResult>> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT id, conversation_id, author, outgoing, sent_at, body, body_ranges
             FROM messages
             WHERE kind = 0 AND deleted = 0 AND body IS NOT NULL AND body != ''
                AND (?1 IS NULL OR conversation_id = ?1)
             ORDER BY id DESC",
        )?;
        let limit = if conversation_id.is_some() {
            CHAT_SEARCH_LIMIT
        } else {
            SEARCH_LIMIT
        };
        let mut rows = statement.query([conversation_id])?;
        let mut results = Vec::new();
        while let Some(row) = rows.next()? {
            let body: String = row.get(5)?;
            let ranges = ranges_from_column(row.get(6)?);
            let text = crate::text::plain(&body, &ranges, |id| display_name(&connection, id));
            if !text.to_lowercase().contains(&query) {
                continue;
            }
            results.push(SearchResult {
                message_id: row.get(0)?,
                conversation_id: row.get(1)?,
                author: row.get(2)?,
                outgoing: row.get(3)?,
                sent_at: row.get::<_, i64>(4)? as u64,
                text,
            });
            if results.len() == limit {
                break;
            }
        }
        Ok(results)
    }

    /// What the app calls someone or a chat.
    pub fn display_name(&self, id: &str) -> String {
        display_name(&self.connection(), id)
    }

    /// Muted until `until` (milliseconds), 0 for not muted.
    pub fn set_muted_until(&self, id: &str, until: u64) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET muted_until = ?2 WHERE id = ?1",
            params![id, until.min(i64::MAX as u64) as i64],
        )?;
        Ok(())
    }

    /// Like `apply_phone_archived`, for muting.
    pub fn apply_phone_muted_until(&self, id: &str, until: u64) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET muted_until = ?2, phone_muted_until = ?2
             WHERE id = ?1 AND phone_muted_until IS NOT ?2",
            params![id, until.min(i64::MAX as u64) as i64],
        )?;
        Ok(())
    }

    /// Our nickname for someone and a note about them, set here. The
    /// storage service is read only for us, so they stay on this device.
    pub fn set_nickname(&self, id: &str, given: &str, family: &str, note: &str) -> Result<()> {
        let filled = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        self.connection().execute(
            "UPDATE conversations SET nickname_given = ?2, nickname_family = ?3, note = ?4
             WHERE id = ?1",
            params![id, filled(given), filled(family), filled(note)],
        )?;
        Ok(())
    }

    /// The phone's nickname for someone, when it changed since it last
    /// said, like `apply_phone_archived`.
    pub fn apply_phone_nickname(&self, id: &str, given: &str, family: &str) -> Result<()> {
        let filled = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let said = serde_json::to_string(&[given, family])?;
        self.connection().execute(
            "UPDATE conversations
             SET nickname_given = ?2, nickname_family = ?3, phone_nickname = ?4
             WHERE id = ?1 AND phone_nickname IS NOT ?4",
            params![id, filled(given), filled(family), said],
        )?;
        Ok(())
    }

    /// Like `apply_phone_nickname`, for the note.
    pub fn apply_phone_note(&self, id: &str, note: &str) -> Result<()> {
        let note = Some(note.trim()).filter(|note| !note.is_empty());
        self.connection().execute(
            "UPDATE conversations SET note = ?2, phone_note = ?3
             WHERE id = ?1 AND phone_note IS NOT ?3",
            params![id, note, note.unwrap_or_default()],
        )?;
        Ok(())
    }

    /// The name from the phone's address book.
    pub fn set_contact_name(&self, id: &str, name: Option<&str>) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET contact_name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// A profile name the phone knew, until we fetch the profile ourselves.
    pub fn set_profile_name_if_unknown(&self, id: &str, name: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET profile_name = ?2 WHERE id = ?1 AND profile_name IS NULL",
            params![id, name],
        )?;
        Ok(())
    }

    /// The same, but when the phone knows another name than we do, their
    /// profile is to be fetched again.
    pub fn apply_phone_profile_name(&self, id: &str, name: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations
             SET profile_fetched_at = IIF(profile_name != ?2, 0, profile_fetched_at),
                profile_name = COALESCE(profile_name, ?2)
             WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Someone's profile key, if they shared it with us.
    pub fn profile_key(&self, id: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT profile_key FROM conversations WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten()
            .filter(|key| key.len() == 32))
    }

    /// Returns whether the key is new, in which case the profile needs
    /// fetching again.
    pub fn set_conversation_profile_key(&self, id: &str, profile_key: &[u8]) -> Result<bool> {
        let changed = self.connection().execute(
            "UPDATE conversations SET profile_key = ?2
             WHERE id = ?1 AND (profile_key IS NULL OR profile_key != ?2)",
            params![id, profile_key],
        )?;
        Ok(changed > 0)
    }

    /// People we talk to, directly or in a group, whose profile we haven't
    /// fetched with the current profile key or not since `stale_before`:
    /// their id, profile key and the last key their profile decrypted
    /// with. Other contacts are left alone to stay clear of the server's
    /// rate limits.
    pub fn profiles_to_fetch(
        &self,
        stale_before: u64,
    ) -> Result<Vec<(String, Vec<u8>, Option<Vec<u8>>)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            concat!(
                "SELECT c.id, c.profile_key, c.last_profile_key FROM conversations c
                 WHERE c.kind = 0 AND c.profile_key IS NOT NULL
                    AND (c.profile_fetched_key IS NULL
                        OR c.profile_fetched_key != c.profile_key
                        OR c.profile_fetched_at < ?1
                        OR (c.avatar_waits AND ",
                may_show_avatar_sql!(),
                "))
                    AND (c.last_activity > 0
                        OR EXISTS (SELECT 1 FROM group_members g WHERE g.member = c.id)
                        OR EXISTS (SELECT 1 FROM messages m WHERE m.author = c.id))"
            ),
        )?;
        let rows = statement.query_map([stale_before as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// A profile name read from their profile; one that couldn't be read
    /// leaves the name we had, like Signal-Desktop's `doGetProfile`.
    pub fn set_profile_name(&self, id: &str, name: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET profile_name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Their About and its emoji; none when their profile has none.
    pub fn set_profile_about(
        &self,
        id: &str,
        about: Option<&str>,
        about_emoji: Option<&str>,
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET about = ?2, about_emoji = ?3 WHERE id = ?1",
            params![id, about, about_emoji],
        )?;
        Ok(())
    }

    /// Notes when we last asked for their profile and with which key, and
    /// the key it decrypted with, if it did.
    pub fn mark_profile_fetched(
        &self,
        id: &str,
        fetched_with: &[u8],
        fetched_at: u64,
        decrypted_with: Option<&[u8]>,
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations
             SET profile_fetched_key = ?2, profile_fetched_at = ?3,
                last_profile_key = COALESCE(?4, last_profile_key)
             WHERE id = ?1",
            params![id, fetched_with, fetched_at as i64, decrypted_with],
        )?;
        Ok(())
    }

    pub fn set_profile(
        &self,
        id: &str,
        profile: &crate::profiles::Profile,
        fetched_with: &[u8],
        fetched_at: u64,
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations
             SET profile_name = ?2, about = ?3, about_emoji = ?4,
                profile_fetched_key = ?5, profile_fetched_at = ?6,
                sealed_sender = COALESCE(?7, sealed_sender)
             WHERE id = ?1",
            params![
                id,
                profile.name,
                profile.about,
                profile.about_emoji,
                fetched_with,
                fetched_at as i64,
                profile.sealed_sender.map(SealedSender::column),
            ],
        )?;
        Ok(())
    }

    /// Whether someone takes sealed messages, and their profile key for
    /// the access key.
    pub fn sealed_sender(&self, id: &str) -> Result<(SealedSender, Option<Vec<u8>>)> {
        Ok(self
            .connection()
            .query_row(
                "SELECT sealed_sender, profile_key FROM conversations WHERE id = ?1",
                [id],
                |row| Ok((SealedSender::from_column(row.get(0)?), row.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn set_sealed_sender(&self, id: &str, state: SealedSender) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET sealed_sender = ?2 WHERE id = ?1",
            params![id, state.column()],
        )?;
        Ok(())
    }

    /// Asks for the profile of a direct conversation to be fetched again
    /// if it's older than `stale_before`. Returns whether it is.
    pub fn expire_profile(&self, id: &str, stale_before: u64) -> Result<bool> {
        let changed = self.connection().execute(
            "UPDATE conversations SET profile_fetched_at = 0
             WHERE id = ?1 AND kind = 0 AND profile_key IS NOT NULL
                AND profile_fetched_at < ?2",
            params![id, stale_before as i64],
        )?;
        Ok(changed > 0)
    }

    /// Stores a message unless we already have it, which happens when the
    /// server redelivers. Returns the stored message if it was new.
    pub fn insert_message(&self, message: &NewMessage<'_>) -> Result<Option<Message>> {
        self.insert_message_at(message, None)
    }

    /// The same, for one that came again and may have a place kept.
    pub fn insert_message_at(
        &self,
        message: &NewMessage<'_>,
        place: Option<i64>,
    ) -> Result<Option<Message>> {
        let connection = self.connection();
        let place = match place {
            Some(place) if place_is_free(&connection, message.conversation_id, place)? => {
                Some(place)
            }
            _ => None,
        };
        let Some(id) = insert_message_row(&connection, message, message.outgoing, place)? else {
            return Ok(None);
        };
        if message.outgoing {
            early_changes::take_receipts(&connection, id, message.sent_at)?;
        }
        let row = connection.query_row(
            &format!("{MESSAGE_QUERY} WHERE id = ?1"),
            [id],
            message_from_row,
        )?;
        Ok(Some(self.finish_message(&connection, row)?))
    }

    /// Stores a group change as a service message, unless we have it.
    pub fn insert_group_change(
        &self,
        conversation_id: &str,
        author: &str,
        author_device: u32,
        sent_at: u64,
        received_at: u64,
        change: &GroupChange,
    ) -> Result<Option<Message>> {
        let data = serde_json::to_string(change)?;
        let local_aci = self.local_aci();
        let connection = self.connection();
        let inserted = connection.execute(
            "INSERT OR IGNORE INTO messages
                (conversation_id, author, author_device, sent_at, received_at,
                 outgoing, status, read, kind, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)",
            params![
                conversation_id,
                author,
                author_device,
                sent_at as i64,
                received_at as i64,
                author == local_aci,
                MessageStatus::Delivered.column(),
                KIND_GROUP_CHANGE,
                data,
            ],
        )?;
        if inserted == 0 {
            return Ok(None);
        }
        let id = connection.last_insert_rowid();
        connection.execute(
            "UPDATE conversations SET last_activity = MAX(last_activity, ?2) WHERE id = ?1",
            params![conversation_id, sent_at as i64],
        )?;
        Ok(Some(Message {
            id,
            conversation_id: conversation_id.to_owned(),
            author: author.to_owned(),
            outgoing: author == local_aci,
            sent_at,
            body: render_service(&connection, &local_aci, &data),
            status: MessageStatus::Delivered,
            service: true,
            alert: is_alert(change),
            unread: false,
            edited: false,
            edited_at: None,
            deleted: false,
            attachments: Vec::new(),
            quote: None,
            reactions: Vec::new(),
            expire_timer: 0,
            expires_at: None,
            body_ranges: Vec::new(),
            call: None,
            link_preview: None,
            unsupported: false,
            viewed: false,
            poll: None,
            contact: None,
            view_once: false,
            deleted_by: None,
            send_again: false,
            notice_target: pin_target(&connection, &data)?,
        }))
    }

    /// `recipient` got or read what we sent at `sent_at`, their receipt
    /// coming at `at`: raises our message's status, returning it if that
    /// changed, and remembers who got or read it. One for what it said
    /// before an edit doesn't count for what it says now, as in
    /// Signal-Desktop, where each version has its own
    /// `sendStateByConversationId`. One that comes before our phone's copy
    /// of the message waits for it.
    pub fn record_receipt(
        &self,
        recipient: &str,
        sent_at: u64,
        status: MessageStatus,
        at: u64,
    ) -> Result<Option<Message>> {
        let id = {
            let connection = self.connection();
            let Some(id) = sent_message(&connection, &self.local_aci(), sent_at)? else {
                let until = now_millis() + early_changes::SYNC_MAX_AGE;
                early_changes::keep_receipt(&connection, recipient, sent_at, status, at, until)?;
                return Ok(None);
            };
            let read = status >= MessageStatus::Read;
            connection.execute(
                "INSERT INTO receipts (message_id, recipient, delivered_at, read_at)
                 SELECT id, ?3, ?4, CASE WHEN ?5 THEN ?4 END FROM messages
                 WHERE id = ?1 AND COALESCE(edited_at, sent_at) = ?2
                 ON CONFLICT (message_id, recipient) DO UPDATE SET
                    delivered_at = COALESCE(delivered_at, excluded.delivered_at),
                    read_at = COALESCE(read_at, excluded.read_at)",
                params![id, sent_at as i64, recipient, at as i64, read],
            )?;
            let raised = connection.execute(
                "UPDATE messages SET status = ?3
                 WHERE id = ?1 AND COALESCE(edited_at, sent_at) = ?2 AND status < ?3",
                params![id, sent_at as i64, status.column()],
            )?;
            if raised == 0 {
                return Ok(None);
            }
            id
        };
        self.message(id)
    }

    pub fn conversation(&self, id: &str) -> Result<Option<Conversation>> {
        let connection = self.connection();
        // Cached, as each message that comes in asks for its chat again.
        let row = connection
            .prepare_cached(&format!("{CONVERSATION_QUERY} WHERE c.id = ?1"))?
            .query_row([id], conversation_from_row)
            .optional()?;
        Ok(row.map(|row| row.finish(self, &connection)))
    }

    /// Every conversation and contact we know, newest activity first.
    pub fn conversations(&self) -> Result<Vec<Conversation>> {
        let connection = self.connection();
        let mut statement = connection.prepare(&format!(
            "{CONVERSATION_QUERY} ORDER BY c.last_activity DESC"
        ))?;
        let rows = statement
            .query_map([], conversation_from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .map(|row| row.finish(self, &connection))
            .collect())
    }

    /// Up to `limit` messages before `before_id` (or the newest ones),
    /// oldest first.
    pub fn messages(
        &self,
        conversation_id: &str,
        before_id: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let page = before_id.map_or(Page::Newest, Page::Before);
        self.load_messages(conversation_id, page, limit, |loaded| loaded.messages)
    }

    /// Some of a chat's messages in the order they came, which is that of
    /// their ids: like in Signal's apps, one that was long on its way is
    /// among the newest and not where nobody looks anymore.
    ///
    /// Nothing changes until `then` is done with them: events about what
    /// changes later come after the one it pushes.
    pub fn load_messages<R>(
        &self,
        conversation_id: &str,
        page: Page,
        limit: u32,
        then: impl FnOnce(Messages) -> R,
    ) -> Result<R> {
        let connection = self.connection();
        let request = page == Page::Opening && is_message_request(&connection, conversation_id)?;
        let unread = match page {
            Page::Opening | Page::Around(_) if !request => {
                oldest_unread(&connection, conversation_id)?
            }
            _ => None,
        };
        let page = match page {
            Page::Opening if request => Page::After(0),
            Page::Opening => unread.map_or(Page::Newest, Page::Around),
            page => page,
        };
        let load = |condition: &str, id: i64, limit: u32| -> Result<Vec<Message>> {
            connection
                .prepare(&format!(
                    "{MESSAGE_QUERY} WHERE conversation_id = ?1 AND {condition} LIMIT ?3"
                ))?
                .query_map(params![conversation_id, id, limit], message_from_row)?
                .map(|row| self.finish_message(&connection, row?))
                .collect()
        };
        let before = |id, limit| load("id < ?2 ORDER BY id DESC", id, limit);
        let after = |id| load("id > ?2 ORDER BY id", id, limit);
        let (before, after) = match page {
            Page::Opening | Page::Newest => (before(i64::MAX, limit)?, Vec::new()),
            Page::Before(id) => (before(id, limit)?, Vec::new()),
            Page::After(id) => (Vec::new(), after(id)?),
            Page::Around(id) => (before(id + 1, limit + 1)?, after(id)?),
        };
        let messages: Vec<_> = before.into_iter().rev().chain(after).collect();
        let exists = |condition: &str, message: Option<&Message>| -> Result<bool> {
            let Some(message) = message else {
                return Ok(false);
            };
            Ok(connection.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM messages
                     WHERE conversation_id = ?1 AND {condition})"
                ),
                params![conversation_id, message.id],
                |row| row.get(0),
            )?)
        };
        Ok(then(Messages {
            older: exists("id < ?2", messages.first())?,
            newer: exists("id > ?2", messages.last())?,
            messages,
            unread,
        }))
    }

    pub fn message(&self, id: i64) -> Result<Option<Message>> {
        let connection = self.connection();
        let row = connection
            .query_row(&format!("{MESSAGE_QUERY} WHERE id = ?1"), [id], message_from_row)
            .optional()?;
        row.map(|row| self.finish_message(&connection, row)).transpose()
    }

    fn finish_message(&self, connection: &rusqlite::Connection, row: MessageRow) -> Result<Message> {
        let mut message = row.message;
        if let Some(data) = row.data {
            message.body = render_service(connection, &self.local_aci(), &data);
            message.alert = serde_json::from_str(&data).is_ok_and(|change| is_alert(&change));
            message.notice_target = pin_target(connection, &data)?;
        }
        message.attachments = self.attachments_of(connection, message.id)?;
        if let Some(quote) = row.quote {
            message.quote = Some(self.resolve_quote(connection, quote)?);
        }
        message.reactions = self.reactions_of(connection, message.id)?;
        message.link_preview = self.link_preview_of(connection, message.id)?;
        message.poll = self.poll_of(connection, message.id)?;
        message.contact = self.shared_contact_of(connection, message.id)?;
        message.send_again = message.outgoing
            && message.status == MessageStatus::Failed
            && crate::outbox::can_send_again(connection, message.id)?;
        Ok(message)
    }

    fn reactions_of(
        &self,
        connection: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Vec<Reaction>> {
        let local_aci = self.local_aci();
        let mut statement = connection.prepare_cached(
            "SELECT emoji, reactor FROM reactions WHERE message_id = ?1 ORDER BY sent_at",
        )?;
        let mut result: Vec<Reaction> = Vec::new();
        let rows = statement.query_map([message_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (emoji, reactor) = row?;
            let chosen = reactor == local_aci;
            match result.iter_mut().find(|reaction| reaction.emoji == emoji) {
                Some(reaction) => {
                    reaction.chosen |= chosen;
                    reaction.reactors.push(reactor);
                }
                None => result.push(Reaction {
                    emoji,
                    reactors: vec![reactor],
                    chosen,
                }),
            }
        }
        Ok(result)
    }

    /// `reactor` reacted to message `id` with `emoji` at `sent_at`, or took
    /// their reaction back. Older reactions than the stored one are ignored,
    /// since they can arrive out of order. Returns whether anything changed.
    pub fn set_reaction(
        &self,
        id: i64,
        reactor: &str,
        emoji: Option<&str>,
        sent_at: u64,
    ) -> Result<bool> {
        let connection = self.connection();
        // Ours are seen; someone else's wait until the chat is read.
        let unread = reactor != self.local_aci();
        let changed = match emoji {
            Some(emoji) => connection.execute(
                "INSERT INTO reactions (message_id, reactor, emoji, sent_at, unread)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (message_id, reactor) DO UPDATE
                 SET emoji = excluded.emoji, sent_at = excluded.sent_at, unread = excluded.unread
                 WHERE excluded.sent_at >= sent_at",
                params![id, reactor, emoji, sent_at as i64, unread],
            )?,
            None => connection.execute(
                "DELETE FROM reactions
                 WHERE message_id = ?1 AND reactor = ?2 AND sent_at <= ?3",
                params![id, reactor, sent_at as i64],
            )?,
        };
        Ok(changed > 0)
    }

    /// Our current reaction to message `id`.
    pub fn own_reaction(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT emoji FROM reactions WHERE message_id = ?1 AND reactor = ?2",
                params![id, self.local_aci()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Finds the quoted message here, for jumping to it and showing its
    /// photo.
    fn resolve_quote(&self, connection: &rusqlite::Connection, quote: NewQuote) -> Result<Quote> {
        let original: Option<(i64, bool)> =
            match sent_message(connection, &quote.author, quote.sent_at)? {
                Some(id) => connection
                    .query_row(
                        "SELECT id, view_once FROM messages WHERE id = ?1 AND deleted = 0",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?,
                None => None,
            };
        // Signal-Desktop's copyQuote: a view-once photo or video shows
        // only as what it is.
        if let Some((id, true)) = original {
            return Ok(Quote {
                message_id: Some(id),
                author: quote.author,
                text: String::new(),
                media: Some("View-once media".to_owned()),
                thumbnail: None,
            });
        }
        let original = original.map(|(id, _)| id);
        let thumbnail = match original {
            Some(id) => self
                .attachments_of(connection, id)?
                .into_iter()
                .find(|attachment| {
                    matches!(attachment.kind, AttachmentKind::Image | AttachmentKind::Sticker)
                })
                .and_then(|attachment| attachment.path),
            None => None,
        };
        let media = quote.content_type.as_deref().map(|content_type| {
            AttachmentKind::classify(content_type, 0).label(quote.file_name.as_deref())
        });
        Ok(Quote {
            message_id: original,
            author: quote.author,
            text: quote.text,
            media,
            thumbnail,
        })
    }

    /// What a reply to message `id` says about it.
    pub fn quote_of(&self, id: i64) -> Result<Option<NewQuote>> {
        let connection = self.connection();
        let found = connection
            .query_row(
                "SELECT author, COALESCE(edited_at, sent_at), body, body_ranges, view_once
                 FROM messages WHERE id = ?1 AND kind = 0 AND deleted = 0",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)? as u64,
                        row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        ranges_from_column(row.get(3)?),
                        row.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((author, sent_at, text, ranges, view_once)) = found else {
            return Ok(None);
        };
        // Signal-Desktop's makeQuote leaves out what a view-once message
        // had.
        if view_once {
            return Ok(Some(NewQuote {
                sent_at,
                author,
                text: String::new(),
                ranges: Vec::new(),
                content_type: Some("image/jpeg".to_owned()),
                file_name: None,
            }));
        }
        let first = connection
            .query_row(
                "SELECT content_type, file_name FROM attachments
                 WHERE message_id = ?1 AND position >= 0 ORDER BY position LIMIT 1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        Ok(Some(NewQuote {
            sent_at,
            author,
            text,
            ranges,
            content_type: first.as_ref().map(|(content_type, _)| content_type.clone()),
            file_name: first.and_then(|(_, file_name)| file_name),
        }))
    }

    /// What message `id` quotes, which its edits have to repeat to keep.
    pub fn quote_in(&self, id: i64) -> Result<Option<NewQuote>> {
        Ok(self
            .connection()
            .query_row(&format!("{MESSAGE_QUERY} WHERE id = ?1"), [id], message_from_row)
            .optional()?
            .and_then(|row| row.quote))
    }

    /// An edit took away what the message quoted.
    pub fn remove_quote(&self, id: i64) -> Result<()> {
        self.connection().execute(
            "UPDATE messages SET quote_sent_at = NULL, quote_author = NULL, quote_text = NULL,
                quote_content_type = NULL, quote_file_name = NULL
             WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// The text, its formatting and the attachments of message `id`, to
    /// send them again somewhere else.
    pub fn forward_source(
        &self,
        id: i64,
    ) -> Result<Option<(String, Vec<BodyRange>, Vec<NewAttachment>)>> {
        let connection = self.connection();
        let text = connection
            .query_row(
                "SELECT body, body_ranges FROM messages
                 WHERE id = ?1 AND kind = 0 AND deleted = 0 AND unsupported = 0",
                [id],
                |row| {
                    let body = row.get::<_, Option<String>>(0)?.unwrap_or_default();
                    let ranges = crate::text::fitting(&body, ranges_from_column(row.get(1)?));
                    Ok((body, ranges))
                },
            )
            .optional()?;
        let Some((body, ranges)) = text else {
            return Ok(None);
        };
        let mut statement = connection.prepare(
            "SELECT kind, content_type, file_name, size, width, height, blur_hash, pointer, file,
                waveform, duration
             FROM attachments WHERE message_id = ?1 AND position >= 0 ORDER BY position",
        )?;
        let attachments = statement
            .query_map([id], |row| {
                let file: Option<String> = row.get(8)?;
                Ok(NewAttachment {
                    kind: AttachmentKind::from_column(row.get(0)?),
                    content_type: row.get(1)?,
                    file_name: row.get(2)?,
                    size: row.get::<_, i64>(3)? as u64,
                    width: row.get(4)?,
                    height: row.get(5)?,
                    blur_hash: row.get(6)?,
                    pointer: row.get(7)?,
                    plaintext_hash: None,
                    state: if file.is_some() {
                        AttachmentState::Ready
                    } else {
                        AttachmentState::Pending
                    },
                    file,
                    waveform: row.get(9)?,
                    duration: row.get(10)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Some((body, ranges, attachments)))
    }

    fn attachments_of(
        &self,
        connection: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Vec<Attachment>> {
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM attachments a
             WHERE a.message_id = ?1 AND a.position >= 0 ORDER BY a.position"
        ))?;
        let rows = statement.query_map([message_id], |row| self.attachment_from_row(row, 0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Reads `ATTACHMENT_COLUMNS`, starting at column `first`.
    pub(crate) fn attachment_from_row(
        &self,
        row: &rusqlite::Row<'_>,
        first: usize,
    ) -> rusqlite::Result<Attachment> {
        Ok(Attachment {
            id: row.get(first)?,
            kind: AttachmentKind::from_column(row.get(first + 1)?),
            content_type: row.get(first + 2)?,
            file_name: row.get(first + 3)?,
            size: row.get::<_, i64>(first + 4)? as u64,
            width: row.get(first + 5)?,
            height: row.get(first + 6)?,
            blur_hash: row.get(first + 7)?,
            path: row
                .get::<_, Option<String>>(first + 8)?
                .map(|file| self.file_path(&file).to_string_lossy().into_owned()),
            state: AttachmentState::from_column(row.get(first + 9)?),
            waveform: row.get(first + 10)?,
            duration: row.get(first + 11)?,
            thumbnail: row
                .get::<_, Option<String>>(first + 12)?
                .map(|file| self.file_path(&file).to_string_lossy().into_owned()),
        })
    }

    /// Who got and read one of our messages.
    pub fn receipts(&self, message_id: i64) -> Result<Vec<Receipt>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT recipient, delivered_at, read_at FROM receipts
             WHERE message_id = ?1 ORDER BY COALESCE(read_at, delivered_at) DESC",
        )?;
        let rows = statement.query_map([message_id], |row| {
            Ok(Receipt {
                recipient: row.get(0)?,
                delivered_at: row.get::<_, Option<i64>>(1)?.map(|at| at as u64),
                read_at: row.get::<_, Option<i64>>(2)?.map(|at| at as u64),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Looks a message up the way other clients address it: by its author
    /// and when it, or the version of it they saw, was sent.
    pub fn find_message(&self, author: &str, sent_at: u64) -> Result<Option<StoredMessage>> {
        let id = sent_message(&self.connection(), author, sent_at)?;
        id.map_or(Ok(None), |id| self.stored_message(id))
    }

    pub fn stored_message(&self, id: i64) -> Result<Option<StoredMessage>> {
        Ok(self
            .connection()
            .query_row(
                &format!("{STORED_MESSAGE_QUERY} WHERE id = ?1"),
                [id],
                stored_message_from_row,
            )
            .optional()?)
    }

    /// Replaces the text of a message with an edit sent at `edited_at`.
    /// Our own edits start their delivery status over; someone else's are
    /// to be seen, like Signal-Desktop's `edited_messages` which start
    /// unread.
    pub fn edit_message(
        &self,
        id: i64,
        body: &str,
        ranges: &[BodyRange],
        edited_at: u64,
    ) -> Result<()> {
        // What it said until now stays in its history.
        self.connection().execute(
            "INSERT OR IGNORE INTO message_revisions (message_id, sent_at, body, body_ranges)
             SELECT id, COALESCE(edited_at, sent_at), body, body_ranges
             FROM messages WHERE id = ?1",
            [id],
        )?;
        self.connection().execute(
            "UPDATE messages
             SET body = ?2, body_ranges = ?3, edited_at = ?4, edit_count = edit_count + 1,
                status = CASE WHEN outgoing = 1 THEN ?5 ELSE status END,
                edit_unread = NOT outgoing
             WHERE id = ?1",
            params![
                id,
                body,
                ranges_column(ranges)?,
                edited_at as i64,
                MessageStatus::Sent.column()
            ],
        )?;
        let connection = self.connection();
        connection.execute("DELETE FROM receipts WHERE message_id = ?1", [id])?;
        early_changes::take_receipts(&connection, id, edited_at)?;
        Ok(())
    }

    /// An earlier version of an edited message, from the phone's history.
    pub fn insert_revision(
        &self,
        message_id: i64,
        sent_at: u64,
        body: &str,
        ranges: &[BodyRange],
    ) -> Result<()> {
        self.connection().execute(
            "INSERT OR IGNORE INTO message_revisions (message_id, sent_at, body, body_ranges)
             VALUES (?1, ?2, ?3, ?4)",
            params![message_id, sent_at as i64, body, ranges_column(ranges)?],
        )?;
        Ok(())
    }

    /// A message's versions, Signal-Desktop's edit history: what it says
    /// now, then what it said before, newest first.
    pub fn edit_history(&self, id: i64) -> Result<Vec<Revision>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT COALESCE(edited_at, sent_at), body, body_ranges FROM messages
             WHERE id = ?1 AND deleted = 0
             UNION ALL
             SELECT * FROM (SELECT sent_at, body, body_ranges FROM message_revisions
                WHERE message_id = ?1 ORDER BY sent_at DESC)",
        )?;
        let rows = statement.query_map([id], |row| {
            let body = row.get::<_, Option<String>>(1)?.unwrap_or_default();
            let ranges = crate::text::fitting(&body, ranges_from_column(row.get(2)?));
            Ok(Revision {
                sent_at: row.get::<_, i64>(0)? as u64,
                body,
                body_ranges: ranges,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Marks a message whose body says what it has that we can't show.
    pub fn mark_unsupported(&self, id: i64) -> Result<()> {
        self.connection()
            .execute("UPDATE messages SET unsupported = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The author deleted the message for everyone: only a notice stays,
    /// who and when, as Signal-Desktop's deleteForEveryone keeps nothing of
    /// what it said, quoted, linked or got as reactions.
    pub fn mark_deleted(&self, id: i64) -> Result<()> {
        self.remove_attachments(id)?;
        let connection = self.connection();
        crate::send_log::forget_sent_message(&connection, id)?;
        for table in [
            "pinned_messages",
            "polls",
            "message_revisions",
            "reactions",
            "link_previews",
            "shared_contacts",
        ] {
            connection.execute(&format!("DELETE FROM {table} WHERE message_id = ?1"), [id])?;
        }
        connection.execute(
            "UPDATE messages SET deleted = 1, body = NULL, data = NULL, body_ranges = NULL,
                quote_sent_at = NULL, quote_author = NULL, quote_text = NULL,
                quote_content_type = NULL, quote_file_name = NULL
             WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// Removes a message as if it never existed. A conversation left
    /// without messages drops out of the chat list.
    pub fn delete_message(&self, id: i64) -> Result<Option<String>> {
        let Some(message) = self.stored_message(id)? else {
            return Ok(None);
        };
        self.remove_attachments(id)?;
        let connection = self.connection();
        crate::send_log::forget_sent_message(&connection, id)?;
        connection.execute("DELETE FROM messages WHERE id = ?1", [id])?;
        connection.execute(
            "UPDATE conversations SET last_activity = COALESCE(
                (SELECT sent_at FROM messages WHERE conversation_id = ?1
                 ORDER BY id DESC LIMIT 1), 0)
             WHERE id = ?1",
            [&message.conversation_id],
        )?;
        Ok(Some(message.conversation_id))
    }

    /// The newest messages of a chat that our other devices can find by
    /// author and time, newest first: up to `limit`, and only ones that
    /// don't disappear if `lasting`. Mirrors Signal-Desktop's
    /// `getMostRecentAddressableMessages` and
    /// `getMostRecentAddressableNondisappearingMessages`.
    pub fn addressable_messages(
        &self,
        conversation_id: &str,
        limit: u32,
        lasting: bool,
    ) -> Result<Vec<AddressableMessage>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT author, sent_at, expire_timer FROM messages
             WHERE conversation_id = ?1 AND kind = 0 AND (NOT ?2 OR expire_timer = 0)
             ORDER BY id DESC
             LIMIT ?3",
        )?;
        let rows = statement
            .query_map(params![conversation_id, lasting, limit], |row| {
                Ok(AddressableMessage {
                    author: row.get(0)?,
                    sent_at: row.get::<_, i64>(1)? as u64,
                    disappearing: row.get::<_, u32>(2)? > 0,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The newest of these messages, which another device named, if we have
    /// any of them in the chat.
    pub fn newest_of(
        &self,
        conversation_id: &str,
        messages: &[(String, u64)],
    ) -> Result<Option<i64>> {
        let connection = self.connection();
        let mut newest = None;
        for (author, sent_at) in messages {
            let Some(id) = sent_message(&connection, author, *sent_at)? else {
                continue;
            };
            let here: bool = connection.query_row(
                "SELECT conversation_id = ?2 FROM messages WHERE id = ?1",
                params![id, conversation_id],
                |row| row.get(0),
            )?;
            newest = newest.max(here.then_some(id));
        }
        Ok(newest)
    }

    /// Deletes a chat's messages up to `until`, or all of them, with
    /// their files. Unless `keep_in_list`, a chat left without messages
    /// leaves the chat list and the archive until a new one comes, like
    /// Signal's "Delete chat".
    pub fn delete_conversation_messages(
        &self,
        conversation_id: &str,
        until: Option<i64>,
        keep_in_list: bool,
    ) -> Result<()> {
        let until = until.unwrap_or(i64::MAX);
        let files: Vec<String> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT f FROM (
                    SELECT a.file AS f FROM attachments a JOIN messages m ON m.id = a.message_id
                    WHERE m.conversation_id = ?1 AND m.id <= ?2
                    UNION ALL
                    SELECT a.thumbnail FROM attachments a JOIN messages m ON m.id = a.message_id
                    WHERE m.conversation_id = ?1 AND m.id <= ?2)
                 WHERE f IS NOT NULL",
            )?;
            statement
                .query_map(params![conversation_id, until], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        {
            let connection = self.connection();
            crate::send_log::forget_sent_in(&connection, conversation_id, until)?;
            connection.execute(
                "DELETE FROM messages WHERE conversation_id = ?1 AND id <= ?2",
                params![conversation_id, until],
            )?;
            if !keep_in_list {
                connection.execute(
                    "UPDATE conversations SET
                        last_activity = COALESCE(
                            (SELECT sent_at FROM messages WHERE conversation_id = ?1
                             ORDER BY id DESC LIMIT 1), 0),
                        archived = archived AND EXISTS (
                            SELECT 1 FROM messages WHERE conversation_id = ?1)
                     WHERE id = ?1",
                    [conversation_id],
                )?;
            }
        }
        for file in files {
            self.remove_file(&file);
        }
        Ok(())
    }

    pub(crate) fn remove_attachments(&self, message_id: i64) -> Result<()> {
        let ids: Vec<i64> = {
            let connection = self.connection();
            let mut statement =
                connection.prepare("SELECT id FROM attachments WHERE message_id = ?1")?;
            statement
                .query_map([message_id], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for id in ids {
            self.remove_attachment(id)?;
        }
        self.connection()
            .execute("DELETE FROM link_previews WHERE message_id = ?1", [message_id])?;
        Ok(())
    }

    fn remove_attachment(&self, id: i64) -> Result<()> {
        let files: [Option<String>; 2] = self.connection().query_row(
            "SELECT file, thumbnail FROM attachments WHERE id = ?1",
            [id],
            |row| Ok([row.get(0)?, row.get(1)?]),
        )?;
        self.connection()
            .execute("DELETE FROM attachments WHERE id = ?1", [id])?;
        let _ = std::fs::remove_file(self.partial_download(id));
        for file in files.iter().flatten() {
            self.remove_file(file);
        }
        Ok(())
    }

    /// Deletes one file of a message, which another device names by its
    /// sender's id for it, or else by the hash of what was uploaded or of
    /// the file itself. Returns whether we had it. Mirrors
    /// Signal-Desktop's `applyDeleteAttachmentFromMessage`.
    pub fn delete_attachment(&self, message_id: i64, delete: &AttachmentDelete) -> Result<bool> {
        struct Candidate {
            id: i64,
            position: i64,
            pointer: AttachmentPointer,
            hash: Option<Vec<u8>>,
            file: Option<String>,
        }
        let candidates: Vec<Candidate> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT id, position, pointer, plaintext_hash, file FROM attachments
                 WHERE message_id = ?1 AND position >= 0 ORDER BY position",
            )?;
            statement
                .query_map([message_id], |row| {
                    let pointer: Option<Vec<u8>> = row.get(2)?;
                    Ok(Candidate {
                        id: row.get(0)?,
                        position: row.get(1)?,
                        pointer: AttachmentPointer::decode(pointer.unwrap_or_default().as_slice())
                            .unwrap_or_default(),
                        hash: row.get(3)?,
                        file: row.get(4)?,
                    })
                })?
                .collect::<std::result::Result<_, _>>()?
        };
        fn given(bytes: &Option<Vec<u8>>) -> Option<&Vec<u8>> {
            bytes.as_ref().filter(|bytes| !bytes.is_empty())
        }
        let hash_of = |candidate: &Candidate| {
            candidate.hash.clone().or_else(|| {
                let file = self.read_file(candidate.file.as_ref()?).ok()?;
                Some(Sha256::digest(&file).to_vec())
            })
        };
        let find = |matches: &dyn Fn(&Candidate) -> bool| {
            candidates.iter().find(|candidate| matches(candidate))
        };
        let found = given(&delete.client_uuid)
            .and_then(|id| find(&|candidate| candidate.pointer.client_uuid.as_ref() == Some(id)))
            .or_else(|| {
                let digest = given(&delete.fallback_digest)?;
                find(&|candidate| candidate.pointer.digest.as_ref() == Some(digest))
            })
            .or_else(|| {
                let hash = given(&delete.fallback_plaintext_hash)?;
                find(&|candidate| hash_of(candidate).as_ref() == Some(hash))
            });
        let Some(found) = found else {
            log::warn!("another device deleted a file we don't have");
            return Ok(false);
        };
        self.remove_attachment(found.id)?;
        self.connection().execute(
            "UPDATE attachments SET position = position - 1
             WHERE message_id = ?1 AND position > ?2",
            [message_id, found.position],
        )?;
        Ok(true)
    }

    /// The encoded `AttachmentPointer`s of a message, in order, so an edit
    /// can keep them.
    pub fn attachment_pointers(&self, message_id: i64) -> Result<Vec<Vec<u8>>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT pointer FROM attachments
             WHERE message_id = ?1 AND position >= 0 AND pointer IS NOT NULL ORDER BY position",
        )?;
        let rows = statement.query_map([message_id], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Attachments waiting in the download queue.
    /// Every attachment waiting to download, oldest first.
    #[cfg(test)]
    pub fn attachments_to_download(&self) -> Result<Vec<i64>> {
        let connection = self.connection();
        let mut statement =
            connection.prepare("SELECT id FROM attachments WHERE state = ?1 ORDER BY id")?;
        let rows = statement.query_map([AttachmentState::Queued.column()], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Queues what waited for its chat to be accepted, once it is.
    pub fn queue_accepted_downloads(&self) -> Result<()> {
        self.connection().execute(
            concat!(
                "UPDATE attachments SET state = ?2, queued_at = ?3
                 WHERE state = ?1 AND EXISTS (
                    SELECT 1 FROM messages held JOIN conversations c ON c.id = held.conversation_id
                    WHERE held.id = attachments.message_id AND ",
                trusted_sql!(),
                ")"
            ),
            params![
                AttachmentState::Held.column(),
                AttachmentState::Queued.column(),
                now_millis() as i64,
            ],
        )?;
        Ok(())
    }

    /// Takes the next attachment to download and marks it downloading:
    /// the one queued last, like Signal-Desktop's
    /// `getNextAttachmentDownloadJobs` takes the newest, so new messages
    /// and what the user asked for don't wait behind older ones.
    /// Ones waiting to try again after failing wait until `now` passes
    /// their time.
    pub fn claim_next_download(&self, now: u64) -> Result<Option<(i64, u32)>> {
        Ok(self
            .connection()
            .query_row(
                "UPDATE attachments SET state = ?2 WHERE id = (
                    SELECT id FROM attachments
                    WHERE state = ?1 AND pointer IS NOT NULL
                        AND (retry_after IS NULL OR retry_after <= ?3)
                    ORDER BY queued_at DESC, id DESC LIMIT 1)
                 RETURNING id, attempts",
                params![
                    AttachmentState::Queued.column(),
                    AttachmentState::Downloading.column(),
                    now as i64,
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Takes attachment `id` to download now, unless it's downloading
    /// already; returns how often it failed before.
    pub fn claim_download(&self, id: i64) -> Result<Option<u32>> {
        Ok(self
            .connection()
            .query_row(
                "UPDATE attachments SET state = ?2
                 WHERE id = ?1 AND state != ?2 AND pointer IS NOT NULL
                 RETURNING attempts",
                params![id, AttachmentState::Downloading.column()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// When the next download waiting to try again may.
    pub fn next_download_retry(&self) -> Result<Option<u64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT MIN(retry_after) FROM attachments
                 WHERE state = ?1 AND pointer IS NOT NULL AND retry_after IS NOT NULL",
                [AttachmentState::Queued.column()],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .map(|at| at as u64))
    }

    /// A download that failed waits to try again, as Signal-Desktop's
    /// JobManager has it, or fails for good after its last try. Returns
    /// whether it's tried again.
    pub fn retry_download(&self, id: i64, attempts: u32, now: u64) -> Result<bool> {
        let attempts = attempts + 1;
        if attempts >= crate::attachments::DOWNLOAD_ATTEMPTS {
            self.set_attachment_state(id, AttachmentState::Failed)?;
            return Ok(false);
        }
        let wait = crate::attachments::download_backoff(attempts).as_millis() as u64;
        self.connection().execute(
            "UPDATE attachments SET state = ?2, attempts = ?3, retry_after = ?4 WHERE id = ?1",
            params![
                id,
                AttachmentState::Queued.column(),
                attempts,
                (now + wait) as i64,
            ],
        )?;
        Ok(true)
    }

    /// Downloads that were going when they stopped, as when the session
    /// ended, wait for their turn again.
    pub fn requeue_downloads(&self) -> Result<()> {
        self.connection().execute(
            "UPDATE attachments SET state = ?2 WHERE state = ?1",
            params![
                AttachmentState::Downloading.column(),
                AttachmentState::Queued.column(),
            ],
        )?;
        Ok(())
    }

    /// A download that was stopped goes back in the queue where it was.
    pub fn requeue_download(&self, id: i64) -> Result<()> {
        self.connection().execute(
            "UPDATE attachments SET state = ?2 WHERE id = ?1 AND state = ?3",
            params![
                id,
                AttachmentState::Queued.column(),
                AttachmentState::Downloading.column(),
            ],
        )?;
        Ok(())
    }

    /// Attachments of messages sent before `before` can't be on Signal's
    /// servers anymore, so they wait for the user instead of downloading;
    /// Signal-Desktop leaves such ones out of its queue (`addJob`).
    pub fn unqueue_stale_downloads(&self, before: u64) -> Result<usize> {
        Ok(self.connection().execute(
            "UPDATE attachments SET state = ?2
             WHERE state IN (?1, ?4) AND message_id IN (
                SELECT id FROM messages WHERE sent_at < ?3)",
            params![
                AttachmentState::Queued.column(),
                AttachmentState::Pending.column(),
                before as i64,
                AttachmentState::Held.column(),
            ],
        )?)
    }

    pub fn attachment_download(&self, id: i64) -> Result<Option<AttachmentDownload>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT message_id, pointer, content_type, file_name, plaintext_hash
                 FROM attachments WHERE id = ?1 AND pointer IS NOT NULL",
                [id],
                |row| {
                    Ok(AttachmentDownload {
                        message_id: row.get(0)?,
                        pointer: row.get(1)?,
                        plaintext_hash: row.get(4)?,
                        content_type: row.get(2)?,
                        file_name: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Queues a download the user asked for; returns the message to update.
    pub fn queue_download(&self, id: i64) -> Result<Option<i64>> {
        let connection = self.connection();
        // Queued now, it goes before what was waiting, and gets all its
        // tries again.
        let changed = connection.execute(
            "UPDATE attachments SET state = ?2, queued_at = ?5, attempts = 0, retry_after = NULL
             WHERE id = ?1 AND pointer IS NOT NULL
                AND (state IN (?3, ?4, ?6) OR (state = ?2 AND retry_after IS NOT NULL))",
            params![
                id,
                AttachmentState::Queued.column(),
                AttachmentState::Pending.column(),
                AttachmentState::Failed.column(),
                now_millis() as i64,
                AttachmentState::Held.column(),
            ],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(connection.query_row(
            "SELECT message_id FROM attachments WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?))
    }

    pub fn set_attachment_state(&self, id: i64, state: AttachmentState) -> Result<()> {
        self.connection().execute(
            "UPDATE attachments SET state = ?2 WHERE id = ?1",
            params![id, state.column()],
        )?;
        Ok(())
    }

    pub fn set_attachment_file(&self, id: i64, file: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE attachments SET file = ?2, state = ?3 WHERE id = ?1",
            params![id, file, AttachmentState::Ready.column()],
        )?;
        Ok(())
    }

    pub fn set_attachment_uploaded(&self, id: i64, pointer: &[u8]) -> Result<()> {
        self.connection().execute(
            "UPDATE attachments SET pointer = ?2, state = ?3 WHERE id = ?1",
            params![id, pointer, AttachmentState::Ready.column()],
        )?;
        Ok(())
    }

    /// Keeps what the UI found out playing an attachment: an audio file's
    /// loudness and length, a video's length, first frame and size; what
    /// we knew already stays. Returns the attachment's message.
    pub fn set_attachment_media(&self, id: i64, media: &AttachmentMedia) -> Result<Option<i64>> {
        let found: Option<(i64, Option<String>)> = self
            .connection()
            .query_row(
                "SELECT message_id, thumbnail FROM attachments WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((message_id, previous)) = found else {
            return Ok(None);
        };
        let thumbnail = match (&media.thumbnail, &previous) {
            (Some(image), None) => {
                let name = format!("{}.jpg", hex::encode(rand::random::<[u8; 16]>()));
                Some(self.write_file(crate::store::ATTACHMENTS_DIR, &name, image)?)
            }
            _ => None,
        };
        self.connection().execute(
            "UPDATE attachments SET
                waveform = COALESCE(waveform, ?2),
                duration = COALESCE(duration, ?3),
                thumbnail = COALESCE(thumbnail, ?4),
                width = CASE WHEN (width = 0 OR height = 0) AND ?5 > 0 AND ?6 > 0
                    THEN ?5 ELSE width END,
                height = CASE WHEN (width = 0 OR height = 0) AND ?5 > 0 AND ?6 > 0
                    THEN ?6 ELSE height END
             WHERE id = ?1",
            params![
                id,
                media.waveform.as_deref().filter(|waveform| !waveform.is_empty()),
                media.duration.filter(|seconds| seconds.is_finite() && *seconds > 0.),
                thumbnail,
                media.width,
                media.height,
            ],
        )?;
        Ok(Some(message_id))
    }

    /// Marks a voice message played. Returns it unless it was already.
    pub fn mark_viewed(&self, id: i64) -> Result<Option<StoredMessage>> {
        let changed = self
            .connection()
            .execute("UPDATE messages SET viewed = 1 WHERE id = ?1 AND viewed = 0", [id])?;
        if changed == 0 {
            return Ok(None);
        }
        self.stored_message(id)
    }

    /// Downloads cut off by a restart start over. Messages go on from the
    /// outbox; one that isn't there, as from before we had it, failed.
    pub fn reset_interrupted_work(&self) -> Result<()> {
        let connection = self.connection();
        connection.execute(
            "UPDATE attachments SET state = ?2 WHERE state = ?1",
            params![
                AttachmentState::Downloading.column(),
                AttachmentState::Queued.column(),
            ],
        )?;
        connection.execute(
            "UPDATE attachments SET state = ?2
             WHERE state = ?1 AND message_id NOT IN (SELECT message_id FROM outbox)",
            params![
                AttachmentState::Uploading.column(),
                AttachmentState::Failed.column(),
            ],
        )?;
        connection.execute(
            "UPDATE messages SET status = ?2
             WHERE status = ?1 AND id NOT IN (SELECT message_id FROM outbox)",
            params![MessageStatus::Sending.column(), MessageStatus::Failed.column()],
        )?;
        Ok(())
    }

    /// We read a conversation here, up to the message `until` or all of
    /// it: its messages, their edits and the reactions to them. Those it
    /// matters to get told. Mirrors Signal-Desktop's
    /// markConversationRead.
    pub fn mark_read(&self, conversation_id: &str, until: Option<i64>) -> Result<ChatRead> {
        // Who sent a message request doesn't learn that we read it until
        // it's accepted.
        let accepted = self.is_accepted(conversation_id)?;
        let now = now_millis();
        let until = until.unwrap_or(i64::MAX);
        let mut connection = self.connection();
        let connection = connection.savepoint()?;
        // The unread ones only: SQLite would go through every message they
        // sent by `messages_by_direction`.
        let mut statement = connection.prepare(
            "SELECT author, sent_at FROM messages INDEXED BY unread_messages
             WHERE conversation_id = ?1 AND id <= ?2
                AND read = 0 AND outgoing = 0 AND kind = 0
             UNION ALL
             SELECT author, edited_at FROM messages INDEXED BY unread_edits
             WHERE conversation_id = ?1 AND id <= ?2 AND edit_unread = 1",
        )?;
        let messages = statement
            .query_map(params![conversation_id, until], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        let mut statement = connection.prepare(
            "SELECT DISTINCT m.author, COALESCE(m.edited_at, m.sent_at)
             FROM reactions r INDEXED BY unread_reactions
             CROSS JOIN messages m ON m.id = r.message_id
             WHERE r.unread = 1 AND m.conversation_id = ?1 AND m.id <= ?2",
        )?;
        let reacted = statement
            .query_map(params![conversation_id, until], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        let marked = connection.execute(
            "UPDATE conversations SET marked_unread = 0 WHERE id = ?1 AND marked_unread = 1",
            [conversation_id],
        )?;
        let read = mark_messages_read(&connection, conversation_id, until)?;
        start_expiry(&connection, conversation_id, now)?;
        for seen in [&messages, &reacted] {
            receipts::queue(&connection, ReceiptKind::ReadSync, conversation_id, seen, now)?;
        }
        if accepted {
            receipts::queue(&connection, ReceiptKind::Read, conversation_id, &messages, now)?;
        }
        connection.commit()?;
        Ok(ChatRead {
            messages,
            reacted,
            changed: read || marked > 0,
        })
    }

    /// Our other device read a message at `read_at`, and with it everything
    /// before it in that chat; or the reactions to it, if it's ours. The
    /// countdowns start then, not when we hear of it. Mirrors
    /// Signal-Desktop's `ReadSyncs` and `getUnreadByConversationAndMarkRead`.
    pub fn read_elsewhere(&self, message: &StoredMessage, read_at: u64) -> Result<()> {
        let connection = self.connection();
        if message.outgoing {
            connection.execute(
                "UPDATE reactions SET unread = 0 WHERE message_id = ?1 AND unread = 1",
                [message.id],
            )?;
            return Ok(());
        }
        let unread: bool = connection.query_row(
            "SELECT NOT read OR edit_unread FROM messages WHERE id = ?1",
            [message.id],
            |row| row.get(0),
        )?;
        drop(connection);
        if !unread {
            return self.read_alone(message.id, read_at);
        }
        let connection = self.connection();
        let chat = &message.conversation_id;
        mark_messages_read(&connection, chat, message.id)?;
        start_expiry(&connection, chat, read_at)?;
        start_expiry_earlier(&connection, chat, message.id, read_at)?;
        Ok(())
    }

    /// A message was read at `read_at`, or before if we knew that.
    pub fn read_alone(&self, id: i64, read_at: u64) -> Result<()> {
        self.connection().execute(
            "UPDATE messages SET read = 1, edit_unread = 0, expires_at = CASE
                WHEN expire_timer = 0 THEN NULL
                WHEN expires_at < ?2 + expire_timer * 1000 THEN expires_at
                ELSE ?2 + expire_timer * 1000 END
             WHERE id = ?1",
            params![id, read_at as i64],
        )?;
        Ok(())
    }
}

/// Every update of a chat runs this, so it must not go through the chat's
/// messages: CROSS JOIN keeps SQLite from starting with them.
const CONVERSATION_QUERY: &str = concat!(
    "SELECT c.id, c.kind, ",
    title_sql!(),
    ", c.e164, c.last_activity, c.avatar,
        (SELECT COUNT(*) FROM messages u WHERE u.conversation_id = c.id AND u.read = 0),
        m.body, m.author, m.kind, m.data,
        (SELECT COUNT(*) FROM group_members gm WHERE gm.group_id = c.id),
        g.is_member,
        (SELECT a.kind FROM attachments a
            WHERE a.message_id = m.id AND a.position >= 0 ORDER BY a.position LIMIT 1),
        (SELECT a.file_name FROM attachments a
            WHERE a.message_id = m.id AND a.position >= 0 ORDER BY a.position LIMIT 1),
        m.deleted,
        m.body_ranges,
        c.muted_until,
        COALESCE(g.timer, c.expire_timer),
        (SELECT i.verified FROM identities i WHERE i.address = c.id),
        CASE WHEN c.kind = 0
            THEN (SELECT i.address FROM identities i
                WHERE i.address = c.id AND (i.verified = 2 OR i.approval = 1))
            ELSE (SELECT group_concat(gm.member) FROM group_members gm
                JOIN identities i ON i.address = gm.member
                WHERE gm.group_id = c.id AND (i.verified = 2 OR i.approval = 1))
        END,
        c.archived,
        c.kind = 0 AND (c.profile_sharing OR c.contact_name IS NOT NULL)
            AND NOT c.blocked AND NOT c.hidden,
        COALESCE(c.pinned, 0),
        c.marked_unread,
        c.blocked, ",
    accepted_sql!(),
    ",
        CASE
            WHEN m.view_once THEN COALESCE(
                (SELECT CASE
                    WHEN a.content_type LIKE 'video/%' THEN 'View-once video'
                    WHEN a.content_type LIKE 'image/%' THEN 'View-once photo'
                 END
                 FROM attachments a WHERE a.message_id = m.id AND a.position = 0),
                'View-once media')
            WHEN EXISTS (SELECT 1 FROM polls p WHERE p.message_id = m.id) THEN 'Poll'
            WHEN EXISTS (SELECT 1 FROM shared_contacts s WHERE s.message_id = m.id)
                THEN 'Contact'
        END,
        (SELECT COUNT(*) FROM reactions r INDEXED BY unread_reactions
            CROSS JOIN messages rm ON rm.id = r.message_id
            WHERE r.unread = 1 AND rm.conversation_id = c.id),
        (SELECT COUNT(*) FROM messages e INDEXED BY unread_edits
            WHERE e.conversation_id = c.id AND e.edit_unread = 1),
        EXISTS (SELECT 1 FROM outbox o CROSS JOIN messages om ON om.id = o.message_id
                WHERE o.held = 1 AND om.conversation_id = c.id)
            OR EXISTS (SELECT 1 FROM undelivered u JOIN send_log l ON l.id = u.log_id
                WHERE u.held = 1 AND l.conversation_id = c.id), ",
    notify_sql!("notify_calls", 0),
    ", ",
    notify_sql!("notify_mentions", 1),
    ", ",
    notify_sql!("notify_replies", 1),
    "
    FROM conversations c
    LEFT JOIN messages m ON m.id = (
        SELECT MAX(l.id) FROM messages l WHERE l.conversation_id = c.id)
    LEFT JOIN groups g ON g.id = c.id"
);

/// A conversation row before names in its preview are filled in.
struct ConversationRow {
    conversation: Conversation,
    avatar: Option<String>,
    preview_change: Option<String>,
    preview_deleted: bool,
    preview_ranges: Vec<BodyRange>,
}

impl ConversationRow {
    fn finish(mut self, store: &Store, connection: &rusqlite::Connection) -> Conversation {
        if self.conversation.id == store.local_aci() {
            self.conversation.accepted = true;
        }
        if self.conversation.kind == ConversationKind::Group {
            self.conversation.group = group_role(store, connection, &self.conversation.id)
                .inspect_err(|error| log::error!("database error: {error}"))
                .ok();
        }
        self.conversation.avatar = self
            .avatar
            .map(|file| store.file_path(&file).to_string_lossy().into_owned());
        if self.preview_deleted {
            self.conversation.preview = DELETED_NOTICE.to_owned();
            self.conversation.preview_media = None;
        } else if let Some(data) = self.preview_change {
            self.conversation.preview = render_service(connection, &store.local_aci(), &data);
            self.conversation.preview_author = None;
        } else if !self.preview_ranges.is_empty() {
            self.conversation.preview =
                crate::text::plain(&self.conversation.preview, &self.preview_ranges, |id| {
                    display_name(connection, id)
                });
        }
        self.conversation
    }
}

/// The message a pin notice is about, if it's one and we have it.
fn pin_target(connection: &rusqlite::Connection, data: &str) -> Result<Option<i64>> {
    let Ok(change) = serde_json::from_str::<GroupChange>(data) else {
        return Ok(None);
    };
    let Some((author, sent_at)) = change.updates.iter().find_map(|update| match update {
        crate::groups::GroupUpdate::Pinned {
            target_author,
            target_sent_at,
        } => Some((target_author, *target_sent_at)),
        _ => None,
    }) else {
        return Ok(None);
    };
    Ok(connection
        .query_row(
            "SELECT id FROM messages WHERE author = ?1 AND sent_at = ?2 AND kind = 0",
            params![author, sent_at as i64],
            |row| row.get(0),
        )
        .optional()?)
}

fn group_role(
    store: &Store,
    connection: &rusqlite::Connection,
    id: &str,
) -> rusqlite::Result<GroupRole> {
    let local_aci = store.local_aci();
    let (member, attributes_access, members_access, announcements_only) = connection
        .query_row(
            "SELECT is_member, attributes_access, members_access, announcements_only
             FROM groups WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, bool>(0)?,
                    crate::groups::Access::from_column(row.get(1)?),
                    crate::groups::Access::from_column(row.get(2)?),
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_default();
    let (admin, admins, others): (bool, i64, i64) = connection.query_row(
        "SELECT
            EXISTS (SELECT 1 FROM group_members WHERE group_id = ?1 AND member = ?2 AND admin),
            (SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND admin),
            (SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND member != ?2)",
        params![id, local_aci],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let (invited, requesting): (bool, bool) = connection.query_row(
        "SELECT
            EXISTS (SELECT 1 FROM group_pending
                WHERE group_id = ?1 AND requesting = 0 AND member IN (?2, ?3)),
            EXISTS (SELECT 1 FROM group_pending
                WHERE group_id = ?1 AND requesting = 1 AND member = ?2)",
        params![id, local_aci, store.local_pni()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(GroupRole {
        admin: member && admin,
        last_admin: member && admin && admins == 1 && others > 0,
        invited: !member && invited,
        requesting: !member && requesting,
        can_edit: member && attributes_access.allows(admin),
        can_add_members: member && members_access.allows(admin),
        edit_admins_only: attributes_access == crate::groups::Access::Admin,
        add_admins_only: members_access == crate::groups::Access::Admin,
        announcements_only,
    })
}

fn ranges_column(ranges: &[BodyRange]) -> Result<Option<String>> {
    Ok(if ranges.is_empty() {
        None
    } else {
        Some(serde_json::to_string(ranges)?)
    })
}

fn ranges_from_column(column: Option<String>) -> Vec<BodyRange> {
    column
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

/// The columns `Store::attachment_from_row` reads, from `attachments a`.
/// One waiting to try its download again shows as waiting for the user
/// (Queued is 1, Pending 0), like Signal-Desktop takes its `pending` flag
/// off between tries.
pub(crate) const ATTACHMENT_COLUMNS: &str =
    "a.id, a.kind, a.content_type, a.file_name, a.size, a.width, a.height, a.blur_hash, a.file,
     CASE WHEN a.state = 1 AND a.retry_after IS NOT NULL THEN 0 ELSE a.state END,
     a.waveform, a.duration, a.thumbnail";

/// How many chats can be pinned, Signal-Desktop's
/// `getPinnedConversationLimit` without a remote value.
pub const MAX_PINNED: u32 = 4;

/// The phone's "keep muted chats archived" setting.
pub(crate) const KEEP_MUTED_ARCHIVED_ITEM: &str = "keep_muted_chats_archived";
/// What comes through in any muted chat: calls, mentions and replies, as
/// `notify_sql` reads them.
pub(crate) const NOTIFY_WHILE_MUTED_ITEMS: [&str; 3] =
    ["notify_calls", "notify_mentions", "notify_replies"];

/// What a message deleted for everyone shows in the chat list.
const DELETED_NOTICE: &str = "This message was deleted.";

fn conversation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationRow> {
    let id: String = row.get(0)?;
    let kind = ConversationKind::from_column(row.get(1)?);
    let title: Option<String> = row.get(2)?;
    let title = title.unwrap_or_else(|| fallback_title(&id, kind));
    let message_kind: Option<i64> = row.get(9)?;
    let verified = VerifiedState::from_column(row.get::<_, Option<i64>>(19)?.unwrap_or_default());
    Ok(ConversationRow {
        conversation: Conversation {
            title,
            kind,
            phone: row.get(3)?,
            avatar: None,
            last_activity: row.get::<_, i64>(4)? as u64,
            unread: row.get(6)?,
            unread_reactions: row.get(28)?,
            unread_edits: row.get(29)?,
            held_up: row.get(30)?,
            preview: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
            preview_media: match row.get::<_, Option<String>>(27)? {
                Some(media) => Some(media),
                None => row.get::<_, Option<i64>>(13)?.map(|kind| {
                    AttachmentKind::from_column(kind)
                        .label(row.get::<_, Option<String>>(14).ok().flatten().as_deref())
                }),
            },
            preview_author: row.get(8)?,
            members: row.get(11)?,
            left: row.get::<_, Option<bool>>(12)? == Some(false),
            muted: row.get::<_, i64>(17)? as u64 > now_millis(),
            muted_until: row.get::<_, i64>(17)? as u64,
            notify_calls: row.get(31)?,
            notify_mentions: row.get(32)?,
            notify_replies: row.get(33)?,
            expire_timer: row.get(18)?,
            verified,
            untrusted: row
                .get::<_, Option<String>>(20)?
                .map(|people| people.split(',').map(str::to_owned).collect())
                .unwrap_or_default(),
            archived: row.get(21)?,
            contact: row.get(22)?,
            pinned: row.get(23)?,
            marked_unread: row.get(24)?,
            blocked: row.get(25)?,
            accepted: row.get(26)?,
            group: None,
            id,
        },
        avatar: row.get(5)?,
        preview_deleted: row.get::<_, Option<bool>>(15)? == Some(true),
        preview_ranges: ranges_from_column(row.get(16)?),
        preview_change: if message_kind == Some(KIND_GROUP_CHANGE) {
            Some(row.get::<_, Option<String>>(10)?.unwrap_or_default())
        } else {
            None
        },
    })
}

const MESSAGE_QUERY: &str = "SELECT id, conversation_id, author, outgoing, sent_at, body, status,
        kind, data, edited_at, deleted, quote_sent_at, quote_author, quote_text,
        quote_content_type, quote_file_name, expire_timer, expires_at, body_ranges,
        unsupported, viewed, view_once, deleted_by, NOT read
    FROM messages";

/// A message row before service messages are rendered and quotes found.
struct MessageRow {
    message: Message,
    data: Option<String>,
    quote: Option<NewQuote>,
}

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRow> {
    let kind = row.get::<_, i64>(7)?;
    let service = kind == KIND_GROUP_CHANGE;
    let call = if kind == KIND_CALL {
        row.get::<_, Option<String>>(8)?
            .and_then(|data| serde_json::from_str(&data).ok())
    } else {
        None
    };
    let body = row.get::<_, Option<String>>(5)?.unwrap_or_default();
    // A long text's ranges reach past the body until it's downloaded.
    let body_ranges = crate::text::fitting(&body, ranges_from_column(row.get(18)?));
    Ok(MessageRow {
        message: Message {
            id: row.get(0)?,
            conversation_id: row.get(1)?,
            author: row.get(2)?,
            outgoing: row.get(3)?,
            sent_at: row.get::<_, i64>(4)? as u64,
            body,
            status: MessageStatus::from_column(row.get(6)?),
            service,
            alert: false,
            unread: row.get(23)?,
            edited: row.get::<_, Option<i64>>(9)?.is_some(),
            edited_at: row.get::<_, Option<i64>>(9)?.map(|at| at as u64),
            deleted: row.get(10)?,
            attachments: Vec::new(),
            quote: None,
            reactions: Vec::new(),
            expire_timer: row.get(16)?,
            expires_at: row.get::<_, Option<i64>>(17)?.map(|at| at as u64),
            body_ranges,
            call,
            link_preview: None,
            unsupported: row.get(19)?,
            viewed: row.get(20)?,
            view_once: row.get(21)?,
            deleted_by: row.get(22)?,
            send_again: false,
            notice_target: None,
            poll: None,
            contact: None,
        },
        quote: match row.get::<_, Option<i64>>(11)? {
            Some(sent_at) => Some(NewQuote {
                sent_at: sent_at as u64,
                author: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
                text: row.get::<_, Option<String>>(13)?.unwrap_or_default(),
                ranges: Vec::new(),
                content_type: row.get(14)?,
                file_name: row.get(15)?,
            }),
            None => None,
        },
        data: if service {
            Some(row.get::<_, Option<String>>(8)?.unwrap_or_default())
        } else {
            None
        },
    })
}

const STORED_MESSAGE_QUERY: &str = "SELECT id, conversation_id, author, outgoing, sent_at,
        status, kind, deleted, edit_count, unsupported, edited_at
    FROM messages";

/// The message `author` sent at `sent_at`. Others name an edited one by the
/// version they saw, so any of them counts, like in Signal-Desktop's
/// `getMessagesBySentAt`.
pub(crate) fn sent_message(
    connection: &rusqlite::Connection,
    author: &str,
    sent_at: u64,
) -> rusqlite::Result<Option<i64>> {
    connection
        .prepare_cached(
            "SELECT id FROM messages WHERE author = ?1 AND sent_at = ?2
             UNION ALL
             SELECT id FROM messages INDEXED BY messages_by_edit
             WHERE edited_at = ?2 AND author = ?1
             UNION ALL
             SELECT m.id FROM message_revisions r INDEXED BY message_revisions_by_time
             CROSS JOIN messages m ON m.id = r.message_id
             WHERE r.sent_at = ?2 AND m.author = ?1
             LIMIT 1",
        )?
        .query_row(params![author, sent_at as i64], |row| row.get(0))
        .optional()
}

fn stored_message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMessage> {
    Ok(StoredMessage {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        author: row.get(2)?,
        outgoing: row.get(3)?,
        sent_at: row.get::<_, i64>(4)? as u64,
        status: MessageStatus::from_column(row.get(5)?),
        service: row.get::<_, i64>(6)? == KIND_GROUP_CHANGE,
        deleted: row.get(7)?,
        edit_count: row.get(8)?,
        unsupported: row.get(9)?,
        edited_at: row.get::<_, Option<i64>>(10)?.map(|at| at as u64),
    })
}

/// Who may send in a group, `Store::group_senders`.
pub struct GroupSenders {
    pub revision: i64,
    pub we_member: bool,
    pub sender_member: bool,
    pub sender_admin: bool,
    pub announcements_only: bool,
}

/// What reading a chat read: incoming messages and edits, as (author,
/// sent_at), for read receipts and our other devices; and the messages reacted to,
/// for our other devices only, so they stop notifying about it, like
/// Signal-Desktop's markConversationRead.
#[derive(Debug, Default, PartialEq)]
pub struct ChatRead {
    pub messages: Vec<(String, u64)>,
    pub reacted: Vec<(String, u64)>,
    /// Whether the chat shows differently for it, as notices are read too.
    pub changed: bool,
}

/// Messages in a chat up to `until` are seen, with their edits and the
/// reactions to them. Returns whether any of it wasn't.
fn mark_messages_read(
    connection: &rusqlite::Connection,
    conversation_id: &str,
    until: i64,
) -> rusqlite::Result<bool> {
    let messages = connection.execute(
        "UPDATE messages INDEXED BY unread_messages SET read = 1
         WHERE conversation_id = ?1 AND id <= ?2 AND read = 0",
        params![conversation_id, until],
    )?;
    let edits = connection.execute(
        "UPDATE messages INDEXED BY unread_edits SET edit_unread = 0
         WHERE conversation_id = ?1 AND id <= ?2 AND edit_unread = 1",
        params![conversation_id, until],
    )?;
    let reactions = connection.execute(
        "UPDATE reactions SET unread = 0 WHERE rowid IN (
            SELECT r.rowid FROM reactions r INDEXED BY unread_reactions
            CROSS JOIN messages m ON m.id = r.message_id
            WHERE r.unread = 1 AND m.conversation_id = ?1 AND m.id <= ?2)",
        params![conversation_id, until],
    )?;
    Ok(messages + edits + reactions > 0)
}

/// Where a chat opens when there's something unread in it.
fn oldest_unread(
    connection: &rusqlite::Connection,
    conversation_id: &str,
) -> rusqlite::Result<Option<i64>> {
    connection.query_row(
        "SELECT MIN(id) FROM messages INDEXED BY unread_messages
         WHERE conversation_id = ?1 AND read = 0",
        [conversation_id],
        |row| row.get(0),
    )
}

/// Whether the chat waits for us to accept it.
fn is_message_request(
    connection: &rusqlite::Connection,
    conversation_id: &str,
) -> rusqlite::Result<bool> {
    Ok(connection
        .query_row(
            concat!(
                "SELECT NOT c.blocked AND NOT ",
                accepted_sql!(),
                " FROM conversations c WHERE c.id = ?1"
            ),
            [conversation_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

/// What we know about a group locally.
pub struct GroupRecord {
    pub master_key: Vec<u8>,
    /// -1 until the state was fetched.
    pub revision: i64,
    pub is_member: bool,
    /// Someone invited us and we haven't answered.
    pub invited: bool,
    pub members: Vec<String>,
}

impl Store {
    /// Remembers a group and the newest revision we heard of, so it is
    /// fetched if we're behind.
    pub fn ensure_group(&self, id: &str, master_key: &[u8], revision: u32) -> Result<()> {
        self.ensure_conversation(id, ConversationKind::Group)?;
        self.connection().execute(
            "INSERT INTO groups (id, master_key, wanted_revision) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE
             SET wanted_revision = MAX(wanted_revision, excluded.wanted_revision)",
            params![id, master_key, revision],
        )?;
        Ok(())
    }

    /// Groups whose state is older than a revision we heard of, or whose
    /// photo waited for us to accept them.
    pub fn groups_to_fetch(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(concat!(
            "SELECT id, master_key FROM groups
             WHERE revision < wanted_revision OR revision < 0
                OR id IN (SELECT c.id FROM conversations c WHERE c.avatar_waits AND ",
            may_show_avatar_sql!(),
            ")"
        ))?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn group(&self, id: &str) -> Result<Option<GroupRecord>> {
        let connection = self.connection();
        let record = connection
            .query_row(
                "SELECT master_key, revision, is_member,
                    EXISTS (SELECT 1 FROM group_pending p
                        WHERE p.group_id = g.id AND p.requesting = 0
                            AND p.member IN (?2, ?3))
                 FROM groups g WHERE id = ?1",
                params![id, self.local_aci(), self.local_pni()],
                |row| {
                    Ok(GroupRecord {
                        master_key: row.get(0)?,
                        revision: row.get(1)?,
                        is_member: row.get(2)?,
                        invited: row.get(3)?,
                        members: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut record) = record else {
            return Ok(None);
        };
        let mut statement =
            connection.prepare("SELECT member FROM group_members WHERE group_id = ?1")?;
        record.members = statement
            .query_map([id], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(Some(record))
    }

    /// Who may send in a group as we know it: its revision (-1 until
    /// fetched), whether we're in it, whether `sender` is and is an admin,
    /// and whether only admins may send.
    pub fn group_senders(&self, id: &str, sender: &str) -> Result<Option<GroupSenders>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT revision, is_member, announcements_only,
                    (SELECT admin FROM group_members WHERE group_id = g.id AND member = ?2)
                 FROM groups g WHERE id = ?1",
                params![id, sender],
                |row| {
                    let admin: Option<bool> = row.get(3)?;
                    Ok(GroupSenders {
                        revision: row.get(0)?,
                        we_member: row.get(1)?,
                        announcements_only: row.get(2)?,
                        sender_member: admin.is_some(),
                        sender_admin: admin.unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    /// Stores a freshly fetched group state. Members become contacts, with
    /// the profile keys the group shares with us.
    pub fn apply_group_state(&self, id: &str, state: &GroupState) -> Result<()> {
        for member in &state.members {
            let member_id = member.aci.service_id_string();
            self.ensure_conversation(&member_id, ConversationKind::Direct)?;
            self.set_conversation_profile_key(&member_id, &member.profile_key)?;
        }
        for invited in &state.invited {
            if let libsignal_core::ServiceId::Aci(aci) = invited.service_id {
                self.ensure_conversation(&aci.service_id_string(), ConversationKind::Direct)?;
            }
        }
        for requesting in &state.requesting {
            let member_id = requesting.aci.service_id_string();
            self.ensure_conversation(&member_id, ConversationKind::Direct)?;
            self.set_conversation_profile_key(&member_id, &requesting.profile_key)?;
        }
        let local_aci = self.local_aci();
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        transaction.execute(
            "UPDATE conversations SET title = ?2 WHERE id = ?1",
            params![id, state.title],
        )?;
        transaction.execute(
            "UPDATE groups SET revision = ?2, wanted_revision = MAX(wanted_revision, ?2),
                is_member = ?3, description = ?4, timer = ?5, announcements_only = ?6,
                attributes_access = ?7, members_access = ?8, link_access = ?9,
                invite_link_password = ?10
             WHERE id = ?1",
            params![
                id,
                state.revision,
                state
                    .members
                    .iter()
                    .any(|member| member.aci.service_id_string() == local_aci),
                state.description,
                state.timer,
                state.announcements_only,
                state.attributes_access.column(),
                state.members_access.column(),
                state.link_access.column(),
                Some(&state.invite_link_password).filter(|password| !password.is_empty()),
            ],
        )?;
        transaction.execute("DELETE FROM group_members WHERE group_id = ?1", [id])?;
        for member in &state.members {
            transaction.execute(
                "INSERT OR REPLACE INTO group_members (group_id, member, admin) VALUES (?1, ?2, ?3)",
                params![id, member.aci.service_id_string(), member.admin],
            )?;
        }
        transaction.execute("DELETE FROM group_pending WHERE group_id = ?1", [id])?;
        for invited in &state.invited {
            transaction.execute(
                "INSERT OR REPLACE INTO group_pending
                    (group_id, member, requesting, added_by, timestamp)
                 VALUES (?1, ?2, 0, ?3, ?4)",
                params![
                    id,
                    invited.service_id.service_id_string(),
                    invited.added_by.map(|aci| aci.service_id_string()),
                    invited.timestamp as i64,
                ],
            )?;
        }
        for requesting in &state.requesting {
            transaction.execute(
                "INSERT OR REPLACE INTO group_pending
                    (group_id, member, requesting, added_by, timestamp)
                 VALUES (?1, ?2, 1, NULL, ?3)",
                params![id, requesting.aci.service_id_string(), requesting.timestamp as i64],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The group link's password we asked to join with, while we wait.
    pub fn join_request(&self, id: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT g.invite_link_password FROM groups g
                 JOIN group_pending p ON p.group_id = g.id
                 WHERE g.id = ?1 AND p.member = ?2 AND p.requesting = 1 AND NOT g.is_member",
                params![id, self.local_aci()],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// We asked to join through the group link with `password`.
    pub fn set_join_request(&self, id: &str, password: &[u8]) -> Result<()> {
        let connection = self.connection();
        connection.execute(
            "UPDATE groups SET invite_link_password = ?2, is_member = 0 WHERE id = ?1",
            params![id, password],
        )?;
        connection.execute(
            "INSERT OR REPLACE INTO group_pending (group_id, member, requesting, timestamp)
             VALUES (?1, ?2, 1, ?3)",
            params![id, self.local_aci(), now_millis() as i64],
        )?;
        Ok(())
    }

    pub fn clear_join_request(&self, id: &str) -> Result<()> {
        self.connection().execute(
            "DELETE FROM group_pending WHERE group_id = ?1 AND member = ?2 AND requesting = 1",
            params![id, self.local_aci()],
        )?;
        Ok(())
    }

    /// A group's name as its link shows it, before we can read the group.
    pub fn set_group_preview(&self, id: &str, title: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE conversations SET title = ?2 WHERE id = ?1 AND (title IS NULL OR title = '')",
            params![id, title],
        )?;
        Ok(())
    }

    /// Whether we're invited to a group only by our phone number.
    pub fn invited_by_number(&self, id: &str) -> Result<bool> {
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM group_pending
                WHERE group_id = ?1 AND requesting = 0 AND member = ?3)
             AND NOT EXISTS (SELECT 1 FROM group_pending
                WHERE group_id = ?1 AND requesting = 0 AND member = ?2)
             AND NOT EXISTS (SELECT 1 FROM group_members
                WHERE group_id = ?1 AND member = ?2)",
            params![id, self.local_aci(), self.local_pni()],
            |row| row.get(0),
        )?)
    }

    /// The server says we aren't a member; stop asking until something new
    /// happens in the group.
    pub fn set_group_left(&self, id: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE groups SET is_member = 0, revision = MAX(revision, wanted_revision)
             WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message<'a>(conversation_id: &'a str, sent_at: u64, body: &'a str) -> NewMessage<'a> {
        NewMessage {
            conversation_id,
            author: "them",
            author_device: 1,
            sent_at,
            received_at: sent_at + 1,
            outgoing: false,
            body,
            status: MessageStatus::Delivered,
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        }
    }

    #[test]
    fn nicknames_come_first_and_follow_the_phone() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        store.set_contact_name("them", Some("Alice Liddell")).unwrap();
        let title = || store.conversation("them").unwrap().unwrap().title;
        assert_eq!(title(), "Alice Liddell");
        store.apply_phone_nickname("them", "Ali", "").unwrap();
        store.apply_phone_note("them", "").unwrap();
        assert_eq!(title(), "Ali");
        store.set_nickname("them", "Al", "L", "met at the crag").unwrap();
        assert_eq!(title(), "Al L");
        // The phone saying the same again doesn't undo ours...
        store.apply_phone_nickname("them", "Ali", "").unwrap();
        store.apply_phone_note("them", "").unwrap();
        assert_eq!(title(), "Al L");
        let info = store.conversation_info("them").unwrap();
        assert_eq!(info.note.as_deref(), Some("met at the crag"));
        // ...but a change on the phone comes through.
        store.apply_phone_nickname("them", "Allie", "").unwrap();
        assert_eq!(title(), "Allie");
        store.set_nickname("them", " ", "", "").unwrap();
        assert_eq!(title(), "Alice Liddell");
        assert_eq!(store.conversation_info("them").unwrap().note, None);
    }

    #[test]
    fn messages_are_deduplicated_and_paged() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        for index in 0..5u64 {
            let body = format!("message {index}");
            assert!(store
                .insert_message(&message("them", 100 + index, &body))
                .unwrap()
                .is_some());
        }
        assert!(store.insert_message(&message("them", 100, "again")).unwrap().is_none());

        let newest = store.messages("them", None, 2).unwrap();
        assert_eq!(
            newest.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            ["message 3", "message 4"]
        );
        let older = store.messages("them", Some(newest[0].id), 10).unwrap();
        assert_eq!(older.len(), 3);
        assert_eq!(older[0].body, "message 0");

        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.unread, 5);
        assert_eq!(conversation.preview, "message 4");
        assert_eq!(conversation.last_activity, 104);
        store.mark_read("them", None).unwrap();
        assert_eq!(store.conversations().unwrap()[0].unread, 0);
    }

    #[test]
    fn deleting_for_everyone_keeps_nothing_it_said() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let quote = NewQuote {
            sent_at: 50,
            author: "me".into(),
            text: "what we said before".into(),
            ..Default::default()
        };
        let mut new = message("them", 100, "a secret");
        new.quote = Some(&quote);
        let id = store.insert_message(&new).unwrap().unwrap().id;
        store.set_reaction(id, "me", Some("👍"), 101).unwrap();
        for (sent_at, text) in [(100, "a secret"), (110, "an edit"), (120, "another")] {
            if sent_at > 100 {
                store.edit_message(id, text, &[], sent_at).unwrap();
            }
            store
                .log_sent(sent_at, "them", text.as_bytes(), true, &["them".to_owned()], 100)
                .unwrap();
        }
        store.mark_deleted(id).unwrap();
        let kept: (Option<String>, Option<String>, i64) = store
            .connection()
            .query_row(
                "SELECT body, quote_text,
                    (SELECT COUNT(*) FROM reactions WHERE message_id = ?1)
                 FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, (None, None, 0));
        for sent_at in [100, 110, 120] {
            assert!(store.logged_for("them", sent_at).unwrap().is_none());
        }
    }

    #[test]
    fn edits_are_read_and_receipted_on_their_own() {
        let store = Store::open_in_memory().unwrap();
        store.set_local_aci("me");
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let id = store.insert_message(&message("them", 100, "helo")).unwrap().unwrap().id;
        let read = |sent_at: &[u64]| {
            let read = store.mark_read("them", None).unwrap().messages;
            assert_eq!(read.iter().map(|(_, sent_at)| *sent_at).collect::<Vec<_>>(), sent_at);
        };
        read(&[100]);
        store.edit_message(id, "hello", &[], 110).unwrap();
        let chat = store.conversation("them").unwrap().unwrap();
        assert_eq!((chat.unread, chat.unread_edits), (0, 1));
        read(&[110]);
        read(&[]);
        assert_eq!(store.conversation("them").unwrap().unwrap().unread_edits, 0);

        let mut ours = message("them", 200, "yse");
        ours.author = "me";
        ours.outgoing = true;
        ours.status = MessageStatus::Sent;
        let id = store.insert_message(&ours).unwrap().unwrap().id;
        let receipt = |sent_at| {
            store.record_receipt("them", sent_at, MessageStatus::Read, 300).unwrap();
            let status = store.message(id).unwrap().unwrap().status;
            (status, store.receipts(id).unwrap().len())
        };
        assert_eq!(receipt(200), (MessageStatus::Read, 1));
        // What it says now nobody read yet, whatever they read before.
        store.edit_message(id, "yes", &[], 210).unwrap();
        assert_eq!(receipt(200), (MessageStatus::Sent, 0));
        assert_eq!(receipt(210), (MessageStatus::Read, 1));
        assert_eq!(store.conversation("them").unwrap().unwrap().unread_edits, 0);
    }

    #[test]
    fn messages_stay_in_the_order_they_came() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        // The last one was long on its way.
        for sent_at in [100, 300, 400, 200] {
            store.insert_message(&message("them", sent_at, &sent_at.to_string())).unwrap();
        }
        let pages = |mut page: Page, next: fn(&Messages) -> Option<Page>| {
            let mut pages = Vec::new();
            loop {
                let loaded = store.load_messages("them", page, 2, |loaded| loaded).unwrap();
                pages.push(loaded.messages.iter().map(|m| m.sent_at).collect::<Vec<_>>());
                let Some(more) = next(&loaded) else { break pages };
                page = more;
            }
        };
        let older = pages(Page::Newest, |page| {
            page.older.then(|| Page::Before(page.messages[0].id))
        });
        assert_eq!(older, [[400, 200], [100, 300]]);
        let newer = pages(Page::After(0), |page| {
            page.newer.then(|| Page::After(page.messages[1].id))
        });
        assert_eq!(newer, [[100, 300], [400, 200]]);

        // It's the newest in the list too, and reading what came before
        // doesn't read it.
        let chat = || store.conversation("them").unwrap().unwrap();
        assert_eq!((chat().preview.as_str(), chat().last_activity), ("200", 400));
        let third = store.messages("them", None, 2).unwrap()[0].id;
        assert_eq!(store.mark_read("them", Some(third)).unwrap().messages.len(), 3);
        assert_eq!(chat().unread, 1);
        assert!(!store.mark_read("them", Some(third)).unwrap().changed);
        assert!(store.mark_read("them", None).unwrap().changed);
        assert!(!store.mark_read("them", None).unwrap().changed);
        store.delete_message(third + 1).unwrap();
        assert_eq!((chat().preview.as_str(), chat().last_activity), ("400", 400));
    }

    #[test]
    fn chats_update_without_going_through_their_messages() {
        let store = Store::open_in_memory().unwrap();
        let connection = store.connection();
        let plan: Vec<String> = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {CONVERSATION_QUERY} WHERE c.id = 'them'"))
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        let all = "USING COVERING INDEX messages_in_chat (conversation_id=?)";
        let by_chat: Vec<_> = plan.iter().filter(|step| step.contains(all)).collect();
        // Only to find the newest one.
        assert!(matches!(by_chat[..], [step] if step.starts_with("SEARCH l ")), "{plan:#?}");
    }

    #[test]
    fn chats_open_at_what_wasnt_read() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let ids: Vec<_> = (0..20)
            .map(|index| {
                let new = message("them", 100 + index, "hi");
                store.insert_message(&new).unwrap().unwrap().id
            })
            .collect();
        let opening = || {
            let page = store.load_messages("them", Page::Opening, 3, |loaded| loaded).unwrap();
            let shown: Vec<_> = page.messages.iter().map(|message| message.id).collect();
            (shown, page.older, page.newer, page.unread)
        };
        // Someone new: from the start.
        assert_eq!(opening(), (ids[..3].to_vec(), false, true, None));
        store.accept("them").unwrap();
        assert_eq!(opening(), (ids[..4].to_vec(), false, true, Some(ids[0])));
        store.mark_read("them", Some(ids[9])).unwrap();
        assert_eq!(opening(), (ids[7..14].to_vec(), true, true, Some(ids[10])));
        let page = store.load_messages("them", Page::Opening, 3, |loaded| loaded).unwrap();
        assert!(page.messages.iter().all(|message| message.unread == (message.id > ids[9])));
        // Jumping elsewhere tells where it was left, too.
        let around = || store.load_messages("them", Page::Around(ids[1]), 3, |loaded| loaded).unwrap();
        assert_eq!(around().messages.iter().map(|m| m.id).collect::<Vec<_>>(), ids[..5]);
        assert_eq!(around().unread, Some(ids[10]));
        store.mark_read("them", None).unwrap();
        assert_eq!(opening(), (ids[17..].to_vec(), true, false, None));
        assert_eq!(around().unread, None);

        // An empty chat has nothing more.
        store.delete_conversation_messages("them", None, true).unwrap();
        assert_eq!(opening(), (Vec::new(), false, false, None));
    }

    /// One that didn't decrypt and came again goes where it would have
    /// been, unless what's there was seen already.
    #[test]
    fn what_comes_again_takes_its_place() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let bodies = || -> Vec<String> {
            let messages = store.messages("them", None, 10).unwrap();
            messages.into_iter().map(|message| message.body).collect()
        };
        let insert = |sent_at, body: &str, place| {
            store.insert_message_at(&message("them", sent_at, body), place).unwrap()
        };
        let first = keep_place(&store.connection()).unwrap();
        insert(200, "second", None).unwrap();
        let third = keep_place(&store.connection()).unwrap();
        insert(400, "fourth", None).unwrap();
        assert!(insert(100, "first", Some(first)).is_some());
        assert!(insert(100, "first", Some(first)).is_none());
        assert_eq!(bodies(), ["first", "second", "fourth"]);
        store.mark_read("them", None).unwrap();
        assert!(insert(300, "third", Some(third)).is_some());
        assert_eq!(bodies(), ["first", "second", "fourth", "third"]);
        assert_eq!(store.conversation("them").unwrap().unwrap().unread, 1);
    }

    #[test]
    fn attachments_are_stored_and_queued() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let photo = NewAttachment {
            kind: AttachmentKind::classify("image/jpeg", 0),
            content_type: "image/jpeg".into(),
            file_name: None,
            size: 1000,
            width: 640,
            height: 480,
            blur_hash: None,
            pointer: Some(vec![1, 2, 3]),
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Queued,
            waveform: None,
            duration: None,
        };
        let document = NewAttachment {
            kind: AttachmentKind::classify("application/pdf", 0),
            content_type: "application/pdf".into(),
            file_name: Some("report.pdf".into()),
            size: 5000,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: Some(vec![4, 5, 6]),
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Pending,
            waveform: None,
            duration: None,
        };
        let mut message = message("them", 100, "");
        let attachments = [photo, document];
        message.attachments = &attachments;
        let stored = store.insert_message(&message).unwrap().unwrap();
        assert_eq!(stored.attachments.len(), 2);
        assert_eq!(stored.attachments[0].kind, AttachmentKind::Image);
        assert_eq!(stored.attachments[1].kind, AttachmentKind::File);

        let photo_id = stored.attachments[0].id;
        let document_id = stored.attachments[1].id;
        assert_eq!(store.attachments_to_download().unwrap(), [photo_id]);
        assert_eq!(store.queue_download(document_id).unwrap(), Some(stored.id));
        assert_eq!(store.attachments_to_download().unwrap(), [photo_id, document_id]);

        store.set_attachment_file(photo_id, "attachments/photo.jpg").unwrap();
        let loaded = store.message(stored.id).unwrap().unwrap();
        assert_eq!(loaded.attachments[0].state, AttachmentState::Ready);
        assert!(loaded.attachments[0].path.as_deref().unwrap().ends_with("attachments/photo.jpg"));

        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.preview_media.as_deref(), Some("Photo"));
    }

    #[test]
    fn profile_fetches_keep_what_they_cant_read() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        store.set_conversation_profile_key("them", &[1; 32]).unwrap();
        // The name the phone's contacts had for their profile.
        store.set_profile_name_if_unknown("them", "Dana Scully").unwrap();
        let title = || store.conversation("them").unwrap().unwrap().title;
        let last_key = || {
            store
                .connection()
                .query_row(
                    "SELECT last_profile_key FROM conversations WHERE id = 'them'",
                    [],
                    |row| row.get::<_, Option<Vec<u8>>>(0),
                )
                .unwrap()
        };
        // A profile that isn't there, or doesn't decrypt, leaves the name.
        store.mark_profile_fetched("them", &[1; 32], 100, None).unwrap();
        assert_eq!(title(), "Dana Scully");
        assert_eq!(last_key(), None);
        // One that does decrypt sets it and is remembered.
        store.set_profile_name("them", "Dana K. Scully").unwrap();
        store.mark_profile_fetched("them", &[1; 32], 200, Some(&[1; 32])).unwrap();
        assert_eq!(title(), "Dana K. Scully");
        assert_eq!(last_key(), Some(vec![1; 32]));
        // A later one that doesn't keeps the key that did.
        store.set_conversation_profile_key("them", &[2; 32]).unwrap();
        store.mark_profile_fetched("them", &[2; 32], 300, None).unwrap();
        assert_eq!(last_key(), Some(vec![1; 32]));
        assert_eq!(title(), "Dana K. Scully");
    }

    #[test]
    fn downloads_go_newest_first() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("group", ConversationKind::Group).unwrap();
        let photo = |state| NewAttachment {
            kind: AttachmentKind::Image,
            content_type: "image/jpeg".into(),
            file_name: None,
            size: 1000,
            width: 640,
            height: 480,
            blur_hash: None,
            pointer: Some(vec![1]),
            plaintext_hash: None,
            file: None,
            state,
            waveform: None,
            duration: None,
        };
        let now = now_millis();
        let insert = |sent_at: u64, state| {
            let attachments = [photo(state)];
            let mut message = message("group", sent_at, "");
            message.attachments = &attachments;
            store.insert_message(&message).unwrap().unwrap().attachments[0].id
        };
        // A transferred history's photos, queued a while ago: an old one
        // and a recent one.
        let ancient = insert(now - 90 * 24 * 60 * 60 * 1000, AttachmentState::Queued);
        let recent = insert(now - 24 * 60 * 60 * 1000, AttachmentState::Queued);
        store
            .connection()
            .execute("UPDATE attachments SET queued_at = 1", [])
            .unwrap();
        // One the user hasn't asked for, and a new message's photo.
        let waiting = insert(now - 2 * 24 * 60 * 60 * 1000, AttachmentState::Pending);
        let new = insert(now, AttachmentState::Queued);
        store
            .connection()
            .execute("UPDATE attachments SET queued_at = 2 WHERE id = ?1", [new])
            .unwrap();

        // The new photo goes before the history.
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(new));
        // So does one the user clicked.
        store.queue_download(waiting).unwrap();
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(waiting));
        // Downloads a session left behind wait again, in their place.
        store.requeue_downloads().unwrap();
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(waiting));

        // The old one can't be on Signal's servers anymore.
        let stale = store
            .unqueue_stale_downloads(now - crate::attachments::TRANSIT_MAX_AGE)
            .unwrap();
        assert_eq!(stale, 1);
        let state = |id: i64| {
            store
                .connection()
                .query_row("SELECT state FROM attachments WHERE id = ?1", [id], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(state(ancient), AttachmentState::Pending.column());
        store.set_attachment_file(waiting, "attachments/waiting.jpg").unwrap();
        // A failed try waits its turn: none is due until then.
        let claimed = store.claim_next_download(now).unwrap().unwrap();
        assert_eq!(claimed, (new, 0));
        assert!(store.retry_download(new, 0, now).unwrap());
        assert_eq!(store.next_download_retry().unwrap(), Some(now + 30_000));
        assert_eq!(AttachmentState::Queued.column(), 1);
        assert_eq!(AttachmentState::Pending.column(), 0);
        let shown = |id: i64| {
            let message = store
                .connection()
                .query_row("SELECT message_id FROM attachments WHERE id = ?1", [id], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            store.message(message).unwrap().unwrap().attachments[0].state
        };
        assert_eq!(shown(new), AttachmentState::Pending);
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(recent));
        store.requeue_downloads().unwrap();
        assert_eq!(
            store.claim_next_download(now + 30_000).unwrap(),
            Some((new, 1))
        );
        // The fifth failure is the last.
        assert!(!store.retry_download(new, 4, now).unwrap());
        assert_eq!(state(new), AttachmentState::Failed.column());
        // Clicked, it gets all its tries again.
        store.queue_download(new).unwrap();
        assert_eq!(store.claim_next_download(now).unwrap(), Some((new, 0)));
        store.requeue_downloads().unwrap();
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(new));
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), Some(recent));
        assert_eq!(store.claim_next_download(now).unwrap().map(|(id, _)| id), None);
    }

    #[test]
    fn played_voice_messages_and_found_media_are_kept() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let attachment = |kind, content_type: &str| NewAttachment {
            kind,
            content_type: content_type.into(),
            file_name: None,
            size: 1000,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: Some(vec![1]),
            plaintext_hash: None,
            file: Some("attachments/file".into()),
            state: AttachmentState::Ready,
            waveform: Some(vec![0, 128, 255]),
            duration: Some(2.5),
        };
        let mut voice = message("them", 100, "");
        let voices = [attachment(AttachmentKind::Voice, "audio/mpeg")];
        voice.attachments = &voices;
        let voice = store.insert_message(&voice).unwrap().unwrap();
        assert!(!voice.viewed);
        assert_eq!(voice.attachments[0].waveform.as_deref(), Some(&[0, 128, 255][..]));
        assert_eq!(voice.attachments[0].duration, Some(2.5));

        // Played once.
        let played = store.mark_viewed(voice.id).unwrap().unwrap();
        assert_eq!((played.author.as_str(), played.sent_at), ("them", 100));
        assert!(store.mark_viewed(voice.id).unwrap().is_none());
        assert!(store.message(voice.id).unwrap().unwrap().viewed);

        let mut video = message("them", 200, "");
        let videos = [NewAttachment {
            waveform: None,
            duration: None,
            ..attachment(AttachmentKind::Video, "video/mp4")
        }];
        video.attachments = &videos;
        let video = store.insert_message(&video).unwrap().unwrap();
        let id = video.attachments[0].id;
        let media = AttachmentMedia {
            duration: Some(3.),
            thumbnail: Some(b"jpeg".to_vec()),
            width: Some(320),
            height: Some(180),
            ..Default::default()
        };
        assert_eq!(store.set_attachment_media(id, &media).unwrap(), Some(video.id));
        let found = &store.message(video.id).unwrap().unwrap().attachments[0];
        assert_eq!((found.width, found.height, found.duration), (320, 180, Some(3.)));
        let thumbnail = found.thumbnail.clone().unwrap();
        assert_eq!(std::fs::read(&thumbnail).map(|data| data.len() > 4).ok(), Some(true));

        // What we knew stays: the first frame isn't made twice.
        let again = AttachmentMedia {
            duration: Some(9.),
            thumbnail: Some(b"other".to_vec()),
            ..Default::default()
        };
        store.set_attachment_media(id, &again).unwrap();
        let found = &store.message(video.id).unwrap().unwrap().attachments[0];
        assert_eq!((found.duration, found.thumbnail.as_ref()), (Some(3.), Some(&thumbnail)));

        // And goes with the message.
        store.delete_message(video.id).unwrap();
        assert!(!std::path::Path::new(&thumbnail).exists());
    }

    #[test]
    fn edits_keep_what_was_said_before() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let stored = store.insert_message(&message("them", 100, "helo")).unwrap().unwrap();
        store.edit_message(stored.id, "hello", &[], 200).unwrap();
        store.edit_message(stored.id, "hello there", &[], 300).unwrap();
        let history = store.edit_history(stored.id).unwrap();
        let versions: Vec<(u64, &str)> = history
            .iter()
            .map(|revision| (revision.sent_at, revision.body.as_str()))
            .collect();
        assert_eq!(versions, [(300, "hello there"), (200, "hello"), (100, "helo")]);

        // Deleted for everyone, nothing of it stays.
        store.mark_deleted(stored.id).unwrap();
        assert!(store.edit_history(stored.id).unwrap().is_empty());
    }

    #[test]
    fn pins_keep_their_order_and_limit() {
        let store = Store::open_in_memory().unwrap();
        let ids = ["a", "b", "c", "d", "e"];
        for id in ids {
            store.ensure_conversation(id, ConversationKind::Direct).unwrap();
        }
        let pinned = |store: &Store, id: &str| {
            store.conversation(id).unwrap().unwrap().pinned
        };
        for id in &ids[..4] {
            assert!(store.set_pinned(id, true).unwrap());
        }
        assert!(!store.set_pinned("e", true).unwrap());
        assert_eq!(pinned(&store, "e"), 0);
        assert!(store.set_pinned("b", false).unwrap());
        assert!(store.set_pinned("e", true).unwrap());
        assert_eq!(pinned(&store, "a"), 1);
        assert_eq!(pinned(&store, "b"), 0);
        assert_eq!(pinned(&store, "e"), 5);

        store.apply_phone_pins(&["c".to_owned(), "a".to_owned()]).unwrap();
        assert_eq!(pinned(&store, "c"), 1);
        assert_eq!(pinned(&store, "a"), 2);
        assert_eq!(pinned(&store, "e"), 0);
    }

    #[test]
    fn phone_changes_apply_once() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let state = |store: &Store| {
            let conversation = store.conversation("them").unwrap().unwrap();
            (conversation.archived, conversation.marked_unread)
        };
        store.apply_phone_archived("them", true).unwrap();
        store.apply_phone_marked_unread("them", true).unwrap();
        assert_eq!(state(&store), (true, true));
        // Ours stay while the phone says the same again...
        store.set_archived("them", false).unwrap();
        store.mark_read("them", None).unwrap();
        store.apply_phone_archived("them", true).unwrap();
        store.apply_phone_marked_unread("them", true).unwrap();
        assert_eq!(state(&store), (false, false));
        // ...and its changes come through.
        store.apply_phone_archived("them", false).unwrap();
        store.apply_phone_archived("them", true).unwrap();
        assert_eq!(state(&store), (true, false));
    }

    #[test]
    fn new_messages_unarchive_unless_kept_muted() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let archived = |store: &Store| store.conversation("them").unwrap().unwrap().archived;

        store.set_archived("them", true).unwrap();
        store.unarchive_for_message("them").unwrap();
        assert!(!archived(&store));

        store.set_archived("them", true).unwrap();
        store.set_muted_until("them", u64::MAX).unwrap();
        store.put_item(KEEP_MUTED_ARCHIVED_ITEM, &true).unwrap();
        store.unarchive_for_message("them").unwrap();
        assert!(archived(&store), "muted chats stay archived");

        store.put_item(KEEP_MUTED_ARCHIVED_ITEM, &false).unwrap();
        store.unarchive_for_message("them").unwrap();
        assert!(!archived(&store));
    }

    #[test]
    fn search_ignores_case_and_spoilers() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let spoiler = [BodyRange {
            start: 5,
            length: 6,
            mention: None,
            style: Some(crate::text::TextStyle::Spoiler),
        }];
        let mut hidden = message("them", 100, "Żółw secret");
        hidden.body_ranges = &spoiler;
        store.insert_message(&hidden).unwrap();
        store.insert_message(&message("them", 200, "ŻÓŁW again")).unwrap();

        let found = store.search_messages("żółw", None).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text, "ŻÓŁW again", "newest first");
        assert!(store.search_messages("secret", None).unwrap().is_empty());
        assert!(store.search_messages("  ", None).unwrap().is_empty());
    }

    #[test]
    fn chats_are_cleared_and_deleted() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        for sent_at in [100, 200, 300] {
            store.insert_message(&message("them", sent_at, "hi")).unwrap();
        }
        let mut disappearing = message("them", 400, "gone soon");
        disappearing.expire_timer = 60;
        store.insert_message(&disappearing).unwrap();

        let recent = store.addressable_messages("them", 5, false).unwrap();
        let times = recent.iter().map(|m| m.sent_at).collect::<Vec<_>>();
        assert_eq!(times, [400, 300, 200, 100], "newest first");
        assert!(recent[0].disappearing);
        assert_eq!(store.addressable_messages("them", 5, true).unwrap().len(), 3);

        let named = [("them".to_owned(), 200), ("them".to_owned(), 999)];
        let newest = store.newest_of("them", &named).unwrap();
        let second = store.messages("them", None, 10).unwrap()[1].id;
        assert_eq!(newest, Some(second));

        store.delete_conversation_messages("them", newest, false).unwrap();
        assert_eq!(store.messages("them", None, 10).unwrap().len(), 2);
        assert_eq!(store.conversation("them").unwrap().unwrap().last_activity, 400);

        store.delete_conversation_messages("them", None, true).unwrap();
        assert!(store.messages("them", None, 10).unwrap().is_empty());
        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.last_activity, 400, "a cleared chat stays in the list");

        store.set_archived("them", true).unwrap();
        store.delete_conversation_messages("them", None, false).unwrap();
        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.last_activity, 0, "a deleted chat leaves the list");
        assert!(!conversation.archived);
    }

    #[test]
    fn a_strangers_photo_waits_for_us_to_accept() {
        let store = Store::open_in_memory().unwrap();
        for id in ["them", "member"] {
            store.ensure_conversation(id, ConversationKind::Direct).unwrap();
            store.set_conversation_profile_key(id, &[1; 32]).unwrap();
            let hi = NewMessage { author: id, ..message(id, 100, "hi") };
            store.insert_message(&hi).unwrap().unwrap();
        }
        let to_fetch = || -> Vec<String> {
            store.profiles_to_fetch(0).unwrap().into_iter().map(|(id, ..)| id).collect()
        };
        assert_eq!(to_fetch(), ["them", "member"]);
        for id in ["them", "member"] {
            assert!(store.hold_avatar(id, true).unwrap());
            store.mark_profile_fetched(id, &[1; 32], 1000, None).unwrap();
        }
        assert!(to_fetch().is_empty());
        store.accept("them").unwrap();
        assert_eq!(to_fetch(), ["them"]);
        assert!(!store.hold_avatar("them", true).unwrap());
        assert!(to_fetch().is_empty());

        // Someone we're in a group with, once that's accepted.
        store.ensure_group("group", &[3; 32], 0).unwrap();
        store
            .connection()
            .execute_batch(
                "UPDATE groups SET revision = 0, is_member = 1;
                 INSERT INTO group_members (group_id, member, admin) VALUES ('group', 'member', 0);",
            )
            .unwrap();
        assert!(store.hold_avatar("member", true).unwrap());
        assert!(store.hold_avatar("group", true).unwrap());
        assert!(store.groups_to_fetch().unwrap().is_empty());
        store.accept("group").unwrap();
        assert_eq!(to_fetch(), ["member"]);
        assert_eq!(store.groups_to_fetch().unwrap().len(), 1);
        assert!(!store.hold_avatar("member", true).unwrap());
        assert!(!store.hold_avatar("group", true).unwrap());
        assert!(store.groups_to_fetch().unwrap().is_empty());
        // Without a photo there's nothing to wait for.
        store.set_blocked("them", true).unwrap();
        assert!(!store.hold_avatar("them", false).unwrap());
    }

    #[test]
    fn contacts_are_signal_connections() {
        let store = Store::open_in_memory().unwrap();
        for id in ["friend", "named", "blocked", "stranger"] {
            store.ensure_conversation(id, ConversationKind::Direct).unwrap();
        }
        store.ensure_conversation("group", ConversationKind::Group).unwrap();
        store.apply_phone_contact_state("friend", true, false, false).unwrap();
        store.set_contact_name("named", Some("From the phone")).unwrap();
        store.apply_phone_contact_state("blocked", true, true, false).unwrap();
        store.apply_phone_contact_state("group", true, false, false).unwrap();
        let contact = |id: &str| store.conversation(id).unwrap().unwrap().contact;
        assert!(contact("friend"));
        assert!(contact("named"));
        assert!(!contact("blocked"));
        assert!(!contact("stranger"));
        assert!(!contact("group"));
    }

    #[test]
    fn search_in_one_chat() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        store.ensure_conversation("other", ConversationKind::Direct).unwrap();
        store.insert_message(&message("them", 100, "hello there")).unwrap();
        store.insert_message(&message("other", 200, "hello again")).unwrap();

        assert_eq!(store.search_messages("hello", None).unwrap().len(), 2);
        let found = store.search_messages("hello", Some("them")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].conversation_id, "them");
    }

    #[test]
    fn deleted_messages_leave_no_trace() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let kept = store.insert_message(&message("them", 100, "kept")).unwrap().unwrap();
        let mut failed = message("them", 200, "never sent");
        failed.author = "me";
        failed.outgoing = true;
        failed.status = MessageStatus::Failed;
        let failed = store.insert_message(&failed).unwrap().unwrap();
        assert_eq!(store.conversation("them").unwrap().unwrap().last_activity, 200);

        assert_eq!(store.delete_message(failed.id).unwrap().as_deref(), Some("them"));
        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.last_activity, 100);
        assert_eq!(conversation.preview, "kept");

        store.delete_message(kept.id).unwrap();
        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.last_activity, 0, "an empty chat leaves the list");
        assert!(store.messages("them", None, 10).unwrap().is_empty());
    }

    #[test]
    fn receipts_are_kept_per_recipient() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("group", ConversationKind::Group).unwrap();
        store.set_local_aci("me");
        let mut sent = message("group", 100, "hello all");
        sent.author = "me";
        sent.outgoing = true;
        sent.status = MessageStatus::Sent;
        let sent = store.insert_message(&sent).unwrap().unwrap();

        let receipt = |from, sent_at, status, at| {
            store.record_receipt(from, sent_at, status, at).unwrap()
        };
        let changed = receipt("alice", 100, MessageStatus::Delivered, 1000).unwrap();
        assert_eq!(changed.status, MessageStatus::Delivered);
        receipt("bob", 100, MessageStatus::Read, 2000);
        receipt("alice", 100, MessageStatus::Read, 3000);
        // A late duplicate doesn't move the times.
        assert!(receipt("alice", 100, MessageStatus::Read, 4000).is_none());
        assert_eq!(
            store.receipts(sent.id).unwrap(),
            [
                Receipt {
                    recipient: "alice".into(),
                    delivered_at: Some(1000),
                    read_at: Some(3000),
                },
                Receipt {
                    recipient: "bob".into(),
                    delivered_at: Some(2000),
                    read_at: Some(2000),
                },
            ]
        );
        assert_eq!(store.message(sent.id).unwrap().unwrap().status, MessageStatus::Read);
    }

    #[test]
    fn replies_find_what_they_quote() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let photo = NewAttachment {
            kind: AttachmentKind::Image,
            content_type: "image/jpeg".into(),
            file_name: None,
            size: 1000,
            width: 640,
            height: 480,
            blur_hash: None,
            pointer: Some(vec![1]),
            plaintext_hash: None,
            file: Some("attachments/photo.jpg".into()),
            state: AttachmentState::Ready,
            waveform: None,
            duration: None,
        };
        let mut original = message("them", 100, "look at this");
        let attachments = [photo];
        original.attachments = &attachments;
        let original = store.insert_message(&original).unwrap().unwrap();

        let quote = store.quote_of(original.id).unwrap().unwrap();
        assert_eq!((quote.sent_at, quote.author.as_str()), (100, "them"));
        assert_eq!(quote.content_type.as_deref(), Some("image/jpeg"));

        let mut reply = message("them", 200, "nice");
        reply.author = "me";
        reply.outgoing = true;
        reply.quote = Some(&quote);
        let reply = store.insert_message(&reply).unwrap().unwrap();
        let shown = reply.quote.unwrap();
        assert_eq!(shown.message_id, Some(original.id));
        assert_eq!(shown.text, "look at this");
        assert_eq!(shown.media.as_deref(), Some("Photo"));
        assert!(shown.thumbnail.unwrap().ends_with("attachments/photo.jpg"));

        let (body, _, forwarded) = store.forward_source(original.id).unwrap().unwrap();
        assert_eq!(body, "look at this");
        assert_eq!(forwarded.len(), 1);
        assert_eq!(forwarded[0].file.as_deref(), Some("attachments/photo.jpg"));
    }

    #[test]
    fn reactions_are_one_per_person() {
        let store = Store::open_in_memory().unwrap();
        store.set_local_aci("me");
        store.ensure_conversation("group", ConversationKind::Group).unwrap();
        let message = store.insert_message(&message("group", 100, "hi")).unwrap().unwrap();
        let heart = "\u{2764}\u{FE0F}";

        assert!(store.set_reaction(message.id, "alice", Some(heart), 200).unwrap());
        assert!(store.set_reaction(message.id, "me", Some("\u{1F44D}"), 300).unwrap());
        assert!(store.set_reaction(message.id, "bob", Some(heart), 400).unwrap());
        // An older reaction arriving late doesn't replace a newer one.
        assert!(!store.set_reaction(message.id, "bob", Some("\u{1F622}"), 350).unwrap());
        // A new one does.
        assert!(store.set_reaction(message.id, "me", Some(heart), 500).unwrap());

        let loaded = store.message(message.id).unwrap().unwrap();
        assert_eq!(
            loaded.reactions,
            [Reaction {
                emoji: heart.into(),
                reactors: vec!["alice".into(), "bob".into(), "me".into()],
                chosen: true,
            }]
        );
        assert_eq!(store.own_reaction(message.id).unwrap().as_deref(), Some(heart));
        assert!(store.set_reaction(message.id, "me", None, 600).unwrap());
        assert_eq!(store.message(message.id).unwrap().unwrap().reactions[0].reactors.len(), 2);
    }
}
