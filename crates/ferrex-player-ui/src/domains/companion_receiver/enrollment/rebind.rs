//! Same-owner Full-session C1 CAS. Original scopes and uncertain facts remain in
//! the same locked store; a native boundary is linear and never cold-restored.
use super::super::{
    ReceiverIdentity,
    driver::RetiredExecutor,
    journal::{ReenrollmentCas, ReenrollmentOrigin},
    projection::SnapshotProjector,
};
use super::*;
use ferrex_player_playback::{
    PlayerDomainState,
    companion_receiver::{
        IdleCompanionQuiescence, NativeExecutorQuiescence, NativeOwnerIdentity,
    },
};

#[derive(Debug)]
pub(crate) enum Boundary {
    Executor(RetiredExecutor),
    ClosedIdle {
        proof: RetiredExecutor,
        idle: IdleCompanionQuiescence,
    },
    NativeOnly(NativeExecutorQuiescence),
    Idle(IdleCompanionQuiescence),
}
impl Boundary {
    fn owner(&self) -> Option<NativeOwnerIdentity> {
        match self {
            Self::Executor(proof) => Some(proof.native_owner()),
            Self::ClosedIdle { proof, .. } => Some(proof.native_owner()),
            Self::NativeOnly(proof) => Some(proof.owner()),
            Self::Idle(_) => None,
        }
    }
    pub(crate) fn admits(&self, player: &PlayerDomainState) -> bool {
        match self {
            Self::Idle(proof) => player.admits_idle_reenrollment(proof),
            Self::ClosedIdle { proof, idle } => {
                proof.native_quiescence().worker_joined()
                    && player.admits_idle_reenrollment(idle)
            }
            _ => player.native_owner_identity() == self.owner(),
        }
    }
    fn reopen(self, player: &mut PlayerDomainState) -> bool {
        match self {
            Self::Executor(proof) => {
                player.reopen_companion_executor(proof.into_native_quiescence())
            }
            Self::NativeOnly(proof) => player.reopen_companion_executor(proof),
            Self::Idle(proof) => player.reopen_idle_companion_admission(proof),
            Self::ClosedIdle { idle, .. } => {
                player.reopen_idle_companion_admission(idle)
            }
        }
    }
}
#[derive(Debug)]
pub(crate) struct Attempt {
    original: Option<Driver>,
    durable: Snapshot,
    source: ReenrollmentOrigin,
    boundary: Option<Boundary>,
}
#[derive(Debug)]
pub(crate) struct Ready {
    receiver: Receiver,
    projector: SnapshotProjector,
}
#[derive(Debug)]
pub(crate) struct Completed {
    pub attempt: Attempt,
    pub result: Result<Ready, DriverError>,
}
impl Attempt {
    pub(crate) fn new(
        driver: Driver,
        original: &ReceiverIdentity,
        boundary: Boundary,
    ) -> Result<Self, (Driver, Boundary, DriverError)> {
        if driver.snapshot().scope != Scope::from(original)
            || (!matches!(
                &boundary,
                Boundary::Executor(_) | Boundary::ClosedIdle { .. }
            ) && !driver.has_no_original_executor())
        {
            return Err((driver, boundary, DriverError::RecoveryRequired));
        }
        let owner = boundary.owner();
        let source = ReenrollmentOrigin {
            original: driver.snapshot().scope.clone(),
            client_device_id: original.client_device_id,
            native_owner_id: owner.map(|owner| owner.instance_id()),
            local_generation: owner.map(|owner| owner.generation().get()),
            cas: None,
        };
        let durable = driver.snapshot().clone();
        Ok(Self {
            original: Some(driver),
            durable,
            source,
            boundary: Some(boundary),
        })
    }
    pub(crate) fn admits(&self, player: &PlayerDomainState) -> bool {
        self.boundary
            .as_ref()
            .is_some_and(|boundary| boundary.admits(player))
    }
    pub(crate) async fn run(mut self, current: CompanionSession) -> Completed {
        let result = self.read_and_register(current).await;
        Completed {
            attempt: self,
            result,
        }
    }
    async fn read_and_register(
        &mut self,
        session: CompanionSession,
    ) -> Result<Ready, DriverError> {
        let actual = session.identity();
        let old = &self.source.original;
        if actual.origin != old.origin
            || actual.account_id != old.account_id
            || actual.device_session_id != old.device_session_id
            || actual.auth_session_id == old.auth_session_id
        {
            return Err(DriverError::Fenced);
        }
        session.check_current().map_err(DriverError::Transport)?;
        let started = Instant::now();
        let capabilities = session
            .capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        let native = session
            .native_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.version != 1
            || !capabilities.target_presence
            || native.schema_version != 1
            || native.server_id != old.server_id
        {
            return Err(DriverError::Fenced);
        }
        let current = session
            .current_receiver()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if current.as_ref().is_some_and(|presence| {
            presence.device_session_id != actual.device_session_id
                || presence.client_device_id != self.source.client_device_id
                || presence.platform != ReceiverPlatform::Iced
        }) {
            return Err(DriverError::Fenced);
        }
        let journal = self
            .original
            .as_ref()
            .ok_or(DriverError::Unavailable)?
            .enrollment_journal();
        if self.durable.scope == self.source.original
            || self.durable.scope.auth_session_id != actual.auth_session_id
        {
            self.durable = journal
                .reenrollment_scope(
                    self.durable.version,
                    Scope {
                        origin: actual.origin.clone(),
                        server_id: native.server_id,
                        account_id: actual.account_id,
                        auth_session_id: actual.auth_session_id,
                        device_session_id: actual.device_session_id,
                        incarnation: None,
                    },
                    self.source.clone(),
                )
                .await?;
        }
        let presence = if let Some(bound) = self.durable.scope.incarnation {
            current
                .filter(|presence| {
                    presence.incarnation == bound
                        && presence.state == PresenceState::Fresh
                })
                .ok_or(DriverError::RecoveryRequired)?
        } else {
            self.prepare_replacement(
                &session,
                current,
                capabilities.server_time,
            )
            .await?
        };
        session.check_current().map_err(DriverError::Transport)?;
        let mut receiver = Receiver::from_presence(
            session,
            native.server_id,
            presence.clone(),
            capabilities.server_time,
            started,
        )
        .map_err(|_| DriverError::Unavailable)?;
        if self.durable.scope.incarnation.is_none() {
            self.durable = self
                .original
                .as_ref()
                .unwrap()
                .enrollment_journal()
                .bind_receiver(self.durable.version, presence)
                .await?;
        }
        let ack = self.bootstrap(&mut receiver).await?;
        let projector = SnapshotProjector::new(&receiver, &ack)?;
        Ok(Ready {
            receiver,
            projector,
        })
    }
    async fn prepare_replacement(
        &mut self,
        session: &CompanionSession,
        current: Option<ferrex_core::api::types::companion::ReceiverPresence>,
        issued_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<ferrex_core::api::types::companion::ReceiverPresence, DriverError>
    {
        let journal = self
            .original
            .as_ref()
            .ok_or(DriverError::Unavailable)?
            .enrollment_journal();
        if let Some(saved) = self
            .durable
            .registration
            .as_ref()
            .filter(|saved| saved.no_effect.is_none())
        {
            let request_id = saved.request_id;
            if saved.dispatched {
                let presence = session
                    .registration(request_id)
                    .map_err(DriverError::Transport)?
                    .send()
                    .await
                    .map_err(DriverError::Transport)?;
                write(
                    journal,
                    &mut self.durable,
                    Transition::Registered(presence.clone()),
                )
                .await?;
                return Ok(presence);
            }
            let request: RegisterReceiver =
                serde_json::from_slice(&saved.bytes)
                    .map_err(|_| DriverError::Invalid)?;
            let prepared =
                session.register(&request).map_err(DriverError::Transport)?;
            if prepared.body() != Some(saved.bytes.as_slice()) {
                return Err(DriverError::Invalid);
            }
            write(
                journal,
                &mut self.durable,
                Transition::RegistrationDispatched(request_id),
            )
            .await?;
            let presence = send_registration(
                journal,
                &mut self.durable,
                request_id,
                prepared,
            )
            .await?;
            write(
                journal,
                &mut self.durable,
                Transition::Registered(presence.clone()),
            )
            .await?;
            return Ok(presence);
        }
        // An uncorrelated fresh incarnation belongs to another current runtime;
        // a replacement nonce must not take it over to escape uncertainty.
        if current
            .as_ref()
            .is_some_and(|presence| presence.state == PresenceState::Fresh)
        {
            return Err(DriverError::RecoveryRequired);
        }
        let expected = current.as_ref().map(|presence| presence.incarnation);
        write(
            journal,
            &mut self.durable,
            Transition::ReenrollmentCas(ReenrollmentCas {
                incarnation: expected,
            }),
        )
        .await?;
        let request = RegisterReceiver {
            request_id: Uuid::now_v7(),
            issued_at,
            expected_incarnation: expected,
            platform: ReceiverPlatform::Iced,
            protocol_version: 1,
            supported_actions: vec![],
        };
        let prepared =
            session.register(&request).map_err(DriverError::Transport)?;
        write(
            journal,
            &mut self.durable,
            Transition::RegistrationPrepared {
                request_id: request.request_id,
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
        )
        .await?;
        write(
            journal,
            &mut self.durable,
            Transition::RegistrationDispatched(request.request_id),
        )
        .await?;
        let presence = send_registration(
            journal,
            &mut self.durable,
            request.request_id,
            prepared,
        )
        .await?;
        write(
            journal,
            &mut self.durable,
            Transition::Registered(presence.clone()),
        )
        .await?;
        Ok(presence)
    }
    pub(crate) fn finish(
        mut self,
        ready: Ready,
        player: &mut PlayerDomainState,
    ) -> Result<(Receiver, Driver, SnapshotProjector), (Self, DriverError)>
    {
        if ready.receiver.check_current().is_err() || !self.admits(player) {
            return Err((self, DriverError::Fenced));
        }
        let boundary = self.boundary.take().unwrap();
        if !boundary.reopen(player) {
            return Err((self, DriverError::Fenced));
        }
        let original = self.original.take().unwrap();
        match original.rebound(&ready.receiver, self.durable.clone()) {
            Ok(driver) => Ok((ready.receiver, driver, ready.projector)),
            Err((original, error)) => {
                self.original = Some(original);
                Err((self, error))
            }
        }
    }
    pub(crate) fn endpoint_drain_classification(
        &self,
    ) -> super::super::runtime::DrainClassification {
        use super::super::runtime::DrainClassification;
        let Some(original) = self.original.as_ref() else {
            return DrainClassification::Pending;
        };
        if matches!(self.boundary.as_ref(),Some(Boundary::Executor(proof)) if proof.scope()==&original.snapshot().scope)
        {
            DrainClassification::ExecutorDrained
        } else if original.no_executor_joined() {
            DrainClassification::NoExecutorJoined
        } else {
            DrainClassification::Refused
        }
    }
    async fn bootstrap(
        &mut self,
        receiver: &mut Receiver,
    ) -> Result<super::super::driver::AcknowledgedEpoch, DriverError> {
        use super::super::journal::EnrollmentSeed;
        use std::time::Duration;
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        let started = Instant::now();
        let identity = receiver.identity();
        let local_gate = receiver.effect_fence.local_gate();
        let enrollment = receiver
            .session
            .connected_enrollment(identity.incarnation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        receiver.effect_fence.check(identity.run_id, local_gate)?;
        if enrollment.version != 1
            || enrollment.receiver.incarnation != identity.incarnation
            || enrollment.receiver.device_session_id
                != identity.credentials.device_session_id
            || enrollment.receiver.client_device_id != identity.client_device_id
            || enrollment.receiver.platform != ReceiverPlatform::Iced
            || enrollment.receiver.state != PresenceState::Fresh
        {
            return Err(DriverError::Invalid);
        }
        let lease = enrollment
            .receiver
            .expires_at
            .signed_duration_since(enrollment.server_time)
            .to_std()
            .map_err(|_| DriverError::Expired)?
            .min(Duration::from_secs(30));
        let deadline =
            started.checked_add(lease).ok_or(DriverError::Expired)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        write(
            self.original.as_ref().unwrap().enrollment_journal(),
            &mut self.durable,
            Transition::Enrolled(EnrollmentSeed {
                control_epoch: enrollment.control_epoch,
                local_sequence: enrollment.local_sequence,
                snapshot_sequence: enrollment.snapshot_sequence,
            }),
        )
        .await?;
        receiver.check_current().map_err(|_| DriverError::Fenced)?;
        receiver.effect_fence.check(identity.run_id, local_gate)?;
        let ack = super::super::driver::AcknowledgedEpoch {
            run: identity.run_id,
            incarnation: identity.incarnation,
            epoch: enrollment.control_epoch,
            local_gate,
            snapshot_sequence: enrollment.snapshot_sequence,
        };
        receiver.lease_deadline = deadline;
        receiver.clock_server = enrollment.server_time;
        receiver.clock_started = started;
        Ok(ack)
    }
}
