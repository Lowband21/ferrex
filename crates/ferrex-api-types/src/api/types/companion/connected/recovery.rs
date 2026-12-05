//! Factual reconciliation after a Full-session replacement. Never executable.
use super::{
    ChannelStartOutcome, CommandReceipt, ReceiverFence,
    ReplacementTargetBeforeEffect,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverCommand {
    /// Untrusted locator; the server proves the endpoint and refresh lineage.
    pub original_auth_session_id: Uuid,
}

/// Existing factual GET query. Version one explicitly opts into the persisted
/// canonical no-load outcome; omission retains the legacy response shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRetiredCommandFacts {
    pub original_auth_session_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_start_outcome_version: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveredEndpoint {
    Controller,
    Receiver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredCommandFacts {
    pub version: u16,
    pub original_auth_session_id: Uuid,
    pub endpoint: RecoveredEndpoint,
    /// Always true. The original session cannot execute or authorize again.
    pub authority_retired: bool,
    /// Always true. No grant or target eligibility is carried across refresh.
    pub requires_fresh_selection: bool,
    /// The last persisted receipt, possibly predating retirement. A historical
    /// Authorized receipt is evidence of uncertainty, never an execution permit.
    pub last_receipt: CommandReceipt,
    /// False only for a persisted Observed or positively FailedBeforeEffect fact.
    pub effect_unknown: bool,
    /// Independent target-stage evidence; aggregate uncertainty/retirement
    /// does not erase this positively known no-load fact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
    /// Only explicit query version one exposes the original persisted Waiting,
    /// Exhausted or NeedsAttention fact. Never Prepared or load authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_start_outcome: Option<ChannelStartOutcome>,
}

/// Constructed by a cooperating receiver only after its original durable
/// dispatcher and actual native executor have both positively joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredExecutorQuiescence {
    pub witness_id: Uuid,
    pub executor_instance_id: Uuid,
    pub dispatch_barrier: u64,
    pub drained_through: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireReceiverCommand {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub original_auth_session_id: Uuid,
    pub execution_id: Uuid,
    pub expected: ReceiverFence,
    pub quiescence: RetiredExecutorQuiescence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredReceiverFacts {
    pub version: u16,
    pub operation_id: Uuid,
    pub request_id: Uuid,
    pub witness_id: Uuid,
    pub authority_retired: bool,
    pub requires_fresh_selection: bool,
    pub effect_unknown: bool,
    pub receipt: CommandReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_failed_before_effect: Option<ReplacementTargetBeforeEffect>,
}
