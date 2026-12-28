//! Device management uses the login transaction's account lock, then the
//! account's name lock. A failed sign-in rolls back any displaced registration.
use super::{
    AuthEvent, AuthEventContext, AuthenticationError, AuthenticationService,
    transaction::record,
};
use crate::{
    database::repositories::channels::PostgresChannelRepository,
    domain::{
        server_changes::{Author, Change},
        users::auth::{
            domain::{
                aggregates::{DeviceSession, DeviceSessionClientMetadata},
                services::{
                    AuthDeviceRevocation, PinManagementError,
                    PinManagementService,
                },
                value_objects::{DeviceFingerprint, SessionScope},
            },
            infrastructure::repositories::{
                connection::AuthTransaction,
                device_session_repository::{
                    delete_registration, lock_device_names, matching_name,
                    rename_registration,
                },
            },
        },
    },
};
use chrono::Utc;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Both actions end access. Only removal releases the registered name.
#[derive(Clone, Copy, Debug)]
pub enum DeviceAccessChange {
    Revoke,
    Remove,
}

impl AuthenticationService {
    /// Possession was verified for a particular registration. Recheck it under
    /// the login lock before resolving the fingerprint for a PIN write. A new
    /// registration with the same fingerprint cannot inherit the old proof.
    pub async fn change_registered_pin<F, Fut>(
        &self,
        user: Uuid,
        registration: Uuid,
        change: F,
    ) -> Result<(), PinManagementError>
    where
        F: FnOnce(PinManagementService, DeviceFingerprint) -> Fut,
        Fut: Future<Output = Result<(), PinManagementError>>,
    {
        self.transaction_pool.as_ref().ok_or_else(|| {
            anyhow::anyhow!("PIN changes require an auth transaction")
        })?;
        let (service, transaction) = self
            .begin_user_transaction(user)
            .await
            .map_err(anyhow::Error::from)?;
        let device = service
            .session_repo
            .find_by_id(registration)
            .await?
            .filter(|d| d.user_id() == user)
            .ok_or(PinManagementError::DeviceNotFound)?;
        if device.is_revoked() {
            return Err(PinManagementError::DeviceRevoked);
        }
        let pins = PinManagementService::new(
            service.user_repo,
            service.session_repo,
            service.event_repo.ok_or_else(|| {
                anyhow::anyhow!("missing auth event repository")
            })?,
            service.crypto,
        );
        let result = change(pins, device.device_fingerprint().clone()).await;
        // Failed attempts and lockouts are durable even when verification fails.
        if matches!(
            &result,
            Ok(())
                | Err(PinManagementError::PinVerificationFailed
                    | PinManagementError::TooManyFailedAttempts)
        ) {
            transaction
                .lock()
                .await
                .take()
                .expect("active auth transaction")
                .commit()
                .await
                .map_err(anyhow::Error::from)?;
        }
        result
    }

    /// Resolve the exact registration under the account lock. A stale button
    /// must never act on a replacement which now has the same fingerprint.
    pub async fn change_device_access(
        &self,
        user: Uuid,
        actor: Uuid,
        device_id: Uuid,
        change: DeviceAccessChange,
    ) -> Result<(), AuthenticationError> {
        let pool = self.transaction_pool.as_ref().ok_or_else(|| {
            anyhow::anyhow!("device management requires an auth transaction")
        })?;
        let (service, transaction) = self.begin_user_transaction(user).await?;
        let session = service
            .session_store
            .find_by_id(actor)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;
        if session.user_id != user
            || session.scope != SessionScope::Full
            || session.revoked
            || session.expires_at <= Utc::now()
        {
            return Err(AuthenticationError::SessionExpired);
        }
        let registry = DeviceRegistry::new(pool, &transaction, &service);
        registry.lock_names(user).await?;
        let device = service
            .session_repo
            .find_by_id(device_id)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;
        if device.user_id() != user {
            return Err(AuthenticationError::DeviceNotTrusted);
        }
        let context = AuthEventContext::default().with_auth_session_id(actor);
        match change {
            DeviceAccessChange::Remove => {
                registry.remove(&device, "device_removed", context).await?
            }
            DeviceAccessChange::Revoke => {
                registry
                    .revoke(
                        device,
                        Some("user_initiated".into()),
                        Some(context),
                    )
                    .await?
            }
        }
        transaction
            .lock()
            .await
            .take()
            .expect("active auth transaction")
            .commit()
            .await
            .map_err(anyhow::Error::from)?;
        Ok(())
    }

    /// Signs a device out for an administrator and forgets it. Whoever used it
    /// can sign in on it again with their password.
    pub async fn remove_device(
        &self,
        author: &Author,
        user: Uuid,
        device_id: Uuid,
    ) -> Result<(), AuthenticationError> {
        let pool = self.transaction_pool.as_ref().ok_or_else(|| {
            anyhow::anyhow!("device management requires an auth transaction")
        })?;
        let (service, transaction) = self.begin_user_transaction(user).await?;
        let registry = DeviceRegistry::new(pool, &transaction, &service);
        registry.lock_names(user).await?;
        let device = service.session_repo.find_by_id(device_id).await?;
        let device = device
            .filter(|device| device.user_id() == user)
            .ok_or(AuthenticationError::DeviceNotFound)?;
        let context = AuthEventContext::default();
        registry
            .remove(&device, "removed_by_administrator", context)
            .await?;
        record(&transaction, author, user, |user| {
            let name = device.device_name();
            let summary =
                format!("Signed {} out on {name} and forgot it", user.name());
            Change::new("user.remove_device", user, summary).before(json!({
                "device": name,
                "platform": device.platform(),
                "last_seen_at": device.last_seen_at(),
            }))
        })
        .await?;
        transaction
            .lock()
            .await
            .take()
            .expect("active auth transaction")
            .commit()
            .await
            .map_err(anyhow::Error::from)?;
        Ok(())
    }
}

/// Operations on the repositories bound to a single, already locked account.
pub(super) struct DeviceRegistry<'a> {
    pool: &'a PgPool,
    transaction: &'a AuthTransaction,
    service: &'a AuthenticationService,
}

impl<'a> DeviceRegistry<'a> {
    pub(super) fn new(
        pool: &'a PgPool,
        transaction: &'a AuthTransaction,
        service: &'a AuthenticationService,
    ) -> Self {
        Self {
            pool,
            transaction,
            service,
        }
    }

    async fn lock_names(&self, user: Uuid) -> Result<(), AuthenticationError> {
        let mut guard = self.transaction.lock().await;
        lock_device_names(
            guard.as_mut().expect("active auth transaction"),
            user,
        )
        .await?;
        Ok(())
    }

    /// Called only after password authentication or an approved TV redemption.
    /// A normal live fingerprint is handled in place by DeviceTrustService.
    /// An app update can change the fingerprint even when the client UUID
    /// stays the same. Start fresh in that case, without copying PIN trust.
    pub(super) async fn replace_matching(
        &self,
        user: Uuid,
        fingerprint: &DeviceFingerprint,
        proposed: &str,
        metadata: &DeviceSessionClientMetadata,
    ) -> Result<(), AuthenticationError> {
        let Some(client) = metadata.metadata.as_ref().and_then(client_id)
        else {
            return Ok(());
        };
        let claim = {
            let mut guard = self.transaction.lock().await;
            matching_name(
                guard.as_mut().expect("active auth transaction"),
                user,
                client,
                fingerprint,
                proposed,
            )
            .await?
        };
        let Some(claim) = claim else {
            return Ok(());
        };
        let old = self
            .service
            .session_repo
            .find_by_id(claim.previous)
            .await?
            .ok_or(AuthenticationError::DeviceNotFound)?;
        if !same_device(&old, fingerprint, client, metadata) {
            return Ok(());
        }
        self.remove(&old, "device_replaced", AuthEventContext::default())
            .await?;
        if let Some(current) = claim.current {
            let mut guard = self.transaction.lock().await;
            let tx = guard.as_mut().expect("active auth transaction");
            rename_registration(tx.transaction_mut(), user, current, proposed)
                .await?;
        }
        Ok(())
    }

    async fn remove(
        &self,
        device: &DeviceSession,
        reason: &str,
        mut context: AuthEventContext,
    ) -> Result<(), AuthenticationError> {
        // FK cleanup clears the audit event's link. Preserve the registration
        // identifier and reason without retaining keys, names or fingerprints.
        context.insert_metadata("registration_id", json!(device.id()));
        context.insert_metadata("reason", json!(reason));
        self.service
            .publish_events(
                vec![AuthEvent::DeviceRevoked {
                    session_id: device.id(),
                    user_id: device.user_id(),
                    timestamp: Utc::now(),
                }],
                context,
            )
            .await?;
        if !device.is_revoked() {
            self.release(device.user_id(), client_id(device.metadata()))
                .await?;
        }
        let mut guard = self.transaction.lock().await;
        delete_registration(
            guard.as_mut().expect("active auth transaction"),
            device.user_id(),
            device.id(),
        )
        .await?;
        Ok(())
    }

    /// Release channel mode once for the whole account, including when
    /// there is no longer a corresponding remembered device.
    pub(super) async fn revoke_all(
        &self,
        account: Uuid,
        reason: &str,
    ) -> Result<(), AuthenticationError> {
        let mut notices = Vec::new();
        for device in self.service.session_repo.find_by_user_id(account).await?
        {
            if device.is_revoked() {
                continue;
            }
            if let Some(client) = client_id(device.metadata()) {
                notices.push(AuthDeviceRevocation { account, client });
            }
            self.service
                .revoke_device_inner(device, Some(reason.into()), None)
                .await?;
        }
        self.release(account, None).await?;
        let mut guard = self.transaction.lock().await;
        guard
            .as_mut()
            .expect("active auth transaction")
            .notices
            .extend(notices);
        Ok(())
    }

    pub(super) async fn revoke(
        &self,
        device: DeviceSession,
        reason: Option<String>,
        context: Option<AuthEventContext>,
    ) -> Result<(), AuthenticationError> {
        let user = device.user_id();
        let client = client_id(device.metadata());
        if device.is_revoked() {
            return Ok(());
        }
        self.service
            .revoke_device_inner(device, reason, context)
            .await?;
        self.release(user, client).await
    }

    async fn release(
        &self,
        user: Uuid,
        client: Option<Uuid>,
    ) -> Result<(), AuthenticationError> {
        let mut guard = self.transaction.lock().await;
        let tx = guard.as_mut().expect("active auth transaction");
        let channels = PostgresChannelRepository::new(self.pool.clone());
        if let Some(client) = client {
            channels
                .release_device_in_transaction(
                    tx.transaction_mut(),
                    user,
                    client,
                )
                .await
                .map_err(anyhow::Error::from)?;
            // Saving a revocation or cascading a delete can leave no changed
            // session rows for the usual observer. Notify only after commit.
            tx.notices.push(AuthDeviceRevocation {
                account: user,
                client,
            });
        } else {
            // A legacy registration lacks a client UUID. Pause channel mode
            // without invalidating another device's credentials or saved cursor.
            channels
                .release_user_in_transaction(tx.transaction_mut(), user)
                .await
                .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }
}

fn client_id(metadata: &Value) -> Option<Uuid> {
    Uuid::parse_str(metadata.get("device_id")?.as_str()?)
        .ok()
        .filter(|id| !id.is_nil())
}

fn same_device(
    old: &DeviceSession,
    fingerprint: &DeviceFingerprint,
    client: Uuid,
    metadata: &DeviceSessionClientMetadata,
) -> bool {
    if old.device_fingerprint().as_str() == fingerprint.as_str() {
        return true;
    }
    client_id(old.metadata()) == Some(client)
        && old.platform() == metadata.platform.as_deref()
        && old
            .hardware_id()
            .zip(metadata.hardware_id.as_deref())
            .is_none_or(|(a, b)| a == b)
        && old
            .device_public_key()
            .zip(metadata.device_public_key.as_deref())
            .is_none_or(|(a, b)| {
                a == b
                    && old.device_key_alg()
                        == metadata.device_key_alg.as_deref()
            })
}
