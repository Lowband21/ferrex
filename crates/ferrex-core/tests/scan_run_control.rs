#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Cancelling and pausing a run against the real queue: what leaves it, what
//! stays, what waits, and that nothing comes back or goes on by itself.
use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use ferrex_core::{
    api::types::{ScanLifecycleStatus, ScanRunMode},
    domain::scan::orchestration::{
        DispatchStatus, InProcJobEventBus, JobDispatcher,
        LibraryScanRunProgressUpdate, NewLibraryScanRun,
        OrchestratorRuntimeBuilder, PostgresScanRunRepository, RemovedJob,
        ScanRunCounts, ScanRunOutcome, ScanRunRepository,
        budget::{InMemoryBudget, WorkloadBudget, WorkloadType},
        build_root_scan_context,
        config::OrchestratorConfig,
        context::{
            EpisodeHint, EpisodeLink, EpisodeScanHierarchy, MovieRootPath,
            MovieScanHierarchy, ScanNodeKind, SeasonLink, SeriesHint,
            SeriesLink, SeriesRootPath,
        },
        events::JobEventPayload,
        job::{
            AnalyzeScanHierarchy, DependencyKey, EnqueueRequest,
            EpisodeMatchJob, FolderScanJob, JobId, JobKind, JobPayload,
            JobPriority, MediaFingerprint, MetadataEnrichJob, ScanReason,
            SeriesResolveJob,
        },
        lease::{DequeueRequest, JobLease, QueueSelector},
        persistence::PostgresQueueService,
        queue::{
            FailOutcome, LeaseExpiryScanner, QueueService,
            QueueTransitionOutcome,
        },
        scan_cursor::ScanCursorId,
    },
    error::MediaError,
    types::{
        LibraryId, LibraryReference, LibraryType, MediaID, VideoMediaType,
    },
};
use sqlx::PgPool;
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Barrier;
use uuid::Uuid;

#[path = "fixtures/lock_order.rs"]
mod lock_order;

async fn library(pool: &PgPool, library_type: LibraryType) -> LibraryReference {
    let id = LibraryId::new();
    let root = format!("/synthetic/cancel/{id}");
    sqlx::query(
        "INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,$3,$4)",
    )
    .bind(id.to_uuid())
    .bind(format!("cancel-{id}"))
    .bind(match library_type {
        LibraryType::Movies => "movies",
        LibraryType::Series => "tvshows",
    })
    .bind(vec![root.clone()])
    .execute(pool)
    .await
    .unwrap();
    LibraryReference {
        id,
        name: "Synthetic cancellation".into(),
        library_type,
        paths: vec![root.into()],
    }
}

async fn start(
    pool: &PgPool,
    lib: &LibraryReference,
    mode: ScanRunMode,
) -> Uuid {
    let run = PostgresScanRunRepository::new(pool.clone())
        .get_or_create_active(NewLibraryScanRun::new(lib.id, mode).running())
        .await
        .unwrap()
        .run;
    assert_eq!(run.scan_id, run.correlation_id);
    run.scan_id
}

async fn cancel(
    queue: &PostgresQueueService,
    lib: &LibraryReference,
    scan_id: Uuid,
) -> Option<Vec<RemovedJob>> {
    queue
        .cancel_run(
            lib.id,
            ScanRunOutcome {
                last_error: Some("scan_cancelled".into()),
                counts: ScanRunCounts {
                    total: 9,
                    validated: 3,
                    failed: 1,
                    ..ScanRunCounts::default()
                },
                ..ScanRunOutcome::new(
                    scan_id,
                    ScanLifecycleStatus::Canceled,
                    Utc::now(),
                )
            },
        )
        .await
        .unwrap()
}

fn folder(
    lib: &LibraryReference,
    name: &str,
    reason: ScanReason,
    owner: Option<Uuid>,
) -> EnqueueRequest {
    let root = lib.paths[0].to_str().unwrap();
    let mut request = EnqueueRequest::new(
        JobPriority::P1,
        JobPayload::FolderScan(FolderScanJob {
            context: build_root_scan_context(
                lib,
                root,
                format!("{root}/{name}"),
            )
            .unwrap(),
            scan_reason: reason,
            enqueue_time: Utc::now(),
            device_id: None,
        }),
    );
    request.correlation_id = owner;
    request
}

fn seed(lib: &LibraryReference, name: &str, owner: Uuid) -> EnqueueRequest {
    folder(lib, name, ScanReason::BulkSeed, Some(owner))
}

fn follow_up(
    lib: &LibraryReference,
    name: &str,
    parent: &JobLease,
) -> EnqueueRequest {
    let mut request =
        folder(lib, name, ScanReason::BulkSeed, parent.job.correlation_id);
    request.parent_job_id = Some(parent.job.id);
    request
}

fn series_root(lib: &LibraryReference, name: &str) -> SeriesRootPath {
    SeriesRootPath::try_new(format!("{}/{name}", lib.paths[0].display()))
        .unwrap()
}

fn resolve(
    lib: &LibraryReference,
    root: &SeriesRootPath,
    owner: Uuid,
) -> EnqueueRequest {
    let mut request = EnqueueRequest::new(
        JobPriority::P1,
        JobPayload::SeriesResolve(SeriesResolveJob {
            library_id: lib.id,
            series_root_path: root.clone(),
            hint: None,
            folder_name: "Synthetic Show".into(),
            scan_reason: ScanReason::BulkSeed,
        }),
    );
    request.correlation_id = Some(owner);
    request
}

fn episode(
    lib: &LibraryReference,
    root: &SeriesRootPath,
    number: u16,
    owner: Uuid,
) -> EnqueueRequest {
    let mut request = EnqueueRequest::new(
        JobPriority::P1,
        JobPayload::EpisodeMatch(EpisodeMatchJob {
            library_id: lib.id,
            media_id: MediaID::new(VideoMediaType::Episode),
            path_norm: format!("{}/S01E{number:02}.mkv", root.as_str()),
            fingerprint: MediaFingerprint::default(),
            hierarchy: EpisodeScanHierarchy {
                series_root_path: root.clone(),
                series: SeriesLink::Hint(SeriesHint {
                    title: "Synthetic Show".into(),
                    slug: None,
                    year: None,
                    region: None,
                }),
                season: SeasonLink::Number(1),
                episode: EpisodeLink::Hint(EpisodeHint {
                    number,
                    title: None,
                    address: None,
                    sidecar: None,
                }),
                additional_episodes: Vec::new(),
            },
            node: ScanNodeKind::EpisodeFile,
            scan_reason: ScanReason::BulkSeed,
        }),
    )
    .with_dependency(DependencyKey::series_root(root));
    request.correlation_id = Some(owner);
    request
}

/// Looks up the film in a folder.
fn enrich(lib: &LibraryReference, folder: &str, owner: Uuid) -> EnqueueRequest {
    let mut request = EnqueueRequest::new(
        JobPriority::P1,
        JobPayload::MetadataEnrich(MetadataEnrichJob {
            library_id: lib.id,
            media_id: MediaID::new(VideoMediaType::Movie),
            variant: VideoMediaType::Movie,
            hierarchy: AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
                movie_root_path: MovieRootPath::try_new(folder).unwrap(),
                movie_id: None,
                extra_tag: None,
            }),
            node: ScanNodeKind::MovieFolder,
            path_norm: format!("{folder}/film.mkv"),
            fingerprint: MediaFingerprint::default(),
            scan_reason: ScanReason::BulkSeed,
        }),
    );
    request.correlation_id = Some(owner);
    request
}

async fn enqueue(
    queue: &PostgresQueueService,
    request: EnqueueRequest,
) -> JobId {
    queue.enqueue(request).await.unwrap().job_id
}

async fn try_lease(
    queue: &PostgresQueueService,
    kind: JobKind,
    selector: Option<QueueSelector>,
) -> Option<JobLease> {
    queue
        .dequeue(DequeueRequest {
            kind,
            worker_id: "synthetic-worker".into(),
            lease_ttl: ChronoDuration::seconds(60),
            selector,
        })
        .await
        .unwrap()
}

async fn lease(queue: &PostgresQueueService, kind: JobKind) -> JobLease {
    try_lease(queue, kind, None).await.expect("a job is ready")
}

fn progress(
    scan_id: Uuid,
    status: ScanLifecycleStatus,
    sequence: u64,
) -> LibraryScanRunProgressUpdate {
    LibraryScanRunProgressUpdate {
        scan_id,
        status: Some(status),
        completed_items: sequence,
        total_items: 100,
        retrying_items: 0,
        dead_lettered_items: 0,
        current_path: None,
        tracked_job_ids: Vec::new(),
        seed_completed: false,
        sequence,
    }
}

/// Active jobs of a library with everybody who owns them.
async fn active(
    pool: &PgPool,
    lib: &LibraryReference,
) -> Vec<(JobId, HashSet<Uuid>)> {
    let rows: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
        r#"
        SELECT job.id, COALESCE(array_agg(owner.correlation_id)
                   FILTER (WHERE owner.correlation_id IS NOT NULL), '{}')
        FROM orchestrator_jobs job
        LEFT JOIN orchestrator_job_enrollments owner ON owner.job_id = job.id
        WHERE job.library_id = $1
          AND job.state IN ('ready','deferred','leased')
        GROUP BY job.id
        "#,
    )
    .bind(lib.id.to_uuid())
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(id, owners)| (JobId(id), owners.into_iter().collect()))
        .collect()
}

fn ids(jobs: &[(JobId, HashSet<Uuid>)]) -> HashSet<JobId> {
    jobs.iter().map(|(id, _)| *id).collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancelling_takes_only_the_work_nobody_else_needs(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    let other = start(&pool, &lib, ScanRunMode::Maintenance).await;
    let sweep = Uuid::now_v7();

    let running = enqueue(&queue, seed(&lib, "running", scan)).await;
    let lease = lease(&queue, JobKind::FolderScan).await;
    assert_eq!(lease.job.id, running);
    let waiting = enqueue(&queue, seed(&lib, "waiting", scan)).await;
    let child = enqueue(&queue, follow_up(&lib, "child", &lease)).await;

    let shared = enqueue(&queue, seed(&lib, "shared", scan)).await;
    enqueue(&queue, seed(&lib, "shared", other)).await;
    let swept = enqueue(
        &queue,
        folder(&lib, "swept", ScanReason::MaintenanceSweep, Some(sweep)),
    )
    .await;
    enqueue(&queue, seed(&lib, "swept", scan)).await;
    // While a scan runs, the library gives its correlation to file changes.
    let changed = enqueue(
        &queue,
        folder(&lib, "changed", ScanReason::HotChange, Some(scan)),
    )
    .await;
    // A change that was queued before the scan started, and joined by it.
    let changed_before =
        enqueue(&queue, folder(&lib, "before", ScanReason::HotChange, None))
            .await;
    enqueue(&queue, seed(&lib, "before", scan)).await;

    let removed = cancel(&queue, &lib, scan).await.expect("run was active");
    assert_eq!(
        removed.iter().map(|job| job.job_id).collect::<HashSet<_>>(),
        HashSet::from([running, waiting, child])
    );
    assert_eq!(
        removed
            .iter()
            .filter(|job| job.was_leased)
            .map(|job| job.job_id)
            .collect::<Vec<_>>(),
        vec![running]
    );

    let left = active(&pool, &lib).await;
    assert_eq!(
        ids(&left),
        HashSet::from([shared, swept, changed, changed_before])
    );
    for (job, owners) in &left {
        assert!(!owners.contains(&scan), "{job} still belongs to the scan");
        assert!(!owners.is_empty(), "{job} lost its last owner");
    }
    let reports_to_scan: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orchestrator_jobs WHERE correlation_id=$1",
    )
    .bind(scan)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reports_to_scan, 0);

    let runs = PostgresScanRunRepository::new(pool.clone());
    let run = runs.load_by_scan_id(scan).await.unwrap().unwrap();
    assert_eq!(run.status, ScanLifecycleStatus::Canceled);
    assert_eq!((run.completed_items, run.total_items), (3, 9));
    assert_eq!(run.last_error.as_deref(), Some("scan_cancelled"));
    assert!(run.terminal_at.is_some());
    let unaffected = runs.load_by_scan_id(other).await.unwrap().unwrap();
    assert_eq!(unaffected.status, ScanLifecycleStatus::Running);

    assert!(cancel(&queue, &lib, scan).await.is_none(), "already ended");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nothing_of_a_cancelled_run_comes_back(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    let other = start(&pool, &lib, ScanRunMode::Maintenance).await;
    enqueue(&queue, seed(&lib, "alone", scan)).await;
    let alone = lease(&queue, JobKind::FolderScan).await;
    enqueue(&queue, seed(&lib, "shared", scan)).await;
    let shared = lease(&queue, JobKind::FolderScan).await;
    enqueue(&queue, seed(&lib, "shared", other)).await;

    cancel(&queue, &lib, scan).await.expect("run was active");

    // A seed that was still being listed, and a worker that was still busy.
    for late in [seed(&lib, "late", scan), follow_up(&lib, "late", &alone)] {
        assert!(matches!(
            queue.enqueue(late).await,
            Err(MediaError::Cancelled(_))
        ));
    }
    // However the worker ends, its job does not return to the queue.
    assert_eq!(
        queue
            .fail_with_outcome(alone.lease_id, true, Some("late".into()))
            .await
            .unwrap(),
        FailOutcome::Missing
    );
    assert_eq!(
        queue.complete_with_outcome(alone.lease_id).await.unwrap(),
        QueueTransitionOutcome::Missing
    );
    assert!(queue.reopen_if_removed(&alone).await.unwrap());
    assert!(!queue.reopen_if_removed(&shared).await.unwrap());

    // The shared worker still has the lease it got under the cancelled run.
    assert_eq!(shared.job.correlation_id, Some(scan));
    let shared_child = enqueue(&queue, follow_up(&lib, "more", &shared)).await;
    // The library also keeps handing its last correlation to file changes.
    let changed = enqueue(
        &queue,
        folder(&lib, "changed", ScanReason::HotChange, Some(scan)),
    )
    .await;

    sqlx::query("UPDATE orchestrator_jobs SET lease_expires_at = NOW() - INTERVAL '1 minute' WHERE state='leased'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(queue.scan_expired_leases().await.unwrap(), 1);
    let left = active(&pool, &lib).await;
    assert_eq!(
        ids(&left),
        HashSet::from([shared.job.id, shared_child, changed])
    );
    assert!(left.iter().all(|(_, owners)| !owners.contains(&scan)));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_enqueue_that_races_with_cancel_leaves_no_work(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let queue =
        Arc::new(PostgresQueueService::new(pool.clone()).await.unwrap());
    let mut refused = 0;
    for round in 0..24 {
        let scan = start(&pool, &lib, ScanRunMode::Manual).await;
        enqueue(&queue, seed(&lib, &format!("root-{round}"), scan)).await;
        let parent = lease(&queue, JobKind::FolderScan).await;
        let seeds: Vec<_> = (0..20)
            .map(|index| seed(&lib, &format!("seed-{round}-{index}"), scan))
            .collect();
        let children: Vec<_> = (0..20)
            .map(|index| {
                follow_up(&lib, &format!("child-{round}-{index}"), &parent)
            })
            .collect();

        let barrier = Arc::new(Barrier::new(3));
        let mut producers = Vec::new();
        for batch in [seeds, children] {
            let (queue, barrier) = (queue.clone(), barrier.clone());
            producers.push(tokio::spawn(async move {
                barrier.wait().await;
                let mut refused = false;
                for request in batch {
                    match queue.enqueue(request).await {
                        Ok(_) => assert!(!refused, "accepted after refusal"),
                        Err(MediaError::Cancelled(_)) => refused = true,
                        Err(error) => panic!("unexpected: {error}"),
                    }
                }
                refused
            }));
        }
        barrier.wait().await;
        // Let the producers get a different distance ahead each time.
        tokio::time::sleep(Duration::from_millis(round % 6)).await;
        cancel(&queue, &lib, scan).await.expect("run was active");
        for producer in producers {
            refused += usize::from(producer.await.unwrap());
        }
        assert!(active(&pool, &lib).await.is_empty(), "round {round}");
    }
    assert!(refused > 0, "no round had an enqueue after its cancel");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_stays_for_episodes_somebody_else_waits_for(pool: PgPool) {
    let lib = library(&pool, LibraryType::Series).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    let other = start(&pool, &lib, ScanRunMode::Maintenance).await;
    let (awaited, alone) =
        (series_root(&lib, "Awaited"), series_root(&lib, "Alone"));
    let awaited_job = enqueue(&queue, resolve(&lib, &awaited, scan)).await;
    enqueue(&queue, resolve(&lib, &alone, scan)).await;
    enqueue(&queue, episode(&lib, &awaited, 1, scan)).await;
    enqueue(&queue, episode(&lib, &alone, 1, scan)).await;
    let waiting = enqueue(&queue, episode(&lib, &awaited, 2, other)).await;

    cancel(&queue, &lib, scan).await.expect("run was active");

    assert_eq!(
        ids(&active(&pool, &lib).await),
        HashSet::from([awaited_job, waiting]),
        "without its series, the other run's episode would wait forever"
    );
}

/// Whoever gives a file another title has the file first, and its folder last.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancelling_takes_files_before_their_folders(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    let folder = format!("{}/film", lib.paths[0].display());
    enqueue(&queue, enrich(&lib, &folder, scan)).await;
    sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size,fingerprint_mtime_ms) VALUES($1,uuidv7(),'movie',$2||'/film.mkv','film.mkv',1,7)")
        .bind(lib.id.to_uuid())
        .bind(&folder)
        .execute(&pool)
        .await
        .unwrap();
    let cursor = ScanCursorId::new(lib.id, &vec![folder.clone().into()]);
    sqlx::query("INSERT INTO scan_cursors(library_id,path_hash,folder_path_norm,listing_hash) VALUES($1,$2,$3,'known')")
        .bind(lib.id.to_uuid())
        .bind(cursor.path_hash as i64)
        .bind(&folder)
        .execute(&pool)
        .await
        .unwrap();

    let cancel = cancel(&queue, &lib, scan);
    lock_order::beside(&pool, "media_files", &["scan_cursors"], cancel)
        .await
        .expect("run was active");
    let forgotten: bool = sqlx::query_scalar("SELECT listing_hash='' AND fingerprint_mtime_ms IS NULL FROM scan_cursors,media_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(forgotten, "the next scan looks at both");
}

/// Never finishes a folder called "stuck" by itself.
#[derive(Default)]
struct StuckDispatcher {
    stuck: AtomicBool,
    released: Arc<AtomicBool>,
    finished: AtomicUsize,
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl JobDispatcher for StuckDispatcher {
    async fn dispatch(&self, lease: &JobLease) -> DispatchStatus {
        if lease.job.dedupe_key.ends_with("/stuck") {
            let _release = Release(self.released.clone());
            self.stuck.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        DispatchStatus::Success
    }
}

async fn eventually(what: &str, condition: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if condition().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {what}");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_worker_busy_with_a_cancelled_job_is_free_again(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let queue =
        Arc::new(PostgresQueueService::new(pool.clone()).await.unwrap());
    let mut config = OrchestratorConfig::default();
    config.queue.max_parallel_scans = 1;
    config.budget.library_scan_limit = 1;
    let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
    let events = Arc::new(InProcJobEventBus::new(256));
    let mut published = events.subscribe();
    let dispatcher = Arc::new(StuckDispatcher::default());
    let runtime = OrchestratorRuntimeBuilder::new(config)
        .with_queue(queue.clone())
        .with_events(events)
        .with_budget(budget.clone())
        .with_dispatcher(dispatcher.clone())
        .build()
        .unwrap();

    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    let mut stuck = seed(&lib, "stuck", scan);
    stuck.priority = JobPriority::P0;
    let stuck = enqueue(&queue, stuck).await;
    runtime.start().await.unwrap();
    eventually("the job starts", async || {
        dispatcher.stuck.load(Ordering::SeqCst)
    })
    .await;
    let waiting = enqueue(&queue, seed(&lib, "waiting", scan)).await;

    let removed = cancel(&queue, &lib, scan).await.expect("run was active");
    runtime.forget_removed_jobs(lib.id, scan, &removed).await;

    eventually("the job is told to stop", async || {
        dispatcher.released.load(Ordering::SeqCst)
            && budget
                .utilization(WorkloadType::LibraryScan)
                .await
                .unwrap()
                .0
                == 0
    })
    .await;
    // The only worker and its budget are free for other work.
    enqueue(&queue, folder(&lib, "next", ScanReason::HotChange, None)).await;
    runtime.refresh_scheduler().await.unwrap();
    eventually("the worker takes the next job", async || {
        dispatcher.finished.load(Ordering::SeqCst) == 1
    })
    .await;
    runtime.shutdown().await.unwrap();

    assert!(active(&pool, &lib).await.is_empty());
    let mut cancelled = HashSet::new();
    while let Ok(event) = published.try_recv() {
        if let JobEventPayload::Cancelled { job_id, .. } = event.payload {
            cancelled.insert(job_id);
        }
    }
    assert_eq!(cancelled, HashSet::from([stuck, waiting]));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_paused_library_hands_out_no_work(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let other = library(&pool, LibraryType::Movies).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let runs = PostgresScanRunRepository::new(pool.clone());
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    enqueue(&queue, seed(&lib, "busy", scan)).await;
    let busy = lease(&queue, JobKind::FolderScan).await;
    enqueue(&queue, seed(&lib, "abandoned", scan)).await;
    let abandoned = lease(&queue, JobKind::FolderScan).await;
    let waiting = enqueue(&queue, seed(&lib, "waiting", scan)).await;

    runs.update_progress(progress(scan, ScanLifecycleStatus::Paused, 1))
        .await
        .unwrap();

    // Work that had started may end. What it leads to waits, and so do a file
    // change and the job of a worker that disappeared.
    let child = enqueue(&queue, follow_up(&lib, "child", &busy)).await;
    assert_eq!(
        queue.complete_with_outcome(busy.lease_id).await.unwrap(),
        QueueTransitionOutcome::Applied
    );
    let changed =
        enqueue(&queue, folder(&lib, "changed", ScanReason::HotChange, None))
            .await;
    sqlx::query("UPDATE orchestrator_jobs SET lease_expires_at = NOW() - INTERVAL '1 minute' WHERE state='leased'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(queue.scan_expired_leases().await.unwrap(), 1);
    // Leave out the delay before the second attempt.
    sqlx::query("UPDATE orchestrator_jobs SET available_at = NOW()")
        .execute(&pool)
        .await
        .unwrap();
    let elsewhere = enqueue(
        &queue,
        folder(&other, "elsewhere", ScanReason::HotChange, None),
    )
    .await;

    // A restarted server knows only what the database says.
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let ready: Vec<_> = queue
        .ready_counts_grouped()
        .await
        .unwrap()
        .into_iter()
        .map(|count| (count.library_id, count.ready))
        .collect();
    assert_eq!(ready, vec![(other.id, 1)]);
    for priority in [JobPriority::P0, JobPriority::P1] {
        let selector = QueueSelector {
            library_id: lib.id,
            priority,
        };
        assert!(
            try_lease(&queue, JobKind::FolderScan, Some(selector))
                .await
                .is_none()
        );
    }
    assert_eq!(lease(&queue, JobKind::FolderScan).await.job.id, elsewhere);
    assert!(try_lease(&queue, JobKind::FolderScan, None).await.is_none());

    runs.update_progress(progress(scan, ScanLifecycleStatus::Running, 2))
        .await
        .unwrap();
    let mut resumed = HashSet::new();
    while let Some(next) = try_lease(&queue, JobKind::FolderScan, None).await {
        resumed.insert(next.job.id);
    }
    assert_eq!(
        resumed,
        HashSet::from([abandoned.job.id, waiting, child, changed])
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn progress_that_arrives_late_does_not_undo_a_pause(pool: PgPool) {
    let lib = library(&pool, LibraryType::Movies).await;
    let runs = PostgresScanRunRepository::new(pool.clone());
    let scan = start(&pool, &lib, ScanRunMode::Manual).await;
    runs.update_progress(progress(scan, ScanLifecycleStatus::Paused, 5))
        .await
        .unwrap();

    let job = JobId::new();
    let mut late = progress(scan, ScanLifecycleStatus::Running, 4);
    late.tracked_job_ids = vec![job];
    late.seed_completed = true;
    let run = runs.update_progress(late).await.unwrap().unwrap();

    assert_eq!(run.status, ScanLifecycleStatus::Paused);
    assert_eq!((run.completed_items, run.sequence), (5, 5));
    // These only ever grow, so they count whenever they arrive.
    assert_eq!(run.tracked_job_ids, vec![job]);
    assert!(run.seed_completed);
}
