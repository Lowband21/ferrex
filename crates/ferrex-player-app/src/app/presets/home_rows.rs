//! Synthetic native Home fixture served through the normal bounded API path.
//! Desktop and ten-foot share the same identities, summaries and artwork.
use super::*;
use crate::infra::preset_stubs::api::{HomeRowFixture, HomeRowsFixture};
use ferrex_core::api::types::{
    collection_authoring::CollectionBrowseQuery,
    discovery::{
        DiscoveryPlaybackHint, DiscoveryWatchState, DiscoveryWatchSummary,
    },
    home_rows::{
        HomeLibraryMediaKind, HomeRowKey, HomeRowMember, HomeRowPlaybackTarget,
    },
    media_cards::MediaCardSummary,
};

pub(super) fn install(state: &mut State, seed: &SeededLibraryState) {
    let grant = state.content_access.clone().expect("isolated preset grant");
    let movies = seed
        .movies
        .iter()
        .map(|m| HomeRowMember {
            media_id: MediaID::Movie(m.id),
            library_id: m.library_id,
            summary: Some(MediaCardSummary {
                title: m.title.to_string(),
                year: m
                    .details
                    .release_date
                    .as_ref()
                    .and_then(|date| date.get(..4)?.parse().ok()),
                synopsis: m
                    .details
                    .overview
                    .as_ref()
                    .map(|text| text.chars().take(200).collect()),
                poster_iid: m.details.primary_poster_iid,
                backdrop_iid: m.details.primary_backdrop_iid,
                theme_color: m.theme_color.clone(),
                available_seasons: None,
                number_of_seasons: None,
            }),
            watch: None,
            playback: None,
        })
        .collect::<Vec<_>>();
    let series = seed
        .series
        .iter()
        .map(|s| HomeRowMember {
            media_id: MediaID::Series(s.id),
            library_id: s.library_id,
            summary: Some(MediaCardSummary {
                title: s.title.to_string(),
                year: s
                    .details
                    .first_air_date
                    .as_ref()
                    .and_then(|date| date.get(..4)?.parse().ok()),
                synopsis: s
                    .details
                    .overview
                    .as_ref()
                    .map(|text| text.chars().take(200).collect()),
                poster_iid: s.details.primary_poster_iid,
                backdrop_iid: s.details.primary_backdrop_iid,
                theme_color: s.theme_color.clone(),
                available_seasons: s.details.available_seasons,
                number_of_seasons: s.details.number_of_seasons,
            }),
            watch: None,
            playback: None,
        })
        .collect::<Vec<_>>();

    let mut continuing = movies.clone();
    continuing.extend(series.clone());
    for (index, member) in continuing.iter_mut().enumerate() {
        let duration = match member.media_id {
            MediaID::Movie(_) => 7_200.0,
            _ => 2_880.0,
        };
        let position = 600.0 + index as f32 * 150.0;
        member.watch = Some(DiscoveryWatchSummary {
            state: DiscoveryWatchState::InProgress,
            progress: Some(position / duration),
            position_seconds: Some(position),
            duration_seconds: Some(duration),
            last_watched_epoch_seconds: Some(
                fixed_time(-(index as i64) * 60).timestamp(),
            ),
        });
        let (media_id, parent_series_id) = match member.media_id {
            MediaID::Movie(id) => (MediaID::Movie(id), None),
            MediaID::Series(id) => {
                // Deliberately resume the third episode, not a locally derived
                // next episode or the Series poster identity.
                let episode = seed
                    .episodes
                    .iter()
                    .filter(|e| e.series_id == id)
                    .nth(2)
                    .expect("third fixture episode");
                (MediaID::Episode(episode.id), Some(id))
            }
            _ => unreachable!("Home admits Movie/Series cards only"),
        };
        member.playback = Some(HomeRowPlaybackTarget {
            media_id,
            library_id: member.library_id,
            parent_series_id,
            hint: DiscoveryPlaybackHint::Resume,
            resume_position_seconds: Some(position),
        });
    }
    // Declare the exact default seed queries without depending on private UI
    // runtime internals. A different query remains explicitly unsupported.
    let mut rows = [
        HomeRowKey::ContinueWatching,
        HomeRowKey::RecentlyAddedMovies,
        HomeRowKey::RecentlyAddedSeries,
        HomeRowKey::RecentlyReleasedMovies,
        HomeRowKey::RecentlyReleasedSeries,
    ]
    .into_iter()
    .map(|key| HomeRowFixture {
        key,
        query: None,
        members: match key {
            HomeRowKey::ContinueWatching => continuing.clone(),
            HomeRowKey::RecentlyAddedMovies
            | HomeRowKey::RecentlyReleasedMovies => movies.clone(),
            HomeRowKey::RecentlyAddedSeries
            | HomeRowKey::RecentlyReleasedSeries => series.clone(),
            HomeRowKey::Library { .. } => unreachable!(),
        },
    })
    .collect::<Vec<_>>();
    for (library_id, media_kind, members) in [
        (seed.movies_library.id, HomeLibraryMediaKind::Movie, movies),
        (seed.series_library.id, HomeLibraryMediaKind::Series, series),
    ] {
        use ferrex_core::{
            player_prelude::{MediaTypeFilter, SortBy, SortOrder},
            query::types::{MediaFilters, SortCriteria},
        };
        rows.push(HomeRowFixture {
            key: HomeRowKey::Library {
                library_id,
                media_kind,
            },
            query: Some(CollectionBrowseQuery {
                filters: MediaFilters {
                    library_ids: vec![library_id.0],
                    media_type: Some(match media_kind {
                        HomeLibraryMediaKind::Movie => MediaTypeFilter::Movie,
                        HomeLibraryMediaKind::Series => MediaTypeFilter::Series,
                    }),
                    ..Default::default()
                },
                sort: SortCriteria {
                    primary: SortBy::Title,
                    order: SortOrder::Ascending,
                    secondary: None,
                },
                search: None,
                expression: None,
            }),
            members,
        });
    }
    let indices = catalog_indices::response(&grant);
    let api = Arc::new(crate::infra::preset_stubs::TestApiService::new(
        "http://127.0.0.1:9",
    ));
    api.set_content_access_snapshot(Some(grant));
    // Normal startup reads metadata through the API and replaces the initial
    // repository seed. Keep the declared library owners available after that
    // read; this supplies no full catalogue or rich-reference readiness.
    api.push_library(seed.movies_library.clone());
    api.push_library(seed.series_library.clone());
    api.set_media_reference_fixture(
        seed.movies
            .iter()
            .cloned()
            .map(|movie| Media::Movie(Box::new(movie)))
            .collect(),
    );
    api.set_home_rows_fixture(HomeRowsFixture {
        stamp: indices.stamp.clone(),
        rows,
    });
    api.set_all_library_indices_fixture(indices);
    state.api_service = api;
    state.domains.ui.state.tenfoot_home.focus_id =
        Some(TenFootFocusId::RailCard {
            rail: TenFootRailId(
                crate::domains::ui::home_rows::demand::RowKey {
                    carousel: CarouselKey::Custom("ContinueWatching"),
                    query: "home-v1".into(),
                },
            ),
            card: TenFootCardId::Media(
                crate::domains::ui::views::library_surface::MediaKey {
                    library_id: seed.movies_library.id,
                    media_id: MediaID::Movie(seed.movies[0].id),
                },
            ),
        });
}
