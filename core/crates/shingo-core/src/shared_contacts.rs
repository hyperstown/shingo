//! Contacts shared in a message: the card Signal-Desktop's EmbeddedContact
//! shows (`ts/types/EmbeddedContact.std.ts`), and whom it lets us message
//! (`ts/util/sharedContact.std.ts`). Its photo is an attachment at
//! position -3.

use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::proto::backups;
use crate::messages::{ATTACHMENT_COLUMNS, Attachment, NewAttachment};
use crate::proto::data_message::contact;
use crate::store::{Result, Store};

/// Where a shared contact's photo is among its message's attachments.
pub const AVATAR_POSITION: i64 = -3;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SharedContact {
    /// Signal-Desktop's getDisplayName: the name, the nickname, or the
    /// organization.
    pub name: String,
    pub organization: Option<String>,
    pub numbers: Vec<Entry>,
    pub emails: Vec<Entry>,
    pub addresses: Vec<Entry>,
    /// Their account, which newer apps send along.
    pub aci: Option<String>,
    #[serde(skip_deserializing)]
    pub avatar: Option<Attachment>,
    /// The chat "Message" opens: theirs by ACI, or someone we know by one
    /// of the numbers; none when they aren't on Signal as far as we know.
    #[serde(skip_deserializing)]
    pub chat: Option<String>,
}

/// A number, email or address with what it is: "mobile", "work", or the
/// sharer's own label.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub value: String,
    pub label: String,
}

fn label(kind: &str, custom: &str) -> String {
    if custom.trim().is_empty() {
        kind.to_owned()
    } else {
        custom.trim().to_owned()
    }
}

/// The name from its parts, like Signal-Desktop's getDisplayName.
fn display_name(parts: [&str; 5], nickname: &str, organization: &str) -> String {
    let full = parts
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    [full, nickname.trim().to_owned(), organization.trim().to_owned()]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "Unknown contact".to_owned())
}

/// An address on lines, the empty parts left out.
fn address_lines(parts: [&str; 7]) -> String {
    let [street, pobox, neighborhood, city, region, postcode, country] = parts;
    let pobox = (!pobox.trim().is_empty()).then(|| format!("PO Box {}", pobox.trim()));
    let place = [city, region, postcode]
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    [
        Some(street.trim().to_owned()),
        pobox,
        Some(neighborhood.trim().to_owned()),
        Some(place),
        Some(country.trim().to_owned()),
    ]
    .into_iter()
    .flatten()
    .filter(|line| !line.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

impl SharedContact {
    pub fn from_proto(contact: &crate::proto::data_message::Contact) -> Self {
        let name = contact.name.clone().unwrap_or_default();
        let phone_kind = |kind: contact::phone::Type| match kind {
            contact::phone::Type::Home => "home",
            contact::phone::Type::Mobile => "mobile",
            contact::phone::Type::Work => "work",
            contact::phone::Type::Custom => "phone",
        };
        let email_kind = |kind: contact::email::Type| match kind {
            contact::email::Type::Home => "home",
            contact::email::Type::Mobile => "mobile",
            contact::email::Type::Work => "work",
            contact::email::Type::Custom => "email",
        };
        let address_kind = |kind: contact::postal_address::Type| match kind {
            contact::postal_address::Type::Home => "home",
            contact::postal_address::Type::Work => "work",
            contact::postal_address::Type::Custom => "address",
        };
        Self {
            name: display_name(
                [
                    name.prefix(),
                    name.given_name(),
                    name.middle_name(),
                    name.family_name(),
                    name.suffix(),
                ],
                name.nickname(),
                contact.organization(),
            ),
            organization: contact
                .organization
                .clone()
                .filter(|organization| !organization.trim().is_empty()),
            numbers: contact
                .number
                .iter()
                .filter(|number| !number.value().trim().is_empty())
                .map(|number| Entry {
                    value: number.value().trim().to_owned(),
                    label: label(phone_kind(number.r#type()), number.label()),
                })
                .collect(),
            emails: contact
                .email
                .iter()
                .filter(|email| !email.value().trim().is_empty())
                .map(|email| Entry {
                    value: email.value().trim().to_owned(),
                    label: label(email_kind(email.r#type()), email.label()),
                })
                .collect(),
            addresses: contact
                .address
                .iter()
                .map(|address| Entry {
                    value: address_lines([
                        address.street(),
                        address.pobox(),
                        address.neighborhood(),
                        address.city(),
                        address.region(),
                        address.postcode(),
                        address.country(),
                    ]),
                    label: label(address_kind(address.r#type()), address.label()),
                })
                .filter(|address| !address.value.is_empty())
                .collect(),
            aci: contact
                .aci_binary
                .as_deref()
                .and_then(libsignal_core::Aci::parse_from_service_id_binary)
                .map(|aci| aci.service_id_string()),
            avatar: None,
            chat: None,
        }
    }

    /// One from the phone's message history, Signal-Desktop's
    /// `#fromContactAttachment`.
    pub fn from_backup(contact: &backups::ContactAttachment) -> Self {
        use backups::contact_attachment::{email, phone, postal_address};
        let name = contact.name.clone().unwrap_or_default();
        let phone_kind = |kind: i32| match phone::Type::try_from(kind) {
            Ok(phone::Type::Home) => "home",
            Ok(phone::Type::Mobile) => "mobile",
            Ok(phone::Type::Work) => "work",
            _ => "phone",
        };
        let email_kind = |kind: i32| match email::Type::try_from(kind) {
            Ok(email::Type::Home) => "home",
            Ok(email::Type::Mobile) => "mobile",
            Ok(email::Type::Work) => "work",
            _ => "email",
        };
        let address_kind = |kind: i32| match postal_address::Type::try_from(kind) {
            Ok(postal_address::Type::Home) => "home",
            Ok(postal_address::Type::Work) => "work",
            _ => "address",
        };
        Self {
            name: display_name(
                [
                    &name.prefix,
                    &name.given_name,
                    &name.middle_name,
                    &name.family_name,
                    &name.suffix,
                ],
                &name.nickname,
                &contact.organization,
            ),
            organization: Some(contact.organization.clone())
                .filter(|organization| !organization.trim().is_empty()),
            numbers: contact
                .number
                .iter()
                .filter(|number| !number.value.trim().is_empty())
                .map(|number| Entry {
                    value: number.value.trim().to_owned(),
                    label: label(phone_kind(number.r#type), &number.label),
                })
                .collect(),
            emails: contact
                .email
                .iter()
                .filter(|email| !email.value.trim().is_empty())
                .map(|email| Entry {
                    value: email.value.trim().to_owned(),
                    label: label(email_kind(email.r#type), &email.label),
                })
                .collect(),
            addresses: contact
                .address
                .iter()
                .map(|address| Entry {
                    value: address_lines([
                        &address.street,
                        &address.pobox,
                        &address.neighborhood,
                        &address.city,
                        &address.region,
                        &address.postcode,
                        &address.country,
                    ]),
                    label: label(address_kind(address.r#type), &address.label),
                })
                .filter(|address| !address.value.is_empty())
                .collect(),
            aci: libsignal_core::Aci::parse_from_service_id_binary(&contact.aci)
                .map(|aci| aci.service_id_string()),
            avatar: None,
            chat: None,
        }
    }
}

impl Store {
    /// Makes the message a shared contact, with its photo to download.
    pub fn insert_shared_contact(
        &self,
        message_id: i64,
        contact: &SharedContact,
        avatar: Option<&NewAttachment>,
    ) -> Result<()> {
        let connection = self.connection();
        connection.execute(
            "INSERT OR REPLACE INTO shared_contacts (message_id, data) VALUES (?1, ?2)",
            params![message_id, serde_json::to_string(contact)?],
        )?;
        if let Some(avatar) = avatar {
            crate::messages::insert_attachment_row(
                &connection,
                message_id,
                AVATAR_POSITION,
                avatar,
            )?;
        }
        Ok(())
    }

    pub(crate) fn shared_contact_of(
        &self,
        connection: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Option<SharedContact>> {
        let data: Option<String> = connection
            .prepare_cached("SELECT data FROM shared_contacts WHERE message_id = ?1")?
            .query_row([message_id], |row| row.get(0))
            .optional()?;
        let Some(mut contact) = data
            .and_then(|data| serde_json::from_str::<SharedContact>(&data).ok())
        else {
            return Ok(None);
        };
        contact.avatar = connection
            .prepare_cached(&format!(
                "SELECT {ATTACHMENT_COLUMNS} FROM attachments a
                 WHERE a.message_id = ?1 AND a.position = {AVATAR_POSITION}"
            ))?
            .query_row([message_id], |row| self.attachment_from_row(row, 0))
            .optional()?;
        contact.chat = match &contact.aci {
            Some(aci) => Some(aci.clone()),
            None => {
                let mut statement = connection.prepare_cached(
                    "SELECT id FROM conversations WHERE e164 = ?1 AND kind = 0 AND id != ?2",
                )?;
                let mut found = None;
                for number in &contact.numbers {
                    found = statement
                        .query_row(params![number.value, self.local_aci()], |row| row.get(0))
                        .optional()?;
                    if found.is_some() {
                        break;
                    }
                }
                found
            }
        };
        Ok(Some(contact))
    }

    /// Makes the chat with a shared contact's ACI as "Message" opens it,
    /// known by the name the sharer gave them until we see their profile,
    /// like Signal-Desktop's `lookupOrCreateConversationIdForSharedContact`.
    pub fn remember_shared_contact(&self, contact: &SharedContact) -> Result<()> {
        let Some(aci) = &contact.aci else {
            return Ok(());
        };
        if *aci == self.local_aci() {
            return Ok(());
        }
        self.ensure_conversation(aci, crate::messages::ConversationKind::Direct)?;
        self.set_profile_name_if_unknown(aci, &contact.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ConversationKind, MessageStatus, NewMessage};
    use crate::proto::data_message::Contact;

    #[test]
    fn contacts_keep_their_card_and_find_a_chat() {
        let contact = Contact {
            name: Some(contact::Name {
                given_name: Some("Dana".into()),
                family_name: Some("Scully".into()),
                ..Default::default()
            }),
            number: vec![
                contact::Phone {
                    value: Some(" +15550000123 ".into()),
                    r#type: Some(contact::phone::Type::Mobile.into()),
                    label: None,
                },
                contact::Phone {
                    value: Some("+15550000199".into()),
                    r#type: Some(contact::phone::Type::Custom.into()),
                    label: Some("Lab".into()),
                },
            ],
            address: vec![contact::PostalAddress {
                street: Some("1 Main St".into()),
                city: Some("Springfield".into()),
                postcode: Some("12345".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let shared = SharedContact::from_proto(&contact);
        assert_eq!(shared.name, "Dana Scully");
        assert_eq!(shared.numbers[0].value, "+15550000123");
        assert_eq!(shared.numbers[0].label, "mobile");
        assert_eq!(shared.numbers[1].label, "Lab");
        assert_eq!(shared.addresses[0].value, "1 Main St\nSpringfield 12345");
        assert_eq!(
            SharedContact::from_proto(&Contact::default()).name,
            "Unknown contact"
        );

        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let message = store
            .insert_message(&NewMessage {
                conversation_id: "them",
                author: "them",
                author_device: 1,
                sent_at: 100,
                received_at: 101,
                outgoing: false,
                body: "Dana Scully",
                status: MessageStatus::Delivered,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })
            .unwrap()
            .unwrap();
        store.insert_shared_contact(message.id, &shared, None).unwrap();
        let loaded = || store.message(message.id).unwrap().unwrap().contact.unwrap();
        assert_eq!(loaded().chat, None);
        // Someone we know by one of the numbers can be messaged.
        store.ensure_conversation("dana", ConversationKind::Direct).unwrap();
        store.set_conversation_e164("dana", "+15550000123").unwrap();
        assert_eq!(loaded().chat.as_deref(), Some("dana"));
        assert_eq!(loaded().name, "Dana Scully");
    }
}
