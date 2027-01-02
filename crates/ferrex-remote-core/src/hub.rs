mod parties;
use crate::wire::*;
pub use parties::{
    ChannelAuthority, ChannelCheck, ChannelGrant, ChannelItem,
    ChannelParticipation, ChannelPresenter, ChannelRef, LiveChannel,
    OrderCheck, OrderGrant, OrderItem, OrderPlan, OrderSource, PartyChannel,
    PartyCheck, PartyGrant, PartyLookup, PartySource, PartyViewer,
    ProgrammeBinding, ProgrammeKey, ProgrammeMark, SavedParty, StoryAdmissions,
    StoryParty,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use uuid::Uuid;

pub const MAX_PENDING: usize = 128;
pub const MAX_RESULTS: usize = 256;
pub const LINK_QUEUE: usize = 64;
const SECOND: u64 = 1_000_000;
/// A command already delivered on the current link is re-sent only this often;
/// a new link (Hello) re-sends everything still pending.
const RESEND_US: u64 = SECOND;
const SENT_MEMO: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinkId(pub Uuid);
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub us: u64,
    pub unix_ms: u64,
}
#[derive(Clone, Debug)]
pub enum Event {
    /// Only the authenticated upgrade shell constructs this event; Hello has no identity.
    Connect {
        key: DeviceKey,
        link: LinkId,
        hello: Hello,
    },
    Frame {
        link: LinkId,
        frame: ClientFrame,
    },
    Lost {
        link: LinkId,
    },
    Invalid {
        link: LinkId,
    },
    Overflow {
        link: LinkId,
    },
    Revoke {
        key: DeviceKey,
    },
    /// Only the authenticated owner-side repository can publish an audience
    /// change. None represents a public audience. A private list contains
    /// only the author. This is a revocation hint, never an access grant.
    ChannelChanged {
        channel: Uuid,
        shared: bool,
        audience: Option<Vec<Uuid>>,
    },
    /// Display-only metadata from the authenticated shell, never a playback gate.
    Rename {
        key: DeviceKey,
        name: Text,
    },
    /// Where a link comes from, if the shell can tell. Only a hint at which
    /// screens are close to each other, never a credential.
    Located {
        link: LinkId,
        address: std::net::IpAddr,
    },
    /// Reply from the authenticated link's content resolver. Without a grant
    /// it refuses, which takes a seat away.
    PartyAccess {
        link: LinkId,
        check: PartyCheck,
        grant: Option<Box<PartyGrant>>,
    },
    /// An internal storage failure during a channel handoff.
    ProgrammeAborted {
        room: Uuid,
    },
    /// The resolver did not get as far as an answer. Nobody loses a seat.
    PartyUnchecked {
        link: LinkId,
        check: PartyCheck,
    },
    Tick,
    Shutdown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    CheckParty {
        link: LinkId,
        check: PartyCheck,
    },
    Send {
        link: LinkId,
        frame: ServerFrame,
    },
    /// The shell replaces a latest-value slot, never enqueues rosters behind commands.
    Roster {
        link: LinkId,
        roster: Roster,
    },
    Close {
        link: LinkId,
    },
}
#[derive(Clone, Debug)]
struct LiveDevice {
    link: Option<LinkId>,
    address: Option<std::net::IpAddr>,
    connected_at: u64,
    lost_at: Option<u64>,
    last_ping: u64,
    party_version: u16,
    controller_version: u16,
    order_add: Option<crate::devices::DeviceSession>,
    caps: Caps,
    state: DeviceState,
    display_name: Option<Text>,
    platform: Text,
    last_seen_unix_ms: u64,
    rtt_us: u64,
    // One existing ownership correction per live device; no additional ordering fact.
    tie_adopt: Option<Command>,
    /// Commands delivered on `link` (id, when), bounded.
    sent: VecDeque<(Uuid, u64)>,
}
impl LiveDevice {
    fn ping_deadline(&self) -> u64 {
        let interval = if self.state.background { 15 } else { 5 };
        self.last_ping.saturating_add(3 * interval * SECOND)
    }

    fn presence(&self, now: Now) -> Presence {
        if self.link.is_some() {
            Presence::Online
        } else if self
            .lost_at
            .is_some_and(|t| now.us < t.saturating_add(10 * SECOND))
        {
            Presence::Reconnecting
        } else {
            Presence::Offline
        }
    }
}
#[derive(Clone, Debug)]
struct Source {
    key: DeviceKey,
    session: Session,
}
#[derive(Clone, Debug)]
enum Stage {
    Waiting,
    Confirming {
        replacing: SessionId,
    },
    Preparing {
        command: Command,
        ready: bool,
    },
    Following {
        command: Command,
        leader: Session,
        observed: bool,
    },
    Promoting {
        command: Command,
    },
    Executing {
        command: Command,
    },
    PausingSource {
        command: Command,
        until: u64,
    },
    PausingTarget {
        command: Command,
    },
    Seeking {
        command: Command,
    },
    Resuming {
        command: Command,
    },
    ExitingChannel {
        command: Command,
    },
    LoadingChannel {
        command: Command,
        ready: bool,
    },
    CancellingChannel {
        command: Command,
    },
    RestoringChannel {
        command: Command,
        ready: bool,
    },
}
#[derive(Clone, Debug)]
struct Convergence {
    ready_at: u64,
    sampled_at: u64,
    rebuffer_us: u64,
    buffering: bool,
    source_playing: bool,
    fallback: bool,
}
#[derive(Clone, Debug)]
struct Pending {
    intent: Intent,
    target: DeviceKey,
    source: Option<Source>,
    created: u64,
    deadline: u64,
    stage: Stage,
    convergence: Option<Convergence>,
    /// Failure cleanup remains part of this same bounded Move, never a new intent.
    failure: Option<IntentOutcome>,
}
#[derive(Clone, Debug)]
struct Completed {
    key: IntentKey,
    outcome: IntentOutcome,
}
/// Devices and reachable ownership floors have no count quota. Offline reports
/// are a reclaimable cache; live/reconnecting reports and pending commands retain
/// their referenced ownership facts until they become unreachable.
#[derive(Debug)]
pub struct HubCore {
    boot_id: Uuid,
    roster_rev: u64,
    devices: BTreeMap<DeviceKey, LiveDevice>,
    floors: BTreeMap<(Uuid, SessionId), OwnerRev>,
    pending: BTreeMap<IntentKey, Pending>,
    results: VecDeque<Completed>,
    effects: Vec<Effect>,
    parties: parties::Parties,
}
impl HubCore {
    pub fn new(boot_id: Uuid) -> Self {
        Self {
            boot_id,
            roster_rev: 0,
            devices: BTreeMap::new(),
            floors: BTreeMap::new(),
            pending: BTreeMap::new(),
            results: VecDeque::new(),
            effects: Vec::new(),
            parties: parties::Parties::default(),
        }
    }
    /// The actor must deliver Tick even without inbound traffic. All times use its injected clock.
    pub fn step(&mut self, event: Event, now: Now) -> Vec<Effect> {
        self.effects.clear();
        let before_rev = self.roster_rev;
        // Timeouts happen before inbound work, so late progress cannot revive an expired intent.
        self.expire(now);
        self.expire_parties(now);
        self.expire_device_routes(now);
        self.reclaim_floors();
        match event {
            Event::Connect { key, link, hello } => {
                self.connect(key, link, hello, now)
            }
            Event::Frame { link, frame } => {
                if let Some(key) = self.key_for(link) {
                    self.frame(key, link, frame, now);
                }
            }
            Event::Lost { link } => {
                self.disconnect(link, false, now);
            }
            Event::Invalid { link } => {
                self.close(link, ErrorCode::InvalidData, now)
            }
            Event::Overflow { link } => {
                self.close(link, ErrorCode::Overflow, now)
            }
            Event::PartyAccess { link, check, grant } => {
                self.party_access(link, check, grant.map(|g| *g), now);
            }
            Event::ProgrammeAborted { room } => self.abort_programme(room, now),
            Event::PartyUnchecked { link, check } => {
                self.party_unchecked(link, check, now);
            }
            Event::ChannelChanged {
                channel,
                shared,
                audience,
            } => {
                self.channel_changed(channel, shared, audience.as_deref(), now);
            }
            Event::Revoke { key } => {
                self.stop_presenting(key, now);
                self.drop_member(
                    key,
                    Some(crate::party::PartyProblem::Unavailable),
                    now,
                );
                if let Some(link) = self.devices.get(&key).and_then(|d| d.link)
                {
                    self.close(link, ErrorCode::Revoked, now);
                }
                let pending = self
                    .pending
                    .iter()
                    .filter_map(|(id, p)| {
                        (id.controller == key
                            || p.target == key
                            || p.source
                                .as_ref()
                                .is_some_and(|source| source.key == key))
                        .then_some(*id)
                    })
                    .collect::<Vec<_>>();
                for id in pending {
                    self.finish(
                        id,
                        IntentOutcome::Failed {
                            reason: FailedReason::DeviceOffline,
                        },
                        now,
                    );
                }
                if self.devices.remove(&key).is_some() {
                    self.changed();
                }
            }
            Event::Rename { key, name } => {
                if let Some(device) = self.devices.get_mut(&key) {
                    if device.display_name.as_ref() != Some(&name) {
                        device.display_name = Some(name);
                        self.changed();
                    }
                }
            }
            Event::Located { link, address } => {
                if let Some(key) = self.key_for(link)
                    && let Some(device) = self.devices.get_mut(&key)
                {
                    device.address = Some(address);
                }
            }
            Event::Shutdown => {
                let keys: Vec<_> = self.pending.keys().copied().collect();
                for key in keys {
                    self.finish(
                        key,
                        IntentOutcome::Failed {
                            reason: FailedReason::Superseded,
                        },
                        now,
                    );
                }
                let links: Vec<_> =
                    self.devices.values().filter_map(|d| d.link).collect();
                for link in links {
                    self.close(link, ErrorCode::ServerRestarting, now);
                }
            }
            Event::Tick => {}
        }
        self.progress_devices(now);
        self.progress(now);
        let mut accounts: Vec<_> =
            self.devices.keys().map(|k| k.account_id).collect();
        accounts.sort_unstable();
        accounts.dedup();
        for account in accounts {
            self.reconcile(account, now);
        }
        self.reclaim_floors();
        if before_rev != self.roster_rev {
            self.publish(now);
        }
        debug_assert!(
            self.pending.len() <= MAX_PENDING
                && self.results.len() <= MAX_RESULTS
        );
        std::mem::take(&mut self.effects)
    }
    fn key_for(&self, link: LinkId) -> Option<DeviceKey> {
        self.devices
            .iter()
            .find_map(|(k, d)| (d.link == Some(link)).then_some(*k))
    }
    fn closed_in_step(&self, link: LinkId) -> bool {
        self.effects
            .iter()
            .any(|e| matches!(e, Effect::Close { link: l } if *l == link))
    }
    fn send(&mut self, link: LinkId, frame: ServerFrame, now: Now) {
        if self.closed_in_step(link) {
            return;
        }
        if self
            .effects
            .iter()
            .filter(|e| matches!(e, Effect::Send { link: l, .. } if *l == link))
            .count()
            >= LINK_QUEUE
        {
            self.close(link, ErrorCode::Overflow, now);
        } else {
            self.effects.push(Effect::Send { link, frame });
        }
    }
    fn send_to(&mut self, key: DeviceKey, frame: ServerFrame, now: Now) {
        let Some(device) = self.devices.get_mut(&key) else {
            return;
        };
        let Some(link) = device.link else {
            return;
        };
        if let ServerFrame::Command(command) = &frame {
            if device.sent.iter().any(|&(id, at)| {
                id == command.id && now.us < at.saturating_add(RESEND_US)
            }) {
                return;
            }
            device.sent.retain(|&(id, _)| id != command.id);
            if device.sent.len() == SENT_MEMO {
                device.sent.pop_front();
            }
            device.sent.push_back((command.id, now.us));
        }
        self.send(link, frame, now);
    }
    fn status(&mut self, key: IntentKey, status: Status, now: Now) {
        self.send_to(
            key.controller,
            ServerFrame::IntentStatus { id: key.id, status },
            now,
        );
    }
    fn close(&mut self, link: LinkId, code: ErrorCode, now: Now) {
        if self.closed_in_step(link) {
            return;
        }
        // Reserved error/close effects are outside the command capacity.
        self.effects.push(Effect::Send {
            link,
            frame: ServerFrame::Error { code },
        });
        self.effects.push(Effect::Close { link });
        self.disconnect(link, false, now);
    }
    fn disconnect(&mut self, link: LinkId, bye: bool, now: Now) {
        if let Some(key) = self.key_for(link) {
            let d = self.devices.get_mut(&key).unwrap();
            d.link = None;
            d.tie_adopt = None;
            // A delayed Tick cannot extend either the ordinary ten-second
            // reconnect window or a party's reserved seat.
            d.lost_at = (!bye).then(|| now.us.min(d.ping_deadline()));
            self.party_disconnected(key, link, bye, now);
            self.changed();
            let affected: Vec<_> = self
                .pending
                .iter()
                .filter_map(|(id, p)| {
                    (p.target == key
                        && matches!(p.intent, Intent::Move { .. })
                        // A failed channel Move already follows its retained
                        // settlement/restoration executor. Losing the original
                        // target cannot abandon that phase: its exact receipt
                        // can arrive after reconnect, or restoration may already
                        // be running on the source. The original deadline bounds
                        // both; no new reconnect/recovery lifetime is created.
                        && p.failure.is_none())
                    .then_some(*id)
                })
                .collect();
            for id in affected {
                self.finish(
                    id,
                    IntentOutcome::Failed {
                        reason: FailedReason::DeviceOffline,
                    },
                    now,
                );
            }
        }
    }
    fn changed(&mut self) {
        self.roster_rev = self
            .roster_rev
            .checked_add(1)
            .expect("roster revision exhausted");
    }
    fn valid_state(key: DeviceKey, state: &DeviceState) -> bool {
        state.volume_ppm <= 1_000_000
            && state
                .last_intents
                .iter()
                .all(|h| h.intent.controller.account_id == key.account_id)
            && state.session.as_ref().is_none_or(|s| {
                s.owner_rev.get() > 0
                    && s.owner_rev.get() < u64::MAX
                    && s.timeline.rate_ppm.unsigned_abs() <= 16_000_000
                    && s.outputs
                        .iter()
                        .all(|o| o.device.account_id == key.account_id)
            })
    }
    fn connect(
        &mut self,
        key: DeviceKey,
        link: LinkId,
        hello: Hello,
        now: Now,
    ) {
        if hello.protocol != PROTOCOL {
            self.close(link, ErrorCode::ProtocolMismatch, now);
            return;
        }
        if self.key_for(link).is_some() || !Self::valid_state(key, &hello.state)
        {
            self.close(link, ErrorCode::InvalidData, now);
            return;
        }
        // Offline, unreferenced reports are only a cache. Reclaim using the
        // existing safe criteria on new admission, independently of any quota.
        if !self.devices.contains_key(&key) {
            self.reclaim_devices(now);
        }
        self.ensure_floor(key.account_id, hello.state.session.as_ref());
        if let Some(old) = self.devices.get(&key).and_then(|d| d.link) {
            self.close(old, ErrorCode::Replaced, now);
        }
        let display_name =
            self.devices.get(&key).and_then(|d| d.display_name.clone());
        // Older links do not know how to represent an empty room. Keep
        // their rooms separate so every snapshot is decodable by every seat.
        let requested = hello.party_version.unwrap_or(1);
        let controller_version = if requested
            >= crate::party::SCHEDULED_ROOM_VERSION
            || requested == crate::party::group_controller_protocol()
        {
            crate::party::SCHEDULED_ROOM_VERSION
        } else {
            requested.clamp(1, crate::party::LISTED_VERSION)
        };
        let party_version =
            if requested == crate::party::group_controller_protocol() {
                crate::party::RETURN_VERSION
            } else {
                controller_version
            };
        // An app from before `Return` gave its party up together with the
        // server before this one. Nobody has to wait for its seat.
        let forgotten = party_version < crate::party::RETURN_VERSION
            && !self.devices.contains_key(&key);
        self.devices.insert(
            key,
            LiveDevice {
                party_version,
                controller_version,
                order_add: None,
                link: Some(link),
                address: None,
                connected_at: now.us,
                lost_at: None,
                last_ping: now.us,
                caps: hello.caps,
                state: hello.state,
                display_name,
                platform: hello.platform,
                last_seen_unix_ms: now.unix_ms,
                rtt_us: 0,
                tie_adopt: None,
                sent: VecDeque::new(),
            },
        );
        self.send(
            link,
            ServerFrame::Welcome {
                you: key,
                boot_id: self.boot_id,
                server_us: now.us,
                party_version: Some(party_version),
            },
            now,
        );
        if forgotten {
            self.drop_member(key, None, now);
        }
        self.changed();
    }
    fn ensure_floor(&mut self, account: Uuid, session: Option<&Session>) {
        if let Some(s) = session {
            let key = (account, s.id);
            self.floors
                .entry(key)
                .and_modify(|r| *r = (*r).max(s.owner_rev))
                .or_insert(s.owner_rev);
        }
    }
    fn frame(
        &mut self,
        key: DeviceKey,
        link: LinkId,
        frame: ClientFrame,
        now: Now,
    ) {
        match frame {
            ClientFrame::Hello(_) => {
                self.close(link, ErrorCode::InvalidData, now)
            }
            ClientFrame::Ping { c0, rtt_us } => {
                let device = self.devices.get_mut(&key).unwrap();
                device.last_ping = now.us;
                device.last_seen_unix_ms = now.unix_ms;
                if let Some(rtt) = rtt_us {
                    device.rtt_us = rtt.min(10 * SECOND);
                }
                self.send(
                    link,
                    ServerFrame::Pong {
                        c0,
                        s1: now.us,
                        s2: now.us,
                    },
                    now,
                );
            }
            ClientFrame::Bye => {
                self.disconnect(link, true, now);
                self.close(link, ErrorCode::ClientBye, now);
            }
            ClientFrame::State(state) => {
                if !Self::valid_state(key, &state) {
                    self.close(link, ErrorCode::InvalidData, now);
                    return;
                }
                self.ensure_floor(key.account_id, state.session.as_ref());
                for p in self.pending.values_mut().filter(|p| p.target == key) {
                    let loading = state.session.as_ref().is_some_and(|s| {
                        if s.rendering != Rendering::Loading {
                            return false;
                        }
                        match &p.stage {
                            Stage::Executing { command }
                            | Stage::Preparing { command, .. } => {
                                matches!(&command.body, CommandBody::Load { session, owner_rev, item, .. }
                                    if s.id == *session && s.owner_rev == *owner_rev && s.item == *item)
                            }
                            Stage::LoadingChannel { command, .. } => {
                                matches!(&command.body, CommandBody::LoadChannel { session, owner_rev, channel, .. }
                                    if s.id == *session && s.owner_rev == *owner_rev && s.channel.as_ref() == Some(channel))
                            }
                            _ => false,
                        }
                    });
                    // Recovery inherits this absolute bound. Its own Loading
                    // reports never extend it or restart a controller wait.
                    if p.failure.is_none() && loading {
                        p.deadline = now
                            .us
                            .saturating_add(20 * SECOND)
                            .min(p.created.saturating_add(45 * SECOND));
                    }
                }
                for p in self.pending.values_mut().filter(|p| p.target == key) {
                    if let Stage::Following { observed, .. } = &mut p.stage {
                        *observed = true;
                    }
                }
                if self.devices[&key].state != state {
                    self.devices.get_mut(&key).unwrap().state = state;
                    self.changed();
                }
            }
            ClientFrame::Intent {
                id,
                intent: Intent::Party { request },
            } => {
                self.party_request(
                    link,
                    IntentKey {
                        controller: key,
                        id,
                    },
                    request,
                    now,
                );
            }
            ClientFrame::Intent { id, intent } => self.intent(
                IntentKey {
                    controller: key,
                    id,
                },
                intent,
                now,
            ),
            ClientFrame::Result { command, result } => {
                self.result(key, command, result, now)
            }
        }
    }
    fn mint(
        &mut self,
        account: Uuid,
        session: SessionId,
        now: Now,
    ) -> Option<OwnerRev> {
        let key = (account, session);
        let value = self
            .floors
            .get(&key)
            .map_or(Some(1), |r| r.get().checked_add(1))?
            .max(now.unix_ms);
        if value == u64::MAX {
            return None;
        }
        let rev = OwnerRev(value);
        self.floors.insert(key, rev);
        Some(rev)
    }
    fn command(
        &self,
        key: IntentKey,
        label: &[u8],
        body: CommandBody,
    ) -> Command {
        Command {
            id: command_id(self.boot_id, key, label),
            intent: Some(key),
            body,
        }
    }
    fn renderer(&self, account: Uuid, session: SessionId) -> Option<Source> {
        self.devices
            .iter()
            .filter(|(k, _)| k.account_id == account)
            .filter_map(|(k, d)| {
                d.state
                    .session
                    .as_ref()
                    .filter(|s| {
                        s.id == session
                            && s.role == Role::Leader
                            && s.rendering.steady()
                    })
                    .map(|s| Source {
                        key: *k,
                        session: s.clone(),
                    })
            })
            .max_by_key(|s| s.session.owner_rev)
    }
    fn controller_outcome(&self, key: IntentKey) -> Option<IntentOutcome> {
        // Only this authenticated device's own receipt is controller-known authority.
        self.devices
            .get(&key.controller)?
            .state
            .last_intents
            .iter()
            .find(|receipt| receipt.intent == key)
            .map(|receipt| receipt.outcome.clone())
    }
    fn intent(&mut self, key: IntentKey, intent: Intent, now: Now) {
        if let Some(outcome) = self.controller_outcome(key) {
            if self.pending.get(&key).is_some_and(|p| p.failure.is_some()) {
                // A delayed duplicate cannot abandon this same Move's cleanup.
                return;
            } else if self.pending.contains_key(&key) {
                self.finish(key, outcome, now);
            } else {
                self.remember(key, outcome.clone());
                self.status(key, outcome.into(), now);
            }
            return;
        }
        if let Some(index) = self.results.iter().position(|r| r.key == key) {
            let entry = self.results.remove(index).unwrap();
            self.status(key, entry.outcome.clone().into(), now);
            self.results.push_back(entry);
            return;
        }
        if let Some(existing) = self.pending.get(&key).cloned() {
            if existing.intent == intent {
                let status = match existing.stage {
                    Stage::Confirming { replacing } => {
                        Status::Confirm { replacing }
                    }
                    _ => Status::Accepted,
                };
                self.status(key, status, now);
                return;
            }
            // The same id may upgrade only an outstanding busy confirmation to Replace.
            if !matches!(existing.stage, Stage::Confirming { .. })
                || !Self::is_replace_of(&existing.intent, &intent)
            {
                if let Some(link) =
                    self.devices.get(&key.controller).and_then(|d| d.link)
                {
                    self.close(link, ErrorCode::InvalidData, now);
                }
                return;
            }
            self.pending.get_mut(&key).unwrap().intent = intent;
            self.pending.get_mut(&key).unwrap().stage = Stage::Waiting;
            return;
        }
        // The target's authenticated report carries bounded completed outcomes across rehydration.
        if let Some(outcome) = self
            .devices
            .iter()
            .filter(|(k, _)| k.account_id == key.controller.account_id)
            .flat_map(|(_, d)| d.state.last_intents.iter())
            .find(|h| h.intent == key)
            .map(|h| h.outcome.clone())
        {
            self.remember(key, outcome.clone());
            self.status(key, outcome.into(), now);
            return;
        }
        let source = match &intent {
            Intent::Move { session, .. } | Intent::Control { session, .. } => {
                self.renderer(key.controller.account_id, *session)
            }
            _ => None,
        };
        let target = match &intent {
            Intent::Party { .. } => {
                unreachable!("party intents are routed at receipt")
            }
            Intent::Play { to, .. }
            | Intent::Move { to, .. }
            | Intent::Volume { to, .. } => *to,
            Intent::Control { .. } => match &source {
                Some(s) => s.key,
                None => {
                    self.fail_direct(key, FailedReason::SessionGone, now);
                    return;
                }
            },
        };
        if target.account_id != key.controller.account_id {
            self.fail_direct(key, FailedReason::DeviceOffline, now);
            return;
        }
        if matches!(intent, Intent::Move { .. }) && source.is_none() {
            self.fail_direct(key, FailedReason::SessionGone, now);
            return;
        }
        if source.as_ref().is_some_and(|s| s.session.control_only)
            && matches!(
                &intent,
                Intent::Move { .. }
                    | Intent::Control {
                        action: Action::Next { .. },
                        ..
                    }
            )
        {
            self.fail_direct(key, FailedReason::NotCapable, now);
            return;
        }
        if let Intent::Control {
            action: Action::Seek { item, .. } | Action::Next { from_item: item },
            ..
        } = &intent
            && source.as_ref().is_none_or(|s| s.session.item.id != *item)
        {
            self.fail_direct(key, FailedReason::ItemMismatch, now);
            return;
        }
        if let Intent::Volume { ppm, .. } = intent
            && ppm > 1_000_000
        {
            if let Some(l) = self.devices[&key.controller].link {
                self.close(l, ErrorCode::InvalidData, now);
            }
            return;
        }
        if self.party_remote_intent(key, &intent, target, source.as_ref(), now)
        {
            return;
        }
        if self.pending.len() == MAX_PENDING {
            // Overflow resets the offending controller, including the submitted operation.
            // Store the terminal outcome before closing, so its existing outbox can replay it.
            self.fail_direct(key, FailedReason::Superseded, now);
            if let Some(l) = self.devices[&key.controller].link {
                self.close(l, ErrorCode::Overflow, now);
            }
            return;
        }
        // Human controls supersede the handoff before their original operation
        // is dispatched. Internal fallback Control commands never enter here.
        let earlier = match &intent {
            Intent::Move { session, .. } | Intent::Control { session, .. } => self.pending.iter()
                .filter_map(|(k, p)| (k.controller.account_id == key.controller.account_id
                    && matches!(p.intent, Intent::Move { session: s, .. } if s == *session)).then_some(*k))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let duration =
            if matches!(intent, Intent::Control { .. } | Intent::Volume { .. })
            {
                5
            } else {
                20
            };
        self.pending.insert(
            key,
            Pending {
                intent,
                target,
                source,
                created: now.us,
                deadline: now.us.saturating_add(duration * SECOND),
                stage: Stage::Waiting,
                convergence: None,
                failure: None,
            },
        );
        for old in earlier {
            self.finish(
                old,
                IntentOutcome::Failed {
                    reason: FailedReason::Superseded,
                },
                now,
            );
        }
        self.status(key, Status::Accepted, now);
    }
    fn is_replace_of(a: &Intent, b: &Intent) -> bool {
        let mut updated = a.clone();
        match &mut updated {
            Intent::Play { replace, .. } | Intent::Move { replace, .. } => {
                *replace = true
            }
            _ => return false,
        }
        updated == *b
    }
    fn remember(&mut self, key: IntentKey, outcome: IntentOutcome) {
        if let Some(index) =
            self.results.iter().position(|entry| entry.key == key)
        {
            let mut entry = self.results.remove(index).unwrap();
            entry.outcome = outcome;
            self.results.push_back(entry);
            return;
        }
        if self.results.len() == MAX_RESULTS {
            self.results.pop_front();
        }
        self.results.push_back(Completed { key, outcome });
    }
    fn fail_direct(&mut self, key: IntentKey, reason: FailedReason, now: Now) {
        let outcome = IntentOutcome::Failed { reason };
        self.remember(key, outcome.clone());
        self.status(key, outcome.into(), now);
    }
    fn cancel_channel_acquisition(
        &mut self,
        key: IntentKey,
        p: &Pending,
        now: Now,
    ) {
        let executor = match p.stage {
            Stage::LoadingChannel { .. } | Stage::CancellingChannel { .. } => {
                p.target
            }
            Stage::RestoringChannel { .. } => p.source.as_ref().unwrap().key,
            _ => return,
        };
        let source = p.source.as_ref().unwrap();
        let command = self.command(
            key,
            b"cancel-channel",
            CommandBody::ExitChannel {
                session: source.session.id,
                channel: source.session.channel.clone().unwrap(),
            },
        );
        self.send_to(executor, ServerFrame::Command(command), now);
    }
    fn finish(&mut self, key: IntentKey, outcome: IntentOutcome, now: Now) {
        let Some(mut p) = self.pending.remove(&key) else {
            return;
        };
        let completed = matches!(outcome, IntentOutcome::Done);
        let mut outcome = outcome;
        if let Some(original) = p.failure.clone() {
            if now.us < p.deadline
                && matches!(
                    outcome,
                    IntentOutcome::Failed {
                        reason: FailedReason::Superseded
                    }
                )
            {
                // Repeated Cancel or a competing intent cannot forget an
                // unsettled channel operation or re-enable the original Move.
                self.pending.insert(key, p);
                return;
            }
            outcome = if matches!(outcome, IntentOutcome::Done) {
                original
            } else {
                Self::restoration_failed(
                    original,
                    "The original device could not resume before this request ended.",
                )
            };
        } else if !matches!(outcome, IntentOutcome::Done)
            && matches!(
                p.stage,
                Stage::ExitingChannel { .. } | Stage::LoadingChannel { .. }
            )
            && now.us < p.deadline
        {
            p.failure = Some(outcome);
            if matches!(p.stage, Stage::LoadingChannel { .. }) {
                let source = p.source.as_ref().unwrap();
                let command = self.command(
                    key,
                    b"cancel-channel",
                    CommandBody::ExitChannel {
                        session: source.session.id,
                        channel: source.session.channel.clone().unwrap(),
                    },
                );
                p.stage = Stage::CancellingChannel {
                    command: command.clone(),
                };
                let target = p.target;
                self.pending.insert(key, p);
                self.send_to(target, ServerFrame::Command(command), now);
            } else {
                // Source Exit was already issued. Its matching settlement must
                // arrive before a source Resume can be admitted.
                self.pending.insert(key, p);
            }
            return;
        }
        if !matches!(outcome, IntentOutcome::Done)
            && matches!(
                p.stage,
                Stage::Preparing { .. }
                    | Stage::Following { .. }
                    | Stage::Promoting { .. }
                    | Stage::PausingSource { .. }
                    | Stage::PausingTarget { .. }
                    | Stage::Seeking { .. }
                    | Stage::Resuming { .. }
            )
            && let Some(source) = &p.source
        {
            // FIFO-only, never retained or replayed after a replacement Prepare.
            let mut command = self.command(
                key,
                b"discard",
                CommandBody::Discard {
                    session: source.session.id,
                    item: source.session.item.clone(),
                },
            );
            command.intent = None;
            self.send_to(p.target, ServerFrame::Command(command), now);
            // An issued promotion may have executed while its State/Result is
            // delayed. Restore the still-current natural source above that
            // already-issued revision; P9 retires the destination only after the
            // source actually reports the higher revision. Reuse the existing
            // retained Adopt correction, including its normal resend policy.
            if let Stage::Promoting { command } = &p.stage
                && let CommandBody::Adopt {
                    owner_rev: issued, ..
                } = command.body
                && self
                    .restorable_source(&p)
                    .is_some_and(|s| s.owner_rev <= issued)
                && let Some(owner_rev) =
                    self.mint(key.controller.account_id, source.session.id, now)
            {
                let mut adopt = self.command(
                    key,
                    b"restore-source",
                    CommandBody::Adopt {
                        session: source.session.id,
                        item: self.restorable_source(&p).unwrap().item,
                        owner_rev,
                    },
                );
                adopt.intent = None;
                self.devices.get_mut(&source.key).unwrap().tie_adopt =
                    Some(adopt.clone());
                self.send_to(source.key, ServerFrame::Command(adopt), now);
            }
            // Only a fallback that paused this same source needs a Play. A new
            // independent local selection never inherits the old move's inputs.
            if p.convergence
                .as_ref()
                .is_some_and(|c| c.fallback && c.source_playing)
                && self.current_source(&p).is_some()
            {
                let mut resume = self.command(
                    key,
                    b"resume-source",
                    CommandBody::Control {
                        session: source.session.id,
                        action: Action::Play,
                    },
                );
                resume.intent = None;
                self.send_to(source.key, ServerFrame::Command(resume), now);
            }
        }
        if !matches!(outcome, IntentOutcome::Done)
            && matches!(
                p.stage,
                Stage::ExitingChannel { .. }
                    | Stage::LoadingChannel { .. }
                    | Stage::CancellingChannel { .. }
                    | Stage::RestoringChannel { .. }
            )
            && (now.us >= p.deadline || (p.failure.is_some() && !completed))
        {
            // Expiry or definite recovery failure/revocation is terminal.
            // Retire the outstanding acquisition on its actual executor;
            // successful restoration must keep its restored native playback.
            self.cancel_channel_acquisition(key, &p, now);
            if now.us >= p.deadline {
                outcome = Self::restoration_failed(
                    outcome,
                    "The original device could not be restored before the playback request timed out.",
                );
            }
        }
        self.remember(key, outcome.clone());
        self.status(key, outcome.into(), now);
    }
    fn restoration_failed(
        original: IntentOutcome,
        detail: &str,
    ) -> IntentOutcome {
        let cause = match original {
            IntentOutcome::Failed {
                reason: FailedReason::LoadFailed { detail },
            } => detail.as_str().to_owned(),
            IntentOutcome::Failed {
                reason: FailedReason::Timeout,
            } => "Playback request timed out.".to_owned(),
            IntentOutcome::Failed {
                reason: FailedReason::Superseded,
            } => "Playback request was cancelled.".to_owned(),
            _ => "Playback could not move.".to_owned(),
        };
        IntentOutcome::Failed {
            reason: FailedReason::LoadFailed {
                detail: Text::new(format!(
                    "{} Could not resume on the original device: {}",
                    cause.chars().take(100).collect::<String>(),
                    detail.chars().take(100).collect::<String>()
                ))
                .unwrap(),
            },
        }
    }
    fn restore_channel(&mut self, key: IntentKey, now: Now) {
        let p = self.pending[&key].clone();
        let source = p.source.as_ref().unwrap();
        let Some(device) =
            self.devices.get(&source.key).filter(|d| d.link.is_some())
        else {
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::DeviceOffline,
                },
                now,
            );
            return;
        };
        if device.state.session.as_ref().is_some_and(|s| {
            s.id != source.session.id || s.channel != source.session.channel
        }) {
            // A newer independent local selection wins over this failed Move.
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::LoadFailed {
                        detail: Text::new(
                            "Playback on the original device changed.",
                        )
                        .unwrap(),
                    },
                },
                now,
            );
            return;
        }
        let Some(owner_rev) =
            self.mint(key.controller.account_id, source.session.id, now)
        else {
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::Timeout,
                },
                now,
            );
            return;
        };
        let command = self.command(
            key,
            b"restore-channel",
            CommandBody::LoadChannel {
                track_intent: source.session.track_intent.clone(),
                session: source.session.id,
                owner_rev,
                channel: source.session.channel.clone().unwrap(),
                start: if source.session.rendering == Rendering::Paused {
                    Start::Paused
                } else {
                    Start::Playing
                },
            },
        );
        self.pending.get_mut(&key).unwrap().stage = Stage::RestoringChannel {
            command: command.clone(),
            ready: false,
        };
        self.send_to(source.key, ServerFrame::Command(command), now);
    }
    fn result(
        &mut self,
        from: DeviceKey,
        command: Uuid,
        result: CommandResult,
        now: Now,
    ) {
        let matched = self.pending.iter().find_map(|(key, p)| {
            let current = match &p.stage {
                Stage::Executing { command }
                | Stage::Preparing { command, .. }
                | Stage::Following { command, .. }
                | Stage::Promoting { command }
                | Stage::PausingSource { command, .. }
                | Stage::PausingTarget { command }
                | Stage::Seeking { command }
                | Stage::Resuming { command }
                | Stage::ExitingChannel { command }
                | Stage::LoadingChannel { command, .. }
                | Stage::CancellingChannel { command }
                | Stage::RestoringChannel { command, .. } => command,
                _ => return None,
            };
            let executor = if matches!(
                p.stage,
                Stage::PausingSource { .. }
                    | Stage::ExitingChannel { .. }
                    | Stage::RestoringChannel { .. }
            ) {
                p.source.as_ref().map(|s| s.key).unwrap_or(p.target)
            } else {
                p.target
            };
            (executor == from && current.id == command).then_some(*key)
        });
        let Some(key) = matched else {
            return;
        };
        let pending = &self.pending[&key];
        if Self::ordinary_move(pending) && self.move_source_replaced(pending) {
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::Superseded,
                },
                now,
            );
            return;
        }
        if let CommandResult::Err { detail } = result {
            if self.pending[&key].failure.is_some()
                || matches!(
                    self.pending[&key].stage,
                    Stage::ExitingChannel { .. }
                )
            {
                // A rejected/unknown source Exit is not positive release
                // evidence. Likewise an unconfirmed destination cleanup must
                // never authorize a concurrent source Resume.
                let p = self.pending.remove(&key).unwrap();
                self.cancel_channel_acquisition(key, &p, now);
                let original =
                    p.failure.unwrap_or_else(|| IntentOutcome::Failed {
                        reason: FailedReason::LoadFailed {
                            detail: detail.clone(),
                        },
                    });
                let outcome =
                    Self::restoration_failed(original, detail.as_str());
                self.remember(key, outcome.clone());
                self.status(key, outcome.into(), now);
                return;
            }
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::LoadFailed { detail },
                },
                now,
            );
            return;
        }
        let p = self.pending[&key].clone();
        match p.stage.clone() {
            Stage::Preparing { .. } => {
                if let Stage::Preparing { ready, .. } =
                    &mut self.pending.get_mut(&key).unwrap().stage
                {
                    *ready = true;
                }
            }
            Stage::Following {
                leader,
                observed: true,
                ..
            } => {
                if self
                    .current_source(&p)
                    .is_some_and(|s| Self::same_timeline(&s, &leader))
                    && self.aligned(&p, &leader, now)
                {
                    let Some(owner_rev) =
                        self.mint(key.controller.account_id, leader.id, now)
                    else {
                        self.overflow_controller(key, now);
                        return;
                    };
                    let command = self.command(
                        key,
                        b"promote",
                        CommandBody::Adopt {
                            session: leader.id,
                            item: leader.item,
                            owner_rev,
                        },
                    );
                    // Only the actual promoted Leader report completes the Move.
                    self.pending.get_mut(&key).unwrap().stage =
                        Stage::Promoting {
                            command: command.clone(),
                        };
                    self.send_to(p.target, ServerFrame::Command(command), now);
                }
            }
            Stage::Executing { .. }
                if !matches!(
                    p.intent,
                    Intent::Play {
                        mode: Mode::Now,
                        ..
                    }
                ) =>
            {
                self.finish(key, IntentOutcome::Done, now)
            }
            Stage::PausingSource { .. } => {
                if self
                    .current_source(&p)
                    .is_some_and(|s| s.rendering == Rendering::Paused)
                {
                    self.fallback_target(
                        key,
                        &p,
                        b"pause-target",
                        Action::Pause,
                        now,
                    );
                }
            }
            Stage::PausingTarget { .. } => {
                if let Some(source) = self
                    .current_source(&p)
                    .filter(|s| s.rendering == Rendering::Paused)
                {
                    self.fallback_target(
                        key,
                        &p,
                        b"seek-target",
                        Action::Seek {
                            item: source.item.id,
                            us: source.timeline.position_us,
                        },
                        now,
                    );
                }
            }
            Stage::Seeking { .. } => {
                if p.convergence.as_ref().is_some_and(|c| c.source_playing) {
                    self.fallback_target(
                        key,
                        &p,
                        b"play-target",
                        Action::Play,
                        now,
                    );
                } else {
                    self.promote(key, &p, now);
                }
            }
            Stage::Resuming { .. } => self.promote(key, &p, now),
            Stage::ExitingChannel { .. } if p.failure.is_some() => {
                self.restore_channel(key, now)
            }
            Stage::ExitingChannel { .. } => {
                self.load_channel(key, &p, p.target, now)
            }
            Stage::CancellingChannel { .. } => self.restore_channel(key, now),
            Stage::RestoringChannel { .. } | Stage::LoadingChannel { .. } => {
                // Keep the phase receipt distinct from a final Move receipt.
                // Its matching native report is still required below.
                match &mut self.pending.get_mut(&key).unwrap().stage {
                    Stage::RestoringChannel { ready, .. }
                    | Stage::LoadingChannel { ready, .. } => *ready = true,
                    _ => unreachable!(),
                }
            }
            _ => {}
        }
    }
    fn same_timeline(a: &Session, b: &Session) -> bool {
        a.id == b.id
            && a.item == b.item
            && a.owner_rev == b.owner_rev
            && a.role == b.role
            && a.rendering == b.rendering
            && a.timeline == b.timeline
    }
    fn ordinary_move(p: &Pending) -> bool {
        matches!(p.intent, Intent::Move { .. })
            && p.source
                .as_ref()
                .is_some_and(|s| s.session.channel.is_none())
    }
    fn restorable_source(&self, p: &Pending) -> Option<Session> {
        let source = p.source.as_ref()?;
        self.devices
            .get(&source.key)
            .filter(|d| d.link.is_some())?
            .state
            .session
            .as_ref()
            .filter(|s| {
                s.id == source.session.id
                    && s.role == Role::Leader
                    && s.timeline.clock_id == self.boot_id
            })
            .cloned()
    }
    fn current_source(&self, p: &Pending) -> Option<Session> {
        let source = p.source.as_ref()?;
        self.devices
            .get(&source.key)
            .filter(|d| d.link.is_some())?
            .state
            .session
            .as_ref()
            .filter(|s| {
                s.id == source.session.id
                    && s.item == source.session.item
                    && s.role == Role::Leader
                    && s.timeline.clock_id == self.boot_id
            })
            .cloned()
    }
    fn aligned(&self, p: &Pending, leader: &Session, now: Now) -> bool {
        self.devices
            .get(&p.target)
            .filter(|d| d.link.is_some())
            .and_then(|d| d.state.session.as_ref())
            .is_some_and(|s| {
                s.id == leader.id
                    && s.item == leader.item
                    && s.role == Role::Follower
                    && s.owner_rev == leader.owner_rev
                    && s.timeline.clock_id == self.boot_id
                    && matches!(
                        s.rendering,
                        Rendering::Playing | Rendering::Paused
                    )
                    && s.rendering == leader.rendering
                    && s.timeline.rate_ppm == leader.timeline.rate_ppm
                    // The follower proves (or, after its window, bounds) alignment
                    // against fresh native samples; this only rejects a stale report.
                    && s.timeline
                        .position_at(now.us)
                        .abs_diff(leader.timeline.position_at(now.us))
                        <= crate::follow::MAX_ALIGNMENT_US
            })
    }
    fn follow(
        &mut self,
        key: IntentKey,
        p: &Pending,
        previous: Uuid,
        now: Now,
    ) {
        let Some(leader) = self.current_source(p) else {
            return;
        };

        // Existing command identity chains distinguish concurrent Follow completions.
        // It is not an exposed ordering counter or preparation token.
        let mut command = self.command(
            key,
            previous.as_bytes(),
            CommandBody::Follow {
                session: leader.id,
                item: leader.item.clone(),
                timeline: leader.timeline,
            },
        );
        command.intent = None;
        self.pending.get_mut(&key).unwrap().stage = Stage::Following {
            command: command.clone(),
            leader,
            observed: false,
        };
        self.send_to(p.target, ServerFrame::Command(command), now);
    }
    fn promote(&mut self, key: IntentKey, p: &Pending, now: Now) {
        let source = p.source.as_ref().unwrap();
        let Some(owner_rev) =
            self.mint(key.controller.account_id, source.session.id, now)
        else {
            self.overflow_controller(key, now);
            return;
        };
        let command = self.command(
            key,
            b"promote",
            CommandBody::Adopt {
                session: source.session.id,
                item: source.session.item.clone(),
                owner_rev,
            },
        );
        self.pending.get_mut(&key).unwrap().stage = Stage::Promoting {
            command: command.clone(),
        };
        self.send_to(p.target, ServerFrame::Command(command), now);
    }
    fn fallback_target(
        &mut self,
        key: IntentKey,
        p: &Pending,
        label: &[u8],
        action: Action,
        now: Now,
    ) {
        let mut command = self.command(
            key,
            label,
            CommandBody::Control {
                session: p.source.as_ref().unwrap().session.id,
                action: action.clone(),
            },
        );
        command.intent = None;
        self.pending.get_mut(&key).unwrap().stage = match action {
            Action::Pause => Stage::PausingTarget {
                command: command.clone(),
            },
            Action::Seek { .. } => Stage::Seeking {
                command: command.clone(),
            },
            _ => Stage::Resuming {
                command: command.clone(),
            },
        };
        self.send_to(p.target, ServerFrame::Command(command), now);
    }
    fn load_channel(
        &mut self,
        key: IntentKey,
        p: &Pending,
        target: DeviceKey,
        now: Now,
    ) {
        let source = p.source.as_ref().unwrap();
        let Some(owner_rev) =
            self.mint(key.controller.account_id, source.session.id, now)
        else {
            self.overflow_controller(key, now);
            return;
        };
        let command = self.command(
            key,
            b"load-channel",
            CommandBody::LoadChannel {
                track_intent: source.session.track_intent.clone(),
                session: source.session.id,
                owner_rev,
                channel: source.session.channel.clone().unwrap(),
                start: if source.session.rendering == Rendering::Paused {
                    Start::Paused
                } else {
                    Start::Playing
                },
            },
        );
        self.pending.get_mut(&key).unwrap().stage = Stage::LoadingChannel {
            command: command.clone(),
            ready: false,
        };
        self.send_to(target, ServerFrame::Command(command), now);
    }
    fn converge(&mut self, key: IntentKey, now: Now) -> bool {
        let p = &self.pending[&key];
        if self.move_source_replaced(p) {
            return false;
        }
        let source_playing = self
            .current_source(p)
            .is_some_and(|s| s.rendering != Rendering::Paused);
        if !matches!(p.stage, Stage::Preparing { .. } | Stage::Following { .. })
        {
            return false;
        }
        let Some(source) = p.source.clone() else {
            return false;
        };
        let target = self.devices.get(&p.target);
        let rendered =
            target.and_then(|d| d.state.session.as_ref()).filter(|s| {
                s.id == source.session.id
                    && s.item == source.session.item
                    && s.role == Role::Follower
            });
        let prepared = rendered.is_some_and(|s| {
            matches!(s.rendering, Rendering::Paused | Rendering::Playing)
        });
        let buffering = rendered.is_some_and(|s| {
            matches!(s.rendering, Rendering::Buffering | Rendering::Loading)
        });
        let rtt = target.map_or(0, |d| d.rtt_us);
        let p = self.pending.get_mut(&key).unwrap();
        if p.convergence.is_none() && prepared {
            p.convergence = Some(Convergence {
                ready_at: now.us,
                sampled_at: now.us,
                rebuffer_us: 0,
                buffering: false,
                source_playing: source.session.rendering != Rendering::Paused,
                fallback: false,
            });
        }
        let Some(c) = p.convergence.as_mut() else {
            return false;
        };
        if c.buffering {
            c.rebuffer_us = c
                .rebuffer_us
                .saturating_add(now.us.saturating_sub(c.sampled_at));
        }
        c.sampled_at = now.us;
        c.buffering = buffering;
        let budget = (4 * SECOND)
            .saturating_add(4 * rtt)
            .saturating_add(c.rebuffer_us)
            .clamp(4 * SECOND, 10 * SECOND);
        if now.us.saturating_sub(c.ready_at) < budget {
            return false;
        }
        c.fallback = true;
        c.source_playing = source_playing;
        let source = p.source.clone().unwrap();
        let mut command = self.command(
            key,
            b"pause-source",
            CommandBody::Control {
                session: source.session.id,
                action: Action::Pause,
            },
        );
        command.intent = None;
        self.pending.get_mut(&key).unwrap().stage = Stage::PausingSource {
            command: command.clone(),
            until: now.us.saturating_add(1_500_000),
        };
        self.send_to(source.key, ServerFrame::Command(command), now);
        true
    }
    fn expire(&mut self, now: Now) {
        let links: Vec<_> = self
            .devices
            .values()
            .filter_map(|d| d.link.filter(|_| now.us >= d.ping_deadline()))
            .collect();
        for link in links {
            self.close(link, ErrorCode::PingTimeout, now);
        }
        // Publish exactly once when Reconnecting becomes Offline, even with no incoming frames.
        let mut changed = false;
        for d in self.devices.values_mut() {
            if d.lost_at
                .is_some_and(|t| now.us >= t.saturating_add(10 * SECOND))
            {
                d.lost_at = None;
                changed = true;
            }
        }
        if changed {
            self.changed();
        }
        let expired_devices: Vec<_> = self
            .devices
            .iter()
            .filter_map(|(key, d)| {
                (d.link.is_none()
                    && now.unix_ms.saturating_sub(d.last_seen_unix_ms)
                        >= 30 * 24 * 60 * 60 * 1000
                    && !self.referenced_device(*key))
                .then_some(*key)
            })
            .collect();
        for key in expired_devices {
            self.devices.remove(&key);
            self.changed();
        }
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(k, p)| (now.us >= p.deadline).then_some(*k))
            .collect();
        for key in expired {
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::Timeout,
                },
                now,
            );
        }
    }
    fn progress(&mut self, now: Now) {
        let keys: Vec<_> = self.pending.keys().copied().collect();
        for key in keys {
            let Some(p) = self.pending.get(&key).cloned() else {
                continue;
            };
            if p.failure.is_none()
                && let Some(outcome) = self.controller_outcome(key)
            {
                self.finish(key, outcome, now);
                continue;
            }
            if Self::ordinary_move(&p) && self.move_source_replaced(&p) {
                self.finish(
                    key,
                    IntentOutcome::Failed {
                        reason: FailedReason::Superseded,
                    },
                    now,
                );
                continue;
            }
            if self.converge(key, now) {
                continue;
            }
            match p.stage.clone() {
                Stage::Waiting => self.begin(key, p, now),
                Stage::Confirming { .. } => {}
                Stage::Preparing { command, ready } => {
                    if self.move_source_replaced(&p) {
                        self.finish(
                            key,
                            IntentOutcome::Failed {
                                reason: FailedReason::Superseded,
                            },
                            now,
                        );
                    } else if ready
                        && self
                            .devices
                            .get(&p.target)
                            .and_then(|d| d.state.session.as_ref())
                            .is_some_and(|s| {
                                s.id == p.source.as_ref().unwrap().session.id
                                    && s.item
                                        == p.source
                                            .as_ref()
                                            .unwrap()
                                            .session
                                            .item
                                    && s.role == Role::Follower
                                    && s.rendering == Rendering::Paused
                            })
                    {
                        self.follow(key, &p, command.id, now);
                    } else if !ready {
                        self.send_to(
                            p.target,
                            ServerFrame::Command(command),
                            now,
                        );
                    }
                }
                Stage::Following {
                    command, leader, ..
                } => {
                    if self.move_source_replaced(&p) {
                        self.finish(
                            key,
                            IntentOutcome::Failed {
                                reason: FailedReason::Superseded,
                            },
                            now,
                        );
                    } else if let Some(current) = self.current_source(&p) {
                        if !Self::same_timeline(&leader, &current) {
                            self.follow(key, &p, command.id, now);
                        } else {
                            self.send_to(
                                p.target,
                                ServerFrame::Command(command),
                                now,
                            );
                        }
                    }
                }
                Stage::Promoting { command } => {
                    if let CommandBody::Adopt {
                        session,
                        owner_rev,
                        item,
                    } = &command.body
                    {
                        if self
                            .devices
                            .get(&p.target)
                            .filter(|d| d.link.is_some())
                            .and_then(|d| d.state.session.as_ref())
                            .is_some_and(|s| {
                                s.id == *session
                                    && s.item == *item
                                    && s.owner_rev >= *owner_rev
                                    && s.role == Role::Leader
                                    && matches!(
                                        s.rendering,
                                        Rendering::Playing | Rendering::Paused
                                    )
                            })
                        {
                            self.finish(key, IntentOutcome::Done, now);
                        } else {
                            self.send_to(
                                p.target,
                                ServerFrame::Command(command),
                                now,
                            );
                        }
                    }
                }
                Stage::Executing { command } => {
                    if let Some(outcome) = self
                        .devices
                        .get(&p.target)
                        .and_then(|d| {
                            d.state
                                .last_intents
                                .iter()
                                .find(|h| h.intent == key)
                        })
                        .map(|h| h.outcome.clone())
                    {
                        self.finish(key, outcome, now);
                        continue;
                    }
                    if let CommandBody::Load {
                        session,
                        owner_rev,
                        ref item,
                        ..
                    } = command.body
                    {
                        let report = self
                            .devices
                            .get(&p.target)
                            .filter(|d| d.link.is_some())
                            .and_then(|d| d.state.session.as_ref());
                        if report.is_some_and(|s| {
                            s.id == session
                                && s.owner_rev == owner_rev
                                && s.item == *item
                                && s.role == Role::Leader
                                && matches!(
                                    s.rendering,
                                    Rendering::Playing | Rendering::Paused
                                )
                        }) {
                            self.finish(key, IntentOutcome::Done, now);
                            continue;
                        }
                    }
                    self.send_to(p.target, ServerFrame::Command(command), now);
                }
                Stage::PausingSource { command, until } => {
                    if self
                        .current_source(&p)
                        .is_some_and(|s| s.rendering == Rendering::Paused)
                    {
                        self.fallback_target(
                            key,
                            &p,
                            b"pause-target",
                            Action::Pause,
                            now,
                        );
                    } else if now.us >= until {
                        self.finish(
                            key,
                            IntentOutcome::Failed {
                                reason: FailedReason::Timeout,
                            },
                            now,
                        );
                    } else {
                        self.send_to(
                            p.source.as_ref().unwrap().key,
                            ServerFrame::Command(command),
                            now,
                        );
                    }
                }
                Stage::ExitingChannel { command } => self.send_to(
                    p.source.as_ref().unwrap().key,
                    ServerFrame::Command(command),
                    now,
                ),
                Stage::CancellingChannel { command } => {
                    self.send_to(p.target, ServerFrame::Command(command), now)
                }
                Stage::RestoringChannel { command, ready } => {
                    let source = p.source.as_ref().unwrap();
                    let complete = if let CommandBody::LoadChannel {
                        session,
                        owner_rev,
                        channel,
                        start,
                        ..
                    } = &command.body
                    {
                        self.devices
                            .get(&source.key)
                            .filter(|d| d.link.is_some())
                            .and_then(|d| d.state.session.as_ref())
                            .is_some_and(|s| {
                                s.id == *session
                                    && s.owner_rev == *owner_rev
                                    && s.channel.as_ref() == Some(channel)
                                    && s.role == Role::Leader
                                    && if *start == Start::Paused {
                                        s.rendering == Rendering::Paused
                                    } else {
                                        s.rendering == Rendering::Playing
                                    }
                            })
                    } else {
                        false
                    };
                    if ready && complete {
                        self.finish(key, IntentOutcome::Done, now);
                    } else {
                        self.send_to(
                            source.key,
                            ServerFrame::Command(command),
                            now,
                        );
                    }
                }
                Stage::LoadingChannel { command, ready } => {
                    let complete = if let CommandBody::LoadChannel {
                        session,
                        owner_rev,
                        channel,
                        start,
                        ..
                    } = &command.body
                    {
                        self.devices
                            .get(&p.target)
                            .filter(|d| d.link.is_some())
                            .and_then(|d| d.state.session.as_ref())
                            .is_some_and(|s| {
                                s.id == *session
                                    && s.owner_rev == *owner_rev
                                    && s.channel.as_ref() == Some(channel)
                                    && s.role == Role::Leader
                                    && (if *start == Start::Paused {
                                        s.rendering == Rendering::Paused
                                    } else {
                                        s.rendering == Rendering::Playing
                                    })
                            })
                    } else {
                        false
                    };
                    if ready && complete {
                        self.finish(key, IntentOutcome::Done, now);
                    } else {
                        self.send_to(
                            p.target,
                            ServerFrame::Command(command),
                            now,
                        );
                    }
                }
                Stage::PausingTarget { command }
                | Stage::Seeking { command }
                | Stage::Resuming { command } => {
                    if self.move_source_replaced(&p) {
                        self.finish(
                            key,
                            IntentOutcome::Failed {
                                reason: FailedReason::Superseded,
                            },
                            now,
                        );
                    } else {
                        self.send_to(
                            p.target,
                            ServerFrame::Command(command),
                            now,
                        );
                    }
                }
            }
        }
    }
    fn move_source_replaced(&self, p: &Pending) -> bool {
        p.source.as_ref().is_some_and(|source| {
            self.devices.get(&source.key).is_some_and(|d| {
                d.link.is_some()
                    && d.state.session.as_ref().is_none_or(|s| {
                        s.id != source.session.id
                            || s.item != source.session.item
                            || s.role != Role::Leader
                    })
            })
        })
    }
    fn begin(&mut self, key: IntentKey, mut p: Pending, now: Now) {
        if let Intent::Move { session, .. } = &p.intent
            && self.pending.iter().any(|(other, pending)|
                other.controller.account_id == key.controller.account_id
                    && matches!(pending.intent, Intent::Control { session: id, .. } if id == *session)) {
            // A newly requested Move may follow a human control, never cross its
            // still-in-flight native action or acknowledgement.
            return;
        }
        if let Intent::Control { session, action } = &p.intent {
            let session = *session;
            // Source recovery may already have executed while its report is
            // delayed. Neither the old owner nor a new owner is assumed here.
            let restoring = self.devices.iter().any(|(device, state)|
                device.account_id == key.controller.account_id
                    && state.tie_adopt.as_ref().is_some_and(|command|
                        matches!(command.body, CommandBody::Adopt { session: id, .. } if id == session)));
            let settling_move = self.pending.iter().any(|(other, pending)|
                other.controller.account_id == key.controller.account_id
                    && pending.failure.is_some()
                    && matches!(pending.intent, Intent::Move { session: id, .. } if id == session));
            if restoring || settling_move {
                return;
            }
            let Some(source) =
                self.renderer(key.controller.account_id, session)
            else {
                self.finish(
                    key,
                    IntentOutcome::Failed {
                        reason: FailedReason::SessionGone,
                    },
                    now,
                );
                return;
            };
            if matches!(action, Action::Seek { item, .. } | Action::Next { from_item: item }
                if source.session.item.id != *item)
            {
                self.finish(
                    key,
                    IntentOutcome::Failed {
                        reason: FailedReason::ItemMismatch,
                    },
                    now,
                );
                return;
            }
            p.target = source.key;
            p.source = Some(source);
            let retained = self.pending.get_mut(&key).unwrap();
            retained.target = p.target;
            retained.source = p.source.clone();
        }
        let Some(d) = self.devices.get(&p.target) else {
            self.finish(
                key,
                IntentOutcome::Failed {
                    reason: FailedReason::DeviceOffline,
                },
                now,
            );
            return;
        };
        match d.presence(now) {
            Presence::Reconnecting => return,
            Presence::Offline => {
                self.finish(
                    key,
                    IntentOutcome::Failed {
                        reason: FailedReason::DeviceOffline,
                    },
                    now,
                );
                return;
            }
            Presence::Online => {}
        }
        let item = match &p.intent {
            Intent::Play { item, .. } => Some(item.clone()),
            Intent::Move { .. } => {
                p.source.as_ref().map(|s| s.session.item.clone())
            }
            _ => None,
        };
        if let Some(item) = item {
            let reason = if !d.state.accepts_remote_start {
                Some(FailedReason::NotAccepting)
            } else if !d.caps.supports(item.kind) {
                Some(FailedReason::NotCapable)
            } else {
                None
            };
            if let Some(reason) = reason {
                self.finish(key, IntentOutcome::Failed { reason }, now);
                return;
            }
            let replace = match p.intent {
                Intent::Play { replace, .. } | Intent::Move { replace, .. } => {
                    replace
                }
                _ => true,
            };
            if let Some(s) = &d.state.session
                && !(s.role == Role::Follower
                    && p.source.as_ref().is_some_and(|source| {
                        source.session.id == s.id
                            && source.session.item == s.item
                    }))
                && !replace
                && !matches!(
                    p.intent,
                    Intent::Play {
                        mode: Mode::Next,
                        ..
                    }
                )
                && !p
                    .source
                    .as_ref()
                    .is_some_and(|source| source.key == p.target)
            {
                let replacing = s.id;
                self.pending.get_mut(&key).unwrap().stage =
                    Stage::Confirming { replacing };
                self.status(key, Status::Confirm { replacing }, now);
                return;
            }
        }
        if matches!(
            p.intent,
            Intent::Play {
                mode: Mode::Now,
                ..
            } | Intent::Move { .. }
        ) {
            let competing: Vec<_> = self
                .pending
                .iter()
                .filter_map(|(k, other)| {
                    (*k != key
                        && other.target == p.target
                        && matches!(
                            other.intent,
                            Intent::Play {
                                mode: Mode::Now,
                                ..
                            } | Intent::Move { .. }
                        ))
                    .then_some(*k)
                })
                .collect();
            for older in competing {
                self.finish(
                    older,
                    IntentOutcome::Failed {
                        reason: FailedReason::Superseded,
                    },
                    now,
                );
            }
        }
        let body = match p.intent.clone() {
            Intent::Party { .. } => {
                unreachable!("party intents are never device commands")
            }
            Intent::Play {
                item,
                from,
                mode: Mode::Now,
                ..
            } => {
                let session = play_session(key);
                let Some(owner_rev) =
                    self.mint(key.controller.account_id, session, now)
                else {
                    self.overflow_controller(key, now);
                    return;
                };
                CommandBody::Load {
                    track_intent: None,
                    session,
                    owner_rev,
                    item,
                    from,
                    start: Start::Playing,
                    queue: Limited::default(),
                    role: Role::Leader,
                    leader: None,
                    timeline: None,
                }
            }
            Intent::Play {
                item,
                mode: Mode::Next,
                ..
            } => {
                let Some(s) = self.devices[&p.target].state.session.as_ref()
                else {
                    self.finish(
                        key,
                        IntentOutcome::Failed {
                            reason: FailedReason::SessionGone,
                        },
                        now,
                    );
                    return;
                };
                CommandBody::QueueNext {
                    session: s.id,
                    item,
                }
            }
            Intent::Control { session, action } => {
                CommandBody::Control { session, action }
            }
            Intent::Volume { ppm, .. } => CommandBody::Volume { ppm },
            Intent::Move { .. } => {
                let source = p.source.as_ref().unwrap();
                if source.key == p.target {
                    self.finish(key, IntentOutcome::Done, now);
                    return;
                }
                self.prepare_move(key, p, now);
                return;
            }
        };
        let command = self.command(key, b"execute", body);
        self.pending.get_mut(&key).unwrap().stage = Stage::Executing {
            command: command.clone(),
        };
        self.send_to(p.target, ServerFrame::Command(command), now);
    }
    fn overflow_controller(&mut self, key: IntentKey, now: Now) {
        self.finish(
            key,
            IntentOutcome::Failed {
                reason: FailedReason::Superseded,
            },
            now,
        );
        if let Some(link) = self.devices[&key.controller].link {
            self.close(link, ErrorCode::Overflow, now);
        }
    }
    fn prepare_move(&mut self, key: IntentKey, p: Pending, now: Now) {
        let Some(source) = self.current_source(&p) else {
            return;
        };
        if let Some(channel) = source.channel.clone() {
            let command = self.command(
                key,
                b"exit-channel",
                CommandBody::ExitChannel {
                    session: source.id,
                    channel,
                },
            );
            self.pending.get_mut(&key).unwrap().stage = Stage::ExitingChannel {
                command: command.clone(),
            };
            self.send_to(
                p.source.as_ref().unwrap().key,
                ServerFrame::Command(command),
                now,
            );
            return;
        }
        let mut command = self.command(
            key,
            b"prepare",
            CommandBody::Load {
                track_intent: source.track_intent.clone(),
                session: source.id,
                owner_rev: source.owner_rev,
                item: source.item.clone(),
                from: From::At {
                    us: source.timeline.position_at(now.us),
                },
                start: Start::Prepare,
                queue: source.queue.clone(),
                role: Role::Follower,
                leader: Some(p.source.as_ref().unwrap().key),
                timeline: Some(source.timeline),
            },
        );
        command.intent = None;
        self.pending.get_mut(&key).unwrap().stage = Stage::Preparing {
            command: command.clone(),
            ready: false,
        };
        self.send_to(p.target, ServerFrame::Command(command), now);
    }
    fn reconcile(&mut self, account: Uuid, now: Now) {
        let renderers: Vec<_> = self
            .devices
            .iter()
            .filter(|(k, d)| k.account_id == account && d.link.is_some())
            .filter_map(|(k, d)| {
                d.state
                    .session
                    .as_ref()
                    .filter(|s| {
                        s.role == Role::Leader
                            && matches!(
                                s.rendering,
                                Rendering::Playing | Rendering::Paused
                            )
                    })
                    .map(|s| (*k, s.clone()))
            })
            .collect();
        // Approved P9 equal-revision rule. A pending correction is retained until
        // its renderer report, a changed natural key, or the existing link loss bound.
        let keys: Vec<_> = self
            .devices
            .keys()
            .filter(|key| key.account_id == account)
            .copied()
            .collect();
        for key in keys {
            // A queue continuation keeps the natural owner while replacing its
            // item. Carry an already-issued restoration fence onto that current
            // item; an obsolete-item Adopt would otherwise be a permanent no-op.
            if let Some(mut command) = self.devices[&key].tie_adopt.clone()
                && let CommandBody::Adopt {
                    session,
                    owner_rev,
                    item,
                } = &mut command.body
                && let Some(current) = self.devices[&key].state.session.as_ref()
                && current.id == *session
                && current.item != *item
                && current.owner_rev < *owner_rev
            {
                command.id =
                    Uuid::new_v5(&command.id, current.item.id.as_bytes());
                *item = current.item.clone();
                self.devices.get_mut(&key).unwrap().tie_adopt = Some(command);
            }
            let valid = self.devices[&key].tie_adopt.as_ref().is_none_or(|command| {
                if let CommandBody::Adopt { session, owner_rev, .. } = &command.body {
                    self.devices[&key].link.is_some()
                        // Loading/temporary absence during same-owner EOF is
                        // not positive evidence that restoration was applied.
                        && self.devices[&key].state.session.as_ref().is_none_or(|s|
                            s.id == *session && s.owner_rev < *owner_rev)
                        && !renderers.iter().any(|(_, s)| s.id == *session && s.owner_rev >= *owner_rev)
                } else { false }
            });
            if !valid {
                self.devices.get_mut(&key).unwrap().tie_adopt = None;
            }
        }
        let mut sessions: Vec<_> =
            renderers.iter().map(|(_, session)| session.id).collect();
        sessions.sort_unstable();
        sessions.dedup();
        for session in sessions {
            let highest = renderers
                .iter()
                .filter(|(_, s)| s.id == session)
                .map(|(_, s)| s.owner_rev)
                .max()
                .unwrap();
            let candidates: Vec<_> = renderers
                .iter()
                .filter(|(_, s)| s.id == session && s.owner_rev == highest)
                .collect();
            let pending = self.devices.iter().filter(|(key, _)| key.account_id == account).any(|(_, device)| device.tie_adopt.as_ref().is_some_and(|command| matches!(command.body, CommandBody::Adopt { session: s, .. } if s == session)));
            if candidates.len() > 1 && !pending {
                let (winner, report) =
                    candidates.into_iter().min_by_key(|(key, _)| *key).unwrap();
                if let Some(owner_rev) = self.mint(account, session, now) {
                    let id = Uuid::new_v5(
                        &self.boot_id,
                        &[
                            b"tie-adopt".as_slice(),
                            winner.account_id.as_bytes(),
                            winner.client_device_id.as_bytes(),
                            session.0.as_bytes(),
                            &owner_rev.get().to_be_bytes(),
                        ]
                        .concat(),
                    );
                    let command = Command {
                        id,
                        intent: None,
                        body: CommandBody::Adopt {
                            session,
                            owner_rev,
                            item: report.item.clone(),
                        },
                    };
                    self.devices.get_mut(winner).unwrap().tie_adopt =
                        Some(command);
                }
            }
        }
        let adopts: Vec<_> = self
            .devices
            .iter()
            .filter(|(key, _)| key.account_id == account)
            .filter_map(|(key, device)| {
                device.tie_adopt.clone().map(|command| (*key, command))
            })
            .collect();
        for (key, command) in adopts {
            self.send_to(key, ServerFrame::Command(command), now);
        }
        for (key, session) in &renderers {
            // Only an actual higher-revision renderer triggers Release; floors and absence do not.
            if let Some(rev) = renderers
                .iter()
                .filter(|(_, s)| {
                    s.id == session.id && s.owner_rev > session.owner_rev
                })
                .map(|(_, s)| s.owner_rev)
                .max()
            {
                let id = Uuid::new_v5(
                    &session.id.0,
                    &[
                        key.account_id.as_bytes().as_slice(),
                        key.client_device_id.as_bytes().as_slice(),
                        &rev.get().to_be_bytes(),
                    ]
                    .concat(),
                );
                self.send_to(
                    *key,
                    ServerFrame::Command(Command {
                        id,
                        intent: None,
                        body: CommandBody::Release {
                            session: session.id,
                            below_rev: rev,
                        },
                    }),
                    now,
                );
            }
        }
    }
    fn referenced_device(&self, key: DeviceKey) -> bool {
        self.parties.retains(key)
            || self.pending.iter().any(|(k, p)| {
                k.controller == key
                    || p.target == key
                    || p.source.as_ref().is_some_and(|s| s.key == key)
            })
    }
    fn reclaim_devices(&mut self, now: Now) {
        let dead: Vec<_> = self
            .devices
            .iter()
            .filter_map(|(key, device)| {
                (device.presence(now) == Presence::Offline
                    && !self.referenced_device(*key))
                .then_some(*key)
            })
            .collect();
        if !dead.is_empty() {
            for key in dead {
                self.devices.remove(&key);
            }
            self.changed();
        }
        self.reclaim_floors();
    }
    fn reclaim_floors(&mut self) {
        // Report replacement removes the old session's reference. An offline device cache is
        // reclaimed on device pressure; a later Hello rebuilds its facts under P7.
        let mut reachable = std::collections::BTreeSet::new();
        for (key, device) in &self.devices {
            if let Some(s) = &device.state.session {
                reachable.insert((key.account_id, s.id));
            }
            if let Some(Command {
                body: CommandBody::Adopt { session, .. },
                ..
            }) = &device.tie_adopt
            {
                reachable.insert((key.account_id, *session));
            }
        }
        for (key, pending) in &self.pending {
            if let Some(s) = &pending.source {
                reachable.insert((key.controller.account_id, s.session.id));
            }
            if let Stage::Executing {
                command:
                    Command {
                        body: CommandBody::Load { session, .. },
                        ..
                    },
            } = &pending.stage
            {
                reachable.insert((key.controller.account_id, *session));
            }
        }
        self.floors.retain(|key, _| reachable.contains(key));
    }
    fn publish(&mut self, now: Now) {
        // Called only on a complete-state/presence change or Welcome, never idle Ping/Tick.
        let links: Vec<_> = self
            .devices
            .iter()
            .filter_map(|(k, d)| d.link.map(|l| (*k, l)))
            .collect();
        for (key, link) in links {
            let devices = self
                .devices
                .iter()
                .filter(|(k, _)| k.account_id == key.account_id)
                .map(|(k, d)| {
                    self.roster_device(
                        *k,
                        d,
                        self.devices[&key].controller_version,
                        now,
                    )
                })
                .collect();
            self.effects.push(Effect::Roster {
                link,
                roster: Roster {
                    boot_id: self.boot_id,
                    rev: self.roster_rev,
                    devices,
                },
            });
        }
    }
    /// Stable keys for shell revocation delivery, including cached offline rows.
    pub fn device_keys(&self) -> Vec<DeviceKey> {
        self.devices.keys().copied().collect()
    }
    /// Observable retained-state counts for simulator assertions and shell diagnostics.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.devices.len(),
            self.floors.len(),
            self.pending.len(),
            self.results.len(),
        )
    }
}
