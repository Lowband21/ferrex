//! A normal local reset can drop a receiver-owned session. Only the existing
//! worker's successful shutdown/join completes this terminal witness.
use super::{NativeExecutorQuiescence, NativeOwnerIdentity, PlayerDomainState};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Debug, Default, Clone)]
pub(crate) struct WorkerJoins(Arc<Mutex<VecDeque<NativeExecutorQuiescence>>>);
#[derive(Debug)]
pub(crate) struct WorkerJoinObserver {
    owner: NativeOwnerIdentity,
    joins: WorkerJoins,
}
impl WorkerJoinObserver {
    pub(crate) fn complete(self) {
        let Ok(mut joins) = self.joins.0.lock() else {
            return;
        };
        // Never evict an original closure to admit a newer one.
        if joins.len() < 256 && !joins.iter().any(|p| p.owner == self.owner) {
            joins.push_back(NativeExecutorQuiescence {
                owner: self.owner,
                retirement: 0,
                worker_joined: true,
            });
        }
    }
}
impl PlayerDomainState {
    /// The feature names its one genuinely owned executor after its Driver
    /// returns. Discard notices for sessions that it never owned or has already
    /// closed and archived; those cannot retire the current dispatcher.
    pub fn retain_companion_worker_join(
        &mut self,
        owner: Option<NativeOwnerIdentity>,
    ) {
        if let Ok(mut joins) = self.companion_worker_joins.0.lock() {
            joins.retain(|p| Some(p.owner) == owner);
        }
    }
    /// Install before handing this actual session to the receiver driver. A
    /// later local Stop/reset uses the same adapter and worker shutdown path.
    pub fn observe_companion_worker_join(&mut self) {
        let Some(session) = self.video_opt.as_mut() else {
            return;
        };
        session.observe_companion_worker_join(WorkerJoinObserver {
            owner: session.native_owner_identity(),
            joins: self.companion_worker_joins.clone(),
        });
    }
    pub fn take_companion_worker_join(
        &mut self,
        owner: NativeOwnerIdentity,
    ) -> Option<NativeExecutorQuiescence> {
        let mut joins = self.companion_worker_joins.0.lock().ok()?;
        let index = joins.iter().position(|p| p.owner == owner)?;
        joins.remove(index)
    }
}
