//! Contacts and groups from the storage service, where the phone keeps
//! them encrypted with a key derived from the account's master key.
//! Read-only: we never write records back. Mirrors the read half of
//! Signal-Desktop's `ts/services/storage.preload.ts`.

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
use serde::Deserialize;
use sha2::Sha256;

use crate::account::Account;
use crate::crypto::hmac_sha256;
use crate::https;
use crate::messages::{ConversationKind, KEEP_MUTED_ARCHIVED_ITEM, now_millis};
use crate::proto::{self, manifest_record, storage_record};
use crate::safety::VerifiedState;
use crate::store::{Store, StoreError};

/// The manifest version we last read everything from.
const VERSION_ITEM: &str = "storage_manifest_version";
const OLD_VERSION_ITEM: &str = "storage_version";
/// What we take from records: when this grows, everything is read again
/// once. 1: contacts, groups and the read receipt setting. 2: mutes.
/// 3: verified safety numbers. 4: archived chats. 5: who is a contact.
/// 6: our username and who sees our phone number. 7: preferred reactions.
/// 8: pinned chats and chats marked unread. 9: nicknames and notes.
/// 10: call links. 11: groups accepted or blocked on the phone, and
/// the typing indicator setting. 12: profile names again, which failed
/// profile fetches cleared.
const RECORDS_ITEM: &str = "storage_records_version";
const RECORDS_VERSION: u32 = 12;
/// The chats the phone last said are pinned, as conversation ids.
const PHONE_PINS_ITEM: &str = "phone_pinned_chats";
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
const MAX_READ_KEYS: usize = 1000;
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
    #[error(transparent)]
    Https(#[from] https::HttpsError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, StorageError>;

fn storage_key(account: &Account) -> Result<[u8; 32]> {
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

/// What a sync found that needs following up.
#[derive(Default)]
pub struct Synced {
    pub contacts: usize,
    pub groups: usize,
    /// Call links that came or went.
    pub call_links: usize,
    /// The account's read receipt setting, if the manifest had our record.
    pub read_receipts: Option<bool>,
}

/// Reads the manifest and, if it changed since the last sync, every
/// contact and group record in it.
pub async fn sync(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
) -> Result<Synced> {
    let storage_key = storage_key(account)?;
    let auth = credentials(chat).await?;
    let records: Option<u32> = store.item(RECORDS_ITEM)?;
    let known: Option<u64> = if records == Some(RECORDS_VERSION) {
        store.item(VERSION_ITEM)?
    } else {
        None
    };
    let path = match known {
        Some(version) => format!("/v1/storage/manifest/version/{version}"),
        None => "/v1/storage/manifest".to_owned(),
    };
    let response = https::send(storage_request(Method::GET, &path, &auth, Bytes::new())).await?;
    match response.status {
        StatusCode::NO_CONTENT => return Ok(Synced::default()),
        StatusCode::NOT_FOUND => {
            log::info!("the account has no storage manifest");
            return Ok(Synced::default());
        }
        status if !status.is_success() => {
            return Err(StorageError::Server(format!("manifest: {status}")));
        }
        _ => {}
    }
    let manifest = proto::StorageManifest::decode(response.body.as_slice())
        .map_err(|_| StorageError::Manifest)?;
    let manifest_key = hmac_sha256(
        &storage_key,
        format!("Manifest_{}", manifest.version).as_bytes(),
    );
    let record = crate::profiles::decrypt_field(&manifest.value, &manifest_key)
        .and_then(|plaintext| proto::ManifestRecord::decode(plaintext.as_slice()).ok())
        .ok_or(StorageError::Manifest)?;

    use manifest_record::identifier::Type;
    let wanted: Vec<Vec<u8>> = record
        .identifiers
        .iter()
        .filter(|identifier| {
            matches!(
                identifier.r#type(),
                Type::Contact | Type::Groupv2 | Type::Account | Type::CallLink
            )
        })
        .map(|identifier| identifier.raw.clone())
        .collect();
    let mut synced = Synced::default();
    for batch in wanted.chunks(MAX_READ_KEYS) {
        let body = proto::ReadOperation {
            read_key: batch.to_vec(),
        }
        .encode_to_vec();
        let response = https::send(storage_request(
            Method::PUT,
            "/v1/storage/read",
            &auth,
            body.into(),
        ))
        .await?;
        if !response.status.is_success() {
            return Err(StorageError::Server(format!("read: {}", response.status)));
        }
        let items = proto::StorageItems::decode(response.body.as_slice())
            .map_err(|error| StorageError::Server(error.to_string()))?;
        for item in items.items {
            let key = item_key(&storage_key, &record.record_ikm, &item.key);
            let Some(record) = crate::profiles::decrypt_field(&item.value, &key)
                .and_then(|plaintext| proto::StorageRecord::decode(plaintext.as_slice()).ok())
            else {
                log::warn!("a storage record doesn't decrypt");
                continue;
            };
            match record.record {
                Some(storage_record::Record::Contact(contact)) => {
                    if apply_contact(store, &contact)? {
                        synced.contacts += 1;
                    }
                }
                Some(storage_record::Record::GroupV2(group)) => {
                    if apply_group(store, &group)? {
                        synced.groups += 1;
                    }
                }
                Some(storage_record::Record::CallLink(record)) => {
                    if apply_call_link(store, &record)? {
                        synced.call_links += 1;
                    }
                }
                Some(storage_record::Record::Account(record)) => {
                    crate::account::set_read_receipts(store, record.read_receipts)?;
                    crate::account::set_typing_indicators(store, record.typing_indicators)?;
                    let username = Some(record.username.clone()).filter(|name| !name.is_empty());
                    store.put_item(USERNAME_ITEM, &username)?;
                    let everybody = record.phone_number_sharing_mode()
                        == proto::account_record::PhoneNumberSharingMode::Everybody;
                    store.put_item(SHARE_PHONE_NUMBER_ITEM, &everybody)?;
                    synced.read_receipts = Some(record.read_receipts);
                    store.put_item(KEEP_MUTED_ARCHIVED_ITEM, &record.keep_muted_chats_archived)?;
                    store.apply_phone_archived(&account.aci, record.note_to_self_archived)?;
                    store.apply_phone_marked_unread(
                        &account.aci,
                        record.note_to_self_marked_unread,
                    )?;
                    apply_pins(store, &record.pinned_conversations)?;
                    if can_sync_reactions(&record.preferred_reaction_emoji) {
                        store.put_item(PREFERRED_REACTIONS_ITEM, &record.preferred_reaction_emoji)?;
                    }
                }
                _ => {}
            }
        }
    }
    store.put_item(VERSION_ITEM, &manifest.version)?;
    store.put_item(RECORDS_ITEM, &RECORDS_VERSION)?;
    store.remove_item(OLD_VERSION_ITEM)?;
    Ok(synced)
}

/// Like Signal-Desktop's `canBeSynced`: lengths count UTF-16 units as in
/// JavaScript.
pub(crate) fn can_sync_reactions(list: &[String]) -> bool {
    list.len() <= MAX_PREFERRED_REACTIONS
        && list
            .iter()
            .all(|emoji| emoji.encode_utf16().count() <= MAX_PREFERRED_REACTION_LENGTH)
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

fn apply_contact(store: &Store, contact: &proto::ContactRecord) -> Result<bool> {
    let aci = <[u8; 16]>::try_from(contact.aci_binary.as_slice())
        .ok()
        .map(Aci::from_uuid_bytes)
        .or_else(|| Aci::parse_from_service_id_string(&contact.aci));
    let Some(aci) = aci else {
        return Ok(false);
    };
    let id = aci.service_id_string();
    store.ensure_conversation(&id, ConversationKind::Direct)?;
    if !contact.e164.is_empty() {
        store.set_conversation_e164(&id, &contact.e164)?;
    }
    if contact.profile_key.len() == 32 {
        store.set_conversation_profile_key(&id, &contact.profile_key)?;
    }
    let contact_name = join_name(&contact.system_given_name, &contact.system_family_name)
        .or_else(|| join_name(&contact.system_nickname, ""));
    store.set_contact_name(&id, contact_name.as_deref())?;
    let nickname = contact.nickname.clone().unwrap_or_default();
    store.apply_phone_nickname(&id, &nickname.given, &nickname.family)?;
    store.apply_phone_note(&id, &contact.note)?;
    store.set_muted_until(&id, contact.muted_until_timestamp)?;
    store.apply_phone_archived(&id, contact.archived)?;
    store.apply_phone_marked_unread(&id, contact.marked_unread)?;
    store.set_contact_state(&id, contact.whitelisted, contact.blocked, contact.hidden)?;
    if let Some(profile_name) = join_name(&contact.given_name, &contact.family_name) {
        store.set_profile_name_if_unknown(&id, &profile_name)?;
    }
    if let Ok(key) = IdentityKey::decode(&contact.identity_key) {
        use proto::contact_record::IdentityState;
        let state = match IdentityState::try_from(contact.identity_state) {
            Ok(IdentityState::Verified) => VerifiedState::Verified,
            Ok(IdentityState::Unverified) => VerifiedState::Unverified,
            _ => VerifiedState::Default,
        };
        store.apply_verified_elsewhere(&id, &key, state, false, now_millis())?;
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

fn apply_group(store: &Store, group: &proto::GroupV2Record) -> Result<bool> {
    let Some(secret) = crate::groups::secret_params(&group.master_key) else {
        return Ok(false);
    };
    let id = crate::groups::conversation_id(&secret);
    store.ensure_group(&id, &group.master_key, 0)?;
    // Accepted on the phone, or blocked there.
    store.set_contact_state(&id, group.whitelisted, group.blocked, false)?;
    store.set_muted_until(&id, group.muted_until_timestamp)?;
    store.apply_phone_archived(&id, group.archived)?;
    store.apply_phone_marked_unread(&id, group.marked_unread)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_keys_match_desktop() {
        let storage_key = [1u8; 32];
        let legacy = item_key(&storage_key, &[], b"id");
        assert_eq!(legacy, hmac_sha256(&storage_key, b"Item_aWQ="));
        let derived = item_key(&storage_key, &[2u8; 32], b"id");
        assert_ne!(derived, legacy);
    }

    #[test]
    fn contacts_and_groups_apply() {
        let store = Store::open_in_memory().unwrap();
        let aci = Aci::from(uuid::Uuid::from_bytes([5; 16]));
        let contact = proto::ContactRecord {
            aci_binary: aci.service_id_binary(),
            e164: "+15550001111".into(),
            profile_key: vec![9; 32],
            given_name: "Ali".into(),
            system_given_name: "Alice".into(),
            system_family_name: "Liddell".into(),
            ..Default::default()
        };
        assert!(apply_contact(&store, &contact).unwrap());
        store.ensure_conversation(&aci.service_id_string(), ConversationKind::Direct).unwrap();
        let conversation = store.conversation(&aci.service_id_string()).unwrap().unwrap();
        assert_eq!(conversation.title, "Alice Liddell");

        let group = proto::GroupV2Record {
            master_key: vec![3; 32],
            muted_until_timestamp: u64::MAX,
            ..Default::default()
        };
        assert!(apply_group(&store, &group).unwrap());
        assert_eq!(store.groups_to_fetch().unwrap().len(), 1);
        let (id, _) = store.groups_to_fetch().unwrap().remove(0);
        assert!(store.conversation(&id).unwrap().unwrap().muted);
        assert!(!store.conversation(&aci.service_id_string()).unwrap().unwrap().muted);

        let identity = libsignal_protocol::IdentityKeyPair::generate(&mut rand::rng());
        let account = crate::account::tests::sample(&identity);
        assert!(!crate::account::read_receipts(&store, &account));
        crate::account::set_read_receipts(&store, true).unwrap();
        assert!(crate::account::read_receipts(&store, &account));
    }
}
