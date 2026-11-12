//! Polls: a question with options members vote on, until its author ends
//! it. Mirrors Signal-Desktop's `ts/types/Polls.dom.ts` and
//! `ts/messageModifiers/Polls.preload.ts`.

use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;

use crate::proto;
use crate::store::{Result, Store};

/// Signal-Desktop's limits, from `ts/types/Polls.dom.ts`.
pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 10;
/// In characters; others may send questions up to twice as long.
pub const MAX_QUESTION: usize = 100;
const MAX_QUESTION_RECEIVED: usize = 200;
pub const MAX_OPTION: usize = 100;

/// A poll as a message shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    pub allow_multiple: bool,
    pub ended: bool,
    /// Who chose what; someone who took their vote back isn't here.
    pub votes: Vec<Vote>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Vote {
    pub voter: String,
    /// Indexes into the options.
    pub options: Vec<u32>,
}

/// A poll to store, as sent or received.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPoll {
    pub question: String,
    pub options: Vec<String>,
    pub allow_multiple: bool,
}

impl NewPoll {
    /// A received poll, if it's one Signal-Desktop's PollCreateSchema takes.
    pub fn from_proto(poll: &proto::data_message::PollCreate) -> Option<Self> {
        let question = poll.question().to_owned();
        let valid = !question.is_empty()
            && question.chars().count() <= MAX_QUESTION_RECEIVED
            && (MIN_OPTIONS..=MAX_OPTIONS).contains(&poll.options.len())
            && poll
                .options
                .iter()
                .all(|option| !option.is_empty() && option.chars().count() <= MAX_OPTION);
        valid.then(|| Self {
            question,
            options: poll.options.clone(),
            allow_multiple: poll.allow_multiple(),
        })
    }

    /// One we send: trimmed, without empty options, within the limits.
    pub fn to_send(question: &str, options: &[String], allow_multiple: bool) -> Option<Self> {
        let question = question.trim().to_owned();
        let options: Vec<String> = options
            .iter()
            .map(|option| option.trim().to_owned())
            .filter(|option| !option.is_empty())
            .collect();
        let valid = !question.is_empty()
            && question.chars().count() <= MAX_QUESTION
            && (MIN_OPTIONS..=MAX_OPTIONS).contains(&options.len())
            && options.iter().all(|option| option.chars().count() <= MAX_OPTION);
        valid.then_some(Self {
            question,
            options,
            allow_multiple,
        })
    }

    pub fn to_proto(&self) -> proto::data_message::PollCreate {
        proto::data_message::PollCreate {
            question: Some(self.question.clone()),
            allow_multiple: Some(self.allow_multiple),
            options: self.options.clone(),
        }
    }
}

/// A vote someone sent, or we made.
pub struct NewVote<'a> {
    pub voter: &'a str,
    pub options: &'a [u32],
    /// How many times they voted: a later vote counts more.
    pub count: u32,
    pub timestamp: u64,
    /// From another of our devices, which wins a tie by being newer.
    pub from_sync: bool,
}

impl Store {
    /// Makes the message a poll.
    pub fn insert_poll(&self, message_id: i64, poll: &NewPoll) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO polls (message_id, question, options, allow_multiple)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                message_id,
                poll.question,
                serde_json::to_string(&poll.options)?,
                poll.allow_multiple,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn poll_of(
        &self,
        connection: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Option<Poll>> {
        let poll = connection
            .prepare_cached(
                "SELECT question, options, allow_multiple, ended FROM polls WHERE message_id = ?1",
            )?
            .query_row([message_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })
            .optional()?;
        let Some((question, options, allow_multiple, ended)) = poll else {
            return Ok(None);
        };
        let mut statement = connection.prepare_cached(
            "SELECT voter, options FROM poll_votes WHERE message_id = ?1 ORDER BY timestamp",
        )?;
        let votes = statement
            .query_map([message_id], |row| {
                Ok(Vote {
                    voter: row.get(0)?,
                    options: serde_json::from_str(&row.get::<_, String>(1)?).unwrap_or_default(),
                })
            })?
            .filter(|vote| vote.as_ref().map_or(true, |vote| !vote.options.is_empty()))
            .collect::<std::result::Result<_, _>>()?;
        Ok(Some(Poll {
            question,
            options: serde_json::from_str(&options).unwrap_or_default(),
            allow_multiple,
            ended,
            votes,
        }))
    }

    /// The poll `author` sent at `sent_at` in a conversation, by its message.
    pub fn find_poll(
        &self,
        conversation_id: &str,
        author: &str,
        sent_at: u64,
    ) -> Result<Option<i64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT m.id FROM messages m JOIN polls p ON p.message_id = m.id
                 WHERE m.conversation_id = ?1 AND m.author = ?2 AND m.sent_at = ?3
                    AND m.deleted = 0",
                params![conversation_id, author, sent_at as i64],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Counts a vote like Signal-Desktop's `handlePollVote`: none once the
    /// poll ended or for options it doesn't have, and a voter's vote only
    /// replaces their earlier one when they voted more times since.
    /// Returns whether it changed the poll.
    pub fn apply_vote(&self, message_id: i64, vote: &NewVote) -> Result<bool> {
        let connection = self.connection();
        let poll = connection
            .query_row(
                "SELECT options, allow_multiple, ended FROM polls WHERE message_id = ?1",
                [message_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((options, allow_multiple, ended)) = poll else {
            return Ok(false);
        };
        let count = serde_json::from_str::<Vec<String>>(&options)
            .map(|options| options.len())
            .unwrap_or_default();
        let mut unique = vote.options.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let valid = !ended
            && vote.options.iter().all(|index| (*index as usize) < count)
            && unique.len() == vote.options.len()
            && (allow_multiple || vote.options.len() <= 1);
        if !valid {
            log::warn!("dropping a poll vote that doesn't fit the poll");
            return Ok(false);
        }
        let existing: Option<(u32, u64)> = connection
            .query_row(
                "SELECT vote_count, timestamp FROM poll_votes WHERE message_id = ?1 AND voter = ?2",
                params![message_id, vote.voter],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)),
            )
            .optional()?;
        let newer = match existing {
            None => true,
            Some((count, timestamp)) => {
                vote.count > count
                    || (vote.from_sync && vote.count == count && vote.timestamp > timestamp)
            }
        };
        if !newer {
            return Ok(false);
        }
        connection.execute(
            "INSERT OR REPLACE INTO poll_votes (message_id, voter, options, vote_count, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                message_id,
                vote.voter,
                serde_json::to_string(vote.options)?,
                vote.count,
                vote.timestamp as i64,
            ],
        )?;
        Ok(true)
    }

    /// How many times we voted in a poll, for our next vote to count more.
    pub fn our_vote_count(&self, message_id: i64) -> Result<u32> {
        Ok(self
            .connection()
            .query_row(
                "SELECT vote_count FROM poll_votes WHERE message_id = ?1 AND voter = ?2",
                params![message_id, self.local_aci()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Ends a poll. Returns its question unless it had ended already.
    pub fn end_poll(&self, message_id: i64) -> Result<Option<String>> {
        let connection = self.connection();
        let changed = connection.execute(
            "UPDATE polls SET ended = 1 WHERE message_id = ?1 AND ended = 0",
            [message_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(connection.query_row(
            "SELECT question FROM polls WHERE message_id = ?1",
            [message_id],
            |row| row.get(0),
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ConversationKind, MessageStatus, NewMessage};

    fn poll_message(store: &Store, allow_multiple: bool) -> i64 {
        store.ensure_conversation("group", ConversationKind::Group).unwrap();
        let message = store
            .insert_message(&NewMessage {
                conversation_id: "group",
                author: "them",
                author_device: 1,
                sent_at: 100,
                received_at: 101,
                outgoing: false,
                body: "Lunch?",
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
        let poll = NewPoll {
            question: "Lunch?".into(),
            options: vec!["Pizza".into(), "Sushi".into(), "Salad".into()],
            allow_multiple,
        };
        store.insert_poll(message.id, &poll).unwrap();
        message.id
    }

    fn vote<'a>(voter: &'a str, options: &'a [u32], count: u32, timestamp: u64) -> NewVote<'a> {
        NewVote {
            voter,
            options,
            count,
            timestamp,
            from_sync: false,
        }
    }

    #[test]
    fn later_votes_replace_earlier_ones() {
        let store = Store::open_in_memory().unwrap();
        let id = poll_message(&store, false);
        assert_eq!(store.find_poll("group", "them", 100).unwrap(), Some(id));
        assert!(store.apply_vote(id, &vote("alice", &[0], 1, 200)).unwrap());
        // An older vote coming late changes nothing.
        assert!(store.apply_vote(id, &vote("alice", &[1], 2, 300)).unwrap());
        assert!(!store.apply_vote(id, &vote("alice", &[0], 1, 400)).unwrap());
        // Taking it back leaves no vote.
        assert!(store.apply_vote(id, &vote("bob", &[2], 1, 250)).unwrap());
        assert!(store.apply_vote(id, &vote("bob", &[], 2, 260)).unwrap());
        let poll = store.message(id).unwrap().unwrap().poll.unwrap();
        assert_eq!(
            poll.votes,
            [Vote {
                voter: "alice".into(),
                options: vec![1],
            }]
        );
    }

    #[test]
    fn votes_must_fit_the_poll() {
        let store = Store::open_in_memory().unwrap();
        let single = poll_message(&store, false);
        assert!(!store.apply_vote(single, &vote("alice", &[0, 1], 1, 200)).unwrap());
        assert!(!store.apply_vote(single, &vote("alice", &[3], 1, 200)).unwrap());
        assert!(!store.apply_vote(single, &vote("alice", &[1, 1], 1, 200)).unwrap());
        assert!(store.apply_vote(single, &vote("alice", &[1], 1, 200)).unwrap());

        assert_eq!(store.end_poll(single).unwrap().as_deref(), Some("Lunch?"));
        assert_eq!(store.end_poll(single).unwrap(), None);
        assert!(!store.apply_vote(single, &vote("bob", &[0], 1, 300)).unwrap());
        assert!(store.message(single).unwrap().unwrap().poll.unwrap().ended);
    }

    #[test]
    fn polls_check_what_they_send_and_get() {
        let options = |count: usize| (0..count).map(|i| format!("Option {i}")).collect::<Vec<_>>();
        assert!(NewPoll::to_send("Lunch?", &options(2), false).is_some());
        assert!(NewPoll::to_send("  ", &options(2), false).is_none());
        assert!(NewPoll::to_send("Lunch?", &options(1), false).is_none());
        assert!(NewPoll::to_send("Lunch?", &options(11), false).is_none());
        let blank = NewPoll::to_send("Lunch?", &["A".into(), " ".into(), "B".into()], true).unwrap();
        assert_eq!(blank.options, ["A", "B"]);

        let received = NewPoll::from_proto(&blank.to_proto()).unwrap();
        assert_eq!(received, blank);
        let empty_option = proto::data_message::PollCreate {
            question: Some("Lunch?".into()),
            allow_multiple: None,
            options: vec!["A".into(), String::new()],
        };
        assert!(NewPoll::from_proto(&empty_option).is_none());
    }
}
