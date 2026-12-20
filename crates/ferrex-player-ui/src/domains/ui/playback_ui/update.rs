use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::ui::{
        messages::UiMessage, playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeLike, Media, MediaID, MovieLike};
use ferrex_player_playback::contract::{
    BackendRequest, PlaybackTarget, default_in_process_mpv_target,
};
use ferrex_presentation::play_intent::{self, LaunchDecision};
use iced::Task;

fn unavailable(state: &mut State) -> DomainUpdateResult {
    // Rust-owned copy (D5), shared with the play-intent controller's view.
    state.domains.ui.state.view = super::super::types::ViewState::VideoError {
        message: play_intent::not_playable_copy().en,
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
    let external_process = external_process
        || (!cfg!(target_os = "macos") && !cfg!(feature = "mpv"));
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

    let watch_state = state.domains.media.state.user_watch_state.as_ref();
    let resume_opt = super::start::saved_start_seconds(watch_state, media_id);
    let watch_duration_hint = watch_state
        .and_then(|watch| watch.get_by_media_id(media_id.as_uuid()))
        .filter(|item| item.duration > 0.0)
        .map(|item| item.duration as f64);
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
    if matches!(message, PlaybackMessage::PlayMediaWithIdExternally(_))
        && let Some(reason) =
            ferrex_player_playback::external_mpv::unavailable_reason()
    {
        state.domains.ui.state.view =
            super::super::types::ViewState::VideoError {
                message: reason.into(),
            };
        return DomainUpdateResult::task(Task::none());
    }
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
    if let PlaybackMessage::Intent { op, result } = message {
        return match super::intent::deliver(state, op, result) {
            super::intent::Outcome::Launch(media_id, decision) => {
                // This completes an existing intent. Never treat a delayed
                // lookup as a fresh click or rotate the reconciliation epoch.
                let attempt = state.domains.player.state.playback_attempt;
                let result = update_playback_ui_inner(
                    state,
                    PlaybackMessage::PlayMediaWithId(media_id),
                );
                fence_prepared_start(
                    state,
                    result,
                    attempt,
                    false,
                    false,
                    Some(decision),
                )
            }
            super::intent::Outcome::Pending(task) => {
                DomainUpdateResult::task(task)
            }
            super::intent::Outcome::Refused(copy) => {
                state.domains.ui.state.error_message = Some(copy);
                DomainUpdateResult::task(Task::none())
            }
            super::intent::Outcome::Unavailable => unavailable(state),
            super::intent::Outcome::Dropped => {
                DomainUpdateResult::task(Task::none())
            }
        };
    }
    // Every Play activation asks the shared controller first: the launch gate
    // (D8), the explicit-position refusal and the start decision come from Rust
    // before any host side effect.
    let activation = match super::intent::Request::of(&message) {
        None => None,
        Some(request) => match super::intent::activate(state, request) {
            super::intent::Outcome::Launch(_, decision) => Some(Ok(decision)),
            super::intent::Outcome::Pending(task) => Some(Err(task)),
            super::intent::Outcome::Refused(copy) => {
                state.domains.ui.state.error_message = Some(copy);
                return DomainUpdateResult::task(Task::none());
            }
            super::intent::Outcome::Unavailable => return unavailable(state),
            super::intent::Outcome::Dropped => {
                return DomainUpdateResult::task(Task::none());
            }
        },
    };
    let external =
        matches!(&message, PlaybackMessage::PlayMediaWithIdExternally(_))
            || (!cfg!(target_os = "macos")
                && !cfg!(feature = "mpv")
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
        // The personal channel path owns this start; abandon the controller's.
        super::intent::back(state);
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
            super::intent::back(state);
            return DomainUpdateResult::task(Task::none());
        }
    }
    let replay =
        matches!(message, PlaybackMessage::PlayMediaWithIdFromStart(_));
    if ordinary {
        state.domains.player.state.start_paused = start_paused;
    }
    let attempt = state.domains.player.state.playback_attempt;
    let mut result = match activation {
        // A series lookup: its result returns through the controller.
        Some(Err(lookup)) => {
            super::intent::hold(state);
            DomainUpdateResult::task(lookup)
        }
        Some(Ok(decision)) => {
            let result = update_playback_ui_inner(state, message);
            fence_prepared_start(
                state,
                result,
                attempt,
                external,
                replay,
                Some(decision),
            )
        }
        None => {
            let result = update_playback_ui_inner(state, message);
            if ordinary {
                fence_prepared_start(
                    state, result, attempt, external, replay, None,
                )
            } else {
                result
            }
        }
    };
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
    decision: Option<LaunchDecision>,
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
    // The controller's decision is the start; without one (an automatic
    // continuation) the same shared rule reads the watch cache.
    let replay = decision.as_ref().map_or(replay, super::intent::replays);
    let decided = decision.as_ref().map(super::intent::start_seconds);
    result.task = Task::batch(tasks).map(move |message| {
        use crate::domains::player::messages::PlayerMessage;
        match message {
            DomainMessage::Player(PlayerMessage::PlayMediaWithId(
                media,
                media_id,
            )) => {
                let position = match decided {
                    Some(decided) => decided,
                    None if replay => Some(0.0),
                    None => position.or_else(|| {
                        super::start::saved_start_seconds(
                            watch.as_ref(),
                            media_id,
                        )
                    }),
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
        PlaybackMessage::Intent { .. } => {
            unreachable!("delivered to the play-intent controller")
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
            if !crate::remote::begin_series_continuation(
                state, media_id, attempt,
            ) {
                return DomainUpdateResult::task(Task::none());
            }
            // A series continuation always starts playing. Only an explicit
            // PlayMediaWithOptions may ask for a paused start, and a remote
            // prepare that started the previous episode paused must not leak
            // into the next one.
            state.domains.player.state.start_paused = false;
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
                || (!cfg!(target_os = "macos")
                    && !cfg!(feature = "mpv")
                    && mode == PlaybackStartMode::MpvNativeWindow);
            let result = update_playback_ui_inner(state, next);
            fence_prepared_start(state, result, attempt, external, false, None)
        }
        PlaybackMessage::NavigateAfterPlayback { attempt, home } => {
            use crate::domains::ui::shell_ui::navigation;
            // The end of the layer this attempt played under: the navigation
            // controller consumes it once and returns to the frame where Play
            // was pressed (D15), and drops it if that layer is no longer open
            // (I2), a newer Play's included.
            let layer = navigation::layer_of(state, attempt);
            // An attempt with no layer (a refused or late Play, or one a later
            // attempt replaced under its layer) has only the player's own
            // surface to close, while that surface is still this attempt's.
            if layer.is_none()
                && (state.domains.player.state.last_finished_attempt
                    != Some(attempt)
                    || state.domains.player.state.current_media_id.is_some())
            {
                return DomainUpdateResult::task(Task::none());
            }
            if home {
                // The player stopped itself; Home then needs no second stop.
                if !navigation::abandon_playback(state, layer) {
                    return DomainUpdateResult::task(Task::none());
                }
                return crate::domains::ui::shell_ui::update::update_shell_ui(
                    state,
                    UiShellMessage::NavigateHome,
                );
            }
            if let Some(origin) = state.domains.player.state.last_queue_episode
                && origin.attempt == attempt
                && origin.layer.is_some()
            {
                return DomainUpdateResult::task(
                    navigation::return_to_series_from(
                        state,
                        origin.episode,
                        origin.caller,
                        origin.layer,
                    ),
                );
            }
            DomainUpdateResult::task(navigation::playback_ended(state, layer))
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
            // used by Auto, including the platform's failure policy.
            play_media_with_mpv_mode(state, media_id, false)
        }
        PlaybackMessage::PlayMediaWithIdExternally(media_id) => {
            play_media_with_mpv_mode(state, media_id, true)
        }
        // Series activations resolve through the play-intent controller,
        // which reads the next-up before any start (see `intent`).
        PlaybackMessage::PlaySeriesNextEpisode(_) => {
            DomainUpdateResult::task(Task::none())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_in_process_action_selects_the_built_platform_target() {
        let expected = default_in_process_mpv_target()
            .unwrap_or(PlaybackTarget::MPV_NATIVE_WINDOW);

        assert_eq!(in_process_mpv_target(), expected);
    }
}
