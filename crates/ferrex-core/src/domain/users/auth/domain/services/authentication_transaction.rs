//! Transaction boundary for the PostgreSQL-backed authentication service.
//! A user-row lock serializes issuance with rotation, logout and password changes
//! across server processes, without holding a database-wide or process-wide lock.
use super::{AuthenticationError, AuthenticationService};
use crate::domain::{
    server_changes::{Author, Change, Target},
    users::auth::{
        domain::value_objects::RevocationReason,
        infrastructure::repositories::{
            PostgresAuthEventRepository, PostgresAuthSessionRepository,
            PostgresDeviceChallengeRepository, PostgresDeviceSessionRepository,
            PostgresRefreshTokenRepository, PostgresUserAuthRepository,
            connection::{AuthConnection, AuthTransaction},
        },
    },
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

/// Publish deferred device notices only when the database commits.
pub(super) async fn commit(
    tx: AuthTransaction,
) -> Result<(), AuthenticationError> {
    tx.lock()
        .await
        .take()
        .expect("active auth transaction")
        .commit()
        .await
        .map_err(anyhow::Error::from)?;
    Ok(())
}

/// Records what an administrator does to somebody's sign-ins, together with
/// it. `change` gets the account by the name it has.
pub(super) async fn record(
    transaction: &AuthTransaction,
    author: &Author,
    user_id: Uuid,
    change: impl FnOnce(Target) -> Change,
) -> Result<(), AuthenticationError> {
    let mut guard = transaction.lock().await;
    let connection = &mut **guard.as_mut().expect("active auth transaction");
    let user = Target::find_user(&mut *connection, user_id)
        .await
        .map_err(anyhow::Error::from)?;
    author
        .record(connection, change(user))
        .await
        .map_err(anyhow::Error::from)?;
    Ok(())
}

impl AuthenticationService {
    /// Enable atomic PostgreSQL auth operations. Production constructors must use
    /// this with the same pool as their repositories.
    pub fn with_transaction_pool(mut self, pool: sqlx::PgPool) -> Self {
        self.transaction_pool = Some(pool);
        self
    }

    pub(super) async fn begin_user_transaction(
        &self,
        user_id: Uuid,
    ) -> Result<(Self, AuthTransaction), AuthenticationError> {
        let mut transaction = self
            .transaction_pool
            .as_ref()
            .expect("transaction pool configured")
            .begin()
            .await
            .map_err(anyhow::Error::from)?;
        let user = sqlx::query_scalar!(
            "SELECT id FROM users WHERE id = $1 FOR UPDATE",
            user_id,
        )
        .fetch_optional(&mut *transaction)
        .await
        .map_err(anyhow::Error::from)?;
        if user.is_none() {
            return Err(AuthenticationError::UserNotFound);
        }
        let transaction = Arc::new(Mutex::new(Some(crate::domain::users::auth::infrastructure::repositories::connection::CommittedAuthTransaction::new(transaction, self.revocations.clone()))));
        let service = self.in_transaction(transaction.clone());
        Ok((service, transaction))
    }

    /// Ends a session of somebody else, and records who did it.
    pub async fn end_session(
        &self,
        author: &Author,
        user_id: Uuid,
        session_id: Uuid,
    ) -> Result<(), AuthenticationError> {
        let (service, transaction) =
            self.begin_user_transaction(user_id).await?;
        let session = service
            .find_session_by_id(session_id)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;
        if session.user_id != user_id {
            return Err(AuthenticationError::InvalidCredentials);
        }
        let reason = RevocationReason::UserLogout;
        service
            .revoke_session_by_id_inner(session_id, reason)
            .await?;
        // Asking again for a session that has ended changes nothing.
        if !session.revoked {
            let device = match session.device_session_id {
                Some(id) => service.session_repo.find_by_id(id).await?,
                None => {
                    // A ticket to stream does not say which sign-in it is
                    // from. Whoever goes on elsewhere asks for another one.
                    let tickets = &service.session_store;
                    tickets.revoke_tickets(user_id, reason).await?;
                    None
                }
            };
            let device = device.map(|device| device.device_name().to_owned());
            record(&transaction, author, user_id, |user| {
                let mut summary = format!("Ended a session of {}", user.name());
                if let Some(device) = &device {
                    summary.push_str(&format!(" on {device}"));
                }
                Change::new("user.end_session", user, summary).before(json!({
                    "session_id": session_id,
                    "device": device,
                    "app": session.user_agent,
                    "address": session.ip_address,
                    "started_at": session.created_at,
                    "last_active_at": session.last_activity,
                }))
            })
            .await?;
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

    /// Share the caller's atomic account operation, including credential rotation
    /// and session revocation, without starting or committing a second transaction.
    pub(crate) fn in_transaction(&self, transaction: AuthTransaction) -> Self {
        let connection = AuthConnection::Transaction(transaction.clone());
        let mut service = Self::new(
            Arc::new(PostgresUserAuthRepository::with_connection(
                connection.clone(),
            )),
            Arc::new(PostgresDeviceSessionRepository::with_connection(
                connection.clone(),
                self.crypto.clone(),
            )),
            Arc::new(PostgresRefreshTokenRepository::with_connection(
                connection.clone(),
            )),
            Arc::new(PostgresAuthSessionRepository::with_connection(
                connection.clone(),
            )),
            self.crypto.clone(),
        );
        if self.event_repo.is_some() {
            service = service.with_event_repository(Arc::new(
                PostgresAuthEventRepository::with_connection(
                    connection.clone(),
                ),
            ));
        }
        if self.challenge_repo.is_some() {
            service = service.with_challenge_repository(Arc::new(
                PostgresDeviceChallengeRepository::with_connection(connection),
            ));
        }
        service.revocations = self.revocations.clone();
        service
    }
}
