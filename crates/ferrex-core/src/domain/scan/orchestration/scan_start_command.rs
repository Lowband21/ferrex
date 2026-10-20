//! Caller-private durable Start admission. Reading/replaying a receipt never
//! dispatches jobs; the existing scan runtime owns seeding and restart recovery.
use super::*;

#[derive(Debug)]
struct ReceiptRow {
    caller_id: Uuid,
    command_id: Uuid,
    library_id: Uuid,
    mode: String,
    scan_id: Uuid,
    disposition: String,
    admitted_status: String,
    admitted_at: DateTime<Utc>,
}

impl TryFrom<ReceiptRow> for ScanStartCommandReceipt {
    type Error = MediaError;

    fn try_from(row: ReceiptRow) -> Result<Self> {
        let mode = ScanRunMode::from_db(&row.mode).ok_or_else(|| {
            MediaError::Internal("Invalid stored scan command mode".into())
        })?;
        let disposition = match row.disposition.as_str() {
            "created" => ScanStartDisposition::Created,
            "reused" => ScanStartDisposition::Reused,
            _ => {
                return Err(MediaError::Internal(
                    "Invalid stored scan admission".into(),
                ));
            }
        };
        let admitted_status = ScanLifecycleStatus::from_db(
            &row.admitted_status,
        )
        .ok_or_else(|| {
            MediaError::Internal("Invalid stored admission status".into())
        })?;
        Ok(Self {
            caller_id: row.caller_id,
            command_id: row.command_id,
            library_id: LibraryId(row.library_id),
            mode,
            scan_id: row.scan_id,
            disposition,
            admitted_status,
            admitted_at: row.admitted_at,
        })
    }
}

impl PostgresScanRunRepository {
    async fn receipt_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        caller_id: Uuid,
        command_id: Uuid,
    ) -> Result<Option<ScanStartCommandReceipt>> {
        let row = sqlx::query_as!(
            ReceiptRow,
            r#"SELECT caller_id, command_id, library_id, mode, scan_id,
                      disposition, admitted_status, admitted_at
               FROM scan_start_command_receipts
               WHERE caller_id = $1 AND command_id = $2"#,
            caller_id,
            command_id,
        )
        .fetch_optional(&mut **tx)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn command_record(
        &self,
        receipt: ScanStartCommandReceipt,
    ) -> Result<Option<ScanStartCommandRecord>> {
        let Some(run) = self.load_by_scan_id(receipt.scan_id).await? else {
            // A library deletion may cascade between the two read statements.
            return Ok(None);
        };
        if run.library_id != receipt.library_id || run.mode != receipt.mode {
            return Err(MediaError::Internal(
                "Stored scan admission binding is inconsistent".into(),
            ));
        }
        Ok(Some(ScanStartCommandRecord { receipt, run }))
    }

    pub(super) async fn load_start_command_record(
        &self,
        caller_id: Uuid,
        library_id: LibraryId,
        command_id: Uuid,
    ) -> Result<Option<ScanStartCommandRecord>> {
        let mut tx = self.pool.begin().await?;
        let receipt =
            Self::receipt_in_transaction(&mut tx, caller_id, command_id)
                .await?;
        tx.commit().await?;
        let Some(receipt) = receipt.filter(|r| r.library_id == library_id)
        else {
            return Ok(None);
        };
        self.command_record(receipt).await
    }

    pub(super) async fn admit_start_command_record(
        &self,
        command: NewScanStartCommand,
    ) -> Result<ScanStartCommandAdmission> {
        if command.command_id.is_nil() || command.caller_id.is_nil() {
            return Err(MediaError::InvalidMedia(
                "Scan command identity must be non-nil".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        // The command may not have a row yet. This transaction-scoped lock
        // serializes the exact caller/command before any library/run choice.
        // Hash collisions only serialize unrelated requests; PK and payload
        // checks, not the hash, establish identity.
        let lock_key =
            format!("scan-start:{}:{}", command.caller_id, command.command_id);
        sqlx::query_scalar!(
            r#"SELECT true AS "locked!"
               FROM pg_advisory_xact_lock(hashtextextended($1, 0))"#,
            lock_key,
        )
        .fetch_one(&mut *tx)
        .await?;

        if let Some(receipt) = Self::receipt_in_transaction(
            &mut tx,
            command.caller_id,
            command.command_id,
        )
        .await?
        {
            if receipt.library_id != command.library_id
                || receipt.mode != command.mode
            {
                return Err(MediaError::Conflict("Scan command identity is already bound to a different library or mode".into()));
            }
            tx.commit().await?;
            let record =
                self.command_record(receipt).await?.ok_or_else(|| {
                    MediaError::NotFound(
                        "Recorded scan run is no longer available".into(),
                    )
                })?;
            return Ok(ScanStartCommandAdmission {
                record,
                replayed: true,
            });
        }

        let library_id = command.library_id.to_uuid();
        let enabled = sqlx::query_scalar!(
            "SELECT enabled FROM libraries WHERE id = $1 FOR SHARE",
            library_id,
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| MediaError::NotFound("Library not found".into()))?;
        if !enabled {
            return Err(MediaError::Conflict("library_disabled".into()));
        }

        // Correlation keys feed a global progress aggregator. They must not be
        // caller-local command IDs: two callers may legitimately use the same
        // command UUID for different libraries without merging progress.
        let scan_id = Uuid::now_v7();
        let request = NewLibraryScanRun::new(command.library_id, command.mode)
            .with_scan_id(scan_id)
            .with_correlation_id(scan_id)
            .running();
        let mut selected = None;
        for _ in 0..2 {
            selected = self
                .get_or_create_active_row(&mut tx, &request, scan_id, scan_id)
                .await?;
            if selected.is_some() {
                break;
            }
        }
        let (row, disposition) = selected.ok_or_else(|| {
            MediaError::Conflict("Scan admission raced with terminal transitions; no command admitted".into())
        })?;
        let disposition = match disposition {
            ScanStartDisposition::Created => "created",
            ScanStartDisposition::Reused => "reused",
        };
        let mode = command.mode.as_str();
        let receipt = sqlx::query_as!(
            ReceiptRow,
            r#"INSERT INTO scan_start_command_receipts
                   (caller_id, command_id, library_id, mode, scan_id,
                    disposition, admitted_status)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               RETURNING caller_id, command_id, library_id, mode, scan_id,
                         disposition, admitted_status, admitted_at"#,
            command.caller_id,
            command.command_id,
            library_id,
            mode,
            row.scan_id,
            disposition,
            row.status,
        )
        .fetch_one(&mut *tx)
        .await?
        .try_into()?;
        // Both the run and the immutable command binding become visible before
        // the caller can seed work. Rollback leaves neither a new run nor receipt.
        tx.commit().await?;
        let record = self.command_record(receipt).await?.ok_or_else(|| {
            MediaError::NotFound(
                "Admitted scan run is no longer available".into(),
            )
        })?;
        Ok(ScanStartCommandAdmission {
            record,
            replayed: false,
        })
    }
}
