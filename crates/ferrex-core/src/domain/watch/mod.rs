//! Watch-state domain logic for tracking per-user media progress.
//!
//! The wire types live in `ferrex-api-types` and are re-exported here. The
//! server assertions below stay crate-private: only core's ledger and
//! companion code may build them.

pub use ferrex_api_types::domain::watch::*;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Server assertion backed by the original executor's positive no-dispatch
/// proof. Missing observations, retirement and quiescence are not that proof.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OrdinaryStartDispatchEvidence {
    NoDispatchProven,
    EffectUnknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CancelUnobservedOrdinaryViewingRequest {
    pub command_id: Uuid,
    pub start_command_id: Uuid,
    pub device_id: Uuid,
    pub binding: OrdinaryViewingBinding,
    pub initial_viewing_revision: u64,
    pub dispatch_evidence: OrdinaryStartDispatchEvidence,
}

/// Retained cancellation fact, without a ticket, binding or prepared load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CancelUnobservedOrdinaryViewingReceipt {
    pub command_id: Uuid,
    pub start_command_id: Uuid,
    pub viewing_id: Uuid,
    pub device_id: Uuid,
    pub delivery_id: Uuid,
    pub server_generation: u64,
    pub delivery_revision: u64,
    pub closed_viewing_revision: u64,
}
