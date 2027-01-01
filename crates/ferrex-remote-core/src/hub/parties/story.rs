//! A server-internal snapshot for optional, separately authorized recaps.
//! It is deliberately absent from the wire types. Neither party membership
//! nor the room clock is evidence that anyone has watched a particular scene.

use super::*;

#[cfg(test)]
mod tests;

// Neither the room revision nor a device key changes on a quick reconnect.
// Votes belong to this particular admission of this authenticated socket.
#[derive(Clone, PartialEq, Eq)]
struct StoryAdmission {
    link: LinkId,
    member: Uuid,
    joined_by: Uuid,
    login: Uuid,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct StoryAdmissions(BTreeMap<DeviceKey, StoryAdmission>);

impl std::fmt::Debug for StoryAdmissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoryAdmissions").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryParty {
    pub room: Uuid,
    pub revision: u64,
    pub occurrence: Uuid,
    pub file_id: Uuid,
    pub position_ms: u64,
    pub clock_id: Uuid,
    pub host: DeviceKey,
    pub members: Vec<DeviceKey>,
    pub admissions: StoryAdmissions,
}

impl StoryParty {
    /// Match the HTTP voter's session against the authenticated socket.
    pub fn admits(&self, key: DeviceKey, login: Uuid) -> bool {
        self.admissions
            .0
            .get(&key)
            .is_some_and(|seat| seat.login == login)
    }
}

impl HubCore {
    /// Consult current room state without ticking the hub or emitting events.
    /// The shell verifies each exact socket against its live auth observation,
    /// including any terminal mark that has not reached the event queue yet.
    pub fn story_party(
        &self,
        key: DeviceKey,
        now_us: u64,
        live_login: impl Fn(DeviceKey, LinkId) -> Option<Uuid>,
    ) -> Option<StoryParty> {
        let id = self.parties.membership.get(&key)?;
        let room = self.parties.rooms.get(id)?;
        let occurrence = room.occurrence?;
        let media = room.media.as_ref()?;
        if room.expires <= now_us
            || room.timeline.rate_ppm != 0
            || room.timeline.clock_id != self.boot_id
            || room.screens.len() < 2
            || room.channel.is_some()
            || room.live.is_some()
            || room.order.is_some()
            || room.blocked
            || self.parties.advances.contains_key(id)
            || occurrence.is_nil()
            || media.file.is_nil()
        {
            return None;
        }
        let mut admissions = BTreeMap::new();
        for screen in &room.screens {
            let link = screen.link?;
            let device = self.devices.get(&screen.key)?;
            // Use the same two completed acquisition states as a device
            // transfer. The position comes from the paused server clock.
            if !matches!(
                screen.health,
                PartyHealth::Ready | PartyHealth::BestEffort
            ) || screen.held_until.is_some()
                || device.link != Some(link)
                || device.ping_deadline() <= now_us
                || self.parties.membership.get(&screen.key) != Some(id)
                || self.parties.pending.get(&link).is_some_and(|p| {
                    p.deadline <= now_us
                        || !matches!(p.admission, Admission::Refresh { .. })
                })
            {
                return None;
            }
            let login =
                live_login(screen.key, link).filter(|id| !id.is_nil())?;
            let seat = StoryAdmission {
                link,
                member: screen.id,
                joined_by: screen.joined_by,
                login,
            };
            if admissions.insert(screen.key, seat).is_some() {
                return None;
            }
        }
        if !admissions.contains_key(&key)
            || !admissions.contains_key(&room.host)
        {
            return None;
        }
        Some(StoryParty {
            room: room.id,
            revision: room.revision,
            occurrence,
            file_id: media.file,
            position_ms: room.timeline.position_us / 1000,
            clock_id: room.timeline.clock_id,
            host: room.host,
            members: admissions.keys().copied().collect(),
            admissions: StoryAdmissions(admissions),
        })
    }
}
