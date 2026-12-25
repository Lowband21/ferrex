#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Real transactional admission/lookup; no scanner, provider or media access.
use ferrex_core::{
    api::types::{ScanLifecycleStatus, ScanRunMode, ScanStartDisposition},
    domain::scan::orchestration::{
        NewLibraryScanRun, NewScanStartCommand, PostgresScanRunRepository,
        ScanRunOutcome, ScanRunRepository,
    },
    error::MediaError,
    types::LibraryId,
};
use sqlx::PgPool;
use std::{collections::HashSet, sync::Arc};
use tokio::sync::Barrier;
use uuid::Uuid;

async fn caller(pool: &PgPool) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(id)
        .bind(format!("scan-command-{id}"))
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn library(pool: &PgPool) -> LibraryId {
    let id = LibraryId(Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/synthetic/scan-command'])")
        .bind(id.to_uuid()).bind(format!("scan-command-{id}")).execute(pool).await.unwrap();
    id
}

fn command(
    caller_id: Uuid,
    library_id: LibraryId,
    command_id: Uuid,
) -> NewScanStartCommand {
    NewScanStartCommand {
        caller_id,
        library_id,
        command_id,
        mode: ScanRunMode::Manual,
    }
}

async fn run_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM library_scan_runs")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lost_ack_of_reused_start_reconciles_original_admission_after_terminal_and_restart(
    pool: PgPool,
) {
    let actor = caller(&pool).await;
    let lib = library(&pool).await;
    let repo = PostgresScanRunRepository::new(pool.clone());
    // A run admitted through another path already owns this single-flight slot.
    let original = repo
        .get_or_create_active(
            NewLibraryScanRun::new(lib, ScanRunMode::Manual).running(),
        )
        .await
        .unwrap()
        .run;
    let intent = command(actor, lib, Uuid::now_v7());
    let admitted = repo.admit_start_command(intent.clone()).await.unwrap();
    let ack = admitted.record.admission();
    assert_eq!(ack.scan_id, original.scan_id);
    assert_eq!(ack.disposition, ScanStartDisposition::Reused);
    assert_ne!(intent.command_id, ack.scan_id);
    drop(admitted); // No client acknowledgement is retained.
    repo.mark_terminal(ScanRunOutcome::new(
        original.scan_id,
        ScanLifecycleStatus::Completed,
        chrono::Utc::now(),
    ))
    .await
    .unwrap()
    .unwrap();
    let restarted = PostgresScanRunRepository::new(pool.clone());
    let lookup = restarted
        .load_start_command(actor, lib, intent.command_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lookup.admission(), ack);
    assert_eq!(lookup.run.status, ScanLifecycleStatus::Completed);
    let replay = restarted.admit_start_command(intent).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.record.admission(), ack);
    assert_eq!(replay.record.run.status, ScanLifecycleStatus::Completed);
    assert_eq!(run_count(&pool).await, 1);
    assert!(
        restarted
            .list_active_for_library(lib)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        restarted
            .load_start_command(actor, lib, original.correlation_id)
            .await
            .unwrap()
            .is_none(),
        "Historical run correlation is not fabricated into a caller command receipt"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_same_command_has_one_admission_and_payload_conflicts_have_no_side_effects(
    pool: PgPool,
) {
    let actor = caller(&pool).await;
    let lib = library(&pool).await;
    let other = library(&pool).await;
    let repo = Arc::new(PostgresScanRunRepository::new(pool.clone()));
    let intent = command(actor, lib, Uuid::now_v7());
    let barrier = Arc::new(Barrier::new(8));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (repo, barrier, intent) =
            (repo.clone(), barrier.clone(), intent.clone());
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            repo.admit_start_command(intent).await.unwrap()
        }));
    }
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(task.await.unwrap());
    }
    assert_eq!(outcomes.iter().filter(|r| !r.replayed).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .map(|r| r.record.run.scan_id)
            .collect::<HashSet<_>>()
            .len(),
        1
    );
    let ack = outcomes[0].record.admission();
    assert_eq!(ack.disposition, ScanStartDisposition::Created);
    assert!(outcomes.iter().all(|r| r.record.admission() == ack));
    let mut changed = intent.clone();
    changed.library_id = other;
    assert!(matches!(
        repo.admit_start_command(changed).await,
        Err(MediaError::Conflict(_))
    ));
    let mut changed = intent.clone();
    changed.mode = ScanRunMode::Resume;
    assert!(matches!(
        repo.admit_start_command(changed).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(run_count(&pool).await, 1);
    assert!(
        repo.list_active_for_library(other)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.load_start_command(actor, other, intent.command_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(sqlx::query("UPDATE scan_start_command_receipts SET disposition='reused' WHERE caller_id=$1 AND command_id=$2")
        .bind(actor).bind(intent.command_id).execute(&pool).await.is_err(), "Admission is immutable");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_conflicting_payload_admits_only_the_winner_transaction(
    pool: PgPool,
) {
    let actor = caller(&pool).await;
    let libs = [library(&pool).await, library(&pool).await];
    let id = Uuid::now_v7();
    let barrier = Arc::new(Barrier::new(2));
    let mut tasks = Vec::new();
    for lib in libs {
        let repo = PostgresScanRunRepository::new(pool.clone());
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            repo.admit_start_command(command(actor, lib, id)).await
        }));
    }
    let mut admitted = 0;
    let mut refused = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => admitted += 1,
            Err(MediaError::Conflict(_)) => refused += 1,
            other => panic!("Unexpected result {other:?}"),
        }
    }
    assert_eq!((admitted, refused), (1, 1));
    assert_eq!(
        run_count(&pool).await,
        1,
        "Losing identity must not leave an orphan run"
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM scan_start_command_receipts")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    // A storage failure after choosing a fresh run must roll the whole
    // admission back; no caller-less run can be left behind.
    let unused_library = library(&pool).await;
    let repo = PostgresScanRunRepository::new(pool.clone());
    assert!(
        repo.admit_start_command(command(
            Uuid::now_v7(),
            unused_library,
            Uuid::now_v7()
        ))
        .await
        .is_err()
    );
    assert_eq!(run_count(&pool).await, 1);
    assert!(
        repo.list_active_for_library(unused_library)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn same_uuid_for_different_callers_is_private_and_has_distinct_global_progress_identity(
    pool: PgPool,
) {
    let actors = [caller(&pool).await, caller(&pool).await];
    let libs = [library(&pool).await, library(&pool).await];
    let id = Uuid::now_v7();
    let repo = Arc::new(PostgresScanRunRepository::new(pool.clone()));
    let (a, b) = tokio::join!(
        repo.admit_start_command(command(actors[0], libs[0], id)),
        repo.admit_start_command(command(actors[1], libs[1], id))
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(!a.replayed && !b.replayed);
    assert_ne!(a.record.run.scan_id, b.record.run.scan_id);
    assert_ne!(
        a.record.run.correlation_id, b.record.run.correlation_id,
        "Global correlation aggregator must never mix caller-local UUIDs"
    );
    assert_eq!(a.record.run.scan_id, a.record.run.correlation_id);
    assert_eq!(b.record.run.scan_id, b.record.run.correlation_id);
    assert_ne!(a.record.run.correlation_id, id);
    assert_ne!(b.record.run.correlation_id, id);
    assert!(
        repo.load_start_command(actors[0], libs[1], id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.load_start_command(actors[1], libs[0], id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(run_count(&pool).await, 2);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn active_reads_are_library_scoped_and_disabled_libraries_still_reconcile(
    pool: PgPool,
) {
    let actor = caller(&pool).await;
    let (a, b) = (library(&pool).await, library(&pool).await);
    let repo = PostgresScanRunRepository::new(pool.clone());
    let first = command(actor, a, Uuid::now_v7());
    let admitted = repo.admit_start_command(first.clone()).await.unwrap();
    let mut second = command(actor, a, Uuid::now_v7());
    second.mode = ScanRunMode::Resume;
    repo.admit_start_command(second).await.unwrap();
    repo.admit_start_command(command(actor, b, Uuid::now_v7()))
        .await
        .unwrap();
    let rows = repo.list_active_for_library(a).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.library_id == a && r.is_active()));
    repo.mark_terminal(ScanRunOutcome {
        last_error: Some("controlled seed failure".into()),
        ..ScanRunOutcome::new(
            admitted.record.run.scan_id,
            ScanLifecycleStatus::Failed,
            chrono::Utc::now(),
        )
    })
    .await
    .unwrap()
    .unwrap();
    sqlx::query("UPDATE libraries SET enabled=false WHERE id=$1")
        .bind(a.to_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(repo.list_active_for_library(a).await.unwrap().len(), 1);
    let replay = repo.admit_start_command(first).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.record.run.status, ScanLifecycleStatus::Failed);
    assert!(matches!(
        repo.admit_start_command(command(actor, a, Uuid::now_v7()))
            .await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(run_count(&pool).await, 3);
}
