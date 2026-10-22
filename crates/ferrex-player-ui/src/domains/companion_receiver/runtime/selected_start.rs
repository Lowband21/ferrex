use super::*;

/// Once the original idle owner is released, retries wait for its replacement;
/// they must never enter the release branch again.
#[derive(Debug)]
pub(super) enum SelectedAdmission {
    Acknowledged(ReceivedOperation),
    /// A private allocation projection is never a passive public observation.
    Authorizing {
        operation: Uuid,
        candidate: Box<SnapshotProjector>,
    },
    /// A failed response cannot prove the original authorization did not commit.
    Reconciling {
        operation: Uuid,
        candidate: Box<SnapshotProjector>,
    },
    Allocating {
        received: ReceivedOperation,
        retained: Option<RetiredExecutor>,
    },
}
impl SelectedAdmission {
    pub(super) fn into_retired_proof(self) -> Option<RetiredExecutor> {
        match self {
            Self::Acknowledged(_)
            | Self::Authorizing { .. }
            | Self::Reconciling { .. } => None,
            Self::Allocating { retained, .. } => retained,
        }
    }
}

pub(super) fn authorization_committed_or_retired(
    receipt: &CommandReceipt,
) -> bool {
    receipt.execution_id.is_some()
        || matches!(
            receipt.execution,
            Execution::Observed
                | Execution::FailedBeforeEffect
                | Execution::Cancelled
                | Execution::Superseded
                | Execution::Expired
        )
}
impl Runtime {
    pub fn native_publication_deferred(&self) -> bool {
        self.transfer_destination_publication.is_some()
            || self.selected_admission.is_some()
            || self.selected_boundary.is_some()
            || self.selected_closing
            || self.selected_closed.is_some()
    }
    pub(super) fn finish_selected_authorization(&mut self, confirmed: bool) {
        if !matches!(
            self.selected_admission,
            Some(SelectedAdmission::Authorizing { .. })
        ) {
            return;
        }
        if let Some(SelectedAdmission::Authorizing {
            operation,
            candidate,
        }) = self.selected_admission.take()
        {
            if confirmed {
                self.projector = Some(*candidate);
            } else {
                self.selected_admission =
                    Some(SelectedAdmission::Reconciling {
                        operation,
                        candidate,
                    });
            }
        }
    }
    pub(super) fn reconcile_selected_publication(
        &mut self,
        receipt: &CommandReceipt,
    ) {
        let release = matches!(self.selected_admission.as_ref(), Some(SelectedAdmission::Reconciling { operation, .. })
            if *operation == receipt.operation_id
                && authorization_committed_or_retired(receipt));
        if release
            && let Some(SelectedAdmission::Reconciling { candidate, .. }) =
                self.selected_admission.take()
        {
            // Either the original authorization committed or it is conclusively
            // terminal. Publishing this actual idle allocation cannot invalidate
            // a still-pending original command. No permit is reconstructed here.
            self.projector = Some(*candidate);
        }
    }
    pub(super) fn tick_selected(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Result<Task<Message>, Driver> {
        if let Some(pending) = self.pending_selected.take() {
            let Some(projector) = self.projector.as_mut() else {
                pending.abandon(player);
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            match driver.observe_selected(pending, player, projector) {
                SelectedExecutionReadback::Pending(pending) => {
                    self.pending_selected = Some(pending);
                    return Err(driver);
                }
                SelectedExecutionReadback::Started(report) => {
                    let run = self.identity().run_id;
                    return Ok(task(run, async move {
                        let result = driver.report_selected(report).await;
                        (driver, IoOutcome::SelectedReported(result))
                    }));
                }
                SelectedExecutionReadback::Unknown { operation } => {
                    self.status = RuntimeStatus::NeedsRecovery;
                    let run = self.identity().run_id;
                    return Ok(task(run, async move {
                        let result = driver.mark_unknown(operation).await;
                        let result = match result {
                            Ok(()) => driver.reconcile(operation).await,
                            Err(error) => Err(error),
                        };
                        (driver, IoOutcome::Reconciled(result))
                    }));
                }
            }
        }
        if let Some(boundary) = self.selected_boundary.take() {
            match player.read_executor_retirement(boundary.pending) {
                ExecutorRetirementReadback::Pending(pending) => {
                    self.selected_boundary = Some(SelectedNativeBoundary {
                        pending,
                        ..boundary
                    });
                    return Err(driver);
                }
                ExecutorRetirementReadback::Quiescent(native) => {
                    self.selected_closing = true;
                    let run = self.identity().run_id;
                    return Ok(task(run, async move {
                        let result = driver
                            .close_native_boundary(boundary.closing, native)
                            .await;
                        (
                            driver,
                            IoOutcome::SelectedClosed {
                                received: boundary.received,
                                result,
                            },
                        )
                    }));
                }
                _ => {
                    self.retirement_hard_refusal = true;
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
            }
        }
        if self.selected_closed.is_some()
            && self.status == RuntimeStatus::NeedsRecovery
        {
            return Err(driver);
        }
        if let Some(admission) = self.selected_admission.take() {
            let received = match admission {
                phase @ SelectedAdmission::Authorizing { .. } => {
                    self.selected_admission = Some(phase);
                    return Err(driver);
                }
                phase @ SelectedAdmission::Reconciling { operation, .. } => {
                    self.selected_admission = Some(phase);
                    if Instant::now() < self.next_recovery_read {
                        return Err(driver);
                    }
                    self.next_recovery_read =
                        Instant::now() + Duration::from_secs(2);
                    let run = self.identity().run_id;
                    return Ok(task(run, async move {
                        let result = driver.reconcile(operation).await;
                        (driver, IoOutcome::Reconciled(result))
                    }));
                }
                SelectedAdmission::Acknowledged(received) => received,
                SelectedAdmission::Allocating { received, retained } => {
                    return self.prepare_selected_runtime(
                        driver, received, retained, player,
                    );
                }
            };
            if !driver.admits_pending_selection(&received) {
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            if !driver.has_no_original_executor() {
                let close: Result<_, DriverError> = (|| {
                    let owner = player
                        .native_owner_identity()
                        .ok_or(DriverError::Unavailable)?;
                    player
                        .read_empty_companion_runtime(
                            self.idle_allocation
                                .as_ref()
                                .ok_or(DriverError::Unavailable)?,
                        )
                        .map_err(|_| DriverError::Fenced)?;
                    let closing = driver.begin_native_boundary(owner)?;
                    let pending = player
                        .retire_companion_executor()
                        .map_err(|_| DriverError::Fenced)?;
                    Ok((closing, pending))
                })();
                match close {
                    Ok((closing, pending)) => {
                        self.selected_boundary = Some(SelectedNativeBoundary {
                            received,
                            closing,
                            pending,
                        })
                    }
                    Err(_) => self.status = RuntimeStatus::NeedsRecovery,
                }
                return Err(driver);
            }
            let Some(original) = self.idle_allocation.take() else {
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            };
            if !player.release_empty_companion_runtime(original) {
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            return self
                .prepare_selected_runtime(driver, received, None, player);
        }
        if let Some((received, proof)) = self.selected_closed.take() {
            if !driver.admits_pending_selection(&received) {
                self.selected_closed = Some((received, proof));
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            let empty = if player.video_opt.is_none() {
                player.quiesce_idle_companion_admission().is_ok_and(|idle| {
                    player.reopen_idle_companion_admission(idle)
                })
            } else {
                player.release_closed_empty_companion_runtime(
                    proof.native_quiescence(),
                )
            };
            if !empty {
                self.selected_closed = Some((received, proof));
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
            self.idle_allocation = None;
            return self.prepare_selected_runtime(
                driver,
                received,
                Some(proof),
                player,
            );
        }
        Err(driver)
    }
    fn prepare_selected_runtime(
        &mut self,
        mut driver: Driver,
        received: ReceivedOperation,
        retained: Option<RetiredExecutor>,
        player: &mut PlayerDomainState,
    ) -> Result<Task<Message>, Driver> {
        let prepared: Result<_, DriverError> = (|| {
            let allocation = self
                .empty_native_runtime(player)
                .map_err(|_| DriverError::Unavailable)?;
            let native = player
                .read_empty_companion_runtime(&allocation)
                .map_err(|_| DriverError::Fenced)?;
            let mut candidate = self
                .projector
                .as_ref()
                .ok_or(DriverError::Unavailable)?
                .clone();
            let projected = candidate.project_empty(
                native,
                self.idle_capabilities
                    .as_deref()
                    .ok_or(DriverError::Unavailable)?,
            )?;
            Ok((allocation, projected, candidate))
        })();
        let (allocation, projected, candidate) = match prepared {
            Ok(value) => value,
            Err(_) => {
                self.selected_admission =
                    Some(SelectedAdmission::Allocating { received, retained });
                self.status = RuntimeStatus::NeedsRecovery;
                return Err(driver);
            }
        };
        let Some(api) = self.source_api.clone() else {
            self.selected_admission =
                Some(SelectedAdmission::Allocating { received, retained });
            self.status = RuntimeStatus::NeedsRecovery;
            return Err(driver);
        };
        self.selected_admission = Some(SelectedAdmission::Authorizing {
            operation: received.operation_id(),
            candidate: Box::new(candidate),
        });
        let run = self.identity().run_id;
        Ok(task(run, async move {
            let rotated = match retained.as_ref() {
                Some(proof) => {
                    driver
                        .rotate_native_executor(proof, allocation.owner())
                        .await
                }
                None => Ok(()),
            };
            let result = match rotated {
                Ok(()) => {
                    driver
                        .authorize_selected(received, allocation, projected)
                        .await
                }
                Err(error) => Err(error),
            };
            let result = match result {
                Ok(SelectedPreparation::Load(authorization)) => {
                    let source = driver
                        .resolve_selected_source(&authorization, api)
                        .await;
                    Ok((SelectedPreparation::Load(authorization), Some(source)))
                }
                Ok(facts) => Ok((facts, None)),
                Err(error) => Err(error),
            };
            (driver, IoOutcome::SelectedAuthorized { retained, result })
        }))
    }
    pub(super) fn tick_idle(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if self.source_api.is_none()
            || player
                .ordinary_observations
                .values()
                .any(|q| q.pending().is_some())
            || self.selected_unconfirmed.is_some()
        {
            self.driver = Some(driver);
            return Task::none();
        }
        if Instant::now() >= self.next_idle_capabilities {
            self.next_idle_capabilities =
                Instant::now() + Duration::from_secs(10);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.read_connected_capabilities().await;
                (driver, IoOutcome::IdleCapabilities(result))
            });
        }
        if self.idle_capabilities.as_ref().is_none_or(Vec::is_empty) {
            self.driver = Some(driver);
            return Task::none();
        }
        if self.idle_allocation.is_none() {
            if driver.has_unresolved_recovery()
                && driver.native_owner().is_none()
            {
                self.driver = Some(driver);
                return Task::none();
            }
            let allocation = if player.video_opt.is_some() {
                player.capture_empty_companion_runtime()
            } else {
                self.empty_native_runtime(player)
            };
            match allocation {
                Ok(allocation) => self.idle_allocation = Some(allocation),
                Err(_) => {
                    self.driver = Some(driver);
                    return Task::none();
                }
            }
        }
        let native = match player.read_empty_companion_runtime(
            self.idle_allocation.as_ref().unwrap(),
        ) {
            Ok(native) => native,
            Err(_) => {
                self.idle_allocation = None;
                self.driver = Some(driver);
                return Task::none();
            }
        };
        let projected = self
            .projector
            .as_mut()
            .ok_or(DriverError::Unavailable)
            .and_then(|projector| {
                projector.project_empty(
                    native,
                    self.idle_capabilities.as_deref().unwrap_or(&[]),
                )
            });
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
        if self.reliable_connection
            && (!self.process_ready || !self.bootstrap_published)
        {
            return self.publish_bootstrap(
                driver,
                projected.snapshot().clone(),
                true,
            );
        }
        let admission_blocked = driver.has_unresolved_recovery()
            || driver.active_operation().is_some()
            || driver.active_transfer().is_some();
        if !admission_blocked && let Some(received) = self.queue.pop_front() {
            if driver.is_idle_selection(&received) {
                let run = self.identity().run_id;
                return task(run, async move {
                    let result = driver.acknowledge_selection(received).await;
                    (driver, IoOutcome::SelectedAcknowledged(result))
                });
            }
            self.queue.push_front(received);
            self.status = RuntimeStatus::NeedsRecovery;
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
}
