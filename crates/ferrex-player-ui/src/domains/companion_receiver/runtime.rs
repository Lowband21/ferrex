//! One consumed feature coordinator. Root routes messages/ticks and supplies the
//! acknowledged context; durable effects and recovery remain in this module.
use super::{Receiver, driver::*, projection::*};
use ferrex_core::api::types::companion::{
    connected::*, operations::LocalSupersession,
};
use ferrex_player_playback::PlayerDomainState;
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
}
#[derive(Debug, Clone)]
pub enum Message {
    Completed(Completion),
    Reconcile(Uuid),
    RetryPresence,
}
/// Cloning an Iced root message does not clone a permit/driver; extraction is once.
#[derive(Debug, Clone)]
pub struct Completion {
    run: Uuid,
    value: Arc<Mutex<Option<(Driver, IoOutcome)>>>,
}
#[derive(Debug)]
enum IoOutcome {
    Poll(Result<Vec<ReceivedOperation>, DriverError>),
    Epoch(Result<AcknowledgedEpoch, DriverError>),
    Presence(Result<PresenceLease, DriverError>),
    Authorized(Result<AuthorizedExecution, DriverError>),
    Report(Result<CommandReceipt, DriverError>),
    Reconciled(Result<CommandReceipt, DriverError>),
}
impl Runtime {
    pub async fn open(
        receiver: Receiver,
        root: PathBuf,
    ) -> Result<Self, DriverError> {
        let driver = Driver::open(&receiver, root).await?;
        let status = if driver.has_unresolved_recovery() {
            RuntimeStatus::NeedsRecovery
        } else {
            RuntimeStatus::Ready
        };
        let now = Instant::now();
        Ok(Self {
            receiver,
            driver: Some(driver),
            projector: None,
            queue: VecDeque::new(),
            pending: None,
            status,
            next_poll: now,
            next_presence: now + Duration::from_secs(10),
            local_intent_pending: false,
        })
    }
    pub fn identity(&self) -> &super::ReceiverIdentity {
        self.receiver.identity()
    }
    pub fn status(&self) -> RuntimeStatus {
        self.status
    }
    pub fn revoke(&mut self, player: &mut PlayerDomainState) {
        self.receiver.revoke(player);
        if let Some(pending) = self.pending.take() {
            player.abandon_companion_control(pending.native_handle());
        }
        self.status = RuntimeStatus::Revoked;
    }
    pub fn local_intent(&mut self, player: &mut PlayerDomainState) {
        self.local_intent_pending = true;
        self.receiver.effect_fence().invalidate();
        player.invalidate_companion_execution();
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
        if self.status == RuntimeStatus::Revoked
            || self.receiver.check_current().is_err()
        {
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
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.authorize(received, projected).await;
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
        match message {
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
                    self.driver = Some(driver);
                    self.status = match self.receiver.check_current() {
                        Err(super::ReceiverRejection::Expired) => {
                            RuntimeStatus::Unavailable
                        }
                        _ => RuntimeStatus::Revoked,
                    };
                    return Task::none();
                }
                match outcome {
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
                    IoOutcome::Report(Ok(_)) | IoOutcome::Reconciled(Ok(_)) => {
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

#[cfg(test)]
mod tests;
