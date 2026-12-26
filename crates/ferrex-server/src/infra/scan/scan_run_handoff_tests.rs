//! Deterministic durable-terminal/runtime-finalization handoff regression.
use super::*;
use ferrex_core::{
    database::{
        PostgresDatabase, repositories::media::PostgresMediaRepository,
    },
    domain::scan::{
        actors::{LibraryActorConfig, folder::ScannerFileFilterPolicy},
        orchestration::{
            NewScanStartCommand,
            budget::InMemoryBudget,
            config::OrchestratorConfig,
            dispatcher::DispatchStatus,
            events::stable_path_key,
            job::JobPriority,
            lease::{DequeueRequest, JobLease},
            missing::MissingMediaSettler,
            persistence::{PostgresCursorRepository, PostgresQueueService},
            queue::{QueueService, QueueTransitionOutcome},
            scan_cursor::ScanCursorId,
        },
    },
    infra::{image_service::ImageService, providers::TmdbApiProvider},
    types::{LibraryReference, LibraryType},
};
use sqlx::PgPool;
use std::path::Path;

struct ScanFixture {
    _tempdir: tempfile::TempDir,
    root: std::path::PathBuf,
    library_id: LibraryId,
    caller_id: Uuid,
    uow: Arc<AppUnitOfWork>,
    orchestrator: Arc<ScanOrchestrator>,
    control: ScanControlPlane,
}

/// An orchestrator over this database that persists seeds and nothing more: no
/// scheduler or provider worker runs.
async fn orchestrator(
    pool: &PgPool,
    uow: &Arc<AppUnitOfWork>,
    library_id: LibraryId,
    root: &std::path::Path,
) -> Arc<ScanOrchestrator> {
    let mut config = OrchestratorConfig::default();
    config.maintenance.enabled = false;
    orchestrator_with(config, pool, uow, library_id, root).await
}

async fn orchestrator_with(
    config: OrchestratorConfig,
    pool: &PgPool,
    uow: &Arc<AppUnitOfWork>,
    library_id: LibraryId,
    root: &std::path::Path,
) -> Arc<ScanOrchestrator> {
    let orchestrator = Arc::new(
        ScanOrchestrator::new(
            config.clone(),
            Arc::new(TmdbApiProvider::new()),
            Arc::new(ImageService::new(
                uow.media_files_read.clone(),
                uow.images.clone(),
                root.with_file_name("images"),
            )),
            uow.clone(),
            Arc::new(PostgresQueueService::new(pool.clone()).await.unwrap()),
            Arc::new(PostgresCursorRepository::new(pool.clone())),
            Arc::new(InMemoryBudget::new(config.budget.clone())),
            ScannerFileFilterPolicy::default()
                .with_ignored_path_patterns(vec!["**/Skipped/**".into()]),
        )
        .unwrap(),
    );
    register(&orchestrator, library_id, root).await;
    orchestrator.runtime().start_mailbox_runner().await.unwrap();
    orchestrator
}

async fn register(
    orchestrator: &ScanOrchestrator,
    library_id: LibraryId,
    root: &std::path::Path,
) {
    orchestrator
        .register_library(
            LibraryActorConfig {
                library: LibraryReference {
                    id: library_id,
                    name: "Synthetic handoff".into(),
                    library_type: LibraryType::Movies,
                    paths: vec![root.to_path_buf()],
                },
                root_paths: vec![root.to_path_buf()],
                max_outstanding_jobs: 8,
            },
            false,
        )
        .await
        .unwrap();
}

/// A movie library with one empty film folder.
async fn insert_library(pool: &PgPool, root: &std::path::Path) -> LibraryId {
    std::fs::create_dir_all(root.join("Synthetic Movie")).unwrap();
    let library_id = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',$3)")
        .bind(library_id.to_uuid()).bind(format!("handoff-{library_id}"))
        .bind(vec![root.to_str().unwrap()]).execute(pool).await.unwrap();
    library_id
}

async fn scan_fixture(pool: &PgPool) -> ScanFixture {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("movies");
    let library_id = insert_library(pool, &root).await;
    let caller_id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(caller_id)
        .bind(format!("handoff-{caller_id}"))
        .execute(pool)
        .await
        .unwrap();
    let uow = Arc::new(
        AppUnitOfWork::from_postgres(Arc::new(PostgresDatabase::from_pool(
            pool.clone(),
        )))
        .unwrap(),
    );
    let orchestrator = orchestrator(pool, &uow, library_id, &root).await;
    let control = ScanControlPlane::new(uow.clone(), orchestrator.clone());
    ScanFixture {
        _tempdir: fixture,
        root,
        library_id,
        caller_id,
        uow,
        orchestrator,
        control,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn terminal_predecessor_cannot_alias_or_finalize_new_admission(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let caller_id = fixture.caller_id;
    let uow = &fixture.uow;
    let orchestrator = &fixture.orchestrator;
    let control = &fixture.control;
    let progress = &control.inner.progress;
    let command_a = NewScanStartCommand {
        caller_id,
        library_id,
        command_id: Uuid::now_v7(),
        mode: ScanRunMode::Manual,
    };
    let a = uow
        .scan_runs
        .admit_start_command(command_a.clone())
        .await
        .unwrap();
    let original = progress
        .register_durable_run(a.record.run.clone())
        .await
        .unwrap();

    // Precisely hold the gap: A is durable-terminal but remains registered.
    uow.scan_runs
        .mark_terminal(ScanRunOutcome::new(
            original.scan_id(),
            ApiScanLifecycleStatus::Completed,
            Utc::now(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(progress.active_count(), Some(1));
    let command_b = Uuid::now_v7();
    let accepted = control
        .admit_start_command(
            caller_id,
            library_id,
            command_b,
            ScanRunMode::Manual,
        )
        .await
        .unwrap();
    assert_eq!(accepted.disposition, ScanStartDisposition::Created);
    assert_ne!(accepted.scan_id, original.scan_id());
    let successor = progress.lookup(&accepted.scan_id).await.unwrap();
    assert_eq!(successor.scan_id(), accepted.scan_id);
    assert_eq!(successor.correlation_id(), accepted.correlation_id);
    assert!(successor.seed_completed().await);
    assert!(progress.lookup(&original.scan_id()).await.is_err());

    let jobs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT correlation_id FROM orchestrator_jobs WHERE library_id=$1",
    )
    .bind(library_id.to_uuid())
    .fetch_all(&pool)
    .await
    .unwrap();
    // The library folder itself and the folder of the film.
    assert_eq!(jobs, vec![accepted.correlation_id; 2]);

    // A's delayed finalizer must leave B's key, aggregator and notifier intact.
    assert!(
        original
            .finalize_history(ScanLifecycleStatus::Completed)
            .await
    );
    assert_eq!(progress.active_count(), Some(1));
    assert_eq!(
        progress
            .inner
            .active_by_run_key
            .read()
            .await
            .get(&ScanRunMode::Manual.run_key(library_id))
            .unwrap()
            .scan_id(),
        accepted.scan_id
    );
    assert_eq!(
        progress
            .inner
            .aggregator
            .inner
            .runs
            .read()
            .await
            .get(&accepted.correlation_id)
            .unwrap()
            .scan_id(),
        accepted.scan_id
    );
    assert_eq!(
        progress
            .inner
            .movie_batch_notifiers
            .active_scan_ids(library_id)
            .await,
        HashSet::from([accepted.scan_id])
    );
    let history = control.history(8, None).await.unwrap().history;
    assert_eq!(history[0].scan_id, original.scan_id());

    // A stale pre-terminal snapshot cannot reclaim B's slot or restart A.
    let stale_a = control
        .seed_admitted_run(&a.record.run, ScanStartDisposition::Created)
        .await
        .unwrap();
    assert_eq!(stale_a.scan_id(), original.scan_id());
    assert_eq!(
        stale_a.lifecycle_status().await,
        ScanLifecycleStatus::Completed
    );
    assert_eq!(progress.active_count(), Some(1));
    for command in [command_a.command_id, command_b] {
        control
            .admit_start_command(
                caller_id,
                library_id,
                command,
                ScanRunMode::Manual,
            )
            .await
            .unwrap();
    }
    let after: Vec<Uuid> = sqlx::query_scalar(
        "SELECT correlation_id FROM orchestrator_jobs WHERE library_id=$1",
    )
    .bind(library_id.to_uuid())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(after, jobs);
    assert_eq!(
        progress.lookup(&accepted.scan_id).await.unwrap().scan_id(),
        accepted.scan_id
    );

    progress.forget_library(library_id).await;
    orchestrator.shutdown_filesystem_watchers().await;
    orchestrator.shutdown().await.unwrap();
}

async fn lease_folder(queue: &PostgresQueueService) -> JobLease {
    queue
        .dequeue(DequeueRequest {
            kind: JobKind::FolderScan,
            worker_id: "synthetic-watcher-worker".into(),
            lease_ttl: ChronoDuration::seconds(120),
            selector: None,
        })
        .await
        .unwrap()
        .unwrap()
}

async fn watcher_before_manual_journey(
    pool: PgPool,
    lease_before_start: bool,
    publish_before_start: bool,
) {
    let fixture = scan_fixture(&pool).await;
    let folder = fixture.root.join("Synthetic Movie");
    // The real folder dispatcher queues analysis; no analysis/provider worker
    // runs and no real media is opened.
    std::fs::write(folder.join("feature.mkv"), b"synthetic fixture").unwrap();
    let orchestrator = &fixture.orchestrator;
    let mut events = orchestrator.subscribe_job_events();
    orchestrator
        .command_library(
            fixture.library_id,
            LibraryActorCommand::FsEvents {
                root: LibraryRootsId(0),
                correlation_id: None,
                events: vec![FileSystemEvent {
                    version: 1,
                    correlation_id: None,
                    idempotency_key: Uuid::now_v7().to_string(),
                    library_id: fixture.library_id,
                    path_key: folder.to_str().unwrap().into(),
                    fingerprint: None,
                    path: folder,
                    old_path: None,
                    kind: FileSystemEventKind::Modified,
                    occurred_at: Utc::now(),
                }],
            },
        )
        .await
        .unwrap();
    let watcher_event = events.recv().await.unwrap();
    let queue = orchestrator.runtime().queue();
    let watcher_row: (Uuid, Option<Uuid>) = sqlx::query_as(
        "SELECT id,correlation_id FROM orchestrator_jobs WHERE library_id=$1",
    )
    .bind(fixture.library_id.to_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(watcher_row.1, None);
    let mut lease = if lease_before_start {
        Some(lease_folder(&queue).await)
    } else {
        None
    };
    if publish_before_start {
        assert!(matches!(
            orchestrator
                .runtime()
                .dispatcher()
                .dispatch(lease.as_ref().unwrap())
                .await,
            DispatchStatus::Success
        ));
    }

    let command = Uuid::now_v7();
    let accepted = fixture
        .control
        .admit_start_command(
            fixture.caller_id,
            fixture.library_id,
            command,
            ScanRunMode::Manual,
        )
        .await
        .unwrap();
    let progress = &fixture.control.inner.progress;
    let run = progress.lookup(&accepted.scan_id).await.unwrap();
    progress
        .inner
        .aggregator
        .inner
        .reconcile_run(&run, "synthetic_manual_seed")
        .await
        .unwrap();
    assert!(run.tracks_job_id(JobId(watcher_row.0)).await);
    if lease.is_none() {
        lease = Some(lease_folder(&queue).await);
    }
    let lease = lease.unwrap();
    if !publish_before_start {
        assert!(matches!(
            orchestrator.runtime().dispatcher().dispatch(&lease).await,
            DispatchStatus::Success
        ));
    }
    let children: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM orchestrator_jobs WHERE library_id=$1 AND kind=$2",
    )
    .bind(fixture.library_id.to_uuid())
    .bind(JobKind::MediaAnalyze as i16)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(children.len(), 1);
    let library_folder: Uuid = sqlx::query_scalar(
        "SELECT id FROM orchestrator_jobs WHERE library_id=$1 AND dedupe_key=$2",
    )
    .bind(fixture.library_id.to_uuid())
    .bind(format!("scan:{}:{}", fixture.library_id, fixture.root.display()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let expected = HashSet::from([
        JobId(watcher_row.0),
        JobId(children[0]),
        JobId(library_folder),
    ]);
    let owned: HashSet<_> = queue
        .durable_job_states(accepted.correlation_id, &[])
        .await
        .unwrap()
        .into_iter()
        .map(|job| job.job_id)
        .collect();
    assert_eq!(owned, expected);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orchestrator_jobs WHERE library_id=$1",
    )
    .bind(fixture.library_id.to_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        count, 3,
        "manual Start must merge the watcher root, not duplicate work"
    );

    // The library folder ends first, so that the watched folder is the last
    // one that the run knows of.
    let library_lease = lease_folder(&queue).await;
    assert_eq!(library_lease.job.id, JobId(library_folder));
    for (lease, correlation_id) in [
        (&library_lease, accepted.correlation_id),
        (&lease, watcher_event.meta.correlation_id),
    ] {
        assert_eq!(
            queue.complete_with_outcome(lease.lease_id).await.unwrap(),
            QueueTransitionOutcome::Applied
        );
        let completed = JobEvent::from_job(
            Some(correlation_id),
            fixture.library_id,
            lease.job.dedupe_key.clone(),
            stable_path_key(&lease.job.payload),
            JobEventPayload::Completed {
                job_id: lease.job.id,
                kind: JobKind::FolderScan,
                priority: lease.job.priority,
            },
        );
        progress
            .inner
            .aggregator
            .inner
            .handle_job_event(completed)
            .await;
    }
    assert!(!run.lifecycle_status().await.is_terminal());
    assert!(
        progress
            .inner
            .aggregator
            .inner
            .reconciliation_gate
            .is_required(accepted.correlation_id)
            .await
            || run.tracks_job_id(JobId(children[0])).await,
        "a last-root event must gate completion until exact descendant ownership is observed"
    );
    progress
        .inner
        .aggregator
        .inner
        .reconcile_run(&run, "synthetic_shared_root_completed")
        .await
        .unwrap();
    let snapshot = run.snapshot().await.unwrap();
    assert_eq!(snapshot.total_items, 3);
    assert_eq!(snapshot.completed_items, 2);
    assert!(run.has_active_items().await);
    assert_eq!(
        run.tracked_job_ids()
            .await
            .into_iter()
            .collect::<HashSet<_>>(),
        expected
    );
    let durable = fixture
        .uow
        .scan_runs
        .load_by_scan_id(accepted.scan_id)
        .await
        .unwrap()
        .unwrap();
    assert!(durable.is_active());
    assert_eq!(durable.total_items, 3);
    fixture
        .control
        .admit_start_command(
            fixture.caller_id,
            fixture.library_id,
            command,
            ScanRunMode::Manual,
        )
        .await
        .unwrap();
    let count_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orchestrator_jobs WHERE library_id=$1",
    )
    .bind(fixture.library_id.to_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count_after, count);
    progress.forget_library(fixture.library_id).await;
    orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_start_joins_ready_watcher_work_with_real_followup_progress(
    pool: PgPool,
) {
    watcher_before_manual_journey(pool, false, false).await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_start_owns_followups_from_a_previously_leased_uncorrelated_watcher(
    pool: PgPool,
) {
    watcher_before_manual_journey(pool, true, false).await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_start_owns_followups_published_before_it_joins_a_leased_watcher(
    pool: PgPool,
) {
    watcher_before_manual_journey(pool, true, true).await;
}

/// The same database and folders after a restart: a new queue, orchestrator
/// and scan manager that know only what was stored.
async fn restarted(
    pool: &PgPool,
    fixture: &ScanFixture,
) -> (Arc<ScanOrchestrator>, ScanControlPlane) {
    let orchestrator =
        orchestrator(pool, &fixture.uow, fixture.library_id, &fixture.root)
            .await;
    let control = ScanControlPlane::with_quiescence_window(
        fixture.uow.clone(),
        orchestrator.clone(),
        Duration::from_millis(100),
    );
    control.rehydrate_active_runs().await.unwrap();
    (orchestrator, control)
}

async fn active_jobs(
    pool: &PgPool,
    library_id: LibraryId,
) -> Vec<(i16, String)> {
    sqlx::query_as(
        "SELECT kind,state FROM orchestrator_jobs WHERE library_id=$1 AND state IN ('ready','deferred','leased') ORDER BY kind",
    )
    .bind(library_id.to_uuid())
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Runs every folder job that is ready, as a worker would.
async fn scan_ready_folders(orchestrator: &ScanOrchestrator) {
    let queue = orchestrator.runtime().queue();
    while let Some(lease) = queue
        .dequeue(DequeueRequest {
            kind: JobKind::FolderScan,
            worker_id: "synthetic-folder-worker".into(),
            lease_ttl: ChronoDuration::seconds(120),
            selector: None,
        })
        .await
        .unwrap()
    {
        assert_eq!(
            orchestrator.runtime().dispatcher().dispatch(&lease).await,
            DispatchStatus::Success
        );
        assert_eq!(
            queue.complete_with_outcome(lease.lease_id).await.unwrap(),
            QueueTransitionOutcome::Applied
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_start_that_loses_to_its_cancel_is_not_an_error(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let durable = fixture
        .uow
        .scan_runs
        .get_or_create_active(
            NewLibraryScanRun::new(library_id, ScanRunMode::Manual).running(),
        )
        .await
        .unwrap()
        .run;
    let progress = &fixture.control.inner.progress;
    let run = progress.register_durable_run(durable).await.unwrap();
    // The queue has let go of the run before its folders arrive there.
    let outcome = run
        .state
        .lock()
        .await
        .outcome(ScanLifecycleStatus::Canceled);
    let cancelled = fixture
        .orchestrator
        .cancel_run(library_id, run.correlation_id(), outcome)
        .await;
    assert!(cancelled.unwrap());

    let seeded = ensure_run_seeded(&run, &fixture.orchestrator).await;
    assert!(!seeded.unwrap(), "nothing was queued");
    assert!(active_jobs(&pool, library_id).await.is_empty());
    fixture.orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_cancelled_scan_stays_cancelled_and_loses_no_file(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let folder = fixture.root.join("Synthetic Movie");
    std::fs::write(folder.join("feature.mkv"), b"synthetic fixture").unwrap();
    let library_id = fixture.library_id;
    let analysis = vec![(JobKind::MediaAnalyze as i16, "ready".to_string())];
    let scan = fixture
        .control
        .start_library_scan(library_id, None, ScanRunMode::Manual)
        .await
        .unwrap()
        .scan_id;
    // The folder is done and remembered; only its film is still to be analysed.
    scan_ready_folders(&fixture.orchestrator).await;
    assert_eq!(active_jobs(&pool, library_id).await, analysis);

    let cancelled = fixture
        .control
        .cancel_scan(library_id, &scan)
        .await
        .unwrap();
    assert_eq!(cancelled.status, ScanLifecycleStatus::Canceled);
    assert!(active_jobs(&pool, library_id).await.is_empty());
    assert!(fixture.control.active_scans().await.is_empty());
    assert!(matches!(
        fixture.control.cancel_scan(library_id, &scan).await,
        Err(ScanControlError::ScanNotFound)
    ));
    fixture.orchestrator.shutdown().await.unwrap();

    let (orchestrator, control) = restarted(&pool, &fixture).await;
    assert!(control.active_scans().await.is_empty());
    assert!(active_jobs(&pool, library_id).await.is_empty());

    // The folder did not change, yet its film must not be missing for good.
    control
        .start_library_scan(library_id, None, ScanRunMode::Manual)
        .await
        .unwrap();
    scan_ready_folders(&orchestrator).await;
    assert_eq!(active_jobs(&pool, library_id).await, analysis);
    orchestrator.shutdown().await.unwrap();
}

/// Stands in for a long enqueue: nothing can be queued for this library while
/// another transaction holds its lineage lock.
async fn hold_lineage_lock(
    pool: &PgPool,
    library_id: LibraryId,
) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("scan-job-lineage:{library_id}"))
        .execute(&mut *blocker)
        .await
        .unwrap();
    blocker
}

/// Starts a scan while the lineage lock is held, and returns once its folders
/// are listed and wait to be queued.
async fn start_in_background(
    pool: &PgPool,
    fixture: &ScanFixture,
    scan: Uuid,
) -> tokio::task::JoinHandle<Result<ScanCommandAccepted, ScanControlError>> {
    let control = fixture.control.clone();
    let library_id = fixture.library_id;
    let starting = tokio::spawn(async move {
        control
            .start_library_scan(library_id, Some(scan), ScanRunMode::Manual)
            .await
    });
    let waits = "SELECT EXISTS(SELECT 1 FROM pg_locks l JOIN pg_database d ON d.oid=l.database WHERE d.datname=current_database() AND l.locktype='advisory' AND NOT l.granted)";
    while !sqlx::query_scalar::<_, bool>(waits)
        .fetch_one(pool)
        .await
        .unwrap()
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    starting
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancel_does_not_wait_for_folders_that_are_still_being_queued(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let blocker = hold_lineage_lock(&pool, library_id).await;
    let scan = Uuid::now_v7();
    let starting = start_in_background(&pool, &fixture, scan).await;
    let cancelling = tokio::spawn({
        let control = fixture.control.clone();
        async move { control.cancel_scan(library_id, &scan).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    blocker.rollback().await.unwrap();

    let cancelled = cancelling.await.unwrap().unwrap();
    assert_eq!(cancelled.status, ScanLifecycleStatus::Canceled);
    starting
        .await
        .unwrap()
        .expect("starting a scan that somebody cancels is not an error");
    assert!(active_jobs(&pool, library_id).await.is_empty());

    // The library accepts the next scan as usual.
    let next = fixture
        .control
        .start_library_scan(library_id, None, ScanRunMode::Manual)
        .await
        .unwrap();
    assert_eq!(next.disposition, ScanStartDisposition::Created);
    assert_eq!(active_jobs(&pool, library_id).await.len(), 2);
    fixture.orchestrator.shutdown().await.unwrap();
}

/// The status of a run in the database once it has ended.
async fn ended(pool: &PgPool, scan: Uuid) -> String {
    for _ in 0..400 {
        let status: Option<String> = sqlx::query_scalar(
            "SELECT status::text FROM library_scan_runs WHERE scan_id=$1 AND terminal_at IS NOT NULL",
        )
        .bind(scan)
        .fetch_optional(pool)
        .await
        .unwrap();
        if let Some(status) = status {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("scan {scan} did not end");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_paused_scan_waits_through_a_restart_and_then_finishes(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let other_root = fixture.root.with_file_name("other");
    let other = insert_library(&pool, &other_root).await;
    let folders = vec![(JobKind::FolderScan as i16, "ready".to_string()); 2];
    let scan = fixture
        .control
        .start_library_scan(library_id, None, ScanRunMode::Manual)
        .await
        .unwrap()
        .scan_id;
    let paused = fixture.control.pause_scan(library_id, &scan).await.unwrap();
    assert_eq!(paused.status, ScanLifecycleStatus::Paused);
    fixture.orchestrator.shutdown().await.unwrap();

    // This time the workers run, and they start before the runs are restored.
    let orchestrator =
        orchestrator(&pool, &fixture.uow, library_id, &fixture.root).await;
    register(&orchestrator, other, &other_root).await;
    orchestrator.start().await.unwrap();
    let control = ScanControlPlane::with_quiescence_window(
        fixture.uow.clone(),
        orchestrator.clone(),
        Duration::from_millis(100),
    );
    control.rehydrate_active_runs().await.unwrap();
    let elsewhere = control
        .start_library_scan(other, None, ScanRunMode::Manual)
        .await
        .unwrap()
        .scan_id;
    assert_eq!(ended(&pool, elsewhere).await, "completed");
    assert_eq!(active_jobs(&pool, library_id).await, folders);
    let restored = control.snapshot(&scan).await.unwrap();
    assert_eq!(restored.status, ScanLifecycleStatus::Paused);

    let mut frames = control.subscribe_scan(scan).await.unwrap();
    let resumed = control.resume_scan(library_id, &scan).await.unwrap();
    assert_eq!(resumed.status, ScanLifecycleStatus::Running);
    let last = loop {
        let frame = frames.recv().await.unwrap();
        if matches!(frame.event, ScanEventKind::Completed) {
            break frame.payload;
        }
    };
    // Only folders were read, so nothing is claimed about the other stages.
    let latencies = last.p95_stage_latencies_ms;
    assert!(latencies.scan > 0);
    assert_eq!((latencies.analyze, latencies.index), (0, 0));
    assert_eq!(ended(&pool, scan).await, "completed");
    assert!(active_jobs(&pool, library_id).await.is_empty());
    orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pause_does_not_wait_for_folders_that_are_still_being_queued(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let blocker = hold_lineage_lock(&pool, library_id).await;
    let scan = Uuid::now_v7();
    let starting = start_in_background(&pool, &fixture, scan).await;

    let paused = tokio::time::timeout(
        Duration::from_secs(5),
        fixture.control.pause_scan(library_id, &scan),
    )
    .await
    .expect("pause waited for the folders")
    .unwrap();
    assert_eq!(paused.status, ScanLifecycleStatus::Paused);
    blocker.rollback().await.unwrap();
    let started = starting.await.unwrap().unwrap();
    assert_eq!(started.status, ScanLifecycleStatus::Paused);

    // The folders are queued by now, and none of them is handed out.
    let folders = vec![(JobKind::FolderScan as i16, "ready".to_string()); 2];
    scan_ready_folders(&fixture.orchestrator).await;
    assert_eq!(active_jobs(&pool, library_id).await, folders);
    let resumed = fixture
        .control
        .resume_scan(library_id, &scan)
        .await
        .unwrap();
    assert_eq!(resumed.status, ScanLifecycleStatus::Running);
    scan_ready_folders(&fixture.orchestrator).await;
    assert!(active_jobs(&pool, library_id).await.is_empty());
    fixture.orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_scan_that_ends_after_a_restart_has_true_numbers(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let folder = fixture.root.join("Synthetic Movie");
    std::fs::write(folder.join("clip-sample.mkv"), b"synthetic").unwrap();
    let mut numbers = Vec::new();
    for _ in 0..2 {
        let (orchestrator, control) = restarted(&pool, &fixture).await;
        let scan = control
            .start_library_scan(library_id, None, ScanRunMode::Manual)
            .await
            .unwrap()
            .scan_id;
        scan_ready_folders(&orchestrator).await;
        orchestrator.shutdown().await.unwrap();
        drop(control);

        let (orchestrator, control) = restarted(&pool, &fixture).await;
        assert_eq!(ended(&pool, scan).await, "completed");
        let entry = control.history(1, None).await.unwrap().history.remove(0);
        assert_eq!((entry.scan_id, entry.mode), (scan, ScanRunMode::Manual));
        numbers.push((
            entry.validated_items,
            entry.known_unchanged_items,
            entry.skipped_items,
        ));
        orchestrator.shutdown().await.unwrap();

        // Whoever asks later gets the last frame, with the same numbers.
        let (orchestrator, control) = restarted(&pool, &fixture).await;
        let frames = control.events(&scan).await.unwrap();
        assert_eq!(frames.len(), 1);
        assert!(matches!(frames[0].event, ScanEventKind::Completed));
        let last = &frames[0].payload;
        assert_eq!(last.status, "completed");
        assert_eq!(Some(last.known_unchanged_items), numbers.last().unwrap().1);
        assert_eq!(Some(last.skipped_items), numbers.last().unwrap().2);
        orchestrator.shutdown().await.unwrap();
    }
    // At first the library folder and the film's folder hold no film, and the
    // sample is left out. Later both folders are as they were.
    assert_eq!(
        numbers,
        vec![(Some(0), Some(0), Some(3)), (Some(0), Some(2), Some(1))]
    );
}

async fn eventually<T>(
    what: &str,
    mut check: impl AsyncFnMut() -> Option<T>,
) -> T {
    for _ in 0..400 {
        if let Some(found) = check().await {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {what}");
}

/// Waits until the last sweep is over and the library is up to date.
async fn swept(pool: &PgPool, library_id: LibraryId) {
    eventually("the sweep ends", async || {
        sqlx::query_scalar::<_, bool>(
            "SELECT last_scan IS NOT NULL AND NOT EXISTS (SELECT 1 FROM library_scan_runs WHERE library_id=$1 AND terminal_at IS NULL) FROM libraries WHERE id=$1",
        )
        .bind(library_id.to_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
        .then_some(())
    })
    .await;
}

/// Makes the library due for a sweep that looks at every folder again.
async fn make_due(pool: &PgPool, library_id: LibraryId) {
    for statement in [
        "UPDATE scan_cursors SET last_scan_at = NOW() - INTERVAL '1 day' WHERE library_id=$1",
        "UPDATE libraries SET last_scan = NULL WHERE id=$1",
    ] {
        sqlx::query(statement)
            .bind(library_id.to_uuid())
            .execute(pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn sweeps_name_what_they_leave_out_and_do_not_fail(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    fixture.orchestrator.shutdown().await.unwrap();
    // A library keeps its type, so this takes another one.
    sqlx::query("DELETE FROM libraries")
        .execute(&pool)
        .await
        .unwrap();
    let library_id = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Series','tvshows',$2)")
        .bind(library_id.to_uuid())
        .bind(vec![fixture.root.to_str().unwrap()])
        .execute(&pool)
        .await
        .unwrap();
    // No scan looks at a season without its series, and nothing else is there.
    let season = fixture.root.join("Season 1");
    std::fs::rename(fixture.root.join("Synthetic Movie"), &season).unwrap();
    let mut config = OrchestratorConfig::default();
    config.maintenance.tick_interval_ms = 50;
    let orchestrator = orchestrator_with(
        config,
        &pool,
        &fixture.uow,
        library_id,
        &fixture.root,
    )
    .await;
    orchestrator.start().await.unwrap();
    // The library is up to date only after a sweep in which nothing failed.
    let sweep = async || {
        make_due(&pool, library_id).await;
        swept(&pool, library_id).await;
        sqlx::query_scalar::<_, String>(
            "SELECT code FROM media_problems WHERE resolved_at IS NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    assert_eq!(sweep().await, ["folder_not_scannable"]);
    assert_eq!(sweep().await, ["folder_not_scannable"]);
    std::fs::remove_dir(season).unwrap();
    // Nor does it follow a link.
    let link = fixture.root.join("Linked Show");
    std::os::unix::fs::symlink(fixture.root.parent().unwrap(), &link).unwrap();
    assert_eq!(sweep().await, ["folder_with_links"]);
    std::fs::remove_file(link).unwrap();
    assert!(sweep().await.is_empty());
    // None of that is worth an entry in the history.
    let kept =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM library_scan_runs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, 0);
    orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn sweeps_that_found_something_or_failed_are_in_the_history(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    fixture.orchestrator.shutdown().await.unwrap();
    let library_id = fixture.library_id;
    let mut config = OrchestratorConfig::default();
    config.maintenance.tick_interval_ms = 50;
    config.maintenance.error_backoff_ms = 1;

    // The first sweep finds the folder, and the server stops before a worker
    // gets to it.
    let mut idle = config.clone();
    idle.queue.max_parallel_scans = 0;
    let stopped =
        orchestrator_with(idle, &pool, &fixture.uow, library_id, &fixture.root)
            .await;
    stopped.start().await.unwrap();
    eventually("the sweep is queued", async || {
        (active_jobs(&pool, library_id).await.len() == 1).then_some(())
    })
    .await;
    stopped.shutdown().await.unwrap();

    let orchestrator = orchestrator_with(
        config,
        &pool,
        &fixture.uow,
        library_id,
        &fixture.root,
    )
    .await;
    let control =
        ScanControlPlane::new(fixture.uow.clone(), orchestrator.clone());
    orchestrator.start().await.unwrap();
    let latest_of = async |count: usize| {
        eventually("the sweep is in the history", async || {
            let mut history = control.history(10, None).await.unwrap().history;
            (history.len() == count).then(|| history.remove(0))
        })
        .await
    };
    let found = latest_of(1).await;
    assert_eq!(found.mode, ScanRunMode::Maintenance);
    assert_eq!(found.status, ScanLifecycleStatus::Completed);
    assert_eq!((found.total_items, found.skipped_items), (1, Some(1)));

    // Nothing has changed since, which is not worth an entry.
    swept(&pool, library_id).await;
    make_due(&pool, library_id).await;
    swept(&pool, library_id).await;
    assert_eq!(latest_of(1).await.scan_id, found.scan_id);

    // Otherwise it could be a share that is off.
    std::fs::write(fixture.root.join("notes.txt"), b"for me").unwrap();
    std::fs::remove_dir(fixture.root.join("Synthetic Movie")).unwrap();
    make_due(&pool, library_id).await;
    let gone = latest_of(2).await;
    assert_eq!(gone.status, ScanLifecycleStatus::Completed);
    assert_eq!(gone.reason_details[0].reason_code, "path_missing");

    // A sweep that cannot read the library is tried again and again.
    swept(&pool, library_id).await;
    std::fs::remove_dir_all(&fixture.root).unwrap();
    make_due(&pool, library_id).await;
    let failed = eventually("the sweep fails twice", async || {
        let failed = latest_of(3).await;
        (failed.repeats > 1).then_some(failed)
    })
    .await;
    assert_eq!(failed.status, ScanLifecycleStatus::Failed);
    assert_eq!(failed.failed_items, 1);
    assert_eq!(failed.last_error.as_deref(), Some("folder_unreadable"));
    assert_eq!(
        failed.reason_details[0].path.as_deref(),
        fixture.root.to_str()
    );
    orchestrator.shutdown().await.unwrap();
}

/// Somebody can enter a folder to skip when the library has its film already.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_in_a_folder_to_skip_leaves_its_library(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    fixture.orchestrator.shutdown().await.unwrap();
    let library_id = fixture.library_id;
    let folder = fixture.root.join("Skipped");
    let film = folder.join("film.mkv");
    std::fs::create_dir(folder).unwrap();
    std::fs::write(&film, b"synthetic fixture").unwrap();
    sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,'movie',$3,'film.mkv',17)")
        .bind(library_id.to_uuid())
        .bind(Uuid::now_v7())
        .bind(film.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let mut config = OrchestratorConfig::default();
    config.maintenance.tick_interval_ms = 50;
    config.missing_files.grace_ms = 1;
    config.missing_files.settle_interval_ms = 1_000;
    let orchestrator = orchestrator_with(
        config,
        &pool,
        &fixture.uow,
        library_id,
        &fixture.root,
    )
    .await;
    orchestrator.start().await.unwrap();
    eventually("the film has left", async || {
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT is_available FROM media_files",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
        .then_some(())
    })
    .await;
    assert!(film.exists());
    orchestrator.shutdown().await.unwrap();
}

/// A film that the library knows from another folder.
async fn insert_film(pool: &PgPool, library_id: LibraryId, film: &Path) {
    let about = std::fs::metadata(film).unwrap();
    let written: chrono::DateTime<Utc> = about.modified().unwrap().into();
    sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size,fingerprint_mtime_ms) VALUES($1,$2,'movie',$3,'film.mkv',$4,$5)")
        .bind(library_id.to_uuid())
        .bind(Uuid::now_v7())
        .bind(film.to_str().unwrap())
        .bind(about.len() as i64)
        .bind(written.timestamp_millis())
        .execute(pool)
        .await
        .unwrap();
}

/// Whether the films are missed, by their paths.
async fn missed(pool: &PgPool) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT file_path,missing_since IS NOT NULL FROM media_files WHERE is_available ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Somebody has moved the films of a library into other folders. A sweep does
/// not come to all of them at once.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_sweep_misses_what_is_outside_when_it_has_read_all_folders(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    fixture.orchestrator.shutdown().await.unwrap();
    let library_id = fixture.library_id;
    std::fs::create_dir(fixture.root.join("Another Movie")).unwrap();
    let old = fixture.root.with_file_name("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("film.mkv"), b"film").unwrap();
    insert_film(&pool, library_id, &old.join("film.mkv")).await;
    let mut config = OrchestratorConfig::default();
    config.maintenance.tick_interval_ms = 50;
    config.maintenance.max_root_entries_per_library = 1;
    let orchestrator = orchestrator_with(
        config,
        &pool,
        &fixture.uow,
        library_id,
        &fixture.root,
    )
    .await;
    orchestrator.start().await.unwrap();
    swept(&pool, library_id).await;
    assert!(!missed(&pool).await[0].1, "one folder is left");
    make_due(&pool, library_id).await;
    eventually("it is missed", async || {
        missed(&pool).await[0].1.then_some(())
    })
    .await;
    orchestrator.shutdown().await.unwrap();
}

/// Somebody leaves the old folder of a library out, and that is scanned. The
/// new folder comes while it still is. Nobody knows what is in there before it
/// has been read, so nothing is missed until then.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_that_a_library_gets_during_a_scan_is_read_as_well(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    fixture.orchestrator.shutdown().await.unwrap();
    let library_id = fixture.library_id;
    let home = fixture.root.parent().unwrap().canonicalize().unwrap();
    let [old, new, gone] =
        ["old/Heat", "new/Heat", "old/Rocky"].map(|name| home.join(name));
    for (folder, film) in [(&old, "Heat"), (&gone, "Another film")] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("film.mkv"), film).unwrap();
        insert_film(&pool, library_id, &folder.join("film.mkv")).await;
    }
    let film = |folder: &Path| folder.join("film.mkv").display().to_string();
    let films = |is_missed| [(film(&new), false), (film(&gone), is_missed)];

    let (orchestrator, control) = restarted(&pool, &fixture).await;
    let paused = async || {
        let mode = ScanRunMode::Manual;
        let scan = control.start_library_scan(library_id, None, mode).await;
        let scan = scan.unwrap().scan_id;
        control.pause_scan(library_id, &scan).await.unwrap();
        scan
    };
    let scan = paused().await;
    std::fs::create_dir(home.join("new")).unwrap();
    std::fs::rename(&old, &new).unwrap();
    let libraries = &fixture.uow.libraries;
    let was = libraries.get_library(library_id).await.unwrap().unwrap();
    let mut library = was.clone();
    library.paths.push(home.join("new"));
    libraries.update_library(&was, library).await.unwrap();
    control.resume_scan(library_id, &scan).await.unwrap();
    scan_ready_folders(&orchestrator).await;
    assert_eq!(ended(&pool, scan).await, "completed");
    eventually("the new folder is read", async || {
        scan_ready_folders(&orchestrator).await;
        (missed(&pool).await[0].0 == film(&new)).then_some(())
    })
    .await;
    assert_eq!(missed(&pool).await, films(false));

    // Whoever saves other folders does not wait for a scan that is paused.
    let scan = paused().await;
    let next = control.scan_anew(library_id).await.unwrap().scan_id;
    assert_eq!(ended(&pool, scan).await, "canceled");
    scan_ready_folders(&orchestrator).await;
    assert_eq!(ended(&pool, next).await, "completed");
    eventually("the other film is missed", async || {
        (missed(&pool).await == films(true)).then_some(())
    })
    .await;
    orchestrator.shutdown().await.unwrap();
}

/// Somebody deletes a film and starts a scan of its library. The library does
/// not list that folder any more, so the scan itself does not come to it. While
/// it is paused, they give the folder of another film its proper name.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_manual_scan_notices_a_film_whose_folder_is_gone(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let (library_id, root) = (fixture.library_id, &fixture.root);
    let other_root = root.with_file_name("others");
    let other = insert_library(&pool, &other_root).await;
    let folders = [(library_id, root), (other, &other_root)];
    let folders = folders.map(|(library_id, root)| {
        (
            library_id,
            root.join("Deleted Film").to_str().unwrap().to_owned(),
        )
    });
    for (library_id, folder) in folders.clone() {
        sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,'movie',$3,'film.mkv',17)")
            .bind(library_id.to_uuid())
            .bind(Uuid::now_v7())
            .bind(format!("{folder}/film.mkv"))
            .execute(&pool)
            .await
            .unwrap();
        let cursor = ScanCursor {
            id: ScanCursorId::new(library_id, &vec![folder.clone().into()]),
            folder_path_norm: folder,
            listing_hash: "listed once".into(),
            entry_count: 1,
            last_scan_at: Utc::now(),
            last_modified_at: None,
            device_id: None,
        };
        let cursors = fixture.orchestrator.cursor_repository();
        cursors.upsert(cursor).await.unwrap();
    }
    let missed = async || -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT library_id FROM media_files WHERE missing_since IS NOT NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let real = root.canonicalize().unwrap();
    let [old, new] = ["Heat", "Heat (1995)"].map(|name| real.join(name));
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("film.mkv"), b"another film").unwrap();
    insert_film(&pool, library_id, &old.join("film.mkv")).await;

    let (orchestrator, control) = restarted(&pool, &fixture).await;
    let start = async || {
        let mode = ScanRunMode::Manual;
        let scan = control.start_library_scan(library_id, None, mode).await;
        scan.unwrap().scan_id
    };
    // One that somebody stops says nothing about what is gone.
    let stopped = start().await;
    control.cancel_scan(library_id, &stopped).await.unwrap();
    let scan = start().await;
    // The film can have moved to a folder that the scan still has to read. So
    // nobody misses it before the end, however long somebody pauses the scan.
    control.pause_scan(library_id, &scan).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(missed().await.is_empty());
    std::fs::rename(&old, &new).unwrap();
    control.resume_scan(library_id, &scan).await.unwrap();
    scan_ready_folders(&orchestrator).await;
    assert_eq!(ended(&pool, scan).await, "completed");
    // The folder is forgotten too. Otherwise nobody would look into it when it
    // is back as it was.
    let known = eventually("the folder is forgotten", async || {
        let known: Vec<String> = sqlx::query_scalar(
            "SELECT folder_path_norm FROM scan_cursors WHERE listing_hash='listed once'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        (known.len() < 2).then_some(known)
    })
    .await;
    assert_eq!(known, [folders[1].1.clone()], "only in this library");
    // The scan has listed the folders before one of them got its new name. It
    // is read now, and then the film is no longer missed.
    assert_eq!(missed().await, [library_id.to_uuid(); 2]);
    scan_ready_folders(&orchestrator).await;
    assert_eq!(missed().await, [library_id.to_uuid()]);
    let moved: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM media_files WHERE file_path=$1 AND is_available)",
    )
    .bind(new.join("film.mkv").to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(moved);

    // Its share is away as a whole, so nobody knows what is really gone.
    let files = Arc::new(PostgresMediaRepository::new(pool.clone()));
    let settler = MissingMediaSettler::new(files, Duration::ZERO);
    let later = Utc::now() + ChronoDuration::days(1);
    let away = root.with_file_name("away");
    std::fs::rename(root, &away).unwrap();
    std::fs::create_dir(root).unwrap();
    let settled = settler.settle(later).await.unwrap();
    assert_eq!((settled.tombstoned, settled.deferred), (0, 1));
    std::fs::remove_dir(root).unwrap();
    std::fs::rename(&away, root).unwrap();
    assert_eq!(settler.settle(later).await.unwrap().tombstoned, 1);
    orchestrator.shutdown().await.unwrap();
    fixture.orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_scan_does_not_count_the_work_of_others(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let scan = fixture
        .control
        .start_library_scan(library_id, None, ScanRunMode::Manual)
        .await
        .unwrap()
        .scan_id;
    let progress = &fixture.control.inner.progress;
    let aggregator = &progress.inner.aggregator.inner;
    let run = progress.lookup(&scan).await.unwrap();
    aggregator
        .reconcile_run(&run, "synthetic_seed")
        .await
        .unwrap();
    let own = run.snapshot().await.unwrap();
    assert_eq!((own.total_items, own.completed_items), (2, 0));

    // A file change elsewhere in the library, once done and once given up.
    let path = "/synthetic/elsewhere";
    let (kind, priority) = (JobKind::FolderScan, JobPriority::P0);
    for payload in [
        JobEventPayload::Completed {
            job_id: JobId::new(),
            kind,
            priority,
        },
        JobEventPayload::DeadLettered {
            job_id: JobId::new(),
            kind,
            priority,
        },
    ] {
        aggregator
            .handle_job_event(JobEvent::from_job(
                Some(Uuid::now_v7()),
                library_id,
                format!("scan:{library_id}:{path}"),
                SubjectKey::path(path).ok(),
                payload,
            ))
            .await;
    }
    let after = run.snapshot().await.unwrap();
    assert_eq!((after.total_items, after.completed_items), (2, 0));
    fixture.orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_next_scan_tries_a_failed_file_again(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let film = fixture.root.join("Synthetic Movie").join("feature.mkv");
    std::fs::write(&film, b"synthetic fixture").unwrap();
    let queue = fixture.orchestrator.runtime().queue();
    let scan = async || {
        let scan = fixture
            .control
            .start_library_scan(library_id, None, ScanRunMode::Manual)
            .await
            .unwrap()
            .scan_id;
        scan_ready_folders(&fixture.orchestrator).await;
        let analysis = queue
            .dequeue(DequeueRequest {
                kind: JobKind::MediaAnalyze,
                worker_id: "synthetic-analysis-worker".into(),
                lease_ttl: ChronoDuration::seconds(120),
                selector: None,
            })
            .await
            .unwrap();
        (scan, analysis)
    };

    // Stands for a provider that refused the key of the server.
    let (first, analysis) = scan().await;
    let error = "TMDB search failed: Invalid API key".to_string();
    queue
        .dead_letter_with_outcome(analysis.unwrap().lease_id, Some(error))
        .await
        .unwrap();
    fixture
        .control
        .cancel_scan(library_id, &first)
        .await
        .unwrap();

    // Nothing in the folder has changed, but the file has an open problem.
    let (second, analysis) = scan().await;
    let analysis = analysis.expect("the file is tried again");
    assert_eq!(
        analysis.job.dedupe_key,
        format!("analyze:{library_id}:{}", film.display())
    );
    queue
        .complete_with_outcome(analysis.lease_id)
        .await
        .unwrap();
    fixture
        .control
        .cancel_scan(library_id, &second)
        .await
        .unwrap();

    let (_, analysis) = scan().await;
    assert!(analysis.is_none(), "a solved file rests until it changes");
    fixture.orchestrator.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_that_cannot_be_read_is_not_an_empty_library(pool: PgPool) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    let folder = fixture.root.join("Synthetic Movie");
    std::fs::remove_dir_all(&fixture.root).unwrap();
    let (orchestrator, control) = restarted(&pool, &fixture).await;
    let scan = async || {
        control
            .start_library_scan(library_id, None, ScanRunMode::Manual)
            .await
            .unwrap()
            .scan_id
    };
    let open = async || -> Vec<(String, String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT path,code,last_run_id FROM media_problems WHERE resolved_at IS NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    let unreadable = scan().await;
    assert_eq!(ended(&pool, unreadable).await, "failed");
    let entry = control.history(1, None).await.unwrap().history.remove(0);
    assert_eq!(entry.last_error.as_deref(), Some("folder_unreadable"));
    assert_eq!(entry.failed_items, 1);
    let root = fixture.root.to_str().unwrap().to_string();
    assert_eq!(
        open().await,
        vec![(root, "folder_unreadable".into(), Some(unreadable))]
    );

    std::fs::create_dir_all(&folder).unwrap();
    scan().await;
    assert!(open().await.is_empty());
    orchestrator.shutdown().await.unwrap();
}
