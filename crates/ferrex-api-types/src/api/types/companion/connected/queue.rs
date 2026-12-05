//! Queue readback contains facts; domain continuation locators stay server-only.
use super::{
    ContextKind, ExpectedPlayback, IdentifiedObservation, ObservedEffect,
    PreparedPlayback, ReceiverFence, ReceiverSnapshot,
    ReplacementTargetBeforeEffect, RetiredExecutorQuiescence, StartTarget,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEntry {
    pub entry_id: Uuid,
    pub operation_id: Uuid,
    /// Version1 admits only individual OrdinaryMedia Movie/Episode targets.
    pub target: StartTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueSnapshot {
    pub version: u16,
    pub revision: u64,
    pub entries: Vec<QueueEntry>,
    /// Current access failures, without inaccessible labels or inferred skips.
    pub unavailable_entry_ids: Vec<Uuid>,
    /// Presence of retained domain state, never its token or an executable ticket.
    pub continuation: Option<ContextKind>,
    /// An immutable EOF decision is being reconciled; do not auto-advance locally.
    pub boundary_pending: bool,
}

/// Captured by the single receiver EOF owner before its normal completion path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitQueueBoundary {
    pub version: u16,
    pub operation_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub expected_queue_revision: u64,
    pub expected: ExpectedPlayback,
    pub snapshot: ReceiverSnapshot,
    pub eof: IdentifiedObservation,
    pub closed_executor: RetiredExecutorQuiescence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareQueueBoundary {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub runtime: ReceiverSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueBoundaryChoice {
    AdvanceNormally,
    StartEntry { entry: QueueEntry },
    ResumeContinuation { context: ContextKind },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueBoundaryState {
    Selected,
    NormalAdvanceSelected,
    CompletedNormally,
    LoadAuthorized,
    Started,
    Waiting,
    Exhausted,
    LoadUnknown,
    LoadFailedBeforeEffect,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueBoundaryReceipt {
    pub version: u16,
    pub operation_id: Uuid,
    pub sequence: u64,
    pub accepted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub queue_revision: u64,
    pub choice: QueueBoundaryChoice,
    pub state: QueueBoundaryState,
    /// Accepted EOF/domain effects and later native load are separate facts.
    pub eof_accepted: bool,
    pub execution_id: Option<Uuid>,
    pub observed: Option<ObservedEffect>,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueBoundaryPermit {
    pub execution_id: Uuid,
    pub operation_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub prepared: PreparedPlayback,
}

/// Only the first committed POST response may carry a directive. GET and exact
/// retry return Facts, even if a previous prepared response was lost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueBoundaryReply {
    AwaitRuntime {
        receipt: QueueBoundaryReceipt,
    },
    Prepare {
        receipt: QueueBoundaryReceipt,
        permit: QueueBoundaryPermit,
    },
    AdvanceNormally {
        receipt: QueueBoundaryReceipt,
    },
    Facts {
        receipt: QueueBoundaryReceipt,
    },
}

/// Facts after the original receiver's Full authority was replaced. No permit
/// or refreshed grant is carried across the session family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredQueueBoundaryFacts {
    pub version: u16,
    pub original_auth_session_id: Uuid,
    pub authority_retired: bool,
    pub requires_fresh_selection: bool,
    pub last_receipt: QueueBoundaryReceipt,
    /// Accepted old queue facts remain visible without making that old endpoint
    /// eligible or moving entries to the refreshed receiver automatically.
    pub queue: QueueSnapshot,
    pub load_effect_unknown: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement_request_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireQueueBoundary {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub original_auth_session_id: Uuid,
    /// None only when no target load was authorized for this boundary.
    pub execution_id: Option<Uuid>,
    pub expected: ReceiverFence,
    pub quiescence: RetiredExecutorQuiescence,
}
