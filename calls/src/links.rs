//! Call links' keys, which RingRTC formats and checks, answered right
//! away rather than as events: making a new link's keys, reading the key
//! of a signal.link/call URL and writing one.

use ringrtc::lite::call_links::{CallLinkRestrictions, CallLinkRootKey, CallLinkState as State};
use ringrtc::lite::http;
use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;

use crate::messages::CallLinkState;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Query {
    /// A new link's keys, like Signal-Desktop's `createCallLink`.
    GenerateCallLink,
    /// The key from a link's `#key=`.
    ParseCallLink { key: String },
    /// What goes after `#key=` for a root key.
    FormatCallLink { root_key: ByteBuf },
}

/// Empty when the key isn't one.
#[derive(Debug, Default, Serialize)]
pub struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_key: Option<ByteBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admin_key: Option<ByteBuf>,
    /// In hex, as Signal-Desktop keeps it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

fn rng() -> impl rand::CryptoRng {
    rand::rand_core::UnwrapErr(rand::rngs::SysRng)
}

fn with_key(root_key: CallLinkRootKey) -> Reply {
    Reply {
        room_id: Some(hex::encode(root_key.derive_room_id())),
        key: Some(root_key.to_formatted_string()),
        root_key: Some(ByteBuf::from(root_key.as_slice().to_vec())),
        ..Default::default()
    }
}

pub fn answer(query: Query) -> Reply {
    match query {
        Query::GenerateCallLink => Reply {
            admin_key: Some(ByteBuf::from(CallLinkRootKey::generate_admin_passkey(rng()))),
            ..with_key(CallLinkRootKey::generate(rng()))
        },
        Query::ParseCallLink { key } => CallLinkRootKey::try_from(key.as_str())
            .map(with_key)
            .unwrap_or_default(),
        Query::FormatCallLink { root_key } => CallLinkRootKey::try_from(root_key.as_slice())
            .map(with_key)
            .unwrap_or_default(),
    }
}

pub fn root_key(bytes: &[u8]) -> Option<CallLinkRootKey> {
    CallLinkRootKey::try_from(bytes)
        .inspect_err(|error| log::warn!("not a call link key: {error}"))
        .ok()
}

pub fn restrictions(name: &str) -> Option<CallLinkRestrictions> {
    match name {
        "none" => Some(CallLinkRestrictions::None),
        "admin_approval" => Some(CallLinkRestrictions::AdminApproval),
        _ => None,
    }
}

pub fn state(state: State) -> CallLinkState {
    CallLinkState {
        name: state.name,
        restrictions: match state.restrictions {
            CallLinkRestrictions::None => "none",
            CallLinkRestrictions::AdminApproval => "admin_approval",
            CallLinkRestrictions::Unknown => "unknown",
        },
        revoked: state.revoked,
        expiration: state
            .expiration
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64),
        root_key: ByteBuf::from(state.root_key.as_slice().to_vec()),
    }
}

/// A call server response's status and, if it worked, the link.
pub fn result(result: Result<State, http::ResponseStatus>) -> (u16, Option<CallLinkState>) {
    match result {
        Ok(link) => (200, Some(state(link))),
        Err(status) => (status.code, None),
    }
}
