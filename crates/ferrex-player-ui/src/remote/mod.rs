//! Remote projection and adapter over the ordinary application player.
mod link;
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
    timeline::{self, Alignment, ClockSync, Correction},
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
}
#[derive(Clone)]
enum FollowAction {
    Seek {
        applied: Instant,
        target: PlaybackTimeline,
        paused: bool,
    },
    Start {
        applied: Instant,
        position_us: u64,
    },
}
#[derive(Default)]
struct FollowTiming {
    seek_us: u64,
    start_us: u64,
}
struct Pending {
    command: Command,
    applied: Instant,
    alignment: Alignment,
    scheduled: Option<PlaybackTimeline>,
    prepared: bool,
    follow_action: Option<FollowAction>,
    previous_native:
        Option<ferrex_player_playback::contract::SessionGeneration>,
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
    template: Option<Session>,
    pending: Option<Pending>,
    queue: VecDeque<Command>,
    completed: VecDeque<(Command, CommandResult)>,
    arrivals: BTreeMap<Uuid, (Instant, bool)>,
    loading_commands: BTreeSet<Uuid>,
    last_ping: Option<Instant>,
    last_sample_request: Option<Instant>,
    last_sample: Option<Instant>,
    linked: bool,
    discontinuity_at: Option<Instant>,
    follow_timing: FollowTiming,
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
                name: Text::new("Ferrex desktop").unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
            template: None,
            pending: None,
            queue: VecDeque::new(),
            completed: VecDeque::new(),
            arrivals: BTreeMap::new(),
            loading_commands: BTreeSet::new(),
            last_ping: None,
            last_sample_request: None,
            last_sample: None,
            linked: false,
            discontinuity_at: None,
            follow_timing: FollowTiming::default(),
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
pub fn revoke(state: &mut State) -> Task<DomainMessage> {
    let task = cancel_unpromoted(state);
    state.remote.run = Uuid::new_v4();
    state.remote.linked = false;
    state.remote.you = None;
    state.remote.roster = None;
    state.remote.state.session = None;
    state.remote.state.last_intents = Limited::default();
    state.remote.template = None;
    state.remote.completed.clear();
    task
}

pub fn observe_input(state: &mut State, input: &PlayerMessage) {
    if matches!(
        input,
        PlayerMessage::SeekTo(_)
            | PlayerMessage::SeekRelative(_)
            | PlayerMessage::SeekRelease
            | PlayerMessage::Play
            | PlayerMessage::Pause
            | PlayerMessage::PlayPause
            | PlayerMessage::SetPlaybackSpeed(_)
    ) {
        state.remote.discontinuity_at = Some(Instant::now());
    }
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
// The current ordinary output owns these transient timing measurements. An
// intent's original arrival continues to own its unchanged lifetime.
fn future_seek(
    state: &mut State,
    p: &mut Pending,
    leader: PlaybackTimeline,
    paused: bool,
    pause: bool,
    tasks: &mut Vec<Task<DomainMessage>>,
) -> bool {
    let now = Instant::now();
    let lead = state
        .remote
        .follow_timing
        .seek_us
        .saturating_add(if paused {
            state.remote.follow_timing.start_us
        } else {
            0
        });
    let Some(target) = state
        .remote
        .clock
        .future(leader, state.remote.us(now).saturating_add(lead))
    else {
        return false;
    };
    if pause {
        tasks.push(player(state, PlayerMessage::Pause));
    }
    tasks.push(player(
        state,
        PlayerMessage::SeekTo(Duration::from_micros(target.position_us)),
    ));
    p.scheduled = Some(target);
    p.prepared = true;
    p.follow_action = Some(FollowAction::Seek {
        applied: Instant::now(),
        target,
        paused: paused || pause,
    });
    true
}
fn stop(state: &mut State) -> Task<DomainMessage> {
    ordinary::cancel_pending(state);
    state.remote.pending = None;
    state.remote.follow_timing = FollowTiming::default();
    state.remote.template = None;
    state.remote.state.session = None;
    player(state, PlayerMessage::Stop)
}
fn cancel_unpromoted(state: &mut State) -> Task<DomainMessage> {
    state.remote.queue.clear();
    if state
        .remote
        .template
        .as_ref()
        .is_some_and(|s| s.role == Role::Follower)
        || state.remote.pending.as_ref().is_some_and(|p| {
            p.prepared && matches!(p.command.body, CommandBody::Load { .. })
        })
    {
        stop(state)
    } else {
        state.remote.pending = None;
        Task::none()
    }
}
/// Local source selection uses the ordinary cancellation path before its new start.
pub fn local_start(state: &mut State) -> Task<DomainMessage> {
    let task = cancel_unpromoted(state);
    state.remote.template = None;
    task
}
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Transport { run, message } => {
            if run == state.remote.run && state.is_authenticated {
                update(state, *message)
            } else {
                Task::none()
            }
        }
        Message::Connected => {
            let task = cancel_unpromoted(state);
            state.remote.linked = true;
            state.remote.you = None;
            state.remote.roster = None;
            state.remote.last_ping = None;
            let hello = Hello {
                protocol: PROTOCOL,
                run: state.remote.run,
                roles: Limited::new(vec![LinkRole::Output]).unwrap(),
                platform: Text::new("desktop").unwrap(),
                caps: Caps {
                    video: true,
                    audio: false,
                },
                state: state.remote.state.clone(),
            };
            state.remote.send(ClientFrame::Hello(hello));
            task
        }
        Message::Disconnected => {
            state.remote.linked = false;
            state.remote.you = None;
            state.remote.roster = None;
            cancel_unpromoted(state)
        }
        Message::Wire { frame, received } => match frame {
            ServerFrame::Welcome { you, boot_id, .. } => {
                let task = cancel_unpromoted(state);
                state.remote.you = Some(you);
                state.remote.boot = boot_id;
                state.remote.clock.reset(boot_id);
                state.remote.roster = None;
                state.remote.completed.clear();
                state.remote.last_ping = Some(Instant::now());
                let c0 = state.remote.us(Instant::now());
                state.remote.send(ClientFrame::Ping { c0 });
                task
            }
            ServerFrame::Pong { c0, s1, s2 } => {
                let c3 = state.remote.us(received);
                state
                    .remote
                    .clock
                    .observe(state.remote.boot, c0, s1, s2, c3);
                Task::none()
            }
            ServerFrame::Roster(roster) => {
                state.remote.roster = Some(roster);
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
                ) {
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
            ServerFrame::Error { .. } => {
                state.remote.linked = false;
                cancel_unpromoted(state)
            }
            ServerFrame::IntentStatus { .. } => Task::none(),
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
    if let Some(pending) = state.remote.pending.take() {
        state.remote.finish(
            pending.command,
            CommandResult::Err {
                detail: Text::new(detail.chars().take(256).collect::<String>())
                    .unwrap(),
            },
        );
    }
    Task::none()
}
fn load_template(command: &Command, boot: Uuid) -> Option<Session> {
    let CommandBody::Load {
        session,
        owner_rev,
        item,
        from,
        role,
        queue,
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
    let result = crate::domains::ui::playback_ui::update::update_playback_ui(
        state,
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused,
        },
    );
    Task::batch([result.task])
}
fn execute(state: &mut State, command: Command) -> Task<DomainMessage> {
    match &command.body {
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
                alignment: Alignment::default(),
                scheduled: None,
                prepared: false,
                follow_action: None,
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
                }))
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
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                alignment: Alignment::default(),
                scheduled: None,
                prepared: false,
                follow_action: None,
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
            let previous = state.remote.pending.as_ref().and_then(|p| match &p
                .command
                .body
            {
                CommandBody::Follow {
                    session: old_session,
                    item: old_item,
                    timeline: old_timeline,
                } if p.prepared
                    && old_session == session
                    && old_item == item
                    && old_timeline.clock_id == timeline.clock_id =>
                {
                    Some((p.scheduled, p.applied, p.follow_action.clone()))
                }
                _ => None,
            });
            let scheduled = previous.as_ref().and_then(|p| p.0);
            // A refreshed live timeline tracks an already-playing ordinary
            // follower; it must not repeat the initial paused seek/start.
            // Fresh alignment still belongs to this exact command. Source
            // discontinuities remain handled by ordinary live correction.
            let prepared = previous.is_some()
                || (timeline.rate_ppm != 0
                    && state.remote.state.session.as_ref().is_some_and(|s| {
                        s.id == *session
                            && s.item == *item
                            && s.role == Role::Follower
                            && s.rendering == Rendering::Playing
                    }));
            state.remote.pending = Some(Pending {
                command,
                applied: previous.as_ref().map_or_else(Instant::now, |p| p.1),
                alignment: Alignment::default(),
                scheduled,
                prepared,
                follow_action: previous.and_then(|p| p.2),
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
            let input = match action {
                Action::Play => PlayerMessage::Play,
                Action::Pause => PlayerMessage::Pause,
                Action::Seek { us, .. } => {
                    PlayerMessage::SeekTo(Duration::from_micros(*us))
                }
                Action::Next { .. } => PlayerMessage::NextEpisode,
            };
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                alignment: Alignment::default(),
                scheduled: None,
                prepared: false,
                follow_action: None,
                previous_native: None,
            });
            player(state, input)
        }
        CommandBody::Volume { ppm } => {
            let task = player(
                state,
                PlayerMessage::SetVolume(*ppm as f64 / 1_000_000.0),
            );
            state.remote.pending = Some(Pending {
                command,
                applied: Instant::now(),
                alignment: Alignment::default(),
                scheduled: None,
                prepared: false,
                follow_action: None,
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
fn tick(state: &mut State) -> Task<DomainMessage> {
    let now = Instant::now();
    let mut tasks = Vec::new();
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
    if state.remote.linked
        && state.remote.you.is_some()
        && state
            .remote
            .last_ping
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(5))
    {
        state.remote.last_ping = Some(now);
        let c0 = state.remote.us(now);
        state.remote.send(ClientFrame::Ping { c0 });
    }
    let shared = state.remote.template.as_ref().is_some_and(|s| {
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
    });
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
    let interval =
        Duration::from_millis(if shared && !loading { 10 } else { 250 });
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
    let current_id = state
        .domains
        .player
        .state
        .current_media_id
        .map(|id| *id.as_uuid());
    if let (Some(snapshot), Some(id)) = (snapshot, current_id) {
        if !state
            .remote
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.command.body, CommandBody::Load { .. }))
            && state
                .remote
                .template
                .as_ref()
                .is_none_or(|s| s.item.id != id)
        {
            state.remote.template = Some(Session {
                id: SessionId(Uuid::new_v4()),
                owner_rev: OwnerRev::LOCAL,
                item: Item {
                    id,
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
                native.rendering = rendering;
                native.timeline = PlaybackTimeline {
                    clock_id: state.remote.boot,
                    anchor_us: server_us,
                    position_us: sample.position.as_micros() as u64,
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
                let previous = state.remote.state.clone();
                state.remote.state.volume_ppm =
                    (snapshot.volume.clamp(0.0, 1.0) * 1_000_000.0) as u32;
                state.remote.state.session = Some(native.clone());
                state.remote.template = Some(native.clone());
                let discontinuity = state
                    .remote
                    .discontinuity_at
                    .is_some_and(|at| sample.requested_at >= at);
                if discontinuity {
                    state.remote.discontinuity_at = None;
                }
                let publish = discontinuity
                    || if shared {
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
                            if matches!(
                                native.rendering,
                                Rendering::Playing | Rendering::Paused
                            ) {
                                let mut mutated = false;
                                let mut settled = fresh;
                                if !p.prepared {
                                    mutated = future_seek(
                                        state,
                                        &mut p,
                                        leader_timeline,
                                        snapshot.is_paused(),
                                        true,
                                        &mut tasks,
                                    );
                                    settled = false;
                                } else if fresh {
                                    match p.follow_action.clone() {
                                        Some(FollowAction::Seek {
                                            applied,
                                            target,
                                            paused,
                                        }) => {
                                            // A playing position advances beyond a static seek target;
                                            // READY is effect observation, not alignment proof.
                                            if paused
                                                && native
                                                    .timeline
                                                    .position_us
                                                    .abs_diff(
                                                        target.position_us,
                                                    )
                                                    >= 15_000
                                            {
                                                settled = false;
                                            } else {
                                                state
                                                    .remote
                                                    .follow_timing
                                                    .seek_us = sample
                                                    .sampled_at
                                                    .saturating_duration_since(
                                                        applied,
                                                    )
                                                    .as_micros()
                                                    as u64;
                                                p.follow_action = None;
                                                if leader_timeline.rate_ppm != 0
                                                    && snapshot.is_paused()
                                                    && server_us
                                                        > target
                                                            .anchor_us
                                                            .saturating_add(
                                                                15_000,
                                                            )
                                                {
                                                    mutated = future_seek(
                                                        state,
                                                        &mut p,
                                                        leader_timeline,
                                                        true,
                                                        false,
                                                        &mut tasks,
                                                    );
                                                    settled = false;
                                                }
                                            }
                                        }
                                        Some(FollowAction::Start {
                                            applied,
                                            position_us,
                                        }) => {
                                            if native.rendering
                                                != Rendering::Playing
                                                || native.timeline.position_us
                                                    <= position_us
                                            {
                                                settled = false;
                                            } else {
                                                state
                                                    .remote
                                                    .follow_timing
                                                    .start_us = sample
                                                    .sampled_at
                                                    .saturating_duration_since(
                                                        applied,
                                                    )
                                                    .as_micros()
                                                    as u64;
                                                p.follow_action = None;
                                            }
                                        }
                                        None => {}
                                    }
                                    let due = p.scheduled.is_none_or(|t| {
                                        server_us
                                            >= t.anchor_us.saturating_sub(
                                                state
                                                    .remote
                                                    .follow_timing
                                                    .start_us,
                                            )
                                    });
                                    if settled && due {
                                        let paused =
                                            leader_timeline.rate_ppm == 0;
                                        if paused != snapshot.is_paused() {
                                            tasks.push(player(
                                                state,
                                                if paused {
                                                    PlayerMessage::Pause
                                                } else {
                                                    PlayerMessage::Play
                                                },
                                            ));
                                            if !paused {
                                                p.follow_action =
                                                    Some(FollowAction::Start {
                                                        applied: Instant::now(),
                                                        position_us: native
                                                            .timeline
                                                            .position_us,
                                                    });
                                            }
                                            mutated = true;
                                        } else {
                                            let target_rate =
                                                match timeline::correction(
                                                    leader_timeline,
                                                    native.timeline,
                                                    server_us,
                                                ) {
                                                    Some(
                                                        Correction::Rate {
                                                            ppm,
                                                        },
                                                    ) => ppm,
                                                    Some(
                                                        Correction::Seek {
                                                            ..
                                                        },
                                                    ) => {
                                                        mutated = future_seek(
                                                            state,
                                                            &mut p,
                                                            leader_timeline,
                                                            paused,
                                                            false,
                                                            &mut tasks,
                                                        );
                                                        leader_timeline.rate_ppm
                                                    }
                                                    _ => {
                                                        leader_timeline.rate_ppm
                                                    }
                                                };
                                            if !mutated
                                                && target_rate != 0
                                                && (snapshot.speed
                                                    - target_rate as f64
                                                        / 1_000_000.0)
                                                    .abs()
                                                    > 0.000001
                                            {
                                                tasks.push(player(state, PlayerMessage::SetPlaybackSpeed(target_rate as f64 / 1_000_000.0)));
                                                mutated = true;
                                            }
                                            if !mutated {
                                                let mut leader = native.clone();
                                                leader.role = Role::Leader;
                                                leader.timeline =
                                                    leader_timeline;
                                                leader.rendering = if paused {
                                                    Rendering::Paused
                                                } else {
                                                    Rendering::Playing
                                                };
                                                let uncertainty = state
                                                    .remote
                                                    .clock
                                                    .uncertainty_us()
                                                    .unwrap_or(u64::MAX)
                                                    .saturating_add(
                                                        sample
                                                            .uncertainty
                                                            .as_micros()
                                                            as u64,
                                                    );
                                                complete = p.alignment.observe(
                                                    &leader,
                                                    &native,
                                                    uncertainty,
                                                );
                                            }
                                        }
                                    }
                                }
                                if mutated {
                                    p.applied = Instant::now();
                                    p.alignment = Alignment::default();
                                    log::debug!(
                                        "remote_follow_apply command={} applied_us={} schedule_anchor_us={:?} schedule_position_us={:?}",
                                        p.command.id,
                                        state.remote.us(p.applied),
                                        p.scheduled.map(|s| s.anchor_us),
                                        p.scheduled.map(|s| s.position_us)
                                    );
                                }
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
                                        native
                                            .timeline
                                            .position_us
                                            .abs_diff(*us)
                                            < 250_000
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
                    if complete {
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
    if let crate::domains::ui::types::ViewState::VideoError { message } =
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
mod tests {
    use super::*;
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
    #[tokio::test]
    async fn cold_remote_load_survives_the_previous_stop_reset() {
        let mut app = State::new("http://127.0.0.1:9/remote-regression".into());
        let now = chrono::Utc::now();
        app.content_access =
            Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            });
        let s = session();
        let load = command(CommandBody::Load {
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
            alignment: Alignment::default(),
            scheduled: None,
            prepared: false,
            follow_action: None,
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
            alignment: Alignment::default(),
            scheduled: None,
            prepared: true,
            follow_action: None,
            previous_native: None,
        });
        app.domains.player.state.is_loading_video = true;
        drop(tick(&mut app));
        assert!(app.remote.pending.is_none());
        assert!(app.remote.template.is_none());
        let transformed_next = command(CommandBody::Load {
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
            alignment: Alignment::default(),
            scheduled: None,
            prepared: false,
            follow_action: None,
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
            Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: chrono::Utc::now(),
                expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            });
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
