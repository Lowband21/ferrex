use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::{
        library::series::{self, SeriesStatus},
        ui::{playback_ui::PlaybackMessage, shell_ui::UiShellMessage},
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeLike, Media, MediaID, MovieLike};
use ferrex_player_playback::contract::BackendRequest;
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

/// Who asked for a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    /// Somebody at this screen. In a party their choice is the party's to
    /// make, and otherwise it takes this screen from any other device.
    Person,
    /// The watch party opens its title on this screen.
    Party,
    /// Another device of the account sent its playback here.
    Device,
}

/// Whatever a person starts comes through here, from any screen or menu.
pub fn update_playback_ui(
    state: &mut State,
    message: PlaybackMessage,
) -> DomainUpdateResult {
    start(state, message, Starter::Person)
}

/// The one way into playback. What a start owes the watch party, the other
/// devices and a running channel is settled here, not by its caller.
pub(crate) fn start(
    state: &mut State,
    message: PlaybackMessage,
    starter: Starter,
) -> DomainUpdateResult {
    let (message, starter) = match message {
        PlaybackMessage::AfterChannel { starter, start } => {
            if !still_asked(state, &start, starter) {
                return DomainUpdateResult::task(nothing_follows(state));
            }
            (*start, starter)
        }
        message => (message, starter),
    };
    if starter == Starter::Person
        && let Some(offer) =
            crate::remote::party::offer_playback(state, &message)
    {
        return DomainUpdateResult::task(offer);
    }
    // A personal channel closes first, and then this start comes again. It has
    // to come whole: a title that another device sends waits for that device.
    let asked =
        super::super::channels::playback_bridge::personal::retained_ticket(
            state,
        )
        .is_some()
        .then(|| message.clone());
    let (message, start_paused, catch_up) = match message {
        PlaybackMessage::CatchUp(request) => {
            let Some(start) = request.activation(state) else {
                return DomainUpdateResult::task(Task::none());
            };
            (start, true, Some(request))
        }
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused,
        } => (
            PlaybackMessage::PlayMediaWithIdAt(id, position),
            start_paused,
            None,
        ),
        message => (message, false, None),
    };
    if let PlaybackMessage::Ordinary(message) = message {
        return super::ordinary::update(state, message);
    }
    if let PlaybackMessage::Trailers(message) = message {
        return super::trailers::update(state, message);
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
                    Some(decision),
                    None,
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
    let ordinary = matches!(
        &message,
        PlaybackMessage::PlayMediaWithId(_)
            | PlaybackMessage::PlayMediaWithIdAt(_, _)
            | PlaybackMessage::PlayMediaWithIdFromStart(_)
            | PlaybackMessage::PlaySeriesNextEpisode(_)
    );
    // This screen now plays for itself. The gate above has passed, so nothing
    // leaves a party or another device for a start that was refused.
    let local = if starter == Starter::Person
        && (ordinary || catch_up.is_some())
    {
        crate::remote::local_start(state)
    } else {
        Task::none()
    };
    if ordinary && let Some(asked) = asked {
        // The personal channel path owns this start; abandon the controller's.
        super::intent::back(state);
        let start =
            super::super::channels::personal_playback::start_ordinary(
                state, asked, starter,
            );
        return DomainUpdateResult::task(Task::batch([local, start]));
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
        if starter == Starter::Party {
            crate::remote::party::started(state);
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
                replay,
                Some(decision),
                catch_up,
            )
        }
        None => {
            let result = update_playback_ui_inner(state, message);
            if ordinary {
                fence_prepared_start(
                    state, result, attempt, replay, None, catch_up,
                )
            } else {
                result
            }
        }
    };
    result.task = Task::batch([result.task, reconcile, local]);
    result
}

/// A channel closed for a start that nobody wants any more. Leave its player,
/// unless something else has begun there.
pub(crate) fn nothing_follows(state: &State) -> Task<DomainMessage> {
    let finished = state.domains.player.state.last_finished_attempt;
    finished.map_or_else(Task::none, |attempt| {
        let leave = PlaybackMessage::NavigateAfterPlayback {
            attempt,
            home: false,
        };
        Task::done(DomainMessage::Ui(leave.into()))
    })
}

/// Another device can choose something else while a channel closes.
fn still_asked(
    state: &State,
    message: &PlaybackMessage,
    starter: Starter,
) -> bool {
    let id = match message {
        PlaybackMessage::PlayMediaWithId(id)
        | PlaybackMessage::PlayMediaWithIdAt(id, _)
        | PlaybackMessage::PlayMediaWithIdFromStart(id)
        | PlaybackMessage::PlayMediaWithOptions { id, .. } => *id,
        _ => return starter == Starter::Person,
    };
    match starter {
        Starter::Person => true,
        // The party closes a channel before it looks for its title.
        Starter::Party => false,
        Starter::Device => crate::remote::opening(state, id),
    }
}

// Fence even the queued kickoff: cancelling before its next event-loop turn
// must not reopen playback. Materialize ordinary cross-domain starts first.
fn fence_prepared_start(
    state: &mut State,
    mut result: DomainUpdateResult,
    attempt: u64,
    replay: bool,
    decision: Option<LaunchDecision>,
    catch_up: Option<Box<super::ordinary::CatchUp>>,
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
                            replay,
                            position,
                            duration,
                            backend,
                            start_paused,
                            catch_up: catch_up.clone(),
                        },
                    ))
                    .into(),
                )
            }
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
        PlaybackMessage::PlayMediaWithOptions { .. }
        | PlaybackMessage::CatchUp(_) => {
            unreachable!("options normalized before ordinary start")
        }
        PlaybackMessage::Ordinary(_) => {
            unreachable!("handled at the root transport adapter")
        }
        PlaybackMessage::Trailers(_) => {
            unreachable!("a trailer is no title to look up")
        }
        PlaybackMessage::Intent { .. } => {
            unreachable!("delivered to the play-intent controller")
        }
        PlaybackMessage::AfterChannel { .. } => {
            unreachable!("unwrapped before the start")
        }
        PlaybackMessage::ContinueMedia { media_id, attempt } => {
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
            let result = update_playback_ui_inner(
                state,
                PlaybackMessage::PlayMediaWithId(media_id),
            );
            fence_prepared_start(state, result, attempt, false, None, None)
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
                // Never return to a page that has nothing to show.
                && series::status_of_episode(state, origin.episode)
                    == SeriesStatus::Loaded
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
        // Series activations resolve through the play-intent controller,
        // which reads the next-up before any start (see `intent`).
        PlaybackMessage::PlaySeriesNextEpisode(_) => {
            DomainUpdateResult::task(Task::none())
        }
    }
}
