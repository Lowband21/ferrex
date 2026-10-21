//! Explicit paired execution; every read/retry is factual.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferEndpoint {
    pub grant_id: Uuid,
    pub grant_revision: u64,
    pub expected: ExpectedPlayback,
    pub expected_queue_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitTransfer {
    pub version: u16,
    pub operation_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub source: TransferEndpoint,
    pub destination: TransferEndpoint,
    /// A busy destination requires this explicit Now choice. Its displaced
    /// queue policy must be supported before the server admits that case.
    pub destination_placement: Placement,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Accepted,
    SourcePauseAuthorized,
    SourcePauseUnknown,
    SourcePausedObserved,
    DestinationStartAuthorized,
    DestinationStartUnknown,
    DestinationStarted,
    Cancelled,
    Superseded,
    Expired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferReceipt {
    pub version: u16,
    pub operation_id: Uuid,
    pub destination_operation_id: Uuid,
    pub sequence: u64,
    pub accepted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub source_incarnation: Uuid,
    pub destination_incarnation: Uuid,
    pub source_queue_revision: u64,
    pub destination_queue_revision: u64,
    pub state: TransferState,
    pub ownership_committed: bool,
    /// Historical verification at explicit close. Applying retained intent
    /// still needs a fresh operation; this field never authorizes native work.
    pub source_ownership_verified_at_close: bool,
    pub source_execution_id: Option<Uuid>,
    pub source_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
    pub destination_execution_id: Option<Uuid>,
    pub observed: Option<ObservedEffect>,
    pub target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reliable: Option<ReliableTransferFacts>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizeTransferSource {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub snapshot: ReceiverSnapshot,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuiescedTransferSource {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub execution_id: Uuid,
    pub source_queue_revision: u64,
    pub snapshot: ReceiverSnapshot,
    pub closed_executor: RetiredExecutorQuiescence,
    /// Original normal Heartbeat / channel Checkpoint, never a terminal Stop.
    pub heartbeat: IdentifiedObservation,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareTransferDestination {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub runtime: ReceiverSnapshot,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferQuiescePermit {
    pub operation_id: Uuid,
    pub execution_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferDestinationPermit {
    pub operation_id: Uuid,
    pub destination_operation_id: Uuid,
    pub execution_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub prepared: PreparedPlayback,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reliable: Option<ReliableTransferFacts>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransferReply {
    Quiesce {
        receipt: TransferReceipt,
        permit: TransferQuiescePermit,
    },
    Prepare {
        receipt: TransferReceipt,
        permit: TransferDestinationPermit,
    },
    Facts {
        receipt: TransferReceipt,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferDelivery {
    pub endpoint_operation_id: Uuid,
    pub payload_digest: String,
    pub request: SubmitTransfer,
    pub receipt: TransferReceipt,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferEvent {
    pub sequence: u64,
    pub delivery: TransferDelivery,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferEventPage {
    pub events: Vec<TransferEvent>,
    pub next_sequence: u64,
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferEndpointRole {
    Controller,
    Source,
    Destination,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireTransferEndpoint {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub original_auth_session_id: Uuid,
    pub execution_id: Option<Uuid>,
    pub expected: ReceiverFence,
    pub quiescence: RetiredExecutorQuiescence,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredTransferFacts {
    pub version: u16,
    pub original_auth_session_id: Uuid,
    pub endpoint: TransferEndpointRole,
    pub authority_retired: bool,
    pub requires_fresh_selection: bool,
    pub receipt: TransferReceipt,
    pub source_queue: QueueSnapshot,
    pub destination_queue: QueueSnapshot,
    pub source_pause_effect_unknown: bool,
    pub destination_load_effect_unknown: bool,
    pub source_retirement_witness_id: Option<Uuid>,
    pub destination_retirement_witness_id: Option<Uuid>,
}

/// New explicit destination intent after its original positive unused transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitTransferRecovery {
    pub command: SubmitCommand,
    pub origin_operation_id: Uuid,
    pub expected_origin_sequence: u64,
    pub expected_queue_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_queue_revision: Option<u64>,
}

/// Same explicit recovery envelope, with a positively unused Resume/Next/Skip
/// command as origin rather than a paired transfer. Uses /playback-recoveries.
pub type SubmitPlaybackRecovery = SubmitTransferRecovery;
