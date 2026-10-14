use super::*;
impl Runtime {
    pub(super) fn tick_selected(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Result<Task<Message>, Driver> {
        if let Some(pending) = self.pending_selected.take() {
            let Some(projector) = self.projector.as_mut() else {
                player.abandon_companion_start(pending.into_native());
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
        if let Some(received) = self.selected_acknowledged.take() {
            let prepared = (|| {
                if !driver.has_no_original_executor() {
                    return Err(DriverError::RecoveryRequired);
                }
                let original = self
                    .idle_allocation
                    .take()
                    .ok_or(DriverError::Unavailable)?;
                if !player.release_empty_companion_runtime(original) {
                    return Err(DriverError::Fenced);
                }
                let allocation = player
                    .allocate_empty_companion_runtime()
                    .map_err(|_| DriverError::Unavailable)?;
                let native = player
                    .read_empty_companion_runtime(&allocation)
                    .map_err(|_| DriverError::Fenced)?;
                let projected = self
                    .projector
                    .as_mut()
                    .ok_or(DriverError::Unavailable)?
                    .project_empty(native)?;
                Ok((allocation, projected))
            })();
            let (allocation, projected) = match prepared {
                Ok(value) => value,
                Err(_) => {
                    self.status = RuntimeStatus::NeedsRecovery;
                    return Err(driver);
                }
            };
            let Some(api) = self.source_api.clone() else {
                self.status = RuntimeStatus::Unavailable;
                return Err(driver);
            };
            let run = self.identity().run_id;
            return Ok(task(run, async move {
                let result = driver
                    .authorize_selected(received, allocation, projected)
                    .await;
                let result = match result {
                    Ok(authorization) => {
                        let source = driver
                            .resolve_selected_source(&authorization, api)
                            .await;
                        Ok((authorization, source))
                    }
                    Err(error) => Err(error),
                };
                (driver, IoOutcome::SelectedAuthorized(result))
            }));
        }
        Err(driver)
    }
    pub(super) fn tick_idle(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
    ) -> Task<Message> {
        if self.source_api.is_none()
            || driver.has_unresolved_recovery()
            || driver.active_operation().is_some()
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
        if self.idle_capabilities != Some(true) {
            self.driver = Some(driver);
            return Task::none();
        }
        if self.idle_allocation.is_none() {
            let allocation = if player.video_opt.is_some() {
                player.capture_empty_companion_runtime()
            } else {
                player.allocate_empty_companion_runtime()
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
            .and_then(|projector| projector.project_empty(native));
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
        if let Some(received) = self.queue.pop_front() {
            if driver.is_idle_ordinary_selection(&received) {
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
}
