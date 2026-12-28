use super::connection::AuthConnection;
use anyhow::Result;
use async_trait::async_trait;
use sqlx::PgPool;
use std::fmt;
use uuid::Uuid;

use crate::domain::users::auth::domain::aggregates::UserAuthentication;
use crate::domain::users::auth::domain::repositories::UserAuthenticationRepository;
use crate::domain::users::auth::domain::value_objects::PinCode;
use std::collections::HashMap;

pub struct PostgresUserAuthRepository {
    pool: AuthConnection,
}

impl fmt::Debug for PostgresUserAuthRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresUserAuthRepository").finish()
    }
}

impl PostgresUserAuthRepository {
    pub(crate) fn with_connection(pool: AuthConnection) -> Self {
        Self { pool }
    }

    pub fn new(pool: PgPool) -> Self {
        Self {
            pool: AuthConnection::Pool(pool),
        }
    }
}

#[async_trait]
impl UserAuthenticationRepository for PostgresUserAuthRepository {
    async fn find_by_id(
        &self,
        user_id: Uuid,
    ) -> Result<Option<UserAuthentication>> {
        let user = sqlx::query!(
            r#"
            SELECT
                u.id,
                u.username,
                u.is_active,
                u.is_locked,
                u.failed_login_attempts,
                u.locked_until,
                u.last_login,
                uc.password_hash,
                uc.totp_secret IS NOT NULL AS "has_authenticator!",
                uc.pin_hash,
                uc.pin_client_salt,
                uc.pin_updated_at
            FROM users u
            INNER JOIN user_credentials uc ON u.id = uc.user_id
            WHERE u.id = $1
            "#,
            user_id
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        match user {
            Some(row) => {
                let failed_attempts =
                    row.failed_login_attempts.clamp(0, u8::MAX as i16) as u8;

                let user_auth = UserAuthentication::hydrate(
                    row.id,
                    row.username,
                    row.password_hash,
                    row.has_authenticator,
                    row.is_active,
                    row.is_locked,
                    failed_attempts,
                    row.locked_until,
                    row.pin_hash.map(PinCode::from_hash),
                    row.pin_updated_at,
                    row.pin_client_salt,
                    HashMap::new(),
                    row.last_login,
                );
                Ok(Some(user_auth))
            }
            None => Ok(None),
        }
    }

    async fn find_by_username(
        &self,
        username: &str,
    ) -> Result<Option<UserAuthentication>> {
        // Names are kept in small letters, and a phone begins one with a
        // capital letter by itself.
        let username = username.trim().to_lowercase();
        let user = sqlx::query!(
            r#"
            SELECT
                u.id,
                u.username,
                u.is_active,
                u.is_locked,
                u.failed_login_attempts,
                u.locked_until,
                u.last_login,
                uc.password_hash,
                uc.totp_secret IS NOT NULL AS "has_authenticator!",
                uc.pin_hash,
                uc.pin_client_salt,
                uc.pin_updated_at
            FROM users u
            INNER JOIN user_credentials uc ON u.id = uc.user_id
            WHERE u.username = $1
            "#,
            username.as_str()
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        match user {
            Some(row) => {
                let failed_attempts =
                    row.failed_login_attempts.clamp(0, u8::MAX as i16) as u8;

                let user_auth = UserAuthentication::hydrate(
                    row.id,
                    row.username,
                    row.password_hash,
                    row.has_authenticator,
                    row.is_active,
                    row.is_locked,
                    failed_attempts,
                    row.locked_until,
                    row.pin_hash.map(PinCode::from_hash),
                    row.pin_updated_at,
                    row.pin_client_salt,
                    HashMap::new(),
                    row.last_login,
                );
                Ok(Some(user_auth))
            }
            None => Ok(None),
        }
    }

    async fn save(&self, user_auth: &UserAuthentication) -> Result<()> {
        // For now, we only update the password hash if it has changed
        // Full implementation would handle all fields and device sessions

        let user_id = user_auth.user_id();

        sqlx::query!(
            r#"
            UPDATE user_credentials
            SET password_hash = $2,
                pin_hash = $3,
                pin_client_salt = $4,
                pin_updated_at = $5,
                updated_at = NOW()
            WHERE user_id = $1
            "#,
            user_id,
            user_auth.password_hash(),
            user_auth.pin_hash(),
            user_auth.pin_client_salt(),
            user_auth.pin_updated_at()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        sqlx::query!(
            r#"
            UPDATE users
            SET is_active = $2,
                is_locked = $3,
                failed_login_attempts = $4,
                locked_until = $5,
                last_login = $6,
                updated_at = NOW()
            WHERE id = $1
            "#,
            user_id,
            user_auth.is_active(),
            user_auth.is_locked(),
            i16::from(user_auth.failed_login_attempts()),
            user_auth.locked_until(),
            user_auth.last_login()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }
}
