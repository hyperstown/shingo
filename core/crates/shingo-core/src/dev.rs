//! Developer helpers: a database with sample chats for working on the UI
//! without a linked phone. Run with `SHINGO_OFFLINE=1` so the app doesn't
//! try to log in with the fake account.

use std::path::Path;

use libsignal_core::Aci;
use libsignal_protocol::IdentityKeyPair;
use prost::Message as _;

use crate::account::Account;
use crate::groups::{self, GroupChange, GroupState, GroupUpdate, Member};
use crate::link_previews::NewLinkPreview;
use crate::proto;
use crate::messages::{
    AttachmentKind, AttachmentState, ConversationKind, MessageStatus, NewAttachment, NewMessage,
};
use crate::safety::VerifiedState;
use crate::text::{BodyRange, TextStyle};
use crate::store::{Store, StoreError};
use crate::unlinking::Former;

const HOUR: u64 = 60 * 60 * 1000;
const US: &str = "00000000-0000-4000-8000-000000000001";
const MINUTE: u64 = 60 * 1000;

/// A sample picture from `dev/`, all public domain or CC0, with where
/// each came from in `dev/SOURCES.md`.
struct Picture {
    name: &'static str,
    bytes: &'static [u8],
}

macro_rules! picture {
    ($name:literal) => {
        Picture {
            name: $name,
            bytes: include_bytes!(concat!("../dev/", $name)),
        }
    };
}

const HUT_MEADOW: Picture = picture!("hut-meadow.jpg");
const ALPINE_HUT_EVENING: Picture = picture!("alpine-hut-evening.jpg");
const REFUGE: Picture = picture!("refuge.jpg");
const GLACIER_SUNRISE: Picture = picture!("glacier-sunrise.jpg");
const MORE_PHOTOS: [Picture; 9] = [
    picture!("peyto-lake.jpg"),
    picture!("aoraki-sunrise.jpg"),
    picture!("cabins.jpg"),
    picture!("climbing.jpg"),
    picture!("seiser-alm.jpg"),
    picture!("still-waters.jpg"),
    picture!("quiet-cabin.jpg"),
    picture!("habert-snow.jpg"),
    picture!("glacier-sunrise.jpg"),
];
const GINGER_CAT: Picture = picture!("avatar-ginger-cat.jpg");
const BLUE_EYED_CAT: Picture = picture!("avatar-blue-eyed-cat.jpg");
const STICKER: Picture = picture!("sticker.webp");

impl Picture {
    /// Width and height, from the JPEG's frame header or the WebP's
    /// extended header.
    fn size(&self) -> (u32, u32) {
        let bytes = self.bytes;
        if bytes.starts_with(b"RIFF") && &bytes[12..16] == b"VP8X" {
            let u24 = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], 0]) + 1;
            return (u24(24), u24(27));
        }
        let mut at = 2;
        while at + 9 < bytes.len() {
            let marker = bytes[at + 1];
            if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
                let height = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]);
                let width = u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]);
                return (width.into(), height.into());
            }
            at += 2 + u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        }
        panic!("no size in {}", self.name);
    }

    fn content_type(&self) -> &'static str {
        if self.name.ends_with(".webp") {
            "image/webp"
        } else {
            "image/jpeg"
        }
    }

    /// Written among the attachments, returning its name there.
    fn write(&self, store: &Store) -> Result<String, StoreError> {
        store.write_file("attachments", &format!("dev-{}", self.name), self.bytes)
    }

    /// An image attachment of it, downloaded.
    fn attachment(&self, store: &Store) -> Result<NewAttachment, StoreError> {
        let (width, height) = self.size();
        Ok(NewAttachment {
            kind: AttachmentKind::Image,
            content_type: self.content_type().into(),
            file_name: None,
            size: self.bytes.len() as u64,
            width,
            height,
            blur_hash: None,
            pointer: Some(vec![0]),
            plaintext_hash: None,
            file: Some(self.write(store)?),
            state: AttachmentState::Ready,
            waveform: None,
            duration: None,
        })
    }
}

/// With `unlinked`, the phone took the device off the account since.
pub fn seed(data_dir: &Path, unlinked: bool) -> Result<(), StoreError> {
    let store = open(data_dir)?;
    let us = seed_account(&store)?;
    store.set_local_aci(us);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after 1970")
        .as_millis() as u64;
    let chats: [(&str, &str, &[(bool, u64, &str, MessageStatus)]); 4] = [
        (
            "00000000-0000-4000-8000-0000000000a1",
            "Alice Liddell",
            &[
                (false, 26 * HOUR, "Are we still on for tomorrow?", MessageStatus::Delivered),
                (true, 26 * HOUR - 2 * MINUTE, "Yes! 10am at the usual place \u{2615}", MessageStatus::Read),
                (false, 40 * MINUTE, "Running a bit late, sorry", MessageStatus::Delivered),
                (false, 39 * MINUTE, "Ten minutes max", MessageStatus::Delivered),
                (true, 30 * MINUTE, "No worries, I just got here too.", MessageStatus::Read),
                (
                    true,
                    29 * MINUTE,
                    "Also, did you get a chance to look at the draft? I rewrote the second half and \
                     I think it reads much better now, but the ending still feels a little rushed.",
                    MessageStatus::Delivered,
                ),
                (true, 2 * MINUTE, "On my way \u{1F697}", MessageStatus::Sent),
                (true, 0, "Sending\u{2026}", MessageStatus::Sending),
            ],
        ),
        (
            "00000000-0000-4000-8000-0000000000b2",
            "Bob",
            &[
                (false, 3 * HOUR, "\u{1F44B}", MessageStatus::Delivered),
                (false, 3 * HOUR - MINUTE, "Check out this native client", MessageStatus::Delivered),
            ],
        ),
        (
            "00000000-0000-4000-8000-0000000000c3",
            "",
            &[(false, 5 * 24 * HOUR, "Hi, is this the right number?", MessageStatus::Delivered)],
        ),
        (
            "00000000-0000-4000-8000-0000000000d4",
            "Dana Scully",
            &[(true, 9 * 24 * HOUR, "This one failed to send", MessageStatus::Failed)],
        ),
    ];
    for (id, title, messages) in chats {
        store.ensure_conversation(id, ConversationKind::Direct)?;
        if title.is_empty() {
            store.set_conversation_e164(id, "+15550000123")?;
        } else {
            store.set_conversation_title(id, title)?;
            store.share_profile(id)?;
        }
        for &(outgoing, ago, body, status) in messages {
            store.insert_message(&NewMessage {
                conversation_id: id,
                author: if outgoing { us } else { id },
                author_device: 1,
                sent_at: now - ago,
                received_at: now - ago,
                outgoing,
                body,
                status,
                attachments: &[],
                quote: None,
                expire_timer: 0,
                expires_at: None,
                body_ranges: &[],
                link_preview: None,
            })?;
        }
    }
    let dana = "00000000-0000-4000-8000-0000000000d4";
    store.mark_read(dana, None)?;
    // It can be sent again.
    for message in store.messages(dana, None, 1)? {
        let data = proto::DataMessage {
            body: Some(message.body),
            ..Default::default()
        };
        store.queue_message(message.id, &data.encode_to_vec(), None, now)?;
        store.fail_queued(message.id)?;
    }
    store.set_archived("00000000-0000-4000-8000-0000000000c3", true)?;
    store.set_archived("00000000-0000-4000-8000-0000000000d4", true)?;
    let alice = "00000000-0000-4000-8000-0000000000a1";
    store.set_conversation_e164(alice, "+15550000142")?;
    store.apply_timer(alice, alice, 7 * 24 * 60 * 60, 2, now - 3 * MINUTE)?;
    let bob = "00000000-0000-4000-8000-0000000000b2";
    for (id, state) in [(alice, VerifiedState::Verified), (bob, VerifiedState::Unverified)] {
        let key = *IdentityKeyPair::generate(&mut rand::rng()).identity_key();
        store.apply_verified_elsewhere(id, &key, state, false, now)?;
    }
    store.insert_key_change_notices(bob, now - 20 * MINUTE)?;
    store.set_profile(
        alice,
        &crate::profiles::Profile {
            name: Some("Alice".into()),
            about: Some("Down the rabbit hole".into()),
            about_emoji: Some("\u{1F407}".into()),
            ..Default::default()
        },
        &[0; 32],
        now,
    )?;
    for message in store.messages(alice, None, 50)? {
        if message.body == "Ten minutes max" {
            store.mark_deleted(message.id)?;
        } else if message.body == "No worries, I just got here too." {
            store.edit_message(
                message.id,
                "No worries, I only just got here too.",
                &[],
                message.sent_at + MINUTE,
            )?;
            store.record_receipt(
                alice,
                message.sent_at + MINUTE,
                MessageStatus::Read,
                message.sent_at + 5 * MINUTE,
            )?;
        }
    }
    store.ensure_conversation(us, ConversationKind::Direct)?;
    store.put_item(
        crate::SELF_PROFILE_ITEM,
        &crate::SelfProfile {
            name: Some("Jamie Rivera".into()),
            given_name: Some("Jamie".into()),
            family_name: Some("Rivera".into()),
            about: Some("Climbing on weekends".into()),
            about_emoji: Some("\u{1F9D7}".into()),
        },
    )?;
    store.put_item(crate::storage::USERNAME_ITEM, &Some("jamie.42"))?;
    store.set_avatar(
        "00000000-0000-4000-8000-0000000000b2",
        Some(("dev/bob", GINGER_CAT.bytes)),
    )?;
    // Contacts we haven't written to yet.
    for (id, name, number) in [
        ("00000000-0000-4000-8000-0000000000f6", "Ellen Ripley", "+15550000166"),
        ("00000000-0000-4000-8000-0000000000a7", "Fox Mulder", "+15550000177"),
    ] {
        store.ensure_conversation(id, ConversationKind::Direct)?;
        store.set_contact_name(id, Some(name))?;
        store.set_conversation_e164(id, number)?;
    }
    seed_group(&store, us, now)?;
    seed_busy_group(&store, us, now)?;
    seed_ended_group(&store, us, now)?;
    seed_invitation(&store, us, now)?;
    seed_calls(&store, us, now)?;
    seed_media(&store, us, now)?;
    seed_replies(&store, us, now)?;
    seed_reactions(&store, us, now)?;
    seed_contacts(&store, us, now)?;
    seed_view_once(&store, us, now)?;
    seed_pins(&store, now)?;
    put_in_order(&store)?;
    read_answered(&store)?;
    if unlinked {
        let account = Account::load(&store)?.expect("seeded above");
        store.forget_device(&Former::from(&account))?;
    }
    Ok(())
}

/// The chats are filled topic by topic: this gives their messages the
/// order they were sent in, as if each had come then.
fn put_in_order(store: &Store) -> Result<(), StoreError> {
    let mut connection = store.connection();
    let transaction = connection.savepoint()?;
    transaction.execute_batch(
        "PRAGMA defer_foreign_keys = ON;
         CREATE TEMP TABLE places AS
            SELECT id AS old, ROW_NUMBER() OVER (ORDER BY sent_at, id) AS new FROM messages;
         CREATE INDEX temp.places_by_old ON places (old);",
    )?;
    let tables: Vec<String> = transaction
        .prepare(
            "SELECT t.name FROM sqlite_schema t JOIN pragma_table_info(t.name) c
             WHERE t.type = 'table' AND c.name = 'message_id'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut columns: Vec<_> = tables.iter().map(|table| (table.as_str(), "message_id")).collect();
    columns.push(("messages", "id"));
    for (table, id) in columns {
        // Through negative ids, as others still have the new ones.
        transaction.execute_batch(&format!(
            "UPDATE {table} SET {id} = -(SELECT new FROM places WHERE old = {table}.{id})
             WHERE {id} IS NOT NULL;
             UPDATE {table} SET {id} = -{id} WHERE {id} IS NOT NULL;"
        ))?;
    }
    transaction.execute_batch("DROP TABLE places")?;
    transaction.commit()?;
    Ok(())
}

/// What came before our newest message in a chat was read when we wrote it.
fn read_answered(store: &Store) -> Result<(), StoreError> {
    store.connection().execute(
        "UPDATE messages SET read = 1
         WHERE read = 0 AND id < (
            SELECT MAX(ours.id) FROM messages ours
            WHERE ours.conversation_id = messages.conversation_id
                AND ours.outgoing = 1 AND ours.kind = 0)",
        [],
    )?;
    Ok(())
}

/// A group that went on without us for a day: it opens at the first of
/// the messages we didn't read, with more of them than show at once.
fn seed_busy_group(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    const READ: usize = 130;
    const UNREAD: usize = 75;
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let carol = "00000000-0000-4000-8000-0000000000e5";
    let ellen = "00000000-0000-4000-8000-0000000000f6";
    let master_key = [3u8; 32];
    let secret = groups::secret_params(&master_key).expect("valid master key");
    let id = groups::conversation_id(&secret);
    store.ensure_group(&id, &master_key, 1)?;
    store.apply_group_state(
        &id,
        &GroupState {
            revision: 1,
            title: "Trail Crew".into(),
            members: [us, bob, carol, ellen]
                .map(|id| Member {
                    aci: Aci::parse_from_service_id_string(id).expect("valid ACI"),
                    admin: id == carol,
                    profile_key: [0; 32],
                })
                .into(),
            attributes_access: groups::Access::Member,
            members_access: groups::Access::Member,
            link_access: groups::Access::Nobody,
            ..Default::default()
        },
    )?;
    store.accept(&id)?;
    let lines = [
        (carol, "Morning! The bridge at the second creek is out again"),
        (bob, "Again? We fixed it in May"),
        (carol, "The storm took a tree down right on top of it"),
        (ellen, "I have a chainsaw and Thursday off"),
        (us, "I can bring the winch, but only after four"),
        (bob, "Let's not start the heavy part before everyone's there"),
        (carol, "Agreed. Ellen, can you clear the branches first?"),
        (ellen, "Sure"),
        (ellen, "How much of the railing is left?"),
        (
            carol,
            "About half of it. The posts on the far side look fine, but the ones on this side are \
             cracked at the base, so we should plan for replacing at least four of them",
        ),
        (bob, "I'll ask at the sawmill"),
        (us, "They close at noon on Wednesdays"),
        (bob, "\u{1F44D}"),
    ];
    let mut last = None;
    for index in 0..READ + UNREAD {
        // Each round has the lines from another one on.
        let (author, body) = lines[(index + index / lines.len() * 5) % lines.len()];
        let author = if index < READ || author != us { author } else { bob };
        let ago = (READ + UNREAD - index) as u64 * 11 * MINUTE;
        let message = store.insert_message(&NewMessage {
            conversation_id: &id,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
        if index + 1 == READ {
            last = message.map(|message| message.id);
        }
    }
    store.mark_read(&id, last)?;
    Ok(())
}

/// A group that did its job, so Bob ended it.
fn seed_ended_group(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let dana = "00000000-0000-4000-8000-0000000000d4";
    let master_key = [4u8; 32];
    let secret = groups::secret_params(&master_key).expect("valid master key");
    let id = groups::conversation_id(&secret);
    store.ensure_group(&id, &master_key, 1)?;
    store.apply_group_state(
        &id,
        &GroupState {
            revision: 1,
            title: "Concert Tickets".into(),
            members: [us, bob, dana]
                .map(|id| Member {
                    aci: Aci::parse_from_service_id_string(id).expect("valid ACI"),
                    admin: id == bob,
                    profile_key: [0; 32],
                })
                .into(),
            attributes_access: groups::Access::Member,
            members_access: groups::Access::Member,
            link_access: groups::Access::Nobody,
            ..Default::default()
        },
    )?;
    store.accept(&id)?;
    let messages = [
        (bob, 22 * HOUR, "Got all three, row 12 \u{1F3AB}"),
        (us, 21 * HOUR, "You're the best! I'll pay you back tonight"),
        (dana, 20 * HOUR, "Paid. See you at the entrance at seven"),
    ];
    for (author, ago, body) in messages {
        store.insert_message(&NewMessage {
            conversation_id: &id,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
    }
    if let Some(offer) = store.find_message(us, now - 21 * HOUR)? {
        store.set_reaction(offer.id, bob, Some("\u{1F44D}"), now - 21 * HOUR + MINUTE)?;
    }
    store.mark_read(&id, None)?;
    let end = GroupChange {
        actor: Some(bob.into()),
        revision: 2,
        updates: vec![GroupUpdate::Terminated],
    };
    store.follow_group_change(&id, &end)?;
    let ended = now - 19 * HOUR;
    if let Some(notice) = store.insert_group_change(&id, bob, 1, ended, ended, &end)? {
        store.mark_notice_unread(notice)?;
    }
    Ok(())
}

/// In the climbing group, Alice (an admin) pinned her welcome for good
/// and Bob's question for a day, and deleted a message of Bob's.
fn seed_pins(store: &Store, now: u64) -> Result<(), StoreError> {
    let alice = "00000000-0000-4000-8000-0000000000a1";
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let id = groups::conversation_id(&groups::secret_params(&[1u8; 32]).expect("valid master key"));
    let pins = [
        (alice, 2 * HOUR, 110 * MINUTE, None),
        (bob, 15 * MINUTE, 13 * MINUTE, Some(now + 24 * HOUR)),
    ];
    for (author, sent, ago, expires_at) in pins {
        let Some(message) = store.find_message(author, now - sent)? else {
            continue;
        };
        store.pin_message(message.id, &id, now - ago, expires_at)?;
        store.insert_group_change(
            &id,
            alice,
            1,
            now - ago,
            now - ago,
            &GroupChange {
                actor: Some(alice.to_owned()),
                revision: 0,
                updates: vec![GroupUpdate::Pinned {
                    target_author: author.to_owned(),
                    target_sent_at: now - sent,
                }],
            },
        )?;
    }
    if let Some(message) = store.find_message(bob, now - 14 * MINUTE)? {
        store.mark_deleted_by(message.id, alice)?;
    }
    Ok(())
}

/// View-once photos with Alice: one to open, one opened already, and one
/// of ours, erased as it was sent.
fn seed_view_once(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let alice = "00000000-0000-4000-8000-0000000000a1";
    let attachment = GLACIER_SUNRISE.attachment(store)?;
    for (author, ago, attachments, viewed) in [
        (alice, 6 * MINUTE, std::slice::from_ref(&attachment), false),
        (alice, 5 * MINUTE, &[][..], true),
        (us, 4 * MINUTE - 30 * 1000, &[][..], false),
    ] {
        let Some(message) = store.insert_message(&NewMessage {
            conversation_id: alice,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body: "",
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments,
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?
        else {
            continue;
        };
        store.mark_view_once(message.id)?;
        if viewed {
            store.mark_viewed(message.id)?;
        }
    }
    Ok(())
}

/// Contacts shared with Bob: one we know by their number, with a photo,
/// one who isn't on Signal, with an email and an address, and one on
/// Signal we have no chat with yet.
fn seed_contacts(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    use crate::shared_contacts::{Entry, SharedContact};
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let entry = |value: &str, label: &str| Entry {
        value: value.into(),
        label: label.into(),
    };
    let avatar = BLUE_EYED_CAT.attachment(store)?;
    let contacts = [
        (
            bob,
            8 * MINUTE,
            SharedContact {
                name: "Ellen Ripley".into(),
                numbers: vec![entry("+15550000166", "mobile")],
                ..Default::default()
            },
            Some(&avatar),
        ),
        (
            us,
            7 * MINUTE,
            SharedContact {
                name: "Hut Warden".into(),
                organization: Some("Alpine Club".into()),
                numbers: vec![entry("+15550000188", "work"), entry("+15550000189", "Radio")],
                emails: vec![entry("warden@example.org", "work")],
                addresses: vec![entry("Upper Hut\n12345 North Wall", "work")],
                ..Default::default()
            },
            None,
        ),
        (
            bob,
            6 * MINUTE,
            SharedContact {
                name: "Lena Novak".into(),
                numbers: vec![entry("+15550000199", "mobile")],
                aci: Some("00000000-0000-4000-8000-0000000000c9".into()),
                ..Default::default()
            },
            None,
        ),
    ];
    for (author, ago, contact, avatar) in contacts {
        let Some(message) = store.insert_message(&NewMessage {
            conversation_id: bob,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body: &contact.name,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?
        else {
            continue;
        };
        store.insert_shared_contact(message.id, &contact, avatar)?;
    }
    Ok(())
}

/// Calls with Bob: one we made that he answered, and one we missed.
fn seed_calls(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    use crate::call_history::{CallEvent, CallEventDetails, CallMode, CallType, Direction};
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let call = |call_id, kind, direction, event, ago, duration| CallEventDetails {
        call_id,
        peer_id: bob.to_owned(),
        ringer: Some(if direction == Direction::Outgoing { us } else { bob }.to_owned()),
        mode: CallMode::Direct,
        kind,
        direction,
        timestamp: now - ago,
        event,
        duration,
    };
    for event in [
        call(101, CallType::Audio, Direction::Outgoing, CallEvent::Started, 150 * MINUTE, None),
        call(
            101,
            CallType::Audio,
            Direction::Outgoing,
            CallEvent::Accepted,
            150 * MINUTE,
            Some(151 * 1000),
        ),
        call(102, CallType::Video, Direction::Incoming, CallEvent::Ringing, 10 * MINUTE, None),
        call(102, CallType::Video, Direction::Incoming, CallEvent::RemoteHangup, 10 * MINUTE, None),
    ] {
        store.apply_call_event(&event)?;
    }
    Ok(())
}

fn open(data_dir: &Path) -> Result<Store, StoreError> {
    std::fs::create_dir_all(data_dir).expect("data directory");
    let database = data_dir.join("shingo.db");
    // Sample data keeps its key next to it, not in a keychain.
    let key = crate::database_key::load_or_create(
        data_dir,
        crate::store::is_encrypted(&database)?,
        false,
    )
    .map_err(|error| StoreError::Io(std::io::Error::other(error.to_string())))?;
    let store = Store::open(&database, &key)?;
    crate::transfer::discard(&store)?;
    store.clear()?;
    Ok(store)
}

fn seed_account(store: &Store) -> Result<&'static str, StoreError> {
    let identity = IdentityKeyPair::generate(&mut rand::rng());
    Account {
        aci: US.into(),
        pni: None,
        number: Some("+15550000001".into()),
        device_id: 2,
        device_name: "dev".into(),
        password: "dev".into(),
        registration_id: 1,
        pni_registration_id: None,
        aci_identity: identity.serialize().into_vec(),
        pni_identity: None,
        profile_key: vec![0; 32],
        master_key: Some(vec![0; 32]),
        account_entropy_pool: None,
        media_root_backup_key: None,
        auth_credential_salt: None,
        read_receipts: true,
    }
    .save(store)?;
    crate::account::set_link_previews(store, true)?;
    Ok(US)
}

/// A freshly linked account whose phone sends its messages: imported at
/// startup from an archive that's downloaded already, or with `waiting`
/// one the phone is still making, which offline takes forever.
pub fn seed_transfer(data_dir: &Path, waiting: bool) -> Result<(), StoreError> {
    let store = open(data_dir)?;
    let us = seed_account(&store)?;
    let aci = Aci::parse_from_service_id_string(us).expect("valid ACI");
    crate::transfer::seed(&store, &aci, waiting, crate::messages::now_millis())
}

fn seed_reactions(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let heart = "\u{2764}\u{FE0F}";
    let alice = "00000000-0000-4000-8000-0000000000a1";
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let carol = "00000000-0000-4000-8000-0000000000e5";
    let group = groups::conversation_id(&groups::secret_params(&[1u8; 32]).expect("valid master key"));
    for message in store.messages(&group, None, 50)? {
        if message.body == "Same here, I can drive two people" {
            store.set_reaction(message.id, alice, Some(heart), now - 70 * MINUTE)?;
            store.set_reaction(message.id, carol, Some(heart), now - 65 * MINUTE)?;
            store.set_reaction(message.id, bob, Some("\u{1F44D}"), now - 60 * MINUTE)?;
        }
    }
    for message in store.messages(bob, None, 50)? {
        if message.body == "Near the hut, the sunrise was unreal" {
            store.set_reaction(message.id, us, Some("\u{1F62E}"), now)?;
        }
    }
    Ok(())
}

/// Replies to a text message and to a photo.
fn seed_replies(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let messages = store.messages(bob, None, 50)?;
    let photo = messages
        .iter()
        .find(|message| message.body.is_empty() && !message.attachments.is_empty() && !message.outgoing);
    let native = messages
        .iter()
        .find(|message| message.body == "Check out this native client");
    let replies = [
        (native, us, 3, "It looks just like Telegram!"),
        (photo, us, 2, "Wow, where is that?"),
        (photo, bob, 1, "Near the hut, the sunrise was unreal"),
    ];
    for (quoted, author, minutes, body) in replies {
        let Some(quoted) = quoted else {
            continue;
        };
        let quote = store.quote_of(quoted.id)?;
        store.insert_message(&NewMessage {
            conversation_id: bob,
            author,
            author_device: 1,
            // Off the minute, so they don't collide with other messages.
            sent_at: now - minutes * MINUTE - 7_000,
            received_at: now - minutes * MINUTE - 7_000,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: quote.as_ref(),
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
    }
    Ok(())
}

fn seed_media(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let photo = HUT_MEADOW.write(store)?;
    let photo_size = HUT_MEADOW.size();
    let photo_bytes = HUT_MEADOW.bytes.len() as u64;
    let sticker = STICKER.write(store)?;
    let sticker_size = STICKER.size();
    let sticker_bytes = STICKER.bytes.len() as u64;
    let gear_list = b"Rope (60 m)\nHarness and helmet\nQuickdraws x12\nBelay device\nChalk\nStove and gas\n";
    let gear_file = store.write_file("attachments", "dev-gear-list.txt", gear_list)?;
    let attachment = |kind, content_type: &str, file_name: Option<&str>, size, (width, height), file: Option<&str>, state| {
        NewAttachment {
            kind,
            content_type: content_type.into(),
            file_name: file_name.map(str::to_owned),
            size,
            width,
            height,
            blur_hash: Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into()),
            pointer: Some(vec![0]),
            plaintext_hash: None,
            file: file.map(str::to_owned),
            state,
            waveform: None,
            duration: None,
        }
    };
    let messages: Vec<(&str, u64, &str, Vec<NewAttachment>)> = vec![
        (
            bob,
            2 * HOUR + 30 * MINUTE,
            "",
            vec![attachment(AttachmentKind::Image, "image/jpeg", None, photo_bytes, photo_size, Some(&photo), AttachmentState::Ready)],
        ),
        (
            bob,
            2 * HOUR + 29 * MINUTE,
            "The view from the hut this morning",
            vec![attachment(AttachmentKind::Image, "image/jpeg", None, 240_000, (1200, 900), None, AttachmentState::Pending)],
        ),
        (
            us,
            2 * HOUR + 20 * MINUTE,
            "",
            vec![attachment(AttachmentKind::Sticker, "image/webp", None, sticker_bytes, sticker_size, Some(&sticker), AttachmentState::Ready)],
        ),
        (
            bob,
            2 * HOUR + 10 * MINUTE,
            "",
            vec![attachment(AttachmentKind::File, "application/pdf", Some("route-topo.pdf"), 1_480_000, (0, 0), None, AttachmentState::Pending)],
        ),
        (
            us,
            2 * HOUR + 5 * MINUTE,
            "Here's the gear list",
            vec![attachment(AttachmentKind::File, "text/plain", Some("gear-list.txt"), gear_list.len() as u64, (0, 0), Some(&gear_file), AttachmentState::Ready)],
        ),
    ];
    let group = groups::conversation_id(&groups::secret_params(&[1u8; 32]).expect("valid master key"));
    let carol = "00000000-0000-4000-8000-0000000000e5";
    store.insert_message(&NewMessage {
        conversation_id: &group,
        author: carol,
        author_device: 1,
        sent_at: now - 10 * MINUTE,
        received_at: now - 10 * MINUTE,
        outgoing: false,
        body: "",
        status: MessageStatus::Delivered,
        attachments: &[attachment(AttachmentKind::Image, "image/jpeg", None, photo_bytes, photo_size, Some(&photo), AttachmentState::Ready)],
        quote: None,
        expire_timer: 0,
        expires_at: None,
        body_ranges: &[],
        link_preview: None,
    })?;
    for (author, ago, body, attachments) in messages {
        store.insert_message(&NewMessage {
            conversation_id: bob,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &attachments,
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
    }
    // Link previews: a wide picture shows big, a square one small.
    let previews = [
        (
            bob,
            100 * MINUTE,
            "The hut has a page now https://www.alpenverein.example.org/huts/oberhaus",
            NewLinkPreview {
                url: "https://www.alpenverein.example.org/huts/oberhaus".into(),
                title: Some("Oberhaus Hut (2,310 m)".into()),
                description: Some(
                    "Open from June to September. 42 beds, half board, \
                     reservations by phone. The hut sits on the ridge above the lake."
                        .into(),
                ),
                date: None,
                image: Some(attachment(AttachmentKind::Image, "image/jpeg", None, photo_bytes, photo_size, Some(&photo), AttachmentState::Ready)),
            },
        ),
        (
            us,
            95 * MINUTE,
            "Same client as on the phone: https://github.com/signalapp/Signal-Desktop",
            NewLinkPreview {
                url: "https://github.com/signalapp/Signal-Desktop".into(),
                title: Some("GitHub - signalapp/Signal-Desktop: A private messenger for Windows, macOS, and Linux.".into()),
                description: Some("A private messenger for Windows, macOS, and Linux. - signalapp/Signal-Desktop".into()),
                date: None,
                image: Some(attachment(AttachmentKind::Image, "image/webp", None, sticker_bytes, sticker_size, Some(&sticker), AttachmentState::Ready)),
            },
        ),
        (
            bob,
            90 * MINUTE,
            "https://news.ycombinator.com/",
            NewLinkPreview {
                url: "https://news.ycombinator.com/".into(),
                title: Some("Hacker News".into()),
                ..Default::default()
            },
        ),
    ];
    for (author, ago, body, preview) in previews {
        store.insert_message(&NewMessage {
            conversation_id: bob,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: Some(&preview),
        })?;
    }
    seed_voice_and_video(store, us, now)
}

/// Something like speech: a voice's pitch in bursts of syllables, with
/// pauses between words.
fn speech_samples(seconds: f32, sample_rate: u32) -> Vec<i16> {
    let count = (seconds * sample_rate as f32) as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            let syllables = (t * 4.3 * std::f32::consts::TAU).sin().max(0.);
            let words = ((t * 0.9 * std::f32::consts::TAU).sin() + 0.4).clamp(0., 1.);
            let pitch = 160. + 30. * (t * 1.7).sin();
            let voice = (t * pitch * std::f32::consts::TAU).sin()
                + 0.5 * (t * pitch * 2. * std::f32::consts::TAU).sin();
            (voice * syllables * words * 9000.) as i16
        })
        .collect()
}

/// A short clip in YUV4MPEG2, which FFmpeg plays without a codec: a
/// gradient sliding by.
fn clip_y4m(width: usize, height: usize, frames: usize) -> Vec<u8> {
    let mut clip = format!("YUV4MPEG2 W{width} H{height} F10:1 Ip A1:1 C420jpeg\n").into_bytes();
    for frame in 0..frames {
        clip.extend_from_slice(b"FRAME\n");
        for y in 0..height {
            for x in 0..width {
                clip.push((((x + frame * 4) * 255 / width) % 256) as u8 / 2 + (y * 100 / height) as u8);
            }
        }
        for plane in 0..2 {
            for y in 0..height / 2 {
                for x in 0..width / 2 {
                    let value = if plane == 0 { 90 + x * 80 / width } else { 160 - y * 80 / height };
                    clip.push(value as u8);
                }
            }
        }
    }
    clip
}

/// Voice messages, an audio file and a video in the chat with Bob: one
/// voice message with the waveform its sender's app measured, unplayed;
/// one without, which the UI measures itself.
fn seed_voice_and_video(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let bob = "00000000-0000-4000-8000-0000000000b2";
    const RATE: u32 = 48_000;
    let encode = |seconds| {
        crate::voice::encode(&speech_samples(seconds, RATE), RATE).expect("samples to encode")
    };
    let short = encode(4.5);
    let long = encode(23.);
    let song = encode(64.);
    let short_file = store.write_file("attachments", "dev-voice-short.mp3", &short.mp3)?;
    let long_file = store.write_file("attachments", "dev-voice-long.mp3", &long.mp3)?;
    let song_file = store.write_file("attachments", "dev-song.mp3", &song.mp3)?;
    let clip = clip_y4m(320, 180, 30);
    let clip_file = store.write_file("attachments", "dev-clip.y4m", &clip)?;
    let audio = |kind, file_name: Option<&str>, file: &str, size: usize, waveform: Option<Vec<u8>>, duration| {
        NewAttachment {
            kind,
            content_type: "audio/mpeg".into(),
            file_name: file_name.map(str::to_owned),
            size: size as u64,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: Some(vec![0]),
            plaintext_hash: None,
            file: Some(file.to_owned()),
            state: AttachmentState::Ready,
            waveform,
            duration,
        }
    };
    let video = NewAttachment {
        kind: AttachmentKind::Video,
        content_type: "video/x-yuv4mpeg".into(),
        file_name: None,
        size: clip.len() as u64,
        width: 0,
        height: 0,
        blur_hash: Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into()),
        pointer: Some(vec![0]),
        plaintext_hash: None,
        file: Some(clip_file),
        state: AttachmentState::Ready,
        waveform: None,
        duration: None,
    };
    let messages = [
        (bob, 19 * MINUTE, audio(AttachmentKind::Voice, None, &long_file, long.mp3.len(), None, None), true),
        (us, 18 * MINUTE, audio(AttachmentKind::Voice, None, &short_file, short.mp3.len(), Some(short.waveform.clone()), Some(short.duration)), true),
        (bob, 17 * MINUTE, audio(AttachmentKind::Audio, Some("trail-song.mp3"), &song_file, song.mp3.len(), None, None), true),
        (bob, 16 * MINUTE, video.clone(), true),
        (bob, 15 * MINUTE + 30_000, NewAttachment {
            kind: AttachmentKind::Gif,
            ..video
        }, true),
        (bob, 13 * MINUTE, audio(AttachmentKind::Voice, None, &short_file, short.mp3.len(), Some(short.waveform), Some(short.duration)), false),
    ];
    // Albums: three photos of different shapes, and twelve, of which the
    // chat shows ten.
    let photos = [&HUT_MEADOW, &ALPINE_HUT_EVENING, &REFUGE]
        .into_iter()
        .map(|picture| picture.attachment(store))
        .collect::<Result<Vec<_>, _>>()?;
    let many = photos
        .iter()
        .cloned()
        .map(Ok)
        .chain(MORE_PHOTOS.iter().map(|picture| picture.attachment(store)))
        .collect::<Result<Vec<_>, StoreError>>()?;
    for (ago, album) in [(12 * MINUTE, &photos), (11 * MINUTE, &many)] {
        store.insert_message(&NewMessage {
            conversation_id: bob,
            author: bob,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: false,
            body: "",
            status: MessageStatus::Delivered,
            attachments: album,
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
    }
    for (author, ago, attachment, viewed) in messages {
        let message = store.insert_message(&NewMessage {
            conversation_id: bob,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body: "",
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[attachment],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
        if viewed && let Some(message) = message {
            store.mark_viewed(message.id)?;
        }
    }
    Ok(())
}

/// A group Bob invited us to, which asks to be joined.
fn seed_invitation(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let master_key = [2u8; 32];
    let secret = groups::secret_params(&master_key).expect("valid master key");
    let id = groups::conversation_id(&secret);
    store.ensure_group(&id, &master_key, 1)?;
    store.set_group_added_by(&id, bob)?;
    let aci = |id: &str| Aci::parse_from_service_id_string(id).expect("valid ACI");
    store.apply_group_state(
        &id,
        &GroupState {
            revision: 1,
            title: "Book Club".into(),
            members: vec![Member {
                aci: aci(bob),
                admin: true,
                profile_key: [0; 32],
            }],
            invited: vec![groups::Invited {
                service_id: aci(us).into(),
                added_by: Some(aci(bob)),
                timestamp: now - 5 * MINUTE,
            }],
            attributes_access: groups::Access::Member,
            members_access: groups::Access::Member,
            link_access: groups::Access::Nobody,
            ..Default::default()
        },
    )?;
    store.insert_group_change(
        &id,
        bob,
        1,
        now - 5 * MINUTE,
        now - 5 * MINUTE,
        &GroupChange {
            actor: Some(bob.into()),
            revision: 1,
            updates: vec![GroupUpdate::Invited {
                member: Some(us.into()),
            }],
        },
    )?;
    Ok(())
}

fn seed_group(store: &Store, us: &str, now: u64) -> Result<(), StoreError> {
    let alice = "00000000-0000-4000-8000-0000000000a1";
    let bob = "00000000-0000-4000-8000-0000000000b2";
    let carol = "00000000-0000-4000-8000-0000000000e5";
    store.ensure_conversation(carol, ConversationKind::Direct)?;
    store.set_profile_name_if_unknown(carol, "Carol Danvers")?;
    store.share_profile(carol)?;

    let master_key = [1u8; 32];
    let secret = groups::secret_params(&master_key).expect("valid master key");
    let id = groups::conversation_id(&secret);
    store.ensure_group(&id, &master_key, 2)?;
    let member = |id: &str, admin: bool| Member {
        aci: Aci::parse_from_service_id_string(id).expect("valid ACI"),
        admin,
        profile_key: [0; 32],
    };
    store.apply_group_state(
        &id,
        &GroupState {
            revision: 2,
            title: "Climbing Club".into(),
            description: Some("Weekend trips to the crag and gear swaps.".into()),
            avatar: None,
            timer: 0,
            // We're an admin too, to manage it.
            members: vec![member(us, true), member(alice, true), member(bob, false), member(carol, false)],
            // Dana, invited by Alice before she shared her profile.
            invited: vec![groups::Invited {
                service_id: Aci::parse_from_service_id_string("00000000-0000-4000-8000-0000000000d4")
                    .expect("valid ACI")
                    .into(),
                added_by: Aci::parse_from_service_id_string(alice),
                timestamp: now - 3 * HOUR,
            }],
            // Ellen asked to join through the link, which needs an admin.
            requesting: vec![groups::Requesting {
                aci: Aci::parse_from_service_id_string("00000000-0000-4000-8000-0000000000f6")
                    .expect("valid ACI"),
                profile_key: [0; 32],
                timestamp: now - HOUR,
            }],
            banned: Vec::new(),
            attributes_access: groups::Access::Member,
            members_access: groups::Access::Member,
            link_access: groups::Access::Admin,
            invite_link_password: vec![9; 16],
            announcements_only: false,
            ended: false,
            endorsements: Vec::new(),
        },
    )?;
    store.insert_group_change(
        &id,
        alice,
        1,
        now - 3 * HOUR,
        now - 3 * HOUR,
        &GroupChange {
            actor: Some(alice.into()),
            revision: 1,
            updates: vec![
                GroupUpdate::Title {
                    title: "Climbing Club".into(),
                },
                GroupUpdate::MemberAdded { member: us.into() },
                GroupUpdate::MemberAdded { member: carol.into() },
            ],
        },
    )?;
    let messages: [(&str, u64, &str); 6] = [
        (alice, 2 * HOUR, "Welcome everyone! Saturday at the north wall?"),
        (alice, 2 * HOUR - MINUTE, "I'll bring the rope"),
        (carol, 90 * MINUTE, "Count me in \u{1F9D7}"),
        (us, 80 * MINUTE, "Same here, I can drive two people"),
        (bob, 15 * MINUTE, "Can someone lend me a harness?"),
        (bob, 14 * MINUTE, "Mine is still at the shop"),
    ];
    let receipts = [
        (bob, MessageStatus::Delivered, 79 * MINUTE),
        (alice, MessageStatus::Read, 75 * MINUTE),
        (carol, MessageStatus::Read, 60 * MINUTE),
    ];
    for (author, ago, body) in messages {
        store.insert_message(&NewMessage {
            conversation_id: &id,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?;
        if author == us {
            for (recipient, status, received_ago) in receipts {
                store.record_receipt(
                    recipient,
                    now - 80 * MINUTE,
                    status,
                    now - received_ago,
                )?;
            }
        }
    }

    // Formatting and a mention, as Signal sends them.
    let body = "\u{FFFC} can you bring the rope? The hut code is 4711, \
                directions at https://example.com/crag and the knot is figure eight.";
    let at = |needle: &str| body[..body.find(needle).expect("in body")].encode_utf16().count() as u32;
    let style = |needle: &str, style| BodyRange {
        start: at(needle),
        length: needle.encode_utf16().count() as u32,
        mention: None,
        style: Some(style),
    };
    let ranges = [
        BodyRange {
            start: 0,
            length: 1,
            mention: Some(bob.into()),
            style: None,
        },
        style("rope", TextStyle::Bold),
        style("4711", TextStyle::Spoiler),
        style("figure eight", TextStyle::Monospace),
        style("directions", TextStyle::Italic),
    ];
    store.insert_message(&NewMessage {
        conversation_id: &id,
        author: alice,
        author_device: 1,
        sent_at: now - 10 * MINUTE,
        received_at: now - 10 * MINUTE,
        outgoing: false,
        body,
        status: MessageStatus::Delivered,
        attachments: &[],
        quote: None,
        expire_timer: 0,
        expires_at: None,
        body_ranges: &ranges,
        link_preview: None,
    })?;

    // A poll Alice and Bob voted in, and a poll of ours that ended.
    let polls = [
        (carol, 5 * MINUTE, "Which day works?", ["Saturday", "Sunday", "Both"].as_slice(), false),
        (us, 4 * MINUTE, "Who brings the stove?", ["Me", "Carol", "Nobody, we eat cold"].as_slice(), true),
    ];
    for (author, ago, question, options, ended) in polls {
        let Some(message) = store.insert_message(&NewMessage {
            conversation_id: &id,
            author,
            author_device: 1,
            sent_at: now - ago,
            received_at: now - ago,
            outgoing: author == us,
            body: question,
            status: if author == us {
                MessageStatus::Read
            } else {
                MessageStatus::Delivered
            },
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        })?
        else {
            continue;
        };
        store.insert_poll(
            message.id,
            &crate::polls::NewPoll {
                question: question.into(),
                options: options.iter().map(|option| (*option).to_owned()).collect(),
                allow_multiple: !ended,
            },
        )?;
        let votes: [(&str, &[u32]); 3] = if ended {
            [(alice, &[0]), (bob, &[1]), (carol, &[0])]
        } else {
            [(alice, &[0, 1]), (bob, &[1]), (carol, &[])]
        };
        for (voter, chosen) in votes {
            store.apply_vote(
                message.id,
                &crate::polls::NewVote {
                    voter,
                    options: chosen,
                    count: 1,
                    timestamp: now - ago + MINUTE,
                    from_sync: false,
                },
            )?;
        }
        if ended {
            store.end_poll(message.id)?;
        }
    }
    Ok(())
}
