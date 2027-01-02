//! UniFFI declarations of ferrex-client-core's projections.
//!
//! client-core has no UniFFI dependency. Each `#[uniffi::remote]` item below
//! restates one of its types field for field (the compiler rejects a
//! mismatch), so the types cross as they are, in this crate's namespace:
//! `FerrexConnectFfi` in Swift and `com.ferrex.connectivity` in Kotlin.
mod account;
mod catalog;
mod channels;
mod collections;
mod feature;
mod offline;
mod playback;
mod references;
mod search;

use std::sync::Arc;

use ferrex_client_core::{
    ResponseError,
    catalog_index::{
        CatalogCardCaption, CatalogCardFacts, CatalogCardSort,
        CatalogFilterMode, CatalogIndex, CatalogIndexAnswerError,
        CatalogIndexCapabilities, CatalogIndexCount, CatalogIndexItem,
        CatalogIndexQuery, CatalogIndexRequest as Request,
        CatalogIndexRequestError, CatalogIndexScope, CatalogIndexStamp,
        CatalogIndexSummary, CatalogIndexWindow, CatalogMediaKind,
        CatalogRange, CatalogSort, CatalogSortGroup, CatalogSortOrder,
        CatalogWatchStatus,
    },
    home::{
        Home, HomeArtworkCategory, HomeCapabilities, HomeCatalogSlot,
        HomeCatalogStatus, HomeChannelArtwork, HomeChannelList,
        HomeChannelPlacement, HomeChannelWindow, HomeChannelsConfig,
        HomeEnrollment, HomeItem, HomeItemPlayback, HomeItemWatch,
        HomeMediaKind, HomePlayHint, HomeRead, HomeRow, HomeRowSource,
        HomeRowSources, HomeRowStatus, HomeRowType, HomeRowWindow,
        HomeSuggestions, HomeSummary, HomeWatchStatus,
    },
    watch::{
        MediaProgress, NextEpisodeHint, NextEpisodeReason, SeriesEpisodeState,
        SeriesEpisodeWatch, SeriesEpisodeWindow, SeriesSeasonWatch,
        SeriesSeasonWindow, SeriesWatch, SeriesWatchSummary,
        decode_media_progress as media_progress,
        decode_next_episode as next_episode,
    },
};

/// Why a response cannot be used. It never carries the server's message or
/// body. `code` is the server's reason token when it sent one (its
/// `error.code`, or its `error.message` when that is a token); prose never
/// becomes a code. Each decoder documents the codes its endpoint answers.
#[uniffi::remote(Error)]
pub enum ResponseError {
    /// HTTP 409 `catalog_index_preparing`, exactly as the server sends it
    /// (body and `Retry-After`): ask again after `retry_after_seconds`, which
    /// is always 1. Any near miss is a `Conflict` with no code.
    Preparing { retry_after_seconds: u64 },
    /// HTTP 401.
    Unauthorized,
    /// HTTP 403.
    Forbidden,
    /// HTTP 404. With no code, the route itself may be missing (an older
    /// server).
    NotFound { code: Option<String> },
    /// Any other HTTP 409: the server refused because state changed or it
    /// cannot serve this request. Branch on `code`. Retry unchanged only for
    /// a code the endpoint documents as retryable, never for an unknown code
    /// or none.
    Conflict { code: Option<String> },
    /// HTTP 429 or 503. `retry_after_seconds` is the response's `Retry-After`
    /// in seconds, clamped to 1...86,400; nil when the header was absent or
    /// not a number of seconds.
    Busy { retry_after_seconds: Option<u64> },
    /// Any other refusal, or a status no endpoint answers with.
    Rejected { status: u16, code: Option<String> },
    /// HTTP 5xx other than 503.
    ServerFailure { status: u16 },
    /// A success larger than the endpoint's bound.
    TooLarge,
    /// A success whose body is not a valid response of the endpoint.
    Malformed,
}

#[uniffi::remote(Enum)]
pub enum CatalogMediaKind {
    Movie,
    Series,
}

/// A sort the index prepares that this client offers (Android's
/// `BrowseSortField`, in its order).
#[uniffi::remote(Enum)]
pub enum CatalogSort {
    Title,
    DateAdded,
    CreatedAt,
    ReleaseDate,
    LastWatched,
    Rating,
    Runtime,
    Popularity,
    Bitrate,
    FileSize,
    ContentRating,
    Resolution,
}

/// A filter mode the index applies that this client offers (Android's
/// `BrowseFilterField`, in its order).
#[uniffi::remote(Enum)]
pub enum CatalogFilterMode {
    /// Every index query names its kinds.
    MediaType,
    GenresAny,
    YearRange,
    RatingRange,
    ResolutionRange,
    WatchStatus,
    TitleOverviewSearch,
    /// Match any selected primary parental rating.
    ContentRatingsAny,
}

/// What the server's index service offers this client.
#[uniffi::remote(Record)]
pub struct CatalogIndexCapabilities {
    /// The server prepares one library's index for this client (Android's
    /// `usable`).
    pub library_reads: bool,
    /// The server prepares the all-libraries index for this client
    /// (Android's `allUsable`).
    pub all_library_reads: bool,
    /// The sorts this client offers that the server prepares, in this
    /// client's order. Empty when neither read is offered; offer them only
    /// for a read its flag allows.
    pub sorts: Vec<CatalogSort>,
    /// The filter modes this client offers that the server applies. Empty
    /// when neither read is offered.
    pub filter_modes: Vec<CatalogFilterMode>,
    /// The most keys an index answer may carry: the server's `max_members`,
    /// at most 100,000. 0 when neither read is offered.
    pub max_members: u32,
}

/// Decode a response of `GET /api/v1/libraries/indices/capabilities` from its
/// HTTP status, its `Retry-After` header as received (or nil), and the whole
/// body (at most 64 KiB), as Android reads it: an unknown sort or filter mode
/// is dropped, never a failure, and each list counts as sent against its
/// limit of 32. `NotFound` with no code, or `ServerFailure` 501: the server
/// has no index service.
#[uniffi::export]
pub fn decode_catalog_index_capabilities(
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<CatalogIndexCapabilities, ResponseError> {
    CatalogIndexCapabilities::decode(status, retry_after.as_deref(), &body)
}

#[uniffi::remote(Record)]
pub struct CatalogCardSort {
    pub field: CatalogSort,
    pub value: Option<i64>,
}

#[uniffi::remote(Record)]
pub struct CatalogCardFacts {
    pub series: bool,
    pub year: Option<i32>,
    pub available_seasons: Option<u16>,
    pub number_of_seasons: Option<u16>,
    pub runtime_minutes: Option<u32>,
    pub rating_tenths: Option<u8>,
    pub content_rating: Option<String>,
    pub resolution: Option<u32>,
    pub file_size: Option<u64>,
    pub bitrate: Option<u64>,
}

#[uniffi::remote(Record)]
pub struct CatalogCardCaption {
    pub primary: String,
    pub technical: Option<String>,
}

/// Project the selected sort value and cached facts for a visible card.
#[uniffi::export]
pub fn catalog_card_caption(
    sort: Option<CatalogCardSort>,
    facts: CatalogCardFacts,
    wide: bool,
) -> CatalogCardCaption {
    ferrex_client_core::catalog_index::catalog_card_caption(sort, facts, wide)
}

/// One group in a prepared order, identified by its first member.
#[uniffi::remote(Record)]
pub struct CatalogSortGroup {
    pub start: u32,
    pub label: String,
}

/// One key of the index; join it to a card from the FlatBuffers cache.
#[uniffi::remote(Record)]
pub struct CatalogIndexItem {
    /// Canonical lowercase UUID.
    pub media_id: String,
    pub kind: CatalogMediaKind,
    /// Canonical lowercase UUID.
    pub library_id: String,
}

/// At most 256 items of the index from `offset`.
#[uniffi::remote(Record)]
pub struct CatalogIndexWindow {
    /// Position of the first item: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// Items in the whole index.
    pub total: u32,
    pub items: Vec<CatalogIndexItem>,
    /// Items remain after this window.
    pub has_more: bool,
}

/// The authority and sequences the index was read at. Send it back as the
/// next request's `expected`.
#[uniffi::remote(Record)]
pub struct CatalogIndexStamp {
    pub account_id: String,
    pub server_id: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub catalog_sequence: i64,
    pub watch_sequence: i64,
}

/// One partition's library total and the members that matched the query.
#[uniffi::remote(Record)]
pub struct CatalogIndexCount {
    pub total: u64,
    pub matched: u64,
}

/// Everything about the index except its items.
#[uniffi::remote(Record)]
pub struct CatalogIndexSummary {
    /// Canonical lowercase UUID of the request this answers.
    pub request_id: String,
    pub stamp: CatalogIndexStamp,
    /// Items in the index.
    pub total: u32,
    pub movies: CatalogIndexCount,
    pub series: CatalogIndexCount,
}

/// A library catalog index response, decoded and checked in Rust. The keys
/// stay here; hosts read them in windows of at most 256.
///
/// `decode_answer` checks an answer against the `CatalogIndexRequest` built
/// for it, and `decode` checks a response on its own. Either checks:
/// - the success envelope, at most 32 MiB;
/// - schema version 1, `complete`, and at most 100,000 keys;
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
/// `decode_answer` also checks what Android's `LibraryCatalogResponse.validate`
/// (one library) and `validateAllForCollection` (all libraries) check against
/// the request: its request id and expected stamp; at most the `max_members`
/// keys of the capabilities it was built with, each of the kind asked for and
/// in its scope; `total == matched` for
/// a query that does not narrow membership, and one library's other partition
/// empty; `normalized_query` equal to the one the request implies; on an
/// all-libraries read, the observation proof (the stamp's authority, the
/// canonical hashes of the normalized query and of the media ids in order,
/// and the key count); and, for a session that may read no library, no key,
/// no totals and neither a query nor a proof. The normalized query is compared
/// once the server's type has read it, so an echo that leaves out a key whose
/// value is null is the same query, where Android compares the JSON. A failed
/// check is `CatalogIndexAnswerError.Mismatch`, apart from an answer that is
/// no valid index (`Unusable`).
///
/// The caller checks what needs the session's authority, from `summary()`:
/// the stamp's account, server, policy and corpus revisions are the
/// session's, and a scoped read's library is one the session may read
/// (before sending).
///
/// `decode` knows no request: its caller checks the request id, the expected
/// stamp, the key count, the totals and each key's library from `summary()`
/// and `window()`. It drops the normalized query and the observation, so its
/// caller can check the query only from the raw bytes, and the proof goes
/// unchecked, as on Android's library read.
#[derive(Debug, uniffi::Object)]
pub struct CatalogIndexHandle(CatalogIndex);

#[uniffi::export]
impl CatalogIndexHandle {
    /// Decode a response of `POST /api/v1/libraries/indices/all` from its
    /// HTTP status, its `Retry-After` header as received (or nil), and the
    /// whole body.
    ///
    /// The endpoint's refusals, by `ResponseError` and code:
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
    #[uniffi::constructor]
    pub fn decode(
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, ResponseError> {
        CatalogIndex::decode(status, retry_after.as_deref(), &body).map(Self)
    }

    /// Decode the answer to `request` from its HTTP status, its `Retry-After`
    /// header as received (or nil), and the whole body, and check it against
    /// the request. What `decode` would refuse is `Unusable` with `decode`'s
    /// `ResponseError`, refusals included; a valid index that does not answer
    /// the request is `Mismatch`.
    #[uniffi::constructor]
    pub fn decode_answer(
        request: Arc<CatalogIndexRequest>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, CatalogIndexAnswerError> {
        CatalogIndex::decode_answer(
            &request.0,
            status,
            retry_after.as_deref(),
            &body,
        )
        .map(Self)
    }

    /// Read once with the order. Older servers have no boundaries.
    pub fn sort_groups(&self) -> Vec<CatalogSortGroup> {
        self.0.sort_groups().to_vec()
    }

    /// Optional card sort values for the same bounded window of admitted keys.
    pub fn card_sorts(&self, offset: u32, limit: u32) -> Vec<CatalogCardSort> {
        self.0.card_sorts(offset, limit)
    }

    /// Identity, stamp and totals for this order.
    pub fn summary(&self) -> CatalogIndexSummary {
        self.0.summary()
    }

    /// At most `min(limit, 256)` items from `offset`. An offset past the end
    /// reads an empty window.
    pub fn window(&self, offset: u32, limit: u32) -> CatalogIndexWindow {
        self.0.window(offset, limit)
    }
}

/// A sort direction.
#[uniffi::remote(Enum)]
pub enum CatalogSortOrder {
    Ascending,
    Descending,
}

/// An inclusive range of one filter.
#[uniffi::remote(Record)]
pub struct CatalogRange {
    pub min: u16,
    pub max: u16,
}

/// A watch-state filter.
#[uniffi::remote(Enum)]
pub enum CatalogWatchStatus {
    Unwatched,
    InProgress,
    Completed,
    /// Watched within the last `days` days, 1 to 36,500.
    RecentlyWatched {
        days: u32,
    },
}

/// What an index read asks for (Android's `LibraryBrowseQuery`). The request
/// sends it canonical: genre names trimmed, lowercased, deduplicated and
/// sorted, the search trimmed and dropped when empty.
#[uniffi::remote(Record)]
pub struct CatalogIndexQuery {
    pub sort: CatalogSort,
    pub order: CatalogSortOrder,
    /// Any of these genres; at most 100, each non-empty and at most 200
    /// bytes once trimmed.
    pub genres: Vec<String>,
    /// Primary parental ratings, including OTHER and UNRATED.
    pub content_ratings: Vec<String>,
    /// Release years, at most 9999.
    pub year_range: Option<CatalogRange>,
    /// Ratings in tenths of a point, at most 100.
    pub rating_range: Option<CatalogRange>,
    /// Vertical resolutions in pixels.
    pub resolution_range: Option<CatalogRange>,
    pub watch_status: Option<CatalogWatchStatus>,
    /// Text searched in titles and overviews, at most 512 bytes once trimmed.
    pub search: Option<String>,
}

/// Which libraries an index read covers.
#[uniffi::remote(Enum)]
pub enum CatalogIndexScope {
    /// One library, which the caller has checked the session may read, and
    /// the kind it holds.
    Library {
        library_id: String,
        kind: CatalogMediaKind,
    },
    /// Every library the session may read (`library_ids`, as its content
    /// access names them), for both kinds (nil) or one.
    AllLibraries {
        kind: Option<CatalogMediaKind>,
        library_ids: Vec<String>,
    },
}

/// Why an index request was not built.
#[uniffi::remote(Error)]
pub enum CatalogIndexRequestError {
    /// The request ID, a library ID or an ID of the expected stamp is not a
    /// UUID, or is the nil UUID.
    InvalidId,
    /// The query is outside the bounds the server accepts.
    InvalidQuery,
    /// The capabilities do not offer this read, its sort, or a filter mode it
    /// needs.
    Unsupported,
}

/// Why `CatalogIndexHandle.decode_answer` did not take an answer. A type of
/// its own, so `ResponseError`, which hosts switch over exhaustively, keeps
/// its cases.
#[uniffi::remote(Error)]
pub enum CatalogIndexAnswerError {
    /// The response cannot be used whatever was asked: one of `decode`'s
    /// refusals, or a success that is no valid index.
    Unusable { error: ResponseError },
    /// A valid index that does not answer this request: another request's
    /// or another stamp's, another query's, more keys than it may carry, a
    /// key of another kind or outside its scope, totals its query cannot
    /// have, or a proof that does not hold. Android and iOS report this apart
    /// from an answer they cannot read.
    Mismatch,
}

/// An index request built in Rust. POST `body()` to `path()`, then pass the
/// answer with this request to `CatalogIndexHandle.decode_answer`.
#[derive(Debug, uniffi::Object)]
pub struct CatalogIndexRequest(Request);

#[uniffi::export]
impl CatalogIndexRequest {
    /// The request for `query` over `scope`, with the host's fresh
    /// `request_id` and, to read again at a known stamp, the last answer's
    /// stamp as `expected` (the server then refuses with `index_changed` if
    /// the index moved). Built only when `capabilities` offer the scope's
    /// read, the query's sort and every filter mode it needs; the answer may
    /// carry at most their `max_members` keys.
    #[uniffi::constructor]
    pub fn new(
        request_id: String,
        scope: CatalogIndexScope,
        query: CatalogIndexQuery,
        capabilities: CatalogIndexCapabilities,
        expected: Option<CatalogIndexStamp>,
    ) -> Result<Self, CatalogIndexRequestError> {
        Request::new(&request_id, scope, query, &capabilities, expected)
            .map(Self)
    }

    /// The path to POST to, relative to the server's origin.
    pub fn path(&self) -> String {
        self.0.path().to_owned()
    }

    /// The JSON body to send.
    pub fn body(&self) -> Vec<u8> {
        self.0.body()
    }

    /// Canonical lowercase UUID of the request.
    pub fn request_id(&self) -> String {
        self.0.request_id()
    }
}

/// The Home read to send: its path and what it asked for. Pass it back to
/// `HomeHandle.decode` with the answer.
#[uniffi::remote(Record)]
pub struct HomeRead {
    /// Path and query to GET, relative to the server's origin.
    pub path: String,
    /// 1 for the legacy read, 2 for the source-aware read.
    pub sources_version: u32,
    /// 1 when the read asks for separate channel resume cards.
    pub channel_resume_version: Option<u32>,
    /// The most items a row of the answer may carry.
    pub item_limit: u32,
}

/// What the server's capabilities say about Home.
#[uniffi::remote(Record)]
pub struct HomeCapabilities {
    /// Canonical lowercase UUID; check it is the session's server.
    pub server_id: String,
    /// The read to send, or nil when this server's Home is not one this
    /// client reads.
    pub read: Option<HomeRead>,
}

/// Decode a response of `GET /api/v1/native-capabilities` from its HTTP
/// status, its `Retry-After` header as received (or nil), and the whole body,
/// and choose the Home read as Android does: the source-aware read only for
/// version 1 row sources with the one channels descriptor this client reads,
/// channel resume cards only at version 1 on a source-aware read. Only
/// `schema_version`, `server_id` and `home` are read; another service's entry
/// cannot fail it.
#[uniffi::export]
pub fn decode_home_capabilities(
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<HomeCapabilities, ResponseError> {
    HomeCapabilities::decode(status, retry_after.as_deref(), &body)
}

#[uniffi::remote(Enum)]
pub enum HomeCatalogStatus {
    Unconfigured,
    Ready,
}

#[uniffi::remote(Enum)]
pub enum HomeRowType {
    ContinueWatching,
    Collection,
    /// Only on a source-aware read.
    Channels,
}

#[uniffi::remote(Enum)]
pub enum HomeRowStatus {
    Ready,
    Empty,
    Hidden,
    /// See the row's `unavailable_reason`.
    Unavailable,
}

#[uniffi::remote(Enum)]
pub enum HomeMediaKind {
    Movie,
    Series,
    Season,
    Episode,
}

#[uniffi::remote(Enum)]
pub enum HomeWatchStatus {
    Unwatched,
    InProgress,
    Completed,
}

#[uniffi::remote(Enum)]
pub enum HomePlayHint {
    Play,
    Resume,
    NextEpisode,
}

#[uniffi::remote(Enum)]
pub enum HomeEnrollment {
    Pending,
    Skipped,
    Configured,
}

/// The server's suggestions.
#[uniffi::remote(Enum)]
pub enum HomeSuggestions {
    /// A version this client does not read: send no suggestion action.
    Unsupported { version: u32 },
    V1 {
        enrollment: HomeEnrollment,
        recommended_row_keys: Vec<String>,
    },
}

/// The server's row-source support.
#[uniffi::remote(Record)]
pub struct HomeRowSources {
    pub version: u32,
    pub max_rows: u32,
    pub max_attached_collections: u32,
    /// Version 1 with the channels descriptor this client reads.
    pub channels_supported: bool,
}

/// The saved Channels configuration, on a source-aware read.
#[uniffi::remote(Enum)]
pub enum HomeChannelsConfig {
    NotConfigured,
    /// Read the saved channels as `HomeChannelList.saved`.
    Configured {
        channel_count: u32,
    },
    /// Unknown or malformed: Home stays readable; do not edit the selection.
    Unsupported,
}

/// Where a row's items come from.
#[uniffi::remote(Enum)]
pub enum HomeRowSource {
    Operational,
    /// Read the authorized channels as `HomeChannelList.row`. Never a
    /// playback permit.
    Channels {
        version: u32,
        channel_count: u32,
    },
    Catalog {
        definition_revision: String,
    },
    Collection {
        collection_id: String,
        definition_revision: u64,
        rule_hash: Option<String>,
        window_limit: Option<u16>,
        membership_fingerprint: Option<String>,
        evaluated_at_ms: i64,
    },
    /// A kind this client does not read.
    Unsupported,
}

/// An item's watch state for shelf display.
#[uniffi::remote(Record)]
pub struct HomeItemWatch {
    pub status: HomeWatchStatus,
    /// 0 to 1.
    pub progress: Option<f32>,
    pub position_seconds: Option<f32>,
    pub duration_seconds: Option<f32>,
    pub last_watched_epoch_seconds: Option<i64>,
}

/// An item's playback action.
#[uniffi::remote(Record)]
pub struct HomeItemPlayback {
    /// Canonical lowercase UUID of the movie or episode to play.
    pub target_media_id: String,
    pub target_media_kind: HomeMediaKind,
    pub hint: HomePlayHint,
}

/// One item of a row: display data only, with no library ID. UUIDs are
/// canonical lowercase strings.
#[uniffi::remote(Record)]
pub struct HomeItem {
    /// `kind:uuid`, stable across reads.
    pub id: String,
    pub media_id: String,
    pub media_kind: HomeMediaKind,
    pub title: String,
    pub subtitle: Option<String>,
    pub poster_iid: Option<String>,
    pub backdrop_iid: Option<String>,
    pub release_date: Option<String>,
    pub release_year: Option<u16>,
    pub runtime_minutes: Option<u32>,
    pub audience_rating: Option<f32>,
    pub critic_rating: Option<f32>,
    pub watch: Option<HomeItemWatch>,
    pub playback: Option<HomeItemPlayback>,
    pub reason: Option<String>,
}

/// One qualified media item placed alongside the Home row's ordinary cards.
#[uniffi::remote(Record)]
pub struct HomeCatalogSlot {
    pub position: u16,
    pub title: ferrex_client_core::catalog::CatalogTitle,
}

/// One row, with its items (at most the read's item limit).
#[uniffi::remote(Record)]
pub struct HomeRow {
    pub catalog: Vec<HomeCatalogSlot>,
    pub row_key: String,
    pub row_type: HomeRowType,
    pub title: String,
    pub reason: Option<String>,
    pub collection_id: Option<String>,
    pub definition_revision: Option<String>,
    pub position: u32,
    pub pinned: bool,
    pub hidden: bool,
    pub status: HomeRowStatus,
    /// Milliseconds since the Unix epoch.
    pub evaluated_at_ms: Option<i64>,
    pub can_copy: bool,
    pub unavailable_reason: Option<String>,
    pub source: Option<HomeRowSource>,
    pub items: Vec<HomeItem>,
}

/// Everything about Home except its rows and channel lists.
#[uniffi::remote(Record)]
pub struct HomeSummary {
    pub schema_version: u32,
    /// Canonical lowercase UUID; check it is the session's server.
    pub server_id: String,
    /// Check it is the session's policy revision.
    pub policy_revision: i64,
    /// Check it is the session's corpus revision.
    pub corpus_revision: i64,
    pub catalog_status: HomeCatalogStatus,
    pub catalog_revision: String,
    pub layout_revision: i64,
    pub taste_supported: bool,
    pub taste_enabled: bool,
    pub suggestions: Option<HomeSuggestions>,
    pub row_sources: Option<HomeRowSources>,
    pub channels_config: Option<HomeChannelsConfig>,
    /// The saved Channels selection may be edited.
    pub channels_manageable: bool,
    pub row_count: u32,
    pub item_count: u32,
    /// Read them as `HomeChannelList.resume`.
    pub resume_channel_count: u32,
}

/// Successive whole rows with at most 256 items in all.
#[uniffi::remote(Record)]
pub struct HomeRowWindow {
    /// Position of the first row: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    pub total: u32,
    pub rows: Vec<HomeRow>,
    pub has_more: bool,
}

/// The channel lists Home carries.
#[uniffi::remote(Enum)]
pub enum HomeChannelList {
    /// The Channels row's authorized channels.
    Row,
    /// The saved configuration's channels, including unavailable ones.
    Saved,
    /// Recent channels to resume.
    Resume,
}

/// At most 256 channel IDs (canonical lowercase UUIDs) of one list.
#[uniffi::remote(Record)]
pub struct HomeChannelWindow {
    pub offset: u32,
    pub total: u32,
    pub channel_ids: Vec<String>,
    pub has_more: bool,
}

/// Intrinsic size category of a catalog image.
#[uniffi::remote(Enum)]
pub enum HomeArtworkCategory {
    Poster,
    Backdrop,
    Thumbnail,
    Profile,
}

/// A channel artwork override. Crop coordinates use units of 1/10000.
#[uniffi::remote(Record)]
pub struct HomeChannelArtwork {
    pub iid: String,
    pub category: Option<HomeArtworkCategory>,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// One visible Home channel's placement and saved programme progress.
#[uniffi::remote(Record)]
pub struct HomeChannelPlacement {
    pub channel_id: String,
    pub title: String,
    pub poster: Option<HomeChannelArtwork>,
    pub backdrop: Option<HomeChannelArtwork>,
    pub personal: bool,
    pub session_id: String,
    pub session_revision: u64,
    pub has_position: bool,
    pub progress: Option<f32>,
    pub continue_index: Option<u32>,
}

/// A Home response, decoded and checked in Rust against the read it answers.
/// Rows and channel lists stay here; hosts read them in windows.
///
/// `decode` checks the response on its own, as Android's Home controller
/// does: the success envelope (at most 2 MiB); the read's schema version, and
/// the channels descriptor on a source-aware answer; a layout revision of at
/// least 0 and a catalog revision of at most 256 bytes; at most 33 rows (34
/// with the Channels row, only on a source-aware read) with unique keys of 1
/// to 128 `[A-Za-z0-9_-]` and positions 0 to n-1; a well-formed Channels row
/// and collection rows; at most the read's item limit per row, each item's id
/// and kind agreeing with its media id; at most 256 recommended row keys.
///
/// The caller checks `summary()`'s `server_id`, `policy_revision` and
/// `corpus_revision` against its session.
#[derive(Debug, uniffi::Object)]
pub struct HomeHandle(Home);

#[uniffi::export]
impl HomeHandle {
    /// Decode the answer to `read` from its HTTP status, its `Retry-After`
    /// header as received (or nil), and the whole body.
    ///
    /// The endpoint's refusals, by `ResponseError` and code:
    /// - `Conflict` `home_authority_changed`: refresh the session's authority
    ///   before reading again.
    /// - `Rejected` (422) `home_invalid_limit`,
    ///   `home_unsupported_sources_version` or
    ///   `home_unsupported_channel_resume_version`: this server does not read
    ///   the request; read the capabilities again rather than retrying.
    /// - `Busy` (503) `home_source_timeout`: retry later.
    /// - `ServerFailure`: Home is unavailable until the user reloads.
    #[uniffi::constructor]
    pub fn decode(
        read: HomeRead,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, ResponseError> {
        Home::decode(&read, status, retry_after.as_deref(), &body).map(Self)
    }

    /// Everything about Home except its rows and channel lists.
    pub fn summary(&self) -> HomeSummary {
        self.0.summary()
    }

    /// Up to `limit` whole rows from `offset`, stopping before a row that
    /// would take the window past 256 items. With `limit` at least 1, a
    /// window that is not past the end carries at least one row.
    pub fn rows(&self, offset: u32, limit: u32) -> HomeRowWindow {
        self.0.rows(offset, limit)
    }

    /// At most 256 channel placements for this accepted Home snapshot.
    pub fn channel_placements(
        &self,
        offset: u32,
        limit: u32,
    ) -> Vec<HomeChannelPlacement> {
        self.0.channel_placements(offset, limit)
    }

    /// At most `min(limit, 256)` channel IDs of `list` from `offset`.
    pub fn channel_ids(
        &self,
        list: HomeChannelList,
        offset: u32,
        limit: u32,
    ) -> HomeChannelWindow {
        self.0.channel_ids(list, offset, limit)
    }
}

/// One item's progress.
#[uniffi::remote(Record)]
pub struct MediaProgress {
    /// Seconds watched; 0 for an item completed without stored progress.
    pub position_seconds: f32,
    /// The item's length in seconds; 0 for an item completed without stored
    /// progress.
    pub duration_seconds: f32,
    /// `position / duration * 100`, 100 for an item completed without stored
    /// progress, nil when the server could not compute it (zero duration).
    pub percentage: Option<f32>,
    pub is_completed: bool,
}

/// Decode a response of `GET /api/v1/media/{id}/progress` for
/// `requested_media_id` from its HTTP status, its `Retry-After` header as
/// received (or nil), and the whole body. nil is an item with neither
/// progress nor a completion. `requested_media_id` is the logical movie or
/// episode ID, never a playable file's: the route answers a file ID with the
/// item's logical ID, which then matches no request.
///
/// It checks the answer names the requested item and that position, duration
/// and percentage are not negative. A null percentage (the server's answer
/// for a zero duration) reads as nil. Refusals are plain text, classified by
/// status: `NotFound` when the item does not exist or the account may not
/// read it, `Rejected` (400) when the ID names no movie or episode,
/// `ServerFailure` when the server could not read watch state.
#[uniffi::export]
pub fn decode_media_progress(
    requested_media_id: String,
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<Option<MediaProgress>, ResponseError> {
    media_progress(&requested_media_id, status, retry_after.as_deref(), &body)
}

#[uniffi::remote(Enum)]
pub enum NextEpisodeReason {
    ResumeInProgress,
    FirstUnwatched,
    /// A reason this client does not know.
    Unknown,
}

/// The episode to play next.
#[uniffi::remote(Record)]
pub struct NextEpisodeHint {
    pub season_number: u16,
    pub episode_number: u16,
    /// Canonical lowercase UUID of a playable file of the episode.
    pub playable_media_id: Option<String>,
    pub reason: NextEpisodeReason,
}

/// Decode a response of `GET /api/v1/watch/series/{tmdb_id}/next` for
/// `requested_tmdb_series_id`; nil is a series with no next episode. A next
/// episode of another series is `Malformed`.
#[uniffi::export]
pub fn decode_next_episode(
    requested_tmdb_series_id: u64,
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<Option<NextEpisodeHint>, ResponseError> {
    next_episode(
        requested_tmdb_series_id,
        status,
        retry_after.as_deref(),
        &body,
    )
}

#[uniffi::remote(Enum)]
pub enum SeriesEpisodeState {
    /// Not started; also a state this client does not know.
    Unwatched,
    InProgress,
    Completed,
}

/// One episode's watch state.
#[uniffi::remote(Record)]
pub struct SeriesEpisodeWatch {
    pub season_number: u16,
    pub episode_number: u16,
    pub state: SeriesEpisodeState,
    /// 0 to 1: 0 unwatched, 1 completed.
    pub progress: f32,
}

/// One season's watch counts.
#[uniffi::remote(Record)]
pub struct SeriesSeasonWatch {
    pub season_number: u16,
    pub total: u32,
    pub watched: u32,
    pub in_progress: u32,
    pub is_completed: bool,
    /// Episodes the status lists for the season.
    pub episode_count: u32,
}

/// Everything about a series' watch status except its seasons and episodes.
#[uniffi::remote(Record)]
pub struct SeriesWatchSummary {
    pub tmdb_series_id: u64,
    pub total_episodes: u32,
    pub watched: u32,
    pub in_progress: u32,
    pub next_episode: Option<NextEpisodeHint>,
    pub season_count: u32,
    pub episode_count: u32,
}

/// At most 256 seasons, in season order.
#[uniffi::remote(Record)]
pub struct SeriesSeasonWindow {
    pub offset: u32,
    pub total: u32,
    pub seasons: Vec<SeriesSeasonWatch>,
    pub has_more: bool,
}

/// At most 256 episodes, in season and episode order.
#[uniffi::remote(Record)]
pub struct SeriesEpisodeWindow {
    pub offset: u32,
    pub total: u32,
    pub episodes: Vec<SeriesEpisodeWatch>,
    pub has_more: bool,
}

/// A series' watch status (`GET /api/v1/watch/series/{tmdb_id}`), decoded in
/// Rust. Seasons and episodes stay here; hosts read them in windows. The
/// status must name the series asked for; an embedded next episode of
/// another series reads as none. An unknown episode state reads as
/// unwatched and an unknown next-episode reason as `unknown`, as Android
/// reads them.
#[derive(Debug, uniffi::Object)]
pub struct SeriesWatchHandle(SeriesWatch);

#[uniffi::export]
impl SeriesWatchHandle {
    /// Decode a response for `requested_tmdb_series_id` from its HTTP status,
    /// its `Retry-After` header as received (or nil), and the whole body.
    /// Refusals are plain text, classified by status: `NotFound` when the
    /// account may not read the series, `ServerFailure` when the server could
    /// not read watch state.
    #[uniffi::constructor]
    pub fn decode(
        requested_tmdb_series_id: u64,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, ResponseError> {
        SeriesWatch::decode(
            requested_tmdb_series_id,
            status,
            retry_after.as_deref(),
            &body,
        )
        .map(Self)
    }

    /// Read a UUID-scoped response for one locally matched series.
    #[uniffi::constructor]
    pub fn decode_local(
        series: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Self, ResponseError> {
        SeriesWatch::decode_local(
            &series,
            status,
            retry_after.as_deref(),
            &body,
        )
        .map(Self)
    }

    /// Everything except the seasons and episodes.
    pub fn summary(&self) -> SeriesWatchSummary {
        self.0.summary()
    }

    /// At most `min(limit, 256)` seasons from `offset`.
    pub fn seasons(&self, offset: u32, limit: u32) -> SeriesSeasonWindow {
        self.0.seasons(offset, limit)
    }

    /// At most `min(limit, 256)` episodes from `offset`.
    pub fn episodes(&self, offset: u32, limit: u32) -> SeriesEpisodeWindow {
        self.0.episodes(offset, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_api_types::api::types::ApiErrorBody;

    /// The watch reads, through the exports.
    #[test]
    fn watch_reads_cross_through_the_exports() {
        let media = "00000000-0000-4000-8000-000000000401";
        let progress = format!(
            r#"{{"status":"success","data":{{"media_id":"{media}","position":30.0,"duration":0.0,"percentage":null,"is_completed":false}}}}"#
        );
        let decoded = decode_media_progress(
            media.into(),
            200,
            None,
            progress.into_bytes(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (decoded.position_seconds, decoded.percentage),
            (30.0, None)
        );
        assert_eq!(
            decode_media_progress(
                media.into(),
                200,
                None,
                br#"{"status":"success","data":null}"#.to_vec()
            ),
            Ok(None)
        );
        assert_eq!(
            decode_media_progress(
                media.into(),
                404,
                None,
                b"Media not found".to_vec()
            ),
            Err(ResponseError::NotFound { code: None })
        );
        let episodes: Vec<String> = (1..=300)
            .map(|n| format!(r#""{n}":{{"state":"unwatched"}}"#))
            .collect();
        let status = format!(
            r#"{{"status":"success","data":{{"tmdb_series_id":7,"total_episodes":300,"watched":0,"in_progress":0,"seasons":{{"1":{{"key":{{"tmdb_series_id":7,"season_number":1}},"total":300,"watched":0,"in_progress":0,"is_completed":false,"episodes":{{{}}}}}}},"next_episode":{{"key":{{"tmdb_series_id":7,"season_number":1,"episode_number":1}},"playable_media_id":null,"reason":"first_unwatched"}}}}}}"#,
            episodes.join(",")
        );
        let handle = SeriesWatchHandle::decode(
            7,
            200,
            None,
            status.clone().into_bytes(),
        )
        .unwrap();
        assert_eq!(handle.summary().episode_count, 300);
        assert_eq!(
            handle.summary().next_episode.unwrap().reason,
            NextEpisodeReason::FirstUnwatched
        );
        let rest = handle.episodes(256, u32::MAX);
        assert_eq!((rest.episodes.len(), rest.has_more), (44, false));
        assert_eq!(rest.episodes[43].episode_number, 300);
        assert!(matches!(
            SeriesWatchHandle::decode(8, 200, None, status.into_bytes()),
            Err(ResponseError::Malformed)
        ));
        assert_eq!(
            decode_next_episode(
                7,
                200,
                None,
                br#"{"status":"success","data":null}"#.to_vec()
            ),
            Ok(None)
        );
    }

    /// A legacy server's capabilities and Home, through the exports.
    #[test]
    fn home_crosses_through_the_handle() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012x}");
        let capabilities = format!(
            r#"{{"status":"success","data":{{"schema_version":1,"server_id":"{}","home":{{"version":1}},"history":"another service's entry"}}}}"#,
            id(0x5e)
        );
        let read =
            decode_home_capabilities(200, None, capabilities.into_bytes())
                .unwrap()
                .read
                .unwrap();
        assert_eq!(read.path, "/api/v1/home?include_hidden=true&limit=20");
        let items: Vec<String> = (1..=30)
            .map(|n| {
                format!(
                    r#"{{"id":"movie:{0}","media_id":{{"Movie":"{0}"}},"media_type":"movie","title":"Movie {n}"}}"#,
                    id(n)
                )
            })
            .collect();
        let rows: Vec<String> = items
            .chunks(10)
            .enumerate()
            .map(|(n, items)| {
                format!(
                    r#"{{"row_key":"row_{n}","kind":"collection","title":"Row {n}","position":{n},"pinned":false,"hidden":false,"state":"ready","items":[{}],"can_copy":true}}"#,
                    items.join(",")
                )
            })
            .collect();
        let home = format!(
            r#"{{"status":"success","data":{{"schema_version":1,"server_id":"{}","authority":{{"policy_revision":1,"corpus_revision":2}},"catalog_status":"ready","catalog_revision":"c","layout_revision":0,"taste":{{"supported":false,"enabled":false}},"rows":[{}]}}}}"#,
            id(0x5e),
            rows.join(",")
        );
        let handle = HomeHandle::decode(
            read.clone(),
            200,
            None,
            home.clone().into_bytes(),
        )
        .unwrap();
        let summary = handle.summary();
        assert_eq!((summary.row_count, summary.item_count), (3, 30));
        assert_eq!(summary.server_id, id(0x5e));
        let window = handle.rows(1, u32::MAX);
        assert_eq!(
            (window.offset, window.rows.len(), window.has_more),
            (1, 2, false)
        );
        assert_eq!(window.rows[1].items[9].media_id, id(30));
        assert_eq!(window.rows[1].items[9].media_kind, HomeMediaKind::Movie);
        assert_eq!(handle.channel_ids(HomeChannelList::Saved, 0, 9).total, 0);
        // The answer must be the read's: schema 1 does not answer a
        // source-aware read.
        let source_aware = HomeRead {
            sources_version: 2,
            ..read.clone()
        };
        assert!(matches!(
            HomeHandle::decode(source_aware, 200, None, home.into_bytes()),
            Err(ResponseError::Malformed)
        ));
        assert_eq!(
            HomeHandle::decode(
                read,
                409,
                None,
                serde_json::to_vec(&ApiErrorBody::new(
                    409,
                    "home_authority_changed"
                ))
                .unwrap()
            )
            .unwrap_err(),
            ResponseError::Conflict {
                code: Some("home_authority_changed".into())
            }
        );
    }

    #[test]
    fn the_capabilities_cross_with_unknown_entries_dropped() {
        let body = br#"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"library_scoped_indices_v1":true,"supported_sorts":["rating","zz_new_sort","title"],"supported_filter_modes":["genres_any","zz_new_mode","media_type"],"max_members":250000}}"#;
        let offered =
            decode_catalog_index_capabilities(200, None, body.to_vec())
                .unwrap();
        assert_eq!(
            offered,
            CatalogIndexCapabilities {
                library_reads: true,
                all_library_reads: false,
                sorts: vec![CatalogSort::Title, CatalogSort::Rating],
                filter_modes: vec![
                    CatalogFilterMode::MediaType,
                    CatalogFilterMode::GenresAny
                ],
                max_members: 100_000,
            }
        );
        assert_eq!(
            decode_catalog_index_capabilities(404, None, Vec::new())
                .unwrap_err(),
            ResponseError::NotFound { code: None }
        );
    }

    #[test]
    fn a_request_built_in_rust_checks_its_answer() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012x}");
        let capabilities = decode_catalog_index_capabilities(
            200,
            None,
            br#"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"library_scoped_indices_v1":true,"supported_sorts":["title"],"supported_filter_modes":["media_type"],"max_members":100000}}"#.to_vec(),
        )
        .unwrap();
        let query = CatalogIndexQuery {
            sort: CatalogSort::Title,
            order: CatalogSortOrder::Ascending,
            content_ratings: Vec::new(),
            genres: Vec::new(),
            year_range: None,
            rating_range: None,
            resolution_range: None,
            watch_status: None,
            search: None,
        };
        let scope = CatalogIndexScope::Library {
            library_id: id(0xa1),
            kind: CatalogMediaKind::Movie,
        };
        let request = Arc::new(
            CatalogIndexRequest::new(
                id(0xbeef),
                scope.clone(),
                query.clone(),
                capabilities.clone(),
                None,
            )
            .unwrap(),
        );
        assert_eq!(request.path(), "/api/v1/libraries/indices/all");
        assert_eq!(request.request_id(), id(0xbeef));
        let sent: serde_json::Value =
            serde_json::from_slice(&request.body()).unwrap();
        assert_eq!(sent["library_id"], id(0xa1));
        let answer = |sort: &str| {
            format!(
                r#"{{"status":"success","data":{{"schema_version":1,"request_id":"{}","stamp":{{"account_id":"{}","server_id":"{}","policy_revision":1,"corpus_revision":2,"catalog_sequence":3,"watch_sequence":4}},"items":[{{"media_id":{{"Movie":"{}"}},"library_id":"{}"}}],"movies":[0],"series":[],"counts":{{"movies":{{"total":1,"matched":1}},"series":{{"total":0,"matched":0}}}},"complete":true,"normalized_query":{{"expression":null,"filters":{{"media_type":"movie","watch_status":null,"genres":[],"year_range":null,"rating_range":null,"resolution_range":null,"library_ids":["{}"]}},"sort":{{"primary":"{sort}","order":"ascending","secondary":null}},"search":null}},"observation":null}}}}"#,
                id(0xbeef),
                id(0xacc),
                id(0x5e),
                id(0x101),
                id(0xa1),
                id(0xa1)
            )
            .into_bytes()
        };
        let handle = CatalogIndexHandle::decode_answer(
            request.clone(),
            200,
            None,
            answer("title"),
        )
        .unwrap();
        assert_eq!(handle.window(0, 256).items[0].media_id, id(0x101));
        // Another query's echo does not answer it, though decode accepts it.
        assert!(
            CatalogIndexHandle::decode(200, None, answer("rating")).is_ok()
        );
        assert_eq!(
            CatalogIndexHandle::decode_answer(
                request.clone(),
                200,
                None,
                answer("rating")
            )
            .unwrap_err(),
            CatalogIndexAnswerError::Mismatch
        );
        // Its refusals are decode's, inside Unusable.
        assert_eq!(
            CatalogIndexHandle::decode_answer(request, 403, None, Vec::new())
                .unwrap_err(),
            CatalogIndexAnswerError::Unusable {
                error: ResponseError::Forbidden
            }
        );
        // A query the capabilities do not offer is not sent.
        let genres = CatalogIndexQuery {
            genres: vec!["drama".into()],
            ..query.clone()
        };
        assert_eq!(
            CatalogIndexRequest::new(
                id(0xbeef),
                scope.clone(),
                genres,
                capabilities.clone(),
                None
            )
            .unwrap_err(),
            CatalogIndexRequestError::Unsupported
        );
        assert_eq!(
            CatalogIndexRequest::new(
                "not an id".into(),
                scope,
                query,
                capabilities,
                None
            )
            .unwrap_err(),
            CatalogIndexRequestError::InvalidId
        );
    }

    #[test]
    fn the_handle_decodes_windows_and_classifies() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012x}");
        let items: Vec<String> = (0..300)
            .map(|n| {
                format!(
                    r#"{{"media_id":{{"Movie":"{}"}},"library_id":"{}"}}"#,
                    id(n + 1),
                    id(0xa1)
                )
            })
            .collect();
        let positions: Vec<String> = (0..300).map(|n| n.to_string()).collect();
        let body = format!(
            r#"{{"status":"success","data":{{"schema_version":1,"request_id":"{}","stamp":{{"account_id":"{}","server_id":"{}","policy_revision":1,"corpus_revision":2,"catalog_sequence":3,"watch_sequence":4}},"items":[{}],"movies":[{}],"series":[],"counts":{{"movies":{{"total":300,"matched":300}},"series":{{"total":0,"matched":0}}}},"complete":true,"normalized_query":null,"observation":null}}}}"#,
            id(0xbeef),
            id(0xacc),
            id(0x5e),
            items.join(","),
            positions.join(",")
        );
        let handle =
            CatalogIndexHandle::decode(200, None, body.clone().into_bytes())
                .unwrap();
        assert_eq!(handle.summary().total, 300);
        assert_eq!(handle.summary().stamp.watch_sequence, 4);
        let last = handle.window(256, u32::MAX);
        assert_eq!(
            (last.offset, last.items.len(), last.has_more),
            (256, 44, false)
        );
        assert_eq!(last.items[43].media_id, id(300));
        assert_eq!(handle.window(0, 257).items.len(), 256);
        assert!(matches!(
            CatalogIndexHandle::decode(
                200,
                None,
                body.replace("Movie", "Season").into_bytes()
            ),
            Err(ResponseError::Malformed)
        ));
        // client-core's tests classify every refusal of the endpoint; this
        // shows the header and the codes crossing, with the bodies the
        // server's AppError writes.
        let refusal =
            |status, retry_after: Option<&str>, body: ApiErrorBody| {
                CatalogIndexHandle::decode(
                    status,
                    retry_after.map(str::to_owned),
                    serde_json::to_vec(&body).unwrap(),
                )
                .unwrap_err()
            };
        assert_eq!(
            refusal(409, Some("1"), ApiErrorBody::catalog_index_preparing()),
            ResponseError::Preparing {
                retry_after_seconds: 1
            }
        );
        assert_eq!(
            refusal(409, None, ApiErrorBody::catalog_index_preparing()),
            ResponseError::Conflict { code: None }
        );
        assert_eq!(
            refusal(409, None, ApiErrorBody::new(409, "index_changed")),
            ResponseError::Conflict {
                code: Some("index_changed".into())
            }
        );
        assert_eq!(
            refusal(
                404,
                None,
                ApiErrorBody::new(404, "index_scope_unavailable")
            ),
            ResponseError::NotFound {
                code: Some("index_scope_unavailable".into())
            }
        );
        assert_eq!(
            CatalogIndexHandle::decode(429, Some("30".into()), Vec::new())
                .unwrap_err(),
            ResponseError::Busy {
                retry_after_seconds: Some(30)
            }
        );
    }
}
