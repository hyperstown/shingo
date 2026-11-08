//! Texts longer than a message body may be, like Signal-Desktop's
//! (`ts/util/longAttachment.std.ts`): the body goes cut short, and the
//! full text as an attachment of type `text/x-signal-plain`, which takes
//! the body's place once downloaded
//! (`ts/messageModifiers/AttachmentDownloads.preload.ts`). It is no file
//! of the message: we keep it at position -2, out of the message's list.

use rusqlite::{OptionalExtension as _, params};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::messages::{AttachmentKind, AttachmentState, NewAttachment, insert_attachment_row};
use crate::store::{Result, Store};

pub const CONTENT_TYPE: &str = "text/x-signal-plain";
/// Where a message's long text is among its attachments.
pub(crate) const POSITION: i64 = -2;
/// The longest body that goes as it is, `MAX_MESSAGE_BODY_BYTE_LENGTH`.
pub const MAX_BODY_BYTES: usize = 2 * 1024;
/// The longest text we send or download,
/// `MAX_BODY_ATTACHMENT_BYTE_LENGTH`.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

pub fn is_content_type(content_type: &str) -> bool {
    content_type.eq_ignore_ascii_case(CONTENT_TYPE)
}

pub fn is_long_text(attachment: &NewAttachment) -> bool {
    is_content_type(&attachment.content_type)
}

/// Whether a body has to go as a long text.
pub fn too_long(body: &str) -> bool {
    body.len() > MAX_BODY_BYTES
}

/// The body that goes with a long text: as many whole graphemes as fit,
/// like `trimBody`.
pub fn trim(body: &str) -> String {
    let end = body
        .grapheme_indices(true)
        .map(|(start, grapheme)| start + grapheme.len())
        .take_while(|end| *end <= MAX_BODY_BYTES)
        .last()
        .unwrap_or_default();
    if end == 0 {
        // Signal's stand-in for a body without a whole grapheme.
        return "\u{FFFE}".to_owned();
    }
    body[..end].to_owned()
}

/// The attachment a long text of `size` bytes goes as.
pub fn attachment(size: usize) -> NewAttachment {
    NewAttachment {
        kind: AttachmentKind::File,
        content_type: CONTENT_TYPE.to_owned(),
        file_name: None,
        size: size as u64,
        width: 0,
        height: 0,
        blur_hash: None,
        pointer: None,
        plaintext_hash: None,
        file: None,
        state: AttachmentState::Uploading,
        waveform: None,
        duration: None,
    }
}

/// How a long text that came with a message waits: it downloads right
/// away, unless it's longer than any Signal sends.
pub fn download_state(size: u64) -> AttachmentState {
    if size <= MAX_TEXT_BYTES as u64 {
        AttachmentState::Queued
    } else {
        AttachmentState::Pending
    }
}

impl Store {
    /// Puts a downloaded long text in place of its message's body.
    pub fn apply_long_text(&self, attachment_id: i64, data: &[u8]) -> Result<()> {
        if data.len() > MAX_TEXT_BYTES {
            log::warn!("dropping a long text of {} bytes", data.len());
            return Ok(());
        }
        self.connection().execute(
            "UPDATE messages SET body = ?2
             WHERE deleted = 0 AND id = (
                SELECT message_id FROM attachments WHERE id = ?1 AND position = ?3)",
            params![attachment_id, String::from_utf8_lossy(data), POSITION],
        )?;
        Ok(())
    }

    /// Puts an edit's long text in place of the message's.
    pub fn replace_long_text(
        &self,
        message_id: i64,
        long_text: Option<&NewAttachment>,
    ) -> Result<()> {
        let removed = {
            let connection = self.connection();
            let removed = connection
                .query_row(
                    "SELECT file FROM attachments WHERE message_id = ?1 AND position = ?2",
                    params![message_id, POSITION],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            connection.execute(
                "DELETE FROM attachments WHERE message_id = ?1 AND position = ?2",
                params![message_id, POSITION],
            )?;
            if let Some(long_text) = long_text {
                insert_attachment_row(&connection, message_id, POSITION, long_text)?;
            }
            removed
        };
        if let Some(file) = removed {
            self.remove_file(&file);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_are_trimmed_to_whole_graphemes() {
        let short = "a".repeat(MAX_BODY_BYTES);
        assert!(!too_long(&short));
        assert_eq!(trim(&short), short);

        // A family emoji is 25 bytes; the one crossing the limit goes.
        let family = "👩\u{200d}👩\u{200d}👧\u{200d}👦";
        let long = format!("{}{family}", "a".repeat(MAX_BODY_BYTES - 10));
        assert!(too_long(&long));
        assert_eq!(trim(&long), "a".repeat(MAX_BODY_BYTES - 10));

        let one_grapheme = format!("a{}", "\u{301}".repeat(MAX_BODY_BYTES));
        assert_eq!(trim(&one_grapheme), "\u{FFFE}");
    }
}
