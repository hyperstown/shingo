//! Signal groups. A group's state lives encrypted on the storage service;
//! members read it with zero-knowledge auth credentials from the chat
//! server, and decrypt it with keys derived from the group's master key.
//! Mirrors Signal-Desktop's `ts/groups.preload.ts` and
//! `ts/services/groupCredentialFetcher.preload.ts`.

use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::{Aci, Pni, ServiceId};
use libsignal_net::chat::Request;
use prost::Message as _;
use serde::{Deserialize, Serialize};
use zkgroup::auth::{AuthCredentialWithPni, AuthCredentialWithPniResponse};
use zkgroup::groups::{GroupMasterKey, GroupSecretParams, ProfileKeyCiphertext, UuidCiphertext};
use zkgroup::profiles::{
    ExpiringProfileKeyCredential, ExpiringProfileKeyCredentialResponse, ProfileKey,
};
use zkgroup::call_links::{CallLinkAuthCredential, CallLinkAuthCredentialResponse};
use zkgroup::generic_server_params::GenericServerPublicParams;
use zkgroup::ServerPublicParams;

use crate::account::Account;
use crate::https;
use crate::proto::{self, access_control, group_attribute_blob, member};
use crate::store::{Store, StoreError};

/// zkgroup parameters of Signal's production servers, from
/// Signal-Desktop's `config/production.json`.
const SERVER_PUBLIC_PARAMS: &str = "AMhf5ywVwITZMsff/eCyudZx9JDmkkkbV6PInzG4p8x3VqVJSFiMvnvlEKWuRob/1eaIetR31IYeAbm0NdOuHH8Qi+Rexi1wLlpzIo1gstHWBfZzy1+qHRV5A4TqPp15YzBPm0WSggW6PbSn+F4lf57VCnHF7p8SvzAA2ZZJPYJURt8X7bbg+H3i+PEjH9DXItNEqs2sNcug37xZQDLm7X36nOoGPs54XsEGzPdEV+itQNGUFEjY6X9Uv+Acuks7NpyGvCoKxGwgKgE5XyJ+nNKlyHHOLb6N1NuHyBrZrgtY/JYJHRooo5CEqYKBqdFnmbTVGEkCvJKxLnjwKWf+fEPoWeQFj5ObDjcKMZf2Jm2Ae69x+ikU5gBXsRmoF94GXTLfN0/vLt98KDPnxwAQL9j5V1jGOY8jQl6MLxEs56cwXN0dqCnImzVH3TZT1cJ8SW1BRX6qIVxEzjsSGx3yxF3suAilPMqGRp4ffyopjMD1JXiKR2RwLKzizUe5e8XyGOy9fplzhw3jVzTRyUZTRSZKkMLWcQ/gv0E4aONNqs4P+NameAZYOD12qRkxosQQP5uux6B2nRyZ7sAV54DgFyLiRcq1FvwKw2EPQdk4HDoePrO/RNUbyNddnM/mMgj4FW65xCoT1LmjrIjsv/Ggdlx46ueczhMgtBunx1/w8k8V+l8LVZ8gAT6wkU5J+DPQalQguMg12Jzug3q4TbdHiGCmD9EunCwOmsLuLJkz6EcSYXtrlDEnAM+hicw7iergYLLlMXpfTdGxJCWJmP4zqUFeTTmsmhsjGBt7NiEB/9pFFEB3pSbf4iiUukw63Eo8Aqnf4iwob6X1QviCWuc8t0LUlT9vALgh/f2DPVOOmR0RW6bgRvc7DSF20V/omg+YBw==";

const CREDENTIALS_ITEM: &str = "group_credentials";
const CALL_LINK_CREDENTIALS_ITEM: &str = "call_link_credentials";
/// Signal's production GenericServerPublicParams, from Signal-Desktop's
/// config/production.json, for call links.
const GENERIC_SERVER_PUBLIC_PARAMS: &str = "AeCO67P9mIv1yUHkdeZ9JF789GDbox61GvTqq3S4kYc1ADUWxWHQygU390tv1oRWt9WjkdZlU7mKkifF59ftjE+2ZlMmxns6I+ySiLpR8FEmfu+TGpVp3zYTjNV93obJJTyBCCsSHVETCyQRbKdCyb5TMa6LGrvcZaX0Q/VAavhuNA/m4kSiRMgSnYrUjGhVekdDnF+7xioo4wvFnxjIDh7uJQrYOWD6MloNGX7St5gbysTuQQ7i/HI38b9V8x8mKazuDSXxB//BKGZx/XHkK8cHX+QK1MPxYUVM1/CBI5oW";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
/// Credentials are requested for today and the next six days.
const CREDENTIAL_DAYS: u64 = 7;
const MAX_GROUP_SIZE: usize = 4 * 1024 * 1024;
const MAX_AVATAR_SIZE: usize = 10 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum GroupError {
    #[error("we are not a member of this group")]
    NotMember,
    /// Someone changed the group first: fetch it and try again.
    #[error("the group changed meanwhile")]
    Conflict,
    #[error("the group doesn't let us make this change")]
    NotAllowed,
    /// An admin removed us: no joining through the link.
    #[error("banned from the group link")]
    Banned,
    #[error("the group was ended")]
    Ended,
    #[error("group not found")]
    NotFound,
    #[error("server: {0}")]
    Server(String),
    #[error("group data doesn't decrypt: {0}")]
    Malformed(&'static str),
    #[error(transparent)]
    Https(#[from] https::HttpsError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, GroupError>;

pub(crate) fn generic_server_public_params() -> &'static GenericServerPublicParams {
    static PARAMS: OnceLock<GenericServerPublicParams> = OnceLock::new();
    PARAMS.get_or_init(|| {
        let bytes = BASE64.decode(GENERIC_SERVER_PUBLIC_PARAMS).expect("valid base64");
        GenericServerPublicParams::try_from(bytes.as_slice()).expect("valid generic server params")
    })
}

pub(crate) fn server_public_params() -> &'static ServerPublicParams {
    static PARAMS: OnceLock<ServerPublicParams> = OnceLock::new();
    PARAMS.get_or_init(|| {
        let bytes = BASE64.decode(SERVER_PUBLIC_PARAMS).expect("valid base64");
        zkgroup::deserialize(&bytes).expect("valid server params")
    })
}

pub fn secret_params(master_key: &[u8]) -> Option<GroupSecretParams> {
    let master_key: [u8; 32] = master_key.try_into().ok()?;
    Some(GroupSecretParams::derive_from_master_key(GroupMasterKey::new(
        master_key,
    )))
}

/// Our conversation id for a group: "group:" and the base64 group id.
pub fn conversation_id(secret: &GroupSecretParams) -> String {
    conversation_id_of(&secret.get_group_identifier())
}

pub fn conversation_id_of(group_id: &[u8]) -> String {
    format!("group:{}", BASE64.encode(group_id))
}

fn random() -> [u8; 32] {
    rand::random()
}

fn decrypt_blob(secret: &GroupSecretParams, blob: &[u8]) -> Option<group_attribute_blob::Content> {
    if blob.is_empty() {
        return None;
    }
    let plaintext = secret.decrypt_blob_with_padding(blob).ok()?;
    proto::GroupAttributeBlob::decode(plaintext.as_slice())
        .ok()?
        .content
}

fn decrypt_service_id(secret: &GroupSecretParams, ciphertext: &[u8]) -> Option<ServiceId> {
    let ciphertext: UuidCiphertext = zkgroup::deserialize(ciphertext).ok()?;
    secret.decrypt_service_id(ciphertext).ok()
}

fn decrypt_aci(secret: &GroupSecretParams, ciphertext: &[u8]) -> Option<Aci> {
    match decrypt_service_id(secret, ciphertext)? {
        ServiceId::Aci(aci) => Some(aci),
        ServiceId::Pni(_) => None,
    }
}

pub struct Member {
    pub aci: Aci,
    pub admin: bool,
    pub profile_key: [u8; 32],
}

/// Someone invited who hasn't accepted yet: by their ACI, or by their
/// PNI when they were invited by phone number.
pub struct Invited {
    pub service_id: ServiceId,
    pub added_by: Option<Aci>,
    /// Milliseconds.
    pub timestamp: u64,
}

/// Someone removed from the group, who can't join through its link.
pub struct Banned {
    pub service_id: ServiceId,
    pub timestamp: u64,
}

/// Someone who asked to join through the group link.
pub struct Requesting {
    pub aci: Aci,
    pub profile_key: [u8; 32],
    pub timestamp: u64,
}

/// Who may do something in a group, Groups.proto's AccessRequired.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Unknown,
    Any,
    Member,
    Admin,
    Nobody,
}

impl Access {
    fn from_proto(value: i32) -> Self {
        match access_control::AccessRequired::try_from(value) {
            Ok(access_control::AccessRequired::Any) => Self::Any,
            Ok(access_control::AccessRequired::Member) => Self::Member,
            Ok(access_control::AccessRequired::Administrator) => Self::Admin,
            Ok(access_control::AccessRequired::Unsatisfiable) => Self::Nobody,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn column(self) -> i64 {
        match self {
            Self::Unknown => 0,
            Self::Any => 1,
            Self::Member => 2,
            Self::Admin => 3,
            Self::Nobody => 4,
        }
    }

    pub(crate) fn from_column(value: i64) -> Self {
        match value {
            1 => Self::Any,
            2 => Self::Member,
            3 => Self::Admin,
            4 => Self::Nobody,
            _ => Self::Unknown,
        }
    }

    fn to_proto(self) -> access_control::AccessRequired {
        match self {
            Self::Unknown => access_control::AccessRequired::Unknown,
            Self::Any => access_control::AccessRequired::Any,
            Self::Member => access_control::AccessRequired::Member,
            Self::Admin => access_control::AccessRequired::Administrator,
            Self::Nobody => access_control::AccessRequired::Unsatisfiable,
        }
    }

    /// Whether a member, an admin if `admin`, has it.
    pub fn allows(self, admin: bool) -> bool {
        match self {
            Self::Any | Self::Member => true,
            Self::Admin => admin,
            Self::Unknown | Self::Nobody => false,
        }
    }
}

/// A group as the server has it, decrypted.
#[derive(Default)]
pub struct GroupState {
    pub revision: u32,
    pub title: String,
    pub description: Option<String>,
    /// CDN 0 key of the encrypted avatar.
    pub avatar: Option<String>,
    pub timer: u32,
    pub members: Vec<Member>,
    pub invited: Vec<Invited>,
    pub requesting: Vec<Requesting>,
    pub banned: Vec<Banned>,
    /// Who may change the name, avatar, description and timer.
    pub attributes_access: Access,
    /// Who may add members.
    pub members_access: Access,
    /// Who may join through the group link: Any joins right away, Admin
    /// asks the admins first, Nobody means the link is off.
    pub link_access: Access,
    pub invite_link_password: Vec<u8>,
    pub announcements_only: bool,
    /// An admin ended it: nobody writes there anymore, or changes it.
    pub ended: bool,
    /// The server's group send endorsements for the members, as it sent
    /// them; empty when it sent none.
    pub endorsements: Vec<u8>,
}

fn decrypt_state(secret: &GroupSecretParams, group: proto::Group) -> GroupState {
    let title = match decrypt_blob(secret, &group.title) {
        Some(group_attribute_blob::Content::Title(title)) => title,
        _ => String::new(),
    };
    let description = match decrypt_blob(secret, &group.description) {
        Some(group_attribute_blob::Content::DescriptionText(text)) => Some(text),
        _ => None,
    };
    let timer = match decrypt_blob(secret, &group.disappearing_messages_timer) {
        Some(group_attribute_blob::Content::DisappearingMessagesDuration(seconds)) => seconds,
        _ => 0,
    };
    let members = group
        .members
        .iter()
        .filter_map(|member| {
            let Some(aci) = decrypt_aci(secret, &member.user_id) else {
                log::warn!("dropping a group member whose id doesn't decrypt");
                return None;
            };
            let ciphertext: ProfileKeyCiphertext = zkgroup::deserialize(&member.profile_key).ok()?;
            let profile_key = secret.decrypt_profile_key(ciphertext, aci).ok()?;
            Some(Member {
                aci,
                admin: member.role() == member::Role::Administrator,
                profile_key: profile_key.get_bytes(),
            })
        })
        .collect();
    let invited = group
        .members_pending_profile_key
        .iter()
        .filter_map(|pending| {
            let member = pending.member.as_ref()?;
            Some(Invited {
                service_id: decrypt_service_id(secret, &member.user_id)?,
                added_by: decrypt_aci(secret, &pending.added_by_user_id),
                timestamp: pending.timestamp,
            })
        })
        .collect();
    let requesting = group
        .members_pending_admin_approval
        .iter()
        .filter_map(|requesting| {
            let aci = decrypt_aci(secret, &requesting.user_id)?;
            let ciphertext: ProfileKeyCiphertext =
                zkgroup::deserialize(&requesting.profile_key).ok()?;
            let profile_key = secret.decrypt_profile_key(ciphertext, aci).ok()?;
            Some(Requesting {
                aci,
                profile_key: profile_key.get_bytes(),
                timestamp: requesting.timestamp,
            })
        })
        .collect();
    let banned = group
        .members_banned
        .iter()
        .filter_map(|banned| {
            Some(Banned {
                service_id: decrypt_service_id(secret, &banned.user_id)?,
                timestamp: banned.timestamp,
            })
        })
        .collect();
    let access = group.access_control.unwrap_or_default();
    GroupState {
        revision: group.version,
        title,
        description,
        avatar: Some(group.avatar_url).filter(|url| !url.is_empty()),
        timer,
        members,
        invited,
        requesting,
        banned,
        attributes_access: Access::from_proto(access.attributes),
        members_access: Access::from_proto(access.members),
        link_access: Access::from_proto(access.add_from_invite_link),
        invite_link_password: group.invite_link_password,
        announcements_only: group.announcements_only,
        ended: group.terminated,
        endorsements: Vec::new(),
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCredential {
    /// Day-aligned, in seconds.
    redemption_time: u64,
    #[serde(with = "serde_bytes")]
    credential: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerCredential {
    credential: String,
    redemption_time: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialsResponse {
    credentials: Vec<ServerCredential>,
    #[serde(default)]
    call_link_auth_credentials: Vec<ServerCredential>,
    pni: Option<String>,
}

fn today() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    now - now % SECONDS_PER_DAY
}

/// Our number changed, whose identity is in the credentials.
pub fn forget_credentials(store: &Store) -> std::result::Result<(), StoreError> {
    store.remove_item(CREDENTIALS_ITEM)
}

/// Today's auth credential, from the cache or freshly fetched for a week.
async fn auth_credential(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
) -> Result<AuthCredentialWithPni> {
    let today = today();
    let cached = |store: &Store| -> Result<Option<AuthCredentialWithPni>> {
        let cached: Vec<StoredCredential> = store.item(CREDENTIALS_ITEM)?.unwrap_or_default();
        Ok(cached
            .iter()
            .find(|stored| stored.redemption_time == today)
            .and_then(|stored| AuthCredentialWithPni::new(&stored.credential).ok()))
    };
    if let Some(credential) = cached(store)? {
        return Ok(credential);
    }
    fetch_credentials(chat, store, account, today).await?;
    cached(store)?.ok_or(GroupError::Server("no credential for today".into()))
}

/// Today's call link auth credential with its day, which comes with the
/// group credentials; mirrors Signal-Desktop's
/// `getCheckedCallLinkAuthCredentialsForToday`.
pub async fn call_link_credential(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
) -> Result<(CallLinkAuthCredential, u64)> {
    let today = today();
    let cached = |store: &Store| -> Result<Option<CallLinkAuthCredential>> {
        let cached: Vec<StoredCredential> =
            store.item(CALL_LINK_CREDENTIALS_ITEM)?.unwrap_or_default();
        Ok(cached
            .iter()
            .find(|stored| stored.redemption_time == today)
            .and_then(|stored| zkgroup::deserialize(&stored.credential).ok()))
    };
    if let Some(credential) = cached(store)? {
        return Ok((credential, today));
    }
    fetch_credentials(chat, store, account, today).await?;
    let credential =
        cached(store)?.ok_or(GroupError::Server("no call link credential for today".into()))?;
    Ok((credential, today))
}

/// Fetches a week of group and call link credentials and keeps them.
async fn fetch_credentials(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    today: u64,
) -> Result<()> {
    let path = format!(
        "/v1/certificate/auth/group?redemptionStartSeconds={today}&redemptionEndSeconds={}\
         &v101=true&zkcCredential=true",
        today + (CREDENTIAL_DAYS - 1) * SECONDS_PER_DAY,
    );
    let response = chat
        .send(
            Request {
                method: Method::GET,
                path: path.parse().expect("valid path"),
                headers: HeaderMap::new(),
                body: None,
            },
            REQUEST_TIMEOUT,
        )
        .await
        .map_err(|error| GroupError::Server(error.to_string()))?;
    if !response.status.is_success() {
        return Err(GroupError::Server(format!("credentials: {}", response.status)));
    }
    let parsed: CredentialsResponse =
        serde_json::from_slice(response.body.as_deref().unwrap_or_default())
            .map_err(|error| GroupError::Server(error.to_string()))?;

    let aci = Aci::parse_from_service_id_string(&account.aci).ok_or(GroupError::Malformed("ACI"))?;
    let pni = parsed
        .pni
        .as_deref()
        .and_then(|pni| uuid::Uuid::parse_str(pni).ok())
        .map(Pni::from)
        .or_else(|| account.pni.as_deref().and_then(Pni::parse_from_service_id_string))
        .ok_or(GroupError::Malformed("PNI"))?;
    let mut stored = Vec::new();
    for credential in parsed.credentials {
        let Some(bytes) = crate::encoding::decode_base64(&credential.credential) else {
            continue;
        };
        let received = AuthCredentialWithPniResponse::new(&bytes)
            .map_err(|_| GroupError::Malformed("credential response"))?
            .receive(
                server_public_params(),
                aci,
                pni,
                zkgroup::Timestamp::from_epoch_seconds(credential.redemption_time),
            )
            .map_err(|_| GroupError::Malformed("credential"))?;
        stored.push(StoredCredential {
            redemption_time: credential.redemption_time,
            credential: zkgroup::serialize(&received),
        });
    }
    store.put_item(CREDENTIALS_ITEM, &stored)?;

    let mut call_links = Vec::new();
    for credential in parsed.call_link_auth_credentials {
        let Some(response) = crate::encoding::decode_base64(&credential.credential)
            .and_then(|bytes| zkgroup::deserialize::<CallLinkAuthCredentialResponse>(&bytes).ok())
        else {
            continue;
        };
        let Ok(received) = response.receive(
            aci,
            zkgroup::Timestamp::from_epoch_seconds(credential.redemption_time),
            generic_server_public_params(),
        ) else {
            log::warn!("a call link credential didn't verify");
            continue;
        };
        call_links.push(StoredCredential {
            redemption_time: credential.redemption_time,
            credential: zkgroup::serialize(&received),
        });
    }
    store.put_item(CALL_LINK_CREDENTIALS_ITEM, &call_links)?;
    Ok(())
}

fn group_auth(
    secret: &GroupSecretParams,
    credential: &AuthCredentialWithPni,
) -> HeaderValue {
    let presentation = credential.present(server_public_params(), secret, random());
    crate::net::basic_auth(
        &hex::encode(zkgroup::serialize(&secret.get_public_params())),
        &hex::encode(zkgroup::serialize(&presentation)),
    )
}

/// Fetches and decrypts the current state of a group we are a member of.
pub async fn fetch(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    secret: &GroupSecretParams,
) -> Result<GroupState> {
    let credential = auth_credential(chat, store, account).await?;
    let mut request = https::Request::get(https::STORAGE_HOST, "/v2/groups/", MAX_GROUP_SIZE);
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(secret, &credential));
    request.headers.insert(
        http::header::ACCEPT,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    match response.status {
        StatusCode::FORBIDDEN => return Err(GroupError::NotMember),
        StatusCode::NOT_FOUND => return Err(GroupError::NotFound),
        status if !status.is_success() => {
            return Err(GroupError::Server(format!("group: {status}")));
        }
        _ => {}
    }
    let response = proto::GroupResponse::decode(response.body.as_slice())
        .map_err(|_| GroupError::Malformed("group response"))?;
    let group = response.group.ok_or(GroupError::Malformed("group response"))?;
    Ok(GroupState {
        endorsements: response.group_send_endorsements_response,
        ..decrypt_state(secret, group)
    })
}

/// What an invite link shows of a group before joining it.
pub struct JoinInfo {
    pub title: String,
    pub description: Option<String>,
    pub member_count: u32,
    /// The decrypted avatar, if it has one and it downloaded.
    pub avatar: Option<Vec<u8>>,
    pub revision: u32,
    /// Any joins right away, Admin asks the admins, Nobody can't join.
    pub link_access: Access,
    /// We asked to join already.
    pub requested: bool,
}

/// Fetches what a group's invite link shows, with the link's password;
/// mirrors Signal-Desktop's `getPreJoinGroupInfo`.
pub async fn join_info(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    master_key: &[u8],
    password: &[u8],
) -> Result<JoinInfo> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    let secret = secret_params(master_key).ok_or(GroupError::Malformed("master key"))?;
    let credential = auth_credential(chat, store, account).await?;
    let path = format!("/v2/groups/join/{}", URL_SAFE_NO_PAD.encode(password));
    let mut request = https::Request::get(https::STORAGE_HOST, &path, MAX_GROUP_SIZE);
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(&secret, &credential));
    request.headers.insert(
        http::header::ACCEPT,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    match response.status {
        StatusCode::FORBIDDEN if response.headers.contains_key("x-signal-forbidden-reason") => {
            return Err(GroupError::Banned);
        }
        StatusCode::FORBIDDEN => return Err(GroupError::NotMember),
        StatusCode::NOT_FOUND => return Err(GroupError::NotFound),
        StatusCode::LOCKED => return Err(GroupError::Ended),
        status if !status.is_success() => {
            return Err(GroupError::Server(format!("group join info: {status}")));
        }
        _ => {}
    }
    let info = proto::GroupJoinInfo::decode(response.body.as_slice())
        .map_err(|_| GroupError::Malformed("group join info"))?;
    let title = match decrypt_blob(&secret, &info.title) {
        Some(group_attribute_blob::Content::Title(title)) => title,
        _ => String::new(),
    };
    let description = match decrypt_blob(&secret, &info.description) {
        Some(group_attribute_blob::Content::DescriptionText(text)) => Some(text),
        _ => None,
    };
    let avatar = if info.avatar.is_empty() {
        None
    } else {
        download_avatar(&secret, &info.avatar)
            .await
            .inspect_err(|error| log::warn!("can't get the avatar of a group link: {error}"))
            .ok()
    };
    Ok(JoinInfo {
        title,
        description,
        member_count: info.member_count,
        avatar,
        revision: info.version,
        link_access: Access::from_proto(info.add_from_invite_link),
        requested: info.pending_admin_approval,
    })
}

/// The token that proves to the call server we're in the group, from
/// /v2/groups/token; mirrors Signal-Desktop's `fetchMembershipProof`.
pub async fn call_token(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    secret: &GroupSecretParams,
) -> Result<String> {
    let credential = auth_credential(chat, store, account).await?;
    let mut request = https::Request::get(https::STORAGE_HOST, "/v2/groups/token", MAX_GROUP_SIZE);
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(secret, &credential));
    request.headers.insert(
        http::header::ACCEPT,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    match response.status {
        StatusCode::FORBIDDEN => return Err(GroupError::NotMember),
        status if !status.is_success() => {
            return Err(GroupError::Server(format!("group call token: {status}")));
        }
        _ => {}
    }
    proto::ExternalGroupCredential::decode(response.body.as_slice())
        .map(|credential| credential.token)
        .map_err(|_| GroupError::Malformed("group call token"))
}

/// A member as the call server knows them: their ACI's bytes and that ACI
/// encrypted for the group.
pub fn call_member(secret: &GroupSecretParams, aci: Aci) -> (Vec<u8>, Vec<u8>) {
    (
        aci.service_id_binary(),
        zkgroup::serialize(&secret.encrypt_service_id(aci.into())),
    )
}

#[derive(Deserialize)]
struct CredentialResponse {
    credential: Option<String>,
}

/// The server's word that someone's profile key is theirs, which adding
/// them to a group as a member takes. Mirrors the credential request of
/// `doGetProfile` in Signal-Desktop's `ts/services/profiles.preload.ts`.
pub async fn profile_key_credential(
    chat: &AuthenticatedChatConnection,
    aci: Aci,
    profile_key: &[u8],
) -> Result<ExpiringProfileKeyCredential> {
    let bytes: [u8; 32] = profile_key
        .try_into()
        .map_err(|_| GroupError::Malformed("profile key"))?;
    let key = ProfileKey::create(bytes);
    let params = server_public_params();
    let context = params.create_profile_key_credential_request_context(random(), aci, key);
    let path = format!(
        "/v1/profile/{}/{}/{}?credentialType=expiringProfileKey",
        aci.service_id_string(),
        key.get_profile_key_version(aci).as_ref(),
        hex::encode(zkgroup::serialize(&context.get_request())),
    );
    let response = chat
        .send(
            Request {
                method: Method::GET,
                path: path.parse().expect("valid path"),
                headers: HeaderMap::new(),
                body: None,
            },
            REQUEST_TIMEOUT,
        )
        .await
        .map_err(|error| GroupError::Server(error.to_string()))?;
    if !response.status.is_success() {
        return Err(GroupError::Server(format!("profile: {}", response.status)));
    }
    let parsed: CredentialResponse =
        serde_json::from_slice(response.body.as_deref().unwrap_or_default())
            .map_err(|error| GroupError::Server(error.to_string()))?;
    let bytes = parsed
        .credential
        .as_deref()
        .and_then(crate::encoding::decode_base64)
        .ok_or(GroupError::Malformed("no credential"))?;
    let response: ExpiringProfileKeyCredentialResponse =
        zkgroup::deserialize(&bytes).map_err(|_| GroupError::Malformed("credential response"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    params
        .receive_expiring_profile_key_credential(
            &context,
            &response,
            zkgroup::Timestamp::from_epoch_seconds(now),
        )
        .map_err(|_| GroupError::Malformed("credential"))
}

/// Who a new group starts with besides us: members, with their
/// credentials, and people invited because we can't add them yet.
pub struct NewGroup<'a> {
    pub title: &'a str,
    /// Its picture, as an image file's bytes.
    pub avatar: Option<&'a [u8]>,
    pub members: Vec<ExpiringProfileKeyCredential>,
    pub invited: Vec<ServiceId>,
    /// Its disappearing message timer in seconds, 0 for none.
    pub timer: u32,
}

/// Creates a group with us as its admin and returns its master key.
/// Mirrors `createGroupV2` and `buildGroupProto` in Signal-Desktop's
/// `ts/groups.preload.ts`.
pub async fn create(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    ours: ExpiringProfileKeyCredential,
    group: &NewGroup<'_>,
) -> Result<[u8; 32]> {
    let our_aci =
        Aci::parse_from_service_id_string(&account.aci).ok_or(GroupError::Malformed("ACI"))?;
    let master_key: [u8; 32] = random();
    let secret = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(master_key));
    let member = |credential: ExpiringProfileKeyCredential, role: member::Role| {
        let presentation = server_public_params()
            .create_expiring_profile_key_credential_presentation(random(), secret, credential);
        proto::Member {
            role: role.into(),
            presentation: zkgroup::serialize(&presentation),
            ..Default::default()
        }
    };
    let mut members = vec![member(ours, member::Role::Administrator)];
    for credential in &group.members {
        members.push(member(*credential, member::Role::Default));
    }
    let added_by = zkgroup::serialize(&secret.encrypt_service_id(our_aci.into()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default();
    let invited = group
        .invited
        .iter()
        .map(|invited| proto::MemberPendingProfileKey {
            member: Some(proto::Member {
                user_id: zkgroup::serialize(&secret.encrypt_service_id(*invited)),
                role: member::Role::Default.into(),
                ..Default::default()
            }),
            added_by_user_id: added_by.clone(),
            timestamp: now,
        })
        .collect();
    let title = proto::GroupAttributeBlob {
        content: Some(group_attribute_blob::Content::Title(group.title.to_owned())),
    }
    .encode_to_vec();
    // Its picture goes up first, like Signal-Desktop's createGroupV2; one
    // that doesn't leaves the group without it.
    let avatar_url = match group.avatar {
        Some(image) => upload_avatar(chat, store, account, &secret, image)
            .await
            .inspect_err(|error| log::warn!("can't upload a new group's avatar: {error}"))
            .unwrap_or_default(),
        None => String::new(),
    };
    let timer = match group.timer {
        0 => Vec::new(),
        seconds => encrypt_blob(
            &secret,
            group_attribute_blob::Content::DisappearingMessagesDuration(seconds),
        ),
    };
    use access_control::AccessRequired;
    let body = proto::Group {
        public_key: zkgroup::serialize(&secret.get_public_params()),
        title: secret.encrypt_blob_with_padding(random(), &title, 0),
        avatar_url,
        disappearing_messages_timer: timer,
        access_control: Some(proto::AccessControl {
            attributes: AccessRequired::Member.into(),
            members: AccessRequired::Member.into(),
            add_from_invite_link: AccessRequired::Unsatisfiable.into(),
            member_label: AccessRequired::Member.into(),
        }),
        version: 0,
        members,
        members_pending_profile_key: invited,
        ..Default::default()
    };

    let credential = auth_credential(chat, store, account).await?;
    let mut request = https::Request::get(https::STORAGE_HOST, "/v2/groups/", MAX_GROUP_SIZE);
    request.method = Method::PUT;
    request.body = body.encode_to_vec().into();
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(&secret, &credential));
    request.headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    if !response.status.is_success() {
        return Err(GroupError::Server(format!("create group: {}", response.status)));
    }
    Ok(master_key)
}

/// Uploads a change to a group and returns it signed by the server, as
/// the members get it. Mirrors `uploadGroupChange` in Signal-Desktop's
/// `ts/groups.preload.ts` and `modifyGroup` in its WebAPI; a link's
/// password lets us join through it.
pub async fn modify(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    secret: &GroupSecretParams,
    actions: &proto::group_change::Actions,
    invite_link_password: Option<&[u8]>,
) -> Result<Vec<u8>> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    let credential = auth_credential(chat, store, account).await?;
    let path = match invite_link_password {
        Some(password) => format!(
            "/v2/groups/?inviteLinkPassword={}",
            URL_SAFE_NO_PAD.encode(password)
        ),
        None => "/v2/groups/".to_owned(),
    };
    let mut request = https::Request::get(https::STORAGE_HOST, &path, MAX_GROUP_SIZE);
    request.method = Method::PATCH;
    request.body = actions.encode_to_vec().into();
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(secret, &credential));
    request.headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-protobuf"),
    );
    request.headers.insert(
        http::header::ACCEPT,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    match response.status {
        StatusCode::CONFLICT => return Err(GroupError::Conflict),
        StatusCode::FORBIDDEN => return Err(GroupError::NotAllowed),
        StatusCode::NOT_FOUND => return Err(GroupError::NotFound),
        status if !status.is_success() => {
            return Err(GroupError::Server(format!("group change: {status}")));
        }
        _ => {}
    }
    proto::GroupChangeResponse::decode(response.body.as_slice())
        .ok()
        .and_then(|response| response.group_change)
        .map(|change| change.encode_to_vec())
        .ok_or(GroupError::Malformed("group change response"))
}

/// Puts a new group avatar on CDN 0 and returns its key there, for the
/// change that sets it. Mirrors `uploadAvatar` in Signal-Desktop's
/// `ts/groups.preload.ts` and `uploadGroupAvatar` in its WebAPI.
pub async fn upload_avatar(
    chat: &AuthenticatedChatConnection,
    store: &Store,
    account: &Account,
    secret: &GroupSecretParams,
    image: &[u8],
) -> Result<String> {
    let credential = auth_credential(chat, store, account).await?;
    let mut request =
        https::Request::get(https::STORAGE_HOST, "/v1/groups/avatar/form", MAX_GROUP_SIZE);
    request
        .headers
        .insert(http::header::AUTHORIZATION, group_auth(secret, &credential));
    request.headers.insert(
        http::header::ACCEPT,
        HeaderValue::from_static("application/x-protobuf"),
    );
    let response = https::send(request).await?;
    if !response.status.is_success() {
        return Err(GroupError::Server(format!("avatar form: {}", response.status)));
    }
    let attributes = proto::AvatarUploadAttributes::decode(response.body.as_slice())
        .map_err(|_| GroupError::Malformed("avatar form"))?;
    let form = crate::profiles::AvatarUploadForm {
        key: attributes.key,
        credential: attributes.credential,
        acl: attributes.acl,
        algorithm: attributes.algorithm,
        date: attributes.date,
        policy: attributes.policy,
        signature: attributes.signature,
    };
    let encrypted = encrypt_blob(secret, group_attribute_blob::Content::Avatar(image.to_vec()));
    crate::profiles::upload_avatar(&form, &encrypted)
        .await
        .map_err(|error| GroupError::Server(error.to_string()))?;
    Ok(form.key)
}

fn encrypt_blob(secret: &GroupSecretParams, content: group_attribute_blob::Content) -> Vec<u8> {
    let plaintext = proto::GroupAttributeBlob {
        content: Some(content),
    }
    .encode_to_vec();
    secret.encrypt_blob_with_padding(random(), &plaintext, 0)
}

fn user_id(secret: &GroupSecretParams, service_id: ServiceId) -> Vec<u8> {
    zkgroup::serialize(&secret.encrypt_service_id(service_id))
}

/// A change to the name, description or avatar: each given one changes,
/// an empty description or avatar key removes it. Mirrors
/// `buildUpdateAttributesChange`.
pub fn attributes_change(
    secret: &GroupSecretParams,
    title: Option<&str>,
    description: Option<&str>,
    avatar: Option<&str>,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    proto::group_change::Actions {
        modify_title: title.map(|title| actions::ModifyTitleAction {
            title: encrypt_blob(secret, group_attribute_blob::Content::Title(title.to_owned())),
        }),
        modify_description: description.map(|description| actions::ModifyDescriptionAction {
            description: encrypt_blob(
                secret,
                group_attribute_blob::Content::DescriptionText(description.to_owned()),
            ),
        }),
        modify_avatar: avatar.map(|avatar| actions::ModifyAvatarAction {
            avatar: avatar.to_owned(),
        }),
        ..Default::default()
    }
}

/// Leaving: as a member, or declining an invitation. Mirrors
/// `leaveGroupV2` in Signal-Desktop's ConversationModel.
pub fn leave_change(
    secret: &GroupSecretParams,
    us: ServiceId,
    invited: bool,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let user_id = user_id(secret, us);
    if invited {
        proto::group_change::Actions {
            delete_members_pending_profile_key: vec![
                actions::DeleteMemberPendingProfileKeyAction {
                    deleted_user_id: user_id,
                },
            ],
            ..Default::default()
        }
    } else {
        proto::group_change::Actions {
            delete_members: vec![actions::DeleteMemberAction {
                deleted_user_id: user_id,
            }],
            ..Default::default()
        }
    }
}

/// Adds people: as members with the server's word for their profile key,
/// or invited without it; ones banned before are let back in. Who is in
/// the group already is left out. Mirrors `buildAddMembersChange`.
pub fn add_members_change(
    secret: &GroupSecretParams,
    state: &GroupState,
    us: Aci,
    added: &[(ServiceId, Option<ExpiringProfileKeyCredential>)],
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default();
    let mut result = proto::group_change::Actions::default();
    for (service_id, credential) in added {
        let inside = state
            .members
            .iter()
            .any(|member| ServiceId::from(member.aci) == *service_id)
            || state
                .invited
                .iter()
                .any(|invited| invited.service_id == *service_id);
        if inside {
            continue;
        }
        let member = proto::Member {
            user_id: user_id(secret, *service_id),
            role: member::Role::Default.into(),
            joined_at_version: state.revision + 1,
            ..Default::default()
        };
        match credential {
            Some(credential) => {
                let presentation = server_public_params()
                    .create_expiring_profile_key_credential_presentation(
                        random(),
                        *secret,
                        *credential,
                    );
                result.add_members.push(actions::AddMemberAction {
                    added: Some(proto::Member {
                        presentation: zkgroup::serialize(&presentation),
                        ..member
                    }),
                    join_from_invite_link: false,
                });
            }
            None => result
                .add_members_pending_profile_key
                .push(actions::AddMemberPendingProfileKeyAction {
                    added: Some(proto::MemberPendingProfileKey {
                        member: Some(member),
                        added_by_user_id: user_id(secret, us.into()),
                        timestamp: now,
                    }),
                }),
        }
        if state.banned.iter().any(|banned| banned.service_id == *service_id) {
            result.delete_members_banned.push(actions::DeleteMemberBannedAction {
                deleted_user_id: user_id(secret, *service_id),
            });
        }
    }
    result
}

/// Removes a member, who then can't come back through the group link;
/// the oldest bans go when there are too many. Mirrors
/// `buildDeleteMemberChange` and `_maybeBuildAddBannedMemberActions`.
pub fn remove_member_change(
    secret: &GroupSecretParams,
    state: &GroupState,
    member: Aci,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let mut result = proto::group_change::Actions {
        delete_members: vec![actions::DeleteMemberAction {
            deleted_user_id: user_id(secret, member.into()),
        }],
        ..Default::default()
    };
    ban(secret, state, member.into(), &mut result);
    result
}

/// Bans someone from the group link, unless they are already; the oldest
/// bans go when there are too many. Mirrors
/// `_maybeBuildAddBannedMemberActions`.
fn ban(
    secret: &GroupSecretParams,
    state: &GroupState,
    banned: ServiceId,
    actions: &mut proto::group_change::Actions,
) {
    use proto::group_change::actions;
    // Signal-Desktop's getGroupSizeHardLimit without a remote value.
    const MAX_BANNED: usize = 1001 - 1;
    if state.banned.iter().any(|ban| ban.service_id == banned) {
        return;
    }
    let mut oldest: Vec<&Banned> = state.banned.iter().collect();
    oldest.sort_by_key(|ban| std::cmp::Reverse(ban.timestamp));
    actions.delete_members_banned = oldest
        .iter()
        .skip(MAX_BANNED)
        .map(|ban| actions::DeleteMemberBannedAction {
            deleted_user_id: user_id(secret, ban.service_id),
        })
        .collect();
    actions.add_members_banned = vec![actions::AddMemberBannedAction {
        added: Some(proto::MemberBanned {
            user_id: user_id(secret, banned),
            timestamp: 0,
        }),
    }];
}

/// Accepts an invitation, to our ACI or `by_number` to our PNI, with the
/// server's word for our profile key. Mirrors `buildPromoteMemberChange`.
pub fn accept_invite_change(
    secret: &GroupSecretParams,
    ours: ExpiringProfileKeyCredential,
    by_number: bool,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let presentation = zkgroup::serialize(
        &server_public_params()
            .create_expiring_profile_key_credential_presentation(random(), *secret, ours),
    );
    if by_number {
        proto::group_change::Actions {
            promote_members_pending_pni_aci_profile_key: vec![
                actions::PromoteMemberPendingPniAciProfileKeyAction {
                    presentation,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    } else {
        proto::group_change::Actions {
            promote_members_pending_profile_key: vec![
                actions::PromoteMemberPendingProfileKeyAction {
                    presentation,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }
}

/// Joins through the group link, or asks the admins to let us in when
/// the link needs `approval`. Mirrors `buildAddMember` and
/// `buildAddPendingAdminApprovalMemberChange`.
pub fn join_change(
    secret: &GroupSecretParams,
    ours: ExpiringProfileKeyCredential,
    approval: bool,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let presentation = zkgroup::serialize(
        &server_public_params()
            .create_expiring_profile_key_credential_presentation(random(), *secret, ours),
    );
    if approval {
        proto::group_change::Actions {
            add_members_pending_admin_approval: vec![actions::AddMemberPendingAdminApprovalAction {
                added: Some(proto::MemberPendingAdminApproval {
                    presentation,
                    ..Default::default()
                }),
            }],
            ..Default::default()
        }
    } else {
        proto::group_change::Actions {
            add_members: vec![actions::AddMemberAction {
                added: Some(proto::Member {
                    presentation,
                    role: member::Role::Default.into(),
                    ..Default::default()
                }),
                join_from_invite_link: true,
            }],
            ..Default::default()
        }
    }
}

/// Lets someone who asked through the link in, or turns them down, which
/// keeps them from asking again. Mirrors
/// `buildPromotePendingAdminApprovalMemberChange` and
/// `buildDeletePendingAdminApprovalMemberChange`; cancelling our own
/// request is the latter for us, without the ban.
pub fn answer_request_change(
    secret: &GroupSecretParams,
    state: &GroupState,
    requesting: Aci,
    approve: bool,
    us: Aci,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let user_id = user_id(secret, requesting.into());
    if approve {
        return proto::group_change::Actions {
            promote_members_pending_admin_approval: vec![
                actions::PromoteMemberPendingAdminApprovalAction {
                    user_id,
                    role: member::Role::Default.into(),
                },
            ],
            ..Default::default()
        };
    }
    let mut result = proto::group_change::Actions {
        delete_members_pending_admin_approval: vec![
            actions::DeleteMemberPendingAdminApprovalAction {
                deleted_user_id: user_id,
            },
        ],
        ..Default::default()
    };
    if requesting != us {
        ban(secret, state, requesting.into(), &mut result);
    }
    result
}

/// Turns the group link on or off, or makes joining through it need an
/// admin's approval; a new password makes a new link. Mirrors
/// `buildNewGroupLinkChange`, `buildAccessControlAddFromInviteLinkChange`
/// and `buildInviteLinkPasswordChange`.
pub fn link_change(
    access: Option<Access>,
    password: Option<[u8; 16]>,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    proto::group_change::Actions {
        modify_add_from_invite_link_access: access.map(|access| {
            actions::ModifyAddFromInviteLinkAccessControlAction {
                add_from_invite_link_access: access.to_proto().into(),
            }
        }),
        modify_invite_link_password: password.map(|password| {
            actions::ModifyInviteLinkPasswordAction {
                invite_link_password: password.to_vec(),
            }
        }),
        ..Default::default()
    }
}

/// The disappearing message timer, 0 for off. Mirrors
/// `buildDisappearingMessagesTimerChange`.
pub fn timer_change(secret: &GroupSecretParams, seconds: u32) -> proto::group_change::Actions {
    use proto::group_change::actions;
    proto::group_change::Actions {
        modify_disappearing_message_timer: Some(actions::ModifyDisappearingMessageTimerAction {
            timer: encrypt_blob(
                secret,
                group_attribute_blob::Content::DisappearingMessagesDuration(seconds),
            ),
        }),
        ..Default::default()
    }
}

/// Who may edit the group, add members and send messages: all members,
/// or only admins. Mirrors `buildAccessControlAttributesChange`,
/// `buildAccessControlMembersChange` and `buildAnnouncementsOnlyChange`.
pub fn permissions_change(
    edit_admins_only: Option<bool>,
    add_admins_only: Option<bool>,
    send_admins_only: Option<bool>,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let access = |admins: bool| {
        if admins { Access::Admin } else { Access::Member }.to_proto().into()
    };
    proto::group_change::Actions {
        modify_attributes_access: edit_admins_only.map(|admins| {
            actions::ModifyAttributesAccessControlAction {
                attributes_access: access(admins),
            }
        }),
        modify_member_access: add_admins_only.map(|admins| {
            actions::ModifyMembersAccessControlAction {
                members_access: access(admins),
            }
        }),
        modify_announcements_only: send_admins_only.map(|admins| {
            actions::ModifyAnnouncementsOnlyAction {
                announcements_only: admins,
            }
        }),
        ..Default::default()
    }
}

/// A group's signal.group link. Mirrors `buildGroupLink`.
pub fn invite_link(master_key: &[u8], password: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let link = proto::GroupInviteLink {
        contents: Some(proto::group_invite_link::Contents::ContentsV1(
            proto::group_invite_link::GroupInviteLinkContentsV1 {
                group_master_key: master_key.to_vec(),
                invite_link_password: password.to_vec(),
            },
        )),
    };
    format!("https://signal.group/#{}", URL_SAFE_NO_PAD.encode(link.encode_to_vec()))
}

/// Takes back invitations. Mirrors `buildDeletePendingMemberChange`.
pub fn revoke_invites_change(
    secret: &GroupSecretParams,
    invited: &[ServiceId],
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    proto::group_change::Actions {
        delete_members_pending_profile_key: invited
            .iter()
            .map(|service_id| actions::DeleteMemberPendingProfileKeyAction {
                deleted_user_id: user_id(secret, *service_id),
            })
            .collect(),
        ..Default::default()
    }
}

/// Makes a member an admin or not. Mirrors `buildModifyMemberRoleChange`.
pub fn role_change(
    secret: &GroupSecretParams,
    member: Aci,
    admin: bool,
) -> proto::group_change::Actions {
    use proto::group_change::actions;
    let role = if admin {
        member::Role::Administrator
    } else {
        member::Role::Default
    };
    proto::group_change::Actions {
        modify_member_roles: vec![actions::ModifyMemberRoleAction {
            user_id: user_id(secret, member.into()),
            role: role.into(),
        }],
        ..Default::default()
    }
}

/// Downloads and decrypts a group avatar, returning the image file's bytes.
pub async fn download_avatar(secret: &GroupSecretParams, key: &str) -> Result<Vec<u8>> {
    let encrypted = https::download(https::CDN0_HOST, &format!("/{key}"), MAX_AVATAR_SIZE).await?;
    match decrypt_blob(secret, &encrypted) {
        Some(group_attribute_blob::Content::Avatar(image)) => Ok(image),
        _ => Err(GroupError::Malformed("avatar")),
    }
}

/// One line of a group change, as shown in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GroupUpdate {
    Title { title: String },
    Description { removed: bool },
    Avatar { removed: bool },
    MemberAdded { member: String },
    JoinedViaLink { member: String },
    MemberRemoved { member: String },
    Invited { member: Option<String> },
    InviteAccepted { member: String },
    InviteDeclined { member: String },
    InviteRevoked,
    JoinRequested { member: String },
    JoinApproved { member: String },
    JoinDenied { member: String },
    Admin { member: String, admin: bool },
    Timer { seconds: u32 },
    AnnouncementsOnly { enabled: bool },
    /// Who may change the name, avatar, description and timer.
    EditAccess { admins: bool },
    /// Who may add members.
    MembersAccess { admins: bool },
    /// The group link turned on, with or without the admins' approval.
    LinkOn { approval: bool },
    LinkOff,
    LinkReset,
    LinkApproval { enabled: bool },
    Terminated,
    /// We made the group, here.
    Created,
    /// A poll's author ended it, in any chat.
    PollEnded { question: String },
    /// Someone pinned a message, in any chat.
    Pinned {
        target_author: String,
        target_sent_at: u64,
    },
    /// Not group changes, but notices shown the same way.
    SafetyNumberChanged { member: String },
    /// Something they sent didn't decrypt, and didn't come again.
    DeliveryIssue { member: String },
    /// We started a session with someone anew, as theirs with us broke.
    SessionRefreshed,
    Verified {
        member: String,
        verified: bool,
        /// On another of our devices.
        elsewhere: bool,
    },
}

/// A group change that came with a message: who made it and what changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupChange {
    pub actor: Option<String>,
    pub revision: u32,
    pub updates: Vec<GroupUpdate>,
}

/// Decodes the signed group change some messages carry. The server's
/// signature is checked so members can't forge changes.
pub fn decode_change(secret: &GroupSecretParams, signed: &[u8]) -> Option<GroupChange> {
    let change = proto::GroupChange::decode(signed).ok()?;
    let signature = change.server_signature.as_slice().try_into().ok()?;
    #[cfg(not(test))]
    let server = server_public_params();
    #[cfg(test)]
    let server = crate::fake_server::group_server().get_public_params();
    if server.verify_signature(&change.actions, signature).is_err() {
        log::warn!("dropping a group change with a bad server signature");
        return None;
    }
    let actions = proto::group_change::Actions::decode(change.actions.as_slice()).ok()?;
    if !actions.group_id.is_empty() && actions.group_id != secret.get_group_identifier() {
        log::warn!("dropping a group change for another group");
        return None;
    }

    let id = |ciphertext: &[u8]| decrypt_service_id(secret, ciphertext).map(|id| id.service_id_string());
    let actor = id(&actions.source_user_id);
    let mut updates = Vec::new();
    if let Some(title) = &actions.modify_title {
        let title = match decrypt_blob(secret, &title.title) {
            Some(group_attribute_blob::Content::Title(title)) => title,
            _ => String::new(),
        };
        updates.push(GroupUpdate::Title { title });
    }
    if let Some(description) = &actions.modify_description {
        updates.push(GroupUpdate::Description {
            removed: description.description.is_empty(),
        });
    }
    if let Some(avatar) = &actions.modify_avatar {
        updates.push(GroupUpdate::Avatar {
            removed: avatar.avatar.is_empty(),
        });
    }
    for added in &actions.add_members {
        let Some(member) = added.added.as_ref().and_then(|member| id(&member.user_id)) else {
            continue;
        };
        updates.push(if added.join_from_invite_link {
            GroupUpdate::JoinedViaLink { member }
        } else {
            GroupUpdate::MemberAdded { member }
        });
    }
    for deleted in &actions.delete_members {
        if let Some(member) = id(&deleted.deleted_user_id) {
            updates.push(GroupUpdate::MemberRemoved { member });
        }
    }
    for modified in &actions.modify_member_roles {
        if let Some(member) = id(&modified.user_id) {
            updates.push(GroupUpdate::Admin {
                member,
                admin: modified.role() == member::Role::Administrator,
            });
        }
    }
    for invited in &actions.add_members_pending_profile_key {
        let member = invited
            .added
            .as_ref()
            .and_then(|pending| pending.member.as_ref())
            .and_then(|member| id(&member.user_id));
        updates.push(GroupUpdate::Invited { member });
    }
    for deleted in &actions.delete_members_pending_profile_key {
        match id(&deleted.deleted_user_id) {
            Some(member) if Some(&member) == actor.as_ref() => {
                updates.push(GroupUpdate::InviteDeclined { member });
            }
            _ => updates.push(GroupUpdate::InviteRevoked),
        }
    }
    for promoted in &actions.promote_members_pending_profile_key {
        if let Some(member) = id(&promoted.user_id).or_else(|| actor.clone()) {
            updates.push(GroupUpdate::InviteAccepted { member });
        }
    }
    for promoted in &actions.promote_members_pending_pni_aci_profile_key {
        if let Some(member) = id(&promoted.user_id).or_else(|| actor.clone()) {
            updates.push(GroupUpdate::InviteAccepted { member });
        }
    }
    for requested in &actions.add_members_pending_admin_approval {
        if let Some(member) = requested.added.as_ref().and_then(|added| id(&added.user_id)) {
            updates.push(GroupUpdate::JoinRequested { member });
        }
    }
    for approved in &actions.promote_members_pending_admin_approval {
        if let Some(member) = id(&approved.user_id) {
            updates.push(GroupUpdate::JoinApproved { member });
        }
    }
    for denied in &actions.delete_members_pending_admin_approval {
        if let Some(member) = id(&denied.deleted_user_id) {
            updates.push(GroupUpdate::JoinDenied { member });
        }
    }
    if let Some(timer) = &actions.modify_disappearing_message_timer {
        let seconds = match decrypt_blob(secret, &timer.timer) {
            Some(group_attribute_blob::Content::DisappearingMessagesDuration(seconds)) => seconds,
            _ => 0,
        };
        updates.push(GroupUpdate::Timer { seconds });
    }
    if let Some(announcements) = &actions.modify_announcements_only {
        updates.push(GroupUpdate::AnnouncementsOnly {
            enabled: announcements.announcements_only,
        });
    }
    if let Some(access) = &actions.modify_attributes_access {
        updates.push(GroupUpdate::EditAccess {
            admins: Access::from_proto(access.attributes_access) == Access::Admin,
        });
    }
    if let Some(access) = &actions.modify_member_access {
        updates.push(GroupUpdate::MembersAccess {
            admins: Access::from_proto(access.members_access) == Access::Admin,
        });
    }
    // Without the state before, a new password with the access is a link
    // turned on, and the access alone the approval changing.
    let link_access = actions
        .modify_add_from_invite_link_access
        .as_ref()
        .map(|access| Access::from_proto(access.add_from_invite_link_access));
    let new_password = actions.modify_invite_link_password.is_some();
    match (link_access, new_password) {
        (Some(Access::Nobody), _) => updates.push(GroupUpdate::LinkOff),
        (Some(access), true) => updates.push(GroupUpdate::LinkOn {
            approval: access == Access::Admin,
        }),
        (Some(access), false) => updates.push(GroupUpdate::LinkApproval {
            enabled: access == Access::Admin,
        }),
        (None, true) => updates.push(GroupUpdate::LinkReset),
        (None, false) => {}
    }
    if actions.terminate_group.is_some() {
        updates.push(GroupUpdate::Terminated);
    }
    Some(GroupChange {
        actor,
        revision: actions.version,
        updates,
    })
}

fn format_duration(seconds: u32) -> String {
    const UNITS: [(u32, &str); 5] = [
        (7 * 24 * 60 * 60, "week"),
        (24 * 60 * 60, "day"),
        (60 * 60, "hour"),
        (60, "minute"),
        (1, "second"),
    ];
    let (size, unit) = UNITS
        .into_iter()
        .find(|(size, _)| seconds % size == 0)
        .unwrap_or((1, "second"));
    let count = seconds / size;
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

/// Renders a change as text. `name` gives a member's display name, and
/// returns `None` for ourselves.
pub fn describe_change(change: &GroupChange, name: impl Fn(&str) -> Option<String>) -> String {
    let subject = |id: &str| name(id).unwrap_or_else(|| "You".to_owned());
    let object = |id: &str| name(id).unwrap_or_else(|| "you".to_owned());
    let actor = change.actor.as_deref();
    let by = || actor.map_or_else(|| "Someone".to_owned(), subject);
    let lines: Vec<String> = change
        .updates
        .iter()
        .map(|update| match update {
            GroupUpdate::Created => format!("{} created the group.", by()),
            GroupUpdate::PollEnded { question } => {
                format!("{} ended the poll: {question}", by())
            }
            // Signal-Desktop's PinnedMessageNotification.
            GroupUpdate::Pinned { .. } => format!("{} pinned a message.", by()),
            GroupUpdate::Title { title } if title.is_empty() => {
                format!("{} removed the group name.", by())
            }
            GroupUpdate::Title { title } => {
                format!("{} changed the group name to \u{201C}{title}\u{201D}.", by())
            }
            GroupUpdate::Description { removed: false } => {
                format!("{} changed the group description.", by())
            }
            GroupUpdate::Description { removed: true } => {
                format!("{} removed the group description.", by())
            }
            GroupUpdate::Avatar { removed: false } => {
                format!("{} changed the group avatar.", by())
            }
            GroupUpdate::Avatar { removed: true } => {
                format!("{} removed the group avatar.", by())
            }
            GroupUpdate::MemberAdded { member } if Some(member.as_str()) == actor => {
                format!("{} joined the group.", subject(member))
            }
            GroupUpdate::MemberAdded { member } => {
                format!("{} added {}.", by(), object(member))
            }
            GroupUpdate::JoinedViaLink { member } => {
                format!("{} joined the group via the group link.", subject(member))
            }
            GroupUpdate::MemberRemoved { member } if Some(member.as_str()) == actor => {
                format!("{} left the group.", subject(member))
            }
            GroupUpdate::MemberRemoved { member } => {
                format!("{} removed {}.", by(), object(member))
            }
            GroupUpdate::Invited { member: Some(member) } if name(member).is_none() => {
                format!("{} invited you to the group.", by())
            }
            GroupUpdate::Invited { .. } => {
                format!("{} invited 1 person to the group.", by())
            }
            GroupUpdate::InviteAccepted { member } => {
                format!("{} accepted an invitation to the group.", subject(member))
            }
            GroupUpdate::InviteDeclined { member } => {
                format!("{} declined the invitation to the group.", subject(member))
            }
            GroupUpdate::InviteRevoked => {
                format!("{} revoked an invitation to the group.", by())
            }
            GroupUpdate::JoinRequested { member } => {
                format!("{} requested to join via the group link.", subject(member))
            }
            GroupUpdate::JoinApproved { member } => format!(
                "{} approved a request to join the group from {}.",
                by(),
                object(member)
            ),
            GroupUpdate::JoinDenied { member } if Some(member.as_str()) == actor => {
                format!("{} canceled their request to join the group.", subject(member))
            }
            GroupUpdate::JoinDenied { member } => format!(
                "{} denied a request to join the group from {}.",
                by(),
                object(member)
            ),
            GroupUpdate::Admin { member, admin: true } => {
                format!("{} made {} an admin.", by(), object(member))
            }
            GroupUpdate::Admin { member, admin: false } => {
                format!("{} revoked admin privileges from {}.", by(), object(member))
            }
            GroupUpdate::Timer { seconds: 0 } => {
                format!("{} disabled disappearing messages.", by())
            }
            GroupUpdate::Timer { seconds } => format!(
                "{} set the disappearing message time to {}.",
                by(),
                format_duration(*seconds)
            ),
            GroupUpdate::EditAccess { admins } => format!(
                "{} changed who can edit group info to \u{201C}{}.\u{201D}",
                by(),
                if *admins { "Only admins" } else { "All members" }
            ),
            GroupUpdate::MembersAccess { admins } => format!(
                "{} changed who can edit group membership to \u{201C}{}.\u{201D}",
                by(),
                if *admins { "Only admins" } else { "All members" }
            ),
            GroupUpdate::LinkOn { approval } => format!(
                "{} turned on the group link with admin approval {}.",
                by(),
                if *approval { "enabled" } else { "disabled" }
            ),
            GroupUpdate::LinkOff => format!("{} turned off the group link.", by()),
            GroupUpdate::LinkReset => format!("{} reset the group link.", by()),
            GroupUpdate::LinkApproval { enabled } => format!(
                "{} {} admin approval for the group link.",
                by(),
                if *enabled { "enabled" } else { "disabled" }
            ),
            GroupUpdate::AnnouncementsOnly { enabled: true } => format!(
                "{} changed the group settings to only allow admins to send messages.",
                by()
            ),
            GroupUpdate::AnnouncementsOnly { enabled: false } => format!(
                "{} changed the group settings to allow all members to send messages.",
                by()
            ),
            GroupUpdate::Terminated => format!("{} ended the group.", by()),
            GroupUpdate::SafetyNumberChanged { member } => {
                format!("Your safety number with {} has changed.", object(member))
            }
            GroupUpdate::DeliveryIssue { member } => {
                format!("A message from {} couldn\u{2019}t be delivered.", object(member))
            }
            GroupUpdate::SessionRefreshed => "Chat session refreshed.".to_owned(),
            GroupUpdate::Verified {
                member,
                verified,
                elsewhere,
            } => format!(
                "You marked your safety number with {} as {}{}.",
                object(member),
                if *verified { "verified" } else { "not verified" },
                if *elsewhere { " from another device" } else { "" },
            ),
        })
        .collect();
    if lines.is_empty() {
        format!("{} updated the group.", by())
    } else {
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_params_parse() {
        server_public_params();
    }

    #[test]
    fn group_blobs_round_trip() {
        let secret = secret_params(&[7u8; 32]).unwrap();
        let blob = proto::GroupAttributeBlob {
            content: Some(group_attribute_blob::Content::Title("Climbing".into())),
        };
        let encrypted = secret.encrypt_blob_with_padding(random(), &blob.encode_to_vec(), 0);
        assert_eq!(
            decrypt_blob(&secret, &encrypted),
            Some(group_attribute_blob::Content::Title("Climbing".into()))
        );

        let aci = Aci::from(uuid::Uuid::from_bytes([1; 16]));
        let ciphertext = zkgroup::serialize(&secret.encrypt_service_id(aci.into()));
        assert_eq!(decrypt_aci(&secret, &ciphertext), Some(aci));
        assert!(conversation_id(&secret).starts_with("group:"));
    }

    #[test]
    fn our_changes_decrypt_for_members() {
        let secret = secret_params(&[7u8; 32]).unwrap();
        let changes = attributes_change(&secret, Some("Crag"), Some(""), Some("avatar-key"));
        let title = changes.modify_title.as_ref().unwrap();
        assert_eq!(
            decrypt_blob(&secret, &title.title),
            Some(group_attribute_blob::Content::Title("Crag".into()))
        );
        let description = changes.modify_description.as_ref().unwrap();
        assert_eq!(
            decrypt_blob(&secret, &description.description),
            Some(group_attribute_blob::Content::DescriptionText(String::new()))
        );
        assert_eq!(changes.modify_avatar.unwrap().avatar, "avatar-key");
        let unchanged = attributes_change(&secret, None, None, None);
        assert!(unchanged.modify_title.is_none() && unchanged.modify_avatar.is_none());

        let aci = Aci::from(uuid::Uuid::from_bytes([1; 16]));
        let left = leave_change(&secret, aci.into(), false);
        assert_eq!(decrypt_aci(&secret, &left.delete_members[0].deleted_user_id), Some(aci));
        let pni = Pni::from(uuid::Uuid::from_bytes([2; 16]));
        let declined = leave_change(&secret, pni.into(), true);
        assert!(declined.delete_members.is_empty());
        assert_eq!(
            decrypt_service_id(
                &secret,
                &declined.delete_members_pending_profile_key[0].deleted_user_id
            ),
            Some(ServiceId::from(pni))
        );
    }

    #[test]
    fn member_changes_skip_who_is_in_and_ban_who_leaves() {
        let secret = secret_params(&[7u8; 32]).unwrap();
        let aci = |byte| Aci::from(uuid::Uuid::from_bytes([byte; 16]));
        let (us, member, invited, banned, new) = (aci(1), aci(2), aci(3), aci(4), aci(5));
        let state = GroupState {
            revision: 4,
            title: String::new(),
            description: None,
            avatar: None,
            timer: 0,
            members: [us, member]
                .map(|aci| Member { aci, admin: false, profile_key: [0; 32] })
                .into(),
            invited: vec![Invited {
                service_id: invited.into(),
                added_by: Some(us),
                timestamp: 0,
            }],
            requesting: Vec::new(),
            banned: vec![Banned { service_id: banned.into(), timestamp: 1 }],
            attributes_access: Access::Member,
            members_access: Access::Member,
            link_access: Access::Nobody,
            invite_link_password: Vec::new(),
            announcements_only: false,
            ended: false,
            endorsements: Vec::new(),
        };
        let added = [member, invited, banned, new].map(|aci| (ServiceId::from(aci), None));
        let change = add_members_change(&secret, &state, us, &added);
        // Without credentials they're invited, the banned one let back in.
        assert!(change.add_members.is_empty());
        let invites: Vec<_> = change
            .add_members_pending_profile_key
            .iter()
            .map(|action| {
                let pending = action.added.as_ref().unwrap();
                assert_eq!(decrypt_aci(&secret, &pending.added_by_user_id), Some(us));
                decrypt_aci(&secret, &pending.member.as_ref().unwrap().user_id).unwrap()
            })
            .collect();
        assert_eq!(invites, [banned, new]);
        assert_eq!(
            decrypt_aci(&secret, &change.delete_members_banned[0].deleted_user_id),
            Some(banned)
        );

        let removed = remove_member_change(&secret, &state, member);
        assert_eq!(decrypt_aci(&secret, &removed.delete_members[0].deleted_user_id), Some(member));
        let ban = removed.add_members_banned[0].added.as_ref().unwrap();
        assert_eq!(decrypt_aci(&secret, &ban.user_id), Some(member));
        assert!(remove_member_change(&secret, &state, banned).add_members_banned.is_empty());

        let promoted = role_change(&secret, member, true);
        assert_eq!(promoted.modify_member_roles[0].role(), member::Role::Administrator);
        let revoked = revoke_invites_change(&secret, &[invited.into()]);
        assert_eq!(revoked.delete_members_pending_profile_key.len(), 1);
    }

    #[test]
    fn group_links_round_trip_and_requests_are_answered() {
        let link = invite_link(&[7; 32], &[9; 16]);
        assert!(link.starts_with("https://signal.group/#"));
        match crate::link_previews::signal_link(&link) {
            Some(crate::link_previews::SignalLink::Group { master_key, password }) => {
                assert_eq!((master_key, password), (vec![7; 32], vec![9; 16]));
            }
            _ => panic!("our link doesn't parse"),
        }
        let off = link_change(Some(Access::Nobody), None);
        assert_eq!(
            off.modify_add_from_invite_link_access.unwrap().add_from_invite_link_access(),
            access_control::AccessRequired::Unsatisfiable
        );
        assert!(off.modify_invite_link_password.is_none());

        let secret = secret_params(&[7u8; 32]).unwrap();
        let (us, them) = (
            Aci::from(uuid::Uuid::from_bytes([1; 16])),
            Aci::from(uuid::Uuid::from_bytes([2; 16])),
        );
        let state = GroupState::default();
        let approved = answer_request_change(&secret, &state, them, true, us);
        assert_eq!(approved.promote_members_pending_admin_approval.len(), 1);
        let denied = answer_request_change(&secret, &state, them, false, us);
        assert_eq!(denied.add_members_banned.len(), 1);
        // Taking back our own request bans no one.
        let cancelled = answer_request_change(&secret, &state, us, false, us);
        assert_eq!(cancelled.delete_members_pending_admin_approval.len(), 1);
        assert!(cancelled.add_members_banned.is_empty());
    }

    #[test]
    fn settings_changes_and_their_notices() {
        let secret = secret_params(&[7u8; 32]).unwrap();
        let timer = timer_change(&secret, 3600);
        assert_eq!(
            decrypt_blob(&secret, &timer.modify_disappearing_message_timer.unwrap().timer),
            Some(group_attribute_blob::Content::DisappearingMessagesDuration(3600))
        );
        let permissions = permissions_change(Some(true), None, Some(false));
        assert_eq!(
            permissions.modify_attributes_access.unwrap().attributes_access(),
            access_control::AccessRequired::Administrator
        );
        assert!(permissions.modify_member_access.is_none());
        assert!(!permissions.modify_announcements_only.unwrap().announcements_only);

        let name = |id: &str| (id != "me").then(|| id.to_uppercase());
        let change = GroupChange {
            actor: Some("alice".into()),
            revision: 2,
            updates: vec![
                GroupUpdate::EditAccess { admins: true },
                GroupUpdate::LinkOn { approval: false },
                GroupUpdate::LinkReset,
            ],
        };
        assert_eq!(
            describe_change(&change, name),
            "ALICE changed who can edit group info to \u{201C}Only admins.\u{201D}\n\
             ALICE turned on the group link with admin approval disabled.\n\
             ALICE reset the group link."
        );
    }

    #[test]
    fn invited_requesting_and_access_decrypt() {
        let secret = secret_params(&[7u8; 32]).unwrap();
        let alice = Aci::from(uuid::Uuid::from_bytes([1; 16]));
        let pni = Pni::from(uuid::Uuid::from_bytes([2; 16]));
        let encrypt = |id: ServiceId| zkgroup::serialize(&secret.encrypt_service_id(id));
        let group = proto::Group {
            members_pending_profile_key: vec![proto::MemberPendingProfileKey {
                member: Some(proto::Member {
                    user_id: encrypt(pni.into()),
                    ..Default::default()
                }),
                added_by_user_id: encrypt(alice.into()),
                timestamp: 5,
            }],
            members_banned: vec![proto::MemberBanned {
                user_id: encrypt(alice.into()),
                timestamp: 0,
            }],
            access_control: Some(proto::AccessControl {
                attributes: access_control::AccessRequired::Administrator.into(),
                members: access_control::AccessRequired::Member.into(),
                add_from_invite_link: access_control::AccessRequired::Unsatisfiable.into(),
                member_label: 0,
            }),
            ..Default::default()
        };
        let state = decrypt_state(&secret, group);
        assert_eq!(state.invited.len(), 1);
        assert_eq!(state.invited[0].service_id, ServiceId::from(pni));
        assert_eq!(state.invited[0].added_by, Some(alice));
        assert_eq!(state.banned.len(), 1);
        assert_eq!(state.banned[0].service_id, ServiceId::from(alice));
        assert!(!state.attributes_access.allows(false));
        assert!(state.attributes_access.allows(true));
        assert!(state.members_access.allows(false));
        assert_eq!(state.link_access, Access::Nobody);
        assert_eq!(Access::from_column(Access::Admin.column()), Access::Admin);
    }

    #[test]
    fn changes_render() {
        let alice = "alice".to_owned();
        let bob = "bob".to_owned();
        let name = |id: &str| (id != "me").then(|| id.to_uppercase());
        let change = GroupChange {
            actor: Some(alice.clone()),
            revision: 3,
            updates: vec![
                GroupUpdate::Title { title: "Climbing".into() },
                GroupUpdate::MemberAdded { member: bob.clone() },
                GroupUpdate::MemberAdded { member: "me".into() },
                GroupUpdate::MemberRemoved { member: alice.clone() },
                GroupUpdate::Timer { seconds: 7 * 24 * 60 * 60 },
            ],
        };
        assert_eq!(
            describe_change(&change, name),
            "ALICE changed the group name to \u{201C}Climbing\u{201D}.\n\
             ALICE added BOB.\n\
             ALICE added you.\n\
             ALICE left the group.\n\
             ALICE set the disappearing message time to 1 week."
        );
        let mine = GroupChange {
            actor: Some("me".into()),
            revision: 4,
            updates: vec![GroupUpdate::Admin { member: bob, admin: true }],
        };
        assert_eq!(describe_change(&mine, name), "You made BOB an admin.");
    }
}
