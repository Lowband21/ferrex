//! Episode selection helpers using explicit repository/watch-state inputs.

use ferrex_core::player_prelude::{
    EpisodeID, SeasonID, SeriesID, UserWatchState,
};
use ferrex_model::{EpisodeReference, Media};
use ferrex_player_library::repository::{Accessor, ReadOnly};
use ferrex_presentation::play_intent::{
    self, EpisodeRow, MediaKey, ProgressFact, ProgressRow, ResumePolicy,
};

pub fn select_next_episode_for_series_with_repo(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    series_id: SeriesID,
) -> Option<EpisodeID> {
    let episodes = ordered_series_episodes(accessor, &series_id);
    select_next_from_ordered_episodes(watch_state, &episodes)
}

pub fn select_first_episode_for_series_with_repo(
    accessor: &Accessor<ReadOnly>,
    series_id: SeriesID,
) -> Option<EpisodeID> {
    ordered_series_episodes(accessor, &series_id)
        .first()
        .map(|episode| episode.id)
}

pub fn select_first_episode_for_season_with_repo(
    accessor: &Accessor<ReadOnly>,
    season_id: SeasonID,
) -> Option<EpisodeID> {
    let mut episodes =
        accessor.get_season_episodes(&season_id).unwrap_or_default();
    episodes.sort_by_key(|episode| episode.episode_number.value());
    episodes.first().map(|episode| episode.id)
}

pub fn select_next_episode_for_season_with_repo(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    season_id: SeasonID,
) -> Option<EpisodeID> {
    let mut episodes =
        accessor.get_season_episodes(&season_id).unwrap_or_default();
    episodes.sort_by_key(|episode| episode.episode_number.value());
    select_next_from_ordered_episodes(watch_state, &episodes)
}

/// The shared next-episode rule (`ferrex_presentation::play_intent::next_episode`)
/// over local state: the first resumable episode, else the first unwatched
/// episode, else the first episode of `episodes` (D7).
///
/// `episodes` must already be in canonical play order: for a season, sorted
/// by episode number; for a series, the per-season lists concatenated and
/// stably sorted by (season number, episode number), as
/// `ordered_series_episodes` builds them. Callers that already hold such a
/// list use this directly instead of re-reading the repository.
pub fn select_next_from_ordered_episodes(
    watch_state: Option<&UserWatchState>,
    episodes: &[ferrex_core::player_prelude::EpisodeReference],
) -> Option<EpisodeID> {
    play_intent::next_episode(&episode_rows(watch_state, episodes), None)
        .map(|key| EpisodeID(key.0))
}

/// Watch states for `episodes`, kept in their given order, classified by the
/// shared rule under the server's resume thresholds (D7, D9): an episode with
/// progress below them counts as unwatched, as the server's next-up counts it.
pub fn episode_rows(
    watch_state: Option<&UserWatchState>,
    episodes: &[ferrex_core::player_prelude::EpisodeReference],
) -> Vec<EpisodeRow> {
    episodes
        .iter()
        .map(|episode| EpisodeRow {
            season_number: u32::from(episode.season_number.value()),
            episode_number: u32::from(episode.episode_number.value()),
            media: MediaKey(episode.id.to_uuid()),
            watch: play_intent::episode_watch(
                &episode_progress(watch_state, episode),
                &ResumePolicy::SERVER_DEFAULT,
            ),
        })
        .collect()
}

/// One episode's progress as the local watch cache records it.
fn episode_progress(
    watch_state: Option<&UserWatchState>,
    episode: &ferrex_core::player_prelude::EpisodeReference,
) -> ProgressFact {
    let Some(watch) = watch_state else {
        return ProgressFact::Absent;
    };
    let id = episode.id.to_uuid();
    let completed = watch.completed.contains(&id);
    match watch.in_progress.get(&id) {
        Some(item) => ProgressFact::Recorded {
            row: ProgressRow::from_seconds(
                f64::from(item.position),
                f64::from(item.duration),
                completed,
                false,
            ),
        },
        None if completed => ProgressFact::Recorded {
            row: ProgressRow {
                position_ms: 0,
                duration_ms: None,
                completed: true,
                pending_mutation: false,
            },
        },
        None => ProgressFact::Absent,
    }
}

/// A series' episodes in canonical play order, with their watch states.
pub fn series_episode_rows_with_repo(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    series_id: SeriesID,
) -> Vec<EpisodeRow> {
    episode_rows(watch_state, &ordered_series_episodes(accessor, &series_id))
}

fn resolve_episode_using_accessor(
    accessor: &Accessor<ReadOnly>,
    episode_id: &EpisodeID,
) -> Option<Box<EpisodeReference>> {
    accessor.get(episode_id).ok().and_then(|media| match media {
        Media::Episode(episode) => Some(episode),
        _ => None,
    })
}

pub fn ordered_series_episodes(
    accessor: &Accessor<ReadOnly>,
    series_id: &SeriesID,
) -> Vec<ferrex_core::player_prelude::EpisodeReference> {
    let seasons = accessor.get_series_seasons(series_id).unwrap_or_default();
    let mut episodes = Vec::new();
    for season in seasons
        .iter()
        .filter(|season| season.season_number.value() != 0)
    {
        let mut eps =
            accessor.get_season_episodes(&season.id).unwrap_or_default();
        eps.sort_by_key(|episode| episode.episode_number.value());
        episodes.extend(eps);
    }
    episodes.sort_by_key(|episode| {
        (
            episode.season_number.value(),
            episode.episode_number.value(),
        )
    });
    episodes
}

pub fn next_episode_by_order_with_repo(
    accessor: &Accessor<ReadOnly>,
    current_episode_id: EpisodeID,
) -> Option<EpisodeID> {
    let current =
        resolve_episode_using_accessor(accessor, &current_episode_id)?;
    let episodes = ordered_series_episodes(accessor, &current.series_id);

    if let Some(idx) =
        episodes.iter().position(|episode| episode.id == current.id)
        && idx + 1 < episodes.len()
    {
        return Some(episodes[idx + 1].id);
    }
    None
}

pub fn previous_episode_by_order_with_repo(
    accessor: &Accessor<ReadOnly>,
    current_episode_id: EpisodeID,
) -> Option<EpisodeID> {
    let current =
        resolve_episode_using_accessor(accessor, &current_episode_id)?;
    let episodes = ordered_series_episodes(accessor, &current.series_id);

    if let Some(idx) =
        episodes.iter().position(|episode| episode.id == current.id)
        && idx > 0
    {
        return Some(episodes[idx - 1].id);
    }
    None
}
