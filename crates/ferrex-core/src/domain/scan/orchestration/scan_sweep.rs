//! Scheduled sweeps in the history of scans.
//!
//! A sweep gets its row in `library_scan_runs` when it is planned, so a restart
//! does not lose it. The row ends once the last job of the sweep has ended,
//! everything that followed from its folders included. A sweep that found all as
//! it was before leaves no row behind.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::scan_run::{ScanRunOutcome, store_outcome};
use crate::{
    error::{MediaError, Result},
    types::{LibraryId, ScanPathReasonDetail},
};

/// A sweep whose row has not ended yet.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveSweep {
    /// Also the correlation of its jobs.
    pub sweep_id: Uuid,
    pub library_id: LibraryId,
    pub started_at: DateTime<Utc>,
    /// Set if a part of the library could not be planned.
    pub last_error: Option<String>,
    pub reason_details: Vec<ScanPathReasonDetail>,
    /// Some of its jobs have not ended yet.
    pub working: bool,
}

#[derive(Clone, Debug)]
pub struct ScanSweepLog {
    pool: PgPool,
}

impl ScanSweepLog {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// `false` if the previous sweep of this library has not ended yet.
    pub async fn begin(
        &self,
        sweep_id: Uuid,
        library_id: LibraryId,
        last_error: Option<&str>,
        reason_details: &[ScanPathReasonDetail],
    ) -> Result<bool> {
        let reason_details =
            serde_json::to_value(reason_details).map_err(|err| {
                MediaError::Internal(format!("sweep details failed: {err}"))
            })?;
        let started = sqlx::query!(
            r#"
            INSERT INTO library_scan_runs (
                scan_id, library_id, mode, correlation_id, status,
                last_error, reason_details
            )
            VALUES ($1, $2, 'scheduled', $1, 'running', $3, $4)
            ON CONFLICT (run_key)
                WHERE status::text IN ('pending','running','paused')
                DO NOTHING
            "#,
            sweep_id,
            library_id.to_uuid(),
            last_error,
            reason_details,
        )
        .execute(&self.pool)
        .await?;
        Ok(started.rows_affected() == 1)
    }

    pub async fn active(&self) -> Result<Vec<ActiveSweep>> {
        let rows = sqlx::query!(
            r#"
            SELECT run.scan_id, run.library_id, run.started_at,
                   run.last_error, run.reason_details,
                   EXISTS (
                       SELECT 1
                       FROM orchestrator_job_enrollments owner
                       JOIN orchestrator_jobs job ON job.id = owner.job_id
                       WHERE owner.correlation_id = run.correlation_id
                         AND job.state IN ('ready','deferred','leased')
                   ) AS "working!"
            FROM library_scan_runs run
            WHERE run.mode = 'scheduled'
              AND run.status::text IN ('pending','running','paused')
            "#
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ActiveSweep {
                    sweep_id: row.scan_id,
                    library_id: LibraryId(row.library_id),
                    started_at: row.started_at,
                    last_error: row.last_error,
                    reason_details: serde_json::from_value(row.reason_details)
                        .map_err(|err| {
                            MediaError::Internal(format!(
                                "invalid details of a sweep: {err}"
                            ))
                        })?,
                    working: row.working,
                })
            })
            .collect()
    }

    /// End a sweep that belongs in the history.
    ///
    /// A folder that cannot be read fails every sweep, and a failed sweep is
    /// tried again after a few minutes. If this one came to exactly the same as
    /// the last run of the library, it takes the place of that run, so that the
    /// other runs stay in sight.
    pub async fn finish(&self, outcome: ScanRunOutcome) -> Result<()> {
        let sweep_id = outcome.scan_id;
        let mut tx = self.pool.begin().await?;
        if store_outcome(&mut tx, outcome).await?.is_none() {
            return Ok(());
        }
        sqlx::query!(
            r#"
            WITH mine AS (
                SELECT * FROM library_scan_runs WHERE scan_id = $1
            ),
            last AS (
                SELECT run.*
                FROM library_scan_runs run
                JOIN mine ON mine.library_id = run.library_id
                WHERE run.terminal_at IS NOT NULL
                  AND run.scan_id <> mine.scan_id
                ORDER BY run.terminal_at DESC, run.scan_id DESC
                LIMIT 1
            ),
            same AS (
                SELECT last.scan_id, last.started_at, last.repeats
                FROM last, mine
                WHERE last.mode = 'scheduled'
                  AND last.status = mine.status
                  AND last.last_error IS NOT DISTINCT FROM mine.last_error
                  AND last.reason_details = mine.reason_details
                  AND last.validated_items = 0
                  AND mine.validated_items = 0
            ),
            replaced AS (
                DELETE FROM library_scan_runs run
                USING same
                WHERE run.scan_id = same.scan_id
            )
            UPDATE library_scan_runs run
            SET started_at = same.started_at,
                repeats = same.repeats + 1
            FROM same
            WHERE run.scan_id = $1
            "#,
            sweep_id,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Forget a sweep that found nothing.
    pub async fn discard(&self, sweep_id: Uuid) -> Result<()> {
        sqlx::query!(
            r#"
            DELETE FROM library_scan_runs
            WHERE scan_id = $1
              AND mode = 'scheduled'
              AND status::text IN ('pending','running','paused')
            "#,
            sweep_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
