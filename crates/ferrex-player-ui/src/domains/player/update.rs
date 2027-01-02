use crate::{
    activity::{Activity, activity},
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::{
        library::series,
        media::MediaDomainState,
        player::messages::PlayerMessage,
        ui::{UIDomainState, playback_ui::PlaybackMessage, types::ViewState},
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeID, MediaID};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_playback::update::{
    Neighbor, PlaybackEpisodeNavigator, PlaybackUiShell, PlaybackUpdateContext,
    PlaybackUpdatePort, PlaybackWatchProgressPort, PlaybackWindowEvent,
};
use std::sync::Arc;

impl PlaybackUiShell for UIDomainState {
    fn is_player_view(&self) -> bool {
        matches!(self.view, ViewState::Player)
    }

    fn set_player_view(&mut self) {
        self.view = ViewState::Player;
    }

    fn set_loading_video_view(&mut self, _url: String) {
        self.view = ViewState::LoadingVideo {
            url: "<redacted>".to_string(),
        };
    }

    fn set_video_error(&mut self, message: String) {
        self.error_message = Some(message.clone());
        self.view = ViewState::failed(message);
    }

    fn clear_error(&mut self) {
        self.error_message = None;
    }
}

struct PlayerWatchProgress<'a> {
    media: &'a mut MediaDomainState,
}

impl PlaybackWatchProgressPort for PlayerWatchProgress<'_> {
    fn take_pending_resume_position(&mut self) -> Option<f32> {
        self.media.pending_resume_position.take()
    }
}

type Library = ferrex_player_repository::accessor::Accessor<
    ferrex_player_repository::accessor::ReadOnly,
>;

type EpisodeSequence = ferrex_core::api::types::catalog::EpisodeSequence;

pub(crate) fn episode_sequence(state: &State) -> Option<&Arc<EpisodeSequence>> {
    let player = &state.domains.player.state;
    if activity(state) == Activity::Party
        || !matches!(
            player.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Ordinary
        )
    {
        return None;
    }
    player.current_source.as_ref()?.episode_sequence()
}

pub(super) struct PlayerEpisodeNavigator {
    accessor: Library,
    sequence: Option<Arc<EpisodeSequence>>,
    auto_play_next: bool,
    present_ending: bool,
    /// An episode whose series could not be loaded by the time it ended.
    unknown_end: Option<EpisodeID>,
}

pub(super) fn navigator(state: &State) -> PlayerEpisodeNavigator {
    let managed = crate::domains::ui::playback_ui::orders::owns(state);
    let sequence = episode_sequence(state).cloned();
    let stop = sequence.as_ref().is_some_and(|order| {
        matches!(state.domains.player.state.current_media_id,
            Some(MediaID::Episode(id)) if order.stop_after.contains(&id.0))
    });
    PlayerEpisodeNavigator {
        accessor: state.domains.ui.state.repo_accessor.clone(),
        present_ending: super::cut::eligible(state),
        sequence,
        auto_play_next: !managed
            && !stop
            && state.domains.settings.playback.auto_play_next
            && activity(state) != Activity::Party,
        unknown_end: series::unknown_end(state),
    }
}

impl PlayerEpisodeNavigator {
    fn beside(&self, current: EpisodeID, forward: bool) -> Neighbor {
        let result = if let Some(order) = &self.sequence {
            ferrex_player_media::selectors::ticket_neighbor(
                &self.accessor,
                current,
                order,
                forward,
            )
        } else if forward {
            crate::domains::media::selectors::next_episode_by_order_with_repo(
                &self.accessor,
                current,
            )
        } else {
            crate::domains::media::selectors::previous_episode_by_order_with_repo(
                &self.accessor, current,
            )
        };
        match result {
            Ok(known) => known.into(),
            Err(_) if self.unknown_end == Some(current) => Neighbor::End,
            Err(_) => Neighbor::Unknown,
        }
    }
}

impl PlaybackEpisodeNavigator for PlayerEpisodeNavigator {
    fn present_ending(&self) -> bool {
        self.present_ending
    }

    fn next_episode(&self, current: EpisodeID) -> Neighbor {
        self.beside(current, true)
    }

    fn previous_episode(&self, current: EpisodeID) -> Neighbor {
        self.beside(current, false)
    }

    fn auto_advance_enabled(&self) -> bool {
        self.auto_play_next
    }
}

struct PlayerPlaybackPort;

impl PlaybackUpdatePort for PlayerPlaybackPort {
    type AppMessage = DomainMessage;
    fn finished_title(
        attempt: u64,
        generation: ferrex_player_playback::contract::SessionGeneration,
        media: MediaID,
    ) -> Option<DomainMessage> {
        Some(super::cut::finished(attempt, generation, media))
    }
    fn supports_companion_eof_broker() -> bool {
        true
    }
    fn companion_eof_boundary(
        eof: ferrex_player_playback::companion_receiver::NativeEofBoundary,
    ) -> iced::Task<Self::AppMessage> {
        iced::Task::done(crate::companion_receiver_root::normal::eof(eof))
    }
    fn supports_identified_playback() -> bool {
        true
    }
    fn personal_channel_command(
        command: ferrex_player_playback::channel_mode::PersonalChannelCommand,
    ) -> iced::Task<Self::AppMessage> {
        iced::Task::done(DomainMessage::Ui(
            crate::domains::ui::channels::ChannelsMessage::PersonalPlayback(
                crate::domains::ui::channels::personal_playback::Message::Engine(command),
            ).into(),
        ))
    }
    fn ordinary_viewing_observation(
        request: ferrex_core::domain::watch::OrdinaryViewingObservationRequest,
    ) -> iced::Task<Self::AppMessage> {
        iced::Task::done(DomainMessage::Ui(
            PlaybackMessage::Ordinary(
                crate::domains::ui::playback_ui::ordinary::Message::Observe(
                    request,
                ),
            )
            .into(),
        ))
    }
    fn ordinary_viewing_recovery(
        binding: ferrex_core::domain::watch::OrdinaryViewingBinding,
    ) -> iced::Task<Self::AppMessage> {
        iced::Task::done(DomainMessage::Ui(
            PlaybackMessage::Ordinary(
                crate::domains::ui::playback_ui::ordinary::Message::Recover(
                    binding,
                ),
            )
            .into(),
        ))
    }
    fn supports_channels() -> bool {
        true
    }
    fn channel_command(
        command: ferrex_player_playback::channel_mode::ChannelCommand,
    ) -> iced::Task<Self::AppMessage> {
        iced::Task::done(DomainMessage::Ui(
            crate::domains::ui::channels::ChannelsMessage::Engine(command)
                .into(),
        ))
    }

    fn playback_message(message: PlayerMessage) -> Self::AppMessage {
        DomainMessage::Player(message)
    }

    fn send_progress_update(
        media_id: MediaID,
        position: f64,
        duration: f64,
    ) -> Self::AppMessage {
        DomainMessage::Media(
            crate::domains::media::messages::MediaMessage::SendProgressUpdateWithData(
                media_id, position, duration,
            ),
        )
    }

    fn navigate_back() -> Self::AppMessage {
        DomainMessage::Ui(
            crate::domains::ui::shell_ui::UiShellMessage::NavigateBack.into(),
        )
    }

    fn navigate_home() -> Self::AppMessage {
        DomainMessage::Ui(
            crate::domains::ui::shell_ui::UiShellMessage::NavigateHome.into(),
        )
    }

    fn await_series(episode: EpisodeID, attempt: u64) -> Self::AppMessage {
        DomainMessage::LibrarySeries(series::Message::Ended {
            episode,
            attempt,
        })
    }

    fn continue_media(media_id: MediaID, attempt: u64) -> Self::AppMessage {
        DomainMessage::Ui(
            PlaybackMessage::ContinueMedia { media_id, attempt }.into(),
        )
    }
    fn navigate_back_after_stop(attempt: u64) -> Self::AppMessage {
        DomainMessage::Ui(
            PlaybackMessage::NavigateAfterPlayback {
                attempt,
                home: false,
            }
            .into(),
        )
    }
    fn navigate_home_after_stop(attempt: u64) -> Self::AppMessage {
        DomainMessage::Ui(
            PlaybackMessage::NavigateAfterPlayback {
                attempt,
                home: true,
            }
            .into(),
        )
    }
    fn play_media_with_id(media_id: MediaID) -> Self::AppMessage {
        let message = PlaybackMessage::PlayMediaWithId(media_id);
        DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Playback(
            message,
        ))
    }
}

/// Names what plays as well as the library can by now. The first part of an
/// episode's name is missing until its series is here.
pub(crate) fn name_title(state: &mut State) {
    let Some(id) = state.domains.player.state.current_media_id else {
        return;
    };
    let known =
        crate::domains::ui::playback_ui::ordinary::catalog_title(state, id);
    let player = &mut state.domains.player.state;
    let title = known.or_else(|| player.display_title().map(str::to_owned));
    player.presentation_title = title.map(|title| (id, title));
}

/// Handle player domain messages through the extracted playback crate.
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update_player(
    state: &mut State,
    mut message: PlayerMessage,
) -> DomainUpdateResult {
    if let Some(result) =
        crate::domains::ui::channels::broadcast::intercept(state, &message)
    {
        return result;
    }
    if let Some(task) =
        crate::domains::ui::playback_ui::ordinary::cues::intercept(
            state, &message,
        )
    {
        return DomainUpdateResult::task(task);
    }
    if let Some(task) = super::cut::intercept(state, &message) {
        return DomainUpdateResult::task(task);
    }
    if let Some(task) = super::story::intercept(state, &message) {
        return DomainUpdateResult::task(task);
    }
    crate::domains::ui::catalog::playback::observe(state, &message);
    // A follower may acknowledge its own observed seek without acquiring the
    // right to advance the queue. Keep those decisions in this order.
    crate::remote::observe_ended(state, &message);
    if crate::remote::defer_follower_eof(state, &message) {
        return DomainUpdateResult::task(iced::Task::none());
    }
    if let Some(result) =
        crate::domains::ui::playback_ui::orders::transport(state, &message)
    {
        return result;
    }
    crate::domains::ui::playback_ui::orders::observe(state, &message);
    if matches!(message, PlayerMessage::OpenOutputPicker) {
        return DomainUpdateResult::task(crate::remote::update(
            state,
            crate::remote::Message::OpenController,
        ));
    }
    super::queue::refresh(state);
    if matches!(
        &message,
        PlayerMessage::NextEpisode
            | PlayerMessage::PreviousEpisode
            | PlayerMessage::SkipChannelTurn(_)
            | PlayerMessage::FinishLineup(_)
    ) && matches!(
        state.domains.player.state.playback_context,
        ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
    ) {
        let player = &state.domains.player.state;
        let enabled = player.queue.as_ref().is_some_and(|queue| {
            queue.facts.source
                == ferrex_presentation::queue::QueueSource::Channel
                && match &message {
                    PlayerMessage::PreviousEpisode => queue.can_previous,
                    PlayerMessage::FinishLineup(token) => {
                        player.reviewing_lineup_end() == Some(*token)
                    }
                    PlayerMessage::SkipChannelTurn(id) => {
                        player.skip_turn_id() == Some(*id)
                    }
                    _ => queue.can_next,
                }
        });
        if !enabled
            || !crate::domains::ui::channels::remote_playback::queue_can_next(
                state,
            )
        {
            return DomainUpdateResult::task(iced::Task::none());
        }
    }
    // An enabled channel control goes through the player's typed channel command below.
    // It samples the installed occurrence before suspension, including the
    // viewing binding on a personal turn. Recovery controls have no sample.
    if let PlayerMessage::StreamSourceResolved {
        result: Ok(source), ..
    } = &mut message
    {
        if let Some(intent) = crate::remote::incoming_track_intent(state) {
            *source = source.clone().with_track_intent(Some(intent));
        }
    }
    if let PlayerMessage::StreamSourceResolved { attempt, .. } = &message {
        crate::domains::ui::channels::remote_playback::native_completed(
            &mut state.domains.ui.state.channels,
            *attempt,
        );
    }
    if matches!(&message, PlayerMessage::ContinueMediaIfCurrent { .. })
        && !state.is_authenticated
    {
        return DomainUpdateResult::task(iced::Task::none());
    }
    let closing = matches!(
        &message,
        PlayerMessage::Stop
            | PlayerMessage::NavigateBack
            | PlayerMessage::NavigateHome
            | PlayerMessage::StopForNavigation
            | PlayerMessage::ResetAfterStop
    );
    let growing_position = if closing {
        state.domains.media.state.pending_resume_position = None;
        crate::domains::ui::channels::broadcast::growing_position(state)
    } else {
        None
    };
    let starts = match &message {
        PlayerMessage::PlayMediaWithId(_, _)
        | PlayerMessage::PlayTrailer { .. }
        | PlayerMessage::PlayIdentifiedOrdinary { .. } => true,
        PlayerMessage::ContinueMediaIfCurrent { attempt, .. } => {
            *attempt == state.domains.player.state.playback_attempt
        }
        _ => false,
    };
    let prior_attempt = state.domains.player.state.playback_attempt;
    let browsing = crate::domains::ui::playback_ui::background::browsing(state)
        .then(|| state.domains.ui.state.view.clone());
    if starts && browsing.is_none() {
        if state.domains.player.state.pending_channel_ticket.is_none() {
            crate::domains::ui::playback_ui::origin::capture(state);
        }
        state.domains.ui.state.set_loading_video_view(String::new());
    }
    let legacy_progress =
        crate::domains::ui::playback_ui::ordinary::legacy::capture(state);
    let navigator = navigator(state);

    let api_service: Arc<dyn ApiService> = Arc::clone(&state.api_service);
    let server_url = state.api_service.base_url().to_owned();
    let in_party = crate::remote::party::watching(state);
    state.domains.player.state.in_party = in_party;

    let previous_generation = state
        .domains
        .player
        .state
        .video_opt
        .as_ref()
        .map(|session| session.snapshot().generation);
    let result = {
        let mut watch_progress = PlayerWatchProgress {
            media: &mut state.domains.media.state,
        };
        let mut context = PlaybackUpdateContext {
            playback: &mut state.domains.player.state,
            watch_progress: &mut watch_progress,
            ui: &mut state.domains.ui.state,
            episodes: &navigator,
            api_service,
            server_url: &server_url,
        };

        ferrex_player_playback::update::update_player::<PlayerPlaybackPort>(
            &mut context,
            message,
        )
    };

    if browsing.is_some() && !closing {
        crate::domains::ui::playback_ui::background::continued(
            state,
            prior_attempt,
        );
    }
    if let Some(view) = browsing
        && matches!(
            state.domains.ui.state.view,
            ViewState::Player | ViewState::LoadingVideo { .. }
        )
    {
        state.domains.ui.state.view = view;
    }
    // The opt-in integrated presenter needs a transparent controls host
    // only after a real load has selected it. Other sessions use one window.
    let needs_overlay = state
        .domains
        .player
        .state
        .video_opt
        .as_ref()
        .is_some_and(|session| {
            session.snapshot().target.needs_overlay_window()
                && Some(session.snapshot().generation) != previous_generation
        })
        && state
            .windows
            .get(crate::domains::ui::windows::WindowKind::PlayerOverlay)
            .is_none();
    super::queue::refresh(state);

    // All admitted starts, including channels and receiver-owned loads, reach
    // this shell boundary. Resolve presentation only when the media changes.
    let player = &state.domains.player.state;
    let named = player.presentation_title.as_ref().map(|(id, _)| *id);
    if player.current_media_id != named {
        name_title(state);
    }

    crate::domains::ui::playback_ui::ordinary::legacy::after_player_update(
        state,
    );
    let task = result.task.map(move |message| {
        crate::domains::ui::playback_ui::ordinary::legacy::wrap(
            legacy_progress.clone(),
            message,
        )
    });
    let events: Vec<_> = result
        .events
        .into_iter()
        .map(|event| match event {
            PlaybackWindowEvent::SetWindowMode(mode) => {
                CrossDomainEvent::SetWindowMode(mode)
            }
            PlaybackWindowEvent::NativePresenterAttached => {
                CrossDomainEvent::NativePresenterAttached
            }
            PlaybackWindowEvent::NativePresenterUnavailable => {
                CrossDomainEvent::NativePresenterUnavailable
            }
            PlaybackWindowEvent::PlaybackExited => {
                CrossDomainEvent::PlaybackExited
            }
        })
        .collect();

    let task = if needs_overlay {
        let overlay =
            crate::domains::ui::windows::controller::open_player_overlay(state);
        iced::Task::batch([task, overlay.task])
    } else {
        task
    };
    let task = if closing
        || events
            .iter()
            .any(|event| matches!(event, CrossDomainEvent::PlaybackExited))
    {
        iced::Task::batch([
            task,
            crate::domains::ui::channels::broadcast::release_screen(
                state,
                growing_position,
            ),
        ])
    } else {
        task
    };
    DomainUpdateResult::with_events(task, events)
}
