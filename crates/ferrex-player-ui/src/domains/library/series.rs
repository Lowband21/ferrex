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
    sync::Arc,
    time::{Duration, Instant},
};

use ferrex_core::player_prelude::{
    EpisodeID, LibraryId, Media, MediaID, SeasonID, SeriesBundleResponse,
    SeriesID,
};
use ferrex_player_api::{
    media_references::{HydratedReference, ReferenceHydrationRequest},
    services::api::ApiService,
};
use ferrex_player_playback::{
    messages::PlayerMessage, update::PlaybackUiShell,
};
use iced::Task;
use rkyv::util::AlignedVec;
use uuid::Uuid;

use crate::{
    activity::{Activity, activity},
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::{
        player::{queue, update::name_title},
        ui::{
            types::ViewState,
            update_handlers::navigation_updates::prepare_series_selection,
            views::virtual_carousel::types::CarouselKey,
        },
    },
    state::State,
};

/// How long the end of an episode waits to learn what follows it.
pub(crate) const END_WAIT: Duration = Duration::from_secs(8);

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

/// What a load starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wanted {
    Series(SeriesID),
    /// An episode that this device does not hold, so only the server can say
    /// which series it belongs to. The companion app starts such a one, and
    /// the library forgets what plays whenever it is read again.
    SeriesOf(EpisodeID),
}

impl Wanted {
    fn title(self) -> MediaID {
        match self {
            Self::Series(id) => MediaID::Series(id),
            Self::SeriesOf(id) => MediaID::Episode(id),
        }
    }
}

#[derive(Debug, Default)]
pub struct SeriesLoads {
    loads: HashMap<Wanted, Load>,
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
        wanted: Wanted,
        result: Result<SeriesBundle, String>,
    },
    /// The player reached the end of an episode and cannot tell what follows.
    Ended { episode: EpisodeID, attempt: u64 },
    /// A wait is over. The reconciler after this update decides what is due.
    Due,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loaded { wanted, result, .. } => {
                write!(f, "Loaded({wanted:?}, {result:?})")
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
    progress(state, Wanted::Series(series))
}

/// How far the load of a series is that this device does not hold whole.
fn progress(state: &State, wanted: Wanted) -> SeriesStatus {
    match loads(state).loads.get(&wanted) {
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

/// What to load for an episode, and from which library if that is known.
fn series_of(state: &State, episode: EpisodeID) -> (Option<LibraryId>, Wanted) {
    match parent(state, episode) {
        Some((library, series)) => (Some(library), Wanted::Series(series)),
        None => (None, Wanted::SeriesOf(episode)),
    }
}

pub fn status_of_episode(state: &State, episode: EpisodeID) -> SeriesStatus {
    match series_of(state, episode) {
        (_, Wanted::Series(series)) => status(state, series),
        (_, unknown) => progress(state, unknown),
    }
}

/// The series of the episode that plays. A film has none, and in a channel the
/// server says what follows.
pub fn playing(state: &State) -> Option<SeriesStatus> {
    let player = &state.domains.player.state;
    let Some(MediaID::Episode(episode)) = player.current_media_id else {
        return None;
    };
    (activity(state) != Activity::Channel)
        .then(|| status_of_episode(state, episode))
}

/// Whether `episode` ended and its series could not be loaded in time.
pub(crate) fn unknown_end(state: &State) -> Option<EpisodeID> {
    loads(state).unknown_end
}

/// A whole series, checked against the library and series it was asked for.
/// There is no other way to hold one, so nothing unchecked gets installed.
#[derive(Clone)]
pub struct SeriesBundle {
    library: LibraryId,
    series: SeriesID,
    bytes: AlignedVec,
}

impl std::fmt::Debug for SeriesBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SeriesBundle({:?}, {} B)", self.series, self.bytes.len())
    }
}

impl SeriesBundle {
    pub(crate) fn check(
        library: LibraryId,
        series: SeriesID,
        bytes: AlignedVec,
    ) -> Result<Self, String> {
        let bundle = rkyv::access::<
            rkyv::Archived<SeriesBundleResponse>,
            rkyv::rancor::Error,
        >(&bytes)
        .map_err(|e| e.to_string())?;
        let seasons = bundle
            .seasons
            .iter()
            .map(|s| s.id.to_uuid())
            .collect::<std::collections::HashSet<_>>();
        if bundle.library_id.as_uuid() != library.0
            || bundle.series_id.to_uuid() != series.0
            || bundle.series.library_id.as_uuid() != library.0
            || bundle.series.id.to_uuid() != series.0
            || bundle.seasons.iter().any(|s| {
                s.library_id.as_uuid() != library.0
                    || s.series_id.to_uuid() != series.0
            })
            || bundle.episodes.iter().any(|e| {
                e.library_id.as_uuid() != library.0
                    || e.series_id.to_uuid() != series.0
                    || !seasons.contains(&e.season_id.to_uuid())
            })
        {
            return Err("Series ownership changed".into());
        }
        Ok(Self {
            library,
            series,
            bytes,
        })
    }

    pub(crate) fn library(&self) -> LibraryId {
        self.library
    }

    pub(crate) fn archived(&self) -> &rkyv::Archived<SeriesBundleResponse> {
        rkyv::access::<
            rkyv::Archived<SeriesBundleResponse>,
            rkyv::rancor::Error,
        >(&self.bytes)
        .expect("a bundle is checked when it arrives")
    }

    pub(crate) fn model(&self) -> Result<SeriesBundleResponse, String> {
        rkyv::from_bytes::<SeriesBundleResponse, rkyv::rancor::Error>(
            &self.bytes,
        )
        .map_err(|e| e.to_string())
    }

    pub(crate) fn into_bytes(self) -> AlignedVec {
        self.bytes
    }
}

/// The one request for a whole series.
pub(crate) async fn fetch(
    api: Arc<dyn ApiService>,
    library: LibraryId,
    series: SeriesID,
) -> Result<SeriesBundle, String> {
    let bytes = api
        .fetch_series_bundle(library, series)
        .await
        .map_err(|e| e.to_string())?;
    SeriesBundle::check(library, series, bytes)
}

/// Replace what the library holds of a series with the whole of it.
pub(crate) fn install(
    state: &mut State,
    bundle: SeriesBundle,
) -> Result<(), String> {
    let SeriesBundle {
        library,
        series,
        bytes,
    } = bundle;
    let permitted = state
        .content_access
        .as_ref()
        .is_some_and(|grant| grant.permitted_library_ids.contains(&library));
    if !permitted {
        return Err("The library is not available to this account".into());
    }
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
    recount_rows(state, series, &outcome.season_ids);
    Ok(())
}

/// A page can be open before its series arrives, and its rows were counted when
/// it opened.
fn recount_rows(state: &mut State, series: SeriesID, seasons: &[Uuid]) {
    let ui = &mut state.domains.ui.state;
    let mut filled = false;
    for key in ui.carousel_registry.keys() {
        let total = match key {
            CarouselKey::ShowSeasons(id) if id == series.0 => ui
                .repo_accessor
                .get_series_seasons(&series)
                .map(|seasons| seasons.len()),
            CarouselKey::SeasonEpisodes(id)
            | CarouselKey::DetailEpisodeSiblings(id)
                if seasons.contains(&id) =>
            {
                ui.repo_accessor
                    .get_season_episodes(&SeasonID(id))
                    .map(|episodes| episodes.len())
            }
            _ => continue,
        };
        if let Ok(total) = total
            && let Some(row) = ui.carousel_registry.get_mut(&key)
            && row.total_items != total
        {
            filled |= row.total_items == 0;
            row.set_total_items(total);
        }
    }
    if filled {
        // As if the page had opened just now, the selected episode shows.
        let top = ui.navigation.view().top.clone();
        prepare_series_selection(state, &top);
    }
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

/// Load a series unless it is here, on its way or failed a moment ago.
fn ensure(
    state: &mut State,
    library: Option<LibraryId>,
    wanted: Wanted,
) -> Task<DomainMessage> {
    if let Wanted::Series(series) = wanted
        && status(state, series) == SeriesStatus::Loaded
    {
        loads_mut(state).loads.remove(&wanted);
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
    let failures = match loads(state).loads.get(&wanted) {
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
    let known = match wanted {
        Wanted::Series(series) => library
            .or_else(|| {
                let id = MediaID::Series(series);
                let yoke = repo.get_series_yoke(&id).ok()?;
                Some(LibraryId(yoke.get().library_id.as_uuid()))
            })
            .map(|library| (library, series)),
        Wanted::SeriesOf(_) => None,
    };
    let request = Uuid::new_v4();
    let api = state.api_service.clone();
    // A page can outlast the library it was opened from. Then only the server
    // knows which library holds its series.
    let owner = known.is_none().then(|| {
        let lookup = ReferenceHydrationRequest {
            request_id: request,
            authority: grant,
            media_ids: vec![wanted.title()],
        };
        (api.hydrate_media_references(lookup.clone()), lookup)
    });
    loads_mut(state).loads.insert(
        wanted,
        Load {
            authority,
            failures,
            phase: Phase::Pending(request),
        },
    );
    Task::perform(
        async move {
            let found = match owner {
                Some((read, lookup)) => {
                    let found = read.await.map_err(|e| e.to_string())?;
                    lookup
                        .validate_response(&found)
                        .map_err(|e| e.to_string())?;
                    found.items.into_iter().find_map(|i| belongs(wanted, i))
                }
                None => known,
            };
            let (library, series) = found.ok_or("It no longer exists")?;
            fetch(api, library, series).await
        },
        move |result| {
            DomainMessage::LibrarySeries(Message::Loaded {
                request,
                wanted,
                result,
            })
        },
    )
}

/// The library and series that the server names for a title.
fn belongs(
    wanted: Wanted,
    found: HydratedReference,
) -> Option<(LibraryId, SeriesID)> {
    if found.media_id != wanted.title() {
        return None;
    }
    let series = match (wanted, found.media) {
        (Wanted::Series(series), _) => series,
        (Wanted::SeriesOf(_), Some(Media::Episode(episode))) => {
            episode.series_id
        }
        _ => return None,
    };
    Some((found.library_id?, series))
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Loaded {
            request,
            wanted,
            result,
        } => {
            let pending = loads(state).loads.get(&wanted).is_some_and(|load| {
                matches!(load.phase, Phase::Pending(id) if id == request)
                    && load.authority.is_current(state)
            });
            if !pending {
                return Task::none();
            }
            let installed = result
                .and_then(|bundle| install(state, bundle))
                .and_then(|()| match wanted {
                    // Asking again at once would never end.
                    Wanted::SeriesOf(id) if parent(state, id).is_none() => {
                        Err("The series does not list the episode".into())
                    }
                    _ => Ok(()),
                });
            let Err(error) = installed else {
                loads_mut(state).loads.remove(&wanted);
                // A paused player says nothing that would refresh these.
                queue::refresh(state);
                name_title(state);
                return Task::none();
            };
            log::warn!("[Library] {wanted:?} did not load: {error}");
            let Some(load) = loads_mut(state).loads.get_mut(&wanted) else {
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
            retry_ending(state, episode);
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

/// A deliberate Retry at an ending need not wait out a background delay.
pub(crate) fn retry_ending(state: &mut State, episode: EpisodeID) {
    if loads(state).unknown_end == Some(episode) {
        loads_mut(state).unknown_end = None;
    }
    if status_of_episode(state, episode) == SeriesStatus::Failed {
        let (_, wanted) = series_of(state, episode);
        loads_mut(state).loads.remove(&wanted);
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
fn wanted(state: &State) -> Vec<(Option<LibraryId>, Wanted)> {
    let mut wanted = Vec::new();
    let player = &state.domains.player.state;
    if let Some(MediaID::Episode(episode)) = player.current_media_id
        && activity(state) != Activity::Channel
    {
        wanted.push(series_of(state, episode));
    }
    match state.domains.ui.state.view {
        ViewState::SeriesDetail { series_id }
        | ViewState::SeasonDetail { series_id, .. } => {
            wanted.push((None, Wanted::Series(series_id)));
        }
        ViewState::EpisodeDetail { episode_id } => {
            wanted.push(series_of(state, episode_id));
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
    for (library, wanted) in wanted(state) {
        tasks.push(ensure(state, library, wanted));
    }
    tasks.push(finish_ended(state));
    Task::batch(tasks)
}
