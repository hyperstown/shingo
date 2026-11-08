//! Link previews, like Signal-Desktop's: which links get one
//! (`ts/types/LinkPreview.std.ts`), the preview a message comes with, and
//! fetching one from the website for a message we write
//! (`ts/linkPreviews/linkPreviewFetch.preload.ts`).

use std::collections::HashSet;

use http::{HeaderMap, HeaderValue};
use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;
use url::Url;

use crate::https;
use crate::messages::{Attachment, AttachmentKind, AttachmentState, NewAttachment, now_millis};
use crate::proto;
use crate::store::{Result, Store};

/// A message's link preview as we store it.
#[derive(Clone, Default)]
pub struct NewLinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub date: Option<u64>,
    pub image: Option<NewAttachment>,
}

/// A message's link preview as the UI shows it.
#[derive(Clone, Debug, Serialize)]
pub struct LinkPreview {
    pub url: String,
    pub domain: String,
    pub title: String,
    pub description: String,
    pub date: Option<u64>,
    pub image: Option<Attachment>,
}

/// What a website says about a link, for the preview over the composer.
#[derive(Clone, Debug, Serialize)]
pub struct Fetched {
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub date: Option<u64>,
    /// The picture as the website has it, under tmp/; the UI makes it
    /// ready to send.
    pub image: Option<String>,
    pub image_content_type: Option<String>,
}

const EXCLUDED_DOMAINS: [&str; 9] = [
    "debuglogs.org",
    "example",
    "example.com",
    "example.net",
    "example.org",
    "invalid",
    "localhost",
    "onion",
    "test",
];

const MAX_HREF_LENGTH: usize = 4096;

/// Whether a link may have a preview: https, not a reserved or local
/// domain, nothing hidden in it. Mirrors `shouldPreviewHref`.
pub fn should_preview(href: &str) -> bool {
    let Ok(url) = Url::parse(href) else {
        return false;
    };
    url.scheme() == "https" && !is_domain_excluded(&url) && !is_link_sneaky(href)
}

fn is_domain_excluded(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    EXCLUDED_DOMAINS.iter().any(|excluded| {
        host == *excluded
            || host
                .strip_suffix(excluded)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// Mirrors `isLinkSneaky`; its "maybe" counts as sneaky too, as
/// `shouldPreviewHref` takes only a clear no.
fn is_link_sneaky(href: &str) -> bool {
    if href.encode_utf16().count() > MAX_HREF_LENGTH {
        return true;
    }
    if href.chars().any(|c| ('\u{2500}'..='\u{25FF}').contains(&c)) {
        return true;
    }
    let Ok(url) = Url::parse(href) else {
        return true;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return true;
    }
    let Some(host) = url.host_str().filter(|host| !host.is_empty()) else {
        return true;
    };
    if host.len() > 2048 || host.contains('%') {
        return true;
    }
    if host.split('.').count() < 2 || host.split('.').any(str::is_empty) {
        return true;
    }
    // Hostnames come in punycode; mixing scripts is how lookalikes work.
    let (unicode, _) = idna::domain_to_unicode(host);
    let printable = |c: char| ('\u{20}'..='\u{7f}').contains(&c);
    let letters = unicode.chars().filter(|c| *c != '.');
    let ascii = letters.clone().any(printable);
    let other = letters.clone().any(|c| !printable(c));
    if ascii && other {
        return true;
    }
    // The path and hash as written, from the first slash after the host
    // starts (`href.indexOf('/', protocol.length + 4)`).
    let from = url.scheme().len() + 1 + 4;
    let mut units = 0;
    let mut start = None;
    for (index, c) in href.char_indices() {
        if units >= from && c == '/' {
            start = Some(index);
            break;
        }
        units += c.len_utf16();
    }
    let rest = start.map_or("", |start| &href[start..]);
    !rest.chars().all(is_uri_character)
}

/// RFC 3986's characters, as Signal-Desktop's `VALID_URI_CHARACTERS`.
fn is_uri_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || "%:/?#[]@!$&'()*+,;=-._~".contains(c)
}

/// Signal's own links, whose previews come from Signal rather than a
/// website: Signal-Desktop's isCallLink, isGroupLink and isStickerPack,
/// after the routes in `ts/util/signalRoutes.std.ts`.
pub enum SignalLink {
    Call,
    Group { master_key: Vec<u8>, password: Vec<u8> },
    StickerPack { id: String, key: Vec<u8> },
    /// One of them that doesn't parse, which has no preview.
    Broken,
}

pub fn signal_link(href: &str) -> Option<SignalLink> {
    let url = Url::parse(href).ok()?;
    let fragment = url.fragment().filter(|fragment| !fragment.is_empty());
    if url.scheme() != "https" || fragment.is_none() {
        return None;
    }
    let fragment = fragment.unwrap_or_default();
    match (url.host_str()?, url.path()) {
        ("signal.link", "/call" | "/call/") => Some(SignalLink::Call),
        ("signal.group", "/") if !fragment.contains('/') => {
            Some(group_invite(fragment).unwrap_or(SignalLink::Broken))
        }
        ("signal.art", "/addstickers" | "/addstickers/") => {
            Some(sticker_pack_link(fragment).unwrap_or(SignalLink::Broken))
        }
        _ => None,
    }
}

/// The group master key and password in an invite link, like
/// Signal-Desktop's `parseGroupLink`.
fn group_invite(code: &str) -> Option<SignalLink> {
    use base64::Engine as _;
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    use prost::Message as _;

    let engine = GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(code).ok()?;
    let link = proto::GroupInviteLink::decode(bytes.as_slice()).ok()?;
    let Some(proto::group_invite_link::Contents::ContentsV1(contents)) = link.contents else {
        return None;
    };
    (contents.group_master_key.len() == 32 && !contents.invite_link_password.is_empty()).then(
        || SignalLink::Group {
            master_key: contents.group_master_key,
            password: contents.invite_link_password,
        },
    )
}

/// A sticker pack's id and key, from `#pack_id=...&pack_key=...`, like
/// Signal-Desktop's `Stickers.getDataFromLink`.
fn sticker_pack_link(params: &str) -> Option<SignalLink> {
    let mut id = None;
    let mut key = None;
    for (name, value) in url::form_urlencoded::parse(params.as_bytes()) {
        match name.as_ref() {
            "pack_id" if id.is_none() => id = Some(value.into_owned()),
            "pack_key" if key.is_none() => key = Some(value.into_owned()),
            _ => {}
        }
    }
    let id = id.filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let key = hex::decode(key?).ok().filter(|key| key.len() == 32)?;
    Some(SignalLink::StickerPack { id, key })
}

/// Dates from the future are made up; mirrors `isLinkPreviewDateValid`.
fn date_valid(date: u64) -> bool {
    const ONE_DAY: u64 = 24 * 60 * 60 * 1000;
    date != 0 && date < now_millis() + ONE_DAY
}

fn clean(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A preview's picture is downloaded with the message, whatever kind of
/// image it is.
pub(crate) fn preview_image(mut image: NewAttachment) -> Option<NewAttachment> {
    const MAX_SIZE: u64 = 20 * 1024 * 1024;
    if !image.content_type.to_ascii_lowercase().starts_with("image/") {
        return None;
    }
    image.kind = AttachmentKind::Image;
    if image.state == AttachmentState::Pending && image.size <= MAX_SIZE {
        image.state = AttachmentState::Queued;
    }
    Some(image)
}

/// The first preview of a link that's in the body; other clients' word
/// isn't taken for links that aren't there. Mirrors `isValidLinkPreview`.
pub(crate) fn received(
    body: &str,
    previews: impl IntoIterator<Item = (String, NewLinkPreview)>,
) -> Option<NewLinkPreview> {
    previews.into_iter().find_map(|(url, mut preview)| {
        if url.is_empty() || !should_preview(&url) || !body.contains(&url) {
            return None;
        }
        preview.url = url;
        preview.title = clean(preview.title.as_deref());
        preview.description = clean(preview.description.as_deref());
        preview.date = preview.date.filter(|date| date_valid(*date));
        preview.image = preview.image.and_then(preview_image);
        Some(preview)
    })
}

/// A data message's link preview.
pub(crate) fn of_message(
    message: &proto::DataMessage,
    image: impl Fn(&proto::AttachmentPointer) -> NewAttachment,
) -> Option<NewLinkPreview> {
    received(
        message.body.as_deref().unwrap_or_default(),
        message.preview.iter().map(|preview| {
            (
                preview.url.clone().unwrap_or_default(),
                NewLinkPreview {
                    url: String::new(),
                    title: preview.title.clone(),
                    description: preview.description.clone(),
                    date: preview.date,
                    image: preview.image.as_ref().map(&image),
                },
            )
        }),
    )
}

/// Stores the preview of message `message_id`; its picture is an
/// attachment out of the message's list (position -1).
pub(crate) fn insert(
    connection: &rusqlite::Connection,
    message_id: i64,
    preview: &NewLinkPreview,
) -> Result<()> {
    connection.execute(
        "INSERT OR REPLACE INTO link_previews (message_id, url, title, description, date)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            message_id,
            preview.url,
            preview.title,
            preview.description,
            preview.date.map(|date| date as i64),
        ],
    )?;
    if let Some(image) = &preview.image {
        crate::messages::insert_attachment_row(connection, message_id, -1, image)?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn link_preview_of(
        &self,
        connection: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Option<LinkPreview>> {
        let row = connection
            .query_row(
                "SELECT url, title, description, date FROM link_previews WHERE message_id = ?1",
                [message_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((url, title, description, date)) = row else {
            return Ok(None);
        };
        let image = connection
            .query_row(
                &format!(
                    "SELECT {} FROM attachments a WHERE a.message_id = ?1 AND a.position = -1",
                    crate::messages::ATTACHMENT_COLUMNS
                ),
                [message_id],
                |row| self.attachment_from_row(row, 0),
            )
            .optional()?;
        let domain = Url::parse(&url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_owned))
            .unwrap_or_default();
        Ok(Some(LinkPreview {
            url,
            domain,
            title: title.unwrap_or_default(),
            description: description.unwrap_or_default(),
            date: date.map(|date| date as u64),
            image,
        }))
    }

    /// Message `message_id`'s preview as it was sent, to send it again:
    /// in an edit or a forward.
    pub fn link_preview_to_send(&self, message_id: i64) -> Result<Option<NewLinkPreview>> {
        let connection = self.connection();
        let row = connection
            .query_row(
                "SELECT url, title, description, date FROM link_previews WHERE message_id = ?1",
                [message_id],
                |row| {
                    Ok(NewLinkPreview {
                        url: row.get(0)?,
                        title: row.get(1)?,
                        description: row.get(2)?,
                        date: row.get::<_, Option<i64>>(3)?.map(|date| date as u64),
                        image: None,
                    })
                },
            )
            .optional()?;
        let Some(mut preview) = row else {
            return Ok(None);
        };
        preview.image = connection
            .query_row(
                "SELECT kind, content_type, file_name, size, width, height, blur_hash,
                    pointer, file
                 FROM attachments WHERE message_id = ?1 AND position = -1",
                [message_id],
                |row| {
                    let file: Option<String> = row.get(8)?;
                    Ok(NewAttachment {
                        kind: AttachmentKind::from_column(row.get(0)?),
                        content_type: row.get(1)?,
                        file_name: row.get(2)?,
                        size: row.get::<_, i64>(3)? as u64,
                        width: row.get(4)?,
                        height: row.get(5)?,
                        blur_hash: row.get(6)?,
                        pointer: row.get(7)?,
                        plaintext_hash: None,
                        state: if file.is_some() {
                            AttachmentState::Ready
                        } else {
                            AttachmentState::Pending
                        },
                        file,
                        waveform: None,
                        duration: None,
                    })
                },
            )
            .optional()?;
        Ok(Some(preview))
    }

    /// Puts `preview` in place of message `message_id`'s, as an edit
    /// brings it. A picture that stays the same is kept.
    pub fn replace_link_preview(
        &self,
        message_id: i64,
        preview: Option<&NewLinkPreview>,
    ) -> Result<()> {
        let old = self.link_preview_to_send(message_id)?;
        let old_pointer = old
            .as_ref()
            .and_then(|old| old.image.as_ref())
            .and_then(|image| image.pointer.clone());
        let new_pointer = preview
            .and_then(|preview| preview.image.as_ref())
            .and_then(|image| image.pointer.clone());
        let keep_image = old_pointer.is_some() && old_pointer == new_pointer;
        let mut removed = None;
        {
            let connection = self.connection();
            connection.execute("DELETE FROM link_previews WHERE message_id = ?1", [message_id])?;
            if !keep_image {
                removed = connection
                    .query_row(
                        "SELECT file FROM attachments WHERE message_id = ?1 AND position = -1",
                        [message_id],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten();
                connection.execute(
                    "DELETE FROM attachments WHERE message_id = ?1 AND position = -1",
                    [message_id],
                )?;
            }
            if let Some(preview) = preview {
                let mut preview = preview.clone();
                if keep_image {
                    preview.image = None;
                }
                insert(&connection, message_id, &preview)?;
            }
        }
        if let Some(file) = removed {
            self.remove_file(&file);
        }
        Ok(())
    }
}

/// The proto of a preview we send, with its picture's pointer.
pub(crate) fn to_proto(
    preview: &NewLinkPreview,
    image: Option<proto::AttachmentPointer>,
) -> proto::Preview {
    proto::Preview {
        url: Some(preview.url.clone()),
        title: preview.title.clone(),
        image,
        description: preview.description.clone(),
        date: preview.date,
    }
}

// Fetching, like linkPreviewFetch.preload.ts.

const USER_AGENT: &str = "WhatsApp/2";
const MAX_REQUEST_COUNT_WITH_REDIRECTS: usize = 20;
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];
const MAX_CONTENT_TYPE_LENGTH_TO_PARSE: usize = 100;
const MAX_HTML_BYTES_TO_LOAD: usize = 1000 * 1024;
const MAX_IMAGE_BYTES_TO_LOAD: usize = 1024 * 1024;
const MIN_HTML_CONTENT_LENGTH: u64 = 8;
const MIN_IMAGE_CONTENT_LENGTH: u64 = 8;
const VALID_IMAGE_MIME_TYPES: [&str; 5] = [
    "image/gif",
    "image/x-icon",
    "image/jpeg",
    "image/png",
    "image/webp",
];

/// A picture a website gave, as it is.
pub struct FetchedImage {
    pub data: Vec<u8>,
    pub content_type: String,
}

/// What a link's page says about it, `None` if it has no preview: no
/// page, not HTML, no title. Mirrors `getPreview` in Signal-Desktop's
/// `ts/services/LinkPreview.preload.ts`.
pub async fn fetch(href: &str) -> Option<(Fetched, Option<FetchedImage>)> {
    let url = Url::parse(href).ok()?;
    if !should_preview(href) || signal_link(href).is_some() {
        return None;
    }
    let metadata = fetch_metadata(url).await?;
    let image = match metadata.image {
        Some(Image::Fetched(image)) => Some(image),
        Some(Image::Link(image_url)) if should_preview(image_url.as_str()) => {
            fetch_image(image_url).await
        }
        Some(Image::Link(_)) => {
            log::warn!("link preview: refusing to fetch the image of its page");
            None
        }
        None => None,
    };
    let fetched = Fetched {
        url: href.to_owned(),
        title: metadata.title,
        description: metadata.description,
        date: metadata.date,
        image: None,
        image_content_type: image.as_ref().map(|image| image.content_type.clone()),
    };
    Some((fetched, image))
}

/// A sticker pack's title, author and cover, from Signal's CDN; mirrors
/// `getStickerPackPreview`.
pub async fn sticker_pack(
    href: &str,
    id: &str,
    key: &[u8],
) -> Option<(Fetched, Option<FetchedImage>)> {
    use prost::Message as _;

    // The server keeps stickers under 300 KB.
    const MAX_SIZE: usize = 1024 * 1024;
    let [aes_key, mac_key, _] = crate::crypto::derive_secrets(key, &[0; 32], b"Sticker Pack");
    let keys = [aes_key, mac_key].concat();
    let download = async |path: String| -> Option<Vec<u8>> {
        let encrypted = https::download(https::CDN0_HOST, &path, MAX_SIZE)
            .await
            .inspect_err(|error| log::warn!("can't get a sticker pack: {error}"))
            .ok()?;
        crate::attachments::decrypt_v1(&keys, &encrypted).ok()
    };
    let manifest = download(format!("/stickers/{id}/manifest.proto")).await?;
    let pack = proto::StickerPack::decode(manifest.as_slice()).ok()?;
    let cover = pack.cover.as_ref().or(pack.stickers.first())?;
    let image = download(format!("/stickers/{id}/full/{}", cover.id()))
        .await
        .map(|data| FetchedImage {
            content_type: sniff_image(&data).to_owned(),
            data,
        });
    let fetched = Fetched {
        url: href.to_owned(),
        title: pack.title().to_owned(),
        description: Some(format!("Sticker Pack by {}", pack.author())),
        date: None,
        image: None,
        image_content_type: image.as_ref().map(|image| image.content_type.clone()),
    };
    Some((fetched, image))
}

/// Stickers are WebP, unless their bytes say otherwise, as Signal-Desktop
/// sniffs them.
fn sniff_image(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"GIF8") {
        "image/gif"
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else {
        "image/webp"
    }
}

enum Image {
    Link(Url),
    Fetched(FetchedImage),
}

struct Metadata {
    title: String,
    description: Option<String>,
    date: Option<u64>,
    image: Option<Image>,
}

fn header(name: &'static str, value: &'static str) -> (http::HeaderName, HeaderValue) {
    (
        http::HeaderName::from_static(name),
        HeaderValue::from_static(value),
    )
}

/// Follows up to 20 redirects, each to a link that may have a preview.
async fn fetch_with_redirects(
    href: Url,
    headers: &HeaderMap,
    max_body: usize,
) -> Option<(Url, https::WebResponse)> {
    let mut seen = HashSet::new();
    let mut next = href;
    for _ in 0..MAX_REQUEST_COUNT_WITH_REDIRECTS {
        if !seen.insert(next.as_str().to_owned()) {
            log::warn!("link preview: found a redirect loop");
            return None;
        }
        let response = match https::get_web(&next, headers.clone(), max_body).await {
            Ok(response) => response,
            Err(error) => {
                log::warn!("link preview: request failed: {error}");
                return None;
            }
        };
        if !REDIRECT_STATUSES.contains(&response.status.as_u16()) {
            return Some((next, response));
        }
        let location = response
            .headers
            .get(http::header::LOCATION)
            .and_then(|location| location.to_str().ok())?;
        let mut target = next.join(location).ok()?;
        target.set_fragment(None);
        if !should_preview(target.as_str()) {
            log::warn!("link preview: redirected to a link without previews");
            return None;
        }
        next = target;
    }
    log::warn!("link preview: too many redirects");
    None
}

/// The MIME type and charset of a Content-Type header.
fn parse_content_type(value: Option<&HeaderValue>) -> (Option<String>, Option<String>) {
    let Some(value) = value
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= MAX_CONTENT_TYPE_LENGTH_TO_PARSE)
    else {
        return (None, None);
    };
    let lower = value.to_ascii_lowercase();
    let mut parts = lower.split(';').map(str::trim).filter(|part| !part.is_empty());
    let Some(kind) = parts.next() else {
        return (None, None);
    };
    let charset = parts.find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name.trim() == "charset")
            .then(|| value.trim().trim_matches('"').to_owned())
            .filter(|charset| !charset.is_empty())
    });
    (Some(kind.to_owned()), charset)
}

fn content_length(headers: &HeaderMap) -> u64 {
    headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .filter(|value| (1..=10).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|value| value.parse().ok())
        .unwrap_or(u64::MAX)
}

fn inline_disposition(headers: &HeaderMap) -> bool {
    headers
        .get(http::header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|value| value.split(';').next() == Some("inline"))
}

async fn fetch_metadata(href: Url) -> Option<Metadata> {
    let headers = HeaderMap::from_iter([
        header("accept", "text/html,application/xhtml+xml"),
        header("user-agent", USER_AGENT),
    ]);
    let max = MAX_HTML_BYTES_TO_LOAD.max(MAX_IMAGE_BYTES_TO_LOAD);
    let (url, response) = fetch_with_redirects(href, &headers, max).await?;
    if !response.status.is_success() {
        log::warn!("link preview: got a {} status code", response.status);
        return None;
    }
    if !inline_disposition(&response.headers) {
        return None;
    }
    if content_length(&response.headers) < MIN_HTML_CONTENT_LENGTH {
        return None;
    }
    let (kind, charset) = parse_content_type(response.headers.get(http::header::CONTENT_TYPE));
    if kind.as_deref() != Some("text/html") {
        // A link to a picture is its own preview, titled by its file name.
        let image = image_response(response)?;
        let title = url
            .path()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        return Some(Metadata {
            title,
            description: None,
            date: None,
            image: Some(Image::Fetched(image)),
        });
    }
    let html = &response.body[..response.body.len().min(MAX_HTML_BYTES_TO_LOAD)];
    let document = html::Document::decode(html, charset.as_deref());
    metadata(&document, &url)
}

async fn fetch_image(href: Url) -> Option<FetchedImage> {
    let headers = HeaderMap::from_iter([header("user-agent", USER_AGENT)]);
    let (_, response) = fetch_with_redirects(href, &headers, MAX_IMAGE_BYTES_TO_LOAD).await?;
    if !response.status.is_success() {
        log::warn!("link preview: image got a {} status code", response.status);
        return None;
    }
    image_response(response)
}

fn image_response(response: https::WebResponse) -> Option<FetchedImage> {
    if response.truncated {
        return None;
    }
    if content_length(&response.headers) < MIN_IMAGE_CONTENT_LENGTH {
        return None;
    }
    let (kind, _) = parse_content_type(response.headers.get(http::header::CONTENT_TYPE));
    let kind = kind.filter(|kind| VALID_IMAGE_MIME_TYPES.contains(&kind.as_str()))?;
    Some(FetchedImage {
        data: response.body,
        content_type: kind,
    })
}

/// Mirrors `parseMetadata`.
fn metadata(document: &html::Document, url: &Url) -> Option<Metadata> {
    let title = document
        .open_graph(&["og:title"])
        .or_else(|| document.title.clone().filter(|title| !title.is_empty()))?;
    let description = document
        .open_graph(&["og:description"])
        .or_else(|| document.meta_name("description"));
    let raw_image = document
        .open_graph(&["og:image", "og:image:url"])
        .or_else(|| {
            document.link_href(&[
                "apple-touch-icon",
                "apple-touch-icon-precomposed",
                "shortcut icon",
                "icon",
            ])
        });
    let image = raw_image.and_then(|raw| {
        let mut image = url.join(&raw).ok()?;
        image.set_fragment(None);
        Some(Image::Link(image))
    });
    let date = document
        .open_graph(&[
            "og:modified_time",
            "article:modified_time",
            "og:published_time",
            "article:published_time",
        ])
        .and_then(|raw| parse_date(&raw));
    Some(Metadata {
        title,
        description,
        date,
        image,
    })
}

/// Milliseconds of the dates pages use, if between 1970 and 3000.
fn parse_date(raw: &str) -> Option<u64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime};
    const MAX_DATE: i64 = 32_503_680_000_000; // 3000-01-01
    let raw = raw.trim();
    let millis = DateTime::parse_from_rfc3339(raw)
        .or_else(|_| DateTime::parse_from_rfc2822(raw))
        .map(|date| date.timestamp_millis())
        .ok()
        .or_else(|| {
            ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S"]
                .iter()
                .find_map(|format| NaiveDateTime::parse_from_str(raw, format).ok())
                .map(|date| date.and_utc().timestamp_millis())
        })
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| date.and_utc().timestamp_millis())
        })?;
    (millis > 0 && millis < MAX_DATE).then_some(millis as u64)
}

/// Just enough of HTML for previews: the `<meta>`, `<link>` and first
/// `<title>` tags, wherever they are, skipping scripts and comments.
mod html {
    pub struct Document {
        metas: Vec<Vec<(String, String)>>,
        links: Vec<Vec<(String, String)>>,
        pub title: Option<String>,
    }

    impl Document {
        /// Reads the page in its charset: from a byte order mark, the
        /// Content-Type header, or the page's own `<meta>`; UTF-8 when
        /// none says. Mirrors `parseHtmlBytes`.
        pub fn decode(bytes: &[u8], http_charset: Option<&str>) -> Self {
            if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
                return Self::parse(&String::from_utf8_lossy(rest));
            }
            if let Some(charset) = http_charset {
                return Self::parse(&decode_with(bytes, charset));
            }
            let guess = Self::parse(&String::from_utf8_lossy(bytes));
            let declared = guess
                .metas
                .iter()
                .find(|attributes| {
                    get(attributes, "http-equiv")
                        .is_some_and(|value| value.eq_ignore_ascii_case("content-type"))
                })
                .and_then(|attributes| get(attributes, "content"))
                .and_then(|content| {
                    let value = http::HeaderValue::from_str(content).ok()?;
                    super::parse_content_type(Some(&value)).1
                })
                .or_else(|| {
                    guess
                        .metas
                        .iter()
                        .find_map(|attributes| get(attributes, "charset"))
                        .map(str::to_owned)
                });
            match declared {
                Some(charset) if !is_utf8(&charset) => Self::parse(&decode_with(bytes, &charset)),
                _ => guess,
            }
        }

        fn parse(html: &str) -> Self {
            let lower = html.to_ascii_lowercase();
            let mut result = Self {
                metas: Vec::new(),
                links: Vec::new(),
                title: None,
            };
            let mut at = 0;
            while let Some(found) = html[at..].find('<') {
                let start = at + found;
                let rest = &html[start..];
                if rest.starts_with("<!--") {
                    at = rest[4..].find("-->").map_or(html.len(), |end| start + 4 + end + 3);
                    continue;
                }
                let name_length = rest[1..]
                    .find(|c: char| !c.is_ascii_alphanumeric())
                    .unwrap_or(rest.len() - 1);
                let name = lower[start + 1..start + 1 + name_length].to_owned();
                let (attributes, end) = attributes(&html[start + 1 + name_length..]);
                at = start + 1 + name_length + end;
                match name.as_str() {
                    "meta" => result.metas.push(attributes),
                    "link" => result.links.push(attributes),
                    "title" | "script" | "style" | "textarea" | "template" => {
                        let close = format!("</{name}");
                        let content_end = lower[at..].find(&close).map_or(html.len(), |end| at + end);
                        if name == "title" && result.title.is_none() {
                            result.title = Some(collapse(&decode_entities(&html[at..content_end])));
                        }
                        at = content_end;
                    }
                    _ => {}
                }
            }
            result
        }

        /// The first non-empty `<meta property>` content among
        /// `properties`, like `getOpenGraphContent`.
        pub fn open_graph(&self, properties: &[&str]) -> Option<String> {
            properties.iter().find_map(|property| {
                self.metas
                    .iter()
                    .find(|attributes| get(attributes, "property") == Some(*property))
                    .and_then(|attributes| get(attributes, "content"))
                    .map(str::trim)
                    .filter(|content| !content.is_empty())
                    .map(str::to_owned)
            })
        }

        pub fn meta_name(&self, name: &str) -> Option<String> {
            self.metas
                .iter()
                .find(|attributes| get(attributes, "name") == Some(name))
                .and_then(|attributes| get(attributes, "content"))
                .map(str::trim)
                .filter(|content| !content.is_empty())
                .map(str::to_owned)
        }

        /// Like `getLinkHrefAttribute`; `rel` is matched ignoring case.
        pub fn link_href(&self, rels: &[&str]) -> Option<String> {
            rels.iter().find_map(|rel| {
                self.links
                    .iter()
                    .find(|attributes| {
                        get(attributes, "rel").is_some_and(|value| value.eq_ignore_ascii_case(rel))
                    })
                    .and_then(|attributes| get(attributes, "href"))
                    .map(str::trim)
                    .filter(|href| !href.is_empty())
                    .map(str::to_owned)
            })
        }
    }

    fn get<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
        attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// A tag's attributes, from after its name, and how far its `>` is.
    fn attributes(tag: &str) -> (Vec<(String, String)>, usize) {
        let mut result = Vec::new();
        let mut chars = tag.char_indices().peekable();
        loop {
            while chars
                .next_if(|(_, c)| c.is_ascii_whitespace() || *c == '/')
                .is_some()
            {}
            let Some(&(start, c)) = chars.peek() else {
                return (result, tag.len());
            };
            if c == '>' {
                return (result, start + 1);
            }
            let mut name_end = start;
            while let Some((index, c)) =
                chars.next_if(|(_, c)| !c.is_ascii_whitespace() && !"=>/".contains(*c))
            {
                name_end = index + c.len_utf8();
            }
            let name = tag[start..name_end].to_ascii_lowercase();
            while chars.next_if(|(_, c)| c.is_ascii_whitespace()).is_some() {}
            let mut value = String::new();
            if chars.next_if(|(_, c)| *c == '=').is_some() {
                while chars.next_if(|(_, c)| c.is_ascii_whitespace()).is_some() {}
                match chars.peek().copied() {
                    Some((index, quote @ ('"' | '\''))) => {
                        chars.next();
                        let begin = index + 1;
                        let mut end = tag.len();
                        for (index, c) in chars.by_ref() {
                            if c == quote {
                                end = index;
                                break;
                            }
                        }
                        value = decode_entities(&tag[begin..end.max(begin)]);
                    }
                    Some((begin, _)) => {
                        let mut end = begin;
                        while let Some((index, c)) =
                            chars.next_if(|(_, c)| !c.is_ascii_whitespace() && *c != '>')
                        {
                            end = index + c.len_utf8();
                        }
                        value = decode_entities(&tag[begin..end]);
                    }
                    None => {}
                }
            }
            if !name.is_empty() && !result.iter().any(|(key, _)| *key == name) {
                result.push((name, value));
            }
        }
    }

    /// Strips and collapses whitespace, as `document.title` does.
    fn collapse(text: &str) -> String {
        text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn is_utf8(charset: &str) -> bool {
        matches!(
            charset.trim().to_ascii_lowercase().as_str(),
            "utf-8" | "utf8" | "unicode-1-1-utf-8"
        )
    }

    /// UTF-8, or the Latin-1 family, which browsers read as windows-1252.
    /// Other charsets are read as UTF-8.
    fn decode_with(bytes: &[u8], charset: &str) -> String {
        const LATIN: [&str; 12] = [
            "iso-8859-1",
            "iso8859-1",
            "latin1",
            "l1",
            "windows-1252",
            "cp1252",
            "x-cp1252",
            "us-ascii",
            "ascii",
            "iso_8859-1",
            "cp819",
            "ibm819",
        ];
        let charset = charset.trim().to_ascii_lowercase();
        if !LATIN.contains(&charset.as_str()) {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        const HIGH: [char; 32] = [
            '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
            '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
            '\u{9d}', 'ž', 'Ÿ',
        ];
        bytes
            .iter()
            .map(|&byte| match byte {
                0x80..=0x9f => HIGH[usize::from(byte - 0x80)],
                _ => char::from(byte),
            })
            .collect()
    }

    /// Character references: numeric ones and the named ones pages use
    /// in titles and descriptions.
    pub(super) fn decode_entities(text: &str) -> String {
        const NAMED: [(&str, &str); 24] = [
            ("amp", "&"),
            ("lt", "<"),
            ("gt", ">"),
            ("quot", "\""),
            ("apos", "'"),
            ("nbsp", "\u{a0}"),
            ("ndash", "–"),
            ("mdash", "—"),
            ("hellip", "…"),
            ("lsquo", "‘"),
            ("rsquo", "’"),
            ("ldquo", "“"),
            ("rdquo", "”"),
            ("laquo", "«"),
            ("raquo", "»"),
            ("bull", "•"),
            ("middot", "·"),
            ("copy", "©"),
            ("reg", "®"),
            ("trade", "™"),
            ("euro", "€"),
            ("pound", "£"),
            ("deg", "°"),
            ("times", "×"),
        ];
        let mut result = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('&') {
            result.push_str(&rest[..at]);
            rest = &rest[at..];
            let decoded = rest[1..].find(';').filter(|end| *end <= 32).and_then(|end| {
                let name = &rest[1..=end];
                let c = if let Some(number) = name.strip_prefix('#') {
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => number.parse().ok(),
                    }?;
                    char::from_u32(code)?.to_string()
                } else {
                    NAMED
                        .iter()
                        .find(|(known, _)| *known == name)
                        .map(|(_, value)| (*value).to_owned())?
                };
                Some((c, end + 2))
            });
            match decoded {
                Some((c, length)) => {
                    result.push_str(&c);
                    rest = &rest[length..];
                }
                None => {
                    result.push('&');
                    rest = &rest[1..];
                }
            }
        }
        result.push_str(rest);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_only_plain_https_links() {
        assert!(should_preview("https://signal.org/blog/"));
        assert!(should_preview("https://www.youtube.com/watch?v=abc&t=10"));
        assert!(!should_preview("http://signal.org"));
        assert!(!should_preview("https://localhost/"));
        assert!(!should_preview("https://foo.example.com/"));
        assert!(!should_preview("https://user:pass@signal.org/"));
        assert!(!should_preview("https://signal/"));
        assert!(!should_preview("https://signal..org/"));
        // Latin and Cyrillic in one name, the way lookalikes are made.
        assert!(!should_preview("https://аpple.com/"));
        assert!(should_preview("https://пример.рф/"));
        // Characters that don't belong in a path make it a "maybe".
        assert!(!should_preview("https://signal.org/a b"));
        assert!(!should_preview("https://signal.org/├"));
    }

    #[test]
    fn knows_signals_own_links() {
        use base64::Engine as _;
        use prost::Message as _;

        assert!(matches!(
            signal_link("https://signal.link/call/#key=bcdf-ghkm"),
            Some(SignalLink::Call)
        ));
        assert!(signal_link("https://signal.link/call/").is_none());
        assert!(signal_link("https://signal.org/#key").is_none());
        let invite = proto::GroupInviteLink {
            contents: Some(proto::group_invite_link::Contents::ContentsV1(
                proto::group_invite_link::GroupInviteLinkContentsV1 {
                    group_master_key: vec![7; 32],
                    invite_link_password: vec![9; 16],
                },
            )),
        };
        let code = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(invite.encode_to_vec());
        match signal_link(&format!("https://signal.group/#{code}")) {
            Some(SignalLink::Group {
                master_key,
                password,
            }) => {
                assert_eq!(master_key, vec![7; 32]);
                assert_eq!(password, vec![9; 16]);
            }
            _ => panic!("not an invite"),
        }
        assert!(matches!(
            signal_link("https://signal.group/#nonsense"),
            Some(SignalLink::Broken)
        ));
        let id = "9acc9e8aba563d26a4994e69263e3b25";
        let key = "5a6dff3948c28efb9b7aaf93ecc375c69fc316e78077ed26867a14d10a0f6a12";
        match signal_link(&format!("https://signal.art/addstickers/#pack_id={id}&pack_key={key}")) {
            Some(SignalLink::StickerPack { id: found, key: bytes }) => {
                assert_eq!(found, id);
                assert_eq!(hex::encode(bytes), key);
            }
            _ => panic!("not a sticker pack"),
        }
    }

    #[test]
    fn received_previews_need_their_link_in_the_body() {
        let preview = |url: &str| {
            (
                url.to_owned(),
                NewLinkPreview {
                    title: Some("  Title ".to_owned()),
                    description: Some(String::new()),
                    date: Some(now_millis() + 7 * 24 * 60 * 60 * 1000),
                    ..Default::default()
                },
            )
        };
        let body = "look https://signal.org/blog/ there";
        assert!(received(body, [preview("https://evil.org/")]).is_none());
        let found = received(body, [preview("https://evil.org/"), preview("https://signal.org/blog/")])
            .unwrap();
        assert_eq!(found.url, "https://signal.org/blog/");
        assert_eq!(found.title.as_deref(), Some("Title"));
        assert_eq!(found.description, None);
        assert_eq!(found.date, None);
    }

    #[test]
    fn reads_open_graph_and_falls_back() {
        let page = br#"<!doctype html><html><head>
            <meta charset="utf-8">
            <title>  Plain
              title </title>
            <!-- <meta property="og:title" content="commented out"> -->
            <script>var x = "<meta property='og:description' content='script'>";</script>
            <meta property="og:title" content="Caf&#233; &amp; Bar &#x2014; &quot;Menu&quot;">
            <meta name=description content='The menu'>
            <link rel="Icon" href="/favicon.png">
            <meta property="article:published_time" content="2024-05-06T07:08:09Z">
            </head><body></body></html>"#;
        let document = html::Document::decode(page, None);
        assert_eq!(document.title.as_deref(), Some("Plain title"));
        let url = Url::parse("https://example.org/menu/today").unwrap();
        let metadata = metadata(&document, &url).unwrap();
        assert_eq!(metadata.title, "Café & Bar — \"Menu\"");
        assert_eq!(metadata.description.as_deref(), Some("The menu"));
        assert_eq!(metadata.date, Some(1_714_979_289_000));
        assert!(matches!(
            metadata.image,
            Some(Image::Link(image)) if image.as_str() == "https://example.org/favicon.png"
        ));
    }

    #[test]
    fn reads_latin1_pages_by_their_meta() {
        let page = b"<html><head><meta http-equiv=\"Content-Type\" \
            content=\"text/html; charset=ISO-8859-1\"><title>Caf\xe9 \x93Bar\x94</title>";
        let document = html::Document::decode(page, None);
        assert_eq!(document.title.as_deref(), Some("Café “Bar”"));
    }

    #[test]
    fn parses_page_dates() {
        assert_eq!(parse_date("2024-05-06"), Some(1_714_953_600_000));
        assert_eq!(parse_date("2024-05-06T07:08:09+02:00"), Some(1_714_972_089_000));
        assert_eq!(parse_date("3001-01-01"), None);
        assert_eq!(parse_date("yesterday"), None);
    }

    #[test]
    fn stored_previews_keep_their_picture_apart() {
        use crate::messages::{ConversationKind, MessageStatus, NewMessage};

        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let image = |pointer: u8| NewAttachment {
            kind: AttachmentKind::Image,
            content_type: "image/jpeg".to_owned(),
            file_name: None,
            size: 1000,
            width: 800,
            height: 400,
            blur_hash: None,
            pointer: Some(vec![pointer]),
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Queued,
            waveform: None,
            duration: None,
        };
        let preview = NewLinkPreview {
            url: "https://signal.org/blog/".to_owned(),
            title: Some("Signal Blog".to_owned()),
            description: None,
            date: Some(1_714_953_600_000),
            image: Some(image(1)),
        };
        let message = store
            .insert_message(&NewMessage {
                conversation_id: "them",
                author: "them",
                author_device: 1,
                sent_at: 1000,
                received_at: 1001,
                outgoing: false,
                body: "https://signal.org/blog/",
                status: MessageStatus::Delivered,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: Some(&preview),
            })
            .unwrap()
            .unwrap();
        let shown = message.link_preview.unwrap();
        assert_eq!(shown.domain, "signal.org");
        assert_eq!(shown.title, "Signal Blog");
        let picture = shown.image.unwrap();
        assert!(message.attachments.is_empty());
        assert!(store.attachment_pointers(message.id).unwrap().is_empty());
        assert_eq!(store.attachments_to_download().unwrap(), vec![picture.id]);
        let conversation = store.conversation("them").unwrap().unwrap();
        assert_eq!(conversation.preview_media, None);

        // An edit with the same picture keeps it; a new one replaces it.
        store.replace_link_preview(message.id, Some(&preview)).unwrap();
        let kept = store.message(message.id).unwrap().unwrap().link_preview.unwrap();
        assert_eq!(kept.image.unwrap().id, picture.id);
        let changed = NewLinkPreview {
            image: Some(image(2)),
            ..preview.clone()
        };
        store.replace_link_preview(message.id, Some(&changed)).unwrap();
        let replaced = store.message(message.id).unwrap().unwrap().link_preview.unwrap();
        assert_ne!(replaced.image.unwrap().id, picture.id);
        store.replace_link_preview(message.id, None).unwrap();
        assert!(store.message(message.id).unwrap().unwrap().link_preview.is_none());
        assert!(store.attachments_to_download().unwrap().is_empty());

        // Deleting for everyone leaves no preview behind.
        store.replace_link_preview(message.id, Some(&preview)).unwrap();
        store.mark_deleted(message.id).unwrap();
        assert!(store.message(message.id).unwrap().unwrap().link_preview.is_none());
    }

    /// Fetches a real sticker pack, one of Signal's own:
    /// `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn fetches_a_real_sticker_pack() {
        let id = "9acc9e8aba563d26a4994e69263e3b25";
        let key = hex::decode("5a6dff3948c28efb9b7aaf93ecc375c69fc316e78077ed26867a14d10a0f6a12")
            .unwrap();
        let (fetched, image) = sticker_pack("https://signal.art/addstickers/", id, &key)
            .await
            .unwrap();
        assert!(!fetched.title.is_empty(), "{:?}", fetched.title);
        assert!(fetched.description.unwrap().starts_with("Sticker Pack by "));
        assert!(image.is_some());
    }

    /// Fetches a real page: `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn fetches_a_real_preview() {
        let (fetched, image) = fetch("https://signal.org/").await.unwrap();
        assert!(!fetched.title.is_empty());
        assert!(image.is_some());
    }
}
