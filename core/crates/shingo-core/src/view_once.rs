//! View-once photos and videos, like Signal-Desktop's: ours from the
//! phone and invalid ones are erased as they come
//! (`handleDataMessage.preload.ts`, `isValidTapToView.std.ts`), others
//! open once and are erased then, with a viewed receipt to the sender and
//! a ViewOnceOpen sync to our devices (`markViewOnceMessageViewed` in
//! `MessageUpdater.preload.ts`), and those left unopened are erased after
//! a month (`tapToViewMessagesDeletionService.preload.ts`).

use rusqlite::{OptionalExtension as _, params};

use crate::messages::StoredMessage;
use crate::proto;
use crate::store::{Result, Store};

/// How long a view-once photo or video waits to be opened, Signal's
/// message queue time.
pub const MAX_AGE: u64 = 30 * 24 * 60 * 60 * 1000;

/// Whether a view-once message is one Signal opens: a single photo or
/// video and nothing else.
pub fn is_valid(message: &proto::DataMessage) -> bool {
    let [attachment] = message.attachments.as_slice() else {
        return false;
    };
    let content_type = attachment.content_type().to_ascii_lowercase();
    message.body().is_empty()
        && (content_type.starts_with("image/") || content_type.starts_with("video/"))
        && message.quote.is_none()
        && message.sticker.is_none()
        && message.contact.is_empty()
        && message.preview.is_empty()
}

impl Store {
    /// Makes a stored message view-once.
    pub fn mark_view_once(&self, id: i64) -> Result<()> {
        self.connection()
            .execute("UPDATE messages SET view_once = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Opens a view-once message we received: it's marked viewed and its
    /// photo or video erased. Returns it unless it was opened already.
    pub fn open_view_once(&self, id: i64) -> Result<Option<StoredMessage>> {
        let changed = self.connection().execute(
            "UPDATE messages SET viewed = 1
             WHERE id = ?1 AND view_once = 1 AND outgoing = 0 AND viewed = 0",
            [id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        self.remove_attachments(id)?;
        self.stored_message(id)
    }

    /// Opens the view-once message `author` sent at `sent_at`, as another
    /// of our devices did. Returns it unless it was opened already.
    pub fn open_view_once_by(&self, author: &str, sent_at: u64) -> Result<Option<i64>> {
        let id: Option<i64> = self
            .connection()
            .query_row(
                "SELECT id FROM messages
                 WHERE author = ?1 AND sent_at = ?2 AND view_once = 1 AND viewed = 0",
                params![author, sent_at as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            self.connection()
                .execute("UPDATE messages SET viewed = 1 WHERE id = ?1", [id])?;
            self.remove_attachments(id)?;
        }
        Ok(id)
    }

    /// Erases a view-once message's photo or video without it being
    /// opened, as one of ours or an invalid one.
    pub fn erase_view_once(&self, id: i64) -> Result<()> {
        self.remove_attachments(id)
    }

    /// Erases view-once photos and videos received before `before` that
    /// weren't opened. Returns the messages.
    pub fn erase_expired_view_once(&self, before: u64) -> Result<Vec<i64>> {
        let ids: Vec<i64> = {
            let connection = self.connection();
            let mut statement = connection.prepare(
                "SELECT m.id FROM messages m
                 WHERE m.view_once = 1 AND m.viewed = 0 AND m.received_at <= ?1
                    AND EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id)",
            )?;
            statement
                .query_map([before as i64], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for &id in &ids {
            self.remove_attachments(id)?;
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{
        AttachmentKind, AttachmentState, ConversationKind, MessageStatus, NewAttachment,
        NewMessage,
    };

    #[test]
    fn only_a_single_photo_or_video_is_valid() {
        let photo = proto::AttachmentPointer {
            content_type: Some("image/jpeg".into()),
            ..Default::default()
        };
        let mut message = proto::DataMessage {
            attachments: vec![photo.clone()],
            is_view_once: Some(true),
            ..Default::default()
        };
        assert!(is_valid(&message));
        message.body = Some("hi".into());
        assert!(!is_valid(&message));
        message.body = None;
        message.attachments.push(photo);
        assert!(!is_valid(&message));
        message.attachments = vec![proto::AttachmentPointer {
            content_type: Some("application/pdf".into()),
            ..Default::default()
        }];
        assert!(!is_valid(&message));
    }

    #[test]
    fn view_once_opens_once_and_expires() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let photo = NewAttachment {
            kind: AttachmentKind::Image,
            content_type: "image/jpeg".into(),
            file_name: None,
            size: 100,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: Some(vec![0]),
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Queued,
            waveform: None,
            duration: None,
        };
        let insert = |sent_at: u64| {
            let message = store
                .insert_message(&NewMessage {
                    conversation_id: "them",
                    author: "them",
                    author_device: 1,
                    sent_at,
                    received_at: sent_at,
                    outgoing: false,
                    body: "",
                    status: MessageStatus::Delivered,
                    attachments: std::slice::from_ref(&photo),
                    quote: None,
                    expire_timer: 0,
                    expires_at: None,
                    body_ranges: &[],
                    link_preview: None,
                })
                .unwrap()
                .unwrap();
            store.mark_view_once(message.id).unwrap();
            message.id
        };
        let first = insert(100);
        let loaded = store.message(first).unwrap().unwrap();
        assert!(loaded.view_once && !loaded.viewed);
        assert_eq!(loaded.attachments.len(), 1);

        assert!(store.open_view_once(first).unwrap().is_some());
        let opened = store.message(first).unwrap().unwrap();
        assert!(opened.viewed && opened.attachments.is_empty());
        assert!(store.open_view_once(first).unwrap().is_none());

        // Another device opened it.
        let second = insert(200);
        assert_eq!(store.open_view_once_by("them", 200).unwrap(), Some(second));
        assert!(store.open_view_once_by("them", 200).unwrap().is_none());

        // Unopened for long enough, it's gone without being viewed.
        let third = insert(300);
        let fresh = insert(5000);
        assert_eq!(store.erase_expired_view_once(1000).unwrap(), [third]);
        let expired = store.message(third).unwrap().unwrap();
        assert!(!expired.viewed && expired.attachments.is_empty());
        assert_eq!(store.message(fresh).unwrap().unwrap().attachments.len(), 1);
    }
}
