//! What we tell our other devices, so they do the same: what was read,
//! blocked and deleted here, calls. Most of it is queued and tried for a
//! day like messages are (`outbox`), as in Signal-Desktop's
//! `ts/jobs/singleProtoJobQueue.preload.ts`; what it looks like comes from
//! its `ts/textsecure/SendMessage.preload.ts`.

use proto::conversation_identifier::Identifier;
use proto::sync_message::{self, Content, delete_for_me};
use rand::Rng as _;

use crate::messages::AddressableMessage;
use crate::{Shared, encoding, now_millis, proto, store};

/// How many deleted messages go at once, Signal-Desktop's
/// `MAX_MESSAGE_COUNT`.
pub(crate) const MAX_DELETES: usize = 500;

/// Random bytes that hide how long a message is, Signal-Desktop's
/// `getRandomPadding`.
pub(crate) fn random_padding() -> Vec<u8> {
    let mut padding = vec![0; rand::rng().random_range(1..=512)];
    rand::rng().fill(padding.as_mut_slice());
    padding
}

fn padded(message: proto::SyncMessage) -> proto::Content {
    proto::Content {
        content: Some(proto::content::Content::SyncMessage(proto::SyncMessage {
            padding: Some(random_padding()),
            ..message
        })),
        ..Default::default()
    }
}

/// What our other devices get for this.
pub(crate) fn message(content: Content) -> proto::Content {
    padded(proto::SyncMessage {
        content: Some(content),
        ..Default::default()
    })
}

/// The messages we read here, as (author, sent_at).
pub(crate) fn read(messages: &[(String, u64)]) -> proto::Content {
    padded(proto::SyncMessage {
        read: messages
            .iter()
            .map(|(author, sent_at)| sync_message::Read {
                sender_aci: Some(author.clone()),
                timestamp: Some(*sent_at),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })
}

/// The voice messages we played here, as (author, sent_at).
pub(crate) fn viewed(messages: &[(String, u64)]) -> proto::Content {
    padded(proto::SyncMessage {
        viewed: messages
            .iter()
            .map(|(author, sent_at)| sync_message::Viewed {
                sender_aci: Some(author.clone()),
                timestamp: Some(*sent_at),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })
}

/// A view-once photo or video we opened, for them to erase too.
pub(crate) fn view_once_open(author: &str, sent_at: u64) -> proto::Content {
    message(Content::ViewOnceOpen(sync_message::ViewOnceOpen {
        sender_aci: Some(author.to_owned()),
        timestamp: Some(sent_at),
        ..Default::default()
    }))
}

pub(crate) fn request(what: sync_message::request::Type) -> Content {
    Content::Request(sync_message::Request {
        r#type: Some(what.into()),
    })
}

/// Our profile changed, so they fetch it.
pub(crate) fn profile_changed() -> Content {
    Content::FetchLatest(sync_message::FetchLatest {
        r#type: Some(sync_message::fetch_latest::Type::LocalProfile.into()),
    })
}

/// We verified, or unverified, a contact's key.
pub(crate) fn verified(
    contact: &str,
    identity_key: &[u8],
    state: proto::verified::State,
) -> Content {
    Content::Verified(proto::Verified {
        destination_aci: Some(contact.to_owned()),
        identity_key: Some(identity_key.to_vec()),
        state: Some(state.into()),
        null_message: Some(random_padding()),
        ..Default::default()
    })
}

/// How we answered a chat: blocking, unblocking (accepting) or reporting
/// it. Nothing for what's no chat with a person or a group.
pub(crate) fn message_request_response(
    conversation_id: &str,
    response: sync_message::message_request_response::Type,
) -> Option<Content> {
    let mut answer = sync_message::MessageRequestResponse {
        r#type: Some(response.into()),
        ..Default::default()
    };
    match conversation(conversation_id).identifier? {
        Identifier::ThreadGroupId(group_id) => answer.group_id = Some(group_id),
        Identifier::ThreadServiceId(person) => {
            let person = libsignal_core::ServiceId::parse_from_service_id_string(&person)?;
            answer.thread_aci = Some(person.service_id_string());
            answer.thread_aci_binary = Some(person.service_id_binary());
        }
        _ => return None,
    }
    Some(Content::MessageRequestResponse(answer))
}

/// How other devices refer to a chat.
fn conversation(id: &str) -> proto::ConversationIdentifier {
    let identifier = match id.strip_prefix("group:").and_then(encoding::decode_base64) {
        Some(group_id) => Identifier::ThreadGroupId(group_id),
        None => Identifier::ThreadServiceId(id.to_owned()),
    };
    proto::ConversationIdentifier {
        identifier: Some(identifier),
    }
}

/// How they refer to a message: by author and sent time.
fn addressable(author: &str, sent_at: u64) -> proto::AddressableMessage {
    proto::AddressableMessage {
        author: Some(proto::addressable_message::Author::AuthorServiceId(
            author.to_owned(),
        )),
        sent_timestamp: Some(sent_at),
    }
}

/// Messages we deleted here, as (chat, author, sent_at).
pub(crate) fn deleted_messages(deleted: &[(String, String, u64)]) -> Content {
    let mut chats: Vec<delete_for_me::MessageDeletes> = Vec::new();
    for (conversation_id, author, sent_at) in deleted {
        let conversation = Some(conversation(conversation_id));
        let message = addressable(author, *sent_at);
        match chats.iter_mut().find(|chat| chat.conversation == conversation) {
            Some(chat) => chat.messages.push(message),
            None => chats.push(delete_for_me::MessageDeletes {
                conversation,
                messages: vec![message],
            }),
        }
    }
    Content::DeleteForMe(sync_message::DeleteForMe {
        message_deletes: chats,
        ..Default::default()
    })
}

/// A chat whose messages we deleted: the ones up to the newest of `recent`
/// they have (or of `lasting`, the newest that don't disappear, if they
/// have none of those). With `full` the chat leaves their chat list too; a
/// chat with nothing they could find in it just goes. Mirrors
/// Signal-Desktop's `destroyMessagesInner` in
/// `ts/models/conversations.preload.ts`.
pub(crate) fn deleted_chat(
    conversation_id: &str,
    recent: &[AddressableMessage],
    lasting: &[AddressableMessage],
    full: bool,
) -> Content {
    let conversation = Some(conversation(conversation_id));
    let named = |messages: &[AddressableMessage]| {
        messages
            .iter()
            .map(|message| addressable(&message.author, message.sent_at))
            .collect()
    };
    Content::DeleteForMe(if recent.is_empty() {
        sync_message::DeleteForMe {
            local_only_conversation_deletes: vec![delete_for_me::LocalOnlyConversationDelete {
                conversation,
            }],
            ..Default::default()
        }
    } else {
        sync_message::DeleteForMe {
            conversation_deletes: vec![delete_for_me::ConversationDelete {
                conversation,
                most_recent_messages: named(recent),
                most_recent_non_expiring_messages: named(lasting),
                is_full_delete: Some(full),
            }],
            ..Default::default()
        }
    })
}

/// A call link we made, Signal-Desktop's `sendCallLinkUpdateSync`.
pub(crate) fn call_link(root_key: Vec<u8>, admin_key: Option<Vec<u8>>) -> Content {
    Content::CallLinkUpdate(sync_message::CallLinkUpdate {
        root_key: Some(root_key),
        admin_passkey: admin_key,
        r#type: Some(sync_message::call_link_update::Type::Update.into()),
    })
}

/// We cleared the call history up to `before`, Signal-Desktop's
/// `clearCallHistoryDataAndSync`.
pub(crate) fn call_log_cleared(before: u64) -> Content {
    Content::CallLogEvent(sync_message::CallLogEvent {
        r#type: Some(sync_message::call_log_event::Type::Clear.into()),
        timestamp: Some(before),
        ..Default::default()
    })
}

/// The version of Shingo that last asked the phone for its lists.
const SYNCS_REQUESTED_ITEM: &str = "syncs_requested";

impl Shared {
    /// Asks the phone for its contacts, which have each chat's
    /// disappearing message timer, for its settings and whom it blocked:
    /// after linking and with each new version, like Signal-Desktop's
    /// `sendSyncRequests`.
    pub(crate) fn request_syncs(&self) -> store::Result<()> {
        use sync_message::request::Type;
        let version = env!("CARGO_PKG_VERSION");
        if self.store.item::<String>(SYNCS_REQUESTED_ITEM)?.as_deref() == Some(version) {
            return Ok(());
        }
        for what in [Type::Contacts, Type::Configuration, Type::Blocked] {
            self.tell_devices(request(what));
        }
        self.store.put_item(SYNCS_REQUESTED_ITEM, &version)
    }

    /// Tells our other devices something, once we're connected.
    pub(crate) fn tell_devices(&self, content: Content) {
        if let Some(account) = self.linked_account() {
            self.queue_content(&account.aci, &message(content), now_millis());
        }
    }

    /// Sends someone our profile key, so they see who we are, like
    /// Signal-Desktop's `sendProfileKey`.
    pub(crate) fn send_profile_key(&self, person: &str) {
        let Some(account) = self.linked_account() else {
            return;
        };
        let timestamp = now_millis();
        let content = proto::Content {
            content: Some(proto::content::Content::DataMessage(proto::DataMessage {
                profile_key: Some(account.profile_key),
                flags: Some(proto::data_message::Flags::ProfileKeyUpdate as u32),
                timestamp: Some(timestamp),
                ..Default::default()
            })),
            ..Default::default()
        };
        self.queue_content(person, &content, timestamp);
    }

    fn queue_content(&self, recipient: &str, content: &proto::Content, timestamp: u64) {
        match self.store.queue_content(recipient, content, timestamp) {
            Ok(()) => self.wanted.outbox.notify_one(),
            Err(error) => log::error!("database error: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use proto::sync_message::message_request_response::Type;

    use super::*;
    use crate::fake_server::{OUR_ACI, Us, a_moment, key, until};
    use crate::messages::MessageStatus;

    impl Us {
        /// What our phone was told, besides transcripts.
        fn phone_heard(&self) -> Vec<Content> {
            self.server
                .synced()
                .into_iter()
                .inspect(|sync| assert!(!sync.padding().is_empty()))
                .filter_map(|sync| sync.content)
                .filter(|content| !matches!(content, Content::Sent(_)))
                .collect()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_block_made_offline_reaches_the_phone() {
        let us = Us::new();
        let alice = us.meet(1);
        us.shared.clone().set_blocked(alice.clone(), true).await;
        a_moment().await;
        assert!(us.phone_heard().is_empty());

        // Also after a restart, and once only.
        let us = us.restart();
        us.connect().await;
        until(|| us.phone_heard().len() == 1).await;
        let us = us.restart();
        us.connect().await;
        a_moment().await;
        let heard = us.phone_heard();
        assert_eq!(heard.len(), 1);
        let Content::MessageRequestResponse(answer) = &heard[0] else {
            panic!("{heard:?}");
        };
        assert_eq!(answer.r#type(), Type::Block);
        assert_eq!(answer.thread_aci(), alice);
        assert_eq!(answer.group_id, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn accepting_someone_tells_the_phone_and_them() {
        let us = Us::new();
        let alice = us.meet(1);
        us.shared
            .clone()
            .answer_message_request(alice.clone(), crate::MessageRequestAnswer::Accept)
            .await;
        us.connect().await;
        until(|| us.phone_heard().len() == 1 && us.server.inbox(&alice).len() == 1).await;
        assert!(matches!(
            &us.phone_heard()[0],
            Content::MessageRequestResponse(answer) if answer.r#type() == Type::Accept
        ));
        let got = us.server.inbox(&alice).remove(0);
        let Some(proto::content::Content::DataMessage(data)) = got.content.content else {
            panic!("{got:?}");
        };
        assert_eq!(data.flags(), proto::data_message::Flags::ProfileKeyUpdate as u32);
        assert_eq!(data.profile_key, us.shared.linked_account().map(|us| us.profile_key));
        // Whoever gets it checks that these are the same.
        assert_eq!(data.timestamp, Some(got.timestamp));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deletes_made_offline_reach_the_phone() {
        let us = Us::new();
        let alice = us.meet(1);
        us.connect().await;
        let one = us.write(&alice, "one");
        let two = us.write(&alice, "two");
        us.settles_as(two, MessageStatus::Sent).await;
        let (one, two) = (us.message(one), us.message(two));
        us.disconnect().await;

        us.shared.clone().delete_messages(vec![one.id], false).await;
        us.shared.delete_conversation(&alice, false);
        assert!(us.shared.store.message(one.id).unwrap().is_none());
        us.connect().await;
        until(|| us.phone_heard().len() == 2).await;
        let heard = us.phone_heard();
        assert_eq!(
            heard[0],
            deleted_messages(&[(alice.clone(), OUR_ACI.to_owned(), one.sent_at)])
        );
        let recent = [AddressableMessage {
            author: OUR_ACI.to_owned(),
            sent_at: two.sent_at,
            disappearing: false,
        }];
        assert_eq!(heard[1], deleted_chat(&alice, &recent, &[], true));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_busy_server_hears_of_a_verification_later() {
        let us = Us::new();
        let alice = us.meet(1);
        let identity = *key().identity_key();
        let aci = libsignal_core::Aci::parse_from_service_id_string(&alice).unwrap();
        let outgoing = us.shared.outgoing.lock().unwrap().clone().unwrap();
        outgoing.update_identity(aci, identity).await.unwrap();
        us.server.refuse(OUR_ACI, 503, &[]);
        us.connect().await;
        us.shared.set_verified(&alice, true);
        until(|| us.server.tries(OUR_ACI) > 1).await;
        us.server.accept(OUR_ACI);
        until(|| us.phone_heard().len() == 1).await;
        let heard = us.phone_heard();
        let Content::Verified(verified) = &heard[0] else {
            panic!("{heard:?}");
        };
        assert_eq!(verified.destination_aci(), alice);
        assert_eq!(verified.identity_key(), &*identity.serialize());
        assert_eq!(verified.state(), proto::verified::State::Verified);
        // They don't hear anything.
        assert_eq!(us.server.tries(&alice), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_phone_is_asked_for_its_lists_once() {
        use sync_message::request::Type;
        let us = Us::new();
        us.shared.request_syncs().unwrap();
        us.connect().await;
        until(|| us.phone_heard().len() == 3).await;
        us.shared.request_syncs().unwrap();
        a_moment().await;
        assert_eq!(
            us.phone_heard(),
            [Type::Contacts, Type::Configuration, Type::Blocked].map(request)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_keys_come_from_the_phone() {
        let us = Us::new();
        us.connect().await;
        let asked = || {
            let request = request(sync_message::request::Type::Keys);
            us.phone_heard().into_iter().filter(|heard| *heard == request).count()
        };
        us.shared.request_keys();
        until(|| asked() == 1).await;
        us.shared.request_keys();
        a_moment().await;
        assert_eq!(asked(), 1);

        let pool = libsignal_account_keys::AccountEntropyPool::generate(&mut rand::rng());
        let keys = sync_message::Keys {
            account_entropy_pool: Some(pool.to_string()),
            ..Default::default()
        };
        let encoded = prost::Message::encode_to_vec(&keys);
        us.shared.store.put_item(crate::account::NEW_KEYS_ITEM, &encoded).unwrap();
        us.shared.take_new_keys().unwrap();
        for account in [us.shared.account(), crate::Account::load(&us.shared.store).unwrap()] {
            let account = account.unwrap();
            assert_eq!(account.account_entropy_pool, keys.account_entropy_pool);
            assert_eq!(account.master_key, None);
            crate::storage::storage_key(&account).unwrap();
        }
        let left: Option<Vec<u8>> = us.shared.store.item(crate::account::NEW_KEYS_ITEM).unwrap();
        assert!(left.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_profile_key_goes_with_what_we_send() {
        let us = Us::new();
        let alice = us.meet(1);
        us.connect().await;
        let sent = us.write(&alice, "one");
        us.settles_as(sent, MessageStatus::Sent).await;
        us.shared.follow_profile_key(&[42; 32]);
        let sent = us.write(&alice, "two");
        us.settles_as(sent, MessageStatus::Sent).await;
        let keys: Vec<Vec<u8>> = us
            .server
            .inbox(&alice)
            .into_iter()
            .filter_map(|received| match received.content.content {
                Some(proto::content::Content::DataMessage(data)) => data.profile_key,
                _ => None,
            })
            .collect();
        assert_eq!(keys.len(), 2);
        assert_ne!(keys[0], keys[1]);
        assert_eq!(keys[1], [42; 32]);
        // After a restart too.
        assert_eq!(us.restart().shared.linked_account().unwrap().profile_key, [42; 32]);
    }

    #[test]
    fn chats_are_named_by_person_or_group() {
        let response = |id: &str| match message_request_response(id, Type::Delete) {
            Some(Content::MessageRequestResponse(answer)) => Some(answer),
            _ => None,
        };
        let person = response(OUR_ACI).unwrap();
        assert_eq!(person.thread_aci.as_deref(), Some(OUR_ACI));
        assert_eq!(person.thread_aci_binary.as_deref(), Some(&[0xff; 16][..]));
        let group = response("group:AQID").unwrap();
        assert_eq!(group.group_id.as_deref(), Some(&[1, 2, 3][..]));
        assert_eq!(group.thread_aci, None);
        assert!(response("nobody").is_none());
    }

    #[test]
    fn deleted_messages_go_by_chat() {
        let deleted = [("a", 1), ("b", 2), ("a", 3)]
            .map(|(chat, sent_at)| (chat.to_owned(), "me".to_owned(), sent_at));
        let Content::DeleteForMe(delete) = deleted_messages(&deleted) else {
            panic!();
        };
        let counts: Vec<usize> =
            delete.message_deletes.iter().map(|chat| chat.messages.len()).collect();
        assert_eq!(counts, [2, 1]);
    }
}
