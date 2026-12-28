use super::connection::AuthConnection;
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::fmt;
use uuid::Uuid;

use crate::domain::users::auth::domain::repositories::{
    AuthSessionLookup, AuthSessionRecord, AuthSessionRepository,
    PlaybackGrantRecord,
};
use crate::domain::users::auth::domain::value_objects::{
    RevocationReason, SessionScope,
};

pub struct PostgresAuthSessionRepository {
    pool: AuthConnection,
    revocations: crate::domain::users::auth::domain::services::AuthRevocations,
}

impl fmt::Debug for PostgresAuthSessionRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresAuthSessionRepository").finish()
    }
}

/// The sessions one revocation statement targets.
#[derive(Clone, Copy)]
enum RevokeTarget<'a> {
    TokenHash(&'a str),
    User(Uuid),
    Device(Uuid),
    Session(Uuid),
    Tickets(Uuid),
}

impl PostgresAuthSessionRepository {
    pub(crate) fn with_connection(pool: AuthConnection) -> Self {
        Self {
            pool,
            revocations: Default::default(),
        }
    }

    pub fn new(pool: PgPool) -> Self {
        Self {
            pool: AuthConnection::Pool(pool),
            revocations: Default::default(),
        }
    }

    pub fn with_revocations(
        mut self,
        revocations: crate::domain::users::auth::domain::services::AuthRevocations,
    ) -> Self {
        self.revocations = revocations;
        self
    }
    async fn revoke(
        &self,
        target: RevokeTarget<'_>,
        reason: RevocationReason,
    ) -> Result<()> {
        // SessionReplaced is also the ordinary refresh implementation detail;
        // Rotation and replacement do not invalidate an authenticated live link.
        let mut connection = self.pool.acquire().await?;
        // One statement per target predicate ($1 target, $2 reason); every
        // variant revokes and reports exactly as the shared shape below.
        macro_rules! revoke_where {
            ($predicate:tt, $target:expr) => {
                sqlx::query!(
                    "WITH revoked AS (UPDATE auth_sessions SET revoked=TRUE, revoked_at=NOW(), revoked_reason=COALESCE(revoked_reason,$2) WHERE "
                        + $predicate
                        + r#" AND revoked=FALSE RETURNING user_id, device_session_id) SELECT DISTINCT r.user_id AS "user_id?", d.metadata->>'device_id' AS "client?" FROM revoked r JOIN auth_device_sessions d ON d.id=r.device_session_id AND d.user_id=r.user_id"#,
                    $target,
                    reason.as_str()
                )
                .fetch_all(&mut *connection)
                .await?
                .into_iter()
                .map(|row| (row.user_id, row.client))
                .collect::<Vec<_>>()
            };
        }
        let rows: Vec<(Option<Uuid>, Option<String>)> = match target {
            RevokeTarget::TokenHash(hash) => {
                revoke_where!("session_token_hash=$1", hash)
            }
            RevokeTarget::User(user_id) => {
                // A provider sign-in code may be in transit when the account
                // signs out everywhere. Keep the identity but retire those
                // unredeemed grants along with the sessions.
                sqlx::query!(
                    "UPDATE user_credentials SET oidc_link = $2
                         WHERE user_id = $1 AND oidc_link IS NOT NULL",
                    user_id,
                    Uuid::new_v4()
                )
                .execute(&mut *connection)
                .await?;
                revoke_where!("user_id=$1", user_id)
            }
            RevokeTarget::Device(device_session_id) => revoke_where!(
                "device_session_id=$1 AND ($2 <> 'replaced_by_new_token' OR scope='full')",
                device_session_id
            ),
            RevokeTarget::Session(session_id) => {
                revoke_where!("id=$1", session_id)
            }
            RevokeTarget::Tickets(user_id) => revoke_where!(
                "user_id=$1 AND scope='playback' AND device_session_id IS NULL AND metadata->'ferrex_playback_grant_v1' IS NULL",
                user_id
            ),
        };
        if !matches!(
            reason,
            RevocationReason::Rotation | RevocationReason::SessionReplaced
        ) {
            let notices=rows.into_iter().filter_map(|(user_id, client)| {
                Some(crate::domain::users::auth::domain::services::AuthDeviceRevocation { account: user_id?, client: Uuid::parse_str(client.as_deref()?).ok()? })
            }).collect();
            connection.committed_notices(notices, &self.revocations);
        }
        Ok(())
    }

    fn scope_from_str(&self, scope: &str) -> Result<SessionScope> {
        SessionScope::try_from(scope)
            .map_err(|_| anyhow!("invalid session scope in database"))
    }

    #[allow(clippy::too_many_arguments)]
    fn map_row(
        &self,
        id: Uuid,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        scope: String,
        created_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
        last_activity: DateTime<Utc>,
        ip_address: Option<String>,
        user_agent: Option<String>,
        metadata: Value,
        revoked: bool,
    ) -> Result<AuthSessionRecord> {
        Ok(AuthSessionRecord {
            id,
            user_id,
            device_session_id,
            scope: self.scope_from_str(scope.as_str())?,
            created_at,
            expires_at,
            last_activity,
            ip_address,
            user_agent,
            metadata,
            revoked,
        })
    }
}

const AUTH_SESSION_TOUCH_MIN_INTERVAL_SECS: i64 = 30;

#[async_trait]
impl AuthSessionRepository for PostgresAuthSessionRepository {
    async fn mark_pin_authenticated(
        &self,
        session_id: Uuid,
        user_id: Uuid,
        device_session_id: Uuid,
    ) -> Result<()> {
        let updated = sqlx::query!(
            r#"
            UPDATE auth_sessions
            SET metadata = jsonb_set(metadata, '{ferrex_pin_login_v1}', 'true'::jsonb)
            WHERE id = $1 AND user_id = $2 AND device_session_id = $3
              AND scope = 'playback' AND revoked = FALSE AND revoked_at IS NULL
            "#,
            session_id,
            user_id,
            device_session_id,
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(anyhow!("PIN session provenance target is invalid"));
        }
        Ok(())
    }

    async fn mark_unused(&self, session_id: Uuid) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_sessions
            SET metadata = jsonb_set(metadata, '{ferrex_unused_v1}', 'true'::jsonb)
            WHERE id = $1
            "#,
            session_id
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }

    async fn find_by_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<AuthSessionRecord>> {
        let record = sqlx::query!(
            r#"
            SELECT
                id,
                user_id,
                device_session_id,
                scope,
                created_at,
                expires_at,
                last_activity,
                host(ip_address) AS ip_address,
                user_agent,
                metadata,
                revoked
            FROM auth_sessions
            WHERE id = $1
            "#,
            session_id
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        Ok(record
            .map(|row| {
                self.map_row(
                    row.id,
                    row.user_id,
                    row.device_session_id,
                    row.scope,
                    row.created_at,
                    row.expires_at,
                    row.last_activity,
                    row.ip_address,
                    row.user_agent,
                    row.metadata,
                    row.revoked,
                )
            })
            .transpose()?)
    }

    async fn insert_session(
        &self,
        user_id: Uuid,
        device_session_id: Option<Uuid>,
        scope: SessionScope,
        token_hash: &str,
        created_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<Uuid> {
        let record = sqlx::query!(
            r#"
            INSERT INTO auth_sessions (
                user_id,
                device_session_id,
                scope,
                session_token_hash,
                created_at,
                expires_at,
                last_activity,
                metadata
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, '{}'::jsonb)
            RETURNING id
            "#,
            user_id,
            device_session_id,
            scope.as_str(),
            token_hash,
            created_at,
            expires_at,
            created_at
        )
        .fetch_one(&mut *self.pool.acquire().await?)
        .await?;

        Ok(record.id)
    }

    async fn revoke_by_hash(
        &self,
        token_hash: &str,
        reason: RevocationReason,
    ) -> Result<()> {
        self.revoke(RevokeTarget::TokenHash(token_hash), reason)
            .await
    }

    async fn find_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<AuthSessionLookup>> {
        // `needs_touch` mirrors the guard in `touch` and is evaluated with the
        // database clock, so skipping the UPDATE when it is false changes no
        // row: within the interval that UPDATE would match zero rows anyway.
        let row = sqlx::query!(
            r#"
            SELECT
                id,
                user_id,
                device_session_id,
                scope,
                created_at,
                expires_at,
                last_activity,
                host(ip_address) AS ip_address,
                user_agent,
                metadata,
                revoked,
                (last_activity < (NOW() - make_interval(secs => $2))
                    OR metadata->'ferrex_unused_v1' IS NOT NULL)
                    AS "needs_touch!"
            FROM auth_sessions
            WHERE session_token_hash = $1
            LIMIT 1
            "#,
            token_hash,
            AUTH_SESSION_TOUCH_MIN_INTERVAL_SECS as f64
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        let record = self.map_row(
            row.id,
            row.user_id,
            row.device_session_id,
            row.scope,
            row.created_at,
            row.expires_at,
            row.last_activity,
            row.ip_address,
            row.user_agent,
            row.metadata,
            row.revoked,
        )?;
        Ok(Some(AuthSessionLookup {
            record,
            needs_touch: row.needs_touch,
        }))
    }

    async fn touch(&self, session_id: Uuid) -> Result<()> {
        sqlx::query!(
            r#"
            UPDATE auth_sessions
            SET last_activity = NOW(),
                metadata = metadata - 'ferrex_unused_v1'
            WHERE id = $1
              AND (last_activity < (NOW() - make_interval(secs => $2))
                   OR metadata->'ferrex_unused_v1' IS NOT NULL)
            "#,
            session_id,
            AUTH_SESSION_TOUCH_MIN_INTERVAL_SECS as f64
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;

        Ok(())
    }

    async fn list_by_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<AuthSessionRecord>> {
        let rows = sqlx::query!(
            r#"
            SELECT
                id,
                user_id,
                device_session_id,
                scope,
                created_at,
                expires_at,
                last_activity,
                host(ip_address) AS ip_address,
                user_agent,
                metadata,
                revoked
            FROM auth_sessions
            WHERE user_id = $1
            ORDER BY created_at DESC
            "#,
            user_id
        )
        .fetch_all(&mut *self.pool.acquire().await?)
        .await?;

        rows.into_iter()
            .map(|row| {
                self.map_row(
                    row.id,
                    row.user_id,
                    row.device_session_id,
                    row.scope,
                    row.created_at,
                    row.expires_at,
                    row.last_activity,
                    row.ip_address,
                    row.user_agent,
                    row.metadata,
                    row.revoked,
                )
            })
            .collect()
    }

    async fn revoke_by_user(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        self.revoke(RevokeTarget::User(user_id), reason).await
    }

    async fn revoke_by_device(
        &self,
        device_session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        self.revoke(RevokeTarget::Device(device_session_id), reason)
            .await
    }

    async fn revoke_by_id(
        &self,
        session_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        self.revoke(RevokeTarget::Session(session_id), reason).await
    }

    async fn revoke_tickets(
        &self,
        user_id: Uuid,
        reason: RevocationReason,
    ) -> Result<()> {
        self.revoke(RevokeTarget::Tickets(user_id), reason).await
    }

    async fn find_live_playback_grant(
        &self,
        user_id: Uuid,
        parent_session_id: Uuid,
        media_id: Uuid,
    ) -> Result<Option<Uuid>> {
        let grant = sqlx::query_scalar!(
            r#"
            SELECT id
            FROM auth_sessions
            WHERE user_id = $1
              AND scope = 'playback'
              AND revoked = FALSE
              AND revoked_at IS NULL
              AND expires_at > NOW()
              AND metadata->'ferrex_playback_grant_v1'->>'parent' = $2
              AND metadata->'ferrex_playback_grant_v1'->>'media' = $3
            ORDER BY expires_at DESC
            LIMIT 1
            "#,
            user_id,
            parent_session_id.to_string(),
            media_id.to_string(),
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;
        Ok(grant)
    }

    async fn extend_playback_grant(
        &self,
        grant_id: Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>> {
        // One statement: the liveness predicates and the update are atomic
        // with respect to a concurrent revocation or expiry.
        let extended = sqlx::query_scalar!(
            r#"
            UPDATE auth_sessions
            SET expires_at = GREATEST(expires_at, $3)
            WHERE id = $1
              AND session_token_hash = $2
              AND scope = 'playback'
              AND revoked = FALSE
              AND revoked_at IS NULL
              AND expires_at > NOW()
            RETURNING expires_at
            "#,
            grant_id,
            token_hash,
            expires_at,
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;
        Ok(extended)
    }

    async fn insert_playback_grant(
        &self,
        grant: PlaybackGrantRecord<'_>,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            INSERT INTO auth_sessions (
                id,
                user_id,
                device_session_id,
                scope,
                session_token_hash,
                created_at,
                expires_at,
                last_activity,
                metadata
            )
            VALUES (
                $1, $2, $3, 'playback', $4, $5, $6, $5,
                jsonb_build_object(
                    'ferrex_playback_grant_v1',
                    jsonb_build_object('parent', $7::text, 'media', $8::text)
                )
            )
            "#,
            grant.id,
            grant.user_id,
            grant.device_session_id,
            grant.token_hash,
            grant.created_at,
            grant.expires_at,
            grant.parent_session_id.to_string(),
            grant.media_id.to_string(),
        )
        .execute(&mut *self.pool.acquire().await?)
        .await?;
        Ok(())
    }
}
