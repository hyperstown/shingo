//! Messages with something Shingo can't show yet: shared contacts,
//! payments, donations, view-once media, polls Signal-Desktop would turn
//! down and whatever a newer Signal sends. Rather than dropping them, Shingo stores a message that
//! says what came, with what can be read of it, and points to the phone
//! in italics. The texts follow Signal-Desktop's
//! (`icu:Poll--preview`, `icu:message--donation--unopened--label`,
//! `icu:message--getDescription--disappearing-photo`,
//! `icu:Message--unsupported-message`).

use crate::proto;
use crate::text::{BodyRange, TextStyle};

/// A message's text in place of what it had.
pub struct Notice {
    pub body: String,
    pub ranges: Vec<BodyRange>,
}

impl Notice {
    /// `title`, the lines that can be read, then `hint` in italics.
    fn new(title: &str, lines: impl IntoIterator<Item = String>, hint: &str) -> Self {
        let mut body = title.to_owned();
        for line in lines {
            body.push('\n');
            body.push_str(&line);
        }
        body.push('\n');
        let start = body.encode_utf16().count() as u32;
        body.push_str(hint);
        let ranges = vec![BodyRange {
            start,
            length: hint.encode_utf16().count() as u32,
            mention: None,
            style: Some(TextStyle::Italic),
        }];
        Self { body, ranges }
    }
}

/// The protocol version this client understands,
/// `DataMessage.ProtocolVersion.CURRENT`, which prost leaves out as an
/// alias of the newest one.
const PROTOCOL_VERSION: u32 = proto::data_message::ProtocolVersion::Polls as u32;

/// What a received message has that we can't show, if anything.
pub fn of_message(message: &proto::DataMessage, outgoing: bool) -> Option<Notice> {
    if message.required_protocol_version() > PROTOCOL_VERSION {
        return Some(newer_feature());
    } else if message.is_view_once() {
        let first = message.attachments.first();
        return Some(view_once(first.and_then(|first| first.content_type.as_deref())));
    } else if let Some(poll) = message
        .poll_create
        .as_ref()
        .filter(|poll| crate::polls::NewPoll::from_proto(poll).is_none())
    {
        // One Signal-Desktop would turn down still leaves a trace.
        return Some(poll_notice(poll.question(), poll.options.iter().map(String::as_str)));
    } else if let Some(contact) = message.contact.first() {
        let name = contact.name.clone().unwrap_or_default();
        return Some(contact_notice(
            [
                name.prefix(),
                name.given_name(),
                name.middle_name(),
                name.family_name(),
                name.suffix(),
            ],
            name.nickname(),
            contact.organization(),
            contact
                .number
                .iter()
                .map(|number| number.value())
                .chain(contact.email.iter().map(|email| email.value())),
        ));
    } else if let Some(payment) = &message.payment {
        return Some(payment_notice(payment));
    } else if message.gift_badge.is_some() {
        return Some(donation(outgoing));
    }
    None
}

fn newer_feature() -> Notice {
    Notice::new(
        "Unsupported message",
        [],
        "It uses a newer Signal feature than Shingo has; open it on your phone.",
    )
}

/// A photo, video or other file that can be viewed only once.
pub fn view_once(content_type: Option<&str>) -> Notice {
    let title = match content_type.unwrap_or_default() {
        image if image.starts_with("image/") => "View-once photo",
        video if video.starts_with("video/") => "View-once video",
        _ => "View-once media",
    };
    Notice::new(title, [], "Shingo can't open view-once media yet; open it on your phone.")
}

pub fn poll_notice<'a>(question: &str, options: impl IntoIterator<Item = &'a str>) -> Notice {
    Notice::new(
        &format!("Poll: {question}"),
        options.into_iter().map(|option| format!("• {option}")),
        "Shingo can't show polls yet; vote on your phone.",
    )
}

/// A shared contact: its name, like Signal-Desktop's `getDisplayName`,
/// then its numbers and addresses.
pub fn contact_notice<'a>(
    name: [&str; 5],
    nickname: &str,
    organization: &str,
    values: impl IntoIterator<Item = &'a str>,
) -> Notice {
    let name = [full_name(name), nickname.trim().to_owned(), organization.trim().to_owned()]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "Unnamed".to_owned());
    Notice::new(
        &format!("Contact: {name}"),
        values
            .into_iter()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        "Shingo can't show shared contacts yet; open it on your phone to save it.",
    )
}

/// A name from its parts, the empty ones left out.
fn full_name(parts: [&str; 5]) -> String {
    parts
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn payment_notice(message: &proto::data_message::Payment) -> Notice {
    use proto::data_message::payment::{Item, activation};
    match &message.item {
        Some(Item::Activation(activation)) => Notice::new(
            match activation.r#type() {
                activation::Type::Request => "Request to activate payments",
                activation::Type::Activated => "Payments activated",
            },
            [],
            "Shingo doesn't support payments; open it on your phone.",
        ),
        Some(Item::Notification(notification)) => {
            payment(notification.note.as_deref())
        }
        None => payment(None),
    }
}

/// A payment, with the note it came with.
pub fn payment(note: Option<&str>) -> Notice {
    Notice::new(
        "Payment",
        note.filter(|note| !note.is_empty()).map(str::to_owned),
        "Shingo doesn't support payments; open it on your phone.",
    )
}

/// A donation to Signal made for someone, `icu:message--donation--*`.
pub fn donation(outgoing: bool) -> Notice {
    if outgoing {
        Notice::new(
            "Donation",
            [],
            "You donated to Signal on their behalf; open it on your phone to see it.",
        )
    } else {
        Notice::new(
            "Donation",
            [],
            "A donation to Signal on your behalf; open it on your phone to redeem it.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_say_what_came_and_point_to_the_phone() {
        let notice = poll_notice("Lunch?", ["Pizza", "Sushi"]);
        assert_eq!(
            notice.body,
            "Poll: Lunch?\n• Pizza\n• Sushi\nShingo can't show polls yet; vote on your phone."
        );
        let hint = &notice.ranges[0];
        let units: Vec<u16> = notice.body.encode_utf16().collect();
        assert_eq!(
            String::from_utf16_lossy(&units[hint.start as usize..][..hint.length as usize]),
            "Shingo can't show polls yet; vote on your phone."
        );
        assert_eq!(hint.style, Some(TextStyle::Italic));
    }

    #[test]
    fn received_messages_are_described() {
        let mut message = proto::DataMessage {
            is_view_once: Some(true),
            attachments: vec![proto::AttachmentPointer {
                content_type: Some("video/mp4".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(of_message(&message, false).unwrap().body.starts_with("View-once video\n"));

        message.is_view_once = None;
        assert!(of_message(&message, false).is_none());

        message.required_protocol_version = Some(PROTOCOL_VERSION + 1);
        assert!(of_message(&message, false).unwrap().body.starts_with("Unsupported message\n"));

        let contact = proto::DataMessage {
            contact: vec![proto::data_message::Contact {
                name: Some(proto::data_message::contact::Name {
                    given_name: Some("Jane".into()),
                    family_name: Some("Doe".into()),
                    ..Default::default()
                }),
                number: vec![proto::data_message::contact::Phone {
                    value: Some("+15550001111".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(
            of_message(&contact, false)
                .unwrap()
                .body
                .starts_with("Contact: Jane Doe\n+15550001111\n")
        );
    }
}
