//! Paired source and destination authority never become ordinary command permits.
use super::super::journal::{TransferRecord, TransferTransition as T};
use super::*;

#[derive(Debug)]
pub struct ReceivedTransfer {
    operation: Uuid,
    run: Uuid,
}
impl ReceivedTransfer {
    pub fn operation(&self) -> Uuid {
        self.operation
    }
}
#[derive(Debug)]
pub struct TransferSourceAuthorization {
    permit: TransferQuiescePermit,
    binding: NativeBinding,
    owner: NativeOwnerIdentity,
    run: Uuid,
    epoch: u64,
    deadline: Instant,
}
#[derive(Debug)]
pub struct PendingTransferSource {
    authorization: TransferSourceAuthorization,
    native: PendingNativeControl,
}
impl PendingTransferSource {
    pub fn abandon(self, player: &mut PlayerDomainState) {
        player.abandon_companion_control(self.native);
    }
}
#[derive(Debug)]
pub struct PausedTransferSource {
    authorization: TransferSourceAuthorization,
    projected: ProjectedSnapshot,
}
impl PausedTransferSource {
    pub fn operation(&self) -> Uuid {
        self.authorization.permit.operation_id
    }
    pub fn snapshot(&self) -> &ReceiverSnapshot {
        &self.projected.snapshot
    }
    pub fn native_binding(&self) -> &NativeBinding {
        &self.projected.native.binding
    }
    pub fn native_owner(&self) -> NativeOwnerIdentity {
        self.authorization.owner
    }
}
#[derive(Debug)]
pub enum TransferSourceDecision {
    Pause(TransferSourceAuthorization),
    Facts(TransferReceipt),
}
#[derive(Debug)]
pub enum TransferSourceReadback {
    Pending(PendingTransferSource),
    Paused(PausedTransferSource),
    Unknown { operation: Uuid },
}

impl Driver {
    pub async fn acknowledge_transfer_checkpoint(
        &mut self,
        operation: Uuid,
        receipt: journal::NormalObservationReceipt,
    ) -> Result<(), DriverError> {
        self.write(Transition::Transfer(T::SourceAcknowledged {
            operation,
            receipt,
        }))
        .await
    }
    pub fn active_transfer(&self) -> Option<Uuid> {
        self.active_transfer
    }
    pub fn transfer_record(&self, operation: Uuid) -> Option<&TransferRecord> {
        self.durable.transfers.as_ref()?.get(&operation)
    }
    pub async fn poll_transfers(
        &mut self,
    ) -> Result<Vec<ReceivedTransfer>, DriverError> {
        self.current()?;
        let page = self
            .session
            .connected_transfer_events(
                self.identity.incarnation,
                self.durable.transfer_cursor.unwrap_or(0),
            )
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.current()?;
        let received: Vec<_> = page
            .events
            .iter()
            .filter(|event| {
                self.transfer_record(event.delivery.receipt.operation_id)
                    .is_none()
            })
            .map(|event| ReceivedTransfer {
                operation: event.delivery.receipt.operation_id,
                run: self.identity.run_id,
            })
            .collect();
        self.write(Transition::Transfer(T::Received(page))).await?;
        Ok(received)
    }
    pub async fn acknowledge_transfer(
        &mut self,
        received: ReceivedTransfer,
    ) -> Result<ReceivedTransfer, DriverError> {
        self.current()?;
        if received.run != self.identity.run_id {
            return Err(DriverError::Fenced);
        }
        let record = self
            .transfer_record(received.operation)
            .ok_or(DriverError::Invalid)?;
        if record.unknown || record.delivered {
            return Err(DriverError::RecoveryRequired);
        }
        let request = AcknowledgeDelivery {
            payload_digest: record.delivery.payload_digest.clone(),
        };
        let receipt = self
            .session
            .connected_transfer_delivered(
                record.delivery.endpoint_operation_id,
                &request,
            )
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::Receipt(receipt)))
            .await?;
        self.write(Transition::Transfer(T::Delivered(received.operation)))
            .await?;
        self.current()?;
        Ok(received)
    }
    pub async fn bind_transfer_endpoint(
        &mut self,
        received: &ReceivedTransfer,
        owner: NativeOwnerIdentity,
    ) -> Result<(), DriverError> {
        self.current()?;
        if received.run != self.identity.run_id {
            return Err(DriverError::Fenced);
        }
        self.bind_executor(owner).await?;
        let executor = self
            .durable
            .executor
            .as_ref()
            .ok_or(DriverError::RecoveryRequired)?
            .instance_id;
        self.write(Transition::Transfer(T::Bound {
            operation: received.operation,
            executor,
        }))
        .await
    }
    pub async fn authorize_transfer_source(
        &mut self,
        received: ReceivedTransfer,
        projected: ProjectedSnapshot,
        owner: NativeOwnerIdentity,
    ) -> Result<TransferSourceDecision, DriverError> {
        self.current()?;
        let run = self.identity.run_id;
        let epoch = self.fence.local_gate();
        if received.run != run
            || self.active.is_some()
            || self.active_transfer.is_some()
            || self.has_unresolved_recovery()
        {
            return Err(DriverError::RecoveryRequired);
        }
        let record = self
            .transfer_record(received.operation)
            .ok_or(DriverError::Invalid)?;
        if record.role != TransferEndpointRole::Source
            || !record.delivered
            || record.source_authorization.is_some()
            || record.unknown
            || owner.generation() != projected.native.snapshot.generation
            || !compatible(
                &record.delivery.request.source.expected,
                &projected.snapshot,
            )
        {
            return Err(DriverError::Fenced);
        }
        validate_native_snapshot(
            &self.identity,
            &projected.native,
            &projected.snapshot,
        )?;
        let caps = self.read_connected_capabilities().await?;
        if !caps.transfer
            || !caps.command_lifecycle
            || !caps.target_state
            || !caps.actions.contains(&ActionKind::Transfer)
            || projected
                .snapshot
                .context
                .as_ref()
                .is_none_or(|c| !caps.contexts.contains(&c.kind()))
            || !projected.native.correlated_pause
            || projected.snapshot.position.is_none()
        {
            return Err(DriverError::Unavailable);
        }
        if self
            .transfer_record(received.operation)
            .is_none_or(|r| r.endpoint_executor_instance_id.is_none())
        {
            self.bind_transfer_endpoint(&received, owner).await?;
        }
        let request = AuthorizeTransferSource {
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            snapshot: projected.snapshot,
        };
        let prepared = self
            .session
            .connected_authorize_transfer_source(received.operation, &request)
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::SourceAuthorization {
            operation: received.operation,
            request: StoredRequest {
                request: request.clone(),
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        let reply = match prepared.send().await {
            Ok(reply) => reply,
            Err(e) => {
                self.mark_transfer_unknown(received.operation).await?;
                return Err(DriverError::Transport(e));
            }
        };
        let (receipt, permit) = match reply {
            TransferReply::Quiesce { receipt, permit } => (receipt, permit),
            TransferReply::Facts { receipt } => {
                self.write(Transition::Transfer(T::Receipt(receipt.clone())))
                    .await?;
                return Ok(TransferSourceDecision::Facts(receipt));
            }
            _ => {
                self.mark_transfer_unknown(received.operation).await?;
                return Err(DriverError::Invalid);
            }
        };
        if receipt.state != TransferState::SourcePauseAuthorized
            || receipt.source_execution_id != Some(permit.execution_id)
            || permit.operation_id != received.operation
            || permit.expected != request.snapshot.expected()
            || permit.execution_id.is_nil()
        {
            self.mark_transfer_unknown(received.operation).await?;
            return Err(DriverError::Invalid);
        }
        let deadline = self.transfer_deadline(permit.expires_at)?;
        self.write(Transition::Transfer(T::Receipt(receipt)))
            .await?;
        self.write(Transition::Transfer(T::SourcePermit(permit.clone())))
            .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.write(Transition::Transfer(T::SourceDispatch(received.operation)))
            .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.active_transfer = Some(received.operation);
        Ok(TransferSourceDecision::Pause(TransferSourceAuthorization {
            permit,
            binding: projected.native.binding,
            owner,
            run,
            epoch,
            deadline,
        }))
    }
    pub fn dispatch_transfer_source(
        &self,
        authorization: TransferSourceAuthorization,
        player: &mut PlayerDomainState,
        current: &ProjectedSnapshot,
    ) -> Result<PendingTransferSource, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if self.active_transfer != Some(authorization.permit.operation_id)
            || Instant::now() >= authorization.deadline
            || player.native_owner_identity() != Some(authorization.owner)
            || !compatible(&authorization.permit.expected, &current.snapshot)
            || !authorization
                .binding
                .admits_current(&current.native.binding)
        {
            return Err(DriverError::Fenced);
        }
        let native = player
            .submit_companion_control(
                authorization.binding.clone(),
                authorization.permit.execution_id,
                NativeAction::Paused(true),
                authorization.deadline,
            )
            .map_err(|_| DriverError::Unknown)?;
        Ok(PendingTransferSource {
            authorization,
            native,
        })
    }
    pub fn observe_transfer_source(
        &self,
        pending: PendingTransferSource,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
        context: PlaybackContext,
    ) -> TransferSourceReadback {
        let operation = pending.authorization.permit.operation_id;
        if self.current().is_err()
            || self
                .fence
                .check(pending.authorization.run, pending.authorization.epoch)
                .is_err()
        {
            pending.abandon(player);
            return TransferSourceReadback::Unknown { operation };
        }
        match player.read_companion_control(pending.native) {
            NativeControlReadback::Pending(native) => {
                TransferSourceReadback::Pending(PendingTransferSource {
                    native,
                    ..pending
                })
            }
            NativeControlReadback::Confirmed(witness) => {
                let projected =
                    projector.project_observation(&witness, context);
                match projected {
                    Ok(projected)
                        if witness.effect == NativeEffect::Paused(true)
                            && witness.correlation
                                == pending
                                    .authorization
                                    .permit
                                    .execution_id
                            && witness.observed_at
                                < pending.authorization.deadline
                            && projected.snapshot.state
                                == RuntimeState::Paused
                            && projected.snapshot.position.is_some()
                            && compatible(
                                &pending.authorization.permit.expected,
                                &projected.snapshot,
                            )
                            && validate_native_snapshot(
                                &self.identity,
                                &projected.native,
                                &projected.snapshot,
                            )
                            .is_ok() =>
                    {
                        TransferSourceReadback::Paused(PausedTransferSource {
                            authorization: pending.authorization,
                            projected,
                        })
                    }
                    _ => TransferSourceReadback::Unknown { operation },
                }
            }
            NativeControlReadback::Unknown => {
                TransferSourceReadback::Unknown { operation }
            }
        }
    }
    pub fn admits_transfer_checkpoint(
        &self,
        source: &PausedTransferSource,
        observation: &IdentifiedObservation,
    ) -> bool {
        transfer_checkpoint_matches(
            source.snapshot(),
            source.native_binding().ordinary_viewing_revision(),
            observation,
            self.identity.client_device_id,
        )
    }
    pub async fn quiesce_transfer_source(
        &mut self,
        source: PausedTransferSource,
        proof: &RetiredExecutor,
        heartbeat: IdentifiedObservation,
        normal_request_bytes: Vec<u8>,
    ) -> Result<TransferReceipt, DriverError> {
        self.current()?;
        let run = self.identity.run_id;
        let epoch = self.fence.local_gate();
        let operation = source.operation();
        if self.active_transfer != Some(operation)
            || source.native_owner() != proof.native_owner()
            || !self.admits_transfer_checkpoint(&source, &heartbeat)
        {
            return Err(DriverError::Fenced);
        }
        let closed_executor =
            self.closed_boundary_packet(proof, &source.snapshot().fence)?;
        let queue = self
            .session
            .connected_receiver_queue(self.identity.incarnation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if queue.version != 1 || queue.boundary_pending {
            return Err(DriverError::RecoveryRequired);
        }
        let request = QuiescedTransferSource {
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            execution_id: source.authorization.permit.execution_id,
            source_queue_revision: queue.revision,
            snapshot: source.projected.snapshot,
            closed_executor,
            heartbeat,
        };
        let prepared = self
            .session
            .connected_transfer_source_quiesced(operation, &request)
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::SourceQuiesced {
            operation,
            request: StoredRequest {
                request,
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
            normal_request_bytes,
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        let receipt = match prepared.send().await {
            Ok(r) => r,
            Err(e) => {
                self.mark_transfer_unknown(operation).await?;
                return Err(DriverError::Transport(e));
            }
        };
        self.write(Transition::Transfer(T::Receipt(receipt.clone())))
            .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        if !matches!(
            receipt.state,
            TransferState::SourcePausedObserved
                | TransferState::DestinationStartAuthorized
                | TransferState::DestinationStarted
        ) {
            return Err(DriverError::Unknown);
        }
        Ok(receipt)
    }
    pub async fn mark_transfer_unknown(
        &mut self,
        operation: Uuid,
    ) -> Result<(), DriverError> {
        self.write(Transition::Transfer(T::Unknown(operation)))
            .await
    }
    /// Cancellation never grants playback permission by itself. The runtime waits
    /// for the factual cancelled receipt and its retained native closure witness.
    pub async fn cancel_transfer_for_input(
        &mut self,
        operation: Uuid,
    ) -> Result<TransferReceipt, DriverError> {
        let prior = self.reconcile_transfer(operation).await?;
        if prior.ownership_committed
            || prior.state != TransferState::SourcePausedObserved
        {
            return Ok(prior);
        }
        let result = self
            .session
            .connected_cancel_transfer(
                operation,
                &CancelCommand {
                    expected_sequence: prior.sequence,
                },
            )
            .map_err(DriverError::Transport)?
            .send()
            .await;
        match result {
            Ok(receipt) => {
                self.write(Transition::Transfer(T::Receipt(receipt.clone())))
                    .await?;
                if transfer_terminal(receipt.state) {
                    self.active_transfer = None;
                    self.recovered_transfers.remove(&operation);
                }
                Ok(receipt)
            }
            Err(_) => self.reconcile_transfer(operation).await,
        }
    }
    pub async fn reopen_cancelled_transfer(
        &mut self,
        operation: Uuid,
        proof: &RetiredExecutor,
    ) -> Result<(), DriverError> {
        self.current()?;
        let old = self
            .durable
            .executor
            .as_ref()
            .ok_or(DriverError::RecoveryRequired)?;
        if self.live_owner != Some(proof.native_owner())
            || proof.scope() != &self.durable.scope
            || old.instance_id != proof.executor_instance_id()
            || old.closed_at != Some(proof.dispatch_barrier())
        {
            return Err(DriverError::Fenced);
        }
        let mut next = old.clone();
        next.instance_id = Uuid::new_v4();
        next.dispatch_sequence = 0;
        next.closed_at = None;
        self.write(Transition::ReopenCancelledTransfer {
            operation,
            previous: proof.executor_instance_id(),
            next,
        })
        .await?;
        self.closing_owner = None;
        Ok(())
    }
    pub async fn reconcile_transfer(
        &mut self,
        operation: Uuid,
    ) -> Result<TransferReceipt, DriverError> {
        self.current()?;
        if self.transfer_record(operation).is_none() {
            return Err(DriverError::Invalid);
        }
        let receipt = self
            .session
            .connected_transfer(operation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::Receipt(receipt.clone())))
            .await?;
        if transfer_terminal(receipt.state) {
            self.active_transfer = None;
            self.recovered_transfers.remove(&operation);
        }
        Ok(receipt)
    }
    fn transfer_deadline(
        &self,
        expires: chrono::DateTime<chrono::Utc>,
    ) -> Result<Instant, DriverError> {
        let deadline = self
            .clock_started
            .checked_add(
                expires
                    .signed_duration_since(self.clock_server)
                    .to_std()
                    .map_err(|_| DriverError::Expired)?,
            )
            .ok_or(DriverError::Expired)?
            .min(Instant::now() + Duration::from_secs(15));
        if Instant::now() >= deadline {
            Err(DriverError::Expired)
        } else {
            Ok(deadline)
        }
    }
    pub async fn reconcile_retired_transfer(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
    ) -> Result<RetiredTransferFacts, DriverError> {
        super::retirement::check_current_receiver(
            &self.durable.scope,
            &current,
        )?;
        if self.transfer_record(operation).is_none() {
            return Err(DriverError::Invalid);
        }
        super::retirement::verify_server(
            &current,
            self.durable.scope.server_id,
        )
        .await?;
        let facts = current
            .connected_retired_transfer(
                operation,
                self.durable.scope.auth_session_id,
            )
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::Retired(facts.clone())))
            .await?;
        Ok(facts)
    }
    pub async fn retire_transfer_endpoint(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
        proof: &RetiredExecutor,
    ) -> Result<RetiredTransferFacts, DriverError> {
        super::retirement::check_current_receiver(
            &self.durable.scope,
            &current,
        )?;
        if !self.fence.revoked.load(Ordering::SeqCst)
            || proof.scope() != &self.durable.scope
        {
            return Err(DriverError::Fenced);
        }
        let record = self
            .transfer_record(operation)
            .ok_or(DriverError::Invalid)?;
        let saved = if let Some(saved) = record.retirement.as_ref() {
            if !record.retirement_dispatched {
                return Err(DriverError::RecoveryRequired);
            }
            saved.clone()
        } else {
            let original = self
                .durable
                .transfer_executor(record)
                .ok_or(DriverError::RecoveryRequired)?;
            if original.instance_id != proof.executor_instance_id()
                || original.native_owner_id
                    != proof.native_owner().instance_id()
                || original.local_generation
                    != proof.native_owner().generation().get()
                || original.run_id != self.identity.run_id
                || original.closed_at != Some(proof.dispatch_barrier())
                || original.dispatch_sequence != proof.dispatch_barrier()
            {
                return Err(DriverError::Fenced);
            }
            let expected = record
                .endpoint_expected()
                .ok_or(DriverError::RecoveryRequired)?
                .fence;
            let request = RetireTransferEndpoint {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                original_auth_session_id: self.durable.scope.auth_session_id,
                execution_id: record.endpoint_execution(),
                expected,
                quiescence: RetiredExecutorQuiescence {
                    witness_id: proof.witness_id(),
                    executor_instance_id: proof.executor_instance_id(),
                    dispatch_barrier: proof.dispatch_barrier(),
                    drained_through: proof.drained_through(),
                },
            };
            let prepared = current
                .connected_retire_transfer(operation, &request)
                .map_err(DriverError::Transport)?;
            StoredRequest {
                request,
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            }
        };
        let prepared = current
            .connected_retire_transfer(operation, &saved.request)
            .map_err(DriverError::Transport)?;
        if prepared.body() != Some(saved.bytes.as_slice()) {
            return Err(DriverError::Invalid);
        }
        super::retirement::verify_server(
            &current,
            self.durable.scope.server_id,
        )
        .await?;
        if self
            .transfer_record(operation)
            .is_some_and(|r| r.retirement.is_none())
        {
            self.write(Transition::Transfer(T::RetirementPrepared {
                operation,
                request: saved,
            }))
            .await?;
            self.write(Transition::Transfer(T::RetirementDispatched(
                operation,
            )))
            .await?;
        }
        let facts = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::Retired(facts.clone())))
            .await?;
        Ok(facts)
    }
}
pub(super) fn transfer_terminal(state: TransferState) -> bool {
    matches!(
        state,
        TransferState::DestinationStarted
            | TransferState::Cancelled
            | TransferState::Superseded
            | TransferState::Expired
    )
}
fn transfer_checkpoint_matches(
    snapshot: &ReceiverSnapshot,
    row: Option<u64>,
    observation: &IdentifiedObservation,
    device: Uuid,
) -> bool {
    use ferrex_core::{
        api::types::channels::*, domain::watch::OrdinaryViewingTerminal,
    };
    let Some(sample) = snapshot.position.as_ref() else {
        return false;
    };
    let matched = |position, duration, generation, sequence| {
        position == sample.position_ms
            && duration == sample.duration_ms
            && generation > 0
            && sequence > 0
    };
    match (snapshot.context.as_ref(), observation) {
        (
            Some(PlaybackContext::Ordinary { binding }),
            IdentifiedObservation::Ordinary { request },
        ) => {
            request.binding == *binding
                && request.binding.device_id == device
                && !request.command_id.is_nil()
                && request.terminal == OrdinaryViewingTerminal::Heartbeat
                && request.expected_viewing_revision >= binding.revision
                && request.expected_viewing_revision <= i64::MAX as u64
                && row
                    .is_some_and(|row| request.expected_viewing_revision >= row)
                && matched(
                    request.position_ms,
                    request.duration_ms,
                    request.local_engine_generation,
                    request.event_sequence,
                )
        }
        (
            Some(PlaybackContext::FiniteChannel {
                ticket,
                mode_revision,
                session_revision,
            }),
            IdentifiedObservation::FiniteChannel { request },
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && request.expected_mode_revision >= *mode_revision
                && request
                    .expected_session_revision
                    .is_some_and(|row| row >= *session_revision)
                && matches!(&request.command,ChannelCommand::Checkpoint {observation:o} if o.ticket==*ticket && matched(o.position_ms,o.duration_ms,o.local_engine_generation,o.event_sequence))
        }
        (
            Some(PlaybackContext::PersonalChannel {
                ticket,
                mode_revision,
                session_revision,
            }),
            IdentifiedObservation::PersonalChannel { request },
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && request.expected_mode_revision >= *mode_revision
                && request
                    .expected_session_revision
                    .is_some_and(|row| row >= *session_revision)
                && matches!(&request.command,PersonalChannelCommand::Checkpoint {observation:o} if o.ticket==*ticket && matched(o.position_ms,o.duration_ms,o.local_engine_generation,o.event_sequence))
        }
        _ => false,
    }
}

use super::super::projection::ProjectedEmptyRuntime;
use ferrex_player_playback::{
    companion_receiver::{
        AllocatedNativeRuntime, NativeChannelStartReadback,
        NativeStartReadback, PendingNativeChannelStart, PendingNativeStart,
    },
    contract::PlaybackSource,
};
#[derive(Debug)]
pub struct TransferDestinationAuthorization {
    permit: TransferDestinationPermit,
    allocation: AllocatedNativeRuntime,
    context: PlaybackContext,
    initial: u64,
    resume: u64,
    run: Uuid,
    epoch: u64,
    deadline: Instant,
}
impl TransferDestinationAuthorization {
    pub fn operation(&self) -> Uuid {
        self.permit.operation_id
    }
}
#[derive(Debug)]
pub enum TransferDestinationPreparation {
    Load(TransferDestinationAuthorization),
    Facts {
        allocation: AllocatedNativeRuntime,
        receipt: TransferReceipt,
    },
}
#[derive(Debug)]
enum TransferNativePending {
    Ordinary(PendingNativeStart),
    Channel(PendingNativeChannelStart),
}
#[derive(Debug)]
pub struct PendingTransferDestination {
    permit: TransferDestinationPermit,
    native: TransferNativePending,
    context: PlaybackContext,
    initial: u64,
    run: Uuid,
    epoch: u64,
}
impl PendingTransferDestination {
    pub fn abandon(self, player: &mut PlayerDomainState) {
        match self.native {
            TransferNativePending::Ordinary(p) => {
                player.abandon_companion_start(p)
            }
            TransferNativePending::Channel(p) => {
                player.abandon_companion_channel_start(p)
            }
        }
    }
}
#[derive(Debug)]
pub enum TransferDestinationReadback {
    Pending(PendingTransferDestination),
    Started(TransferStartedReport),
    Unknown { operation: Uuid },
}
#[derive(Debug)]
pub struct TransferStartedReport {
    witness: SelectedNativeWitness,
    initial: u64,
    operation: Uuid,
    request: ObservedCommand,
    prepared: PreparedCompanion<TransferReceipt>,
    run: Uuid,
    epoch: u64,
}
#[derive(Debug)]
pub struct TransferReportReturn {
    pub witness: SelectedNativeWitness,
    pub initial: u64,
    pub result: Result<TransferReceipt, DriverError>,
}
#[derive(Debug)]
pub struct TransferFailureReturn {
    pub allocation: AllocatedNativeRuntime,
    pub result: Result<TransferReceipt, DriverError>,
}
impl Driver {
    pub async fn prepare_transfer_destination(
        &mut self,
        received: ReceivedTransfer,
        allocation: AllocatedNativeRuntime,
        projected: ProjectedEmptyRuntime,
    ) -> Result<TransferDestinationPreparation, DriverError> {
        self.current()?;
        let run = self.identity.run_id;
        let epoch = self.fence.local_gate();
        let r = self
            .transfer_record(received.operation)
            .ok_or(DriverError::Invalid)?;
        if received.run != run
            || self.active.is_some()
            || self
                .active_transfer
                .is_some_and(|id| id != received.operation)
            || self.has_unresolved_recovery()
            || r.role != TransferEndpointRole::Destination
            || !r.delivered
            || r.unknown
            || r.destination_preparation.is_some()
            || r.delivery.request.destination.expected.context.is_some()
            || allocation.owner() != projected.native.owner()
            || self.live_owner != Some(allocation.owner())
        {
            return Err(DriverError::Fenced);
        }
        let caps = self.read_connected_capabilities().await?;
        if !caps.transfer || !caps.command_lifecycle || !caps.target_state {
            return Err(DriverError::Unavailable);
        }
        let source_context = self
            .transfer_record(received.operation)
            .and_then(|r| r.delivery.request.source.expected.context.clone())
            .ok_or(DriverError::Invalid)?;
        if !caps.contexts.contains(&source_context.kind())
            || !projected
                .snapshot
                .capabilities
                .contexts
                .contains(&source_context.kind())
        {
            return Err(DriverError::Unavailable);
        }
        let request = PrepareTransferDestination {
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            runtime: projected.snapshot,
        };
        let prepared = self
            .session
            .connected_prepare_transfer_destination(
                received.operation,
                &request,
            )
            .map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::DestinationPreparation {
            operation: received.operation,
            request: StoredRequest {
                request: request.clone(),
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        let reply = match prepared.send().await {
            Ok(r) => r,
            Err(e) => {
                self.mark_transfer_unknown(received.operation).await?;
                return Err(DriverError::Transport(e));
            }
        };
        let (receipt, permit) = match reply {
            TransferReply::Prepare { receipt, permit } => (receipt, permit),
            TransferReply::Facts { receipt } => {
                self.write(Transition::Transfer(T::Receipt(receipt.clone())))
                    .await?;
                return Ok(TransferDestinationPreparation::Facts {
                    allocation,
                    receipt,
                });
            }
            _ => {
                self.mark_transfer_unknown(received.operation).await?;
                return Err(DriverError::Invalid);
            }
        };
        if !receipt.ownership_committed
            || receipt.state != TransferState::DestinationStartAuthorized
            || receipt.destination_execution_id != Some(permit.execution_id)
            || permit.operation_id != received.operation
            || permit.execution_id.is_nil()
            || permit.expected != request.runtime.expected()
        {
            self.mark_transfer_unknown(received.operation).await?;
            return Err(DriverError::Invalid);
        }
        let (context, initial, resume) =
            super::selected_start::admit_prepared_context(
                &permit.prepared,
                self.identity.client_device_id,
            )?;
        if !transferred_context_matches(&source_context, &context) {
            self.mark_transfer_unknown(received.operation).await?;
            return Err(DriverError::Invalid);
        }
        let deadline = self.transfer_deadline(permit.expires_at)?;
        self.write(Transition::Transfer(T::DestinationPermit(permit.clone())))
            .await?;
        self.write(Transition::Transfer(T::Receipt(receipt)))
            .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.write(Transition::Transfer(T::DestinationDispatch(
            received.operation,
        )))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.active_transfer = Some(received.operation);
        Ok(TransferDestinationPreparation::Load(
            TransferDestinationAuthorization {
                permit,
                allocation,
                context,
                initial,
                resume,
                run,
                epoch,
                deadline,
            },
        ))
    }
    pub async fn resolve_transfer_source(
        &self,
        authorization: &TransferDestinationAuthorization,
        api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    ) -> Result<PlaybackSource, DriverError> {
        self.resolve_prepared_source(
            authorization.context.media_id(),
            authorization.run,
            authorization.epoch,
            authorization.deadline,
            api,
        )
        .await
    }
    pub fn dispatch_transfer_destination(
        &self,
        authorization: TransferDestinationAuthorization,
        source: PlaybackSource,
        player: &mut PlayerDomainState,
    ) -> Result<PendingTransferDestination, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if self.active_transfer != Some(authorization.permit.operation_id)
            || Instant::now() >= authorization.deadline
        {
            return Err(DriverError::Fenced);
        }
        let resume = Duration::from_millis(authorization.resume);
        let native = match &authorization.context {
            PlaybackContext::Ordinary { binding } => {
                TransferNativePending::Ordinary(
                    player
                        .submit_companion_ordinary_start(
                            authorization.allocation,
                            authorization.permit.execution_id,
                            binding.clone(),
                            source,
                            resume,
                            authorization.deadline,
                        )
                        .map_err(|_| DriverError::Unknown)?,
                )
            }
            context => TransferNativePending::Channel(
                player
                    .submit_companion_channel_start(
                        authorization.allocation,
                        authorization.permit.execution_id,
                        super::selected_start::native_channel_context(context)?,
                        source,
                        resume,
                        authorization.deadline,
                    )
                    .map_err(|_| DriverError::Unknown)?,
            ),
        };
        Ok(PendingTransferDestination {
            permit: authorization.permit,
            native,
            context: authorization.context,
            initial: authorization.initial,
            run: authorization.run,
            epoch: authorization.epoch,
        })
    }
    pub fn observe_transfer_destination(
        &self,
        pending: PendingTransferDestination,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
    ) -> TransferDestinationReadback {
        let operation = pending.permit.operation_id;
        if self.current().is_err()
            || self.fence.check(pending.run, pending.epoch).is_err()
        {
            pending.abandon(player);
            return TransferDestinationReadback::Unknown { operation };
        }
        let (witness, snapshot) = match pending.native {
            TransferNativePending::Ordinary(native) => match player
                .read_companion_start(native)
            {
                NativeStartReadback::Pending(native) => {
                    return TransferDestinationReadback::Pending(
                        PendingTransferDestination {
                            native: TransferNativePending::Ordinary(native),
                            ..pending
                        },
                    );
                }
                NativeStartReadback::Unknown => {
                    return TransferDestinationReadback::Unknown { operation };
                }
                NativeStartReadback::Started(witness) => {
                    let snapshot = projector
                        .project_started(&witness, &pending.permit.expected);
                    (SelectedNativeWitness::Ordinary(witness), snapshot)
                }
            },
            TransferNativePending::Channel(native) => match player
                .read_companion_channel_start(native)
            {
                NativeChannelStartReadback::Pending(native) => {
                    return TransferDestinationReadback::Pending(
                        PendingTransferDestination {
                            native: TransferNativePending::Channel(native),
                            ..pending
                        },
                    );
                }
                NativeChannelStartReadback::Unknown => {
                    return TransferDestinationReadback::Unknown { operation };
                }
                NativeChannelStartReadback::Started(witness) => {
                    let snapshot = projector.project_channel_started(
                        &witness,
                        pending.context.clone(),
                        &pending.permit.expected,
                    );
                    (
                        SelectedNativeWitness::Channel {
                            native: witness,
                            context: pending.context.clone(),
                        },
                        snapshot,
                    )
                }
            },
        };
        let captured = (|| {
            let snapshot = snapshot?;
            if witness.correlation() != pending.permit.execution_id
                || witness.context() != pending.context
            {
                return Err(DriverError::Invalid);
            }
            let request = ObservedCommand {
                execution_id: pending.permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: witness.context(),
                    first_position: snapshot.position.clone(),
                },
                snapshot,
            };
            let prepared = self
                .session
                .connected_observed_transfer(operation, &request)
                .map_err(DriverError::Transport)?;
            Ok(TransferStartedReport {
                witness,
                initial: pending.initial,
                operation,
                request,
                prepared,
                run: pending.run,
                epoch: pending.epoch,
            })
        })();
        match captured {
            Ok(report) => TransferDestinationReadback::Started(report),
            Err(_) => TransferDestinationReadback::Unknown { operation },
        }
    }
    pub async fn report_transfer_destination(
        &mut self,
        report: TransferStartedReport,
    ) -> TransferReportReturn {
        let result=async {
            self.current()?;self.fence.check(report.run,report.epoch)?;
            self.write(Transition::Transfer(T::Observation {operation:report.operation,request:StoredRequest {request:report.request,bytes:report.prepared.body().ok_or(DriverError::Invalid)?.to_vec()}})).await?;
            self.current()?;self.fence.check(report.run,report.epoch)?;
            let receipt=match report.prepared.send().await {Ok(r)=>r,Err(e)=>{self.mark_transfer_unknown(report.operation).await?;return Err(DriverError::Transport(e));}};
            self.write(Transition::Transfer(T::Receipt(receipt.clone()))).await?;
            if receipt.state!=TransferState::DestinationStarted || !receipt.ownership_committed || receipt.destination_execution_id!=Some(report.witness.correlation())
                || !matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==report.witness.context()) {return Err(DriverError::Invalid);}
            self.active_transfer=None;Ok(receipt)
        }.await;
        TransferReportReturn {
            witness: report.witness,
            initial: report.initial,
            result,
        }
    }
    pub async fn retry_transfer_report(
        &mut self,
        operation: Uuid,
        witness: &SelectedNativeWitness,
    ) -> Result<TransferReceipt, DriverError> {
        self.current()?;
        if self.recovered_transfers.contains(&operation)
            || self.live_owner != Some(witness.owner())
        {
            return Err(DriverError::Fenced);
        }
        let stored = self
            .transfer_record(operation)
            .and_then(|r| r.observation.as_ref())
            .ok_or(DriverError::Invalid)?;
        if stored.request.execution_id != witness.correlation()
            || !matches!(&stored.request.effect, ObservedEffect::Started {context,..} if *context==witness.context())
        {
            return Err(DriverError::Fenced);
        }
        let prepared = self
            .session
            .connected_observed_transfer(operation, &stored.request)
            .map_err(DriverError::Transport)?;
        if prepared.body() != Some(stored.bytes.as_slice()) {
            return Err(DriverError::Invalid);
        }
        let receipt = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::Transfer(T::Receipt(receipt.clone())))
            .await?;
        if receipt.state != TransferState::DestinationStarted
            || !receipt.ownership_committed
            || receipt.destination_execution_id != Some(witness.correlation())
            || !matches!(&receipt.observed, Some(ObservedEffect::Started {context,..}) if *context==witness.context())
        {
            return Err(DriverError::Invalid);
        }
        self.active_transfer = None;
        Ok(receipt)
    }
    pub async fn fail_transfer_destination_without_native(
        &mut self,
        authorization: TransferDestinationAuthorization,
    ) -> TransferFailureReturn {
        let result = async {
            self.current()?;
            self.fence.check(authorization.run, authorization.epoch)?;
            let operation = authorization.permit.operation_id;
            let request = ReportFailure {
                execution_id: authorization.permit.execution_id,
                kind: FailureKind::BeforeEffect,
            };
            let prepared = self
                .session
                .connected_transfer_destination_failed(operation, &request)
                .map_err(DriverError::Transport)?;
            self.write(Transition::Transfer(T::Failure {
                operation,
                request: StoredRequest {
                    request,
                    bytes: prepared
                        .body()
                        .ok_or(DriverError::Invalid)?
                        .to_vec(),
                },
            }))
            .await?;
            let receipt = match prepared.send().await {
                Ok(r) => r,
                Err(e) => {
                    self.mark_transfer_unknown(operation).await?;
                    return Err(DriverError::Transport(e));
                }
            };
            self.write(Transition::Transfer(T::Receipt(receipt.clone())))
                .await?;
            if !receipt.ownership_committed
                || receipt.target_failed_before_effect.as_ref().is_none_or(
                    |f| {
                        f.execution_id != authorization.permit.execution_id
                            || f.expected != authorization.permit.expected.fence
                    },
                )
            {
                return Err(DriverError::Unknown);
            }
            Ok(receipt)
        }
        .await;
        TransferFailureReturn {
            allocation: authorization.allocation,
            result,
        }
    }
}
fn transferred_context_matches(
    source: &PlaybackContext,
    target: &PlaybackContext,
) -> bool {
    if source.media_id() != target.media_id() {
        return false;
    }
    match (source, target) {
        (
            PlaybackContext::Ordinary { binding: old },
            PlaybackContext::Ordinary { binding: new },
        ) => {
            old.viewing_id == new.viewing_id
                && old.canonical_media_key == new.canonical_media_key
                && old.progress_policy == new.progress_policy
                && old.delivery_id != new.delivery_id
        }
        (
            PlaybackContext::FiniteChannel { ticket: old, .. },
            PlaybackContext::FiniteChannel { ticket: new, .. },
        ) => {
            old.channel_id == new.channel_id
                && old.session_id == new.session_id
                && old.occurrence_id == new.occurrence_id
                && old.directive_id != new.directive_id
        }
        (
            PlaybackContext::PersonalChannel { ticket: old, .. },
            PlaybackContext::PersonalChannel { ticket: new, .. },
        ) => {
            old.ticket.channel_id == new.ticket.channel_id
                && old.ticket.session_id == new.ticket.session_id
                && old.ticket.occurrence_id == new.ticket.occurrence_id
                && old.viewing_binding == new.viewing_binding
                && old.ticket.directive_id != new.ticket.directive_id
        }
        _ => false,
    }
}
