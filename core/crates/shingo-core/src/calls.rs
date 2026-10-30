//! Signaling for 1:1 calls: Signal's CallMessage to and from the calls
//! library's signals, and the TURN relays calls go through. The calls
//! themselves run in libshingocalls (calls/), the UI passes between us.
//! Mirrors Signal-Desktop's callingMessageToProto.node.ts and
//! calling.preload.ts.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;

use crate::proto::{self, call_message};

/// The calls library's Signal (calls/src/messages.rs); the UI passes it
/// through unchanged, so the two must stay alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Signal {
    Offer { video: bool, opaque: ByteBuf },
    Answer { opaque: ByteBuf },
    Ice { candidates: Vec<ByteBuf> },
    Hangup { hangup_type: i32, device: Option<u32> },
    Busy,
}

/// Our signal as Signal's CallMessage, and whether it should wake the
/// recipient's devices: only offers do.
pub fn to_proto(call_id: i64, device: Option<u32>, signal: &Signal) -> (proto::CallMessage, bool) {
    let id = Some(call_id as u64);
    let mut message = proto::CallMessage {
        destination_device_id: device,
        ..Default::default()
    };
    let mut urgent = false;
    match signal {
        Signal::Offer { video, opaque } => {
            use call_message::offer::Type;
            let kind = if *video {
                Type::OfferVideoCall
            } else {
                Type::OfferAudioCall
            };
            message.offer = Some(call_message::Offer {
                id,
                r#type: Some(kind.into()),
                opaque: Some(opaque.to_vec()),
            });
            urgent = true;
        }
        Signal::Answer { opaque } => {
            message.answer = Some(call_message::Answer {
                id,
                opaque: Some(opaque.to_vec()),
            });
        }
        Signal::Ice { candidates } => {
            message.ice_update = candidates
                .iter()
                .map(|candidate| call_message::IceUpdate {
                    id,
                    opaque: Some(candidate.to_vec()),
                })
                .collect();
        }
        Signal::Hangup {
            hangup_type,
            device,
        } => {
            message.hangup = Some(call_message::Hangup {
                id,
                r#type: Some(*hangup_type),
                device_id: *device,
            });
        }
        Signal::Busy => message.busy = Some(call_message::Busy { id }),
    }
    (message, urgent)
}

/// The signal in a received CallMessage with its call id, if it has one
/// we handle. Group call messages (`opaque`) aren't handled yet.
pub fn from_proto(message: &proto::CallMessage) -> Option<(i64, Signal)> {
    if let Some(offer) = &message.offer {
        let video = offer.r#type() == call_message::offer::Type::OfferVideoCall;
        return Some((
            offer.id? as i64,
            Signal::Offer {
                video,
                opaque: ByteBuf::from(offer.opaque.clone()?),
            },
        ));
    }
    if let Some(answer) = &message.answer {
        return Some((
            answer.id? as i64,
            Signal::Answer {
                opaque: ByteBuf::from(answer.opaque.clone()?),
            },
        ));
    }
    if let Some(first) = message.ice_update.first() {
        let candidates = message
            .ice_update
            .iter()
            .filter_map(|update| update.opaque.clone().map(ByteBuf::from))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return None;
        }
        return Some((first.id? as i64, Signal::Ice { candidates }));
    }
    if let Some(hangup) = &message.hangup {
        return Some((
            hangup.id? as i64,
            Signal::Hangup {
                hangup_type: hangup.r#type.unwrap_or_default(),
                device: hangup.device_id,
            },
        ));
    }
    if let Some(busy) = &message.busy {
        return Some((busy.id? as i64, Signal::Busy));
    }
    None
}

/// A TURN relay in the form the calls library takes it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IceServer {
    pub username: String,
    pub password: String,
    pub hostname: String,
    pub urls: Vec<String>,
}

/// The reply of GET /v2/calling/relays.
#[derive(Debug, Deserialize)]
pub struct Relays {
    #[serde(default)]
    relays: Vec<Relay>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Relay {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    hostname: Option<String>,
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    urls_with_ips: Vec<String>,
    ttl: Option<u64>,
}

impl Relays {
    /// The relays by IP first, with the hostname to check their
    /// certificates against, then by name, as in Signal-Desktop's
    /// `#getIceServers`.
    pub fn ice_servers(&self) -> Vec<IceServer> {
        self.relays
            .iter()
            .flat_map(|relay| {
                [
                    IceServer {
                        username: relay.username.clone(),
                        password: relay.password.clone(),
                        hostname: relay.hostname.clone().unwrap_or_default(),
                        urls: relay.urls_with_ips.clone(),
                    },
                    IceServer {
                        username: relay.username.clone(),
                        password: relay.password.clone(),
                        hostname: String::new(),
                        urls: relay.urls.clone(),
                    },
                ]
            })
            .collect()
    }

    /// How long the credentials stay good: the shortest of the relays'.
    fn ttl(&self) -> Duration {
        let seconds = self.relays.iter().filter_map(|relay| relay.ttl).min();
        Duration::from_secs(seconds.unwrap_or(0))
    }
}

/// The relays until their credentials expire.
#[derive(Default)]
pub struct RelayCache {
    cached: Mutex<Option<(Instant, Vec<IceServer>)>>,
}

impl RelayCache {
    pub fn get(&self) -> Option<Vec<IceServer>> {
        let cached = self.cached.lock().expect("not poisoned");
        cached
            .as_ref()
            .filter(|(expires, _)| Instant::now() < *expires)
            .map(|(_, servers)| servers.clone())
    }

    pub fn put(&self, relays: &Relays) -> Vec<IceServer> {
        let servers = relays.ice_servers();
        if !servers.is_empty() {
            *self.cached.lock().expect("not poisoned") =
                Some((Instant::now() + relays.ttl(), servers.clone()));
        }
        servers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_round_trip_through_call_messages() {
        let signals = [
            Signal::Offer {
                video: true,
                opaque: ByteBuf::from(vec![1, 2, 3]),
            },
            Signal::Answer {
                opaque: ByteBuf::from(vec![4]),
            },
            Signal::Ice {
                candidates: vec![ByteBuf::from(vec![5]), ByteBuf::from(vec![6, 7])],
            },
            Signal::Hangup {
                hangup_type: 1,
                device: Some(2),
            },
            Signal::Busy,
        ];
        for signal in signals {
            // Call ids are random u64s, so half of them are negative here.
            let (message, urgent) = to_proto(-5, None, &signal);
            assert_eq!(urgent, matches!(signal, Signal::Offer { .. }));
            assert_eq!(from_proto(&message), Some((-5, signal)));
        }
    }

    #[test]
    fn relays_come_by_ip_first_and_expire() {
        let relays: Relays = serde_json::from_str(
            r#"{"relays":[{"username":"u","password":"p","hostname":"turn.example",
                "urls":["turn:turn.example"],"urlsWithIps":["turn:1.2.3.4"],"ttl":60}]}"#,
        )
        .unwrap();
        let servers = relays.ice_servers();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].urls, ["turn:1.2.3.4"]);
        assert_eq!(servers[0].hostname, "turn.example");
        assert_eq!(servers[1].urls, ["turn:turn.example"]);
        assert_eq!(servers[1].hostname, "");

        let cache = RelayCache::default();
        assert_eq!(cache.get(), None);
        cache.put(&relays);
        assert_eq!(cache.get(), Some(servers));
    }
}
