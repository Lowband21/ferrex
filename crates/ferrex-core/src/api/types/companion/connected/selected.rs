//! Positive source closure before a busy ordinary selected start.
use super::*;

/// Positive outcome for the target execution only. The source may already be
/// closed, so this does not certify that the whole replacement had no effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacementTargetBeforeEffect {
    pub execution_id: Uuid,
    pub expected: ReceiverFence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizeOrdinaryReplacement {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub source_execution_id: Uuid,
    pub source_snapshot: ReceiverSnapshot,
    pub closed_executor: RetiredExecutorQuiescence,
    /// The original normal reporter Stop, including its actual last sample.
    pub stopped: IdentifiedObservation,
    /// Actual newly allocated empty runtime; it has not loaded the target.
    pub runtime: ReceiverSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OrdinaryReplacementReply {
    Prepare {
        receipt: CommandReceipt,
        permit: ExecutionPermit,
    },
    /// Exact retry has facts only, even when the first permit response was lost.
    Facts {
        receipt: CommandReceipt,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelStartOutcome {
    Prepared,
    Waiting,
    Exhausted,
    NeedsAttention,
}

/// A canonical no-load result and a factual retry never authorize native work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChannelStartReply {
    Prepare {
        receipt: CommandReceipt,
        permit: ExecutionPermit,
    },
    Facts {
        receipt: CommandReceipt,
        outcome: Option<ChannelStartOutcome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
    },
}

/// Fresh explicit intent to resume the same channel item after a positively
/// unused original issuance. No old execution can be reauthorized by this body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitChannelRecovery {
    pub command: SubmitCommand,
    pub origin_operation_id: Uuid,
    pub expected_origin_sequence: u64,
    pub expected_queue_revision: u64,
}

/// Actual native closure of a channel source before a selected replacement.
/// Checkpoint is the original normal reporter request, never Exit/Stop/EOF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizeChannelSourceReplacement {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub source_execution_id: Uuid,
    pub expected_queue_revision: u64,
    pub source_snapshot: ReceiverSnapshot,
    pub closed_executor: RetiredExecutorQuiescence,
    pub checkpoint: IdentifiedObservation,
    pub runtime: ReceiverSnapshot,
}
