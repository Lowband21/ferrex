//! Busy starts and canonical manual Next share the retained native owner.
use super::*;

#[derive(Debug)]
pub struct SourceObservationInput {
    pub operation: Uuid,
    pub observation: IdentifiedObservation,
    pub normal_request_bytes: Vec<u8>,
}
#[derive(Debug)]
pub struct AcceptedSource {
    pub operation: Uuid,
    pub scope: super::super::journal::Scope,
    pub observation: IdentifiedObservation,
    pub normal_request_bytes: Vec<u8>,
}
pub(super) type SourcePreparation = (
    SelectedPreparation,
    Option<
        Result<ferrex_player_playback::contract::PlaybackSource, DriverError>,
    >,
);
#[derive(Debug)]
pub(super) struct ClosingSource {
    source: PausedSource,
    input: SourceObservationInput,
    closing: ClosingNativeExecutor,
    pub(super) pending: PendingExecutorRetirement,
}
#[derive(Debug)]
pub(super) struct ClosedSource {
    source: PausedSource,
    input: SourceObservationInput,
    pub(super) proof: RetiredExecutor,
    released: bool,
    rotated: bool,
    allocation: Option<AllocatedNativeRuntime>,
}
#[derive(Debug)]
pub(super) enum SourceIo {
    Acknowledged {
        operation: Uuid,
        result: Result<(), DriverError>,
    },
    Authorized {
        operation: Uuid,
        proof: RetiredExecutor,
        result: Result<SourcePreparation, DriverError>,
    },
    Closed {
        source: PausedSource,
        input: SourceObservationInput,
        result: Result<RetiredExecutor, DriverError>,
    },
    Rotated {
        closed: ClosedSource,
        allocation: AllocatedNativeRuntime,
        result: Result<(), DriverError>,
    },
}
impl Runtime {
    pub fn take_accepted_source(&mut self) -> Option<AcceptedSource> {
        self.accepted_source.take()
    }
    pub fn acknowledge_source_observation(
        &mut self,
        operation: Uuid,
        receipt: super::super::journal::NormalEofReceipt,
    ) -> Result<Task<Message>, super::super::journal::NormalEofReceipt> {
        if self.driver.as_ref().is_none_or(|driver| {
            driver
                .snapshot()
                .records
                .get(&operation)
                .is_none_or(|r| !r.replacement_target_known())
        }) {
            return Err(receipt);
        }
        let mut driver = self.driver.take().unwrap();
        let run = self.identity().run_id;
        Ok(task(run, async move {
            let result = driver
                .acknowledge_source_observation(operation, receipt)
                .await;
            (
                driver,
                IoOutcome::Source(Box::new(SourceIo::Acknowledged {
                    operation,
                    result,
                })),
            )
        }))
    }
    pub(super) fn publish_accepted_source(
        &mut self,
        driver: &Driver,
        operation: Uuid,
    ) -> bool {
        if self.accepted_source.is_some()
            || self.normal_packets_offered.contains(&(0, operation))
            || self.normal_packets_offered.len() >= 256
        {
            return false;
        }
        let Some(record) = driver.snapshot().records.get(&operation) else {
            return false;
        };
        let Some(replacement) = record.replacement.as_ref().filter(|r| {
            r.normal_receipt.is_none() && record.replacement_target_known()
        }) else {
            return false;
        };
        self.accepted_source = Some(AcceptedSource {
            operation,
            scope: driver.snapshot().scope.clone(),
            observation: replacement.request.observation().clone(),
            normal_request_bytes: replacement.normal_request_bytes.clone(),
        });
        self.normal_packets_offered.insert((0, operation));
        true
    }
    /// The same normal SDK freezes Stop/Checkpoint/Skip with its own actual
    /// counters from this sample. It has not sent the canonical operation yet.
    pub fn source_observation_needed(&self) -> Option<&PausedSource> {
        self.source_needed.as_ref()
    }
    pub fn offer_source_observation(
        &mut self,
        input: SourceObservationInput,
        player: &mut PlayerDomainState,
    ) -> Result<(), SourceObservationInput> {
        let valid=self.status!=RuntimeStatus::Revoked && self.source_input.is_none()
            && self.source_needed.as_ref().is_some_and(|source| {
                source.operation()==input.operation && player.native_owner_identity()==Some(source.native_owner())
                    && player.companion_readback().is_ok_and(|current| source.native_binding().admits_current(&current.binding) && current.snapshot.state==ferrex_player_playback::contract::PlaybackState::Paused)
                    && self.driver.as_ref().is_some_and(|driver|driver.admits_source_observation(source,&input.observation))
            });
        if !valid {
            return Err(input);
        }
        self.source_input = Some(input);
        Ok(())
    }
    pub(super) fn has_source_work(&self) -> bool {
        self.source_needed.is_some()
            || self.source_closing.is_some()
            || self.source_closed.is_some()
            || self.source_authorized.is_some()
    }
    pub(super) fn tick_source(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Result<Task<Message>, Driver> {
        if Instant::now() >= self.next_presence {
            self.next_presence = Instant::now() + Duration::from_secs(10);
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result = driver.refresh_presence().await;
                (driver, IoOutcome::Presence(result))
            }));
        }
        if self.source_authorized.is_some() {
            if !self.source_reporter_acknowledged {
                let expired = self.source_authorized.as_ref().is_some_and(|(preparation,_)|
                    matches!(preparation, SelectedPreparation::Load(a) if a.expired()));
                if expired {
                    let (preparation, _) =
                        self.source_authorized.take().unwrap();
                    if let SelectedPreparation::Load(authorization) =
                        preparation
                    {
                        let run = self.identity().run_id;
                        return Ok(task(run, async move {
                            let result = driver
                                .fail_selected_without_native(authorization)
                                .await;
                            (driver, IoOutcome::SelectedFailed(result))
                        }));
                    }
                }
                return Err(driver);
            }
            let result = Ok(self.source_authorized.take().unwrap());
            self.source_reporter_acknowledged = false;
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                (
                    driver,
                    IoOutcome::SelectedAuthorized {
                        retained: None,
                        result,
                    },
                )
            }));
        }
        if let Some(closing) = self.source_closing.take() {
            return match player.read_executor_retirement(closing.pending) {
                ExecutorRetirementReadback::Pending(pending) => {
                    self.source_closing =
                        Some(ClosingSource { pending, ..closing });
                    Err(driver)
                }
                ExecutorRetirementReadback::Quiescent(native) => {
                    self.source_join_running = true;
                    let run = self.identity().run_id;
                    Ok(task(run, async move {
                        let result = driver
                            .close_native_boundary(closing.closing, native)
                            .await;
                        (
                            driver,
                            IoOutcome::Source(Box::new(SourceIo::Closed {
                                source: closing.source,
                                input: closing.input,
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
        if let Some(mut closed) = self.source_closed.take() {
            if self.status == RuntimeStatus::NeedsRecovery {
                self.source_closed = Some(closed);
                return Err(driver);
            }
            if !closed.released {
                if !player.release_closed_companion_source(
                    closed.source.native_binding(),
                    closed.proof.native_quiescence(),
                ) {
                    self.source_closed = Some(closed);
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
                closed.released = true;
            }
            let allocation = match closed.allocation.take() {
                Some(allocation) => allocation,
                None => match player.allocate_empty_companion_runtime() {
                    Ok(allocation) => allocation,
                    Err(_) => {
                        self.source_closed = Some(closed);
                        self.status = RuntimeStatus::NeedsRecovery;
                        return Err(driver);
                    }
                },
            };
            let run = self.identity().run_id;
            if !closed.rotated {
                return Ok(task(run, async move {
                    let result = driver
                        .rotate_native_executor(
                            &closed.proof,
                            allocation.owner(),
                        )
                        .await;
                    (
                        driver,
                        IoOutcome::Source(Box::new(SourceIo::Rotated {
                            closed,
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
                        .project_source_target(
                            native,
                            closed.source.action(),
                            closed.source.target_kind(),
                        )
                });
            let projected = match projected {
                Ok(projected) => projected,
                Err(_) => {
                    closed.allocation = Some(allocation);
                    self.source_closed = Some(closed);
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
            };
            let Some(api) = self.source_api.clone() else {
                closed.allocation = Some(allocation);
                self.source_closed = Some(closed);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            return Ok(task(run, async move {
                let operation = closed.source.operation();
                let result = driver
                    .authorize_replacement(
                        closed.source,
                        &closed.proof,
                        closed.input.observation,
                        closed.input.normal_request_bytes,
                        allocation,
                        projected,
                    )
                    .await;
                let result = match result {
                    Ok(SelectedPreparation::Load(authorization)) => {
                        let stream = driver
                            .resolve_selected_source(&authorization, api)
                            .await;
                        Ok((
                            SelectedPreparation::Load(authorization),
                            Some(stream),
                        ))
                    }
                    Ok(facts) => Ok((facts, None)),
                    Err(e) => Err(e),
                };
                (
                    driver,
                    IoOutcome::Source(Box::new(SourceIo::Authorized {
                        operation,
                        proof: closed.proof,
                        result,
                    })),
                )
            }));
        }
        if let Some(input) = self.source_input.take() {
            let Some(source) = self.source_needed.take() else {
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            if !driver.admits_source_observation(&source, &input.observation)
                || player.native_owner_identity() != Some(source.native_owner())
            {
                self.source_input = Some(input);
                self.source_needed = Some(source);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            let closing = driver.begin_native_boundary(source.native_owner());
            let pending = closing.and_then(|closing| {
                player
                    .retire_companion_executor()
                    .map(|pending| (closing, pending))
                    .map_err(|_| DriverError::Fenced)
            });
            match pending {
                Ok((closing, pending)) => {
                    self.source_closing = Some(ClosingSource {
                        source,
                        input,
                        closing,
                        pending,
                    })
                }
                Err(_) => {
                    self.source_input = Some(input);
                    self.source_needed = Some(source);
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
        }
        Err(driver)
    }
    pub(super) fn finish_source(
        &mut self,
        driver: Driver,
        outcome: SourceIo,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        match outcome {
            SourceIo::Acknowledged { operation, result } => {
                self.source_reporter_acknowledged = result.is_ok()
                    && self.source_authorized.as_ref().is_some_and(|(preparation,_)|match preparation {SelectedPreparation::Load(a)=>a.operation()==operation,SelectedPreparation::Facts {reply,..}=>matches!(reply,ChannelStartReply::Facts {receipt,..} if receipt.operation_id==operation)})
                    && driver.snapshot().records.get(&operation).is_some_and(
                        |r| {
                            r.replacement
                                .as_ref()
                                .is_some_and(|r| r.normal_receipt.is_some())
                        },
                    );
                if result.is_err() && self.status != RuntimeStatus::Revoked {
                    self.status = RuntimeStatus::NeedsRecovery;
                }
            }
            SourceIo::Authorized {
                operation,
                proof,
                result,
            } => {
                if let Err(proof) = self.retain_closed_executor(proof) {
                    self.retired_executor = Some(proof);
                    self.retirement_hard_refusal = true;
                    self.status = RuntimeStatus::NeedsRecovery;
                }
                if self.status != RuntimeStatus::Revoked
                    && !self.retirement_hard_refusal
                {
                    let needs_ack =
                        self.publish_accepted_source(&driver, operation);
                    match result {
                        Ok(preparation) if needs_ack => {
                            self.source_authorized = Some(preparation);
                            self.source_reporter_acknowledged = false;
                        }
                        _ => self.status = RuntimeStatus::NeedsRecovery,
                    }
                }
            }
            SourceIo::Closed {
                source,
                input,
                result,
            } => {
                self.source_join_running = false;
                match result {
                    Ok(proof) => {
                        self.source_closed = Some(ClosedSource {
                            source,
                            input,
                            proof,
                            released: false,
                            rotated: false,
                            allocation: None,
                        });
                        if self.status == RuntimeStatus::Revoked {
                            self.retired_executor = self
                                .source_closed
                                .take()
                                .map(|closed| closed.proof);
                        }
                    }
                    Err(_) => {
                        self.retirement_hard_refusal = true;
                        if self.status != RuntimeStatus::Revoked {
                            self.status = RuntimeStatus::NeedsRecovery;
                        }
                    }
                }
            }
            SourceIo::Rotated {
                mut closed,
                allocation,
                result,
            } => {
                closed.allocation = Some(allocation);
                closed.rotated = result.is_ok();
                if self.status == RuntimeStatus::Revoked {
                    if let Err(proof) =
                        self.retain_closed_executor(closed.proof)
                    {
                        self.retired_executor = Some(proof);
                        self.retirement_hard_refusal = true;
                    }
                } else {
                    self.source_closed = Some(closed);
                    if result.is_err() {
                        self.status = RuntimeStatus::NeedsRecovery;
                    }
                }
            }
        }
        self.driver = Some(driver);
        if self.status == RuntimeStatus::Revoked {
            self.tick_retirement(player)
        } else {
            Task::none()
        }
    }
}
