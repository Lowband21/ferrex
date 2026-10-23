//! Volatile controller wait, driven by the live process's monotonic clock.
//! Retry exhaustion does not end an accepted operation; its original deadline does.
use crate::wire::*;

const SECOND: u64 = 1_000_000;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntentWait {
    submitted_us: u64,
    deadline_us: u64,
    load: bool,
}
impl IntentWait {
    pub fn new(intent: &Intent, submitted_us: u64) -> Self {
        let load = matches!(intent, Intent::Play { .. } | Intent::Move { .. });
        Self {
            submitted_us,
            deadline_us: submitted_us
                .saturating_add(if load { 20 } else { 5 } * SECOND),
            load,
        }
    }
    /// Call only on an actual matching target Loading report, never on retry/Accepted.
    /// A report arriving after the deadline cannot revive a completed wait.
    pub fn loading(&mut self, now_us: u64) {
        if self.load && now_us < self.deadline_us {
            // A pushed Loading snapshot exposes progress, not every identical native
            // report. The controller uses the existing hard cap; the hub can fail
            // sooner when its rolling Loading deadline expires.
            self.deadline_us = self.submitted_us.saturating_add(45 * SECOND);
        }
    }
    pub fn expired(&self, now_us: u64) -> bool {
        now_us >= self.deadline_us
    }
    /// The caller atomically removes its outbox entry when this returns Some.
    /// Invoke from the local timer even with no link; publish the receipt on reconnect.
    /// Absence from the outbox must reject later callbacks, including after history eviction.
    pub fn consume(
        &self,
        state: &mut DeviceState,
        key: IntentKey,
        now_us: u64,
        status: Option<&Status>,
    ) -> Option<IntentOutcome> {
        self.consume_correlated(state, key, now_us, status, None)
    }
    /// Preserve the existing result's natural session while consuming its terminal.
    pub fn consume_correlated(
        &self,
        state: &mut DeviceState,
        key: IntentKey,
        now_us: u64,
        status: Option<&Status>,
        session: Option<SessionId>,
    ) -> Option<IntentOutcome> {
        let outcome = if self.expired(now_us) {
            IntentOutcome::Failed {
                reason: FailedReason::Timeout,
            }
        } else {
            match status? {
                Status::Done => IntentOutcome::Done,
                Status::Failed { reason } => IntentOutcome::Failed {
                    reason: reason.clone(),
                },
                _ => return None,
            }
        };
        state.remember(Remembered {
            intent: key,
            outcome: outcome.clone(),
            session: if outcome == IntentOutcome::Done {
                session
            } else {
                None
            },
        });
        Some(outcome)
    }
}

/// Record execution only after its actual native effect. Intermediate shared work
/// and an inapplicable ownership correction cannot complete a whole Move.
/// Existing controller-consumed receipts are immutable here.
pub fn remember_execution(
    state: &mut DeviceState,
    command: &Command,
    result: &CommandResult,
) {
    let Some(intent) = command.intent else {
        return;
    };
    if state
        .last_intents
        .iter()
        .any(|receipt| receipt.intent == intent)
    {
        return;
    }
    match &command.body {
        CommandBody::Load {
            start: Start::Prepare,
            ..
        }
        | CommandBody::Follow { .. }
        | CommandBody::Discard { .. } => return,
        CommandBody::Adopt {
            session,
            item,
            owner_rev,
        } if !state.session.as_ref().is_some_and(|s| {
            s.id == *session
                && s.item == *item
                && s.owner_rev == *owner_rev
                && s.role == Role::Leader
                && matches!(s.rendering, Rendering::Playing | Rendering::Paused)
        }) =>
        {
            return;
        }
        _ => {}
    }
    let session = if *result == CommandResult::Ok {
        match &command.body {
            CommandBody::Load { session, .. }
            | CommandBody::Adopt { session, .. }
            | CommandBody::Control { session, .. }
            | CommandBody::QueueNext { session, .. } => Some(*session),
            _ => None,
        }
    } else {
        None
    };
    state.remember(Remembered {
        intent,
        session,
        outcome: match result {
            CommandResult::Ok => IntentOutcome::Done,
            CommandResult::Err { detail } => IntentOutcome::Failed {
                reason: FailedReason::LoadFailed {
                    detail: detail.clone(),
                },
            },
        },
    });
}
