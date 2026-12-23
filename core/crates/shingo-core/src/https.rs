//! HTTPS requests to Signal hosts that aren't reachable through the chat
//! socket: the CDNs and the storage service (which also serves groups).
//! Uses libsignal's BoringSSL; every Signal host is behind Signal's own CA.
//! Websites, for link previews, are trusted by the system's authorities.
//! Follows Signal-Desktop's `_outerAjax` and `_promiseAjax` in
//! `ts/textsecure/WebAPI.preload.ts`: its timeout, its retries of
//! requests that got no answer, and its distrust of storage service
//! replies that don't come from a Signal server.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use boring::ssl::{SslConnector, SslMethod};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Body, Bytes, Frame, SizeHint};
use hyper_util::rt::TokioIo;
use libsignal_net_infra::host::Host;
use tokio::sync::Notify;

/// Signal-Desktop's `DEFAULT_TIMEOUT`.
const TIMEOUT: Duration = Duration::from_secs(30);
/// A request that got no answer goes again, this many tries in all, a
/// second apart: Signal-Desktop's `_retry`.
const TRIES: usize = 3;
const RETRY_DELAY: Duration = Duration::from_secs(1);
/// How long an upload may stand still, the `MINUTE` that Signal-Desktop's
/// `tusProtocol.node.ts` gives all of it.
const UPLOAD_STALL: Duration = Duration::from_secs(60);
/// What only a Signal server puts on its replies.
const SIGNAL_TIMESTAMP: &str = "x-signal-timestamp";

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
    /// The answer broke off.
    #[error("reading the reply: {0}")]
    Body(String),
    /// The cloud in front of the storage service can answer by itself,
    /// so its 403 says nothing about us.
    #[error("storage service replied {0} without a Signal timestamp")]
    NotFromSignal(StatusCode),
}

impl HttpsError {
    /// No answer came: Signal-Desktop's code -1.
    fn no_answer(&self) -> bool {
        matches!(self, Self::Connect(_) | Self::Timeout)
    }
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

/// Sends one request on a fresh connection. Any status is returned as is,
/// but a 403 from the storage service only when a Signal server sent it.
pub async fn send(request: Request<'_>) -> Result<Response, HttpsError> {
    let mut tries = 1;
    loop {
        let result = tokio::time::timeout(request.timeout, answer(&request, &Arc::default()))
            .await
            .map_err(|_| HttpsError::Timeout)
            .and_then(|result| result);
        match result {
            Err(error) if error.no_answer() && tries < TRIES => {
                tries += 1;
                tokio::time::sleep(RETRY_DELAY).await;
            }
            Ok(response) if request.host == STORAGE_HOST => return checked(response),
            result => return result,
        }
    }
}

/// Sends a request with a lot of data, once: what broke off is for the
/// caller to go on with. It takes as long as it needs while the data moves.
pub async fn upload(request: Request<'_>) -> Result<Response, HttpsError> {
    let moved = Arc::new(Notify::new());
    while_moving(answer(&request, &moved), &moved, UPLOAD_STALL).await
}

/// Waits for `work`, unless nothing `moved` for so long.
async fn while_moving<T>(
    work: impl Future<Output = Result<T, HttpsError>>,
    moved: &Notify,
    stall: Duration,
) -> Result<T, HttpsError> {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return result,
            () = moved.notified() => {}
            () = tokio::time::sleep(stall) => return Err(HttpsError::Timeout),
        }
    }
}

/// A request's data, telling `moved` when the connection has taken more.
struct Outgoing {
    rest: Bytes,
    moved: Arc<Notify>,
}

impl Body for Outgoing {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        const PIECE: usize = 64 * 1024;
        self.moved.notify_one();
        let length = self.rest.len().min(PIECE);
        Poll::Ready((length > 0).then(|| Ok(Frame::data(self.rest.split_to(length)))))
    }

    fn is_end_stream(&self) -> bool {
        self.rest.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.rest.len() as u64)
    }
}

/// Signal-Desktop's check of storage service replies: without the
/// timestamp header the reply didn't come from Signal, and a 403 then
/// mustn't make us drop a group.
fn checked(response: Response) -> Result<Response, HttpsError> {
    if response.headers.contains_key(SIGNAL_TIMESTAMP) {
        return Ok(response);
    }
    log::error!(
        "storage service replied {} without {SIGNAL_TIMESTAMP}",
        response.status
    );
    if response.status == StatusCode::FORBIDDEN {
        return Err(HttpsError::NotFromSignal(response.status));
    }
    Ok(response)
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
    request: &Request<'_>,
    moved: &Arc<Notify>,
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
        .method(request.method.clone())
        .uri(request.path)
        .header(http::header::HOST, host)
        .header(http::header::USER_AGENT, crate::net::user_agent());
    if let Some(headers) = builder.headers_mut() {
        headers.extend(request.headers.clone());
    }
    let http_request = builder
        .body(Outgoing {
            rest: request.body.clone(),
            moved: moved.clone(),
        })
        .map_err(connect_error)?;
    sender
        .send_request(http_request)
        .await
        .map_err(connect_error)
}

async fn answer(request: &Request<'_>, moved: &Arc<Notify>) -> Result<Response, HttpsError> {
    let max_size = request.max_response;
    let response = self::request(request, moved).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = Limited::new(response.into_body(), max_size)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                HttpsError::TooLarge(max_size)
            } else {
                HttpsError::Body(error.to_string())
            }
        })?;
    Ok(Response {
        status,
        headers,
        body: body.to_bytes().to_vec(),
    })
}

/// How long a download waits for the answer to start, then for each
/// piece of it.
#[derive(Clone, Copy)]
pub struct Waits {
    pub answer: Duration,
    pub data: Duration,
}

/// GETs `path` into the file at `target`, going on from where an earlier
/// try stopped. `progress` gets the bytes we have and the whole size.
/// Fails when an answer or its data keep us waiting longer than `waits`
/// says, or past `max_size`; a request that got no answer goes again,
/// like Signal-Desktop's `_retry`.
pub async fn download_to_file(
    host: &str,
    path: &str,
    target: &std::path::Path,
    max_size: u64,
    waits: Waits,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), HttpsError> {
    use std::io::Write as _;

    let io_error = |error: std::io::Error| HttpsError::Body(error.to_string());
    let have = std::fs::metadata(target).map_or(0, |metadata| metadata.len());
    let mut request = Request::get(host, path, 0);
    if have > 0 {
        let range = HeaderValue::try_from(format!("bytes={have}-")).expect("ASCII");
        request.headers.insert(http::header::RANGE, range);
    }
    let mut tries = 1;
    let response = loop {
        let result = tokio::time::timeout(waits.answer, self::request(&request, &Arc::default()))
            .await
            .map_err(|_| HttpsError::Timeout)
            .and_then(|result| result);
        match result {
            Err(error) if error.no_answer() && tries < TRIES => {
                tries += 1;
                tokio::time::sleep(RETRY_DELAY).await;
            }
            result => break result?,
        }
    };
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
    while let Some(frame) = tokio::time::timeout(waits.data, body.frame())
        .await
        .map_err(|_| HttpsError::Body("stalled".into()))?
    {
        let Ok(data) = frame
            .map_err(|error| HttpsError::Body(error.to_string()))?
            .into_data()
        else {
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

/// Where Linux distributions keep their certificate authorities, as Go's
/// crypto/x509 looks for them.
const SYSTEM_ROOTS: [&str; 6] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

fn system_roots() -> Option<std::path::PathBuf> {
    std::env::var_os("SSL_CERT_FILE")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(SYSTEM_ROOTS.iter().map(std::path::PathBuf::from))
        .find(|path| path.is_file())
}

/// A website's answer. Redirects come back as they are.
pub struct WebResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    /// The body went on past the limit; `body` has only its start.
    pub truncated: bool,
}

/// GETs `url` from any website, like a browser would trust it. At most
/// `max_body` bytes of the body are read.
pub async fn get_web(
    url: &url::Url,
    headers: HeaderMap,
    max_body: usize,
) -> Result<WebResponse, HttpsError> {
    tokio::time::timeout(TIMEOUT, get_web_inner(url, headers, max_body))
        .await
        .map_err(|_| HttpsError::Timeout)?
}

async fn get_web_inner(
    url: &url::Url,
    headers: HeaderMap,
    max_body: usize,
) -> Result<WebResponse, HttpsError> {
    let host = url
        .host_str()
        .ok_or_else(|| HttpsError::Connect("no host".to_owned()))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let roots = system_roots()
        .ok_or_else(|| HttpsError::Connect("no certificate authorities".to_owned()))?;
    let mut builder = SslConnector::builder(SslMethod::tls()).map_err(connect_error)?;
    builder.set_ca_file(roots).map_err(connect_error)?;
    let config = builder.build().configure().map_err(connect_error)?;

    let tcp = tokio::net::TcpStream::connect((host, port))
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

    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let mut builder = http::Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(http::header::HOST, authority);
    if let Some(request_headers) = builder.headers_mut() {
        request_headers.extend(headers);
    }
    let request = builder
        .body(Full::new(Bytes::new()))
        .map_err(connect_error)?;
    let response = sender.send_request(request).await.map_err(connect_error)?;

    let status = response.status();
    let headers = response.headers().clone();
    let mut body = Vec::new();
    let mut truncated = false;
    let mut incoming = response.into_body();
    while let Some(frame) = incoming.frame().await {
        let Ok(data) = frame.map_err(connect_error)?.into_data() else {
            continue;
        };
        let room = max_body - body.len();
        if data.len() > room {
            body.extend_from_slice(&data[..room]);
            truncated = true;
            break;
        }
        body.extend_from_slice(&data);
    }
    Ok(WebResponse {
        status,
        headers,
        body,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_403s_count_only_from_signal() {
        let response = |status, signal: bool| Response {
            status,
            headers: if signal {
                HeaderMap::from_iter([(
                    http::header::HeaderName::from_static(SIGNAL_TIMESTAMP),
                    HeaderValue::from_static("1700000000000"),
                )])
            } else {
                HeaderMap::new()
            },
            body: Vec::new(),
        };
        assert!(matches!(
            checked(response(StatusCode::FORBIDDEN, false)),
            Err(HttpsError::NotFromSignal(_))
        ));
        assert_eq!(
            checked(response(StatusCode::FORBIDDEN, true)).unwrap().status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            checked(response(StatusCode::OK, false)).unwrap().status,
            StatusCode::OK
        );
        assert!(HttpsError::Timeout.no_answer());
        assert!(HttpsError::Connect(String::new()).no_answer());
        assert!(!HttpsError::Body(String::new()).no_answer());
        assert!(!HttpsError::Status(StatusCode::BAD_GATEWAY).no_answer());
    }

    #[tokio::test]
    async fn uploads_may_take_long_but_not_stand_still() {
        let moved = Notify::new();
        let stall = Duration::from_millis(60);
        let work = async {
            for _ in 0..10 {
                tokio::time::sleep(stall / 6).await;
                moved.notify_one();
            }
            Ok(())
        };
        while_moving(work, &moved, stall).await.unwrap();
        let stuck = std::future::pending::<Result<(), _>>();
        assert!(matches!(
            while_moving(stuck, &moved, stall).await,
            Err(HttpsError::Timeout)
        ));
    }

    #[tokio::test]
    async fn data_goes_whole_and_with_its_length() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let data: Bytes = (0..300_000).map(|index| (index % 251) as u8).collect();
        let (ours, mut theirs) = tokio::io::duplex(10_000);
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(ours)).await.unwrap();
        tokio::spawn(connection);
        let moved = Arc::new(Notify::new());
        let request = http::Request::put("/")
            .body(Outgoing {
                rest: data.clone(),
                moved: moved.clone(),
            })
            .unwrap();
        let server = tokio::spawn(async move {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(theirs.read_u8().await.unwrap());
            }
            let mut got = vec![0; data.len()];
            theirs.read_exact(&mut got).await.unwrap();
            theirs.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").await.unwrap();
            assert_eq!(got, data);
            String::from_utf8(head).unwrap()
        });
        let response = sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(server.await.unwrap().contains("content-length: 300000\r\n"));
        // It was told of the last piece at least.
        moved.notified().await;
    }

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
