#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Problems of files and folders, as the real queue writes and solves them.
use std::collections::HashMap;

use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::{MediaProblem, MediaProblemKind, ScanRunMode},
    database::repositories::{
        match_verdicts::{MatchVerdicts, Place},
        media_problems::{MediaProblemFilter, MediaProblems},
        reviews::Reviews,
    },
    domain::scan::{
        FolderScanOutcome,
        actors::FolderScanResult,
        orchestration::{
            NewLibraryScanRun, PlanningError, PostgresScanRunRepository,
            ScanRunRepository, build_root_scan_context,
            context::{MovieRootPath, MovieScanHierarchy, ScanNodeKind},
            job::{
                AnalyzeScanHierarchy, EnqueueRequest, FolderScanJob,
                IndexUpsertJob, JobKind, JobPayload, JobPriority,
                MediaAnalyzeJob, MediaFingerprint, MetadataEnrichJob,
                ScanReason,
            },
            lease::{DequeueRequest, JobLease},
            persistence::PostgresQueueService,
            problem::{
                FileStamp, Ignored, IgnoredFile, MediaProblemLog, ProblemCode,
                links_in,
            },
            queue::{
                FailOutcome, LeaseExpiryScanner, QueueService,
                QueueTransitionOutcome,
            },
        },
    },
    error::MediaError,
    types::{
        LibraryId, LibraryReference, LibraryType, MediaID, VideoMediaType,
    },
};
use sqlx::PgPool;
use uuid::Uuid;

struct Fixture {
    pool: PgPool,
    queue: PostgresQueueService,
    problems: MediaProblems,
    library: LibraryReference,
}

impl Fixture {
    async fn new(pool: &PgPool) -> Self {
        let id = LibraryId::new();
        let root = format!("/synthetic/problems/{id}");
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',$3)")
            .bind(id.to_uuid())
            .bind(format!("problems-{id}"))
            .bind(vec![root.clone()])
            .execute(pool)
            .await
            .unwrap();
        Self {
            pool: pool.clone(),
            queue: PostgresQueueService::new(pool.clone()).await.unwrap(),
            problems: MediaProblems::new(pool.clone()),
            library: LibraryReference {
                id,
                name: "Synthetic problems".into(),
                library_type: LibraryType::Movies,
                paths: vec![root.into()],
            },
        }
    }

    fn folder(&self) -> String {
        format!("{}/Film", self.library.paths[0].display())
    }

    fn file(&self) -> String {
        format!("{}/film.mkv", self.folder())
    }

    async fn scan(&self) -> Uuid {
        PostgresScanRunRepository::new(self.pool.clone())
            .get_or_create_active(
                NewLibraryScanRun::new(self.library.id, ScanRunMode::Manual)
                    .running(),
            )
            .await
            .unwrap()
            .run
            .scan_id
    }

    /// Queues a job of this kind about the film and leases it.
    async fn lease(&self, kind: JobKind, scan: Option<Uuid>) -> JobLease {
        let library_id = self.library.id;
        let media_id = MediaID::new(VideoMediaType::Movie);
        let hierarchy = AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
            movie_root_path: MovieRootPath::try_new(self.folder()).unwrap(),
            movie_id: None,
            extra_tag: None,
        });
        let node = ScanNodeKind::MovieFolder;
        let path_norm = self.file();
        let fingerprint = MediaFingerprint::default();
        let scan_reason = ScanReason::BulkSeed;
        let variant = VideoMediaType::Movie;
        let payload = match kind {
            JobKind::FolderScan => JobPayload::FolderScan(FolderScanJob {
                context: build_root_scan_context(
                    &self.library,
                    self.library.paths[0].to_str().unwrap(),
                    self.folder(),
                )
                .unwrap(),
                scan_reason,
                enqueue_time: Utc::now(),
                device_id: None,
            }),
            JobKind::MediaAnalyze => {
                JobPayload::MediaAnalyze(MediaAnalyzeJob {
                    library_id,
                    path_norm,
                    fingerprint,
                    discovered_at: Utc::now(),
                    media_id,
                    variant,
                    hierarchy,
                    node,
                    scan_reason,
                })
            }
            JobKind::MetadataEnrich => {
                JobPayload::MetadataEnrich(MetadataEnrichJob {
                    library_id,
                    media_id,
                    variant,
                    hierarchy,
                    node,
                    path_norm,
                    fingerprint,
                    scan_reason,
                })
            }
            JobKind::IndexUpsert => JobPayload::IndexUpsert(IndexUpsertJob {
                library_id,
                media_id,
                variant,
                hierarchy,
                node,
                path_norm,
                idempotency_key: Uuid::now_v7().to_string(),
                change: Default::default(),
            }),
            other => panic!("no synthetic job of kind {other:?}"),
        };
        let mut request = EnqueueRequest::new(JobPriority::P1, payload);
        request.correlation_id = scan;
        self.queue.enqueue(request).await.unwrap();
        self.lease_again(kind).await
    }

    async fn lease_again(&self, kind: JobKind) -> JobLease {
        // Leave out the delay between two attempts.
        sqlx::query("UPDATE orchestrator_jobs SET available_at = NOW() WHERE state = 'ready'")
            .execute(&self.pool)
            .await
            .unwrap();
        self.queue
            .dequeue(DequeueRequest {
                kind,
                worker_id: "synthetic-worker".into(),
                lease_ttl: Duration::seconds(60),
                selector: None,
            })
            .await
            .unwrap()
            .expect("the job is ready")
    }

    async fn complete(&self, lease: &JobLease) {
        let ended = self
            .queue
            .complete_with_outcome(lease.lease_id)
            .await
            .unwrap();
        assert_eq!(ended, QueueTransitionOutcome::Applied);
    }

    async fn give_up(&self, lease: &JobLease, error: &str) {
        let ended = self
            .queue
            .dead_letter_with_outcome(lease.lease_id, Some(error.into()))
            .await
            .unwrap();
        assert_eq!(ended, QueueTransitionOutcome::Applied);
    }

    async fn all(&self, unresolved: bool) -> Vec<MediaProblem> {
        let filter = MediaProblemFilter {
            libraries: vec![self.library.id],
            kind: None,
            unresolved,
        };
        self.problems
            .list(&filter, 50, None)
            .await
            .unwrap()
            .problems
    }

    /// Codes of the open problems by path.
    async fn open(&self) -> HashMap<String, Vec<String>> {
        let mut open: HashMap<String, Vec<String>> = HashMap::new();
        for problem in self.all(true).await {
            open.entry(problem.path).or_default().push(problem.code);
        }
        open.values_mut().for_each(|codes| codes.sort());
        open
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_problem_starts_with_the_last_attempt_and_ends_with_a_success(
    pool: PgPool,
) {
    let fixture = Fixture::new(&pool).await;
    let scan = fixture.scan().await;
    let mut lease = fixture.lease(JobKind::MetadataEnrich, Some(scan)).await;
    // As long as the server tries again by itself, nobody has to do anything.
    let error = "TMDB search failed: Rate limited";
    let last = loop {
        let outcome = fixture
            .queue
            .fail_with_outcome(lease.lease_id, true, Some(error.into()))
            .await
            .unwrap();
        if outcome != FailOutcome::RetryScheduled {
            break outcome;
        }
        assert!(fixture.open().await.is_empty());
        lease = fixture.lease_again(JobKind::MetadataEnrich).await;
    };
    assert!(matches!(last, FailOutcome::Terminal { .. }));
    let open = fixture.all(true).await;
    let [problem] = &open[..] else {
        panic!("one problem");
    };
    assert_eq!(problem.path, fixture.file());
    assert_eq!(problem.code, "provider_rate_limited");
    assert_eq!(problem.kind, MediaProblemKind::Metadata);
    assert_eq!(problem.last_run_id, Some(scan));
    assert_eq!((problem.occurrences, problem.resolved_at), (1, None));
    let first_seen = problem.first_seen;

    // The next attempt fails for another reason, which takes its place.
    let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
    fixture.give_up(&lease, "media_match_ambiguous").await;
    let file = fixture.file();
    assert_eq!(
        fixture.open().await,
        HashMap::from([(file.clone(), vec!["media_match_ambiguous".into()])])
    );

    let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
    fixture.complete(&lease).await;
    assert!(fixture.open().await.is_empty());
    let solved = fixture.all(false).await;
    assert_eq!(solved.len(), 2);
    assert!(solved.iter().all(|problem| problem.resolved_at.is_some()));

    // The first one comes back: the same row, open again.
    let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
    fixture.give_up(&lease, error).await;
    let open = fixture.all(true).await;
    let [problem] = &open[..] else {
        panic!("one problem");
    };
    assert_eq!(problem.code, "provider_rate_limited");
    assert_eq!((problem.occurrences, problem.first_seen), (2, first_seen));
    // A file change brought it up, and no scan.
    assert_eq!(problem.last_run_id, None);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_in_the_library_has_no_problem_but_the_ones_it_still_has(
    pool: PgPool,
) {
    let fixture = Fixture::new(&pool).await;
    let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
    fixture.give_up(&lease, "media_match_not_found").await;

    // Later the file is identified on another way, although it cannot be
    // played. That job ends well and says so.
    let analysis = fixture.lease(JobKind::MediaAnalyze, None).await;
    fixture
        .problems
        .report(
            &analysis,
            vec![(fixture.file(), ProblemCode::MediaUnreadable)],
        )
        .await
        .unwrap();
    fixture.complete(&analysis).await;
    let index = fixture.lease(JobKind::IndexUpsert, None).await;
    fixture.complete(&index).await;
    assert_eq!(
        fixture.open().await,
        HashMap::from([(fixture.file(), vec!["media_unreadable".into()])])
    );

    // Once the file can be read, its analysis no longer reports it.
    let analysis = fixture.lease(JobKind::MediaAnalyze, None).await;
    fixture.complete(&analysis).await;
    assert!(fixture.open().await.is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_scan_answers_for_what_it_leaves_out(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let (folder, file) = (fixture.folder(), fixture.file());
    let lease = fixture.lease(JobKind::FolderScan, None).await;
    fixture
        .give_up(
            &lease,
            "Failed to read directory: Permission denied (os error 13)",
        )
        .await;
    assert_eq!(
        fixture.open().await,
        HashMap::from([(
            folder.clone(),
            vec!["folder_permission_denied".into()]
        )])
    );

    let left_out = vec![(file.clone(), ProblemCode::EpisodeInMovieLibrary)];
    let lease = fixture.lease(JobKind::FolderScan, None).await;
    fixture.problems.report(&lease, left_out).await.unwrap();
    fixture.complete(&lease).await;
    let only_the_file = HashMap::from([(
        file.clone(),
        vec!["scan_episode_in_movie_library".into()],
    )]);
    assert_eq!(fixture.open().await, only_the_file);
    let in_folder = fixture
        .problems
        .open_in_folder(fixture.library.id, &folder)
        .await
        .unwrap();
    assert_eq!(in_folder.into_iter().collect::<Vec<_>>(), vec![file]);

    // An unchanged folder is not looked into, which proves nothing.
    let result = |outcome| FolderScanResult {
        outcome,
        excluded_paths: Vec::new(),
    };
    let lease = fixture.lease(JobKind::FolderScan, None).await;
    let unchanged = result(FolderScanOutcome::UnchangedCursor);
    fixture
        .queue
        .record_folder_result(&lease, &unchanged)
        .await
        .unwrap();
    fixture.complete(&lease).await;
    assert_eq!(fixture.open().await, only_the_file);

    let lease = fixture.lease(JobKind::FolderScan, None).await;
    let changed = result(FolderScanOutcome::Changed);
    fixture
        .queue
        .record_folder_result(&lease, &changed)
        .await
        .unwrap();
    fixture.complete(&lease).await;
    assert!(fixture.open().await.is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn problems_of_removed_folders_and_lost_workers(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    // A worker that disappears again and again is a problem in the end.
    fixture.lease(JobKind::MetadataEnrich, None).await;
    while fixture.open().await.is_empty() {
        sqlx::query("UPDATE orchestrator_jobs SET lease_expires_at = NOW() - INTERVAL '1 minute' WHERE state = 'leased'")
            .execute(&pool)
            .await
            .unwrap();
        if fixture.queue.scan_expired_leases().await.unwrap() > 0 {
            fixture.lease_again(JobKind::MetadataEnrich).await;
        }
    }
    assert_eq!(
        fixture.open().await,
        HashMap::from([(fixture.file(), vec!["interrupted".into()])])
    );

    let beside = format!("{} 2", fixture.folder());
    fixture
        .problems
        .forget_paths(fixture.library.id, vec![beside])
        .await
        .unwrap();
    assert_eq!(fixture.open().await.len(), 1, "that is another folder");
    fixture
        .problems
        .forget_paths(fixture.library.id, vec![fixture.folder()])
        .await
        .unwrap();
    assert!(fixture.open().await.is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_can_have_another_problem_than_before(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let path = fixture.library.paths[0].display().to_string();
    let codes = [ProblemCode::FolderUnreadable, ProblemCode::FolderWithLinks];
    for code in codes.map(Some).into_iter().chain([None]) {
        let errors = code.map(|code| PlanningError {
            path: path.clone(),
            code,
            message: String::new(),
        });
        fixture
            .problems
            .report_planning(fixture.library.id, None, errors.as_slice())
            .await
            .unwrap();
        let open = fixture.open().await.into_values().flatten();
        let open: Vec<_> = open.collect();
        assert_eq!(open, Vec::from_iter(code.map(ProblemCode::as_str)));
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_can_be_entered_with_a_slash_at_its_end(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let reviews = Reviews::new(pool.clone());
    for entered in ["/mnt/films", "/mnt/films/"] {
        sqlx::query("UPDATE libraries SET name = 'Films', paths = ARRAY[$1]")
            .bind(entered)
            .execute(&pool)
            .await
            .unwrap();
        for (path, expected) in [
            ("/mnt/films", "Films"),
            ("/mnt/films/Old Films/Rocky", "Films / Old Films"),
        ] {
            for path in [path.to_owned(), links_in(path)] {
                let place = Place {
                    id: Uuid::nil(),
                    library_id: fixture.library.id,
                    path,
                    subject: None,
                };
                let around = reviews.whereabouts(&place).await.unwrap();
                assert_eq!(around.join(" / "), expected, "{place:?}");
            }
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn problems_are_filtered_and_paged(pool: PgPool) {
    let (one, two) = (Fixture::new(&pool).await, Fixture::new(&pool).await);
    let lease = one.lease(JobKind::FolderScan, None).await;
    let found = (0..5)
        .map(|index| {
            let code = if index == 4 {
                ProblemCode::FileUnreadable
            } else {
                ProblemCode::EpisodeAddressMissing
            };
            (format!("{}/{index}.mkv", one.folder()), code)
        })
        .collect();
    one.problems.report(&lease, found).await.unwrap();
    let lease = two.lease(JobKind::MetadataEnrich, None).await;
    two.give_up(&lease, "media_match_not_found").await;
    let lease = two.lease(JobKind::MetadataEnrich, None).await;
    two.complete(&lease).await;

    let list = async |filter: &MediaProblemFilter| {
        let mut paths = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = one
                .problems
                .list(filter, 2, cursor.as_deref())
                .await
                .unwrap();
            assert!(!page.problems.is_empty() && page.problems.len() <= 2);
            paths.extend(page.problems.into_iter().map(|found| found.path));
            cursor = page.next_cursor;
            if cursor.is_none() {
                return paths;
            }
        }
    };
    let everything = MediaProblemFilter {
        libraries: vec![one.library.id, two.library.id],
        kind: None,
        unresolved: false,
    };
    let mut listed = list(&everything).await;
    assert_eq!(listed[0], two.file(), "the one seen last comes first");
    listed.sort();
    listed.dedup();
    assert_eq!(listed.len(), 6, "no page repeats or leaves out a problem");
    let open = MediaProblemFilter {
        unresolved: true,
        ..everything.clone()
    };
    assert_eq!(list(&open).await.len(), 5);
    let unreadable = MediaProblemFilter {
        kind: Some(MediaProblemKind::Unreadable),
        ..everything.clone()
    };
    assert_eq!(
        list(&unreadable).await,
        vec![format!("{}/4.mkv", one.folder())]
    );
    let other_library = MediaProblemFilter {
        libraries: vec![two.library.id],
        ..everything.clone()
    };
    assert_eq!(list(&other_library).await, vec![two.file()]);
    assert!(matches!(
        one.problems.list(&everything, 2, Some("somewhere")).await,
        Err(MediaError::InvalidMedia(_))
    ));
}

/// The files and folders that wait for somebody, and why.
async fn waiting(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT path,section FROM review_open ORDER BY path")
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn ann(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users(id,username,display_name) VALUES(uuidv7(),'ann','Ann') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A file that nothing fitted, as it was when somebody ignored it.
fn untitled(file: &str, stamp: Option<FileStamp>) -> Ignored {
    let has_title = false;
    Ignored::from([(file.into(), IgnoredFile { stamp, has_title })])
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_is_ignored_on_every_disk_of_its_library(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let verdicts = MatchVerdicts::new(pool.clone());
    let who = ann(&pool).await;
    let (library, file) = (fixture.library.id, fixture.file());
    let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
    fixture.give_up(&lease, "media_match_not_found").await;
    let copy = "/more/Film/film.mkv".to_owned();
    sqlx::query("UPDATE libraries SET paths=array_append(paths,'/more')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO media_problems(library_id,path,code,kind,message,source,finding) SELECT library_id,$1,code,kind,message,source,finding FROM media_problems")
        .bind(&copy)
        .execute(&pool)
        .await
        .unwrap();
    let both =
        [&copy, &file].map(|path| (path.clone(), "unmatched".to_owned()));
    assert_eq!(waiting(&pool).await, both);

    let stamp = Some(FileStamp {
        size: 5,
        modified: 7,
    });
    verdicts.ignore(library, &file, stamp, who).await.unwrap();
    assert!(waiting(&pool).await.is_empty());
    assert!(fixture.open().await.is_empty());
    // The copy never looked like this one.
    for (folder, file, stamp) in [
        (fixture.folder(), &file, stamp),
        ("/more/Film".to_owned(), &copy, None),
    ] {
        let problems = &fixture.problems;
        let ignored = problems.ignored_in_folder(library, &folder).await;
        assert_eq!(ignored.unwrap(), untitled(file, stamp));
    }

    let there = Place {
        id: Uuid::nil(),
        library_id: library,
        path: copy,
        subject: None,
    };
    let said = verdicts.about(&there).await.unwrap().unwrap();
    verdicts.forget(&said, &[]).await.unwrap();
    assert_eq!(waiting(&pool).await, both);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nobody_hears_of_an_ignored_file_until_it_changes(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let verdicts = MatchVerdicts::new(pool.clone());
    let who = ann(&pool).await;
    let (library, file) = (fixture.library.id, fixture.file());
    let fail = async || {
        let lease = fixture.lease(JobKind::MetadataEnrich, None).await;
        fixture.give_up(&lease, "media_match_not_found").await;
    };
    let ignored = async || {
        let folder = fixture.folder();
        let problems = &fixture.problems;
        problems.ignored_in_folder(library, &folder).await.unwrap()
    };
    fail().await;
    let unmatched = [(file.clone(), "unmatched".to_owned())];
    assert_eq!(waiting(&pool).await, unmatched);

    let stamp = FileStamp {
        size: 5,
        modified: 7,
    };
    verdicts
        .ignore(library, &file, Some(stamp), who)
        .await
        .unwrap();
    assert!(fixture.open().await.is_empty());
    assert!(waiting(&pool).await.is_empty());
    assert_eq!(ignored().await, untitled(&file, Some(stamp)));
    fail().await;
    assert!(fixture.open().await.is_empty());

    // It is another file now.
    let changed = vec![file.clone()];
    fixture
        .problems
        .notice_again(library, changed)
        .await
        .unwrap();
    assert!(ignored().await.is_empty());
    fail().await;
    assert_eq!(waiting(&pool).await, unmatched);

    // Somebody takes it back.
    verdicts.ignore(library, &file, None, who).await.unwrap();
    assert_eq!(ignored().await, untitled(&file, None));
    let id: Uuid = sqlx::query_scalar("SELECT id FROM match_verdicts")
        .fetch_one(&pool)
        .await
        .unwrap();
    let said = verdicts.get(id).await.unwrap().unwrap();
    verdicts.forget(&said, &[]).await.unwrap();
    assert_eq!(waiting(&pool).await, unmatched);
    assert_eq!(fixture.open().await.len(), 1);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn refused_work_is_queued_again_but_never_twice(pool: PgPool) {
    let fixture = Fixture::new(&pool).await;
    let again = async || {
        let code = ProblemCode::ProviderKeyRefused;
        fixture.problems.try_again(code).await.unwrap()
    };
    let states = async || -> Vec<String> {
        sqlx::query_scalar("SELECT state FROM orchestrator_jobs ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let refused = "TMDB search failed: Invalid API key";
    let scan = fixture.scan().await;
    let lease = fixture.lease(JobKind::MetadataEnrich, Some(scan)).await;
    fixture.give_up(&lease, refused).await;
    let odd = fixture.lease(JobKind::IndexUpsert, None).await;
    fixture.give_up(&odd, "row 7 is odd").await;
    assert_eq!(again().await, 1);
    assert_eq!(states().await, ["dead_letter", "ready"]);
    assert_eq!(again().await, 0, "it waits already");

    let lease = fixture.lease_again(JobKind::MetadataEnrich).await;
    fixture.give_up(&lease, refused).await;
    // Another scan has queued the same file meanwhile.
    let newer = fixture.lease(JobKind::MetadataEnrich, None).await;
    assert_eq!(states().await, ["dead_letter", "dead_letter", "leased"]);
    assert_eq!(again().await, 1);
    assert_eq!(states().await, ["dead_letter", "leased"]);

    // Without any work left, the next scan has to look at the file again.
    fixture.give_up(&newer, refused).await;
    sqlx::query("DELETE FROM orchestrator_jobs")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size,fingerprint_mtime_ms) VALUES($1,uuidv7(),'movie',$2,$2,1,7)")
        .bind(fixture.library.id.to_uuid())
        .bind(fixture.file())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(again().await, 1);
    let seen: Option<i64> =
        sqlx::query_scalar("SELECT fingerprint_mtime_ms FROM media_files")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seen, None);
}
