//! Transaction boundary for the PostgreSQL-backed authentication service.
//! A user-row lock serializes issuance with rotation, logout and password changes
//! across server processes, without holding a database-wide or process-wide lock.
use super::{AuthenticationError, AuthenticationService};
use crate::domain::users::auth::infrastructure::repositories::{
    PostgresAuthEventRepository, PostgresAuthSessionRepository,
    PostgresDeviceChallengeRepository, PostgresDeviceSessionRepository,
    PostgresRefreshTokenRepository, PostgresUserAuthRepository,
    connection::{AuthConnection, AuthTransaction},
};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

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
