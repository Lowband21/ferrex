//! Desktop host for the shared play-intent controller (`ferrex-presentation`).
//!
//! Every Play activation steps the controller before any host side effect, so
//! the launch gate (D8), the explicit-position refusal and the start decision
//! (D2, D9, D16) come from Rust. A series Play reads the server's next-up as a
//! controller effect and delivers the result back through `step`, which drops
//! it when Back, a newer Play or an authority change came first (I2, S6). The
//! host reports those transitions as events; it never filters results itself.

use super::{PlaybackMessage, start};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::player_prelude::{EpisodeID, Media, MediaID, SeriesID};
use ferrex_presentation::{
    Authority, Controller, OpId,
    play_intent::{
        Activation, EffectResult, EpisodeChoice, LaunchDecision, MediaKey,
        PlayIntent, PlayIntentEffect, PlayIntentEvent, PlayIntentView,
        PlayTarget, Readiness, ServerIntent, StartRequest, StartSource,
        UnavailableReason, next_episode, seconds_from_ms,
    },
};
use iced::Task;
use uuid::Uuid;

/// What a Play message asks the controller for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Request {
    /// One movie or episode.
    Media(MediaID, StartRequest),
    /// The series' next episode.
    SeriesNext(SeriesID),
}

impl Request {
    /// The activation a Play message makes, if it is one.
    pub(crate) fn of(message: &PlaybackMessage) -> Option<Self> {
        Some(match message {
            PlaybackMessage::PlayMediaWithId(id) => {
                Self::Media(*id, StartRequest::Saved)
            }
            PlaybackMessage::PlayMediaWithIdAt(id, position) => Self::Media(
                *id,
                StartRequest::At {
                    seconds: f64::from(*position),
                },
            ),
            PlaybackMessage::PlayMediaWithIdFromStart(id) => {
                Self::Media(*id, StartRequest::FromBeginning)
            }
            PlaybackMessage::PlaySeriesNextEpisode(series) => {
                Self::SeriesNext(*series)
            }
            _ => return None,
        })
    }
}

/// The controller's answer, mapped for the desktop host.
pub(crate) enum Outcome {
    /// Start `MediaID` with this decision.
    Launch(MediaID, LaunchDecision),
    /// A read is in flight; its result returns as [`PlaybackMessage::Intent`].
    Pending(Task<DomainMessage>),
    /// Nothing plays; show this copy where the host shows Play errors.
    Refused(String),
    /// Nothing can play; show the unavailable view.
    Unavailable,
    /// The result was dropped inside `step` (I2) or changed nothing.
    Dropped,
}

/// Host scope a pending read was issued in. A change means Back, Stop, Home,
/// another start or a channel selection abandoned it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HostScope {
    attempt: u64,
    channels_epoch: Uuid,
    ordinary_selected: bool,
}

impl HostScope {
    fn capture(state: &State) -> Self {
        let channels = &state.domains.ui.state.channels;
        Self {
            attempt: state.domains.player.state.playback_attempt,
            channels_epoch: channels.epoch,
            ordinary_selected: channels.ordinary_selected,
        }
    }
}

/// The desktop's play-intent controller and the host facts it is fed from.
#[derive(Debug, Default)]
pub(crate) struct DesktopPlayIntent {
    controller: PlayIntent,
    reported: Option<Authority>,
    awaiting: Option<HostScope>,
    requested: Option<MediaID>,
    view: PlayIntentView,
}

/// Host time for `step`, on the suspend-inclusive clock (user plan, 2.5).
pub(crate) use crate::host_now as now;

/// The lifecycle's bound authority (D6). With no session bound, the
/// controller is told none is signed in under the lifecycle's current epoch;
/// the epoch is the lifecycle's, never a host count.
pub(crate) fn authority(state: &State) -> Authority {
    crate::domains::ui::shell_ui::navigation::authority(state).unwrap_or_else(
        || Authority {
            account: ferrex_presentation::AccountKey(String::new()),
            server: ferrex_presentation::ServerKey(state.server_url.clone()),
            epoch: state.connection.epoch(),
            corpus_revision: 0,
        },
    )
}

/// Launch gate inputs from the connection lifecycle (D8): network actions
/// start only while it is Ready. The playback transport is always configured
/// on the desktop.
pub(crate) fn readiness(state: &State) -> Readiness {
    Readiness {
        network_actions: state.connection.network_actions(),
        // The controller's own Blocked copy until the lifecycle's surfaces
        // replace it (stage 3b).
        network_message: None,
        substrate: true,
    }
}

fn apply(
    state: &mut State,
    event: PlayIntentEvent,
) -> ferrex_presentation::Step<PlayIntentView, PlayIntentEffect> {
    let intent = &mut state.domains.ui.state.play_intent;
    let step = intent.controller.step(event, now());
    if let Some(view) = &step.view {
        intent.view = view.clone();
        if !matches!(view, PlayIntentView::Resolving { .. }) {
            intent.awaiting = None;
        }
    }
    step
}

/// Report host transitions as controller events: an authority change, and
/// Back when the scope a pending read was issued in has moved on. Runs after
/// every update and before every delivered result.
pub(crate) fn synchronize(state: &mut State) {
    // Only a pending read can be made stale; an activation always carries the
    // current authority itself.
    if !matches!(
        state.domains.ui.state.play_intent.view,
        PlayIntentView::Resolving { .. }
    ) {
        return;
    }
    let current = authority(state);
    if state.domains.ui.state.play_intent.reported.as_ref() != Some(&current) {
        state.domains.ui.state.play_intent.reported = Some(current.clone());
        apply(
            state,
            PlayIntentEvent::AuthorityChanged { authority: current },
        );
    }
    if state
        .domains
        .ui
        .state
        .play_intent
        .awaiting
        .as_ref()
        .is_some_and(|scope| *scope != HostScope::capture(state))
    {
        back(state);
    }
}

/// Back, Stop, Home or a diverted start abandoned the pending activation.
pub(crate) fn back(state: &mut State) {
    state.domains.ui.state.play_intent.awaiting = None;
    apply(state, PlayIntentEvent::Back);
}

/// Remember the host scope a pending read must survive. Called once the
/// activation's host side effects (attempt, channel fence) are in place.
pub(crate) fn hold(state: &mut State) {
    if matches!(
        state.domains.ui.state.play_intent.view,
        PlayIntentView::Resolving { .. }
    ) {
        state.domains.ui.state.play_intent.awaiting =
            Some(HostScope::capture(state));
    }
}

/// Step one Play activation. `queued` says that the queue goes on by itself. It
/// can wait for a server that is away: its start request is repeated until
/// there is an answer.
pub(crate) fn activate(
    state: &mut State,
    request: Request,
    queued: bool,
) -> Outcome {
    synchronize(state);
    let (target, start, requested) = match request {
        Request::Media(media, start) => (
            PlayTarget::Media {
                media: MediaKey(*media.as_uuid()),
                progress: start::current_progress(state, media),
            },
            start,
            Some(media),
        ),
        Request::SeriesNext(series) => {
            let rows = crate::domains::media::selectors::series_episode_rows(
                state, series,
            );
            // Without the series only the server can name the next episode.
            let fallback =
                rows.and_then(|rows| next_episode(&rows, None))
                    .map(|media| EpisodeChoice {
                        media,
                        progress: start::current_progress(
                            state,
                            MediaID::Episode(EpisodeID(media.0)),
                        ),
                    });
            (
                PlayTarget::SeriesNext {
                    series: MediaKey(series.to_uuid()),
                    fallback,
                },
                StartRequest::Saved,
                None,
            )
        }
    };
    let mut readiness = readiness(state);
    readiness.network_actions |= queued && state.connection.away();
    let request = Activation {
        authority: authority(state),
        target,
        start,
        readiness,
        policy: start::resume_policy(state),
    };
    state.domains.ui.state.play_intent.awaiting = None;
    state.domains.ui.state.play_intent.requested = requested;
    let step = apply(state, PlayIntentEvent::Activate { request });
    let outcome = run(state, step.effects);
    match outcome {
        Outcome::Dropped => match &state.domains.ui.state.play_intent.view {
            // An activation always decides; an unchanged view repeats it.
            PlayIntentView::Blocked { copy, .. }
            | PlayIntentView::Unavailable {
                reason: UnavailableReason::InvalidPosition,
                copy,
            } => Outcome::Refused(copy.en.clone()),
            PlayIntentView::Unavailable { .. } => Outcome::Unavailable,
            _ => Outcome::Dropped,
        },
        outcome => outcome,
    }
}

/// Deliver an effect result to the controller.
pub(crate) fn deliver(
    state: &mut State,
    op: OpId,
    result: EffectResult,
) -> Outcome {
    synchronize(state);
    let step = apply(state, PlayIntentEvent::Effect { op, result });
    let unavailable = matches!(
        step.view,
        Some(PlayIntentView::Unavailable {
            reason: UnavailableReason::NoPlayableEpisode,
            ..
        })
    );
    match run(state, step.effects) {
        Outcome::Dropped if unavailable => Outcome::Unavailable,
        outcome => outcome,
    }
}

/// Execute effects. Progress reads are answered from the local watch cache,
/// which is all the desktop knows; the next-up read goes to the server.
fn run(state: &mut State, effects: Vec<PlayIntentEffect>) -> Outcome {
    let mut queue = std::collections::VecDeque::from(effects);
    let mut outcome = Outcome::Dropped;
    while let Some(effect) = queue.pop_front() {
        match effect {
            PlayIntentEffect::ReadProgress { op, media, .. } => {
                let fact =
                    start::current_progress(state, media_id(state, media));
                let next = apply(
                    state,
                    PlayIntentEvent::Effect {
                        op,
                        result: EffectResult::Progress { fact },
                    },
                );
                queue.extend(next.effects);
            }
            PlayIntentEffect::ReadNextUp { op, series, .. } => {
                outcome = Outcome::Pending(next_up_task(state, op, series));
            }
            PlayIntentEffect::Launch { decision, .. } => {
                outcome =
                    Outcome::Launch(media_id(state, decision.media), decision);
            }
            // The desktop's reads never report an expired session.
            PlayIntentEffect::InvalidateSession { .. } => {}
        }
    }
    outcome
}

/// The host identity for a controller key: the requested item keeps its kind;
/// any other key is the episode a series lookup chose.
fn media_id(state: &State, media: MediaKey) -> MediaID {
    match state.domains.ui.state.play_intent.requested {
        Some(requested) if *requested.as_uuid() == media.0 => requested,
        _ => MediaID::Episode(EpisodeID(media.0)),
    }
}

fn next_up_task(
    state: &State,
    op: OpId,
    series: MediaKey,
) -> Task<DomainMessage> {
    let deliver = move |result| {
        DomainMessage::Ui(PlaybackMessage::Intent { op, result }.into())
    };
    let tmdb = match state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Series(SeriesID(series.0)))
    {
        Ok(Media::Series(series)) => Some(series.tmdb_id),
        _ => None,
    };
    match (state.domains.media.state.api_service.clone(), tmdb) {
        (Some(api), Some(tmdb_id)) => Task::perform(
            async move {
                let next = if tmdb_id == 0 {
                    api.get_next_for_series_id(series.0).await
                } else {
                    api.get_series_next_episode(tmdb_id).await
                };
                match next {
                    Ok(next) => EffectResult::NextUp {
                        season_number: next.as_ref().map_or(1, |next| {
                            u32::from(next.key.season_number)
                        }),
                        episode_number: next.as_ref().map_or(0, |next| {
                            u32::from(next.key.episode_number)
                        }),
                        playable: next
                            .and_then(|next| next.playable_media_id)
                            .map(MediaKey),
                    },
                    Err(_) => EffectResult::NextUpFailed,
                }
            },
            deliver,
        ),
        _ => Task::done(deliver(EffectResult::NextUpFailed)),
    }
}

/// The start position a decision hands the ordinary start, in seconds:
/// `None` when nothing resumes and the user did not ask for the beginning,
/// which leaves the player's own start untouched.
pub(crate) fn start_seconds(decision: &LaunchDecision) -> Option<f32> {
    match (decision.source, decision.intent) {
        (StartSource::Beginning, ServerIntent::Resume) => None,
        _ => Some(seconds_from_ms(decision.start_ms) as f32),
    }
}

/// Whether the decision replays from the beginning as a new viewing.
pub(crate) fn replays(decision: &LaunchDecision) -> bool {
    decision.intent == ServerIntent::ReplayFromBeginning
}
