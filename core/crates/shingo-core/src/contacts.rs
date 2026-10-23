//! The contact list the phone sends on request. We use it for what the
//! storage service doesn't have: each chat's disappearing message timer.
//! Mirrors Signal-Desktop's `ts/services/contactSync.preload.ts` and
//! `ts/textsecure/ContactsParser.preload.ts`.

use libsignal_core::Aci;
use prost::Message as _;

use crate::messages::ConversationKind;
use crate::proto;
use crate::store::{Result, Store};

/// The encoded `AttachmentPointer` of a list the phone sent, until we
/// have it.
pub const PENDING_ITEM: &str = "contact_sync_pending";
/// Whether we asked the phone for its list.
pub const REQUESTED_ITEM: &str = "contact_sync_requested";

/// The list is a stream of length-delimited `ContactDetails`, each
/// followed by its avatar's bytes.
pub fn parse(mut data: &[u8]) -> Vec<proto::ContactDetails> {
    let mut contacts = Vec::new();
    while !data.is_empty() {
        let Ok(length) = prost::encoding::decode_varint(&mut data) else {
            break;
        };
        let Some(frame) = data.get(..length as usize) else {
            break;
        };
        let Ok(details) = proto::ContactDetails::decode(frame) else {
            break;
        };
        let avatar = details
            .avatar
            .as_ref()
            .and_then(|avatar| avatar.length)
            .unwrap_or_default() as usize;
        data = data.get(frame.len() + avatar..).unwrap_or_default();
        contacts.push(details);
    }
    contacts
}

/// Applies the list's timers; returns the conversations that changed.
pub fn apply(store: &Store, contacts: &[proto::ContactDetails]) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for details in contacts {
        let aci = details
            .aci_binary
            .as_deref()
            .and_then(|bytes| uuid::Uuid::from_slice(bytes).ok())
            .map(Aci::from)
            .or_else(|| {
                details
                    .aci
                    .as_deref()
                    .and_then(Aci::parse_from_service_id_string)
            });
        let Some(aci) = aci else {
            continue;
        };
        let id = aci.service_id_string();
        store.ensure_conversation(&id, ConversationKind::Direct)?;
        if let Some(number) = details.number.as_deref().filter(|number| !number.is_empty()) {
            store.set_conversation_e164(&id, number)?;
        }
        let version = details.expire_timer_version.unwrap_or(1);
        if store.sync_timer(&id, details.expire_timer(), version)? {
            changed.push(id);
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_parse_and_bring_timers() {
        let alice = "00000000-0000-4000-8000-0000000000a1";
        let entries = [
            proto::ContactDetails {
                aci: Some(alice.into()),
                expire_timer: Some(3600),
                expire_timer_version: Some(4),
                avatar: Some(proto::contact_details::Avatar {
                    content_type: Some("image/png".into()),
                    length: Some(3),
                }),
                ..Default::default()
            },
            proto::ContactDetails {
                number: Some("+15550000123".into()),
                aci_binary: Some(uuid::Uuid::from_u128(0xb2).as_bytes().to_vec()),
                ..Default::default()
            },
        ];
        let mut data = Vec::new();
        for (index, details) in entries.iter().enumerate() {
            details.encode_length_delimited(&mut data).unwrap();
            if index == 0 {
                data.extend_from_slice(&[1, 2, 3]);
            }
        }
        let parsed = parse(&data);
        assert_eq!(parsed, entries);

        let store = Store::open_in_memory().unwrap();
        assert_eq!(apply(&store, &parsed).unwrap(), [alice]);
        assert_eq!(store.conversation_timer(alice).unwrap().seconds, 3600);
        let bob = Aci::from(uuid::Uuid::from_u128(0xb2)).service_id_string();
        assert_eq!(
            store.conversation(&bob).unwrap().unwrap().phone.as_deref(),
            Some("+15550000123")
        );
    }
}
