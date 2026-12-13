//! Per-library scan controls and durable command lookups. The journal owner
//! supplies the original command ID. This module never dispatches or retries.
use super::*;
use ferrex_api_types::api::{
    routes::v1::libraries::scans as routes,
    types::scan::{
        ScanActiveRunsResponse, ScanCommandAcceptedResponse,
        ScanCommandRequest, ScanLifecycleStatus, ScanRecoveryCapabilities,
        ScanRunLookupResponse, ScanRunMode, ScanRunStatusDto,
        ScanStartCommandLookupResponse, ScanStartDisposition, StartScanRequest,
    },
};

/// A specific authorized library with the v1 persisted scan protocol.
#[derive(Debug)]
pub struct ScanClient {
    library: Uuid,
    caps: ScanRecoveryCapabilities,
}

/// Server scan lifecycle. Missing command and run records are unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    /// Queued.
    Pending,
    /// Progress may advance.
    Running,
    /// Suspended by an operator.
    Paused,
    /// Successful terminal outcome.
    Completed,
    /// Terminal failure.
    Failed,
    /// Terminal cancellation.
    Canceled,
}

/// Which scheduler owns the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    /// Started from a control surface.
    Manual,
    /// Background maintenance.
    Maintenance,
    /// Resumed work.
    Resume,
}

/// Operator controls target a server run ID, never the request's correlation ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanControl {
    /// Request suspension.
    Pause,
    /// Request resumption.
    Resume,
    /// Request cancellation.
    Cancel,
}

/// One authorized observation. Server error logs stay on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRun {
    /// Server run ID.
    pub id: String,
    /// Library ID.
    pub library: String,
    /// Server canonical correlation. Reused admissions can share a run.
    pub correlation: String,
    /// Scheduler mode.
    pub kind: ScanKind,
    /// Current lifecycle.
    pub phase: ScanPhase,
    /// Server sequence within the run.
    pub sequence: u64,
    /// Processed items.
    pub completed: u64,
    /// Current expected total, if known.
    pub total: u64,
    /// Items scheduled for another attempt.
    pub retrying: u64,
    /// Items requiring operator attention.
    pub failed: u64,
    /// Observed terminal time, in Unix milliseconds.
    pub terminal_ms: Option<i64>,
}

/// An admission is distinct from a scan's eventual outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanAdmission {
    /// Client's command, not necessarily the canonical correlation ID.
    pub operation: String,
    /// Accepted run ID.
    pub scan: String,
    /// Canonical ID of the accepted run.
    pub correlation: String,
    /// The server reused an existing run for this request.
    pub reused: bool,
}

/// Caller-private mapping and current library-owned status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanObservation {
    /// Admission for the exact operation.
    pub admission: ScanAdmission,
    /// Current observation bound to that admission.
    pub run: ScanRun,
}

impl From<ScanRunMode> for ScanKind {
    fn from(value: ScanRunMode) -> Self {
        match value {
            ScanRunMode::Manual => Self::Manual,
            ScanRunMode::Maintenance => Self::Maintenance,
            ScanRunMode::Resume => Self::Resume,
        }
    }
}

impl From<ScanLifecycleStatus> for ScanPhase {
    fn from(value: ScanLifecycleStatus) -> Self {
        match value {
            ScanLifecycleStatus::Pending => Self::Pending,
            ScanLifecycleStatus::Running => Self::Running,
            ScanLifecycleStatus::Paused => Self::Paused,
            ScanLifecycleStatus::Completed => Self::Completed,
            ScanLifecycleStatus::Failed => Self::Failed,
            ScanLifecycleStatus::Canceled => Self::Canceled,
        }
    }
}

impl Administration {
    /// Request only a library under this operator's verified access grant.
    pub fn scan_capabilities(
        &self,
        library: &str,
    ) -> Result<FeatureRequest, Error> {
        self.require("libraries:scan")?;
        self.permitted(library)?;
        Ok(request(
            FeatureMethod::Get,
            &routes::RECOVERY_CAPABILITIES.replace("{id}", library),
        ))
    }

    /// Missing capabilities must not be mistaken for an empty history.
    pub fn scans(
        &self,
        library: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ScanClient, Refusal> {
        self.scan_capabilities(library)
            .map_err(|_| Refusal::Forbidden)?;
        let caps: ScanRecoveryCapabilities =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if caps.version != 1
            || !caps.durable_run_status
            || !caps.durable_start_commands
        {
            return Err(Refusal::Malformed);
        }
        Ok(ScanClient {
            library: id(library).map_err(|_| Refusal::Malformed)?,
            caps,
        })
    }
}

impl ScanClient {
    fn route(&self, template: &str) -> String {
        template.replace("{id}", &self.library.to_string())
    }

    /// Whether a separately authorized durable owner may replay the original ID.
    pub fn supports_replay(&self) -> bool {
        self.caps.start_command_replay
    }

    /// List scoped active runs across all scheduler modes.
    pub fn active(&self) -> Result<FeatureRequest, Error> {
        if !self.caps.library_active_runs {
            return Err(Error::Unsupported);
        }
        Ok(request(FeatureMethod::Get, &self.route(routes::ACTIVE)))
    }

    fn project(&self, row: ScanRunStatusDto) -> Result<ScanRun, Refusal> {
        if row.library_id.0 != self.library {
            return Err(Refusal::Forbidden);
        }
        // Android maps persisted counters to signed Long values.
        if [
            row.sequence,
            row.completed_items,
            row.total_items,
            row.retrying_items,
            row.dead_lettered_items,
        ]
        .iter()
        .any(|n| *n > i64::MAX as u64)
        {
            return Err(Refusal::Malformed);
        }
        let phase = ScanPhase::from(row.status);
        let terminal = matches!(
            phase,
            ScanPhase::Completed | ScanPhase::Canceled | ScanPhase::Failed
        );
        if row.scan_id.is_nil()
            || row.correlation_id.is_nil()
            || terminal != row.terminal_at.is_some()
        {
            return Err(Refusal::Malformed);
        }
        Ok(ScanRun {
            id: row.scan_id.to_string(),
            library: self.library.to_string(),
            correlation: row.correlation_id.to_string(),
            phase,
            kind: row.mode.into(),
            sequence: row.sequence,
            completed: row.completed_items,
            total: row.total_items,
            retrying: row.retrying_items,
            failed: row.dead_lettered_items,
            terminal_ms: row.terminal_at.map(|t| t.timestamp_millis()),
        })
    }

    /// Never mix libraries or present terminal history as current work.
    pub fn decode_active(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ScanRun>, Refusal> {
        self.active().map_err(|_| Refusal::Forbidden)?;
        let reply: ScanActiveRunsResponse =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if reply.version != 1 || reply.runs.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        let mut seen = HashSet::new();
        reply
            .runs
            .into_iter()
            .map(|row| {
                if row.terminal_at.is_some() || !seen.insert(row.scan_id) {
                    return Err(Refusal::Malformed);
                }
                self.project(row)
            })
            .collect()
    }

    /// Exact persisted run lookup, independent of progress event retention.
    pub fn lookup(&self, scan: &str) -> Result<FeatureRequest, Error> {
        id(scan)?;
        Ok(request(
            FeatureMethod::Get,
            &self.route(routes::RUN_STATUS).replace("{scan_id}", scan),
        ))
    }

    /// An explicit null is unknown. A missing key is an incomplete response.
    pub fn decode_lookup(
        &self,
        scan: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<ScanRun>, Refusal> {
        let reply: ScanRunLookupResponse =
            lookup(status, retry_after, body, "run")?;
        if reply.version != 1 || id(scan).is_err() {
            return Err(Refusal::Malformed);
        }
        reply
            .run
            .map(|row| {
                if row.scan_id.to_string() != scan {
                    return Err(Refusal::Malformed);
                }
                self.project(row)
            })
            .transpose()
    }

    /// Check the caller-private binding before considering a separate start.
    pub fn command(&self, operation: &str) -> Result<FeatureRequest, Error> {
        id(operation)?;
        Ok(request(
            FeatureMethod::Get,
            &self
                .route(routes::START_COMMAND)
                .replace("{command_id}", operation),
        ))
    }

    /// Require the library, operation, manual mode and both canonical IDs
    /// to agree. A reused run may have a different correlation from the command.
    pub fn decode_command(
        &self,
        operation: &str,
        prior: Option<&ScanAdmission>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<ScanObservation>, Refusal> {
        let reply: ScanStartCommandLookupResponse =
            lookup(status, retry_after, body, "command")?;
        let operation_id = id(operation).map_err(|_| Refusal::Malformed)?;
        if reply.version != 1 || prior.is_some_and(|a| a.operation != operation)
        {
            return Err(Refusal::Malformed);
        }
        let Some(c) = reply.command else {
            return Ok(None);
        };
        let admission = admission(operation, c.admission)?;
        let run = self.project(c.run)?;
        if c.library_id.0 != self.library
            || c.command_id != operation_id
            || c.mode != ScanRunMode::Manual
            || run.kind != ScanKind::Manual
            || admission.scan != run.id
            || admission.correlation != run.correlation
            || prior.is_some_and(|a| a != &admission)
        {
            return Err(Refusal::Malformed);
        }
        Ok(Some(ScanObservation { admission, run }))
    }

    /// Prepare a manual start with a stable journal-supplied command ID.
    /// The journal owns persistence before dispatch and all retry decisions.
    pub fn start(&self, operation: &str) -> Result<FeatureRequest, Error> {
        request(FeatureMethod::Post, &self.route(routes::START)).with_body(
            &StartScanRequest {
                correlation_id: Some(id(operation)?),
                mode: Some(ScanRunMode::Manual),
            },
        )
    }

    /// A successful start can be a new run or an admission to existing work.
    pub fn decode_start(
        &self,
        operation: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ScanAdmission, Refusal> {
        let data = response::decode_json(status, retry_after, body, MAX_BYTES)?
            .ok_or(Refusal::Malformed)?;
        check_admission(&data)?;
        let response: ScanCommandAcceptedResponse =
            serde_json::from_value(data).map_err(|_| Refusal::Malformed)?;
        if status
            != match response.disposition {
                ScanStartDisposition::Created => 202,
                ScanStartDisposition::Reused => 200,
            }
        {
            return Err(Refusal::Malformed);
        }
        admission(operation, response)
    }

    /// Control only an observed, nonterminal run of the selected library.
    pub fn control(
        &self,
        run: &ScanRun,
        action: ScanControl,
    ) -> Result<FeatureRequest, Error> {
        if id(&run.library)? != self.library || run.terminal_ms.is_some() {
            return Err(Error::Stale);
        }
        let template = match (action, run.phase) {
            (ScanControl::Pause, ScanPhase::Running | ScanPhase::Pending) => {
                routes::PAUSE
            }
            (ScanControl::Resume, ScanPhase::Paused) => routes::RESUME,
            (
                ScanControl::Cancel,
                ScanPhase::Running | ScanPhase::Pending | ScanPhase::Paused,
            ) => routes::CANCEL,
            _ => return Err(Error::Stale),
        };
        request(FeatureMethod::Post, &self.route(template)).with_body(
            &ScanCommandRequest {
                scan_id: id(&run.id)?,
            },
        )
    }

    /// Verify acceptance of a control request. Read the run back for its state.
    pub fn controlled(
        &self,
        run: &ScanRun,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<(), Refusal> {
        let data = response::decode_json(status, retry_after, body, MAX_BYTES)?
            .ok_or(Refusal::Malformed)?;
        if data.get("mode").is_none() || data.get("status").is_none() {
            return Err(Refusal::Malformed);
        }
        let reply: ScanCommandAcceptedResponse =
            serde_json::from_value(data).map_err(|_| Refusal::Malformed)?;
        if status != 202
            || self.library.to_string() != run.library
            || reply.scan_id.to_string() != run.id
            || reply.correlation_id.to_string() != run.correlation
            || ScanKind::from(reply.mode) != run.kind
        {
            return Err(Refusal::Malformed);
        }
        Ok(())
    }
}

fn admission(
    operation: &str,
    row: ScanCommandAcceptedResponse,
) -> Result<ScanAdmission, Refusal> {
    if id(operation).is_err()
        || row.scan_id.is_nil()
        || row.correlation_id.is_nil()
        || row.mode != ScanRunMode::Manual
    {
        return Err(Refusal::Malformed);
    }
    Ok(ScanAdmission {
        operation: operation.into(),
        scan: row.scan_id.to_string(),
        correlation: row.correlation_id.to_string(),
        reused: row.disposition == ScanStartDisposition::Reused,
    })
}

// The shared type also reads legacy responses using serde defaults.
// A durable v1 command cannot silently acquire defaults for missing fields.
fn check_admission(value: &serde_json::Value) -> Result<(), Refusal> {
    if [
        "status",
        "mode",
        "idempotency_key",
        "run_key",
        "disposition",
    ]
    .iter()
    .any(|k| value.get(*k).is_none())
    {
        return Err(Refusal::Malformed);
    }
    Ok(())
}

fn lookup<T: serde::de::DeserializeOwned>(
    status: u16,
    retry: Option<&str>,
    body: &[u8],
    field: &str,
) -> Result<T, Refusal> {
    let data = response::decode_json(status, retry, body, MAX_BYTES)?
        .ok_or(Refusal::Malformed)?;
    let item = data.get(field).ok_or(Refusal::Malformed)?;
    if field == "command" && !item.is_null() {
        check_admission(&item["admission"])?;
    }
    serde_json::from_value(data).map_err(|_| Refusal::Malformed)
}
