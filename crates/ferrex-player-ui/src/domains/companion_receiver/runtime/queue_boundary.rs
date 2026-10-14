//! EOF work remains inside the one retained Runtime and its sole Driver task.
use super::*;
use ferrex_player_playback::companion_receiver::NativeEofBoundary;
#[derive(Debug)]
pub struct EofInput {
    pub native: NativeEofBoundary,
    pub context: PlaybackContext,
    pub eof: IdentifiedObservation,
    pub normal_request_bytes: Vec<u8>,
}
#[derive(Debug)]
pub(super) struct ProjectedInput {
    captured: ProjectedEof,
    eof: IdentifiedObservation,
    bytes: Vec<u8>,
}
#[derive(Debug)]
pub(super) struct EofClosing {
    input: ProjectedInput,
    closing: ClosingNativeExecutor,
    pub(super) pending: PendingExecutorRetirement,
}
#[derive(Debug)]
pub(super) struct EofSource {
    captured: ProjectedEof,
    pub(super) proof: RetiredExecutor,
    released: bool,
    rotated: bool,
    pub(super) cleanup_blocked: bool,
    eof: IdentifiedObservation,
    bytes: Vec<u8>,
}
#[derive(Debug)]
pub struct AcceptedEof {
    pub operation: Uuid,
    pub scope: super::super::journal::Scope,
    pub eof: IdentifiedObservation,
    pub normal_request_bytes: Vec<u8>,
}
#[derive(Debug)]
pub(super) enum QueueIo {
    AcceptedAcknowledged {
        operation: Uuid,
        result: Result<(), DriverError>,
    },
    Rotated {
        source: EofSource,
        awaiting: AwaitQueueRuntime,
        allocation: AllocatedNativeRuntime,
        result: Result<(), DriverError>,
    },
    NormalAcknowledged {
        operation: Uuid,
        result: Result<Option<NormalEofContinuation>, DriverError>,
    },
    NormalRotated {
        proof: RetiredExecutor,
        allocation: Option<AllocatedNativeRuntime>,
        result: Result<(), DriverError>,
    },
    Bound {
        input: EofInput,
        result: Result<(), DriverError>,
    },
    Closed {
        input: ProjectedInput,
        result: Result<RetiredExecutor, DriverError>,
    },
    Decided {
        proof: RetiredExecutor,
        eof: IdentifiedObservation,
        bytes: Vec<u8>,
        returned: QueueEofReturn,
    },
    Prepared {
        proof: RetiredExecutor,
        captured: ProjectedEof,
        result: Result<
            (
                QueuePreparation,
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
    Reported(QueueReportReturn),
    Failed(QueueFailureReturn),
    Reconciled(Result<QueueBoundaryReceipt, DriverError>),
}
impl Runtime {
    pub fn acknowledge_accepted_eof(
        &mut self,
        operation: Uuid,
        receipt: super::super::journal::NormalObservationReceipt,
    ) -> Result<Task<Message>, super::super::journal::NormalObservationReceipt>
    {
        if self.driver.is_none() {
            return Err(receipt);
        }
        let mut driver = self.driver.take().unwrap();
        let run = self.identity().run_id;
        Ok(task(run, async move {
            let result =
                driver.acknowledge_accepted_eof(operation, receipt).await;
            (
                driver,
                IoOutcome::Queue(Box::new(QueueIo::AcceptedAcknowledged {
                    operation,
                    result,
                })),
            )
        }))
    }
    /// The existing SDK supplies its already frozen request, without posting or
    /// normal advance. A busy slot returns the same non-cloneable native seal.
    pub fn offer_eof(
        &mut self,
        input: EofInput,
        player: &PlayerDomainState,
    ) -> Result<(), EofInput> {
        if self.status == RuntimeStatus::Revoked
            || self.eof_input.is_some()
            || self.eof_closing.is_some()
            || self.eof_join_running
            || self.eof_source.is_some()
            || !player.admits_companion_eof(&input.native)
        {
            return Err(input);
        }
        self.eof_input = Some(input);
        Ok(())
    }
    pub fn take_normal_eof_delegate(&mut self) -> Option<NormalEofDelegation> {
        if !self.driver.as_ref().is_some_and(|d| {
            self.normal_eof_delegate
                .as_ref()
                .is_some_and(|value| d.admits_normal_eof_delegate(value))
        }) {
            return None;
        }
        self.normal_eof_delegate.take()
    }
    /// Factual SDK acknowledgement input only. It never asks the normal SDK to
    /// advance or load a directive returned by historical command readback.
    pub fn acknowledge_normal_eof(
        &mut self,
        delegate: NormalEofDelegation,
        receipt: super::super::journal::NormalEofReceipt,
    ) -> Result<
        Task<Message>,
        (NormalEofDelegation, super::super::journal::NormalEofReceipt),
    > {
        let Some(driver) = self.driver.as_ref() else {
            return Err((delegate, receipt));
        };
        if !driver.owns_normal_eof_delegate(&delegate) {
            return Err((delegate, receipt));
        }
        let mut driver = self.driver.take().unwrap();
        let run = self.identity().run_id;
        let operation = delegate.operation_id();
        Ok(task(run, async move {
            let result = driver.acknowledge_normal_eof(delegate, receipt).await;
            (
                driver,
                IoOutcome::Queue(Box::new(QueueIo::NormalAcknowledged {
                    operation,
                    result,
                })),
            )
        }))
    }
    pub fn take_accepted_eof(&mut self) -> Option<AcceptedEof> {
        self.accepted_eof.take()
    }
    pub fn take_normal_eof_continuation(
        &mut self,
        player: &PlayerDomainState,
    ) -> Option<NormalEofContinuation> {
        let driver = self.driver.as_ref()?;
        let value = self.normal_eof_continuation.take()?;
        if driver.admits_normal_eof_continuation(&value)
            && player.native_owner_identity() == Some(value.native_owner())
            && player.playback_attempt == value.playback_attempt()
            && player.playback_snapshot().is_some_and(|s| {
                s.state
                    == ferrex_player_playback::contract::PlaybackState::Ended
                    && s.end_reason
                        == Some(
                            ferrex_player_playback::contract::EndReason::Eof,
                        )
            })
        {
            Some(value)
        } else {
            None
        }
    }
    pub fn queue_boundary_receipt(&self) -> Option<&QueueBoundaryReceipt> {
        self.queue_boundary_receipt.as_ref()
    }
    pub(super) fn has_queue_work(&self) -> bool {
        self.eof_source.is_some()
            || self.eof_input.is_some()
            || self.eof_closing.is_some()
            || self.queue_await.is_some()
            || self.pending_queue_start.is_some()
    }
    pub(super) fn tick_queue(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Result<Task<Message>, Driver> {
        if self.pending_queue_start.is_none()
            && Instant::now() >= self.next_presence
        {
            self.next_presence = Instant::now() + Duration::from_secs(10);
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result = driver.refresh_presence().await;
                (driver, IoOutcome::Presence(result))
            }));
        }
        if let Some(pending) = self.pending_queue_start.take() {
            let run = self.identity().run_id;
            let Some(projector) = self.projector.as_mut() else {
                pending.abandon(player);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            return match driver.observe_queue_start(pending, player, projector)
            {
                QueueExecutionReadback::Pending(pending) => {
                    self.pending_queue_start = Some(pending);
                    Err(driver)
                }
                QueueExecutionReadback::Started(report) => {
                    Ok(task(run, async move {
                        let result = driver.report_queue_start(report).await;
                        (
                            driver,
                            IoOutcome::Queue(Box::new(QueueIo::Reported(
                                result,
                            ))),
                        )
                    }))
                }
                QueueExecutionReadback::Unknown { operation } => {
                    self.status = RuntimeStatus::NeedsRecovery;
                    Ok(task(run, async move {
                        let result = match driver
                            .mark_queue_unknown(operation)
                            .await
                        {
                            Ok(()) => {
                                driver.reconcile_queue_boundary(operation).await
                            }
                            Err(e) => Err(e),
                        };
                        (
                            driver,
                            IoOutcome::Queue(Box::new(QueueIo::Reconciled(
                                result,
                            ))),
                        )
                    }))
                }
            };
        }
        if let Some(boundary) = self.eof_closing.take() {
            return match player.read_executor_retirement(boundary.pending) {
                ExecutorRetirementReadback::Pending(pending) => {
                    self.eof_closing = Some(EofClosing {
                        pending,
                        ..boundary
                    });
                    Err(driver)
                }
                ExecutorRetirementReadback::Quiescent(native) => {
                    self.eof_join_running = true;
                    let run = self.identity().run_id;
                    Ok(task(run, async move {
                        let result = driver
                            .close_native_boundary(boundary.closing, native)
                            .await;
                        (
                            driver,
                            IoOutcome::Queue(Box::new(QueueIo::Closed {
                                input: boundary.input,
                                result,
                            })),
                        )
                    }))
                }
                _ => {
                    self.retirement_hard_refusal = true;
                    self.status = RuntimeStatus::NeedsRecovery;
                    Err(driver)
                }
            };
        }
        if self.queue_await.is_some()
            && self.status == RuntimeStatus::NeedsRecovery
        {
            return Err(driver);
        }
        if let Some(awaiting) = self.queue_await.take() {
            if !self.accepted_eof_acknowledged {
                self.queue_await = Some(awaiting);
                return Err(driver);
            }
            let Some(mut source) = self.eof_source.take() else {
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            if self.source_api.is_none() || self.projector.is_none() {
                self.eof_source = Some(source);
                self.queue_await = Some(awaiting);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            if !source.released
                && !player.release_closed_companion_eof(
                    source.captured.native(),
                    source.proof.native_quiescence(),
                )
            {
                self.eof_source = Some(source);
                self.queue_await = Some(awaiting);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            source.released = true;
            let allocation = match self.queue_allocation.take() {
                Some(allocation) => allocation,
                None => match player.allocate_empty_companion_runtime() {
                    Ok(allocation) => allocation,
                    Err(_) => {
                        self.eof_source = Some(source);
                        self.queue_await = Some(awaiting);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                },
            };
            if !source.rotated {
                let run = self.identity().run_id;
                return Ok(task(run, async move {
                    let result = driver
                        .rotate_native_executor(
                            &source.proof,
                            allocation.owner(),
                        )
                        .await;
                    (
                        driver,
                        IoOutcome::Queue(Box::new(QueueIo::Rotated {
                            source,
                            awaiting,
                            allocation,
                            result,
                        })),
                    )
                }));
            }
            let projected = player
                .read_empty_companion_runtime(&allocation)
                .map_err(|_| DriverError::Fenced)
                .and_then(|native| {
                    self.projector
                        .as_mut()
                        .ok_or(DriverError::Unavailable)?
                        .project_empty(native, awaiting.contexts())
                });
            let projected = match projected {
                Ok(projected) => projected,
                Err(_) => {
                    self.queue_allocation = Some(allocation);
                    self.eof_source = Some(source);
                    self.queue_await = Some(awaiting);
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
            };
            let Some(api) = self.source_api.clone() else {
                self.eof_source = Some(source);
                self.queue_await = Some(awaiting);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result = driver
                    .prepare_queue_runtime(awaiting, allocation, projected)
                    .await;
                let result = match result {
                    Ok(QueuePreparation::Load(authorization)) => {
                        let stream = driver
                            .resolve_queue_source(&authorization, api)
                            .await;
                        Ok((
                            QueuePreparation::Load(authorization),
                            Some(stream),
                        ))
                    }
                    Ok(facts) => Ok((facts, None)),
                    Err(e) => Err(e),
                };
                (
                    driver,
                    IoOutcome::Queue(Box::new(QueueIo::Prepared {
                        proof: source.proof,
                        captured: source.captured,
                        result,
                    })),
                )
            }));
        }
        if self.normal_eof_done
            && self.eof_source.as_ref().is_some_and(|s| !s.cleanup_blocked)
        {
            let mut source = self.eof_source.take().unwrap();
            // The original normal continuation may reset to idle rather than
            // load another item. Join a real empty allocation in that case;
            // waiting for a nonexistent successor would block all later polls.
            let allocation = if player.native_owner_identity().is_none() {
                match player.allocate_empty_companion_runtime() {
                    Ok(allocation) => Some(allocation),
                    Err(_) => {
                        source.cleanup_blocked = true;
                        self.eof_source = Some(source);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                }
            } else {
                None
            };
            let Some(owner) = player.native_owner_identity() else {
                self.idle_allocation = allocation;
                self.eof_source = Some(source);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            if owner == source.proof.native_owner() {
                self.eof_source = Some(source);
                return Err(driver);
            }
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result =
                    driver.rotate_native_executor(&source.proof, owner).await;
                (
                    driver,
                    IoOutcome::Queue(Box::new(QueueIo::NormalRotated {
                        proof: source.proof,
                        allocation,
                        result,
                    })),
                )
            }));
        }
        // A lost first EOF reply can reveal accepted EOF facts, but cannot
        // recreate AwaitRuntime. After the real SDK ACK, clean up only the
        // original joined source and publish a real idle owner. A fresh command
        // must obtain any future target authority.
        let cleanup = self.eof_source.as_ref().is_some_and(|source| {
            !source.cleanup_blocked
                && self.queue_await.is_none()
                && self.normal_eof_delegate.is_none()
                && !self.normal_eof_done
                && driver.snapshot().boundaries.as_ref().is_some_and(
                    |records| {
                        records.values().any(|record| {
                            record.submitted.request.eof == source.eof
                                && record.normal_request_bytes == source.bytes
                                && record.preparation.is_none()
                                && !record.normal_delegated
                                && record.normal_receipt.is_some()
                                && record.receipt.as_ref().is_some_and(|r| {
                                    r.eof_accepted && r.execution_id.is_none()
                                })
                                && driver
                                    .snapshot()
                                    .boundary_executor(record)
                                    .is_some_and(|executor| {
                                        executor.instance_id
                                            == source
                                                .proof
                                                .executor_instance_id()
                                    })
                        })
                    },
                )
        });
        if cleanup {
            let mut source = self.eof_source.take().unwrap();
            if player.native_owner_identity()
                == Some(source.proof.native_owner())
            {
                if !source.released
                    && !player.release_closed_companion_eof(
                        source.captured.native(),
                        source.proof.native_quiescence(),
                    )
                {
                    source.cleanup_blocked = true;
                    self.eof_source = Some(source);
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
                source.released = true;
            }
            let allocation = if player.native_owner_identity().is_none() {
                match player.allocate_empty_companion_runtime() {
                    Ok(allocation) => Some(allocation),
                    Err(_) => {
                        source.cleanup_blocked = true;
                        self.eof_source = Some(source);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                }
            } else {
                None
            };
            let Some(owner) = player.native_owner_identity() else {
                self.eof_source = Some(source);
                return Err(driver);
            };
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result =
                    driver.rotate_native_executor(&source.proof, owner).await;
                (
                    driver,
                    IoOutcome::Queue(Box::new(QueueIo::NormalRotated {
                        proof: source.proof,
                        allocation,
                        result,
                    })),
                )
            }));
        }
        if let Some(input) = self.eof_input.take() {
            if driver.active_operation().is_some()
                || driver.has_unresolved_recovery()
                || !player.admits_companion_eof(&input.native)
            {
                self.eof_input = Some(input);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result = driver.bind_executor(input.native.owner()).await;
                (
                    driver,
                    IoOutcome::Queue(Box::new(QueueIo::Bound {
                        input,
                        result,
                    })),
                )
            }));
        }
        if self.eof_source.is_some()
            && let Some(target) = self.recovery_read_target(&driver)
        {
            return Ok(self.recovery_read_task(driver, target));
        }
        Err(driver)
    }
    pub(super) fn finish_queue(
        &mut self,
        mut driver: Driver,
        outcome: QueueIo,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if self.status == RuntimeStatus::Revoked
            || self.receiver.check_current().is_err()
        {
            match outcome {
                QueueIo::Rotated {
                    source, allocation, ..
                } => {
                    self.idle_allocation = Some(allocation);
                    if let Err(proof) =
                        self.retain_closed_executor(source.proof)
                    {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
                }
                QueueIo::Closed { result, .. } => {
                    self.eof_join_running = false;
                    match result {
                        Ok(proof) => self.retired_executor = Some(proof),
                        Err(_) => self.retirement_hard_refusal = true,
                    }
                }
                QueueIo::Decided { proof, .. } => {
                    self.retired_executor = Some(proof)
                }
                QueueIo::NormalRotated {
                    proof, allocation, ..
                } => {
                    self.idle_allocation = allocation;
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
                }
                QueueIo::Prepared { proof, .. } => {
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.retirement_hard_refusal = true;
                        self.retired_executor = Some(proof);
                    }
                }
                QueueIo::Reported(returned) => {
                    self.queue_boundary_receipt =
                        returned.result.as_ref().ok().cloned();
                    // The engine witness remains original-run recovery data.
                    // A stale publication cannot adopt its Started context.
                    self.queue_unconfirmed = Some(returned);
                }
                QueueIo::Reconciled(Ok(receipt)) => {
                    self.queue_boundary_receipt = Some(receipt);
                    // In particular, leave any held Started witness untouched.
                }
                QueueIo::Failed(returned) => {
                    self.idle_allocation = Some(returned.allocation);
                    self.queue_boundary_receipt = returned.result.ok();
                }
                _ => {}
            }
            if self.status != RuntimeStatus::Revoked {
                self.status = RuntimeStatus::Unavailable;
            }
            self.driver = Some(driver);
            return Task::none();
        }
        match outcome {
            QueueIo::AcceptedAcknowledged { operation, result } => {
                self.accepted_eof_acknowledged = result.is_ok()
                    && self.queue_await.as_ref().is_some_and(|awaiting| {
                        awaiting.operation() == operation
                    })
                    && driver
                        .snapshot()
                        .boundaries
                        .as_ref()
                        .and_then(|r| r.get(&operation))
                        .is_some_and(|r| r.normal_receipt.is_some());
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            QueueIo::Rotated {
                mut source,
                awaiting,
                allocation,
                result,
            } => {
                source.rotated = result.is_ok();
                self.eof_source = Some(source);
                self.queue_await = Some(awaiting);
                self.queue_allocation = Some(allocation);
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            QueueIo::NormalAcknowledged { operation, result } => {
                self.normal_eof_done = result.is_ok();
                self.status = if result.is_ok() {
                    RuntimeStatus::Ready
                } else {
                    RuntimeStatus::NeedsRecovery
                };
                self.normal_eof_continuation = result.ok().flatten();
                if self
                    .queue_boundary_receipt
                    .as_ref()
                    .is_some_and(|r| r.operation_id != operation)
                {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            QueueIo::NormalRotated {
                proof,
                allocation,
                result,
            } => {
                self.idle_allocation = allocation;
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                }
                self.normal_eof_done = false;
                self.status = if result.is_ok() && !self.retirement_hard_refusal
                {
                    RuntimeStatus::Ready
                } else {
                    RuntimeStatus::NeedsRecovery
                };
            }
            QueueIo::Bound { input, result } => {
                let prepared: Result<_, DriverError> = (|| {
                    result?;
                    if !player.admits_companion_eof(&input.native) {
                        return Err(DriverError::Fenced);
                    }
                    let captured = self
                        .projector
                        .as_mut()
                        .ok_or(DriverError::Unavailable)?
                        .project_eof(input.native, input.context)?;
                    let closing = driver
                        .begin_native_boundary(captured.native().owner())?;
                    let pending = player
                        .retire_companion_executor()
                        .map_err(|_| DriverError::Fenced)?;
                    Ok(EofClosing {
                        input: ProjectedInput {
                            captured,
                            eof: input.eof,
                            bytes: input.normal_request_bytes,
                        },
                        closing,
                        pending,
                    })
                })();
                match prepared {
                    Ok(boundary) => self.eof_closing = Some(boundary),
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            QueueIo::Closed { input, result } => {
                self.eof_join_running = false;
                match result {
                    Ok(proof) => {
                        let run = self.identity().run_id;
                        return task(run, async move {
                            let returned = driver
                                .submit_queue_eof(
                                    input.captured,
                                    input.eof.clone(),
                                    input.bytes.clone(),
                                    &proof,
                                )
                                .await;
                            (
                                driver,
                                IoOutcome::Queue(Box::new(QueueIo::Decided {
                                    proof,
                                    eof: input.eof,
                                    bytes: input.bytes,
                                    returned,
                                })),
                            )
                        });
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            QueueIo::Decided {
                proof,
                eof,
                bytes,
                returned,
            } => {
                self.eof_source = Some(EofSource {
                    captured: returned.captured,
                    proof,
                    released: false,
                    rotated: false,
                    cleanup_blocked: false,
                    eof: eof.clone(),
                    bytes: bytes.clone(),
                });
                match returned.result {
                    Ok(QueueEofDecision::Advance(delegate)) => {
                        self.queue_boundary_receipt = driver
                            .snapshot()
                            .boundaries
                            .as_ref()
                            .and_then(|r| r.get(&delegate.operation_id()))
                            .and_then(|r| r.receipt.clone());
                        self.normal_eof_delegate = Some(delegate);
                        self.status = RuntimeStatus::Ready;
                    }
                    Ok(QueueEofDecision::Await(awaiting)) => {
                        self.queue_boundary_receipt = driver
                            .snapshot()
                            .boundaries
                            .as_ref()
                            .and_then(|r| r.get(&awaiting.operation()))
                            .and_then(|r| r.receipt.clone());
                        self.accepted_eof_acknowledged = false;
                        self.accepted_eof = Some(AcceptedEof {
                            operation: awaiting.operation(),
                            scope: driver.snapshot().scope.clone(),
                            eof,
                            normal_request_bytes: bytes,
                        });
                        self.normal_packets_offered
                            .insert((1, awaiting.operation()));
                        self.queue_await = Some(awaiting);
                    }
                    Ok(QueueEofDecision::Facts(receipt)) => {
                        self.queue_boundary_receipt = Some(receipt);
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            QueueIo::Prepared {
                proof,
                captured,
                result,
            } => {
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                    self.status = RuntimeStatus::NeedsRecovery;
                    self.driver = Some(driver);
                    return Task::none();
                }
                drop(captured);
                match result {
                    Ok((
                        QueuePreparation::Load(authorization),
                        Some(Ok(source)),
                    )) => {
                        let operation = authorization.operation();
                        match driver.dispatch_queue_start(
                            authorization,
                            source,
                            player,
                        ) {
                            Ok(pending) => {
                                self.pending_queue_start = Some(pending)
                            }
                            Err(_) => {
                                self.status = RuntimeStatus::NeedsRecovery;
                                let run = self.identity().run_id;
                                return task(run, async move {
                                    let result = match driver
                                        .mark_queue_unknown(operation)
                                        .await
                                    {
                                        Ok(()) => {
                                            driver
                                                .reconcile_queue_boundary(
                                                    operation,
                                                )
                                                .await
                                        }
                                        Err(e) => Err(e),
                                    };
                                    (
                                        driver,
                                        IoOutcome::Queue(Box::new(
                                            QueueIo::Reconciled(result),
                                        )),
                                    )
                                });
                            }
                        }
                    }
                    Ok((
                        QueuePreparation::Load(authorization),
                        Some(Err(_)),
                    )) => {
                        let run = self.identity().run_id;
                        return task(run, async move {
                            let result = driver
                                .fail_queue_without_native(authorization)
                                .await;
                            (
                                driver,
                                IoOutcome::Queue(Box::new(QueueIo::Failed(
                                    result,
                                ))),
                            )
                        });
                    }
                    Ok((
                        QueuePreparation::Facts {
                            allocation,
                            receipt,
                        },
                        None,
                    )) => {
                        self.idle_allocation = Some(allocation);
                        self.status = if boundary_terminal(receipt.state) {
                            RuntimeStatus::Ready
                        } else {
                            RuntimeStatus::NeedsRecovery
                        };
                        self.queue_boundary_receipt = Some(receipt);
                    }
                    _ => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            QueueIo::Reported(returned) => {
                if returned.result.is_ok() {
                    self.status = if self.commit_native_started(
                        returned.witness,
                        returned.initial,
                        player,
                    ) {
                        RuntimeStatus::Ready
                    } else {
                        RuntimeStatus::NeedsRecovery
                    };
                    self.queue_boundary_receipt = returned.result.ok();
                } else {
                    self.queue_unconfirmed = Some(returned);
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            QueueIo::Failed(returned) => {
                self.idle_allocation = Some(returned.allocation);
                self.status = if returned.result.is_ok() {
                    RuntimeStatus::Ready
                } else {
                    RuntimeStatus::NeedsRecovery
                };
                self.queue_boundary_receipt = returned.result.ok();
            }
            QueueIo::Reconciled(result) => {
                match result {
                    Ok(receipt) => {
                        if receipt.eof_accepted
                        && self.accepted_eof.is_none()
                        && !self.normal_packets_offered.contains(&(1, receipt.operation_id))
                        && self.normal_packets_offered.len() < 256
                        && let Some(record) = driver
                            .snapshot()
                            .boundaries
                            .as_ref()
                            .and_then(|r| r.get(&receipt.operation_id))
                            .filter(|r| r.normal_receipt.is_none() && !r.normal_delegated && !matches!(receipt.choice, QueueBoundaryChoice::AdvanceNormally))
                    {
                        self.accepted_eof = Some(AcceptedEof {
                            operation: receipt.operation_id,
                            scope: driver.snapshot().scope.clone(),
                            eof: record.submitted.request.eof.clone(),
                            normal_request_bytes: record
                                .normal_request_bytes
                                .clone(),
                        });
                        self.normal_packets_offered.insert((1, receipt.operation_id));
                    }
                        if self.queue_unconfirmed.as_ref().is_some_and(|held|receipt.state==QueueBoundaryState::Started && receipt.execution_id==Some(held.witness.correlation())
                            && matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==held.witness.context())) {
                            let held=self.queue_unconfirmed.take().unwrap();
                            if !self.commit_native_started(held.witness,held.initial,player) {self.status=RuntimeStatus::NeedsRecovery;self.driver=Some(driver);return Task::none();}
                        }
                        self.status = if boundary_terminal(receipt.state)
                            && self.queue_unconfirmed.is_none()
                        {
                            RuntimeStatus::Ready
                        } else {
                            RuntimeStatus::NeedsRecovery
                        };
                        self.queue_boundary_receipt = Some(receipt);
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
        }
        self.driver = Some(driver);
        Task::none()
    }
}
