//! Explicit prebuilt server response for declared native screenshot fixtures.
//! Production never creates a combined index from client catalogue cards.
use super::*;
use ferrex_core::api::types::{catalog_indices::*, collection_authoring::*};

pub(super) fn response(
    grant: &ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> AllLibraryIndicesResponse {
    for_seed(grant, &seeded_media())
}

// Match the server's title order before computing the fixture's
// membership proof. The cards still carry their full display titles.
fn title_key(title: &str) -> &str {
    title
        .strip_prefix("the")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(title)
}

pub(super) fn for_seed(
    grant: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    seed: &SeededLibraryState,
) -> AllLibraryIndicesResponse {
    index(grant, seed, false)
}

/// Add titles asks for a movie index and then resolves the returned cards.
/// Both reads belong to the same account, library and catalogue revision.
pub(super) fn movie_choices(
    api: &ferrex_player_ui::infra::preset_stubs::TestApiService,
    grant: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    seed: &SeededLibraryState,
) {
    use ferrex_core::api::types::{
        home_rows::{HomeRowKey, HomeRowMember},
        media_cards::MediaCardSummary,
    };
    use ferrex_player_api::testing::stubs::api::{
        HomeRowFixture, HomeRowsFixture,
    };
    let movies = index(grant, seed, true);
    let members = seed
        .movies
        .iter()
        .map(|movie| {
            let details = &movie.details;
            HomeRowMember {
                library_id: movie.library_id,
                media_id: MediaID::Movie(movie.id),
                summary: Some(MediaCardSummary {
                    facts: Default::default(),
                    title: movie.title.to_string(),
                    year: details
                        .release_date
                        .as_ref()
                        .and_then(|date| date.get(..4)?.parse().ok()),
                    synopsis: None,
                    poster_iid: details.primary_poster_iid,
                    backdrop_iid: details.primary_backdrop_iid,
                    theme_color: None,
                    available_seasons: None,
                    number_of_seasons: None,
                }),
                watch: None,
                playback: None,
            }
        })
        .collect();
    api.set_home_rows_fixture(HomeRowsFixture {
        stamp: movies.stamp.clone(),
        rows: vec![HomeRowFixture {
            key: HomeRowKey::RecentlyAddedMovies,
            query: None,
            members,
        }],
    });
    api.set_all_library_indices_fixture(movies);
}

fn index(
    grant: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    seed: &SeededLibraryState,
    movies_only: bool,
) -> AllLibraryIndicesResponse {
    let mut entries = seed
        .movies
        .iter()
        .map(|m| {
            (
                m.title.to_string().to_lowercase(),
                CatalogIndexEntry {
                    library_id: m.library_id,
                    media_id: MediaID::Movie(m.id),
                },
            )
        })
        .chain(seed.series.iter().filter(|_| !movies_only).map(|m| {
            (
                m.title.to_string().to_lowercase(),
                CatalogIndexEntry {
                    library_id: m.library_id,
                    media_id: MediaID::Series(m.id),
                },
            )
        }))
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| title_key(&a.0).cmp(title_key(&b.0)));
    let items = entries
        .into_iter()
        .map(|(_, entry)| entry)
        .collect::<Vec<_>>();
    let movies = items
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            matches!(m.media_id, MediaID::Movie(_)).then_some(i as u32)
        })
        .collect::<Vec<_>>();
    let series = items
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            matches!(m.media_id, MediaID::Series(_)).then_some(i as u32)
        })
        .collect::<Vec<_>>();
    let query = CollectionBrowseQuery {
        filters: ferrex_core::query::types::MediaFilters {
            media_type: movies_only
                .then_some(ferrex_core::query::types::MediaTypeFilter::Movie),
            library_ids: grant
                .permitted_library_ids
                .iter()
                .map(|id| id.0)
                .collect(),
            ..Default::default()
        },
        search: None,
        expression: None,
        sort: Default::default(),
    };
    let ids = items.iter().map(|item| item.media_id).collect::<Vec<_>>();
    let observation = BrowseCollectionObservation {
        query_hash: ferrex_core::application::lab_selection::canonical_hash(
            &query,
        )
        .unwrap(),
        authority: CollectionAuthoringAuthority {
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        },
        ordered_membership_hash:
            ferrex_core::application::lab_selection::canonical_hash(&ids)
                .unwrap(),
        member_count: items.len(),
    };
    AllLibraryIndicesResponse {
        sort_groups: vec![],
        sort_values: vec![],
        schema_version: 1,
        request_id: Uuid::new_v4(),
        stamp: AllLibraryIndexStamp {
            account_id: grant.account_id,
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
            catalog_sequence: 1,
            watch_sequence: 1,
        },
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: movies.len(),
                matched: movies.len(),
            },
            series: CatalogPartitionCount {
                total: series.len(),
                matched: series.len(),
            },
        },
        items,
        movies,
        series,
        complete: true,
        normalized_query: Some(query),
        observation: Some(observation),
    }
}
