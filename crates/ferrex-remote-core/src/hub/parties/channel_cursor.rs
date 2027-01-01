//! A private channel can lend an installed selection to a group. The room
//! clock saves only the scheduled entry. Inserts and speculative openings
//! must not leak into that entry's playback time.
use super::*;

/// A trusted persistence value. Never carried on a controller request.
#[derive(Clone, Copy)]
pub struct ProgrammeMark {
    pub owner: Uuid,
    pub channel: Uuid,
    pub session: Uuid,
    pub entry: Option<Uuid>,
    pub position_ms: Option<u64>,
    pub sequence: u64,
}

impl std::fmt::Debug for ProgrammeMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProgrammeMark")
    }
}

impl Room {
    pub(super) fn programme_mark(
        &self,
        now: Now,
        release: bool,
    ) -> Option<ProgrammeMark> {
        let (programme, entry, inserted) = self.programme_cursor()?;
        let position_ms = (!inserted
            && entry.is_some()
            && self.media.is_some()
            && self.adrift.is_none()
            && !self.awaiting_output
            && !self.blocked
            && self.screens.iter().any(|s| {
                s.link.is_some()
                    && matches!(
                        s.health,
                        PartyHealth::Ready | PartyHealth::BestEffort
                    )
            }))
        .then(|| {
            self.timeline.position_at(now.us).min(
                self.media
                    .as_ref()
                    .and_then(|m| m.duration_us)
                    .unwrap_or(MAX_POSITION),
            ) / 1000
        });
        Some(ProgrammeMark {
            owner: programme.owner,
            channel: programme.channel,
            session: programme.session,
            entry,
            position_ms,
            sequence: self
                .sequence
                .saturating_mul(2)
                .saturating_add(u64::from(release)),
        })
    }
}

impl HubCore {
    /// Only a freshly admitted room can complete a local transfer.
    pub fn opening_programme(
        &self,
        id: Uuid,
        now: Now,
    ) -> Option<(ProgrammeMark, SavedParty)> {
        let room = self.parties.rooms.get(&id)?;
        Some((room.programme_mark(now, false)?, room.saved(now)))
    }

    pub(in crate::hub) fn abort_programme(&mut self, room: Uuid, now: Now) {
        if self
            .parties
            .rooms
            .get(&room)
            .is_some_and(|r| r.programme_cursor().is_some())
        {
            self.end_party(room, now);
        }
    }

    /// A shutdown snapshot can be later than the last periodic report
    /// without any new network commands. Persist its updated clock under a
    /// new sequence and capture any pending removals in the same batch.
    pub fn closing_parties(
        &mut self,
        now: Now,
    ) -> Vec<(Uuid, Option<SavedParty>)> {
        let p = &mut self.parties;
        p.unsaved.extend(p.rooms.keys().copied());
        self.changed_parties(now)
    }

    /// Take the final position exactly once after removal. An open room is
    /// evaluated at the same instant as its restart snapshot.
    pub fn programme_mark(
        &mut self,
        id: Uuid,
        now: Now,
    ) -> Option<ProgrammeMark> {
        if let Some(room) = self.parties.rooms.get(&id) {
            room.programme_mark(now, false)
        } else {
            self.parties.closed_programmes.remove(&id)
        }
    }
}
