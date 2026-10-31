//! HTTP for RingRTC: peeking group calls and joining them go to Signal's
//! call server, which RingRTC leaves to the app; Signal-Desktop uses
//! fetch. Requests go out one after another on a thread of their own.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use ringrtc::core::call_manager::CallManager;
use ringrtc::lite::http;
use ringrtc::native::NativePlatform;

const TIMEOUT: Duration = Duration::from_secs(30);

// The call server's certificate is Signal's own, like the chat server's:
// libsignal's roots (rust/net/res), which Signal-Desktop's makeSfuRequest
// trusts through its certificateAuthority alone.
const SIGNAL_ROOTS: [&[u8]; 2] = [
    // Signal Messenger root, valid through 2032-01-24.
    include_bytes!("../res/signal.cer"),
    // Signal Messenger Ed25519 root, valid through 2036-06-16.
    include_bytes!("../res/signal-ed25519.cer"),
];

/// Takes RingRTC's requests for the thread.
pub struct Requests {
    sender: Sender<(u32, http::Request)>,
}

impl http::Delegate for Requests {
    fn send_request(&self, request_id: u32, request: http::Request) {
        let _ = self.sender.send((request_id, request));
    }
}

pub fn requests() -> (Requests, Receiver<(u32, http::Request)>) {
    let (sender, receiver) = channel();
    (Requests { sender }, receiver)
}

/// Sends the requests and hands the responses to the call manager, until
/// the endpoint goes and `Requests` with it.
pub fn start(
    mut call_manager: CallManager<NativePlatform>,
    receiver: Receiver<(u32, http::Request)>,
) {
    let spawned = std::thread::Builder::new()
        .name("calls-http".into())
        .spawn(move || {
            let agent = agent();
            for (request_id, request) in receiver {
                let response = send(&agent, request);
                call_manager.received_http_response(request_id, response);
            }
        });
    if let Err(error) = spawned {
        log::error!("failed to start the calls HTTP thread: {error}");
    }
}

fn agent() -> ureq::Agent {
    let roots = SIGNAL_ROOTS
        .into_iter()
        .map(ureq::tls::Certificate::from_der)
        .collect();
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::Specific(Arc::new(roots)))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into()
}

fn send(agent: &ureq::Agent, request: http::Request) -> Option<http::Response> {
    let http::Request {
        method,
        url,
        headers,
        body,
    } = request;
    // Without the query or headers, which may carry secrets.
    let path = url.split('?').next().unwrap_or_default().to_owned();
    let verb = match method {
        http::Method::Get => "GET",
        http::Method::Put => "PUT",
        http::Method::Post => "POST",
        http::Method::Delete => "DELETE",
    };
    let mut builder = match method {
        http::Method::Get => agent.get(&url).force_send_body(),
        http::Method::Delete => agent.delete(&url).force_send_body(),
        http::Method::Put => agent.put(&url),
        http::Method::Post => agent.post(&url),
    };
    for (name, value) in &headers {
        builder = builder.header(name, value);
    }
    let result = match body {
        Some(body) => builder.send(&body[..]),
        None => builder.send_empty(),
    };
    match result {
        Ok(response) => {
            let status = response.status().as_u16();
            log::info!("call server: {verb} {path}: {status}");
            let body = response
                .into_body()
                .read_to_vec()
                .inspect_err(|error| log::warn!("call server: {verb} {path} body: {error}"))
                .ok()?;
            Some(http::Response {
                status: status.into(),
                body,
            })
        }
        Err(error) => {
            log::warn!("call server: {verb} {path} failed: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the network"]
    fn call_server_handshake_with_signal_root() {
        let response = send(
            &agent(),
            http::Request {
                method: http::Method::Get,
                url: "https://sfu.voip.signal.org/v2/conference/participants".into(),
                headers: Default::default(),
                body: None,
            },
        );
        // Unauthorized, but over a connection that verified.
        assert!(response.is_some());
    }
}
