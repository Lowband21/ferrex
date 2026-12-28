#[path = "playback_credential.rs"]
mod playback_credential;
pub use playback_credential::PlaybackCredential;
#[cfg(feature = "database")]
#[path = "device_enrollment.rs"]
mod device_enrollment;
#[cfg(feature = "database")]
#[path = "device_management.rs"]
mod device_management;
#[cfg(feature = "database")]
pub use device_enrollment::{EnrollmentActor, EnrollmentError};
#[cfg(feature = "database")]
pub use device_management::DeviceAccessChange;
#[cfg(feature = "database")]
#[path = "tv_authorization.rs"]
mod tv_authorization;
#[cfg(feature = "database")]
pub use tv_authorization::{TvActor, TvAuthError, TvRedemption};
#[path = "tv_authorization_proof.rs"]
mod tv_authorization_proof;
pub use tv_authorization_proof::{
    tv_action_proof, tv_create_proof, tv_decimal, tv_decode, tv_device_bytes,
    tv_digest, tv_verify,
};
#[cfg(feature = "database")]
#[path = "account_security.rs"]
mod account_security;
#[cfg(feature = "database")]
pub use account_security::{
    AccountSecurity, OpenIdGrant, SecurityActor, SecurityChange,
};
#[path = "device_password_login.rs"]
mod device_password_login;
pub use device_password_login::DevicePasswordLoginError;
#[cfg(feature = "database")]
#[path = "authentication_transaction.rs"]
mod transaction;
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use std::fmt;
use std::sync::Arc;
use uuid::Uuid;

use super::{AuthEventContext, map_domain_events};
use crate::domain::users::auth::AuthCrypto;
use crate::domain::users::auth::domain::aggregates::{
    DeviceSession, DeviceSessionError, UserAuthenticationError,
};
use crate::domain::users::auth::domain::events::AuthEvent;
use crate::domain::users::auth::domain::repositories::{
    AuthEventRepository, AuthSessionLookup, AuthSessionRecord,
    AuthSessionRepository, DeviceSessionRepository, RefreshTokenRepository,
    UserAuthenticationRepository,
};
use crate::domain::users::auth::domain::value_objects::{
    DeviceFingerprint, RefreshToken, RevocationReason, SessionScope,
    SessionToken,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

#[derive(Debug, thiserror::Error)]
pub enum AuthenticationError {
    #[error("Invalid credentials")]
    InvalidCredentials,
    #[error("An authenticator or recovery code is required")]
    SecondFactorRequired,
    #[error("User not found")]
    UserNotFound,
    #[error("Device not found")]
    DeviceNotFound,
    #[error("Device not trusted")]
    DeviceNotTrusted,
    #[error("Invalid PIN")]
    InvalidPin,
    #[error("Too many failed attempts")]
    TooManyFailedAttempts,
    #[error("Session expired")]
    SessionExpired,
    #[error("Database error: {0}")]
    DatabaseError(#[from] anyhow::Error),
}

/// Credentials for one new sign-in. Only a server-verified identity may
/// supply a provider grant. A client cannot choose an account by id.
pub enum SignIn<'a> {
    /// Password and, when configured, an authenticator or recovery code.
    Password {
        username: &'a str,
        password: &'a str,
        code: Option<&'a str>,
    },
    /// A single-use grant resolved by the OpenID Connect callback.
    #[cfg(feature = "database")]
    OpenId(OpenIdGrant),
}

impl fmt::Debug for SignIn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignIn(..)")
    }
}

pub struct AuthenticationService {
    pub(crate) revocations: super::AuthRevocations,
    #[cfg(feature = "database")]
    transaction_pool: Option<sqlx::PgPool>,
    user_repo: Arc<dyn UserAuthenticationRepository>,
    session_repo: Arc<dyn DeviceSessionRepository>,
    refresh_repo: Arc<dyn RefreshTokenRepository>,
    session_store: Arc<dyn AuthSessionRepository>,
    crypto: Arc<AuthCrypto>,
    event_repo: Option<Arc<dyn AuthEventRepository>>,
    challenge_repo: Option<
        Arc<
            dyn crate::domain::users::auth::domain::repositories::DeviceChallengeRepository,
        >,
    >,
}

#[derive(Debug, Clone)]
pub struct ValidatedSession {
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
    pub scope: SessionScope,
    /// Server-recorded PIN/device proof, separate from playback URL tickets.
    pub pin_authenticated: bool,
    /// Present only for authenticated, media-bound native playback credentials.
    pub playback_media_id: Option<Uuid>,
}

#[derive(Debug)]
pub struct TokenBundle {
    pub session_token: SessionToken,
    pub refresh_token: RefreshToken,
    pub session_record_id: Uuid,
    pub refresh_record_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub user_id: Uuid,
    pub scope: SessionScope,
}

#[derive(Debug, Clone)]
pub enum PasswordChangeActor {
    UserInitiated,
    AdminInitiated { admin_user_id: Uuid },
}

impl PasswordChangeActor {
    fn revocation_reason(&self) -> RevocationReason {
        match self {
            Self::UserInitiated => RevocationReason::PasswordChange,
            Self::AdminInitiated { .. } => RevocationReason::AdminPasswordReset,
        }
    }

    fn describe(&self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::UserInitiated => ("user", None),
            Self::AdminInitiated { admin_user_id } => {
                ("admin", Some(*admin_user_id))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PasswordChangeRequest {
    pub user_id: Uuid,
    pub new_password: String,
    pub current_password: Option<String>,
    pub actor: PasswordChangeActor,
    pub context: Option<AuthEventContext>,
}

impl fmt::Debug for AuthenticationService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticationService")
            .field("user_repo_refs", &Arc::strong_count(&self.user_repo))
            .field("session_repo_refs", &Arc::strong_count(&self.session_repo))
            .field("refresh_repo_refs", &Arc::strong_count(&self.refresh_repo))
            .field(
                "session_store_refs",
                &Arc::strong_count(&self.session_store),
            )
            .field(
                "event_repo_refs",
                &self.event_repo.as_ref().map(Arc::strong_count),
            )
            .finish()
    }
}

impl AuthenticationService {
    pub fn new(
        user_repo: Arc<dyn UserAuthenticationRepository>,
        session_repo: Arc<dyn DeviceSessionRepository>,
        refresh_repo: Arc<dyn RefreshTokenRepository>,
        session_store: Arc<dyn AuthSessionRepository>,
        crypto: Arc<AuthCrypto>,
    ) -> Self {
        Self {
            revocations: super::AuthRevocations::default(),
            #[cfg(feature = "database")]
            transaction_pool: None,
            user_repo,
            session_repo,
            refresh_repo,
            session_store,
            crypto,
            event_repo: None,
            challenge_repo: None,
        }
    }

    pub fn with_revocations(
        mut self,
        revocations: super::AuthRevocations,
    ) -> Self {
        self.revocations = revocations;
        self
    }
    pub fn revocations(&self) -> super::AuthRevocations {
        self.revocations.clone()
    }

    pub fn with_event_repository(
        mut self,
        event_repo: Arc<dyn AuthEventRepository>,
    ) -> Self {
        self.event_repo = Some(event_repo);
        self
    }

    pub fn with_challenge_repository(
        mut self,
        repo: Arc<
            dyn crate::domain::users::auth::domain::repositories::DeviceChallengeRepository,
        >,
    ) -> Self {
        self.challenge_repo = Some(repo);
        self
    }

    pub async fn change_password(
        &self,
        request: PasswordChangeRequest,
    ) -> Result<(), AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let user_id = request.user_id;
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result = service.change_password_inner(request).await;
            if result.is_ok() {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.change_password_inner(request).await
    }

    async fn change_password_inner(
        &self,
        request: PasswordChangeRequest,
    ) -> Result<(), AuthenticationError> {
        let PasswordChangeRequest {
            user_id,
            new_password,
            current_password,
            actor,
            context,
        } = request;

        let mut user = self
            .user_repo
            .find_by_id(user_id)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::UserNotFound)?;

        let requires_current =
            matches!(actor, PasswordChangeActor::UserInitiated);
        if requires_current && current_password.is_none() {
            return Err(AuthenticationError::InvalidCredentials);
        }

        if let Some(current) = current_password.as_ref() {
            if user.password_hash() == "!" {
                return Err(AuthenticationError::InvalidCredentials);
            }
            let verified = self
                .crypto
                .verify_password(current, user.password_hash())
                .map_err(|err| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        err.to_string()
                    ))
                })?;
            if !verified {
                return Err(AuthenticationError::InvalidCredentials);
            }
        }

        let password_hash =
            self.crypto.hash_password(&new_password).map_err(|err| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    err.to_string()
                ))
            })?;

        user.update_password(password_hash);

        let mut base_context = context.unwrap_or_default();
        let (label, admin_id) = actor.describe();
        base_context.insert_metadata("initiator", json!(label));
        if let Some(admin) = admin_id {
            base_context.insert_metadata("admin_user_id", json!(admin));
        }

        let user_events = user.take_events();
        self.user_repo
            .save(&user)
            .await
            .map_err(AuthenticationError::from)?;
        self.publish_events(user_events, base_context.clone())
            .await?;

        let mut sessions = self
            .session_repo
            .find_by_user_id(user_id)
            .await
            .map_err(AuthenticationError::from)?;

        for session in sessions.iter_mut() {
            if session.is_revoked() {
                continue;
            }

            if let Err(err) = session.revoke()
                && !matches!(err, DeviceSessionError::DeviceRevoked)
            {
                return Err(AuthenticationError::DatabaseError(
                    anyhow::anyhow!(err.to_string()),
                ));
            }

            let events = session.take_events();
            self.session_repo
                .save(session)
                .await
                .map_err(AuthenticationError::from)?;

            if !events.is_empty() {
                self.publish_events(events, base_context.clone()).await?;
            }
        }

        let reason = actor.revocation_reason();
        self.session_store
            .revoke_by_user(user_id, reason)
            .await
            .map_err(AuthenticationError::from)?;
        self.refresh_repo
            .revoke_for_user(user_id, reason)
            .await
            .map_err(AuthenticationError::from)?;

        Ok(())
    }

    pub async fn validate_session_token(
        &self,
        token: &str,
    ) -> Result<ValidatedSession, AuthenticationError> {
        let token_hash = self.crypto.hash_token(token);

        let AuthSessionLookup {
            record,
            needs_touch,
        } = self
            .session_store
            .find_by_hash(&token_hash)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::SessionExpired)?;

        if record.revoked {
            return Err(AuthenticationError::SessionExpired);
        }

        if record.expires_at < Utc::now() {
            return Err(AuthenticationError::SessionExpired);
        }

        let playback_media_id =
            self.validate_playback_binding(token, &record).await?;

        // The store decided `needs_touch` with the same interval guard the
        // UPDATE uses; a recently active session would match zero rows, so the
        // round trip is skipped. Revoked/expired sessions never reach here.
        if needs_touch {
            self.session_store
                .touch(record.id)
                .await
                .map_err(AuthenticationError::from)?;
        }

        Ok(ValidatedSession {
            session_id: record.id,
            user_id: record.user_id,
            device_session_id: record.device_session_id,
            expires_at: record.expires_at,
            scope: record.scope,
            pin_authenticated: record.is_pin_authenticated(),
            playback_media_id,
        })
    }

    async fn password_only(
        &self,
        proof: SignIn<'_>,
    ) -> Result<Uuid, AuthenticationError> {
        let (username, password) = match proof {
            SignIn::Password {
                username, password, ..
            } => (username, password),
            #[cfg(feature = "database")]
            SignIn::OpenId(_) => {
                return Err(AuthenticationError::InvalidCredentials);
            }
        };
        let mut user = self
            .user_repo
            .find_by_username(username)
            .await?
            .ok_or(AuthenticationError::UserNotFound)?;

        let result = user.authenticate_password(password, &self.crypto);
        let events = user.take_events();
        self.user_repo.save(&user).await?;
        self.publish_events(events, AuthEventContext::default())
            .await?;

        match result {
            Ok(()) => Ok(user.user_id()),
            Err(err) => Err(map_user_auth_error(err)),
        }
    }

    /// Authenticate using a client-derived PIN proof on a registered device
    pub async fn authenticate_with_pin(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
        pin_proof: &str,
    ) -> Result<SessionToken, AuthenticationError> {
        let bundle = self
            .authenticate_device_with_pin(
                user_id,
                device_fingerprint,
                pin_proof,
            )
            .await?;

        Ok(bundle.session_token)
    }

    pub async fn authenticate_with_password(
        &self,
        username: &str,
        password: &str,
    ) -> Result<TokenBundle, AuthenticationError> {
        self.sign_in(SignIn::Password {
            username,
            password,
            code: None,
        })
        .await
    }

    /// Browser and bearer sign-ins share the same credential check.
    pub async fn sign_in(
        &self,
        proof: SignIn<'_>,
    ) -> Result<TokenBundle, AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let (service, transaction, user) =
                self.begin_sign_in(proof).await?;
            let result = service.issue_full_session(user).await?;
            transaction::commit(transaction).await?;
            return Ok(result);
        }
        let user = self.password_only(proof).await?;
        self.issue_full_session(user).await
    }

    async fn issue_full_session(
        &self,
        user: Uuid,
    ) -> Result<TokenBundle, AuthenticationError> {
        let session_token = SessionToken::generate(Duration::hours(24))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate session token"
                ))
            })?;

        let session_hash = self.crypto.hash_token(session_token.as_str());
        let session_scope = SessionScope::Full;
        let session_record_id = self
            .session_store
            .insert_session(
                user,
                None,
                session_scope,
                &session_hash,
                session_token.created_at(),
                session_token.expires_at(),
            )
            .await?;

        let refresh_token = RefreshToken::generate(Duration::days(30))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate refresh token"
                ))
            })?;

        let refresh_hash = self.crypto.hash_token(refresh_token.as_str());
        let refresh_generation = i32::try_from(refresh_token.generation())
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "refresh token generation overflow"
                ))
            })?;

        let refresh_record_id = self
            .refresh_repo
            .insert_refresh_token(
                &refresh_hash,
                user,
                None,
                Some(session_record_id),
                refresh_token.issued_at(),
                refresh_token.expires_at(),
                refresh_token.family_id(),
                refresh_generation,
                session_scope,
            )
            .await?;

        Ok(TokenBundle {
            session_token,
            refresh_token,
            session_record_id,
            refresh_record_id,
            device_session_id: None,
            user_id: user,
            scope: session_scope,
        })
    }

    /// Issue a full-scope password-authenticated token bound to a device session.
    pub async fn issue_device_password_session(
        &self,
        user_id: Uuid,
        device_session_id: Uuid,
    ) -> Result<(TokenBundle, DeviceSession), AuthenticationError> {
        self.issue_device_password_session_with_policy(
            user_id,
            device_session_id,
            Duration::days(30),
        )
        .await
    }

    /// Issue a full-scope password-authenticated token bound to a device session,
    /// extending `trusted_until` with the configured trust window.
    pub async fn issue_device_password_session_with_policy(
        &self,
        user_id: Uuid,
        device_session_id: Uuid,
        trust_duration: Duration,
    ) -> Result<(TokenBundle, DeviceSession), AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result = service
                .issue_full_device_session_inner(
                    user_id,
                    device_session_id,
                    trust_duration,
                )
                .await;
            if result.is_ok() {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.issue_full_device_session_inner(
            user_id,
            device_session_id,
            trust_duration,
        )
        .await
    }

    async fn issue_full_device_session_inner(
        &self,
        user_id: Uuid,
        device_session_id: Uuid,
        trust_duration: Duration,
    ) -> Result<(TokenBundle, DeviceSession), AuthenticationError> {
        let mut session = self
            .session_repo
            .find_by_id(device_session_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        if session.user_id() != user_id {
            return Err(AuthenticationError::InvalidCredentials);
        }

        if session.is_revoked() {
            return Err(AuthenticationError::DeviceNotTrusted);
        }

        session.update_activity_with_trust_duration(trust_duration);
        self.session_repo.save(&session).await?;

        let session_token = SessionToken::generate(Duration::hours(24))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate session token"
                ))
            })?;

        self.session_store
            .revoke_by_device(
                device_session_id,
                RevocationReason::SessionReplaced,
            )
            .await?;
        self.refresh_repo
            .revoke_for_device(
                device_session_id,
                RevocationReason::SessionReplaced,
            )
            .await?;

        let session_hash = self.crypto.hash_token(session_token.as_str());
        let session_scope = SessionScope::Full;
        let session_record_id = self
            .session_store
            .insert_session(
                user_id,
                Some(device_session_id),
                session_scope,
                &session_hash,
                session_token.created_at(),
                session_token.expires_at(),
            )
            .await?;

        let refresh_token = RefreshToken::generate(Duration::days(30))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate refresh token"
                ))
            })?;

        let refresh_hash = self.crypto.hash_token(refresh_token.as_str());
        let refresh_generation = i32::try_from(refresh_token.generation())
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "refresh token generation overflow"
                ))
            })?;

        let refresh_record_id = self
            .refresh_repo
            .insert_refresh_token(
                &refresh_hash,
                user_id,
                Some(device_session_id),
                Some(session_record_id),
                refresh_token.issued_at(),
                refresh_token.expires_at(),
                refresh_token.family_id(),
                refresh_generation,
                session_scope,
            )
            .await?;

        Ok((
            TokenBundle {
                session_token,
                refresh_token,
                session_record_id,
                refresh_record_id,
                device_session_id: Some(device_session_id),
                user_id,
                scope: session_scope,
            },
            session,
        ))
    }

    /// Authenticate using a client-derived PIN proof with a device fingerprint
    pub async fn authenticate_device_with_pin(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
        pin_proof: &str,
    ) -> Result<TokenBundle, AuthenticationError> {
        self.authenticate_device_with_pin_with_policy(
            user_id,
            device_fingerprint,
            pin_proof,
            3,
            Duration::minutes(5),
            Duration::days(30),
        )
        .await
    }

    /// Authenticate using a client-derived PIN proof with configured PIN and trust policy.
    pub async fn authenticate_device_with_pin_with_policy(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
        pin_proof: &str,
        max_attempts: u8,
        lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<TokenBundle, AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result = service
                .authenticate_device_with_pin_with_policy_inner(
                    user_id,
                    device_fingerprint,
                    pin_proof,
                    max_attempts,
                    lockout_duration,
                    trust_duration,
                )
                .await;
            // Credential/policy denials intentionally retain lockout state and
            // consumed possession challenges. Storage failures roll everything back.
            if !matches!(&result, Err(AuthenticationError::DatabaseError(_))) {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.authenticate_device_with_pin_with_policy_inner(
            user_id,
            device_fingerprint,
            pin_proof,
            max_attempts,
            lockout_duration,
            trust_duration,
        )
        .await
    }

    async fn authenticate_device_with_pin_with_policy_inner(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
        pin_proof: &str,
        max_attempts: u8,
        lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<TokenBundle, AuthenticationError> {
        ensure_non_empty_pin_proof(pin_proof)?;

        // Load user and device session separately
        let user = self
            .user_repo
            .find_by_id(user_id)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::UserNotFound)?;

        let mut session = self
            .session_repo
            .find_by_user_and_fingerprint(user_id, device_fingerprint)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        // Enforce legacy trust window when no explicit trusted_until exists.
        if session.trusted_until().is_none()
            && Utc::now() - session.last_activity() > trust_duration
        {
            return Err(AuthenticationError::DeviceNotTrusted);
        }

        // Enforce lockout gate then verify the user-level PIN proof
        if let Err(err) = session.ensure_pin_available(max_attempts) {
            let events = session.take_events();
            self.session_repo.save(&session).await?;
            self.publish_events(events, AuthEventContext::default())
                .await?;
            return Err(map_device_pin_error(err));
        }

        let verified = user
            .verify_user_pin(pin_proof, &self.crypto)
            .map_err(|_| AuthenticationError::InvalidPin)?;

        let session_token = if verified {
            session.record_pin_success_for(trust_duration);
            session
                .issue_pin_session_with_trust_duration(
                    Duration::hours(24),
                    trust_duration,
                )
                .map_err(|_| AuthenticationError::InvalidCredentials)?
        } else {
            let err = session.register_pin_failure_with_lockout(
                max_attempts,
                lockout_duration,
            );
            let events = session.take_events();
            // persist device changes (failed attempt)
            self.session_repo.save(&session).await?;
            self.publish_events(events, AuthEventContext::default())
                .await?;
            return Err(map_device_pin_error(err));
        };

        let persisted_hash = self.crypto.hash_token(session_token.as_str());
        let persisted_token = SessionToken::from_value(
            persisted_hash,
            session_token.created_at(),
            session_token.expires_at(),
        )
        .map_err(|_| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "failed to construct persisted session token"
            ))
        })?;
        session.set_persisted_token(Some(persisted_token));

        let events = session.take_events();

        let session_record_id =
            self.session_repo.save(&session).await?.ok_or_else(|| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to persist session token"
                ))
            })?;

        let context = AuthEventContext {
            auth_session_id: Some(session_record_id),
            ..Default::default()
        };

        self.publish_events(events, context).await?;

        let refresh_token = RefreshToken::generate(Duration::days(30))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate refresh token"
                ))
            })?;

        let refresh_hash = self.crypto.hash_token(refresh_token.as_str());
        let refresh_generation = i32::try_from(refresh_token.generation())
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "refresh token generation overflow"
                ))
            })?;

        let refresh_record_id = self
            .refresh_repo
            .insert_refresh_token(
                &refresh_hash,
                user_id,
                Some(session.id()),
                Some(session_record_id),
                refresh_token.issued_at(),
                refresh_token.expires_at(),
                refresh_token.family_id(),
                refresh_generation,
                SessionScope::Playback,
            )
            .await?;

        Ok(TokenBundle {
            session_token,
            refresh_token,
            session_record_id,
            refresh_record_id,
            device_session_id: Some(session.id()),
            user_id,
            scope: SessionScope::Playback,
        })
    }

    pub async fn refresh_session(
        &self,
        refresh_token: &str,
    ) -> Result<TokenBundle, AuthenticationError> {
        self.refresh_session_with_policy(
            refresh_token,
            3,
            Duration::minutes(5),
            Duration::days(30),
        )
        .await
    }

    /// Refresh a session using configured PIN lockout and device trust policy.
    pub async fn refresh_session_with_policy(
        &self,
        refresh_token: &str,
        max_attempts: u8,
        _lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<TokenBundle, AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let user_id = self
                .refresh_repo
                .get_active_refresh_token(
                    &self.crypto.hash_token(refresh_token),
                )
                .await?
                .ok_or(AuthenticationError::SessionExpired)?
                .user_id;
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            // A failure, such as an expired device, must not commit token
            // consumption.
            let tokens = service
                .refresh_session_with_policy_inner(
                    refresh_token,
                    max_attempts,
                    _lockout_duration,
                    trust_duration,
                )
                .await?;
            transaction
                .lock()
                .await
                .take()
                .expect("active auth transaction")
                .commit()
                .await
                .map_err(anyhow::Error::from)?;
            return tokens.ok_or(AuthenticationError::SessionExpired);
        }
        self.refresh_session_with_policy_inner(
            refresh_token,
            max_attempts,
            _lockout_duration,
            trust_duration,
        )
        .await?
        .ok_or(AuthenticationError::SessionExpired)
    }

    /// The next pair of tokens, or none if this renewal has been stolen. Then
    /// the whole login has been ended.
    async fn refresh_session_with_policy_inner(
        &self,
        refresh_token: &str,
        max_attempts: u8,
        _lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<Option<TokenBundle>, AuthenticationError> {
        let token_hash = self.crypto.hash_token(refresh_token);

        let record = self
            .refresh_repo
            .get_active_refresh_token(&token_hash)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;

        // A renewal works once. If it comes again and nobody has used what it
        // brought, the answer got lost on its way, and it brings another pair
        // in place of that one. Otherwise two know it, and one of them is a
        // thief. Nobody can know the pair of an answer that got lost, either.
        let mut session_id = record.session_id;
        if record.revoked {
            let was = |reason: RevocationReason| {
                record.revoked_reason.as_deref() == Some(reason.as_str())
            };
            let reused_after_rotation =
                record.used_count > 0 && was(RevocationReason::Rotation);
            let unused = if reused_after_rotation {
                self.refresh_repo
                    .unused_session_after(&record.token)
                    .await?
            } else {
                None
            };

            if unused.is_some() {
                session_id = unused;
            } else if reused_after_rotation || was(RevocationReason::AnswerLost)
            {
                let family = record.token.family_id();
                let reason = RevocationReason::ReuseDetected;
                self.refresh_repo.revoke_family(family, reason).await?;
                // Neither of the two goes on with what they have by now. The
                // tickets of a device stay: somebody may have signed in there
                // again since.
                let sessions = self
                    .refresh_repo
                    .session_ids_for_family(record.user_id, family)
                    .await?;
                for session in sessions {
                    self.session_store.revoke_by_id(session, reason).await?;
                }
                if record.device_session_id.is_none() {
                    self.session_store
                        .revoke_tickets(record.user_id, reason)
                        .await?;
                }
                return Ok(None);
            } else {
                return Err(AuthenticationError::SessionExpired);
            }
        }

        if record.token.is_expired() {
            return Err(AuthenticationError::SessionExpired);
        }

        let mut pin_authenticated = false;
        if let Some(session_id) = session_id {
            let session = self
                .session_store
                .find_by_id(session_id)
                .await?
                .ok_or(AuthenticationError::SessionExpired)?;
            if session.revoked {
                return Err(AuthenticationError::SessionExpired);
            }
            if session.is_pin_authenticated() {
                if session.user_id != record.user_id
                    || session.device_session_id != record.device_session_id
                    || session.scope != record.origin_scope
                {
                    return Err(AuthenticationError::InvalidCredentials);
                }
                pin_authenticated = true;
            }
        }

        if !record.revoked {
            self.refresh_repo
                .mark_used(record.id, RevocationReason::Rotation)
                .await?;
        } else if let Some(session_id) = session_id {
            self.refresh_repo
                .revoke_for_session(session_id, RevocationReason::AnswerLost)
                .await?;
        }

        if record.origin_scope == SessionScope::Playback
            && record.device_session_id.is_none()
        {
            // Sticky scope enforcement: playback-origin refresh must remain tied to a device
            return Err(AuthenticationError::InvalidCredentials);
        }

        let tokens = if let Some(device_session_id) = record.device_session_id {
            let mut session = self
                .session_repo
                .find_by_id(device_session_id)
                .await?
                .ok_or(AuthenticationError::DeviceNotFound)?;

            if session.is_revoked() {
                return Err(AuthenticationError::DeviceNotTrusted);
            }

            let now = Utc::now();
            if let Some(trusted_until) = session.trusted_until() {
                if trusted_until < now {
                    return Err(AuthenticationError::DeviceNotTrusted);
                }
            } else if now - session.last_activity() > trust_duration {
                return Err(AuthenticationError::DeviceNotTrusted);
            }

            if record.origin_scope == SessionScope::Playback {
                session
                    .ensure_pin_available(max_attempts)
                    .map_err(map_device_pin_error)?;

                let session_token = session
                    .refresh_token_with_trust_duration(
                        Duration::hours(24),
                        trust_duration,
                    )
                    .map_err(|_| AuthenticationError::SessionExpired)?;

                let persisted_hash =
                    self.crypto.hash_token(session_token.as_str());
                let persisted_token = SessionToken::from_value(
                    persisted_hash,
                    session_token.created_at(),
                    session_token.expires_at(),
                )
                .map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "failed to construct persisted session token"
                    ))
                })?;
                session.set_persisted_token(Some(persisted_token));

                let events = session.take_events();

                let session_record_id =
                    self.session_repo.save(&session).await?.ok_or_else(
                        || {
                            AuthenticationError::DatabaseError(anyhow::anyhow!(
                                "failed to persist refreshed session token"
                            ))
                        },
                    )?;

                if pin_authenticated {
                    self.session_store
                        .mark_pin_authenticated(
                            session_record_id,
                            record.user_id,
                            device_session_id,
                        )
                        .await?;
                }

                let context = AuthEventContext {
                    auth_session_id: Some(session_record_id),
                    ..Default::default()
                };
                self.publish_events(events, context).await?;

                let refresh_token =
                    record.token.rotate(Duration::days(30)).map_err(|_| {
                        AuthenticationError::DatabaseError(anyhow::anyhow!(
                            "failed to rotate refresh token"
                        ))
                    })?;

                let refresh_hash =
                    self.crypto.hash_token(refresh_token.as_str());
                let refresh_generation = i32::try_from(
                    refresh_token.generation(),
                )
                .map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "refresh token generation overflow"
                    ))
                })?;

                let refresh_record_id = self
                    .refresh_repo
                    .insert_refresh_token(
                        &refresh_hash,
                        record.user_id,
                        Some(device_session_id),
                        Some(session_record_id),
                        refresh_token.issued_at(),
                        refresh_token.expires_at(),
                        refresh_token.family_id(),
                        refresh_generation,
                        SessionScope::Playback,
                    )
                    .await?;

                TokenBundle {
                    session_token,
                    refresh_token,
                    session_record_id,
                    refresh_record_id,
                    device_session_id: Some(device_session_id),
                    user_id: record.user_id,
                    scope: SessionScope::Playback,
                }
            } else {
                session.update_activity_with_trust_duration(trust_duration);
                self.session_repo.save(&session).await?;

                let session_token = SessionToken::generate(Duration::hours(24))
                    .map_err(|_| {
                        AuthenticationError::DatabaseError(anyhow::anyhow!(
                            "failed to generate session token"
                        ))
                    })?;

                self.session_store
                    .revoke_by_device(
                        device_session_id,
                        RevocationReason::SessionReplaced,
                    )
                    .await?;

                let session_hash =
                    self.crypto.hash_token(session_token.as_str());
                let session_record_id = self
                    .session_store
                    .insert_session(
                        record.user_id,
                        Some(device_session_id),
                        SessionScope::Full,
                        &session_hash,
                        session_token.created_at(),
                        session_token.expires_at(),
                    )
                    .await?;

                let refresh_token =
                    record.token.rotate(Duration::days(30)).map_err(|_| {
                        AuthenticationError::DatabaseError(anyhow::anyhow!(
                            "failed to rotate refresh token"
                        ))
                    })?;

                let refresh_hash =
                    self.crypto.hash_token(refresh_token.as_str());
                let refresh_generation = i32::try_from(
                    refresh_token.generation(),
                )
                .map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "refresh token generation overflow"
                    ))
                })?;

                let refresh_record_id = self
                    .refresh_repo
                    .insert_refresh_token(
                        &refresh_hash,
                        record.user_id,
                        Some(device_session_id),
                        Some(session_record_id),
                        refresh_token.issued_at(),
                        refresh_token.expires_at(),
                        refresh_token.family_id(),
                        refresh_generation,
                        SessionScope::Full,
                    )
                    .await?;

                TokenBundle {
                    session_token,
                    refresh_token,
                    session_record_id,
                    refresh_record_id,
                    device_session_id: Some(device_session_id),
                    user_id: record.user_id,
                    scope: SessionScope::Full,
                }
            }
        } else {
            if let Some(session_id) = session_id {
                self.session_store
                    .revoke_by_id(session_id, RevocationReason::Rotation)
                    .await?;
            }
            let session_token = SessionToken::generate(Duration::hours(24))
                .map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "failed to generate session token"
                    ))
                })?;

            let session_hash = self.crypto.hash_token(session_token.as_str());
            let session_record_id = self
                .session_store
                .insert_session(
                    record.user_id,
                    None,
                    SessionScope::Full,
                    &session_hash,
                    session_token.created_at(),
                    session_token.expires_at(),
                )
                .await?;

            let refresh_token =
                record.token.rotate(Duration::days(30)).map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "failed to rotate refresh token"
                    ))
                })?;

            let refresh_hash = self.crypto.hash_token(refresh_token.as_str());
            let refresh_generation = i32::try_from(refresh_token.generation())
                .map_err(|_| {
                    AuthenticationError::DatabaseError(anyhow::anyhow!(
                        "refresh token generation overflow"
                    ))
                })?;

            let refresh_record_id = self
                .refresh_repo
                .insert_refresh_token(
                    &refresh_hash,
                    record.user_id,
                    None,
                    Some(session_record_id),
                    refresh_token.issued_at(),
                    refresh_token.expires_at(),
                    refresh_token.family_id(),
                    refresh_generation,
                    SessionScope::Full,
                )
                .await?;

            TokenBundle {
                session_token,
                refresh_token,
                session_record_id,
                refresh_record_id,
                device_session_id: None,
                user_id: record.user_id,
                scope: SessionScope::Full,
            }
        };
        self.session_store
            .mark_unused(tokens.session_record_id)
            .await?;
        Ok(Some(tokens))
    }

    /// Authenticate using a client-derived PIN proof against a device session id
    pub async fn authenticate_with_pin_session(
        &self,
        device_session_id: Uuid,
        pin_proof: &str,
        challenge_id: Uuid,
        device_signature: &[u8],
    ) -> Result<TokenBundle, AuthenticationError> {
        self.authenticate_with_pin_session_with_policy(
            device_session_id,
            pin_proof,
            challenge_id,
            device_signature,
            3,
            Duration::minutes(5),
            Duration::days(30),
        )
        .await
    }

    /// Authenticate using a PIN proof and device challenge with configured policy.
    #[allow(clippy::too_many_arguments)]
    pub async fn authenticate_with_pin_session_with_policy(
        &self,
        device_session_id: Uuid,
        pin_proof: &str,
        challenge_id: Uuid,
        device_signature: &[u8],
        max_attempts: u8,
        lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<TokenBundle, AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let user_id = self
                .session_repo
                .find_by_id(device_session_id)
                .await?
                .ok_or(AuthenticationError::DeviceNotFound)?
                .user_id();
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result = service
                .authenticate_with_pin_session_with_policy_inner(
                    device_session_id,
                    pin_proof,
                    challenge_id,
                    device_signature,
                    max_attempts,
                    lockout_duration,
                    trust_duration,
                )
                .await;
            // Credential/policy denials intentionally retain lockout state and
            // consumed possession challenges. Storage failures roll everything back.
            if !matches!(&result, Err(AuthenticationError::DatabaseError(_))) {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.authenticate_with_pin_session_with_policy_inner(
            device_session_id,
            pin_proof,
            challenge_id,
            device_signature,
            max_attempts,
            lockout_duration,
            trust_duration,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn authenticate_with_pin_session_with_policy_inner(
        &self,
        device_session_id: Uuid,
        pin_proof: &str,
        challenge_id: Uuid,
        device_signature: &[u8],
        max_attempts: u8,
        lockout_duration: Duration,
        trust_duration: Duration,
    ) -> Result<TokenBundle, AuthenticationError> {
        ensure_non_empty_pin_proof(pin_proof)?;

        let mut session = self
            .session_repo
            .find_by_id(device_session_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        let user_id = session.user_id();

        // Load user for verification
        let user = self
            .user_repo
            .find_by_id(user_id)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::UserNotFound)?;

        // Only fresh, verified possession can mint PIN bearer provenance.
        let mut verified_device_possession = false;
        // Verify possession first if repo configured
        if let Some(challenges) = self.challenge_repo.as_ref() {
            // Atomically consume challenge if fresh
            let consumed = challenges
                .consume_if_fresh(challenge_id)
                .await
                .map_err(AuthenticationError::from)?
                .ok_or(AuthenticationError::InvalidCredentials)?;

            let (challenged_session, nonce) = consumed;
            if challenged_session != device_session_id {
                return Err(AuthenticationError::InvalidCredentials);
            }

            // Verify signature using device public key
            let (alg_opt, pk_opt) =
                (session.device_key_alg(), session.device_public_key());
            let (alg, pk) = match (alg_opt, pk_opt) {
                (Some(a), Some(k)) => (a, k),
                _ => return Err(AuthenticationError::DeviceNotTrusted),
            };

            let verified = verify_device_signature(
                alg,
                pk,
                challenge_id,
                &nonce,
                user_id,
                device_signature,
            )
            .map_err(|_| AuthenticationError::InvalidCredentials)?;
            if !verified {
                // Do not increment device failed_attempts for possession failures
                return Err(AuthenticationError::InvalidCredentials);
            }
            verified_device_possession = true;
        }

        // Enforce legacy trust window when no explicit trusted_until exists.
        if session.trusted_until().is_none()
            && Utc::now() - session.last_activity() > trust_duration
        {
            return Err(AuthenticationError::DeviceNotTrusted);
        }

        if let Err(err) = session.ensure_pin_available(max_attempts) {
            let events = session.take_events();
            self.session_repo.save(&session).await?;
            self.publish_events(events, AuthEventContext::default())
                .await?;
            return Err(map_device_pin_error(err));
        }

        let verified = user
            .verify_user_pin(pin_proof, &self.crypto)
            .map_err(|_| AuthenticationError::InvalidPin)?;

        let session_token = if verified {
            session.record_pin_success_for(trust_duration);
            session
                .issue_pin_session_with_trust_duration(
                    Duration::hours(24),
                    trust_duration,
                )
                .map_err(|_| AuthenticationError::InvalidCredentials)?
        } else {
            let err = session.register_pin_failure_with_lockout(
                max_attempts,
                lockout_duration,
            );
            let events = session.take_events();
            self.session_repo.save(&session).await?;
            self.publish_events(events, AuthEventContext::default())
                .await?;
            return Err(map_device_pin_error(err));
        };

        let persisted_hash = self.crypto.hash_token(session_token.as_str());
        let persisted_token = SessionToken::from_value(
            persisted_hash,
            session_token.created_at(),
            session_token.expires_at(),
        )
        .map_err(|_| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "failed to construct persisted session token"
            ))
        })?;
        session.set_persisted_token(Some(persisted_token));

        let events = session.take_events();

        let session_record_id =
            self.session_repo.save(&session).await?.ok_or_else(|| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to persist session token"
                ))
            })?;

        if verified_device_possession {
            self.session_store
                .mark_pin_authenticated(
                    session_record_id,
                    user_id,
                    device_session_id,
                )
                .await?;
        }

        let context = AuthEventContext {
            auth_session_id: Some(session_record_id),
            ..Default::default()
        };
        self.publish_events(events, context).await?;

        let refresh_token = RefreshToken::generate(Duration::days(30))
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "failed to generate refresh token"
                ))
            })?;

        let refresh_hash = self.crypto.hash_token(refresh_token.as_str());
        let refresh_generation = i32::try_from(refresh_token.generation())
            .map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "refresh token generation overflow"
                ))
            })?;

        let refresh_record_id = self
            .refresh_repo
            .insert_refresh_token(
                &refresh_hash,
                user_id,
                Some(device_session_id),
                Some(session_record_id),
                refresh_token.issued_at(),
                refresh_token.expires_at(),
                refresh_token.family_id(),
                refresh_generation,
                SessionScope::Playback,
            )
            .await?;

        Ok(TokenBundle {
            session_token,
            refresh_token,
            session_record_id,
            refresh_record_id,
            device_session_id: Some(device_session_id),
            user_id,
            scope: SessionScope::Playback,
        })
    }

    pub async fn find_session_by_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<AuthSessionRecord>, AuthenticationError> {
        self.session_store
            .find_by_id(session_id)
            .await
            .map_err(AuthenticationError::from)
    }

    pub async fn list_sessions_for_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<AuthSessionRecord>, AuthenticationError> {
        let mut sessions = self
            .session_store
            .list_by_user(user_id)
            .await
            .map_err(AuthenticationError::from)?;
        let now = Utc::now();
        // Public management DTOs describe active sessions and carry no revoked
        // flag. Keep repository history intact, but never present dead sessions
        // as active or count them after a successful revoke/password change.
        sessions.retain(|session| !session.revoked && session.expires_at > now);
        Ok(sessions)
    }

    pub async fn revoke_session_by_id(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<(), AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let user_id = self
                .session_store
                .find_by_id(session_id)
                .await?
                .ok_or(AuthenticationError::SessionExpired)?
                .user_id;
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result =
                service.revoke_session_by_id_inner(session_id, reason).await;
            if result.is_ok() {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.revoke_session_by_id_inner(session_id, reason).await
    }

    async fn revoke_session_by_id_inner(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<(), AuthenticationError> {
        self.session_store
            .revoke_by_id(session_id, reason)
            .await
            .map_err(AuthenticationError::from)?;
        self.refresh_repo
            .revoke_for_session(session_id, reason)
            .await
            .map_err(AuthenticationError::from)?;
        Ok(())
    }

    /// Ordinary logout revokes credentials for its calling device only.
    pub async fn revoke_sessions_for_device(
        &self,
        user_id: Uuid,
        device_id: Uuid,
    ) -> Result<(), AuthenticationError> {
        #[cfg(feature = "database")]
        if self.transaction_pool.is_some() {
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            service
                .revoke_sessions_for_device_inner(user_id, device_id)
                .await?;
            transaction
                .lock()
                .await
                .take()
                .expect("active auth transaction")
                .commit()
                .await
                .map_err(anyhow::Error::from)?;
            return Ok(());
        }
        self.revoke_sessions_for_device_inner(user_id, device_id)
            .await
    }
    async fn revoke_sessions_for_device_inner(
        &self,
        user_id: Uuid,
        device_id: Uuid,
    ) -> Result<(), AuthenticationError> {
        let sessions = self.session_repo.find_by_user_id(user_id).await?;
        if !sessions.iter().any(|s| s.id() == device_id) {
            return Err(AuthenticationError::DeviceNotFound);
        }
        self.session_store
            .revoke_by_device(device_id, RevocationReason::UserLogout)
            .await?;
        self.refresh_repo
            .revoke_for_device(device_id, RevocationReason::UserLogout)
            .await?;
        Ok(())
    }

    pub async fn revoke_all_sessions_for_user(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<(), AuthenticationError> {
        #[cfg(feature = "database")]
        if let Some(pool) = self.transaction_pool.as_ref() {
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let result = service
                .revoke_all_sessions_for_user_inner(user_id, reason)
                .await;
            if result.is_ok() {
                let mut tx = transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction");
                if reason == RevocationReason::UserLogout {
                    sqlx::query!("UPDATE users SET preferences = jsonb_set(preferences, '{auto_login_enabled}', 'false'::jsonb, true), updated_at = NOW() WHERE id = $1",
                        user_id).execute(&mut *tx).await.map_err(anyhow::Error::from)?;
                }
                // Auth owns the user lock before channel mode; both changes
                // commit together, including the fence against queued Start.
                crate::database::repositories::channels::PostgresChannelRepository::new(pool.clone())
                    .release_user_in_transaction(tx.transaction_mut(), user_id)
                    .await
                    .map_err(anyhow::Error::from)?;
                tx.commit().await.map_err(anyhow::Error::from)?;
            }
            return result;
        }
        self.revoke_all_sessions_for_user_inner(user_id, reason)
            .await
    }

    async fn revoke_all_sessions_for_user_inner(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<(), AuthenticationError> {
        self.session_store
            .revoke_by_user(user_id, reason)
            .await
            .map_err(AuthenticationError::from)?;
        self.refresh_repo
            .revoke_for_user(user_id, reason)
            .await
            .map_err(AuthenticationError::from)?;
        Ok(())
    }

    // Note: device registration is handled by DeviceTrustService.

    /// Revoke a specific device
    pub async fn revoke_device(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
    ) -> Result<(), AuthenticationError> {
        self.revoke_device_with_context(user_id, device_fingerprint, None, None)
            .await
    }

    pub async fn revoke_device_with_context(
        &self,
        user_id: Uuid,
        device_fingerprint: &DeviceFingerprint,
        reason: Option<String>,
        context: Option<AuthEventContext>,
    ) -> Result<(), AuthenticationError> {
        #[cfg(feature = "database")]
        if let Some(pool) = self.transaction_pool.as_ref() {
            let (service, transaction) =
                self.begin_user_transaction(user_id).await?;
            let device = service
                .session_repo
                .find_by_user_and_fingerprint(user_id, device_fingerprint)
                .await?
                .ok_or(AuthenticationError::DeviceNotFound)?;
            device_management::DeviceRegistry::new(
                pool,
                &transaction,
                &service,
            )
            .revoke(device, reason, context)
            .await?;
            transaction
                .lock()
                .await
                .take()
                .expect("active auth transaction")
                .commit()
                .await
                .map_err(anyhow::Error::from)?;
            return Ok(());
        }
        let device = self
            .session_repo
            .find_by_user_and_fingerprint(user_id, device_fingerprint)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;
        self.revoke_device_inner(device, reason, context).await
    }

    async fn revoke_device_inner(
        &self,
        mut session: DeviceSession,
        reason: Option<String>,
        context: Option<AuthEventContext>,
    ) -> Result<(), AuthenticationError> {
        session
            .revoke()
            .map_err(|_| AuthenticationError::InvalidCredentials)?;

        let events = session.take_events();
        self.session_repo.save(&session).await?;
        let mut context = context.unwrap_or_default();
        if let Some(reason) = reason {
            context.insert_metadata("reason", json!(reason));
        }
        self.publish_events(events, context).await?;

        self.session_store
            .revoke_by_device(session.id(), RevocationReason::DeviceRevoked)
            .await?;
        self.refresh_repo
            .revoke_for_device(session.id(), RevocationReason::DeviceRevoked)
            .await?;

        Ok(())
    }

    /// Verify a session token is valid
    pub async fn verify_session(
        &self,
        session_id: Uuid,
        token: &SessionToken,
    ) -> Result<DeviceSession, AuthenticationError> {
        // Find the session
        let session = self
            .session_repo
            .find_by_id(session_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        // Check if the token matches and is valid
        match session.session_token() {
            Some(stored_token)
                if stored_token.secure_compare(token.as_str())
                    && stored_token.is_valid() =>
            {
                Ok(session)
            }
            Some(_) => Err(AuthenticationError::SessionExpired),
            None => Err(AuthenticationError::SessionExpired),
        }
    }

    async fn publish_events(
        &self,
        events: Vec<AuthEvent>,
        context: AuthEventContext,
    ) -> Result<(), AuthenticationError> {
        if let Some(repo) = self.event_repo.as_ref() {
            let logs = map_domain_events(events, &context);
            if !logs.is_empty() {
                repo.record(logs).await.map_err(AuthenticationError::from)?;
            }
        }
        Ok(())
    }

    /// Create a short-lived device possession challenge nonce
    pub async fn get_pin_client_salt(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<u8>, AuthenticationError> {
        let mut user = self
            .user_repo
            .find_by_id(user_id)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::UserNotFound)?;

        if user.pin_client_salt().is_empty() {
            user.rotate_pin_client_salt();
            self.user_repo
                .save(&user)
                .await
                .map_err(AuthenticationError::from)?;
        }

        Ok(user.pin_client_salt().to_vec())
    }

    /// Create a short-lived device possession challenge nonce
    pub async fn create_device_challenge(
        &self,
        device_session_id: Uuid,
        ttl_seconds: i64,
    ) -> Result<(Uuid, Vec<u8>), AuthenticationError> {
        use rand::RngCore;
        let repo = self.challenge_repo.as_ref().ok_or_else(|| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "device challenge repository not configured"
            ))
        })?;

        // Ensure the device exists
        let _ = self
            .session_repo
            .find_by_id(device_session_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        let mut nonce = vec![0u8; 32];
        rand::rng().fill_bytes(&mut nonce);
        let expires_at = Utc::now() + Duration::seconds(ttl_seconds.max(30));

        let id = repo
            .insert_challenge(device_session_id, &nonce, expires_at)
            .await
            .map_err(AuthenticationError::from)?;
        Ok((id, nonce))
    }
}

fn ensure_non_empty_pin_proof(proof: &str) -> Result<(), AuthenticationError> {
    if proof.trim().is_empty() {
        return Err(AuthenticationError::InvalidPin);
    }
    Ok(())
}

fn map_device_pin_error(err: DeviceSessionError) -> AuthenticationError {
    match err {
        DeviceSessionError::DeviceNotTrusted
        | DeviceSessionError::DeviceRevoked => {
            AuthenticationError::DeviceNotTrusted
        }
        DeviceSessionError::InvalidPin => AuthenticationError::InvalidPin,
        DeviceSessionError::TooManyFailedAttempts => {
            AuthenticationError::TooManyFailedAttempts
        }
        _ => AuthenticationError::InvalidCredentials,
    }
}

fn map_user_auth_error(err: UserAuthenticationError) -> AuthenticationError {
    use AuthenticationError as AE;
    use UserAuthenticationError as U;

    match err {
        U::InvalidCredentials => AE::InvalidCredentials,
        U::AccountInactive => AE::InvalidCredentials,
        U::AccountLocked => AE::TooManyFailedAttempts,
        U::UserNotFound => AE::UserNotFound,
        other => {
            AE::DatabaseError(anyhow::anyhow!("unexpected auth error: {other}"))
        }
    }
}

fn verify_device_signature(
    alg: &str,
    pk_b64: &str,
    challenge_id: Uuid,
    nonce: &[u8],
    user_id: Uuid,
    signature: &[u8],
) -> Result<bool, String> {
    match alg {
        "ed25519" => {
            use ed25519_dalek::{Signature, VerifyingKey};

            let pk_bytes = BASE64
                .decode(pk_b64)
                .map_err(|e| format!("invalid base64 public key: {e}"))?;
            if pk_bytes.len() != 32 {
                return Err(format!(
                    "unexpected ed25519 public key length: {}",
                    pk_bytes.len()
                ));
            }
            let vk = VerifyingKey::from_bytes(
                pk_bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| "failed to parse verifying key")?,
            )
            .map_err(|e| format!("invalid verifying key: {e}"))?;

            // Construct message (v1): "Ferrex-PIN-v1" || challenge_id || nonce || user_id
            const CTX: &[u8] = b"Ferrex-PIN-v1";
            let mut msg = Vec::with_capacity(CTX.len() + 16 + nonce.len() + 16);
            msg.extend_from_slice(CTX);
            msg.extend_from_slice(challenge_id.as_bytes());
            msg.extend_from_slice(nonce);
            msg.extend_from_slice(user_id.as_bytes());

            let sig = Signature::from_slice(signature)
                .map_err(|e| format!("invalid signature bytes: {e}"))?;
            Ok(vk.verify_strict(&msg, &sig).is_ok())
        }
        other => Err(format!("unsupported device key algorithm: {other}")),
    }
}

impl AuthenticationService {
    /// Verify device possession by atomically consuming the given challenge and
    /// checking the provided signature against the stored device public key.
    pub async fn verify_device_possession(
        &self,
        device_session_id: Uuid,
        challenge_id: Uuid,
        device_signature: &[u8],
    ) -> Result<(), AuthenticationError> {
        let session = self
            .session_repo
            .find_by_id(device_session_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;

        let user_id = session.user_id();
        let repo = self.challenge_repo.as_ref().ok_or_else(|| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "device challenge repository not configured"
            ))
        })?;
        let consumed = repo
            .consume_if_fresh(challenge_id)
            .await
            .map_err(AuthenticationError::from)?
            .ok_or(AuthenticationError::InvalidCredentials)?;
        let (challenged_session, nonce) = consumed;
        if challenged_session != device_session_id {
            return Err(AuthenticationError::InvalidCredentials);
        }

        let (alg_opt, pk_opt) =
            (session.device_key_alg(), session.device_public_key());
        let (alg, pk) = match (alg_opt, pk_opt) {
            (Some(a), Some(k)) => (a, k),
            _ => return Err(AuthenticationError::DeviceNotTrusted),
        };
        let verified = verify_device_signature(
            alg,
            pk,
            challenge_id,
            &nonce,
            user_id,
            device_signature,
        )
        .map_err(|e| AuthenticationError::DatabaseError(anyhow::anyhow!(e)))?;
        if !verified {
            return Err(AuthenticationError::InvalidCredentials);
        }
        Ok(())
    }

    /// Issue a short-lived playback-only session token for embedding in stream URLs.
    /// No refresh token is created; the token is persisted in the session store with
    /// `SessionScope::Playback` and the provided lifetime.
    pub async fn issue_playback_session(
        &self,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        lifetime: Duration,
    ) -> Result<SessionToken, AuthenticationError> {
        let session_token = SessionToken::generate(lifetime).map_err(|_| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "failed to generate session token",
            ))
        })?;

        let session_hash = self.crypto.hash_token(session_token.as_str());
        self.session_store
            .insert_session(
                user_id,
                device_session_id,
                SessionScope::Playback,
                &session_hash,
                session_token.created_at(),
                session_token.expires_at(),
            )
            .await?;

        Ok(session_token)
    }
}
