//! Local storage for account state, conversations and messages: SQLite
//! encrypted with SQLCipher (on the core's own crypto provider,
//! `sqlcipher.rs`), under a key from the Secret Service
//! (`database_key.rs`). Attachments and avatars are files next to the
//! database, encrypted too (`local_files.rs`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use libsignal_protocol::{GenericSignedPreKey as _, KyberPreKeyRecord, SignedPreKeyRecord};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::local_files::{FileError, FileReader, FilesKey};
use crate::search;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Protocol(#[from] libsignal_protocol::SignalProtocolError),
    #[error("safety number: {0}")]
    Fingerprint(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the database doesn't open with its key")]
    WrongKey,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Which of our two identities a key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityKind {
    Aci,
    Pni,
}

impl IdentityKind {
    pub(crate) fn column(self) -> &'static str {
        match self {
            Self::Aci => "aci",
            Self::Pni => "pni",
        }
    }
}

const MIGRATIONS: &[&str] = &[
    // 1: account items and the keys we publish.
    "CREATE TABLE items (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE signed_prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (identity, id)
    );
    CREATE TABLE kyber_prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        is_last_resort INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (identity, id)
    );
    CREATE TABLE prekeys (
        identity TEXT NOT NULL,
        id INTEGER NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (identity, id)
    );",
    // 2: Signal protocol state, conversations and messages.
    "CREATE TABLE sessions (
        identity TEXT NOT NULL,
        address TEXT NOT NULL,
        device INTEGER NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (identity, address, device)
    );
    CREATE TABLE identities (
        address TEXT PRIMARY KEY,
        public_key BLOB NOT NULL,
        first_seen INTEGER NOT NULL,
        verified INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE sender_keys (
        address TEXT NOT NULL,
        device INTEGER NOT NULL,
        distribution_id TEXT NOT NULL,
        record BLOB NOT NULL,
        PRIMARY KEY (address, device, distribution_id)
    );
    CREATE TABLE kyber_base_keys (
        identity TEXT NOT NULL,
        kyber_id INTEGER NOT NULL,
        signed_id INTEGER NOT NULL,
        base_key BLOB NOT NULL,
        PRIMARY KEY (identity, kyber_id, signed_id, base_key)
    );
    CREATE TABLE conversations (
        id TEXT PRIMARY KEY,
        kind INTEGER NOT NULL,
        title TEXT,
        e164 TEXT,
        profile_key BLOB,
        profile_name TEXT,
        profile_fetched_key BLOB,
        last_activity INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        conversation_id TEXT NOT NULL REFERENCES conversations (id),
        author TEXT NOT NULL,
        author_device INTEGER NOT NULL,
        sent_at INTEGER NOT NULL,
        received_at INTEGER NOT NULL,
        outgoing INTEGER NOT NULL,
        body TEXT,
        status INTEGER NOT NULL,
        read INTEGER NOT NULL,
        UNIQUE (author, sent_at)
    );
    CREATE INDEX messages_by_conversation ON messages (conversation_id, sent_at);
    CREATE INDEX unread_messages ON messages (conversation_id) WHERE read = 0;",
    // 3: decrypted avatars, keyed by service id.
    "CREATE TABLE avatars (
        id TEXT PRIMARY KEY,
        remote_path TEXT NOT NULL,
        image BLOB NOT NULL
    );",
    // 4: groups, contact names from the storage service, avatars as files
    // and service messages (kind 1: a group change, described by `data`).
    "CREATE TABLE groups (
        id TEXT PRIMARY KEY REFERENCES conversations (id),
        master_key BLOB NOT NULL,
        revision INTEGER NOT NULL DEFAULT -1,
        wanted_revision INTEGER NOT NULL DEFAULT 0,
        is_member INTEGER NOT NULL DEFAULT 1,
        description TEXT,
        timer INTEGER NOT NULL DEFAULT 0,
        announcements_only INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE group_members (
        group_id TEXT NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
        member TEXT NOT NULL,
        admin INTEGER NOT NULL,
        PRIMARY KEY (group_id, member)
    );
    CREATE INDEX group_members_by_member ON group_members (member);
    ALTER TABLE conversations ADD COLUMN contact_name TEXT;
    ALTER TABLE conversations ADD COLUMN avatar TEXT;
    ALTER TABLE conversations ADD COLUMN avatar_remote TEXT;
    ALTER TABLE messages ADD COLUMN kind INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN data TEXT;
    DROP TABLE avatars;",
    // 5: attachments. `pointer` is the AttachmentPointer to download from,
    // `file` the decrypted file once we have it.
    "CREATE TABLE attachments (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        kind INTEGER NOT NULL,
        content_type TEXT NOT NULL,
        file_name TEXT,
        size INTEGER NOT NULL,
        width INTEGER NOT NULL DEFAULT 0,
        height INTEGER NOT NULL DEFAULT 0,
        blur_hash TEXT,
        pointer BLOB,
        file TEXT,
        state INTEGER NOT NULL
    );
    CREATE INDEX attachments_by_message ON attachments (message_id);",
    // 6: profiles are refreshed when they get old, and once now so that
    // avatars of people fetched before we kept avatars show up.
    "ALTER TABLE conversations ADD COLUMN profile_fetched_at INTEGER NOT NULL DEFAULT 0;
    UPDATE conversations SET profile_fetched_key = NULL;",
    // 7: edits and deletes. `edited_at` is the timestamp of the latest
    // edit, which receipts for it refer to; `deleted` marks messages their
    // author deleted for everyone.
    "ALTER TABLE messages ADD COLUMN edited_at INTEGER;
    ALTER TABLE messages ADD COLUMN edit_count INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX messages_by_edit ON messages (edited_at) WHERE edited_at IS NOT NULL;",
    // 8: delivery and read receipts of our messages, per recipient, with
    // the server time they arrived at.
    "CREATE TABLE receipts (
        message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        recipient TEXT NOT NULL,
        delivered_at INTEGER,
        read_at INTEGER,
        PRIMARY KEY (message_id, recipient)
    );",
    // 9: replies. The quoted message is addressed by author and sent time;
    // the quote keeps the text and attachment type it had when quoted.
    "ALTER TABLE messages ADD COLUMN quote_sent_at INTEGER;
    ALTER TABLE messages ADD COLUMN quote_author TEXT;
    ALTER TABLE messages ADD COLUMN quote_text TEXT;
    ALTER TABLE messages ADD COLUMN quote_content_type TEXT;
    ALTER TABLE messages ADD COLUMN quote_file_name TEXT;",
    // 10: reactions, one per person per message, like Signal allows.
    "CREATE TABLE reactions (
        message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        reactor TEXT NOT NULL,
        emoji TEXT NOT NULL,
        sent_at INTEGER NOT NULL,
        PRIMARY KEY (message_id, reactor)
    );",
    // 11: chats muted on the phone, until a time in milliseconds.
    "ALTER TABLE conversations ADD COLUMN muted_until INTEGER NOT NULL DEFAULT 0;",
    // 12: the About line of profiles, which needs fetching them again.
    "ALTER TABLE conversations ADD COLUMN about TEXT;
    ALTER TABLE conversations ADD COLUMN about_emoji TEXT;
    UPDATE conversations SET profile_fetched_key = NULL;",
    // 13: disappearing messages. A 1:1 chat's timer comes with a version
    // so that an older change can't undo a newer one (groups keep theirs
    // in `groups.timer`); a message's countdown starts when it's read.
    "ALTER TABLE conversations ADD COLUMN expire_timer INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN expire_timer_version INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE messages ADD COLUMN expire_timer INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN expires_at INTEGER;
    CREATE INDEX messages_by_expiry ON messages (expires_at) WHERE expires_at IS NOT NULL;",
    // 14: one-time keys remember when they were made, so that the ones
    // nobody used are dropped eventually.
    "ALTER TABLE prekeys ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;",
    // 15: formatting and mentions in the body, as JSON `BodyRange`s.
    "ALTER TABLE messages ADD COLUMN body_ranges TEXT;",
    // 16: chats archived on the phone.
    "ALTER TABLE conversations ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;",
    // 17: what makes someone a contact, from the storage service:
    // sharing our profile with them, and not having blocked or hidden
    // them.
    "ALTER TABLE conversations ADD COLUMN profile_sharing INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN blocked INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;",
    // 18: pinned chats (their place, from 1) and chats marked unread; and
    // what the phone last said about archiving and marking, so that its
    // changes come through without undoing ours.
    "ALTER TABLE conversations ADD COLUMN pinned INTEGER;
    ALTER TABLE conversations ADD COLUMN marked_unread INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN phone_archived INTEGER;
    ALTER TABLE conversations ADD COLUMN phone_marked_unread INTEGER;",
    // 19: attachments from the phone's message history are checked
    // against the file's hash instead of a digest.
    "ALTER TABLE attachments ADD COLUMN plaintext_hash BLOB;",
    // 20: what reporting spam sends: the server's GUID of each message we
    // get, and the token it gave with someone's latest message.
    "ALTER TABLE messages ADD COLUMN server_guid TEXT;
    ALTER TABLE conversations ADD COLUMN report_spam_token BLOB;",
    // 21: nicknames and notes, set here or on the phone; what the phone
    // last said is kept, so that its changes come through without
    // undoing ours.
    "ALTER TABLE conversations ADD COLUMN nickname_given TEXT;
    ALTER TABLE conversations ADD COLUMN nickname_family TEXT;
    ALTER TABLE conversations ADD COLUMN note TEXT;
    ALTER TABLE conversations ADD COLUMN phone_nickname TEXT;
    ALTER TABLE conversations ADD COLUMN phone_note TEXT;",
    // 22: call history, one row per call and chat; the message shows it.
    "CREATE TABLE calls (
        call_id INTEGER NOT NULL,
        peer_id TEXT NOT NULL,
        mode TEXT NOT NULL,
        kind TEXT NOT NULL,
        direction TEXT NOT NULL,
        status TEXT NOT NULL,
        timestamp INTEGER NOT NULL,
        ringer TEXT,
        duration INTEGER,
        message_id INTEGER,
        PRIMARY KEY (call_id, peer_id)
    );",
    // 23: call links, by their room id in hex.
    "CREATE TABLE call_links (
        room_id TEXT PRIMARY KEY,
        root_key BLOB NOT NULL,
        admin_key BLOB,
        name TEXT NOT NULL DEFAULT '',
        restrictions TEXT NOT NULL DEFAULT '',
        revoked INTEGER NOT NULL DEFAULT 0,
        expiration INTEGER,
        created_at INTEGER NOT NULL
    );",
    // 24: link previews, one per message; the picture is an attachment
    // at position -1.
    "CREATE TABLE link_previews (
        message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        url TEXT NOT NULL,
        title TEXT,
        description TEXT,
        date INTEGER
    );",
    // 25: messages with something Shingo can't show yet, like a poll; the
    // body says what came.
    "ALTER TABLE messages ADD COLUMN unsupported INTEGER NOT NULL DEFAULT 0;",
    // 26: whether someone takes sealed messages, from their profile
    // (sealed_sender::SealedSender).
    "ALTER TABLE conversations ADD COLUMN sealed_sender INTEGER NOT NULL DEFAULT 0;",
    // 27: who brought us into a group we first heard of from them, for
    // message requests.
    "ALTER TABLE groups ADD COLUMN added_by TEXT;",
    // 28: an audio attachment's loudness, bar by bar, and length (seconds,
    // a video's too), and a picture of a video's first frame; and voice
    // messages we played. Ones from before count as played.
    "ALTER TABLE attachments ADD COLUMN waveform BLOB;
    ALTER TABLE attachments ADD COLUMN duration REAL;
    ALTER TABLE attachments ADD COLUMN thumbnail TEXT;
    ALTER TABLE messages ADD COLUMN viewed INTEGER NOT NULL DEFAULT 0;
    UPDATE messages SET viewed = 1;",
    // 29: who may change a group (groups::Access), its link, and who is
    // invited or asks to join; groups we're in are fetched again for them.
    "ALTER TABLE groups ADD COLUMN attributes_access INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE groups ADD COLUMN members_access INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE groups ADD COLUMN link_access INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE groups ADD COLUMN invite_link_password BLOB;
    CREATE TABLE group_pending (
        group_id TEXT NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
        member TEXT NOT NULL,
        requesting INTEGER NOT NULL,
        added_by TEXT,
        timestamp INTEGER NOT NULL,
        PRIMARY KEY (group_id, member)
    );
    UPDATE groups SET revision = -1 WHERE is_member = 1;",
    // 30: polls, their options as JSON, and each voter's latest vote.
    "CREATE TABLE polls (
        message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        question TEXT NOT NULL,
        options TEXT NOT NULL,
        allow_multiple INTEGER NOT NULL,
        ended INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE poll_votes (
        message_id INTEGER NOT NULL REFERENCES polls (message_id) ON DELETE CASCADE,
        voter TEXT NOT NULL,
        options TEXT NOT NULL,
        vote_count INTEGER NOT NULL,
        timestamp INTEGER NOT NULL,
        PRIMARY KEY (message_id, voter)
    );",
    // 31: what edited messages said before, each by when it was sent.
    "CREATE TABLE message_revisions (
        message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        sent_at INTEGER NOT NULL,
        body TEXT,
        body_ranges TEXT,
        PRIMARY KEY (message_id, sent_at)
    );",
    // 32: contacts shared in messages, as JSON; their photo is an
    // attachment at position -3.
    "CREATE TABLE shared_contacts (
        message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        data TEXT NOT NULL
    );",
    // 33: view-once photos and videos; `viewed` says they were opened.
    "ALTER TABLE messages ADD COLUMN view_once INTEGER NOT NULL DEFAULT 0;",
    // 34: sending to groups with our sender key: the group send
    // endorsements from the server (expiration in seconds), our sender
    // key's distribution for each group and the devices that have it.
    "CREATE TABLE group_send_endorsements (
        group_id TEXT NOT NULL,
        member TEXT NOT NULL,
        endorsement BLOB NOT NULL,
        expiration INTEGER NOT NULL,
        PRIMARY KEY (group_id, member)
    );
    CREATE TABLE sender_key_info (
        group_id TEXT PRIMARY KEY,
        distribution_id TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE sender_key_devices (
        group_id TEXT NOT NULL,
        member TEXT NOT NULL,
        device INTEGER NOT NULL,
        registration_id INTEGER NOT NULL,
        PRIMARY KEY (group_id, member, device)
    );",
    // 35: who deleted a message for everyone when it wasn't its author
    // (a group admin), and pinned messages.
    "ALTER TABLE messages ADD COLUMN deleted_by TEXT;
    CREATE TABLE pinned_messages (
        message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        conversation_id TEXT NOT NULL,
        pinned_at INTEGER NOT NULL,
        expires_at INTEGER
    );",
    // 36: what we sent lately, the Content unpadded, and to whom, to send
    // again when they couldn't decrypt it.
    "CREATE TABLE send_log (
        id INTEGER PRIMARY KEY,
        timestamp INTEGER NOT NULL,
        conversation_id TEXT NOT NULL,
        content BLOB NOT NULL,
        urgent INTEGER NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX send_log_by_timestamp ON send_log (timestamp);
    CREATE TABLE send_log_recipients (
        log_id INTEGER NOT NULL REFERENCES send_log (id) ON DELETE CASCADE,
        recipient TEXT NOT NULL,
        PRIMARY KEY (log_id, recipient)
    );",
    // 37: when an attachment was queued for download; the newest go first.
    "ALTER TABLE attachments ADD COLUMN queued_at INTEGER;
    CREATE INDEX attachments_queued ON attachments (state, queued_at);",
    // 38: how often an attachment's download failed, and when it's tried
    // again.
    "ALTER TABLE attachments ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE attachments ADD COLUMN retry_after INTEGER;",
    // 39: the last profile key someone's profile decrypted with,
    // Signal-Desktop's `lastProfile`. Every profile is fetched again,
    // as failed fetches cleared names that should have stayed.
    "ALTER TABLE conversations ADD COLUMN last_profile_key BLOB;
    UPDATE conversations SET profile_fetched_key = NULL;",
    // 40: whether we wrote in a chat or they did, which decides message
    // requests, and the messages whose disappearing timer waits to start
    // when the chat is read, without going through all its messages.
    "CREATE INDEX messages_by_direction ON messages (conversation_id, kind, outgoing);
    CREATE INDEX messages_expiry_unstarted ON messages (conversation_id)
        WHERE expire_timer > 0 AND expires_at IS NULL;",
    // 41: envelopes taken from the server but not yet handled,
    // Signal-Desktop's `unprocessed` (`unprocessed.rs`).
    "CREATE TABLE unprocessed (
        id INTEGER PRIMARY KEY,
        envelope BLOB NOT NULL,
        sender TEXT,
        sender_device INTEGER,
        sender_e164 TEXT,
        content BLOB,
        attempts INTEGER NOT NULL DEFAULT 0,
        received_at INTEGER NOT NULL
    );",
    // 42: reactions someone else made that we haven't seen yet, like
    // Signal-Desktop's ReactionReadStatus.
    "ALTER TABLE reactions ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX unread_reactions ON reactions (message_id) WHERE unread = 1;",
    // 43: messages waiting to be sent, and who one we sent didn't reach
    // yet (`outbox.rs`), `held` by a changed key until the user agrees to
    // it; keys that changed as we were sending, which need that.
    "CREATE TABLE outbox (
        message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        data BLOB NOT NULL,
        thumbnail BLOB,
        queued_at INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0,
        held INTEGER NOT NULL DEFAULT 0,
        failed INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE undelivered (
        log_id INTEGER NOT NULL REFERENCES send_log (id) ON DELETE CASCADE,
        recipient TEXT NOT NULL,
        since INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0,
        held INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (log_id, recipient)
    );
    ALTER TABLE identities ADD COLUMN approval INTEGER NOT NULL DEFAULT 0;",
    // 44: messages that didn't decrypt (`decryption_errors.rs`): what asks
    // for them and when to (`ask_at`), how often that was done, and when
    // they're missing (`missing_at`) if they haven't come again.
    "CREATE TABLE decryption_errors (
        sender TEXT NOT NULL,
        device INTEGER NOT NULL,
        sent_at INTEGER NOT NULL,
        conversation_id TEXT NOT NULL,
        hint INTEGER NOT NULL,
        request BLOB NOT NULL,
        since INTEGER NOT NULL,
        asked INTEGER NOT NULL DEFAULT 0,
        attempts INTEGER NOT NULL DEFAULT 0,
        ask_at INTEGER,
        missing_at INTEGER,
        PRIMARY KEY (sender, device, sent_at)
    ) WITHOUT ROWID;",
    // 45: finding a message by when any of its versions was sent, and
    // whether we saw the newest edit of one someone else sent.
    "CREATE INDEX message_revisions_by_time ON message_revisions (sent_at);
    ALTER TABLE messages ADD COLUMN edit_unread INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX unread_edits ON messages (conversation_id) WHERE edit_unread = 1;",
    // 46: what came before the message it's about, which `author` sent at
    // `sent_at`, or we did (`early_changes.rs`).
    "CREATE TABLE early_changes (
        id INTEGER PRIMARY KEY,
        author TEXT NOT NULL,
        sent_at INTEGER NOT NULL,
        sender TEXT NOT NULL,
        sender_device INTEGER NOT NULL,
        envelope BLOB NOT NULL,
        content BLOB NOT NULL,
        until INTEGER NOT NULL
    );
    CREATE INDEX early_changes_by_message ON early_changes (author, sent_at);
    CREATE TABLE early_receipts (
        sent_at INTEGER NOT NULL,
        recipient TEXT NOT NULL,
        delivered_at INTEGER NOT NULL,
        read_at INTEGER,
        until INTEGER NOT NULL,
        PRIMARY KEY (sent_at, recipient)
    ) WITHOUT ROWID;",
    // 47: receipts and what we read here, waiting to be sent
    // (`receipts.rs`).
    "CREATE TABLE receipts_to_send (
        id INTEGER PRIMARY KEY,
        kind INTEGER NOT NULL,
        conversation_id TEXT NOT NULL,
        author TEXT NOT NULL,
        sent_at INTEGER NOT NULL,
        queued_at INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0,
        UNIQUE (kind, author, sent_at)
    );",
    // 48: a chat's messages in the order they came, by id, which is how
    // they show; and the id kept for one that didn't decrypt.
    "CREATE INDEX messages_in_chat ON messages (conversation_id);
    DROP INDEX messages_by_conversation;
    ALTER TABLE decryption_errors ADD COLUMN place INTEGER NOT NULL DEFAULT 0;",
    // 49: whether a chat has a photo we get only once it's accepted.
    "ALTER TABLE conversations ADD COLUMN avatar_waits INTEGER NOT NULL DEFAULT 0;",
    // 50: what the phone last said about muting, blocking and accepting,
    // so that it saying the same again doesn't undo what we did here; and
    // people's usernames.
    "ALTER TABLE conversations ADD COLUMN phone_muted_until INTEGER;
    ALTER TABLE conversations ADD COLUMN phone_profile_sharing INTEGER;
    ALTER TABLE conversations ADD COLUMN phone_blocked INTEGER;
    ALTER TABLE conversations ADD COLUMN phone_hidden INTEGER;
    ALTER TABLE conversations ADD COLUMN username TEXT;",
    // 51: whether calls, mentions of us and replies to us come through
    // when a chat is muted; as the account's settings say when null.
    "ALTER TABLE conversations ADD COLUMN notify_calls INTEGER;
    ALTER TABLE conversations ADD COLUMN notify_mentions INTEGER;
    ALTER TABLE conversations ADD COLUMN notify_replies INTEGER;",
    // 52: whether the server surely has a key of ours, which it may not
    // when its upload failed. The next check of them is kept in another
    // form, and nothing needs the other item anymore.
    "ALTER TABLE signed_prekeys ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE kyber_prekeys ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 1;
    DELETE FROM items WHERE key IN ('keys_next_check', 'contact_sync_requested');",
    // 53: the index messages are searched in (`search.rs`). What's new is
    // noted here and indexed later, many at once; what's deleted leaves
    // the index right away and for good, like Signal-Desktop's.
    "CREATE VIRTUAL TABLE messages_search USING fts5(
        words,
        mentions,
        tokenize = \"unicode61 remove_diacritics 0 categories 'L* M* N* S* Co Cn'\"
    );
    INSERT INTO messages_search (messages_search, rank) VALUES ('secure-delete', 1);
    CREATE TABLE messages_to_index (message_id INTEGER PRIMARY KEY);
    CREATE TRIGGER message_added AFTER INSERT ON messages
    WHEN new.kind = 0 AND new.body != ''
    BEGIN
        INSERT OR IGNORE INTO messages_to_index VALUES (new.id);
    END;
    CREATE TRIGGER message_text_changed AFTER UPDATE OF body, body_ranges ON messages
    WHEN new.kind = 0
    BEGIN
        DELETE FROM messages_search WHERE rowid = new.id;
        INSERT OR IGNORE INTO messages_to_index VALUES (new.id);
    END;
    CREATE TRIGGER message_removed AFTER DELETE ON messages
    WHEN old.kind = 0
    BEGIN
        DELETE FROM messages_to_index WHERE message_id = old.id;
        DELETE FROM messages_search WHERE rowid = old.id;
    END;
    INSERT INTO messages_to_index SELECT id FROM messages WHERE kind = 0 AND body != '';",
    // 54: whether a group was fetched while older messages were still to
    // come, so that it may be newer than they are.
    "ALTER TABLE groups ADD COLUMN ahead INTEGER NOT NULL DEFAULT 0;",
    // 55: whether an admin ended a group for good, as far as we heard.
    "ALTER TABLE groups ADD COLUMN ended INTEGER NOT NULL DEFAULT 0;
    UPDATE groups SET ended = 1, is_member = 0 WHERE EXISTS (
        SELECT 1 FROM messages m WHERE m.conversation_id = groups.id AND m.kind = 1
            AND m.data LIKE '%\"type\":\"terminated\"%');",
];

const AVATARS_DIR: &str = "avatars";
/// Attachments' ciphertext while it downloads.
const PARTIAL_DIR: &str = "downloads";
pub(crate) const ATTACHMENTS_DIR: &str = "attachments";

pub struct Store {
    connection: Mutex<Connection>,
    protocol: Mutex<()>,
    /// Where files referenced from the database live.
    dir: PathBuf,
    /// What attachments and avatars are encrypted with.
    files: FilesKey,
    local_aci: Mutex<String>,
    /// Our PNI's service id string, empty until we know it.
    local_pni: Mutex<String>,
}

/// The first bytes of a database that isn't encrypted.
const PLAIN_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Whether the database at `path` is there and encrypted.
pub fn is_encrypted(path: &Path) -> Result<bool> {
    use std::io::Read as _;
    let mut header = [0u8; 16];
    match std::fs::File::open(path) {
        Ok(mut file) => Ok(file.read_exact(&mut header).is_ok() && &header != PLAIN_HEADER),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// SQLCipher's raw key: 32 bytes in hex, used as they are.
fn raw_key(key: &[u8; 32]) -> String {
    format!("x'{}'", hex::encode(key))
}

/// A database from before Shingo encrypted it becomes encrypted: a copy
/// is exported with the key and takes its place, as SQLCipher's
/// sqlcipher_export does it. One cut short is started over.
fn encrypt_plain(path: &Path, key: &[u8; 32]) -> Result<()> {
    let mut encrypting = path.as_os_str().to_owned();
    encrypting.push(".encrypting");
    let encrypting = PathBuf::from(encrypting);
    match std::fs::remove_file(&encrypting) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    if !path.exists() || is_encrypted(path)? {
        return Ok(());
    }
    log::info!("encrypting the database");
    let connection = Connection::open(path)?;
    // Everything into the main file: its write-ahead log goes, so the
    // encrypted copy can't be taken for its database.
    connection.pragma_update(None, "journal_mode", "DELETE")?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    connection.execute(
        "ATTACH DATABASE ?1 AS encrypted KEY ?2",
        params![encrypting.to_string_lossy(), raw_key(key)],
    )?;
    connection.query_row("SELECT sqlcipher_export('encrypted')", [], |_| Ok(()))?;
    connection.execute_batch(&format!("PRAGMA encrypted.user_version = {version}"))?;
    connection.execute("DETACH DATABASE encrypted", [])?;
    drop(connection);
    std::fs::rename(&encrypting, path)?;
    Ok(())
}

impl Store {
    /// Opens the database encrypted with `key`, encrypting one from
    /// before Shingo did that first.
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Self> {
        crate::sqlcipher::link();
        encrypt_plain(path, key)?;
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "key", raw_key(key))?;
        if connection
            .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
            .is_err()
        {
            return Err(StoreError::WrongKey);
        }
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        search::add_functions(&connection)?;
        let store = Self {
            connection: Mutex::new(connection),
            protocol: Mutex::new(()),
            dir: path.parent().map(Path::to_owned).unwrap_or_default(),
            files: FilesKey::derive(key),
            local_aci: Mutex::new(String::new()),
            local_pni: Mutex::new(String::new()),
        };
        store.migrate()?;
        Ok(store)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::over(Connection::open_in_memory()?)
    }

    #[cfg(test)]
    fn over(connection: Connection) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("shingo-test-{}", hex::encode(rand::random::<[u8; 8]>())));
        search::add_functions(&connection)?;
        let store = Self {
            connection: Mutex::new(connection),
            protocol: Mutex::new(()),
            dir,
            files: FilesKey::derive(&rand::random()),
            local_aci: Mutex::new(String::new()),
            local_pni: Mutex::new(String::new()),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Our ACI, which service messages show as "you".
    pub fn set_local_aci(&self, aci: &str) {
        *self.local_aci.lock().expect("not poisoned") = aci.to_owned();
    }

    pub fn local_aci(&self) -> String {
        self.local_aci.lock().expect("not poisoned").clone()
    }

    pub fn set_local_pni(&self, pni: &str) {
        *self.local_pni.lock().expect("not poisoned") = pni.to_owned();
    }

    pub fn local_pni(&self) -> String {
        self.local_pni.lock().expect("not poisoned").clone()
    }

    /// The absolute path of a file the database refers to by `name`.
    pub fn file_path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Writes a file under `subdir`, encrypted, and returns its name for
    /// the database.
    pub(crate) fn write_file(&self, subdir: &str, name: &str, contents: &[u8]) -> Result<String> {
        let dir = self.dir.join(subdir);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(name), self.files.encrypt(contents))?;
        Ok(format!("{subdir}/{name}"))
    }

    /// Writes a file for the UI to read itself under tmp/, which it clears
    /// at startup, and returns its absolute path.
    pub(crate) fn write_temporary(&self, name: &str, contents: &[u8]) -> Result<PathBuf> {
        let dir = self.dir.join("tmp");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(name);
        std::fs::write(&path, contents)?;
        Ok(path)
    }

    /// A file the database refers to by `name`, decrypted.
    pub fn read_file(&self, name: &str) -> std::result::Result<Vec<u8>, FileError> {
        self.files.read(&self.file_path(name))
    }

    /// Reads files of ours by their absolute paths, as the UI knows them:
    /// attachments, avatars, and what the core put under tmp/.
    pub fn file_reader(&self) -> FileReader {
        FileReader::new(
            [ATTACHMENTS_DIR, AVATARS_DIR, "tmp"]
                .iter()
                .map(|subdir| self.dir.join(subdir))
                .collect(),
            self.files.clone(),
        )
    }

    /// Encrypts the attachments and avatars kept before Shingo encrypted
    /// them; returns how many.
    pub fn encrypt_old_files(&self) -> usize {
        let mut count = 0;
        for subdir in [ATTACHMENTS_DIR, AVATARS_DIR] {
            let Ok(entries) = std::fs::read_dir(self.dir.join(subdir)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|extension| extension == "encrypting") {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                match self.files.encrypt_in_place(&path) {
                    Ok(true) => count += 1,
                    Ok(false) => {}
                    Err(error) => log::warn!("failed to encrypt {}: {error}", path.display()),
                }
            }
        }
        count
    }

    /// Where a download of attachment `id` collects its ciphertext until
    /// it's whole, so a later try can go on from there.
    pub(crate) fn partial_download(&self, id: i64) -> PathBuf {
        self.dir.join(PARTIAL_DIR).join(id.to_string())
    }

    /// Partial downloads of attachments no longer waiting to download.
    pub fn prune_partial_downloads(&self) -> Result<()> {
        let Ok(entries) = std::fs::read_dir(self.dir.join(PARTIAL_DIR)) else {
            return Ok(());
        };
        let waiting: std::collections::HashSet<i64> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT id FROM attachments WHERE state IN (?1, ?2)",
            )?;
            statement
                .query_map(
                    params![
                        crate::messages::AttachmentState::Queued.column(),
                        crate::messages::AttachmentState::Downloading.column(),
                    ],
                    |row| row.get(0),
                )?
                .collect::<std::result::Result<_, _>>()?
        };
        for entry in entries.flatten() {
            let id = entry.file_name().to_str().and_then(|name| name.parse::<i64>().ok());
            if !id.is_some_and(|id| waiting.contains(&id)) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    pub(crate) fn remove_file(&self, name: &str) {
        if let Err(error) = std::fs::remove_file(self.dir.join(name))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("failed to remove {name}: {error}");
        }
    }

    /// Held around every libsignal operation that reads and then writes
    /// session state, so a send and a receive can't interleave on one
    /// ratchet. Never hold it across network requests.
    pub fn protocol_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.protocol.lock().expect("not poisoned")
    }

    pub(crate) fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection.lock().expect("not poisoned")
    }

    /// Runs `work` with everything written meanwhile in one transaction, so
    /// it reaches the disk with one sync instead of one per statement, like
    /// Signal-Desktop's decryptAndCacheBatch committing its batch at once.
    /// Writes from other threads in the meantime join it; the store's own
    /// transactions are savepoints so that they nest. Committed even when
    /// `work` failed, as its writes would have been one by one.
    pub fn in_transaction<T>(&self, work: impl FnOnce() -> T) -> Result<T> {
        self.connection().execute_batch("BEGIN")?;
        let result = work();
        let connection = self.connection();
        if let Err(error) = connection.execute_batch("COMMIT") {
            if !connection.is_autocommit() {
                let _ = connection.execute_batch("ROLLBACK");
            }
            return Err(error.into());
        }
        Ok(result)
    }

    fn migrate(&self) -> Result<()> {
        let mut connection = self.connection();
        let version: i64 =
            connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let applied = usize::try_from(version).unwrap_or(0);
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(applied) {
            let transaction = connection.transaction()?;
            transaction.execute_batch(migration)?;
            transaction.pragma_update(None, "user_version", index as i64 + 1)?;
            transaction.commit()?;
            log::info!("database migrated to version {}", index + 1);
        }
        Ok(())
    }

    pub fn item<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .connection()
            .query_row("SELECT value FROM items WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(value.map(|value| serde_json::from_str(&value)).transpose()?)
    }

    pub fn put_item<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.connection().execute(
            "INSERT INTO items (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn remove_item(&self, key: &str) -> Result<()> {
        self.connection()
            .execute("DELETE FROM items WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Keeps a signed key the server has or is about to get.
    pub fn save_signed_prekey(&self, kind: IdentityKind, record: &SignedPreKeyRecord) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO signed_prekeys (identity, id, record, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                kind.column(),
                u32::from(record.id()?),
                record.serialize()?,
                record.timestamp()?.epoch_millis() as i64,
            ],
        )?;
        Ok(())
    }

    pub fn save_kyber_prekey(
        &self,
        kind: IdentityKind,
        record: &KyberPreKeyRecord,
        is_last_resort: bool,
    ) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO kyber_prekeys (identity, id, record, is_last_resort, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                kind.column(),
                u32::from(record.id()?),
                record.serialize()?,
                is_last_resort,
                record.timestamp()?.epoch_millis() as i64,
            ],
        )?;
        Ok(())
    }

    pub fn session_devices(&self, kind: IdentityKind, address: &str) -> Result<Vec<u32>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT device FROM sessions WHERE identity = ?1 AND address = ?2 ORDER BY device",
        )?;
        let devices = statement.query_map(params![kind.column(), address], |row| row.get(0))?;
        Ok(devices.collect::<std::result::Result<_, _>>()?)
    }

    pub fn delete_sessions(&self, kind: IdentityKind, address: &str, devices: &[u32]) -> Result<()> {
        let connection = self.connection();
        for device in devices {
            connection.execute(
                "DELETE FROM sessions WHERE identity = ?1 AND address = ?2 AND device = ?3",
                params![kind.column(), address, device],
            )?;
        }
        Ok(())
    }

    /// The CDN path the stored avatar of conversation `id` came from.
    pub fn avatar_remote(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT avatar_remote FROM conversations WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The decrypted avatar image of conversation `id`.
    pub fn avatar_image(&self, id: &str) -> Option<Vec<u8>> {
        let file: Option<String> = self
            .connection()
            .query_row("SELECT avatar FROM conversations WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()
            .ok()
            .flatten()
            .flatten();
        self.read_file(&file?).ok()
    }

    /// Replaces the avatar of an existing conversation with `image`,
    /// downloaded from `remote`, or removes it.
    pub fn set_avatar(&self, id: &str, avatar: Option<(&str, &[u8])>) -> Result<()> {
        let previous: Option<String> = self
            .connection()
            .query_row("SELECT avatar FROM conversations WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .flatten();
        let file = match avatar {
            Some((remote, image)) => {
                let name = hex::encode(&crate::crypto::hmac_sha256(id.as_bytes(), remote.as_bytes())[..16]);
                Some(self.write_file(AVATARS_DIR, &name, image)?)
            }
            None => None,
        };
        self.connection().execute(
            "UPDATE conversations SET avatar = ?2, avatar_remote = ?3 WHERE id = ?1",
            params![id, file, avatar.map(|(remote, _)| remote)],
        )?;
        if let Some(previous) = previous
            && Some(&previous) != file.as_ref()
        {
            self.remove_file(&previous);
        }
        Ok(())
    }

    /// Forgets everything, used when linking replaces a previous account.
    pub fn clear(&self) -> Result<()> {
        {
            let mut connection = self.connection();
            let transaction = connection.savepoint()?;
            // In any order: rows that others refer to go as well.
            transaction.pragma_update(None, "defer_foreign_keys", true)?;
            search::forget(&transaction, "SELECT id FROM messages", [])?;
            for table in tables(&transaction)? {
                transaction.execute(&format!("DELETE FROM {table}"), [])?;
            }
            transaction.commit()?;
        }
        for dir in [AVATARS_DIR, ATTACHMENTS_DIR] {
            if let Err(error) = std::fs::remove_dir_all(self.dir.join(dir))
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("failed to remove old {dir}: {error}");
            }
        }
        Ok(())
    }
}

/// The tables with our data.
pub(crate) fn tables(connection: &Connection) -> Result<Vec<String>> {
    let mut statement = connection.prepare(
        "SELECT name FROM pragma_table_list
         WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let names = statement.query_map([], |row| row.get(0))?;
    Ok(names.collect::<std::result::Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transactions_nest_in_a_batch() {
        let store = Store::open_in_memory().unwrap();
        let recipients = ["alice".to_owned()];
        let result = store
            .in_transaction(|| {
                assert!(!store.connection().is_autocommit());
                store.log_sent(100, "alice", b"hello", true, &recipients, 1000)
            })
            .unwrap();
        assert!(result.is_ok());
        assert!(store.connection().is_autocommit());
        assert!(store.logged_for("alice", 100).unwrap().is_some());
    }

    #[test]
    fn plain_databases_are_encrypted_in_place() {
        let dir = std::env::temp_dir()
            .join(format!("shingo-encrypt-{}", hex::encode(rand::random::<[u8; 8]>())));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shingo.db");
        {
            // A database from before, migrated all the way.
            let plain = Connection::open(&path).unwrap();
            plain.pragma_update(None, "journal_mode", "WAL").unwrap();
            plain
                .execute_batch(&format!(
                    "CREATE TABLE items (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                     INSERT INTO items VALUES ('greeting', '\"hello there\"');
                     PRAGMA user_version = {};",
                    MIGRATIONS.len()
                ))
                .unwrap();
        }
        assert!(!is_encrypted(&path).unwrap());

        let key = [5u8; 32];
        let store = Store::open(&path, &key).unwrap();
        assert_eq!(store.item::<String>("greeting").unwrap().as_deref(), Some("hello there"));
        let provider: String = store
            .connection()
            .query_row("PRAGMA cipher_provider", [], |row| row.get(0))
            .unwrap();
        assert_eq!(provider, "shingo");
        drop(store);

        assert!(is_encrypted(&path).unwrap());
        for file in std::fs::read_dir(&dir).unwrap() {
            let data = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!data.windows(11).any(|bytes| bytes == b"hello there"));
        }
        Store::open(&path, &key).unwrap();
        assert!(matches!(Store::open(&path, &[6; 32]), Err(StoreError::WrongKey)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn messages_from_before_the_index_are_found() {
        const BEFORE: usize = 52;
        let connection = Connection::open_in_memory().unwrap();
        for migration in &MIGRATIONS[..BEFORE] {
            connection.execute_batch(migration).unwrap();
        }
        connection
            .execute_batch(&format!(
                "INSERT INTO conversations (id, kind) VALUES ('them', 0);
                 INSERT INTO messages (conversation_id, author, author_device, sent_at,
                    received_at, outgoing, body, status, read)
                 VALUES ('them', 'them', 1, 5, 5, 0, 'Hello there', 0, 0);
                 PRAGMA user_version = {BEFORE};"
            ))
            .unwrap();
        let store = Store::over(connection).unwrap();
        assert_eq!(store.search_messages("hell", None).unwrap().len(), 1);
        assert!(!store.index_messages().unwrap());
    }

    #[test]
    fn groups_that_ended_before_we_kept_that_are_known() {
        const BEFORE: usize = 54;
        let connection = Connection::open_in_memory().unwrap();
        search::add_functions(&connection).unwrap();
        for migration in &MIGRATIONS[..BEFORE] {
            connection.execute_batch(migration).unwrap();
        }
        for (group, data) in [
            ("ended", r#"{"actor":"a","revision":4,"updates":[{"type":"terminated"}]}"#),
            (
                "going on",
                r#"{"actor":"a","revision":4,"updates":[{"type":"title","title":"\"type\":\"terminated\""}]}"#,
            ),
        ] {
            connection
                .execute("INSERT INTO conversations (id, kind) VALUES (?1, 1)", [group])
                .unwrap();
            connection
                .execute("INSERT INTO groups (id, master_key) VALUES (?1, x'01')", [group])
                .unwrap();
            connection
                .execute(
                    "INSERT INTO messages (conversation_id, author, author_device, sent_at,
                        received_at, outgoing, body, status, read, kind, data)
                     VALUES (?1, ?1, 1, 5, 5, 0, '', 0, 1, 1, ?2)",
                    [group, data],
                )
                .unwrap();
        }
        connection.pragma_update(None, "user_version", BEFORE as i64).unwrap();
        let store = Store::over(connection).unwrap();
        let role = |group: &str| {
            let chat = store.conversation(group).unwrap().unwrap();
            (chat.group.unwrap().ended, chat.left)
        };
        assert_eq!(role("ended"), (true, true));
        assert_eq!(role("going on"), (false, false));
    }

    #[test]
    fn items_round_trip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.item::<u32>("missing").unwrap(), None);
        store.put_item("answer", &42u32).unwrap();
        store.put_item("answer", &43u32).unwrap();
        assert_eq!(store.item::<u32>("answer").unwrap(), Some(43));
    }

    #[test]
    fn clearing_leaves_nothing() {
        let store = Store::open_in_memory().unwrap();
        store.put_item("answer", &42u32).unwrap();
        store
            .connection()
            .execute_batch(
                "INSERT INTO conversations (id, kind) VALUES ('group', 1), ('them', 0);
                 INSERT INTO messages (id, conversation_id, author, author_device, sent_at,
                    received_at, outgoing, status, read)
                 VALUES (1, 'group', 'them', 1, 5, 5, 0, 0, 0);
                 INSERT INTO reactions (message_id, reactor, emoji, sent_at)
                 VALUES (1, 'them', 'x', 6);
                 INSERT INTO groups (id, master_key, revision) VALUES ('group', x'00', 0);
                 INSERT INTO group_members (group_id, member, admin) VALUES ('group', 'them', 0);",
            )
            .unwrap();
        store.clear().unwrap();
        let connection = store.connection();
        let tables = tables(&connection).unwrap();
        assert!(["items", "messages", "calls", "call_links", "unprocessed"]
            .iter()
            .all(|name| tables.iter().any(|table| table == name)));
        for table in tables {
            let rows: u32 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
                .unwrap();
            assert_eq!(rows, 0, "{table}");
        }
    }
}
