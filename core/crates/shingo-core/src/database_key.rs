//! The key our database is encrypted with, like Signal-Desktop's
//! (`app/main.main.ts`, getSQLKey): 32 random bytes kept in the system
//! keychain through the Secret Service (KWallet, GNOME Keyring...).
//! `key.json` next to the database says which entry holds it. Without a
//! keychain it holds the key itself, like Signal-Desktop's "basic"
//! safeStorage backend: then the database is only as safe as that file.

use std::collections::HashMap;
use std::path::Path;

use secret_service::EncryptionType;
use secret_service::blocking::SecretService;
use serde::{Deserialize, Serialize};

pub type Key = [u8; 32];

const FILE: &str = "key.json";
const LABEL: &str = "Shingo database key";
const APPLICATION: &str = "shingo";

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum KeyFile {
    /// In the keychain, under this id.
    Keychain { id: String },
    /// Here, as there was no keychain to keep it.
    Plain {
        #[serde(with = "crate::account::base64_bytes")]
        key: Vec<u8>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error(
        "the system keychain didn't give Shingo its database key ({0}); \
         if it's locked, unlock it and start Shingo again"
    )]
    Keychain(String),
    #[error("the database key is missing from the system keychain")]
    Missing,
    #[error("the database is encrypted, but key.json is gone")]
    NoKeyFile,
    #[error("key.json: {0}")]
    File(String),
}

impl From<secret_service::Error> for KeyError {
    fn from(error: secret_service::Error) -> Self {
        Self::Keychain(error.to_string())
    }
}

/// The key of the database in `dir`, made the first time, in the keychain
/// if `keychain`.
pub fn load_or_create(
    dir: &Path,
    database_exists_encrypted: bool,
    keychain: bool,
) -> Result<Key, KeyError> {
    let path = dir.join(FILE);
    match std::fs::read(&path) {
        Ok(data) => {
            let file: KeyFile =
                serde_json::from_slice(&data).map_err(|error| KeyError::File(error.to_string()))?;
            match file {
                KeyFile::Keychain { id } => from_keychain(&id),
                KeyFile::Plain { key } => {
                    key.try_into().map_err(|_| KeyError::File("bad key".into()))
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if database_exists_encrypted {
                return Err(KeyError::NoKeyFile);
            }
            create(&path, keychain)
        }
        Err(error) => Err(KeyError::File(error.to_string())),
    }
}

fn create(path: &Path, keychain: bool) -> Result<Key, KeyError> {
    let key: Key = rand::random();
    let file = if !keychain {
        KeyFile::Plain { key: key.to_vec() }
    } else {
        match to_keychain(&key) {
            Ok(id) => KeyFile::Keychain { id },
            Err(error) => {
                log::warn!("no keychain for the database key, keeping it in {FILE}: {error}");
                KeyFile::Plain { key: key.to_vec() }
            }
        }
    };
    write(path, &file)?;
    Ok(key)
}

/// Writes key.json whole or not at all, readable only by us.
fn write(path: &Path, file: &KeyFile) -> Result<(), KeyError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let error = |error: std::io::Error| KeyError::File(error.to_string());
    let data = serde_json::to_vec(file).map_err(|error| KeyError::File(error.to_string()))?;
    let partial = path.with_extension("json.partial");
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)
        .map_err(error)?;
    out.write_all(&data).map_err(error)?;
    out.sync_all().map_err(error)?;
    std::fs::rename(&partial, path).map_err(error)
}

fn attributes(id: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", APPLICATION), ("key-id", id)])
}

fn to_keychain(key: &Key) -> Result<String, KeyError> {
    let id = hex::encode(rand::random::<[u8; 16]>());
    let service = SecretService::connect(EncryptionType::Dh)?;
    let collection = service.get_default_collection()?;
    collection.ensure_unlocked()?;
    collection.create_item(LABEL, attributes(&id), key, true, "application/octet-stream")?;
    Ok(id)
}

fn from_keychain(id: &str) -> Result<Key, KeyError> {
    let service = SecretService::connect(EncryptionType::Dh)?;
    let found = service.search_items(attributes(id))?;
    let item = found
        .unlocked
        .into_iter()
        .chain(found.locked)
        .next()
        .ok_or(KeyError::Missing)?;
    item.ensure_unlocked()?;
    item.get_secret()?
        .try_into()
        .map_err(|_| KeyError::Keychain("the key there isn't 32 bytes".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_kept_and_found_again() {
        let dir = std::env::temp_dir().join(format!("shingo-key-{}", hex::encode(rand::random::<[u8; 8]>())));
        std::fs::create_dir_all(&dir).unwrap();
        let key = load_or_create(&dir, false, false).unwrap();
        assert_eq!(load_or_create(&dir, true, false).unwrap(), key);

        std::fs::remove_file(dir.join(FILE)).unwrap();
        assert!(matches!(load_or_create(&dir, true, false), Err(KeyError::NoKeyFile)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs a Secret Service on the session bus, like a throwaway
    /// gnome-keyring-daemon.
    #[test]
    #[ignore]
    fn keychain_keeps_keys() {
        let key: Key = rand::random();
        let id = to_keychain(&key).unwrap();
        assert_eq!(from_keychain(&id).unwrap(), key);
        let service = SecretService::connect(EncryptionType::Dh).unwrap();
        for item in service.search_items(attributes(&id)).unwrap().unlocked {
            item.delete().unwrap();
        }
        assert!(matches!(from_keychain(&id), Err(KeyError::Missing)));
    }
}
