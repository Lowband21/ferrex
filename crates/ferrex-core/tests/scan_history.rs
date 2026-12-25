#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! The history of scans in the database: what an ended run keeps, how the list
//! is paged, and which scheduled sweeps belong in it.
use chrono::{DateTime, Duration, SubsecRound, Utc};
use ferrex_core::{
    api::types::{ScanLifecycleStatus, ScanRunMode},
    domain::scan::orchestration::{
        LibraryScanRunProgressUpdate, NewLibraryScanRun,
        PostgresScanRunRepository, ScanRunCounts, ScanRunOutcome,
        ScanRunRepository, ScanSweepLog, job::JobId,
    },
    error::MediaError,
    types::{LibraryId, ScanPathReasonCategory, ScanPathReasonDetail},
};
use sqlx::PgPool;
use uuid::Uuid;

async fn library(pool: &PgPool) -> LibraryId {
    let id = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/synthetic/history'])")
        .bind(id.to_uuid())
        .bind(format!("history-{id}"))
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn start(runs: &PostgresScanRunRepository, lib: LibraryId) -> Uuid {
    runs.get_or_create_active(
        NewLibraryScanRun::new(lib, ScanRunMode::Manual).running(),
    )
    .await
    .unwrap()
    .run
    .scan_id
}

async fn end(
    runs: &PostgresScanRunRepository,
    lib: LibraryId,
    status: ScanLifecycleStatus,
    at: DateTime<Utc>,
) -> Uuid {
    let scan = start(runs, lib).await;
    runs.mark_terminal(ScanRunOutcome::new(scan, status, at))
        .await
        .unwrap()
        .expect("the run was active");
    scan
}

fn detail(
    category: ScanPathReasonCategory,
    code: &str,
    path: String,
) -> ScanPathReasonDetail {
    ScanPathReasonDetail {
        category,
        reason_code: code.into(),
        message: Some("Synthetic".into()),
        path: Some(path),
        path_key: None,
        retryable: false,
        action_hint: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ended_runs_are_paged_from_the_latest_to_the_first(pool: PgPool) {
    let runs = PostgresScanRunRepository::new(pool.clone());
    let (one, two) = (library(&pool).await, library(&pool).await);
    let hours_ago = |hours| Utc::now() - Duration::hours(hours);
    let same_moment = hours_ago(2);
    let first =
        end(&runs, one, ScanLifecycleStatus::Completed, hours_ago(3)).await;
    let mut together = [
        end(&runs, one, ScanLifecycleStatus::Failed, same_moment).await,
        end(&runs, two, ScanLifecycleStatus::Completed, same_moment).await,
    ];
    together.sort_by(|left, right| right.cmp(left));
    let latest =
        end(&runs, one, ScanLifecycleStatus::Canceled, hours_ago(1)).await;
    start(&runs, one).await;

    let mut listed = Vec::new();
    let mut cursor = None;
    loop {
        let page = runs.list_finished(2, cursor.as_deref()).await.unwrap();
        listed
            .push(page.runs.iter().map(|run| run.scan_id).collect::<Vec<_>>());
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    // The run that is still going belongs to the live view.
    assert_eq!(
        listed,
        vec![vec![latest, together[0]], vec![together[1], first]]
    );
    assert!(matches!(
        runs.list_finished(2, Some("somewhere")).await,
        Err(MediaError::InvalidMedia(_))
    ));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ended_run_keeps_what_it_came_to(pool: PgPool) {
    let runs = PostgresScanRunRepository::new(pool.clone());
    let lib = library(&pool).await;
    let scan = start(&runs, lib).await;
    runs.update_progress(LibraryScanRunProgressUpdate {
        scan_id: scan,
        status: None,
        completed_items: 1,
        total_items: 2,
        retrying_items: 1,
        dead_lettered_items: 0,
        current_path: None,
        tracked_job_ids: vec![JobId::new()],
        seed_completed: true,
        sequence: 4,
    })
    .await
    .unwrap();
    let counts = ScanRunCounts {
        total: 159,
        validated: 5,
        known_unchanged: 3,
        skipped: 150,
        retrying: 0,
        failed: 1,
    };
    let mut reason_details: Vec<_> = (0..150)
        .map(|index| {
            detail(
                ScanPathReasonCategory::Skipped,
                "scan_sample",
                format!("/synthetic/history/{index:03}.mkv"),
            )
        })
        .collect();
    reason_details.push(detail(
        ScanPathReasonCategory::NeedsAttention,
        "media_match_not_found",
        "/synthetic/history/unknown.mkv".into(),
    ));
    let terminal_at = Utc::now().trunc_subsecs(6);
    runs.mark_terminal(ScanRunOutcome {
        last_error: Some("synthetic".into()),
        counts,
        sequence: 9,
        reason_details,
        ..ScanRunOutcome::new(scan, ScanLifecycleStatus::Failed, terminal_at)
    })
    .await
    .unwrap()
    .unwrap();

    let run = PostgresScanRunRepository::new(pool.clone())
        .load_finished(scan)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.status, ScanLifecycleStatus::Failed);
    assert_eq!(run.terminal_at, terminal_at);
    assert_eq!(run.last_error.as_deref(), Some("synthetic"));
    assert_eq!((run.completed_items, run.total_items), (158, 159));
    assert_eq!(
        (
            run.validated_items,
            run.known_unchanged_items,
            run.skipped_items
        ),
        (Some(5), Some(3), Some(150))
    );
    assert_eq!((run.failed_items, run.sequence), (1, 9));
    // One problem must not drown in files that were left out on purpose.
    assert_eq!(run.reason_details[0].reason_code, "media_match_not_found");
    assert_eq!(run.reason_details.len(), 100);
    let keeps_jobs: bool = sqlx::query_scalar(
        "SELECT metadata ? 'tracked_job_ids' FROM library_scan_runs WHERE scan_id=$1",
    )
    .bind(scan)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !keeps_jobs,
        "the job list of a large scan is of no use here"
    );

    // A run from before these numbers were kept says so instead of zero.
    sqlx::query("UPDATE library_scan_runs SET validated_items=NULL, known_unchanged_items=NULL, skipped_items=NULL WHERE scan_id=$1")
        .bind(scan)
        .execute(&pool)
        .await
        .unwrap();
    let run = runs.load_finished(scan).await.unwrap().unwrap();
    assert_eq!((run.completed_items, run.validated_items), (158, None));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_sweep_that_keeps_failing_the_same_way_is_one_entry(pool: PgPool) {
    let runs = PostgresScanRunRepository::new(pool.clone());
    let sweeps = ScanSweepLog::new(pool.clone());
    let lib = library(&pool).await;
    let unreadable = [detail(
        ScanPathReasonCategory::NeedsAttention,
        "folder_unreadable",
        "/synthetic/history".into(),
    )];
    let begin = async || {
        let sweep = Uuid::now_v7();
        let code = Some("folder_unreadable");
        assert!(sweeps.begin(sweep, lib, code, &unreadable).await.unwrap());
        sweep
    };
    let finish = async |sweep, validated| {
        let mut outcome =
            ScanRunOutcome::new(sweep, ScanLifecycleStatus::Failed, Utc::now());
        outcome.last_error = Some("folder_unreadable".into());
        outcome.counts.validated = validated;
        outcome.reason_details = unreadable.to_vec();
        sweeps.finish(outcome).await.unwrap();
    };
    let history = async || {
        let page = runs.list_finished(10, None).await.unwrap();
        page.runs
            .into_iter()
            .map(|run| (run.scan_id, run.mode, run.repeats))
            .collect::<Vec<_>>()
    };
    let (sweep, manual) = (ScanRunMode::Maintenance, ScanRunMode::Manual);

    let first = begin().await;
    assert!(
        !sweeps.begin(Uuid::now_v7(), lib, None, &[]).await.unwrap(),
        "one sweep at a time"
    );
    // Nobody restores, pauses or cancels a sweep, so it is not a live run.
    assert!(runs.list_active().await.unwrap().is_empty());
    assert!(runs.list_active_for_library(lib).await.unwrap().is_empty());
    let active = sweeps.active().await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!((active[0].sweep_id, active[0].working), (first, false));
    assert_eq!(active[0].reason_details, unreadable);
    let began = active[0].started_at;
    finish(first, 0).await;
    let second = begin().await;
    finish(second, 0).await;
    assert_eq!(history().await, vec![(second, sweep, 2)]);
    let entry = runs.load_finished(second).await.unwrap().unwrap();
    assert_eq!(entry.started_at, began);

    // A scan in between, and a sweep that found something, stand for themselves.
    let scan =
        end(&runs, lib, ScanLifecycleStatus::Completed, Utc::now()).await;
    let third = begin().await;
    finish(third, 1).await;
    let fourth = begin().await;
    finish(fourth, 1).await;
    // A sweep that found nothing leaves no entry.
    let nothing = begin().await;
    sweeps.discard(nothing).await.unwrap();
    assert!(sweeps.active().await.unwrap().is_empty());
    assert_eq!(
        history().await,
        vec![
            (fourth, sweep, 1),
            (third, sweep, 1),
            (scan, manual, 1),
            (second, sweep, 2)
        ]
    );
}
