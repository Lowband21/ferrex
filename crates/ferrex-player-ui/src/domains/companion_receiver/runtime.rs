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
    collections::VecDeque,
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
pub struct Runtime {
    receiver: Receiver,
    driver: Option<Driver>,
    projector: Option<SnapshotProjector>,
    queue: VecDeque<ReceivedOperation>,
    pending: Option<PendingExecution>,
    status: RuntimeStatus,
    next_poll: Instant,
    next_presence: Instant,
    local_intent_pending: bool,
    retirement_pending: Option<PendingExecutorRetirement>,
    retirement_native: Option<NativeExecutorQuiescence>,
    retired_executor: Option<RetiredExecutor>,
    retirement_refused: bool,
    retirement_hard_refusal: bool,
    retirement_results: Vec<(Uuid, Result<RetiredReceiverFacts, DriverError>)>,
    c1_native_boundary: Option<NativeExecutorQuiescence>,
    reenrollment: Option<super::enrollment::rebind::Attempt>,
    reenrollment_running: bool,
    reenrollment_error: Option<DriverError>,
    source_api: Option<Arc<dyn ferrex_player_api::services::api::ApiService>>,
    idle_allocation: Option<AllocatedNativeRuntime>,
    idle_capabilities: Option<bool>,
    next_idle_capabilities: Instant,
    selected_acknowledged: Option<ReceivedOperation>,
    pending_selected: Option<PendingSelectedStart>,
    selected_unconfirmed: Option<SelectedReportReturn>,
    started_ordinary: Option<StartedOrdinary>,
}
#[derive(Debug)]
pub struct StartedOrdinary {
    pub binding: ferrex_core::domain::watch::OrdinaryViewingBinding,
    pub initial_viewing_revision: u64,
}
#[derive(Debug, Clone)]
pub enum Message {
    Reenrolled(ReenrollmentCompletion),
    Completed(Completion),
    Reconcile(Uuid),
    RetryPresence,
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
    IdleCapabilities(Result<ConnectedServiceCapabilities, DriverError>),
    SelectedAcknowledged(Result<ReceivedOperation, DriverError>),
    SelectedAuthorized(
        Result<
            (
                AuthorizedSelectedStart,
                Result<
                    ferrex_player_playback::contract::PlaybackSource,
                    DriverError,
                >,
            ),
            DriverError,
        >,
    ),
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
        results: Vec<(Uuid, Result<RetiredReceiverFacts, DriverError>)>,
    },
}
impl Runtime {
    pub async fn open(
        receiver: Receiver,
        root: PathBuf,
    ) -> Result<Self, DriverError> {
        let driver = Driver::open(&receiver, root).await?;
        Ok(Self::with_driver(receiver, driver))
    }
    pub async fn enroll(
        session: ferrex_player_api::companion::CompanionSession,
        root: PathBuf,
    ) -> Result<Self, DriverError> {
        let (receiver, mut driver) =
            super::enrollment::open(session, root).await?;
        let ack = driver.bootstrap_enrollment().await?;
        let projector = SnapshotProjector::new(&receiver, &ack)?;
        let mut runtime = Self::with_driver(receiver, driver);
        runtime.projector = Some(projector);
        Ok(runtime)
    }
    fn with_driver(receiver: Receiver, driver: Driver) -> Self {
        let status = if driver.has_unresolved_recovery() {
            RuntimeStatus::NeedsRecovery
        } else {
            RuntimeStatus::Ready
        };
        let now = Instant::now();
        Self {
            receiver,
            driver: Some(driver),
            projector: None,
            queue: VecDeque::new(),
            pending: None,
            status,
            next_poll: now,
            next_presence: now + Duration::from_secs(10),
            local_intent_pending: false,
            retirement_pending: None,
            retirement_native: None,
            retired_executor: None,
            retirement_refused: false,
            retirement_hard_refusal: false,
            retirement_results: Vec::new(),
            c1_native_boundary: None,
            reenrollment: None,
            reenrollment_running: false,
            reenrollment_error: None,
            source_api: None,
            idle_allocation: None,
            idle_capabilities: None,
            next_idle_capabilities: now,
            selected_acknowledged: None,
            pending_selected: None,
            selected_unconfirmed: None,
            started_ordinary: None,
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
    pub fn status(&self) -> RuntimeStatus {
        self.status
    }
    pub fn scope_is_current(&self) -> bool {
        self.receiver.check_current().is_ok()
    }
    pub fn revoke(&mut self, player: &mut PlayerDomainState) {
        if self.status == RuntimeStatus::Revoked {
            return;
        }
        self.receiver.revoke(player);
        if let Some(pending) = self.pending.take() {
            player.abandon_companion_control(pending.native_handle());
        }
        if let Some(pending) = self.pending_selected.take() {
            player.abandon_companion_start(pending.into_native());
        }
        self.status = RuntimeStatus::Revoked;
        match player.retire_companion_executor() {
            Ok(pending) => self.retirement_pending = Some(pending),
            Err(_) => {
                self.retirement_refused = true;
                self.retirement_hard_refusal =
                    player.native_owner_identity().is_some();
            }
        }
    }
    pub fn take_retired_executor(&mut self) -> Option<RetiredExecutor> {
        self.retired_executor.take()
    }
    pub fn retirement_results(
        &self,
    ) -> &[(Uuid, Result<RetiredReceiverFacts, DriverError>)] {
        &self.retirement_results
    }
    pub fn needs_factual_retirement(&self) -> bool {
        self.retired_executor.is_some()
            && self.driver.as_ref().is_some_and(|driver| {
                driver.snapshot().records.iter().any(|(operation, record)| {
                    record.authorization.is_some()
                        && record.retirement.as_ref().is_none_or(|retirement| {
                            retirement.response.is_none()
                        })
                        && !self
                            .retirement_results
                            .iter()
                            .any(|(seen, _)| seen == operation)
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
                } else {
                    let needs_execution =
                        driver.snapshot().records[&operation].permit.is_none();
                    let facts = if needs_execution {
                        driver
                            .reconcile_retired(current.clone(), operation)
                            .await
                            .map(|_| ())
                    } else {
                        Ok(())
                    };
                    match facts.and_then(|_| {
                        driver.prepare_retirement(
                            &proof,
                            current.clone(),
                            operation,
                        )
                    }) {
                        Ok(pending) => driver.retire_receiver(pending).await,
                        Err(error) => Err(error),
                    }
                };
                results.push((operation, result));
            }
            (driver, IoOutcome::RetirementBatch { proof, results })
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
        if self
            .retired_executor
            .as_ref()
            .is_some_and(|proof| proof.scope() == &driver.snapshot().scope)
        {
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
            let boundary = if let Some(proof) = self.retired_executor.take() {
                Boundary::Executor(proof)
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
                    self.retirement_refused = true;
                    self.retirement_hard_refusal = true;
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
    pub fn local_intent(&mut self, player: &mut PlayerDomainState) {
        self.local_intent_pending = true;
        self.receiver.effect_fence().invalidate();
        player.invalidate_companion_execution();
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
            return Task::none();
        }
        let Some(mut driver) = self.driver.take() else {
            return Task::none();
        };
        if self.pending_selected.is_some()
            || self.selected_acknowledged.is_some()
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
                let result = driver.refresh_presence().await;
                (driver, IoOutcome::Presence(result))
            });
        }
        if context.is_none() {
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
        {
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
            self.next_poll = Instant::now() + Duration::from_secs(1);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.publish(projected.snapshot()).await;
                let result = match result {
                    Ok(()) => driver.poll().await,
                    Err(error) => Err(error),
                };
                (driver, IoOutcome::Poll(result))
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
        match message {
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
            Message::Reconcile(operation) => {
                let Some(mut driver) = self.driver.take() else {
                    return Task::none();
                };
                let run = self.identity().run_id;
                task(run, async move {
                    let result = driver.reconcile(operation).await;
                    (driver, IoOutcome::Reconciled(result))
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
                if self.status == RuntimeStatus::Revoked {
                    match outcome {
                        IoOutcome::Retired(Ok(proof)) => {
                            self.retired_executor = Some(proof)
                        }
                        IoOutcome::Retired(Err(_)) => {
                            self.retirement_refused = true;
                            self.retirement_hard_refusal = true;
                        }
                        IoOutcome::RetirementBatch { proof, results } => {
                            self.retired_executor = Some(proof);
                            self.retirement_results = results;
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
                    IoOutcome::IdleCapabilities(result) => {
                        self.idle_capabilities =
                            Some(result.is_ok_and(|caps| {
                                caps.version == 1
                                    && caps.target_state
                                    && caps.command_lifecycle
                                    && caps
                                        .actions
                                        .contains(&ActionKind::PlaySelected)
                                    && caps
                                        .contexts
                                        .contains(&ContextKind::Ordinary)
                            }));
                    }
                    IoOutcome::SelectedAcknowledged(result) => match result {
                        Ok(received) => {
                            self.selected_acknowledged = Some(received)
                        }
                        Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                    },
                    IoOutcome::SelectedAuthorized(result) => match result {
                        Ok((authorization, Ok(source))) => {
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
                                    self.status = RuntimeStatus::NeedsRecovery;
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
                                        (driver, IoOutcome::Reconciled(result))
                                    });
                                }
                            }
                        }
                        Ok((authorization, Err(_))) => {
                            let run = self.identity().run_id;
                            return task(run, async move {
                                let result = driver
                                    .fail_selected_without_native(authorization)
                                    .await;
                                (driver, IoOutcome::SelectedFailed(result))
                            });
                        }
                        Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                    },
                    IoOutcome::SelectedReported(returned) => {
                        if returned.result.is_ok() {
                            let binding = returned.witness.binding().clone();
                            let initial_viewing_revision =
                                returned.initial_viewing_revision;
                            if player.commit_companion_started(
                                returned.witness,
                                initial_viewing_revision,
                            ) {
                                self.started_ordinary = Some(StartedOrdinary {
                                    binding,
                                    initial_viewing_revision,
                                });
                                self.status = RuntimeStatus::Ready;
                            } else {
                                self.status = RuntimeStatus::NeedsRecovery;
                            }
                        } else {
                            self.selected_unconfirmed = Some(returned);
                            self.status = RuntimeStatus::NeedsRecovery;
                        }
                    }
                    IoOutcome::SelectedFailed(returned) => {
                        self.idle_allocation = Some(returned.allocation);
                        self.status = if returned.result.is_ok() {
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
                                    .map(|projector| {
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
                        if self.selected_unconfirmed.as_ref().is_some_and(|held|
                            receipt.execution==Execution::Observed && receipt.execution_id==Some(held.witness.correlation())
                                && matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context:PlaybackContext::Ordinary {binding},..}) if binding==held.witness.binding())) {
                            let held=self.selected_unconfirmed.take().unwrap();
                            let binding=held.witness.binding().clone();
                            if player.commit_companion_started(held.witness,held.initial_viewing_revision) {
                                self.started_ordinary=Some(StartedOrdinary {binding,initial_viewing_revision:held.initial_viewing_revision});
                            } else {self.status=RuntimeStatus::NeedsRecovery;self.driver=Some(driver);return Task::none();}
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
mod selected_start;

#[cfg(test)]
mod drain_tests;
#[cfg(test)]
mod reenrollment_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod selected_tests;
