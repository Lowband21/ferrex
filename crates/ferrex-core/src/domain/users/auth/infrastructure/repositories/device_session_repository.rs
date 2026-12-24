use super::connection::AuthConnection;
use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::{fmt, sync::Arc};
use uuid::Uuid;

use crate::domain::users::auth::AuthCrypto;
use crate::domain::users::auth::domain::aggregates::{
    DeviceSession, DeviceSessionHydration, DeviceStatus,
};
use crate::domain::users::auth::domain::repositories::{
    DevicePinStatus, DeviceSessionRepository,
};
use crate::domain::users::auth::domain::value_objects::{
    DeviceFingerprint, RevocationReason, SessionScope, SessionToken,
};

#[derive(sqlx::FromRow, Debug)]
struct DeviceSessionRecord {
    id: Uuid,
    user_id: Uuid,
    device_fingerprint: String,
    device_name: String,
    platform: Option<String>,
    app_version: Option<String>,
    hardware_id: Option<String>,
    device_public_key: Option<String>,
    device_key_alg: Option<String>,
    status: String,
    pin_configured: bool,
    failed_attempts: i16,
    locked_until: Option<DateTime<Utc>>,
    trusted_until: Option<DateTime<Utc>>,
    auto_login_enabled: bool,
    first_authenticated_by: Uuid,
    first_authenticated_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    last_activity: DateTime<Utc>,
    metadata: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    revoked_by: Option<Uuid>,
    revoked_at: Option<DateTime<Utc>>,
    revoked_reason: Option<String>,
    session_token_hash: Option<String>,
    session_created_at: Option<DateTime<Utc>>,
    session_expires_at: Option<DateTime<Utc>>,
}

pub struct PostgresDeviceSessionRepository {
    pool: AuthConnection,
    crypto: Arc<AuthCrypto>,
}

impl fmt::Debug for PostgresDeviceSessionRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresDeviceSessionRepository").finish()
    }
}

impl PostgresDeviceSessionRepository {
    pub(crate) fn with_connection(
        pool: AuthConnection,
        crypto: Arc<AuthCrypto>,
    ) -> Self {
        Self { pool, crypto }
    }

    pub fn new(pool: PgPool, crypto: Arc<AuthCrypto>) -> Self {
        Self {
            pool: AuthConnection::Pool(pool),
            crypto,
        }
    }
}

#[async_trait]
impl DeviceSessionRepository for PostgresDeviceSessionRepository {
    async fn find_by_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<DeviceSession>> {
        let record = sqlx::query_as!(
            DeviceSessionRecord,
            r#"
            SELECT
                ds.id,
                ds.user_id,
                ds.device_fingerprint,
                ds.device_name,
                ds.platform,
                ds.app_version,
                ds.hardware_id,
                ds.device_public_key,
                ds.device_key_alg::text AS "device_key_alg?",
                ds.status::text AS "status!",
                (uc.pin_hash IS NOT NULL) AS "pin_configured!",
                ds.failed_attempts,
                ds.locked_until,
                ds.trusted_until,
                ds.auto_login_enabled,
                ds.first_authenticated_by,
                ds.first_authenticated_at,
                ds.last_seen_at,
                ds.last_activity,
                ds.metadata,
                ds.created_at,
                ds.updated_at,
                ds.revoked_by,
                ds.revoked_at,
                ds.revoked_reason,
                sess.session_token_hash AS "session_token_hash?",
                sess.created_at AS "session_created_at?",
                sess.expires_at AS "session_expires_at?"
            FROM auth_device_sessions ds
            INNER JOIN user_credentials uc ON uc.user_id = ds.user_id
            LEFT JOIN LATERAL (
                SELECT
                    s.session_token_hash,
                    s.created_at,
                    s.expires_at
                FROM auth_sessions s
                WHERE s.device_session_id = ds.id
                  AND s.revoked = FALSE
                  AND s.expires_at > NOW()
                ORDER BY s.created_at DESC
                LIMIT 1
            ) sess ON TRUE
            WHERE ds.id = $1
            "#,
            session_id
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        record.map(|row| self.hydrate_session(row)).transpose()
    }

    async fn find_by_user_and_fingerprint(
        &self,
        user_id: Uuid,
        fingerprint: &DeviceFingerprint,
    ) -> Result<Option<DeviceSession>> {
        let record = sqlx::query_as!(
            DeviceSessionRecord,
            r#"
            SELECT
                ds.id,
                ds.user_id,
                ds.device_fingerprint,
                ds.device_name,
                ds.platform,
                ds.app_version,
                ds.hardware_id,
                ds.device_public_key,
                ds.device_key_alg::text AS "device_key_alg?",
                ds.status::text AS "status!",
                (uc.pin_hash IS NOT NULL) AS "pin_configured!",
                ds.failed_attempts,
                ds.locked_until,
                ds.trusted_until,
                ds.auto_login_enabled,
                ds.first_authenticated_by,
                ds.first_authenticated_at,
                ds.last_seen_at,
                ds.last_activity,
                ds.metadata,
                ds.created_at,
                ds.updated_at,
                ds.revoked_by,
                ds.revoked_at,
                ds.revoked_reason,
                sess.session_token_hash AS "session_token_hash?",
                sess.created_at AS "session_created_at?",
                sess.expires_at AS "session_expires_at?"
            FROM auth_device_sessions ds
            INNER JOIN user_credentials uc ON uc.user_id = ds.user_id
            LEFT JOIN LATERAL (
                SELECT
                    s.session_token_hash,
                    s.created_at,
                    s.expires_at
                FROM auth_sessions s
                WHERE s.device_session_id = ds.id
                  AND s.revoked = FALSE
                  AND s.expires_at > NOW()
                ORDER BY s.created_at DESC
                LIMIT 1
            ) sess ON TRUE
            WHERE ds.user_id = $1
              AND ds.device_fingerprint = $2
            ORDER BY ds.revoked_at IS NULL DESC, ds.created_at DESC, ds.id DESC
            LIMIT 1
            "#,
            user_id,
            fingerprint.as_str()
        )
        .fetch_optional(&mut *self.pool.acquire().await?)
        .await?;

        record.map(|row| self.hydrate_session(row)).transpose()
    }

    async fn find_by_user_id(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<DeviceSession>> {
        let rows = sqlx::query_as!(
            DeviceSessionRecord,
            r#"
            SELECT
                ds.id,
                ds.user_id,
                ds.device_fingerprint,
                ds.device_name,
                ds.platform,
                ds.app_version,
                ds.hardware_id,
                ds.device_public_key,
                ds.device_key_alg::text AS "device_key_alg?",
                ds.status::text AS "status!",
                (uc.pin_hash IS NOT NULL) AS "pin_configured!",
                ds.failed_attempts,
                ds.locked_until,
                ds.trusted_until,
                ds.auto_login_enabled,
                ds.first_authenticated_by,
                ds.first_authenticated_at,
                ds.last_seen_at,
                ds.last_activity,
                ds.metadata,
                ds.created_at,
                ds.updated_at,
                ds.revoked_by,
                ds.revoked_at,
                ds.revoked_reason,
                sess.session_token_hash AS "session_token_hash?",
                sess.created_at AS "session_created_at?",
                sess.expires_at AS "session_expires_at?"
            FROM auth_device_sessions ds
            INNER JOIN user_credentials uc ON uc.user_id = ds.user_id
            LEFT JOIN LATERAL (
                SELECT
                    s.session_token_hash,
                    s.created_at,
                    s.expires_at
                FROM auth_sessions s
                WHERE s.device_session_id = ds.id
                  AND s.revoked = FALSE
                  AND s.expires_at > NOW()
                ORDER BY s.created_at DESC
                LIMIT 1
            ) sess ON TRUE
            WHERE ds.user_id = $1
            ORDER BY ds.created_at DESC
            "#,
            user_id
        )
        .fetch_all(&mut *self.pool.acquire().await?)
        .await?;

        rows.into_iter()
            .map(|row| self.hydrate_session(row))
            .collect()
    }

    async fn insert(&self, session: &DeviceSession) -> Result<()> {
        self.persist(session, true).await?;
        Ok(())
    }

    async fn save(&self, session: &DeviceSession) -> Result<Option<Uuid>> {
        self.persist(session, false).await
    }

    async fn exists_by_fingerprint(
        &self,
        fingerprint: &DeviceFingerprint,
    ) -> Result<bool> {
        let exists = sqlx::query!(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM auth_device_sessions
                WHERE device_fingerprint = $1
                  AND status = 'trusted'::auth_device_status
                  AND revoked_at IS NULL
                  AND (trusted_until IS NULL OR trusted_until > NOW())
            ) AS "exists!"
            "#,
            fingerprint.as_str()
        )
        .fetch_one(&mut *self.pool.acquire().await?)
        .await?;

        Ok(exists.exists)
    }

    async fn pin_status_by_fingerprint(
        &self,
        fingerprint: &DeviceFingerprint,
    ) -> Result<Vec<DevicePinStatus>> {
        let rows = sqlx::query!(
            r#"
            SELECT
                ds.user_id,
                COALESCE((uc.pin_hash IS NOT NULL), false) AS "has_pin!"
            FROM auth_device_sessions ds
            INNER JOIN user_credentials uc ON uc.user_id = ds.user_id
            WHERE ds.device_fingerprint = $1
              AND ds.status = 'trusted'::auth_device_status
              AND ds.revoked_at IS NULL
              AND (ds.trusted_until IS NULL OR ds.trusted_until > NOW())
            "#,
            fingerprint.as_str()
        )
        .fetch_all(&mut *self.pool.acquire().await?)
        .await?;

        Ok(rows
            .into_iter()
            .map(|row| DevicePinStatus {
                user_id: row.user_id,
                has_pin: row.has_pin,
            })
            .collect())
    }
}

impl PostgresDeviceSessionRepository {
    async fn persist(
        &self,
        session: &DeviceSession,
        registering: bool,
    ) -> Result<Option<Uuid>> {
        let status = status_to_db(session.status());
        let failed_attempts: i16 = session.failed_attempts().into();
        let metadata = session.metadata().clone();
        let mut connection = self.pool.acquire().await?;
        let mut names = sqlx::Connection::begin(&mut *connection).await?;
        lock_device_names(&mut names, session.user_id()).await?;
        let stored: Option<String> = sqlx::query_scalar!("SELECT device_name FROM auth_device_sessions WHERE id=$1 AND user_id=$2",
            session.id(), session.user_id()).fetch_optional(&mut *names).await?;
        // Removal and registration take this same lock. No stale PIN, activity
        // or trust write may use the upsert below to bring a removed row back.
        anyhow::ensure!(
            registering == stored.is_none(),
            "device registration changed"
        );
        let name = match stored {
            Some(name) => name, // A later login or stale aggregate cannot undo a rename.
            None => {
                available_name(
                    &mut names,
                    session.user_id(),
                    session.id(),
                    session.device_name(),
                )
                .await?
            }
        };

        sqlx::query!(
            r#"
            INSERT INTO auth_device_sessions (
                id,
                user_id,
                device_fingerprint,
                device_name,
                platform,
                app_version,
                hardware_id,
                device_public_key,
                device_key_alg,
                status,
                failed_attempts,
                locked_until,
                trusted_until,
                auto_login_enabled,
                first_authenticated_by,
                first_authenticated_at,
                last_seen_at,
                last_activity,
                metadata,
                created_at,
                updated_at,
                revoked_by,
                revoked_at,
                revoked_reason
            ) VALUES (
                $1,
                $2,
                $3,
                $4,
                $5,
                $6,
                $7,
                $8,
                ($9)::text::auth_device_key_alg,
                ($10)::text::auth_device_status,
                $11,
                $12,
                $13,
                $14,
                $15,
                $16,
                $17,
                $18,
                $19,
                $20,
                $21,
                $22,
                $23,
                $24
            )
            ON CONFLICT (id) DO UPDATE SET
                device_name = EXCLUDED.device_name,
                platform = EXCLUDED.platform,
                app_version = EXCLUDED.app_version,
                hardware_id = EXCLUDED.hardware_id,
                device_public_key = COALESCE(EXCLUDED.device_public_key, auth_device_sessions.device_public_key),
                device_key_alg = COALESCE(EXCLUDED.device_key_alg, auth_device_sessions.device_key_alg),
                status = EXCLUDED.status,
                failed_attempts = EXCLUDED.failed_attempts,
                locked_until = EXCLUDED.locked_until,
                trusted_until = EXCLUDED.trusted_until,
                auto_login_enabled = EXCLUDED.auto_login_enabled,
                first_authenticated_by = auth_device_sessions.first_authenticated_by,
                first_authenticated_at = auth_device_sessions.first_authenticated_at,
                last_seen_at = EXCLUDED.last_seen_at,
                last_activity = EXCLUDED.last_activity,
                metadata = EXCLUDED.metadata,
                updated_at = NOW(),
                revoked_at = CASE
                    WHEN EXCLUDED.status = 'revoked'::auth_device_status THEN
                        COALESCE(auth_device_sessions.revoked_at, EXCLUDED.revoked_at, NOW())
                    ELSE NULL
                END,
                revoked_by = CASE
                    WHEN EXCLUDED.status = 'revoked'::auth_device_status THEN
                        COALESCE(EXCLUDED.revoked_by, auth_device_sessions.revoked_by)
                    ELSE NULL
                END,
                revoked_reason = CASE
                    WHEN EXCLUDED.status = 'revoked'::auth_device_status THEN
                        COALESCE(EXCLUDED.revoked_reason, auth_device_sessions.revoked_reason)
                    ELSE NULL
                END
            "#,
            session.id(),
            session.user_id(),
            session.device_fingerprint().as_str(),
            name,
            session.platform(),
            session.app_version(),
            session.hardware_id(),
            session.device_public_key(),
            session.device_key_alg(),
            status,
            failed_attempts,
            session.locked_until(),
            session.trusted_until(),
            session.auto_login_enabled(),
            session.first_authenticated_by(),
            session.first_authenticated_at(),
            session.last_seen_at(),
            session.last_activity(),
            metadata,
            session.created_at(),
            session.updated_at(),
            session.revoked_by(),
            session.revoked_at(),
            session.revoked_reason()
        )
        .execute(&mut *names)
        .await?;
        names.commit().await?;
        drop(connection);

        let mut persisted_session_id = None;

        if matches!(session.status(), DeviceStatus::Revoked) {
            let reason = RevocationReason::DeviceRevoked.as_str();
            sqlx::query!(
                r#"
                UPDATE auth_sessions
                SET revoked = TRUE,
                    revoked_at = NOW(),
                    revoked_reason = COALESCE(revoked_reason, $2)
                WHERE device_session_id = $1
                  AND revoked = FALSE
                "#,
                session.id(),
                reason
            )
            .execute(&mut *self.pool.acquire().await?)
            .await?;
        } else if session.should_persist_session_token()
            && let Some(token) = session.session_token()
        {
            let token_hash = if is_hex_digest(token.as_str()) {
                token.as_str().to_string()
            } else {
                self.crypto.hash_token(token.as_str())
            };

            sqlx::query!(
                r#"
                UPDATE auth_sessions
                SET revoked = TRUE,
                    revoked_at = NOW(),
                    revoked_reason = COALESCE(revoked_reason, $2)
                WHERE device_session_id = $1
                  AND revoked = FALSE
                "#,
                session.id(),
                RevocationReason::SessionReplaced.as_str()
            )
            .execute(&mut *self.pool.acquire().await?)
            .await?;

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
                ON CONFLICT (session_token_hash) DO UPDATE
                SET expires_at = EXCLUDED.expires_at,
                    last_activity = EXCLUDED.last_activity,
                    scope = EXCLUDED.scope,
                    revoked = FALSE,
                    revoked_at = NULL,
                    revoked_reason = NULL,
                    metadata = EXCLUDED.metadata
                RETURNING id
                "#,
                session.user_id(),
                session.id(),
                SessionScope::Playback.as_str(),
                token_hash,
                token.created_at(),
                token.expires_at(),
                session.last_activity()
            )
            .fetch_one(&mut *self.pool.acquire().await?)
            .await?;

            persisted_session_id = Some(record.id);
        }

        Ok(persisted_session_id)
    }

    fn hydrate_session(
        &self,
        row: DeviceSessionRecord,
    ) -> Result<DeviceSession> {
        let DeviceSessionRecord {
            id,
            user_id,
            device_fingerprint,
            device_name,
            platform,
            app_version,
            hardware_id,
            device_public_key,
            device_key_alg,
            status: status_value,
            pin_configured,
            failed_attempts,
            locked_until,
            trusted_until,
            auto_login_enabled,
            first_authenticated_by,
            first_authenticated_at,
            last_seen_at,
            last_activity,
            metadata,
            created_at,
            updated_at,
            revoked_by,
            revoked_at,
            revoked_reason,
            session_token_hash,
            session_created_at,
            session_expires_at,
        } = row;

        let fingerprint = DeviceFingerprint::from_hash(device_fingerprint)
            .context("invalid device fingerprint stored in database")?;

        let session_token = match (
            session_token_hash,
            session_created_at,
            session_expires_at,
        ) {
            (Some(token), Some(created_at), Some(expires_at)) => Some(
                SessionToken::from_value(token, created_at, expires_at)
                    .context(
                        "failed to hydrate session token from database row",
                    )?,
            ),
            _ => None,
        };

        let status = status_from_db(&status_value)
            .context("invalid auth_device_sessions.status value")?;

        let failed_attempts: u8 = failed_attempts
            .try_into()
            .context("failed_attempts exceeds u8 range")?;

        Ok(DeviceSession::hydrate(DeviceSessionHydration {
            id,
            user_id,
            device_fingerprint: fingerprint,
            device_name,
            platform,
            app_version,
            hardware_id,
            device_public_key,
            device_key_alg,
            status,
            pin_configured,
            session_token,
            failed_attempts,
            locked_until,
            trusted_until,
            auto_login_enabled,
            first_authenticated_by,
            first_authenticated_at,
            last_seen_at,
            last_activity,
            metadata,
            created_at,
            updated_at,
            revoked_by,
            revoked_at,
            revoked_reason,
        }))
    }
}

fn is_hex_digest(candidate: &str) -> bool {
    candidate.len() == 64 && candidate.chars().all(|c| c.is_ascii_hexdigit())
}

fn status_from_db(
    value: &str,
) -> Result<crate::domain::users::auth::domain::aggregates::DeviceStatus> {
    use crate::domain::users::auth::domain::aggregates::DeviceStatus;

    match value {
        "pending" => Ok(DeviceStatus::Pending),
        "trusted" => Ok(DeviceStatus::Trusted),
        "revoked" => Ok(DeviceStatus::Revoked),
        other => anyhow::bail!("unknown device session status: {other}"),
    }
}

fn status_to_db(
    status: crate::domain::users::auth::domain::aggregates::DeviceStatus,
) -> &'static str {
    use crate::domain::users::auth::domain::aggregates::DeviceStatus;

    match status {
        DeviceStatus::Pending => "pending",
        DeviceStatus::Trusted => "trusted",
        DeviceStatus::Revoked => "revoked",
    }
}

pub(crate) async fn lock_device_names(
    connection: &mut sqlx::PgConnection,
    user: Uuid,
) -> Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))",
        user.to_string(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Caller holds the account and name locks. Foreign keys discard credentials,
/// challenges and enrollment records while retaining the account's audit trail.
pub(crate) async fn delete_registration(
    connection: &mut sqlx::PgConnection,
    user: Uuid,
    device: Uuid,
) -> Result<()> {
    // An audit event can reference both the device and one of its sessions
    // (in particular, on self-removal). Clear the session link first so the
    // two ON DELETE SET NULL actions cannot invalidate one another.
    sqlx::query!(
        "DELETE FROM auth_sessions WHERE user_id=$1 AND device_session_id=$2",
        user,
        device,
    )
    .execute(&mut *connection)
    .await?;
    let deleted = sqlx::query!(
        "DELETE FROM auth_device_sessions WHERE user_id=$1 AND id=$2",
        user,
        device,
    )
    .execute(connection)
    .await?;
    anyhow::ensure!(
        deleted.rows_affected() == 1,
        "device registration changed"
    );
    Ok(())
}

pub(crate) fn device_name_base(proposed: &str) -> String {
    let base = proposed
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>();
    if base.is_empty() {
        "Ferrex device".to_owned()
    } else {
        base
    }
}

pub(crate) struct NameClaim {
    pub previous: Uuid,
    pub current: Option<Uuid>,
}

/// Find only this client's possible registrations. Never load every device's
/// session and key material just to check for a name collision at sign-in.
pub(crate) async fn matching_name(
    connection: &mut sqlx::PgConnection,
    user: Uuid,
    client: Uuid,
    fingerprint: &DeviceFingerprint,
    proposed: &str,
) -> Result<Option<NameClaim>> {
    lock_device_names(connection, user).await?;
    let candidates = sqlx::query!(
        r#"SELECT id, device_name,
                  (device_fingerprint=$2 AND revoked_at IS NULL) AS "current!"
           FROM auth_device_sessions
           WHERE user_id=$1 AND (device_fingerprint=$2 OR metadata->>'device_id'=$3)
           ORDER BY revoked_at IS NULL DESC, created_at DESC, id DESC"#,
        user,
        fingerprint.as_str(),
        client.to_string(),
    )
    .fetch_all(connection)
    .await?;
    let base = device_name_base(proposed).to_lowercase();
    let current = candidates.iter().find(|row| row.current);
    // An ordinary sign-in keeps its existing name, including a user rename.
    // Older versions could leave the same device with both "TV" and "TV (2)".
    if let Some(row) = current
        && !numbered_name(&row.device_name, &base)
    {
        return Ok(None);
    }
    Ok(candidates
        .iter()
        .find(|row| row.device_name.to_lowercase() == base)
        .map(|row| NameClaim {
            previous: row.id,
            current: current.map(|c| c.id),
        }))
}

fn numbered_name(name: &str, base: &str) -> bool {
    name.to_lowercase()
        .strip_prefix(base)
        .and_then(|s| s.strip_prefix(" ("))
        .and_then(|s| s.strip_suffix(')'))
        .is_some_and(|s| {
            !s.starts_with(['0', '+'])
                && s.parse::<usize>().is_ok_and(|n| n >= 2)
        })
}

/// Allocate display-only names under the account lock used by save and rename.
async fn available_name(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    device: Uuid,
    proposed: &str,
) -> Result<String> {
    let base = device_name_base(proposed);
    let existing: Vec<String> = sqlx::query_scalar!("SELECT device_name FROM auth_device_sessions WHERE user_id=$1 AND id<>$2",
        user, device).fetch_all(&mut **tx).await?;
    let mut name = base.clone();
    for suffix in 2..=existing.len() + 2 {
        if !existing
            .iter()
            .any(|old| old.to_lowercase() == name.to_lowercase())
        {
            return Ok(name);
        }
        name = format!("{base} ({suffix})");
    }
    Ok(name)
}

/// An account-scoped rename returns stable client identity for the shell's push.
/// None means no such device in this account; it never renames another account.
pub async fn rename_device(
    pool: &PgPool,
    user: Uuid,
    device: Uuid,
    proposed: &str,
) -> Result<Option<(Option<Uuid>, String)>> {
    let mut tx = pool.begin().await?;
    lock_device_names(&mut tx, user).await?;
    let metadata: Option<Value> = sqlx::query_scalar!(
        "SELECT metadata FROM auth_device_sessions WHERE user_id=$1 AND id=$2",
        user,
        device,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(metadata) = metadata else {
        return Ok(None);
    };
    let name = rename_registration(&mut tx, user, device, proposed).await?;
    tx.commit().await?;
    let client = metadata
        .get("device_id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    Ok(Some((client, name)))
}

pub(crate) async fn rename_registration(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    device: Uuid,
    proposed: &str,
) -> Result<String> {
    let name = available_name(tx, user, device, proposed).await?;
    sqlx::query!("UPDATE auth_device_sessions SET device_name=$3, updated_at=NOW() WHERE user_id=$1 AND id=$2",
        user, device, &name).execute(&mut **tx).await?;
    Ok(name)
}
