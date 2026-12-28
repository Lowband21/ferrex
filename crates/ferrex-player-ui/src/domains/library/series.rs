//! Loads a whole series for whatever needs one.
//!
//! The local library keeps what some screen asked for, often one episode or one
//! card of a series. A series is whole once its bundle is installed. Until then
//! an empty answer means "not loaded", not "there is none", and [`status`] says
//! which of the two it is.
//!
//! [`reconcile`] runs after every update. It loads the series of the episode
//! that plays and of the page on screen, however either was reached, so nothing
//! that starts playback or opens a page has to remember to.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use ferrex_core::player_prelude::{
    EpisodeID, LibraryId, MediaID, SeriesBundleResponse, SeriesID,
};
use ferrex_player_api::media_references::ReferenceHydrationRequest;
use ferrex_player_playback::{
    channel_mode::PlaybackContext, messages::PlayerMessage,
    update::PlaybackUiShell,
};
use iced::Task;
use rkyv::util::AlignedVec;
use uuid::Uuid;

use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::{player::queue, ui::types::ViewState},
    state::State,
};

/// An answer that takes longer counts as lost.
const TIMEOUT: Duration = Duration::from_secs(20);
/// How long the end of an episode waits to learn what follows it.
const END_WAIT: Duration = Duration::from_secs(8);

/// What this device holds of a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesStatus {
    /// Every season and episode, so an empty answer means there is none.
    Loaded,
    Loading,
    /// The last attempt failed. Another follows while something needs it.
    Failed,
    NotLoaded,
}

#[derive(Debug, Default)]
pub struct SeriesLoads {
    loads: HashMap<SeriesID, Load>,
    ended: Option<Ended>,
    /// The episode whose series never arrived. Its end is the end.
    unknown_end: Option<EpisodeID>,
}

#[derive(Debug)]
struct Load {
    authority: ContentTaskAuthority,
    failures: u32,
    phase: Phase,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Pending(Uuid),
    Failed(Instant),
}

/// An episode that ended before its series was loaded.
#[derive(Debug, Clone, Copy)]
struct Ended {
    episode: EpisodeID,
    attempt: u64,
    since: Instant,
}

#[derive(Clone)]
pub enum Message {
    Loaded {
        request: Uuid,
        series: SeriesID,
        result: Result<(LibraryId, AlignedVec), String>,
    },
    /// The player reached the end of an episode and cannot tell what follows.
    Ended { episode: EpisodeID, attempt: u64 },
    /// A wait is over. The reconciler after this update decides what is due.
    Due,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loaded { series, result, .. } => {
                let bytes = result.as_ref().map(|(_, bytes)| bytes.len());
                write!(f, "Loaded({series:?}, {bytes:?})")
            }
            Self::Ended { episode, attempt } => {
                write!(f, "Ended({episode:?}, {attempt})")
            }
            Self::Due => f.write_str("Due"),
        }
    }
}

fn loads(state: &State) -> &SeriesLoads {
    &state.domains.ui.state.series_loads
}
fn loads_mut(state: &mut State) -> &mut SeriesLoads {
    &mut state.domains.ui.state.series_loads
}

pub fn status(state: &State, series: SeriesID) -> SeriesStatus {
    let repo = &state.domains.ui.state.repo_accessor;
    if repo.is_series_backed_by_bundle(&series).unwrap_or(false) {
        return SeriesStatus::Loaded;
    }
    match loads(state).loads.get(&series) {
        Some(load) if load.authority.is_current(state) => match load.phase {
            Phase::Pending(_) => SeriesStatus::Loading,
            Phase::Failed(_) => SeriesStatus::Failed,
        },
        _ => SeriesStatus::NotLoaded,
    }
}

/// The library and series of an episode that this device holds.
fn parent(state: &State, episode: EpisodeID) -> Option<(LibraryId, SeriesID)> {
    let repo = &state.domains.ui.state.repo_accessor;
    let yoke = repo.get_episode_yoke(&MediaID::Episode(episode)).ok()?;
    let episode = yoke.get();
    Some((
        LibraryId(episode.library_id.as_uuid()),
        SeriesID(episode.series_id.to_uuid()),
    ))
}

pub fn status_of_episode(state: &State, episode: EpisodeID) -> SeriesStatus {
    parent(state, episode)
        .map_or(SeriesStatus::NotLoaded, |(_, series)| status(state, series))
}

/// The series of the episode that plays. A film has none, and in a channel the
/// server says what follows.
pub fn playing(state: &State) -> Option<SeriesStatus> {
    let player = &state.domains.player.state;
    let Some(MediaID::Episode(episode)) = player.current_media_id else {
        return None;
    };
    matches!(player.playback_context, PlaybackContext::Ordinary)
        .then(|| status_of_episode(state, episode))
}

/// Whether `episode` ended and its series could not be loaded in time.
pub(crate) fn unknown_end(state: &State) -> Option<EpisodeID> {
    loads(state).unknown_end
}

pub(crate) fn validate_bundle_owner(
    library: LibraryId,
    series: SeriesID,
    bytes: &AlignedVec,
) -> Result<(), String> {
    let bundle = rkyv::access::<
        rkyv::Archived<SeriesBundleResponse>,
        rkyv::rancor::Error,
    >(bytes)
    .map_err(|e| e.to_string())?;
    let library = library.0;
    let seasons = bundle
        .seasons
        .iter()
        .map(|s| s.id.to_uuid())
        .collect::<std::collections::HashSet<_>>();
    if bundle.library_id.as_uuid() != library
        || bundle.series_id.to_uuid() != series.0
        || bundle.series.library_id.as_uuid() != library
        || bundle.series.id.to_uuid() != series.0
        || bundle.seasons.iter().any(|s| {
            s.library_id.as_uuid() != library
                || s.series_id.to_uuid() != series.0
        })
        || bundle.episodes.iter().any(|e| {
            e.library_id.as_uuid() != library
                || e.series_id.to_uuid() != series.0
                || !seasons.contains(&e.season_id.to_uuid())
        })
    {
        return Err("Series ownership changed".into());
    }
    Ok(())
}

fn install(
    state: &mut State,
    library: LibraryId,
    series: SeriesID,
    bytes: AlignedVec,
) -> Result<(), String> {
    let permitted = state
        .content_access
        .as_ref()
        .is_some_and(|grant| grant.permitted_library_ids.contains(&library));
    if !permitted {
        return Err("The library is not available to this account".into());
    }
    validate_bundle_owner(library, series, &bytes)?;
    let outcome = state
        .domains
        .library
        .state
        .repo_accessor
        .install_series_bundle(library, series, bytes)
        .map_err(|e| e.to_string())?;
    let ui = &mut state.domains.ui.state;
    ui.series_yoke_cache.remove(&outcome.series_id);
    for season in &outcome.season_ids {
        ui.season_yoke_cache.remove(season);
    }
    for episode in &outcome.episode_ids {
        ui.episode_yoke_cache.remove(episode);
    }
    Ok(())
}

fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 | 1 => 2,
        2 => 10,
        _ => 45,
    })
}

fn due_after(delay: Duration) -> Task<DomainMessage> {
    Task::perform(async move { tokio::time::sleep(delay).await }, |()| {
        DomainMessage::LibrarySeries(Message::Due)
    })
}

/// Load `series` unless it is here, on its way or failed a moment ago.
fn ensure(
    state: &mut State,
    library: Option<LibraryId>,
    series: SeriesID,
) -> Task<DomainMessage> {
    if status(state, series) == SeriesStatus::Loaded {
        loads_mut(state).loads.remove(&series);
        return Task::none();
    }
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return Task::none();
    };
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let repo = &state.domains.ui.state.repo_accessor;
    if !repo.is_initialized() {
        return Task::none();
    }
    let failures = match loads(state).loads.get(&series) {
        None => 0,
        Some(load) => match load.phase {
            Phase::Pending(_) => return Task::none(),
            Phase::Failed(since)
                if since.elapsed() < retry_delay(load.failures) =>
            {
                return Task::none();
            }
            Phase::Failed(_) => load.failures,
        },
    };
    let library = library.or_else(|| {
        let yoke = repo.get_series_yoke(&MediaID::Series(series)).ok()?;
        Some(LibraryId(yoke.get().library_id.as_uuid()))
    });
    let request = Uuid::new_v4();
    let lookup = ReferenceHydrationRequest {
        request_id: request,
        authority: grant,
        media_ids: vec![MediaID::Series(series)],
    };
    // A page can outlast the library it was opened from. Then only the server
    // knows which library holds its series.
    let owner = library.is_none().then(|| {
        (
            state.api_service.hydrate_media_references(lookup.clone()),
            lookup,
        )
    });
    let api = state.api_service.clone();
    loads_mut(state).loads.insert(
        series,
        Load {
            authority,
            failures,
            phase: Phase::Pending(request),
        },
    );
    Task::perform(
        async move {
            let load = async move {
                let library = match (library, owner) {
                    (Some(library), _) => Some(library),
                    (None, Some((read, lookup))) => {
                        let found = read.await.map_err(|e| e.to_string())?;
                        lookup
                            .validate_response(&found)
                            .map_err(|e| e.to_string())?;
                        found
                            .items
                            .into_iter()
                            .find(|i| i.media_id == MediaID::Series(series))
                            .and_then(|i| i.library_id)
                    }
                    (None, None) => None,
                };
                let library = library.ok_or("The series no longer exists")?;
                api.fetch_series_bundle(library, series)
                    .await
                    .map(|bytes| (library, bytes))
                    .map_err(|e| e.to_string())
            };
            tokio::time::timeout(TIMEOUT, load)
                .await
                .unwrap_or_else(|_| Err("The server did not answer".into()))
        },
        move |result| {
            DomainMessage::LibrarySeries(Message::Loaded {
                request,
                series,
                result,
            })
        },
    )
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Loaded {
            request,
            series,
            result,
        } => {
            let pending = loads(state).loads.get(&series).is_some_and(|load| {
                matches!(load.phase, Phase::Pending(id) if id == request)
                    && load.authority.is_current(state)
            });
            if !pending {
                return Task::none();
            }
            let installed = result.and_then(|(library, bytes)| {
                install(state, library, series, bytes)
            });
            let Err(error) = installed else {
                loads_mut(state).loads.remove(&series);
                // A paused player says nothing that would refresh its queue.
                queue::refresh(state);
                return Task::none();
            };
            log::warn!("[Library] Series {series} did not load: {error}");
            let Some(load) = loads_mut(state).loads.get_mut(&series) else {
                return Task::none();
            };
            load.failures += 1;
            load.phase = Phase::Failed(Instant::now());
            let retry = due_after(retry_delay(load.failures));
            queue::refresh(state);
            retry
        }
        Message::Ended { episode, attempt } => {
            if !still_playing(state, episode, attempt) {
                return Task::none();
            }
            if let Some((_, series)) = parent(state, episode)
                && status(state, series) == SeriesStatus::Failed
            {
                // Whoever waits here does not wait out a retry delay.
                loads_mut(state).loads.remove(&series);
            }
            loads_mut(state).ended = Some(Ended {
                episode,
                attempt,
                since: Instant::now(),
            });
            state.domains.ui.state.set_loading_video_view(String::new());
            due_after(END_WAIT)
        }
        Message::Due => Task::none(),
    }
}

fn still_playing(state: &State, episode: EpisodeID, attempt: u64) -> bool {
    let player = &state.domains.player.state;
    player.playback_attempt == attempt
        && player.current_media_id == Some(MediaID::Episode(episode))
}

/// Deliver the end of an episode again once it is clear what follows it, or
/// that nobody can say.
fn finish_ended(state: &mut State) -> Task<DomainMessage> {
    let Some(ended) = loads(state).ended else {
        return Task::none();
    };
    if !still_playing(state, ended.episode, ended.attempt) {
        loads_mut(state).ended = None;
        return Task::none();
    }
    let loaded = match status_of_episode(state, ended.episode) {
        SeriesStatus::Loaded => true,
        SeriesStatus::Loading if ended.since.elapsed() < END_WAIT => {
            return Task::none();
        }
        _ => false,
    };
    let loads = loads_mut(state);
    loads.ended = None;
    loads.unknown_end = (!loaded).then_some(ended.episode);
    Task::done(DomainMessage::Player(PlayerMessage::EndOfStream))
}

/// The series that the player and the page on screen need now.
fn wanted(state: &State) -> Vec<(Option<LibraryId>, SeriesID)> {
    let mut wanted = Vec::new();
    let player = &state.domains.player.state;
    if let Some(MediaID::Episode(episode)) = player.current_media_id
        && matches!(player.playback_context, PlaybackContext::Ordinary)
        && let Some((library, series)) = parent(state, episode)
    {
        wanted.push((Some(library), series));
    }
    match state.domains.ui.state.view {
        ViewState::SeriesDetail { series_id }
        | ViewState::SeasonDetail { series_id, .. } => {
            wanted.push((None, series_id));
        }
        ViewState::EpisodeDetail { episode_id } => {
            wanted.extend(
                parent(state, episode_id)
                    .map(|(library, series)| (Some(library), series)),
            );
        }
        _ => {}
    }
    wanted
}

pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if !loads(state).loads.is_empty() {
        // Another session asks for itself. Its answers fence the old ones.
        let mut kept = std::mem::take(&mut loads_mut(state).loads);
        kept.retain(|_, load| load.authority.is_current(state));
        loads_mut(state).loads = kept;
    }
    if let Some(episode) = loads(state).unknown_end
        && state.domains.player.state.current_media_id
            != Some(MediaID::Episode(episode))
    {
        loads_mut(state).unknown_end = None;
    }
    let mut tasks = Vec::new();
    for (library, series) in wanted(state) {
        tasks.push(ensure(state, library, series));
    }
    tasks.push(finish_ended(state));
    Task::batch(tasks)
}
