//! Cancelling a scan run in the durable queue.
//!
//! A job can have several owners in `orchestrator_job_enrollments`: scan runs,
//! scheduled sweeps, and the job itself when a file change asked for it.
//! Cancelling a run takes away only the jobs that nobody else needs. The rest
//! stay, and stop reporting to the cancelled run.
//!
//! # Locking
//!
//! 1. The job lineage lock of the library. Every enqueue holds it until its
//!    commit. An enqueue has therefore either finished, and its jobs are found
//!    below, or it starts later and finds the run cancelled.
//! 2. The run row.
//! 3. The queue rows of the run, episode matches last and by ID within each
//!    group. A failing series resolution locks its own row before the episode
//!    matches it releases, and every release locks those by ID, so nothing can
//!    wait for this transaction while this transaction waits for it.
//!
//! Workers lease with `SKIP LOCKED` and finish one row at a time, so they hold
//! no other queue row while they wait for one of these.

use std::collections::HashSet;
use std::path::Path;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    context::SeriesRootPath,
    job::{DependencyKey, JobId, JobKind, JobPriority},
    lease::JobLease,
    persistence::{PostgresQueueService, lock_job_lineage},
    scan_cursor::ScanCursorId,
    scan_run::LibraryScanRunProgressUpdate,
};
use crate::{
    database::repositories::transaction_retry::{
        TransactionIsolation, retry_transaction,
    },
    error::Result,
    types::LibraryId,
};

/// A run to cancel, with what it had counted so far.
#[derive(Clone, Debug)]
pub struct RunCancellation {
    pub library_id: LibraryId,
    pub progress: LibraryScanRunProgressUpdate,
    pub cancelled_at: DateTime<Utc>,
    pub reason: String,
}

/// A job that left the queue because its last run was cancelled.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemovedJob {
    pub job_id: JobId,
    pub kind: JobKind,
    pub priority: JobPriority,
    pub dedupe_key: String,
    /// A worker held the job. It has to be told to stop.
    pub was_leased: bool,
}

impl PostgresQueueService {
    /// Cancel a run and empty its queue in one transaction. `None` means that
    /// the run had already ended.
    pub async fn cancel_run(
        &self,
        cancellation: RunCancellation,
    ) -> Result<Option<Vec<RemovedJob>>> {
        retry_transaction(
            self.pool(),
            TransactionIsolation::ReadCommitted,
            "scan_cancel_retry",
            |tx| {
                let cancellation = cancellation.clone();
                Box::pin(async move { cancel(tx, &cancellation).await })
            },
        )
        .await
    }
}

async fn cancel(
    connection: &mut PgConnection,
    cancellation: &RunCancellation,
) -> Result<Option<Vec<RemovedJob>>> {
    let library_id = cancellation.library_id.to_uuid();
    let progress = &cancellation.progress;

    // Seeding a very large library can keep the lineage lock for longer than
    // the usual limit for one statement.
    sqlx::query!("SET LOCAL statement_timeout = '30s'")
        .execute(&mut *connection)
        .await?;
    lock_job_lineage(connection, library_id).await?;

    let Some(correlation_id) = sqlx::query_scalar!(
        r#"
        UPDATE library_scan_runs
        SET status = 'canceled',
            terminal_at = $3,
            last_error = $4,
            completed_items = $5,
            total_items = $6,
            retrying_items = $7,
            dead_lettered_items = $8,
            current_path = $9,
            sequence = GREATEST(sequence, $10),
            updated_at = NOW()
        WHERE scan_id = $1
          AND library_id = $2
          AND status::text IN ('pending','running','paused')
        RETURNING correlation_id
        "#,
        progress.scan_id,
        library_id,
        cancellation.cancelled_at,
        cancellation.reason,
        count(progress.completed_items),
        count(progress.total_items),
        count(progress.retrying_items),
        count(progress.dead_lettered_items),
        progress.current_path,
        count(progress.sequence),
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };

    // An owner without a run row is background work: a scheduled sweep or a
    // file change. Only a run that has ended no longer needs its jobs.
    let owned = sqlx::query!(
        r#"
        SELECT job.id, job.kind, job.priority, job.state, job.dedupe_key,
               EXISTS (
                   SELECT 1
                   FROM orchestrator_job_enrollments other
                   LEFT JOIN library_scan_runs run
                     ON run.correlation_id = other.correlation_id
                   WHERE other.job_id = job.id
                     AND other.correlation_id <> $1
                     AND (run.scan_id IS NULL
                          OR run.status::text IN ('pending','running','paused'))
               ) AS "needed!"
        FROM orchestrator_job_enrollments mine
        JOIN orchestrator_jobs job ON job.id = mine.job_id
        WHERE mine.correlation_id = $1
          AND job.state IN ('ready','deferred','leased')
        ORDER BY (job.kind = $2), job.id
        FOR UPDATE OF job
        "#,
        correlation_id,
        JobKind::EpisodeMatch as i16,
    )
    .fetch_all(&mut *connection)
    .await?;

    let unneeded: Vec<Uuid> = owned
        .iter()
        .filter(|job| !job.needed)
        .map(|job| job.id)
        .collect();
    // Episodes that somebody else still needs can only run after their series
    // was resolved, so that resolution stays with them.
    let awaited = awaited_series(
        connection,
        library_id,
        owned
            .iter()
            .filter(|job| !job.needed)
            .filter(|job| job.kind == JobKind::SeriesResolve as i16)
            .filter_map(|job| series_dependency(&job.dedupe_key))
            .collect(),
        &unneeded,
    )
    .await?;

    let mut removed = Vec::with_capacity(unneeded.len());
    let mut kept = Vec::new();
    for job in owned {
        let kind = JobKind::from_i16(job.kind)?;
        let is_awaited = kind == JobKind::SeriesResolve
            && series_dependency(&job.dedupe_key)
                .is_some_and(|key| awaited.contains(&key));
        if job.needed || is_awaited {
            kept.push(job.id);
            continue;
        }
        removed.push(RemovedJob {
            job_id: JobId(job.id),
            kind,
            priority: PostgresQueueService::parse_priority(job.priority)?,
            was_leased: job.state == "leased",
            dedupe_key: job.dedupe_key,
        });
    }

    release_kept(connection, correlation_id, &kept).await?;
    let removed_ids: Vec<Uuid> =
        removed.iter().map(|job| job.job_id.0).collect();
    sqlx::query!(
        "DELETE FROM orchestrator_jobs WHERE id = ANY($1)",
        &removed_ids,
    )
    .execute(&mut *connection)
    .await?;

    let subjects: Vec<(JobKind, &str)> = removed
        .iter()
        .map(|job| (job.kind, job.dedupe_key.as_str()))
        .collect();
    reopen_unfinished(connection, cancellation.library_id, &subjects).await?;
    mark_transcripts_cancelled(connection, library_id, &subjects).await?;

    Ok(Some(removed))
}

/// Which of these series are still waited for by a job outside `unneeded`.
async fn awaited_series(
    connection: &mut PgConnection,
    library_id: Uuid,
    series: Vec<String>,
    unneeded: &[Uuid],
) -> Result<HashSet<String>> {
    if series.is_empty() {
        return Ok(HashSet::new());
    }
    let awaited = sqlx::query_scalar!(
        r#"
        SELECT DISTINCT dependency_key AS "dependency_key!"
        FROM orchestrator_jobs
        WHERE library_id = $1
          AND state = 'deferred'
          AND dependency_key = ANY($2)
          AND id <> ALL($3)
        "#,
        library_id,
        &series,
        unneeded,
    )
    .fetch_all(connection)
    .await?;
    Ok(awaited.into_iter().collect())
}

fn series_dependency(dedupe_key: &str) -> Option<String> {
    let root = JobKind::SeriesResolve.stored_path(dedupe_key)?;
    let root = SeriesRootPath::try_new(root).ok()?;
    Some(DependencyKey::series_root(&root).as_str().to_owned())
}

/// Jobs that stay behind no longer belong to the cancelled run.
async fn release_kept(
    connection: &mut PgConnection,
    correlation_id: Uuid,
    kept: &[Uuid],
) -> Result<()> {
    if kept.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        r#"
        DELETE FROM orchestrator_job_enrollments
        WHERE correlation_id = $1 AND job_id = ANY($2)
        "#,
        correlation_id,
        kept,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        UPDATE orchestrator_jobs AS job
        SET correlation_id = (
            SELECT owner.correlation_id
            FROM orchestrator_job_enrollments owner
            WHERE owner.job_id = job.id
            ORDER BY owner.created_at, owner.correlation_id
            LIMIT 1
        )
        WHERE job.id = ANY($2) AND job.correlation_id = $1
        "#,
        correlation_id,
        kept,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// See [`QueueService::reopen_if_removed`](super::queue::QueueService).
pub(super) async fn reopen_if_removed(
    pool: &PgPool,
    lease: &JobLease,
) -> Result<bool> {
    let mut connection = pool.acquire().await?;
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (
            SELECT 1 FROM orchestrator_jobs WHERE id = $1
        ) AS "exists!""#,
        lease.job.id.0,
    )
    .fetch_one(&mut *connection)
    .await?;
    if exists {
        return Ok(false);
    }
    let payload = &lease.job.payload;
    reopen_unfinished(
        &mut connection,
        payload.library_id(),
        &[(payload.kind(), lease.job.dedupe_key.as_str())],
    )
    .await?;
    Ok(true)
}

/// Make later scans look again at everything these jobs were about.
///
/// A folder is skipped while its listing matches the remembered one, and a
/// file counts as done while its fingerprint matches. Both are remembered
/// before the last follow-up has run. Work that is taken away would otherwise
/// be missing for good.
async fn reopen_unfinished(
    connection: &mut PgConnection,
    library_id: LibraryId,
    subjects: &[(JobKind, &str)],
) -> Result<()> {
    let mut folders = HashSet::new();
    let mut files = Vec::new();
    for (kind, dedupe_key) in subjects {
        let Some(path) = kind.stored_path(dedupe_key) else {
            continue;
        };
        for folder in Path::new(path).ancestors().take(2) {
            let cursor =
                ScanCursorId::new(library_id, &vec![folder.to_path_buf()]);
            folders.insert(cursor.path_hash as i64);
        }
        if matches!(kind, JobKind::MetadataEnrich | JobKind::IndexUpsert) {
            files.push(path.to_owned());
        }
    }

    if !folders.is_empty() {
        let folders: Vec<i64> = folders.into_iter().collect();
        sqlx::query!(
            r#"
            UPDATE scan_cursors
            SET listing_hash = ''
            WHERE library_id = $1
              AND path_hash = ANY($2)
              AND listing_hash <> ''
            "#,
            library_id.to_uuid(),
            &folders,
        )
        .execute(&mut *connection)
        .await?;
    }
    if !files.is_empty() {
        sqlx::query!(
            r#"
            UPDATE media_files
            SET fingerprint_mtime_ms = NULL,
                fingerprint_weak_hash = NULL
            WHERE library_id = $1
              AND file_path = ANY($2)
              AND fingerprint_mtime_ms IS NOT NULL
            "#,
            library_id.to_uuid(),
            &files,
        )
        .execute(connection)
        .await?;
    }
    Ok(())
}

async fn mark_transcripts_cancelled(
    connection: &mut PgConnection,
    library_id: Uuid,
    subjects: &[(JobKind, &str)],
) -> Result<()> {
    let media_files: Vec<Uuid> = subjects
        .iter()
        .filter(|(kind, _)| *kind == JobKind::TranscriptExtract)
        .filter_map(|(_, dedupe_key)| dedupe_key.rsplit(':').next())
        .filter_map(|media_file_id| Uuid::parse_str(media_file_id).ok())
        .collect();
    if media_files.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        r#"
        UPDATE transcript_processing_status
        SET status = 'cancelled',
            last_error_excerpt = 'transcript extraction job cancelled',
            next_retry_at = NULL,
            started_at = NULL,
            finished_at = NOW(),
            updated_at = NOW()
        WHERE library_id = $1 AND media_file_id = ANY($2)
        "#,
        library_id,
        &media_files,
    )
    .execute(connection)
    .await?;
    Ok(())
}

fn count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
