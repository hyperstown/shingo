//! Finding messages by their words, like Signal-Desktop's `searchMessages`
//! (`ts/sql/Server.node.ts`): in a full-text index of what they say, instead
//! of reading them all.
//!
//! What a word is gets decided here, as in Signal's tokenizer
//! (signalapp/Signal-FTS5-Extension): by Unicode's word boundaries, which
//! Chinese and Thai need, without case and accents. The index gets the words
//! separated by spaces.
//!
//! Triggers on `messages` note the ids of what's new, to be indexed later,
//! many at once: one by one it takes longer than storing the messages.

use std::time::Duration;

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Params, params};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::Shared;
use crate::messages::{TITLE, display_name, ranges_from_column};
use crate::store::{Result, Store};
use crate::text::{self, BodyRange};

/// The most messages a search finds, in all chats and in one.
const LIMIT: i64 = 50;
const CHAT_LIMIT: i64 = 500;

/// How many messages are indexed at once, which takes some 15 ms, and how
/// long others get the database before the next.
const STEP: i64 = 1000;
const PAUSE: Duration = Duration::from_millis(20);

/// A message a search found.
#[derive(Clone, Debug, Serialize)]
pub struct SearchResult {
    pub message_id: i64,
    pub conversation_id: String,
    pub author: String,
    pub outgoing: bool,
    pub sent_at: u64,
    /// The text as shown, mentions spelled out and spoilers hidden.
    pub text: String,
}

impl Shared {
    /// Indexes what came since: everything after an update that brought the
    /// index, or once the phone's messages came in.
    pub(crate) async fn index_messages(&self) {
        loop {
            let store = self.store.clone();
            match tokio::task::spawn_blocking(move || store.index_messages()).await {
                Ok(Ok(true)) => tokio::time::sleep(PAUSE).await,
                Ok(Ok(false)) => return,
                Ok(Err(error)) => return log::error!("database error: {error}"),
                Err(error) => return log::error!("indexing messages failed: {error}"),
            }
        }
    }
}

impl Store {
    /// The newest messages with every word of `query`, in every chat or in
    /// one.
    pub fn search_messages(
        &self,
        query: &str,
        conversation_id: Option<&str>,
    ) -> Result<Vec<SearchResult>> {
        while self.index_messages()? {}
        let connection = self.connection();
        let people = connection
            .prepare(&format!("SELECT c.id, {TITLE} FROM conversations c WHERE c.kind = 0"))?
            .query_map([], |row| {
                let name: Option<String> = row.get(1)?;
                Ok((row.get(0)?, words(&name.unwrap_or_default())))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let Some(matching) = matching(query, &people) else {
            return Ok(Vec::new());
        };
        // CROSS JOIN keeps the index first, which has the newest first.
        let mut statement = connection.prepare(
            "SELECT m.id, m.conversation_id, m.author, m.outgoing, m.sent_at, m.body,
                m.body_ranges
             FROM messages_search s CROSS JOIN messages m ON m.id = s.rowid
             WHERE s.messages_search MATCH ?1 AND (?2 IS NULL OR m.conversation_id = ?2)
             ORDER BY s.rowid DESC
             LIMIT ?3",
        )?;
        let limit = if conversation_id.is_some() {
            CHAT_LIMIT
        } else {
            LIMIT
        };
        let found = statement.query_map(params![matching, conversation_id, limit], |row| {
            let body: String = row.get(5)?;
            let ranges = ranges_from_column(row.get(6)?);
            Ok(SearchResult {
                message_id: row.get(0)?,
                conversation_id: row.get(1)?,
                author: row.get(2)?,
                outgoing: row.get(3)?,
                sent_at: row.get::<_, i64>(4)? as u64,
                text: text::plain(&body, &ranges, |id| display_name(&connection, id)),
            })
        })?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    }

    /// Indexes some of the messages that came since. Returns whether there
    /// were any.
    pub(crate) fn index_messages(&self) -> Result<bool> {
        let mut connection = self.connection();
        let last: Option<i64> = connection.query_row(
            "SELECT MAX(message_id) FROM (
                SELECT message_id FROM messages_to_index ORDER BY message_id LIMIT ?1)",
            [STEP],
            |row| row.get(0),
        )?;
        let Some(last) = last else {
            return Ok(false);
        };
        let transaction = connection.savepoint()?;
        transaction.execute(
            "INSERT INTO messages_search (rowid, words, mentions)
             SELECT m.id, search_words(m.body, m.body_ranges), search_mentions(m.body_ranges)
             FROM messages_to_index i JOIN messages m ON m.id = i.message_id
             WHERE i.message_id <= ?1 AND m.body != ''
             ORDER BY i.message_id",
            [last],
        )?;
        transaction.execute("DELETE FROM messages_to_index WHERE message_id <= ?1", [last])?;
        transaction.commit()?;
        Ok(true)
    }
}

/// Before a chat's messages up to `until` are deleted: takes them out of the
/// index, unless they're so few that the triggers do it faster.
pub(crate) fn forget_chat(
    connection: &Connection,
    conversation_id: &str,
    until: i64,
) -> rusqlite::Result<()> {
    const MESSAGES: &str = "SELECT id FROM messages WHERE conversation_id = ?1 AND id <= ?2";
    let many: bool = connection.query_row(
        &format!(
            "SELECT (SELECT COUNT(*) FROM ({MESSAGES})) * 100
                > (SELECT COALESCE(MAX(id), 0) FROM messages)"
        ),
        params![conversation_id, until],
        |row| row.get(0),
    )?;
    if many {
        forget(connection, MESSAGES, params![conversation_id, until])?;
    }
    Ok(())
}

/// Takes messages out of the index all at once, given a query for their ids.
/// The triggers look for each word of each message, which takes a second for
/// some thousands. Merging the index leaves as little of them behind.
pub(crate) fn forget(
    connection: &Connection,
    messages: &str,
    params: impl Params,
) -> rusqlite::Result<()> {
    connection.execute_batch(
        "INSERT INTO messages_search (messages_search, rank) VALUES ('secure-delete', 0)",
    )?;
    connection.execute(
        &format!("DELETE FROM messages_search WHERE rowid IN ({messages})"),
        params,
    )?;
    connection.execute_batch(
        "INSERT INTO messages_search (messages_search) VALUES ('optimize');
         INSERT INTO messages_search (messages_search, rank) VALUES ('secure-delete', 1);",
    )
}

/// What a message is indexed with, for SQL: its words, given its body and
/// ranges, and who it mentions, given its ranges.
pub(crate) fn add_functions(connection: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function("search_words", 2, flags, |context| {
        let body = context.get_raw(0).as_str()?;
        Ok(words(&text::searchable(body, &ranges(context, 1))).join(" "))
    })?;
    connection.create_scalar_function("search_mentions", 1, flags, |context| {
        let mentioned: Vec<String> = ranges(context, 0)
            .into_iter()
            .filter_map(|range| range.mention.as_deref().map(mention))
            .collect();
        Ok(mentioned.join(" "))
    })
}

fn ranges(context: &Context<'_>, index: usize) -> Vec<BodyRange> {
    match context.get_raw(index) {
        ValueRef::Text(ranges) => serde_json::from_slice(ranges).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Someone's id as one word.
fn mention(id: &str) -> String {
    id.replace('-', "")
}

/// What to ask the index for messages with each of the query's words, as the
/// beginning of one of theirs or of the name of someone they mention. None
/// if there are no words.
fn matching(query: &str, people: &[(String, Vec<String>)]) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(words)
        .filter(|term| !term.is_empty())
        .map(|term| {
            let said = format!("words : \"{}\" *", term.join(" "));
            let mentioned: Vec<String> = people
                .iter()
                .filter(|(_, name)| has_term(name, &term))
                .map(|(id, _)| format!("\"{}\"", mention(id)))
                .collect();
            if mentioned.is_empty() {
                said
            } else {
                format!("({said} OR mentions : ({}))", mentioned.join(" OR "))
            }
        })
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

/// Whether a name has the term's words one after another, the last one maybe
/// only begun, as the index looks for them.
fn has_term(name: &[String], term: &[String]) -> bool {
    let Some((last, before)) = term.split_last() else {
        return false;
    };
    name.windows(term.len())
        .any(|part| part[..before.len()] == *before && part[before.len()].starts_with(last))
}

/// The words of a text, emoji among them.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for segment in text.split_word_bounds() {
        let mut word = String::new();
        for character in segment.nfkd().flat_map(char::to_lowercase) {
            if is_ignored(character) {
                continue;
            } else if character.is_alphanumeric()
                || is_combining_mark(character)
                || text::is_emoji_character(character)
            {
                push_folded(&mut word, character);
            } else if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words
}

/// Accents, what doesn't show, and how an emoji looks.
fn is_ignored(character: char) -> bool {
    matches!(
        character,
        '\u{300}'..='\u{36f}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{1f3fb}'..='\u{1f3ff}'
    )
}

/// Letters that Unicode doesn't take apart are written like in Telegram's
/// `TextUtilities::RemoveAccents`, which our contacts are searched with.
fn push_folded(word: &mut String, character: char) {
    match character {
        'ł' => word.push('l'),
        'đ' | 'ð' => word.push('d'),
        'ø' => word.push('o'),
        'ħ' => word.push('h'),
        'ı' => word.push('i'),
        'ŧ' => word.push('t'),
        'ς' => word.push('σ'),
        'ß' => word.push_str("ss"),
        'æ' => word.push_str("ae"),
        'œ' => word.push_str("oe"),
        _ => word.push(character),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ConversationKind, MessageStatus, NewMessage, insert_message_row};
    use crate::text::TextStyle;

    const ALICE: &str = "00000000-0000-4000-8000-0000000000a1";
    const BOB: &str = "00000000-0000-4000-8000-0000000000b2";

    fn message<'a>(chat: &'a str, sent_at: u64, body: &'a str) -> NewMessage<'a> {
        NewMessage {
            conversation_id: chat,
            author: chat,
            author_device: 1,
            sent_at,
            received_at: sent_at,
            outgoing: false,
            body,
            status: MessageStatus::Delivered,
            attachments: &[],
            quote: None,
            expire_timer: 0,
            expires_at: None,
            body_ranges: &[],
            link_preview: None,
        }
    }

    fn store() -> Store {
        let store = Store::open_in_memory().unwrap();
        for id in [ALICE, BOB] {
            store.ensure_conversation(id, ConversationKind::Direct).unwrap();
        }
        store
    }

    fn say(store: &Store, chat: &str, sent_at: u64, body: &str) -> i64 {
        store.insert_message(&message(chat, sent_at, body)).unwrap().unwrap().id
    }

    fn found(store: &Store, query: &str) -> Vec<String> {
        let results = store.search_messages(query, None).unwrap();
        results.into_iter().map(|result| result.text).collect()
    }

    /// Whether the word is anywhere in the index's tables.
    fn is_left(store: &Store, word: &str) -> bool {
        let connection = store.connection();
        let mut statement = connection
            .prepare(
                "SELECT block FROM messages_search_data
                 UNION ALL SELECT CAST(c0 AS BLOB) FROM messages_search_content",
            )
            .unwrap();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let block: Vec<u8> = row.get(0).unwrap();
            if block.windows(word.len()).any(|bytes| bytes == word.as_bytes()) {
                return true;
            }
        }
        false
    }

    #[test]
    fn words_have_no_case_accents_or_signs() {
        for (text, expected) in [
            ("Żółw, ŁÓDŹ & Straße!", "zolw lodz strasse"),
            ("Zo\u{301}ł\u{301}w", "zolw"),
            ("don't e-mail john@example.com", "don t e mail john example com"),
            ("東京タワー", "東 京 タワー"),
            ("ΟΔΟΣ οδος", "οδοσ οδοσ"),
            ("ＡＢＣ ﬁn", "abc fin"),
            ("👍🏽👍 👩‍👩‍👧 ❤️", "👍 👍 👩👩👧 ❤"),
            (" … ?! ", ""),
        ] {
            assert_eq!(words(text).join(" "), expected, "{text}");
        }
    }

    #[test]
    fn messages_are_found_by_beginnings_of_words() {
        let store = store();
        say(&store, ALICE, 100, "Near the hut, the sunrise was unbelievable");
        say(&store, BOB, 200, "ŻÓŁW w Łodzi 🐢🫩");
        say(&store, ALICE, 300, "hut again: https://www.example.com/huts?id=5");
        say(&store, BOB, 400, "東京タワーへ行きました");
        say(&store, BOB, 500, "ไปกินข้าวกัน");

        let hut = "Near the hut, the sunrise was unbelievable";
        let link = "hut again: https://www.example.com/huts?id=5";
        assert_eq!(found(&store, "HUT"), [link, hut], "newest first");
        assert_eq!(found(&store, "sunr hut"), [hut], "every word, in any order");
        assert_eq!(found(&store, "unbelievable"), [hut]);
        assert!(found(&store, "believable").is_empty());
        assert!(found(&store, "hut moon").is_empty());
        assert_eq!(found(&store, "example.com"), [link]);
        assert_eq!(found(&store, "zolw lodz").len(), 1);
        assert_eq!(found(&store, "żółw").len(), 1);
        assert_eq!(found(&store, "🐢").len(), 1);
        assert_eq!(found(&store, "🫩").len(), 1);
        assert_eq!(found(&store, "京タワー").len(), 1);
        assert!(found(&store, "京東").is_empty());
        assert_eq!(found(&store, "ข้าว").len(), 1);
        for nothing in ["", "  ", "?!", "\"", "* OR"] {
            assert!(found(&store, nothing).is_empty(), "{nothing}");
        }
    }

    #[test]
    fn only_one_chat_is_searched() {
        let store = store();
        say(&store, ALICE, 100, "hello there");
        say(&store, BOB, 200, "hello again");
        assert_eq!(store.search_messages("hello", None).unwrap().len(), 2);
        let found = store.search_messages("hello", Some(ALICE)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].conversation_id, ALICE);
    }

    #[test]
    fn mentions_are_found_by_name_and_spoilers_not_at_all() {
        let store = store();
        store.set_contact_name(ALICE, Some("Alice Liddell")).unwrap();
        let mention = [BodyRange {
            start: 0,
            length: 1,
            mention: Some(ALICE.into()),
            style: None,
        }];
        let spoiler = [BodyRange {
            start: 14,
            length: 6,
            mention: None,
            style: Some(TextStyle::Spoiler),
        }];
        let mut mentioning = message(BOB, 100, "\u{FFFC} brings the stove");
        mentioning.body_ranges = &mention;
        store.insert_message(&mentioning).unwrap();
        let mut hiding = message(BOB, 200, "the answer is hidden here");
        hiding.body_ranges = &spoiler;
        store.insert_message(&hiding).unwrap();

        let stove = "@Alice Liddell brings the stove";
        for query in ["alice", "lidd", "alice stove", "@Alice"] {
            assert_eq!(found(&store, query), [stove], "{query}");
        }
        store.set_nickname(ALICE, "Ali", "", "").unwrap();
        assert!(found(&store, "liddell").is_empty());
        assert_eq!(found(&store, "ali"), ["@Ali brings the stove"]);

        assert!(found(&store, "hidden").is_empty());
        assert_eq!(found(&store, "answer here").len(), 1);
    }

    #[test]
    fn what_was_edited_or_deleted_leaves_the_index() {
        let store = store();
        let edited = say(&store, ALICE, 100, "xylophone before");
        let erased = say(&store, ALICE, 200, "quagmire gone");
        let deleted = say(&store, ALICE, 300, "zeppelin gone");
        say(&store, ALICE, 400, "stays");
        assert_eq!(found(&store, "gone").len(), 2);
        assert!(["xylophone", "quagmire", "zeppelin"].iter().all(|word| is_left(&store, word)));

        store.edit_message(edited, "after", &[], 500).unwrap();
        store.mark_deleted(erased).unwrap();
        store.delete_message(deleted).unwrap();
        for word in ["xylophone", "quagmire", "zeppelin"] {
            assert!(!is_left(&store, word), "{word}");
            assert!(found(&store, word).is_empty(), "{word}");
        }
        assert_eq!(found(&store, "after"), ["after"]);
        assert_eq!(found(&store, "stays"), ["stays"]);
    }

    #[test]
    fn deleted_chats_leave_the_index() {
        let store = store();
        for at in 0..300 {
            say(&store, ALICE, at, "ordinary words");
        }
        // Few of them go one by one, many at once.
        for count in [1, 40] {
            for at in 0..count {
                say(&store, BOB, 1000 * count + at, "xylophone lessons");
            }
            assert_eq!(found(&store, "xylo").len(), count as usize);
            store.delete_conversation_messages(BOB, None, false).unwrap();
            assert!(found(&store, "xylo").is_empty());
            assert!(!is_left(&store, "xylophone"), "{count}");
        }
        assert_eq!(found(&store, "ordinary").len(), LIMIT as usize);

        store.clear().unwrap();
        assert!(!is_left(&store, "ordinary"));
        store.ensure_conversation(BOB, ConversationKind::Direct).unwrap();
        let id = say(&store, BOB, 1, "xylophone again");
        assert_eq!(found(&store, "xylo"), ["xylophone again"]);
        store.delete_message(id).unwrap();
        assert!(!is_left(&store, "xylophone"), "deleted securely again");
    }

    #[test]
    fn late_messages_and_many_at_once_are_indexed() {
        let store = store();
        {
            // A place kept for one that didn't decrypt.
            let connection = store.connection();
            insert_message_row(&connection, &message(ALICE, 200, "came first"), true, Some(7))
                .unwrap();
        }
        assert_eq!(found(&store, "came"), ["came first"]);
        {
            let connection = store.connection();
            insert_message_row(&connection, &message(ALICE, 100, "came late"), true, Some(3))
                .unwrap();
        }
        assert_eq!(found(&store, "came"), ["came first", "came late"]);

        // Many at once are indexed in steps.
        let bodies: Vec<String> = (0..2 * STEP + 5).map(|at| format!("old number {at}")).collect();
        store
            .in_transaction(|| {
                for (at, body) in bodies.iter().enumerate() {
                    say(&store, BOB, 1000 + at as u64, body);
                }
            })
            .unwrap();
        let mut steps = 0;
        while store.index_messages().unwrap() {
            steps += 1;
        }
        assert_eq!(steps, 3);
        assert_eq!(found(&store, "old 2004"), ["old number 2004"]);
        assert_eq!(found(&store, "number").len(), LIMIT as usize);
    }
}
