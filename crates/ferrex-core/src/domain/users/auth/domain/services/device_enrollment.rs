//! Enrollment never replaces an account PIN. Its challenge, attempt accounting,
//! device trust and recoverable outcome commit in one serialized account operation.
use super::{
    AuthenticationError, AuthenticationService, verify_device_signature,
};
use crate::{
    api::types::device_enrollment::*,
    domain::users::auth::{
        domain::{
            aggregates::{DeviceSession, UserAuthentication},
            services::{AuthEventContext, map_domain_events},
            value_objects::{PinPolicy, SessionScope},
        },
        infrastructure::repositories::{
            connection::{AuthConnection, AuthTransaction},
            device_enrollment_repository::{
                EnrollmentRepository, EnrollmentRow,
            },
        },
        policy::AuthSecuritySettings,
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{Duration, Utc};
use rand::{TryRngCore, rngs::OsRng};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum EnrollmentError {
    #[error("enrollment_invalid_request")]
    Invalid,
    #[error("enrollment_forbidden")]
    Forbidden,
    #[error("enrollment_not_found")]
    NotFound,
    #[error("enrollment_pin_state_changed")]
    PinStateChanged,
    #[error("enrollment_rate_limited")]
    Limited,
    #[error("enrollment_unavailable")]
    Unavailable,
}
impl From<anyhow::Error> for EnrollmentError {
    fn from(_: anyhow::Error) -> Self {
        Self::Unavailable
    }
}
impl From<AuthenticationError> for EnrollmentError {
    fn from(e: AuthenticationError) -> Self {
        match e {
            AuthenticationError::DatabaseError(_) => Self::Unavailable,
            _ => Self::Forbidden,
        }
    }
}
type Result<T> = std::result::Result<T, EnrollmentError>;
#[derive(Clone, Copy)]
pub struct EnrollmentActor {
    pub user_id: Uuid,
    pub session_id: Uuid,
}
async fn commit(tx: AuthTransaction) -> Result<()> {
    tx.lock()
        .await
        .take()
        .ok_or(EnrollmentError::Unavailable)?
        .commit()
        .await
        .map_err(anyhow::Error::from)?;
    Ok(())
}
fn operation(r: &EnrollmentRow) -> EnrollmentOperation {
    EnrollmentOperation {
        challenge_id: r.id,
        purpose: if r.purpose == "verify_existing" {
            EnrollmentPurpose::VerifyExisting
        } else {
            EnrollmentPurpose::CreateIfAbsent
        },
        state: if r.state == "pending" && r.expires_at <= Utc::now() {
            "expired".into()
        } else {
            r.state.clone()
        },
        expires_at: r.expires_at,
    }
}
impl AuthenticationService {
    async fn enrollment_actor(
        &self,
        a: EnrollmentActor,
        id: Uuid,
    ) -> Result<(UserAuthentication, DeviceSession)> {
        let user = self
            .user_repo
            .find_by_id(a.user_id)
            .await?
            .ok_or(EnrollmentError::Forbidden)?;
        let session = self
            .session_store
            .find_by_id(a.session_id)
            .await?
            .ok_or(EnrollmentError::Forbidden)?;
        if !user.is_active()
            || user.is_locked()
            || session.user_id != a.user_id
            || session.scope != SessionScope::Full
            || session.revoked
            || session.expires_at <= Utc::now()
            || session.device_session_id != Some(id)
        {
            return Err(EnrollmentError::Forbidden);
        }
        let device = self
            .session_repo
            .find_by_id(id)
            .await?
            .ok_or(EnrollmentError::Forbidden)?;
        if device.user_id() != a.user_id
            || device.is_revoked()
            || device.device_public_key().is_none()
            || device.device_key_alg() != Some("ed25519")
        {
            return Err(EnrollmentError::Forbidden);
        }
        Ok((user, device))
    }
    fn enrollment_status_value(
        a: EnrollmentActor,
        user: &UserAuthentication,
        device: &DeviceSession,
        server_id: Uuid,
        settings: &AuthSecuritySettings,
        row: Option<&EnrollmentRow>,
    ) -> EnrollmentStatus {
        let locked = device.locked_until().filter(|until| *until > Utc::now());
        let expired_lock = device.locked_until().is_some() && locked.is_none();
        EnrollmentStatus {
            server_id,
            user_id: a.user_id,
            session_id: a.session_id,
            device_id: device.id(),
            account_has_pin: user.has_user_pin(),
            trusted: device.is_trusted(),
            remaining_attempts: if locked.is_some() {
                0
            } else if expired_lock {
                settings.device_trust_policy.pin_max_attempts
            } else {
                settings
                    .device_trust_policy
                    .pin_max_attempts
                    .saturating_sub(device.failed_attempts())
            },
            locked_until: locked,
            pin_policy: settings.pin_policy.clone(),
            device_trust_policy: settings.device_trust_policy.clone(),
            operation: row.map(operation),
        }
    }
    async fn enrollment_begin(
        &self,
        a: EnrollmentActor,
    ) -> Result<(Self, EnrollmentRepository, AuthTransaction)> {
        if self.transaction_pool.is_none() {
            return Err(EnrollmentError::Unavailable);
        }
        let (service, tx) = self.begin_user_transaction(a.user_id).await?;
        let repo =
            EnrollmentRepository(AuthConnection::Transaction(tx.clone()));
        repo.lock_identity(a.user_id, a.session_id).await?;
        Ok((service, repo, tx))
    }
    pub async fn device_enrollment_status(
        &self,
        a: EnrollmentActor,
        query: EnrollmentQuery,
        settings: &AuthSecuritySettings,
    ) -> Result<EnrollmentStatus> {
        let (service, repo, tx) = self.enrollment_begin(a).await?;
        let (user, device) =
            service.enrollment_actor(a, query.device_id).await?;
        let server = repo.server_id().await?;
        let row = if let Some(id) = query.challenge_id {
            let r = repo.get(id).await?.ok_or(EnrollmentError::NotFound)?;
            Self::enrollment_bound(a, &device, server, &r)?;
            Some(r)
        } else {
            None
        };
        let result = Self::enrollment_status_value(
            a,
            &user,
            &device,
            server,
            settings,
            row.as_ref(),
        );
        commit(tx).await?;
        Ok(result)
    }
    fn enrollment_bound(
        a: EnrollmentActor,
        device: &DeviceSession,
        server: Uuid,
        r: &EnrollmentRow,
    ) -> Result<()> {
        if r.server_id != server
            || r.user_id != a.user_id
            || r.session_id != a.session_id
            || r.device_id != device.id()
            || device.device_public_key() != Some(r.public_key.as_str())
            || r.retained_until <= Utc::now()
        {
            return Err(EnrollmentError::NotFound);
        }
        Ok(())
    }
    pub async fn create_device_enrollment_challenge(
        &self,
        a: EnrollmentActor,
        request: EnrollmentChallengeRequest,
        settings: &AuthSecuritySettings,
    ) -> Result<EnrollmentChallenge> {
        let (service, repo, tx) = self.enrollment_begin(a).await?;
        let (user, device) =
            service.enrollment_actor(a, request.device_id).await?;
        if user.has_user_pin()
            != (request.purpose == EnrollmentPurpose::VerifyExisting)
        {
            return Err(EnrollmentError::PinStateChanged);
        }
        if !repo.available(a.user_id, Utc::now()).await? {
            return Err(EnrollmentError::Limited);
        }
        let server = repo.server_id().await?;
        let mut random = [0u8; 32];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| EnrollmentError::Unavailable)?;
        // Existing PIN signature transcript, with an opaque domain/identity-bound nonce.
        let mut nonce = b"Ferrex-device-enrollment-v1".to_vec();
        nonce.extend_from_slice(request.purpose.as_str().as_bytes());
        for id in [server, a.user_id, a.session_id, device.id()] {
            nonce.extend_from_slice(id.as_bytes());
        }
        nonce.extend_from_slice(&random);
        let now = Utc::now();
        let r = EnrollmentRow {
            id: Uuid::now_v7(),
            server_id: server,
            user_id: a.user_id,
            session_id: a.session_id,
            device_id: device.id(),
            public_key: device.device_public_key().unwrap().into(),
            purpose: request.purpose.as_str().into(),
            nonce,
            pin_version: user.pin_updated_at(),
            pin_salt: user.pin_client_salt().to_vec(),
            state: "pending".into(),
            expires_at: now + Duration::minutes(2),
            retained_until: now + Duration::days(1),
        };
        repo.insert(&r).await?;
        let result = EnrollmentChallenge {
            challenge_id: r.id,
            nonce: STANDARD.encode(&r.nonce),
            pin_salt: STANDARD.encode(&r.pin_salt),
            expires_at: r.expires_at,
            status: Self::enrollment_status_value(
                a,
                &user,
                &device,
                server,
                settings,
                Some(&r),
            ),
        };
        commit(tx).await?;
        Ok(result)
    }
    pub async fn enroll_device(
        &self,
        a: EnrollmentActor,
        request: EnrollmentRequest,
        settings: &AuthSecuritySettings,
    ) -> Result<EnrollmentStatus> {
        if request.client_proof.trim().is_empty()
            || request.client_proof.len() > 1024
            || request.device_signature.len() > 128
        {
            return Err(EnrollmentError::Invalid);
        }
        let (service, repo, tx) = self.enrollment_begin(a).await?;
        let (mut user, mut device) =
            service.enrollment_actor(a, request.device_id).await?;
        let server = repo.server_id().await?;
        let mut r = repo
            .get(request.challenge_id)
            .await?
            .ok_or(EnrollmentError::NotFound)?;
        Self::enrollment_bound(a, &device, server, &r)?;
        // A replay is a pure readback: no hashing, attempt charge or trust extension.
        if r.state == "pending" {
            let signature = STANDARD
                .decode(&request.device_signature)
                .unwrap_or_default();
            r.state = if r.expires_at <= Utc::now() {
                "expired"
            } else if !verify_device_signature(
                "ed25519",
                &r.public_key,
                r.id,
                &r.nonce,
                a.user_id,
                &signature,
            )
            .unwrap_or(false)
            {
                "proof_invalid"
            } else if r.pin_version != user.pin_updated_at()
                || r.pin_salt != user.pin_client_salt()
                || user.has_user_pin() != (r.purpose == "verify_existing")
            {
                "pin_state_changed"
            } else if device
                .ensure_pin_attempt_available(
                    settings.device_trust_policy.pin_max_attempts,
                )
                .is_err()
            {
                "locked"
            } else if r.purpose == "verify_existing"
                && !user
                    .verify_user_pin(&request.client_proof, &service.crypto)
                    .map_err(|_| EnrollmentError::Unavailable)?
            {
                device.register_pin_failure_with_lockout(
                    settings.device_trust_policy.pin_max_attempts,
                    Duration::minutes(i64::from(
                        settings.device_trust_policy.pin_lockout_minutes,
                    )),
                );
                if device.locked_until().is_some() {
                    "locked"
                } else {
                    "pin_invalid"
                }
            } else {
                if r.purpose == "create_if_absent" {
                    let p = &settings.pin_policy;
                    user.set_user_pin(
                        &request.client_proof,
                        &PinPolicy {
                            min_length: usize::from(p.min_length),
                            max_length: usize::from(p.max_length),
                            check_patterns: p.reject_repeated_digits,
                            max_consecutive: usize::from(
                                p.max_consecutive_identical,
                            ),
                            check_sequential: p.reject_sequential_digits,
                        },
                        &service.crypto,
                    )
                    .map_err(|_| EnrollmentError::Invalid)?;
                    service.user_repo.save(&user).await?;
                }
                device.mark_trusted_after_pin_setup_for(Duration::days(
                    i64::from(settings.device_trust_policy.trust_duration_days),
                ));
                "succeeded"
            }
            .into();
            let events = device.take_events();
            service.session_repo.save(&device).await?;
            if !events.is_empty() {
                let mut context = AuthEventContext::default();
                context.insert_metadata(
                    "operation",
                    serde_json::json!("device_enrollment"),
                );
                context
                    .insert_metadata("purpose", serde_json::json!(r.purpose));
                let events = map_domain_events(events, &context);
                service
                    .event_repo
                    .as_ref()
                    .ok_or(EnrollmentError::Unavailable)?
                    .record(events)
                    .await?;
            }
            repo.finish(r.id, &r.state).await?;
        }
        let result = Self::enrollment_status_value(
            a,
            &user,
            &device,
            server,
            settings,
            Some(&r),
        );
        commit(tx).await?;
        Ok(result)
    }
}
