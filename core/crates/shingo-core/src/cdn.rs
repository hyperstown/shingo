//! HTTPS downloads from Signal's CDNs, which aren't reachable through the
//! chat socket. Uses libsignal's BoringSSL and certificate roots.

use std::time::Duration;

use boring::ssl::{SslConnector, SslMethod};
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use libsignal_net_infra::certs::RootCertificates;
use libsignal_net_infra::host::Host;

const TIMEOUT: Duration = Duration::from_secs(60);

/// CDN 0 holds avatars and stickers, behind Signal's own CA.
pub const CDN0_HOST: &str = "cdn.signal.org";

#[derive(Debug, thiserror::Error)]
pub enum CdnError {
    #[error("connection: {0}")]
    Connect(String),
    #[error("server replied {0}")]
    Status(http::StatusCode),
    #[error("download larger than {0} bytes")]
    TooLarge(usize),
    #[error("timed out")]
    Timeout,
}

fn connect_error(error: impl std::fmt::Display) -> CdnError {
    CdnError::Connect(error.to_string())
}

pub async fn download(
    host: &str,
    path: &str,
    roots: &RootCertificates,
    max_size: usize,
) -> Result<Vec<u8>, CdnError> {
    tokio::time::timeout(TIMEOUT, download_inner(host, path, roots, max_size))
        .await
        .map_err(|_| CdnError::Timeout)?
}

async fn download_inner(
    host: &str,
    path: &str,
    roots: &RootCertificates,
    max_size: usize,
) -> Result<Vec<u8>, CdnError> {
    let mut builder = SslConnector::builder(SslMethod::tls()).map_err(connect_error)?;
    roots
        .apply_to_connector(&mut builder, Host::Domain(host))
        .map_err(connect_error)?;
    let config = builder.build().configure().map_err(connect_error)?;

    let tcp = tokio::net::TcpStream::connect((host, 443))
        .await
        .map_err(connect_error)?;
    let tls = tokio_boring::connect(config, host, tcp)
        .await
        .map_err(connect_error)?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(connect_error)?;
    tokio::spawn(async move {
        if let Err(error) = connection.await {
            log::debug!("CDN connection ended: {error}");
        }
    });

    let request = http::Request::get(path)
        .header(http::header::HOST, host)
        .header(http::header::USER_AGENT, crate::net::user_agent())
        .body(Empty::<Bytes>::new())
        .map_err(connect_error)?;
    let response = sender.send_request(request).await.map_err(connect_error)?;
    if !response.status().is_success() {
        return Err(CdnError::Status(response.status()));
    }
    let body = Limited::new(response.into_body(), max_size)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                CdnError::TooLarge(max_size)
            } else {
                connect_error(error)
            }
        })?;
    Ok(body.to_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to the real CDN: `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn cdn0_handshake_with_signal_root() {
        let result = download(
            CDN0_HOST,
            "/profiles/does-not-exist",
            &libsignal_net::certs::SIGNAL_ROOT_CERTIFICATES,
            1024,
        )
        .await;
        assert!(
            matches!(result, Err(CdnError::Status(status)) if status.is_client_error()),
            "{result:?}"
        );
    }
}
