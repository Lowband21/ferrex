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
//! `catalog_index` decodes with [`CatalogIndex::decode`], which knows no
//! request; `catalog_index_library` decodes one library's answer with
//! [`CatalogIndex::decode_answer`] against the request this client sends for
//! it. The capabilities (`GET /api/v1/libraries/indices/capabilities`) are a
//! root of their own: `catalog::capabilities()` as the handler serialises
//! it, and an older server's.
use super::{STATUS, id, media_ids};
use crate::{
    catalog_index::{
        CatalogFilterMode, CatalogIndex, CatalogIndexAnswerError,
        CatalogIndexCapabilities, CatalogIndexQuery, CatalogIndexRequest,
        CatalogIndexScope, CatalogMediaKind, CatalogSort, CatalogSortOrder,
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
    query::types::{MediaFilters, MediaTypeFilter, SortBy, SortCriteria},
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
    project(&CatalogIndex::decode(status, retry_after, body)?)
}

fn project(index: &CatalogIndex) -> Result<String, ResponseError> {
    Ok(format!(
        "{:#?}\n{:#?}\n",
        index.summary(),
        index.window(0, u32::MAX)
    ))
}

pub(super) fn library_root() -> Root {
    Root {
        name: "catalog_index_library",
        what: "POST /api/v1/libraries/indices/all for library …a1's movies with the default query, ApiResponse<AllLibraryIndicesResponse> (CatalogIndex::decode_answer)",
        fixtures: library_fixtures,
        decode: |status, retry_after, body| {
            // The shape probes ask only whether the decode fails: an answer
            // that no longer answers the request fails as one that is no
            // index does.
            let index = CatalogIndex::decode_answer(
                &library_request(),
                status,
                retry_after,
                body,
            )
            .map_err(|error| match error {
                CatalogIndexAnswerError::Unusable { error } => error,
                CatalogIndexAnswerError::Mismatch => ResponseError::Malformed,
            })?;
            project(&index)
        },
        enums,
        refused: &[
            ("$.data.items[].media_id", "Series"),
            ("$.data.items[].media_id", "Season"),
            ("$.data.items[].media_id", "Episode"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.normalized_query",
            "CollectionBrowseQuery, a request type that refuses an unknown key at any depth; the decode compares it, as that type reads it, with the one the request implies",
        )],
        sets: &[],
        maps: &[],
    }
}

/// What this server's capabilities offer (the capabilities root's
/// `current`).
fn offered() -> CatalogIndexCapabilities {
    CatalogIndexCapabilities::decode(
        200,
        None,
        &serde_json::to_vec(&Fixture::success("current", current()).body)
            .expect("capabilities serialise"),
    )
    .expect("this server's capabilities decode")
}

/// The default query: title, ascending, no filter.
fn default_query() -> CatalogIndexQuery {
    CatalogIndexQuery {
        sort: CatalogSort::Title,
        order: CatalogSortOrder::Ascending,
        content_ratings: Vec::new(),
        genres: Vec::new(),
        year_range: None,
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
    }
}

/// Library …a1's movies with the default query (Android's
/// `LibraryCatalogRequest.create`).
pub(super) fn library_request() -> CatalogIndexRequest {
    CatalogIndexRequest::new(
        &id(0xbef1).to_string(),
        CatalogIndexScope::Library {
            library_id: id(0xa1).to_string(),
            kind: CatalogMediaKind::Movie,
        },
        default_query(),
        &offered(),
        None,
    )
    .expect("the request builds")
}

/// The server's answer to [`library_request`]: the movies of library …a1
/// in `all_libraries`, in its order, at the same stamp.
fn library_fixtures() -> Vec<Fixture> {
    vec![Fixture::success("movies", library_answer())]
}

pub(super) fn library_answer() -> AllLibraryIndicesResponse {
    let stamp = stamp();
    let items = vec![
        CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(id(0x101))),
            library_id: LibraryId(id(0xa1)),
        },
        CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(id(0x102))),
            library_id: LibraryId(id(0xa1)),
        },
    ];
    let query = CollectionBrowseQuery {
        filters: MediaFilters {
            media_type: Some(MediaTypeFilter::Movie),
            library_ids: vec![id(0xa1)],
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
    AllLibraryIndicesResponse {
        sort_groups: vec![],
        sort_values: vec![],
        schema_version: ALL_LIBRARY_INDEX_VERSION,
        request_id: id(0xbef1),
        stamp,
        items,
        movies: vec![0, 1],
        series: vec![],
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: 2,
                matched: 2,
            },
            series: CatalogPartitionCount {
                total: 0,
                matched: 0,
            },
        },
        complete: true,
        normalized_query: Some(query),
        observation: Some(observation),
    }
}

/// Each `catalog_index` answer answers the request this client sends for
/// it: the default query for both kinds over the session's libraries.
#[test]
fn each_answer_answers_the_request_this_client_sends() {
    for fixture in fixtures() {
        let libraries = match fixture.name {
            "all_libraries" => vec![id(0xa1), id(0xa2)],
            "no_readable_library" => Vec::new(),
            other => panic!("{other}: name the session's libraries"),
        };
        let request = CatalogIndexRequest::new(
            fixture.body["data"]["request_id"].as_str().expect("an ID"),
            CatalogIndexScope::AllLibraries {
                kind: None,
                library_ids: libraries.iter().map(|l| l.to_string()).collect(),
            },
            default_query(),
            &offered(),
            None,
        )
        .expect("the request builds");
        let body = serde_json::to_vec(&fixture.body).expect("a body");
        if let Err(error) = CatalogIndex::decode_answer(
            &request,
            fixture.status,
            fixture.retry_after,
            &body,
        ) {
            panic!("{}: {error:?}", fixture.name);
        }
    }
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
        sort_groups: vec![],
        sort_values: vec![],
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
        sort_groups: vec![],
        sort_values: vec![],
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
pub(super) fn sorts() -> Enum {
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
            "content_ratings_any",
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
