//! Server-side wiring for the scan orchestrator runtime backed by Postgres.
//!
//! This module binds the concrete queue, cursor repository, and actor system
//! together so the REST server can enqueue work, observe progress, and drive
//! follow-up automation using the same runtime that production nodes execute.

mod catalog;

use std::{
    collections::HashSet,
    fmt,
    path::PathBuf,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
};

use ferrex_core::api::{
    IncrementalScanStatusView, ScanQueueDepths, TranscriptRecentFailureView,
    TranscriptScanStatusView,
};
use ferrex_core::application::unit_of_work::AppUnitOfWork;
use ferrex_core::database::PostgresDatabase;
use ferrex_core::database::repositories::{
    match_decisions::MatchDecisions, media::PostgresMediaRepository,
    media_problems::MediaProblems, playback_markers::PlaybackMarkers,
};
use ferrex_core::database::repository_ports::transcripts::{
    TranscriptProcessingState, TranscriptStatusFilter,
};
use ferrex_core::domain::scan::actors::provider::{
    TmdbMetadataActor, decision::MatchLog,
};
use ferrex_core::domain::scan::actors::{
    DefaultFolderScanActor, DefaultLibraryActor, LibraryActorCommand,
    LibraryActorConfig, LibraryRootsId, NoopActorObserver,
    analyze::{DefaultMediaAnalyzeActor, MediaAnalyzeActor},
    folder::{FolderScanActor, ScannerFileFilterPolicy},
    image_fetch::{DefaultImageFetchActor, ImageFetchActor},
    index::{DefaultIndexerActor, IndexerActor},
    metadata::MetadataActor,
};
use ferrex_core::domain::scan::orchestration::{
    MaintenanceLibrary,
    budget::InMemoryBudget,
    config::OrchestratorConfig,
    correlation::CorrelationCache,
    dispatcher::{DefaultJobDispatcher, DispatcherActors, JobDispatcher},
    enqueuer::PipelineEnqueuer,
    events::{
        JobEvent, JobEventPayload, JobEventPublisher, ScanEvent,
        stable_path_key,
    },
    job::{
        EnqueueRequest, JobHandle, JobKind, JobPayload, JobPriority,
        TranscriptExtractJob, TranscriptExtractTrigger,
    },
    lease::{DequeueRequest, JobLease},
    missing::{MissingMediaRepository, MissingMediaSettler, MissingSettlement},
    plan_new_folders,
    problem::MediaProblemLog,
    queue::{DurableJobState, QueueService},
    runtime::{
        InProcJobEventBus, LibraryActorHandle, LibraryCommandExecutor,
        OrchestratorRuntime, OrchestratorRuntimeBuilder,
    },
    scan_cursor::ScanCursorRepository,
    scan_run::ScanRunOutcome,
    series::{
        DefaultSeriesResolver, SeriesMetadataProvider, SeriesResolverPort,
    },
    series_state::PostgresSeriesScanStateRepository,
    work_planning::PlanningError,
};
use ferrex_core::domain::scan::{
    FileChangeEventBus, FsWatchConfig, FsWatchObserver, FsWatchService,
    PostgresCursorRepository, PostgresFileChangeEventBus, PostgresQueueService,
    SeriesScanStateRepository,
};
use ferrex_core::error::{MediaError, Result};
use ferrex_core::infra::media::{
    image_service::ImageService, providers::TmdbApiProvider,
    timed_text::TimedTextExtractionConfig,
};
use ferrex_core::types::{LibraryId, MediaID, VideoMediaType};
use tokio::sync::Mutex;
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

mod maintenance;
mod missing_files;

#[derive(Debug, Default)]
struct ScanWatchObserver {
    error_count: AtomicU64,
    last_error: StdMutex<Option<String>>,
}

impl ScanWatchObserver {
    fn snapshot(&self) -> (u64, Option<String>) {
        let last_error = self
            .last_error
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        (self.error_count.load(Ordering::Relaxed), last_error)
    }
}

impl FsWatchObserver for ScanWatchObserver {
    fn on_error(&self, library_id: LibraryId, error: &str) {
        self.error_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = Some(format!("library {library_id}: {error}"));
        }
    }
}

#[derive(Debug, Default)]
struct FileWatchHealth {
    replay_pending_events: u64,
    replay_lag_ms: Option<u64>,
    overflow_events: u64,
}

#[derive(Debug, Default)]
struct CursorHealth {
    stale_cursor_libraries: u64,
    stale_cursors: u64,
    oldest_cursor_staleness_ms: Option<u64>,
}

pub struct ScanOrchestrator {
    runtime: Arc<
        OrchestratorRuntime<
            PostgresQueueService,
            InProcJobEventBus,
            InMemoryBudget,
        >,
    >,
    actors: Arc<ActorSystem>,
    cursors: Arc<PostgresCursorRepository>,
    events: Arc<InProcJobEventBus>,
    catalog: Arc<catalog::CatalogCommands>,
    watchers: Arc<FsWatchService<ScanWatchObserver>>,
    watch_observer: Arc<ScanWatchObserver>,
    correlations: CorrelationCache,
    unit_of_work: Arc<AppUnitOfWork>,
    maintenance: Mutex<Option<maintenance::MaintenanceSchedulerHandle>>,
    missing_files: Arc<MissingMediaSettler>,
    missing_file_settler:
        Mutex<Option<missing_files::MissingFileSettlerHandle>>,
    root_discovery_truncated_sweeps: AtomicU64,
    root_discovery_deferred_entries: AtomicU64,
}

impl fmt::Debug for ScanOrchestrator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScanOrchestrator").finish_non_exhaustive()
    }
}

impl ScanOrchestrator {
    pub fn new(
        mut config: OrchestratorConfig,
        tmdb: Arc<TmdbApiProvider>,
        image_service: Arc<ImageService>,
        unit_of_work: Arc<AppUnitOfWork>,
        queue: Arc<PostgresQueueService>,
        cursors: Arc<PostgresCursorRepository>,
        budget: Arc<InMemoryBudget>,
        file_filters: ScannerFileFilterPolicy,
    ) -> Result<Self> {
        let transcript_concurrency =
            config.transcript_indexing.concurrency_budget.max(1);
        if config.queue.max_parallel_transcript_extract < transcript_concurrency
        {
            config.queue.max_parallel_transcript_extract =
                transcript_concurrency;
        }
        if config.budget.transcript_extraction_limit < transcript_concurrency {
            config.budget.transcript_extraction_limit = transcript_concurrency;
        }

        // Give lifecycle events enough headroom for discovery and terminal
        // bursts. PostgreSQL remains the recovery authority if this exceptional
        // buffer is exceeded. Scan-domain events also drive live per-item
        // catalog projection, so keep that stream independently buffered.
        let events = Arc::new(InProcJobEventBus::with_capacities(32_768, 8192));
        let correlations = CorrelationCache::default();
        let actors = Arc::new(ActorSystem::new(
            Arc::clone(&tmdb),
            Arc::clone(&image_service),
            Arc::clone(&unit_of_work),
            Arc::new(MatchDecisions::new(queue.pool().clone())),
            PlaybackMarkers::new(queue.pool().clone()),
            Arc::clone(&events),
            correlations.clone(),
            file_filters.clone(),
        ));

        let dispatcher_actors = DispatcherActors::new(
            actors.folder_actor(),
            actors.analyze_actor(),
            actors.metadata_actor(),
            actors.indexer_actor(),
            actors.image_actor(),
        );

        let series_states: Arc<Box<dyn SeriesScanStateRepository>> =
            Arc::new(Box::new(PostgresSeriesScanStateRepository::new(
                queue.pool().clone(),
            )));
        let series_resolver: Arc<dyn SeriesResolverPort> =
            Arc::new(DefaultSeriesResolver::new(
                actors.series_provider(),
                Arc::clone(&series_states),
            ));

        let delta_repo =
            Arc::new(PostgresMediaRepository::new(queue.pool().clone()));
        let problems = Arc::new(MediaProblems::new(queue.pool().clone()));
        let missing_file_grace =
            std::time::Duration::from_millis(config.missing_files.grace_ms);
        let missing_files = Arc::new(
            MissingMediaSettler::new(
                Arc::clone(&delta_repo) as Arc<dyn MissingMediaRepository>,
                missing_file_grace,
            )
            .with_file_filters(file_filters.clone())
            .with_intelligence_repository(unit_of_work.intelligence.clone())
            .with_collection_repository(unit_of_work.collections.clone()),
        );
        let mut dispatcher = DefaultJobDispatcher::new(
            Arc::clone(&queue),
            Arc::clone(&events),
            Arc::clone(&cursors),
            Arc::clone(&series_states),
            Arc::clone(&series_resolver),
            dispatcher_actors,
            correlations.clone(),
        )
        .with_delta_repository(delta_repo)
        .with_problem_log(problems)
        .with_missing_file_grace(missing_file_grace)
        .with_intelligence_repository(unit_of_work.intelligence.clone())
        .with_collection_repository(unit_of_work.collections.clone());
        if config.transcript_indexing.enabled {
            let timed_text_config =
                TimedTextExtractionConfig::from_indexing_config(
                    &config.transcript_indexing,
                )?;
            dispatcher = dispatcher.with_timed_text_extraction(
                unit_of_work.libraries.clone(),
                unit_of_work.transcripts.clone(),
                timed_text_config,
            );
        }
        let dispatcher: Arc<dyn JobDispatcher> = Arc::new(dispatcher);

        let watch_cfg = config.watch.clone();

        let runtime = Arc::new(
            OrchestratorRuntimeBuilder::new(config)
                .with_queue(Arc::clone(&queue))
                .with_events(Arc::clone(&events))
                .with_budget(Arc::clone(&budget))
                .with_dispatcher(dispatcher)
                .with_correlations(correlations.clone())
                .build()?,
        );

        let catalog=Arc::new(catalog::CatalogCommands::new(
            runtime.clone(),
            ferrex_core::database::repositories::catalog::PostgresCatalogRepository::new(queue.pool().clone()),
            file_filters,missing_file_grace,
        ));
        let command_executor: Arc<dyn LibraryCommandExecutor> = catalog.clone();
        let file_change_bus: Arc<dyn FileChangeEventBus> =
            Arc::new(PostgresFileChangeEventBus::new(queue.pool().clone()));
        let watch_observer = Arc::new(ScanWatchObserver::default());
        let watchers: Arc<FsWatchService<ScanWatchObserver>> =
            Arc::new(FsWatchService::with_event_bus(
                FsWatchConfig::from(watch_cfg),
                Arc::clone(&watch_observer),
                command_executor,
                file_change_bus,
            ));

        Ok(Self {
            runtime,
            actors,
            cursors,
            events,
            catalog,
            watchers,
            watch_observer,
            correlations,
            unit_of_work,
            maintenance: Mutex::new(None),
            missing_files,
            missing_file_settler: Mutex::new(None),
            root_discovery_truncated_sweeps: AtomicU64::new(0),
            root_discovery_deferred_entries: AtomicU64::new(0),
        })
    }

    pub fn runtime(
        &self,
    ) -> Arc<
        OrchestratorRuntime<
            PostgresQueueService,
            InProcJobEventBus,
            InMemoryBudget,
        >,
    > {
        Arc::clone(&self.runtime)
    }

    pub fn actors(&self) -> Arc<ActorSystem> {
        Arc::clone(&self.actors)
    }

    /// Which files the scans look at.
    pub fn file_filters(&self) -> &ScannerFileFilterPolicy {
        &self.actors.file_filters
    }

    pub fn subscribe_job_events(
        &self,
    ) -> tokio::sync::broadcast::Receiver<JobEvent> {
        self.events.subscribe()
    }

    pub fn subscribe_scan_events(
        &self,
    ) -> tokio::sync::broadcast::Receiver<ScanEvent> {
        self.events.subscribe_scan()
    }

    pub(crate) async fn durable_job_states(
        &self,
        correlation_id: Uuid,
        job_ids: &[ferrex_core::domain::scan::orchestration::JobId],
    ) -> Result<Vec<DurableJobState>> {
        self.runtime
            .queue()
            .durable_job_states(correlation_id, job_ids)
            .await
    }

    pub fn config(&self) -> OrchestratorConfig {
        self.runtime.config().clone()
    }

    pub async fn command_library(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        self.runtime
            .submit_library_command_and_wait(library_id, command)
            .await
    }

    /// Takes files out of a library at once, because the program that
    /// manages them has deleted them. What is still on disk stays.
    pub async fn settle_deleted(
        &self,
        library_id: LibraryId,
        paths: &[PathBuf],
    ) -> Result<MissingSettlement> {
        let now = chrono::Utc::now();
        self.missing_files
            .settle_deleted(library_id, paths, now)
            .await
    }

    /// Looks after what a full scan did not come to, because that lists the
    /// folders of the library only when it begins: scans those that are new, and
    /// notices which ones are gone, and what lies in none of them.
    pub(crate) async fn finish_full_scan(
        &self,
        library_id: LibraryId,
    ) -> Result<()> {
        let Some((library, known)) = self.library_now(library_id).await? else {
            return Ok(());
        };
        // They go first. A film whose folder only has another name now keeps
        // its title if somebody reads it there before its old file has left.
        let now = chrono::Utc::now();
        let (new, is_known) = plan_new_folders(&library, &known, now).await;
        for request in new {
            self.enqueue(request).await?;
        }
        let (files, roots) = (&self.missing_files, folders_of(&library));
        // The films of a folder that was taken out can be in one that nobody
        // has read yet. The next scan or sweep says what is still missing.
        if is_known {
            files.miss_outside(library_id, &roots).await?;
        }
        let gone = files.miss_gone_folders(library_id, &roots, known).await?;
        if gone.is_empty() {
            return Ok(());
        }
        self.forget_folders(library_id, gone).await
    }

    /// Notices what lies in none of the folders of a library, once sweeps have
    /// read all of them. It can have moved to one that nobody has read yet.
    pub(crate) async fn finish_sweep(
        &self,
        library_id: LibraryId,
    ) -> Result<()> {
        let Some((library, known)) = self.library_now(library_id).await? else {
            return Ok(());
        };
        let now = chrono::Utc::now();
        let (_, is_known) = plan_new_folders(&library, &known, now).await;
        if is_known {
            let roots = folders_of(&library);
            self.missing_files.miss_outside(library_id, &roots).await?;
        }
        Ok(())
    }

    /// A library as it is now, with the names of all folders that somebody has
    /// read in it. There is none if it is switched off.
    async fn library_now(
        &self,
        library_id: LibraryId,
    ) -> Result<Option<(MaintenanceLibrary, HashSet<String>)>> {
        let libraries = &self.unit_of_work.libraries;
        let library = libraries.get_library(library_id).await?;
        let Some(library) = library.filter(|library| library.enabled) else {
            return Ok(None);
        };
        let library = MaintenanceLibrary {
            file_filters: self.file_filters().clone(),
            ..MaintenanceLibrary::from_library(&library)
        };
        let known = self.cursors.list_by_library(library_id).await?;
        let known = known.into_iter().map(|one| one.folder_path_norm);
        Ok(Some((library, known.collect())))
    }

    /// Queue a command without waiting for the library to get to it.
    pub(crate) async fn submit_library_command(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        self.runtime
            .submit_library_command(library_id, command)
            .await
    }

    /// Cancel a run together with the work that only it needs. `false` means
    /// that the run had already ended.
    pub(crate) async fn cancel_run(
        &self,
        library_id: LibraryId,
        correlation_id: Uuid,
        outcome: ScanRunOutcome,
    ) -> Result<bool> {
        let Some(removed) =
            self.runtime.queue().cancel_run(library_id, outcome).await?
        else {
            return Ok(false);
        };
        info!(
            library = %library_id,
            correlation = %correlation_id,
            removed = removed.len(),
            stopped = removed.iter().filter(|job| job.was_leased).count(),
            "removed the queued work of a cancelled scan"
        );
        self.runtime
            .forget_removed_jobs(library_id, correlation_id, &removed)
            .await;
        Ok(true)
    }

    /// Drop what is remembered about folders that left their library.
    async fn forget_folders(
        &self,
        library_id: LibraryId,
        folders: Vec<String>,
    ) -> Result<()> {
        self.cursors
            .delete_by_path_prefixes(library_id, folders.clone())
            .await?;
        MediaProblems::new(self.runtime.queue().pool().clone())
            .forget_paths(library_id, folders)
            .await
    }

    /// Keep which folders a sweep could not plan.
    async fn report_planning(
        &self,
        library_id: LibraryId,
        correlation_id: Uuid,
        errors: &[PlanningError],
    ) -> Result<()> {
        self.runtime
            .queue()
            .report_planning(library_id, Some(correlation_id), errors)
            .await
    }

    /// Count the ready work again after a library was paused or goes on.
    /// Otherwise the workers would notice at the next housekeeping.
    pub(crate) async fn refresh_scheduler(&self) {
        if let Err(err) = self.runtime.refresh_scheduler().await {
            warn!(error = %err, "failed to count the ready scan work");
        }
    }

    pub fn cursor_repository(&self) -> Arc<PostgresCursorRepository> {
        Arc::clone(&self.cursors)
    }

    #[instrument(
        name = "scan_orchestrator.register_library",
        skip(self, config),
        fields(library_id = %config.library.id, root_count = config.root_paths.len()),
        err
    )]
    pub async fn register_library(
        &self,
        config: LibraryActorConfig,
        watch_for_changes: bool,
    ) -> Result<()> {
        let queue = self.runtime.queue();
        let actor = self.actors.make_library_actor(config.clone(), queue);
        self.runtime
            .register_library_actor(config.library.id, Arc::clone(&actor))
            .await?;
        if watch_for_changes {
            let roots = config
                .root_paths
                .iter()
                .enumerate()
                .map(|(idx, path)| (LibraryRootsId(idx as u16), path.clone()))
                .collect();
            self.runtime.start_mailbox_runner().await?;
            self.watchers
                .register_library(config.library.id, roots)
                .await?;
        } else {
            debug!(library_id = %config.library.id, "skipping watcher registration (disabled)");
        }
        Ok(())
    }

    pub async fn unregister_library_watch(&self, library_id: LibraryId) {
        self.catalog.remove(library_id).await;
        self.watchers.unregister_library(library_id).await;
    }

    /// Stop both filesystem watches and the actor mailbox for a library.
    pub async fn unregister_library(
        &self,
        config: &LibraryActorConfig,
        watch_for_changes: bool,
    ) -> Result<()> {
        let library_id = config.library.id;
        self.watchers.unregister_library(library_id).await;

        if let Err(shutdown_error) =
            self.runtime.unregister_library_actor(library_id).await
        {
            if watch_for_changes {
                let roots = config
                    .root_paths
                    .iter()
                    .enumerate()
                    .map(|(idx, path)| {
                        (LibraryRootsId(idx as u16), path.clone())
                    })
                    .collect();
                if let Err(restore_error) =
                    self.watchers.register_library(library_id, roots).await
                {
                    return Err(MediaError::Internal(format!(
                        "actor shutdown failed: {shutdown_error}; watcher restoration failed: {restore_error}"
                    )));
                }
            }
            return Err(shutdown_error);
        }

        Ok(())
    }

    /// Drop scheduler state left behind after PostgreSQL cascades a library's
    /// durable queue rows.
    pub async fn forget_library_scheduler_state(&self, library_id: LibraryId) {
        self.runtime
            .forget_library_scheduler_state(library_id)
            .await;
    }

    pub async fn incremental_status(
        &self,
    ) -> Result<IncrementalScanStatusView> {
        // This global operator view is restricted to principals permitted
        // to read every library. Do not count only the film projection.
        let totals=sqlx::query!(
            r#"SELECT count(*) AS "enabled!",count(*) FILTER(WHERE auto_scan) AS "automatic!",
                count(*) FILTER(WHERE watch_for_changes) AS "watched!"
                FROM ferrex.libraries WHERE enabled"#
        ).fetch_one(self.runtime.queue().pool()).await?;
        let enabled_libraries = totals.enabled as usize;
        let auto_scan_libraries = totals.automatic as usize;
        let watch_enabled_libraries = totals.watched as usize;

        let watcher_runtime = self.watchers.runtime_snapshot().await;
        let (watcher_error_count, last_watcher_error) =
            self.watch_observer.snapshot();
        let file_watch = self.file_watch_health().await?;
        let cursor = self.cursor_health().await?;

        Ok(IncrementalScanStatusView {
            enabled_libraries,
            auto_scan_libraries,
            watch_enabled_libraries,
            registered_watch_libraries: watcher_runtime.registered_libraries,
            active_watch_libraries: watcher_runtime.active_libraries,
            initializing_watch_libraries: watcher_runtime
                .initializing_libraries,
            registered_watch_roots: watcher_runtime.registered_roots,
            active_watch_roots: watcher_runtime.active_roots,
            watcher_error_count,
            last_watcher_error,
            replay_pending_events: file_watch.replay_pending_events,
            replay_lag_ms: file_watch.replay_lag_ms,
            overflow_events: file_watch.overflow_events,
            stale_cursor_libraries: cursor.stale_cursor_libraries,
            stale_cursors: cursor.stale_cursors,
            oldest_cursor_staleness_ms: cursor.oldest_cursor_staleness_ms,
            root_discovery_truncated_sweeps: self
                .root_discovery_truncated_sweeps
                .load(Ordering::Relaxed),
            root_discovery_deferred_entries: self
                .root_discovery_deferred_entries
                .load(Ordering::Relaxed),
        })
    }

    fn record_root_discovery_truncation(&self, deferred_entries: usize) {
        self.root_discovery_truncated_sweeps
            .fetch_add(1, Ordering::Relaxed);
        self.root_discovery_deferred_entries.fetch_add(
            u64::try_from(deferred_entries).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }

    async fn file_watch_health(&self) -> Result<FileWatchHealth> {
        let queue = self.runtime.queue();
        let row = sqlx::query!(
            r#"
            SELECT
                COUNT(*) FILTER (WHERE processed = false)::bigint AS "replay_pending_events!",
                COUNT(*) FILTER (WHERE event_type = 'overflow')::bigint AS "overflow_events!",
                (EXTRACT(EPOCH FROM (
                    NOW() - (MIN(detected_at) FILTER (WHERE processed = false))
                )) * 1000)::bigint AS replay_lag_ms
            FROM file_watch_events
            "#
        )
        .fetch_one(queue.pool())
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "file watch health query failed: {err}"
            ))
        })?;

        Ok(FileWatchHealth {
            replay_pending_events: row.replay_pending_events.max(0) as u64,
            replay_lag_ms: row.replay_lag_ms.map(|value| value.max(0) as u64),
            overflow_events: row.overflow_events.max(0) as u64,
        })
    }

    async fn cursor_health(&self) -> Result<CursorHealth> {
        let queue = self.runtime.queue();
        let row = sqlx::query!(
            r#"
            WITH stale AS (
                SELECT sc.library_id, sc.last_scan_at
                FROM scan_cursors sc
                JOIN libraries l ON l.id = sc.library_id
                WHERE l.enabled = true
                  AND l.auto_scan = true
                  AND sc.last_scan_at < NOW() - (
                      GREATEST(l.scan_interval_minutes, 1)::text || ' minutes'
                  )::interval
            )
            SELECT
                COUNT(*)::bigint AS "stale_cursors!",
                COUNT(DISTINCT library_id)::bigint AS "stale_cursor_libraries!",
                (EXTRACT(EPOCH FROM (NOW() - MIN(last_scan_at))) * 1000)::bigint AS oldest_cursor_staleness_ms
            FROM stale
            "#
        )
        .fetch_one(queue.pool())
        .await
        .map_err(|err| {
            MediaError::Internal(format!("cursor health query failed: {err}"))
        })?;

        Ok(CursorHealth {
            stale_cursor_libraries: row.stale_cursor_libraries.max(0) as u64,
            stale_cursors: row.stale_cursors.max(0) as u64,
            oldest_cursor_staleness_ms: row
                .oldest_cursor_staleness_ms
                .map(|value| value.max(0) as u64),
        })
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        self.runtime.start().await?;
        self.start_maintenance_scheduler().await;
        self.start_missing_file_settler().await;
        Ok(())
    }

    /// Settles files a scan found missing, whether or not maintenance sweeps
    /// are enabled, so marked files never stay listed indefinitely.
    async fn start_missing_file_settler(self: &Arc<Self>) {
        let mut guard = self.missing_file_settler.lock().await;
        if guard.is_some() {
            return;
        }
        let interval_ms =
            self.runtime.config().missing_files.settle_interval_ms;
        *guard = Some(missing_files::spawn_missing_file_settler(
            Arc::clone(&self.missing_files),
            interval_ms,
        ));
    }

    async fn start_maintenance_scheduler(self: &Arc<Self>) {
        let config = self.runtime.config().maintenance.clone();
        if !config.enabled {
            debug!("incremental maintenance scheduler disabled");
            return;
        }

        let mut guard = self.maintenance.lock().await;
        if guard.is_some() {
            return;
        }

        *guard = Some(maintenance::spawn_maintenance_scheduler(
            Arc::clone(self),
            config,
        ));
        info!("incremental maintenance scheduler started");
    }

    pub async fn shutdown(&self) -> Result<()> {
        if let Some(handle) = self.maintenance.lock().await.take() {
            handle.shutdown().await;
        }
        if let Some(handle) = self.missing_file_settler.lock().await.take() {
            handle.shutdown().await;
        }
        self.watchers.shutdown().await;
        self.runtime.shutdown().await
    }

    /// Process shutdown stops filesystem notification owners without declaring
    /// leased scans complete or changing their durable recovery state.
    pub async fn shutdown_filesystem_watchers(&self) {
        self.watchers.shutdown().await;
    }

    pub async fn enqueue(&self, request: EnqueueRequest) -> Result<JobHandle> {
        let enqueuer = PipelineEnqueuer::new(
            self.runtime.queue(),
            self.runtime.events(),
            self.correlations.clone(),
        );

        enqueuer.enqueue(request).await
    }

    /// Enqueue an operator-requested transcript refresh when transcript indexing
    /// is enabled and the media file is still locally available.
    pub async fn enqueue_transcript_refresh(
        &self,
        library_id: LibraryId,
        media_id: MediaID,
        variant: VideoMediaType,
        media_file_id: Uuid,
        path_norm: impl Into<String>,
        correlation_id: Option<Uuid>,
    ) -> Result<Option<JobHandle>> {
        if !self.runtime.config().transcript_indexing.enabled {
            return Ok(None);
        }
        if !matches!(media_id, MediaID::Movie(_) | MediaID::Episode(_))
            || !matches!(
                variant,
                VideoMediaType::Movie | VideoMediaType::Episode
            )
        {
            return Ok(None);
        }

        let path_norm = path_norm.into();
        if path_norm.trim().is_empty()
            || !tokio::fs::try_exists(&path_norm).await.unwrap_or(false)
        {
            return Ok(None);
        }

        let mut request = EnqueueRequest::new(
            JobPriority::P1,
            JobPayload::TranscriptExtract(TranscriptExtractJob {
                library_id,
                media_id,
                variant,
                media_file_id,
                path_norm,
                trigger: TranscriptExtractTrigger::ExplicitRefresh,
            }),
        );
        request.correlation_id =
            Some(correlation_id.unwrap_or_else(Uuid::now_v7));

        self.enqueue(request).await.map(Some)
    }

    pub async fn dequeue(
        &self,
        request: DequeueRequest,
    ) -> Result<Option<JobLease>> {
        let queue = self.runtime.queue();
        let events = self.runtime.events();

        let lease = queue.dequeue(request).await?;
        if let Some(ref lease) = lease {
            let payload = &lease.job.payload;
            let correlation_id = self
                .correlations
                .fetch_persisted_or_generate(
                    lease.job.id,
                    lease.job.correlation_id,
                )
                .await;
            let event = JobEvent::from_job(
                Some(correlation_id),
                payload.library_id(),
                lease.job.dedupe_key.clone(),
                stable_path_key(payload),
                JobEventPayload::Dequeued {
                    job_id: lease.job.id,
                    kind: payload.kind(),
                    priority: lease.job.priority,
                    lease_id: lease.lease_id,
                },
            );

            events.publish(event).await.map_err(|err| {
                MediaError::Internal(format!(
                    "failed to publish dequeue event: {err}"
                ))
            })?;
        }

        Ok(lease)
    }

    /// Return ready-queue depths for each job kind to aid diagnostics.
    pub async fn queue_depths(&self) -> Result<ScanQueueDepths> {
        let queue = self.runtime.queue();
        Ok(ferrex_core::api::scan::ScanQueueDepths {
            folder_scan: queue.queue_depth(JobKind::FolderScan).await?,
            analyze: queue.queue_depth(JobKind::MediaAnalyze).await?,
            metadata: queue.queue_depth(JobKind::MetadataEnrich).await?,
            index: queue.queue_depth(JobKind::IndexUpsert).await?,
            image_fetch: queue.queue_depth(JobKind::ImageFetch).await?,
            transcript_extract: queue
                .queue_depth(JobKind::TranscriptExtract)
                .await?,
        })
    }

    pub async fn transcript_scan_status(
        &self,
    ) -> Result<TranscriptScanStatusView> {
        let queue = self.runtime.queue();
        let recent = self
            .unit_of_work
            .transcripts
            .list_processing_status(TranscriptStatusFilter {
                status: Some(TranscriptProcessingState::Failed),
                limit: 10,
                ..TranscriptStatusFilter::default()
            })
            .await?;

        Ok(TranscriptScanStatusView {
            queue_depth: queue.queue_depth(JobKind::TranscriptExtract).await?,
            recent_failures: recent
                .into_iter()
                .map(|failure| TranscriptRecentFailureView {
                    library_id: failure.library_id,
                    media_id: failure.media_id,
                    media_file_id: failure.media_file_id,
                    status: failure.status.as_db_str().to_string(),
                    source_count: failure.source_count,
                    segment_count: failure.segment_count,
                    attempt_count: failure.attempt_count,
                    last_error_excerpt: failure.last_error_excerpt,
                    next_retry_at: failure.next_retry_at,
                    last_run_correlation_id: failure.last_run_correlation_id,
                    updated_at: failure.updated_at,
                })
                .collect(),
        })
    }
}

impl ScanOrchestrator {
    pub async fn postgres(
        config: OrchestratorConfig,
        postgres: Arc<PostgresDatabase>,
        tmdb: Arc<TmdbApiProvider>,
        image_service: Arc<ImageService>,
        unit_of_work: Arc<AppUnitOfWork>,
        file_filters: ScannerFileFilterPolicy,
    ) -> Result<Self> {
        let pool = postgres.pool().clone();
        let queue = Arc::new(
            PostgresQueueService::new_with_retry(pool.clone(), config.retry)
                .await?,
        );
        let cursors = Arc::new(PostgresCursorRepository::new(pool));
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));

        Self::new(
            config,
            tmdb,
            image_service,
            unit_of_work,
            queue,
            cursors,
            budget,
            file_filters,
        )
    }
}

/// The folders of a library as somebody entered them.
fn folders_of(library: &MaintenanceLibrary) -> Vec<String> {
    let folders = library.paths.iter();
    folders
        .map(|one| one.to_string_lossy().into_owned())
        .collect()
}

pub struct ActorSystem {
    observer: Arc<NoopActorObserver>,
    folder_actor: Arc<DefaultFolderScanActor>,
    analyze_actor: Arc<dyn MediaAnalyzeActor>,
    titles: Arc<TmdbMetadataActor>,
    indexer_actor: Arc<dyn IndexerActor>,
    image_actor: Arc<dyn ImageFetchActor>,
    events: Arc<InProcJobEventBus>,
    correlations: CorrelationCache,
    file_filters: ScannerFileFilterPolicy,
}

impl fmt::Debug for ActorSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorSystem").finish_non_exhaustive()
    }
}

impl ActorSystem {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tmdb: Arc<TmdbApiProvider>,
        image_service: Arc<ImageService>,
        unit_of_work: Arc<AppUnitOfWork>,
        matches: Arc<dyn MatchLog>,
        markers: PlaybackMarkers,
        events: Arc<InProcJobEventBus>,
        correlations: CorrelationCache,
        file_filters: ScannerFileFilterPolicy,
    ) -> Self {
        let image_actor: Arc<dyn ImageFetchActor> =
            Arc::new(DefaultImageFetchActor::new(Arc::clone(&image_service)));
        let titles = Arc::new(TmdbMetadataActor::new(
            unit_of_work.media_refs.clone(),
            unit_of_work.media_files_write.clone(),
            tmdb,
            Arc::clone(&image_service),
            matches,
        ));

        Self {
            observer: Arc::new(NoopActorObserver),
            folder_actor: Arc::new(DefaultFolderScanActor::with_filter_policy(
                file_filters.clone(),
            )),
            analyze_actor: Arc::new(DefaultMediaAnalyzeActor::with_markers(
                markers,
            )),
            titles,
            indexer_actor: Arc::new(DefaultIndexerActor::new(
                unit_of_work.media_refs.clone(),
            )),
            image_actor,
            events,
            correlations,
            file_filters,
        }
    }

    pub fn make_library_actor(
        &self,
        config: LibraryActorConfig,
        queue: Arc<PostgresQueueService>,
    ) -> LibraryActorHandle {
        Arc::new(Mutex::new(Box::new(
            DefaultLibraryActor::with_file_filter_policy(
                config,
                queue,
                Arc::clone(&self.observer),
                Arc::clone(&self.events),
                self.correlations.clone(),
                self.file_filters.clone(),
            ),
        )))
    }

    pub fn folder_actor(&self) -> Arc<dyn FolderScanActor> {
        self.folder_actor.clone()
    }

    pub fn enable_anime_profiles(&self, work: &AppUnitOfWork) {
        self.folder_actor
            .enable_anime_profiles(work.libraries.clone());
        self.titles.enable_anime_profiles(work.libraries.clone());
    }

    pub fn analyze_actor(&self) -> Arc<dyn MediaAnalyzeActor> {
        Arc::clone(&self.analyze_actor)
    }

    pub fn metadata_actor(&self) -> Arc<dyn MetadataActor> {
        self.titles()
    }

    pub fn series_provider(&self) -> Arc<dyn SeriesMetadataProvider> {
        self.titles()
    }

    /// Stores films and series with everything that TMDB says about them.
    pub fn titles(&self) -> Arc<TmdbMetadataActor> {
        Arc::clone(&self.titles)
    }

    pub fn indexer_actor(&self) -> Arc<dyn IndexerActor> {
        Arc::clone(&self.indexer_actor)
    }

    pub fn image_actor(&self) -> Arc<dyn ImageFetchActor> {
        Arc::clone(&self.image_actor)
    }
}
