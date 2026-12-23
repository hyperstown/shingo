//! Puts encrypted files on Signal's CDNs. An upload that breaks off goes
//! on from what the server has. CDN 2 takes Google's resumable uploads,
//! like `putEncryptedAttachment` in Signal-Desktop's
//! `ts/textsecure/WebAPI.preload.ts`, and CDN 3 the TUS protocol, like its
//! `ts/util/uploads/tusProtocol.node.ts`.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http::header::{LOCATION, RANGE};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use hyper::body::Bytes;
use libsignal_bridge_types::net::chat::AuthenticatedChatConnection;
use libsignal_net_chat::api::UploadForm;
use libsignal_net_chat::api::messages::AuthenticatedChatApi as _;

use crate::attachments::AttachmentError;
use crate::https::{self, HttpsError, Request, Response};

/// Before going on with an upload that broke off, the start of
/// Signal-Desktop's `FIBONACCI_TIMEOUTS`. It's given up when nothing got
/// through in as many tries.
const PAUSES: [u32; 3] = [1, 2, 3];
const SECOND: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_secs(1)
};

/// The answers are short.
const MAX_ANSWER: usize = 64 * 1024;

type Result<T> = std::result::Result<T, AttachmentError>;

/// Where an uploaded file ended up.
pub struct Uploaded {
    pub cdn: u32,
    pub key: String,
}

/// Uploads encrypted data to the CDN the server picks.
pub async fn upload(chat: &AuthenticatedChatConnection, data: Vec<u8>) -> Result<Uploaded> {
    let size = data.len() as u64;
    let form = chat
        .as_typed(|chat| chat.get_upload_form(size))
        .await
        .map_err(|error| failed(format!("{error:?}")))?;
    match form.cdn {
        3 => upload_tus(&form, data.into(), send).await?,
        _ => upload_resumable(&form, data.into(), send).await?,
    }
    Ok(Uploaded {
        cdn: form.cdn,
        key: form.key,
    })
}

/// Data goes once, as what broke off isn't sent whole again.
async fn send(request: Request<'_>) -> std::result::Result<Response, HttpsError> {
    if request.body.is_empty() {
        https::send(request).await
    } else {
        https::upload(request).await
    }
}

fn failed(reason: impl Into<String>) -> AttachmentError {
    AttachmentError::Upload(reason.into())
}

fn refused(form: &UploadForm, status: StatusCode) -> AttachmentError {
    failed(format!("CDN {}: {status}", form.cdn))
}

/// A path on one of Signal's CDNs. Uploads only ever go there, as those
/// are behind Signal's own CA.
struct Place {
    host: String,
    path: String,
}

impl Place {
    fn parse(url: &str) -> Result<Self> {
        let uri: http::Uri = url.parse().map_err(|_| failed("bad upload URL"))?;
        let host = uri.host().unwrap_or_default();
        if uri.scheme_str() != Some("https") || !host.ends_with(".signal.org") {
            return Err(failed(format!("unexpected upload host {host}")));
        }
        Ok(Self {
            host: host.to_owned(),
            path: uri
                .path_and_query()
                .map_or("/".to_owned(), |path| path.as_str().to_owned()),
        })
    }

    fn request<'a>(
        &self,
        method: Method,
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
        body: Bytes,
    ) -> Result<Request<'_>> {
        let headers = headers
            .into_iter()
            .map(|(name, value)| {
                Ok((
                    HeaderName::try_from(name).map_err(|_| failed("bad header"))?,
                    HeaderValue::try_from(value).map_err(|_| failed("bad header"))?,
                ))
            })
            .collect::<Result<HeaderMap>>()?;
        Ok(Request {
            method,
            headers,
            body,
            ..Request::get(&self.host, &self.path, MAX_ANSWER)
        })
    }
}

fn headers(form: &UploadForm) -> impl Iterator<Item = (&str, &str)> {
    form.headers.iter().map(|(name, value)| (name.as_str(), value.as_str()))
}

/// How far an upload got, and how often it broke off there.
#[derive(Default)]
struct Progress {
    offset: usize,
    tries: usize,
}

impl Progress {
    async fn pause(&mut self) -> Result<()> {
        let Some(&seconds) = PAUSES.get(self.tries) else {
            return Err(failed("broke off too often"));
        };
        self.tries += 1;
        tokio::time::sleep(SECOND * seconds).await;
        Ok(())
    }

    /// The server has this much of the data. Returns the rest.
    fn reached(&mut self, offset: usize, data: &Bytes) -> Result<Bytes> {
        if offset > data.len() {
            return Err(failed("the CDN has more than there is"));
        }
        if offset > self.offset {
            self.tries = 0;
        }
        log::info!("going on with an upload from {offset} of {}", data.len());
        self.offset = offset;
        Ok(data.slice(offset..))
    }
}

fn number(headers: &HeaderMap, name: &str, prefix: &str) -> Option<usize> {
    headers.get(name)?.to_str().ok()?.strip_prefix(prefix)?.parse().ok()
}

/// One request creates the upload with all of the data; after that broke
/// off, the server says how much it got and the rest follows.
async fn upload_tus(
    form: &UploadForm,
    data: Bytes,
    send: impl AsyncFn(Request<'_>) -> std::result::Result<Response, HttpsError>,
) -> Result<()> {
    const VERSION: (&str, &str) = ("tus-resumable", "1.0.0");
    const DATA: (&str, &str) = ("content-type", "application/offset+octet-stream");
    let uploads = Place::parse(&form.signed_upload_url)?;
    let file = Place {
        path: format!("{}/{}", uploads.path, form.key),
        host: uploads.host.clone(),
    };
    let size = data.len().to_string();
    let metadata = format!("filename {}", BASE64.encode(&form.key));
    let create = [
        VERSION,
        ("upload-length", &size),
        ("upload-metadata", &metadata),
        DATA,
    ];
    let create = uploads.request(Method::POST, headers(form).chain(create), data.clone())?;
    let mut sent = send(create).await;
    let mut progress = Progress::default();
    loop {
        match sent {
            Ok(response) if response.status.is_success() => return Ok(()),
            Ok(response) => return Err(refused(form, response.status)),
            Err(error) => log::warn!("an upload broke off: {error}"),
        }
        progress.pause().await?;
        let ask = file.request(Method::HEAD, headers(form).chain([VERSION]), Bytes::new())?;
        let has = send(ask).await?;
        if !has.status.is_success() {
            return Err(refused(form, has.status));
        }
        let offset = number(&has.headers, "upload-offset", "")
            .ok_or_else(|| failed("no upload offset"))?;
        let rest = progress.reached(offset, &data)?;
        if rest.is_empty() {
            return Ok(());
        }
        let offset = offset.to_string();
        let resume = [VERSION, ("upload-offset", &offset), DATA];
        sent = send(file.request(Method::PATCH, headers(form).chain(resume), rest)?).await;
    }
}

/// One request says where the data goes; after sending it there broke off,
/// the server says how much it got and the rest follows.
async fn upload_resumable(
    form: &UploadForm,
    data: Bytes,
    send: impl AsyncFn(Request<'_>) -> std::result::Result<Response, HttpsError>,
) -> Result<()> {
    const RANGE_OF: &str = "content-range";
    let size = data.len();
    let uploads = Place::parse(&form.signed_upload_url)?;
    let created = send(uploads.request(Method::POST, headers(form), Bytes::new())?).await?;
    if !created.status.is_success() {
        return Err(refused(form, created.status));
    }
    let file = created
        .headers
        .get(LOCATION)
        .and_then(|location| location.to_str().ok())
        .ok_or_else(|| failed("no upload location"))
        .and_then(Place::parse)?;
    let mut progress = Progress::default();
    let mut rest = data.clone();
    loop {
        let range = format!("bytes {}-{}/{size}", progress.offset, size.saturating_sub(1));
        match send(file.request(Method::PUT, [(RANGE_OF, range.as_str())], rest)?).await {
            Ok(response) if response.status.is_success() => return Ok(()),
            // 308 for one: it doesn't have all of it yet.
            Ok(response) => log::warn!("an upload isn't complete: {}", response.status),
            Err(error) => log::warn!("an upload broke off: {error}"),
        }
        progress.pause().await?;
        let range = format!("bytes */{size}");
        let ask = file.request(Method::PUT, [(RANGE_OF, range.as_str())], Bytes::new())?;
        let has = send(ask).await?;
        if has.status.is_success() {
            return Ok(());
        }
        if has.status != StatusCode::PERMANENT_REDIRECT {
            return Err(refused(form, has.status));
        }
        // It names the last byte it has, or none.
        let offset = number(&has.headers, RANGE.as_str(), "bytes=0-").map_or(0, |last| last + 1);
        rest = progress.reached(offset, &data)?;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const LOCATION_URL: &str = "https://cdn2.signal.org/upload/here?id=1";

    /// A CDN whose connections break off after so much of the data.
    #[derive(Default)]
    struct Cdn {
        breaks: Mutex<Vec<usize>>,
        got: Mutex<Vec<u8>>,
        requests: Mutex<Vec<String>>,
        refuses: bool,
    }

    impl Cdn {
        fn breaking(breaks: &[usize]) -> Self {
            Self {
                breaks: Mutex::new(breaks.iter().rev().copied().collect()),
                ..Default::default()
            }
        }

        /// Takes data, or what comes before the connection breaks.
        fn take(&self, data: &[u8]) -> bool {
            let limit = self.breaks.lock().unwrap().pop();
            let data = &data[..limit.unwrap_or(data.len())];
            self.got.lock().unwrap().extend_from_slice(data);
            limit.is_none()
        }

        fn answer(&self, request: Request<'_>) -> std::result::Result<Response, HttpsError> {
            let header = |name: &str| {
                request
                    .headers
                    .get(name)
                    .map(|value| value.to_str().unwrap().to_owned())
                    .unwrap_or_default()
            };
            let answer = |status, headers: &[(&str, &str)]| {
                let headers = headers.iter().map(|&(name, value)| {
                    (HeaderName::try_from(name).unwrap(), HeaderValue::from_str(value).unwrap())
                });
                Ok(Response {
                    status,
                    headers: headers.collect(),
                    body: Vec::new(),
                })
            };
            let offset = self.got.lock().unwrap().len();
            let range = header("content-range");
            self.requests.lock().unwrap().push(format!(
                "{} {}{}{range}",
                request.method,
                request.path,
                header("upload-offset"),
            ));
            if self.refuses {
                return answer(StatusCode::BAD_REQUEST, &[]);
            }
            let done = |whole| match whole {
                true => answer(StatusCode::OK, &[]),
                false => Err(HttpsError::Timeout),
            };
            match (request.method.as_str(), request.path) {
                ("POST", "/upload/files") => {
                    assert_eq!(header("authorization"), "us");
                    assert_eq!(header("upload-length"), "1000");
                    assert_eq!(header("upload-metadata"), "filename a2V5");
                    done(self.take(&request.body))
                }
                ("HEAD", "/upload/files/key") => {
                    assert_eq!(header("authorization"), "us");
                    answer(StatusCode::OK, &[("upload-offset", &offset.to_string())])
                }
                ("PATCH", "/upload/files/key") => {
                    assert_eq!(header("upload-offset"), offset.to_string());
                    done(self.take(&request.body))
                }
                ("POST", "/upload/new") => {
                    assert_eq!(header("authorization"), "us");
                    answer(StatusCode::CREATED, &[("location", LOCATION_URL)])
                }
                ("PUT", "/upload/here?id=1") if range == "bytes */1000" => match offset {
                    1000 => answer(StatusCode::OK, &[]),
                    0 => answer(StatusCode::PERMANENT_REDIRECT, &[]),
                    _ => {
                        let has = format!("bytes=0-{}", offset - 1);
                        answer(StatusCode::PERMANENT_REDIRECT, &[("range", &has)])
                    }
                },
                ("PUT", "/upload/here?id=1") => {
                    assert_eq!(range, format!("bytes {offset}-999/1000"));
                    match self.take(&request.body) {
                        true => answer(StatusCode::OK, &[]),
                        false => answer(StatusCode::PERMANENT_REDIRECT, &[]),
                    }
                }
                other => panic!("{other:?}"),
            }
        }

        async fn upload(&self, cdn: u32, data: &Bytes) -> Result<()> {
            let path = if cdn == 3 { "files" } else { "new" };
            let form = UploadForm {
                cdn,
                key: "key".into(),
                headers: vec![("authorization".into(), "us".into())],
                signed_upload_url: format!("https://cdn{cdn}.signal.org/upload/{path}"),
            };
            let send = async |request: Request<'_>| self.answer(request);
            match cdn {
                3 => upload_tus(&form, data.clone(), send).await,
                _ => upload_resumable(&form, data.clone(), send).await,
            }
        }
    }

    fn data() -> Bytes {
        (0..1000).map(|index| (index % 251) as u8).collect()
    }

    #[tokio::test]
    async fn uploads_go_on_where_they_broke_off() {
        let data = data();
        for cdn in [2, 3] {
            // At once, in pieces, and with only the answer lost.
            for breaks in [&[][..], &[0, 100, 0, 0, 50], &[1000]] {
                let server = Cdn::breaking(breaks);
                server.upload(cdn, &data).await.unwrap();
                assert_eq!(*server.got.lock().unwrap(), data, "CDN {cdn}, {breaks:?}");
            }
        }
        let server = Cdn::breaking(&[100]);
        server.upload(3, &data).await.unwrap();
        assert_eq!(
            *server.requests.lock().unwrap(),
            ["POST /upload/files", "HEAD /upload/files/key", "PATCH /upload/files/key100"]
        );
    }

    #[tokio::test]
    async fn uploads_that_get_nowhere_are_given_up() {
        for cdn in [2, 3] {
            let server = Cdn::breaking(&[100, 0, 0, 0, 0]);
            server.upload(cdn, &data()).await.unwrap_err();
            assert_eq!(server.got.lock().unwrap().len(), 100);

            let server = Cdn {
                refuses: true,
                ..Default::default()
            };
            server.upload(cdn, &data()).await.unwrap_err();
            assert_eq!(server.requests.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn uploads_go_only_to_signal() {
        let place = Place::parse(LOCATION_URL).unwrap();
        assert_eq!((&*place.host, &*place.path), ("cdn2.signal.org", "/upload/here?id=1"));
        for url in ["http://cdn2.signal.org/", "https://signal.org.example/", "nonsense"] {
            assert!(Place::parse(url).is_err(), "{url}");
        }
    }
}
