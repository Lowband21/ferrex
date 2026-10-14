//! Factual reconciliation after a Full-session replacement. Never executable.
use super::CommandReceipt;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverCommand {
    /// Untrusted locator; the server proves the endpoint and refresh lineage.
    pub original_auth_session_id: Uuid,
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
}
