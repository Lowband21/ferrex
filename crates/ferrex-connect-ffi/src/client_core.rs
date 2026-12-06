//! UniFFI declarations of ferrex-client-core's projections.
//!
//! client-core has no UniFFI dependency. Each `#[uniffi::remote]` item below
//! restates one of its types field for field (the compiler rejects a
//! mismatch), so the types cross as they are, in this crate's namespace:
//! `FerrexConnectFfi` in Swift and `com.ferrex.connectivity` in Kotlin.
use ferrex_client_core::{
    ResponseError,
    catalog_index::{
        CatalogFilterMode, CatalogIndex, CatalogIndexCapabilities,
        CatalogIndexCount, CatalogIndexItem, CatalogIndexStamp,
        CatalogIndexSummary, CatalogIndexWindow, CatalogMediaKind, CatalogSort,
    },
    home::{
        Home, HomeCapabilities, HomeCatalogStatus, HomeChannelList,
        HomeChannelWindow, HomeChannelsConfig, HomeEnrollment, HomeItem,
        HomeItemPlayback, HomeItemWatch, HomeMediaKind, HomePlayHint, HomeRead,
        HomeRow, HomeRowSource, HomeRowSources, HomeRowStatus, HomeRowType,
        HomeRowWindow, HomeSuggestions, HomeSummary, HomeWatchStatus,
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
/// `decode` checks the response on its own:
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
/// The caller checks against its request and session, from `summary()` and
/// `window()`:
/// - `request_id` is the request's;
/// - the stamp's account, server, policy and corpus revisions are the
///   session's, and the stamp equals the request's `expected` when it sent
///   one;
/// - `total` is at most what it asked for, a query that does not narrow
///   membership has `total == matched` in each partition it asked for, and a
///   query for one kind leaves the other partition empty;
/// - every key's `library_id` is a library the session may read (window by
///   window).
///
/// Nobody can check the rest yet. `normalized_query` and `observation` are
/// decoded and then dropped, and neither is exposed, so these go unchecked:
/// - the normalized query equals the one the request implies;
/// - the observation proof: its authority is the stamp's, `query_hash` is the
///   canonical hash of the normalized query, `member_count` is `total`, and
///   `ordered_membership_hash` is the canonical hash of the media ids in
///   order;
/// - both are absent exactly when the session may read no library.
///
/// Android's `validateAllForCollection` checks all of these. This handle does
/// not replace it until decoding takes the request.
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

    /// Everything about the index except its items.
    pub fn summary(&self) -> CatalogIndexSummary {
        self.0.summary()
    }

    /// At most `min(limit, 256)` items from `offset`. An offset past the end
    /// reads an empty window.
    pub fn window(&self, offset: u32, limit: u32) -> CatalogIndexWindow {
        self.0.window(offset, limit)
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

/// One row, with its items (at most the read's item limit).
#[uniffi::remote(Record)]
pub struct HomeRow {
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
