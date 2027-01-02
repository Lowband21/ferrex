//! Remote projection and adapter over the ordinary application player.
pub mod controller;
mod link;
pub mod party;
mod restart;
pub(crate) use restart::{
    ongoing as server_restarts, synchronize as explain_wait,
};
mod surface;
use crate::domains::ui::channels::remote_playback as channel_playback;
use crate::{
    common::messages::DomainMessage,
    domains::{
        player::messages::PlayerMessage,
        ui::playback_ui::{PlaybackMessage, ordinary},
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeID, Media, MediaID, MovieID};
use ferrex_remote_core::{
    controller::remember_execution,
    follow::{self, Acquisition, Act, Lead},
    timeline::{self, ClockSync},
    wire::*,
};
use iced::Task;
pub use link::subscription;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
#[derive(Clone, Debug)]
pub enum Message {
    Transport {
        run: Uuid,
        message: Box<Message>,
    },
    Connected,
    Disconnected,
    /// The link's run ended, reporting why (D6).
    Ended(ferrex_player_api::api_client::StreamEnd),
    Wire {
        frame: ServerFrame,
        received: Instant,
    },
    Hydrated {
        command: Uuid,
        response: Result<
            ferrex_player_api::media_references::ReferenceHydrationResponse,
            String,
        >,
    },
    Tick,
    Party(Box<party::Input>),
    OpenController,
    CloseController,
    PlayOn {
        item: Item,
        from: From,
    },
    ChooseDevice(DeviceKey),
    Route(ferrex_remote_core::devices::DeviceRoute),
    ConfirmRoute,
    InspectDevice(DeviceKey),
    Playback(controller::PlaybackInput),
    MoveTo {
        to: DeviceKey,
        expected: ferrex_remote_core::devices::DeviceSession,
    },
    FollowSession(SessionId),
    CancelIntent,
    ConfirmIntent,
    ToggleOffline,
    OpenQueue,
    CloseQueue,
    QueuePage(u32),
    QueueJump(String),
    ProposedName(String),
    DeviceNameDraft {
        id: String,
        name: String,
    },
    SaveDeviceName(String),
    DeviceNameSaved {
        id: String,
        result: Result<String, String>,
    },
}
/// mpv applies seeks and rate changes within tens of milliseconds; measurement
/// replaces these seeds on the first move.
const DESKTOP_LEAD: Lead = Lead::seed(80_000, 60_000);
#[derive(Clone, Debug)]
struct SeriesContinuation {
    session: Session,
    target: Item,
    native: Option<ferrex_player_playback::contract::SessionGeneration>,
}
#[derive(Clone, Debug)]
struct SourceExitContinuation {
    command: Command,
    attempt: u64,
    native: Option<ferrex_player_playback::contract::SessionGeneration>,
    media: Option<MediaID>,
}
struct Pending {
    command: Command,
    applied: Instant,
    /// Follow only. Passthrough output stays audible during acquisition.
    acquisition: Option<Acquisition>,
    prepared: bool,
    channel_cleanup: Option<Uuid>,
    /// Original source Exit error retained while its native state is restored.
    source_error: Option<String>,
    previous_native:
        Option<ferrex_player_playback::contract::SessionGeneration>,
}
#[derive(Clone, Copy)]
struct SeekObservation {
    command: Uuid,
    generation: ferrex_player_playback::contract::SessionGeneration,
    sequence: u64,
}
pub struct Owner {
    run: Uuid,
    tx: mpsc::Sender<ClientFrame>,
    rx: Arc<Mutex<mpsc::Receiver<ClientFrame>>>,
    clock_start: Instant,
    clock: ClockSync,
    boot: Uuid,
    you: Option<DeviceKey>,
    roster: Option<Roster>,
    state: DeviceState,
    /// The state last sent; republication is judged against it.
    published: Option<DeviceState>,
    /// Published positions come from the envelope of recent samples.
    envelope: timeline::Envelope,
    template: Option<Session>,
    pending: Option<Pending>,
    seek_observation: Option<SeekObservation>,
    queue: VecDeque<Command>,
    completed: VecDeque<(Command, CommandResult)>,
    arrivals: BTreeMap<Uuid, (Instant, bool)>,
    loading_commands: BTreeSet<Uuid>,
    last_ping: Option<Instant>,
    last_sample_request: Option<Instant>,
    last_sample: Option<Instant>,
    linked: bool,
    discontinuity_at: Option<Instant>,
    /// Native latency learned on this output across moves.
    lead: Lead,
    /// Acquisition gain fade-in start; gain is 0 while muted for acquisition.
    fade: Option<Instant>,
    muted_output: bool,
    /// A finished acquisition stays with its follower so a re-sent Follow does not re-acquire.
    aligned: Option<(SessionId, Item, Acquisition)>,
    controller: controller::Controller,
    party: party::Party,
    restart: restart::Restart,
    proposed_name: String,
    continuation: Option<SeriesContinuation>,
    source_exit: Option<SourceExitContinuation>,
}
impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteOwner")
            .field("you", &self.you)
            .finish_non_exhaustive()
    }
}
impl Default for Owner {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel(64);
        Self {
            run: Uuid::new_v4(),
            tx,
            rx: Arc::new(Mutex::new(rx)),
            clock_start: Instant::now(),
            clock: ClockSync::default(),
            boot: Uuid::nil(),
            you: None,
            roster: None,
            state: DeviceState {
                name: Text::new(friendly_name()).unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
            published: None,
            envelope: timeline::Envelope::default(),
            template: None,
            pending: None,
            seek_observation: None,
            queue: VecDeque::new(),
            completed: VecDeque::new(),
            arrivals: BTreeMap::new(),
            loading_commands: BTreeSet::new(),
            last_ping: None,
            last_sample_request: None,
            last_sample: None,
            linked: false,
            discontinuity_at: None,
            lead: DESKTOP_LEAD,
            fade: None,
            muted_output: false,
            aligned: None,
            controller: controller::Controller::default(),
            party: party::Party::default(),
            restart: restart::Restart::default(),
            proposed_name: friendly_name(),
            continuation: None,
            source_exit: None,
        }
    }
}
impl Owner {
    fn expired(&self, command: &Command, now: Instant) -> bool {
        if matches!(
            command.body,
            CommandBody::Release { .. } | CommandBody::Discard { .. }
        ) {
            return false;
        }
        self.arrivals.get(&command.id).is_some_and(|(at, control)| {
            let seconds = if *control {
                5
            } else if self.loading_commands.contains(&command.id) {
                45
            } else {
                20
            };
            now.saturating_duration_since(*at) >= Duration::from_secs(seconds)
        })
    }
    fn us(&self, time: Instant) -> u64 {
        time.saturating_duration_since(self.clock_start).as_micros() as u64
    }
    fn send(&mut self, frame: ClientFrame) {
        if self.tx.try_send(frame).is_err() {
            // Replacing the subscription drops this socket and its queued traffic.
            self.run = Uuid::new_v4();
            self.linked = false;
        }
    }
    fn publish(&mut self) {
        self.published = Some(self.state.clone());
        self.send(ClientFrame::State(self.state.clone()));
    }
    fn finish(&mut self, command: Command, result: CommandResult) {
        log::debug!(
            "remote_result command={} ok={} local_us={}",
            command.id,
            result == CommandResult::Ok,
            self.us(Instant::now())
        );
        if !matches!(
            command.body,
            CommandBody::Release { .. } | CommandBody::Discard { .. }
        ) {
            remember_execution(&mut self.state, &command, &result);
        }
        self.publish(); // Always precedes Result on this one FIFO link.
        self.send(ClientFrame::Result {
            command: command.id,
            result: result.clone(),
        });
        self.completed.retain(|(old, _)| old.id != command.id);
        if self.completed.len() == 64 {
            self.completed.pop_front();
        }
        if !matches!(
            command.body,
            CommandBody::Release { .. }
                | CommandBody::Discard { .. }
                | CommandBody::Adopt { .. }
        ) {
            self.completed.push_back((command, result));
        }
    }
}
/// The connection lifecycle withdrew network actions. Fence queued socket
/// events and content reads, keeping the original party admission or seat.
pub(crate) fn stream_interrupted(state: &mut State) -> Task<DomainMessage> {
    state.remote.run = Uuid::new_v4();
    update(state, Message::Disconnected)
}

pub fn revoke(state: &mut State) -> Task<DomainMessage> {
    state.remote.state.accepts_remote_start = true;
    let task = Task::batch([party::revoke(state), cancel_unpromoted(state)]);
    state.remote.party = party::Party::default();
    state.remote.run = Uuid::new_v4();
    state.remote.linked = false;
    state.remote.you = None;
    state.remote.roster = None;
    state.remote.state.session = None;
    state.remote.state.last_intents = Limited::default();
    state.remote.template = None;
    state.remote.controller = controller::Controller::default();
    state.remote.continuation = None;
    state.remote.source_exit = None;
    task
}

pub fn observe_input(state: &mut State, input: &PlayerMessage) {
    if matches!(
        input,
        PlayerMessage::SeekTo(_)
            | PlayerMessage::SeekRelative(_)
            | PlayerMessage::SeekRelativeWithoutControls(_)
            | PlayerMessage::SeekRelease
            | PlayerMessage::Play
            | PlayerMessage::Pause
            | PlayerMessage::PlayPause
            | PlayerMessage::SetPlaybackSpeed(_)
    ) {
        state.remote.continuation = None;
        state.remote.source_exit = None;
        state.remote.discontinuity_at = Some(Instant::now());
        state.remote.envelope.reset();
    }
}

/// The playback reducer already retains the correlated native EOF snapshot.
/// A prepared follower must leave it there until ownership is accepted; it may
/// neither advance the queue independently nor lose its only terminal evidence.
pub fn defer_follower_eof(state: &State, input: &PlayerMessage) -> bool {
    let PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    } = input
    else {
        return false;
    };
    series_queue_follower(state)
        && retained_terminal_eof(state).is_some_and(|event| matches!(event,
            PlayerMessage::PlaybackEnded { attempt: a, generation: g, sequence: s }
                if a == *attempt && g == *generation && s == *sequence))
}
fn delivered_terminal_eof(state: &State) -> bool {
    use ferrex_player_playback::contract::{EndReason, PlaybackState};
    let player = &state.domains.player.state;
    player.playback_snapshot().is_some_and(|snapshot| {
        snapshot.generation == player.playback_generation
            && snapshot.state == PlaybackState::Ended
            && snapshot.end_reason == Some(EndReason::Eof)
            && player.delivered_eof
                == Some((player.playback_attempt, snapshot.generation))
            && state.remote.template.as_ref().is_some_and(|template| {
                template.channel.is_none()
                    && player.current_media_id.as_ref().map(|id| id.as_uuid())
                        == Some(&template.item.id)
            })
    })
}
fn retained_terminal_eof(state: &State) -> Option<PlayerMessage> {
    use ferrex_player_playback::contract::{EndReason, PlaybackState};
    let player = &state.domains.player.state;
    let (attempt, snapshot) = player.pending_eof.as_ref()?;
    let template = state.remote.template.as_ref()?;
    if *attempt != player.playback_attempt
        || snapshot.generation != player.playback_generation
        || snapshot.state != PlaybackState::Ended
        || snapshot.end_reason != Some(EndReason::Eof)
        || player.delivered_eof == Some((*attempt, snapshot.generation))
        || player.current_media_id.as_ref().map(|id| id.as_uuid())
            != Some(&template.item.id)
        || template.channel.is_some()
    {
        return None;
    }
    Some(PlayerMessage::PlaybackEnded {
        attempt: *attempt,
        generation: snapshot.generation,
        sequence: snapshot.last_sequence.map_or(0, |value| value.get()),
    })
}
/// Native EOF can replace the route before the next position sample. Resolve
/// only the exact seek whose post-dispatch terminal event reached its end.
pub fn observe_ended(state: &mut State, input: &PlayerMessage) {
    use ferrex_player_playback::contract::{EndReason, PlaybackState};
    let PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    } = input
    else {
        return;
    };
    let Some(observation) = state.remote.seek_observation else {
        return;
    };
    let Some(pending) = state.remote.pending.as_ref() else {
        return;
    };
    let CommandBody::Control {
        session,
        action: Action::Seek { item, us },
    } = &pending.command.body
    else {
        return;
    };
    let player = &state.domains.player.state;
    let Some((origin, snapshot)) = player.pending_eof.as_ref() else {
        return;
    };
    if observation.command != pending.command.id
        || observation.generation != *generation
        || *sequence <= observation.sequence
        || *attempt != player.playback_attempt
        || origin != attempt
        || snapshot.generation != *generation
        || snapshot.last_sequence.map_or(0, |value| value.get()) != *sequence
        || snapshot.state != PlaybackState::Ended
        || snapshot.end_reason != Some(EndReason::Eof)
        // Native EOF is authoritative even if duration is absent or overstated.
        // A seek aimed before this actual endpoint cannot borrow a later natural EOF.
        || Duration::from_micros(*us).saturating_add(Duration::from_millis(250))
            < snapshot.position
        || player.current_media_id.as_ref().map(|id| *id.as_uuid()).or_else(||crate::domains::ui::catalog::remote_item(state).map(|rendered|rendered.id)) != Some(*item)
        || !state.remote.template.as_ref().is_some_and(|current| {
            current.id == *session && current.item.id == *item
        })
    {
        return;
    }
    let pending = state.remote.pending.take().unwrap();
    state.remote.seek_observation = None;
    state.remote.finish(pending.command, CommandResult::Ok);
}

fn player(state: &mut State, message: PlayerMessage) -> Task<DomainMessage> {
    observe_input(state, &message);
    let update = crate::domains::player::update::update_player(state, message);
    let mut tasks = vec![update.task];
    for event in update.events {
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }
    Task::batch(tasks)
}
/// Acquisition gain on the native output only; the user's volume is untouched.
fn output_gain(state: &mut State, gain: f64) {
    state.remote.muted_output = gain < 1.0;
    if let Some(video) = state.domains.player.state.video_opt.as_mut() {
        video.set_output_gain(gain);
    }
}
fn restore_output(state: &mut State) {
    state.remote.fade = None;
    if state.remote.muted_output {
        output_gain(state, 1.0);
    }
}
fn finish_follow(state: &mut State, mut p: Pending) {
    if let (CommandBody::Follow { session, item, .. }, Some(acquisition)) =
        (&p.command.body, p.acquisition.take())
    {
        let measured = server_now(state)
            .and_then(|now| acquisition.measured_timeline(now));
        if let (Some(timeline), Some(native)) =
            (measured, state.remote.state.session.as_mut())
            && native.id == *session
        {
            native.timeline = timeline;
            if state.remote.you.is_some() {
                state.remote.publish();
            }
        }
        state.remote.aligned = Some((*session, item.clone(), acquisition));
    }
    state.remote.finish(p.command, CommandResult::Ok);
}
pub(crate) fn server_now(state: &State) -> Option<u64> {
    state
        .remote
        .clock
        .server_us(state.remote.us(Instant::now()))
}
/// Executes acquisition actions through ordinary player inputs; true when done.
fn apply_acts(
    state: &mut State,
    acts: impl IntoIterator<Item = Act>,
    tasks: &mut Vec<Task<DomainMessage>>,
) -> bool {
    let mut done = false;
    for act in acts {
        log::debug!("remote_follow_act {act:?}");
        match act {
            Act::Mute => {
                state.remote.fade = None;
                output_gain(state, 0.0);
            }
            Act::Unmute => state.remote.fade = Some(Instant::now()),
            Act::Seek { position_us } => tasks.push(player(
                state,
                PlayerMessage::SeekTo(Duration::from_micros(position_us)),
            )),
            Act::Play => tasks.push(player(state, PlayerMessage::Play)),
            Act::Pause => tasks.push(player(state, PlayerMessage::Pause)),
            Act::Rate { ppm } => tasks.push(player(
                state,
                PlayerMessage::SetPlaybackSpeed(f64::from(ppm) / 1_000_000.0),
            )),
            Act::Pace { ppm } => {
                let player = &mut state.domains.player.state;
                if let Some(video) = player.video_opt.as_mut() {
                    video.set_pace(ppm);
                }
            }
            Act::Done { .. } => done = true,
        }
    }
    done
}
fn cancel_loads(state: &mut State) -> Task<DomainMessage> {
    let mut tasks = Vec::new();
    let pending = state.remote.pending.take().map(|p| p.command);
    let queued = state.remote.queue.drain(..).collect::<Vec<_>>();
    for command in pending.into_iter().chain(queued) {
        if matches!(
            command.body,
            CommandBody::Load { .. }
                | CommandBody::LoadChannel { .. }
                | CommandBody::ExitChannel { .. }
        ) {
            let id = command.id;
            let channel = matches!(
                command.body,
                CommandBody::LoadChannel { .. }
                    | CommandBody::ExitChannel { .. }
            );
            state.remote.finish(
                command,
                CommandResult::Err {
                    detail: Text::new("Playback was closed on this device.")
                        .unwrap(),
                },
            );
            if channel {
                tasks.push(channel_playback::cancel(state, id));
            }
        }
    }
    Task::batch(tasks)
}
fn stop(state: &mut State) -> Task<DomainMessage> {
    let cancelled = cancel_loads(state);
    ordinary::cancel_pending(state);
    state.remote.aligned = None;
    restore_output(state);
    state.remote.template = None;
    state.remote.state.session = None;
    let stopped = player(state, PlayerMessage::Stop);
    Task::batch([cancelled, stopped])
}
fn cancel_unpromoted(state: &mut State) -> Task<DomainMessage> {
    let installed =
        state
            .remote
            .pending
            .as_ref()
            .is_some_and(|p| match &p.command.body {
                CommandBody::Load { .. } => p.prepared,
                CommandBody::LoadChannel { channel, .. } => {
                    channel_playback::descriptor(state)
                        .is_some_and(|(id, _, _)| id == channel.channel_id)
                        && state
                            .domains
                            .player
                            .state
                            .playback_snapshot()
                            .is_some_and(|s| {
                                Some(s.generation) != p.previous_native
                            })
                }
                _ => false,
            });
    if installed
        || state
            .remote
            .template
            .as_ref()
            .is_some_and(|s| s.role == Role::Follower)
    {
        stop(state)
    } else {
        cancel_loads(state)
    }
}

/// A channel cancellation must overtake the very Load it cancels, including
/// before its local Resume has installed a renderer or a remote template.
fn cancel_channel_loads(
    state: &mut State,
    exit: &Command,
) -> Option<Task<DomainMessage>> {
    let CommandBody::ExitChannel { session, channel } = &exit.body else {
        return None;
    };
    let (session, channel) = (*session, channel.channel_id);
    let matches = |command: &Command| {
        matches!(&command.body, CommandBody::LoadChannel { session: id, channel: target, .. }
            if *id == session && target.channel_id == channel && command.intent==exit.intent)
    };
    let mut cancelled = Vec::new();
    let installed = state.remote.pending.as_ref().is_some_and(|p| {
        matches(&p.command)
            && channel_playback::descriptor(state)
                .is_some_and(|(id, _, _)| id == channel)
            && state.domains.player.state.playback_snapshot().is_some_and(
                |native| Some(native.generation) != p.previous_native,
            )
    });
    if state
        .remote
        .pending
        .as_ref()
        .is_some_and(|p| matches(&p.command))
    {
        cancelled.push(state.remote.pending.take().unwrap().command);
    }
    let queued = std::mem::take(&mut state.remote.queue);
    for command in queued {
        if matches(&command) {
            cancelled.push(command);
        } else {
            state.remote.queue.push_back(command);
        }
    }
    if cancelled.is_empty() {
        return None;
    }
    let mut tasks = Vec::new();
    for command in cancelled {
        let id = command.id;
        state.remote.finish(
            command,
            CommandResult::Err {
                detail: Text::new("Playback was closed on this device.")
                    .unwrap(),
            },
        );
        tasks.push(channel_playback::cancel_and_exit(
            state, channel, id, exit.id,
        ));
    }
    if installed {
        // The matching Load replaced the previous native generation. B's quiet
        // cleanup revokes its server continuation; the adapter releases its output.
        restore_output(state);
        state.remote.aligned = None;
        state.remote.template = None;
        state.remote.state.session = None;
        tasks.push(player(state, PlayerMessage::ResetAfterStop));
    }
    Some(Task::batch(tasks))
}
/// Projection of the existing renderer role for C's ordinary queue controls.
pub fn series_queue_follower(state: &State) -> bool {
    state
        .remote
        .template
        .as_ref()
        .is_some_and(|s| s.role == Role::Follower && s.channel.is_none())
}

/// Whether another device plays the same session.
pub(crate) fn shared_output(state: &State) -> bool {
    state.remote.template.as_ref().is_some_and(|s| {
        s.role == Role::Follower
            || state.remote.roster.as_ref().is_some_and(|r| {
                r.devices
                    .iter()
                    .filter(|d| {
                        d.state
                            .session
                            .as_ref()
                            .is_some_and(|peer| peer.id == s.id)
                    })
                    .count()
                    > 1
            })
    })
}

/// Replays are local. A command still establishing ownership, an active
/// party or another renderer sharing this session precludes a detour.
pub(crate) fn standalone_output(state: &State) -> bool {
    state.remote.continuation.is_none() && local_output(state)
}

/// While the old renderer is still attached, only the accepted successor
/// can open a new file-bound viewing. Scene replay still waits for the
/// handoff to finish.
pub(crate) fn local_viewing(state: &State, media: MediaID) -> bool {
    local_output(state)
        && state.remote.continuation.as_ref().is_none_or(|next| {
            matches!(media, MediaID::Episode(id) if id.0 == next.target.id)
        })
}

/// A local automatic continuation can temporarily retain the old renderer
/// identity. It still yields to every remote owner and control transfer.
pub(crate) fn local_output(state: &State) -> bool {
    let remote = &state.remote;
    !party::active(state)
        && !party::admitting(state)
        && !controller::is_open(state)
        && remote.pending.is_none()
        && remote.source_exit.is_none()
        && remote.fade.is_none()
        && !remote.muted_output
        && !shared_output(state)
}
pub(crate) fn cancel_series_continuation(state: &mut State, target: MediaID) {
    if state
        .remote
        .continuation
        .as_ref()
        .is_some_and(|c| c.target.id == *target.as_uuid())
    {
        state.remote.continuation = None;
    }
}

/// C calls this only for its accepted series continuation with the existing attempt.
/// No local Play inherits this state: local_start clears it before admission.
pub fn begin_series_continuation(
    state: &mut State,
    target: MediaID,
    source_attempt: u64,
) -> bool {
    if state.domains.player.state.playback_attempt != source_attempt {
        return false;
    }
    let Some(session) = state.remote.template.clone() else {
        return true;
    };
    if session.role != Role::Leader || session.channel.is_some() {
        return false;
    }
    if state
        .domains
        .player
        .state
        .current_media_id
        .is_none_or(|id| *id.as_uuid() != session.item.id)
    {
        return false;
    }
    state.remote.continuation = Some(SeriesContinuation {
        session,
        target: Item {
            id: *target.as_uuid(),
            kind: Kind::Video,
        },
        native: state
            .domains
            .player
            .state
            .playback_snapshot()
            .map(|s| s.generation),
    });
    true
}
/// Private output stays local. Retire its transient identity immediately on
/// stop, including when a pending seek would otherwise retain the session.
pub(crate) fn catalog_output(state: &mut State, playing: bool) {
    let remote = &mut state.remote;
    if remote.state.accepts_remote_start != playing {
        return;
    }
    remote.state.accepts_remote_start = !playing;
    remote.state.session = None;
    remote.template = None;
    remote.seek_observation = None;
    if remote.linked && remote.you.is_some() {
        remote.publish();
        if let Some(p) = remote.pending.take() {
            remote.finish(
                p.command,
                CommandResult::Err {
                    detail: Text::new("Playback changed").unwrap(),
                },
            );
        }
        while let Some(command) = remote.queue.pop_front() {
            remote.finish(
                command,
                CommandResult::Err {
                    detail: Text::new("Playback changed").unwrap(),
                },
            );
        }
    }
}

/// Local source selection uses the ordinary cancellation path before its new start.
pub fn local_start(state: &mut State) -> Task<DomainMessage> {
    let party = party::exit_player(state, false);
    state.remote.continuation = None;
    state.remote.source_exit = None;
    let task = cancel_unpromoted(state);
    state.remote.template = None;
    Task::batch([party, task])
}
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Party(input) => party::update(state, *input),
        message @ (Message::OpenController
        | Message::CloseController
        | Message::PlayOn { .. }
        | Message::ChooseDevice(_)
        | Message::Route(_)
        | Message::ConfirmRoute
        | Message::InspectDevice(_)
        | Message::Playback(_)
        | Message::MoveTo { .. }
        | Message::FollowSession(_)
        | Message::CancelIntent
        | Message::ConfirmIntent
        | Message::ToggleOffline
        | Message::OpenQueue
        | Message::CloseQueue
        | Message::QueuePage(_)
        | Message::QueueJump(_)
        | Message::ProposedName(_)
        | Message::DeviceNameDraft { .. }
        | Message::SaveDeviceName(_)
        | Message::DeviceNameSaved { .. }) => {
            controller::update(state, message)
        }
        Message::Transport { run, message } => {
            if run == state.remote.run && state.is_authenticated {
                update(state, *message)
            } else {
                Task::none()
            }
        }
        Message::Connected => {
            let task = Task::batch([
                party::disconnect(state),
                cancel_unpromoted(state),
            ]);
            state.remote.linked = true;
            // DeviceKey survives a transient socket loss. Account revocation
            // clears it together with the controller outbox in revoke().
            state.remote.roster = None;
            state.remote.last_ping = None;
            // Installed phones recognize "tv" as an output class. Device
            // approval identifies the operating system separately.
            let platform = if crate::WEBOS { "tv" } else { "desktop" };
            let hello = Hello {
                protocol: PROTOCOL,
                party_version: Some(
                    ferrex_remote_core::party::SCHEDULED_ROOM_VERSION,
                ),
                run: state.remote.run,
                roles: Limited::new(vec![
                    LinkRole::Output,
                    LinkRole::Controller,
                ])
                .unwrap(),
                platform: Text::new(platform).unwrap(),
                caps: Caps {
                    video: true,
                    audio: false,
                },
                state: state.remote.state.clone(),
            };
            state.remote.published = Some(state.remote.state.clone());
            state.remote.send(ClientFrame::Hello(hello));
            task
        }
        Message::Disconnected => {
            state.remote.linked = false;
            state.remote.roster = None;
            Task::batch([party::disconnect(state), cancel_unpromoted(state)])
        }
        Message::Ended(end) => Task::done(DomainMessage::Connection(
            crate::connection::Message::StreamEnded {
                stream: crate::connection::Stream::Remote,
                end,
            },
        )),
        Message::Wire { frame, received } => match frame {
            ServerFrame::Welcome {
                you,
                boot_id,
                party_version,
                ..
            } => {
                let task = cancel_unpromoted(state);
                if state.remote.you != Some(you) || state.remote.boot != boot_id
                {
                    controller::clear_sources(state);
                }
                state.remote.you = Some(you);
                state.remote.boot = boot_id;
                state.remote.clock.reset(boot_id);
                state.remote.roster = None;

                state.remote.last_ping = Some(Instant::now());
                let c0 = state.remote.us(Instant::now());
                state.remote.send(ClientFrame::Ping {
                    c0,
                    rtt_us: self::rtt(&state.remote),
                });
                restart::welcomed(state);
                Task::batch([
                    task,
                    party::welcome(state, boot_id, party_version),
                ])
            }
            ServerFrame::Pong { c0, s1, s2 } => {
                let c3 = state.remote.us(received);
                state
                    .remote
                    .clock
                    .observe(state.remote.boot, c0, s1, s2, c3);
                Task::none()
            }
            ServerFrame::Party(event) => party::receive(state, event),
            ServerFrame::Roster(roster) => {
                // The native clients use RosterStore. Enforce its boot and
                // revision checks here too before resolving a control target.
                if state.remote.you.is_none()
                    || roster.boot_id != state.remote.boot
                    || state
                        .remote
                        .roster
                        .as_ref()
                        .is_some_and(|prior| roster.rev <= prior.rev)
                {
                    return Task::none();
                }
                channel_playback::set_device_names(
                    state,
                    roster.devices.iter().map(|device| {
                        (
                            device.key.client_device_id,
                            device
                                .display_name
                                .as_ref()
                                .unwrap_or(&device.state.name)
                                .as_str()
                                .to_owned(),
                        )
                    }),
                );
                state.remote.roster = Some(roster);
                controller::refresh_sources(state);
                Task::none()
            }
            ServerFrame::Command(command) => {
                log::debug!(
                    "remote_command id={} body={:?}",
                    command.id,
                    command.body
                );
                if !state.remote.arrivals.contains_key(&command.id) {
                    if state.remote.arrivals.len() >= 256 {
                        if let Some(key) = state
                            .remote
                            .arrivals
                            .iter()
                            .filter(|(id, _)| {
                                state
                                    .remote
                                    .pending
                                    .as_ref()
                                    .is_none_or(|p| p.command.id != **id)
                                    && !state
                                        .remote
                                        .queue
                                        .iter()
                                        .any(|c| c.id == **id)
                            })
                            .min_by_key(|(_, at)| at.0)
                            .map(|(key, _)| *key)
                        {
                            state.remote.arrivals.remove(&key);
                            state.remote.loading_commands.remove(&key);
                        }
                    }
                    state.remote.arrivals.insert(
                        command.id,
                        (
                            Instant::now(),
                            matches!(
                                command.body,
                                CommandBody::Control { .. }
                                    | CommandBody::Volume { .. }
                            ),
                        ),
                    );
                }
                if let Some((_, result)) =
                    state.remote.completed.iter().find(|(old, _)| {
                        old.id == command.id
                            && (!matches!(
                                command.body,
                                CommandBody::Follow { .. }
                            ) || *old == command)
                    })
                {
                    let result = result.clone();
                    state.remote.publish();
                    state.remote.send(ClientFrame::Result {
                        command: command.id,
                        result,
                    });
                    return Task::none();
                }
                if state.remote.expired(&command, Instant::now())
                    && !matches!(command.body, CommandBody::Adopt { .. })
                {
                    state.remote.finish(
                        command,
                        CommandResult::Err {
                            detail: Text::new("Playback request timed out.")
                                .unwrap(),
                        },
                    );
                    return Task::none();
                }
                if state.remote.pending.as_ref().is_some_and(|p| {
                    p.command.id == command.id
                        && (!matches!(command.body, CommandBody::Follow { .. })
                            || p.command == command)
                }) || state.remote.queue.iter().any(|c| *c == command)
                {
                    return Task::none();
                }
                if matches!(
                    command.body,
                    CommandBody::Discard { .. }
                        | CommandBody::Follow { .. }
                        | CommandBody::Adopt { .. }
                        | CommandBody::Release { .. }
                ) || (matches!(&command.body,CommandBody::ExitChannel{session,channel} if state.remote.pending.as_ref().is_some_and(|p|matches!(&p.command.body,CommandBody::LoadChannel{session:load,channel:target,..} if load==session && target.channel_id==channel.channel_id && p.command.intent==command.intent)) || command.intent.is_some_and(|key|command.id==command_id(state.remote.boot,key,b"cancel-channel"))))
                    || (matches!(command.body, CommandBody::Control { .. })
                        && state.remote.pending.as_ref().is_some_and(|p| {
                            matches!(p.command.body, CommandBody::Follow { .. })
                        }))
                {
                    return execute(state, command);
                }
                if state.remote.pending.is_none() {
                    execute(state, command)
                } else if state.remote.queue.len() < 64 {
                    state.remote.queue.push_back(command);
                    Task::none()
                } else {
                    state.remote.run = Uuid::new_v4();
                    cancel_unpromoted(state)
                }
            }
            ServerFrame::Error { code } => {
                state.remote.linked = false;
                if code == ErrorCode::ServerRestarting {
                    restart::begun(state);
                }
                Task::batch([
                    party::disconnect(state),
                    cancel_unpromoted(state),
                ])
            }
            ServerFrame::IntentStatus { id, status } => {
                controller::status(state, id, status);
                Task::none()
            }
        },
        Message::Hydrated { command, response } => {
            if !state
                .remote
                .pending
                .as_ref()
                .is_some_and(|p| p.command.id == command)
            {
                return Task::none();
            }
            match response {
                Ok(response) => {
                    let mut selected = None;
                    for item in response.items {
                        if let Some((media, library)) =
                            item.media.zip(item.library_id)
                        {
                            let id = item.media_id;
                            if state
                                .domains
                                .library
                                .state
                                .repo_accessor
                                .upsert(media, &library)
                                .is_ok()
                            {
                                selected = Some(id);
                            }
                        }
                    }
                    if let Some(id) = selected {
                        start_ordinary(state, id)
                    } else {
                        fail(state, "This item is not available to play.")
                    }
                }
                Err(detail) => fail(state, &detail),
            }
        }
        Message::Tick => tick(state),
    }
}
fn fail(state: &mut State, detail: &str) -> Task<DomainMessage> {
    let Some(pending) = state.remote.pending.take() else {
        return Task::none();
    };
    let channel_command = matches!(
        pending.command.body,
        CommandBody::LoadChannel { .. } | CommandBody::ExitChannel { .. }
    );
    let installed = match &pending.command.body {
        CommandBody::LoadChannel {
            session, channel, ..
        } => {
            state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session
                    && s.channel
                        .as_ref()
                        .is_some_and(|c| c.channel_id == channel.channel_id)
            }) && state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|s| Some(s.generation) != pending.previous_native)
        }
        _ => false,
    };
    let id = pending.command.id;
    state.remote.finish(
        pending.command,
        CommandResult::Err {
            detail: Text::new(detail.chars().take(256).collect::<String>())
                .unwrap(),
        },
    );
    let cancelled = if channel_command {
        channel_playback::cancel(state, id)
    } else {
        Task::none()
    };
    let stopped = if installed { stop(state) } else { Task::none() };
    Task::batch([cancelled, stopped])
}
/// Apply incoming semantic choices only to the media/session they belong to.
/// Automatic selections stay automatic so the destination can use its own output.
pub(crate) fn incoming_track_intent(
    state: &State,
) -> Option<ferrex_player_playback::contract::TrackPreferenceIntent> {
    let current = state.domains.player.state.current_media_id?;
    let intent = state.remote.pending.as_ref().and_then(|pending| {
        match &pending.command.body {
            CommandBody::Load {
                item, track_intent, ..
            } if item.id == *current.as_uuid() => track_intent.as_ref(),
            CommandBody::LoadChannel {
                channel,
                track_intent,
                ..
            } if channel_playback::descriptor(state)
                .is_some_and(|(id, _, _)| id == channel.channel_id) =>
            {
                track_intent.as_ref()
            }
            _ => None,
        }
    })?;
    use ferrex_core::api::types::playback_defaults::SubtitleMode as Local;
    Some(ferrex_player_playback::contract::TrackPreferenceIntent {
        subtitle_mode: match intent.subtitle_mode {
            SubtitleMode::Auto => Local::Auto,
            SubtitleMode::On => Local::On,
            SubtitleMode::Off => Local::Off,
        },
        audio_language: intent.audio_language.clone(),
        subtitle_language: intent.subtitle_language.clone(),
        ..Default::default()
    })
}

fn outgoing_track_intent(state: &State) -> Option<TrackIntent> {
    let intent = state.domains.player.state.playback_track_intent()?;
    use ferrex_core::api::types::playback_defaults::SubtitleMode as Local;
    Some(TrackIntent {
        subtitle_mode: match intent.subtitle_mode {
            Local::Auto => SubtitleMode::Auto,
            Local::On => SubtitleMode::On,
            Local::Off => SubtitleMode::Off,
        },
        audio_language: intent.audio_language,
        subtitle_language: intent.subtitle_language,
    })
}

fn load_template(command: &Command, boot: Uuid) -> Option<Session> {
    let CommandBody::Load {
        session,
        owner_rev,
        item,
        from,
        role,
        queue,
        track_intent,
        ..
    } = &command.body
    else {
        return None;
    };
    let position_us = match from {
        From::Start => 0,
        From::At { us } => *us,
    };
    Some(Session {
        control_only: false,
        track_intent: track_intent.clone(),
        id: *session,
        owner_rev: *owner_rev,
        item: item.clone(),
        rendering: Rendering::Loading,
        role: *role,
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 0,
            position_us,
            rate_ppm: 0,
        },
        queue: queue.clone(),
        outputs: Limited::default(),
        members: Limited::default(),
        duration_us: None,
        channel: None,
    })
}
fn start_ordinary(state: &mut State, id: MediaID) -> Task<DomainMessage> {
    let Some(p) = state.remote.pending.as_ref() else {
        return Task::none();
    };
    let CommandBody::Load { from, start, .. } = &p.command.body else {
        return Task::none();
    };
    let position = match from {
        From::Start => 0.0,
        From::At { us } => *us as f32 / 1_000_000.0,
    };
    let start_paused = *start != Start::Playing;
    // This is dispatch to the same ordinary entry, not native readiness.
    let previous_native = state
        .domains
        .player
        .state
        .playback_snapshot()
        .map(|s| s.generation);
    let pending = state.remote.pending.as_mut().unwrap();
    pending.previous_native = previous_native;
    pending.prepared = true;
    let result = crate::domains::ui::playback_ui::update::start(
        state,
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused,
        },
        crate::domains::ui::playback_ui::Starter::Device,
    );
    Task::batch([result.task])
}

/// Whether another device still waits for this screen to open `id`.
pub(crate) fn opening(state: &State, id: MediaID) -> bool {
    state.remote.pending.as_ref().is_some_and(|p| {
        p.prepared
            && matches!(&p.command.body, CommandBody::Load { item, .. }
                if item.id == *id.as_uuid())
    })
}
fn execute(state: &mut State, command: Command) -> Task<DomainMessage> {
    crate::domains::player::story::release_for_control(state);
    if crate::domains::ui::catalog::plays(state)
        && !matches!(
            &command.body,
            CommandBody::Control {
                action: Action::Play | Action::Pause | Action::Seek { .. },
                ..
            } | CommandBody::Volume { .. }
        )
    {
        state.remote.finish(
            command,
            CommandResult::Err {
                detail: Text::new("End playback on this device first.")
                    .unwrap(),
            },
        );
        return Task::none();
    }

    match &command.body {
        CommandBody::ExitChannel { session, channel } => {
            let is_cleanup = command.intent.is_some_and(|key| {
                command.id
                    == command_id(state.remote.boot, key, b"cancel-channel")
            });
            let same_load = |old: &Command| matches!(&old.body,CommandBody::LoadChannel{session:old_session,channel:old_channel,..} if old_session==session && old_channel.channel_id==channel.channel_id && old.intent==command.intent);
            let queued_only = state.remote.queue.iter().any(same_load)
                && !state
                    .remote
                    .pending
                    .as_ref()
                    .is_some_and(|p| same_load(&p.command))
                && !state
                    .remote
                    .completed
                    .iter()
                    .any(|(old, _)| same_load(old));
            let original = state
                .remote
                .pending
                .as_ref()
                .map(|p| &p.command)
                .filter(|old| same_load(old))
                .cloned()
                .or_else(|| {
                    state
                        .remote
                        .queue
                        .iter()
                        .find(|old| same_load(old))
                        .cloned()
                })
                .or_else(|| {
                    state
                        .remote
                        .completed
                        .iter()
                        .rev()
                        .find(|(old, _)| same_load(old))
                        .map(|(old, _)| old.clone())
                });
            let source = state
                .remote
                .source_exit
                .as_ref()
                .is_some_and(|exit| exit.command.intent == command.intent);
            let original_id = original.as_ref().map(|c| c.id).or_else(|| {
                command.intent.map(|key| {
                    command_id(
                        state.remote.boot,
                        key,
                        if source {
                            b"restore-channel"
                        } else {
                            b"load-channel"
                        },
                    )
                })
            });
            let retired = cancel_channel_loads(state, &command);
            if is_cleanup {
                if source {
                    state.remote.source_exit = None;
                }
                if original.is_none()
                    && let Some(id) = original_id
                {
                    let mut tombstone = command.clone();
                    tombstone.id = id;
                    state.remote.finish(
                        tombstone,
                        CommandResult::Err {
                            detail: Text::new(
                                "Playback was closed on this device.",
                            )
                            .unwrap(),
                        },
                    );
                }
            }
            if is_cleanup || retired.is_some() {
                if queued_only {
                    state.remote.finish(command, CommandResult::Ok);
                    return retired.unwrap_or_else(Task::none);
                }
                let Some(original_id) = original_id else {
                    // An actual never-dispatched queued Load can be retired locally.
                    state.remote.finish(command, CommandResult::Ok);
                    return retired.unwrap_or_else(Task::none);
                };
                let channel_id = channel.channel_id;
                let cleanup = channel_playback::cancel_and_exit(
                    state,
                    channel_id,
                    original_id,
                    command.id,
                );
                if state.remote.pending.is_some() {
                    state.remote.finish(command,CommandResult::Err { detail: Text::new("A newer playback request superseded this move.").unwrap() });
                    return Task::batch(
                        retired.into_iter().chain(std::iter::once(cleanup)),
                    );
                }
                state.remote.pending = Some(Pending {
                    command,
                    applied: Instant::now(),
                    acquisition: None,
                    prepared: false,
                    channel_cleanup: Some(original_id),
                    source_error: None,
                    previous_native: None,
                });
                return Task::batch(
                    retired.into_iter().chain(std::iter::once(cleanup)),
                );
            }
            if !state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session
                    && s.channel
                        .as_ref()
                        .is_some_and(|c| c.channel_id == channel.channel_id)
            }) {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Channel playback changed.").unwrap(),
                    },
                );
                return Task::none();
            }
            let channel_id = channel.channel_id;
            let id = command.id;
            state.remote.source_exit = Some(SourceExitContinuation {
                command: command.clone(),
                attempt: state.domains.player.state.playback_attempt,
                native: state
                    .domains
                    .player
                    .state
                    .playback_snapshot()
                    .map(|s| s.generation),
                media: state.domains.player.state.current_media_id,
            });
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            channel_playback::exit(state, channel_id, id)
        }

        CommandBody::LoadChannel {
            session,
            channel,
            start,
            ..
        } => {
            let recovery = command.intent.is_some_and(|key| {
                command.id
                    == command_id(state.remote.boot, key, b"restore-channel")
            });
            if recovery {
                let current=state.remote.source_exit.as_ref().is_some_and(|exit|
                    exit.command.intent==command.intent && matches!(&exit.command.body,CommandBody::ExitChannel{session:source,channel:original} if source==session&&original==channel)
                    && state.domains.player.state.playback_attempt==exit.attempt && state.domains.player.state.current_media_id==exit.media
                    && state.domains.player.state.current_media_id.is_none()
                    && state.domains.player.state.playback_snapshot().map(|s|s.generation)==exit.native);
                if !current {
                    state.remote.finish(
                        command,
                        CommandResult::Err {
                            detail: Text::new(
                                "Playback changed on the original device.",
                            )
                            .unwrap(),
                        },
                    );
                    return Task::none();
                }
            } else {
                state.remote.source_exit = None;
            }
            if *start == Start::Prepare {
                state.remote.finish(command,CommandResult::Err{detail:Text::new("Channel handoff cannot prepare an ordinary follower.").unwrap()});
                return Task::none();
            }
            let channel_id = channel.channel_id;
            let personal = channel.kind == ChannelKind::Personal;
            let start_paused = *start == Start::Paused;
            let command_id = command.id;
            let previous_native = state
                .domains
                .player
                .state
                .playback_snapshot()
                .map(|s| s.generation);
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native,
            });
            channel_playback::resume(
                state,
                channel_id,
                personal,
                start_paused,
                command_id,
            )
        }
        CommandBody::Load {
            session,
            owner_rev,
            item,
            start,
            ..
        } => {
            if state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session
                    && s.role == Role::Leader
                    && (s.owner_rev > *owner_rev
                        || (*start == Start::Prepare
                            && s.owner_rev >= *owner_rev))
            }) {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback changed").unwrap(),
                    },
                );
                return Task::none();
            }
            // Hydrate first. The ordinary start entry owns cancellation and
            // replacement; a remote-only Stop here races its deferred reset.
            let id = item.id;
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            let ids =
                [MediaID::Movie(MovieID(id)), MediaID::Episode(EpisodeID(id))];
            if let Some(id) = ids.into_iter().find(|id| {
                matches!(
                    state.domains.ui.state.repo_accessor.get(id),
                    Ok(Media::Movie(_) | Media::Episode(_))
                )
            }) {
                return start_ordinary(state, id);
            }
            let Some(authority) = state.content_access.clone() else {
                return fail(state, "Content access is unavailable.");
            };
            let request = ferrex_player_api::media_references::ReferenceHydrationRequest { request_id: Uuid::new_v4(), authority, media_ids: ids.to_vec() };
            let read =
                state.api_service.hydrate_media_references(request.clone());
            let command = state.remote.pending.as_ref().unwrap().command.id;
            let run = state.remote.run;
            Task::perform(
                async move {
                    let response = read.await.map_err(|e| e.to_string())?;
                    request
                        .validate_response(&response)
                        .map_err(|e| e.to_string())?;
                    Ok(response)
                },
                move |response| {
                    DomainMessage::Remote(Message::Transport {
                        run,
                        message: Box::new(Message::Hydrated {
                            command,
                            response,
                        }),
                    })
                },
            )
        }
        CommandBody::Discard { session, item } => {
            let matches = state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session && s.item == *item && s.role == Role::Follower
            });
            let task = if matches { stop(state) } else { Task::none() };
            state.remote.finish(command, CommandResult::Ok);
            task
        }
        CommandBody::Release { session, below_rev } => {
            let matches =
                state.remote.template.as_ref().is_some_and(|s| {
                    s.id == *session && s.owner_rev < *below_rev
                });
            let task = if matches { stop(state) } else { Task::none() };
            state.remote.finish(command, CommandResult::Ok);
            task
        }
        CommandBody::Adopt {
            session,
            owner_rev,
            item,
        } => {
            let terminal_eof = retained_terminal_eof(state);
            let terminal_proof =
                terminal_eof.is_some() || delivered_terminal_eof(state);
            if !state
                .remote
                .state
                .session
                .as_ref()
                .is_some_and(|s| s.id == *session && s.item == *item)
                || (state.remote.pending.as_ref().is_some_and(|p| {
                    matches!(p.command.body, CommandBody::Load { .. })
                }) && state.remote.state.session.as_ref().is_none_or(|s| {
                    !matches!(
                        s.rendering,
                        Rendering::Playing | Rendering::Paused
                    )
                }) && !terminal_proof)
            {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new(
                            "Ordinary preparation is not ready for promotion.",
                        )
                        .unwrap(),
                    },
                );
                return Task::none();
            }
            if let Some(s) = state.remote.template.as_mut().filter(|s| {
                s.id == *session && s.item == *item && s.owner_rev <= *owner_rev
            }) {
                s.owner_rev = *owner_rev;
                s.role = Role::Leader;
            } else {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback changed").unwrap(),
                    },
                );
                return Task::none();
            }
            restore_output(state);
            if terminal_proof {
                // Acceptance changes logical ownership, not native playback.
                // Keep the actual terminal rendering and acknowledge this Adopt
                // before EOF may replace the item/route. The retained reducer
                // event is consumed exactly once by its newly accepted owner.
                if let Some(report) = state.remote.state.session.as_mut() {
                    report.owner_rev = *owner_rev;
                    report.role = Role::Leader;
                    // Same conservative terminal mapping as the native sampler;
                    // EOF does not invent a playing or paused native frame.
                    report.rendering = Rendering::Buffering;
                    report.timeline.rate_ppm = 0;
                }
                state.remote.pending = None;
                state.remote.finish(command, CommandResult::Ok);
                return terminal_eof
                    .map_or_else(Task::none, |eof| player(state, eof));
            }
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            Task::none()
        }
        CommandBody::Follow {
            session,
            item,
            timeline,
        } => {
            if !state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session && s.item == *item && s.role == Role::Follower
            }) {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback changed").unwrap(),
                    },
                );
                return Task::none();
            }
            // A refresh of the same leader keeps acquisition progress; an
            // equivalent timeline keeps a finished acquisition finished.
            let previous = state
                .remote
                .pending
                .take()
                .filter(|p| {
                    matches!(&p.command.body, CommandBody::Follow { session: s, item: i, .. } if s == session && i == item)
                })
                .and_then(|p| p.acquisition)
                .or_else(|| {
                    state
                        .remote
                        .aligned
                        .take()
                        .filter(|(s, i, _)| s == session && i == item)
                        .map(|(_, _, a)| a)
                });
            let acquisition = match (previous, server_now(state)) {
                (Some(mut acquisition), Some(now))
                    if acquisition.leader().clock_id == timeline.clock_id =>
                {
                    acquisition.retarget(*timeline, now);
                    Some(acquisition)
                }
                _ => None,
            };
            if let Some(done) = acquisition.as_ref().filter(|a| a.is_done()) {
                state.remote.aligned =
                    Some((*session, item.clone(), done.clone()));
                state.remote.finish(command, CommandResult::Ok);
                return Task::none();
            }
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            Task::none()
        }
        CommandBody::Control {
            session,
            action: Action::Next { from_item },
        } => {
            let Some(current) = state
                .remote
                .template
                .clone()
                .filter(|s| s.id == *session && s.item.id == *from_item)
            else {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback changed").unwrap(),
                    },
                );
                return Task::none();
            };
            if current.channel.is_some() {
                state.remote.pending = Some(Pending {
                    command,
                    applied: Instant::now(),
                    acquisition: None,
                    prepared: false,
                    channel_cleanup: None,
                    source_error: None,
                    previous_native: None,
                });
                return player(state, PlayerMessage::NextEpisode);
            }
            let Some(item) = current.queue.first().cloned() else {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("There is no next item.").unwrap(),
                    },
                );
                return Task::none();
            };
            let body = CommandBody::Load {
                track_intent: None,
                session: current.id,
                owner_rev: current.owner_rev,
                item,
                from: From::Start,
                start: Start::Playing,
                queue: Limited::new(
                    current.queue.iter().skip(1).cloned().collect(),
                )
                .unwrap(),
                role: current.role,
                leader: None,
                timeline: None,
            };
            execute(state, Command { body, ..command })
        }
        CommandBody::Control { session, action } => {
            if !state.remote.template.as_ref().is_some_and(|s| {
                s.id == *session
                    && match action {
                        Action::Seek { item, .. } => s.item.id == *item,
                        _ => true,
                    }
            }) {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback changed").unwrap(),
                    },
                );
                return Task::none();
            }
            let correction =
                state.remote.pending.as_ref().and_then(|p| {
                    match &p.command.body {
                        CommandBody::Follow { timeline, .. } => Some(
                            timeline.rate_ppm.max(1_000_000) as f64
                                / 1_000_000.0,
                        ),
                        _ => None,
                    }
                });
            let rate_task = correction.map(|rate| {
                player(state, PlayerMessage::SetPlaybackSpeed(rate))
            });
            let input = match action {
                Action::Play => PlayerMessage::Play,
                Action::Pause => PlayerMessage::Pause,
                Action::Seek { us, .. } => {
                    PlayerMessage::SeekTo(Duration::from_micros(*us))
                }
                Action::Next { .. } => PlayerMessage::NextEpisode,
            };
            state.remote.seek_observation =
                matches!(action, Action::Seek { .. })
                    .then(|| {
                        state.domains.player.state.playback_snapshot().map(
                            |snapshot| SeekObservation {
                                command: command.id,
                                generation: snapshot.generation,
                                sequence: snapshot
                                    .last_sequence
                                    .map_or(0, |sequence| sequence.get()),
                            },
                        )
                    })
                    .flatten();
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            let input = player(state, input);
            Task::batch(rate_task.into_iter().chain(std::iter::once(input)))
        }
        CommandBody::Volume { ppm } => {
            let task = player(
                state,
                PlayerMessage::SetVolume(*ppm as f64 / 1_000_000.0),
            );
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            task
        }
        CommandBody::QueueNext { item, .. } => {
            if let Some(s) = state.remote.template.as_mut() {
                let mut queue = s.queue.to_vec();
                if queue.len() < 64 {
                    queue.push(item.clone());
                    s.queue = Limited::new(queue).unwrap();
                }
            }
            state.remote.finish(command, CommandResult::Ok);
            Task::none()
        }
    }
}
/// A no-effect source Exit can still have paused its native renderer. B owns
/// that captured setter/continuation; D retains the original command and bound
/// until the matching native result is factual, or human input supersedes it.
fn source_failure(state: &mut State, detail: String) -> Task<DomainMessage> {
    use crate::domains::ui::channels::playback_bridge::personal::SourceRestoreStatus;
    let source = state.remote.pending.as_ref().is_some_and(|p| {
        p.channel_cleanup.is_none()
            && matches!(p.command.body, CommandBody::ExitChannel { .. })
            && p.command.intent.is_some_and(|key| {
                p.command.id
                    == command_id(state.remote.boot, key, b"exit-channel")
            })
            && !state.remote.expired(&p.command, Instant::now())
            && state
                .remote
                .source_exit
                .as_ref()
                .is_some_and(|exit| exit.command.id == p.command.id)
    });
    if source {
        let id = state.remote.pending.as_ref().unwrap().command.id;
        let admitted = Instant::now();
        let status = channel_playback::restore_no_effect(state, id);
        if let SourceRestoreStatus::Pending(expected)
        | SourceRestoreStatus::Restored(expected) = &status
        {
            let pending = state.remote.pending.as_mut().unwrap();
            if pending.source_error.is_none() {
                pending.applied = admitted;
                pending.source_error = Some(detail.clone());
            }
            let applied = pending.applied;
            let fresh=state.domains.player.state.playback_snapshot().is_some_and(|snapshot|
                snapshot.generation.get()==expected.generation
                && snapshot.state==if expected.paused {ferrex_player_playback::contract::PlaybackState::Paused} else {ferrex_player_playback::contract::PlaybackState::Playing}
                && snapshot.native_sample.as_ref().is_some_and(|sample|sample.requested_at>=applied));
            if matches!(status, SourceRestoreStatus::Restored(_)) && fresh {
                state.remote.source_exit = None;
                return fail(state, &detail);
            }
            return Task::none();
        }
        return fail(
            state,
            &format!(
                "{} Playback on the original device could not be confirmed.",
                detail.chars().take(185).collect::<String>()
            ),
        );
    }
    fail(state, &detail)
}

const IDLE_PING_INTERVAL: Duration = Duration::from_secs(5);

fn tick(state: &mut State) -> Task<DomainMessage> {
    let now = Instant::now();
    controller::tick(state);
    let mut tasks = Vec::new();
    if controller::queue_is_open(state) {
        tasks.push(controller::refresh_lineup(state, false));
    }
    party::tick(state, &mut tasks);
    if state
        .remote
        .pending
        .as_ref()
        .is_some_and(|p| state.remote.expired(&p.command, now))
    {
        let load = state.remote.pending.as_ref().is_some_and(|p| {
            p.prepared && matches!(p.command.body, CommandBody::Load { .. })
        });
        tasks.push(fail(state, "Playback request timed out."));
        if load {
            tasks.push(stop(state));
        }
    }
    if !state.remote.linked {
        tasks.push(cancel_unpromoted(state));
    }
    // A Follow pings quickly so the clock mapping is tight while it acquires.
    let following =
        state.remote.pending.as_ref().is_some_and(|p| {
            matches!(p.command.body, CommandBody::Follow { .. })
        });
    let ping_every = if following {
        Duration::from_millis(250)
    } else if party::active(state) {
        Duration::from_secs(1)
    } else {
        IDLE_PING_INTERVAL
    };
    if state.remote.linked
        && state.remote.you.is_some()
        && state
            .remote
            .last_ping
            .is_none_or(|t| now.duration_since(t) >= ping_every)
    {
        state.remote.last_ping = Some(now);
        let c0 = state.remote.us(now);
        state.remote.send(ClientFrame::Ping {
            c0,
            rtt_us: self::rtt(&state.remote),
        });
    }
    if let Some(detail) = state
        .remote
        .pending
        .as_ref()
        .and_then(|p| p.source_error.clone())
    {
        tasks.push(source_failure(state, detail));
    }
    if let Some(p) = state
        .remote
        .pending
        .as_ref()
        .filter(|p| p.source_error.is_none())
    {
        let descriptor = match &p.command.body {
            CommandBody::ExitChannel { channel, .. }
            | CommandBody::LoadChannel { channel, .. } => Some(channel.clone()),
            _ => None,
        };
        if let Some(channel) = descriptor {
            let status = if let Some(id) = p.channel_cleanup {
                use channel_playback::CancellationStatus;
                match channel_playback::cancellation_status(
                    state,
                    channel.channel_id,
                    id,
                ) {
                    CancellationStatus::Pending => {
                        Ok(channel_playback::ChannelRemoteStatus::Pending)
                    }
                    CancellationStatus::NoEffect
                    | CancellationStatus::Released => {
                        Ok(channel_playback::ChannelRemoteStatus::Exited)
                    }
                    CancellationStatus::Superseded => {
                        Err("A newer channel action superseded this move."
                            .into())
                    }
                    CancellationStatus::Failed(error) => Err(error),
                }
            } else {
                channel_playback::status_for_command(
                    state,
                    channel.channel_id,
                    p.command.id,
                )
            };
            match status {
                Err(error) => tasks.push(source_failure(state, error)),
                Ok(channel_playback::ChannelRemoteStatus::Exited)
                    if matches!(
                        p.command.body,
                        CommandBody::ExitChannel { .. }
                    ) =>
                {
                    let p = state.remote.pending.take().unwrap();
                    let matching = matches!(&p.command.body, CommandBody::ExitChannel {session,channel} if state.remote.template.as_ref().is_some_and(|s|s.id==*session && s.channel.as_ref().is_some_and(|c|c.channel_id==channel.channel_id)));
                    if matching
                        && state.domains.player.state.current_media_id.is_none()
                    {
                        state.remote.template = None;
                        state.remote.state.session = None;
                    }
                    if p.command.intent.is_some_and(|key| {
                        p.command.id
                            == command_id(
                                state.remote.boot,
                                key,
                                b"exit-channel",
                            )
                    }) && state
                        .remote
                        .source_exit
                        .as_ref()
                        .is_some_and(|exit| exit.command.id == p.command.id)
                        && state.domains.player.state.current_media_id.is_none()
                    {
                        state.remote.source_exit =
                            Some(SourceExitContinuation {
                                command: p.command.clone(),
                                attempt: state
                                    .domains
                                    .player
                                    .state
                                    .playback_attempt,
                                native: state
                                    .domains
                                    .player
                                    .state
                                    .playback_snapshot()
                                    .map(|s| s.generation),
                                media: state
                                    .domains
                                    .player
                                    .state
                                    .current_media_id,
                            });
                    }
                    state.remote.finish(p.command, CommandResult::Ok);
                }
                _ => {}
            }
        }
    }
    // Acquisition timers (bursts, draining, fade) advance without samples too.
    if let Some(now_us) = server_now(state)
        && let Some(mut p) = state.remote.pending.take()
    {
        let acts = match p.acquisition.as_mut() {
            Some(acquisition) => {
                acquisition.step(now_us, None, &mut state.remote.lead)
            }
            None => Vec::new(),
        };
        if apply_acts(state, acts, &mut tasks) {
            finish_follow(state, p);
        } else {
            state.remote.pending = Some(p);
        }
    }
    if let Some(start) = state.remote.fade {
        let gain = (now.duration_since(start).as_micros() as f64
            / follow::FADE_US as f64)
            .min(1.0);
        output_gain(state, gain);
        if gain >= 1.0 {
            state.remote.fade = None;
        }
    }
    let shared = shared_output(state);
    let snapshot = state.domains.player.state.playback_snapshot().cloned();
    let loading =
        state.domains.player.state.is_loading_video
            || state.domains.player.state.is_resolving_stream_url
            || state.domains.player.state.playback_snapshot().is_some_and(
                |s| {
                    s.state
                    == ferrex_player_playback::contract::PlaybackState::Loading
                },
            );
    let interval = Duration::from_millis(if shared && !loading {
        10
    } else if party::watching(state) && !loading {
        20
    } else {
        250
    });
    let sample_due = state
        .remote
        .last_sample_request
        .is_none_or(|t| now.duration_since(t) >= interval);
    if sample_due {
        state.remote.last_sample_request = Some(now);
        if let Some(video) = state.domains.player.state.video_opt.as_mut() {
            video.request_position_sample();
            video.synchronize_snapshot();
        }
        if loading
            && state.remote.pending.as_ref().is_some_and(|p| {
                p.prepared && matches!(p.command.body, CommandBody::Load { .. })
            })
            && state.remote.pending.as_ref().is_some_and(|p| {
                snapshot.as_ref().is_none_or(|native| {
                    Some(native.generation) != p.previous_native
                })
            })
        {
            state.remote.template = load_template(
                &state.remote.pending.as_ref().unwrap().command,
                state.remote.boot,
            );
            state
                .remote
                .loading_commands
                .insert(state.remote.pending.as_ref().unwrap().command.id);
            if let Some(mut session) = state.remote.template.clone() {
                session.rendering = Rendering::Loading;
                state.remote.state.session = Some(session);
                // Factual ordinary Loading progress renews the core's existing bound;
                // identical reports do not change the roster or attest steady playback.
                if state.remote.you.is_some() {
                    state.remote.publish();
                }
            }
        }
    }
    if let Some(p) = state.remote.pending.as_ref().filter(|p| p.prepared) {
        if let CommandBody::Load { item, .. } = &p.command.body {
            if state.remote.template.as_ref().is_none_or(|s| !matches!(&p.command.body, CommandBody::Load { session, .. } if s.id == *session && s.item == *item))
                && snapshot.as_ref().is_some_and(|native| Some(native.generation) != p.previous_native)
                && state.domains.player.state.current_media_id.is_some_and(|id| *id.as_uuid() == item.id)
            {
                state.remote.template = load_template(&p.command, state.remote.boot);
            }
        }
    }
    if let Some(p) = state.remote.pending.as_ref() {
        if let CommandBody::LoadChannel {
            session,
            owner_rev,
            channel,
            track_intent,
            ..
        } = &p.command.body
        {
            if channel_playback::descriptor(state)
                .is_some_and(|(id, _, _)| id == channel.channel_id)
                && snapshot
                    .as_ref()
                    .is_some_and(|s| Some(s.generation) != p.previous_native)
                && let Some(id) = state.domains.player.state.current_media_id
            {
                state.remote.template = Some(Session {
                    control_only: false,
                    track_intent: track_intent.clone(),
                    id: *session,
                    owner_rev: *owner_rev,
                    item: Item {
                        id: *id.as_uuid(),
                        kind: Kind::Video,
                    },
                    rendering: Rendering::Loading,
                    role: Role::Leader,
                    timeline: PlaybackTimeline {
                        clock_id: state.remote.boot,
                        anchor_us: 0,
                        position_us: 0,
                        rate_ppm: 0,
                    },
                    queue: Limited::default(),
                    outputs: Limited::default(),
                    members: Limited::default(),
                    duration_us: None,
                    channel: Some(channel.clone()),
                });
            }
        }
    }
    if let Some(continuation) = state.remote.continuation.clone() {
        if state
            .domains
            .player
            .state
            .current_media_id
            .is_some_and(|id| *id.as_uuid() == continuation.target.id)
            && snapshot
                .as_ref()
                .is_some_and(|s| Some(s.generation) != continuation.native)
        {
            let mut session = continuation.session;
            session.item = continuation.target;
            session.queue = Limited::default();
            session.rendering = Rendering::Loading;
            session.duration_us = None;
            state.remote.template = Some(session);
            state.remote.continuation = None;
        }
    }
    let (catalog_session, resource) =
        crate::domains::ui::catalog::remote_playback(state).unzip();
    let current_id = resource.as_ref().map(|i| i.id).or_else(|| {
        state
            .domains
            .player
            .state
            .current_media_id
            .map(|id| *id.as_uuid())
    });
    if let (Some(snapshot), Some(id)) = (snapshot, current_id) {
        if !state.remote.pending.as_ref().is_some_and(|p| {
            matches!(
                p.command.body,
                CommandBody::Load { .. } | CommandBody::LoadChannel { .. }
            )
        }) && state.remote.continuation.is_none()
            && state
                .remote
                .template
                .as_ref()
                .is_none_or(|s| s.item.id != id)
        {
            let channel = channel_playback::descriptor(state)
                .filter(|_| resource.is_none())
                .map(|(channel_id, personal, title)| ChannelSession {
                    channel_id,
                    kind: if personal {
                        ChannelKind::Personal
                    } else {
                        ChannelKind::Finite
                    },
                    title: Text::new(title)
                        .unwrap_or_else(|_| Text::new("Channel").unwrap()),
                });
            let continuing = state
                .remote
                .template
                .as_ref()
                .filter(|s| {
                    s.channel.is_some()
                        && s.channel.as_ref().map(|c| c.channel_id)
                            == channel.as_ref().map(|c| c.channel_id)
                })
                .cloned();
            state.remote.template = Some(Session {
                control_only: resource.is_some(),
                track_intent: None,
                id: continuing
                    .as_ref()
                    .map(|s| s.id)
                    .or_else(|| {
                        if !shared && channel.is_none() {
                            state.orders.control_session(
                                state.domains.player.state.playback_attempt,
                            )
                        } else {
                            None
                        }
                    })
                    .or(catalog_session)
                    .unwrap_or_else(|| SessionId(Uuid::new_v4())),
                owner_rev: continuing
                    .as_ref()
                    .map(|s| s.owner_rev)
                    .unwrap_or(OwnerRev::LOCAL),
                item: resource.unwrap_or(Item {
                    id,
                    kind: Kind::Video,
                }),
                rendering: Rendering::Loading,
                role: Role::Leader,
                timeline: PlaybackTimeline {
                    clock_id: state.remote.boot,
                    anchor_us: 0,
                    position_us: 0,
                    rate_ppm: 0,
                },
                queue: Limited::default(),
                outputs: Limited::default(),
                members: Limited::default(),
                duration_us: None,
                channel,
            });
        }
        if let Some(sample) = snapshot.native_sample.as_ref().filter(|s| {
            state.remote.last_sample != Some(s.sampled_at)
                && state
                    .remote
                    .template
                    .as_ref()
                    .is_some_and(|template| template.item.id == id)
        }) {
            state.remote.last_sample = Some(sample.sampled_at);
            if let Some(server_us) = state
                .remote
                .clock
                .server_us(state.remote.us(sample.sampled_at))
            {
                use ferrex_player_playback::contract::PlaybackState as Native;
                let rendering = match snapshot.state {
                    Native::Playing => Rendering::Playing,
                    Native::Paused => Rendering::Paused,
                    Native::Loading => Rendering::Loading,
                    _ => Rendering::Buffering,
                };
                let rate_ppm = if rendering == Rendering::Playing {
                    (snapshot.speed * 1_000_000.0).round() as i32
                } else {
                    0
                };
                let mut native = state.remote.template.clone().unwrap();
                if shared {
                    log::debug!(
                        "remote_native session={} role={:?} server_us={} position_us={} requested_us={} sampled_us={} uncertainty_us={} rendering={:?} rate_ppm={}",
                        native.id.0,
                        native.role,
                        server_us,
                        sample.position.as_micros(),
                        state.remote.us(sample.requested_at),
                        state.remote.us(sample.sampled_at),
                        sample.uncertainty.as_micros(),
                        rendering,
                        rate_ppm
                    );
                }
                if !native.control_only {
                    native.track_intent =
                        outgoing_track_intent(state).or(native.track_intent);
                }
                native.rendering = rendering;
                native.duration_us =
                    snapshot.duration.map(|d| d.as_micros() as u64);
                native.timeline = PlaybackTimeline {
                    clock_id: state.remote.boot,
                    anchor_us: server_us,
                    position_us: state.remote.envelope.observe(
                        server_us,
                        sample.position.as_micros() as u64,
                        rate_ppm,
                    ),
                    rate_ppm,
                };
                if let Some(roster) = &state.remote.roster {
                    native.outputs = Limited::new(
                        roster
                            .devices
                            .iter()
                            .filter_map(|d| {
                                d.state
                                    .session
                                    .as_ref()
                                    .filter(|s| s.id == native.id)
                                    .map(|s| Output {
                                        device: d.key,
                                        role: s.role,
                                    })
                            })
                            .take(2)
                            .collect(),
                    )
                    .unwrap();
                }
                if native.role==Role::Leader && native.channel.is_none() && state.domains.player.state.queue.as_ref().is_some_and(|queue|
                    queue.facts.source==ferrex_presentation::queue::QueueSource::Series && queue.facts.current_key.as_deref()==Some(&native.item.id.to_string())) {
                    native.queue=Limited::new(crate::domains::player::queue::upcoming(state)).unwrap();
                }
                let previous = state
                    .remote
                    .published
                    .clone()
                    .unwrap_or_else(|| state.remote.state.clone());
                state.remote.state.volume_ppm =
                    (snapshot.volume.clamp(0.0, 1.0) * 1_000_000.0) as u32;
                if !shared
                    && native.role == Role::Leader
                    && native.channel.is_none()
                    && native.owner_rev == OwnerRev::LOCAL
                {
                    state.orders.bind_session(
                        state.domains.player.state.playback_attempt,
                        native.id,
                    );
                }
                state.remote.state.session = Some(native.clone());
                state.remote.template = Some(native.clone());
                let discontinuity = state
                    .remote
                    .discontinuity_at
                    .is_some_and(|at| sample.requested_at >= at);
                if discontinuity {
                    state.remote.discontinuity_at = None;
                }
                // A shared session's leader republishes small drift, as its
                // followers track it; a follower publishes its measured timeline
                // when acquisition completes.
                let publish = discontinuity
                    || if shared && native.role == Role::Leader {
                        previous.session.as_ref().is_none_or(|p| {
                            timeline::shared_needs_state(
                                p, &native, server_us, false,
                            )
                        })
                    } else {
                        timeline::state_changed(
                            &previous,
                            &state.remote.state,
                            server_us,
                        )
                    };
                if publish && state.remote.you.is_some() {
                    state.remote.publish();
                }
                if let Some(mut p) = state.remote.pending.take() {
                    let fresh = sample.requested_at > p.applied;
                    let mut complete = false;
                    match &p.command.body {
                        CommandBody::Follow {
                            timeline: leader_timeline,
                            ..
                        } => {
                            let leader_timeline = *leader_timeline;
                            if let Some(now_us) = server_now(state) {
                                let follow_sample = follow::Sample {
                                    requested_us: state
                                        .remote
                                        .clock
                                        .server_us(
                                            state
                                                .remote
                                                .us(sample.requested_at),
                                        )
                                        .unwrap_or(0),
                                    server_us,
                                    position_us: native.timeline.position_us,
                                    rendering: native.rendering,
                                    // The requested rate, also while not playing.
                                    rate_ppm: (snapshot.speed * 1_000_000.0)
                                        .round()
                                        as i32,
                                    uncertainty_us: state
                                        .remote
                                        .clock
                                        .uncertainty_us()
                                        .unwrap_or(u64::MAX)
                                        .saturating_add(
                                            sample.uncertainty.as_micros()
                                                as u64,
                                        ),
                                };
                                let acts = p
                                    .acquisition
                                    .get_or_insert_with(|| {
                                        let start = if crate::WEBOS {
                                            Acquisition::jumps_only
                                        } else {
                                            Acquisition::new
                                        };
                                        start(leader_timeline, now_us)
                                    })
                                    .step(
                                        now_us,
                                        Some(follow_sample),
                                        &mut state.remote.lead,
                                    );
                                complete = apply_acts(state, acts, &mut tasks);
                            }
                        }
                        CommandBody::Load {
                            session,
                            item,
                            start,
                            ..
                        } => {
                            complete = fresh
                                && native.id == *session
                                && native.item == *item
                                && Some(snapshot.generation)
                                    != p.previous_native
                                && if *start == Start::Playing {
                                    native.rendering == Rendering::Playing
                                } else {
                                    native.rendering == Rendering::Paused
                                };
                        }
                        CommandBody::LoadChannel { channel, start, .. } => {
                            complete=fresh && Some(snapshot.generation)!=p.previous_native && native.channel.as_ref().is_some_and(|c|c.channel_id==channel.channel_id)
                                && matches!(channel_playback::status_for_command(state,channel.channel_id,p.command.id),Ok(channel_playback::ChannelRemoteStatus::Playing|channel_playback::ChannelRemoteStatus::Paused))
                                && (if *start==Start::Paused {native.rendering==Rendering::Paused}else{native.rendering==Rendering::Playing});
                        }
                        CommandBody::Adopt { .. } => {
                            complete = fresh
                                && native.role == Role::Leader
                                && matches!(
                                    native.rendering,
                                    Rendering::Playing | Rendering::Paused
                                )
                        }
                        CommandBody::Control { action, .. } => {
                            complete = fresh
                                && match action {
                                    Action::Play => {
                                        native.rendering == Rendering::Playing
                                    }
                                    Action::Pause => {
                                        native.rendering == Rendering::Paused
                                    }
                                    Action::Seek { us, .. } => {
                                        native.timeline.position_us.abs_diff(
                                            native
                                                .duration_us
                                                .filter(|duration| {
                                                    *duration > 0
                                                })
                                                .map_or(*us, |duration| {
                                                    (*us).min(duration)
                                                }),
                                        ) < 250_000
                                    }
                                    Action::Next { from_item } => {
                                        native.item.id != *from_item
                                    }
                                }
                        }
                        CommandBody::Volume { ppm } => {
                            complete = fresh
                                && (snapshot.volume
                                    - *ppm as f64 / 1_000_000.0)
                                    .abs()
                                    < 0.001;
                        }
                        _ => {}
                    }
                    if complete && p.acquisition.is_some() {
                        finish_follow(state, p);
                    } else if complete {
                        state.remote.finish(p.command, CommandResult::Ok);
                    } else {
                        state.remote.pending = Some(p);
                    }
                }
            }
        }
        if snapshot.state
            == ferrex_player_playback::contract::PlaybackState::Failed
            && state.remote.pending.as_ref().is_none_or(|p| {
                !matches!(p.command.body, CommandBody::Load { .. })
                    || Some(snapshot.generation) != p.previous_native
            })
        {
            tasks.push(fail(
                state,
                &snapshot
                    .last_error
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "Playback failed".into()),
            ));
        }
    } else if !state.domains.player.state.is_loading_video
        && !state.domains.player.state.is_resolving_stream_url
        && state.remote.pending.is_none()
        && state.remote.state.session.is_some()
    {
        state.remote.template = None;
        state.remote.state.session = None;
        if state.remote.you.is_some() {
            state.remote.publish();
        }
    }
    if let crate::domains::ui::types::ViewState::VideoError { message, .. } =
        &state.domains.ui.state.view
        && state.remote.pending.as_ref().is_some_and(|p| p.prepared)
    {
        let detail = message.clone();
        tasks.push(fail(state, &detail));
    }
    if state.remote.pending.is_none() {
        if let Some(command) = state.remote.queue.pop_front() {
            if state.remote.expired(&command, now) {
                state.remote.finish(
                    command,
                    CommandResult::Err {
                        detail: Text::new("Playback request timed out.")
                            .unwrap(),
                    },
                );
            } else {
                tasks.push(execute(state, command));
            }
        }
    }
    Task::batch(tasks)
}

#[cfg(test)]
pub(crate) fn test_screen_name(state: &mut State, name: &str) {
    assert!(!state.remote.linked);
    state.remote.state.name = Text::new(name).unwrap();
}

#[cfg(test)]
pub(crate) fn test_screen<'a>(
    state: &'a State,
    name: &str,
) -> Option<&'a Device> {
    let me = state.remote.you?;
    state.remote.roster.as_ref()?.devices.iter().find(|d| {
        d.key.account_id == me.account_id
            && d.presence == Presence::Online
            && d.state.name.as_str() == name
    })
}

#[cfg(test)]
pub(crate) fn test_protocol_frames(
    state: &State,
) -> Arc<Mutex<mpsc::Receiver<ClientFrame>>> {
    state.remote.rx.clone()
}
/// This screen follows the playback of another device of the account.
#[cfg(test)]
pub(crate) fn follow_test_source(state: &mut State) {
    let mut session = tests::session();
    session.role = Role::Follower;
    session.channel = None;
    let device = DeviceKey {
        account_id: Uuid::new_v4(),
        client_device_id: Uuid::new_v4(),
    };
    drop(retain_test_source(state, session, device));
}
/// Another device of the account asks this screen to play a title.
#[cfg(test)]
pub(crate) fn load_test_command(id: Uuid) -> Message {
    Message::Wire {
        frame: ServerFrame::Command(tests::command(CommandBody::Load {
            track_intent: None,
            session: SessionId(Uuid::new_v4()),
            owner_rev: OwnerRev::LOCAL,
            item: Item {
                id,
                kind: Kind::Video,
            },
            from: From::At { us: 45_000_000 },
            start: Start::Playing,
            queue: Limited::default(),
            role: Role::Leader,
            leader: None,
            timeline: None,
        })),
        received: Instant::now(),
    }
}
#[cfg(test)]
pub(crate) fn expire_test_command(state: &mut State, id: Uuid) {
    state.remote.arrivals.get_mut(&id).unwrap().0 =
        Instant::now() - Duration::from_secs(46);
}
#[cfg(test)]
pub(crate) fn retain_test_source(
    state: &mut State,
    session: Session,
    device: DeviceKey,
) -> Arc<Mutex<mpsc::Receiver<ClientFrame>>> {
    state.remote.you = Some(device);
    state.remote.linked = true;
    state.remote.template = Some(session.clone());
    state.remote.state.session = Some(session);
    state.remote.rx.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn the_remote_roster_identifies_the_output_on_connection() {
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        state.is_authenticated = true;
        drop(update(&mut state, Message::Connected));
        let mut frames = state.remote.rx.lock().await;
        let ClientFrame::Hello(hello) = frames.try_recv().unwrap() else {
            panic!("Missing device announcement")
        };
        assert!(hello.caps.video);
        if crate::WEBOS {
            assert_eq!(hello.platform.as_str(), "tv");
            assert_eq!(hello.state.name.as_str(), "LG TV");
        } else {
            assert_eq!(hello.platform.as_str(), "desktop");
        }
    }

    pub(super) fn session() -> Session {
        let frames: Vec<ServerFrame> = serde_json::from_str(include_str!(
            "../../../../fixtures/remote/server-v1.json"
        ))
        .unwrap();
        frames
            .into_iter()
            .find_map(|f| {
                if let ServerFrame::Roster(r) = f {
                    r.devices[0].state.session.clone()
                } else {
                    None
                }
            })
            .unwrap()
    }
    pub(super) fn command(body: CommandBody) -> Command {
        Command {
            id: Uuid::new_v4(),
            intent: None,
            body,
        }
    }
    fn ended_follower_fixture() -> (Box<State>, Session, PlayerMessage) {
        use ferrex_player_playback::contract::{
            EndReason, EventSequence, PlaybackSnapshot, PlaybackState,
            PlaybackTarget, SessionGeneration,
        };
        let mut app =
            Box::new(State::new("http://127.0.0.1:9/follower-eof".into()));
        let mut session = session();
        session.role = Role::Follower;
        session.rendering = Rendering::Buffering;
        let generation = SessionGeneration::new(7);
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            Default::default(),
        );
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.position = Duration::from_secs(100);
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.last_sequence = Some(EventSequence::new(12));
        let player = &mut app.domains.player.state;
        player.playback_attempt = 3;
        player.playback_generation = generation;
        player.current_media_id =
            Some(MediaID::Movie(MovieID(session.item.id)));
        player.test_snapshot = Some(snapshot.clone());
        player.pending_eof = Some((3, snapshot));
        app.remote.template = Some(session.clone());
        app.remote.state.session = Some(session.clone());
        (
            app,
            session,
            PlayerMessage::PlaybackEnded {
                attempt: 3,
                generation,
                sequence: 12,
            },
        )
    }
    #[tokio::test]
    async fn a_new_name_is_told_on_the_page_that_asked_for_it() {
        use crate::domains::settings::SettingsSection;
        let mut state = State::new("http://127.0.0.1:9".into());
        for section in [SettingsSection::Devices, SettingsSection::Profile] {
            state.domains.settings.current_section = section;
            let saved = Message::DeviceNameSaved {
                id: "attic".into(),
                result: Ok("Attic".into()),
            };
            drop(update(&mut state, saved));
            let notices = &mut state.domains.ui.state.toast_manager.toasts;
            let said: Vec<_> =
                notices.drain(..).map(|one| one.message).collect();
            let told = (section == SettingsSection::Devices)
                .then(|| "It is called Attic now.".to_owned());
            assert_eq!(said, Vec::from_iter(told));
        }
    }
    #[tokio::test]
    async fn fresh_same_media_play_does_not_inherit_previous_track_intent() {
        let (mut state, mut old, _) = ended_follower_fixture();
        old.track_intent = Some(TrackIntent {
            subtitle_mode: SubtitleMode::Off,
            audio_language: Some("ja".into()),
            subtitle_language: None,
        });
        state.remote.template = Some(old);
        assert!(incoming_track_intent(&state).is_none());
    }
    #[tokio::test]
    async fn follower_native_eof_waits_for_adopt_then_dispatches_caller_exit_once()
     {
        use futures::StreamExt;
        let (mut app, session, eof) = ended_follower_fixture();
        let seek = command(CommandBody::Control {
            session: session.id,
            action: Action::Seek {
                item: session.item.id,
                us: 120_000_000,
            },
        });
        app.remote.pending = Some(Pending {
            command: seek.clone(),
            applied: Instant::now(),
            acquisition: None,
            prepared: false,
            channel_cleanup: None,
            source_error: None,
            previous_native: None,
        });
        app.remote.seek_observation = Some(SeekObservation {
            command: seek.id,
            generation: app.domains.player.state.playback_generation,
            sequence: 11,
        });
        let first = crate::domains::player::update::update_player(
            &mut app,
            eof.clone(),
        );
        assert!(iced_runtime::task::into_stream(first.task).is_none());
        assert!(app.domains.player.state.pending_eof.is_some());
        assert!(app.domains.player.state.delivered_eof.is_none());
        assert!(
            app.remote.pending.is_none(),
            "an observed follower seek settles before queue ownership is accepted"
        );
        assert_eq!(
            app.remote.completed.back(),
            Some(&(seek.clone(), CommandResult::Ok))
        );
        let mut frames = app.remote.rx.lock().await;
        assert!(
            matches!(frames.try_recv().unwrap(), ClientFrame::State(state)
            if state.session.as_ref().is_some_and(|s| s.role == Role::Follower))
        );
        assert!(
            matches!(frames.try_recv().unwrap(), ClientFrame::Result {command, result:CommandResult::Ok} if command == seek.id)
        );
        drop(frames);
        let adopt = command(CommandBody::Adopt {
            session: session.id,
            item: session.item.clone(),
            owner_rev: serde_json::from_str("100").unwrap(),
        });
        let task = execute(&mut app, adopt.clone());
        assert!(app.domains.player.state.pending_eof.is_none());
        assert!(app.domains.player.state.delivered_eof.is_some());
        assert_eq!(
            app.domains.player.state.playback_snapshot().unwrap().state,
            ferrex_player_playback::contract::PlaybackState::Ended
        );
        let mut frames = app.remote.rx.lock().await;
        assert!(
            matches!(frames.try_recv().unwrap(), ClientFrame::State(state)
            if state.session.as_ref().is_some_and(|s| s.role == Role::Leader && s.rendering == Rendering::Buffering))
        );
        assert!(
            matches!(frames.try_recv().unwrap(), ClientFrame::Result { command, result: CommandResult::Ok } if command == adopt.id)
        );
        drop(frames);
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let mut reset = 0;
        let mut exit = 0;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                match message {
                    DomainMessage::Player(PlayerMessage::ResetAttempt(3)) => reset += 1,
                    DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Playback(
                        crate::domains::ui::playback_ui::PlaybackMessage::NavigateAfterPlayback { attempt: 3, home: false })) => exit += 1,
                    _ => {}
                }
            }
        }
        assert_eq!((reset, exit), (1, 1));
        let repeated =
            crate::domains::player::update::update_player(&mut app, eof);
        assert!(iced_runtime::task::into_stream(repeated.task).is_none());
        assert!(
            iced_runtime::task::into_stream(execute(&mut app, adopt)).is_none()
        );
        assert!(app.remote.pending.is_none());
        assert_eq!(
            app.remote
                .completed
                .iter()
                .filter(|(command, _)| command.id == seek.id)
                .count(),
            1
        );
    }
    #[tokio::test]
    async fn wrong_adopt_and_replaced_generation_cannot_consume_follower_eof() {
        let (mut app, session, eof) = ended_follower_fixture();
        drop(crate::domains::player::update::update_player(&mut app, eof));
        let wrong = command(CommandBody::Adopt {
            session: session.id,
            item: Item {
                id: Uuid::new_v4(),
                kind: Kind::Video,
            },
            owner_rev: serde_json::from_str("100").unwrap(),
        });
        drop(execute(&mut app, wrong));
        assert!(app.domains.player.state.pending_eof.is_some());
        assert!(app.domains.player.state.delivered_eof.is_none());
        app.domains.player.state.playback_generation =
            ferrex_player_playback::contract::SessionGeneration::new(8);
        let valid_old = command(CommandBody::Adopt {
            session: session.id,
            item: session.item,
            owner_rev: serde_json::from_str("100").unwrap(),
        });
        drop(execute(&mut app, valid_old));
        assert!(app.domains.player.state.pending_eof.is_some());
        assert!(app.domains.player.state.delivered_eof.is_none());
    }
    #[tokio::test]
    async fn terminal_seek_receipt_is_bound_to_post_dispatch_native_eof() {
        use ferrex_player_playback::contract::{
            EndReason, EventSequence, PlaybackCapabilities, PlaybackSnapshot,
            PlaybackState, PlaybackTarget, SessionGeneration,
        };
        let mut app = State::new("http://127.0.0.1:9/remote-eof".into());
        let session = session();
        let generation = SessionGeneration::new(7);
        let command = command(CommandBody::Control {
            session: session.id,
            action: Action::Seek {
                item: session.item.id,
                us: 120_000_000,
            },
        });
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_INTEGRATED,
            PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.last_sequence = Some(EventSequence::new(12));
        app.domains.player.state.playback_attempt = 3;
        app.domains.player.state.playback_generation = generation;
        app.domains.player.state.current_media_id =
            Some(MediaID::Movie(MovieID(session.item.id)));
        app.domains.player.state.pending_eof = Some((3, snapshot));
        app.remote.template = Some(session.clone());
        app.remote.state.session = Some(session);
        app.remote.pending = Some(Pending {
            command: command.clone(),
            applied: Instant::now(),
            acquisition: None,
            prepared: false,
            channel_cleanup: None,
            source_error: None,
            previous_native: None,
        });
        app.remote.seek_observation = Some(SeekObservation {
            command: command.id,
            generation,
            sequence: 11,
        });
        for event in [
            PlayerMessage::PlaybackEnded {
                attempt: 2,
                generation,
                sequence: 12,
            },
            PlayerMessage::PlaybackEnded {
                attempt: 3,
                generation: SessionGeneration::new(6),
                sequence: 12,
            },
            PlayerMessage::PlaybackEnded {
                attempt: 3,
                generation,
                sequence: 11,
            },
        ] {
            observe_ended(&mut app, &event);
            assert!(
                app.remote.pending.is_some(),
                "stale EOF must not acknowledge a seek"
            );
        }
        let event = PlayerMessage::PlaybackEnded {
            attempt: 3,
            generation,
            sequence: 12,
        };
        observe_ended(&mut app, &event);
        assert!(app.remote.pending.is_none());
        assert_eq!(
            app.remote.completed.back(),
            Some(&(command, CommandResult::Ok))
        );
        let count = app.remote.completed.len();
        observe_ended(&mut app, &event);
        assert_eq!(
            app.remote.completed.len(),
            count,
            "one receipt per exact terminal seek"
        );
    }
    #[tokio::test]
    async fn terminal_seek_uses_actual_endpoint_without_duration_and_rejects_nonterminal_target()
     {
        for duration in [None, Some(Duration::from_secs(1_000))] {
            let (mut app, session, eof) = ended_follower_fixture();
            app.domains
                .player
                .state
                .pending_eof
                .as_mut()
                .unwrap()
                .1
                .duration = duration;
            let nonterminal = command(CommandBody::Control {
                session: session.id,
                action: Action::Seek {
                    item: session.item.id,
                    us: 10_000_000,
                },
            });
            app.remote.pending = Some(Pending {
                command: nonterminal.clone(),
                applied: Instant::now(),
                acquisition: None,
                prepared: false,
                channel_cleanup: None,
                source_error: None,
                previous_native: None,
            });
            app.remote.seek_observation = Some(SeekObservation {
                command: nonterminal.id,
                generation: app.domains.player.state.playback_generation,
                sequence: 11,
            });
            observe_ended(&mut app, &eof);
            assert!(
                app.remote.pending.is_some(),
                "a target before the actual endpoint cannot borrow natural EOF"
            );
            let terminal = command(CommandBody::Control {
                session: session.id,
                action: Action::Seek {
                    item: session.item.id,
                    us: 120_000_000,
                },
            });
            app.remote.pending.as_mut().unwrap().command = terminal.clone();
            observe_ended(&mut app, &eof);
            assert!(
                app.remote.pending.is_some(),
                "an EOF cannot acknowledge a superseding command's old observation"
            );
            app.remote.seek_observation.as_mut().unwrap().command = terminal.id;
            observe_ended(&mut app, &eof);
            assert!(app.remote.pending.is_none());
            assert_eq!(
                app.remote.completed.back(),
                Some(&(terminal, CommandResult::Ok))
            );
        }
    }
    #[tokio::test]
    async fn cold_remote_load_survives_the_previous_stop_reset() {
        let mut app = State::new("http://127.0.0.1:9/remote-regression".into());
        let now = chrono::Utc::now();
        app.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ferrex_core::domain::content_access::ContentAccessSnapshot {
                    account_id: Uuid::new_v4(),
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        let s = session();
        let load = command(CommandBody::Load {
            track_intent: None,
            session: s.id,
            owner_rev: s.owner_rev,
            item: s.item,
            from: From::Start,
            start: Start::Playing,
            queue: Limited::default(),
            role: Role::Leader,
            leader: None,
            timeline: None,
        });
        // Execute the actual returned Iced task. Deliver its ordinary terminal
        // outputs first, reproducing metadata arriving after the queued reset.
        use futures::StreamExt;
        app.api_service =
            Arc::new(ferrex_player_api::testing::TestApiService::new(
                "http://127.0.0.1:9",
            ));
        let mut previous = session();
        previous.id = SessionId(Uuid::new_v4());
        app.remote.template = Some(previous.clone());
        app.remote.state.session = Some(previous.clone());
        let task = execute(&mut app, load.clone());
        assert_eq!(app.remote.state.session, Some(previous.clone()));
        assert_eq!(app.remote.template, Some(previous.clone()));
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let mut hydration = None;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                match message {
                    DomainMessage::Remote(Message::Transport {
                        message,
                        ..
                    }) => hydration = Some(*message),
                    DomainMessage::Player(message) => {
                        drop(player(&mut app, message));
                    }
                    _ => {}
                }
            }
        }
        drop(update(
            &mut app,
            hydration.expect("cold Load must run the actual metadata task"),
        ));
        assert_eq!(app.remote.state.session, Some(previous));
        assert!(
            app.remote.pending.is_none(),
            "previous Stop must not orphan the current metadata result until deadline"
        );
        assert!(
            app.remote
                .completed
                .iter()
                .any(|(c, result)| c.id == load.id
                    && matches!(result, CommandResult::Err { .. }))
        );
    }

    #[tokio::test]
    async fn absolute_release_rechecks_late_renderer_and_stale_adopt_preserves_newer_leader()
     {
        let mut app = State::new("http://127.0.0.1:9/remote-regression".into());
        let s = session();
        let release = command(CommandBody::Release {
            session: s.id,
            below_rev: serde_json::from_str("2").unwrap(),
        });
        drop(execute(&mut app, release.clone()));
        app.remote.template = Some(s.clone());
        app.remote.state.session = Some(s.clone());
        app.remote.arrivals.insert(
            release.id,
            (Instant::now() - Duration::from_secs(60), false),
        );
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(release),
                received: Instant::now(),
            },
        ));
        assert!(app.remote.template.is_none());
        let mut newer = s.clone();
        newer.owner_rev = serde_json::from_str("10").unwrap();
        app.remote.template = Some(newer.clone());
        app.remote.state.session = Some(newer.clone());
        drop(execute(
            &mut app,
            command(CommandBody::Adopt {
                session: s.id,
                item: s.item.clone(),
                owner_rev: serde_json::from_str("3").unwrap(),
            }),
        ));
        assert_eq!(
            app.remote.template.as_ref().unwrap().owner_rev,
            newer.owner_rev
        );
        assert!(app.remote.pending.is_none());
        drop(execute(
            &mut app,
            command(CommandBody::Adopt {
                session: s.id,
                item: s.item.clone(),
                owner_rev: serde_json::from_str("12").unwrap(),
            }),
        ));
        assert_eq!(app.remote.template.as_ref().unwrap().owner_rev.get(), 12);
        drop(execute(
            &mut app,
            command(CommandBody::Load {
                track_intent: None,
                session: s.id,
                owner_rev: serde_json::from_str("12").unwrap(),
                item: s.item,
                from: From::Start,
                start: Start::Prepare,
                queue: Limited::default(),
                role: Role::Follower,
                leader: None,
                timeline: None,
            }),
        ));
        assert_eq!(app.remote.template.as_ref().unwrap().role, Role::Leader);
    }
    #[tokio::test]
    async fn native_wait_and_superseded_control_expire_from_first_arrival_including_queue_time()
     {
        let mut app = State::new("http://127.0.0.1:9/remote-regression".into());
        app.remote.linked = true;
        let s = session();
        app.remote.template = Some(s.clone());
        let control = command(CommandBody::Control {
            session: s.id,
            action: Action::Pause,
        });
        app.remote.arrivals.insert(
            control.id,
            (Instant::now() - Duration::from_secs(6), true),
        );
        app.remote.pending = Some(Pending {
            command: control.clone(),
            applied: Instant::now(),
            acquisition: None,
            prepared: false,
            channel_cleanup: None,
            source_error: None,
            previous_native: None,
        });
        for _ in 0..300 {
            drop(update(
                &mut app,
                Message::Wire {
                    frame: ServerFrame::Command(command(
                        CommandBody::Discard {
                            session: SessionId(Uuid::new_v4()),
                            item: s.item.clone(),
                        },
                    )),
                    received: Instant::now(),
                },
            ));
        }
        drop(tick(&mut app));
        assert!(app.remote.pending.is_none());
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(control),
                received: Instant::now(),
            },
        ));
        assert!(app.remote.pending.is_none());
        let load = command(CommandBody::Load {
            track_intent: None,
            session: s.id,
            owner_rev: s.owner_rev,
            item: s.item,
            from: From::Start,
            start: Start::Prepare,
            queue: Limited::default(),
            role: Role::Follower,
            leader: None,
            timeline: None,
        });
        app.remote
            .arrivals
            .insert(load.id, (Instant::now() - Duration::from_secs(46), false));
        app.remote.loading_commands.insert(load.id);
        app.remote.pending = Some(Pending {
            command: load,
            applied: Instant::now(),
            acquisition: None,
            prepared: true,
            channel_cleanup: None,
            source_error: None,
            previous_native: None,
        });
        app.domains.player.state.is_loading_video = true;
        drop(tick(&mut app));
        assert!(app.remote.pending.is_none());
        assert!(app.remote.template.is_none());
        let transformed_next = command(CommandBody::Load {
            track_intent: None,
            session: s.id,
            owner_rev: s.owner_rev,
            item: Item {
                id: Uuid::new_v4(),
                kind: Kind::Video,
            },
            from: From::Start,
            start: Start::Playing,
            queue: Limited::default(),
            role: Role::Leader,
            leader: None,
            timeline: None,
        });
        app.remote.arrivals.insert(
            transformed_next.id,
            (Instant::now() - Duration::from_secs(6), true),
        );
        app.remote.pending = Some(Pending {
            command: transformed_next,
            applied: Instant::now(),
            acquisition: None,
            prepared: false,
            channel_cleanup: None,
            source_error: None,
            previous_native: None,
        });
        drop(tick(&mut app));
        assert!(app.remote.pending.is_none());
    }
    #[tokio::test]
    async fn buffering_adopt_observation_expires_then_queued_load_runs() {
        let mut app = State::new("http://127.0.0.1:9/remote-regression".into());
        // Replacement Load must have ordinary metadata-read authority; without
        // it the request correctly fails before the observation wait can start.
        app.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ferrex_core::domain::content_access::ContentAccessSnapshot {
                    account_id: Uuid::new_v4(),
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![],
                    verified_at: chrono::Utc::now(),
                    expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
                },
            ));
        app.remote.linked = true;
        let mut current = session();
        current.rendering = Rendering::Buffering;
        app.remote.template = Some(current.clone());
        app.remote.state.session = Some(current.clone());
        let adopt = command(CommandBody::Adopt {
            session: current.id,
            item: current.item.clone(),
            owner_rev: serde_json::from_str("2").unwrap(),
        });
        app.remote.arrivals.insert(
            adopt.id,
            (Instant::now() - Duration::from_secs(21), false),
        );
        drop(execute(&mut app, adopt));
        assert!(app.remote.pending.is_some());
        let next = command(CommandBody::Load {
            track_intent: None,
            session: SessionId(Uuid::new_v4()),
            owner_rev: OwnerRev::LOCAL,
            item: Item {
                id: Uuid::new_v4(),
                kind: Kind::Video,
            },
            from: From::Start,
            start: Start::Playing,
            queue: Limited::default(),
            role: Role::Leader,
            leader: None,
            timeline: None,
        });
        app.remote.arrivals.insert(next.id, (Instant::now(), false));
        app.remote.queue.push_back(next.clone());
        drop(tick(&mut app));
        assert_eq!(app.remote.pending.as_ref().unwrap().command.id, next.id);
        // This fixture has no native renderer. Starting cold hydration cannot
        // project the incoming item before its ordinary start is dispatched.
        assert!(app.remote.template.is_none());
    }
}

#[cfg(test)]
#[path = "load_lifecycle_tests.rs"]
mod load_lifecycle_tests;

fn rtt(owner: &Owner) -> Option<u64> {
    owner.clock.uncertainty_us().map(|us| us.saturating_mul(2))
}
fn friendly_name() -> String {
    if crate::WEBOS {
        return "LG TV".to_owned();
    }
    let os = if cfg!(target_os = "linux") {
        "Linux"
    } else if cfg!(target_os = "macos") {
        "Mac"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else {
        "Desktop"
    };
    let host = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_default();
    let host = host.trim();
    if host.is_empty() {
        format!("{os} desktop")
    } else {
        format!("{os} desktop · {host}")
    }
}

#[cfg(all(test, feature = "mpv"))]
pub(crate) fn test_renderer_link(state: &mut State, account_id: Uuid) {
    // Supply a paired renderer and a clock with zero simulated network delay.
    // The player, wire command, observations and acknowledgements run normally.
    let host = &mut state.remote;
    host.linked = true;
    host.you = Some(DeviceKey {
        account_id,
        client_device_id: Uuid::new_v4(),
    });
    let now = host.us(Instant::now());
    assert!(host.clock.observe(host.boot, now, now, now, now));
}

#[cfg(all(test, feature = "mpv"))]
pub(crate) fn test_renderer_report(
    state: &State,
    command: Uuid,
) -> (&DeviceState, Option<&CommandResult>) {
    let host = &state.remote;
    (
        &host.state,
        host.completed
            .iter()
            .find(|(c, _)| c.id == command)
            .map(|(_, r)| r),
    )
}
