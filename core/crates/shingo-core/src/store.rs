//! Local SQLite storage for account state and, later, messages.
//!
//! TODO: the database is not encrypted at rest yet. SQLCipher has to be
//! built against the BoringSSL that libsignal already links, or the two
//! crypto libraries collide inside libshingocore.

use std::path::Path;
use std::sync::Mutex;

use libsignal_protocol::{GenericSignedPreKey as _, KyberPreKeyRecord, SignedPreKeyRecord};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Which of our two identities a key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityKind {
    Aci,
    Pni,
}

impl IdentityKind {
    pub(crate) fn column(self) -> &'static str {
        match self {
            Self::Aci => "aci",
            Self::Pni => "pni",
        }
    }
}

const MIGRATIONS: &[&str] = &[
    // 1: account items and the keys we publish.
    "CREATE TABLE items (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE signed_prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (identity, id)
    );
    CREATE TABLE kyber_prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        is_last_resort INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (identity, id)
    );
    CREATE TABLE prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (identity, id)
    );",
    // 2: Signal protocol state, conversations and messages.
    "CREATE TABLE sessions (
        identity TEXT NOT NULL,
        address TEXT NOT NULL,
        device INTEGER NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (identity, address, device)
    );
    CREATE TABLE identities (
        address TEXT PRIMARY KEY,
        public_key BLOB NOT NULL,
        first_seen INTEGER NOT NULL,
        verified INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE sender_keys (
        address TEXT NOT NULL,
        device INTEGER NOT NULL,
        distribution_id TEXT NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (address, device, distribution_id)
    );
    CREATE TABLE kyber_base_keys (
        identity TEXT NOT NULL,
        kyber_id INTEGER NOT NULL,
        signed_id INTEGER NOT NULL,
        base_key BLOB NOT NULL,
        PRIMARY KEY (identity, kyber_id, signed_id, base_key)
    );
    CREATE TABLE conversations (
        id TEXT PRIMARY KEY,
        kind INTEGER NOT NULL,
        title TEXT,
        e164 TEXT,
        profile_key BLOB,
        profile_name TEXT,
        profile_fetched_key BLOB,
        last_activity INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        conversation_id TEXT NOT NULL REFERENCES conversations (id),
        author TEXT NOT NULL,
        author_device INTEGER NOT NULL,
        sent_at INTEGER NOT NULL,
        received_at INTEGER NOT NULL,
        outgoing INTEGER NOT NULL,
        body TEXT,
        status INTEGER NOT NULL,
        read INTEGER NOT NULL,
        UNIQUE (author, sent_at)
    );
    CREATE INDEX messages_by_conversation ON messages (conversation_id, sent_at);
    CREATE INDEX unread_messages ON messages (conversation_id) WHERE read = 0;",
    // 3: decrypted avatars, keyed by service id.
    "CREATE TABLE avatars (
        id TEXT PRIMARY KEY,
        remote_path TEXT NOT NULL,
        image BLOB NOT NULL
    );",
];

pub struct Store {
    connection: Mutex<Connection>,
    protocol: Mutex<()>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let store = Self {
            connection: Mutex::new(connection),
            protocol: Mutex::new(()),
        };
        store.migrate()?;
        Ok(store)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let store = Self {
            connection: Mutex::new(Connection::open_in_memory()?),
            protocol: Mutex::new(()),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Held around every libsignal operation that reads and then writes
    /// session state, so a send and a receive can't interleave on one
    /// ratchet. Never hold it across network requests.
    pub fn protocol_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.protocol.lock().expect("not poisoned")
    }

    pub(crate) fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection.lock().expect("not poisoned")
    }

    fn migrate(&self) -> Result<()> {
        let mut connection = self.connection();
        let version: i64 =
            connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let applied = usize::try_from(version).unwrap_or(0);
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(applied) {
            let transaction = connection.transaction()?;
            transaction.execute_batch(migration)?;
            transaction.pragma_update(None, "user_version", index as i64 + 1)?;
            transaction.commit()?;
            log::info!("database migrated to version {}", index + 1);
        }
        Ok(())
    }

    pub fn item<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .connection()
            .query_row("SELECT value FROM items WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(value.map(|value| serde_json::from_str(&value)).transpose()?)
    }

    pub fn put_item<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.connection().execute(
            "INSERT INTO items (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn save_signed_prekey(&self, kind: IdentityKind, record: &SignedPreKeyRecord) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO signed_prekeys (identity, id, record, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                kind.column(),
                u32::from(record.id()?),
                record.serialize()?,
                record.timestamp()?.epoch_millis() as i64,
            ],
        )?;
        Ok(())
    }

    pub fn save_kyber_prekey(
        &self,
        kind: IdentityKind,
        record: &KyberPreKeyRecord,
        is_last_resort: bool,
    ) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO kyber_prekeys (identity, id, record, is_last_resort, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                kind.column(),
                u32::from(record.id()?),
                record.serialize()?,
                is_last_resort,
                record.timestamp()?.epoch_millis() as i64,
            ],
        )?;
        Ok(())
    }

    pub fn session_devices(&self, kind: IdentityKind, address: &str) -> Result<Vec<u32>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT device FROM sessions WHERE identity = ?1 AND address = ?2 ORDER BY device",
        )?;
        let devices = statement.query_map(params![kind.column(), address], |row| row.get(0))?;
        Ok(devices.collect::<std::result::Result<_, _>>()?)
    }

    pub fn delete_sessions(&self, kind: IdentityKind, address: &str, devices: &[u32]) -> Result<()> {
        let connection = self.connection();
        for device in devices {
            connection.execute(
                "DELETE FROM sessions WHERE identity = ?1 AND address = ?2 AND device = ?3",
                params![kind.column(), address, device],
            )?;
        }
        Ok(())
    }

    /// The avatar stored for `id`, with the CDN path it came from.
    pub fn avatar(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT remote_path, image FROM avatars WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn set_avatar(&self, id: &str, avatar: Option<(&str, &[u8])>) -> Result<()> {
        let connection = self.connection();
        match avatar {
            Some((path, image)) => connection.execute(
                "INSERT OR REPLACE INTO avatars (id, remote_path, image) VALUES (?1, ?2, ?3)",
                params![id, path, image],
            )?,
            None => connection.execute("DELETE FROM avatars WHERE id = ?1", [id])?,
        };
        Ok(())
    }

    /// Forgets everything, used when linking replaces a previous account.
    pub fn clear(&self) -> Result<()> {
        self.connection().execute_batch(
            "DELETE FROM items;
             DELETE FROM signed_prekeys;
             DELETE FROM kyber_prekeys;
             DELETE FROM prekeys;
             DELETE FROM sessions;
             DELETE FROM identities;
             DELETE FROM sender_keys;
             DELETE FROM kyber_base_keys;
             DELETE FROM messages;
             DELETE FROM conversations;
             DELETE FROM avatars;",
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_round_trip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.item::<u32>("missing").unwrap(), None);
        store.put_item("answer", &42u32).unwrap();
        store.put_item("answer", &43u32).unwrap();
        assert_eq!(store.item::<u32>("answer").unwrap(), Some(43));
        store.clear().unwrap();
        assert_eq!(store.item::<u32>("answer").unwrap(), None);
    }
}
