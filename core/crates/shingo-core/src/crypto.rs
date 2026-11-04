//! Small pieces of Signal-specific crypto that libsignal leaves to clients.
//! Mirrors `ts/Crypto.node.ts` and `ts/textsecure/ProvisioningCipher.node.ts`
//! in Signal-Desktop.

use aes::Aes256;
use aes::cipher::{KeyIvInit as _, StreamCipher as _};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as _, Mac as _};
use libsignal_protocol::{KeyPair, PublicKey};
use prost::Message as _;
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

use crate::proto;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("malformed {0}")]
    Malformed(&'static str),
    #[error("bad MAC")]
    BadMac,
    #[error(transparent)]
    Curve(#[from] libsignal_core::curve::CurveError),
    #[error(transparent)]
    Decode(#[from] prost::DecodeError),
}

pub fn hmac_sha256(key: &[u8], input: &[u8]) -> [u8; 32] {
    let mut hmac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key size");
    hmac.update(input);
    hmac.finalize().into_bytes().into()
}

pub(crate) fn derive_secrets(input: &[u8], salt: &[u8], info: &[u8]) -> [[u8; 32]; 3] {
    let mut output = [0u8; 96];
    Hkdf::<Sha256>::new(Some(salt), input)
        .expand(info, &mut output)
        .expect("96 bytes is a valid HKDF length");
    let mut result = [[0u8; 32]; 3];
    for (chunk, key) in output.chunks_exact(32).zip(&mut result) {
        key.copy_from_slice(chunk);
    }
    result
}

fn aes_256_ctr(key: &[u8; 32], data: &[u8]) -> Vec<u8> {
    let mut cipher = ctr::Ctr128BE::<Aes256>::new(&(*key).into(), &[0u8; 16].into());
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    out
}

/// Decrypts the `ProvisionEnvelope` the primary device sends to the
/// provisioning socket, using the key pair whose public half was in the QR code.
pub fn decrypt_provision_envelope(
    envelope: &proto::ProvisionEnvelope,
    our_key: &KeyPair,
) -> Result<proto::ProvisionMessage, CryptoError> {
    const VERSION: u8 = 1;
    const IV_LEN: usize = 16;
    const MAC_LEN: usize = 32;

    let their_key = PublicKey::deserialize(
        envelope
            .public_key
            .as_deref()
            .ok_or(CryptoError::Malformed("envelope key"))?,
    )?;
    let body = envelope
        .body
        .as_deref()
        .ok_or(CryptoError::Malformed("envelope body"))?;
    if body.len() < 1 + IV_LEN + MAC_LEN || body[0] != VERSION {
        return Err(CryptoError::Malformed("envelope body"));
    }
    let (signed, mac) = body.split_at(body.len() - MAC_LEN);
    let iv = &signed[1..1 + IV_LEN];
    let ciphertext = &signed[1 + IV_LEN..];

    let agreement = our_key.private_key.calculate_agreement(&their_key)?;
    let [cipher_key, mac_key, _] =
        derive_secrets(&agreement, &[0u8; 32], b"TextSecure Provisioning Message");

    if !bool::from(hmac_sha256(&mac_key, signed).ct_eq(mac)) {
        return Err(CryptoError::BadMac);
    }
    let plaintext = signal_crypto::aes_256_cbc_decrypt(ciphertext, &cipher_key, iv)
        .map_err(|_| CryptoError::Malformed("envelope ciphertext"))?;
    Ok(proto::ProvisionMessage::decode(plaintext.as_slice())?)
}

/// Encrypts our device name to our own identity key, so only devices of
/// this account can read it. Returns a serialized `DeviceName`.
pub fn encrypt_device_name(name: &str, identity_public: &PublicKey) -> Result<Vec<u8>, CryptoError> {
    let mut rng = rand::rng();
    let ephemeral = KeyPair::generate(&mut rng);
    let master_secret = ephemeral.private_key.calculate_agreement(identity_public)?;

    let auth_key = hmac_sha256(&master_secret, b"auth");
    let synthetic_iv = &hmac_sha256(&auth_key, name.as_bytes())[..16];

    let cipher_seed = hmac_sha256(&master_secret, b"cipher");
    let cipher_key = hmac_sha256(&cipher_seed, synthetic_iv);
    let ciphertext = aes_256_ctr(&cipher_key, name.as_bytes());

    Ok(proto::DeviceName {
        ephemeral_public: Some(ephemeral.public_key.serialize().into_vec()),
        synthetic_iv: Some(synthetic_iv.to_vec()),
        ciphertext: Some(ciphertext),
    }
    .encode_to_vec())
}

/// Our device's name as the phone set it, like Signal-Desktop's
/// AccountManager.decryptDeviceName.
pub fn decrypt_device_name(
    serialized: &[u8],
    identity_private: &libsignal_protocol::PrivateKey,
) -> Result<String, CryptoError> {
    let name = proto::DeviceName::decode(serialized)?;
    let ephemeral = PublicKey::deserialize(
        name.ephemeral_public
            .as_deref()
            .ok_or(CryptoError::Malformed("device name key"))?,
    )?;
    let synthetic_iv = name
        .synthetic_iv
        .as_deref()
        .ok_or(CryptoError::Malformed("device name iv"))?;
    let ciphertext = name
        .ciphertext
        .as_deref()
        .ok_or(CryptoError::Malformed("device name"))?;

    let master_secret = identity_private.calculate_agreement(&ephemeral)?;
    let cipher_seed = hmac_sha256(&master_secret, b"cipher");
    let cipher_key = hmac_sha256(&cipher_seed, synthetic_iv);
    let plaintext = aes_256_ctr(&cipher_key, ciphertext);

    let auth_key = hmac_sha256(&master_secret, b"auth");
    let expected_iv = &hmac_sha256(&auth_key, &plaintext)[..16];
    if !bool::from(expected_iv.ct_eq(synthetic_iv)) {
        return Err(CryptoError::BadMac);
    }
    String::from_utf8(plaintext).map_err(|_| CryptoError::Malformed("device name text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_name_round_trip() {
        let identity = KeyPair::generate(&mut rand::rng());
        let encrypted = encrypt_device_name("Shingo on desktop", &identity.public_key).unwrap();
        let decrypted = decrypt_device_name(&encrypted, &identity.private_key).unwrap();
        assert_eq!(decrypted, "Shingo on desktop");
    }

    #[test]
    fn provision_envelope_round_trip() {
        let ours = KeyPair::generate(&mut rand::rng());
        let theirs = KeyPair::generate(&mut rand::rng());
        let message = proto::ProvisionMessage {
            number: Some("+15551234567".into()),
            provisioning_code: Some("code".into()),
            ..Default::default()
        };

        let agreement = theirs.private_key.calculate_agreement(&ours.public_key).unwrap();
        let [cipher_key, mac_key, _] =
            derive_secrets(&agreement, &[0u8; 32], b"TextSecure Provisioning Message");
        let iv = [7u8; 16];
        let ciphertext =
            signal_crypto::aes_256_cbc_encrypt(&message.encode_to_vec(), &cipher_key, &iv).unwrap();
        let mut body = vec![1u8];
        body.extend_from_slice(&iv);
        body.extend_from_slice(&ciphertext);
        let mac = hmac_sha256(&mac_key, &body);
        body.extend_from_slice(&mac);

        let envelope = proto::ProvisionEnvelope {
            public_key: Some(theirs.public_key.serialize().into_vec()),
            body: Some(body),
        };
        assert_eq!(decrypt_provision_envelope(&envelope, &ours).unwrap(), message);

        let mut tampered = envelope.clone();
        let last = tampered.body.as_mut().unwrap().last_mut().unwrap();
        *last ^= 1;
        assert!(matches!(
            decrypt_provision_envelope(&tampered, &ours),
            Err(CryptoError::BadMac)
        ));
    }
}
