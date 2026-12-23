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
use libsignal_net::chat::{ConnectError, LanguageList, SendError};
use libsignal_protocol::Timestamp;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::account::Account;
use crate::net::NetError;
use crate::receiver::{Batch, Receiver};
use crate::{Event, Shared};

const MIN_BACKOFF: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_secs(1)
};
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
    /// Not linked to an account anymore.
    Unlinked,
    /// Signal doesn't take this version of Shingo anymore.
    Expired,
}

pub(crate) enum Incoming {
    /// With no ack when it doesn't come from the server.
    Envelope(Bytes, Option<ServerMessageAck>),
    QueueEmpty,
    Closed(Closed),
}

/// Why the connection closed.
#[derive(Default)]
pub(crate) struct Closed {
    cause: Option<String>,
    /// Something else connected as this device.
    elsewhere: bool,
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
        let _ = self.0.send(Incoming::Closed(Closed {
            elsewhere: matches!(&cause, Some(BridgedError(SendError::ConnectedElsewhere))),
            cause: cause.map(|error| error.0.to_string()),
        }));
    }
}

type Connected = (Arc<AuthenticatedChatConnection>, mpsc::UnboundedReceiver<Incoming>);

async fn connect(shared: &Shared, account: &Account) -> Result<Connected, NetError> {
    let aci = Aci::parse_from_service_id_string(&account.aci)
        .ok_or(NetError::Account("bad stored ACI"))?;
    let device_id = DeviceId::try_from(account.device_id)
        .map_err(|_| NetError::Account("bad stored device id"))?;
    let connection = AuthenticatedChatConnection::connect(
        shared.network.manager(),
        aci,
        device_id,
        account.password.clone(),
        false,
        LanguageList::default(),
    )
    .await?;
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

/// Connects, and again whenever the socket drops, until the server says that
/// this device isn't linked anymore.
pub async fn run(shared: Arc<Shared>, account: Account, receiver: Arc<Receiver>) {
    // What was kept last time because it couldn't be handled goes first.
    let retrying = receiver.clone();
    match tokio::task::spawn_blocking(move || retrying.retry_unprocessed()).await {
        Ok(Ok(events)) => shared.queue.extend(events),
        Ok(Err(error)) => log::error!("failed to handle kept envelopes: {error}"),
        Err(panic) => log::error!("handling kept envelopes panicked: {panic}"),
    }
    let (shared, account) = (&shared, &account);
    stay_connected(shared, &receiver, || connect(shared, account)).await;
}

/// How long until connecting again: longer when the server says so.
fn next_try(error: &NetError, backoff: Duration) -> Duration {
    match error {
        NetError::Connect(ConnectError::RetryLater(later)) => {
            backoff.max(Duration::from_secs(later.retry_after_seconds.into()))
        }
        _ => backoff,
    }
}

/// Tells the server's final answers from trouble that passes, like the end
/// of `authenticate` in Signal-Desktop's
/// `ts/textsecure/SocketManager.preload.ts`.
async fn stay_connected<F: Future<Output = Result<Connected, NetError>>>(
    shared: &Arc<Shared>,
    receiver: &Arc<Receiver>,
    connect: impl Fn() -> F,
) {
    let mut backoff = MIN_BACKOFF;
    loop {
        shared.set_connection_state(ConnectionState::Connecting);
        let (connection, incoming) = match connect().await {
            Ok(connected) => connected,
            Err(NetError::Connect(ConnectError::DeviceDeregistered)) => return,
            Err(NetError::Connect(ConnectError::AppExpired)) => {
                log::error!("Signal doesn't take this version of Shingo anymore");
                shared.set_connection_state(ConnectionState::Expired);
                return std::future::pending().await;
            }
            Err(error) => {
                let wait = next_try(&error, backoff);
                log::warn!("chat connection failed: {error}, retrying in {wait:?}");
                shared.set_connection_state(ConnectionState::Offline);
                tokio::time::sleep(wait).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };
        backoff = MIN_BACKOFF;
        shared.set_connection_state(ConnectionState::Updating);
        *shared.chat.write().await = Some(connection.clone());
        shared.wanted.outbox.notify_one();
        shared.wanted.receipts.notify_one();
        let fetch_group = |group| shared.fetch_group_for_message(group);
        let closed = receive(shared, receiver, incoming, fetch_group).await;
        *shared.chat.write().await = None;
        connection.disconnect().await;
        shared.set_connection_state(ConnectionState::Offline);
        // Two that take the connection from each other don't do it all the
        // time.
        tokio::time::sleep(if closed.elsewhere { MAX_BACKOFF } else { MIN_BACKOFF }).await;
    }
}

/// Processes what comes in until the connection closes: envelopes in
/// batches of those already waiting, then the server's queue running
/// empty. `fetch_group` is `Shared::fetch_group_for_message`.
pub(crate) async fn receive<F: Future<Output = bool>>(
    shared: &Arc<Shared>,
    receiver: &Arc<Receiver>,
    mut incoming: mpsc::UnboundedReceiver<Incoming>,
    fetch_group: impl Fn(String) -> F,
) -> Closed {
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
                let added = process(shared, receiver, envelopes, acks, &fetch_group).await;
                if !caught_up && added > 0 {
                    new_messages += added;
                    shared.queue.push(Event::CatchingUp {
                        messages: new_messages,
                    });
                }
                if caught_up {
                    shared.wanted.profiles.notify_one();
                }
            }
            Incoming::QueueEmpty => {
                shared.set_connection_state(ConnectionState::Online);
                if let Err(error) = shared.store.groups_in_step() {
                    log::error!("database error: {error}");
                }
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
            Incoming::Closed(closed) => {
                log::info!(
                    "chat connection closed: {}",
                    closed.cause.as_deref().unwrap_or("locally")
                );
                return closed;
            }
        }
        if next.is_none() {
            next = incoming.recv().await;
        }
    }
    Closed::default()
}

/// Processes envelopes that arrived together, the rest again after one had
/// to wait for its group. Returns how many messages they brought.
async fn process<F: Future<Output = bool>>(
    shared: &Shared,
    receiver: &Arc<Receiver>,
    mut envelopes: Vec<Bytes>,
    mut acks: Vec<Option<ServerMessageAck>>,
    fetch_group: impl Fn(String) -> F,
) -> usize {
    let mut added = 0;
    let mut show = |events: Vec<Event>| {
        added += events
            .iter()
            .filter(|event| matches!(event, Event::MessageAdded { .. }))
            .count();
        shared.queue.extend(events);
    };
    while !envelopes.is_empty() {
        let (receiver, batch) = (receiver.clone(), envelopes.clone());
        let result = tokio::task::spawn_blocking({
            let receiver = receiver.clone();
            move || receiver.process_batch(&batch)
        })
        .await;
        let Batch { events, taken, waiting } = match result {
            Ok(Ok(batch)) => batch,
            // Not kept, so not acked: the server sends them again.
            Ok(Err(error)) => {
                log::error!("failed to store envelopes: {error}");
                break;
            }
            Err(panic) => {
                log::error!("envelope processing panicked: {panic}");
                break;
            }
        };
        show(events);
        // Acked even when processing failed: the server would only
        // redeliver the same undecryptable envelope forever.
        acks.drain(..taken).for_each(ack);
        envelopes.drain(..taken);
        let Some(waiting) = waiting else {
            continue;
        };
        let fetched = fetch_group(waiting.group.clone()).await;
        let result =
            tokio::task::spawn_blocking(move || receiver.handle_waiting(&waiting, fetched)).await;
        match result {
            Ok(Ok(events)) => show(events),
            // It's tried again at the next start.
            Ok(Err(error)) => log::error!("failed to store a message that waited: {error}"),
            Err(panic) => log::error!("handling a message that waited panicked: {panic}"),
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use libsignal_net::infra::errors::RetryLater;

    use super::*;
    use crate::fake_server::{Us, a_moment};

    /// Gives these answers to connecting, one after the other.
    async fn answered(us: &Us, answers: impl IntoIterator<Item = ConnectError>) {
        let answers = Mutex::new(answers.into_iter());
        let receiver = Arc::new(us.receiver());
        stay_connected(&us.shared, &receiver, || async {
            let answer = answers.lock().unwrap().next();
            Err(answer.expect("it goes on after the server's last word").into())
        })
        .await;
        assert!(answers.lock().unwrap().next().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connecting_goes_on_until_we_are_unlinked() {
        let us = Us::new();
        answered(
            &us,
            [
                ConnectError::Timeout,
                ConnectError::AllAttemptsFailed,
                ConnectError::DeviceDeregistered,
            ],
        )
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_version_thats_too_old_stops_connecting() {
        let us = Us::new();
        tokio::select! {
            () = answered(&us, [ConnectError::Timeout, ConnectError::AppExpired]) => {
                panic!("we are still linked")
            }
            () = a_moment() => {}
        }
        let state = *us.shared.connection_state.lock().unwrap();
        assert_eq!(state, ConnectionState::Expired);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_group_is_ahead_once_we_caught_up() {
        let us = Us::new();
        let group = us.group(&[&us.meet(1)]);
        us.shared.store.set_group_ahead(&group, true).unwrap();
        let (sender, incoming) = mpsc::unbounded_channel();
        assert!(sender.send(Incoming::QueueEmpty).is_ok());
        drop(sender);
        let receiver = Arc::new(us.receiver());
        receive(&us.shared, &receiver, incoming, |_| std::future::ready(false)).await;
        assert!(!us.shared.store.group_sender(&group, "anyone").unwrap().unwrap().ahead);
    }

    #[test]
    fn the_server_can_ask_to_wait_longer() {
        let backoff = Duration::from_secs(8);
        let asked = |retry_after_seconds| {
            next_try(&ConnectError::from(RetryLater { retry_after_seconds }).into(), backoff)
        };
        assert_eq!(asked(100), Duration::from_secs(100));
        assert_eq!(asked(1), backoff);
        assert_eq!(next_try(&ConnectError::Timeout.into(), backoff), backoff);
    }
}
