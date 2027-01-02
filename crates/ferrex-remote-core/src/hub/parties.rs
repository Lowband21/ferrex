//! Shared viewing is independent of the exclusive ownership revision of a
//! handoff. The hub never installs cross-account devices in a private roster.
use super::*;
use crate::{devices::DeviceStart, party::*};

mod channel_cursor;
mod devices;
mod listed;
mod live;
mod near;
mod saved;
pub use channel_cursor::ProgrammeMark;
pub use live::{
    ChannelAuthority, ChannelCheck, ChannelGrant, ChannelParticipation,
    ChannelPresenter, LiveChannel,
};
mod orders;
mod scheduled;
pub use orders::{OrderCheck, OrderGrant, OrderItem, OrderPlan, OrderSource};
pub use scheduled::{ProgrammeBinding, ProgrammeKey};
mod programme;
mod story;
use programme::{ADVANCE_LIMIT, ADVANCE_RETRY, Entry, PendingSelection};
pub use programme::{
    ChannelItem, ChannelRef, PartyChannel, PartyLookup, PartySource,
    PartyViewer,
};
pub use saved::SavedParty;
use saved::{STORE_INTERVAL, Seen};
pub use story::{StoryAdmissions, StoryParty};

const ROOM_LIFETIME: u64 = 24 * 60 * 60 * SECOND;
/// Enough for a meal between two episodes, and too short for last night's
/// party to be there in the morning.
const UNWATCHED_LIMIT: u64 = 30 * 60 * SECOND;
const GRACE: u64 = 30 * SECOND;
const ACCESS_INTERVAL: u64 = 60 * SECOND;
const ACCESS_TIMEOUT: u64 = 10 * SECOND;
/// How soon to look again after the server could not.
const ACCESS_RETRY: u64 = 5 * SECOND;
/// Access can be taken away meanwhile, so a seat does not outlast this.
const UNCHECKED_LIMIT: u64 = 5 * 60 * SECOND;
const MAX_POSITION: u64 = 7 * ROOM_LIFETIME;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyCheck {
    pub id: Uuid,
    pub lookup: Box<PartyLookup>,
}

/// Issued by the link's content resolver, never deserialized from the peer.
#[derive(Clone, Debug)]
pub struct PartyGrant {
    pub live: Option<ChannelGrant>,
    pub media: Option<PartyMedia>,
    pub page: Option<PartyPage>,
    pub channel: Option<PartyChannel>,
    pub position_us: u64,
    pub visible: Vec<Uuid>,
    pub can_host: bool,
    pub can_join: bool,
    pub name: Text,
    pub member: Uuid,
    pub room: Uuid,
    pub code: Text,
}

#[derive(Debug, Clone, Copy)]
enum Via {
    Preview,
    Listed,
    Code,
    Acknowledged,
    OwnScreen,
    Resume,
    /// From before a restart, with what this screen plays and when it asked.
    Return(Option<(DeviceStart, u64)>),
}

impl Via {
    fn has_seat(self) -> bool {
        matches!(self, Self::Resume | Self::Return(_))
    }
}

#[derive(Debug)]
enum Admission {
    Tune {
        channel: Uuid,
        alone: bool,
        queued: Option<(u64, bool)>,
    },
    /// What the host of a channel plays, and when it said so.
    Restore {
        output: ChannelOutput,
        at: u64,
    },
    Create {
        position_us: u64,
        shared: bool,
        automatic: bool,
        playing_since: Option<u64>,
    },
    Join {
        room: Uuid,
        via: Via,
    },
    Refresh {
        room: Uuid,
    },
}

impl Admission {
    fn returns(&self) -> bool {
        matches!(
            self,
            Self::Join {
                via: Via::Return(_),
                ..
            }
        )
    }

    /// Whether its screen sits in the room already.
    fn has_seat(&self) -> bool {
        match self {
            Self::Refresh { .. } => true,
            Self::Join { via, .. } => via.has_seat(),
            _ => false,
        }
    }
}

#[derive(Debug)]
struct PendingAccess {
    check: PartyCheck,
    request: Uuid,
    admission: Admission,
    probe: Option<live::Probe>,
    deadline: u64,
}

#[derive(Debug)]
struct Screen {
    key: DeviceKey,
    link: Option<LinkId>,
    address: Option<std::net::IpAddr>,
    id: Uuid,
    name: Text,
    platform: Text,
    can_host: bool,
    health: PartyHealth,
    refresh_at: u64,
    /// When the seat is given up, while its screen is away.
    held_until: Option<u64>,
    /// Since when no look at the access of this screen has succeeded.
    unchecked: Option<u64>,
    joined_by: Uuid,
    visible: Vec<Uuid>,
}

#[derive(Debug)]
struct Room {
    order: Option<orders::Run>,
    live: Option<LiveChannel>,
    /// Where the film was as the server before this one saw it last. The
    /// clock stands there until somebody who is back knows better.
    adrift: Option<Seen>,
    /// When a group from before a restart ends, unless the host of its
    /// channel comes back.
    host_due: Option<u64>,
    /// Set while nobody has come back since a restart. From that time on the
    /// group is in the way of others who want its channel.
    deserted: Option<u64>,
    stored_at: u64,
    // A fresh shared title starts when a player has actually opened it.
    // Late joins and rebuffering never suspend a running group.
    awaiting_output: bool,
    id: Uuid,
    code: Text,
    expires: u64,
    /// When somebody last watched or changed anything.
    used_at: u64,
    version: u16,
    automatic: bool,
    media: Option<PartyMedia>,
    occurrence: Option<Uuid>,
    channel: Option<PartyChannel>,
    queue: Vec<Entry>,
    queue_revision: u64,
    blocked: bool,
    screens: Vec<Screen>,
    host: DeviceKey,
    shared: bool,
    timeline: PlaybackTimeline,
    revision: u64,
    /// The revision at which somebody last used the controls or said where
    /// the film is. Others only tell who is there.
    acted: u64,
    sequence: u64,
}

impl Room {
    /// Whether somebody asks to join this room, by its code or its channel.
    fn wanted(&self, request: &PartyRequest) -> bool {
        match (request, &self.live) {
            (PartyRequest::Join { code }, None) => {
                !self.listed()
                    && !self.scheduled()
                    && normalized_code(code.as_str())
                        .is_some_and(|code| self.code.as_str() == code)
            }
            (
                PartyRequest::WatchChannel {
                    channel,
                    alone: false,
                },
                Some(live),
            ) => live.link.channel == *channel,
            _ => false,
        }
    }

    /// Whether a screen has the current title open. A pause keeps it open.
    fn watched(&self) -> bool {
        self.media.is_some()
            && self
                .screens
                .iter()
                .any(|s| s.link.is_some() && s.health != PartyHealth::Browsing)
    }

    fn has_screen(&self, account: Uuid) -> bool {
        self.screens
            .iter()
            .any(|s| s.key.account_id == account && s.link.is_some())
    }

    fn snapshot(&self, key: DeviceKey, now: Now) -> PartySnapshot {
        // A new player can open before its first clock estimate. Give it
        // the scene at admission even if nobody has touched the controls
        // for an hour. Project the outgoing copy without moving the room.
        let mut timeline = self.timeline;
        if (self.live.is_some() || self.order.is_some())
            && timeline.rate_ppm > 0
        {
            timeline.position_us = timeline.position_at(now.us).min(
                self.media
                    .as_ref()
                    .and_then(|m| m.duration_us)
                    .unwrap_or(MAX_POSITION),
            );
            timeline.anchor_us = now.us;
        }
        if self.excluded(key) {
            timeline.position_us = 0;
            timeline.rate_ppm = 0;
        }
        PartySnapshot {
            room: self.id,
            code: (key == self.host
                && self.live.is_none()
                && !self.listed()
                && !self.scheduled())
            .then(|| self.code.clone()),
            media: self.media.clone().filter(|_| !self.excluded(key)),
            programme: self.programme(key),
            shared: self.shared,
            // Older hubs used this wire field for an automatic group pause.
            waiting: false,
            near: self.near(key),
            timeline,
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
                    can_host: key == self.host
                        && !self.listed()
                        && s.can_host
                        && self.order_successor(s),
                    yours: s.key == key,
                })
                .chain(self.presenter_member())
                .collect(),
        }
    }

    fn anchor(&mut self, now: Now, play: bool, seek: Option<u64>) {
        let position =
            seek.unwrap_or_else(|| self.timeline.position_at(now.us));
        self.timeline.position_us = position.min(
            self.media
                .as_ref()
                .and_then(|m| m.duration_us)
                .unwrap_or(MAX_POSITION),
        );
        self.timeline.rate_ppm = if play { 1_000_000 } else { 0 };
        self.timeline.anchor_us = now.us;
        self.revision += 1;
        self.acted = self.revision;
    }

    fn pause_if_browsing(&mut self, now: Now) {
        if self.timeline.rate_ppm > 0
            && self
                .screens
                .iter()
                .all(|s| s.health == PartyHealth::Browsing)
        {
            self.anchor(now, false, None);
        }
    }

    fn control(
        &mut self,
        key: DeviceKey,
        action: Action,
        now: Now,
    ) -> Result<(), PartyProblem> {
        let Some(media) = &self.media else {
            return Err(PartyProblem::Changed);
        };
        if self.excluded(key)
            || (self.order.is_some() && self.blocked)
            || (self.host != key && !self.shared)
        {
            return Err(PartyProblem::HostOnly);
        }
        let (play, seek) = match action {
            Action::Play => (true, None),
            Action::Pause => (false, None),
            Action::Seek { item, us }
                if item == media.item && us <= MAX_POSITION =>
            {
                (self.playing(), Some(us))
            }
            _ => return Err(PartyProblem::Changed),
        };
        self.awaiting_output = false;
        self.adrift = None;
        self.anchor(now, play, seek);
        Ok(())
    }

    // Per-screen health is presence information. Only transport commands,
    // programme changes and the last viewer browsing can move the clock.
    fn report(&mut self, key: DeviceKey, health: PartyHealth) -> bool {
        let Some(screen) = self.screens.iter_mut().find(|s| s.key == key)
        else {
            return false;
        };
        if screen.health == health
            || self.media.is_none()
            || screen.health == PartyHealth::Browsing
            || matches!(
                health,
                PartyHealth::Reconnecting | PartyHealth::Browsing
            )
        {
            return false;
        }
        screen.health = health;
        if self.host == key
            && let Some(run) = &mut self.order
        {
            match health {
                PartyHealth::Ready | PartyHealth::BestEffort => {
                    run.ready_host = screen
                        .link
                        .zip(self.occurrence)
                        .map(|(link, occurrence)| (key, link, occurrence));
                }
                PartyHealth::Aligning | PartyHealth::Buffering => {}
                _ => run.ready_host = None,
            }
        }
        true
    }
}

#[derive(Debug, Default)]
pub(super) struct Parties {
    offers: BTreeMap<LinkId, Vec<listed::Offer>>,
    channels: live::Channels,
    rooms: BTreeMap<Uuid, Room>,
    routes: BTreeMap<Uuid, devices::PendingRoute>,
    membership: BTreeMap<DeviceKey, Uuid>,
    membership_revision: u64,
    pending: BTreeMap<LinkId, PendingAccess>,
    selections: BTreeMap<LinkId, PendingSelection>,
    advances: BTreeMap<Uuid, PendingSelection>,
    /// Per account across socket and device replacement.
    attempts: BTreeMap<(Uuid, bool), VecDeque<u64>>,
    /// A late duplicate create/join cannot reverse a subsequent Leave.
    retired: VecDeque<IntentKey>,
    checks: u64,
    /// Rooms that changed since the shell last stored them.
    unsaved: BTreeSet<Uuid>,
    closed_programmes: BTreeMap<Uuid, ProgrammeMark>,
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
        self.allow_lookup(account, false, now)
    }

    // Page refreshes must not use up the budget for code entry or device admission.
    fn allow_lookup(
        &mut self,
        account: Uuid,
        discovery: bool,
        now: Now,
    ) -> bool {
        let attempts = self.attempts.entry((account, discovery)).or_default();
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
        let version = devices.get(&key).map_or(0, |d| d.party_version);
        self.rooms
            .values()
            .filter(|room| {
                room.live.is_none()
                    && !room.listed()
                    && !room.scheduled()
                    && room.version <= version
            })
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
        self.parties.membership.iter().filter_map(|(key, id)| {
            let room = &self.parties.rooms[id];
            let screen = room.screens.iter().find(|s| s.key == *key)?;
            (!room.excluded(*key) && screen.health != PartyHealth::Browsing)
                .then_some((*key, room.occurrence?, room.target()?))
        })
    }

    fn party_send(&mut self, link: LinkId, mut event: PartyEvent, now: Now) {
        // A v10 renderer understands listed sources but treats any queue
        // on such a snapshot as malformed. Keep the checked current cut
        // and transport. One-off previews require a newer controller.
        if let PartyEvent::Joined { snapshot, .. }
        | PartyEvent::Changed { snapshot } = &mut event
            && snapshot.listed()
            && self
                .key_for(link)
                .and_then(|key| self.devices.get(&key))
                .is_none_or(|d| d.party_version < SCHEDULED_ROOM_VERSION)
            && let Some(programme) = snapshot.programme.as_mut()
        {
            programme.queue.clear();
        }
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
        self.parties.unsaved.insert(room);
        self.show_party(room, now);
    }

    /// Tell every screen what only this hub has to know, such as health.
    fn show_party(&mut self, room: Uuid, now: Now) {
        let Some(room) = self.parties.rooms.get_mut(&room) else {
            return;
        };
        room.sequence += 1;
        room.used_at = now.us;
        let updates: Vec<_> = room
            .screens
            .iter()
            .filter_map(|s| Some((s.link?, room.snapshot(s.key, now))))
            .collect();
        if room.screens.iter().any(|s| {
            self.devices.iter().any(|(k, d)| {
                k.account_id == s.key.account_id
                    && d.link.is_some()
                    && d.party_version >= crate::devices::DEVICES_VERSION
            })
        }) {
            self.changed();
        }
        for (link, snapshot) in updates {
            self.party_send(link, PartyEvent::Changed { snapshot }, now);
        }
    }

    fn request_access(
        &mut self,
        link: LinkId,
        request: Uuid,
        target: Option<PartyTarget>,
        admission: Admission,
        now: Now,
    ) {
        // A seat is not given up while the server still looks whether its
        // screen may take it back.
        if let Admission::Join { room, via } = admission
            && via.has_seat()
            && let Some(key) = self.key_for(link)
            && let Some(active) = self.parties.rooms.get_mut(&room)
            && let Some(seat) = active.screens.iter_mut().find(|s| s.key == key)
            && let Some(until) = seat.held_until
        {
            let look = now.us.saturating_add(ACCESS_TIMEOUT + SECOND);
            seat.held_until = Some(until.max(look));
        }
        if let Some((channel, alone)) = self.channel_admission(&admission) {
            self.request_channel(
                link,
                request,
                (channel, alone),
                admission,
                now,
            );
            return;
        }
        let queued = match admission {
            Admission::Tune { .. } | Admission::Restore { .. } => {
                unreachable!()
            }
            Admission::Create { .. } => Vec::new(),
            Admission::Join { room, .. } | Admission::Refresh { room } => {
                self.parties.rooms[&room]
                    .queue
                    .iter()
                    .map(|e| (e.id, e.target))
                    .collect()
            }
        };
        let order = match admission {
            Admission::Join { room, .. } | Admission::Refresh { room } => {
                self.key_for(link).and_then(|k| {
                    self.parties.rooms[&room].order_check(
                        k,
                        matches!(
                            admission,
                            Admission::Join {
                                via: Via::Code | Via::Preview,
                                ..
                            }
                        ),
                    )
                })
            }
            _ => None,
        };
        let check = self.next_check(order.map(PartyLookup::Order).unwrap_or(
            PartyLookup::Admission {
                target,
                adopting: matches!(admission, Admission::Create { .. })
                    || admission.returns(),
                queued,
            },
        ));
        self.parties.pending.insert(
            link,
            PendingAccess {
                request,
                check: check.clone(),
                admission,
                probe: None,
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
        let mut current = self.parties.membership.get(&key).copied();
        let unavailable = PartyProblem::Unavailable;
        match request {
            // The authenticated link handles presence. A pulse cannot
            // create a feed or affect room membership.
            PartyRequest::ChannelPulse { .. } => {}
            PartyRequest::ResumeChannel { output } => {
                if self.devices[&key].party_version >= CHANNEL_VERSION {
                    self.resume_publisher(link, key, id, output, now);
                }
            }
            PartyRequest::ChannelPlayback { output } => {
                if self.devices[&key].party_version >= CHANNEL_VERSION
                    && current.is_none()
                {
                    self.channel_playback(link, key, output, now);
                }
            }
            PartyRequest::OrderOutput { session } => {
                let device = self.devices.get_mut(&key).unwrap();
                if device.party_version >= LISTED_VERSION
                    && device.order_add != session
                {
                    device.order_add = session;
                    self.changed();
                }
            }
            PartyRequest::ShareProgramme {
                add: Some(ticket),
                channel,
                directive,
                prior_credit,
                position_us,
                playing,
            } => {
                if self.devices[&key].party_version < SCHEDULED_ROOM_VERSION
                    || channel.is_nil()
                    || directive.is_nil()
                    || position_us > MAX_POSITION
                    || !self.promote_order(link, intent, ticket, now)
                {
                    self.refuse_party(link, id, PartyProblem::Changed, now);
                    return;
                }
                self.start_order(
                    link,
                    id,
                    OrderCheck::Programme {
                        channel,
                        directive,
                        prior_credit,
                    },
                    position_us,
                    playing,
                    now,
                );
            }
            PartyRequest::ShareOrder {
                add: Some(ticket),
                order,
                prior_credit,
                revision,
                play,
                position_us,
                playing,
            } => {
                if order.is_nil()
                    || play.is_nil()
                    || position_us > MAX_POSITION
                    || !self.promote_order(link, intent, ticket, now)
                {
                    self.refuse_party(link, id, PartyProblem::Changed, now);
                    return;
                }
                self.start_order(
                    link,
                    id,
                    OrderCheck::Start {
                        order,
                        prior_credit,
                        revision,
                        play,
                    },
                    position_us,
                    playing,
                    now,
                );
            }
            command @ PartyRequest::GroupControl { .. } => {
                self.group_control(link, intent, command, now);
            }
            PartyRequest::Route { route } => {
                self.route_devices(link, intent, route, now);
            }
            PartyRequest::AcceptDevice { ticket, host } => {
                self.accept_device(link, intent, ticket, host, now);
            }
            PartyRequest::DeclineDevice { ticket } => {
                self.decline_device(link, ticket, now);
            }
            PartyRequest::Discover => {
                let rooms = self.parties.list(key, &self.devices);
                self.party_send(
                    link,
                    PartyEvent::Rooms { request: id, rooms },
                    now,
                );
            }
            PartyRequest::ListCollection { .. }
            | PartyRequest::FindCollection { .. }
            | PartyRequest::JoinCollection { .. }
            | PartyRequest::ShareProgramme { .. }
            | PartyRequest::ShareOrder { .. }
            | PartyRequest::PlayQueue { .. }
            | PartyRequest::WatchChannel { .. }
            | PartyRequest::Open { .. }
            | PartyRequest::Create { .. }
            | PartyRequest::JoinOrder { .. }
            | PartyRequest::Join { .. }
            | PartyRequest::JoinOwn { .. }
            | PartyRequest::Resume { .. }
            | PartyRequest::Return { .. } => {
                let back = match request {
                    PartyRequest::Resume { room }
                    | PartyRequest::Return { room, .. } => Some(room),
                    _ => None,
                };
                let device = &self.devices[&key];
                // A native catalog rendering has an opaque, non-transferable
                // item. PlayQueue authorizes the saved station afresh, never
                // that item. A screen that comes back to its seat shows the
                // title of the room, whichever way it renders it, and hears
                // if the room is over. Other admissions still require a
                // normal item.
                let own = match request {
                    PartyRequest::ShareProgramme { .. } => {
                        device.party_version >= SCHEDULED_ROOM_VERSION
                    }
                    PartyRequest::ShareOrder { .. } => {
                        device.party_version >= ORDER_VERSION
                    }
                    PartyRequest::PlayQueue { .. } => {
                        device.party_version >= LISTENING_VERSION
                    }
                    _ => back.is_some(),
                };
                // A registered desktop receiver may replace a private
                // catalog session, but only with a freshly checked order.
                // Never treat the opaque session as a shareable source.
                let opaque = device
                    .state
                    .session
                    .as_ref()
                    .is_some_and(|s| s.control_only);
                let receiving = device.party_version >= ORDER_VERSION
                    && matches!(
                        request,
                        PartyRequest::Join { .. }
                            | PartyRequest::ListCollection { .. }
                            | PartyRequest::FindCollection { .. }
                            | PartyRequest::JoinCollection { .. }
                            | PartyRequest::JoinOrder { .. }
                            | PartyRequest::JoinOwn { .. }
                    );
                if !device.caps.video
                    || (opaque && !own && !receiving)
                    || self.parties.retired.contains(&intent)
                {
                    self.refuse_party(link, id, unavailable, now);
                    return;
                }
                if current.is_some()
                    && matches!(request, PartyRequest::FindCollection { .. })
                {
                    self.refuse_party(link, id, PartyProblem::Busy, now);
                    return;
                }
                if let Some(room) = current {
                    let active = &self.parties.rooms[&room];
                    if active.screens.iter().any(|s| {
                        s.key == key
                            && s.link == Some(link)
                            && s.joined_by == id
                    }) {
                        let snapshot = active.snapshot(key, now);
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
                    if back != Some(room)
                        && !matches!(request, PartyRequest::JoinOwn { room: r } if r == room)
                        && !active
                            .screens
                            .iter()
                            .any(|s| s.key == key && s.joined_by == id)
                    {
                        let here =
                            |s: &Screen| s.key == key && s.link.is_some();
                        if active.screens.iter().any(here) {
                            let problem = PartyProblem::Busy;
                            self.refuse_party(link, id, problem, now);
                            return;
                        }
                        // The seat waits for an app that was started anew
                        // meanwhile and does not know of it. Whoever asks for
                        // the same room gets it back, and a code that leads
                        // nowhere does not cost it.
                        if !active.wanted(&request) {
                            let nowhere =
                                matches!(request, PartyRequest::Join { .. })
                                    && !self
                                        .parties
                                        .rooms
                                        .values()
                                        .any(|r| r.wanted(&request));
                            if !nowhere {
                                self.drop_member(key, None, now);
                            }
                            current = None;
                        }
                    }
                }
                if let Some(pending) = self.parties.pending.get(&link) {
                    if pending.request != id {
                        self.refuse_party(link, id, PartyProblem::Busy, now);
                    }
                    return;
                }
                if self.device_routing_busy(key)
                    || self.pending.values().any(|p| {
                        p.target == key
                            || p.source.as_ref().is_some_and(|s| s.key == key)
                    })
                {
                    self.refuse_party(link, id, PartyProblem::Busy, now);
                    return;
                }
                if let Some(room) = current {
                    let target = self.parties.rooms[&room].target();
                    let via = match request {
                        PartyRequest::Return { start, .. } => {
                            Via::Return(start.map(|s| (s, now.us)))
                        }
                        _ => Via::Resume,
                    };
                    self.request_access(
                        link,
                        id,
                        target,
                        Admission::Join { room, via },
                        now,
                    );
                    return;
                }
                if back.is_some() {
                    self.refuse_party(link, id, PartyProblem::Ended, now);
                    return;
                }
                if !matches!(request, PartyRequest::WatchChannel { .. })
                    && !self.parties.allow_lookup(
                        key.account_id,
                        matches!(request, PartyRequest::FindCollection { .. }),
                        now,
                    )
                {
                    self.refuse_party(
                        link,
                        id,
                        PartyProblem::TooManyAttempts,
                        now,
                    );
                    return;
                }
                let listed = self.devices[&key].party_version >= LISTED_VERSION;
                let acknowledged =
                    matches!(request, PartyRequest::JoinOrder { .. });
                if let PartyRequest::ListCollection {
                    collection,
                    revision,
                } = request
                    && listed
                    && !collection.is_nil()
                    && i64::try_from(revision).is_ok()
                {
                    self.start_order(
                        link,
                        id,
                        OrderCheck::List {
                            collection,
                            revision,
                        },
                        0,
                        true,
                        now,
                    );
                    return;
                }
                let target = match request {
                    PartyRequest::FindCollection { collection, .. }
                        if listed =>
                    {
                        self.parties.offers.remove(&link);
                        self.parties
                            .rooms
                            .values()
                            .find(|r| r.lists(collection) && r.offering())
                            .map(|r| (r, Via::Preview))
                    }
                    PartyRequest::JoinCollection { ticket } if listed => self
                        .redeem(link, ticket, now)
                        .and_then(|id| self.parties.rooms.get(&id))
                        .map(|room| (room, Via::Listed)),
                    PartyRequest::ShareProgramme {
                        add: None,
                        channel,
                        directive,
                        prior_credit,
                        position_us,
                        playing,
                    } if self.devices[&key].party_version
                        >= SCHEDULED_ROOM_VERSION
                        && !channel.is_nil()
                        && !directive.is_nil()
                        && position_us <= MAX_POSITION =>
                    {
                        self.start_order(
                            link,
                            id,
                            OrderCheck::Programme {
                                channel,
                                directive,
                                prior_credit,
                            },
                            position_us,
                            playing,
                            now,
                        );
                        return;
                    }
                    PartyRequest::ShareOrder {
                        add: None,
                        order,
                        prior_credit,
                        revision,
                        play,
                        position_us,
                        playing,
                    } if self.devices[&key].party_version >= ORDER_VERSION
                        && !order.is_nil()
                        && !play.is_nil()
                        && position_us <= MAX_POSITION =>
                    {
                        self.start_order(
                            link,
                            id,
                            OrderCheck::Start {
                                order,
                                prior_credit,
                                revision,
                                play,
                            },
                            position_us,
                            playing,
                            now,
                        );
                        return;
                    }
                    PartyRequest::PlayQueue {
                        station,
                        position_us,
                        playing,
                    } if !station.is_nil()
                        && position_us <= MAX_POSITION
                        && self.devices[&key].party_version
                            >= LISTENING_VERSION =>
                    {
                        self.request_access(
                            link,
                            id,
                            None,
                            Admission::Tune {
                                channel: station,
                                alone: false,
                                queued: Some((position_us, playing)),
                            },
                            now,
                        );
                        return;
                    }
                    PartyRequest::WatchChannel { channel, alone }
                        if !channel.is_nil()
                            && self.devices[&key].party_version
                                >= CHANNEL_VERSION =>
                    {
                        self.request_access(
                            link,
                            id,
                            None,
                            Admission::Tune {
                                channel,
                                alone,
                                queued: None,
                            },
                            now,
                        );
                        return;
                    }
                    PartyRequest::Open { shared }
                        if self.devices[&key].party_version >= 2 =>
                    {
                        self.request_access(
                            link,
                            id,
                            None,
                            Admission::Create {
                                position_us: 0,
                                shared,
                                automatic: false,
                                playing_since: None,
                            },
                            now,
                        );
                        return;
                    }
                    PartyRequest::Create {
                        target,
                        position_us,
                        shared,
                    } if position_us <= MAX_POSITION => {
                        self.request_access(
                            link,
                            id,
                            Some(target),
                            Admission::Create {
                                position_us,
                                shared,
                                automatic: false,
                                playing_since: None,
                            },
                            now,
                        );
                        return;
                    }
                    PartyRequest::Join { code }
                    | PartyRequest::JoinOrder { code } => {
                        normalized_code(code.as_str()).and_then(|code| {
                            self.parties
                                .rooms
                                .values()
                                .find(|r| {
                                    r.live.is_none()
                                        && !r.listed()
                                        && !r.scheduled()
                                        && (!acknowledged || r.order.is_some())
                                        && r.code.as_str() == code
                                })
                                .map(|r| {
                                    (
                                        r,
                                        if acknowledged {
                                            Via::Acknowledged
                                        } else {
                                            Via::Code
                                        },
                                    )
                                })
                        })
                    }
                    PartyRequest::JoinOwn { room } => self
                        .parties
                        .rooms
                        .get(&room)
                        .filter(|r| {
                            r.live.is_none() && r.has_screen(key.account_id)
                        })
                        .map(|r| (r, Via::OwnScreen)),
                    _ => None,
                };
                if let Some((room, via)) = target.filter(|(r, _)| {
                    r.version <= self.devices[&key].party_version
                        && (!opaque || r.order.is_some())
                }) {
                    self.request_access(
                        link,
                        id,
                        room.target(),
                        Admission::Join { room: room.id, via },
                        now,
                    );
                } else {
                    self.refuse_party(link, id, unavailable, now);
                }
            }
            PartyRequest::Cancel { admission } => {
                self.cancel_presentation(key, admission, now);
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
                    && self.parties.rooms[&room].host == key
                    && self.parties.rooms[&room].live.is_none() =>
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
                if self.order_request(link, intent, room, &request, now) {
                    return;
                }
                if self.parties.rooms[&room].live.is_some()
                    && self.live_request(link, intent, room, &request, now)
                {
                    return;
                }
                if self.parties.rooms[&room].version >= 2
                    && self.programme_request(link, intent, room, &request, now)
                {
                    return;
                }
                let r = self.parties.rooms.get_mut(&room).unwrap();
                let result = match request {
                    PartyRequest::Report {
                        room: target,
                        revision,
                        health,
                    } if target == room => {
                        if revision == r.revision && r.report(key, health) {
                            if r.awaiting_output
                                && matches!(
                                    health,
                                    PartyHealth::Ready
                                        | PartyHealth::Aligning
                                        | PartyHealth::BestEffort
                                )
                            {
                                r.awaiting_output = false;
                                r.adrift = None;
                                r.anchor(now, true, None);
                                self.parties.unsaved.insert(room);
                            }
                            self.show_party(room, now);
                        }
                        return;
                    }
                    PartyRequest::Control {
                        room: target,
                        revision,
                        action,
                    } if target == room && revision == r.revision => {
                        // A newer transport decision wins over an in-flight
                        // lookup triggered by a previous EOF.
                        r.control(key, action, now).map(|()| {
                            self.parties.advances.remove(&room);
                        })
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
                            s.id == member
                                && s.can_host
                                && s.link.is_some()
                                && r.order_successor(s)
                        }) {
                            r.host = next.key;
                            if r.order.is_some() {
                                self.parties.membership_revision += 1;
                            }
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

    /// A room can end, or give a seat up, while the server looks whether the
    /// screen may take it back.
    fn seat_is_gone(&mut self, key: DeviceKey, link: LinkId, now: Now) -> bool {
        let Some(pending) = self.parties.pending.get(&link) else {
            return false;
        };
        let request = pending.request;
        if !matches!(
            pending.admission,
            Admission::Join { room, via } if via.has_seat()
                && self.parties.membership.get(&key) != Some(&room)
        ) {
            return false;
        }
        self.parties.pending.remove(&link);
        self.refuse_party(link, request, PartyProblem::Ended, now);
        true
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
        if matches!(*check.lookup, PartyLookup::Channel { .. }) {
            self.channel_access(link, check, grant, now);
            return;
        }
        let (target, queued): (_, &[_]) = match &*check.lookup {
            PartyLookup::Order(
                OrderCheck::Start { .. }
                | OrderCheck::Programme { .. }
                | OrderCheck::List { .. },
            ) => (
                grant
                    .as_ref()
                    .and_then(|g| g.media.as_ref())
                    .map(PartyMedia::target),
                &[],
            ),
            PartyLookup::Order(OrderCheck::Current { target, .. }) => {
                (Some(*target), &[])
            }
            PartyLookup::Admission { target, queued, .. } => (*target, queued),
            _ => {
                self.selection_access(link, check, grant, now);
                return;
            }
        };
        let Some(key) = self.key_for(link) else {
            return;
        };
        if self
            .parties
            .pending
            .get(&link)
            .is_none_or(|p| p.check != check)
            || self.seat_is_gone(key, link, now)
        {
            return;
        }
        let pending = self.parties.pending.remove(&link).unwrap();
        let request = pending.request;
        let hosting = match pending.admission {
            Admission::Tune { .. } | Admission::Restore { .. } => {
                unreachable!()
            }
            Admission::Create { .. } => true,
            Admission::Join { room, .. } | Admission::Refresh { room } => {
                self.parties.rooms.get(&room).is_some_and(|r| r.host == key)
            }
        };
        if let PartyLookup::Order(ref verified @ OrderCheck::Current { .. }) =
            *check.lookup
        {
            let room = match pending.admission {
                Admission::Join { room, .. } | Admission::Refresh { room } => {
                    room
                }
                _ => return,
            };
            if self
                .parties
                .rooms
                .get(&room)
                .and_then(|r| {
                    r.order_check(
                        key,
                        matches!(
                            pending.admission,
                            Admission::Join {
                                via: Via::Code | Via::Preview,
                                ..
                            }
                        ),
                    )
                })
                .as_ref()
                != Some(verified)
            {
                if !matches!(pending.admission, Admission::Refresh { .. }) {
                    let problem = if matches!(
                        pending.admission,
                        Admission::Join {
                            via: Via::Preview | Via::Listed,
                            ..
                        }
                    ) {
                        PartyProblem::Unavailable
                    } else {
                        PartyProblem::Changed
                    };
                    self.refuse_party(link, request, problem, now);
                }
                return;
            }
        }
        if let Admission::Join {
            via: Via::Preview,
            room,
        } = pending.admission
        {
            self.offer_collection(link, request, room, grant, now);
            return;
        }
        if matches!(pending.admission, Admission::Join { via: Via::Code, .. })
            && grant.as_ref().is_some_and(|g| {
                g.can_join
                    && matches!(g.live, Some(ChannelGrant::PartialAccess))
            })
        {
            self.refuse_party(link, request, PartyProblem::CannotShare, now);
            return;
        }
        let result = grant.filter(|g| {
            (matches!(
                *check.lookup,
                PartyLookup::Order(OrderCheck::Current { waiting: true, .. })
            ) || g.media.as_ref().map(PartyMedia::target) == target)
                && if hosting { g.can_host } else { g.can_join }
        });
        if let Admission::Refresh { room } = pending.admission {
            if self.active_party(key, link, room) {
                let room = self.parties.rooms.get_mut(&room).unwrap();
                // A slow refresh for a previous scene cannot evict this seat.
                if room.target() != target {
                    return;
                }
                if let Some(grant) = result {
                    if let Some(screen) =
                        room.screens.iter_mut().find(|s| s.key == key)
                    {
                        screen.unchecked = None;
                        screen.refresh_at =
                            now.us.saturating_add(ACCESS_INTERVAL);
                        // A concurrent append already checked this seat. A
                        // slow refresh can only revoke titles it checked.
                        let visible: Vec<_> = room
                            .queue
                            .iter()
                            .map(|e| e.id)
                            .filter(|id| {
                                grant.visible.contains(id)
                                    || (room.order.is_none()
                                        && screen.visible.contains(id)
                                        && !queued
                                            .iter()
                                            .any(|(checked, _)| checked == id))
                            })
                            .collect();
                        if screen.can_host != grant.can_host
                            || screen.name != grant.name
                            || screen.visible != visible
                        {
                            screen.visible = visible;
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
        let Some(mut grant) = result else {
            self.drop_member(key, Some(PartyProblem::Unavailable), now);
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        };
        let room_id = match pending.admission {
            Admission::Tune { .. } | Admission::Restore { .. } => {
                unreachable!()
            }
            Admission::Create {
                position_us,
                shared,
                automatic,
                playing_since,
            } => {
                if self.parties.rooms.contains_key(&grant.room)
                    || self.parties.rooms.values().any(|r| r.code == grant.code)
                    || self.parties.membership.contains_key(&key)
                {
                    self.refuse_party(link, request, PartyProblem::Busy, now);
                    return;
                }
                let order = if matches!(
                    *check.lookup,
                    PartyLookup::Order(
                        OrderCheck::Start { .. }
                            | OrderCheck::Programme { .. }
                            | OrderCheck::List { .. }
                    )
                ) {
                    let Some(mut run) =
                        orders::Run::open(&mut grant, key.account_id)
                    else {
                        self.refuse_party(
                            link,
                            request,
                            PartyProblem::Unavailable,
                            now,
                        );
                        return;
                    };
                    let source = run.plan.source;
                    let valid = match *check.lookup {
                        PartyLookup::Order(OrderCheck::List {
                            collection,
                            revision,
                        }) => {
                            source.listed.is_some()
                                && source.collection == Some(collection)
                                && source
                                    .revision
                                    .and_then(|n| u64::try_from(n).ok())
                                    == Some(revision)
                        }
                        PartyLookup::Order(OrderCheck::Programme {
                            channel,
                            ..
                        }) => source
                            .programme
                            .is_some_and(|active| active.channel == channel),
                        _ => {
                            source.listed.is_none()
                                && source.programme.is_none()
                        }
                    };
                    if !valid {
                        self.refuse_party(
                            link,
                            request,
                            PartyProblem::Unavailable,
                            now,
                        );
                        return;
                    }
                    if let PartyLookup::Order(OrderCheck::List {
                        collection,
                        ..
                    }) = *check.lookup
                    {
                        run.ordinal = Some(self.listing_number(collection));
                    }
                    Some(run)
                } else {
                    None
                };
                let ordered = order.is_some();
                let scheduled =
                    order.as_ref().is_some_and(|o| o.plan.programme.is_some());
                let listed = order
                    .as_ref()
                    .is_some_and(|o| o.plan.source.listed.is_some());
                self.parties.rooms.insert(
                    grant.room,
                    Room {
                        order,
                        live: None,
                        awaiting_output: ordered && playing_since.is_some(),
                        adrift: None,
                        host_due: None,
                        deserted: None,
                        stored_at: now.us,
                        id: grant.room,
                        code: grant.code.clone(),
                        host: key,
                        shared,
                        version: if scheduled {
                            SCHEDULED_ROOM_VERSION
                        } else if listed {
                            LISTED_VERSION
                        } else if ordered {
                            ORDER_VERSION
                        } else {
                            self.devices[&key].party_version.min(PARTY_VERSION)
                        },
                        automatic,
                        occurrence: grant.media.as_ref().map(|_| grant.room),
                        channel: None,
                        queue: Vec::new(),
                        queue_revision: 1,
                        blocked: false,
                        media: grant.media.clone(),
                        expires: now.us.saturating_add(ROOM_LIFETIME),
                        used_at: now.us,
                        screens: Vec::new(),
                        timeline: PlaybackTimeline {
                            clock_id: self.boot_id,
                            anchor_us: playing_since.unwrap_or(now.us),
                            position_us: position_us.min(
                                grant
                                    .media
                                    .as_ref()
                                    .and_then(|m| m.duration_us)
                                    .unwrap_or(MAX_POSITION),
                            ),
                            rate_ppm: if !ordered && playing_since.is_some() {
                                1_000_000
                            } else {
                                0
                            },
                        },
                        revision: 1,
                        acted: 1,
                        sequence: 0,
                    },
                );
                grant.room
            }
            Admission::Join { room, via } => {
                let member = self.parties.membership.get(&key);
                // The party went on to another title during the check. The
                // seat is still there, so look at that title instead.
                if via.has_seat()
                    && member == Some(&room)
                    && let Some(current) = self.parties.rooms.get(&room)
                    && current.target() != target
                {
                    let target = current.target();
                    self.request_access(
                        link,
                        request,
                        target,
                        pending.admission,
                        now,
                    );
                    return;
                }
                let Some(active) = self.parties.rooms.get(&room).filter(|r| {
                    r.target() == target
                        && r.version <= self.devices[&key].party_version
                        && match via {
                            Via::Preview => false,
                            Via::Listed => member.is_none() && r.offering(),
                            Via::Resume | Via::Return(_) => {
                                member == Some(&room)
                            }
                            Via::Code | Via::Acknowledged => member.is_none(),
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
                if !via.has_seat() && active.screens.len() >= MAX_SCREENS {
                    self.refuse_party(link, request, PartyProblem::Full, now);
                    return;
                }
                room
            }
            Admission::Refresh { .. } => unreachable!(),
        };
        if matches!(
            pending.admission,
            Admission::Join {
                via: Via::Code | Via::Acknowledged,
                ..
            }
        ) {
            self.parties.rooms.get_mut(&room_id).unwrap().automatic = false;
        }
        if let Admission::Join {
            via: Via::Return(start),
            ..
        } = pending.admission
        {
            let room = self.parties.rooms.get_mut(&room_id).unwrap();
            room.find_place(start, now);
        }
        self.admit_screen((key, link), room_id, request, grant, queued, now);
    }

    /// The server could not look, which says nothing about the screen. A
    /// member keeps its seat until a later look succeeds. Anybody else hears
    /// that the server did not respond.
    pub(super) fn party_unchecked(
        &mut self,
        link: LinkId,
        check: PartyCheck,
        now: Now,
    ) {
        if self.selection_unchecked(link, &check, now)
            || self.change_unchecked(link, &check, now)
            || self.presenter_unchecked(link, &check, now)
        {
            return;
        }
        let asked = self
            .parties
            .pending
            .get(&link)
            .filter(|p| p.check == check)
            .map(|p| match p.admission {
                Admission::Refresh { room } => (Some(room), None, None),
                Admission::Join { room, via } if via.has_seat() => {
                    (Some(room), Some(p.request), Some(via))
                }
                _ => (None, Some(p.request), None),
            });
        let Some((seat, request, via)) = asked else {
            return;
        };
        let Some(room) = seat else {
            if matches!(*check.lookup, PartyLookup::Channel { .. }) {
                self.channel_access(link, check, None, now);
            } else if let Some(request) = request {
                self.parties.pending.remove(&link);
                let problem = PartyProblem::Disconnected;
                self.refuse_party(link, request, problem, now);
            }
            return;
        };
        self.parties.pending.remove(&link);
        let Some(key) = self.key_for(link) else {
            return;
        };
        let Some(active) = self
            .parties
            .rooms
            .get_mut(&room)
            .filter(|_| self.parties.membership.get(&key) == Some(&room))
        else {
            if let Some(request) = request {
                self.refuse_party(link, request, PartyProblem::Ended, now);
            }
            return;
        };
        let seat = active.screens.iter().find(|s| s.key == key).unwrap();
        let since = seat.unchecked.unwrap_or(now.us);
        if now.us.saturating_sub(since) >= UNCHECKED_LIMIT {
            let problem = PartyProblem::Disconnected;
            self.drop_member(key, Some(problem), now);
            if let Some(request) = request {
                self.refuse_party(link, request, problem, now);
            }
            return;
        }
        if let Some(request) = request {
            // What the last look found still holds.
            let grant = PartyGrant {
                live: None,
                media: active.media.clone(),
                page: None,
                channel: None,
                position_us: 0,
                visible: seat.visible.clone(),
                can_host: seat.can_host,
                can_join: true,
                name: seat.name.clone(),
                member: seat.id,
                room,
                code: active.code.clone(),
            };
            if let Some(Via::Return(start)) = via {
                active.find_place(start, now);
            }
            self.admit_screen((key, link), room, request, grant, &[], now);
        }
        if let Some(screen) = self
            .parties
            .rooms
            .get_mut(&room)
            .and_then(|r| r.screens.iter_mut().find(|s| s.key == key))
        {
            screen.unchecked = Some(since);
            screen.refresh_at = now.us.saturating_add(ACCESS_RETRY);
        }
    }

    fn admit_screen(
        &mut self,
        (key, link): (DeviceKey, LinkId),
        room_id: Uuid,
        request: Uuid,
        grant: PartyGrant,
        queued: &[(Uuid, PartyTarget)],
        now: Now,
    ) {
        self.stop_presenting(key, now);
        let room = self.parties.rooms.get_mut(&room_id).unwrap();
        room.deserted = None;
        // A new seat must never inherit unchecked titles added while
        // joining. Keep them redacted until a fresh read covers them.
        let refresh_at = if room.order.is_none()
            && room
                .queue
                .iter()
                .any(|entry| !queued.iter().any(|(id, _)| *id == entry.id))
        {
            now.us
        } else {
            now.us.saturating_add(ACCESS_INTERVAL)
        };
        let mut replaced = None;
        let initial_health = if room.media.is_some() && !room.excluded(key) {
            PartyHealth::Loading
        } else {
            PartyHealth::Browsing
        };
        if let Some(screen) = room.screens.iter_mut().find(|s| s.key == key) {
            // Keep the stable screen ID, but only the most recent successful
            // admission can cancel it. A retry of that same ID is idempotent.
            if screen.joined_by != request {
                replaced =
                    Some(std::mem::replace(&mut screen.joined_by, request));
            }
            screen.can_host = grant.can_host;
            screen.name = grant.name;
            screen.visible = grant.visible;
            screen.health = initial_health;
            screen.held_until = None;
            screen.unchecked = None;
            screen.refresh_at = refresh_at;
            screen.link = Some(link);
            screen.address = self.devices[&key].address;
        } else {
            let platform = match self.devices[&key].platform.as_str() {
                "android-tv" | "tv" => "TV",
                "android-phone" => "Android",
                "ios" => "iOS",
                _ => "Desktop",
            };
            room.screens.push(Screen {
                key,
                link: Some(link),
                address: self.devices[&key].address,
                id: grant.member,
                name: grant.name,
                can_host: grant.can_host,
                platform: Text::new(platform).unwrap(),
                visible: grant.visible,
                health: initial_health,
                refresh_at,
                held_until: None,
                unchecked: None,
                joined_by: request,
            });
        }
        self.parties.membership.insert(key, room_id);
        self.parties.membership_revision += 1;
        let snapshot = room.snapshot(key, now);
        if let Some(previous) = replaced {
            self.parties.retire(key, previous);
        }
        self.party_send(link, PartyEvent::Joined { request, snapshot }, now);
        self.broadcast_party(room_id, now);
        self.notify_presenter(room_id, now);
    }

    pub(super) fn party_disconnected(
        &mut self,
        key: DeviceKey,
        link: LinkId,
        bye: bool,
        now: Now,
    ) {
        self.parties.offers.remove(&link);
        let asked = self.parties.pending.remove(&link);
        self.parties.selections.remove(&link);
        if bye {
            self.stop_presenting(key, now);
        }
        let Some(&id) = self.parties.membership.get(&key) else {
            return;
        };
        if bye {
            self.drop_member(key, None, now);
            return;
        }
        let lost_at = self.devices[&key].lost_at;
        let held_until = lost_at.map(|at| at.saturating_add(GRACE));
        let room = self.parties.rooms.get_mut(&id).unwrap();
        // One that was back and still waited for an answer is held as long.
        if asked.is_some_and(|p| p.admission.has_seat())
            && let Some(s) = room.screens.iter_mut().find(|s| s.key == key)
            && s.link.is_none()
        {
            s.held_until = s.held_until.max(held_until);
        }
        if let Some(s) = room.screens.iter_mut().find(|s| s.link == Some(link))
        {
            s.link = None;
            s.health = PartyHealth::Reconnecting;
            s.held_until = held_until;
            if room.live.is_some() && room.shared {
                self.parties.membership_revision += 1;
            }
            self.show_party(id, now);
            self.advance_link_lost(id, link, now);
        }
    }

    fn retire_screen(
        &mut self,
        screen: Screen,
        room: Uuid,
        reason: Option<PartyProblem>,
        release: Option<bool>,
        now: Now,
    ) {
        if self.devices.iter().any(|(k, d)| {
            k.account_id == screen.key.account_id
                && d.link.is_some()
                && d.party_version >= crate::devices::DEVICES_VERSION
        }) {
            self.changed();
        }
        self.parties.membership.remove(&screen.key);
        self.parties.membership_revision += 1;
        self.parties.retire(screen.key, screen.joined_by);
        if let Some(link) = screen.link {
            self.parties.pending.remove(&link);
            self.parties.selections.remove(&link);
            let event = match release {
                Some(stop) => PartyEvent::ReleaseDevice {
                    room,
                    member: screen.id,
                    stop,
                },
                None => PartyEvent::Left { room, reason },
            };
            self.party_send(link, event, now);
        }
    }

    pub(super) fn drop_member(
        &mut self,
        key: DeviceKey,
        reason: Option<PartyProblem>,
        now: Now,
    ) {
        self.leave_screen(key, reason, None, now)
    }

    fn leave_screen(
        &mut self,
        key: DeviceKey,
        reason: Option<PartyProblem>,
        release: Option<bool>,
        now: Now,
    ) {
        let Some(&id) = self.parties.membership.get(&key) else {
            return;
        };
        let room = self.parties.rooms.get_mut(&id).unwrap();
        let index = room.screens.iter().position(|s| s.key == key).unwrap();
        if room.screens.len() == 1
            && let Some(mark) = room.programme_mark(now, true)
        {
            self.parties.closed_programmes.insert(id, mark);
        }
        let screen = room.screens.remove(index);
        let presenter = room.presenter();
        if room.screens.is_empty() {
            let channel = room.live.as_ref().map(|live| live.link.channel);
            self.parties.rooms.remove(&id);
            self.parties.unsaved.insert(id);
            self.parties.channels.changes.remove(&id);
            if let Some(channel) = channel {
                self.wake_channel(channel, false, now);
            }
        } else {
            if room.host == key {
                // Individual progress stays on the starter's account.
                // An explicit Remove can keep that account on a sibling
                // device without handing playback to another listener.
                let successor = room
                    .screens
                    .iter()
                    .filter(|s| {
                        s.can_host
                            && room.order_successor(s)
                            && (room.order.is_none()
                                || release.is_none()
                                || s.key.account_id == key.account_id)
                            && (!room.playlist()
                                || (room.shared && release.is_none())
                                || (release.is_some()
                                    && s.link.is_some()
                                    && (room.shared
                                        || s.key.account_id == key.account_id)
                                    && matches!(
                                        s.health,
                                        PartyHealth::Ready
                                            | PartyHealth::BestEffort
                                    )))
                    })
                    .min_by_key(|s| {
                        (
                            s.link.is_none(),
                            release.is_some()
                                && s.key.account_id != key.account_id,
                        )
                    });
                let Some(successor) = successor else {
                    self.retire_screen(screen, id, reason, release, now);
                    self.end_party(id, now);
                    return;
                };
                room.host = successor.key;
                room.revision += 1;
            }
            if !self.parties.advances.contains_key(&id) {
                room.pause_if_browsing(now);
            }
        }
        let departed = screen.link;
        self.retire_screen(screen, id, reason, release, now);
        if let Some((key, channel)) = presenter {
            self.notify_audience(key, channel, id, now);
        }
        self.broadcast_party(id, now);
        if let Some(link) = departed {
            self.advance_link_lost(id, link, now);
        }
    }

    fn end_party(&mut self, id: Uuid, now: Now) {
        self.close_party(id, Some(PartyProblem::Ended), now)
    }

    /// Without a reason the screens leave quietly: nobody was watching.
    fn close_party(
        &mut self,
        id: Uuid,
        reason: Option<PartyProblem>,
        now: Now,
    ) {
        self.parties.advances.remove(&id);
        self.parties.channels.changes.remove(&id);
        if let Some(room) = self.parties.rooms.remove(&id) {
            if let Some(mark) = room.programme_mark(now, true) {
                self.parties.closed_programmes.insert(id, mark);
            }
            self.parties.unsaved.insert(id);
            if let Some((key, channel)) = room.presenter() {
                self.notify_audience(key, channel, id, now);
            }
            let channel = room.live.as_ref().map(|live| live.link.channel);
            for screen in room.screens {
                self.retire_screen(screen, id, reason, None, now);
            }
            if let Some(channel) = channel {
                // A group that nobody came back to was never live here.
                self.wake_channel(channel, room.deserted.is_some(), now);
            }
        }
    }

    pub(super) fn expire_parties(&mut self, now: Now) {
        self.expire_channels(now);
        self.recheck_renderers(now);
        self.expire_selections(now);
        let parties = &mut self.parties;
        parties.attempts.retain(|_, attempts| {
            attempts.retain(|time| now.us.saturating_sub(*time) < 60 * SECOND);
            !attempts.is_empty()
        });
        let mut ended = Vec::new();
        let mut unwatched = Vec::new();
        let mut gone = Vec::new();
        let mut refresh = Vec::new();
        for room in parties.rooms.values_mut() {
            if now.us >= room.expires {
                ended.push(room.id);
                continue;
            }
            if room.watched() {
                room.used_at = now.us;
            } else if now.us.saturating_sub(room.used_at) >= UNWATCHED_LIMIT {
                unwatched.push(room.id);
                continue;
            }
            let elapsed = now.us.saturating_sub(room.stored_at);
            if (room.order.is_none()
                && room.timeline.rate_ppm > 0
                && elapsed >= STORE_INTERVAL)
                || (elapsed >= 10 * SECOND
                    && room.programme_cursor().is_some()
                    && room.screens.iter().any(|s| s.link.is_some()))
            {
                parties.unsaved.insert(room.id);
            }
            for s in &room.screens {
                // An app that still knows of its seat asks for it at once.
                // One that was started anew does not, and its screen has to
                // be free for something else.
                let forgotten = s.link.is_none()
                    && self.devices.get(&s.key).is_some_and(|d| {
                        now.us.saturating_sub(d.connected_at) >= GRACE
                            && d.link.is_some_and(|link| {
                                !parties.pending.contains_key(&link)
                            })
                    });
                if forgotten || s.held_until.is_some_and(|t| now.us >= t) {
                    gone.push(s.key);
                } else if let Some(link) = s.link
                    && now.us >= s.refresh_at
                    && !parties.pending.contains_key(&link)
                {
                    refresh.push((link, room.id, room.target()));
                }
            }
        }
        let timeouts: Vec<_> = parties
            .pending
            .iter()
            .filter_map(|(link, p)| {
                (now.us >= p.deadline).then(|| (*link, p.check.clone()))
            })
            .collect();
        for (link, check) in timeouts {
            self.party_unchecked(link, check, now);
        }
        for id in ended {
            self.end_party(id, now);
        }
        for id in unwatched {
            self.close_party(id, None, now);
        }
        for key in gone {
            self.drop_member(key, None, now);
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
                || self.device_routing_busy(device)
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
            && let Some(media) = &room.media
            && source.is_some_and(|s| s.session.item.id == media.item)
            && room.control(target, action.clone(), now).is_ok()
        {
            self.parties.advances.remove(&id);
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
