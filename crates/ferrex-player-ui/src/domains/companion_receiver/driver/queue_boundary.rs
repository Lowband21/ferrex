//! Original receiver EOF, first decisions and target-stage facts. No phone grant.
use super::super::{
    journal::BoundaryTransition as Boundary, projection::ProjectedEof,
};
use super::*;
#[derive(Debug)]
pub struct NormalEofDelegation {
    operation_id: Uuid,
    scope: journal::Scope,
    eof: IdentifiedObservation,
    normal_request_bytes: Vec<u8>,
    native_owner: NativeOwnerIdentity,
    playback_attempt: u64,
    run: Uuid,
    epoch: u64,
}
impl NormalEofDelegation {
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub fn scope(&self) -> &journal::Scope {
        &self.scope
    }
    pub fn eof(&self) -> &IdentifiedObservation {
        &self.eof
    }
    pub fn normal_request_bytes(&self) -> &[u8] {
        &self.normal_request_bytes
    }
    pub fn native_owner(&self) -> NativeOwnerIdentity {
        self.native_owner
    }
    pub fn playback_attempt(&self) -> u64 {
        self.playback_attempt
    }
}
#[derive(Debug)]
pub struct NormalEofContinuation {
    operation: Uuid,
    scope: journal::Scope,
    owner: NativeOwnerIdentity,
    attempt: u64,
    run: Uuid,
    epoch: u64,
}
impl NormalEofContinuation {
    pub fn native_owner(&self) -> NativeOwnerIdentity {
        self.owner
    }
    pub fn playback_attempt(&self) -> u64 {
        self.attempt
    }
    pub fn scope(&self) -> &journal::Scope {
        &self.scope
    }
}
#[derive(Debug)]
pub struct AwaitQueueRuntime {
    operation: Uuid,
    run: Uuid,
    epoch: u64,
    contexts: Vec<ContextKind>,
}
impl AwaitQueueRuntime {
    pub fn operation(&self) -> Uuid {
        self.operation
    }
    pub fn contexts(&self) -> &[ContextKind] {
        &self.contexts
    }
}
#[derive(Debug)]
pub enum QueueEofDecision {
    Advance(NormalEofDelegation),
    Await(AwaitQueueRuntime),
    Facts(QueueBoundaryReceipt),
}
#[derive(Debug)]
pub struct QueueEofReturn {
    pub captured: ProjectedEof,
    pub result: Result<QueueEofDecision, DriverError>,
}
impl Driver {
    pub(super) fn closed_boundary_packet(
        &self,
        proof: &RetiredExecutor,
        fence: &ReceiverFence,
    ) -> Result<RetiredExecutorQuiescence, DriverError> {
        let executor = self
            .durable
            .executor
            .as_ref()
            .filter(|e| e.instance_id == proof.executor_instance_id())
            .or_else(|| {
                self.durable
                    .closed_executors
                    .as_ref()?
                    .get(&proof.executor_instance_id())
            })
            .ok_or(DriverError::RecoveryRequired)?;
        if proof.scope() != &self.durable.scope
            || fence.incarnation != self.identity.incarnation
            || fence.local_generation != proof.native_owner().generation().get()
            || executor.local_generation != fence.local_generation
            || executor.native_owner_id != proof.native_owner().instance_id()
            || executor.run_id != self.identity.run_id
            || executor.client_device_id != self.identity.client_device_id
            || executor.closed_at != Some(proof.dispatch_barrier())
            || executor.dispatch_sequence != proof.dispatch_barrier()
        {
            return Err(DriverError::Fenced);
        }
        Ok(RetiredExecutorQuiescence {
            witness_id: proof.witness_id(),
            executor_instance_id: proof.executor_instance_id(),
            dispatch_barrier: proof.dispatch_barrier(),
            drained_through: proof.drained_through(),
        })
    }
    pub async fn submit_queue_eof(
        &mut self,
        captured: ProjectedEof,
        eof: IdentifiedObservation,
        normal_request_bytes: Vec<u8>,
        proof: &RetiredExecutor,
    ) -> QueueEofReturn {
        let result = async {
            self.current()?;
            let epoch = self.fence.local_gate();
            let run = self.identity.run_id;
            if self.active.is_some()
                || self.active_transfer.is_some()
                || self.has_unresolved_recovery()
                || captured.native().owner() != proof.native_owner()
            {
                return Err(DriverError::RecoveryRequired);
            }
            admit_original_eof(
                &eof,
                &captured.snapshot,
                self.identity.client_device_id,
                captured
                    .native()
                    .readback()
                    .binding
                    .ordinary_viewing_revision(),
            )?;
            let quiescence =
                self.closed_boundary_packet(proof, &captured.snapshot.fence)?;
            let caps = self.read_connected_capabilities().await?;
            if caps.version != 1
                || !caps.target_state
                || !caps.command_lifecycle
                || !caps.queue
                || captured.snapshot.context.as_ref().is_none_or(|context| {
                    !caps.contexts.contains(&context.kind())
                })
                || [ActionKind::QueueMove, ActionKind::QueueRemove]
                    .iter()
                    .any(|a| !caps.actions.contains(a))
            {
                return Err(DriverError::Unavailable);
            }
            let queue = self
                .session
                .connected_receiver_queue(self.identity.incarnation)
                .map_err(DriverError::Transport)?
                .send()
                .await
                .map_err(DriverError::Transport)?;
            self.current()?;
            self.fence.check(run, epoch)?;
            if queue.version != 1
                || queue.boundary_pending
                || queue.revision > i64::MAX as u64
            {
                return Err(DriverError::RecoveryRequired);
            }
            let issued_at = chrono::Utc::now();
            let operation = Uuid::now_v7();
            let request = SubmitQueueBoundary {
                version: 1,
                operation_id: operation,
                issued_at,
                expires_at: issued_at + chrono::Duration::seconds(30),
                expected_queue_revision: queue.revision,
                expected: captured.snapshot.expected(),
                snapshot: captured.snapshot.clone(),
                eof: eof.clone(),
                closed_executor: quiescence,
            };
            let prepared = self
                .session
                .connected_queue_eof(self.identity.incarnation, &request)
                .map_err(DriverError::Transport)?;
            let bytes = prepared.body().ok_or(DriverError::Invalid)?.to_vec();
            self.write(Transition::Boundary(Boundary::Submitted {
                request: StoredRequest { request, bytes },
                normal_request_bytes: normal_request_bytes.clone(),
            }))
            .await?;
            self.current()?;
            self.fence.check(run, epoch)?;
            self.write(Transition::Boundary(Boundary::SubmitDispatched(
                operation,
            )))
            .await?;
            self.current()?;
            self.fence.check(run, epoch)?;
            let reply = match prepared.send().await {
                Ok(reply) => reply,
                Err(e) => {
                    self.write(Transition::Boundary(Boundary::Unknown(
                        operation,
                    )))
                    .await?;
                    return Err(DriverError::Transport(e));
                }
            };
            let receipt = match &reply {
                QueueBoundaryReply::AdvanceNormally { receipt }
                | QueueBoundaryReply::AwaitRuntime { receipt }
                | QueueBoundaryReply::Facts { receipt } => receipt.clone(),
                QueueBoundaryReply::Prepare { .. } => {
                    self.write(Transition::Boundary(Boundary::Unknown(
                        operation,
                    )))
                    .await?;
                    return Err(DriverError::Invalid);
                }
            };
            self.write(Transition::Boundary(Boundary::Receipt(
                receipt.clone(),
            )))
            .await?;
            self.current()?;
            self.fence.check(run, epoch)?;
            match reply {
                QueueBoundaryReply::AdvanceNormally { .. } => {
                    self.write(Transition::Boundary(
                        Boundary::NormalDelegated(operation),
                    ))
                    .await?;
                    self.current()?;
                    self.fence.check(run, epoch)?;
                    Ok(QueueEofDecision::Advance(NormalEofDelegation {
                        operation_id: operation,
                        scope: self.durable.scope.clone(),
                        eof,
                        normal_request_bytes,
                        native_owner: captured.native().owner(),
                        playback_attempt: captured.native().attempt(),
                        run,
                        epoch,
                    }))
                }
                QueueBoundaryReply::AwaitRuntime { .. }
                    if receipt.state == QueueBoundaryState::Selected
                        && receipt.eof_accepted
                        && !matches!(
                            receipt.choice,
                            QueueBoundaryChoice::AdvanceNormally
                        )
                        && receipt.execution_id.is_none() =>
                {
                    Ok(QueueEofDecision::Await(AwaitQueueRuntime {
                        operation,
                        run,
                        epoch,
                        contexts: caps.contexts,
                    }))
                }
                QueueBoundaryReply::Facts { .. } => {
                    Ok(QueueEofDecision::Facts(receipt))
                }
                _ => Err(DriverError::Invalid),
            }
        }
        .await;
        QueueEofReturn { captured, result }
    }
    pub fn admits_normal_eof_delegate(
        &self,
        delegate: &NormalEofDelegation,
    ) -> bool {
        self.current().is_ok() && self.owns_normal_eof_delegate(delegate)
    }
    pub fn owns_normal_eof_delegate(
        &self,
        delegate: &NormalEofDelegation,
    ) -> bool {
        delegate.run == self.identity.run_id
            && delegate.scope == self.durable.scope
            && self
                .durable
                .boundaries
                .as_ref()
                .and_then(|records| records.get(&delegate.operation_id))
                .is_some_and(|record| {
                    record.normal_delegated
                        && record.normal_receipt.is_none()
                        && self.durable.boundary_executor(record).is_some_and(
                            |executor| {
                                executor.native_owner_id
                                    == delegate.native_owner.instance_id()
                                    && executor.local_generation
                                        == delegate
                                            .native_owner
                                            .generation()
                                            .get()
                                    && executor.run_id == delegate.run
                            },
                        )
                        && record.submitted.request.eof == delegate.eof
                        && record.normal_request_bytes
                            == delegate.normal_request_bytes
                })
    }
    pub fn admits_normal_eof_continuation(
        &self,
        value: &NormalEofContinuation,
    ) -> bool {
        self.current().is_ok()
            && self.fence.check(value.run, value.epoch).is_ok()
            && value.scope == self.durable.scope
            && self
                .durable
                .boundaries
                .as_ref()
                .and_then(|r| r.get(&value.operation))
                .is_some_and(|r| {
                    r.normal_delegated && r.normal_receipt.is_some()
                })
    }
    /// GET returns only original boundary facts. It cannot create Await or Advance.
    pub async fn reconcile_queue_boundary(
        &mut self,
        operation: Uuid,
    ) -> Result<QueueBoundaryReceipt, DriverError> {
        self.current()?;
        if self
            .durable
            .boundaries
            .as_ref()
            .is_none_or(|records| !records.contains_key(&operation))
        {
            return Err(DriverError::Invalid);
        }
        let receipt = self
            .session
            .connected_queue_boundary(operation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Boundary(Boundary::Receipt(receipt.clone())))
            .await?;
        Ok(receipt)
    }
}
fn admit_original_eof(
    eof: &IdentifiedObservation,
    snapshot: &ReceiverSnapshot,
    device: Uuid,
    row_baseline: Option<u64>,
) -> Result<(), DriverError> {
    use ferrex_core::api::types::channels::{
        ChannelAdvanceReason, ChannelCommand, PersonalChannelCommand,
        PersonalCompletionReason,
    };
    let position = snapshot.position.as_ref().ok_or(DriverError::Invalid)?;
    let valid = match (eof, snapshot.context.as_ref()) {
        (
            IdentifiedObservation::Ordinary { request },
            Some(PlaybackContext::Ordinary { binding }),
        ) => {
            request.binding == *binding
                && row_baseline.is_some_and(|baseline| {
                    request.expected_viewing_revision >= baseline
                })
                && request.expected_viewing_revision >= binding.revision
                && request.expected_viewing_revision <= i64::MAX as u64
                && request.binding.device_id == device
                && request.terminal
                    == ferrex_core::domain::watch::OrdinaryViewingTerminal::Eof
                && !request.command_id.is_nil()
                && request.local_engine_generation > 0
                && request.event_sequence > 0
                && request.position_ms == position.position_ms
                && request.duration_ms == position.duration_ms
        }
        (
            IdentifiedObservation::FiniteChannel { request },
            Some(PlaybackContext::FiniteChannel { ticket, .. }),
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && matches!(&request.command,
                ChannelCommand::Advance {ticket:actual,reason:ChannelAdvanceReason::Eof,observation:Some(o)} if actual==ticket && o.ticket==*ticket
                    && o.local_engine_generation>0 && o.event_sequence>0 && o.position_ms==position.position_ms && o.duration_ms==position.duration_ms)
        }
        (
            IdentifiedObservation::PersonalChannel { request },
            Some(PlaybackContext::PersonalChannel { ticket, .. }),
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && matches!(&request.command,
                PersonalChannelCommand::CompleteItem {ticket:actual,reason:PersonalCompletionReason::Eof,observation:o} if actual==ticket && o.ticket==*ticket
                    && o.local_engine_generation>0 && o.event_sequence>0 && o.position_ms==position.position_ms && o.duration_ms==position.duration_ms)
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(DriverError::Invalid)
    }
}

use super::super::projection::ProjectedEmptyRuntime;
use ferrex_player_playback::{
    companion_receiver::{
        AllocatedNativeRuntime, NativeChannelStartReadback,
        NativeStartReadback, PendingNativeChannelStart, PendingNativeStart,
        ReceiverPlaybackContext as NativeContext,
    },
    contract::PlaybackSource,
};
#[derive(Debug)]
pub struct AuthorizedQueueStart {
    permit: QueueBoundaryPermit,
    allocation: AllocatedNativeRuntime,
    context: PlaybackContext,
    initial: u64,
    resume: u64,
    deadline: Instant,
    run: Uuid,
    epoch: u64,
}
impl AuthorizedQueueStart {
    pub fn operation(&self) -> Uuid {
        self.permit.operation_id
    }
}
#[derive(Debug)]
pub enum QueuePreparation {
    Load(AuthorizedQueueStart),
    Facts {
        allocation: AllocatedNativeRuntime,
        receipt: QueueBoundaryReceipt,
    },
}
#[derive(Debug)]
enum QueueNativePending {
    Ordinary(PendingNativeStart),
    Channel(PendingNativeChannelStart),
}
#[derive(Debug)]
pub struct PendingQueueStart {
    permit: QueueBoundaryPermit,
    native: QueueNativePending,
    initial: u64,
    run: Uuid,
    epoch: u64,
}
impl PendingQueueStart {
    pub fn abandon(self, player: &mut PlayerDomainState) {
        match self.native {
            QueueNativePending::Ordinary(p) => {
                player.abandon_companion_start(p)
            }
            QueueNativePending::Channel(p) => {
                player.abandon_companion_channel_start(p)
            }
        }
    }
}
#[derive(Debug)]
pub struct QueueStartedReport {
    pub(super) witness: SelectedNativeWitness,
    pub(super) initial: u64,
    operation: Uuid,
    request: ObservedCommand,
    prepared: PreparedCompanion<QueueBoundaryReceipt>,
    run: Uuid,
    epoch: u64,
}
#[derive(Debug)]
pub enum QueueExecutionReadback {
    Pending(PendingQueueStart),
    Started(QueueStartedReport),
    Unknown { operation: Uuid },
}
#[derive(Debug)]
pub struct QueueReportReturn {
    pub witness: SelectedNativeWitness,
    pub initial: u64,
    pub result: Result<QueueBoundaryReceipt, DriverError>,
}
#[derive(Debug)]
pub struct QueueFailureReturn {
    pub allocation: AllocatedNativeRuntime,
    pub result: Result<QueueBoundaryReceipt, DriverError>,
}
impl Driver {
    pub async fn prepare_queue_runtime(
        &mut self,
        awaiting: AwaitQueueRuntime,
        allocation: AllocatedNativeRuntime,
        projected: ProjectedEmptyRuntime,
    ) -> Result<QueuePreparation, DriverError> {
        self.current()?;
        self.fence.check(awaiting.run, awaiting.epoch)?;
        let original = self
            .durable
            .boundaries
            .as_ref()
            .and_then(|records| records.get(&awaiting.operation))
            .ok_or(DriverError::Invalid)?;
        if original.unknown
            || original.preparation.is_some()
            || original.permit.is_some()
            || allocation.owner() != projected.native.owner()
            || original.receipt.as_ref().is_none_or(|r| {
                r.state != QueueBoundaryState::Selected || !r.eof_accepted
            })
        {
            return Err(DriverError::Fenced);
        }
        let choice = original.receipt.as_ref().unwrap().choice.clone();
        let request = PrepareQueueBoundary {
            version: 1,
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            runtime: projected.snapshot.clone(),
        };
        let prepared = self
            .session
            .connected_prepare_queue_boundary(awaiting.operation, &request)
            .map_err(DriverError::Transport)?;
        let bytes = prepared.body().ok_or(DriverError::Invalid)?.to_vec();
        self.write(Transition::Boundary(Boundary::Prepare {
            operation: awaiting.operation,
            request: StoredRequest { request, bytes },
        }))
        .await?;
        self.current()?;
        self.fence.check(awaiting.run, awaiting.epoch)?;
        let reply = match prepared.send().await {
            Ok(r) => r,
            Err(e) => {
                self.write(Transition::Boundary(Boundary::Unknown(
                    awaiting.operation,
                )))
                .await?;
                return Err(DriverError::Transport(e));
            }
        };
        let (receipt, permit) = match reply {
            QueueBoundaryReply::Prepare { receipt, permit } => {
                (receipt, Some(permit))
            }
            QueueBoundaryReply::Facts { receipt } => (receipt, None),
            _ => {
                self.write(Transition::Boundary(Boundary::Unknown(
                    awaiting.operation,
                )))
                .await?;
                return Err(DriverError::Invalid);
            }
        };
        self.write(Transition::Boundary(Boundary::Receipt(receipt.clone())))
            .await?;
        self.current()?;
        self.fence.check(awaiting.run, awaiting.epoch)?;
        let Some(permit) = permit else {
            return Ok(QueuePreparation::Facts {
                allocation,
                receipt,
            });
        };
        if permit.operation_id != awaiting.operation
            || permit.execution_id.is_nil()
            || permit.expected != projected.snapshot.expected()
        {
            self.write(Transition::Boundary(Boundary::Unknown(
                awaiting.operation,
            )))
            .await?;
            return Err(DriverError::Invalid);
        }
        let (context, initial, resume) =
            selected_start::admit_prepared_context(
                &permit.prepared,
                self.identity.client_device_id,
            )?;
        let choice_matches = match (&choice, &context) {
            (
                QueueBoundaryChoice::StartEntry { entry },
                PlaybackContext::Ordinary { binding },
            ) => {
                matches!(&entry.target,StartTarget::OrdinaryMedia {media_id,..} if *media_id==binding.media_id)
            }
            (
                QueueBoundaryChoice::ResumeContinuation { context: kind },
                context,
            ) => *kind == context.kind(),
            _ => false,
        };
        if !choice_matches {
            self.write(Transition::Boundary(Boundary::Unknown(
                awaiting.operation,
            )))
            .await?;
            return Err(DriverError::Invalid);
        }
        let remaining = permit
            .expires_at
            .signed_duration_since(self.clock_server)
            .to_std()
            .map_err(|_| DriverError::Expired)?;
        let deadline = self
            .clock_started
            .checked_add(remaining)
            .ok_or(DriverError::Expired)?
            .min(Instant::now() + Duration::from_secs(15));
        self.write(Transition::Boundary(Boundary::Permit(permit.clone())))
            .await?;
        self.current()?;
        self.fence.check(awaiting.run, awaiting.epoch)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.write(Transition::Boundary(Boundary::Dispatch {
            operation: permit.operation_id,
            execution: permit.execution_id,
        }))
        .await?;
        self.current()?;
        self.fence.check(awaiting.run, awaiting.epoch)?;
        Ok(QueuePreparation::Load(AuthorizedQueueStart {
            permit,
            allocation,
            context,
            initial,
            resume,
            deadline,
            run: awaiting.run,
            epoch: awaiting.epoch,
        }))
    }
    pub async fn resolve_queue_source(
        &self,
        authorization: &AuthorizedQueueStart,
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
    pub fn dispatch_queue_start(
        &self,
        authorization: AuthorizedQueueStart,
        source: PlaybackSource,
        player: &mut PlayerDomainState,
    ) -> Result<PendingQueueStart, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if Instant::now() >= authorization.deadline {
            return Err(DriverError::Expired);
        }
        let native = match authorization.context {
            PlaybackContext::Ordinary { binding } => {
                QueueNativePending::Ordinary(
                    player
                        .submit_companion_ordinary_start(
                            authorization.allocation,
                            authorization.permit.execution_id,
                            binding,
                            source,
                            Duration::from_millis(authorization.resume),
                            authorization.deadline,
                        )
                        .map_err(|_| DriverError::Unknown)?,
                )
            }
            PlaybackContext::FiniteChannel { ticket, .. } => {
                QueueNativePending::Channel(
                    player
                        .submit_companion_channel_start(
                            authorization.allocation,
                            authorization.permit.execution_id,
                            NativeContext::FiniteChannel(ticket.into()),
                            source,
                            Duration::from_millis(authorization.resume),
                            authorization.deadline,
                        )
                        .map_err(|_| DriverError::Unknown)?,
                )
            }
            PlaybackContext::PersonalChannel { ticket, .. } => {
                QueueNativePending::Channel(
                    player
                        .submit_companion_channel_start(
                            authorization.allocation,
                            authorization.permit.execution_id,
                            NativeContext::PersonalChannel(ticket),
                            source,
                            Duration::from_millis(authorization.resume),
                            authorization.deadline,
                        )
                        .map_err(|_| DriverError::Unknown)?,
                )
            }
        };
        Ok(PendingQueueStart {
            permit: authorization.permit,
            native,
            initial: authorization.initial,
            run: authorization.run,
            epoch: authorization.epoch,
        })
    }
    pub fn observe_queue_start(
        &self,
        pending: PendingQueueStart,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
    ) -> QueueExecutionReadback {
        let operation = pending.permit.operation_id;
        if self.current().is_err()
            || self.fence.check(pending.run, pending.epoch).is_err()
        {
            pending.abandon(player);
            return QueueExecutionReadback::Unknown { operation };
        }
        let (witness, snapshot) = match pending.native {
            QueueNativePending::Ordinary(p) => {
                match player.read_companion_start(p) {
                    NativeStartReadback::Pending(p) => {
                        return QueueExecutionReadback::Pending(
                            PendingQueueStart {
                                native: QueueNativePending::Ordinary(p),
                                ..pending
                            },
                        );
                    }
                    NativeStartReadback::Unknown => {
                        return QueueExecutionReadback::Unknown { operation };
                    }
                    NativeStartReadback::Started(w) => {
                        let snapshot = projector
                            .project_started(&w, &pending.permit.expected);
                        (SelectedNativeWitness::Ordinary(w), snapshot)
                    }
                }
            }
            QueueNativePending::Channel(p) => match player
                .read_companion_channel_start(p)
            {
                NativeChannelStartReadback::Pending(p) => {
                    return QueueExecutionReadback::Pending(
                        PendingQueueStart {
                            native: QueueNativePending::Channel(p),
                            ..pending
                        },
                    );
                }
                NativeChannelStartReadback::Unknown => {
                    return QueueExecutionReadback::Unknown { operation };
                }
                NativeChannelStartReadback::Started(w) => {
                    let context = pending.permit.prepared.context();
                    let snapshot = projector.project_channel_started(
                        &w,
                        context.clone(),
                        &pending.permit.expected,
                    );
                    (
                        SelectedNativeWitness::Channel { native: w, context },
                        snapshot,
                    )
                }
            },
        };
        let report = (|| {
            self.current()?;
            self.fence.check(pending.run, pending.epoch)?;
            let snapshot = snapshot?;
            if witness.correlation() != pending.permit.execution_id
                || witness.context() != pending.permit.prepared.context()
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
                .connected_observed_queue_boundary(operation, &request)
                .map_err(DriverError::Transport)?;
            Ok(QueueStartedReport {
                witness,
                initial: pending.initial,
                operation,
                request,
                prepared,
                run: pending.run,
                epoch: pending.epoch,
            })
        })();
        match report {
            Ok(r) => QueueExecutionReadback::Started(r),
            Err(_) => QueueExecutionReadback::Unknown { operation },
        }
    }
    pub async fn report_queue_start(
        &mut self,
        report: QueueStartedReport,
    ) -> QueueReportReturn {
        let QueueStartedReport {
            witness,
            initial,
            operation,
            request,
            prepared,
            run,
            epoch,
        } = report;
        let result=async {
            self.current()?;self.fence.check(run,epoch)?;
            self.write(Transition::Boundary(Boundary::Observation {operation,request:StoredRequest {request:request.clone(),bytes:prepared.body().ok_or(DriverError::Invalid)?.to_vec()}})).await?;
            self.current()?;self.fence.check(run,epoch)?;
            let receipt=match prepared.send().await {Ok(r)=>r,Err(e)=>{self.write(Transition::Boundary(Boundary::Unknown(operation))).await?;return Err(DriverError::Transport(e));}};
            self.write(Transition::Boundary(Boundary::Receipt(receipt.clone()))).await?;
            if receipt.state!=QueueBoundaryState::Started || receipt.execution_id!=Some(witness.correlation())
                || !matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==witness.context()) {return Err(DriverError::Invalid);}
            self.current()?;self.fence.check(run,epoch)?;Ok(receipt)
        }.await;
        QueueReportReturn {
            witness,
            initial,
            result,
        }
    }
    /// Explicit retry of a report backed by the original in-process Started
    /// witness. Facts and cold metadata cannot supply this argument.
    pub async fn retry_queue_report(
        &mut self,
        operation: Uuid,
        witness: &SelectedNativeWitness,
    ) -> Result<QueueBoundaryReceipt, DriverError> {
        self.current()?;
        if self.live_owner != Some(witness.owner()) {
            return Err(DriverError::Fenced);
        }
        let stored = self
            .durable
            .boundaries
            .as_ref()
            .and_then(|m| m.get(&operation))
            .and_then(|r| r.observation.as_ref())
            .ok_or(DriverError::Invalid)?;
        if stored.request.execution_id != witness.correlation()
            || !matches!(&stored.request.effect, ObservedEffect::Started { context, .. } if *context == witness.context())
        {
            return Err(DriverError::Fenced);
        }
        let prepared = self
            .session
            .connected_observed_queue_boundary(operation, &stored.request)
            .map_err(DriverError::Transport)?;
        if prepared.body() != Some(stored.bytes.as_slice()) {
            return Err(DriverError::Invalid);
        }
        let receipt = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::Boundary(Boundary::Receipt(receipt.clone())))
            .await?;
        if receipt.state != QueueBoundaryState::Started
            || receipt.execution_id != Some(witness.correlation())
            || !matches!(&receipt.observed, Some(ObservedEffect::Started {context,..}) if *context==witness.context())
        {
            return Err(DriverError::Invalid);
        }
        Ok(receipt)
    }
    pub async fn fail_queue_without_native(
        &mut self,
        authorization: AuthorizedQueueStart,
    ) -> QueueFailureReturn {
        let operation = authorization.permit.operation_id;
        let result = async {
            self.current()?;
            self.fence.check(authorization.run, authorization.epoch)?;
            let request = ReportFailure {
                execution_id: authorization.permit.execution_id,
                kind: FailureKind::BeforeEffect,
            };
            let prepared = self
                .session
                .connected_failed_queue_boundary(operation, &request)
                .map_err(DriverError::Transport)?;
            self.write(Transition::Boundary(Boundary::Failure {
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
            self.current()?;
            self.fence.check(authorization.run, authorization.epoch)?;
            let receipt = match prepared.send().await {
                Ok(r) => r,
                Err(e) => {
                    self.write(Transition::Boundary(Boundary::Unknown(
                        operation,
                    )))
                    .await?;
                    return Err(DriverError::Transport(e));
                }
            };
            self.write(Transition::Boundary(Boundary::Receipt(
                receipt.clone(),
            )))
            .await?;
            if receipt.state != QueueBoundaryState::LoadFailedBeforeEffect
                || !receipt.eof_accepted
                || receipt.target_failed_before_effect.as_ref().is_none_or(
                    |fact| {
                        fact.execution_id != authorization.permit.execution_id
                            || fact.expected
                                != authorization.permit.expected.fence
                    },
                )
            {
                return Err(DriverError::Invalid);
            }
            Ok(receipt)
        }
        .await;
        QueueFailureReturn {
            allocation: authorization.allocation,
            result,
        }
    }
    pub async fn mark_queue_unknown(
        &mut self,
        operation: Uuid,
    ) -> Result<(), DriverError> {
        self.write(Transition::Boundary(Boundary::Unknown(operation)))
            .await
    }
}

impl Driver {
    /// A refreshed Full session reads only the original boundary's typed facts.
    pub async fn reconcile_retired_queue(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
    ) -> Result<RetiredQueueBoundaryFacts, DriverError> {
        if !self.fence.revoked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(DriverError::Fenced);
        }
        retirement::check_current_receiver(&self.durable.scope, &current)?;
        retirement::verify_server(&current, self.durable.scope.server_id)
            .await?;
        if self
            .durable
            .boundaries
            .as_ref()
            .is_none_or(|records| !records.contains_key(&operation))
        {
            return Err(DriverError::Invalid);
        }
        let facts = current
            .connected_retired_queue_boundary(
                operation,
                self.durable.scope.auth_session_id,
            )
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Boundary(Boundary::Retired(facts.clone())))
            .await?;
        Ok(facts)
    }
    pub async fn retire_queue_boundary(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
        proof: &RetiredExecutor,
    ) -> Result<RetiredQueueBoundaryFacts, DriverError> {
        if !self.fence.revoked.load(std::sync::atomic::Ordering::SeqCst)
            || proof.scope() != &self.durable.scope
        {
            return Err(DriverError::Fenced);
        }
        retirement::check_current_receiver(&self.durable.scope, &current)?;
        retirement::verify_server(&current, self.durable.scope.server_id)
            .await?;
        let record = self
            .durable
            .boundaries
            .as_ref()
            .and_then(|records| records.get(&operation))
            .ok_or(DriverError::Invalid)?;
        let original = self
            .durable
            .boundary_executor(record)
            .ok_or(DriverError::RecoveryRequired)?;
        if original.instance_id != proof.executor_instance_id()
            || original.native_owner_id != proof.native_owner().instance_id()
            || original.closed_at != Some(proof.dispatch_barrier())
            || original.dispatch_sequence != proof.dispatch_barrier()
            || original.run_id != self.identity.run_id
            || original.client_device_id != self.identity.client_device_id
        {
            return Err(DriverError::Fenced);
        }
        let expected = if record.target_runtime_known() {
            record
                .preparation
                .as_ref()
                .ok_or(DriverError::RecoveryRequired)?
                .request
                .runtime
                .fence
                .clone()
        } else {
            record.submitted.request.snapshot.fence.clone()
        };
        let request = if let Some(saved) = &record.retirement {
            saved.request.clone()
        } else {
            RetireQueueBoundary {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                original_auth_session_id: self.durable.scope.auth_session_id,
                execution_id: record
                    .receipt
                    .as_ref()
                    .and_then(|r| r.execution_id),
                expected,
                quiescence: RetiredExecutorQuiescence {
                    witness_id: proof.witness_id(),
                    executor_instance_id: proof.executor_instance_id(),
                    dispatch_barrier: proof.dispatch_barrier(),
                    drained_through: proof.drained_through(),
                },
            }
        };
        let prepared = current
            .connected_retire_queue_boundary(operation, &request)
            .map_err(DriverError::Transport)?;
        let bytes = prepared.body().ok_or(DriverError::Invalid)?.to_vec();
        if let Some(saved) = &record.retirement {
            if saved.bytes != bytes {
                return Err(DriverError::Invalid);
            }
        } else {
            self.write(Transition::Boundary(Boundary::RetirementPrepared {
                operation,
                request: StoredRequest { request, bytes },
            }))
            .await?;
        }
        if !self.durable.boundaries.as_ref().unwrap()[&operation]
            .retirement_dispatched
        {
            self.write(Transition::Boundary(Boundary::RetirementDispatched(
                operation,
            )))
            .await?;
        }
        retirement::check_current_receiver(&self.durable.scope, &current)?;
        let facts = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::Boundary(Boundary::Retired(facts.clone())))
            .await?;
        Ok(facts)
    }
}

impl Driver {
    pub async fn acknowledge_accepted_eof(
        &mut self,
        operation: Uuid,
        receipt: journal::NormalObservationReceipt,
    ) -> Result<(), DriverError> {
        self.write(Transition::Boundary(Boundary::AcceptedAcknowledged {
            operation,
            receipt,
        }))
        .await
    }
    pub async fn acknowledge_normal_eof(
        &mut self,
        delegate: NormalEofDelegation,
        receipt: journal::NormalEofReceipt,
    ) -> Result<Option<NormalEofContinuation>, DriverError> {
        if !self.owns_normal_eof_delegate(&delegate) {
            return Err(DriverError::Fenced);
        }
        let continuation =
            matches!(delegate.eof, IdentifiedObservation::Ordinary { .. })
                .then(|| NormalEofContinuation {
                    operation: delegate.operation_id,
                    scope: delegate.scope.clone(),
                    owner: delegate.native_owner,
                    attempt: delegate.playback_attempt,
                    run: delegate.run,
                    epoch: delegate.epoch,
                });
        self.write(Transition::Boundary(Boundary::NormalAcknowledged {
            operation: delegate.operation_id,
            receipt,
        }))
        .await?;
        Ok(continuation)
    }
}

#[cfg(test)]
mod tests;
