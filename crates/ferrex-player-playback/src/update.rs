//! UI-agnostic playback reducer logic.
//!
//! Reducers update playback state and emit Iced tasks while keeping app-shell
//! navigation, persistence, and window effects outside this crate.

use crate::channel_mode::{
    ChannelCommand, ChannelObservation, ChannelObservationKind,
    IdentifiedPlaybackBinding, OrdinaryEngineObservation,
    OrdinaryObservationQueue, OrdinaryViewingObservationRequest,
    OrdinaryViewingTerminal, PersonalChannelCommand,
    PersonalChannelPlaybackObservation, PersonalCompletionReason,
    PlaybackContext,
};
use crate::{
    contract::{
        DurationDelta, EndReason, PlaybackCommand, PlaybackContentFit,
        PlaybackSnapshot, PlaybackSource, PlaybackState, TrackPreferenceIntent,
    },
    film,
    messages::PlayerMessage,
    state::{PlayerDomainState, Untitled},
    video::{close_video, load_video, media_file_metadata_indicates_hdr},
};
use ferrex_core::player_prelude::{EpisodeID, MediaID};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_foundation::domain::DomainUpdateResult;
use iced_core::{ContentFit, window::Mode};
use iced_runtime::Task;
use log::{debug, error, info, warn};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Window side effects emitted by the playback state machine.
#[derive(Debug, Clone)]
pub enum PlaybackWindowEvent {
    SetWindowMode(Mode),
    /// A platform presenter has attached the hidden controls host and it is
    /// now safe for the shell to perform the single-visible-window handoff.
    NativePresenterAttached,
    /// Dismiss the controls host when the integrated presenter fails.
    NativePresenterUnavailable,
    /// Playback has fully exited. App shells use this idempotent signal to
    /// dismiss any dedicated controls host and restore the retained main
    /// window without coupling the playback reducer to a concrete window
    /// manager.
    PlaybackExited,
}

/// UI/view side effects required by video playback without depending on the final app facade.
pub trait PlaybackUiShell {
    fn is_player_view(&self) -> bool;
    fn set_player_view(&mut self);
    fn set_loading_video_view(&mut self, url: String);
    fn set_video_error(&mut self, message: String);
    fn clear_error(&mut self);
}

/// Watch-progress hints consumed by playback startup.
pub trait PlaybackWatchProgressPort {
    fn take_pending_resume_position(&mut self) -> Option<f32>;
}

/// The episode beside the current one, as far as this device knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Neighbor {
    Episode(EpisodeID),
    /// The series is loaded and has no episode there.
    End,
    /// The series is not loaded, so nothing can be said yet.
    Unknown,
}

impl Neighbor {
    pub fn episode(self) -> Option<EpisodeID> {
        match self {
            Self::Episode(id) => Some(id),
            Self::End | Self::Unknown => None,
        }
    }
}

impl From<Option<EpisodeID>> for Neighbor {
    /// The answer of a loaded series.
    fn from(known: Option<EpisodeID>) -> Self {
        known.map_or(Self::End, Self::Episode)
    }
}

/// Episode navigation queries needed by next/previous playback controls.
pub trait PlaybackEpisodeNavigator {
    /// The local shell can hold this natural ending for a reversible handoff.
    fn present_ending(&self) -> bool {
        false
    }
    fn next_episode(&self, current: EpisodeID) -> Neighbor;
    fn previous_episode(&self, current: EpisodeID) -> Neighbor;
    /// Whether a natural end of stream continues into the next episode.
    /// Manual next/previous controls are not gated by this.
    fn auto_advance_enabled(&self) -> bool {
        true
    }
}

/// Message factories supplied by the embedding app shell.
pub trait PlaybackUpdatePort {
    type AppMessage: Send + 'static;

    fn finished_title(
        _attempt: u64,
        _generation: crate::contract::SessionGeneration,
        _media: MediaID,
    ) -> Option<Self::AppMessage> {
        None
    }

    /// A shell must explicitly wire the authoritative channel controller.
    fn supports_channels() -> bool {
        false
    }
    fn channel_command(_command: ChannelCommand) -> Task<Self::AppMessage> {
        Task::none()
    }
    /// Explicit opt-in only after foundation composes the typed reporter/bridge.
    fn supports_identified_playback() -> bool {
        false
    }
    fn personal_channel_command(
        _command: PersonalChannelCommand,
    ) -> Task<Self::AppMessage> {
        Task::none()
    }
    fn ordinary_viewing_observation(
        _request: OrdinaryViewingObservationRequest,
    ) -> Task<Self::AppMessage> {
        Task::none()
    }
    /// Foundation drains/reconciles this viewing's pending writes, then issues
    /// BeginOrdinaryViewing(Resume) with the same viewing ID and a stable begin
    /// command ID. Only its fresh acknowledged binding can reload the engine.
    fn ordinary_viewing_recovery(
        _binding: crate::channel_mode::OrdinaryViewingBinding,
    ) -> Task<Self::AppMessage> {
        Task::none()
    }

    /// The existing shell retains this original sealed EOF before its normal
    /// SDK freezes the immutable request. Its receipt owner decides continuation.
    fn supports_companion_eof_broker() -> bool {
        false
    }
    fn companion_eof_boundary(
        _eof: crate::companion_receiver::NativeEofBoundary,
    ) -> Task<Self::AppMessage> {
        Task::none()
    }
    fn playback_message(message: PlayerMessage) -> Self::AppMessage;
    fn send_progress_update(
        media_id: MediaID,
        position: f64,
        duration: f64,
    ) -> Self::AppMessage;
    fn navigate_back() -> Self::AppMessage;
    fn navigate_home() -> Self::AppMessage;
    /// Preserve identity through the shell's final queued navigation/load.
    fn navigate_back_after_stop(_attempt: u64) -> Self::AppMessage {
        Self::navigate_back()
    }
    fn navigate_home_after_stop(_attempt: u64) -> Self::AppMessage {
        Self::navigate_home()
    }
    /// The episode ended before its series was loaded. The shell finishes the
    /// load and then delivers the end of the stream again.
    fn await_series(_episode: EpisodeID, attempt: u64) -> Self::AppMessage {
        Self::navigate_back_after_stop(attempt)
    }
    fn continue_media(media_id: MediaID, _attempt: u64) -> Self::AppMessage {
        Self::play_media_with_id(media_id)
    }
    fn play_media_with_id(media_id: MediaID) -> Self::AppMessage;
}

/// Runtime context passed from the app shell into the playback state machine.
#[allow(missing_debug_implementations)]
pub struct PlaybackUpdateContext<'a> {
    pub playback: &'a mut PlayerDomainState,
    pub watch_progress: &'a mut dyn PlaybackWatchProgressPort,
    pub ui: &'a mut dyn PlaybackUiShell,
    pub episodes: &'a dyn PlaybackEpisodeNavigator,
    pub api_service: Arc<dyn ApiService>,
    pub server_url: &'a str,
}

fn take_native_presenter_window_event(
    state: &mut PlayerDomainState,
) -> Option<PlaybackWindowEvent> {
    let (generation, event) = {
        let snapshot = state.playback_snapshot()?;
        if !snapshot.target.uses_native_presenter() {
            return None;
        }
        let event = match snapshot.presenter {
            crate::contract::PresenterState::Attached
            | crate::contract::PresenterState::Hidden
            | crate::contract::PresenterState::Suspended => {
                Some(PlaybackWindowEvent::NativePresenterAttached)
            }
            crate::contract::PresenterState::Failed => {
                Some(PlaybackWindowEvent::NativePresenterUnavailable)
            }
            crate::contract::PresenterState::Detached
            | crate::contract::PresenterState::AwaitingHost
            | crate::contract::PresenterState::AwaitingVideoOutput => None,
        }?;
        (snapshot.generation, event)
    };

    let emitted_generation = match event {
        PlaybackWindowEvent::NativePresenterAttached => {
            &mut state.native_presenter_attached_generation
        }
        PlaybackWindowEvent::NativePresenterUnavailable => {
            &mut state.native_presenter_unavailable_generation
        }
        PlaybackWindowEvent::SetWindowMode(_)
        | PlaybackWindowEvent::PlaybackExited => {
            unreachable!(
                "native presenter reducer produced a non-presenter event"
            )
        }
    };

    if *emitted_generation == Some(generation) {
        None
    } else {
        *emitted_generation = Some(generation);
        Some(event)
    }
}

/// Capture the window disposition before terminal cleanup drops the session.
/// An attachment failure can arrive directly from Iced, without another mpv event.
fn finish_native_presenter_update<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
    ui: &mut dyn PlaybackUiShell,
) -> DomainUpdateResult<Task<P::AppMessage>, PlaybackWindowEvent> {
    let event = take_native_presenter_window_event(state);
    let task = if let Some(snapshot) = state.playback_snapshot()
        && snapshot.presenter == crate::contract::PresenterState::Failed
    {
        let snapshot = snapshot.clone();
        handle_synchronized_terminal::<P>(state, ui, &snapshot)
            .unwrap_or_else(Task::none)
    } else {
        Task::none()
    };
    DomainUpdateResult::with_events(task, event.into_iter().collect())
}

/// Resolve a playback-scoped source using the existing authenticated ticket
/// owner. Connected callers additionally fence their captured Full publication.
/// `start` and `intent` decide what the server prepares when this computer
/// needs something else than the original file. `together` gets the title's own
/// cut at that very place, whatever the viewer has picked for themselves.
pub async fn resolve_playback_stream_source(
    api: Arc<dyn ApiService>,
    server_url: String,
    file_id: Uuid,
    start: Duration,
    intent: Option<TrackPreferenceIntent>,
    together: bool,
) -> Result<PlaybackSource, String> {
    let languages = film::languages(intent.as_ref());
    let opened =
        film::open(api, &server_url, file_id, start, languages, None, together);
    opened.await.map_err(|refusal| refusal.message)
}

fn cancel_seek_drag(state: &mut PlayerDomainState) {
    if !state.dragging {
        return;
    }
    // Snapshot position is reduced only from observed position/seek-complete
    // events. Preserve an issued seek and its fence; discard only UI targets.
    let observed = state
        .playback_snapshot()
        .filter(|snapshot| {
            snapshot.generation == state.playback_generation
                && snapshot.last_position_sequence.is_some()
        })
        .map(|snapshot| snapshot.position.as_secs_f64());
    state.dragging = false;
    state.last_seek_position = None;
    state.pending_seek_position = None;
    state.last_seek_time = None;
    state.last_mouse_y = None;
    state.seek_bar_hovered = false;
    if let Some(observed) = observed {
        state.last_valid_position = observed;
    }
    state.update_controls(true);
}

fn drag_seek_is_due(last_dispatch: Option<Instant>, now: Instant) -> bool {
    last_dispatch.is_none_or(|last_dispatch| {
        now.saturating_duration_since(last_dispatch)
            >= crate::constants::seeking::SEEK_DRAG_THROTTLE
    })
}

fn snapshot_track_notifications(
    state: &PlayerDomainState,
    snapshot: &PlaybackSnapshot,
) -> Vec<String> {
    // Initial discovery and replacement-file loading are not user-visible
    // track changes. Once a catalog is established, selection changes from
    // scripts, demuxer updates, or backend policy use the same notification as
    // an Iced-issued selection.
    if matches!(snapshot.state, PlaybackState::Idle | PlaybackState::Loading)
        || state.track_catalog_generation != Some(snapshot.generation)
    {
        return Vec::new();
    }

    let mut notifications = Vec::new();
    if !state.available_audio_tracks.is_empty()
        && state.current_audio_track != snapshot.tracks.selected_audio
    {
        notifications.push(
            snapshot
                .tracks
                .selected_audio
                .as_ref()
                .and_then(|selected| {
                    snapshot
                        .tracks
                        .audio
                        .iter()
                        .find(|track| &track.id == selected)
                })
                .map(crate::track_selection::format_audio_track)
                .map(|track| format!("Audio: {track}"))
                .unwrap_or_else(|| "Audio: Unavailable".to_string()),
        );
    }

    if !state.available_subtitle_tracks.is_empty()
        && state.current_subtitle_track != snapshot.tracks.selected_subtitle
    {
        notifications.push(
            snapshot
                .tracks
                .selected_subtitle
                .as_ref()
                .and_then(|selected| {
                    snapshot
                        .tracks
                        .subtitles
                        .iter()
                        .find(|track| &track.id == selected)
                })
                .map(crate::track_selection::format_subtitle_track)
                .map(|track| format!("Subtitles: {track}"))
                .unwrap_or_else(|| "Subtitles: Disabled".to_string()),
        );
    }
    notifications
}

/// Project copied mpv events, including seek completion, onto the UI state.
fn apply_snapshot_to_domain(
    state: &mut PlayerDomainState,
    snapshot: &PlaybackSnapshot,
) {
    let track_notifications = snapshot_track_notifications(state, snapshot);
    let notice = snapshot.notice.as_ref().filter(|(sequence, _)| {
        let notice = Some((snapshot.generation, *sequence));
        std::mem::replace(&mut state.last_notice, notice) != notice
    });
    let backend_seeking = snapshot.state == PlaybackState::Seeking;
    let terminal = matches!(
        snapshot.state,
        PlaybackState::Ended
            | PlaybackState::Failed
            | PlaybackState::Terminated
    );
    let position_is_previewed = state.dragging || backend_seeking;

    if !position_is_previewed
        && (snapshot.position > Duration::ZERO
            || state.last_valid_position <= 0.0)
    {
        state.last_valid_position = snapshot.position.as_secs_f64();
    }
    if let Some(duration) = snapshot.duration
        && duration > Duration::ZERO
    {
        state.last_valid_duration = duration.as_secs_f64();
    }

    state.buffered_percentage = snapshot.buffer.percentage.unwrap_or_default();
    state.available_audio_tracks = snapshot.tracks.audio.clone();
    state.current_audio_track = snapshot.tracks.selected_audio.clone();
    state.available_subtitle_tracks = snapshot.tracks.subtitles.clone();
    if !snapshot.tracks.audio.is_empty()
        || !snapshot.tracks.subtitles.is_empty()
    {
        state.track_catalog_generation = Some(snapshot.generation);
    }

    if let Some(selected) = snapshot.tracks.selected_subtitle.as_ref() {
        state.last_subtitle_track = Some(selected.clone());
    } else if let Some(previous) = state.current_subtitle_track.as_ref() {
        state.last_subtitle_track = Some(previous.clone());
    }
    state.current_subtitle_track = snapshot.tracks.selected_subtitle.clone();
    state.subtitles_enabled = snapshot.tracks.selected_subtitle.is_some();
    if let Some((_, message)) = notice {
        state.show_track_notification(message.clone());
    } else if !track_notifications.is_empty() {
        state.show_track_notification(track_notifications.join(" • "));
    }

    state.volume = snapshot.volume;
    state.is_muted = snapshot.muted;
    state.playback_speed = snapshot.speed;
    state.content_fit = match snapshot.content_fit {
        PlaybackContentFit::Contain => ContentFit::Contain,
        PlaybackContentFit::Cover => ContentFit::Cover,
        PlaybackContentFit::Fill => ContentFit::Fill,
        PlaybackContentFit::None => ContentFit::None,
        PlaybackContentFit::ScaleDown => ContentFit::ScaleDown,
    };
    // Iced owns the fullscreen state of its own window.
    if !snapshot.target.host_owns_fullscreen() {
        state.is_fullscreen = snapshot.fullscreen;
    }
    state.is_loading_video = snapshot.state == PlaybackState::Loading;
    if snapshot.state == PlaybackState::Playing {
        state.follow_film_note();
    }

    settle_ordinary_seek(state, snapshot);
    state.seeking = backend_seeking;
    if !backend_seeking {
        state.seek_started_time = None;
    }
    if terminal {
        state.seeking = false;
        state.seek_started_time = None;
        state.dragging = false;
    }
}

/// Retire the ordinary seek when this decoder confirms the landing or
/// explicitly rejects the command before a physical seek. A timeout alone
/// proves neither. Channel checkpoints own their own correlation fence.
fn settle_ordinary_seek(
    state: &mut PlayerDomainState,
    snapshot: &PlaybackSnapshot,
) {
    if let Some(after) = state.channel_seek_after
        && matches!(
            state.identified_playback,
            Some(IdentifiedPlaybackBinding::Ordinary(_))
        )
        && matches!(state.playback_context, PlaybackContext::Ordinary)
        && snapshot.generation == state.playback_generation
        && matches!(
            snapshot.state,
            PlaybackState::Playing | PlaybackState::Paused
        )
        && snapshot.capabilities.correlated_seek
        && (state.ordinary_seek_confirmed(snapshot)
            || snapshot
                .last_rejected_seek
                .is_some_and(|rejected| rejected > after))
    {
        state.channel_seek_after = None;
    }
}

/// A demuxer can report EOF when a response or file is cut short.
/// Use only the decoder's own position and duration. A catalogue estimate,
/// a preview seek or crossing the watched threshold is never proof of EOF.
/// Allow the last presented frame to trail the container's end slightly.
pub(crate) fn incomplete_channel_end(snapshot: &PlaybackSnapshot) -> bool {
    snapshot.state == PlaybackState::Ended
        && snapshot.end_reason == Some(EndReason::Eof)
        && snapshot.last_position_sequence.is_some()
        && snapshot.duration.is_some_and(|duration| {
            duration.saturating_sub(snapshot.position) > Duration::from_secs(2)
        })
}

/// Handle a terminal snapshot exactly once for its generation. `Some` means
/// the snapshot was terminal, including terminal states that intentionally
/// produce no follow-up message.
fn handle_synchronized_terminal<P>(
    state: &mut PlayerDomainState,
    ui: &mut dyn PlaybackUiShell,
    snapshot: &PlaybackSnapshot,
) -> Option<Task<P::AppMessage>>
where
    P: PlaybackUpdatePort + 'static,
{
    if !matches!(
        snapshot.state,
        PlaybackState::Ended
            | PlaybackState::Failed
            | PlaybackState::Terminated
    ) {
        return None;
    }
    // An issued connected load has no normal reporter/advance owner until its
    // correlated Started acknowledgement binds the prepared viewing. Preserve
    // this terminal snapshot for that owner instead of firing legacy EOF or a
    // fallback/second Begin while its service acknowledgement is uncertain.
    if state.companion_start_unconfirmed
        || (state.pending_identified_playback.is_some()
            && state.identified_playback.is_none())
    {
        return Some(Task::none());
    }
    if state.channel_suspended
        && matches!(state.playback_context, PlaybackContext::Channel(_))
    {
        return Some(Task::none());
    }
    if state.terminal_generation_handled == Some(snapshot.generation) {
        return Some(Task::none());
    }
    state.terminal_generation_handled = Some(snapshot.generation);
    if let PlaybackContext::Channel(ticket) = &state.playback_context
        && snapshot.generation == state.playback_generation
        && incomplete_channel_end(snapshot)
    {
        state.interrupted_channel_directive = Some(ticket.directive_id);
        // Block both local advancement and handoff to the connected EOF
        // broker. Retry uses the last confirmed checkpoint on this ticket.
        warn!(
            "Channel stream ended early on {:?} at {:?} of {:?}",
            snapshot.target.backend, snapshot.position, snapshot.duration
        );
        return Some(channel_snapshot_task::<P>(
            state,
            snapshot,
            ChannelObservationKind::LoadFailed,
        ));
    }
    if snapshot.state == PlaybackState::Ended
        && snapshot.end_reason == Some(EndReason::Eof)
    {
        state.record_companion_eof_frame(snapshot);
        state.pending_eof = Some((state.playback_attempt, snapshot.clone()));
    }

    if matches!(state.playback_context, PlaybackContext::Channel(_))
        && !(snapshot.state == PlaybackState::Ended
            && snapshot.end_reason == Some(EndReason::Eof))
    {
        let kind = if snapshot.state == PlaybackState::Failed {
            ChannelObservationKind::LoadFailed
        } else {
            ChannelObservationKind::ConfirmedPosition
        };
        return Some(channel_snapshot_task::<P>(state, snapshot, kind));
    }

    match snapshot.state {
        PlaybackState::Ended => match snapshot.end_reason {
            Some(EndReason::Eof) => Some(Task::done(P::playback_message(
                PlayerMessage::PlaybackEnded {
                    attempt: state.playback_attempt,
                    generation: snapshot.generation,
                    sequence: snapshot.last_sequence.map_or(0, |seq| seq.get()),
                },
            ))),
            Some(EndReason::Closed) | Some(EndReason::BackendTerminated) => {
                Some(finish_terminated_playback::<P>(state, snapshot))
            }
            Some(EndReason::Stopped) | Some(EndReason::Replaced) | None => {
                Some(Task::none())
            }
        },
        PlaybackState::Terminated => {
            Some(finish_terminated_playback::<P>(state, snapshot))
        }
        PlaybackState::Failed => {
            let message = snapshot
                .last_error
                .as_ref()
                .map(|error| error.message.clone())
                .unwrap_or_else(|| "Embedded mpv playback failed".to_string());
            let progress = final_snapshot_progress(state, snapshot);
            let place = progress.map_or(0.0, |(_, position, _)| position);
            let offer = state.film().and_then(film::OpenFilm::offer);
            state.offer = offer.map(|offer| (offer, place as f32));
            let progress = progress.map_or_else(
                Task::none,
                |(media_id, position, duration)| {
                    reported_progress_task::<P>(
                        media_id, position, duration, state,
                    )
                },
            );
            close_video(state);
            ui.set_video_error(message);
            Some(progress)
        }
        _ => Some(Task::none()),
    }
}

/// Handle player domain messages
/// Returns a DomainUpdateResult containing both the task and any events to emit
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update_player<P>(
    context: &mut PlaybackUpdateContext<'_>,
    message: PlayerMessage,
) -> DomainUpdateResult<Task<P::AppMessage>, PlaybackWindowEvent>
where
    P: PlaybackUpdatePort + 'static,
{
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    profiling::scope!("Playback::Update");

    // Convenience alias
    let state: &mut PlayerDomainState = context.playback;

    match &message {
        PlayerMessage::OpenOutputPicker => {
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::SkipChannelTurn(id)
            if state.skip_turn_id() != Some(*id) =>
        {
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::ReviewLineupEnd(id) => {
            if state.last_title_id() == Some(*id)
                && state.reviewing_lineup_end().is_none()
            {
                state.lineup_end = Some((uuid::Uuid::new_v4(), *id));
                state.controls = true;
            }
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::CancelLineupEnd(token) => {
            if state.lineup_end.is_some_and(|(shown, _)| shown == *token) {
                state.lineup_end = None;
            }
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::FinishLineup(token)
            if state.reviewing_lineup_end() != Some(*token) =>
        {
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::ToggleQueue => {
            state.lineup_end = None;
            state.queue_open = !state.queue_open;
            state.controls = true;
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::QueuePage(offset) => {
            state.queue_offset = *offset;
            if let Some(queue) = state.queue.take() {
                state.queue = Some(ferrex_presentation::queue::queue_window(
                    queue.facts,
                    *offset,
                    state
                        .queue_items
                        .get(*offset as usize..)
                        .unwrap_or_default(),
                ));
            }
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::QueueJump(key, attempt) => {
            if *attempt != state.playback_attempt {
                return DomainUpdateResult::task(Task::none());
            }
            let target = state
                .queue
                .as_ref()
                .filter(|queue| queue.can_jump)
                .and_then(|_| {
                    state
                        .queue_items
                        .iter()
                        .find(|item| item.key == *key && item.available)
                })
                .and_then(|item| item.media_id);
            let Some(target) = target else {
                return DomainUpdateResult::task(Task::none());
            };
            state.queue_open = false;
            let (position, duration) = current_playback_progress(state);
            let progress = state
                .current_media_id
                .map(|media| {
                    reported_progress_task::<P>(
                        media, position, duration, state,
                    )
                })
                .unwrap_or_else(Task::none);
            return DomainUpdateResult::task(sequence_tasks([
                progress,
                Task::done(P::continue_media(
                    MediaID::Episode(EpisodeID(target.0)),
                    state.playback_attempt,
                )),
            ]));
        }
        _ => {}
    }

    // Revoke companion work at intent, including channel controls which await
    // a server response before touching the engine. Rendering/ticks and a
    // change of desktop presentation mode do not create another receiver.
    if matches!(
        &message,
        PlayerMessage::PlayPersonalChannelDirective { .. }
            | PlayerMessage::Pause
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
    ) {
        state.invalidate_companion_execution();
    }

    if matches!(message, PlayerMessage::SeekRelease) {
        // Do not turn a late/duplicate release into a seek or advance the
        // confirmed-position fence after capture cancellation.
        if !state.dragging {
            return DomainUpdateResult::task(Task::none());
        }
        if state.video_opt.is_none()
            || (state.current_media_id.is_none() && state.untitled.is_none())
        {
            cancel_seek_drag(state);
            return DomainUpdateResult::task(Task::none());
        }
    }

    // Capture the sequence before dispatch. A no-op (e.g. rewind at zero)
    // or synchronous failure must leave any earlier seek fence untouched.
    let mut ordinary_seek_after = None;
    if matches!(
        state.identified_playback,
        Some(IdentifiedPlaybackBinding::Ordinary(_))
    ) {
        if matches!(message, PlayerMessage::Reload) {
            return DomainUpdateResult::task(request_ordinary_recovery::<P>(
                state,
            ));
        }
        if matches!(
            message,
            PlayerMessage::SeekRelease
                | PlayerMessage::SeekTo(_)
                | PlayerMessage::SeekRelative(_)
                | PlayerMessage::SeekRelativeWithoutControls(_)
        ) {
            ordinary_seek_after =
                state.playback_snapshot().and_then(|s| s.last_sequence);
        }
    }
    if let Some(IdentifiedPlaybackBinding::PersonalChannel(ticket)) =
        state.identified_playback.clone()
        && matches!(message, PlayerMessage::Reload)
    {
        suspend_channel_control(state);
        return DomainUpdateResult::task(P::personal_channel_command(
            PersonalChannelCommand::RetryCurrent { ticket },
        ));
    }
    if let PlaybackContext::Channel(ticket) = state.playback_context.clone() {
        use crate::channel_mode::ChannelStep;
        let command = match &message {
            PlayerMessage::PreviousEpisode | PlayerMessage::NextEpisode
                if state.channel_item_navigation =>
            {
                let Some(queue) = state.queue.as_ref() else {
                    return DomainUpdateResult::task(Task::none());
                };
                let previous =
                    matches!(message, PlayerMessage::PreviousEpisode);
                if state.channel_suspended
                    || queue.facts.source
                        != ferrex_presentation::queue::QueueSource::Channel
                    || queue.facts.current_key.as_ref()
                        != Some(&ticket.occurrence_id.to_string())
                    || !(if previous {
                        queue.can_previous
                    } else {
                        queue.can_next
                    })
                {
                    return DomainUpdateResult::task(Task::none());
                }
                Some(ChannelCommand::Navigate {
                    ticket: ticket.clone(),
                    step: if previous {
                        ChannelStep::Previous
                    } else {
                        ChannelStep::Next
                    },
                    observation: None,
                })
            }
            PlayerMessage::FinishLineup(token)
                if state.reviewing_lineup_end() == Some(*token) =>
            {
                Some(ChannelCommand::Skip {
                    ticket: ticket.clone(),
                    observation: None,
                })
            }
            PlayerMessage::SkipChannelTurn(bound)
                if state.skip_turn_id() == Some(*bound) =>
            {
                Some(ChannelCommand::Skip {
                    ticket: ticket.clone(),
                    observation: None,
                })
            }
            PlayerMessage::NextEpisode => Some(ChannelCommand::Skip {
                ticket: ticket.clone(),
                observation: None,
            }),
            PlayerMessage::Stop
            | PlayerMessage::StopForNavigation
            | PlayerMessage::NavigateBack
            | PlayerMessage::NavigateHome => Some(ChannelCommand::Exit {
                ticket: ticket.clone(),
                observation: None,
            }),
            // Series navigation cannot escape the exact lineup.
            PlayerMessage::PreviousEpisode
            | PlayerMessage::SkipChannelTurn(_)
            | PlayerMessage::FinishLineup(_)
            | PlayerMessage::ChapterSelected(_)
            | PlayerMessage::EditionSelected(_)
            | PlayerMessage::EndOfStream => {
                return DomainUpdateResult::task(Task::none());
            }
            _ => None,
        };
        if let Some(mut command) = command {
            if let Some(video) = state.video_opt.as_mut() {
                video.synchronize_snapshot();
            }
            // Suspension invalidates later engine reads. Carry this completed
            // observation with the control so the authoritative operation can
            // atomically checkpoint and pause/advance/exit after local freeze.
            match &mut command {
                ChannelCommand::Skip { observation, .. }
                | ChannelCommand::Navigate { observation, .. }
                | ChannelCommand::Pause { observation, .. }
                | ChannelCommand::Exit { observation, .. } => {
                    *observation = confirmed_channel_observation(state);
                }
                _ => {}
            }
            if matches!(
                command,
                ChannelCommand::Navigate { .. } | ChannelCommand::Skip { .. }
            ) {
                state.lineup_end = None;
                state.queue_open = false;
            }
            suspend_channel_control(state);
            if matches!(command, ChannelCommand::Exit { .. }) {
                // The checkpoint was captured above. Explicit Stop/Back must
                // close native output before the channel HTTP receipt returns.
                state.stop_native_playback();
                // Keep the exact channel identity for its typed command and
                // guarded terminal receipt. ResetAfterStop retires the selection
                // once that receipt settles; ordinary Stop still clears below.
            }
            return DomainUpdateResult::task(bound_channel_command_task::<P>(
                state, command,
            ));
        }
        if matches!(
            message,
            PlayerMessage::Seek(_)
                | PlayerMessage::SeekBarPressed
                | PlayerMessage::SeekRelease
                | PlayerMessage::SeekTo(_)
                | PlayerMessage::SeekRelative(_)
                | PlayerMessage::SeekRelativeWithoutControls(_)
        ) && !state.channel_seek_supported()
        {
            state.dragging = false;
            state.pending_seek_position = None;
            return DomainUpdateResult::task(Task::none());
        }
        if matches!(
            message,
            PlayerMessage::SeekRelease
                | PlayerMessage::SeekTo(_)
                | PlayerMessage::SeekRelative(_)
                | PlayerMessage::SeekRelativeWithoutControls(_)
        ) {
            state.channel_seek_after = state
                .video_opt
                .as_ref()
                .and_then(|v| v.snapshot().last_sequence);
        }
    }

    // Routine playback controls keep the issued channel ticket and native
    // generation. Their confirmed checkpoint follows the existing channel
    // reporter below, exactly like a native pause on Android. Domain Exit,
    // Next and explicit Resume retain their consequential ownership paths.
    if state.channel_suspended
        && matches!(
            &message,
            PlayerMessage::Play
                | PlayerMessage::PlayPause
                | PlayerMessage::VideoClicked
        )
    {
        return DomainUpdateResult::task(Task::none());
    }

    match message {
        // Story actions require the shell's captured login and file revision.
        PlayerMessage::Story(_) | PlayerMessage::Cue(_) => {
            DomainUpdateResult::task(Task::none())
        }
        PlayerMessage::ToggleQueue
        | PlayerMessage::OpenOutputPicker
        | PlayerMessage::QueueJump(_, _)
        | PlayerMessage::QueuePage(_) => {
            unreachable!("queue inputs handled before source routing")
        }
        PlayerMessage::PlayPersonalChannelDirective { ticket, media } => {
            if !P::supports_identified_playback()
                || !P::supports_channels()
                || ticket.viewing_binding.version != 1
                || !ticket.viewing_binding.canonical_media_key.is_valid()
                || ticket.ticket.media_id != media.media_id
                || !matches!(
                    ticket.ticket.media_id,
                    MediaID::Movie(_) | MediaID::Episode(_)
                )
                || state
                    .accepted_channel_directives
                    .contains(&ticket.ticket.directive_id)
            {
                context.ui.set_video_error("Personal playback requires a current acknowledged binding and connected reporter".into());
                return DomainUpdateResult::task(Task::none());
            }
            let finite = ticket.ticket.clone().into();
            state.pending_identified_playback =
                Some(IdentifiedPlaybackBinding::PersonalChannel(ticket));
            update_player::<P>(
                context,
                PlayerMessage::PlayChannelDirective {
                    ticket: finite,
                    media,
                },
            )
        }
        PlayerMessage::PlayIdentifiedOrdinary { binding, media } => {
            if !P::supports_identified_playback() || binding.version != 1
                || !crate::channel_mode::ordinary_binding_ledger_ranges(&binding)
                || binding.progress_policy != ferrex_core::domain::watch::ChannelProgressPolicy::Ordinary
                || !binding.canonical_media_key.is_valid()
                || binding.media_id != media.media_id
                || !matches!(binding.media_id, MediaID::Movie(_) | MediaID::Episode(_))
            {
                context.ui.set_video_error("Ordinary playback requires a current acknowledged viewing and connected reporter".into());
                return DomainUpdateResult::task(Task::none());
            }
            if !state
                .accepted_ordinary_deliveries
                .insert(binding.delivery_id)
            {
                return DomainUpdateResult::task(Task::none());
            }
            if !state.ordinary_recovery_pending
                || !matches!(state.identified_playback.as_ref(), Some(IdentifiedPlaybackBinding::Ordinary(previous)) if previous.viewing_id == binding.viewing_id)
            {
                state.pending_track_intent = None;
            }
            state.ordinary_observations.insert(
                binding.delivery_id,
                OrdinaryObservationQueue::new(binding.clone()),
            );
            let media_id = binding.media_id;
            state.pending_identified_playback =
                Some(IdentifiedPlaybackBinding::Ordinary(binding));
            state.pending_channel_ticket = None;
            update_player::<P>(
                context,
                PlayerMessage::PlayMediaWithId(media, media_id),
            )
        }
        PlayerMessage::OrdinaryViewingAcknowledged { request, receipt } => {
            let Some(queue) = state
                .ordinary_observations
                .get_mut(&request.binding.delivery_id)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if !queue.acknowledge(&request, &receipt) {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
                &mut state.identified_playback
                && binding.delivery_id == request.binding.delivery_id
            {
                *binding = queue.binding().clone();
            }
            let closed = queue.is_closed();
            let next = queue
                .dispatch()
                .map_or_else(Task::none, P::ordinary_viewing_observation);
            if closed {
                state
                    .ordinary_observations
                    .remove(&request.binding.delivery_id);
            }
            DomainUpdateResult::task(next)
        }
        PlayerMessage::RetryOrdinaryViewingObservation { delivery_id } => {
            let retry = state
                .ordinary_observations
                .get_mut(&delivery_id)
                .and_then(|queue| queue.pending().cloned())
                .map_or_else(Task::none, P::ordinary_viewing_observation);
            DomainUpdateResult::task(retry)
        }
        PlayerMessage::PlayChannelDirective { ticket, media } => {
            if !P::supports_channels() {
                context.ui.set_video_error(
                    "Channel playback is not connected to this player".into(),
                );
                return DomainUpdateResult::task(Task::none());
            }
            if ticket.media_id != media.media_id
                || !matches!(
                    ticket.media_id,
                    MediaID::Movie(_) | MediaID::Episode(_)
                )
            {
                context.ui.set_video_error(
                    "Channel directive does not match the playable media"
                        .into(),
                );
                return DomainUpdateResult::task(Task::none());
            }
            if !state
                .accepted_channel_directives
                .insert(ticket.directive_id)
            {
                return DomainUpdateResult::task(Task::none());
            }
            let media_id = ticket.media_id;
            state.pending_channel_ticket = Some(ticket);
            update_player::<P>(
                context,
                PlayerMessage::PlayMediaWithId(media, media_id),
            )
        }
        PlayerMessage::StreamSourceResolved { attempt, result } => {
            if state.pending_source_attempt != Some(attempt)
                || state.playback_attempt != attempt
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.pending_source_attempt = None; // single consumption, including failure
            update_player::<P>(
                context,
                match result {
                    Ok(source) => PlayerMessage::SetStreamSource(source),
                    Err(refusal) => {
                        PlayerMessage::StreamUrlResolutionFailed(refusal)
                    }
                },
            )
        }
        PlayerMessage::PlaybackEnded {
            attempt,
            generation,
            sequence,
        } => {
            if !state.admits_playback_end(attempt, generation, sequence) {
                return DomainUpdateResult::task(Task::none());
            }
            // The broker knows titles only. The end of anything else is ours.
            if !matches!(state.playback_context, PlaybackContext::Channel(_))
                && state.untitled.is_none()
                && state.companion_eof_broker
                && P::supports_companion_eof_broker()
            {
                let eof = match state.capture_companion_eof() {
                    Ok(eof)
                        if eof.readback().snapshot.generation == generation
                            && eof
                                .readback()
                                .snapshot
                                .last_sequence
                                .map_or(0, |s| s.get())
                                == sequence =>
                    {
                        eof
                    }
                    _ => {
                        context.ui.set_video_error("Playback ended. Queue completion needs reconciliation.".into());
                        return DomainUpdateResult::task(Task::none());
                    }
                };
                // This one event belongs to the retained broker. Normal EOF,
                // watch completion and local auto-advance have not been issued.
                state.delivered_eof = Some((attempt, generation));
                return DomainUpdateResult::task(P::companion_eof_boundary(
                    eof,
                ));
            }
            let (_, snapshot) =
                state.pending_eof.take().expect("checked pending EOF");
            if let PlaybackContext::Channel(ticket) =
                state.playback_context.clone()
            {
                state.delivered_eof = Some((attempt, generation));
                return DomainUpdateResult::task(
                    bound_channel_command_task::<P>(
                        state,
                        ChannelCommand::Observation(ChannelObservation {
                            ticket,
                            local_engine_generation: generation.get(),
                            event_sequence: sequence,
                            kind: ChannelObservationKind::Eof,
                            position_ms: snapshot
                                .position
                                .as_millis()
                                .min(u64::MAX as u128)
                                as u64,
                            duration_ms: snapshot.duration.map(|v| {
                                v.as_millis().min(u64::MAX as u128) as u64
                            }),
                        }),
                    ),
                );
            }
            state.delivered_eof = Some((attempt, generation));
            let final_sample = ordinary_snapshot_task::<P>(
                state,
                &snapshot,
                OrdinaryViewingTerminal::Eof,
            );
            let mut result =
                update_player::<P>(context, PlayerMessage::EndOfStream);
            result.task = sequence_tasks([final_sample, result.task]);
            result
        }
        PlayerMessage::ResetAttempt(attempt) => {
            if attempt != state.playback_attempt {
                return DomainUpdateResult::task(Task::none());
            }
            update_player::<P>(context, PlayerMessage::ResetAfterStop)
        }
        PlayerMessage::PlayTrailer {
            file,
            words,
            length,
        } => {
            close_video(state);
            // What played before must not speak for a trailer: neither its
            // title nor its queue, and above all not its place.
            state.reset();
            state.queue = None;
            state.queue_items.clear();
            let _ = context.watch_progress.take_pending_resume_position();
            state.untitled = Some(Untitled::Trailer(words));
            state.last_valid_duration =
                length.unwrap_or_default().as_secs_f64();

            let attempt = state.playback_attempt;
            state.pending_source_attempt = Some(attempt);
            state.is_resolving_stream_url = true;
            let api = Arc::clone(&context.api_service);
            let server_url = context.server_url.to_string();
            DomainUpdateResult::task(Task::perform(
                resolve_playback_stream_source(
                    api,
                    server_url,
                    file,
                    Duration::ZERO,
                    None,
                    false,
                ),
                move |result| {
                    P::playback_message(PlayerMessage::StreamSourceResolved {
                        attempt,
                        result: result.map_err(Into::into),
                    })
                },
            ))
        }

        PlayerMessage::NavigateBack => {
            let update_task = begin_ordinary_exit::<P>(state);

            let tasks = sequence_tasks([
                update_task,
                Task::done(P::playback_message(PlayerMessage::ResetAttempt(
                    state.playback_attempt,
                ))),
                Task::done(P::navigate_back_after_stop(state.playback_attempt)),
            ]);

            DomainUpdateResult::task(tasks)
        }

        PlayerMessage::NavigateHome => {
            let update_task = begin_ordinary_exit::<P>(state);

            let tasks = sequence_tasks([
                update_task,
                Task::done(P::playback_message(PlayerMessage::ResetAttempt(
                    state.playback_attempt,
                ))),
                Task::done(P::navigate_home_after_stop(state.playback_attempt)),
            ]);

            DomainUpdateResult::task(tasks)
        }

        PlayerMessage::Play => {
            let Some(video) = state.video_opt.as_mut() else {
                return DomainUpdateResult::task(Task::none());
            };
            video.set_paused(false);
            DomainUpdateResult::task(progress_checkpoint_task::<P>(state))
        }

        PlayerMessage::Pause => {
            let Some(video) = state.video_opt.as_mut() else {
                return DomainUpdateResult::task(Task::none());
            };
            video.set_paused(true);
            DomainUpdateResult::task(progress_checkpoint_task::<P>(state))
        }

        PlayerMessage::PlayPause => {
            let task = if let Some(video) = &mut state.video_opt {
                let is_paused = video.paused();
                video.set_paused(!is_paused);
                progress_checkpoint_task::<P>(state)
            } else {
                Task::none()
            };
            state.update_controls(true);
            DomainUpdateResult::task(task)
        }

        PlayerMessage::ResetAfterStop => {
            // Reset only after the final progress task has been constructed.
            // Every completed exit path funnels through this message, so one
            // idempotent shell event also restores a dedicated native-player
            // host for stop, EOF, close, back, and home navigation.
            let final_sample = ordinary_current_task::<P>(
                state,
                OrdinaryViewingTerminal::Stop,
            );
            state.reset();
            DomainUpdateResult::with_events(
                final_sample,
                vec![PlaybackWindowEvent::PlaybackExited],
            )
        }

        PlayerMessage::Stop => {
            let update_task = begin_ordinary_exit::<P>(state);

            // Serialize progress, reset, and navigation messages so the shell
            // cannot tear down the player before persistence is dispatched.
            let tasks = sequence_tasks([
                update_task,
                Task::done(P::playback_message(PlayerMessage::ResetAttempt(
                    state.playback_attempt,
                ))),
                Task::done(P::navigate_back_after_stop(state.playback_attempt)),
            ]);

            // Return tasks without resetting yet
            DomainUpdateResult::task(tasks)
        }

        PlayerMessage::StopForNavigation => {
            let checkpoint = begin_ordinary_exit::<P>(state);
            DomainUpdateResult::task(sequence_tasks([
                checkpoint,
                Task::done(P::playback_message(PlayerMessage::ResetAttempt(
                    state.playback_attempt,
                ))),
            ]))
        }

        PlayerMessage::Seek(position) => {
            if !position.is_finite() || !state.seek_controls_enabled() {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(video) = &mut state.video_opt {
                let position = position.max(0.0);
                state.dragging = true;
                state.last_valid_position = position;
                state.last_seek_position = Some(position);
                // Keep the established bounded preview cadence. The widget
                // supplies local coordinates; no window geometry is inferred.
                let now = Instant::now();
                if drag_seek_is_due(state.last_seek_time, now) {
                    if let Err(error) =
                        video.seek(Duration::from_secs_f64(position), false)
                    {
                        warn!("Could not preview seek: {error}");
                    }
                    state.last_seek_time = Some(now);
                    state.pending_seek_position = None;
                } else {
                    state.pending_seek_position = Some(position);
                }
                state.update_controls(true);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SeekDragCancelled => {
            cancel_seek_drag(state);
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SeekRelease => {
            let final_seek_position = state
                .pending_seek_position
                .take()
                .or(state.last_seek_position.take());
            state.dragging = false;
            state.last_seek_time = None;
            // Perform the seek on release
            if let Some(video) = &mut state.video_opt {
                if let Some(seek_position) = final_seek_position {
                    log::debug!(
                        "Starting seek to position: {:.2}s",
                        seek_position
                    );
                    let duration = Duration::try_from_secs_f64(seek_position)
                        .unwrap_or_default();
                    if let Err(err) = video.seek(duration, false) {
                        error!(
                            "Failed to seek video to {:.3}s: {}",
                            duration.as_secs_f64(),
                            err
                        );
                    } else {
                        if let Some(after) = ordinary_seek_after {
                            state.channel_seek_after = Some(after);
                        }
                        state.seeking = true;
                        state.seek_started_time = Some(Instant::now());
                    }
                }
                state.update_controls(true);

                if matches!(state.playback_context, PlaybackContext::Channel(_))
                {
                    return DomainUpdateResult::task(Task::none());
                }
                let Some(media_id) = state.current_media_id else {
                    return DomainUpdateResult::task(Task::none());
                };
                // Send progress update after seek completes
                return DomainUpdateResult::task(reported_progress_task::<P>(
                    media_id,
                    state.last_valid_position,
                    state.last_valid_duration,
                    state,
                ));
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SeekBarPressed => {
            // Only start seeking if we have a valid seek position
            // (which means the mouse was within the seek bar's vertical hit zone)
            if let Some(_video) = &state.video_opt {
                // Check if we have a valid seek position from MouseMoved
                if let Some(seek_position) = state.last_seek_position {
                    // Start dragging
                    state.dragging = true;
                    // Update visual position
                    state.last_valid_position = seek_position;
                    state.update_controls(true);
                    debug!(
                        "Seek bar pressed - starting drag at position: {:.2}s",
                        seek_position
                    );
                } else {
                    // Mouse was outside the seek bar's vertical hit zone
                    debug!(
                        "Seek bar pressed but mouse is outside valid vertical zone - ignoring"
                    );
                }
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SeekDone => {
            // Seek operation completed, clear seeking flag
            if let (Some(video), Some(media_id)) =
                (&mut state.video_opt, state.current_media_id)
            {
                let video_pos = video.position().as_secs_f64();
                debug!(
                    "SeekDone: Clearing seeking flag. Video position: {:.2}s, UI position: {:.2}s",
                    video_pos, state.last_valid_position
                );
                state.seeking = false;
                state.seek_started_time = None;
                if matches!(state.playback_context, PlaybackContext::Channel(_))
                {
                    return DomainUpdateResult::task(Task::none());
                }
                // Send progress update after seek completes
                DomainUpdateResult::task(reported_progress_task::<P>(
                    media_id,
                    video_pos,
                    state.last_valid_duration,
                    state,
                ))
            } else {
                debug!("SeekDone: Clearing seeking flag (no video)");
                DomainUpdateResult::task(Task::none())
            }
        }

        PlayerMessage::SeekRelative(secs)
        | PlayerMessage::SeekRelativeWithoutControls(secs) => {
            let show_controls =
                matches!(message, PlayerMessage::SeekRelative(_));
            if let Some(video) = &mut state.video_opt {
                // Prefer backend position, then state.position, then last_valid_position
                let backend_pos = video.position().as_secs_f64();
                let base_pos = if state.seeking {
                    state.last_valid_position
                } else if backend_pos > 0.0 {
                    backend_pos
                } else {
                    state.last_valid_position
                };

                // Determine reliable duration for clamping
                let raw_duration =
                    state.source_duration.unwrap_or(state.last_valid_duration);
                let clamp_duration = if raw_duration > 0.0 {
                    raw_duration
                } else if state.last_valid_duration > 0.0 {
                    state.last_valid_duration
                } else {
                    f64::INFINITY // avoid clamping to 0
                };

                // Calculate new position with bounds
                let mut new_position = (base_pos + secs).max(0.0);
                if clamp_duration.is_finite() {
                    new_position = new_position.min(clamp_duration);
                }

                let effective_delta = new_position - base_pos;
                let Some(delta) = DurationDelta::from_seconds(effective_delta)
                else {
                    return DomainUpdateResult::task(Task::none());
                };
                if delta.magnitude() == Duration::ZERO {
                    state.last_valid_position = new_position;
                } else if let Err(err) =
                    video.apply_command(PlaybackCommand::SeekRelative(delta))
                {
                    error!(
                        "Failed to seek video by {:.3}s: {}",
                        effective_delta, err
                    );
                } else {
                    if let Some(after) = ordinary_seek_after {
                        state.channel_seek_after = Some(after);
                    }
                    state.seeking = true;
                    state.seek_started_time = Some(Instant::now());
                    // Update position immediately for responsive controls. The
                    // event-driven snapshot confirms completion and replaces
                    // this prediction with the observed position.
                    state.last_valid_position = new_position;
                }

                if show_controls {
                    state.update_controls(true);
                }
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SetVolume(volume) => {
            if let Some(video) = &mut state.video_opt {
                let new_volume = volume.clamp(0.0, 1.0);
                state.volume = new_volume;
                video.set_volume(new_volume);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::AdjustVolume(delta) => {
            let volume = (state.volume + delta).clamp(0.0, 1.0);
            update_player::<P>(context, PlayerMessage::SetVolume(volume))
        }

        PlayerMessage::SetMuted(muted) => {
            if let Some(video) = &mut state.video_opt {
                state.is_muted = muted;
                video.set_muted(muted);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleMute => {
            if let Some(video) = &mut state.video_opt {
                state.is_muted = !state.is_muted;
                video.set_muted(state.is_muted);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::VideoLoadCompleted {
            attempt,
            generation,
            success,
        } => {
            if attempt != state.playback_attempt
                || generation != state.playback_generation
            {
                return DomainUpdateResult::task(Task::none());
            }
            // The loader already displayed the specific embedded-renderer
            // error. Keep it instead of overwriting it with a generic message.
            if !success {
                return DomainUpdateResult::task(Task::none());
            }
            update_player::<P>(context, PlayerMessage::VideoLoaded(success))
        }
        PlayerMessage::VideoLoaded(success) => {
            // Legacy callers carry no attempt identity. At minimum they must
            // still own a source, and success must belong to an actual current
            // provider. Cancellation clears both before its deferred reset.
            if !has_current_playback_source(state)
                || (success
                    && !state.video_opt.as_ref().is_some_and(|video| {
                        video.snapshot().generation == state.playback_generation
                    }))
            {
                return DomainUpdateResult::task(Task::none());
            }
            if success {
                // Query available tracks
                state.update_available_tracks();
                context.ui.set_player_view();
                let mut result = DomainUpdateResult::task(Task::none());
                if let Some(event) = take_native_presenter_window_event(state) {
                    result = result.add_event(event);
                }
                result
            } else {
                context
                    .ui
                    .set_video_error("Failed to load video".to_string());
                DomainUpdateResult::task(Task::none())
            }
        }

        PlayerMessage::EndOfStream => {
            // What has no title never accepts an EOF from the previous decoder.
            if state.untitled.is_some()
                && !state.playback_snapshot().is_some_and(|snapshot| {
                    snapshot.generation == state.playback_generation
                        && snapshot.state == PlaybackState::Ended
                        && snapshot.end_reason == Some(EndReason::Eof)
                })
            {
                return DomainUpdateResult::task(Task::none());
            }
            // Uncorrelated legacy EOF messages cannot close an identified viewing.
            if matches!(
                state.identified_playback,
                Some(IdentifiedPlaybackBinding::Ordinary(_))
            ) && !state.playback_snapshot().is_some_and(|snapshot| {
                snapshot.generation == state.playback_generation
                    && snapshot.state == PlaybackState::Ended
                    && snapshot.end_reason == Some(EndReason::Eof)
            }) {
                return DomainUpdateResult::task(Task::none());
            }
            info!("End of stream - finalizing playback");

            // Capture position and duration for final progress update
            if let Some(media_id) = state.current_media_id {
                let (position, duration) = current_playback_progress(state);

                // Only a correlated natural end may hold the player open.
                // The companion broker and the ordinary terminal observation
                // retain their existing ordering before this presentation.
                if context.episodes.present_ending()
                    && state.delivered_eof
                        == Some((
                            state.playback_attempt,
                            state.playback_generation,
                        ))
                    && state.untitled.is_none()
                    && matches!(
                        state.playback_context,
                        PlaybackContext::Ordinary
                    )
                    && let Some(finished) = P::finished_title(
                        state.playback_attempt,
                        state.playback_generation,
                        media_id,
                    )
                {
                    return DomainUpdateResult::task(sequence_tasks([
                        reported_progress_task::<P>(
                            media_id, position, duration, state,
                        ),
                        Task::done(finished),
                    ]));
                }

                // If current is an episode, attempt to play the next; else exit
                if let MediaID::Episode(current_ep) = media_id
                    && context.episodes.auto_advance_enabled()
                {
                    let next = context.episodes.next_episode(current_ep);
                    if next == Neighbor::Unknown {
                        // Neither the last episode nor one with a successor.
                        return DomainUpdateResult::task(Task::done(
                            P::await_series(current_ep, state.playback_attempt),
                        ));
                    }

                    if let Neighbor::Episode(next_ep) = next {
                        // Persist final progress before starting the next episode.
                        let tasks = sequence_tasks([
                            reported_progress_task::<P>(
                                MediaID::Episode(current_ep),
                                position,
                                duration,
                                state,
                            ),
                            Task::done(P::continue_media(
                                MediaID::Episode(next_ep),
                                state.playback_attempt,
                            )),
                        ]);
                        return DomainUpdateResult::task(tasks);
                    }
                }

                // Fallback: no next episode -> reset and navigate back
                let tasks = sequence_tasks([
                    reported_progress_task::<P>(
                        media_id, position, duration, state,
                    ),
                    Task::done(P::playback_message(
                        PlayerMessage::ResetAttempt(state.playback_attempt),
                    )),
                    Task::done(P::navigate_back_after_stop(
                        state.playback_attempt,
                    )),
                ]);
                DomainUpdateResult::task(tasks)
            } else {
                // No media id - just reset and navigate back
                let tasks = sequence_tasks([
                    Task::done(P::playback_message(
                        PlayerMessage::ResetAttempt(state.playback_attempt),
                    )),
                    Task::done(P::navigate_back_after_stop(
                        state.playback_attempt,
                    )),
                ]);
                DomainUpdateResult::task(tasks)
            }
        }

        PlayerMessage::PlaybackEventsReady => {
            let snapshot = state.video_opt.as_mut().map(|video| {
                video.synchronize_snapshot();
                video.snapshot().clone()
            });
            let Some(snapshot) = snapshot else {
                return DomainUpdateResult::task(Task::none());
            };

            apply_snapshot_to_domain(state, &snapshot);
            if snapshot.presenter == crate::contract::PresenterState::Failed {
                return finish_native_presenter_update::<P>(state, context.ui);
            }
            let mut result = if let Some(task) =
                handle_synchronized_terminal::<P>(state, context.ui, &snapshot)
            {
                DomainUpdateResult::task(task)
            } else {
                DomainUpdateResult::task(Task::none())
            };
            if matches!(state.playback_context, PlaybackContext::Channel(_))
                && !matches!(
                    snapshot.state,
                    PlaybackState::Ended
                        | PlaybackState::Failed
                        | PlaybackState::Terminated
                )
            {
                result = DomainUpdateResult::task(channel_snapshot_task::<P>(
                    state,
                    &snapshot,
                    ChannelObservationKind::ConfirmedPosition,
                ));
            }
            if let Some(event) = take_native_presenter_window_event(state) {
                result = result.add_event(event);
            }
            result
        }

        PlayerMessage::CaptureNativeVideoHost(window_id) => {
            #[cfg(feature = "ui")]
            {
                return DomainUpdateResult::task(
                    crate::native_video_slot::capture_iced_native_host(
                        window_id,
                    )
                    .map(move |result| {
                        P::playback_message(
                            PlayerMessage::NativeVideoHostCaptured {
                                window_id,
                                result: result
                                    .map(|_| ())
                                    .map_err(|error| error.to_string()),
                            },
                        )
                    }),
                );
            }

            #[cfg(not(feature = "ui"))]
            {
                let _ = window_id;
                DomainUpdateResult::task(Task::none())
            }
        }

        PlayerMessage::NativeVideoHostCaptured { window_id, result } => {
            log::debug!(
                "native presenter host capture task completed: success={}",
                result.is_ok()
            );
            if let Err(detail) = result
                && let Some(video) = state.video_opt.as_mut()
            {
                video.native_host_capture_failed(window_id, detail);
                video.synchronize_snapshot();
            }
            finish_native_presenter_update::<P>(state, context.ui)
        }

        PlayerMessage::NativePresenterUpdated => {
            if let Some(video) = state.video_opt.as_mut() {
                video.synchronize_snapshot();
            }
            finish_native_presenter_update::<P>(state, context.ui)
        }

        PlayerMessage::NativePresenterRefresh => {
            if let Some(video) = state.video_opt.as_mut() {
                video.refresh_native_presenter();
            }
            finish_native_presenter_update::<P>(state, context.ui)
        }

        PlayerMessage::Reload => {
            // This is handled in main.rs as it calls load_video
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ShowControls => {
            state.update_controls(true);
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::HideControls => {
            state.hide_controls();
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleFullscreen => {
            let (native_mpv_fullscreen, host_owned) =
                state.playback_snapshot().map_or((None, false), |snapshot| {
                    let host_owned = snapshot.target.host_owns_fullscreen();
                    ((!host_owned).then_some(snapshot.fullscreen), host_owned)
                });

            if let Some(confirmed_fullscreen) = native_mpv_fullscreen {
                let requested_fullscreen = !confirmed_fullscreen;
                if let Some(video) = state.video_opt.as_mut()
                    && let Err(error) = video.apply_command(
                        crate::contract::PlaybackCommand::SetFullscreen(
                            requested_fullscreen,
                        ),
                    )
                {
                    warn!("Could not change mpv fullscreen state: {error}");
                }
                DomainUpdateResult::task(Task::none())
            } else {
                let requested_fullscreen = !state.is_fullscreen;
                if host_owned
                    && let Some(video) = state.video_opt.as_mut()
                    && let Err(error) = video.apply_command(
                        crate::contract::PlaybackCommand::SetFullscreen(
                            requested_fullscreen,
                        ),
                    )
                {
                    warn!(
                        "Could not mirror the window's fullscreen state: {error}"
                    );
                }
                state.is_fullscreen = requested_fullscreen;
                let mode = if requested_fullscreen {
                    Mode::Fullscreen
                } else {
                    Mode::Windowed
                };

                // Emit SetWindowMode event instead of managing window directly
                DomainUpdateResult::with_events(
                    Task::none(),
                    vec![PlaybackWindowEvent::SetWindowMode(mode)],
                )
            }
        }

        PlayerMessage::DisableFullscreen => {
            let (native_mpv_fullscreen, host_owned) =
                state.playback_snapshot().map_or((None, false), |snapshot| {
                    let host_owned = snapshot.target.host_owns_fullscreen();
                    ((!host_owned).then_some(snapshot.fullscreen), host_owned)
                });
            if native_mpv_fullscreen == Some(true) {
                if let Some(video) = state.video_opt.as_mut()
                    && let Err(error) = video.apply_command(
                        crate::contract::PlaybackCommand::SetFullscreen(false),
                    )
                {
                    warn!("Could not leave mpv fullscreen state: {error}");
                }
                DomainUpdateResult::task(Task::none())
            } else if native_mpv_fullscreen.is_some() {
                DomainUpdateResult::task(Task::none())
            } else if state.is_fullscreen {
                if host_owned
                    && let Some(video) = state.video_opt.as_mut()
                    && let Err(error) = video.apply_command(
                        crate::contract::PlaybackCommand::SetFullscreen(false),
                    )
                {
                    warn!(
                        "Could not mirror the window's fullscreen state: {error}"
                    );
                }
                state.is_fullscreen = false;
                DomainUpdateResult::with_events(
                    Task::none(),
                    vec![PlaybackWindowEvent::SetWindowMode(Mode::Windowed)],
                )
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }

        PlayerMessage::ToggleDiagnostics => {
            state.show_diagnostics = !state.show_diagnostics;
            state.update_controls(true);
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleSettings => {
            state.update_controls(true);
            state.show_settings = !state.show_settings;

            // Close subtitle menu if open
            if state.show_settings {
                state.show_quality_scale = false;
                state.show_film_details = false;
                state.show_subtitle_menu = false;
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::MouseMoved(at) => {
            if state.pointer_moved(at) {
                state.update_controls(true);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::PointerLeft => {
            // Crossing back into the player counts even at the same edge pixel.
            state.last_pointer = None;
            cancel_seek_drag(state);
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::VideoClicked => {
            let now = std::time::Instant::now();
            if let Some((last_click, was_paused)) = state.last_click_time
                && now.duration_since(last_click).as_millis() < 300
            {
                // Double click: undo the first click's pause toggle by
                // restoring the recorded state, since a second toggle could
                // read a pause state the backend has not applied yet.
                state.last_click_time = None;
                if let Some(was_paused) = was_paused
                    && let Some(video) = state.video_opt.as_mut()
                {
                    video.set_paused(was_paused);
                }
                update_player::<P>(context, PlayerMessage::ToggleFullscreen)
            } else {
                // Single click
                let was_paused = state.video_opt.as_ref().map(|v| v.paused());
                state.last_click_time = Some((now, was_paused));
                update_player::<P>(context, PlayerMessage::PlayPause)
            }
        }

        PlayerMessage::VideoDoubleClicked => {
            update_player::<P>(context, PlayerMessage::ToggleFullscreen)
        }

        PlayerMessage::SetPlaybackSpeed(speed) => {
            if let Some(video) = &mut state.video_opt {
                state.playback_speed = speed;
                let _ = video.set_speed(speed);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SetContentFit(fit) => {
            state.content_fit = fit;
            if let Some(video) = state.video_opt.as_mut()
                && let Err(error) = video.apply_command(
                    crate::contract::PlaybackCommand::SetContentFit(
                        crate::video::playback_content_fit(fit),
                    ),
                )
            {
                warn!("Could not change playback content fit: {error}");
            }
            DomainUpdateResult::task(Task::none())
        }

        // Track selection messages
        PlayerMessage::AudioTrackSelected(index) => {
            state.update_controls(true);
            if let Err(e) = state.select_audio_track(index) {
                error!("{}", e);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SubtitleTrackSelected(index) => {
            state.update_controls(true);
            if let Err(e) = state.select_subtitle_track(index) {
                error!("{}", e);
            }
            // Close subtitle menu after selection
            state.show_subtitle_menu = false;
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ChapterSelected(chapter_id) => {
            if let Err(error) = state.select_chapter(chapter_id) {
                error!("{error}");
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::EditionSelected(edition_id) => {
            if let Err(error) = state.select_edition(edition_id) {
                error!("{error}");
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleSubtitles => {
            if let Err(e) = state.toggle_subtitles() {
                error!("{}", e);
            }
            // Close subtitle menu after toggling
            state.show_subtitle_menu = false;
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleSubtitleMenu => {
            state.update_controls(true);
            state.show_subtitle_menu = !state.show_subtitle_menu;
            // Close settings if open
            if state.show_subtitle_menu {
                state.show_quality_scale = false;
                state.show_film_details = false;
                state.show_settings = false;
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleQualityScale => {
            state.update_controls(true);
            state.show_quality_scale = !state.show_quality_scale;
            // Close other menus if open
            if state.show_quality_scale {
                state.show_film_details = false;
                state.show_settings = false;
                state.show_subtitle_menu = false;
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleFilmDetails => {
            state.update_controls(true);
            state.show_film_details = !state.show_film_details;
            // Close other menus if open
            if state.show_film_details {
                state.show_quality_scale = false;
                state.show_settings = false;
                state.show_subtitle_menu = false;
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::QualitySelected(quality) => {
            state.update_controls(true);
            state.show_quality_scale = false;
            if let Some(video) = state.video_opt.as_mut()
                && let Err(error) = video.choose_quality(quality)
            {
                warn!("Could not change the quality: {error}");
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::SourceSelected(file) => {
            state.update_controls(true);
            state.show_quality_scale = false;
            // A party can have begun, or another title, since it was shown.
            let known = state.sources().iter().any(|one| one.file == file);
            if known
                && let Some(video) = state.video_opt.as_mut()
                && let Err(error) = video.pick_source(file)
            {
                warn!("Could not change the source: {error}");
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::PlayOffer => {
            let (Some((offer, place)), Some(media), Some(media_id), false) = (
                state.offer.clone(),
                state.current_media.clone(),
                state.current_media_id,
                state.in_step,
            ) else {
                return DomainUpdateResult::task(Task::none());
            };
            context.ui.clear_error();
            context.ui.set_loading_video_view(String::new());
            state.pending_pick = Some((media_id, offer.file, place));
            if state.identified_playback.is_none() {
                return update_player::<P>(
                    context,
                    PlayerMessage::PlayMediaWithId(media, media_id),
                );
            }
            // An identified viewing only goes on once the server knows.
            DomainUpdateResult::task(request_ordinary_recovery::<P>(state))
        }

        PlayerMessage::CycleAudioTrack => {
            if let Err(e) = state.cycle_audio_track() {
                error!("{}", e);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::CycleSubtitleTrack => {
            if let Err(e) = state.cycle_subtitle_track() {
                error!("{}", e);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::CycleSubtitleSimple => {
            if let Err(e) = state.cycle_subtitle_simple() {
                error!("{}", e);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::TracksLoaded => {
            // Tracks have been loaded, update notification
            state.update_track_notification();
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::CheckControlsVisibility => {
            // Periodically clear notifications and hide controls if idle.
            state.update_track_notification();
            state.hide_idle_controls();
            DomainUpdateResult::task(Task::none())
        }

        // New Phase 2 direct command handlers
        PlayerMessage::SeekTo(duration) => {
            let Some(video) = state.video_opt.as_mut() else {
                return DomainUpdateResult::task(Task::none());
            };
            if let Err(error) =
                video.apply_command(PlaybackCommand::SeekAbsolute(duration))
            {
                error!(
                    "Failed to seek video to {:.3}s: {error}",
                    duration.as_secs_f64()
                );
            } else {
                if let Some(after) = ordinary_seek_after {
                    state.channel_seek_after = Some(after);
                }
                state.dragging = false;
                state.seeking = true;
                state.seek_started_time = Some(Instant::now());
                state.last_valid_position = duration.as_secs_f64();
                state.last_seek_position = None;
                state.pending_seek_position = None;
                state.last_seek_time = None;
                state.update_controls(true);
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleShuffle => {
            // Toggle shuffle state
            state.is_shuffle_enabled = !state.is_shuffle_enabled;
            info!("Shuffle toggled to: {}", state.is_shuffle_enabled);
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::ToggleRepeat => {
            // Toggle repeat state
            state.is_repeat_enabled = !state.is_repeat_enabled;
            info!("Repeat toggled to: {}", state.is_repeat_enabled);
            DomainUpdateResult::task(Task::none())
        }

        // Episode navigation: Next by ordering, Prev = restart or previous by ordering (<5%)
        PlayerMessage::FinishLineup(_)
        | PlayerMessage::ReviewLineupEnd(_)
        | PlayerMessage::CancelLineupEnd(_)
        | PlayerMessage::SkipChannelTurn(_) => {
            return DomainUpdateResult::task(Task::none());
        }
        PlayerMessage::NextEpisode => {
            let (current_episode_id, mid_opt) =
                if let Some(MediaID::Episode(episode)) = state.current_media_id
                {
                    (episode, state.current_media_id)
                } else {
                    return DomainUpdateResult::task(Task::none());
                };
            let (pos, dur) = current_playback_progress(state);

            // Resolve next strictly by ordering using repo accessor
            let next = context.episodes.next_episode(current_episode_id);

            if let Neighbor::Episode(next_ep_id) = next {
                let progress_task = if let Some(mid) = mid_opt {
                    reported_progress_task::<P>(mid, pos, dur, state)
                } else {
                    Task::none()
                };

                let tasks = sequence_tasks([
                    progress_task,
                    Task::done(P::continue_media(
                        MediaID::Episode(next_ep_id),
                        state.playback_attempt,
                    )),
                ]);
                DomainUpdateResult::task(tasks)
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }

        PlayerMessage::PreviousEpisode => {
            let Some(MediaID::Episode(current)) = state.current_media_id else {
                return DomainUpdateResult::task(Task::none());
            };
            let Neighbor::Episode(previous) =
                context.episodes.previous_episode(current)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let (position, duration) = current_playback_progress(state);
            let progress = reported_progress_task::<P>(
                MediaID::Episode(current),
                position,
                duration,
                state,
            );
            DomainUpdateResult::task(sequence_tasks([
                progress,
                Task::done(P::continue_media(
                    MediaID::Episode(previous),
                    state.playback_attempt,
                )),
            ]))
        }

        PlayerMessage::ContinueMediaIfCurrent {
            media,
            media_id,
            attempt,
        } => {
            if state.playback_attempt != attempt {
                return DomainUpdateResult::task(Task::none());
            }
            update_player::<P>(
                context,
                PlayerMessage::PlayMediaWithId(media, media_id),
            )
        }
        PlayerMessage::PlayMediaWithId(media, media_id) => {
            if !state.ordinary_recovery_pending {
                state.pending_track_intent = None;
            }
            if state.identified_playback.is_some()
                && state.pending_identified_playback.is_none()
                && state.pending_channel_ticket.is_none()
            {
                // An unkeyed retry must not replace an identified viewing after
                // refusal/uncertainty. A new acknowledged delivery sets its
                // pending binding (or an explicit finite channel ticket) first.
                context.ui.set_video_error(
                    "Playback is waiting for an acknowledged start. Retry the original request.".into(),
                );
                return DomainUpdateResult::task(Task::none());
            }
            let outgoing = match state.identified_playback {
                Some(IdentifiedPlaybackBinding::Ordinary(_)) => {
                    ordinary_current_task::<P>(
                        state,
                        OrdinaryViewingTerminal::Stop,
                    )
                }
                Some(IdentifiedPlaybackBinding::PersonalChannel(_)) => {
                    progress_checkpoint_task::<P>(state)
                }
                None => Task::none(),
            };
            let Some(attempt) = state.begin_playback_attempt() else {
                context.ui.set_video_error(
                    "Playback request identity exhausted".into(),
                );
                return DomainUpdateResult::task(Task::none());
            };
            close_video(state);
            state.is_loading_video = false;
            state.pending_source_attempt = Some(attempt);
            state.channel_suspended = false;
            state.interrupted_channel_directive = None;
            state.identified_playback =
                state.pending_identified_playback.take();
            state.ordinary_recovery_pending = false;
            state.playback_context = state
                .pending_channel_ticket
                .take()
                .map_or(PlaybackContext::Ordinary, PlaybackContext::Channel);
            state.untitled = None;
            // Store current media and id
            state.current_media = Some(media.clone());
            state.current_media_id = Some(media_id);

            // Transfer pending resume position from media domain if available
            state.pending_resume_position = match &state.playback_context {
                PlaybackContext::Ordinary => {
                    context.watch_progress.take_pending_resume_position()
                }
                PlaybackContext::Channel(ticket) => {
                    Some(ticket.resume_position_ms as f32 / 1000.0)
                }
            };
            let together = state.in_party
                || matches!(
                    state.playback_context,
                    PlaybackContext::Channel(_)
                );
            let pick = state
                .pending_pick
                .take()
                .filter(|(title, ..)| *title == media_id && !together);
            let pick = pick.map(|(_, file, place)| {
                state.pending_resume_position = Some(place);
                file
            });

            // Seed playback UI with the position we expect to resume from (or clear if none)
            state.last_valid_position = state
                .pending_resume_position
                .map(|pos| pos as f64)
                .unwrap_or(0.0);

            // Set duration from media metadata if available
            if let Some(metadata) = &media.media_file_metadata
                && let Some(duration) = metadata.duration
            {
                state.last_valid_duration = duration;
            }

            // Content labeling uses server/decoder metadata only. Native HDR
            // output remains a separate observed diagnostic and is never
            // inferred from a filename or backend name.
            state.is_hdr_content = media
                .media_file_metadata
                .as_ref()
                .is_some_and(media_file_metadata_indicates_hdr);

            // Clear any previous stream before resolving a new authenticated URL.
            state.current_url = None;
            state.current_source = None;
            state.is_resolving_stream_url = true;
            state.stream_url_resolution_failed = false;

            let server_url = context.server_url.to_string();
            let file_id = media.id;
            let start = state.pending_resume_position.unwrap_or_default();
            let start = Duration::try_from_secs_f32(start).unwrap_or_default();
            let intent = state.pending_track_intent.as_ref();
            let intent = intent.filter(|(id, _)| *id == media_id);
            let languages = film::languages(intent.map(|(_, intent)| intent));
            let api = Arc::clone(&context.api_service);
            DomainUpdateResult::task(Task::batch([
                outgoing,
                Task::perform(
                    async move {
                        let pick = pick.as_deref();
                        film::open(
                            api,
                            &server_url,
                            file_id,
                            start,
                            languages,
                            pick,
                            together,
                        )
                        .await
                    },
                    move |result| {
                        P::playback_message(
                            PlayerMessage::StreamSourceResolved {
                                attempt,
                                result,
                            },
                        )
                    },
                ),
            ]))
        }

        PlayerMessage::ProgressHeartbeat => {
            if let Some(video) = state.video_opt.as_mut() {
                video.synchronize_snapshot();
            }
            let Some(snapshot) = state.playback_snapshot().cloned() else {
                return DomainUpdateResult::task(Task::none());
            };

            apply_snapshot_to_domain(state, &snapshot);
            if snapshot.presenter == crate::contract::PresenterState::Failed {
                return finish_native_presenter_update::<P>(state, context.ui);
            }
            if let Some(task) =
                handle_synchronized_terminal::<P>(state, context.ui, &snapshot)
            {
                return DomainUpdateResult::task(task);
            }

            if matches!(state.playback_context, PlaybackContext::Channel(_)) {
                return DomainUpdateResult::task(channel_snapshot_task::<P>(
                    state,
                    &snapshot,
                    ChannelObservationKind::ConfirmedPosition,
                ));
            }
            if matches!(
                state.identified_playback,
                Some(IdentifiedPlaybackBinding::Ordinary(_))
            ) {
                return DomainUpdateResult::task(ordinary_snapshot_task::<P>(
                    state,
                    &snapshot,
                    OrdinaryViewingTerminal::Heartbeat,
                ));
            }
            if let Some((media_id, position, duration)) =
                final_snapshot_progress(state, &snapshot)
                && position > 0.0
                && duration > 0.0
            {
                return DomainUpdateResult::task(reported_progress_task::<P>(
                    media_id, position, duration, state,
                ));
            }
            DomainUpdateResult::task(Task::none())
        }

        PlayerMessage::StreamUrlResolutionFailed(refusal) => {
            let channel_failure = match state.playback_context.clone() {
                PlaybackContext::Channel(ticket) => {
                    bound_channel_command_task::<P>(
                        state,
                        ChannelCommand::Observation(ChannelObservation {
                            ticket,
                            local_engine_generation: state
                                .playback_generation
                                .get(),
                            event_sequence: 0,
                            kind: ChannelObservationKind::LoadFailed,
                            position_ms: 0,
                            duration_ms: None,
                        }),
                    )
                }
                PlaybackContext::Ordinary => Task::none(),
            };
            state.current_url = None;
            state.current_source = None;
            state.is_resolving_stream_url = false;
            state.stream_url_resolution_failed = true;
            state.is_loading_video = false;
            let place = state.pending_resume_position.unwrap_or_default();
            state.offer = refusal.offer.map(|offer| (offer, place));
            context.ui.set_video_error(refusal.message);
            DomainUpdateResult::task(channel_failure)
        }

        // Accept a resolved source and kick off playback. The source keeps its
        // playback ticket in an Authorization header rather than the URI.
        PlayerMessage::SetStreamSource(source) => {
            state.is_resolving_stream_url = false;
            state.stream_url_resolution_failed = false;
            let display_url = if source.broadcast {
                "Live TV".to_owned()
            } else {
                source.uri().as_str().to_string()
            };
            state.set_playback_source(source);

            // If we're already in the Player view (e.g., next/prev episode while playing),
            // keep the Player view and swap streams seamlessly without showing the loading page.
            // Otherwise (e.g., initial play from library), show the loading view.
            let in_player_already =
                context.ui.is_player_view() || state.video_opt.is_some();

            // Clear any previous error
            context.ui.clear_error();

            if in_player_already {
                // Ensure we stay on the Player view for near-instant transitions
                context.ui.set_player_view();
                // Explicitly close the existing provider so load_video doesn't early-return
                close_video(state);
            } else {
                // The displayed/loading URL contains no playback credential.
                context.ui.set_loading_video_view(display_url);
            }

            let load = load_video::<P>(state, context.ui);
            if state.video_opt.is_none()
                && let PlaybackContext::Channel(ticket) =
                    state.playback_context.clone()
            {
                return DomainUpdateResult::task(Task::batch([
                    load,
                    bound_channel_command_task::<P>(
                        state,
                        ChannelCommand::Observation(ChannelObservation {
                            ticket,
                            local_engine_generation: state
                                .playback_generation
                                .get(),
                            event_sequence: 0,
                            kind: ChannelObservationKind::LoadFailed,
                            position_ms: 0,
                            duration_ms: None,
                        }),
                    ),
                ]));
            }
            DomainUpdateResult::task(load)
        }
    }
}

fn has_current_playback_source(state: &PlayerDomainState) -> bool {
    (state.current_media_id.is_some() || state.untitled.is_some())
        && (state.current_source.is_some() || state.current_url.is_some())
        && state.pending_source_attempt.is_none()
        && !state.is_resolving_stream_url
        && !state.stream_url_resolution_failed
}

/// Translate only an observation/control bound to the retained acknowledged
/// personal ticket. Completion counting remains server-owned; position samples
/// always checkpoint, and only a confirmed EOF advances an item.
pub fn personal_command_from_engine(
    state: &PlayerDomainState,
    command: ChannelCommand,
) -> Option<PersonalChannelCommand> {
    let Some(IdentifiedPlaybackBinding::PersonalChannel(ticket)) =
        &state.identified_playback
    else {
        return None;
    };
    let expected: crate::channel_mode::ChannelPlaybackTicket =
        ticket.ticket.clone().into();
    if !matches!(&state.playback_context, PlaybackContext::Channel(active) if active == &expected)
        || state.current_media_id != Some(expected.media_id)
    {
        return None;
    }

    let sample = |sample: ChannelObservation| {
        (sample.ticket == expected
            && (sample.kind == ChannelObservationKind::LoadFailed
                || sample.event_sequence > 0)
            && sample.local_engine_generation
                == state.playback_generation.get())
        .then(|| PersonalChannelPlaybackObservation {
            ticket: ticket.clone(),
            local_engine_generation: sample.local_engine_generation,
            event_sequence: sample.event_sequence,
            position_ms: sample.position_ms,
            duration_ms: sample.duration_ms,
        })
    };
    match command {
        ChannelCommand::Observation(observed) => {
            let kind = observed.kind;
            let observation = sample(observed)?;
            Some(match kind {
                ChannelObservationKind::ConfirmedPosition => {
                    PersonalChannelCommand::Checkpoint { observation }
                }
                ChannelObservationKind::Eof => {
                    PersonalChannelCommand::CompleteItem {
                        ticket: ticket.clone(),
                        observation,
                        reason: PersonalCompletionReason::Eof,
                    }
                }
                ChannelObservationKind::LoadFailed => {
                    PersonalChannelCommand::LoadFailed {
                        ticket: ticket.clone(),
                    }
                }
            })
        }
        ChannelCommand::Navigate {
            ticket: t,
            observation,
            step,
        } if t == expected => {
            let observation = match observation {
                Some(o) => Some(sample(o)?),
                None => None,
            };
            Some(match step {
                crate::channel_mode::ChannelStep::Previous => {
                    PersonalChannelCommand::PreviousItem {
                        ticket: ticket.clone(),
                        observation,
                    }
                }
                crate::channel_mode::ChannelStep::Next => {
                    PersonalChannelCommand::NextItem {
                        ticket: ticket.clone(),
                        observation,
                    }
                }
            })
        }
        ChannelCommand::Skip {
            ticket: t,
            observation,
        } if t == expected => Some(PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: match observation {
                Some(o) => Some(sample(o)?),
                None => None,
            },
        }),
        ChannelCommand::Pause {
            ticket: t,
            observation: Some(observation),
        } if t == expected => Some(PersonalChannelCommand::Pause {
            observation: sample(observation)?,
        }),
        ChannelCommand::Exit {
            ticket: t,
            observation,
        } if t == expected => Some(PersonalChannelCommand::Exit {
            observation: match observation {
                Some(o) => Some(sample(o)?),
                None => None,
            },
        }),
        ChannelCommand::Resume { ticket: t } if t == expected => {
            Some(PersonalChannelCommand::Resume {
                channel_id: ticket.ticket.channel_id,
            })
        }
        _ => None,
    }
}

fn bound_channel_command_task<P: PlaybackUpdatePort + 'static>(
    state: &PlayerDomainState,
    command: ChannelCommand,
) -> Task<P::AppMessage> {
    if matches!(
        state.identified_playback,
        Some(IdentifiedPlaybackBinding::PersonalChannel(_))
    ) {
        return personal_command_from_engine(state, command)
            .map_or_else(Task::none, P::personal_channel_command);
    }
    P::channel_command(command)
}

pub fn confirmed_personal_channel_observation(
    state: &PlayerDomainState,
) -> Option<PersonalChannelPlaybackObservation> {
    match personal_command_from_engine(
        state,
        ChannelCommand::Observation(confirmed_channel_observation(state)?),
    )? {
        PersonalChannelCommand::Checkpoint { observation } => Some(observation),
        _ => None,
    }
}

fn ordinary_snapshot_task<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
    snapshot: &PlaybackSnapshot,
    terminal: OrdinaryViewingTerminal,
) -> Task<P::AppMessage> {
    capture_ordinary_snapshot(state, snapshot, terminal)
        .map_or_else(Task::none, P::ordinary_viewing_observation)
}

fn capture_ordinary_snapshot(
    state: &mut PlayerDomainState,
    snapshot: &PlaybackSnapshot,
    terminal: OrdinaryViewingTerminal,
) -> Option<OrdinaryViewingObservationRequest> {
    // Stop can drain the decoder before PlaybackEventsReady runs.
    settle_ordinary_seek(state, snapshot);
    let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
        &state.identified_playback
    else {
        return None;
    };
    // An explicit replacement can retire a parent while its replay is
    // on screen. Only Stop may reuse the exact parked observation.
    if snapshot.generation != state.playback_generation
        || state.video_opt.as_ref().is_some_and(|v| {
            v.story_snapshot().is_some()
                && (terminal != OrdinaryViewingTerminal::Stop
                    || !v.parked_parent(snapshot))
        })
        || state.current_media_id != Some(binding.media_id)
    {
        return None;
    }
    let position_sequence = snapshot.last_position_sequence;
    // A preloaded decoder can report a paused resume offset before
    // playing a single frame. Do not promote it above an active screen.
    // A terminal drain may still use this delivery's last actual sample.
    let position_confirmed = position_sequence.is_some()
        && snapshot.first_playing_position.is_some()
        && state.ordinary_seek_confirmed(snapshot)
        && !matches!(
            snapshot.state,
            PlaybackState::Idle
                | PlaybackState::Loading
                | PlaybackState::Seeking
        );
    if terminal == OrdinaryViewingTerminal::Heartbeat
        && (!position_confirmed
            || !matches!(
                snapshot.state,
                PlaybackState::Playing | PlaybackState::Paused
            ))
    {
        return None;
    }
    if terminal == OrdinaryViewingTerminal::Eof
        && !(snapshot.state == PlaybackState::Ended
            && snapshot.end_reason == Some(EndReason::Eof))
    {
        return None;
    }
    let queue = state.ordinary_observations.get_mut(&binding.delivery_id)?;
    let sample = if !position_confirmed {
        // A pending seek/load cannot turn a requested cursor into evidence.
        // Closure can still carry this delivery's last captured actual sample.
        let mut sample = queue.last_sample().cloned()?;
        if terminal == OrdinaryViewingTerminal::Eof {
            // EOF establishes a new terminal event only. It cannot attest
            // to a landing or close a different decoder's observation.
            let sequence = snapshot.last_sequence?;
            if sample.local_engine_generation != snapshot.generation.get() {
                return None;
            }
            sample.event_sequence = sequence.get();
        }
        sample.terminal = terminal;
        sample
    } else {
        let sequence = if terminal == OrdinaryViewingTerminal::Eof {
            snapshot.last_sequence.or(position_sequence)
        } else {
            position_sequence
        };
        let sequence = sequence?;
        OrdinaryEngineObservation {
            local_engine_generation: snapshot.generation.get(),
            event_sequence: sequence.get(),
            position_ms: snapshot.position.as_millis().min(u64::MAX as u128)
                as u64,
            duration_ms: snapshot
                .duration
                .map(|d| d.as_millis().min(u64::MAX as u128) as u64),
            terminal,
        }
    };
    let was_pending = queue.pending().is_some();
    if !queue.capture(sample) || was_pending {
        return None;
    }
    queue.dispatch()
}

/// Freeze the current local delivery before native shutdown. A preceding
/// Stop or EOF may already have reset the player, leaving only its queue.
/// Returning a copy lets the app finish it without running player effects.
pub fn ordinary_shutdown_queue(
    state: &mut PlayerDomainState,
    binding: &crate::channel_mode::OrdinaryViewingBinding,
) -> Option<OrdinaryObservationQueue> {
    let delivery = binding.delivery_id;
    let queue = state.ordinary_observations.get(&delivery)?;
    if queue.binding() != binding || queue.is_closed() {
        return None;
    }
    if let Some(terminal) = queue.terminal_drain() {
        return Some(terminal);
    }
    if !matches!(&state.identified_playback,
        Some(IdentifiedPlaybackBinding::Ordinary(active)) if active == binding)
        || !matches!(state.playback_context, PlaybackContext::Ordinary)
        || state.companion_start_unconfirmed
        || state.pending_identified_playback.is_some()
        || state.pending_channel_ticket.is_some()
        || state.ordinary_recovery_pending
        || state.untitled.is_some()
    {
        return None;
    }
    if let Some(video) = state.video_opt.as_mut() {
        video.synchronize_snapshot();
    }
    let snapshot = state.playback_snapshot().cloned()?;
    let terminal = if snapshot.state == PlaybackState::Ended
        && snapshot.end_reason == Some(EndReason::Eof)
    {
        OrdinaryViewingTerminal::Eof
    } else {
        OrdinaryViewingTerminal::Stop
    };
    let _ = capture_ordinary_snapshot(state, &snapshot, terminal);
    state.ordinary_observations.get(&delivery)?.terminal_drain()
}

fn ordinary_current_task<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
    terminal: OrdinaryViewingTerminal,
) -> Task<P::AppMessage> {
    if let Some(video) = state.video_opt.as_mut() {
        video.synchronize_snapshot();
    }
    let snapshot = state.playback_snapshot().cloned();
    snapshot.map_or_else(Task::none, |snapshot| {
        ordinary_snapshot_task::<P>(state, &snapshot, terminal)
    })
}

fn request_ordinary_recovery<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
) -> Task<P::AppMessage> {
    if state.ordinary_recovery_pending {
        return Task::none();
    }
    let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
        state.identified_playback.clone()
    else {
        return Task::none();
    };
    let progress =
        ordinary_current_task::<P>(state, OrdinaryViewingTerminal::Heartbeat);
    // Recovery restarts from the restart hint, and closing zeroes the last
    // valid position. Keep the last observed position so the recovered
    // session resumes where playback was, not at its original start.
    let observed = state
        .playback_snapshot()
        .filter(|snapshot| {
            snapshot.generation == state.playback_generation
                && snapshot.last_position_sequence.is_some()
                && state.ordinary_seek_confirmed(snapshot)
                && !matches!(
                    snapshot.state,
                    PlaybackState::Loading
                        | PlaybackState::Seeking
                        | PlaybackState::Idle
                )
        })
        .map(|snapshot| snapshot.position.as_secs_f32())
        .or_else(|| {
            state
                .ordinary_observations
                .get(&binding.delivery_id)?
                .last_sample()
                .map(|s| s.position_ms as f32 / 1000.0)
        })
        .filter(|position| *position > 0.0);
    if let Some(position) = observed {
        state.pending_resume_position = Some(position);
    }
    state.preserve_track_intent();
    state.ordinary_recovery_pending = true;
    state.begin_playback_attempt();
    close_video(state);
    state.current_source = None;
    state.current_url = None;
    state.is_loading_video = false;
    state.is_resolving_stream_url = false;
    sequence_tasks([progress, P::ordinary_viewing_recovery(binding)])
}

fn clear_stopped_selection(state: &mut PlayerDomainState) {
    state.pending_track_intent = None;
    state.untitled = None;
    // Keep the already-enqueued normal observation reporters and immutable
    // request bytes. A stopped native selection must not block creation of the
    // empty successor runtime while those independent writes are in flight.
    state.current_media = None;
    state.current_media_id = None;
    state.identified_playback = None;
    state.pending_identified_playback = None;
    state.pending_channel_ticket = None;
    state.playback_context = PlaybackContext::default();
}

fn reported_progress_task<P: PlaybackUpdatePort + 'static>(
    media_id: MediaID,
    position: f64,
    duration: f64,
    state: &mut PlayerDomainState,
) -> Task<P::AppMessage> {
    match state.identified_playback {
        Some(IdentifiedPlaybackBinding::Ordinary(_)) => {
            ordinary_current_task::<P>(
                state,
                OrdinaryViewingTerminal::Heartbeat,
            )
        }
        Some(IdentifiedPlaybackBinding::PersonalChannel(_)) => Task::none(),
        None => {
            Task::done(P::send_progress_update(media_id, position, duration))
        }
    }
}

/// Requested resume/seek offsets are UI hints, not evidence that playback
/// reached them. Only an engine position observation may checkpoint an exit.
fn observed_ordinary_exit_progress(
    state: &mut PlayerDomainState,
) -> Option<(MediaID, f64, f64)> {
    let media_id = state.current_media_id?;
    if let Some(video) = state.video_opt.as_mut() {
        video.synchronize_snapshot();
    }
    let snapshot = state.playback_snapshot()?;
    if (snapshot.generation != state.playback_generation
        && !state
            .video_opt
            .as_ref()
            .is_some_and(|v| v.parked_parent(snapshot)))
        || snapshot.last_position_sequence.is_none()
    {
        return None;
    }
    Some((
        media_id,
        snapshot.position.as_secs_f64(),
        snapshot
            .duration
            .map(|duration| duration.as_secs_f64())
            .filter(|duration| *duration > 0.0)
            .unwrap_or(state.last_valid_duration),
    ))
}

/// Invalidate all queued work and release the player immediately. Reset and
/// return still follow the optional checkpoint in their established order,
/// including cancellation before a media ID/source has been resolved.
fn begin_ordinary_exit<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
) -> Task<P::AppMessage> {
    let identified =
        ordinary_current_task::<P>(state, OrdinaryViewingTerminal::Stop);
    let progress = if state.identified_playback.is_none() {
        observed_ordinary_exit_progress(state)
    } else {
        None
    };
    state.begin_playback_attempt();
    // Stop returns a sequence. A final observation can be processed
    // after the decoder closes but before ResetAttempt is delivered.
    // That reset also advances the attempt used to authorize the next
    // item, so a queue must wait until the reset has actually landed.
    state.awaiting_exit_reset = true;
    state.current_source = None;
    state.current_url = None;
    state.is_resolving_stream_url = false;
    state.is_loading_video = false;
    close_video(state);
    clear_stopped_selection(state);
    Task::batch([
        identified,
        progress.map_or_else(Task::none, |(media_id, position, duration)| {
            reported_progress_task::<P>(media_id, position, duration, state)
        }),
    ])
}

fn finish_terminated_playback<P>(
    state: &mut PlayerDomainState,
    snapshot: &crate::contract::PlaybackSnapshot,
) -> Task<P::AppMessage>
where
    P: PlaybackUpdatePort + 'static,
{
    let progress = if state.identified_playback.is_some() {
        ordinary_snapshot_task::<P>(
            state,
            snapshot,
            OrdinaryViewingTerminal::Stop,
        )
    } else {
        final_snapshot_progress(state, snapshot).map_or_else(
            Task::none,
            |(media_id, position, duration)| {
                reported_progress_task::<P>(media_id, position, duration, state)
            },
        )
    };

    // A native-window close is a user exit, not EOF. In particular, do not
    // auto-advance an episode after mpv's top-level window is closed.
    sequence_tasks([
        progress,
        Task::done(P::playback_message(PlayerMessage::ResetAttempt(
            state.playback_attempt,
        ))),
        Task::done(P::navigate_back_after_stop(state.playback_attempt)),
    ])
}

/// Drain pending events before reading progress.
fn current_playback_progress(state: &mut PlayerDomainState) -> (f64, f64) {
    if let Some(video) = state.video_opt.as_mut() {
        video.synchronize_snapshot();
    }

    let Some(snapshot) = state.playback_snapshot() else {
        return (state.last_valid_position, state.last_valid_duration);
    };
    let observed_position = snapshot.position.as_secs_f64();
    let position =
        if observed_position > 0.0 || state.last_valid_position <= 0.0 {
            observed_position
        } else {
            state.last_valid_position
        };
    let duration = snapshot
        .duration
        .map(|duration| duration.as_secs_f64())
        .filter(|duration| *duration > 0.0)
        .unwrap_or(state.last_valid_duration);
    (position, duration)
}

/// Chain message-producing tasks in semantic order. Iced's `Task::batch`
/// intentionally runs streams in parallel, which is unsafe for final progress
/// followed by reset/navigation or replacement playback.
fn sequence_tasks<Message>(
    tasks: impl IntoIterator<Item = Task<Message>>,
) -> Task<Message>
where
    Message: Send + 'static,
{
    tasks
        .into_iter()
        .fold(Task::none(), |sequence, task| sequence.chain(task))
}

/// Freeze outgoing channel playback before awaiting any server control receipt.
/// Capture a confirmed observation first; this invalidates pending load/EOF work
/// while preserving the current immutable context and observed cursor.
pub fn suspend_channel_control(state: &mut PlayerDomainState) -> bool {
    if !matches!(state.playback_context, PlaybackContext::Channel(_)) {
        return false;
    }
    // Repeated Back/Exit must not invalidate the fence of the original control
    // that is already resolving. A later receipt still belongs to that attempt.
    if state.channel_suspended {
        return true;
    }
    if let Some(video) = state.video_opt.as_mut() {
        video.set_paused(true);
    }
    state.begin_playback_attempt();
    state.channel_suspended = true;
    true
}

/// Latest real, completed engine observation, suitable for the controller's
/// outgoing pause/switch/exit checkpoint. Requested/UI seek offsets never enter
/// this value. The controller still checks its active ticket and request epoch.
pub fn confirmed_channel_observation(
    state: &PlayerDomainState,
) -> Option<ChannelObservation> {
    confirmed_channel_snapshot(state, state.playback_snapshot()?)
}

fn confirmed_channel_snapshot(
    state: &PlayerDomainState,
    snapshot: &PlaybackSnapshot,
) -> Option<ChannelObservation> {
    let PlaybackContext::Channel(ticket) = &state.playback_context else {
        return None;
    };
    if state.channel_suspended
        || snapshot.generation != state.playback_generation
        || !matches!(
            snapshot.state,
            PlaybackState::Playing | PlaybackState::Paused
        )
    {
        return None;
    }
    let position_sequence = snapshot.last_position_sequence?;
    // The native decoder can publish zero while prerolling a nonzero
    // resume. That transient sample must not reset the saved place or
    // consume the first checkpoint. A completed user seek to zero is real.
    if ticket.resume_position_ms > 0
        && snapshot.position.as_millis() == 0
        && state.channel_seek_after.is_none()
        && state
            .last_channel_observation
            .is_none_or(|(generation, _)| generation != snapshot.generation)
    {
        return None;
    }
    if let Some(after) = state.channel_seek_after {
        if !snapshot.capabilities.correlated_seek {
            return None;
        }
        let completed = snapshot.last_seek_completion_sequence?;
        if completed <= after || position_sequence < completed {
            return None;
        }
    }
    Some(ChannelObservation {
        ticket: ticket.clone(),
        local_engine_generation: snapshot.generation.get(),
        event_sequence: position_sequence.get(),
        kind: ChannelObservationKind::ConfirmedPosition,
        position_ms: snapshot.position.as_millis().min(u64::MAX as u128) as u64,
        duration_ms: snapshot
            .duration
            .map(|v| v.as_millis().min(u64::MAX as u128) as u64),
    })
}

fn channel_snapshot_task<P: PlaybackUpdatePort + 'static>(
    state: &mut PlayerDomainState,
    snapshot: &PlaybackSnapshot,
    kind: ChannelObservationKind,
) -> Task<P::AppMessage> {
    if state.channel_suspended || state.companion_start_unconfirmed {
        return Task::none();
    }
    if state.channel_seek_after.is_some()
        && !snapshot.capabilities.correlated_seek
        && let PlaybackContext::Channel(ticket) = &state.playback_context
    {
        let ticket = ticket.clone();
        suspend_channel_control(state);
        return bound_channel_command_task::<P>(state, ChannelCommand::NeedsAttention {
            ticket,
            reason: "Playback changed to a backend that cannot confirm channel seeks. Playback is paused; retry, skip, or exit the channel.".into(),
        });
    }
    let observation = if kind == ChannelObservationKind::ConfirmedPosition {
        let Some(observation) = confirmed_channel_snapshot(state, snapshot)
        else {
            return Task::none();
        };
        if state.last_channel_observation
            == Some((snapshot.generation, observation.event_sequence))
        {
            return Task::none();
        }
        let seek_completed = state.channel_seek_after.is_some();
        let paused = snapshot.state == PlaybackState::Paused;
        let pause_changed = paused && !state.last_channel_paused;
        state.last_channel_paused = paused;
        if !seek_completed
            && !pause_changed
            && state
                .last_channel_checkpoint
                .is_some_and(|last| last.elapsed() < Duration::from_secs(10))
        {
            return Task::none();
        }
        state.channel_seek_after = None;
        state.last_channel_checkpoint = Some(std::time::Instant::now());
        observation
    } else {
        let PlaybackContext::Channel(ticket) = state.playback_context.clone()
        else {
            return Task::none();
        };
        if snapshot.generation != state.playback_generation {
            return Task::none();
        }
        ChannelObservation {
            ticket,
            local_engine_generation: snapshot.generation.get(),
            event_sequence: snapshot.last_sequence.map_or(0, |v| v.get()),
            kind,
            position_ms: snapshot.position.as_millis().min(u64::MAX as u128)
                as u64,
            duration_ms: snapshot
                .duration
                .map(|v| v.as_millis().min(u64::MAX as u128) as u64),
        }
    };
    state.last_channel_observation =
        Some((snapshot.generation, observation.event_sequence));
    bound_channel_command_task::<P>(
        state,
        ChannelCommand::Observation(observation),
    )
}

fn progress_checkpoint_task<P>(
    state: &mut PlayerDomainState,
) -> Task<P::AppMessage>
where
    P: PlaybackUpdatePort + 'static,
{
    if matches!(
        state.identified_playback,
        Some(IdentifiedPlaybackBinding::Ordinary(_))
    ) {
        return ordinary_current_task::<P>(
            state,
            OrdinaryViewingTerminal::Heartbeat,
        );
    }
    if matches!(state.playback_context, PlaybackContext::Channel(_)) {
        let snapshot = state.video_opt.as_ref().map(|v| v.snapshot().clone());
        return snapshot.map_or_else(Task::none, |snapshot| {
            channel_snapshot_task::<P>(
                state,
                &snapshot,
                ChannelObservationKind::ConfirmedPosition,
            )
        });
    }
    let progress = current_playback_progress(state);
    state.current_media_id.map_or_else(Task::none, |media_id| {
        reported_progress_task::<P>(media_id, progress.0, progress.1, state)
    })
}

fn final_snapshot_progress(
    state: &PlayerDomainState,
    snapshot: &crate::contract::PlaybackSnapshot,
) -> Option<(MediaID, f64, f64)> {
    let snapshot_position = snapshot.position.as_secs_f64();
    let position =
        if snapshot_position > 0.0 || state.last_valid_position <= 0.0 {
            snapshot_position
        } else {
            state.last_valid_position
        };
    Some((
        state.current_media_id?,
        position,
        snapshot
            .duration
            .map(|duration| duration.as_secs_f64())
            .filter(|duration| *duration > 0.0)
            .unwrap_or(state.last_valid_duration),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{BackendRequest, PlaybackTarget};
    use ferrex_core::player_prelude::{MediaFile, MovieID};
    use ferrex_player_api::testing::TestApiService;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, PartialEq)]
    enum RecordedMessage {
        Playback(String),
        Progress(MediaID, f64, f64),
        Back,
        Home,
        Play(MediaID),
        Channel(ChannelCommand),
        Personal(PersonalChannelCommand),
        Ordinary(OrdinaryViewingObservationRequest),
        Recovery(crate::channel_mode::OrdinaryViewingBinding),
    }

    static RECORDS: Mutex<Vec<RecordedMessage>> = Mutex::new(Vec::new());
    static RECORDING_TEST: Mutex<()> = Mutex::new(());

    struct RecordingPort;

    impl PlaybackUpdatePort for RecordingPort {
        type AppMessage = RecordedMessage;
        fn supports_channels() -> bool {
            true
        }
        fn channel_command(command: ChannelCommand) -> Task<Self::AppMessage> {
            let message = RecordedMessage::Channel(command);
            RECORDS.lock().unwrap().push(message.clone());
            Task::done(message)
        }

        fn supports_companion_eof_broker() -> bool {
            true
        }
        fn supports_identified_playback() -> bool {
            true
        }
        fn personal_channel_command(
            command: PersonalChannelCommand,
        ) -> Task<Self::AppMessage> {
            let message = RecordedMessage::Personal(command);
            RECORDS.lock().unwrap().push(message.clone());
            Task::done(message)
        }
        fn ordinary_viewing_observation(
            request: OrdinaryViewingObservationRequest,
        ) -> Task<Self::AppMessage> {
            let message = RecordedMessage::Ordinary(request);
            RECORDS.lock().unwrap().push(message.clone());
            Task::done(message)
        }
        fn ordinary_viewing_recovery(
            binding: crate::channel_mode::OrdinaryViewingBinding,
        ) -> Task<Self::AppMessage> {
            let message = RecordedMessage::Recovery(binding);
            RECORDS.lock().unwrap().push(message.clone());
            Task::done(message)
        }
        fn playback_message(message: PlayerMessage) -> Self::AppMessage {
            let message = RecordedMessage::Playback(format!("{message:?}"));
            RECORDS.lock().unwrap().push(message.clone());
            message
        }

        fn send_progress_update(
            media_id: MediaID,
            position: f64,
            duration: f64,
        ) -> Self::AppMessage {
            let message =
                RecordedMessage::Progress(media_id, position, duration);
            RECORDS.lock().unwrap().push(message.clone());
            message
        }

        fn navigate_back() -> Self::AppMessage {
            RECORDS.lock().unwrap().push(RecordedMessage::Back);
            RecordedMessage::Back
        }

        fn navigate_home() -> Self::AppMessage {
            RECORDS.lock().unwrap().push(RecordedMessage::Home);
            RecordedMessage::Home
        }

        fn play_media_with_id(media_id: MediaID) -> Self::AppMessage {
            let message = RecordedMessage::Play(media_id);
            RECORDS.lock().unwrap().push(message.clone());
            message
        }
    }

    #[derive(Default)]
    struct TestUi {
        player: bool,
        error: Option<String>,
    }

    impl PlaybackUiShell for TestUi {
        fn is_player_view(&self) -> bool {
            self.player
        }

        fn set_player_view(&mut self) {
            self.player = true;
        }

        fn set_loading_video_view(&mut self, _url: String) {
            self.player = false;
        }

        fn set_video_error(&mut self, message: String) {
            self.error = Some(message);
        }

        fn clear_error(&mut self) {
            self.error = None;
        }
    }

    struct NoopWatchProgress;

    impl PlaybackWatchProgressPort for NoopWatchProgress {
        fn take_pending_resume_position(&mut self) -> Option<f32> {
            None
        }
    }

    struct NoopEpisodes;

    impl PlaybackEpisodeNavigator for NoopEpisodes {
        fn next_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::End
        }

        fn previous_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::End
        }
    }

    struct TestEpisodes {
        next: EpisodeID,
        previous: EpisodeID,
    }

    impl PlaybackEpisodeNavigator for TestEpisodes {
        fn next_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::Episode(self.next)
        }

        fn previous_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::Episode(self.previous)
        }
    }

    fn record_terminal_update(message: PlayerMessage) -> Vec<RecordedMessage> {
        let media_id = MediaID::Movie(MovieID::new_uuid());
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.position = Duration::from_millis(42_500);
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.last_position_sequence =
            Some(crate::contract::EventSequence::new(1));
        let mut playback = PlayerDomainState {
            current_media_id: Some(media_id),
            playback_generation: snapshot.generation,
            last_valid_position: 42.5,
            last_valid_duration: 100.0,
            test_snapshot: Some(snapshot),
            ..PlayerDomainState::default()
        };
        let mut ui = TestUi {
            player: true,
            ..TestUi::default()
        };
        record_update(&mut playback, &mut ui, message)
    }

    fn record_update(
        playback: &mut PlayerDomainState,
        ui: &mut TestUi,
        message: PlayerMessage,
    ) -> Vec<RecordedMessage> {
        RECORDS.lock().unwrap().clear();
        let mut watch_progress = NoopWatchProgress;
        let episodes = NoopEpisodes;
        let api_service: Arc<dyn ApiService> =
            Arc::new(TestApiService::new("https://ferrex.example"));
        let mut context = PlaybackUpdateContext {
            playback,
            watch_progress: &mut watch_progress,
            ui,
            episodes: &episodes,
            api_service,
            server_url: "https://ferrex.example",
        };

        drop(update_player::<RecordingPort>(&mut context, message));
        std::mem::take(&mut *RECORDS.lock().unwrap())
    }

    #[test]
    fn resting_pointer_stays_hidden_until_motion_or_reentry() {
        let _guard = RECORDING_TEST.lock().unwrap();
        let mut playback = PlayerDomainState::default();
        let mut ui = TestUi::default();
        let at = iced_core::Point::new(1.0, 180.0);
        record_update(&mut playback, &mut ui, PlayerMessage::MouseMoved(at));
        playback.controls_time = Instant::now() - Duration::from_secs(4);
        record_update(
            &mut playback,
            &mut ui,
            PlayerMessage::CheckControlsVisibility,
        );
        assert!(!playback.controls);
        for dx in [0.0, 1.0, 2.0, 1.0] {
            record_update(
                &mut playback,
                &mut ui,
                PlayerMessage::MouseMoved(iced_core::Point::new(
                    at.x + dx,
                    at.y,
                )),
            );
            assert!(!playback.controls);
        }
        let moved = iced_core::Point::new(at.x, at.y + 40.0);
        record_update(&mut playback, &mut ui, PlayerMessage::MouseMoved(moved));
        assert!(playback.controls);

        // Back in TV mode dismisses immediately. A repeat at the same point
        // is still noise, but leaving and crossing back at that point isn't.
        record_update(&mut playback, &mut ui, PlayerMessage::HideControls);
        record_update(&mut playback, &mut ui, PlayerMessage::MouseMoved(moved));
        assert!(!playback.controls);
        record_update(&mut playback, &mut ui, PlayerMessage::PointerLeft);
        assert!(!playback.controls);
        record_update(&mut playback, &mut ui, PlayerMessage::MouseMoved(moved));
        assert!(playback.controls);
    }

    #[test]
    fn open_player_menu_survives_idle_and_switches_without_stacking() {
        let _guard = RECORDING_TEST.lock().unwrap();
        let mut playback = PlayerDomainState::default();
        let mut ui = TestUi {
            player: true,
            ..Default::default()
        };
        for open in [
            PlayerMessage::ToggleQualityScale,
            PlayerMessage::ToggleFilmDetails,
            PlayerMessage::ToggleSettings,
            PlayerMessage::ToggleSubtitleMenu,
        ] {
            record_update(&mut playback, &mut ui, open);
            playback.controls_time = Instant::now() - Duration::from_secs(10);
            record_update(
                &mut playback,
                &mut ui,
                PlayerMessage::CheckControlsVisibility,
            );
            assert!(
                playback.controls,
                "idle timer must not hide an open menu's controls"
            );
            assert_eq!(
                [
                    playback.show_settings,
                    playback.show_quality_scale,
                    playback.show_film_details,
                    playback.show_subtitle_menu
                ]
                .into_iter()
                .filter(|open| *open)
                .count(),
                1
            );
        }
        record_update(
            &mut playback,
            &mut ui,
            PlayerMessage::ToggleSubtitleMenu,
        );
        playback.controls_time = Instant::now() - Duration::from_secs(10);
        record_update(
            &mut playback,
            &mut ui,
            PlayerMessage::CheckControlsVisibility,
        );
        assert!(!playback.controls, "closing the menu restores idle hiding");
    }

    #[test]
    fn selected_channel_terminal_before_started_ack_defers_original_eof_without_normal_report_or_fallback()
     {
        let _guard = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let mut state = PlayerDomainState {
            companion_start_unconfirmed: true,
            ..Default::default()
        };
        let mut ui = TestUi::default();
        let mut eof = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            Default::default(),
        );
        eof.state = PlaybackState::Ended;
        eof.end_reason = Some(EndReason::Eof);
        eof.last_sequence = Some(crate::contract::EventSequence::new(9));
        drop(handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &eof,
        ));
        assert!(
            state.terminal_generation_handled.is_none()
                && state.pending_eof.is_none()
        );
        assert!(RECORDS.lock().unwrap().is_empty());
        state.companion_start_unconfirmed = false;
        drop(handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &eof,
        ));
        assert_eq!(
            state.pending_eof.as_ref().map(|(_, snapshot)| snapshot),
            Some(&eof)
        );
        assert_eq!(state.terminal_generation_handled, Some(eof.generation));
        assert!(matches!(
            RECORDS.lock().unwrap().as_slice(),
            [RecordedMessage::Playback(_)]
        ));
    }

    #[test]
    fn ordinary_cancel_preserves_unobserved_resume_and_still_returns() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for message in [
            PlayerMessage::Stop,
            PlayerMessage::NavigateBack,
            PlayerMessage::NavigateHome,
        ] {
            for media_id in
                [None, Some(MediaID::Episode(EpisodeID::new_uuid()))]
            {
                let mut snapshot = PlaybackSnapshot::new(
                    crate::contract::SessionGeneration::INITIAL,
                    PlaybackTarget::MPV_NATIVE_WINDOW,
                    crate::contract::PlaybackCapabilities::default(),
                );
                snapshot.position = Duration::from_secs(522);
                let mut playback = PlayerDomainState {
                    current_media_id: media_id,
                    playback_generation: snapshot.generation,
                    pending_source_attempt: Some(0),
                    last_valid_position: 522.0,
                    last_valid_duration: 1_440.0,
                    test_snapshot: Some(snapshot),
                    ..PlayerDomainState::default()
                };
                let mut ui = TestUi::default();
                let records =
                    record_update(&mut playback, &mut ui, message.clone());
                assert!(
                    !records
                        .iter()
                        .any(|r| matches!(r, RecordedMessage::Progress(..)))
                );
                assert!(records.contains(&RecordedMessage::Playback(
                    "ResetAfterStop".into()
                )));
                assert!(records.contains(&if matches!(
                    message,
                    PlayerMessage::NavigateHome
                ) {
                    RecordedMessage::Home
                } else {
                    RecordedMessage::Back
                }));
                assert_eq!(playback.playback_attempt, 1);
                assert!(playback.pending_source_attempt.is_none());
                assert!(playback.playback_snapshot().is_none());
            }
        }
    }

    #[test]
    fn ordinary_exit_uses_observed_zero_or_position_not_requested_hint() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for position in [0.0, 12.5] {
            let media_id = MediaID::Episode(EpisodeID::new_uuid());
            let mut snapshot = PlaybackSnapshot::new(
                crate::contract::SessionGeneration::INITIAL,
                PlaybackTarget::MPV_NATIVE_WINDOW,
                crate::contract::PlaybackCapabilities::default(),
            );
            snapshot.position = Duration::from_secs_f64(position);
            snapshot.duration = Some(Duration::from_secs(1_440));
            snapshot.last_position_sequence =
                Some(crate::contract::EventSequence::new(2));
            let mut playback = PlayerDomainState {
                current_media_id: Some(media_id),
                playback_generation: snapshot.generation,
                last_valid_position: 522.0,
                dragging: true,
                test_snapshot: Some(snapshot),
                ..PlayerDomainState::default()
            };
            let records = record_update(
                &mut playback,
                &mut TestUi::default(),
                PlayerMessage::Stop,
            );
            assert_eq!(
                records.first(),
                Some(&RecordedMessage::Progress(media_id, position, 1_440.0))
            );
        }
    }

    #[test]
    fn ordinary_route_change_checkpoints_observation_without_return_navigation()
    {
        let _serial = RECORDING_TEST.lock().unwrap();
        for observed in [None, Some(0.0), Some(12.5)] {
            let media_id = MediaID::Episode(EpisodeID::new_uuid());
            let mut snapshot = PlaybackSnapshot::new(
                crate::contract::SessionGeneration::INITIAL,
                PlaybackTarget::MPV_NATIVE_WINDOW,
                crate::contract::PlaybackCapabilities::default(),
            );
            snapshot.position =
                Duration::from_secs_f64(observed.unwrap_or(522.0));
            snapshot.duration = Some(Duration::from_secs(1_440));
            snapshot.last_position_sequence =
                observed.map(|_| crate::contract::EventSequence::new(2));
            let mut playback = PlayerDomainState {
                current_media_id: Some(media_id),
                playback_generation: snapshot.generation,
                last_valid_position: 522.0,
                pending_resume_position: Some(522.0),
                test_snapshot: Some(snapshot),
                current_source: Some(PlaybackSource::new(
                    url::Url::parse("https://ferrex.example/video").unwrap(),
                )),
                ..PlayerDomainState::default()
            };
            let mut ui = TestUi::default();
            let records = record_update(
                &mut playback,
                &mut ui,
                PlayerMessage::StopForNavigation,
            );
            let mut expected = observed
                .map(|position| {
                    RecordedMessage::Progress(media_id, position, 1_440.0)
                })
                .into_iter()
                .collect::<Vec<_>>();
            expected.push(RecordedMessage::Playback("ResetAfterStop".into()));
            assert_eq!(records, expected);
            assert!(playback.current_source.is_none());
            assert!(playback.playback_snapshot().is_none());
            assert_eq!(playback.playback_attempt, 1);

            // A newly chosen route may immediately start another title. The
            // deferred cleanup from the abandoned player must not reset it.
            let abandoned_attempt = playback.playback_attempt;
            playback.begin_playback_attempt();
            let next_media = MediaID::Movie(MovieID::new_uuid());
            playback.current_media_id = Some(next_media);
            assert!(
                record_update(
                    &mut playback,
                    &mut ui,
                    PlayerMessage::ResetAttempt(abandoned_attempt),
                )
                .is_empty()
            );
            assert_eq!(playback.current_media_id, Some(next_media));
        }
    }

    #[test]
    fn cancellation_rejects_late_loads_before_and_after_deferred_reset() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let generation = crate::contract::SessionGeneration::INITIAL;
        let mut playback = PlayerDomainState {
            current_media_id: Some(MediaID::Episode(EpisodeID::new_uuid())),
            pending_source_attempt: Some(0),
            current_source: Some(PlaybackSource::new(
                url::Url::parse("https://ferrex.example/video").unwrap(),
            )),
            is_loading_video: true,
            ..PlayerDomainState::default()
        };
        let mut ui = TestUi::default();
        record_update(&mut playback, &mut ui, PlayerMessage::NavigateBack);
        let cancel_attempt = playback.playback_attempt;
        for reset in [false, true] {
            if reset {
                record_update(
                    &mut playback,
                    &mut ui,
                    PlayerMessage::ResetAttempt(cancel_attempt),
                );
            }
            for message in [
                PlayerMessage::StreamSourceResolved {
                    attempt: 0,
                    result: Err("late failure".into()),
                },
                PlayerMessage::VideoLoadCompleted {
                    attempt: 0,
                    generation,
                    success: true,
                },
                PlayerMessage::VideoLoaded(true),
                PlayerMessage::VideoLoaded(false),
            ] {
                assert!(
                    record_update(&mut playback, &mut ui, message).is_empty()
                );
                assert!(!ui.player);
                assert!(ui.error.is_none());
                assert!(playback.current_source.is_none());
                assert!(playback.video_opt.is_none());
            }
        }
    }

    #[test]
    fn stop_and_eof_persist_final_progress_before_exit() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for message in [PlayerMessage::Stop, PlayerMessage::EndOfStream] {
            let records = record_terminal_update(message);
            assert!(matches!(
                records.first(),
                Some(RecordedMessage::Progress(_, 42.5, 100.0))
            ));
            assert!(records.contains(&RecordedMessage::Playback(
                "ResetAfterStop".to_string()
            )));
            assert!(records.contains(&RecordedMessage::Back));
        }
    }

    #[test]
    fn back_and_home_navigation_checkpoint_then_exit_playback() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for (message, destination) in [
            (PlayerMessage::NavigateBack, RecordedMessage::Back),
            (PlayerMessage::NavigateHome, RecordedMessage::Home),
        ] {
            let records = record_terminal_update(message);
            assert!(matches!(
                records.first(),
                Some(RecordedMessage::Progress(_, 42.5, 100.0))
            ));
            assert!(records.contains(&RecordedMessage::Playback(
                "ResetAfterStop".to_string()
            )));
            assert!(records.contains(&destination));
        }
    }

    /// A trailer that plays after a film, on a device that others control.
    fn playing_trailer(ui: &mut TestUi) -> PlayerDomainState {
        let mut state = PlayerDomainState {
            current_media_id: Some(MediaID::Movie(MovieID::new_uuid())),
            pending_resume_position: Some(42.0),
            companion_eof_broker: true,
            ..Default::default()
        };
        let play = PlayerMessage::PlayTrailer {
            file: Uuid::from_u128(42),
            words: "Dune (2021) · Trailer".into(),
            length: Some(Duration::from_secs(151)),
        };
        assert!(record_update(&mut state, ui, play).is_empty());
        let snapshot = m1_snapshot(100_000, Some(151_000));
        state.playback_generation = snapshot.generation;
        state.test_snapshot = Some(snapshot);
        state
    }

    #[test]
    fn a_trailer_takes_nothing_over_from_the_film_before_it() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let state = playing_trailer(&mut TestUi::default());
        assert_eq!(state.display_title(), Some("Dune (2021) · Trailer"));
        assert_eq!(state.current_media_id, None);
        assert_eq!(state.pending_resume_position, None);
        assert_eq!(state.last_valid_duration, 151.0);
        assert!(!state.idle());
    }

    #[test]
    fn nobody_learns_how_far_a_trailer_was_watched() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for (leave, to) in [
            (PlayerMessage::Stop, RecordedMessage::Back),
            (PlayerMessage::NavigateBack, RecordedMessage::Back),
            (PlayerMessage::NavigateHome, RecordedMessage::Home),
        ] {
            let mut ui = TestUi::default();
            let mut state = playing_trailer(&mut ui);
            let mut records = record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat,
            );
            records.extend(record_update(&mut state, &mut ui, leave));
            assert_eq!(
                records,
                [RecordedMessage::Playback("ResetAfterStop".into()), to]
            );
        }
    }

    #[test]
    fn a_trailer_ends_by_itself_and_nothing_follows_it() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut ui = TestUi::default();
        let mut state = playing_trailer(&mut ui);
        let snapshot = state.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        let ended = PlayerMessage::PlaybackEnded {
            attempt: state.playback_attempt,
            generation: snapshot.generation,
            sequence: snapshot.last_sequence.unwrap().get(),
        };
        assert_eq!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat
            ),
            [RecordedMessage::Playback("EndOfStream".into())]
        );
        assert_eq!(
            record_update(&mut state, &mut ui, ended),
            [
                RecordedMessage::Playback("ResetAfterStop".into()),
                RecordedMessage::Back
            ]
        );
        assert_eq!(ui.error, None);
    }

    #[test]
    fn queued_start_waits_for_the_exact_exit_reset() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for message in [
            PlayerMessage::Stop,
            PlayerMessage::StopForNavigation,
            PlayerMessage::NavigateBack,
            PlayerMessage::NavigateHome,
        ] {
            let mut ui = TestUi::default();
            let mut state = playing_trailer(&mut ui);
            let previous = state.playback_attempt;
            record_update(&mut state, &mut ui, message);
            let closing = state.playback_attempt;
            assert_ne!(closing, previous);
            assert!(state.current_source.is_none());
            assert!(!state.idle());

            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ResetAttempt(previous),
            );
            assert!(!state.idle());
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ResetAttempt(closing),
            );
            assert!(state.idle());
            assert_eq!(state.last_finished_attempt, Some(closing));

            let next = state.begin_playback_attempt().unwrap();
            state.pending_source_attempt = Some(next);
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ResetAttempt(closing),
            );
            assert_eq!(state.pending_source_attempt, Some(next));
            assert!(!state.idle());
        }
    }

    #[test]
    fn reset_after_stop_emits_one_backend_neutral_host_restore() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let mut playback = PlayerDomainState {
            current_media_id: Some(MediaID::Movie(MovieID::new_uuid())),
            last_valid_position: 42.5,
            ..PlayerDomainState::default()
        };
        let mut watch_progress = NoopWatchProgress;
        let mut ui = TestUi::default();
        let episodes = NoopEpisodes;
        let api_service: Arc<dyn ApiService> =
            Arc::new(TestApiService::new("https://ferrex.example"));
        let mut context = PlaybackUpdateContext {
            playback: &mut playback,
            watch_progress: &mut watch_progress,
            ui: &mut ui,
            episodes: &episodes,
            api_service,
            server_url: "https://ferrex.example",
        };

        let result = update_player::<RecordingPort>(
            &mut context,
            PlayerMessage::ResetAfterStop,
        );

        assert!(playback.current_media_id.is_none());
        assert!(matches!(
            result.events.as_slice(),
            [PlaybackWindowEvent::PlaybackExited]
        ));
    }

    fn state_with_presenter_snapshot(
        generation: crate::contract::SessionGeneration,
        target: crate::contract::PlaybackTarget,
        presenter: crate::contract::PresenterState,
    ) -> PlayerDomainState {
        let mut snapshot = crate::contract::PlaybackSnapshot::new(
            generation,
            target,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.presenter = presenter;
        PlayerDomainState {
            test_snapshot: Some(snapshot),
            ..PlayerDomainState::default()
        }
    }

    fn run_fullscreen_update_with_snapshot(
        target: crate::contract::PlaybackTarget,
        snapshot_fullscreen: bool,
        window_fullscreen: bool,
        message: PlayerMessage,
    ) -> (PlayerDomainState, Vec<PlaybackWindowEvent>) {
        let mut snapshot = crate::contract::PlaybackSnapshot::new(
            crate::contract::SessionGeneration::new(17),
            target,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.fullscreen = snapshot_fullscreen;
        let mut playback = PlayerDomainState {
            test_snapshot: Some(snapshot),
            is_fullscreen: window_fullscreen,
            ..PlayerDomainState::default()
        };
        let mut watch_progress = NoopWatchProgress;
        let mut ui = TestUi::default();
        let episodes = NoopEpisodes;
        let api_service: Arc<dyn ApiService> =
            Arc::new(TestApiService::new("https://ferrex.example"));
        let result = {
            let mut context = PlaybackUpdateContext {
                playback: &mut playback,
                watch_progress: &mut watch_progress,
                ui: &mut ui,
                episodes: &episodes,
                api_service,
                server_url: "https://ferrex.example",
            };
            update_player::<RecordingPort>(&mut context, message)
        };
        drop(result.task);
        (playback, result.events)
    }

    #[test]
    fn vulkan_composited_fullscreen_uses_the_ferrex_window() {
        let (playback, events) = run_fullscreen_update_with_snapshot(
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            false,
            false,
            PlayerMessage::ToggleFullscreen,
        );
        assert!(playback.is_fullscreen);
        assert!(matches!(
            events.as_slice(),
            [PlaybackWindowEvent::SetWindowMode(Mode::Fullscreen)]
        ));

        let (playback, events) = run_fullscreen_update_with_snapshot(
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            true,
            true,
            PlayerMessage::DisableFullscreen,
        );
        assert!(!playback.is_fullscreen);
        assert!(matches!(
            events.as_slice(),
            [PlaybackWindowEvent::SetWindowMode(Mode::Windowed)]
        ));
    }

    #[test]
    fn native_mpv_fullscreen_does_not_emit_an_iced_window_event() {
        let (playback, events) = run_fullscreen_update_with_snapshot(
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            false,
            false,
            PlayerMessage::ToggleFullscreen,
        );
        assert!(!playback.is_fullscreen);
        assert!(events.is_empty());
    }

    #[test]
    fn native_presenter_handoff_events_are_once_per_outcome_and_generation() {
        let first_generation = crate::contract::SessionGeneration::new(7);
        let mut state = state_with_presenter_snapshot(
            first_generation,
            crate::contract::PlaybackTarget::MPV_INTEGRATED,
            crate::contract::PresenterState::Attached,
        );

        assert!(matches!(
            take_native_presenter_window_event(&mut state),
            Some(PlaybackWindowEvent::NativePresenterAttached)
        ));

        for presenter in [
            crate::contract::PresenterState::Hidden,
            crate::contract::PresenterState::Suspended,
            crate::contract::PresenterState::Attached,
        ] {
            state
                .test_snapshot
                .as_mut()
                .expect("presenter snapshot")
                .presenter = presenter;
            assert!(take_native_presenter_window_event(&mut state).is_none());
        }

        state
            .test_snapshot
            .as_mut()
            .expect("presenter snapshot")
            .presenter = crate::contract::PresenterState::Failed;
        assert!(matches!(
            take_native_presenter_window_event(&mut state),
            Some(PlaybackWindowEvent::NativePresenterUnavailable)
        ));
        assert!(take_native_presenter_window_event(&mut state).is_none());

        let next_generation = first_generation.next().expect("next generation");
        let snapshot =
            state.test_snapshot.as_mut().expect("presenter snapshot");
        snapshot.generation = next_generation;
        snapshot.presenter = crate::contract::PresenterState::Attached;
        assert!(matches!(
            take_native_presenter_window_event(&mut state),
            Some(PlaybackWindowEvent::NativePresenterAttached)
        ));
        state
            .test_snapshot
            .as_mut()
            .expect("presenter snapshot")
            .presenter = crate::contract::PresenterState::Failed;
        assert!(matches!(
            take_native_presenter_window_event(&mut state),
            Some(PlaybackWindowEvent::NativePresenterUnavailable)
        ));
    }

    #[test]
    fn presenter_failure_dismisses_the_overlay_before_releasing_the_session() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = state_with_presenter_snapshot(
            crate::contract::SessionGeneration::new(12),
            crate::contract::PlaybackTarget::MPV_INTEGRATED,
            crate::contract::PresenterState::Failed,
        );
        let snapshot = state.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Failed;
        snapshot.last_error = Some(crate::contract::PlaybackError::new(
            crate::contract::PlaybackErrorKind::Presenter,
            "attachment failed",
        ));
        let mut ui = TestUi::default();
        let result = finish_native_presenter_update::<RecordingPort>(
            &mut state, &mut ui,
        );
        assert!(matches!(
            result.events.as_slice(),
            [PlaybackWindowEvent::NativePresenterUnavailable]
        ));
        assert!(state.playback_snapshot().is_none());
        assert!(ui.error.unwrap().contains("attachment failed"));
    }

    #[test]
    fn composited_session_never_requests_a_controls_window() {
        let mut state = state_with_presenter_snapshot(
            crate::contract::SessionGeneration::new(11),
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            crate::contract::PresenterState::Attached,
        );
        assert!(take_native_presenter_window_event(&mut state).is_none());
    }

    #[test]
    fn queue_jump_rejects_stale_attempt_and_preserves_outgoing_progress() {
        let _serial = RECORDING_TEST.lock().unwrap();
        use ferrex_presentation::{
            play_intent::MediaKey,
            queue::{QueueFacts, QueueItem, QueueSource, queue_window},
        };
        let current = EpisodeID::new();
        let next = EpisodeID::new();
        let item = |id: EpisodeID| QueueItem {
            key: id.to_uuid().to_string(),
            media_id: Some(MediaKey(id.to_uuid())),
            title: "Episode".into(),
            subtitle: "S01 E02".into(),
            poster: None,
            duration_ms: Some(100_000),
            position_ms: 0,
            played: false,
            needs_attention: false,
            available: true,
        };
        let items = vec![item(current), item(next)];
        let facts = QueueFacts {
            source: QueueSource::Series,
            title: "Series".into(),
            current_key: Some(items[0].key.clone()),
            total_entries: 2,
            previous: None,
            next: Some(items[1].clone()),
            channel_can_next: false,
            up_next: None,
            channel_next_turn: false,
        };
        let mut playback = PlayerDomainState {
            current_media_id: Some(MediaID::Episode(current)),
            playback_attempt: 7,
            queue: Some(queue_window(facts, 0, &items)),
            queue_items: items,
            last_valid_position: 42.5,
            last_valid_duration: 100.0,
            ..PlayerDomainState::default()
        };
        let mut ui = TestUi {
            player: true,
            ..TestUi::default()
        };
        let stale = record_update(
            &mut playback,
            &mut ui,
            PlayerMessage::QueueJump(next.to_uuid().to_string(), 6),
        );
        assert!(stale.is_empty());
        let actual = record_update(
            &mut playback,
            &mut ui,
            PlayerMessage::QueueJump(next.to_uuid().to_string(), 7),
        );
        assert!(actual.contains(&RecordedMessage::Progress(
            MediaID::Episode(current),
            42.5,
            100.0
        )));
        assert!(
            actual.contains(&RecordedMessage::Play(MediaID::Episode(next),))
        );
    }

    #[test]
    fn backend_error_progress_uses_last_owned_snapshot_values() {
        let media_id = MediaID::Movie(MovieID::new_uuid());
        let state = PlayerDomainState {
            current_media_id: Some(media_id),
            last_valid_position: 8.0,
            last_valid_duration: 90.0,
            ..PlayerDomainState::default()
        };
        let mut snapshot = crate::contract::PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.position = Duration::from_millis(12_500);
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.state = crate::contract::PlaybackState::Failed;

        assert_eq!(
            final_snapshot_progress(&state, &snapshot),
            Some((media_id, 12.5, 100.0))
        );

        snapshot.position = Duration::ZERO;
        snapshot.duration = None;
        assert_eq!(
            final_snapshot_progress(&state, &snapshot),
            Some((media_id, 8.0, 90.0))
        );
    }

    #[test]
    fn native_window_close_persists_progress_and_does_not_advance_episode() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let media_id = MediaID::Episode(EpisodeID::new());
        let mut state = PlayerDomainState {
            current_media_id: Some(media_id),
            ..PlayerDomainState::default()
        };

        for reason in [
            crate::contract::EndReason::Closed,
            crate::contract::EndReason::BackendTerminated,
        ] {
            RECORDS.lock().unwrap().clear();
            let mut snapshot = crate::contract::PlaybackSnapshot::new(
                crate::contract::SessionGeneration::INITIAL,
                crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
                crate::contract::PlaybackCapabilities::default(),
            );
            snapshot.position = Duration::from_millis(42_500);
            snapshot.duration = Some(Duration::from_secs(100));
            snapshot.state = crate::contract::PlaybackState::Ended;
            snapshot.end_reason = Some(reason);

            drop(finish_terminated_playback::<RecordingPort>(
                &mut state, &snapshot,
            ));
            let records = std::mem::take(&mut *RECORDS.lock().unwrap());

            assert!(
                records.contains(&RecordedMessage::Progress(
                    media_id, 42.5, 100.0,
                ))
            );
            assert!(records.contains(&RecordedMessage::Playback(
                "ResetAfterStop".to_string()
            )));
            assert!(records.contains(&RecordedMessage::Back));
            assert!(
                !records
                    .iter()
                    .any(|record| matches!(record, RecordedMessage::Play(..)))
            );
        }
    }

    #[test]
    fn episode_transitions_persist_progress_before_starting_the_selected_episode()
     {
        let _serial = RECORDING_TEST.lock().unwrap();
        let current = EpisodeID::new();
        let next = EpisodeID::new();
        let previous = EpisodeID::new();
        let episodes = TestEpisodes { next, previous };

        for (message, expected_episode) in [
            (PlayerMessage::NextEpisode, next),
            (PlayerMessage::PreviousEpisode, previous),
            (PlayerMessage::EndOfStream, next),
        ] {
            RECORDS.lock().unwrap().clear();
            let mut playback = PlayerDomainState {
                current_media_id: Some(MediaID::Episode(current)),
                last_valid_position: 80.0,
                last_valid_duration: 100.0,
                ..PlayerDomainState::default()
            };
            let mut watch_progress = NoopWatchProgress;
            let mut ui = TestUi {
                player: true,
                ..TestUi::default()
            };
            let api_service: Arc<dyn ApiService> =
                Arc::new(TestApiService::new("https://ferrex.example"));
            let mut context = PlaybackUpdateContext {
                playback: &mut playback,
                watch_progress: &mut watch_progress,
                ui: &mut ui,
                episodes: &episodes,
                api_service,
                server_url: "https://ferrex.example",
            };

            drop(update_player::<RecordingPort>(&mut context, message));
            let records = std::mem::take(&mut *RECORDS.lock().unwrap());

            assert!(records.contains(&RecordedMessage::Progress(
                MediaID::Episode(current),
                80.0,
                100.0,
            )));
            assert!(records.contains(&RecordedMessage::Play(
                MediaID::Episode(expected_episode),
            )));
        }
    }

    #[cfg(feature = "mpv")]
    #[test]
    #[ignore = "requires generated fixtures, linked libmpv, and a working desktop VO"]
    fn linked_native_window_eof_reloads_next_episode_with_same_backend() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();

        let fixture = std::env::var_os("FERREX_MPV_SMOKE_MEDIA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                    "../../target/native-playback-fixtures/h264-sdr-8bit.mkv",
                )
            });
        let fixture = std::fs::canonicalize(fixture).expect(
            "native playback fixture is missing; run native_playback_fixtures.py generate",
        );
        let fixture_uri = url::Url::from_file_path(&fixture)
            .expect("fixture path should convert to a file URL");

        let current = EpisodeID::new();
        let next = EpisodeID::new();
        let episodes = TestEpisodes {
            next,
            previous: EpisodeID::new(),
        };
        let mut playback = PlayerDomainState {
            current_media_id: Some(MediaID::Episode(current)),
            backend_request: BackendRequest::Exact(
                crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            ),
            ..PlayerDomainState::default()
        };
        let mut watch_progress = NoopWatchProgress;
        let mut ui = TestUi {
            player: true,
            ..TestUi::default()
        };
        let api_service: Arc<dyn ApiService> =
            Arc::new(TestApiService::new("https://ferrex.example"));
        let mut context = PlaybackUpdateContext {
            playback: &mut playback,
            watch_progress: &mut watch_progress,
            ui: &mut ui,
            episodes: &episodes,
            api_service,
            server_url: "https://ferrex.example",
        };

        drop(update_player::<RecordingPort>(
            &mut context,
            PlayerMessage::SetStreamSource(
                PlaybackSource::new(fixture_uri.clone())
                    .with_title("Synthetic episode one"),
            ),
        ));
        let first_generation = context
            .playback
            .playback_snapshot()
            .expect("first episode session")
            .generation;
        assert_eq!(
            context
                .playback
                .playback_snapshot()
                .map(|snapshot| snapshot.target),
            Some(crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW)
        );

        let eof_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            drop(update_player::<RecordingPort>(
                &mut context,
                PlayerMessage::PlaybackEventsReady,
            ));
            if RECORDS
                .lock()
                .unwrap()
                .contains(&RecordedMessage::Playback("EndOfStream".to_string()))
            {
                break;
            }
            let snapshot = context
                .playback
                .playback_snapshot()
                .expect("first episode snapshot");
            assert_ne!(
                snapshot.state,
                PlaybackState::Failed,
                "first episode failed: {:?}",
                snapshot.last_error
            );
            assert!(
                Instant::now() < eof_deadline,
                "first episode did not reach EOF: {snapshot:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let eof = context
            .playback
            .playback_snapshot()
            .expect("terminal first episode snapshot");
        assert_eq!(eof.state, PlaybackState::Ended);
        assert_eq!(eof.end_reason, Some(EndReason::Eof));

        RECORDS.lock().unwrap().clear();
        drop(update_player::<RecordingPort>(
            &mut context,
            PlayerMessage::EndOfStream,
        ));
        let transition = std::mem::take(&mut *RECORDS.lock().unwrap());
        assert!(transition.iter().any(|message| matches!(
            message,
            RecordedMessage::Progress(MediaID::Episode(id), position, duration)
                if *id == current && *position > 0.0 && *duration > 0.0
        )));
        assert!(
            transition
                .contains(&RecordedMessage::Play(MediaID::Episode(next),))
        );

        // Simulate the app shell resolving the emitted next-episode request.
        // SetStreamSource owns the real close/reopen path and must preserve the
        // exact mpv backend while advancing the session generation.
        context.playback.current_media_id = Some(MediaID::Episode(next));
        context.playback.pending_resume_position = None;
        drop(update_player::<RecordingPort>(
            &mut context,
            PlayerMessage::SetStreamSource(
                PlaybackSource::new(fixture_uri)
                    .with_title("Synthetic episode two"),
            ),
        ));

        let second_deadline = Instant::now() + Duration::from_secs(8);
        let second_generation = loop {
            drop(update_player::<RecordingPort>(
                &mut context,
                PlayerMessage::PlaybackEventsReady,
            ));
            let snapshot = context
                .playback
                .playback_snapshot()
                .expect("second episode snapshot");
            assert_ne!(
                snapshot.state,
                PlaybackState::Failed,
                "second episode failed: {:?}",
                snapshot.last_error
            );
            if matches!(
                snapshot.state,
                PlaybackState::Playing | PlaybackState::Paused
            ) && snapshot.duration.is_some()
            {
                assert!(snapshot.generation > first_generation);
                assert_eq!(
                    snapshot.target,
                    crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW
                );
                break snapshot.generation;
            }
            assert!(
                Instant::now() < second_deadline,
                "second episode did not start: {snapshot:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        };

        eprintln!(
            "native-mpv episode replacement passed: generation={} -> {}",
            first_generation.get(),
            second_generation.get()
        );
        close_video(context.playback);
    }

    struct ManualOnlyEpisodes {
        next: EpisodeID,
    }

    impl PlaybackEpisodeNavigator for ManualOnlyEpisodes {
        fn next_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::Episode(self.next)
        }

        fn previous_episode(&self, _current: EpisodeID) -> Neighbor {
            Neighbor::End
        }

        fn auto_advance_enabled(&self) -> bool {
            false
        }
    }

    #[test]
    fn disabled_auto_advance_stops_at_eof_but_keeps_manual_next() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let current = EpisodeID::new();
        let next = EpisodeID::new();
        let episodes = ManualOnlyEpisodes { next };

        for (label, message, advances) in [
            ("end of stream", PlayerMessage::EndOfStream, false),
            ("manual next", PlayerMessage::NextEpisode, true),
        ] {
            RECORDS.lock().unwrap().clear();
            let mut snapshot = PlaybackSnapshot::new(
                crate::contract::SessionGeneration::new(13),
                crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
                crate::contract::PlaybackCapabilities::default(),
            );
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(EndReason::Eof);
            snapshot.position = Duration::from_secs(100);
            snapshot.duration = Some(Duration::from_secs(100));
            let mut playback = PlayerDomainState {
                current_media_id: Some(MediaID::Episode(current)),
                test_snapshot: Some(snapshot),
                ..PlayerDomainState::default()
            };
            let mut watch_progress = NoopWatchProgress;
            let mut ui = TestUi {
                player: true,
                ..TestUi::default()
            };
            let api_service: Arc<dyn ApiService> =
                Arc::new(TestApiService::new("https://ferrex.example"));
            let mut context = PlaybackUpdateContext {
                playback: &mut playback,
                watch_progress: &mut watch_progress,
                ui: &mut ui,
                episodes: &episodes,
                api_service,
                server_url: "https://ferrex.example",
            };

            drop(update_player::<RecordingPort>(&mut context, message));
            let records = std::mem::take(&mut *RECORDS.lock().unwrap());

            if advances {
                assert!(
                    records.contains(&RecordedMessage::Play(MediaID::Episode(
                        next
                    ),)),
                    "{label}: {records:?}"
                );
            } else {
                let played = records
                    .iter()
                    .any(|record| matches!(record, RecordedMessage::Play(..)));
                assert!(!played, "{label}: {records:?}");
                assert!(
                    records.contains(&RecordedMessage::Back),
                    "{label}: {records:?}"
                );
            }
        }
    }

    #[test]
    fn embedded_snapshot_participates_in_progress_heartbeat() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let media_id = MediaID::Movie(MovieID::new_uuid());
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::new(14),
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.position = Duration::from_secs(17);
        snapshot.duration = Some(Duration::from_secs(90));

        let mut playback = PlayerDomainState {
            current_media_id: Some(media_id),
            test_snapshot: Some(snapshot),
            ..PlayerDomainState::default()
        };
        let mut watch_progress = NoopWatchProgress;
        let mut ui = TestUi {
            player: true,
            ..TestUi::default()
        };
        let episodes = NoopEpisodes;
        let api_service: Arc<dyn ApiService> =
            Arc::new(TestApiService::new("https://ferrex.example"));
        let mut context = PlaybackUpdateContext {
            playback: &mut playback,
            watch_progress: &mut watch_progress,
            ui: &mut ui,
            episodes: &episodes,
            api_service,
            server_url: "https://ferrex.example",
        };

        drop(update_player::<RecordingPort>(
            &mut context,
            PlayerMessage::ProgressHeartbeat,
        ));

        assert!(
            RECORDS
                .lock()
                .unwrap()
                .contains(&RecordedMessage::Progress(media_id, 17.0, 90.0))
        );
    }

    #[test]
    fn event_snapshot_projection_waits_for_confirmed_seek_completion() {
        let mut state = PlayerDomainState {
            last_valid_position: 30.0,
            seeking: true,
            seek_started_time: Some(Instant::now()),
            ..PlayerDomainState::default()
        };
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Seeking;
        snapshot.position = Duration::from_secs(12);
        snapshot.duration = Some(Duration::from_secs(100));
        snapshot.volume = 0.4;
        snapshot.muted = true;
        snapshot.speed = 1.25;
        snapshot.content_fit = PlaybackContentFit::Cover;

        apply_snapshot_to_domain(&mut state, &snapshot);

        assert!(state.seeking);
        assert_eq!(state.last_valid_position, 30.0);
        assert_eq!(state.last_valid_duration, 100.0);

        snapshot.state = PlaybackState::Playing;
        snapshot.position = Duration::from_millis(42_500);
        apply_snapshot_to_domain(&mut state, &snapshot);

        assert!(!state.seeking);
        assert!(state.seek_started_time.is_none());
        assert_eq!(state.last_valid_position, 42.5);
        assert_eq!(state.volume, 0.4);
        assert!(state.is_muted);
        assert_eq!(state.playback_speed, 1.25);
        assert_eq!(state.content_fit, ContentFit::Cover);
    }

    #[test]
    fn established_snapshot_track_changes_emit_one_backend_neutral_notice() {
        let english_audio = crate::contract::AudioTrack {
            role: Default::default(),
            playable: true,
            id: crate::contract::TrackId::new("audio:eng"),
            title: None,
            language: Some("eng".to_string()),
            codec: Some("aac".to_string()),
            channels: Some(2),
            sample_rate: None,
            is_default: true,
            is_forced: false,
        };
        let japanese_audio = crate::contract::AudioTrack {
            role: Default::default(),
            playable: true,
            id: crate::contract::TrackId::new("audio:jpn"),
            title: None,
            language: Some("jpn".to_string()),
            codec: Some("aac".to_string()),
            channels: Some(2),
            sample_rate: None,
            is_default: false,
            is_forced: false,
        };
        let english_subtitle = crate::contract::SubtitleTrack {
            hearing_impaired: false,
            playable: true,
            id: crate::contract::TrackId::new("subtitle:eng"),
            title: None,
            language: Some("eng".to_string()),
            codec: Some("ass".to_string()),
            kind: crate::contract::SubtitleKind::Text,
            is_default: true,
            is_forced: false,
            is_external: false,
        };
        let mut state = PlayerDomainState {
            track_catalog_generation: Some(
                crate::contract::SessionGeneration::INITIAL,
            ),
            available_audio_tracks: vec![english_audio.clone()],
            current_audio_track: Some(english_audio.id.clone()),
            available_subtitle_tracks: vec![english_subtitle.clone()],
            current_subtitle_track: Some(english_subtitle.id.clone()),
            subtitles_enabled: true,
            ..PlayerDomainState::default()
        };
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.tracks.audio =
            vec![english_audio.clone(), japanese_audio.clone()];
        snapshot.tracks.selected_audio = Some(japanese_audio.id.clone());
        snapshot.tracks.subtitles = vec![english_subtitle];
        snapshot.tracks.selected_subtitle = None;

        apply_snapshot_to_domain(&mut state, &snapshot);

        let notice = state
            .track_notification
            .as_ref()
            .expect("selection changes are visible")
            .message
            .clone();
        assert!(notice.contains("Audio: Japanese"));
        assert!(notice.contains("Subtitles: Disabled"));

        state.track_notification = None;
        apply_snapshot_to_domain(&mut state, &snapshot);
        assert!(state.track_notification.is_none());

        let mut initial = PlayerDomainState::default();
        apply_snapshot_to_domain(&mut initial, &snapshot);
        assert!(initial.track_notification.is_none());

        let mut replacement = snapshot.clone();
        replacement.generation = crate::contract::SessionGeneration::new(2);
        replacement.tracks.selected_audio = Some(english_audio.id);
        apply_snapshot_to_domain(&mut initial, &replacement);
        assert!(initial.track_notification.is_none());
        assert_eq!(
            initial.track_catalog_generation,
            Some(crate::contract::SessionGeneration::new(2))
        );
    }

    #[test]
    fn a_sentence_from_playback_is_shown_once() {
        let mut state = PlayerDomainState::default();
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        let sentence = "These subtitles could not be loaded.";
        let first = crate::contract::EventSequence::FIRST;
        snapshot.notice = Some((first, sentence.into()));
        apply_snapshot_to_domain(&mut state, &snapshot);
        let shown = state.track_notification.take().unwrap();
        assert_eq!(shown.message, sentence);
        apply_snapshot_to_domain(&mut state, &snapshot);
        assert!(state.track_notification.is_none());
        snapshot.notice = first.next().map(|next| (next, sentence.into()));
        apply_snapshot_to_domain(&mut state, &snapshot);
        assert!(state.track_notification.is_some());
    }

    #[test]
    fn loading_snapshot_does_not_erase_a_pending_resume_hint() {
        let mut state = PlayerDomainState {
            last_valid_position: 45.0,
            pending_resume_position: Some(45.0),
            ..PlayerDomainState::default()
        };
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::INITIAL,
            crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Loading;

        apply_snapshot_to_domain(&mut state, &snapshot);

        assert_eq!(state.last_valid_position, 45.0);
        assert!(state.is_loading_video);
    }

    #[test]
    fn snapshot_fullscreen_projects_only_for_window_owning_mpv() {
        use crate::contract::PlaybackTarget;

        let project = |target, window_fullscreen, snapshot_fullscreen| {
            let mut state = PlayerDomainState {
                is_fullscreen: window_fullscreen,
                ..PlayerDomainState::default()
            };
            let mut snapshot = PlaybackSnapshot::new(
                crate::contract::SessionGeneration::new(1),
                target,
                crate::contract::PlaybackCapabilities::default(),
            );
            snapshot.fullscreen = snapshot_fullscreen;
            apply_snapshot_to_domain(&mut state, &snapshot);
            state.is_fullscreen
        };

        // The compositor cannot revert an Iced window toggle.
        assert!(!project(PlaybackTarget::MPV_VULKAN_COMPOSITED, false, true));
        assert!(project(PlaybackTarget::MPV_VULKAN_COMPOSITED, true, false));
        // mpv that owns its window reports the real fullscreen state.
        assert!(project(PlaybackTarget::MPV_NATIVE_WINDOW, false, true));
    }

    #[test]
    fn synchronized_eof_and_backend_error_have_one_terminal_dispatch() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let media_id = MediaID::Movie(MovieID::new_uuid());
        let mut ui = TestUi {
            player: true,
            ..TestUi::default()
        };

        RECORDS.lock().unwrap().clear();
        let mut eof_state = PlayerDomainState {
            current_media_id: Some(media_id),
            ..PlayerDomainState::default()
        };
        let mut eof = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::new(11),
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            crate::contract::PlaybackCapabilities::default(),
        );
        eof.state = PlaybackState::Ended;
        eof.end_reason = Some(EndReason::Eof);
        assert!(
            handle_synchronized_terminal::<RecordingPort>(
                &mut eof_state,
                &mut ui,
                &eof,
            )
            .is_some()
        );
        assert!(
            handle_synchronized_terminal::<RecordingPort>(
                &mut eof_state,
                &mut ui,
                &eof,
            )
            .is_some()
        );
        assert_eq!(
            RECORDS
                .lock()
                .unwrap()
                .iter()
                .filter(|message| matches!(
                    message,
                    RecordedMessage::Playback(name) if name == "EndOfStream"
                ))
                .count(),
            1
        );

        RECORDS.lock().unwrap().clear();
        let mut failed_state = PlayerDomainState {
            current_media_id: Some(media_id),
            last_valid_duration: 100.0,
            ..PlayerDomainState::default()
        };
        let mut failed = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::new(12),
            crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED,
            crate::contract::PlaybackCapabilities::default(),
        );
        failed.state = PlaybackState::Failed;
        failed.position = Duration::from_millis(12_500);
        failed.duration = Some(Duration::from_secs(100));
        failed.last_error = Some(crate::contract::PlaybackError::new(
            crate::contract::PlaybackErrorKind::Unknown,
            "backend failed safely",
        ));

        assert!(
            handle_synchronized_terminal::<RecordingPort>(
                &mut failed_state,
                &mut ui,
                &failed,
            )
            .is_some()
        );
        assert!(
            RECORDS
                .lock()
                .unwrap()
                .contains(&RecordedMessage::Progress(media_id, 12.5, 100.0))
        );
        assert_eq!(ui.error.as_deref(), Some("backend failed safely"));
    }

    #[test]
    fn drag_seek_preview_uses_a_deterministic_dispatch_interval() {
        let first = Instant::now();

        assert!(drag_seek_is_due(None, first));
        assert!(!drag_seek_is_due(
            Some(first),
            first + crate::constants::seeking::SEEK_DRAG_THROTTLE
                - Duration::from_millis(1),
        ));
        assert!(drag_seek_is_due(
            Some(first),
            first + crate::constants::seeking::SEEK_DRAG_THROTTLE,
        ));
    }

    #[tokio::test]
    async fn resolve_playback_stream_source_uses_a_bearer_header() {
        let api = TestApiService::new("https://ferrex.example");
        api.set_playback_ticket("ticket secret/with symbols");

        let source = resolve_playback_stream_source(
            Arc::new(api),
            "https://ferrex.example/".to_string(),
            Uuid::from_u128(42),
            Duration::ZERO,
            None,
            false,
        )
        .await
        .expect("ticket resolution succeeds");

        assert_eq!(
            source.uri().as_str(),
            "https://ferrex.example/api/v1/stream/00000000-0000-0000-0000-00000000002a"
        );
        assert!(source.uri().query().is_none());
        assert_eq!(source.headers().len(), 1);
        assert_eq!(source.headers()[0].name, "Authorization");
        assert_eq!(
            source.headers()[0].value.expose_secret(),
            "Bearer ticket secret/with symbols"
        );
        assert!(!format!("{source:?}").contains("ticket secret"));
    }

    #[tokio::test]
    async fn resolve_playback_stream_source_fails_closed_on_ticket_error() {
        let api = TestApiService::new("https://ferrex.example");
        api.set_playback_ticket_error("Unauthorized - please login again");

        let error = resolve_playback_stream_source(
            Arc::new(api),
            "https://ferrex.example".to_string(),
            Uuid::from_u128(42),
            Duration::ZERO,
            None,
            false,
        )
        .await
        .expect_err("ticket failure must not return a bare stream source");

        assert!(error.contains("Sign in again"));
        assert!(!error.contains("/api/v1/stream/media-file"));
    }

    #[tokio::test]
    async fn resolve_playback_stream_source_rejects_header_injection() {
        let api = TestApiService::new("https://ferrex.example");
        api.set_playback_ticket("ticket\r\nX-Injected: secret");

        let error = resolve_playback_stream_source(
            Arc::new(api),
            "https://ferrex.example".to_string(),
            Uuid::from_u128(42),
            Duration::ZERO,
            None,
            false,
        )
        .await
        .expect_err("control characters must not enter a playback header");

        assert!(error.contains("Could not authorize playback"));
        assert!(!error.contains("ticket"));
        assert!(!error.contains("X-Injected"));
        assert!(!error.contains("secret"));
    }
    fn channel_ticket(
        media_id: MediaID,
    ) -> crate::channel_mode::ChannelPlaybackTicket {
        crate::channel_mode::ChannelPlaybackTicket {
            directive_id: uuid::Uuid::new_v4(),
            channel_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            occurrence_id: uuid::Uuid::new_v4(),
            server_generation: 3,
            lease_epoch: None,
            media_id,
            resume_position_ms: 123_000,
        }
    }

    #[test]
    fn channel_stop_back_retains_typed_identity_until_terminal_receipt() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for personal in [false, true] {
            for message in [
                PlayerMessage::Stop,
                PlayerMessage::StopForNavigation,
                PlayerMessage::NavigateBack,
                PlayerMessage::NavigateHome,
            ] {
                let mut state =
                    m1_personal_state(m1_snapshot(42_000, Some(100_000)));
                if !personal {
                    state.identified_playback = None;
                }
                let context = state.playback_context.clone();
                let identified = state.identified_playback.clone();
                let media = state.current_media_id;
                let mut ui = TestUi {
                    player: true,
                    ..Default::default()
                };
                let records =
                    record_update(&mut state, &mut ui, message.clone());
                assert_eq!(
                    records.len(),
                    1,
                    "one durable channel control: {message:?}"
                );
                assert!(
                    match &records[0] {
                        RecordedMessage::Personal(
                            PersonalChannelCommand::Exit {
                                observation: Some(sample),
                            },
                        ) if personal => sample.position_ms == 42_000,
                        RecordedMessage::Channel(ChannelCommand::Exit {
                            observation: Some(sample),
                            ..
                        }) if !personal => sample.position_ms == 42_000,
                        _ => false,
                    },
                    "retain the exact channel port and confirmed sample: {records:?}"
                );
                assert_eq!(state.playback_context, context);
                assert_eq!(state.identified_playback, identified);
                assert_eq!(state.current_media_id, media);
                assert!(state.channel_suspended);
                assert!(confirmed_channel_observation(&state).is_none());
                let attempt = state.playback_attempt;
                let repeated = record_update(&mut state, &mut ui, message);
                assert_eq!(state.playback_attempt, attempt);
                assert_eq!(repeated.len(), 1);
                assert_eq!(state.identified_playback, identified);
                record_update(
                    &mut state,
                    &mut ui,
                    PlayerMessage::ResetAfterStop,
                );
                assert!(state.current_media_id.is_none());
                assert!(state.identified_playback.is_none());
                assert_eq!(state.playback_context, PlaybackContext::Ordinary);
            }
        }
    }

    #[test]
    fn channel_resume_waits_past_preroll_zero_but_accepts_a_seek_to_the_start()
    {
        use crate::contract::{
            EventSequence, PlaybackCapabilities, SessionGeneration,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let mut state = PlayerDomainState::default();
        state.playback_generation = SessionGeneration::new(9);
        state.playback_context = PlaybackContext::Channel(channel_ticket(
            MediaID::Movie(MovieID::new_uuid()),
        ));
        let mut snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        );
        snapshot.state = PlaybackState::Paused;
        snapshot.last_position_sequence = Some(EventSequence::new(1));
        assert!(confirmed_channel_snapshot(&state, &snapshot).is_none());
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(state.last_channel_checkpoint.is_none());
        assert!(RECORDS.lock().unwrap().is_empty());

        // Only native samples may be sent, even when they differ from the target.
        snapshot.position = Duration::from_millis(123_014);
        snapshot.last_position_sequence = Some(EventSequence::new(2));
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(matches!(RECORDS.lock().unwrap().as_slice(),
            [RecordedMessage::Channel(ChannelCommand::Observation(sample))] if sample.position_ms==123_014));

        // A replacement can also be explicitly rewound before its first heartbeat.
        state.begin_playback_attempt();
        snapshot.position = Duration::ZERO;
        snapshot.capabilities.correlated_seek = true;
        state.channel_seek_after = Some(EventSequence::new(2));
        snapshot.last_position_sequence = Some(EventSequence::new(3));
        assert!(confirmed_channel_snapshot(&state, &snapshot).is_none());
        snapshot.last_seek_completion_sequence = Some(EventSequence::new(3));
        assert_eq!(
            confirmed_channel_snapshot(&state, &snapshot)
                .unwrap()
                .position_ms,
            0
        );
    }

    #[test]
    fn sixty_hz_channel_positions_emit_one_checkpoint_per_ten_seconds() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let mut state = PlayerDomainState::default();
        state.playback_generation = crate::contract::SessionGeneration::new(7);
        state.playback_context = PlaybackContext::Channel(channel_ticket(
            MediaID::Movie(MovieID::new_uuid()),
        ));
        let mut snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            Default::default(),
        );
        snapshot.state = PlaybackState::Playing;
        for sequence in 1..=600 {
            snapshot.last_position_sequence =
                Some(crate::contract::EventSequence::new(sequence));
            snapshot.position = Duration::from_millis(sequence * 17);
            drop(channel_snapshot_task::<RecordingPort>(
                &mut state,
                &snapshot,
                ChannelObservationKind::ConfirmedPosition,
            ));
        }
        assert_eq!(RECORDS.lock().unwrap().len(), 1);
        state.last_channel_checkpoint =
            Some(std::time::Instant::now() - Duration::from_secs(10));
        snapshot.last_position_sequence =
            Some(crate::contract::EventSequence::new(601));
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert_eq!(RECORDS.lock().unwrap().len(), 2);
    }
    #[test]
    fn channel_seek_checkpoints_only_new_confirmed_engine_positions() {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let mut state = PlayerDomainState::default();
        state.playback_generation = crate::contract::SessionGeneration::new(7);
        state.playback_context = PlaybackContext::Channel(channel_ticket(
            MediaID::Movie(MovieID::new_uuid()),
        ));
        let mut snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities {
                seek: true,
                correlated_seek: true,
                ..Default::default()
            },
        );
        for (sequence, event) in [
            (1, PlaybackEvent::PositionChanged(Duration::from_secs(123))),
            (2, PlaybackEvent::StateChanged(PlaybackState::Playing)),
        ] {
            reduce_event(
                &mut snapshot,
                PlaybackEventEnvelope {
                    generation: state.playback_generation,
                    sequence: EventSequence::new(sequence),
                    event,
                },
            );
        }
        state.channel_seek_after = Some(EventSequence::new(2));
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(
            RECORDS.lock().unwrap().is_empty(),
            "old position cannot confirm a seek"
        );
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation: state.playback_generation,
                sequence: EventSequence::new(3),
                event: PlaybackEvent::StateChanged(PlaybackState::Seeking),
            },
        );
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation: state.playback_generation,
                sequence: EventSequence::new(4),
                event: PlaybackEvent::PositionChanged(Duration::from_secs(42)),
            },
        );
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(
            RECORDS.lock().unwrap().is_empty(),
            "seeking is not completed playback"
        );
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation: state.playback_generation,
                sequence: EventSequence::new(5),
                event: PlaybackEvent::StateChanged(PlaybackState::Playing),
            },
        );
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(
            RECORDS.lock().unwrap().is_empty(),
            "uncorrelated restart and newer time-pos must not confirm a seek"
        );
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation: state.playback_generation,
                sequence: EventSequence::new(6),
                event: PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(42),
                },
            },
        );
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        let records = std::mem::take(&mut *RECORDS.lock().unwrap());
        assert_eq!(records.len(), 1);
        assert!(
            matches!(&records[0], RecordedMessage::Channel(ChannelCommand::Observation(observed)) if observed.position_ms == 42_000 && observed.event_sequence == 6)
        );
    }

    #[test]
    fn channel_seek_capability_loss_pauses_without_advancing_cursor() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let ticket = channel_ticket(MediaID::Movie(MovieID::new_uuid()));
        let mut state = PlayerDomainState::default();
        state.playback_context = PlaybackContext::Channel(ticket.clone());
        state.channel_seek_after = Some(crate::contract::EventSequence::new(4));
        state.last_channel_observation = Some((state.playback_generation, 3));
        let snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            Default::default(),
        );
        assert!(confirmed_channel_snapshot(&state, &snapshot).is_none());
        drop(channel_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            ChannelObservationKind::ConfirmedPosition,
        ));
        assert!(state.channel_suspended);
        assert_eq!(
            state.playback_context,
            PlaybackContext::Channel(ticket.clone())
        );
        let records = std::mem::take(&mut *RECORDS.lock().unwrap());
        assert_eq!(records.len(), 1);
        assert!(
            matches!(&records[0], RecordedMessage::Channel(ChannelCommand::NeedsAttention { ticket: actual, .. }) if actual == &ticket)
        );
    }

    #[test]
    fn channel_eof_uses_captured_binding_once_and_never_series_next() {
        let _serial = RECORDING_TEST.lock().unwrap();
        RECORDS.lock().unwrap().clear();
        let id = MediaID::Episode(EpisodeID::new_uuid());
        let ticket = channel_ticket(id);
        let generation = crate::contract::SessionGeneration::new(12);
        let mut state = PlayerDomainState {
            current_media_id: Some(id),
            playback_attempt: 8,
            playback_generation: generation,
            playback_context: PlaybackContext::Channel(ticket.clone()),
            ..Default::default()
        };
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            Default::default(),
        );
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.position = Duration::from_secs(300);
        snapshot.duration = Some(Duration::from_secs(300));
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(20));
        let mut ui = TestUi::default();
        drop(handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &snapshot,
        ));
        RECORDS.lock().unwrap().clear();
        let mut watch_progress = NoopWatchProgress;
        let episodes = TestEpisodes {
            next: EpisodeID::new_uuid(),
            previous: EpisodeID::new_uuid(),
        };
        let mut context = PlaybackUpdateContext {
            playback: &mut state,
            watch_progress: &mut watch_progress,
            ui: &mut ui,
            episodes: &episodes,
            api_service: Arc::new(TestApiService::new(
                "https://ferrex.example",
            )),
            server_url: "https://ferrex.example",
        };
        let event = PlayerMessage::PlaybackEnded {
            attempt: 8,
            generation,
            sequence: 20,
        };
        drop(update_player::<RecordingPort>(&mut context, event.clone()));
        drop(update_player::<RecordingPort>(&mut context, event));
        let records = std::mem::take(&mut *RECORDS.lock().unwrap());
        assert_eq!(records.len(), 1);
        assert!(
            matches!(&records[0], RecordedMessage::Channel(ChannelCommand::Observation(observed)) if observed.ticket == ticket && observed.kind == ChannelObservationKind::Eof && observed.position_ms == 300_000)
        );
    }
    fn m1_snapshot(position: u64, duration: Option<u64>) -> PlaybackSnapshot {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let mut snapshot = PlaybackSnapshot::new(
            crate::contract::SessionGeneration::new(7),
            PlaybackTarget::MPV_NATIVE_WINDOW,
            crate::contract::PlaybackCapabilities {
                seek: true,
                correlated_seek: true,
                ..Default::default()
            },
        );
        let generation = snapshot.generation;
        for (sequence, event) in [
            (1, PlaybackEvent::StateChanged(PlaybackState::Playing)),
            (
                2,
                PlaybackEvent::DurationChanged(
                    duration.map(Duration::from_millis),
                ),
            ),
            (
                3,
                PlaybackEvent::PositionChanged(Duration::from_millis(position)),
            ),
        ] {
            reduce_event(
                &mut snapshot,
                PlaybackEventEnvelope {
                    generation,
                    sequence: EventSequence::new(sequence),
                    event,
                },
            );
        }
        snapshot
    }

    fn m1_ordinary_state(snapshot: PlaybackSnapshot) -> PlayerDomainState {
        use ferrex_core::api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        };
        let binding = crate::channel_mode::OrdinaryViewingBinding {
            version: 1,
            viewing_id: uuid::Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID::new_uuid()),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            device_id: uuid::Uuid::new_v4(),
            delivery_id: uuid::Uuid::new_v4(),
            server_generation: 11,
            revision: 4,
            progress_policy: ChannelProgressPolicy::Ordinary,
        };
        let mut state = PlayerDomainState {
            current_media_id: Some(binding.media_id),
            playback_generation: snapshot.generation,
            test_snapshot: Some(snapshot),
            identified_playback: Some(IdentifiedPlaybackBinding::Ordinary(
                binding.clone(),
            )),
            ..Default::default()
        };
        state.ordinary_observations.insert(
            binding.delivery_id,
            OrdinaryObservationQueue::new(binding),
        );
        state
    }

    /// A real file-backed decoder and a real, bounded EDL child use the
    /// same production plan gate. The ticket service is local to the test.
    #[cfg(all(feature = "mpv", feature = "test-support"))]
    #[tokio::test]
    #[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
    async fn linked_exact_cue_seek_scene_restores_the_parked_decoder() {
        use crate::{
            film::tests::{opened, plays},
            story::ReturnPoint,
            video::open_playback_session,
        };
        use ferrex_core::player_prelude::{LibraryId, MediaFile};

        assert_eq!(
            std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(),
            Ok("1")
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ferrex-transcode/src/hardware/films/hd.mkv")
            .canonicalize()
            .unwrap();
        let api = TestApiService::new("https://ferrex.example");
        let plan = opened(&api, plays(None, serde_json::json!([])))
            .await
            .unwrap();
        let session = plan.original_session().unwrap();
        let local =
            PlaybackSource::new(url::Url::from_file_path(path).unwrap())
                .with_start_paused(true);
        let mut state = m1_ordinary_state(m1_snapshot(2_000, Some(10_000)));
        state.test_snapshot = None;
        state.current_media = Some(MediaFile {
            id: Uuid::from_u128(0x51),
            media_id: state.current_media_id.unwrap(),
            path: "hd.mkv".into(),
            filename: "hd.mkv".into(),
            size: 1,
            discovered_at: Default::default(),
            created_at: Default::default(),
            media_file_metadata: None,
            library_id: LibraryId(Uuid::new_v4()),
        });
        state.backend_request = BackendRequest::NativeWindowProbe;
        state.video_opt = Some(
            open_playback_session(
                &local,
                Duration::from_secs(2),
                state.playback_generation,
                state.backend_request,
            )
            .unwrap(),
        );
        state
            .set_playback_source(local.with_film(plan.film().unwrap().clone()));
        let owner = state.video_opt.as_ref().unwrap().native_owner_identity();
        let binding = state.identified_playback.clone();

        for natural_end in [false, true] {
            let deadline = Instant::now() + Duration::from_secs(8);
            let point = loop {
                state.video_opt.as_mut().unwrap().synchronize_snapshot();
                if let Some(point) = ReturnPoint::capture(&state, true) {
                    break point;
                }
                assert!(Instant::now() < deadline, "parent failed to pause");
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let parent = state.playback_snapshot().unwrap().clone();
            assert!(
                parent.position.abs_diff(Duration::from_secs(2))
                    <= Duration::from_millis(42)
            );
            // A clamped seek has zero effective movement. The next pause
            // and the parked preview must not wait for a phantom landing.
            let _ = record_update(
                &mut state,
                &mut TestUi::default(),
                PlayerMessage::SeekRelative(0.0),
            );
            assert!(state.channel_seek_after.is_none());
            assert!(point.start_extra_scene(&mut state, session, 6_250, 7_500));
            let mut duration = None;
            let scene = loop {
                let video = state.video_opt.as_mut().unwrap();
                video.synchronize_snapshot();
                assert_eq!(video.snapshot(), &parent);
                let child = video.story_snapshot().unwrap();
                assert_eq!(child.generation, point.child());
                assert_ne!(child.generation, parent.generation);
                duration = child.duration.or(duration);
                if child.state == PlaybackState::Ended {
                    assert_eq!(child.end_reason, Some(EndReason::Eof));
                    assert!(natural_end, "the preview ended before Back");
                    break child.clone();
                }
                if !natural_end && child.is_playing() && duration.is_some() {
                    break child.clone();
                }
                assert!(
                    Instant::now() < deadline,
                    "scene failed to play: {child:?}"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            assert!(
                duration.unwrap().abs_diff(Duration::from_millis(1_250))
                    <= Duration::from_millis(42)
            );
            // A delayed parent heartbeat and a child EOF can coincide. Neither
            // may publish a new ordinary position or close the main viewing.
            for (snapshot, terminal) in [
                (&parent, OrdinaryViewingTerminal::Heartbeat),
                (
                    &scene,
                    if natural_end {
                        OrdinaryViewingTerminal::Eof
                    } else {
                        OrdinaryViewingTerminal::Stop
                    },
                ),
            ] {
                let task = ordinary_snapshot_task::<RecordingPort>(
                    &mut state, snapshot, terminal,
                );
                assert_eq!(task.units(), 0);
            }
            assert!(
                state
                    .ordinary_observations
                    .values()
                    .all(|q| q.pending().is_none())
            );
            assert!(point.restore(&mut state));
            let restored = state.video_opt.as_ref().unwrap();
            assert_eq!(restored.native_owner_identity(), owner);
            assert!(restored.story_snapshot().is_none());
            assert!(restored.snapshot().is_paused());
            assert_eq!(restored.snapshot().position, parent.position);
            assert_eq!(state.identified_playback, binding);
            assert_eq!(state.original_session(), Some(session));
        }
    }

    #[cfg(feature = "mpv")]
    #[test]
    #[ignore = "requires FERREX_MPV_SMOKE_MEDIA and a working desktop VO"]
    fn shared_native_controls_preserve_ordinary_finite_and_personal_owners() {
        use crate::{
            contract::BackendRequest, mpv_adapter::MpvPlaybackAdapter,
            session::PlaybackSession,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        let path = std::fs::canonicalize(
            std::env::var_os("FERREX_MPV_SMOKE_MEDIA")
                .expect("native fixture path"),
        )
        .unwrap();
        let source = crate::contract::PlaybackSource::new(
            url::Url::from_file_path(path).unwrap(),
        );
        fn observed(
            state: &mut PlayerDomainState,
            predicate: impl Fn(&PlaybackSnapshot) -> bool,
        ) {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let session = state.video_opt.as_mut().unwrap();
                session.synchronize_snapshot();
                let snapshot = session.snapshot().clone();
                apply_snapshot_to_domain(state, &snapshot);
                if predicate(&snapshot) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "state {:?} at {:?}, end {:?}, error {:?}, presenter {:?}",
                    snapshot.state,
                    snapshot.position,
                    snapshot.end_reason,
                    snapshot.last_error,
                    snapshot.presenter
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        for policy in 0..3 {
            let generation = crate::contract::SessionGeneration::new(7);
            let adapter =
                MpvPlaybackAdapter::open(&source, Duration::ZERO, generation)
                    .unwrap();
            let snapshot = adapter.snapshot().clone();
            let mut state = if policy == 2 {
                m1_personal_state(snapshot.clone())
            } else {
                m1_ordinary_state(snapshot.clone())
            };
            if policy == 1 {
                state.identified_playback = None;
                state.playback_context = PlaybackContext::Channel(
                    channel_ticket(state.current_media_id.unwrap()),
                );
            }
            state.test_snapshot = None;
            state.video_opt = Some(PlaybackSession::from_mpv(
                adapter,
                BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
                PlaybackSession::preflight_mpv_presentation(
                    PlaybackTarget::MPV_NATIVE_WINDOW,
                    generation,
                )
                .unwrap(),
            ));
            observed(&mut state, |s| {
                s.state == PlaybackState::Playing
                    && s.last_position_sequence.is_some()
            });
            let identity =
                state.video_opt.as_ref().unwrap().native_owner_identity();
            let binding = state.identified_playback.clone();
            let context = state.playback_context.clone();
            let attempt = state.playback_attempt;
            let epoch = state.companion_epoch;
            let mut ui = TestUi::default();
            let paused =
                record_update(&mut state, &mut ui, PlayerMessage::Pause);
            // A local Pause revokes pending receiver commands. It keeps the
            // session, ticket and decoder, including during a channel turn.
            assert_eq!(state.companion_epoch, epoch + 1);
            let paused_epoch = state.companion_epoch;
            observed(&mut state, |s| s.state == PlaybackState::Paused);
            record_update(&mut state, &mut ui, PlayerMessage::SetVolume(0.9));
            observed(&mut state, |s| (s.volume - 0.9).abs() < 0.001);
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::AdjustVolume(-0.05),
            );
            observed(&mut state, |s| (s.volume - 0.85).abs() < 0.001);
            record_update(&mut state, &mut ui, PlayerMessage::SetMuted(true));
            observed(&mut state, |s| s.muted);
            record_update(&mut state, &mut ui, PlayerMessage::SetMuted(false));
            observed(&mut state, |s| !s.muted);
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::SeekTo(Duration::from_secs(2)),
            );
            observed(&mut state, |s| {
                s.last_seek_completion_sequence.is_some()
                    && s.position.abs_diff(Duration::from_secs(2))
                        < Duration::from_millis(500)
            });
            let resumed =
                record_update(&mut state, &mut ui, PlayerMessage::Play);
            observed(&mut state, |s| s.state == PlaybackState::Playing);
            assert!(!state.channel_suspended);
            assert_eq!(state.playback_attempt, attempt);
            assert_eq!(state.companion_epoch, paused_epoch);
            assert_eq!(state.playback_generation, generation);
            assert_eq!(state.playback_context, context);
            assert_eq!(state.identified_playback, binding);
            assert_eq!(
                state.video_opt.as_ref().unwrap().native_owner_identity(),
                identity
            );
            for record in paused.iter().chain(&resumed) {
                assert!(
                    matches!(
                        record,
                        RecordedMessage::Ordinary(_)
                            | RecordedMessage::Channel(
                                ChannelCommand::Observation(_)
                            )
                            | RecordedMessage::Personal(
                                PersonalChannelCommand::Checkpoint { .. }
                            )
                    ),
                    "ordinary control created a consequential operation: {record:?}"
                );
            }
        }
    }

    #[test]
    fn selected_terminal_waits_for_started_binding_before_normal_eof() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut snapshot = m1_snapshot(300_000, Some(300_000));
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        let mut state = m1_ordinary_state(snapshot.clone());
        state.pending_identified_playback = state.identified_playback.take();
        let mut ui = TestUi::default();
        let task = handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &snapshot,
        )
        .unwrap();
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert!(state.terminal_generation_handled.is_none());
        assert!(state.pending_eof.is_none());
        state.identified_playback = state.pending_identified_playback.take();
        drop(
            handle_synchronized_terminal::<RecordingPort>(
                &mut state, &mut ui, &snapshot,
            )
            .unwrap(),
        );
        assert_eq!(
            state.terminal_generation_handled,
            Some(snapshot.generation)
        );
        assert_eq!(state.pending_eof.as_ref().unwrap().1, snapshot);
    }

    fn m1_personal_state(snapshot: PlaybackSnapshot) -> PlayerDomainState {
        use ferrex_core::api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelPlaybackTicket,
            ChannelProgressPolicy, ChannelViewingBinding,
        };
        let ticket = crate::channel_mode::PersonalChannelPlaybackTicket {
            ticket: ChannelPlaybackTicket {
                directive_id: uuid::Uuid::new_v4(),
                channel_id: uuid::Uuid::new_v4(),
                session_id: uuid::Uuid::new_v4(),
                occurrence_id: uuid::Uuid::new_v4(),
                server_generation: 3,
                lease_epoch: None,
                media_id: MediaID::Movie(MovieID::new_uuid()),
                resume_position_ms: 0,
            },
            viewing_binding: ChannelViewingBinding {
                version: 1,
                turn_id: uuid::Uuid::new_v4(),
                source_id: uuid::Uuid::new_v4(),
                viewing_id: uuid::Uuid::new_v4(),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: 550,
                },
                progress_policy: ChannelProgressPolicy::Independent,
                cursor_id: Some(uuid::Uuid::new_v4()),
                cursor_cycle: Some(0),
            },
        };
        PlayerDomainState {
            current_media_id: Some(ticket.ticket.media_id),
            playback_generation: snapshot.generation,
            playback_context: PlaybackContext::Channel(
                ticket.ticket.clone().into(),
            ),
            identified_playback: Some(
                IdentifiedPlaybackBinding::PersonalChannel(ticket),
            ),
            test_snapshot: Some(snapshot),
            ..Default::default()
        }
    }

    fn m1_receipt(
        request: &OrdinaryViewingObservationRequest,
        closed: bool,
    ) -> crate::channel_mode::OrdinaryViewingReceipt {
        crate::channel_mode::OrdinaryViewingReceipt {
            command_id: request.command_id,
            viewing_id: request.binding.viewing_id,
            accepted_event_sequence: request.event_sequence,
            viewing_revision: request.expected_viewing_revision + 1,
            ordinary_watch_revision: 8,
            global_watch_revision: 9,
            completion_applied: true,
            playback_closed: closed,
        }
    }

    #[test]
    fn identified_uncertainty_cannot_downgrade_to_unkeyed_playback() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for mut state in [
            m1_ordinary_state(m1_snapshot(42_000, Some(100_000))),
            m1_personal_state(m1_snapshot(42_000, Some(100_000))),
        ] {
            let mut ui = TestUi::default();
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat,
            );
            state.ordinary_recovery_pending = matches!(
                state.identified_playback,
                Some(IdentifiedPlaybackBinding::Ordinary(_))
            );
            state.channel_suspended = true;
            let binding = state.identified_playback.clone();
            let media_id = state.current_media_id;
            let attempt = state.playback_attempt;
            let pending = state
                .ordinary_observations
                .values()
                .find_map(|q| q.pending().cloned());
            let requested_id = MediaID::Movie(MovieID::new_uuid());
            let media = ferrex_core::player_prelude::MediaFile {
                id: uuid::Uuid::new_v4(),
                media_id: requested_id,
                path: "fixture.mkv".into(),
                filename: "fixture.mkv".into(),
                size: 1,
                discovered_at: Default::default(),
                created_at: Default::default(),
                media_file_metadata: None,
                library_id: ferrex_core::player_prelude::LibraryId(
                    uuid::Uuid::new_v4(),
                ),
            };
            let records = record_update(
                &mut state,
                &mut ui,
                PlayerMessage::PlayMediaWithId(media, requested_id),
            );
            assert!(records.is_empty());
            assert!(ui.error.is_some());
            assert_eq!(state.identified_playback, binding);
            assert_eq!(state.current_media_id, media_id);
            assert_eq!(state.playback_attempt, attempt);
            assert!(state.pending_source_attempt.is_none());
            assert_eq!(
                state
                    .ordinary_observations
                    .values()
                    .find_map(|q| q.pending().cloned()),
                pending
            );
        }
    }

    #[test]
    fn acknowledged_identified_starts_preserve_policy_and_legacy_start_remains_valid()
     {
        let _serial = RECORDING_TEST.lock().unwrap();
        for policy in 0..3 {
            let mut state = if policy == 0 {
                PlayerDomainState::default()
            } else if policy == 1 {
                m1_ordinary_state(m1_snapshot(42_000, Some(100_000)))
            } else {
                m1_personal_state(m1_snapshot(42_000, Some(100_000)))
            };
            let next = if policy == 2 {
                m1_personal_state(m1_snapshot(0, Some(100_000)))
                    .identified_playback
            } else if policy == 1 {
                m1_ordinary_state(m1_snapshot(0, Some(100_000)))
                    .identified_playback
            } else {
                None
            };
            let requested_id = match &next {
                Some(IdentifiedPlaybackBinding::Ordinary(binding)) => {
                    binding.media_id
                }
                Some(IdentifiedPlaybackBinding::PersonalChannel(ticket)) => {
                    ticket.ticket.media_id
                }
                None => MediaID::Movie(MovieID::new_uuid()),
            };
            let media = ferrex_core::player_prelude::MediaFile {
                id: uuid::Uuid::new_v4(),
                media_id: requested_id,
                path: "fixture.mkv".into(),
                filename: "fixture.mkv".into(),
                size: 1,
                discovered_at: Default::default(),
                created_at: Default::default(),
                media_file_metadata: None,
                library_id: ferrex_core::player_prelude::LibraryId(
                    uuid::Uuid::new_v4(),
                ),
            };
            let message = match next.clone() {
                Some(IdentifiedPlaybackBinding::Ordinary(binding)) => {
                    PlayerMessage::PlayIdentifiedOrdinary { binding, media }
                }
                Some(IdentifiedPlaybackBinding::PersonalChannel(ticket)) => {
                    PlayerMessage::PlayPersonalChannelDirective {
                        ticket,
                        media,
                    }
                }
                None => PlayerMessage::PlayMediaWithId(media, requested_id),
            };
            let mut ui = TestUi::default();
            let records = record_update(&mut state, &mut ui, message);
            assert!(ui.error.is_none());
            assert_eq!(state.identified_playback, next);
            assert_eq!(state.current_media_id, Some(requested_id));
            assert_eq!(
                state.pending_source_attempt,
                Some(state.playback_attempt)
            );
            assert!(state.is_resolving_stream_url);
            assert!(
                !records
                    .iter()
                    .any(|r| matches!(r, RecordedMessage::Progress(..)))
            );
            if policy == 1 {
                assert!(records.iter().any(|r| matches!(r, RecordedMessage::Ordinary(request) if request.terminal == OrdinaryViewingTerminal::Stop && request.position_ms == 42_000)));
            }
        }
    }

    #[test]
    fn seek_drag_capture_leave_release_reenter_does_not_resume_or_write_preview()
     {
        let _serial = RECORDING_TEST.lock().unwrap();
        let snapshot = m1_snapshot(0, Some(100_000));
        let mut state = PlayerDomainState {
            current_media_id: Some(MediaID::Movie(MovieID::new_uuid())),
            playback_generation: snapshot.generation,
            test_snapshot: Some(snapshot),
            dragging: true,
            controls: true,
            controls_time: Instant::now() - Duration::from_secs(5),
            last_valid_position: 99.0,
            last_seek_position: Some(99.0),
            pending_seek_position: Some(99.9),
            last_seek_time: Some(Instant::now()),
            last_mouse_y: Some(500.0),
            seek_bar_hovered: true,
            ..Default::default()
        };
        let mut ui = TestUi::default();
        let attempt = state.playback_attempt;
        record_update(
            &mut state,
            &mut ui,
            PlayerMessage::CheckControlsVisibility,
        );
        assert!(state.controls, "a held seek keeps the controls in use");
        assert!(
            record_update(&mut state, &mut ui, PlayerMessage::PointerLeft)
                .is_empty()
        );
        assert!(!state.dragging);
        assert_eq!(state.last_valid_position, 0.0);
        assert_eq!(state.pending_seek_position, None);
        assert_eq!(state.last_seek_position, None);
        assert_eq!(state.last_seek_time, None);
        assert_eq!(state.last_mouse_y, None);
        assert!(!state.seek_bar_hovered);
        for message in [
            PlayerMessage::SeekRelease,
            PlayerMessage::MouseMoved(iced_core::Point::new(
                1279.0,
                720.0 - crate::constants::player_controls::SEEK_BAR_CENTER_FROM_BOTTOM,
            )),
            PlayerMessage::SeekRelease,
        ] {
            let records = record_update(&mut state, &mut ui, message);
            assert!(records.is_empty(), "unexpected cancelled-drag output: {records:?}");
            assert!(!state.dragging);
            assert_eq!(state.last_valid_position, 0.0);
            assert_eq!(state.playback_attempt, attempt);
        }
    }

    #[test]
    fn seek_drag_capture_cancel_preserves_issued_seek_and_confirmed_tracking() {
        let _serial = RECORDING_TEST.lock().unwrap();
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        for mut state in [
            m1_ordinary_state(m1_snapshot(42_000, Some(100_000))),
            m1_personal_state(m1_snapshot(42_000, Some(100_000))),
        ] {
            let generation = state.playback_generation;
            let binding = state.identified_playback.clone();
            let started = Instant::now();
            let after = EventSequence::new(3);
            state.dragging = true;
            state.seeking = true;
            state.seek_started_time = Some(started);
            state.channel_seek_after = Some(after);
            state.last_valid_position = 99.0;
            state.last_seek_position = Some(99.0);
            state.pending_seek_position = Some(99.0);
            state.test_snapshot.as_mut().unwrap().state =
                PlaybackState::Seeking;
            let mut ui = TestUi::default();
            for message in [
                PlayerMessage::SeekDragCancelled,
                PlayerMessage::SeekRelease,
                PlayerMessage::ProgressHeartbeat,
            ] {
                assert!(record_update(&mut state, &mut ui, message).is_empty());
            }
            assert!(!state.dragging);
            assert!(state.seeking);
            assert_eq!(state.seek_started_time, Some(started));
            assert_eq!(state.channel_seek_after, Some(after));
            assert_eq!(state.identified_playback, binding);
            assert_eq!(state.playback_generation, generation);
            assert_eq!(state.last_valid_position, 42.0);
            let mut observed = state.test_snapshot.clone().unwrap();
            for (sequence, event) in [
                (
                    4,
                    PlaybackEvent::SeekCompleted {
                        position: Duration::from_secs(60),
                    },
                ),
                (5, PlaybackEvent::StateChanged(PlaybackState::Playing)),
            ] {
                reduce_event(
                    &mut observed,
                    PlaybackEventEnvelope {
                        generation,
                        sequence: EventSequence::new(sequence),
                        event,
                    },
                );
            }
            state.test_snapshot = Some(observed.clone());
            apply_snapshot_to_domain(&mut state, &observed);
            let records = record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat,
            );
            assert!(
                matches!(records.as_slice(), [RecordedMessage::Ordinary(request)] if request.position_ms == 60_000)
                    || matches!(records.as_slice(), [RecordedMessage::Personal(PersonalChannelCommand::Checkpoint { observation })] if observation.position_ms == 60_000)
            );
            assert!(!state.seeking);
            assert_eq!(state.identified_playback, binding);
        }
    }

    #[test]
    fn seek_drag_capture_release_without_backend_cleans_up_and_is_idempotent() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_personal_state(m1_snapshot(42_000, Some(100_000)));
        state.dragging = true;
        state.last_seek_position = Some(99.0);
        state.pending_seek_position = Some(99.0);
        state.current_media_id = None;
        state.channel_seek_after = Some(crate::contract::EventSequence::new(2));
        let fence = state.channel_seek_after;
        let binding = state.identified_playback.clone();
        let mut ui = TestUi::default();
        for _ in 0..2 {
            assert!(
                record_update(&mut state, &mut ui, PlayerMessage::SeekRelease)
                    .is_empty()
            );
            assert!(!state.dragging);
            assert_eq!(state.pending_seek_position, None);
            assert_eq!(state.last_seek_position, None);
            assert_eq!(state.channel_seek_after, fence);
            assert_eq!(state.identified_playback, binding);
        }
    }

    #[test]
    fn seek_drag_capture_cancel_does_not_restore_a_stale_snapshot() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let snapshot = m1_snapshot(99_000, Some(100_000));
        let mut state = PlayerDomainState {
            playback_generation: crate::contract::SessionGeneration::new(
                snapshot.generation.get() + 1,
            ),
            test_snapshot: Some(snapshot),
            dragging: true,
            last_valid_position: 12.0,
            pending_seek_position: Some(99.0),
            ..Default::default()
        };
        let mut ui = TestUi::default();
        assert!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::SeekDragCancelled
            )
            .is_empty()
        );
        assert!(!state.dragging);
        assert_eq!(state.last_valid_position, 12.0);
        assert_eq!(state.pending_seek_position, None);
    }

    #[test]
    fn seek_drag_capture_late_cancel_after_commit_preserves_normal_seek() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(42_000, Some(100_000)));
        let binding = state.identified_playback.clone();
        let started = Instant::now();
        let fence = crate::contract::EventSequence::new(2);
        // Normal release has consumed the final target and issued its seek.
        // The copied backend position is still older than that requested target.
        state.dragging = false;
        state.last_valid_position = 99.0;
        state.seeking = true;
        state.seek_started_time = Some(started);
        state.channel_seek_after = Some(fence);
        state.test_snapshot.as_mut().unwrap().state = PlaybackState::Seeking;
        let mut ui = TestUi::default();
        for message in [
            PlayerMessage::SeekDragCancelled,
            PlayerMessage::SeekRelease,
            PlayerMessage::SeekDragCancelled,
            PlayerMessage::SeekRelease,
        ] {
            assert!(record_update(&mut state, &mut ui, message).is_empty());
            assert!(!state.dragging);
            assert_eq!(state.last_valid_position, 99.0);
            assert_eq!(state.pending_seek_position, None);
            assert_eq!(state.last_seek_position, None);
            assert!(state.seeking);
            assert_eq!(state.seek_started_time, Some(started));
            assert_eq!(state.channel_seek_after, Some(fence));
            assert_eq!(state.identified_playback, binding);
        }
    }

    #[test]
    fn m1_personal_threshold_skip_is_one_noncompleting_command() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_personal_state(m1_snapshot(95_000, Some(100_000)));
        let mut ui = TestUi::default();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::ProgressHeartbeat,
        );
        assert!(
            matches!(records.as_slice(), [RecordedMessage::Personal(PersonalChannelCommand::Checkpoint { observation })] if observation.position_ms == 95_000)
        );
        let before = state.identified_playback.clone();
        let records =
            record_update(&mut state, &mut ui, PlayerMessage::NextEpisode);
        assert!(
            matches!(records.as_slice(), [RecordedMessage::Personal(PersonalChannelCommand::SkipTurn { observation: Some(observation), .. })] if observation.position_ms == 95_000)
        );
        assert_eq!(state.identified_playback, before);
        assert!(state.channel_suspended);
        assert!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat
            )
            .is_empty()
        );
    }

    #[test]
    fn channel_truncated_stream_cannot_advance_or_publish_eof() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut ui = TestUi::default();
        for personal in [true, false] {
            // A late interruption inside both the watched and saved-resume
            // thresholds must still leave the same delivery available.
            let mut snapshot = m1_snapshot(1_784_000, Some(1_800_000));
            let mut state = m1_personal_state(snapshot.clone());
            if !personal {
                state.identified_playback = None;
            }
            let original = state.playback_context.clone();
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(EndReason::Eof);
            snapshot.last_sequence =
                Some(crate::contract::EventSequence::new(4));
            RECORDS.lock().unwrap().clear();
            for _ in 0..2 {
                drop(handle_synchronized_terminal::<RecordingPort>(
                    &mut state, &mut ui, &snapshot,
                ));
            }
            let records = std::mem::take(&mut *RECORDS.lock().unwrap());
            assert_eq!(state.playback_context, original);
            assert!(matches!(&original, PlaybackContext::Channel(ticket)
                if state.interrupted_channel_directive == Some(ticket.directive_id)));
            assert!(state.pending_eof.is_none());
            assert!(!state.admits_playback_end(
                state.playback_attempt,
                snapshot.generation,
                4
            ));
            if personal {
                assert!(matches!(records.as_slice(),
                    [RecordedMessage::Personal(PersonalChannelCommand::LoadFailed { ticket })]
                    if Some(IdentifiedPlaybackBinding::PersonalChannel(ticket.clone())) == state.identified_playback));
            } else {
                assert!(matches!(records.as_slice(),
                    [RecordedMessage::Channel(ChannelCommand::Observation(sample))]
                    if sample.kind == ChannelObservationKind::LoadFailed
                        && PlaybackContext::Channel(sample.ticket.clone()) == original));
            }
        }
    }

    #[test]
    fn channel_last_frame_tolerance_does_not_create_or_suppress_an_end() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut ui = TestUi::default();
        for duration in [None, Some(1_800_000)] {
            let mut snapshot = m1_snapshot(1_799_850, duration);
            let mut state = m1_personal_state(snapshot.clone());
            assert!(
                handle_synchronized_terminal::<RecordingPort>(
                    &mut state, &mut ui, &snapshot
                )
                .is_none()
            );
            assert!(state.pending_eof.is_none());
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(EndReason::Eof);
            snapshot.last_sequence =
                Some(crate::contract::EventSequence::new(4));
            drop(handle_synchronized_terminal::<RecordingPort>(
                &mut state, &mut ui, &snapshot,
            ));
            assert!(state.admits_playback_end(
                state.playback_attempt,
                snapshot.generation,
                4
            ));
        }
        RECORDS.lock().unwrap().clear();
    }

    #[test]
    fn m1_personal_eof_advances_once_and_retry_keeps_viewing() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_personal_state(m1_snapshot(95_000, None));
        let before = state.identified_playback.clone();
        let mut ui = TestUi::default();
        let snapshot = state.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(4));
        let terminal = snapshot.clone();
        drop(handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &terminal,
        ));
        let event = PlayerMessage::PlaybackEnded {
            attempt: state.playback_attempt,
            generation: state.playback_generation,
            sequence: 4,
        };
        let records = record_update(&mut state, &mut ui, event.clone());
        assert!(
            matches!(records.as_slice(), [RecordedMessage::Personal(PersonalChannelCommand::CompleteItem { observation, .. })] if observation.duration_ms.is_none())
        );
        assert!(record_update(&mut state, &mut ui, event).is_empty());
        let records = record_update(&mut state, &mut ui, PlayerMessage::Reload);
        assert!(matches!(
            records.as_slice(),
            [RecordedMessage::Personal(
                PersonalChannelCommand::RetryCurrent { .. }
            )]
        ));
        assert_eq!(state.identified_playback, before);
    }

    #[test]
    fn ordinary_paused_preroll_cannot_publish_a_new_resume() {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let mut snap = m1_snapshot(48_000, Some(120_000));
        snap.state = PlaybackState::Paused;
        snap.first_playing_position = None;
        let mut state = m1_ordinary_state(snap.clone());
        for terminal in [
            OrdinaryViewingTerminal::Heartbeat,
            OrdinaryViewingTerminal::Stop,
        ] {
            assert!(
                capture_ordinary_snapshot(&mut state, &snap, terminal)
                    .is_none()
            );
        }
        let generation = snap.generation;
        for (seq, event) in [
            (4, PlaybackEvent::StateChanged(PlaybackState::Playing)),
            (
                5,
                PlaybackEvent::PositionChanged(Duration::from_millis(48_200)),
            ),
            (6, PlaybackEvent::StateChanged(PlaybackState::Paused)),
        ] {
            reduce_event(
                &mut snap,
                PlaybackEventEnvelope {
                    generation,
                    sequence: EventSequence::new(seq),
                    event,
                },
            );
        }
        let first = capture_ordinary_snapshot(
            &mut state,
            &snap,
            OrdinaryViewingTerminal::Heartbeat,
        )
        .unwrap();
        assert_eq!((first.position_ms, first.event_sequence), (48_200, 5));
    }

    #[test]
    fn m1_ordinary_zero_unknown_duration_is_captured_and_survives_reset_retry()
    {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(0, None));
        state.last_valid_position = 999.0;
        let mut ui = TestUi::default();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::ProgressHeartbeat,
        );
        let [RecordedMessage::Ordinary(request)] = records.as_slice() else {
            panic!("typed actual observation required: {records:?}");
        };
        let request = request.clone();
        assert_eq!(request.position_ms, 0);
        assert_eq!(request.duration_ms, None);
        let records =
            record_update(&mut state, &mut ui, PlayerMessage::ResetAfterStop);
        assert!(
            !records
                .iter()
                .any(|r| matches!(r, RecordedMessage::Progress(..)))
        );
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::RetryOrdinaryViewingObservation {
                delivery_id: request.binding.delivery_id,
            },
        );
        assert_eq!(records, vec![RecordedMessage::Ordinary(request.clone())]);
        let mut receipt = m1_receipt(&request, false);
        receipt.command_id = uuid::Uuid::new_v4();
        assert!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::OrdinaryViewingAcknowledged {
                    request: request.clone(),
                    receipt
                }
            )
            .is_empty()
        );
        assert_eq!(
            state.ordinary_observations[&request.binding.delivery_id].pending(),
            Some(&request)
        );
    }

    #[test]
    fn m1_ordinary_heartbeat_then_eof_serializes_revisions_without_recount_identity()
     {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(95_000, Some(100_000)));
        let mut ui = TestUi::default();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::ProgressHeartbeat,
        );
        let [RecordedMessage::Ordinary(first)] = records.as_slice() else {
            panic!("missing heartbeat");
        };
        let first = first.clone();
        let snapshot = state.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(4));
        let snapshot = snapshot.clone();
        drop(ordinary_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Eof,
        ));
        state.reset();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::OrdinaryViewingAcknowledged {
                request: first.clone(),
                receipt: m1_receipt(&first, false),
            },
        );
        let [RecordedMessage::Ordinary(eof)] = records.as_slice() else {
            panic!("EOF must follow receipt: {records:?}");
        };
        assert_eq!(eof.terminal, OrdinaryViewingTerminal::Eof);
        assert_eq!(eof.binding.viewing_id, first.binding.viewing_id);
        assert_eq!(
            eof.expected_viewing_revision,
            first.expected_viewing_revision + 1
        );
        assert_ne!(eof.command_id, first.command_id);
        assert_eq!(eof.binding, first.binding);
        assert!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::OrdinaryViewingAcknowledged {
                    request: first.clone(),
                    receipt: m1_receipt(&first, false)
                }
            )
            .is_empty()
        );
        assert_eq!(
            state.ordinary_observations[&first.binding.delivery_id].pending(),
            Some(eof)
        );
    }

    #[test]
    fn ordinary_seek_without_dispatch_preserves_the_previous_fence() {
        use crate::contract::EventSequence;
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(0, Some(100_000)));
        let mut ui = TestUi::default();
        // The test decoder has a position but cannot dispatch commands.
        for previous in [None, Some(EventSequence::new(1))] {
            state.channel_seek_after = previous;
            for message in [
                PlayerMessage::SeekRelative(-10.0),
                PlayerMessage::SeekRelativeWithoutControls(0.0),
                PlayerMessage::SeekTo(Duration::from_secs(30)),
            ] {
                record_update(&mut state, &mut ui, message);
                assert_eq!(state.channel_seek_after, previous);
            }
        }
    }

    #[test]
    fn ordinary_rejection_releases_only_the_matching_seek_for_reports() {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        for terminal in [
            OrdinaryViewingTerminal::Heartbeat,
            OrdinaryViewingTerminal::Stop,
        ] {
            let mut snapshot = m1_snapshot(10_000, Some(100_000));
            let mut state = m1_ordinary_state(snapshot.clone());
            let generation = snapshot.generation;
            let event = |sequence, event| PlaybackEventEnvelope {
                generation,
                sequence: EventSequence::new(sequence),
                event,
            };
            let after = EventSequence::new(3);
            state.channel_seek_after = Some(after);
            snapshot.last_rejected_seek = Some(EventSequence::new(2));
            apply_snapshot_to_domain(&mut state, &snapshot);
            assert_eq!(state.channel_seek_after, Some(after));
            reduce_event(&mut snapshot, event(4, PlaybackEvent::SeekRejected));
            let mut other = snapshot.clone();
            other.generation = crate::contract::SessionGeneration::new(8);
            apply_snapshot_to_domain(&mut state, &other);
            assert_eq!(state.channel_seek_after, Some(after));
            reduce_event(
                &mut snapshot,
                event(
                    5,
                    PlaybackEvent::PositionChanged(Duration::from_millis(
                        10_100,
                    )),
                ),
            );
            if terminal == OrdinaryViewingTerminal::Heartbeat {
                apply_snapshot_to_domain(&mut state, &snapshot);
                assert!(state.channel_seek_after.is_none());
            }
            // Stop can receive the rejection and new frame in one drain.
            RECORDS.lock().unwrap().clear();
            drop(ordinary_snapshot_task::<RecordingPort>(
                &mut state, &snapshot, terminal,
            ));
            assert!(state.channel_seek_after.is_none());
            assert!(matches!(RECORDS.lock().unwrap().as_slice(),
                [RecordedMessage::Ordinary(request)] if request.terminal == terminal
                && request.position_ms == 10_100 && request.event_sequence == 5));
            state.channel_seek_after = Some(EventSequence::new(5));
            apply_snapshot_to_domain(&mut state, &snapshot);
            assert!(!state.ordinary_seek_confirmed(&snapshot));
        }
        RECORDS.lock().unwrap().clear();
    }

    #[test]
    fn ordinary_stop_after_quality_change_keeps_the_last_confirmed_position() {
        use crate::contract::{
            EventSequence, FilmReload, PlaybackEvent, PlaybackEventEnvelope,
            reduce_event,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        for seek_landed_before_reload in [true, false] {
            RECORDS.lock().unwrap().clear();
            let mut snapshot = m1_snapshot(10_000, Some(100_000));
            let mut state = m1_ordinary_state(snapshot.clone());
            let generation = snapshot.generation;
            let event = |sequence, event| PlaybackEventEnvelope {
                generation,
                sequence: EventSequence::new(sequence),
                event,
            };
            state.channel_seek_after = Some(EventSequence::new(3));
            if seek_landed_before_reload {
                reduce_event(
                    &mut snapshot,
                    event(
                        4,
                        PlaybackEvent::SeekCompleted {
                            position: Duration::from_secs(70),
                        },
                    ),
                );
                apply_snapshot_to_domain(&mut state, &snapshot);
                assert!(state.channel_seek_after.is_none());
            }
            reduce_event(
                &mut snapshot,
                event(5, PlaybackEvent::StateChanged(PlaybackState::Loading)),
            );
            snapshot.film_reload =
                Some(FilmReload::Pending(EventSequence::new(5)));
            reduce_event(
                &mut snapshot,
                event(
                    6,
                    PlaybackEvent::PositionChanged(Duration::from_secs(70)),
                ),
            );
            reduce_event(
                &mut snapshot,
                event(7, PlaybackEvent::StateChanged(PlaybackState::Playing)),
            );
            apply_snapshot_to_domain(&mut state, &snapshot);
            drop(ordinary_snapshot_task::<RecordingPort>(
                &mut state,
                &snapshot,
                OrdinaryViewingTerminal::Heartbeat,
            ));
            assert!(
                RECORDS.lock().unwrap().is_empty(),
                "startup cursor was not a frame"
            );
            assert_eq!(
                state.channel_seek_after.is_none(),
                seek_landed_before_reload
            );

            reduce_event(
                &mut snapshot,
                event(
                    8,
                    PlaybackEvent::PositionChanged(Duration::from_secs(71)),
                ),
            );
            snapshot.film_reload =
                Some(FilmReload::Confirmed(EventSequence::new(5)));
            apply_snapshot_to_domain(&mut state, &snapshot);
            assert!(state.channel_seek_after.is_none());
            reduce_event(
                &mut snapshot,
                event(
                    9,
                    PlaybackEvent::PositionChanged(Duration::from_secs(96)),
                ),
            );
            drop(ordinary_snapshot_task::<RecordingPort>(
                &mut state,
                &snapshot,
                OrdinaryViewingTerminal::Stop,
            ));
            assert!(
                matches!(RECORDS.lock().unwrap().as_slice(), [RecordedMessage::Ordinary(request)]
                if request.position_ms == 96_000 && request.event_sequence == 9)
            );
            // The same witness cannot release a later seek in this source.
            state.channel_seek_after = Some(EventSequence::new(8));
            apply_snapshot_to_domain(&mut state, &snapshot);
            assert!(!state.ordinary_seek_confirmed(&snapshot));
        }
        RECORDS.lock().unwrap().clear();
    }

    #[test]
    fn m1_ordinary_seek_requires_new_actual_correlated_position_and_generation()
    {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(10_000, Some(100_000)));
        state.channel_seek_after = Some(EventSequence::new(3));
        let mut snapshot = state.test_snapshot.clone().unwrap();
        RECORDS.lock().unwrap().clear();
        drop(ordinary_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Heartbeat,
        ));
        assert!(RECORDS.lock().unwrap().is_empty());
        let generation = snapshot.generation;
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation,
                sequence: EventSequence::new(4),
                event: PlaybackEvent::SeekCompleted {
                    position: Duration::from_secs(96),
                },
            },
        );
        drop(ordinary_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Heartbeat,
        ));
        assert!(
            matches!(RECORDS.lock().unwrap().as_slice(), [RecordedMessage::Ordinary(request)] if request.position_ms == 96_000 && request.event_sequence == 4)
        );
        RECORDS.lock().unwrap().clear();
        snapshot.generation = crate::contract::SessionGeneration::new(6);
        drop(ordinary_snapshot_task::<RecordingPort>(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Heartbeat,
        ));
        assert!(RECORDS.lock().unwrap().is_empty());
    }
    #[test]
    fn m1_stop_reuses_confirmed_sample_without_minting_sequence() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(96_000, Some(100_000)));
        let mut ui = TestUi::default();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::ProgressHeartbeat,
        );
        let [RecordedMessage::Ordinary(heartbeat)] = records.as_slice() else {
            panic!("missing heartbeat");
        };
        let heartbeat = heartbeat.clone();
        // No subsequent PositionChanged event: Stop must retain the real sequence.
        let records = record_update(&mut state, &mut ui, PlayerMessage::Stop);
        assert!(!records.iter().any(|r| matches!(
            r,
            RecordedMessage::Ordinary(_) | RecordedMessage::Progress(..)
        )));
        assert!(state.playback_snapshot().is_none());
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::OrdinaryViewingAcknowledged {
                request: heartbeat.clone(),
                receipt: m1_receipt(&heartbeat, false),
            },
        );
        let [RecordedMessage::Ordinary(stop)] = records.as_slice() else {
            panic!("Stop must follow heartbeat receipt: {records:?}");
        };
        let stop = stop.clone();
        assert_eq!(stop.terminal, OrdinaryViewingTerminal::Stop);
        assert_eq!(stop.event_sequence, heartbeat.event_sequence);
        assert_eq!(
            stop.local_engine_generation,
            heartbeat.local_engine_generation
        );
        assert_eq!(stop.position_ms, 96_000);
        assert_ne!(stop.command_id, heartbeat.command_id);
        assert_eq!(stop.binding.viewing_id, heartbeat.binding.viewing_id);
        let mut receipt = m1_receipt(&stop, true);
        receipt.completion_applied = false;
        record_update(
            &mut state,
            &mut ui,
            PlayerMessage::OrdinaryViewingAcknowledged {
                request: stop.clone(),
                receipt,
            },
        );
        assert!(
            !state
                .ordinary_observations
                .contains_key(&stop.binding.delivery_id)
        );
    }
    #[test]
    fn m1_loading_resume_position_cannot_be_reported_as_confirmed_progress() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut snapshot = m1_snapshot(96_000, Some(100_000));
        snapshot.state = PlaybackState::Loading;
        let mut state = m1_ordinary_state(snapshot);
        let mut ui = TestUi::default();
        assert!(
            record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat
            )
            .is_empty()
        );
    }
    #[test]
    fn ordinary_eof_after_an_unconfirmed_seek_preserves_the_actual_sample() {
        use crate::contract::{
            EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
        };
        let _serial = RECORDING_TEST.lock().unwrap();
        let target = Duration::from_secs(96);
        for event in [
            PlaybackEvent::SeekPreviewed { position: target },
            PlaybackEvent::PositionChanged(target),
        ] {
            let mut snapshot = m1_snapshot(10_000, Some(100_000));
            let mut state = m1_ordinary_state(snapshot.clone());
            let mut ui = TestUi::default();
            let records = record_update(
                &mut state,
                &mut ui,
                PlayerMessage::ProgressHeartbeat,
            );
            let [RecordedMessage::Ordinary(first)] = records.as_slice() else {
                panic!("missing actual sample");
            };
            state.channel_seek_after = snapshot.last_sequence;
            let generation = snapshot.generation;
            for (sequence, event) in
                [(4, event), (5, PlaybackEvent::Ended(EndReason::Eof))]
            {
                reduce_event(
                    &mut snapshot,
                    PlaybackEventEnvelope {
                        generation,
                        sequence: EventSequence::new(sequence),
                        event,
                    },
                );
            }
            drop(ordinary_snapshot_task::<RecordingPort>(
                &mut state,
                &snapshot,
                OrdinaryViewingTerminal::Eof,
            ));
            state.reset();
            let records = record_update(
                &mut state,
                &mut ui,
                PlayerMessage::OrdinaryViewingAcknowledged {
                    request: first.clone(),
                    receipt: m1_receipt(first, false),
                },
            );
            let [RecordedMessage::Ordinary(eof)] = records.as_slice() else {
                panic!("missing EOF after heartbeat receipt");
            };
            assert_eq!(eof.terminal, OrdinaryViewingTerminal::Eof);
            assert_eq!(eof.event_sequence, 5);
            assert_eq!(eof.local_engine_generation, generation.get());
            assert_eq!(eof.position_ms, 10_000);
            assert_eq!(eof.duration_ms, Some(100_000));
        }
    }

    #[test]
    fn ordinary_eof_never_invents_or_borrows_a_missing_position() {
        use crate::contract::{EventSequence, SessionGeneration};
        let _serial = RECORDING_TEST.lock().unwrap();
        for older_decoder in [false, true] {
            let mut snapshot = m1_snapshot(10_000, Some(100_000));
            let mut state = m1_ordinary_state(snapshot.clone());
            RECORDS.lock().unwrap().clear();
            if older_decoder {
                drop(ordinary_snapshot_task::<RecordingPort>(
                    &mut state,
                    &snapshot,
                    OrdinaryViewingTerminal::Heartbeat,
                ));
                snapshot.generation = SessionGeneration::new(8);
                state.playback_generation = snapshot.generation;
            }
            snapshot.position = Duration::from_secs(96);
            snapshot.last_position_sequence = None;
            snapshot.last_sequence = Some(EventSequence::new(5));
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(EndReason::Eof);
            drop(ordinary_snapshot_task::<RecordingPort>(
                &mut state,
                &snapshot,
                OrdinaryViewingTerminal::Eof,
            ));
            let queue = state.ordinary_observations.values().next().unwrap();
            assert_eq!(
                queue.last_sample().map(|s| s.terminal),
                older_decoder.then_some(OrdinaryViewingTerminal::Heartbeat),
            );
        }
        RECORDS.lock().unwrap().clear();
    }

    #[test]
    fn shutdown_prioritizes_latest_position_after_immutable_heartbeat() {
        let mut snapshot = m1_snapshot(95_000, Some(100_000));
        let mut state = m1_ordinary_state(snapshot.clone());
        let first = capture_ordinary_snapshot(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Heartbeat,
        )
        .unwrap();
        snapshot.position = Duration::from_secs(98);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(4));
        snapshot.last_position_sequence = snapshot.last_sequence;
        assert!(
            capture_ordinary_snapshot(
                &mut state,
                &snapshot,
                OrdinaryViewingTerminal::Heartbeat,
            )
            .is_none()
        );
        // A rewind reached the decoder after the last heartbeat. Ignore both
        // the unsent sample and any newer, unobserved UI position.
        snapshot.position = Duration::from_millis(72_430);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(5));
        snapshot.last_position_sequence = snapshot.last_sequence;
        state.test_snapshot = Some(snapshot);
        state.last_valid_position = 99.0;
        let mut queue =
            ordinary_shutdown_queue(&mut state, &first.binding).unwrap();
        assert_eq!(queue.dispatch().as_ref(), Some(&first));
        assert!(queue.acknowledge(&first, &m1_receipt(&first, false)));
        let stop = queue.dispatch().unwrap();
        assert_eq!(stop.terminal, OrdinaryViewingTerminal::Stop);
        assert_eq!(stop.position_ms, 72_430);
        assert_eq!(stop.event_sequence, 5);
        assert_eq!(
            stop.expected_viewing_revision,
            first.expected_viewing_revision + 1
        );
        assert!(queue.acknowledge(&stop, &m1_receipt(&stop, true)));
        assert!(queue.dispatch().is_none());
    }

    #[test]
    fn shutdown_preserves_actual_eof_across_reset() {
        let mut snapshot = m1_snapshot(99_940, Some(100_000));
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(4));
        let mut state = m1_ordinary_state(snapshot);
        let binding = state
            .ordinary_observations
            .values()
            .next()
            .unwrap()
            .binding()
            .clone();
        let eof = ordinary_shutdown_queue(&mut state, &binding)
            .unwrap()
            .dispatch()
            .unwrap();
        assert_eq!(eof.terminal, OrdinaryViewingTerminal::Eof);
        assert_eq!(eof.position_ms, 99_940);
        assert_eq!(eof.event_sequence, 4);
        state.reset();
        assert_eq!(
            ordinary_shutdown_queue(&mut state, &binding)
                .unwrap()
                .dispatch(),
            Some(eof)
        );
    }

    #[test]
    fn shutdown_does_not_turn_an_unconfirmed_seek_into_progress() {
        let mut snapshot = m1_snapshot(10_000, Some(100_000));
        let mut state = m1_ordinary_state(snapshot.clone());
        let first = capture_ordinary_snapshot(
            &mut state,
            &snapshot,
            OrdinaryViewingTerminal::Heartbeat,
        )
        .unwrap();
        let queue = state
            .ordinary_observations
            .get_mut(&first.binding.delivery_id)
            .unwrap();
        assert!(queue.acknowledge(&first, &m1_receipt(&first, false)));
        snapshot.state = PlaybackState::Seeking;
        snapshot.position = Duration::from_secs(96);
        snapshot.last_sequence = Some(crate::contract::EventSequence::new(4));
        snapshot.last_position_sequence = snapshot.last_sequence;
        state.test_snapshot = Some(snapshot.clone());
        let stop = ordinary_shutdown_queue(&mut state, &first.binding)
            .unwrap()
            .dispatch()
            .unwrap();
        assert_eq!(stop.terminal, OrdinaryViewingTerminal::Stop);
        assert_eq!(stop.position_ms, 10_000);
        assert_eq!(stop.event_sequence, first.event_sequence);
        let mut fresh = m1_ordinary_state(snapshot);
        let binding = fresh
            .ordinary_observations
            .values()
            .next()
            .unwrap()
            .binding()
            .clone();
        assert!(ordinary_shutdown_queue(&mut fresh, &binding).is_none());
        assert!(ordinary_shutdown_queue(&mut fresh, &first.binding).is_none());
    }

    #[test]
    fn m1_stop_during_unconfirmed_seek_uses_last_actual_sample() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(10_000, Some(100_000)));
        let mut ui = TestUi::default();
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::ProgressHeartbeat,
        );
        let [RecordedMessage::Ordinary(first)] = records.as_slice() else {
            panic!("missing actual sample");
        };
        let first = first.clone();
        state.channel_seek_after = Some(crate::contract::EventSequence::new(3));
        state.last_valid_position = 96.0;
        let snapshot = state.test_snapshot.as_mut().unwrap();
        snapshot.state = PlaybackState::Seeking;
        snapshot.position = Duration::from_secs(96);
        snapshot.last_position_sequence =
            Some(crate::contract::EventSequence::new(4));
        snapshot.last_sequence = snapshot.last_position_sequence;
        record_update(&mut state, &mut ui, PlayerMessage::Stop);
        let records = record_update(
            &mut state,
            &mut ui,
            PlayerMessage::OrdinaryViewingAcknowledged {
                request: first.clone(),
                receipt: m1_receipt(&first, false),
            },
        );
        let [RecordedMessage::Ordinary(stop)] = records.as_slice() else {
            panic!("missing confirmed closure: {records:?}");
        };
        assert_eq!(stop.terminal, OrdinaryViewingTerminal::Stop);
        assert_eq!(stop.position_ms, 10_000);
        assert_eq!(stop.event_sequence, first.event_sequence);
    }
    #[test]
    fn m1_ordinary_reload_requires_new_ack_without_minting_a_viewing() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = m1_ordinary_state(m1_snapshot(10_000, Some(100_000)));
        let before = state.identified_playback.clone();
        let generation = state.playback_generation;
        let mut ui = TestUi::default();
        let records = record_update(&mut state, &mut ui, PlayerMessage::Reload);
        assert!(
            matches!(records.as_slice(), [RecordedMessage::Ordinary(_), RecordedMessage::Recovery(binding)] if before == Some(IdentifiedPlaybackBinding::Ordinary(binding.clone())))
        );
        assert_eq!(state.identified_playback, before);
        assert_eq!(state.playback_generation, generation);
        assert!(state.playback_snapshot().is_none());
        assert!(state.ordinary_recovery_pending);
        assert_eq!(state.pending_resume_position, Some(10.0));
        assert!(
            record_update(&mut state, &mut ui, PlayerMessage::Reload)
                .is_empty()
        );
    }

    /// A film from Aunt Olive that broke off. The server has offered another
    /// one with this sentence.
    async fn broken_off(sentence: &str) -> PlaybackSource {
        use crate::film::tests as server;
        let api = TestApiService::new("https://ferrex.example");
        let plays = server::plays(None, serde_json::json!([]));
        let answer = server::among(Some(server::OLIVE), plays);
        let source = server::opened(&api, answer).await.unwrap();
        api.show_film([Some(server::says(503, Some("internal")))]);
        api.answer_film_requests([server::offers(server::BOB, sentence)]);
        let verdict = server::settled(&source, film::Doubt::Failed).await;
        assert_eq!(verdict, film::Verdict::GiveUp(Some(sentence.into())));
        source
    }

    #[tokio::test]
    async fn whoever_agrees_to_an_offer_goes_on_at_the_same_place() {
        let mut state = m1_ordinary_state(m1_snapshot(10_000, Some(100_000)));
        let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
            state.identified_playback.clone()
        else {
            unreachable!()
        };
        let media = MediaFile {
            id: Uuid::new_v4(),
            media_id: binding.media_id,
            path: "/films/film.mkv".into(),
            filename: "film.mkv".into(),
            size: 1,
            discovered_at: Default::default(),
            created_at: Default::default(),
            media_file_metadata: None,
            library_id: ferrex_core::player_prelude::LibraryId::new(),
        };
        state.current_media = Some(media.clone());
        let sentence = "Nothing comes from Aunt Olive right now. Uncle Bob \
                        has it in 720p.";
        state.set_playback_source(broken_off(sentence).await);
        let mut snapshot = m1_snapshot(10_000, Some(100_000));
        snapshot.state = PlaybackState::Failed;
        snapshot.last_error = Some(crate::contract::PlaybackError::new(
            crate::contract::PlaybackErrorKind::UnsupportedMedia,
            sentence,
        ));
        let label = |state: &PlayerDomainState| {
            state.offer().map(crate::state::Offer::label)
        };

        let _serial = RECORDING_TEST.lock().unwrap();
        let mut ui = TestUi::default();
        drop(handle_synchronized_terminal::<RecordingPort>(
            &mut state, &mut ui, &snapshot,
        ));
        assert_eq!(ui.error.as_deref(), Some(sentence));
        assert_eq!(label(&state).as_deref(), Some("Play from Uncle Bob"));

        // Others keep step with this screen.
        state.in_step = true;
        assert_eq!(label(&state), None);
        let attempt = state.playback_attempt;
        let agree = PlayerMessage::PlayOffer;
        assert!(record_update(&mut state, &mut ui, agree.clone()).is_empty());
        assert_eq!(state.playback_attempt, attempt);
        state.in_step = false;

        // The viewing goes on once the server knows, and then from there.
        let records = record_update(&mut state, &mut ui, agree);
        let [RecordedMessage::Recovery(asked)] = records.as_slice() else {
            panic!("{records:?}");
        };
        assert_eq!((asked, ui.error.as_ref()), (&binding, None));
        assert_eq!(label(&state), None);
        let binding = crate::channel_mode::OrdinaryViewingBinding {
            delivery_id: Uuid::new_v4(),
            revision: binding.revision + 1,
            ..binding
        };
        record_update(
            &mut state,
            &mut ui,
            PlayerMessage::PlayIdentifiedOrdinary { binding, media },
        );
        assert!(state.is_resolving_stream_url);
        assert_eq!(state.pending_resume_position, Some(10.0));
        assert_eq!(state.pending_pick, None, "it went along");
    }

    #[tokio::test]
    async fn sources_are_for_a_screen_that_plays_alone() {
        use crate::film::tests::{FILM, OLIVE, among, opened, plays, weighs};
        let api = TestApiService::new("https://ferrex.example");
        let mut state = PlayerDomainState::default();
        assert_eq!(state.film_choice(), None);
        let answer = among(Some(FILM), plays(None, serde_json::json!([])));
        state.set_playback_source(opened(&api, answer).await.unwrap());
        assert_eq!(state.film_choice(), Some("Source"));
        assert_eq!(state.sources().len(), 3);
        state.is_hdr_content = true;
        assert!(state.plays_own_file() && state.is_hdr());
        state.in_step = true;
        assert!(state.sources().is_empty());
        assert_eq!(state.film_choice(), None);
        state.in_step = false;
        state.watch_together(true);
        assert_eq!(state.film_choice(), None);
        state.watch_together(false);
        assert_eq!(state.film_choice(), Some("Source"));
        state.in_step = true;

        // The qualities are there as before.
        let answer = weighs(Some("a"), 12_000_000, 2_500_000);
        let answer = among(Some(OLIVE), answer);
        state.set_playback_source(opened(&api, answer).await.unwrap());
        assert_eq!(state.film_choice(), Some("Quality"));
        state.in_step = false;
        assert_eq!(state.film_choice(), Some("Quality and source"));
        assert!(!state.plays_own_file() && !state.is_hdr());

        let _serial = RECORDING_TEST.lock().unwrap();
        state.show_quality_scale = true;
        let pick = PlayerMessage::SourceSelected(FILM.into());
        record_update(&mut state, &mut TestUi::default(), pick);
        assert!(!state.menu_is_open());
    }

    #[test]
    fn missing_compositor_keeps_the_startup_error_on_the_current_attempt() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut state = PlayerDomainState {
            current_media_id: Some(MediaID::Movie(MovieID::new_uuid())),
            ..Default::default()
        };
        let attempt = state.begin_playback_attempt().unwrap();
        let mut ui = TestUi::default();
        record_update(
            &mut state,
            &mut ui,
            PlayerMessage::SetStreamSource(PlaybackSource::new(
                "file:///test.mkv".parse().unwrap(),
            )),
        );
        let generation = state.playback_generation;
        let error = ui.error.clone().expect("an error was displayed");
        assert!(error.contains("embedded mpv playback"));
        record_update(
            &mut state,
            &mut ui,
            PlayerMessage::VideoLoadCompleted {
                attempt,
                generation,
                success: false,
            },
        );
        assert_eq!(ui.error, Some(error));
        assert!(state.video_opt.is_none());
        assert!(!state.is_loading_video);
    }

    #[test]
    fn embedded_runtime_failure_stops_and_preserves_the_error() {
        let _serial = RECORDING_TEST.lock().unwrap();
        for identified in [true, false] {
            let mut snapshot = m1_snapshot(10_000, Some(100_000));
            snapshot.target = PlaybackTarget::MPV_VULKAN_COMPOSITED;
            snapshot.state = PlaybackState::Failed;
            snapshot.last_error = Some(crate::contract::PlaybackError::new(
                crate::contract::PlaybackErrorKind::BackendUnavailable,
                "render context lost",
            ));
            let mut state = m1_ordinary_state(snapshot.clone());
            state.last_valid_position = 10.0;
            state.seeking = true;
            if !identified {
                state.identified_playback = None;
            }
            let generation = state.playback_generation;
            let mut ui = TestUi::default();
            RECORDS.lock().unwrap().clear();
            drop(handle_synchronized_terminal::<RecordingPort>(
                &mut state, &mut ui, &snapshot,
            ));
            assert!(
                ui.error
                    .as_deref()
                    .is_some_and(|s| s.contains("render context lost"))
            );
            assert!(!state.ordinary_recovery_pending);
            assert!(!state.seeking);
            assert_eq!(state.last_valid_position, 0.0);
            assert_eq!(state.backend_request, BackendRequest::Auto);
            assert_eq!(state.playback_generation, generation);
            assert!(state.playback_snapshot().is_none());
            assert!(
                !RECORDS.lock().unwrap().iter().any(|record| matches!(
                    record,
                    RecordedMessage::Recovery(_)
                ))
            );
        }
    }

    #[test]
    fn explicit_ordinary_reload_resumes_from_the_observed_position() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut snapshot = m1_snapshot(40_000, Some(100_000));
        snapshot.state = PlaybackState::Failed;
        let mut state = m1_ordinary_state(snapshot.clone());
        state.pending_resume_position = Some(5.0);
        drop(request_ordinary_recovery::<RecordingPort>(&mut state));
        assert!(matches!(
            RECORDS.lock().unwrap().as_slice(),
            [.., RecordedMessage::Recovery(_)]
        ));
        assert!(state.ordinary_recovery_pending);
        assert_eq!(state.pending_resume_position, Some(40.0));
    }

    #[test]
    fn explicit_ordinary_reload_keeps_the_hint_without_a_position() {
        let _serial = RECORDING_TEST.lock().unwrap();
        let mut snapshot = m1_snapshot(0, Some(100_000));
        snapshot.state = PlaybackState::Failed;
        let mut state = m1_ordinary_state(snapshot.clone());
        state.pending_resume_position = Some(5.0);
        drop(request_ordinary_recovery::<RecordingPort>(&mut state));
        assert!(state.ordinary_recovery_pending);
        assert_eq!(state.pending_resume_position, Some(5.0));
    }

    #[test]
    fn channel_seek_is_rejected_before_dispatch_without_completion_capability()
    {
        let _guard = RECORDING_TEST.lock().unwrap();
        let mut ui = TestUi::default();
        let media = MediaID::Episode(EpisodeID::new_uuid());
        let mut state = PlayerDomainState {
            current_media_id: Some(media),
            playback_context: PlaybackContext::Channel(channel_ticket(media)),
            ..Default::default()
        };
        let mut snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            crate::contract::PlaybackCapabilities {
                seek: true,
                ..Default::default()
            },
        );
        snapshot.state = PlaybackState::Playing;
        snapshot.position = Duration::from_secs(12);
        state.test_snapshot = Some(snapshot);
        assert!(!state.channel_seek_supported());
        assert!(!state.seek_controls_enabled());
        for message in [
            PlayerMessage::SeekBarPressed,
            PlayerMessage::Seek(90.0),
            PlayerMessage::SeekRelease,
            PlayerMessage::SeekTo(Duration::from_secs(90)),
            PlayerMessage::SeekRelative(15.0),
        ] {
            assert!(record_update(&mut state, &mut ui, message).is_empty());
            assert!(state.channel_seek_after.is_none());
            assert!(!state.dragging);
            assert_eq!(
                state.playback_snapshot().unwrap().position,
                Duration::from_secs(12)
            );
        }
        state.playback_context = PlaybackContext::Ordinary;
        assert!(
            state.seek_controls_enabled(),
            "ordinary seek stays available"
        );
    }
}
