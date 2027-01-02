//! What a restarted server needs to go on with a room. The shell stores it
//! and hands it back unread, before the first device connects. Every seat
//! then waits for its screen, and a returning screen is checked as usual.
use super::*;
use serde::{Deserialize, Serialize};

/// Devices find the server again at their own pace, up to half a minute apart.
pub(super) const RETURN_WAIT: u64 = 120 * SECOND;
/// A server that stops says where each film is. One that crashes said so at
/// most this long ago.
pub(super) const STORE_INTERVAL: u64 = 60 * SECOND;

/// Times are of the wall clock, because the clock of a hub ends with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedParty {
    room: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule: Option<orders::Run>,
    live: Option<LiveChannel>,
    code: Text,
    expires_unix_ms: u64,
    version: u16,
    automatic: bool,
    media: Option<PartyMedia>,
    occurrence: Option<Uuid>,
    channel: Option<PartyChannel>,
    queue: Vec<Entry>,
    queue_revision: u64,
    blocked: bool,
    seats: Vec<Seat>,
    host: DeviceKey,
    shared: bool,
    awaiting_output: bool,
    playing: bool,
    seen: Seen,
    revision: u64,
    acted: u64,
    sequence: u64,
}

/// Where the film of a party was, and when that was known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Seen {
    position_us: u64,
    at_unix_ms: u64,
}

impl Seen {
    /// The players went on with what they had loaded while no server was
    /// there. None of them got further than this.
    pub(super) fn furthest(self, now: Now) -> u64 {
        let since = now.unix_ms.saturating_sub(self.at_unix_ms);
        self.position_us.saturating_add(since.saturating_mul(1000))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Seat {
    key: DeviceKey,
    id: Uuid,
    name: Text,
    platform: Text,
    can_host: bool,
    joined_by: Uuid,
    visible: Vec<Uuid>,
}

impl Room {
    pub(super) fn saved(&self, now: Now) -> SavedParty {
        SavedParty {
            room: self.id,
            schedule: self.order.as_ref().and_then(orders::Run::for_restart),
            live: self.live.clone(),
            code: self.code.clone(),
            expires_unix_ms: now
                .unix_ms
                .saturating_add(self.expires.saturating_sub(now.us) / 1000),
            version: self.version,
            automatic: self.automatic,
            media: self.media.clone(),
            occurrence: self.occurrence,
            channel: self.channel.clone(),
            queue: self.queue.clone(),
            queue_revision: self.queue_revision,
            blocked: self.blocked,
            seats: self
                .screens
                .iter()
                .map(|s| Seat {
                    key: s.key,
                    id: s.id,
                    name: s.name.clone(),
                    platform: s.platform.clone(),
                    can_host: s.can_host,
                    joined_by: s.joined_by,
                    visible: s.visible.clone(),
                })
                .collect(),
            host: self.host,
            shared: self.shared,
            awaiting_output: self.awaiting_output && self.adrift.is_none(),
            playing: self.playing(),
            seen: self.adrift.unwrap_or(Seen {
                position_us: self.timeline.position_at(now.us),
                at_unix_ms: now.unix_ms,
            }),
            revision: self.revision,
            acted: self.acted,
            sequence: self.sequence,
        }
    }
}

impl SavedParty {
    pub fn room(&self) -> Uuid {
        self.room
    }

    /// The shell stores what it was given. Still, nothing that is wrong in
    /// there may take the other rooms along.
    fn sound(&self) -> bool {
        // Who presents a channel has no seat in the group that follows.
        let host = match self.live.as_ref().and_then(LiveChannel::presenter) {
            Some(presenter) => presenter.device == self.host,
            None => self.seats.iter().any(|s| s.key == self.host),
        };
        host && self.occurrence.is_some() == self.media.is_some()
            && (self.media.is_some() || !self.playing)
            && self
                .live
                .as_ref()
                .is_none_or(|live| self.occurrence == Some(live.occurrence))
            && (1..=MAX_SCREENS).contains(&self.seats.len())
            && self.queue.len() <= PARTY_QUEUE_LIMIT
            && match &self.schedule {
                Some(run) => {
                    self.version == SCHEDULED_ROOM_VERSION
                        && !self.shared
                        && !self.automatic
                        && self.media.is_some()
                        && self.channel.is_none()
                        && self.live.is_none()
                        && run.restartable(self.room, self.host.account_id)
                        && self
                            .seats
                            .iter()
                            .all(|s| s.key.account_id == self.host.account_id)
                }
                None => self.version <= party_protocol(),
            }
    }
}

impl HubCore {
    /// The rooms that changed since the last call, each as a later server
    /// needs it. `None` for one that is over.
    pub fn changed_parties(
        &mut self,
        now: Now,
    ) -> Vec<(Uuid, Option<SavedParty>)> {
        self.parties
            .closed_programmes
            .retain(|id, _| self.parties.unsaved.contains(id));
        std::mem::take(&mut self.parties.unsaved)
            .into_iter()
            .filter_map(|id| {
                let room = self.parties.rooms.get_mut(&id);
                // A temporary order has no restartable source or audience proof.
                // A scheduled channel has its own durable, renderer-bound
                // authority and is checked anew when a screen returns.
                if room
                    .as_ref()
                    .is_some_and(|r| r.order.is_some() && !r.scheduled())
                {
                    return None;
                }
                let saved = room.map(|r| {
                    r.stored_at = now.us;
                    if r.programme_cursor().is_some() {
                        // Give even an otherwise quiet ten-second checkpoint
                        // a durable ordering across disconnect and restart.
                        r.sequence = r.sequence.saturating_add(1);
                    }
                    r.saved(now)
                });
                Some((id, saved))
            })
            .collect()
    }

    /// Every room as it is when the server stops.
    pub fn all_parties(&self, now: Now) -> Vec<(Uuid, Option<SavedParty>)> {
        let rooms = self.parties.rooms.values();
        rooms
            .filter(|r| r.order.is_none() || r.scheduled())
            .map(|r| (r.id, Some(r.saved(now))))
            .collect()
    }

    /// Goes on with the rooms of the server before this one. What cannot go
    /// on is reported as over by `changed_parties`.
    pub fn restore_parties(&mut self, saved: Vec<SavedParty>, now: Now) {
        for party in saved {
            let id = party.room;
            self.parties.unsaved.insert(id);
            if !party.sound()
                || party.expires_unix_ms <= now.unix_ms
                || self.parties.rooms.contains_key(&id)
                || self.parties.rooms.values().any(|r| r.code == party.code)
                || party.live.as_ref().is_some_and(|live| {
                    self.parties.live_room(live.link.channel).is_some()
                })
                || party
                    .seats
                    .iter()
                    .any(|s| self.parties.membership.contains_key(&s.key))
            {
                continue;
            }
            let end = party.media.as_ref().and_then(|m| m.duration_us);
            let position_us =
                party.seen.position_us.min(end.unwrap_or(MAX_POSITION));
            let presented = party
                .live
                .as_ref()
                .is_some_and(|live| live.presenter().is_some());
            let screens: Vec<_> = party
                .seats
                .into_iter()
                .map(|s| Screen {
                    key: s.key,
                    link: None,
                    address: None,
                    id: s.id,
                    name: s.name,
                    platform: s.platform,
                    can_host: s.can_host,
                    health: PartyHealth::Reconnecting,
                    refresh_at: now.us,
                    held_until: Some(now.us.saturating_add(RETURN_WAIT)),
                    unchecked: None,
                    joined_by: s.joined_by,
                    visible: s.visible,
                })
                .collect();
            for screen in &screens {
                self.parties.membership.insert(screen.key, id);
            }
            self.parties.membership_revision += 1;
            self.parties.rooms.insert(
                id,
                Room {
                    order: party.schedule,
                    live: party.live,
                    awaiting_output: party.awaiting_output || party.playing,
                    adrift: party.playing.then_some(party.seen),
                    host_due: presented
                        .then(|| now.us.saturating_add(RETURN_WAIT)),
                    deserted: Some(now.us.saturating_add(GRACE)),
                    stored_at: now.us,
                    id,
                    code: party.code,
                    expires: now.us.saturating_add(
                        (party.expires_unix_ms - now.unix_ms)
                            .saturating_mul(1000)
                            .min(ROOM_LIFETIME),
                    ),
                    used_at: now.us,
                    version: party.version,
                    automatic: party.automatic,
                    media: party.media,
                    occurrence: party.occurrence,
                    channel: party.channel,
                    queue: party.queue,
                    queue_revision: party.queue_revision,
                    blocked: party.blocked,
                    screens,
                    host: party.host,
                    shared: party.shared,
                    timeline: PlaybackTimeline {
                        clock_id: self.boot_id,
                        anchor_us: now.us,
                        position_us,
                        rate_ppm: 0,
                    },
                    revision: party.revision,
                    acted: party.acted,
                    sequence: party.sequence,
                },
            );
        }
    }
}

impl Parties {
    /// Nobody came back to this group in time, and nobody is about to. It
    /// keeps others from its channel no longer.
    pub(super) fn abandoned(&self, room: &Room, now: Now) -> bool {
        let returns = |p: &PendingAccess| match p.admission {
            Admission::Join { room: id, via } => {
                via.has_seat() && id == room.id
            }
            Admission::Restore { output, .. } => room
                .presenter()
                .is_some_and(|(_, channel)| channel == output.channel),
            _ => false,
        };
        room.deserted.is_some_and(|until| now.us >= until)
            && !self.pending.values().any(returns)
    }
}

impl Room {
    /// Whether the film moves, also if nobody is back yet who could tell.
    pub(super) fn playing(&self) -> bool {
        self.timeline.rate_ppm > 0 || self.adrift.is_some()
    }

    /// A screen takes its seat back. Each got as far as what it had loaded,
    /// and nobody should miss a scene, so the first one says where the film
    /// is. Without any that knows, it goes on from where it was last seen, as
    /// soon as a screen shows it. A screen that has not even got that far does
    /// not know: it stood still since before the restart.
    pub(super) fn find_place(
        &mut self,
        start: Option<(DeviceStart, u64)>,
        now: Now,
    ) {
        let Some(seen) = self.adrift else {
            return;
        };
        let furthest = seen.furthest(now);
        let told = match start {
            Some((start, asked)) if self.target() == Some(start.target) => {
                let played = if start.playing {
                    now.us.saturating_sub(asked)
                } else {
                    0
                };
                let position = start.position_us.saturating_add(played);
                if position < seen.position_us {
                    return;
                }
                Some(position.min(furthest))
            }
            // Its player does not say where it is. Tracks are short, and
            // loaded as a whole.
            _ if self.playlist() => None,
            _ => return,
        };
        let acted = self.acted;
        self.go_on(now, true, told.unwrap_or(furthest));
        if told.is_none() {
            self.acted = acted;
        }
    }

    /// Somebody who knows said where the film is.
    pub(super) fn go_on(&mut self, now: Now, play: bool, position_us: u64) {
        self.awaiting_output = false;
        self.adrift = None;
        self.anchor(now, play, Some(position_us));
    }
}
