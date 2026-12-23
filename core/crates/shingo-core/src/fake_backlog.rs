//! Development aid: `SHINGO_FAKE_BACKLOG=<messages>[:<people>]`, with
//! `SHINGO_OFFLINE` on seeded data, catches up on that many messages from
//! that many people (40 unless given) over the last days, through the same
//! path as the server's queue, to see and time catching up.

use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use libsignal_core::{Aci, DeviceId};
use libsignal_protocol::{
    CiphertextMessageType, GenericSignedPreKey as _, IdentityKeyPair, InMemSignalProtocolStore,
    PreKeyBundle, ProtocolAddress, message_encrypt, process_prekey_bundle,
};
use prost::Message as _;
use tokio::sync::mpsc;

use crate::Shared;
use crate::account::{self, Account};
use crate::connection::{self, ConnectionState, Incoming};
use crate::proto::{self, envelope};
use crate::protocol_store::ProtocolStore;
use crate::receiver::Receiver;
use crate::store::IdentityKind;

/// The seeded account's, so it never adds to a real one.
const SEEDED_ACI: &str = "00000000-0000-4000-8000-000000000001";
const SENDERS: u32 = 40;
const SPAN_MILLIS: u64 = 3 * 24 * 60 * 60 * 1000;
const BODIES: [&str; 6] = [
    "Are we still on for Saturday?",
    "The forecast says clear skies above 2,000 m all weekend.",
    "ok",
    "I'll bring the rope and the stove, can someone take the tent?",
    "Photos from the hut are up, the sunrise was unreal.",
    "Running a bit late, start without me 🙏",
];

pub(crate) fn start(shared: &Arc<Shared>, account: Account, spec: &str) {
    let (count, senders) = spec.split_once(':').unwrap_or((spec, ""));
    let (Ok(count), senders) = (count.parse(), senders.parse().unwrap_or(SENDERS)) else {
        log::warn!("SHINGO_FAKE_BACKLOG is <messages>[:<people>]");
        return;
    };
    if account.aci != SEEDED_ACI {
        log::warn!("SHINGO_FAKE_BACKLOG works on seeded data only");
        return;
    }
    let shared = shared.clone();
    shared.clone().runtime.spawn(async move {
        let store = shared.store.clone();
        let made =
            tokio::task::spawn_blocking(move || envelopes(&store, &account, count, senders.max(1)))
                .await
                .expect("making the backlog does not panic");
        let (receiver, envelopes) = match made {
            Ok(made) => made,
            Err(error) => {
                log::error!("fake backlog: {error}");
                return;
            }
        };
        let receiver = Arc::new(Receiver::new(
            shared.store.clone(),
            shared.wanted.clone(),
            &receiver.0,
            receiver.1,
            None,
        ));
        let (sender, incoming) = mpsc::unbounded_channel();
        for envelope in envelopes {
            let _ = sender.send(Incoming::Envelope(envelope, None));
        }
        let _ = sender.send(Incoming::QueueEmpty);
        drop(sender);
        shared.set_connection_state(ConnectionState::Updating);
        let no_groups = |_| std::future::ready(false);
        connection::receive(&shared, &receiver, incoming, no_groups).await;
    });
}

/// Our keys to decrypt with, and the envelopes, oldest first.
fn envelopes(
    store: &Arc<crate::store::Store>,
    account: &Account,
    count: usize,
    senders: u32,
) -> Result<((Account, ProtocolStore), Vec<Bytes>), String> {
    let identity =
        IdentityKeyPair::try_from(account.aci_identity.as_slice()).map_err(|e| e.to_string())?;
    let signed = account::generate_signed_prekey(&identity).map_err(|e| e.to_string())?;
    let kyber = account::generate_last_resort_kyber_prekey(&identity).map_err(|e| e.to_string())?;
    store
        .save_signed_prekey(IdentityKind::Aci, &signed)
        .and_then(|()| store.save_kyber_prekey(IdentityKind::Aci, &kyber, true))
        .map_err(|e| e.to_string())?;
    let device = DeviceId::try_from(account.device_id).map_err(|_| "bad device id")?;
    let us = ProtocolAddress::new(account.aci.clone(), device);
    let bundle = PreKeyBundle::new(
        account.registration_id,
        device,
        None,
        signed.id().map_err(|e| e.to_string())?,
        signed.public_key().map_err(|e| e.to_string())?,
        signed.signature().map_err(|e| e.to_string())?,
        kyber.id().map_err(|e| e.to_string())?,
        kyber.public_key().map_err(|e| e.to_string())?,
        kyber.signature().map_err(|e| e.to_string())?,
        *identity.identity_key(),
    )
    .map_err(|e| e.to_string())?;

    let mut senders = (0..senders)
        .map(|index| {
            let aci = Aci::from(uuid::Uuid::from_u128(
                0x0000_0000_0000_4000_8000_0001_0000_0000 + u128::from(index),
            ));
            let identity = IdentityKeyPair::generate(&mut rand::rng());
            let mut store = InMemSignalProtocolStore::new(identity, 10_000 + index)
                .map_err(|e| e.to_string())?;
            let address = ProtocolAddress::new(
                aci.service_id_string(),
                DeviceId::try_from(1u32).expect("valid device id"),
            );
            futures::executor::block_on(process_prekey_bundle(
                &us,
                &address,
                &mut store.session_store,
                &mut store.identity_store,
                &bundle,
                SystemTime::now(),
                &mut rand::rng(),
            ))
            .map_err(|e| e.to_string())?;
            Ok((aci, address, store))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let now = crate::messages::now_millis();
    let step = SPAN_MILLIS / count.max(1) as u64;
    let mut envelopes = Vec::with_capacity(count);
    for index in 0..count {
        // Some people write much more than others.
        let sender = (index * index + index / 7) % senders.len();
        let (aci, address, store) = &mut senders[sender];
        let timestamp = now - SPAN_MILLIS + index as u64 * step;
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                body: Some(BODIES[index % BODIES.len()].into()),
                timestamp: Some(timestamp),
                ..Default::default()
            })),
            ..Default::default()
        };
        let encrypted = futures::executor::block_on(message_encrypt(
            &crate::outgoing::pad(&content),
            &us,
            address,
            &mut store.session_store,
            &mut store.identity_store,
            SystemTime::now(),
            &mut rand::rng(),
        ))
        .map_err(|e| e.to_string())?;
        let kind = match encrypted.message_type() {
            CiphertextMessageType::PreKey => envelope::Type::PrekeyMessage,
            _ => envelope::Type::DoubleRatchet,
        };
        envelopes.push(Bytes::from(
            proto::Envelope {
                r#type: Some(kind.into()),
                source_service_id: Some(aci.service_id_string()),
                source_device_id: Some(1),
                destination_service_id: Some(account.aci.clone()),
                client_timestamp: Some(timestamp),
                server_timestamp: Some(timestamp + 100),
                content: Some(encrypted.serialize().to_vec()),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
    }
    let protocol = ProtocolStore::new(
        store.clone(),
        IdentityKind::Aci,
        identity,
        account.registration_id,
    );
    Ok(((account.clone(), protocol), envelopes))
}
