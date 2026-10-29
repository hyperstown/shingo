//! HTTPS requests to Signal hosts that aren't reachable through the chat
//! socket: the CDNs and the storage service (which also serves groups).
//! Uses libsignal's BoringSSL; every Signal host is behind Signal's own CA.

use std::time::Duration;

use boring::ssl::{SslConnector, SslMethod};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use libsignal_net_infra::host::Host;

const TIMEOUT: Duration = Duration::from_secs(60);

/// CDN 0 holds avatars and stickers.
pub const CDN0_HOST: &str = "cdn.signal.org";
/// The storage service: contacts and group state.
pub const STORAGE_HOST: &str = "storage.signal.org";

#[derive(Debug, thiserror::Error)]
pub enum HttpsError {
    #[error("connection: {0}")]
    Connect(String),
    #[error("server replied {0}")]
    Status(StatusCode),
    #[error("response larger than {0} bytes")]
    TooLarge(usize),
    #[error("timed out")]
    Timeout,
}

fn connect_error(error: impl std::fmt::Display) -> HttpsError {
    HttpsError::Connect(error.to_string())
}

pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub struct Request<'a> {
    pub method: Method,
    pub host: &'a str,
    pub path: &'a str,
    pub headers: HeaderMap,
    pub body: Bytes,
    /// Longer responses fail with [`HttpsError::TooLarge`].
    pub max_response: usize,
    pub timeout: Duration,
}

impl<'a> Request<'a> {
    pub fn get(host: &'a str, path: &'a str, max_response: usize) -> Self {
        Self {
            method: Method::GET,
            host,
            path,
            headers: HeaderMap::new(),
            body: Bytes::new(),
            max_response,
            timeout: TIMEOUT,
        }
    }
}

/// Sends one request on a fresh connection. Any status is returned as is.
pub async fn send(request: Request<'_>) -> Result<Response, HttpsError> {
    let timeout = request.timeout;
    tokio::time::timeout(timeout, send_inner(request))
        .await
        .map_err(|_| HttpsError::Timeout)?
}

/// GETs `path` and fails unless the server replies with success.
pub async fn download(host: &str, path: &str, max_size: usize) -> Result<Vec<u8>, HttpsError> {
    let response = send(Request::get(host, path, max_size)).await?;
    if !response.status.is_success() {
        return Err(HttpsError::Status(response.status));
    }
    Ok(response.body)
}

/// Sends the request and returns the response with its body unread.
async fn request(
    request: Request<'_>,
) -> Result<http::Response<hyper::body::Incoming>, HttpsError> {
    let host = request.host;
    let mut builder = SslConnector::builder(SslMethod::tls()).map_err(connect_error)?;
    libsignal_net::certs::SIGNAL_ROOT_CERTIFICATES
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
            log::debug!("HTTPS connection ended: {error}");
        }
    });

    let mut builder = http::Request::builder()
        .method(request.method)
        .uri(request.path)
        .header(http::header::HOST, host)
        .header(http::header::USER_AGENT, crate::net::user_agent());
    if let Some(headers) = builder.headers_mut() {
        headers.extend(request.headers);
    }
    let http_request = builder
        .body(Full::new(request.body))
        .map_err(connect_error)?;
    sender
        .send_request(http_request)
        .await
        .map_err(connect_error)
}

async fn send_inner(request: Request<'_>) -> Result<Response, HttpsError> {
    let max_size = request.max_response;
    let response = self::request(request).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = Limited::new(response.into_body(), max_size)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                HttpsError::TooLarge(max_size)
            } else {
                connect_error(error)
            }
        })?;
    Ok(Response {
        status,
        headers,
        body: body.to_bytes().to_vec(),
    })
}

/// GETs `path` into the file at `target`, going on from where an earlier
/// try stopped. `progress` gets the bytes we have and the whole size.
/// Fails if nothing arrives for a minute, or past `max_size`.
pub async fn download_to_file(
    host: &str,
    path: &str,
    target: &std::path::Path,
    max_size: u64,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), HttpsError> {
    use std::io::Write as _;

    let io_error = |error: std::io::Error| HttpsError::Connect(error.to_string());
    let have = std::fs::metadata(target).map_or(0, |metadata| metadata.len());
    let mut request = Request::get(host, path, 0);
    if have > 0 {
        let range = HeaderValue::try_from(format!("bytes={have}-")).expect("ASCII");
        request.headers.insert(http::header::RANGE, range);
    }
    let response = tokio::time::timeout(TIMEOUT, self::request(request))
        .await
        .map_err(|_| HttpsError::Timeout)??;
    let status = response.status();
    let offset = match status {
        StatusCode::PARTIAL_CONTENT => have,
        StatusCode::OK => 0,
        StatusCode::RANGE_NOT_SATISFIABLE => {
            // What we have doesn't fit what's there; start over next time.
            std::fs::remove_file(target).map_err(io_error)?;
            return Err(HttpsError::Status(status));
        }
        status => return Err(HttpsError::Status(status)),
    };
    let length = response
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let total = offset + length.unwrap_or_default();
    if total > max_size {
        return Err(HttpsError::TooLarge(max_size as usize));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .append(offset > 0)
        .open(target)
        .map_err(io_error)?;
    let mut done = offset;
    progress(done, total);
    let mut body = response.into_body();
    while let Some(frame) = tokio::time::timeout(TIMEOUT, body.frame())
        .await
        .map_err(|_| HttpsError::Timeout)?
    {
        let Ok(data) = frame.map_err(connect_error)?.into_data() else {
            continue;
        };
        done += data.len() as u64;
        if done > max_size {
            return Err(HttpsError::TooLarge(max_size as usize));
        }
        file.write_all(&data).map_err(io_error)?;
        progress(done, total.max(done));
    }
    file.sync_all().map_err(io_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to the real CDN: `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn cdn0_handshake_with_signal_root() {
        let result = download(CDN0_HOST, "/profiles/does-not-exist", 1024).await;
        assert!(
            matches!(result, Err(HttpsError::Status(status)) if status.is_client_error()),
            "{result:?}"
        );
    }

    #[tokio::test]
    #[ignore]
    async fn storage_handshake_with_signal_root() {
        let response = send(Request::get(STORAGE_HOST, "/v1/storage/manifest", 1024))
            .await
            .unwrap();
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
}
