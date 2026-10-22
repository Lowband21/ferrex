//! One consumed feature coordinator. Root routes messages/ticks and supplies the
//! acknowledged context; durable effects and recovery remain in this module.
use super::{Receiver, driver::*, projection::*};
use ferrex_core::api::types::companion::{
    connected::*, operations::LocalSupersession,
};
use ferrex_player_playback::{
    PlayerDomainState,
    companion_receiver::{
        AllocatedNativeRuntime, ExecutorRetirementReadback,
        NativeExecutorQuiescence, PendingExecutorRetirement,
    },
};
use iced::Task;
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeStatus {
    Ready,
    Unavailable,
    NeedsRecovery,
    Revoked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainClassification {
    Pending,
    ExecutorDrained,
    NoExecutorJoined,
    Refused,
}
#[derive(Debug)]
pub enum CommandRetirement {
    Drained(RetiredReceiverFacts),
    NoExecution(RetiredCommandFacts),
}
#[derive(Debug)]
pub struct Runtime {
    native_allocation_requested: bool,
    native_allocation_refused: bool,
    process_lease: Option<Arc<super::process_lifetime::ProcessLease>>,
    process_ready: bool,
    process_registered: bool,
    bootstrap_idle_gate: Option<u64>,
    bootstrap_published: bool,
    process_notice: Option<ProcessRecoveryNotice>,
    reliable_connection: bool,
    native_observation_protocol: bool,
    next_process_registration: Instant,
    last_failure: Option<ferrex_player_api::companion::CompanionError>,
    stop_expected: Option<ReceiverFence>,
    stopped_authority: Option<ReceiverPlaybackAuthority>,
    receiver: Receiver,
    driver: Option<Driver>,
    projector: Option<SnapshotProjector>,
    queue: VecDeque<ReceivedOperation>,
    transfer_queue: VecDeque<ReceivedTransfer>,
    transfer_work: Option<transfer::TransferWork>,
    transfer_unconfirmed: Option<TransferReportReturn>,
    transfer_receipt: Option<TransferReceipt>,
    transfer_checkpoint: Option<SourceObservationInput>,
    accepted_transfer_source: Option<transfer::AcceptedTransferSource>,
    transfer_source_idle: Option<transfer::TransferSourceIdle>,
    transfer_destination_publication: Option<transfer::DestinationPublication>,
    next_transfer_read: Instant,
    next_recovery_read: Instant,
    recovery_read_cursor: usize,
    transfer_join_running: bool,
    transfer_input_waiting: bool,
    transfer_stop_requested: bool,
    transfer_admission: bool,
    pending: Option<PendingExecution>,
    live_pending: Option<(
        Uuid,
        ferrex_player_playback::companion_receiver::PendingNativeControl,
    )>,
    live_results: Vec<(Uuid, bool)>,
    status: RuntimeStatus,
    next_poll: Instant,
    delivery_wakeup: bool,
    next_presence: Instant,
    local_intent_pending: bool,
    retirement_pending: Option<PendingExecutorRetirement>,
    retirement_native: Option<NativeExecutorQuiescence>,
    retired_executor: Option<RetiredExecutor>,
    retained_executors: Vec<RetiredExecutor>,
    local_closed: Option<RetiredExecutor>,
    local_allocation_blocked: bool,
    retirement_refused: bool,
    retirement_hard_refusal: bool,
    retirement_results: Vec<(Uuid, Result<CommandRetirement, DriverError>)>,
    boundary_retirement_results:
        Vec<(Uuid, Result<RetiredQueueBoundaryFacts, DriverError>)>,
    transfer_retirement_results:
        Vec<(Uuid, Result<RetiredTransferFacts, DriverError>)>,
    c1_native_boundary: Option<NativeExecutorQuiescence>,
    reenrollment: Option<super::enrollment::rebind::Attempt>,
    reenrollment_running: bool,
    reenrollment_error: Option<DriverError>,
    source_api: Option<Arc<dyn ferrex_player_api::services::api::ApiService>>,
    idle_allocation: Option<AllocatedNativeRuntime>,
    idle_capabilities: Option<Vec<ContextKind>>,
    next_idle_capabilities: Instant,
    selected_admission: Option<selected_start::SelectedAdmission>,
    selected_boundary: Option<SelectedNativeBoundary>,
    selected_closing: bool,
    source_needed: Option<PausedSource>,
    source_input: Option<source_boundary::SourceObservationInput>,
    source_closing: Option<source_boundary::ClosingSource>,
    source_join_running: bool,
    source_closed: Option<source_boundary::ClosedSource>,
    accepted_source: Option<source_boundary::AcceptedSource>,
    normal_packets_offered: HashSet<(u8, Uuid)>,
    source_authorized: Option<source_boundary::SourcePreparation>,
    source_reporter_acknowledged: bool,
    boundary_reporters_bound: bool,
    selected_closed: Option<(ReceivedOperation, RetiredExecutor)>,
    pending_selected: Option<PendingSelectedStart>,
    selected_unconfirmed: Option<SelectedReportReturn>,
    eof_input: Option<queue_boundary::EofInput>,
    eof_closing: Option<queue_boundary::EofClosing>,
    eof_join_running: bool,
    eof_source: Option<queue_boundary::EofSource>,
    queue_await: Option<AwaitQueueRuntime>,
    queue_allocation: Option<AllocatedNativeRuntime>,
    pending_queue_start: Option<PendingQueueStart>,
    queue_unconfirmed: Option<QueueReportReturn>,
    normal_eof_delegate: Option<NormalEofDelegation>,
    normal_eof_continuation: Option<NormalEofContinuation>,
    normal_eof_done: bool,
    accepted_eof: Option<queue_boundary::AcceptedEof>,
    accepted_eof_acknowledged: bool,
    queue_boundary_receipt: Option<QueueBoundaryReceipt>,
    started_ordinary: Option<StartedOrdinary>,
    started_channel: Option<StartedChannel>,
    channel_start_facts: Option<ChannelStartReply>,
}
#[derive(Debug)]
pub struct StartedOrdinary {
    pub binding: ferrex_core::domain::watch::OrdinaryViewingBinding,
    pub initial_viewing_revision: u64,
}
#[derive(Debug)]
pub struct StartedChannel {
    pub context: PlaybackContext,
    pub initial_viewing_revision: u64,
}
#[derive(Debug)]
struct SelectedNativeBoundary {
    received: ReceivedOperation,
    closing: ClosingNativeExecutor,
    pending: PendingExecutorRetirement,
}
#[derive(Debug, Clone)]
pub enum Message {
    Reenrolled(ReenrollmentCompletion),
    Completed(Completion),
    Reconcile(Uuid),
    RetryObserved(Uuid),
    RetryPresence,
    RetrySelectedAllocation,
    RetryQueueAllocation,
    RetryTransferAllocation,
    RetrySourceAllocation,
}
#[derive(Debug, Clone)]
pub struct ReenrollmentCompletion {
    run: Uuid,
    value: Arc<Mutex<Option<super::enrollment::rebind::Completed>>>,
}
/// Cloning an Iced root message does not clone a permit/driver; extraction is once.
#[derive(Debug, Clone)]
pub struct Completion {
    run: Uuid,
    value: Arc<Mutex<Option<(Driver, IoOutcome)>>>,
}
#[derive(Debug)]
enum IoOutcome {
    #[cfg(all(feature = "mpv", target_os = "linux"))]
    NativeAllocated(Result<ferrex_player_playback::companion_receiver::PreparedEmptyNativeRuntime, ferrex_player_playback::companion_receiver::ReceiverRejection>),
    NativeStopped {
        proof: RetiredExecutor,
        result:
            Result<(ReceiverPlaybackAuthority, AcknowledgedEpoch), DriverError>,
    },
    ProcessRegistered(Result<bool, DriverError>),
    ProcessReady(Result<(), DriverError>),
    BootstrapPublished { gate: u64, idle: bool, result: Result<(), DriverError> },
    WorkerClosed(Result<RetiredExecutor, DriverError>),
    WorkerRotated {
        proof: RetiredExecutor,
        result: Result<(), DriverError>,
    },
    Transfer(Box<transfer::TransferIo>),
    Polled {
        commands: Result<Vec<ReceivedOperation>, DriverError>,
        transfers: Result<Vec<ReceivedTransfer>, DriverError>,
    },
    Source(Box<source_boundary::SourceIo>),
    Queue(Box<queue_boundary::QueueIo>),
    IdleCapabilities(Result<ConnectedServiceCapabilities, DriverError>),
    SelectedAcknowledged(Result<ReceivedOperation, DriverError>),
    SelectedAuthorized {
        retained: Option<RetiredExecutor>,
        result: Result<
            (
                SelectedPreparation,
                Option<
                    Result<
                        ferrex_player_playback::contract::PlaybackSource,
                        DriverError,
                    >,
                >,
            ),
            DriverError,
        >,
    },
    SelectedClosed {
        received: ReceivedOperation,
        result: Result<RetiredExecutor, DriverError>,
    },
    SelectedReported(SelectedReportReturn),
    SelectedFailed(SelectedFailureReturn),
    Poll(Result<Vec<ReceivedOperation>, DriverError>),
    Epoch(Result<AcknowledgedEpoch, DriverError>),
    Presence(Result<PresenceLease, DriverError>),
    Authorized(Result<AuthorizedExecution, DriverError>),
    Report(Result<CommandReceipt, DriverError>),
    Reconciled(Result<CommandReceipt, DriverError>),
    Retired(Result<RetiredExecutor, DriverError>),
    RetirementBatch {
        proof: RetiredExecutor,
        retained: Vec<RetiredExecutor>,
        results: Vec<(Uuid, Result<CommandRetirement, DriverError>)>,
        boundaries: Vec<(Uuid, Result<RetiredQueueBoundaryFacts, DriverError>)>,
        transfers: Vec<(Uuid, Result<RetiredTransferFacts, DriverError>)>,
    },
}
impl Runtime {
    pub fn wake(&mut self) {
        self.delivery_wakeup = true;
        self.next_poll = Instant::now();
        self.next_recovery_read = Instant::now();
    }
    /// Durable operations attach to the presence already owned by the live
    /// connection. Opening this store must never register another receiver.
    pub async fn attach_live(
        session: ferrex_player_api::companion::CompanionSession,
        root: PathBuf,
        incarnation: Uuid,
    ) -> Result<Self, DriverError> {
        let receiver = Receiver::capture(session)
            .await
            .map_err(|_| DriverError::Unavailable)?;
        if receiver.identity().incarnation != incarnation {
            return Err(DriverError::Fenced);
        }
        let root = super::storage::prepare(root)
            .await
            .map_err(|_| DriverError::Unavailable)?;
        let mut driver = Driver::open(&receiver, root).await?;
        let ack = driver.bootstrap_enrollment().await?;
        let projector = SnapshotProjector::new(&receiver, &ack)?;
        let mut runtime = Self::with_driver(receiver, driver);
        runtime.projector = Some(projector);
        Ok(runtime)
    }
    pub async fn open(
        receiver: Receiver,
        root: PathBuf,
    ) -> Result<Self, DriverError> {
        let driver = Driver::open(&receiver, root).await?;
        Ok(Self::with_driver(receiver, driver))
    }
    fn with_driver(receiver: Receiver, driver: Driver) -> Self {
        let status = if driver.has_unresolved_recovery() {
            RuntimeStatus::NeedsRecovery
        } else {
            RuntimeStatus::Ready
        };
        let now = Instant::now();
        Self {
            native_allocation_requested: false,
            native_allocation_refused: false,
            process_lease: None,
            process_ready: false,
            process_registered: false,
            bootstrap_idle_gate: None,
            bootstrap_published: false,
            process_notice: None,
            reliable_connection: false,
            native_observation_protocol: false,
            next_process_registration: now,
            last_failure: None,
            stop_expected: None,
            stopped_authority: None,
            receiver,
            driver: Some(driver),
            projector: None,
            queue: VecDeque::new(),
            transfer_queue: VecDeque::new(),
            transfer_work: None,
            transfer_unconfirmed: None,
            transfer_receipt: None,
            transfer_checkpoint: None,
            accepted_transfer_source: None,
            transfer_source_idle: None,
            transfer_destination_publication: None,
            next_transfer_read: now,
            next_recovery_read: now,
            recovery_read_cursor: 0,
            transfer_join_running: false,
            transfer_input_waiting: false,
            transfer_stop_requested: false,
            transfer_admission: false,
            pending: None,
            live_pending: None,
            live_results: Vec::new(),
            status,
            next_poll: now,
            delivery_wakeup: true,
            next_presence: now + Duration::from_secs(10),
            local_intent_pending: false,
            retirement_pending: None,
            retirement_native: None,
            retired_executor: None,
            retained_executors: Vec::new(),
            local_closed: None,
            local_allocation_blocked: false,
            retirement_refused: false,
            retirement_hard_refusal: false,
            retirement_results: Vec::new(),
            boundary_retirement_results: Vec::new(),
            transfer_retirement_results: Vec::new(),
            c1_native_boundary: None,
            reenrollment: None,
            reenrollment_running: false,
            reenrollment_error: None,
            source_api: None,
            idle_allocation: None,
            idle_capabilities: None,
            next_idle_capabilities: now,
            selected_admission: None,
            selected_boundary: None,
            selected_closing: false,
            source_needed: None,
            source_input: None,
            source_closing: None,
            source_join_running: false,
            source_closed: None,
            accepted_source: None,
            normal_packets_offered: HashSet::new(),
            source_authorized: None,
            source_reporter_acknowledged: false,
            boundary_reporters_bound: false,
            selected_closed: None,
            pending_selected: None,
            selected_unconfirmed: None,
            eof_input: None,
            eof_closing: None,
            eof_join_running: false,
            eof_source: None,
            queue_await: None,
            queue_allocation: None,
            pending_queue_start: None,
            queue_unconfirmed: None,
            normal_eof_delegate: None,
            normal_eof_continuation: None,
            normal_eof_done: false,
            accepted_eof: None,
            accepted_eof_acknowledged: false,
            queue_boundary_receipt: None,
            started_ordinary: None,
            started_channel: None,
            channel_start_facts: None,
        }
    }
    pub fn identity(&self) -> &super::ReceiverIdentity {
        self.receiver.identity()
    }
    pub fn set_source_api(
        &mut self,
        api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    ) {
        self.source_api = Some(api);
    }
    pub fn take_started_ordinary(&mut self) -> Option<StartedOrdinary> {
        self.started_ordinary.take()
    }
    pub fn take_started_channel(&mut self) -> Option<StartedChannel> {
        self.started_channel.take()
    }
    pub fn channel_start_facts(&self) -> Option<&ChannelStartReply> {
        self.channel_start_facts.as_ref()
    }
    fn commit_selected(
        &mut self,
        returned: SelectedReportReturn,
        player: &mut PlayerDomainState,
    ) -> bool {
        self.commit_native_started(
            returned.witness,
            returned.initial_viewing_revision,
            player,
        )
    }
    fn commit_native_started(
        &mut self,
        witness: NativeStartedWitness,
        initial: u64,
        player: &mut PlayerDomainState,
    ) -> bool {
        match witness {
            NativeStartedWitness::Ordinary(witness) => {
                let binding = witness.binding().clone();
                if !player.commit_companion_started(witness, initial) {
                    return false;
                }
                self.started_ordinary = Some(StartedOrdinary {
                    binding,
                    initial_viewing_revision: initial,
                });
            }
            NativeStartedWitness::Channel { native, context } => {
                if !player.commit_companion_channel_started(native) {
                    return false;
                }
                self.started_channel = Some(StartedChannel {
                    context,
                    initial_viewing_revision: initial,
                });
            }
        }
        true
    }
    pub fn status(&self) -> RuntimeStatus {
        self.status
    }
    pub(super) fn empty_native_runtime(
        &mut self,
        player: &mut PlayerDomainState,
    ) -> Result<
        AllocatedNativeRuntime,
        ferrex_player_playback::companion_receiver::ReceiverRejection,
    > {
        #[cfg(all(feature = "mpv", target_os = "linux"))]
        {
            if let Ok(allocation) = player.capture_empty_companion_runtime() {
                return Ok(allocation);
            }
            if player.native_owner_identity().is_none()
                && !self.native_allocation_refused
            {
                self.native_allocation_requested = true;
            }
            Err(ferrex_player_playback::companion_receiver::ReceiverRejection::Unavailable)
        }
        #[cfg(not(all(feature = "mpv", target_os = "linux")))]
        {
            player.allocate_empty_companion_runtime()
        }
    }
    pub fn live_control_epoch_current(&self, epoch: u64) -> bool {
        !self.local_intent_pending
            && self.live_pending.is_none()
            && self.stop_expected.is_none()
            && self
                .projector
                .as_ref()
                .is_some_and(|p| p.control_epoch() == epoch)
    }
    pub fn dispatch_live_control(
        &mut self,
        player: &mut PlayerDomainState,
        id: Uuid,
        action: ferrex_player_playback::companion_receiver::NativeAction,
        deadline: Instant,
    ) -> Result<(), DriverError> {
        self.receiver
            .check_current()
            .map_err(|_| DriverError::Fenced)?;
        let projector =
            self.projector.as_ref().ok_or(DriverError::Unavailable)?;
        // This predicate also rejects an occupied live_pending slot before any
        // setter: the original correlation and deadline cannot be overwritten.
        if !self.live_control_epoch_current(projector.control_epoch())
            || self.native_publication_deferred()
            || self.pending.is_some()
        {
            return Err(DriverError::Fenced);
        }
        let before = player
            .companion_readback()
            .map_err(|_| DriverError::Unavailable)?;
        if !projector.live_input_current(&before.binding) {
            return Err(DriverError::Fenced);
        }
        let pending = player
            .submit_companion_control(before.binding, id, action, deadline)
            .map_err(|_| DriverError::Unavailable)?;
        let run = self.identity().run_id;
        if self
            .projector
            .as_mut()
            .unwrap()
            .expect_native_control(run, pending.binding())
            .is_err()
        {
            player.abandon_companion_control(pending);
            return Err(DriverError::Fenced);
        }
        self.live_pending = Some((id, pending));
        Ok(())
    }
    pub fn take_live_control_results(&mut self) -> Vec<(Uuid, bool)> {
        std::mem::take(&mut self.live_results)
    }
    fn poll_live_control(
        &mut self,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Option<Option<ReceiverSnapshot>> {
        use ferrex_player_playback::companion_receiver::NativeControlReadback;
        let (id, pending) = self.live_pending.take()?;
        match player.read_companion_control(pending) {
            NativeControlReadback::Pending(pending) => {
                self.live_pending = Some((id, pending));
                Some(self.projector.as_ref().and_then(|p| p.latest().cloned()))
            }
            NativeControlReadback::Confirmed(witness) => {
                let projected = context.and_then(|context| {
                    self.projector
                        .as_mut()?
                        .project_observation(&witness, context)
                        .ok()
                        .map(|p| p.snapshot().clone())
                });
                self.live_results.push((id, projected.is_some()));
                Some(projected)
            }
            NativeControlReadback::Unknown => {
                self.live_results.push((id, false));
                self.status = RuntimeStatus::NeedsRecovery;
                None
            }
        }
    }
    pub fn project_live_snapshot(
        &mut self,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Option<ReceiverSnapshot> {
        if self.native_publication_deferred() {
            return None;
        }
        if let Some(snapshot) = self.poll_live_control(player, context.clone())
        {
            return snapshot;
        }
        self.native_observation_protocol(self.native_observation_protocol);
        let projector = self.projector.as_mut()?;
        // A getter witness may already be sealed while waiting for the next
        // tick. A later passive frame cannot replace that correlated sample.
        if self.pending.is_some()
            || self.pending_selected.is_some()
            || self.pending_queue_start.is_some()
            || matches!(
                self.transfer_work,
                Some(
                    transfer::TransferWork::SourcePending(_)
                        | transfer::TransferWork::ReplacementPending(_)
                        | transfer::TransferWork::DestinationPending(_)
                )
            )
        {
            return projector.latest().cloned();
        }
        let projected = if let Some(context) = context {
            projector
                .project(player.companion_readback().ok()?, context)
                .map(|p| p.snapshot().clone())
        } else if let Some(allocation) = self.idle_allocation.as_ref() {
            projector
                .project_empty(
                    player.read_empty_companion_runtime(allocation).ok()?,
                    self.idle_capabilities.as_deref().unwrap_or(&[]),
                )
                .map(|p| p.snapshot().clone())
        } else {
            return None;
        };
        match projected {
            Ok(snapshot) => Some(snapshot),
            Err(DriverError::EpochSynchronizationRequired) => {
                if !self.local_intent_pending {
                    self.receiver.effect_fence().invalidate();
                    self.local_intent_pending = true;
                }
                None
            }
            Err(_) => None,
        }
    }
    pub fn take_stopped_authority(
        &mut self,
    ) -> Option<ReceiverPlaybackAuthority> {
        self.stopped_authority.take()
    }
    pub fn native_observation_protocol(&mut self, enabled: bool) {
        self.native_observation_protocol = enabled;
        if let Some(projector) = self.projector.as_mut() {
            projector.native_observation_protocol(enabled);
        }
    }
    pub fn process_lifetime(
        &mut self,
        lease: Option<Arc<super::process_lifetime::ProcessLease>>,
        reliable: bool,
    ) {
        self.process_lease = lease;
        self.reliable_connection = reliable;
    }
    pub fn take_failure(
        &mut self,
    ) -> Option<ferrex_player_api::companion::CompanionError> {
        self.last_failure.take()
    }
    /// Foundation calls this only after installing every normal SDK producer,
    /// acknowledgement and original EOF continuation hook in its real root.
    pub fn normal_boundary_reporters_installed(
        &mut self,
        player: &mut PlayerDomainState,
    ) {
        if self.status != RuntimeStatus::Revoked {
            self.boundary_reporters_bound = true;
            player.set_companion_eof_broker(true);
            if let Some(projector) = self.projector.as_mut() {
                projector.bind_boundary_reporters();
            }
        }
    }
    pub fn scope_is_current(&self) -> bool {
        self.receiver.check_current().is_ok()
    }
    pub fn revoke(&mut self, player: &mut PlayerDomainState) {
        if self.status == RuntimeStatus::Revoked {
            return;
        }
        self.receiver.revoke(player);
        if let Some((id, pending)) = self.live_pending.take() {
            player.abandon_companion_control(pending);
            self.live_results.push((id, false));
        }
        if let Some(pending) = self.pending.take() {
            player.abandon_companion_control(pending.native_handle());
        }
        if let Some(pending) = self.pending_selected.take() {
            pending.abandon(player);
        }
        self.status = RuntimeStatus::Revoked;
        if let Some(proof) = self.local_closed.take() {
            self.retired_executor = Some(proof);
            return;
        }
        if self.retired_executor.as_ref().is_some_and(|proof| {
            player.native_owner_identity() == Some(proof.native_owner())
                || player.native_owner_identity().is_none()
                    && self.driver.as_ref().is_some_and(|d| {
                        d.snapshot().executor.as_ref().is_some_and(|e| {
                            e.instance_id == proof.executor_instance_id()
                        })
                    })
        }) {
            return;
        }
        if self.transfer_join_running {
            return;
        }
        if let Some(work) = self.transfer_work.take() {
            match work {
                transfer::TransferWork::SourcePending(p) => p.abandon(player),
                transfer::TransferWork::ReplacementPending(p) => {
                    p.abandon(player)
                }
                transfer::TransferWork::DestinationPending(p) => {
                    p.abandon(player)
                }
                transfer::TransferWork::SourceClosing { pending, .. }
                | transfer::TransferWork::ReplacementClosing {
                    pending, ..
                }
                | transfer::TransferWork::DestinationClosing {
                    pending, ..
                } => {
                    self.retirement_pending = Some(pending);
                    return;
                }
                transfer::TransferWork::SourceWatching { proof, .. }
                | transfer::TransferWork::DestinationClosed { proof, .. }
                | transfer::TransferWork::DestinationAllocated {
                    proof, ..
                }
                | transfer::TransferWork::SourceReturnAllocated {
                    proof, ..
                }
                | transfer::TransferWork::ReplacementClosed { proof, .. } => {
                    if player.native_owner_identity()
                        == Some(proof.native_owner())
                        || player.native_owner_identity().is_none()
                            && self.driver.as_ref().is_some_and(|d| {
                                d.snapshot().executor.as_ref().is_some_and(
                                    |e| {
                                        e.instance_id
                                            == proof.executor_instance_id()
                                    },
                                )
                            })
                    {
                        self.retired_executor = Some(proof);
                        return;
                    }
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                        return;
                    }
                }
                _ => {}
            }
        }
        if let Some(closing) = self.source_closing.take() {
            self.retirement_pending = Some(closing.pending);
            return;
        }
        if self.source_join_running {
            return;
        }
        if let Some(closed) = self.source_closed.take() {
            if player.native_owner_identity()
                == Some(closed.proof.native_owner())
                || player.native_owner_identity().is_none()
                    && self.driver.as_ref().is_some_and(|d| {
                        d.snapshot().executor.as_ref().is_some_and(|e| {
                            e.instance_id == closed.proof.executor_instance_id()
                        })
                    })
            {
                self.retired_executor = Some(closed.proof);
                return;
            }
            if let Err(proof) = self.retain_closed_executor(closed.proof) {
                self.retired_executor = Some(proof);
                self.retirement_hard_refusal = true;
                return;
            }
        }
        if let Some(pending) = self.pending_queue_start.take() {
            pending.abandon(player);
        }
        if let Some(boundary) = self.eof_closing.take() {
            self.retirement_pending = Some(boundary.pending);
            return;
        }
        if self.eof_join_running {
            return;
        }
        if let Some(source) = self.eof_source.take() {
            if player.native_owner_identity()
                == Some(source.proof.native_owner())
                || player.native_owner_identity().is_none()
                    && self.driver.as_ref().is_some_and(|d| {
                        d.snapshot().executor.as_ref().is_some_and(|e| {
                            e.instance_id == source.proof.executor_instance_id()
                        })
                    })
            {
                self.retired_executor = Some(source.proof);
                return;
            }
            if let Err(proof) = self.retain_closed_executor(source.proof) {
                self.retired_executor = Some(proof);
                self.retirement_hard_refusal = true;
                return;
            }
        }
        let selected_proof = self
            .selected_closed
            .take()
            .map(|(_, proof)| proof)
            .or_else(|| {
                self.selected_admission.take().and_then(
                    selected_start::SelectedAdmission::into_retired_proof,
                )
            });
        if let Some(proof) = selected_proof {
            self.retired_executor = Some(proof);
            return;
        }
        if let Some(boundary) = self.selected_boundary.take() {
            self.retirement_pending = Some(boundary.pending);
            return;
        }
        if self.selected_closing {
            return;
        }
        if let Some(owner) = player.native_owner_identity()
            && let Some(index) = self
                .retained_executors
                .iter()
                .position(|proof| proof.native_owner() == owner)
        {
            self.retired_executor = Some(self.retained_executors.remove(index));
            return;
        }
        match player.retire_companion_executor() {
            Ok(pending) => self.retirement_pending = Some(pending),
            Err(_) => {
                self.retirement_refused = self
                    .driver
                    .as_ref()
                    .is_none_or(|driver| driver.native_owner().is_none());
                self.retirement_hard_refusal =
                    player.native_owner_identity().is_some();
            }
        }
    }
    pub fn take_retired_executor(&mut self) -> Option<RetiredExecutor> {
        self.retired_executor.take()
    }
    pub(super) fn retain_closed_executor(
        &mut self,
        proof: RetiredExecutor,
    ) -> Result<(), RetiredExecutor> {
        if proof.scope() != &super::journal::Scope::from(self.identity())
            || self.retained_executors.len() >= 256
            || self.retained_executors.iter().any(|known| {
                known.executor_instance_id() == proof.executor_instance_id()
            })
        {
            return Err(proof);
        }
        self.retained_executors.push(proof);
        Ok(())
    }
    pub fn retirement_results(
        &self,
    ) -> &[(Uuid, Result<CommandRetirement, DriverError>)] {
        &self.retirement_results
    }
    pub fn boundary_retirement_results(
        &self,
    ) -> &[(Uuid, Result<RetiredQueueBoundaryFacts, DriverError>)] {
        &self.boundary_retirement_results
    }
    pub fn transfer_retirement_results(
        &self,
    ) -> &[(Uuid, Result<RetiredTransferFacts, DriverError>)] {
        &self.transfer_retirement_results
    }
    pub fn needs_factual_retirement(&self) -> bool {
        self.retired_executor.is_some()
            && self.driver.as_ref().is_some_and(|driver| {
                driver
                    .snapshot()
                    .boundaries
                    .iter()
                    .flat_map(|records| records.iter())
                    .any(|(operation, record)| {
                        record.submit_dispatched
                            && !record.retirement_complete()
                            && !self
                                .boundary_retirement_results
                                .iter()
                                .any(|(seen, _)| seen == operation)
                    })
                    || driver.snapshot().records.iter().any(
                        |(operation, record)| {
                            record.authorization.is_some()
                                && record.retirement.as_ref().is_none_or(
                                    |retirement| retirement.response.is_none(),
                                )
                                && !self
                                    .retirement_results
                                    .iter()
                                    .any(|(seen, _)| seen == operation)
                        },
                    )
            })
            || self.status == RuntimeStatus::Revoked
                && self.retired_executor.is_some()
                && self.driver.as_ref().is_some_and(|driver| {
                    driver
                        .snapshot()
                        .transfers
                        .iter()
                        .flat_map(|r| r.iter())
                        .any(|(id, r)| {
                            !r.retirement_complete()
                                && !self
                                    .transfer_retirement_results
                                    .iter()
                                    .any(|(seen, _)| seen == id)
                        })
                })
    }
    /// Current Full publication comes from the existing auth/bundle owner. The
    /// original proof stays in this coordinator until all factual work returns.
    pub fn retire_commands(
        &mut self,
        current: ferrex_player_api::companion::CompanionSession,
    ) -> Task<Message> {
        if self.status != RuntimeStatus::Revoked
            || self.driver.is_none()
            || self.retired_executor.is_none()
        {
            return Task::none();
        }
        let mut driver = self.driver.take().unwrap();
        let proof = self.retired_executor.take().unwrap();
        let retained = std::mem::take(&mut self.retained_executors);
        let run = self.identity().run_id;
        task(run, async move {
            let operations: Vec<_> = driver
                .snapshot()
                .records
                .iter()
                .filter(|(_, record)| {
                    record.authorization.is_some()
                        && record.retirement.as_ref().is_none_or(|retirement| {
                            retirement.response.is_none()
                        })
                })
                .map(|(operation, _)| *operation)
                .collect();
            let mut results = Vec::with_capacity(operations.len());
            for operation in operations {
                let result = if driver.snapshot().records[&operation]
                    .retirement
                    .is_some()
                {
                    driver
                        .reconcile_retirement(current.clone(), operation)
                        .await
                        .map(CommandRetirement::Drained)
                } else {
                    let facts = driver
                        .reconcile_retired(current.clone(), operation)
                        .await;
                    let facts = match facts {
                        Ok(facts)
                            if facts.endpoint
                                == RecoveredEndpoint::Receiver
                                && facts.authority_retired
                                && facts.requires_fresh_selection
                                && !facts.effect_unknown
                                && facts.last_receipt.execution
                                    == Execution::Observed
                                && driver.snapshot().records[&operation].admits_channel_no_load(&facts.last_receipt)
                                && facts.last_receipt.observed.is_none()
                                && matches!(facts.channel_start_outcome,Some(ChannelStartOutcome::Waiting|ChannelStartOutcome::Exhausted|ChannelStartOutcome::NeedsAttention)) =>
                        {
                            results.push((
                                operation,
                                Ok(CommandRetirement::NoExecution(facts)),
                            ));
                            continue;
                        }
                        Ok(_) => Ok(()),
                        Err(error) => Err(error),
                    };
                    match facts.and_then(|_| {
                        let original = driver
                            .snapshot()
                            .original_executor(
                                &driver.snapshot().records[&operation],
                            )
                            .ok_or(DriverError::RecoveryRequired)?;
                        let proof = if original.instance_id
                            == proof.executor_instance_id()
                        {
                            &proof
                        } else {
                            retained
                                .iter()
                                .find(|proof| {
                                    proof.executor_instance_id()
                                        == original.instance_id
                                })
                                .ok_or(DriverError::RecoveryRequired)?
                        };
                        driver.prepare_retirement(
                            proof,
                            current.clone(),
                            operation,
                        )
                    }) {
                        Ok(pending) => driver
                            .retire_receiver(pending)
                            .await
                            .map(CommandRetirement::Drained),
                        Err(error) => Err(error),
                    }
                };
                results.push((operation, result));
            }
            let boundary_ids: Vec<_> = driver
                .snapshot()
                .boundaries
                .iter()
                .flat_map(|records| records.iter())
                .filter(|(_, record)| {
                    record.submit_dispatched && !record.retirement_complete()
                })
                .map(|(id, _)| *id)
                .collect();
            let mut boundaries = Vec::with_capacity(boundary_ids.len());
            for operation in boundary_ids {
                let facts = driver
                    .reconcile_retired_queue(current.clone(), operation)
                    .await;
                let result = match facts {
                    Ok(_) => {
                        let instance = driver
                            .snapshot()
                            .boundaries
                            .as_ref()
                            .and_then(|records| records.get(&operation))
                            .and_then(|record| {
                                driver.snapshot().boundary_executor(record)
                            })
                            .map(|e| e.instance_id);
                        let original = instance.and_then(|instance| {
                            if instance == proof.executor_instance_id() {
                                Some(&proof)
                            } else {
                                retained.iter().find(|p| {
                                    p.executor_instance_id() == instance
                                })
                            }
                        });
                        match original {
                            Some(original) => {
                                driver
                                    .retire_queue_boundary(
                                        current.clone(),
                                        operation,
                                        original,
                                    )
                                    .await
                            }
                            None => Err(DriverError::RecoveryRequired),
                        }
                    }
                    Err(e) => Err(e),
                };
                boundaries.push((operation, result));
            }
            let transfer_ids: Vec<_> = driver
                .snapshot()
                .transfers
                .iter()
                .flat_map(|r| r.iter())
                .filter(|(_, r)| !r.retirement_complete())
                .map(|(id, _)| *id)
                .collect();
            let mut transfers = Vec::with_capacity(transfer_ids.len());
            for operation in transfer_ids {
                let stored = driver
                    .transfer_record(operation)
                    .is_some_and(|r| r.retirement.is_some());
                let reconciled = if stored {
                    Ok(())
                } else {
                    driver
                        .reconcile_retired_transfer(current.clone(), operation)
                        .await
                        .map(|_| ())
                };
                let instance = driver
                    .transfer_record(operation)
                    .and_then(|r| driver.snapshot().transfer_executor(r))
                    .map(|e| e.instance_id);
                let original = instance.and_then(|instance| {
                    if proof.executor_instance_id() == instance {
                        Some(&proof)
                    } else {
                        retained.iter().find(|proof| {
                            proof.executor_instance_id() == instance
                        })
                    }
                });
                let result = match (reconciled, original) {
                    (Ok(()), Some(original)) => {
                        driver
                            .retire_transfer_endpoint(
                                current.clone(),
                                operation,
                                original,
                            )
                            .await
                    }
                    (Err(e), _) => Err(e),
                    _ => Err(DriverError::RecoveryRequired),
                };
                transfers.push((operation, result));
            }
            (
                driver,
                IoOutcome::RetirementBatch {
                    proof,
                    retained,
                    results,
                    boundaries,
                    transfers,
                },
            )
        })
    }
    pub fn retirement_refused(&self) -> bool {
        self.retirement_refused
    }
    pub fn endpoint_drain_classification(&self) -> DrainClassification {
        if self.status != RuntimeStatus::Revoked {
            return DrainClassification::Pending;
        }
        if self.reenrollment_running {
            return DrainClassification::Pending;
        }
        if let Some(attempt) = self.reenrollment.as_ref() {
            return if self.retirement_hard_refusal {
                DrainClassification::Refused
            } else {
                attempt.endpoint_drain_classification()
            };
        }
        let Some(driver) = self.driver.as_ref() else {
            return DrainClassification::Pending;
        };
        if self.retirement_hard_refusal {
            return DrainClassification::Refused;
        }
        if self.retired_executor.as_ref().is_some_and(|proof| {
            proof.scope() == &driver.snapshot().scope
                && driver.snapshot().executor.as_ref().is_some_and(|executor| {
                    executor.instance_id == proof.executor_instance_id()
                        && executor.closed_at == Some(proof.dispatch_barrier())
                        && executor.dispatch_sequence
                            == proof.dispatch_barrier()
                })
        }) {
            return DrainClassification::ExecutorDrained;
        }
        if driver.no_executor_joined() {
            return DrainClassification::NoExecutorJoined;
        }
        if self.retirement_refused {
            DrainClassification::Refused
        } else {
            DrainClassification::Pending
        }
    }
    pub fn reenrollment_error(&self) -> Option<&DriverError> {
        self.reenrollment_error.as_ref()
    }
    /// An explicit retry changes scheduling only. The retained request, CAS and
    /// native boundary still decide whether it can make progress.
    pub fn retry_reenrollment(&mut self) {
        if self.status == RuntimeStatus::Revoked && !self.reenrollment_running {
            self.reenrollment_error = None;
        }
    }
    pub fn reenrollment_ready(&self, player: &PlayerDomainState) -> bool {
        self.status == RuntimeStatus::Revoked
            && !self.retirement_hard_refusal
            && !self.reenrollment_running
            && (self
                .reenrollment
                .as_ref()
                .is_some_and(|attempt| attempt.admits(player))
                || self.driver.as_ref().is_some_and(|driver| {
                    self.retired_executor.is_some()
                        || self.c1_native_boundary.is_some()
                        || (driver.has_no_original_executor()
                            && player.native_owner_identity().is_none())
                }))
    }
    pub fn update_retired(
        &mut self,
        message: Message,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if let Message::Reenrolled(completion) = message {
            if let Some(work) = completion
                .value
                .lock()
                .ok()
                .and_then(|mut value| value.take())
            {
                if completion.run == self.identity().run_id {
                    self.reenrollment_running = false;
                    self.retirement_hard_refusal |=
                        !work.attempt.admits(player);
                    self.reenrollment = Some(work.attempt);
                    self.reenrollment_error = Some(DriverError::Fenced);
                }
            }
            return Task::none();
        }
        self.update(message, player, None)
    }
    pub fn re_enroll(
        &mut self,
        current: ferrex_player_api::companion::CompanionSession,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        use super::enrollment::rebind::{Attempt, Boundary};
        if self.status != RuntimeStatus::Revoked
            || self.reenrollment_running
            || self.retirement_hard_refusal
        {
            return Task::none();
        }
        let attempt = if let Some(attempt) = self.reenrollment.take() {
            if !attempt.admits(player) {
                self.reenrollment = Some(attempt);
                self.reenrollment_error = Some(DriverError::Fenced);
                return Task::none();
            }
            attempt
        } else {
            let Some(driver) = self.driver.take() else {
                return Task::none();
            };
            let boundary = if let Some(mut proof) = self.retired_executor.take()
            {
                if !proof.native_quiescence().worker_joined()
                    && player.native_owner_identity().is_none()
                {
                    let Some(joined) =
                        player.take_companion_worker_join(proof.native_owner())
                    else {
                        self.retired_executor = Some(proof);
                        self.driver = Some(driver);
                        return Task::none();
                    };
                    if proof.adopt_worker_join(joined).is_err() {
                        self.retired_executor = Some(proof);
                        self.driver = Some(driver);
                        return Task::none();
                    }
                }
                if proof.native_quiescence().worker_joined()
                    && player.native_owner_identity().is_none()
                {
                    match player.quiesce_idle_companion_admission() {
                        Ok(idle) => Boundary::ClosedIdle { proof, idle },
                        Err(_) => {
                            self.retired_executor = Some(proof);
                            self.driver = Some(driver);
                            return Task::none();
                        }
                    }
                } else {
                    Boundary::Executor(proof)
                }
            } else if let Some(native) = self.c1_native_boundary.take() {
                Boundary::NativeOnly(native)
            } else if driver.has_no_original_executor() {
                match player.quiesce_idle_companion_admission() {
                    Ok(idle) => Boundary::Idle(idle),
                    Err(_) => {
                        self.driver = Some(driver);
                        return Task::none();
                    }
                }
            } else {
                self.driver = Some(driver);
                return Task::none();
            };
            if !boundary.admits(player) {
                self.driver = Some(driver);
                self.retirement_hard_refusal = true;
                self.reenrollment_error = Some(DriverError::Fenced);
                return Task::none();
            }
            match Attempt::new(driver, self.identity(), boundary) {
                Ok(attempt) => attempt,
                Err((driver, _, error)) => {
                    self.driver = Some(driver);
                    self.retirement_hard_refusal = true;
                    self.reenrollment_error = Some(error);
                    return Task::none();
                }
            }
        };
        self.reenrollment_running = true;
        let run = self.identity().run_id;
        Task::perform(attempt.run(current), move |result| {
            Message::Reenrolled(ReenrollmentCompletion {
                run,
                value: Arc::new(Mutex::new(Some(result))),
            })
        })
    }
    fn tick_retirement(
        &mut self,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if let Some(driver) = self.driver.as_ref() {
            player.retain_companion_worker_join(driver.native_owner());
        }
        if self.retirement_native.is_none()
            && self.retired_executor.is_none()
            && let Some(owner) =
                self.driver.as_ref().and_then(Driver::native_owner)
            && let Some(joined) = player.take_companion_worker_join(owner)
        {
            self.retirement_pending = None;
            self.retirement_native = Some(joined);
            self.retirement_refused = false;
            self.retirement_hard_refusal = false;
        }
        if self.retirement_refused
            || self.retired_executor.is_some()
            || self.c1_native_boundary.is_some()
            || self.reenrollment_running
            || self.reenrollment.is_some()
        {
            return Task::none();
        }
        if let Some(pending) = self.retirement_pending.take() {
            match player.read_executor_retirement(pending) {
                ExecutorRetirementReadback::Pending(pending) => {
                    self.retirement_pending = Some(pending)
                }
                ExecutorRetirementReadback::Quiescent(native) => {
                    self.retirement_native = Some(native)
                }
                ExecutorRetirementReadback::OwnerChanged => {
                    // macOS finishes teardown in the existing reaper. Keep
                    // waiting for its real join notification after a reset.
                    self.retirement_pending = None;
                }
                ExecutorRetirementReadback::Unprovable(_) => {
                    self.retirement_refused = true;
                    self.retirement_hard_refusal = true;
                }
            }
        }
        // Taking the sole Driver joins its prior async task and all durable
        // submissions before fixing the barrier. No timeout/drop counts as join.
        if self.driver.is_none() || self.retirement_native.is_none() {
            return Task::none();
        }
        let mut driver = self.driver.take().unwrap();
        let native = self.retirement_native.take().unwrap();
        if driver.has_no_original_executor() {
            self.c1_native_boundary = Some(native);
            self.driver = Some(driver);
            return Task::none();
        }
        let run = self.identity().run_id;
        task(run, async move {
            let result = driver.close_executor(native).await;
            (driver, IoOutcome::Retired(result))
        })
    }
    fn adopt_stop_authority(
        &mut self,
        authority: ReceiverPlaybackAuthority,
        ack: AcknowledgedEpoch,
    ) {
        let applied = self
            .projector
            .as_mut()
            .is_some_and(|p| p.acknowledge_epoch(ack).is_ok());
        // These are confirmed facts about the stopped
        // executor, even if a newer input fenced its UI
        // acknowledgement. Never replay Stop or clear
        // that newer local intent to adopt old facts.
        self.stop_expected = None;
        self.transfer_stop_requested = false;
        self.transfer_admission = false;
        self.transfer_input_waiting = false;
        self.stopped_authority = Some(authority);
        // Factual Stop retired the held allocation's authority; its historical
        // preparation remains in the journal, never replayed by publication.
        self.transfer_destination_publication = None;
        if applied {
            self.local_intent_pending = false;
            self.status = RuntimeStatus::Ready;
        } else {
            self.status = RuntimeStatus::NeedsRecovery;
        }
    }
    pub fn local_intent(&mut self, player: &mut PlayerDomainState) {
        self.local_intent_pending = true;
        self.fence_native_input(player);
    }
    fn fence_native_input(&mut self, player: &mut PlayerDomainState) {
        if let Some((id, pending)) = self.live_pending.take() {
            player.abandon_companion_control(pending);
            self.live_results.push((id, false));
        }
        if self.reliable_connection && !self.process_ready {
            self.bootstrap_published = false;
            self.bootstrap_idle_gate = None;
        }
        self.local_allocation_blocked = false;
        self.native_allocation_refused = false;
        self.receiver.effect_fence().invalidate();
        player.invalidate_companion_execution();
    }
    fn recovery_read_target(&mut self, driver: &Driver) -> Option<(u8, Uuid)> {
        if Instant::now() < self.next_recovery_read {
            return None;
        }
        let targets = driver.reconciliation_targets();
        if targets.is_empty() {
            return None;
        }
        self.next_recovery_read = Instant::now() + Duration::from_secs(2);
        let target = targets[self.recovery_read_cursor % targets.len()];
        self.recovery_read_cursor = self.recovery_read_cursor.wrapping_add(1);
        Some(target)
    }
    fn recovery_read_task(
        &self,
        mut driver: Driver,
        (kind, operation): (u8, Uuid),
    ) -> Task<Message> {
        let run = self.identity().run_id;
        task(run, async move {
            let outcome = match kind {
                1 => IoOutcome::Queue(Box::new(
                    queue_boundary::QueueIo::Reconciled(
                        driver.reconcile_queue_boundary(operation).await,
                    ),
                )),
                2 => {
                    IoOutcome::Transfer(Box::new(transfer::TransferIo::Facts(
                        driver.reconcile_transfer(operation).await,
                    )))
                }
                _ => IoOutcome::Reconciled(driver.reconcile(operation).await),
            };
            (driver, outcome)
        })
    }
    /// Factual own-receiver counters are persisted before snapshot publication.
    /// Epoch zero is a valid service result; no hidden local-event bootstrap.
    pub fn bootstrap_enrollment(&mut self) -> Task<Message> {
        if self.status == RuntimeStatus::Revoked {
            return Task::none();
        }
        let Some(mut driver) = self.driver.take() else {
            return Task::none();
        };
        let run = self.identity().run_id;
        task(run, async move {
            let result = driver.bootstrap_enrollment().await;
            (driver, IoOutcome::Epoch(result))
        })
    }
    /// Only a known server/bootstrap LocalSupersession is accepted. This never
    /// guesses initial epochs, restarts a receiver or repeats a Start for revisions.
    pub fn bootstrap(&mut self, request: LocalSupersession) -> Task<Message> {
        if self.status == RuntimeStatus::Revoked {
            return Task::none();
        }
        let Some(mut driver) = self.driver.take() else {
            return Task::none();
        };
        if driver.has_unresolved_recovery() {
            self.driver = Some(driver);
            self.status = RuntimeStatus::NeedsRecovery;
            return Task::none();
        }
        let run = self.identity().run_id;
        task(run, async move {
            let result = driver.rotate_control_epoch(request).await;
            (driver, IoOutcome::Epoch(result))
        })
    }
    /// Call on a bounded shared subscription regardless of standard/ten-foot view.
    pub fn tick(
        &mut self,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
        progress: Option<IdentifiedObservation>,
    ) -> Task<Message> {
        player.observe_companion_worker_join();
        // Progress/cancel the same getter even while WS is disconnected. Never
        // keep the native executor reserved solely by a transport connection.
        if self.live_pending.is_some() {
            self.poll_live_control(player, context.clone());
            if self.live_pending.is_some() {
                return Task::none();
            }
        }
        if self.status == RuntimeStatus::Revoked {
            return self.tick_retirement(player);
        }
        if self.receiver.check_current().is_err() {
            if matches!(
                self.receiver.check_current(),
                Err(super::ReceiverRejection::BindingChanged)
            ) {
                self.revoke(player);
                return self.tick_retirement(player);
            }
            if let Some(pending) = self.pending.take() {
                player.abandon_companion_control(pending.native_handle());
            }
            if self.status != RuntimeStatus::Revoked {
                self.status = RuntimeStatus::Unavailable;
            }
            // The live owner may already have recovered this same incarnation.
            // A missed lease read cannot permanently strand durable features.
            if Instant::now() >= self.next_presence {
                self.next_presence = Instant::now() + Duration::from_secs(5);
                if let Some(mut driver) = self.driver.take() {
                    let run = self.identity().run_id;
                    return task(run, async move {
                        let result = driver.read_presence().await;
                        (driver, IoOutcome::Presence(result))
                    });
                }
            }
            return Task::none();
        }
        let Some(mut driver) = self.driver.take() else {
            return Task::none();
        };
        player.retain_companion_worker_join(driver.native_owner());
        if self.reliable_connection
            && !self.process_registered
            && Instant::now() >= self.next_process_registration
        {
            let Some(lease) = self.process_lease.clone() else {
                self.driver = Some(driver);
                return Task::none();
            };
            self.next_process_registration =
                Instant::now() + Duration::from_secs(5);
            let expected = ReceiverFence {
                incarnation: self.identity().incarnation,
                control_epoch: self
                    .projector
                    .as_ref()
                    .map_or(0, SnapshotProjector::control_epoch),
                local_generation: player.playback_generation.get().max(1),
            };
            let run = self.identity().run_id;
            return task(run, async move {
                let result =
                    driver.register_reliable_process(lease, expected).await;
                (driver, IoOutcome::ProcessRegistered(result))
            });
        }
        #[cfg(all(feature = "mpv", target_os = "linux"))]
        if self.native_allocation_requested {
            self.native_allocation_requested = false;
            let run = self.identity().run_id;
            if let Ok(request) = player.reserve_empty_companion_runtime() {
                return task(run, async move {
                    // This is an empty decoder with no playback authority. A
                    // timed-out/obsolete build is never installed or loaded.
                    let built =
                        tokio::task::spawn_blocking(move || request.build());
                    let result = match tokio::time::timeout(Duration::from_secs(5), built).await {
                        Ok(Ok(result)) => result,
                        _ => Err(ferrex_player_playback::companion_receiver::ReceiverRejection::Expired),
                    };
                    (driver, IoOutcome::NativeAllocated(result))
                });
            }
        }
        if let Some(mut proof) = self.local_closed.take() {
            if (self.transfer_stop_requested || self.stop_expected.is_some())
                && !proof.native_quiescence().worker_joined()
            {
                // Stop may follow an earlier command-drain boundary. That old
                // quiescence is not proof that its output worker has stopped.
                let Some(joined) =
                    player.take_companion_worker_join(proof.native_owner())
                else {
                    self.local_closed = Some(proof);
                    self.driver = Some(driver);
                    return Task::none();
                };
                if proof.adopt_worker_join(joined).is_err() {
                    self.local_closed = Some(proof);
                    self.driver = Some(driver);
                    self.retirement_hard_refusal = true;
                    return Task::none();
                }
            }
            if self.local_allocation_blocked
                && player.native_owner_identity().is_none()
                && player.current_media_id.is_some()
            {
                self.local_closed = Some(proof);
                return self.wait_closed_native(driver);
            }
            let pending_sdk = player
                .ordinary_observations
                .values()
                .any(|q| q.pending().is_some());
            if pending_sdk && self.stop_expected.is_none() {
                self.local_closed = Some(proof);
                return self.wait_closed_native(driver);
            }
            if player.native_owner_identity().is_none() {
                match self.empty_native_runtime(player) {
                    Ok(allocation) => self.idle_allocation = Some(allocation),
                    Err(_) => {
                        self.local_allocation_blocked = true;
                        self.local_closed = Some(proof);
                        self.driver = Some(driver);
                        self.status = RuntimeStatus::Unavailable;
                        return Task::none();
                    }
                }
            }
            let Some(next) = player.native_owner_identity() else {
                self.local_closed = Some(proof);
                self.driver = Some(driver);
                return Task::none();
            };
            let run = self.identity().run_id;
            self.local_allocation_blocked = false;
            if let Some(expected) = self.stop_expected.clone() {
                let projected = self
                    .idle_allocation
                    .as_ref()
                    .ok_or(DriverError::Unavailable)
                    .and_then(|allocation| {
                        let native = player
                            .read_empty_companion_runtime(allocation)
                            .map_err(|_| DriverError::Fenced)?;
                        self.projector
                            .as_mut()
                            .ok_or(DriverError::Unavailable)?
                            .project_empty(
                                native,
                                &[
                                    ContextKind::Ordinary,
                                    ContextKind::FiniteChannel,
                                    ContextKind::PersonalChannel,
                                ],
                            )
                    });
                let Ok(projected) = projected else {
                    self.local_closed = Some(proof);
                    self.driver = Some(driver);
                    return Task::none();
                };
                let mut snapshot = projected.snapshot().clone();
                let Some(epoch) = expected.control_epoch.checked_add(1) else {
                    self.local_closed = Some(proof);
                    self.driver = Some(driver);
                    return Task::none();
                };
                snapshot.fence.control_epoch = epoch;
                return task(run, async move {
                    let result = driver
                        .report_native_stop(&proof, expected, snapshot)
                        .await;
                    (driver, IoOutcome::NativeStopped { proof, result })
                });
            }
            return task(run, async move {
                let result = driver.rotate_native_executor(&proof, next).await;
                (driver, IoOutcome::WorkerRotated { proof, result })
            });
        }
        if let Some(owner) = driver.native_owner()
            && player.native_owner_identity() != Some(owner)
            && driver
                .snapshot()
                .executor
                .as_ref()
                .is_some_and(|e| e.closed_at.is_none())
            && let Some(joined) = player.take_companion_worker_join(owner)
        {
            self.idle_allocation = None;
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.close_joined_worker(joined).await;
                (driver, IoOutcome::WorkerClosed(result))
            });
        }
        if self.boundary_reporters_bound
            && let Some(projector) = self.projector.as_mut()
        {
            projector.bind_boundary_reporters();
        }
        // Before predecessor recovery succeeds, only native bootstrap facts,
        // local fencing and positive Stop/worker retirement may progress. No
        // delivery polling, authorization or retained operation is replayed.
        if self.reliable_connection
            && (!self.process_ready || !self.bootstrap_published)
        {
            return self.tick_process_bootstrap(driver, player, context);
        }
        if self.pending_selected.is_some()
            || self.selected_admission.is_some()
            || self.selected_boundary.is_some()
            || self.selected_closed.is_some()
        {
            match self.tick_selected(driver, player) {
                Ok(work) => return work,
                Err(joined) => {
                    self.driver = Some(joined);
                    return Task::none();
                }
            }
        }
        if let Some(pending) = self.pending.take() {
            match driver.observe(pending, player) {
                ExecutionReadback::Pending(pending) => {
                    self.pending = Some(pending);
                    self.driver = Some(driver);
                    return Task::none();
                }
                ExecutionReadback::Unknown { operation } => {
                    self.status = RuntimeStatus::NeedsRecovery;
                    let run = self.identity().run_id;
                    return task(run, async move {
                        let result = driver
                            .mark_unknown(operation)
                            .await
                            .and_then(|_| Ok(()));
                        let outcome = match result {
                            Ok(()) => driver.reconcile(operation).await,
                            Err(error) => Err(error),
                        };
                        (driver, IoOutcome::Reconciled(outcome))
                    });
                }
                ExecutionReadback::Confirmed {
                    authorization,
                    witness,
                } => {
                    if authorization.is_source_boundary() {
                        let captured = self
                            .projector
                            .as_mut()
                            .ok_or(DriverError::Unavailable)
                            .and_then(|projector| {
                                driver.capture_paused_source(
                                    authorization,
                                    witness,
                                    projector,
                                    context.ok_or(DriverError::Unavailable)?,
                                )
                            });
                        match captured {
                            Ok(source) => self.source_needed = Some(source),
                            Err(_) => {
                                self.status = RuntimeStatus::NeedsRecovery
                            }
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    let captured = self
                        .projector
                        .as_mut()
                        .ok_or(DriverError::Unavailable)
                        .and_then(|projector| {
                            driver.prepare_report(
                                authorization,
                                witness,
                                projector,
                                context.ok_or(DriverError::Unavailable)?,
                                progress,
                            )
                        });
                    let run = self.identity().run_id;
                    return task(run, async move {
                        let result = match captured {
                            Ok(captured) => driver.report(captured).await,
                            Err(error) => Err(error),
                        };
                        (driver, IoOutcome::Report(result))
                    });
                }
            }
        }
        if self.transfer_work.is_some()
            || !self.transfer_queue.is_empty()
            || self.transfer_unconfirmed.is_some()
        {
            return match self.tick_transfer(driver, player, context) {
                Ok(work) => work,
                Err(joined) => {
                    self.driver = Some(joined);
                    Task::none()
                }
            };
        }
        if self.has_source_work() {
            return match self.tick_source(driver, player) {
                Ok(work) => work,
                Err(joined) => {
                    self.driver = Some(joined);
                    Task::none()
                }
            };
        }
        if self.has_queue_work() {
            return match self.tick_queue(driver, player) {
                Ok(task) => task,
                Err(joined) => {
                    self.driver = Some(joined);
                    Task::none()
                }
            };
        }
        if self.local_intent_pending {
            self.local_intent_pending = false;
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.rotate_local_control().await;
                (driver, IoOutcome::Epoch(result))
            });
        }
        if Instant::now() >= self.next_presence {
            self.next_presence = Instant::now() + Duration::from_secs(10);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.read_presence().await;
                (driver, IoOutcome::Presence(result))
            });
        }
        if context.is_none() {
            if let Some(target) = self.recovery_read_target(&driver) {
                return self.recovery_read_task(driver, target);
            }
            return self.tick_idle(driver, player);
        }
        let projected = match (
            self.projector.as_mut(),
            context,
            player.companion_readback(),
        ) {
            (Some(projector), Some(context), Ok(native)) => {
                projector.project(native, context)
            }
            _ => Err(DriverError::Unavailable),
        };
        let projected = match projected {
            Ok(projected) => projected,
            Err(DriverError::EpochSynchronizationRequired) => {
                let run = self.identity().run_id;
                return task(run, async move {
                    let result = driver.rotate_local_control().await;
                    (driver, IoOutcome::Epoch(result))
                });
            }
            Err(_) => {
                self.driver = Some(driver);
                return Task::none();
            }
        };
        if driver.has_unresolved_recovery()
            || driver.active_operation().is_some()
            || driver.active_transfer().is_some()
        {
            if let Some(target) = self.recovery_read_target(&driver) {
                return self.recovery_read_task(driver, target);
            }
            self.status = RuntimeStatus::NeedsRecovery;
            self.driver = Some(driver);
            return Task::none();
        }
        if let Some(received) = self.queue.pop_front() {
            let Some(owner) = player.native_owner_identity() else {
                self.driver = Some(driver);
                self.status = RuntimeStatus::Unavailable;
                return Task::none();
            };
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.authorize(received, projected, owner).await;
                (driver, IoOutcome::Authorized(result))
            });
        }
        if Instant::now() >= self.next_poll {
            let delivery_wakeup = std::mem::take(&mut self.delivery_wakeup);
            self.next_poll = Instant::now() + Duration::from_secs(1);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.publish(projected.snapshot()).await;
                let outcome = match result {
                    Ok(()) => {
                        let commands = if delivery_wakeup {
                            driver.poll().await
                        } else {
                            Ok(vec![])
                        };
                        let transfers = if delivery_wakeup {
                            driver.poll_transfers().await
                        } else {
                            Ok(vec![])
                        };
                        IoOutcome::Polled {
                            commands,
                            transfers,
                        }
                    }
                    Err(error) => IoOutcome::Poll(Err(error)),
                };
                (driver, outcome)
            });
        }
        self.driver = Some(driver);
        Task::none()
    }
    pub fn update(
        &mut self,
        message: Message,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Task<Message> {
        if self.status == RuntimeStatus::Revoked
            && !matches!(
                &message,
                Message::Completed(_) | Message::Reenrolled(_)
            )
        {
            return Task::none();
        }
        if matches!(
            &message,
            Message::RetryPresence
                | Message::RetrySelectedAllocation
                | Message::RetryQueueAllocation
                | Message::RetryTransferAllocation
                | Message::RetrySourceAllocation
        ) {
            self.native_allocation_refused = false;
        }
        match message {
            Message::RetryTransferAllocation => {
                if self.status!=RuntimeStatus::Revoked && matches!(self.transfer_work,Some(transfer::TransferWork::SourceWatching {released:true,..}|transfer::TransferWork::DestinationClosed {..}|transfer::TransferWork::DestinationAllocated {..})) {self.status=RuntimeStatus::Ready;}
                Task::none()
            }
            Message::RetrySourceAllocation => {
                if (self.source_closed.is_some() || self.local_closed.is_some())
                    && self.status != RuntimeStatus::Revoked
                {
                    self.local_allocation_blocked = false;
                    self.status = RuntimeStatus::Ready;
                }
                Task::none()
            }
            Message::RetrySelectedAllocation => {
                if (self.selected_closed.is_some()
                    || self.selected_admission.is_some())
                    && self.status != RuntimeStatus::Revoked
                {
                    self.status = RuntimeStatus::Ready;
                }
                Task::none()
            }
            Message::Reenrolled(completion) => {
                let Some(work) = completion
                    .value
                    .lock()
                    .ok()
                    .and_then(|mut value| value.take())
                else {
                    return Task::none();
                };
                if completion.run != self.identity().run_id
                    || !self.reenrollment_running
                    || self.status != RuntimeStatus::Revoked
                {
                    return Task::none();
                }
                self.reenrollment_running = false;
                match work.result {
                    Ok(ready) => match work.attempt.finish(ready, player) {
                        Ok((receiver, driver, projector)) => {
                            let mut fresh = Self::with_driver(receiver, driver);
                            fresh.projector = Some(projector);
                            fresh.native_observation_protocol(
                                self.native_observation_protocol,
                            );
                            *self = fresh;
                        }
                        Err((attempt, error)) => {
                            self.retirement_hard_refusal |=
                                !attempt.admits(player);
                            self.reenrollment = Some(attempt);
                            self.reenrollment_error = Some(error);
                        }
                    },
                    Err(error) => {
                        self.retirement_hard_refusal |=
                            !work.attempt.admits(player);
                        self.reenrollment = Some(work.attempt);
                        self.reenrollment_error = Some(error);
                    }
                }
                Task::none()
            }
            Message::RetryPresence => {
                let Some(mut driver) = self.driver.take() else {
                    return Task::none();
                };
                let run = self.identity().run_id;
                task(run, async move {
                    let result = driver.read_presence().await;
                    (driver, IoOutcome::Presence(result))
                })
            }
            Message::RetryQueueAllocation => {
                if self.status != RuntimeStatus::Revoked
                    && (self.queue_await.is_some() || self.eof_source.is_some())
                {
                    if let Some(source) = self.eof_source.as_mut() {
                        source.cleanup_blocked = false;
                    }
                    self.status = RuntimeStatus::Ready;
                }
                Task::none()
            }
            Message::RetryObserved(operation) => {
                let Some(mut driver) = self.driver.take() else {
                    return Task::none();
                };
                let run = self.identity().run_id;
                let owner = player.native_owner_identity();
                if self.selected_unconfirmed.as_ref().is_some_and(|held| {
                    owner == Some(held.witness.owner())
                        && driver
                            .snapshot()
                            .records
                            .get(&operation)
                            .and_then(|r| r.observation.as_ref())
                            .is_some_and(|o| {
                                o.request.execution_id
                                    == held.witness.correlation()
                            })
                }) {
                    let mut held = self.selected_unconfirmed.take().unwrap();
                    return task(run, async move {
                        held.result = driver
                            .retry_selected_report(operation, &held.witness)
                            .await;
                        (driver, IoOutcome::SelectedReported(held))
                    });
                }
                if self.queue_unconfirmed.as_ref().is_some_and(|held| {
                    owner == Some(held.witness.owner())
                        && driver
                            .snapshot()
                            .boundaries
                            .as_ref()
                            .and_then(|m| m.get(&operation))
                            .and_then(|r| r.observation.as_ref())
                            .is_some_and(|o| {
                                o.request.execution_id
                                    == held.witness.correlation()
                            })
                }) {
                    let mut held = self.queue_unconfirmed.take().unwrap();
                    return task(run, async move {
                        held.result = driver
                            .retry_queue_report(operation, &held.witness)
                            .await;
                        (
                            driver,
                            IoOutcome::Queue(Box::new(
                                queue_boundary::QueueIo::Reported(held),
                            )),
                        )
                    });
                }
                if self.transfer_unconfirmed.as_ref().is_some_and(|held| {
                    owner == Some(held.witness.owner())
                        && driver
                            .transfer_record(operation)
                            .and_then(|r| {
                                r.source_return_observation
                                    .as_ref()
                                    .or(r.observation.as_ref())
                            })
                            .is_some_and(|o| {
                                o.request.execution_id
                                    == held.witness.correlation()
                            })
                }) {
                    let mut held = self.transfer_unconfirmed.take().unwrap();
                    return task(run, async move {
                        held.result = driver
                            .retry_transfer_report(operation, &held.witness)
                            .await;
                        (
                            driver,
                            IoOutcome::Transfer(Box::new(
                                transfer::TransferIo::Reported(held),
                            )),
                        )
                    });
                }
                // In-run controls have a durable report captured from their
                // actual native witness. Cold recovery remains GET-only.
                if driver.active_operation() == Some(operation)
                    && driver
                        .snapshot()
                        .records
                        .get(&operation)
                        .and_then(|r| r.observation.as_ref())
                        .is_some_and(|o| {
                            !matches!(
                                o.request.effect,
                                ObservedEffect::Started { .. }
                            )
                        })
                {
                    return task(run, async move {
                        let result = driver.reconcile_report(operation).await;
                        (driver, IoOutcome::Report(result))
                    });
                }
                self.driver = Some(driver);
                Task::none()
            }
            Message::Reconcile(operation) => {
                // Explicit reconciliation may re-offer the exact committed
                // SDK packet. Periodic GETs never duplicate that handoff.
                self.normal_packets_offered
                    .retain(|(_, id)| *id != operation);
                let Some(mut driver) = self.driver.take() else {
                    return Task::none();
                };
                let run = self.identity().run_id;
                task(run, async move {
                    if driver.transfer_record(operation).is_some() {
                        let result = driver.reconcile_transfer(operation).await;
                        (
                            driver,
                            IoOutcome::Transfer(Box::new(
                                transfer::TransferIo::Facts(result),
                            )),
                        )
                    } else if driver
                        .snapshot()
                        .boundaries
                        .as_ref()
                        .is_some_and(|records| records.contains_key(&operation))
                    {
                        let result =
                            driver.reconcile_queue_boundary(operation).await;
                        (
                            driver,
                            IoOutcome::Queue(Box::new(
                                queue_boundary::QueueIo::Reconciled(result),
                            )),
                        )
                    } else {
                        let result = driver.reconcile(operation).await;
                        (driver, IoOutcome::Reconciled(result))
                    }
                })
            }
            Message::Completed(completion) => {
                if completion.run != self.identity().run_id {
                    return Task::none();
                }
                let Some((mut driver, outcome)) = completion
                    .value
                    .lock()
                    .ok()
                    .and_then(|mut value| value.take())
                else {
                    return Task::none();
                };
                let mut outcome = match outcome {
                    #[cfg(all(feature = "mpv", target_os = "linux"))]
                    IoOutcome::NativeAllocated(result) => {
                        if self.status != RuntimeStatus::Revoked {
                            let result = result.and_then(|prepared| {
                                player.install_empty_companion_runtime(prepared)
                            });
                            match result {
                                Ok(allocation) => {
                                    self.idle_allocation = Some(allocation);
                                    self.status = RuntimeStatus::Ready;
                                    self.local_allocation_blocked = false;
                                    if let Some(source) =
                                        self.eof_source.as_mut()
                                    {
                                        source.cleanup_blocked = false;
                                    }
                                }
                                Err(ferrex_player_playback::companion_receiver::ReceiverRejection::BindingChanged) => {
                                    // A newer local intent owns this state. Its
                                    // obsolete empty build has no authority and
                                    // cannot make that newer intent unavailable.
                                    self.status = RuntimeStatus::Ready;
                                }
                                Err(_) => {
                                    self.native_allocation_refused = true;
                                    self.status = RuntimeStatus::Unavailable;
                                }
                            }
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::NativeStopped { proof, result } => {
                        match result {
                            Ok((authority, ack)) => {
                                self.adopt_stop_authority(authority, ack);
                            }
                            Err(DriverError::Transport(error)) => {
                                self.last_failure = Some(error);
                                self.status = RuntimeStatus::NeedsRecovery;
                            }
                            Err(_) => {
                                self.status = RuntimeStatus::NeedsRecovery
                            }
                        }
                        self.local_closed = Some(proof);
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::ProcessRegistered(result) => {
                        if self.status == RuntimeStatus::Revoked
                            || self.receiver.check_current().is_err()
                        {
                            self.driver = Some(driver);
                            return Task::none();
                        }

                        match result {
                            Ok(needs_retirement) => {
                                self.process_registered = true;
                                self.process_ready = !needs_retirement;
                                self.next_process_registration = Instant::now();
                                if self.process_ready
                                    && self.bootstrap_published
                                {
                                    self.process_notice =
                                        Some(ProcessRecoveryNotice::Recovered);
                                }
                            }
                            Err(error) => self.note_process_failure(&error),
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::BootstrapPublished { gate, idle, result } => {
                        if self.status == RuntimeStatus::Revoked
                            || self.receiver.check_current().is_err()
                        {
                            self.driver = Some(driver);
                            return Task::none();
                        }

                        match result {
                            Ok(())
                                if self
                                    .receiver
                                    .effect_fence()
                                    .check(self.identity().run_id, gate)
                                    .is_ok() =>
                            {
                                self.bootstrap_published = true;
                                self.bootstrap_idle_gate = idle.then_some(gate);
                                if self.process_ready {
                                    self.process_notice =
                                        Some(ProcessRecoveryNotice::Recovered);
                                } else if !idle && self.process_registered {
                                    self.process_notice =
                                        Some(ProcessRecoveryNotice::NeedsIdle);
                                }
                            }
                            Ok(()) => {
                                self.bootstrap_idle_gate = None;
                                self.bootstrap_published = false;
                            }
                            Err(error) => self.note_process_failure(&error),
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::ProcessReady(result) => {
                        if self.status == RuntimeStatus::Revoked
                            || self.receiver.check_current().is_err()
                        {
                            self.driver = Some(driver);
                            return Task::none();
                        }

                        self.process_ready = result.is_ok();
                        match result {
                            Ok(()) => {
                                if self.bootstrap_published
                                    && !self.local_intent_pending
                                {
                                    self.process_notice =
                                        Some(ProcessRecoveryNotice::Recovered);
                                }
                                self.status =
                                    if driver.has_unresolved_recovery() {
                                        RuntimeStatus::NeedsRecovery
                                    } else {
                                        RuntimeStatus::Ready
                                    };
                            }
                            Err(error) => self.note_process_failure(&error),
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::WorkerClosed(result) => {
                        match result {
                            Ok(proof)
                                if self.status == RuntimeStatus::Revoked =>
                            {
                                self.retired_executor = Some(proof)
                            }
                            Ok(proof) => self.local_closed = Some(proof),
                            Err(_) => {
                                self.retirement_hard_refusal = true;
                                self.status =
                                    if self.status == RuntimeStatus::Revoked {
                                        RuntimeStatus::Revoked
                                    } else {
                                        RuntimeStatus::NeedsRecovery
                                    };
                            }
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::WorkerRotated { proof, result } => {
                        let stopped_worker_joined = result.is_ok()
                            && proof.native_quiescence().worker_joined();
                        if let Err(proof) = self.retain_closed_executor(proof) {
                            self.local_closed = Some(proof);
                            self.retirement_hard_refusal = true;
                        }
                        if self.status != RuntimeStatus::Revoked {
                            self.status = if result.is_ok() {
                                RuntimeStatus::Ready
                            } else {
                                RuntimeStatus::NeedsRecovery
                            };
                        }
                        if stopped_worker_joined {
                            // The sole Driver has joined every earlier transfer
                            // completion and the old native worker is gone. A
                            // new generation may admit a fresh explicit intent;
                            // durable unknown effects remain in the journal.
                            self.transfer_stop_requested = false;
                            self.transfer_admission = false;
                            self.transfer_input_waiting = false;
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    IoOutcome::Transfer(outcome) => {
                        return self.finish_transfer(
                            driver, *outcome, player, context,
                        );
                    }
                    IoOutcome::Polled {
                        commands,
                        transfers,
                    } => {
                        return self.finish_transfer_poll(
                            driver, commands, transfers, player,
                        );
                    }
                    IoOutcome::Source(outcome) => {
                        return self.finish_source(driver, *outcome, player);
                    }
                    IoOutcome::Queue(outcome) => {
                        return self.finish_queue(driver, *outcome, player);
                    }
                    ordinary => ordinary,
                };
                if let IoOutcome::SelectedAuthorized { retained, .. } =
                    &mut outcome
                    && let Some(proof) = retained.take()
                {
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.revoke(player);
                        self.retirement_hard_refusal = true;
                        self.retired_executor = Some(proof);
                    }
                }
                if self.status == RuntimeStatus::Revoked {
                    match outcome {
                        IoOutcome::SelectedClosed { result, .. } => {
                            self.selected_closing = false;
                            match result {
                                Ok(proof) => {
                                    self.retired_executor = Some(proof)
                                }
                                Err(_) => self.retirement_hard_refusal = true,
                            }
                        }
                        IoOutcome::Retired(Ok(proof)) => {
                            self.retired_executor = Some(proof)
                        }
                        IoOutcome::Retired(Err(_)) => {
                            self.retirement_refused = true;
                            self.retirement_hard_refusal = true;
                        }
                        IoOutcome::RetirementBatch {
                            proof,
                            retained,
                            results,
                            boundaries,
                            transfers,
                        } => {
                            self.retired_executor = Some(proof);
                            self.retained_executors = retained;
                            self.retirement_results = results;
                            self.boundary_retirement_results = boundaries;
                            self.transfer_retirement_results = transfers;
                        }
                        _ => {}
                    }
                    self.driver = Some(driver);
                    return Task::none();
                }
                if let IoOutcome::Presence(result) = outcome {
                    match result {
                        Ok(lease) => {
                            if self.receiver.accept_presence(lease).is_err() {
                                self.status = RuntimeStatus::Unavailable;
                            }
                        }
                        Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                    }
                    self.driver = Some(driver);
                    return Task::none();
                }
                if self.status == RuntimeStatus::Revoked
                    || self.receiver.check_current().is_err()
                {
                    // The closure completion is a local fact. Preserve it even
                    // if a publication/lease became stale before this GUI turn;
                    // no fresh load authority is admitted by doing so.
                    if let IoOutcome::SelectedClosed { received, result } =
                        outcome
                    {
                        self.selected_closing = false;
                        if let Ok(proof) = result {
                            self.selected_closed = Some((received, proof));
                        }
                        if matches!(
                            self.receiver.check_current(),
                            Err(super::ReceiverRejection::BindingChanged)
                        ) {
                            self.revoke(player);
                        } else {
                            self.status = RuntimeStatus::Unavailable;
                        }
                        self.driver = Some(driver);
                        return Task::none();
                    }
                    if matches!(
                        self.receiver.check_current(),
                        Err(super::ReceiverRejection::Expired)
                    ) {
                        self.status = RuntimeStatus::Unavailable;
                    } else {
                        self.revoke(player);
                    }
                    self.driver = Some(driver);
                    return Task::none();
                }
                match outcome {
                    IoOutcome::Transfer(_) | IoOutcome::Polled { .. } => {
                        unreachable!("transfer return consumed above")
                    }
                    IoOutcome::Source(_) => {
                        unreachable!("source return consumed above")
                    }
                    IoOutcome::Queue(_) => {
                        unreachable!("queue return consumed above")
                    }
                    IoOutcome::IdleCapabilities(result) => {
                        self.idle_capabilities = Some(match result {
                            Ok(caps)
                                if caps.version == 1
                                    && caps.target_state
                                    && caps.command_lifecycle
                                    && caps.actions.contains(
                                        &ActionKind::PlaySelected,
                                    ) =>
                            {
                                [
                                    ContextKind::Ordinary,
                                    ContextKind::FiniteChannel,
                                    ContextKind::PersonalChannel,
                                ]
                                .into_iter()
                                .filter(|kind| caps.contexts.contains(kind))
                                .collect()
                            }
                            _ => vec![],
                        });
                    }
                    IoOutcome::SelectedAcknowledged(result) => match result {
                        Ok(received) => {
                            self.selected_admission = Some(
                                selected_start::SelectedAdmission::Acknowledged(
                                    received,
                                ),
                            )
                        }
                        Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                    },
                    IoOutcome::SelectedClosed { received, result } => {
                        self.selected_closing = false;
                        match result {
                            Ok(proof) => {
                                self.selected_closed = Some((received, proof))
                            }
                            Err(_) => {
                                self.status = RuntimeStatus::NeedsRecovery
                            }
                        }
                    }
                    IoOutcome::SelectedAuthorized { result, .. } => {
                        let confirmed = match result.as_ref() {
                            Ok((SelectedPreparation::Load(_), _)) => true,
                            Ok((SelectedPreparation::Facts { reply: ChannelStartReply::Facts { receipt, .. }, .. }, _)) => selected_start::authorization_committed_or_retired(receipt),
                            _ => false,
                        };
                        self.finish_selected_authorization(confirmed);
                        match result {
                            Ok((
                                SelectedPreparation::Load(authorization),
                                Some(Ok(source)),
                            )) => {
                                let operation = authorization.operation();
                                match driver.dispatch_selected(
                                    authorization,
                                    source,
                                    player,
                                ) {
                                    Ok(pending) => {
                                        self.pending_selected = Some(pending)
                                    }
                                    Err(_) => {
                                        self.status =
                                            RuntimeStatus::NeedsRecovery;
                                        let run = self.identity().run_id;
                                        return task(run, async move {
                                            let result = driver
                                                .mark_unknown(operation)
                                                .await;
                                            let result = match result {
                                                Ok(()) => {
                                                    driver
                                                        .reconcile(operation)
                                                        .await
                                                }
                                                Err(error) => Err(error),
                                            };
                                            (
                                                driver,
                                                IoOutcome::Reconciled(result),
                                            )
                                        });
                                    }
                                }
                            }
                            Ok((
                                SelectedPreparation::Load(authorization),
                                Some(Err(_)),
                            )) => {
                                let run = self.identity().run_id;
                                return task(run, async move {
                                    let result = driver
                                        .fail_selected_without_native(
                                            authorization,
                                        )
                                        .await;
                                    (driver, IoOutcome::SelectedFailed(result))
                                });
                            }
                            Ok((
                                SelectedPreparation::Facts {
                                    allocation,
                                    reply,
                                },
                                None,
                            )) => {
                                self.idle_allocation = Some(allocation);
                                self.channel_start_facts = Some(reply);
                                self.status =
                                    if driver.active_operation().is_some()
                                        || driver.has_unresolved_recovery()
                                    {
                                        RuntimeStatus::NeedsRecovery
                                    } else {
                                        RuntimeStatus::Ready
                                    };
                            }
                            _ => self.status = RuntimeStatus::NeedsRecovery,
                        }
                    }
                    IoOutcome::SelectedReported(returned) => {
                        if returned.result.is_ok() {
                            self.status =
                                if self.commit_selected(returned, player) {
                                    RuntimeStatus::Ready
                                } else {
                                    RuntimeStatus::NeedsRecovery
                                };
                        } else {
                            self.selected_unconfirmed = Some(returned);
                            self.status = RuntimeStatus::NeedsRecovery;
                        }
                    }
                    IoOutcome::SelectedFailed(returned) => {
                        self.idle_allocation = Some(returned.allocation);
                        self.status =
                            if returned.result.as_ref().is_ok_and(|receipt| {
                                matches!(
                                    receipt.execution,
                                    Execution::FailedBeforeEffect
                                )
                            }) && driver.active_operation().is_none()
                                && !driver.has_unresolved_recovery()
                            {
                                RuntimeStatus::Ready
                            } else {
                                RuntimeStatus::NeedsRecovery
                            };
                    }
                    IoOutcome::Retired(_) => self.retirement_refused = true,
                    IoOutcome::RetirementBatch { .. } => {
                        self.retirement_refused = true
                    }
                    IoOutcome::Poll(Ok(received)) => {
                        if self.queue.len() + received.len() > 64 {
                            self.status = RuntimeStatus::NeedsRecovery;
                        } else {
                            self.queue.extend(received);
                            self.status = RuntimeStatus::Ready;
                        }
                    }
                    IoOutcome::Epoch(Ok(ack)) => {
                        let result = match self.projector.as_mut() {
                            Some(projector) => projector.acknowledge_epoch(ack),
                            None => {
                                SnapshotProjector::new(&self.receiver, &ack)
                                    .map(|mut projector| {
                                        projector.native_observation_protocol(
                                            self.native_observation_protocol,
                                        );
                                        self.projector = Some(projector);
                                    })
                            }
                        };
                        if result.is_err() {
                            self.status = RuntimeStatus::NeedsRecovery;
                        } else if let Some(operation) =
                            driver.active_operation()
                        {
                            let run = self.identity().run_id;
                            return task(run, async move {
                                let result = driver.reconcile(operation).await;
                                (driver, IoOutcome::Reconciled(result))
                            });
                        } else {
                            self.status = if driver.has_unresolved_recovery() {
                                RuntimeStatus::NeedsRecovery
                            } else {
                                RuntimeStatus::Ready
                            };
                        }
                    }
                    IoOutcome::Presence(Ok(lease)) => {
                        if self.receiver.accept_presence(lease).is_err() {
                            self.status = RuntimeStatus::Unavailable;
                        }
                    }
                    IoOutcome::Authorized(Ok(authorization)) => {
                        let projected = player
                            .companion_readback()
                            .map_err(|_| DriverError::Unavailable)
                            .and_then(|native| {
                                self.projector
                                    .as_mut()
                                    .ok_or(DriverError::Unavailable)?
                                    .project(
                                        native,
                                        context
                                            .ok_or(DriverError::Unavailable)?,
                                    )
                            });
                        match projected.and_then(|projected| {
                            driver.dispatch(authorization, player, &projected)
                        }) {
                            Ok(pending) => {
                                if self.projector.as_mut().is_some_and(
                                    |projector| {
                                        projector
                                            .expect_remote(&pending)
                                            .is_ok()
                                    },
                                ) {
                                    self.pending = Some(pending);
                                } else {
                                    player.abandon_companion_control(
                                        pending.native_handle(),
                                    );
                                    self.status = RuntimeStatus::NeedsRecovery;
                                }
                            }
                            Err(_) => {
                                self.status = RuntimeStatus::NeedsRecovery
                            }
                        }
                    }
                    IoOutcome::Reconciled(Ok(receipt)) => {
                        self.reconcile_selected_publication(&receipt);
                        self.publish_accepted_source(
                            &driver,
                            receipt.operation_id,
                        );
                        if self.selected_unconfirmed.as_ref().is_some_and(|held|
                            receipt.execution==Execution::Observed && receipt.execution_id==Some(held.witness.correlation())
                                && matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==held.witness.context())) {
                            let held=self.selected_unconfirmed.take().unwrap();
                            if !self.commit_selected(held,player) {self.status=RuntimeStatus::NeedsRecovery;self.driver=Some(driver);return Task::none();}
                        }
                        self.status = if driver.has_unresolved_recovery()
                            || driver.active_operation().is_some()
                            || self.selected_unconfirmed.is_some()
                        {
                            RuntimeStatus::NeedsRecovery
                        } else {
                            RuntimeStatus::Ready
                        };
                    }
                    IoOutcome::Report(Ok(_)) => {
                        self.status = if driver.has_unresolved_recovery()
                            || driver.active_operation().is_some()
                        {
                            RuntimeStatus::NeedsRecovery
                        } else {
                            RuntimeStatus::Ready
                        };
                    }
                    IoOutcome::Poll(Err(DriverError::Unavailable)) => {
                        self.status = RuntimeStatus::Unavailable
                    }
                    _ => self.status = RuntimeStatus::NeedsRecovery,
                }
                self.driver = Some(driver);
                Task::none()
            }
        }
    }
    fn wait_closed_native(&mut self, mut driver: Driver) -> Task<Message> {
        if Instant::now() >= self.next_presence {
            self.next_presence = Instant::now() + Duration::from_secs(10);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.read_presence().await;
                (driver, IoOutcome::Presence(result))
            });
        }
        self.driver = Some(driver);
        Task::none()
    }
}
fn task(
    run: Uuid,
    future: impl std::future::Future<Output = (Driver, IoOutcome)> + Send + 'static,
) -> Task<Message> {
    Task::perform(future, move |value| {
        Message::Completed(Completion {
            run,
            value: Arc::new(Mutex::new(Some(value))),
        })
    })
}
mod queue_boundary;
mod source_boundary;
mod transfer;
pub use queue_boundary::{AcceptedEof, EofInput};
pub use source_boundary::{AcceptedSource, SourceObservationInput};
pub use transfer::{AcceptedTransferSource, TransferSourceIdle};
mod selected_start;

#[cfg(test)]
mod drain_tests;
#[cfg(test)]
mod reenrollment_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod selected_tests;

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
mod bootstrap_tests;

mod process_bootstrap;
pub use process_bootstrap::ProcessRecoveryNotice;
