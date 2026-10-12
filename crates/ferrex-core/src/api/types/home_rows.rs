//! Bounded Home identity windows, separate from canonical repository readiness.
use super::{
    catalog_indices::AllLibraryIndexStamp,
    collection_authoring::CollectionBrowseQuery,
    discovery::{DiscoveryPlaybackHint, DiscoveryWatchSummary},
    media_cards::MediaCardSummary,
};
use ferrex_model::{LibraryId, MediaID, SeriesID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const HOME_ROWS_VERSION: u16 = 1;
pub const HOME_ROWS_WINDOW_LIMIT: usize = 8;
pub const HOME_ROWS_MEMBER_LIMIT: usize = 50;
pub const HOME_ROWS_MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const HOME_ROWS_DEADLINE_SECONDS: u64 = 5;
pub const HOME_ROWS_ORDER_REVISION: u16 = 1;
pub const HOME_ROW_PREPARING: &str = "home_row_preparing";
pub const HOME_ROW_RETRY_AFTER_SECONDS: u64 = 1;
pub const HOME_ROW_UNSUPPORTED: &str = "home_row_unsupported";
pub const HOME_ROW_FAILED: &str = "home_row_failed";
pub const HOME_ROWS_CHANGED: &str = "home_rows_changed";
pub const HOME_ROWS_UPGRADE_REQUIRED: &str = "home_rows_upgrade_required";
pub const HOME_ROWS_RESPONSE_TOO_LARGE: &str = "home_rows_response_too_large";
pub const HOME_ROWS_TIMEOUT: &str = "home_rows_timeout";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeLibraryMediaKind {
    Movie,
    Series,
}

/// These are the existing native rows, independent of personalized `/home`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HomeRowKey {
    ContinueWatching,
    RecentlyAddedMovies,
    RecentlyAddedSeries,
    RecentlyReleasedMovies,
    RecentlyReleasedSeries,
    Library {
        library_id: LibraryId,
        media_kind: HomeLibraryMediaKind,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeRowWindowRequest {
    pub row_key: HomeRowKey,
    /// Only a Library key accepts a retained query. Its scope must be that key's
    /// library and media kind; the server normalizes supported simple queries.
    pub query: Option<CollectionBrowseQuery>,
    pub start: u32,
    /// Zero requests a known count/state without members.
    pub limit: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadHomeRowsRequest {
    pub schema_version: u16,
    pub request_id: Uuid,
    pub expected: Option<AllLibraryIndexStamp>,
    /// At most eight distinct row + normalized-query keys, with sum(limit)<=50.
    pub windows: Vec<HomeRowWindowRequest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowOrderingProfile {
    /// Native optional-value directions and ASCII title/UUID ordering. Newly
    /// supported Unicode titles use catalog title_key under the same C collation.
    /// Generic Browse is unchanged.
    LibraryQuery,
    /// Greatest watch activity first, then Movie/Series, UUID, library UUID.
    ContinueActivity,
    /// Newest known date first, unknown last, then typed/library identity.
    RecentNewestKnown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowWindowState {
    Ready,
    Empty,
    Preparing,
    Unsupported,
    Failed,
}

/// Exact playable Movie/Episode identity, distinct from a Series poster card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HomeRowPlaybackTarget {
    pub media_id: MediaID,
    pub library_id: LibraryId,
    /// Required for an Episode target, absent for a Movie target.
    pub parent_series_id: Option<SeriesID>,
    pub hint: DiscoveryPlaybackHint,
    /// Finite nonnegative seconds; required for Resume.
    pub resume_position_seconds: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HomeRowMember {
    /// A typed Movie/Series card. Missing presentation never erases identity.
    pub media_id: MediaID,
    pub library_id: LibraryId,
    pub summary: Option<MediaCardSummary>,
    /// Continue requires both watch and playback; other rows may leave them null.
    pub watch: Option<DiscoveryWatchSummary>,
    pub playback: Option<HomeRowPlaybackTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HomeRowWindowError {
    /// Preparing uses HOME_ROW_PREPARING and the exact retry delay below.
    pub code: String,
    pub retry_after_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeRowWindowResponse {
    pub row_key: HomeRowKey,
    pub normalized_query: Option<CollectionBrowseQuery>,
    /// Opaque server hash over selector, normalized query and ordering revision.
    pub query_hash: String,
    pub ordering_profile: HomeRowOrderingProfile,
    pub order_revision: u16,
    /// Ready/Empty have a known total; Preparing/Unsupported/Failed are unknown.
    pub total: Option<u32>,
    pub start: u32,
    pub state: HomeRowWindowState,
    /// Counts-only and non-ready states have no members. A range beyond a known
    /// nonempty row is Ready with an empty window, rather than an Empty row.
    pub members: Vec<HomeRowMember>,
    pub error: Option<HomeRowWindowError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadHomeRowsResponse {
    pub schema_version: u16,
    pub request_id: Uuid,
    /// One captured authority/catalog/watch stamp fences every returned window.
    pub stamp: AllLibraryIndexStamp,
    /// Exactly one result per request window, in request order.
    pub windows: Vec<HomeRowWindowResponse>,
}
