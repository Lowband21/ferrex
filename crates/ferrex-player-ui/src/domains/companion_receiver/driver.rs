//! Feature-owned durable operation driver. Foundation supplies actual snapshots
//! and routes tasks; it does not implement this authorization/recovery reducer.
use super::{
    Receiver, ReceiverIdentity,
    journal::{
        self, Journal, JournalError, Snapshot, StoredRequest, Transition,
    },
    projection::{ProjectedSnapshot, SnapshotProjector},
};
use ferrex_core::api::types::companion::connected::*;
use ferrex_player_api::companion::{
    CompanionError, CompanionSession, PreparedCompanion,
};
use ferrex_player_playback::{
    PlayerDomainState,
    companion_receiver::{
        ConfirmedNativeControl, NativeAction, NativeBinding,
        NativeControlReadback, NativeEffect, NativeExecutorQuiescence,
        NativeOwnerIdentity, PendingNativeControl, ReceiverReadback,
    },
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
mod retirement;
mod selected_start;
pub use retirement::PendingRetirement;
pub use selected_start::{
    AuthorizedSelectedStart, PendingSelectedStart, SelectedExecutionReadback,
    SelectedFailureReturn, SelectedReportReturn, SelectedStartedReport,
};

#[derive(Debug, Clone)]
pub struct EffectFence {
    run_id: Uuid,
    epoch: Arc<AtomicU64>,
    revoked: Arc<AtomicBool>,
}
impl EffectFence {
    pub(super) fn new(run_id: Uuid) -> Self {
        Self {
            run_id,
            epoch: Arc::new(AtomicU64::new(1)),
            revoked: Arc::new(AtomicBool::new(false)),
        }
    }
    /// Cheap synchronous local intent fence, available while a task owns Driver.
    pub fn invalidate(&self) {
        if self
            .epoch
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                n.checked_add(1)
            })
            .is_err()
        {
            self.revoke();
        }
    }
    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
    }
    pub(super) fn local_gate(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }
    pub(super) fn check(
        &self,
        run: Uuid,
        epoch: u64,
    ) -> Result<(), DriverError> {
        if self.revoked.load(Ordering::SeqCst)
            || run != self.run_id
            || epoch != self.epoch.load(Ordering::SeqCst)
        {
            Err(DriverError::Fenced)
        } else {
            Ok(())
        }
    }
}
#[derive(Debug)]
pub enum DriverError {
    EpochSynchronizationRequired,
    Unavailable,
    Fenced,
    Busy,
    Invalid,
    Expired,
    RecoveryRequired,
    Journal(JournalError),
    Transport(CompanionError),
    Unknown,
}
impl From<JournalError> for DriverError {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}
#[derive(Debug)]
pub struct ReceivedOperation {
    operation: Uuid,
    run: Uuid,
}
#[derive(Debug)]
pub struct AcknowledgedEpoch {
    pub(super) run: Uuid,
    pub(super) incarnation: Uuid,
    pub(super) epoch: u64,
    pub(super) local_gate: u64,
    pub(super) snapshot_sequence: Option<u64>,
}
#[derive(Debug)]
pub struct PresenceLease {
    pub(super) run: Uuid,
    pub(super) incarnation: Uuid,
    pub(super) deadline: Instant,
}
impl PendingExecution {
    pub fn native_handle(self) -> PendingNativeControl {
        self.native
    }
    pub fn native_binding(&self) -> &NativeBinding {
        self.native.binding()
    }
    pub fn run_id(&self) -> Uuid {
        self.authorization.run
    }
}
/// No Clone/Deserialize/public constructor. Only this process's original POST
/// response plus durable Permit/Dispatch acknowledgements creates this value.
#[derive(Debug)]
pub struct AuthorizedExecution {
    permit: ExecutionPermit,
    binding: NativeBinding,
    action: NativeAction,
    deadline: Instant,
    run: Uuid,
    epoch: u64,
    baseline: Option<ConfirmedPosition>,
    owner: NativeOwnerIdentity,
}
/// Original executor plus its durable closed dispatch barrier. This is native
/// drain evidence, not a statement that the old command had no effect.
#[derive(Debug)]
pub struct RetiredExecutor {
    scope: journal::Scope,
    witness_id: Uuid,
    executor_instance_id: Uuid,
    dispatch_barrier: u64,
    native: NativeExecutorQuiescence,
}
impl RetiredExecutor {
    pub fn scope(&self) -> &journal::Scope {
        &self.scope
    }
    pub fn witness_id(&self) -> Uuid {
        self.witness_id
    }
    pub fn executor_instance_id(&self) -> Uuid {
        self.executor_instance_id
    }
    pub fn dispatch_barrier(&self) -> u64 {
        self.dispatch_barrier
    }
    pub fn drained_through(&self) -> u64 {
        self.dispatch_barrier
    }
    pub fn native_owner(&self) -> NativeOwnerIdentity {
        self.native.owner()
    }
    /// Re-enrollment may consume this only after same account/origin/device and
    /// original-native-owner checks. It neither loads media nor grants control.
    pub fn into_native_quiescence(self) -> NativeExecutorQuiescence {
        self.native
    }
}
#[derive(Debug)]
pub struct PendingExecution {
    authorization: AuthorizedExecution,
    native: PendingNativeControl,
}
#[derive(Debug)]
pub enum ExecutionReadback {
    Pending(PendingExecution),
    Confirmed {
        authorization: AuthorizedExecution,
        witness: ConfirmedNativeControl,
    },
    Unknown {
        operation: Uuid,
    },
}
/// Immutable report captured synchronously from one native observation. No
/// caller can replace its sample/snapshot while durable IO or HTTP is pending.
#[derive(Debug)]
pub struct PendingObservedReport {
    operation: Uuid,
    run: Uuid,
    epoch: u64,
    request: ObservedCommand,
    prepared: PreparedCompanion<CommandReceipt>,
}
#[derive(Debug)]
pub struct Driver {
    session: CompanionSession,
    identity: ReceiverIdentity,
    fence: EffectFence,
    journal: Journal,
    durable: Snapshot,
    active: Option<Uuid>,
    recovered: HashSet<Uuid>,
    acknowledged: HashSet<Uuid>,
    clock_server: chrono::DateTime<chrono::Utc>,
    clock_started: Instant,
    lease_deadline: Instant,
    live_owner: Option<NativeOwnerIdentity>,
}
impl Driver {
    pub async fn open(
        receiver: &Receiver,
        root: PathBuf,
    ) -> Result<Self, DriverError> {
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        let (journal, durable) =
            Journal::open(root, journal::Scope::from(receiver.identity()))
                .await?;
        Self::from_journal(receiver, journal, durable)
    }
    pub(super) fn from_journal(
        receiver: &Receiver,
        journal: Journal,
        durable: Snapshot,
    ) -> Result<Self, DriverError> {
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        if durable.scope != journal::Scope::from(receiver.identity()) {
            return Err(DriverError::Fenced);
        }
        let recovered = durable
            .records
            .iter()
            .filter(|(_, record)| {
                !record
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| terminal(receipt.execution))
            })
            .map(|(id, _)| *id)
            .collect();
        Ok(Self {
            session: receiver.session.clone(),
            identity: receiver.identity.clone(),
            fence: receiver.effect_fence.clone(),
            journal,
            durable,
            active: None,
            recovered,
            acknowledged: HashSet::new(),
            clock_server: receiver.clock_server,
            clock_started: receiver.clock_started,
            lease_deadline: receiver.lease_deadline,
            live_owner: None,
        })
    }
    pub fn fence(&self) -> EffectFence {
        self.fence.clone()
    }
    pub(super) fn enrollment_journal(&self) -> &Journal {
        &self.journal
    }
    /// Keep the original object on failure. Changing its receiver happens only
    /// after the factual new scope is ready and the native boundary is consumed.
    pub(super) fn rebound(
        mut self,
        receiver: &Receiver,
        durable: Snapshot,
    ) -> Result<Self, (Self, DriverError)> {
        if receiver.check_current().is_err()
            || durable.scope != journal::Scope::from(receiver.identity())
        {
            return Err((self, DriverError::Fenced));
        }
        self.session = receiver.session.clone();
        self.identity = receiver.identity.clone();
        self.fence = receiver.effect_fence.clone();
        self.durable = durable;
        self.active = None;
        self.recovered = self.durable.records.keys().copied().collect();
        self.acknowledged.clear();
        self.clock_server = receiver.clock_server;
        self.clock_started = receiver.clock_started;
        self.lease_deadline = receiver.lease_deadline;
        self.live_owner = None;
        Ok(self)
    }
    pub fn cursor(&self) -> u64 {
        self.durable.cursor
    }
    pub fn active_operation(&self) -> Option<Uuid> {
        self.active
    }
    async fn bind_executor(
        &mut self,
        owner: NativeOwnerIdentity,
    ) -> Result<(), DriverError> {
        if self.live_owner == Some(owner) {
            return Ok(());
        }
        if self.durable.executor.is_some()
            || self
                .durable
                .records
                .values()
                .any(|record| record.dispatch_started)
        {
            // A cold process cannot backfill or take ownership of a historical
            // executor, even when its factual receipts are terminal.
            return Err(DriverError::RecoveryRequired);
        }
        self.write(Transition::AttachExecutor(journal::ExecutorRecord {
            instance_id: Uuid::new_v4(),
            native_owner_id: owner.instance_id(),
            local_generation: owner.generation().get(),
            run_id: self.identity.run_id,
            client_device_id: self.identity.client_device_id,
            dispatch_sequence: 0,
            closed_at: None,
        }))
        .await?;
        self.live_owner = Some(owner);
        Ok(())
    }
    /// Call only after the Runtime owns Driver again (all prior async feature
    /// work joined) and lower playback has closed/drained the original owner.
    pub async fn close_executor(
        &mut self,
        native: NativeExecutorQuiescence,
    ) -> Result<RetiredExecutor, DriverError> {
        let owner = native.owner();
        if !self.fence.revoked.load(Ordering::SeqCst)
            || self.live_owner != Some(owner)
        {
            return Err(DriverError::Fenced);
        }
        let executor = self
            .durable
            .executor
            .as_ref()
            .ok_or(DriverError::RecoveryRequired)?;
        if executor.native_owner_id != owner.instance_id()
            || executor.local_generation != owner.generation().get()
            || executor.run_id != self.identity.run_id
            || executor.client_device_id != self.identity.client_device_id
            || self.durable.records.values().any(|record| {
                record.dispatch_started && record.dispatch_sequence.is_none()
            })
        {
            return Err(DriverError::RecoveryRequired);
        }
        let instance_id = executor.instance_id;
        let dispatch_barrier = executor.dispatch_sequence;
        self.write(Transition::CloseExecutor {
            instance_id,
            dispatch_barrier,
        })
        .await?;
        Ok(RetiredExecutor {
            scope: self.durable.scope.clone(),
            witness_id: Uuid::now_v7(),
            executor_instance_id: instance_id,
            dispatch_barrier,
            native,
        })
    }
    pub async fn bootstrap_enrollment(
        &mut self,
    ) -> Result<AcknowledgedEpoch, DriverError> {
        use ferrex_core::api::types::companion::{
            PresenceState, ReceiverPlatform,
        };
        self.current()?;
        let started = Instant::now();
        let local_gate = self.fence.epoch.load(Ordering::SeqCst);
        let enrollment = self
            .session
            .connected_enrollment(self.identity.incarnation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.current()?;
        self.fence.check(self.identity.run_id, local_gate)?;
        if enrollment.version != 1
            || enrollment.receiver.incarnation != self.identity.incarnation
            || enrollment.receiver.device_session_id
                != self.identity.credentials.device_session_id
            || enrollment.receiver.client_device_id
                != self.identity.client_device_id
            || enrollment.receiver.platform != ReceiverPlatform::Iced
            || enrollment.receiver.state != PresenceState::Fresh
        {
            return Err(DriverError::Invalid);
        }
        let lease = enrollment
            .receiver
            .expires_at
            .signed_duration_since(enrollment.server_time)
            .to_std()
            .map_err(|_| DriverError::Expired)?
            .min(Duration::from_secs(30));
        let deadline =
            started.checked_add(lease).ok_or(DriverError::Expired)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.write(Transition::Enrolled(journal::EnrollmentSeed {
            control_epoch: enrollment.control_epoch,
            local_sequence: enrollment.local_sequence,
            snapshot_sequence: enrollment.snapshot_sequence,
        }))
        .await?;
        self.current()?;
        self.fence.check(self.identity.run_id, local_gate)?;
        self.lease_deadline = deadline;
        self.clock_server = enrollment.server_time;
        self.clock_started = started;
        Ok(AcknowledgedEpoch {
            run: self.identity.run_id,
            incarnation: self.identity.incarnation,
            epoch: enrollment.control_epoch,
            local_gate,
            snapshot_sequence: enrollment.snapshot_sequence,
        })
    }
    pub async fn publish(
        &mut self,
        snapshot: &ReceiverSnapshot,
    ) -> Result<(), DriverError> {
        self.current()?;
        self.session
            .connected_publish(self.identity.incarnation, snapshot)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.current()
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.durable
    }
    pub(super) fn has_no_original_executor(&self) -> bool {
        self.durable.executor.is_none()
            && self.durable.records.values().all(|record| {
                record.authorization.is_none() && !record.dispatch_started
            })
    }
    pub(super) fn no_executor_joined(&self) -> bool {
        self.live_owner.is_none()
            && self.durable.executor.is_none()
            && self
                .durable
                .records
                .values()
                .all(|record| !record.dispatch_started)
    }
    pub fn has_unresolved_recovery(&self) -> bool {
        !self.recovered.is_empty()
            || self
                .durable
                .epoch
                .as_ref()
                .is_some_and(|epoch| epoch.acknowledged.is_none())
    }
    fn current(&self) -> Result<(), DriverError> {
        if Instant::now() >= self.lease_deadline {
            return Err(DriverError::Expired);
        }
        self.fence.check(
            self.identity.run_id,
            self.fence.epoch.load(Ordering::SeqCst),
        )?;
        self.session.check_current().map_err(DriverError::Transport)
    }
    async fn write(
        &mut self,
        transition: Transition,
    ) -> Result<(), DriverError> {
        let result = self
            .journal
            .submit(self.durable.version, transition)?
            .finish()
            .await?;
        self.durable = result.snapshot;
        Ok(())
    }
    pub async fn poll(
        &mut self,
    ) -> Result<Vec<ReceivedOperation>, DriverError> {
        self.current()?;
        let capabilities = self
            .session
            .connected_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.version != 1 || !capabilities.command_lifecycle {
            return Err(DriverError::Unavailable);
        }
        let page = self
            .session
            .connected_events(self.identity.incarnation, self.durable.cursor)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.receive(page).await
    }
    pub async fn receive(
        &mut self,
        page: CommandEventPage,
    ) -> Result<Vec<ReceivedOperation>, DriverError> {
        self.current()?;
        let fresh: Vec<_> = page
            .events
            .iter()
            .filter(|event| {
                !self
                    .durable
                    .records
                    .contains_key(&event.receipt.operation_id)
            })
            .map(|event| event.receipt.operation_id)
            .collect();
        self.write(Transition::Received(page)).await?;
        self.current()?;
        Ok(fresh
            .into_iter()
            .filter(|operation| {
                self.durable.records[operation].delivery.receipt.execution
                    == Execution::Pending
            })
            .map(|operation| ReceivedOperation {
                operation,
                run: self.identity.run_id,
            })
            .collect())
    }
    /// Delivery acknowledgement follows durable page/cursor intake. A dropped
    /// acknowledgement is read back by original operation ID, never reminted.
    pub async fn acknowledge(
        &mut self,
        received: &ReceivedOperation,
    ) -> Result<(), DriverError> {
        self.current()?;
        if received.run != self.identity.run_id
            || self.recovered.contains(&received.operation)
        {
            return Err(DriverError::RecoveryRequired);
        }
        let record = self
            .durable
            .records
            .get(&received.operation)
            .ok_or(DriverError::Invalid)?;
        let request = AcknowledgeDelivery {
            payload_digest: record.delivery.payload_digest.clone(),
        };
        let result = self
            .session
            .connected_delivered(received.operation, &request)
            .map_err(DriverError::Transport)?
            .send()
            .await;
        match result {
            Ok(receipt) => {
                self.write(Transition::Receipt(receipt)).await?;
                self.acknowledged.insert(received.operation);
                Ok(())
            }
            Err(error) => {
                self.write(Transition::Unknown(received.operation)).await?;
                Err(DriverError::Transport(error))
            }
        }
    }
    pub async fn authorize(
        &mut self,
        received: ReceivedOperation,
        projected: ProjectedSnapshot,
        owner: NativeOwnerIdentity,
    ) -> Result<AuthorizedExecution, DriverError> {
        self.current()?;
        let epoch = self.fence.epoch.load(Ordering::SeqCst);
        if self.active.is_some() {
            return Err(DriverError::Busy);
        }
        if self.has_unresolved_recovery() {
            return Err(DriverError::RecoveryRequired);
        }
        let ProjectedSnapshot { native, snapshot } = projected;
        if owner.generation() != native.snapshot.generation {
            return Err(DriverError::Fenced);
        }
        if received.run != self.identity.run_id
            || self.recovered.contains(&received.operation)
        {
            return Err(DriverError::RecoveryRequired);
        }
        if !self.acknowledged.contains(&received.operation) {
            self.acknowledge(&received).await?;
        }
        self.fence.check(received.run, epoch)?;
        let record = self
            .durable
            .records
            .get(&received.operation)
            .ok_or(DriverError::Invalid)?;
        if record.unknown
            || record.authorization.is_some()
            || record.permit.is_some()
        {
            return Err(DriverError::RecoveryRequired);
        }
        validate_native_snapshot(&self.identity, &native, &snapshot)?;
        if !compatible(&record.delivery.receipt.expected, &snapshot) {
            return Err(DriverError::Fenced);
        }
        let action = native_action(&record.delivery.receipt.action)?;
        if !snapshot
            .capabilities
            .actions
            .contains(&record.delivery.receipt.action.kind())
        {
            return Err(DriverError::Unavailable);
        }
        let capabilities = self
            .session
            .connected_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.version != 1
            || !capabilities.command_lifecycle
            || !capabilities
                .actions
                .contains(&record.delivery.receipt.action.kind())
            || snapshot.context.as_ref().is_none_or(|context| {
                !capabilities.contexts.contains(&context.kind())
            })
        {
            return Err(DriverError::Unavailable);
        }
        let request = AuthorizeCommand {
            payload_digest: record.delivery.payload_digest.clone(),
            snapshot: snapshot.clone(),
        };
        let prepared = self
            .session
            .connected_authorize(received.operation, &request)
            .map_err(DriverError::Transport)?;
        let stored = StoredRequest {
            request,
            bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
        };
        self.bind_executor(owner).await?;
        self.fence.check(received.run, epoch)?;
        self.active = Some(received.operation);
        self.write(Transition::Authorization {
            operation: received.operation,
            request: stored,
        })
        .await?;
        self.fence.check(received.run, epoch)?;
        self.current()?;
        let permit = match prepared.send().await {
            Ok(permit) => permit,
            Err(error) => {
                self.write(Transition::Unknown(received.operation)).await?;
                return Err(DriverError::Transport(error));
            }
        };
        if permit.operation_id != received.operation
            || permit.execution_id.is_nil()
            || permit.prepared.is_some()
            || permit.action
                != self.durable.records[&received.operation]
                    .delivery
                    .receipt
                    .action
            || !compatible(
                &snapshot.expected(),
                &ReceiverSnapshot {
                    fence: permit.expected.fence.clone(),
                    sequence: permit.expected.snapshot_sequence,
                    context: permit.expected.context.clone(),
                    ..snapshot.clone()
                },
            )
        {
            self.write(Transition::Unknown(received.operation)).await?;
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
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.write(Transition::Permit(permit.clone())).await?;
        self.fence.check(received.run, epoch)?;
        self.current()?;
        self.write(Transition::Dispatch {
            operation: received.operation,
            execution: permit.execution_id,
        })
        .await?;
        self.fence.check(received.run, epoch)?;
        self.current()?;
        Ok(AuthorizedExecution {
            permit,
            binding: native.binding,
            action,
            deadline,
            run: received.run,
            epoch,
            baseline: snapshot.position,
            owner,
        })
    }
    /// The feature consumes the durable live permit and applies the primitive.
    /// Foundation forwards the actual player; it does not manufacture an effect.
    pub fn dispatch(
        &mut self,
        mut authorization: AuthorizedExecution,
        playback: &mut PlayerDomainState,
        current: &ProjectedSnapshot,
    ) -> Result<PendingExecution, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if self.active != Some(authorization.permit.operation_id)
            || playback.native_owner_identity() != Some(authorization.owner)
            || Instant::now() >= authorization.deadline
            || !compatible(&authorization.permit.expected, &current.snapshot)
        {
            return Err(DriverError::Fenced);
        }
        authorization.baseline = current.snapshot.position.clone();
        let native = playback
            .submit_companion_control(
                authorization.binding.clone(),
                authorization.permit.execution_id,
                authorization.action.clone(),
                authorization.deadline,
            )
            .map_err(|_| DriverError::Unknown)?;
        Ok(PendingExecution {
            authorization,
            native,
        })
    }
    pub fn observe(
        &mut self,
        pending: PendingExecution,
        playback: &mut PlayerDomainState,
    ) -> ExecutionReadback {
        let operation = pending.authorization.permit.operation_id;
        if self.current().is_err()
            || self
                .fence
                .check(pending.authorization.run, pending.authorization.epoch)
                .is_err()
        {
            playback.abandon_companion_control(pending.native);
            return ExecutionReadback::Unknown { operation };
        }
        match playback.read_companion_control(pending.native) {
            NativeControlReadback::Pending(native) => {
                ExecutionReadback::Pending(PendingExecution {
                    authorization: pending.authorization,
                    native,
                })
            }
            NativeControlReadback::Confirmed(witness) => {
                ExecutionReadback::Confirmed {
                    authorization: pending.authorization,
                    witness,
                }
            }
            NativeControlReadback::Unknown => {
                ExecutionReadback::Unknown { operation }
            }
        }
    }
    pub fn prepare_report(
        &mut self,
        authorization: AuthorizedExecution,
        witness: ConfirmedNativeControl,
        projector: &mut SnapshotProjector,
        context: PlaybackContext,
        progress: Option<IdentifiedObservation>,
    ) -> Result<PendingObservedReport, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        let ProjectedSnapshot { native, snapshot } =
            projector.project_observation(&witness, context)?;
        validate_native_snapshot(&self.identity, &native, &snapshot)?;
        if witness.correlation != authorization.permit.execution_id
            || !witness.binding.admits_current(&native.binding)
            || witness.observed_at >= authorization.deadline
            || !compatible(&authorization.permit.expected, &snapshot)
        {
            return Err(DriverError::Fenced);
        }
        let effect = match witness.effect {
            NativeEffect::Paused(paused) => {
                ObservedEffect::PlaybackState { playing: !paused }
            }
            NativeEffect::Seek(position) => {
                let sample =
                    snapshot.position.clone().ok_or(DriverError::Invalid)?;
                if sample.event_sequence != witness.event_sequence.get()
                    || sample.position_ms != millis(position)?
                    || authorization.baseline.as_ref().is_none_or(|baseline| {
                        sample.event_sequence <= baseline.event_sequence
                    })
                {
                    return Err(DriverError::Invalid);
                }
                ObservedEffect::Seek { position: sample }
            }
            NativeEffect::Volume { level, muted } => ObservedEffect::Volume {
                volume: PlayerVolume {
                    level: volume_level(level)?,
                    muted,
                },
            },
            NativeEffect::Audio(id) => ObservedEffect::Audio {
                track_id: id.as_str().to_owned(),
            },
            NativeEffect::Subtitle(id) => ObservedEffect::Subtitle {
                track_id: id.map(|id| id.as_str().to_owned()),
            },
        };
        let row_baseline=match &native.binding.context {
            ferrex_player_playback::companion_receiver::ReceiverPlaybackContext::Ordinary(binding)=>Some(binding.revision),
            _=>None,
        };
        let progress = progress.filter(|linked| {
            linked_progress_matches_snapshot(linked, &snapshot, row_baseline)
        });
        let request = ObservedCommand {
            execution_id: authorization.permit.execution_id,
            progress,
            effect,
            snapshot,
        };
        let prepared = self
            .session
            .connected_observed(authorization.permit.operation_id, &request)
            .map_err(DriverError::Transport)?;
        Ok(PendingObservedReport {
            operation: authorization.permit.operation_id,
            run: authorization.run,
            epoch: authorization.epoch,
            request,
            prepared,
        })
    }
    pub async fn report(
        &mut self,
        pending: PendingObservedReport,
    ) -> Result<CommandReceipt, DriverError> {
        self.current()?;
        self.fence.check(pending.run, pending.epoch)?;
        let PendingObservedReport {
            operation,
            run,
            epoch,
            request,
            prepared,
        } = pending;
        self.write(Transition::Observation {
            operation,
            request: StoredRequest {
                request,
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
        })
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        match prepared.send().await {
            Ok(receipt) => {
                self.write(Transition::Receipt(receipt.clone())).await?;
                if terminal(receipt.execution) {
                    self.active = None;
                }
                Ok(receipt)
            }
            Err(error) => {
                self.write(Transition::Unknown(operation)).await?;
                Err(DriverError::Transport(error))
            }
        }
    }
    pub async fn mark_unknown(
        &mut self,
        operation: Uuid,
    ) -> Result<(), DriverError> {
        self.write(Transition::Unknown(operation)).await
    }
    /// Reopen/reconnect recovery is GET-only. Even Pending/Authorized receipts
    /// cannot return ReceivedOperation or AuthorizedExecution from this method.
    pub async fn reconcile(
        &mut self,
        operation: Uuid,
    ) -> Result<CommandReceipt, DriverError> {
        self.current()?;
        if !self.durable.records.contains_key(&operation) {
            return Err(DriverError::Invalid);
        }
        let receipt = self
            .session
            .connected_receipt(operation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::Receipt(receipt.clone())).await?;
        if terminal(receipt.execution) {
            self.recovered.remove(&operation);
            if self.active == Some(operation) {
                self.active = None;
            }
        }
        Ok(receipt)
    }
    /// Factual read under a current Full publication. Original authority stays
    /// revoked; historical Authorized bytes never return as AuthorizedExecution.
    pub async fn reconcile_retired(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
    ) -> Result<RetiredCommandFacts, DriverError> {
        let original = &self.identity.credentials;
        if !self.fence.revoked.load(Ordering::SeqCst)
            || current.identity().origin != original.origin
            || current.identity().account_id != original.account_id
            || current.identity().device_session_id
                != original.device_session_id
            || current.identity().auth_session_id == original.auth_session_id
            || !self.durable.records.contains_key(&operation)
        {
            return Err(DriverError::Fenced);
        }
        let capabilities = current
            .native_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.schema_version != 1
            || capabilities.server_id != self.identity.server_id
        {
            return Err(DriverError::Fenced);
        }
        let facts = current
            .connected_recovery(operation, original.auth_session_id)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        current.check_current().map_err(DriverError::Transport)?;
        self.write(Transition::RetiredFacts(facts.clone())).await?;
        Ok(facts)
    }
    /// Exact local-event bytes are durable before the one send. Root supplies a
    /// known bootstrap fence; later events derive from this driver's durable ACK.
    pub async fn rotate_control_epoch(
        &mut self,
        request:ferrex_core::api::types::companion::operations::LocalSupersession,
    ) -> Result<AcknowledgedEpoch, DriverError> {
        self.current()?;
        self.fence.invalidate();
        let local_gate = self.fence.epoch.load(Ordering::SeqCst);
        let prepared = self
            .session
            .connected_local_events(self.identity.incarnation, &request)
            .map_err(DriverError::Transport)?;
        self.write(Transition::EpochPrepared(journal::EpochRequest {
            expected_control_epoch: request.expected_control_epoch,
            local_sequence: request.local_sequence,
            bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
        }))
        .await?;
        self.current()?;
        self.fence.check(self.identity.run_id, local_gate)?;
        let epoch = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::EpochAcknowledged(epoch)).await?;
        self.current()?;
        self.fence.check(self.identity.run_id, local_gate)?;
        Ok(AcknowledgedEpoch {
            run: self.identity.run_id,
            incarnation: self.identity.incarnation,
            epoch: u64::try_from(epoch).map_err(|_| DriverError::Invalid)?,
            local_gate,
            snapshot_sequence: self
                .durable
                .enrollment
                .as_ref()
                .and_then(|seed| seed.snapshot_sequence),
        })
    }
    pub async fn rotate_local_control(
        &mut self,
    ) -> Result<AcknowledgedEpoch, DriverError> {
        let (mut expected_control_epoch, mut previous_sequence) =
            match self.durable.epoch.as_ref() {
                Some(old) => (
                    old.acknowledged.ok_or(DriverError::RecoveryRequired)?,
                    old.request.local_sequence,
                ),
                None => {
                    let seed = self
                        .durable
                        .enrollment
                        .as_ref()
                        .ok_or(DriverError::EpochSynchronizationRequired)?;
                    (
                        i64::try_from(seed.control_epoch)
                            .map_err(|_| DriverError::Invalid)?,
                        i64::try_from(seed.local_sequence)
                            .map_err(|_| DriverError::Invalid)?,
                    )
                }
            };
        if let Some(seed) = self.durable.enrollment.as_ref() {
            let epoch = i64::try_from(seed.control_epoch)
                .map_err(|_| DriverError::Invalid)?;
            if epoch >= expected_control_epoch {
                expected_control_epoch = epoch;
                previous_sequence = previous_sequence.max(
                    i64::try_from(seed.local_sequence)
                        .map_err(|_| DriverError::Invalid)?,
                );
            }
        }
        let local_sequence = previous_sequence
            .checked_add(1)
            .ok_or(DriverError::Unavailable)?;
        self.rotate_control_epoch(
            ferrex_core::api::types::companion::operations::LocalSupersession {
                expected_control_epoch,
                local_sequence,
            },
        )
        .await
    }
    /// Explicit reconciliation of an identical, non-effecting observed report
    /// within this run. Reopen never calls this automatically or restores a setter.
    pub async fn reconcile_report(
        &mut self,
        operation: Uuid,
    ) -> Result<CommandReceipt, DriverError> {
        self.current()?;
        if self.recovered.contains(&operation) {
            return Err(DriverError::RecoveryRequired);
        }
        let stored = self
            .durable
            .records
            .get(&operation)
            .and_then(|record| record.observation.as_ref())
            .ok_or(DriverError::Invalid)?;
        let prepared = self
            .session
            .connected_observed(operation, &stored.request)
            .map_err(DriverError::Transport)?;
        if prepared.body() != Some(stored.bytes.as_slice()) {
            return Err(DriverError::Invalid);
        }
        let receipt = prepared.send().await.map_err(DriverError::Transport)?;
        self.write(Transition::Receipt(receipt.clone())).await?;
        if terminal(receipt.execution) {
            self.active = None;
        }
        Ok(receipt)
    }
    /// Heartbeat maintenance keeps the same C1 incarnation. An uncertain send
    /// returns to its caller; this method never retries that request or enrolls.
    pub async fn refresh_presence(
        &mut self,
    ) -> Result<PresenceLease, DriverError> {
        use ferrex_core::api::types::companion::{
            PresenceState, ReceiverHeartbeat, ReceiverPlatform,
        };
        self.current()?;
        let started = Instant::now();
        let capabilities = self
            .session
            .capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        let presence = self
            .session
            .current_receiver()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?
            .ok_or(DriverError::Unavailable)?;
        if presence.incarnation != self.identity.incarnation
            || presence.device_session_id
                != self.identity.credentials.device_session_id
            || presence.client_device_id != self.identity.client_device_id
            || presence.platform != ReceiverPlatform::Iced
            || presence.state != PresenceState::Fresh
        {
            return Err(DriverError::Fenced);
        }
        let request = ReceiverHeartbeat {
            sequence: presence
                .sequence
                .checked_add(1)
                .ok_or(DriverError::Unavailable)?,
        };
        let presence = self
            .session
            .heartbeat(self.identity.incarnation, &request)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if presence.state != PresenceState::Fresh
            || presence.sequence != request.sequence
        {
            return Err(DriverError::Fenced);
        }
        let lease = presence
            .expires_at
            .signed_duration_since(capabilities.server_time)
            .to_std()
            .map_err(|_| DriverError::Expired)?
            .min(Duration::from_secs(30));
        let deadline =
            started.checked_add(lease).ok_or(DriverError::Expired)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.lease_deadline = deadline;
        Ok(PresenceLease {
            run: self.identity.run_id,
            incarnation: self.identity.incarnation,
            deadline,
        })
    }
    pub async fn read_presence(
        &mut self,
    ) -> Result<PresenceLease, DriverError> {
        use ferrex_core::api::types::companion::{
            PresenceState, ReceiverPlatform,
        };
        self.fence.check(
            self.identity.run_id,
            self.fence.epoch.load(Ordering::SeqCst),
        )?;
        self.session
            .check_current()
            .map_err(DriverError::Transport)?;
        let started = Instant::now();
        let capabilities = self
            .session
            .capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        let presence = self
            .session
            .current_receiver()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?
            .ok_or(DriverError::Unavailable)?;
        if presence.incarnation != self.identity.incarnation
            || presence.client_device_id != self.identity.client_device_id
            || presence.device_session_id
                != self.identity.credentials.device_session_id
            || presence.platform != ReceiverPlatform::Iced
            || presence.state != PresenceState::Fresh
        {
            return Err(DriverError::Fenced);
        }
        let lease = presence
            .expires_at
            .signed_duration_since(capabilities.server_time)
            .to_std()
            .map_err(|_| DriverError::Expired)?
            .min(Duration::from_secs(30));
        let deadline =
            started.checked_add(lease).ok_or(DriverError::Expired)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.lease_deadline = deadline;
        Ok(PresenceLease {
            run: self.identity.run_id,
            incarnation: self.identity.incarnation,
            deadline,
        })
    }
    pub async fn close(self) -> Result<(), DriverError> {
        self.fence.revoke();
        self.journal.close().await.map_err(DriverError::Journal)
    }
}
fn native_action(action: &Action) -> Result<NativeAction, DriverError> {
    Ok(match action {
        Action::Play => NativeAction::Paused(false),
        Action::Pause => NativeAction::Paused(true),
        Action::Seek { position_ms } if *position_ms <= i64::MAX as u64 => {
            NativeAction::Seek(Duration::from_millis(*position_ms))
        }
        Action::SetVolume { level } if *level <= 1000 => {
            NativeAction::Volume(f64::from(*level) / 1000.0)
        }
        Action::SetMuted { muted } => NativeAction::Muted(*muted),
        Action::SelectAudio { track_id } => NativeAction::Audio(
            ferrex_player_playback::contract::TrackId::new(track_id),
        ),
        Action::SelectSubtitle { track_id } => NativeAction::Subtitle(
            track_id
                .as_ref()
                .map(ferrex_player_playback::contract::TrackId::new),
        ),
        _ => return Err(DriverError::Unavailable),
    })
}
fn linked_progress_matches_snapshot(
    progress: &IdentifiedObservation,
    snapshot: &ReceiverSnapshot,
    row_baseline: Option<u64>,
) -> bool {
    match (
        progress,
        snapshot.context.as_ref(),
        snapshot.position.as_ref(),
    ) {
        (
            IdentifiedObservation::Ordinary { request },
            Some(PlaybackContext::Ordinary { binding }),
            Some(position),
        ) => {
            let mut identity = request.binding.clone();
            identity.revision = binding.revision;
            row_baseline.is_some_and(|baseline|request.expected_viewing_revision>=baseline)
                && request.binding.revision==request.expected_viewing_revision && identity==*binding
                && request.terminal==ferrex_core::domain::watch::OrdinaryViewingTerminal::Heartbeat
                && request.local_engine_generation==snapshot.fence.local_generation
                && request.event_sequence==position.event_sequence && request.position_ms==position.position_ms
                && request.duration_ms==position.duration_ms
        }
        _ => false,
    }
}
fn ordinary_issuance_matches_row(
    issued: &ferrex_core::domain::watch::OrdinaryViewingBinding,
    row: &ferrex_core::domain::watch::OrdinaryViewingBinding,
) -> bool {
    let mut identity = row.clone();
    identity.revision = issued.revision;
    identity == *issued
}
fn compatible(expected: &ExpectedPlayback, current: &ReceiverSnapshot) -> bool {
    if expected.fence != current.fence
        || current.sequence < expected.snapshot_sequence
    {
        return false;
    }
    match (&expected.context, &current.context) {
        (
            Some(PlaybackContext::FiniteChannel {
                mode_revision: a,
                session_revision: b,
                ticket: c,
            }),
            Some(PlaybackContext::FiniteChannel {
                mode_revision: x,
                session_revision: y,
                ticket: z,
            }),
        ) => x >= a && y >= b && c == z,
        (
            Some(PlaybackContext::PersonalChannel {
                mode_revision: a,
                session_revision: b,
                ticket: c,
            }),
            Some(PlaybackContext::PersonalChannel {
                mode_revision: x,
                session_revision: y,
                ticket: z,
            }),
        ) => x >= a && y >= b && c == z,
        (a, b) => a == b,
    }
}
pub(super) fn validate_native_snapshot(
    identity: &ReceiverIdentity,
    native: &ReceiverReadback,
    snapshot: &ReceiverSnapshot,
) -> Result<(), DriverError> {
    use ferrex_player_playback::companion_receiver::ReceiverPlaybackContext as NativeContext;
    if snapshot.version != 1
        || snapshot.fence.incarnation != identity.incarnation
        || snapshot.fence.local_generation != native.binding.generation.get()
        || snapshot.sequence == 0
    {
        return Err(DriverError::Invalid);
    }
    let matches = match (&native.binding.context, &snapshot.context) {
        (
            NativeContext::Ordinary(actual),
            Some(PlaybackContext::Ordinary { binding }),
        ) => ordinary_issuance_matches_row(binding, actual),
        (
            NativeContext::FiniteChannel(actual),
            Some(PlaybackContext::FiniteChannel {
                mode_revision,
                session_revision,
                ticket,
            }),
        ) => *mode_revision > 0
            && *session_revision > 0
            && ferrex_player_playback::channel_mode::ChannelPlaybackTicket::from(
                ticket.clone(),
            ) == *actual,
        (
            NativeContext::PersonalChannel(actual),
            Some(PlaybackContext::PersonalChannel {
                mode_revision,
                session_revision,
                ticket,
            }),
        ) => *mode_revision > 0 && *session_revision > 0 && ticket == actual,
        _ => false,
    };
    if !matches {
        return Err(DriverError::Fenced);
    }
    Ok(())
}
pub(super) fn millis(duration: Duration) -> Result<u64, DriverError> {
    u64::try_from(duration.as_millis())
        .ok()
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or(DriverError::Invalid)
}
pub(super) fn volume_level(level: f64) -> Result<u16, DriverError> {
    if !level.is_finite() || !(0.0..=1.0).contains(&level) {
        return Err(DriverError::Invalid);
    }
    Ok((level * 1000.0).round() as u16)
}

fn terminal(execution: Execution) -> bool {
    matches!(
        execution,
        Execution::Observed
            | Execution::FailedBeforeEffect
            | Execution::Cancelled
            | Execution::Superseded
            | Execution::Expired
    )
}
#[cfg(test)]
pub(super) mod tests;
