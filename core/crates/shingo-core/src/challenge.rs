//! The captcha the server may want before it takes more messages from us,
//! as when we write to many strangers, like Signal-Desktop's
//! `ChallengeHandler` (`ts/challenge.dom.ts`). What it turned down waits
//! in the outbox until the user solved one, or as long as the server says.

use std::sync::Arc;
use std::time::Duration;

use http::{HeaderMap, HeaderValue, Method};
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_net::chat::Request;
use libsignal_net_chat::api::{ChallengeOption, RateLimitChallenge};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::outbox::Hold;
use crate::outgoing::SendError;
use crate::store::{self, Store};
use crate::{Event, EventQueue, Shared, now_millis};

/// What the server asked for last, for the next start too.
const ITEM: &str = "captcha";
/// How long that's good for, Signal-Desktop's `DEFAULT_EXPIRE_AFTER`.
const MAX_AGE: u64 = 24 * 60 * 60 * 1000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Seconds to wait when the server doesn't say how long.
const DEFAULT_WAIT: u64 = 60;

/// Why the server doesn't take something.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Challenge {
    /// Names the challenge in the answer, if a captcha is one.
    token: Option<String>,
    /// Seconds after which it may go without an answer.
    retry_after: Option<u64>,
}

impl Challenge {
    /// Reads the body of a 428.
    pub fn parse(body: &[u8], retry_after: Option<u64>) -> Self {
        #[derive(Deserialize)]
        struct Body {
            token: String,
            options: Vec<String>,
        }

        let token = serde_json::from_slice::<Body>(body)
            .ok()
            .filter(|body| body.options.iter().any(|option| option == "captcha"))
            .map(|body| body.token);
        Self { token, retry_after }
    }

    /// How long until it may go without an answer, in milliseconds.
    pub fn wait(&self) -> u64 {
        self.retry_after.unwrap_or(DEFAULT_WAIT).max(1) * 1000
    }

    pub fn asks_for_captcha(&self) -> bool {
        self.token.is_some()
    }

    /// Whether there's no other way than the captcha.
    pub fn needs_captcha(&self) -> bool {
        self.asks_for_captcha() && self.retry_after.is_none()
    }

    /// Asks the user, whose message or call was turned down.
    pub fn ask(&self, store: &Store, queue: &EventQueue) {
        let Some(token) = &self.token else {
            log::error!("the server asks for something other than a captcha");
            return;
        };
        let asked = Asked {
            token: token.clone(),
            at: now_millis(),
        };
        match store.put_item(ITEM, &asked) {
            Ok(()) => queue.push(CaptchaState::Needed.into()),
            Err(error) => log::error!("database error: {error}"),
        }
    }
}

impl From<RateLimitChallenge> for Challenge {
    fn from(challenge: RateLimitChallenge) -> Self {
        Self {
            token: Some(challenge.token)
                .filter(|_| challenge.options.contains(&ChallengeOption::Captcha)),
            retry_after: challenge.retry_later.map(|later| later.retry_after_seconds.into()),
        }
    }
}

/// How far the user is with a captcha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptchaState {
    /// They're to solve one, or messages stay here.
    Needed,
    /// The server looks at theirs.
    Checking,
    Solved,
    Failed,
}

impl From<CaptchaState> for Event {
    fn from(state: CaptchaState) -> Self {
        Self::Captcha { state }
    }
}

#[derive(Serialize, Deserialize)]
struct Asked {
    token: String,
    at: u64,
}

impl Store {
    fn asked_for_captcha(&self) -> store::Result<Option<Asked>> {
        let asked: Option<Asked> = self.item(ITEM)?;
        Ok(asked.filter(|asked| now_millis().saturating_sub(asked.at) < MAX_AGE))
    }

    /// Whether messages wait for a captcha, in a chat or at all.
    fn waits_for_captcha(&self, conversation_id: Option<&str>) -> store::Result<bool> {
        Ok(self.connection().query_row(
            "SELECT EXISTS (
                SELECT 1 FROM outbox o CROSS JOIN messages m ON m.id = o.message_id
                WHERE o.held = ?1 AND m.conversation_id = COALESCE(?2, m.conversation_id)
             ) OR EXISTS (
                SELECT 1 FROM undelivered u JOIN send_log l ON l.id = u.log_id
                WHERE u.held = ?1 AND l.conversation_id = COALESCE(?2, l.conversation_id))",
            params![Hold::Captcha.column(), conversation_id],
            |row| row.get(0),
        )?)
    }

    /// What waits for a captcha is tried `at` some time.
    fn release_from_captcha(&self, at: u64) -> store::Result<()> {
        let connection = self.connection();
        for table in ["outbox", "undelivered"] {
            connection.execute(
                &format!("UPDATE {table} SET held = ?1, retry_at = ?2 WHERE held = ?3"),
                params![Hold::Nothing.column(), at as i64, Hold::Captcha.column()],
            )?;
        }
        Ok(())
    }
}

impl Shared {
    /// Asks for the captcha that was still to be solved when Shingo quit.
    pub(crate) fn ask_for_captcha_again(&self) -> store::Result<()> {
        if !self.store.waits_for_captcha(None)? {
            return self.store.remove_item(ITEM);
        }
        if self.store.asked_for_captcha()?.is_some() {
            self.queue.push(CaptchaState::Needed.into());
            return Ok(());
        }
        self.store.release_from_captcha(0)
    }

    /// Something new was written in a chat. If messages wait for a captcha
    /// there, the user is asked again, like Signal-Desktop's `maybeSolve`:
    /// they may have skipped it.
    pub(crate) fn remind_of_captcha(&self, conversation_id: &str) -> store::Result<()> {
        if self.store.asked_for_captcha()?.is_some()
            && self.store.waits_for_captcha(Some(conversation_id))?
        {
            self.queue.push(CaptchaState::Needed.into());
        }
        Ok(())
    }

    /// Whether what isn't worth a captcha is better not sent to a chat,
    /// from Signal-Desktop's `sendTypingMessage`: while the server asks
    /// for one, and someone there takes no sealed messages.
    pub(crate) fn spares_captcha(&self, conversation_id: &str) -> store::Result<bool> {
        use crate::sealed_sender::SealedSender;

        if self.store.asked_for_captcha()?.is_none() {
            return Ok(false);
        }
        let members = match self.store.group(conversation_id)? {
            Some(group) => group.members,
            None => vec![conversation_id.to_owned()],
        };
        for member in members {
            if self.store.sealed_sender(&member)?.0 == SealedSender::Disabled {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The user solved a captcha: once the server knows, what waits goes.
    pub(crate) async fn answer_captcha(self: Arc<Self>, captcha: String) {
        // Each is for one answer.
        let asked = self
            .store
            .asked_for_captcha()
            .and_then(|asked| self.store.remove_item(ITEM).map(|()| asked));
        let asked = match asked {
            Ok(Some(asked)) => asked,
            Ok(None) => {
                log::info!("a captcha was solved that nobody asked for");
                return;
            }
            Err(error) => {
                log::error!("database error: {error}");
                return;
            }
        };
        self.queue.push(CaptchaState::Checking.into());
        let (state, wait) = match self.send_captcha(&asked.token, &captcha).await {
            Ok(()) => (CaptchaState::Solved, 0),
            // Unless there were too many, the messages are tried again
            // right away, and with them the server asks for another one.
            Err(error) => {
                log::error!("the server didn't take the captcha: {error}");
                let wait = match error {
                    SendError::RateLimited(seconds) => seconds.max(1) * 1000,
                    _ => 0,
                };
                (CaptchaState::Failed, wait)
            }
        };
        if let Err(error) = self.store.release_from_captcha(now_millis() + wait) {
            log::error!("database error: {error}");
        }
        self.queue.push(state.into());
        self.wanted.outbox.notify_one();
    }

    /// Signal-Desktop's `sendChallengeResponse`
    /// (`ts/textsecure/WebAPI.preload.ts`).
    async fn send_captcha(&self, token: &str, captcha: &str) -> Result<(), SendError> {
        if crate::offline() {
            return fake_check(captcha).await;
        }
        let chat = self.connection().await.ok_or(SendError::Offline)?;
        let answer = json!({"type": "captcha", "token": token, "captcha": captcha});
        let json = HeaderValue::from_static("application/json");
        let request = Request {
            method: Method::PUT,
            path: "/v1/challenge".parse().expect("valid path"),
            headers: HeaderMap::from_iter([(http::header::CONTENT_TYPE, json)]),
            body: Some(answer.to_string().into_bytes().into()),
        };
        let response = chat
            .send(request, REQUEST_TIMEOUT)
            .await
            .map_err(|error| SendError::Connection(error.to_string()))?;
        if !response.status.is_success() {
            return Err(SendError::from_response(&response, "captcha"));
        }
        Ok(())
    }

    /// Our connection, once there is one: the browser may have started
    /// Shingo with the captcha.
    async fn connection(&self) -> Option<Arc<AuthenticatedChatConnection>> {
        let connected = async {
            loop {
                if let Some(chat) = self.chat.read().await.clone() {
                    return chat;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(REQUEST_TIMEOUT, connected).await.ok()
    }

    /// For `SHINGO_FAKE_CAPTCHA`: one is needed, which "right" solves.
    pub(crate) fn fake_captcha(&self) {
        let challenge = Challenge {
            token: Some("fake".into()),
            retry_after: None,
        };
        challenge.ask(&self.store, &self.queue);
    }
}

async fn fake_check(captcha: &str) -> Result<(), SendError> {
    tokio::time::sleep(Duration::from_secs(2)).await;
    match captcha {
        "right" => Ok(()),
        _ => Err(SendError::Refused("a fake captcha".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::{Us, a_moment, until};
    use crate::messages::MessageStatus;

    impl Us {
        /// How the user was told about captchas since the last time.
        fn asked(&self) -> Vec<CaptchaState> {
            let mut events = self.shared.queue.events.lock().unwrap();
            events
                .drain(..)
                .filter_map(|event| match event {
                    Event::Captcha { state } => Some(state),
                    _ => None,
                })
                .collect()
        }

        async fn solve(&self) {
            self.shared.clone().answer_captcha("solved".into()).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_captcha_lets_everything_go() {
        let us = Us::new();
        let (alice, bob, carol) = (us.meet(1), us.meet(2), us.meet(3));
        for who in [&alice, &bob] {
            us.server.refuse(who, 428, &["retry-after: 3600"]);
        }
        us.connect().await;
        let one = us.write(&alice, "one");
        let two = us.write(&alice, "two");
        let bobs = us.write(&bob, "hi bob");
        // It's only about them.
        let carols = us.write(&carol, "hi carol");
        us.settles_as(carols, MessageStatus::Sent).await;
        until(|| us.server.tries(&alice) == 1 && us.server.tries(&bob) == 1).await;
        a_moment().await;
        assert_eq!(us.server.tries(&alice), 1);
        assert_eq!(us.message(one).status, MessageStatus::Sending);
        let asked = us.asked();
        assert!(!asked.is_empty() && asked.iter().all(|state| *state == CaptchaState::Needed));

        us.solve().await;
        assert_eq!(us.asked(), [CaptchaState::Checking, CaptchaState::Solved]);
        us.settles_as(two, MessageStatus::Sent).await;
        us.settles_as(bobs, MessageStatus::Sent).await;
        assert_eq!(us.server.texts(&alice), ["one", "two"]);
        let answers = us.server.captchas();
        let [answer] = answers.as_slice() else {
            panic!("{answers:?}");
        };
        assert_eq!((&answer["type"], &answer["captcha"]), (&json!("captcha"), &json!("solved")));
        // The one it asked for last.
        assert!([json!(format!("{alice} 1")), json!(format!("{bob} 1"))].contains(&answer["token"]));
        // Nobody asked for another.
        us.solve().await;
        assert!(us.asked().is_empty());
        assert_eq!(us.server.captchas().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_captcha_it_doesnt_take_is_followed_by_another() {
        let us = Us::new();
        let alice = us.meet(1);
        us.server.refuse(&alice, 428, &[]);
        us.server.refuse("challenge", 428, &[]);
        us.connect().await;
        let id = us.write(&alice, "hello");
        until(|| us.server.tries(&alice) == 1).await;
        until(|| us.shared.store.waits_for_captcha(Some(&alice)).unwrap()).await;
        us.asked();
        us.solve().await;
        until(|| us.server.tries(&alice) == 2).await;
        until(|| us.shared.store.asked_for_captcha().unwrap().is_some()).await;
        a_moment().await;
        use CaptchaState::{Checking, Failed, Needed};
        assert_eq!(us.asked(), [Checking, Failed, Needed]);

        // Too many were solved: the next try waits.
        us.server.refuse("challenge", 429, &["retry-after: 3600"]);
        us.solve().await;
        assert_eq!(us.asked(), [Checking, Failed]);
        a_moment().await;
        assert_eq!(us.server.tries(&alice), 2);
        assert!(us.asked().is_empty());
        assert_eq!(us.message(id).status, MessageStatus::Sending);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_captcha_can_be_put_off() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        us.server.refuse(&alice, 428, &["retry-after: 3600"]);
        us.connect().await;
        let id = us.write(&alice, "one");
        until(|| us.shared.store.waits_for_captcha(None).unwrap()).await;
        assert_eq!(us.asked(), [CaptchaState::Needed]);
        // Writing there again needs it again, elsewhere it doesn't.
        us.write(&bob, "hi bob");
        assert!(us.asked().is_empty());
        us.write(&alice, "two");
        assert_eq!(us.asked(), [CaptchaState::Needed]);
        // So does the next start.
        let us = us.restart();
        us.shared.ask_for_captcha_again().unwrap();
        assert_eq!(us.asked(), [CaptchaState::Needed]);
        us.connect().await;
        a_moment().await;
        assert_eq!(us.server.tries(&alice), 1);
        us.solve().await;
        us.settles_as(id, MessageStatus::Sent).await;
        us.shared.ask_for_captcha_again().unwrap();
        assert_eq!(us.asked(), [CaptchaState::Checking, CaptchaState::Solved]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_server_may_do_without_after_a_while() {
        let us = Us::new();
        let alice = us.meet(1);
        us.server.refuse(&alice, 428, &["retry-after: 1"]);
        us.connect().await;
        let id = us.write(&alice, "hello");
        until(|| us.shared.store.waits_for_captcha(None).unwrap()).await;
        us.server.accept(&alice);
        us.settles_as(id, MessageStatus::Sent).await;
        assert!(!us.shared.store.waits_for_captcha(None).unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn group_members_get_it_after_the_captcha() {
        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        us.server.refuse(&bob, 428, &["retry-after: 3600"]);
        us.connect().await;
        let id = us.write(&group, "hello all");
        us.settles_as(id, MessageStatus::Sent).await;
        until(|| us.shared.store.waits_for_captcha(Some(&group)).unwrap()).await;
        a_moment().await;
        assert_eq!(us.asked(), [CaptchaState::Needed]);
        assert_eq!(us.server.tries(&bob), 1);
        assert!(us.server.texts(&bob).is_empty());
        us.solve().await;
        until(|| us.server.texts(&bob) == ["hello all"]).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_shingo_sends_by_itself_asks_for_none() {
        use crate::receipts::ReceiptKind;
        use crate::sealed_sender::SealedSender;

        let us = Us::new();
        let (alice, bob) = (us.meet(1), us.meet(2));
        let group = us.group(&[&alice, &bob]);
        let store = &us.shared.store;
        store.set_sealed_sender(&bob, SealedSender::Enabled).unwrap();
        us.server.refuse(&alice, 428, &["retry-after: 3600"]);
        us.connect().await;
        us.catch_up();
        store.queue_receipt(ReceiptKind::Delivered, &alice, &alice, 1000).unwrap();
        us.shared.wanted.receipts.notify_one();
        until(|| us.server.tries(&alice) == 1).await;
        a_moment().await;
        assert!(us.asked().is_empty());
        // Typing only spares it where one is asked for.
        assert!(!us.shared.spares_captcha(&alice).unwrap());
        us.write(&alice, "hello");
        until(|| us.asked() == [CaptchaState::Needed]).await;
        assert!(us.shared.spares_captcha(&alice).unwrap());
        assert!(us.shared.spares_captcha(&group).unwrap());
        assert!(!us.shared.spares_captcha(&bob).unwrap());
    }

    #[test]
    fn challenges_are_read() {
        let body = br#"{"token": "abc", "options": ["pushChallenge", "captcha"]}"#;
        let challenge = Challenge::parse(body, Some(7));
        assert!(challenge.asks_for_captcha() && !challenge.needs_captcha());
        assert_eq!(challenge.wait(), 7000);
        assert!(Challenge::parse(body, None).needs_captcha());
        // Only phones get those.
        let challenge = Challenge::parse(br#"{"token": "abc", "options": ["pushChallenge"]}"#, None);
        assert!(!challenge.asks_for_captcha());
        assert_eq!(challenge.wait(), 60_000);
        assert_eq!(Challenge::parse(b"", None), Challenge::default());
    }
}
