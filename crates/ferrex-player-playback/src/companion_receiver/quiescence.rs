//! Authority retirement drains the old executor without stopping local playback.
use super::{PlayerDomainState, ReceiverRejection};
use crate::contract::SessionGeneration;
use uuid::Uuid;
/// No native executor existed at this boundary. This is not the service's
/// original-executor witness and supplies no fabricated UUID/barrier/generation.
#[derive(Debug)]
pub struct IdleCompanionQuiescence {
    id: Uuid,
    epoch: u64,
    attempt: u64,
}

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
    pub(crate) worker_joined: bool,
}
impl NativeExecutorQuiescence {
    /// Terminal closure after the existing worker joined. It cannot reopen a
    /// session or authorize any effect.
    pub fn worker_joined(&self) -> bool {
        self.worker_joined
    }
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
    pub fn quiesce_idle_companion_admission(
        &mut self,
    ) -> Result<IdleCompanionQuiescence, ReceiverRejection> {
        if !self.is_companion_empty()
            || self.companion_idle_retirement.is_some()
            || self.companion_epoch == 0
        {
            return Err(ReceiverRejection::Unavailable);
        }
        self.invalidate_companion_execution();
        let id = Uuid::new_v4();
        self.companion_idle_retirement = Some(id);
        Ok(IdleCompanionQuiescence {
            id,
            epoch: self.companion_epoch,
            attempt: self.playback_attempt,
        })
    }
    pub fn admits_idle_reenrollment(
        &self,
        witness: &IdleCompanionQuiescence,
    ) -> bool {
        self.is_companion_empty()
            && self.companion_idle_retirement == Some(witness.id)
            && self.companion_epoch == witness.epoch
            && self.playback_attempt == witness.attempt
    }
    pub fn reopen_idle_companion_admission(
        &mut self,
        witness: IdleCompanionQuiescence,
    ) -> bool {
        if !self.admits_idle_reenrollment(&witness) {
            return false;
        }
        self.companion_idle_retirement = None;
        self.invalidate_companion_execution();
        true
    }
    fn is_companion_empty(&self) -> bool {
        self.video_opt.is_none()
            && self.current_media.is_none()
            && self.current_media_id.is_none()
            && self.current_url.is_none()
            && self.current_source.is_none()
            && self.pending_source_attempt.is_none()
            && self.pending_identified_playback.is_none()
            && self.identified_playback.is_none()
            && self.pending_channel_ticket.is_none()
            && !self.is_resolving_stream_url
    }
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
