// Shared virtual-client helpers are exercised across separate integration-test binaries.
#![allow(dead_code)]
use ferrex_remote_core::{controller::IntentWait, hub::*, wire::*};
use std::collections::{BTreeMap, VecDeque};
use uuid::Uuid;

pub fn uuid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
pub fn key(n: u128) -> DeviceKey {
    DeviceKey {
        account_id: uuid(100),
        client_device_id: uuid(n),
    }
}
pub fn link(n: u128) -> LinkId {
    LinkId(uuid(1000 + n))
}
pub fn item(n: u128) -> Item {
    Item {
        id: uuid(n),
        kind: Kind::Video,
    }
}
pub fn idle() -> DeviceState {
    DeviceState {
        name: Text::new("simulated player").unwrap(),
        accepts_remote_start: true,
        background: false,
        volume_ppm: 500_000,
        session: None,
        last_intents: Limited::default(),
    }
}
pub fn session(n: u128, rendering: Rendering) -> Session {
    Session {
        control_only: false,
        track_intent: None,
        id: SessionId(uuid(n)),
        owner_rev: OwnerRev::LOCAL,
        item: item(500),
        rendering,
        role: Role::Leader,
        timeline: PlaybackTimeline {
            clock_id: uuid(999),
            anchor_us: 0,
            position_us: 12_000_000,
            rate_ppm: if rendering == Rendering::Playing {
                1_000_000
            } else {
                0
            },
        },
        queue: Limited::default(),
        outputs: Limited::default(),
        members: Limited::default(),
        duration_us: None,
        channel: None,
    }
}
pub fn hello(state: DeviceState) -> Hello {
    Hello {
        protocol: PROTOCOL,
        party_version: Some(ferrex_remote_core::party::PARTY_VERSION),
        run: uuid(10_000),
        roles: Limited::new(vec![LinkRole::Controller, LinkRole::Output])
            .unwrap(),
        platform: Text::new("sim").unwrap(),
        caps: Caps {
            video: true,
            audio: true,
        },
        state,
    }
}
pub fn commands(effects: &[Effect]) -> Vec<(LinkId, Command)> {
    effects
        .iter()
        .filter_map(|e| {
            if let Effect::Send {
                link,
                frame: ServerFrame::Command(c),
            } = e
            {
                Some((*link, c.clone()))
            } else {
                None
            }
        })
        .collect()
}
pub fn statuses(effects: &[Effect]) -> Vec<(LinkId, Uuid, Status)> {
    effects
        .iter()
        .filter_map(|e| {
            if let Effect::Send {
                link,
                frame: ServerFrame::IntentStatus { id, status },
            } = e
            {
                Some((*link, *id, status.clone()))
            } else {
                None
            }
        })
        .collect()
}
#[derive(Clone)]
pub struct Player {
    pub key: DeviceKey,
    pub link: LinkId,
    pub state: DeviceState,
    pub seen: VecDeque<(Uuid, CommandResult)>,
    pub executions: BTreeMap<Uuid, usize>,
    pub fail_next_load: Option<Text>,
    pub pending_load: Option<Command>,
}
impl Player {
    fn cancel_channel_load(&mut self) {
        if self
            .pending_load
            .as_ref()
            .is_some_and(|c| matches!(c.body, CommandBody::LoadChannel { .. }))
        {
            let cancelled = self.pending_load.take().unwrap();
            if self.seen.len() == 64 {
                self.seen.pop_front();
            }
            self.seen.push_back((
                cancelled.id,
                CommandResult::Err {
                    detail: Text::new("Playback was closed on this device.")
                        .unwrap(),
                },
            ));
        }
    }
}
/// A virtual adapter, not evidence for native entry points. Dedupe is deliberately
/// bounded and volatile; no physical exactly-once claim is made after cache eviction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub intent: Intent,
    pub submitted_us: u64,
    pub wait: IntentWait,
}
pub struct Sim {
    pub hub: HubCore,
    pub now: Now,
    pub players: BTreeMap<LinkId, Player>,
    pub traffic: Vec<(LinkId, Command)>,
    pub outcomes: BTreeMap<(LinkId, Uuid), Status>,
    // Test observer, never used to drive client behavior or hub decisions.
    pub consumed: BTreeMap<IntentKey, IntentOutcome>,
    pub consumption_events: Vec<IntentKey>,
    pub active: BTreeMap<DeviceKey, LinkId>,
    pub trace: Vec<Effect>,
    pub outbox: BTreeMap<IntentKey, Outgoing>,
    pub rosters: BTreeMap<LinkId, Roster>,
    pub projection: BTreeMap<LinkId, BTreeMap<Uuid, Status>>,
    pub hold_status: bool,
    pub status_traffic: Vec<(LinkId, Uuid, Status)>,
}
impl Sim {
    pub fn new() -> Self {
        Self {
            hub: HubCore::new(uuid(999)),
            now: Now {
                us: 0,
                unix_ms: 10_000,
            },
            players: BTreeMap::new(),
            traffic: Vec::new(),
            outcomes: BTreeMap::new(),
            consumed: BTreeMap::new(),
            consumption_events: Vec::new(),
            active: BTreeMap::new(),
            trace: Vec::new(),
            outbox: BTreeMap::new(),
            rosters: BTreeMap::new(),
            projection: BTreeMap::new(),
            hold_status: false,
            status_traffic: Vec::new(),
        }
    }
    pub fn is_current(&self, link: LinkId) -> bool {
        self.active.values().any(|current| *current == link)
    }
    pub fn step(&mut self, event: Event) -> Vec<Effect> {
        if let Event::Lost { link } = &event
            && self.is_current(*link)
        {
            self.active.retain(|_, current| current != link);
            if let Some(p) = self.players.get_mut(link) {
                p.pending_load = None;
                if p.state
                    .session
                    .as_ref()
                    .is_some_and(|s| s.role == Role::Follower)
                {
                    p.state.session = None;
                }
            }
            self.traffic.retain(|(l, _)| l != link);
        }
        if let Event::Connect { key, link, .. } = &event {
            self.active.insert(*key, *link);
        }
        let effects = self.hub.step(event, self.now);
        let counts = self.hub.counts();
        assert!(counts.2 <= MAX_PENDING && counts.3 <= MAX_RESULTS);
        let mut receipt_reports = Vec::new();
        // Deliver each link's effects in emission order. A Close never overtakes its
        // preceding terminal; delayed old-link callbacks are rejected at consumption.
        for (index, effect) in effects.iter().enumerate() {
            match effect {
                Effect::CheckParty { .. } => {
                    panic!("unrequested party admission")
                }
                Effect::Close { link } => {
                    assert!(effects[..index].iter().any(|e| matches!(e, Effect::Send { link: l, frame: ServerFrame::Error { .. } } if l == link)), "Error precedes server Close");
                    self.active.retain(|_, current| current != link);
                    if let Some(p) = self.players.get_mut(link) {
                        p.pending_load = None;
                        if p.state
                            .session
                            .as_ref()
                            .is_some_and(|s| s.role == Role::Follower)
                        {
                            p.state.session = None;
                        }
                    }
                    self.traffic.retain(|(l, _)| l != link);
                }
                Effect::Roster { link, roster } => {
                    if let Some(player) = self.players.get(link) {
                        assert!(
                            roster
                                .devices
                                .iter()
                                .all(|d| d.key.account_id
                                    == player.key.account_id)
                        );
                    }
                    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Roster { link: l, .. } if l == link)).count(), 1);
                    if self.is_current(*link) {
                        for outgoing in self.outbox.values_mut() {
                            let loading = roster.devices.iter().any(|d| {
                                let Some(session) = &d.state.session else {
                                    return false;
                                };
                                session.rendering == Rendering::Loading
                                    && match &outgoing.intent {
                                        Intent::Play { to, item, .. } => {
                                            d.key == *to
                                                && session.item == *item
                                        }
                                        Intent::Move {
                                            to,
                                            session: id,
                                            ..
                                        } => d.key == *to && session.id == *id,
                                        _ => false,
                                    }
                            });
                            if loading {
                                outgoing.wait.loading(self.now.us);
                            }
                        }
                        self.rosters.insert(*link, roster.clone());
                    }
                }
                Effect::Send {
                    link,
                    frame: ServerFrame::Welcome { boot_id, .. },
                } if self.is_current(*link) => {
                    if let Some(p) = self.players.get_mut(link) {
                        p.pending_load = None;
                        let previous = p.state.session.clone();
                        if p.state
                            .session
                            .as_ref()
                            .is_some_and(|s| s.role == Role::Follower)
                        {
                            p.state.session = None;
                        }
                        if let Some(s) = &mut p.state.session {
                            s.timeline =
                                s.timeline.reanchor(*boot_id, self.now.us);
                        }
                        if previous != p.state.session {
                            receipt_reports.push(*link);
                        }
                    }
                    let key = self.players.get(link).map(|player| player.key);
                    let obsolete: Vec<_> = self
                        .players
                        .iter()
                        .filter_map(|(old, player)| {
                            (Some(player.key) == key).then_some(*old)
                        })
                        .collect();
                    for old in obsolete {
                        self.rosters.remove(&old);
                        self.projection.remove(&old);
                    }
                }
                Effect::Send {
                    link,
                    frame: ServerFrame::IntentStatus { id, status },
                } => {
                    if self.hold_status {
                        self.status_traffic.push((*link, *id, status.clone()));
                    } else if self.deliver_status(*link, *id, status.clone()) {
                        receipt_reports.push(*link);
                    }
                }
                Effect::Send {
                    link,
                    frame: ServerFrame::Command(command),
                } => self.traffic.push((*link, command.clone())),
                _ => {}
            }
        }
        assert!(self.traffic.len() <= 100_000, "bounded test transport");
        self.trace.extend(effects.clone());
        self.expire_waits();
        receipt_reports.sort_unstable();
        receipt_reports.dedup();
        for link in receipt_reports {
            if self.is_current(link) {
                self.report(link);
            }
        }
        effects
    }
    pub fn add(&mut self, n: u128, state: DeviceState) {
        self.add_key(key(n), link(n), state);
    }
    pub fn add_key(
        &mut self,
        key: DeviceKey,
        link: LinkId,
        state: DeviceState,
    ) {
        self.players.insert(
            link,
            Player {
                key,
                link,
                state: state.clone(),
                seen: VecDeque::new(),
                executions: BTreeMap::new(),
                fail_next_load: None,
                pending_load: None,
            },
        );
        self.step(Event::Connect {
            key,
            link,
            hello: hello(state),
        });
    }
    pub fn reconnect_link(&mut self, old: LinkId, new: LinkId) {
        let mut player = self.players[&old].clone();
        player.link = new;
        let key = player.key;
        let state = player.state.clone();
        self.players.insert(new, player);
        self.step(Event::Connect {
            key,
            link: new,
            hello: hello(state),
        });
    }
    pub fn intent(
        &mut self,
        from: u128,
        id: u128,
        intent: Intent,
    ) -> Vec<Effect> {
        let key = IntentKey {
            controller: self.players[&link(from)].key,
            id: uuid(id),
        };
        if self.outbox.contains_key(&key)
            || !self.players[&link(from)]
                .state
                .last_intents
                .iter()
                .any(|receipt| receipt.intent == key)
        {
            self.outbox
                .entry(key)
                .and_modify(|out| out.intent = intent.clone())
                .or_insert(Outgoing {
                    intent: intent.clone(),
                    submitted_us: self.now.us,
                    wait: IntentWait::new(&intent, self.now.us),
                });
        }
        assert!(
            self.outbox.len() <= MAX_RESULTS,
            "bounded virtual controller outboxes"
        );
        self.step(Event::Frame {
            link: link(from),
            frame: ClientFrame::Intent {
                id: uuid(id),
                intent,
            },
        })
    }
    /// True only for a newly consumed terminal, requiring a complete State report.
    pub fn deliver_status(
        &mut self,
        link: LinkId,
        id: Uuid,
        status: Status,
    ) -> bool {
        if !self.is_current(link) {
            return false;
        }
        let Some(player) = self.players.get_mut(&link) else {
            return false;
        };
        let key = IntentKey {
            controller: player.key,
            id,
        };
        let terminal = match &status {
            Status::Done => Some(IntentOutcome::Done),
            Status::Failed { reason } => Some(IntentOutcome::Failed {
                reason: reason.clone(),
            }),
            _ => None,
        };
        if !self.outbox.contains_key(&key) {
            if let Some(receipt) = player
                .state
                .last_intents
                .iter()
                .find(|receipt| receipt.intent == key)
            {
                let known: Status = receipt.outcome.clone().into();
                self.projection
                    .entry(link)
                    .or_default()
                    .insert(id, known.clone());
                if terminal.is_some() {
                    self.outcomes.insert((link, id), known);
                }
            }
            return false; // no unsolicited/duplicate consumption or retry after process loss
        }
        self.projection
            .entry(link)
            .or_default()
            .insert(id, status.clone());
        if let Some(outcome) = self.outbox[&key].wait.consume(
            &mut player.state,
            key,
            self.now.us,
            Some(&status),
        ) {
            self.outbox.remove(&key);
            if let Some(old) = self.consumed.insert(key, outcome.clone()) {
                assert_eq!(old, self.consumed[&key]);
                panic!("second logical consumption");
            }
            self.consumption_events.push(key);
            self.outcomes.insert((link, id), outcome.into());
            return true;
        }
        false
    }
    pub fn expire_waits(&mut self) {
        let expired: Vec<_> = self
            .outbox
            .iter()
            .filter(|(_, out)| out.wait.expired(self.now.us))
            .map(|(key, _)| *key)
            .collect();
        let mut reports = Vec::new();
        for key in expired {
            let link = self
                .active
                .get(&key.controller)
                .copied()
                .or_else(|| {
                    self.players
                        .iter()
                        .find(|(_, p)| p.key == key.controller)
                        .map(|(l, _)| *l)
                })
                .unwrap();
            let out = self.outbox.remove(&key).unwrap();
            let outcome = out
                .wait
                .consume(
                    &mut self.players.get_mut(&link).unwrap().state,
                    key,
                    self.now.us,
                    None,
                )
                .unwrap();
            assert!(self.consumed.insert(key, outcome.clone()).is_none());
            self.consumption_events.push(key);
            self.outcomes.insert((link, key.id), outcome.clone().into());
            self.projection
                .entry(link)
                .or_default()
                .insert(key.id, outcome.into());
            if self.is_current(link) {
                reports.push(link);
            }
        }
        for link in reports {
            self.report(link);
        }
    }
    pub fn flush_statuses(&mut self) {
        let queued = std::mem::take(&mut self.status_traffic);
        for (link, id, status) in queued {
            if self.deliver_status(link, id, status) && self.is_current(link) {
                self.report(link);
            }
        }
    }
    pub fn replay_outbox(&mut self) {
        let outstanding: Vec<_> = self
            .outbox
            .iter()
            .filter(|(_, out)| self.now.us <= out.submitted_us + 10_000_000)
            .map(|(k, out)| (*k, out.intent.clone()))
            .collect();
        for (key, intent) in outstanding {
            let Some(l) = self.active.get(&key.controller).copied() else {
                continue;
            };
            self.step(Event::Frame {
                link: l,
                frame: ClientFrame::Intent { id: key.id, intent },
            });
        }
    }
    pub fn report(&mut self, l: LinkId) -> Vec<Effect> {
        self.step(Event::Frame {
            link: l,
            frame: ClientFrame::State(self.players[&l].state.clone()),
        })
    }
    pub fn advance(&mut self, us: u64) -> Vec<Effect> {
        self.now.us += us;
        self.now.unix_ms += us / 1000;
        self.step(Event::Tick)
    }
    pub fn ping_all(&mut self) {
        let links: Vec<_> = self.players.keys().copied().collect();
        for l in links {
            self.step(Event::Frame {
                link: l,
                frame: ClientFrame::Ping {
                    c0: 0,
                    rtt_us: None,
                },
            });
        }
    }
    pub fn apply_only(&mut self, l: LinkId, c: &Command) -> CommandResult {
        if !self.is_current(l) {
            return CommandResult::Err {
                detail: Text::new("obsolete link").unwrap(),
            };
        }
        let p = self.players.get_mut(&l).expect("registered virtual target");
        if !matches!(
            c.body,
            CommandBody::ExitChannel { .. } | CommandBody::LoadChannel { .. }
        ) && let Some(intent) = c.intent
            && let Some(receipt) =
                p.state.last_intents.iter().find(|h| h.intent == intent)
        {
            return match &receipt.outcome {
                IntentOutcome::Done => CommandResult::Ok,
                IntentOutcome::Failed {
                    reason: FailedReason::LoadFailed { detail },
                } => CommandResult::Err {
                    detail: detail.clone(),
                },
                IntentOutcome::Failed { .. } => {
                    return CommandResult::Err {
                        detail: Text::new("intent already completed").unwrap(),
                    };
                }
            };
        }
        let mut result = CommandResult::Ok;
        let level_triggered = matches!(
            c.body,
            CommandBody::Release { .. } | CommandBody::Adopt { .. }
        );
        let first_delivery = !p.seen.iter().any(|(id, _)| *id == c.id);
        if !first_delivery && !level_triggered {
            return p
                .seen
                .iter()
                .find(|(id, _)| *id == c.id)
                .unwrap()
                .1
                .clone();
        }
        if first_delivery || level_triggered {
            // Count ordinary commands only: Release/Adopt are absolute state correction,
            // including when their first arrival was a no-op before native load completion.
            if !level_triggered {
                *p.executions.entry(c.id).or_default() += 1;
            }
            let fail = if matches!(c.body, CommandBody::Load { .. }) {
                p.fail_next_load.take()
            } else {
                None
            };
            if let Some(detail) = fail {
                result = CommandResult::Err { detail };
            } else {
                match &c.body {
                    CommandBody::Load {
                        track_intent,
                        session,
                        owner_rev,
                        item,
                        from,
                        start,
                        queue,
                        role,
                        leader,
                        timeline,
                    } => {
                        p.pending_load = None;
                        // Device owns rendering; this models successful ordinary local Load.
                        // Ordered Prepare never demotes a promotion already applied.
                        if *start == Start::Prepare
                            && p.state.session.as_ref().is_some_and(|s| {
                                s.id == *session
                                    && s.role == Role::Leader
                                    && s.owner_rev >= *owner_rev
                            })
                        {
                            return CommandResult::Err {
                                detail: Text::new("already leader").unwrap(),
                            };
                        }
                        p.state.session = Some(Session {
                            control_only: false,
                            track_intent: track_intent.clone(),
                            id: *session,
                            owner_rev: *owner_rev,
                            item: item.clone(),
                            rendering: if *start == Start::Playing {
                                Rendering::Playing
                            } else {
                                Rendering::Paused
                            },
                            role: *role,
                            timeline: PlaybackTimeline {
                                clock_id: timeline
                                    .map_or(uuid(999), |t| t.clock_id),
                                anchor_us: self.now.us,
                                position_us: match from {
                                    From::Start => 0,
                                    From::At { us } => *us,
                                },
                                rate_ppm: if *start == Start::Playing {
                                    1_000_000
                                } else {
                                    0
                                },
                            },
                            queue: queue.clone(),
                            outputs: if let Some(leader) = leader {
                                Limited::new(vec![
                                    Output {
                                        device: *leader,
                                        role: Role::Leader,
                                    },
                                    Output {
                                        device: p.key,
                                        role: Role::Follower,
                                    },
                                ])
                                .unwrap()
                            } else {
                                Limited::default()
                            },
                            members: Limited::default(),
                            duration_us: None,
                            channel: None,
                        });
                    }
                    CommandBody::ExitChannel { session, channel } => {
                        if p.pending_load.as_ref().is_some_and(|load| {
                            load.intent == c.intent && c.intent.is_some()
                                && matches!(&load.body, CommandBody::LoadChannel { session: id, channel: target, .. }
                                    if id == session && target == channel)
                        }) {
                            // Virtual exact-operation native suppression only.
                            // Tests still control the separate Exit settlement.
                            p.cancel_channel_load();
                        }
                        if p.state.session.as_ref().is_some_and(|s| {
                            s.id == *session
                                && s.channel.as_ref() == Some(channel)
                        }) {
                            p.state.session = None;
                        }
                    }
                    CommandBody::LoadChannel {
                        track_intent,
                        session,
                        owner_rev,
                        channel,
                        start,
                    } => {
                        p.pending_load = None;
                        let mut current = self::session(
                            700,
                            if *start == Start::Paused {
                                Rendering::Paused
                            } else {
                                Rendering::Playing
                            },
                        );
                        current.track_intent = track_intent.clone();
                        current.id = *session;
                        current.owner_rev = *owner_rev;
                        current.channel = Some(channel.clone());
                        p.state.session = Some(current);
                    }
                    CommandBody::Release { session, below_rev } => {
                        if p.state.session.as_ref().is_some_and(|s| {
                            s.id == *session && s.owner_rev < *below_rev
                        }) {
                            p.state.session = None;
                        }
                    }
                    CommandBody::Adopt {
                        session,
                        owner_rev,
                        item,
                    } => {
                        if let Some(s) = p.state.session.as_mut().filter(|s| {
                            s.id == *session
                                && s.item == *item
                                && s.owner_rev < *owner_rev
                        }) {
                            s.owner_rev = *owner_rev;
                            s.role = Role::Leader;
                            s.outputs = Limited::default();
                        }
                    }
                    CommandBody::Follow {
                        session,
                        item,
                        timeline,
                    } => {
                        if let Some(s) = p.state.session.as_mut().filter(|s| {
                            s.id == *session
                                && s.item == *item
                                && s.role == Role::Follower
                        }) {
                            // Virtual native samples only. Not physical output alignment evidence.
                            s.timeline = *timeline;
                            s.rendering = if timeline.rate_ppm == 0 {
                                Rendering::Paused
                            } else {
                                Rendering::Playing
                            };
                        }
                    }
                    CommandBody::Discard { session, item } => {
                        if p.state.session.as_ref().is_some_and(|s| {
                            s.id == *session
                                && s.item == *item
                                && s.role == Role::Follower
                        }) {
                            p.pending_load = None;
                            p.state.session = None;
                        }
                    }
                    CommandBody::Control { session, action } => {
                        if let Some(s) = p
                            .state
                            .session
                            .as_mut()
                            .filter(|s| s.id == *session)
                        {
                            s.timeline.position_us =
                                s.timeline.position_at(self.now.us);
                            s.timeline.anchor_us = self.now.us;
                            match action {
                                Action::Play => {
                                    s.rendering = Rendering::Playing;
                                    s.timeline.rate_ppm = 1_000_000;
                                }
                                Action::Pause => {
                                    s.rendering = Rendering::Paused;
                                    s.timeline.rate_ppm = 0;
                                }
                                Action::Seek { item, us }
                                    if *item == s.item.id =>
                                {
                                    s.timeline.position_us = *us
                                }
                                Action::Next { from_item }
                                    if *from_item == s.item.id => {}
                                _ => {}
                            }
                        }
                    }
                    CommandBody::Volume { ppm } => p.state.volume_ppm = *ppm,
                    CommandBody::QueueNext { session, item } => {
                        if let Some(s) = p
                            .state
                            .session
                            .as_mut()
                            .filter(|s| s.id == *session)
                        {
                            let mut queue = s.queue.to_vec();
                            queue.push(item.clone());
                            if let Ok(queue) = Limited::new(queue) {
                                s.queue = queue;
                            }
                        }
                    }
                }
            }
        }
        if first_delivery {
            if p.seen.len() == 64 {
                p.seen.pop_front();
            }
            p.seen.push_back((c.id, result.clone()));
        }
        ferrex_remote_core::controller::remember_execution(
            &mut self.players.get_mut(&l).unwrap().state,
            c,
            &result,
        );
        result
    }
    /// The same volatile ordinary-request cancellation used for local loads.
    pub fn begin_load(&mut self, l: LinkId, c: Command) {
        assert!(matches!(c.body, CommandBody::Load { .. }));
        assert_eq!(self.apply_only(l, &c), CommandResult::Ok);
        let p = self.players.get_mut(&l).unwrap();
        p.state.session.as_mut().unwrap().rendering = Rendering::Loading;
        p.pending_load = Some(c);
        self.report(l);
    }
    /// Hold a channel acquisition before native installation. HTTP ownership and
    /// cancellation settlement are deliberately supplied separately by each test.
    pub fn begin_channel_load(&mut self, l: LinkId, c: Command) {
        assert!(matches!(c.body, CommandBody::LoadChannel { .. }));
        self.players.get_mut(&l).unwrap().pending_load = Some(c);
    }
    pub fn complete_load(&mut self, l: LinkId, c: &Command) -> bool {
        if !self.is_current(l)
            || !self.players[&l]
                .pending_load
                .as_ref()
                .is_some_and(|pending| pending.id == c.id)
        {
            return false;
        }
        let p = self.players.get_mut(&l).unwrap();
        p.pending_load = None;
        let start = match c.body {
            CommandBody::Load { start, .. } => start,
            _ => unreachable!(),
        };
        p.state.session.as_mut().unwrap().rendering = if start == Start::Playing
        {
            Rendering::Playing
        } else {
            Rendering::Paused
        };
        self.report(l);
        self.step(Event::Frame {
            link: l,
            frame: ClientFrame::Result {
                command: c.id,
                result: CommandResult::Ok,
            },
        });
        true
    }
    pub fn local_start(&mut self, l: LinkId, session: Session) {
        let p = self.players.get_mut(&l).unwrap();
        p.cancel_channel_load();
        p.pending_load = None;
        p.state.session = Some(session);
        self.report(l);
    }
    pub fn local_stop(&mut self, l: LinkId) {
        let p = self.players.get_mut(&l).unwrap();
        p.cancel_channel_load();
        p.pending_load = None;
        p.state.session = None;
        self.report(l);
    }
    pub fn execute(&mut self, l: LinkId, c: Command) {
        let result = self.apply_only(l, &c);
        self.report(l);
        self.step(Event::Frame {
            link: l,
            frame: ClientFrame::Result {
                command: c.id,
                result,
            },
        });
    }
    pub fn drain(&mut self) {
        for _ in 0..1000 {
            if self.traffic.is_empty() {
                return;
            }
            let (l, c) = self.traffic.remove(0);
            self.execute(l, c);
        }
        panic!("transport did not quiesce");
    }
}
