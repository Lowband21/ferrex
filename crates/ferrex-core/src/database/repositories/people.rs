//! Everybody with an account, for whoever looks after the server.

use crate::error::Result;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// One account with what belongs to it.
#[derive(Debug, Clone)]
pub struct Account {
    pub id: Uuid,
    pub username: String,
    pub name: String,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    /// The last moment that any app of theirs asked for something.
    pub seen_at: Option<DateTime<Utc>>,
    pub roles: Vec<Uuid>,
    pub everything: bool,
    pub libraries: Vec<Uuid>,
}

/// A device that somebody signed in on and nobody has signed out.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: Uuid,
    pub account: Uuid,
    pub name: String,
    pub platform: Option<String>,
    pub version: Option<String>,
    pub seen_at: DateTime<Utc>,
}

/// A role or a library, by name.
#[derive(Debug, Clone)]
pub struct Named {
    pub id: Uuid,
    pub name: String,
    pub help: Option<String>,
}

/// All accounts by name.
pub async fn accounts(pool: &PgPool) -> Result<Vec<Account>> {
    let accounts = sqlx::query_as!(
        Account,
        r#"
        SELECT u.id, u.username::text AS "username!", u.display_name AS name,
               u.is_active AS active, u.created_at,
               GREATEST(
                   u.last_login,
                   (SELECT max(d.last_seen_at) FROM auth_device_sessions d
                    WHERE d.user_id = u.id),
                   (SELECT max(s.last_activity) FROM auth_sessions s
                    WHERE s.user_id = u.id)
               ) AS seen_at,
               ARRAY(
                   SELECT r.role_id FROM user_roles r WHERE r.user_id = u.id
               ) AS "roles!",
               COALESCE(p.all_libraries, false) AS "everything!",
               ARRAY(
                   SELECT g.library_id FROM account_library_grants g
                   WHERE g.account_id = u.id
               ) AS "libraries!"
        FROM users u
        LEFT JOIN account_content_policies p ON p.account_id = u.id
        ORDER BY lower(u.display_name), u.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(accounts)
}

/// The devices of everybody, the last seen first.
pub async fn devices(pool: &PgPool) -> Result<Vec<Device>> {
    let devices = sqlx::query_as!(
        Device,
        r#"
        SELECT id, user_id AS account, device_name AS name, platform,
               app_version AS version, last_seen_at AS seen_at
        FROM auth_device_sessions
        WHERE revoked_at IS NULL
        ORDER BY last_seen_at DESC, id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(devices)
}

/// What people can be here.
pub async fn roles(pool: &PgPool) -> Result<Vec<Named>> {
    let roles = sqlx::query_as!(
        Named,
        r#"SELECT id, name, description AS help FROM roles ORDER BY name"#
    )
    .fetch_all(pool)
    .await?;
    Ok(roles)
}

/// Libraries that an administrator can let people see, as far as `reader` may
/// see them. A private one belongs to its owner, who invites people to it.
pub async fn libraries(pool: &PgPool, reader: Uuid) -> Result<Vec<Named>> {
    let libraries = sqlx::query_as!(
        Named,
        r#"
        SELECT id, name, NULL::text AS help
        FROM libraries
        WHERE private_owner_id IS NULL
          AND ferrex.content_account_can_read_library($1, id)
        ORDER BY lower(name)
        "#,
        reader
    )
    .fetch_all(pool)
    .await?;
    Ok(libraries)
}
