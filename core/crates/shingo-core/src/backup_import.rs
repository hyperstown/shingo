//! Puts the phone's message history, as the frames of a backup, into our
//! database. Mirrors Signal-Desktop's `ts/services/backups/import.preload.ts`
//! for what Shingo shows: contacts, groups, chats with their settings, and
//! messages with their attachments, quotes, reactions and edits, with the
//! notices about group changes, timers and safety numbers. Like our
//! receiver we leave out stories, and payments and polls Signal-Desktop
//! would turn down come as messages that say what they were.

use std::collections::HashMap;

use libsignal_core::{Aci, Pni, ServiceId};
use libsignal_protocol::IdentityKey;
use prost::Message as _;
use rusqlite::params;

use crate::groups::{GroupChange, GroupUpdate};
use crate::link_previews::{self, NewLinkPreview};
use crate::attachments;
use crate::long_text;
use crate::messages::{
    self, AttachmentKind, AttachmentState, ConversationKind, MessageStatus, NewAttachment,
    NewMessage, NewQuote,
};
use crate::proto::{self, backups};
use crate::safety::VerifiedState;
use crate::shared_contacts::SharedContact;
use crate::store::{Store, StoreError};
use crate::text::{BodyRange, TextStyle};
use crate::unsupported;

/// The only backup version there is, from Signal-Desktop's
/// `BACKUP_VERSION`.
const BACKUP_VERSION: u64 = 1;
/// Frames stored per transaction.
const BATCH: usize = 1000;
/// Desktop's `MuteExpiration.fromProto`: muted forever.
const MUTED_FOREVER: u64 = i64::MAX as u64;
const VOICE_MESSAGE: u32 = 1;
const BORDERLESS: u32 = 2;
const GIF: u32 = 8;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("backup version {0} is newer than we can read")]
    Version(u64),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for ImportError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

type Result<T> = std::result::Result<T, ImportError>;

/// What a recipient of the backup is to us.
#[derive(Clone)]
enum Recipient {
    /// Someone, by service id, which also names our chat with them.
    Person(String),
    Group(String),
}

/// A recipient's receipt for one of our messages.
struct SentReceipt {
    recipient: String,
    at: u64,
    read: bool,
}

/// Our own profile, as the phone has it.
#[derive(Default)]
pub struct OwnProfile {
    pub given_name: String,
    pub family_name: String,
    pub about: String,
    pub about_emoji: String,
}

/// What came in, for the log.
#[derive(Debug, Default)]
pub struct Counts {
    pub contacts: usize,
    pub groups: usize,
    pub chats: usize,
    pub messages: usize,
    /// Items of a kind we don't show, or that point at nothing we know.
    pub skipped: usize,
}

pub struct Importer<'a> {
    store: &'a Store,
    local_aci: String,
    now: u64,
    started: bool,
    in_batch: usize,
    recipients: HashMap<u64, Recipient>,
    chats: HashMap<u64, String>,
    /// The time of each chat's newest item that puts it in the chat list.
    activity: HashMap<String, u64>,
    pins: Vec<(u32, String)>,
    profile: Option<OwnProfile>,
    counts: Counts,
}

fn aci_string(bytes: &[u8]) -> Option<String> {
    Some(Aci::from_uuid_bytes(<[u8; 16]>::try_from(bytes).ok()?).service_id_string())
}

fn optional_aci(bytes: &Option<Vec<u8>>) -> Option<String> {
    bytes.as_deref().and_then(aci_string)
}

fn join_name(given: &str, family: &str) -> Option<String> {
    let name = format!("{} {}", given.trim(), family.trim());
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The ranges we can show, dropping ones outside the body unless they
/// are in a long text's. Mirrors `#fromBodyRanges`.
fn body_ranges(text: &backups::Text, long_text: bool) -> Vec<BodyRange> {
    use backups::body_range::{AssociatedValue, Style};
    let length = text.body.encode_utf16().count() as u64;
    text.body_ranges
        .iter()
        .filter(|range| long_text || u64::from(range.start) + u64::from(range.length) <= length)
        .filter_map(|range| {
            let (mention, style) = match range.associated_value.as_ref()? {
                AssociatedValue::MentionAci(aci) => (Some(aci_string(aci)?), None),
                AssociatedValue::Style(style) => {
                    let style = match Style::try_from(*style).ok()? {
                        Style::None => return None,
                        Style::Bold => TextStyle::Bold,
                        Style::Italic => TextStyle::Italic,
                        Style::Spoiler => TextStyle::Spoiler,
                        Style::Strikethrough => TextStyle::Strikethrough,
                        Style::Monospace => TextStyle::Monospace,
                    };
                    (None, Some(style))
                }
            };
            Some(BodyRange {
                start: range.start,
                length: range.length,
                mention,
                style,
            })
        })
        .collect()
}

/// An attachment as the backup describes it. One still on the transit CDN
/// gets the `AttachmentPointer` it was sent with, to download it like any
/// other; ones that aren't there anymore can't be had. Mirrors
/// `convertFilePointerToAttachment` in Signal-Desktop's
/// `ts/services/backups/util/filePointers.preload.ts`.
fn attachment(pointer: &backups::FilePointer, flags: u32, sticker: bool) -> NewAttachment {
    use backups::file_pointer::locator_info::IntegrityCheck;
    use proto::attachment_pointer::AttachmentIdentifier;

    let content_type = pointer
        .content_type
        .clone()
        .filter(|content_type| !content_type.is_empty())
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    let kind = if sticker {
        AttachmentKind::Sticker
    } else {
        AttachmentKind::classify(&content_type, flags)
    };
    let file_name = pointer.file_name.clone().filter(|name| !name.is_empty());
    let blur_hash = pointer.blur_hash.clone().filter(|hash| !hash.is_empty());
    let locator = pointer.locator_info.as_ref();
    let size = locator.map_or(0, |locator| u64::from(locator.size));
    let transit = locator.and_then(|locator| {
        let cdn_key = locator.transit_cdn_key.clone().filter(|key| !key.is_empty())?;
        if locator.key.len() != 64 {
            return None;
        }
        let (digest, plaintext_hash) = match locator.integrity_check.as_ref()? {
            IntegrityCheck::EncryptedDigest(digest) => (Some(digest.clone()), None),
            IntegrityCheck::PlaintextHash(hash) => (None, Some(hash.clone())),
        };
        let pointer = proto::AttachmentPointer {
            attachment_identifier: Some(AttachmentIdentifier::CdnKey(cdn_key)),
            cdn_number: locator.transit_cdn_number,
            key: Some(locator.key.clone()),
            digest,
            size: Some(locator.size),
            content_type: Some(content_type.clone()),
            file_name: file_name.clone(),
            flags: Some(flags),
            width: pointer.width,
            height: pointer.height,
            caption: pointer.caption.clone(),
            blur_hash: blur_hash.clone(),
            upload_timestamp: locator.transit_tier_upload_timestamp,
            ..Default::default()
        };
        Some((pointer.encode_to_vec(), plaintext_hash))
    });
    let state = match &transit {
        None => AttachmentState::Failed,
        Some(_) if kind.downloads_automatically(size) => AttachmentState::Queued,
        Some(_) => AttachmentState::Pending,
    };
    let (width, height) = (pointer.width, pointer.height);
    let waveform = pointer.audio_waveform.clone().filter(|waveform| !waveform.is_empty());
    let duration = pointer
        .audio_duration_seconds
        .filter(|seconds| seconds.is_finite() && *seconds > 0.)
        .map(f64::from);
    let (pointer, plaintext_hash) = transit.unzip();
    NewAttachment {
        kind,
        content_type,
        file_name,
        size,
        width: width.unwrap_or_default(),
        height: height.unwrap_or_default(),
        blur_hash,
        pointer,
        plaintext_hash: plaintext_hash.flatten(),
        file: None,
        state,
        waveform,
        duration,
    }
}

/// A message's full text, which downloads right away like a received
/// one's.
fn long_text(pointer: &backups::FilePointer) -> NewAttachment {
    let mut attachment = attachment(pointer, 0, false);
    attachment.content_type = long_text::CONTENT_TYPE.to_owned();
    if attachment.state != AttachmentState::Failed {
        attachment.state = long_text::download_state(attachment.size);
    }
    attachment
}

fn message_attachment(attachment: &backups::MessageAttachment) -> Option<NewAttachment> {
    use backups::message_attachment::Flag;
    let flags = match Flag::try_from(attachment.flag).unwrap_or(Flag::None) {
        Flag::None => 0,
        Flag::VoiceMessage => VOICE_MESSAGE,
        Flag::Borderless => BORDERLESS,
        Flag::Gif => GIF,
    };
    let mut imported = self::attachment(attachment.pointer.as_ref()?, flags, false);
    // What our other devices name it by.
    if let Some(encoded) = &mut imported.pointer {
        let mut pointer = proto::AttachmentPointer::decode(encoded.as_slice()).ok()?;
        pointer.client_uuid.clone_from(&attachment.client_uuid);
        *encoded = pointer.encode_to_vec();
    }
    Some(imported)
}

/// A group change as our notices show it. Mirrors
/// `#fromGroupUpdateMessage`; changes we have no words for count as the
/// group being updated.
fn group_change(local_aci: &str, change: &backups::GroupChangeChatUpdate) -> GroupChange {
    use backups::group_change_chat_update::update::Update;
    let mut actor = None;
    let mut updates = Vec::new();
    for update in &change.updates {
        let Some(update) = &update.update else {
            continue;
        };
        let (by, update) = match update {
            Update::GenericGroupUpdate(update) => (optional_aci(&update.updater_aci), None),
            Update::GroupCreationUpdate(update) => {
                (optional_aci(&update.updater_aci), Some(GroupUpdate::Created))
            }
            Update::GroupNameUpdate(update) => (
                optional_aci(&update.updater_aci),
                Some(GroupUpdate::Title {
                    title: update.new_group_name.clone().unwrap_or_default(),
                }),
            ),
            Update::GroupAvatarUpdate(update) => (
                optional_aci(&update.updater_aci),
                Some(GroupUpdate::Avatar {
                    removed: update.was_removed,
                }),
            ),
            Update::GroupDescriptionUpdate(update) => (
                optional_aci(&update.updater_aci),
                Some(GroupUpdate::Description {
                    removed: update.new_description.as_deref().is_none_or(str::is_empty),
                }),
            ),
            Update::GroupAnnouncementOnlyChangeUpdate(update) => (
                optional_aci(&update.updater_aci),
                Some(GroupUpdate::AnnouncementsOnly {
                    enabled: update.is_announcement_only,
                }),
            ),
            Update::GroupAdminStatusUpdate(update) => (
                optional_aci(&update.updater_aci),
                aci_string(&update.member_aci).map(|member| GroupUpdate::Admin {
                    member,
                    admin: update.was_admin_status_granted,
                }),
            ),
            Update::GroupMemberLeftUpdate(update) => {
                let member = aci_string(&update.aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::MemberRemoved { member }),
                )
            }
            Update::GroupMemberRemovedUpdate(update) => (
                optional_aci(&update.remover_aci),
                aci_string(&update.removed_aci).map(|member| GroupUpdate::MemberRemoved { member }),
            ),
            Update::SelfInvitedToGroupUpdate(update) => (
                optional_aci(&update.inviter_aci),
                Some(GroupUpdate::Invited {
                    member: Some(local_aci.to_owned()),
                }),
            ),
            Update::SelfInvitedOtherUserToGroupUpdate(update) => (
                Some(local_aci.to_owned()),
                Some(GroupUpdate::Invited {
                    member: ServiceId::parse_from_service_id_binary(&update.invitee_service_id)
                        .map(|id| id.service_id_string()),
                }),
            ),
            Update::GroupUnknownInviteeUpdate(update) => (
                optional_aci(&update.inviter_aci),
                Some(GroupUpdate::Invited { member: None }),
            ),
            Update::GroupInvitationAcceptedUpdate(update) => {
                let member = aci_string(&update.new_member_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::InviteAccepted { member }),
                )
            }
            Update::GroupInvitationDeclinedUpdate(update) => {
                let member = optional_aci(&update.invitee_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::InviteDeclined { member }),
                )
            }
            Update::GroupMemberJoinedUpdate(update) => {
                let member = aci_string(&update.new_member_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::MemberAdded { member }),
                )
            }
            Update::GroupMemberAddedUpdate(update) => (
                optional_aci(&update.updater_aci),
                aci_string(&update.new_member_aci).map(|member| GroupUpdate::MemberAdded { member }),
            ),
            Update::GroupSelfInvitationRevokedUpdate(update) => {
                (optional_aci(&update.revoker_aci), Some(GroupUpdate::InviteRevoked))
            }
            Update::GroupInvitationRevokedUpdate(update) => {
                (optional_aci(&update.updater_aci), Some(GroupUpdate::InviteRevoked))
            }
            Update::GroupJoinRequestUpdate(update) => {
                let member = aci_string(&update.requestor_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::JoinRequested { member }),
                )
            }
            Update::GroupJoinRequestApprovalUpdate(update) => (
                optional_aci(&update.updater_aci),
                aci_string(&update.requestor_aci).map(|member| {
                    if update.was_approved {
                        GroupUpdate::JoinApproved { member }
                    } else {
                        GroupUpdate::JoinDenied { member }
                    }
                }),
            ),
            Update::GroupJoinRequestCanceledUpdate(update) => {
                let member = aci_string(&update.requestor_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::JoinDenied { member }),
                )
            }
            Update::GroupSequenceOfRequestsAndCancelsUpdate(update) => {
                let member = aci_string(&update.requestor_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::JoinDenied { member }),
                )
            }
            Update::GroupMemberJoinedByLinkUpdate(update) => {
                let member = aci_string(&update.new_member_aci);
                (
                    member.clone(),
                    member.map(|member| GroupUpdate::JoinedViaLink { member }),
                )
            }
            Update::GroupExpirationTimerUpdate(update) => (
                optional_aci(&update.updater_aci),
                Some(GroupUpdate::Timer {
                    seconds: (update.expires_in_ms / 1000) as u32,
                }),
            ),
            Update::GroupTerminateChangeUpdate(update) => {
                (optional_aci(&update.updater_aci), Some(GroupUpdate::Terminated))
            }
            Update::GroupMembershipAccessLevelChangeUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupAttributesAccessLevelChangeUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupMemberLabelAccessLevelChangeUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupInviteLinkResetUpdate(update) => (optional_aci(&update.updater_aci), None),
            Update::GroupInviteLinkEnabledUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupInviteLinkAdminApprovalUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupInviteLinkDisabledUpdate(update) => {
                (optional_aci(&update.updater_aci), None)
            }
            Update::GroupV2MigrationUpdate(_)
            | Update::GroupV2MigrationSelfInvitedUpdate(_)
            | Update::GroupV2MigrationInvitedMembersUpdate(_)
            | Update::GroupV2MigrationDroppedMembersUpdate(_) => (None, None),
        };
        if actor.is_none() {
            actor = by;
        }
        updates.extend(update);
    }
    GroupChange {
        actor,
        revision: 0,
        updates,
    }
}

impl<'a> Importer<'a> {
    pub fn new(store: &'a Store, now: u64) -> Self {
        Self {
            store,
            local_aci: store.local_aci(),
            now,
            started: false,
            in_batch: 0,
            recipients: HashMap::new(),
            chats: HashMap::new(),
            activity: HashMap::new(),
            pins: Vec::new(),
            profile: None,
            counts: Counts::default(),
        }
    }

    /// The first frame, which says how to read the rest.
    pub fn info(&mut self, info: &backups::BackupInfo) -> Result<()> {
        if info.version != BACKUP_VERSION {
            return Err(ImportError::Version(info.version));
        }
        log::info!(
            "importing a backup made at {} by {}",
            info.backup_time_ms,
            info.current_app_version
        );
        Ok(())
    }

    /// Stores what a frame has. Frames we can't make sense of are skipped,
    /// like Desktop does, except for the account.
    pub fn frame(&mut self, frame: backups::Frame) -> Result<()> {
        use backups::frame::Item;
        if !self.started {
            self.store.connection().execute_batch("BEGIN")?;
            self.started = true;
        }
        match frame.item {
            Some(Item::Account(account)) => self.account(account)?,
            Some(Item::Recipient(recipient)) => self.recipient(recipient)?,
            Some(Item::Chat(chat)) => self.chat(chat)?,
            Some(Item::ChatItem(item)) => self.chat_item(item)?,
            _ => {}
        }
        self.in_batch += 1;
        if self.in_batch == BATCH {
            self.store.connection().execute_batch("COMMIT; BEGIN")?;
            self.in_batch = 0;
        }
        Ok(())
    }

    /// Ends the import: the last frames, the order of the chat list and
    /// the pinned chats.
    pub fn finish(mut self) -> Result<(Counts, Option<OwnProfile>)> {
        if self.started {
            for (id, activity) in &self.activity {
                self.store.connection().execute(
                    "UPDATE conversations SET last_activity = ?2 WHERE id = ?1",
                    params![id, *activity as i64],
                )?;
            }
            self.store.connection().execute_batch("COMMIT")?;
            self.started = false;
        }
        self.pins.sort();
        let pins: Vec<String> = self.pins.drain(..).map(|(_, id)| id).collect();
        if !pins.is_empty() {
            self.store.apply_phone_pins(&pins)?;
        }
        // Older attachments are gone from Signal's servers: they're
        // downloaded only when asked for, which tells so.
        let stale = self
            .store
            .unqueue_stale_downloads(self.now.saturating_sub(attachments::TRANSIT_MAX_AGE))?;
        log::info!("imported {:?}, {stale} attachments too old to download", self.counts);
        Ok((std::mem::take(&mut self.counts), self.profile.take()))
    }

    fn account(&mut self, account: backups::AccountData) -> Result<()> {
        if !account.username.as_deref().unwrap_or_default().is_empty() {
            self.store
                .put_item(crate::storage::USERNAME_ITEM, &account.username)?;
        }
        if let Some(settings) = &account.account_settings {
            crate::account::set_read_receipts(self.store, settings.read_receipts)?;
            crate::account::set_typing_indicators(self.store, settings.typing_indicators)?;
            self.store.put_item(
                messages::KEEP_MUTED_ARCHIVED_ITEM,
                &settings.keep_muted_chats_archived,
            )?;
            let everybody = settings.phone_number_sharing_mode()
                == backups::account_data::PhoneNumberSharingMode::Everybody;
            self.store
                .put_item(crate::storage::SHARE_PHONE_NUMBER_ITEM, &everybody)?;
            if crate::storage::can_sync_reactions(&settings.preferred_reaction_emoji) {
                self.store.put_item(
                    crate::storage::PREFERRED_REACTIONS_ITEM,
                    &settings.preferred_reaction_emoji,
                )?;
            }
        }
        self.profile = Some(OwnProfile {
            given_name: account.given_name,
            family_name: account.family_name,
            about: account.bio_text,
            about_emoji: account.bio_emoji,
        });
        Ok(())
    }

    fn recipient(&mut self, recipient: backups::Recipient) -> Result<()> {
        use backups::recipient::Destination;
        let mapped = match recipient.destination {
            Some(Destination::Contact(contact)) => self.contact(contact)?,
            Some(Destination::Group(group)) => self.group(group)?,
            Some(Destination::Self_(_)) => Some(Recipient::Person(self.local_aci.clone())),
            // Release notes, story lists and call links aren't chats here.
            _ => None,
        };
        if let Some(mapped) = mapped {
            self.recipients.insert(recipient.id, mapped);
        }
        Ok(())
    }

    /// Mirrors `#fromContact`, storing what `storage::apply_contact` does.
    fn contact(&mut self, contact: backups::Contact) -> Result<Option<Recipient>> {
        use backups::contact::{IdentityState, Visibility};
        let service_id = contact
            .aci
            .as_deref()
            .and_then(|aci| <[u8; 16]>::try_from(aci).ok())
            .map(|aci| ServiceId::from(Aci::from_uuid_bytes(aci)))
            .or_else(|| {
                contact
                    .pni
                    .as_deref()
                    .and_then(|pni| <[u8; 16]>::try_from(pni).ok())
                    .map(|pni| ServiceId::from(Pni::from_uuid_bytes(pni)))
            });
        // Someone known only by phone number can't be written to.
        let Some(service_id) = service_id else {
            self.counts.skipped += 1;
            return Ok(None);
        };
        let id = service_id.service_id_string();
        let store = self.store;
        store.ensure_conversation(&id, ConversationKind::Direct)?;
        if let Some(e164) = contact.e164 {
            store.set_conversation_e164(&id, &format!("+{e164}"))?;
        }
        store.set_username(&id, contact.username.as_deref().unwrap_or_default())?;
        if let Some(profile_key) = contact.profile_key.as_deref().filter(|key| key.len() == 32) {
            store.set_conversation_profile_key(&id, profile_key)?;
        }
        let contact_name = join_name(&contact.system_given_name, &contact.system_family_name)
            .or_else(|| join_name(&contact.system_nickname, ""));
        store.set_contact_name(&id, contact_name.as_deref())?;
        let nickname = contact.nickname.clone().unwrap_or_default();
        store.apply_phone_nickname(&id, &nickname.given, &nickname.family)?;
        store.apply_phone_note(&id, &contact.note)?;
        if let Some(profile_name) = join_name(
            contact.profile_given_name.as_deref().unwrap_or_default(),
            contact.profile_family_name.as_deref().unwrap_or_default(),
        ) {
            store.set_profile_name_if_unknown(&id, &profile_name)?;
        }
        let hidden = Visibility::try_from(contact.visibility).unwrap_or(Visibility::Visible)
            != Visibility::Visible;
        store.apply_phone_contact_state(&id, contact.profile_sharing, contact.blocked, hidden)?;
        if let Some(key) = contact
            .identity_key
            .as_deref()
            .and_then(|key| IdentityKey::decode(key).ok())
        {
            let state = match IdentityState::try_from(contact.identity_state) {
                Ok(IdentityState::Verified) => VerifiedState::Verified,
                Ok(IdentityState::Unverified) => VerifiedState::Unverified,
                _ => VerifiedState::Default,
            };
            store.apply_verified_elsewhere(&id, &key, state, false, self.now)?;
        }
        self.counts.contacts += 1;
        Ok(Some(Recipient::Person(id)))
    }

    /// Mirrors `#fromGroup`. The snapshot names the group and its members
    /// right away; the group servers fill in the rest once we connect.
    fn group(&mut self, group: backups::Group) -> Result<Option<Recipient>> {
        use backups::group::group_attribute_blob::Content;
        use backups::group::member::Role;
        let Some(secret) = crate::groups::secret_params(&group.master_key) else {
            self.counts.skipped += 1;
            return Ok(None);
        };
        let id = crate::groups::conversation_id(&secret);
        let snapshot = group.snapshot.unwrap_or_default();
        let store = self.store;
        store.ensure_group(&id, &group.master_key, snapshot.version)?;
        store.apply_phone_contact_state(&id, group.whitelisted, group.blocked, false)?;
        let text = |blob: &Option<backups::group::GroupAttributeBlob>| match blob
            .as_ref()
            .and_then(|blob| blob.content.as_ref())
        {
            Some(Content::Title(text) | Content::DescriptionText(text)) => {
                Some(text.trim().to_owned()).filter(|text| !text.is_empty())
            }
            _ => None,
        };
        if let Some(title) = text(&snapshot.title) {
            store.set_conversation_title(&id, &title)?;
        }
        let timer = match snapshot
            .disappearing_messages_timer
            .as_ref()
            .and_then(|blob| blob.content.as_ref())
        {
            Some(Content::DisappearingMessagesDuration(seconds)) => *seconds,
            _ => 0,
        };
        let members: Vec<(String, bool)> = snapshot
            .members
            .iter()
            .filter_map(|member| {
                let admin = Role::try_from(member.role) == Ok(Role::Administrator);
                Some((aci_string(&member.user_id)?, admin))
            })
            .collect();
        let connection = store.connection();
        connection.execute(
            "UPDATE groups SET description = ?2, timer = ?3, announcements_only = ?4,
                ended = ?5, is_member = NOT ?5 AND ?6
             WHERE id = ?1",
            params![
                id,
                text(&snapshot.description),
                timer,
                snapshot.announcements_only,
                snapshot.terminated,
                members.iter().any(|(member, _)| *member == self.local_aci),
            ],
        )?;
        for (member, admin) in &members {
            connection.execute(
                "INSERT OR IGNORE INTO conversations (id, kind) VALUES (?1, 0)",
                [member],
            )?;
            connection.execute(
                "INSERT OR REPLACE INTO group_members (group_id, member, admin)
                 VALUES (?1, ?2, ?3)",
                params![id, member, admin],
            )?;
        }
        self.counts.groups += 1;
        Ok(Some(Recipient::Group(id)))
    }

    /// Mirrors `#fromChat`.
    fn chat(&mut self, chat: backups::Chat) -> Result<()> {
        let Some(recipient) = self.recipients.get(&chat.recipient_id).cloned() else {
            return Ok(());
        };
        let (id, direct) = match recipient {
            Recipient::Person(id) => (id, true),
            Recipient::Group(id) => (id, false),
        };
        let store = self.store;
        store.apply_phone_archived(&id, chat.archived)?;
        store.apply_phone_marked_unread(&id, chat.marked_unread)?;
        let muted_until = chat.mute_until_ms.unwrap_or_default().min(MUTED_FOREVER);
        store.apply_phone_muted_until(&id, muted_until)?;
        if direct {
            let seconds = chat.expiration_timer_ms.unwrap_or_default() / 1000;
            store.sync_timer(&id, seconds as u32, chat.expire_timer_version.max(1))?;
        }
        if let Some(order) = chat.pinned_order.filter(|order| *order > 0) {
            self.pins.push((order, id.clone()));
        }
        self.chats.insert(chat.id, id);
        self.counts.chats += 1;
        Ok(())
    }

    fn person(&self, recipient_id: u64) -> Option<String> {
        match self.recipients.get(&recipient_id)? {
            Recipient::Person(id) => Some(id.clone()),
            Recipient::Group(_) => None,
        }
    }

    /// Our message's status as a whole, and each recipient's receipt:
    /// the best any of them got to, like the ticks Desktop shows.
    fn outgoing_status(
        &self,
        details: &backups::chat_item::OutgoingMessageDetails,
    ) -> (MessageStatus, Vec<SentReceipt>) {
        use backups::send_status::DeliveryStatus;
        let mut status = None;
        let mut failed = false;
        let mut receipts = Vec::new();
        for send in &details.send_status {
            let at = send.timestamp;
            let reached = match &send.delivery_status {
                Some(DeliveryStatus::Sent(_)) => Some(MessageStatus::Sent),
                Some(DeliveryStatus::Delivered(_)) => Some(MessageStatus::Delivered),
                Some(DeliveryStatus::Read(_) | DeliveryStatus::Viewed(_)) => {
                    Some(MessageStatus::Read)
                }
                Some(DeliveryStatus::Failed(_)) | Some(DeliveryStatus::Pending(_)) | None => {
                    failed = true;
                    None
                }
                Some(DeliveryStatus::Skipped(_)) => None,
            };
            let Some(reached) = reached else {
                continue;
            };
            status = status.max(Some(reached));
            if let Some(recipient) = self.person(send.recipient_id)
                && reached >= MessageStatus::Delivered
            {
                receipts.push(SentReceipt {
                    recipient,
                    at,
                    read: reached == MessageStatus::Read,
                });
            }
        }
        let status = match status {
            Some(status) => status,
            None if failed => MessageStatus::Failed,
            // Note to Self has no one to send to.
            None => MessageStatus::Sent,
        };
        (status, receipts)
    }

    /// Mirrors `#fromChatItem`.
    fn chat_item(&mut self, item: backups::ChatItem) -> Result<()> {
        use backups::chat_item::{DirectionalDetails, Item};
        let conversation_id = self.chats.get(&item.chat_id).cloned();
        let author = self.person(item.author_id);
        let (Some(conversation_id), Some(author), Some(direction), Some(content)) = (
            conversation_id,
            author,
            item.directional_details.as_ref(),
            item.item.as_ref(),
        ) else {
            self.counts.skipped += 1;
            return Ok(());
        };
        if item.sms {
            self.counts.skipped += 1;
            return Ok(());
        }
        let expire_timer = (item.expires_in_ms.unwrap_or_default() / 1000) as u32;
        let expires_at = match (item.expire_start_date, item.expires_in_ms) {
            (Some(start), Some(duration)) if duration > 0 => Some(start + duration),
            _ => None,
        };
        if expires_at.is_some_and(|at| at <= self.now) {
            return Ok(());
        }
        let mut receipts = Vec::new();
        let (outgoing, status, read, received_at) = match direction {
            DirectionalDetails::Outgoing(details) => {
                let (status, mut sent) = self.outgoing_status(details);
                receipts.append(&mut sent);
                let received = Some(details.date_received).filter(|at| *at > 0);
                (true, status, true, received.unwrap_or(item.date_sent))
            }
            DirectionalDetails::Incoming(details) => {
                let received = Some(details.date_received).filter(|at| *at > 0);
                (
                    false,
                    MessageStatus::Delivered,
                    details.read,
                    received.unwrap_or(self.now),
                )
            }
            DirectionalDetails::Directionless(_) => (
                author == self.local_aci,
                MessageStatus::Delivered,
                true,
                item.date_sent,
            ),
        };
        let mut body = String::new();
        let mut ranges = Vec::new();
        let mut attachments = Vec::new();
        let mut quote = None;
        let mut preview = None;
        let mut reactions: &[backups::Reaction] = &[];
        let mut deleted = false;
        let mut notice = None;
        let mut poll = None;
        let mut shared_contact = None;
        let mut view_once = false;
        let mut deleted_by = None;
        match content {
            Item::StandardMessage(message) => {
                if let Some(text) = &message.text {
                    body.clone_from(&text.body);
                    ranges = body_ranges(text, message.long_text.is_some());
                }
                attachments = message.attachments.iter().filter_map(message_attachment).collect();
                attachments.extend(message.long_text.as_ref().map(long_text));
                quote = message.quote.as_ref().and_then(|quote| self.quote(quote));
                preview = link_previews::received(
                    &body,
                    message.link_preview.iter().map(|preview| {
                        (
                            preview.url.clone(),
                            NewLinkPreview {
                                url: String::new(),
                                title: preview.title.clone(),
                                description: preview.description.clone(),
                                date: preview.date,
                                image: preview
                                    .image
                                    .as_ref()
                                    .map(|image| attachment(image, 0, false)),
                            },
                        )
                    }),
                );
                reactions = &message.reactions;
            }
            Item::StickerMessage(message) => {
                let Some(data) = message.sticker.as_ref().and_then(|sticker| sticker.data.as_ref())
                else {
                    self.counts.skipped += 1;
                    return Ok(());
                };
                attachments.push(attachment(data, 0, true));
                reactions = &message.reactions;
            }
            Item::DirectStoryReplyMessage(message) => {
                use backups::direct_story_reply_message::Reply;
                let Some(Reply::TextReply(reply)) = &message.reply else {
                    self.counts.skipped += 1;
                    return Ok(());
                };
                if let Some(text) = &reply.text {
                    body.clone_from(&text.body);
                    ranges = body_ranges(text, reply.long_text.is_some());
                }
                attachments.extend(reply.long_text.as_ref().map(long_text));
                reactions = &message.reactions;
            }
            Item::ContactMessage(message) => {
                let Some(contact) = &message.contact else {
                    self.counts.skipped += 1;
                    return Ok(());
                };
                let shared = SharedContact::from_backup(contact);
                body.clone_from(&shared.name);
                let avatar = contact
                    .avatar
                    .as_ref()
                    .map(|avatar| attachment(avatar, 0, false))
                    .and_then(link_previews::preview_image);
                shared_contact = Some((shared, avatar));
                reactions = &message.reactions;
            }
            Item::Poll(backup_poll) => {
                let new = crate::polls::NewPoll {
                    question: backup_poll.question.clone(),
                    options: backup_poll
                        .options
                        .iter()
                        .map(|option| option.option.clone())
                        .collect(),
                    allow_multiple: backup_poll.allow_multiple,
                };
                if crate::polls::NewPoll::from_proto(&new.to_proto()).is_some() {
                    body.clone_from(&new.question);
                    poll = Some((new, backup_poll));
                } else {
                    notice = Some(unsupported::poll_notice(
                        &backup_poll.question,
                        backup_poll.options.iter().map(|option| option.option.as_str()),
                    ));
                }
                reactions = &backup_poll.reactions;
            }
            Item::PaymentNotification(payment) => {
                notice = Some(unsupported::payment(payment.note.as_deref()));
            }
            Item::GiftBadge(_) => notice = Some(unsupported::donation(outgoing)),
            Item::ViewOnceMessage(message) => {
                // Signal-Desktop's `#fromViewOnceMessage`: without its
                // attachment it's erased, and viewed if it was read.
                view_once = true;
                if !outgoing {
                    attachments.extend(message.attachment.as_ref().and_then(message_attachment));
                }
                for attachment in &mut attachments {
                    if attachment.state == AttachmentState::Pending {
                        attachment.state = AttachmentState::Queued;
                    }
                }
                reactions = &message.reactions;
            }
            Item::RemoteDeletedMessage(_) => deleted = true,
            Item::AdminDeletedMessage(message) => {
                deleted = true;
                deleted_by = self.person(message.admin_id);
            }
            Item::UpdateMessage(backups::ChatUpdateMessage {
                update: Some(backups::chat_update_message::Update::IndividualCall(call)),
            }) => {
                return self.individual_call(&conversation_id, call);
            }
            Item::UpdateMessage(update) => {
                return self.notice(&conversation_id, &author, item.date_sent, update);
            }
        }
        let unsupported = notice.is_some();
        if let Some(notice) = notice {
            body = notice.body;
            ranges = notice.ranges;
        }
        if body.is_empty() && attachments.is_empty() && !deleted && !view_once {
            self.counts.skipped += 1;
            return Ok(());
        }
        // An edited message is known by when it was first sent.
        let sent_at = item
            .revisions
            .first()
            .map_or(item.date_sent, |original| original.date_sent);
        // Before storing: an import that runs again after an interruption
        // finds the messages it stored already, and the chat's place in
        // the list has to count them too.
        self.touch(&conversation_id, sent_at);
        let message = NewMessage {
            conversation_id: &conversation_id,
            author: &author,
            author_device: 0,
            sent_at,
            received_at,
            outgoing,
            body: &body,
            status,
            attachments: &attachments,
            quote: quote.as_ref(),
            expire_timer,
            expires_at,
            body_ranges: &ranges,
            link_preview: preview.as_ref(),
        };
        let id = {
            let connection = self.store.connection();
            let Some(id) = messages::insert_message_row(&connection, &message, read, None)? else {
                return Ok(());
            };
            if !item.revisions.is_empty() {
                connection.execute(
                    "UPDATE messages SET edited_at = ?2, edit_count = ?3 WHERE id = ?1",
                    params![id, item.date_sent as i64, item.revisions.len() as i64],
                )?;
            }
            if unsupported {
                connection.execute("UPDATE messages SET unsupported = 1 WHERE id = ?1", [id])?;
            }
            for receipt in &receipts {
                connection.execute(
                    "INSERT OR REPLACE INTO receipts (message_id, recipient, delivered_at, read_at)
                     VALUES (?1, ?2, ?3, CASE WHEN ?4 THEN ?3 END)",
                    params![id, receipt.recipient, receipt.at as i64, receipt.read],
                )?;
            }
            id
        };
        if deleted {
            match &deleted_by {
                Some(admin) => self.store.mark_deleted_by(id, admin)?,
                None => self.store.mark_deleted(id)?,
            }
        } else if let Some(pin) = &item.pin_details {
            // Signal-Desktop's import of pinDetails.
            use backups::chat_item::pin_details::PinExpiry;
            let expires_at = match pin.pin_expiry {
                Some(PinExpiry::PinExpiresAtTimestamp(at)) => Some(at),
                _ => None,
            };
            self.store
                .pin_message(id, &conversation_id, pin.pinned_at_timestamp, expires_at)?;
        }
        if let Some((new, backup_poll)) = poll {
            self.poll(id, &new, backup_poll, item.date_sent)?;
        }
        if let Some((contact, avatar)) = shared_contact {
            self.store.insert_shared_contact(id, &contact, avatar.as_ref())?;
        }
        if view_once {
            self.store.mark_view_once(id)?;
            if attachments.is_empty() && !outgoing && read {
                self.store.mark_viewed(id)?;
            }
        }
        if !deleted {
            for revision in &item.revisions {
                if let Some(Item::StandardMessage(message)) = &revision.item
                    && let Some(text) = &message.text
                {
                    let ranges = body_ranges(text, message.long_text.is_some());
                    self.store
                        .insert_revision(id, revision.date_sent, &text.body, &ranges)?;
                }
            }
        }
        let mut reactions = reactions.to_vec();
        reactions.sort_by_key(|reaction| reaction.sort_order);
        for reaction in reactions {
            if let Some(reactor) = self.person(reaction.author_id) {
                self.store
                    .set_reaction(id, &reactor, Some(&reaction.emoji), reaction.sent_timestamp)?;
            }
        }
        self.counts.messages += 1;
        Ok(())
    }

    /// A poll with who voted for what, as `#fromPoll` reads it: the
    /// backup lists voters by option, each with how often they voted.
    fn poll(
        &self,
        message_id: i64,
        new: &crate::polls::NewPoll,
        poll: &backups::Poll,
        date: u64,
    ) -> Result<()> {
        self.store.insert_poll(message_id, new)?;
        let mut votes = std::collections::BTreeMap::<String, (Vec<u32>, u32)>::new();
        for (index, option) in poll.options.iter().enumerate() {
            for vote in &option.votes {
                let Some(voter) = self.person(vote.voter_id) else {
                    continue;
                };
                let entry = votes.entry(voter).or_default();
                entry.0.push(index as u32);
                entry.1 = entry.1.max(vote.vote_count);
            }
        }
        for (voter, (options, count)) in &votes {
            self.store.apply_vote(
                message_id,
                &crate::polls::NewVote {
                    voter,
                    options,
                    count: *count,
                    timestamp: date,
                    from_sync: false,
                },
            )?;
        }
        if poll.has_ended {
            self.store.end_poll(message_id)?;
        }
        Ok(())
    }

    /// Mirrors `#fromQuote`.
    fn quote(&self, quote: &backups::Quote) -> Option<NewQuote> {
        let author = self.person(quote.author_id)?;
        let first = quote.attachments.first();
        let (text, ranges) = quote
            .text
            .as_ref()
            .map(|text| (text.body.clone(), body_ranges(text, false)))
            .unwrap_or_default();
        Some(NewQuote {
            sent_at: quote.target_sent_timestamp.unwrap_or_default(),
            author,
            text,
            ranges,
            content_type: first
                .and_then(|attachment| attachment.content_type.clone())
                .filter(|content_type| !content_type.is_empty()),
            file_name: first
                .and_then(|attachment| attachment.file_name.clone())
                .filter(|file_name| !file_name.is_empty()),
        })
    }

    /// A 1:1 call, for the call history; mirrors Signal-Desktop's import of
    /// `individualCall`.
    fn individual_call(&mut self, conversation_id: &str, call: &backups::IndividualCall) -> Result<()> {
        use backups::individual_call::{Direction, State, Type};
        use crate::call_history::{self, CallStatus};
        if call.started_call_timestamp == 0 {
            self.counts.skipped += 1;
            return Ok(());
        }
        let direction = match Direction::try_from(call.direction) {
            Ok(Direction::Outgoing) => call_history::Direction::Outgoing,
            _ => call_history::Direction::Incoming,
        };
        let status = match State::try_from(call.state) {
            Ok(State::NotAccepted) => CallStatus::Declined,
            Ok(State::Missed | State::MissedNotificationProfile) => CallStatus::Missed,
            _ => CallStatus::Accepted,
        };
        let details = call_history::CallEventDetails {
            // Calls without an id get one, as Signal-Desktop's do.
            call_id: call.call_id.filter(|id| *id != 0).unwrap_or_else(rand::random) as i64,
            peer_id: conversation_id.to_owned(),
            ringer: Some(match direction {
                call_history::Direction::Outgoing => self.local_aci.clone(),
                call_history::Direction::Incoming => conversation_id.to_owned(),
            }),
            mode: call_history::CallMode::Direct,
            kind: if Type::try_from(call.r#type) == Ok(Type::VideoCall) {
                call_history::CallType::Video
            } else {
                call_history::CallType::Audio
            },
            direction,
            timestamp: call.started_call_timestamp,
            event: call_history::CallEvent::Started,
            duration: None,
        };
        self.touch(conversation_id, call.started_call_timestamp);
        if self.store.import_call(&details, status, call.read)? {
            self.counts.messages += 1;
        }
        Ok(())
    }

    /// The notices we show: group changes, timer changes and safety
    /// number changes. Mirrors `#fromChatItemUpdateMessage`; like
    /// `#shouldChatItemAffectChatListPresence`, safety number notices
    /// don't bring a chat to the list.
    fn notice(
        &mut self,
        conversation_id: &str,
        author: &str,
        sent_at: u64,
        update: &backups::ChatUpdateMessage,
    ) -> Result<()> {
        use backups::chat_update_message::Update;
        use backups::simple_chat_update::Type;
        let (change, activity) = match &update.update {
            Some(Update::GroupChange(change)) => {
                let change = group_change(&self.local_aci, change);
                let left_only = !change.updates.is_empty()
                    && change.updates.iter().all(|update| {
                        matches!(update, GroupUpdate::MemberRemoved { member }
                            if change.actor.as_deref() == Some(member))
                    });
                (change, !left_only)
            }
            Some(Update::ExpirationTimerChange(timer)) => (
                GroupChange {
                    actor: Some(author.to_owned()),
                    revision: 0,
                    updates: vec![GroupUpdate::Timer {
                        seconds: (timer.expires_in_ms / 1000) as u32,
                    }],
                },
                true,
            ),
            Some(Update::SimpleUpdate(simple)) => {
                let update = match Type::try_from(simple.r#type) {
                    Ok(Type::IdentityUpdate) => GroupUpdate::SafetyNumberChanged {
                        member: author.to_owned(),
                    },
                    Ok(Type::IdentityVerified | Type::IdentityDefault) => GroupUpdate::Verified {
                        member: author.to_owned(),
                        verified: Type::try_from(simple.r#type) == Ok(Type::IdentityVerified),
                        elsewhere: false,
                    },
                    Ok(Type::BadDecrypt) => GroupUpdate::DeliveryIssue {
                        member: author.to_owned(),
                    },
                    Ok(Type::ChatSessionRefresh) => GroupUpdate::SessionRefreshed,
                    _ => {
                        self.counts.skipped += 1;
                        return Ok(());
                    }
                };
                (
                    GroupChange {
                        actor: None,
                        revision: 0,
                        updates: vec![update],
                    },
                    false,
                )
            }
            Some(Update::PinMessage(pin)) => {
                let Some(target_author) = self.person(pin.author_id) else {
                    self.counts.skipped += 1;
                    return Ok(());
                };
                (
                    GroupChange {
                        actor: Some(author.to_owned()),
                        revision: 0,
                        updates: vec![GroupUpdate::Pinned {
                            target_author,
                            target_sent_at: pin.target_sent_timestamp,
                        }],
                    },
                    true,
                )
            }
            _ => {
                self.counts.skipped += 1;
                return Ok(());
            }
        };
        if activity {
            self.touch(conversation_id, sent_at);
        } else {
            self.activity.entry(conversation_id.to_owned()).or_default();
        }
        let stored =
            self.store
                .insert_group_change(conversation_id, author, 0, sent_at, sent_at, &change)?;
        if stored.is_some() {
            self.counts.messages += 1;
        }
        Ok(())
    }

    fn touch(&mut self, conversation_id: &str, at: u64) {
        let activity = self.activity.entry(conversation_id.to_owned()).or_default();
        *activity = (*activity).max(at);
    }
}

impl Drop for Importer<'_> {
    fn drop(&mut self) {
        if self.started {
            let _ = self.store.connection().execute_batch("ROLLBACK");
        }
    }
}

/// A small history: us, Alice and a group, with messages of the kinds we
/// show and some we don't. For tests, and the dev seed's transfer.
#[cfg(any(test, feature = "dev"))]
pub(crate) mod sample {
    use super::*;
    use backups::chat_item::{DirectionalDetails, Item};
    use backups::frame::Item as FrameItem;
    use backups::recipient::Destination;
    use sha2::Digest as _;

    pub const ALICE: [u8; 16] = [0xA1; 16];

    fn frame(item: FrameItem) -> backups::Frame {
        backups::Frame { item: Some(item) }
    }

    fn recipient(id: u64, destination: Destination) -> backups::Frame {
        frame(FrameItem::Recipient(backups::Recipient {
            id,
            destination: Some(destination),
        }))
    }

    fn chat(id: u64, recipient_id: u64) -> backups::Chat {
        backups::Chat {
            id,
            recipient_id,
            ..Default::default()
        }
    }

    fn text(body: &str) -> backups::StandardMessage {
        backups::StandardMessage {
            text: Some(backups::Text {
                body: body.into(),
                body_ranges: Vec::new(),
            }),
            ..Default::default()
        }
    }

    fn incoming(chat_id: u64, author_id: u64, sent: u64, read: bool, item: Item) -> backups::Frame {
        frame(FrameItem::ChatItem(backups::ChatItem {
            chat_id,
            author_id,
            date_sent: sent,
            directional_details: Some(DirectionalDetails::Incoming(
                backups::chat_item::IncomingMessageDetails {
                    date_received: sent + 1,
                    read,
                    ..Default::default()
                },
            )),
            item: Some(item),
            ..Default::default()
        }))
    }

    pub fn frames(now: u64) -> Vec<backups::Frame> {
        use backups::send_status::DeliveryStatus;
        let mut bold = text("hello there");
        bold.text.as_mut().unwrap().body_ranges.push(backups::BodyRange {
            start: 0,
            length: 5,
            associated_value: Some(backups::body_range::AssociatedValue::Style(
                backups::body_range::Style::Bold.into(),
            )),
        });
        bold.reactions.push(backups::Reaction {
            emoji: "👍".into(),
            author_id: 1,
            sent_timestamp: now - 9_000,
            sort_order: 1,
        });
        let photo = b"not really a photo";
        let mut reply = text("look");
        reply.quote = Some(backups::Quote {
            target_sent_timestamp: Some(now - 10_000),
            author_id: 2,
            text: Some(backups::Text {
                body: "hello there".into(),
                body_ranges: Vec::new(),
            }),
            ..Default::default()
        });
        reply.attachments.push(backups::MessageAttachment {
            pointer: Some(backups::FilePointer {
                content_type: Some("image/jpeg".into()),
                width: Some(640),
                height: Some(480),
                locator_info: Some(backups::file_pointer::LocatorInfo {
                    key: vec![3; 64],
                    size: photo.len() as u32,
                    transit_cdn_key: Some("abc".into()),
                    transit_cdn_number: Some(3),
                    integrity_check: Some(
                        backups::file_pointer::locator_info::IntegrityCheck::PlaintextHash(
                            sha2::Sha256::digest(photo).to_vec(),
                        ),
                    ),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            client_uuid: Some(vec![5; 16]),
            ..Default::default()
        });
        // Its full text, which its formatting reaches into.
        reply.long_text = Some(backups::FilePointer {
            locator_info: Some(backups::file_pointer::LocatorInfo {
                key: vec![4; 64],
                size: 5_000,
                transit_cdn_key: Some("def".into()),
                transit_cdn_number: Some(3),
                integrity_check: Some(
                    backups::file_pointer::locator_info::IntegrityCheck::PlaintextHash(vec![5; 32]),
                ),
                ..Default::default()
            }),
            ..Default::default()
        });
        reply.text.as_mut().unwrap().body_ranges.push(backups::BodyRange {
            start: 8,
            length: 4,
            associated_value: Some(backups::body_range::AssociatedValue::Style(
                backups::body_range::Style::Italic.into(),
            )),
        });
        let mut edited = backups::ChatItem {
            chat_id: 10,
            author_id: 2,
            date_sent: now - 6_000,
            directional_details: Some(DirectionalDetails::Incoming(
                backups::chat_item::IncomingMessageDetails {
                    read: true,
                    ..Default::default()
                },
            )),
            item: Some(Item::StandardMessage(text("fixed"))),
            ..Default::default()
        };
        edited.revisions.push(backups::ChatItem {
            date_sent: now - 7_000,
            item: Some(Item::StandardMessage(text("fxed"))),
            ..edited.clone()
        });
        let mut group_master_key = [0u8; 32];
        group_master_key[0] = 9;
        vec![
            frame(FrameItem::Account(backups::AccountData {
                given_name: "Sam".into(),
                bio_text: "Climbing".into(),
                account_settings: Some(backups::account_data::AccountSettings {
                    read_receipts: true,
                    preferred_reaction_emoji: vec!["🧗".into()],
                    ..Default::default()
                }),
                ..Default::default()
            })),
            recipient(1, Destination::Self_(Default::default())),
            recipient(
                2,
                Destination::Contact(backups::Contact {
                    aci: Some(ALICE.to_vec()),
                    e164: Some(15550001111),
                    profile_key: Some(vec![5; 32]),
                    profile_given_name: Some("Ali".into()),
                    system_given_name: "Alice".into(),
                    system_family_name: "Liddell".into(),
                    profile_sharing: true,
                    ..Default::default()
                }),
            ),
            recipient(
                3,
                Destination::Group(backups::Group {
                    master_key: group_master_key.to_vec(),
                    whitelisted: true,
                    snapshot: Some(backups::group::GroupSnapshot {
                        title: Some(backups::group::GroupAttributeBlob {
                            content: Some(backups::group::group_attribute_blob::Content::Title(
                                "Climbing".into(),
                            )),
                        }),
                        version: 4,
                        members: vec![backups::group::Member {
                            user_id: ALICE.to_vec(),
                            role: backups::group::member::Role::Administrator.into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            ),
            recipient(
                4,
                Destination::Contact(backups::Contact {
                    e164: Some(15550002222),
                    ..Default::default()
                }),
            ),
            frame(FrameItem::Chat(backups::Chat {
                pinned_order: Some(1),
                mute_until_ms: Some(u64::MAX),
                ..chat(10, 2)
            })),
            frame(FrameItem::Chat(backups::Chat {
                archived: true,
                ..chat(11, 3)
            })),
            frame(FrameItem::Chat(chat(12, 4))),
            incoming(10, 2, now - 10_000, true, Item::StandardMessage(bold)),
            frame(FrameItem::ChatItem(backups::ChatItem {
                chat_id: 10,
                author_id: 1,
                date_sent: now - 8_000,
                directional_details: Some(DirectionalDetails::Outgoing(
                    backups::chat_item::OutgoingMessageDetails {
                        send_status: vec![backups::SendStatus {
                            recipient_id: 2,
                            timestamp: now - 7_500,
                            delivery_status: Some(DeliveryStatus::Read(Default::default())),
                        }],
                        date_received: now - 8_000,
                    },
                )),
                item: Some(Item::StandardMessage(reply)),
                ..Default::default()
            })),
            frame(FrameItem::ChatItem(edited)),
            incoming(10, 2, now - 5_000, true, Item::RemoteDeletedMessage(Default::default())),
            incoming(
                10,
                2,
                now - 4_500,
                true,
                Item::UpdateMessage(backups::ChatUpdateMessage {
                    update: Some(backups::chat_update_message::Update::IndividualCall(
                        backups::IndividualCall {
                            call_id: Some(77),
                            r#type: backups::individual_call::Type::VideoCall.into(),
                            direction: backups::individual_call::Direction::Incoming.into(),
                            state: backups::individual_call::State::Missed.into(),
                            started_call_timestamp: now - 4_500,
                            read: true,
                        },
                    )),
                }),
            ),
            incoming(
                10,
                2,
                now - 4_000,
                false,
                // Alice voted for Sushi, then Pizza; we voted for Sushi.
                Item::Poll(backups::Poll {
                    question: "Lunch?".into(),
                    options: vec![
                        backups::poll::PollOption {
                            option: "Pizza".into(),
                            votes: vec![backups::poll::poll_option::PollVote {
                                voter_id: 2,
                                vote_count: 2,
                            }],
                        },
                        backups::poll::PollOption {
                            option: "Sushi".into(),
                            votes: vec![backups::poll::poll_option::PollVote {
                                voter_id: 1,
                                vote_count: 1,
                            }],
                        },
                    ],
                    has_ended: true,
                    ..Default::default()
                }),
            ),
            frame(FrameItem::ChatItem(backups::ChatItem {
                chat_id: 11,
                author_id: 2,
                date_sent: now - 3_000,
                directional_details: Some(DirectionalDetails::Directionless(Default::default())),
                item: Some(Item::UpdateMessage(backups::ChatUpdateMessage {
                    update: Some(backups::chat_update_message::Update::GroupChange(
                        backups::GroupChangeChatUpdate {
                            updates: vec![backups::group_change_chat_update::Update {
                                update: Some(
                                    backups::group_change_chat_update::update::Update::GroupNameUpdate(
                                        backups::GroupNameUpdate {
                                            updater_aci: Some(ALICE.to_vec()),
                                            new_group_name: Some("Climbing".into()),
                                        },
                                    ),
                                ),
                            }],
                        },
                    )),
                })),
                ..Default::default()
            })),
            incoming(11, 2, now - 2_000, false, Item::StandardMessage(text("in the group"))),
            frame(FrameItem::ChatItem(backups::ChatItem {
                expires_in_ms: Some(1000),
                expire_start_date: Some(now - 60_000),
                ..match incoming(10, 2, now - 61_000, true, Item::StandardMessage(text("gone"))).item {
                    Some(FrameItem::ChatItem(item)) => item,
                    _ => unreachable!(),
                }
            })),
            incoming(12, 4, now - 1_000, false, Item::StandardMessage(text("by number"))),
        ]
    }

}

#[cfg(test)]
pub(crate) mod tests {
    use super::sample::ALICE;
    use super::*;

    pub const NOW: u64 = 1_800_000_000_000;

    pub fn sample() -> Vec<backups::Frame> {
        super::sample::frames(NOW)
    }

    pub fn import(store: &Store, frames: Vec<backups::Frame>) -> (Counts, Option<OwnProfile>) {
        let mut importer = Importer::new(store, NOW);
        importer
            .info(&backups::BackupInfo {
                version: 1,
                ..Default::default()
            })
            .unwrap();
        for frame in frames {
            importer.frame(frame).unwrap();
        }
        importer.finish().unwrap()
    }

    pub fn store() -> (Store, String) {
        let store = Store::open_in_memory().unwrap();
        let us = Aci::from_uuid_bytes([0xEE; 16]).service_id_string();
        store.set_local_aci(&us);
        (store, us)
    }

    #[test]
    fn history_comes_in() {
        let (store, us) = store();
        let (counts, profile) = import(&store, sample());
        assert_eq!(counts.contacts, 1);
        assert_eq!(counts.groups, 1);
        // The chat with someone known by number and its message.
        assert_eq!(counts.skipped, 2);
        assert_eq!(profile.unwrap().given_name, "Sam");
        assert!(crate::account::read_receipts(&store, &crate::account::tests::sample(
            &libsignal_protocol::IdentityKeyPair::generate(&mut rand::rng())
        )));

        let alice = Aci::from_uuid_bytes(ALICE).service_id_string();
        let chat = store.conversation(&alice).unwrap().unwrap();
        assert_eq!(chat.title, "Alice Liddell");
        assert_eq!(chat.phone.as_deref(), Some("+15550001111"));
        assert_eq!(chat.pinned, 1);
        assert!(chat.muted);
        assert_eq!(chat.unread, 1);
        assert_eq!(chat.last_activity, NOW - 4_000);

        let messages = store.messages(&alice, None, 50).unwrap();
        let bodies: Vec<&str> = messages.iter().map(|message| message.body.as_str()).collect();
        assert_eq!(
            bodies,
            [
                "hello there",
                "look",
                "fixed",
                "",
                "Missed video call",
                "Lunch?",
            ]
        );
        let poll = messages[5].poll.as_ref().unwrap();
        assert_eq!(poll.options, ["Pizza", "Sushi"]);
        assert!(poll.ended && !messages[5].unsupported);
        let mut votes: Vec<(&str, &[u32])> = poll
            .votes
            .iter()
            .map(|vote| (vote.voter.as_str(), vote.options.as_slice()))
            .collect();
        votes.sort();
        let mut expected = [(alice.as_str(), &[0][..]), (us.as_str(), &[1][..])];
        expected.sort();
        assert_eq!(votes, expected);
        let history: Vec<String> = store
            .edit_history(messages[2].id)
            .unwrap()
            .into_iter()
            .map(|revision| revision.body)
            .collect();
        assert_eq!(history, ["fixed", "fxed"]);
        let first = &messages[0];
        assert_eq!(first.body_ranges[0].style, Some(TextStyle::Bold));
        assert_eq!(first.reactions[0].emoji, "👍");
        assert!(first.reactions[0].chosen);
        let reply = &messages[1];
        assert!(reply.outgoing);
        assert_eq!(reply.author, us);
        assert_eq!(reply.status, MessageStatus::Read);
        assert_eq!(reply.quote.as_ref().unwrap().message_id, Some(first.id));
        let photo = &reply.attachments[0];
        assert_eq!((photo.kind, photo.width, photo.state), (AttachmentKind::Image, 640, AttachmentState::Queued));
        let download = store.attachment_download(photo.id).unwrap().unwrap();
        assert_eq!(download.plaintext_hash.map(|hash| hash.len()), Some(32));
        let pointer = proto::AttachmentPointer::decode(download.pointer.as_slice()).unwrap();
        assert_eq!(pointer.cdn_number, Some(3));
        assert_eq!(pointer.client_uuid, Some(vec![5; 16]));
        assert_eq!(store.receipts(reply.id).unwrap()[0].recipient, alice);
        // The full text waits out of the files; once it's here it's the
        // body, with the formatting that reaches into it.
        assert_eq!(reply.attachments.len(), 1);
        assert!(reply.body_ranges.is_empty());
        let long_text = store
            .connection()
            .query_row(
                "SELECT id FROM attachments WHERE message_id = ?1 AND position = -2",
                [reply.id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert!(store.attachments_to_download().unwrap().contains(&long_text));
        let download = store.attachment_download(long_text).unwrap().unwrap();
        assert_eq!(download.content_type, long_text::CONTENT_TYPE);
        store.apply_long_text(long_text, "look at this".as_bytes()).unwrap();
        let full = store.message(reply.id).unwrap().unwrap();
        assert_eq!(full.body, "look at this");
        assert_eq!(full.body_ranges[0].style, Some(TextStyle::Italic));
        let edited = &messages[2];
        assert!(edited.edited);
        assert_eq!(edited.sent_at, NOW - 7_000);
        assert!(messages[3].deleted);
        let call = messages[4].call.as_ref().unwrap();
        assert_eq!((call.call_id, call.status), (77, crate::call_history::CallStatus::Missed));

        let group = store
            .conversations()
            .unwrap()
            .into_iter()
            .find(|conversation| conversation.kind == ConversationKind::Group)
            .unwrap();
        assert_eq!(group.title, "Climbing");
        assert!(group.archived);
        assert_eq!(group.unread, 1);
        let notices = store.messages(&group.id, None, 50).unwrap();
        assert!(notices[0].service);
        assert_eq!(notices[0].body, "Alice Liddell changed the group name to \u{201C}Climbing\u{201D}.");
        assert_eq!(store.groups_to_fetch(true).unwrap().len(), 1);

        let role = group.group.unwrap();
        assert!(!role.ended && group.left, "we aren't among its members");

        // Importing again changes nothing.
        let (again, _) = import(&store, sample());
        assert_eq!((counts.messages, again.messages), (8, 0));
        assert_eq!(store.messages(&alice, None, 50).unwrap().len(), 6);
    }

    #[test]
    fn groups_that_ended_come_in_as_such() {
        use backups::frame::Item as FrameItem;
        use backups::recipient::Destination;
        let (store, us) = store();
        let us = Aci::parse_from_service_id_string(&us).unwrap();
        let mut frames = sample();
        for frame in &mut frames {
            if let Some(FrameItem::Recipient(recipient)) = &mut frame.item
                && let Some(Destination::Group(group)) = &mut recipient.destination
                && let Some(snapshot) = &mut group.snapshot
            {
                snapshot.terminated = true;
                snapshot.members.push(backups::group::Member {
                    user_id: us.service_id_binary(),
                    ..Default::default()
                });
            }
        }
        import(&store, frames);
        let chats = store.conversations().unwrap();
        let group = chats.iter().find(|chat| chat.kind == ConversationKind::Group).unwrap();
        assert!(group.group.as_ref().unwrap().ended && group.left);
        assert_eq!(group.members, 2);
    }
}
