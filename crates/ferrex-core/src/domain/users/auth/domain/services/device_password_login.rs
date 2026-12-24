#[cfg(feature = "database")]
use super::device_management::DeviceRegistry;
use super::{AuthenticationError, AuthenticationService, TokenBundle};
use crate::domain::users::auth::domain::{
    aggregates::{DeviceSession, DeviceSessionClientMetadata},
    services::{AuthEventContext, DeviceTrustError, DeviceTrustService},
    value_objects::DeviceFingerprint,
};
use chrono::Duration;

#[derive(Debug, thiserror::Error)]
pub enum DevicePasswordLoginError {
    #[error(transparent)]
    Authentication(#[from] AuthenticationError),
    #[error(transparent)]
    DeviceTrust(#[from] DeviceTrustError),
}

impl AuthenticationService {
    /// Authenticate, register and issue under the same user lock. In particular,
    /// a stale registration cannot restore a device revoked by a concurrent request.
    #[allow(clippy::too_many_arguments)]
    pub async fn device_password_login(
        &self,
        username: &str,
        password: &str,
        fingerprint: DeviceFingerprint,
        device_name: String,
        metadata: DeviceSessionClientMetadata,
        trust_duration: Duration,
        context: AuthEventContext,
    ) -> Result<(TokenBundle, DeviceSession), DevicePasswordLoginError> {
        #[cfg(feature = "database")]
        if let Some(pool) = self.transaction_pool.as_ref() {
            let user = self
                .user_repo
                .find_by_username(username)
                .await
                .map_err(AuthenticationError::from)?
                .ok_or(AuthenticationError::InvalidCredentials)?;
            let (service, transaction) =
                self.begin_user_transaction(user.user_id()).await?;
            let result = service
                .device_password_login_inner(
                    Some(DeviceRegistry::new(pool, &transaction, &service)),
                    username,
                    password,
                    fingerprint,
                    device_name,
                    metadata,
                    trust_duration,
                    context,
                )
                .await;
            if result.is_ok()
                || matches!(
                    &result,
                    Err(DevicePasswordLoginError::Authentication(
                        AuthenticationError::InvalidCredentials
                            | AuthenticationError::TooManyFailedAttempts
                    ))
                )
            {
                transaction
                    .lock()
                    .await
                    .take()
                    .expect("active auth transaction")
                    .commit()
                    .await
                    .map_err(anyhow::Error::from)
                    .map_err(AuthenticationError::from)?;
            }
            return result;
        }
        self.device_password_login_inner(
            #[cfg(feature = "database")]
            None,
            username,
            password,
            fingerprint,
            device_name,
            metadata,
            trust_duration,
            context,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn device_password_login_inner(
        &self,
        #[cfg(feature = "database")] registry: Option<DeviceRegistry<'_>>,
        username: &str,
        password: &str,
        fingerprint: DeviceFingerprint,
        device_name: String,
        metadata: DeviceSessionClientMetadata,
        trust_duration: Duration,
        context: AuthEventContext,
    ) -> Result<(TokenBundle, DeviceSession), DevicePasswordLoginError> {
        let user = self.authenticate_user(username, password).await?;
        #[cfg(feature = "database")]
        if let Some(registry) = registry {
            registry
                .replace_matching(
                    user.user_id(),
                    &fingerprint,
                    &device_name,
                    &metadata,
                )
                .await?;
        }
        let events = self.event_repo.clone().ok_or_else(|| {
            AuthenticationError::DatabaseError(anyhow::anyhow!(
                "device login requires auth event repository"
            ))
        })?;
        let trust = DeviceTrustService::new(
            self.user_repo.clone(),
            self.session_repo.clone(),
            events,
            self.session_store.clone(),
            self.refresh_repo.clone(),
        );
        let device = trust
            .register_device_with_metadata(
                user.user_id(),
                fingerprint,
                device_name,
                metadata,
                Some(context),
            )
            .await?;
        Ok(self
            .issue_full_device_session_inner(
                user.user_id(),
                device.id(),
                trust_duration,
            )
            .await?)
    }
}
