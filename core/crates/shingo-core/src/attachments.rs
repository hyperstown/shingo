//! Attachments: encrypted blobs on Signal's CDNs, described by an
//! `AttachmentPointer` in the message. Mirrors Signal-Desktop's
//! `ts/AttachmentCrypto.node.ts`, `ts/textsecure/downloadAttachment.preload.ts`
//! and `ts/util/uploadAttachment.preload.ts`.

use std::time::Duration;

use http::{HeaderName, HeaderValue, Method, StatusCode};
use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_net_chat::api::messages::AuthenticatedChatApi as _;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::crypto::hmac_sha256;
use crate::https;
use crate::proto;

/// Signal's limit for attachments, before padding and encryption.
pub const MAX_SIZE: usize = 100 * 1024 * 1024;
/// How long an attachment may still be on Signal's servers: twice the
/// message queue time, Signal-Desktop's generous bound in `addJob`.
pub const TRANSIT_MAX_AGE: u64 = 2 * 30 * 24 * 60 * 60 * 1000;
/// How long after it went up a file is passed on without uploading it
/// again, Signal-Desktop's `MAX_DURATION_TO_REUSE_ATTACHMENT_CDN_POINTER`.
const REUSE_MAX_AGE: u64 = 3 * 24 * 60 * 60 * 1000;
const IV_LEN: usize = 16;
const MAC_LEN: usize = 32;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Signal-Desktop's `_getAttachment`: `DEFAULT_TIMEOUT` for the answer,
/// then `GET_ATTACHMENT_CHUNK_TIMEOUT` for each piece of it.
pub const DOWNLOAD_WAITS: https::Waits = https::Waits {
    answer: Duration::from_secs(30),
    data: Duration::from_secs(10),
};
/// Signal-Desktop's `DEFAULT_RETRY_CONFIG` in AttachmentDownloadManager:
/// five tries, then 30 seconds, 5 minutes, 50 minutes and at most 6
/// hours between them.
pub const DOWNLOAD_ATTEMPTS: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum AttachmentError {
    #[error("the message doesn't say where the attachment is or how to read it")]
    NoLocation,
    #[error("attachment doesn't decrypt")]
    Decryption,
    #[error("attachment is too large")]
    TooLarge,
    #[error("upload: {0}")]
    Upload(String),
    #[error(transparent)]
    Https(#[from] https::HttpsError),
}

type Result<T> = std::result::Result<T, AttachmentError>;

impl AttachmentError {
    /// Whether trying again can't help, as Signal-Desktop's
    /// `downloadAttachment` and AttachmentDownloadManager decide: the
    /// attachment is too big, can't be found from the message, or is gone
    /// from the CDN (404, or 403 from CDN 0, which means the same there).
    pub fn is_final(&self, cdn: u32) -> bool {
        use https::HttpsError::Status;
        match self {
            Self::NoLocation | Self::TooLarge => true,
            Self::Https(Status(status)) => {
                *status == StatusCode::NOT_FOUND
                    || (*status == StatusCode::FORBIDDEN && cdn == 0)
            }
            _ => false,
        }
    }
}

/// How long to wait before the download's next try, after `attempts`
/// failed: Signal-Desktop's `exponentialBackoffSleepTime` with
/// AttachmentDownloadManager's `DEFAULT_RETRY_CONFIG`.
pub fn download_backoff(attempts: u32) -> Duration {
    const FIRST: u64 = 30;
    const MULTIPLIER: u64 = 10;
    const MAX: u64 = 6 * 60 * 60;
    let seconds = if attempts <= 1 {
        FIRST
    } else {
        (FIRST / MULTIPLIER)
            .saturating_mul(MULTIPLIER.saturating_pow(attempts))
            .min(MAX)
    };
    Duration::from_secs(seconds)
}

/// What an attachment of `size` bytes is on the CDN: the padded
/// plaintext encrypted, with its IV and MAC; Signal-Desktop's
/// `getAttachmentCiphertextSize` for the transit tier.
pub fn ciphertext_size(size: usize) -> usize {
    let padded = padded_size(padded_size(size));
    IV_LEN + (1 + padded / 16) * 16 + MAC_LEN
}

pub(crate) fn cdn_host(cdn: u32) -> &'static str {
    match cdn {
        2 => "cdn2.signal.org",
        3 => "cdn3.signal.org",
        _ => https::CDN0_HOST,
    }
}

/// Percent-encodes everything but unreserved characters, like
/// `encodeURIComponent`.
pub(crate) fn encode_component(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

/// Plaintext is padded to one of a set of sizes growing by 5%, so the
/// server learns less about it.
fn padded_size(size: usize) -> usize {
    let size = size.max(1) as f64;
    let padded = 1.05f64.powf((size.ln() / 1.05f64.ln()).ceil()).floor() as usize;
    padded.max(541)
}

/// A file extension for a downloaded attachment, so other apps can open
/// the file.
pub fn extension(content_type: &str, file_name: Option<&str>) -> &'static str {
    const KNOWN: [(&str, &str); 14] = [
        ("image/jpeg", ".jpg"),
        ("image/png", ".png"),
        ("image/webp", ".webp"),
        ("image/gif", ".gif"),
        ("image/bmp", ".bmp"),
        ("video/mp4", ".mp4"),
        ("video/quicktime", ".mov"),
        ("video/webm", ".webm"),
        ("audio/aac", ".aac"),
        ("audio/mp4", ".m4a"),
        ("audio/mpeg", ".mp3"),
        ("audio/ogg", ".ogg"),
        ("application/pdf", ".pdf"),
        ("text/plain", ".txt"),
    ];
    if let Some((_, extension)) = KNOWN
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(content_type))
    {
        return extension;
    }
    // Otherwise keep the sender's extension if it's a common one.
    let named = file_name
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase());
    KNOWN
        .iter()
        .map(|(_, extension)| *extension)
        .chain([".zip", ".doc", ".docx", ".odt", ".xls", ".xlsx", ".ppt", ".pptx", ".apk", ".mkv"])
        .find(|extension| named.as_deref() == Some(&extension[1..]))
        .unwrap_or("")
}

/// What proves a downloaded attachment is the one that was sent: the
/// digest of the encrypted file the sender gives, or for attachments from
/// the phone's message history that it had downloaded, the SHA-256 of the
/// file itself. Mirrors `IntegrityCheckType` in Signal-Desktop's
/// `ts/AttachmentCrypto.node.ts`.
#[derive(Clone, Copy)]
pub enum Integrity<'a> {
    Digest(&'a [u8]),
    PlaintextHash(&'a [u8]),
}

/// Downloads and decrypts the attachment a pointer describes, checked
/// against its digest, or `plaintext_hash` when it has none.
/// Downloads an attachment from the transit tier like Signal-Desktop's
/// `downloadAttachment` (`ts/textsecure/downloadAttachment.preload.ts`):
/// into `partial`, going on from what an earlier try left there, then
/// checked and decrypted.
pub async fn download(
    pointer: &proto::AttachmentPointer,
    plaintext_hash: Option<&[u8]>,
    partial: &std::path::Path,
) -> Result<Vec<u8>> {
    use proto::attachment_pointer::AttachmentIdentifier;
    let key = match &pointer.attachment_identifier {
        Some(AttachmentIdentifier::CdnKey(key)) if !key.is_empty() => key.clone(),
        Some(AttachmentIdentifier::CdnId(id)) if *id != 0 => id.to_string(),
        _ => return Err(AttachmentError::NoLocation),
    };
    // The plaintext's hash goes first, as there.
    let integrity = match (plaintext_hash, pointer.digest.as_deref()) {
        (Some(hash), _) if !hash.is_empty() => Integrity::PlaintextHash(hash),
        (_, Some(digest)) if !digest.is_empty() => Integrity::Digest(digest),
        _ => return Err(AttachmentError::NoLocation),
    };
    let keys = pointer.key.as_deref().unwrap_or_default();
    if keys.is_empty() {
        return Err(AttachmentError::NoLocation);
    }
    let size = pointer.size.unwrap_or_default() as usize;
    if size > MAX_SIZE {
        return Err(AttachmentError::TooLarge);
    }
    let expected = ciphertext_size(size);
    // What was there in full or more starts over.
    let have = std::fs::metadata(partial).map_or(0, |metadata| metadata.len());
    if have >= expected as u64 {
        let _ = std::fs::remove_file(partial);
    }
    if let Some(dir) = partial.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|error| https::HttpsError::Body(error.to_string()))?;
    }
    let path = format!("/attachments/{}", encode_component(&key));
    https::download_to_file(
        cdn_host(pointer.cdn_number()),
        &path,
        partial,
        expected as u64,
        DOWNLOAD_WAITS,
        |_, _| {},
    )
    .await?;
    let data = std::fs::read(partial)
        .map_err(|error| https::HttpsError::Body(error.to_string()))?;
    // Downloaded, it's tried afresh next time.
    let _ = std::fs::remove_file(partial);
    decrypt(keys, integrity, &data, size)
}

/// `data` is IV, AES-256-CBC ciphertext and an HMAC-SHA256 of both, under
/// the two halves of `keys`. The digest is a SHA-256 of all of it.
pub fn decrypt(keys: &[u8], integrity: Integrity<'_>, data: &[u8], size: usize) -> Result<Vec<u8>> {
    if let Integrity::Digest(digest) = integrity
        && (digest.is_empty() || !bool::from(Sha256::digest(data).as_slice().ct_eq(digest)))
    {
        return Err(AttachmentError::Decryption);
    }
    let mut plaintext = decrypt_v1(keys, data)?;
    if plaintext.len() < size {
        return Err(AttachmentError::Decryption);
    }
    plaintext.truncate(size);
    if let Integrity::PlaintextHash(hash) = integrity
        && !bool::from(Sha256::digest(&plaintext).as_slice().ct_eq(hash))
    {
        return Err(AttachmentError::Decryption);
    }
    Ok(plaintext)
}

/// The same, checked by the HMAC alone and with its padding taken off,
/// as sticker packs are; mirrors Signal-Desktop's `decryptAttachmentV1`.
pub fn decrypt_v1(keys: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    if keys.len() != 64 || data.len() < IV_LEN + MAC_LEN + 16 {
        return Err(AttachmentError::Decryption);
    }
    let (aes_key, mac_key) = keys.split_at(32);
    let (body, their_mac) = data.split_at(data.len() - MAC_LEN);
    if !bool::from(hmac_sha256(mac_key, body).ct_eq(their_mac)) {
        return Err(AttachmentError::Decryption);
    }
    let (iv, ciphertext) = body.split_at(IV_LEN);
    signal_crypto::aes_256_cbc_decrypt(ciphertext, aes_key, iv)
        .map_err(|_| AttachmentError::Decryption)
}

pub struct Encrypted {
    pub keys: [u8; 64],
    pub data: Vec<u8>,
    pub digest: [u8; 32],
}

pub fn encrypt(plaintext: &[u8]) -> Encrypted {
    let keys: [u8; 64] = std::array::from_fn(|_| rand::random());
    let iv: [u8; IV_LEN] = rand::random();
    let mut padded = plaintext.to_vec();
    padded.resize(padded_size(plaintext.len()), 0);
    let ciphertext =
        signal_crypto::aes_256_cbc_encrypt(&padded, &keys[..32], &iv).expect("valid key and IV");
    let mut data = iv.to_vec();
    data.extend_from_slice(&ciphertext);
    let mac = hmac_sha256(&keys[32..], &data);
    data.extend_from_slice(&mac);
    let digest = Sha256::digest(&data).into();
    Encrypted { keys, data, digest }
}

/// Where an uploaded attachment ended up.
pub struct Uploaded {
    pub cdn: u32,
    pub key: String,
}

/// Splits an upload URL into its Signal host and path. Uploads only ever
/// go to Signal's CDNs, which are behind Signal's own CA.
fn split_url(url: &str) -> Result<(String, String)> {
    let uri: http::Uri = url
        .parse()
        .map_err(|_| AttachmentError::Upload("bad upload URL".into()))?;
    let host = uri.host().unwrap_or_default();
    if uri.scheme_str() != Some("https") || !host.ends_with(".signal.org") {
        return Err(AttachmentError::Upload(format!("unexpected upload host {host}")));
    }
    let path = uri
        .path_and_query()
        .map_or("/".to_owned(), |path| path.as_str().to_owned());
    Ok((host.to_owned(), path))
}

fn header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue)> {
    Ok((
        HeaderName::try_from(name).map_err(|_| AttachmentError::Upload("bad header".into()))?,
        HeaderValue::try_from(value).map_err(|_| AttachmentError::Upload("bad header".into()))?,
    ))
}

/// Whether a file can go to someone else as it was uploaded: it's sure to
/// still be there. Signal-Desktop's `isValidCdnDataForReuse`.
pub fn is_reusable(pointer: &proto::AttachmentPointer, now: u64) -> bool {
    /// In case the clock that uploaded it was ahead.
    const FUTURE: u64 = 12 * 60 * 60 * 1000;
    let uploaded = pointer.upload_timestamp.unwrap_or_default();
    pointer.attachment_identifier.is_some()
        && pointer.key.as_ref().is_some_and(|key| key.len() == 2 * MAC_LEN)
        && pointer.digest.as_ref().is_some_and(|digest| digest.len() == MAC_LEN)
        && uploaded > now.saturating_sub(REUSE_MAX_AGE)
        && uploaded < now + FUTURE
}

/// Uploads encrypted attachment data to the CDN the server picks.
pub async fn upload(chat: &AuthenticatedChatConnection, data: Vec<u8>) -> Result<Uploaded> {
    let size = data.len() as u64;
    let form = chat
        .as_typed(|chat| chat.get_upload_form(size))
        .await
        .map_err(|error| AttachmentError::Upload(format!("{error:?}")))?;
    let (host, path) = split_url(&form.signed_upload_url)?;
    let mut request = https::Request::get(&host, &path, 64 * 1024);
    request.method = Method::POST;
    request.timeout = UPLOAD_TIMEOUT;
    for (name, value) in &form.headers {
        let (name, value) = header(name, value)?;
        request.headers.insert(name, value);
    }

    if form.cdn == 3 {
        // TUS: one request that creates the upload with all of the data.
        use base64::Engine as _;
        let metadata = format!(
            "filename {}",
            base64::engine::general_purpose::STANDARD.encode(&form.key)
        );
        for (name, value) in [
            ("tus-resumable", "1.0.0"),
            ("upload-length", &size.to_string()),
            ("upload-metadata", &metadata),
            ("content-type", "application/offset+octet-stream"),
        ] {
            let (name, value) = header(name, value)?;
            request.headers.insert(name, value);
        }
        request.body = data.into();
        let response = https::send(request).await?;
        if !response.status.is_success() {
            return Err(AttachmentError::Upload(format!("CDN 3: {}", response.status)));
        }
    } else {
        // A resumable upload: create it, then send the data to its location.
        let response = https::send(request).await?;
        if !response.status.is_success() {
            return Err(AttachmentError::Upload(format!("CDN {}: {}", form.cdn, response.status)));
        }
        let location = response
            .headers
            .get(http::header::LOCATION)
            .and_then(|location| location.to_str().ok())
            .ok_or(AttachmentError::Upload("no upload location".into()))?;
        let (host, path) = split_url(location)?;
        let mut request = https::Request::get(&host, &path, 64 * 1024);
        request.method = Method::PUT;
        request.timeout = UPLOAD_TIMEOUT;
        let (name, value) = header("content-range", &format!("bytes 0-{}/{size}", size.saturating_sub(1)))?;
        request.headers.insert(name, value);
        request.body = data.into();
        let response = https::send(request).await?;
        if !(response.status.is_success() || response.status == StatusCode::PERMANENT_REDIRECT) {
            return Err(AttachmentError::Upload(format!("CDN {}: {}", form.cdn, response.status)));
        }
    }
    Ok(Uploaded {
        cdn: form.cdn,
        key: form.key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_follow_desktops_rules() {
        // exponentialBackoffSleepTime with DEFAULT_RETRY_CONFIG.
        let backoff = |attempts| download_backoff(attempts).as_secs();
        assert_eq!(
            [1, 2, 3, 4, 5].map(backoff),
            [30, 5 * 60, 50 * 60, 6 * 60 * 60, 6 * 60 * 60]
        );
        // getAttachmentCiphertextSize: IV, AES-CBC of the padded size, MAC.
        assert_eq!(ciphertext_size(0), 16 + 34 * 16 + 32);
        assert_eq!(ciphertext_size(1000), 16 + 64 * 16 + 32);
        // Gone from the CDN, or never findable: no more tries.
        use https::HttpsError::{Status, Timeout};
        let error = |error| AttachmentError::Https(error);
        assert!(error(Status(StatusCode::NOT_FOUND)).is_final(3));
        assert!(error(Status(StatusCode::FORBIDDEN)).is_final(0));
        assert!(!error(Status(StatusCode::FORBIDDEN)).is_final(3));
        assert!(!error(Status(StatusCode::INTERNAL_SERVER_ERROR)).is_final(2));
        assert!(!error(Timeout).is_final(2));
        assert!(!AttachmentError::Decryption.is_final(2));
        assert!(AttachmentError::NoLocation.is_final(2));
        assert!(AttachmentError::TooLarge.is_final(2));
    }

    #[test]
    fn padded_sizes_match_desktop() {
        assert_eq!(padded_size(0), 541);
        assert_eq!(padded_size(100), 541);
        assert_eq!(padded_size(1000), 1020);
        assert_eq!(padded_size(542), 568);
        assert_eq!(padded_size(1_000_000), 1_041_743);
    }

    #[test]
    fn encryption_round_trips() {
        let plaintext = b"a picture of a cat".repeat(100);
        let encrypted = encrypt(&plaintext);
        let digest = Integrity::Digest(&encrypted.digest);
        assert_eq!(
            decrypt(&encrypted.keys, digest, &encrypted.data, plaintext.len()).unwrap(),
            plaintext
        );
        let mut tampered = encrypted.data.clone();
        tampered[20] ^= 1;
        assert!(decrypt(&encrypted.keys, digest, &tampered, plaintext.len()).is_err());
        assert!(decrypt(&encrypted.keys, Integrity::Digest(&[]), &encrypted.data, plaintext.len()).is_err());

        let hash = Sha256::digest(&plaintext);
        let checked = Integrity::PlaintextHash(&hash);
        assert_eq!(
            decrypt(&encrypted.keys, checked, &encrypted.data, plaintext.len()).unwrap(),
            plaintext
        );
        let other = Sha256::digest(b"a picture of a dog");
        let wrong = Integrity::PlaintextHash(&other);
        assert!(decrypt(&encrypted.keys, wrong, &encrypted.data, plaintext.len()).is_err());
    }

    #[test]
    fn components_are_encoded() {
        assert_eq!(encode_component("abc-_.~"), "abc-_.~");
        assert_eq!(encode_component("a/b c"), "a%2Fb%20c");
    }
}
