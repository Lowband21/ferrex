use std::collections::HashSet;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use tracing::warn;
use uuid::Uuid;

use crate::{
    api::types::{
        ScanCommandAcceptedResponse, ScanLifecycleStatus, ScanRunMode,
        ScanRunStatusDto, ScanStartCommandStatus, ScanStartDisposition,
    },
    error::{MediaError, Result},
    types::{LibraryId, ScanPathReasonCategory, ScanPathReasonDetail},
};

use super::job::JobId;

const TRACKED_JOB_IDS_METADATA_KEY: &str = "tracked_job_ids";
const SEED_COMPLETED_METADATA_KEY: &str = "seed_completed";

/// Active durable scan statuses for partial-index conflict handling.
const ACTIVE_STATUS_SQL: &str = "'pending','running','paused'";

/// Mode of the sweeps that the maintenance scheduler starts. Everybody else
/// sees them as [`ScanRunMode::Maintenance`].
pub(super) const SCHEDULED_MODE: &str = "scheduled";

/// One row of the history stays readable, however many files a scan left out.
const MAX_STORED_DETAILS: usize = 100;

/// Durable row representing one public library scan run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryScanRun {
    pub scan_id: Uuid,
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
    pub run_key: String,
    pub correlation_id: Uuid,
    pub status: ScanLifecycleStatus,
    pub completed_items: u64,
    pub total_items: u64,
    pub retrying_items: u64,
    pub dead_lettered_items: u64,
    pub current_path: Option<String>,
    pub last_error: Option<String>,
    /// Queue jobs enrolled by this run, including jobs shared by dedupe merge.
    pub tracked_job_ids: Vec<JobId>,
    /// Whether the library actor has durably completed the initial seed command.
    pub seed_completed: bool,
    pub sequence: u64,
    pub started_at: DateTime<Utc>,
    pub terminal_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl LibraryScanRun {
    pub fn is_active(&self) -> bool {
        self.status.is_active()
    }
}

impl From<LibraryScanRun> for ScanRunStatusDto {
    fn from(run: LibraryScanRun) -> Self {
        Self {
            scan_id: run.scan_id,
            library_id: run.library_id,
            mode: run.mode,
            correlation_id: run.correlation_id,
            status: run.status,
            sequence: run.sequence,
            completed_items: run.completed_items,
            total_items: run.total_items,
            retrying_items: run.retrying_items,
            dead_lettered_items: run.dead_lettered_items,
            started_at: run.started_at,
            updated_at: run.updated_at,
            terminal_at: run.terminal_at,
            last_error: run.last_error,
        }
    }
}

/// Identity and immutable payload supplied by the authenticated HTTP boundary.
#[derive(Clone, Debug)]
pub struct NewScanStartCommand {
    pub caller_id: Uuid,
    pub command_id: Uuid,
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
}

/// A caller-private original admission. Current lifecycle belongs to the run.
#[derive(Clone, Debug)]
pub struct ScanStartCommandReceipt {
    pub caller_id: Uuid,
    pub command_id: Uuid,
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
    pub scan_id: Uuid,
    pub disposition: ScanStartDisposition,
    pub admitted_status: ScanLifecycleStatus,
    pub admitted_at: DateTime<Utc>,
}

/// Exact original admission and the latest available durable run state.
#[derive(Clone, Debug)]
pub struct ScanStartCommandRecord {
    pub receipt: ScanStartCommandReceipt,
    pub run: LibraryScanRun,
}

impl ScanStartCommandRecord {
    pub fn admission(&self) -> ScanCommandAcceptedResponse {
        ScanCommandAcceptedResponse {
            scan_id: self.run.scan_id,
            correlation_id: self.run.correlation_id,
            status: self.receipt.admitted_status.clone(),
            mode: self.receipt.mode,
            idempotency_key: self.run.run_key.clone(),
            run_key: self.run.run_key.clone(),
            disposition: self.receipt.disposition,
        }
    }

    pub fn status(self) -> ScanStartCommandStatus {
        let admission = self.admission();
        ScanStartCommandStatus {
            command_id: self.receipt.command_id,
            library_id: self.receipt.library_id,
            mode: self.receipt.mode,
            admitted_at: self.receipt.admitted_at,
            admission,
            run: self.run.into(),
        }
    }
}

/// Replay is an observation and must never enter the runtime seed path.
#[derive(Clone, Debug)]
pub struct ScanStartCommandAdmission {
    pub record: ScanStartCommandRecord,
    pub replayed: bool,
}

/// Request for creating the active run for a library+mode pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLibraryScanRun {
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
    pub scan_id: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
    pub status: ScanLifecycleStatus,
}

impl NewLibraryScanRun {
    pub fn new(library_id: LibraryId, mode: ScanRunMode) -> Self {
        Self {
            library_id,
            mode,
            scan_id: None,
            correlation_id: None,
            status: ScanLifecycleStatus::Pending,
        }
    }

    pub fn with_scan_id(mut self, scan_id: Uuid) -> Self {
        self.scan_id = Some(scan_id);
        self
    }

    pub fn with_correlation_id(mut self, correlation_id: Uuid) -> Self {
        self.correlation_id = Some(correlation_id);
        self
    }

    pub fn running(mut self) -> Self {
        self.status = ScanLifecycleStatus::Running;
        self
    }
}

/// Result of an idempotent get-or-create operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryScanRunGetOrCreate {
    pub run: LibraryScanRun,
    pub disposition: ScanStartDisposition,
}

/// Progress fields that can be persisted for an active scan run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryScanRunProgressUpdate {
    pub scan_id: Uuid,
    pub status: Option<ScanLifecycleStatus>,
    pub completed_items: u64,
    pub total_items: u64,
    pub retrying_items: u64,
    pub dead_lettered_items: u64,
    pub current_path: Option<String>,
    /// Complete set of queue jobs enrolled by this run.
    pub tracked_job_ids: Vec<JobId>,
    /// Monotonic durable marker for completion of the initial seed command.
    pub seed_completed: bool,
    pub sequence: u64,
}

/// Items of a run by what became of them. An item is a queue job, or a path
/// that was left out on purpose.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanRunCounts {
    pub total: u64,
    pub validated: u64,
    pub known_unchanged: u64,
    pub skipped: u64,
    pub retrying: u64,
    pub failed: u64,
}

impl ScanRunCounts {
    pub fn completed(&self) -> u64 {
        self.validated
            .saturating_add(self.known_unchanged)
            .saturating_add(self.skipped)
    }
}

/// How a run ended and what it came to.
#[derive(Clone, Debug, PartialEq)]
pub struct ScanRunOutcome {
    pub scan_id: Uuid,
    pub status: ScanLifecycleStatus,
    pub terminal_at: DateTime<Utc>,
    pub last_error: Option<String>,
    pub counts: ScanRunCounts,
    pub current_path: Option<String>,
    pub sequence: u64,
    /// Only the first of these are stored, those that need attention before
    /// the others.
    pub reason_details: Vec<ScanPathReasonDetail>,
}

impl ScanRunOutcome {
    /// An end about which nothing else is known.
    pub fn new(
        scan_id: Uuid,
        status: ScanLifecycleStatus,
        terminal_at: DateTime<Utc>,
    ) -> Self {
        Self {
            scan_id,
            status,
            terminal_at,
            last_error: None,
            counts: ScanRunCounts::default(),
            current_path: None,
            sequence: 0,
            reason_details: Vec::new(),
        }
    }
}

/// A run that has ended, as the history shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct FinishedScanRun {
    pub scan_id: Uuid,
    pub library_id: LibraryId,
    /// A scheduled sweep counts as maintenance.
    pub mode: ScanRunMode,
    pub correlation_id: Uuid,
    pub status: ScanLifecycleStatus,
    pub completed_items: u64,
    pub total_items: u64,
    /// The next three are unknown for a run that ended before the server
    /// stored them.
    pub validated_items: Option<u64>,
    pub known_unchanged_items: Option<u64>,
    pub skipped_items: Option<u64>,
    pub failed_items: u64,
    pub retrying_items: u64,
    pub current_path: Option<String>,
    pub last_error: Option<String>,
    pub reason_details: Vec<ScanPathReasonDetail>,
    /// How many sweeps in a row ended exactly like this. `started_at` is that
    /// of the first one.
    pub repeats: u32,
    pub sequence: u64,
    pub started_at: DateTime<Utc>,
    pub terminal_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FinishedScanRunPage {
    pub runs: Vec<FinishedScanRun>,
    /// Asks for the runs after these. Absent on the last page.
    pub next_cursor: Option<String>,
}

/// Repository contract for durable library scan runs.
#[async_trait]
pub trait ScanRunRepository: Send + Sync {
    async fn admit_start_command(
        &self,
        command: NewScanStartCommand,
    ) -> Result<ScanStartCommandAdmission>;

    async fn load_start_command(
        &self,
        caller_id: Uuid,
        library_id: LibraryId,
        command_id: Uuid,
    ) -> Result<Option<ScanStartCommandRecord>>;

    async fn get_or_create_active(
        &self,
        request: NewLibraryScanRun,
    ) -> Result<LibraryScanRunGetOrCreate>;

    async fn load_active(
        &self,
        library_id: LibraryId,
        mode: ScanRunMode,
    ) -> Result<Option<LibraryScanRun>>;

    async fn list_active(&self) -> Result<Vec<LibraryScanRun>>;

    async fn list_active_for_library(
        &self,
        library_id: LibraryId,
    ) -> Result<Vec<LibraryScanRun>>;

    /// Load a run regardless of lifecycle status for idempotent finalization.
    async fn load_by_scan_id(
        &self,
        scan_id: Uuid,
    ) -> Result<Option<LibraryScanRun>>;

    async fn load_by_scan_id_for_library(
        &self,
        scan_id: Uuid,
        library_id: LibraryId,
    ) -> Result<Option<LibraryScanRun>>;

    /// Whether somebody cancelled a scan of this library after `since`.
    async fn was_canceled_since(
        &self,
        library_id: LibraryId,
        since: DateTime<Utc>,
    ) -> Result<bool>;

    /// Store progress. Writes can arrive out of order: one that is older than
    /// what is stored only adds its jobs, so it cannot undo a pause.
    async fn update_progress(
        &self,
        update: LibraryScanRunProgressUpdate,
    ) -> Result<Option<LibraryScanRun>>;

    /// End a run with its final numbers. `None` if it had already ended.
    async fn mark_terminal(
        &self,
        outcome: ScanRunOutcome,
    ) -> Result<Option<LibraryScanRun>>;

    /// The runs that have ended, scheduled sweeps included, latest first.
    async fn list_finished(
        &self,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<FinishedScanRunPage>;

    async fn load_finished(
        &self,
        scan_id: Uuid,
    ) -> Result<Option<FinishedScanRun>>;
}

#[derive(Clone)]
pub struct PostgresScanRunRepository {
    pool: PgPool,
}

impl std::fmt::Debug for PostgresScanRunRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresScanRunRepository")
            .field("pool_size", &self.pool.size())
            .field("idle_connections", &self.pool.num_idle())
            .finish()
    }
}

impl PostgresScanRunRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn load_metadata(&self, scan_id: Uuid) -> Result<Value> {
        let metadata = sqlx::query_scalar!(
            r#"SELECT metadata as "metadata!" FROM library_scan_runs WHERE scan_id = $1"#,
            scan_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "load library scan run metadata failed: {err}"
            ))
        })?
        .unwrap_or_else(|| json!({}));

        Ok(metadata)
    }

    async fn hydrate_metadata(
        &self,
        mut run: LibraryScanRun,
    ) -> Result<LibraryScanRun> {
        let metadata = self.load_metadata(run.scan_id).await?;
        run.tracked_job_ids = tracked_job_ids_from_metadata(&metadata)?;
        run.seed_completed = seed_completed_from_metadata(&metadata)?;
        Ok(run)
    }
}

fn tracked_job_ids_from_metadata(metadata: &Value) -> Result<Vec<JobId>> {
    let Some(raw_ids) = metadata.get(TRACKED_JOB_IDS_METADATA_KEY) else {
        return Ok(Vec::new());
    };
    let values = raw_ids.as_array().ok_or_else(|| {
        MediaError::Internal(format!(
            "library_scan_runs.metadata.{TRACKED_JOB_IDS_METADATA_KEY} was not an array"
        ))
    })?;

    let mut ids = HashSet::with_capacity(values.len());
    for value in values {
        let raw = value.as_str().ok_or_else(|| {
            MediaError::Internal(format!(
                "library_scan_runs.metadata.{TRACKED_JOB_IDS_METADATA_KEY} contained a non-string value"
            ))
        })?;
        let id = Uuid::parse_str(raw).map_err(|err| {
            MediaError::Internal(format!(
                "library_scan_runs.metadata.{TRACKED_JOB_IDS_METADATA_KEY} contained invalid job ID '{raw}': {err}"
            ))
        })?;
        ids.insert(JobId(id));
    }

    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort_unstable_by_key(|job_id| job_id.0);
    Ok(ids)
}

fn seed_completed_from_metadata(metadata: &Value) -> Result<bool> {
    let Some(value) = metadata.get(SEED_COMPLETED_METADATA_KEY) else {
        return Ok(false);
    };
    value.as_bool().ok_or_else(|| {
        MediaError::Internal(format!(
            "library_scan_runs.metadata.{SEED_COMPLETED_METADATA_KEY} was not a boolean"
        ))
    })
}

#[derive(Debug, sqlx::FromRow)]
pub(super) struct LibraryScanRunRow {
    scan_id: Uuid,
    library_id: Uuid,
    mode: String,
    run_key: String,
    pub(super) correlation_id: Uuid,
    status: String,
    completed_items: i64,
    total_items: i64,
    retrying_items: i64,
    dead_lettered_items: i64,
    current_path: Option<String>,
    last_error: Option<String>,
    sequence: i64,
    started_at: DateTime<Utc>,
    terminal_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TryFrom<LibraryScanRunRow> for LibraryScanRun {
    type Error = MediaError;

    fn try_from(row: LibraryScanRunRow) -> Result<Self> {
        let mode = parse_mode(&row.mode)?;
        let status = parse_status(&row.status)?;

        Ok(Self {
            scan_id: row.scan_id,
            library_id: LibraryId(row.library_id),
            mode,
            run_key: row.run_key,
            correlation_id: row.correlation_id,
            status,
            completed_items: i64_to_u64(
                "completed_items",
                row.completed_items,
            )?,
            total_items: i64_to_u64("total_items", row.total_items)?,
            retrying_items: i64_to_u64("retrying_items", row.retrying_items)?,
            dead_lettered_items: i64_to_u64(
                "dead_lettered_items",
                row.dead_lettered_items,
            )?,
            current_path: row.current_path,
            last_error: row.last_error,
            tracked_job_ids: Vec::new(),
            seed_completed: false,
            sequence: i64_to_u64("sequence", row.sequence)?,
            started_at: row.started_at,
            terminal_at: row.terminal_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

fn parse_mode(mode: &str) -> Result<ScanRunMode> {
    if mode == SCHEDULED_MODE {
        return Ok(ScanRunMode::Maintenance);
    }
    ScanRunMode::from_db(mode).ok_or_else(|| {
        MediaError::Internal(format!("invalid library_scan_runs.mode '{mode}'"))
    })
}

fn parse_status(status: &str) -> Result<ScanLifecycleStatus> {
    ScanLifecycleStatus::from_db(status).ok_or_else(|| {
        MediaError::Internal(format!(
            "invalid library_scan_runs.status '{status}'"
        ))
    })
}

fn i64_to_u64(field: &str, value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| {
        MediaError::Internal(format!(
            "library_scan_runs.{field} contained negative value {value}"
        ))
    })
}

fn u64_to_i64(field: &str, value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| {
        MediaError::InvalidMedia(format!(
            "library_scan_runs.{field} value {value} exceeds PostgreSQL bigint"
        ))
    })
}

fn row_to_run(row: LibraryScanRunRow) -> Result<LibraryScanRun> {
    LibraryScanRun::try_from(row)
}

impl PostgresScanRunRepository {
    // One transaction-level single-flight implementation serves both internal
    // starts and caller-bound HTTP admission. No queue side effects occur here.
    async fn get_or_create_active_row(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        request: &NewLibraryScanRun,
        scan_id: Uuid,
        correlation_id: Uuid,
    ) -> Result<Option<(LibraryScanRunRow, ScanStartDisposition)>> {
        let mode = request.mode.as_str();
        let status = request.status.as_str();
        let library_id = request.library_id.to_uuid();
        let inserted = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
                INSERT INTO library_scan_runs (
                    scan_id, library_id, mode, correlation_id, status,
                    started_at, created_at, updated_at
                )
                VALUES ($1, $2, $3, $4, $5, NOW(), NOW(), NOW())
                ON CONFLICT (run_key)
                    WHERE status::text IN ('pending','running','paused')
                    DO NOTHING
                RETURNING
                    scan_id,
                    library_id,
                    mode as "mode!",
                    run_key as "run_key!",
                    correlation_id,
                    status as "status!",
                    completed_items as "completed_items!",
                    total_items as "total_items!",
                    retrying_items as "retrying_items!",
                    dead_lettered_items as "dead_lettered_items!",
                    current_path,
                    last_error,
                    sequence as "sequence!",
                    started_at,
                    terminal_at,
                    created_at,
                    updated_at
                "#,
            scan_id,
            library_id,
            mode,
            correlation_id,
            status
        )
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("insert library scan run failed: {e}"))
        })?;

        if let Some(row) = inserted {
            return Ok(Some((row, ScanStartDisposition::Created)));
        }
        let existing = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
                SELECT
                    scan_id,
                    library_id,
                    mode as "mode!",
                    run_key as "run_key!",
                    correlation_id,
                    status as "status!",
                    completed_items as "completed_items!",
                    total_items as "total_items!",
                    retrying_items as "retrying_items!",
                    dead_lettered_items as "dead_lettered_items!",
                    current_path,
                    last_error,
                    sequence as "sequence!",
                    started_at,
                    terminal_at,
                    created_at,
                    updated_at
                FROM library_scan_runs
                WHERE library_id = $1
                  AND mode = $2
                  AND status::text IN ('pending','running','paused')
                ORDER BY started_at ASC
                LIMIT 1
                FOR UPDATE
                "#,
            library_id,
            mode
        )
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "load active library scan run after conflict failed: {e}"
            ))
        })?;

        Ok(existing.map(|row| (row, ScanStartDisposition::Reused)))
    }
}

#[path = "scan_start_command.rs"]
mod start_command;

#[async_trait]
impl ScanRunRepository for PostgresScanRunRepository {
    async fn admit_start_command(
        &self,
        command: NewScanStartCommand,
    ) -> Result<ScanStartCommandAdmission> {
        self.admit_start_command_record(command).await
    }

    async fn load_start_command(
        &self,
        caller_id: Uuid,
        library_id: LibraryId,
        command_id: Uuid,
    ) -> Result<Option<ScanStartCommandRecord>> {
        self.load_start_command_record(caller_id, library_id, command_id)
            .await
    }

    async fn get_or_create_active(
        &self,
        request: NewLibraryScanRun,
    ) -> Result<LibraryScanRunGetOrCreate> {
        let scan_id = request.scan_id.unwrap_or_else(Uuid::now_v7);
        let correlation_id = request.correlation_id.unwrap_or(scan_id);
        for attempt in 0..2 {
            let mut tx = self.pool.begin().await.map_err(|e| {
                MediaError::Internal(format!(
                    "begin library scan run transaction failed: {e}"
                ))
            })?;
            if let Some((row, disposition)) = self
                .get_or_create_active_row(
                    &mut tx,
                    &request,
                    scan_id,
                    correlation_id,
                )
                .await?
            {
                tx.commit().await.map_err(|e| {
                    MediaError::Internal(format!(
                        "commit library scan run admission failed: {e}"
                    ))
                })?;
                return Ok(LibraryScanRunGetOrCreate {
                    run: self.hydrate_metadata(row_to_run(row)?).await?,
                    disposition,
                });
            }
            tx.rollback().await.map_err(|e| {
                MediaError::Internal(format!(
                    "rollback library scan run conflict retry failed: {e}"
                ))
            })?;
            warn!(attempt, library = %request.library_id, mode = %request.mode.as_str(),
                active_statuses = ACTIVE_STATUS_SQL,
                "active library scan run conflict raced with terminal transition; retrying");
        }
        Err(MediaError::Conflict(format!(
            "could not get or create active scan run for library {} mode {}",
            request.library_id,
            request.mode.as_str()
        )))
    }

    async fn load_active(
        &self,
        library_id: LibraryId,
        mode: ScanRunMode,
    ) -> Result<Option<LibraryScanRun>> {
        let row = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            SELECT
                scan_id,
                library_id,
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            FROM library_scan_runs
            WHERE library_id = $1
              AND mode = $2
              AND status::text IN ('pending','running','paused')
            ORDER BY started_at ASC
            LIMIT 1
            "#,
            library_id.to_uuid(),
            mode.as_str()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "load active library scan run failed: {e}"
            ))
        })?;

        match row.map(row_to_run).transpose()? {
            Some(run) => Ok(Some(self.hydrate_metadata(run).await?)),
            None => Ok(None),
        }
    }

    async fn list_active(&self) -> Result<Vec<LibraryScanRun>> {
        let rows = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            SELECT
                scan_id as "scan_id!",
                library_id as "library_id!",
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            FROM library_scan_runs
            WHERE status::text IN ('pending','running','paused')
              AND mode <> 'scheduled'
            ORDER BY started_at ASC
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "list active library scan runs failed: {e}"
            ))
        })?;

        let mut runs = Vec::with_capacity(rows.len());
        for row in rows {
            runs.push(self.hydrate_metadata(row_to_run(row)?).await?);
        }
        Ok(runs)
    }

    async fn list_active_for_library(
        &self,
        library_id: LibraryId,
    ) -> Result<Vec<LibraryScanRun>> {
        let rows = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            SELECT
                scan_id as "scan_id!",
                library_id as "library_id!",
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            FROM library_scan_runs
            WHERE library_id = $1 AND status::text IN ('pending','running','paused')
              AND mode <> 'scheduled'
            ORDER BY started_at ASC
            "#,
            library_id.to_uuid()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "list active runs for authorized library failed: {e}"
            ))
        })?;

        let mut runs = Vec::with_capacity(rows.len());
        for row in rows {
            runs.push(self.hydrate_metadata(row_to_run(row)?).await?);
        }
        Ok(runs)
    }

    async fn load_by_scan_id(
        &self,
        scan_id: Uuid,
    ) -> Result<Option<LibraryScanRun>> {
        let row = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            SELECT
                scan_id as "scan_id!",
                library_id as "library_id!",
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            FROM library_scan_runs
            WHERE scan_id = $1
            "#,
            scan_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "load library scan run by scan ID failed: {err}"
            ))
        })?;

        match row.map(row_to_run).transpose()? {
            Some(run) => Ok(Some(self.hydrate_metadata(run).await?)),
            None => Ok(None),
        }
    }

    async fn load_by_scan_id_for_library(
        &self,
        scan_id: Uuid,
        library_id: LibraryId,
    ) -> Result<Option<LibraryScanRun>> {
        let row = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            SELECT
                scan_id as "scan_id!",
                library_id as "library_id!",
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            FROM library_scan_runs
            WHERE scan_id = $1 AND library_id = $2
            "#,
            scan_id,
            library_id.to_uuid(),
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "load library scan run by scan ID failed: {err}"
            ))
        })?;

        match row.map(row_to_run).transpose()? {
            Some(run) => Ok(Some(self.hydrate_metadata(run).await?)),
            None => Ok(None),
        }
    }

    async fn was_canceled_since(
        &self,
        library_id: LibraryId,
        since: DateTime<Utc>,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM library_scan_runs
                WHERE library_id = $1
                  AND status = 'canceled'
                  AND terminal_at > $2
            ) AS "canceled!"
            "#,
            library_id.to_uuid(),
            since,
        )
        .fetch_one(&self.pool)
        .await?)
    }

    async fn update_progress(
        &self,
        update: LibraryScanRunProgressUpdate,
    ) -> Result<Option<LibraryScanRun>> {
        if let Some(status) = &update.status
            && status.is_terminal()
        {
            return Err(MediaError::InvalidMedia(
                "update_progress cannot mark a scan run terminal; use mark_terminal"
                    .into(),
            ));
        }

        let status = update.status.as_ref().map(|status| status.as_str());
        let completed_items =
            u64_to_i64("completed_items", update.completed_items)?;
        let total_items = u64_to_i64("total_items", update.total_items)?;
        let retrying_items =
            u64_to_i64("retrying_items", update.retrying_items)?;
        let dead_lettered_items =
            u64_to_i64("dead_lettered_items", update.dead_lettered_items)?;
        let sequence = u64_to_i64("sequence", update.sequence)?;
        let seed_completed = update.seed_completed;
        let tracked_job_ids = json!(
            update
                .tracked_job_ids
                .iter()
                .map(|job_id| job_id.0)
                .collect::<Vec<_>>()
        );

        let row = sqlx::query_as!(
            LibraryScanRunRow,
            r#"
            UPDATE library_scan_runs
            SET status = CASE WHEN $8 >= sequence
                    THEN COALESCE($2::varchar, status) ELSE status END,
                completed_items = CASE WHEN $8 >= sequence
                    THEN $3 ELSE completed_items END,
                total_items = CASE WHEN $8 >= sequence
                    THEN $4 ELSE total_items END,
                retrying_items = CASE WHEN $8 >= sequence
                    THEN $5 ELSE retrying_items END,
                dead_lettered_items = CASE WHEN $8 >= sequence
                    THEN $6 ELSE dead_lettered_items END,
                current_path = CASE WHEN $8 >= sequence
                    THEN $7 ELSE current_path END,
                sequence = GREATEST(sequence, $8),
                metadata = jsonb_set(
                    jsonb_set(
                        metadata,
                        '{tracked_job_ids}',
                        (
                            SELECT COALESCE(
                                jsonb_agg(value ORDER BY value),
                                '[]'::jsonb
                            )
                            FROM (
                                SELECT DISTINCT value
                                FROM jsonb_array_elements(
                                    COALESCE(
                                        metadata -> 'tracked_job_ids',
                                        '[]'::jsonb
                                    ) || $9::jsonb
                                ) AS ids(value)
                            ) AS unique_ids
                        ),
                        true
                    ),
                    '{seed_completed}',
                    to_jsonb(
                        (
                            CASE
                                WHEN jsonb_typeof(metadata -> 'seed_completed') = 'boolean'
                                THEN (metadata ->> 'seed_completed')::boolean
                                ELSE false
                            END
                        ) OR $10::boolean
                    ),
                    true
                ),
                updated_at = NOW()
            WHERE scan_id = $1
              AND status::text IN ('pending','running','paused')
            RETURNING
                scan_id as "scan_id!",
                library_id as "library_id!",
                mode as "mode!",
                run_key as "run_key!",
                correlation_id,
                status as "status!",
                completed_items as "completed_items!",
                total_items as "total_items!",
                retrying_items as "retrying_items!",
                dead_lettered_items as "dead_lettered_items!",
                current_path,
                last_error,
                sequence as "sequence!",
                started_at,
                terminal_at,
                created_at,
                updated_at
            "#,
            update.scan_id,
            status,
            completed_items,
            total_items,
            retrying_items,
            dead_lettered_items,
            update.current_path,
            sequence,
            tracked_job_ids,
            seed_completed,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "update library scan run progress failed: {e}"
            ))
        })?;

        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(self.hydrate_metadata(row_to_run(row)?).await?))
    }

    async fn mark_terminal(
        &self,
        outcome: ScanRunOutcome,
    ) -> Result<Option<LibraryScanRun>> {
        let mut connection = self.pool.acquire().await?;
        let Some(row) = store_outcome(&mut connection, outcome).await? else {
            return Ok(None);
        };
        drop(connection);
        Ok(Some(self.hydrate_metadata(row_to_run(row)?).await?))
    }

    async fn list_finished(
        &self,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<FinishedScanRunPage> {
        let (before, before_id) = match cursor {
            Some(cursor) => {
                let (before, before_id) = parse_history_cursor(cursor)?;
                (Some(before), Some(before_id))
            }
            None => (None, None),
        };
        let rows = sqlx::query_as!(
            FinishedScanRunRow,
            r#"
            SELECT
                scan_id,
                library_id,
                mode as "mode!",
                correlation_id,
                status as "status!",
                completed_items,
                total_items,
                validated_items,
                known_unchanged_items,
                skipped_items,
                dead_lettered_items,
                retrying_items,
                current_path,
                last_error,
                reason_details,
                repeats,
                sequence,
                started_at,
                terminal_at as "terminal_at!"
            FROM library_scan_runs
            WHERE terminal_at IS NOT NULL
              AND (terminal_at, scan_id) < (
                  COALESCE($1, 'infinity'::timestamptz),
                  COALESCE($2, 'ffffffff-ffff-ffff-ffff-ffffffffffff'::uuid)
              )
            ORDER BY terminal_at DESC, scan_id DESC
            LIMIT $3
            "#,
            before,
            before_id,
            i64::from(limit) + 1,
        )
        .fetch_all(&self.pool)
        .await?;

        let more = rows.len() > limit as usize;
        let runs = rows
            .into_iter()
            .take(limit as usize)
            .map(FinishedScanRun::try_from)
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = match runs.last() {
            Some(last) if more => Some(history_cursor(last)?),
            _ => None,
        };
        Ok(FinishedScanRunPage { runs, next_cursor })
    }

    async fn load_finished(
        &self,
        scan_id: Uuid,
    ) -> Result<Option<FinishedScanRun>> {
        sqlx::query_as!(
            FinishedScanRunRow,
            r#"
            SELECT
                scan_id,
                library_id,
                mode as "mode!",
                correlation_id,
                status as "status!",
                completed_items,
                total_items,
                validated_items,
                known_unchanged_items,
                skipped_items,
                dead_lettered_items,
                retrying_items,
                current_path,
                last_error,
                reason_details,
                repeats,
                sequence,
                started_at,
                terminal_at as "terminal_at!"
            FROM library_scan_runs
            WHERE scan_id = $1 AND terminal_at IS NOT NULL
            "#,
            scan_id,
        )
        .fetch_optional(&self.pool)
        .await?
        .map(FinishedScanRun::try_from)
        .transpose()
    }
}

struct FinishedScanRunRow {
    scan_id: Uuid,
    library_id: Uuid,
    mode: String,
    correlation_id: Uuid,
    status: String,
    completed_items: i64,
    total_items: i64,
    validated_items: Option<i64>,
    known_unchanged_items: Option<i64>,
    skipped_items: Option<i64>,
    dead_lettered_items: i64,
    retrying_items: i64,
    current_path: Option<String>,
    last_error: Option<String>,
    reason_details: Value,
    repeats: i32,
    sequence: i64,
    started_at: DateTime<Utc>,
    terminal_at: DateTime<Utc>,
}

impl TryFrom<FinishedScanRunRow> for FinishedScanRun {
    type Error = MediaError;

    fn try_from(row: FinishedScanRunRow) -> Result<Self> {
        let known = |field: &str, value: Option<i64>| {
            value.map(|value| i64_to_u64(field, value)).transpose()
        };
        Ok(Self {
            scan_id: row.scan_id,
            library_id: LibraryId(row.library_id),
            mode: parse_mode(&row.mode)?,
            correlation_id: row.correlation_id,
            status: parse_status(&row.status)?,
            completed_items: i64_to_u64(
                "completed_items",
                row.completed_items,
            )?,
            total_items: i64_to_u64("total_items", row.total_items)?,
            validated_items: known("validated_items", row.validated_items)?,
            known_unchanged_items: known(
                "known_unchanged_items",
                row.known_unchanged_items,
            )?,
            skipped_items: known("skipped_items", row.skipped_items)?,
            failed_items: i64_to_u64(
                "dead_lettered_items",
                row.dead_lettered_items,
            )?,
            retrying_items: i64_to_u64("retrying_items", row.retrying_items)?,
            current_path: row.current_path,
            last_error: row.last_error,
            reason_details: serde_json::from_value(row.reason_details)
                .map_err(|err| {
                    MediaError::Internal(format!(
                        "invalid library_scan_runs.reason_details: {err}"
                    ))
                })?,
            repeats: u32::try_from(row.repeats).unwrap_or(1),
            sequence: i64_to_u64("sequence", row.sequence)?,
            started_at: row.started_at,
            terminal_at: row.terminal_at,
        })
    }
}

fn history_cursor(run: &FinishedScanRun) -> Result<String> {
    let position = serde_json::to_vec(&(run.terminal_at, run.scan_id))
        .map_err(|err| {
            MediaError::Internal(format!("history cursor failed: {err}"))
        })?;
    Ok(URL_SAFE_NO_PAD.encode(position))
}

fn parse_history_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid)> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|position| serde_json::from_slice(&position).ok())
        .ok_or_else(|| {
            MediaError::InvalidMedia("invalid_history_cursor".into())
        })
}

/// End a run that is still active, inside the caller's transaction if there is
/// one. The list of its jobs served only to continue after a restart.
pub(super) async fn store_outcome(
    connection: &mut PgConnection,
    outcome: ScanRunOutcome,
) -> Result<Option<LibraryScanRunRow>> {
    if !outcome.status.is_terminal() {
        return Err(MediaError::InvalidMedia(format!(
            "a run cannot end with the status {}",
            outcome.status.as_str()
        )));
    }
    let counts = outcome.counts;
    let row = sqlx::query_as!(
        LibraryScanRunRow,
        r#"
        UPDATE library_scan_runs
        SET status = $2,
            terminal_at = $3,
            last_error = $4,
            completed_items = $5,
            total_items = $6,
            validated_items = $7,
            known_unchanged_items = $8,
            skipped_items = $9,
            retrying_items = $10,
            dead_lettered_items = $11,
            current_path = $12,
            sequence = GREATEST(sequence, $13),
            reason_details = $14,
            metadata = metadata - 'tracked_job_ids',
            updated_at = NOW()
        WHERE scan_id = $1
          AND status::text IN ('pending','running','paused')
        RETURNING
            scan_id as "scan_id!",
            library_id as "library_id!",
            mode as "mode!",
            run_key as "run_key!",
            correlation_id,
            status as "status!",
            completed_items as "completed_items!",
            total_items as "total_items!",
            retrying_items as "retrying_items!",
            dead_lettered_items as "dead_lettered_items!",
            current_path,
            last_error,
            sequence as "sequence!",
            started_at,
            terminal_at,
            created_at,
            updated_at
        "#,
        outcome.scan_id,
        outcome.status.as_str(),
        outcome.terminal_at,
        outcome.last_error,
        u64_to_i64("completed_items", counts.completed())?,
        u64_to_i64("total_items", counts.total)?,
        u64_to_i64("validated_items", counts.validated)?,
        u64_to_i64("known_unchanged_items", counts.known_unchanged)?,
        u64_to_i64("skipped_items", counts.skipped)?,
        u64_to_i64("retrying_items", counts.retrying)?,
        u64_to_i64("dead_lettered_items", counts.failed)?,
        outcome.current_path,
        u64_to_i64("sequence", outcome.sequence)?,
        stored_details(outcome.reason_details)?,
    )
    .fetch_optional(connection)
    .await?;
    Ok(row)
}

/// The details in a fixed order, so that two runs can be compared.
fn stored_details(mut details: Vec<ScanPathReasonDetail>) -> Result<Value> {
    details.sort_by(|left, right| {
        let order = |detail: &ScanPathReasonDetail| {
            detail.category != ScanPathReasonCategory::NeedsAttention
        };
        order(left)
            .cmp(&order(right))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.reason_code.cmp(&right.reason_code))
    });
    details.truncate(MAX_STORED_DETAILS);
    serde_json::to_value(details).map_err(|err| {
        MediaError::Internal(format!("scan reason details failed: {err}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };
    use tokio::sync::{Barrier, Mutex};

    #[derive(Default)]
    struct InMemoryScanRunRepository {
        runs: Mutex<HashMap<Uuid, LibraryScanRun>>,
        commands: Mutex<HashMap<(Uuid, Uuid), ScanStartCommandReceipt>>,
        admission: Mutex<()>,
    }

    #[async_trait]
    impl ScanRunRepository for InMemoryScanRunRepository {
        async fn admit_start_command(
            &self,
            command: NewScanStartCommand,
        ) -> Result<ScanStartCommandAdmission> {
            let _claim = self.admission.lock().await;
            if command.command_id.is_nil() || command.caller_id.is_nil() {
                return Err(MediaError::InvalidMedia(
                    "Invalid scan command identity".into(),
                ));
            }
            let key = (command.caller_id, command.command_id);
            let existing = self.commands.lock().await.get(&key).cloned();
            if let Some(receipt) = existing {
                if receipt.library_id != command.library_id
                    || receipt.mode != command.mode
                {
                    return Err(MediaError::Conflict(
                        "Scan command payload changed".into(),
                    ));
                }
                let run = self.load_by_scan_id(receipt.scan_id).await?.unwrap();
                return Ok(ScanStartCommandAdmission {
                    record: ScanStartCommandRecord { receipt, run },
                    replayed: true,
                });
            }
            let id = Uuid::now_v7();
            let selected = self
                .get_or_create_active(
                    NewLibraryScanRun::new(command.library_id, command.mode)
                        .with_scan_id(id)
                        .with_correlation_id(id)
                        .running(),
                )
                .await?;
            let receipt = ScanStartCommandReceipt {
                caller_id: command.caller_id,
                command_id: command.command_id,
                library_id: command.library_id,
                mode: command.mode,
                scan_id: selected.run.scan_id,
                disposition: selected.disposition,
                admitted_status: selected.run.status.clone(),
                admitted_at: Utc::now(),
            };
            self.commands.lock().await.insert(key, receipt.clone());
            Ok(ScanStartCommandAdmission {
                record: ScanStartCommandRecord {
                    receipt,
                    run: selected.run,
                },
                replayed: false,
            })
        }

        async fn load_start_command(
            &self,
            caller_id: Uuid,
            library_id: LibraryId,
            command_id: Uuid,
        ) -> Result<Option<ScanStartCommandRecord>> {
            let receipt = self
                .commands
                .lock()
                .await
                .get(&(caller_id, command_id))
                .cloned();
            let Some(receipt) = receipt.filter(|r| r.library_id == library_id)
            else {
                return Ok(None);
            };
            Ok(self
                .load_by_scan_id(receipt.scan_id)
                .await?
                .map(|run| ScanStartCommandRecord { receipt, run }))
        }

        async fn get_or_create_active(
            &self,
            request: NewLibraryScanRun,
        ) -> Result<LibraryScanRunGetOrCreate> {
            let mut guard = self.runs.lock().await;
            if let Some(existing) = guard.values().find(|run| {
                run.library_id == request.library_id
                    && run.mode == request.mode
                    && run.is_active()
            }) {
                return Ok(LibraryScanRunGetOrCreate {
                    run: existing.clone(),
                    disposition: ScanStartDisposition::Reused,
                });
            }

            let scan_id = request.scan_id.unwrap_or_else(Uuid::now_v7);
            let correlation_id = request.correlation_id.unwrap_or(scan_id);
            let now = Utc::now();
            let run = LibraryScanRun {
                scan_id,
                library_id: request.library_id,
                mode: request.mode,
                run_key: request.mode.run_key(request.library_id),
                correlation_id,
                status: request.status,
                completed_items: 0,
                total_items: 0,
                retrying_items: 0,
                dead_lettered_items: 0,
                current_path: None,
                last_error: None,
                tracked_job_ids: Vec::new(),
                seed_completed: false,
                sequence: 0,
                started_at: now,
                terminal_at: None,
                created_at: now,
                updated_at: now,
            };
            guard.insert(scan_id, run.clone());
            Ok(LibraryScanRunGetOrCreate {
                run,
                disposition: ScanStartDisposition::Created,
            })
        }

        async fn load_active(
            &self,
            library_id: LibraryId,
            mode: ScanRunMode,
        ) -> Result<Option<LibraryScanRun>> {
            let guard = self.runs.lock().await;
            Ok(guard
                .values()
                .find(|run| {
                    run.library_id == library_id
                        && run.mode == mode
                        && run.is_active()
                })
                .cloned())
        }

        async fn list_active(&self) -> Result<Vec<LibraryScanRun>> {
            let guard = self.runs.lock().await;
            Ok(guard
                .values()
                .filter(|run| run.is_active())
                .cloned()
                .collect())
        }

        async fn list_active_for_library(
            &self,
            library_id: LibraryId,
        ) -> Result<Vec<LibraryScanRun>> {
            Ok(self
                .runs
                .lock()
                .await
                .values()
                .filter(|run| run.library_id == library_id && run.is_active())
                .cloned()
                .collect())
        }

        async fn load_by_scan_id(
            &self,
            scan_id: Uuid,
        ) -> Result<Option<LibraryScanRun>> {
            Ok(self.runs.lock().await.get(&scan_id).cloned())
        }

        async fn load_by_scan_id_for_library(
            &self,
            scan_id: Uuid,
            library_id: LibraryId,
        ) -> Result<Option<LibraryScanRun>> {
            Ok(self
                .runs
                .lock()
                .await
                .get(&scan_id)
                .filter(|run| run.library_id == library_id)
                .cloned())
        }

        async fn was_canceled_since(
            &self,
            library_id: LibraryId,
            since: DateTime<Utc>,
        ) -> Result<bool> {
            Ok(self.runs.lock().await.values().any(|run| {
                run.library_id == library_id
                    && run.status == ScanLifecycleStatus::Canceled
                    && run.terminal_at.is_some_and(|at| at > since)
            }))
        }

        async fn update_progress(
            &self,
            update: LibraryScanRunProgressUpdate,
        ) -> Result<Option<LibraryScanRun>> {
            if let Some(status) = &update.status
                && status.is_terminal()
            {
                return Err(MediaError::InvalidMedia(
                    "update_progress cannot mark a scan run terminal; use mark_terminal"
                        .into(),
                ));
            }

            let mut guard = self.runs.lock().await;
            let Some(run) = guard.get_mut(&update.scan_id) else {
                return Ok(None);
            };
            if !run.is_active() {
                return Ok(None);
            }
            if update.sequence >= run.sequence {
                if let Some(status) = update.status {
                    run.status = status;
                }
                run.completed_items = update.completed_items;
                run.total_items = update.total_items;
                run.retrying_items = update.retrying_items;
                run.dead_lettered_items = update.dead_lettered_items;
                run.current_path = update.current_path;
            }
            run.tracked_job_ids.extend(update.tracked_job_ids);
            run.tracked_job_ids.sort_unstable_by_key(|job_id| job_id.0);
            run.tracked_job_ids.dedup();
            run.seed_completed |= update.seed_completed;
            run.sequence = run.sequence.max(update.sequence);
            run.updated_at = Utc::now();
            Ok(Some(run.clone()))
        }

        async fn mark_terminal(
            &self,
            outcome: ScanRunOutcome,
        ) -> Result<Option<LibraryScanRun>> {
            if !outcome.status.is_terminal() {
                return Err(MediaError::InvalidMedia(format!(
                    "a run cannot end with the status {}",
                    outcome.status.as_str()
                )));
            }

            let mut guard = self.runs.lock().await;
            let Some(run) = guard.get_mut(&outcome.scan_id) else {
                return Ok(None);
            };
            if !run.is_active() {
                return Ok(None);
            }
            run.status = outcome.status;
            run.terminal_at = Some(outcome.terminal_at);
            run.last_error = outcome.last_error;
            run.updated_at = Utc::now();
            Ok(Some(run.clone()))
        }

        async fn list_finished(
            &self,
            _limit: u32,
            _cursor: Option<&str>,
        ) -> Result<FinishedScanRunPage> {
            unimplemented!("the history is tested against PostgreSQL")
        }

        async fn load_finished(
            &self,
            _scan_id: Uuid,
        ) -> Result<Option<FinishedScanRun>> {
            unimplemented!("the history is tested against PostgreSQL")
        }
    }

    #[tokio::test]
    async fn get_or_create_active_reuses_same_library_mode_run() {
        let repo = InMemoryScanRunRepository::default();
        let library_id = LibraryId(Uuid::now_v7());

        let first = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("first get_or_create succeeds");
        let second = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("second get_or_create succeeds");

        assert_eq!(first.disposition, ScanStartDisposition::Created);
        assert_eq!(second.disposition, ScanStartDisposition::Reused);
        assert_eq!(first.run.scan_id, second.run.scan_id);
        assert_eq!(first.run.run_key, second.run.run_key);
        assert_eq!(
            repo.load_active(library_id, ScanRunMode::Manual)
                .await
                .expect("load active succeeds")
                .expect("active run exists")
                .scan_id,
            first.run.scan_id
        );
    }

    #[tokio::test]
    async fn concurrent_get_or_create_active_reuses_one_run_per_library_mode() {
        let repo = Arc::new(InMemoryScanRunRepository::default());
        let library_id = LibraryId(Uuid::now_v7());
        let concurrent_requests = 8usize;
        let barrier = Arc::new(Barrier::new(concurrent_requests));
        let mut tasks = Vec::with_capacity(concurrent_requests);

        for _ in 0..concurrent_requests {
            let repo = Arc::clone(&repo);
            let barrier = Arc::clone(&barrier);
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                repo.get_or_create_active(
                    NewLibraryScanRun::new(library_id, ScanRunMode::Manual)
                        .with_scan_id(Uuid::now_v7())
                        .with_correlation_id(Uuid::now_v7())
                        .running(),
                )
                .await
                .expect("concurrent get_or_create succeeds")
            }));
        }

        let mut results = Vec::with_capacity(concurrent_requests);
        for task in tasks {
            results.push(task.await.expect("start task joins"));
        }

        let manual_scan_ids: HashSet<Uuid> =
            results.iter().map(|result| result.run.scan_id).collect();
        assert_eq!(manual_scan_ids.len(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| {
                    result.disposition == ScanStartDisposition::Created
                })
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| {
                    result.disposition == ScanStartDisposition::Reused
                })
                .count(),
            concurrent_requests - 1
        );

        let manual_scan_id = *manual_scan_ids.iter().next().unwrap();
        assert_eq!(
            repo.load_active(library_id, ScanRunMode::Manual)
                .await
                .expect("load active succeeds")
                .expect("manual run exists")
                .scan_id,
            manual_scan_id
        );

        let maintenance = repo
            .get_or_create_active(
                NewLibraryScanRun::new(library_id, ScanRunMode::Maintenance)
                    .running(),
            )
            .await
            .expect("maintenance get_or_create succeeds");
        assert_eq!(maintenance.disposition, ScanStartDisposition::Created);
        assert_ne!(maintenance.run.scan_id, manual_scan_id);

        let active_runs =
            repo.list_active().await.expect("list active succeeds");
        assert_eq!(active_runs.len(), 2);
        assert_eq!(
            active_runs
                .iter()
                .filter(|run| run.mode == ScanRunMode::Manual)
                .count(),
            1
        );
        assert_eq!(
            active_runs
                .iter()
                .filter(|run| run.mode == ScanRunMode::Maintenance)
                .count(),
            1
        );
    }

    async fn seed_library_for_postgres_test(
        pool: &PgPool,
        library_id: LibraryId,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO libraries (id, name, paths, library_type, created_at, updated_at)
            VALUES ($1, $2, $3, 'movies', NOW(), NOW())
            ON CONFLICT (id) DO NOTHING
            "#,
        )
        .bind(library_id.to_uuid())
        .bind(format!("Scan run dedupe test {library_id}"))
        .bind(vec![format!("/scan-run-dedupe/{library_id}")])
        .execute(pool)
        .await
        .map_err(|err| {
            MediaError::Internal(format!("seed library failed: {err}"))
        })?;
        Ok(())
    }

    async fn active_run_count(
        pool: &PgPool,
        library_id: LibraryId,
        mode: ScanRunMode,
    ) -> Result<i64> {
        sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM library_scan_runs
            WHERE library_id = $1
              AND mode = $2
              AND status IN ('pending','running','paused')
            "#,
        )
        .bind(library_id.to_uuid())
        .bind(mode.as_str())
        .fetch_one(pool)
        .await
        .map_err(|err| {
            MediaError::Internal(format!("active run count failed: {err}"))
        })
    }

    #[tokio::test]
    async fn postgres_get_or_create_active_reuses_concurrent_manual_run() {
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) => url,
            Err(_) => {
                eprintln!("skipping: DATABASE_URL not set");
                return;
            }
        };

        let pool = match PgPool::connect(&database_url).await {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!(
                    "skipping: failed to connect to DATABASE_URL ({err})"
                );
                return;
            }
        };

        if let Err(err) = crate::MIGRATOR.run(&pool).await {
            eprintln!("skipping: migrations failed ({err})");
            return;
        }

        let repo = Arc::new(PostgresScanRunRepository::new(pool.clone()));
        let library_id = LibraryId(Uuid::now_v7());
        seed_library_for_postgres_test(&pool, library_id)
            .await
            .expect("library seeded");

        let concurrent_requests = 8usize;
        let barrier = Arc::new(Barrier::new(concurrent_requests));
        let mut tasks = Vec::with_capacity(concurrent_requests);

        for _ in 0..concurrent_requests {
            let repo = Arc::clone(&repo);
            let barrier = Arc::clone(&barrier);
            tasks.push(tokio::spawn(async move {
                let requested_id = Uuid::now_v7();
                barrier.wait().await;
                repo.get_or_create_active(
                    NewLibraryScanRun::new(library_id, ScanRunMode::Manual)
                        .with_scan_id(requested_id)
                        .with_correlation_id(requested_id)
                        .running(),
                )
                .await
                .expect("postgres get_or_create succeeds")
            }));
        }

        let mut results = Vec::with_capacity(concurrent_requests);
        for task in tasks {
            results.push(task.await.expect("start task joins"));
        }

        let scan_ids: HashSet<Uuid> =
            results.iter().map(|result| result.run.scan_id).collect();
        assert_eq!(scan_ids.len(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| {
                    result.disposition == ScanStartDisposition::Created
                })
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| {
                    result.disposition == ScanStartDisposition::Reused
                })
                .count(),
            concurrent_requests - 1
        );
        assert_eq!(
            active_run_count(&pool, library_id, ScanRunMode::Manual)
                .await
                .expect("manual active count succeeds"),
            1
        );

        let manual_scan_id = *scan_ids.iter().next().unwrap();
        let maintenance = repo
            .get_or_create_active(
                NewLibraryScanRun::new(library_id, ScanRunMode::Maintenance)
                    .with_scan_id(Uuid::now_v7())
                    .running(),
            )
            .await
            .expect("maintenance run starts");
        assert_eq!(maintenance.disposition, ScanStartDisposition::Created);
        assert_ne!(maintenance.run.scan_id, manual_scan_id);
        assert_eq!(
            active_run_count(&pool, library_id, ScanRunMode::Maintenance)
                .await
                .expect("maintenance active count succeeds"),
            1
        );

        sqlx::query("DELETE FROM libraries WHERE id = $1")
            .bind(library_id.to_uuid())
            .execute(&pool)
            .await
            .expect("cleanup library succeeds");
    }

    #[tokio::test]
    async fn postgres_progress_metadata_unions_merged_job_ids_for_restart() {
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) => url,
            Err(_) => {
                eprintln!("skipping: DATABASE_URL not set");
                return;
            }
        };
        let pool = match PgPool::connect(&database_url).await {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!(
                    "skipping: failed to connect to DATABASE_URL ({err})"
                );
                return;
            }
        };
        if let Err(err) = crate::MIGRATOR.run(&pool).await {
            eprintln!("skipping: migrations failed ({err})");
            return;
        }

        let repo = PostgresScanRunRepository::new(pool.clone());
        let library_id = LibraryId(Uuid::now_v7());
        seed_library_for_postgres_test(&pool, library_id)
            .await
            .expect("library seeded");
        let active = repo
            .get_or_create_active(
                NewLibraryScanRun::new(library_id, ScanRunMode::Manual)
                    .running(),
            )
            .await
            .expect("active run created")
            .run;
        let original_job_id = JobId::new();
        let merged_job_id = JobId::new();

        for (sequence, tracked_job_ids) in [
            (1, vec![original_job_id]),
            // Deliberately omit the first ID to model an interleaved stale
            // frame. PostgreSQL must union rather than overwrite metadata.
            (2, vec![merged_job_id]),
            // A later stale frame must not clear the monotonic seed marker.
            (3, Vec::new()),
        ] {
            repo.update_progress(LibraryScanRunProgressUpdate {
                scan_id: active.scan_id,
                status: Some(ScanLifecycleStatus::Running),
                completed_items: 0,
                total_items: 1,
                retrying_items: 0,
                dead_lettered_items: 0,
                current_path: Some("/library/shared".into()),
                tracked_job_ids,
                seed_completed: sequence == 2,
                sequence,
            })
            .await
            .expect("tracked job metadata persists");
        }

        let restored = repo
            .load_active(library_id, ScanRunMode::Manual)
            .await
            .expect("active run reload succeeds")
            .expect("active run remains present");
        assert_eq!(restored.tracked_job_ids, {
            let mut ids = vec![original_job_id, merged_job_id];
            ids.sort_unstable_by_key(|job_id| job_id.0);
            ids
        });
        assert!(restored.seed_completed);

        sqlx::query("DELETE FROM libraries WHERE id = $1")
            .bind(library_id.to_uuid())
            .execute(&pool)
            .await
            .expect("cleanup library succeeds");
    }

    #[test]
    fn tracked_job_metadata_rejects_malformed_values() {
        let err = tracked_job_ids_from_metadata(&json!({
            (TRACKED_JOB_IDS_METADATA_KEY): ["not-a-uuid"]
        }))
        .expect_err("malformed durable tracking metadata is rejected");

        assert!(err.to_string().contains("invalid job ID"));
    }

    #[test]
    fn seed_completion_metadata_defaults_false_and_rejects_non_boolean() {
        assert!(
            !seed_completed_from_metadata(&json!({}))
                .expect("missing seed marker defaults to false")
        );
        assert!(
            seed_completed_from_metadata(&json!({
                (SEED_COMPLETED_METADATA_KEY): true
            }))
            .expect("boolean seed marker parses")
        );

        let err = seed_completed_from_metadata(&json!({
            (SEED_COMPLETED_METADATA_KEY): "true"
        }))
        .expect_err("non-boolean seed marker is rejected");
        assert!(err.to_string().contains("was not a boolean"));
    }

    #[tokio::test]
    async fn progress_metadata_is_monotonic() {
        let repo = InMemoryScanRunRepository::default();
        let library_id = LibraryId::new();
        let run = repo
            .get_or_create_active(
                NewLibraryScanRun::new(library_id, ScanRunMode::Manual)
                    .running(),
            )
            .await
            .expect("run created")
            .run;
        let first_job = JobId::new();
        let second_job = JobId::new();

        for (sequence, tracked_job_ids, seed_completed) in
            [(1, vec![first_job], true), (2, vec![second_job], false)]
        {
            repo.update_progress(LibraryScanRunProgressUpdate {
                scan_id: run.scan_id,
                status: Some(ScanLifecycleStatus::Running),
                completed_items: 0,
                total_items: 2,
                retrying_items: 0,
                dead_lettered_items: 0,
                current_path: None,
                tracked_job_ids,
                seed_completed,
                sequence,
            })
            .await
            .expect("progress update succeeds");
        }

        let restored = repo
            .load_by_scan_id(run.scan_id)
            .await
            .expect("run lookup succeeds")
            .expect("run remains present");
        assert!(restored.seed_completed);
        assert_eq!(restored.tracked_job_ids.len(), 2);
        assert!(restored.tracked_job_ids.contains(&first_job));
        assert!(restored.tracked_job_ids.contains(&second_job));
    }

    #[tokio::test]
    async fn progress_update_rejects_terminal_status() {
        let repo = InMemoryScanRunRepository::default();
        let library_id = LibraryId(Uuid::now_v7());
        let active = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("active get_or_create succeeds");

        let err = repo
            .update_progress(LibraryScanRunProgressUpdate {
                scan_id: active.run.scan_id,
                status: Some(ScanLifecycleStatus::Completed),
                completed_items: 1,
                total_items: 1,
                retrying_items: 0,
                dead_lettered_items: 0,
                current_path: None,
                tracked_job_ids: Vec::new(),
                seed_completed: false,
                sequence: 1,
            })
            .await
            .expect_err("terminal progress update is rejected");

        assert!(err.to_string().contains("update_progress cannot mark"));
        assert_eq!(
            repo.load_active(library_id, ScanRunMode::Manual)
                .await
                .expect("load active succeeds")
                .expect("run stays active")
                .status,
            ScanLifecycleStatus::Pending
        );
    }

    #[tokio::test]
    async fn mark_terminal_rejects_non_terminal_status() {
        let repo = InMemoryScanRunRepository::default();
        let library_id = LibraryId(Uuid::now_v7());
        let active = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("active get_or_create succeeds");

        let err = repo
            .mark_terminal(ScanRunOutcome::new(
                active.run.scan_id,
                ScanLifecycleStatus::Running,
                Utc::now(),
            ))
            .await
            .expect_err("non-terminal terminal mark is rejected");

        assert!(err.to_string().contains("cannot end with the status"));
        assert_eq!(
            repo.load_active(library_id, ScanRunMode::Manual)
                .await
                .expect("load active succeeds")
                .expect("run stays active")
                .status,
            ScanLifecycleStatus::Pending
        );
    }

    #[tokio::test]
    async fn list_active_returns_only_non_terminal_runs() {
        let repo = InMemoryScanRunRepository::default();
        let active_library_id = LibraryId(Uuid::now_v7());
        let terminal_library_id = LibraryId(Uuid::now_v7());

        let active = repo
            .get_or_create_active(NewLibraryScanRun::new(
                active_library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("active get_or_create succeeds");
        let terminal = repo
            .get_or_create_active(NewLibraryScanRun::new(
                terminal_library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("terminal get_or_create succeeds");
        repo.mark_terminal(ScanRunOutcome::new(
            terminal.run.scan_id,
            ScanLifecycleStatus::Completed,
            Utc::now(),
        ))
        .await
        .expect("terminal mark succeeds");

        let active_runs =
            repo.list_active().await.expect("list active succeeds");

        assert_eq!(active_runs.len(), 1);
        assert_eq!(active_runs[0].scan_id, active.run.scan_id);
        assert_eq!(
            repo.load_by_scan_id(terminal.run.scan_id)
                .await
                .expect("terminal lookup succeeds")
                .expect("terminal row remains durable")
                .status,
            ScanLifecycleStatus::Completed
        );
    }

    #[tokio::test]
    async fn terminal_run_allows_later_run_for_same_library_mode() {
        let repo = InMemoryScanRunRepository::default();
        let library_id = LibraryId(Uuid::now_v7());

        let first = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("first get_or_create succeeds");
        repo.mark_terminal(ScanRunOutcome::new(
            first.run.scan_id,
            ScanLifecycleStatus::Completed,
            Utc::now(),
        ))
        .await
        .expect("mark terminal succeeds")
        .expect("active run marked terminal");

        let second = repo
            .get_or_create_active(NewLibraryScanRun::new(
                library_id,
                ScanRunMode::Manual,
            ))
            .await
            .expect("second get_or_create succeeds");

        assert_eq!(second.disposition, ScanStartDisposition::Created);
        assert_ne!(first.run.scan_id, second.run.scan_id);
        assert_eq!(first.run.run_key, second.run.run_key);
    }
}
