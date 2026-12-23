//! Safety numbers: comparing identity keys with a contact, marking them
//! verified, and telling the user when a contact's key changes. Mirrors
//! Signal-Desktop's `ts/util/safetyNumber.preload.ts` and the verified
//! states of `ts/SignalProtocolStore.preload.ts`.

use libsignal_core::Aci;
use libsignal_protocol::{Fingerprint, FingerprintError, IdentityKey};
use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;

use crate::groups::{GroupChange, GroupUpdate};
use crate::messages::Message;
use crate::proto;
use crate::store::{Result, Store, StoreError};

/// Safety numbers made from ACIs rather than phone numbers, from
/// `safetyNumber.preload.ts`.
const ITERATIONS: u32 = 5200;
const VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifiedState {
    #[default]
    Default,
    Verified,
    /// It was verified, then the key changed: sending to them waits until
    /// the user looks at it.
    Unverified,
}

impl VerifiedState {
    pub(crate) fn column(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::Verified => 1,
            Self::Unverified => 2,
        }
    }

    pub(crate) fn from_column(value: i64) -> Self {
        match value {
            1 => Self::Verified,
            2 => Self::Unverified,
            _ => Self::Default,
        }
    }

    /// What a new key for the contact leaves.
    pub(crate) fn after_change(self) -> Self {
        match self {
            Self::Default => Self::Default,
            Self::Verified | Self::Unverified => Self::Unverified,
        }
    }

    pub(crate) fn from_proto(state: proto::verified::State) -> Self {
        match state {
            proto::verified::State::Default => Self::Default,
            proto::verified::State::Verified => Self::Verified,
            proto::verified::State::Unverified => Self::Unverified,
        }
    }

    pub(crate) fn proto(self) -> proto::verified::State {
        match self {
            Self::Default => proto::verified::State::Default,
            Self::Verified => proto::verified::State::Verified,
            Self::Unverified => proto::verified::State::Unverified,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SafetyNumber {
    pub conversation_id: String,
    /// Sixty digits, read in blocks of five.
    pub digits: String,
    /// What the other side's app scans.
    #[serde(with = "serde_bytes")]
    pub qr: Vec<u8>,
    pub verified: VerifiedState,
}

impl Store {
    /// A contact's identity key and how far we trust it.
    pub fn identity(&self, id: &str) -> Result<Option<(IdentityKey, VerifiedState)>> {
        let found: Option<(Vec<u8>, i64)> = self
            .connection()
            .query_row(
                "SELECT public_key, verified FROM identities WHERE address = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        found
            .map(|(key, verified)| {
                Ok((
                    IdentityKey::decode(&key)?,
                    VerifiedState::from_column(verified),
                ))
            })
            .transpose()
    }

    /// `None` until we have their key, which comes with their first message
    /// or our first message to them.
    pub fn safety_number(
        &self,
        id: &str,
        our_aci: &str,
        our_key: &IdentityKey,
    ) -> Result<Option<SafetyNumber>> {
        let Some((their_key, verified)) = self.identity(id)? else {
            return Ok(None);
        };
        let (Some(ours), Some(theirs)) = (
            Aci::parse_from_service_id_string(our_aci),
            Aci::parse_from_service_id_string(id),
        ) else {
            return Ok(None);
        };
        let fingerprint = Fingerprint::new(
            VERSION,
            ITERATIONS,
            uuid::Uuid::from(ours).as_bytes(),
            our_key,
            uuid::Uuid::from(theirs).as_bytes(),
            &their_key,
        );
        let failed = |error: FingerprintError| StoreError::Fingerprint(format!("{error:?}"));
        let fingerprint = fingerprint.map_err(failed)?;
        Ok(Some(SafetyNumber {
            conversation_id: id.to_owned(),
            digits: fingerprint.display_string().map_err(failed)?,
            qr: fingerprint.scannable.serialize().map_err(failed)?,
            verified,
        }))
    }

    /// We verified, or unverified, the key we have for `id`; `elsewhere`
    /// when that happened on another of our devices. Returns the notice,
    /// if the state changed.
    pub fn set_verified(
        &self,
        id: &str,
        verified: bool,
        elsewhere: bool,
        at: u64,
    ) -> Result<Option<Message>> {
        let Some((_, current)) = self.identity(id)? else {
            return Ok(None);
        };
        let state = if verified {
            VerifiedState::Verified
        } else {
            VerifiedState::Default
        };
        if current == state {
            return Ok(None);
        }
        // Having looked at the key, the user agrees to it.
        self.connection().execute(
            "UPDATE identities SET verified = ?2, approval = 0 WHERE address = ?1",
            params![id, state.column()],
        )?;
        // Approving a changed key isn't a change of verification, and a
        // contact we never wrote with gets no chat for it.
        let active: Option<i64> = self
            .connection()
            .query_row(
                "SELECT last_activity FROM conversations WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if (current == VerifiedState::Unverified && !verified) || active.unwrap_or_default() == 0 {
            return Ok(None);
        }
        let local_aci = self.local_aci();
        self.insert_group_change(
            id,
            &local_aci,
            0,
            at,
            at,
            &GroupChange {
                actor: Some(local_aci.clone()),
                revision: 0,
                updates: vec![GroupUpdate::Verified {
                    member: id.to_owned(),
                    verified,
                    elsewhere,
                }],
            },
        )
    }

    /// The phone verified a contact, through a sync message or its storage
    /// record. Applies to the key we have; a different key is left for its
    /// next message to bring. Returns the notice when `notice` and it
    /// changed something.
    pub fn apply_verified_elsewhere(
        &self,
        id: &str,
        key: &IdentityKey,
        state: VerifiedState,
        notice: bool,
        at: u64,
    ) -> Result<Option<Message>> {
        match self.identity(id)? {
            None => {
                self.connection().execute(
                    "INSERT OR IGNORE INTO identities (address, public_key, first_seen, verified)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![id, key.serialize().as_ref(), at as i64, state.column()],
                )?;
                Ok(None)
            }
            Some((ours, _)) if ours != *key => {
                log::info!("the phone verified a key we don't have yet for {id}");
                Ok(None)
            }
            Some((_, current)) if current == state => Ok(None),
            Some(_) if notice => {
                self.set_verified(id, state == VerifiedState::Verified, true, at)
            }
            Some(_) => {
                self.connection().execute(
                    "UPDATE identities SET verified = ?2 WHERE address = ?1",
                    params![id, state.column()],
                )?;
                Ok(None)
            }
        }
    }

    /// `id`'s key changed: a notice in our chat with them and in the
    /// groups we share, like Signal-Desktop's `addKeyChange`.
    pub fn insert_key_change_notices(&self, id: &str, at: u64) -> Result<Vec<Message>> {
        let conversations: Vec<String> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT c.id FROM conversations c
                 WHERE c.last_activity > 0
                    AND (c.id = ?1 OR c.id IN (
                        SELECT g.group_id FROM group_members g
                        JOIN groups ON groups.id = g.group_id AND groups.is_member = 1
                        WHERE g.member = ?1))",
            )?;
            statement
                .query_map([id], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        let mut notices = Vec::new();
        // Messages are unique by author and time, so each notice gets its
        // own millisecond.
        for (index, conversation_id) in conversations.iter().enumerate() {
            let sent_at = at + index as u64;
            let notice = self.insert_group_change(
                conversation_id,
                id,
                0,
                sent_at,
                sent_at,
                &GroupChange {
                    actor: None,
                    revision: 0,
                    updates: vec![GroupUpdate::SafetyNumberChanged {
                        member: id.to_owned(),
                    }],
                },
            )?;
            notices.extend(notice);
        }
        Ok(notices)
    }

    /// Whether sending to someone waits for the user's OK: their key
    /// changed after we verified it, or as we were sending to them.
    pub fn needs_approval(&self, id: &str) -> Result<bool> {
        Ok(self
            .connection()
            .query_row(
                "SELECT verified = 2 OR approval = 1 FROM identities WHERE address = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Someone's key turned out to be another one as we were sending to
    /// them: that waits for the user, like Signal-Desktop's
    /// conversationStoppedByMissingVerification.
    pub fn require_approval(&self, id: &str) -> Result<()> {
        self.connection()
            .execute("UPDATE identities SET approval = 1 WHERE address = ?1", [id])?;
        Ok(())
    }

    /// The user saw that these keys changed and sends anyway.
    pub fn approve_identities(&self, conversation_id: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE identities SET approval = 0,
                verified = CASE verified WHEN 2 THEN 0 ELSE verified END
             WHERE (verified = 2 OR approval = 1) AND (address = ?1
                OR address IN (SELECT member FROM group_members WHERE group_id = ?1))",
            [conversation_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use libsignal_protocol::IdentityKeyPair;

    use super::*;
    use crate::messages::ConversationKind;

    fn save_identity(store: &Store, id: &str, key: &IdentityKey, verified: VerifiedState) {
        store
            .connection()
            .execute(
                "INSERT OR REPLACE INTO identities (address, public_key, first_seen, verified)
                 VALUES (?1, ?2, 0, ?3)",
                params![id, key.serialize().as_ref(), verified.column()],
            )
            .unwrap();
    }

    #[test]
    fn safety_numbers_match_on_both_sides() {
        let store = Store::open_in_memory().unwrap();
        let alice = Aci::from(uuid::Uuid::from_u128(1)).service_id_string();
        let bob = Aci::from(uuid::Uuid::from_u128(2)).service_id_string();
        let alice_key = *IdentityKeyPair::generate(&mut rand::rng()).identity_key();
        let bob_key = *IdentityKeyPair::generate(&mut rand::rng()).identity_key();

        assert!(store.safety_number(&bob, &alice, &alice_key).unwrap().is_none());
        save_identity(&store, &bob, &bob_key, VerifiedState::Default);
        save_identity(&store, &alice, &alice_key, VerifiedState::Default);
        let alices = store.safety_number(&bob, &alice, &alice_key).unwrap().unwrap();
        let bobs = store.safety_number(&alice, &bob, &bob_key).unwrap().unwrap();
        assert_eq!(alices.digits.len(), 60);
        assert_eq!(alices.digits, bobs.digits);
        assert_ne!(alices.qr, bobs.qr);
    }

    #[test]
    fn verifying_leaves_notices_once() {
        let store = Store::open_in_memory().unwrap();
        let bob = Aci::from(uuid::Uuid::from_u128(2)).service_id_string();
        store.ensure_conversation(&bob, ConversationKind::Direct).unwrap();
        store
            .connection()
            .execute("UPDATE conversations SET last_activity = 50 WHERE id = ?1", [&bob])
            .unwrap();
        let key = *IdentityKeyPair::generate(&mut rand::rng()).identity_key();
        save_identity(&store, &bob, &key, VerifiedState::Default);

        let notice = store.set_verified(&bob, true, false, 100).unwrap().unwrap();
        assert!(notice.body.ends_with("as verified."), "{}", notice.body);
        assert!(store.set_verified(&bob, true, false, 200).unwrap().is_none());
        assert_eq!(store.identity(&bob).unwrap().unwrap().1, VerifiedState::Verified);

        let other = *IdentityKeyPair::generate(&mut rand::rng()).identity_key();
        assert!(
            store
                .apply_verified_elsewhere(&bob, &other, VerifiedState::Default, true, 300)
                .unwrap()
                .is_none(),
            "another key isn't ours to unverify"
        );
        let notice = store
            .apply_verified_elsewhere(&bob, &key, VerifiedState::Default, true, 400)
            .unwrap()
            .unwrap();
        assert!(notice.body.contains("not verified from another device"), "{}", notice.body);
    }

    #[test]
    fn key_changes_show_where_we_talk() {
        let store = Store::open_in_memory().unwrap();
        let bob = Aci::from(uuid::Uuid::from_u128(2)).service_id_string();
        store.ensure_conversation(&bob, ConversationKind::Direct).unwrap();
        assert!(store.insert_key_change_notices(&bob, 100).unwrap().is_empty());

        store
            .connection()
            .execute("UPDATE conversations SET last_activity = 50 WHERE id = ?1", [&bob])
            .unwrap();
        let notices = store.insert_key_change_notices(&bob, 100).unwrap();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].body.starts_with("Your safety number with "));
    }
}
