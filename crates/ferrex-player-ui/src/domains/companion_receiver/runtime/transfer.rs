//! Transfer shares this Runtime, the sole borrowed Driver and the same player.
use super::*;
#[derive(Debug)]
pub struct AcceptedTransferSource {
    pub operation: Uuid,
    pub scope: super::super::journal::Scope,
    pub observation: IdentifiedObservation,
    pub normal_request_bytes: Vec<u8>,
}
#[derive(Debug)]
pub struct TransferSourceIdle {
    pub operation: Uuid,
    pub scope: super::super::journal::Scope,
    pub idle_owner:
        ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
}
#[derive(Debug)]
pub(super) enum TransferWork {
    SourcePending(PendingTransferSource),
    SourcePaused(PausedTransferSource),
    SourceClosing {
        source: PausedTransferSource,
        input: SourceObservationInput,
        closing: ClosingNativeExecutor,
        pending: PendingExecutorRetirement,
    },
    SourceWatching {
        operation: Uuid,
        proof: RetiredExecutor,
        binding: ferrex_player_playback::companion_receiver::NativeBinding,
        released: bool,
    },
    DestinationWaiting(ReceivedTransfer),
    DestinationClosing {
        received: ReceivedTransfer,
        closing: ClosingNativeExecutor,
        pending: PendingExecutorRetirement,
    },
    DestinationClosed {
        received: ReceivedTransfer,
        proof: RetiredExecutor,
        released: bool,
    },
    DestinationAllocated {
        received: ReceivedTransfer,
        proof: RetiredExecutor,
        allocation: AllocatedNativeRuntime,
    },
    DestinationPending(PendingTransferDestination),
}
#[derive(Debug)]
pub(super) enum TransferIo {
    Acknowledged(Result<ReceivedTransfer, DriverError>),
    SourceAuthorized(Result<TransferSourceDecision, DriverError>),
    DestinationBound {
        received: ReceivedTransfer,
        result: Result<(), DriverError>,
    },
    SourceClosed {
        source: PausedTransferSource,
        input: SourceObservationInput,
        result: Result<RetiredExecutor, DriverError>,
    },
    SourceReported {
        operation: Uuid,
        proof: RetiredExecutor,
        binding: ferrex_player_playback::companion_receiver::NativeBinding,
        result: Result<TransferReceipt, DriverError>,
    },
    SourceReopened {
        operation: Uuid,
        proof: RetiredExecutor,
        binding: ferrex_player_playback::companion_receiver::NativeBinding,
        result: Result<(), DriverError>,
    },
    SourceRotated {
        operation: Uuid,
        proof: RetiredExecutor,
        allocation: Option<AllocatedNativeRuntime>,
        result: Result<(), DriverError>,
    },
    SourceAcknowledged(Result<(), DriverError>),
    DestinationClosed {
        received: ReceivedTransfer,
        result: Result<RetiredExecutor, DriverError>,
    },
    DestinationRotated {
        received: ReceivedTransfer,
        proof: RetiredExecutor,
        allocation: AllocatedNativeRuntime,
        result: Result<(), DriverError>,
    },
    DestinationPrepared {
        proof: RetiredExecutor,
        result: Result<
            (
                TransferDestinationPreparation,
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
    Reported(TransferReportReturn),
    Failed(TransferFailureReturn),
    Facts(Result<TransferReceipt, DriverError>),
}
impl Runtime {
    /// All inputs which resume or mutate the transferring source share this gate.
    /// While IO owns the driver, the pending flag keeps later inputs behind it.
    pub fn input_requires_transfer_resolution(&mut self) -> bool {
        let active = self.transfer_admission
            || self.transfer_work.is_some()
            || self.transfer_join_running
            || self
                .driver
                .as_ref()
                .is_some_and(|d| d.active_transfer().is_some())
            || (!self.transfer_queue.is_empty())
            || (self.driver.is_none() && self.transfer_input_waiting);
        if active {
            self.transfer_input_waiting = true;
            self.next_transfer_read = Instant::now();
        } else {
            self.transfer_input_waiting = false;
        }
        active
    }
    pub fn take_transfer_source_idle(&mut self) -> Option<TransferSourceIdle> {
        self.transfer_source_idle.take()
    }
    pub fn transfer_source_observation_needed(
        &self,
    ) -> Option<&PausedTransferSource> {
        match self.transfer_work.as_ref()? {
            TransferWork::SourcePaused(source) => Some(source),
            _ => None,
        }
    }
    pub fn offer_transfer_checkpoint(
        &mut self,
        input: SourceObservationInput,
        player: &mut PlayerDomainState,
    ) -> Result<(), SourceObservationInput> {
        let valid = self.transfer_checkpoint.is_none()
            && self.status != RuntimeStatus::Revoked
            && self.transfer_source_observation_needed().is_some_and(
                |source| {
                    source.operation() == input.operation
                        && player.native_owner_identity()
                            == Some(source.native_owner())
                        && player.companion_readback().is_ok_and(|current| {
                            source
                                .native_binding()
                                .admits_current(&current.binding)
                        })
                        && self.driver.as_ref().is_some_and(|driver| {
                            driver.admits_transfer_checkpoint(
                                source,
                                &input.observation,
                            )
                        })
                },
            );
        if !valid {
            return Err(input);
        }
        self.transfer_checkpoint = Some(input);
        Ok(())
    }
    pub fn take_accepted_transfer_source(
        &mut self,
    ) -> Option<AcceptedTransferSource> {
        self.accepted_transfer_source.take()
    }
    pub fn transfer_receipt(&self) -> Option<&TransferReceipt> {
        self.transfer_receipt.as_ref()
    }
    pub fn acknowledge_transfer_checkpoint(
        &mut self,
        operation: Uuid,
        receipt: super::super::journal::NormalObservationReceipt,
    ) -> Result<Task<Message>, super::super::journal::NormalObservationReceipt>
    {
        let Some(mut driver) = self.driver.take() else {
            return Err(receipt);
        };
        let run = self.identity().run_id;
        Ok(task(run, async move {
            let result = driver
                .acknowledge_transfer_checkpoint(operation, receipt)
                .await;
            (
                driver,
                IoOutcome::Transfer(Box::new(TransferIo::SourceAcknowledged(
                    result,
                ))),
            )
        }))
    }
    pub(super) fn finish_transfer_poll(
        &mut self,
        driver: Driver,
        commands: Result<Vec<ReceivedOperation>, DriverError>,
        transfers: Result<Vec<ReceivedTransfer>, DriverError>,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if self.status != RuntimeStatus::Revoked
            && self.receiver.check_current().is_ok()
        {
            match commands {
                Ok(commands) if self.queue.len() + commands.len() <= 64 => {
                    self.queue.extend(commands)
                }
                _ => self.status = RuntimeStatus::NeedsRecovery,
            }
            match transfers {
                Ok(transfers)
                    if self.transfer_queue.len() + transfers.len() <= 64 =>
                {
                    self.transfer_queue.extend(transfers)
                }
                _ => self.status = RuntimeStatus::NeedsRecovery,
            }
        }
        self.driver = Some(driver);
        if self.status == RuntimeStatus::Revoked {
            self.tick_retirement(player)
        } else {
            Task::none()
        }
    }
    fn publish_transfer_checkpoint(
        &mut self,
        driver: &Driver,
        operation: Uuid,
    ) {
        if self.accepted_transfer_source.is_some()
            || self.normal_packets_offered.contains(&(2, operation))
            || self.normal_packets_offered.len() >= 256
        {
            return;
        }
        if let Some(record) = driver.transfer_record(operation).filter(|r| {
            r.normal_receipt.is_none()
                && (r.receipt.ownership_committed
                    || (r.receipt.state == TransferState::Cancelled
                        && r.receipt.source_ownership_verified_at_close))
        }) && let (Some(request), Some(bytes)) =
            (&record.source_quiesced, &record.normal_request_bytes)
        {
            self.accepted_transfer_source = Some(AcceptedTransferSource {
                operation,
                scope: driver.snapshot().scope.clone(),
                observation: request.request.heartbeat.clone(),
                normal_request_bytes: bytes.clone(),
            });
            self.normal_packets_offered.insert((2, operation));
        }
    }
    pub(super) fn tick_transfer(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Result<Task<Message>, Driver> {
        let run = self.identity().run_id;
        if Instant::now() >= self.next_presence {
            self.next_presence = Instant::now() + Duration::from_secs(10);
            return Ok(task(run, async move {
                let result = driver.read_presence().await;
                (driver, IoOutcome::Presence(result))
            }));
        }
        if let Some(work) = self.transfer_work.take() {
            if self.status == RuntimeStatus::NeedsRecovery
                && matches!(
                    &work,
                    TransferWork::DestinationClosed { .. }
                        | TransferWork::DestinationAllocated { .. }
                )
            {
                self.transfer_work = Some(work);
                return Err(driver);
            }
            match work {
                TransferWork::SourcePending(pending) => {
                    let Some(projector) = self.projector.as_mut() else {
                        pending.abandon(player);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    };
                    let Some(context) = context else {
                        pending.abandon(player);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    };
                    match driver.observe_transfer_source(
                        pending, player, projector, context,
                    ) {
                        TransferSourceReadback::Pending(pending) => {
                            self.transfer_work =
                                Some(TransferWork::SourcePending(pending))
                        }
                        TransferSourceReadback::Paused(source) => {
                            self.transfer_work =
                                Some(TransferWork::SourcePaused(source))
                        }
                        TransferSourceReadback::Unknown { operation } => {
                            return Ok(task(run, async move {
                                let result = match driver
                                    .mark_transfer_unknown(operation)
                                    .await
                                {
                                    Ok(()) => {
                                        driver
                                            .reconcile_transfer(operation)
                                            .await
                                    }
                                    Err(e) => Err(e),
                                };
                                (
                                    driver,
                                    IoOutcome::Transfer(Box::new(
                                        TransferIo::Facts(result),
                                    )),
                                )
                            }));
                        }
                    }
                }
                TransferWork::SourcePaused(source) => {
                    let Some(input) = self.transfer_checkpoint.take() else {
                        self.transfer_work =
                            Some(TransferWork::SourcePaused(source));
                        return Err(driver);
                    };
                    let pending = driver
                        .begin_native_boundary(source.native_owner())
                        .and_then(|closing| {
                            player
                                .retire_companion_executor()
                                .map(|pending| (closing, pending))
                                .map_err(|_| DriverError::Fenced)
                        });
                    match pending {
                        Ok((closing, pending)) => {
                            self.transfer_work =
                                Some(TransferWork::SourceClosing {
                                    source,
                                    input,
                                    closing,
                                    pending,
                                })
                        }
                        Err(_) => {
                            self.status = RuntimeStatus::NeedsRecovery;
                            self.transfer_work =
                                Some(TransferWork::SourcePaused(source));
                            self.transfer_checkpoint = Some(input);
                        }
                    }
                }
                TransferWork::SourceClosing {
                    source,
                    input,
                    closing,
                    pending,
                } => match player.read_executor_retirement(pending) {
                    ExecutorRetirementReadback::Pending(pending) => {
                        self.transfer_work = Some(TransferWork::SourceClosing {
                            source,
                            input,
                            closing,
                            pending,
                        })
                    }
                    ExecutorRetirementReadback::Quiescent(native) => {
                        self.transfer_join_running = true;
                        return Ok(task(run, async move {
                            let result = driver
                                .close_native_boundary(closing, native)
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::SourceClosed {
                                        source,
                                        input,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    _ => {
                        self.retirement_hard_refusal = true;
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
                },
                TransferWork::SourceWatching {
                    operation,
                    proof,
                    binding,
                    mut released,
                } => {
                    if let Some(owner) = player
                        .native_owner_identity()
                        .filter(|owner| *owner != proof.native_owner())
                    {
                        return Ok(task(run, async move {
                            let result = driver
                                .rotate_native_executor(&proof, owner)
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::SourceRotated {
                                        operation,
                                        proof,
                                        allocation: None,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    let cancelled =
                        driver.transfer_record(operation).is_some_and(|r| {
                            r.receipt.state == TransferState::Cancelled
                                && r.receipt.source_ownership_verified_at_close
                                && !r.receipt.ownership_committed
                                && r.normal_receipt.is_some()
                        });
                    if cancelled && !released {
                        self.transfer_join_running = true;
                        return Ok(task(run, async move {
                            let result = driver
                                .reopen_cancelled_transfer(operation, &proof)
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::SourceReopened {
                                        operation,
                                        proof,
                                        binding,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    let completed =
                        driver.transfer_record(operation).is_some_and(|r| {
                            matches!(
                                r.receipt.state,
                                TransferState::DestinationStarted
                                    | TransferState::Superseded
                                    | TransferState::Cancelled
                                    | TransferState::Expired
                            ) && r.receipt.ownership_committed
                                && r.normal_receipt.is_some()
                        });
                    if completed
                        && !(self.status == RuntimeStatus::NeedsRecovery
                            && released)
                    {
                        if !released {
                            if !player.release_closed_companion_source(
                                &binding,
                                proof.native_quiescence(),
                            ) {
                                self.transfer_work =
                                    Some(TransferWork::SourceWatching {
                                        operation,
                                        proof,
                                        binding,
                                        released,
                                    });
                                self.status = RuntimeStatus::NeedsRecovery;
                                return Err(driver);
                            }
                            released = true;
                        }
                        match player.allocate_empty_companion_runtime() {
                            Ok(allocation) => {
                                return Ok(task(run, async move {
                                    let result = driver
                                        .rotate_native_executor(
                                            &proof,
                                            allocation.owner(),
                                        )
                                        .await;
                                    (
                                        driver,
                                        IoOutcome::Transfer(Box::new(
                                            TransferIo::SourceRotated {
                                                operation,
                                                proof,
                                                allocation: Some(allocation),
                                                result,
                                            },
                                        )),
                                    )
                                }));
                            }
                            Err(_) => {
                                self.transfer_work =
                                    Some(TransferWork::SourceWatching {
                                        operation,
                                        proof,
                                        binding,
                                        released,
                                    });
                                self.status = RuntimeStatus::NeedsRecovery;
                                return Err(driver);
                            }
                        }
                    }
                    self.transfer_work = Some(TransferWork::SourceWatching {
                        operation,
                        proof,
                        binding,
                        released,
                    });
                    if Instant::now() >= self.next_transfer_read {
                        self.next_transfer_read =
                            Instant::now() + Duration::from_secs(1);
                        let cancel = self.transfer_input_waiting;
                        return Ok(task(run, async move {
                            let result = if cancel {
                                driver
                                    .cancel_transfer_for_input(operation)
                                    .await
                            } else {
                                driver.reconcile_transfer(operation).await
                            };
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::Facts(result),
                                )),
                            )
                        }));
                    }
                }
                TransferWork::DestinationWaiting(received) => {
                    let ready = driver
                        .transfer_record(received.operation())
                        .is_some_and(|r| {
                            r.receipt.state
                                == TransferState::SourcePausedObserved
                        });
                    if !ready {
                        let operation = received.operation();
                        self.transfer_work =
                            Some(TransferWork::DestinationWaiting(received));
                        if Instant::now() >= self.next_transfer_read {
                            self.next_transfer_read =
                                Instant::now() + Duration::from_secs(1);
                            return Ok(task(run, async move {
                                let result =
                                    driver.reconcile_transfer(operation).await;
                                (
                                    driver,
                                    IoOutcome::Transfer(Box::new(
                                        TransferIo::Facts(result),
                                    )),
                                )
                            }));
                        }
                        return Err(driver);
                    }
                    let Some(allocation) = self.idle_allocation.as_ref() else {
                        self.transfer_work =
                            Some(TransferWork::DestinationWaiting(received));
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    };
                    if player.read_empty_companion_runtime(allocation).is_err()
                    {
                        self.transfer_work =
                            Some(TransferWork::DestinationWaiting(received));
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                    let owner = allocation.owner();
                    return Ok(task(run, async move {
                        let result = driver
                            .bind_transfer_endpoint(&received, owner)
                            .await;
                        (
                            driver,
                            IoOutcome::Transfer(Box::new(
                                TransferIo::DestinationBound {
                                    received,
                                    result,
                                },
                            )),
                        )
                    }));
                }
                TransferWork::DestinationClosing {
                    received,
                    closing,
                    pending,
                } => match player.read_executor_retirement(pending) {
                    ExecutorRetirementReadback::Pending(pending) => {
                        self.transfer_work =
                            Some(TransferWork::DestinationClosing {
                                received,
                                closing,
                                pending,
                            })
                    }
                    ExecutorRetirementReadback::Quiescent(native) => {
                        self.transfer_join_running = true;
                        return Ok(task(run, async move {
                            let result = driver
                                .close_native_boundary(closing, native)
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::DestinationClosed {
                                        received,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    _ => {
                        self.retirement_hard_refusal = true;
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
                },
                TransferWork::DestinationClosed {
                    received,
                    proof,
                    mut released,
                } => {
                    if !released
                        && !player.release_closed_empty_companion_runtime(
                            proof.native_quiescence(),
                        )
                    {
                        self.transfer_work =
                            Some(TransferWork::DestinationClosed {
                                received,
                                proof,
                                released,
                            });
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                    released = true;
                    self.idle_allocation = None;
                    let allocation =
                        match player.allocate_empty_companion_runtime() {
                            Ok(a) => a,
                            Err(_) => {
                                self.transfer_work =
                                    Some(TransferWork::DestinationClosed {
                                        received,
                                        proof,
                                        released,
                                    });
                                self.status = RuntimeStatus::NeedsRecovery;
                                return Err(driver);
                            }
                        };
                    return Ok(task(run, async move {
                        let result = driver
                            .rotate_native_executor(&proof, allocation.owner())
                            .await;
                        (
                            driver,
                            IoOutcome::Transfer(Box::new(
                                TransferIo::DestinationRotated {
                                    received,
                                    proof,
                                    allocation,
                                    result,
                                },
                            )),
                        )
                    }));
                }
                TransferWork::DestinationAllocated {
                    received,
                    proof,
                    allocation,
                } => {
                    let kind = driver
                        .transfer_record(received.operation())
                        .and_then(|r| {
                            r.delivery.request.source.expected.context.as_ref()
                        })
                        .map(PlaybackContext::kind);
                    let projected =
                        kind.ok_or(DriverError::Invalid).and_then(|kind| {
                            player
                                .read_empty_companion_runtime(&allocation)
                                .map_err(|_| DriverError::Fenced)
                                .and_then(|native| {
                                    self.projector
                                        .as_mut()
                                        .ok_or(DriverError::Unavailable)?
                                        .project_empty(native, &[kind])
                                })
                        });
                    let (projected, api) =
                        match (projected, self.source_api.clone()) {
                            (Ok(p), Some(api)) => (p, api),
                            _ => {
                                self.transfer_work =
                                    Some(TransferWork::DestinationAllocated {
                                        received,
                                        proof,
                                        allocation,
                                    });
                                self.status = RuntimeStatus::NeedsRecovery;
                                return Err(driver);
                            }
                        };
                    return Ok(task(run, async move {
                        let result = driver
                            .prepare_transfer_destination(
                                received, allocation, projected,
                            )
                            .await;
                        let result = match result {
                            Ok(TransferDestinationPreparation::Load(a)) => {
                                let source = driver
                                    .resolve_transfer_source(&a, api)
                                    .await;
                                Ok((
                                    TransferDestinationPreparation::Load(a),
                                    Some(source),
                                ))
                            }
                            Ok(f) => Ok((f, None)),
                            Err(e) => Err(e),
                        };
                        (
                            driver,
                            IoOutcome::Transfer(Box::new(
                                TransferIo::DestinationPrepared {
                                    proof,
                                    result,
                                },
                            )),
                        )
                    }));
                }
                TransferWork::DestinationPending(pending) => {
                    let Some(projector) = self.projector.as_mut() else {
                        pending.abandon(player);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    };
                    match driver.observe_transfer_destination(
                        pending, player, projector,
                    ) {
                        TransferDestinationReadback::Pending(p) => {
                            self.transfer_work =
                                Some(TransferWork::DestinationPending(p))
                        }
                        TransferDestinationReadback::Started(report) => {
                            return Ok(task(run, async move {
                                let result = driver
                                    .report_transfer_destination(report)
                                    .await;
                                (
                                    driver,
                                    IoOutcome::Transfer(Box::new(
                                        TransferIo::Reported(result),
                                    )),
                                )
                            }));
                        }
                        TransferDestinationReadback::Unknown { operation } => {
                            return Ok(task(run, async move {
                                let result = match driver
                                    .mark_transfer_unknown(operation)
                                    .await
                                {
                                    Ok(()) => {
                                        driver
                                            .reconcile_transfer(operation)
                                            .await
                                    }
                                    Err(e) => Err(e),
                                };
                                (
                                    driver,
                                    IoOutcome::Transfer(Box::new(
                                        TransferIo::Facts(result),
                                    )),
                                )
                            }));
                        }
                    }
                }
            }
            return Err(driver);
        }
        if let Some(received) = self.transfer_queue.pop_front() {
            self.transfer_admission = true;
            return Ok(task(run, async move {
                let result = driver.acknowledge_transfer(received).await;
                (
                    driver,
                    IoOutcome::Transfer(Box::new(TransferIo::Acknowledged(
                        result,
                    ))),
                )
            }));
        }
        Err(driver)
    }
    pub(super) fn finish_transfer(
        &mut self,
        mut driver: Driver,
        outcome: TransferIo,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Task<Message> {
        let run = self.identity().run_id;
        if self.status == RuntimeStatus::Revoked
            || self.receiver.check_current().is_err()
        {
            match outcome {
                TransferIo::SourceClosed { result, .. }
                | TransferIo::DestinationClosed { result, .. } => {
                    self.transfer_join_running = false;
                    match result {
                        Ok(proof) => self.retired_executor = Some(proof),
                        Err(_) => self.retirement_hard_refusal = true,
                    }
                }
                TransferIo::SourceReported { proof, .. } => {
                    self.transfer_join_running = false;
                    self.retired_executor = Some(proof);
                }
                TransferIo::SourceReopened { proof, .. }
                | TransferIo::SourceRotated { proof, .. }
                | TransferIo::DestinationPrepared { proof, .. }
                | TransferIo::DestinationRotated { proof, .. } => {
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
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
            TransferIo::Acknowledged(Ok(received)) => {
                let source = driver
                    .transfer_record(received.operation())
                    .is_some_and(|r| r.role == TransferEndpointRole::Source);
                if source {
                    let projected = player
                        .companion_readback()
                        .map_err(|_| DriverError::Unavailable)
                        .and_then(|native| {
                            self.projector
                                .as_mut()
                                .ok_or(DriverError::Unavailable)?
                                .project(
                                    native,
                                    context.ok_or(DriverError::Unavailable)?,
                                )
                        });
                    if let (Ok(projected), Some(owner)) =
                        (projected, player.native_owner_identity())
                    {
                        return task(run, async move {
                            let result = driver
                                .authorize_transfer_source(
                                    received, projected, owner,
                                )
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::SourceAuthorized(result),
                                )),
                            )
                        });
                    }
                    self.status = RuntimeStatus::NeedsRecovery;
                } else {
                    self.transfer_work =
                        Some(TransferWork::DestinationWaiting(received));
                }
            }
            TransferIo::SourceAuthorized(Ok(
                TransferSourceDecision::Pause(authorization),
            )) => {
                let current = player
                    .companion_readback()
                    .map_err(|_| DriverError::Unavailable)
                    .and_then(|native| {
                        self.projector
                            .as_mut()
                            .ok_or(DriverError::Unavailable)?
                            .project(
                                native,
                                context.ok_or(DriverError::Unavailable)?,
                            )
                    });
                match current.and_then(|current| {
                    driver.dispatch_transfer_source(
                        authorization,
                        player,
                        &current,
                    )
                }) {
                    Ok(p) => {
                        self.transfer_work =
                            Some(TransferWork::SourcePending(p))
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::SourceAuthorized(Ok(
                TransferSourceDecision::Facts(receipt),
            )) => {
                self.transfer_receipt = Some(receipt);
                self.status = RuntimeStatus::NeedsRecovery;
            }
            TransferIo::DestinationBound {
                received,
                result: Ok(()),
            } => {
                let pending = player
                    .native_owner_identity()
                    .ok_or(DriverError::Unavailable)
                    .and_then(|owner| driver.begin_native_boundary(owner))
                    .and_then(|closing| {
                        player
                            .retire_companion_executor()
                            .map(|pending| (closing, pending))
                            .map_err(|_| DriverError::Fenced)
                    });
                match pending {
                    Ok((closing, pending)) => {
                        self.transfer_work =
                            Some(TransferWork::DestinationClosing {
                                received,
                                closing,
                                pending,
                            })
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::SourceClosed {
                source,
                input,
                result: Ok(proof),
            } => {
                let operation = source.operation();
                let binding = source.native_binding().clone();
                return task(run, async move {
                    let result = driver
                        .quiesce_transfer_source(
                            source,
                            &proof,
                            input.observation,
                            input.normal_request_bytes,
                        )
                        .await;
                    (
                        driver,
                        IoOutcome::Transfer(Box::new(
                            TransferIo::SourceReported {
                                operation,
                                proof,
                                binding,
                                result,
                            },
                        )),
                    )
                });
            }
            TransferIo::SourceReported {
                operation,
                proof,
                binding,
                result,
            } => {
                self.transfer_join_running = false;
                self.transfer_work = Some(TransferWork::SourceWatching {
                    operation,
                    proof,
                    binding,
                    released: false,
                });
                self.publish_transfer_checkpoint(&driver, operation);
                match result {
                    Ok(receipt) => self.transfer_receipt = Some(receipt),
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::SourceReopened {
                operation,
                proof,
                binding,
                result,
            } => {
                self.transfer_join_running = false;
                if result.is_ok()
                    && player.native_owner_identity()
                        == Some(proof.native_owner())
                {
                    self.status = if player.reopen_companion_executor(
                        proof.into_native_quiescence(),
                    ) {
                        RuntimeStatus::Ready
                    } else {
                        RuntimeStatus::NeedsRecovery
                    };
                    self.transfer_input_waiting = false;
                } else {
                    self.transfer_work = Some(TransferWork::SourceWatching {
                        operation,
                        proof,
                        binding,
                        released: false,
                    });
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::SourceRotated {
                operation,
                proof,
                allocation,
                result,
            } => {
                if let Some(allocation) = allocation {
                    if result.is_ok() {
                        self.transfer_source_idle = Some(TransferSourceIdle {
                            operation,
                            scope: driver.snapshot().scope.clone(),
                            idle_owner: allocation.owner(),
                        });
                    }
                    self.idle_allocation = Some(allocation);
                }
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                }
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::SourceAcknowledged(result) => {
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::SourceClosed { result: Err(_), .. }
            | TransferIo::DestinationClosed { result: Err(_), .. } => {
                self.transfer_join_running = false;
                self.retirement_hard_refusal = true;
                self.status = RuntimeStatus::NeedsRecovery;
            }
            TransferIo::DestinationClosed {
                received,
                result: Ok(proof),
            } => {
                self.transfer_join_running = false;
                self.transfer_work = Some(TransferWork::DestinationClosed {
                    received,
                    proof,
                    released: false,
                });
            }
            TransferIo::DestinationRotated {
                received,
                proof,
                allocation,
                result,
            } => {
                self.transfer_work = Some(TransferWork::DestinationAllocated {
                    received,
                    proof,
                    allocation,
                });
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::DestinationPrepared { proof, result } => {
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                    self.status = RuntimeStatus::NeedsRecovery;
                }
                match result {
                    Ok((
                        TransferDestinationPreparation::Load(authorization),
                        Some(Ok(source)),
                    )) => match driver.dispatch_transfer_destination(
                        authorization,
                        source,
                        player,
                    ) {
                        Ok(p) => {
                            self.transfer_work =
                                Some(TransferWork::DestinationPending(p))
                        }
                        Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                    },
                    Ok((
                        TransferDestinationPreparation::Load(authorization),
                        Some(Err(_)),
                    )) => {
                        return task(run, async move {
                            let result = driver
                                .fail_transfer_destination_without_native(
                                    authorization,
                                )
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::Failed(result),
                                )),
                            )
                        });
                    }
                    Ok((
                        TransferDestinationPreparation::Facts {
                            allocation,
                            receipt,
                        },
                        None,
                    )) => {
                        self.idle_allocation = Some(allocation);
                        self.transfer_receipt = Some(receipt);
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
                    _ => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::Reported(returned) => {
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
                    self.transfer_receipt = returned.result.ok();
                } else {
                    self.transfer_unconfirmed = Some(returned);
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::Failed(returned) => {
                self.idle_allocation = Some(returned.allocation);
                self.transfer_receipt = returned.result.ok();
                self.status = RuntimeStatus::NeedsRecovery;
            }
            TransferIo::Facts(Ok(receipt)) => {
                if matches!(
                    self.transfer_work,
                    Some(TransferWork::DestinationWaiting(_))
                ) && matches!(
                    receipt.state,
                    TransferState::Cancelled
                        | TransferState::Superseded
                        | TransferState::Expired
                ) {
                    self.transfer_work = None;
                    self.status = RuntimeStatus::Ready;
                }
                self.publish_transfer_checkpoint(&driver, receipt.operation_id);
                if self.transfer_unconfirmed.as_ref().is_some_and(|held|receipt.state==TransferState::DestinationStarted && receipt.destination_execution_id==Some(held.witness.correlation()) && matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==held.witness.context())) {
                    let held=self.transfer_unconfirmed.take().unwrap();self.status=if self.commit_native_started(held.witness,held.initial,player) {RuntimeStatus::Ready} else {RuntimeStatus::NeedsRecovery};
                }
                self.transfer_receipt = Some(receipt);
            }
            _ => self.status = RuntimeStatus::NeedsRecovery,
        }
        self.transfer_admission =
            self.transfer_work.is_some() || driver.active_transfer().is_some();
        self.driver = Some(driver);
        Task::none()
    }
}
