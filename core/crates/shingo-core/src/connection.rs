//! Keeps the authenticated chat socket open and feeds incoming envelopes to
//! the [`Receiver`] in order, those that arrived together in one batch.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use libsignal_bridge_types::net::chat::{
    AuthenticatedChatConnection, BridgeChatConnection as _, ChatListener, ServerMessageAck,
};
use libsignal_bridge_types::support::BridgedError;
use libsignal_core::{Aci, DeviceId};
use libsignal_net::chat::{LanguageList, SendError};
use libsignal_protocol::Timestamp;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::account::Account;
use crate::receiver::Receiver;
use crate::{Event, Shared};

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Envelopes stored in one transaction, Signal-Desktop's
/// decryptAndCacheBatcher's maxSize.
const MAX_BATCH: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Connecting,
    /// Connected and the server has delivered everything it had queued.
    Online,
    /// Connected, still receiving queued messages.
    Updating,
    Offline,
}

pub(crate) enum Incoming {
    /// With no ack when it doesn't come from the server.
    Envelope(Bytes, Option<ServerMessageAck>),
    QueueEmpty,
    Closed(Option<String>),
}

struct Forwarder(mpsc::UnboundedSender<Incoming>);

impl ChatListener for Forwarder {
    fn received_incoming_message(&mut self, envelope: Bytes, _: Timestamp, ack: ServerMessageAck) {
        let _ = self.0.send(Incoming::Envelope(envelope, Some(ack)));
    }

    fn received_queue_empty(&mut self) {
        let _ = self.0.send(Incoming::QueueEmpty);
    }

    fn received_alerts(&mut self, alerts: Box<[String]>) {
        if !alerts.is_empty() {
            log::warn!("server alerts: {}", alerts.join(", "));
        }
    }

    fn received_server_timestamp(&mut self, _: Timestamp) {}

    fn connection_interrupted(&mut self, cause: Option<BridgedError<SendError>>) {
        let _ = self.0.send(Incoming::Closed(cause.map(|e| e.0.to_string())));
    }
}

async fn connect(
    shared: &Shared,
    account: &Account,
) -> Result<(Arc<AuthenticatedChatConnection>, mpsc::UnboundedReceiver<Incoming>), String> {
    let aci = Aci::parse_from_service_id_string(&account.aci).ok_or("bad stored ACI")?;
    let device_id = DeviceId::try_from(account.device_id).map_err(|_| "bad stored device id")?;
    let connection = AuthenticatedChatConnection::connect(
        shared.network.manager(),
        aci,
        device_id,
        account.password.clone(),
        false,
        LanguageList::default(),
    )
    .await
    .map_err(|error| error.to_string())?;
    let (sender, receiver) = mpsc::unbounded_channel();
    let connection = tokio::task::spawn_blocking(move || {
        connection.init_listener(Box::new(Forwarder(sender)));
        connection
    })
    .await
    .expect("init_listener does not panic");
    Ok((Arc::new(connection), receiver))
}

fn ack(ack: Option<ServerMessageAck>) {
    if let Some(send) = ack.and_then(|ack| ack.take())
        && let Err(error) = send(http::StatusCode::OK)
    {
        log::warn!("failed to ack envelope: {error}");
    }
}

/// Runs until the task is aborted, reconnecting whenever the socket drops.
pub async fn run(shared: Arc<Shared>, account: Account, receiver: Arc<Receiver>) {
    // What was kept last time because it couldn't be handled goes first.
    let retrying = receiver.clone();
    match tokio::task::spawn_blocking(move || retrying.retry_unprocessed()).await {
        Ok(Ok(events)) => {
            for event in events {
                shared.queue.push(event);
            }
        }
        Ok(Err(error)) => log::error!("failed to handle kept envelopes: {error}"),
        Err(panic) => log::error!("handling kept envelopes panicked: {panic}"),
    }
    let mut backoff = MIN_BACKOFF;
    loop {
        shared.set_connection_state(ConnectionState::Connecting);
        let (connection, incoming) = match connect(&shared, &account).await {
            Ok(connected) => connected,
            Err(error) => {
                log::warn!("chat connection failed: {error}, retrying in {backoff:?}");
                shared.set_connection_state(ConnectionState::Offline);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };
        backoff = MIN_BACKOFF;
        shared.set_connection_state(ConnectionState::Updating);
        *shared.chat.write().await = Some(connection.clone());
        shared.wanted.outbox.notify_one();
        shared.wanted.receipts.notify_one();
        receive(&shared, &receiver, incoming).await;
        *shared.chat.write().await = None;
        connection.disconnect().await;
        shared.set_connection_state(ConnectionState::Offline);
        tokio::time::sleep(MIN_BACKOFF).await;
    }
}

/// Processes what comes in until the connection closes: envelopes in
/// batches of those already waiting, then the server's queue running
/// empty.
pub(crate) async fn receive(
    shared: &Arc<Shared>,
    receiver: &Arc<Receiver>,
    mut incoming: mpsc::UnboundedReceiver<Incoming>,
) {
    let mut caught_up = false;
    // Like Signal-Desktop's "App loaded - messages: N", for how long
    // catching up takes.
    let mut catching_up = (Instant::now(), 0usize);
    let mut new_messages = 0;

    let mut next = incoming.recv().await;
    while let Some(event) = next.take() {
        match event {
            Incoming::Envelope(bytes, envelope_ack) => {
                // The ones already waiting go along, without waiting
                // for more: a batch when catching up, one at a time
                // otherwise.
                let mut envelopes = vec![bytes];
                let mut acks = vec![envelope_ack];
                while envelopes.len() < MAX_BATCH {
                    match incoming.try_recv() {
                        Ok(Incoming::Envelope(bytes, envelope_ack)) => {
                            envelopes.push(bytes);
                            acks.push(envelope_ack);
                        }
                        Ok(other) => {
                            next = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                if !caught_up {
                    catching_up.1 += envelopes.len();
                }
                let receiver = receiver.clone();
                let result = tokio::task::spawn_blocking(move || {
                    receiver.process_batch(&envelopes)
                })
                .await;
                match result {
                    Ok(Ok(events)) => {
                        let added = events
                            .iter()
                            .filter(|event| matches!(event, Event::MessageAdded { .. }))
                            .count();
                        for event in events {
                            shared.queue.push(event);
                        }
                        if !caught_up && added > 0 {
                            new_messages += added;
                            shared.queue.push(Event::CatchingUp {
                                messages: new_messages,
                            });
                        }
                        // Acked even when processing failed: the server
                        // would only redeliver the same undecryptable
                        // envelope forever.
                        for envelope_ack in acks {
                            ack(envelope_ack);
                        }
                    }
                    // Not kept, so not acked: the server sends them again.
                    Ok(Err(error)) => log::error!("failed to store envelopes: {error}"),
                    Err(panic) => log::error!("envelope processing panicked: {panic}"),
                }
                if caught_up {
                    shared.wanted.profiles.notify_one();
                }
            }
            Incoming::QueueEmpty => {
                shared.set_connection_state(ConnectionState::Online);
                if !caught_up {
                    caught_up = true;
                    log::info!(
                        "caught up: {} envelopes in {} ms",
                        catching_up.1,
                        catching_up.0.elapsed().as_millis()
                    );
                    shared.wanted.storage.notify_one();
                    shared.wanted.contacts.notify_one();
                    shared.wanted.keys.notify_one();
                    shared.wanted.device_name.notify_one();
                }
                shared.wanted.groups.notify_one();
                shared.wanted.profiles.notify_one();
                shared.wanted.decryption_errors.notify_one();
                shared.wanted.receipts.notify_one();
            }
            Incoming::Closed(cause) => {
                log::info!(
                    "chat connection closed: {}",
                    cause.as_deref().unwrap_or("locally")
                );
                return;
            }
        }
        if next.is_none() {
            next = incoming.recv().await;
        }
    }
}
