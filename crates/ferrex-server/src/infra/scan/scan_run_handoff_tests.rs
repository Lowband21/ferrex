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
    let config = OrchestratorConfig::default();
    let orchestrator = Arc::new(
        ScanOrchestrator::new(
            config.clone(),
            Arc::new(TmdbApiProvider::new()),
            Arc::new(ImageService::new(
                uow.media_files_read.clone(),
                uow.images.clone(),
                fixture.path().join("images"),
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
                    paths: vec![root.clone()],
                },
                root_paths: vec![root.clone()],
                max_outstanding_jobs: 8,
            },
            false,
        )
        .await
        .unwrap();
    orchestrator.runtime().start_mailbox_runner().await.unwrap();
    // The mailbox persists seed jobs; no scheduler/provider workers run.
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
