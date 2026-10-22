//! One retained receiver per application, independent of standard/ten-foot view.
//! Actual C1 enrollment and factual scope capture share one durable worker.
//! Native execution uses only the service-owned connected-playback contracts.
use ferrex_core::api::types::companion::{PresenceState, ReceiverPlatform};
use ferrex_player_api::companion::{CompanionIdentity, CompanionSession};
use ferrex_player_playback::{
    PlayerDomainState,
    companion_receiver::{ReceiverReadback, ReceiverRejection},
};
use std::time::{Duration, Instant};
use uuid::Uuid;
pub mod driver;
mod enrollment;
pub mod journal;
mod observation_order;
pub(crate) mod process_lifetime;
pub mod projection;
pub mod runtime;
pub mod shell;
mod storage;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiverIdentity {
    pub credentials: CompanionIdentity,
    pub server_id: Uuid,
    pub client_device_id: Uuid,
    pub incarnation: Uuid,
    /// Local callback correlation. View/mode changes preserve this value.
    pub run_id: Uuid,
}

#[derive(Debug)]
pub struct Receiver {
    session: CompanionSession,
    identity: ReceiverIdentity,
    lease_deadline: Instant,
    revoked: bool,
    effect_fence: driver::EffectFence,
    clock_server: chrono::DateTime<chrono::Utc>,
    clock_started: Instant,
}

impl Receiver {
    pub(super) fn from_presence(
        session: CompanionSession,
        server_id: Uuid,
        presence: ferrex_core::api::types::companion::ReceiverPresence,
        server_time: chrono::DateTime<chrono::Utc>,
        started: Instant,
    ) -> Result<Self, ReceiverRejection> {
        if server_id.is_nil()
            || presence.platform != ReceiverPlatform::Iced
            || presence.state != PresenceState::Fresh
            || presence.device_session_id
                != session.identity().device_session_id
            || presence.incarnation.is_nil()
            || presence.client_device_id.is_nil()
        {
            return Err(ReceiverRejection::Unavailable);
        }
        session
            .check_current()
            .map_err(|_| ReceiverRejection::BindingChanged)?;
        let lease = presence
            .expires_at
            .signed_duration_since(server_time)
            .to_std()
            .map_err(|_| ReceiverRejection::Expired)?
            .min(Duration::from_secs(30));
        let lease_deadline = started
            .checked_add(lease)
            .ok_or(ReceiverRejection::Expired)?;
        if Instant::now() >= lease_deadline {
            return Err(ReceiverRejection::Expired);
        }
        let identity = ReceiverIdentity {
            credentials: session.identity().clone(),
            server_id,
            client_device_id: presence.client_device_id,
            incarnation: presence.incarnation,
            run_id: Uuid::new_v4(),
        };
        let effect_fence = driver::EffectFence::new(identity.run_id);
        Ok(Self {
            session,
            identity,
            lease_deadline,
            revoked: false,
            effect_fence,
            clock_server: server_time,
            clock_started: started,
        })
    }
    /// Capture only an already-enrolled, fresh Iced presence under the same
    /// credential publication. No registration, grant, effect or automatic retry.
    pub async fn capture(
        session: CompanionSession,
    ) -> Result<Self, ReceiverRejection> {
        let started = Instant::now();
        let capabilities = session
            .capabilities()
            .map_err(|_| ReceiverRejection::Unavailable)?
            .send()
            .await
            .map_err(|_| ReceiverRejection::Unavailable)?;
        let native = session
            .native_capabilities()
            .map_err(|_| ReceiverRejection::Unavailable)?
            .send()
            .await
            .map_err(|_| ReceiverRejection::Unavailable)?;
        let presence = session
            .current_receiver()
            .map_err(|_| ReceiverRejection::Unavailable)?
            .send()
            .await
            .map_err(|_| ReceiverRejection::Unavailable)?
            .ok_or(ReceiverRejection::Unavailable)?;
        session
            .check_current()
            .map_err(|_| ReceiverRejection::BindingChanged)?;
        if capabilities.version != 1
            || !capabilities.target_presence
            || native.schema_version != 1
            || native.server_id.is_nil()
            || presence.platform != ReceiverPlatform::Iced
            || presence.state != PresenceState::Fresh
            || presence.device_session_id
                != session.identity().device_session_id
            || presence.incarnation.is_nil()
            || presence.client_device_id.is_nil()
        {
            return Err(ReceiverRejection::Unavailable);
        }
        let lease = presence
            .expires_at
            .signed_duration_since(capabilities.server_time)
            .to_std()
            .map_err(|_| ReceiverRejection::Expired)?
            .min(Duration::from_secs(30));
        // Count from the first request, not from its delayed completion.
        let lease_deadline = started
            .checked_add(lease)
            .ok_or(ReceiverRejection::Expired)?;
        if Instant::now() >= lease_deadline {
            return Err(ReceiverRejection::Expired);
        }
        let identity = ReceiverIdentity {
            credentials: session.identity().clone(),
            server_id: native.server_id,
            client_device_id: presence.client_device_id,
            incarnation: presence.incarnation,
            run_id: Uuid::new_v4(),
        };
        let effect_fence = driver::EffectFence::new(identity.run_id);
        Ok(Self {
            session,
            identity,
            lease_deadline,
            revoked: false,
            effect_fence,
            clock_server: capabilities.server_time,
            clock_started: started,
        })
    }

    pub fn identity(&self) -> &ReceiverIdentity {
        &self.identity
    }

    pub fn check_current(&self) -> Result<(), ReceiverRejection> {
        if self.revoked {
            return Err(ReceiverRejection::BindingChanged);
        }
        self.session
            .check_current()
            .map_err(|_| ReceiverRejection::BindingChanged)?;
        if Instant::now() >= self.lease_deadline {
            return Err(ReceiverRejection::Expired);
        }
        Ok(())
    }

    pub fn readback(
        &self,
        playback: &mut PlayerDomainState,
    ) -> Result<ReceiverReadback, ReceiverRejection> {
        self.check_current()?;
        let readback = playback.companion_readback()?;
        self.check_current()?;
        Ok(readback)
    }

    /// Call synchronously at logout/server replacement, before queued IO.
    /// A failed logout cannot silently rearm this object.
    pub fn revoke(&mut self, playback: &mut PlayerDomainState) {
        self.revoked = true;
        self.effect_fence.revoke();
        playback.invalidate_companion_execution();
    }

    pub fn effect_fence(&self) -> driver::EffectFence {
        self.effect_fence.clone()
    }
    pub fn accept_presence(
        &mut self,
        lease: driver::PresenceLease,
    ) -> Result<(), ReceiverRejection> {
        if self.revoked
            || lease.run != self.identity.run_id
            || lease.incarnation != self.identity.incarnation
            || Instant::now() >= lease.deadline
        {
            return Err(ReceiverRejection::BindingChanged);
        }
        self.session
            .check_current()
            .map_err(|_| ReceiverRejection::BindingChanged)?;
        self.lease_deadline = lease.deadline;
        Ok(())
    }
}
