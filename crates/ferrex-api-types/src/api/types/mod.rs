//! DTOs exchanged across service boundaries.
//! Modules expose intentional surfaces so downstream crates can depend on
//! specialized namespaces instead of the entire API layer.

pub mod admin;
pub mod broadcast;
pub mod catalog;
pub mod catalog_indices;
pub mod channels;
mod collection_rule_validation;
pub mod collections;
pub mod connections;
pub mod demo;
pub mod discovery;
pub mod discovery_settings;
pub mod filters;
pub mod intelligence;
pub mod library;
pub mod media;
pub mod media_cards;
pub mod media_progress;
pub mod media_repo_sync;
pub mod playback;
pub mod playback_defaults;
pub mod plays_from;
pub mod responses;
pub mod scan;
pub mod search;
pub mod server_changes;
pub mod setup;
pub mod sharing;
pub mod story;
pub mod system_collections;
pub mod trailers;
pub mod users_admin;

pub use admin::{
    MediaRootBreadcrumb, MediaRootBrowseRequest, MediaRootBrowseResponse,
    MediaRootEntry, MediaRootEntryKind,
};
pub use channels::*;
pub use collections::*;
pub use demo::{DemoLibraryStatus, DemoResetRequest, DemoStatus};
pub use discovery::{
    DISCOVERY_SECTION_AUDIENCE_RATING_PICKS, DISCOVERY_SECTION_CONTINUE_SERIES,
    DISCOVERY_SECTION_RECENTLY_ADDED, DISCOVERY_SECTION_RECENTLY_RELEASED,
    DISCOVERY_SECTION_RESUME, DISCOVERY_SECTION_UNWATCHED_SERIES,
    DiscoveryItem, DiscoveryLayoutHint, DiscoveryMediaType,
    DiscoveryPlaybackAction, DiscoveryPlaybackHint, DiscoveryRatingSummary,
    DiscoveryResponse, DiscoverySection, DiscoveryWatchState,
    DiscoveryWatchSummary, discovery_item_from_continue_watching,
    discovery_media_stable_id, release_year_from_date,
};
pub use filters::{
    FilterIndicesRequest, IndicesResponse, LibraryFilters,
    RATING_DECIMAL_SCALE, RATING_SCALE_FACTOR, RatingValue, ScalarRange,
    rating_value_from_f32, rating_value_to_f32,
};
pub use intelligence::*;
pub use library::{
    BatchMediaRequest, BatchMediaResponse, CreateLibraryRequest,
    FetchMediaRequest, LibraryMediaCache, LibraryMediaResponse,
    ManualMatchRequest, MovieReferenceBatchBlob,
    MovieReferenceBatchBundleResponse, MovieReferenceBatchResponse,
    ResetLibraryRequest, ResetLibraryResult, SeriesBundleBlob,
    SeriesBundleBundleResponse, SeriesBundleResponse, UpdateLibraryRequest,
};
pub use media::{
    ImageData, ImageManifestItem, ImageManifestRequest, ImageManifestResponse,
    ImageManifestResult, ImageManifestStatus,
};
pub use media_repo_sync::{
    MovieBatchFetchRequest, MovieBatchSyncRequest, MovieBatchSyncResponse,
    MovieBatchVersionManifestEntry, SeriesBundleFetchRequest,
    SeriesBundleSyncRequest, SeriesBundleSyncResponse,
    SeriesBundleVersionManifestEntry,
};
pub use responses::{
    ApiErrorBody, ApiErrorDetail, ApiResponse, MediaStats, MetadataRequest,
};
pub use scan::{
    ActiveScansResponse, LatestProgressResponse, MediaProblem,
    MediaProblemKind, MediaProblemsResponse, ScanActiveRunsResponse,
    ScanCommandAcceptedResponse, ScanCommandRequest, ScanLifecycleStatus,
    ScanRecoveryCapabilities, ScanRunLookupResponse, ScanRunMode,
    ScanRunStatusDto, ScanSnapshotDto, ScanStartCommandLookupResponse,
    ScanStartCommandStatus, ScanStartDisposition, StartScanRequest,
};
pub use search::*;
pub use system_collections::*;
pub use users_admin::{AdminUserInfo, CreateUserRequest, UpdateUserRequest};

/// Curated exports relied on by the UI/player crates.
pub mod player {
    pub use super::admin::{
        MediaRootBreadcrumb, MediaRootBrowseRequest, MediaRootBrowseResponse,
        MediaRootEntry, MediaRootEntryKind,
    };
    pub use super::channels::*;
    pub use super::collections::*;
    pub use super::demo::{DemoLibraryStatus, DemoResetRequest, DemoStatus};
    pub use super::discovery::{
        DISCOVERY_SECTION_AUDIENCE_RATING_PICKS,
        DISCOVERY_SECTION_CONTINUE_SERIES, DISCOVERY_SECTION_RECENTLY_ADDED,
        DISCOVERY_SECTION_RECENTLY_RELEASED, DISCOVERY_SECTION_RESUME,
        DISCOVERY_SECTION_UNWATCHED_SERIES, DiscoveryItem, DiscoveryLayoutHint,
        DiscoveryMediaType, DiscoveryPlaybackAction, DiscoveryPlaybackHint,
        DiscoveryRatingSummary, DiscoveryResponse, DiscoverySection,
        DiscoveryWatchState, DiscoveryWatchSummary,
        discovery_item_from_continue_watching, discovery_media_stable_id,
        release_year_from_date,
    };
    pub use super::intelligence::*;
    pub use super::library::{
        BatchMediaRequest, BatchMediaResponse, CreateLibraryRequest,
        FetchMediaRequest, LibraryMediaCache, LibraryMediaResponse,
        ManualMatchRequest, MovieReferenceBatchBlob,
        MovieReferenceBatchBundleResponse, MovieReferenceBatchResponse,
        ResetLibraryRequest, ResetLibraryResult, SeriesBundleBlob,
        SeriesBundleBundleResponse, SeriesBundleResponse, UpdateLibraryRequest,
    };
    pub use super::media::{
        ImageData, ImageManifestItem, ImageManifestRequest,
        ImageManifestResponse, ImageManifestResult, ImageManifestStatus,
    };
    pub use super::media_repo_sync::{
        MovieBatchFetchRequest, MovieBatchSyncRequest, MovieBatchSyncResponse,
        MovieBatchVersionManifestEntry, SeriesBundleFetchRequest,
        SeriesBundleSyncRequest, SeriesBundleSyncResponse,
        SeriesBundleVersionManifestEntry,
    };
    pub use super::responses::ApiResponse;
    pub use super::scan::{
        ActiveScansResponse, LatestProgressResponse, MediaProblem,
        MediaProblemKind, MediaProblemsResponse, ScanActiveRunsResponse,
        ScanCommandAcceptedResponse, ScanCommandRequest, ScanLifecycleStatus,
        ScanRecoveryCapabilities, ScanRunLookupResponse, ScanRunMode,
        ScanRunStatusDto, ScanSnapshotDto, ScanStartCommandLookupResponse,
        ScanStartCommandStatus, ScanStartDisposition, StartScanRequest,
        events::*,
    };
    pub use super::search::*;
    pub use super::setup::{
        ConfirmClaimRequest, ConfirmClaimResponse, StartClaimRequest,
        StartClaimResponse,
    };
    pub use super::system_collections::*;
    pub use super::users_admin::{
        AdminUserInfo, CreateUserRequest, UpdateUserRequest,
    };
    pub use super::{
        FilterIndicesRequest, IndicesResponse, MetadataRequest, RatingValue,
        ScalarRange, rating_value_from_f32, rating_value_to_f32,
    };
}

pub mod lab;

pub mod content_access;

pub mod live_collections;
pub mod semantic_discovery;

pub mod companion;
pub mod history;
pub mod home;
pub mod home_rows;
pub mod native_capabilities;

pub mod tv_authorization;

pub mod collection_authoring;

pub mod media_references;

pub mod artwork;

pub mod device_enrollment;
