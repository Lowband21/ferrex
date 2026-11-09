//! Episode selection helpers using explicit repository/watch-state inputs.

use ferrex_core::player_prelude::{
    EpisodeID, SeasonID, SeriesID, UserWatchState,
};
use ferrex_model::{EpisodeReference, Media};
use ferrex_player_library::repository::{Accessor, ReadOnly};
use ferrex_presentation::play_intent::{
    self, EpisodeRow, EpisodeWatch, MediaKey,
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
/// over local state: the first in-progress episode, else the first unwatched
/// episode, else the first episode of `episodes`.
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

/// Watch states for `episodes`, kept in their given order.
pub fn episode_rows(
    watch_state: Option<&UserWatchState>,
    episodes: &[ferrex_core::player_prelude::EpisodeReference],
) -> Vec<EpisodeRow> {
    episodes
        .iter()
        .map(|episode| {
            let id = episode.id.to_uuid();
            let watch = match watch_state {
                Some(watch) if watch.in_progress.contains_key(&id) => {
                    EpisodeWatch::InProgress
                }
                Some(watch) if watch.completed.contains(&id) => {
                    EpisodeWatch::Completed
                }
                _ => EpisodeWatch::Unwatched,
            };
            EpisodeRow {
                media: MediaKey(id),
                watch,
            }
        })
        .collect()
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

fn ordered_series_episodes(
    accessor: &Accessor<ReadOnly>,
    series_id: &SeriesID,
) -> Vec<ferrex_core::player_prelude::EpisodeReference> {
    let seasons = accessor.get_series_seasons(series_id).unwrap_or_default();
    let mut episodes = Vec::new();
    for season in &seasons {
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
