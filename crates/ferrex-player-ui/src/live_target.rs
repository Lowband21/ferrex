//! One live control surface on the existing desktop player update loop.
use crate::domains::companion_receiver::process_lifetime::{
    self, ProcessLease,
};
use crate::playback_runtime::{CompletionScope, Pending};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::companion::{
    connected::*,
    live::{
        self, ClientMessage, Control, ControlOutcome, ServerMessage, Target,
    },
};
use ferrex_player_api::{ApiClient, api_client::StreamEnd};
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
    Authority {
        run: Uuid,
        epoch: u64,
        incarnation: Uuid,
        revision: u64,
        result:
            Result<AuthorityRead, ferrex_player_api::companion::CompanionError>,
    },
    ProcessLease {
        run: Uuid,
        epoch: u64,
        lease: Arc<ProcessLease>,
    },
    ProcessLeaseUnavailable {
        run: Uuid,
        epoch: u64,
    },
    Wire {
        run: Uuid,
        epoch: u64,
        received: Instant,
        round_trip: Duration,
        message: ServerMessage,
    },
    /// The socket's run ended: why, for the connection host (D6), unless
    /// another instance replaced it.
    Disconnected {
        run: Uuid,
        epoch: u64,
        end: Option<StreamEnd>,
    },
    Tick,
}
/// One HTTP projection is used on negotiated servers. Legacy authority remains
/// a compatibility read only, never a second projection merged into new state.
#[derive(Clone, Debug)]
pub enum AuthorityRead {
    Projection {
        projection: SessionPlaybackProjection,
        sent_at: Instant,
        received_at: Instant,
    },
    Legacy(ReceiverPlaybackAuthority),
}

/// The new client path keeps legacy source available without constructing its root.
#[derive(Debug)]
pub struct Dormant {
    api: ApiClient,
    owner: std::cell::OnceCell<Owner>,
}
impl Dormant {
    pub fn new(api: ApiClient) -> Self {
        Self {
            api,
            owner: std::cell::OnceCell::new(),
        }
    }
}
impl std::ops::Deref for Dormant {
    type Target = Owner;
    fn deref(&self) -> &Owner {
        self.owner.get_or_init(|| Owner::new(self.api.clone()))
    }
}
impl std::ops::DerefMut for Dormant {
    fn deref_mut(&mut self) -> &mut Owner {
        self.owner.get_or_init(|| Owner::new(self.api.clone()));
        self.owner.get_mut().expect("initialized legacy owner")
    }
}

#[derive(Debug)]
pub struct Owner {
    pub process_lease: Option<Arc<ProcessLease>>,
    process_root: Option<std::path::PathBuf>,
    reliable: bool,
    // Negotiated for the authenticated binding, not the current socket. HTTP
    // recovery keeps publishing canonical stamps during reconnect.
    native_observations: bool,
    api: ApiClient,
    run: Uuid,
    tx: mpsc::Sender<ClientMessage>,
    rx: Arc<Mutex<mpsc::Receiver<ClientMessage>>>,
    pub target: Option<Target>,
    last: live::PlaybackState,
    sent_at: Instant,
    clock: Option<(chrono::DateTime<chrono::Utc>, Instant)>,
    overflow: Arc<std::sync::atomic::AtomicBool>,
}
impl Owner {
    pub fn native_observation_protocol(&self) -> bool {
        self.native_observations
    }
    pub fn reliable_protocol(&self) -> bool {
        self.reliable
    }
    pub fn new(api: ApiClient) -> Self {
        let (tx, rx) = mpsc::channel(128);
        Self {
            process_lease: None,
            process_root: dirs::data_local_dir()
                .map(|root| root.join("ferrex-player/receiver-process/v1")),
            reliable: false,
            native_observations: false,
            api,
            run: Uuid::new_v4(),
            tx,
            rx: Arc::new(Mutex::new(rx)),
            target: None,
            last: live::PlaybackState::idle(1, 1),
            sent_at: Instant::now(),
            clock: None,
            overflow: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
    pub(crate) fn send(&self, value: ClientMessage) {
        if self.tx.try_send(value).is_err() {
            self.overflow
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
}
#[derive(Clone)]
struct Connection {
    process_root: Option<std::path::PathBuf>,
    run: Uuid,
    epoch: u64,
    /// The host's run of this stream (D6): a new token runs it again.
    token: u64,
    api: ApiClient,
    rx: Arc<Mutex<mpsc::Receiver<ClientMessage>>>,
    overflow: Arc<std::sync::atomic::AtomicBool>,
}
impl Hash for Connection {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.run.hash(h);
        self.epoch.hash(h);
        self.token.hash(h);
    }
}
/// Only an authoritative HTTP capability response chooses the wire protocol.
/// Network failures and pre-Welcome closes never establish unsupported versions.
#[derive(Default)]
struct Negotiation {
    reliable: bool,
    native_observations: bool,
}
impl Negotiation {
    fn next_version(&self) -> u16 {
        if self.native_observations {
            live::NATIVE_OBSERVATION_PROTOCOL_VERSION
        } else if self.reliable {
            2
        } else {
            1
        }
    }
    fn capabilities(
        &mut self,
        native_observation_version: Option<u16>,
        reliable_transfer_version: Option<u16>,
    ) {
        self.native_observations = native_observation_version == Some(1);
        self.reliable = reliable_transfer_version == Some(2);
    }
}

/// How a companion request failure ends the socket's run (D6): a 401 on the
/// token it ran with, still the current one, asks for a refresh; no answer
/// or a transient one asks for a probe.
async fn companion_end(
    api: &ApiClient,
    bearer: Option<&str>,
    error: &ferrex_player_api::companion::CompanionError,
) -> StreamEnd {
    use ferrex_player_api::companion::Failure;
    match (error.status, error.failure) {
        (Some(401), _) => {
            let current = api.get_token().await.map(|t| t.access_token);
            if bearer.is_some() && current.as_deref() == bearer {
                StreamEnd::Unauthorized
            } else {
                StreamEnd::Refused
            }
        }
        (Some(408 | 429 | 500..=599), _) | (None, Failure::Transport) => {
            StreamEnd::Unreachable
        }
        _ => StreamEnd::Refused,
    }
}

/// The live control socket, while network actions are allowed (D6). Each run
/// connects once: it never retries on its own timer. It ends with
/// `Disconnected` naming why, and the connection host runs it again.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.is_authenticated
        || state.endpoint.draining()
        || !state.connection.network_actions()
    {
        return Subscription::none();
    }
    let tick = iced::time::every(Duration::from_secs(1))
        .map(|_| DomainMessage::LiveTarget(Message::Tick));
    let Some(token) = state
        .connection
        .stream(crate::connection::Stream::LiveTarget)
    else {
        return tick;
    };
    let owner = &state.live_target;
    let data = Connection {
        process_root: owner.process_root.clone(),
        run: owner.run,
        epoch: state.connection.epoch(),
        token,
        api: owner.api.clone(),
        rx: owner.rx.clone(),
        overflow: owner.overflow.clone(),
    };
    let events = Subscription::run_with(data, |data| {
        let data = data.clone();
        iced::stream::channel(128, async move |mut output| {
            let mut outgoing = data.rx.lock().await;
            let mut negotiation = Negotiation::default();
            let end = 'run: {
                let Some(root) = data.process_root.clone() else { return; };
                let lease = tokio::task::spawn_blocking(move || process_lifetime::acquire(root)).await;
                let lease = match lease {
                    Ok(Ok(lease)) => lease,
                    _ => {
                        if output.send(Message::ProcessLeaseUnavailable { run: data.run, epoch: data.epoch }).await.is_err() { return; }
                        // A local lock, not the server: nothing to check.
                        break 'run StreamEnd::Refused;
                    }
                };
                let process_run_id = lease.process_run_id();
                if output.send(Message::ProcessLease { run: data.run, epoch: data.epoch, lease }).await.is_err() { return; }
                while outgoing.try_recv().is_ok() {} // no old command/result crosses a connection
                data.overflow.store(false, std::sync::atomic::Ordering::Release);
                let mut welcomed = false;
                // Positive HTTP negotiation precedes Hello v3. A failed read is
                // not evidence of an older server; it ends the run without
                // downgrading.
                let bearer = data.api.get_token().await.map(|t| t.access_token);
                let session = match data.api.companion_session().await {
                    Ok(session) => session,
                    Err(error) => break 'run companion_end(&data.api, bearer.as_deref(), &error).await,
                };
                let capabilities = match session.connected_playback_capabilities() {
                    Ok(request) => request.send().await,
                    Err(error) => Err(error),
                };
                match capabilities {
                    Ok(capabilities) => negotiation.capabilities(capabilities.native_observation_version, capabilities.reliable_transfer_version),
                    Err(error) if error.code.as_deref() == Some("unsupported_protocol") => negotiation.capabilities(None, None),
                    Err(error) => break 'run companion_end(&data.api, bearer.as_deref(), &error).await,
                }
                let (mut sender, mut receiver) = match ferrex_player_api::companion::live::connect(session).await {
                    Ok(connection) => connection,
                    Err(error) => break 'run companion_end(&data.api, bearer.as_deref(), &error).await,
                };
                let protocol_version = negotiation.next_version();
                let mut ping_started = Instant::now();
                if sender.send(&ClientMessage::Hello { version: protocol_version, platform: ferrex_core::api::types::companion::ReceiverPlatform::Iced, run_id: if protocol_version >= 2 { process_run_id } else { data.run } }).await.is_err() {
                    break 'run StreamEnd::Unreachable;
                }
                let handshake_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                let mut pulse = tokio::time::interval(Duration::from_secs(10));
                loop {
                    if data.overflow.load(std::sync::atomic::Ordering::Acquire) { break 'run StreamEnd::Refused; }
                    tokio::select! {
                        received = receiver.next_event() => match received {
                            Ok(ferrex_player_api::companion::live::ReceiverEvent::Message(ServerMessage::Replaced)) => {
                                let _ = output.send(Message::Disconnected { run: data.run, epoch: data.epoch, end: None }).await;
                                // A newer application instance owns this device. Authentication
                                // or endpoint replacement creates a new subscription explicitly.
                                std::future::pending::<()>().await;
                                return;
                            },
                            Ok(ferrex_player_api::companion::live::ReceiverEvent::Message(message)) => {
                                if let ServerMessage::Welcome { version, .. } = &message {
                                    // A legacy socket must never coexist with stamped HTTP recovery.
                                    if *version != protocol_version { break 'run StreamEnd::Refused; }
                                    welcomed = true;
                                }
                                if output.send(Message::Wire { run: data.run, epoch: data.epoch, received: Instant::now(), round_trip: ping_started.elapsed(), message }).await.is_err() { return; }
                            }
                            Ok(ferrex_player_api::companion::live::ReceiverEvent::Closed) | Err(_) => break 'run StreamEnd::Unreachable,
                        },
                        message = outgoing.recv() => match message {
                            Some(message) => if sender.send(&message).await.is_err() { break 'run StreamEnd::Unreachable; },
                            None => return,
                        },
                        _ = tokio::time::sleep_until(handshake_deadline), if !welcomed => break 'run StreamEnd::Unreachable,
                        _ = pulse.tick() => { ping_started = Instant::now(); if sender.send(&ClientMessage::Ping).await.is_err() { break 'run StreamEnd::Unreachable; } },
                    }
                }
            };
            let _ = output.send(Message::Disconnected { run: data.run, epoch: data.epoch, end: Some(end) }).await;
        })
    }).map(|message| DomainMessage::LiveTarget(message));
    Subscription::batch([events, tick])
}

pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    if !state.is_authenticated || state.endpoint.draining() {
        return Task::none();
    }
    let (message, received, round_trip) = match message {
        Message::Tick => return refresh_authority(state),
        Message::Authority {
            run,
            epoch,
            incarnation,
            revision,
            result,
        } if run == state.live_target.run
            && epoch == state.connection.epoch()
            && state.playback_runtime.authority_read_current(revision)
            && state
                .live_target
                .target
                .as_ref()
                .is_some_and(|t| t.receiver.incarnation == incarnation) =>
        {
            state.playback_runtime.authority_reading = false;
            match result {
                Ok(AuthorityRead::Projection {
                    projection,
                    sent_at,
                    received_at,
                }) => {
                    state.playback_runtime.projection_supported = Some(true);
                    if !state.playback_runtime.accept_projection(
                        projection,
                        sent_at,
                        received_at,
                    ) {
                        log::warn!(
                            "Rejected inconsistent or superseded playback projection"
                        );
                    }
                }
                Ok(AuthorityRead::Legacy(authority)) => {
                    state.playback_runtime.projection_supported = Some(false);
                    state.playback_runtime.replace_authority(authority);
                }
                Err(_) => {} // a transport failure does not erase confirmed capability or authority
            }
            return Task::none();
        }
        Message::ProcessLease { run, epoch, lease }
            if run == state.live_target.run
                && epoch == state.connection.epoch() =>
        {
            state.live_target.process_lease = Some(lease);
            return Task::none();
        }
        Message::ProcessLeaseUnavailable { run, epoch }
            if run == state.live_target.run
                && epoch == state.connection.epoch() =>
        {
            state.domains.ui.state.error_message = Some("Another Ferrex process owns playback on this device. Close it before enabling remote playback here.".into());
            return Task::none();
        }
        Message::Disconnected { run, epoch, end }
            if run == state.live_target.run
                && epoch == state.connection.epoch() =>
        {
            state.live_target.target = None;
            state.live_target.reliable = false;
            state.playback_runtime.disconnect();
            return end.map_or_else(Task::none, |end| {
                Task::done(DomainMessage::Connection(
                    crate::connection::Message::StreamEnded {
                        stream: crate::connection::Stream::LiveTarget,
                        end,
                    },
                ))
            });
        }
        Message::Wire {
            run,
            epoch,
            received,
            round_trip,
            message,
        } if run == state.live_target.run
            && epoch == state.connection.epoch() =>
        {
            (message, received, round_trip)
        }
        _ => return Task::none(),
    };
    match message {
        ServerMessage::Welcome {
            version,
            target,
            server_time,
            ..
        } => {
            state.live_target.reliable = matches!(version, 2 | 3);
            state.live_target.native_observations =
                version == live::NATIVE_OBSERVATION_PROTOCOL_VERSION;
            if let Some(receiver) = state.playback_runtime.operations.as_mut() {
                receiver.native_observation_protocol(
                    state.live_target.native_observations,
                );
            }
            state.live_target.clock = Some((
                server_time
                    + chrono::Duration::from_std(round_trip)
                        .unwrap_or_default(),
                received,
            ));
            state.live_target.target = Some(target);
            state.live_target.sent_at = Instant::now() - Duration::from_secs(1);
            return refresh_authority(state);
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
            session,
            control_epoch,
            ..
        } => {
            state
                .playback_runtime
                .seen
                .retain(|(_, deadline)| *deadline > Instant::now());
            if state
                .playback_runtime
                .seen
                .iter()
                .any(|(known, _)| *known == id)
            {
                return Task::none();
            }
            // Prepare may already own a server session while its authorized
            // decoder is still empty. Stop can close that exact idle owner;
            // ordinary controls still require the published native context.
            let stop_empty = matches!(action, Control::Stop)
                && session.is_some()
                && state
                    .domains
                    .player
                    .state
                    .capture_empty_companion_runtime()
                    .is_ok();
            let owner = &state.live_target;
            let runtime = &state.playback_runtime;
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
                && (!owner.reliable
                    || matches!(action, Control::Stop)
                    || state.playback_runtime.operations.as_ref().is_none_or(
                        |r| r.live_control_epoch_current(control_epoch),
                    ))
                && (!owner.reliable
                    || runtime.authority.as_ref().is_some_and(|a| {
                        a.incarnation == incarnation
                            && a.control_epoch == control_epoch
                            && a.session == session
                            && (stop_empty
                                || a.context
                                    == crate::companion_receiver_root::inputs(
                                        state,
                                    )
                                    .0)
                    }))
                && action.valid()
                && action.generation().is_none_or(|g| {
                    snapshot.is_some_and(|s| s.generation.get() == g)
                })
                && player.has_internal_session()
                && snapshot.is_some()
                && runtime.pending.len() < live::MAX_PENDING
                && runtime.seen.len() < 256;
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
                Control::Stop => Some(PlayerMessage::Stop),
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
                .playback_runtime
                .seen
                .push_back((id, Instant::now() + Duration::from_secs(5)));
            let scope = CompletionScope::capture(
                &action,
                snapshot.generation.get(),
                session,
                crate::companion_receiver_root::inputs(state).0,
            );
            state.playback_runtime.pending.push(Pending {
                id,
                action,
                scope,
                deadline: Instant::now() + remaining,
                seek_after,
                dispatched: input.is_none(),
            });
            // Execute on this same update turn, in the same ordering as local input.
            state.playback_runtime.dispatching = Some(id);
            let task = input.map_or_else(Task::none, |input| {
                crate::update::update(state, DomainMessage::Player(input))
            });
            state.playback_runtime.dispatching = None;
            return task;
        }
        ServerMessage::Cancel { id } => {
            state.playback_runtime.pending.retain(|p| p.id != id);
            state
                .playback_runtime
                .deferred
                .retain(|p| p.origin != Some(id));
        }
        ServerMessage::DurableChanged => {
            if let Some(receiver) = state.playback_runtime.operations.as_mut() {
                receiver.wake();
            }
            return crate::companion_receiver_root::tick(state);
        }
        _ => {}
    }
    Task::none()
}

fn refresh_authority(state: &mut State) -> Task<DomainMessage> {
    let owner = &state.live_target;
    let runtime = &mut state.playback_runtime;
    if runtime.authority_reading || Instant::now() < runtime.next_authority {
        return Task::none();
    }
    let Some(incarnation) =
        owner.target.as_ref().map(|t| t.receiver.incarnation)
    else {
        return Task::none();
    };
    let revision = runtime.begin_authority_read();
    runtime.next_authority = Instant::now() + Duration::from_secs(1);
    let support = runtime
        .projection_supported
        .filter(|_| Instant::now() < runtime.next_capability);
    if support.is_none() {
        runtime.next_capability = Instant::now() + Duration::from_secs(60);
    }
    let run = owner.run;
    let epoch = state.connection.epoch();
    let api = owner.api.clone();
    Task::perform(
        async move {
            let result = async {
                let session = api.companion_session().await?;
                let projection_supported = match support {
                    Some(supported) => supported,
                    None => match session
                        .connected_playback_capabilities()?
                        .send()
                        .await
                    {
                        Ok(capabilities) => {
                            capabilities.playback_session_version
                                == Some(PLAYBACK_SESSION_VERSION)
                        }
                        Err(error)
                            if error.code.as_deref()
                                == Some("unsupported_protocol") =>
                        {
                            false
                        }
                        Err(error) => return Err(error),
                    },
                };
                if projection_supported {
                    let sent_at = Instant::now();
                    let projection = session
                        .connected_own_playback(incarnation)?
                        .send()
                        .await?;
                    Ok(AuthorityRead::Projection {
                        projection,
                        sent_at,
                        received_at: Instant::now(),
                    })
                } else {
                    Ok(AuthorityRead::Legacy(
                        session
                            .connected_own_authority(incarnation)?
                            .send()
                            .await?,
                    ))
                }
            }
            .await;
            Message::Authority {
                run,
                epoch,
                incarnation,
                revision,
                result,
            }
        },
        |message| DomainMessage::LiveTarget(message),
    )
}

pub fn publish(state: &mut State) {
    if !state.is_authenticated || state.live_target.target.is_none() {
        return;
    }
    if state.playback_runtime.stop_pending
        || state
            .playback_runtime
            .operations
            .as_ref()
            .is_some_and(|receiver| receiver.native_publication_deferred())
    {
        // No transport may expose a replacement allocation before its original
        // command authorization is committed or conclusively reconciled.
        expire_pending_controls(state);
        return;
    }
    let context = crate::companion_receiver_root::inputs(state).0;
    let authoritative = if state.live_target.reliable {
        state
            .playback_runtime
            .operations
            .as_mut()
            .and_then(|receiver| {
                receiver.project_live_snapshot(
                    &mut state.domains.player.state,
                    context.clone(),
                )
            })
    } else {
        None
    };
    if let Some(receiver) = state.playback_runtime.operations.as_mut() {
        for (id, observed) in receiver.take_live_control_results() {
            state.playback_runtime.native_controls.remove(&id);
            if !observed {
                state
                    .playback_runtime
                    .pending
                    .retain(|pending| pending.id != id);
                state.live_target.send(ClientMessage::Result {
                    id,
                    outcome: ControlOutcome::Rejected,
                    state_sequence: None,
                });
            }
        }
    }
    if state.live_target.native_observation_protocol()
        && authoritative.as_ref().is_none_or(|snapshot| {
            snapshot.native_observation_revision.is_none()
        })
    {
        // Epoch synchronization or an in-flight sealed getter may withhold the
        // canonical frame. Never dress raw newer state in an older stamp.
        expire_pending_controls(state);
        return;
    }
    let player = &state.domains.player.state;
    let raw = player.playback_snapshot();
    let owner = &mut state.live_target;
    let runtime = &mut state.playback_runtime;
    let mut snapshot = live::PlaybackState::idle(
        owner.last.sequence,
        player.playback_generation.get().max(1),
    );
    if owner.reliable {
        if let Some(authority) = runtime.authority.as_ref() {
            snapshot.session = authority.session.clone();
            snapshot.control_epoch = authority.control_epoch;
        }
    }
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
    if let Some(projected) = authoritative {
        if let Some(authority) = runtime.authority.as_ref() {
            if authority.context == projected.context
                && authority.control_epoch < projected.fence.control_epoch
            {
                let mut advanced = authority.clone();
                advanced.control_epoch = projected.fence.control_epoch;
                runtime.replace_authority(advanced);
            }
        }
        copy_native_frame(&mut snapshot, projected);
    }
    let completed = runtime.observe_commands(
        &snapshot,
        raw.and_then(|sample| sample.last_seek_completion_sequence)
            .map(|sequence| sequence.get()),
        Instant::now(),
    );
    if publication_due(
        &snapshot,
        &owner.last,
        owner.sent_at.elapsed(),
        !completed.is_empty(),
    ) {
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

fn publication_due(
    snapshot: &live::PlaybackState,
    previous: &live::PlaybackState,
    elapsed: Duration,
    completed: bool,
) -> bool {
    let mut structural = snapshot.clone();
    structural.position = previous.position.clone();
    // A position-only native revision must not turn the ordinary sample cadence
    // into a publication on every UI tick. State/track/context changes remain immediate.
    structural.native_observation_revision =
        previous.native_observation_revision;
    structural != *previous
        || (snapshot.state != RuntimeState::Playing
            && snapshot.position != previous.position)
        || elapsed >= Duration::from_secs(1)
        || completed
}

/// Copy the captured canonical frame verbatim. Session/ownership and each
/// transport's delivery sequence stay separate from the native observation.
fn copy_native_frame(
    snapshot: &mut live::PlaybackState,
    projected: ReceiverSnapshot,
) {
    snapshot.native_observation_revision =
        projected.native_observation_revision;
    snapshot.generation = projected.fence.local_generation;
    snapshot.control_epoch = projected.fence.control_epoch;
    snapshot.context = projected.context;
    snapshot.state = projected.state;
    snapshot.position = projected.position;
    snapshot.volume = projected.volume;
    snapshot.audio_tracks = projected.audio_tracks;
    snapshot.subtitle_tracks = projected.subtitle_tracks;
    snapshot.selected_audio = projected.selected_audio;
    snapshot.selected_subtitle = projected.selected_subtitle;
    snapshot.capabilities = projected.capabilities;
}

fn expire_pending_controls(state: &mut State) {
    let mut expired = Vec::new();
    state.playback_runtime.pending.retain(|pending| {
        if Instant::now() >= pending.deadline {
            expired.push(pending.id);
            false
        } else {
            true
        }
    });
    for id in expired {
        state.playback_runtime.native_controls.remove(&id);
        state.live_target.send(ClientMessage::Result {
            id,
            outcome: ControlOutcome::Expired,
            state_sequence: None,
        });
    }
}

/// Retire every queued callback and pending input before another account can
/// start a connection. Device selection belongs to the controller's account.
pub fn revoke(state: &mut State) {
    let api = state.live_target.api.clone();
    state.playback_runtime.disconnect();
    state.playback_runtime.projection_supported = None;
    state.playback_runtime.next_capability = Instant::now();
    state.playback_runtime.deferred.clear();
    state.playback_runtime.seen.clear();
    state.live_target = Dormant::new(api);
}
pub fn accept_native_stop_authority(
    state: &mut State,
    authority: ReceiverPlaybackAuthority,
) {
    if state
        .live_target
        .target
        .as_ref()
        .is_some_and(|t| t.receiver.incarnation == authority.incarnation)
    {
        let newer =
            state
                .playback_runtime
                .authority
                .as_ref()
                .is_some_and(|current| {
                    current.control_epoch > authority.control_epoch
                        || (current.control_epoch == authority.control_epoch
                            && current.session.is_some())
                });
        if !newer {
            state.playback_runtime.replace_authority(authority);
        }
        state.playback_runtime.stop_pending = false;
        state.playback_runtime.next_authority = Instant::now();
        state.live_target.sent_at = Instant::now() - Duration::from_secs(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_observation_negotiation_uses_authoritative_capabilities() {
        let mut negotiation = Negotiation::default();
        negotiation.capabilities(None, Some(2));
        assert_eq!(negotiation.next_version(), 2);
        negotiation.capabilities(Some(1), Some(2));
        assert_eq!(negotiation.next_version(), 3);
        assert_eq!(
            negotiation.next_version(),
            3,
            "pre-Welcome close and network failure never downgrade confirmed support"
        );
        negotiation.capabilities(None, Some(2));
        assert_eq!(
            negotiation.next_version(),
            2,
            "explicit older-server capability permits v2 wire shape"
        );
        negotiation.capabilities(None, None);
        assert_eq!(
            negotiation.next_version(),
            1,
            "only explicit legacy capabilities permit v1"
        );
    }

    use super::*;
    use ferrex_core::api::types::companion::{
        PresenceState, ReceiverPlatform, ReceiverPresence,
    };
    use ferrex_player_playback::contract::{
        PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
        SessionGeneration,
    };

    #[tokio::test]
    async fn native_observation_waits_for_canonical_frame_but_expires_commands()
    {
        let mut app = State::new("http://127.0.0.1:9".into());
        app.is_authenticated = true;
        app.playback_runtime.operations = None;
        app.live_target.reliable = true;
        app.live_target.native_observations = true;
        app.live_target.target = Some(Target {
            key: live::TargetKey {
                server_id: Uuid::new_v4(),
                account_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
            },
            receiver: ReceiverPresence {
                incarnation: Uuid::new_v4(),
                device_session_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
                device_name: "Disposable observation fixture".into(),
                platform: ReceiverPlatform::Iced,
                sequence: 1,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
                state: PresenceState::Fresh,
            },
        });
        app.live_target.last.native_observation_revision = Some(8);
        app.live_target.last.state = RuntimeState::Playing;
        let mut raw = PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::EXTERNAL_MPV,
            PlaybackCapabilities::default(),
        );
        raw.state = NativeState::Paused;
        app.domains.player.state.external_mpv_snapshot = Some(raw);
        let request = Uuid::new_v4();
        app.playback_runtime
            .pending
            .push(crate::playback_runtime::Pending {
                id: request,
                action: Control::Pause,
                scope: crate::playback_runtime::CompletionScope::Device,
                deadline: Instant::now() - Duration::from_millis(1),
                seek_after: 0,
                dispatched: true,
            });
        publish(&mut app);
        assert_eq!(app.live_target.last.native_observation_revision, Some(8));
        assert_eq!(
            app.live_target.last.state,
            RuntimeState::Playing,
            "raw paused fallback cannot reuse a playing stamp"
        );
        assert!(app.playback_runtime.pending.is_empty());
        let mut rx = app.live_target.rx.lock().await;
        assert!(
            matches!(rx.try_recv(), Ok(ClientMessage::Result { id, outcome: ControlOutcome::Expired, .. }) if id == request)
        );
        assert!(
            rx.try_recv().is_err(),
            "no unstamped fallback publication on negotiated v3"
        );
    }

    #[tokio::test]
    async fn native_observation_support_survives_socket_reconnect_and_ends_at_revoke()
     {
        let mut app = State::new("http://127.0.0.1:9".into());
        app.is_authenticated = true;
        app.playback_runtime.operations = None;
        app.live_target.native_observations = true;
        app.live_target.reliable = true;
        let message = Message::Disconnected {
            run: app.live_target.run,
            epoch: app.connection.epoch(),
            end: Some(StreamEnd::Unreachable),
        };
        drop(update(&mut app, message));
        assert!(!app.live_target.reliable_protocol());
        assert!(
            app.live_target.native_observation_protocol(),
            "HTTP observation support survives transient WS loss"
        );
        revoke(&mut app);
        assert!(
            !app.live_target.native_observation_protocol(),
            "a different authenticated binding renegotiates"
        );
    }

    #[test]
    fn native_observation_position_only_change_keeps_publication_cadence() {
        let mut previous = live::PlaybackState::idle(12, 1);
        previous.state = RuntimeState::Playing;
        previous.native_observation_revision = Some(10);
        previous.position = Some(ConfirmedPosition {
            event_sequence: 7,
            position_ms: 1234,
            duration_ms: None,
        });
        let mut current = previous.clone();
        current.native_observation_revision = Some(11);
        current.position.as_mut().unwrap().event_sequence += 1;
        current.position.as_mut().unwrap().position_ms += 10;
        assert!(!publication_due(&current, &previous, Duration::ZERO, false));
        assert!(publication_due(
            &current,
            &previous,
            Duration::from_secs(1),
            false
        ));
        assert!(publication_due(&current, &previous, Duration::ZERO, true));
        current.state = RuntimeState::Paused;
        assert!(
            publication_due(&current, &previous, Duration::ZERO, false),
            "state-only change is immediate even with the same position watermark"
        );
        previous.state = RuntimeState::Paused;
        assert!(
            publication_due(&current, &previous, Duration::ZERO, false),
            "paused seeks remain immediate"
        );
    }

    #[test]
    fn native_observation_copies_one_frame_without_transport_retagging() {
        let captured = ReceiverSnapshot {
            native_observation_revision: Some(29),
            version: 1,
            fence: ReceiverFence {
                incarnation: Uuid::new_v4(),
                local_generation: 3,
                control_epoch: 4,
            },
            sequence: 100,
            context: None,
            state: RuntimeState::Paused,
            position: Some(ConfirmedPosition {
                event_sequence: 7,
                position_ms: 1234,
                duration_ms: None,
            }),
            volume: Some(PlayerVolume {
                level: 501,
                muted: true,
            }),
            audio_tracks: vec![Track {
                id: "a".into(),
                label: "Audio".into(),
                language: Some("en".into()),
            }],
            subtitle_tracks: vec![Track {
                id: "s".into(),
                label: "Subtitle".into(),
                language: None,
            }],
            selected_audio: Some("a".into()),
            selected_subtitle: Some("s".into()),
            capabilities: ReceiverCapabilities::default(),
        };
        let mut live = live::PlaybackState::idle(900, 1);
        copy_native_frame(&mut live, captured.clone());
        assert_eq!(live.sequence, 900);
        assert_eq!(captured.sequence, 100);
        let http = serde_json::to_value(&captured).unwrap();
        let ws = serde_json::to_value(&live).unwrap();
        for field in [
            "native_observation_revision",
            "context",
            "state",
            "position",
            "volume",
            "audio_tracks",
            "subtitle_tracks",
            "selected_audio",
            "selected_subtitle",
            "capabilities",
        ] {
            assert_eq!(
                http[field], ws[field],
                "canonical field {field} must be identical on both transports"
            );
        }
        assert_eq!(captured.fence.local_generation, live.generation);
    }

    fn wire(state: &State, message: ServerMessage) -> DomainMessage {
        DomainMessage::LiveTarget(Message::Wire {
            run: state.live_target.run,
            epoch: state.connection.epoch(),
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
        app.playback_runtime.operations =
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
                session: None,
                control_epoch: 0,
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
        assert!(app.playback_runtime.pending.is_empty());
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
    #[cfg(all(feature = "mpv", target_os = "linux"))]
    #[tokio::test]
    #[ignore = "requires linked libmpv; uses an empty disposable decoder"]
    async fn idle_native_stop_keeps_authority_fences_and_joins_actual_worker() {
        use ferrex_core::{
            api::types::channels::{
                CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
            },
            player_prelude::{MediaID, MovieID},
        };
        use ferrex_player_playback::{
            channel_mode::OrdinaryViewingBinding, contract::BackendRequest,
        };
        let mut app = State::new("http://127.0.0.1:9".into());
        app.is_authenticated = true;
        app.live_target.reliable = true;
        let incarnation = Uuid::new_v4();
        app.live_target.target = Some(Target {
            key: live::TargetKey {
                server_id: Uuid::new_v4(),
                account_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
            },
            receiver: ReceiverPresence {
                incarnation,
                device_session_id: Uuid::new_v4(),
                client_device_id: Uuid::new_v4(),
                device_name: "Disposable empty receiver".into(),
                platform: ReceiverPlatform::Iced,
                sequence: 1,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
                state: PresenceState::Fresh,
            },
        });
        let session = PlaybackSessionFence {
            id: Uuid::new_v4(),
            ownership_revision: 1,
        };
        app.playback_runtime.authority = Some(ReceiverPlaybackAuthority {
            incarnation,
            control_epoch: 9,
            session: Some(session.clone()),
            context: Some(PlaybackContext::Ordinary {
                binding: OrdinaryViewingBinding {
                    version: 1,
                    viewing_id: Uuid::new_v4(),
                    media_id: MediaID::Movie(MovieID::new_uuid()),
                    canonical_media_key: CanonicalMediaKey::Movie {
                        provider: CanonicalProvider::Tmdb,
                        movie_id: 550,
                    },
                    device_id: Uuid::new_v4(),
                    delivery_id: Uuid::new_v4(),
                    server_generation: 1,
                    revision: 1,
                    progress_policy: ChannelProgressPolicy::Ordinary,
                },
            }),
        });
        app.live_target.clock = Some((chrono::Utc::now(), Instant::now()));
        app.domains.player.state.backend_request =
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
        let request = app
            .domains
            .player
            .state
            .reserve_empty_companion_runtime()
            .unwrap();
        let built = tokio::task::spawn_blocking(move || request.build())
            .await
            .unwrap()
            .unwrap();
        app.domains
            .player
            .state
            .install_empty_companion_runtime(built)
            .unwrap();
        let owner = app.domains.player.state.native_owner_identity().unwrap();
        assert!(crate::companion_receiver_root::inputs(&app).0.is_none());
        for (epoch, accepted) in [(8, false), (9, true)] {
            let id = Uuid::new_v4();
            let event = wire(
                &app,
                ServerMessage::Execute {
                    id,
                    controller_id: Uuid::new_v4(),
                    incarnation,
                    expires_at: chrono::Utc::now()
                        + chrono::Duration::seconds(5),
                    session: Some(session.clone()),
                    control_epoch: epoch,
                    action: Control::Stop,
                },
            );
            drop(crate::update::update(&mut app, event));
            assert_eq!(
                app.playback_runtime
                    .pending
                    .iter()
                    .any(|p| p.id == id && p.dispatched),
                accepted
            );
            if !accepted {
                assert!(app.domains.player.state.has_internal_session());
            }
        }
        assert!(!app.domains.player.state.has_internal_session());
        let until = Instant::now() + Duration::from_secs(5);
        while app
            .domains
            .player
            .state
            .take_companion_worker_join(owner)
            .is_none()
        {
            assert!(
                Instant::now() < until,
                "Stop must join the real empty owner"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            app.playback_runtime.stop_pending,
            "native join alone cannot claim the server Stop acknowledgement"
        );
    }
}
