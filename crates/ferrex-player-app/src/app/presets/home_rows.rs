//! Explicit fixture rows rendered by the production Home composition.
use super::*;
use ferrex_core::api::types::{
    discovery::{
        DiscoveryItem, DiscoveryMediaType, DiscoveryPlaybackAction,
        DiscoveryPlaybackHint, DiscoveryWatchState, DiscoveryWatchSummary,
    },
    home::{HomeRow, HomeRowKind, HomeRowState},
};

pub(super) fn install(state: &mut State, seed: &SeededLibraryState) {
    let api =
        Arc::new(ferrex_player_ui::infra::preset_stubs::TestApiService::new(
            "http://127.0.0.1:9",
        ));
    install_with_api(state, seed, api)
}

/// Keep Home, Browse and Save on the same isolated service and media IDs.
pub(super) fn install_with_api(
    state: &mut State,
    seed: &SeededLibraryState,
    api: Arc<ferrex_player_ui::infra::preset_stubs::TestApiService>,
) {
    let grant = state.content_access.clone().expect("isolated preset grant");
    let movies = seed
        .movies
        .iter()
        .map(|movie| {
            let mut item = DiscoveryItem::new(
                MediaID::Movie(movie.id),
                movie.title.to_string(),
            );
            item.poster_iid = movie.details.primary_poster_iid;
            item.backdrop_iid = movie.details.primary_backdrop_iid;
            item.release_date = movie.details.release_date.clone();
            item.release_year = item
                .release_date
                .as_ref()
                .and_then(|date| date.get(..4)?.parse().ok());
            item
        })
        .collect::<Vec<_>>();
    let series = seed
        .series
        .iter()
        .map(|series| {
            let mut item = DiscoveryItem::new(
                MediaID::Series(series.id),
                series.title.to_string(),
            );
            item.poster_iid = series.details.primary_poster_iid;
            item.backdrop_iid = series.details.primary_backdrop_iid;
            item.release_date = series.details.first_air_date.clone();
            item.release_year = item
                .release_date
                .as_ref()
                .and_then(|date| date.get(..4)?.parse().ok());
            item
        })
        .collect::<Vec<_>>();
    let mut continuing = movies.iter().take(2).cloned().collect::<Vec<_>>();
    continuing.extend(series.iter().take(1).cloned());
    for (index, item) in continuing.iter_mut().enumerate() {
        let duration = if matches!(item.media_id, MediaID::Movie(_)) {
            7_200.0
        } else {
            2_880.0
        };
        let position = 600.0 + index as f32 * 150.0;
        item.watch = Some(DiscoveryWatchSummary {
            state: DiscoveryWatchState::InProgress,
            progress: Some(position / duration),
            position_seconds: Some(position),
            duration_seconds: Some(duration),
            last_watched_epoch_seconds: Some(
                fixed_time(-(index as i64) * 60).timestamp(),
            ),
        });
        let target = match item.media_id {
            MediaID::Movie(id) => {
                Some((id.to_uuid(), DiscoveryMediaType::Movie))
            }
            MediaID::Series(id) => seed
                .episodes
                .iter()
                .filter(|e| e.series_id == id)
                .nth(2)
                .map(|e| (e.id.to_uuid(), DiscoveryMediaType::Episode)),
            _ => None,
        };
        item.playback = target.map(|(target_media_id, target_media_type)| {
            DiscoveryPlaybackAction {
                target_media_id,
                target_media_type,
                hint: DiscoveryPlaybackHint::Resume,
            }
        });
    }
    let rows = [
        (
            "continue_watching",
            "Continue Watching",
            HomeRowKind::ContinueWatching,
            continuing,
        ),
        (
            "recently_added_movies",
            "Recently Added Movies",
            HomeRowKind::Collection,
            movies.clone(),
        ),
        (
            "recently_added_series",
            "Recently Added Series",
            HomeRowKind::Collection,
            series.clone(),
        ),
        (
            "recently_released_movies",
            "Recently Released Movies",
            HomeRowKind::Collection,
            movies.into_iter().rev().collect(),
        ),
        (
            "recently_released_series",
            "Recently Released Series",
            HomeRowKind::Collection,
            series.into_iter().rev().collect(),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(position, (key, title, kind, items))| HomeRow {
        row_key: key.into(),
        kind,
        title: title.into(),
        reason: None,
        collection_id: None,
        definition_revision: None,
        position: position as u32,
        pinned: false,
        hidden: false,
        state: if items.is_empty() {
            HomeRowState::Empty
        } else {
            HomeRowState::Ready
        },
        items,
        evaluated_at: None,
        can_copy: false,
        unavailable_reason: None,
        source: None,
    })
    .collect();
    let indices = catalog_indices::for_seed(&grant, seed);
    api.set_content_access_snapshot(Some(grant.snapshot().clone()));
    api.push_library(seed.movies_library.clone());
    api.push_library(seed.series_library.clone());
    api.set_media_reference_fixture(
        seed.movies
            .iter()
            .cloned()
            .map(|movie| Media::Movie(Box::new(movie)))
            .collect(),
    );
    api.set_all_library_indices_fixture(indices);
    // The Home preset replaces the bootstrap stub with its own catalogue.
    // Settings in this preview must still use the same isolated service.
    state.domains.settings.api_service = api.clone();
    state.api_service = api;
    state.domains.ui.state.tenfoot_home.focus_id = None;
    ferrex_player_ui::domains::ui::home_rows::install_preview_rows(state, rows);
}
