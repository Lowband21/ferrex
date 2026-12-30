//! The library catalog index (`POST /api/v1/libraries/indices/all`): up to
//! 100,000 `(media, library)` keys in the server's order, and the
//! capabilities that say which sorts and filters the server prepares
//! (`GET /api/v1/libraries/indices/capabilities`).
//!
//! The whole index stays in Rust. Hosts read it in windows of at most
//! [`WINDOW_MAX`] items and join each key to the cards of their own
//! FlatBuffers cache.
mod caption;
pub use caption::{
    CatalogCardCaption, CatalogCardFacts, CatalogCardSort, catalog_card_caption,
};

use crate::{
    WINDOW_MAX,
    collections::browse::CollectionBrowseCapture,
    response::{self, ResponseError},
};
pub use ferrex_api_types::api::types::catalog_indices::CatalogSortGroup;
use ferrex_api_types::{
    api::{
        routes::v1,
        types::{
            FilterIndicesRequest,
            catalog_indices::{
                ALL_LIBRARY_INDEX_LIMIT, ALL_LIBRARY_INDEX_VERSION,
                AllLibraryIndexStamp, AllLibraryIndicesRequest,
                AllLibraryIndicesResponse, CatalogIndexEntry,
                CatalogIndicesCapabilities, CatalogPartitionCount,
            },
            collection_authoring::{
                CollectionAuthoringAuthority, CollectionBrowseQuery,
            },
            filters::ScalarRange,
        },
    },
    canonical::canonical_hash,
    domain::watch::WatchStatusFilter,
    query::types::{
        MediaFilters, MediaTypeFilter, SearchField, SearchQuery, SortBy,
        SortCriteria, SortOrder,
    },
    types::{LibraryId, MediaID},
};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

/// The most bytes an index response may have, as the desktop and Android
/// read it.
pub const CATALOG_INDEX_MAX_BYTES: usize = 32 * 1024 * 1024;

/// The most bytes a capabilities response may have, as Android reads it.
pub const CATALOG_INDEX_CAPABILITIES_MAX_BYTES: usize = 64 * 1024;

/// The most sorts, and the most filter modes, a usable capabilities answer
/// lists, counted as sent (Android's `LibraryIndexCapabilities`).
const CAPABILITY_LIST_MAX: usize = 32;

/// A sort the index prepares that this client offers: Android's
/// `BrowseSortField`, in its order. `SortBy::WatchProgress`, which the index
/// does not prepare, is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogSort {
    /// `title`.
    Title,
    /// `date_added`.
    DateAdded,
    /// `created_at`.
    CreatedAt,
    /// `release_date`.
    ReleaseDate,
    /// `last_watched`.
    LastWatched,
    /// `rating`.
    Rating,
    /// `runtime`.
    Runtime,
    /// `popularity`.
    Popularity,
    /// `bitrate`.
    Bitrate,
    /// `file_size`.
    FileSize,
    /// `content_rating`.
    ContentRating,
    /// `resolution`.
    Resolution,
}

impl CatalogSort {
    /// Every sort, in the order hosts offer them.
    pub const ALL: [Self; 12] = [
        Self::Title,
        Self::DateAdded,
        Self::CreatedAt,
        Self::ReleaseDate,
        Self::LastWatched,
        Self::Rating,
        Self::Runtime,
        Self::Popularity,
        Self::Bitrate,
        Self::FileSize,
        Self::ContentRating,
        Self::Resolution,
    ];

    /// The server's sort.
    fn wire(self) -> SortBy {
        match self {
            Self::Title => SortBy::Title,
            Self::DateAdded => SortBy::DateAdded,
            Self::CreatedAt => SortBy::CreatedAt,
            Self::ReleaseDate => SortBy::ReleaseDate,
            Self::LastWatched => SortBy::LastWatched,
            Self::Rating => SortBy::Rating,
            Self::Runtime => SortBy::Runtime,
            Self::Popularity => SortBy::Popularity,
            Self::Bitrate => SortBy::Bitrate,
            Self::FileSize => SortBy::FileSize,
            Self::ContentRating => SortBy::ContentRating,
            Self::Resolution => SortBy::Resolution,
        }
    }

    /// This client's sort for the server's, or None for one it does not
    /// offer. Exhaustive, so a sort added to `SortBy` is decided here.
    pub(crate) fn of(sort: SortBy) -> Option<Self> {
        Some(match sort {
            SortBy::Title => Self::Title,
            SortBy::DateAdded => Self::DateAdded,
            SortBy::CreatedAt => Self::CreatedAt,
            SortBy::ReleaseDate => Self::ReleaseDate,
            SortBy::LastWatched => Self::LastWatched,
            SortBy::Rating => Self::Rating,
            SortBy::Runtime => Self::Runtime,
            SortBy::Popularity => Self::Popularity,
            SortBy::Bitrate => Self::Bitrate,
            SortBy::FileSize => Self::FileSize,
            SortBy::ContentRating => Self::ContentRating,
            SortBy::Resolution => Self::Resolution,
            // The index refuses it (ferrex-core indices/catalog.rs `column`),
            // and Android does not know it.
            SortBy::WatchProgress => return None,
        })
    }
}

/// A filter mode the index applies that this client offers: Android's
/// `BrowseFilterField`, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogFilterMode {
    /// `media_type`: every index query names its kinds.
    MediaType,
    /// `genres_any`.
    GenresAny,
    /// `year_range`.
    YearRange,
    /// `rating_range`.
    RatingRange,
    /// `resolution_range`.
    ResolutionRange,
    /// `watch_status`.
    WatchStatus,
    /// `title_overview_search`.
    TitleOverviewSearch,
    /// Match any selected primary parental rating.
    ContentRatingsAny,
}

impl CatalogFilterMode {
    /// Every filter mode, in the order hosts offer them.
    pub const ALL: [Self; 8] = [
        Self::MediaType,
        Self::GenresAny,
        Self::YearRange,
        Self::RatingRange,
        Self::ResolutionRange,
        Self::WatchStatus,
        Self::TitleOverviewSearch,
        Self::ContentRatingsAny,
    ];

    /// Its name in `supported_filter_modes`.
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::MediaType => "media_type",
            Self::GenresAny => "genres_any",
            Self::YearRange => "year_range",
            Self::RatingRange => "rating_range",
            Self::ResolutionRange => "resolution_range",
            Self::WatchStatus => "watch_status",
            Self::TitleOverviewSearch => "title_overview_search",
            Self::ContentRatingsAny => "content_ratings_any",
        }
    }
}

/// What the server's index service offers this client.
///
/// [`CatalogIndexCapabilities::decode`] reads it as Android's
/// `LibraryIndexCapabilities` does:
/// - An unknown sort or filter mode is dropped, never a failure: `SortBy` is
///   a closed enum that request bodies share, so one new server sort would
///   otherwise disable sorting on every installed client (refutation B1).
/// - Each list counts as sent, unknown entries included, against its limit
///   of 32.
/// - Unknown keys are ignored.
/// - The flags default to false when absent; `schema_version`,
///   `supported_sorts`, `supported_filter_modes` and `max_members` are
///   required, as the server's type requires them (Android fills in empty
///   lists and 0, which offer nothing either).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexCapabilities {
    /// The server prepares one library's index for this client: schema 1,
    /// both `all_libraries_v1` and `library_scoped_indices_v1`, a positive
    /// `max_members`, and at most 32 sorts and 32 filter modes as sent
    /// (Android's `usable`).
    pub library_reads: bool,
    /// The server prepares the all-libraries index for this client: schema
    /// 1, `all_libraries_v1`, `max_members` from 1 to 100,000, and at most 32
    /// sorts and 32 filter modes as sent (Android's `allUsable`).
    pub all_library_reads: bool,
    /// The sorts this client offers that the server prepares, in
    /// [`CatalogSort::ALL`]'s order. Empty when neither read is offered; a
    /// host offers them only for a read its flag allows.
    pub sorts: Vec<CatalogSort>,
    /// The filter modes this client offers that the server applies, in
    /// [`CatalogFilterMode::ALL`]'s order. Empty when neither read is
    /// offered.
    pub filter_modes: Vec<CatalogFilterMode>,
    /// The most keys an index answer may carry: the server's `max_members`,
    /// at most 100,000. 0 when neither read is offered.
    pub max_members: u32,
}

impl CatalogIndexCapabilities {
    /// Decode a response of `GET /api/v1/libraries/indices/capabilities`
    /// from its HTTP status, its `Retry-After` header as received (or None),
    /// and its body, at most [`CATALOG_INDEX_CAPABILITIES_MAX_BYTES`].
    ///
    /// `NotFound` with no code, or `ServerFailure` 501: the server has no
    /// index service, which Android reads as unsupported.
    pub fn decode(
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let mut data = response::decode_json(
            status,
            retry_after,
            body,
            CATALOG_INDEX_CAPABILITIES_MAX_BYTES,
        )?
        .ok_or(ResponseError::Malformed)?;
        let listed = |data: &Value, key: &str| {
            data.get(key).and_then(Value::as_array).map(Vec::len)
        };
        let sent = (
            listed(&data, "supported_sorts"),
            listed(&data, "supported_filter_modes"),
        );
        // Only a string that names no sort is dropped: anything else still
        // fails the server's type, as it fails Android's list of strings.
        if let Some(Value::Array(sorts)) = data.get_mut("supported_sorts") {
            sorts.retain(|sort| {
                !sort.is_string()
                    || serde_json::from_value::<SortBy>(sort.clone()).is_ok()
            });
        }
        let wire: CatalogIndicesCapabilities = serde_json::from_value(data)
            .map_err(|_| ResponseError::Malformed)?;
        let lists = matches!(
            sent,
            (Some(sorts), Some(modes))
                if sorts <= CAPABILITY_LIST_MAX && modes <= CAPABILITY_LIST_MAX
        );
        let schema = wire.schema_version == 1 && wire.all_libraries_v1 && lists;
        let library_reads =
            schema && wire.library_scoped_indices_v1 && wire.max_members > 0;
        let all_library_reads =
            schema && (1..=ALL_LIBRARY_INDEX_LIMIT).contains(&wire.max_members);
        if !library_reads && !all_library_reads {
            return Ok(Self {
                library_reads,
                all_library_reads,
                sorts: Vec::new(),
                filter_modes: Vec::new(),
                max_members: 0,
            });
        }
        let sorts: HashSet<CatalogSort> = wire
            .supported_sorts
            .iter()
            .filter_map(|sort| CatalogSort::of(*sort))
            .collect();
        Ok(Self {
            library_reads,
            all_library_reads,
            sorts: CatalogSort::ALL
                .into_iter()
                .filter(|sort| sorts.contains(sort))
                .collect(),
            filter_modes: CatalogFilterMode::ALL
                .into_iter()
                .filter(|mode| {
                    wire.supported_filter_modes.iter().any(|m| m == mode.wire())
                })
                .collect(),
            // At most ALL_LIBRARY_INDEX_LIMIT.
            max_members: wire.max_members.min(ALL_LIBRARY_INDEX_LIMIT) as u32,
        })
    }
}

/// The kinds of media an index lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogMediaKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
}

/// One key of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexItem {
    /// Canonical lowercase UUID.
    pub media_id: String,
    /// Whether `media_id` names a movie or a series.
    pub kind: CatalogMediaKind,
    /// Canonical lowercase UUID.
    pub library_id: String,
}

/// One window of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexWindow {
    /// Position of the first item: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// Items in the whole index.
    pub total: u32,
    /// At most [`WINDOW_MAX`] items, in the server's order.
    pub items: Vec<CatalogIndexItem>,
    /// Items remain after this window.
    pub has_more: bool,
}

/// The authority and sequences the index was read at. A host sends it back
/// as the next request's `expected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexStamp {
    /// Canonical lowercase UUID.
    pub account_id: String,
    /// Canonical lowercase UUID.
    pub server_id: String,
    /// The account's content-access policy revision.
    pub policy_revision: i64,
    /// The revision of the media the account may read.
    pub corpus_revision: i64,
    /// The catalog's change sequence.
    pub catalog_sequence: i64,
    /// The account's watch-state change sequence.
    pub watch_sequence: i64,
}

/// One partition's library total and the members that matched the query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogIndexCount {
    /// Members of the partition in the scope, before the query's filters.
    pub total: u64,
    /// Members the query matched: the partition's items in the index.
    pub matched: u64,
}

/// Everything about the index except its items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexSummary {
    /// Canonical lowercase UUID of the request this answers.
    pub request_id: String,
    /// What the index was read at.
    pub stamp: CatalogIndexStamp,
    /// Items in the index.
    pub total: u32,
    /// The movie partition's counts.
    pub movies: CatalogIndexCount,
    /// The series partition's counts.
    pub series: CatalogIndexCount,
}

#[derive(Debug, Clone, Copy)]
struct Key {
    media: Uuid,
    kind: CatalogMediaKind,
    library: Uuid,
}

/// A sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSortOrder {
    /// `ascending`.
    Ascending,
    /// `descending`.
    Descending,
}

/// An inclusive range of one filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogRange {
    /// The smallest value that matches.
    pub min: u16,
    /// The largest value that matches.
    pub max: u16,
}

/// A watch-state filter (the server's `WatchStatusFilter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogWatchStatus {
    /// Never watched.
    Unwatched,
    /// Started and not finished.
    InProgress,
    /// Watched to the end.
    Completed,
    /// Watched within the last `days` days, 1 to 36,500.
    RecentlyWatched {
        /// Days to look back.
        days: u32,
    },
}

/// What an index read asks for (Android's `LibraryBrowseQuery`).
/// [`CatalogIndexRequest::new`] canonicalises it as Android does before
/// sending: genre names trimmed, lowercased, deduplicated and sorted, the
/// search trimmed and dropped when empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIndexQuery {
    /// The sort.
    pub sort: CatalogSort,
    /// Its direction.
    pub order: CatalogSortOrder,
    /// Genre names, any of which matches; at most 100, each non-empty and at
    /// most 200 bytes once trimmed.
    pub genres: Vec<String>,
    /// Primary parental ratings, including OTHER and UNRATED.
    pub content_ratings: Vec<String>,
    /// Release years, at most 9999.
    pub year_range: Option<CatalogRange>,
    /// Ratings in tenths of a point, at most 100.
    pub rating_range: Option<CatalogRange>,
    /// Vertical resolutions in pixels.
    pub resolution_range: Option<CatalogRange>,
    /// The watch state.
    pub watch_status: Option<CatalogWatchStatus>,
    /// Text searched in titles and overviews, at most 512 bytes once trimmed.
    pub search: Option<String>,
}

impl CatalogIndexQuery {
    /// The query as Android's `canonical()` makes it, or None outside the
    /// bounds the server accepts (ferrex-core indices/catalog.rs `validate`).
    fn canonical(&self) -> Option<Self> {
        let content_ratings =
            ferrex_api_types::api::types::filters::canonical_content_ratings(
                &self.content_ratings,
            )?;
        let mut genres: Vec<String> = self
            .genres
            .iter()
            .map(|genre| genre.trim().to_lowercase())
            .collect();
        genres.sort();
        genres.dedup();
        let search = self
            .search
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let range = |range: Option<CatalogRange>, max: u16| {
            range.is_none_or(|range| range.min <= range.max && range.max <= max)
        };
        let valid = genres.len() <= 100
            && genres
                .iter()
                .all(|genre| !genre.is_empty() && genre.len() <= 200)
            && range(self.year_range, 9999)
            && range(self.rating_range, 100)
            && range(self.resolution_range, u16::MAX)
            && search.as_ref().is_none_or(|text| text.len() <= 512)
            && !matches!(
                self.watch_status,
                Some(CatalogWatchStatus::RecentlyWatched { days })
                    if !(1..=36_500).contains(&days)
            );
        valid.then(|| Self {
            content_ratings,
            genres,
            search,
            ..self.clone()
        })
    }

    /// The filter modes a server must apply to answer it, in
    /// [`CatalogFilterMode::ALL`]'s order (Android's `requiredFilterModes`).
    /// Every query names its kinds.
    pub fn required_filter_modes(&self) -> Vec<CatalogFilterMode> {
        let search =
            self.search.as_deref().is_some_and(|t| !t.trim().is_empty());
        [
            (CatalogFilterMode::MediaType, true),
            (CatalogFilterMode::GenresAny, !self.genres.is_empty()),
            (CatalogFilterMode::YearRange, self.year_range.is_some()),
            (CatalogFilterMode::RatingRange, self.rating_range.is_some()),
            (
                CatalogFilterMode::ResolutionRange,
                self.resolution_range.is_some(),
            ),
            (CatalogFilterMode::WatchStatus, self.watch_status.is_some()),
            (CatalogFilterMode::TitleOverviewSearch, search),
            (
                CatalogFilterMode::ContentRatingsAny,
                !self.content_ratings.is_empty(),
            ),
        ]
        .into_iter()
        .filter_map(|(mode, required)| required.then_some(mode))
        .collect()
    }

    /// Whether the query can leave out a member of its scope: any filter
    /// beyond the kinds (Android's `narrowsMembership`).
    fn narrows_membership(&self) -> bool {
        self.required_filter_modes().len() > 1
    }
}

/// Which libraries an index read covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogIndexScope {
    /// One library, which the caller has checked the session may read, and
    /// one kind (Android's `LibraryCatalogRequest.create`).
    Library {
        /// Its ID.
        library_id: String,
        /// The kind it holds.
        kind: CatalogMediaKind,
    },
    /// Every library the session may read, for both kinds or one (Android's
    /// `LibraryCatalogRequest.forCollection`).
    AllLibraries {
        /// One kind, or None for both.
        kind: Option<CatalogMediaKind>,
        /// The libraries the session may read, as its content access names
        /// them: the server answers over exactly these.
        library_ids: Vec<String>,
    },
}

/// Why a request was not built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogIndexRequestError {
    /// The request ID, a library ID or an ID of the expected stamp is not a
    /// UUID, or is the nil UUID.
    #[error("an ID of the request is not a UUID")]
    InvalidId,
    /// The query is outside the bounds the server accepts.
    #[error("the query is outside the bounds the server accepts")]
    InvalidQuery,
    /// The capabilities do not offer this read, its sort, or a filter mode it
    /// needs (Android's `supports`).
    #[error("the server cannot apply the complete query")]
    Unsupported,
}

/// Why [`CatalogIndex::decode_answer`] did not take an answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogIndexAnswerError {
    /// The response cannot be used whatever was asked: one of
    /// [`CatalogIndex::decode`]'s refusals, or a success that is no valid
    /// index.
    #[error("{error}")]
    Unusable {
        /// Why, as [`CatalogIndex::decode`] says it.
        error: ResponseError,
    },
    /// A valid index that does not answer this request: another request's
    /// or another stamp's, another query's, more keys than it may carry, a
    /// key of another kind or outside its scope, totals its query cannot
    /// have, or a proof that does not hold. Android and iOS report this
    /// apart from an answer they cannot read.
    #[error("the answer does not answer this request")]
    Mismatch,
}

/// An index request built here, so that [`CatalogIndex::decode_answer`] can
/// check the answer against it.
#[derive(Debug, Clone)]
pub struct CatalogIndexRequest {
    wire: AllLibraryIndicesRequest,
    /// The kind asked for, or None for both.
    kind: Option<CatalogMediaKind>,
    /// The library of a scoped read.
    library: Option<Uuid>,
    /// The session's libraries for an all-libraries read, sorted.
    readable: Vec<Uuid>,
    narrows: bool,
    /// The most keys the answer may carry.
    maximum: usize,
    /// The `normalized_query` the answer must carry, as JSON; None when the
    /// session may read no library.
    normalized: Option<Value>,
}

impl CatalogIndexRequest {
    /// The request for `query` over `scope`, with the host's fresh
    /// `request_id` and, to read again at a known stamp, the last answer's
    /// stamp as `expected` (the server then refuses with `index_changed` if
    /// the index moved). It is built only when `capabilities` offer the
    /// scope's read, the query's sort and every filter mode it needs, and it
    /// asks for at most their `max_members` keys.
    pub fn new(
        request_id: &str,
        scope: CatalogIndexScope,
        query: CatalogIndexQuery,
        capabilities: &CatalogIndexCapabilities,
        expected: Option<CatalogIndexStamp>,
    ) -> Result<Self, CatalogIndexRequestError> {
        let request_id = id(request_id)?;
        let expected = expected
            .map(|stamp| {
                Ok(AllLibraryIndexStamp {
                    account_id: id(&stamp.account_id)?,
                    server_id: id(&stamp.server_id)?,
                    policy_revision: stamp.policy_revision,
                    corpus_revision: stamp.corpus_revision,
                    catalog_sequence: stamp.catalog_sequence,
                    watch_sequence: stamp.watch_sequence,
                })
            })
            .transpose()?;
        let (kind, library, mut readable, offered) = match scope {
            CatalogIndexScope::Library { library_id, kind } => (
                Some(kind),
                Some(id(&library_id)?),
                Vec::new(),
                capabilities.library_reads,
            ),
            CatalogIndexScope::AllLibraries { kind, library_ids } => (
                kind,
                None,
                library_ids
                    .iter()
                    .map(|library| id(library))
                    .collect::<Result<Vec<_>, _>>()?,
                capabilities.all_library_reads,
            ),
        };
        // The server's corpus lists its libraries in order, once each.
        readable.sort();
        readable.dedup();
        let query = query
            .canonical()
            .ok_or(CatalogIndexRequestError::InvalidQuery)?;
        let supported = offered
            && capabilities.sorts.contains(&query.sort)
            && query
                .required_filter_modes()
                .iter()
                .all(|mode| capabilities.filter_modes.contains(mode));
        if !supported || capabilities.max_members == 0 {
            return Err(CatalogIndexRequestError::Unsupported);
        }
        let media_type = kind.map(|kind| match kind {
            CatalogMediaKind::Movie => MediaTypeFilter::Movie,
            CatalogMediaKind::Series => MediaTypeFilter::Series,
        });
        let range = |range: Option<CatalogRange>| {
            range.map(|range| ScalarRange {
                min: range.min,
                max: range.max,
            })
        };
        let watch_status = query.watch_status.map(|status| match status {
            CatalogWatchStatus::Unwatched => WatchStatusFilter::Unwatched,
            CatalogWatchStatus::InProgress => WatchStatusFilter::InProgress,
            CatalogWatchStatus::Completed => WatchStatusFilter::Completed,
            CatalogWatchStatus::RecentlyWatched { days } => {
                WatchStatusFilter::RecentlyWatched { days }
            }
        });
        let order = match query.order {
            CatalogSortOrder::Ascending => SortOrder::Ascending,
            CatalogSortOrder::Descending => SortOrder::Descending,
        };
        // What ferrex-core's `normalize` makes of this request: one library or
        // the session's, and the canonical query.
        let library_ids = library.map_or_else(|| readable.clone(), |l| vec![l]);
        let normalized = (!library_ids.is_empty()).then(|| {
            serde_json::to_value(CollectionBrowseQuery {
                expression: None,
                filters: MediaFilters {
                    media_type,
                    watch_status: watch_status.clone(),
                    content_ratings: query.content_ratings.clone(),
                    genres: query.genres.clone(),
                    year_range: range(query.year_range),
                    rating_range: range(query.rating_range),
                    resolution_range: range(query.resolution_range),
                    library_ids,
                },
                sort: SortCriteria {
                    primary: query.sort.wire(),
                    order,
                    secondary: None,
                },
                search: query.search.clone().map(|text| SearchQuery {
                    text,
                    fields: vec![SearchField::Title, SearchField::Overview],
                    fuzzy: false,
                }),
            })
            .expect("a query serialises")
        });
        Ok(Self {
            wire: AllLibraryIndicesRequest {
                schema_version: ALL_LIBRARY_INDEX_VERSION,
                request_id,
                library_id: library.map(LibraryId),
                filters: FilterIndicesRequest {
                    media_type,
                    content_ratings: query.content_ratings.clone(),
                    genres: query.genres.clone(),
                    year_range: range(query.year_range),
                    rating_range: range(query.rating_range),
                    resolution_range: range(query.resolution_range),
                    watch_status,
                    search: query.search.clone(),
                    sort: Some(query.sort.wire()),
                    order: Some(order),
                },
                expected,
            },
            kind,
            library,
            readable,
            narrows: query.narrows_membership(),
            maximum: (capabilities.max_members as usize)
                .min(ALL_LIBRARY_INDEX_LIMIT),
            normalized,
        })
    }

    /// The path to POST it to, relative to the server's origin.
    pub fn path(&self) -> &'static str {
        v1::libraries::ALL_INDICES
    }

    /// The JSON body to send.
    pub fn body(&self) -> Vec<u8> {
        serde_json::to_vec(&self.wire).expect("a request serialises")
    }

    /// Canonical lowercase UUID of the request.
    pub fn request_id(&self) -> String {
        self.wire.request_id.to_string()
    }

    /// Whether `response` answers this request: Android's
    /// `LibraryCatalogResponse.validate` (one library) and
    /// `validateAllForCollection` (all libraries), but for the checks that
    /// need the session's authority and for those `CatalogIndex::validated`
    /// makes on the response alone.
    fn answered_by(&self, response: &AllLibraryIndicesResponse) -> bool {
        let counts = &response.counts;
        let matches_kind = |id: &MediaID| {
            matches!(
                (self.kind, id),
                (Some(CatalogMediaKind::Movie), MediaID::Movie(_))
                    | (Some(CatalogMediaKind::Series), MediaID::Series(_))
                    | (None, MediaID::Movie(_) | MediaID::Series(_))
            )
        };
        let in_scope = |library: &LibraryId| match self.library {
            Some(only) => library.0 == only,
            None => self.readable.binary_search(&library.0).is_ok(),
        };
        let asked = |kind| self.kind.is_none_or(|asked| asked == kind);
        // An unfiltered query matches its whole scope.
        let whole = |count: &CatalogPartitionCount, kind| {
            self.narrows || !asked(kind) || count.total == count.matched
        };
        if response.request_id != self.wire.request_id
            || self
                .wire
                .expected
                .as_ref()
                .is_some_and(|expected| *expected != response.stamp)
            || response.items.len() > self.maximum
            || !response.items.iter().all(|entry| {
                matches_kind(&entry.media_id) && in_scope(&entry.library_id)
            })
            || !whole(&counts.movies, CatalogMediaKind::Movie)
            || !whole(&counts.series, CatalogMediaKind::Series)
        {
            return false;
        }
        // One library holds one kind: the other partition is empty.
        if self.library.is_some()
            && !(if self.kind == Some(CatalogMediaKind::Movie) {
                counts.series.total == 0 && counts.series.matched == 0
            } else {
                counts.movies.total == 0 && counts.movies.matched == 0
            })
        {
            return false;
        }
        let echoed = response
            .normalized_query
            .as_ref()
            .and_then(|query| serde_json::to_value(query).ok());
        let Some(normalized) = &self.normalized else {
            // A session that may read no library has nothing to observe.
            return response.items.is_empty()
                && counts.movies.total == 0
                && counts.series.total == 0
                && echoed.is_none()
                && response.observation.is_none();
        };
        if echoed.as_ref() != Some(normalized) {
            return false;
        }
        if self.library.is_some() {
            // Android checks the proof only on the all-libraries read.
            return true;
        }
        let Some(proof) = &response.observation else {
            return false;
        };
        let stamp = &response.stamp;
        proof.authority
            == CollectionAuthoringAuthority {
                server_id: stamp.server_id,
                policy_revision: stamp.policy_revision,
                corpus_revision: stamp.corpus_revision,
            }
            && proof.member_count == response.items.len()
            && canonical_hash(normalized)
                .is_ok_and(|hash| proof.query_hash == hash)
            && proof.ordered_membership_hash == membership_hash(&response.items)
    }
}

/// `canonical_hash` of the keys' media IDs in order, streamed into the digest
/// as ferrex-core's `canonical_hash_media_ids` writes the proof: a `MediaID`
/// serialises as an object of one key, so serde_json's own bytes are the
/// canonical form, and up to 100,000 IDs need no `Value` tree.
fn membership_hash(items: &[CatalogIndexEntry]) -> String {
    struct Digest(Sha256);
    impl std::io::Write for Digest {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    struct Ids<'a>(&'a [CatalogIndexEntry]);
    impl serde::Serialize for Ids<'_> {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(self.0.iter().map(|entry| entry.media_id))
        }
    }
    let mut digest = Digest(Sha256::new());
    digest.0.update(b"ferrex-lab-v1\0");
    serde_json::to_writer(&mut digest, &Ids(items))
        .expect("media IDs serialise");
    format!("v1:{:x}", digest.0.finalize())
}

/// A non-nil UUID in any spelling the `uuid` crate parses.
fn id(text: &str) -> Result<Uuid, CatalogIndexRequestError> {
    Uuid::try_parse(text)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(CatalogIndexRequestError::InvalidId)
}

/// A decoded index whose keys and partitions agree with each other.
///
/// [`CatalogIndex::decode_answer`] checks an answer against the
/// [`CatalogIndexRequest`] built for it, and [`CatalogIndex::decode`] checks
/// a response on its own. Either checks:
/// - the success envelope, at most [`CATALOG_INDEX_MAX_BYTES`];
/// - schema version [`ALL_LIBRARY_INDEX_VERSION`], `complete`, and at most
///   [`ALL_LIBRARY_INDEX_LIMIT`] keys;
/// - non-nil request, account and server ids, and non-negative catalog and
///   watch sequences;
/// - movie and series keys only, with non-nil, unique media ids and non-nil
///   library ids;
/// - the movie and series position lists name exactly their kind's keys, in
///   order, and each partition's `matched` is its key count and at most its
///   `total`;
/// - no unknown key in the stamp, `normalized_query` or `observation`, which
///   are strict request types too.
///
/// [`CatalogIndex::decode_answer`] also checks what Android's
/// `LibraryCatalogResponse.validate` (one library) and
/// `validateAllForCollection` (all libraries) check against the request:
/// - `request_id` is the request's, and the stamp is its `expected` when it
///   sent one;
/// - at most the `max_members` keys of the capabilities the request was
///   built with, every key of the kind asked for and in its scope: the one
///   library, or a library the session may read;
/// - a query that does not narrow membership has `total == matched` in each
///   partition it asked for, and one library's other partition is empty;
/// - `normalized_query` is the one the request implies, compared once the
///   server's type has read it: an echo that leaves out a key whose value is
///   null (an absent filter or range, `expression`, `search`, the secondary
///   sort) is the same query here, where Android compares the JSON and
///   refuses it. The server always writes those nulls;
/// - on an all-libraries read, the observation proof: its authority is the
///   stamp's, `query_hash` is the canonical hash of the normalized query,
///   `member_count` is the key count, and `ordered_membership_hash` is the
///   canonical hash of the media IDs in order. Android checks no proof on a
///   library's read, and neither does this;
/// - when the session may read no library: no key, no totals, and neither a
///   normalized query nor an observation.
///
/// A failed check is [`CatalogIndexAnswerError::Mismatch`], apart from a
/// response that is no valid index ([`CatalogIndexAnswerError::Unusable`]),
/// as Android and iOS tell an answer that does not match from one they
/// cannot read.
///
/// What needs the session's authority stays with the caller, from
/// [`CatalogIndex::summary`]: the stamp's account, server, policy and corpus
/// revisions are the session's, and a scoped read's library is one the
/// session may read (checked before sending).
///
/// [`CatalogIndex::decode`] knows no request, so its caller makes the
/// request's checks it can from the summary and windows (`request_id`, the
/// expected stamp, the key count, the totals, each key's library). It decodes
/// the normalized query and the observation and drops them, so its caller can
/// check the query only from the raw bytes, and the proof goes unchecked, as
/// on Android's library read.
#[derive(Debug)]
pub struct CatalogIndex {
    summary: CatalogIndexSummary,
    keys: Vec<Key>,
    sort_groups: Vec<CatalogSortGroup>,
    card_values: Option<(CatalogSort, Vec<Option<i64>>)>,
    capture: Option<Box<CollectionBrowseCapture>>,
}

impl CatalogIndex {
    /// Decode a response of the index endpoint from its HTTP status, its
    /// `Retry-After` header as received (or None), and its body.
    ///
    /// The endpoint's refusals, by [`ResponseError`] and code:
    /// - `Preparing`: ask again, unchanged, after its delay.
    /// - `Conflict` `index_upgrade_required`: the server does not read this
    ///   client's request schema. Do not retry.
    /// - `Conflict` `index_changed`: the request's `expected` stamp is stale.
    ///   Drop it and read again.
    /// - `Conflict` `index_account_changed` or `catalog_authority_changed`:
    ///   the session's authority changed. Refresh it before reading again.
    /// - `Conflict` `catalog_index_changed`, `catalog_index_changed_or_timeout`
    ///   or `catalog_index_timeout`: the catalog moved or the server ran out
    ///   of time. Retry unchanged.
    /// - `NotFound` `index_scope_unavailable`: the session may not read that
    ///   library. `NotFound` with no code: the server has no index route.
    /// - `Rejected` with no code (400, or 415 or 422 when the server cannot
    ///   read the request body): the request is invalid.
    pub fn decode(
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let response = response::decode::<AllLibraryIndicesResponse>(
            status,
            retry_after,
            body,
            CATALOG_INDEX_MAX_BYTES,
        )?;
        Self::validated(response).ok_or(ResponseError::Malformed)
    }

    /// Decode the answer to `request`, as [`CatalogIndex::decode`] does, and
    /// check it against the request. A response `decode` would refuse is
    /// [`CatalogIndexAnswerError::Unusable`] with `decode`'s error, refusals
    /// included; a valid index that does not answer the request (another
    /// request's, another query's, a key outside its scope, a proof that does
    /// not hold) is [`CatalogIndexAnswerError::Mismatch`].
    pub fn decode_answer(
        request: &CatalogIndexRequest,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, CatalogIndexAnswerError> {
        let unusable = |error| CatalogIndexAnswerError::Unusable { error };
        let response = response::decode::<AllLibraryIndicesResponse>(
            status,
            retry_after,
            body,
            CATALOG_INDEX_MAX_BYTES,
        )
        .map_err(unusable)?;
        let answers = request.answered_by(&response);
        let capture = request.library.and_then(|library| {
            let stamp = &response.stamp;
            if !answers || response.items.len() > ALL_LIBRARY_INDEX_LIMIT {
                return None;
            }
            Some(Box::new(CollectionBrowseCapture {
                account: stamp.account_id,
                library: LibraryId(library),
                filters: request.wire.filters.clone(),
                normalized: request.normalized.clone()?,
                authority: CollectionAuthoringAuthority {
                    server_id: stamp.server_id,
                    policy_revision: stamp.policy_revision,
                    corpus_revision: stamp.corpus_revision,
                },
                count: response.items.len(),
                hash: membership_hash(&response.items),
                sample: response
                    .items
                    .iter()
                    .take(24)
                    .map(|entry| entry.media_id)
                    .collect(),
            }))
        });
        let mut index = Self::validated(response)
            .ok_or_else(|| unusable(ResponseError::Malformed))?;
        if !answers {
            return Err(CatalogIndexAnswerError::Mismatch);
        }
        index.capture = capture;
        Ok(index)
    }

    fn validated(response: AllLibraryIndicesResponse) -> Option<Self> {
        let stamp = &response.stamp;
        if response.schema_version != ALL_LIBRARY_INDEX_VERSION
            || !response.complete
            || response.items.len() > ALL_LIBRARY_INDEX_LIMIT
            || response.request_id.is_nil()
            || stamp.account_id.is_nil()
            || stamp.server_id.is_nil()
            || stamp.catalog_sequence < 0
            || stamp.watch_sequence < 0
        {
            return None;
        }
        // Each partition lists, in order, the positions of its kind's items.
        let mut movies = response.movies.iter();
        let mut series = response.series.iter();
        let mut seen = HashSet::with_capacity(response.items.len());
        let mut keys = Vec::with_capacity(response.items.len());
        for (position, entry) in response.items.iter().enumerate() {
            let (kind, partition) = match entry.media_id {
                MediaID::Movie(_) => (CatalogMediaKind::Movie, &mut movies),
                MediaID::Series(_) => (CatalogMediaKind::Series, &mut series),
                MediaID::Season(_) | MediaID::Episode(_) => return None,
            };
            let media = *entry.media_id.as_uuid();
            if partition.next().is_none_or(|&p| p as usize != position)
                || media.is_nil()
                || entry.library_id.0.is_nil()
                || !seen.insert(entry.media_id)
            {
                return None;
            }
            keys.push(Key {
                media,
                kind,
                library: entry.library_id.0,
            });
        }
        let counted = |count: &CatalogPartitionCount, listed: usize| {
            count.matched == listed && count.total >= count.matched
        };
        if movies.next().is_some()
            || series.next().is_some()
            || !counted(&response.counts.movies, response.movies.len())
            || !counted(&response.counts.series, response.series.len())
        {
            return None;
        }
        let count = |count: &CatalogPartitionCount| CatalogIndexCount {
            total: count.total as u64,
            matched: count.matched as u64,
        };
        let caption_sort = response
            .normalized_query
            .as_ref()
            .map(|query| query.sort.primary)
            .and_then(CatalogSort::of)
            .filter(|sort| {
                *sort != CatalogSort::Title
                    && !response.valid_sort_values().is_empty()
            });
        let has_groups = !response.valid_sort_groups().is_empty();
        Some(Self {
            summary: CatalogIndexSummary {
                request_id: response.request_id.to_string(),
                stamp: CatalogIndexStamp {
                    account_id: stamp.account_id.to_string(),
                    server_id: stamp.server_id.to_string(),
                    policy_revision: stamp.policy_revision,
                    corpus_revision: stamp.corpus_revision,
                    catalog_sequence: stamp.catalog_sequence,
                    watch_sequence: stamp.watch_sequence,
                },
                // At most ALL_LIBRARY_INDEX_LIMIT.
                total: keys.len() as u32,
                movies: count(&response.counts.movies),
                series: count(&response.counts.series),
            },
            keys,
            sort_groups: if has_groups {
                response.sort_groups
            } else {
                Vec::new()
            },
            card_values: caption_sort.map(|sort| (sort, response.sort_values)),
            capture: None,
        })
    }

    /// A preview can only be based on a checked answer for one library.
    pub fn collection_capture(&self) -> Option<CollectionBrowseCapture> {
        self.capture.as_deref().cloned()
    }

    /// Boundaries for the admitted order, independent of card cache coverage.
    pub fn sort_groups(&self) -> &[CatalogSortGroup] {
        &self.sort_groups
    }

    /// Matches `window`'s offsets, including uncached titles. No column for
    /// title order or for a server without this presentation hint.
    pub fn card_sorts(&self, offset: u32, limit: u32) -> Vec<CatalogCardSort> {
        let Some((field, values)) = &self.card_values else {
            return Vec::new();
        };
        values
            .iter()
            .skip(offset as usize)
            .take((limit as usize).min(WINDOW_MAX))
            .map(|&value| CatalogCardSort {
                field: *field,
                value,
            })
            .collect()
    }

    /// Identity, stamp and totals for this order.
    pub fn summary(&self) -> CatalogIndexSummary {
        self.summary.clone()
    }

    /// At most `min(limit, WINDOW_MAX)` items from `offset`.
    pub fn window(&self, offset: u32, limit: u32) -> CatalogIndexWindow {
        let total = self.keys.len();
        let start = (offset as usize).min(total);
        let end = start + (limit as usize).min(WINDOW_MAX).min(total - start);
        CatalogIndexWindow {
            offset: start as u32,
            total: self.summary.total,
            items: self.keys[start..end]
                .iter()
                .map(|key| CatalogIndexItem {
                    media_id: key.media.to_string(),
                    kind: key.kind,
                    library_id: key.library.to_string(),
                })
                .collect(),
            has_more: end < total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::app_error;
    use ferrex_api_types::{
        api::types::{
            ApiResponse,
            catalog_indices::{
                CATALOG_INDEX_PREPARING, CatalogPartitionCounts,
            },
            collection_authoring::BrowseCollectionObservation,
        },
        types::{MovieID, SeasonID, SeriesID},
    };

    const LIBRARY: Uuid = Uuid::from_u128(0xA1);

    /// `movies` movies, then `series` series, from one library.
    fn index(movies: usize, series: usize) -> AllLibraryIndicesResponse {
        let id = |n: usize| Uuid::from_u128(0x1000_0000 + n as u128);
        let items: Vec<_> = (0..movies + series)
            .map(|n| CatalogIndexEntry {
                media_id: if n < movies {
                    MediaID::Movie(MovieID(id(n)))
                } else {
                    MediaID::Series(SeriesID(id(n)))
                },
                library_id: LibraryId(LIBRARY),
            })
            .collect();
        let count = |n| CatalogPartitionCount {
            total: n + 3,
            matched: n,
        };
        AllLibraryIndicesResponse {
            sort_groups: vec![],
            sort_values: vec![],
            schema_version: ALL_LIBRARY_INDEX_VERSION,
            request_id: Uuid::from_u128(0xBEEF),
            stamp: AllLibraryIndexStamp {
                account_id: Uuid::from_u128(0xACC),
                server_id: Uuid::from_u128(0x5E),
                policy_revision: i64::MAX,
                corpus_revision: -4,
                catalog_sequence: 5,
                watch_sequence: 6,
            },
            items,
            movies: (0..movies as u32).collect(),
            series: (movies as u32..(movies + series) as u32).collect(),
            counts: CatalogPartitionCounts {
                movies: count(movies),
                series: count(series),
            },
            complete: true,
            normalized_query: None,
            observation: None,
        }
    }

    fn body(response: &AllLibraryIndicesResponse) -> Vec<u8> {
        serde_json::to_vec(&ApiResponse::success(response)).unwrap()
    }

    fn decode(response: &AllLibraryIndicesResponse) -> CatalogIndex {
        CatalogIndex::decode(200, None, &body(response)).unwrap()
    }

    #[test]
    fn group_hints_cannot_shift_or_replace_index_members() {
        let mut answer = index(3, 0);
        let original = decode(&answer).window(0, 3);
        assert!(decode(&answer).sort_groups().is_empty());
        let group = |start, label: &str| CatalogSortGroup {
            start,
            label: label.into(),
        };
        answer.sort_groups = vec![group(0, "B"), group(2, "A")];
        assert_eq!(decode(&answer).sort_groups(), answer.sort_groups);
        for groups in [
            vec![group(1, "B")],
            vec![group(0, "B"), group(0, "A")],
            vec![group(0, "B"), group(3, "A")],
            vec![group(0, "A"), group(2, "B"), group(1, "C")],
            vec![group(0, "\n")],
            vec![group(0, &"a".repeat(33))],
        ] {
            answer.sort_groups = groups;
            let admitted = decode(&answer);
            assert!(admitted.sort_groups().is_empty());
            assert_eq!(admitted.window(0, 3), original);
        }
    }

    /// `catalog::capabilities()` (ferrex-core indices/catalog.rs) as the
    /// capabilities handler serialises it.
    fn capabilities() -> serde_json::Value {
        serde_json::to_value(ApiResponse::success(CatalogIndicesCapabilities {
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
            supported_filter_modes: CatalogFilterMode::ALL
                .iter()
                .map(|mode| mode.wire().to_owned())
                .collect(),
            max_members: ALL_LIBRARY_INDEX_LIMIT,
        }))
        .unwrap()
    }

    fn read_capabilities(
        body: &serde_json::Value,
    ) -> Result<CatalogIndexCapabilities, ResponseError> {
        CatalogIndexCapabilities::decode(
            200,
            None,
            &serde_json::to_vec(body).unwrap(),
        )
    }

    const SORTS: [&str; 12] = [
        "title",
        "date_added",
        "created_at",
        "release_date",
        "last_watched",
        "rating",
        "runtime",
        "popularity",
        "bitrate",
        "file_size",
        "content_rating",
        "resolution",
    ];

    #[test]
    fn capabilities_offer_what_the_server_prepares() {
        let body = capabilities();
        assert_eq!(body["data"]["supported_sorts"], serde_json::json!(SORTS));
        let offered = read_capabilities(&body).unwrap();
        assert_eq!(
            offered,
            CatalogIndexCapabilities {
                library_reads: true,
                all_library_reads: true,
                sorts: CatalogSort::ALL.to_vec(),
                filter_modes: CatalogFilterMode::ALL.to_vec(),
                max_members: 100_000,
            }
        );
        // Each name maps to its own sort, in Android's order.
        for (sort, name) in CatalogSort::ALL.iter().zip(SORTS) {
            let mut one = body.clone();
            one["data"]["supported_sorts"] = serde_json::json!([name]);
            assert_eq!(read_capabilities(&one).unwrap().sorts, [*sort]);
        }
    }

    #[test]
    fn unknown_sorts_and_filter_modes_are_dropped_as_android_drops_them() {
        let mut body = capabilities();
        // Out of order, repeated, unknown, and the one SortBy the index
        // does not prepare.
        body["data"]["supported_sorts"] = serde_json::json!([
            "runtime",
            "zz_new_sort",
            "title",
            "watch_progress",
            "runtime"
        ]);
        body["data"]["supported_filter_modes"] =
            serde_json::json!(["watch_status", "zz_new_mode", "media_type"]);
        body["data"]["added_later"] = serde_json::json!({"x": 1});
        let offered = read_capabilities(&body).unwrap();
        assert_eq!(offered.sorts, [CatalogSort::Title, CatalogSort::Runtime]);
        assert_eq!(
            offered.filter_modes,
            [CatalogFilterMode::MediaType, CatalogFilterMode::WatchStatus]
        );
        assert!(offered.library_reads && offered.all_library_reads);
        // The limit of 32 counts the lists as sent, unknown entries too.
        for key in ["supported_sorts", "supported_filter_modes"] {
            let mut long = body.clone();
            long["data"][key] = serde_json::json!(
                std::iter::once("title")
                    .chain(std::iter::repeat_n("zz_unknown", 32))
                    .collect::<Vec<_>>()
            );
            let none = read_capabilities(&long).unwrap();
            assert!(!none.library_reads && !none.all_library_reads, "{key}");
            assert!(none.sorts.is_empty() && none.filter_modes.is_empty());
            assert_eq!(none.max_members, 0);
        }
        // Only an unknown string is dropped: another value fails the read,
        // as it fails Android's list of strings.
        let mut number = body.clone();
        number["data"]["supported_sorts"] = serde_json::json!(["title", 7]);
        assert_eq!(
            read_capabilities(&number).unwrap_err(),
            ResponseError::Malformed
        );
    }

    #[test]
    fn each_read_has_its_own_rules() {
        type Edit = fn(&mut serde_json::Value);
        let cases: [(&str, Edit, bool, bool, u32); 8] = [
            (
                "schema 2",
                |d| d["schema_version"] = 2.into(),
                false,
                false,
                0,
            ),
            (
                "no all-libraries index",
                |d| d["all_libraries_v1"] = false.into(),
                false,
                false,
                0,
            ),
            (
                "an older server without library scopes",
                |d| {
                    let map = d.as_object_mut().unwrap();
                    map.remove("library_scoped_indices_v1");
                    map.remove("card_summaries_v1");
                    map.remove("home_row_windows_v1");
                },
                false,
                true,
                100_000,
            ),
            (
                "no members",
                |d| d["max_members"] = 0.into(),
                false,
                false,
                0,
            ),
            (
                "more members than an all-libraries answer may carry",
                |d| d["max_members"] = 100_001.into(),
                true,
                false,
                100_000,
            ),
            ("one member", |d| d["max_members"] = 1.into(), true, true, 1),
            (
                "32 sorts as sent",
                |d| {
                    d["supported_sorts"] = serde_json::json!(
                        std::iter::repeat_n("title", 32).collect::<Vec<_>>()
                    )
                },
                true,
                true,
                100_000,
            ),
            (
                "no sorts",
                |d| d["supported_sorts"] = serde_json::json!([]),
                true,
                true,
                100_000,
            ),
        ];
        for (name, edit, library, all, members) in cases {
            let mut body = capabilities();
            edit(&mut body["data"]);
            let read = read_capabilities(&body).unwrap();
            assert_eq!(
                (read.library_reads, read.all_library_reads, read.max_members),
                (library, all, members),
                "{name}"
            );
        }
        // What the server's type requires, the read requires.
        for path in [
            "/data/schema_version",
            "/data/supported_sorts",
            "/data/supported_filter_modes",
            "/data/max_members",
        ] {
            let mut body = capabilities();
            let (parent, key) = path.rsplit_once('/').unwrap();
            body.pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert_eq!(
                read_capabilities(&body).unwrap_err(),
                ResponseError::Malformed,
                "{path}"
            );
        }
        let mut null = capabilities();
        null["data"]["all_libraries_v1"] = serde_json::Value::Null;
        assert_eq!(
            read_capabilities(&null).unwrap_err(),
            ResponseError::Malformed
        );
        // An older server without the route, and the refusals.
        assert_eq!(
            CatalogIndexCapabilities::decode(404, None, b"").unwrap_err(),
            ResponseError::NotFound { code: None }
        );
        assert_eq!(
            CatalogIndexCapabilities::decode(501, None, b"").unwrap_err(),
            ResponseError::ServerFailure { status: 501 }
        );
        let mut huge = serde_json::to_vec(&capabilities()).unwrap();
        huge.resize(CATALOG_INDEX_CAPABILITIES_MAX_BYTES + 1, b' ');
        assert_eq!(
            CatalogIndexCapabilities::decode(200, None, &huge).unwrap_err(),
            ResponseError::TooLarge
        );
    }

    // ---- Requests and their answers

    const ACCOUNT: Uuid = Uuid::from_u128(0xACC);
    const SERVER: Uuid = Uuid::from_u128(0x5E);
    const OTHER_LIBRARY: Uuid = Uuid::from_u128(0xA2);

    fn offered() -> CatalogIndexCapabilities {
        CatalogIndexCapabilities {
            library_reads: true,
            all_library_reads: true,
            sorts: CatalogSort::ALL.to_vec(),
            filter_modes: CatalogFilterMode::ALL.to_vec(),
            max_members: 100_000,
        }
    }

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

    fn library_scope() -> CatalogIndexScope {
        CatalogIndexScope::Library {
            library_id: LIBRARY.to_string(),
            kind: CatalogMediaKind::Movie,
        }
    }

    fn every_library(kind: Option<CatalogMediaKind>) -> CatalogIndexScope {
        CatalogIndexScope::AllLibraries {
            kind,
            library_ids: vec![OTHER_LIBRARY.to_string(), LIBRARY.to_string()],
        }
    }

    fn request(
        scope: CatalogIndexScope,
        query: CatalogIndexQuery,
    ) -> CatalogIndexRequest {
        CatalogIndexRequest::new(
            "00000000-0000-0000-0000-00000000BEEF",
            scope,
            query,
            &offered(),
            None,
        )
        .unwrap()
    }

    fn movie(n: u128, library: Uuid) -> CatalogIndexEntry {
        CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(0x100 + n))),
            library_id: LibraryId(library),
        }
    }

    fn series(n: u128, library: Uuid) -> CatalogIndexEntry {
        CatalogIndexEntry {
            media_id: MediaID::Series(SeriesID(Uuid::from_u128(0x200 + n))),
            library_id: LibraryId(library),
        }
    }

    /// The server's answer to `request` over `items` (ferrex-core
    /// `all_prepared_on` and `observation`), each total its matched count.
    fn answer_to(
        request: &CatalogIndexRequest,
        items: Vec<CatalogIndexEntry>,
    ) -> AllLibraryIndicesResponse {
        let stamp = AllLibraryIndexStamp {
            account_id: ACCOUNT,
            server_id: SERVER,
            policy_revision: 7,
            corpus_revision: 11,
            catalog_sequence: 42,
            watch_sequence: 9,
        };
        let position = |movie: bool| {
            items
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    matches!(e.media_id, MediaID::Movie(_)) == movie
                })
                .map(|(n, _)| n as u32)
                .collect::<Vec<_>>()
        };
        let (movies, series) = (position(true), position(false));
        let count = |n: usize| CatalogPartitionCount {
            total: n,
            matched: n,
        };
        let query: Option<CollectionBrowseQuery> = request
            .normalized
            .clone()
            .map(|query| serde_json::from_value(query).unwrap());
        let ids: Vec<MediaID> = items.iter().map(|e| e.media_id).collect();
        let observation =
            query.as_ref().map(|query| BrowseCollectionObservation {
                query_hash: canonical_hash(query).unwrap(),
                authority: CollectionAuthoringAuthority {
                    server_id: stamp.server_id,
                    policy_revision: stamp.policy_revision,
                    corpus_revision: stamp.corpus_revision,
                },
                ordered_membership_hash: canonical_hash(&ids).unwrap(),
                member_count: items.len(),
            });
        AllLibraryIndicesResponse {
            sort_groups: vec![],
            sort_values: vec![],
            schema_version: ALL_LIBRARY_INDEX_VERSION,
            request_id: request.wire.request_id,
            stamp,
            counts: CatalogPartitionCounts {
                movies: count(movies.len()),
                series: count(series.len()),
            },
            items,
            movies,
            series,
            complete: true,
            normalized_query: query,
            observation,
        }
    }

    fn answers(
        request: &CatalogIndexRequest,
        response: &AllLibraryIndicesResponse,
    ) -> Result<CatalogIndex, CatalogIndexAnswerError> {
        CatalogIndex::decode_answer(request, 200, None, &body(response))
    }

    #[test]
    fn a_request_is_what_android_sends() {
        let scoped = request(library_scope(), default_query());
        assert_eq!(scoped.path(), "/api/v1/libraries/indices/all");
        assert_eq!(scoped.request_id(), "00000000-0000-0000-0000-00000000beef");
        // LibraryCatalogRequest.create: explicit nulls, no expected stamp.
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&scoped.body())
                .unwrap(),
            serde_json::json!({
                "schema_version": 1,
                "request_id": "00000000-0000-0000-0000-00000000beef",
                "library_id": LIBRARY,
                "filters": {
                    "media_type": "movie", "genres": [], "year_range": null,
                    "rating_range": null, "resolution_range": null,
                    "watch_status": null, "search": null,
                    "sort": "title", "order": "ascending"
                },
                "expected": null
            })
        );
        // forCollection: no library, both kinds, and the stamp to read at.
        let stamp = CatalogIndexStamp {
            account_id: ACCOUNT.to_string(),
            server_id: SERVER.to_string(),
            policy_revision: 7,
            corpus_revision: 11,
            catalog_sequence: 42,
            watch_sequence: 9,
        };
        let all = CatalogIndexRequest::new(
            &Uuid::from_u128(0xBEEF).to_string(),
            every_library(None),
            default_query(),
            &offered(),
            Some(stamp),
        )
        .unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&all.body()).unwrap();
        assert!(body.get("library_id").is_none());
        assert_eq!(body["filters"]["media_type"], serde_json::Value::Null);
        assert_eq!(body["expected"]["watch_sequence"], 9);
        assert_eq!(body["expected"]["account_id"], ACCOUNT.to_string());
    }

    #[test]
    fn a_query_is_sent_canonical_and_its_echo_is_known() {
        let narrowing = CatalogIndexQuery {
            sort: CatalogSort::Rating,
            order: CatalogSortOrder::Descending,
            content_ratings: vec![" pg ".into(), "PG".into(), "R".into()],
            genres: vec![
                " Science Fiction".into(),
                "drama".into(),
                "DRAMA ".into(),
            ],
            year_range: Some(CatalogRange {
                min: 2010,
                max: 2020,
            }),
            rating_range: Some(CatalogRange { min: 70, max: 100 }),
            resolution_range: Some(CatalogRange {
                min: 720,
                max: 2160,
            }),
            watch_status: Some(CatalogWatchStatus::RecentlyWatched {
                days: 30,
            }),
            search: Some(" visitors ".into()),
        };
        assert_eq!(
            narrowing.required_filter_modes(),
            CatalogFilterMode::ALL.to_vec()
        );
        let scoped = request(library_scope(), narrowing);
        let body: serde_json::Value =
            serde_json::from_slice(&scoped.body()).unwrap();
        assert_eq!(
            body["filters"],
            serde_json::json!({
                "media_type": "movie", "genres": ["drama", "science fiction"], "content_ratings": ["PG", "R"],
                "year_range": {"min": 2010, "max": 2020},
                "rating_range": {"min": 70, "max": 100},
                "resolution_range": {"min": 720, "max": 2160},
                "watch_status": {"RecentlyWatched": {"days": 30}},
                "search": "visitors", "sort": "rating", "order": "descending"
            })
        );
        // ferrex-core's normalize of that request, written out.
        assert_eq!(
            scoped.normalized,
            Some(serde_json::json!({
                "expression": null,
                "filters": {
                    "media_type": "movie",
                    "watch_status": {"RecentlyWatched": {"days": 30}},
                    "genres": ["drama", "science fiction"], "content_ratings": ["PG", "R"],
                    "year_range": {"min": 2010, "max": 2020},
                    "rating_range": {"min": 70, "max": 100},
                    "resolution_range": {"min": 720, "max": 2160},
                    "library_ids": [LIBRARY]
                },
                "sort": {"primary": "rating", "order": "descending", "secondary": null},
                "search": {"text": "visitors", "fields": ["title", "overview"], "fuzzy": false}
            }))
        );
        assert!(scoped.narrows);
        // The session's libraries in the server's order, once each; a blank
        // search is none.
        let blank = CatalogIndexQuery {
            search: Some("  ".into()),
            ..default_query()
        };
        let mut scope = every_library(Some(CatalogMediaKind::Series));
        if let CatalogIndexScope::AllLibraries { library_ids, .. } = &mut scope
        {
            library_ids.push(LIBRARY.to_string().to_uppercase());
        }
        let all = request(scope, blank);
        assert!(!all.narrows);
        assert_eq!(
            all.normalized.as_ref().unwrap()["filters"]["library_ids"],
            serde_json::json!([LIBRARY, OTHER_LIBRARY])
        );
        assert_eq!(
            all.normalized.as_ref().unwrap()["search"],
            serde_json::Value::Null
        );
        assert_eq!(
            all.normalized.as_ref().unwrap()["filters"]["media_type"],
            "series"
        );
    }

    #[test]
    fn a_request_is_built_only_within_bounds_and_capabilities() {
        type Edit = fn(&mut CatalogIndexQuery);
        let invalid: [(&str, Edit); 10] = [
            ("101 genres", |q| {
                q.genres = (0..101).map(|n| n.to_string()).collect()
            }),
            ("a blank genre", |q| q.genres = vec!["  ".into()]),
            ("a long genre", |q| q.genres = vec!["g".repeat(201)]),
            ("year 10000", |q| {
                q.year_range = Some(CatalogRange {
                    min: 1,
                    max: 10_000,
                })
            }),
            ("rating 101", |q| {
                q.rating_range = Some(CatalogRange { min: 0, max: 101 })
            }),
            ("min above max", |q| {
                q.resolution_range = Some(CatalogRange { min: 2, max: 1 })
            }),
            ("a long search", |q| q.search = Some("s".repeat(513))),
            ("no days", |q| {
                q.watch_status =
                    Some(CatalogWatchStatus::RecentlyWatched { days: 0 })
            }),
            ("a hundred years", |q| {
                q.watch_status =
                    Some(CatalogWatchStatus::RecentlyWatched { days: 36_501 })
            }),
            ("year above min", |q| {
                q.year_range = Some(CatalogRange {
                    min: 2021,
                    max: 2020,
                })
            }),
        ];
        let build = |scope, query, capabilities: &CatalogIndexCapabilities| {
            CatalogIndexRequest::new(
                &Uuid::from_u128(0xBEEF).to_string(),
                scope,
                query,
                capabilities,
                None,
            )
            .map(|_| ())
        };
        for (name, edit) in invalid {
            let mut query = default_query();
            edit(&mut query);
            assert_eq!(
                build(library_scope(), query, &offered()),
                Err(CatalogIndexRequestError::InvalidQuery),
                "{name}"
            );
        }
        // At the bounds.
        let mut widest = default_query();
        widest.genres = (0..100).map(|n| format!("{n:0>200}")).collect();
        widest.year_range = Some(CatalogRange { min: 0, max: 9999 });
        widest.search = Some("s".repeat(512));
        widest.watch_status =
            Some(CatalogWatchStatus::RecentlyWatched { days: 36_500 });
        assert_eq!(build(library_scope(), widest, &offered()), Ok(()));
        // IDs.
        for bad in ["nope", "00000000-0000-0000-0000-000000000000"] {
            assert_eq!(
                CatalogIndexRequest::new(
                    bad,
                    library_scope(),
                    default_query(),
                    &offered(),
                    None
                )
                .map(|_| ()),
                Err(CatalogIndexRequestError::InvalidId)
            );
            let library = CatalogIndexScope::Library {
                library_id: bad.into(),
                kind: CatalogMediaKind::Series,
            };
            assert_eq!(
                build(library, default_query(), &offered()),
                Err(CatalogIndexRequestError::InvalidId)
            );
            let all = CatalogIndexScope::AllLibraries {
                kind: None,
                library_ids: vec![LIBRARY.to_string(), bad.into()],
            };
            assert_eq!(
                build(all, default_query(), &offered()),
                Err(CatalogIndexRequestError::InvalidId)
            );
        }
        // What the capabilities do not offer (Android's supports).
        let genres = CatalogIndexQuery {
            genres: vec!["drama".into()],
            ..default_query()
        };
        let cases: [(
            &str,
            CatalogIndexScope,
            CatalogIndexQuery,
            fn(&mut CatalogIndexCapabilities),
        ); 5] = [
            ("no library reads", library_scope(), default_query(), |c| {
                c.library_reads = false
            }),
            (
                "no all-libraries reads",
                every_library(None),
                default_query(),
                |c| c.all_library_reads = false,
            ),
            ("the sort", library_scope(), default_query(), |c| {
                c.sorts.retain(|s| *s != CatalogSort::Title)
            }),
            ("a filter mode", library_scope(), genres, |c| {
                c.filter_modes
                    .retain(|m| *m != CatalogFilterMode::GenresAny)
            }),
            ("no members", library_scope(), default_query(), |c| {
                c.max_members = 0
            }),
        ];
        for (name, scope, query, edit) in cases {
            let mut capabilities = offered();
            edit(&mut capabilities);
            assert_eq!(
                build(scope, query, &capabilities),
                Err(CatalogIndexRequestError::Unsupported),
                "{name}"
            );
        }
    }

    #[test]
    fn captions_stay_with_the_checked_order_across_windows_and_gaps() {
        let mut query = default_query();
        query.sort = CatalogSort::Runtime;
        let scoped = request(library_scope(), query);
        let mut answer =
            answer_to(&scoped, (0..258).map(|n| movie(n, LIBRARY)).collect());
        let original = answers(&scoped, &answer).unwrap();
        assert!(original.card_sorts(0, 256).is_empty());
        answer.sort_values = (1..=258).map(Some).collect();
        answer.sort_values[256] = None;
        let admitted = answers(&scoped, &answer).unwrap();
        assert_eq!(admitted.card_sorts(0, 500).len(), 256);
        assert_eq!(
            admitted.card_sorts(255, 256),
            [Some(256), None, Some(258)].map(|value| CatalogCardSort {
                field: CatalogSort::Runtime,
                value
            })
        );
        assert!(admitted.card_sorts(258, 256).is_empty());
        answer.sort_values.pop();
        let partial = answers(&scoped, &answer).unwrap();
        assert!(partial.card_sorts(1, 1).is_empty());
        assert_eq!(partial.window(255, 10), original.window(255, 10));
    }

    #[test]
    fn a_librarys_answer_is_checked_against_its_request() {
        let scoped = request(library_scope(), default_query());
        let good =
            answer_to(&scoped, vec![movie(2, LIBRARY), movie(1, LIBRARY)]);
        assert_eq!(answers(&scoped, &good).unwrap().summary().total, 2);
        // Android checks no proof on a library's read.
        let mut unproven = good.clone();
        unproven.observation.as_mut().unwrap().query_hash =
            "lab-v1:query".into();
        assert!(answers(&scoped, &unproven).is_ok());
        unproven.observation = None;
        assert!(answers(&scoped, &unproven).is_ok());
        type Edit = fn(&mut AllLibraryIndicesResponse);
        let refused: [(&str, Edit); 8] = [
            ("another request", |r| {
                r.request_id = Uuid::from_u128(0xBEE0)
            }),
            ("a key of another library", |r| {
                r.items[0].library_id = LibraryId(OTHER_LIBRARY)
            }),
            ("a key of the other kind", |r| {
                r.items[1] = series(1, LIBRARY);
                r.movies = vec![0];
                r.series = vec![1];
                r.counts.movies = CatalogPartitionCount {
                    total: 1,
                    matched: 1,
                };
                r.counts.series = CatalogPartitionCount {
                    total: 1,
                    matched: 1,
                };
            }),
            ("the other partition not empty", |r| {
                r.counts.series.total = 3
            }),
            ("an unfiltered query missing members", |r| {
                r.counts.movies.total = 3
            }),
            ("another sort", |r| {
                r.normalized_query.as_mut().unwrap().sort.primary =
                    SortBy::Rating
            }),
            ("another library's query", |r| {
                r.normalized_query.as_mut().unwrap().filters.library_ids =
                    vec![OTHER_LIBRARY]
            }),
            ("no normalized query", |r| r.normalized_query = None),
        ];
        for (name, edit) in refused {
            let mut response = good.clone();
            edit(&mut response);
            assert_eq!(
                answers(&scoped, &response).unwrap_err(),
                CatalogIndexAnswerError::Mismatch,
                "{name}"
            );
        }
        // A query that narrows membership may match fewer than its scope.
        let narrowing = request(
            library_scope(),
            CatalogIndexQuery {
                year_range: Some(CatalogRange {
                    min: 2000,
                    max: 2010,
                }),
                ..default_query()
            },
        );
        let mut fewer = answer_to(&narrowing, vec![movie(1, LIBRARY)]);
        fewer.counts.movies.total = 5;
        assert!(answers(&narrowing, &fewer).is_ok());
        // More keys than the capabilities allow.
        let small = CatalogIndexRequest::new(
            &Uuid::from_u128(0xBEEF).to_string(),
            library_scope(),
            default_query(),
            &CatalogIndexCapabilities {
                max_members: 1,
                ..offered()
            },
            None,
        )
        .unwrap();
        assert_eq!(
            answers(
                &small,
                &answer_to(&small, vec![movie(1, LIBRARY), movie(2, LIBRARY)])
            )
            .unwrap_err(),
            CatalogIndexAnswerError::Mismatch
        );
        // The stamp it asked to read at.
        let expected = CatalogIndexRequest::new(
            &Uuid::from_u128(0xBEEF).to_string(),
            library_scope(),
            default_query(),
            &offered(),
            Some(CatalogIndexStamp {
                account_id: ACCOUNT.to_string(),
                server_id: SERVER.to_string(),
                policy_revision: 7,
                corpus_revision: 11,
                catalog_sequence: 41,
                watch_sequence: 9,
            }),
        )
        .unwrap();
        let answer = answer_to(&expected, vec![movie(1, LIBRARY)]);
        assert_eq!(
            answers(&expected, &answer).unwrap_err(),
            CatalogIndexAnswerError::Mismatch
        );
        let mut at_stamp = answer;
        at_stamp.stamp.catalog_sequence = 41;
        assert!(answers(&expected, &at_stamp).is_ok());
        // The refusals are decode's.
        let preparing = app_error(409, CATALOG_INDEX_PREPARING);
        assert_eq!(
            CatalogIndex::decode_answer(
                &scoped,
                preparing.status,
                preparing.retry_after.as_deref(),
                &preparing.body
            )
            .unwrap_err(),
            CatalogIndexAnswerError::Unusable {
                error: ResponseError::Preparing {
                    retry_after_seconds: 1
                }
            }
        );
        // A response that is no valid index is unusable whatever it answers.
        let mut broken = good.clone();
        broken.request_id = Uuid::from_u128(0xBEE0);
        broken.complete = false;
        assert_eq!(
            answers(&scoped, &broken).unwrap_err(),
            CatalogIndexAnswerError::Unusable {
                error: ResponseError::Malformed
            }
        );
    }

    #[test]
    fn an_all_libraries_answer_carries_a_proof_that_holds() {
        let all = request(every_library(None), default_query());
        let good = answer_to(
            &all,
            vec![
                movie(1, LIBRARY),
                series(1, OTHER_LIBRARY),
                movie(2, OTHER_LIBRARY),
            ],
        );
        assert_eq!(answers(&all, &good).unwrap().summary().total, 3);
        type Edit = fn(&mut AllLibraryIndicesResponse);
        let refused: [(&str, Edit); 9] = [
            ("no observation", |r| r.observation = None),
            ("a query hash for another query", |r| {
                r.observation.as_mut().unwrap().query_hash =
                    "lab-v1:query".into()
            }),
            ("a membership hash for another order", |r| {
                r.observation.as_mut().unwrap().ordered_membership_hash =
                    "lab-v1:members".into()
            }),
            ("another member count", |r| {
                r.observation.as_mut().unwrap().member_count = 2
            }),
            ("another server's proof", |r| {
                r.observation.as_mut().unwrap().authority.server_id =
                    Uuid::from_u128(0x5F)
            }),
            ("a proof at another policy", |r| {
                r.observation.as_mut().unwrap().authority.policy_revision = 8
            }),
            ("a key from a library the session may not read", |r| {
                r.items[0].library_id = LibraryId(Uuid::from_u128(0xA3))
            }),
            ("only some of the session's libraries", |r| {
                r.normalized_query.as_mut().unwrap().filters.library_ids =
                    vec![LIBRARY]
            }),
            ("an unfiltered query missing series", |r| {
                r.counts.series.total = 2
            }),
        ];
        for (name, edit) in refused {
            let mut response = good.clone();
            edit(&mut response);
            assert_eq!(
                answers(&all, &response).unwrap_err(),
                CatalogIndexAnswerError::Mismatch,
                "{name}"
            );
        }
        // One kind over every library: the other partition keeps its scope
        // total (the server counts every kind of the scope), and keys of the
        // other kind are refused.
        let movies = request(
            every_library(Some(CatalogMediaKind::Movie)),
            default_query(),
        );
        let mut answer = answer_to(
            &movies,
            vec![movie(1, LIBRARY), movie(2, OTHER_LIBRARY)],
        );
        answer.counts.series.total = 4;
        assert!(answers(&movies, &answer).is_ok());
        let mixed = answer_to(
            &movies,
            vec![movie(1, LIBRARY), series(1, OTHER_LIBRARY)],
        );
        assert_eq!(
            answers(&movies, &mixed).unwrap_err(),
            CatalogIndexAnswerError::Mismatch
        );
        // A session that may read no library: nothing, and nothing to prove.
        let none = request(
            CatalogIndexScope::AllLibraries {
                kind: None,
                library_ids: Vec::new(),
            },
            default_query(),
        );
        assert!(none.normalized.is_none());
        let empty = answer_to(&none, Vec::new());
        assert!(answers(&none, &empty).is_ok());
        let edits: [(&str, Edit); 3] = [
            ("a query", |r| r.normalized_query = good_query()),
            ("an observation", |r| {
                r.observation = Some(BrowseCollectionObservation {
                    query_hash: "v1:".into(),
                    authority: CollectionAuthoringAuthority {
                        server_id: SERVER,
                        policy_revision: 7,
                        corpus_revision: 11,
                    },
                    ordered_membership_hash: "v1:".into(),
                    member_count: 0,
                })
            }),
            ("a total", |r| r.counts.movies.total = 1),
        ];
        for (name, edit) in edits {
            let mut response = empty.clone();
            edit(&mut response);
            assert_eq!(
                answers(&none, &response).unwrap_err(),
                CatalogIndexAnswerError::Mismatch,
                "{name}"
            );
        }
    }

    #[test]
    fn the_membership_hash_is_the_canonical_hash() {
        let items = vec![
            movie(1, LIBRARY),
            series(1, OTHER_LIBRARY),
            movie(2, OTHER_LIBRARY),
        ];
        let ids: Vec<MediaID> = items.iter().map(|e| e.media_id).collect();
        assert_eq!(membership_hash(&items), canonical_hash(&ids).unwrap());
        assert_eq!(
            membership_hash(&[]),
            canonical_hash(&Vec::<MediaID>::new()).unwrap()
        );
    }

    #[test]
    fn the_largest_all_libraries_answer_is_checked() {
        let all = request(
            every_library(Some(CatalogMediaKind::Movie)),
            default_query(),
        );
        let library = |n: u128| {
            if n.is_multiple_of(2) {
                LIBRARY
            } else {
                OTHER_LIBRARY
            }
        };
        let items: Vec<CatalogIndexEntry> = (0..ALL_LIBRARY_INDEX_LIMIT)
            .map(|n| movie(0x1_0000 + n as u128, library(n as u128)))
            .collect();
        let mut largest = answer_to(&all, items);
        assert_eq!(answers(&all, &largest).unwrap().summary().total, 100_000);
        largest.items.swap(0, 1);
        assert_eq!(
            answers(&all, &largest).unwrap_err(),
            CatalogIndexAnswerError::Mismatch,
            "the proof names the order"
        );
    }

    fn good_query() -> Option<CollectionBrowseQuery> {
        let all = request(every_library(None), default_query());
        all.normalized
            .map(|query| serde_json::from_value(query).unwrap())
    }

    #[test]
    fn projects_the_servers_bytes() {
        let response = index(1, 1);
        // Any UUID form serde accepts is projected in canonical form.
        let mut wire: serde_json::Value =
            serde_json::from_slice(&body(&response)).unwrap();
        wire["data"]["items"][0]["media_id"]["Movie"] =
            "6F9619FF-8B86-D011-B42D-00C04FC964FF".into();
        let index = CatalogIndex::decode(
            200,
            None,
            &serde_json::to_vec(&wire).unwrap(),
        )
        .unwrap();
        assert_eq!(
            index.summary(),
            CatalogIndexSummary {
                request_id: "00000000-0000-0000-0000-00000000beef".into(),
                stamp: CatalogIndexStamp {
                    account_id: "00000000-0000-0000-0000-000000000acc".into(),
                    server_id: "00000000-0000-0000-0000-00000000005e".into(),
                    policy_revision: i64::MAX,
                    corpus_revision: -4,
                    catalog_sequence: 5,
                    watch_sequence: 6,
                },
                total: 2,
                movies: CatalogIndexCount {
                    total: 4,
                    matched: 1
                },
                series: CatalogIndexCount {
                    total: 4,
                    matched: 1
                },
            }
        );
        let library = "00000000-0000-0000-0000-0000000000a1".to_string();
        assert_eq!(
            index.window(0, 10),
            CatalogIndexWindow {
                offset: 0,
                total: 2,
                items: vec![
                    CatalogIndexItem {
                        media_id: "6f9619ff-8b86-d011-b42d-00c04fc964ff".into(),
                        kind: CatalogMediaKind::Movie,
                        library_id: library.clone(),
                    },
                    CatalogIndexItem {
                        media_id: "00000000-0000-0000-0000-000010000001".into(),
                        kind: CatalogMediaKind::Series,
                        library_id: library,
                    },
                ],
                has_more: false,
            }
        );
        // A response type ignores fields a newer server adds.
        wire["data"]["added_later"] = serde_json::json!({"x": 1});
        wire["data"]["items"][0]["rank"] = 1.into();
        let newer = serde_json::to_vec(&wire).unwrap();
        assert_eq!(
            CatalogIndex::decode(200, None, &newer)
                .unwrap()
                .summary()
                .total,
            2
        );
    }

    #[test]
    fn a_response_with_its_query_and_observation_decodes() {
        let mut response = index(2, 1);
        response.normalized_query = Some(CollectionBrowseQuery {
            filters: MediaFilters {
                library_ids: vec![LIBRARY],
                ..Default::default()
            },
            search: None,
            expression: None,
            sort: SortCriteria::default(),
        });
        response.observation = Some(BrowseCollectionObservation {
            query_hash: "lab-v1:query".into(),
            authority: CollectionAuthoringAuthority {
                server_id: response.stamp.server_id,
                policy_revision: response.stamp.policy_revision,
                corpus_revision: response.stamp.corpus_revision,
            },
            ordered_membership_hash: "lab-v1:members".into(),
            member_count: 3,
        });
        assert_eq!(decode(&response).summary().total, 3);
        // Both are strict request types too (refutation B1): an unknown key
        // anywhere in them fails the whole response.
        for path in ["normalized_query", "observation"] {
            let mut wire: serde_json::Value =
                serde_json::from_slice(&body(&response)).unwrap();
            wire["data"][path]["added_later"] = 1.into();
            assert_eq!(
                CatalogIndex::decode(
                    200,
                    None,
                    &serde_json::to_vec(&wire).unwrap(),
                )
                .unwrap_err(),
                ResponseError::Malformed,
                "{path}"
            );
        }
    }

    #[test]
    fn windows_are_bounded() {
        let decoded = decode(&index(400, 200));
        let shape = |offset, limit| {
            let window = decoded.window(offset, limit);
            assert!(window.items.len() <= WINDOW_MAX);
            assert_eq!(window.total, 600);
            (window.offset, window.items.len(), window.has_more)
        };
        assert_eq!(shape(0, 0), (0, 0, true));
        assert_eq!(shape(0, 1), (0, 1, true));
        assert_eq!(shape(0, 256), (0, 256, true));
        assert_eq!(shape(0, 257), (0, 256, true));
        assert_eq!(shape(0, u32::MAX), (0, 256, true));
        assert_eq!(shape(344, 256), (344, 256, false));
        assert_eq!(shape(512, u32::MAX), (512, 88, false));
        assert_eq!(shape(599, 1), (599, 1, false));
        assert_eq!(shape(600, 1), (600, 0, false));
        assert_eq!(shape(u32::MAX, u32::MAX), (600, 0, false));
        // Successive full windows read every key once, in the server's order.
        let mut read = Vec::new();
        let mut offset = 0;
        loop {
            let window = decoded.window(offset, u32::MAX);
            offset += window.items.len() as u32;
            read.extend(window.items);
            if !window.has_more {
                break;
            }
        }
        assert_eq!(read.len(), 600);
        assert!(
            read[..400]
                .iter()
                .all(|i| i.kind == CatalogMediaKind::Movie)
        );
        assert!(
            read[400..]
                .iter()
                .all(|i| i.kind == CatalogMediaKind::Series)
        );
        assert_eq!(read[599].media_id, "00000000-0000-0000-0000-000010000257");

        let empty = decode(&index(0, 0));
        assert_eq!(
            empty.window(0, 256),
            CatalogIndexWindow {
                offset: 0,
                total: 0,
                items: Vec::new(),
                has_more: false,
            }
        );
    }

    #[test]
    fn the_largest_index_decodes_and_one_more_key_does_not() {
        let largest = index(ALL_LIBRARY_INDEX_LIMIT, 0);
        assert_eq!(decode(&largest).summary().total, 100_000);
        let mut over = largest;
        over.items.push(CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(7))),
            library_id: LibraryId(LIBRARY),
        });
        over.movies.push(ALL_LIBRARY_INDEX_LIMIT as u32);
        over.counts.movies.matched += 1;
        over.counts.movies.total += 1;
        assert_eq!(
            CatalogIndex::decode(200, None, &body(&over)).unwrap_err(),
            ResponseError::Malformed
        );
    }

    #[test]
    fn inconsistent_indices_are_malformed() {
        type Edit = fn(&mut AllLibraryIndicesResponse);
        let edits: [(&str, Edit); 16] = [
            ("schema", |r| r.schema_version = 2),
            ("incomplete", |r| r.complete = false),
            ("nil request", |r| r.request_id = Uuid::nil()),
            ("nil account", |r| r.stamp.account_id = Uuid::nil()),
            ("negative sequence", |r| r.stamp.watch_sequence = -1),
            ("season", |r| {
                r.items[0].media_id = MediaID::Season(SeasonID(Uuid::max()))
            }),
            ("nil media", |r| {
                r.items[0].media_id = MediaID::Movie(MovieID(Uuid::nil()))
            }),
            ("nil library", |r| {
                r.items[1].library_id = LibraryId(Uuid::nil())
            }),
            ("duplicate", |r| r.items[1].media_id = r.items[0].media_id),
            ("missing position", |r| {
                r.movies.pop();
            }),
            ("extra position", |r| r.series.push(9)),
            ("wrong partition", |r| r.series[0] = 0),
            ("out of order", |r| r.movies.swap(0, 1)),
            ("matched", |r| r.counts.series.matched = 0),
            ("total", |r| r.counts.movies.total = 1),
            ("strict stamp", |_| {}),
        ];
        for (name, edit) in edits {
            let mut response = index(2, 1);
            edit(&mut response);
            let mut bytes = body(&response);
            if name == "strict stamp" {
                // AllLibraryIndexStamp is deny_unknown_fields (refutation B1).
                let mut value: serde_json::Value =
                    serde_json::from_slice(&bytes).unwrap();
                value["data"]["stamp"]["added_later"] = 1.into();
                bytes = serde_json::to_vec(&value).unwrap();
            }
            assert_eq!(
                CatalogIndex::decode(200, None, &bytes).unwrap_err(),
                ResponseError::Malformed,
                "{name}"
            );
        }
        let mut huge = body(&index(1, 0));
        huge.resize(CATALOG_INDEX_MAX_BYTES + 1, b' ');
        assert_eq!(
            CatalogIndex::decode(200, None, &huge).unwrap_err(),
            ResponseError::TooLarge
        );
        // The server's refusals reach the caller classified.
        for (reason, expected) in [
            (
                CATALOG_INDEX_PREPARING,
                ResponseError::Preparing {
                    retry_after_seconds: 1,
                },
            ),
            (
                "index_changed",
                ResponseError::Conflict {
                    code: Some("index_changed".into()),
                },
            ),
        ] {
            let answer = app_error(409, reason);
            assert_eq!(
                CatalogIndex::decode(
                    answer.status,
                    answer.retry_after.as_deref(),
                    &answer.body
                )
                .unwrap_err(),
                expected
            );
        }
    }
}
