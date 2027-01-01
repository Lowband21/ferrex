//! Registration, factual native publication, then predecessor retirement.
//! A first snapshot is a prerequisite of closure, never its consequence.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessRecoveryNotice {
    WaitingForState,
    Retrying,
    NeedsIdle,
    ClosureBlocked,
    ConnectionUnavailable,
    Recovered,
}
impl ProcessRecoveryNotice {
    /// Only clear the warning this receiver actually displayed. A recovery
    /// acknowledgement cannot dismiss a later error from another owner.
    pub fn apply(
        self,
        displayed: &mut Option<&'static str>,
        error: &mut Option<String>,
    ) {
        if let Some(message) = self.message() {
            if error.is_none() || error.as_deref() == *displayed {
                *error = Some(message.into());
                *displayed = Some(message);
            }
        } else if self == Self::Recovered
            && let Some(message) = displayed.take()
            && error.as_deref() == Some(message)
        {
            *error = None;
        }
    }
    pub fn message(self) -> Option<&'static str> {
        Some(match self {
            // A scheduled registration or state publication needs no input.
            // It also cannot confirm an earlier session has closed.
            Self::WaitingForState | Self::Retrying => return None,
            Self::NeedsIdle => {
                "Stop playback on this desktop to finish recovering its previous session. Then select this desktop again on your phone."
            }
            Self::ClosureBlocked => {
                "The previous desktop session has not been confirmed closed. Close any other Ferrex desktop instance; recovery will retry automatically."
            }
            Self::ConnectionUnavailable => {
                "This desktop could not reconnect remote playback. Check its server connection; recovery will retry automatically."
            }
            Self::Recovered => return None,
        })
    }
}
impl Runtime {
    pub fn take_process_recovery_notice(
        &mut self,
    ) -> Option<ProcessRecoveryNotice> {
        self.process_notice.take()
    }
    pub(super) fn note_process_failure(&mut self, error: &DriverError) {
        use ferrex_player_api::companion::Failure;
        self.process_notice = Some(match error {
            DriverError::Transport(error) => match error.code.as_deref() {
                Some("receiver_state_unavailable" | "context_changed") => {
                    ProcessRecoveryNotice::WaitingForState
                }
                Some(
                    "positive_executor_closure_required"
                    | "executor_closure_changed",
                ) => ProcessRecoveryNotice::ClosureBlocked,
                _ if matches!(
                    error.failure,
                    Failure::Transport | Failure::Unavailable
                ) || matches!(
                    error.status,
                    Some(408 | 425 | 429 | 500..=599)
                ) =>
                {
                    ProcessRecoveryNotice::Retrying
                }
                _ => ProcessRecoveryNotice::ConnectionUnavailable,
            },
            _ => ProcessRecoveryNotice::ClosureBlocked,
        });
    }
    pub(super) fn tick_process_bootstrap(
        &mut self,
        mut driver: Driver,
        player: &mut PlayerDomainState,
        context: Option<PlaybackContext>,
    ) -> Task<Message> {
        if self.local_intent_pending {
            self.local_intent_pending = false;
            self.bootstrap_idle_gate = None;
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.rotate_local_control().await;
                (driver, IoOutcome::Epoch(result))
            });
        }
        if !self.process_registered {
            // Registration's retry delay does not disable local playback or
            // its factual publication. No remote execution enters this branch.
            self.bootstrap_idle_gate = None;
        } else if !self.process_ready
            && self.bootstrap_idle_gate
                == Some(self.receiver.effect_fence().local_gate())
            && context.is_none()
            && self.idle_allocation.as_ref().is_some_and(|allocation| {
                player.read_empty_companion_runtime(allocation).is_ok()
            })
            && Instant::now() >= self.next_process_registration
        {
            self.next_process_registration =
                Instant::now() + Duration::from_secs(5);
            let run = self.identity().run_id;
            return task(run, async move {
                let result = driver.recover_reliable_process().await;
                (driver, IoOutcome::ProcessReady(result))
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
        match projected {
            Ok(projected) => self.publish_bootstrap(
                driver,
                projected.snapshot().clone(),
                false,
            ),
            Err(DriverError::EpochSynchronizationRequired) => {
                self.bootstrap_idle_gate = None;
                let run = self.identity().run_id;
                task(run, async move {
                    let result = driver.rotate_local_control().await;
                    (driver, IoOutcome::Epoch(result))
                })
            }
            Err(_) => {
                self.driver = Some(driver);
                Task::none()
            }
        }
    }
    pub(super) fn publish_bootstrap(
        &mut self,
        mut driver: Driver,
        snapshot: ReceiverSnapshot,
        idle: bool,
    ) -> Task<Message> {
        if Instant::now() < self.next_poll {
            self.driver = Some(driver);
            return Task::none();
        }
        self.next_poll = Instant::now() + Duration::from_secs(1);
        let gate = self.receiver.effect_fence().local_gate();
        let run = self.identity().run_id;
        task(run, async move {
            let result = driver.publish(&snapshot).await;
            (driver, IoOutcome::BootstrapPublished { gate, idle, result })
        })
    }
}
