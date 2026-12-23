//! What the chat info panel shows: a contact's About line, a group's
//! description and members, and the media shared in a conversation.

use rusqlite::OptionalExtension as _;
use serde::{Deserialize, Serialize};

use crate::messages::{ATTACHMENT_COLUMNS, Attachment, AttachmentKind};
use crate::store::{Result, Store};

/// The newest shared media we list.
const MEDIA_LIMIT: u32 = 1000;

#[derive(Clone, Debug, Serialize)]
pub struct ConversationInfo {
    pub conversation_id: String,
    /// The profile's About line, with its emoji in front.
    pub about: Option<String>,
    /// Our nickname for someone and note about them, Signal's.
    pub nickname_given: Option<String>,
    pub nickname_family: Option<String>,
    pub note: Option<String>,
    pub description: Option<String>,
    pub members: Vec<Member>,
    /// People invited to the group who haven't joined yet.
    pub invited: Vec<Invited>,
    /// Who asked to join through the group link.
    pub requests: Vec<String>,
    /// The group's signal.group link, when it's on.
    pub link: Option<String>,
    /// Joining through the link needs an admin's approval.
    pub link_approval: bool,
    /// The groups we're in with this person, the most active first.
    pub common_groups: Vec<String>,
    pub photos: u32,
    pub videos: u32,
    pub files: u32,
    pub voice: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Member {
    pub id: String,
    pub admin: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Invited {
    /// Their ACI, or their PNI when invited by phone number.
    pub id: String,
    pub added_by: Option<String>,
}

/// One list of shared media, like Telegram's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Photos,
    /// Videos and GIFs.
    Videos,
    /// Files and music.
    Files,
    Voice,
}

impl MediaKind {
    fn of(kind: AttachmentKind) -> Option<Self> {
        match kind {
            AttachmentKind::Image => Some(Self::Photos),
            AttachmentKind::Video | AttachmentKind::Gif => Some(Self::Videos),
            AttachmentKind::File | AttachmentKind::Audio => Some(Self::Files),
            AttachmentKind::Voice => Some(Self::Voice),
            AttachmentKind::Sticker => None,
        }
    }

    fn columns(self) -> String {
        let kinds: &[AttachmentKind] = match self {
            Self::Photos => &[AttachmentKind::Image],
            Self::Videos => &[AttachmentKind::Video, AttachmentKind::Gif],
            Self::Files => &[AttachmentKind::File, AttachmentKind::Audio],
            Self::Voice => &[AttachmentKind::Voice],
        };
        kinds
            .iter()
            .map(|kind| kind.column().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaItem {
    pub message_id: i64,
    pub sent_at: u64,
    pub attachment: Attachment,
}

impl Store {
    pub fn conversation_info(&self, id: &str) -> Result<ConversationInfo> {
        let connection = self.connection();
        let (about, emoji, nickname_given, nickname_family, note) = connection
            .query_row(
                "SELECT about, about_emoji, nickname_given, nickname_family, note
                 FROM conversations WHERE id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?
            .unwrap_or_default();
        let about = match (emoji, about) {
            (Some(emoji), Some(about)) => Some(format!("{emoji} {about}")),
            (emoji, about) => about.or(emoji),
        };
        let description = connection
            .query_row("SELECT description FROM groups WHERE id = ?1", [id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten()
            .filter(|description| !description.trim().is_empty());

        let mut statement = connection
            .prepare("SELECT member, admin FROM group_members WHERE group_id = ?1")?;
        let members = statement
            .query_map([id], |row| {
                Ok(Member {
                    id: row.get(0)?,
                    admin: row.get(1)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut statement = connection.prepare(
            "SELECT member FROM group_pending
             WHERE group_id = ?1 AND requesting = 1 ORDER BY timestamp",
        )?;
        let requests = statement
            .query_map([id], |row| row.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        let (link, link_approval) = connection
            .query_row(
                "SELECT master_key, invite_link_password, link_access FROM groups
                 WHERE id = ?1 AND is_member = 1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        crate::groups::Access::from_column(row.get(2)?),
                    ))
                },
            )
            .optional()?
            .map(|(master_key, password, access)| {
                let on = matches!(access, crate::groups::Access::Any | crate::groups::Access::Admin);
                (
                    password
                        .filter(|_| on)
                        .map(|password| crate::groups::invite_link(&master_key, &password)),
                    access == crate::groups::Access::Admin,
                )
            })
            .unwrap_or_default();

        let mut statement = connection.prepare(
            "SELECT member, added_by FROM group_pending
             WHERE group_id = ?1 AND requesting = 0 ORDER BY timestamp",
        )?;
        let invited = statement
            .query_map([id], |row| {
                Ok(Invited {
                    id: row.get(0)?,
                    added_by: row.get(1)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut statement = connection.prepare(
            "SELECT g.id FROM groups g
             JOIN group_members m ON m.group_id = g.id AND m.member = ?1
             JOIN conversations c ON c.id = g.id
             WHERE g.is_member = 1 AND ?1 != ?2
             ORDER BY c.last_activity DESC",
        )?;
        let common_groups = statement
            .query_map([id, self.local_aci().as_str()], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut info = ConversationInfo {
            conversation_id: id.to_owned(),
            about,
            nickname_given,
            nickname_family,
            note,
            description,
            members,
            invited,
            requests,
            link,
            link_approval,
            common_groups,
            photos: 0,
            videos: 0,
            files: 0,
            voice: 0,
        };
        let mut statement = connection.prepare(
            "SELECT a.kind, COUNT(*) FROM attachments a
             JOIN messages m ON m.id = a.message_id
             WHERE m.conversation_id = ?1 AND m.deleted = 0 AND m.view_once = 0
                AND a.position >= 0
             GROUP BY a.kind",
        )?;
        let counts = statement.query_map([id], |row| {
            Ok((AttachmentKind::from_column(row.get(0)?), row.get::<_, u32>(1)?))
        })?;
        for count in counts {
            let (kind, count) = count?;
            match MediaKind::of(kind) {
                Some(MediaKind::Photos) => info.photos += count,
                Some(MediaKind::Videos) => info.videos += count,
                Some(MediaKind::Files) => info.files += count,
                Some(MediaKind::Voice) => info.voice += count,
                None => {}
            }
        }
        Ok(info)
    }

    /// Media of one kind shared in a conversation, newest first.
    pub fn shared_media(&self, id: &str, kind: MediaKind) -> Result<Vec<MediaItem>> {
        let connection = self.connection();
        let mut statement = connection.prepare(&format!(
            "SELECT m.id, m.sent_at, {ATTACHMENT_COLUMNS} FROM attachments a
             JOIN messages m ON m.id = a.message_id
             WHERE m.conversation_id = ?1 AND m.deleted = 0 AND m.view_once = 0
                AND a.position >= 0
                AND a.kind IN ({})
             ORDER BY m.id DESC, a.position DESC
             LIMIT {MEDIA_LIMIT}",
            kind.columns(),
        ))?;
        let rows = statement.query_map([id], |row| {
            Ok(MediaItem {
                message_id: row.get(0)?,
                sent_at: row.get::<_, i64>(1)? as u64,
                attachment: self.attachment_from_row(row, 2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{AttachmentState, ConversationKind, MessageStatus, NewAttachment, NewMessage};

    fn attachment(content_type: &str, file_name: Option<&str>) -> NewAttachment {
        NewAttachment {
            kind: AttachmentKind::classify(content_type, 0),
            content_type: content_type.into(),
            file_name: file_name.map(Into::into),
            size: 1000,
            width: 0,
            height: 0,
            blur_hash: None,
            pointer: Some(vec![1]),
            plaintext_hash: None,
            file: None,
            state: AttachmentState::Pending,
            waveform: None,
            duration: None,
        }
    }

    #[test]
    fn groups_in_common_are_ours_too() {
        let store = Store::open_in_memory().unwrap();
        store.set_local_aci("us");
        for (group, members, ours) in [
            ("group:a", &["us", "them"][..], true),
            ("group:b", &["us", "them"][..], false),
            ("group:c", &["us", "other"][..], true),
            ("group:d", &["us", "them"][..], true),
        ] {
            store.ensure_group(group, &[0; 32], 0).unwrap();
            let connection = store.connection();
            connection
                .execute("UPDATE groups SET is_member = ?2 WHERE id = ?1", rusqlite::params![group, ours])
                .unwrap();
            for member in members {
                connection
                    .execute(
                        "INSERT INTO group_members (group_id, member, admin) VALUES (?1, ?2, 0)",
                        [group, member],
                    )
                    .unwrap();
            }
        }
        store
            .connection()
            .execute("UPDATE conversations SET last_activity = 5 WHERE id = 'group:d'", [])
            .unwrap();
        let info = store.conversation_info("them").unwrap();
        assert_eq!(info.common_groups, ["group:d", "group:a"]);
        assert!(store.conversation_info("us").unwrap().common_groups.is_empty());
    }

    #[test]
    fn counts_and_lists_shared_media() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_conversation("them", ConversationKind::Direct).unwrap();
        let sends = [
            (100, vec![attachment("image/jpeg", None), attachment("image/png", None)]),
            // It would show as "invoiceexe.pdf".
            (200, vec![attachment("application/pdf", Some("invoice\u{202E}fdp.exe"))]),
            (300, vec![attachment("video/mp4", None)]),
            (400, vec![attachment("image/jpeg", None)]),
        ];
        for (sent_at, attachments) in &sends {
            store
                .insert_message(&NewMessage {
                    conversation_id: "them",
                    author: "them",
                    author_device: 1,
                    sent_at: *sent_at,
                    received_at: *sent_at,
                    outgoing: false,
                    body: "",
                    status: MessageStatus::Delivered,
                    attachments,
                    quote: None,
                    expire_timer: 0,
                    expires_at: None,
                    body_ranges: &[],
                    link_preview: None,
                })
                .unwrap();
        }
        let last = store.messages("them", None, 10).unwrap();
        let newest_photo = last.iter().find(|message| message.sent_at == 400).unwrap();
        store.mark_deleted(newest_photo.id).unwrap();

        let info = store.conversation_info("them").unwrap();
        assert_eq!((info.photos, info.videos, info.files, info.voice), (2, 1, 1, 0));
        assert!(info.members.is_empty());

        let photos = store.shared_media("them", MediaKind::Photos).unwrap();
        assert_eq!(photos.len(), 2);
        assert!(photos.iter().all(|item| item.sent_at == 100));
        let files = store.shared_media("them", MediaKind::Files).unwrap();
        let name = files[0].attachment.file_name.as_deref();
        assert_eq!(name, Some("invoice\u{FFFD}fdp.exe"));
    }
}
