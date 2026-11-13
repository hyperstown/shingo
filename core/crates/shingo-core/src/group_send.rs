//! What sending to a group with our sender key needs, like
//! Signal-Desktop's `sendToGroup.preload.ts` and
//! `groupSendEndorsements.preload.ts`: the group send endorsements the
//! server hands out with the group, which make a token that lets us send
//! sealed to members without their access key, and which of the members'
//! devices have our sender key.

use std::collections::{HashMap, HashSet};

use libsignal_core::{Aci, ServiceId};
use rusqlite::{OptionalExtension as _, params};
use zkgroup::groups::{
    GroupSecretParams, GroupSendEndorsement, GroupSendEndorsementsResponse, GroupSendFullToken,
};
use zkgroup::{ServerPublicParams, Timestamp};

use crate::store::{Result, Store};

/// Endorsements this close to running out are fetched again, and ones
/// running for longer than this are suspect; Signal-Desktop's
/// `validateGroupSendEndorsementsExpiration`.
const EXPIRES_SOON: u64 = 2 * 60 * 60;
const EXPIRES_TOO_LATE: u64 = 2 * 24 * 60 * 60;

/// A sender key is replaced after this long, Signal-Desktop's
/// `MAX_SENDER_KEY_EXPIRE_DURATION`.
pub const SENDER_KEY_MAX_AGE: u64 = 90 * 24 * 60 * 60 * 1000;

/// A group's endorsements: each member's, until they expire.
pub struct Endorsements {
    /// In seconds.
    pub expiration: u64,
    pub members: HashMap<String, Vec<u8>>,
}

impl Endorsements {
    /// Whether they can be used now, `now` in milliseconds.
    pub fn valid(&self, now: u64) -> bool {
        let now = now / 1000;
        self.expiration > now + EXPIRES_SOON && self.expiration < now + EXPIRES_TOO_LATE
    }

    pub fn has(&self, member: &str) -> bool {
        self.members.contains_key(member)
    }

    /// The token that lets us send to `recipients`, all of whom must have
    /// an endorsement.
    pub fn token(
        &self,
        recipients: impl IntoIterator<Item = String>,
        secret: &GroupSecretParams,
    ) -> Option<GroupSendFullToken> {
        let endorsements = recipients
            .into_iter()
            .map(|recipient| {
                let bytes = self.members.get(&recipient)?;
                zkgroup::deserialize::<GroupSendEndorsement<_>>(bytes)
                    .ok()
                    .and_then(|compressed: GroupSendEndorsement<_>| compressed.decompress().ok())
            })
            .collect::<Option<Vec<GroupSendEndorsement>>>()?;
        if endorsements.is_empty() {
            return None;
        }
        Some(
            GroupSendEndorsement::combine(endorsements)
                .to_token(secret)
                .into_full_token(Timestamp::from_epoch_seconds(self.expiration)),
        )
    }
}

/// Reads the endorsements the server sent with a group of `members`,
/// checking them against its public params. `now` in milliseconds.
pub fn receive_endorsements(
    response: &[u8],
    members: &[Aci],
    secret: &GroupSecretParams,
    server: &ServerPublicParams,
    now: u64,
) -> Option<Endorsements> {
    let response: GroupSendEndorsementsResponse = zkgroup::deserialize(response).ok()?;
    let expiration = response.expiration().epoch_seconds();
    let received = response
        .receive_with_service_ids_single_threaded(
            members.iter().map(|aci| ServiceId::from(*aci)),
            Timestamp::from_epoch_seconds(now / 1000),
            secret,
            server,
        )
        .map_err(|error| log::warn!("group send endorsements don't verify: {error}"))
        .ok()?;
    Some(Endorsements {
        expiration,
        members: members
            .iter()
            .zip(received)
            .map(|(aci, endorsement)| {
                (aci.service_id_string(), zkgroup::serialize(&endorsement.compressed))
            })
            .collect(),
    })
}

/// Our sender key for a group: which distribution it is and when we
/// made it.
#[derive(Clone, Debug, PartialEq)]
pub struct SenderKeyInfo {
    pub distribution_id: uuid::Uuid,
    /// In milliseconds.
    pub created_at: u64,
}

/// A member's device with the registration it had, which tells a
/// re-registered device from the one we gave our key to.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct KeyDevice<'a> {
    pub member: &'a str,
    pub device: u32,
    pub registration_id: u32,
}

/// What changed between the devices that have our sender key and those
/// we send to now, Signal-Desktop's `_analyzeSenderKeyDevices`.
pub struct DeviceChanges<'a> {
    /// They need our key first.
    pub added: Vec<KeyDevice<'a>>,
    pub removed: Vec<KeyDevice<'a>>,
}

pub fn device_changes<'a>(
    have_key: &'a [(String, u32, u32)],
    sending_to: &'a [(String, u32, u32)],
) -> DeviceChanges<'a> {
    let device = |(member, device, registration_id): &'a (String, u32, u32)| KeyDevice {
        member,
        device: *device,
        registration_id: *registration_id,
    };
    let have: HashSet<_> = have_key.iter().map(device).collect();
    let now: HashSet<_> = sending_to.iter().map(device).collect();
    DeviceChanges {
        added: sending_to.iter().map(device).filter(|d| !have.contains(d)).collect(),
        removed: have_key.iter().map(device).filter(|d| !now.contains(d)).collect(),
    }
}

impl Store {
    /// Replaces a group's endorsements with those the server just sent.
    pub fn set_group_endorsements(&self, group: &str, endorsements: &Endorsements) -> Result<()> {
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM group_send_endorsements WHERE group_id = ?1", [group])?;
        for (member, endorsement) in &endorsements.members {
            transaction.execute(
                "INSERT INTO group_send_endorsements (group_id, member, endorsement, expiration)
                 VALUES (?1, ?2, ?3, ?4)",
                params![group, member, endorsement, endorsements.expiration as i64],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn group_endorsements(&self, group: &str) -> Result<Option<Endorsements>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT member, endorsement, expiration FROM group_send_endorsements
             WHERE group_id = ?1",
        )?;
        let mut expiration = None;
        let mut members = HashMap::new();
        let rows = statement.query_map([group], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?, row.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (member, endorsement, expires) = row?;
            expiration = Some(expires as u64);
            members.insert(member, endorsement);
        }
        Ok(expiration.map(|expiration| Endorsements {
            expiration,
            members,
        }))
    }

    pub fn sender_key_info(&self, group: &str) -> Result<Option<SenderKeyInfo>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT distribution_id, created_at FROM sender_key_info WHERE group_id = ?1",
                [group],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?
            .and_then(|(id, created_at)| {
                Some(SenderKeyInfo {
                    distribution_id: uuid::Uuid::parse_str(&id).ok()?,
                    created_at: created_at as u64,
                })
            }))
    }

    /// Starts a sender key for a group, or starts it over: no device has
    /// it yet. The distribution stays the same, like Signal-Desktop's
    /// `resetSenderKey`, and the key itself is made anew.
    pub fn reset_sender_key(
        &self,
        group: &str,
        distribution_id: uuid::Uuid,
        our_address: &str,
        our_device: u32,
        now: u64,
    ) -> Result<()> {
        let connection = self.connection();
        connection.execute(
            "INSERT OR REPLACE INTO sender_key_info (group_id, distribution_id, created_at)
             VALUES (?1, ?2, ?3)",
            params![group, distribution_id.to_string(), now as i64],
        )?;
        connection.execute("DELETE FROM sender_key_devices WHERE group_id = ?1", [group])?;
        connection.execute(
            "DELETE FROM sender_keys WHERE address = ?1 AND device = ?2 AND distribution_id = ?3",
            params![our_address, our_device, distribution_id.to_string()],
        )?;
        Ok(())
    }

    /// The members' devices that have our sender key for the group, as
    /// (member, device, registration id).
    pub fn sender_key_devices(&self, group: &str) -> Result<Vec<(String, u32, u32)>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT member, device, registration_id FROM sender_key_devices WHERE group_id = ?1",
        )?;
        let rows = statement.query_map([group], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn add_sender_key_devices(&self, group: &str, devices: &[KeyDevice<'_>]) -> Result<()> {
        let connection = self.connection();
        for device in devices {
            connection.execute(
                "INSERT OR REPLACE INTO sender_key_devices
                    (group_id, member, device, registration_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![group, device.member, device.device, device.registration_id],
            )?;
        }
        Ok(())
    }

    /// Forgets that a device has our key in any group, as when it couldn't
    /// decrypt a message of ours.
    pub fn forget_sender_key_device(&self, member: &str, device: u32) -> Result<()> {
        self.connection().execute(
            "DELETE FROM sender_key_devices WHERE member = ?1 AND device = ?2",
            params![member, device],
        )?;
        Ok(())
    }

    /// Forgets that devices have our key: they're gone, or re-registered
    /// and need it again.
    pub fn remove_sender_key_devices(&self, group: &str, devices: &[(&str, u32)]) -> Result<()> {
        let connection = self.connection();
        for (member, device) in devices {
            connection.execute(
                "DELETE FROM sender_key_devices WHERE group_id = ?1 AND member = ?2 AND device = ?3",
                params![group, member, device],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zkgroup::groups::GroupSendDerivedKeyPair;
    use zkgroup::ServerSecretParams;

    #[test]
    fn endorsements_make_tokens_the_server_accepts() {
        let server = ServerSecretParams::generate([1; 32]);
        let secret = GroupSecretParams::derive_from_master_key(
            zkgroup::groups::GroupMasterKey::new([2; 32]),
        );
        let members: Vec<Aci> = (3..6).map(|byte| Aci::from_uuid_bytes([byte; 16])).collect();
        let now = 1_700_000_000_000u64;
        let expiration = GroupSendEndorsementsResponse::default_expiration(
            Timestamp::from_epoch_seconds(now / 1000),
        );
        let key_pair = GroupSendDerivedKeyPair::for_expiration(expiration, &server);
        let issued = GroupSendEndorsementsResponse::issue(
            members.iter().map(|aci| secret.encrypt_service_id(ServiceId::from(*aci))),
            &key_pair,
            [3; 32],
        );
        let received = receive_endorsements(
            &zkgroup::serialize(&issued),
            &members,
            &secret,
            &server.get_public_params(),
            now,
        )
        .unwrap();
        assert!(received.valid(now));
        assert!(!received.valid(now + 2 * 24 * 60 * 60 * 1000));

        let store = Store::open_in_memory().unwrap();
        store.set_group_endorsements("group", &received).unwrap();
        let stored = store.group_endorsements("group").unwrap().unwrap();
        assert_eq!(stored.expiration, expiration.epoch_seconds());
        let to: Vec<Aci> = members[1..].to_vec();
        let token = stored
            .token(to.iter().map(|aci| aci.service_id_string()), &secret)
            .unwrap();
        token
            .verify(
                to.iter().map(|aci| ServiceId::from(*aci)),
                Timestamp::from_epoch_seconds(now / 1000),
                &key_pair,
            )
            .unwrap();
        // Not for everyone.
        assert!(
            token
                .verify(
                    members.iter().map(|aci| ServiceId::from(*aci)),
                    Timestamp::from_epoch_seconds(now / 1000),
                    &key_pair,
                )
                .is_err()
        );
        assert!(stored.token(["stranger".to_owned()], &secret).is_none());
    }

    #[test]
    fn sender_key_devices_follow_the_group() {
        let have = vec![("a".to_owned(), 1, 10), ("b".to_owned(), 1, 20), ("b".to_owned(), 2, 21)];
        let now = vec![("a".to_owned(), 1, 10), ("b".to_owned(), 2, 22), ("c".to_owned(), 1, 30)];
        let changes = device_changes(&have, &now);
        let ids = |devices: &[KeyDevice]| {
            let mut ids: Vec<_> =
                devices.iter().map(|d| (d.member.to_owned(), d.device, d.registration_id)).collect();
            ids.sort();
            ids
        };
        // Re-registered devices need the key again.
        assert_eq!(ids(&changes.added), [("b".to_owned(), 2, 22), ("c".to_owned(), 1, 30)]);
        assert_eq!(ids(&changes.removed), [("b".to_owned(), 1, 20), ("b".to_owned(), 2, 21)]);

        let store = Store::open_in_memory().unwrap();
        assert!(store.sender_key_info("group").unwrap().is_none());
        let distribution = uuid::Uuid::from_bytes([9; 16]);
        store.reset_sender_key("group", distribution, "us", 1, 100).unwrap();
        store.add_sender_key_devices("group", &changes.added).unwrap();
        assert_eq!(store.sender_key_devices("group").unwrap().len(), 2);
        store.remove_sender_key_devices("group", &[("c", 1)]).unwrap();
        assert_eq!(store.sender_key_devices("group").unwrap(), [("b".to_owned(), 2, 22)]);
        store.reset_sender_key("group", distribution, "us", 1, 200).unwrap();
        assert!(store.sender_key_devices("group").unwrap().is_empty());
        assert_eq!(
            store.sender_key_info("group").unwrap(),
            Some(SenderKeyInfo { distribution_id: distribution, created_at: 200 })
        );
    }
}
