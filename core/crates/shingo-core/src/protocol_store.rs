//! libsignal's protocol store traits, backed by our SQLite database.
//!
//! One `ProtocolStore` represents one of our identities (ACI or PNI); the
//! identities of other people are shared between both.
//!
//! The traits are async, but every operation here is a quick synchronous
//! SQLite call, so callers drive libsignal's futures with a plain
//! `block_on` on a blocking thread.

use std::sync::Arc;

use async_trait::async_trait;
use libsignal_core::DeviceId;
use libsignal_protocol::{
    Direction, GenericSignedPreKey as _, IdentityChange, IdentityKey, IdentityKeyPair,
    IdentityKeyStore, KyberPreKeyId, KyberPreKeyRecord, KyberPreKeyStore, PreKeyId, PreKeyRecord,
    PreKeyStore, ProtocolAddress, PublicKey, SenderKeyRecord, SenderKeyStore, SessionRecord,
    SessionStore, SignalProtocolError, SignedPreKeyId, SignedPreKeyRecord, SignedPreKeyStore,
};
use rusqlite::{OptionalExtension as _, params};

use crate::store::{IdentityKind, Store};

type Result<T> = std::result::Result<T, SignalProtocolError>;

/// Our storage failing, as libsignal passes it through.
fn store_error(error: impl std::fmt::Display) -> SignalProtocolError {
    SignalProtocolError::InvalidState(STORE, error.to_string())
}

const STORE: &str = "store";

/// Whether an error came out of `store_error`.
pub(crate) fn is_store_error(error: &SignalProtocolError) -> bool {
    matches!(error, SignalProtocolError::InvalidState(STORE, _))
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

/// Told the address of a contact whose identity key changed.
pub type IdentityChanges = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
pub struct ProtocolStore {
    store: Arc<Store>,
    kind: IdentityKind,
    identity: IdentityKeyPair,
    registration_id: u32,
    identity_changes: Option<IdentityChanges>,
}

impl ProtocolStore {
    pub fn new(
        store: Arc<Store>,
        kind: IdentityKind,
        identity: IdentityKeyPair,
        registration_id: u32,
    ) -> Self {
        Self {
            store,
            kind,
            identity,
            registration_id,
            identity_changes: None,
        }
    }

    pub fn with_identity_changes(mut self, changes: IdentityChanges) -> Self {
        self.identity_changes = Some(changes);
        self
    }

    /// The same for the identity that goes with our number.
    pub fn for_number(&self, identity: IdentityKeyPair, registration_id: u32) -> Self {
        Self {
            kind: IdentityKind::Pni,
            identity,
            registration_id,
            ..self.clone()
        }
    }

    fn blob(&self, sql: &str, params: impl rusqlite::Params) -> Result<Option<Vec<u8>>> {
        self.store
            .connection()
            .query_row(sql, params, |row| row.get(0))
            .optional()
            .map_err(store_error)
    }

    /// Closes the sessions with someone's other devices, as those have
    /// another key now too: Signal-Desktop's `archiveSiblingSessions`.
    async fn archive_sibling_sessions(&mut self, address: &ProtocolAddress) -> Result<()> {
        let devices = self
            .store
            .session_devices(self.kind, address.name())
            .map_err(store_error)?;
        for device in devices {
            let Ok(device) = DeviceId::try_from(device) else {
                continue;
            };
            if device == address.device_id() {
                continue;
            }
            let sibling = ProtocolAddress::new(address.name().to_owned(), device);
            if let Some(mut session) = self.load_session(&sibling).await? {
                session.archive_current_state()?;
                self.store_session(&sibling, &session).await?;
            }
        }
        Ok(())
    }

    fn execute(&self, sql: &str, params: impl rusqlite::Params) -> Result<()> {
        self.store
            .connection()
            .execute(sql, params)
            .map(|_| ())
            .map_err(store_error)
    }
}

#[async_trait(?Send)]
impl IdentityKeyStore for ProtocolStore {
    async fn get_identity_key_pair(&self) -> Result<IdentityKeyPair> {
        Ok(self.identity)
    }

    async fn get_local_registration_id(&self) -> Result<u32> {
        Ok(self.registration_id)
    }

    async fn save_identity(
        &mut self,
        address: &ProtocolAddress,
        identity: &IdentityKey,
    ) -> Result<IdentityChange> {
        let existing = self
            .store
            .identity(address.name())
            .map_err(store_error)?;
        if existing.as_ref().map(|(key, _)| key) == Some(identity) {
            return Ok(IdentityChange::NewOrUnchanged);
        }
        // A verified contact's new key waits for the user, as in
        // Signal-Desktop's `saveIdentity`.
        let verified = existing
            .as_ref()
            .map(|(_, verified)| verified.after_change())
            .unwrap_or_default();
        self.execute(
            "INSERT INTO identities (address, public_key, first_seen, verified)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (address) DO UPDATE SET
                public_key = excluded.public_key,
                first_seen = excluded.first_seen,
                verified = excluded.verified",
            params![
                address.name(),
                identity.serialize().as_ref(),
                now_millis(),
                verified.column()
            ],
        )?;
        if existing.is_some() {
            log::warn!("identity key changed for {}", address.name());
            self.archive_sibling_sessions(address).await?;
            if let Some(changes) = &self.identity_changes {
                changes(address.name());
            }
        }
        Ok(IdentityChange::from_changed(existing.is_some()))
    }

    async fn is_trusted_identity(
        &self,
        address: &ProtocolAddress,
        identity: &IdentityKey,
        direction: Direction,
    ) -> Result<bool> {
        // Trust on first use, and send to no other key than the one we have
        // for them, nor to one that waits for the user's OK, like
        // Signal-Desktop's isTrustedForSending.
        if direction == Direction::Receiving {
            return Ok(true);
        }
        let stored = self
            .store
            .identity(address.name())
            .map_err(store_error)?;
        Ok(match stored {
            None => true,
            Some((key, _)) => {
                key == *identity
                    && !self.store.needs_approval(address.name()).map_err(store_error)?
            }
        })
    }

    async fn get_identity(&self, address: &ProtocolAddress) -> Result<Option<IdentityKey>> {
        self.blob(
            "SELECT public_key FROM identities WHERE address = ?1",
            [address.name()],
        )?
        .map(|bytes| IdentityKey::decode(&bytes))
        .transpose()
    }
}

#[async_trait(?Send)]
impl SessionStore for ProtocolStore {
    async fn load_session(&self, address: &ProtocolAddress) -> Result<Option<SessionRecord>> {
        self.blob(
            "SELECT record FROM sessions WHERE identity = ?1 AND address = ?2 AND device = ?3",
            params![
                self.kind.column(),
                address.name(),
                u32::from(address.device_id())
            ],
        )?
        .map(|bytes| SessionRecord::deserialize(&bytes))
        .transpose()
    }

    async fn store_session(
        &mut self,
        address: &ProtocolAddress,
        record: &SessionRecord,
    ) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO sessions (identity, address, device, record)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                self.kind.column(),
                address.name(),
                u32::from(address.device_id()),
                record.serialize()?,
            ],
        )
    }
}

#[async_trait(?Send)]
impl PreKeyStore for ProtocolStore {
    async fn get_pre_key(&self, id: PreKeyId) -> Result<PreKeyRecord> {
        self.blob(
            "SELECT record FROM prekeys WHERE identity = ?1 AND id = ?2",
            params![self.kind.column(), u32::from(id)],
        )?
        .map(|bytes| PreKeyRecord::deserialize(&bytes))
        .transpose()?
        .ok_or(SignalProtocolError::InvalidPreKeyId)
    }

    async fn save_pre_key(&mut self, id: PreKeyId, record: &PreKeyRecord) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO prekeys (identity, id, record) VALUES (?1, ?2, ?3)",
            params![self.kind.column(), u32::from(id), record.serialize()?],
        )
    }

    async fn remove_pre_key(&mut self, id: PreKeyId) -> Result<()> {
        self.execute(
            "DELETE FROM prekeys WHERE identity = ?1 AND id = ?2",
            params![self.kind.column(), u32::from(id)],
        )
    }
}

#[async_trait(?Send)]
impl SignedPreKeyStore for ProtocolStore {
    async fn get_signed_pre_key(&self, id: SignedPreKeyId) -> Result<SignedPreKeyRecord> {
        self.blob(
            "SELECT record FROM signed_prekeys WHERE identity = ?1 AND id = ?2",
            params![self.kind.column(), u32::from(id)],
        )?
        .map(|bytes| SignedPreKeyRecord::deserialize(&bytes))
        .transpose()?
        .ok_or(SignalProtocolError::InvalidSignedPreKeyId)
    }

    async fn save_signed_pre_key(
        &mut self,
        _id: SignedPreKeyId,
        record: &SignedPreKeyRecord,
    ) -> Result<()> {
        self.store
            .save_signed_prekey(self.kind, record)
            .map_err(store_error)
    }
}

#[async_trait(?Send)]
impl KyberPreKeyStore for ProtocolStore {
    async fn get_kyber_pre_key(&self, id: KyberPreKeyId) -> Result<KyberPreKeyRecord> {
        self.blob(
            "SELECT record FROM kyber_prekeys WHERE identity = ?1 AND id = ?2",
            params![self.kind.column(), u32::from(id)],
        )?
        .map(|bytes| KyberPreKeyRecord::deserialize(&bytes))
        .transpose()?
        .ok_or(SignalProtocolError::InvalidKyberPreKeyId)
    }

    async fn save_kyber_pre_key(
        &mut self,
        _id: KyberPreKeyId,
        record: &KyberPreKeyRecord,
    ) -> Result<()> {
        self.store
            .save_kyber_prekey(self.kind, record, false)
            .map_err(store_error)
    }

    async fn mark_kyber_pre_key_used(
        &mut self,
        id: KyberPreKeyId,
        signed_id: SignedPreKeyId,
        base_key: &PublicKey,
    ) -> Result<()> {
        let is_last_resort: Option<bool> = self
            .store
            .connection()
            .query_row(
                "SELECT is_last_resort FROM kyber_prekeys WHERE identity = ?1 AND id = ?2",
                params![self.kind.column(), u32::from(id)],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_error)?;
        match is_last_resort {
            None => Err(SignalProtocolError::InvalidKyberPreKeyId),
            Some(false) => self.execute(
                "DELETE FROM kyber_prekeys WHERE identity = ?1 AND id = ?2",
                params![self.kind.column(), u32::from(id)],
            ),
            Some(true) => {
                // A last-resort key stays, but the same pre-key combination
                // must never be accepted twice with the same base key.
                let inserted = self
                    .store
                    .connection()
                    .execute(
                        "INSERT OR IGNORE INTO kyber_base_keys
                            (identity, kyber_id, signed_id, base_key)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![
                            self.kind.column(),
                            u32::from(id),
                            u32::from(signed_id),
                            base_key.serialize().as_ref(),
                        ],
                    )
                    .map_err(store_error)?;
                if inserted == 0 {
                    return Err(SignalProtocolError::InvalidMessage(
                        libsignal_protocol::CiphertextMessageType::PreKey,
                        "reused base key".to_owned(),
                    ));
                }
                Ok(())
            }
        }
    }
}

#[async_trait(?Send)]
impl SenderKeyStore for ProtocolStore {
    async fn store_sender_key(
        &mut self,
        sender: &ProtocolAddress,
        distribution_id: uuid::Uuid,
        record: &SenderKeyRecord,
    ) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO sender_keys (address, device, distribution_id, record)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                sender.name(),
                u32::from(sender.device_id()),
                distribution_id.to_string(),
                record.serialize()?,
            ],
        )
    }

    async fn load_sender_key(
        &mut self,
        sender: &ProtocolAddress,
        distribution_id: uuid::Uuid,
    ) -> Result<Option<SenderKeyRecord>> {
        self.blob(
            "SELECT record FROM sender_keys
             WHERE address = ?1 AND device = ?2 AND distribution_id = ?3",
            params![
                sender.name(),
                u32::from(sender.device_id()),
                distribution_id.to_string()
            ],
        )?
        .map(|bytes| SenderKeyRecord::deserialize(&bytes))
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use libsignal_protocol::KeyPair;

    use super::*;
    use crate::safety::VerifiedState;

    fn store() -> ProtocolStore {
        let identity = IdentityKeyPair::generate(&mut rand::rng());
        ProtocolStore::new(
            Arc::new(Store::open_in_memory().unwrap()),
            IdentityKind::Aci,
            identity,
            42,
        )
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        futures::executor::block_on(future)
    }

    #[test]
    fn identity_changes_are_reported() {
        let mut store = store();
        let address = ProtocolAddress::new("someone".into(), DeviceId::new(1).unwrap());
        let first = IdentityKey::new(KeyPair::generate(&mut rand::rng()).public_key);
        let second = IdentityKey::new(KeyPair::generate(&mut rand::rng()).public_key);

        assert_eq!(
            block_on(store.save_identity(&address, &first)).unwrap(),
            IdentityChange::NewOrUnchanged
        );
        assert_eq!(
            block_on(store.save_identity(&address, &first)).unwrap(),
            IdentityChange::NewOrUnchanged
        );
        assert_eq!(
            block_on(store.save_identity(&address, &second)).unwrap(),
            IdentityChange::ReplacedExisting
        );
        assert_eq!(block_on(store.get_identity(&address)).unwrap(), Some(second));
    }

    #[test]
    fn verified_contacts_with_new_keys_wait_for_the_user() {
        let changed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut store = store().with_identity_changes({
            let changed = changed.clone();
            Arc::new(move |address: &str| changed.lock().unwrap().push(address.to_owned()))
        });
        let address = ProtocolAddress::new("someone".into(), DeviceId::new(1).unwrap());
        let first = IdentityKey::new(KeyPair::generate(&mut rand::rng()).public_key);
        let second = IdentityKey::new(KeyPair::generate(&mut rand::rng()).public_key);
        let trusted = |store: &ProtocolStore, key| {
            block_on(store.is_trusted_identity(&address, key, Direction::Sending)).unwrap()
        };

        block_on(store.save_identity(&address, &first)).unwrap();
        assert!(changed.lock().unwrap().is_empty(), "a first key isn't a change");
        store.store.set_verified("someone", true, false, 1).unwrap();
        assert!(trusted(&store, &first));
        assert!(!trusted(&store, &second), "a verified key can't be swapped");

        block_on(store.save_identity(&address, &second)).unwrap();
        assert_eq!(*changed.lock().unwrap(), ["someone"]);
        assert_eq!(
            store.store.identity("someone").unwrap().unwrap().1,
            VerifiedState::Unverified
        );
        assert!(!trusted(&store, &second));
        store.store.approve_identities("someone").unwrap();
        assert!(trusted(&store, &second));
    }

    #[test]
    fn last_resort_kyber_rejects_reused_base_key() {
        let mut store = store();
        let record = KyberPreKeyRecord::generate(
            libsignal_protocol::kem::KeyType::Kyber1024,
            KyberPreKeyId::from(7),
            store.identity.private_key(),
        )
        .unwrap();
        store.store.save_kyber_prekey(IdentityKind::Aci, &record, true).unwrap();
        let base = KeyPair::generate(&mut rand::rng()).public_key;

        block_on(store.mark_kyber_pre_key_used(7.into(), 1.into(), &base)).unwrap();
        assert!(block_on(store.mark_kyber_pre_key_used(7.into(), 1.into(), &base)).is_err());
        assert!(block_on(store.get_kyber_pre_key(7.into())).is_ok());
    }
}
