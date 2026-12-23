//! Our account: identities, credentials and registering as a linked device.
//! Mirrors `createAccount` in Signal-Desktop's `ts/textsecure/AccountManager.preload.ts`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http::{HeaderMap, Method};
use libsignal_core::{Aci, Pni};
use libsignal_protocol::{
    GenericSignedPreKey as _, IdentityKeyPair, KeyPair, KyberPreKeyId, KyberPreKeyRecord,
    PrivateKey, SignedPreKeyId, SignedPreKeyRecord, Timestamp, kem,
};
use rand::Rng as _;
use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::net::{self, NetError, Network};
use crate::proto;
use crate::provisioning::ProvisioningError;
use crate::store::{IdentityKind, Store, StoreError};
use crate::unlinking::Former;

const ACCOUNT_ITEM: &str = "account";

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("provisioning message is missing {0}")]
    Missing(&'static str),
    #[error("provisioning message has a bad {0}")]
    Invalid(&'static str),
    #[error("it's another account")]
    OtherAccount,
    #[error("the account has too many linked devices, remove one on the phone")]
    TooManyDevices,
    #[error("Signal doesn't take this version of Shingo anymore")]
    TooOld,
    #[error(transparent)]
    Provisioning(#[from] ProvisioningError),
    #[error(transparent)]
    Crypto(#[from] crypto::CryptoError),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error(transparent)]
    Curve(#[from] libsignal_core::curve::CurveError),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub(crate) mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(
            bytes: &Option<Vec<u8>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match bytes {
                Some(bytes) => super::serialize(bytes, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Vec<u8>>, D::Error> {
            Option::<String>::deserialize(deserializer)?
                .map(|text| STANDARD.decode(text).map_err(serde::de::Error::custom))
                .transpose()
        }
    }
}

/// Everything we need to act as our account, persisted as one item.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub aci: String,
    pub pni: Option<String>,
    pub number: Option<String>,
    pub device_id: u32,
    pub device_name: String,
    pub password: String,
    pub registration_id: u32,
    pub pni_registration_id: Option<u32>,
    #[serde(with = "base64_bytes")]
    pub aci_identity: Vec<u8>,
    #[serde(with = "base64_bytes::option", default)]
    pub pni_identity: Option<Vec<u8>>,
    #[serde(with = "base64_bytes")]
    pub profile_key: Vec<u8>,
    #[serde(with = "base64_bytes::option", default)]
    pub master_key: Option<Vec<u8>>,
    pub account_entropy_pool: Option<String>,
    #[serde(with = "base64_bytes::option", default)]
    pub media_root_backup_key: Option<Vec<u8>>,
    #[serde(with = "base64_bytes::option", default)]
    pub auth_credential_salt: Option<Vec<u8>>,
    pub read_receipts: bool,
}

/// Keys the phone sent, an encoded `Keys` sync, until `Shared` takes them
/// over.
pub const NEW_KEYS_ITEM: &str = "new_account_keys";

/// What came when the phone changed our number, until `Shared` takes it
/// over.
pub const NEW_NUMBER_ITEM: &str = "new_number";

/// Our new number and the identity that goes with it.
#[derive(Serialize, Deserialize)]
pub struct NewNumber {
    pub number: String,
    pub pni: String,
    #[serde(with = "base64_bytes")]
    pub identity: Vec<u8>,
    pub registration_id: u32,
}

/// A setting made on the phone, if we heard of it. They come from the
/// storage service, some from configuration syncs too.
fn setting<T: serde::de::DeserializeOwned>(store: &Store, item: &str) -> Option<T> {
    store.item(item).ok().flatten()
}

const READ_RECEIPTS_ITEM: &str = "read_receipts";

/// Whether we send read receipts, which first comes with linking, like
/// `read-receipt-setting` in Signal-Desktop.
pub fn read_receipts(store: &Store, account: &Account) -> bool {
    setting(store, READ_RECEIPTS_ITEM).unwrap_or(account.read_receipts)
}

pub fn set_read_receipts(store: &Store, enabled: bool) -> Result<(), StoreError> {
    store.put_item(READ_RECEIPTS_ITEM, &enabled)
}

const TYPING_INDICATORS_ITEM: &str = "typing_indicators";

/// Whether we show who's typing and say when we are, on until we hear
/// otherwise, like `typingIndicators` in Signal-Desktop.
pub fn typing_indicators(store: &Store) -> bool {
    setting(store, TYPING_INDICATORS_ITEM).unwrap_or(true)
}

pub fn set_typing_indicators(store: &Store, enabled: bool) -> Result<(), StoreError> {
    store.put_item(TYPING_INDICATORS_ITEM, &enabled)
}

const LINK_PREVIEWS_ITEM: &str = "link_previews";

/// Whether links we send get a preview, off until we hear of it, like
/// `linkPreviews` in Signal-Desktop.
pub fn link_previews(store: &Store) -> bool {
    setting(store, LINK_PREVIEWS_ITEM).unwrap_or_default()
}

pub fn set_link_previews(store: &Store, enabled: bool) -> Result<(), StoreError> {
    store.put_item(LINK_PREVIEWS_ITEM, &enabled)
}

pub(crate) const DEFAULT_TIMER_ITEM: &str = "default_timer";

/// The disappearing message timer of chats we start, in seconds, 0 for
/// none, like `universalExpireTimer` in Signal-Desktop.
pub fn default_timer(store: &Store) -> u32 {
    setting(store, DEFAULT_TIMER_ITEM).unwrap_or_default()
}

pub fn set_default_timer(store: &Store, seconds: u32) -> Result<(), StoreError> {
    store.put_item(DEFAULT_TIMER_ITEM, &seconds)
}

pub(crate) const REACTION_NOTIFICATIONS_ITEM: &str = "reaction_notifications";

/// Whether reactions to our messages notify, on until we hear otherwise,
/// like `reaction-notification` in Signal-Desktop.
pub fn reaction_notifications(store: &Store) -> bool {
    setting(store, REACTION_NOTIFICATIONS_ITEM).unwrap_or(true)
}

pub fn set_reaction_notifications(store: &Store, enabled: bool) -> Result<(), StoreError> {
    store.put_item(REACTION_NOTIFICATIONS_ITEM, &enabled)
}

impl Account {
    pub fn load(store: &Store) -> Result<Option<Self>, StoreError> {
        store.item(ACCOUNT_ITEM)
    }

    pub fn save(&self, store: &Store) -> Result<(), StoreError> {
        store.put_item(ACCOUNT_ITEM, self)
    }

    /// The account's keys as the phone sent them; those it left out are
    /// gone. Mirrors Signal-Desktop's `onKeysSync`.
    pub fn set_keys(&mut self, keys: proto::sync_message::Keys) {
        self.account_entropy_pool = keys.account_entropy_pool.filter(|pool| !pool.is_empty());
        self.master_key = keys.master.filter(|key| !key.is_empty());
        self.media_root_backup_key =
            keys.media_root_backup_key.filter(|key| !key.is_empty());
    }

    pub fn set_number(&mut self, new: NewNumber) {
        self.number = Some(new.number);
        self.pni = Some(new.pni);
        self.pni_identity = Some(new.identity);
        self.pni_registration_id = Some(new.registration_id);
    }

    /// The HTTP username: our ACI, plus the device ID for linked devices.
    pub fn username(&self) -> String {
        format!("{}.{}", self.aci, self.device_id)
    }
}

/// Key IDs are 24-bit and start at a random point, like the official apps.
pub(crate) fn random_key_id() -> u32 {
    rand::rng().random_range(1..0x00FF_FFFF)
}

fn now() -> Timestamp {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after 1970")
        .as_millis();
    Timestamp::from_epoch_millis(millis.try_into().expect("timestamp fits"))
}

#[derive(Deserialize)]
struct DevicesResponse {
    devices: Vec<DeviceResponse>,
}

#[derive(Deserialize)]
struct DeviceResponse {
    id: u32,
    /// Encrypted to our identity key, base64.
    #[serde(default)]
    name: Option<String>,
}

/// Our device's name as the server has it, which the phone can change;
/// like Signal-Desktop's fetchAndUpdateDeviceInfo. None when it has none.
pub async fn fetch_device_name(
    chat: &libsignal_bridge_types::net::chat::AuthenticatedChatConnection,
    account: &Account,
) -> Result<Option<String>, NetError> {
    let response: DevicesResponse = net::get_json(chat, "/v1/devices").await?;
    let Some(encrypted) = response
        .devices
        .into_iter()
        .find(|device| device.id == account.device_id)
        .and_then(|device| device.name)
        .and_then(|name| BASE64.decode(name).ok())
        .filter(|name| !name.is_empty())
    else {
        return Ok(None);
    };
    let identity = IdentityKeyPair::try_from(account.aci_identity.as_slice())
        .map_err(|_| NetError::Account("our identity key"))?;
    crypto::decrypt_device_name(&encrypted, identity.private_key())
        .map(Some)
        .map_err(|_| NetError::Account("our device name doesn't decrypt"))
}

pub(crate) fn generate_signed_prekey(identity: &IdentityKeyPair) -> Result<SignedPreKeyRecord, LinkError> {
    let mut rng = rand::rng();
    let key_pair = KeyPair::generate(&mut rng);
    let signature = identity
        .private_key()
        .calculate_signature(&key_pair.public_key.serialize(), &mut rng)?;
    Ok(SignedPreKeyRecord::new(
        SignedPreKeyId::from(random_key_id()),
        now(),
        &key_pair,
        &signature,
    ))
}

pub(crate) fn generate_last_resort_kyber_prekey(
    identity: &IdentityKeyPair,
) -> Result<KyberPreKeyRecord, LinkError> {
    Ok(KyberPreKeyRecord::generate(
        kem::KeyType::Kyber1024,
        KyberPreKeyId::from(random_key_id()),
        identity.private_key(),
    )?)
}

/// A signed key as the server takes it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UploadSignedPreKey {
    key_id: u32,
    public_key: String,
    signature: String,
}

impl UploadSignedPreKey {
    pub(crate) fn signed(record: &SignedPreKeyRecord) -> Result<Self, LinkError> {
        Ok(Self {
            key_id: record.id()?.into(),
            public_key: BASE64.encode(record.public_key()?.serialize()),
            signature: BASE64.encode(record.signature()?),
        })
    }

    pub(crate) fn kyber(record: &KyberPreKeyRecord) -> Result<Self, LinkError> {
        Ok(Self {
            key_id: record.id()?.into(),
            public_key: BASE64.encode(record.public_key()?.serialize()),
            signature: BASE64.encode(record.signature()?),
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    attachment_backfill: bool,
    spqr: bool,
    username_change_sync_message: bool,
    optional_phone_number: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountAttributes {
    fetches_messages: bool,
    name: String,
    registration_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pni_registration_id: Option<u32>,
    capabilities: Capabilities,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkDeviceRequest {
    verification_code: String,
    account_attributes: AccountAttributes,
    aci_signed_pre_key: UploadSignedPreKey,
    aci_pq_last_resort_pre_key: UploadSignedPreKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    pni_signed_pre_key: Option<UploadSignedPreKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pni_pq_last_resort_pre_key: Option<UploadSignedPreKey>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkDeviceResponse {
    uuid: String,
    pni: Option<String>,
    device_id: Option<u32>,
}

fn identity_from_private(bytes: &[u8]) -> Result<IdentityKeyPair, LinkError> {
    let private = PrivateKey::deserialize(bytes)?;
    Ok(IdentityKeyPair::try_from(private)?)
}

fn non_empty(bytes: Option<Vec<u8>>) -> Option<Vec<u8>> {
    bytes.filter(|bytes| !bytes.is_empty())
}

/// Registers this device with the account that provisioned us and stores
/// the resulting credentials and keys. With `keep`, what's here stays and
/// has to be of the same account; otherwise the phone's messages replace it.
pub async fn link_device(
    network: &Network,
    store: &Store,
    message: proto::ProvisionMessage,
    device_name: &str,
    keep: bool,
) -> Result<Account, LinkError> {
    let (request, linking) = prepare(message, device_name)?;
    let former = linking.former(store, keep)?;

    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        net::basic_auth(&linking.account.aci, &linking.account.password),
    );
    let connection = network.unauthenticated().await?;
    let response: Result<LinkDeviceResponse, NetError> =
        net::send_json(&connection, Method::PUT, "/v1/devices/link", headers, &request).await;
    use libsignal_bridge_types::net::chat::BridgeChatConnection as _;
    connection.disconnect().await;
    let response = response.map_err(|error| match error {
        // Like Signal-Desktop's `InstallScreenError`.
        NetError::Status { status: http::StatusCode::CONFLICT, .. } => LinkError::TooOld,
        NetError::Status { status: http::StatusCode::LENGTH_REQUIRED, .. } => {
            LinkError::TooManyDevices
        }
        error => error.into(),
    })?;
    linking.finish(store, response, former.as_ref())
}

/// A device on its way to being linked.
struct Linking {
    /// The server still picks the device id.
    account: Account,
    aci_keys: (SignedPreKeyRecord, KyberPreKeyRecord),
    pni_keys: Option<(SignedPreKeyRecord, KyberPreKeyRecord)>,
    /// What the phone encrypts its message history with, if it sends it.
    transfer_key: Option<Vec<u8>>,
}

impl Linking {
    /// The account whose chats are here, if they stay.
    fn former(&self, store: &Store, keep: bool) -> Result<Option<Former>, LinkError> {
        let Some(former) = Former::load(store)? else {
            return Ok(None);
        };
        let same = former.aci == self.account.aci;
        if keep && !same {
            return Err(LinkError::OtherAccount);
        }
        // Nothing comes in their place when the phone doesn't send its own.
        Ok((keep || (same && self.transfer_key.is_none())).then_some(former))
    }

    fn finish(
        self,
        store: &Store,
        response: LinkDeviceResponse,
        former: Option<&Former>,
    ) -> Result<Account, LinkError> {
        let mut account = self.account;
        if Aci::parse_from_service_id_string(&response.uuid)
            .is_none_or(|aci| aci.service_id_string() != account.aci)
        {
            return Err(LinkError::Invalid("aci in server response"));
        }
        if let (Some(ours), Some(theirs)) = (&account.pni, response.pni.as_deref())
            && !uuid::Uuid::parse_str(theirs)
                .is_ok_and(|theirs| Pni::from(theirs).service_id_string() == *ours)
        {
            return Err(LinkError::Invalid("pni in server response"));
        }
        account.device_id = response.device_id.unwrap_or(1);

        match former {
            Some(former) => store.forget_device(former)?,
            None => store.clear()?,
        }
        // Before the account, so that we can't start without the messages
        // the phone is about to send.
        crate::transfer::discard(store)?;
        if let Some(key) = self.transfer_key.filter(|_| former.is_none()) {
            crate::transfer::Pending::new(key).save(store)?;
        }
        let (signed, kyber) = &self.aci_keys;
        store.save_signed_prekey(IdentityKind::Aci, signed)?;
        store.save_kyber_prekey(IdentityKind::Aci, kyber, true)?;
        if let Some((signed, kyber)) = &self.pni_keys {
            store.save_signed_prekey(IdentityKind::Pni, signed)?;
            store.save_kyber_prekey(IdentityKind::Pni, kyber, true)?;
        }
        account.save(store)?;
        Former::remove(store)?;
        log::info!("linked as device {}", account.device_id);
        Ok(account)
    }
}

/// What to register with, from what the phone sent.
fn prepare(
    message: proto::ProvisionMessage,
    device_name: &str,
) -> Result<(LinkDeviceRequest, Linking), LinkError> {
    let aci = match message.aci_binary.as_deref() {
        Some(bytes) if !bytes.is_empty() => Aci::from_uuid_bytes(
            bytes.try_into().map_err(|_| LinkError::Invalid("aci"))?,
        ),
        _ => Aci::parse_from_service_id_string(
            message.aci.as_deref().ok_or(LinkError::Missing("aci"))?,
        )
        .ok_or(LinkError::Invalid("aci"))?,
    };
    let pni = match message.pni_binary.as_deref() {
        Some(bytes) if !bytes.is_empty() => Some(Pni::from_uuid_bytes(
            bytes.try_into().map_err(|_| LinkError::Invalid("pni"))?,
        )),
        _ => message
            .pni
            .as_deref()
            .filter(|pni| !pni.is_empty())
            .map(|pni| uuid::Uuid::parse_str(pni).map(Pni::from))
            .transpose()
            .map_err(|_| LinkError::Invalid("pni"))?,
    };
    let provisioning_code = message
        .provisioning_code
        .clone()
        .ok_or(LinkError::Missing("provisioning code"))?;
    let profile_key = non_empty(message.profile_key.clone()).ok_or(LinkError::Missing("profile key"))?;
    let master_key = non_empty(message.master_key.clone());
    let account_entropy_pool = message.account_entropy_pool.clone().filter(|aep| !aep.is_empty());
    if master_key.is_none() && account_entropy_pool.is_none() {
        return Err(LinkError::Missing("master key"));
    }

    let aci_identity = identity_from_private(
        message
            .aci_identity_key_private
            .as_deref()
            .ok_or(LinkError::Missing("aci identity"))?,
    )?;
    let pni_identity = non_empty(message.pni_identity_key_private.clone())
        .map(|bytes| identity_from_private(&bytes))
        .transpose()?;
    if pni.is_some() != pni_identity.is_some() {
        return Err(LinkError::Invalid("pni identity"));
    }

    let (registration_id, pni_registration_id, password) = {
        let mut rng = rand::rng();
        let mut password = [0u8; 16];
        rng.fill(&mut password);
        let mut password = BASE64.encode(password);
        password.truncate(password.len() - 2);
        (
            rng.random_range(1..16383),
            pni.map(|_| rng.random_range(1..16383)),
            password,
        )
    };

    let aci_signed = generate_signed_prekey(&aci_identity)?;
    let aci_kyber = generate_last_resort_kyber_prekey(&aci_identity)?;
    let pni_keys = pni_identity
        .as_ref()
        .map(|identity| {
            Ok::<_, LinkError>((
                generate_signed_prekey(identity)?,
                generate_last_resort_kyber_prekey(identity)?,
            ))
        })
        .transpose()?;

    let request = LinkDeviceRequest {
        verification_code: provisioning_code,
        account_attributes: AccountAttributes {
            fetches_messages: true,
            name: BASE64.encode(crypto::encrypt_device_name(
                device_name,
                aci_identity.public_key(),
            )?),
            registration_id,
            pni_registration_id,
            capabilities: Capabilities {
                attachment_backfill: false,
                spqr: true,
                username_change_sync_message: true,
                optional_phone_number: pni.is_none(),
            },
        },
        aci_signed_pre_key: UploadSignedPreKey::signed(&aci_signed)?,
        aci_pq_last_resort_pre_key: UploadSignedPreKey::kyber(&aci_kyber)?,
        pni_signed_pre_key: pni_keys
            .as_ref()
            .map(|(signed, _)| UploadSignedPreKey::signed(signed))
            .transpose()?,
        pni_pq_last_resort_pre_key: pni_keys
            .as_ref()
            .map(|(_, kyber)| UploadSignedPreKey::kyber(kyber))
            .transpose()?,
    };

    let account = Account {
        aci: aci.service_id_string(),
        pni: pni.map(|pni| pni.service_id_string()),
        number: message.number.clone().filter(|number| !number.is_empty()),
        device_id: 1,
        device_name: device_name.to_owned(),
        password,
        registration_id,
        pni_registration_id,
        aci_identity: aci_identity.serialize().into_vec(),
        pni_identity: pni_identity.map(|identity| identity.serialize().into_vec()),
        profile_key,
        master_key,
        account_entropy_pool,
        media_root_backup_key: non_empty(message.media_root_backup_key.clone()),
        auth_credential_salt: non_empty(message.auth_credential_salt.clone()),
        read_receipts: message.read_receipts.unwrap_or(false),
    };
    let linking = Linking {
        account,
        aci_keys: (aci_signed, aci_kyber),
        pni_keys,
        transfer_key: non_empty(message.ephemeral_backup_key.clone()),
    };
    Ok((request, linking))
}

/// Takes this device off the account, like Signal-Desktop's `unlink`
/// when linking is canceled.
pub async fn unlink(network: &Network, account: &Account) -> Result<(), NetError> {
    use libsignal_bridge_types::net::chat::BridgeChatConnection as _;
    let connection = network.authenticated(account).await?;
    let request = libsignal_net::chat::Request {
        method: Method::DELETE,
        path: format!("/v1/devices/{}", account.device_id)
            .parse()
            .expect("valid request path"),
        headers: HeaderMap::new(),
        body: None,
    };
    let response = connection
        .send(request, std::time::Duration::from_secs(30))
        .await;
    connection.disconnect().await;
    let response = response?;
    if !response.status.is_success() {
        return Err(NetError::Status {
            status: response.status,
            body: response.body,
        });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::messages::ConversationKind;

    pub fn sample(identity: &IdentityKeyPair) -> Account {
        Account {
            aci: Aci::from(uuid::Uuid::from_bytes(rand::random())).service_id_string(),
            pni: None,
            number: None,
            device_id: 2,
            device_name: "test".into(),
            password: "password".into(),
            registration_id: 1234,
            pni_registration_id: None,
            aci_identity: identity.serialize().into_vec(),
            pni_identity: None,
            profile_key: vec![0; 32],
            master_key: None,
            account_entropy_pool: None,
            media_root_backup_key: None,
            auth_credential_salt: None,
            read_receipts: false,
        }
    }

    #[test]
    fn account_survives_storage() {
        let store = Store::open_in_memory().unwrap();
        let identity = IdentityKeyPair::generate(&mut rand::rng());
        let mut account = sample(&identity);
        account.master_key = Some(vec![1; 32]);
        account.save(&store).unwrap();
        let loaded = Account::load(&store).unwrap().unwrap();
        assert_eq!(loaded.aci, account.aci);
        assert_eq!(loaded.aci_identity, account.aci_identity);
        assert_eq!(loaded.master_key, account.master_key);
        assert_eq!(loaded.pni_identity, None);
        assert_eq!(loaded.username(), format!("{}.2", account.aci));
    }

    #[test]
    fn linked_again_the_chats_of_the_account_stay() {
        let store = Store::open_in_memory().unwrap();
        let link = |id: u8, keep, transfer: bool| {
            let aci = Aci::from(uuid::Uuid::from_bytes([id; 16]));
            let identity = IdentityKeyPair::generate(&mut rand::rng());
            let message = proto::ProvisionMessage {
                aci: Some(aci.service_id_string()),
                aci_identity_key_private: Some(identity.private_key().serialize().to_vec()),
                provisioning_code: Some("code".into()),
                profile_key: Some(vec![1; 32]),
                master_key: Some(vec![2; 32]),
                ephemeral_backup_key: transfer.then(|| vec![3; 32]),
                ..Default::default()
            };
            let (_, linking) = prepare(message, "desktop")?;
            let former = linking.former(&store, keep)?;
            let response = LinkDeviceResponse {
                uuid: aci.service_id_string(),
                pni: None,
                device_id: Some(3),
            };
            linking.finish(&store, response, former.as_ref())
        };
        let transfers = || crate::transfer::Pending::load(&store).unwrap().is_some();
        let chats = || store.conversations().unwrap().len();

        let account = link(1, false, true).unwrap();
        assert!(transfers());
        store.ensure_conversation("alice", ConversationKind::Direct).unwrap();
        store.forget_device(&Former::from(&account)).unwrap();
        assert!(Account::load(&store).unwrap().is_none());

        // Another account isn't let in where these chats are.
        assert!(matches!(link(2, true, true), Err(LinkError::OtherAccount)));
        assert_eq!(chats(), 1);
        assert_eq!(Former::load(&store).unwrap(), Some(Former::from(&account)));

        // The phone's messages were to replace them, but it sends none.
        for (keep, transfer) in [(true, true), (false, false)] {
            let account = link(1, keep, transfer).unwrap();
            assert_eq!((account.device_id, chats()), (3, 1));
            assert!(Account::load(&store).unwrap().is_some());
            assert!(Former::load(&store).unwrap().is_none());
            assert!(!transfers());
            store.forget_device(&Former::from(&account)).unwrap();
        }

        link(1, false, true).unwrap();
        assert_eq!(chats(), 0);
        assert!(transfers());
        assert!(Former::load(&store).unwrap().is_none());

        // Another account's never stay.
        store.ensure_conversation("alice", ConversationKind::Direct).unwrap();
        store.forget_device(&Former::from(&account)).unwrap();
        link(2, false, false).unwrap();
        assert_eq!(chats(), 0);
        assert!(Former::load(&store).unwrap().is_none());
    }
}
