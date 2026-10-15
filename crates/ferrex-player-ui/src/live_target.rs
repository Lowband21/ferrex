//! One live control surface on the existing desktop player update loop.
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::companion::{
    connected::*,
    live::{
        self, ClientMessage, Control, ControlOutcome, ServerMessage, Target,
    },
};
use ferrex_player_api::ApiClient;
use ferrex_player_playback::{
    contract::{PlaybackState as NativeState, TrackId},
    messages::PlayerMessage,
};
use futures::SinkExt;
use iced::{Subscription, Task};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Message {
    Wire {
        run: Uuid,
        endpoint: Uuid,
        received: Instant,
        round_trip: Duration,
        message: ServerMessage,
    },
    Disconnected {
        run: Uuid,
        endpoint: Uuid,
    },
    Tick,
}
#[derive(Debug)]
pub struct Owner {
    api: ApiClient,
    run: Uuid,
    tx: mpsc::Sender<ClientMessage>,
    rx: Arc<Mutex<mpsc::Receiver<ClientMessage>>>,
    pub target: Option<Target>,
    last: live::PlaybackState,
    sent_at: Instant,
    clock: Option<(chrono::DateTime<chrono::Utc>, Instant)>,
    pending: Vec<Pending>,
    seen: std::collections::VecDeque<(Uuid, Instant)>,
    deferred: std::collections::VecDeque<DeferredInput>,
    dispatching: Option<Uuid>,
    draining: bool,
    overflow: Arc<std::sync::atomic::AtomicBool>,
}
#[derive(Debug)]
struct Pending {
    id: Uuid,
    action: Control,
    deadline: Instant,
    seek_after: u64,
    dispatched: bool,
}
#[derive(Debug)]
struct DeferredInput {
    input: DomainMessage,
    origin: Option<Uuid>,
    deadline: Instant,
    generation: Option<u64>,
}
impl Owner {
    pub fn new(api: ApiClient) -> Self {
        let (tx, rx) = mpsc::channel(128);
        Self {
            api,
            run: Uuid::new_v4(),
            tx,
            rx: Arc::new(Mutex::new(rx)),
            target: None,
            last: live::PlaybackState::idle(1, 1),
            sent_at: Instant::now(),
            clock: None,
            pending: vec![],
            seen: Default::default(),
            deferred: Default::default(),
            dispatching: None,
            draining: false,
            overflow: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
    fn send(&self, value: ClientMessage) {
        if self.tx.try_send(value).is_err() {
            self.overflow
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
}
#[derive(Clone)]
struct Connection {
    run: Uuid,
    endpoint: Uuid,
    api: ApiClient,
    rx: Arc<Mutex<mpsc::Receiver<ClientMessage>>>,
    overflow: Arc<std::sync::atomic::AtomicBool>,
}
impl Hash for Connection {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.run.hash(h);
        self.endpoint.hash(h);
    }
}
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.is_authenticated || state.endpoint.retiring {
        return Subscription::none();
    }
    let owner = &state.live_target;
    let data = Connection {
        run: owner.run,
        endpoint: state.endpoint.generation,
        api: owner.api.clone(),
        rx: owner.rx.clone(),
        overflow: owner.overflow.clone(),
    };
    let events = Subscription::run_with(data, |data| {
        let data = data.clone();
        iced::stream::channel(128, async move |mut output| {
            let mut outgoing = data.rx.lock().await;
            let mut backoff = 1u64;
            loop {
                while outgoing.try_recv().is_ok() {} // no old command/result crosses a connection
                data.overflow.store(false, std::sync::atomic::Ordering::Release);
                let mut ping_started = Instant::now();
                let connection = match data.api.companion_session().await {
                    Ok(session) => ferrex_player_api::companion::live::connect(session).await.ok(),
                    Err(_) => None,
                };
                if let Some((mut sender, mut receiver)) = connection {
                    if sender.send(&ClientMessage::Hello { version: live::VERSION, platform: ferrex_core::api::types::companion::ReceiverPlatform::Iced, run_id: data.run }).await.is_ok() {
                        let mut pulse = tokio::time::interval(Duration::from_secs(10));
                        loop {
                            if data.overflow.load(std::sync::atomic::Ordering::Acquire) { break; }
                            tokio::select! {
                                received = receiver.next() => match received {
                                    Ok(ServerMessage::Replaced) => {
                                        let _ = output.send(Message::Disconnected { run: data.run, endpoint: data.endpoint }).await;
                                        // A newer application instance owns this device. Authentication
                                        // or endpoint replacement creates a new subscription explicitly.
                                        std::future::pending::<()>().await;
                                        return;
                                    },
                                    Ok(message) => {
                                        if matches!(&message, ServerMessage::Welcome { .. }) { backoff = 1; }
                                        if output.send(Message::Wire { run: data.run, endpoint: data.endpoint, received: Instant::now(), round_trip: ping_started.elapsed(), message }).await.is_err() { return; }
                                    }
                                    Err(_) => break,
                                },
                                message = outgoing.recv() => match message {
                                    Some(message) => if sender.send(&message).await.is_err() { break; },
                                    None => return,
                                },
                                _ = pulse.tick() => { ping_started = Instant::now(); if sender.send(&ClientMessage::Ping).await.is_err() { break; } },
                            }
                        }
                    }
                }
                if output.send(Message::Disconnected { run: data.run, endpoint: data.endpoint }).await.is_err() { return; }
                tokio::time::sleep(Duration::from_millis(backoff * 1000 + (data.run.as_u128() % 250) as u64)).await;
                backoff = (backoff * 2).min(30);
            }
        })
    }).map(|message| DomainMessage::LiveTarget(message));
    Subscription::batch([
        events,
        iced::time::every(Duration::from_secs(1))
            .map(|_| DomainMessage::LiveTarget(Message::Tick)),
    ])
}

pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    if !state.is_authenticated || state.endpoint.retiring {
        return Task::none();
    }
    let (message, received, round_trip) = match message {
        Message::Disconnected { run, endpoint }
            if run == state.live_target.run
                && endpoint == state.endpoint.generation =>
        {
            state.live_target.target = None;
            state.live_target.pending.clear();
            state
                .live_target
                .deferred
                .retain(|input| input.origin.is_none());
            return Task::none();
        }
        Message::Wire {
            run,
            endpoint,
            received,
            round_trip,
            message,
        } if run == state.live_target.run
            && endpoint == state.endpoint.generation =>
        {
            (message, received, round_trip)
        }
        _ => return Task::none(),
    };
    match message {
        ServerMessage::Welcome {
            target,
            server_time,
            ..
        } => {
            state.live_target.clock = Some((
                server_time
                    + chrono::Duration::from_std(round_trip)
                        .unwrap_or_default(),
                received,
            ));
            state.live_target.target = Some(target);
            state.live_target.sent_at = Instant::now() - Duration::from_secs(1);
        }
        ServerMessage::Pong { server_time } => {
            state.live_target.clock = Some((
                server_time
                    + chrono::Duration::from_std(round_trip)
                        .unwrap_or_default(),
                received,
            ))
        }
        ServerMessage::Execute {
            id,
            incarnation,
            expires_at,
            action,
            ..
        } => {
            state
                .live_target
                .seen
                .retain(|(_, deadline)| *deadline > Instant::now());
            if state.live_target.seen.iter().any(|(known, _)| *known == id) {
                return Task::none();
            }
            let owner = &state.live_target;
            let remaining = owner
                .clock
                .map(|(server, received)| {
                    (expires_at - server)
                        .to_std()
                        .unwrap_or_default()
                        .saturating_sub(received.elapsed())
                })
                .unwrap_or_default()
                .min(Duration::from_secs(5));
            let player = &state.domains.player.state;
            let snapshot = player.playback_snapshot();
            let valid = owner
                .target
                .as_ref()
                .is_some_and(|t| t.receiver.incarnation == incarnation)
                && !remaining.is_zero()
                && action.valid()
                && action.generation().is_none_or(|g| {
                    snapshot.is_some_and(|s| s.generation.get() == g)
                })
                && player.has_internal_session()
                && snapshot.is_some()
                && owner.pending.len() < live::MAX_PENDING
                && owner.seen.len() < 256;
            if !valid {
                owner.send(ClientMessage::Result {
                    id,
                    outcome: ControlOutcome::Rejected,
                    state_sequence: None,
                });
                return Task::none();
            }
            let snapshot = snapshot.unwrap();
            let input = match &action {
                Control::Play => Some(PlayerMessage::Play),
                Control::Pause => Some(PlayerMessage::Pause),
                Control::Seek { position_ms, .. }
                    if snapshot.capabilities.seek
                        && snapshot.capabilities.correlated_seek
                        && player.seek_controls_enabled()
                        && snapshot.duration.is_none_or(|d| {
                            *position_ms <= d.as_millis() as u64
                        }) =>
                {
                    Some(PlayerMessage::SeekTo(Duration::from_millis(
                        *position_ms,
                    )))
                }
                Control::SetVolume { level } => {
                    Some(PlayerMessage::SetVolume(*level as f64 / 1000.0))
                }
                Control::SetMuted { muted } => {
                    Some(PlayerMessage::SetMuted(*muted))
                }
                Control::SelectAudio { track_id, .. }
                    if snapshot.capabilities.audio_track_selection
                        && snapshot
                            .tracks
                            .audio
                            .iter()
                            .any(|t| t.id.as_str() == track_id) =>
                {
                    Some(PlayerMessage::AudioTrackSelected(TrackId::new(
                        track_id,
                    )))
                }
                Control::SelectSubtitle { track_id, .. }
                    if snapshot.capabilities.subtitle_track_selection
                        && track_id.as_ref().is_none_or(|id| {
                            snapshot
                                .tracks
                                .subtitles
                                .iter()
                                .any(|t| t.id.as_str() == id)
                        }) =>
                {
                    Some(PlayerMessage::SubtitleTrackSelected(
                        track_id.as_ref().map(TrackId::new),
                    ))
                }
                _ => {
                    owner.send(ClientMessage::Result {
                        id,
                        outcome: ControlOutcome::Rejected,
                        state_sequence: None,
                    });
                    return Task::none();
                }
            };
            let seek_after = snapshot
                .last_seek_completion_sequence
                .map_or(0, |s| s.get());
            state
                .live_target
                .seen
                .push_back((id, Instant::now() + Duration::from_secs(5)));
            state.live_target.pending.push(Pending {
                id,
                action,
                deadline: Instant::now() + remaining,
                seek_after,
                dispatched: input.is_none(),
            });
            // Execute on this same update turn, in the same ordering as local input.
            state.live_target.dispatching = Some(id);
            let task = input.map_or_else(Task::none, |input| {
                crate::update::update(state, DomainMessage::Player(input))
            });
            state.live_target.dispatching = None;
            return task;
        }
        ServerMessage::Cancel { id } => {
            state.live_target.pending.retain(|p| p.id != id);
            state.live_target.deferred.retain(|p| p.origin != Some(id));
        }
        ServerMessage::DurableChanged => {
            if let Some(receiver) =
                state.domains.ui.state.companion_receiver.as_mut()
            {
                receiver.wake();
            }
            return crate::companion_receiver_root::tick(state);
        }
        _ => {}
    }
    Task::none()
}

fn ordinary_input(input: &PlayerMessage) -> bool {
    matches!(
        input,
        PlayerMessage::Play
            | PlayerMessage::Pause
            | PlayerMessage::PlayPause
            | PlayerMessage::VideoClicked
            | PlayerMessage::Seek(_)
            | PlayerMessage::SeekTo(_)
            | PlayerMessage::SeekRelative(_)
            | PlayerMessage::SeekRelease
            | PlayerMessage::SetVolume(_)
            | PlayerMessage::AdjustVolume(_)
            | PlayerMessage::SetMuted(_)
            | PlayerMessage::ToggleMute
            | PlayerMessage::AudioTrackSelected(_)
            | PlayerMessage::SubtitleTrackSelected(_)
            | PlayerMessage::CycleAudioTrack
            | PlayerMessage::CycleSubtitleTrack
            | PlayerMessage::CycleSubtitleSimple
            | PlayerMessage::ToggleSubtitles
            | PlayerMessage::NextEpisode
            | PlayerMessage::PreviousEpisode
            | PlayerMessage::Reload
            | PlayerMessage::ChapterSelected(_)
            | PlayerMessage::EditionSelected(_)
            | PlayerMessage::SeekBarPressed
            | PlayerMessage::SetPlaybackSpeed(_)
            | PlayerMessage::MouseMoved(_)
            | PlayerMessage::Stop
            | PlayerMessage::StopForNavigation
            | PlayerMessage::NavigateBack
            | PlayerMessage::NavigateHome
            | PlayerMessage::PlayExternal
            | PlayerMessage::QualityProfileSelected(_)
            | PlayerMessage::ToggleAppsinkBackend
    )
}
fn generation_input(input: &PlayerMessage) -> bool {
    matches!(
        input,
        PlayerMessage::Seek(_)
            | PlayerMessage::SeekTo(_)
            | PlayerMessage::SeekRelative(_)
            | PlayerMessage::SeekRelease
            | PlayerMessage::AudioTrackSelected(_)
            | PlayerMessage::SubtitleTrackSelected(_)
            | PlayerMessage::CycleAudioTrack
            | PlayerMessage::CycleSubtitleTrack
            | PlayerMessage::CycleSubtitleSimple
            | PlayerMessage::ToggleSubtitles
            | PlayerMessage::ChapterSelected(_)
            | PlayerMessage::EditionSelected(_)
    )
}
fn channel_source_input(
    input: &crate::domains::ui::channels::ChannelsMessage,
) -> bool {
    use crate::domains::ui::channels::{
        ChannelsMessage as C, authoring::personal::Message as P,
    };
    match input {
        C::Start
        | C::Resume
        | C::Switch
        | C::Next
        | C::Exit
        | C::Personal(
            P::Play(_)
            | P::Resume(_)
            | P::NextTurn(_)
            | P::Exit(_)
            | P::RetryCurrent(_),
        ) => true,
        C::Scoped(_, inner) => channel_source_input(inner),
        _ => false,
    }
}
/// Called before domain admission, for both local and remote input.
/// Queued inputs are process/connection bound and are never persisted or replayed.
pub fn defer_input(state: &mut State, input: &DomainMessage) -> bool {
    use crate::domains::ui::{
        messages::UiMessage, playback_ui::PlaybackMessage,
    };
    let (changes_source, generation_bound) = match input {
        DomainMessage::Player(player) if ordinary_input(player) => {
            if matches!(player, PlayerMessage::MouseMoved(_))
                && !state.domains.player.state.dragging
            {
                return false;
            }
            (
                !matches!(
                    player,
                    PlayerMessage::Pause
                        | PlayerMessage::SetVolume(_)
                        | PlayerMessage::AdjustVolume(_)
                        | PlayerMessage::SetMuted(_)
                        | PlayerMessage::ToggleMute
                ),
                generation_input(player)
                    || matches!(
                        player,
                        PlayerMessage::MouseMoved(_)
                            | PlayerMessage::SeekBarPressed
                    ),
            )
        }
        DomainMessage::Ui(UiMessage::Playback(
            PlaybackMessage::PlayMediaWithId(_)
            | PlaybackMessage::PlayMediaWithIdFromStart(_)
            | PlaybackMessage::PlayMediaWithIdAt(..)
            | PlaybackMessage::PlayMediaWithIdInMpv(_)
            | PlaybackMessage::PlayMediaWithIdExternally(_)
            | PlaybackMessage::PlaySeriesNextEpisode(_),
        )) => (true, false),
        DomainMessage::Ui(UiMessage::Channels(input))
            if channel_source_input(input) =>
        {
            (true, false)
        }
        _ => return false,
    };
    let blocked = changes_source
        && state
            .domains
            .ui
            .state
            .companion_receiver
            .as_mut()
            .is_some_and(|receiver| {
                receiver.input_requires_transfer_resolution()
            });
    if blocked
        || (!state.live_target.draining
            && !state.live_target.deferred.is_empty())
    {
        let origin = state.live_target.dispatching;
        let deadline = origin
            .and_then(|id| {
                state
                    .live_target
                    .pending
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.deadline)
            })
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(5));
        if state.live_target.deferred.len() < live::MAX_PENDING {
            let generation = generation_bound.then_some(
                state.domains.player.state.playback_generation.get(),
            );
            state.live_target.deferred.push_back(DeferredInput {
                input: input.clone(),
                origin,
                deadline,
                generation,
            });
        }
        return true;
    }
    if let Some(id) = state.live_target.dispatching {
        if let Some(pending) =
            state.live_target.pending.iter_mut().find(|p| p.id == id)
        {
            pending.dispatched = true;
        }
    }
    false
}
pub fn drain_inputs(state: &mut State) -> Task<DomainMessage> {
    if state.live_target.draining || state.live_target.deferred.is_empty() {
        return Task::none();
    }
    if state
        .domains
        .ui
        .state
        .companion_receiver
        .as_mut()
        .is_some_and(|r| r.input_requires_transfer_resolution())
    {
        return Task::none();
    }
    state.live_target.draining = true;
    let mut tasks = vec![];
    for _ in 0..state.live_target.deferred.len() {
        let Some(input) = state.live_target.deferred.pop_front() else {
            break;
        };
        if input.deadline <= Instant::now()
            || input.generation.is_some_and(|g| {
                g != state.domains.player.state.playback_generation.get()
            })
            || input.origin.is_some_and(|id| {
                !state.live_target.pending.iter().any(|p| p.id == id)
            })
        {
            continue;
        }
        state.live_target.dispatching = input.origin;
        tasks.push(crate::update::update(state, input.input));
        state.live_target.dispatching = None;
    }
    state.live_target.draining = false;
    Task::batch(tasks)
}

pub fn publish(state: &mut State) {
    if !state.is_authenticated || state.live_target.target.is_none() {
        return;
    }
    let context = crate::companion_receiver_root::inputs(state).0;
    let player = &state.domains.player.state;
    let raw = player.playback_snapshot();
    let owner = &mut state.live_target;
    let mut snapshot = live::PlaybackState::idle(
        owner.last.sequence,
        player.playback_generation.get().max(1),
    );
    if let Some(raw) = raw {
        snapshot.context = context;
        snapshot.generation = raw.generation.get().max(1);
        snapshot.state = match raw.state {
            NativeState::Playing => RuntimeState::Playing,
            NativeState::Paused => RuntimeState::Paused,
            NativeState::Seeking => RuntimeState::Seeking,
            NativeState::Ended => RuntimeState::Ended,
            NativeState::Failed => RuntimeState::Failed,
            NativeState::Loading | NativeState::Buffering => {
                RuntimeState::Loading
            }
            _ => RuntimeState::Idle,
        };
        snapshot.position =
            raw.last_position_sequence.map(|s| ConfirmedPosition {
                event_sequence: s.get(),
                position_ms: raw.position.as_millis() as u64,
                duration_ms: raw.duration.map(|d| d.as_millis() as u64),
            });
        snapshot.volume = Some(PlayerVolume {
            level: (raw.volume.clamp(0.0, 1.0) * 1000.0).round() as u16,
            muted: raw.muted,
        });
        snapshot.audio_tracks = raw
            .tracks
            .audio
            .iter()
            .map(|t| Track {
                id: t.id.to_string(),
                label: t.display_name().into(),
                language: t.language.clone(),
            })
            .collect();
        snapshot.subtitle_tracks = raw
            .tracks
            .subtitles
            .iter()
            .map(|t| Track {
                id: t.id.to_string(),
                label: t.display_name().into(),
                language: t.language.clone(),
            })
            .collect();
        snapshot.selected_audio =
            raw.tracks.selected_audio.as_ref().map(ToString::to_string);
        snapshot.selected_subtitle = raw
            .tracks
            .selected_subtitle
            .as_ref()
            .map(ToString::to_string);
        let mut actions = if player.has_internal_session() {
            vec![
                ActionKind::Play,
                ActionKind::Pause,
                ActionKind::SetVolume,
                ActionKind::SetMuted,
            ]
        } else {
            vec![]
        };
        if player.has_internal_session()
            && player.seek_controls_enabled()
            && raw.capabilities.correlated_seek
            && raw.capabilities.seek
        {
            actions.push(ActionKind::Seek);
        }
        if raw.capabilities.audio_track_selection {
            actions.push(ActionKind::SelectAudio);
        }
        if raw.capabilities.subtitle_track_selection {
            actions.push(ActionKind::SelectSubtitle);
        }
        snapshot.capabilities = ReceiverCapabilities {
            contexts: snapshot
                .context
                .as_ref()
                .map(|c| vec![c.kind()])
                .unwrap_or_default(),
            actions,
        };
    }
    let mut completed = Vec::new();
    owner.pending.retain(|pending| {
        let observed = pending.dispatched
            && match &pending.action {
                Control::Play => snapshot.state == RuntimeState::Playing,
                Control::Pause => snapshot.state == RuntimeState::Paused,
                Control::SetVolume { level } => snapshot
                    .volume
                    .as_ref()
                    .is_some_and(|v| v.level.abs_diff(*level) <= 1),
                Control::SetMuted { muted } => {
                    snapshot.volume.as_ref().is_some_and(|v| v.muted == *muted)
                }
                Control::Seek {
                    generation,
                    position_ms,
                } => {
                    snapshot.generation == *generation
                        && snapshot.position.as_ref().is_some_and(|p| {
                            p.position_ms.abs_diff(*position_ms) <= 1000
                        })
                        && raw
                            .and_then(|s| s.last_seek_completion_sequence)
                            .is_some_and(|s| s.get() > pending.seek_after)
                }
                Control::SelectAudio {
                    generation,
                    track_id,
                } => {
                    snapshot.generation == *generation
                        && snapshot.selected_audio.as_ref() == Some(track_id)
                }
                Control::SelectSubtitle {
                    generation,
                    track_id,
                } => {
                    snapshot.generation == *generation
                        && snapshot.selected_subtitle == *track_id
                }
            };
        let obsolete = pending
            .action
            .generation()
            .is_some_and(|g| g != snapshot.generation);
        let expired = Instant::now() >= pending.deadline;
        if observed || obsolete || expired {
            completed.push((
                pending.id,
                if expired {
                    ControlOutcome::Expired
                } else if obsolete {
                    ControlOutcome::Rejected
                } else {
                    ControlOutcome::Observed
                },
            ));
            false
        } else {
            true
        }
    });
    let mut structural = snapshot.clone();
    structural.position = owner.last.position.clone();
    if structural != owner.last
        // Paused local seeks publish their actual native position immediately;
        // continuous playing positions use the one-second sample cadence.
        || (snapshot.state != RuntimeState::Playing && snapshot.position != owner.last.position)
        || owner.sent_at.elapsed() >= Duration::from_secs(1)
        || !completed.is_empty()
    {
        snapshot.sequence = owner.last.sequence + 1;
        owner.last = snapshot;
        owner.sent_at = Instant::now();
        owner.send(ClientMessage::Publish {
            state: owner.last.clone(),
        });
    }
    for (id, outcome) in completed {
        owner.send(ClientMessage::Result {
            id,
            outcome,
            state_sequence: (outcome == ControlOutcome::Observed)
                .then_some(owner.last.sequence),
        });
    }
}

/// Retire every queued callback and pending input before another account can
/// start a connection. Device selection belongs to the controller's account.
pub fn revoke(state: &mut State) {
    let api = state.live_target.api.clone();
    state.live_target = Owner::new(api);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::companion::{
        PresenceState, ReceiverPlatform, ReceiverPresence,
    };
    use ferrex_player_playback::contract::{
        PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
        SessionGeneration,
    };

    fn wire(state: &State, message: ServerMessage) -> DomainMessage {
        DomainMessage::LiveTarget(Message::Wire {
            run: state.live_target.run,
            endpoint: state.endpoint.generation,
            received: Instant::now(),
            round_trip: Duration::ZERO,
            message,
        })
    }
    #[tokio::test]
    async fn live_root_presence_survives_unwritable_journal_and_stale_generation_never_dispatches()
     {
        let mut app = State::new("http://127.0.0.1:9".into());
        app.is_authenticated = true;
        let storage = tempfile::tempdir().unwrap();
        let blocked = storage.path().join("not-a-directory");
        std::fs::write(&blocked, "fixture").unwrap();
        app.domains.ui.state.companion_receiver =
            Some(crate::domains::companion_receiver::shell::Coordinator::new(
                ApiClient::new("http://127.0.0.1:9".into()),
                blocked.clone(),
            ));
        let target = Target {
            key: live::TargetKey {
                server_id: Uuid::new_v4(),
                account_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
            },
            receiver: ReceiverPresence {
                incarnation: Uuid::new_v4(),
                device_session_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
                device_name: "Desktop".into(),
                platform: ReceiverPlatform::Iced,
                sequence: 1,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
                state: PresenceState::Fresh,
            },
        };
        let event = wire(
            &app,
            ServerMessage::Welcome {
                version: 1,
                connection_id: Uuid::new_v4(),
                target: target.clone(),
                server_time: chrono::Utc::now(),
            },
        );
        drop(crate::update::update(&mut app, event));
        assert_eq!(app.live_target.target.as_ref(), Some(&target));
        assert_eq!(std::fs::read_to_string(blocked).unwrap(), "fixture");
        let mut snapshot = PlaybackSnapshot::new(
            SessionGeneration::new(2),
            PlaybackTarget::EXTERNAL_MPV,
            PlaybackCapabilities {
                seek: true,
                ..Default::default()
            },
        );
        snapshot.state = NativeState::Paused;
        app.domains.player.state.playback_generation =
            SessionGeneration::new(2);
        app.domains.player.state.external_mpv_snapshot = Some(snapshot);
        let request = Uuid::new_v4();
        let input = wire(
            &app,
            ServerMessage::Execute {
                id: request,
                controller_id: Uuid::new_v4(),
                incarnation: target.receiver.incarnation,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(5),
                action: Control::Seek {
                    generation: 1,
                    position_ms: 2000,
                },
            },
        );
        drop(crate::update::update(&mut app, input));
        assert!(app.live_target.pending.is_empty());
        assert_eq!(
            app.domains
                .player
                .state
                .playback_snapshot()
                .unwrap()
                .position,
            Duration::ZERO
        );
        let mut rx = app.live_target.rx.lock().await;
        let mut rejected = false;
        while let Ok(message) = rx.try_recv() {
            if matches!(message, ClientMessage::Result { id, outcome: ControlOutcome::Rejected, .. } if id == request)
            {
                rejected = true;
            }
        }
        assert!(rejected);
        drop(rx);
        // A completed local seek while paused is a native position event. It
        // must reach the live projection before the one-second playing cadence.
        app.live_target.sent_at = Instant::now();
        let snapshot = app
            .domains
            .player
            .state
            .external_mpv_snapshot
            .as_mut()
            .unwrap();
        snapshot.position = Duration::from_secs(18);
        snapshot.last_position_sequence =
            Some(ferrex_player_playback::contract::EventSequence::new(2));
        drop(crate::update::update(&mut app, DomainMessage::Tick));
        let mut rx = app.live_target.rx.lock().await;
        let mut position_pushed = false;
        while let Ok(message) = rx.try_recv() {
            if matches!(message, ClientMessage::Publish { state } if state.position.as_ref().is_some_and(|p| p.position_ms == 18_000))
            {
                position_pushed = true;
            }
        }
        assert!(position_pushed);
        drop(rx);
        let stale = wire(
            &app,
            ServerMessage::Welcome {
                version: 1,
                connection_id: Uuid::new_v4(),
                target,
                server_time: chrono::Utc::now(),
            },
        );
        revoke(&mut app);
        drop(crate::update::update(&mut app, stale));
        assert!(
            app.live_target.target.is_none(),
            "an old account callback cannot restore live authority"
        );
    }
}
