//! Profile names and About lines. Signal profiles are encrypted with the
//! owner's profile key, which people share by including it in their
//! messages. Mirrors `decryptProfileName` in Signal-Desktop's
//! `ts/Crypto.node.ts`, `doGetProfile` in `ts/services/profiles.preload.ts`
//! and, for our own, `ts/services/writeProfile.preload.ts`.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http::{HeaderMap, HeaderValue, Method};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection};
use libsignal_core::Aci;
use libsignal_net::chat::Request;
use serde::{Deserialize, Serialize};
use signal_crypto::{Aes256GcmDecryption, Aes256GcmEncryption};

use crate::sealed_sender::SealedSender;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// What Signal-Desktop sends as `Accept-Language` (`getLocaleHeaders`):
/// its interface language, which is English here.
const LOCALE: &str = "en";
const MAX_AVATAR_SIZE: usize = 10 * 1024 * 1024;
const NONCE_LEN: usize = Aes256GcmDecryption::NONCE_SIZE;
const TAG_LEN: usize = Aes256GcmDecryption::TAG_SIZE;
/// What encrypted fields are padded to, the smallest that fits, from
/// Signal-Desktop's `PaddedLengths`.
const NAME_LENGTHS: &[usize] = &[53, 257];
const ABOUT_LENGTHS: &[usize] = &[128, 254, 512];
const ABOUT_EMOJI_LENGTHS: &[usize] = &[32];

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
    #[error("no name to keep in the profile")]
    NoName,
    #[error("avatar doesn't decrypt with the profile key")]
    AvatarDecryption,
    #[error("too long")]
    TooLong,
    #[error(transparent)]
    Store(#[from] crate::store::StoreError),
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
    let (given, family) = decrypt_name_parts(encrypted, profile_key)?;
    Some(match family {
        Some(family) => format!("{given} {family}"),
        None => given,
    })
}

/// The given and the family name.
pub fn decrypt_name_parts(
    encrypted: &str,
    profile_key: &[u8],
) -> Option<(String, Option<String>)> {
    let padded = decrypt_field(&crate::encoding::decode_base64(encrypted)?, profile_key)?;
    let mut parts = padded.split(|&byte| byte == 0).filter(|part| !part.is_empty());
    let given = String::from_utf8_lossy(parts.next()?).into_owned();
    let family = parts.next().map(|part| String::from_utf8_lossy(part).into_owned());
    Some((given, family))
}

/// Encrypts a profile field: a random nonce, then AES-256-GCM ciphertext.
pub(crate) fn encrypt_field(plaintext: &[u8], profile_key: &[u8]) -> Option<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = rand::random();
    let mut encryption = Aes256GcmEncryption::new(profile_key, &nonce, &[]).ok()?;
    let mut ciphertext = plaintext.to_vec();
    encryption.encrypt(&mut ciphertext);
    let mut result = nonce.to_vec();
    result.extend_from_slice(&ciphertext);
    result.extend_from_slice(&encryption.compute_tag());
    Some(result)
}

/// Pads `text` with zeroes to the smallest of `lengths` it fits and
/// encrypts it, base64 encoded.
fn encrypt_padded(
    text: &[u8],
    lengths: &[usize],
    profile_key: &[u8],
) -> Result<String, ProfileError> {
    let length = lengths
        .iter()
        .find(|length| text.len() <= **length)
        .ok_or(ProfileError::TooLong)?;
    let mut padded = text.to_vec();
    padded.resize(*length, 0);
    let encrypted = encrypt_field(&padded, profile_key).ok_or(ProfileError::BadKey)?;
    Ok(BASE64.encode(encrypted))
}

/// A padded text field, like the About line; `None` when empty.
pub fn decrypt_text(encrypted: &str, profile_key: &[u8]) -> Option<String> {
    let padded = decrypt_field(&crate::encoding::decode_base64(encrypted)?, profile_key)?;
    let end = padded.iter().rposition(|&byte| byte != 0)? + 1;
    let text = String::from_utf8_lossy(&padded[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// A profile as the server has it, its fields still encrypted.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileResponse {
    pub name: Option<String>,
    pub avatar: Option<String>,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
    payment_address: Option<String>,
    phone_number_sharing: Option<String>,
    #[serde(default)]
    badges: Vec<BadgeResponse>,
    /// Proves which access key sealed messages to them take.
    pub unidentified_access: Option<String>,
    #[serde(default)]
    pub unrestricted_unidentified_access: bool,
    /// Their identity key, which sessions with them must use.
    pub identity_key: Option<String>,
}

/// A profile request as Signal-Desktop's `buildProfileFetchOptions` makes
/// one.
pub struct ProfileFetch<'a> {
    pub aci: Aci,
    /// The versioned profile this key reads; the plain one without.
    pub profile_key: Option<&'a [u8]>,
    /// Over the unauthenticated connection with the access key
    /// `profile_key` gives, so the server doesn't learn who asks.
    pub sealed: bool,
}

/// The server's answer to a profile request.
pub enum ProfileAnswer {
    Found(ProfileResponse),
    NotFound,
    /// The access key, or our account, may not see it: 401 or 403.
    Refused,
}

/// Asks for a profile like Signal-Desktop's `getProfile` and
/// `getProfileUnauth` (`ts/textsecure/WebAPI.preload.ts`).
pub async fn request<C: BridgeChatConnection + Sync>(
    chat: &C,
    request: ProfileFetch<'_>,
) -> Result<ProfileAnswer, ProfileError> {
    let mut path = format!("/v1/profile/{}", request.aci.service_id_string());
    let mut headers = HeaderMap::from_iter([(
        http::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static(LOCALE),
    )]);
    if let Some(profile_key) = request.profile_key {
        let bytes: [u8; 32] = profile_key.try_into().map_err(|_| ProfileError::BadKey)?;
        let key = zkgroup::profiles::ProfileKey::create(bytes);
        path.push('/');
        path.push_str(key.get_profile_key_version(request.aci).as_ref());
        if request.sealed {
            let access_key = BASE64.encode(key.derive_access_key());
            headers.insert(
                "unidentified-access-key",
                HeaderValue::try_from(access_key).expect("base64 is a valid header"),
            );
        }
    }
    let message = Request {
        method: Method::GET,
        path: path.parse().expect("valid path"),
        headers,
        body: None,
    };
    let response = chat
        .send(message, REQUEST_TIMEOUT)
        .await
        .map_err(|error| ProfileError::Server(error.to_string()))?;
    match response.status {
        http::StatusCode::NOT_FOUND => return Ok(ProfileAnswer::NotFound),
        http::StatusCode::UNAUTHORIZED | http::StatusCode::FORBIDDEN => {
            return Ok(ProfileAnswer::Refused);
        }
        status if !status.is_success() => {
            return Err(ProfileError::Server(status.to_string()));
        }
        _ => {}
    }
    serde_json::from_slice(response.body.as_deref().unwrap_or_default())
        .map(ProfileAnswer::Found)
        .map_err(|error| ProfileError::Server(error.to_string()))
}

#[derive(Deserialize)]
struct BadgeResponse {
    id: String,
    /// Only in our own profile: whether we show it.
    #[serde(default)]
    visible: bool,
}

#[derive(Default)]
pub struct Profile {
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    /// Path of the encrypted avatar on CDN 0.
    pub avatar: Option<String>,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
    /// Kept as the server has them, to write back unchanged.
    pub payment_address: Option<String>,
    pub phone_number_sharing: Option<String>,
    pub visible_badges: Vec<String>,
    /// Whether they take sealed messages; unknown without a profile.
    pub sealed_sender: Option<SealedSender>,
}

/// Our own profile, versioned on the authenticated connection as
/// Signal-Desktop fetches it for itself.
pub async fn fetch(
    chat: &AuthenticatedChatConnection,
    aci: Aci,
    profile_key: &[u8],
) -> Result<Profile, ProfileError> {
    let answer = request(
        chat,
        ProfileFetch {
            aci,
            profile_key: Some(profile_key),
            sealed: false,
        },
    )
    .await?;
    let profile = match answer {
        ProfileAnswer::Found(profile) => profile,
        ProfileAnswer::NotFound => return Err(ProfileError::NotFound),
        ProfileAnswer::Refused => return Err(ProfileError::Server("refused".into())),
    };
    let parts = profile
        .name
        .as_deref()
        .and_then(|name| decrypt_name_parts(name, profile_key));
    let verifier = profile
        .unidentified_access
        .as_deref()
        .and_then(|verifier| BASE64.decode(verifier).ok());
    Ok(Profile {
        sealed_sender: Some(SealedSender::from_profile(
            verifier.as_deref(),
            profile.unrestricted_unidentified_access,
            profile_key,
        )),
        name: profile
            .name
            .as_deref()
            .and_then(|name| decrypt_name(name, profile_key))
            .filter(|name| !name.trim().is_empty()),
        given_name: parts.as_ref().map(|(given, _)| given.clone()),
        family_name: parts.and_then(|(_, family)| family),
        avatar: profile.avatar.filter(|path| !path.is_empty()),
        payment_address: profile.payment_address,
        phone_number_sharing: profile.phone_number_sharing,
        visible_badges: profile
            .badges
            .into_iter()
            .filter(|badge| badge.visible)
            .map(|badge| badge.id)
            .collect(),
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

/// Our profile picture, in a profile update.
pub enum AvatarChange {
    /// The one the server has stays.
    Keep,
    Remove,
    /// An image file, square and at most 512 pixels a side like
    /// Signal-Desktop's processImageFile makes it.
    Set(Vec<u8>),
}

/// What we change in our profile; everything else stays as `current`.
pub struct ProfileUpdate {
    pub given_name: String,
    pub family_name: Option<String>,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
    /// From the storage service's account record, if we know it.
    pub share_phone_number: Option<bool>,
    pub avatar: AvatarChange,
}

/// Where a new avatar goes on CDN 0: an S3 form, which the profile update
/// answers with.
/// Groups get one from the storage service.
#[derive(Deserialize)]
pub(crate) struct AvatarUploadForm {
    pub acl: String,
    pub algorithm: String,
    pub credential: String,
    pub date: String,
    pub key: String,
    pub policy: String,
    pub signature: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileRequest {
    version: String,
    name: String,
    about: Option<String>,
    about_emoji: Option<String>,
    badge_ids: Vec<String>,
    payment_address: Option<String>,
    avatar: bool,
    same_avatar: bool,
    commitment: String,
    phone_number_sharing: Option<String>,
}

/// Writes our profile: the new name, About and avatar, with the payment
/// address, visible badges and phone number sharing of `current`, which
/// was just fetched, so nothing else changes. Mirrors Signal-Desktop's
/// encryptProfileData and writeProfile.
pub async fn write(
    chat: &AuthenticatedChatConnection,
    aci: Aci,
    profile_key: &[u8],
    current: &Profile,
    update: &ProfileUpdate,
) -> Result<(), ProfileError> {
    let key_bytes: [u8; 32] = profile_key.try_into().map_err(|_| ProfileError::BadKey)?;
    let key = zkgroup::profiles::ProfileKey::create(key_bytes);
    let mut name = update.given_name.trim().as_bytes().to_vec();
    if let Some(family) = update.family_name.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        name.push(0);
        name.extend_from_slice(family.as_bytes());
    }
    let optional = |text: &Option<String>, lengths| {
        text.as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| encrypt_padded(text.as_bytes(), lengths, profile_key))
            .transpose()
    };
    let phone_number_sharing = match update.share_phone_number {
        Some(share) => Some(BASE64.encode(
            encrypt_field(&[u8::from(share)], profile_key).ok_or(ProfileError::BadKey)?,
        )),
        None => current.phone_number_sharing.clone(),
    };
    let has_avatar = current.avatar.is_some();
    let (avatar, same_avatar) = match &update.avatar {
        // The avatar the server has for this profile version stays.
        AvatarChange::Keep => (has_avatar, has_avatar),
        AvatarChange::Remove => (false, false),
        AvatarChange::Set(_) => (true, false),
    };
    let body = ProfileRequest {
        version: key.get_profile_key_version(aci).as_ref().to_owned(),
        name: encrypt_padded(&name, NAME_LENGTHS, profile_key)?,
        about: optional(&update.about, ABOUT_LENGTHS)?,
        about_emoji: optional(&update.about_emoji, ABOUT_EMOJI_LENGTHS)?,
        badge_ids: current.visible_badges.clone(),
        payment_address: current.payment_address.clone(),
        avatar,
        same_avatar,
        commitment: BASE64.encode(zkgroup::serialize(&key.get_commitment(aci))),
        phone_number_sharing,
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let request = Request {
        method: Method::PUT,
        path: "/v1/profile".parse().expect("valid path"),
        headers,
        body: Some(
            serde_json::to_vec(&body)
                .map_err(|error| ProfileError::Server(error.to_string()))?
                .into(),
        ),
    };
    let response = chat
        .send(request, REQUEST_TIMEOUT)
        .await
        .map_err(|error| ProfileError::Server(error.to_string()))?;
    if !response.status.is_success() {
        return Err(ProfileError::Server(response.status.to_string()));
    }
    if let AvatarChange::Set(image) = &update.avatar {
        let form: AvatarUploadForm =
            serde_json::from_slice(response.body.as_deref().unwrap_or_default())
                .map_err(|error| ProfileError::Server(error.to_string()))?;
        let encrypted = encrypt_field(image, profile_key).ok_or(ProfileError::BadKey)?;
        upload_avatar(&form, &encrypted).await?;
    }
    Ok(())
}

/// The S3 form of Signal-Desktop's makePutParams, with the encrypted
/// avatar as its file.
fn avatar_form(form: &AvatarUploadForm, boundary: &str, encrypted: &[u8]) -> Vec<u8> {
    let section = |name: &str, value: &str| {
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let mut body = [
        section("key", &form.key),
        section("x-amz-credential", &form.credential),
        section("acl", &form.acl),
        section("x-amz-algorithm", &form.algorithm),
        section("x-amz-date", &form.date),
        section("policy", &form.policy),
        section("x-amz-signature", &form.signature),
        section("Content-Type", "application/octet-stream"),
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        ),
    ]
    .concat()
    .into_bytes();
    body.extend_from_slice(encrypted);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Signal-Desktop's uploadAvatar.
pub(crate) async fn upload_avatar(form: &AvatarUploadForm, encrypted: &[u8]) -> Result<(), ProfileError> {
    let boundary = format!("----------------{:032x}", rand::random::<u128>());
    let body = avatar_form(form, &boundary, encrypted);
    let mut request = crate::https::Request::get(crate::https::CDN0_HOST, "/", 64 * 1024);
    request.method = Method::POST;
    request.headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_str(&format!("multipart/form-data; boundary={boundary}"))
            .expect("valid header"),
    );
    request.body = body.into();
    let response = crate::https::send(request).await?;
    if !response.status.is_success() {
        return Err(ProfileError::Server(format!("avatar upload: {}", response.status)));
    }
    Ok(())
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
    fn avatar_forms_are_signal_desktops() {
        let form = AvatarUploadForm {
            acl: "private".into(),
            algorithm: "AWS4-HMAC-SHA256".into(),
            credential: "cred".into(),
            date: "20261031T000000Z".into(),
            key: "profiles/abc".into(),
            policy: "pol".into(),
            signature: "sig".into(),
        };
        let body = avatar_form(&form, "b", &[1, 2]);
        let mut expected = b"--b\r\nContent-Disposition: form-data; name=\"key\"\r\n\r\nprofiles/abc\r\n\
            --b\r\nContent-Disposition: form-data; name=\"x-amz-credential\"\r\n\r\ncred\r\n\
            --b\r\nContent-Disposition: form-data; name=\"acl\"\r\n\r\nprivate\r\n\
            --b\r\nContent-Disposition: form-data; name=\"x-amz-algorithm\"\r\n\r\nAWS4-HMAC-SHA256\r\n\
            --b\r\nContent-Disposition: form-data; name=\"x-amz-date\"\r\n\r\n20261031T000000Z\r\n\
            --b\r\nContent-Disposition: form-data; name=\"policy\"\r\n\r\npol\r\n\
            --b\r\nContent-Disposition: form-data; name=\"x-amz-signature\"\r\n\r\nsig\r\n\
            --b\r\nContent-Disposition: form-data; name=\"Content-Type\"\r\n\r\napplication/octet-stream\r\n\
            --b\r\nContent-Disposition: form-data; name=\"file\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            .to_vec();
        expected.extend_from_slice(&[1, 2]);
        expected.extend_from_slice(b"\r\n--b--\r\n");
        assert_eq!(String::from_utf8_lossy(&body), String::from_utf8_lossy(&expected));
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
    fn written_fields_read_back() {
        let key = [5u8; 32];
        let name = encrypt_padded(b"Alice\0Liddell", NAME_LENGTHS, &key).unwrap();
        assert_eq!(
            decrypt_name_parts(&name, &key).unwrap(),
            ("Alice".to_owned(), Some("Liddell".to_owned()))
        );
        let padded = decrypt_field(&BASE64.decode(&name).unwrap(), &key).unwrap();
        assert_eq!(padded.len(), 53);
        let long = vec![b'a'; 200];
        let about = encrypt_padded(&long, ABOUT_LENGTHS, &key).unwrap();
        assert_eq!(decrypt_field(&BASE64.decode(&about).unwrap(), &key).unwrap().len(), 254);
        assert!(matches!(
            encrypt_padded(&[b'a'; 300], NAME_LENGTHS, &key),
            Err(ProfileError::TooLong)
        ));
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
