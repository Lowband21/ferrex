use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::ui::{
        messages::UiMessage, playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
    },
    state::State,
};
use ferrex_core::player_prelude::{
    EpisodeID, EpisodeLike, Media, MediaID, MovieLike,
};
use ferrex_player_playback::contract::{
    BackendRequest, PlaybackTarget, default_in_process_mpv_target,
};
use iced::Task;

fn unavailable(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.view = super::super::types::ViewState::VideoError {
        message: "This item is not available to play. Return to its details and choose another episode.".into(),
    };
    DomainUpdateResult::task(Task::none())
}

fn play_media_with_position(
    state: &mut State,
    media_id: MediaID,
    position: f32,
) -> DomainUpdateResult {
    state.domains.player.state.backend_request = BackendRequest::Auto;
    match state.domains.ui.state.repo_accessor.get(&media_id) {
        Ok(media) => {
            let media_file = match media {
                Media::Movie(movie) => movie.file(),
                Media::Episode(episode) => episode.file(),
                _ => {
                    log::error!("Media not playable type {}", media_id);
                    return unavailable(state);
                }
            };

            let duration_hint = media_file
                .media_file_metadata
                .as_ref()
                .and_then(|meta| meta.duration)
                .filter(|duration| *duration > 0.0)
                .unwrap_or(0.0);

            state.domains.player.state.last_valid_position = position as f64;
            state.domains.player.state.last_valid_duration = duration_hint;
            state.domains.media.state.pending_resume_position = Some(position);
            state.domains.player.state.pending_resume_position = Some(position);

            DomainUpdateResult::task(Task::done(DomainMessage::Player(
                crate::domains::player::messages::PlayerMessage::PlayMediaWithId(
                    media_file, media_id,
                ),
            )))
        }
        Err(_) => {
            log::error!("Failed to get media with id {}", media_id);
            unavailable(state)
        }
    }
}

fn play_media_with_mpv_mode(
    state: &mut State,
    media_id: MediaID,
    external_process: bool,
) -> DomainUpdateResult {
    // Backend-disabled builds retain the historical external-process action.
    let external_process = external_process || !cfg!(feature = "mpv");
    state.domains.player.state.backend_request = if external_process {
        BackendRequest::Auto
    } else {
        BackendRequest::Exact(in_process_mpv_target())
    };

    let media_file = match state.domains.ui.state.repo_accessor.get(&media_id) {
        Ok(Media::Movie(movie)) => movie.file(),
        Ok(Media::Episode(episode)) => episode.file(),
        Ok(_) => {
            log::error!("Media not playable type {media_id}");
            return unavailable(state);
        }
        Err(_) => {
            log::error!("Failed to get media with id {media_id}");
            return unavailable(state);
        }
    };

    let mut resume_opt = None;
    let mut watch_duration_hint = None;
    if let Some(watch_state) = &state.domains.media.state.user_watch_state
        && let Some(item) = watch_state.get_by_media_id(media_id.as_uuid())
    {
        if item.position > 0.0 && item.duration > 0.0 {
            resume_opt = Some(item.position);
        }
        if item.duration > 0.0 {
            watch_duration_hint = Some(item.duration as f64);
        }
    }
    let metadata_duration_hint = media_file
        .media_file_metadata
        .as_ref()
        .and_then(|metadata| metadata.duration)
        .filter(|duration| *duration > 0.0);
    let duration_hint = watch_duration_hint.or(metadata_duration_hint);

    state.domains.player.state.last_valid_position =
        resume_opt.map(|position| position as f64).unwrap_or(0.0);
    state.domains.player.state.last_valid_duration =
        duration_hint.unwrap_or(0.0);
    state.domains.media.state.pending_resume_position = resume_opt;
    state.domains.player.state.pending_resume_position = resume_opt;

    let play = Task::done(DomainMessage::Player(
        crate::domains::player::messages::PlayerMessage::PlayMediaWithId(
            media_file, media_id,
        ),
    ));
    if external_process {
        DomainUpdateResult::task(play)
    } else if in_process_mpv_target() == PlaybackTarget::MPV_INTEGRATED {
        // Allocate the transparent controls host before playback attachment.
        // It remains invisible until the presenter reports `Attached`.
        DomainUpdateResult::task(
            Task::done(DomainMessage::Ui(
                UiShellMessage::OpenPlayerOverlay.into(),
            ))
            .chain(play),
        )
    } else {
        DomainUpdateResult::task(play)
    }
}

const fn in_process_mpv_target() -> PlaybackTarget {
    match default_in_process_mpv_target() {
        Some(target) => target,
        // Backend-disabled builds route the historical action externally
        // before evaluating this value.
        None => PlaybackTarget::MPV_NATIVE_WINDOW,
    }
}

pub fn update_playback_ui(
    state: &mut State,
    message: PlaybackMessage,
) -> DomainUpdateResult {
    let (message, start_paused) = match message {
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused,
        } => (
            PlaybackMessage::PlayMediaWithIdAt(id, position),
            start_paused,
        ),
        message => (message, false),
    };
    if let PlaybackMessage::Ordinary(message) = message {
        return super::ordinary::update(state, message);
    }
    if let PlaybackMessage::PlayMediaWithIdAt(_, position) = &message
        && (!position.is_finite() || *position < 0.0)
    {
        state.domains.ui.state.error_message = Some(
            "Saved position is invalid. Play from beginning instead.".into(),
        );
        return DomainUpdateResult::task(Task::none());
    }
    if let PlaybackMessage::ResolvedOrdinary {
        attempt,
        epoch,
        server_url,
        media_id,
    } = &message
    {
        if !resolved_ordinary_is_current(
            &state.domains.ui.state.channels,
            state.is_authenticated,
            state.domains.player.state.playback_attempt,
            *attempt,
            &state.server_url,
            *epoch,
            server_url,
        ) {
            return DomainUpdateResult::task(Task::none());
        }
        // This completes an existing intent. Never treat a delayed lookup as
        // a fresh click or rotate the reconciliation epoch here.
        let result = update_playback_ui_inner(
            state,
            PlaybackMessage::PlayMediaWithId(*media_id),
        );
        return fence_prepared_start(state, result, *attempt, false, false);
    }
    let external =
        matches!(&message, PlaybackMessage::PlayMediaWithIdExternally(_))
            || (!cfg!(feature = "mpv")
                && matches!(
                    &message,
                    PlaybackMessage::PlayMediaWithIdInMpv(_)
                ));
    let ordinary = matches!(
        &message,
        PlaybackMessage::PlayMediaWithId(_)
            | PlaybackMessage::PlayMediaWithIdAt(_, _)
            | PlaybackMessage::PlayMediaWithIdFromStart(_)
            | PlaybackMessage::PlayMediaWithIdInMpv(_)
            | PlaybackMessage::PlayMediaWithIdExternally(_)
            | PlaybackMessage::PlaySeriesNextEpisode(_)
    );
    if ordinary
        && super::super::channels::playback_bridge::personal::retained_ticket(
            state,
        )
        .is_some()
    {
        return DomainUpdateResult::task(
            super::super::channels::personal_playback::start_ordinary(
                state, message,
            ),
        );
    }
    let reconcile = if ordinary {
        super::super::channels::ordinary_transition::begin(state)
    } else {
        Task::none()
    };
    if ordinary {
        super::origin::capture(state);
        if matches!(
            state.domains.player.state.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
        ) {
            // Reconciliation above already captured the outgoing observation.
            // Cancellation now belongs to this ordinary intent, not that ticket.
            ferrex_player_playback::video::close_video(
                &mut state.domains.player.state,
            );
            let player = &mut state.domains.player.state;
            player.playback_context = Default::default();
            player.pending_channel_ticket = None;
            player.current_media = None;
            player.current_media_id = None;
            player.current_source = None;
            player.current_url = None;
            player.channel_suspended = false;
        }
        super::ordinary::cancel_pending(state);
        if state
            .domains
            .player
            .state
            .begin_playback_attempt()
            .is_none()
        {
            return DomainUpdateResult::task(Task::none());
        }
    }
    let replay =
        matches!(message, PlaybackMessage::PlayMediaWithIdFromStart(_));
    if ordinary {
        state.domains.player.state.start_paused = start_paused;
    }
    let attempt = state.domains.player.state.playback_attempt;
    let mut result = update_playback_ui_inner(state, message);
    if ordinary {
        result = fence_prepared_start(state, result, attempt, external, replay);
    }
    result.task = Task::batch([result.task, reconcile]);
    result
}

// Fence even the queued kickoff: cancelling before its next event-loop turn
// must not reopen playback. Materialize ordinary cross-domain starts first.
fn fence_prepared_start(
    state: &mut State,
    mut result: DomainUpdateResult,
    attempt: u64,
    external: bool,
    replay: bool,
) -> DomainUpdateResult {
    let watch = state.domains.media.state.user_watch_state.clone();
    let mut tasks = vec![result.task];
    for event in std::mem::take(&mut result.events) {
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }
    let position = state.domains.media.state.pending_resume_position;
    let duration = state.domains.player.state.last_valid_duration;
    let backend = state.domains.player.state.backend_request;
    let start_paused = state.domains.player.state.start_paused;
    result.task = Task::batch(tasks).map(move |message| {
        use crate::domains::player::messages::PlayerMessage;
        match message {
            DomainMessage::Player(PlayerMessage::PlayMediaWithId(
                media,
                media_id,
            )) => {
                let saved = watch.as_ref().and_then(|watch| {
                    watch.get_by_media_id(media_id.as_uuid())
                });
                let position = if replay {
                    Some(0.0)
                } else {
                    position.or_else(|| {
                        saved
                            .as_ref()
                            .filter(|item| item.position > 0.0)
                            .map(|item| item.position)
                    })
                };
                DomainMessage::Ui(
                    PlaybackMessage::Ordinary(super::ordinary::Message::Start(
                        super::ordinary::Start {
                            media,
                            attempt,
                            external,
                            replay,
                            position,
                            duration,
                            backend,
                            start_paused,
                        },
                    ))
                    .into(),
                )
            }
            DomainMessage::Ui(UiMessage::Shell(
                UiShellMessage::OpenPlayerOverlay,
            )) => DomainMessage::Ui(
                PlaybackMessage::PreparedOverlay { attempt }.into(),
            ),
            other => other,
        }
    });
    result
}

fn update_playback_ui_inner(
    state: &mut State,
    message: PlaybackMessage,
) -> DomainUpdateResult {
    match message {
        PlaybackMessage::PlayMediaWithOptions { .. } => {
            unreachable!("options normalized before ordinary start")
        }
        PlaybackMessage::Ordinary(_) => {
            unreachable!("handled at the root transport adapter")
        }
        PlaybackMessage::PreparedOverlay { attempt } => {
            if !state.is_authenticated
                || attempt != state.domains.player.state.playback_attempt
            {
                return DomainUpdateResult::task(Task::none());
            }
            crate::domains::ui::shell_ui::update::update_shell_ui(
                state,
                UiShellMessage::OpenPlayerOverlay,
            )
        }
        PlaybackMessage::NoPlayableEpisode {
            attempt,
            epoch,
            server_url,
        } => {
            if resolved_ordinary_is_current(
                &state.domains.ui.state.channels,
                state.is_authenticated,
                state.domains.player.state.playback_attempt,
                attempt,
                &state.server_url,
                epoch,
                &server_url,
            ) {
                unavailable(state)
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }
        PlaybackMessage::ResolvedOrdinary { .. } => {
            unreachable!("checked before intent dispatch")
        }
        PlaybackMessage::ContinueMedia {
            media_id,
            mode,
            attempt,
        } => {
            if state.domains.player.state.playback_attempt != attempt
                || !state.is_authenticated
            {
                return DomainUpdateResult::task(Task::none());
            }
            use ferrex_player_playback::update::PlaybackStartMode;
            let next = match mode {
                PlaybackStartMode::Internal => {
                    PlaybackMessage::PlayMediaWithId(media_id)
                }
                PlaybackStartMode::MpvNativeWindow => {
                    PlaybackMessage::PlayMediaWithIdInMpv(media_id)
                }
                PlaybackStartMode::External => {
                    PlaybackMessage::PlayMediaWithIdExternally(media_id)
                }
            };
            let external = mode == PlaybackStartMode::External
                || (!cfg!(feature = "mpv")
                    && mode == PlaybackStartMode::MpvNativeWindow);
            let result = update_playback_ui_inner(state, next);
            fence_prepared_start(state, result, attempt, external, false)
        }
        PlaybackMessage::NavigateAfterPlayback { attempt, home } => {
            if state.domains.player.state.last_finished_attempt != Some(attempt)
                || state.domains.player.state.current_media_id.is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            // Consume the terminal receipt: duplicate delivery cannot pop the
            // restored browse history a second time.
            state.domains.player.state.last_finished_attempt = None;
            if !home && state.domains.ui.state.playback_origin.is_some() {
                return DomainUpdateResult::task(super::origin::restore(state));
            }
            state.domains.ui.state.playback_origin = None;
            let destination = if home {
                UiShellMessage::NavigateHome
            } else {
                UiShellMessage::NavigateBack
            };
            crate::domains::ui::shell_ui::update::update_shell_ui(
                state,
                destination,
            )
        }

        PlaybackMessage::PlayMediaWithId(media_id) => {
            state.domains.player.state.backend_request = BackendRequest::Auto;
            match state.domains.ui.state.repo_accessor.get(&media_id) {
                Ok(media) => match media {
                    Media::Movie(movie) => DomainUpdateResult::with_events(
                        Task::none(),
                        vec![CrossDomainEvent::MediaPlayWithId(
                            movie.file(),
                            media_id,
                        )],
                    ),
                    Media::Episode(episode) => DomainUpdateResult::with_events(
                        Task::none(),
                        vec![CrossDomainEvent::MediaPlayWithId(
                            episode.file(),
                            media_id,
                        )],
                    ),
                    _ => {
                        log::error!("Media not playable type {}", media_id);
                        unavailable(state)
                    }
                },
                Err(_) => {
                    log::error!("Failed to get media with id {}", media_id);
                    unavailable(state)
                }
            }
        }
        PlaybackMessage::PlayMediaWithIdAt(media_id, position) => {
            play_media_with_position(state, media_id, position)
        }
        PlaybackMessage::PlayMediaWithIdFromStart(media_id) => {
            play_media_with_position(state, media_id, 0.0)
        }
        PlaybackMessage::PlayMediaWithIdInMpv(media_id) => {
            // Explicitly select the same platform in-process libmpv target
            // used by Auto. This action remains useful on surfaces that expose
            // a backend override; initialization failures fall back to
            // Subwave through the shared provider path.
            play_media_with_mpv_mode(state, media_id, false)
        }
        PlaybackMessage::PlayMediaWithIdExternally(media_id) => {
            play_media_with_mpv_mode(state, media_id, true)
        }
        PlaybackMessage::PlaySeriesNextEpisode(series_id) => {
            // Prefer identity-based next-episode from server, fall back to local selection
            let fallback_next =
                crate::domains::media::selectors::select_next_episode_for_series(
                    state, series_id,
                );

            // Resolve TMDB series id from repository (SeriesReference)
            let tmdb_series_id = match state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Series(series_id))
            {
                Ok(Media::Series(series)) => Some(series.tmdb_id),
                _ => None,
            };

            let epoch = state.domains.ui.state.channels.epoch;
            let attempt = state.domains.player.state.playback_attempt;
            let server_url = state.server_url.clone();
            if let (Some(api), Some(tmdb_id)) = (
                state.domains.media.state.api_service.clone(),
                tmdb_series_id,
            ) {
                DomainUpdateResult::task(resolve_ordinary_task(
                    async move {
                        match api.get_series_next_episode(tmdb_id).await {
                            Ok(Some(next)) => next
                                .playable_media_id
                                .map(EpisodeID)
                                .or(fallback_next),
                            _ => fallback_next,
                        }
                    },
                    epoch,
                    attempt,
                    server_url,
                ))
            } else {
                DomainUpdateResult::task(resolve_ordinary_task(
                    async move { fallback_next },
                    epoch,
                    attempt,
                    server_url,
                ))
            }
        }
    }
}

fn resolved_ordinary_is_current(
    channels: &super::super::channels::ChannelsState,
    authenticated: bool,
    current_attempt: u64,
    attempt: u64,
    current_server: &str,
    epoch: uuid::Uuid,
    server_url: &str,
) -> bool {
    authenticated
        && current_attempt == attempt
        && channels.ordinary_selected
        && channels.epoch == epoch
        && current_server == server_url
}

fn resolve_ordinary_task(
    future: impl std::future::Future<Output = Option<EpisodeID>> + Send + 'static,
    epoch: uuid::Uuid,
    attempt: u64,
    server_url: String,
) -> Task<DomainMessage> {
    Task::perform(future, move |episode| match episode {
        Some(id) => DomainMessage::Ui(
            PlaybackMessage::ResolvedOrdinary {
                attempt,
                epoch,
                server_url: server_url.clone(),
                media_id: MediaID::Episode(id),
            }
            .into(),
        ),
        None => DomainMessage::Ui(
            PlaybackMessage::NoPlayableEpisode {
                attempt,
                epoch,
                server_url: server_url.clone(),
            }
            .into(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn delayed_series_lookup_is_scoped_before_any_ordinary_intent_mutation()
     {
        use futures::StreamExt;
        let epoch = uuid::Uuid::new_v4();
        let (send, receive) = tokio::sync::oneshot::channel();
        let task = resolve_ordinary_task(
            async move { receive.await.unwrap() },
            epoch,
            7,
            "fixture".into(),
        );
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        send.send(Some(EpisodeID(uuid::Uuid::new_v4()))).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(PlaybackMessage::ResolvedOrdinary {
                epoch: delivered,
                server_url,
                ..
            }),
        ))) = stream.next().await
        else {
            panic!("scoped series completion expected")
        };
        let mut channels = super::super::super::channels::ChannelsState {
            epoch,
            ordinary_selected: true,
            ..Default::default()
        };
        assert!(resolved_ordinary_is_current(
            &channels,
            true,
            7,
            7,
            "fixture",
            delivered,
            &server_url
        ));
        // Stop/back/home advance the local attempt without a new channel epoch.
        assert!(!resolved_ordinary_is_current(
            &channels,
            true,
            8,
            7,
            "fixture",
            delivered,
            &server_url
        ));
        // New ordinary selection, then explicit channel selection, then logout.
        channels.epoch = uuid::Uuid::new_v4();
        assert!(!resolved_ordinary_is_current(
            &channels,
            true,
            7,
            7,
            "fixture",
            delivered,
            &server_url
        ));
        channels.epoch = epoch;
        channels.ordinary_selected = false;
        assert!(!resolved_ordinary_is_current(
            &channels,
            true,
            7,
            7,
            "fixture",
            delivered,
            &server_url
        ));
        channels.ordinary_selected = true;
        assert!(!resolved_ordinary_is_current(
            &channels,
            false,
            7,
            7,
            "fixture",
            delivered,
            &server_url
        ));
        assert!(!resolved_ordinary_is_current(
            &channels,
            true,
            7,
            7,
            "other-server",
            delivered,
            &server_url
        ));
    }

    #[test]
    fn explicit_in_process_action_selects_the_built_platform_target() {
        let expected = default_in_process_mpv_target()
            .unwrap_or(PlaybackTarget::MPV_NATIVE_WINDOW);

        assert_eq!(in_process_mpv_target(), expected);
    }
}
