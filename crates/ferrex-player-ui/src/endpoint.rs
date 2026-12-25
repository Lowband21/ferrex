//! Lifetime data for the single application endpoint coordinator.
//! UI emits Select; only ordinary app bootstrap may replace services.
//!
//! **One fence (D6).** Messages are fenced by the connection lifecycle's
//! epoch, the session fence: [`fence`] stamps a task's outputs with it and
//! [`admit`] drops an output stamped with another. Replacing the server
//! services always reports `ServerChosen`, which starts a new epoch, so the
//! replaced State's outputs are dropped. Only the server console sorts out
//! by itself which answers are its own (`domains::console`).
use crate::{common::messages::DomainMessage, domains::console, state::State};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Message {
    Select(String),
    SelectForPicker {
        destination: String,
        picker: u64,
        request: Uuid,
    },
    /// Rebuild a direct route after credential teardown. Only the current
    /// profile is retained; old local capabilities never become a new login.
    RestartCurrent,
    /// The drain may have progressed; fenced by the epoch it was sent under.
    DrainProgress,
}

/// The receiver classifies its original owner/Driver; a status never grants a
/// native witness or service authority to the endpoint coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStatus {
    Pending,
    ExecutorDrained,
    NoExecutorJoined,
    Refused,
}

#[derive(Debug)]
pub struct PendingSelection {
    pub destination: String,
    pub restore_session: bool,
    pub original_endpoint: String,
    pub original_account: Option<Uuid>,
}

/// Retired state is an inactive recovery capsule, never subscribed or updated.
/// Keep original pending bodies/UUIDs and durable store handles; do not replay.
pub struct Recovery {
    pub endpoint: String,
    pub account: Option<Uuid>,
    state: Box<State>,
}
impl std::fmt::Debug for Recovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recovery")
            .field("endpoint", &self.endpoint)
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}
impl Recovery {
    pub fn retained_state(&self) -> &State {
        &self.state
    }
}

#[derive(Debug, Default)]
pub struct Lifetime {
    pub error: Option<String>,
    retirement: Option<Shared<BoxFuture<'static, ()>>>,
    pending_selection: Option<PendingSelection>,
    recoveries: Vec<Recovery>,
}
impl Lifetime {
    /// A server change is draining the current services: from `Select`
    /// until the replacement services are in place.
    pub fn draining(&self) -> bool {
        self.pending_selection.is_some()
    }

    pub fn pending_selection(&self) -> Option<&PendingSelection> {
        self.pending_selection.as_ref()
    }

    pub fn stage_selection(&mut self, selection: PendingSelection) {
        self.pending_selection = Some(selection);
        self.error = None;
    }

    /// Coalescing does not replace the original scope, player or auth barrier.
    pub fn retarget_selection(&mut self, destination: String) {
        if let Some(selection) = self.pending_selection.as_mut() {
            selection.destination = destination;
            selection.restore_session = true;
            self.error = None;
        }
    }

    pub fn take_pending_selection(&mut self) -> Option<PendingSelection> {
        self.pending_selection.take()
    }

    /// A later selection must also drive this same shared publication barrier
    /// if its predecessor's Task is dropped or stops being polled.
    pub fn retirement_barrier(&self) -> Option<Shared<BoxFuture<'static, ()>>> {
        self.retirement.clone()
    }

    /// All outstanding publications belong to one serial retirement chain.
    /// Every replacement polls the shared predecessor itself, even if an old
    /// scoped output is dropped or its original task stops being polled.
    pub fn chain_retirement(
        &mut self,
        next: BoxFuture<'static, ()>,
    ) -> Shared<BoxFuture<'static, ()>> {
        let previous = self.retirement.clone();
        let retirement = async move {
            if let Some(previous) = previous {
                previous.await;
            }
            next.await;
        }
        .boxed()
        .shared();
        self.retirement = Some(retirement.clone());
        retirement
    }

    pub fn retirement_complete(&self) -> bool {
        self.retirement
            .as_ref()
            .is_some_and(|barrier| barrier.peek().is_some())
    }

    pub fn finish_retirement(&mut self) {
        self.retirement = None;
    }

    pub fn retained_count(&self) -> usize {
        self.recoveries.len()
    }
    pub fn retain(
        &mut self,
        endpoint: String,
        account: Option<Uuid>,
        state: State,
    ) {
        self.recoveries.push(Recovery {
            endpoint,
            account,
            state: Box::new(state),
        });
    }
    /// Presentation callers must supply the currently authenticated identity.
    /// The capsule grants no old API authority and is for explicit readback only.
    pub fn recoveries<'a>(
        &'a self,
        endpoint: &'a str,
        account: Uuid,
    ) -> impl Iterator<Item = &'a Recovery> + 'a {
        self.recoveries.iter().filter(move |r| {
            r.endpoint == endpoint && r.account == Some(account)
        })
    }
}

/// Existing local presentation teardown, called only after the original
/// receiver/Driver has joined. Receiver revocation is a separate earlier hook.
/// An endpoint change is not a successful channel Exit or watch receipt.
pub fn close_local_presentations(state: &mut State) -> Task<DomainMessage> {
    let overlay =
        crate::domains::ui::windows::controller::dismiss_player_overlay(state)
            .task;
    let search =
        crate::domains::ui::windows::controller::close_search(state).task;
    ferrex_player_playback::video::close_video(&mut state.domains.player.state);
    state.domains.player.state.reset();
    Task::batch([overlay, search])
}

/// Stamp a task's outputs with the epoch they belong to. An answer to the
/// server console goes without: it is still the right one when the account
/// sees other libraries, and nothing else would tell the console.
pub fn fence(task: Task<DomainMessage>, epoch: u64) -> Task<DomainMessage> {
    task.map(move |message| match message {
        DomainMessage::Console(console::Message::Answer { .. }) => message,
        message => DomainMessage::EndpointScoped {
            epoch,
            message: Box::new(message),
        },
    })
}

/// Reject old boot/auth/read/focus/window completions before any root reducer.
pub fn admit(mut message: DomainMessage, epoch: u64) -> Option<DomainMessage> {
    while let DomainMessage::EndpointScoped {
        epoch: owner,
        message: inner,
    } = message
    {
        if owner != epoch {
            return None;
        }
        message = *inner;
    }
    Some(message)
}

/// [`admit`] for a message the caller only inspects.
pub fn admitted(
    mut message: &DomainMessage,
    epoch: u64,
) -> Option<&DomainMessage> {
    while let DomainMessage::EndpointScoped {
        epoch: owner,
        message: inner,
    } = message
    {
        if *owner != epoch {
            return None;
        }
        message = inner;
    }
    Some(message)
}
