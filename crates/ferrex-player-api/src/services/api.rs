//! API service trait and implementations
//!
//! Provides abstraction over HTTP API operations,
//! replacing direct ApiClient access per RUS-136.

#[cfg(feature = "demo")]
use crate::api_types::{DemoResetRequest, DemoStatus};
use async_trait::async_trait;
use ferrex_client_core::feature::FeatureRequest;
use ferrex_core::api::types::channels::*;
use ferrex_core::api::types::connections::{
    ConnectionRequest, ConnectionResponse, InterestUpdate,
};
use ferrex_core::{
    api::types::{
        admin::{ResetDatabaseRequest, ResetDatabaseResult},
        collections::*,
        setup::{ConfirmClaimResponse, StartClaimResponse},
    },
    player_prelude::{
        ActiveScansResponse, AuthToken, AuthenticatedDevice,
        CreateLibraryRequest, FilterIndicesRequest, ImageManifestRequest,
        ImageManifestResponse, LatestProgressResponse, Library, LibraryId,
        Media, MediaQuery, MediaRootBrowseResponse, MediaWithStatus,
        MovieBatchFetchRequest, MovieBatchId, MovieBatchSyncRequest,
        MovieBatchSyncResponse, NextEpisode, ResetLibraryRequest,
        ResetLibraryResult, ScanCommandAcceptedResponse, ScanCommandRequest,
        ScanConfig, ScanMetrics, SeasonWatchStatus, SeriesBundleFetchRequest,
        SeriesBundleSyncRequest, SeriesBundleSyncResponse, SeriesID,
        SeriesWatchStatus, StartScanRequest, UpdateLibraryRequest,
        UpdateProgressRequest, User, UserPermissions, UserWatchState,
    },
};
use ferrex_model::MediaID;
use ferrex_model::image::ImageQuery;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use rkyv::util::AlignedVec;
use std::fmt::Debug;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum ImageFetchResult {
    Ready(Vec<u8>),
    Pending { retry_after: Option<Duration> },
}

/// Playback authorization and account/library defaults from the same response.
#[derive(Clone, serde::Deserialize)]
pub struct PlaybackTicket {
    pub access_token: String,
    pub expires_in: i64,
    #[serde(default)]
    pub playback_defaults:
        Option<ferrex_core::api::types::playback_defaults::PlaybackDefaults>,
}

impl std::fmt::Debug for PlaybackTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaybackTicket")
            .field("access_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("playback_defaults", &self.playback_defaults)
            .finish()
    }
}

/// What the server said about a film.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct FilmReply {
    pub status: u16,
    pub retry_after: Option<String>,
    /// The server's own word for why a part of a stream is missing.
    pub media_error: Option<String>,
    pub body: Vec<u8>,
}

// The body names what somebody watches.
impl Debug for FilmReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilmReply")
            .field("status", &self.status)
            .field("retry_after", &self.retry_after)
            .field("media_error", &self.media_error)
            .finish_non_exhaustive()
    }
}

/// Generic API service trait for server communication
#[async_trait]
pub trait ApiService: Send + Sync + Debug {
    /// Send a request of [`ferrex_client_core::playback`]. `None` when no
    /// answer came in time.
    async fn send_film_request(
        &self,
        _request: FeatureRequest,
    ) -> Option<FilmReply> {
        None
    }

    /// Send what the server console asks for. `None` when no answer came
    /// before the caller lost patience.
    async fn send_console_request(
        &self,
        _request: FeatureRequest,
        _patience: Duration,
    ) -> Option<FilmReply> {
        None
    }

    /// Fetch something that the server makes into a file on this device.
    async fn download(
        &self,
        _path: &str,
        _to: std::path::PathBuf,
    ) -> RepositoryResult<()> {
        Err(RepositoryError::QueryFailed(
            "This connection cannot save files".into(),
        ))
    }

    /// Send a file of this device to the server, and return what it says.
    async fn upload(
        &self,
        _path: &str,
        _from: std::path::PathBuf,
    ) -> RepositoryResult<FilmReply> {
        Err(RepositoryError::QueryFailed(
            "This connection cannot send files".into(),
        ))
    }

    /// Whether a film's own address still works, asked with the headers that
    /// the player sends. `None` when no answer came in time.
    async fn look_at_film(
        &self,
        _url: reqwest::Url,
        _headers: Vec<(String, String)>,
    ) -> Option<FilmReply> {
        None
    }

    /// How fast a film comes from its own address, which is read for no more
    /// than `most` bytes and `within` this time: how many bytes came in how
    /// many milliseconds. None if it fails.
    async fn measure_film(
        &self,
        _url: reqwest::Url,
        _headers: Vec<(String, String)>,
        _most: u64,
        _within: std::time::Duration,
    ) -> Option<(u64, u64)> {
        None
    }

    fn collection_authoring_session(
        &self,
        _account_id: Uuid,
        _server_id: Uuid,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::collection_authoring::CollectionAuthoringSession,
                        crate::collection_authoring::AuthoringError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(
            crate::history::HistoryError::local(
                crate::history::HistoryFailure::Unsupported,
            ),
        )))
    }

    /// Must capture login synchronously, before the returned future is queued.
    fn history_session(
        &self,
        _account_id: Uuid,
        _server_id: Uuid,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::history::HistorySession,
                        crate::history::HistoryError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(
            crate::history::HistoryError::local(
                crate::history::HistoryFailure::Unsupported,
            ),
        )))
    }

    /// Only the real shared authenticated adapter permits the opt-in capture driver.
    fn supports_private_discovery_capture(&self) -> bool {
        false
    }

    async fn get_rkyv(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> RepositoryResult<AlignedVec>;

    /// Make a GET request that returns raw bytes (for images and binary content)
    async fn get_bytes(
        &self,
        path: &str,
        query: Option<(&str, &str)>,
    ) -> RepositoryResult<Vec<u8>>;

    /// Make a GET request that returns raw bytes with typed ImageSize
    async fn get_image(
        &self,
        path: &str,
        size: ImageQuery,
    ) -> RepositoryResult<ImageFetchResult>;

    /// Batch image readiness lookup (v2, rkyv request/response).
    async fn post_image_manifest(
        &self,
        request: ImageManifestRequest,
    ) -> RepositoryResult<ImageManifestResponse>;

    // === Common API operations ===

    /// Identity used to retain a previously verified cache during a transport
    /// outage. Unknown identities never authorize offline restoration.
    async fn content_cache_identity(&self) -> Option<(Uuid, String)> {
        None
    }

    /// The connection lifecycle's probe (D6): the unauthenticated
    /// setup-status read, classified for the lifecycle.
    async fn probe_server(
        &self,
    ) -> Result<
        crate::SetupStatus,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        self.check_setup_status().await.map_err(|_| {
            ferrex_presentation::connection_lifecycle::ConnectionFailure::Network
        })
    }

    /// The connection lifecycle's `VerifyAccess` (D6): the snapshot read with
    /// the lease headers and the lifecycle's nonce, decoded and not judged.
    async fn verify_content_access(
        &self,
        _nonce: String,
    ) -> Result<
        crate::content_access::VerifyReply,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Invalid)
    }

    /// Publish the lifecycle's verified receipt, or withdraw it (D6).
    fn publish_content_access(
        &self,
        _receipt: Option<crate::content_access::ContentAccessReceipt>,
    ) {
    }

    /// Stamp later connection signals with the lifecycle's epoch.
    fn set_connection_epoch(&self, _epoch: u64) {}

    /// Whether a token was published after `revision` (a reported 401's),
    /// once a refresh the 401 hook is running finishes (D6, C2).
    async fn token_replaced_since(&self, _revision: u64) -> bool {
        false
    }

    /// The 401s and unanswered requests outside the lifecycle (D6).
    fn connection_signals(
        &self,
    ) -> Option<
        tokio::sync::broadcast::Receiver<crate::api_client::ConnectionSignal>,
    > {
        None
    }

    /// The connection lifecycle's current verified receipt (D6). Nothing is
    /// requested. Unsupported adapters deliberately disable cached catalog
    /// restoration.
    async fn fetch_content_access_snapshot(
        &self,
    ) -> RepositoryResult<crate::content_access::ContentAccessReceipt> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Content access verification is unavailable".into(),
            ),
        )
    }

    /// Capture the requesting session now. Only a separate, explicit
    /// change may alter a followed interest. Refreshing is read-only.
    fn media_connections(
        &self,
        _request: ConnectionRequest,
        _change: Option<InterestUpdate>,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<ConnectionResponse>,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(async {
            Err(ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Connections unavailable".into(),
            ))
        })
    }

    /// Capture login synchronously, before a metadata read is queued.
    fn hydrate_media_references(
        &self,
        _request: crate::media_references::ReferenceHydrationRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::media_references::ReferenceHydrationResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(RepositoryError::QueryFailed(
            "Metadata hydration is unavailable on this server".into(),
        ))))
    }

    /// Fetch all libraries from the server
    fn card_capabilities(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::media_cards::CardCapabilities,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(RepositoryError::QueryFailed(
            "Card capabilities are unavailable".into(),
        ))))
    }
    fn resolve_media_cards(
        &self,
        _request: crate::media_cards::CardSummaryRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::media_cards::CardReadResult>
                + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(
            crate::media_cards::CardReadError::Unavailable,
        )))
    }
    /// Capture the active login before queuing this read-only personalized Home request.
    fn read_home_layout(
        &self,
        _request: crate::home_layout::HomeLayoutReadRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::home_layout::HomeLayoutReadResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(RepositoryError::QueryFailed(
            "Personalized Home reads are unsupported by this API service"
                .into(),
        ))))
    }

    /// Prepare synchronously from a complete captured source-aware Home read.
    fn prepare_home_layout_v2(
        &self,
        _current: &crate::home_layout::HomeLayoutReadResponse,
        _request: ferrex_core::api::types::home::HomeLayoutRequestV2,
    ) -> crate::home_layout::HomeLayoutWriteResult<
        crate::home_layout::PreparedHomeLayoutV2,
    > {
        Err(crate::channels::PersonalChannelError::unsupported())
    }

    /// Explicitly rebind the original bytes after same-account session restoration.
    fn restore_home_layout_v2(
        &self,
        _current_identity: &crate::home_layout::HomeLayoutReadResponse,
        _original: &crate::home_layout::StoredHomeLayoutV2,
    ) -> crate::home_layout::HomeLayoutWriteResult<
        crate::home_layout::PreparedHomeLayoutV2,
    > {
        Err(crate::channels::PersonalChannelError::unsupported())
    }

    /// Submit the captured original once. Uncertainty remains caller-owned.
    fn submit_home_layout_v2(
        &self,
        _prepared: crate::home_layout::PreparedHomeLayoutV2,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = crate::home_layout::HomeLayoutWriteResult<
                        crate::home_layout::HomeLayoutWriteResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(
            crate::channels::PersonalChannelError::unsupported(),
        )))
    }

    fn read_home_rows(
        &self,
        _request: crate::home_rows::HomeRowsRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::home_rows::HomeRowsResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        Box::pin(std::future::ready(Err(RepositoryError::QueryFailed(
            "Home rows are unavailable".into(),
        ))))
    }

    /// Fetch all libraries from the server
    async fn fetch_libraries(&self) -> RepositoryResult<Vec<Library>>;

    /// Fetch media for a specific library
    async fn fetch_library_media(
        &self,
        library_id: Uuid,
    ) -> RepositoryResult<Vec<Media>>;

    /// Fetch a finalized movie reference batch by (library_id, batch_id).
    ///
    /// Returns raw rkyv bytes so the player can keep this batch zero-copy.
    async fn fetch_movie_reference_batch(
        &self,
        library_id: LibraryId,
        batch_id: MovieBatchId,
    ) -> RepositoryResult<AlignedVec>;

    /// Fetch all finalized movie reference batches for a library as a single bundle.
    ///
    /// Returns raw rkyv bytes so the player can keep per-batch payloads zero-copy.
    async fn fetch_movie_reference_batch_bundle(
        &self,
        library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec>;

    /// Compare cached movie batch versions against the server and get a list of updates.
    async fn sync_movie_reference_batches(
        &self,
        library_id: LibraryId,
        request: MovieBatchSyncRequest,
    ) -> RepositoryResult<MovieBatchSyncResponse>;

    /// Fetch a subset of movie batches for a library as a single rkyv bundle.
    async fn fetch_movie_reference_batches(
        &self,
        library_id: LibraryId,
        request: MovieBatchFetchRequest,
    ) -> RepositoryResult<AlignedVec>;

    /// Fetch a single series bundle by (library_id, series_id).
    ///
    /// Returns raw rkyv bytes so the player can keep this series archive zero-copy.
    async fn fetch_series_bundle(
        &self,
        library_id: LibraryId,
        series_id: SeriesID,
    ) -> RepositoryResult<AlignedVec>;

    /// Fetch all series bundles for a library as a single bundle.
    ///
    /// Returns raw rkyv bytes so the player can keep per-series payloads isolated.
    async fn fetch_series_bundle_bundle(
        &self,
        library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec>;

    /// Compare cached series bundle versions against the server and get a list of updates.
    async fn sync_series_bundles(
        &self,
        library_id: LibraryId,
        request: SeriesBundleSyncRequest,
    ) -> RepositoryResult<SeriesBundleSyncResponse>;

    /// Fetch a subset of series bundles for a library as a single rkyv bundle.
    async fn fetch_series_bundles(
        &self,
        library_id: LibraryId,
        request: SeriesBundleFetchRequest,
    ) -> RepositoryResult<AlignedVec>;

    // === Library management ===
    /// Create a library on the server
    async fn create_library(
        &self,
        request: CreateLibraryRequest,
    ) -> RepositoryResult<LibraryId>;
    /// Update a library on the server
    async fn update_library(
        &self,
        id: LibraryId,
        request: UpdateLibraryRequest,
    ) -> RepositoryResult<()>;
    /// Delete a library on the server
    async fn delete_library(&self, id: LibraryId) -> RepositoryResult<()>;
    /// Atomically clear a library while preserving its configuration and ID.
    async fn reset_library(
        &self,
        id: LibraryId,
        request: ResetLibraryRequest,
    ) -> RepositoryResult<ResetLibraryResult>;

    /// Perform an authenticated administrative database reset.
    async fn reset_database(
        &self,
        request: ResetDatabaseRequest,
    ) -> RepositoryResult<ResetDatabaseResult>;

    /// Start a library scan
    async fn start_library_scan(
        &self,
        library_id: LibraryId,
        request: StartScanRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse>;

    /// Pause an active library scan
    async fn pause_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse>;

    /// Resume a paused library scan
    async fn resume_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse>;

    /// Cancel an active library scan
    async fn cancel_library_scan(
        &self,
        library_id: LibraryId,
        request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse>;

    /// Fetch all active scans across libraries
    async fn fetch_active_scans(&self)
    -> RepositoryResult<ActiveScansResponse>;

    /// Fetch the latest progress frame for a scan
    async fn fetch_latest_scan_progress(
        &self,
        scan_id: uuid::Uuid,
    ) -> RepositoryResult<LatestProgressResponse>;

    /// Fetch scanner metrics (queue depths, active scan counts)
    async fn fetch_scan_metrics(&self) -> RepositoryResult<ScanMetrics>;

    /// Fetch orchestrator configuration currently in effect
    async fn fetch_scan_config(&self) -> RepositoryResult<ScanConfig>;

    /// Browse the server's media root (relative paths) to help admins pick folders.
    async fn browse_media_root(
        &self,
        path: Option<&str>,
    ) -> RepositoryResult<MediaRootBrowseResponse>;

    /// Check server health
    async fn health_check(&self) -> RepositoryResult<bool>;

    #[cfg(feature = "demo")]
    async fn fetch_demo_status(&self) -> RepositoryResult<DemoStatus>;

    #[cfg(feature = "demo")]
    async fn reset_demo(
        &self,
        request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus>;

    #[cfg(feature = "demo")]
    async fn resize_demo(
        &self,
        request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus>;

    // === Additional API operations ===

    /// Get watch status for all media
    async fn get_watch_state(&self) -> RepositoryResult<UserWatchState>;

    /// Update progress for a media item
    async fn update_progress(
        &self,
        request: &UpdateProgressRequest,
    ) -> RepositoryResult<()>;

    /// Clear a media item's saved progress.
    async fn clear_progress(&self, media_id: Uuid) -> RepositoryResult<()>;

    /// Mark every episode of a TMDB series watched or unwatched.
    async fn mark_series_watched(
        &self,
        tmdb_series_id: u64,
        watched: bool,
    ) -> RepositoryResult<()>;

    /// Get series watch state
    async fn get_series_watch_state(
        &self,
        tmdb_series_id: u64,
    ) -> RepositoryResult<SeriesWatchStatus>;

    /// Get season watch state
    async fn get_season_watch_state(
        &self,
        tmdb_series_id: u64,
        season_number: u16,
    ) -> RepositoryResult<SeasonWatchStatus>;

    /// Get next episode for a series
    async fn get_series_next_episode(
        &self,
        tmdb_series_id: u64,
    ) -> RepositoryResult<Option<NextEpisode>>;

    /// List authenticated devices for current user
    async fn list_user_devices(
        &self,
    ) -> RepositoryResult<Vec<AuthenticatedDevice>>;

    /// Revoke a device
    async fn revoke_device(&self, device_id: Uuid) -> RepositoryResult<()>;

    /// Explicit semantic discovery. Ordinary search never calls this method.
    async fn refine_discovery(
        &self,
        _request: ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Reviewed discovery operations are unavailable on this server"
                    .into(),
            ),
        )
    }

    async fn read_discovery_operation(
        &self,
        _request_id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryOperation,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Reviewed discovery operations are unavailable on this server"
                    .into(),
            ),
        )
    }

    /// Bounded owner-scoped audit replay; never starts or retries inference.
    async fn read_discovery_events(
        &self,
        _run_id: Uuid,
        _after_sequence: Option<i32>,
        _limit: u16,
    ) -> RepositoryResult<crate::discovery_events::DiscoveryEventReplay> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery event replay is unavailable".into(),
            ),
        )
    }

    async fn create_live_collection_from_proposal(
        &self,
        _request: ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Reviewed discovery operations are unavailable on this server"
                    .into(),
            ),
        )
    }

    async fn read_live_collection_creation(
        &self,
        _request_id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Reviewed discovery operations are unavailable on this server"
                    .into(),
            ),
        )
    }

    async fn compare_discovery(
        &self,
        _request: ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery comparison is unavailable on this server".into(),
            ),
        )
    }

    async fn discovery_profiles(&self) -> RepositoryResult<Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>>{
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery comparison is unavailable on this server".into(),
            ),
        )
    }

    #[cfg(feature = "discovery-diagnostics")]
    async fn discovery_evaluated_evidence(&self, _proposal_id: Uuid, _query: ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportRequest) -> RepositoryResult<ferrex_core::api::types::semantic_discovery::DiscoveryEvidenceExportPage>{
        Err(RepositoryError::QueryFailed(
            "Diagnostic evidence export unavailable".into(),
        ))
    }

    async fn discovery_considered_page(
        &self,
        _proposal_id: Uuid,
        _page_size: usize,
        _cursor: Option<String>,
        _sort:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        Err(RepositoryError::QueryFailed(
            "Considered snapshot browsing is unavailable".into(),
        ))
    }
    async fn discovery_considered_identities(
        &self,
        _proposal_id: Uuid,
        _media_ids: Vec<MediaID>,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        Err(RepositoryError::QueryFailed(
            "Evaluated identity hydration is unavailable".into(),
        ))
    }
    async fn discovery_pipeline_capabilities(&self) -> RepositoryResult<ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities>{
        Ok(ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities{version:1,enabled:false,plan_edit_v1:false,profiles:Vec::new(),classifier_available:false,max_evaluated_candidates:100_000,max_requested_count:10_000})
    }

    async fn start_discovery(
        &self,
        _request: ferrex_core::api::types::semantic_discovery::DiscoveryRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery is unavailable on this server".into(),
            ),
        )
    }
    async fn read_discovery(
        &self,
        _id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery is unavailable on this server".into(),
            ),
        )
    }
    async fn cancel_discovery(&self, _id: Uuid) -> RepositoryResult<()> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Discovery is unavailable on this server".into(),
            ),
        )
    }

    async fn global_search(
        &self,
        _request: ferrex_core::api::types::search::GlobalSearchRequest,
    ) -> RepositoryResult<ferrex_core::api::types::search::GlobalSearchResponse>
    {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Global search is unavailable on this server".into(),
            ),
        )
    }

    /// Query media with complex filters
    async fn query_media(
        &self,
        query: MediaQuery,
    ) -> RepositoryResult<Vec<MediaWithStatus>>;

    /// Capture synchronously before queueing any personal-channel effect.
    /// The handle fences every later read and immutable write to this login.
    fn personal_channel_api(
        &self,
    ) -> crate::channels::PersonalResult<crate::channels::PersonalChannelApi>
    {
        Err(crate::channels::PersonalChannelError::unsupported())
    }

    async fn channel_capabilities(
        &self,
    ) -> RepositoryResult<ChannelCapabilities> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }
    async fn list_channels(&self) -> RepositoryResult<Vec<ChannelDefinition>> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }
    async fn preview_channel(
        &self,
        _request: ChannelPreviewRequest,
    ) -> RepositoryResult<ChannelPreview> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }
    async fn save_channel(
        &self,
        _request: SaveChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        Err(crate::channels::ChannelWriteError::Unavailable)
    }
    async fn update_channel(
        &self,
        _id: Uuid,
        _request: UpdateChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        Err(crate::channels::ChannelWriteError::Unavailable)
    }
    async fn archive_channel(
        &self,
        _id: Uuid,
        _request: ArchiveChannelRequest,
    ) -> RepositoryResult<ChannelDefinition> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }
    async fn channel_mode(&self) -> RepositoryResult<ChannelModeResponse> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }
    async fn channel_command(
        &self,
        _request: ChannelCommandRequest,
    ) -> RepositoryResult<ChannelCommandResponse> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ),
        )
    }

    // === Collection operations ===

    /// List player collections with filtering and pagination.
    async fn list_collections(
        &self,
        request: ListCollectionsRequest,
    ) -> RepositoryResult<ListCollectionsResponse>;

    /// Fetch collection detail and optional rule/item/shelf expansions.
    async fn get_collection_detail(
        &self,
        collection_id: CollectionId,
        request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse>;

    /// List materialized collection members with pagination.
    async fn list_collection_items(
        &self,
        collection_id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse>;

    /// Create a collection definition.
    async fn list_collection_items_for_edit(
        &self,
        _collection_id: CollectionId,
        _request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse> {
        Err(ferrex_player_foundation::repository::RepositoryError::QueryFailed(
            "Complete collection membership reads are not supported by this service".into(),
        ))
    }

    async fn get_collection_detail_for_edit(
        &self,
        _collection_id: CollectionId,
        _request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse> {
        Err(ferrex_player_foundation::repository::RepositoryError::QueryFailed(
            "Collection edit metadata reads are not supported by this service".into(),
        ))
    }

    async fn create_manual_collection_once(
        &self,
        _request: CreateManualCollectionOnceRequest,
    ) -> RepositoryResult<CreateManualCollectionOnceResponse> {
        Err(ferrex_player_foundation::repository::RepositoryError::CreateFailed(
            "Idempotent manual collection creation is not supported by this service".into(),
        ))
    }

    async fn create_collection(
        &self,
        request: CreateCollectionRequest,
    ) -> RepositoryResult<CreateCollectionResponse>;

    /// Update a collection definition.
    async fn update_collection(
        &self,
        collection_id: CollectionId,
        request: UpdateCollectionRequest,
    ) -> RepositoryResult<UpdateCollectionResponse>;

    /// Archive or unarchive a collection.
    async fn archive_collection(
        &self,
        collection_id: CollectionId,
        request: ArchiveCollectionRequest,
    ) -> RepositoryResult<ArchiveCollectionResponse>;

    /// Delete a collection definition.
    async fn delete_collection(
        &self,
        collection_id: CollectionId,
        request: DeleteCollectionRequest,
    ) -> RepositoryResult<DeleteCollectionResponse>;

    /// Add items to a manual collection.
    async fn manual_add_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualAddCollectionItemsRequest,
    ) -> RepositoryResult<ManualAddCollectionItemsResponse>;

    /// Remove items from a manual collection.
    async fn manual_remove_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualRemoveCollectionItemsRequest,
    ) -> RepositoryResult<ManualRemoveCollectionItemsResponse>;

    /// Reorder items in a manual collection.
    async fn manual_reorder_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualReorderCollectionItemsRequest,
    ) -> RepositoryResult<ManualReorderCollectionItemsResponse>;

    /// Validate a dynamic collection rule.
    async fn validate_collection_rule(
        &self,
        request: ValidateCollectionRuleRequest,
    ) -> RepositoryResult<ValidateCollectionRuleResponse>;

    /// Preview dynamic collection rule results.
    async fn preview_collection_rule(
        &self,
        request: PreviewCollectionRuleRequest,
    ) -> RepositoryResult<PreviewCollectionRuleResponse>;

    /// Refresh a collection's dynamic rule materialization.
    async fn refresh_collection_rule(
        &self,
        collection_id: CollectionId,
        request: RefreshCollectionRuleRequest,
    ) -> RepositoryResult<RefreshCollectionRuleResponse>;

    /// List shelf placements.
    async fn list_shelf_placements(
        &self,
        request: ListShelfPlacementsRequest,
    ) -> RepositoryResult<ListShelfPlacementsResponse>;

    /// Pin or unpin a collection on a shelf.
    async fn pin_shelf_placement(
        &self,
        request: PinShelfPlacementRequest,
    ) -> RepositoryResult<PinShelfPlacementResponse>;

    /// Reorder shelf placements.
    async fn reorder_shelf_placements(
        &self,
        request: ReorderShelfPlacementsRequest,
    ) -> RepositoryResult<ReorderShelfPlacementsResponse>;

    /// List TMDB collections available for import.
    async fn list_tmdb_collections(
        &self,
        request: TmdbListCollectionsRequest,
    ) -> RepositoryResult<TmdbListCollectionsResponse>;

    /// Import a TMDB collection/list or refresh an existing imported collection.
    async fn import_tmdb_collection(
        &self,
        request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse>;

    /// Refresh an existing TMDB-backed collection using the import contract.
    async fn refresh_tmdb_collection(
        &self,
        request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse>;

    /// Capture the login synchronously before a combined Browse read is queued.
    fn browse_page(
        &self,
        request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest,
        _first_cards: usize,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        crate::catalog_indices::BrowsePage,
                        crate::catalog_indices::IndexReadError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        let read = self.catalog_index(request);
        Box::pin(async move { read.await.map(Into::into) })
    }

    fn catalog_index(&self, request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse, crate::catalog_indices::IndexReadError>> + Send + 'static>>{
        let read = self.all_library_indices(request);
        Box::pin(async move {
            read.await.map_err(|e| {
                crate::catalog_indices::IndexReadError::from(e.to_string())
            })
        })
    }
    fn all_library_indices(&self, _request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest)
    -> std::pin::Pin<Box<dyn std::future::Future<Output=RepositoryResult<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse>> + Send + 'static>>{
        Box::pin(std::future::ready(Err(RepositoryError::QueryFailed(
            "This server does not support All libraries indexes".into(),
        ))))
    }

    /// Fetch filtered index positions for a library based on the provided filter spec
    async fn fetch_filtered_indices(
        &self,
        library_id: Uuid,
        spec: &FilterIndicesRequest,
    ) -> RepositoryResult<Vec<u32>>;

    /// Check if setup is required
    async fn check_setup_status(&self) -> RepositoryResult<crate::SetupStatus>;

    /// Creates the first account. Nobody is signed in afterwards.
    async fn create_initial_admin(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        setup_token: Option<String>,
        claim_token: Option<String>,
    ) -> RepositoryResult<()>;

    /// Fetch the currently authenticated user profile
    async fn fetch_current_user(&self) -> RepositoryResult<User>;

    /// Fetch the current user's permissions
    async fn fetch_my_permissions(&self) -> RepositoryResult<UserPermissions>;

    /// Start the secure setup claim workflow and retrieve a claim code.
    async fn start_setup_claim(
        &self,
        device_name: Option<String>,
    ) -> RepositoryResult<StartClaimResponse>;

    /// Confirm an existing setup claim and receive the setup token.
    async fn confirm_setup_claim(
        &self,
        claim_code: String,
    ) -> RepositoryResult<ConfirmClaimResponse>;

    /// Build a full URL from a path
    fn build_url(&self, path: &str) -> String;

    /// Get the base URL
    fn base_url(&self) -> &str;

    /// Durable server identity; distinct from a process-owned connection route.
    fn scope_key(&self) -> &str {
        self.base_url()
    }

    /// Set the authentication token
    async fn set_token(&self, token: Option<AuthToken>);

    /// Get the current authentication token
    async fn get_token(&self) -> Option<AuthToken>;

    /// Fetch a short-lived playback ticket (scoped token) for a media item
    async fn fetch_playback_ticket(
        &self,
        media_id: &str,
    ) -> RepositoryResult<PlaybackTicket>;
}

// Domain-specific scan API DTOs are defined in ferrex_core::api::scan
