//! Sealed sender for what we send, like Signal-Desktop's
//! (`ts/util/getSendOptions.preload.ts`,
//! `ts/services/senderCertificate.preload.ts`): a message to someone else
//! goes over an unauthenticated connection with our sender certificate
//! inside its encryption, so the server learns who it's for but not who
//! it's from. It takes the recipient's access key, derived from their
//! profile key, unless their profile lets anyone send to them; whether it
//! works is learned from their profile, and from the server turning a
//! sealed message down.

use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_net_chat::api::UserBasedAuthorization;
use libsignal_protocol::SenderCertificate;
use serde::{Deserialize, Serialize};

use crate::messages::now_millis;
use crate::net;
use crate::store::{Store, StoreError};

/// Whether someone takes sealed messages, Signal-Desktop's `SEALED_SENDER`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SealedSender {
    /// Not known yet: try with their access key.
    #[default]
    Unknown,
    /// Their profile takes our access key for them.
    Enabled,
    /// It didn't work: send unsealed.
    Disabled,
    /// Anyone may send to them sealed.
    Unrestricted,
}

impl SealedSender {
    pub fn column(self) -> i64 {
        match self {
            Self::Unknown => 0,
            Self::Enabled => 1,
            Self::Disabled => 2,
            Self::Unrestricted => 3,
        }
    }

    pub fn from_column(value: i64) -> Self {
        match value {
            1 => Self::Enabled,
            2 => Self::Disabled,
            3 => Self::Unrestricted,
            _ => Self::Unknown,
        }
    }

    /// What a fetched profile says, like Signal-Desktop's doGetProfile:
    /// `verifier` is its `unidentifiedAccess`.
    pub fn from_profile(verifier: Option<&[u8]>, unrestricted: bool, profile_key: &[u8]) -> Self {
        match verifier {
            Some(_) if unrestricted => Self::Unrestricted,
            Some(verifier)
                if access_key(profile_key)
                    .is_some_and(|key| crate::crypto::hmac_sha256(&key, &[0; 32]) == verifier) =>
            {
                Self::Enabled
            }
            _ => Self::Disabled,
        }
    }

    /// How a message goes sealed, if it does.
    pub fn authorization(self, profile_key: Option<&[u8]>) -> Option<UserBasedAuthorization> {
        match self {
            Self::Disabled => None,
            Self::Unrestricted => Some(UserBasedAuthorization::UnrestrictedUnauthenticatedAccess),
            Self::Enabled | Self::Unknown => Some(UserBasedAuthorization::AccessKey(
                profile_key.and_then(access_key).unwrap_or_default(),
            )),
        }
    }
}

/// The access key a profile key gives.
fn access_key(profile_key: &[u8]) -> Option<[u8; zkgroup::ACCESS_KEY_LEN]> {
    let bytes: [u8; 32] = profile_key.try_into().ok()?;
    Some(zkgroup::profiles::ProfileKey::create(bytes).derive_access_key())
}

#[derive(Serialize, Deserialize)]
struct StoredCertificate {
    expires: u64,
    #[serde(with = "crate::account::base64_bytes")]
    serialized: Vec<u8>,
}

#[derive(Deserialize)]
struct CertificateResponse {
    #[serde(with = "crate::account::base64_bytes")]
    certificate: Vec<u8>,
}

/// A certificate is fetched again this long before it expires.
const EXPIRATION_BUFFER: u64 = 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum CertificateError {
    #[error(transparent)]
    Net(#[from] net::NetError),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the server's certificate is no good")]
    Invalid,
}

const CERTIFICATE_ITEM: &str = "sender_certificate";

/// Our number changed, which the certificate with it has to follow.
pub fn forget_certificate(store: &Store) -> Result<(), StoreError> {
    store.remove_item(CERTIFICATE_ITEM)
}

/// Our sender certificate, with our phone number in it or not: kept until
/// an hour before it expires, then fetched again.
pub async fn certificate(
    store: &Store,
    chat: &AuthenticatedChatConnection,
    with_number: bool,
) -> Result<SenderCertificate, CertificateError> {
    let item = if with_number {
        CERTIFICATE_ITEM
    } else {
        "sender_certificate_no_number"
    };
    let valid = |expires: u64| expires.saturating_sub(EXPIRATION_BUFFER) > now_millis();
    if let Some(stored) = store.item::<StoredCertificate>(item)?
        && valid(stored.expires)
    {
        return Ok(SenderCertificate::deserialize(&stored.serialized)?);
    }
    let path = if with_number {
        "/v1/certificate/delivery"
    } else {
        "/v1/certificate/delivery?includeE164=false"
    };
    let response: CertificateResponse = net::get_json(chat, path).await?;
    let certificate = SenderCertificate::deserialize(&response.certificate)?;
    let expires = certificate.expiration()?.epoch_millis();
    if !valid(expires) || (!with_number && certificate.sender_e164()?.is_some()) {
        return Err(CertificateError::Invalid);
    }
    store.put_item(
        item,
        &StoredCertificate {
            expires,
            serialized: response.certificate,
        },
    )?;
    Ok(certificate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_say_how_to_send() {
        let profile_key = [7; 32];
        let key = access_key(&profile_key).unwrap();
        let verifier = crate::crypto::hmac_sha256(&key, &[0; 32]);
        assert_eq!(
            SealedSender::from_profile(Some(&verifier), false, &profile_key),
            SealedSender::Enabled
        );
        assert_eq!(
            SealedSender::from_profile(Some(&[1; 32]), false, &profile_key),
            SealedSender::Disabled
        );
        assert_eq!(
            SealedSender::from_profile(Some(&[1; 32]), true, &profile_key),
            SealedSender::Unrestricted
        );
        assert_eq!(SealedSender::from_profile(None, true, &profile_key), SealedSender::Disabled);

        assert!(SealedSender::Disabled.authorization(Some(&profile_key)).is_none());
        assert!(matches!(
            SealedSender::Unknown.authorization(Some(&profile_key)),
            Some(UserBasedAuthorization::AccessKey(found)) if found == key
        ));
        assert!(matches!(
            SealedSender::Unknown.authorization(None),
            Some(UserBasedAuthorization::AccessKey(found)) if found == [0; 16]
        ));
    }
}
