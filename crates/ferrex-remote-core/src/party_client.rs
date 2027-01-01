//! Shared native watch-party lifecycle. The connection owner supplies a fresh
//! run per login, delivers events only from its current remote link, and executes
//! the returned effects on that same player. Room commands are boot-scoped.
use crate::{
    devices::*,
    party::*,
    wire::{ClientFrame, DeviceKey, Intent, Session},
};
use uuid::Uuid;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyView {
    pub available: bool,
    pub continuous: bool,
    /// No local renderer. Other screens still follow the timeline.
    pub browsing: bool,
    pub searching: bool,
    pub choosing: bool,
    pub page: Option<PartyPage>,
    pub joining: bool,
    pub reconnecting: bool,
    pub current: Option<PartySnapshot>,
    pub rooms: Vec<PartyListing>,
    pub problem: Option<PartyProblem>,
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub routing: Option<DeviceRoute>,
    #[cfg_attr(feature = "uniffi", uniffi(default = false))]
    pub channels: bool,
    #[cfg_attr(feature = "uniffi", uniffi(default = 0))]
    pub channel_viewers: u32,
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub publishing: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyInput {
    PublishChannel {
        output: Option<ChannelOutput>,
    },
    /// The caller changed or the player could not open its local session.
    CancelChannelStart,
    /// What this screen plays, told before every Welcome. A server that
    /// restarted does not know how far the party got without it.
    Place {
        start: Option<DeviceStart>,
    },
    Welcome {
        boot: Uuid,
        version: Option<u16>,
    },
    Disconnected,
    /// Local, current facts supplied by the native adapter on PrepareDevice.
    Prepare {
        prompt: DevicePrompt,
        accepting: bool,
        occupied: bool,
        session: Option<Session>,
        start: Option<DeviceStart>,
    },
    Request {
        request: PartyRequest,
    },
    Received {
        event: PartyEvent,
    },
    /// Local stop, replacement or dismissal of a pending launch.
    Withdraw,
    Browse,
    Watch,
    Finished,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyEffect {
    Load {
        media: PartyMedia,
        position_us: u64,
    },
    /// Stop any temporary corrections and wait paused at the current scene.
    Pause,
    /// Dismiss only the renderer owned by this party.
    Stop,
}

/// What a restart of the server did to the party of this screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyRestart {
    /// It goes on.
    Kept,
    /// It is over, and a film plays on by itself.
    Lost,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyStep {
    pub view: PartyView,
    pub outgoing: Vec<ClientFrame>,
    pub effect: Option<PartyEffect>,
    /// The continuing screen, only on acknowledgement of this controller's
    /// exact request. Following the destination never starts a local player.
    pub selected_device: Option<DeviceKey>,
    /// Only the acknowledged room may receive follow-up controls, even
    /// if an unrelated group appears on the destination in the meantime.
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub selected_room: Option<Uuid>,
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub local_channel: Option<Uuid>,
    /// Only set on the correlated local decision of a presence-aware server.
    #[cfg_attr(feature = "uniffi", uniffi(default = false))]
    pub idle_channel: bool,
    /// Set once, as soon as it is known.
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub restart: Option<PartyRestart>,
}

#[derive(Clone, Debug)]
struct Admission {
    id: Uuid,
    request: PartyRequest,
    until: u64,
}

const CONNECTION_WAIT_US: u64 = 15_000_000;
/// The server answers within ten seconds once it is there.
const RETURN_WAIT_US: u64 = 30_000_000;

/// Check the old renderer once more before giving it up. A seek,
/// a stalled decoder, or a very late reply must not rewind a personal
/// queue. Paused native clocks only need room for seek quantization.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn remote_queue_start_matches(
    accepted_us: u64,
    observed_us: u64,
    playing: bool,
) -> bool {
    accepted_us.abs_diff(observed_us)
        <= if playing { 1_250_000 } else { 250_000 }
}

#[derive(Debug)]
pub struct PartyClient {
    connected: bool,
    waiting_channel: Option<(PartyRequest, u64)>,
    output: Option<(ChannelOutput, u64)>,
    restore_output: bool,
    presence: bool,
    private_channels: bool,
    listening: bool,
    orders: bool,
    collections: bool,
    programme_sharing: bool,
    pulse: Option<(Uuid, Uuid, u64)>,
    run: Uuid,
    boot: Option<Uuid>,
    /// The server restarted and has not given the seat back yet.
    restarted: bool,
    place: Option<DeviceStart>,
    /// The title that came to its end here, and the revision it had then.
    /// Until the party goes on, a lost connection or server may have taken
    /// the message along.
    finished: Option<(Uuid, u64)>,
    next: u64,
    view: PartyView,
    devices: bool,
    route: Option<(Uuid, u64)>,
    pending: Option<Admission>,
    returning: Option<(Uuid, u64)>,
    discovery: Option<Uuid>,
    control: Option<Uuid>,
    search: Option<(Uuid, u64)>,
    selection: Option<(Uuid, u64)>,
    /// If the link went away during Leave, retire the seat on reconnect.
    leaving: Option<Uuid>,
    cancelling: Option<Uuid>,
}

impl PartyClient {
    pub fn new(run: Uuid) -> Self {
        Self {
            connected: false,
            waiting_channel: None,
            output: None,
            restore_output: false,
            presence: false,
            private_channels: false,
            listening: false,
            orders: false,
            collections: false,
            programme_sharing: false,
            pulse: None,
            run,
            boot: None,
            restarted: false,
            place: None,
            finished: None,
            next: 0,
            view: PartyView::default(),
            devices: false,
            route: None,
            pending: None,
            returning: None,
            discovery: None,
            control: None,
            search: None,
            selection: None,
            leaving: None,
            cancelling: None,
        }
    }

    /// A local replacement was already confirmed against this exact route.
    pub fn local_device_prompt(&self, prompt: DevicePrompt) -> bool {
        self.route.is_some_and(|(id,_)|prompt.local_request==Some(id))
            && self.view.routing.is_some_and(|route|{
                if prompt.hosting {
                    matches!(route.source,crate::devices::DeviceSource::Playback{expected} if Some(expected)==prompt.expected)
                } else {
                    prompt.expected.is_some() && prompt.expected==route.replacing
                }
            })
    }

    pub fn programme_sharing(&self) -> bool {
        self.connected && self.programme_sharing
    }

    pub fn collection_groups(&self) -> bool {
        self.connected && self.collections
    }

    pub fn publishing(&self) -> bool {
        self.view.publishing.is_some()
    }

    fn clear_publisher(&mut self) {
        self.output = None;
        self.view.publishing = None;
        self.view.channel_viewers = 0;
        self.restore_output = false;
    }

    pub fn view(&self) -> &PartyView {
        &self.view
    }

    /// Keep timing and rate limiting identical across native players. Quiet
    /// playback needs just a heartbeat. Pause, seek and replacement are
    /// reported on the first observed sample.
    fn publish(
        &mut self,
        output: Option<ChannelOutput>,
        now: u64,
        out: &mut PartyStep,
    ) {
        // A private signal for solo playback. Ordinary presenters already
        // carry this identity in their samples. Never send media or a clock
        // for a solo screen, or create a feed from a heartbeat.
        if self.presence
            && self.connected
            && self.view.current.is_none()
            && let Some(sample) = output
            && self.view.publishing != Some(sample.channel)
            && self.pulse.is_none_or(|(channel, launch, at)| {
                channel != sample.channel
                    || launch != sample.launch
                    || now.saturating_sub(at) >= 4_000_000
            })
        {
            self.pulse = Some((sample.channel, sample.launch, now));
            self.send(
                PartyRequest::ChannelPulse {
                    channel: sample.channel,
                    launch: sample.launch,
                },
                out,
            );
        }
        let Some(channel) = self.view.publishing else {
            return;
        };
        if !self.view.channels {
            return;
        }
        let output = output
            .filter(|o| o.channel == channel && self.view.current.is_none());
        if self.restore_output
            && let Some(sample) = output
        {
            self.restore_output = false;
            self.output = Some((sample, now));
            self.send(PartyRequest::ResumeChannel { output: sample }, out);
            return;
        }
        if let Some((last, at)) = self.output {
            let elapsed = now.saturating_sub(at);
            if let Some(sample) = output {
                let expected = last
                    .position_us
                    .saturating_add(if last.playing { elapsed } else { 0 });
                if sample.launch == last.launch
                    && sample.target == last.target
                    && sample.playing == last.playing
                    && sample.position_us.abs_diff(expected) < 250_000
                    && elapsed < 4_000_000
                {
                    return;
                }
            } else {
                self.clear_publisher();
            }
        } else if output.is_none() {
            // The local command is still acquiring a renderer.
            return;
        }
        self.output = output.map(|sample| (sample, now));
        self.send(PartyRequest::ChannelPlayback { output }, out);
    }

    fn send(&mut self, request: PartyRequest, out: &mut PartyStep) -> Uuid {
        self.next += 1;
        let id = Uuid::new_v5(&self.run, &self.next.to_be_bytes());
        out.outgoing.push(ClientFrame::Intent {
            id,
            intent: Intent::Party { request },
        });
        id
    }

    fn clear(&mut self, problem: Option<PartyProblem>, out: &mut PartyStep) {
        self.waiting_channel = None;
        if self.view.current.is_some() && !self.view.browsing {
            out.effect =
                Some(
                    if self.view.current.as_ref().is_some_and(|s| {
                        s.live().is_some() || s.order().is_some()
                    }) {
                        PartyEffect::Stop
                    } else {
                        PartyEffect::Pause
                    },
                );
        }
        self.reset_choices();
        self.view.browsing = false;
        self.view.current = None;
        self.view.reconnecting = false;
        self.view.joining = false;
        self.view.rooms.clear();
        self.view.problem = problem;
        self.pending = None;
        self.returning = None;
        self.control = None;
        self.restarted = false;
        self.finished = None;
    }

    /// The server came back without the party. Nobody asked for an end, so a
    /// film plays on by itself. A channel has nothing to go on with.
    fn lose(&mut self, out: &mut PartyStep) {
        let live = self
            .view
            .current
            .as_ref()
            .is_some_and(|room| room.live().is_some());
        self.clear(None, out);
        if !live {
            out.effect = None;
        }
        out.restart = Some(PartyRestart::Lost);
    }

    fn reset_choices(&mut self) {
        self.view.searching = false;
        self.view.choosing = false;
        self.view.page = None;
        self.search = None;
        self.selection = None;
    }

    fn withdraw(&mut self, out: &mut PartyStep, now: u64) {
        self.waiting_channel = None;
        if let Some(room) = self.view.current.as_ref().map(|s| s.room) {
            self.request(PartyRequest::Leave { room }, now, out);
        } else if let Some(pending) = self.pending.take() {
            // A queued Cancel may die with the socket. Keep its admission
            // key just like Leave until a later admission supersedes it.
            self.cancelling = Some(pending.id);
            if self.view.available {
                self.send(
                    PartyRequest::Cancel {
                        admission: pending.id,
                    },
                    out,
                );
            }
        }
    }

    fn request(
        &mut self,
        request: PartyRequest,
        now: u64,
        out: &mut PartyStep,
    ) {
        if !self.collection_groups()
            && matches!(
                request,
                PartyRequest::ListCollection { .. }
                    | PartyRequest::FindCollection { .. }
                    | PartyRequest::JoinCollection { .. }
            )
        {
            self.view.problem = Some(PartyProblem::Unavailable);
            return;
        }
        if matches!(request, PartyRequest::ShareProgramme { .. })
            && !self.programme_sharing()
        {
            self.view.problem = Some(PartyProblem::Unavailable);
            return;
        }
        if !self.orders
            && matches!(
                request,
                PartyRequest::JoinOrder { .. }
                    | PartyRequest::ShareOrder { .. }
                    | PartyRequest::OrderStep { .. }
                    | PartyRequest::OrderInsert { .. }
            )
        {
            self.view.problem = Some(PartyProblem::Unavailable);
            return;
        }
        if let PartyRequest::WatchChannel { channel, .. }
        | PartyRequest::PlayQueue {
            station: channel, ..
        } = request
        {
            if self.view.current.is_some()
                || self.view.joining
                || self.route.is_some()
            {
                self.view.problem = Some(PartyProblem::Busy);
                return;
            }
            self.view.problem = None;
            // A tap can precede the socket handshake. Only an actual Welcome
            // from an older server permits a local compatibility start.
            if !self.connected {
                self.waiting_channel =
                    Some((request, now.saturating_add(CONNECTION_WAIT_US)));
                self.view.joining = true;
                return;
            }
            if !self.listening
                && matches!(request, PartyRequest::PlayQueue { .. })
            {
                // A personal station is not a channel. An older peer may
                // never turn an outstanding device action into a local tune.
                self.view.problem = Some(PartyProblem::Unavailable);
                return;
            }
            if !self.view.channels {
                out.local_channel = Some(channel);
                return;
            }
        }
        if let PartyRequest::Leave { room } = request {
            if self.view.current.as_ref().is_some_and(|s| s.room == room) {
                self.leaving = Some(room);
                if self.view.available {
                    self.send(request, out);
                }
                self.clear(None, out);
            }
            return;
        }
        if !self.view.available {
            self.view.problem = Some(PartyProblem::Disconnected);
            return;
        }
        if !matches!(request, PartyRequest::Report { .. }) {
            self.view.problem = None;
        }
        match request {
            PartyRequest::Route { route } => {
                if !self.devices
                    || self.route.is_some()
                    || self.view.joining
                    || self.view.reconnecting
                {
                    self.view.problem = Some(PartyProblem::Busy);
                    return;
                }
                self.route = Some((
                    self.send(request, out),
                    now.saturating_add(90_000_000),
                ));
                self.view.routing = Some(route);
            }
            PartyRequest::Discover => {
                self.discovery = Some(self.send(request, out));
            }
            PartyRequest::ListCollection { .. }
            | PartyRequest::FindCollection { .. }
            | PartyRequest::JoinCollection { .. }
            | PartyRequest::ShareProgramme { .. }
            | PartyRequest::ShareOrder { .. }
            | PartyRequest::PlayQueue { .. }
            | PartyRequest::WatchChannel { .. }
            | PartyRequest::AcceptDevice { .. }
            | PartyRequest::Open { .. }
            | PartyRequest::Create { .. }
            | PartyRequest::JoinOrder { .. }
            | PartyRequest::Join { .. }
            | PartyRequest::JoinOwn { .. }
            | PartyRequest::Resume { .. }
            | PartyRequest::Return { .. } => {
                let back = matches!(
                    request,
                    PartyRequest::Resume { .. } | PartyRequest::Return { .. }
                );
                if self.route.is_some()
                    && !back
                    && !matches!(
                        request,
                        PartyRequest::AcceptDevice { .. }
                            | PartyRequest::ShareOrder { add: Some(_), .. }
                            | PartyRequest::ShareProgramme { add: Some(_), .. }
                    )
                {
                    self.view.problem = Some(PartyProblem::Busy);
                    return;
                }
                if self.pending.is_some()
                    || (self.view.current.is_some() && !back)
                {
                    return;
                }
                let timeout = match request {
                    // The hub can wait for an abandoned opening reservation.
                    PartyRequest::WatchChannel { .. } if self.presence => {
                        60_000_000
                    }
                    PartyRequest::Return { .. } => RETURN_WAIT_US,
                    _ => 15_000_000,
                };
                let id = self.send(request.clone(), out);
                self.pending = Some(Admission {
                    id,
                    request,
                    until: now.saturating_add(timeout),
                });
                self.view.joining = true;
            }
            PartyRequest::Find { .. } => {
                if self.view.searching || self.view.choosing {
                    return;
                }
                self.view.searching = true;
                self.view.page = None;
                self.search = Some((
                    self.send(request, out),
                    now.saturating_add(15_000_000),
                ));
            }
            PartyRequest::OrderInsert { .. } | PartyRequest::Choose { .. } => {
                if self.view.choosing {
                    return;
                }
                self.view.choosing = true;
                self.selection = Some((
                    self.send(request, out),
                    now.saturating_add(15_000_000),
                ));
            }
            PartyRequest::ChannelPlayback { .. }
            | PartyRequest::ChannelPulse { .. }
            | PartyRequest::ResumeChannel { .. } => {}
            PartyRequest::Report { .. } => {
                if !self.view.browsing {
                    self.send(request, out);
                }
            }
            _ => {
                self.control = Some(self.send(request, out));
            }
        }
    }

    fn valid(&self, snapshot: &PartySnapshot) -> bool {
        let programme_valid = match &snapshot.programme {
            Some(p) => {
                self.view.continuous
                    && p.order.as_ref().is_none_or(|order| {
                        self.orders
                            && (!order.listed
                                || (self.collections
                                    && snapshot.code.is_none()
                                    && (self.programme_sharing
                                        || p.queue.is_empty())))
                            && p.live.is_none()
                            && p.channel.is_none()
                            && (order.waiting_for_access
                                == snapshot.media.is_none())
                            && order.music.is_none_or(|music| {
                                self.listening
                                    && !music.library.is_nil()
                                    && !music.rendition.is_nil()
                                    && snapshot.media.is_some()
                            })
                    })
                    && p.live.is_none_or(|c| {
                        self.view.channels
                            && !c.channel.is_nil()
                            && c.playlist.is_none_or(|music| {
                                self.listening
                                    && !c.next_turn
                                    && (!music.personal_queue
                                        || music.individual)
                                    && !music.library.is_nil()
                                    && !music.entry.is_nil()
                                    && !music.rendition.is_nil()
                                    && music.individual != snapshot.shared
                                    && snapshot.media.as_ref().is_some_and(
                                        |m| {
                                            !m.episode
                                                && !m.item.is_nil()
                                                && !m.file.is_nil()
                                        },
                                    )
                            })
                            && p.channel.is_some()
                            && snapshot.code.is_none()
                            && snapshot.media.is_some()
                            && p.queue.is_empty()
                    })
                    && p.queue.len() <= PARTY_QUEUE_LIMIT
                    && p.occurrence.is_some() == snapshot.media.is_some()
                    && (snapshot.media.is_some()
                        || (snapshot.timeline.rate_ppm == 0
                            && p.channel.is_none()))
            }
            None => snapshot.media.is_some(),
        };
        programme_valid
            && Some(snapshot.timeline.clock_id) == self.boot
            && matches!(snapshot.timeline.rate_ppm, 0 | 1_000_000)
            && snapshot.members.len() <= MAX_SCREENS
            && snapshot.members.iter().filter(|s| s.host).count() == 1
            && snapshot.members.iter().filter(|s| s.yours).count() == 1
            && snapshot.host()
                == snapshot.members.iter().any(|s| s.host && s.yours)
    }

    fn load(snapshot: &PartySnapshot, out: &mut PartyStep) {
        out.effect = Some(match &snapshot.media {
            Some(media) => PartyEffect::Load {
                media: media.clone(),
                position_us: snapshot.timeline.position_us,
            },
            None => PartyEffect::Stop,
        });
    }

    /// A different occurrence, even for the same file, owns a new output.
    /// Presence or queue changes can never resurrect a dismissed one.
    fn update(
        &mut self,
        snapshot: &PartySnapshot,
        resuming: bool,
        out: &mut PartyStep,
    ) -> bool {
        let Some(old) = &self.view.current else {
            return false;
        };
        if old.room != snapshot.room
            || old.revision > snapshot.revision
            || old.sequence > snapshot.sequence
            || (!resuming && old.sequence == snapshot.sequence)
        {
            return false;
        }
        if old.occurrence() != snapshot.occurrence() {
            if old.revision == snapshot.revision {
                return false;
            }
            self.returning = None;
            self.view.joining = false;
            self.view.browsing = snapshot.media.is_none();
            self.view.problem = None;
            self.finished = None;
            Self::load(snapshot, out);
        } else if old.media != snapshot.media {
            return false;
        } else if resuming && let Some(occurrence) = snapshot.occurrence() {
            let room = snapshot.room;
            let request = match self.finished {
                // Somebody may have paused or gone back since. The server
                // knows that by the revision.
                Some((ended, revision)) if ended == occurrence => {
                    PartyRequest::Finished {
                        room,
                        occurrence,
                        revision,
                    }
                }
                _ => PartyRequest::Watching {
                    room,
                    occurrence,
                    watching: !self.view.browsing,
                },
            };
            self.send(request, out);
        }
        true
    }

    fn local_player(
        &mut self,
        input: PartyInput,
        out: &mut PartyStep,
        now: u64,
    ) {
        let Some(snapshot) = &self.view.current else {
            self.withdraw(out, now);
            self.clear(None, out);
            return;
        };
        let Some(occurrence) = snapshot.occurrence() else {
            if snapshot.programme.is_none() {
                self.withdraw(out, now);
            }
            return;
        };
        if input == PartyInput::Browse && snapshot.live().is_some() {
            self.withdraw(out, now);
            return;
        }
        let watching = input == PartyInput::Watch;
        if watching {
            if !self.view.browsing
                || self.view.joining
                || !self.view.available
                || self.view.reconnecting
            {
                return;
            }
            // The socket and Begin use independent transports. Wait for
            // membership to be reinstated before opening a new delivery.
            let request = PartyRequest::Watching {
                room: snapshot.room,
                occurrence,
                watching: true,
            };
            self.returning =
                Some((self.send(request, out), now.saturating_add(15_000_000)));
            self.view.joining = true;
            self.view.problem = None;
            self.finished = None;
            return;
        }
        if self.returning.take().is_some() {
            self.view.joining = false;
        } else if self.view.browsing {
            return;
        }
        self.view.browsing = true;
        if input == PartyInput::Finished {
            self.finished = Some((occurrence, snapshot.revision));
        }
        if self.view.available && !self.view.reconnecting {
            let room = snapshot.room;
            let request = if input == PartyInput::Finished {
                PartyRequest::Finished {
                    room,
                    occurrence,
                    revision: snapshot.revision,
                }
            } else {
                PartyRequest::Watching {
                    room,
                    occurrence,
                    watching: false,
                }
            };
            self.send(request, out);
        }
    }

    fn receive(&mut self, event: PartyEvent, out: &mut PartyStep) {
        if !self.view.available {
            return;
        }
        match event {
            PartyEvent::ChannelReady {
                request,
                channel,
                publish,
                idle,
            } => {
                if let Some(Admission {
                    id,
                    request:
                        PartyRequest::WatchChannel {
                            channel: expected,
                            alone,
                        },
                    ..
                }) = self.pending.as_ref()
                    && *id == request
                    && *expected == channel
                    && self.view.channels
                {
                    let hosting = !alone && publish;
                    self.clear_publisher();
                    self.view.publishing = hosting.then_some(channel);
                    self.view.joining = false;
                    self.view.problem = None;
                    self.pending = None;
                    out.local_channel = Some(channel);
                    out.idle_channel = self.presence && idle;
                }
            }
            PartyEvent::ChannelDetached { channel }
                if self.view.publishing == Some(channel) =>
            {
                self.clear_publisher();
            }
            PartyEvent::ChannelAudience { channel, viewers }
                if self.view.publishing == Some(channel) =>
            {
                self.view.channel_viewers = viewers;
            }
            PartyEvent::Routed { request, room }
                if self.route.is_some_and(|(id, _)| id == request) =>
            {
                self.route = None;
                let expected =
                    self.view.routing.as_ref().and_then(|r| match r.source {
                        DeviceSource::Group { room, .. } => Some(room),
                        _ => None,
                    });
                if room.is_some() && expected.is_some() && room != expected {
                    self.view.routing = None;
                    self.view.problem = Some(PartyProblem::Changed);
                    return;
                }
                out.selected_device =
                    self.view.routing.take().and_then(|route| {
                        match route.action {
                            DeviceOperation::Add => Some(route.from),
                            DeviceOperation::Move => Some(route.to),
                            DeviceOperation::Remove => None,
                        }
                    });
                if out.selected_device.is_some() {
                    out.selected_room = expected.or(room);
                }
                self.view.problem = None;
            }
            PartyEvent::ReleaseDevice { room, member, stop }
                if self.devices
                    && self.view.current.as_ref().is_some_and(|r| {
                        r.room == room
                            && r.members
                                .iter()
                                .any(|s| s.id == member && s.yours)
                    }) =>
            {
                let watching = !self.view.browsing;
                self.clear(None, out);
                out.effect = (stop && watching).then_some(PartyEffect::Stop);
            }
            PartyEvent::Watching { request }
                if self.returning.is_some_and(|(id, _)| id == request) =>
            {
                self.returning = None;
                self.view.joining = false;
                if let Some(snapshot) = &self.view.current {
                    self.view.browsing = false;
                    Self::load(snapshot, out);
                }
            }
            PartyEvent::Results { request, page }
                if self.search.is_some_and(|(id, _)| request == id) =>
            {
                self.view.searching = false;
                self.view.page = Some(page);
                self.search = None;
            }
            PartyEvent::Selected { request }
                if self.selection.is_some_and(|(id, _)| request == id) =>
            {
                self.reset_choices();
            }
            PartyEvent::CollectionOffer { request, .. }
                if self.collections
                    && self.pending.as_ref().is_some_and(|p| {
                        p.id == request
                            && matches!(
                                p.request,
                                PartyRequest::FindCollection { .. }
                            )
                    }) =>
            {
                self.pending = None;
                self.view.joining = false;
                self.view.problem = None;
            }
            PartyEvent::Rooms { request, rooms }
                if self.discovery == Some(request) =>
            {
                self.view.rooms = rooms;
                self.discovery = None;
            }
            PartyEvent::Joined { request, snapshot }
                if self.valid(&snapshot) =>
            {
                let Some(pending) =
                    self.pending.as_ref().filter(|p| p.id == request)
                else {
                    // Cancellation and a delayed admission may cross. Release
                    // only the unclaimed seat, never a newer active one.
                    if self.view.current.is_none() && self.pending.is_none() {
                        self.send(
                            PartyRequest::Leave {
                                room: snapshot.room,
                            },
                            out,
                        );
                    }
                    return;
                };
                match &pending.request {
                    PartyRequest::ListCollection { .. }
                        if snapshot.listed() && snapshot.host() =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::JoinCollection { .. }
                        if snapshot.listed()
                            && !snapshot.host()
                            && snapshot.media.is_some() =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::ShareProgramme { .. }
                    | PartyRequest::ShareOrder { .. }
                        if !snapshot.listed()
                            && snapshot.order().is_some()
                            && snapshot.host() =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::PlayQueue { station, .. }
                        if snapshot.live().is_some_and(|c| {
                            c.channel == *station
                                && c.playlist.is_some_and(|p| p.personal_queue)
                        }) =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::WatchChannel {
                        channel,
                        alone: false,
                    } if snapshot
                        .live()
                        .is_some_and(|c| c.channel == *channel) =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    // The hub admitted this exact device prompt. Invitations
                    // and JoinOwn still cannot turn into a live channel.
                    PartyRequest::AcceptDevice { host: None, .. }
                        if snapshot.live().is_some()
                            && self.private_channels
                            && snapshot.shared =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::AcceptDevice { host: None, .. }
                        if snapshot
                            .live()
                            .is_some_and(|l| l.playlist.is_some()) =>
                    {
                        self.view.browsing = false;
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::AcceptDevice { host: None, .. }
                    | PartyRequest::JoinOrder { .. }
                    | PartyRequest::Join { .. }
                    | PartyRequest::JoinOwn { .. }
                        if snapshot.live().is_none() =>
                    {
                        self.view.browsing = snapshot.media.is_none();
                        Self::load(&snapshot, out);
                    }
                    PartyRequest::Open { .. } if snapshot.media.is_none() => {
                        self.view.browsing = true;
                    }
                    PartyRequest::AcceptDevice {
                        host: Some(DeviceStart { target, .. }),
                        ..
                    }
                    | PartyRequest::Create { target, .. }
                        if Some(*target) == snapshot.target() => {}
                    PartyRequest::Resume { room }
                    | PartyRequest::Return { room, .. }
                        if *room == snapshot.room =>
                    {
                        // The counters of a room go on from what the server
                        // had stored, which can be a little less.
                        if self.restarted
                            && let Some(old) = &mut self.view.current
                        {
                            old.revision = 0;
                            old.sequence = 0;
                        }
                        if !self.update(&snapshot, true, out) {
                            return;
                        }
                        if std::mem::take(&mut self.restarted) {
                            out.restart = Some(PartyRestart::Kept);
                        }
                    }
                    _ => return,
                }
                self.view.joining = false;
                self.view.reconnecting = false;
                self.view.problem = None;
                self.view.rooms.clear();
                self.clear_publisher();
                self.view.current = Some(snapshot);
                self.pending = None;
                self.discovery = None;
                self.leaving = None;
                self.cancelling = None;
            }
            PartyEvent::Changed { snapshot }
                if !self.view.reconnecting && self.valid(&snapshot) =>
            {
                if self.update(&snapshot, false, out) {
                    self.view.current = Some(snapshot);
                }
            }
            PartyEvent::Left { room, reason } => {
                if self.leaving == Some(room) {
                    self.leaving = None;
                }
                if self.view.current.as_ref().is_some_and(|r| r.room == room) {
                    self.clear(reason, out);
                }
            }
            PartyEvent::Refused { request, problem } => {
                if self.route.is_some_and(|(id, _)| id == request) {
                    self.route = None;
                    self.view.routing = None;
                    self.view.problem = Some(problem);
                } else if self.pending.as_ref().is_some_and(|p| p.id == request)
                {
                    if self.restarted && problem == PartyProblem::Ended {
                        self.lose(out);
                    } else {
                        self.clear(Some(problem), out);
                    }
                } else if self.returning.is_some_and(|(id, _)| id == request) {
                    self.returning = None;
                    self.view.joining = false;
                    self.view.problem = Some(problem);
                } else if self.search.is_some_and(|(id, _)| id == request) {
                    self.view.searching = false;
                    self.search = None;
                    self.view.problem = Some(problem);
                } else if self.selection.is_some_and(|(id, _)| id == request) {
                    self.view.choosing = false;
                    self.selection = None;
                    self.view.problem = Some(problem);
                } else if self.control == Some(request)
                    || self.discovery == Some(request)
                {
                    self.view.problem = Some(problem);
                }
            }
            _ => {}
        }
    }

    pub fn step(&mut self, input: PartyInput, now: u64) -> PartyStep {
        let mut out = PartyStep::default();
        if self.pending.as_ref().is_some_and(|p| now >= p.until)
            || self
                .waiting_channel
                .as_ref()
                .is_some_and(|(_, until)| now >= *until)
        {
            let lost = self.restarted && self.view.current.is_some();
            self.withdraw(&mut out, now);
            self.clear(Some(PartyProblem::Disconnected), &mut out);
            if lost {
                out.effect = out.effect.filter(|e| *e == PartyEffect::Stop);
                out.restart = Some(PartyRestart::Lost);
                self.view.problem = None;
            }
        }
        match input {
            PartyInput::Place { start } => self.place = start,
            PartyInput::Welcome { boot, version } => {
                self.connected = true;
                let waiting = self.waiting_channel.take();
                let negotiated = version
                    .filter(|v| {
                        (1..=LISTED_VERSION).contains(v)
                            || *v == SCHEDULED_ROOM_VERSION
                    })
                    .unwrap_or(0);
                self.presence = negotiated >= PRESENCE_VERSION;
                self.private_channels = negotiated >= PRIVATE_CHANNEL_VERSION;
                self.orders = negotiated >= ORDER_VERSION;
                self.collections = negotiated >= LISTED_VERSION;
                self.programme_sharing = negotiated >= SCHEDULED_ROOM_VERSION;
                self.listening = negotiated >= LISTENING_VERSION;
                self.pulse = None;
                self.view.channels = negotiated >= CHANNEL_VERSION;
                if !self.view.channels {
                    self.clear_publisher();
                }
                self.devices = negotiated >= DEVICES_VERSION;
                self.view.available = negotiated >= 1;
                self.view.continuous = negotiated >= PARTY_VERSION;
                let start = self.place.take();
                let another = self.boot.is_some_and(|old| old != boot);
                // Only from this version on does a party outlast its server.
                let forgotten = another && negotiated < RETURN_VERSION;
                if another && !forgotten && self.view.current.is_some() {
                    self.restarted = true;
                }
                if forgotten
                    || !self.view.available
                    || (!self.collections
                        && (self
                            .view
                            .current
                            .as_ref()
                            .is_some_and(PartySnapshot::listed)
                            || self.pending.as_ref().is_some_and(|p| {
                                matches!(
                                    p.request,
                                    PartyRequest::ListCollection { .. }
                                        | PartyRequest::FindCollection { .. }
                                        | PartyRequest::JoinCollection { .. }
                                )
                            })))
                    || (!self.programme_sharing
                        && self.pending.as_ref().is_some_and(|p| {
                            matches!(
                                p.request,
                                PartyRequest::ShareProgramme { .. }
                            )
                        }))
                    || (!self.orders
                        && (self.pending.as_ref().is_some_and(|p| {
                            matches!(p.request, PartyRequest::ShareOrder { .. })
                        }) || self
                            .view
                            .current
                            .as_ref()
                            .is_some_and(|r| r.order().is_some())))
                    || (!self.listening
                        && (self.pending.as_ref().is_some_and(|p| {
                            matches!(p.request, PartyRequest::PlayQueue { .. })
                        }) || self.view.current.as_ref().is_some_and(
                            |r| r.live().is_some_and(|l| l.playlist.is_some()),
                        )))
                    || (!self.view.channels
                        && self.pending.as_ref().is_some_and(|p| {
                            matches!(
                                p.request,
                                PartyRequest::WatchChannel { .. }
                            )
                        }))
                {
                    self.leaving = None;
                    self.cancelling = None;
                    if forgotten
                        && self.view.available
                        && self.view.current.is_some()
                    {
                        self.lose(&mut out);
                    } else if self.view.current.is_some()
                        || self.pending.is_some()
                    {
                        self.clear(Some(PartyProblem::Ended), &mut out);
                    }
                }
                self.boot = Some(boot);
                if self.view.available {
                    if let Some(admission) = self.cancelling {
                        self.send(PartyRequest::Cancel { admission }, &mut out);
                    }
                    if let Some(room) = self.leaving {
                        self.send(PartyRequest::Leave { room }, &mut out);
                    }
                    // Say anew where this screen is, and not where it was
                    // when an earlier connection was lost.
                    if self.restarted {
                        self.pending = None;
                    }
                    if let Some(p) = &self.pending {
                        out.outgoing.push(ClientFrame::Intent {
                            id: p.id,
                            intent: Intent::Party {
                                request: p.request.clone(),
                            },
                        });
                    } else if let Some(snapshot) = &self.view.current {
                        let room = snapshot.room;
                        let request = if self.restarted {
                            PartyRequest::Return { room, start }
                        } else {
                            PartyRequest::Resume { room }
                        };
                        self.request(request, now, &mut out);
                    }
                }
                if let Some((mut request, until)) = waiting {
                    // Keep playing on the original device through a cold
                    // handshake. Rebase just this unsent request; retries of
                    // an admitted request must retain the original payload.
                    if let PartyRequest::PlayQueue {
                        playing: true,
                        position_us,
                        ..
                    } = &mut request
                    {
                        let sent_at = until.saturating_sub(CONNECTION_WAIT_US);
                        *position_us = position_us
                            .saturating_add(now.saturating_sub(sent_at));
                    }
                    self.view.joining = false;
                    self.request(request, now, &mut out);
                }
            }
            PartyInput::Prepare {
                prompt,
                accepting,
                occupied,
                session,
                start,
            } => {
                if self.devices && self.view.available {
                    let ticket = prompt.ticket;
                    let permitted = match prompt.local_request {
                        Some(request) => self
                            .route
                            .is_some_and(|(active, _)| active == request),
                        None => accepting && self.route.is_none(),
                    };
                    let ready = permitted
                        && self.view.current.is_none()
                        && self.pending.is_none()
                        && session.as_ref().map(DeviceSession::from)
                            == prompt.expected
                        && if prompt.hosting {
                            start.is_some_and(|s| {
                                prompt
                                    .expected
                                    .is_none_or(|e| e.item == s.target.item)
                            })
                        } else {
                            !occupied || prompt.expected.is_some()
                        };
                    if ready {
                        let host = if prompt.hosting { start } else { None };
                        self.request(
                            PartyRequest::AcceptDevice { ticket, host },
                            now,
                            &mut out,
                        );
                    } else {
                        self.send(
                            PartyRequest::DeclineDevice { ticket },
                            &mut out,
                        );
                    }
                }
            }
            PartyInput::Disconnected => {
                self.connected = false;
                self.restore_output = self.publishing();
                self.view.channels = false;
                self.view.channel_viewers = 0;
                // Routed admissions are link-bound. A fresh connection cannot
                // replay an offer against a different local player.
                self.route = None;
                self.view.routing = None;
                if self.pending.as_ref().is_some_and(|p| {
                    matches!(p.request, PartyRequest::AcceptDevice { .. })
                }) {
                    self.withdraw(&mut out, now);
                    self.clear(Some(PartyProblem::Disconnected), &mut out);
                }
                self.view.available = false;
                // The next connection asks for the seat anew.
                if self.view.current.is_some() {
                    self.pending = None;
                    self.view.joining = false;
                }
                if self.returning.take().is_some() {
                    self.view.joining = false;
                }
                self.reset_choices();
                self.view.rooms.clear();
                self.discovery = None;
                if let Some(room) = &self.view.current {
                    self.view.reconnecting = true;
                    // The control socket and this device's authorized stream
                    // have independent lifetimes. Suspend timing corrections,
                    // but let a running decoder consume its existing stream.
                    if !self.view.browsing && room.timeline.rate_ppm == 0 {
                        out.effect = Some(PartyEffect::Pause);
                    }
                }
            }
            PartyInput::PublishChannel { output } => {
                self.publish(output, now, &mut out)
            }
            PartyInput::CancelChannelStart => {
                if self.publishing() && self.output.is_none() {
                    if self.view.channels {
                        self.send(
                            PartyRequest::ChannelPlayback { output: None },
                            &mut out,
                        );
                    }
                    self.clear_publisher();
                }
            }
            PartyInput::Request { request } => {
                self.request(request, now, &mut out)
            }
            PartyInput::Received { event } => self.receive(event, &mut out),
            PartyInput::Withdraw => {
                self.withdraw(&mut out, now);
                self.clear(None, &mut out);
                out.effect = None;
            }
            PartyInput::Browse | PartyInput::Watch | PartyInput::Finished => {
                self.local_player(input, &mut out, now);
            }
            PartyInput::Tick => {
                if self.route.is_some_and(|(_, until)| now >= until) {
                    self.route = None;
                    self.view.routing = None;
                    self.view.problem = Some(PartyProblem::Disconnected);
                }
                if self.returning.is_some_and(|(_, until)| now >= until) {
                    self.local_player(PartyInput::Browse, &mut out, now);
                    self.view.problem = Some(PartyProblem::Disconnected);
                }
                if self.search.is_some_and(|(_, until)| now >= until)
                    || self.selection.is_some_and(|(_, until)| now >= until)
                {
                    self.reset_choices();
                    self.view.problem = Some(PartyProblem::Disconnected);
                }
            }
        }
        out.view = self.view.clone();
        out
    }
}
