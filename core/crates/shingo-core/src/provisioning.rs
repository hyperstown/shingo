//! The QR code linking flow. Mirrors Signal-Desktop's
//! `ts/textsecure/Provisioner.preload.ts`.

use std::collections::VecDeque;
use std::time::Duration;

use base64::Engine as _;
use libsignal_bridge_types::net::chat::{BridgeChatConnection as _, ProvisioningChatConnection};
use libsignal_protocol::KeyPair;
use prost::Message as _;
use tokio::sync::mpsc;

use crate::crypto;
use crate::net::{NetError, Network, ProvisioningEvent};
use crate::proto;

const ROTATION_INTERVAL: Duration = Duration::from_secs(45);
const MAX_ROTATIONS: usize = 6;
const MAX_OPEN_SOCKETS: usize = 2;

#[derive(Debug, thiserror::Error)]
pub enum ProvisioningError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("the QR code expired")]
    Expired,
    #[error("provisioning connection lost: {0}")]
    Interrupted(String),
    #[error("bad provisioning envelope: {0}")]
    Envelope(#[from] crypto::CryptoError),
    #[error("bad provisioning envelope: {0}")]
    Decode(#[from] prost::DecodeError),
}

struct Socket {
    generation: usize,
    connection: ProvisioningChatConnection,
    key: KeyPair,
}

/// Characters that survive in a URL query value, like JavaScript's
/// `URLSearchParams` leaves them.
fn encode_query_value(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                result.push(byte as char)
            }
            b' ' => result.push('+'),
            _ => result.push_str(&format!("%{byte:02X}")),
        }
    }
    result
}

/// With `transfer`, the phone offers to send its message history along
/// ("link and sync").
fn link_url(address: &str, key: &KeyPair, transfer: bool) -> String {
    let public_key =
        base64::engine::general_purpose::STANDARD.encode(key.public_key.serialize());
    // We link without a phone number identity, like Signal-Desktop.
    let capabilities = if transfer { "nopni,nopni2,backup5" } else { "nopni,nopni2" };
    format!(
        "sgnl://linkdevice?uuid={}&pub_key={}&capabilities={}",
        encode_query_value(address),
        encode_query_value(&public_key),
        encode_query_value(capabilities),
    )
}

/// One that links nothing, to look at.
pub fn made_up_url() -> String {
    link_url("made-up", &KeyPair::generate(&mut rand::rng()), true)
}

async fn open_socket(
    network: &Network,
    generation: usize,
    events: &mpsc::UnboundedSender<(usize, ProvisioningEvent)>,
) -> Result<Socket, NetError> {
    let (connection, mut receiver) = network.provisioning().await?;
    let events = events.clone();
    tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            if events.send((generation, event)).is_err() {
                break;
            }
        }
    });
    Ok(Socket {
        generation,
        connection,
        key: KeyPair::generate(&mut rand::rng()),
    })
}

/// Shows link URLs through `on_url` until the phone scans one, then
/// returns the decrypted provisioning message.
pub async fn provision(
    network: &Network,
    transfer: bool,
    mut on_url: impl FnMut(String),
) -> Result<proto::ProvisionMessage, ProvisioningError> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let mut sockets = VecDeque::new();
    let mut generation = 0;
    sockets.push_back(open_socket(network, generation, &sender).await?);
    let mut next_rotation = tokio::time::Instant::now() + ROTATION_INTERVAL;

    let result = loop {
        tokio::select! {
            event = receiver.recv() => {
                let (from, event) = event.expect("we hold a sender");
                let Some(socket) = sockets.iter().find(|socket| socket.generation == from) else {
                    continue;
                };
                match event {
                    ProvisioningEvent::Address(address) => {
                        on_url(link_url(&address, &socket.key, transfer));
                    }
                    ProvisioningEvent::Envelope(bytes) => {
                        let envelope = proto::ProvisionEnvelope::decode(bytes)?;
                        break Ok(crypto::decrypt_provision_envelope(&envelope, &socket.key)?);
                    }
                    ProvisioningEvent::Interrupted(cause) => {
                        sockets.retain(|socket| socket.generation != from);
                        if sockets.is_empty() {
                            break Err(ProvisioningError::Interrupted(
                                cause.unwrap_or_else(|| "closed".into()),
                            ));
                        }
                    }
                }
            }
            () = tokio::time::sleep_until(next_rotation) => {
                next_rotation += ROTATION_INTERVAL;
                generation += 1;
                if generation >= MAX_ROTATIONS {
                    break Err(ProvisioningError::Expired);
                }
                sockets.push_back(open_socket(network, generation, &sender).await?);
                while sockets.len() > MAX_OPEN_SOCKETS {
                    if let Some(old) = sockets.pop_front() {
                        old.connection.disconnect().await;
                    }
                }
            }
        }
    };

    for socket in sockets {
        socket.connection.disconnect().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_url_is_escaped() {
        let key = KeyPair::generate(&mut rand::rng());
        let url = link_url("a/b+c=", &key, true);
        assert!(url.starts_with("sgnl://linkdevice?uuid=a%2Fb%2Bc%3D&pub_key="));
        assert!(url.ends_with("&capabilities=nopni%2Cnopni2%2Cbackup5"));
        assert!(link_url("a", &key, false).ends_with("&capabilities=nopni%2Cnopni2"));
        let query = &url["sgnl://linkdevice?".len()..];
        for pair in query.split('&') {
            let (_, value) = pair.split_once('=').unwrap();
            assert!(!value.contains(['/', '+', '=']), "{value}");
        }
    }
}
