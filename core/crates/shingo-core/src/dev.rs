//! Developer helpers: a database with sample chats for working on the UI
//! without a linked phone. Run with `SHINGO_OFFLINE=1` so the app doesn't
//! try to log in with the fake account.

use std::path::Path;

use libsignal_protocol::IdentityKeyPair;

use crate::account::Account;
use crate::messages::{ConversationKind, MessageStatus, NewMessage};
use crate::store::{Store, StoreError};

const HOUR: u64 = 60 * 60 * 1000;
const MINUTE: u64 = 60 * 1000;

pub fn seed(data_dir: &Path) -> Result<(), StoreError> {
    std::fs::create_dir_all(data_dir).expect("data directory");
    let store = Store::open(&data_dir.join("shingo.db"))?;
    store.clear()?;
    let identity = IdentityKeyPair::generate(&mut rand::rng());
    let us = "00000000-0000-4000-8000-000000000001";
    Account {
        aci: us.into(),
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
    .save(&store)?;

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
            })?;
        }
    }
    store.mark_read("00000000-0000-4000-8000-0000000000d4")?;
    Ok(())
}
