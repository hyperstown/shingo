//! Exporting one chat the way Telegram Desktop exports one: HTML pages
//! with Telegram's stylesheet and script, or JSON in Telegram's format,
//! and the chat's files in folders next to them. Mirrors tdesktop's
//! export/output/export_output_html.cpp and export_output_json.cpp; the
//! files in export_html/ are tdesktop's Resources/export_html.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeZone as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attachments;
use crate::messages::{Attachment, AttachmentKind, Message};
use crate::text::{BodyRange, TextStyle};

/// An HTML page holds this many messages.
const MESSAGES_PER_PAGE: usize = 1000;
/// Messages of one person this close together share their name.
const JOIN_WITHIN: u64 = 900 * 1000;
const USERPIC_SIZE: u32 = 42;
const REACTION_USERPIC_SIZE: u32 = 20;
/// A reaction shows this many of the people who reacted, then a count.
const REACTION_USERPICS: usize = 3;
/// Photos and stickers show at half these sizes, like Telegram's
/// thumbnails made for high density screens.
const PHOTO_MAX: u32 = 520;
const PHOTO_MIN: u32 = 80;
const STICKER_MAX: u32 = 384;
/// The app's userpic colors, which are Telegram's.
const USERPIC_COLORS: u32 = 7;

const RESOURCES: &[(&str, &[u8])] = &[
    ("css/style.css", include_bytes!("../export_html/css/style.css")),
    ("js/script.js", include_bytes!("../export_html/js/script.js")),
    ("images/back.png", include_bytes!("../export_html/images/back.png")),
    ("images/back@2x.png", include_bytes!("../export_html/images/back@2x.png")),
    ("images/media_file.png", include_bytes!("../export_html/images/media_file.png")),
    ("images/media_file@2x.png", include_bytes!("../export_html/images/media_file@2x.png")),
    ("images/media_music.png", include_bytes!("../export_html/images/media_music.png")),
    ("images/media_music@2x.png", include_bytes!("../export_html/images/media_music@2x.png")),
    ("images/media_photo.png", include_bytes!("../export_html/images/media_photo.png")),
    ("images/media_photo@2x.png", include_bytes!("../export_html/images/media_photo@2x.png")),
    ("images/media_video.png", include_bytes!("../export_html/images/media_video.png")),
    ("images/media_video@2x.png", include_bytes!("../export_html/images/media_video@2x.png")),
    ("images/media_voice.png", include_bytes!("../export_html/images/media_voice.png")),
    ("images/media_voice@2x.png", include_bytes!("../export_html/images/media_voice@2x.png")),
];

/// What to export, as the export box asks for it.
#[derive(Clone, Debug, Deserialize)]
pub struct Options {
    #[serde(default)]
    pub photos: bool,
    #[serde(default)]
    pub videos: bool,
    #[serde(default)]
    pub voice_messages: bool,
    #[serde(default)]
    pub stickers: bool,
    #[serde(default)]
    pub gifs: bool,
    #[serde(default)]
    pub files: bool,
    /// Bigger files stay out, except photos and stickers.
    pub size_limit: u64,
    pub html: bool,
    pub json: bool,
}

impl Options {
    /// Why an attachment stays out of the export, if it does.
    pub fn skip(&self, attachment: &Attachment) -> Option<Skip> {
        use AttachmentKind as Kind;
        let wanted = match attachment.kind {
            Kind::Image => self.photos,
            Kind::Video => self.videos,
            Kind::Voice => self.voice_messages,
            Kind::Sticker => self.stickers,
            Kind::Gif => self.gifs,
            Kind::Audio | Kind::File => self.files,
        };
        let limited = !matches!(attachment.kind, Kind::Image | Kind::Sticker);
        if !wanted {
            Some(Skip::FileType)
        } else if limited && attachment.size > self.size_limit {
            Some(Skip::FileSize)
        } else {
            None
        }
    }
}

/// Why a file isn't in the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    FileType,
    FileSize,
    /// We don't have it and couldn't download it.
    Unavailable,
}

impl Skip {
    fn html(self) -> &'static str {
        match self {
            Self::FileType => "Not included, change data exporting settings to download.",
            Self::FileSize => {
                "Exceeds maximum size, change data exporting settings to download."
            }
            Self::Unavailable => "Unavailable, please try again later.",
        }
    }

    fn json(self) -> &'static str {
        match self {
            Self::FileType => {
                "(File not included. Change data exporting settings to download.)"
            }
            Self::FileSize => {
                "(File exceeds maximum size. Change data exporting settings to download.)"
            }
            Self::Unavailable => "(File unavailable, please try again later)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Direct,
    Group,
    NoteToSelf,
}

pub struct Chat {
    pub id: String,
    pub title: String,
    pub kind: ChatKind,
}

/// Where the export went and what it holds.
#[derive(Debug)]
pub struct Exported {
    /// The first page, or the JSON file without pages.
    pub main: PathBuf,
    pub folder: PathBuf,
    pub files: u32,
    pub size: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("cancelled")]
    Cancelled,
}

/// How far the writing got, for the progress bar.
pub enum Progress {
    Files { done: usize, total: usize },
    Messages { done: usize, total: usize },
}

/// Writes the export into a new folder in `base`. `name` gives people's
/// names, ours included. A cancelled export leaves nothing behind.
#[allow(clippy::too_many_arguments)]
pub fn write(
    base: &Path,
    chat: &Chat,
    messages: &[Message],
    options: &Options,
    name: &dyn Fn(&str) -> String,
    read: &dyn Fn(&Path) -> io::Result<Vec<u8>>,
    progress: &mut dyn FnMut(Progress),
    cancelled: &dyn Fn() -> bool,
) -> Result<Exported, ExportError> {
    let folder = new_folder(base)?;
    let result = write_into(&folder, chat, messages, options, name, read, progress, cancelled);
    if result.is_err()
        && let Err(error) = fs::remove_dir_all(&folder)
    {
        log::warn!("failed to remove an unfinished export: {error}");
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn write_into(
    folder: &Path,
    chat: &Chat,
    messages: &[Message],
    options: &Options,
    name: &dyn Fn(&str) -> String,
    read: &dyn Fn(&Path) -> io::Result<Vec<u8>>,
    progress: &mut dyn FnMut(Progress),
    cancelled: &dyn Fn() -> bool,
) -> Result<Exported, ExportError> {
    let mut files = Files::new(folder, read);
    let attachments: Vec<_> = messages
        .iter()
        .flat_map(|message| message.attachments.iter().map(move |a| (a, message.sent_at)))
        .collect();
    for (done, (attachment, sent_at)) in attachments.iter().enumerate() {
        if cancelled() {
            return Err(ExportError::Cancelled);
        }
        files.add(attachment, *sent_at, options)?;
        progress(Progress::Files {
            done: done + 1,
            total: attachments.len(),
        });
    }
    let mut main = folder.to_path_buf();
    if options.json {
        main = folder.join("result.json");
        fs::write(&main, serde_json::to_vec_pretty(&json_chat(chat, messages, &files, name))?)?;
    }
    if options.html {
        for (path, content) in RESOURCES {
            let path = folder.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, content)?;
        }
        let html = Html {
            files: &files,
            name,
            pages: page_index(messages),
        };
        html.write(folder, chat, messages, progress, cancelled)?;
        main = folder.join(page_file(0));
    }
    Ok(Exported {
        main,
        folder: folder.to_path_buf(),
        files: files.count,
        size: files.size,
    })
}

/// "ChatExport_2026-10-26", or with " (1)" and on if that's taken, like
/// Telegram names its exports.
fn new_folder(base: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(base)?;
    let stem = format!("ChatExport_{}", Local::now().format("%Y-%m-%d"));
    let mut index = 0;
    loop {
        let name = if index == 0 {
            stem.clone()
        } else {
            format!("{stem} ({index})")
        };
        let path = base.join(name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => index += 1,
            Err(error) => return Err(error),
        }
    }
}

fn local(millis: u64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(millis as i64)
        .earliest()
        .unwrap_or_else(Local::now)
}

/// The files of the export, copied into its folders by kind.
struct Files<'a> {
    folder: PathBuf,
    /// Our copy of a file, decrypted.
    read: &'a dyn Fn(&Path) -> io::Result<Vec<u8>>,
    exported: HashMap<i64, Result<String, Skip>>,
    taken: HashSet<String>,
    counters: HashMap<&'static str, u32>,
    count: u32,
    size: u64,
}

impl<'a> Files<'a> {
    fn new(folder: &Path, read: &'a dyn Fn(&Path) -> io::Result<Vec<u8>>) -> Self {
        Self {
            folder: folder.to_path_buf(),
            read,
            exported: HashMap::new(),
            taken: HashSet::new(),
            counters: HashMap::new(),
            count: 0,
            size: 0,
        }
    }

    /// Where an attachment went, relative to the export, or why it didn't.
    fn get(&self, attachment: &Attachment) -> Result<&str, Skip> {
        match self.exported.get(&attachment.id) {
            Some(Ok(path)) => Ok(path),
            Some(Err(skip)) => Err(*skip),
            None => Err(Skip::Unavailable),
        }
    }

    fn add(&mut self, attachment: &Attachment, sent_at: u64, options: &Options) -> io::Result<()> {
        let result = match (options.skip(attachment), &attachment.path) {
            (Some(skip), _) => Err(skip),
            (None, None) => Err(Skip::Unavailable),
            (None, Some(source)) => match self.copy(attachment, Path::new(source), sent_at) {
                Ok(relative) => Ok(relative),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Skip::Unavailable),
                Err(error) => return Err(error),
            },
        };
        self.exported.insert(attachment.id, result);
        Ok(())
    }

    fn copy(&mut self, attachment: &Attachment, source: &Path, sent_at: u64) -> io::Result<String> {
        let (folder, prefix) = match attachment.kind {
            AttachmentKind::Image => ("photos", "photo"),
            AttachmentKind::Video => ("video_files", "video"),
            AttachmentKind::Gif => ("video_files", "animation"),
            AttachmentKind::Voice => ("voice_messages", "audio"),
            AttachmentKind::Sticker => ("stickers", "sticker"),
            AttachmentKind::Audio => ("files", "audio"),
            AttachmentKind::File => ("files", "file"),
        };
        let named = attachment
            .file_name
            .as_deref()
            .map(clean_file_name)
            .filter(|name| !name.is_empty());
        let name = match named {
            Some(name) => name,
            None => {
                let extension = source
                    .extension()
                    .map(|extension| format!(".{}", extension.to_string_lossy()))
                    .unwrap_or_else(|| {
                        attachments::extension(&attachment.content_type, None).to_owned()
                    });
                let counter = self.counters.entry(prefix).or_default();
                *counter += 1;
                let date = local(sent_at).format("%d-%m-%Y_%H-%M-%S");
                format!("{prefix}_{counter}@{date}{extension}")
            }
        };
        let relative = self.unique(folder, &name);
        fs::create_dir_all(self.folder.join(folder))?;
        let data = (self.read)(source)?;
        fs::write(self.folder.join(&relative), &data)?;
        let size = data.len() as u64;
        self.taken.insert(relative.clone());
        self.count += 1;
        self.size += size;
        Ok(relative)
    }

    /// "folder/name", or "folder/name (1).ext" and on if it's taken.
    fn unique(&self, folder: &str, name: &str) -> String {
        let (stem, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name, ""),
        };
        let mut index = 0;
        loop {
            let candidate = if index == 0 {
                format!("{folder}/{name}")
            } else {
                format!("{folder}/{stem} ({index}){extension}")
            };
            if !self.taken.contains(&candidate) {
                return candidate;
            }
            index += 1;
        }
    }
}

/// A name someone else chose, safe to use as a file name.
fn clean_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '\0') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    match cleaned.strip_prefix('.') {
        Some(_) => format!("_{cleaned}"),
        None => cleaned.to_owned(),
    }
}

fn page_file(index: usize) -> String {
    if index == 0 {
        "messages.html".to_owned()
    } else {
        format!("messages{}.html", index + 1)
    }
}

/// Which page each message lands on, for links to replied messages.
fn page_index(messages: &[Message]) -> HashMap<i64, usize> {
    messages
        .iter()
        .enumerate()
        .map(|(index, message)| (message.id, index / MESSAGES_PER_PAGE))
        .collect()
}

/// A piece of message text with one set of styles.
#[derive(Debug, PartialEq)]
struct Part {
    text: String,
    styles: Vec<TextStyle>,
    /// Whom it mentions, as "@Name".
    mention: Option<String>,
    link: bool,
}

/// The text in pieces that each have one set of styles, mentions spelled
/// out and web links found, for both formats.
fn parts(body: &str, ranges: &[BodyRange], name: &dyn Fn(&str) -> String) -> Vec<Part> {
    let units: Vec<u16> = body.encode_utf16().collect();
    let length = units.len();
    let mut cuts = BTreeSet::from([0, length]);
    for range in ranges {
        let start = (range.start as usize).min(length);
        cuts.insert(start);
        cuts.insert((start + range.length as usize).min(length));
    }
    let cuts: Vec<usize> = cuts.into_iter().collect();
    let mut result: Vec<Part> = Vec::new();
    for window in cuts.windows(2) {
        let (from, till) = (window[0], window[1]);
        if from == till {
            continue;
        }
        let covers = |range: &&BodyRange| {
            (range.start as usize) <= from && till <= (range.start + range.length) as usize
        };
        let mut styles: Vec<TextStyle> = ranges
            .iter()
            .filter(covers)
            .filter_map(|range| range.style)
            .collect();
        styles.sort_by_key(|style| *style as u8);
        styles.dedup();
        if let Some(range) = ranges.iter().filter(covers).find(|range| range.mention.is_some()) {
            if from == range.start as usize {
                let aci = range.mention.as_deref().unwrap_or_default();
                result.push(Part {
                    text: format!("@{}", name(aci)),
                    styles,
                    mention: Some(aci.to_owned()),
                    link: false,
                });
            }
            continue;
        }
        let text = String::from_utf16_lossy(&units[from..till]);
        let pieces = if styles.contains(&TextStyle::Monospace) {
            vec![(text.as_str(), false)]
        } else {
            split_links(&text)
        };
        for (piece, link) in pieces {
            match result.last_mut() {
                Some(last)
                    if !link
                        && !last.link
                        && last.mention.is_none()
                        && last.styles == styles =>
                {
                    last.text.push_str(piece);
                }
                _ => result.push(Part {
                    text: piece.to_owned(),
                    styles: styles.clone(),
                    mention: None,
                    link,
                }),
            }
        }
    }
    result
}

/// Text cut around the web links in it, which are marked.
fn split_links(text: &str) -> Vec<(&str, bool)> {
    let lower = text.to_ascii_lowercase();
    let mut result = Vec::new();
    let mut position = 0;
    let mut search = 0;
    while let Some(found) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| lower[search..].find(scheme).map(|at| (search + at, scheme.len())))
        .min()
    {
        let (start, scheme) = found;
        let boundary = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let tail = &text[start..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let link = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '>']);
        if !boundary || link.len() <= scheme {
            search = start + scheme;
            continue;
        }
        if start > position {
            result.push((&text[position..start], false));
        }
        result.push((link, true));
        position = start + link.len();
        search = position;
    }
    if position < text.len() {
        result.push((&text[position..], false));
    }
    result
}

/// A path in the export as a link: characters that mean something in
/// URLs are encoded.
fn href(path: &str) -> String {
    let mut result = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            ' ' => result.push_str("%20"),
            '#' => result.push_str("%23"),
            '?' => result.push_str("%3F"),
            '%' => result.push_str("%25"),
            c => result.push(c),
        }
    }
    escape(&result)
}

/// Text for HTML, like Telegram's SerializeString: line breaks as <br>.
fn escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\u{2028}' | '\u{2029}' => result.push_str("<br>"),
            '"' => result.push_str("&quot;"),
            '&' => result.push_str("&amp;"),
            '\'' => result.push_str("&apos;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            c if (c as u32) < 32 => {
                let _ = write!(result, "&#x{:02X};", c as u32);
            }
            c => result.push(c),
        }
    }
    result
}

/// The color of someone's initials: the app's userpic color for them,
/// from the same hash.
fn color_index(id: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for unit in id.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16777619);
    }
    hash % USERPIC_COLORS
}

/// The first letters of the first two words, like the app's userpics.
fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .filter(|letter| letter.is_alphanumeric())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

fn format_size(size: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    let tenths = |unit: u64| {
        let value = size * 10 / unit;
        format!("{}.{}", value / 10, value % 10)
    };
    if size >= GB {
        format!("{} GB", tenths(GB))
    } else if size >= MB {
        format!("{} MB", tenths(MB))
    } else if size >= KB {
        format!("{} KB", tenths(KB))
    } else {
        format!("{size} B")
    }
}

/// How big a photo shows, or nothing if it's too small for a preview.
/// Mirrors tdesktop's CalculateThumbSize.
fn preview_size(width: u32, height: u32, max: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let (width, height) = if width > max || height > max {
        let scale = f64::from(max) / f64::from(width.max(height));
        (
            (f64::from(width) * scale).round() as u32,
            (f64::from(height) * scale).round() as u32,
        )
    } else {
        (width, height)
    };
    let (width, height) = (width & !1, height & !1);
    (width >= PHOTO_MIN && height >= PHOTO_MIN).then_some((width / 2, height / 2))
}

struct Html<'a> {
    files: &'a Files<'a>,
    name: &'a dyn Fn(&str) -> String,
    pages: HashMap<i64, usize>,
}

impl Html<'_> {
    fn write(
        &self,
        folder: &Path,
        chat: &Chat,
        messages: &[Message],
        progress: &mut dyn FnMut(Progress),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ExportError> {
        let pages: Vec<&[Message]> = if messages.is_empty() {
            vec![&[]]
        } else {
            messages.chunks(MESSAGES_PER_PAGE).collect()
        };
        let mut date_id = 0;
        let mut written = 0;
        for (index, page) in pages.iter().enumerate() {
            if cancelled() {
                return Err(ExportError::Cancelled);
            }
            let mut out = String::new();
            page_start(&mut out, &chat.title);
            if index > 0 {
                let _ = write!(
                    out,
                    "<a class=\"pagination block_link\" href=\"{}\">Previous messages</a>",
                    page_file(index - 1)
                );
            }
            if messages.is_empty() {
                service(&mut out, -1, "No exported messages");
            }
            let mut previous: Option<&Message> = None;
            for message in page.iter() {
                let day = local(message.sent_at).date_naive();
                if previous.is_none_or(|previous| local(previous.sent_at).date_naive() != day) {
                    date_id -= 1;
                    let date = local(message.sent_at).format("%-d %B %Y").to_string();
                    service(&mut out, date_id, &escape(&date));
                }
                self.message(&mut out, message, previous, index);
                previous = Some(message);
            }
            if index + 1 < pages.len() {
                let _ = write!(
                    out,
                    "<a class=\"pagination block_link\" href=\"{}\">Next messages</a>",
                    page_file(index + 1)
                );
            }
            out.push_str("</div></div></div></body></html>\n");
            fs::write(folder.join(page_file(index)), out)?;
            written += page.len();
            progress(Progress::Messages {
                done: written,
                total: messages.len(),
            });
        }
        Ok(())
    }

    fn message(&self, out: &mut String, message: &Message, previous: Option<&Message>, page: usize) {
        if message.service {
            service(out, message.id, &escape(&message.body));
            return;
        }
        let joined = previous.is_some_and(|previous| {
            !previous.service
                && previous.author == message.author
                && local(previous.sent_at).date_naive() == local(message.sent_at).date_naive()
                && message.sent_at.abs_diff(previous.sent_at) <= JOIN_WITHIN
        });
        let name = (self.name)(&message.author);
        let _ = write!(
            out,
            "<div class=\"message default clearfix{}\" id=\"message{}\">",
            if joined { " joined" } else { "" },
            message.id
        );
        if !joined {
            out.push_str("<div class=\"pull_left userpic_wrap\">");
            userpic(out, &message.author, &name, USERPIC_SIZE, None);
            out.push_str("</div>");
        }
        out.push_str("<div class=\"body\">");
        let date = local(message.sent_at);
        let _ = write!(
            out,
            "<div class=\"pull_right date details\" title=\"{}\">{}</div>",
            escape(&date.format("%d.%m.%Y %H:%M:%S UTC%:z").to_string()),
            date.format("%H:%M")
        );
        if !joined {
            let _ = write!(out, "<div class=\"from_name\">{}</div>", escape(&name));
        }
        if let Some(quote) = &message.quote {
            out.push_str("<div class=\"reply_to details\">");
            match quote.message_id {
                Some(id) => {
                    let link = match self.pages.get(&id) {
                        Some(&target) if target != page => {
                            format!("<a href=\"{}#go_to_message{id}\">", page_file(target))
                        }
                        _ => format!(
                            "<a href=\"#go_to_message{id}\" onclick=\"return GoToMessage({id})\">"
                        ),
                    };
                    let _ = write!(out, "In reply to {link}this message</a>");
                }
                None => out.push_str("In reply to a message that isn&apos;t here"),
            }
            out.push_str("</div>");
        }
        for attachment in &message.attachments {
            self.media(out, attachment);
        }
        if message.deleted {
            out.push_str("<div class=\"text\"><em>This message was deleted.</em></div>");
        } else if !message.body.is_empty() {
            out.push_str("<div class=\"text\">");
            for part in parts(&message.body, &message.body_ranges, self.name) {
                html_part(out, &part);
            }
            out.push_str("</div>");
        }
        if !message.reactions.is_empty() {
            out.push_str("<span class=\"reactions\">");
            for reaction in &message.reactions {
                let _ = write!(
                    out,
                    "<span class=\"reaction{}\"><span class=\"emoji\">{}</span><span class=\"userpics\">",
                    if reaction.chosen { " active" } else { "" },
                    escape(&reaction.emoji)
                );
                for reactor in reaction.reactors.iter().take(REACTION_USERPICS) {
                    let name = (self.name)(reactor);
                    userpic(out, reactor, &name, REACTION_USERPIC_SIZE, Some(&name));
                }
                out.push_str("</span>");
                if reaction.reactors.len() > REACTION_USERPICS {
                    let _ = write!(out, "<span class=\"count\">{}</span>", reaction.reactors.len());
                }
                out.push_str("</span>");
            }
            out.push_str("</span>");
        }
        out.push_str("</div></div>");
    }

    fn media(&self, out: &mut String, attachment: &Attachment) {
        let file = self.files.get(attachment);
        if let Ok(path) = file {
            let preview = match attachment.kind {
                AttachmentKind::Image => {
                    preview_size(attachment.width, attachment.height, PHOTO_MAX)
                        .map(|size| ("photo_wrap", "photo", size))
                }
                AttachmentKind::Sticker => {
                    preview_size(attachment.width, attachment.height, STICKER_MAX)
                        .map(|size| ("sticker_wrap", "sticker", size))
                }
                _ => None,
            };
            if let Some((wrap, class, (width, height))) = preview {
                let path = href(path);
                let _ = write!(
                    out,
                    "<div class=\"media_wrap clearfix\"><a class=\"{wrap} clearfix pull_left\" href=\"{path}\">\
                     <img class=\"{class}\" src=\"{path}\" style=\"width: {width}px; height: {height}px\"/></a></div>"
                );
                return;
            }
        }
        let file_name = attachment.file_name.clone().filter(|name| !name.is_empty());
        let (class, title) = match attachment.kind {
            AttachmentKind::Image => ("media_photo", "Photo".to_owned()),
            AttachmentKind::Sticker => ("media_photo", "Sticker".to_owned()),
            AttachmentKind::Video => ("media_video", "Video file".to_owned()),
            AttachmentKind::Gif => ("media_video", "Animation".to_owned()),
            AttachmentKind::Voice => ("media_voice_message", "Voice message".to_owned()),
            AttachmentKind::Audio => {
                ("media_audio_file", file_name.unwrap_or_else(|| "Audio file".to_owned()))
            }
            AttachmentKind::File => ("media_file", file_name.unwrap_or_else(|| "File".to_owned())),
        };
        let status = match attachment.kind {
            AttachmentKind::Image if attachment.width > 0 => {
                format!("{}x{}", attachment.width, attachment.height)
            }
            _ => format_size(attachment.size),
        };
        out.push_str("<div class=\"media_wrap clearfix\">");
        match file {
            Ok(path) => {
                let _ = write!(
                    out,
                    "<a class=\"media clearfix pull_left block_link {class}\" href=\"{}\">",
                    href(path)
                );
            }
            Err(_) => {
                let _ = write!(out, "<div class=\"media clearfix pull_left {class}\">");
            }
        }
        let _ = write!(
            out,
            "<div class=\"fill pull_left\"></div><div class=\"body\"><div class=\"title bold\">{}</div>",
            escape(&title)
        );
        if let Err(skip) = file {
            let _ = write!(out, "<div class=\"description\">{}</div>", skip.html());
        }
        let _ = write!(out, "<div class=\"status details\">{}</div></div>", escape(&status));
        out.push_str(if file.is_ok() { "</a>" } else { "</div>" });
        out.push_str("</div>");
    }
}

fn page_start(out: &mut String, title: &str) {
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"/><title>Exported Data</title>\
         <meta content=\"width=device-width, initial-scale=1.0\" name=\"viewport\"/>\
         <link href=\"css/style.css\" rel=\"stylesheet\"/>\
         <script src=\"js/script.js\" type=\"text/javascript\"></script></head>\
         <body onload=\"CheckLocation();\"><div class=\"page_wrap\">\
         <div class=\"page_header\"><div class=\"content\"><div class=\"text bold\">{}</div></div></div>\
         <div class=\"page_body chat_page\"><div class=\"history\">",
        escape(title)
    );
}

fn service(out: &mut String, id: i64, html: &str) {
    let _ = write!(
        out,
        "<div class=\"message service\" id=\"message{id}\"><div class=\"body details\">{html}</div></div>"
    );
}

fn userpic(out: &mut String, id: &str, name: &str, size: u32, tooltip: Option<&str>) {
    let title = tooltip
        .map(|tooltip| format!(" title=\"{}\"", escape(tooltip)))
        .unwrap_or_default();
    let _ = write!(
        out,
        "<div class=\"userpic userpic{}\" style=\"width: {size}px; height: {size}px\">\
         <div class=\"initials\" style=\"line-height: {size}px\"{title}>{}</div></div>",
        color_index(id) + 1,
        escape(&initials(name))
    );
}

fn html_part(out: &mut String, part: &Part) {
    let tags = |style: TextStyle| match style {
        TextStyle::Bold => ("<strong>", "</strong>"),
        TextStyle::Italic => ("<em>", "</em>"),
        TextStyle::Strikethrough => ("<s>", "</s>"),
        TextStyle::Monospace => ("<code>", "</code>"),
        TextStyle::Spoiler => (
            "<span class=\"spoiler hidden\" onclick=\"ShowSpoiler(this)\"><span aria-hidden=\"true\">",
            "</span></span>",
        ),
    };
    for style in &part.styles {
        out.push_str(tags(*style).0);
    }
    let text = escape(&part.text);
    if part.mention.is_some() {
        let _ = write!(out, "<a href=\"\" onclick=\"return ShowMentionName()\">{text}</a>");
    } else if part.link {
        let _ = write!(out, "<a href=\"{text}\">{text}</a>");
    } else {
        out.push_str(&text);
    }
    for style in part.styles.iter().rev() {
        out.push_str(tags(*style).1);
    }
}

#[derive(Serialize)]
struct JsonChat<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    messages: Vec<JsonMessage>,
}

#[derive(Serialize)]
struct JsonMessage {
    id: i64,
    #[serde(rename = "type")]
    kind: &'static str,
    date: String,
    date_unixtime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    edited: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edited_unixtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to_message_id: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
    #[serde(flatten)]
    media: Option<JsonMedia>,
    /// Signal sends several files in one message; Telegram's format has
    /// room for one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    more_media: Vec<JsonMedia>,
    text: Value,
    text_entities: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reactions: Vec<JsonReaction>,
}

#[derive(Serialize)]
struct JsonMedia {
    #[serde(skip_serializing_if = "Option::is_none")]
    photo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    photo_file_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
}

#[derive(Serialize)]
struct JsonReaction {
    #[serde(rename = "type")]
    kind: &'static str,
    count: usize,
    emoji: String,
    recent: Vec<JsonReactor>,
}

#[derive(Serialize)]
struct JsonReactor {
    from: String,
    from_id: String,
}

fn json_chat<'a>(
    chat: &'a Chat,
    messages: &[Message],
    files: &Files,
    name: &dyn Fn(&str) -> String,
) -> JsonChat<'a> {
    JsonChat {
        name: (chat.kind != ChatKind::NoteToSelf).then_some(chat.title.as_str()),
        kind: match chat.kind {
            ChatKind::Direct => "personal_chat",
            ChatKind::Group => "private_group",
            ChatKind::NoteToSelf => "saved_messages",
        },
        id: &chat.id,
        messages: messages
            .iter()
            .map(|message| json_message(message, files, name))
            .collect(),
    }
}

fn json_date(millis: u64) -> (String, String) {
    (
        local(millis).format("%Y-%m-%dT%H:%M:%S").to_string(),
        (millis / 1000).to_string(),
    )
}

fn json_message(message: &Message, files: &Files, name: &dyn Fn(&str) -> String) -> JsonMessage {
    let (date, date_unixtime) = json_date(message.sent_at);
    let (edited, edited_unixtime) = match message.edited_at.filter(|_| message.edited) {
        Some(at) => {
            let (date, unix) = json_date(at);
            (Some(date), Some(unix))
        }
        None => (None, None),
    };
    let mut media: Vec<JsonMedia> = message
        .attachments
        .iter()
        .map(|attachment| json_media(attachment, files))
        .collect();
    let first = (!media.is_empty()).then(|| media.remove(0));
    let (text, text_entities) = if message.service {
        json_text(vec![Part {
            text: message.body.clone(),
            styles: Vec::new(),
            mention: None,
            link: false,
        }])
    } else {
        json_text(parts(&message.body, &message.body_ranges, name))
    };
    let person = (!message.service).then(|| message.author.clone());
    JsonMessage {
        id: message.id,
        kind: if message.service { "service" } else { "message" },
        date,
        date_unixtime,
        edited,
        edited_unixtime,
        from: person.as_deref().map(name),
        from_id: person,
        reply_to_message_id: message.quote.as_ref().and_then(|quote| quote.message_id),
        deleted: message.deleted,
        media: first,
        more_media: media,
        text,
        text_entities,
        reactions: message
            .reactions
            .iter()
            .map(|reaction| JsonReaction {
                kind: "emoji",
                count: reaction.reactors.len(),
                emoji: reaction.emoji.clone(),
                recent: reaction
                    .reactors
                    .iter()
                    .map(|reactor| JsonReactor {
                        from: name(reactor),
                        from_id: reactor.clone(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn json_media(attachment: &Attachment, files: &Files) -> JsonMedia {
    let path = match files.get(attachment) {
        Ok(path) => path.to_owned(),
        Err(skip) => skip.json().to_owned(),
    };
    let size = (attachment.width > 0 && attachment.height > 0)
        .then_some((attachment.width, attachment.height));
    if attachment.kind == AttachmentKind::Image {
        return JsonMedia {
            photo: Some(path),
            photo_file_size: Some(attachment.size),
            file: None,
            file_name: None,
            file_size: None,
            media_type: None,
            mime_type: None,
            width: size.map(|size| size.0),
            height: size.map(|size| size.1),
        };
    }
    JsonMedia {
        photo: None,
        photo_file_size: None,
        file: Some(path),
        file_name: attachment.file_name.clone(),
        file_size: Some(attachment.size),
        media_type: match attachment.kind {
            AttachmentKind::Sticker => Some("sticker"),
            AttachmentKind::Voice => Some("voice_message"),
            AttachmentKind::Gif => Some("animation"),
            AttachmentKind::Video => Some("video_file"),
            AttachmentKind::Audio => Some("audio_file"),
            AttachmentKind::Image | AttachmentKind::File => None,
        },
        mime_type: Some(attachment.content_type.clone()),
        width: size.map(|size| size.0),
        height: size.map(|size| size.1),
    }
}

/// Telegram's "text", a string when there's nothing but plain text, and
/// "text_entities", every piece with its type.
fn json_text(parts: Vec<Part>) -> (Value, Value) {
    let entities: Vec<Value> = parts
        .iter()
        .map(|part| {
            let mut entity = serde_json::Map::new();
            let kind = if part.mention.is_some() {
                "mention_name"
            } else if part.link {
                "link"
            } else {
                match part.styles.first() {
                    Some(TextStyle::Bold) => "bold",
                    Some(TextStyle::Italic) => "italic",
                    Some(TextStyle::Spoiler) => "spoiler",
                    Some(TextStyle::Strikethrough) => "strikethrough",
                    Some(TextStyle::Monospace) => "code",
                    None => "plain",
                }
            };
            entity.insert("type".into(), kind.into());
            entity.insert("text".into(), part.text.clone().into());
            if let Some(aci) = &part.mention {
                entity.insert("user_id".into(), aci.clone().into());
            }
            Value::Object(entity)
        })
        .collect();
    let plain = parts.iter().all(|part| {
        part.mention.is_none() && !part.link && part.styles.is_empty()
    });
    let text = if plain {
        Value::String(parts.iter().map(|part| part.text.as_str()).collect())
    } else {
        Value::Array(
            parts
                .iter()
                .zip(&entities)
                .map(|(part, entity)| {
                    if part.mention.is_none() && !part.link && part.styles.is_empty() {
                        Value::String(part.text.clone())
                    } else {
                        entity.clone()
                    }
                })
                .collect(),
        )
    };
    (text, Value::Array(entities))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{AttachmentState, MessageStatus, Quote, Reaction};

    const ALICE: &str = "00000000-0000-4000-8000-0000000000a1";

    fn name(id: &str) -> String {
        if id == ALICE { "Alice Liddell".into() } else { "Bob".into() }
    }

    fn range(start: u32, length: u32, style: TextStyle) -> BodyRange {
        BodyRange {
            start,
            length,
            mention: None,
            style: Some(style),
        }
    }

    #[test]
    fn text_pieces_keep_styles_mentions_and_links() {
        let body = "Hi \u{FFFC}, see https://example.com/a. **";
        let ranges = [
            BodyRange {
                start: 3,
                length: 1,
                mention: Some(ALICE.into()),
                style: None,
            },
            range(0, 6, TextStyle::Bold),
            range(4, 2, TextStyle::Italic),
        ];
        let parts = parts(body, &ranges, &name);
        let texts: Vec<_> = parts.iter().map(|part| part.text.as_str()).collect();
        assert_eq!(texts, ["Hi ", "@Alice Liddell", ", ", "see ", "https://example.com/a", ". **"]);
        assert_eq!(parts[1].mention.as_deref(), Some(ALICE));
        assert_eq!(parts[2].styles, [TextStyle::Bold, TextStyle::Italic]);
        assert!(parts[4].link);

        let mut html = String::new();
        for part in &parts {
            html_part(&mut html, part);
        }
        assert!(html.starts_with("<strong>Hi </strong><strong><a href=\"\""));
        assert!(html.contains("<strong><em>, </em></strong>"));
        assert!(html.contains("<a href=\"https://example.com/a\">https://example.com/a</a>. **"));
    }

    #[test]
    fn links_need_a_word_boundary_and_a_host() {
        assert_eq!(split_links("xhttps://a.b https://"), [("xhttps://a.b https://", false)]);
        assert_eq!(
            split_links("(https://a.b/c)"),
            [("(", false), ("https://a.b/c", true), (")", false)]
        );
    }

    #[test]
    fn plain_text_is_a_string_in_json() {
        let (text, entities) = json_text(parts("just text", &[], &name));
        assert_eq!(text, Value::String("just text".into()));
        assert_eq!(entities[0]["type"], "plain");
        let (text, _) = json_text(parts("bold", &[range(0, 4, TextStyle::Bold)], &name));
        assert_eq!(text[0]["type"], "bold");
    }

    #[test]
    fn escaping_and_names() {
        assert_eq!(escape("a<b>&\"c'\nd"), "a&lt;b&gt;&amp;&quot;c&apos;<br>d");
        assert_eq!(href("files/a b#1.pdf"), "files/a%20b%231.pdf");
        assert_eq!(initials("alice  liddell smith"), "AL");
        assert_eq!(initials("+1 555"), "5");
        assert_eq!(clean_file_name("../etc/passwd"), "_.._etc_passwd");
        assert_eq!(format_size(1_468_006), "1.3 MB");
        assert_eq!(preview_size(800, 560, PHOTO_MAX), Some((260, 182)));
        assert_eq!(preview_size(60, 60, PHOTO_MAX), None);
    }

    fn message(id: i64, sent_at: u64, body: &str) -> Message {
        Message {
            id,
            conversation_id: ALICE.into(),
            author: ALICE.into(),
            outgoing: false,
            sent_at,
            body: body.into(),
            status: MessageStatus::Read,
            service: false,
            alert: false,
            unread: false,
            edited: false,
            edited_at: None,
            deleted: false,
            attachments: Vec::new(),
            quote: None,
            reactions: Vec::new(),
            expire_timer: 0,
            expires_at: None,
            body_ranges: Vec::new(),
            call: None,
            link_preview: None,
            unsupported: false,
            viewed: false,
            poll: None,
            contact: None,
            view_once: false,
            deleted_by: None,
            send_again: false,
            notice_target: None,
        }
    }

    fn attachment(id: i64, kind: AttachmentKind, file_name: Option<&str>, path: Option<&Path>) -> Attachment {
        Attachment {
            id,
            kind,
            content_type: "application/octet-stream".into(),
            file_name: file_name.map(str::to_owned),
            size: 4,
            width: 800,
            height: 560,
            blur_hash: None,
            path: path.map(|path| path.to_string_lossy().into_owned()),
            state: AttachmentState::Ready,
            waveform: None,
            duration: None,
            thumbnail: None,
        }
    }

    #[test]
    fn writes_pages_json_and_files() {
        let base = std::env::temp_dir().join(format!(
            "shingo-export-test-{}",
            hex::encode(rand::random::<[u8; 8]>())
        ));
        fs::create_dir_all(&base).unwrap();
        let source = base.join("source.jpg");
        fs::write(&source, b"jpeg").unwrap();

        let mut messages: Vec<Message> = (0..MESSAGES_PER_PAGE as i64 + 1)
            .map(|index| message(index + 1, 1_700_000_000_000 + index as u64 * 1000, "hi"))
            .collect();
        messages[0].attachments = vec![
            attachment(1, AttachmentKind::Image, None, Some(&source)),
            attachment(2, AttachmentKind::File, Some("notes.txt"), Some(&source)),
            attachment(3, AttachmentKind::File, Some("notes.txt"), Some(&source)),
            attachment(4, AttachmentKind::Video, None, Some(&source)),
            attachment(5, AttachmentKind::File, Some("gone.pdf"), None),
        ];
        messages[0].reactions = vec![Reaction {
            emoji: "\u{2764}".into(),
            reactors: vec![ALICE.into()],
            chosen: false,
        }];
        let last = messages.len() - 1;
        messages[last].quote = Some(Quote {
            message_id: Some(1),
            author: ALICE.into(),
            text: "hi".into(),
            media: None,
            thumbnail: None,
        });
        let options = Options {
            photos: true,
            videos: false,
            voice_messages: false,
            stickers: false,
            gifs: false,
            files: true,
            size_limit: 1024,
            html: true,
            json: true,
        };
        let chat = Chat {
            id: ALICE.into(),
            title: "Alice <3".into(),
            kind: ChatKind::Direct,
        };
        let exported = write(&base, &chat, &messages, &options, &name, &|path| fs::read(path), &mut |_| {}, &|| false)
            .unwrap();
        let folder = &exported.folder;
        assert!(folder.file_name().unwrap().to_string_lossy().starts_with("ChatExport_"));
        assert_eq!(exported.main, folder.join("messages.html"));
        assert_eq!(exported.files, 3, "the video isn't wanted, the pdf is missing");

        let first = fs::read_to_string(folder.join("messages.html")).unwrap();
        assert!(first.contains("Alice &lt;3"));
        assert!(first.contains("href=\"files/notes.txt\""));
        assert!(first.contains("href=\"files/notes%20(1).txt\""));
        assert!(first.contains("<img class=\"photo\" src=\"photos/photo_1@"));
        assert!(first.contains(Skip::FileType.html()));
        assert!(first.contains(Skip::Unavailable.html()));
        assert!(first.contains("href=\"messages2.html\">Next messages"));
        let second = fs::read_to_string(folder.join("messages2.html")).unwrap();
        assert!(second.contains("href=\"messages.html#go_to_message1\""));
        assert!(folder.join("css/style.css").exists());

        let json: Value =
            serde_json::from_slice(&fs::read(folder.join("result.json")).unwrap()).unwrap();
        assert_eq!(json["type"], "personal_chat");
        let first = &json["messages"][0];
        assert_eq!(first["from"], "Alice Liddell");
        assert!(first["photo"].as_str().unwrap().starts_with("photos/photo_1@"));
        assert_eq!(first["more_media"][0]["file"], "files/notes.txt");
        assert_eq!(first["reactions"][0]["count"], 1);
        assert_eq!(json["messages"][last]["reply_to_message_id"], 1);

        let cancelled = write(&base, &chat, &messages, &options, &name, &|path| fs::read(path), &mut |_| {}, &|| true);
        assert!(matches!(cancelled, Err(ExportError::Cancelled)));
        let left = fs::read_dir(&base).unwrap().count();
        assert_eq!(left, 2, "a cancelled export leaves nothing behind");
        fs::remove_dir_all(&base).unwrap();
    }
}
