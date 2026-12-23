//! Contacts and groups from the storage service, where the phone keeps
//! them encrypted with a key derived from the account's master key.
//! Read-only: we never write records back. Mirrors the read half of
//! Signal-Desktop's `ts/services/storage.preload.ts`: a record that changes
//! gets a new id, so of a new manifest we fetch those we haven't read yet.

use std::collections::HashSet;
use std::str::FromStr as _;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use hkdf::Hkdf;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use libsignal_account_keys::{AccountEntropyPool, SvrKey};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::{Aci, ServiceId};
use libsignal_net::chat::Request;
use libsignal_protocol::IdentityKey;
use prost::Message as _;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::account::Account;
use crate::crypto::hmac_sha256;
use crate::https;
use crate::messages::{ConversationKind, KEEP_MUTED_ARCHIVED_ITEM, now_millis};
use crate::proto::{self, manifest_record, storage_record};
use crate::safety::VerifiedState;
use crate::store::{Store, StoreError};

/// How far we read what's there, as `Progress`.
const PROGRESS_ITEM: &str = "storage_progress";
/// What we kept before, when each new manifest had us read everything.
const OLD_VERSION_ITEM: &str = "storage_manifest_version";
const OLD_RECORDS_ITEM: &str = "storage_records_version";
/// What we take from records: when this grows, everything is read again
/// once. 1: contacts, groups and the read receipt setting. 2: mutes.
/// 3: verified safety numbers. 4: archived chats. 5: who is a contact.
/// 6: our username and who sees our phone number. 7: preferred reactions.
/// 8: pinned chats and chats marked unread. 9: nicknames and notes.
/// 10: call links. 11: groups accepted or blocked on the phone, and
/// the typing indicator setting. 12: profile names again, which failed
/// profile fetches cleared. 13: people's usernames. 14: our profile key.
/// 15: link previews, the default timer and what notifies us.
const RECORDS_VERSION: u32 = 15;
/// The chats the phone last said are pinned, as conversation ids.
pub const PHONE_PINS_ITEM: &str = "phone_pinned_chats";
/// Our username, from the account record.
pub const USERNAME_ITEM: &str = "username";
/// The reactions picked on the phone for the quick reactions, as stored.
pub const PREFERRED_REACTIONS_ITEM: &str = "preferred_reactions";
/// Limits for what is taken from the account record, from Signal-Desktop's
/// ts/reactions/preferredReactionEmoji.std.ts.
const MAX_PREFERRED_REACTIONS: usize = 20;
const MAX_PREFERRED_REACTION_LENGTH: usize = 20;
/// Whether everybody may see our phone number, which our profile says.
pub const SHARE_PHONE_NUMBER_ITEM: &str = "share_phone_number";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How many records are fetched at once, as many as Signal-Desktop does.
const MAX_READ_KEYS: usize = 2500;
const MAX_RESPONSE: usize = 32 * 1024 * 1024;
const ITEM_KEY_INFO_PREFIX: &[u8] = b"20240801_SIGNAL_STORAGE_SERVICE_ITEM_";

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("no master key")]
    NoKey,
    #[error("server: {0}")]
    Server(String),
    #[error("manifest doesn't decrypt")]
    Manifest,
    #[error("a record doesn't decrypt")]
    Record,
    #[error(transparent)]
    Https(#[from] https::HttpsError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl StorageError {
    /// Whether the keys we have don't open what's there.
    pub fn needs_keys(&self) -> bool {
        matches!(self, Self::NoKey | Self::Manifest | Self::Record)
    }
}

type Result<T> = std::result::Result<T, StorageError>;

pub(crate) fn storage_key(account: &Account) -> Result<[u8; 32]> {
    if let Some(pool) = account.account_entropy_pool.as_deref()
        && let Ok(pool) = AccountEntropyPool::from_str(pool)
    {
        return Ok(SvrKey::new(pool.derive_svr_key()).derive_storage_service_key());
    }
    let master_key = account.master_key.as_deref().ok_or(StorageError::NoKey)?;
    Ok(hmac_sha256(master_key, b"Storage Service Encryption"))
}

fn item_key(storage_key: &[u8; 32], record_ikm: &[u8], id: &[u8]) -> [u8; 32] {
    if record_ikm.is_empty() {
        return hmac_sha256(storage_key, format!("Item_{}", BASE64.encode(id)).as_bytes());
    }
    let mut info = ITEM_KEY_INFO_PREFIX.to_vec();
    info.extend_from_slice(id);
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(None, record_ikm)
        .expand(&info, &mut key)
        .expect("32 bytes is a valid HKDF length");
    key
}

#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: String,
}

async fn credentials(chat: &AuthenticatedChatConnection) -> Result<HeaderValue> {
    let response = chat
        .send(
            Request {
                method: Method::GET,
                path: "/v1/storage/auth".parse().expect("valid path"),
                headers: HeaderMap::new(),
                body: None,
            },
            REQUEST_TIMEOUT,
        )
        .await
        .map_err(|error| StorageError::Server(error.to_string()))?;
    if !response.status.is_success() {
        return Err(StorageError::Server(format!("auth: {}", response.status)));
    }
    let credentials: Credentials =
        serde_json::from_slice(response.body.as_deref().unwrap_or_default())
            .map_err(|error| StorageError::Server(error.to_string()))?;
    Ok(crate::net::basic_auth(
        &credentials.username,
        &credentials.password,
    ))
}

fn storage_request<'a>(
    method: Method,
    path: &'a str,
    auth: &HeaderValue,
    body: Bytes,
) -> https::Request<'a> {
    let mut request = https::Request::get(https::STORAGE_HOST, path, MAX_RESPONSE);
    request.method = method;
    request.body = body;
    request.headers.insert(http::header::AUTHORIZATION, auth.clone());
    let protobuf = HeaderValue::from_static("application/x-protobuf");
    request.headers.insert(http::header::ACCEPT, protobuf.clone());
    request.headers.insert(http::header::CONTENT_TYPE, protobuf);
    request
}

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    /// The version of the manifest we last went through.
    manifest: u64,
    /// `RECORDS_VERSION` when we did.
    records: u32,
    /// The ids of the records we read of it, in base64.
    read: HashSet<String>,
}

impl Progress {
    /// None until we read everything once.
    fn load(store: &Store) -> Result<Option<Self>> {
        Ok(match store.item::<Self>(PROGRESS_ITEM)? {
            Some(progress) if progress.records == RECORDS_VERSION => Some(progress),
            // There's more that we take from records now.
            Some(_) => Some(Self::default()),
            None => store.item::<u32>(OLD_RECORDS_ITEM)?.map(|_| Self::default()),
        })
    }

    /// The records of a manifest we use and haven't read yet.
    fn unread(&self, manifest: &proto::ManifestRecord) -> Vec<Vec<u8>> {
        use manifest_record::identifier::Type;
        manifest
            .identifiers
            .iter()
            .filter(|identifier| {
                matches!(
                    identifier.r#type(),
                    Type::Contact | Type::Groupv2 | Type::Account | Type::CallLink
                ) && !self.read.contains(&BASE64.encode(&identifier.raw))
            })
            .map(|identifier| identifier.raw.clone())
            .collect()
    }
}

/// Everything is to be read again: with another storage key it's all
/// written anew. Like Signal-Desktop's `eraseAllStorageServiceState`.
pub fn start_over(store: &Store) -> std::result::Result<(), StoreError> {
    if store.item::<Progress>(PROGRESS_ITEM)?.is_some() {
        store.put_item(PROGRESS_ITEM, &Progress::default())?;
    }
    Ok(())
}

/// What a sync found that needs following up.
#[derive(Default)]
pub struct Synced {
    pub contacts: usize,
    pub groups: usize,
    /// Call links that came or went.
    pub call_links: usize,
    /// Whether our account's own record changed, with the settings made
    /// on the phone.
    pub account: bool,
    /// Our profile key as that record has it.
    pub profile_key: Option<Vec<u8>>,
}

/// Reads the manifest and, if it changed since the last sync, the records
/// in it that did.
pub async fn sync(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
) -> Result<Synced> {
    let storage_key = storage_key(account)?;
    let auth = credentials(chat).await?;
    let progress = Progress::load(store)?;
    let known = progress.as_ref().map_or(0, |progress| progress.manifest);
    let Some(manifest) = fetch_manifest(&auth, known).await? else {
        return Ok(Synced::default());
    };
    let manifest = open_manifest(&storage_key, &manifest)?;
    if known > 0 && manifest.version <= known {
        log::warn!("got storage manifest {} after {known}", manifest.version);
        return Ok(Synced::default());
    }
    let progress = progress.as_ref();
    let unread = match progress {
        Some(progress) => progress.unread(&manifest),
        None => Progress::default().unread(&manifest),
    };
    let mut records = Vec::with_capacity(unread.len());
    for ids in unread.chunks(MAX_READ_KEYS) {
        let items = fetch_items(&auth, ids).await?;
        records.extend(open_items(&storage_key, &manifest.record_ikm, &items)?);
    }
    apply(store, &account.aci, progress, &manifest, records)
}

/// The account's manifest, if it's newer than the one we know.
async fn fetch_manifest(auth: &HeaderValue, known: u64) -> Result<Option<proto::StorageManifest>> {
    let path = match known {
        0 => "/v1/storage/manifest".to_owned(),
        known => format!("/v1/storage/manifest/version/{known}"),
    };
    let response = https::send(storage_request(Method::GET, &path, auth, Bytes::new())).await?;
    match response.status {
        StatusCode::NO_CONTENT => Ok(None),
        StatusCode::NOT_FOUND => {
            log::info!("the account has no storage manifest");
            Ok(None)
        }
        status if !status.is_success() => Err(StorageError::Server(format!("manifest: {status}"))),
        _ => proto::StorageManifest::decode(response.body.as_slice())
            .map(Some)
            .map_err(|_| StorageError::Manifest),
    }
}

async fn fetch_items(auth: &HeaderValue, ids: &[Vec<u8>]) -> Result<proto::StorageItems> {
    let body = proto::ReadOperation {
        read_key: ids.to_vec(),
    }
    .encode_to_vec();
    let request = storage_request(Method::PUT, "/v1/storage/read", auth, body.into());
    let response = https::send(request).await?;
    if !response.status.is_success() {
        return Err(StorageError::Server(format!("read: {}", response.status)));
    }
    proto::StorageItems::decode(response.body.as_slice())
        .map_err(|error| StorageError::Server(error.to_string()))
}

fn open_manifest(
    storage_key: &[u8; 32],
    manifest: &proto::StorageManifest,
) -> Result<proto::ManifestRecord> {
    let key = hmac_sha256(storage_key, format!("Manifest_{}", manifest.version).as_bytes());
    crate::profiles::decrypt_field(&manifest.value, &key)
        .and_then(|plaintext| proto::ManifestRecord::decode(plaintext.as_slice()).ok())
        .ok_or(StorageError::Manifest)
}

/// The records with their ids. If one doesn't open none of them count, as
/// then our key is likely not the one they were written with.
fn open_items(
    storage_key: &[u8; 32],
    record_ikm: &[u8],
    items: &proto::StorageItems,
) -> Result<Vec<(Vec<u8>, proto::StorageRecord)>> {
    items
        .items
        .iter()
        .map(|item| {
            let key = item_key(storage_key, record_ikm, &item.key);
            crate::profiles::decrypt_field(&item.value, &key)
                .and_then(|plaintext| proto::StorageRecord::decode(plaintext.as_slice()).ok())
                .map(|record| (item.key.clone(), record))
                .ok_or(StorageError::Record)
        })
        .collect()
}

/// Takes over what's in the records, then that we read them. Those the
/// server didn't have are asked for again with the next manifest.
fn apply(
    store: &Store,
    our_aci: &str,
    progress: Option<&Progress>,
    manifest: &proto::ManifestRecord,
    records: Vec<(Vec<u8>, proto::StorageRecord)>,
) -> Result<Synced> {
    use storage_record::Record;
    let first = progress.is_none();
    let mut read = progress.map(|progress| progress.read.clone()).unwrap_or_default();
    let mut synced = Synced::default();
    let mut ours = None;
    for (id, record) in records {
        match record.record {
            Some(Record::Contact(contact)) => {
                synced.contacts += usize::from(apply_contact(store, our_aci, &contact, first)?);
            }
            Some(Record::GroupV2(group)) => {
                synced.groups += usize::from(apply_group(store, &group)?);
            }
            Some(Record::CallLink(link)) => {
                synced.call_links += usize::from(apply_call_link(store, &link)?);
            }
            Some(Record::Account(account)) => ours = Some(account),
            _ => {}
        }
        read.insert(BASE64.encode(id));
    }
    // Last, as it names chats from the others.
    if let Some(account) = ours {
        apply_account(store, our_aci, &account)?;
        synced.account = true;
        synced.profile_key = Some(account.profile_key).filter(|key| key.len() == 32);
    }
    let listed: HashSet<String> = manifest
        .identifiers
        .iter()
        .map(|identifier| BASE64.encode(&identifier.raw))
        .collect();
    read.retain(|id| listed.contains(id));
    store.put_item(
        PROGRESS_ITEM,
        &Progress {
            manifest: manifest.version,
            records: RECORDS_VERSION,
            read,
        },
    )?;
    store.remove_item(OLD_VERSION_ITEM)?;
    store.remove_item(OLD_RECORDS_ITEM)?;
    Ok(synced)
}

/// Our own record: settings made on the phone and what it keeps about
/// Note to Self. Mirrors Signal-Desktop's `mergeAccountRecord`.
fn apply_account(store: &Store, our_aci: &str, record: &proto::AccountRecord) -> Result<()> {
    crate::account::set_read_receipts(store, record.read_receipts)?;
    crate::account::set_typing_indicators(store, record.typing_indicators)?;
    crate::account::set_link_previews(store, record.link_previews)?;
    crate::account::set_default_timer(store, record.universal_expire_timer)?;
    let reactions = optional_bool(record.reaction_notifications()).unwrap_or(true);
    crate::account::set_reaction_notifications(store, reactions)?;
    store.set_notify_while_muted(
        None,
        optional_bool(record.notify_for_calls_if_muted()),
        optional_bool(record.notify_for_mentions_if_muted()),
        optional_bool(record.notify_for_replies_if_muted()),
    )?;
    let username = Some(record.username.clone()).filter(|name| !name.is_empty());
    store.put_item(USERNAME_ITEM, &username)?;
    let everybody = record.phone_number_sharing_mode()
        == proto::account_record::PhoneNumberSharingMode::Everybody;
    store.put_item(SHARE_PHONE_NUMBER_ITEM, &everybody)?;
    store.put_item(KEEP_MUTED_ARCHIVED_ITEM, &record.keep_muted_chats_archived)?;
    store.apply_phone_archived(our_aci, record.note_to_self_archived)?;
    store.apply_phone_marked_unread(our_aci, record.note_to_self_marked_unread)?;
    apply_pins(store, &record.pinned_conversations)?;
    if can_sync_reactions(&record.preferred_reaction_emoji) {
        store.put_item(PREFERRED_REACTIONS_ITEM, &record.preferred_reaction_emoji)?;
    }
    Ok(())
}

/// Like Signal-Desktop's `canBeSynced`: lengths count UTF-16 units as in
/// JavaScript.
pub(crate) fn can_sync_reactions(list: &[String]) -> bool {
    list.len() <= MAX_PREFERRED_REACTIONS
        && list
            .iter()
            .all(|emoji| emoji.encode_utf16().count() <= MAX_PREFERRED_REACTION_LENGTH)
}

fn optional_bool(value: proto::OptionalBool) -> Option<bool> {
    match value {
        proto::OptionalBool::Unset => None,
        proto::OptionalBool::Enabled => Some(true),
        proto::OptionalBool::Disabled => Some(false),
    }
}

fn join_name(given: &str, family: &str) -> Option<String> {
    let name = format!("{} {}", given.trim(), family.trim());
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// A call link made on another device, or deleted there, like
/// Signal-Desktop's `mergeCallLinkRecord`.
fn apply_call_link(store: &Store, record: &proto::CallLinkRecord) -> Result<bool> {
    if record.deleted_at_timestamp_ms != 0 {
        let Some(room_id) = crate::call_links::room_id(&record.root_key) else {
            return Ok(false);
        };
        return Ok(store.delete_call_link(&room_id)?);
    }
    let admin_key = Some(record.admin_passkey.as_slice()).filter(|key| !key.is_empty());
    Ok(store
        .remember_call_link(&record.root_key, admin_key, now_millis())?
        .is_some())
}

/// Mirrors Signal-Desktop's `mergeContactRecord`. `first` is whether we
/// never read the storage service before.
fn apply_contact(
    store: &Store,
    our_aci: &str,
    contact: &proto::ContactRecord,
    first: bool,
) -> Result<bool> {
    let aci = <[u8; 16]>::try_from(contact.aci_binary.as_slice())
        .ok()
        .map(Aci::from_uuid_bytes)
        .or_else(|| Aci::parse_from_service_id_string(&contact.aci));
    // What's about ourselves is in the account's record.
    let Some(id) = aci.map(|aci| aci.service_id_string()).filter(|id| id != our_aci) else {
        return Ok(false);
    };
    store.ensure_conversation(&id, ConversationKind::Direct)?;
    if !contact.e164.is_empty() {
        store.set_conversation_e164(&id, &contact.e164)?;
    }
    store.set_username(&id, &contact.username)?;
    // They tell us their newest profile key themselves.
    if contact.profile_key.len() == 32 && (first || store.profile_key(&id)?.is_none()) {
        store.set_conversation_profile_key(&id, &contact.profile_key)?;
    }
    let contact_name = join_name(&contact.system_given_name, &contact.system_family_name)
        .or_else(|| join_name(&contact.system_nickname, ""));
    store.set_contact_name(&id, contact_name.as_deref())?;
    let nickname = contact.nickname.clone().unwrap_or_default();
    store.apply_phone_nickname(&id, &nickname.given, &nickname.family)?;
    store.apply_phone_note(&id, &contact.note)?;
    store.apply_phone_muted_until(&id, contact.muted_until_timestamp)?;
    let calls = optional_bool(contact.notify_for_calls_if_muted());
    store.set_notify_while_muted(Some(&id), calls, None, None)?;
    store.apply_phone_archived(&id, contact.archived)?;
    store.apply_phone_marked_unread(&id, contact.marked_unread)?;
    store.apply_phone_contact_state(&id, contact.whitelisted, contact.blocked, contact.hidden)?;
    if let Some(profile_name) = join_name(&contact.given_name, &contact.family_name) {
        store.apply_phone_profile_name(&id, &profile_name)?;
    }
    if let Ok(key) = IdentityKey::decode(&contact.identity_key) {
        use proto::contact_record::IdentityState;
        let state = match IdentityState::try_from(contact.identity_state) {
            Ok(IdentityState::Verified) => VerifiedState::Verified,
            Ok(IdentityState::Unverified) => VerifiedState::Unverified,
            _ => VerifiedState::Default,
        };
        store.apply_verified_elsewhere(&id, &key, state, false, now_millis())?;
        if store.identity(&id)?.is_some_and(|(ours, _)| ours != key) {
            // Which of the two is theirs now, their profile says.
            store.expire_profile(&id, now_millis())?;
        }
    }
    Ok(true)
}

/// The phone's pinned chats, when they changed since it last said, as
/// Signal-Desktop's `mergeAccountRecord` reads them: contacts and groups;
/// the release notes and legacy groups we don't have.
fn apply_pins(
    store: &Store,
    pinned: &[proto::account_record::PinnedConversation],
) -> Result<()> {
    use proto::account_record::pinned_conversation::Identifier;
    let mut ids = Vec::with_capacity(pinned.len());
    for conversation in pinned {
        match &conversation.identifier {
            Some(Identifier::Contact(contact)) => {
                let service_id = ServiceId::parse_from_service_id_binary(&contact.service_id_binary)
                    .or_else(|| ServiceId::parse_from_service_id_string(&contact.service_id));
                if let Some(service_id) = service_id {
                    let id = service_id.service_id_string();
                    store.ensure_conversation(&id, ConversationKind::Direct)?;
                    ids.push(id);
                }
            }
            Some(Identifier::GroupMasterKey(master_key)) => {
                if let Some(secret) = crate::groups::secret_params(master_key) {
                    let id = crate::groups::conversation_id(&secret);
                    store.ensure_group(&id, master_key, 0)?;
                    ids.push(id);
                }
            }
            _ => {}
        }
    }
    let previous: Option<Vec<String>> = store.item(PHONE_PINS_ITEM)?;
    if previous.as_ref() != Some(&ids) {
        store.apply_phone_pins(&ids)?;
        store.put_item(PHONE_PINS_ITEM, &ids)?;
    }
    Ok(())
}

/// Mirrors Signal-Desktop's `mergeGroupV2Record`.
fn apply_group(store: &Store, group: &proto::GroupV2Record) -> Result<bool> {
    let Some(secret) = crate::groups::secret_params(&group.master_key) else {
        return Ok(false);
    };
    let id = crate::groups::conversation_id(&secret);
    store.ensure_group(&id, &group.master_key, 0)?;
    // Accepted on the phone, or blocked there.
    store.apply_phone_contact_state(&id, group.whitelisted, group.blocked, false)?;
    store.apply_phone_muted_until(&id, group.muted_until_timestamp)?;
    // What older versions say goes, like Signal-Desktop's
    // `resolveLegacyNotifyForMentionsIfMuted`.
    let mentions = match optional_bool(group.notify_for_mentions_if_muted()) {
        _ if group.dont_notify_for_mentions_if_muted => Some(false),
        mentions => mentions.map(|_| true),
    };
    store.set_notify_while_muted(
        Some(&id),
        optional_bool(group.notify_for_calls_if_muted()),
        mentions,
        optional_bool(group.notify_for_replies_if_muted()),
    )?;
    store.apply_phone_archived(&id, group.archived)?;
    store.apply_phone_marked_unread(&id, group.marked_unread)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use manifest_record::identifier::Type;
    use storage_record::Record;

    use super::*;
    use crate::messages::Conversation;

    const OUR_ACI: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

    /// What the phone keeps on the server, under names for the test.
    struct Phone {
        key: [u8; 32],
        version: u64,
        records: BTreeMap<&'static str, (Vec<u8>, Record)>,
    }

    impl Phone {
        fn new() -> Self {
            Self {
                key: [1; 32],
                version: 0,
                records: BTreeMap::new(),
            }
        }

        fn write(&mut self, name: &'static str, record: Record) {
            self.version += 1;
            let id = [self.version as u8; 16].to_vec();
            self.records.insert(name, (id, record));
        }

        fn remove(&mut self, name: &str) {
            self.version += 1;
            self.records.remove(name).unwrap();
        }

        fn manifest(&self) -> proto::StorageManifest {
            let record = proto::ManifestRecord {
                version: self.version,
                record_ikm: vec![7; 32],
                identifiers: self
                    .records
                    .values()
                    .map(|(id, record)| manifest_record::Identifier {
                        raw: id.clone(),
                        r#type: match record {
                            Record::Contact(_) => Type::Contact,
                            Record::GroupV2(_) => Type::Groupv2,
                            Record::Account(_) => Type::Account,
                            _ => Type::Unknown,
                        }
                        .into(),
                    })
                    .collect(),
                ..Default::default()
            };
            let key = hmac_sha256(&self.key, format!("Manifest_{}", self.version).as_bytes());
            proto::StorageManifest {
                version: self.version,
                value: crate::profiles::encrypt_field(&record.encode_to_vec(), &key).unwrap(),
            }
        }

        fn items(&self, ids: &[Vec<u8>]) -> proto::StorageItems {
            let items = self
                .records
                .values()
                .filter(|(id, _)| ids.contains(id))
                .map(|(id, record)| {
                    let record = proto::StorageRecord {
                        record: Some(record.clone()),
                    };
                    let key = item_key(&self.key, &[7; 32], id);
                    let value = crate::profiles::encrypt_field(&record.encode_to_vec(), &key);
                    proto::StorageItem {
                        key: id.clone(),
                        value: value.unwrap(),
                    }
                })
                .collect();
            proto::StorageItems { items }
        }
    }

    /// `sync` without a server: how many records it read and what it found.
    fn sync(store: &Store, phone: &Phone) -> Result<(usize, Synced)> {
        let key = [1; 32];
        let progress = Progress::load(store)?;
        let manifest = open_manifest(&key, &phone.manifest())?;
        let unread = progress.as_ref().unwrap_or(&Progress::default()).unread(&manifest);
        let records = open_items(&key, &manifest.record_ikm, &phone.items(&unread))?;
        let synced = apply(store, OUR_ACI, progress.as_ref(), &manifest, records)?;
        Ok((unread.len(), synced))
    }

    fn person(id: u8) -> (String, proto::ContactRecord) {
        let aci = Aci::from(uuid::Uuid::from_bytes([id; 16]));
        let contact = proto::ContactRecord {
            aci_binary: aci.service_id_binary(),
            whitelisted: true,
            ..Default::default()
        };
        (aci.service_id_string(), contact)
    }

    fn chat(store: &Store, id: &str) -> Conversation {
        store.conversation(id).unwrap().unwrap()
    }

    #[test]
    fn item_keys_match_desktop() {
        let storage_key = [1u8; 32];
        let legacy = item_key(&storage_key, &[], b"id");
        assert_eq!(legacy, hmac_sha256(&storage_key, b"Item_aWQ="));
        let derived = item_key(&storage_key, &[2u8; 32], b"id");
        assert_ne!(derived, legacy);
    }

    #[test]
    fn only_changed_records_are_read() {
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, mut contact) = person(1);
        contact.system_given_name = "Alice".into();
        phone.write("alice", Record::Contact(contact.clone()));
        phone.write("bob", Record::Contact(person(2).1));
        phone.write("group", Record::GroupV2(proto::GroupV2Record {
            master_key: vec![3; 32],
            muted_until_timestamp: u64::MAX,
            ..Default::default()
        }));
        phone.write("us", Record::Account(proto::AccountRecord {
            read_receipts: true,
            username: "us.01".into(),
            ..Default::default()
        }));
        let (read, synced) = sync(&store, &phone).unwrap();
        assert_eq!((read, synced.contacts, synced.groups, synced.account), (4, 2, 1, true));
        assert_eq!(chat(&store, &alice).title, "Alice");
        let (group, _) = store.groups_to_fetch(true).unwrap().remove(0);
        assert!(chat(&store, &group).muted && !chat(&store, &alice).muted);
        assert_eq!(store.item(USERNAME_ITEM).unwrap(), Some("us.01".to_owned()));
        assert_eq!(sync(&store, &phone).unwrap().0, 0);

        contact.system_given_name = "Alicia".into();
        phone.write("alice", Record::Contact(contact));
        phone.remove("bob");
        let (read, synced) = sync(&store, &phone).unwrap();
        assert_eq!((read, synced.contacts, synced.groups, synced.account), (1, 1, 0, false));
        assert_eq!(chat(&store, &alice).title, "Alicia");
        // Those that are gone aren't kept forever.
        assert_eq!(Progress::load(&store).unwrap().unwrap().read.len(), 3);

        // With another key everything is written anew.
        start_over(&store).unwrap();
        assert_eq!(sync(&store, &phone).unwrap().0, 3);
    }

    #[test]
    fn what_we_set_here_stays_until_the_phone_changes_it() {
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, mut contact) = person(1);
        phone.write("alice", Record::Contact(contact.clone()));
        let master_key = vec![3; 32];
        let mut group = proto::GroupV2Record {
            master_key: master_key.clone(),
            whitelisted: true,
            ..Default::default()
        };
        phone.write("group", Record::GroupV2(group.clone()));
        sync(&store, &phone).unwrap();
        let group_id =
            crate::groups::conversation_id(&crate::groups::secret_params(&master_key).unwrap());

        store.set_muted_until(&alice, u64::MAX).unwrap();
        store.set_archived(&alice, true).unwrap();
        store.set_blocked(&group_id, true).unwrap();
        contact.note = "met at the climbing hall".into();
        phone.write("alice", Record::Contact(contact.clone()));
        group.marked_unread = true;
        phone.write("group", Record::GroupV2(group.clone()));
        sync(&store, &phone).unwrap();
        assert!(chat(&store, &alice).muted && chat(&store, &alice).archived);
        assert!(chat(&store, &group_id).blocked && !chat(&store, &group_id).accepted);
        assert!(chat(&store, &group_id).marked_unread);

        // The phone heard of the block, and mutes Alice until some time.
        group.blocked = true;
        group.whitelisted = false;
        phone.write("group", Record::GroupV2(group.clone()));
        contact.muted_until_timestamp = 1;
        phone.write("alice", Record::Contact(contact));
        sync(&store, &phone).unwrap();
        assert!(chat(&store, &group_id).blocked);
        assert!(!chat(&store, &alice).muted);
        group.blocked = false;
        group.whitelisted = true;
        phone.write("group", Record::GroupV2(group));
        sync(&store, &phone).unwrap();
        assert!(!chat(&store, &group_id).blocked && chat(&store, &group_id).accepted);
    }

    #[test]
    fn records_that_do_not_open_change_nothing() {
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, contact) = person(1);
        phone.write("alice", Record::Contact(contact));
        let mut items = phone.items(&[vec![1; 16]]);
        assert_eq!(open_items(&phone.key, &[7; 32], &items).unwrap().len(), 1);
        items.items[0].value[20] ^= 1;
        let error = open_items(&phone.key, &[7; 32], &items).unwrap_err();
        assert!(matches!(error, StorageError::Record) && error.needs_keys());

        phone.key = [2; 32];
        let error = sync(&store, &phone).err().unwrap();
        assert!(matches!(error, StorageError::Manifest) && error.needs_keys());
        assert!(store.conversation(&alice).unwrap().is_none());
        assert!(Progress::load(&store).unwrap().is_none());
    }

    #[test]
    fn people_know_their_profile_best() {
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, mut contact) = person(1);
        contact.profile_key = vec![9; 32];
        contact.given_name = "Alice".into();
        contact.username = "alice.01".into();
        phone.write("alice", Record::Contact(contact.clone()));
        let (bob, mut other) = person(2);
        other.username = "bob.02".into();
        phone.write("bob", Record::Contact(other.clone()));
        sync(&store, &phone).unwrap();
        assert_eq!(store.profile_key(&alice).unwrap(), Some(vec![9; 32]));
        assert_eq!(chat(&store, &alice).title, "Alice");
        assert_eq!(chat(&store, &bob).title, "bob.02");

        // She told us of a new key, which the phone's record doesn't have.
        store.set_conversation_profile_key(&alice, &[8; 32]).unwrap();
        store.mark_profile_fetched(&alice, &[8; 32], 1000, Some(&[8; 32])).unwrap();
        store.connection().execute("UPDATE conversations SET last_activity = 1", []).unwrap();
        contact.note = "a note".into();
        phone.write("alice", Record::Contact(contact.clone()));
        other.profile_key = vec![7; 32];
        phone.write("bob", Record::Contact(other));
        sync(&store, &phone).unwrap();
        assert_eq!(store.profile_key(&alice).unwrap(), Some(vec![8; 32]));
        assert_eq!(store.profile_key(&bob).unwrap(), Some(vec![7; 32]));
        let to_fetch = || {
            let profiles = store.profiles_to_fetch(500).unwrap();
            profiles.into_iter().map(|(id, ..)| id).collect::<Vec<_>>()
        };
        assert_eq!(to_fetch(), [bob.clone()]);

        // The phone knows another name: it's time to look.
        contact.given_name = "Alicia".into();
        phone.write("alice", Record::Contact(contact));
        sync(&store, &phone).unwrap();
        assert_eq!(chat(&store, &alice).title, "Alice");
        assert_eq!(to_fetch(), [alice, bob]);
    }

    #[test]
    fn pinned_chats_come_back_from_the_archive() {
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, mut contact) = person(1);
        contact.archived = true;
        phone.write("alice", Record::Contact(contact));
        // Read last, wherever it's in the manifest.
        phone.records.insert("a", {
            use proto::account_record::{PinnedConversation, pinned_conversation};
            let pinned = PinnedConversation {
                identifier: Some(pinned_conversation::Identifier::Contact(
                    pinned_conversation::Contact {
                        service_id: alice.clone(),
                        ..Default::default()
                    },
                )),
            };
            let account = proto::AccountRecord {
                pinned_conversations: vec![pinned],
                ..Default::default()
            };
            (vec![0xaa; 16], Record::Account(account))
        });
        sync(&store, &phone).unwrap();
        assert!(!chat(&store, &alice).archived);
        assert_eq!(chat(&store, &alice).pinned, 1);

        store.set_pinned(&alice, false).unwrap();
        store.set_archived(&alice, true).unwrap();
        assert!(store.set_pinned(&alice, true).unwrap());
        assert!(!chat(&store, &alice).archived);
    }

    #[test]
    fn muted_chats_let_through_what_the_phone_says() {
        use proto::OptionalBool::{Disabled, Enabled};
        let store = Store::open_in_memory().unwrap();
        let mut phone = Phone::new();
        let (alice, mut contact) = person(1);
        phone.write("alice", Record::Contact(contact.clone()));
        let master_key = vec![3; 32];
        let mut group = proto::GroupV2Record {
            master_key: master_key.clone(),
            ..Default::default()
        };
        phone.write("group", Record::GroupV2(group.clone()));
        phone.write("us", Record::Account(proto::AccountRecord::default()));
        let group_id =
            crate::groups::conversation_id(&crate::groups::secret_params(&master_key).unwrap());
        let let_through = |id: &str| {
            let chat = chat(&store, id);
            (chat.notify_calls, chat.notify_mentions, chat.notify_replies)
        };
        sync(&store, &phone).unwrap();
        assert_eq!(let_through(&alice), (false, true, true));
        assert_eq!(let_through(&group_id), (false, true, true));
        assert!(crate::account::reaction_notifications(&store));
        assert!(!crate::account::link_previews(&store));

        phone.write("us", Record::Account(proto::AccountRecord {
            notify_for_calls_if_muted: Enabled.into(),
            notify_for_replies_if_muted: Disabled.into(),
            reaction_notifications: Disabled.into(),
            link_previews: true,
            universal_expire_timer: 60,
            ..Default::default()
        }));
        sync(&store, &phone).unwrap();
        assert_eq!(let_through(&group_id), (true, true, false));
        assert!(!crate::account::reaction_notifications(&store));
        assert!(crate::account::link_previews(&store));
        assert_eq!(crate::account::default_timer(&store), 60);

        // What's set for a chat goes before what's set for all.
        contact.notify_for_calls_if_muted = Disabled.into();
        phone.write("alice", Record::Contact(contact));
        group.dont_notify_for_mentions_if_muted = true;
        group.notify_for_replies_if_muted = Enabled.into();
        phone.write("group", Record::GroupV2(group));
        sync(&store, &phone).unwrap();
        assert_eq!(let_through(&alice), (false, true, false));
        assert_eq!(let_through(&group_id), (true, false, true));
    }

    #[test]
    fn our_own_contact_record_is_left_out() {
        let store = Store::open_in_memory().unwrap();
        let (us, contact) = person(0xff);
        assert_eq!(us, OUR_ACI);
        let mut phone = Phone::new();
        phone.write("us", Record::Contact(contact));
        assert_eq!(sync(&store, &phone).unwrap().1.contacts, 0);
        assert!(store.conversation(&us).unwrap().is_none());
    }
}
