//! The key our database is encrypted with, like Signal-Desktop's
//! (`app/main.main.ts`, getSQLKey): 32 random bytes kept in the system
//! keychain through the Secret Service (KWallet, GNOME Keyring...).
//! `key.json` next to the database says which entry holds it. Without a
//! keychain it holds the key itself, like Signal-Desktop's "basic"
//! safeStorage backend: then the database is only as safe as that file,
//! until a later start finds a keychain to move the key to.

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
        /// Where the keychain has a copy that isn't relied on yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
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
    load_or_create_in(&SystemKeychain, dir, database_exists_encrypted, keychain)
}

fn load_or_create_in(
    keychain: &impl Keychain,
    dir: &Path,
    database_exists_encrypted: bool,
    in_keychain: bool,
) -> Result<Key, KeyError> {
    let path = dir.join(FILE);
    match read(&path)? {
        Some(KeyFile::Keychain { id }) => keychain
            .find(&id)?
            .try_into()
            .map_err(|_| KeyError::Keychain("the key there isn't 32 bytes".into())),
        Some(KeyFile::Plain { key, .. }) => {
            key.try_into().map_err(|_| KeyError::File("bad key".into()))
        }
        None if database_exists_encrypted => Err(KeyError::NoKeyFile),
        None => create(keychain, &path, in_keychain),
    }
}

fn create(keychain: &impl Keychain, path: &Path, in_keychain: bool) -> Result<Key, KeyError> {
    let key: Key = rand::random();
    let plain = KeyFile::Plain {
        key: key.to_vec(),
        id: None,
    };
    let file = if in_keychain {
        let id = new_id();
        match keychain.keep(&id, &key) {
            Ok(()) => KeyFile::Keychain { id },
            Err(error) => {
                log::warn!("no keychain for the database key, keeping it in {FILE}: {error}");
                plain
            }
        }
    } else {
        plain
    };
    write(path, &file)?;
    Ok(key)
}

/// Moves a key that is in key.json to the keychain, which may ask the user
/// for its password.
pub fn move_to_keychain(dir: &Path) {
    if let Err(error) = move_to(&SystemKeychain, dir) {
        log::warn!("the database key stays in {FILE}: {error}");
    }
}

/// Without the key everything is lost, so it takes two starts, like
/// Signal-Desktop's in Flatpak: the first copies the key, and it only leaves
/// the file once another found the copy.
fn move_to(keychain: &impl Keychain, dir: &Path) -> Result<(), KeyError> {
    let path = dir.join(FILE);
    let Some(KeyFile::Plain { key, id }) = read(&path)? else {
        return Ok(());
    };
    if let Some(id) = &id {
        match keychain.find(id) {
            Ok(found) if found == key => {
                write(&path, &KeyFile::Keychain { id: id.clone() })?;
                log::info!("the database key is in the keychain now");
                return Ok(());
            }
            Ok(_) | Err(KeyError::Missing) => {
                log::warn!("the keychain lost its copy of the database key");
            }
            Err(error) => return Err(error),
        }
    }
    let id = id.unwrap_or_else(new_id);
    keychain.keep(&id, &key)?;
    write(&path, &KeyFile::Plain { key, id: Some(id) })
}

fn read(path: &Path) -> Result<Option<KeyFile>, KeyError> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map(Some)
            .map_err(|error| KeyError::File(error.to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(KeyError::File(error.to_string())),
    }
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

fn new_id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

/// What keeps keys by an id: the system's keychain, or a test's.
trait Keychain {
    /// Keeps the key under this id, in place of one already there.
    fn keep(&self, id: &str, key: &[u8]) -> Result<(), KeyError>;
    fn find(&self, id: &str) -> Result<Vec<u8>, KeyError>;
}

/// Asks the user to unlock the keyring, or to make the default one if there
/// is none, like libsecret, which Signal-Desktop's safeStorage uses.
struct SystemKeychain;

impl SystemKeychain {
    fn attributes(id: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", APPLICATION), ("key-id", id)])
    }
}

impl Keychain for SystemKeychain {
    fn keep(&self, id: &str, key: &[u8]) -> Result<(), KeyError> {
        let service = SecretService::connect(EncryptionType::Dh)?;
        let collection = match service.get_default_collection() {
            Err(secret_service::Error::NoResult) => {
                service.create_collection("Default keyring", "default")?
            }
            collection => collection?,
        };
        if collection.is_locked()? {
            collection.unlock()?;
        }
        collection.create_item(
            LABEL,
            Self::attributes(id),
            key,
            true,
            "application/octet-stream",
        )?;
        Ok(())
    }

    fn find(&self, id: &str) -> Result<Vec<u8>, KeyError> {
        let service = SecretService::connect(EncryptionType::Dh)?;
        let found = service.search_items(Self::attributes(id))?;
        let item = found
            .unlocked
            .into_iter()
            .chain(found.locked)
            .next()
            .ok_or(KeyError::Missing)?;
        if item.is_locked()? {
            item.unlock()?;
        }
        Ok(item.get_secret()?)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;

    use super::*;

    #[derive(Default)]
    struct FakeKeychain {
        keys: RefCell<HashMap<String, Vec<u8>>>,
        /// As without a Secret Service, or when the user won't unlock it.
        refuses: Cell<bool>,
    }

    impl FakeKeychain {
        fn answer(&self) -> Result<(), KeyError> {
            if self.refuses.get() {
                Err(secret_service::Error::Prompt.into())
            } else {
                Ok(())
            }
        }
    }

    impl Keychain for FakeKeychain {
        fn keep(&self, id: &str, key: &[u8]) -> Result<(), KeyError> {
            self.answer()?;
            self.keys.borrow_mut().insert(id.into(), key.into());
            Ok(())
        }

        fn find(&self, id: &str) -> Result<Vec<u8>, KeyError> {
            self.answer()?;
            self.keys.borrow().get(id).cloned().ok_or(KeyError::Missing)
        }
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("shingo-key-{}", new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// The database's key as one start after another gets it.
        fn start(&self, keychain: &FakeKeychain) -> Result<Key, KeyError> {
            let first = !self.0.join(FILE).exists();
            let key = load_or_create_in(keychain, &self.0, !first, true)?;
            if !first {
                let _ = move_to(keychain, &self.0);
            }
            Ok(key)
        }

        fn key_is_in_the_file(&self) -> bool {
            matches!(read(&self.0.join(FILE)), Ok(Some(KeyFile::Plain { .. })))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn keys_are_kept_and_found_again() {
        let dir = Dir::new();
        let key = load_or_create(&dir.0, false, false).unwrap();
        assert_eq!(load_or_create(&dir.0, true, false).unwrap(), key);

        std::fs::remove_file(dir.0.join(FILE)).unwrap();
        assert!(matches!(
            load_or_create(&dir.0, true, false),
            Err(KeyError::NoKeyFile)
        ));
    }

    #[test]
    fn keys_go_to_the_keychain() {
        let (dir, keychain) = (Dir::new(), FakeKeychain::default());
        let key = dir.start(&keychain).unwrap();
        assert!(!dir.key_is_in_the_file());
        assert_eq!(dir.start(&keychain).unwrap(), key);

        keychain.refuses.set(true);
        assert!(matches!(dir.start(&keychain), Err(KeyError::Keychain(_))));
        keychain.refuses.set(false);
        assert_eq!(dir.start(&keychain).unwrap(), key);

        keychain.keys.borrow_mut().clear();
        assert!(matches!(dir.start(&keychain), Err(KeyError::Missing)));
    }

    #[test]
    fn a_key_in_the_file_moves_once_there_is_a_keychain() {
        let (dir, keychain) = (Dir::new(), FakeKeychain::default());
        keychain.refuses.set(true);
        let key = dir.start(&keychain).unwrap();
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(dir.key_is_in_the_file());

        // One start copies it, the next finds the copy.
        keychain.refuses.set(false);
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(dir.key_is_in_the_file());
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(!dir.key_is_in_the_file());
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert_eq!(keychain.keys.borrow().len(), 1);
    }

    #[test]
    fn a_key_stays_in_the_file_while_the_keychain_loses_it() {
        let (dir, keychain) = (Dir::new(), FakeKeychain::default());
        keychain.refuses.set(true);
        let key = dir.start(&keychain).unwrap();
        keychain.refuses.set(false);
        dir.start(&keychain).unwrap();

        keychain.keys.borrow_mut().clear();
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(dir.key_is_in_the_file());

        for kept in keychain.keys.borrow_mut().values_mut() {
            *kept = vec![0; 32];
        }
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(dir.key_is_in_the_file());

        // Nobody unlocks it, which says nothing about the copy.
        keychain.refuses.set(true);
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(dir.key_is_in_the_file());

        keychain.refuses.set(false);
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert!(!dir.key_is_in_the_file());
        assert_eq!(dir.start(&keychain).unwrap(), key);
        assert_eq!(keychain.keys.borrow().len(), 1);
    }

    /// Needs a Secret Service on the session bus, like a throwaway
    /// gnome-keyring-daemon, and someone to unlock it when it asks.
    #[test]
    #[ignore]
    fn the_system_keychain_keeps_keys() {
        let key: Key = rand::random();
        let id = new_id();
        SystemKeychain.keep(&id, &key).unwrap();
        assert_eq!(SystemKeychain.find(&id).unwrap(), key);

        let service = SecretService::connect(EncryptionType::Dh).unwrap();
        let collection = service.get_default_collection().unwrap();
        collection.lock().unwrap();
        assert!(collection.is_locked().unwrap());
        assert_eq!(SystemKeychain.find(&id).unwrap(), key);
        collection.lock().unwrap();
        SystemKeychain.keep(&id, &[7; 32]).unwrap();
        assert_eq!(SystemKeychain.find(&id).unwrap(), [7; 32]);

        let found = service.search_items(SystemKeychain::attributes(&id)).unwrap();
        assert_eq!(found.unlocked.len(), 1);
        for item in found.unlocked {
            item.delete().unwrap();
        }
        assert!(matches!(SystemKeychain.find(&id), Err(KeyError::Missing)));
    }
}
