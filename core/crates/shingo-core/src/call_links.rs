//! Call links: Signal's links to a call of its own, without a group. The
//! calls library talks to the call server about them; here we make the
//! zkgroup presentations it needs, keep the links and tell our other
//! devices about new ones. Mirrors Signal-Desktop's
//! util/callLinks/zkgroup.preload.ts and `createCallLink`
//! (calling.preload.ts).

use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_core::Aci;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;
use zkgroup::call_links::{
    CallLinkAuthCredential, CallLinkSecretParams, CreateCallLinkCredentialRequestContext,
    CreateCallLinkCredentialResponse,
};

use crate::groups::{generic_server_public_params, server_public_params};
use crate::net::{self, NetError};
use crate::store::{Result, Store};

/// A call link as we keep it; the admin key makes us its admin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallLink {
    /// Hex, as Signal-Desktop names them.
    pub room_id: String,
    pub root_key: ByteBuf,
    #[serde(default)]
    pub admin_key: Option<ByteBuf>,
    #[serde(default)]
    pub name: String,
    /// "none" or "admin_approval".
    #[serde(default)]
    pub restrictions: String,
    #[serde(default)]
    pub revoked: bool,
    /// When the server drops it, in milliseconds.
    #[serde(default)]
    pub expiration: Option<u64>,
}

fn randomness() -> [u8; 32] {
    rand::random()
}

/// How much of a root key is the link's secret; the rest is its version
/// and epoch (RingRTC's CallLinkRootKey).
const ROOT_KEY_SECRET_LEN: usize = CallLinkSecretParams::ROOT_KEY_MAX_BYTES_FOR_SHO;

/// The room's id in hex, as RingRTC's `derive_room_id`; None for a key
/// too short to be one.
pub fn room_id(root_key: &[u8]) -> Option<String> {
    let secret = root_key.get(..ROOT_KEY_SECRET_LEN)?;
    let mut room_id = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(None, secret)
        .expand(b"20230501-Signal-CallLinkRootKey-RoomId", &mut room_id)
        .expect("valid output length");
    Some(hex::encode(room_id))
}

/// What joining or reading a call link proves: that we have today's call
/// link credential. Mirrors `getCallLinkAuthCredentialPresentation`.
pub fn auth_presentation(
    credential: &CallLinkAuthCredential,
    redemption_time: u64,
    aci: Aci,
    root_key: &[u8],
) -> Vec<u8> {
    let secret = CallLinkSecretParams::derive_from_root_key(root_key);
    zkgroup::serialize(&credential.present(
        aci,
        zkgroup::Timestamp::from_epoch_seconds(redemption_time),
        generic_server_public_params(),
        &secret,
        randomness(),
    ))
}

/// The key the call server's endorsements are checked with.
pub fn endorsement_public_key() -> Vec<u8> {
    zkgroup::serialize(&server_public_params().get_endorsement_public_key())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateAuthRequest {
    create_call_link_credential_request: String,
}

#[derive(Deserialize)]
struct CreateAuthResponse {
    credential: String,
}

/// What creating a call link takes: the chat server's word that we may,
/// presented for the room, and the link's public params.
pub async fn create_presentation(
    chat: &AuthenticatedChatConnection,
    aci: Aci,
    room_id: &[u8],
    root_key: &[u8],
) -> std::result::Result<(Vec<u8>, Vec<u8>), NetError> {
    use base64::Engine as _;
    let base64 = &base64::engine::general_purpose::STANDARD;
    let context = CreateCallLinkCredentialRequestContext::new(room_id, randomness());
    let request = CreateAuthRequest {
        create_call_link_credential_request: base64
            .encode(zkgroup::serialize(&context.get_request())),
    };
    let response: CreateAuthResponse = net::send_json(
        chat,
        http::Method::POST,
        "/v1/call-link/create-auth",
        http::HeaderMap::new(),
        &request,
    )
    .await?;
    let response: CreateCallLinkCredentialResponse = base64
        .decode(&response.credential)
        .ok()
        .and_then(|bytes| zkgroup::deserialize(&bytes).ok())
        .ok_or(NetError::Account("malformed call link credential"))?;
    let credential = context
        .receive(response, aci, generic_server_public_params())
        .map_err(|_| NetError::Account("call link credential didn't verify"))?;
    let secret = CallLinkSecretParams::derive_from_root_key(root_key);
    let presentation = credential.present(
        room_id,
        aci,
        generic_server_public_params(),
        &secret,
        randomness(),
    );
    Ok((
        zkgroup::serialize(&presentation),
        zkgroup::serialize(&secret.get_public_params()),
    ))
}

impl Store {
    /// Keeps a call link, or updates it. Returns whether it was new.
    pub fn save_call_link(&self, link: &CallLink, now: u64) -> Result<bool> {
        let connection = self.connection();
        let known: Option<i64> = connection
            .query_row(
                "SELECT 1 FROM call_links WHERE room_id = ?1",
                [&link.room_id],
                |row| row.get(0),
            )
            .optional()?;
        connection.execute(
            "INSERT INTO call_links
                (room_id, root_key, admin_key, name, restrictions, revoked, expiration,
                 created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (room_id) DO UPDATE SET
                root_key = excluded.root_key,
                admin_key = COALESCE(excluded.admin_key, admin_key),
                name = excluded.name,
                restrictions = excluded.restrictions,
                revoked = excluded.revoked,
                expiration = excluded.expiration",
            params![
                link.room_id,
                link.root_key.as_slice(),
                link.admin_key.as_deref().map(|key| key.as_slice()),
                link.name,
                link.restrictions,
                link.revoked,
                link.expiration.map(|at| at as i64),
                now as i64,
            ],
        )?;
        Ok(known.is_none())
    }

    /// Keeps a call link our other device told us about, of which only
    /// the keys are known until the call server is asked. Returns its
    /// room id when it was new.
    pub fn remember_call_link(
        &self,
        root_key: &[u8],
        admin_key: Option<&[u8]>,
        now: u64,
    ) -> Result<Option<String>> {
        let Some(room_id) = room_id(root_key) else {
            return Ok(None);
        };
        let inserted = self.connection().execute(
            "INSERT INTO call_links (room_id, root_key, admin_key, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (room_id) DO UPDATE SET
                root_key = excluded.root_key,
                admin_key = COALESCE(excluded.admin_key, admin_key)
             WHERE root_key != excluded.root_key
                OR (excluded.admin_key IS NOT NULL AND admin_key IS NULL)",
            params![room_id, root_key, admin_key.filter(|key| !key.is_empty()), now as i64],
        )?;
        Ok((inserted > 0).then_some(room_id))
    }

    pub fn call_links(&self) -> Result<Vec<CallLink>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT room_id, root_key, admin_key, name, restrictions, revoked, expiration
             FROM call_links ORDER BY created_at DESC",
        )?;
        let links = statement
            .query_map([], |row| {
                Ok(CallLink {
                    room_id: row.get(0)?,
                    root_key: ByteBuf::from(row.get::<_, Vec<u8>>(1)?),
                    admin_key: row.get::<_, Option<Vec<u8>>>(2)?.map(ByteBuf::from),
                    name: row.get(3)?,
                    restrictions: row.get(4)?,
                    revoked: row.get(5)?,
                    expiration: row.get::<_, Option<i64>>(6)?.map(|at| at as u64),
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(links)
    }

    /// Returns whether there was such a link.
    pub fn delete_call_link(&self, room_id: &str) -> Result<bool> {
        let deleted = self
            .connection()
            .execute("DELETE FROM call_links WHERE room_id = ?1", [room_id])?;
        Ok(deleted > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_links_are_kept_with_their_admin_key() {
        let store = Store::open_in_memory().unwrap();
        let link = CallLink {
            room_id: "ab".into(),
            root_key: ByteBuf::from(vec![1; 16]),
            admin_key: Some(ByteBuf::from(vec![2; 16])),
            name: String::new(),
            restrictions: "admin_approval".into(),
            revoked: false,
            expiration: Some(5),
        };
        assert!(store.save_call_link(&link, 1).unwrap());
        // Reading it again from the server doesn't forget we're its admin.
        let renamed = CallLink {
            name: "Climbing".into(),
            admin_key: None,
            ..link.clone()
        };
        assert!(!store.save_call_link(&renamed, 2).unwrap());
        let links = store.call_links().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].name, "Climbing");
        assert_eq!(links[0].admin_key, link.admin_key);
        assert!(store.delete_call_link("ab").unwrap());
        assert!(store.call_links().unwrap().is_empty());
        assert!(!store.delete_call_link("ab").unwrap());
    }

    #[test]
    fn synced_call_links_keep_what_is_known() {
        let store = Store::open_in_memory().unwrap();
        let root_key = [7u8; 16];
        let room_id = store
            .remember_call_link(&root_key, None, 1)
            .unwrap()
            .unwrap();
        assert_eq!(store.remember_call_link(&root_key, None, 2).unwrap(), None);
        // Learning we're its admin counts as news.
        assert_eq!(
            store.remember_call_link(&root_key, Some(&[3; 16]), 3).unwrap(),
            Some(room_id.clone())
        );
        let links = store.call_links().unwrap();
        assert_eq!(links[0].room_id, room_id);
        assert_eq!(links[0].admin_key.as_deref().map(|key| key.as_slice()), Some(&[3u8; 16][..]));
        assert!(store.remember_call_link(&[1, 2], None, 4).unwrap().is_none());
    }

    const ROOM_ID_OF_1_TO_16: &str =
        "f165a23fb6c55fe43a2df7968ee10d67195ee8486929681a30aa06e891d2c6d4";

    #[test]
    fn room_ids_are_ringrtcs() {
        // RingRTC's derive_room_id of this key, from the calls library.
        let root_key: Vec<u8> = (1..=16).collect();
        assert_eq!(room_id(&root_key).unwrap(), ROOM_ID_OF_1_TO_16);
    }

    #[test]
    fn endorsement_key_comes_from_the_server_params() {
        assert!(!endorsement_public_key().is_empty());
    }
}
