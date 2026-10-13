//! Public, server-observed discovery progress. No prompts or candidate data.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The execution path is a fact about this operation, not a predicted stage.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressExecution {
    Planned,
    Continued,
    ExactPlan,
    Comparison,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressState {
    Queued,
    Running,
    Finished,
    Failed,
    Cancelled,
    Interrupted,
}

impl DiscoveryProgressState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressStage {
    Interpretation,
    Evidence,
    Picks,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressActivity {
    Planning,
    ReusingPlan,
    ValidatingExactPlan,
    RetrievingAndEvaluating,
    Selecting,
    Publishing,
    Comparing,
    ProviderRequest,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressOutcome {
    Finished,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryProgressRetry {
    OutputRecovery,
    SelectionCorrection,
}

/// A provider wait is observed immediately around an actual provider future.
/// It is distinct from an accepted operation waiting to start (Queued).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryProgressActiveActivity {
    pub activity_id: Uuid,
    pub activity: DiscoveryProgressActivity,
    pub started_at_epoch_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<DiscoveryProgressRetry>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_for_provider: bool,
}

/// A bounded summary, with only currently active activities retained. Event
/// replay preserves the transitions; the readback does not grow with history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryStageProgress {
    pub stage: DiscoveryProgressStage,
    pub started_at_epoch_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_epoch_ms: Option<i64>,
    /// Wall duration of the union of this stage's active intervals. Concurrent
    /// activities in the same stage count once; different stages may overlap.
    pub elapsed_ms: u64,
    /// False when an activity's end was not observed, including restart.
    pub timing_complete: bool,
    pub visits: u32,
    /// Counts only explicit, instrumented redispatches, never original retries
    /// of the HTTP reservation or ordinary planning/tool conversation turns.
    pub reported_retries: u32,
    pub finished_activities: u32,
    pub failed_activities: u32,
    pub cancelled_activities: u32,
    pub interrupted_activities: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<DiscoveryProgressOutcome>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active: Vec<DiscoveryProgressActiveActivity>,
}

/// Versioned snapshot carried by existing status_changed events under
/// `payload.discovery_progress_v1`, and optionally by operation readback.
/// Absence means unreported. It must never be interpreted as zero work.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryRuntimeProgress {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub run_id: Uuid,
    pub execution: DiscoveryProgressExecution,
    pub state: DiscoveryProgressState,
    pub queued_at_epoch_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_epoch_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_epoch_ms: Option<i64>,
    pub observed_at_epoch_ms: i64,
    /// Elapsed wall time since the reported queue acceptance, including queued
    /// time and provider waits. Live measurements use the server's monotonic
    /// clock. This is not the sum of stage durations and is never an ETA.
    pub elapsed_ms: u64,
    pub timing_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_requested_at_epoch_ms: Option<i64>,
    /// Only entered stages appear. No missing/future stage is inferred.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<DiscoveryStageProgress>,
}

/// The event cursor is assigned by the durable event store, not the recorder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryProgressReadback {
    pub sequence: i32,
    /// Current server clock sampled in the scoped read. Use only to age a
    /// running measurement for display, then anchor to local monotonic receipt.
    /// Absent producers support measured-as-of timing only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_observed_at_epoch_ms: Option<i64>,
    pub snapshot: DiscoveryRuntimeProgress,
}

/// Progress is advisory and versioned independently of operation readback.
/// A future progress version must not hide otherwise readable results.
pub(super) fn deserialize_optional_progress<'de, D>(
    deserializer: D,
) -> Result<Option<DiscoveryProgressReadback>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|value| {
            serde_json::from_value::<DiscoveryProgressReadback>(value).ok()
        })
        .filter(|progress| progress.snapshot.schema_version == 1))
}
