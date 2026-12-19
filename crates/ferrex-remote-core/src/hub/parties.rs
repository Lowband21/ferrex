//! Shared viewing is independent of the exclusive ownership revision of a
//! handoff. The hub never installs cross-account devices in a private roster.
use super::*;
use crate::party::*;

const ROOM_LIFETIME: u64 = 24 * 60 * 60 * SECOND;
const GRACE: u64 = 30 * SECOND;
const STALL: u64 = 2 * SECOND;
const ACCESS_INTERVAL: u64 = 60 * SECOND;
const ACCESS_TIMEOUT: u64 = 10 * SECOND;
const MAX_POSITION: u64 = 7 * ROOM_LIFETIME;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyCheck {
    pub id: Uuid,
    pub target: PartyTarget,
    /// Only the creator keeps an existing solo delivery as the source.
    pub creating: bool,
}

/// Issued by the link's content resolver, never deserialized from the peer.
#[derive(Clone, Debug)]
pub struct PartyGrant {
    pub media: PartyMedia,
    pub can_host: bool,
    pub can_join: bool,
    pub name: Text,
    pub member: Uuid,
    pub room: Uuid,
    pub code: Text,
}

#[derive(Debug, Clone, Copy)]
enum Via {
    Code,
    OwnScreen,
    Resume,
}

#[derive(Debug)]
enum Admission {
    Create { position_us: u64, shared: bool },
    Join { room: Uuid, via: Via },
    Refresh { room: Uuid },
}

#[derive(Debug)]
struct PendingAccess {
    check: PartyCheck,
    request: Uuid,
    admission: Admission,
    deadline: u64,
}

#[derive(Debug)]
struct Screen {
    key: DeviceKey,
    link: Option<LinkId>,
    id: Uuid,
    name: Text,
    platform: Text,
    can_host: bool,
    health: PartyHealth,
    refresh_at: u64,
    lost_at: Option<u64>,
    /// Only a screen which has actually played can hold a running party.
    settled: bool,
    stalled_at: Option<u64>,
    holding: bool,
    joined_by: Uuid,
}

#[derive(Debug)]
struct Room {
    id: Uuid,
    code: Text,
    expires: u64,
    media: PartyMedia,
    screens: Vec<Screen>,
    host: DeviceKey,
    shared: bool,
    timeline: PlaybackTimeline,
    revision: u64,
    sequence: u64,
}

impl Room {
    fn has_screen(&self, account: Uuid) -> bool {
        self.screens
            .iter()
            .any(|s| s.key.account_id == account && s.link.is_some())
    }

    fn waiting(&self) -> bool {
        self.screens.iter().any(|s| s.holding)
    }

    fn snapshot(&self, key: DeviceKey) -> PartySnapshot {
        PartySnapshot {
            room: self.id,
            code: (key == self.host).then(|| self.code.clone()),
            media: self.media.clone(),
            shared: self.shared,
            waiting: self.waiting(),
            timeline: self.timeline,
            revision: self.revision,
            sequence: self.sequence,
            members: self
                .screens
                .iter()
                .map(|s| PartyMember {
                    id: s.id,
                    name: s.name.clone(),
                    platform: s.platform.clone(),
                    health: s.health,
                    host: s.key == self.host,
                    can_host: key == self.host && s.can_host,
                    yours: s.key == key,
                })
                .collect(),
        }
    }

    fn anchor(&mut self, now: Now, play: bool, seek: Option<u64>) {
        let position =
            seek.unwrap_or_else(|| self.timeline.position_at(now.us));
        self.timeline.position_us =
            position.min(self.media.duration_us.unwrap_or(MAX_POSITION));
        self.timeline.rate_ppm = if play { 1_000_000 } else { 0 };
        self.timeline.anchor_us = now.us;
        self.revision += 1;
    }

    fn release_hold(&mut self, was_waiting: bool, now: Now) {
        if was_waiting && !self.waiting() {
            self.anchor(now, true, None);
        }
    }

    fn control(
        &mut self,
        key: DeviceKey,
        action: Action,
        now: Now,
    ) -> Result<(), PartyProblem> {
        if self.host != key && (!self.shared || self.waiting()) {
            return Err(PartyProblem::HostOnly);
        }
        let (play, seek) = match action {
            Action::Play => (true, None),
            Action::Pause => (false, None),
            Action::Seek { item, us }
                if item == self.media.item && us <= MAX_POSITION =>
            {
                (self.timeline.rate_ppm > 0, Some(us))
            }
            _ => return Err(PartyProblem::Changed),
        };
        // An explicit control cancels auto-resume. An overridden staller
        // must recover before it may interrupt the room again.
        for screen in &mut self.screens {
            if screen.holding || screen.stalled_at.is_some() {
                screen.settled = false;
            }
            screen.holding = false;
            screen.stalled_at = None;
        }
        self.anchor(now, play, seek);
        Ok(())
    }

    fn report(
        &mut self,
        key: DeviceKey,
        health: PartyHealth,
        now: Now,
    ) -> bool {
        let waiting = self.waiting();
        let Some(screen) = self.screens.iter_mut().find(|s| s.key == key)
        else {
            return false;
        };
        if screen.health == health || health == PartyHealth::Reconnecting {
            return false;
        }
        screen.health = health;
        match health {
            PartyHealth::Ready | PartyHealth::BestEffort => {
                screen.settled = true;
                screen.stalled_at = None;
                screen.holding = false;
            }
            PartyHealth::Buffering
                if screen.settled && self.timeline.rate_ppm > 0 =>
            {
                screen.stalled_at.get_or_insert(now.us);
            }
            _ => screen.stalled_at = None,
        }
        self.release_hold(waiting, now);
        true
    }

    fn pause_for_stalls(&mut self, now: Now) -> bool {
        if self.timeline.rate_ppm == 0 {
            return false;
        }
        if !self.screens.iter().any(|s| {
            s.stalled_at
                .is_some_and(|at| now.us.saturating_sub(at) >= STALL)
        }) {
            return false;
        }
        for s in &mut self.screens {
            if s.stalled_at.take().is_some() {
                s.holding = true;
            }
        }
        self.anchor(now, false, None);
        true
    }
}

#[derive(Debug, Default)]
pub(super) struct Parties {
    rooms: BTreeMap<Uuid, Room>,
    membership: BTreeMap<DeviceKey, Uuid>,
    membership_revision: u64,
    pending: BTreeMap<LinkId, PendingAccess>,
    /// Per account across socket and device replacement.
    attempts: BTreeMap<Uuid, VecDeque<u64>>,
    /// A late duplicate create/join cannot reverse a subsequent Leave.
    retired: VecDeque<IntentKey>,
    checks: u64,
}

impl Parties {
    pub(super) fn retains(&self, key: DeviceKey) -> bool {
        self.membership.contains_key(&key)
    }

    fn retire(&mut self, controller: DeviceKey, id: Uuid) {
        if self.retired.len() == MAX_RESULTS {
            self.retired.pop_front();
        }
        self.retired.push_back(IntentKey { controller, id });
    }

    fn allow_attempt(&mut self, account: Uuid, now: Now) -> bool {
        let attempts = self.attempts.entry(account).or_default();
        if attempts.len() >= 12 {
            return false;
        }
        attempts.push_back(now.us);
        true
    }

    fn list(
        &self,
        key: DeviceKey,
        devices: &BTreeMap<DeviceKey, LiveDevice>,
    ) -> Vec<PartyListing> {
        self.rooms
            .values()
            .filter_map(|room| {
                let owner = room.screens.iter().find(|s| {
                    s.key.account_id == key.account_id
                        && (s.key == key || s.link.is_some())
                })?;
                let device = devices.get(&owner.key)?;
                Some(PartyListing {
                    room: room.id,
                    device: device
                        .display_name
                        .clone()
                        .unwrap_or_else(|| device.state.name.clone()),
                    screens: room.screens.len() as u32,
                })
            })
            .collect()
    }
}

impl HubCore {
    /// Server-only projection for correlating ordinary completions. No
    /// position, proof of completion, playback credential or code crosses it.
    pub fn party_membership_revision(&self) -> u64 {
        self.parties.membership_revision
    }

    pub fn party_memberships(
        &self,
    ) -> impl Iterator<Item = (DeviceKey, Uuid, PartyTarget)> + '_ {
        self.parties
            .membership
            .iter()
            .map(|(key, id)| (*key, *id, self.parties.rooms[id].media.target()))
    }

    fn party_send(&mut self, link: LinkId, event: PartyEvent, now: Now) {
        self.send(link, ServerFrame::Party(event), now);
    }

    fn refuse_party(
        &mut self,
        link: LinkId,
        request: Uuid,
        problem: PartyProblem,
        now: Now,
    ) {
        self.party_send(link, PartyEvent::Refused { request, problem }, now);
    }

    fn broadcast_party(&mut self, room: Uuid, now: Now) {
        let Some(room) = self.parties.rooms.get_mut(&room) else {
            return;
        };
        room.sequence += 1;
        let updates: Vec<_> = room
            .screens
            .iter()
            .filter_map(|s| Some((s.link?, room.snapshot(s.key))))
            .collect();
        for (link, snapshot) in updates {
            self.party_send(link, PartyEvent::Changed { snapshot }, now);
        }
    }

    fn request_access(
        &mut self,
        link: LinkId,
        request: Uuid,
        target: PartyTarget,
        admission: Admission,
        now: Now,
    ) {
        self.parties.checks += 1;
        let check = PartyCheck {
            id: Uuid::new_v5(&self.boot_id, &self.parties.checks.to_be_bytes()),
            target,
            creating: matches!(admission, Admission::Create { .. }),
        };
        self.parties.pending.insert(
            link,
            PendingAccess {
                request,
                check,
                admission,
                deadline: now.us.saturating_add(ACCESS_TIMEOUT),
            },
        );
        self.effects.push(Effect::CheckParty { link, check });
    }

    pub(super) fn party_request(
        &mut self,
        link: LinkId,
        intent: IntentKey,
        request: PartyRequest,
        now: Now,
    ) {
        let key = intent.controller;
        let id = intent.id;
        let current = self.parties.membership.get(&key).copied();
        let unavailable = PartyProblem::Unavailable;
        match request {
            PartyRequest::Discover => {
                let rooms = self.parties.list(key, &self.devices);
                self.party_send(
                    link,
                    PartyEvent::Rooms { request: id, rooms },
                    now,
                );
            }
            PartyRequest::Create { .. }
            | PartyRequest::Join { .. }
            | PartyRequest::JoinOwn { .. }
            | PartyRequest::Resume { .. } => {
                if !self.devices[&key].caps.video
                    || self.parties.retired.contains(&intent)
                {
                    self.refuse_party(link, id, unavailable, now);
                    return;
                }
                if let Some(room) = current {
                    let active = &self.parties.rooms[&room];
                    if active.screens.iter().any(|s| {
                        s.key == key
                            && s.link == Some(link)
                            && s.joined_by == id
                    }) {
                        let snapshot = active.snapshot(key);
                        self.party_send(
                            link,
                            PartyEvent::Joined {
                                request: id,
                                snapshot,
                            },
                            now,
                        );
                        return;
                    }
                    if !matches!(request, PartyRequest::Resume { room: r } if r == room)
                        && !matches!(request, PartyRequest::JoinOwn { room: r } if r == room)
                        && !active
                            .screens
                            .iter()
                            .any(|s| s.key == key && s.joined_by == id)
                    {
                        self.refuse_party(link, id, PartyProblem::Busy, now);
                        return;
                    }
                }
                if let Some(pending) = self.parties.pending.get(&link) {
                    if pending.request != id {
                        self.refuse_party(link, id, PartyProblem::Busy, now);
                    }
                    return;
                }
                if self.pending.values().any(|p| {
                    p.target == key
                        || p.source.as_ref().is_some_and(|s| s.key == key)
                }) {
                    self.refuse_party(link, id, PartyProblem::Busy, now);
                    return;
                }
                if let Some(room) = current {
                    let target = self.parties.rooms[&room].media.target();
                    self.request_access(
                        link,
                        id,
                        target,
                        Admission::Join {
                            room,
                            via: Via::Resume,
                        },
                        now,
                    );
                    return;
                }
                if matches!(request, PartyRequest::Resume { .. }) {
                    self.refuse_party(link, id, PartyProblem::Ended, now);
                    return;
                }
                if !self.parties.allow_attempt(key.account_id, now) {
                    self.refuse_party(
                        link,
                        id,
                        PartyProblem::TooManyAttempts,
                        now,
                    );
                    return;
                }
                let target = match request {
                    PartyRequest::Create {
                        target,
                        position_us,
                        shared,
                    } if position_us <= MAX_POSITION => {
                        self.request_access(
                            link,
                            id,
                            target,
                            Admission::Create {
                                position_us,
                                shared,
                            },
                            now,
                        );
                        return;
                    }
                    PartyRequest::Join { code } => {
                        normalized_code(code.as_str()).and_then(|code| {
                            self.parties
                                .rooms
                                .values()
                                .find(|r| r.code.as_str() == code)
                                .map(|r| (r, Via::Code))
                        })
                    }
                    PartyRequest::JoinOwn { room } => self
                        .parties
                        .rooms
                        .get(&room)
                        .filter(|r| r.has_screen(key.account_id))
                        .map(|r| (r, Via::OwnScreen)),
                    _ => None,
                };
                if let Some((room, via)) = target {
                    self.request_access(
                        link,
                        id,
                        room.media.target(),
                        Admission::Join { room: room.id, via },
                        now,
                    );
                } else {
                    self.refuse_party(link, id, unavailable, now);
                }
            }
            PartyRequest::Cancel { admission } => {
                // A close can cross the pending access check, or its successful
                // reply. Match the original operation in both cases.
                let pending =
                    self.parties.pending.get(&link).is_some_and(|p| {
                        p.request == admission
                            && !matches!(p.admission, Admission::Refresh { .. })
                    });
                if pending {
                    self.parties.pending.remove(&link);
                }
                if current.is_some_and(|room| {
                    self.parties.rooms[&room]
                        .screens
                        .iter()
                        .any(|s| s.key == key && s.joined_by == admission)
                }) {
                    self.drop_member(key, None, now);
                } else if pending {
                    self.parties.retire(key, admission);
                }
            }
            PartyRequest::Leave { room } if current == Some(room) => {
                self.drop_member(key, None, now);
            }
            PartyRequest::End { room }
                if current == Some(room)
                    && self.parties.rooms[&room].host == key =>
            {
                if self.active_party(key, link, room) {
                    self.end_party(room, now);
                }
            }
            request => {
                let Some(room) =
                    current.filter(|r| self.active_party(key, link, *r))
                else {
                    self.refuse_party(link, id, unavailable, now);
                    return;
                };
                let r = self.parties.rooms.get_mut(&room).unwrap();
                let result = match request {
                    PartyRequest::Report {
                        room: target,
                        revision,
                        health,
                    } if target == room => {
                        if revision == r.revision && r.report(key, health, now)
                        {
                            self.broadcast_party(room, now);
                        }
                        return;
                    }
                    PartyRequest::Control {
                        room: target,
                        revision,
                        action,
                    } if target == room && revision == r.revision => {
                        r.control(key, action, now)
                    }
                    PartyRequest::Share {
                        room: target,
                        revision,
                        shared,
                    } if target == room
                        && revision == r.revision
                        && r.host == key =>
                    {
                        r.shared = shared;
                        r.revision += 1;
                        Ok(())
                    }
                    PartyRequest::Transfer {
                        room: target,
                        revision,
                        member,
                    } if target == room
                        && revision == r.revision
                        && r.host == key =>
                    {
                        if let Some(next) = r.screens.iter().find(|s| {
                            s.id == member && s.can_host && s.link.is_some()
                        }) {
                            r.host = next.key;
                            r.revision += 1;
                            Ok(())
                        } else {
                            Err(PartyProblem::Changed)
                        }
                    }
                    _ => Err(PartyProblem::Changed),
                };
                match result {
                    Ok(()) => self.broadcast_party(room, now),
                    Err(problem) => self.refuse_party(link, id, problem, now),
                }
            }
        }
    }

    fn active_party(&self, key: DeviceKey, link: LinkId, room: Uuid) -> bool {
        self.parties.rooms.get(&room).is_some_and(|r| {
            r.screens
                .iter()
                .any(|s| s.key == key && s.link == Some(link))
        })
    }

    pub(super) fn party_access(
        &mut self,
        link: LinkId,
        check: PartyCheck,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let Some(key) = self.key_for(link) else {
            return;
        };
        if self
            .parties
            .pending
            .get(&link)
            .is_none_or(|p| p.check != check)
        {
            return;
        }
        let pending = self.parties.pending.remove(&link).unwrap();
        let request = pending.request;
        let hosting = match pending.admission {
            Admission::Create { .. } => true,
            Admission::Join { room, .. } | Admission::Refresh { room } => {
                self.parties.rooms.get(&room).is_some_and(|r| r.host == key)
            }
        };
        let result = grant.filter(|g| {
            g.media.target() == check.target
                && if hosting { g.can_host } else { g.can_join }
        });
        if let Admission::Refresh { room } = pending.admission {
            if self.active_party(key, link, room) {
                let room = self.parties.rooms.get_mut(&room).unwrap();
                if let Some(grant) =
                    result.filter(|g| g.media.target() == room.media.target())
                {
                    if let Some(screen) =
                        room.screens.iter_mut().find(|s| s.key == key)
                    {
                        screen.refresh_at =
                            now.us.saturating_add(ACCESS_INTERVAL);
                        if screen.can_host != grant.can_host
                            || screen.name != grant.name
                        {
                            screen.can_host = grant.can_host;
                            screen.name = grant.name;
                            let id = room.id;
                            self.broadcast_party(id, now);
                        }
                    }
                } else {
                    self.drop_member(key, Some(PartyProblem::Unavailable), now);
                }
            }
            return;
        }
        let Some(grant) = result else {
            self.drop_member(key, Some(PartyProblem::Unavailable), now);
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        };
        let room_id = match pending.admission {
            Admission::Create {
                position_us,
                shared,
            } => {
                if self.parties.rooms.contains_key(&grant.room)
                    || self.parties.rooms.values().any(|r| r.code == grant.code)
                    || self.parties.membership.contains_key(&key)
                {
                    self.refuse_party(link, request, PartyProblem::Busy, now);
                    return;
                }
                self.parties.rooms.insert(
                    grant.room,
                    Room {
                        id: grant.room,
                        code: grant.code,
                        host: key,
                        shared,
                        media: grant.media.clone(),
                        expires: now.us.saturating_add(ROOM_LIFETIME),
                        screens: Vec::new(),
                        timeline: PlaybackTimeline {
                            clock_id: self.boot_id,
                            anchor_us: now.us,
                            position_us: position_us.min(
                                grant.media.duration_us.unwrap_or(MAX_POSITION),
                            ),
                            rate_ppm: 0,
                        },
                        revision: 1,
                        sequence: 0,
                    },
                );
                grant.room
            }
            Admission::Join { room, via } => {
                let member = self.parties.membership.get(&key);
                let Some(active) = self.parties.rooms.get(&room).filter(|r| {
                    r.media.target() == check.target
                        && match via {
                            Via::Resume => member == Some(&room),
                            Via::Code => member.is_none(),
                            // The other screen can leave during the access check.
                            Via::OwnScreen => {
                                member.is_none() && r.has_screen(key.account_id)
                            }
                        }
                }) else {
                    self.refuse_party(
                        link,
                        request,
                        PartyProblem::Unavailable,
                        now,
                    );
                    return;
                };
                if !matches!(via, Via::Resume)
                    && active.screens.len() >= MAX_SCREENS
                {
                    self.refuse_party(link, request, PartyProblem::Full, now);
                    return;
                }
                room
            }
            Admission::Refresh { .. } => unreachable!(),
        };
        let room = self.parties.rooms.get_mut(&room_id).unwrap();
        let refresh_at = now.us.saturating_add(ACCESS_INTERVAL);
        let mut replaced = None;
        if let Some(screen) = room.screens.iter_mut().find(|s| s.key == key) {
            // Keep the stable screen ID, but only the most recent successful
            // admission can cancel it. A retry of that same ID is idempotent.
            if screen.joined_by != request {
                replaced =
                    Some(std::mem::replace(&mut screen.joined_by, request));
            }
            screen.can_host = grant.can_host;
            screen.name = grant.name;
            screen.health = PartyHealth::Loading;
            screen.lost_at = None;
            screen.refresh_at = refresh_at;
            screen.link = Some(link);
        } else {
            let platform = match self.devices[&key].platform.as_str() {
                "android-tv" => "TV",
                "android-phone" => "Android",
                "ios" => "iOS",
                _ => "Desktop",
            };
            room.screens.push(Screen {
                key,
                link: Some(link),
                id: grant.member,
                name: grant.name,
                can_host: grant.can_host,
                platform: Text::new(platform).unwrap(),
                health: PartyHealth::Loading,
                refresh_at,
                lost_at: None,
                stalled_at: None,
                settled: false,
                holding: false,
                joined_by: request,
            });
        }
        if self.parties.membership.insert(key, room_id).is_none() {
            self.parties.membership_revision += 1;
        }
        let snapshot = room.snapshot(key);
        if let Some(previous) = replaced {
            self.parties.retire(key, previous);
        }
        self.party_send(link, PartyEvent::Joined { request, snapshot }, now);
        self.broadcast_party(room_id, now);
    }

    pub(super) fn party_disconnected(
        &mut self,
        key: DeviceKey,
        link: LinkId,
        bye: bool,
        now: Now,
    ) {
        self.parties.pending.remove(&link);
        let Some(&id) = self.parties.membership.get(&key) else {
            return;
        };
        if bye {
            self.drop_member(key, None, now);
            return;
        }
        let room = self.parties.rooms.get_mut(&id).unwrap();
        let waiting = room.waiting();
        if let Some(s) = room.screens.iter_mut().find(|s| s.link == Some(link))
        {
            s.link = None;
            s.health = PartyHealth::Reconnecting;
            s.lost_at = self.devices[&key].lost_at;
            s.settled = false;
            s.stalled_at = None;
            s.holding = false;
            room.release_hold(waiting, now);
            self.broadcast_party(id, now);
        }
    }

    fn retire_screen(
        &mut self,
        screen: Screen,
        room: Uuid,
        reason: Option<PartyProblem>,
        now: Now,
    ) {
        self.parties.membership.remove(&screen.key);
        self.parties.membership_revision += 1;
        self.parties.retire(screen.key, screen.joined_by);
        if let Some(link) = screen.link {
            self.parties.pending.remove(&link);
            self.party_send(link, PartyEvent::Left { room, reason }, now);
        }
    }

    pub(super) fn drop_member(
        &mut self,
        key: DeviceKey,
        reason: Option<PartyProblem>,
        now: Now,
    ) {
        let Some(&id) = self.parties.membership.get(&key) else {
            return;
        };
        let room = self.parties.rooms.get_mut(&id).unwrap();
        let waiting = room.waiting();
        let index = room.screens.iter().position(|s| s.key == key).unwrap();
        let screen = room.screens.remove(index);
        if room.screens.is_empty() {
            self.parties.rooms.remove(&id);
        } else {
            if room.host == key {
                let successor = room
                    .screens
                    .iter()
                    .filter(|s| s.can_host)
                    .min_by_key(|s| s.link.is_none());
                let Some(successor) = successor else {
                    self.retire_screen(screen, id, reason, now);
                    self.end_party(id, now);
                    return;
                };
                room.host = successor.key;
                room.revision += 1;
            }
            room.release_hold(waiting, now);
        }
        self.retire_screen(screen, id, reason, now);
        self.broadcast_party(id, now);
    }

    fn end_party(&mut self, id: Uuid, now: Now) {
        if let Some(room) = self.parties.rooms.remove(&id) {
            for screen in room.screens {
                self.retire_screen(screen, id, Some(PartyProblem::Ended), now);
            }
        }
    }

    pub(super) fn expire_parties(&mut self, now: Now) {
        let parties = &mut self.parties;
        parties.attempts.retain(|_, attempts| {
            attempts.retain(|time| now.us.saturating_sub(*time) < 60 * SECOND);
            !attempts.is_empty()
        });
        let mut ended = Vec::new();
        let mut updates = Vec::new();
        let mut gone = Vec::new();
        let mut refresh = Vec::new();
        for room in parties.rooms.values_mut() {
            if now.us >= room.expires {
                ended.push(room.id);
                continue;
            }
            if room.pause_for_stalls(now) {
                updates.push(room.id);
            }
            for s in &room.screens {
                if s.lost_at
                    .is_some_and(|at| now.us.saturating_sub(at) >= GRACE)
                {
                    gone.push(s.key);
                } else if let Some(link) = s.link
                    && now.us >= s.refresh_at
                    && !parties.pending.contains_key(&link)
                {
                    refresh.push((link, room.id, room.media.target()));
                }
            }
        }
        let timeouts: Vec<_> = parties
            .pending
            .iter()
            .filter_map(|(link, p)| {
                (now.us >= p.deadline).then_some((*link, p.check))
            })
            .collect();
        for (link, check) in timeouts {
            self.party_access(link, check, None, now);
        }
        for id in ended {
            self.end_party(id, now);
        }
        for key in gone {
            self.drop_member(key, None, now);
        }
        for id in updates {
            self.broadcast_party(id, now);
        }
        for (link, room, target) in refresh {
            // Expiring a host can end this room while other checks were due.
            if !self.parties.rooms.contains_key(&room) {
                continue;
            }
            self.request_access(
                link,
                Uuid::nil(),
                target,
                Admission::Refresh { room },
                now,
            );
        }
    }

    /// Same-account remote transport buttons follow the target screen's
    /// room permissions. A move or replacement would silently tear down a
    /// participant, so it requires leaving first. Volume remains local.
    pub(super) fn party_remote_intent(
        &mut self,
        key: IntentKey,
        intent: &Intent,
        target: DeviceKey,
        source: Option<&Source>,
        now: Now,
    ) -> bool {
        if matches!(intent, Intent::Volume { .. }) {
            return false;
        }
        let involved = |device: DeviceKey| {
            self.parties.membership.contains_key(&device)
                || self.devices.get(&device).and_then(|d| d.link).is_some_and(
                    |link| self.parties.pending.contains_key(&link),
                )
        };
        if !involved(target) && source.is_none_or(|s| !involved(s.key)) {
            return false;
        }
        if let Intent::Control { action, .. } = intent
            && let Some(&id) = self.parties.membership.get(&target)
            && let Some(link) = self.devices.get(&target).and_then(|d| d.link)
            && self.active_party(target, link, id)
            && let Some(room) = self.parties.rooms.get_mut(&id)
            && source.is_some_and(|s| s.session.item.id == room.media.item)
            && room.control(target, action.clone(), now).is_ok()
        {
            self.broadcast_party(id, now);
            self.remember(key, IntentOutcome::Done);
            self.status(key, Status::Done, now);
        } else {
            self.fail_direct(
                key,
                FailedReason::LoadFailed {
                    detail: Text::new("Use Watch party on the playing screen.")
                        .unwrap(),
                },
                now,
            );
        }
        true
    }
}
