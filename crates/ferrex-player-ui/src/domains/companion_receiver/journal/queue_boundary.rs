//! Distinct immutable EOF and target-stage ledger in the existing bounded writer.
use super::*;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryRecord {
    pub submitted: StoredRequest<SubmitQueueBoundary>,
    pub normal_request_bytes: Vec<u8>,
    pub submit_dispatched: bool,
    pub receipt: Option<QueueBoundaryReceipt>,
    pub normal_delegated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_receipt: Option<NormalEofReceipt>,
    pub preparation: Option<StoredRequest<PrepareQueueBoundary>>,
    pub permit: Option<QueueBoundaryPermit>,
    pub target_executor_instance_id: Option<Uuid>,
    pub dispatch_sequence: Option<u64>,
    pub observation: Option<StoredRequest<ObservedCommand>>,
    pub failure: Option<StoredRequest<ReportFailure>>,
    pub retirement: Option<StoredRequest<RetireQueueBoundary>>,
    pub retirement_dispatched: bool,
    pub retired_facts: Option<RetiredQueueBoundaryFacts>,
    pub unknown: bool,
}
#[derive(Debug, Clone)]
pub enum BoundaryTransition {
    Submitted {
        request: StoredRequest<SubmitQueueBoundary>,
        normal_request_bytes: Vec<u8>,
    },
    SubmitDispatched(Uuid),
    Receipt(QueueBoundaryReceipt),
    NormalDelegated(Uuid),
    NormalAcknowledged {
        operation: Uuid,
        receipt: NormalEofReceipt,
    },
    AcceptedAcknowledged {
        operation: Uuid,
        receipt: NormalObservationReceipt,
    },
    Prepare {
        operation: Uuid,
        request: StoredRequest<PrepareQueueBoundary>,
    },
    Permit(QueueBoundaryPermit),
    Dispatch {
        operation: Uuid,
        execution: Uuid,
    },
    Observation {
        operation: Uuid,
        request: StoredRequest<ObservedCommand>,
    },
    Failure {
        operation: Uuid,
        request: StoredRequest<ReportFailure>,
    },
    Unknown(Uuid),
    RetirementPrepared {
        operation: Uuid,
        request: StoredRequest<RetireQueueBoundary>,
    },
    RetirementDispatched(Uuid),
    Retired(RetiredQueueBoundaryFacts),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NormalObservationReceipt {
    Ordinary {
        receipt: ferrex_core::domain::watch::OrdinaryViewingReceipt,
    },
    FiniteChannel {
        receipt: ferrex_core::api::types::channels::ChannelCommandReceipt,
    },
    PersonalChannel {
        receipt: ferrex_core::api::types::channels::ChannelCommandReceipt,
    },
}
pub type NormalEofReceipt = NormalObservationReceipt;
impl BoundaryRecord {
    pub fn target_runtime_known(&self) -> bool {
        self.permit.is_some()
            || self.receipt.as_ref().is_some_and(|r| {
                r.execution_id.is_some()
                    || matches!(
                        r.state,
                        QueueBoundaryState::Waiting
                            | QueueBoundaryState::Exhausted
                    )
            })
    }
    pub fn retirement_complete(&self) -> bool {
        self.retirement.as_ref().is_some_and(|request| {
            self.retired_facts.as_ref().is_some_and(|facts| {
                facts.retirement_request_id == Some(request.request.request_id)
                    && facts.witness_id
                        == Some(request.request.quiescence.witness_id)
            })
        })
    }
}
impl Snapshot {
    pub(crate) fn boundary_executor(
        &self,
        record: &BoundaryRecord,
    ) -> Option<&ExecutorRecord> {
        let (instance, generation) = if record.target_runtime_known() {
            (
                record.target_executor_instance_id?,
                record
                    .preparation
                    .as_ref()?
                    .request
                    .runtime
                    .fence
                    .local_generation,
            )
        } else {
            (
                record
                    .submitted
                    .request
                    .closed_executor
                    .executor_instance_id,
                record.submitted.request.snapshot.fence.local_generation,
            )
        };
        self.executor
            .as_ref()
            .filter(|e| e.instance_id == instance)
            .or_else(|| self.closed_executors.as_ref()?.get(&instance))
            .filter(|e| e.local_generation == generation)
    }
}
fn record(
    snapshot: &mut Snapshot,
    id: Uuid,
) -> Result<&mut BoundaryRecord, JournalError> {
    snapshot
        .boundaries
        .as_mut()
        .and_then(|records| records.get_mut(&id))
        .ok_or(JournalError::Invalid)
}
pub(super) fn exact_normal_bytes(
    eof: &IdentifiedObservation,
    bytes: &[u8],
) -> Result<(), JournalError> {
    let agrees = match eof {
        IdentifiedObservation::Ordinary { request } => {
            serde_json::from_slice(bytes).ok().as_ref() == Some(request)
        }
        IdentifiedObservation::FiniteChannel { request } => {
            serde_json::from_slice(bytes).ok().as_ref() == Some(request)
        }
        IdentifiedObservation::PersonalChannel { request } => {
            serde_json::from_slice(bytes).ok().as_ref() == Some(request)
        }
    };
    if !agrees {
        return Err(JournalError::Invalid);
    }
    Ok(())
}
pub(super) fn apply_boundary(
    snapshot: &mut Snapshot,
    transition: BoundaryTransition,
) -> Result<(), JournalError> {
    match transition {
        BoundaryTransition::Submitted {
            request,
            normal_request_bytes,
        } => {
            validate_bytes(&request)?;
            exact_normal_bytes(&request.request.eof, &normal_request_bytes)?;
            let r = &request.request;
            let proof = &r.closed_executor;
            let source = snapshot
                .executor
                .as_ref()
                .filter(|e| e.instance_id == proof.executor_instance_id)
                .or_else(|| {
                    snapshot
                        .closed_executors
                        .as_ref()?
                        .get(&proof.executor_instance_id)
                })
                .ok_or(JournalError::Conflict)?;
            if r.version != 1
                || r.operation_id.get_version_num() != 7
                || r.snapshot.version != 1
                || Some(r.expected.fence.incarnation)
                    != snapshot.scope.incarnation
                || r.expected.fence != r.snapshot.fence
                || !reaches_expected(&r.snapshot, r.expected.snapshot_sequence)
                || r.snapshot.state != RuntimeState::Ended
                || r.snapshot.context.is_none()
                || r.snapshot.position.is_none()
                || r.expected.context != r.snapshot.context
                || r.expires_at <= r.issued_at
                || r.expires_at - r.issued_at > chrono::Duration::seconds(30)
                || proof.witness_id.get_version_num() != 7
                || proof.dispatch_barrier != proof.drained_through
                || source.closed_at != Some(proof.dispatch_barrier)
                || source.dispatch_sequence != proof.dispatch_barrier
                || source.local_generation != r.snapshot.fence.local_generation
                || snapshot.records.contains_key(&r.operation_id)
            {
                return Err(JournalError::Conflict);
            }
            if snapshot.record_count() >= MAX_RECORDS {
                return Err(JournalError::Capacity);
            }
            let id = r.operation_id;
            let records = snapshot.boundaries.get_or_insert_with(BTreeMap::new);
            if records.contains_key(&id) {
                return Err(JournalError::Conflict);
            }
            records.insert(
                id,
                BoundaryRecord {
                    submitted: request,
                    normal_request_bytes,
                    submit_dispatched: false,
                    receipt: None,
                    normal_delegated: false,
                    normal_receipt: None,
                    preparation: None,
                    permit: None,
                    target_executor_instance_id: None,
                    dispatch_sequence: None,
                    observation: None,
                    failure: None,
                    retirement: None,
                    retirement_dispatched: false,
                    retired_facts: None,
                    unknown: false,
                },
            );
        }
        BoundaryTransition::SubmitDispatched(id) => {
            let r = record(snapshot, id)?;
            if r.submit_dispatched {
                return Err(JournalError::Conflict);
            }
            r.submit_dispatched = true;
        }
        BoundaryTransition::Receipt(receipt) => {
            let r = record(snapshot, receipt.operation_id)?;
            if !r.submit_dispatched
                || receipt.version != 1
                || receipt.sequence == 0
                || receipt.sequence > i64::MAX as u64
                || receipt.expected != r.submitted.request.expected
                || r.receipt.as_ref().is_some_and(|old| {
                    old.sequence > receipt.sequence
                        || old.sequence == receipt.sequence && *old != receipt
                        || old.choice != receipt.choice
                        || old.eof_accepted && !receipt.eof_accepted
                        || old.target_failed_before_effect.is_some()
                            && old.target_failed_before_effect
                                != receipt.target_failed_before_effect
                })
                || r.permit.as_ref().is_some_and(|p| {
                    receipt.execution_id != Some(p.execution_id)
                })
                || r.observation.as_ref().is_some_and(|o| {
                    receipt.state == QueueBoundaryState::Started
                        && receipt.observed.as_ref() != Some(&o.request.effect)
                })
                || receipt.target_failed_before_effect.as_ref().is_some_and(
                    |fact| {
                        Some(fact.execution_id) != receipt.execution_id
                            || r.preparation.as_ref().is_none_or(|p| {
                                p.request.runtime.fence != fact.expected
                            })
                            || matches!(
                                receipt.observed,
                                Some(ObservedEffect::Started { .. })
                            )
                    },
                )
            {
                return Err(JournalError::Conflict);
            }
            r.receipt = Some(receipt);
        }
        BoundaryTransition::NormalDelegated(id) => {
            let r = record(snapshot, id)?;
            if r.normal_delegated
                || r.unknown
                || r.preparation.is_some()
                || r.permit.is_some()
                || r.receipt.as_ref().is_none_or(|receipt| {
                    receipt.state != QueueBoundaryState::NormalAdvanceSelected
                        || receipt.eof_accepted
                        || !matches!(
                            receipt.choice,
                            QueueBoundaryChoice::AdvanceNormally
                        )
                        || receipt.execution_id.is_some()
                })
            {
                return Err(JournalError::Conflict);
            }
            r.normal_delegated = true;
        }
        BoundaryTransition::NormalAcknowledged { operation, receipt } => {
            let r = record(snapshot, operation)?;
            let valid =
                normal_receipt_matches(&r.submitted.request.eof, &receipt);
            if !r.normal_delegated
                || !valid
                || r.normal_receipt.as_ref().is_some_and(|old| old != &receipt)
            {
                return Err(JournalError::Conflict);
            }
            r.normal_receipt = Some(receipt);
        }
        BoundaryTransition::AcceptedAcknowledged { operation, receipt } => {
            let r = record(snapshot, operation)?;
            if r.normal_delegated
                || r.receipt.as_ref().is_none_or(|r| {
                    !r.eof_accepted
                        || matches!(
                            r.choice,
                            QueueBoundaryChoice::AdvanceNormally
                        )
                })
                || !normal_receipt_matches(&r.submitted.request.eof, &receipt)
                || r.normal_receipt.as_ref().is_some_and(|old| old != &receipt)
            {
                return Err(JournalError::Conflict);
            }
            r.normal_receipt = Some(receipt);
        }
        BoundaryTransition::Prepare { operation, request } => {
            validate_bytes(&request)?;
            let instance = snapshot
                .executor
                .as_ref()
                .filter(|e| {
                    e.closed_at.is_none()
                        && e.local_generation
                            == request.request.runtime.fence.local_generation
                })
                .ok_or(JournalError::Conflict)?
                .instance_id;
            let r = record(snapshot, operation)?;
            let source = &r.submitted.request.snapshot;
            let runtime = &request.request.runtime;
            if r.preparation.is_some()
                || r.permit.is_some()
                || r.unknown
                || r.normal_delegated
                || r.normal_receipt.is_none()
                || request.request.version != 1
                || request.request.request_id.get_version_num() != 7
                || r.receipt.as_ref().is_none_or(|receipt| {
                    receipt.state != QueueBoundaryState::Selected
                        || !receipt.eof_accepted
                })
                || runtime.fence.incarnation != source.fence.incarnation
                || runtime.fence.control_epoch != source.fence.control_epoch
                || runtime.fence.local_generation
                    <= source.fence.local_generation
                || !observed_after(runtime, source)
                || runtime.context.is_some()
                || runtime.position.is_some()
                || runtime.state != RuntimeState::Idle
                || instance
                    == r.submitted.request.closed_executor.executor_instance_id
            {
                return Err(JournalError::Conflict);
            }
            r.preparation = Some(request);
            r.target_executor_instance_id = Some(instance);
        }
        BoundaryTransition::Permit(permit) => {
            let r = record(snapshot, permit.operation_id)?;
            if r.permit.is_some()
                || r.unknown
                || permit.execution_id.is_nil()
                || r.preparation.as_ref().is_none_or(|p| {
                    p.request.runtime.expected() != permit.expected
                })
                || r.receipt.as_ref().is_none_or(|receipt| {
                    receipt.state != QueueBoundaryState::LoadAuthorized
                        || receipt.execution_id != Some(permit.execution_id)
                })
            {
                return Err(JournalError::Conflict);
            }
            r.permit = Some(permit);
        }
        BoundaryTransition::Dispatch {
            operation,
            execution,
        } => {
            let executor =
                snapshot.executor.as_ref().ok_or(JournalError::Conflict)?;
            let instance = executor.instance_id;
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .filter(|s| *s <= i64::MAX as u64)
                .ok_or(JournalError::Capacity)?;
            if executor.closed_at.is_some() {
                return Err(JournalError::Conflict);
            }
            let r = record(snapshot, operation)?;
            if r.dispatch_sequence.is_some()
                || r.unknown
                || r.target_executor_instance_id != Some(instance)
                || r.permit
                    .as_ref()
                    .is_none_or(|p| p.execution_id != execution)
            {
                return Err(JournalError::Conflict);
            }
            r.dispatch_sequence = Some(sequence);
            snapshot.executor.as_mut().unwrap().dispatch_sequence = sequence;
        }
        BoundaryTransition::Observation { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.observation.is_some()
                || r.dispatch_sequence.is_none()
                || r.permit.as_ref().is_none_or(|p| {
                    p.execution_id != request.request.execution_id
                        || request.request.snapshot.fence != p.expected.fence
                        || request.request.snapshot.context
                            != Some(p.prepared.context())
                })
                || !matches!(&request.request.effect,ObservedEffect::Started {context,..} if Some(context)==request.request.snapshot.context.as_ref())
                || request.request.progress.is_some()
            {
                return Err(JournalError::Conflict);
            }
            r.observation = Some(request);
        }
        BoundaryTransition::Failure { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.failure.is_some()
                || r.permit.as_ref().is_none_or(|p| {
                    p.execution_id != request.request.execution_id
                })
            {
                return Err(JournalError::Conflict);
            }
            r.failure = Some(request);
        }
        BoundaryTransition::Unknown(id) => record(snapshot, id)?.unknown = true,
        BoundaryTransition::RetirementPrepared { operation, request } => {
            validate_bytes(&request)?;
            let r = snapshot
                .boundaries
                .as_ref()
                .and_then(|records| records.get(&operation))
                .ok_or(JournalError::Invalid)?;
            let original = snapshot
                .boundary_executor(r)
                .ok_or(JournalError::Conflict)?;
            let q = &request.request.quiescence;
            let fence = if r.target_runtime_known() {
                &r.preparation
                    .as_ref()
                    .ok_or(JournalError::Conflict)?
                    .request
                    .runtime
                    .fence
            } else {
                &r.submitted.request.snapshot.fence
            };
            if r.retirement.is_some()
                || request.request.version != 1
                || request.request.request_id.get_version_num() != 7
                || request.request.original_auth_session_id
                    != snapshot.scope.auth_session_id
                || request.request.expected != *fence
                || request.request.execution_id
                    != r.receipt
                        .as_ref()
                        .and_then(|receipt| receipt.execution_id)
                || q.executor_instance_id != original.instance_id
                || original.closed_at != Some(q.dispatch_barrier)
                || original.dispatch_sequence != q.dispatch_barrier
                || q.dispatch_barrier != q.drained_through
                || q.witness_id.get_version_num() != 7
                || r.receipt
                    .as_ref()
                    .is_some_and(|receipt| receipt.execution_id.is_some())
                    && (q.executor_instance_id
                        == r.submitted
                            .request
                            .closed_executor
                            .executor_instance_id
                        || q.witness_id
                            == r.submitted.request.closed_executor.witness_id)
            {
                return Err(JournalError::Conflict);
            }
            record(snapshot, operation)?.retirement = Some(request);
        }
        BoundaryTransition::RetirementDispatched(id) => {
            let r = record(snapshot, id)?;
            if r.retirement.is_none() || r.retirement_dispatched {
                return Err(JournalError::Conflict);
            }
            r.retirement_dispatched = true;
        }
        BoundaryTransition::Retired(facts) => {
            if facts.version != 1
                || facts.original_auth_session_id
                    != snapshot.scope.auth_session_id
                || !facts.authority_retired
                || !facts.requires_fresh_selection
            {
                return Err(JournalError::Conflict);
            }
            let id = facts.last_receipt.operation_id;
            let r = snapshot
                .boundaries
                .as_ref()
                .and_then(|records| records.get(&id))
                .ok_or(JournalError::Invalid)?;
            if r.retirement.as_ref().is_some_and(|request| {
                match (facts.retirement_request_id, facts.witness_id) {
                    (None, None) => false,
                    (Some(id), Some(witness)) => {
                        id != request.request.request_id
                            || witness != request.request.quiescence.witness_id
                    }
                    _ => true,
                }
            }) || r.retired_facts.as_ref().is_some_and(|old| {
                old.retirement_request_id.is_some()
                    && old.retirement_request_id != facts.retirement_request_id
                    || old.witness_id.is_some()
                        && old.witness_id != facts.witness_id
            }) {
                return Err(JournalError::Conflict);
            }
            apply_boundary(
                snapshot,
                BoundaryTransition::Receipt(facts.last_receipt.clone()),
            )?;
            record(snapshot, id)?.retired_facts = Some(facts);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;

pub(super) fn normal_receipt_matches(
    observation: &IdentifiedObservation,
    receipt: &NormalEofReceipt,
) -> bool {
    match (observation, receipt) {
        (
            IdentifiedObservation::Ordinary { request },
            NormalEofReceipt::Ordinary { receipt },
        ) => {
            receipt.command_id == request.command_id
                && receipt.viewing_id == request.binding.viewing_id
                && receipt.accepted_event_sequence == request.event_sequence
                && receipt.viewing_revision > request.expected_viewing_revision
                && (receipt.playback_closed == (request.terminal != ferrex_core::domain::watch::OrdinaryViewingTerminal::Heartbeat))
        }
        (
            IdentifiedObservation::FiniteChannel { request },
            NormalEofReceipt::FiniteChannel { receipt },
        ) => {
            receipt.command_id == request.command_id
                && receipt.mode_revision >= request.expected_mode_revision
                && request.expected_session_revision.is_none_or(|old| {
                    receipt.session_revision.is_some_and(|new| new > old || new==old && matches!(request.command,ferrex_core::api::types::channels::ChannelCommand::Checkpoint {..}))
                })
        }
        (
            IdentifiedObservation::PersonalChannel { request },
            NormalEofReceipt::PersonalChannel { receipt },
        ) => {
            receipt.command_id == request.command_id
                && receipt.mode_revision >= request.expected_mode_revision
                && request.expected_session_revision.is_none_or(|old| {
                    receipt.session_revision.is_some_and(|new| new > old || new==old && matches!(request.command,ferrex_core::api::types::channels::PersonalChannelCommand::Checkpoint {..}))
                })
        }
        _ => false,
    }
}
