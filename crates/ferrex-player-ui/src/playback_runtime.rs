//! Process-local playback execution owner. Local UI, media input and remote
//! transports share admission, deadlines, cancellation and observed completion.
//! Durable protocol adapters live here, independently of visible UI state.
use crate::domains::companion_receiver::shell::Coordinator;
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::companion::connected::RuntimeState;
use ferrex_core::api::types::companion::{
    connected::{
        PLAYBACK_SESSION_VERSION, PlaybackContext, PlaybackSessionFence,
        ReceiverPlaybackAuthority, SessionPlaybackProjection,
    },
    live::{self, Control, ControlOutcome},
};
use ferrex_player_api::ApiClient;
use ferrex_player_playback::messages::PlayerMessage;
use iced::Task;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Run two generated inputs through the same protected loopback resource
/// as normal playback. No account, file or remote connection is involved.
#[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
pub fn probe_audio(speakers: bool) -> Result<(), &'static str> {
    use ferrex_connect::local_resource::LocalResource;
    use ferrex_player_playback::{audio_probe, contract::PlaybackSource};
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|_| "Cannot start the audio resource runtime")?;
    audio_probe::run(speakers, |data| {
        let local = runtime
            .block_on(LocalResource::start(
                data.len() as u64,
                "audio/wav",
                move |start, end| {
                    let bytes = data
                        .get(start as usize..=end as usize)
                        .map(<[u8]>::to_vec);
                    async move {
                        bytes.ok_or_else(|| {
                            std::io::ErrorKind::InvalidInput.into()
                        })
                    }
                },
            ))
            .map_err(|_| "Cannot serve the audio calibration on loopback")?;
        let source = PlaybackSource::new(local.url().clone())
            .with_header("Authorization", local.authorization())
            .with_audio_only(true);
        Ok((local, source))
    })
}

#[derive(Debug)]
pub struct Runtime {
    pub(crate) operations: Option<Coordinator>,
    pub(crate) authority: Option<ReceiverPlaybackAuthority>,
    pub(crate) authority_reading: bool,
    authority_revision: u64,
    pub(crate) projection_supported: Option<bool>,
    pub(crate) next_capability: Instant,
    projection: Option<SessionObservation>,
    pub(crate) next_authority: Instant,
    pub(crate) stop_pending: bool,
    pub(crate) pending: Vec<Pending>,
    pub(crate) seen: std::collections::VecDeque<(Uuid, Instant)>,
    pub(crate) deferred: std::collections::VecDeque<DeferredInput>,
    pub(crate) dispatching: Option<Uuid>,
    pub(crate) native_controls: std::collections::HashSet<Uuid>,
    pub(crate) draining: bool,
}

impl Runtime {
    pub(crate) fn new(api: ApiClient) -> Self {
        Self {
            operations: Coordinator::from_standard_storage(api),
            authority: None,
            authority_reading: false,
            authority_revision: 0,
            projection_supported: None,
            next_capability: Instant::now(),
            projection: None,
            next_authority: Instant::now(),
            stop_pending: false,
            pending: vec![],
            seen: Default::default(),
            deferred: Default::default(),
            dispatching: None,
            native_controls: Default::default(),
            draining: false,
        }
    }

    /// Current server intent/ownership and native observations remain separate.
    pub fn session_projection(&self) -> Option<&SessionPlaybackProjection> {
        self.projection.as_ref().map(|sample| &sample.projection)
    }

    pub fn projection_exchange(&self) -> Option<(Instant, Instant)> {
        self.projection
            .as_ref()
            .map(|sample| (sample.sent_at, sample.received_at))
    }

    pub(crate) fn begin_authority_read(&mut self) -> u64 {
        self.authority_revision = self.authority_revision.wrapping_add(1);
        self.authority_reading = true;
        self.authority_revision
    }

    pub(crate) fn authority_read_current(&self, revision: u64) -> bool {
        self.authority_reading && revision == self.authority_revision
    }

    pub(crate) fn replace_authority(
        &mut self,
        authority: ReceiverPlaybackAuthority,
    ) {
        // A synchronous Stop/closure invalidates reads that began before it.
        self.authority_revision = self.authority_revision.wrapping_add(1);
        self.authority_reading = false;
        self.authority = Some(authority);
        self.projection = None;
    }

    pub(crate) fn disconnect(&mut self) {
        self.authority_revision = self.authority_revision.wrapping_add(1);
        self.authority_reading = false;
        self.authority = None;
        self.projection = None;
        self.pending.clear();
        self.native_controls.clear();
        self.deferred.retain(|input| input.origin.is_none());
    }

    pub(crate) fn accept_projection(
        &mut self,
        projection: SessionPlaybackProjection,
        sent_at: Instant,
        received_at: Instant,
    ) -> bool {
        let clock = &projection.server_clock;
        if projection.version != PLAYBACK_SESSION_VERSION
            || clock.clock_id.is_nil()
            || clock.received_at_us > clock.sent_at_us
            || received_at < sent_at
            || self.authority.as_ref().is_some_and(|current| {
                current.incarnation == projection.output.incarnation
                    && current.control_epoch
                        > projection.output.fence.control_epoch
            })
            || projection.output.incarnation
                != projection.observation.fence.incarnation
            || projection.output.fence != projection.observation.fence
            || projection.timeline.as_ref().is_some_and(|timeline| {
                timeline.clock_id != clock.clock_id
                    || timeline
                        .position_at(clock.clock_id, timeline.anchor_time_us)
                        .is_err()
            })
            || projection.session.as_ref().is_some_and(|session| {
                session.owner_incarnation != projection.output.incarnation
                    || session.owner_client_device_id
                        != projection.output.client_device_id
                    || Some(session.ownership_revision)
                        != projection.output.ownership_revision
            })
        {
            return false;
        }
        self.authority = Some(ReceiverPlaybackAuthority {
            incarnation: projection.output.incarnation,
            control_epoch: projection.output.fence.control_epoch,
            session: projection.session.as_ref().map(|session| {
                PlaybackSessionFence {
                    id: session.id,
                    ownership_revision: session.ownership_revision,
                }
            }),
            context: projection.observation.context.clone(),
        });
        self.projection = Some(SessionObservation {
            projection,
            sent_at,
            received_at,
        });
        true
    }
    /// A dispatched intent is complete only after its actual native observation.
    pub(crate) fn observe_commands(
        &mut self,
        snapshot: &live::PlaybackState,
        seek_completion: Option<u64>,
        now: Instant,
    ) -> Vec<(Uuid, ControlOutcome)> {
        let mut completed = Vec::new();
        self.pending.retain(|pending| {
            let observed = pending.dispatched
                && !self.native_controls.contains(&pending.id)
                && !pending.scope.superseded(snapshot)
                && match &pending.action {
                    Control::Stop => {
                        snapshot.state == RuntimeState::Idle
                            && self.authority.as_ref().is_some_and(|a| {
                                a.session.is_none() && a.context.is_none()
                            })
                    }
                    Control::Play => snapshot.state == RuntimeState::Playing,
                    Control::Pause => snapshot.state == RuntimeState::Paused,
                    Control::SetVolume { level } => snapshot
                        .volume
                        .as_ref()
                        .is_some_and(|v| v.level.abs_diff(*level) <= 1),
                    Control::SetMuted { muted } => snapshot
                        .volume
                        .as_ref()
                        .is_some_and(|v| v.muted == *muted),
                    Control::Seek {
                        generation,
                        position_ms,
                    } => {
                        snapshot.generation == *generation
                            && snapshot.position.as_ref().is_some_and(|p| {
                                p.position_ms.abs_diff(*position_ms) <= 1000
                            })
                            && seek_completion.is_some_and(|sequence| {
                                sequence > pending.seek_after
                            })
                    }
                    Control::SelectAudio {
                        generation,
                        track_id,
                    } => {
                        snapshot.generation == *generation
                            && snapshot.selected_audio.as_ref()
                                == Some(track_id)
                    }
                    Control::SelectSubtitle {
                        generation,
                        track_id,
                    } => {
                        snapshot.generation == *generation
                            && snapshot.selected_subtitle == *track_id
                    }
                };
            let obsolete = pending.scope.superseded(snapshot);
            let expired = now >= pending.deadline;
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
        for (id, _) in &completed {
            self.native_controls.remove(id);
        }
        completed
    }

    pub fn has_receiver(&self) -> bool {
        self.operations.is_some()
    }
}

/// Request/response bounds are retained in the client's monotonic domain.
/// No wall-clock conversion or invented end-to-end rendering accuracy is used.
#[derive(Debug)]
struct SessionObservation {
    projection: SessionPlaybackProjection,
    sent_at: Instant,
    received_at: Instant,
}

/// Playback controls belong to the admitted output and media. Device volume is
/// deliberately independent of media; Stop confirms closure of the old output.
#[derive(Debug)]
pub(crate) enum CompletionScope {
    Playback {
        generation: u64,
        session: Option<PlaybackSessionFence>,
        context: Option<PlaybackContext>,
    },
    Device,
    Closure,
}
impl CompletionScope {
    pub(crate) fn capture(
        action: &Control,
        generation: u64,
        session: Option<PlaybackSessionFence>,
        context: Option<PlaybackContext>,
    ) -> Self {
        match action {
            Control::SetVolume { .. } | Control::SetMuted { .. } => {
                Self::Device
            }
            Control::Stop => Self::Closure,
            _ => Self::Playback {
                generation,
                session,
                context,
            },
        }
    }
    fn admits_output(
        &self,
        generation_now: u64,
        session_now: &Option<PlaybackSessionFence>,
        context_now: &Option<PlaybackContext>,
    ) -> bool {
        match self {
            Self::Playback {
                generation,
                session,
                context,
            } => {
                *generation == generation_now
                    && session == session_now
                    && context == context_now
            }
            Self::Device | Self::Closure => true,
        }
    }
    fn superseded(&self, snapshot: &live::PlaybackState) -> bool {
        !self.admits_output(
            snapshot.generation,
            &snapshot.session,
            &snapshot.context,
        )
    }
}

#[derive(Debug)]
pub(crate) struct Pending {
    pub(crate) id: Uuid,
    pub(crate) action: Control,
    pub(crate) scope: CompletionScope,
    pub(crate) deadline: Instant,
    pub(crate) seek_after: u64,
    pub(crate) dispatched: bool,
}
#[derive(Debug)]
pub(crate) struct DeferredInput {
    pub(crate) input: DomainMessage,
    pub(crate) origin: Option<Uuid>,
    pub(crate) deadline: Instant,
    pub(crate) generation: Option<u64>,
}
fn ordinary_input(input: &PlayerMessage) -> bool {
    changes_output(input)
        || matches!(
            input,
            PlayerMessage::Play
                | PlayerMessage::Pause
                | PlayerMessage::PlayPause
                | PlayerMessage::VideoClicked
                | PlayerMessage::Seek(_)
                | PlayerMessage::SeekTo(_)
                | PlayerMessage::SeekRelative(_)
                | PlayerMessage::SeekRelativeWithoutControls(_)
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
                | PlayerMessage::SkipChannelTurn(_)
                | PlayerMessage::FinishLineup(_)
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
                | PlayerMessage::QualitySelected(_)
        )
}
fn generation_input(input: &PlayerMessage) -> bool {
    matches!(
        input,
        PlayerMessage::Play
            | PlayerMessage::Pause
            | PlayerMessage::PlayPause
            | PlayerMessage::VideoClicked
            | PlayerMessage::NextEpisode
            | PlayerMessage::PreviousEpisode
            | PlayerMessage::SkipChannelTurn(_)
            | PlayerMessage::FinishLineup(_)
            | PlayerMessage::Reload
            | PlayerMessage::Seek(_)
            | PlayerMessage::SeekTo(_)
            | PlayerMessage::SeekRelative(_)
            | PlayerMessage::SeekRelativeWithoutControls(_)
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
        messages::UiMessage,
        playback_ui::{PlaybackMessage, trailers},
    };
    if matches!(
        input,
        DomainMessage::Player(
            PlayerMessage::NavigateBack | PlayerMessage::NavigateHome
        )
    ) && crate::domains::ui::playback_ui::background::can_reduce(state)
    {
        return false;
    }
    if state.domains.player.state.story.open
        && state.playback_runtime.dispatching.is_none()
        && matches!(
            input,
            DomainMessage::Player(
                PlayerMessage::NavigateBack
                    | PlayerMessage::Stop
                    | PlayerMessage::PlayPause
                    | PlayerMessage::VideoClicked
            )
        )
    {
        return false;
    }
    if matches!(
        input,
        DomainMessage::Player(
            PlayerMessage::Stop
                | PlayerMessage::StopForNavigation
                | PlayerMessage::NavigateBack
                | PlayerMessage::NavigateHome
        )
    ) {
        // Stop/navigation closes output and cannot introduce duplicate playback.
        // Fence the transfer synchronously, then let its sole driver join and
        // retain factual closure asynchronously. Never replay queued inputs
        // after this new explicit intent.
        state.playback_runtime.deferred.clear();
        state.playback_runtime.stop_pending |=
            state.live_target.reliable_protocol()
                && state.domains.player.state.native_owner_identity().is_some();
        if let Some(receiver) = state.playback_runtime.operations.as_mut() {
            receiver.request_transfer_stop(&mut state.domains.player.state);
        }
        if let Some(id) = state.playback_runtime.dispatching {
            if let Some(pending) = state
                .playback_runtime
                .pending
                .iter_mut()
                .find(|p| p.id == id)
            {
                pending.dispatched = true;
            }
        }
        return false;
    }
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
            PlaybackMessage::CatchUp(_)
            | PlaybackMessage::PlayMediaWithId(_)
            | PlaybackMessage::PlayMediaWithIdFromStart(_)
            | PlaybackMessage::PlayMediaWithIdAt(..)
            | PlaybackMessage::PlaySeriesNextEpisode(_)
            | PlaybackMessage::Trailers(trailers::Message::Play(_)),
        )) => (true, false),
        DomainMessage::Ui(UiMessage::Channels(input))
            if channel_source_input(input) =>
        {
            (true, false)
        }
        _ => return false,
    };
    let blocked =
        changes_source
            && state.playback_runtime.operations.as_mut().is_some_and(
                |receiver| receiver.input_requires_transfer_resolution(),
            );
    if blocked
        || (!state.playback_runtime.draining
            && !state.playback_runtime.deferred.is_empty())
    {
        let origin = state.playback_runtime.dispatching;
        let deadline = origin
            .and_then(|id| {
                state
                    .playback_runtime
                    .pending
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.deadline)
            })
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(5));
        if state.playback_runtime.deferred.len() < live::MAX_PENDING {
            let generation = generation_bound.then_some(
                state.domains.player.state.playback_generation.get(),
            );
            state.playback_runtime.deferred.push_back(DeferredInput {
                input: input.clone(),
                origin,
                deadline,
                generation,
            });
        }
        return true;
    }
    if let Some(id) = state.playback_runtime.dispatching {
        if let Some(pending) = state
            .playback_runtime
            .pending
            .iter_mut()
            .find(|p| p.id == id)
        {
            pending.dispatched = true;
        }
    }
    if matches!(input, DomainMessage::Player(player) if changes_output(player))
    {
        crate::companion_receiver_root::local_intent(state);
    }
    false
}
/// Accepted WS controls share the correlated native executor used by durable
/// operations. The ordinary UI setter would classify its later event as local.
pub fn dispatch_live_control(state: &mut State, input: &PlayerMessage) -> bool {
    use ferrex_player_playback::companion_receiver::NativeAction;
    let Some(id) = state.playback_runtime.dispatching else {
        return false;
    };
    if !state.live_target.reliable_protocol() {
        return false;
    }
    crate::domains::player::story::release_for_control(state);
    let action = match input {
        PlayerMessage::Play => NativeAction::Paused(false),
        PlayerMessage::Pause => NativeAction::Paused(true),
        PlayerMessage::SeekTo(position) => NativeAction::Seek(*position),
        PlayerMessage::SetVolume(level) => NativeAction::Volume(*level),
        PlayerMessage::SetMuted(muted) => NativeAction::Muted(*muted),
        PlayerMessage::AudioTrackSelected(id) => {
            NativeAction::Audio(id.clone())
        }
        PlayerMessage::SubtitleTrackSelected(id) => {
            NativeAction::Subtitle(id.clone())
        }
        _ => return false,
    };
    let Some(deadline) = state
        .playback_runtime
        .pending
        .iter()
        .find(|p| p.id == id && p.dispatched)
        .map(|p| p.deadline)
    else {
        return true;
    };
    let result = state
        .playback_runtime
        .operations
        .as_mut()
        .ok_or(())
        .and_then(|receiver| {
            receiver
                .dispatch_live_control(
                    &mut state.domains.player.state,
                    id,
                    action,
                    deadline,
                )
                .map_err(|_| ())
        });
    if result.is_ok() {
        state.playback_runtime.native_controls.insert(id);
    } else {
        state
            .playback_runtime
            .pending
            .retain(|pending| pending.id != id);
        state.live_target.send(live::ClientMessage::Result {
            id,
            outcome: ControlOutcome::Rejected,
            state_sequence: None,
        });
    }
    true
}
pub fn drain_inputs(state: &mut State) -> Task<DomainMessage> {
    if state.playback_runtime.draining
        || state.playback_runtime.deferred.is_empty()
    {
        return Task::none();
    }
    if state
        .playback_runtime
        .operations
        .as_mut()
        .is_some_and(|r| r.input_requires_transfer_resolution())
    {
        return Task::none();
    }
    state.playback_runtime.draining = true;
    let mut tasks = vec![];
    for _ in 0..state.playback_runtime.deferred.len() {
        let Some(input) = state.playback_runtime.deferred.pop_front() else {
            break;
        };
        if input.deadline <= Instant::now()
            || input.generation.is_some_and(|g| {
                g != state.domains.player.state.playback_generation.get()
            })
            || input.origin.is_some_and(|id| {
                let current_context =
                    crate::companion_receiver_root::inputs(state).0;
                let current_session = state
                    .playback_runtime
                    .authority
                    .as_ref()
                    .and_then(|a| a.session.clone());
                !state.playback_runtime.pending.iter().any(|pending| {
                    pending.id == id
                        && pending.scope.admits_output(
                            state
                                .domains
                                .player
                                .state
                                .playback_generation
                                .get(),
                            &current_session,
                            &current_context,
                        )
                })
            })
        {
            continue;
        }
        state.playback_runtime.dispatching = input.origin;
        tasks.push(crate::update::update(state, input.input));
        state.playback_runtime.dispatching = None;
    }
    state.playback_runtime.draining = false;
    Task::batch(tasks)
}

/// Source replacement is admitted before async work and native callbacks enter
/// domain reducers. Ordinary pause/volume retain their independent local use.
fn changes_output(player: &PlayerMessage) -> bool {
    matches!(
        player,
        PlayerMessage::PlayPersonalChannelDirective { .. }
            | PlayerMessage::PlayIdentifiedOrdinary { .. }
            | PlayerMessage::PlayChannelDirective { .. }
            | PlayerMessage::PlayTrailer { .. }
            | PlayerMessage::PlayMediaWithId(_, _)
            | PlayerMessage::ContinueMediaIfCurrent { .. }
            | PlayerMessage::NavigateBack
            | PlayerMessage::NavigateHome
            | PlayerMessage::Stop
            | PlayerMessage::StopForNavigation
            | PlayerMessage::NextEpisode
            | PlayerMessage::PreviousEpisode
            | PlayerMessage::SkipChannelTurn(_)
            | PlayerMessage::FinishLineup(_)
            | PlayerMessage::Reload
            | PlayerMessage::SetStreamSource(_)
            | PlayerMessage::QualitySelected(_)
            | PlayerMessage::SourceSelected(_)
            | PlayerMessage::PlayOffer
            | PlayerMessage::EditionSelected(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stop_discards_deferred_seek_and_expired_input_never_replays() {
        let mut app = State::new("http://127.0.0.1:9".into());
        app.playback_runtime.deferred.push_back(
            crate::playback_runtime::DeferredInput {
                input: DomainMessage::Player(PlayerMessage::SeekTo(
                    Duration::from_secs(18),
                )),
                origin: None,
                deadline: Instant::now() - Duration::from_secs(1),
                generation: None,
            },
        );
        drop(crate::playback_runtime::drain_inputs(&mut app));
        assert!(app.playback_runtime.deferred.is_empty());
        assert!(
            !app.domains.player.state.seeking,
            "an expired seek cannot execute after a transfer resolves"
        );
        app.playback_runtime.deferred.push_back(
            crate::playback_runtime::DeferredInput {
                input: DomainMessage::Player(PlayerMessage::Pause),
                origin: None,
                deadline: Instant::now() + Duration::from_secs(5),
                generation: None,
            },
        );
        assert!(
            !crate::playback_runtime::defer_input(
                &mut app,
                &DomainMessage::Player(PlayerMessage::NavigateBack)
            ),
            "Back must reach the ordinary player/navigation reducer immediately"
        );
        assert!(
            app.playback_runtime.deferred.is_empty(),
            "old controls cannot run after Stop/Back"
        );
    }
    fn media_context(id: u128) -> PlaybackContext {
        use ferrex_core::{
            api::types::channels::{
                CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
            },
            domain::watch::OrdinaryViewingBinding,
            player_prelude::{MediaID, MovieID},
        };
        PlaybackContext::Ordinary {
            binding: OrdinaryViewingBinding {
                version: 1,
                viewing_id: Uuid::from_u128(id),
                media_id: MediaID::Movie(MovieID(Uuid::from_u128(id + 1))),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: id as u64,
                },
                device_id: Uuid::from_u128(50),
                delivery_id: Uuid::from_u128(id + 2),
                server_generation: 1,
                revision: 1,
                progress_policy: ChannelProgressPolicy::Ordinary,
            },
        }
    }

    #[test]
    fn replacement_output_cannot_complete_admitted_play_or_pause() {
        let mut runtime =
            Runtime::new(ApiClient::new("http://127.0.0.1:9".into()));
        let now = Instant::now();
        for (action, observed) in [
            (Control::Play, RuntimeState::Playing),
            (Control::Pause, RuntimeState::Paused),
        ] {
            for changed in ["generation", "session", "media"] {
                let mut snapshot = live::PlaybackState::idle(1, 7);
                snapshot.context = Some(media_context(100));
                snapshot.session = Some(PlaybackSessionFence {
                    id: Uuid::from_u128(70),
                    ownership_revision: 1,
                });
                snapshot.state = observed;
                let id = Uuid::new_v4();
                runtime.pending.push(Pending {
                    id,
                    action: action.clone(),
                    scope: CompletionScope::capture(
                        &action,
                        snapshot.generation,
                        snapshot.session.clone(),
                        snapshot.context.clone(),
                    ),
                    deadline: now + Duration::from_secs(5),
                    seek_after: 0,
                    dispatched: true,
                });
                match changed {
                    "generation" => snapshot.generation += 1,
                    "session" => {
                        snapshot.session.as_mut().unwrap().ownership_revision +=
                            1
                    }
                    _ => snapshot.context = Some(media_context(200)),
                }
                assert_eq!(
                    runtime.observe_commands(&snapshot, None, now),
                    vec![(id, ControlOutcome::Rejected)],
                    "{action:?} on media A cannot be confirmed by {changed} replacement B"
                );
            }
        }
    }

    #[test]
    fn device_volume_and_verified_stop_have_distinct_completion_scopes() {
        use ferrex_core::api::types::companion::connected::PlayerVolume;
        let mut runtime =
            Runtime::new(ApiClient::new("http://127.0.0.1:9".into()));
        let now = Instant::now();
        let volume = Uuid::new_v4();
        let stop = Uuid::new_v4();
        for (id, action) in [
            (volume, Control::SetVolume { level: 400 }),
            (stop, Control::Stop),
        ] {
            runtime.pending.push(Pending {
                id,
                scope: CompletionScope::capture(&action, 1, None, None),
                action,
                deadline: now + Duration::from_secs(5),
                seek_after: 0,
                dispatched: true,
            });
        }
        let mut snapshot = live::PlaybackState::idle(2, 2);
        snapshot.volume = Some(PlayerVolume {
            level: 400,
            muted: false,
        });
        assert_eq!(
            runtime.observe_commands(&snapshot, None, now),
            vec![(volume, ControlOutcome::Observed)]
        );
        assert_eq!(
            runtime.pending.len(),
            1,
            "an idle picture is not verified output closure"
        );
        runtime.replace_authority(ReceiverPlaybackAuthority {
            incarnation: Uuid::from_u128(1),
            control_epoch: 2,
            session: None,
            context: None,
        });
        assert_eq!(
            runtime.observe_commands(&snapshot, None, now),
            vec![(stop, ControlOutcome::Observed)]
        );
    }

    fn projection() -> SessionPlaybackProjection {
        use ferrex_core::api::types::companion::connected::*;
        let fence = ReceiverFence {
            incarnation: Uuid::from_u128(4),
            control_epoch: 1,
            local_generation: 7,
        };
        SessionPlaybackProjection {
            version: PLAYBACK_SESSION_VERSION,
            session: None,
            output: PlaybackOutputBinding {
                client_device_id: Uuid::from_u128(5),
                incarnation: fence.incarnation,
                executor_instance_id: Some(Uuid::from_u128(6)),
                fence: fence.clone(),
                ownership_revision: None,
            },
            observation: ReceiverSnapshot {
                native_observation_revision: None,
                version: 1,
                fence,
                sequence: 2,
                context: None,
                state: RuntimeState::Idle,
                position: None,
                volume: None,
                audio_tracks: vec![],
                subtitle_tracks: vec![],
                selected_audio: None,
                selected_subtitle: None,
                capabilities: Default::default(),
            },
            timeline: Some(PlaybackTimeline {
                revision: 1,
                clock_id: Uuid::from_u128(8),
                anchor_time_us: 20,
                position_us: 500_000,
                rate_ppm: 0,
                uncertainty_us: None,
            }),
            blocker: None,
            server_clock: PlaybackClockSample {
                clock_id: Uuid::from_u128(8),
                received_at_us: 20,
                sent_at_us: 30,
            },
        }
    }

    #[test]
    fn projection_preserves_monotonic_exchange_and_rejects_mixed_clock_or_output_facts()
     {
        let mut runtime =
            Runtime::new(ApiClient::new("http://127.0.0.1:9".into()));
        let sent = Instant::now();
        let received = sent + Duration::from_millis(10);
        assert!(runtime.accept_projection(projection(), sent, received));
        assert_eq!(runtime.projection_exchange(), Some((sent, received)));
        let sample = runtime.session_projection().unwrap();
        assert_eq!(sample.timeline.as_ref().unwrap().uncertainty_us, None);
        for mutate in [0, 1, 2] {
            let mut invalid = projection();
            match mutate {
                0 => {
                    invalid.timeline.as_mut().unwrap().clock_id = Uuid::new_v4()
                }
                1 => invalid.output.fence.local_generation += 1,
                _ => invalid.server_clock.sent_at_us = 10,
            }
            assert!(!runtime.accept_projection(invalid, sent, received));
        }
        assert_eq!(
            runtime.session_projection(),
            Some(&projection()),
            "inconsistent facts never replace the accepted projection"
        );
        let old = runtime.begin_authority_read();
        runtime.replace_authority(ReceiverPlaybackAuthority {
            incarnation: Uuid::from_u128(4),
            control_epoch: 2,
            session: None,
            context: None,
        });
        assert!(
            !runtime.authority_read_current(old),
            "a late pre-Stop read cannot restore old authority"
        );
        let pending = runtime.begin_authority_read();
        runtime.disconnect();
        assert!(!runtime.authority_read_current(pending));
        assert!(runtime.session_projection().is_none());
    }
    #[tokio::test]
    async fn deferred_remote_play_cannot_execute_on_a_replacement_output() {
        let mut app = State::new("http://127.0.0.1:9".into());
        // The command was queued while a consequential transition owned output A.
        let id = Uuid::new_v4();
        app.playback_runtime.pending.push(Pending {
            id,
            action: Control::Play,
            scope: CompletionScope::capture(
                &Control::Play,
                1,
                None,
                Some(media_context(100)),
            ),
            deadline: Instant::now() + Duration::from_secs(5),
            seek_after: 0,
            dispatched: false,
        });
        app.playback_runtime.deferred.push_back(DeferredInput {
            input: DomainMessage::Player(PlayerMessage::Play),
            origin: Some(id),
            deadline: Instant::now() + Duration::from_secs(5),
            generation: None,
        });
        app.domains.player.state.playback_generation =
            ferrex_player_playback::contract::SessionGeneration::new(2);
        drop(drain_inputs(&mut app));
        assert!(app.playback_runtime.deferred.is_empty());
        assert!(
            !app.playback_runtime.pending[0].dispatched,
            "an old Play must never reach the replacing native output"
        );
        let snapshot = live::PlaybackState::idle(1, 2);
        assert_eq!(
            app.playback_runtime.observe_commands(
                &snapshot,
                None,
                Instant::now()
            ),
            vec![(id, ControlOutcome::Rejected)]
        );
    }
}
