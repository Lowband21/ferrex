//! What is kept, as it is in the database.

use super::files::{
    Access, Account, AccountPermission, AccountRole, Credentials, Kept,
    Libraries, Library, People, Permission, Role, Server,
};
use sqlx::{PgConnection, PgPool, types::Json};
use uuid::Uuid;

/// What a server finds when it starts.
pub(super) struct Found {
    pub server_id: Uuid,
    /// It goes with the files.
    pub joined: bool,
    /// It has accounts or libraries.
    pub used: bool,
}

/// A second server that starts on the same database waits until the first one
/// is done.
pub(super) async fn look(
    connection: &mut PgConnection,
) -> Result<Found, sqlx::Error> {
    sqlx::query_as!(
        Found,
        r#"
        SELECT server_id,
               EXISTS (
                   SELECT FROM ferrex.kept_outside WHERE NOT files_newer
               ) AS "joined!",
               EXISTS (SELECT FROM ferrex.users)
                   OR EXISTS (SELECT FROM ferrex.libraries) AS "used!"
        FROM ferrex.content_access_server
        FOR UPDATE
        "#
    )
    .fetch_one(connection)
    .await
}

/// From now on, the files follow this database.
pub(super) async fn join(
    connection: &mut PgConnection,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO ferrex.kept_outside DEFAULT VALUES
         ON CONFLICT (singleton) DO UPDATE SET files_newer = false"
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Reads everything that is kept, unless this database does not go with the
/// files.
pub(super) async fn read(pool: &PgPool) -> Result<Option<Kept>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // The files have to fit together.
    sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let Some(server_id) = sqlx::query_scalar!(
        "SELECT server_id FROM ferrex.content_access_server
         WHERE EXISTS (SELECT FROM ferrex.kept_outside WHERE NOT files_newer)"
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let libraries = sqlx::query_as!(
        Library,
        r#"
        SELECT id, name, library_type, paths, enabled, auto_scan,
               scan_interval_minutes, watch_for_changes, analyze_on_scan,
               max_retry_attempts, movie_ref_batch_size, created_at,
               private_owner_id,
               ARRAY(
                   SELECT m.account_id FROM ferrex.private_library_members m
                   WHERE m.library_id = l.id ORDER BY m.account_id
               ) AS "members!"
        FROM ferrex.libraries l
        ORDER BY id
        "#
    )
    .fetch_all(&mut *tx)
    .await?;
    let permissions = sqlx::query_as!(
        Permission,
        "SELECT name, category, description FROM ferrex.permissions
         ORDER BY name"
    )
    .fetch_all(&mut *tx)
    .await?;
    let roles = sqlx::query_as!(
        Role,
        r#"
        SELECT id, name, description,
               COALESCE(is_system, false) AS "is_system!", created_at,
               ARRAY(
                   SELECT p.name::text FROM ferrex.role_permissions rp
                   JOIN ferrex.permissions p ON p.id = rp.permission_id
                   WHERE rp.role_id = r.id ORDER BY p.name
               ) AS "permissions!"
        FROM ferrex.roles r
        ORDER BY id
        "#
    )
    .fetch_all(&mut *tx)
    .await?;
    let accounts = sqlx::query!(
        r#"
        SELECT u.id, u.username::text AS "username!", u.display_name, u.email,
               u.avatar_url, u.is_active, u.created_at, u.preferences,
               c.password_hash AS "password_hash?", c.pin_hash,
               encode(c.pin_client_salt, 'hex') AS pin_client_salt,
               c.pin_updated_at,
               (
                   SELECT COALESCE(jsonb_agg(jsonb_build_object(
                       'name', r.name, 'granted_by', ur.granted_by,
                       'granted_at', ur.granted_at
                   ) ORDER BY r.name), '[]')
                   FROM ferrex.user_roles ur
                   JOIN ferrex.roles r ON r.id = ur.role_id
                   WHERE ur.user_id = u.id
               ) AS "roles!: Json<Vec<AccountRole>>",
               (
                   SELECT COALESCE(jsonb_agg(jsonb_build_object(
                       'name', p.name, 'granted', up.granted,
                       'granted_by', up.granted_by,
                       'granted_at', up.granted_at, 'reason', up.reason
                   ) ORDER BY p.name), '[]')
                   FROM ferrex.user_permissions up
                   JOIN ferrex.permissions p ON p.id = up.permission_id
                   WHERE up.user_id = u.id
               ) AS "permissions!: Json<Vec<AccountPermission>>",
               COALESCE(a.all_libraries, false) AS "all_libraries!",
               ARRAY(
                   SELECT g.library_id FROM ferrex.account_library_grants g
                   WHERE g.account_id = u.id ORDER BY g.library_id
               ) AS "libraries!",
               a.updated_at AS "access_updated_at?",
               a.updated_by AS access_updated_by
        FROM ferrex.users u
        LEFT JOIN ferrex.user_credentials c ON c.user_id = u.id
        LEFT JOIN ferrex.account_content_policies a ON a.account_id = u.id
        ORDER BY u.id
        "#
    )
    .fetch_all(&mut *tx)
    .await?;
    let accounts = accounts
        .into_iter()
        .map(|row| Account {
            id: row.id,
            username: row.username,
            display_name: row.display_name,
            email: row.email,
            avatar_url: row.avatar_url,
            is_active: row.is_active,
            created_at: row.created_at,
            preferences: row.preferences,
            credentials: row.password_hash.map(|password_hash| Credentials {
                password_hash,
                pin_hash: row.pin_hash,
                pin_client_salt: row.pin_client_salt.unwrap_or_default(),
                pin_updated_at: row.pin_updated_at,
            }),
            roles: row.roles.0,
            permissions: row.permissions.0,
            access: Access {
                all_libraries: row.all_libraries,
                libraries: row.libraries,
                updated_at: row.access_updated_at,
                updated_by: row.access_updated_by,
            },
        })
        .collect();
    Ok(Some(Kept {
        server: Server::new(server_id),
        libraries: Libraries::new(server_id, libraries),
        people: People::new(server_id, accounts, roles, permissions),
    }))
}

/// Puts everything into a database that has no accounts and no libraries.
///
/// Revisions are not kept. Clients refuse one that goes back, so they begin at
/// the time in seconds. They count single changes, which is always slower.
pub(super) async fn put_back(
    connection: &mut PgConnection,
    kept: &Kept,
) -> Result<(), sqlx::Error> {
    // An earlier start may have made the built-in roles already.
    for permission in &kept.people.permissions {
        sqlx::query!(
            "INSERT INTO ferrex.permissions (name, category, description)
             VALUES ($1, $2, $3) ON CONFLICT (name) DO UPDATE
             SET category = EXCLUDED.category,
                 description = EXCLUDED.description",
            permission.name,
            permission.category,
            permission.description,
        )
        .execute(&mut *connection)
        .await?;
    }
    for role in &kept.people.roles {
        sqlx::query!(
            "INSERT INTO ferrex.roles
                 (id, name, description, is_system, created_at)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (name) DO UPDATE
             SET description = EXCLUDED.description,
                 is_system = EXCLUDED.is_system,
                 created_at = EXCLUDED.created_at",
            role.id,
            role.name,
            role.description,
            role.is_system,
            role.created_at,
        )
        .execute(&mut *connection)
        .await?;
        sqlx::query!(
            "INSERT INTO ferrex.role_permissions (role_id, permission_id)
             SELECT r.id, p.id FROM ferrex.roles r, ferrex.permissions p
             WHERE r.name = $1 AND p.name = ANY($2) ON CONFLICT DO NOTHING",
            role.name,
            &role.permissions,
        )
        .execute(&mut *connection)
        .await?;
    }
    // Accounts refer to each other, so that all of them have to be there
    // before their roles.
    for account in &kept.people.accounts {
        put_account_back(connection, account).await?;
    }
    for account in &kept.people.accounts {
        put_rights_back(connection, account).await?;
    }
    for library in &kept.libraries.libraries {
        put_library_back(connection, library).await?;
    }
    for account in &kept.people.accounts {
        put_access_back(connection, account).await?;
    }
    sqlx::query!(
        "UPDATE ferrex.content_access_server
         SET server_id = $1,
             corpus_revision = extract(epoch FROM now())::bigint",
        kept.server.server_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

async fn put_account_back(
    connection: &mut PgConnection,
    account: &Account,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO ferrex.users
             (id, username, display_name, email, avatar_url, is_active,
              created_at, preferences)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        account.id,
        account.username,
        account.display_name,
        account.email,
        account.avatar_url,
        account.is_active,
        account.created_at,
        account.preferences,
    )
    .execute(&mut *connection)
    .await?;
    if let Some(credentials) = &account.credentials {
        sqlx::query!(
            "INSERT INTO ferrex.user_credentials
                 (user_id, password_hash, pin_hash, pin_client_salt,
                  pin_updated_at)
             VALUES ($1, $2, $3, decode($4, 'hex'), $5)",
            account.id,
            credentials.password_hash,
            credentials.pin_hash,
            credentials.pin_client_salt,
            credentials.pin_updated_at,
        )
        .execute(connection)
        .await?;
    }
    Ok(())
}

async fn put_rights_back(
    connection: &mut PgConnection,
    account: &Account,
) -> Result<(), sqlx::Error> {
    for role in &account.roles {
        sqlx::query!(
            "INSERT INTO ferrex.user_roles
                 (user_id, role_id, granted_by, granted_at)
             SELECT $1, id, $3, $4 FROM ferrex.roles WHERE name = $2",
            account.id,
            role.name,
            role.granted_by,
            role.granted_at,
        )
        .execute(&mut *connection)
        .await?;
    }
    for permission in &account.permissions {
        sqlx::query!(
            "INSERT INTO ferrex.user_permissions
                 (user_id, permission_id, granted, granted_by, granted_at,
                  reason)
             SELECT $1, id, $3, $4, $5, $6 FROM ferrex.permissions
             WHERE name = $2",
            account.id,
            permission.name,
            permission.granted,
            permission.granted_by,
            permission.granted_at,
            permission.reason,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

async fn put_library_back(
    connection: &mut PgConnection,
    library: &Library,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO ferrex.libraries
             (id, name, library_type, paths, enabled, auto_scan,
              scan_interval_minutes, watch_for_changes, analyze_on_scan,
              max_retry_attempts, movie_ref_batch_size, created_at,
              private_owner_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        library.id,
        library.name,
        library.library_type,
        &library.paths,
        library.enabled,
        library.auto_scan,
        library.scan_interval_minutes,
        library.watch_for_changes,
        library.analyze_on_scan,
        library.max_retry_attempts,
        library.movie_ref_batch_size,
        library.created_at,
        library.private_owner_id,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO ferrex.private_library_members
             (library_id, owner_id, account_id)
         SELECT l.id, l.private_owner_id, u.id
         FROM ferrex.libraries l, ferrex.users u
         WHERE l.id = $1 AND u.id = ANY($2)",
        library.id,
        &library.members,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Every new account may see everything until this is done.
async fn put_access_back(
    connection: &mut PgConnection,
    account: &Account,
) -> Result<(), sqlx::Error> {
    let access = &account.access;
    sqlx::query!(
        "UPDATE ferrex.account_content_policies
         SET all_libraries = $2, updated_at = COALESCE($3, now()),
             updated_by = $4, revision = extract(epoch FROM now())::bigint
         WHERE account_id = $1",
        account.id,
        access.all_libraries,
        access.updated_at,
        access.updated_by,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO ferrex.account_library_grants (account_id, library_id)
         SELECT $1, id FROM ferrex.libraries WHERE id = ANY($2)",
        account.id,
        &access.libraries,
    )
    .execute(connection)
    .await?;
    Ok(())
}
