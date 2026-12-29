//! Episode selection helpers using explicit repository/watch-state inputs.
//!
//! What a series contains can only be told once the whole of it is loaded.
//! Until then these answer with [`RepositoryError::NotLoaded`], never as if
//! the series were empty.

use ferrex_core::player_prelude::{
    EpisodeID, SeasonID, SeriesID, UserWatchState,
};
use ferrex_model::{EpisodeReference, Media};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use ferrex_player_repository::{Accessor, ReadOnly};
use ferrex_presentation::play_intent::{
    self, EpisodeRow, MediaKey, ProgressFact, ProgressRow, ResumePolicy,
};

/// Express the policy delivered with the watch cache in the units used by
/// the shared presentation code. Older servers supply the default policy.
pub fn resume_policy(watch: Option<&UserWatchState>) -> ResumePolicy {
    let Some(watch) = watch else {
        return ResumePolicy::SERVER_DEFAULT;
    };
    let policy = watch.resume_policy;
    let defaults = ResumePolicy::SERVER_DEFAULT;
    let basis_points =
        |ratio: f32| (ratio.clamp(0.0, 1.0) * 10_000.0).round() as u32;
    ResumePolicy {
        completion_bp: basis_points(policy.completion_threshold),
        min_progress_bp: basis_points(policy.resume_min_progress_ratio),
        min_position_ms: play_intent::ms_from_seconds(f64::from(
            policy.resume_min_position_seconds,
        ))
        .unwrap_or(defaults.min_position_ms),
        min_remaining_ms: play_intent::ms_from_seconds(f64::from(
            policy.resume_min_remaining_seconds,
        ))
        .unwrap_or(defaults.min_remaining_ms),
    }
}

pub fn select_next_episode_for_series_with_repo(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    series_id: SeriesID,
) -> Option<EpisodeID> {
    let episodes = ordered_series_episodes(accessor, &series_id).ok()?;
    select_next_from_ordered_episodes(watch_state, &episodes)
}

pub fn select_first_episode_for_series_with_repo(
    accessor: &Accessor<ReadOnly>,
    series_id: SeriesID,
) -> Option<EpisodeID> {
    ordered_series_episodes(accessor, &series_id)
        .ok()?
        .first()
        .map(|episode| episode.id)
}

pub fn select_first_episode_for_season_with_repo(
    accessor: &Accessor<ReadOnly>,
    season_id: SeasonID,
) -> Option<EpisodeID> {
    let mut episodes = accessor.get_season_episodes(&season_id).ok()?;
    episodes.sort_by_key(|episode| episode.episode_number.value());
    episodes.first().map(|episode| episode.id)
}

pub fn select_next_episode_for_season_with_repo(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    season_id: SeasonID,
) -> Option<EpisodeID> {
    let mut episodes = accessor.get_season_episodes(&season_id).ok()?;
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
    let policy = resume_policy(watch_state);
    episodes
        .iter()
        .map(|episode| EpisodeRow {
            season_number: u32::from(episode.season_number.value()),
            episode_number: u32::from(episode.episode_number.value()),
            media: MediaKey(episode.id.to_uuid()),
            watch: play_intent::episode_watch(
                &episode_progress(watch_state, episode),
                &policy,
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
        Some(item)
            if item
                .ending_file_id
                .is_some_and(|file| file != episode.file.id) =>
        {
            ProgressFact::Absent
        }
        Some(item) => ProgressFact::Recorded {
            row: ProgressRow {
                protected_ending: item.ending_file_id.is_some(),
                ..ProgressRow::from_seconds(
                    f64::from(item.position),
                    f64::from(item.duration),
                    completed,
                    false,
                )
            },
        },
        None if completed => ProgressFact::Recorded {
            row: ProgressRow {
                protected_ending: false,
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
) -> RepositoryResult<Vec<EpisodeRow>> {
    let episodes = ordered_series_episodes(accessor, &series_id)?;
    Ok(episode_rows(watch_state, &episodes))
}

fn held_episode(
    accessor: &Accessor<ReadOnly>,
    episode_id: &EpisodeID,
) -> RepositoryResult<Box<EpisodeReference>> {
    match accessor.get(episode_id)? {
        Media::Episode(episode) => Ok(episode),
        _ => Err(RepositoryError::NotFound {
            entity_type: "Episode".into(),
            id: episode_id.to_string(),
        }),
    }
}

/// Resolve a ticket against this publication. A stale or incomplete
/// series must never create a shortcut past a missing episode.
pub fn ticket_episode_rows(
    accessor: &Accessor<ReadOnly>,
    watch_state: Option<&UserWatchState>,
    series: SeriesID,
    order: &ferrex_core::api::types::catalog::EpisodeSequence,
) -> RepositoryResult<Vec<EpisodeRow>> {
    let mut episodes = Vec::with_capacity(order.episodes.len());
    let mut seen = std::collections::HashSet::new();
    for id in &order.episodes {
        let episode = held_episode(accessor, &EpisodeID(*id))?;
        if episode.series_id != series || !seen.insert(*id) {
            return Ok(Vec::new());
        }
        episodes.push(*episode);
    }
    Ok(episode_rows(watch_state, &episodes))
}

pub fn ticket_neighbor(
    accessor: &Accessor<ReadOnly>,
    current: EpisodeID,
    order: &ferrex_core::api::types::catalog::EpisodeSequence,
    forward: bool,
) -> RepositoryResult<Option<EpisodeID>> {
    let Some(index) = order.episodes.iter().position(|id| *id == current.0)
    else {
        return Ok(None);
    };
    let index = if forward {
        Some(index + 1)
    } else {
        index.checked_sub(1)
    };
    let Some(candidate) = index.and_then(|i| order.episodes.get(i)) else {
        return Ok(None);
    };
    let neighbor = held_episode(accessor, &EpisodeID(*candidate))?;
    let here = held_episode(accessor, &current)?;
    Ok(
        (neighbor.series_id == here.series_id && neighbor.id != current)
            .then_some(neighbor.id),
    )
}

/// Every regular episode of a series in play order.
pub fn ordered_series_episodes(
    accessor: &Accessor<ReadOnly>,
    series_id: &SeriesID,
) -> RepositoryResult<Vec<EpisodeReference>> {
    let mut episodes = Vec::new();
    for season in accessor
        .get_series_seasons(series_id)?
        .iter()
        .filter(|season| season.season_number.value() != 0)
    {
        episodes.extend(accessor.get_season_episodes(&season.id)?);
    }
    episodes.sort_by_key(|episode| {
        (
            episode.season_number.value(),
            episode.episode_number.value(),
        )
    });
    Ok(episodes)
}

/// The episode that follows in play order, if there is one.
pub fn next_episode_by_order_with_repo(
    accessor: &Accessor<ReadOnly>,
    current_episode_id: EpisodeID,
) -> RepositoryResult<Option<EpisodeID>> {
    beside(accessor, current_episode_id, |index| index.checked_add(1))
}

/// The episode before this one in play order, if there is one.
pub fn previous_episode_by_order_with_repo(
    accessor: &Accessor<ReadOnly>,
    current_episode_id: EpisodeID,
) -> RepositoryResult<Option<EpisodeID>> {
    beside(accessor, current_episode_id, |index| index.checked_sub(1))
}

fn beside(
    accessor: &Accessor<ReadOnly>,
    current: EpisodeID,
    step: fn(usize) -> Option<usize>,
) -> RepositoryResult<Option<EpisodeID>> {
    let current = held_episode(accessor, &current)?;
    let episodes = ordered_series_episodes(accessor, &current.series_id)?;
    Ok(episodes
        .iter()
        .position(|episode| episode.id == current.id)
        .and_then(step)
        .and_then(|index| episodes.get(index))
        .map(|episode| episode.id))
}
