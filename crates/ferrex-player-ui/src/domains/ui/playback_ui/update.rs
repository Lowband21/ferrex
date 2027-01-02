//! The one way into playback, and the way back out of it.
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::{
        library::series::{self, SeriesStatus},
        ui::{playback_ui::PlaybackMessage, shell_ui::UiShellMessage},
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeLike, Media, MediaID, MovieLike};
use ferrex_player_api::channels::ViewingConfirmation;
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse,
};
use ferrex_player_playback::{
    contract::BackendRequest, update::PlaybackUiShell,
};
use ferrex_presentation::play_intent::{self, LaunchDecision};
use iced::Task;
use std::time::Duration;
use uuid::Uuid;

/// How long a start waits for a title that this device does not hold.
const TITLE_WAIT: Duration = Duration::from_secs(15);

/// Shows that a start came through [`start`]. Only this module can make one,
/// so no screen can hand the player a title by itself.
#[derive(Debug, Clone, Copy)]
pub struct Admitted {
    protected_ms: Option<u64>,
    last_position: bool,
}

impl Admitted {
    fn new(protected_ms: Option<u64>, point: super::start::Point) -> Self {
        Self {
            protected_ms,
            last_position: matches!(point, super::start::Point::LastPosition),
        }
    }

    /// A late or protected bookmark remains provisional until Begin checks
    /// the stored source revision on the server.
    pub(super) fn resume_ms(self) -> Option<u64> {
        self.protected_ms
    }

    pub(super) fn position(
        self,
        requested: Option<f32>,
        confirmation: Option<ViewingConfirmation>,
    ) -> Option<f32> {
        if self.protected_ms.is_none() && !self.last_position {
            return requested;
        }
        let expected = self.protected_ms?;
        let proof = confirmation?;
        // Never infer that a completed title is still resumable. Require the
        // one echo corresponding to the action that supplied this offset.
        let verified = match (
            self.last_position,
            proof.cue_resume_ms,
            proof.cue_last_ms,
        ) {
            (false, Some(ms), None) | (true, None, Some(ms)) => ms,
            _ => return None,
        };
        requested.filter(|_| expected == verified)
    }

    /// The viewing that plays goes on under a new delivery.
    pub(super) fn recovered() -> Self {
        Self::new(None, super::start::Point::Saved)
    }
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::recovered()
    }
}

/// A start past every check, on its way to the player.
#[derive(Debug, Clone)]
pub struct Opening {
    media: MediaID,
    /// The position the action showed. Without one the shared rule decides.
    at: Option<f32>,
    point: super::start::Point,
    attempt: u64,
    replay: bool,
    decision: Option<LaunchDecision>,
    catch_up: Option<Box<super::ordinary::CatchUp>>,
}

/// The answer for a title that this device did not hold.
#[derive(Debug, Clone)]
pub struct Fetched {
    opening: Opening,
    request: ReferenceHydrationRequest,
    response: Option<ReferenceHydrationResponse>,
}

fn unavailable(state: &mut State) -> DomainUpdateResult {
    // Rust-owned copy (D5), shared with the play-intent controller's view.
    state.domains.ui.state.view = super::super::types::ViewState::failed(
        play_intent::not_playable_copy().en,
    );
    DomainUpdateResult::task(Task::none())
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
    if let PlaybackMessage::Background(attempt, action) = message {
        return super::background::update(state, attempt, action);
    }
    if let PlaybackMessage::Order(action) = message {
        return super::orders::apply(state, *action);
    }
    start(state, message, Starter::Person)
}

/// The one way into playback. What a start owes the watch party, the other
/// devices and a running channel is settled here, not by its caller.
pub(crate) fn start(
    state: &mut State,
    message: PlaybackMessage,
    starter: Starter,
) -> DomainUpdateResult {
    start_from(state, message, starter, super::start::Point::Saved)
}

/// Keep the provenance of an explicit offset through admission and hydration.
pub(crate) fn launch_at(
    state: &mut State,
    media: MediaID,
    seconds: f32,
    point: super::start::Point,
) -> DomainUpdateResult {
    start_from(
        state,
        PlaybackMessage::PlayMediaWithIdAt(media, seconds),
        Starter::Person,
        point,
    )
}

pub(super) fn start_from(
    state: &mut State,
    message: PlaybackMessage,
    starter: Starter,
    point: super::start::Point,
) -> DomainUpdateResult {
    let (message, starter, point) = match message {
        PlaybackMessage::AfterChannel {
            starter,
            point,
            start,
        } => {
            if !still_asked(state, &start, starter) {
                return DomainUpdateResult::task(nothing_follows(state));
            }
            (*start, starter, point)
        }
        message => (message, starter, point),
    };
    if starter == Starter::Person
        && let Some(offer) =
            crate::remote::party::offer_playback(state, &message)
    {
        return DomainUpdateResult::task(offer);
    }
    if starter == Starter::Person
        && super::orders::admit_video(state, &message, point)
    {
        return DomainUpdateResult::task(Task::none());
    }
    // A personal channel closes first, and then this start comes again. It has
    // to come whole: a title that another device sends waits for that device.
    let asked =
        super::super::channels::playback_bridge::personal::retained_ticket(
            state,
        )
        .is_some()
        .then(|| message.clone());
    let point = if starter != Starter::Person
        || matches!(
            &message,
            PlaybackMessage::CatchUp(_)
                | PlaybackMessage::PlayMediaWithOptions { .. }
        ) {
        super::start::Point::Manual
    } else {
        point
    };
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
    if let PlaybackMessage::PlaysFrom(answer) = message {
        return super::plays_from::update(state, answer);
    }
    if let PlaybackMessage::Fetched(fetched) = message {
        return arrived(state, *fetched);
    }
    if let PlaybackMessage::Intent { op, result } = message {
        return match super::intent::deliver(state, op, result) {
            super::intent::Outcome::Launch(media_id, decision) => {
                // This completes an existing intent. Never treat a delayed
                // lookup as a fresh click or rotate the reconciliation epoch.
                let opening = Opening {
                    media: media_id,
                    at: None,
                    point: super::start::Point::Saved,
                    attempt: state.domains.player.state.playback_attempt,
                    replay: false,
                    decision: Some(decision),
                    catch_up: None,
                };
                open(state, opening)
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
    let queued = matches!(point, super::start::Point::Queue { .. });
    let activation = match super::intent::Request::of(&message) {
        None => None,
        Some(request) => {
            match super::intent::activate(state, request, queued) {
                super::intent::Outcome::Launch(_, decision) => {
                    Some(Ok(decision))
                }
                super::intent::Outcome::Pending(task) => Some(Err(task)),
                super::intent::Outcome::Refused(copy) => {
                    state.domains.ui.state.error_message = Some(copy);
                    return DomainUpdateResult::task(Task::none());
                }
                super::intent::Outcome::Unavailable => {
                    return unavailable(state);
                }
                super::intent::Outcome::Dropped => {
                    return DomainUpdateResult::task(Task::none());
                }
            }
        }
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
    let local =
        if starter == Starter::Person && (ordinary || catch_up.is_some()) {
            crate::remote::local_start(state)
        } else {
            Task::none()
        };
    if ordinary && let Some(asked) = asked {
        // The personal channel path owns this start; abandon the controller's.
        super::intent::back(state);
        let start = super::super::channels::personal_playback::start_ordinary(
            state, asked, starter, point,
        );
        return DomainUpdateResult::task(Task::batch([local, start]));
    }
    let reconcile = if ordinary {
        super::super::channels::ordinary_transition::begin(state)
    } else {
        Task::none()
    };
    if ordinary {
        crate::domains::player::cut::leave(state);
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
        activation => match title(&message) {
            Some((media, at)) => {
                let opening = Opening {
                    media,
                    at,
                    point,
                    attempt,
                    replay,
                    decision: activation.and_then(Result::ok),
                    catch_up,
                };
                open(state, opening)
            }
            None => follow(state, message),
        },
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

/// The one title that a message plays, and where it says to begin.
fn title(message: &PlaybackMessage) -> Option<(MediaID, Option<f32>)> {
    match message {
        PlaybackMessage::PlayMediaWithId(id) => Some((*id, None)),
        PlaybackMessage::PlayMediaWithIdAt(id, at) => Some((*id, Some(*at))),
        PlaybackMessage::PlayMediaWithIdFromStart(id) => Some((*id, Some(0.0))),
        PlaybackMessage::PlayMediaWithOptions { id, position, .. } => {
            Some((*id, Some(*position)))
        }
        _ => None,
    }
}

/// Another device can choose something else while a channel closes.
fn still_asked(
    state: &State,
    message: &PlaybackMessage,
    starter: Starter,
) -> bool {
    let Some((id, _)) = title(message) else {
        return starter == Starter::Person;
    };
    match starter {
        Starter::Person => true,
        // The party closes a channel before it looks for its title.
        Starter::Party => false,
        Starter::Device => crate::remote::opening(state, id),
    }
}

// Ordinary video and library playback use the same display choice,
// including the headless video target in native desktop tests.
pub(in crate::domains::ui) fn backend_request() -> BackendRequest {
    #[cfg(all(test, feature = "mpv"))]
    if std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref() == Ok("1") {
        return BackendRequest::NativeWindowProbe;
    }
    BackendRequest::Auto
}

fn open(state: &mut State, opening: Opening) -> DomainUpdateResult {
    state.domains.player.state.backend_request = backend_request();
    match state.domains.ui.state.repo_accessor.get(&opening.media) {
        Ok(media) => hand_over(state, opening, media),
        Err(_) => fetch(state, opening),
    }
}

/// Whoever starts a title need not have loaded it. The start goes on once the
/// title is here, unless it was abandoned or another one began.
fn fetch(state: &mut State, opening: Opening) -> DomainUpdateResult {
    let Some(authority) = ContentTaskAuthority::capture(state)
        .filter(|authority| authority.is_current(state))
        .and_then(|authority| authority.snapshot)
    else {
        return unavailable(state);
    };
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority,
        media_ids: vec![opening.media],
    };
    let read = state.api_service.hydrate_media_references(request.clone());
    state.domains.ui.state.set_loading_video_view(String::new());
    DomainUpdateResult::task(Task::perform(
        async move {
            let read = tokio::time::timeout(TITLE_WAIT, read).await;
            read.ok().and_then(Result::ok)
        },
        move |response| {
            let fetched = Fetched {
                opening: opening.clone(),
                request: request.clone(),
                response,
            };
            DomainMessage::Ui(
                PlaybackMessage::Fetched(Box::new(fetched)).into(),
            )
        },
    ))
}

fn arrived(state: &mut State, fetched: Fetched) -> DomainUpdateResult {
    let Fetched {
        opening,
        request,
        response,
    } = fetched;
    if state.domains.player.state.playback_attempt != opening.attempt {
        return DomainUpdateResult::task(Task::none());
    }
    let found = response
        .filter(|response| request.validate_response(response).is_ok())
        .and_then(|response| {
            response
                .items
                .into_iter()
                .find(|item| item.media_id == opening.media)
        })
        .and_then(|item| item.media.zip(item.library_id));
    let Some((media, library)) = found else {
        log::error!("Failed to get media with id {}", opening.media);
        return rejected(state, &opening);
    };
    let library_domain = &state.domains.library.state;
    if let Err(error) = library_domain.repo_accessor.upsert(media, &library) {
        log::error!("Could not keep {}: {error}", opening.media);
        return rejected(state, &opening);
    }
    match state.domains.ui.state.repo_accessor.get(&opening.media) {
        Ok(media) => hand_over(state, opening, media),
        Err(_) => rejected(state, &opening),
    }
}

fn rejected(state: &mut State, opening: &Opening) -> DomainUpdateResult {
    if matches!(opening.point, super::start::Point::Queue { .. })
        && super::orders::failed_video(state, opening.attempt, opening.media)
    {
        return DomainUpdateResult::task(Task::none());
    }
    unavailable(state)
}

/// Give the player a title that this device holds. The attempt fences even the
/// queued kickoff: cancelling before its next event-loop turn must not reopen
/// playback.
fn hand_over(
    state: &mut State,
    opening: Opening,
    media: Media,
) -> DomainUpdateResult {
    let id = opening.media;
    let file = match media {
        Media::Movie(movie) => movie.file(),
        Media::Episode(episode) => episode.file(),
        _ => {
            log::error!("Media not playable type {id}");
            return unavailable(state);
        }
    };
    if let super::start::Point::Queue {
        library,
        file: expected,
        ..
    } = opening.point
        && (file.id.is_nil()
            || file.media_id != id
            || file.library_id != library
            || expected.is_some_and(|selected| file.id != selected))
    {
        return rejected(state, &opening);
    }
    // A failed presenter can require a fresh catalog read. The paused
    // frame belongs only to the selected file, including after hydration.
    if let super::start::Point::HeldFrame(expected) = opening.point
        && (expected != file.id || file.media_id != id || expected.is_nil())
    {
        return unavailable(state);
    }
    let recorded = file
        .media_file_metadata
        .as_ref()
        .and_then(|metadata| metadata.duration)
        .filter(|duration| *duration > 0.0);
    let watch = state.domains.media.state.user_watch_state.as_ref();
    let (position, duration) = match opening.at {
        Some(at) => (Some(at), recorded),
        None => {
            let watched = watch
                .and_then(|watch| watch.get_by_media_id(id.as_uuid()))
                .filter(|item| {
                    item.duration > 0.0
                        && item.ending_file_id.is_none_or(|cut| cut == file.id)
                })
                .map(|item| f64::from(item.duration));
            // The shared start rule (D2) decides the resume position.
            let saved =
                super::start::saved_start_seconds(watch, id, Some(file.id));
            (saved, watched.or(recorded))
        }
    };
    // The controller's decision is the start. An automatic continuation has
    // none and goes by the saved position.
    let decision = opening.decision.as_ref();
    let replay = decision.map_or(opening.replay, super::intent::replays);
    let position = match decision.map(super::intent::start_seconds) {
        // A deferred title lookup may have chosen a different file. Recheck
        // an edition-specific bookmark after hydration, even on Resume.
        Some(Some(decided))
            if !replay
                && !opening.point.explicit()
                && decided > 0.0
                && watch
                    .and_then(|w| w.get_by_media_id(id.as_uuid()))
                    .is_some_and(|item| {
                        item.ending_file_id.is_some_and(|cut| cut != file.id)
                            && (item.position - decided).abs() < 0.01
                    }) =>
        {
            // Continue Watching supplies the disclosed position explicitly.
            // It is still a saved point on one cut, even after hydration.
            None
        }
        Some(_)
            if decision.is_some_and(|d| {
                d.source != play_intent::StartSource::Explicit
            }) && !replay
                && watch
                    .and_then(|w| w.get_by_media_id(id.as_uuid()))
                    .is_some_and(|item| item.ending_file_id.is_some()) =>
        {
            super::start::saved_start_seconds(watch, id, Some(file.id))
        }
        Some(decided) => decided,
        None if replay => Some(0.0),
        None => position,
    };
    let duration = duration.unwrap_or(0.0);
    // An edition-bound offset always needs proof. A change of renderer
    // can prevent file-aware admission, but cannot turn a saved point into
    // an unchecked seek.
    let protected = if !replay {
        opening.point.protected_ms(watch, id, position, duration)
    } else {
        None
    };
    let admission = Admitted::new(protected, opening.point);
    // Never let a pending decoder see a provisional offset.
    let seed = admission.position(position, None);
    let player = &mut state.domains.player.state;
    player.last_valid_position = seed.map_or(0.0, f64::from);
    player.last_valid_duration = duration;
    player.pending_resume_position = seed;
    let (backend, start_paused) = (player.backend_request, player.start_paused);
    state.domains.media.state.pending_resume_position = seed;
    let start = super::ordinary::Start {
        media: file,
        attempt: opening.attempt,
        replay,
        position,
        duration,
        backend,
        start_paused,
        catch_up: opening.catch_up,
        _admitted: admission,
    };
    DomainUpdateResult::task(Task::done(DomainMessage::Ui(
        PlaybackMessage::Ordinary(super::ordinary::Message::Start(start))
            .into(),
    )))
}

/// What the player itself asks for once something plays.
fn follow(state: &mut State, message: PlaybackMessage) -> DomainUpdateResult {
    match message {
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
            let opening = Opening {
                media: media_id,
                at: None,
                point: super::start::Point::Saved,
                attempt,
                replay: false,
                decision: None,
                catch_up: None,
            };
            open(state, opening)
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
        // Starts and lookups were settled above.
        _ => DomainUpdateResult::task(Task::none()),
    }
}

#[cfg(test)]
mod resume_tests {
    use super::super::start::Point;
    use super::{Admitted, ViewingConfirmation};

    #[tokio::test]
    async fn a_held_frame_is_an_explicit_offset_only_on_the_same_file() {
        use super::{DomainMessage, Opening, hand_over};
        use crate::domains::ui::{
            messages::UiMessage,
            playback_ui::{PlaybackMessage, ordinary, start},
            types::ViewState,
            views::tenfoot::detail::tests::story_details,
        };
        use ferrex_core::player_prelude::{
            InProgressItem, MediaID, UserWatchState,
        };
        use futures::StreamExt;
        use uuid::Uuid;

        let (mut state, _, episodes) = story_details().await;
        let media = MediaID::Episode(episodes[1]);
        let file = start::file_id(&state, media).unwrap();
        let mut watch = UserWatchState {
            in_progress: Default::default(),
            completed: Default::default(),
            resume_policy: Default::default(),
        };
        watch.in_progress.insert(
            *media.as_uuid(),
            InProgressItem {
                media_id: *media.as_uuid(),
                position: 7150.,
                duration: 7200.,
                last_watched: 0,
                ending_file_id: Some(file),
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let attempt = state.domains.player.state.playback_attempt;
        let opening = |point, at| Opening {
            media,
            at: Some(at),
            point,
            attempt,
            replay: false,
            decision: None,
            catch_up: None,
        };
        let entry = state.domains.ui.state.repo_accessor.get(&media).unwrap();
        let ferrex_core::player_prelude::Media::Episode(item) = entry else {
            panic!()
        };
        let library = item.library_id;
        let queued = |library, file, bookmark| Point::Queue {
            library,
            file: Some(file),
            bookmark,
        };
        for (point, at, proof) in [
            (queued(library, file, true), 7150., Some(7_150_000)),
            (queued(library, file, false), 7153., None),
            (Point::Saved, 7150., Some(7_150_000)),
            (Point::HeldFrame(file), 7153., None),
        ] {
            let episode =
                state.domains.ui.state.repo_accessor.get(&media).unwrap();
            let start = hand_over(&mut state, opening(point, at), episode);
            let mut messages =
                iced_runtime::task::into_stream(start.task).unwrap();
            let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Playback(PlaybackMessage::Ordinary(
                    ordinary::Message::Start(start),
                )),
            ))) = messages.next().await
            else {
                panic!("expected ordinary admission");
            };
            assert_eq!(start._admitted.resume_ms(), proof);
            let position = proof.is_none().then_some(at);
            assert_eq!(
                state.domains.player.state.pending_resume_position,
                position
            );
            assert_eq!(
                start._admitted.position(start.position, None),
                position
            );
        }
        let episode = state.domains.ui.state.repo_accessor.get(&media).unwrap();
        for changed in [
            queued(library, Uuid::new_v4(), false),
            queued(
                ferrex_core::player_prelude::LibraryId(Uuid::new_v4()),
                file,
                true,
            ),
        ] {
            let episode =
                state.domains.ui.state.repo_accessor.get(&media).unwrap();
            let unavailable =
                hand_over(&mut state, opening(changed, 7150.), episode);
            assert!(
                iced_runtime::task::into_stream(unavailable.task).is_none()
            );
        }
        let other = opening(Point::HeldFrame(Uuid::new_v4()), 7153.);
        let rejected = hand_over(&mut state, other, episode);
        assert!(iced_runtime::task::into_stream(rejected.task).is_none());
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::VideoError { .. }
        ));
    }

    #[test]
    fn only_the_matching_action_can_use_a_verified_offset() {
        let saved = Some(7150.);
        let at = Some(7_150_000);
        let proof = |cue_resume_ms, cue_last_ms| {
            Some(ViewingConfirmation {
                cue_resume_ms,
                cue_last_ms,
                ..Default::default()
            })
        };
        for point in [Point::Saved, Point::Home(Some(7200.))] {
            let guarded = Admitted::new(at, point);
            assert_eq!(guarded.position(saved, proof(at, None)), saved);
            assert_eq!(
                guarded.position(saved, proof(Some(7_149_999), None)),
                None
            );
            assert_eq!(guarded.position(saved, proof(None, at)), None);
            assert_eq!(guarded.position(saved, proof(at, at)), None);
            assert_eq!(guarded.position(saved, None), None);
        }
        let last = Admitted::new(at, Point::LastPosition);
        assert_eq!(last.position(saved, proof(None, at)), saved);
        assert_eq!(last.position(saved, proof(at, None)), None);
        assert_eq!(last.position(saved, proof(at, at)), None);
        assert_eq!(last.position(saved, proof(None, Some(7_149_999))), None);
        assert_eq!(last.position(saved, None), None);
        assert_eq!(
            Admitted::new(None, Point::LastPosition).position(saved, None),
            None
        );
        assert_eq!(Admitted::recovered().position(saved, None), saved);
        assert_eq!(
            Admitted::new(None, Point::Manual).position(saved, None),
            saved
        );
        assert_eq!(Admitted::recovered().position(None, proof(at, None)), None);
    }
}
