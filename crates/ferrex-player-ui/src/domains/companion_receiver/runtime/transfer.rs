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
/// A replacement decoder is a private destination candidate until the original
/// preparation commits or its authority is conclusively retired.
#[derive(Debug)]
pub(super) struct DestinationPublication {
    operation: Uuid,
    candidate: Option<(
        Box<SnapshotProjector>,
        ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
    )>,
}
#[derive(Debug)]
pub(super) enum TransferWork {
    ReplacementPending(PendingTransferReplacement),
    ReplacementPaused(PausedTransferReplacement),
    ReplacementClosing {
        source: PausedTransferReplacement,
        input: SourceObservationInput,
        closing: ClosingNativeExecutor,
        pending: PendingExecutorRetirement,
    },
    ReplacementClosed {
        received: ReceivedTransfer,
        proof: RetiredExecutor,
        binding: ferrex_player_playback::companion_receiver::NativeBinding,
        replaced: ClosedTransferDestination,
        bytes: Vec<u8>,
        released: bool,
    },
    ReplacementReady {
        received: ReceivedTransfer,
        replaced: ClosedTransferDestination,
        bytes: Vec<u8>,
    },
    SourceReturnAllocated {
        operation: Uuid,
        proof: RetiredExecutor,
        allocation: AllocatedNativeRuntime,
    },
    SourceWaiting(ReceivedTransfer),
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
    ReplacementAuthorized(
        Result<TransferReplacementAuthorization, DriverError>,
    ),
    ReplacementClosed {
        source: PausedTransferReplacement,
        input: SourceObservationInput,
        result: Result<RetiredExecutor, DriverError>,
    },
    ReplacementRotated {
        received: ReceivedTransfer,
        proof: RetiredExecutor,
        allocation: AllocatedNativeRuntime,
        replaced: ClosedTransferDestination,
        bytes: Vec<u8>,
        result: Result<(), DriverError>,
    },
    SourceReturnRotated {
        operation: Uuid,
        proof: RetiredExecutor,
        allocation: AllocatedNativeRuntime,
        result: Result<(), DriverError>,
    },
    DestinationReadiness {
        received: ReceivedTransfer,
        result: Result<TransferReceipt, DriverError>,
    },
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
    /// A stop cannot wait behind a remote outcome. Retain its durable unknown
    /// effect and prevent any later authorization completion from loading media.
    /// The ordinary Stop path supplies the real worker shutdown/join witness.
    pub fn request_transfer_stop(&mut self, player: &mut PlayerDomainState) {
        if self.reliable_connection && self.stop_expected.is_none() {
            if let Some(owner) = player.native_owner_identity() {
                self.stop_expected =
                    self.projector.as_ref().map(|p| ReceiverFence {
                        incarnation: self.identity().incarnation,
                        control_epoch: p.control_epoch(),
                        local_generation: owner.generation().get(),
                    });
            }
        }
        let transferring = self.input_requires_transfer_resolution();
        if !transferring && self.stop_expected.is_none() {
            return;
        }
        self.transfer_stop_requested = transferring;
        if self.stop_expected.is_some() {
            // Factual Stop is the sole authority mutation. Fence pending native
            // work immediately without scheduling a competing local-event CAS.
            self.fence_native_input(player);
        } else {
            self.local_intent(player);
        }
        self.retire_stopped_transfer_work(player);
    }
    fn retire_stopped_transfer_work(&mut self, player: &mut PlayerDomainState) {
        if let Some(work) = self.transfer_work.take() {
            match work {
                TransferWork::SourcePending(p) => p.abandon(player),
                TransferWork::ReplacementPending(p) => p.abandon(player),
                TransferWork::DestinationPending(p) => p.abandon(player),
                TransferWork::SourceWatching { proof, .. }
                | TransferWork::DestinationClosed { proof, .. }
                | TransferWork::DestinationAllocated { proof, .. }
                | TransferWork::SourceReturnAllocated { proof, .. }
                | TransferWork::ReplacementClosed { proof, .. } => {
                    if player.native_owner_identity()
                        == Some(proof.native_owner())
                    {
                        self.local_closed = Some(proof);
                    } else if let Err(proof) =
                        self.retain_closed_executor(proof)
                    {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
                }
                _ => {}
            }
        }
        self.transfer_queue.clear();
        self.transfer_checkpoint = None;
        self.transfer_input_waiting = false;
    }
    /// Inspect ownership without starting another transfer read.
    pub(crate) fn transfer_in_progress(&self) -> bool {
        self.transfer_admission
            || self.transfer_work.is_some()
            || self.transfer_join_running
            || self
                .driver
                .as_ref()
                .is_some_and(|d| d.active_transfer().is_some())
            || (!self.transfer_queue.is_empty())
            || (self.driver.is_none() && self.transfer_input_waiting)
    }
    /// All inputs which resume or mutate the transferring source share this gate.
    /// While IO owns the driver, the pending flag keeps later inputs behind it.
    pub fn input_requires_transfer_resolution(&mut self) -> bool {
        let active = self.transfer_in_progress();
        if active {
            self.transfer_input_waiting = true;
            self.next_transfer_read = Instant::now();
        } else {
            self.transfer_input_waiting = false;
        }
        active
    }
    pub(super) fn hold_destination_publication(
        &mut self,
        operation: Uuid,
    ) -> bool {
        if let Some(held) = &self.transfer_destination_publication {
            return held.operation == operation;
        }
        self.transfer_destination_publication = Some(DestinationPublication {
            operation,
            candidate: None,
        });
        true
    }
    pub(super) fn project_destination_candidate(
        &mut self,
        operation: Uuid,
        native:ferrex_player_playback::companion_receiver::EmptyRuntimeReadback,
        kind: ContextKind,
    ) -> Result<ProjectedEmptyRuntime, DriverError> {
        if !self.hold_destination_publication(operation) {
            return Err(DriverError::Fenced);
        }
        let public = self
            .projector
            .as_ref()
            .ok_or(DriverError::Unavailable)?
            .clone();
        let owner = native.owner();
        let (candidate, expected_owner) = self
            .transfer_destination_publication
            .as_mut()
            .unwrap()
            .candidate
            .get_or_insert_with(|| (Box::new(public), owner));
        if *expected_owner != owner {
            return Err(DriverError::Fenced);
        }
        candidate.project_empty(native, &[kind])
    }
    pub(super) fn reconcile_destination_publication(
        &mut self,
        receipt: &TransferReceipt,
        player: &PlayerDomainState,
    ) {
        if !self
            .transfer_destination_publication
            .as_ref()
            .is_some_and(|held| held.operation == receipt.operation_id)
        {
            return;
        }
        let committed = receipt.ownership_committed
            && receipt.destination_execution_id.is_some()
            && matches!(
                receipt.state,
                TransferState::DestinationStartAuthorized
                    | TransferState::DestinationStarted
            );
        // These terminal states release an unissued destination. A deadline
        // after start authorization is DestinationStartUnknown, never expiry.
        // Superseded can also preserve later uncertain compensation history;
        // it is not enough to retire an already-issued destination permit here.
        let retired = !receipt.ownership_committed
            && receipt.destination_execution_id.is_none()
            && matches!(
                receipt.state,
                TransferState::Cancelled
                    | TransferState::Superseded
                    | TransferState::Expired
            );
        if committed || retired {
            let held = self.transfer_destination_publication.take().unwrap();
            if let Some((candidate, owner)) = held.candidate {
                // Never install a historical projector over a newer actual
                // allocation, native revision or local authority epoch.
                if player.native_owner_identity() == Some(owner)
                    && self
                        .projector
                        .as_ref()
                        .is_none_or(|current| candidate.can_replace(current))
                {
                    self.projector = Some(*candidate);
                }
            }
        }
    }
    pub fn take_transfer_source_idle(&mut self) -> Option<TransferSourceIdle> {
        self.transfer_source_idle.take()
    }
    pub fn transfer_source_observation_needed(
        &self,
    ) -> Option<&dyn TransferCheckpoint> {
        match self.transfer_work.as_ref()? {
            TransferWork::SourcePaused(source) => Some(source),
            TransferWork::ReplacementPaused(source) => Some(source),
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
        let Some(record) = driver
            .transfer_record(operation)
            .filter(|r| r.normal_receipt.is_none())
        else {
            return;
        };
        let observation = if record.role == TransferEndpointRole::Destination
            && record
                .receipt
                .reliable
                .as_ref()
                .is_some_and(|f| f.destination_ready)
        {
            record
                .destination_readiness
                .as_ref()
                .and_then(|r| r.request.replaced.as_ref())
                .map(|r| r.heartbeat.clone())
        } else if record.receipt.ownership_committed
            || record.receipt.state == TransferState::Cancelled
                && record.receipt.source_ownership_verified_at_close
        {
            record
                .source_quiesced
                .as_ref()
                .map(|r| r.request.heartbeat.clone())
        } else {
            None
        };
        if let (Some(observation), Some(bytes)) =
            (observation, record.normal_request_bytes.as_ref())
        {
            self.accepted_transfer_source = Some(AcceptedTransferSource {
                operation,
                scope: driver.snapshot().scope.clone(),
                observation,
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
                TransferWork::ReplacementPending(pending) => {
                    let Some(projector) = self.projector.as_mut() else {
                        pending.abandon(player);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    };
                    match driver.observe_transfer_replacement(
                        pending, player, projector,
                    ) {
                        TransferReplacementReadback::Pending(p) => {
                            self.transfer_work =
                                Some(TransferWork::ReplacementPending(p))
                        }
                        TransferReplacementReadback::Paused(p) => {
                            self.transfer_work =
                                Some(TransferWork::ReplacementPaused(p))
                        }
                        TransferReplacementReadback::Unknown(operation) => {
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
                TransferWork::ReplacementPaused(source) => {
                    let Some(input) = self.transfer_checkpoint.take() else {
                        self.transfer_work =
                            Some(TransferWork::ReplacementPaused(source));
                        return Err(driver);
                    };
                    match driver
                        .begin_native_boundary(source.native_owner())
                        .and_then(|closing| {
                            player
                                .retire_companion_executor()
                                .map(|pending| (closing, pending))
                                .map_err(|_| DriverError::Fenced)
                        }) {
                        Ok((closing, pending)) => {
                            self.transfer_work =
                                Some(TransferWork::ReplacementClosing {
                                    source,
                                    input,
                                    closing,
                                    pending,
                                })
                        }
                        Err(_) => {
                            self.transfer_work =
                                Some(TransferWork::ReplacementPaused(source));
                            self.transfer_checkpoint = Some(input);
                            self.status = RuntimeStatus::NeedsRecovery;
                        }
                    }
                }
                TransferWork::ReplacementClosing {
                    source,
                    input,
                    closing,
                    pending,
                } => match player.read_executor_retirement(pending) {
                    ExecutorRetirementReadback::Pending(pending) => {
                        self.transfer_work =
                            Some(TransferWork::ReplacementClosing {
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
                                    TransferIo::ReplacementClosed {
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
                TransferWork::ReplacementClosed {
                    received,
                    proof,
                    binding,
                    replaced,
                    bytes,
                    mut released,
                } => {
                    if !released {
                        if !player.release_closed_companion_source(
                            &binding,
                            proof.native_quiescence(),
                        ) {
                            self.transfer_work =
                                Some(TransferWork::ReplacementClosed {
                                    received,
                                    proof,
                                    binding,
                                    replaced,
                                    bytes,
                                    released,
                                });
                            self.status = RuntimeStatus::NeedsRecovery;
                            return Err(driver);
                        }
                        released = true;
                    }
                    if let Ok(allocation) = self.empty_native_runtime(player) {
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
                                    TransferIo::ReplacementRotated {
                                        received,
                                        proof,
                                        allocation,
                                        replaced,
                                        bytes,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    self.transfer_work =
                        Some(TransferWork::ReplacementClosed {
                            received,
                            proof,
                            binding,
                            replaced,
                            bytes,
                            released,
                        });
                    self.status = RuntimeStatus::NeedsRecovery;
                }
                TransferWork::ReplacementReady {
                    received,
                    replaced,
                    bytes,
                } => {
                    let projected = self
                        .idle_allocation
                        .as_ref()
                        .ok_or(DriverError::Unavailable)
                        .and_then(|allocation| {
                            if driver.native_owner() != Some(allocation.owner())
                            {
                                return Err(DriverError::Fenced);
                            }
                            let kind = driver
                                .transfer_record(received.operation())
                                .and_then(|r| {
                                    r.delivery
                                        .request
                                        .source
                                        .expected
                                        .context
                                        .as_ref()
                                })
                                .ok_or(DriverError::Invalid)?
                                .kind();
                            let native = player
                                .read_empty_companion_runtime(allocation)
                                .map_err(|_| DriverError::Fenced)?;
                            self.projector
                                .as_mut()
                                .ok_or(DriverError::Unavailable)?
                                .project_empty(native, &[kind])
                        });
                    if let (Ok(projected), Some(api)) =
                        (projected, self.source_api.clone())
                    {
                        return Ok(task(run, async move {
                            let result = driver
                                .prepare_transfer_readiness(
                                    &received,
                                    projected.snapshot().clone(),
                                    api,
                                    Some(replaced),
                                    Some(bytes),
                                )
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::DestinationReadiness {
                                        received,
                                        result,
                                    },
                                )),
                            )
                        }));
                    }
                    self.transfer_work = Some(TransferWork::ReplacementReady {
                        received,
                        replaced,
                        bytes,
                    });
                    self.status = RuntimeStatus::NeedsRecovery;
                }

                TransferWork::SourceReturnAllocated {
                    operation,
                    proof,
                    allocation,
                } => {
                    let projected = player
                        .read_empty_companion_runtime(&allocation)
                        .map_err(|_| DriverError::Fenced)
                        .and_then(|native| {
                            let kind = driver
                                .transfer_record(operation)
                                .and_then(|r| {
                                    r.delivery
                                        .request
                                        .source
                                        .expected
                                        .context
                                        .as_ref()
                                })
                                .ok_or(DriverError::Invalid)?
                                .kind();
                            self.projector
                                .as_mut()
                                .ok_or(DriverError::Unavailable)?
                                .project_empty(native, &[kind])
                        });
                    if let (Ok(projected), Some(api)) =
                        (projected, self.source_api.clone())
                    {
                        return Ok(task(run, async move {
                            let result = driver
                                .prepare_transfer_source_return(
                                    operation, allocation, projected,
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
                                Ok(facts) => Ok((facts, None)),
                                Err(error) => Err(error),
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
                    self.transfer_work =
                        Some(TransferWork::SourceReturnAllocated {
                            operation,
                            proof,
                            allocation,
                        });
                    self.status = RuntimeStatus::NeedsRecovery;
                }
                TransferWork::SourceWaiting(received) => {
                    let operation = received.operation();
                    let ready = driver
                        .transfer_record(operation)
                        .and_then(|r| r.receipt.reliable.as_ref())
                        .is_some_and(|facts| facts.destination_ready);
                    if ready {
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
                                            .clone()
                                            .ok_or(DriverError::Unavailable)?,
                                    )
                            });
                        if let (Ok(projected), Some(owner)) =
                            (projected, player.native_owner_identity())
                        {
                            return Ok(task(run, async move {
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
                            }));
                        }
                    }
                    self.transfer_work =
                        Some(TransferWork::SourceWaiting(received));
                    if Instant::now() >= self.next_transfer_read {
                        self.next_transfer_read =
                            Instant::now() + Duration::from_millis(500);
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
                }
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
                            log::warn!(
                                "[CompanionTransfer] source_pause_observation_unknown operation={}",
                                operation
                            );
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
                    if let Some(owner) = player
                        .native_owner_identity()
                        .filter(|owner| *owner != proof.native_owner())
                    {
                        // The empty decoder may have been prepared on a prior
                        // async turn. Preserve its actual idle ticket so the
                        // acknowledged rotation emits the same exact-return
                        // signal as the synchronous allocation branch below.
                        // A newer active/local owner is never a return signal.
                        let allocation = (completed && released)
                            .then(|| {
                                player.capture_empty_companion_runtime().ok()
                            })
                            .flatten()
                            .filter(|allocation| {
                                allocation.owner() == owner
                                    && player
                                        .read_empty_companion_runtime(
                                            allocation,
                                        )
                                        .is_ok()
                            });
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
                                        allocation,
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
                    let restore = !self.transfer_input_waiting && self.stop_expected.is_none() && driver.transfer_record(operation).is_some_and(|r|
                        r.source_return.is_none() && r.normal_receipt.is_some() && r.receipt.reliable.as_ref().is_some_and(|f| f.compensation.is_none())
                        && (r.receipt.target_failed_before_effect.is_some() || r.receipt.reason.as_deref() == Some("executor_authority_retired_effect_history_preserved")));
                    if restore {
                        if !released {
                            released = player.release_closed_companion_source(
                                &binding,
                                proof.native_quiescence(),
                            );
                        }
                        if released {
                            if let Ok(allocation) =
                                self.empty_native_runtime(player)
                            {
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
                                            TransferIo::SourceReturnRotated {
                                                operation,
                                                proof,
                                                allocation,
                                                result,
                                            },
                                        )),
                                    )
                                }));
                            }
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
                        match self.empty_native_runtime(player) {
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
                    let needs_readiness = driver
                        .transfer_record(received.operation())
                        .is_some_and(|r| {
                            r.delivery.request.version
                                == RELIABLE_TRANSFER_VERSION
                                && r.destination_readiness.is_none()
                                && r.receipt
                                    .reliable
                                    .as_ref()
                                    .is_some_and(|f| !f.destination_ready)
                        });
                    if needs_readiness {
                        let projected = self
                            .idle_allocation
                            .as_ref()
                            .ok_or(DriverError::Unavailable)
                            .and_then(|allocation| {
                                let kind = driver
                                    .transfer_record(received.operation())
                                    .and_then(|r| {
                                        r.delivery
                                            .request
                                            .source
                                            .expected
                                            .context
                                            .as_ref()
                                    })
                                    .ok_or(DriverError::Invalid)?
                                    .kind();
                                let native = player
                                    .read_empty_companion_runtime(allocation)
                                    .map_err(|_| DriverError::Fenced)?;
                                self.projector
                                    .as_mut()
                                    .ok_or(DriverError::Unavailable)?
                                    .project_empty(native, &[kind])
                            });
                        if let (Ok(projected), Some(api)) =
                            (projected, self.source_api.clone())
                        {
                            return Ok(task(run, async move {
                                let result = driver
                                    .prepare_transfer_readiness(
                                        &received,
                                        projected.snapshot().clone(),
                                        api,
                                        None,
                                        None,
                                    )
                                    .await;
                                (
                                    driver,
                                    IoOutcome::Transfer(Box::new(
                                        TransferIo::DestinationReadiness {
                                            received,
                                            result,
                                        },
                                    )),
                                )
                            }));
                        }
                        self.transfer_work =
                            Some(TransferWork::DestinationWaiting(received));
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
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
                    if !self.hold_destination_publication(received.operation())
                    {
                        self.transfer_work =
                            Some(TransferWork::DestinationWaiting(received));
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                    let replaced = driver
                        .transfer_record(received.operation())
                        .and_then(|r| r.destination_readiness.as_ref())
                        .is_some_and(|r| r.request.replaced.is_some());
                    return Ok(task(run, async move {
                        let result = if replaced {
                            Ok(())
                        } else {
                            driver
                                .bind_transfer_endpoint(&received, owner)
                                .await
                        };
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
                    let allocation = match self.empty_native_runtime(player) {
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
                            let native = player
                                .read_empty_companion_runtime(&allocation)
                                .map_err(|_| DriverError::Fenced)?;
                            self.project_destination_candidate(
                                received.operation(),
                                native,
                                kind,
                            )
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
        let error = match &outcome {
            TransferIo::Acknowledged(Err(e))
            | TransferIo::SourceAuthorized(Err(e))
            | TransferIo::Facts(Err(e))
            | TransferIo::SourceAcknowledged(Err(e)) => Some(e),
            TransferIo::ReplacementAuthorized(Err(e)) => Some(e),
            TransferIo::DestinationReadiness { result: Err(e), .. }
            | TransferIo::DestinationBound { result: Err(e), .. }
            | TransferIo::SourceClosed { result: Err(e), .. }
            | TransferIo::SourceReported { result: Err(e), .. }
            | TransferIo::SourceReopened { result: Err(e), .. }
            | TransferIo::SourceRotated { result: Err(e), .. }
            | TransferIo::SourceReturnRotated { result: Err(e), .. }
            | TransferIo::DestinationClosed { result: Err(e), .. }
            | TransferIo::DestinationRotated { result: Err(e), .. }
            | TransferIo::DestinationPrepared { result: Err(e), .. } => Some(e),
            TransferIo::ReplacementClosed { result: Err(e), .. }
            | TransferIo::ReplacementRotated { result: Err(e), .. } => Some(e),
            TransferIo::Reported(r) => r.result.as_ref().err(),
            TransferIo::Failed(r) => r.result.as_ref().err(),
            _ => None,
        };
        if let Some(DriverError::Transport(error)) = error {
            self.last_failure = Some(error.clone());
        }
        let run = self.identity().run_id;
        if self.transfer_stop_requested
            || self.status == RuntimeStatus::Revoked
            || self.receiver.check_current().is_err()
        {
            if let TransferIo::SourceAuthorized(Ok(
                TransferSourceDecision::Pause(authorization),
            )) = &outcome
            {
                log::warn!(
                    "[CompanionTransfer] source_pause_completion_abandoned operation={} stop_requested={} revoked={} receiver_current={}",
                    authorization.operation(),
                    self.transfer_stop_requested,
                    self.status == RuntimeStatus::Revoked,
                    self.receiver.check_current().is_ok()
                );
            }
            match outcome {
                TransferIo::SourceClosed { result, .. }
                | TransferIo::DestinationClosed { result, .. }
                | TransferIo::ReplacementClosed { result, .. } => {
                    self.transfer_join_running = false;
                    match result {
                        Ok(proof) if self.transfer_stop_requested => {
                            self.local_closed = Some(proof)
                        }
                        Ok(proof) => self.retired_executor = Some(proof),
                        Err(_) => self.retirement_hard_refusal = true,
                    }
                }
                TransferIo::SourceReported { proof, .. } => {
                    self.transfer_join_running = false;
                    if self.transfer_stop_requested {
                        self.local_closed = Some(proof);
                    } else {
                        self.retired_executor = Some(proof);
                    }
                }
                TransferIo::SourceReopened { proof, .. }
                | TransferIo::SourceRotated { proof, .. }
                | TransferIo::DestinationPrepared { proof, .. }
                | TransferIo::DestinationRotated { proof, .. }
                | TransferIo::SourceReturnRotated { proof, .. }
                | TransferIo::ReplacementRotated { proof, .. } => {
                    if let Err(proof) = self.retain_closed_executor(proof) {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
                }
                _ => {}
            }
            if self.transfer_stop_requested {
                self.retire_stopped_transfer_work(player);
                self.transfer_admission = false;
                // This is still an unknown historical effect; no receipt here
                // is interpreted as permission to resume or load another source.
                self.status = RuntimeStatus::NeedsRecovery;
            } else if self.status != RuntimeStatus::Revoked {
                self.status = RuntimeStatus::Unavailable;
            }
            self.driver = Some(driver);
            return Task::none();
        }
        match outcome {
            TransferIo::ReplacementAuthorized(Ok(authorization)) => {
                let result = self
                    .projector
                    .as_mut()
                    .ok_or(DriverError::Unavailable)
                    .and_then(|projector| {
                        driver.dispatch_transfer_replacement(
                            authorization,
                            player,
                            projector,
                        )
                    });
                match result {
                    Ok(pending) => {
                        self.transfer_work =
                            Some(TransferWork::ReplacementPending(pending))
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::ReplacementClosed {
                source,
                input,
                result: Ok(proof),
            } => {
                self.transfer_join_running = false;
                let replaced = ClosedTransferDestination {
                    snapshot: source.snapshot().clone(),
                    closed_executor: RetiredExecutorQuiescence {
                        witness_id: proof.witness_id(),
                        executor_instance_id: proof.executor_instance_id(),
                        dispatch_barrier: proof.dispatch_barrier(),
                        drained_through: proof.drained_through(),
                    },
                    heartbeat: input.observation,
                };
                let binding = source.native_binding().clone();
                self.transfer_work = Some(TransferWork::ReplacementClosed {
                    received: source.into_received(),
                    proof,
                    binding,
                    replaced,
                    bytes: input.normal_request_bytes,
                    released: false,
                });
            }
            TransferIo::ReplacementRotated {
                received,
                proof,
                allocation,
                replaced,
                bytes,
                result,
            } => {
                self.idle_allocation = Some(allocation);
                self.transfer_work = Some(TransferWork::ReplacementReady {
                    received,
                    replaced,
                    bytes,
                });
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                }
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::SourceReturnRotated {
                operation,
                proof,
                allocation,
                result,
            } => {
                self.transfer_work =
                    Some(TransferWork::SourceReturnAllocated {
                        operation,
                        proof,
                        allocation,
                    });
                if result.is_err() {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            TransferIo::Acknowledged(Ok(received)) => {
                let source = driver
                    .transfer_record(received.operation())
                    .is_some_and(|r| r.role == TransferEndpointRole::Source);
                if source {
                    if driver.transfer_record(received.operation()).is_some_and(
                        |r| {
                            r.delivery.request.version
                                == RELIABLE_TRANSFER_VERSION
                        },
                    ) {
                        self.transfer_work =
                            Some(TransferWork::SourceWaiting(received));
                        self.driver = Some(driver);
                        return Task::none();
                    }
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
                } else if driver
                    .transfer_record(received.operation())
                    .is_some_and(|r| {
                        r.delivery.request.version == RELIABLE_TRANSFER_VERSION
                            && r.delivery
                                .request
                                .destination
                                .expected
                                .context
                                .is_some()
                    })
                {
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
                                .authorize_transfer_replacement(
                                    received, projected, owner,
                                )
                                .await;
                            (
                                driver,
                                IoOutcome::Transfer(Box::new(
                                    TransferIo::ReplacementAuthorized(result),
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
            TransferIo::DestinationReadiness { received, result } => {
                self.publish_transfer_checkpoint(&driver, received.operation());
                self.transfer_work =
                    Some(TransferWork::DestinationWaiting(received));
                match result {
                    Ok(receipt) => self.transfer_receipt = Some(receipt),
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
            }
            TransferIo::SourceAuthorized(Ok(
                TransferSourceDecision::Pause(authorization),
            )) => {
                let operation = authorization.operation();
                let current = player
                    .companion_readback()
                    .map_err(|reason| {
                        log::warn!("[CompanionTransfer] source_pause_current_readback_rejected operation={} reason={:?}",operation,reason);
                        DriverError::Unavailable
                    })
                    .and_then(|native| {
                        if self.projector.is_none() || context.is_none() {
                            log::warn!("[CompanionTransfer] source_pause_current_projection_unavailable operation={} projector_present={} context_present={}",operation,self.projector.is_some(),context.is_some());
                        }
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
                        self.projector
                            .as_mut()
                            .ok_or(DriverError::Unavailable)?,
                    )
                }) {
                    Ok(p) => {
                        self.transfer_work =
                            Some(TransferWork::SourcePending(p))
                    }
                    Err(error) => {
                        log::warn!(
                            "[CompanionTransfer] source_pause_dispatch_rejected operation={} reason={:?}",
                            operation,
                            error
                        );
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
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
                if let Some(operation) = self
                    .transfer_destination_publication
                    .as_ref()
                    .map(|held| held.operation)
                    && let Some(record) = driver.transfer_record(operation)
                {
                    self.reconcile_destination_publication(
                        &record.receipt,
                        player,
                    );
                }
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
                self.reconcile_destination_publication(&receipt, player);
                if matches!(
                    self.transfer_work,
                    Some(
                        TransferWork::DestinationWaiting(_)
                            | TransferWork::SourceWaiting(_)
                    )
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
                if self.transfer_unconfirmed.as_ref().is_some_and(|held| {
                    super::super::driver::transfer_start_observed(
                        &receipt,
                        &held.witness,
                        receipt
                            .reliable
                            .as_ref()
                            .and_then(|f| f.compensation.as_ref())
                            .is_some_and(|c| {
                                c.execution_id == held.witness.correlation()
                            }),
                    )
                }) {
                    let held = self.transfer_unconfirmed.take().unwrap();
                    self.status = if self.commit_native_started(
                        held.witness,
                        held.initial,
                        player,
                    ) {
                        RuntimeStatus::Ready
                    } else {
                        RuntimeStatus::NeedsRecovery
                    };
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
