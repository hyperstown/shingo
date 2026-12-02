//! Connections to the Signal chat service, through the same libsignal layer
//! the official apps use.

use std::collections::HashMap;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method};
use libsignal_bridge_types::net::chat::{
    AuthenticatedChatConnection, BridgeChatConnection as _, ChatListener,
    ProvisioningChatConnection, ProvisioningListener, ServerMessageAck,
    UnauthenticatedChatConnection,
};
use libsignal_bridge_types::net::{BuildVariant, ConnectionManager, Environment};
use libsignal_bridge_types::support::BridgedError;
use libsignal_net::chat::{ConnectError, LanguageList, Request, SendError};
use libsignal_core::{Aci, DeviceId};
use libsignal_protocol::Timestamp;
use tokio::sync::mpsc;

use crate::account::Account;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("connect: {0}")]
    Connect(#[from] ConnectError),
    #[error("send: {0}")]
    Send(#[from] SendError),
    #[error("server replied {status}")]
    Status { status: http::StatusCode, body: Option<Bytes> },
    #[error("bad response: {0}")]
    BadResponse(#[from] serde_json::Error),
    #[error("{0}")]
    Account(&'static str),
    #[error("not connected")]
    Offline,
}

/// Our own on purpose: Signal-Desktop's `Signal-Desktop/<version> Linux
/// <release>` and `X-Signal-Agent: OWD` would pass us off as the official
/// app.
pub fn user_agent() -> String {
    format!("Shingo/{} Linux", env!("CARGO_PKG_VERSION"))
}

pub struct Network {
    manager: ConnectionManager,
}

impl Network {
    pub fn new() -> Self {
        Self {
            manager: ConnectionManager::new(
                Environment::Prod,
                &user_agent(),
                HashMap::new(),
                BuildVariant::Production,
            ),
        }
    }

    pub fn manager(&self) -> &ConnectionManager {
        &self.manager
    }

    /// Opens a provisioning socket. The server first sends the address to
    /// put into the QR code, then the encrypted envelope from the phone.
    pub async fn provisioning(
        &self,
    ) -> Result<(ProvisioningChatConnection, mpsc::UnboundedReceiver<ProvisioningEvent>), NetError>
    {
        let connection = ProvisioningChatConnection::connect(&self.manager).await?;
        let (sender, receiver) = mpsc::unbounded_channel();
        let connection = tokio::task::spawn_blocking(move || {
            connection.init_listener(Box::new(ProvisioningForwarder(sender)));
            connection
        })
        .await
        .expect("init_listener does not panic");
        Ok((connection, receiver))
    }

    /// Our own socket for a few requests before the session starts. What
    /// the server pushes on it isn't acknowledged, so it comes again to
    /// the session.
    pub async fn authenticated(
        &self,
        account: &Account,
    ) -> Result<AuthenticatedChatConnection, NetError> {
        let aci = Aci::parse_from_service_id_string(&account.aci)
            .ok_or(NetError::Account("bad stored ACI"))?;
        let device_id =
            DeviceId::try_from(account.device_id).map_err(|_| NetError::Account("bad device id"))?;
        let connection = AuthenticatedChatConnection::connect(
            &self.manager,
            aci,
            device_id,
            account.password.clone(),
            false,
            LanguageList::default(),
        )
        .await?;
        let connection = tokio::task::spawn_blocking(move || {
            connection.init_listener(Box::new(IgnoringListener));
            connection
        })
        .await
        .expect("init_listener does not panic");
        Ok(connection)
    }

    pub async fn unauthenticated(&self) -> Result<UnauthenticatedChatConnection, NetError> {
        let connection =
            UnauthenticatedChatConnection::connect(&self.manager, LanguageList::default()).await?;
        let connection = tokio::task::spawn_blocking(move || {
            connection.init_listener(Box::new(IgnoringListener));
            connection
        })
        .await
        .expect("init_listener does not panic");
        Ok(connection)
    }
}

pub enum ProvisioningEvent {
    Address(String),
    Envelope(Bytes),
    Interrupted(Option<String>),
}

struct ProvisioningForwarder(mpsc::UnboundedSender<ProvisioningEvent>);

fn ack(ack: ServerMessageAck) {
    if let Some(send) = ack.take()
        && let Err(error) = send(http::StatusCode::OK)
    {
        log::warn!("failed to ack server request: {error}");
    }
}

impl ProvisioningListener for ProvisioningForwarder {
    fn received_address(&mut self, address: String, send_ack: ServerMessageAck) {
        ack(send_ack);
        let _ = self.0.send(ProvisioningEvent::Address(address));
    }

    fn received_envelope(&mut self, envelope: Bytes, send_ack: ServerMessageAck) {
        ack(send_ack);
        let _ = self.0.send(ProvisioningEvent::Envelope(envelope));
    }

    fn connection_interrupted(&mut self, cause: Option<BridgedError<SendError>>) {
        let _ = self
            .0
            .send(ProvisioningEvent::Interrupted(cause.map(|e| e.0.to_string())));
    }
}

/// Sockets whose server pushes we leave alone.
struct IgnoringListener;

impl ChatListener for IgnoringListener {
    fn received_incoming_message(&mut self, _: Bytes, _: Timestamp, _: ServerMessageAck) {}
    fn received_queue_empty(&mut self) {}
    fn received_alerts(&mut self, _: Box<[String]>) {}
    fn received_server_timestamp(&mut self, _: Timestamp) {}
    fn connection_interrupted(&mut self, _: Option<BridgedError<SendError>>) {}
}

/// Sends a JSON request over a chat socket and parses the JSON reply.
pub async fn send_json<C, T>(
    connection: &C,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: &impl serde::Serialize,
) -> Result<T, NetError>
where
    C: libsignal_bridge_types::net::chat::BridgeChatConnection + Sync,
    T: serde::de::DeserializeOwned,
{
    let mut headers = headers;
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let request = Request {
        method,
        path: path.parse().expect("valid request path"),
        headers,
        body: Some(serde_json::to_vec(body)?.into()),
    };
    let response = connection.send(request, REQUEST_TIMEOUT).await?;
    if !response.status.is_success() {
        return Err(NetError::Status {
            status: response.status,
            body: response.body,
        });
    }
    let body = response.body.as_deref().filter(|body| !body.is_empty());
    Ok(serde_json::from_slice(body.unwrap_or(b"{}"))?)
}

/// Gets JSON over a chat socket.
pub async fn get_json<C, T>(connection: &C, path: &str) -> Result<T, NetError>
where
    C: libsignal_bridge_types::net::chat::BridgeChatConnection + Sync,
    T: serde::de::DeserializeOwned,
{
    let request = Request {
        method: Method::GET,
        path: path.parse().expect("valid request path"),
        headers: HeaderMap::new(),
        body: None,
    };
    let response = connection.send(request, REQUEST_TIMEOUT).await?;
    if !response.status.is_success() {
        return Err(NetError::Status {
            status: response.status,
            body: response.body,
        });
    }
    Ok(serde_json::from_slice(response.body.as_deref().unwrap_or(b"{}"))?)
}

pub fn basic_auth(username: &str, password: &str) -> HeaderValue {
    use base64::Engine as _;
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    let mut value = HeaderValue::try_from(format!("Basic {encoded}")).expect("base64 is ASCII");
    value.set_sensitive(true);
    value
}
