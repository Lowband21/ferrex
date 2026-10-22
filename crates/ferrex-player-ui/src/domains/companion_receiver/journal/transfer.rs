//! Paired operation facts remain in their original endpoint role and scope.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_preflight: Option<TransferPreflightDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_dispatch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_return: Option<StoredRequest<RestoreTransferSource>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_return_permit: Option<TransferSourceReturnPermit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_return_executor: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_return_dispatch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_return_observation: Option<StoredRequest<ObservedCommand>>,
    pub delivery: TransferDelivery,
    pub role: TransferEndpointRole,
    pub receipt: TransferReceipt,
    pub delivered: bool,
    pub endpoint_executor_instance_id: Option<Uuid>,
    pub source_authorization: Option<StoredRequest<AuthorizeTransferSource>>,
    pub source_permit: Option<TransferQuiescePermit>,
    pub source_dispatch_sequence: Option<u64>,
    pub source_quiesced: Option<StoredRequest<QuiescedTransferSource>>,
    pub normal_request_bytes: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_receipt: Option<NormalObservationReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_readiness: Option<StoredRequest<ReadyTransferDestination>>,
    pub destination_preparation:
        Option<StoredRequest<PrepareTransferDestination>>,
    pub destination_permit: Option<TransferDestinationPermit>,
    pub target_executor_instance_id: Option<Uuid>,
    pub destination_dispatch_sequence: Option<u64>,
    pub observation: Option<StoredRequest<ObservedCommand>>,
    pub failure: Option<StoredRequest<ReportFailure>>,
    pub retirement: Option<StoredRequest<RetireTransferEndpoint>>,
    pub retirement_dispatched: bool,
    pub retired_facts: Option<RetiredTransferFacts>,
    pub unknown: bool,
}
#[derive(Debug, Clone)]
pub enum TransferTransition {
    ReplacementPreflight {
        operation: Uuid,
        descriptor: TransferPreflightDescriptor,
    },
    ReplacementDispatch(Uuid),
    DestinationAcknowledged {
        operation: Uuid,
        receipt: NormalObservationReceipt,
    },
    SourceReturnPrepared {
        operation: Uuid,
        request: StoredRequest<RestoreTransferSource>,
    },
    SourceReturnPermit(TransferSourceReturnPermit),
    SourceReturnDispatch(Uuid),
    SourceReturnObservation {
        operation: Uuid,
        request: StoredRequest<ObservedCommand>,
    },
    DestinationReadiness {
        operation: Uuid,
        request: StoredRequest<ReadyTransferDestination>,
        normal_request_bytes: Option<Vec<u8>>,
    },
    SourceAcknowledged {
        operation: Uuid,
        receipt: NormalObservationReceipt,
    },
    Received(TransferEventPage),
    Delivered(Uuid),
    Bound {
        operation: Uuid,
        executor: Uuid,
    },
    SourceAuthorization {
        operation: Uuid,
        request: StoredRequest<AuthorizeTransferSource>,
    },
    SourcePermit(TransferQuiescePermit),
    SourceDispatch(Uuid),
    SourceQuiesced {
        operation: Uuid,
        request: StoredRequest<QuiescedTransferSource>,
        normal_request_bytes: Vec<u8>,
    },
    DestinationPreparation {
        operation: Uuid,
        request: StoredRequest<PrepareTransferDestination>,
    },
    DestinationPermit(TransferDestinationPermit),
    DestinationDispatch(Uuid),
    Observation {
        operation: Uuid,
        request: StoredRequest<ObservedCommand>,
    },
    Failure {
        operation: Uuid,
        request: StoredRequest<ReportFailure>,
    },
    Receipt(TransferReceipt),
    Unknown(Uuid),
    RetirementPrepared {
        operation: Uuid,
        request: StoredRequest<RetireTransferEndpoint>,
    },
    RetirementDispatched(Uuid),
    Retired(RetiredTransferFacts),
}
impl TransferRecord {
    pub fn target_runtime_known(&self) -> bool {
        self.destination_permit.is_some()
            || self.receipt.destination_execution_id.is_some()
            || self
                .retired_facts
                .as_ref()
                .is_some_and(|f| f.receipt.destination_execution_id.is_some())
    }
    pub fn endpoint_expected(&self) -> Option<ExpectedPlayback> {
        if let Some(permit) = &self.source_return_permit {
            return Some(permit.expected.clone());
        }
        match self.role {
            TransferEndpointRole::Source => {
                Some(self.source_authorization.as_ref().map_or_else(
                    || self.delivery.request.source.expected.clone(),
                    |r| r.request.snapshot.expected(),
                ))
            }
            TransferEndpointRole::Destination
                if self.target_runtime_known() =>
            {
                Some(
                    self.destination_preparation
                        .as_ref()?
                        .request
                        .runtime
                        .expected(),
                )
            }
            TransferEndpointRole::Destination => {
                Some(self.delivery.request.destination.expected.clone())
            }
            TransferEndpointRole::Controller => None,
        }
    }
    pub fn endpoint_execution(&self) -> Option<Uuid> {
        if let Some(permit) = &self.source_return_permit {
            return Some(permit.execution_id);
        }
        match self.role {
            TransferEndpointRole::Source => self
                .source_permit
                .as_ref()
                .map(|p| p.execution_id)
                .or(self.receipt.source_execution_id),
            TransferEndpointRole::Destination => self
                .destination_permit
                .as_ref()
                .map(|p| p.execution_id)
                .or(self.receipt.destination_execution_id),
            TransferEndpointRole::Controller => None,
        }
    }
    pub fn retirement_complete(&self) -> bool {
        self.retirement.as_ref().is_some_and(|r| {
            self.retired_facts.as_ref().is_some_and(|f| {
                let witness = match self.role {
                    TransferEndpointRole::Source => {
                        f.source_retirement_witness_id
                    }
                    TransferEndpointRole::Destination => {
                        f.destination_retirement_witness_id
                    }
                    TransferEndpointRole::Controller => None,
                };
                witness == Some(r.request.quiescence.witness_id)
            })
        })
    }
}
impl Snapshot {
    pub fn transfer_executor(
        &self,
        record: &TransferRecord,
    ) -> Option<&ExecutorRecord> {
        let expected = record.endpoint_expected()?;
        let instance = if let Some(instance) = record.source_return_executor {
            instance
        } else if record.role == TransferEndpointRole::Destination
            && record.target_runtime_known()
        {
            record.target_executor_instance_id?
        } else {
            record.endpoint_executor_instance_id?
        };
        self.executor
            .as_ref()
            .filter(|e| e.instance_id == instance)
            .or_else(|| self.closed_executors.as_ref()?.get(&instance))
            .filter(|e| e.local_generation == expected.fence.local_generation)
    }
}
fn record(
    snapshot: &mut Snapshot,
    id: Uuid,
) -> Result<&mut TransferRecord, JournalError> {
    snapshot
        .transfers
        .as_mut()
        .and_then(|records| records.get_mut(&id))
        .ok_or(JournalError::Invalid)
}
fn positive_executor(
    snapshot: &Snapshot,
    q: &RetiredExecutorQuiescence,
    generation: u64,
) -> bool {
    snapshot
        .executor
        .as_ref()
        .filter(|e| e.instance_id == q.executor_instance_id)
        .or_else(|| {
            snapshot
                .closed_executors
                .as_ref()?
                .get(&q.executor_instance_id)
        })
        .is_some_and(|e| {
            e.local_generation == generation
                && e.closed_at == Some(q.dispatch_barrier)
                && e.dispatch_sequence == q.dispatch_barrier
                && q.drained_through == q.dispatch_barrier
                && q.witness_id.get_version_num() == 7
        })
}
pub(super) fn apply_transfer(
    snapshot: &mut Snapshot,
    t: TransferTransition,
) -> Result<(), JournalError> {
    match t {
        TransferTransition::ReplacementPreflight {
            operation,
            descriptor,
        } => {
            let r = record(snapshot, operation)?;
            if r.role != TransferEndpointRole::Destination
                || !r.delivered
                || r.delivery.request.version != RELIABLE_TRANSFER_VERSION
                || r.delivery.request.destination.expected.context.is_none()
                || r.replacement_preflight.is_some()
                || descriptor.operation_id != operation
                || descriptor.preparation_id.is_nil()
            {
                return Err(JournalError::Conflict);
            }
            r.replacement_preflight = Some(descriptor);
        }
        TransferTransition::ReplacementDispatch(operation) => {
            let executor = snapshot
                .executor
                .as_mut()
                .filter(|e| e.closed_at.is_none())
                .ok_or(JournalError::Conflict)?;
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .ok_or(JournalError::Capacity)?;
            let r = snapshot
                .transfers
                .as_mut()
                .and_then(|m| m.get_mut(&operation))
                .ok_or(JournalError::Invalid)?;
            if r.replacement_preflight.is_none()
                || r.replacement_dispatch.is_some()
                || r.endpoint_executor_instance_id != Some(executor.instance_id)
            {
                return Err(JournalError::Conflict);
            }
            r.replacement_dispatch = Some(sequence);
            executor.dispatch_sequence = sequence;
        }
        TransferTransition::DestinationAcknowledged { operation, receipt } => {
            let r = record(snapshot, operation)?;
            let replaced = r
                .destination_readiness
                .as_ref()
                .and_then(|s| s.request.replaced.as_ref())
                .ok_or(JournalError::Conflict)?;
            if !super::queue_boundary::normal_receipt_matches(
                &replaced.heartbeat,
                &receipt,
            ) {
                return Err(JournalError::Conflict);
            }
            r.normal_receipt = Some(receipt);
        }
        TransferTransition::SourceReturnPrepared { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.role != TransferEndpointRole::Source
                || r.source_return.is_some()
                || r.source_quiesced.is_none()
                || r.receipt.reliable.is_none()
                || request.request.expected_sequence != r.receipt.sequence
                || request.request.runtime.context.is_some()
                || request.request.runtime.state != RuntimeState::Idle
            {
                return Err(JournalError::Conflict);
            }
            r.source_return = Some(request);
        }
        TransferTransition::SourceReturnPermit(permit) => {
            let executor = snapshot
                .executor
                .as_ref()
                .filter(|e| {
                    e.closed_at.is_none()
                        && e.local_generation
                            == permit.expected.fence.local_generation
                })
                .ok_or(JournalError::Conflict)?
                .instance_id;
            let r = record(snapshot, permit.operation_id)?;
            if r.source_return_permit.is_some()
                || r.source_return.as_ref().is_none_or(|s| {
                    s.request.runtime.expected() != permit.expected
                })
                || permit.execution_id.is_nil()
                || permit.successor_operation_id.is_nil()
            {
                return Err(JournalError::Conflict);
            }
            r.source_return_executor = Some(executor);
            r.source_return_permit = Some(permit);
        }
        TransferTransition::SourceReturnDispatch(operation) => {
            let executor = snapshot
                .executor
                .as_mut()
                .filter(|e| e.closed_at.is_none())
                .ok_or(JournalError::Conflict)?;
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .ok_or(JournalError::Capacity)?;
            let r = snapshot
                .transfers
                .as_mut()
                .and_then(|m| m.get_mut(&operation))
                .ok_or(JournalError::Invalid)?;
            if r.source_return_permit.is_none()
                || r.source_return_dispatch.is_some()
                || r.source_return_executor != Some(executor.instance_id)
            {
                return Err(JournalError::Conflict);
            }
            r.source_return_dispatch = Some(sequence);
            executor.dispatch_sequence = sequence;
        }
        TransferTransition::SourceReturnObservation { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.source_return_dispatch.is_none()
                || r.source_return_observation.is_some()
                || r.source_return_permit.as_ref().is_none_or(|p| {
                    p.execution_id != request.request.execution_id
                })
            {
                return Err(JournalError::Conflict);
            }
            r.source_return_observation = Some(request);
        }
        TransferTransition::DestinationReadiness {
            operation,
            request,
            normal_request_bytes,
        } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            let expected = &r.delivery.request.destination.expected;
            let replaced_valid =
                if let Some(replaced) = request.request.replaced.as_ref() {
                    r.replacement_preflight.as_ref().is_some_and(|p| {
                        p.preparation_id == request.request.preparation_id
                    }) && r.replacement_dispatch.is_some()
                        && normal_request_bytes
                            .as_ref()
                            .is_some_and(|b| !b.is_empty())
                        && request.request.runtime.fence.local_generation
                            > replaced.snapshot.fence.local_generation
                        && replaced.snapshot.state == RuntimeState::Paused
                        && replaced.snapshot.position.is_some()
                        && super::context_compatible(
                            expected.context.as_ref(),
                            replaced.snapshot.context.as_ref(),
                        )
                } else {
                    expected.context.is_none()
                        && request.request.runtime.fence == expected.fence
                };
            if r.role != TransferEndpointRole::Destination
                || !r.delivered
                || r.delivery.request.version != RELIABLE_TRANSFER_VERSION
                || r.destination_readiness.is_some()
                || request.request.runtime.context.is_some()
                || !replaced_valid
                || request.request.runtime.fence.incarnation
                    != expected.fence.incarnation
                || request.request.runtime.fence.control_epoch
                    != expected.fence.control_epoch
            {
                return Err(JournalError::Conflict);
            }
            r.destination_readiness = Some(request);
            if normal_request_bytes.is_some() {
                r.normal_request_bytes = normal_request_bytes;
            }
        }
        TransferTransition::SourceAcknowledged { operation, receipt } => {
            let r = record(snapshot, operation)?;
            let source =
                r.source_quiesced.as_ref().ok_or(JournalError::Conflict)?;
            if !matches!(
                r.receipt.state,
                TransferState::SourcePausedObserved
                    | TransferState::Cancelled
                    | TransferState::DestinationStartAuthorized
                    | TransferState::DestinationStartUnknown
                    | TransferState::DestinationStarted
            ) || !super::queue_boundary::normal_receipt_matches(
                &source.request.heartbeat,
                &receipt,
            ) || r.normal_receipt.as_ref().is_some_and(|old| old != &receipt)
            {
                return Err(JournalError::Conflict);
            }
            r.normal_receipt = Some(receipt);
        }
        TransferTransition::Received(page) => {
            let mut previous = snapshot.transfer_cursor.unwrap_or(0);
            if page.events.len() > 64
                || page.next_sequence < previous
                || page.next_sequence > i64::MAX as u64
            {
                return Err(JournalError::Invalid);
            }
            for event in page.events {
                let delivery = event.delivery;
                let request = &delivery.request;
                let receipt = &delivery.receipt;
                let role = if Some(receipt.source_incarnation)
                    == snapshot.scope.incarnation
                    && delivery.endpoint_operation_id == receipt.operation_id
                {
                    TransferEndpointRole::Source
                } else if Some(receipt.destination_incarnation)
                    == snapshot.scope.incarnation
                    && delivery.endpoint_operation_id
                        == receipt.destination_operation_id
                {
                    TransferEndpointRole::Destination
                } else {
                    return Err(JournalError::Conflict);
                };
                if event.sequence <= previous
                    || event.sequence > page.next_sequence
                    || !(request.version == 1
                        || request.version == RELIABLE_TRANSFER_VERSION
                            && receipt.reliable.is_some())
                    || request.operation_id != receipt.operation_id
                    || receipt.version != 1
                    || receipt.operation_id.is_nil()
                    || receipt.destination_operation_id.is_nil()
                    || receipt.destination_operation_id == receipt.operation_id
                    || request.source.expected.fence.incarnation
                        != receipt.source_incarnation
                    || request.destination.expected.fence.incarnation
                        != receipt.destination_incarnation
                    || receipt.source_incarnation
                        == receipt.destination_incarnation
                    || delivery.payload_digest.is_empty()
                    || delivery.payload_digest.len() > 128
                {
                    return Err(JournalError::Invalid);
                }
                previous = event.sequence;
                if let Some(old) = snapshot
                    .transfers
                    .as_ref()
                    .and_then(|records| records.get(&receipt.operation_id))
                {
                    if old.role != role
                        || old.delivery.request != delivery.request
                        || old.delivery.payload_digest
                            != delivery.payload_digest
                        || old.delivery.endpoint_operation_id
                            != delivery.endpoint_operation_id
                    {
                        return Err(JournalError::Conflict);
                    }
                } else {
                    if snapshot.record_count() >= MAX_RECORDS
                        || snapshot.records.contains_key(&receipt.operation_id)
                        || snapshot.boundaries.as_ref().is_some_and(|r| {
                            r.contains_key(&receipt.operation_id)
                        })
                    {
                        return Err(JournalError::Capacity);
                    }
                    snapshot
                        .transfers
                        .get_or_insert_with(BTreeMap::new)
                        .insert(
                            receipt.operation_id,
                            TransferRecord {
                                replacement_preflight: None,
                                replacement_dispatch: None,
                                source_return: None,
                                source_return_permit: None,
                                source_return_executor: None,
                                source_return_dispatch: None,
                                source_return_observation: None,
                                role,
                                receipt: receipt.clone(),
                                delivery,
                                delivered: false,
                                endpoint_executor_instance_id: None,
                                source_authorization: None,
                                source_permit: None,
                                source_dispatch_sequence: None,
                                source_quiesced: None,
                                normal_request_bytes: None,
                                normal_receipt: None,
                                destination_readiness: None,
                                destination_preparation: None,
                                destination_permit: None,
                                target_executor_instance_id: None,
                                destination_dispatch_sequence: None,
                                observation: None,
                                failure: None,
                                retirement: None,
                                retirement_dispatched: false,
                                retired_facts: None,
                                unknown: false,
                            },
                        );
                }
            }
            snapshot.transfer_cursor = Some(page.next_sequence);
        }
        TransferTransition::Delivered(id) => {
            record(snapshot, id)?.delivered = true;
        }
        TransferTransition::Bound {
            operation,
            executor,
        } => {
            let e = snapshot
                .executor
                .as_ref()
                .filter(|e| e.instance_id == executor && e.closed_at.is_none())
                .ok_or(JournalError::Conflict)?;
            let generation = e.local_generation;
            let r = record(snapshot, operation)?;
            if r.endpoint_executor_instance_id.is_some()
                || r.endpoint_expected()
                    .is_none_or(|e| e.fence.local_generation != generation)
            {
                return Err(JournalError::Conflict);
            }
            r.endpoint_executor_instance_id = Some(executor);
        }
        TransferTransition::SourceAuthorization { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.role != TransferEndpointRole::Source
                || !r.delivered
                || r.source_authorization.is_some()
                || r.unknown
                || r.endpoint_executor_instance_id.is_none()
                || request.request.snapshot.fence
                    != r.delivery.request.source.expected.fence
                || !context_compatible(
                    r.delivery.request.source.expected.context.as_ref(),
                    request.request.snapshot.context.as_ref(),
                )
                || !reaches_expected(
                    &request.request.snapshot,
                    r.delivery.request.source.expected.snapshot_sequence,
                )
            {
                return Err(JournalError::Conflict);
            }
            r.source_authorization = Some(request);
        }
        TransferTransition::SourcePermit(permit) => {
            let r = record(snapshot, permit.operation_id)?;
            if r.source_permit.is_some()
                || r.unknown
                || permit.execution_id.is_nil()
                || r.source_authorization.as_ref().is_none_or(|a| {
                    a.request.snapshot.expected() != permit.expected
                })
            {
                return Err(JournalError::Conflict);
            }
            r.source_permit = Some(permit);
        }
        TransferTransition::SourceDispatch(id) => {
            let executor = snapshot
                .executor
                .as_mut()
                .filter(|e| e.closed_at.is_none())
                .ok_or(JournalError::Conflict)?;
            let instance = executor.instance_id;
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .filter(|s| *s <= i64::MAX as u64)
                .ok_or(JournalError::Capacity)?;
            let r = snapshot
                .transfers
                .as_mut()
                .and_then(|r| r.get_mut(&id))
                .ok_or(JournalError::Invalid)?;
            if r.source_permit.is_none()
                || r.source_dispatch_sequence.is_some()
                || r.unknown
                || r.endpoint_executor_instance_id != Some(instance)
            {
                return Err(JournalError::Conflict);
            }
            r.source_dispatch_sequence = Some(sequence);
            executor.dispatch_sequence = sequence;
        }
        TransferTransition::SourceQuiesced {
            operation,
            request,
            normal_request_bytes,
        } => {
            validate_bytes(&request)?;
            super::queue_boundary::exact_normal_bytes(
                &request.request.heartbeat,
                &normal_request_bytes,
            )?;
            if !positive_executor(
                snapshot,
                &request.request.closed_executor,
                request.request.snapshot.fence.local_generation,
            ) {
                return Err(JournalError::Conflict);
            }
            let r = record(snapshot, operation)?;
            let w = &request.request;
            if r.source_quiesced.is_some()
                || r.source_dispatch_sequence.is_none()
                || w.snapshot.state != RuntimeState::Paused
                || w.snapshot.position.is_none()
                || r.source_permit.as_ref().is_none_or(|p| {
                    p.execution_id != w.execution_id
                        || p.expected.fence != w.snapshot.fence
                        || !context_compatible(
                            p.expected.context.as_ref(),
                            w.snapshot.context.as_ref(),
                        )
                        || !advances_expected(
                            &w.snapshot,
                            p.expected.snapshot_sequence,
                        )
                })
                || r.endpoint_executor_instance_id
                    != Some(w.closed_executor.executor_instance_id)
            {
                return Err(JournalError::Conflict);
            }
            r.source_quiesced = Some(request);
            r.normal_request_bytes = Some(normal_request_bytes);
        }
        TransferTransition::DestinationPreparation { operation, request } => {
            validate_bytes(&request)?;
            let target = snapshot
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
            let runtime = &request.request.runtime;
            let old = &r.delivery.request.destination.expected;
            if r.role != TransferEndpointRole::Destination
                || !r.delivered
                || r.receipt.state != TransferState::SourcePausedObserved
                || r.unknown
                || r.destination_preparation.is_some()
                || runtime.state != RuntimeState::Idle
                || runtime.context.is_some()
                || runtime.position.is_some()
                || runtime.fence.incarnation != old.fence.incarnation
                || runtime.fence.control_epoch != old.fence.control_epoch
                || runtime.fence.local_generation <= old.fence.local_generation
                || !advances_expected(runtime, old.snapshot_sequence)
                || r.endpoint_executor_instance_id == Some(target)
            {
                return Err(JournalError::Conflict);
            }
            r.destination_preparation = Some(request);
            r.target_executor_instance_id = Some(target);
        }
        TransferTransition::DestinationPermit(permit) => {
            let r = record(snapshot, permit.operation_id)?;
            if r.destination_permit.is_some()
                || r.unknown
                || permit.execution_id.is_nil()
                || permit.destination_operation_id
                    != r.delivery.endpoint_operation_id
                || r.destination_preparation.as_ref().is_none_or(|p| {
                    p.request.runtime.expected() != permit.expected
                })
            {
                return Err(JournalError::Conflict);
            }
            r.destination_permit = Some(permit);
        }
        TransferTransition::DestinationDispatch(id) => {
            let executor = snapshot
                .executor
                .as_mut()
                .filter(|e| e.closed_at.is_none())
                .ok_or(JournalError::Conflict)?;
            let instance = executor.instance_id;
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .filter(|s| *s <= i64::MAX as u64)
                .ok_or(JournalError::Capacity)?;
            let r = snapshot
                .transfers
                .as_mut()
                .and_then(|r| r.get_mut(&id))
                .ok_or(JournalError::Invalid)?;
            if r.destination_permit.is_none()
                || r.destination_dispatch_sequence.is_some()
                || r.unknown
                || r.target_executor_instance_id != Some(instance)
            {
                return Err(JournalError::Conflict);
            }
            r.destination_dispatch_sequence = Some(sequence);
            executor.dispatch_sequence = sequence;
        }
        TransferTransition::Observation { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.observation.is_some()
                || r.destination_dispatch_sequence.is_none()
                || r.destination_permit.as_ref().is_none_or(|p| {
                    p.execution_id != request.request.execution_id
                })
                || !matches!(
                    request.request.effect,
                    ObservedEffect::Started { .. }
                )
            {
                return Err(JournalError::Conflict);
            }
            r.observation = Some(request);
        }
        TransferTransition::Failure { operation, request } => {
            validate_bytes(&request)?;
            let r = record(snapshot, operation)?;
            if r.failure.is_some()
                || r.endpoint_execution() != Some(request.request.execution_id)
            {
                return Err(JournalError::Conflict);
            }
            r.failure = Some(request);
        }
        TransferTransition::Receipt(receipt) => {
            let r = record(snapshot, receipt.operation_id)?;
            let old = &r.receipt;
            if receipt.version != 1
                || receipt.sequence == 0
                || receipt.sequence > i64::MAX as u64
                || receipt.sequence < old.sequence
                || receipt.sequence == old.sequence && receipt != *old
                || receipt.destination_operation_id
                    != old.destination_operation_id
                || receipt.source_incarnation != old.source_incarnation
                || receipt.destination_incarnation
                    != old.destination_incarnation
                || old.ownership_committed && !receipt.ownership_committed
                || old.source_failed_before_effect.is_some()
                    && receipt.source_failed_before_effect
                        != old.source_failed_before_effect
                || old.target_failed_before_effect.is_some()
                    && receipt.target_failed_before_effect
                        != old.target_failed_before_effect
                || r.destination_permit.as_ref().is_some_and(|p| {
                    receipt.destination_execution_id != Some(p.execution_id)
                })
                || r.source_permit.as_ref().is_some_and(|p| {
                    receipt.source_execution_id != Some(p.execution_id)
                })
            {
                return Err(JournalError::Conflict);
            }
            r.receipt = receipt;
        }
        TransferTransition::Unknown(id) => {
            record(snapshot, id)?.unknown = true;
        }
        TransferTransition::RetirementPrepared { operation, request } => {
            validate_bytes(&request)?;
            let r = snapshot
                .transfers
                .as_ref()
                .and_then(|r| r.get(&operation))
                .ok_or(JournalError::Invalid)?;
            let executor = snapshot
                .transfer_executor(r)
                .ok_or(JournalError::Conflict)?;
            let w = &request.request;
            if r.retirement.is_some()
                || w.version != 1
                || w.original_auth_session_id != snapshot.scope.auth_session_id
                || w.request_id.get_version_num() != 7
                || r.endpoint_expected().is_none_or(|e| e.fence != w.expected)
                || r.endpoint_execution() != w.execution_id
                || executor.instance_id != w.quiescence.executor_instance_id
                || !positive_executor(
                    snapshot,
                    &w.quiescence,
                    w.expected.local_generation,
                )
                || r.role == TransferEndpointRole::Destination
                    && r.source_quiesced.as_ref().is_some_and(|s| {
                        s.request.closed_executor.executor_instance_id
                            == w.quiescence.executor_instance_id
                            || s.request.closed_executor.witness_id
                                == w.quiescence.witness_id
                    })
            {
                return Err(JournalError::Conflict);
            }
            record(snapshot, operation)?.retirement = Some(request);
        }
        TransferTransition::RetirementDispatched(id) => {
            let r = record(snapshot, id)?;
            if r.retirement.is_none() || r.retirement_dispatched {
                return Err(JournalError::Conflict);
            }
            r.retirement_dispatched = true;
        }
        TransferTransition::Retired(facts) => {
            let original_auth_session_id = snapshot.scope.auth_session_id;
            let r = record(snapshot, facts.receipt.operation_id)?;
            if facts.version != 1
                || facts.original_auth_session_id != original_auth_session_id
                || facts.endpoint != r.role
                || !facts.authority_retired
                || !facts.requires_fresh_selection
                || r.retirement.as_ref().is_some_and(|request| {
                    let witness = match r.role {
                        TransferEndpointRole::Source => {
                            facts.source_retirement_witness_id
                        }
                        TransferEndpointRole::Destination => {
                            facts.destination_retirement_witness_id
                        }
                        TransferEndpointRole::Controller => None,
                    };
                    witness.is_some_and(|witness| {
                        witness != request.request.quiescence.witness_id
                    })
                })
                || r.retired_facts.as_ref().is_some_and(|old| {
                    old.source_retirement_witness_id.is_some()
                        && old.source_retirement_witness_id
                            != facts.source_retirement_witness_id
                        || old.destination_retirement_witness_id.is_some()
                            && old.destination_retirement_witness_id
                                != facts.destination_retirement_witness_id
                })
            {
                return Err(JournalError::Conflict);
            }
            let id = facts.receipt.operation_id;
            apply_transfer(
                snapshot,
                TransferTransition::Receipt(facts.receipt.clone()),
            )?;
            record(snapshot, id)?.retired_facts = Some(facts);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
