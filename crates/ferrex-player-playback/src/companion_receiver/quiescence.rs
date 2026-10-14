//! Authority retirement drains the old executor without stopping local playback.
use super::{PlayerDomainState, ReceiverRejection};
use crate::contract::SessionGeneration;
use uuid::Uuid;

/// Actual session-object identity, independent of standard/ten-foot presentation.
/// It is neither an OS handle nor a wire authority claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeOwnerIdentity {
    pub(crate) id: Uuid,
    pub(crate) generation: SessionGeneration,
}
impl NativeOwnerIdentity {
    /// Process-local session-object identity. It conveys no service authority.
    pub fn instance_id(self) -> Uuid {
        self.id
    }
    pub fn generation(self) -> SessionGeneration {
        self.generation
    }
}
#[derive(Debug)]
pub struct PendingExecutorRetirement {
    pub(crate) owner: NativeOwnerIdentity,
    pub(crate) retirement: u64,
}
#[derive(Debug)]
pub struct NativeExecutorQuiescence {
    pub(crate) owner: NativeOwnerIdentity,
    pub(crate) retirement: u64,
}
impl NativeExecutorQuiescence {
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.owner
    }
    /// Local correlation only; this is not a durable dispatch barrier or a wire
    /// retirement proof. The feature must join its durable dispatcher separately.
    pub fn retirement_sequence(&self) -> u64 {
        self.retirement
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutorDrainFailure {
    NativeEventLoss,
    SeekCompletionLost,
}
#[derive(Debug)]
pub enum ExecutorRetirementReadback {
    Pending(PendingExecutorRetirement),
    Quiescent(NativeExecutorQuiescence),
    OwnerChanged,
    Unprovable(ExecutorDrainFailure),
}
impl PlayerDomainState {
    pub fn native_owner_identity(&self) -> Option<NativeOwnerIdentity> {
        self.video_opt
            .as_ref()
            .map(|session| session.native_owner_identity())
    }
    pub fn retire_companion_executor(
        &mut self,
    ) -> Result<PendingExecutorRetirement, ReceiverRejection> {
        self.invalidate_companion_execution();
        self.video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?
            .retire_companion_executor()
    }
    pub fn read_executor_retirement(
        &mut self,
        pending: PendingExecutorRetirement,
    ) -> ExecutorRetirementReadback {
        let Some(session) = self.video_opt.as_mut() else {
            return ExecutorRetirementReadback::OwnerChanged;
        };
        session.read_executor_retirement(pending)
    }
    /// Only the feature may reopen after its same-account/origin/device checks
    /// and factual new enrollment. Consuming a witness does not start playback.
    pub fn reopen_companion_executor(
        &mut self,
        witness: NativeExecutorQuiescence,
    ) -> bool {
        self.video_opt
            .as_mut()
            .is_some_and(|session| session.reopen_companion_executor(witness))
    }
}
