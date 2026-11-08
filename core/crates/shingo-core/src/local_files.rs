//! Our copies of attachments and avatars, encrypted on disk like
//! Signal-Desktop's (`ts/AttachmentCrypto.node.ts` with a local key):
//! AES-256-CBC with a random IV and HMAC-SHA256 over it, under keys
//! derived from the database key. A header tells them from files kept
//! before Shingo encrypted them, which read as they are until they're
//! encrypted in the background.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use hkdf::Hkdf;
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

const MAGIC: &[u8; 8] = b"SHINGOF1";
const IV_LEN: usize = 16;
const MAC_LEN: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the file doesn't decrypt")]
    Corrupt,
}

#[derive(Clone)]
pub struct FilesKey {
    cipher: [u8; 32],
    mac: [u8; 32],
}

impl FilesKey {
    pub fn derive(database_key: &[u8; 32]) -> Self {
        let mut keys = [0u8; 64];
        Hkdf::<Sha256>::new(None, database_key)
            .expand(b"Shingo files", &mut keys)
            .expect("64 bytes is a valid HKDF length");
        let (cipher, mac) = keys.split_at(32);
        Self {
            cipher: cipher.try_into().expect("32 bytes"),
            mac: mac.try_into().expect("32 bytes"),
        }
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        let iv: [u8; IV_LEN] = rand::random();
        let ciphertext = signal_crypto::aes_256_cbc_encrypt(plaintext, &self.cipher, &iv)
            .expect("valid key and IV");
        let mut out = Vec::with_capacity(MAGIC.len() + IV_LEN + ciphertext.len() + MAC_LEN);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&iv);
        out.extend_from_slice(&ciphertext);
        let mac = crate::crypto::hmac_sha256(&self.mac, &out);
        out.extend_from_slice(&mac);
        out
    }

    /// The contents of a file we keep: decrypted, or as they are for one
    /// kept before Shingo encrypted them.
    pub fn decrypt<'a>(&self, data: &'a [u8]) -> Result<Cow<'a, [u8]>, FileError> {
        if !is_encrypted(data) {
            return Ok(Cow::Borrowed(data));
        }
        if data.len() < MAGIC.len() + IV_LEN + MAC_LEN {
            return Err(FileError::Corrupt);
        }
        let (signed, mac) = data.split_at(data.len() - MAC_LEN);
        let expected = crate::crypto::hmac_sha256(&self.mac, signed);
        if !bool::from(expected.ct_eq(mac)) {
            return Err(FileError::Corrupt);
        }
        let (iv, ciphertext) = signed[MAGIC.len()..].split_at(IV_LEN);
        signal_crypto::aes_256_cbc_decrypt(ciphertext, &self.cipher, iv)
            .map(Cow::Owned)
            .map_err(|_| FileError::Corrupt)
    }

    pub fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        let data = std::fs::read(path)?;
        Ok(self.decrypt(&data)?.into_owned())
    }

    /// Encrypts a file kept before Shingo did that, in place.
    pub fn encrypt_in_place(&self, path: &Path) -> Result<bool, FileError> {
        let data = std::fs::read(path)?;
        if is_encrypted(&data) {
            return Ok(false);
        }
        let mut partial = path.as_os_str().to_owned();
        partial.push(".encrypting");
        std::fs::write(&partial, self.encrypt(&data))?;
        std::fs::rename(&partial, path)?;
        Ok(true)
    }
}

/// Reads our files by the paths the UI has, from any thread and for as
/// long as the process runs.
#[derive(Clone)]
pub struct FileReader {
    /// The directories it reads from.
    dirs: Vec<PathBuf>,
    key: FilesKey,
}

impl FileReader {
    pub fn new(dirs: Vec<PathBuf>, key: FilesKey) -> Self {
        Self { dirs, key }
    }

    /// A file of ours, decrypted; nothing outside our directories.
    pub fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        let inside = self.dirs.iter().any(|dir| path.starts_with(dir));
        if !inside || path.components().any(|part| part == std::path::Component::ParentDir) {
            return Err(FileError::Io(std::io::ErrorKind::PermissionDenied.into()));
        }
        self.key.read(path)
    }
}

fn is_encrypted(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_round_trip_and_old_ones_read_as_they_are() {
        let key = FilesKey::derive(&[1; 32]);
        let encrypted = key.encrypt(b"a photo");
        assert!(!encrypted.windows(7).any(|bytes| bytes == b"a photo"));
        assert_eq!(key.decrypt(&encrypted).unwrap().as_ref(), b"a photo");
        assert_eq!(key.decrypt(b"from before").unwrap().as_ref(), b"from before");

        let mut tampered = encrypted.clone();
        tampered[MAGIC.len() + 2] ^= 1;
        assert!(matches!(key.decrypt(&tampered), Err(FileError::Corrupt)));
        let other = FilesKey::derive(&[2; 32]);
        assert!(matches!(other.decrypt(&encrypted), Err(FileError::Corrupt)));
    }
}
