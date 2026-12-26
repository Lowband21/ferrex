//! Everybody with an account, for whoever looks after the server.

use crate::{application::rbac_bootstrap::is_offered, error::Result};
use chrono::{DateTime, Utc};
use ipnetwork::IpNetwork;
use sqlx::{PgConnection, PgExecutor, PgPool};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
};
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
    /// Where somebody signed in on it the last time, as far as that is known.
    pub address: Option<String>,
}

/// A browser or another program that somebody signed in with by a password
/// alone. It has no device.
#[derive(Debug, Clone)]
pub struct SignIn {
    /// Stays the same however often the sign-in is renewed.
    pub id: Uuid,
    pub account: Uuid,
    /// The session in which it goes on now.
    pub session: Uuid,
    /// What the program says about itself.
    pub agent: Option<String>,
    pub address: Option<String>,
    pub seen_at: DateTime<Utc>,
    /// How many of them the account has.
    pub all: i64,
}

/// A permission that somebody has or lacks, whatever their roles say.
#[derive(Debug, Clone)]
pub struct Exception {
    pub account: Uuid,
    pub permission: String,
    pub granted: bool,
    pub reason: Option<String>,
    /// Who decided it, unless that account is gone.
    pub decided_by: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Role {
    pub id: Uuid,
    pub name: String,
    pub help: Option<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Library {
    pub id: Uuid,
    pub name: String,
}

/// What somebody sees of an account who changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub name: String,
    pub active: bool,
    pub roles: BTreeSet<Uuid>,
    /// Everything if there is no list.
    pub libraries: Option<BTreeSet<Uuid>>,
    /// Permissions that they alone have or lack, and why.
    pub exceptions: BTreeMap<String, (bool, Option<String>)>,
}

impl Seen {
    /// What is different by now, as in `roles, libraries`.
    pub fn outdated(&self, now: &Self) -> Option<String> {
        let parts = [
            (self.name == now.name, "name"),
            (self.active == now.active, "sign in"),
            (self.roles == now.roles, "roles"),
            (self.libraries == now.libraries, "libraries"),
            (self.exceptions == now.exceptions, "rights"),
        ];
        let parts = parts.into_iter().filter(|(same, _)| !same);
        let parts: Vec<_> = parts.map(|(_, name)| name).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// What there is to see of one account now.
pub async fn seen(
    connection: &mut PgConnection,
    account: Uuid,
) -> Result<Option<Seen>> {
    let mut all = accounts(&mut *connection).await?.into_iter();
    let Some(one) = all.find(|one| one.id == account) else {
        return Ok(None);
    };
    let mut decided = exceptions(connection).await?;
    decided.retain(|one| one.account == account && is_offered(&one.permission));
    let decided = decided.into_iter();
    let decided =
        decided.map(|one| (one.permission, (one.granted, one.reason)));
    Ok(Some(Seen {
        name: one.name,
        active: one.active,
        roles: one.roles.into_iter().collect(),
        libraries: (!one.everything)
            .then(|| one.libraries.into_iter().collect()),
        exceptions: decided.collect(),
    }))
}

/// All accounts by name.
pub async fn accounts<'e>(store: impl PgExecutor<'e>) -> Result<Vec<Account>> {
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
    .fetch_all(store)
    .await?;
    Ok(accounts)
}

/// The devices of everybody, the last seen first.
pub async fn devices(pool: &PgPool) -> Result<Vec<Device>> {
    let devices = sqlx::query_as!(
        Device,
        r#"
        SELECT d.id, d.user_id AS account, d.device_name AS name, d.platform,
               d.app_version AS version, d.last_seen_at AS seen_at,
               (
                   SELECT host(e.ip_address) FROM auth_events e
                   WHERE e.device_session_id = d.id
                     AND e.ip_address IS NOT NULL
                   ORDER BY e.created_at DESC
                   LIMIT 1
               ) AS address
        FROM auth_device_sessions d
        WHERE d.revoked_at IS NULL
        ORDER BY d.last_seen_at DESC, d.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(devices)
}

/// The sign-ins without a device that can go on, the last seen first, and at
/// most `most` for each account. A script can make a new one every minute.
pub async fn sign_ins(pool: &PgPool, most: i64) -> Result<Vec<SignIn>> {
    let sign_ins = sqlx::query_as!(
        SignIn,
        r#"
        SELECT id AS "id!", account, session, agent, address, seen_at,
               all_of_them AS "all!"
        FROM (
            SELECT t.family_id AS id, s.user_id AS account, s.id AS session,
                   s.user_agent AS agent, host(s.ip_address) AS address,
                   s.last_activity AS seen_at,
                   count(*) OVER (PARTITION BY s.user_id) AS all_of_them,
                   row_number() OVER (
                       PARTITION BY s.user_id
                       ORDER BY s.last_activity DESC, s.id
                   ) AS place
            FROM auth_refresh_tokens t
            JOIN auth_sessions s ON s.id = t.session_id
            WHERE t.device_session_id IS NULL AND t.family_id IS NOT NULL
              AND NOT t.revoked AND t.expires_at > now() AND NOT s.revoked
        ) live
        WHERE place <= $1
        ORDER BY seen_at DESC, session
        "#,
        most
    )
    .fetch_all(pool)
    .await?;
    Ok(sign_ins)
}

/// The session in which such a sign-in of somebody goes on now, if it does.
pub async fn session_of(
    pool: &PgPool,
    account: Uuid,
    sign_in: Uuid,
) -> Result<Option<Uuid>> {
    let session = sqlx::query_scalar!(
        r#"
        SELECT s.id
        FROM auth_refresh_tokens t
        JOIN auth_sessions s ON s.id = t.session_id
        WHERE s.user_id = $1 AND t.family_id = $2
          AND t.device_session_id IS NULL
          AND NOT t.revoked AND t.expires_at > now() AND NOT s.revoked
        LIMIT 1
        "#,
        account,
        sign_in
    )
    .fetch_optional(pool)
    .await?;
    Ok(session)
}

/// Notes from where somebody signed in without a device, and with what.
pub async fn note_sign_in(
    pool: &PgPool,
    session: Uuid,
    address: Option<IpAddr>,
    agent: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE auth_sessions SET ip_address = $2, user_agent = $3
         WHERE id = $1",
        session,
        address.map(IpNetwork::from),
        agent
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// What was decided for single accounts.
pub async fn exceptions<'e>(
    store: impl PgExecutor<'e>,
) -> Result<Vec<Exception>> {
    let exceptions = sqlx::query_as!(
        Exception,
        r#"
        SELECT up.user_id AS account, p.name AS permission, up.granted,
               up.reason, u.display_name AS "decided_by?"
        FROM user_permissions up
        JOIN permissions p ON p.id = up.permission_id
        LEFT JOIN users u ON u.id = up.granted_by
        ORDER BY p.name
        "#
    )
    .fetch_all(store)
    .await?;
    Ok(exceptions)
}

/// What people can be here.
pub async fn roles(pool: &PgPool) -> Result<Vec<Role>> {
    let roles = sqlx::query_as!(
        Role,
        r#"
        SELECT r.id, r.name, r.description AS help,
               ARRAY(
                   SELECT p.name::text FROM role_permissions rp
                   JOIN permissions p ON p.id = rp.permission_id
                   WHERE rp.role_id = r.id
               ) AS "permissions!"
        FROM roles r
        ORDER BY r.name
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(roles)
}

/// Libraries that an administrator can let people see, as far as `reader` may
/// see them. A private one belongs to its owner, who invites people to it.
pub async fn libraries(pool: &PgPool, reader: Uuid) -> Result<Vec<Library>> {
    let libraries = sqlx::query_as!(
        Library,
        r#"
        SELECT id, name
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
