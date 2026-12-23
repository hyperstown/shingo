//! Formatting and mentions in message text. Signal sends them as ranges
//! over the body, in UTF-16 code units; a mention covers a U+FFFC
//! placeholder that apps show as "@Name". Mirrors Signal-Desktop's
//! `ts/types/BodyRange.std.ts`.

use libsignal_core::Aci;
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::proto;

/// What chat list previews and notifications show for hidden text.
pub const SPOILER_PLACEHOLDER: &str = "\u{25A0}\u{25A0}\u{25A0}\u{25A0}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    Bold,
    Italic,
    Spoiler,
    Strikethrough,
    Monospace,
}

/// A style or a mention over part of the body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyRange {
    pub start: u32,
    pub length: u32,
    /// The mentioned person's ACI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<TextStyle>,
}

impl BodyRange {
    pub fn from_proto(range: &proto::BodyRange) -> Option<Self> {
        use proto::body_range::{AssociatedValue, Style};
        let (mention, style) = match range.associated_value.as_ref()? {
            AssociatedValue::MentionAci(aci) => (
                Some(Aci::parse_from_service_id_string(aci)?.service_id_string()),
                None,
            ),
            AssociatedValue::MentionAciBinary(bytes) => (
                Some(
                    Aci::from_uuid_bytes(<[u8; 16]>::try_from(bytes.as_slice()).ok()?)
                        .service_id_string(),
                ),
                None,
            ),
            AssociatedValue::Style(style) => {
                let style = match Style::try_from(*style).ok()? {
                    Style::None => return None,
                    Style::Bold => TextStyle::Bold,
                    Style::Italic => TextStyle::Italic,
                    Style::Spoiler => TextStyle::Spoiler,
                    Style::Strikethrough => TextStyle::Strikethrough,
                    Style::Monospace => TextStyle::Monospace,
                };
                (None, Some(style))
            }
        };
        Some(Self {
            start: range.start?,
            length: range.length?,
            mention,
            style,
        })
    }

    pub fn to_proto(&self) -> proto::BodyRange {
        use proto::body_range::{AssociatedValue, Style};
        let value = match (&self.mention, self.style) {
            (Some(aci), _) => AssociatedValue::MentionAci(aci.clone()),
            (None, Some(style)) => AssociatedValue::Style(
                match style {
                    TextStyle::Bold => Style::Bold,
                    TextStyle::Italic => Style::Italic,
                    TextStyle::Spoiler => Style::Spoiler,
                    TextStyle::Strikethrough => Style::Strikethrough,
                    TextStyle::Monospace => Style::Monospace,
                }
                .into(),
            ),
            (None, None) => AssociatedValue::Style(Style::None.into()),
        };
        proto::BodyRange {
            start: Some(self.start),
            length: Some(self.length),
            associated_value: Some(value),
        }
    }
}

/// The ranges of a message we can use, dropping ones outside the body.
pub fn ranges_of(body: &str, ranges: &[proto::BodyRange]) -> Vec<BodyRange> {
    fitting(body, all_ranges(ranges))
}

/// The ranges of a message whose full text comes as a long text: they
/// may reach past the body we have until then.
pub fn all_ranges(ranges: &[proto::BodyRange]) -> Vec<BodyRange> {
    ranges.iter().filter_map(BodyRange::from_proto).collect()
}

/// The ranges that are inside the body.
pub fn fitting(body: &str, ranges: Vec<BodyRange>) -> Vec<BodyRange> {
    let length = body.encode_utf16().count() as u64;
    ranges
        .into_iter()
        .filter(|range| u64::from(range.start) + u64::from(range.length) <= length)
        .collect()
}

/// The body as plain text: mentions as "@Name" (from `name`), spoilers
/// hidden, for chat list previews and quotes.
pub fn plain(body: &str, ranges: &[BodyRange], name: impl Fn(&str) -> String) -> String {
    replaced(body, ranges, |mention| match mention {
        Some(aci) => format!("@{}", name(aci)),
        None => SPOILER_PLACEHOLDER.to_owned(),
    })
}

/// The body without mentions and spoilers.
pub fn searchable(body: &str, ranges: &[BodyRange]) -> String {
    replaced(body, ranges, |_| " ".to_owned())
}

/// The body with other text for mentions, given who, and spoilers.
fn replaced(
    body: &str,
    ranges: &[BodyRange],
    text: impl Fn(Option<&str>) -> String,
) -> String {
    let mut replacements: Vec<(usize, usize, String)> = ranges
        .iter()
        .filter(|range| range.mention.is_some() || range.style == Some(TextStyle::Spoiler))
        .map(|range| {
            let text = text(range.mention.as_deref());
            (range.start as usize, range.length as usize, text)
        })
        .collect();
    if replacements.is_empty() {
        return body.to_owned();
    }
    let units: Vec<u16> = body.encode_utf16().collect();
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut result = String::new();
    let mut position = 0;
    for (start, length, text) in replacements {
        if start < position || start + length > units.len() {
            continue;
        }
        result.push_str(&String::from_utf16_lossy(&units[position..start]));
        result.push_str(&text);
        position = start + length;
    }
    result.push_str(&String::from_utf16_lossy(&units[position..]));
    result
}

/// Whether a reaction is an emoji and not text: one character as people see
/// it, from where Unicode has its emoji. Signal-Desktop looks for it in its
/// table of them (`Emoji.isEmoji`).
pub fn is_emoji(text: &str) -> bool {
    let mut characters = text.graphemes(true);
    characters.next().is_some()
        && characters.next().is_none()
        && text.chars().any(is_emoji_character)
}

/// Whether it's from where Unicode has its emoji.
pub fn is_emoji_character(character: char) -> bool {
    matches!(
        character,
        '\u{a9}' | '\u{ae}' | '\u{203c}' | '\u{2049}' | '\u{20e3}' | '\u{2122}'
            | '\u{2139}' | '\u{2190}'..='\u{21ff}' | '\u{2300}'..='\u{23ff}'
            | '\u{24c2}' | '\u{25a0}'..='\u{27bf}' | '\u{2900}'..='\u{297f}'
            | '\u{2b00}'..='\u{2bff}' | '\u{3030}' | '\u{303d}' | '\u{3297}'
            | '\u{3299}' | '\u{1f000}'..='\u{1faff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactions_are_emoji() {
        for emoji in ["👍", "❤", "❤️", "👨‍👩‍👧", "🏴󠁧󠁢󠁳󠁣󠁴󠁿", "🇵🇱", "1️⃣", "🙏🏽", "‼️", "Ⓜ️"] {
            assert!(is_emoji(emoji), "{emoji}");
        }
        for text in ["", "ok", "1", "👍👍", "👍 ok", "あ", "\n"] {
            assert!(!is_emoji(text), "{text}");
        }
    }

    const ALICE: &str = "00000000-0000-4000-8000-0000000000a1";

    #[test]
    fn mentions_and_spoilers_read_as_text() {
        let body = "Hi \u{FFFC}, the answer is 42 \u{1F600}!";
        let ranges = [
            BodyRange {
                start: 3,
                length: 1,
                mention: Some(ALICE.into()),
                style: None,
            },
            BodyRange {
                start: 20,
                length: 2,
                mention: None,
                style: Some(TextStyle::Spoiler),
            },
            BodyRange {
                start: 0,
                length: 2,
                mention: None,
                style: Some(TextStyle::Bold),
            },
        ];
        let name = |id: &str| if id == ALICE { "Alice".to_owned() } else { "?".to_owned() };
        assert_eq!(
            plain(body, &ranges, name),
            format!("Hi @Alice, the answer is {SPOILER_PLACEHOLDER} \u{1F600}!")
        );
    }

    #[test]
    fn ranges_round_trip_and_stay_inside_the_body() {
        let ranges = [
            BodyRange {
                start: 0,
                length: 1,
                mention: Some(ALICE.into()),
                style: None,
            },
            BodyRange {
                start: 2,
                length: 3,
                mention: None,
                style: Some(TextStyle::Monospace),
            },
        ];
        let protos: Vec<_> = ranges.iter().map(BodyRange::to_proto).collect();
        assert_eq!(ranges_of("\u{FFFC} abc", &protos), ranges);
        assert_eq!(ranges_of("\u{FFFC} a", &protos), ranges[..1]);
    }
}
