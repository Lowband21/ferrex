use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use ferrex_client_core::feature::FeatureRequest;
use ferrex_core::api::types::admin::{
    ResetDatabaseRequest, ResetDatabaseResult,
};
use ferrex_core::api::types::channels::*;
use ferrex_core::api::types::collections::*;
use ferrex_core::domain::users::auth::{
    device::AuthDeviceStatus, domain::value_objects::SessionScope,
};
use ferrex_core::player_prelude::{
    ActiveScansResponse, AuthToken, AuthenticatedDevice, ConfirmClaimResponse,
    CreateLibraryRequest, FilterIndicesRequest, ImageManifestRequest,
    ImageManifestResponse, LatestProgressResponse, Library, LibraryId,
    LibraryType, Media, MediaQuery, MediaRootBrowseResponse, MediaWithStatus,
    MovieBatchFetchRequest, MovieBatchId, MovieBatchSyncRequest,
    MovieBatchSyncResponse, Platform, ResetLibraryRequest, ResetLibraryResult,
    Role, ScanCommandAcceptedResponse, ScanCommandRequest, ScanConfig,
    ScanLifecycleStatus, ScanMetrics, ScanRunMode, ScanStartDisposition,
    SeriesBundleFetchRequest, SeriesBundleSyncRequest,
    SeriesBundleSyncResponse, SeriesID, StartClaimResponse, StartScanRequest,
    UpdateLibraryRequest, UpdateProgressRequest, User, UserPermissions,
    UserPreferences, UserWatchState,
};
use ferrex_model::image::ImageQuery;
use ferrex_model::{MediaID, MovieID, MovieReferenceBatchSize};
use rkyv::util::AlignedVec;
use uuid::Uuid;

#[cfg(feature = "demo")]
use crate::api_types::{DemoResetRequest, DemoStatus};
use crate::services::api::{ApiService, FilmReply, ImageFetchResult};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};

#[path = "channels.rs"]
mod channels;
pub use channels::ChannelFixtureEffect;
#[path = "home_rows.rs"]
mod home_rows;
pub use home_rows::{HomeRowFixture, HomeRowsFixture};
#[path = "channel_acceptance.rs"]
mod channel_acceptance;
pub use channel_acceptance::{
    ChannelAcceptanceConfig, ChannelAcceptanceSnapshot,
    ChannelAcceptanceWriteRequest,
};

#[derive(Debug, Clone)]
pub struct TestApiService {
    inner: Arc<RwLock<InnerApiState>>,
    base_url: Arc<str>,
}

#[derive(Debug, Clone)]
struct InnerApiState {
    /// Series watch writes, in order: (TMDB series id, watched).
    series_marks: Vec<(u64, bool)>,
    content_access:
        Option<ferrex_core::domain::content_access::ContentAccessSnapshot>,
    content_access_legacy: bool,
    channel_fixture: Option<channels::ChannelFixture>,
    channel_acceptance: Option<channel_acceptance::ChannelAcceptanceFixture>,
    home_rows_fixture: Option<HomeRowsFixture>,
    media_reference_fixture: Option<Vec<Media>>,
    libraries: Vec<Library>,
    library_media: HashMap<Uuid, Vec<Media>>,
    media_query_fixture: Vec<(String, MediaID)>,
    media_query_requests: Vec<MediaQuery>,
    collections: HashMap<CollectionId, CollectionRecord>,
    collection_order: Vec<CollectionId>,
    shelf_placements: Vec<ShelfPlacement>,
    tmdb_collections: Vec<TmdbCollectionSummary>,
    next_collection_query_error: Option<String>,
    next_collection_write_error: Option<String>,
    collection_add_attempts: usize,
    collection_creation_receipts: HashMap<(Uuid, Uuid), (String, CollectionId)>,
    collection_create_attempts: usize,
    lose_next_collection_create_response: bool,
    lose_next_collection_add_response: bool,
    lose_next_collection_remove_response: bool,
    watch_state: UserWatchState,
    setup_required: bool,
    setup_token_required: bool,
    auth_token: Option<AuthToken>,
    devices: Vec<AuthenticatedDevice>,
    last_claim: Option<StartClaimResponse>,
    current_user: Option<User>,
    current_permissions: Option<UserPermissions>,
    playback_ticket_result: Option<Result<String, String>>,
    film_requests: Vec<FeatureRequest>,
    film_replies: VecDeque<FilmReply>,
    film_looks: VecDeque<Option<FilmReply>>,
    film_speeds: VecDeque<(u64, u64)>,
    reset_database_requests: Vec<ResetDatabaseRequest>,
    discovery_start: Option<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    >,
    discovery_record:
        Option<ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord>,
    discovery_requests:
        Vec<ferrex_core::api::types::semantic_discovery::DiscoveryRequest>,
    discovery_comparison_requests: Vec<ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest>,
    discovery_profiles: Option<Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>>,
    discovery_cancellations: Vec<Uuid>,
    considered_pages: HashMap<(Uuid,Option<String>,String),ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage>,
    considered_requests: Vec<(Uuid,usize,Option<String>,ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort)>,
    pipeline_capabilities: Option<ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities>,
    reviewed_operations: HashMap<Uuid, ferrex_core::api::types::semantic_discovery::DiscoveryOperation>,
    reviewed_reads: Vec<Uuid>,
    discovery_submission_error: Option<u16>,
    discovery_read_error: Option<u16>,
    discovery_request_read_errors: HashMap<Uuid, u16>,
    discovery_capabilities_error: bool,
    refinement_requests: Vec<ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest>,
    live_create_requests: Vec<ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest>,
    live_receipts: HashMap<Uuid, (serde_json::Value, ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt)>,
    creation_request_read_errors: HashMap<Uuid, u16>,
    lose_live_create_response: bool,
    global_search_response:
        Option<ferrex_core::api::types::search::GlobalSearchResponse>,
    global_search_fixture:
        Vec<ferrex_core::api::types::search::GlobalSearchCard>,
    global_search_error: Option<String>,
    filtered_indices_requests: Vec<(Uuid, FilterIndicesRequest)>,
    filtered_indices_response: Vec<u32>,
    all_library_indices_fixture: Option<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse>,
    global_search_requests:
        Vec<ferrex_core::api::types::search::GlobalSearchRequest>,
}

#[derive(Debug, Clone)]
struct CollectionRecord {
    detail: CollectionDetail,
    items: Vec<CollectionMember>,
}

type CollectionFixtures =
    (HashMap<CollectionId, CollectionRecord>, Vec<CollectionId>);

impl Default for TestApiService {
    fn default() -> Self {
        Self::new("https://localhost:3000")
    }
}

impl TestApiService {
    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url_string = base_url.into();
        let library = sample_library("Sample Library");
        let devices = vec![sample_device(Uuid::now_v7())];
        let (collections, collection_order) = sample_collections();

        let sample_user = sample_user("demo_admin");
        let sample_permissions = sample_permissions(sample_user.id);

        Self {
            inner: Arc::new(RwLock::new(InnerApiState {
                series_marks: Vec::new(),
                content_access: None,
                content_access_legacy: false,
                channel_fixture: None,
                channel_acceptance: None,
                home_rows_fixture: None,
                media_reference_fixture: None,
                libraries: vec![library],
                library_media: HashMap::new(),
                media_query_fixture: vec![],
                media_query_requests: vec![],
                collections,
                collection_order,
                shelf_placements: Vec::new(),
                tmdb_collections: sample_tmdb_collections(),
                next_collection_query_error: None,
                next_collection_write_error: None,
                collection_add_attempts: 0,
                collection_creation_receipts: HashMap::new(),
                collection_create_attempts: 0,
                lose_next_collection_create_response: false,
                lose_next_collection_add_response: false,
                lose_next_collection_remove_response: false,
                watch_state: UserWatchState::new(),
                setup_required: true,
                setup_token_required: false,
                auth_token: None,
                devices,
                last_claim: None,
                current_user: Some(sample_user),
                current_permissions: Some(sample_permissions),
                playback_ticket_result: None,
                film_requests: Vec::new(),
                film_replies: VecDeque::new(),
                film_looks: VecDeque::new(),
                film_speeds: VecDeque::new(),
                reset_database_requests: Vec::new(),
                discovery_start: None,
                discovery_record: None,
                discovery_requests: Vec::new(),
                discovery_cancellations: Vec::new(),
                considered_pages: HashMap::new(),
                considered_requests: Vec::new(),
                pipeline_capabilities: None,
                discovery_comparison_requests: Vec::new(),
                discovery_profiles: None,
                reviewed_operations: HashMap::new(),
                reviewed_reads: vec![],
                discovery_submission_error: None,
                discovery_read_error: None,
                discovery_request_read_errors: HashMap::new(),
                discovery_capabilities_error: false,
                refinement_requests: vec![],
                live_create_requests: vec![],
                live_receipts: HashMap::new(),
                creation_request_read_errors: HashMap::new(),
                lose_live_create_response: false,
                global_search_response: None,
                global_search_fixture: Vec::new(),
                global_search_error: None,
                filtered_indices_requests: Vec::new(),
                filtered_indices_response: Vec::new(),
                all_library_indices_fixture: None,
                global_search_requests: Vec::new(),
            })),
            base_url: Arc::from(base_url_string),
        }
    }

    /// Explicit fixture authority for native subscription tests. An unseeded
    /// adapter still rejects verification, just like an unsupported real API.
    /// Explicit prebuilt server index for native fixtures. No production fallback.
    pub fn set_all_library_indices_fixture(
        &self,
        response: ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse,
    ) {
        self.inner.write().unwrap().all_library_indices_fixture =
            Some(response);
    }

    pub fn set_content_access_snapshot(
        &self,
        snapshot: Option<
            ferrex_core::domain::content_access::ContentAccessSnapshot,
        >,
    ) {
        self.inner.write().unwrap().content_access = snapshot;
    }

    /// Answer content-access verification as a server without v2 leases.
    pub fn set_content_access_legacy(&self, legacy: bool) {
        self.inner.write().unwrap().content_access_legacy = legacy;
    }

    /// Opt in to bounded, predeclared Home reads for an isolated native preset.
    pub fn set_home_rows_fixture(&self, fixture: HomeRowsFixture) {
        self.inner.write().unwrap().home_rows_fixture = Some(fixture);
    }

    /// Explicit selected-reference responses for isolated native journeys.
    pub fn set_media_reference_fixture(&self, media: Vec<Media>) {
        self.inner.write().unwrap().media_reference_fixture = Some(media);
    }

    pub fn set_discovery_response(
        &self,
        start:ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
        record: ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
    ) {
        let mut state = self.inner.write().unwrap();
        state.discovery_start = Some(start);
        state.discovery_record = Some(record);
    }
    pub fn set_discovery_considered_page(
        &self,
        proposal_id: Uuid,
        cursor: Option<String>,
        sort:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
        page:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    ) {
        self.inner.write().unwrap().considered_pages.insert(
            (proposal_id, cursor, serde_json::to_string(&sort).unwrap()),
            page,
        );
    }
    pub fn discovery_considered_requests(
        &self,
    ) -> Vec<(
        Uuid,
        usize,
        Option<String>,
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
    )> {
        self.inner.read().unwrap().considered_requests.clone()
    }
    pub fn set_discovery_pipeline_capabilities(
        &self,
        capabilities:ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities,
    ) {
        self.inner.write().unwrap().pipeline_capabilities = Some(capabilities);
    }
    pub fn set_discovery_submission_error(&self, status: Option<u16>) {
        self.inner.write().unwrap().discovery_submission_error = status;
    }
    pub fn set_discovery_read_error(&self, status: Option<u16>) {
        self.inner.write().unwrap().discovery_read_error = status;
    }
    pub fn set_discovery_request_read_error(&self, id: Uuid, status: u16) {
        self.inner
            .write()
            .unwrap()
            .discovery_request_read_errors
            .insert(id, status);
    }
    pub fn set_creation_request_read_error(
        &self,
        id: Uuid,
        status: Option<u16>,
    ) {
        let mut state = self.inner.write().unwrap();
        if let Some(status) = status {
            state.creation_request_read_errors.insert(id, status);
        } else {
            state.creation_request_read_errors.remove(&id);
        }
    }
    pub fn set_discovery_capabilities_error(&self, unavailable: bool) {
        self.inner.write().unwrap().discovery_capabilities_error = unavailable;
    }
    pub fn discovery_requests(
        &self,
    ) -> Vec<ferrex_core::api::types::semantic_discovery::DiscoveryRequest>
    {
        self.inner.read().unwrap().discovery_requests.clone()
    }
    pub fn set_discovery_profiles(
        &self,
        profiles: Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>,
    ) {
        self.inner.write().unwrap().discovery_profiles = Some(profiles);
    }
    pub fn discovery_comparison_requests(
        &self,
    ) -> Vec<
        ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest,
    > {
        self.inner
            .read()
            .unwrap()
            .discovery_comparison_requests
            .clone()
    }
    /// Scripted reviewed-operation responses for isolated native journey tests.
    pub fn set_reviewed_operation(
        &self,
        operation: ferrex_core::api::types::semantic_discovery::DiscoveryOperation,
    ) {
        let mut state = self.inner.write().unwrap();
        state.discovery_start = Some(ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse { proposal_id: operation.record.proposal_id, run_id: operation.record.run_id });
        state
            .reviewed_operations
            .insert(operation.request_id, operation);
    }
    pub fn reviewed_reads(&self) -> Vec<Uuid> {
        self.inner.read().unwrap().reviewed_reads.clone()
    }
    pub fn filtered_indices_requests(
        &self,
    ) -> Vec<(Uuid, FilterIndicesRequest)> {
        self.inner.read().unwrap().filtered_indices_requests.clone()
    }
    pub fn set_filtered_indices_response(&self, positions: Vec<u32>) {
        self.inner.write().unwrap().filtered_indices_response = positions;
    }
    pub fn refinement_requests(
        &self,
    ) -> Vec<
        ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest,
    > {
        self.inner.read().unwrap().refinement_requests.clone()
    }
    pub fn live_create_requests(&self) -> Vec<ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest>{
        self.inner.read().unwrap().live_create_requests.clone()
    }
    pub fn lose_next_live_create_response(&self) {
        self.inner.write().unwrap().lose_live_create_response = true;
    }

    pub fn discovery_cancellations(&self) -> Vec<Uuid> {
        self.inner.read().unwrap().discovery_cancellations.clone()
    }
    pub fn set_global_search_response(
        &self,
        response: ferrex_core::api::types::search::GlobalSearchResponse,
    ) {
        self.inner.write().unwrap().global_search_response = Some(response);
    }
    /// Explicit canonical cards for authored native previews. Substring title
    /// matching only; this does not emulate production ranking or fuzzy search.
    pub fn set_global_search_fixture(
        &self,
        cards: Vec<ferrex_core::api::types::search::GlobalSearchCard>,
    ) {
        self.inner.write().unwrap().global_search_fixture = cards;
    }
    pub fn fail_next_global_search(&self, error: impl Into<String>) {
        self.inner.write().unwrap().global_search_error = Some(error.into());
    }
    pub fn global_search_requests(
        &self,
    ) -> Vec<ferrex_core::api::types::search::GlobalSearchRequest> {
        self.inner.read().unwrap().global_search_requests.clone()
    }

    /// Explicit isolated title-search data. Does not emulate fuzzy or field search.
    pub fn set_media_query_fixture(&self, rows: Vec<(String, MediaID)>) {
        self.inner
            .write()
            .expect("lock poisoned")
            .media_query_fixture = rows;
    }
    pub fn media_query_requests(&self) -> Vec<MediaQuery> {
        self.inner
            .read()
            .expect("lock poisoned")
            .media_query_requests
            .clone()
    }

    pub fn set_setup_required(&self, value: bool) {
        if let Ok(mut guard) = self.inner.write() {
            guard.setup_required = value;
        }
    }

    /// Opt into read-only channel definitions and ApplyUpcoming commands over
    /// seeded paused sessions. Normal stubs continue to report unavailable.
    pub fn set_channel_fixture(
        &self,
        definitions: Vec<ChannelDefinition>,
        mode: ChannelModeResponse,
    ) -> RepositoryResult<()> {
        let fixture = channels::ChannelFixture::new(definitions, mode)?;
        let mut state = self.inner.write().expect("lock poisoned");
        if state.channel_acceptance.is_some() {
            return Err(RepositoryError::UpdateFailed("Acceptance and upcoming-only channel fixtures are mutually exclusive".into()));
        }
        state.channel_fixture = Some(fixture);
        Ok(())
    }

    pub fn channel_fixture_snapshot(&self) -> Option<ChannelModeResponse> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_fixture
            .as_ref()
            .map(|fixture| fixture.mode.clone())
    }

    /// All command attempts, including rejected requests and receipt retries.
    pub fn channel_fixture_requests(&self) -> Vec<ChannelCommandRequest> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_fixture
            .as_ref()
            .map(|fixture| fixture.requests.clone())
            .unwrap_or_default()
    }

    pub fn channel_fixture_effects(&self) -> Vec<ChannelFixtureEffect> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_fixture
            .as_ref()
            .map(|fixture| fixture.effects.clone())
            .unwrap_or_default()
    }

    pub fn channel_fixture_watch_observations(
        &self,
    ) -> Vec<ChannelPlaybackObservation> {
        self.channel_fixture_effects()
            .into_iter()
            .filter_map(|effect| effect.watch_observation)
            .collect()
    }

    pub fn set_requires_setup_token(&self, value: bool) {
        if let Ok(mut guard) = self.inner.write() {
            guard.setup_token_required = value;
        }
    }

    pub fn push_library(&self, library: Library) {
        if let Ok(mut guard) = self.inner.write() {
            guard.libraries.push(library);
        }
    }

    pub fn set_devices(&self, devices: Vec<AuthenticatedDevice>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.devices = devices;
        }
    }

    pub fn set_watch_state(&self, watch_state: UserWatchState) {
        if let Ok(mut guard) = self.inner.write() {
            guard.watch_state = watch_state;
        }
    }

    pub fn set_playback_ticket(&self, access_token: impl Into<String>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.playback_ticket_result = Some(Ok(access_token.into()));
        }
    }

    pub fn set_playback_ticket_error(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.playback_ticket_result = Some(Err(message.into()));
        }
    }

    /// What the server says to the next film requests. It is silent after
    /// that.
    pub fn answer_film_requests(
        &self,
        replies: impl IntoIterator<Item = FilmReply>,
    ) {
        self.inner
            .write()
            .expect("lock poisoned")
            .film_replies
            .extend(replies);
    }

    pub fn film_requests(&self) -> Vec<FeatureRequest> {
        self.inner
            .read()
            .expect("lock poisoned")
            .film_requests
            .clone()
    }

    /// What the next looks at a film's own address find. `None` is silence,
    /// which also follows the last one.
    pub fn show_film(
        &self,
        looks: impl IntoIterator<Item = Option<FilmReply>>,
    ) {
        self.inner
            .write()
            .expect("lock poisoned")
            .film_looks
            .extend(looks);
    }

    /// What the next measurement of a film finds: bytes and milliseconds.
    pub fn carry_film(&self, bytes: u64, ms: u64) {
        let mut inner = self.inner.write().expect("lock poisoned");
        inner.film_speeds.push_back((bytes, ms));
    }

    /// Return the most recent administrative reset request observed by the stub.
    pub fn last_reset_database_request(&self) -> Option<ResetDatabaseRequest> {
        self.inner
            .read()
            .ok()
            .and_then(|guard| guard.reset_database_requests.last().cloned())
    }

    /// Seed or replace a collection detail in the in-memory API stub.
    pub fn lose_next_collection_add_response(&self) {
        self.inner
            .write()
            .expect("lock poisoned")
            .lose_next_collection_add_response = true;
    }

    /// Commit the next removal but fail its response, as a lost acknowledgement.
    pub fn lose_next_collection_remove_response(&self) {
        self.inner
            .write()
            .expect("lock poisoned")
            .lose_next_collection_remove_response = true;
    }

    pub fn lose_next_collection_create_response(&self) {
        self.inner
            .write()
            .expect("lock poisoned")
            .lose_next_collection_create_response = true;
    }

    pub fn collection_create_attempts(&self) -> usize {
        self.inner
            .read()
            .expect("lock poisoned")
            .collection_create_attempts
    }

    /// The series watch writes this stub received.
    pub fn series_marks(&self) -> Vec<(u64, bool)> {
        self.inner
            .read()
            .expect("lock poisoned")
            .series_marks
            .clone()
    }

    pub fn collection_add_attempts(&self) -> usize {
        self.inner
            .read()
            .expect("lock poisoned")
            .collection_add_attempts
    }

    pub fn upsert_collection(
        &self,
        detail: CollectionDetail,
        items: Vec<CollectionMember>,
    ) {
        if let Ok(mut guard) = self.inner.write() {
            let collection_id = detail.summary.identity.id;
            if !guard.collection_order.contains(&collection_id) {
                guard.collection_order.push(collection_id);
            }
            guard
                .collections
                .insert(collection_id, CollectionRecord { detail, items });
            guard.sync_collection(collection_id);
        }
    }

    /// Append an item to an existing collection for focused UI tests.
    pub fn push_collection_item(
        &self,
        collection_id: CollectionId,
        item: CollectionMember,
    ) {
        if let Ok(mut guard) = self.inner.write()
            && let Some(record) = guard.collections.get_mut(&collection_id)
        {
            record.items.push(item);
            guard.sync_collection(collection_id);
        }
    }

    /// Add a TMDB list/collection summary returned by the test stub.
    pub fn push_tmdb_collection(&self, summary: TmdbCollectionSummary) {
        if let Ok(mut guard) = self.inner.write() {
            guard.tmdb_collections.push(summary);
        }
    }

    /// Cause the next collection read operation to fail.
    pub fn fail_next_collection_query(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.next_collection_query_error = Some(message.into());
        }
    }

    /// Cause the next collection write operation to fail.
    pub fn fail_next_collection_write(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.next_collection_write_error = Some(message.into());
        }
    }
}

impl InnerApiState {
    fn take_collection_query_error(&mut self) -> Option<String> {
        self.next_collection_query_error.take()
    }

    fn take_collection_write_error(&mut self) -> Option<String> {
        self.next_collection_write_error.take()
    }

    fn sync_collection(&mut self, collection_id: CollectionId) {
        if let Some(record) = self.collections.get_mut(&collection_id) {
            record.items.sort_by(|left, right| {
                left.position
                    .cmp(&right.position)
                    .then_with(|| left.item_key.cmp(&right.item_key))
            });
            let item_count = record.items.len() as u32;
            record.detail.summary.item_count = item_count;
            record.detail.summary.materialization.item_count = item_count;
            record.detail.items_preview =
                record.items.iter().take(12).cloned().collect();
        }
    }

    fn collection_record(
        &self,
        collection_id: CollectionId,
    ) -> RepositoryResult<&CollectionRecord> {
        self.collections.get(&collection_id).ok_or_else(|| {
            RepositoryError::NotFound {
                entity_type: "Collection".into(),
                id: collection_id.to_string(),
            }
        })
    }

    fn collection_record_mut(
        &mut self,
        collection_id: CollectionId,
    ) -> RepositoryResult<&mut CollectionRecord> {
        self.collections.get_mut(&collection_id).ok_or_else(|| {
            RepositoryError::NotFound {
                entity_type: "Collection".into(),
                id: collection_id.to_string(),
            }
        })
    }
}

fn paginate<T: Clone>(
    values: &[T],
    page: &CollectionPagination,
) -> (Vec<T>, CollectionPageInfo) {
    let total = values.len();
    let limit = if page.limit == 0 {
        DEFAULT_COLLECTION_PAGE_LIMIT
    } else {
        page.limit.min(MAX_COLLECTION_PAGE_LIMIT)
    } as usize;
    let offset = page
        .cursor
        .as_deref()
        .and_then(|cursor| cursor.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let end = offset.saturating_add(limit).min(total);
    let next_cursor = (end < total).then(|| end.to_string());

    (
        values[offset..end].to_vec(),
        CollectionPageInfo {
            next_cursor,
            limit: limit as u16,
            total: total as u64,
        },
    )
}

fn collection_media_scope_matches(
    scope: &CollectionMediaScope,
    media_type: CollectionMediaKind,
) -> bool {
    match scope {
        CollectionMediaScope::All => true,
        CollectionMediaScope::Types { media_types } => {
            media_types.contains(&media_type)
        }
        CollectionMediaScope::Library { media_types, .. } => {
            media_types.is_empty() || media_types.contains(&media_type)
        }
        CollectionMediaScope::ExplicitItems { .. } => true,
    }
}

fn detail_with_expansions(
    record: &CollectionRecord,
    placements: &[ShelfPlacement],
    request: &GetCollectionDetailRequest,
) -> CollectionDetail {
    let mut detail = record.detail.clone();
    detail.summary.item_count = record.items.len() as u32;
    detail.summary.materialization.item_count = record.items.len() as u32;

    if !request.include_rule {
        detail.rule = None;
    }
    if request.include_items_preview {
        detail.items_preview = record.items.iter().take(12).cloned().collect();
    } else {
        detail.items_preview.clear();
    }
    if request.include_shelf_placements {
        detail.shelf_placements = placements
            .iter()
            .filter(|placement| {
                placement.collection_id == detail.summary.identity.id
            })
            .cloned()
            .collect();
    } else {
        detail.shelf_placements.clear();
    }

    detail
}

fn bump_collection_version(summary: &mut CollectionSummary) {
    summary.version.revision = summary.version.revision.saturating_add(1);
    summary.version.etag = Some(format!(
        "collection-{}-{}",
        summary.identity.id, summary.version.revision
    ));
    summary.timestamps.updated_at = Utc::now();
}

fn ensure_expected_revision(
    summary: &CollectionSummary,
    expected_revision: Option<u64>,
) -> RepositoryResult<()> {
    if let Some(expected) = expected_revision
        && summary.version.revision != expected
    {
        return Err(RepositoryError::UpdateFailed(format!(
            "Collection version conflict: expected revision {}, found {}",
            expected, summary.version.revision
        )));
    }
    Ok(())
}

fn collection_rule_hash(
    rule: &DynamicCollectionRule,
) -> RepositoryResult<(String, String)> {
    let input = rule.rule_hash_input_json().map_err(|error| {
        RepositoryError::SerializationError(error.to_string())
    })?;
    let hash = rule.rule_hash().map_err(|error| {
        RepositoryError::SerializationError(error.to_string())
    })?;
    Ok((input, hash))
}

fn validate_rule(
    rule: &DynamicCollectionRule,
) -> RepositoryResult<ValidateCollectionRuleResponse> {
    Ok(ValidateCollectionRuleResponse::from_rule(rule))
}

fn apply_rule_limit(
    mut items: Vec<CollectionMember>,
    rule: &DynamicCollectionRule,
) -> Vec<CollectionMember> {
    items.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.item_key.cmp(&right.item_key))
    });
    if let Some(max_items) = rule.limit.max_items {
        items.truncate(max_items as usize);
    }
    items
}

fn collection_detail_from_create(
    request: CreateCollectionRequest,
) -> CollectionDetail {
    let now = Utc::now();
    let id = CollectionId::new();
    let provenance = request.provenance.unwrap_or(CollectionProvenance {
        source: request.source,
        ..CollectionProvenance::default()
    });
    let materialization_state = if request.rule.is_some() {
        CollectionMaterializationState::Pending
    } else {
        CollectionMaterializationState::Ready
    };

    CollectionDetail {
        summary: CollectionSummary {
            identity: CollectionIdentity::for_id(id),
            title: request.title,
            description: request.description,
            kind: request.kind,
            source: request.source,
            owner: request.owner,
            scope: request.scope,
            visibility: request.visibility,
            presentation: request.presentation,
            media_scope: request.media_scope,
            duplicate_policy: request.duplicate_policy,
            artwork: request.artwork,
            theme: request.theme,
            provenance,
            version: CollectionVersion {
                revision: 1,
                etag: Some(format!("collection-{}-1", id)),
                ..CollectionVersion::default()
            },
            timestamps: CollectionTimestamps {
                created_at: now,
                updated_at: now,
                archived_at: None,
            },
            item_count: 0,
            materialization: CollectionMaterializationStatus {
                state: materialization_state,
                ..CollectionMaterializationStatus::default()
            },
        },
        rule: request.rule,
        items_preview: Vec::new(),
        shelf_placements: Vec::new(),
    }
}

/// What a fixture server answers for `snapshot` with a lease read at
/// `server_now`, or without a lease, judged by the shared validator as the
/// connection lifecycle judges it.
fn fixture_verification(
    snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    server_now: Option<chrono::DateTime<Utc>>,
) -> Result<
    crate::content_access::ContentAccessReceipt,
    ferrex_presentation::access_lease::VerificationFailure,
> {
    use ferrex_presentation::access_lease::{
        AccessReceipt, AccessVerdict, LeaseReply, RequestReceipt, SessionCheck,
        validate_verification,
    };
    let nonce = FIXTURE_NONCE.to_owned();
    let now = crate::content_access::now();
    let lease = match server_now {
        Some(server_now) => LeaseReply::Lease {
            version: 2,
            request_nonce: nonce.clone(),
            server_now: server_now
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
        },
        None => LeaseReply::Absent,
    };
    let receipt = RequestReceipt {
        nonce,
        started_mono_us: now.mono_us,
        requires_v2: false,
    };
    let session = SessionCheck {
        account_id: snapshot.account_id.to_string(),
        current: true,
    };
    match validate_verification(
        &crate::content_access::shared(snapshot),
        &lease,
        &receipt,
        &session,
        now,
    ) {
        AccessVerdict::Accepted { grant } => {
            Ok(AccessReceipt::new(snapshot.clone(), grant))
        }
        AccessVerdict::Rejected { reason } => Err(reason),
    }
}

/// The nonce fixture receipts are judged with.
const FIXTURE_NONCE: &str = "0123456789abcdef0123456789abcdef";

/// A test receipt for `snapshot`: what a leased server whose clock reads this
/// process's wall clock grants now. When `verified_at <= now < expires_at` it
/// stays current for about the rest of the interval on the suspend-inclusive
/// clock; otherwise it is never current.
pub fn access_receipt(
    snapshot: ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> crate::content_access::ContentAccessReceipt {
    fixture_verification(&snapshot, Some(Utc::now())).unwrap_or_else(|_| {
        let now = crate::content_access::now().mono_us;
        ferrex_presentation::access_lease::AccessReceipt::new(
            snapshot,
            ferrex_presentation::access_lease::AccessGrant::Lease {
                received_mono_us: now,
                deadline_mono_us: now,
            },
        )
    })
}

/// A fixture server's content-access envelope for a raw request head, with
/// the v2 lease the server adds when the request asks for one: the nonce
/// echoed and the server's clock read at the snapshot's `verified_at`.
pub fn with_lease(
    mut envelope: serde_json::Value,
    request_head: &str,
) -> serde_json::Value {
    let nonce = request_head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("x-ferrex-verification-nonce")
            .then(|| value.trim().to_owned())
    });
    if let Some(nonce) = nonce {
        let server_now = envelope["data"]["verified_at"].clone();
        envelope["lease"] = serde_json::json!({
            "version": 2, "request_nonce": nonce, "server_now": server_now,
        });
    }
    envelope
}

/// Edit a test receipt's snapshot and verify it again, as [`access_receipt`]
/// does: the grant follows the edited interval.
pub fn edit_receipt(
    receipt: &mut crate::content_access::ContentAccessReceipt,
    edit: impl FnOnce(
        &mut ferrex_core::domain::content_access::ContentAccessSnapshot,
    ),
) {
    let mut snapshot = receipt.snapshot().clone();
    edit(&mut snapshot);
    *receipt = access_receipt(snapshot);
}

#[async_trait]
impl ApiService for TestApiService {
    async fn fetch_content_access_snapshot(
        &self,
    ) -> RepositoryResult<crate::content_access::ContentAccessReceipt> {
        // The fixture server answers like the real one: with a lease echoing
        // the request's nonce, its clock reading at verified_at, unless it is
        // set up as a server without leases. The shared validator judges it.
        let (snapshot, legacy) = {
            let state = self.inner.read().unwrap();
            (state.content_access.clone(), state.content_access_legacy)
        };
        let snapshot = snapshot.ok_or_else(|| {
            RepositoryError::QueryFailed(
                "Fixture content access has not been verified".into(),
            )
        })?;
        fixture_verification(
            &snapshot,
            (!legacy).then_some(snapshot.verified_at),
        )
        .map_err(|error| RepositoryError::QueryFailed(format!("{error:?}")))
    }

    async fn verify_content_access(
        &self,
        nonce: String,
    ) -> Result<
        crate::content_access::VerifyReply,
        ferrex_presentation::connection_lifecycle::ConnectionFailure,
    > {
        // The fixture server echoes the lifecycle's nonce with its clock read
        // at verified_at, unless it is set up as a server without leases.
        let started_mono_us = crate::content_access::now().mono_us;
        let (snapshot, legacy) = {
            let state = self.inner.read().unwrap();
            (state.content_access.clone(), state.content_access_legacy)
        };
        let snapshot = snapshot.ok_or(
            ferrex_presentation::connection_lifecycle::ConnectionFailure::Http {
                status: 403,
            },
        )?;
        let lease = if legacy {
            ferrex_presentation::access_lease::LeaseReply::Absent
        } else {
            ferrex_presentation::access_lease::LeaseReply::Lease {
                version: 2,
                request_nonce: nonce,
                server_now: snapshot
                    .verified_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            }
        };
        Ok(crate::content_access::VerifyReply {
            snapshot,
            lease,
            started_mono_us,
        })
    }
    fn personal_channel_api(
        &self,
    ) -> crate::channels::PersonalResult<crate::channels::PersonalChannelApi>
    {
        // The finite fixture does not authorize personal progress or playback.
        // The channel owner must explicitly supply a personal fixture handle.
        Err(crate::channels::PersonalChannelError::unsupported())
    }

    async fn channel_capabilities(
        &self,
    ) -> RepositoryResult<ChannelCapabilities> {
        let state = self.inner.read().expect("lock poisoned");
        let acceptance = state.channel_acceptance.as_ref().filter(|f| {
            state
                .current_user
                .as_ref()
                .is_some_and(|u| u.id == f.owner_id)
        });
        if state.channel_fixture.is_some() || acceptance.is_some() {
            Ok(ChannelCapabilities {
                item_navigation_version: acceptance
                    .filter(|f| f.item_navigation)
                    .map(|_| 1),
                ..Default::default()
            })
        } else {
            Err(RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            ))
        }
    }

    async fn list_channels(&self) -> RepositoryResult<Vec<ChannelDefinition>> {
        let state = self.inner.read().expect("lock poisoned");
        if let Some(fixture) = &state.channel_acceptance {
            if state.current_user.as_ref().map(|u| u.id)
                != Some(fixture.owner_id)
            {
                return Err(RepositoryError::QueryFailed(
                    "Fixture owner authority changed".into(),
                ));
            }
            return Ok(fixture.definitions.clone());
        }
        state
            .channel_fixture
            .as_ref()
            .map(|fixture| fixture.definitions.clone())
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "Channels are unavailable on this server".into(),
                )
            })
    }

    async fn channel_mode(&self) -> RepositoryResult<ChannelModeResponse> {
        let state = self.inner.read().expect("lock poisoned");
        if let Some(fixture) = &state.channel_acceptance {
            if state.current_user.as_ref().map(|u| u.id)
                != Some(fixture.owner_id)
            {
                return Err(RepositoryError::QueryFailed(
                    "Fixture owner authority changed".into(),
                ));
            }
            return Ok(fixture.mode.clone());
        }
        drop(state);
        self.channel_fixture_snapshot().ok_or_else(|| {
            RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            )
        })
    }

    async fn channel_command(
        &self,
        request: ChannelCommandRequest,
    ) -> RepositoryResult<ChannelCommandResponse> {
        let mut state = self.inner.write().expect("lock poisoned");
        let owner = state.current_user.as_ref().map(|u| u.id);
        if let Some(fixture) = &mut state.channel_acceptance {
            if owner != Some(fixture.owner_id) {
                return Err(RepositoryError::UpdateFailed(
                    "Fixture owner authority changed".into(),
                ));
            }
            return fixture.command(request);
        }
        state
            .channel_fixture
            .as_mut()
            .ok_or_else(|| {
                RepositoryError::UpdateFailed(
                    "Channels are unavailable on this server".into(),
                )
            })?
            .command(request)
    }

    async fn preview_channel(
        &self,
        request: ChannelPreviewRequest,
    ) -> RepositoryResult<ChannelPreview> {
        let mut state = self.inner.write().expect("lock poisoned");
        let owner = state.current_user.as_ref().map(|u| u.id);
        let fixture = state.channel_acceptance.as_mut().ok_or_else(|| {
            RepositoryError::QueryFailed(
                "Channels are unavailable on this server".into(),
            )
        })?;
        if owner != Some(fixture.owner_id) {
            return Err(RepositoryError::QueryFailed(
                "Fixture owner authority changed".into(),
            ));
        }
        fixture.preview(request)
    }

    async fn save_channel(
        &self,
        request: SaveChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        let mut state = self.inner.write().expect("lock poisoned");
        let owner = state.current_user.as_ref().map(|u| u.id);
        let fixture = state
            .channel_acceptance
            .as_mut()
            .ok_or(crate::channels::ChannelWriteError::Unavailable)?;
        if owner != Some(fixture.owner_id) {
            return Err(crate::channels::ChannelWriteError::Unknown(
                "Fixture owner authority changed".into(),
            ));
        }
        fixture.write(ChannelAcceptanceWriteRequest::Save(request))
    }

    async fn update_channel(
        &self,
        id: Uuid,
        request: UpdateChannelRequest,
    ) -> Result<ChannelDefinition, crate::channels::ChannelWriteError> {
        let mut state = self.inner.write().expect("lock poisoned");
        let owner = state.current_user.as_ref().map(|u| u.id);
        let fixture = state
            .channel_acceptance
            .as_mut()
            .ok_or(crate::channels::ChannelWriteError::Unavailable)?;
        if owner != Some(fixture.owner_id) {
            return Err(crate::channels::ChannelWriteError::Unknown(
                "Fixture owner authority changed".into(),
            ));
        }
        fixture.write(ChannelAcceptanceWriteRequest::Update { id, request })
    }

    async fn archive_channel(
        &self,
        id: Uuid,
        request: ArchiveChannelRequest,
    ) -> RepositoryResult<ChannelDefinition> {
        let mut state = self.inner.write().expect("lock poisoned");
        let owner = state.current_user.as_ref().map(|u| u.id);
        let fixture = state.channel_acceptance.as_mut().ok_or_else(|| {
            RepositoryError::UpdateFailed(
                "Channels are unavailable on this server".into(),
            )
        })?;
        if owner != Some(fixture.owner_id) {
            return Err(RepositoryError::UpdateFailed(
                "Fixture owner authority changed".into(),
            ));
        }
        fixture.archive(id, request)
    }

    async fn get_rkyv(
        &self,
        _path: &str,
        _query: Option<(&str, &str)>,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::get_rkyv not implemented".into(),
        ))
    }

    async fn get_bytes(
        &self,
        _path: &str,
        _query: Option<(&str, &str)>,
    ) -> RepositoryResult<Vec<u8>> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::get_bytes not implemented".into(),
        ))
    }

    async fn get_image(
        &self,
        _path: &str,
        _size: ImageQuery,
    ) -> RepositoryResult<ImageFetchResult> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::get_image not implemented".into(),
        ))
    }

    async fn post_image_manifest(
        &self,
        _request: ImageManifestRequest,
    ) -> RepositoryResult<ImageManifestResponse> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::post_image_manifest not implemented".into(),
        ))
    }

    async fn fetch_libraries(&self) -> RepositoryResult<Vec<Library>> {
        Ok(self.inner.read().expect("lock poisoned").libraries.clone())
    }

    async fn fetch_library_media(
        &self,
        library_id: Uuid,
    ) -> RepositoryResult<Vec<Media>> {
        let guard = self.inner.read().expect("lock poisoned");
        Ok(guard
            .library_media
            .get(&library_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn fetch_movie_reference_batch(
        &self,
        _library_id: LibraryId,
        _batch_id: MovieBatchId,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_movie_reference_batch not implemented"
                .into(),
        ))
    }

    async fn fetch_movie_reference_batch_bundle(
        &self,
        _library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_movie_reference_batch_bundle not implemented"
                .into(),
        ))
    }

    async fn sync_movie_reference_batches(
        &self,
        _library_id: LibraryId,
        _request: MovieBatchSyncRequest,
    ) -> RepositoryResult<MovieBatchSyncResponse> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::sync_movie_reference_batches not implemented"
                .into(),
        ))
    }

    async fn fetch_movie_reference_batches(
        &self,
        _library_id: LibraryId,
        _request: MovieBatchFetchRequest,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_movie_reference_batches not implemented"
                .into(),
        ))
    }

    async fn fetch_series_bundle(
        &self,
        _library_id: LibraryId,
        _series_id: SeriesID,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_series_bundle not implemented".into(),
        ))
    }

    async fn fetch_series_bundle_bundle(
        &self,
        _library_id: LibraryId,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_series_bundle_bundle not implemented".into(),
        ))
    }

    async fn sync_series_bundles(
        &self,
        _library_id: LibraryId,
        _request: SeriesBundleSyncRequest,
    ) -> RepositoryResult<SeriesBundleSyncResponse> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::sync_series_bundles not implemented".into(),
        ))
    }

    async fn fetch_series_bundles(
        &self,
        _library_id: LibraryId,
        _request: SeriesBundleFetchRequest,
    ) -> RepositoryResult<AlignedVec> {
        Err(RepositoryError::QueryFailed(
            "TestApiService::fetch_series_bundles not implemented".into(),
        ))
    }

    async fn create_library(
        &self,
        request: CreateLibraryRequest,
    ) -> RepositoryResult<LibraryId> {
        let CreateLibraryRequest {
            name,
            library_type,
            paths,
            scan_interval_minutes,
            enabled,
            auto_scan,
            watch_for_changes,
            analyze_on_scan,
            max_retry_attempts,
            movie_ref_batch_size,
            start_scan: _,
        } = request;

        let mut guard = self.inner.write().expect("lock poisoned");
        let library = Library {
            id: LibraryId::new(),
            name,
            library_type,
            paths: paths.into_iter().map(PathBuf::from).collect(),
            scan_interval_minutes,
            last_scan: None,
            enabled,
            auto_scan,
            watch_for_changes,
            analyze_on_scan,
            max_retry_attempts,
            movie_ref_batch_size: ferrex_model::MovieReferenceBatchSize::new(
                movie_ref_batch_size,
            )
            .expect("movie_ref_batch_size must be valid"),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            media: None,
        };
        let id = library.id;
        guard.libraries.push(library);
        Ok(id)
    }

    async fn update_library(
        &self,
        id: LibraryId,
        request: UpdateLibraryRequest,
    ) -> RepositoryResult<()> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(library) =
            guard.libraries.iter_mut().find(|lib| lib.id == id)
        {
            if let Some(name) = request.name {
                library.name = name;
            }
            if let Some(paths) = request.paths {
                library.paths = paths.into_iter().map(PathBuf::from).collect();
            }
            if let Some(scan_interval_minutes) = request.scan_interval_minutes {
                library.scan_interval_minutes = scan_interval_minutes;
            }
            if let Some(enabled) = request.enabled {
                library.enabled = enabled;
            }
            if let Some(auto_scan) = request.auto_scan {
                library.auto_scan = auto_scan;
            }
            if let Some(watch_for_changes) = request.watch_for_changes {
                library.watch_for_changes = watch_for_changes;
            }
            if let Some(analyze_on_scan) = request.analyze_on_scan {
                library.analyze_on_scan = analyze_on_scan;
            }
            if let Some(max_retry_attempts) = request.max_retry_attempts {
                library.max_retry_attempts = max_retry_attempts;
            }
            if let Some(size) = request.movie_ref_batch_size {
                library.movie_ref_batch_size =
                    ferrex_model::MovieReferenceBatchSize::new(size)
                        .expect("movie_ref_batch_size must be valid");
            }
            library.updated_at = Utc::now();
            Ok(())
        } else {
            Err(RepositoryError::NotFound {
                entity_type: "Library".into(),
                id: id.to_string(),
            })
        }
    }

    async fn delete_library(&self, id: LibraryId) -> RepositoryResult<()> {
        let mut guard = self.inner.write().expect("lock poisoned");
        guard.libraries.retain(|library| library.id != id);
        Ok(())
    }

    async fn reset_library(
        &self,
        id: LibraryId,
        request: ResetLibraryRequest,
    ) -> RepositoryResult<ResetLibraryResult> {
        let mut guard = self.inner.write().expect("lock poisoned");
        let enabled = guard
            .libraries
            .iter()
            .find(|library| library.id == id)
            .map(|library| library.enabled)
            .ok_or_else(|| RepositoryError::NotFound {
                entity_type: "Library".into(),
                id: id.to_string(),
            })?;
        guard.library_media.remove(id.as_uuid());

        let scan = enabled.then(|| {
            let mode = ScanRunMode::Manual;
            let run_key = mode.run_key(id);
            ScanCommandAcceptedResponse {
                scan_id: request.operation_id,
                correlation_id: request.operation_id,
                status: ScanLifecycleStatus::Running,
                mode,
                idempotency_key: run_key.clone(),
                run_key,
                disposition: ScanStartDisposition::Created,
            }
        });
        Ok(ResetLibraryResult {
            library_id: id,
            scan,
        })
    }

    async fn reset_database(
        &self,
        request: ResetDatabaseRequest,
    ) -> RepositoryResult<ResetDatabaseResult> {
        let mut guard = self.inner.write().expect("lock poisoned");
        let mut result = ResetDatabaseResult::default();

        if request.reset_libraries {
            result.libraries_deleted = guard.libraries.len();
            guard.libraries.clear();
            guard.library_media.clear();
        }
        if request.reset_users {
            result.users_deleted = usize::from(guard.current_user.is_some());
            result.sessions_deleted = usize::from(guard.auth_token.is_some());
            result.roles_reset = 3;
            guard.current_user = None;
            guard.current_permissions = None;
            guard.auth_token = None;
        }

        guard.reset_database_requests.push(request);
        Ok(result)
    }

    async fn start_library_scan(
        &self,
        _library_id: LibraryId,
        _request: StartScanRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let mode = ScanRunMode::Manual;
        let run_key = mode.run_key(_library_id);
        Ok(ScanCommandAcceptedResponse {
            scan_id: Uuid::now_v7(),
            correlation_id: Uuid::now_v7(),
            status: ScanLifecycleStatus::Running,
            mode,
            idempotency_key: run_key.clone(),
            run_key,
            disposition: ScanStartDisposition::Created,
        })
    }

    async fn pause_library_scan(
        &self,
        _library_id: LibraryId,
        _request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let mode = ScanRunMode::Manual;
        let run_key = mode.run_key(_library_id);
        Ok(ScanCommandAcceptedResponse {
            scan_id: Uuid::now_v7(),
            correlation_id: Uuid::now_v7(),
            status: ScanLifecycleStatus::Paused,
            mode,
            idempotency_key: run_key.clone(),
            run_key,
            disposition: ScanStartDisposition::Reused,
        })
    }

    async fn resume_library_scan(
        &self,
        _library_id: LibraryId,
        _request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let mode = ScanRunMode::Manual;
        let run_key = mode.run_key(_library_id);
        Ok(ScanCommandAcceptedResponse {
            scan_id: Uuid::now_v7(),
            correlation_id: Uuid::now_v7(),
            status: ScanLifecycleStatus::Running,
            mode,
            idempotency_key: run_key.clone(),
            run_key,
            disposition: ScanStartDisposition::Reused,
        })
    }

    async fn cancel_library_scan(
        &self,
        _library_id: LibraryId,
        _request: ScanCommandRequest,
    ) -> RepositoryResult<ScanCommandAcceptedResponse> {
        let mode = ScanRunMode::Manual;
        let run_key = mode.run_key(_library_id);
        Ok(ScanCommandAcceptedResponse {
            scan_id: Uuid::now_v7(),
            correlation_id: Uuid::now_v7(),
            status: ScanLifecycleStatus::Canceled,
            mode,
            idempotency_key: run_key.clone(),
            run_key,
            disposition: ScanStartDisposition::Reused,
        })
    }

    async fn fetch_active_scans(
        &self,
    ) -> RepositoryResult<ActiveScansResponse> {
        serde_json::from_value(serde_json::json!({
            "scans": [],
            "count": 0,
            "incremental": false,
        }))
        .map_err(|err| RepositoryError::QueryFailed(err.to_string()))
    }

    async fn fetch_latest_scan_progress(
        &self,
        _scan_id: Uuid,
    ) -> RepositoryResult<LatestProgressResponse> {
        Err(RepositoryError::QueryFailed(
            "Scan progress not available in tests".into(),
        ))
    }

    async fn fetch_scan_metrics(&self) -> RepositoryResult<ScanMetrics> {
        Err(RepositoryError::QueryFailed(
            "Scan metrics not available in tests".into(),
        ))
    }

    async fn fetch_scan_config(&self) -> RepositoryResult<ScanConfig> {
        Err(RepositoryError::QueryFailed(
            "Scan config not available in tests".into(),
        ))
    }

    async fn browse_media_root(
        &self,
        _path: Option<&str>,
    ) -> RepositoryResult<MediaRootBrowseResponse> {
        Err(RepositoryError::QueryFailed(
            "Media root browser not available in test stub".into(),
        ))
    }

    async fn health_check(&self) -> RepositoryResult<bool> {
        Ok(true)
    }

    #[cfg(feature = "demo")]
    async fn fetch_demo_status(&self) -> RepositoryResult<DemoStatus> {
        Err(RepositoryError::QueryFailed(
            "Demo status not available in test stub".into(),
        ))
    }

    #[cfg(feature = "demo")]
    async fn reset_demo(
        &self,
        _request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus> {
        Err(RepositoryError::UpdateFailed(
            "Demo reset not available in test stub".into(),
        ))
    }

    #[cfg(feature = "demo")]
    async fn resize_demo(
        &self,
        _request: DemoResetRequest,
    ) -> RepositoryResult<DemoStatus> {
        Err(RepositoryError::UpdateFailed(
            "Demo resize not available in test stub".into(),
        ))
    }

    async fn get_watch_state(&self) -> RepositoryResult<UserWatchState> {
        Ok(self
            .inner
            .read()
            .expect("lock poisoned")
            .watch_state
            .clone())
    }

    async fn update_progress(
        &self,
        request: &UpdateProgressRequest,
    ) -> RepositoryResult<()> {
        if let Ok(mut guard) = self.inner.write() {
            guard.watch_state.update_progress(
                request.media_id,
                request.position,
                request.duration,
            );
        }
        Ok(())
    }

    async fn clear_progress(&self, media_id: Uuid) -> RepositoryResult<()> {
        if let Ok(mut guard) = self.inner.write() {
            guard.watch_state.clear_progress(&media_id);
        }
        Ok(())
    }

    async fn mark_series_watched(
        &self,
        tmdb_series_id: u64,
        watched: bool,
    ) -> RepositoryResult<()> {
        if let Ok(mut guard) = self.inner.write() {
            guard.series_marks.push((tmdb_series_id, watched));
        }
        Ok(())
    }

    async fn get_series_watch_state(
        &self,
        _tmdb_series_id: u64,
    ) -> RepositoryResult<ferrex_core::player_prelude::SeriesWatchStatus> {
        Err(RepositoryError::QueryFailed(
            "get_series_watch_state not implemented in test stub".into(),
        ))
    }

    async fn get_season_watch_state(
        &self,
        _tmdb_series_id: u64,
        _season_number: u16,
    ) -> RepositoryResult<ferrex_core::player_prelude::SeasonWatchStatus> {
        Err(RepositoryError::QueryFailed(
            "get_season_watch_state not implemented in test stub".into(),
        ))
    }

    async fn get_series_next_episode(
        &self,
        _tmdb_series_id: u64,
    ) -> RepositoryResult<Option<ferrex_core::player_prelude::NextEpisode>>
    {
        Ok(None)
    }

    async fn list_user_devices(
        &self,
    ) -> RepositoryResult<Vec<AuthenticatedDevice>> {
        Ok(self.inner.read().expect("lock poisoned").devices.clone())
    }

    async fn revoke_device(&self, device_id: Uuid) -> RepositoryResult<()> {
        if let Ok(mut guard) = self.inner.write() {
            guard.devices.retain(|device| device.id != device_id);
        }
        Ok(())
    }

    async fn discovery_profiles(&self) -> RepositoryResult<Vec<ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile>>{
        Ok(self.inner.read().unwrap().discovery_profiles.clone().unwrap_or_else(|| vec![ferrex_core::api::types::semantic_discovery::DiscoveryProviderProfile { id: "super".into(), model: ferrex_core::api::types::semantic_discovery::NEMOTRON_MODEL.into(), is_default: true,}]))
    }
    async fn compare_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryComparisonRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        let mut state = self.inner.write().unwrap();
        state.discovery_comparison_requests.push(request);
        if let Some(status) = state.discovery_submission_error {
            return Err(RepositoryError::HttpStatus {
                status,
                detail: "Fixture submission response".into(),
            });
        }
        state.discovery_start.clone().ok_or_else(|| {
            RepositoryError::QueryFailed(
                "Fixture comparison unavailable".into(),
            )
        })
    }
    async fn read_discovery_operation(
        &self,
        id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryOperation,
    > {
        let mut state = self.inner.write().unwrap();
        state.reviewed_reads.push(id);
        if let Some(status) = state
            .discovery_request_read_errors
            .get(&id)
            .copied()
            .or(state.discovery_read_error)
        {
            return Err(RepositoryError::HttpStatus {
                status,
                detail: "Fixture read response".into(),
            });
        }
        state.reviewed_operations.get(&id).cloned().ok_or_else(|| {
            RepositoryError::HttpStatus {
                status: 404,
                detail: "Fixture operation not found".into(),
            }
        })
    }
    async fn refine_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRefinementRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        let mut state = self.inner.write().unwrap();
        state.refinement_requests.push(request);
        if let Some(status) = state.discovery_submission_error {
            return Err(RepositoryError::HttpStatus {
                status,
                detail: "Fixture submission response".into(),
            });
        }
        state.discovery_start.clone().ok_or_else(|| {
            RepositoryError::QueryFailed(
                "Fixture refinement unavailable".into(),
            )
        })
    }
    async fn create_live_collection_from_proposal(
        &self,
        request: ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        use ferrex_core::api::types::live_collections::{
            CreatedLiveCollectionReceipt, LiveCollectionVersion,
        };
        let mut state = self.inner.write().unwrap();
        state.live_create_requests.push(request.clone());
        let payload = serde_json::to_value(&request).unwrap();
        if let Some((original, receipt)) =
            state.live_receipts.get(&request.request_id)
        {
            if original != &payload {
                return Err(RepositoryError::QueryFailed(
                    "Fixture request conflict".into(),
                ));
            }
            let mut receipt = receipt.clone();
            receipt.replayed = true;
            return Ok(receipt);
        }
        let receipt = CreatedLiveCollectionReceipt {
            request_id: request.request_id,
            authority: request.authority,
            collection_id: CollectionId(Uuid::new_v4()),
            collection_revision: 1,
            version: LiveCollectionVersion {
                policy: 1,
                membership: 1,
                overlay: 1,
            },
            proposal_id: request.proposal_id,
            proposal_revision: request.proposal_revision,
            rule: request.rule,
            members: request.reviewed_media_ids,
            pinned: request.pinned_media_ids,
            excluded: request.excluded_media_ids,
            replayed: false,
            collection_available: true,
        };
        state
            .live_receipts
            .insert(request.request_id, (payload, receipt.clone()));
        if std::mem::take(&mut state.lose_live_create_response) {
            return Err(RepositoryError::QueryFailed(
                "Fixture lost acknowledgement".into(),
            ));
        }
        Ok(receipt)
    }
    async fn read_live_collection_creation(
        &self,
        id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::live_collections::CreatedLiveCollectionReceipt,
    > {
        let state = self.inner.read().unwrap();
        if let Some(status) = state.creation_request_read_errors.get(&id) {
            return Err(RepositoryError::HttpStatus {
                status: *status,
                detail: "Fixture creation read response".into(),
            });
        }
        state
            .live_receipts
            .get(&id)
            .map(|(_, r)| r.clone())
            .ok_or_else(|| {
                RepositoryError::QueryFailed("Fixture receipt not found".into())
            })
    }

    async fn discovery_considered_page(
        &self,
        proposal_id: Uuid,
        page_size: usize,
        cursor: Option<String>,
        sort:ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        let mut state = self.inner.write().unwrap();
        state.considered_requests.push((
            proposal_id,
            page_size,
            cursor.clone(),
            sort,
        ));
        state
            .considered_pages
            .get(&(proposal_id, cursor, serde_json::to_string(&sort).unwrap()))
            .cloned()
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "Scripted considered page missing".into(),
                )
            })
    }
    async fn discovery_considered_identities(
        &self,
        proposal_id: Uuid,
        media_ids: Vec<MediaID>,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryConsideredPage,
    > {
        let state = self.inner.read().unwrap();
        let page = state
            .considered_pages
            .iter()
            .find(|((id, _, _), _)| *id == proposal_id)
            .map(|(_, p)| p)
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "Scripted identities were not evaluated".into(),
                )
            })?;
        let mut response = page.clone();
        response.items = media_ids
            .iter()
            .map(|id| {
                state.considered_pages.iter()
                    .filter(|((proposal, _, _), p)| *proposal == proposal_id && p.proposal_revision == page.proposal_revision && p.evidence_revision == page.evidence_revision)
                    .flat_map(|(_, p)| p.items.iter())
                    .find(|c| c.media_id == *id)
                    .cloned()
                    .ok_or_else(|| RepositoryError::QueryFailed("Scripted identities were not evaluated at this revision".into()))
            })
            .collect::<RepositoryResult<_>>()?;
        response.next_cursor = None;
        Ok(response)
    }
    async fn discovery_pipeline_capabilities(&self)->RepositoryResult<ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities>{
        if self.inner.read().unwrap().discovery_capabilities_error {
            return Err(RepositoryError::HttpStatus {
                status: 503,
                detail: "Fixture capabilities unavailable".into(),
            });
        }
        Ok(self.inner.read().unwrap().pipeline_capabilities.clone().unwrap_or(ferrex_core::api::types::semantic_discovery::DiscoveryPipelineCapabilities{version:1,enabled:false,plan_edit_v1:false,profiles:Vec::new(),classifier_available:false,max_evaluated_candidates:100_000,max_requested_count:10_000}))
    }
    async fn start_discovery(
        &self,
        request: ferrex_core::api::types::semantic_discovery::DiscoveryRequest,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse,
    > {
        let mut state = self.inner.write().unwrap();
        state.discovery_requests.push(request);
        if let Some(status) = state.discovery_submission_error {
            return Err(RepositoryError::HttpStatus {
                status,
                detail: "Fixture submission response".into(),
            });
        }
        state.discovery_start.clone().ok_or_else(|| {
            RepositoryError::QueryFailed("Discovery fixture unavailable".into())
        })
    }
    async fn read_discovery(
        &self,
        _id: Uuid,
    ) -> RepositoryResult<
        ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord,
    > {
        self.inner
            .read()
            .unwrap()
            .discovery_record
            .clone()
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "Discovery fixture unavailable".into(),
                )
            })
    }
    async fn cancel_discovery(&self, id: Uuid) -> RepositoryResult<()> {
        self.inner.write().unwrap().discovery_cancellations.push(id);
        Ok(())
    }
    async fn global_search(
        &self,
        request: ferrex_core::api::types::search::GlobalSearchRequest,
    ) -> RepositoryResult<ferrex_core::api::types::search::GlobalSearchResponse>
    {
        use ferrex_core::api::types::search::{
            GlobalSearchGroup, GlobalSearchMatch, GlobalSearchMatchTier,
            GlobalSearchResponse,
        };
        use ferrex_core::query::types::SearchField;

        let mut state = self.inner.write().unwrap();
        state.global_search_requests.push(request.clone());
        if let Some(error) = state.global_search_error.take() {
            return Err(RepositoryError::QueryFailed(error));
        }
        if let Some(response) = &state.global_search_response {
            return Ok(response.clone());
        }
        let needle = request.text.to_lowercase();
        let groups: Vec<_> = state
            .global_search_fixture
            .iter()
            .filter(|card| {
                (request.fields.contains(&SearchField::Title)
                    || request.fields.contains(&SearchField::All))
                    && card.title.to_lowercase().contains(&needle)
                    && request.group_type.is_none_or(|kind| matches!(
                        (kind, card.media_id),
                        (ferrex_core::api::types::search::GlobalSearchGroupType::Movie, ferrex_model::MediaID::Movie(_)) |
                        (ferrex_core::api::types::search::GlobalSearchGroupType::Series, ferrex_model::MediaID::Series(_))
                    ))
                    && (request.filters.library_ids.is_empty()
                        || request
                            .filters
                            .library_ids
                            .contains(&card.library_id.0))
            })
            .map(|card| GlobalSearchGroup {
                id: card.id.clone(),
                card: card.clone(),
                primary_match: Some(GlobalSearchMatch {
                    tier: if card.title.eq_ignore_ascii_case(&request.text) {
                        GlobalSearchMatchTier::Exact
                    } else if card.title.to_lowercase().starts_with(&needle) {
                        GlobalSearchMatchTier::Prefix
                    } else {
                        GlobalSearchMatchTier::FullToken
                    },
                    field: SearchField::Title,
                    label: "Fixture title match".into(),
                }),
                episodes: Vec::new(),
                total_matching_episodes: 0,
            })
            .collect();
        let total_groups = groups.len();
        let offset = match request.cursor.as_deref() {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix("fixture:")
                .and_then(|value| value.parse::<usize>().ok())
                .ok_or_else(|| {
                    RepositoryError::QueryFailed(
                        "Invalid fixture cursor".into(),
                    )
                })?,
        };
        let page_size = request.page_size.clamp(1, 100);
        let next = offset.saturating_add(page_size);
        Ok(GlobalSearchResponse {
            groups: groups.into_iter().skip(offset).take(page_size).collect(),
            total_groups,
            next_cursor: (next < total_groups)
                .then(|| format!("fixture:{next}")),
            policy_revision: 1,
            group_type: request.group_type,
        })
    }

    async fn query_media(
        &self,
        query: MediaQuery,
    ) -> RepositoryResult<Vec<MediaWithStatus>> {
        let mut state = self.inner.write().expect("lock poisoned");
        let needle = query
            .search
            .as_ref()
            .map(|search| search.text.to_lowercase())
            .unwrap_or_default();
        state.media_query_requests.push(query);
        Ok(state
            .media_query_fixture
            .iter()
            .filter(|(title, _)| title.to_lowercase().contains(&needle))
            .map(|(_, id)| MediaWithStatus {
                id: *id,
                watch_status: None,
            })
            .collect())
    }

    async fn list_collections(
        &self,
        request: ListCollectionsRequest,
    ) -> RepositoryResult<ListCollectionsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        let mut summaries = Vec::new();
        for collection_id in &guard.collection_order {
            let Some(record) = guard.collections.get(collection_id) else {
                continue;
            };
            let summary = &record.detail.summary;
            if !request.include_archived
                && summary.timestamps.archived_at.is_some()
            {
                continue;
            }
            if let Some(kind) = request.kind
                && summary.kind != kind
            {
                continue;
            }
            if let Some(scope) = request.scope
                && summary.scope != scope
            {
                continue;
            }
            if let Some(visibility) = request.visibility
                && summary.visibility != visibility
            {
                continue;
            }
            if let Some(media_type) = request.media_type
                && !collection_media_scope_matches(
                    &summary.media_scope,
                    media_type,
                )
            {
                continue;
            }

            let mut summary = summary.clone();
            if request.include_item_counts {
                summary.item_count = record.items.len() as u32;
                summary.materialization.item_count = record.items.len() as u32;
            }
            summaries.push(summary);
        }

        let (collections, page) = paginate(&summaries, &request.page);
        Ok(ListCollectionsResponse { collections, page })
    }

    async fn get_collection_detail(
        &self,
        collection_id: CollectionId,
        request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        let record = guard.collection_record(collection_id)?;
        Ok(GetCollectionDetailResponse {
            collection: detail_with_expansions(
                record,
                &guard.shelf_placements,
                &request,
            ),
        })
    }

    async fn list_collection_items(
        &self,
        collection_id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        let record = guard.collection_record(collection_id)?;
        let items: Vec<_> = record
            .items
            .iter()
            .filter(|item| match request.availability {
                Some(status) => item.availability.status == status,
                None => {
                    item.availability.status
                        == CollectionMemberAvailabilityStatus::Available
                }
            })
            .cloned()
            .collect();
        let (items, page) = paginate(&items, &request.page);
        Ok(ListCollectionItemsResponse {
            collection_id,
            items,
            page,
            materialization: record.detail.summary.materialization.clone(),
            version: record.detail.summary.version.clone(),
        })
    }

    async fn get_collection_detail_for_edit(
        &self,
        collection_id: CollectionId,
        request: GetCollectionDetailRequest,
    ) -> RepositoryResult<GetCollectionDetailResponse> {
        self.get_collection_detail(collection_id, request).await
    }

    async fn list_collection_items_for_edit(
        &self,
        collection_id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> RepositoryResult<ListCollectionItemsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        // As the server and the real adapter answer a deleted collection.
        let record = guard.collection_record(collection_id).map_err(|_| {
            RepositoryError::HttpStatus {
                status: 404,
                detail: "Collection not found".into(),
            }
        })?;
        let items: Vec<_> = record
            .items
            .iter()
            .filter(|item| {
                request
                    .availability
                    .is_none_or(|status| item.availability.status == status)
            })
            .cloned()
            .collect();
        let (items, page) = paginate(&items, &request.page);
        Ok(ListCollectionItemsResponse {
            collection_id,
            items,
            page,
            materialization: record.detail.summary.materialization.clone(),
            version: record.detail.summary.version.clone(),
        })
    }

    async fn create_manual_collection_once(
        &self,
        request: CreateManualCollectionOnceRequest,
    ) -> RepositoryResult<CreateManualCollectionOnceResponse> {
        use ferrex_core::application::collection_creation::{
            manual_collection_create_payload_hash,
            normalize_manual_collection_create,
        };
        let mut guard = self.inner.write().expect("lock poisoned");
        guard.collection_create_attempts += 1;
        let owner = guard
            .current_user
            .as_ref()
            .ok_or_else(|| {
                RepositoryError::CreateFailed("Authentication required".into())
            })?
            .id;
        let request = normalize_manual_collection_create(owner, request)
            .map_err(|e| RepositoryError::CreateFailed(e.to_string()))?;
        let hash = manual_collection_create_payload_hash(&request.collection)
            .map_err(|e| RepositoryError::CreateFailed(e.to_string()))?;
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::CreateFailed(message));
        }
        let key = (owner, request.request_id);
        let (detail, replayed) = if let Some((prior_hash, id)) =
            guard.collection_creation_receipts.get(&key)
        {
            if prior_hash != &hash {
                return Err(RepositoryError::CreateFailed("Collection conflict: creation request identity was already used with a different payload".into()));
            }
            (guard.collection_record(*id)?.detail.clone(), true)
        } else {
            let detail = collection_detail_from_create(request.collection);
            let id = detail.summary.identity.id;
            guard.collection_order.push(id);
            guard.collections.insert(
                id,
                CollectionRecord {
                    detail: detail.clone(),
                    items: Vec::new(),
                },
            );
            guard.collection_creation_receipts.insert(key, (hash, id));
            (detail, false)
        };
        if std::mem::take(&mut guard.lose_next_collection_create_response) {
            return Err(RepositoryError::CreateFailed("Response lost after collection creation; outcome requires same-request recovery".into()));
        }
        Ok(CreateManualCollectionOnceResponse {
            request_id: request.request_id,
            collection: detail,
            replayed,
        })
    }

    async fn create_collection(
        &self,
        request: CreateCollectionRequest,
    ) -> RepositoryResult<CreateCollectionResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::CreateFailed(message));
        }

        let detail = collection_detail_from_create(request);
        let collection_id = detail.summary.identity.id;
        guard.collection_order.push(collection_id);
        guard.collections.insert(
            collection_id,
            CollectionRecord {
                detail: detail.clone(),
                items: Vec::new(),
            },
        );
        Ok(CreateCollectionResponse { collection: detail })
    }

    async fn update_collection(
        &self,
        collection_id: CollectionId,
        request: UpdateCollectionRequest,
    ) -> RepositoryResult<UpdateCollectionResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        ensure_expected_revision(
            &record.detail.summary,
            request.expected_revision,
        )?;

        if let Some(title) = request.title {
            record.detail.summary.title = title;
        }
        if let Some(description) = request.description {
            record.detail.summary.description = Some(description);
        }
        if let Some(visibility) = request.visibility {
            record.detail.summary.visibility = visibility;
        }
        if let Some(presentation) = request.presentation {
            record.detail.summary.presentation = presentation;
        }
        if let Some(media_scope) = request.media_scope {
            record.detail.summary.media_scope = media_scope;
        }
        if let Some(duplicate_policy) = request.duplicate_policy {
            record.detail.summary.duplicate_policy = duplicate_policy;
        }
        if let Some(artwork) = request.artwork {
            record.detail.summary.artwork = artwork;
        }
        if let Some(theme) = request.theme {
            record.detail.summary.theme = theme;
        }
        if let Some(rule) = request.rule {
            record.detail.rule = Some(rule);
            record.detail.summary.kind = CollectionKind::DynamicRule;
            record.detail.summary.source = CollectionSource::DynamicRule;
            record.detail.summary.materialization.state =
                CollectionMaterializationState::Stale;
        }
        bump_collection_version(&mut record.detail.summary);
        guard.sync_collection(collection_id);

        let record = guard.collection_record(collection_id)?;
        Ok(UpdateCollectionResponse {
            collection: detail_with_expansions(
                record,
                &guard.shelf_placements,
                &GetCollectionDetailRequest {
                    include_rule: true,
                    include_items_preview: true,
                    include_shelf_placements: true,
                },
            ),
        })
    }

    async fn archive_collection(
        &self,
        collection_id: CollectionId,
        request: ArchiveCollectionRequest,
    ) -> RepositoryResult<ArchiveCollectionResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        ensure_expected_revision(
            &record.detail.summary,
            request.expected_revision,
        )?;
        let archived_at = request.archived.then(Utc::now);
        record.detail.summary.timestamps.archived_at = archived_at;
        bump_collection_version(&mut record.detail.summary);
        Ok(ArchiveCollectionResponse {
            collection_id,
            archived_at,
            version: record.detail.summary.version.clone(),
        })
    }

    async fn delete_collection(
        &self,
        collection_id: CollectionId,
        request: DeleteCollectionRequest,
    ) -> RepositoryResult<DeleteCollectionResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let deleted_at = Utc::now();
        let version = {
            let record = guard.collection_record_mut(collection_id)?;
            ensure_expected_revision(
                &record.detail.summary,
                request.expected_revision,
            )?;
            bump_collection_version(&mut record.detail.summary);
            record.detail.summary.version.clone()
        };
        guard.collections.remove(&collection_id);
        guard
            .collection_order
            .retain(|candidate| *candidate != collection_id);
        guard
            .shelf_placements
            .retain(|placement| placement.collection_id != collection_id);

        Ok(DeleteCollectionResponse {
            collection_id,
            deleted_at,
            version,
        })
    }

    async fn manual_add_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualAddCollectionItemsRequest,
    ) -> RepositoryResult<ManualAddCollectionItemsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        guard.collection_add_attempts += 1;
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        ensure_expected_revision(
            &record.detail.summary,
            request.expected_revision,
        )?;
        let policy = request
            .duplicate_policy
            .unwrap_or(record.detail.summary.duplicate_policy);
        let mut results = Vec::with_capacity(request.items.len());
        let mut changed = false;

        for item in request.items {
            let item_key = CollectionMemberKey::for_media(&item.media_id);
            let already_present = record
                .items
                .iter()
                .any(|member| member.item_key == item_key);

            if already_present {
                match policy {
                    CollectionDuplicatePolicy::RejectDuplicates => {
                        return Err(RepositoryError::UpdateFailed(format!(
                            "Duplicate collection item conflict: {} already exists in {}",
                            item_key, collection_id
                        )));
                    }
                    CollectionDuplicatePolicy::KeepAll => {}
                    CollectionDuplicatePolicy::DeduplicateMedia
                    | CollectionDuplicatePolicy::DeduplicateLogical => {
                        results.push(CollectionManualAddResult {
                            item_key,
                            status: CollectionManualAddStatus::DuplicateSkipped,
                            message: Some(
                                "Item is already present in this collection"
                                    .into(),
                            ),
                        });
                        continue;
                    }
                }
            }

            let position = item.position.unwrap_or_else(|| {
                record
                    .items
                    .iter()
                    .map(|member| member.position)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1)
            });
            let mut member = CollectionMember::new(
                item.media_id,
                item.title_override
                    .unwrap_or_else(|| item.media_id.to_string()),
                position,
            );
            member.added_at = Some(Utc::now());
            record.items.push(member);
            results.push(CollectionManualAddResult {
                item_key,
                status: CollectionManualAddStatus::Added,
                message: None,
            });
            changed = true;
        }

        if changed {
            bump_collection_version(&mut record.detail.summary);
            guard.sync_collection(collection_id);
        }
        let version = guard
            .collection_record(collection_id)?
            .detail
            .summary
            .version
            .clone();
        if std::mem::take(&mut guard.lose_next_collection_add_response) {
            return Err(RepositoryError::UpdateFailed(
                "Fixture transport response lost after collection addition"
                    .into(),
            ));
        }
        Ok(ManualAddCollectionItemsResponse {
            collection_id,
            results,
            version,
        })
    }

    async fn manual_remove_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualRemoveCollectionItemsRequest,
    ) -> RepositoryResult<ManualRemoveCollectionItemsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        ensure_expected_revision(
            &record.detail.summary,
            request.expected_revision,
        )?;
        let mut removed_item_keys = Vec::new();
        let mut missing_item_keys = Vec::new();

        for item_key in request.item_keys {
            let before = record.items.len();
            record.items.retain(|member| member.item_key != item_key);
            if record.items.len() < before {
                removed_item_keys.push(item_key);
            } else {
                missing_item_keys.push(item_key);
            }
        }

        if !removed_item_keys.is_empty() {
            bump_collection_version(&mut record.detail.summary);
            guard.sync_collection(collection_id);
        }
        let version = guard
            .collection_record(collection_id)?
            .detail
            .summary
            .version
            .clone();
        if std::mem::take(&mut guard.lose_next_collection_remove_response) {
            return Err(RepositoryError::UpdateFailed(
                "Fixture transport response lost after collection removal"
                    .into(),
            ));
        }
        Ok(ManualRemoveCollectionItemsResponse {
            collection_id,
            removed_item_keys,
            missing_item_keys,
            version,
        })
    }

    async fn manual_reorder_collection_items(
        &self,
        collection_id: CollectionId,
        request: ManualReorderCollectionItemsRequest,
    ) -> RepositoryResult<ManualReorderCollectionItemsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        ensure_expected_revision(
            &record.detail.summary,
            request.expected_revision,
        )?;
        let mut changed = false;
        for order in request.ordering {
            if let Some(member) = record
                .items
                .iter_mut()
                .find(|member| member.item_key == order.item_key)
                && member.position != order.position
            {
                member.position = order.position;
                changed = true;
            }
        }
        if changed {
            bump_collection_version(&mut record.detail.summary);
            guard.sync_collection(collection_id);
        }
        let version = guard
            .collection_record(collection_id)?
            .detail
            .summary
            .version
            .clone();
        Ok(ManualReorderCollectionItemsResponse {
            collection_id,
            version,
        })
    }

    async fn validate_collection_rule(
        &self,
        request: ValidateCollectionRuleRequest,
    ) -> RepositoryResult<ValidateCollectionRuleResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }
        validate_rule(&request.rule)
    }

    async fn preview_collection_rule(
        &self,
        request: PreviewCollectionRuleRequest,
    ) -> RepositoryResult<PreviewCollectionRuleResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }
        let validation = validate_rule(&request.rule)?;
        if !validation.valid {
            return Ok(PreviewCollectionRuleResponse {
                items: Vec::new(),
                page: CollectionPageInfo {
                    limit: request.page.limit,
                    ..CollectionPageInfo::default()
                },
                materialization: CollectionMaterializationStatus {
                    state: CollectionMaterializationState::Failed,
                    last_error: Some(
                        validation
                            .errors
                            .iter()
                            .map(|error| error.message.as_str())
                            .collect::<Vec<_>>()
                            .join("; "),
                    ),
                    ..CollectionMaterializationStatus::default()
                },
                rule_hash_input: validation.rule_hash_input,
                rule_hash: None,
            });
        }

        let items = guard
            .collections
            .values()
            .flat_map(|record| record.items.iter().cloned())
            .collect::<Vec<_>>();
        let items = apply_rule_limit(items, &request.rule);
        let total = items.len() as u32;
        let (items, page) = paginate(&items, &request.page);
        Ok(PreviewCollectionRuleResponse {
            items,
            page,
            materialization: CollectionMaterializationStatus {
                state: CollectionMaterializationState::Ready,
                item_count: total,
                rule_hash: validation.rule_hash.clone(),
                generated_at: Some(Utc::now()),
                ..CollectionMaterializationStatus::default()
            },
            rule_hash_input: validation.rule_hash_input,
            rule_hash: validation.rule_hash,
        })
    }

    async fn refresh_collection_rule(
        &self,
        collection_id: CollectionId,
        request: RefreshCollectionRuleRequest,
    ) -> RepositoryResult<RefreshCollectionRuleResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let record = guard.collection_record_mut(collection_id)?;
        let rule = record.detail.rule.as_ref().ok_or_else(|| {
            RepositoryError::UpdateFailed(format!(
                "Collection {} does not have a dynamic rule",
                collection_id
            ))
        })?;
        let (_, rule_hash) = collection_rule_hash(rule)?;
        if let Some(expected) = request.expected_rule_hash.as_deref()
            && expected != rule_hash
        {
            return Err(RepositoryError::UpdateFailed(format!(
                "Collection rule conflict: expected hash {}, found {}",
                expected, rule_hash
            )));
        }

        record.detail.summary.materialization =
            CollectionMaterializationStatus {
                state: CollectionMaterializationState::Ready,
                item_count: record.items.len() as u32,
                rule_hash: Some(rule_hash.clone()),
                generated_at: Some(Utc::now()),
                ..CollectionMaterializationStatus::default()
            };
        record.detail.summary.provenance.rule_hash = Some(rule_hash);
        record.detail.summary.provenance.last_refreshed_at = Some(Utc::now());
        bump_collection_version(&mut record.detail.summary);
        Ok(RefreshCollectionRuleResponse {
            collection_id,
            materialization: record.detail.summary.materialization.clone(),
            version: record.detail.summary.version.clone(),
        })
    }

    async fn list_shelf_placements(
        &self,
        request: ListShelfPlacementsRequest,
    ) -> RepositoryResult<ListShelfPlacementsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        let mut placements: Vec<_> = guard
            .shelf_placements
            .iter()
            .filter(|placement| request.include_unpinned || placement.pinned)
            .filter(|placement| {
                request
                    .surface
                    .is_none_or(|surface| placement.surface == surface)
            })
            .filter(|placement| {
                request
                    .shelf_key
                    .as_ref()
                    .is_none_or(|shelf_key| &placement.shelf_key == shelf_key)
            })
            .cloned()
            .collect();
        placements.sort_by(|left, right| {
            left.position
                .cmp(&right.position)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(ListShelfPlacementsResponse { placements })
    }

    async fn pin_shelf_placement(
        &self,
        request: PinShelfPlacementRequest,
    ) -> RepositoryResult<PinShelfPlacementResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let summary = guard
            .collection_record(request.collection_id)?
            .detail
            .summary
            .clone();
        let now = Utc::now();
        let position = request.position.unwrap_or_else(|| {
            guard
                .shelf_placements
                .iter()
                .filter(|placement| {
                    placement.surface == request.surface
                        && placement.shelf_key == request.shelf_key
                })
                .map(|placement| placement.position)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
        });

        if let Some(placement) =
            guard.shelf_placements.iter_mut().find(|placement| {
                placement.collection_id == request.collection_id
                    && placement.surface == request.surface
                    && placement.shelf_key == request.shelf_key
            })
        {
            placement.position = position;
            placement.pinned = request.pinned;
            if let Some(presentation) = request.presentation {
                placement.presentation = presentation;
            }
            placement.updated_at = now;
            return Ok(PinShelfPlacementResponse {
                placement: placement.clone(),
            });
        }

        let placement = ShelfPlacement {
            schema_version: SHELF_PLACEMENT_SCHEMA_VERSION,
            id: ShelfPlacementId::new(),
            collection_id: request.collection_id,
            surface: request.surface,
            shelf_key: request.shelf_key,
            position,
            pinned: request.pinned,
            presentation: request.presentation.unwrap_or(summary.presentation),
            visibility: summary.visibility,
            created_at: now,
            updated_at: now,
        };
        guard.shelf_placements.push(placement.clone());
        Ok(PinShelfPlacementResponse { placement })
    }

    async fn reorder_shelf_placements(
        &self,
        request: ReorderShelfPlacementsRequest,
    ) -> RepositoryResult<ReorderShelfPlacementsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::UpdateFailed(message));
        }

        let now = Utc::now();
        for order in request.ordering {
            if let Some(placement) = guard
                .shelf_placements
                .iter_mut()
                .find(|placement| placement.id == order.placement_id)
            {
                placement.position = order.position;
                placement.updated_at = now;
            }
        }
        guard.shelf_placements.sort_by(|left, right| {
            left.position
                .cmp(&right.position)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(ReorderShelfPlacementsResponse {
            placements: guard.shelf_placements.clone(),
        })
    }

    async fn list_tmdb_collections(
        &self,
        request: TmdbListCollectionsRequest,
    ) -> RepositoryResult<TmdbListCollectionsResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_query_error() {
            return Err(RepositoryError::QueryFailed(message));
        }

        let collections: Vec<_> = guard
            .tmdb_collections
            .iter()
            .filter(|summary| {
                request
                    .import_kind
                    .is_none_or(|kind| summary.import_kind == kind)
            })
            .cloned()
            .collect();
        let (collections, page) = paginate(&collections, &request.page);
        Ok(TmdbListCollectionsResponse { collections, page })
    }

    async fn import_tmdb_collection(
        &self,
        request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse> {
        let mut guard = self.inner.write().expect("lock poisoned");
        if let Some(message) = guard.take_collection_write_error() {
            return Err(RepositoryError::CreateFailed(message));
        }

        let now = Utc::now();
        let existing_id =
            guard
                .collections
                .iter()
                .find_map(|(collection_id, record)| {
                    (record.detail.summary.source == CollectionSource::Tmdb
                        && record
                            .detail
                            .summary
                            .provenance
                            .external_id
                            .as_deref()
                            == Some(request.tmdb_id.as_str()))
                    .then_some(*collection_id)
                });

        if let Some(collection_id) = existing_id {
            if !request.refresh_existing {
                return Err(RepositoryError::CreateFailed(format!(
                    "Duplicate TMDB collection conflict: {} is already imported",
                    request.tmdb_id
                )));
            }
            let placements = guard.shelf_placements.clone();
            let record = guard.collection_record_mut(collection_id)?;
            record.detail.summary.provenance.last_refreshed_at = Some(now);
            bump_collection_version(&mut record.detail.summary);
            let imported_items = record.items.len() as u32;
            let collection = detail_with_expansions(
                record,
                &placements,
                &GetCollectionDetailRequest {
                    include_rule: true,
                    include_items_preview: true,
                    include_shelf_placements: true,
                },
            );
            return Ok(TmdbImportCollectionResponse {
                collection,
                imported_items,
                skipped_items: 0,
                warnings: Vec::new(),
            });
        }

        let tmdb_summary = guard
            .tmdb_collections
            .iter()
            .find(|summary| summary.tmdb_id == request.tmdb_id)
            .cloned();
        let title = request
            .title_override
            .clone()
            .or_else(|| {
                tmdb_summary.as_ref().map(|summary| summary.title.clone())
            })
            .unwrap_or_else(|| format!("TMDB {}", request.tmdb_id));
        let description = tmdb_summary.and_then(|summary| summary.description);
        let kind = match request.import_kind {
            TmdbCollectionImportKind::Collection => {
                CollectionKind::TmdbCollection
            }
            TmdbCollectionImportKind::List
            | TmdbCollectionImportKind::Keyword => CollectionKind::TmdbList,
        };
        let detail = collection_detail_from_create(CreateCollectionRequest {
            title,
            description,
            kind,
            source: CollectionSource::Tmdb,
            owner: request.owner,
            scope: CollectionScope::Global,
            visibility: request.visibility,
            presentation: request.presentation,
            media_scope: request.media_scope,
            duplicate_policy: request.duplicate_policy,
            artwork: CollectionArtwork::default(),
            theme: CollectionTheme::default(),
            provenance: Some(CollectionProvenance {
                source: CollectionSource::Tmdb,
                imported_from: Some("tmdb".into()),
                external_id: Some(request.tmdb_id.clone()),
                generated_by: None,
                rule_hash: None,
                last_refreshed_at: Some(now),
            }),
            rule: None,
        });
        let collection_id = detail.summary.identity.id;
        guard.collection_order.push(collection_id);
        guard.collections.insert(
            collection_id,
            CollectionRecord {
                detail: detail.clone(),
                items: Vec::new(),
            },
        );
        Ok(TmdbImportCollectionResponse {
            collection: detail,
            imported_items: 0,
            skipped_items: 0,
            warnings: Vec::new(),
        })
    }

    async fn refresh_tmdb_collection(
        &self,
        mut request: TmdbImportCollectionRequest,
    ) -> RepositoryResult<TmdbImportCollectionResponse> {
        request.refresh_existing = true;
        self.import_tmdb_collection(request).await
    }

    fn hydrate_media_references(
        &self,
        request: crate::media_references::ReferenceHydrationRequest,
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
        use crate::media_references::{
            HydratedReference, ReferenceHydrationResponse, same_authority,
        };
        use ferrex_core::player_prelude::MediaOps;
        let result = (|| {
            request.validate()?;
            let state = self.inner.read().unwrap();
            let unavailable = || {
                RepositoryError::QueryFailed(
                    "Native reference fixture is unavailable".into(),
                )
            };
            let media = state
                .media_reference_fixture
                .as_ref()
                .ok_or_else(unavailable)?;
            let authority = state
                .content_access
                .as_ref()
                .filter(|grant| {
                    grant.is_current_at(Utc::now())
                        && same_authority(grant, &request.authority)
                })
                .ok_or_else(unavailable)?;
            let items = request
                .media_ids
                .iter()
                .map(|id| {
                    let found = media.iter().find_map(|media| {
                        let library = match media {
                            Media::Movie(m) => m.library_id,
                            Media::Series(m) => m.library_id,
                            Media::Season(m) => m.library_id,
                            Media::Episode(m) => m.library_id,
                        };
                        (media.media_id() == *id
                            && authority
                                .permitted_library_ids
                                .contains(&library))
                        .then(|| (library, media.clone()))
                    });
                    HydratedReference {
                        media_id: *id,
                        library_id: found.as_ref().map(|(library, _)| *library),
                        media: found.map(|(_, media)| media),
                    }
                })
                .collect();
            let response = ReferenceHydrationResponse {
                request_id: request.request_id,
                authority: request.authority.clone(),
                items,
                session_fence: None,
            };
            request.validate_response(&response)?;
            Ok(response)
        })();
        Box::pin(std::future::ready(result))
    }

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
        let available = self.inner.read().unwrap().home_rows_fixture.is_some();
        Box::pin(std::future::ready(if available {
            Ok(crate::media_cards::CardCapabilities {
                supported: true,
                library_scoped_indices: false,
                home_row_windows: true,
                session_fence: None,
            })
        } else {
            Err(RepositoryError::QueryFailed(
                "Card capabilities are unavailable".into(),
            ))
        }))
    }

    fn resolve_media_cards(
        &self,
        request: crate::media_cards::CardSummaryRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = RepositoryResult<
                        crate::media_cards::CardSummaryResponse,
                    >,
                > + Send
                + 'static,
        >,
    > {
        let result = self
            .inner
            .read()
            .unwrap()
            .home_rows_fixture
            .as_ref()
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "Card summaries are unavailable".into(),
                )
            })
            .and_then(|fixture| fixture.cards(request));
        Box::pin(std::future::ready(result))
    }

    fn read_home_rows(
        &self,
        request: crate::home_rows::HomeRowsRequest,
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
        let result = self
            .inner
            .read()
            .unwrap()
            .home_rows_fixture
            .as_ref()
            .ok_or_else(|| {
                RepositoryError::QueryFailed("Home rows are unavailable".into())
            })
            .and_then(|fixture| fixture.read(request));
        Box::pin(std::future::ready(result))
    }

    fn all_library_indices(&self, request: ferrex_core::api::types::catalog_indices::AllLibraryIndicesRequest)
    -> std::pin::Pin<Box<dyn std::future::Future<Output=RepositoryResult<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse>> + Send + 'static>>{
        let mut response = self
            .inner
            .read()
            .unwrap()
            .all_library_indices_fixture
            .clone();
        Box::pin(async move {
            let Some(mut response) = response.take() else {
                return Err(RepositoryError::QueryFailed(
                    "No prebuilt All libraries fixture".into(),
                ));
            };
            response.request_id = request.request_id;
            Ok(response)
        })
    }

    async fn fetch_filtered_indices(
        &self,
        library_id: Uuid,
        spec: &FilterIndicesRequest,
    ) -> RepositoryResult<Vec<u32>> {
        let mut state = self.inner.write().unwrap();
        state
            .filtered_indices_requests
            .push((library_id, spec.clone()));
        Ok(state.filtered_indices_response.clone())
    }

    async fn check_setup_status(&self) -> RepositoryResult<crate::SetupStatus> {
        let guard = self.inner.read().expect("lock poisoned");
        Ok(crate::SetupStatus {
            needs_setup: guard.setup_required,
            has_admin: !guard.setup_required,
            user_count: guard.current_user.iter().count(),
            library_count: guard.libraries.len(),
            requires_setup_token: guard.setup_token_required,
            ..Default::default()
        })
    }

    async fn create_initial_admin(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        _setup_token: Option<String>,
        claim_token: Option<String>,
    ) -> RepositoryResult<(User, AuthToken)> {
        if claim_token.is_none() {
            return Err(RepositoryError::QueryFailed(
                "Claim token required in test stub".into(),
            ));
        }

        let user_id = Uuid::now_v7();
        let user = User {
            id: user_id,
            username: username.clone(),
            display_name: display_name.unwrap_or_else(|| username.clone()),
            avatar_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            last_login: Some(Utc::now()),
            is_active: true,
            email: Some("admin@example.com".into()),
            preferences: UserPreferences::default(),
        };

        let permissions = sample_permissions(user_id);

        let token = AuthToken {
            access_token: format!("admin-{}", password),
            refresh_token: format!("refresh-{}", Uuid::now_v7()),
            expires_in: 3600,
            session_id: Some(Uuid::now_v7()),
            device_session_id: Some(Uuid::now_v7()),
            user_id: Some(user_id),
            scope: SessionScope::Full,
        };

        if let Ok(mut guard) = self.inner.write() {
            guard.setup_required = false;
            guard.auth_token = Some(token.clone());
            guard.current_user = Some(user.clone());
            guard.current_permissions = Some(permissions.clone());
        }

        Ok((user, token))
    }

    async fn start_setup_claim(
        &self,
        device_name: Option<String>,
    ) -> RepositoryResult<StartClaimResponse> {
        let response = StartClaimResponse {
            claim_id: Uuid::now_v7(),
            claim_code: "123456".into(),
            expires_at: Utc::now() + Duration::minutes(5),
            lan_only: true,
        };

        if let Ok(mut guard) = self.inner.write() {
            let mut resp = response.clone();
            if let Some(name) = device_name {
                resp.claim_code = format!("{}-CLAIM", name.to_uppercase());
            }
            guard.last_claim = Some(resp.clone());
            return Ok(resp);
        }

        Ok(response)
    }

    async fn confirm_setup_claim(
        &self,
        claim_code: String,
    ) -> RepositoryResult<ConfirmClaimResponse> {
        let mut token = format!("{}-TOKEN", claim_code.to_uppercase());
        if token.is_empty() {
            token = "TEST-CLAIM".into();
        }
        Ok(ConfirmClaimResponse {
            claim_id: Uuid::now_v7(),
            claim_token: token,
            expires_at: Utc::now() + Duration::minutes(10),
        })
    }

    async fn fetch_current_user(&self) -> RepositoryResult<User> {
        self.inner
            .read()
            .expect("lock poisoned")
            .current_user
            .clone()
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "No current user available in TestApiService".into(),
                )
            })
    }

    async fn fetch_my_permissions(&self) -> RepositoryResult<UserPermissions> {
        self.inner
            .read()
            .expect("lock poisoned")
            .current_permissions
            .clone()
            .ok_or_else(|| {
                RepositoryError::QueryFailed(
                    "No permissions available in TestApiService".into(),
                )
            })
    }

    fn build_url(&self, path: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        let path = path.trim_start_matches('/');
        format!("{}/{}", base, path)
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn set_token(&self, token: Option<AuthToken>) {
        if let Ok(mut guard) = self.inner.write() {
            guard.auth_token = token;
        }
    }

    async fn get_token(&self) -> Option<AuthToken> {
        self.inner.read().expect("lock poisoned").auth_token.clone()
    }

    async fn send_film_request(
        &self,
        request: FeatureRequest,
    ) -> Option<FilmReply> {
        let mut inner = self.inner.write().expect("lock poisoned");
        inner.film_requests.push(request);
        inner.film_replies.pop_front()
    }

    async fn look_at_film(
        &self,
        _url: reqwest::Url,
        _headers: Vec<(String, String)>,
    ) -> Option<FilmReply> {
        let mut inner = self.inner.write().expect("lock poisoned");
        inner.film_looks.pop_front().flatten()
    }

    async fn measure_film(
        &self,
        _url: reqwest::Url,
        _headers: Vec<(String, String)>,
        _most: u64,
        _within: std::time::Duration,
    ) -> Option<(u64, u64)> {
        let mut inner = self.inner.write().expect("lock poisoned");
        inner.film_speeds.pop_front()
    }

    async fn fetch_playback_ticket(
        &self,
        _media_id: &str,
    ) -> RepositoryResult<crate::services::api::PlaybackTicket> {
        match self
            .inner
            .read()
            .expect("lock poisoned")
            .playback_ticket_result
            .clone()
        {
            Some(Ok(token)) => Ok(crate::services::api::PlaybackTicket {
                access_token: token,
                expires_in: 21600,
                playback_defaults: None,
            }),
            Some(Err(message)) => Err(RepositoryError::QueryFailed(message)),
            None => Err(RepositoryError::QueryFailed(
                "TestApiService::fetch_playback_ticket not implemented".into(),
            )),
        }
    }
}

fn sample_collections() -> CollectionFixtures {
    let now = Utc::now();
    let collection_id = CollectionId::new();
    let first_movie = MediaID::Movie(MovieID(Uuid::now_v7()));
    let second_movie = MediaID::Movie(MovieID(Uuid::now_v7()));
    let items = vec![
        CollectionMember {
            added_at: Some(now - Duration::minutes(10)),
            ..CollectionMember::new(first_movie, "First Sample Movie", 1)
        },
        CollectionMember {
            added_at: Some(now - Duration::minutes(5)),
            ..CollectionMember::new(second_movie, "Second Sample Movie", 2)
        },
    ];
    let detail = CollectionDetail {
        summary: CollectionSummary {
            identity: CollectionIdentity::for_id(collection_id),
            title: "Sample Collection".into(),
            description: Some(
                "A stable in-memory collection for UI tests".into(),
            ),
            kind: CollectionKind::Manual,
            source: CollectionSource::Manual,
            owner: CollectionOwner::default(),
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Private,
            presentation: CollectionPresentationMode::Shelf,
            media_scope: CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Movie],
            },
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            artwork: CollectionArtwork::default(),
            theme: CollectionTheme::default(),
            provenance: CollectionProvenance::default(),
            version: CollectionVersion {
                revision: 1,
                etag: Some(format!("collection-{}-1", collection_id)),
                ..CollectionVersion::default()
            },
            timestamps: CollectionTimestamps {
                created_at: now - Duration::days(1),
                updated_at: now,
                archived_at: None,
            },
            item_count: items.len() as u32,
            materialization: CollectionMaterializationStatus {
                state: CollectionMaterializationState::Ready,
                item_count: items.len() as u32,
                generated_at: Some(now),
                ..CollectionMaterializationStatus::default()
            },
        },
        rule: None,
        items_preview: items.clone(),
        shelf_placements: Vec::new(),
    };

    (
        HashMap::from([(collection_id, CollectionRecord { detail, items })]),
        vec![collection_id],
    )
}

fn sample_tmdb_collections() -> Vec<TmdbCollectionSummary> {
    vec![
        TmdbCollectionSummary {
            tmdb_id: "550".into(),
            title: "Sample TMDB List".into(),
            description: Some("A stable TMDB list fixture".into()),
            import_kind: TmdbCollectionImportKind::List,
            poster_path: Some("/sample-list.jpg".into()),
            item_count: 12,
        },
        TmdbCollectionSummary {
            tmdb_id: "collection-42".into(),
            title: "Sample TMDB Collection".into(),
            description: None,
            import_kind: TmdbCollectionImportKind::Collection,
            poster_path: None,
            item_count: 3,
        },
    ]
}

fn sample_library(name: &str) -> Library {
    Library {
        id: LibraryId::new(),
        name: name.into(),
        library_type: LibraryType::Movies,
        paths: vec![PathBuf::from("/var/lib/ferrex")],
        scan_interval_minutes: 120,
        last_scan: None,
        enabled: true,
        auto_scan: false,
        watch_for_changes: false,
        analyze_on_scan: false,
        max_retry_attempts: 3,
        movie_ref_batch_size: MovieReferenceBatchSize::default(),
        created_at: Utc::now() - Duration::days(1),
        updated_at: Utc::now(),
        media: None,
    }
}

fn sample_device(user_id: Uuid) -> AuthenticatedDevice {
    AuthenticatedDevice {
        id: Uuid::now_v7(),
        user_id,
        fingerprint: "test-device".into(),
        name: "Ferrex Player".into(),
        platform: Platform::Linux,
        app_version: Some("tester".into()),
        hardware_id: None,
        status: AuthDeviceStatus::Trusted,
        pin_configured: false,
        failed_attempts: 0,
        locked_until: None,
        first_authenticated_by: user_id,
        first_authenticated_at: Utc::now() - Duration::days(1),
        trusted_until: Some(Utc::now() + Duration::days(30)),
        last_seen_at: Utc::now(),
        last_activity: Utc::now(),
        auto_login_enabled: true,
        revoked_by: None,
        revoked_at: None,
        revoked_reason: None,
        created_at: Utc::now() - Duration::days(1),
        updated_at: Utc::now(),
        metadata: serde_json::json!({"source": "test"}),
    }
}

fn sample_user(username: &str) -> User {
    User {
        id: Uuid::now_v7(),
        username: username.into(),
        display_name: username.into(),
        avatar_url: None,
        created_at: Utc::now() - Duration::hours(1),
        updated_at: Utc::now(),
        last_login: Some(Utc::now()),
        is_active: true,
        email: Some(format!("{}@example.com", username)),
        preferences: UserPreferences::default(),
    }
}

fn sample_permissions(user_id: Uuid) -> UserPermissions {
    UserPermissions {
        user_id,
        roles: vec![Role {
            id: Uuid::now_v7(),
            name: "admin".into(),
            description: Some("Administrator".into()),
            is_system: true,
            created_at: Utc::now().timestamp(),
        }],
        permissions: HashMap::from([
            ("system:admin".into(), true),
            ("user:create".into(), true),
        ]),
        permission_details: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manual_create_once_lost_response_replays_without_duplicate_or_payload_retarget()
     {
        let service = TestApiService::default();
        let request = CreateManualCollectionOnceRequest {
            request_id: Uuid::new_v4(),
            collection: create_request("New destination"),
        };
        let before = service
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .len();
        service.lose_next_collection_create_response();
        assert!(
            service
                .create_manual_collection_once(request.clone())
                .await
                .is_err()
        );
        let recovered = service
            .create_manual_collection_once(request.clone())
            .await
            .unwrap();
        assert!(recovered.replayed);
        let repeated = service
            .create_manual_collection_once(request.clone())
            .await
            .unwrap();
        assert_eq!(
            recovered.collection.summary.identity.id,
            repeated.collection.summary.identity.id
        );
        let mut changed = request;
        changed.collection.title = "Different destination".into();
        assert!(
            service
                .create_manual_collection_once(changed)
                .await
                .is_err()
        );
        assert_eq!(
            service
                .list_collections(ListCollectionsRequest::default())
                .await
                .unwrap()
                .collections
                .len(),
            before + 1
        );
        assert_eq!(service.collection_create_attempts(), 4);
    }

    fn create_request(title: &str) -> CreateCollectionRequest {
        CreateCollectionRequest {
            title: title.into(),
            description: None,
            kind: CollectionKind::Manual,
            source: CollectionSource::Manual,
            owner: CollectionOwner::default(),
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Private,
            presentation: CollectionPresentationMode::Shelf,
            media_scope: CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Movie],
            },
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            artwork: CollectionArtwork::default(),
            theme: CollectionTheme::default(),
            provenance: None,
            rule: None,
        }
    }

    fn manual_item(title: &str, position: u32) -> CollectionManualAddItem {
        CollectionManualAddItem {
            media_id: MediaID::Movie(MovieID(Uuid::now_v7())),
            title_override: Some(title.into()),
            position: Some(position),
        }
    }

    #[tokio::test]
    async fn reset_library_preserves_identity_and_returns_deterministic_scan() {
        let service = TestApiService::default();
        let original = service
            .fetch_libraries()
            .await
            .expect("list libraries")
            .into_iter()
            .next()
            .expect("sample library");
        let operation_id = Uuid::now_v7();

        let result = service
            .reset_library(original.id, ResetLibraryRequest { operation_id })
            .await
            .expect("reset library");

        assert_eq!(result.library_id, original.id);
        assert_eq!(
            result.scan.as_ref().map(|scan| scan.scan_id),
            Some(operation_id)
        );
        let preserved = service
            .fetch_libraries()
            .await
            .expect("list reset libraries")
            .into_iter()
            .next()
            .expect("preserved library");
        assert_eq!(preserved.id, original.id);
        assert_eq!(preserved.analyze_on_scan, original.analyze_on_scan);
        assert_eq!(preserved.max_retry_attempts, original.max_retry_attempts);
    }

    #[tokio::test]
    async fn clear_all_data_reset_records_contract_and_clears_state() {
        let service = TestApiService::default();
        let request = ResetDatabaseRequest::clear_all_data();

        let result = service
            .reset_database(request.clone())
            .await
            .expect("clear all data should succeed");

        assert_eq!(service.last_reset_database_request(), Some(request));
        assert_eq!(result.libraries_deleted, 1);
        assert_eq!(result.users_deleted, 1);
        assert!(
            service
                .fetch_libraries()
                .await
                .expect("list libraries")
                .is_empty()
        );
        assert!(service.fetch_current_user().await.is_err());
    }

    #[tokio::test]
    async fn edit_membership_preserves_unavailable_titles_while_browse_filters_them()
     {
        let service = TestApiService::default();
        let created = service
            .create_collection(create_request("Preserved members"))
            .await
            .unwrap();
        let id = created.collection.summary.identity.id;
        use CollectionMemberAvailabilityStatus::{
            Available, Missing, Tombstoned,
        };
        for (position, status) in
            [Available, Missing, Tombstoned].into_iter().enumerate()
        {
            let mut item = CollectionMember::new(
                MediaID::Movie(MovieID(Uuid::now_v7())),
                format!("Member {position}"),
                position as u32,
            );
            item.availability.status = status;
            service.push_collection_item(id, item);
        }
        let browse = service
            .list_collection_items(id, ListCollectionItemsRequest::default())
            .await
            .unwrap();
        assert_eq!(browse.page.total, 1);
        assert_eq!(browse.items[0].availability.status, Available);
        let first = service
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: None,
                        limit: 2,
                    },
                    availability: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(first.page.total, 3);
        assert_eq!(
            first
                .items
                .iter()
                .map(|item| item.availability.status)
                .collect::<Vec<_>>(),
            vec![Available, Missing]
        );
        let rest = service
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: first.page.next_cursor,
                        limit: 2,
                    },
                    availability: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.items[0].availability.status, Tombstoned);
        let missing = service
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest {
                    availability: Some(Missing),
                    ..ListCollectionItemsRequest::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(missing.page.total, 1);
        assert_eq!(missing.items[0].availability.status, Missing);
    }

    #[tokio::test]
    async fn collection_stub_lists_details_pages_and_reorders_items() {
        let service = TestApiService::default();
        service
            .create_collection(create_request("Second Collection"))
            .await
            .expect("seed second collection");

        let first_page = service
            .list_collections(ListCollectionsRequest {
                page: CollectionPagination {
                    cursor: None,
                    limit: 1,
                },
                include_item_counts: true,
                ..ListCollectionsRequest::default()
            })
            .await
            .expect("list collections");
        assert_eq!(first_page.collections.len(), 1);
        assert_eq!(first_page.page.total, 2);
        assert_eq!(first_page.page.next_cursor.as_deref(), Some("1"));

        let collection_id = first_page.collections[0].identity.id;
        let detail = service
            .get_collection_detail(
                collection_id,
                GetCollectionDetailRequest {
                    include_rule: true,
                    include_items_preview: true,
                    include_shelf_placements: false,
                },
            )
            .await
            .expect("collection detail");
        assert_eq!(detail.collection.items_preview.len(), 2);

        let first_items_page = service
            .list_collection_items(
                collection_id,
                ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: None,
                        limit: 1,
                    },
                    availability: Some(
                        CollectionMemberAvailabilityStatus::Available,
                    ),
                },
            )
            .await
            .expect("list collection items");
        assert_eq!(first_items_page.items.len(), 1);
        assert_eq!(first_items_page.page.total, 2);

        let all_items = service
            .list_collection_items(
                collection_id,
                ListCollectionItemsRequest::default(),
            )
            .await
            .expect("all items")
            .items;
        let last_key = all_items[1].item_key.clone();
        let first_key = all_items[0].item_key.clone();
        service
            .manual_reorder_collection_items(
                collection_id,
                ManualReorderCollectionItemsRequest {
                    ordering: vec![
                        CollectionManualOrder {
                            item_key: last_key.clone(),
                            position: 1,
                        },
                        CollectionManualOrder {
                            item_key: first_key,
                            position: 2,
                        },
                    ],
                    expected_revision: Some(1),
                },
            )
            .await
            .expect("reorder items");

        let reordered = service
            .list_collection_items(
                collection_id,
                ListCollectionItemsRequest::default(),
            )
            .await
            .expect("reordered items")
            .items;
        assert_eq!(reordered[0].item_key, last_key);
    }

    #[tokio::test]
    async fn collection_stub_reports_version_and_duplicate_conflicts() {
        let service = TestApiService::default();
        let mut request = create_request("No Duplicates");
        request.duplicate_policy = CollectionDuplicatePolicy::RejectDuplicates;
        let collection = service
            .create_collection(request)
            .await
            .expect("create collection")
            .collection;
        let collection_id = collection.summary.identity.id;
        let item = manual_item("Arrival", 1);
        let media_id = item.media_id;

        service
            .manual_add_collection_items(
                collection_id,
                ManualAddCollectionItemsRequest {
                    items: vec![item],
                    duplicate_policy: None,
                    expected_revision: Some(1),
                },
            )
            .await
            .expect("add item");

        let duplicate = service
            .manual_add_collection_items(
                collection_id,
                ManualAddCollectionItemsRequest {
                    items: vec![CollectionManualAddItem {
                        media_id,
                        title_override: Some("Arrival duplicate".into()),
                        position: Some(2),
                    }],
                    duplicate_policy: None,
                    expected_revision: Some(2),
                },
            )
            .await
            .expect_err("duplicate item should fail closed");
        assert!(duplicate.to_string().contains("Duplicate collection item"));

        let stale_update = service
            .update_collection(
                collection_id,
                UpdateCollectionRequest {
                    title: Some("Stale title".into()),
                    expected_revision: Some(1),
                    ..UpdateCollectionRequest::default()
                },
            )
            .await
            .expect_err("stale revision should fail");
        assert!(stale_update.to_string().contains("version conflict"));

        let deleted = service
            .delete_collection(
                collection_id,
                DeleteCollectionRequest {
                    reason: Some("stub cleanup".into()),
                    expected_revision: Some(2),
                },
            )
            .await
            .expect("delete collection");
        assert_eq!(deleted.collection_id, collection_id);
        assert_eq!(deleted.version.revision, 3);
        let remaining = service
            .list_collections(ListCollectionsRequest::default())
            .await
            .expect("list after delete");
        assert!(
            remaining
                .collections
                .iter()
                .all(|summary| summary.identity.id != collection_id)
        );
    }

    #[tokio::test]
    async fn collection_stub_handles_rules_shelves_and_tmdb_refreshes() {
        let service = TestApiService::default();
        let sample_id = service
            .list_collections(ListCollectionsRequest::default())
            .await
            .expect("list default collections")
            .collections[0]
            .identity
            .id;

        let mut request = create_request("Dynamic Picks");
        request.kind = CollectionKind::DynamicRule;
        request.source = CollectionSource::DynamicRule;
        request.rule = Some(DynamicCollectionRule::default());
        let dynamic = service
            .create_collection(request)
            .await
            .expect("create dynamic collection")
            .collection;
        let dynamic_id = dynamic.summary.identity.id;
        let rule = dynamic.rule.clone().expect("dynamic rule");

        let validation = service
            .validate_collection_rule(ValidateCollectionRuleRequest {
                rule: rule.clone(),
            })
            .await
            .expect("validate rule");
        assert!(validation.valid);
        let preview = service
            .preview_collection_rule(PreviewCollectionRuleRequest {
                rule: rule.clone(),
                page: CollectionPagination {
                    cursor: None,
                    limit: 1,
                },
            })
            .await
            .expect("preview rule");
        assert_eq!(preview.items.len(), 1);
        assert_eq!(preview.page.total, 2);

        let refreshed = service
            .refresh_collection_rule(
                dynamic_id,
                RefreshCollectionRuleRequest {
                    force: true,
                    expected_rule_hash: validation.rule_hash,
                },
            )
            .await
            .expect("refresh rule");
        assert_eq!(
            refreshed.materialization.state,
            CollectionMaterializationState::Ready
        );

        let first = service
            .pin_shelf_placement(PinShelfPlacementRequest {
                collection_id: sample_id,
                surface: ShelfSurface::Home,
                shelf_key: "home.collections".into(),
                pinned: true,
                position: Some(1),
                presentation: None,
            })
            .await
            .expect("pin first")
            .placement;
        let second = service
            .pin_shelf_placement(PinShelfPlacementRequest {
                collection_id: dynamic_id,
                surface: ShelfSurface::Home,
                shelf_key: "home.collections".into(),
                pinned: true,
                position: Some(2),
                presentation: Some(CollectionPresentationMode::Hero),
            })
            .await
            .expect("pin second")
            .placement;
        service
            .reorder_shelf_placements(ReorderShelfPlacementsRequest {
                ordering: vec![
                    ShelfPlacementOrder {
                        placement_id: second.id,
                        position: 1,
                    },
                    ShelfPlacementOrder {
                        placement_id: first.id,
                        position: 2,
                    },
                ],
            })
            .await
            .expect("reorder shelves");
        let shelves = service
            .list_shelf_placements(ListShelfPlacementsRequest {
                surface: Some(ShelfSurface::Home),
                shelf_key: Some("home.collections".into()),
                include_unpinned: false,
            })
            .await
            .expect("list shelves");
        assert_eq!(shelves.placements[0].id, second.id);

        let tmdb_page = service
            .list_tmdb_collections(TmdbListCollectionsRequest::default())
            .await
            .expect("list tmdb collections");
        assert_eq!(tmdb_page.collections.len(), 2);

        let import_request = TmdbImportCollectionRequest {
            tmdb_id: "550".into(),
            import_kind: TmdbCollectionImportKind::List,
            title_override: None,
            owner: CollectionOwner::default(),
            visibility: CollectionVisibility::Shared,
            presentation: CollectionPresentationMode::Shelf,
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            media_scope: CollectionMediaScope::All,
            refresh_existing: false,
        };
        let imported = service
            .import_tmdb_collection(import_request.clone())
            .await
            .expect("import tmdb collection");
        assert_eq!(imported.collection.summary.source, CollectionSource::Tmdb);

        let duplicate = service
            .import_tmdb_collection(import_request.clone())
            .await
            .expect_err("duplicate tmdb import should fail");
        assert!(duplicate.to_string().contains("Duplicate TMDB collection"));

        let refreshed = service
            .refresh_tmdb_collection(import_request)
            .await
            .expect("refresh tmdb import");
        assert_eq!(
            refreshed
                .collection
                .summary
                .provenance
                .external_id
                .as_deref(),
            Some("550")
        );
    }
}
