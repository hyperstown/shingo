//! Who may write in a group, as its messages come in. Each was sent to the
//! group as it was then, so what we know of it moves along with them: it's
//! the group as we fetched it, and then the changes that messages told us
//! of. Those are taken one by one like in Signal-Desktop's
//! `updateGroupViaSingleChange` (`ts/groups.preload.ts`), but only for
//! who's in the group and who may write. The rest comes with the group's
//! state from the server, once we have all the messages there were.

use rusqlite::{OptionalExtension as _, params};

use crate::groups::{GroupChange, GroupUpdate};
use crate::store::{Result, Store};

/// What we know of someone who sends something to a group.
pub struct GroupSender {
    /// The group's, -1 until it's fetched.
    pub revision: i64,
    /// It was fetched while older messages were still to come, so it may
    /// be newer than they are.
    pub ahead: bool,
    ended: bool,
    we_member: bool,
    announcements_only: bool,
    member: bool,
    admin: bool,
}

impl GroupSender {
    /// Why they can't send a message there, or with `any_member` a reaction
    /// or a vote. Like Signal-Desktop's `handleDataMessage` and
    /// `isValidSenderAciForConversation`.
    pub fn refused(&self, any_member: bool) -> Option<&'static str> {
        if !any_member && self.ended {
            Some("it has ended")
        } else if !any_member && !self.we_member {
            Some("we're not in the group")
        } else if !self.member {
            Some("its sender isn't in the group")
        } else if !any_member && self.announcements_only && !self.admin {
            Some("only admins may send")
        } else {
            None
        }
    }
}

fn fetched_revision(connection: &rusqlite::Connection, id: &str) -> Result<i64> {
    Ok(connection
        .query_row("SELECT revision FROM groups WHERE id = ?1", [id], |row| row.get(0))
        .optional()?
        .unwrap_or(-1))
}

/// The changes of a group we were told of since a revision, by their
/// notices.
fn changes_since(
    connection: &rusqlite::Connection,
    id: &str,
    revision: i64,
) -> Result<Vec<GroupChange>> {
    let mut statement = connection.prepare(
        "SELECT data FROM messages WHERE conversation_id = ?1 AND kind = 1
            AND json_extract(data, '$.revision') > ?2",
    )?;
    let mut rows = statement.query(params![id, revision])?;
    let mut changes = Vec::new();
    while let Some(row) = rows.next()? {
        changes.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
    }
    Ok(changes)
}

/// Takes changes that are newer than the state of a group, each where it
/// belongs: they can come late.
fn follow(
    connection: &rusqlite::Connection,
    id: &str,
    us: &str,
    mut changes: Vec<GroupChange>,
) -> Result<()> {
    changes.sort_by_key(|change| change.revision);
    for update in changes.iter().flat_map(|change| &change.updates) {
        match update {
            GroupUpdate::MemberAdded { member }
            | GroupUpdate::JoinedViaLink { member }
            | GroupUpdate::InviteAccepted { member }
            | GroupUpdate::JoinApproved { member } => connection.execute(
                "INSERT OR IGNORE INTO group_members (group_id, member, admin) VALUES (?1, ?2, 0)",
                params![id, member],
            )?,
            GroupUpdate::MemberRemoved { member } => connection.execute(
                "DELETE FROM group_members WHERE group_id = ?1 AND member = ?2",
                params![id, member],
            )?,
            GroupUpdate::Admin { member, admin } => connection.execute(
                "UPDATE group_members SET admin = ?3 WHERE group_id = ?1 AND member = ?2",
                params![id, member, admin],
            )?,
            GroupUpdate::AnnouncementsOnly { enabled } => connection.execute(
                "UPDATE groups SET announcements_only = ?2 WHERE id = ?1",
                params![id, enabled],
            )?,
            GroupUpdate::Terminated => {
                connection.execute("UPDATE groups SET ended = 1 WHERE id = ?1", [id])?
            }
            _ => 0,
        };
    }
    connection.execute(
        "UPDATE groups SET ahead = 0, is_member = NOT ended AND EXISTS (
            SELECT 1 FROM group_members WHERE group_id = ?1 AND member = ?2)
         WHERE id = ?1",
        params![id, us],
    )?;
    Ok(())
}

/// We may have heard of newer changes while a group's state came from the
/// server.
pub(crate) fn follow_heard(connection: &rusqlite::Connection, id: &str, us: &str) -> Result<()> {
    let changes = changes_since(connection, id, fetched_revision(connection, id)?)?;
    if changes.is_empty() {
        return Ok(());
    }
    follow(connection, id, us, changes)
}

impl Store {
    pub fn group_sender(&self, id: &str, sender: &str) -> Result<Option<GroupSender>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT revision, ahead, ended, is_member, announcements_only,
                    (SELECT admin FROM group_members WHERE group_id = g.id AND member = ?2)
                 FROM groups g WHERE id = ?1",
                params![id, sender],
                |row| {
                    let admin: Option<bool> = row.get(5)?;
                    Ok(GroupSender {
                        revision: row.get(0)?,
                        ahead: row.get(1)?,
                        ended: row.get(2)?,
                        we_member: row.get(3)?,
                        announcements_only: row.get(4)?,
                        member: admin.is_some(),
                        admin: admin.unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    /// Has who's in a group and who may write there follow a change that
    /// someone told us of, if that's newer than the group we fetched.
    /// Returns whether it's the first we hear of it: anyone who got it once
    /// can send it again.
    pub fn follow_group_change(&self, id: &str, change: &GroupChange) -> Result<bool> {
        let local_aci = self.local_aci();
        let mut connection = self.connection();
        let transaction = connection.savepoint()?;
        let revision = i64::from(change.revision);
        // Each one we heard of left its notice.
        let heard: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE conversation_id = ?1 AND kind = 1
                AND json_extract(data, '$.revision') = ?2)",
            params![id, revision],
            |row| row.get(0),
        )?;
        if heard {
            return Ok(false);
        }
        let fetched = fetched_revision(&transaction, id)?;
        if fetched < 0 || revision <= fetched {
            return Ok(true);
        }
        let mut changes = changes_since(&transaction, id, fetched)?;
        changes.push(change.clone());
        follow(&transaction, id, &local_aci, changes)?;
        transaction.commit()?;
        Ok(true)
    }

    /// The revision up to which we know who's in a group: the one we
    /// fetched, and on as long as we heard of every change.
    pub fn followed_revision(&self, id: &str) -> Result<i64> {
        let connection = self.connection();
        let mut followed = fetched_revision(&connection, id)?;
        let mut revisions: Vec<i64> = changes_since(&connection, id, followed)?
            .iter()
            .map(|change| i64::from(change.revision))
            .collect();
        revisions.sort_unstable();
        for revision in revisions {
            if revision == followed + 1 {
                followed = revision;
            }
        }
        Ok(followed)
    }

    /// A group is about to be stored as it is now, maybe `ahead` of the
    /// messages that still come.
    pub fn set_group_ahead(&self, id: &str, ahead: bool) -> Result<()> {
        self.connection()
            .execute("UPDATE groups SET ahead = ?2 WHERE id = ?1", params![id, ahead])?;
        Ok(())
    }

    /// We have all the messages there were, so no group is ahead of them.
    pub fn groups_in_step(&self) -> Result<()> {
        self.connection()
            .execute("UPDATE groups SET ahead = 0 WHERE ahead", [])?;
        Ok(())
    }

    /// The newest revision of a group we heard of.
    pub fn wanted_revision(&self, id: &str) -> Result<i64> {
        Ok(self
            .connection()
            .query_row("SELECT wanted_revision FROM groups WHERE id = ?1", [id], |row| row.get(0))
            .optional()?
            .unwrap_or_default())
    }

    /// The server answered for a group when we had heard of `wanted`. If
    /// what it has is older, there's no such revision.
    pub fn set_group_answered(&self, id: &str, wanted: i64) -> Result<()> {
        self.connection().execute(
            "UPDATE groups SET wanted_revision = revision
             WHERE id = ?1 AND wanted_revision <= ?2",
            params![id, wanted],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use libsignal_core::Aci;

    use super::*;
    use crate::groups::{GroupState, Member};

    const GROUP: &str = "group:1";
    const KEY: [u8; 32] = [1; 32];

    fn id(person: u8) -> String {
        Aci::from_uuid_bytes([person; 16]).service_id_string()
    }

    /// A group with us, 1, and others.
    fn state(revision: u32, others: &[u8]) -> GroupState {
        GroupState {
            revision,
            members: [1]
                .iter()
                .chain(others)
                .map(|&person| Member {
                    aci: Aci::from_uuid_bytes([person; 16]),
                    admin: false,
                    profile_key: [0; 32],
                })
                .collect(),
            ..Default::default()
        }
    }

    /// The same, as we fetched it at revision 3.
    fn group(others: &[u8]) -> Store {
        let store = Store::open_in_memory().unwrap();
        store.set_local_aci(&id(1));
        store.ensure_group(GROUP, &KEY, 3).unwrap();
        store.apply_group_state(GROUP, &state(3, others)).unwrap();
        store
    }

    /// Someone tells us of a change. Whether it's news.
    fn hear(store: &Store, revision: u32, update: GroupUpdate) -> bool {
        let change = GroupChange {
            actor: None,
            revision,
            updates: vec![update],
        };
        let news = store.follow_group_change(GROUP, &change).unwrap();
        let at = u64::from(revision);
        let shown = news && store.insert_group_change(GROUP, &id(2), 1, at, at, &change).unwrap().is_some();
        assert_eq!(news, shown);
        news
    }

    fn may_write(store: &Store, person: u8) -> bool {
        let sender = store.group_sender(GROUP, &id(person)).unwrap().unwrap();
        sender.refused(false).is_none()
    }

    #[test]
    fn who_may_write_follows_the_changes() {
        let store = group(&[2]);
        assert!(may_write(&store, 2) && !may_write(&store, 3));
        assert!(hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(may_write(&store, 3));
        assert!(hear(&store, 5, GroupUpdate::MemberRemoved { member: id(3) }));
        assert!(!may_write(&store, 3));

        assert!(hear(&store, 6, GroupUpdate::AnnouncementsOnly { enabled: true }));
        assert!(!may_write(&store, 2));
        let member = store.group_sender(GROUP, &id(2)).unwrap().unwrap();
        assert!(member.refused(true).is_none(), "members can still react");
        assert!(hear(&store, 7, GroupUpdate::Admin { member: id(2), admin: true }));
        assert!(may_write(&store, 2));

        assert!(hear(&store, 8, GroupUpdate::MemberRemoved { member: id(1) }));
        assert!(!may_write(&store, 2));
        assert!(!store.group(GROUP).unwrap().unwrap().is_member);
        assert!(hear(&store, 9, GroupUpdate::MemberAdded { member: id(1) }));
        assert!(may_write(&store, 2));
    }

    #[test]
    fn nobody_writes_in_a_group_that_ended() {
        let store = group(&[2]);
        assert!(hear(&store, 5, GroupUpdate::Terminated));
        assert!(!may_write(&store, 2));
        let member = store.group_sender(GROUP, &id(2)).unwrap().unwrap();
        assert!(member.refused(true).is_none(), "members can still react");
        assert!(!store.group(GROUP).unwrap().unwrap().is_member);
        // Whatever we hear late doesn't bring it back.
        assert!(hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(!may_write(&store, 2) && !may_write(&store, 3));
        assert!(!store.group(GROUP).unwrap().unwrap().is_member);
    }

    #[test]
    fn what_we_heard_stays_when_an_older_state_comes() {
        let store = group(&[2]);
        // It was on its way as Carol was added and Bob removed.
        assert!(hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(hear(&store, 5, GroupUpdate::MemberRemoved { member: id(2) }));
        store.set_group_ahead(GROUP, true).unwrap();
        store.apply_group_state(GROUP, &state(4, &[2, 3])).unwrap();
        assert!(!may_write(&store, 2) && may_write(&store, 3));
        assert!(!store.group_sender(GROUP, &id(3)).unwrap().unwrap().ahead);
        store.apply_group_state(GROUP, &state(6, &[2])).unwrap();
        assert!(may_write(&store, 2) && !may_write(&store, 3));
    }

    #[test]
    fn old_changes_change_nothing() {
        let store = group(&[2]);
        // The group we fetched has it already.
        assert!(hear(&store, 2, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(!may_write(&store, 3));

        assert!(hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(hear(&store, 6, GroupUpdate::MemberRemoved { member: id(3) }));
        // Who was removed sends again what let them in.
        assert!(!hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert!(!may_write(&store, 3));
    }

    #[test]
    fn changes_can_come_late() {
        let store = group(&[2]);
        let followed = || store.followed_revision(GROUP).unwrap();
        assert_eq!(followed(), 3);
        assert!(hear(&store, 4, GroupUpdate::MemberAdded { member: id(3) }));
        assert_eq!(followed(), 4);
        assert!(hear(&store, 7, GroupUpdate::MemberRemoved { member: id(3) }));
        assert!(!may_write(&store, 3));
        assert_eq!(followed(), 4);
        // Each counts where it belongs.
        assert!(hear(&store, 6, GroupUpdate::Admin { member: id(3), admin: true }));
        assert!(hear(&store, 5, GroupUpdate::MemberAdded { member: id(4) }));
        assert!(!may_write(&store, 3) && may_write(&store, 4));
        assert_eq!(followed(), 7);
    }

    #[test]
    fn were_in_a_group_until_we_hear_we_were_removed() {
        let store = group(&[2]);
        store.set_group_left(GROUP, true).unwrap();
        let ahead = || store.group_sender(GROUP, &id(2)).unwrap().unwrap().ahead;
        store.ensure_group(GROUP, &KEY, 3).unwrap();
        assert!(ahead());
        store.ensure_group(GROUP, &KEY, 4).unwrap();
        assert!(hear(&store, 4, GroupUpdate::MemberRemoved { member: id(1) }));
        assert!(!ahead() && !may_write(&store, 2));
    }

    #[test]
    fn revisions_that_dont_exist_arent_asked_for_again() {
        let store = group(&[]);
        let behind = || store.groups_to_fetch(true).unwrap().len() == 1;
        store.ensure_group(GROUP, &KEY, 900).unwrap();
        assert!(behind());
        let wanted = store.wanted_revision(GROUP).unwrap();
        store.set_group_answered(GROUP, wanted).unwrap();
        assert!(!behind());
        // We hear of a newer one as the server answers.
        let wanted = store.wanted_revision(GROUP).unwrap();
        store.ensure_group(GROUP, &KEY, 4).unwrap();
        store.set_group_answered(GROUP, wanted).unwrap();
        assert!(behind());
    }
}
