//! Profile names and About lines. Signal profiles are encrypted with the
//! owner's profile key, which people share by including it in their
//! messages. Mirrors `decryptProfileName` in Signal-Desktop's
//! `ts/Crypto.node.ts` and `doGetProfile` in `ts/services/profiles.preload.ts`.

use std::time::Duration;

use http::{HeaderMap, Method};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::Aci;
use libsignal_net::chat::Request;
use serde::Deserialize;
use signal_crypto::Aes256GcmDecryption;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_AVATAR_SIZE: usize = 10 * 1024 * 1024;
const NONCE_LEN: usize = Aes256GcmDecryption::NONCE_SIZE;
const TAG_LEN: usize = Aes256GcmDecryption::TAG_SIZE;

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("bad profile key")]
    BadKey,
    #[error("profile not found")]
    NotFound,
    #[error("server: {0}")]
    Server(String),
    #[error("avatar: {0}")]
    Avatar(#[from] crate::https::HttpsError),
    #[error("avatar doesn't decrypt with the profile key")]
    AvatarDecryption,
}

/// Decrypts a profile field: a 12 byte nonce, then AES-256-GCM ciphertext.
pub fn decrypt_field(data: &[u8], profile_key: &[u8]) -> Option<Vec<u8>> {
    if data.len() < NONCE_LEN + TAG_LEN + 1 {
        return None;
    }
    let (nonce, rest) = data.split_at(NONCE_LEN);
    let (ciphertext, tag) = rest.split_at(rest.len() - TAG_LEN);
    let mut decryption = Aes256GcmDecryption::new(profile_key, nonce, &[]).ok()?;
    let mut plaintext = ciphertext.to_vec();
    decryption.decrypt(&mut plaintext);
    decryption.verify_tag(tag).ok()?;
    Some(plaintext)
}

/// The name is "given\0family" padded with zeroes; returns "given family".
pub fn decrypt_name(encrypted: &str, profile_key: &[u8]) -> Option<String> {
    let padded = decrypt_field(&crate::encoding::decode_base64(encrypted)?, profile_key)?;
    let mut parts = padded.split(|&byte| byte == 0).filter(|part| !part.is_empty());
    let given = String::from_utf8_lossy(parts.next()?).into_owned();
    Some(match parts.next() {
        Some(family) => format!("{given} {}", String::from_utf8_lossy(family)),
        None => given,
    })
}

/// A padded text field, like the About line; `None` when empty.
pub fn decrypt_text(encrypted: &str, profile_key: &[u8]) -> Option<String> {
    let padded = decrypt_field(&crate::encoding::decode_base64(encrypted)?, profile_key)?;
    let end = padded.iter().rposition(|&byte| byte != 0)? + 1;
    let text = String::from_utf8_lossy(&padded[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileResponse {
    name: Option<String>,
    avatar: Option<String>,
    about: Option<String>,
    about_emoji: Option<String>,
}

#[derive(Default)]
pub struct Profile {
    pub name: Option<String>,
    /// Path of the encrypted avatar on CDN 0.
    pub avatar: Option<String>,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
}

pub async fn fetch(
    chat: &AuthenticatedChatConnection,
    aci: Aci,
    profile_key: &[u8],
) -> Result<Profile, ProfileError> {
    let key_bytes: [u8; 32] = profile_key.try_into().map_err(|_| ProfileError::BadKey)?;
    let version = zkgroup::profiles::ProfileKey::create(key_bytes).get_profile_key_version(aci);
    let path = format!("/v1/profile/{}/{}", aci.service_id_string(), version.as_ref());
    let request = Request {
        method: Method::GET,
        path: path.parse().expect("valid path"),
        headers: HeaderMap::new(),
        body: None,
    };
    let response = chat
        .send(request, REQUEST_TIMEOUT)
        .await
        .map_err(|error| ProfileError::Server(error.to_string()))?;
    if response.status == http::StatusCode::NOT_FOUND {
        return Err(ProfileError::NotFound);
    }
    if !response.status.is_success() {
        return Err(ProfileError::Server(response.status.to_string()));
    }
    let profile: ProfileResponse =
        serde_json::from_slice(response.body.as_deref().unwrap_or_default())
            .map_err(|error| ProfileError::Server(error.to_string()))?;
    Ok(Profile {
        name: profile
            .name
            .as_deref()
            .and_then(|name| decrypt_name(name, profile_key))
            .filter(|name| !name.trim().is_empty()),
        avatar: profile.avatar.filter(|path| !path.is_empty()),
        about: profile
            .about
            .as_deref()
            .and_then(|about| decrypt_text(about, profile_key)),
        about_emoji: profile
            .about_emoji
            .as_deref()
            .and_then(|emoji| decrypt_text(emoji, profile_key)),
    })
}

/// Downloads and decrypts an avatar, returning the image file's bytes.
pub async fn download_avatar(path: &str, profile_key: &[u8]) -> Result<Vec<u8>, ProfileError> {
    let encrypted =
        crate::https::download(crate::https::CDN0_HOST, &format!("/{path}"), MAX_AVATAR_SIZE)
            .await?;
    decrypt_field(&encrypted, profile_key).ok_or(ProfileError::AvatarDecryption)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use signal_crypto::Aes256GcmEncryption;

    use super::*;

    fn encrypt(plaintext: &[u8], key: &[u8]) -> String {
        let nonce = [9u8; NONCE_LEN];
        let mut encryption = Aes256GcmEncryption::new(key, &nonce, &[]).unwrap();
        let mut buffer = plaintext.to_vec();
        encryption.encrypt(&mut buffer);
        let mut data = nonce.to_vec();
        data.extend_from_slice(&buffer);
        data.extend_from_slice(&encryption.compute_tag());
        BASE64.encode(data)
    }

    #[test]
    fn names_decrypt() {
        let key = [3u8; 32];
        let mut padded = b"Alice\0Liddell".to_vec();
        padded.resize(53, 0);
        assert_eq!(decrypt_name(&encrypt(&padded, &key), &key).unwrap(), "Alice Liddell");

        let mut given_only = b"Bob".to_vec();
        given_only.resize(53, 0);
        assert_eq!(decrypt_name(&encrypt(&given_only, &key), &key).unwrap(), "Bob");

        assert_eq!(decrypt_name(&encrypt(&padded, &key), &[4u8; 32]), None);
    }

    #[test]
    fn about_decrypts_without_padding() {
        let key = [3u8; 32];
        let mut padded = "Out for lunch 🍕".as_bytes().to_vec();
        padded.resize(128, 0);
        assert_eq!(
            decrypt_text(&encrypt(&padded, &key), &key).unwrap(),
            "Out for lunch 🍕"
        );
        assert_eq!(decrypt_text(&encrypt(&[0; 128], &key), &key), None);
    }
}
