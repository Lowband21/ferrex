use std::{
    any::type_name,
    collections::HashSet,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::api::types::MarkSystemCollectionsStaleRequest;
use crate::database::repository_ports::{
    collections::CollectionRepository,
    intelligence::IntelligenceRepository,
    library::LibraryRepository,
    media_references::{ANOTHER_LIBRARY_HAS_IT, IS_A_TRAILER, TITLE_CHANGED},
    transcripts::{
        TranscriptProcessingState, TranscriptProcessingStatusUpdate,
        TranscriptRepository,
    },
};
use crate::domain::scan::actors::image_fetch::ImageFetchActor;
use crate::domain::scan::actors::index::{
    IndexCommand, IndexerActor, IndexingChange, IndexingOutcome,
};
use crate::domain::scan::actors::metadata::{
    MediaReadyForIndex, MetadataActor, MetadataCommand,
};
use crate::domain::scan::actors::{
    analyze::{AnalysisContext, MediaAnalyzeActor, MediaAnalyzed},
    folder::{DiscoveredMedia, FolderListingPlan, FolderScanActor},
    messages::{
        FolderScanOutcome, FolderScanSummary, MediaFileDiscovered,
        ScanExclusion,
    },
};
use crate::domain::scan::orchestration::{
    context::FolderScanContext,
    correlation::CorrelationCache,
    delta::{
        FolderDeltaRepository, NoopFolderDeltaRepository,
        fingerprints_equivalent, folder_movie_identity, reconcile_direct_media,
        removed_child_prefixes,
    },
    enqueuer::PipelineEnqueuer,
    events::{ScanEvent, ScanEventBus},
    job::{
        AnalyzeScanHierarchy, DependencyKey, EnqueueRequest, EpisodeMatchJob,
        FolderScanJob, ImageFetchJob, IndexUpsertJob, JobHandle, JobId,
        JobPayload, JobPriority, MediaAnalyzeJob, MediaFingerprint,
        MetadataEnrichJob, ScanReason, SeriesResolveJob, TranscriptExtractJob,
        TranscriptExtractTrigger,
    },
    lease::JobLease,
    missing::lists_something,
    problem::{
        FileStamp, Ignored, MediaProblemLog, NoopMediaProblemLog, ProblemCode,
    },
    queue::QueueService,
    scan_cursor::{ScanCursor, ScanCursorId, ScanCursorRepository},
    series::{
        EpisodeDependencyDecision, SeriesCoordinator, SeriesDependencyReleaser,
        SeriesResolverPort,
    },
    series_state::SeriesScanStateRepository,
};
use crate::domain::scan::trailers::{FoundTrailer, Home, KnownTrailers};
use crate::error::{MediaError, Result};
use crate::infra::media::timed_text::{
    TimedTextExtractionConfig, TimedTextExtractionFailure,
    TimedTextExtractionOutcome, TimedTextExtractionRequest, TimedTextExtractor,
    TimedTextFailureKind,
};
use async_trait::async_trait;
use chrono::Utc;
use ferrex_model::{Media, MediaFile, MediaID, VideoMediaType};
use tracing::{Instrument, debug, debug_span, warn};
use uuid::Uuid;

async fn path_exists(path: impl AsRef<Path>) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

fn priority_for_reason(reason: &ScanReason) -> JobPriority {
    match reason {
        ScanReason::HotChange | ScanReason::WatcherOverflow => JobPriority::P0,
        ScanReason::UserRequested | ScanReason::BulkSeed => JobPriority::P1,
        ScanReason::MaintenanceSweep => JobPriority::P2,
    }
}

/// Outcome of dispatcher execution for a single job.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DispatchStatus {
    Success,
    Retry {
        error: String,
    },
    DeadLetter {
        error: String,
    },
    /// Nobody needs the job any more, so its follow-ups were refused.
    Cancelled,
}

impl DispatchStatus {
    pub fn needs_retry(&self) -> bool {
        matches!(self, DispatchStatus::Retry { .. })
    }
}

/// Primary contract exposed to worker loops for executing leased jobs.
#[async_trait]
pub trait JobDispatcher: Send + Sync {
    async fn dispatch(&self, lease: &JobLease) -> DispatchStatus;
}

#[derive(Clone)]
pub struct DispatcherActors {
    pub folder: Arc<dyn FolderScanActor>,
    pub analyze: Arc<dyn MediaAnalyzeActor>,
    pub metadata: Arc<dyn MetadataActor>,
    pub indexer: Arc<dyn IndexerActor>,
    pub image: Arc<dyn ImageFetchActor>,
}

impl DispatcherActors {
    pub fn new(
        folder: Arc<dyn FolderScanActor>,
        analyze: Arc<dyn MediaAnalyzeActor>,
        metadata: Arc<dyn MetadataActor>,
        indexer: Arc<dyn IndexerActor>,
        image: Arc<dyn ImageFetchActor>,
    ) -> Self {
        Self {
            folder,
            analyze,
            metadata,
            indexer,
            image,
        }
    }
}

impl fmt::Debug for DispatcherActors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DispatcherActors")
            .field("folder", &"FolderScanActor")
            .field("analyze", &"MediaAnalyzeActor")
            .field("metadata", &"MetadataActor")
            .field("indexer", &"IndexerActor")
            .field("image", &"ImageFetchActor")
            .finish()
    }
}

pub struct DefaultJobDispatcher<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    folder_flow: FolderScanFlow<Q, E, C>,
    media_pipeline_flow: MediaPipelineFlow<Q, E>,
}

impl<Q, E, C> fmt::Debug for DefaultJobDispatcher<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultJobDispatcher")
            .field("folder_flow", &self.folder_flow)
            .field("media_pipeline_flow", &self.media_pipeline_flow)
            .finish()
    }
}

impl<Q, E, C> DefaultJobDispatcher<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    pub fn new(
        queue: Arc<Q>,
        events: Arc<E>,
        cursors: Arc<C>,
        series_states: Arc<Box<dyn SeriesScanStateRepository>>,
        series_resolver: Arc<dyn SeriesResolverPort>,
        actors: DispatcherActors,
        correlations: CorrelationCache,
    ) -> Self {
        let planner = FollowUpPlanner::new();
        let follow_ups =
            FollowUpEnqueuer::new(queue, events.clone(), correlations);
        let deltas = Arc::new(NoopFolderDeltaRepository);
        let series_coordinator =
            Arc::new(SeriesCoordinator::new(series_states, series_resolver));

        Self {
            folder_flow: FolderScanFlow::new(
                events.clone(),
                cursors,
                actors.clone(),
                series_coordinator.clone(),
                deltas,
                planner,
                follow_ups.clone(),
            ),
            media_pipeline_flow: MediaPipelineFlow::new(
                events,
                actors,
                series_coordinator,
                planner,
                follow_ups,
            ),
        }
    }

    pub fn with_delta_repository(
        mut self,
        deltas: Arc<dyn FolderDeltaRepository>,
    ) -> Self {
        self.folder_flow = self.folder_flow.with_delta_repository(deltas);
        self
    }

    /// Keep what folder scans leave out and which files cannot be opened.
    pub fn with_problem_log(
        mut self,
        problems: Arc<dyn MediaProblemLog>,
    ) -> Self {
        self.folder_flow.problems = Arc::clone(&problems);
        self.media_pipeline_flow.problems = problems;
        self
    }

    /// Keep files a scan finds missing available for a grace period instead
    /// of tombstoning them at once; `MissingMediaSettler` tombstones them
    /// later. A zero grace keeps the immediate tombstone.
    pub fn with_missing_file_grace(
        mut self,
        grace: std::time::Duration,
    ) -> Self {
        self.folder_flow.defer_missing_files = !grace.is_zero();
        self
    }

    pub fn with_intelligence_repository(
        mut self,
        intelligence: Arc<dyn IntelligenceRepository>,
    ) -> Self {
        self.folder_flow = self
            .folder_flow
            .with_intelligence_repository(Arc::clone(&intelligence));
        self.media_pipeline_flow = self
            .media_pipeline_flow
            .with_intelligence_repository(intelligence);
        self
    }

    pub fn with_collection_repository(
        mut self,
        collections: Arc<dyn CollectionRepository>,
    ) -> Self {
        self.folder_flow = self
            .folder_flow
            .with_collection_repository(Arc::clone(&collections));
        self.media_pipeline_flow = self
            .media_pipeline_flow
            .with_collection_repository(collections);
        self
    }

    pub fn with_timed_text_extraction(
        mut self,
        libraries: Arc<dyn LibraryRepository>,
        transcripts: Arc<dyn TranscriptRepository>,
        config: TimedTextExtractionConfig,
    ) -> Self {
        self.media_pipeline_flow = self
            .media_pipeline_flow
            .with_timed_text_extraction(libraries, transcripts, config);
        self
    }
}

fn classify_media_error(err: MediaError) -> DispatchStatus {
    match err {
        MediaError::Cancelled(_) => DispatchStatus::Cancelled,
        // The folder went there after the job had begun. To the library of the
        // job, the file is gone.
        MediaError::Conflict(why) if why == ANOTHER_LIBRARY_HAS_IT => {
            debug!("another library has the file of a job by now");
            DispatchStatus::Success
        }
        // Somebody or its length said so after the job had begun.
        MediaError::Conflict(why) if why == IS_A_TRAILER => {
            debug!("the file of a job is a trailer by now");
            DispatchStatus::Success
        }
        MediaError::InvalidMedia(msg)
        | MediaError::NotFound(msg)
        | MediaError::Conflict(msg) => {
            warn!(error = %msg, "dead-lettering job due to terminal data/intent error");
            DispatchStatus::DeadLetter { error: msg }
        }
        MediaError::Serialization(err) => {
            let msg = err.to_string();
            warn!(error = %msg, "dead-lettering job due to serialization error");
            DispatchStatus::DeadLetter { error: msg }
        }
        MediaError::Io(err) => {
            let msg = err.to_string();
            // Treat filesystem errors as terminal by default to avoid endless retries
            // on bad paths/permissions. Admins can resolve and rescan manually.
            warn!(error = %msg, "dead-lettering job due to filesystem error");
            DispatchStatus::DeadLetter { error: msg }
        }
        MediaError::Http(err) => {
            // Network/transport errors are usually transient (DNS hiccups, socket
            // resets, timeouts, etc.). Prefer retrying and let lease/backoff do
            // the throttling rather than dead-lettering permanently.
            let msg = err.to_string();
            warn!(error = %msg, "retrying job due to HTTP client error");
            DispatchStatus::Retry { error: msg }
        }
        MediaError::HttpStatus { status, url } => {
            let msg = format!("HTTP {status} ({url})");
            if status.as_u16() == 404 {
                warn!(error = %msg, "dead-lettering job due to missing remote resource");
                DispatchStatus::DeadLetter { error: msg }
            } else if status.as_u16() == 429 || status.is_server_error() {
                warn!(error = %msg, "retrying job due to transient remote status");
                DispatchStatus::Retry { error: msg }
            } else {
                warn!(error = %msg, "dead-lettering job due to remote status");
                DispatchStatus::DeadLetter { error: msg }
            }
        }
        #[cfg(feature = "database")]
        MediaError::Database(err) => {
            let msg = err.to_string();
            warn!(error = %msg, "retrying job due to database error");
            DispatchStatus::Retry { error: msg }
        }
        MediaError::Internal(msg) => {
            let lower = msg.to_lowercase();
            let is_transient = msg == TITLE_CHANGED
                || lower.contains("timeout")
                || lower.contains("timed out")
                || lower.contains("temporar")
                || lower.contains("connection")
                || lower.contains("connect")
                || lower.contains("too many requests")
                || lower.contains("rate limit")
                || lower.contains("503")
                || lower.contains("unavailable");
            if is_transient {
                warn!(error = %msg, "retrying job due to transient internal error");
                DispatchStatus::Retry { error: msg }
            } else {
                warn!(error = %msg, "dead-lettering job due to internal error");
                DispatchStatus::DeadLetter { error: msg }
            }
        }
        other => {
            let msg = other.to_string();
            warn!(error = %msg, "dead-lettering job due to non-retryable error");
            DispatchStatus::DeadLetter { error: msg }
        }
    }
}

#[derive(Clone, Copy)]
struct FollowUpParent {
    job_id: JobId,
    correlation_id: Option<Uuid>,
}

impl From<&JobLease> for FollowUpParent {
    fn from(lease: &JobLease) -> Self {
        Self {
            job_id: lease.job.id,
            correlation_id: lease.job.correlation_id,
        }
    }
}

struct FollowUpEnqueuer<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    enqueuer: PipelineEnqueuer<Q, E>,
    queue: Arc<Q>,
}

impl<Q, E> Clone for FollowUpEnqueuer<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    fn clone(&self) -> Self {
        Self {
            enqueuer: self.enqueuer.clone(),
            queue: Arc::clone(&self.queue),
        }
    }
}

impl<Q, E> fmt::Debug for FollowUpEnqueuer<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FollowUpEnqueuer")
            .field("enqueuer", &self.enqueuer)
            .finish()
    }
}

impl<Q, E> FollowUpEnqueuer<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    fn new(
        queue: Arc<Q>,
        events: Arc<E>,
        correlations: CorrelationCache,
    ) -> Self {
        let enqueuer =
            PipelineEnqueuer::new(Arc::clone(&queue), events, correlations);

        Self { enqueuer, queue }
    }

    async fn enqueue(
        &self,
        parent: FollowUpParent,
        mut request: EnqueueRequest,
    ) -> DispatchStatus {
        request.correlation_id = parent.correlation_id;
        request.parent_job_id = Some(parent.job_id);
        match self.enqueuer.enqueue(request).await {
            Ok(_) => DispatchStatus::Success,
            Err(err) => classify_media_error(err),
        }
    }

    async fn enqueue_many(
        &self,
        parent: FollowUpParent,
        requests: Vec<EnqueueRequest>,
    ) -> DispatchStatus {
        match self.enqueue_many_with_handles(parent, requests).await {
            Ok(_) => DispatchStatus::Success,
            Err(err) => classify_media_error(err),
        }
    }

    async fn enqueue_many_with_handles(
        &self,
        parent: FollowUpParent,
        mut requests: Vec<EnqueueRequest>,
    ) -> Result<Vec<JobHandle>> {
        for request in &mut requests {
            request.correlation_id = parent.correlation_id;
            request.parent_job_id = Some(parent.job_id);
        }
        self.enqueuer.enqueue_many(requests).await
    }

    async fn release_dependency(
        &self,
        library_id: crate::types::ids::LibraryId,
        dependency_key: &DependencyKey,
    ) -> Result<()> {
        self.enqueuer
            .release_dependency(library_id, dependency_key)
            .await
            .map(|_| ())
    }

    async fn release_terminal_series_dependency(
        &self,
        library_id: crate::types::ids::LibraryId,
        series_root_path: &crate::domain::scan::orchestration::context::SeriesRootPath,
    ) -> Result<u64> {
        self.queue
            .release_terminal_series_dependency(library_id, series_root_path)
            .await
    }
}

#[async_trait]
impl<Q, E> SeriesDependencyReleaser for FollowUpEnqueuer<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    async fn release_series_root_dependency(
        &self,
        library_id: crate::types::ids::LibraryId,
        series_root_path: &crate::domain::scan::orchestration::context::SeriesRootPath,
    ) -> Result<()> {
        self.release_dependency(
            library_id,
            &DependencyKey::series_root(series_root_path),
        )
        .await
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FollowUpPlanner;

impl FollowUpPlanner {
    fn new() -> Self {
        Self
    }

    fn series_resolve_for_folder(
        &self,
        series_ctx: &crate::domain::scan::orchestration::context::SeriesFolderScanContext,
        folder_name: String,
        scan_reason: ScanReason,
    ) -> EnqueueRequest {
        let series_job = SeriesResolveJob {
            library_id: series_ctx.library_id,
            series_root_path: series_ctx.series_root_path.clone(),
            hint: None,
            folder_name,
            scan_reason,
        };
        let priority =
            priority_for_reason(&scan_reason).elevate(JobPriority::P0);
        EnqueueRequest::new(priority, JobPayload::SeriesResolve(series_job))
    }

    fn media_analyze_for_discovery(
        &self,
        media: &crate::domain::scan::actors::messages::MediaFileDiscovered,
    ) -> EnqueueRequest {
        // Elevate analyze priority so per-item pipelines advance ahead of more scans.
        // This prevents breadth-first scanning from starving downstream stages.
        let analyze_priority =
            priority_for_reason(&media.scan_reason).elevate(JobPriority::P0);

        let analyze = MediaAnalyzeJob {
            library_id: media.library_id,
            path_norm: media.path_norm.clone(),
            fingerprint: media.fingerprint.clone(),
            discovered_at: Utc::now(),
            media_id: media.media_id,
            variant: media.variant,
            hierarchy: media.hierarchy.clone(),
            node: media.node.clone(),
            scan_reason: media.scan_reason,
        };
        EnqueueRequest::new(analyze_priority, JobPayload::MediaAnalyze(analyze))
    }

    fn folder_scan_for_discovery(
        &self,
        context: &FolderScanContext,
        reason: ScanReason,
    ) -> EnqueueRequest {
        let job = FolderScanJob {
            context: context.clone(),
            scan_reason: reason,
            enqueue_time: Utc::now(),
            device_id: None,
        };
        EnqueueRequest::new(
            priority_for_reason(&reason),
            JobPayload::FolderScan(job),
        )
    }

    fn metadata_after_analysis(
        &self,
        job: &MediaAnalyzeJob,
        analyzed: &MediaAnalyzed,
    ) -> EnqueueRequest {
        let meta_job = MetadataEnrichJob {
            library_id: job.library_id,
            media_id: analyzed.media_id,
            variant: analyzed.variant,
            hierarchy: analyzed.hierarchy.clone(),
            node: analyzed.node.clone(),
            path_norm: job.path_norm.clone(),
            fingerprint: analyzed.fingerprint.clone(),
            scan_reason: job.scan_reason,
        };

        let priority = priority_for_reason(&job.scan_reason);

        // Prefer advancing metadata for already-discovered items over additional scans.
        let priority = priority.elevate(JobPriority::P0);
        EnqueueRequest::new(priority, JobPayload::MetadataEnrich(meta_job))
    }

    fn metadata_after_resolved_episode_analysis(
        &self,
        job: &MediaAnalyzeJob,
        analyzed: &MediaAnalyzed,
        hierarchy: crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
    ) -> EnqueueRequest {
        let meta_job = MetadataEnrichJob {
            library_id: job.library_id,
            media_id: analyzed.media_id,
            variant: analyzed.variant,
            hierarchy: AnalyzeScanHierarchy::Episode(hierarchy),
            node: analyzed.node.clone(),
            path_norm: job.path_norm.clone(),
            fingerprint: analyzed.fingerprint.clone(),
            scan_reason: job.scan_reason,
        };

        let priority =
            priority_for_reason(&job.scan_reason).elevate(JobPriority::P0);
        EnqueueRequest::new(priority, JobPayload::MetadataEnrich(meta_job))
    }

    fn episode_match_after_analysis(
        &self,
        job: &MediaAnalyzeJob,
        analyzed: &MediaAnalyzed,
        hierarchy: &crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
        dependency_key: DependencyKey,
    ) -> EnqueueRequest {
        let match_job = EpisodeMatchJob {
            library_id: job.library_id,
            media_id: analyzed.media_id,
            path_norm: job.path_norm.clone(),
            fingerprint: analyzed.fingerprint.clone(),
            hierarchy: hierarchy.clone(),
            node: analyzed.node.clone(),
            scan_reason: job.scan_reason,
        };

        let priority =
            priority_for_reason(&job.scan_reason).elevate(JobPriority::P0);
        EnqueueRequest::new(priority, JobPayload::EpisodeMatch(match_job))
            .with_dependency(dependency_key)
    }

    fn index_for_ready(
        &self,
        source_library_id: crate::types::ids::LibraryId,
        ready: &MediaReadyForIndex,
    ) -> EnqueueRequest {
        let index_job = IndexUpsertJob {
            library_id: ready.library_id,
            media_id: ready.media_id,
            variant: ready.variant,
            hierarchy: ready.hierarchy.clone(),
            node: ready.node.clone(),
            path_norm: ready.analyzed.path_norm.clone(),
            idempotency_key: format!(
                "index:{}:{}",
                source_library_id, ready.analyzed.path_norm
            ),
            change: IndexingChange::Created,
        };

        // Bias index upserts to complete the item flow promptly.
        EnqueueRequest::new(JobPriority::P0, JobPayload::IndexUpsert(index_job))
    }

    fn transcript_after_index(
        &self,
        job: &IndexUpsertJob,
        media_file: &MediaFile,
        trigger: TranscriptExtractTrigger,
        correlation_id: Option<Uuid>,
    ) -> EnqueueRequest {
        let transcript_job = TranscriptExtractJob {
            library_id: job.library_id,
            media_id: job.media_id,
            variant: job.variant,
            media_file_id: media_file.id,
            path_norm: media_file.path.to_string_lossy().to_string(),
            trigger,
        };

        let priority = match trigger {
            TranscriptExtractTrigger::ExplicitRefresh => JobPriority::P1,
            TranscriptExtractTrigger::IndexUpsert => JobPriority::P2,
        };
        let mut request = EnqueueRequest::new(
            priority,
            JobPayload::TranscriptExtract(transcript_job),
        );
        request.correlation_id = correlation_id;
        request
    }

    fn image_fetches_for_ready(
        &self,
        ready: &MediaReadyForIndex,
    ) -> Vec<EnqueueRequest> {
        ready
            .image_jobs
            .iter()
            .map(|fetch_job| {
                EnqueueRequest::new(
                    fetch_job.priority_hint.job_priority(),
                    JobPayload::ImageFetch(fetch_job.clone()),
                )
            })
            .collect()
    }

    fn metadata_after_episode_match(
        &self,
        job: &EpisodeMatchJob,
        hierarchy: crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
    ) -> EnqueueRequest {
        let meta_job = MetadataEnrichJob {
            library_id: job.library_id,
            media_id: job.media_id,
            variant: VideoMediaType::Episode,
            hierarchy: AnalyzeScanHierarchy::Episode(hierarchy),
            node: job.node.clone(),
            path_norm: job.path_norm.clone(),
            fingerprint: job.fingerprint.clone(),
            scan_reason: job.scan_reason,
        };

        let priority =
            priority_for_reason(&job.scan_reason).elevate(JobPriority::P0);
        EnqueueRequest::new(priority, JobPayload::MetadataEnrich(meta_job))
    }
}

/// The work that follows once a title is stored: its pictures, and telling
/// everybody about it.
pub fn work_after(ready: &MediaReadyForIndex) -> Vec<EnqueueRequest> {
    let planner = FollowUpPlanner::new();
    let mut work = planner.image_fetches_for_ready(ready);
    work.push(planner.index_for_ready(ready.library_id, ready));
    work
}

struct FolderScanFlow<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    events: Arc<E>,
    cursors: Arc<C>,
    actors: DispatcherActors,
    series_coordinator: Arc<SeriesCoordinator>,
    deltas: Arc<dyn FolderDeltaRepository>,
    intelligence: Option<Arc<dyn IntelligenceRepository>>,
    collections: Option<Arc<dyn CollectionRepository>>,
    problems: Arc<dyn MediaProblemLog>,
    /// Mark missing files instead of tombstoning them (grace period).
    defer_missing_files: bool,
    planner: FollowUpPlanner,
    follow_ups: FollowUpEnqueuer<Q, E>,
}

impl<Q, E, C> fmt::Debug for FolderScanFlow<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderScanFlow")
            .field("events", &type_name::<E>())
            .field("cursors", &type_name::<C>())
            .field("actors", &self.actors)
            .field("series_coordinator", &self.series_coordinator)
            .field("deltas", &"FolderDeltaRepository")
            .field("intelligence", &self.intelligence.is_some())
            .field("collections", &self.collections.is_some())
            .field("defer_missing_files", &self.defer_missing_files)
            .field("planner", &self.planner)
            .field("follow_ups", &self.follow_ups)
            .finish()
    }
}

impl<Q, E, C> FolderScanFlow<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    fn new(
        events: Arc<E>,
        cursors: Arc<C>,
        actors: DispatcherActors,
        series_coordinator: Arc<SeriesCoordinator>,
        deltas: Arc<dyn FolderDeltaRepository>,
        planner: FollowUpPlanner,
        follow_ups: FollowUpEnqueuer<Q, E>,
    ) -> Self {
        Self {
            events,
            cursors,
            actors,
            series_coordinator,
            deltas,
            intelligence: None,
            collections: None,
            problems: Arc::new(NoopMediaProblemLog),
            defer_missing_files: false,
            planner,
            follow_ups,
        }
    }

    fn with_delta_repository(
        mut self,
        deltas: Arc<dyn FolderDeltaRepository>,
    ) -> Self {
        self.deltas = deltas;
        self
    }

    fn with_intelligence_repository(
        mut self,
        intelligence: Arc<dyn IntelligenceRepository>,
    ) -> Self {
        self.intelligence = Some(intelligence);
        self
    }

    fn with_collection_repository(
        mut self,
        collections: Arc<dyn CollectionRepository>,
    ) -> Self {
        self.collections = Some(collections);
        self
    }

    async fn mark_system_discovery_catalog_stale(
        &self,
        library_id: crate::types::ids::LibraryId,
    ) -> Result<()> {
        if let Some(collections) = &self.collections {
            collections
                .mark_system_collections_stale(
                    MarkSystemCollectionsStaleRequest::catalog(Some(
                        library_id,
                    )),
                )
                .await?;
        }
        Ok(())
    }

    /// A file of a title has left. Searches still find the title if it is in
    /// another file as well.
    async fn refresh_intelligence_read_model(
        &self,
        library_id: crate::types::ids::LibraryId,
        media_id: MediaID,
    ) -> Result<()> {
        if let Some(intelligence) = &self.intelligence {
            intelligence
                .refresh_media_read_model(library_id, media_id, None)
                .await?;
        }
        Ok(())
    }

    async fn cleanup_deleted_prefixes(
        &self,
        library_id: crate::types::ids::LibraryId,
        prefixes: Vec<String>,
        reason: &str,
    ) -> DispatchStatus {
        if prefixes.is_empty() {
            return DispatchStatus::Success;
        }

        if self.defer_missing_files {
            // A renamed or recreated folder is common during upgrades; its
            // files stay listed until the grace period ends.
            if let Err(err) = self
                .deltas
                .mark_missing_by_prefixes(library_id, prefixes.clone())
                .await
            {
                return classify_media_error(err);
            }
        } else {
            let affected_media = match self
                .deltas
                .list_media_by_prefixes(library_id, prefixes.clone())
                .await
            {
                Ok(media) => media,
                Err(err) => return classify_media_error(err),
            };

            if let Err(err) = self
                .deltas
                .mark_unavailable_by_prefixes(
                    library_id,
                    prefixes.clone(),
                    reason,
                )
                .await
            {
                return classify_media_error(err);
            }
            for media_id in affected_media {
                if let Err(err) = self
                    .refresh_intelligence_read_model(library_id, media_id)
                    .await
                {
                    return classify_media_error(err);
                }
            }
            if let Err(err) =
                self.mark_system_discovery_catalog_stale(library_id).await
            {
                return classify_media_error(err);
            }
        }
        if let Err(err) = self
            .deltas
            .delete_folder_inventory_by_prefixes(library_id, prefixes.clone())
            .await
        {
            return classify_media_error(err);
        }
        if let Err(err) = self
            .cursors
            .delete_by_path_prefixes(library_id, prefixes.clone())
            .await
        {
            return classify_media_error(err);
        }
        if let Err(err) = self.problems.forget_paths(library_id, prefixes).await
        {
            return classify_media_error(err);
        }

        DispatchStatus::Success
    }

    /// What the listing of a folder says about the files that did not make it
    /// into the library.
    async fn report_problems(
        &self,
        lease: &JobLease,
        context: &FolderScanContext,
        plan: &FolderListingPlan,
        summary: &FolderScanSummary,
        known: HashSet<String>,
    ) -> Result<()> {
        let mut gone = Vec::new();
        for path in known {
            if matches!(tokio::fs::try_exists(&path).await, Ok(false)) {
                gone.push(path);
            }
        }
        self.problems
            .forget_paths(context.library_id(), gone)
            .await?;

        let folder = context.folder_path_norm();
        let left_out = &summary.excluded_paths;
        let nothing_fits = plan.nothing_fits();
        let is_lost = |reason: &ScanExclusion| {
            matches!(
                reason,
                ScanExclusion::MisplacedFolder
                    | ScanExclusion::FolderWithoutSeason
            )
        };
        let mut found: Vec<_> = left_out
            .iter()
            // If all videos are in folders below this one, it is this one that
            // is in the wrong place, and not each of them.
            .filter(|(_, reason)| !(nothing_fits && is_lost(reason)))
            .filter_map(|(path, reason)| {
                let code = match reason {
                    ScanExclusion::Unreadable if path == folder => {
                        ProblemCode::FolderUnreadable
                    }
                    _ => ProblemCode::of_exclusion(*reason)?,
                };
                Some((path.clone(), code))
            })
            .collect();
        // The folder of a library holds folders. Every other one should hold
        // videos, or seasons with videos.
        let mut reasons = left_out.iter().map(|(_, reason)| reason);
        if !matches!(context, FolderScanContext::MovieLibraryRoot(_))
            && nothing_fits
            && plan.total_entries > 0
            && (left_out.is_empty() && plan.trailers.is_empty()
                || reasons.any(is_lost))
        {
            found.push((folder.to_string(), ProblemCode::FolderWithoutVideo));
        }
        self.problems.report(lease, found).await
    }

    /// Whether this folder never got the title of a series and somebody said
    /// that it does not matter.
    async fn is_unwanted(
        &self,
        context: &FolderScanContext,
        ignored: &Ignored,
    ) -> Result<bool> {
        let FolderScanContext::Series(series) = context else {
            return Ok(false);
        };
        let root = &series.series_root_path;
        let ignored = ignored.get(root.as_str());
        if ignored.is_none_or(|ignored| ignored.has_title) {
            return Ok(false);
        }
        let coordinator = &self.series_coordinator;
        Ok(!coordinator.is_resolved(series.library_id, root).await?)
    }

    /// Files without a title that somebody ignored are left alone for as long
    /// as they stay as they were.
    async fn leave_out_ignored(
        &self,
        context: &FolderScanContext,
        files: Vec<MediaFileDiscovered>,
        ignored: &Ignored,
    ) -> Result<Vec<MediaFileDiscovered>> {
        let mut changed = Vec::new();
        let mut wanted = Vec::with_capacity(files.len());
        for file in files {
            if let Some(ignored) = ignored.get(&file.path_norm) {
                let now = FileStamp::from(&file.fingerprint);
                if ignored.stamp.is_some_and(|was| was != now) {
                    changed.push(file.path_norm.clone());
                } else if !ignored.has_title {
                    continue;
                }
            }
            wanted.push(file);
        }
        self.problems
            .notice_again(context.library_id(), changed)
            .await?;
        Ok(wanted)
    }

    /// Whether a file is no longer where its library had it: it is gone from
    /// there, or somebody has taken its folder out of the library. That one can
    /// still be there, on the old disk.
    async fn has_left(
        &self,
        library_id: crate::types::ids::LibraryId,
        path: &Path,
    ) -> Result<bool> {
        if !path_exists(path).await {
            return Ok(true);
        }
        for folder in self.deltas.library_folders(library_id).await? {
            // Files have the name that a link leads to. Nobody knows it while
            // the disk is away.
            let real = tokio::fs::canonicalize(&folder).await;
            if path.starts_with(&folder)
                || real.map_or(true, |real| path.starts_with(real))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Keeps the trailers of a folder beside its films or episodes. Returns the
    /// files that are none.
    async fn keep_trailers(
        &self,
        context: &FolderScanContext,
        plan: &FolderListingPlan,
        known: &KnownTrailers,
        discovered: Vec<MediaFileDiscovered>,
    ) -> Result<Vec<MediaFileDiscovered>> {
        let library_id = context.library_id();
        let folder = context.folder_path_norm();
        let (mut trailers, mut others) = (plan.trailers.clone(), Vec::new());
        for media in discovered {
            let stamp = FileStamp::from(&media.fingerprint);
            let known = known.trailers.get(&media.path_norm);
            match known.filter(|known| known.is(stamp)) {
                Some(known) => trailers.push(FoundTrailer {
                    path: media.path_norm,
                    stamp,
                    beside: None,
                    film: known.film,
                }),
                None => others.push(media),
            }
        }
        let films = others.iter().map(|media| Path::new(&media.path_norm));
        let own = Home::of(context).own_folder(films);
        let own = own.map(|folder| folder.to_string_lossy().into_owned());
        for trailer in &mut trailers[plan.trailers.len()..] {
            trailer.beside.clone_from(&own);
        }
        let were = self
            .deltas
            .keep_trailers(library_id, folder, &trailers)
            .await?;
        for media_id in &were {
            self.refresh_intelligence_read_model(library_id, *media_id)
                .await?;
        }
        if !were.is_empty() {
            self.mark_system_discovery_catalog_stale(library_id).await?;
        }
        Ok(others)
    }

    async fn reconcile_folder_delta(
        &self,
        context: &FolderScanContext,
        plan: &crate::domain::scan::actors::folder::FolderListingPlan,
        discovered: Vec<
            crate::domain::scan::actors::messages::MediaFileDiscovered,
        >,
        look_again_at: Vec<MediaFileDiscovered>,
        children: &[FolderScanContext],
    ) -> std::result::Result<
        Vec<crate::domain::scan::actors::messages::MediaFileDiscovered>,
        DispatchStatus,
    > {
        let library_id = context.library_id();
        let folder_path = context.folder_path_norm().to_string();

        let stored = self
            .deltas
            .list_media_directly_under(library_id, &folder_path)
            .await
            .map_err(classify_media_error)?;
        // Reconcile the cheap ordering evidence only for files which do
        // not need a probe. A display edit never reassigns their watch keys.
        let mut evidence = std::collections::HashMap::new();
        if plan.anime_profile {
            for media in &discovered {
                if let AnalyzeScanHierarchy::Episode(episode) = &media.hierarchy
                    && let super::context::EpisodeLink::Hint(hint) =
                        &episode.episode
                    && let Some(tags) =
                        hint.sidecar.as_ref().and_then(|s| s.anime.as_deref())
                {
                    evidence.insert(media.path_norm.clone(), tags.clone());
                }
            }
        }
        let mut delta = reconcile_direct_media(stored, discovered);
        delta.look_again_at(look_again_at);
        if plan.anime_profile
            && matches!(
                context,
                FolderScanContext::Movie(_)
                    | FolderScanContext::MovieLibraryRoot(_)
            )
            && !delta.unchanged.is_empty()
        {
            let files = delta
                .unchanged
                .iter()
                .map(|file| file.path_norm.clone())
                .collect::<Vec<_>>();
            self.actors
                .folder
                .refresh_film_names(library_id, &files)
                .await
                .map_err(classify_media_error)?;
        }
        if !evidence.is_empty() {
            let refresh = delta
                .unchanged
                .iter()
                .filter_map(|file| {
                    evidence.remove(&file.path_norm).map(|tags| (file.id, tags))
                })
                .collect::<Vec<_>>();
            if !refresh.is_empty() {
                self.actors
                    .folder
                    .refresh_profile(library_id, &refresh)
                    .await
                    .map_err(classify_media_error)?;
            }
        }
        // A new file in a dedicated movie folder whose movie's current file
        // is gone from the listing (deleted now, or tombstoned earlier) is
        // that movie's replacement. A file added beside a present movie file
        // is identified by its own name: it may be a different film.
        let folder_movie = matches!(context, FolderScanContext::Movie(_))
            .then(|| folder_movie_identity(&delta.removals))
            .flatten();

        for move_delta in &delta.moves {
            self.deltas
                .move_media_by_path(
                    library_id,
                    &move_delta.old_path_norm,
                    &move_delta.new_path_norm,
                    &move_delta.fingerprint,
                )
                .await
                .map_err(classify_media_error)?;
        }

        let mut additions_requiring_pipeline = Vec::new();
        for mut media in delta.additions.into_iter() {
            let path = Path::new(&media.path_norm);
            let place = path.strip_prefix(context.library_root_path());
            let place = place.unwrap_or(path);
            let candidates = self
                .deltas
                .find_available_media_by_fingerprint(
                    library_id,
                    &media.fingerprint,
                    &media.path_norm,
                    &place.to_string_lossy(),
                )
                .await
                .map_err(classify_media_error)?;

            let mut left = Vec::new();
            for candidate in candidates {
                let was_at = Path::new(&candidate.path_norm);
                let is_this = was_at.ends_with(place)
                    || fingerprints_equivalent(
                        &candidate.fingerprint,
                        &media.fingerprint,
                    );
                if is_this
                    && self
                        .has_left(library_id, was_at)
                        .await
                        .map_err(classify_media_error)?
                {
                    left.push(candidate);
                }
            }

            if let [candidate] = left.as_slice() {
                self.deltas
                    .move_media_by_path(
                        library_id,
                        &candidate.path_norm,
                        &media.path_norm,
                        &media.fingerprint,
                    )
                    .await
                    .map_err(classify_media_error)?;
                continue;
            }

            if let Some(movie_id) = folder_movie
                && matches!(media.media_id, MediaID::Movie(_))
            {
                debug!(
                    path = %media.path_norm,
                    movie_id = %movie_id.0,
                    "new file in a movie folder keeps the folder's movie"
                );
                media.media_id = MediaID::Movie(movie_id);
            }
            additions_requiring_pipeline.push(media);
        }
        delta.additions = additions_requiring_pipeline;

        // Files back at their stored path within the grace period.
        let returned: Vec<String> = delta
            .unchanged
            .iter()
            .filter(|media| media.is_missing)
            .map(|media| media.path_norm.clone())
            .collect();
        if !returned.is_empty() {
            self.deltas
                .clear_missing_by_paths(library_id, returned)
                .await
                .map_err(classify_media_error)?;
        }

        // Rows tombstoned by an earlier scan are listed as removals again on
        // every changed listing; only newly missing files change the catalog.
        let newly_missing: Vec<_> = delta
            .removals
            .iter()
            .filter(|media| media.is_available)
            .collect();
        if self.defer_missing_files {
            let missing_paths: Vec<String> = newly_missing
                .iter()
                .map(|media| media.path_norm.clone())
                .collect();
            if !missing_paths.is_empty() {
                self.deltas
                    .mark_missing_by_paths(library_id, missing_paths)
                    .await
                    .map_err(classify_media_error)?;
            }
        } else if !newly_missing.is_empty() {
            let removed_paths = newly_missing
                .iter()
                .map(|media| media.path_norm.clone())
                .collect();
            self.deltas
                .mark_unavailable_by_paths(
                    library_id,
                    removed_paths,
                    "folder_delta_file_missing",
                )
                .await
                .map_err(classify_media_error)?;
            for removed in &newly_missing {
                // A movie already re-pointed at its replacement is unchanged.
                if matches!(removed.media_id, MediaID::Movie(_))
                    && removed.current_file_of_movie.is_none()
                {
                    continue;
                }
                self.refresh_intelligence_read_model(
                    library_id,
                    removed.media_id,
                )
                .await
                .map_err(classify_media_error)?;
            }
            self.mark_system_discovery_catalog_stale(library_id)
                .await
                .map_err(classify_media_error)?;
        }

        // Movie directory jobs are planned independently. This job owns only
        // the files directly in the movie library root.
        if matches!(context, FolderScanContext::MovieLibraryRoot(_)) {
            return Ok(delta.media_requiring_pipeline());
        }

        let known_cursor_paths = self
            .cursors
            .list_by_library(library_id)
            .await
            .map_err(classify_media_error)?
            .into_iter()
            .map(|cursor| cursor.folder_path_norm);
        let current_child_paths = children
            .iter()
            .map(|child| child.folder_path_norm().to_string());
        let removed_prefixes = removed_child_prefixes(
            &folder_path,
            current_child_paths,
            known_cursor_paths,
        );
        if !removed_prefixes.is_empty() {
            match self
                .cleanup_deleted_prefixes(
                    library_id,
                    removed_prefixes,
                    "folder_delta_child_folder_missing",
                )
                .await
            {
                DispatchStatus::Success => {}
                status => return Err(status),
            }
        }

        let _ = plan;
        Ok(delta.media_requiring_pipeline())
    }

    /// Report what a folder scan came to, first where it lasts.
    async fn publish_summary(
        &self,
        lease: &JobLease,
        summary: &FolderScanSummary,
    ) -> Result<()> {
        debug!(
            outcome = summary.outcome.as_str(),
            path = %summary.context.folder_path_norm(),
            "emitting folder scan completion"
        );
        self.follow_ups
            .queue
            .record_folder_result(lease, &summary.into())
            .await?;
        self.events
            .publish_scan_event(ScanEvent::FolderScanCompleted(summary.clone()))
            .await
    }

    async fn handle_missing_folder(
        &self,
        lease: &JobLease,
        context: &FolderScanContext,
        plan: &crate::domain::scan::actors::folder::FolderListingPlan,
    ) -> DispatchStatus {
        let summary = match self.actors.folder.finalize(context, plan, &[], &[])
        {
            Ok(summary) => summary,
            Err(err) => return classify_media_error(err),
        };

        if let Err(err) = self.publish_summary(lease, &summary).await {
            return classify_media_error(err);
        }

        // An unavailable library mount must not tombstone its entire catalog,
        // nor make the next scan read everything again.
        if matches!(context, FolderScanContext::MovieLibraryRoot(_))
            || !lists_something(context.library_root_path()).await
        {
            return DispatchStatus::Success;
        }
        self.cleanup_deleted_prefixes(
            context.library_id(),
            vec![context.folder_path_norm().to_string()],
            "folder_delta_folder_missing",
        )
        .await
    }

    async fn dispatch(
        &self,
        lease: &JobLease,
        job: &FolderScanJob,
    ) -> DispatchStatus {
        let context = job.context.clone();
        let span = debug_span!(
            "\nfolder_scan",
            job_id = %lease.job.id.0,
            library = %context.library_id(),
            path = %context.folder_path_norm()
        );
        async {
            let mut plan = match self.actors.folder.plan_listing(job).await {
                Ok(plan) => plan,
                Err(err) => return classify_media_error(err),
            };

            if plan.folder_missing {
                return self
                    .handle_missing_folder(lease, &context, &plan)
                    .await;
            }

            // Check cursor to short-circuit unchanged listings
            let cursor_id = ScanCursorId::new(
                context.library_id(),
                &vec![PathBuf::from(context.folder_path_norm())],
            );
            let mut had_cursor = false;
            let mut listing_unchanged = false;
            let mut last_modified_at = None;
            match self.cursors.get(&cursor_id).await {
                Ok(Some(existing)) => {
                    had_cursor = true;
                    if existing.listing_hash == plan.generated_listing_hash {
                        listing_unchanged = true;
                        last_modified_at = existing.last_modified_at;
                    }
                }
                Ok(None) => {}
                Err(err) => return classify_media_error(err),
            }

            // A series root lists only its season directories, whose name,
            // size and mtime stay the same when an episode inside is
            // rewritten in place or keeps growing after a mid-copy flush.
            // Watcher events and explicit library scans start at the series
            // root. A file or inherited ignore rule can change below an
            // unchanged root listing, so let each season check its cursor.
            // In the same way a video can come into an unknown folder.
            let look_below =
                (matches!(context, FolderScanContext::Series(_))
                    || !plan.directories.is_empty()
                    || !plan.unknown_folders.is_empty())
                    && matches!(
                        job.scan_reason,
                        ScanReason::HotChange
                            | ScanReason::WatcherOverflow
                            | ScanReason::BulkSeed
                            | ScanReason::UserRequested
                    );

            // The files with a problem are part of an unchanged listing too.
            // Whoever starts a scan wants them tried again.
            let explicit = matches!(
                job.scan_reason,
                ScanReason::BulkSeed | ScanReason::UserRequested
            );
            let troubled = if explicit || !listing_unchanged {
                match self
                    .problems
                    .open_in_folder(
                        context.library_id(),
                        context.folder_path_norm(),
                    )
                    .await
                {
                    Ok(paths) => paths,
                    Err(err) => return classify_media_error(err),
                }
            } else {
                HashSet::new()
            };

            let nothing_new = listing_unchanged
                && !look_below
                && troubled.is_empty();
            let ignored = if nothing_new {
                Ignored::new()
            } else {
                match self
                    .problems
                    .ignored_in_folder(
                        context.library_id(),
                        context.folder_path_norm(),
                    )
                    .await
                {
                    Ok(ignored) => ignored,
                    Err(err) => return classify_media_error(err),
                }
            };
            let unwanted = match self.is_unwanted(&context, &ignored).await {
                Ok(unwanted) => unwanted,
                Err(err) => return classify_media_error(err),
            };

            if nothing_new || unwanted {
                debug!("listing hash unchanged, refreshing cursor + emitting completion");

                // Even when we short-circuit, we still emit `FolderScanCompleted` so
                // downstream consumers (scan progress, bundle finalization trackers, etc.)
                // can treat this folder scan as a completed unit of work.
                //
                // We intentionally do *not* discover media, publish FolderDiscovered,
                // or enqueue series/analyze/metadata/index follow-ups here. An unchanged
                // listing only refreshes the cursor timestamp and emits folder completion
                // for progress accounting. Explicit and watcher scans of a
                // series root take the changed path to reach the seasons.
                let mut summary = match self.actors.folder.finalize(
                    &context,
                    &plan,
                    &[],
                    &[],
                ) {
                    Ok(summary) => summary,
                    Err(err) => return classify_media_error(err),
                };
                summary.outcome = FolderScanOutcome::UnchangedCursor;

                if let Err(err) = self.publish_summary(lease, &summary).await {
                    return classify_media_error(err);
                }

                let cursor = ScanCursor {
                    id: cursor_id,
                    folder_path_norm: context.folder_path_norm().to_string(),
                    listing_hash: plan.generated_listing_hash.clone(),
                    entry_count: plan.directories.len()
                        + plan.media_files.len()
                        + plan.ancillary_files.len(),
                    last_scan_at: Utc::now(),
                    last_modified_at,
                    device_id: job.device_id.clone(),
                };
                if let Err(err) = self.cursors.upsert(cursor).await {
                    return classify_media_error(err);
                }

                return DispatchStatus::Success;
            }

            let known = match self
                .deltas
                .known_trailers(
                    context.library_id(),
                    context.folder_path_norm(),
                )
                .await
            {
                Ok(known) => known,
                Err(err) => return classify_media_error(err),
            };
            // What somebody chose a film for is one, whatever it is called.
            let films: Vec<_> = plan
                .trailers
                .extract_if(.., |one| known.films.contains(&one.path))
                .map(|film| PathBuf::from(film.path))
                .collect();
            plan.media_files.extend(films);
            let DiscoveredMedia {
                files: discovered,
                excluded_paths: left_out,
            } = match self.actors.folder.sort_media(&plan, job).await {
                Ok(media) => media,
                Err(err) => return classify_media_error(err),
            };
            let discovered = match self
                .keep_trailers(&context, &plan, &known, discovered)
                .await
            {
                Ok(discovered) => discovered,
                Err(err) => return classify_media_error(err),
            };
            let look_again_at = if explicit {
                discovered
                    .iter()
                    .filter(|media| troubled.contains(&media.path_norm))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            let children = match self
                .actors
                .folder
                .derive_child_contexts(&plan, job)
                .await
            {
                Ok(children) => children,
                Err(err) => return classify_media_error(err),
            };

            let discovered = match self
                .reconcile_folder_delta(
                    &context,
                    &plan,
                    discovered,
                    look_again_at,
                    &children,
                )
                .await
            {
                Ok(discovered) => discovered,
                Err(status) => return status,
            };

            let discovered = match self
                .leave_out_ignored(&context, discovered, &ignored)
                .await
            {
                Ok(discovered) => discovered,
                Err(err) => return classify_media_error(err),
            };

            let mut summary = match self.actors.folder.finalize(
                &context,
                &plan,
                &discovered,
                &children,
            ) {
                Ok(summary) => summary,
                Err(err) => return classify_media_error(err),
            };
            if had_cursor {
                summary.outcome = FolderScanOutcome::Changed;
            }
            summary.excluded_paths.extend(left_out);
            if let Err(err) = self
                .report_problems(lease, &context, &plan, &summary, troubled)
                .await
            {
                return classify_media_error(err);
            }

            if let FolderScanContext::Series(series_ctx) = &context
                && (!discovered.is_empty() || !children.is_empty())
            {
                let folder_name = std::path::Path::new(
                    series_ctx.series_root_path.as_str(),
                )
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.to_string())
                .unwrap_or_else(|| {
                    series_ctx.series_root_path.as_str().to_string()
                });

                let discovery = match self
                    .series_coordinator
                    .record_root_discovery(
                        series_ctx.library_id,
                        series_ctx.series_root_path.clone(),
                        None,
                    )
                    .await
                {
                    Ok(discovery) => discovery,
                    Err(err) => return classify_media_error(err),
                };

                if discovery.should_enqueue_resolution() {
                    let req = self.planner.series_resolve_for_folder(
                        series_ctx,
                        folder_name,
                        job.scan_reason,
                    );
                    match self
                        .follow_ups
                        .enqueue(lease.into(), req)
                        .await
                    {
                        DispatchStatus::Success => {}
                        status => return status,
                    }
                }
            }

            let mut discovered_events =
                Vec::with_capacity(discovered.len());
            let mut followup_errors: Vec<String> = Vec::new();
            for media in &discovered {
                if let Err(err) = self
                    .events
                    .publish_scan_event(ScanEvent::MediaFileDiscovered(
                        Box::new(media.clone()),
                    ))
                    .await
                {
                    // Continue discovering other items; collect error for admin visibility.
                    tracing::warn!(
                        target: "scan::dispatch",
                        error = %err,
                        path = %media.path_norm,
                        "failed to publish MediaFileDiscovered; continuing"
                    );
                    followup_errors.push(format!(
                        "discover_event_failed:{}",
                        media.path_norm
                    ));
                    continue;
                }
                discovered_events.push(media.clone());

                let req = self.planner.media_analyze_for_discovery(media);
                match self
                    .follow_ups
                    .enqueue(lease.into(), req)
                    .await
                {
                    DispatchStatus::Success => {}
                    DispatchStatus::Retry { error } => {
                        tracing::warn!(
                            target: "scan::dispatch",
                            error = %error,
                            path = %media.path_norm,
                            "enqueue MediaAnalyze scheduled for retry; continuing"
                        );
                        followup_errors.push(format!(
                            "analyze_enqueue_retry:{}",
                            media.path_norm
                        ));
                    }
                    DispatchStatus::DeadLetter { error } => {
                        tracing::warn!(
                            target: "scan::dispatch",
                            error = %error,
                            path = %media.path_norm,
                            "enqueue MediaAnalyze dead-lettered; continuing"
                        );
                        followup_errors.push(format!(
                            "analyze_enqueue_deadletter:{}",
                            media.path_norm
                        ));
                    }
                    DispatchStatus::Cancelled => {
                        return DispatchStatus::Cancelled;
                    }
                }
            }

            if let Err(err) = self.publish_summary(lease, &summary).await {
                return classify_media_error(err);
            }

            // Make every child durable before publishing the observational
            // discovery events. The scan-event broadcast channel is bounded,
            // so it cannot be the ownership boundary for executable work.
            let child_requests = children
                .iter()
                .map(|child| {
                    self.planner
                        .folder_scan_for_discovery(child, job.scan_reason)
                })
                .collect();
            let child_handles = match self
                .follow_ups
                .enqueue_many_with_handles(
                    lease.into(),
                    child_requests,
                )
                .await
            {
                Ok(handles) => handles,
                Err(err) => return classify_media_error(err),
            };

            for (child, handle) in children.iter().zip(child_handles) {
                let durable_job_id = handle.merged_into.unwrap_or(handle.job_id);
                if let Err(err) = self
                    .events
                    .publish_scan_event(ScanEvent::FolderDiscovered {
                        context: Box::new(child.clone()),
                        reason: job.scan_reason,
                        correlation_id: lease.job.correlation_id,
                        durable_job_id: Some(durable_job_id),
                    })
                    .await
                {
                    tracing::warn!(
                        target: "scan::dispatch",
                        error = %err,
                        path = %child.folder_path_norm(),
                        "failed to publish FolderDiscovered; continuing"
                    );
                    followup_errors.push(format!(
                        "folder_discovered_publish_failed:{}",
                        child.folder_path_norm()
                    ));
                }
            }

            // Only remember the listing once every discovered file reached
            // the pipeline. A matching hash short-circuits later scans before
            // discovery, so a file whose follow-up failed would never be
            // retried; an empty hash never matches and keeps the folder
            // rescannable while the cursor still tracks its children.
            let listing_hash = if followup_errors.is_empty() {
                plan.generated_listing_hash.clone()
            } else {
                String::new()
            };
            let cursor = ScanCursor {
                id: cursor_id,
                folder_path_norm: context.folder_path_norm().to_string(),
                listing_hash,
                entry_count: plan.directories.len()
                    + plan.media_files.len()
                    + plan.ancillary_files.len(),
                last_scan_at: Utc::now(),
                last_modified_at: None,
                device_id: job.device_id.clone(),
            };
            if let Err(err) = self.cursors.upsert(cursor).await {
                return classify_media_error(err);
            }

            if !followup_errors.is_empty() {
                // We intentionally succeed the folder scan while logging the issues.
                // Downstream jobs for other items/children continue to process.
                tracing::warn!(
                    target: "scan::dispatch",
                    count = followup_errors.len(),
                    "folder scan encountered follow-up errors; marked success to continue"
                );
            }

            DispatchStatus::Success
        }
        .instrument(span)
        .await
    }
}

#[derive(Clone)]
struct TimedTextRuntime {
    extractor: TimedTextExtractor,
    libraries: Arc<dyn LibraryRepository>,
    transcripts: Arc<dyn TranscriptRepository>,
}

impl fmt::Debug for TimedTextRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimedTextRuntime")
            .field("extractor", &self.extractor)
            .field("libraries", &"LibraryRepository")
            .field("transcripts", &"TranscriptRepository")
            .finish()
    }
}

fn transcript_media_file(media: &Media) -> Option<&MediaFile> {
    match media {
        Media::Movie(movie) => Some(&movie.file),
        Media::Episode(episode) => Some(&episode.file),
        Media::Series(_) | Media::Season(_) => None,
    }
}

struct MediaPipelineFlow<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    events: Arc<E>,
    actors: DispatcherActors,
    series_coordinator: Arc<SeriesCoordinator>,
    intelligence: Option<Arc<dyn IntelligenceRepository>>,
    collections: Option<Arc<dyn CollectionRepository>>,
    problems: Arc<dyn MediaProblemLog>,
    timed_text: Option<TimedTextRuntime>,
    planner: FollowUpPlanner,
    follow_ups: FollowUpEnqueuer<Q, E>,
}

impl<Q, E> fmt::Debug for MediaPipelineFlow<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaPipelineFlow")
            .field("events", &type_name::<E>())
            .field("actors", &self.actors)
            .field("series_coordinator", &self.series_coordinator)
            .field("intelligence", &self.intelligence.is_some())
            .field("collections", &self.collections.is_some())
            .field("timed_text", &self.timed_text.is_some())
            .field("planner", &self.planner)
            .field("follow_ups", &self.follow_ups)
            .finish()
    }
}

impl<Q, E> MediaPipelineFlow<Q, E>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
{
    fn new(
        events: Arc<E>,
        actors: DispatcherActors,
        series_coordinator: Arc<SeriesCoordinator>,
        planner: FollowUpPlanner,
        follow_ups: FollowUpEnqueuer<Q, E>,
    ) -> Self {
        Self {
            events,
            actors,
            series_coordinator,
            intelligence: None,
            collections: None,
            problems: Arc::new(NoopMediaProblemLog),
            timed_text: None,
            planner,
            follow_ups,
        }
    }

    fn with_intelligence_repository(
        mut self,
        intelligence: Arc<dyn IntelligenceRepository>,
    ) -> Self {
        self.intelligence = Some(intelligence);
        self
    }

    fn with_collection_repository(
        mut self,
        collections: Arc<dyn CollectionRepository>,
    ) -> Self {
        self.collections = Some(collections);
        self
    }

    fn with_timed_text_extraction(
        mut self,
        libraries: Arc<dyn LibraryRepository>,
        transcripts: Arc<dyn TranscriptRepository>,
        config: TimedTextExtractionConfig,
    ) -> Self {
        self.timed_text = Some(TimedTextRuntime {
            extractor: TimedTextExtractor::new(config),
            libraries,
            transcripts,
        });
        self
    }

    async fn refresh_intelligence_read_model(
        &self,
        library_id: crate::types::ids::LibraryId,
        media_id: MediaID,
    ) -> Result<()> {
        if let Some(intelligence) = &self.intelligence {
            intelligence
                .refresh_media_read_model(library_id, media_id, None)
                .await?;
        }
        Ok(())
    }

    async fn mark_system_discovery_metadata_stale(
        &self,
        library_id: crate::types::ids::LibraryId,
    ) -> Result<()> {
        if let Some(collections) = &self.collections {
            collections
                .mark_system_collections_stale(
                    MarkSystemCollectionsStaleRequest::metadata(Some(
                        library_id,
                    )),
                )
                .await?;
        }
        Ok(())
    }

    async fn dispatch(&self, lease: &JobLease) -> DispatchStatus {
        match &lease.job.payload {
            JobPayload::FolderScan(_) => DispatchStatus::DeadLetter {
                error: "folder scan payload routed to media pipeline".into(),
            },
            JobPayload::SeriesResolve(job) => {
                self.handle_series_resolve(lease.into(), job).await
            }
            JobPayload::MediaAnalyze(job) => {
                self.handle_media_analyze(lease, job).await
            }
            JobPayload::MetadataEnrich(job) => {
                self.handle_metadata_enrich(lease.into(), job).await
            }
            JobPayload::IndexUpsert(job) => {
                self.handle_index_upsert(lease, job).await
            }
            JobPayload::ImageFetch(job) => self.handle_image_fetch(job).await,
            JobPayload::EpisodeMatch(job) => {
                self.handle_episode_match(lease.into(), job).await
            }
            JobPayload::TranscriptExtract(job) => {
                self.handle_transcript_extract(lease, job).await
            }
        }
    }

    async fn handle_media_analyze(
        &self,
        lease: &JobLease,
        job: &MediaAnalyzeJob,
    ) -> DispatchStatus {
        let parent = FollowUpParent::from(lease);
        // TODO: Refactor clone
        let analyzed = match self.actors.analyze.analyze(job.clone()).await {
            Ok(result) => result,
            Err(err) => return classify_media_error(err),
        };

        // The file still gets its place in the library, by its name.
        if let Some(error) = &analyzed.analysis.probe_error
            && path_exists(&job.path_norm).await
        {
            let code = ProblemCode::of_probe(error, job.fingerprint.size);
            if let Err(err) = self
                .problems
                .report(lease, vec![(job.path_norm.clone(), code)])
                .await
            {
                return classify_media_error(err);
            }
        }

        if let Err(err) = self
            .events
            .publish_scan_event(ScanEvent::MediaAnalyzed(Box::new(
                analyzed.clone(),
            )))
            .await
        {
            return classify_media_error(err);
        }

        if analyzed.variant == VideoMediaType::Episode {
            use crate::domain::scan::orchestration::context::WithSeriesHierarchy;

            let AnalyzeScanHierarchy::Episode(episode_hierarchy) =
                &analyzed.hierarchy
            else {
                return DispatchStatus::DeadLetter {
                    error: "episode analysis missing episode hierarchy".into(),
                };
            };

            if episode_hierarchy.series_id().is_none() {
                let decision = match self
                    .series_coordinator
                    .prepare_episode_dependency(
                        job.library_id,
                        episode_hierarchy,
                    )
                    .await
                {
                    Ok(decision) => decision,
                    Err(err) => return classify_media_error(err),
                };

                match decision {
                    EpisodeDependencyDecision::Ready(hierarchy) => {
                        let req = self
                            .planner
                            .metadata_after_resolved_episode_analysis(
                                job, &analyzed, hierarchy,
                            );
                        return self.follow_ups.enqueue(parent, req).await;
                    }
                    EpisodeDependencyDecision::Deferred { dependency_key } => {
                        let req = self.planner.episode_match_after_analysis(
                            job,
                            &analyzed,
                            episode_hierarchy,
                            dependency_key,
                        );
                        let status = self.follow_ups.enqueue(parent, req).await;
                        if !matches!(status, DispatchStatus::Success) {
                            return status;
                        }

                        // Resolution may have released this dependency after
                        // the state check above but before the deferred row was
                        // inserted. Let the queue atomically lock/check the
                        // authoritative series root and promote the matching
                        // deferred row. A separate state read here would race a
                        // fresh resolver enrollment.
                        if let Err(err) = self
                            .follow_ups
                            .release_terminal_series_dependency(
                                job.library_id,
                                &episode_hierarchy.series_root_path,
                            )
                            .await
                        {
                            return classify_media_error(err);
                        }

                        return DispatchStatus::Success;
                    }
                }
            }
        }

        let req = self.planner.metadata_after_analysis(job, &analyzed);
        self.follow_ups.enqueue(parent, req).await
    }

    async fn handle_series_resolve(
        &self,
        parent: FollowUpParent,
        job: &SeriesResolveJob,
    ) -> DispatchStatus {
        let resolution = match self.series_coordinator.resolve_series(job).await
        {
            Ok(result) => result,
            Err(err) => {
                let status = classify_media_error(err);
                if let DispatchStatus::DeadLetter { error } = &status {
                    if let Err(err) = self
                        .series_coordinator
                        .record_resolution_failure(job, error.clone())
                        .await
                    {
                        // A resolver failure is not durably terminal until the
                        // authoritative series-root state records it. Retry a
                        // persistence failure instead of dead-lettering the job
                        // while episode work remains blocked behind a
                        // nonterminal root.
                        return classify_media_error(err);
                    }
                    // The durable queue owns failed-series dependency release
                    // when it applies the lease's dead-letter transition. That
                    // shared transaction can distinguish this terminal
                    // generation from a root reopened after `mark_failed`.
                }
                return status;
            }
        };

        let ready = resolution.ready;
        if let Err(err) = self
            .events
            .publish_scan_event(ScanEvent::MediaReadyForIndex(Box::new(
                ready.clone(),
            )))
            .await
        {
            return classify_media_error(err);
        }

        if let Err(err) = self
            .series_coordinator
            .release_blocked_episode_dependencies(
                &self.follow_ups,
                job.library_id,
                &job.series_root_path,
            )
            .await
        {
            return classify_media_error(err);
        }

        let req = self.planner.index_for_ready(job.library_id, &ready);
        self.follow_ups.enqueue(parent, req).await
    }

    async fn handle_metadata_enrich(
        &self,
        parent: FollowUpParent,
        job: &MetadataEnrichJob,
    ) -> DispatchStatus {
        let ready = match self
            .actors
            .metadata
            .enrich(MetadataCommand::from(job.clone()))
            .await
        {
            Ok(result) => result,
            Err(err) => return classify_media_error(err),
        };

        if let Err(err) = self
            .events
            .publish_scan_event(ScanEvent::MediaReadyForIndex(Box::new(
                ready.clone(),
            )))
            .await
        {
            return classify_media_error(err);
        }

        if !ready.image_jobs.is_empty() {
            let image_requests = self.planner.image_fetches_for_ready(&ready);

            match self.follow_ups.enqueue_many(parent, image_requests).await {
                DispatchStatus::Success => {}
                status => return status,
            }
        }

        let req = self.planner.index_for_ready(job.library_id, &ready);
        self.follow_ups.enqueue(parent, req).await
    }

    async fn handle_index_upsert(
        &self,
        lease: &JobLease,
        job: &IndexUpsertJob,
    ) -> DispatchStatus {
        let AnalyzeScanHierarchy::Episode(hierarchy) = &job.hierarchy else {
            return self.handle_single_index_upsert(lease, job).await;
        };
        if hierarchy.additional_episodes.is_empty() {
            return self.handle_single_index_upsert(lease, job).await;
        }
        let mut hierarchy = hierarchy.clone();
        let additional = std::mem::take(&mut hierarchy.additional_episodes);
        let mut member = job.clone();
        member.hierarchy = AnalyzeScanHierarchy::Episode(hierarchy.clone());
        match self.handle_single_index_upsert(lease, &member).await {
            DispatchStatus::Success => {}
            status => return status,
        }
        for (season, episode) in additional {
            member.media_id = MediaID::Episode(episode.id);
            hierarchy.season = crate::domain::scan::orchestration::context::SeasonLink::Resolved(season);
            hierarchy.episode = crate::domain::scan::orchestration::context::EpisodeLink::Resolved(episode);
            member.hierarchy = AnalyzeScanHierarchy::Episode(hierarchy.clone());
            match self.handle_single_index_upsert(lease, &member).await {
                DispatchStatus::Success => {}
                status => return status,
            }
        }
        DispatchStatus::Success
    }

    async fn handle_single_index_upsert(
        &self,
        lease: &JobLease,
        job: &IndexUpsertJob,
    ) -> DispatchStatus {
        let ready = MediaReadyForIndex {
            library_id: job.library_id,
            media_id: job.media_id,
            variant: job.variant,
            hierarchy: job.hierarchy.clone(),
            node: job.node.clone(),
            normalized_title: None,
            analyzed: MediaAnalyzed {
                library_id: job.library_id,
                media_id: job.media_id,
                variant: job.variant,
                hierarchy: job.hierarchy.clone(),
                node: job.node.clone(),
                path_norm: job.path_norm.clone(),
                fingerprint: MediaFingerprint {
                    device_id: None,
                    inode: None,
                    size: 0,
                    mtime: 0,
                    weak_hash: None,
                },
                analyzed_at: Utc::now(),
                analysis: AnalysisContext {
                    technical: None,
                    demo_note: None,
                    tmdb_id_hint: None,
                    probe_error: None,
                },
                thumbnails: vec![],
            },
            prepared_at: Utc::now(),
            image_jobs: Vec::new(),
        };

        let outcome = match self
            .actors
            .indexer
            .index(IndexCommand {
                job: job.clone(),
                ready: ready.clone(),
            })
            .await
        {
            Ok(result) => result,
            Err(err) => return classify_media_error(err),
        };

        match self
            .enqueue_timed_text_extraction(lease, job, &outcome)
            .await
        {
            DispatchStatus::Success => {}
            status => return status,
        }

        if let Err(err) = self
            .refresh_intelligence_read_model(job.library_id, job.media_id)
            .await
        {
            return classify_media_error(err);
        }

        if let Err(err) = self
            .mark_system_discovery_metadata_stale(job.library_id)
            .await
        {
            return classify_media_error(err);
        }

        if let Err(err) = self
            .events
            .publish_scan_event(ScanEvent::Indexed(Box::new(outcome)))
            .await
        {
            return classify_media_error(err);
        }

        DispatchStatus::Success
    }

    async fn enqueue_timed_text_extraction(
        &self,
        lease: &JobLease,
        job: &IndexUpsertJob,
        outcome: &IndexingOutcome,
    ) -> DispatchStatus {
        if self.timed_text.is_none() {
            return DispatchStatus::Success;
        }
        if !matches!(job.media_id, MediaID::Movie(_) | MediaID::Episode(_)) {
            return DispatchStatus::Success;
        }

        let Some(media_file) =
            outcome.media.as_ref().and_then(transcript_media_file)
        else {
            debug!(
                target: "scan::timed_text",
                media_id = %job.media_id,
                "indexed media has no playable media file; skipping transcript enqueue"
            );
            return DispatchStatus::Success;
        };

        let media_path = media_file.path.to_string_lossy().to_string();
        if !path_exists(&media_path).await {
            debug!(
                target: "scan::timed_text",
                media_id = %job.media_id,
                "indexed media file is unavailable; skipping transcript enqueue"
            );
            return DispatchStatus::Success;
        }

        let request = self.planner.transcript_after_index(
            job,
            media_file,
            TranscriptExtractTrigger::IndexUpsert,
            lease.job.correlation_id,
        );
        self.follow_ups.enqueue(lease.into(), request).await
    }

    fn transcript_attempt(lease: &JobLease) -> i32 {
        i32::from(lease.job.attempts.saturating_add(1))
    }

    async fn update_transcript_status(
        runtime: &TimedTextRuntime,
        job: &TranscriptExtractJob,
        lease: &JobLease,
        status: TranscriptProcessingState,
        source_count: usize,
        segment_count: usize,
        error: Option<String>,
        next_retry_at: Option<chrono::DateTime<Utc>>,
    ) -> Result<()> {
        runtime
            .transcripts
            .update_processing_status(TranscriptProcessingStatusUpdate {
                library_id: job.library_id,
                media_id: job.media_id,
                media_file_id: job.media_file_id,
                status,
                source_count: i32::try_from(source_count).unwrap_or(i32::MAX),
                segment_count: i32::try_from(segment_count).unwrap_or(i32::MAX),
                attempt_count: Self::transcript_attempt(lease),
                max_attempts: None,
                last_error_excerpt: error,
                next_retry_at,
                last_run_correlation_id: lease.job.correlation_id,
            })
            .await
    }

    fn transcript_error_summary(
        outcome: &TimedTextExtractionOutcome,
    ) -> Option<String> {
        if let Some(failure) = outcome.failures.first() {
            return Some(format!(
                "{:?}: {} ({} failure(s), {} skipped source(s))",
                failure.kind,
                failure.detail,
                outcome.failures.len(),
                outcome.skipped.len()
            ));
        }

        outcome.skipped.first().map(|skipped| {
            format!(
                "{:?}: {} ({} skipped source(s))",
                skipped.kind,
                skipped.detail,
                outcome.skipped.len()
            )
        })
    }

    fn transcript_failure_retryable(
        failure: &TimedTextExtractionFailure,
    ) -> bool {
        matches!(
            failure.kind,
            TimedTextFailureKind::Io
                | TimedTextFailureKind::ProbeTimedOut
                | TimedTextFailureKind::FfmpegTimedOut
        )
    }

    fn transcript_failures_retryable(
        failures: &[TimedTextExtractionFailure],
    ) -> bool {
        failures.iter().any(Self::transcript_failure_retryable)
    }

    async fn handle_transcript_extract(
        &self,
        lease: &JobLease,
        job: &TranscriptExtractJob,
    ) -> DispatchStatus {
        let Some(runtime) = &self.timed_text else {
            return DispatchStatus::DeadLetter {
                error: "transcript indexing is disabled".into(),
            };
        };

        if let Err(err) = Self::update_transcript_status(
            runtime,
            job,
            lease,
            TranscriptProcessingState::Running,
            0,
            0,
            None,
            None,
        )
        .await
        {
            return classify_media_error(err);
        }

        if !matches!(job.media_id, MediaID::Movie(_) | MediaID::Episode(_)) {
            let message =
                "transcript extraction supports only movie or episode media";
            let _ = Self::update_transcript_status(
                runtime,
                job,
                lease,
                TranscriptProcessingState::Skipped,
                0,
                0,
                Some(message.to_string()),
                None,
            )
            .await;
            return DispatchStatus::Success;
        }

        if !path_exists(&job.path_norm).await {
            let message = "media file unavailable for transcript extraction";
            let _ = Self::update_transcript_status(
                runtime,
                job,
                lease,
                TranscriptProcessingState::Skipped,
                0,
                0,
                Some(message.to_string()),
                None,
            )
            .await;
            return DispatchStatus::Success;
        }

        let library = match runtime.libraries.get_library(job.library_id).await
        {
            Ok(Some(library)) => library,
            Ok(None) => {
                let message =
                    "library roots unavailable for transcript extraction";
                let _ = Self::update_transcript_status(
                    runtime,
                    job,
                    lease,
                    TranscriptProcessingState::Skipped,
                    0,
                    0,
                    Some(message.to_string()),
                    None,
                )
                .await;
                return DispatchStatus::Success;
            }
            Err(err) => {
                let message = err.to_string();
                let _ = Self::update_transcript_status(
                    runtime,
                    job,
                    lease,
                    TranscriptProcessingState::Failed,
                    0,
                    0,
                    Some(message.clone()),
                    None,
                )
                .await;
                return classify_media_error(err);
            }
        };
        if library.paths.is_empty() {
            let message =
                "library has no configured roots for transcript extraction";
            let _ = Self::update_transcript_status(
                runtime,
                job,
                lease,
                TranscriptProcessingState::Skipped,
                0,
                0,
                Some(message.to_string()),
                None,
            )
            .await;
            return DispatchStatus::Success;
        }

        let extraction = match runtime
            .extractor
            .extract(TimedTextExtractionRequest {
                library_id: job.library_id,
                media_id: job.media_id,
                media_file_id: job.media_file_id,
                media_path: PathBuf::from(&job.path_norm),
                library_roots: library.paths,
            })
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                let message = err.to_string();
                let _ = Self::update_transcript_status(
                    runtime,
                    job,
                    lease,
                    TranscriptProcessingState::Failed,
                    0,
                    0,
                    Some(message.clone()),
                    None,
                )
                .await;
                return classify_media_error(err);
            }
        };

        let source_count = extraction.sources.len();
        let segment_count = extraction.segment_count();
        let skipped_count = extraction.skipped.len();
        let failure_count = extraction.failures.len();
        let failure_retryable =
            Self::transcript_failures_retryable(&extraction.failures);
        let outcome_message = Self::transcript_error_summary(&extraction);
        let sources = extraction.sources;

        for batch in sources {
            if let Err(err) = runtime
                .transcripts
                .upsert_source_with_segments(batch.source, batch.segments)
                .await
            {
                let message = err.to_string();
                let _ = Self::update_transcript_status(
                    runtime,
                    job,
                    lease,
                    TranscriptProcessingState::Failed,
                    source_count,
                    segment_count,
                    Some(message.clone()),
                    None,
                )
                .await;
                return classify_media_error(err);
            }
        }

        debug!(
            target: "scan::timed_text",
            media_id = %job.media_id,
            source_count,
            segment_count,
            skipped_count,
            failure_count,
            "transcript extraction completed"
        );

        if failure_count > 0 {
            let message = outcome_message
                .clone()
                .unwrap_or_else(|| "transcript extraction failed".to_string());
            let _ = Self::update_transcript_status(
                runtime,
                job,
                lease,
                TranscriptProcessingState::Failed,
                source_count,
                segment_count,
                Some(message.clone()),
                None,
            )
            .await;
            if failure_retryable {
                return DispatchStatus::Retry { error: message };
            }
            return DispatchStatus::DeadLetter { error: message };
        }

        if source_count == 0 {
            let message = outcome_message.unwrap_or_else(|| {
                "no supported transcript sources found".to_string()
            });
            let _ = Self::update_transcript_status(
                runtime,
                job,
                lease,
                TranscriptProcessingState::Skipped,
                0,
                0,
                Some(message),
                None,
            )
            .await;
            return DispatchStatus::Success;
        }

        if let Err(err) = Self::update_transcript_status(
            runtime,
            job,
            lease,
            TranscriptProcessingState::Succeeded,
            source_count,
            segment_count,
            None,
            None,
        )
        .await
        {
            return classify_media_error(err);
        }

        if let Err(err) = self
            .refresh_intelligence_read_model(job.library_id, job.media_id)
            .await
        {
            return classify_media_error(err);
        }

        DispatchStatus::Success
    }

    async fn handle_image_fetch(&self, job: &ImageFetchJob) -> DispatchStatus {
        match self.actors.image.fetch(job).await {
            Ok(_) => DispatchStatus::Success,
            Err(err) => classify_media_error(err),
        }
    }

    async fn handle_episode_match(
        &self,
        parent: FollowUpParent,
        job: &EpisodeMatchJob,
    ) -> DispatchStatus {
        let hierarchy = match self
            .series_coordinator
            .resolve_episode_dependency(job.library_id, &job.hierarchy)
            .await
        {
            Ok(hierarchy) => hierarchy,
            Err(err) => return classify_media_error(err),
        };

        let req = self.planner.metadata_after_episode_match(job, hierarchy);
        self.follow_ups.enqueue(parent, req).await
    }
}

#[async_trait]
impl<Q, E, C> JobDispatcher for DefaultJobDispatcher<Q, E, C>
where
    Q: QueueService + Send + Sync + 'static,
    E: ScanEventBus + Send + Sync + 'static,
    C: ScanCursorRepository + Send + Sync + 'static,
{
    async fn dispatch(&self, lease: &JobLease) -> DispatchStatus {
        match &lease.job.payload {
            JobPayload::FolderScan(job) => {
                self.folder_flow.dispatch(lease, job).await
            }
            JobPayload::TranscriptExtract(_)
            | JobPayload::SeriesResolve(_)
            | JobPayload::MediaAnalyze(_)
            | JobPayload::MetadataEnrich(_)
            | JobPayload::IndexUpsert(_)
            | JobPayload::ImageFetch(_)
            | JobPayload::EpisodeMatch(_) => {
                self.media_pipeline_flow.dispatch(lease).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::repository_ports::transcripts::{
        TranscriptProcessingStatusSummary, TranscriptProcessingStatusUpdate,
        TranscriptSegmentUpsert, TranscriptSourceStatusFilter,
        TranscriptSourceStatusSummary, TranscriptSourceUpsert,
        TranscriptSourceUpsertResult, TranscriptStatusFilter,
    };
    use crate::domain::scan::actors::folder::FolderListingPlan;
    use crate::domain::scan::actors::index::{IndexingChange, IndexingOutcome};
    use crate::domain::scan::actors::messages::{
        FolderScanSummary, MediaFileDiscovered, MediaKindHint,
    };
    use crate::domain::scan::context::{
        MovieFolderScanContext, MovieRootPath, MovieScanHierarchy,
        ScanNodeKind, SeriesHint,
    };
    use crate::domain::scan::orchestration::context::{
        EpisodeHint, EpisodeLink, EpisodeScanHierarchy, SeasonFolderPath,
        SeasonFolderScanContext, SeasonLink, SeriesFolderScanContext,
        SeriesLink, SeriesRef, SeriesRootPath, SeriesScanHierarchy,
    };
    use crate::domain::scan::orchestration::events::{
        JobEvent, JobEventPayload,
    };
    use crate::domain::scan::orchestration::persistence::{
        PostgresCursorRepository, PostgresQueueService,
    };
    use crate::domain::scan::orchestration::runtime::InProcJobEventBus;
    use crate::domain::scan::orchestration::series::SeriesResolution;
    use crate::domain::scan::orchestration::series_state::{
        InMemorySeriesScanStateRepository, SeriesScanState, SeriesScanStatus,
    };
    use crate::domain::scan::orchestration::{
        job::*,
        lease::{
            DequeueRequest, JobLease, LeaseId, LeaseRenewal, QueueSelector,
        },
    };
    use crate::error::Result;
    use crate::types::ids::{LibraryId, MovieID, SeriesID};
    use crate::types::library::LibraryType;
    use ferrex_model::details::ExternalIds;
    use ferrex_model::image::{ImageSize, MediaImages};
    use ferrex_model::titles::MovieTitle;
    use ferrex_model::urls::{MovieURL, UrlLike};
    use ferrex_model::{
        EnhancedMovieDetails, Library, Media, MediaFile, MediaID,
        MovieReference, MovieReferenceBatchSize, VideoMediaType,
    };
    use sqlx::PgPool;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Mutex;
    use tokio::time::Duration;
    use uuid::Uuid;

    const FIXTURE_LIB_A: LibraryId =
        LibraryId(Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa));
    static DB_TEST_LOCK: Mutex<()> = Mutex::const_new(());
    // const FIXTURE_LIB_B: LibraryId =
    //     LibraryId(Uuid::from_u128(0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb));

    async fn upsert_library(
        pool: &PgPool,
        library_id: LibraryId,
        name: &str,
        library_type: LibraryType,
        paths: Vec<String>,
    ) -> sqlx::Result<()> {
        let library_type = match library_type {
            LibraryType::Movies => "movies",
            LibraryType::Series => "tvshows",
        };

        sqlx::query!(
            r#"
            INSERT INTO libraries (
                id,
                name,
                library_type,
                paths,
                scan_interval_minutes,
                enabled,
                auto_scan,
                watch_for_changes,
                analyze_on_scan,
                max_retry_attempts
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                paths = EXCLUDED.paths,
                scan_interval_minutes = EXCLUDED.scan_interval_minutes,
                enabled = EXCLUDED.enabled,
                auto_scan = EXCLUDED.auto_scan,
                watch_for_changes = EXCLUDED.watch_for_changes,
                analyze_on_scan = EXCLUDED.analyze_on_scan,
                max_retry_attempts = EXCLUDED.max_retry_attempts,
                updated_at = NOW()
            "#,
            library_id.as_uuid(),
            name,
            library_type,
            &paths,
            60_i32,
            true,
            true,
            true,
            false,
            3_i32
        )
        .execute(pool)
        .await?;

        Ok(())
    }

    struct StubFolderActor {
        plan: FolderListingPlan,
        discovered: Vec<MediaFileDiscovered>,
        children: Vec<FolderScanContext>,
        summary: FolderScanSummary,
    }

    #[async_trait]
    impl FolderScanActor for StubFolderActor {
        async fn plan_listing(
            &self,
            _command: &FolderScanJob,
        ) -> Result<FolderListingPlan> {
            Ok(self.plan.clone())
        }

        async fn discover_media(
            &self,
            _plan: &FolderListingPlan,
            _context: &FolderScanJob,
        ) -> Result<Vec<MediaFileDiscovered>> {
            Ok(self.discovered.clone())
        }

        async fn derive_child_contexts(
            &self,
            _plan: &FolderListingPlan,
            _parent: &FolderScanJob,
        ) -> Result<Vec<FolderScanContext>> {
            Ok(self.children.clone())
        }

        fn finalize(
            &self,
            _context: &FolderScanContext,
            _plan: &FolderListingPlan,
            _discovered: &[MediaFileDiscovered],
            _children: &[FolderScanContext],
        ) -> Result<FolderScanSummary> {
            Ok(self.summary.clone())
        }
    }

    struct StubAnalyzeActor;

    #[async_trait]
    impl MediaAnalyzeActor for StubAnalyzeActor {
        async fn analyze(
            &self,
            command: MediaAnalyzeJob,
        ) -> Result<MediaAnalyzed> {
            Ok(MediaAnalyzed {
                library_id: command.library_id,
                media_id: command.media_id,
                variant: command.variant,
                hierarchy: command.hierarchy,
                node: command.node,
                path_norm: command.path_norm,
                fingerprint: command.fingerprint,
                analyzed_at: Utc::now(),
                analysis: AnalysisContext {
                    technical: None,
                    demo_note: None,
                    tmdb_id_hint: None,
                    probe_error: None,
                },
                thumbnails: vec![],
            })
        }
    }

    struct StubMetadataActor;

    #[async_trait]
    impl MetadataActor for StubMetadataActor {
        async fn enrich(
            &self,
            command: MetadataCommand,
        ) -> Result<MediaReadyForIndex> {
            Ok(MediaReadyForIndex {
                library_id: command.job.library_id,
                media_id: command.job.media_id,
                variant: command.job.variant,
                hierarchy: command.job.hierarchy.clone(),
                node: command.job.node.clone(),
                normalized_title: None,
                analyzed: command.analyzed,
                prepared_at: Utc::now(),
                image_jobs: Vec::new(),
            })
        }
    }

    #[derive(Clone)]
    struct StubSeriesResolver {
        states: Arc<Box<dyn SeriesScanStateRepository>>,
    }

    impl StubSeriesResolver {
        fn new(states: Arc<Box<dyn SeriesScanStateRepository>>) -> Self {
            Self { states }
        }
    }

    #[async_trait]
    impl SeriesResolverPort for StubSeriesResolver {
        async fn resolve(
            &self,
            job: &SeriesResolveJob,
        ) -> Result<SeriesResolution> {
            let series_id = SeriesID(Uuid::now_v7());
            let series_ref = SeriesRef {
                id: series_id,
                slug: job.hint.as_ref().and_then(|h| h.slug.clone()),
                title: job.hint.as_ref().map(|h| h.title.clone()),
            };
            let hierarchy = AnalyzeScanHierarchy::Series(SeriesScanHierarchy {
                series: SeriesLink::Resolved(series_ref.clone()),
                series_root_path: job.series_root_path.clone(),
            });
            let analyzed = MediaAnalyzed {
                library_id: job.library_id,
                media_id: MediaID::Series(series_id),
                variant: VideoMediaType::Series,
                hierarchy: hierarchy.clone(),
                node: ScanNodeKind::SeriesRoot,
                path_norm: job.series_root_path.as_str().to_string(),
                fingerprint: MediaFingerprint::default(),
                analyzed_at: Utc::now(),
                analysis: AnalysisContext {
                    technical: None,
                    demo_note: None,
                    tmdb_id_hint: None,
                    probe_error: None,
                },
                thumbnails: vec![],
            };
            let ready = MediaReadyForIndex {
                library_id: job.library_id,
                media_id: analyzed.media_id,
                variant: analyzed.variant,
                hierarchy: hierarchy.clone(),
                node: analyzed.node.clone(),
                normalized_title: series_ref.title.clone(),
                analyzed,
                prepared_at: Utc::now(),
                image_jobs: vec![],
            };

            let _ = self
                .states
                .mark_resolved(
                    job.library_id,
                    job.series_root_path.clone(),
                    series_ref.clone(),
                )
                .await?;

            Ok(SeriesResolution { series_ref, ready })
        }

        async fn mark_failed(
            &self,
            library_id: LibraryId,
            series_root_path: SeriesRootPath,
            reason: String,
        ) -> Result<()> {
            let _ = self
                .states
                .mark_failed(library_id, series_root_path, reason)
                .await?;
            Ok(())
        }

        async fn get_state(
            &self,
            library_id: LibraryId,
            series_root_path: &SeriesRootPath,
        ) -> Result<Option<SeriesScanState>> {
            self.states.get(library_id, series_root_path).await
        }
    }

    #[derive(Clone)]
    struct FailurePersistencePause {
        failure_persisted: Arc<tokio::sync::Barrier>,
        resume: Arc<tokio::sync::Barrier>,
    }

    #[derive(Clone)]
    struct FailingSeriesResolver {
        states: Arc<Box<dyn SeriesScanStateRepository>>,
        fail_failure_persistence: bool,
        pause_after_failure_persistence: Option<FailurePersistencePause>,
    }

    impl FailingSeriesResolver {
        fn new(
            states: Arc<Box<dyn SeriesScanStateRepository>>,
            fail_failure_persistence: bool,
        ) -> Self {
            Self {
                states,
                fail_failure_persistence,
                pause_after_failure_persistence: None,
            }
        }

        fn paused_after_failure_persistence(
            states: Arc<Box<dyn SeriesScanStateRepository>>,
            pause: FailurePersistencePause,
        ) -> Self {
            Self {
                states,
                fail_failure_persistence: false,
                pause_after_failure_persistence: Some(pause),
            }
        }
    }

    #[async_trait]
    impl SeriesResolverPort for FailingSeriesResolver {
        async fn resolve(
            &self,
            _job: &SeriesResolveJob,
        ) -> Result<SeriesResolution> {
            Err(MediaError::InvalidMedia(
                "series provider rejected resolver input".into(),
            ))
        }

        async fn mark_failed(
            &self,
            library_id: LibraryId,
            series_root_path: SeriesRootPath,
            reason: String,
        ) -> Result<()> {
            if self.fail_failure_persistence {
                return Err(MediaError::Internal(
                    "series failure persistence unavailable".into(),
                ));
            }

            let _ = self
                .states
                .mark_failed(library_id, series_root_path, reason)
                .await?;
            if let Some(pause) = &self.pause_after_failure_persistence {
                pause.failure_persisted.wait().await;
                pause.resume.wait().await;
            }
            Ok(())
        }

        async fn get_state(
            &self,
            library_id: LibraryId,
            series_root_path: &SeriesRootPath,
        ) -> Result<Option<SeriesScanState>> {
            self.states.get(library_id, series_root_path).await
        }
    }

    struct StubIndexActor;

    #[async_trait]
    impl IndexerActor for StubIndexActor {
        async fn index(
            &self,
            command: IndexCommand,
        ) -> Result<IndexingOutcome> {
            Ok(IndexingOutcome {
                library_id: command.job.library_id,
                path_norm: command.job.path_norm,
                media_id: command.ready.media_id,
                hierarchy: command.job.hierarchy,
                indexed_at: Utc::now(),
                upserted: true,
                media: None,
                change: IndexingChange::Created,
            })
        }
    }

    struct MediaIndexActor {
        media: Media,
    }

    #[async_trait]
    impl IndexerActor for MediaIndexActor {
        async fn index(
            &self,
            command: IndexCommand,
        ) -> Result<IndexingOutcome> {
            Ok(IndexingOutcome {
                library_id: command.job.library_id,
                path_norm: command.job.path_norm,
                media_id: command.ready.media_id,
                hierarchy: command.job.hierarchy,
                indexed_at: Utc::now(),
                upserted: true,
                media: Some(self.media.clone()),
                change: IndexingChange::Created,
            })
        }
    }

    struct StubImageActor;

    #[async_trait]
    impl ImageFetchActor for StubImageActor {
        async fn fetch(&self, _job: &ImageFetchJob) -> Result<()> {
            Ok(())
        }
    }

    #[derive(Clone)]
    struct StaticLibraryRepository {
        library: Library,
    }

    #[async_trait]
    impl LibraryRepository for StaticLibraryRepository {
        async fn create_library(&self, library: Library) -> Result<LibraryId> {
            Ok(library.id)
        }

        async fn get_library(&self, id: LibraryId) -> Result<Option<Library>> {
            Ok((self.library.id == id).then(|| self.library.clone()))
        }

        async fn list_libraries(&self) -> Result<Vec<Library>> {
            Ok(vec![self.library.clone()])
        }

        async fn update_library(
            &self,
            _was: &Library,
            _library: Library,
        ) -> Result<()> {
            Ok(())
        }

        async fn delete_library(&self, _id: LibraryId) -> Result<()> {
            Ok(())
        }

        async fn update_library_last_scan(&self, _id: LibraryId) -> Result<()> {
            Ok(())
        }

        async fn list_library_references(
            &self,
        ) -> Result<Vec<crate::types::details::LibraryReference>> {
            Ok(Vec::new())
        }

        async fn get_library_reference(
            &self,
            _id: Uuid,
        ) -> Result<crate::types::details::LibraryReference> {
            Err(crate::error::MediaError::NotFound(
                "library reference not seeded in dispatcher tests".into(),
            ))
        }
    }

    #[derive(Default)]
    struct RecordingTranscriptRepository {
        upserts:
            Mutex<Vec<(TranscriptSourceUpsert, Vec<TranscriptSegmentUpsert>)>>,
        statuses: Mutex<Vec<TranscriptProcessingStatusUpdate>>,
    }

    impl RecordingTranscriptRepository {
        async fn recorded(
            &self,
        ) -> Vec<(TranscriptSourceUpsert, Vec<TranscriptSegmentUpsert>)>
        {
            self.upserts.lock().await.clone()
        }

        async fn status_updates(
            &self,
        ) -> Vec<TranscriptProcessingStatusUpdate> {
            self.statuses.lock().await.clone()
        }
    }

    #[async_trait]
    impl TranscriptRepository for RecordingTranscriptRepository {
        async fn upsert_source_with_segments(
            &self,
            source: TranscriptSourceUpsert,
            segments: Vec<TranscriptSegmentUpsert>,
        ) -> Result<TranscriptSourceUpsertResult> {
            self.upserts
                .lock()
                .await
                .push((source.clone(), segments.clone()));
            Ok(TranscriptSourceUpsertResult {
                source_id: source.source_id.unwrap_or_else(Uuid::now_v7),
                segment_count: segments.len() as u64,
                source_content_hash: source.source_content_hash,
            })
        }

        async fn list_source_status(
            &self,
            _filter: TranscriptSourceStatusFilter,
        ) -> Result<Vec<TranscriptSourceStatusSummary>> {
            Ok(Vec::new())
        }

        async fn list_processing_status(
            &self,
            _filter: TranscriptStatusFilter,
        ) -> Result<Vec<TranscriptProcessingStatusSummary>> {
            Ok(Vec::new())
        }

        async fn update_processing_status(
            &self,
            update: TranscriptProcessingStatusUpdate,
        ) -> Result<()> {
            self.statuses.lock().await.push(update);
            Ok(())
        }

        async fn invalidate_media(
            &self,
            _library_id: LibraryId,
            _media_id: MediaID,
            _reason: &str,
        ) -> Result<u64> {
            Ok(0)
        }

        async fn purge_media(
            &self,
            _library_id: LibraryId,
            _media_id: MediaID,
            _reason: &str,
        ) -> Result<u64> {
            Ok(0)
        }

        async fn invalidate_source(
            &self,
            _source_id: Uuid,
            _reason: &str,
        ) -> Result<()> {
            Ok(())
        }

        async fn purge_source(
            &self,
            _source_id: Uuid,
            _reason: &str,
        ) -> Result<()> {
            Ok(())
        }

        async fn search_snippets(
            &self,
            _request: &crate::api::types::intelligence::TimedTextSnippetSearchRequest,
            _user_id: Option<Uuid>,
        ) -> Result<
            crate::api::types::intelligence::TimedTextSnippetSearchResponse,
        > {
            Ok(
                crate::api::types::intelligence::TimedTextSnippetSearchResponse {
                    snippets: Vec::new(),
                    page: Default::default(),
                    caps: Default::default(),
                },
            )
        }
    }

    struct ResolveBeforeEpisodeInsert {
        states: Arc<Box<dyn SeriesScanStateRepository>>,
        library_id: LibraryId,
        series_root_path: SeriesRootPath,
        series_ref: SeriesRef,
    }

    #[derive(Clone)]
    struct TerminalReleasePause {
        terminal_observed: Arc<tokio::sync::Barrier>,
        resume: Arc<tokio::sync::Barrier>,
    }

    #[derive(Default)]
    struct RecordingQueue {
        enqueued: Mutex<Vec<EnqueueRequest>>,
        released_dependencies: Mutex<Vec<(LibraryId, DependencyKey)>>,
        resolve_before_episode_insert:
            Mutex<Option<ResolveBeforeEpisodeInsert>>,
        series_states: Mutex<Option<Arc<Box<dyn SeriesScanStateRepository>>>>,
        terminal_release_pause: Mutex<Option<TerminalReleasePause>>,
        dependency_operation_order: Mutex<Vec<&'static str>>,
        fail_media_analyze: AtomicBool,
    }

    impl RecordingQueue {
        async fn enqueued(&self) -> Vec<EnqueueRequest> {
            self.enqueued.lock().await.clone()
        }

        async fn observe_series_states(
            &self,
            states: Arc<Box<dyn SeriesScanStateRepository>>,
        ) {
            *self.series_states.lock().await = Some(states);
        }

        async fn resolve_before_episode_insert(
            &self,
            resolution: ResolveBeforeEpisodeInsert,
        ) {
            self.observe_series_states(Arc::clone(&resolution.states))
                .await;
            *self.resolve_before_episode_insert.lock().await = Some(resolution);
        }

        async fn pause_terminal_release_after_observation(
            &self,
            states: Arc<Box<dyn SeriesScanStateRepository>>,
            pause: TerminalReleasePause,
        ) {
            self.observe_series_states(states).await;
            *self.terminal_release_pause.lock().await = Some(pause);
        }
    }

    #[async_trait]
    impl QueueService for RecordingQueue {
        async fn enqueue(&self, request: EnqueueRequest) -> Result<JobHandle> {
            request.validate()?;
            if matches!(request.payload, JobPayload::MediaAnalyze(_))
                && self.fail_media_analyze.load(Ordering::SeqCst)
            {
                return Err(MediaError::Internal("connection reset".into()));
            }
            let resolution =
                if matches!(request.payload, JobPayload::EpisodeMatch(_)) {
                    self.resolve_before_episode_insert.lock().await.take()
                } else {
                    None
                };
            let resolver_won = resolution.is_some();
            if let Some(resolution) = resolution {
                resolution
                    .states
                    .mark_resolved(
                        resolution.library_id,
                        resolution.series_root_path,
                        resolution.series_ref,
                    )
                    .await?;
                // Model the resolver's dependency release winning immediately
                // before this deferred row becomes durable.
                self.dependency_operation_order
                    .lock()
                    .await
                    .push("resolver_release_before_insert");
            }
            let handle = JobHandle::accepted(
                JobId::new(),
                &request.payload,
                request.priority,
            );
            self.enqueued.lock().await.push(request);
            if resolver_won {
                self.dependency_operation_order
                    .lock()
                    .await
                    .push("deferred_episode_insert");
            }
            Ok(handle)
        }

        async fn enqueue_many(
            &self,
            requests: Vec<EnqueueRequest>,
        ) -> Result<Vec<JobHandle>> {
            let mut handles = Vec::with_capacity(requests.len());
            for request in requests {
                request.validate()?;
                handles.push(JobHandle::accepted(
                    JobId::new(),
                    &request.payload,
                    request.priority,
                ));
                self.enqueued.lock().await.push(request);
            }
            Ok(handles)
        }

        async fn dequeue(
            &self,
            _request: DequeueRequest,
        ) -> Result<Option<JobLease>> {
            Ok(None)
        }

        async fn renew(&self, _renewal: LeaseRenewal) -> Result<JobLease> {
            Err(MediaError::NotFound(
                "recording queue does not lease jobs".into(),
            ))
        }

        async fn complete(&self, _lease_id: LeaseId) -> Result<()> {
            Ok(())
        }

        async fn fail(
            &self,
            _lease_id: LeaseId,
            _retryable: bool,
            _error: Option<String>,
        ) -> Result<()> {
            Ok(())
        }

        async fn dead_letter(
            &self,
            _lease_id: LeaseId,
            _error: Option<String>,
        ) -> Result<()> {
            Ok(())
        }

        async fn queue_depth(&self, kind: JobKind) -> Result<usize> {
            Ok(self
                .enqueued
                .lock()
                .await
                .iter()
                .filter(|request| request.payload.kind() == kind)
                .count())
        }

        async fn release_dependency(
            &self,
            library_id: LibraryId,
            dependency_key: &DependencyKey,
        ) -> Result<u64> {
            self.dependency_operation_order
                .lock()
                .await
                .push("post_enqueue_release");
            self.released_dependencies
                .lock()
                .await
                .push((library_id, dependency_key.clone()));
            Ok(0)
        }

        async fn release_terminal_series_dependency(
            &self,
            library_id: LibraryId,
            series_root_path: &SeriesRootPath,
        ) -> Result<u64> {
            let Some(states) = self.series_states.lock().await.clone() else {
                return Ok(0);
            };
            let observed_terminal = states
                .get(library_id, series_root_path)
                .await?
                .is_some_and(|state| {
                    matches!(
                        state.status,
                        SeriesScanStatus::Resolved | SeriesScanStatus::Failed
                    )
                });

            if observed_terminal {
                if let Some(pause) =
                    self.terminal_release_pause.lock().await.take()
                {
                    self.dependency_operation_order
                        .lock()
                        .await
                        .push("stale_terminal_observed");
                    pause.terminal_observed.wait().await;
                    pause.resume.wait().await;
                }
            }

            // Model the PostgreSQL operation's state-row lock/recheck after a
            // concurrent enrollment wins. The production implementation does
            // both this validation and promotion in one statement.
            let terminal = states
                .get(library_id, series_root_path)
                .await?
                .is_some_and(|state| {
                    matches!(
                        state.status,
                        SeriesScanStatus::Resolved | SeriesScanStatus::Failed
                    )
                });
            if !terminal {
                self.dependency_operation_order
                    .lock()
                    .await
                    .push("atomic_release_rejected");
                return Ok(0);
            }

            let dependency_key = DependencyKey::series_root(series_root_path);
            self.dependency_operation_order
                .lock()
                .await
                .push("atomic_post_enqueue_release");
            self.released_dependencies
                .lock()
                .await
                .push((library_id, dependency_key));
            Ok(1)
        }
    }

    #[derive(Default)]
    struct MemoryCursorRepository {
        cursors: Mutex<HashMap<ScanCursorId, ScanCursor>>,
    }

    #[async_trait]
    impl ScanCursorRepository for MemoryCursorRepository {
        async fn get(&self, id: &ScanCursorId) -> Result<Option<ScanCursor>> {
            Ok(self.cursors.lock().await.get(id).cloned())
        }

        async fn list_by_library(
            &self,
            library_id: LibraryId,
        ) -> Result<Vec<ScanCursor>> {
            Ok(self
                .cursors
                .lock()
                .await
                .values()
                .filter(|cursor| cursor.id.library_id == library_id)
                .cloned()
                .collect())
        }

        async fn upsert(&self, cursor: ScanCursor) -> Result<()> {
            self.cursors.lock().await.insert(cursor.id.clone(), cursor);
            Ok(())
        }

        async fn delete_by_library(
            &self,
            library_id: LibraryId,
        ) -> Result<usize> {
            let mut cursors = self.cursors.lock().await;
            let before = cursors.len();
            cursors.retain(|_, cursor| cursor.id.library_id != library_id);
            Ok(before - cursors.len())
        }

        async fn delete_by_path_prefixes(
            &self,
            library_id: LibraryId,
            prefixes: Vec<String>,
        ) -> Result<usize> {
            let mut cursors = self.cursors.lock().await;
            let before = cursors.len();
            cursors.retain(|_, cursor| {
                if cursor.id.library_id != library_id {
                    return true;
                }
                !prefixes.iter().any(|prefix| {
                    cursor.folder_path_norm == *prefix
                        || cursor
                            .folder_path_norm
                            .strip_prefix(prefix)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
            });
            Ok(before - cursors.len())
        }

        async fn list_stale(
            &self,
            library_id: LibraryId,
            older_than: chrono::DateTime<Utc>,
        ) -> Result<Vec<ScanCursor>> {
            Ok(self
                .cursors
                .lock()
                .await
                .values()
                .filter(|cursor| {
                    cursor.id.library_id == library_id
                        && cursor.last_scan_at < older_than
                })
                .cloned()
                .collect())
        }
    }

    fn minimal_movie_details(title: &str) -> EnhancedMovieDetails {
        EnhancedMovieDetails {
            original_language: None,
            metadata_coverage: Vec::new(),
            id: 1,
            title: title.to_string(),
            original_title: None,
            overview: None,
            release_date: None,
            runtime: None,
            vote_average: None,
            vote_count: None,
            popularity: None,
            content_rating: None,
            content_ratings: Vec::new(),
            release_dates: Vec::new(),
            genres: Vec::new(),
            spoken_languages: Vec::new(),
            production_companies: Vec::new(),
            production_countries: Vec::new(),
            homepage: None,
            status: None,
            tagline: None,
            budget: None,
            revenue: None,
            poster_path: None,
            backdrop_path: None,
            logo_path: None,
            primary_poster_iid: None,
            primary_backdrop_iid: None,
            images: MediaImages::default(),
            cast: Vec::new(),
            crew: Vec::new(),
            videos: Vec::new(),
            keywords: Vec::new(),
            external_ids: ExternalIds::default(),
            alternative_titles: Vec::new(),
            translations: Vec::new(),
            collection: None,
            recommendations: Vec::new(),
            similar: Vec::new(),
        }
    }

    fn movie_library(library_id: LibraryId, paths: Vec<PathBuf>) -> Library {
        Library {
            id: library_id,
            name: "Timed Text Library".to_string(),
            library_type: LibraryType::Movies,
            paths,
            scan_interval_minutes: 60,
            last_scan: None,
            enabled: true,
            auto_scan: true,
            watch_for_changes: true,
            analyze_on_scan: true,
            max_retry_attempts: 3,
            movie_ref_batch_size: MovieReferenceBatchSize::default(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            media: None,
        }
    }

    fn movie_media(
        library_id: LibraryId,
        movie_id: MovieID,
        media_path: PathBuf,
    ) -> Media {
        let media_id = MediaID::Movie(movie_id);
        let file = MediaFile::new(media_id, media_path, library_id).unwrap();
        Media::Movie(Box::new(MovieReference {
            id: movie_id,
            library_id,
            batch_id: None,
            tmdb_id: 1,
            title: MovieTitle::new("Timed Text Movie".to_string()).unwrap(),
            details: minimal_movie_details("Timed Text Movie"),
            endpoint: MovieURL::from_string(format!("/stream/{}", file.id)),
            file,
            theme_color: None,
        }))
    }

    async fn dispatcher_fixture(
        pool: &PgPool,
    ) -> (
        DefaultJobDispatcher<
            PostgresQueueService,
            InProcJobEventBus,
            PostgresCursorRepository,
        >,
        Arc<PostgresQueueService>,
        Arc<InProcJobEventBus>,
        Arc<PostgresCursorRepository>,
        CorrelationCache,
    ) {
        let queue = Arc::new(
            PostgresQueueService::new(pool.clone())
                .await
                .expect("queue init"),
        );
        let events = Arc::new(InProcJobEventBus::new(64));
        let cursors = Arc::new(PostgresCursorRepository::new(pool.clone()));
        let library_id = FIXTURE_LIB_A;

        upsert_library(
            pool,
            library_id,
            "Dispatcher Fixture A",
            LibraryType::Movies,
            vec!["/library".into()],
        )
        .await
        .expect("seed library row");

        sqlx::query!(
            r#"
            DELETE FROM orchestrator_jobs
            WHERE library_id = $1
            "#,
            library_id.as_uuid()
        )
        .execute(pool)
        .await
        .expect("clear fixture jobs");

        let movie_root_path = MovieRootPath::try_new_under_library_root(
            "/library",
            "/library/movie",
        )
        .unwrap();

        let hierarchy = AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
            movie_root_path: movie_root_path.clone(),
            movie_id: None,
            extra_tag: None,
        });

        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path,
        });

        let unique_hash = format!("test-{}", Uuid::now_v7());
        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![PathBuf::from("/library/movie/child")],
                unknown_folders: vec![],
                media_files: vec![PathBuf::from("/library/movie/movie.mkv")],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: unique_hash.clone(),
                total_entries: 2,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![MediaFileDiscovered {
                library_id,
                path_norm: "/library/movie/movie.mkv".into(),
                fingerprint: MediaFingerprint {
                    device_id: None,
                    inode: None,
                    size: 1,
                    mtime: 1,
                    weak_hash: None,
                },
                classified_as: MediaKindHint::Movie,
                media_id: MediaID::new(VideoMediaType::Movie),
                variant: VideoMediaType::Movie,
                node: ScanNodeKind::MovieFolder,
                hierarchy,
                context: context.clone(),
                scan_reason: ScanReason::BulkSeed,
            }],
            children: vec![],
            summary: FolderScanSummary {
                context,
                discovered_files: 1,
                enqueued_subfolders: 1,
                excluded_paths: Vec::new(),
                listing_hash: unique_hash,
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;

        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
            Arc::new(StubMetadataActor) as Arc<dyn MetadataActor>,
            Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
            Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
        );

        let correlations = CorrelationCache::default();
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));

        (
            DefaultJobDispatcher::new(
                Arc::clone(&queue),
                Arc::clone(&events),
                Arc::clone(&cursors),
                Arc::clone(&series_states),
                series_resolver,
                actors,
                correlations.clone(),
            ),
            queue,
            events,
            cursors,
            correlations,
        )
    }

    fn lease_for_payload(payload: JobPayload) -> JobLease {
        let record = JobRecord::new(payload, JobPriority::P1);
        JobLease::new(
            record,
            "test-worker".into(),
            chrono::Duration::seconds(30),
        )
    }

    fn lease_for_payload_with_correlation(
        payload: JobPayload,
        correlation_id: Uuid,
    ) -> JobLease {
        let mut record = JobRecord::new(payload, JobPriority::P1);
        record.correlation_id = Some(correlation_id);
        JobLease::new(
            record,
            "test-worker".into(),
            chrono::Duration::seconds(30),
        )
    }

    /// The queue takes follow-ups only from a job that it knows.
    async fn lease_from_queue(
        queue: &PostgresQueueService,
        payload: JobPayload,
    ) -> JobLease {
        let priority = JobPriority::P1;
        let mut request = dequeue_request(payload.kind(), "parent");
        request.selector = Some(QueueSelector {
            library_id: payload.library_id(),
            priority,
        });
        queue
            .enqueue(EnqueueRequest::new(priority, payload))
            .await
            .expect("enqueue parent");
        queue
            .dequeue(request)
            .await
            .expect("dequeue parent")
            .expect("parent is ready")
    }

    fn lease_for_enqueue_request(request: &EnqueueRequest) -> JobLease {
        let mut record =
            JobRecord::new(request.payload.clone(), request.priority);
        record.correlation_id = request.correlation_id;
        record.dependency_key = request.dependency_key.clone();
        JobLease::new(
            record,
            "test-worker".into(),
            chrono::Duration::seconds(30),
        )
    }

    fn series_hint(title: &str) -> SeriesHint {
        SeriesHint {
            title: title.to_string(),
            slug: Some(
                title
                    .to_ascii_lowercase()
                    .replace(|ch: char| !ch.is_ascii_alphanumeric(), "-"),
            ),
            year: None,
            region: None,
        }
    }

    fn unresolved_episode_hierarchy(
        series_root_path: SeriesRootPath,
        title: &str,
        episode_number: u16,
    ) -> EpisodeScanHierarchy {
        EpisodeScanHierarchy {
            series_root_path,
            series: SeriesLink::Hint(series_hint(title)),
            season: SeasonLink::Number(1),
            additional_episodes: Vec::new(),
            episode: EpisodeLink::Hint(EpisodeHint {
                number: episode_number,
                title: Some(format!("Episode {episode_number}")),
                address: None,
                sidecar: None,
            }),
        }
    }

    fn episode_match_job(
        library_id: LibraryId,
        series_root_path: SeriesRootPath,
        title: &str,
        path_norm: &str,
        episode_number: u16,
    ) -> EpisodeMatchJob {
        EpisodeMatchJob {
            library_id,
            media_id: MediaID::new(VideoMediaType::Episode),
            path_norm: path_norm.to_string(),
            fingerprint: MediaFingerprint {
                device_id: None,
                inode: Some(u64::from(episode_number)),
                size: 100 + u64::from(episode_number),
                mtime: 1_700_000_000 + i64::from(episode_number),
                weak_hash: Some(format!("episode-{episode_number}")),
            },
            hierarchy: unresolved_episode_hierarchy(
                series_root_path,
                title,
                episode_number,
            ),
            node: ScanNodeKind::EpisodeFile,
            scan_reason: ScanReason::BulkSeed,
        }
    }

    fn media_analyze_episode_job(
        library_id: LibraryId,
        series_root_path: SeriesRootPath,
        title: &str,
        path_norm: &str,
        episode_number: u16,
    ) -> MediaAnalyzeJob {
        let episode = episode_match_job(
            library_id,
            series_root_path,
            title,
            path_norm,
            episode_number,
        );
        MediaAnalyzeJob {
            library_id: episode.library_id,
            path_norm: episode.path_norm,
            fingerprint: episode.fingerprint,
            discovered_at: Utc::now(),
            media_id: episode.media_id,
            variant: VideoMediaType::Episode,
            hierarchy: AnalyzeScanHierarchy::Episode(episode.hierarchy),
            node: ScanNodeKind::EpisodeFile,
            scan_reason: ScanReason::BulkSeed,
        }
    }

    async fn postgres_pool_or_skip(test_name: &str) -> Option<PgPool> {
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) => url,
            Err(_) => {
                eprintln!("skipping {test_name}: DATABASE_URL not set");
                return None;
            }
        };

        let pool = match PgPool::connect(&database_url).await {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!(
                    "skipping {test_name}: failed to connect to DATABASE_URL ({err})"
                );
                return None;
            }
        };

        if let Err(err) = crate::MIGRATOR.run(&pool).await {
            eprintln!("skipping {test_name}: migrations failed ({err})");
            return None;
        }

        Some(pool)
    }

    async fn clear_queue_rows(pool: &PgPool, library_id: LibraryId) {
        sqlx::query("DELETE FROM orchestrator_jobs WHERE library_id = $1")
            .bind(library_id.as_uuid())
            .execute(pool)
            .await
            .expect("clear fixture jobs");
    }

    async fn job_state(pool: &PgPool, job_id: JobId) -> String {
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM orchestrator_jobs WHERE id = $1",
        )
        .bind(job_id.0)
        .fetch_one(pool)
        .await
        .expect("job state")
    }

    async fn job_correlation_id(pool: &PgPool, job_id: JobId) -> Option<Uuid> {
        sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT correlation_id FROM orchestrator_jobs WHERE id = $1",
        )
        .bind(job_id.0)
        .fetch_one(pool)
        .await
        .expect("job correlation id")
    }

    async fn active_episode_matches_for_series(
        pool: &PgPool,
        library_id: LibraryId,
        series_root_path: &SeriesRootPath,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM orchestrator_jobs
            WHERE library_id = $1
              AND kind = $2
              AND state IN ('ready','deferred','leased')
              AND payload #>> '{payload,hierarchy,series_root_path}' = $3
            "#,
        )
        .bind(library_id.as_uuid())
        .bind(JobKind::EpisodeMatch as i16)
        .bind(series_root_path.as_str())
        .fetch_one(pool)
        .await
        .expect("active episode matches for series")
    }

    async fn episode_matches_for_series_in_state(
        pool: &PgPool,
        library_id: LibraryId,
        series_root_path: &SeriesRootPath,
        state: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM orchestrator_jobs
            WHERE library_id = $1
              AND kind = $2
              AND state = $3
              AND payload #>> '{payload,hierarchy,series_root_path}' = $4
            "#,
        )
        .bind(library_id.as_uuid())
        .bind(JobKind::EpisodeMatch as i16)
        .bind(state)
        .bind(series_root_path.as_str())
        .fetch_one(pool)
        .await
        .expect("episode matches for series in state")
    }

    fn dequeue_request(kind: JobKind, worker_id: &str) -> DequeueRequest {
        DequeueRequest {
            kind,
            worker_id: worker_id.into(),
            lease_ttl: chrono::Duration::seconds(30),
            selector: None,
        }
    }

    fn noop_folder_actor(library_id: LibraryId) -> Arc<dyn FolderScanActor> {
        let movie_root_path = MovieRootPath::try_new_under_library_root(
            "/library",
            "/library/noop",
        )
        .unwrap();
        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path,
        });
        Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![],
                unknown_folders: vec![],
                media_files: vec![],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: "noop".into(),
                total_entries: 0,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![],
            children: vec![],
            summary: FolderScanSummary {
                context,
                discovered_files: 0,
                enqueued_subfolders: 0,
                excluded_paths: Vec::new(),
                listing_hash: "noop".into(),
                outcome: FolderScanOutcome::Empty,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>
    }

    #[tokio::test]
    async fn index_upsert_persists_timed_text_sidecar_upserts() {
        let temp = tempfile::TempDir::new().unwrap();
        let library_root = temp.path().join("library");
        let movie_root = library_root.join("Arrival");
        std::fs::create_dir_all(&movie_root).unwrap();
        let media_path = movie_root.join("Arrival.mkv");
        std::fs::write(&media_path, b"movie bytes").unwrap();
        std::fs::write(
            movie_root.join("Arrival.en.srt"),
            "1\n00:00:01,000 --> 00:00:02,000\nRuntime transcript\n",
        )
        .unwrap();

        let library_id =
            LibraryId(Uuid::from_u128(0x62900000000000000000000000000001));
        let movie_id =
            MovieID(Uuid::from_u128(0x62900000000000000000000000000002));
        let media_id = MediaID::Movie(movie_id);
        let media = movie_media(library_id, movie_id, media_path.clone());
        let media_file_id = match &media {
            Media::Movie(movie) => movie.file.id,
            _ => unreachable!("movie_media returns movie media"),
        };

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(16));
        let cursors = Arc::new(MemoryCursorRepository::default());
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver: Arc<dyn SeriesResolverPort> =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let actors = DispatcherActors::new(
            noop_folder_actor(library_id),
            Arc::new(StubAnalyzeActor),
            Arc::new(StubMetadataActor),
            Arc::new(MediaIndexActor { media }),
            Arc::new(StubImageActor),
        );
        let transcripts = Arc::new(RecordingTranscriptRepository::default());
        let transcript_repo: Arc<dyn TranscriptRepository> =
            transcripts.clone();
        let library_repo: Arc<dyn LibraryRepository> =
            Arc::new(StaticLibraryRepository {
                library: movie_library(library_id, vec![library_root.clone()]),
            });
        let ffprobe_path = library_root.join("ffprobe-empty-streams");
        std::fs::write(&ffprobe_path, "#!/bin/sh\nprintf '{\"streams\":[]}'\n")
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms =
                std::fs::metadata(&ffprobe_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&ffprobe_path, perms).unwrap();
        }

        let timed_text_config = TimedTextExtractionConfig {
            ffprobe_path,
            ffmpeg_path: library_root.join("missing-ffmpeg"),
            ..TimedTextExtractionConfig::default()
        };

        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            cursors,
            series_states,
            series_resolver,
            actors,
            CorrelationCache::default(),
        )
        .with_timed_text_extraction(
            library_repo,
            transcript_repo,
            timed_text_config,
        );
        let movie_root_str = movie_root.to_string_lossy().to_string();
        let library_root_str = library_root.to_string_lossy().to_string();
        let job = IndexUpsertJob {
            library_id,
            media_id,
            variant: VideoMediaType::Movie,
            hierarchy: AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
                movie_root_path: MovieRootPath::try_new_under_library_root(
                    &library_root_str,
                    movie_root_str,
                )
                .unwrap(),
                movie_id: Some(movie_id),
                extra_tag: None,
            }),
            node: ScanNodeKind::MovieFolder,
            path_norm: media_path.to_string_lossy().to_string(),
            idempotency_key: "timed-text-runtime-test".to_string(),
            change: IndexingChange::Created,
        };
        let parent_correlation =
            Uuid::from_u128(0x6290000000000000000000000000c001);
        let lease = lease_for_payload_with_correlation(
            JobPayload::IndexUpsert(job),
            parent_correlation,
        );

        let status = dispatcher.dispatch(&lease).await;

        assert_eq!(status, DispatchStatus::Success);
        assert!(transcripts.recorded().await.is_empty());
        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 1);
        assert_eq!(enqueued[0].correlation_id, Some(parent_correlation));
        let JobPayload::TranscriptExtract(transcript_job) =
            enqueued[0].payload.clone()
        else {
            panic!("expected transcript extraction follow-up");
        };
        assert_eq!(transcript_job.library_id, library_id);
        assert_eq!(transcript_job.media_id, media_id);
        assert_eq!(transcript_job.media_file_id, media_file_id);
        assert_eq!(
            transcript_job.trigger,
            TranscriptExtractTrigger::IndexUpsert
        );

        let transcript_lease = lease_for_enqueue_request(&enqueued[0]);
        let status = dispatcher.dispatch(&transcript_lease).await;

        assert_eq!(status, DispatchStatus::Success);
        let upserts = transcripts.recorded().await;
        assert_eq!(upserts.len(), 1);
        let (source, segments) = &upserts[0];
        assert_eq!(source.library_id, library_id);
        assert_eq!(source.media_id, media_id);
        assert_eq!(source.media_file_id, media_file_id);
        assert_eq!(
            source.source_kind,
            crate::api::types::intelligence::TimedTextSourceKind::Sidecar
        );
        assert!(source.source_key.starts_with("sidecar:"));
        assert_eq!(source.language_code, "en");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "Runtime transcript");
        assert!(!source.source_locator.to_string().contains("Arrival"));

        let statuses = transcripts.status_updates().await;
        assert_eq!(statuses.len(), 2);
        assert_eq!(statuses[0].status, TranscriptProcessingState::Running);
        assert_eq!(statuses[1].status, TranscriptProcessingState::Succeeded);
        assert_eq!(statuses[1].source_count, 1);
        assert_eq!(statuses[1].segment_count, 1);
    }

    #[tokio::test]
    async fn unchanged_cursor_folder_scan_emits_completion_without_followups() {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000000));
        let library_root = "/library";
        let movie_root_path = MovieRootPath::try_new_under_library_root(
            library_root,
            "/library/Stable Movie",
        )
        .unwrap();
        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path: movie_root_path.clone(),
        });
        let hierarchy = AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
            movie_root_path: movie_root_path.clone(),
            movie_id: None,
            extra_tag: None,
        });
        let listing_hash = "stable-listing".to_string();
        let previous_scan_at = Utc::now() - chrono::Duration::hours(2);
        let previous_modified_at = Utc::now() - chrono::Duration::hours(3);

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(16));
        let mut scan_rx = events.subscribe_scan();
        let cursors = Arc::new(MemoryCursorRepository::default());
        let cursor_id = ScanCursorId::new(
            library_id,
            &vec![PathBuf::from(context.folder_path_norm())],
        );
        cursors
            .upsert(ScanCursor {
                id: cursor_id.clone(),
                folder_path_norm: context.folder_path_norm().to_string(),
                listing_hash: listing_hash.clone(),
                entry_count: 2,
                last_scan_at: previous_scan_at,
                last_modified_at: Some(previous_modified_at),
                device_id: Some("old-device".into()),
            })
            .await
            .expect("seed matching cursor");

        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![PathBuf::from(
                    "/library/Stable Movie/Extras",
                )],
                unknown_folders: vec![],
                media_files: vec![PathBuf::from(
                    "/library/Stable Movie/feature.mkv",
                )],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: listing_hash.clone(),
                total_entries: 2,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![MediaFileDiscovered {
                library_id,
                path_norm: "/library/Stable Movie/feature.mkv".into(),
                fingerprint: MediaFingerprint {
                    device_id: None,
                    inode: Some(42),
                    size: 100,
                    mtime: 1_700_000_000,
                    weak_hash: Some("stable".into()),
                },
                classified_as: MediaKindHint::Movie,
                media_id: MediaID::new(VideoMediaType::Movie),
                variant: VideoMediaType::Movie,
                node: ScanNodeKind::MovieFolder,
                hierarchy,
                context: context.clone(),
                scan_reason: ScanReason::MaintenanceSweep,
            }],
            children: vec![FolderScanContext::Movie(MovieFolderScanContext {
                library_id,
                movie_root_path: MovieRootPath::try_new_under_library_root(
                    library_root,
                    "/library/Should Not Enqueue",
                )
                .unwrap(),
            })],
            summary: FolderScanSummary {
                context: context.clone(),
                discovered_files: 1,
                enqueued_subfolders: 1,
                excluded_paths: Vec::new(),
                listing_hash: listing_hash.clone(),
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;

        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
            Arc::new(StubMetadataActor) as Arc<dyn MetadataActor>,
            Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
            Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
        );
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            Arc::clone(&cursors),
            Arc::clone(&series_states),
            series_resolver,
            actors,
            CorrelationCache::default(),
        );

        let status = dispatcher
            .dispatch(&lease_for_payload(JobPayload::FolderScan(
                FolderScanJob {
                    context: context.clone(),
                    scan_reason: ScanReason::MaintenanceSweep,
                    enqueue_time: Utc::now(),
                    device_id: Some("device-unchanged".into()),
                },
            )))
            .await;

        assert!(matches!(status, DispatchStatus::Success));
        assert!(
            queue.enqueued().await.is_empty(),
            "unchanged cursor completion must not enqueue follow-up work"
        );

        let refreshed = cursors
            .get(&cursor_id)
            .await
            .expect("cursor read")
            .expect("cursor remains present");
        assert_eq!(refreshed.listing_hash, listing_hash);
        assert_eq!(refreshed.entry_count, 2);
        assert!(refreshed.last_scan_at >= previous_scan_at);
        assert_eq!(refreshed.last_modified_at, Some(previous_modified_at));
        assert_eq!(refreshed.device_id.as_deref(), Some("device-unchanged"));

        let mut completion_count = 0;
        let mut media_discovered_count = 0;
        let mut folder_discovered_count = 0;
        while let Ok(event) = scan_rx.try_recv() {
            match event {
                ScanEvent::FolderScanCompleted(summary) => {
                    completion_count += 1;
                    assert_eq!(
                        summary.context.folder_path_norm(),
                        "/library/Stable Movie"
                    );
                    assert_eq!(
                        summary.outcome,
                        FolderScanOutcome::UnchangedCursor
                    );
                }
                ScanEvent::MediaFileDiscovered(_) => {
                    media_discovered_count += 1
                }
                ScanEvent::FolderDiscovered { .. } => {
                    folder_discovered_count += 1
                }
                _ => {}
            }
        }
        assert_eq!(completion_count, 1);
        assert_eq!(media_discovered_count, 0);
        assert_eq!(folder_discovered_count, 0);
    }

    #[tokio::test]
    async fn failed_analyze_enqueue_keeps_folder_rescannable() {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000031));
        let movie_root_path = MovieRootPath::try_new_under_library_root(
            "/library",
            "/library/Flaky Movie",
        )
        .unwrap();
        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path: movie_root_path.clone(),
        });
        let listing_hash = "flaky-listing".to_string();

        let queue = Arc::new(RecordingQueue::default());
        queue.fail_media_analyze.store(true, Ordering::SeqCst);
        let events = Arc::new(InProcJobEventBus::new(16));
        let mut scan_rx = events.subscribe_scan();
        let cursors = Arc::new(MemoryCursorRepository::default());
        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![],
                unknown_folders: vec![],
                media_files: vec![PathBuf::from(
                    "/library/Flaky Movie/feature.mkv",
                )],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: listing_hash.clone(),
                total_entries: 1,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![MediaFileDiscovered {
                library_id,
                path_norm: "/library/Flaky Movie/feature.mkv".into(),
                fingerprint: MediaFingerprint {
                    device_id: None,
                    inode: None,
                    size: 1,
                    mtime: 1,
                    weak_hash: None,
                },
                classified_as: MediaKindHint::Movie,
                media_id: MediaID::new(VideoMediaType::Movie),
                variant: VideoMediaType::Movie,
                node: ScanNodeKind::MovieFolder,
                hierarchy: AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
                    movie_root_path,
                    movie_id: None,
                    extra_tag: None,
                }),
                context: context.clone(),
                scan_reason: ScanReason::HotChange,
            }],
            children: vec![],
            summary: FolderScanSummary {
                context: context.clone(),
                discovered_files: 1,
                enqueued_subfolders: 0,
                excluded_paths: Vec::new(),
                listing_hash: listing_hash.clone(),
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;
        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor),
            Arc::new(StubMetadataActor),
            Arc::new(StubIndexActor),
            Arc::new(StubImageActor),
        );
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            Arc::clone(&cursors),
            Arc::clone(&series_states),
            series_resolver,
            actors,
            CorrelationCache::default(),
        );
        let scan = || {
            lease_for_payload(JobPayload::FolderScan(FolderScanJob {
                context: context.clone(),
                scan_reason: ScanReason::HotChange,
                enqueue_time: Utc::now(),
                device_id: None,
            }))
        };
        let cursor_id = ScanCursorId::new(
            library_id,
            &vec![PathBuf::from(context.folder_path_norm())],
        );

        assert_eq!(dispatcher.dispatch(&scan()).await, DispatchStatus::Success);
        assert!(queue.enqueued().await.is_empty());
        let cursor = cursors
            .get(&cursor_id)
            .await
            .expect("cursor read")
            .expect("folder keeps a cursor for child tracking");
        assert!(
            cursor.listing_hash.is_empty(),
            "a folder with an unqueued file must not look unchanged"
        );
        while scan_rx.try_recv().is_ok() {}

        queue.fail_media_analyze.store(false, Ordering::SeqCst);
        assert_eq!(dispatcher.dispatch(&scan()).await, DispatchStatus::Success);

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 1);
        let JobPayload::MediaAnalyze(analyze) = &enqueued[0].payload else {
            panic!("expected the missed file to be analyzed on rescan");
        };
        assert_eq!(analyze.path_norm, "/library/Flaky Movie/feature.mkv");
        let mut outcomes = Vec::new();
        while let Ok(event) = scan_rx.try_recv() {
            if let ScanEvent::FolderScanCompleted(summary) = event {
                outcomes.push(summary.outcome);
            }
        }
        assert_eq!(outcomes, vec![FolderScanOutcome::Changed]);
        let cursor = cursors
            .get(&cursor_id)
            .await
            .expect("cursor read")
            .expect("cursor present");
        assert_eq!(cursor.listing_hash, listing_hash);
    }

    #[tokio::test]
    async fn child_burst_is_durable_before_bounded_discovery_events_lag() {
        const CHILD_COUNT: usize = 300;

        let parent_correlation =
            Uuid::from_u128(0x5760000000000000000000000000c022);
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000022));
        let parent_context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path: MovieRootPath::try_new_under_library_root(
                "/library",
                "/library/Burst Parent",
            )
            .unwrap(),
        });
        let children: Vec<_> = (0..CHILD_COUNT)
            .map(|index| {
                FolderScanContext::Movie(MovieFolderScanContext {
                    library_id,
                    movie_root_path: MovieRootPath::try_new_under_library_root(
                        "/library",
                        format!("/library/Child {index:03}"),
                    )
                    .unwrap(),
                })
            })
            .collect();
        let expected_paths: HashSet<_> = children
            .iter()
            .map(|child| child.folder_path_norm().to_string())
            .collect();

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(256));
        let mut scan_rx = events.subscribe_scan();
        let cursors = Arc::new(MemoryCursorRepository::default());
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: children
                    .iter()
                    .map(|child| PathBuf::from(child.folder_path_norm()))
                    .collect(),
                unknown_folders: vec![],
                media_files: vec![],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: "child-burst-listing".into(),
                total_entries: CHILD_COUNT,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![],
            children: children.clone(),
            summary: FolderScanSummary {
                context: parent_context.clone(),
                discovered_files: 0,
                enqueued_subfolders: CHILD_COUNT,
                excluded_paths: Vec::new(),
                listing_hash: "child-burst-listing".into(),
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;
        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor),
            Arc::new(StubMetadataActor),
            Arc::new(StubIndexActor),
            Arc::new(StubImageActor),
        );
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            cursors,
            Arc::clone(&series_states),
            series_resolver,
            actors,
            CorrelationCache::default(),
        );
        let lease = lease_for_payload_with_correlation(
            JobPayload::FolderScan(FolderScanJob {
                context: parent_context,
                scan_reason: ScanReason::BulkSeed,
                enqueue_time: Utc::now(),
                device_id: None,
            }),
            parent_correlation,
        );

        assert_eq!(dispatcher.dispatch(&lease).await, DispatchStatus::Success);

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), CHILD_COUNT);
        assert!(enqueued.iter().all(|request| {
            matches!(request.payload, JobPayload::FolderScan(_))
                && request.correlation_id == Some(parent_correlation)
        }));
        let durable_paths: HashSet<_> = enqueued
            .iter()
            .filter_map(|request| match &request.payload {
                JobPayload::FolderScan(job) => {
                    Some(job.context.folder_path_norm().to_string())
                }
                _ => None,
            })
            .collect();
        assert_eq!(durable_paths, expected_paths);

        let skipped = match scan_rx.recv().await {
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                skipped
            }
            other => {
                panic!("expected >256 discovery burst to lag, got {other:?}")
            }
        };
        assert!(skipped >= 45);

        let mut observed_marked_discoveries = 0;
        while let Ok(event) = scan_rx.try_recv() {
            if let ScanEvent::FolderDiscovered {
                durable_job_id,
                correlation_id,
                ..
            } = event
            {
                assert!(durable_job_id.is_some());
                assert_eq!(correlation_id, Some(parent_correlation));
                observed_marked_discoveries += 1;
            }
        }
        assert!(observed_marked_discoveries > 0);
    }

    #[tokio::test]
    async fn watcher_scan_of_unchanged_series_root_reaches_seasons() {
        const SEASON_PATH: &str = "/library/Show/Season 1";

        async fn scan_unchanged_series_root(
            reason: ScanReason,
        ) -> (Vec<EnqueueRequest>, Vec<ScanEvent>) {
            let library_id =
                LibraryId(Uuid::from_u128(0x57600000000000000000000000000041));
            let series_root_path = SeriesRootPath::try_new_under_library_root(
                "/library",
                "/library/Show",
            )
            .unwrap();
            let (season_folder_path, season_number) =
                SeasonFolderPath::try_new_under_series_root(
                    &series_root_path,
                    SEASON_PATH,
                )
                .unwrap();
            let context = FolderScanContext::Series(SeriesFolderScanContext {
                library_id,
                series_root_path: series_root_path.clone(),
            });
            let listing_hash = "stable-series-listing".to_string();

            let cursors = Arc::new(MemoryCursorRepository::default());
            cursors
                .upsert(ScanCursor {
                    id: ScanCursorId::new(
                        library_id,
                        &vec![PathBuf::from(context.folder_path_norm())],
                    ),
                    folder_path_norm: context.folder_path_norm().to_string(),
                    listing_hash: listing_hash.clone(),
                    entry_count: 1,
                    last_scan_at: Utc::now(),
                    last_modified_at: None,
                    device_id: None,
                })
                .await
                .expect("seed matching cursor");
            let folder_actor = Arc::new(StubFolderActor {
                plan: FolderListingPlan {
                    directories: vec![PathBuf::from(SEASON_PATH)],
                    unknown_folders: vec![],
                    media_files: vec![],
                    trailers: Vec::new(),
                    ancillary_files: vec![],
                    excluded_paths: Vec::new(),
                    generated_listing_hash: listing_hash.clone(),
                    total_entries: 1,
                    folder_missing: false,
                    anime_profile: false,
                    anime_names: Vec::new(),
                },
                discovered: vec![],
                children: vec![FolderScanContext::Season(
                    SeasonFolderScanContext {
                        library_id,
                        series_root_path,
                        season_folder_path,
                        season_number,
                    },
                )],
                summary: FolderScanSummary {
                    context: context.clone(),
                    discovered_files: 0,
                    enqueued_subfolders: 1,
                    excluded_paths: Vec::new(),
                    listing_hash,
                    outcome: FolderScanOutcome::Changed,
                    completed_at: Utc::now(),
                },
            }) as Arc<dyn FolderScanActor>;
            let actors = DispatcherActors::new(
                folder_actor,
                Arc::new(StubAnalyzeActor),
                Arc::new(StubMetadataActor),
                Arc::new(StubIndexActor),
                Arc::new(StubImageActor),
            );

            let queue = Arc::new(RecordingQueue::default());
            let events = Arc::new(InProcJobEventBus::new(16));
            let mut scan_rx = events.subscribe_scan();
            let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
                Arc::new(
                    Box::new(InMemorySeriesScanStateRepository::default()),
                );
            let series_resolver =
                Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
            let dispatcher = DefaultJobDispatcher::new(
                Arc::clone(&queue),
                Arc::clone(&events),
                cursors,
                series_states,
                series_resolver,
                actors,
                CorrelationCache::default(),
            );

            let status = dispatcher
                .dispatch(&lease_for_payload(JobPayload::FolderScan(
                    FolderScanJob {
                        context,
                        scan_reason: reason,
                        enqueue_time: Utc::now(),
                        device_id: None,
                    },
                )))
                .await;
            assert_eq!(status, DispatchStatus::Success, "{reason:?}");

            let mut published = Vec::new();
            while let Ok(event) = scan_rx.try_recv() {
                published.push(event);
            }
            (queue.enqueued().await, published)
        }

        fn folder_scan_paths(enqueued: &[EnqueueRequest]) -> Vec<String> {
            enqueued
                .iter()
                .filter_map(|request| match &request.payload {
                    JobPayload::FolderScan(job) => {
                        Some(job.context.folder_path_norm().to_string())
                    }
                    _ => None,
                })
                .collect()
        }

        for reason in [ScanReason::HotChange, ScanReason::WatcherOverflow] {
            let (enqueued, published) =
                scan_unchanged_series_root(reason).await;
            assert_eq!(
                folder_scan_paths(&enqueued),
                vec![SEASON_PATH.to_string()],
                "{reason:?} must rescan the season under an unchanged root"
            );
            assert!(
                published.iter().any(|event| matches!(
                    event,
                    ScanEvent::FolderDiscovered { context, .. }
                        if context.folder_path_norm() == SEASON_PATH
                )),
                "{reason:?} must publish the season discovery"
            );
        }

        let (enqueued, published) =
            scan_unchanged_series_root(ScanReason::MaintenanceSweep).await;
        assert!(
            enqueued.is_empty(),
            "maintenance still short-circuits an unchanged series root"
        );
        assert!(published.iter().any(|event| matches!(
            event,
            ScanEvent::FolderScanCompleted(summary)
                if summary.outcome == FolderScanOutcome::UnchangedCursor
        )));
    }

    #[tokio::test]
    async fn series_root_scan_enqueues_resolve_and_season_discovery() {
        let parent_correlation =
            Uuid::from_u128(0x5760000000000000000000000000c020);
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000001));
        let library_root = "/library";
        let series_root_path = SeriesRootPath::try_new_under_library_root(
            library_root,
            "/library/Deterministic Show",
        )
        .unwrap();
        let (season_folder_path, season_number) =
            SeasonFolderPath::try_new_under_series_root(
                &series_root_path,
                "/library/Deterministic Show/Season 1",
            )
            .unwrap();

        let series_context =
            FolderScanContext::Series(SeriesFolderScanContext {
                library_id,
                series_root_path: series_root_path.clone(),
            });
        let season_context =
            FolderScanContext::Season(SeasonFolderScanContext {
                library_id,
                series_root_path: series_root_path.clone(),
                season_folder_path: season_folder_path.clone(),
                season_number,
            });

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(16));
        let mut job_rx = events.subscribe();
        let mut scan_rx = events.subscribe_scan();
        let cursors = Arc::new(MemoryCursorRepository::default());
        let correlations = CorrelationCache::default();
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));

        let listing_hash = "series-root-listing".to_string();
        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![PathBuf::from(season_folder_path.as_str())],
                unknown_folders: vec![],
                media_files: vec![],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: listing_hash.clone(),
                total_entries: 1,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![],
            children: vec![season_context.clone()],
            summary: FolderScanSummary {
                context: series_context.clone(),
                discovered_files: 0,
                enqueued_subfolders: 1,
                excluded_paths: Vec::new(),
                listing_hash,
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;

        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
            Arc::new(StubMetadataActor) as Arc<dyn MetadataActor>,
            Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
            Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
        );
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            Arc::clone(&cursors),
            Arc::clone(&series_states),
            series_resolver,
            actors,
            correlations.clone(),
        );

        let lease = lease_for_payload_with_correlation(
            JobPayload::FolderScan(FolderScanJob {
                context: series_context.clone(),
                scan_reason: ScanReason::BulkSeed,
                enqueue_time: Utc::now(),
                device_id: None,
            }),
            parent_correlation,
        );

        let status = dispatcher.dispatch(&lease).await;
        assert!(matches!(status, DispatchStatus::Success));

        let state = series_states
            .get(library_id, &series_root_path)
            .await
            .expect("series state lookup")
            .expect("series state recorded");
        assert!(matches!(state.status, SeriesScanStatus::Discovered));

        let enqueued = queue.enqueued().await;
        assert_eq!(
            enqueued.len(),
            2,
            "series root scan durably enqueues resolve and season scan"
        );
        let JobPayload::SeriesResolve(series_job) = &enqueued[0].payload else {
            panic!("expected SeriesResolve follow-up");
        };
        assert_eq!(series_job.library_id, library_id);
        assert_eq!(series_job.series_root_path, series_root_path);
        assert_eq!(series_job.folder_name, "Deterministic Show");
        assert!(matches!(series_job.scan_reason, ScanReason::BulkSeed));
        assert_eq!(enqueued[0].correlation_id, Some(parent_correlation));
        assert!(matches!(enqueued[1].payload, JobPayload::FolderScan(_)));
        assert_eq!(enqueued[1].correlation_id, Some(parent_correlation));

        let mut saw_series_resolve_enqueue = false;
        while let Ok(event) = job_rx.try_recv() {
            if let JobEventPayload::Enqueued {
                job_id,
                kind: JobKind::SeriesResolve,
                ..
            } = event.payload
            {
                assert_ne!(event.meta.correlation_id, Uuid::nil());
                assert_eq!(
                    correlations.fetch(&job_id).await,
                    Some(event.meta.correlation_id)
                );
                saw_series_resolve_enqueue = true;
            }
        }
        assert!(
            saw_series_resolve_enqueue,
            "SeriesResolve enqueue event should be published"
        );

        let mut saw_season_discovered = false;
        let mut saw_completion = false;
        while let Ok(event) = scan_rx.try_recv() {
            match event {
                ScanEvent::FolderDiscovered {
                    context,
                    reason,
                    correlation_id,
                    durable_job_id,
                } => {
                    assert!(matches!(reason, ScanReason::BulkSeed));
                    assert_eq!(correlation_id, Some(parent_correlation));
                    assert!(durable_job_id.is_some());
                    let FolderScanContext::Season(ctx) = *context else {
                        panic!("expected season FolderDiscovered context");
                    };
                    assert_eq!(ctx.library_id, library_id);
                    assert_eq!(ctx.series_root_path, series_root_path);
                    assert_eq!(ctx.season_folder_path, season_folder_path);
                    assert_eq!(ctx.season_number, 1);
                    saw_season_discovered = true;
                }
                ScanEvent::FolderScanCompleted(summary) => {
                    assert_eq!(
                        summary.context.folder_path_norm(),
                        series_root_path.as_str()
                    );
                    saw_completion = true;
                }
                _ => {}
            }
        }
        assert!(
            saw_completion,
            "series root completion event is deterministic"
        );
        assert!(
            saw_season_discovered,
            "season folder discovery should be emitted deterministically"
        );

        let episode_path = "/library/Deterministic Show/Season 1/S01E01.mkv";
        let analyze_lease = lease_for_payload_with_correlation(
            JobPayload::MediaAnalyze(media_analyze_episode_job(
                library_id,
                series_root_path.clone(),
                "Deterministic Show",
                episode_path,
                1,
            )),
            parent_correlation,
        );
        assert_eq!(
            dispatcher.dispatch(&analyze_lease).await,
            DispatchStatus::Success
        );
        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 3);
        assert!(matches!(enqueued[2].payload, JobPayload::EpisodeMatch(_)));
        assert!(enqueued[2].dependency_key.is_some());
        assert_eq!(enqueued[2].correlation_id, Some(parent_correlation));

        let resolve_lease = lease_for_enqueue_request(&enqueued[0]);
        assert_eq!(
            dispatcher.dispatch(&resolve_lease).await,
            DispatchStatus::Success
        );
        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 4);
        assert!(matches!(enqueued[3].payload, JobPayload::IndexUpsert(_)));
        assert_eq!(enqueued[3].correlation_id, Some(parent_correlation));

        let episode_lease = lease_for_enqueue_request(&enqueued[2]);
        assert_eq!(
            dispatcher.dispatch(&episode_lease).await,
            DispatchStatus::Success
        );
        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 5);
        assert!(matches!(enqueued[4].payload, JobPayload::MetadataEnrich(_)));
        assert_eq!(enqueued[4].correlation_id, Some(parent_correlation));
    }

    /// A job can begin before somebody takes its folder out of the library.
    #[test]
    fn a_file_that_another_library_has_by_now_is_no_problem() {
        let refused = MediaError::Conflict(ANOTHER_LIBRARY_HAS_IT.into());
        assert_eq!(classify_media_error(refused), DispatchStatus::Success);
    }

    /// Two versions of a film can be stored at the same time.
    #[test]
    fn a_file_whose_title_changed_meanwhile_is_tried_again() {
        let changed = MediaError::Internal(TITLE_CHANGED.into());
        let again = classify_media_error(changed);
        assert!(matches!(again, DispatchStatus::Retry { .. }), "{again:?}");
    }

    #[tokio::test]
    async fn movie_pipeline_followups_inherit_parent_correlation() {
        struct MetadataWithImageActor;

        #[async_trait]
        impl MetadataActor for MetadataWithImageActor {
            async fn enrich(
                &self,
                command: MetadataCommand,
            ) -> Result<MediaReadyForIndex> {
                Ok(MediaReadyForIndex {
                    library_id: command.job.library_id,
                    media_id: command.job.media_id,
                    variant: command.job.variant,
                    hierarchy: command.job.hierarchy.clone(),
                    node: command.job.node.clone(),
                    normalized_title: None,
                    analyzed: command.analyzed,
                    prepared_at: Utc::now(),
                    image_jobs: vec![ImageFetchJob {
                        library_id: command.job.library_id,
                        iid: Uuid::from_u128(
                            0x5760000000000000000000000000a021,
                        ),
                        imz: ImageSize::poster(),
                        priority_hint: ImageFetchPriority::Poster,
                    }],
                })
            }
        }

        let parent_correlation =
            Uuid::from_u128(0x5760000000000000000000000000c021);
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000021));
        let library_root = "/library";
        let movie_root_path = MovieRootPath::try_new_under_library_root(
            library_root,
            "/library/Correlated Movie",
        )
        .unwrap();
        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path: movie_root_path.clone(),
        });
        let media_path = "/library/Correlated Movie/movie.mkv";
        let media_id = MediaID::new(VideoMediaType::Movie);
        let hierarchy = AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
            movie_root_path,
            movie_id: None,
            extra_tag: None,
        });

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(32));
        let cursors = Arc::new(MemoryCursorRepository::default());
        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let folder_actor = Arc::new(StubFolderActor {
            plan: FolderListingPlan {
                directories: vec![],
                unknown_folders: vec![],
                media_files: vec![PathBuf::from(media_path)],
                trailers: Vec::new(),
                ancillary_files: vec![],
                excluded_paths: Vec::new(),
                generated_listing_hash: "correlated-movie-listing".into(),
                total_entries: 1,
                folder_missing: false,
                anime_profile: false,
                anime_names: Vec::new(),
            },
            discovered: vec![MediaFileDiscovered {
                library_id,
                path_norm: media_path.into(),
                fingerprint: MediaFingerprint::default(),
                classified_as: MediaKindHint::Movie,
                media_id,
                variant: VideoMediaType::Movie,
                node: ScanNodeKind::MovieFolder,
                hierarchy,
                context: context.clone(),
                scan_reason: ScanReason::BulkSeed,
            }],
            children: vec![],
            summary: FolderScanSummary {
                context: context.clone(),
                discovered_files: 1,
                enqueued_subfolders: 0,
                excluded_paths: Vec::new(),
                listing_hash: "correlated-movie-listing".into(),
                outcome: FolderScanOutcome::Changed,
                completed_at: Utc::now(),
            },
        }) as Arc<dyn FolderScanActor>;
        let actors = DispatcherActors::new(
            folder_actor,
            Arc::new(StubAnalyzeActor),
            Arc::new(MetadataWithImageActor),
            Arc::new(StubIndexActor),
            Arc::new(StubImageActor),
        );
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            events,
            cursors,
            series_states,
            series_resolver,
            actors,
            CorrelationCache::default(),
        );

        let folder_lease = lease_for_payload_with_correlation(
            JobPayload::FolderScan(FolderScanJob {
                context,
                scan_reason: ScanReason::BulkSeed,
                enqueue_time: Utc::now(),
                device_id: None,
            }),
            parent_correlation,
        );
        assert_eq!(
            dispatcher.dispatch(&folder_lease).await,
            DispatchStatus::Success
        );

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 1);
        assert!(matches!(enqueued[0].payload, JobPayload::MediaAnalyze(_)));
        assert_eq!(enqueued[0].correlation_id, Some(parent_correlation));
        assert_eq!(enqueued[0].parent_job_id, Some(folder_lease.job.id));

        let analyze_lease = lease_for_enqueue_request(&enqueued[0]);
        assert_eq!(
            dispatcher.dispatch(&analyze_lease).await,
            DispatchStatus::Success
        );

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 2);
        assert!(matches!(enqueued[1].payload, JobPayload::MetadataEnrich(_)));
        assert_eq!(enqueued[1].correlation_id, Some(parent_correlation));
        assert_eq!(enqueued[1].parent_job_id, Some(analyze_lease.job.id));

        let metadata_lease = lease_for_enqueue_request(&enqueued[1]);
        assert_eq!(
            dispatcher.dispatch(&metadata_lease).await,
            DispatchStatus::Success
        );

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 4);
        assert!(matches!(enqueued[2].payload, JobPayload::ImageFetch(_)));
        assert!(matches!(enqueued[3].payload, JobPayload::IndexUpsert(_)));
        assert!(enqueued[2..].iter().all(
            |request| request.parent_job_id == Some(metadata_lease.job.id)
        ));
        assert!(
            enqueued[2..]
                .iter()
                .all(|request| request.correlation_id
                    == Some(parent_correlation))
        );
    }

    #[tokio::test]
    async fn correlation_ids_are_stable_across_merge_dequeue_and_completion() {
        let correlations = CorrelationCache::default();
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000002));
        let movie_root_path = MovieRootPath::try_new_under_library_root(
            "/library",
            "/library/Correlation",
        )
        .unwrap();
        let payload = JobPayload::FolderScan(FolderScanJob {
            context: FolderScanContext::Movie(MovieFolderScanContext {
                library_id,
                movie_root_path,
            }),
            scan_reason: ScanReason::UserRequested,
            enqueue_time: Utc::now(),
            device_id: None,
        });
        let priority = JobPriority::P1;
        let handle = JobHandle::accepted(JobId::new(), &payload, priority);
        let provided = Uuid::from_u128(0x5760000000000000000000000000c011);

        let enqueued_event = JobEvent::from_handle(
            &handle,
            Some(provided),
            JobEventPayload::Enqueued {
                job_id: handle.job_id,
                kind: payload.kind(),
                priority,
            },
            None,
        );
        correlations
            .remember(handle.job_id, enqueued_event.meta.correlation_id)
            .await;
        assert_eq!(enqueued_event.meta.correlation_id, provided);

        let merged = JobHandle::merged(handle.job_id, &payload, priority);
        let merge_event = JobEvent::from_handle(
            &merged,
            correlations.fetch(&handle.job_id).await,
            JobEventPayload::Merged {
                existing_job_id: handle.job_id,
                merged_job_id: merged.job_id,
                kind: payload.kind(),
                priority,
            },
            None,
        );
        correlations
            .remember_if_absent(merged.job_id, merge_event.meta.correlation_id)
            .await;
        assert_eq!(merge_event.meta.correlation_id, provided);

        let dequeue_event = JobEvent::from_job(
            Some(correlations.fetch_or_generate(handle.job_id).await),
            payload.library_id(),
            handle.dedupe_key.clone(),
            None,
            JobEventPayload::Dequeued {
                job_id: handle.job_id,
                kind: payload.kind(),
                priority,
                lease_id: LeaseId::new(),
            },
        );
        assert_eq!(dequeue_event.meta.correlation_id, provided);

        let completed_event = JobEvent::from_job(
            Some(correlations.take_or_generate(handle.job_id).await),
            payload.library_id(),
            handle.dedupe_key.clone(),
            None,
            JobEventPayload::Completed {
                job_id: handle.job_id,
                kind: payload.kind(),
                priority,
            },
        );
        assert_eq!(completed_event.meta.correlation_id, provided);
        assert!(correlations.fetch(&handle.job_id).await.is_none());

        let generated_handle =
            JobHandle::accepted(JobId::new(), &payload, JobPriority::P2);
        let generated_enqueue = JobEvent::from_handle(
            &generated_handle,
            None,
            JobEventPayload::Enqueued {
                job_id: generated_handle.job_id,
                kind: payload.kind(),
                priority: JobPriority::P2,
            },
            None,
        );
        assert_ne!(generated_enqueue.meta.correlation_id, Uuid::nil());
        correlations
            .remember(
                generated_handle.job_id,
                generated_enqueue.meta.correlation_id,
            )
            .await;
        let generated_completion =
            correlations.take_or_generate(generated_handle.job_id).await;
        assert_eq!(generated_completion, generated_enqueue.meta.correlation_id);
        assert!(correlations.fetch(&generated_handle.job_id).await.is_none());
    }

    #[tokio::test]
    async fn post_enqueue_recheck_repairs_episode_dependency_lost_wakeup() {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000023));
        let correlation_id =
            Uuid::from_u128(0x5760000000000000000000000000c023);
        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Lost Wakeup Show",
        )
        .unwrap();
        let dependency_key = DependencyKey::series_root(&series_root_path);
        let series_ref = SeriesRef {
            id: SeriesID(Uuid::from_u128(0x5760000000000000000000000000a023)),
            slug: Some("lost-wakeup-show".into()),
            title: Some("Lost Wakeup Show".into()),
        };

        let states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let queue = Arc::new(RecordingQueue::default());
        queue
            .resolve_before_episode_insert(ResolveBeforeEpisodeInsert {
                states: Arc::clone(&states),
                library_id,
                series_root_path: series_root_path.clone(),
                series_ref,
            })
            .await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let cursors = Arc::new(MemoryCursorRepository::default());
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&states)));
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            events,
            cursors,
            Arc::clone(&states),
            series_resolver,
            DispatcherActors::new(
                noop_folder_actor(library_id),
                Arc::new(StubAnalyzeActor),
                Arc::new(StubMetadataActor),
                Arc::new(StubIndexActor),
                Arc::new(StubImageActor),
            ),
            CorrelationCache::default(),
        );

        let status = dispatcher
            .dispatch(&lease_for_payload_with_correlation(
                JobPayload::MediaAnalyze(media_analyze_episode_job(
                    library_id,
                    series_root_path.clone(),
                    "Lost Wakeup Show",
                    "/library/Lost Wakeup Show/Season 1/S01E01.mkv",
                    1,
                )),
                correlation_id,
            ))
            .await;
        assert_eq!(status, DispatchStatus::Success);

        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 1);
        assert!(matches!(enqueued[0].payload, JobPayload::EpisodeMatch(_)));
        assert_eq!(enqueued[0].correlation_id, Some(correlation_id));
        assert_eq!(enqueued[0].dependency_key, Some(dependency_key.clone()));
        assert_eq!(
            queue.released_dependencies.lock().await.as_slice(),
            &[(library_id, dependency_key)],
            "the atomic post-enqueue repair must repeat the dependency release"
        );
        assert_eq!(
            queue.dependency_operation_order.lock().await.as_slice(),
            &[
                "resolver_release_before_insert",
                "deferred_episode_insert",
                "atomic_post_enqueue_release",
            ],
            "the repair release must happen after the losing deferred insert"
        );
        assert!(
            states
                .get(library_id, &series_root_path)
                .await
                .unwrap()
                .is_some_and(|state| state.is_resolved())
        );
    }

    #[tokio::test]
    async fn atomic_post_enqueue_repair_rejects_stale_failed_generation() {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000024));
        let correlation_id =
            Uuid::from_u128(0x5760000000000000000000000000c024);
        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Retry Enrollment Show",
        )
        .unwrap();
        let states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        states
            .mark_failed(
                library_id,
                series_root_path.clone(),
                "historical failure".into(),
            )
            .await
            .expect("seed historical terminal state");

        let terminal_observed = Arc::new(tokio::sync::Barrier::new(2));
        let resume = Arc::new(tokio::sync::Barrier::new(2));
        let queue = Arc::new(RecordingQueue::default());
        queue
            .pause_terminal_release_after_observation(
                Arc::clone(&states),
                TerminalReleasePause {
                    terminal_observed: Arc::clone(&terminal_observed),
                    resume: Arc::clone(&resume),
                },
            )
            .await;

        let events = Arc::new(InProcJobEventBus::new(64));
        let cursors = Arc::new(MemoryCursorRepository::default());
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&states)));
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            events,
            cursors,
            Arc::clone(&states),
            series_resolver,
            DispatcherActors::new(
                noop_folder_actor(library_id),
                Arc::new(StubAnalyzeActor),
                Arc::new(StubMetadataActor),
                Arc::new(StubIndexActor),
                Arc::new(StubImageActor),
            ),
            CorrelationCache::default(),
        );
        let dispatch_root = series_root_path.clone();
        let dispatch = tokio::spawn(async move {
            dispatcher
                .dispatch(&lease_for_payload_with_correlation(
                    JobPayload::MediaAnalyze(media_analyze_episode_job(
                        library_id,
                        dispatch_root,
                        "Retry Enrollment Show",
                        "/library/Retry Enrollment Show/Season 1/S01E01.mkv",
                        1,
                    )),
                    correlation_id,
                ))
                .await
        });

        // The queue authority has observed the old terminal state but has not
        // committed a release. Enroll the retry before allowing its locked
        // validation/promotion operation to continue.
        terminal_observed.wait().await;
        states
            .enroll_resolution_generation(
                library_id,
                series_root_path.clone(),
                Some(SeriesHint {
                    title: "Retry Enrollment Show".into(),
                    slug: Some("retry-enrollment-show".into()),
                    year: None,
                    region: None,
                }),
            )
            .await
            .expect("enroll fresh resolver generation");
        resume.wait().await;

        assert_eq!(dispatch.await.unwrap(), DispatchStatus::Success);
        assert!(
            queue.released_dependencies.lock().await.is_empty(),
            "stale failure must not release the freshly enrolled generation"
        );
        assert_eq!(
            queue.dependency_operation_order.lock().await.as_slice(),
            &["stale_terminal_observed", "atomic_release_rejected"]
        );
        assert_eq!(
            states
                .get(library_id, &series_root_path)
                .await
                .expect("state lookup")
                .expect("retry enrollment exists")
                .status,
            SeriesScanStatus::Discovered
        );
    }

    #[tokio::test]
    async fn series_resolve_dead_letter_defers_release_to_queue_transition() {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000025));
        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Dead Letter Retry Show",
        )
        .unwrap();
        let dependency_key = DependencyKey::series_root(&series_root_path);
        let states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        states
            .enroll_resolution_generation(
                library_id,
                series_root_path.clone(),
                Some(series_hint("Dead Letter Retry Show")),
            )
            .await
            .expect("enroll initial resolver generation");

        let queue = Arc::new(RecordingQueue::default());
        queue.observe_series_states(Arc::clone(&states)).await;
        queue
            .enqueue(
                EnqueueRequest::new(
                    JobPriority::P0,
                    JobPayload::EpisodeMatch(episode_match_job(
                        library_id,
                        series_root_path.clone(),
                        "Dead Letter Retry Show",
                        "/library/Dead Letter Retry Show/Season 1/S01E01.mkv",
                        1,
                    )),
                )
                .with_dependency(dependency_key.clone()),
            )
            .await
            .expect("enqueue deferred episode match");

        let failure_persisted = Arc::new(tokio::sync::Barrier::new(2));
        let resume = Arc::new(tokio::sync::Barrier::new(2));
        let series_resolver =
            Arc::new(FailingSeriesResolver::paused_after_failure_persistence(
                Arc::clone(&states),
                FailurePersistencePause {
                    failure_persisted: Arc::clone(&failure_persisted),
                    resume: Arc::clone(&resume),
                },
            ));
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::new(InProcJobEventBus::new(64)),
            Arc::new(MemoryCursorRepository::default()),
            Arc::clone(&states),
            series_resolver,
            DispatcherActors::new(
                noop_folder_actor(library_id),
                Arc::new(StubAnalyzeActor),
                Arc::new(StubMetadataActor),
                Arc::new(StubIndexActor),
                Arc::new(StubImageActor),
            ),
            CorrelationCache::default(),
        );
        let dispatch_root = series_root_path.clone();
        let dispatch = tokio::spawn(async move {
            dispatcher
                .dispatch(&lease_for_payload(JobPayload::SeriesResolve(
                    SeriesResolveJob {
                        library_id,
                        series_root_path: dispatch_root,
                        hint: Some(series_hint("Dead Letter Retry Show")),
                        folder_name: "Dead Letter Retry Show".into(),
                        scan_reason: ScanReason::BulkSeed,
                    },
                )))
                .await
        });

        // The old resolver has durably marked its generation Failed, but has
        // not started dependency release. Enroll the retry in that window.
        failure_persisted.wait().await;
        assert_eq!(
            states
                .get(library_id, &series_root_path)
                .await
                .expect("state lookup")
                .expect("failed state exists")
                .status,
            SeriesScanStatus::Failed
        );
        states
            .enroll_resolution_generation(
                library_id,
                series_root_path.clone(),
                Some(series_hint("Dead Letter Retry Show")),
            )
            .await
            .expect("enroll retry generation");
        resume.wait().await;

        assert_eq!(
            dispatch.await.expect("dispatcher task"),
            DispatchStatus::DeadLetter {
                error: "series provider rejected resolver input".into(),
            }
        );
        assert!(
            queue.released_dependencies.lock().await.is_empty(),
            "the failed generation must not release dependencies for its retry"
        );
        assert!(queue.dependency_operation_order.lock().await.is_empty());
        let enqueued = queue.enqueued().await;
        assert_eq!(enqueued.len(), 1);
        assert_eq!(enqueued[0].dependency_key, Some(dependency_key));
        assert_eq!(
            states
                .get(library_id, &series_root_path)
                .await
                .expect("state lookup")
                .expect("retry state exists")
                .status,
            SeriesScanStatus::Discovered
        );
    }

    #[tokio::test]
    async fn series_resolve_failure_persistence_error_retries_without_release()
    {
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000026));
        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Persistence Failure Show",
        )
        .unwrap();
        let states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        states
            .enroll_resolution_generation(
                library_id,
                series_root_path.clone(),
                Some(series_hint("Persistence Failure Show")),
            )
            .await
            .expect("enroll resolver generation");

        let queue = Arc::new(RecordingQueue::default());
        queue.observe_series_states(Arc::clone(&states)).await;
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::new(InProcJobEventBus::new(64)),
            Arc::new(MemoryCursorRepository::default()),
            Arc::clone(&states),
            Arc::new(FailingSeriesResolver::new(Arc::clone(&states), true)),
            DispatcherActors::new(
                noop_folder_actor(library_id),
                Arc::new(StubAnalyzeActor),
                Arc::new(StubMetadataActor),
                Arc::new(StubIndexActor),
                Arc::new(StubImageActor),
            ),
            CorrelationCache::default(),
        );

        let status = dispatcher
            .dispatch(&lease_for_payload(JobPayload::SeriesResolve(
                SeriesResolveJob {
                    library_id,
                    series_root_path: series_root_path.clone(),
                    hint: Some(series_hint("Persistence Failure Show")),
                    folder_name: "Persistence Failure Show".into(),
                    scan_reason: ScanReason::BulkSeed,
                },
            )))
            .await;

        assert_eq!(
            status,
            DispatchStatus::Retry {
                error: "series failure persistence unavailable".into(),
            },
            "the durable-state error must supersede the resolver dead-letter"
        );
        assert!(queue.released_dependencies.lock().await.is_empty());
        assert!(queue.dependency_operation_order.lock().await.is_empty());
        assert_eq!(
            states
                .get(library_id, &series_root_path)
                .await
                .expect("state lookup")
                .expect("nonterminal state remains")
                .status,
            SeriesScanStatus::Discovered
        );
    }

    #[tokio::test]
    async fn episode_match_dependency_key_defers_until_release() {
        let Some(pool) = postgres_pool_or_skip(
            "episode_match_dependency_key_defers_until_release",
        )
        .await
        else {
            return;
        };
        let _db_guard = DB_TEST_LOCK.lock().await;
        let queue = PostgresQueueService::new(pool.clone())
            .await
            .expect("queue init");
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000003));
        upsert_library(
            &pool,
            library_id,
            "Episode Match Gating",
            LibraryType::Series,
            vec!["/library".into()],
        )
        .await
        .expect("seed series library");
        clear_queue_rows(&pool, library_id).await;

        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Gated Show",
        )
        .unwrap();
        let dependency_key = DependencyKey::series_root(&series_root_path);
        let mut request = EnqueueRequest::new(
            JobPriority::P0,
            JobPayload::EpisodeMatch(episode_match_job(
                library_id,
                series_root_path.clone(),
                "Gated Show",
                "/library/Gated Show/Season 1/S01E01.mkv",
                1,
            )),
        )
        .with_dependency(dependency_key.clone());
        let correlation_id =
            Uuid::from_u128(0x5760000000000000000000000000c012);
        request.correlation_id = Some(correlation_id);

        let handle = queue.enqueue(request).await.expect("enqueue deferred");
        assert!(handle.accepted);
        assert_eq!(job_state(&pool, handle.job_id).await, "deferred");
        assert_eq!(
            job_correlation_id(&pool, handle.job_id).await,
            Some(correlation_id)
        );

        let before_release = queue
            .dequeue(dequeue_request(JobKind::EpisodeMatch, "before-release"))
            .await
            .expect("dequeue before release");
        assert!(
            before_release.is_none(),
            "deferred EpisodeMatch must not dequeue before dependency release"
        );

        let released = queue
            .release_dependency(library_id, &dependency_key)
            .await
            .expect("release dependency");
        assert_eq!(released, 1, "exactly one matching dependency is released");

        let lease = queue
            .dequeue(dequeue_request(JobKind::EpisodeMatch, "after-release"))
            .await
            .expect("dequeue after release")
            .expect("EpisodeMatch should be ready after release");
        assert_eq!(lease.job.id, handle.job_id);
        assert_eq!(lease.job.correlation_id, Some(correlation_id));
        assert!(lease.job.dependency_key.is_none());

        queue
            .complete(lease.lease_id)
            .await
            .expect("complete episode match");
        assert_eq!(job_state(&pool, handle.job_id).await, "completed");
        assert_eq!(
            active_episode_matches_for_series(
                &pool,
                library_id,
                &series_root_path
            )
            .await,
            0,
            "completed dependency-gated EpisodeMatch leaves no active row"
        );
    }

    #[tokio::test]
    async fn series_resolve_releases_episode_match_and_reaches_index() {
        let Some(pool) = postgres_pool_or_skip(
            "series_resolve_releases_matching_episode_match_and_pipeline_reaches_index",
        )
        .await
        else {
            return;
        };
        let _db_guard = DB_TEST_LOCK.lock().await;
        let queue = Arc::new(
            PostgresQueueService::new(pool.clone())
                .await
                .expect("queue init"),
        );
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_rx = events.subscribe();
        let cursors = Arc::new(MemoryCursorRepository::default());
        let correlations = CorrelationCache::default();
        let library_id =
            LibraryId(Uuid::from_u128(0x57600000000000000000000000000004));
        upsert_library(
            &pool,
            library_id,
            "Series Resolve Pipeline",
            LibraryType::Series,
            vec!["/library".into()],
        )
        .await
        .expect("seed series library");
        clear_queue_rows(&pool, library_id).await;

        let series_root_path = SeriesRootPath::try_new_under_library_root(
            "/library",
            "/library/Pipeline Show",
        )
        .unwrap();
        let other_series_root_path =
            SeriesRootPath::try_new_under_library_root(
                "/library",
                "/library/Other Pipeline Show",
            )
            .unwrap();
        let episode_path = "/library/Pipeline Show/Season 1/S01E01.mkv";
        let other_episode_path =
            "/library/Other Pipeline Show/Season 1/S01E01.mkv";
        let other_dependency =
            DependencyKey::series_root(&other_series_root_path);
        queue
            .enqueue(
                EnqueueRequest::new(
                    JobPriority::P0,
                    JobPayload::EpisodeMatch(episode_match_job(
                        library_id,
                        other_series_root_path.clone(),
                        "Other Pipeline Show",
                        other_episode_path,
                        1,
                    )),
                )
                .with_dependency(other_dependency.clone()),
            )
            .await
            .expect("enqueue unrelated deferred EpisodeMatch");

        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
        let series_resolver =
            Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));
        let actors = DispatcherActors::new(
            noop_folder_actor(library_id),
            Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
            Arc::new(StubMetadataActor) as Arc<dyn MetadataActor>,
            Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
            Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
        );
        let dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            Arc::clone(&cursors),
            Arc::clone(&series_states),
            series_resolver,
            actors,
            correlations.clone(),
        );

        let media_analyze = media_analyze_episode_job(
            library_id,
            series_root_path.clone(),
            "Pipeline Show",
            episode_path,
            1,
        );
        let media_analyze =
            lease_from_queue(&queue, JobPayload::MediaAnalyze(media_analyze))
                .await;
        let status = dispatcher.dispatch(&media_analyze).await;
        assert!(matches!(status, DispatchStatus::Success));
        assert_eq!(
            episode_matches_for_series_in_state(
                &pool,
                library_id,
                &series_root_path,
                "deferred"
            )
            .await,
            1,
            "episode analyze defers EpisodeMatch behind series_root dependency"
        );
        assert!(
            queue
                .dequeue(dequeue_request(JobKind::EpisodeMatch, "blocked"))
                .await
                .expect("blocked dequeue")
                .is_none(),
            "EpisodeMatch cannot dequeue before SeriesResolve releases its dependency"
        );

        let series_resolve = SeriesResolveJob {
            library_id,
            series_root_path: series_root_path.clone(),
            hint: Some(series_hint("Pipeline Show")),
            folder_name: "Pipeline Show".into(),
            scan_reason: ScanReason::BulkSeed,
        };
        let series_resolve =
            lease_from_queue(&queue, JobPayload::SeriesResolve(series_resolve))
                .await;
        let status = dispatcher.dispatch(&series_resolve).await;
        assert!(matches!(status, DispatchStatus::Success));
        assert_eq!(
            episode_matches_for_series_in_state(
                &pool,
                library_id,
                &series_root_path,
                "ready"
            )
            .await,
            1,
            "SeriesResolve releases the matching series_root dependency"
        );
        assert_eq!(
            episode_matches_for_series_in_state(
                &pool,
                library_id,
                &other_series_root_path,
                "deferred"
            )
            .await,
            1,
            "SeriesResolve must not release another series root dependency"
        );

        let episode_lease = queue
            .dequeue(dequeue_request(JobKind::EpisodeMatch, "episode"))
            .await
            .expect("episode dequeue")
            .expect("released EpisodeMatch");
        let JobPayload::EpisodeMatch(episode_job) = &episode_lease.job.payload
        else {
            panic!("expected EpisodeMatch payload");
        };
        assert_eq!(episode_job.path_norm, episode_path);
        assert_eq!(episode_job.hierarchy.series_root_path, series_root_path);
        let episode_correlation = correlations
            .fetch_persisted_or_generate(
                episode_lease.job.id,
                episode_lease.job.correlation_id,
            )
            .await;
        assert_ne!(episode_correlation, Uuid::nil());

        let status = dispatcher.dispatch(&episode_lease).await;
        assert!(matches!(status, DispatchStatus::Success));
        queue
            .complete(episode_lease.lease_id)
            .await
            .expect("complete EpisodeMatch");
        assert_eq!(
            correlations
                .take_persisted_or_generate(
                    episode_lease.job.id,
                    episode_lease.job.correlation_id,
                )
                .await,
            episode_correlation
        );

        let metadata_lease = queue
            .dequeue(dequeue_request(JobKind::MetadataEnrich, "metadata"))
            .await
            .expect("metadata dequeue")
            .expect("episode MetadataEnrich");
        let metadata_correlation = correlations
            .fetch_persisted_or_generate(
                metadata_lease.job.id,
                metadata_lease.job.correlation_id,
            )
            .await;
        assert_ne!(metadata_correlation, Uuid::nil());
        let JobPayload::MetadataEnrich(metadata_job) =
            &metadata_lease.job.payload
        else {
            panic!("expected MetadataEnrich payload");
        };
        assert_eq!(metadata_job.path_norm, episode_path);
        let AnalyzeScanHierarchy::Episode(resolved_hierarchy) =
            &metadata_job.hierarchy
        else {
            panic!("episode MetadataEnrich should keep episode hierarchy");
        };
        assert!(
            matches!(resolved_hierarchy.series, SeriesLink::Resolved(_)),
            "EpisodeMatch should resolve the episode series before metadata enrichment"
        );

        let status = dispatcher.dispatch(&metadata_lease).await;
        assert!(matches!(status, DispatchStatus::Success));
        queue
            .complete(metadata_lease.lease_id)
            .await
            .expect("complete MetadataEnrich");
        assert_eq!(
            correlations
                .take_persisted_or_generate(
                    metadata_lease.job.id,
                    metadata_lease.job.correlation_id,
                )
                .await,
            metadata_correlation
        );

        let mut saw_episode_index = false;
        loop {
            let Some(index_lease) = queue
                .dequeue(dequeue_request(JobKind::IndexUpsert, "index"))
                .await
                .expect("index dequeue")
            else {
                break;
            };
            let index_correlation = correlations
                .fetch_persisted_or_generate(
                    index_lease.job.id,
                    index_lease.job.correlation_id,
                )
                .await;
            assert_ne!(index_correlation, Uuid::nil());
            let JobPayload::IndexUpsert(index_job) = &index_lease.job.payload
            else {
                panic!("expected IndexUpsert payload");
            };
            if index_job.path_norm == episode_path {
                saw_episode_index = true;
                let AnalyzeScanHierarchy::Episode(index_hierarchy) =
                    &index_job.hierarchy
                else {
                    panic!("episode IndexUpsert should keep episode hierarchy");
                };
                assert!(matches!(
                    index_hierarchy.series,
                    SeriesLink::Resolved(_)
                ));
            }
            let status = dispatcher.dispatch(&index_lease).await;
            assert!(matches!(status, DispatchStatus::Success));
            queue
                .complete(index_lease.lease_id)
                .await
                .expect("complete IndexUpsert");
            assert_eq!(
                correlations
                    .take_persisted_or_generate(
                        index_lease.job.id,
                        index_lease.job.correlation_id,
                    )
                    .await,
                index_correlation
            );
        }
        assert!(
            saw_episode_index,
            "episode MetadataEnrich should progress to IndexUpsert"
        );
        assert_eq!(
            active_episode_matches_for_series(
                &pool,
                library_id,
                &series_root_path
            )
            .await,
            0,
            "successful scanned series leaves no ready/deferred/leased EpisodeMatch jobs"
        );

        let mut saw_generated_follow_up_correlation = false;
        while let Ok(event) = job_rx.try_recv() {
            match event.payload {
                JobEventPayload::Enqueued { job_id, .. }
                | JobEventPayload::Merged {
                    merged_job_id: job_id,
                    ..
                } => {
                    assert_ne!(event.meta.correlation_id, Uuid::nil());
                    if let Some(cached) = correlations.fetch(&job_id).await {
                        assert_eq!(cached, event.meta.correlation_id);
                    }
                    saw_generated_follow_up_correlation = true;
                }
                _ => {}
            }
        }
        assert!(
            saw_generated_follow_up_correlation,
            "dispatcher follow-up jobs should publish and cache correlation ids"
        );
    }

    #[tokio::test]
    async fn folder_scan_dispatch_enqueues_follow_up_work() {
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) => url,
            Err(_) => {
                eprintln!("skipping: DATABASE_URL not set");
                return;
            }
        };

        let pool = match PgPool::connect(&database_url).await {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!(
                    "skipping: failed to connect to DATABASE_URL ({err})"
                );
                return;
            }
        };

        if let Err(err) = crate::MIGRATOR.run(&pool).await {
            eprintln!("skipping: migrations failed ({err})");
            return;
        }

        let _db_guard = DB_TEST_LOCK.lock().await;
        let (dispatcher, queue, events, cursors, _correlations) =
            dispatcher_fixture(&pool).await;
        let mut job_rx = events.subscribe();
        let mut domain_rx = events.subscribe_scan();

        let folder_scan = JobPayload::FolderScan(FolderScanJob {
            context: FolderScanContext::Movie(MovieFolderScanContext {
                library_id: FIXTURE_LIB_A,
                movie_root_path: MovieRootPath::try_new_under_library_root(
                    "/library",
                    "/library/movie",
                )
                .unwrap(),
            }),
            scan_reason: ScanReason::BulkSeed,
            enqueue_time: Utc::now(),
            device_id: None,
        });
        let lease = lease_from_queue(&queue, folder_scan).await;

        let status = dispatcher.dispatch(&lease).await;
        assert!(matches!(status, DispatchStatus::Success));

        // Media analyze job should be enqueued
        let dequeue = DequeueRequest {
            kind: JobKind::MediaAnalyze,
            worker_id: "test".into(),
            lease_ttl: chrono::Duration::seconds(30),
            selector: None,
        };
        let analyze = queue.dequeue(dequeue).await.expect("dequeue ok");
        assert!(analyze.is_some(), "expected media analyze job to be queued");

        // Verify cursor written
        let folder_path = match &lease.job.payload {
            JobPayload::FolderScan(job) => job.context.folder_path_norm(),
            _ => panic!("expected folder scan payload"),
        };
        let cursor_id = ScanCursorId::new(
            lease.job.payload.library_id(),
            &vec![PathBuf::from(folder_path)],
        );
        let cursor = cursors.get(&cursor_id).await.expect("cursor read");
        assert!(
            cursor.is_some(),
            "cursor should be written for scanned folder"
        );

        // Ensure enqueue and domain events emitted
        tokio::time::timeout(Duration::from_millis(100), async {
            let mut saw_enqueue = false;
            let mut saw_discovered = false;
            while let Ok(event) = job_rx.try_recv() {
                if matches!(event.payload, JobEventPayload::Enqueued { .. }) {
                    saw_enqueue = true;
                }
            }
            while let Ok(event) = domain_rx.try_recv() {
                if matches!(event, ScanEvent::MediaFileDiscovered(_)) {
                    saw_discovered = true;
                }
            }
            assert!(saw_enqueue, "expected JobEnqueued event");
            assert!(saw_discovered, "expected MediaFileDiscovered event");
        })
        .await
        .ok();
    }

    // #[sqlx::test(migrator = "crate::MIGRATOR")]
    // async fn media_analyze_dispatch_enqueues_metadata(pool: PgPool) {
    //     let (dispatcher, queue, events, _, _correlations) =
    //         dispatcher_fixture(&pool).await;
    //     let mut job_rx = events.subscribe();

    //     let job = MediaAnalyzeJob {
    //         library_id: FIXTURE_LIB_A,
    //         media_id: MediaID::new(VideoMediaType::Movie),
    //         variant: VideoMediaType::Movie,
    //         hierarchy: SeriesScanHierarchy::default(),
    //         node: ScanNodeKind::MovieFolder,
    //         path_norm: "/library/movie.mkv".into(),
    //         fingerprint: MediaFingerprint {
    //             device_id: None,
    //             inode: None,
    //             size: 100,
    //             mtime: 1,
    //             weak_hash: None,
    //         },
    //         discovered_at: Utc::now(),
    //         scan_reason: ScanReason::BulkSeed,
    //     };
    //     let lease = lease_for_payload(JobPayload::MediaAnalyze(job));

    //     let status = dispatcher.dispatch(&lease).await;
    //     assert!(matches!(status, DispatchStatus::Success));

    //     let dequeue = DequeueRequest {
    //         kind: JobKind::MetadataEnrich,
    //         worker_id: "test".into(),
    //         lease_ttl: chrono::Duration::seconds(30),
    //         selector: None,
    //     };
    //     let metadata_job = queue.dequeue(dequeue).await.expect("dequeue ok");
    //     assert!(metadata_job.is_some(), "expected metadata job");

    //     tokio::time::timeout(Duration::from_millis(100), async {
    //         let mut saw_enqueue = false;
    //         while let Ok(event) = job_rx.try_recv() {
    //             if matches!(event.payload, JobEventPayload::Enqueued { .. }) {
    //                 saw_enqueue = true;
    //             }
    //         }
    //         assert!(saw_enqueue, "expected JobEnqueued event");
    //     })
    //     .await
    //     .ok();
    // }

    // #[sqlx::test(migrator = "crate::MIGRATOR")]
    // async fn metadata_enrich_transient_error_requests_retry(pool: PgPool) {
    //     struct TransientMetadataActor;

    //     #[async_trait]
    //     impl MetadataActor for TransientMetadataActor {
    //         async fn enrich(
    //             &self,
    //             _command: MetadataCommand,
    //         ) -> Result<MediaReadyForIndex> {
    //             Err(MediaError::Internal("tmdb timeout".into()))
    //         }
    //     }

    //     let queue = Arc::new(
    //         PostgresQueueService::new(pool.clone())
    //             .await
    //             .expect("queue init"),
    //     );
    //     let events = Arc::new(InProcJobEventBus::new(8));
    //     let cursors = Arc::new(PostgresCursorRepository::new(pool.clone()));

    //     upsert_library(
    //         &pool,
    //         FIXTURE_LIB_A,
    //         "Dispatcher Fixture A",
    //         LibraryType::Movies,
    //         vec!["/".into()],
    //     )
    //     .await
    //     .expect("seed fixture library A");

    //     let actors = DispatcherActors::new(
    //         Arc::new(StubFolderActor {
    //             plan: FolderListingPlan::default(),
    //             discovered: vec![],
    //             children: vec![],
    //             summary: FolderScanSummary {
    //                 context: FolderScanContext {
    //                     library_id: FIXTURE_LIB_A,
    //                     folder_path_norm: "/".into(),
    //                     node: ScanNodeKind::default(),
    //                     hierarchy: SeriesScanHierarchy::default(),
    //                     reason: ScanReason::BulkSeed,
    //                 },
    //                 discovered_files: 0,
    //                 enqueued_subfolders: 0,
    //                 listing_hash: "".into(),
    //                 completed_at: Utc::now(),
    //             },
    //         }) as Arc<dyn FolderScanActor>,
    //         Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
    //         Arc::new(TransientMetadataActor) as Arc<dyn MetadataActor>,
    //         Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
    //         Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
    //     );

    //     let correlations = CorrelationCache::default();
    //     let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
    //         Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
    //     let series_resolver =
    //         Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));

    //     let dispatcher = DefaultJobDispatcher::new(
    //         Arc::clone(&queue),
    //         Arc::clone(&events),
    //         Arc::clone(&cursors),
    //         Arc::clone(&series_states),
    //         series_resolver,
    //         actors,
    //         correlations,
    //     );

    //     let job = MetadataEnrichJob {
    //         library_id: FIXTURE_LIB_A,
    //         media_id: MediaID::new(VideoMediaType::Movie),
    //         variant: VideoMediaType::Movie,
    //         hierarchy: SeriesScanHierarchy::default(),
    //         node: ScanNodeKind::MovieFolder,
    //         path_norm: "/library/movie.mkv".into(),
    //         fingerprint: MediaFingerprint::default(),
    //         scan_reason: ScanReason::BulkSeed,
    //     };
    //     let lease = lease_for_payload(JobPayload::MetadataEnrich(job));

    //     let status = dispatcher.dispatch(&lease).await;
    //     match status {
    //         DispatchStatus::Retry { error } => {
    //             assert!(error.contains("tmdb timeout"));
    //         }
    //         other => panic!("expected retry status, got {other:?}"),
    //     }
    // }

    // #[sqlx::test(migrator = "crate::MIGRATOR")]
    // async fn metadata_enrich_uses_ready_media_id_for_index_job(pool: PgPool) {
    //     struct CanonicalizingMetadataActor;

    //     #[async_trait]
    //     impl MetadataActor for CanonicalizingMetadataActor {
    //         async fn enrich(
    //             &self,
    //             command: MetadataCommand,
    //         ) -> Result<MediaReadyForIndex> {
    //             let canonical = MediaID::from((
    //                 Uuid::from_u128(0xcccccccccccccccccccccccccccccccc),
    //                 command.job.variant,
    //             ));

    //             Ok(MediaReadyForIndex {
    //                 library_id: command.job.library_id,
    //                 media_id: canonical,
    //                 variant: command.job.variant,
    //                 hierarchy: command.job.hierarchy.clone(),
    //                 node: command.job.node.clone(),
    //                 normalized_title: None,
    //                 analyzed: command.analyzed,
    //                 prepared_at: Utc::now(),
    //                 image_jobs: Vec::new(),
    //             })
    //         }
    //     }

    //     let queue = Arc::new(
    //         PostgresQueueService::new(pool.clone())
    //             .await
    //             .expect("queue init"),
    //     );
    //     let events = Arc::new(InProcJobEventBus::new(8));
    //     let cursors = Arc::new(PostgresCursorRepository::new(pool.clone()));

    //     upsert_library(
    //         &pool,
    //         FIXTURE_LIB_A,
    //         "Dispatcher Fixture A",
    //         LibraryType::Movies,
    //         vec!["/".into()],
    //     )
    //     .await
    //     .expect("seed fixture library A");

    //     let actors = DispatcherActors::new(
    //         Arc::new(StubFolderActor {
    //             plan: FolderListingPlan::default(),
    //             discovered: vec![],
    //             children: vec![],
    //             summary: FolderScanSummary {
    //                 context: FolderScanContext {
    //                     library_id: FIXTURE_LIB_A,
    //                     folder_path_norm: "/".into(),
    //                     node: ScanNodeKind::Unknown,
    //                     hierarchy: SeriesScanHierarchy::default(),
    //                     reason: ScanReason::BulkSeed,
    //                 },
    //                 discovered_files: 0,
    //                 enqueued_subfolders: 0,
    //                 listing_hash: "".into(),
    //                 completed_at: Utc::now(),
    //             },
    //         }) as Arc<dyn FolderScanActor>,
    //         Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
    //         Arc::new(CanonicalizingMetadataActor) as Arc<dyn MetadataActor>,
    //         Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
    //         Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
    //     );

    //     let correlations = CorrelationCache::default();
    //     let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
    //         Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
    //     let series_resolver =
    //         Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));

    //     let dispatcher = DefaultJobDispatcher::new(
    //         Arc::clone(&queue),
    //         Arc::clone(&events),
    //         Arc::clone(&cursors),
    //         Arc::clone(&series_states),
    //         series_resolver,
    //         actors,
    //         correlations,
    //     );

    //     let original = MediaID::from((
    //         Uuid::from_u128(0xdddddddddddddddddddddddddddddddd),
    //         VideoMediaType::Movie,
    //     ));
    //     let job = MetadataEnrichJob {
    //         library_id: FIXTURE_LIB_A,
    //         media_id: original,
    //         variant: VideoMediaType::Movie,
    //         hierarchy: SeriesScanHierarchy::default(),
    //         node: ScanNodeKind::MovieFolder,
    //         path_norm: "/library/movie.mkv".into(),
    //         fingerprint: MediaFingerprint::default(),
    //         scan_reason: ScanReason::BulkSeed,
    //     };
    //     let lease = lease_for_payload(JobPayload::MetadataEnrich(job));

    //     let status = dispatcher.dispatch(&lease).await;
    //     assert!(matches!(status, DispatchStatus::Success));

    //     let dequeue = DequeueRequest {
    //         kind: JobKind::IndexUpsert,
    //         worker_id: "test".into(),
    //         lease_ttl: chrono::Duration::seconds(30),
    //         selector: None,
    //     };
    //     let index_lease = queue.dequeue(dequeue).await.expect("dequeue ok");
    //     let index_lease = index_lease.expect("expected index upsert job");

    //     let JobPayload::IndexUpsert(index_job) = index_lease.job.payload else {
    //         panic!("expected IndexUpsert payload");
    //     };
    //     let expected = MediaID::from((
    //         Uuid::from_u128(0xcccccccccccccccccccccccccccccccc),
    //         VideoMediaType::Movie,
    //     ));
    //     assert_eq!(index_job.media_id, expected);
    // }

    // #[sqlx::test(migrator = "crate::MIGRATOR")]
    // async fn media_error_invalid_marks_dead_letter(pool: PgPool) {
    //     struct FailingMetadataActor;

    //     #[async_trait]
    //     impl MetadataActor for FailingMetadataActor {
    //         async fn enrich(
    //             &self,
    //             _command: MetadataCommand,
    //         ) -> Result<MediaReadyForIndex> {
    //             Err(MediaError::InvalidMedia("bad metadata".into()))
    //         }
    //     }

    //     let queue = Arc::new(
    //         PostgresQueueService::new(pool.clone())
    //             .await
    //             .expect("queue init"),
    //     );
    //     let events = Arc::new(InProcJobEventBus::new(8));
    //     let cursors = Arc::new(PostgresCursorRepository::new(pool.clone()));

    //     upsert_library(
    //         &pool,
    //         FIXTURE_LIB_B,
    //         "Dispatcher Fixture B",
    //         LibraryType::Movies,
    //         vec!["/".into()],
    //     )
    //     .await
    //     .expect("seed fixture library B");

    //     let actors = DispatcherActors::new(
    //         Arc::new(StubFolderActor {
    //             plan: FolderListingPlan::default(),
    //             discovered: vec![],
    //             children: vec![],
    //             summary: FolderScanSummary {
    //                 context: FolderScanContext {
    //                     library_id: FIXTURE_LIB_B,
    //                     folder_path_norm: "/".into(),
    //                     node: ScanNodeKind::Unknown,
    //                     hierarchy: SeriesScanHierarchy::default(),
    //                     reason: ScanReason::BulkSeed,
    //                 },
    //                 discovered_files: 0,
    //                 enqueued_subfolders: 0,
    //                 listing_hash: "".into(),
    //                 completed_at: Utc::now(),
    //             },
    //         }) as Arc<dyn FolderScanActor>,
    //         Arc::new(StubAnalyzeActor) as Arc<dyn MediaAnalyzeActor>,
    //         Arc::new(FailingMetadataActor) as Arc<dyn MetadataActor>,
    //         Arc::new(StubIndexActor) as Arc<dyn IndexerActor>,
    //         Arc::new(StubImageActor) as Arc<dyn ImageFetchActor>,
    //     );

    //     let correlations = CorrelationCache::default();
    //     let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
    //         Arc::new(Box::new(InMemorySeriesScanStateRepository::default()));
    //     let series_resolver =
    //         Arc::new(StubSeriesResolver::new(Arc::clone(&series_states)));

    //     let dispatcher = DefaultJobDispatcher::new(
    //         Arc::clone(&queue),
    //         Arc::clone(&events),
    //         Arc::clone(&cursors),
    //         Arc::clone(&series_states),
    //         series_resolver,
    //         actors,
    //         correlations,
    //     );

    //     let job = MetadataEnrichJob {
    //         library_id: FIXTURE_LIB_B,
    //         media_id: MediaID::new(VideoMediaType::Movie),
    //         variant: VideoMediaType::Movie,
    //         hierarchy: SeriesScanHierarchy::default(),
    //         node: ScanNodeKind::MovieFolder,
    //         path_norm: "/library/movie.mkv".into(),
    //         fingerprint: MediaFingerprint::default(),
    //         scan_reason: ScanReason::BulkSeed,
    //     };
    //     let lease = lease_for_payload(JobPayload::MetadataEnrich(job));

    //     let status = dispatcher.dispatch(&lease).await;
    //     assert!(matches!(status, DispatchStatus::DeadLetter { .. }));
    // }

    // #[tokio::test]
    // async fn correlation_id_propagates_when_provided() {
    //     let correlations = CorrelationCache::default();

    //     let library_id = LibraryId(uuid::Uuid::now_v7());
    //     let payload = JobPayload::FolderScan(FolderScanJob {
    //         library_id,
    //         folder_path_norm: "/folder".into(),
    //         hierarchy: SeriesScanHierarchy::default(),
    //         scan_reason: ScanReason::UserRequested,
    //         enqueue_time: Utc::now(),
    //         device_id: None,
    //     });
    //     let priority = JobPriority::P1;
    //     let handle = JobHandle::accepted(JobId::new(), &payload, priority);

    //     let provided = uuid::Uuid::now_v7();
    //     let enqueued_event = JobEvent::from_handle(
    //         &handle,
    //         Some(provided),
    //         JobEventPayload::Enqueued {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //         },
    //         None,
    //     );

    //     correlations
    //         .remember(handle.job_id, enqueued_event.meta.correlation_id)
    //         .await;

    //     assert_eq!(enqueued_event.meta.correlation_id, provided);

    //     let dequeue_event = JobEvent::from_job(
    //         Some(correlations.fetch_or_generate(handle.job_id).await),
    //         payload.library_id(),
    //         handle.dedupe_key.clone(),
    //         None,
    //         JobEventPayload::Dequeued {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //             lease_id: LeaseId::new(),
    //         },
    //     );

    //     assert_eq!(dequeue_event.meta.correlation_id, provided);

    //     let completed_event = JobEvent::from_job(
    //         Some(correlations.take_or_generate(handle.job_id).await),
    //         payload.library_id(),
    //         handle.dedupe_key.clone(),
    //         None,
    //         JobEventPayload::Completed {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //         },
    //     );

    //     assert_eq!(completed_event.meta.correlation_id, provided);
    //     assert!(correlations.fetch(&handle.job_id).await.is_none());
    // }

    // #[tokio::test]
    // async fn correlation_id_generated_when_missing() {
    //     let correlations = CorrelationCache::default();

    //     let library_id = LibraryId(uuid::Uuid::now_v7());
    //     let payload = JobPayload::FolderScan(FolderScanJob {
    //         library_id,
    //         folder_path_norm: "/missing".into(),
    //         hierarchy: SeriesScanHierarchy::default(),
    //         scan_reason: ScanReason::BulkSeed,
    //         enqueue_time: Utc::now(),
    //         device_id: None,
    //     });
    //     let priority = JobPriority::P2;
    //     let handle = JobHandle::accepted(JobId::new(), &payload, priority);

    //     let enqueued_event = JobEvent::from_handle(
    //         &handle,
    //         None,
    //         JobEventPayload::Enqueued {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //         },
    //         None,
    //     );

    //     let generated = enqueued_event.meta.correlation_id;
    //     assert_ne!(generated, uuid::Uuid::nil());

    //     correlations.remember(handle.job_id, generated).await;

    //     let dequeue_event = JobEvent::from_job(
    //         Some(correlations.fetch_or_generate(handle.job_id).await),
    //         payload.library_id(),
    //         handle.dedupe_key.clone(),
    //         None,
    //         JobEventPayload::Dequeued {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //             lease_id: LeaseId::new(),
    //         },
    //     );
    //     assert_eq!(dequeue_event.meta.correlation_id, generated);

    //     let failed_event = JobEvent::from_job(
    //         Some(correlations.fetch_or_generate(handle.job_id).await),
    //         payload.library_id(),
    //         handle.dedupe_key.clone(),
    //         None,
    //         JobEventPayload::Failed {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //             retryable: true,
    //         },
    //     );
    //     assert_eq!(failed_event.meta.correlation_id, generated);

    //     let dead_letter_event = JobEvent::from_job(
    //         Some(correlations.take_or_generate(handle.job_id).await),
    //         payload.library_id(),
    //         handle.dedupe_key.clone(),
    //         None,
    //         JobEventPayload::DeadLettered {
    //             job_id: handle.job_id,
    //             kind: payload.kind(),
    //             priority,
    //         },
    //     );
    //     assert_eq!(dead_letter_event.meta.correlation_id, generated);
    //     assert!(correlations.fetch(&handle.job_id).await.is_none());
    // }
}
