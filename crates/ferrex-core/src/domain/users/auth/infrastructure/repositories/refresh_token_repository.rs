use super::connection::AuthConnection;
use anyhow::{Context, Result};
use async_trait::async_trait;
use sqlx::PgPool;
use std::fmt;
use uuid::Uuid;

use crate::domain::users::auth::domain::repositories::{
    RefreshTokenRecord, RefreshTokenRepository,
};
use crate::domain::users::auth::domain::value_objects::{
    RefreshToken, RevocationReason, SessionScope,
};

pub struct PostgresRefreshTokenRepository {
    pool: AuthConnection,
}

impl fmt::Debug for PostgresRefreshTokenRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresRefreshTokenRepository").finish()
    }
}

impl PostgresRefreshTokenRepository {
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
impl RefreshTokenRepository for PostgresRefreshTokenRepository {
    async fn session_ids_for_family(
        &self,
        owner: Uuid,
        family: Uuid,
    ) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar!("SELECT DISTINCT session_id AS \"session_id!\" FROM auth_refresh_tokens WHERE user_id=$1 AND family_id=$2 AND session_id IS NOT NULL",owner,family).fetch_all(&mut *self.pool.acquire().await?).await?)
    }

    async fn insert_refresh_token(
        &self,
        token_hash: &str,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        session_id: Option<Uuid>,
        issued_at: chrono::DateTime<chrono::Utc>,
        expires_at: chrono::DateTime<chrono::Utc>,
        family_id: Uuid,
        generation: i32,
        origin_scope: SessionScope,
    ) -> Result<Uuid> {
        let scope_str = origin_scope.as_str();
        let record = sqlx::query!(
            r#"
            INSERT INTO auth_refresh_tokens (
                user_id,
                device_session_id,
                session_id,
                token_hash,
                issued_at,
                expires_at,
                metadata,
                device_name,
                family_id,
                generation,
                origin_scope
            )
            VALUES ($1, $2, $3, $4, $5, $6, '{}'::jsonb, NULL, $7, $8, $9)
            RETURNING id
            "#,
            user_id,
            device_session_id,
            session_id,
            token_hash,
            issued_at,
            expires_at,
            family_id,
            generation,
            scope_str
        )
        .fetch_one(&mut *self.pool.acquire().await?)
        .await?;

        Ok(record.id)
    }

    async fn get_active_refresh_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<RefreshTokenRecord>> {
        let row = sqlx::query!(
            r#"
            SELECT
                id,
                user_id,
                device_session_id,
                session_id,
                token_hash,
                issued_at,
                expires_at,
                revoked,
                revoked_reason,
                family_id,
                generation AS "generation?",
                used_count AS "used_count?",
                origin_scope
            FROM auth_refresh_tokens
            WHERE token_hash = $1
            "#,
            token_hash
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        Ok(row
            .map(|row| -> Result<_> {
                let family_id =
                    row.family_id.context("refresh token missing family_id")?;

                let generation: u32 = row
                    .generation
                    .unwrap_or(1)
                    .try_into()
                    .context("refresh token generation overflow")?;

                let token = RefreshToken::from_value(
                    row.token_hash,
                    row.issued_at,
                    row.expires_at,
                    family_id,
                    generation,
                )
                .context("failed to hydrate refresh token from database")?;

                let origin_scope = match row.origin_scope.as_str() {
                    "full" => SessionScope::Full,
                    "playback" => SessionScope::Playback,
                    other => {
                        return Err(anyhow::anyhow!(format!(
                            "invalid origin_scope: {other}"
                        )));
                    }
                };

                Ok(RefreshTokenRecord {
                    id: row.id,
                    user_id: row.user_id,
                    device_session_id: row.device_session_id,
                    session_id: row.session_id,
                    token,
                    revoked: row.revoked,
                    revoked_reason: row.revoked_reason,
                    used_count: row.used_count.unwrap_or_default(),
                    origin_scope,
                })
            })
            .transpose()?)
    }

    async fn mark_used(
        &self,
        token_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        let result = sqlx::query!(
            r#"
            UPDATE auth_refresh_tokens
            SET used_at = NOW(),
                used_count = used_count + 1,
                revoked = TRUE,
                revoked_at = NOW(),
                revoked_reason = COALESCE(revoked_reason, $2)
            WHERE id = $1 AND revoked = FALSE
            "#,
            token_id,
            reason.as_str()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        anyhow::ensure!(
            result.rows_affected() == 1,
            "refresh token was already consumed"
        );
        Ok(())
    }

    async fn unused_session_after(
        &self,
        used_up: &RefreshToken,
    ) -> Result<Option<Uuid>> {
        let next = i32::try_from(used_up.generation())? + 1;
        // Locked, so that the first use of this session either shows by now or
        // waits until this renewal has ended the session.
        let session = sqlx::query_scalar!(
            r#"
            SELECT s.id
            FROM auth_refresh_tokens t
            JOIN auth_sessions s ON s.id = t.session_id
            WHERE t.family_id = $1
              AND t.generation = $2
              AND t.revoked = FALSE
              AND s.revoked = FALSE
              AND s.metadata->'ferrex_unused_v1' IS NOT NULL
            FOR NO KEY UPDATE OF s
            "#,
            used_up.family_id(),
            next
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        Ok(session)
    }

    async fn revoke_family(
        &self,
        family_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_refresh_tokens
            SET revoked = TRUE,
                revoked_at = NOW(),
                revoked_reason = COALESCE(revoked_reason, $2)
            WHERE family_id = $1 AND revoked = FALSE
            "#,
            family_id,
            reason.as_str()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }

    async fn revoke_for_user(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_refresh_tokens
            SET revoked = TRUE,
                revoked_at = NOW(),
                revoked_reason = COALESCE(revoked_reason, $2)
            WHERE user_id = $1
              AND revoked = FALSE
            "#,
            user_id,
            reason.as_str()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }

    async fn revoke_for_device(
        &self,
        device_session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_refresh_tokens
            SET revoked = TRUE,
                revoked_at = NOW(),
                revoked_reason = COALESCE(revoked_reason, $2)
            WHERE device_session_id = $1
              AND revoked = FALSE
            "#,
            device_session_id,
            reason.as_str()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }

    async fn revoke_for_session(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_refresh_tokens
            SET revoked = TRUE,
                revoked_at = NOW(),
                revoked_reason = COALESCE(revoked_reason, $2)
            WHERE session_id = $1
              AND revoked = FALSE
            "#,
            session_id,
            reason.as_str()
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }
}
