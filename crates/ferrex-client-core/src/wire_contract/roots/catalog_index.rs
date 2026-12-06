//! `POST /api/v1/libraries/indices/all`.
//!
//! Each answer is what the server (ferrex-core `indices/catalog.rs`,
//! `all_prepared_on` and `observation`) writes for a request this client
//! sends: the default query (title, ascending, no filter) for both kinds over
//! every library the session may read, as Android's
//! `LibraryCatalogRequest.forCollection` asks. An unfiltered query matches its
//! whole scope, so each partition's total is its matched count, and the
//! observation's hashes are the canonical hashes of the normalized query and
//! of the media IDs in order.
//!
//! The capabilities (`GET /api/v1/libraries/indices/capabilities`) are its
//! own root: `catalog::capabilities()` as the handler serialises it, and an
//! older server's.
use super::{STATUS, id, media_ids};
use crate::{
    catalog_index::{
        CatalogFilterMode, CatalogIndex, CatalogIndexCapabilities,
    },
    response::ResponseError,
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::{
    api::types::{
        catalog_indices::{
            ALL_LIBRARY_INDEX_LIMIT, ALL_LIBRARY_INDEX_VERSION,
            AllLibraryIndexStamp, AllLibraryIndicesResponse, CatalogIndexEntry,
            CatalogIndicesCapabilities, CatalogPartitionCount,
            CatalogPartitionCounts,
        },
        collection_authoring::{
            BrowseCollectionObservation, CollectionAuthoringAuthority,
            CollectionBrowseQuery,
        },
    },
    canonical::canonical_hash,
    query::types::{MediaFilters, SortBy, SortCriteria},
    types::{LibraryId, MediaID, MovieID, SeriesID},
};

pub(super) fn root() -> Root {
    Root {
        name: "catalog_index",
        what: "POST /api/v1/libraries/indices/all, ApiResponse<AllLibraryIndicesResponse> (CatalogIndex::decode)",
        fixtures,
        decode,
        enums,
        refused: &[
            ("$.data.items[].media_id", "Season"),
            ("$.data.items[].media_id", "Episode"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.normalized_query",
            "CollectionBrowseQuery, a request type that refuses an unknown key at any depth; its own shape belongs to the collection-authoring family",
        )],
        sets: &[],
        maps: &[],
    }
}

fn decode(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<String, ResponseError> {
    let index = CatalogIndex::decode(status, retry_after, body)?;
    Ok(format!(
        "{:#?}\n{:#?}\n",
        index.summary(),
        index.window(0, u32::MAX)
    ))
}

fn enums() -> Vec<(&'static str, Enum)> {
    vec![("$.data.items[].media_id", media_ids())]
}

fn stamp() -> AllLibraryIndexStamp {
    AllLibraryIndexStamp {
        account_id: id(0xacc),
        server_id: id(0x5e),
        policy_revision: 7,
        corpus_revision: 11,
        catalog_sequence: 42,
        watch_sequence: 9,
    }
}

fn fixtures() -> Vec<Fixture> {
    // A library holds one kind, as the server's library types allow: …a1
    // the movies, …a2 the series.
    let (movies, shows) = (LibraryId(id(0xa1)), LibraryId(id(0xa2)));
    let stamp = stamp();
    let items = vec![
        CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(id(0x101))),
            library_id: movies,
        },
        CatalogIndexEntry {
            media_id: MediaID::Series(SeriesID(id(0x201))),
            library_id: shows,
        },
        CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(id(0x102))),
            library_id: movies,
        },
    ];
    // The server's normalize: the session's libraries in order, both kinds,
    // the default sort.
    let query = CollectionBrowseQuery {
        filters: MediaFilters {
            library_ids: vec![movies.0, shows.0],
            ..MediaFilters::default()
        },
        search: None,
        expression: None,
        sort: SortCriteria::default(),
    };
    let ids: Vec<MediaID> = items.iter().map(|item| item.media_id).collect();
    let observation = BrowseCollectionObservation {
        query_hash: canonical_hash(&query).expect("a query hashes"),
        authority: CollectionAuthoringAuthority {
            server_id: stamp.server_id,
            policy_revision: stamp.policy_revision,
            corpus_revision: stamp.corpus_revision,
        },
        ordered_membership_hash: canonical_hash(&ids).expect("IDs hash"),
        member_count: items.len(),
    };
    let all_libraries = AllLibraryIndicesResponse {
        schema_version: ALL_LIBRARY_INDEX_VERSION,
        request_id: id(0xbeef),
        stamp: stamp.clone(),
        items,
        movies: vec![0, 2],
        series: vec![1],
        // An unfiltered query matches every ready entry of its scope.
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: 2,
                matched: 2,
            },
            series: CatalogPartitionCount {
                total: 1,
                matched: 1,
            },
        },
        complete: true,
        normalized_query: Some(query),
        observation: Some(observation),
    };
    // A session that may read no library: no query and no observation.
    let no_library = AllLibraryIndicesResponse {
        schema_version: ALL_LIBRARY_INDEX_VERSION,
        request_id: id(0xbef0),
        stamp,
        items: vec![],
        movies: vec![],
        series: vec![],
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: 0,
                matched: 0,
            },
            series: CatalogPartitionCount {
                total: 0,
                matched: 0,
            },
        },
        complete: true,
        normalized_query: None,
        observation: None,
    };
    vec![
        Fixture::success("all_libraries", all_libraries),
        Fixture::success("no_readable_library", no_library),
    ]
}

pub(super) fn capabilities_root() -> Root {
    Root {
        name: "catalog_index_capabilities",
        what: "GET /api/v1/libraries/indices/capabilities, ApiResponse<CatalogIndicesCapabilities> (CatalogIndexCapabilities::decode)",
        fixtures: capability_fixtures,
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                CatalogIndexCapabilities::decode(status, retry_after, body)?
            ))
        },
        enums: || {
            vec![
                ("$.data.supported_sorts[]", sorts()),
                ("$.data.supported_filter_modes[]", filter_modes()),
            ]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

/// `SortBy`, as `supported_sorts` lists it.
fn sorts() -> Enum {
    let all = [
        SortBy::Title,
        SortBy::DateAdded,
        SortBy::CreatedAt,
        SortBy::ReleaseDate,
        SortBy::LastWatched,
        SortBy::WatchProgress,
        SortBy::Rating,
        SortBy::Runtime,
        SortBy::Popularity,
        SortBy::Bitrate,
        SortBy::FileSize,
        SortBy::ContentRating,
        SortBy::Resolution,
    ];
    for sort in &all {
        match sort {
            SortBy::Title
            | SortBy::DateAdded
            | SortBy::CreatedAt
            | SortBy::ReleaseDate
            | SortBy::LastWatched
            | SortBy::WatchProgress
            | SortBy::Rating
            | SortBy::Runtime
            | SortBy::Popularity
            | SortBy::Bitrate
            | SortBy::FileSize
            | SortBy::ContentRating
            | SortBy::Resolution => {}
        }
    }
    Enum::new("SortBy", Tagging::Unit, all)
}

/// The filter modes this client offers. The server's type lists them as
/// free strings, so the registry is this crate's own.
fn filter_modes() -> Enum {
    Enum::new(
        "CatalogFilterMode",
        Tagging::Unit,
        CatalogFilterMode::ALL.map(CatalogFilterMode::wire),
    )
}

/// `catalog::capabilities()` (ferrex-core indices/catalog.rs), restated:
/// ferrex-core is no dependency of this crate. ferrex-server's
/// `client_core_offers_every_sort_and_filter_this_server_prepares` checks
/// this fixture against the function itself.
fn current() -> CatalogIndicesCapabilities {
    CatalogIndicesCapabilities {
        schema_version: 1,
        all_libraries_v1: true,
        card_summaries_v1: true,
        library_scoped_indices_v1: true,
        home_row_windows_v1: true,
        supported_sorts: vec![
            SortBy::Title,
            SortBy::DateAdded,
            SortBy::CreatedAt,
            SortBy::ReleaseDate,
            SortBy::LastWatched,
            SortBy::Rating,
            SortBy::Runtime,
            SortBy::Popularity,
            SortBy::Bitrate,
            SortBy::FileSize,
            SortBy::ContentRating,
            SortBy::Resolution,
        ],
        supported_filter_modes: [
            "media_type",
            "genres_any",
            "year_range",
            "rating_range",
            "resolution_range",
            "watch_status",
            "title_overview_search",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        max_members: ALL_LIBRARY_INDEX_LIMIT,
    }
}

fn capability_fixtures() -> Vec<Fixture> {
    // A server from before library-scoped indices, card summaries and Home
    // row windows: its type had no such fields, so it sent no such keys.
    let mut older = Fixture::success("all_libraries_only", current());
    let data = older.body["data"]
        .as_object_mut()
        .expect("capabilities are an object");
    for key in [
        "library_scoped_indices_v1",
        "card_summaries_v1",
        "home_row_windows_v1",
    ] {
        data.remove(key);
    }
    vec![Fixture::success("current", current()), older]
}
