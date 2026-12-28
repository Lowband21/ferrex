#[cfg(feature = "database")]
use super::device_management::DeviceRegistry;
use super::{AuthenticationError, AuthenticationService, SignIn, TokenBundle};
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
        self.device_sign_in(
            SignIn::Password {
                username,
                password,
                code: None,
            },
            fingerprint,
            device_name,
            metadata,
            trust_duration,
            context,
        )
        .await
    }

    /// No device is registered or replaced until all factors are verified.
    pub async fn device_sign_in(
        &self,
        proof: SignIn<'_>,
        fingerprint: DeviceFingerprint,
        device_name: String,
        metadata: DeviceSessionClientMetadata,
        trust_duration: Duration,
        context: AuthEventContext,
    ) -> Result<(TokenBundle, DeviceSession), DevicePasswordLoginError> {
        #[cfg(feature = "database")]
        if let Some(pool) = self.transaction_pool.as_ref() {
            let (service, transaction, user) =
                self.begin_sign_in(proof).await?;
            let result = service
                .issue_device_login(
                    Some(DeviceRegistry::new(pool, &transaction, &service)),
                    user,
                    fingerprint,
                    device_name,
                    metadata,
                    trust_duration,
                    context,
                )
                .await?;
            super::transaction::commit(transaction).await?;
            return Ok(result);
        }
        let user = self.password_only(proof).await?;
        self.issue_device_login(
            #[cfg(feature = "database")]
            None,
            user,
            fingerprint,
            device_name,
            metadata,
            trust_duration,
            context,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn issue_device_login(
        &self,
        #[cfg(feature = "database")] registry: Option<DeviceRegistry<'_>>,
        user: uuid::Uuid,
        fingerprint: DeviceFingerprint,
        device_name: String,
        metadata: DeviceSessionClientMetadata,
        trust_duration: Duration,
        context: AuthEventContext,
    ) -> Result<(TokenBundle, DeviceSession), DevicePasswordLoginError> {
        #[cfg(feature = "database")]
        if let Some(registry) = registry {
            registry
                .replace_matching(user, &fingerprint, &device_name, &metadata)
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
                user,
                fingerprint,
                device_name,
                metadata,
                Some(context),
            )
            .await?;
        Ok(self
            .issue_full_device_session_inner(user, device.id(), trust_duration)
            .await?)
    }
}
