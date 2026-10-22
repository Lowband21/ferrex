//! Preserve both source and target authority for one selected operation.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplacementRequest {
    Ordinary(StoredRequest<AuthorizeOrdinaryReplacement>),
    Channel(StoredRequest<AuthorizeChannelSourceReplacement>),
    Next(StoredRequest<AuthorizeChannelNext>),
}
impl ReplacementRequest {
    pub fn source(&self) -> &ReceiverSnapshot {
        match self {
            Self::Ordinary(r) => &r.request.source_snapshot,
            Self::Channel(r) => &r.request.source_snapshot,
            Self::Next(r) => &r.request.source_snapshot,
        }
    }
    pub fn runtime(&self) -> &ReceiverSnapshot {
        match self {
            Self::Ordinary(r) => &r.request.runtime,
            Self::Channel(r) => &r.request.runtime,
            Self::Next(r) => &r.request.runtime,
        }
    }
    pub fn source_execution(&self) -> Uuid {
        match self {
            Self::Ordinary(r) => r.request.source_execution_id,
            Self::Channel(r) => r.request.source_execution_id,
            Self::Next(r) => r.request.source_execution_id,
        }
    }
    pub fn quiescence(&self) -> &RetiredExecutorQuiescence {
        match self {
            Self::Ordinary(r) => &r.request.closed_executor,
            Self::Channel(r) => &r.request.closed_executor,
            Self::Next(r) => &r.request.closed_executor,
        }
    }
    pub fn observation(&self) -> &IdentifiedObservation {
        match self {
            Self::Ordinary(r) => &r.request.stopped,
            Self::Channel(r) => &r.request.checkpoint,
            Self::Next(r) => &r.request.observation,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementRecord {
    pub request: ReplacementRequest,
    pub normal_request_bytes: Vec<u8>,
    pub target_executor_instance_id: Uuid,
    pub permit: Option<ExecutionPermit>,
    pub dispatch_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_receipt: Option<NormalEofReceipt>,
}
#[derive(Debug, Clone)]
pub enum ReplacementTransition {
    NormalAcknowledged {
        operation: Uuid,
        receipt: NormalEofReceipt,
    },
    Prepared {
        operation: Uuid,
        request: ReplacementRequest,
        normal_request_bytes: Vec<u8>,
    },
    Permit(ExecutionPermit),
    Dispatch {
        operation: Uuid,
        execution: Uuid,
    },
}
impl Record {
    /// A canonical no-load result closes a source transaction without creating
    /// target execution. Busy results retain the original source execution ID.
    pub fn admits_channel_no_load(&self, receipt: &CommandReceipt) -> bool {
        if receipt.execution != Execution::Observed
            || receipt.observed.is_some()
        {
            return false;
        }
        match self.replacement.as_ref() {
            Some(replacement) => {
                replacement.permit.is_none()
                    && replacement.dispatch_sequence.is_none()
                    && self.observation.is_none()
                    && self.permit.as_ref().is_some_and(|source| {
                        source.prepared.is_none()
                            && source.execution_id
                                == replacement.request.source_execution()
                            && receipt.execution_id == Some(source.execution_id)
                            && source.expected == self.delivery.receipt.expected
                            && source.action == self.delivery.receipt.action
                    })
            }
            None => {
                self.delivery.receipt.expected.context.is_none()
                    && self.permit.is_none()
                    && !self.dispatch_started
                    && receipt.execution_id.is_none()
            }
        }
    }
    pub fn channel_no_load_known(&self) -> bool {
        let no_load = |outcome| {
            matches!(
                outcome,
                Some(
                    ChannelStartOutcome::Waiting
                        | ChannelStartOutcome::Exhausted
                        | ChannelStartOutcome::NeedsAttention
                )
            )
        };
        self.channel_facts.as_ref().is_some_and(|facts| matches!(facts,
            ChannelStartReply::Facts { receipt, outcome, .. } if no_load(*outcome) && self.admits_channel_no_load(receipt)))
            || self.retired_facts.as_ref().is_some_and(|facts| no_load(facts.channel_start_outcome) && self.admits_channel_no_load(&facts.last_receipt))
    }
    pub fn effect_permit(&self) -> Option<&ExecutionPermit> {
        self.replacement
            .as_ref()
            .and_then(|r| r.permit.as_ref())
            .or(self.permit.as_ref())
    }
    pub fn replacement_target_known(&self) -> bool {
        self.replacement.as_ref().is_some_and(|r| {
            r.permit.is_some()
                || self.channel_no_load_known()
                || self
                    .receipt
                    .iter()
                    .chain(self.retired_facts.iter().map(|f| &f.last_receipt))
                    .chain(self.retirement.iter().filter_map(|r| {
                        r.response.as_ref().map(|f| &f.receipt)
                    }))
                    .any(|fact| {
                        fact.execution_id.is_some_and(|id| {
                            id != r.request.source_execution()
                        }) || fact.execution == Execution::Observed
                            && fact.execution_id.is_none()
                    })
                || matches!(
                    self.channel_facts,
                    Some(ChannelStartReply::Facts {
                        outcome: Some(
                            ChannelStartOutcome::Waiting
                                | ChannelStartOutcome::Exhausted
                                | ChannelStartOutcome::NeedsAttention
                        ),
                        ..
                    })
                )
        })
    }
    pub fn retirement_fence(&self) -> Option<ReceiverFence> {
        if self.channel_no_load_known() {
            return None;
        }
        if self.replacement_target_known() {
            Some(self.replacement.as_ref()?.request.runtime().fence.clone())
        } else {
            Some(self.authorization.as_ref()?.request.snapshot.fence.clone())
        }
    }
    pub fn retirement_execution(&self) -> Option<Uuid> {
        if self.channel_no_load_known() {
            return None;
        }
        if self.replacement_target_known() {
            self.replacement
                .as_ref()?
                .permit
                .as_ref()
                .map(|p| p.execution_id)
                .or_else(|| self.receipt.as_ref()?.execution_id)
                .or_else(|| {
                    self.retired_facts.as_ref()?.last_receipt.execution_id
                })
        } else {
            self.permit.as_ref().map(|p| p.execution_id).or_else(|| {
                self.retired_facts.as_ref()?.last_receipt.execution_id
            })
        }
    }
}
pub(super) fn apply_replacement(
    snapshot: &mut Snapshot,
    t: ReplacementTransition,
) -> Result<(), JournalError> {
    match t {
        ReplacementTransition::NormalAcknowledged { operation, receipt } => {
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            if !record.replacement_target_known() {
                return Err(JournalError::Conflict);
            }
            let replacement =
                record.replacement.as_mut().ok_or(JournalError::Conflict)?;
            if !super::queue_boundary::normal_receipt_matches(
                replacement.request.observation(),
                &receipt,
            ) || replacement
                .normal_receipt
                .as_ref()
                .is_some_and(|old| old != &receipt)
            {
                return Err(JournalError::Conflict);
            }
            replacement.normal_receipt = Some(receipt);
        }
        ReplacementTransition::Prepared {
            operation,
            request,
            normal_request_bytes,
        } => {
            match &request {
                ReplacementRequest::Ordinary(r) => validate_bytes(r)?,
                ReplacementRequest::Channel(r) => validate_bytes(r)?,
                ReplacementRequest::Next(r) => validate_bytes(r)?,
            }
            let normal_matches = match request.observation() {
                IdentifiedObservation::Ordinary { request } => serde_json::from_slice::<ferrex_core::domain::watch::OrdinaryViewingObservationRequest>(&normal_request_bytes).is_ok_and(|v| v == *request),
                IdentifiedObservation::FiniteChannel { request } => serde_json::from_slice::<ferrex_core::api::types::channels::ChannelCommandRequest>(&normal_request_bytes).is_ok_and(|v| v == *request),
                IdentifiedObservation::PersonalChannel { request } => serde_json::from_slice::<ferrex_core::api::types::channels::PersonalChannelCommandRequest>(&normal_request_bytes).is_ok_and(|v| v == *request),
            };
            let record = snapshot
                .records
                .get(&operation)
                .ok_or(JournalError::Invalid)?;
            let permit =
                record.permit.as_ref().ok_or(JournalError::Conflict)?;
            let source = snapshot
                .original_executor(record)
                .ok_or(JournalError::Conflict)?;
            let q = request.quiescence();
            let runtime = request.runtime();
            let target =
                snapshot.executor.as_ref().ok_or(JournalError::Conflict)?;
            if record.replacement.is_some()
                || record.unknown
                || !record.dispatch_started
                || permit.prepared.is_some()
                || request.source_execution() != permit.execution_id
                || !context_compatible(
                    permit.expected.context.as_ref(),
                    request.source().context.as_ref(),
                )
                || request.source().fence != permit.expected.fence
                || !advances_expected(
                    request.source(),
                    permit.expected.snapshot_sequence,
                )
                || !matches!(
                    request.source().state,
                    RuntimeState::Paused | RuntimeState::Ended
                )
                || request.source().position.is_none()
                || !normal_matches
                || normal_request_bytes.len() > 64 * 1024
                || source.instance_id != q.executor_instance_id
                || source.closed_at != Some(q.dispatch_barrier)
                || source.dispatch_sequence != q.dispatch_barrier
                || q.drained_through != q.dispatch_barrier
                || q.witness_id.get_version_num() != 7
                || runtime.fence.incarnation
                    != permit.expected.fence.incarnation
                || runtime.fence.control_epoch
                    != permit.expected.fence.control_epoch
                || runtime.fence.local_generation
                    <= request.source().fence.local_generation
                || !observed_after(runtime, request.source())
                || runtime.state != RuntimeState::Idle
                || runtime.context.is_some()
                || runtime.position.is_some()
                || target.closed_at.is_some()
                || target.local_generation != runtime.fence.local_generation
                || target.instance_id == source.instance_id
            {
                return Err(JournalError::Conflict);
            }
            let instance = target.instance_id;
            snapshot.records.get_mut(&operation).unwrap().replacement =
                Some(ReplacementRecord {
                    request,
                    normal_request_bytes,
                    target_executor_instance_id: instance,
                    permit: None,
                    dispatch_sequence: None,
                    normal_receipt: None,
                });
        }
        ReplacementTransition::Permit(permit) => {
            let record = snapshot
                .records
                .get_mut(&permit.operation_id)
                .ok_or(JournalError::Invalid)?;
            let replacement =
                record.replacement.as_mut().ok_or(JournalError::Conflict)?;
            if replacement.permit.is_some()
                || record.unknown
                || permit.execution_id.is_nil()
                || permit.execution_id == replacement.request.source_execution()
                || permit.prepared.is_none()
                || permit.action != record.delivery.receipt.action
                || permit.expected != replacement.request.runtime().expected()
            {
                return Err(JournalError::Conflict);
            }
            replacement.permit = Some(permit);
        }
        ReplacementTransition::Dispatch {
            operation,
            execution,
        } => {
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            let replacement =
                record.replacement.as_mut().ok_or(JournalError::Conflict)?;
            let target =
                snapshot.executor.as_mut().ok_or(JournalError::Conflict)?;
            if record.unknown
                || replacement.dispatch_sequence.is_some()
                || replacement
                    .permit
                    .as_ref()
                    .is_none_or(|p| p.execution_id != execution)
                || target.instance_id != replacement.target_executor_instance_id
                || target.closed_at.is_some()
            {
                return Err(JournalError::Conflict);
            }
            let next = target
                .dispatch_sequence
                .checked_add(1)
                .filter(|v| *v <= i64::MAX as u64)
                .ok_or(JournalError::Capacity)?;
            replacement.dispatch_sequence = Some(next);
            target.dispatch_sequence = next;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
