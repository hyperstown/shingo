//! Keeps the keys that others start sessions with stocked and fresh on
//! the server: one-time keys topped up, the signed and last-resort keys
//! replaced every day and a half, old ones dropped once nobody can still
//! use them. Mirrors `maybeUpdateKeys` in Signal-Desktop's
//! `ts/textsecure/AccountManager.preload.ts`, and when that runs its
//! `UpdateKeysListener.preload.ts`.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::Pni;
use libsignal_net::chat::Request;
use libsignal_protocol::{
    GenericSignedPreKey as _, IdentityKeyPair, KeyPair, KyberPreKeyId, KyberPreKeyRecord, PreKeyId,
    PreKeyRecord, SignedPreKeyRecord, kem,
};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::account::{self, Account, UploadSignedPreKey};
use crate::store::{IdentityKind, Store, StoreError};

const HOUR: u64 = 60 * 60 * 1000;
const DAY: u64 = 24 * HOUR;

/// How often we look.
const CHECK_INTERVAL: u64 = 2 * DAY;
/// When a check failed.
const RETRY_INTERVAL: u64 = 5 * 60 * 1000;
const NEXT_CHECK_ITEM: &str = "keys_next_check";
/// Set while the keys that came with a new number are to be replaced.
const REPLACE_NUMBERS_ITEM: &str = "keys_replace_numbers";

/// One-time keys are made in batches when the server has fewer than the
/// minimum or more than the maximum left.
const BATCH: u32 = 100;
const MINIMUM: u32 = 10;
const MAXIMUM: u32 = 200;
/// Signed and last-resort keys older than this are replaced.
const ROTATION_AGE: u64 = 36 * HOUR;
/// Replaced keys are kept while messages sent to them can still arrive,
/// from `getMessageQueueTime`, but always the newest few.
const REPLACED_KEPT_FOR: u64 = 30 * DAY;
const REPLACED_KEPT: u32 = 5;
/// One-time keys the server gave out but nobody used, from
/// `PRE_KEY_ARCHIVE_AGE`.
const ONE_TIME_KEPT_FOR: u64 = 90 * DAY;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_KEY_ID: u32 = 0x00FF_FFFF;

#[derive(Debug, thiserror::Error)]
pub enum KeysError {
    #[error("no answer: {0}")]
    NoAnswer(String),
    #[error("the server answered with {0}")]
    Status(StatusCode),
    /// Our number isn't ours anymore, or has another identity.
    #[error("the server has something else for our number")]
    NotOurNumber,
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error(transparent)]
    Account(#[from] account::LinkError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

type Result<T> = std::result::Result<T, KeysError>;

/// When the keys are next checked, by the version that said so: a new one
/// checks them right away.
#[derive(Serialize, Deserialize)]
struct NextCheck {
    version: String,
    at: u64,
}

impl NextCheck {
    const VERSION: &str = env!("CARGO_PKG_VERSION");

    fn save(store: &Store, at: u64) -> Result<()> {
        let version = Self::VERSION.to_owned();
        Ok(store.put_item(NEXT_CHECK_ITEM, &Self { version, at })?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    OneTime,
    Kyber,
    Signed,
    LastResort,
}

impl Kind {
    /// The table, and the rows of it that are this kind.
    fn table(self) -> (&'static str, &'static str) {
        match self {
            Self::OneTime => ("prekeys", "1"),
            Self::Kyber => ("kyber_prekeys", "is_last_resort = 0"),
            Self::Signed => ("signed_prekeys", "1"),
            Self::LastResort => ("kyber_prekeys", "is_last_resort = 1"),
        }
    }

    fn next_id_item(self, identity: IdentityKind) -> Option<String> {
        let name = match self {
            Self::OneTime => "next_prekey_id",
            Self::Kyber => "next_kyber_prekey_id",
            Self::Signed | Self::LastResort => return None,
        };
        Some(format!("{name}_{}", identity.column()))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyCounts {
    count: u32,
    pq_count: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadPreKey {
    key_id: u32,
    public_key: String,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_keys: Option<Vec<UploadPreKey>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pq_pre_keys: Option<Vec<UploadSignedPreKey>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signed_pre_key: Option<UploadSignedPreKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pq_last_resort_pre_key: Option<UploadSignedPreKey>,
}

/// Milliseconds until the next check is due, 0 when it is.
pub fn until_next_check(store: &Store, now: u64) -> u64 {
    match store.item::<NextCheck>(NEXT_CHECK_ITEM) {
        Ok(Some(next))
            if next.version == NextCheck::VERSION && next.at <= now + CHECK_INTERVAL =>
        {
            next.at.saturating_sub(now)
        }
        _ => 0,
    }
}

/// Has the keys checked when they are next, not only in some days.
pub fn check_now(store: &Store) -> std::result::Result<(), StoreError> {
    store.remove_item(NEXT_CHECK_ITEM)
}

/// Checks both of our identities' keys and schedules the next check. Only
/// the ACI's failing makes that sooner: hardly anyone writes to a number's
/// identity, whose keys can wait.
pub async fn refresh(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    now: u64,
) -> Result<()> {
    let aci = account.aci_identity.as_slice();
    if let Err(error) = refresh_identity(chat, store, IdentityKind::Aci, aci, false, now).await {
        NextCheck::save(store, now + RETRY_INTERVAL)?;
        return Err(error);
    }
    if let Some(pni) = account.pni_identity.as_deref() {
        let replace = store.item(REPLACE_NUMBERS_ITEM)?.unwrap_or_default();
        match refresh_identity(chat, store, IdentityKind::Pni, pni, replace, now).await {
            Ok(()) => store.remove_item(REPLACE_NUMBERS_ITEM)?,
            Err(KeysError::Status(
                StatusCode::FORBIDDEN | StatusCode::UNPROCESSABLE_ENTITY,
            )) => return Err(KeysError::NotOurNumber),
            Err(error) => log::warn!("failed to refresh our number's keys: {error}"),
        }
    }
    NextCheck::save(store, now + CHECK_INTERVAL)
}

/// Whether our number is still ours, with the identity we have for it: if
/// not, we missed a change of it. Mirrors Signal-Desktop's
/// `checkOurPniIdentityKey`.
pub async fn check_number(chat: &AuthenticatedChatConnection, account: &Account) -> Result<()> {
    #[derive(Deserialize)]
    struct WhoAmI {
        pni: Option<uuid::Uuid>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Published {
        identity_key: String,
    }

    let (Some(pni), Some(identity)) = (&account.pni, &account.pni_identity) else {
        return Ok(());
    };
    let answer = request(chat, Method::GET, "/v1/accounts/whoami", None).await?;
    let theirs = serde_json::from_slice::<WhoAmI>(&answer)?.pni.map(Pni::from);
    if theirs.is_none_or(|theirs| theirs.service_id_string() != *pni) {
        return Err(KeysError::NotOurNumber);
    }
    let answer = request(chat, Method::GET, &format!("/v2/keys/{pni}/*"), None).await?;
    let published = serde_json::from_slice::<Published>(&answer)?.identity_key;
    let ours = IdentityKeyPair::try_from(identity.as_slice())?;
    if BASE64.decode(published).ok().as_deref() != Some(&*ours.identity_key().serialize()) {
        return Err(KeysError::NotOurNumber);
    }
    Ok(())
}

async fn refresh_identity(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    identity: IdentityKind,
    key_pair: &[u8],
    replace: bool,
    now: u64,
) -> Result<()> {
    let key_pair = IdentityKeyPair::try_from(key_pair)?;
    let path = format!("/v2/keys?identity={}", identity.column());
    let counts: KeyCounts = serde_json::from_slice(&request(chat, Method::GET, &path, None).await?)?;

    // Stored before the upload, since messages to them can arrive right
    // after.
    let mut created = Vec::new();
    let mut upload = Upload::default();
    if replace || counts.count < MINIMUM || counts.count > MAXIMUM {
        let mut keys = Vec::new();
        for id in store.next_key_ids(identity, Kind::OneTime, BATCH)? {
            let record = PreKeyRecord::new(PreKeyId::from(id), &KeyPair::generate(&mut rand::rng()));
            store.save_one_time_prekey(identity, &record, now)?;
            created.push((Kind::OneTime, id));
            keys.push(UploadPreKey {
                key_id: id,
                public_key: BASE64.encode(record.public_key()?.serialize()),
            });
        }
        upload.pre_keys = Some(keys);
    }
    if replace || counts.pq_count < MINIMUM || counts.pq_count > MAXIMUM {
        let mut keys = Vec::new();
        for id in store.next_key_ids(identity, Kind::Kyber, BATCH)? {
            let record = KyberPreKeyRecord::generate(
                kem::KeyType::Kyber1024,
                KyberPreKeyId::from(id),
                key_pair.private_key(),
            )?;
            store.save_kyber_prekey(identity, &record, false)?;
            created.push((Kind::Kyber, id));
            keys.push(UploadSignedPreKey::kyber(&record)?);
        }
        upload.pq_pre_keys = Some(keys);
    }
    if replace || store.newest_key(identity, Kind::Signed)? + ROTATION_AGE <= now {
        let record = account::generate_signed_prekey(&key_pair)?;
        if !store.key_exists(identity, Kind::Signed, record.id()?.into())? {
            store.save_signed_prekey(identity, &record)?;
            created.push((Kind::Signed, record.id()?.into()));
            upload.signed_pre_key = Some(UploadSignedPreKey::signed(&record)?);
        }
    }
    if replace || store.newest_key(identity, Kind::LastResort)? + ROTATION_AGE <= now {
        let record = account::generate_last_resort_kyber_prekey(&key_pair)?;
        if !store.key_exists(identity, Kind::LastResort, record.id()?.into())? {
            store.save_kyber_prekey(identity, &record, true)?;
            created.push((Kind::LastResort, record.id()?.into()));
            upload.pq_last_resort_pre_key = Some(UploadSignedPreKey::kyber(&record)?);
        }
    }
    if created.is_empty() {
        return Ok(());
    }

    log::info!(
        "uploading {} {} keys",
        created.len(),
        identity.column()
    );
    let body = serde_json::to_vec(&upload)?;
    store.set_confirmed(identity, &created, false)?;
    match request(chat, Method::PUT, &path, Some(body)).await {
        Ok(_) => {}
        Err(error) => {
            // The server may have them and only its answer got lost: they
            // stay for messages to them, and the next check makes new
            // ones. Unless it turned them down.
            if matches!(error, KeysError::Status(status) if status.is_client_error()) {
                store.remove_keys(identity, &created)?;
            }
            return Err(error);
        }
    }
    store.set_confirmed(identity, &created, true)?;
    store.remove_old_keys(identity, now)?;
    Ok(())
}

async fn request(
    chat: &AuthenticatedChatConnection,
    method: Method,
    path: &str,
    body: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    let mut headers = HeaderMap::new();
    if body.is_some() {
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    let request = Request {
        method,
        path: path.parse().expect("valid path"),
        headers,
        body: body.map(Into::into),
    };
    let response = chat
        .send(request, REQUEST_TIMEOUT)
        .await
        .map_err(|error| KeysError::NoAnswer(error.to_string()))?;
    if !response.status.is_success() {
        return Err(KeysError::Status(response.status));
    }
    Ok(response.body.map(|body| body.to_vec()).unwrap_or_default())
}

impl Store {
    /// The keys of our new number's identity, which the phone made and the
    /// server has, instead of the old one's; the next check replaces them
    /// with our own. Mirrors `removeOurOldPni` and
    /// `updateOurPniKeyMaterial` in Signal-Desktop's
    /// `SignalProtocolStore.preload.ts`.
    pub fn set_new_numbers_keys(
        &self,
        signed: &SignedPreKeyRecord,
        last_resort: Option<&KyberPreKeyRecord>,
    ) -> std::result::Result<(), StoreError> {
        let identity = IdentityKind::Pni;
        for table in ["prekeys", "signed_prekeys", "kyber_prekeys", "kyber_base_keys", "sessions"] {
            self.connection().execute(
                &format!("DELETE FROM {table} WHERE identity = ?1"),
                [identity.column()],
            )?;
        }
        self.save_signed_prekey(identity, signed)?;
        if let Some(last_resort) = last_resort {
            self.save_kyber_prekey(identity, last_resort, true)?;
        }
        self.put_item(REPLACE_NUMBERS_ITEM, &true)
    }

    /// `count` unused ids, counting on from where the last batch ended
    /// like Signal-Desktop's `getNextKeyId`.
    fn next_key_ids(&self, identity: IdentityKind, kind: Kind, count: u32) -> Result<Vec<u32>> {
        let item = kind.next_id_item(identity).expect("one-time keys have counters");
        let mut next = self
            .item::<u32>(&item)?
            .unwrap_or_else(account::random_key_id);
        let mut ids = Vec::new();
        while ids.len() < count as usize {
            if !self.key_exists(identity, kind, next)? {
                ids.push(next);
            }
            next = if next >= MAX_KEY_ID { 1 } else { next + 1 };
        }
        self.put_item(&item, &next)?;
        Ok(ids)
    }

    fn key_exists(&self, identity: IdentityKind, kind: Kind, id: u32) -> Result<bool> {
        let (table, _) = kind.table();
        let found = self
            .connection()
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE identity = ?1 AND id = ?2"),
                params![identity.column(), id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// When the newest signed or last-resort key that the server surely
    /// has was made, 0 if there is none.
    fn newest_key(&self, identity: IdentityKind, kind: Kind) -> Result<u64> {
        let (table, filter) = kind.table();
        let newest: Option<i64> = self.connection().query_row(
            &format!(
                "SELECT MAX(created_at) FROM {table}
                 WHERE identity = ?1 AND {filter} AND confirmed"
            ),
            [identity.column()],
            |row| row.get(0),
        )?;
        Ok(newest.unwrap_or_default().max(0) as u64)
    }

    fn save_one_time_prekey(
        &self,
        identity: IdentityKind,
        record: &PreKeyRecord,
        created_at: u64,
    ) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO prekeys (identity, id, record, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                identity.column(),
                u32::from(record.id()?),
                record.serialize()?,
                created_at as i64
            ],
        )?;
        Ok(())
    }

    /// Whether the server surely has these; one-time keys it counts
    /// itself.
    fn set_confirmed(
        &self,
        identity: IdentityKind,
        keys: &[(Kind, u32)],
        confirmed: bool,
    ) -> Result<()> {
        let connection = self.connection();
        for (kind, id) in keys {
            if let Kind::Signed | Kind::LastResort = kind {
                let (table, _) = kind.table();
                connection.execute(
                    &format!("UPDATE {table} SET confirmed = ?3 WHERE identity = ?1 AND id = ?2"),
                    params![identity.column(), id, confirmed],
                )?;
            }
        }
        Ok(())
    }

    fn remove_keys(&self, identity: IdentityKind, keys: &[(Kind, u32)]) -> Result<()> {
        let connection = self.connection();
        for (kind, id) in keys {
            let (table, _) = kind.table();
            connection.execute(
                &format!("DELETE FROM {table} WHERE identity = ?1 AND id = ?2"),
                params![identity.column(), id],
            )?;
        }
        Ok(())
    }

    /// Drops replaced keys nobody can use anymore. Mirrors
    /// `_cleanSignedPreKeys`, `_cleanLastResortKeys`, `_cleanPreKeys` and
    /// `_cleanKyberPreKeys`.
    fn remove_old_keys(&self, identity: IdentityKind, now: u64) -> Result<()> {
        let connection = self.connection();
        for (kind, kept, kept_for) in [
            (Kind::Signed, REPLACED_KEPT, REPLACED_KEPT_FOR),
            (Kind::LastResort, REPLACED_KEPT, REPLACED_KEPT_FOR),
            (Kind::OneTime, MAXIMUM, ONE_TIME_KEPT_FOR),
            (Kind::Kyber, MAXIMUM, ONE_TIME_KEPT_FOR),
        ] {
            let (table, filter) = kind.table();
            connection.execute(
                &format!(
                    "DELETE FROM {table}
                     WHERE identity = ?1 AND {filter} AND created_at < ?2
                        AND id NOT IN (
                            SELECT id FROM {table} WHERE identity = ?1 AND {filter}
                            ORDER BY created_at DESC LIMIT ?3)"
                ),
                params![identity.column(), now.saturating_sub(kept_for) as i64, kept],
            )?;
        }
        connection.execute(
            "DELETE FROM kyber_base_keys WHERE identity = ?1
                AND kyber_id NOT IN (SELECT id FROM kyber_prekeys WHERE identity = ?1)",
            [identity.column()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use libsignal_protocol::{SignedPreKeyId, Timestamp};

    use super::*;
    use crate::fake_server::FakeServer;
    use crate::messages::now_millis;

    /// Our account with a number, whose keys the server ran out of.
    fn account() -> Account {
        let mut account = account::tests::sample(&IdentityKeyPair::generate(&mut rand::rng()));
        account.pni_identity =
            Some(IdentityKeyPair::generate(&mut rand::rng()).serialize().into_vec());
        account
    }

    /// How many keys of ours we have, of each kind.
    fn kept(store: &Store, identity: IdentityKind) -> [u32; 4] {
        [Kind::OneTime, Kind::Kyber, Kind::Signed, Kind::LastResort].map(|kind| {
            let (table, filter) = kind.table();
            store
                .connection()
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE identity = ?1 AND {filter}"),
                    [identity.column()],
                    |row| row.get(0),
                )
                .unwrap()
        })
    }

    #[tokio::test]
    async fn the_server_gets_new_keys_when_it_needs_them() {
        let store = Store::open_in_memory().unwrap();
        let server = FakeServer::default();
        let chat = server.connect();
        let account = account();
        let now = now_millis();
        assert_eq!(until_next_check(&store, now), 0);
        refresh(&chat, &store, &account, now).await.unwrap();
        let uploaded: Vec<String> = server.uploads().into_iter().map(|(whose, _)| whose).collect();
        assert_eq!(uploaded, ["aci", "pni"]);
        for identity in [IdentityKind::Aci, IdentityKind::Pni] {
            assert_eq!(kept(&store, identity), [BATCH, BATCH, 1, 1]);
            assert!(store.newest_key(identity, Kind::Signed).unwrap() >= now);
        }
        assert_eq!(until_next_check(&store, now), CHECK_INTERVAL);
        // Later than that was said with a wrong clock.
        assert_eq!(until_next_check(&store, now - DAY), 0);

        // It has enough, and the others are new.
        refresh(&chat, &store, &account, now).await.unwrap();
        assert_eq!(server.uploads().len(), 2);

        // A day and a half later only those are replaced.
        let later = now + ROTATION_AGE + HOUR;
        refresh(&chat, &store, &account, later).await.unwrap();
        let (whose, keys) = server.uploads().remove(2);
        assert_eq!(whose, "aci");
        assert!(keys.get("preKeys").is_none() && keys.get("pqPreKeys").is_none());
        assert!(keys.get("signedPreKey").is_some() && keys.get("pqLastResortPreKey").is_some());
        assert_eq!(kept(&store, IdentityKind::Aci), [BATCH, BATCH, 2, 2]);
    }

    #[tokio::test]
    async fn keys_stay_when_the_answer_to_their_upload_is_lost() {
        let store = Store::open_in_memory().unwrap();
        let server = FakeServer::default();
        let chat = server.connect();
        let account = account();
        let now = now_millis();
        server.refuse("keys", 503, &[]);
        refresh(&chat, &store, &account, now).await.unwrap_err();
        // The server may have them, so messages to them may come.
        assert_eq!(kept(&store, IdentityKind::Aci), [BATCH, BATCH, 1, 1]);
        assert_eq!(store.newest_key(IdentityKind::Aci, Kind::Signed).unwrap(), 0);
        assert_eq!(until_next_check(&store, now), RETRY_INTERVAL);

        // It hadn't, and gets others.
        server.accept("keys");
        refresh(&chat, &store, &account, now + RETRY_INTERVAL).await.unwrap();
        assert_eq!(kept(&store, IdentityKind::Aci), [2 * BATCH, 2 * BATCH, 2, 2]);
        assert!(store.newest_key(IdentityKind::Aci, Kind::Signed).unwrap() >= now);
        assert!(store.newest_key(IdentityKind::Aci, Kind::LastResort).unwrap() >= now);
    }

    #[tokio::test]
    async fn keys_the_server_turned_down_go() {
        let store = Store::open_in_memory().unwrap();
        let server = FakeServer::default();
        let chat = server.connect();
        let account = account();
        server.refuse("keys", 422, &[]);
        refresh(&chat, &store, &account, now_millis()).await.unwrap_err();
        assert_eq!(kept(&store, IdentityKind::Aci), [0; 4]);
    }

    #[tokio::test]
    async fn a_number_that_isnt_ours_is_noticed() {
        let store = Store::open_in_memory().unwrap();
        let server = FakeServer::default();
        let chat = server.connect();
        let mut account = account();
        // Its keys are refused, unlike when the server is just busy.
        for status in [403, 422, 503] {
            server.refuse("pni", status, &[]);
            let result = refresh(&chat, &store, &account, now_millis()).await;
            assert_eq!(matches!(result, Err(KeysError::NotOurNumber)), status != 503);
            assert_eq!(result.is_ok(), status == 503, "{result:?}");
        }

        let not_ours = async |account: &Account| match check_number(&chat, account).await {
            Ok(()) => false,
            Err(KeysError::NotOurNumber) => true,
            Err(error) => panic!("{error}"),
        };
        // Without one there's nothing to check.
        assert!(!not_ours(&account).await);
        let id = uuid::Uuid::from_bytes([1; 16]);
        let pni = Pni::from(id).service_id_string();
        account.pni = Some(pni.clone());
        assert!(not_ours(&account).await);
        let identity =
            IdentityKeyPair::try_from(account.pni_identity.as_deref().unwrap()).unwrap();
        server.set_pni(Some(id));
        server.register(&pni, identity, &[1, 2]);
        assert!(!not_ours(&account).await);
        // Another identity, and another number.
        server.register(&pni, IdentityKeyPair::generate(&mut rand::rng()), &[1]);
        assert!(not_ours(&account).await);
        server.register(&pni, identity, &[1, 2]);
        server.set_pni(Some(uuid::Uuid::from_bytes([2; 16])));
        assert!(not_ours(&account).await);
    }

    #[test]
    fn ids_skip_keys_we_have() {
        let store = Store::open_in_memory().unwrap();
        let record = PreKeyRecord::new(PreKeyId::from(5), &KeyPair::generate(&mut rand::rng()));
        store.save_one_time_prekey(IdentityKind::Aci, &record, 0).unwrap();
        store.put_item("next_prekey_id_aci", &4u32).unwrap();
        assert_eq!(
            store.next_key_ids(IdentityKind::Aci, Kind::OneTime, 3).unwrap(),
            [4, 6, 7]
        );
        assert_eq!(store.item::<u32>("next_prekey_id_aci").unwrap(), Some(8));

        store.put_item("next_prekey_id_aci", &MAX_KEY_ID).unwrap();
        assert_eq!(
            store.next_key_ids(IdentityKind::Aci, Kind::OneTime, 2).unwrap(),
            [MAX_KEY_ID, 1]
        );
    }

    #[test]
    fn replaced_keys_go_once_nobody_can_use_them() {
        let store = Store::open_in_memory().unwrap();
        let identity = IdentityKeyPair::generate(&mut rand::rng());
        let now = 100 * DAY;
        // Seven signed keys, one a day; the oldest two are past keeping.
        for day in 0..7u64 {
            let key_pair = KeyPair::generate(&mut rand::rng());
            let signature = identity
                .private_key()
                .calculate_signature(&key_pair.public_key.serialize(), &mut rand::rng())
                .unwrap();
            let created = now - (40 - day * 5) * DAY;
            let record = SignedPreKeyRecord::new(
                SignedPreKeyId::from(day as u32 + 1),
                Timestamp::from_epoch_millis(created),
                &key_pair,
                &signature,
            );
            store.save_signed_prekey(IdentityKind::Aci, &record).unwrap();
        }
        assert_eq!(store.newest_key(IdentityKind::Aci, Kind::Signed).unwrap(), now - 10 * DAY);
        store.remove_old_keys(IdentityKind::Aci, now).unwrap();
        let left: Vec<u32> = (1..=7)
            .filter(|&id| store.key_exists(IdentityKind::Aci, Kind::Signed, id).unwrap())
            .collect();
        assert_eq!(left, [3, 4, 5, 6, 7]);
        assert_eq!(store.newest_key(IdentityKind::Aci, Kind::LastResort).unwrap(), 0);
    }

    #[test]
    fn uploads_leave_out_what_isnt_new() {
        let upload = Upload {
            pre_keys: Some(vec![UploadPreKey {
                key_id: 7,
                public_key: "AQ==".into(),
            }]),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&upload).unwrap(),
            r#"{"preKeys":[{"keyId":7,"publicKey":"AQ=="}]}"#
        );
    }
}
