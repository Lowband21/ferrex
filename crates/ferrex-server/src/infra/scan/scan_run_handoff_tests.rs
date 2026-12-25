//! Deterministic durable-terminal/runtime-finalization handoff regression.
use super::*;
use ferrex_core::{
    database::PostgresDatabase,
    domain::scan::{
        actors::{LibraryActorConfig, folder::ScannerFileFilterPolicy},
        orchestration::{
            NewScanStartCommand,
            budget::InMemoryBudget,
            config::OrchestratorConfig,
            dispatcher::DispatchStatus,
            events::stable_path_key,
            lease::{DequeueRequest, JobLease},
            persistence::{PostgresCursorRepository, PostgresQueueService},
            queue::{QueueService, QueueTransitionOutcome},
        },
    },
    infra::{image_service::ImageService, providers::TmdbApiProvider},
    types::{LibraryReference, LibraryType},
};
use sqlx::PgPool;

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
    let config = OrchestratorConfig::default();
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
            ScannerFileFilterPolicy::default(),
        )
        .unwrap(),
    );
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
    orchestrator.runtime().start_mailbox_runner().await.unwrap();
    orchestrator
}

async fn scan_fixture(pool: &PgPool) -> ScanFixture {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("movies");
    std::fs::create_dir_all(root.join("Synthetic Movie")).unwrap();
    let library_id = LibraryId::new();
    let caller_id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(caller_id)
        .bind(format!("handoff-{caller_id}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',$3)")
        .bind(library_id.to_uuid()).bind(format!("handoff-{library_id}"))
        .bind(vec![root.to_str().unwrap()]).execute(pool).await.unwrap();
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
        .mark_terminal(
            original.scan_id(),
            ApiScanLifecycleStatus::Completed,
            Utc::now(),
            None,
        )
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
    assert_eq!(progress.history(8).await[0].scan_id, original.scan_id());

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
    let control =
        ScanControlPlane::new(fixture.uow.clone(), orchestrator.clone());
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
    let artifacts = run
        .state
        .lock()
        .await
        .terminal_artifacts(ScanLifecycleStatus::Canceled);
    let cancellation = RunCancellation {
        library_id,
        progress: artifacts.progress,
        cancelled_at: Utc::now(),
        reason: SCAN_CANCELLED.to_string(),
    };
    let cancelled = fixture
        .orchestrator
        .cancel_run(run.correlation_id(), cancellation)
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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancel_does_not_wait_for_folders_that_are_still_being_queued(
    pool: PgPool,
) {
    let fixture = scan_fixture(&pool).await;
    let library_id = fixture.library_id;
    // Stand in for a long enqueue: nothing can be queued for this library
    // while another transaction holds its lineage lock.
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("scan-job-lineage:{library_id}"))
        .execute(&mut *blocker)
        .await
        .unwrap();
    let scan = Uuid::now_v7();
    let starting = tokio::spawn({
        let control = fixture.control.clone();
        async move {
            control
                .start_library_scan(library_id, Some(scan), ScanRunMode::Manual)
                .await
        }
    });
    let progress = &fixture.control.inner.progress;
    while progress.lookup(&scan).await.is_err() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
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
