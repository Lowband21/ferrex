//! What is kept, as it is in the database.

use super::files::{
    Access, Account, AccountPermission, AccountRole, Credentials, Kept,
    Libraries, Library, LocalMatch, Match, Matches, People, Permission, Role,
    Server,
};
use sqlx::{PgConnection, PgExecutor, PgPool, types::Json};
use uuid::Uuid;

/// What a server finds when it starts.
pub(super) struct Found {
    pub server_id: Uuid,
    /// It goes with the files.
    pub joined: bool,
    /// It has not caught up with them.
    pub files_newer: bool,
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
               EXISTS (
                   SELECT FROM ferrex.kept_outside WHERE files_newer
               ) AS "files_newer!",
               EXISTS (SELECT FROM ferrex.users)
                   OR EXISTS (SELECT FROM ferrex.libraries) AS "used!"
        FROM ferrex.content_access_server
        FOR UPDATE
        "#
    )
    .fetch_one(connection)
    .await
}

/// Until it has caught up with them, this database does not go with the files.
pub(super) async fn files_are_newer(
    on: impl PgExecutor<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO ferrex.kept_outside (files_newer) VALUES (true)
         ON CONFLICT (singleton) DO UPDATE SET files_newer = true"
    )
    .execute(on)
    .await?;
    Ok(())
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
        SELECT id, name, library_type, anime_profile, anime_lookup, music_lookup, paths, enabled, auto_scan,
               scan_interval_minutes, watch_for_changes, analyze_on_scan,
               max_retry_attempts, movie_ref_batch_size, created_at,
               private_owner_id,
               ARRAY(
                   SELECT m.account_id FROM ferrex.private_library_members m
                   WHERE m.library_id = l.id ORDER BY m.account_id
               ) AS "members!",
               (SELECT origin FROM ferrex.broadcast_roots b WHERE b.library_id=l.id) AS "recording_origin?"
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
               encode(c.totp_secret, 'hex') AS totp_secret,
               c.totp_last_step, c.recovery_hashes AS "recovery_hashes?",
               c.oidc_issuer, c.oidc_subject, c.oidc_link,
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
                totp_secret: row.totp_secret,
                totp_last_step: row.totp_last_step,
                recovery_hashes: row.recovery_hashes.unwrap_or_default(),
                oidc_issuer: row.oidc_issuer,
                oidc_subject: row.oidc_subject,
                oidc_link: row.oidc_link,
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
    let matches = sqlx::query_as!(
        Match,
        "SELECT library_id AS library, place, verdict, subject, tmdb_id, title,
                CASE WHEN verdict='local' THEN before END AS local_proposal,
                year, says, file_size, file_modified, was, decided_by,
                decided_at
         FROM ferrex.match_verdicts
         ORDER BY library_id, place"
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut decisions = Matches::new(server_id, matches);
    decisions.local=sqlx::query_as!(LocalMatch,
        r#"SELECT r.library_id AS "library!",r.item_id AS "source!",a.root_path AS "root!",
                 a.relative_path AS "relative!",a.byte_len AS "byte_len!",a.modified_ns AS "modified_ns!",
                 a.file_key AS "file_key?",r.input_kind AS "input_kind!",r.correction AS "correction!",
                 r.approved_evidence AS "approved_evidence?",r.verified_with_id AS "verified_with_id?"
            FROM ferrex.catalog_review_sources r
            JOIN ferrex.catalog_local_bindings b ON b.library_id=r.library_id AND b.item_id=r.item_id
            JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
           WHERE r.correction<>'{}'::jsonb OR r.approved_evidence IS NOT NULL
           UNION ALL
          SELECT library_id,source_id,root_path,relative_path,byte_len,modified_ns,file_key,input_kind,correction,approved_evidence,verified_with_id
            FROM ferrex.catalog_deferred_matches
           ORDER BY 1,2"#
    ).fetch_all(&mut *tx).await?;
    Ok(Some(Kept {
        server: Server::new(server_id),
        libraries: Libraries::new(server_id, libraries),
        people: People::new(server_id, accounts, roles, permissions),
        matches: decisions,
    }))
}

/// Removes what the files do not have, and makes room for what they have.
///
/// Accounts and libraries that are in both stay. So does everything else that
/// hangs on them, such as history, sessions and titles.
pub(super) async fn make_room(
    connection: &mut PgConnection,
    kept: &Kept,
) -> Result<(), sqlx::Error> {
    let libraries = &kept.libraries.libraries;
    let libraries: Vec<_> = libraries.iter().map(|one| one.id).collect();
    let accounts: Vec<_> =
        kept.people.accounts.iter().map(|one| one.id).collect();
    // An account cannot go before its private libraries.
    sqlx::query!(
        "DELETE FROM ferrex.libraries l WHERE id <> ALL($1)
         AND NOT EXISTS (SELECT FROM ferrex.broadcast_roots b WHERE b.library_id=l.id)",
        &libraries,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!("DELETE FROM ferrex.users WHERE id <> ALL($1)", &accounts)
        .execute(&mut *connection)
        .await?;
    let matches = &kept.matches.matches;
    let (places, of): (Vec<_>, Vec<_>) = matches
        .iter()
        .map(|one| (one.place.clone(), one.library))
        .unzip();
    sqlx::query!(
        "DELETE FROM ferrex.match_verdicts said
         WHERE NOT EXISTS (
             SELECT FROM unnest($1::uuid[], $2::text[]) AS kept(library, place)
             WHERE kept.library = said.library_id
               AND kept.place = said.place
         )",
        &of,
        &places,
    )
    .execute(&mut *connection)
    .await?;
    // The files have all there is of these.
    sqlx::query!(
        "WITH credentials AS (DELETE FROM ferrex.user_credentials),
              account_roles AS (DELETE FROM ferrex.user_roles),
              account_permissions AS (DELETE FROM ferrex.user_permissions),
              permissions AS (DELETE FROM ferrex.role_permissions),
              grants AS (DELETE FROM ferrex.account_library_grants),
              members AS (DELETE FROM ferrex.private_library_members)
         DELETE FROM ferrex.roles WHERE is_system IS NOT TRUE"
    )
    .execute(&mut *connection)
    .await?;
    // A name, an address or a folder may have gone from one to another.
    sqlx::query!("UPDATE ferrex.users SET username = id::text, email = NULL")
        .execute(&mut *connection)
        .await?;
    sqlx::query!(
        "UPDATE ferrex.libraries
         SET name = id::text, paths = ARRAY['/' || id::text]"
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Puts everything into the database. What is there already takes the values
/// of the files.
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
    for one in &kept.matches.matches {
        put_match_back(connection, one).await?;
    }
    // A folder-only restore has no catalog yet. Preserve pending decisions
    // across restarts, even if a mount is absent or a feature is off. An
    // existing database keeps its own active decisions and history.
    sqlx::query!("DELETE FROM ferrex.catalog_deferred_matches")
        .execute(&mut *connection)
        .await?;
    for row in &kept.matches.local {
        use ferrex_core::api::types::catalog::{
            LibraryFamily, LocalCorrection,
        };
        let Some(library) = kept
            .libraries
            .libraries
            .iter()
            .find(|l| l.id == row.library)
        else {
            continue;
        };
        let family = LibraryFamily::from_code(&library.library_type)
            .ok_or_else(|| {
                sqlx::Error::Protocol("Unknown library in a local match".into())
            })?;
        let patch: LocalCorrection =
            serde_json::from_value(row.correction.clone()).map_err(|_| {
                sqlx::Error::Protocol("Invalid kept media correction".into())
            })?;
        use ferrex_core::api::types::catalog::ReleaseMatch;
        if !patch.valid(family)
            || (row.verified_with_id.is_some()
                && (row.approved_evidence.is_none()
                    || !matches!(
                        patch.catalog_match,
                        Some(
                            ReleaseMatch::TmdbMovie { .. }
                                | ReleaseMatch::TmdbEpisode { .. }
                        )
                    )))
            || (patch == LocalCorrection::default()
                && row.approved_evidence.is_none())
            || row.approved_evidence.as_ref().is_some_and(|hash| {
                family != LibraryFamily::MixedVideo
                    || hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
            || row.byte_len < 0
            || row.source.is_nil()
        {
            return Err(sqlx::Error::Protocol(
                "Invalid local media decision".into(),
            ));
        }
        sqlx::query!(
            "INSERT INTO ferrex.catalog_deferred_matches
               (library_id,source_id,root_path,relative_path,byte_len,modified_ns,file_key,input_kind,correction,approved_evidence,verified_with_id)
             SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11
              WHERE NOT EXISTS (SELECT FROM ferrex.catalog_review_sources WHERE library_id=$1 AND item_id=$2)
                AND NOT EXISTS (SELECT FROM ferrex.catalog_assets a
                    JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
                   WHERE a.library_id=$1 AND a.root_path=$3 AND a.relative_path=$4
                     AND a.byte_len=$5 AND a.modified_ns=$6 AND a.file_key IS NOT DISTINCT FROM $7)",
            row.library,row.source,row.root,row.relative,row.byte_len,row.modified_ns,row.file_key,
            row.input_kind,row.correction,row.approved_evidence,row.verified_with_id
        ).execute(&mut *connection).await?;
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
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (id) DO UPDATE
         SET username = EXCLUDED.username,
             display_name = EXCLUDED.display_name, email = EXCLUDED.email,
             avatar_url = EXCLUDED.avatar_url,
             is_active = EXCLUDED.is_active,
             created_at = EXCLUDED.created_at,
             preferences = EXCLUDED.preferences",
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
                  pin_updated_at, totp_secret, totp_last_step, recovery_hashes,
                  oidc_issuer, oidc_subject, oidc_link)
             VALUES ($1, $2, $3, decode($4, 'hex'), $5, decode($6, 'hex'),
                     $7, $8, $9, $10, $11)",
            account.id,
            credentials.password_hash,
            credentials.pin_hash,
            credentials.pin_client_salt,
            credentials.pin_updated_at,
            credentials.totp_secret,
            credentials.totp_last_step,
            &credentials.recovery_hashes,
            credentials.oidc_issuer,
            credentials.oidc_subject,
            credentials.oidc_link,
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
    if let Some(origin) = library.recording_origin {
        // A database from a backup may still have recordings in this
        // library. Never repurpose a different root or take its audience
        // from the recovery files. Only the live configuration opens it.
        let episodic = library.library_type == "tvshows";
        if (!episodic && library.library_type != "movies")
            || !library.paths.is_empty()
            || library.private_owner_id.is_some()
            || library.id
                != crate::infra::broadcast::recording_library(origin, episodic)
        {
            return Err(sqlx::Error::Protocol(
                "Invalid recording library in the server folder".into(),
            ));
        }
        let restored=sqlx::query_scalar!(
            r#"WITH added AS (
                   INSERT INTO ferrex.libraries(id,name,library_type,paths,auto_scan,watch_for_changes,created_at)
                   VALUES($1,$2,$3,ARRAY[]::text[],false,false,$4)
                   ON CONFLICT(id) DO NOTHING RETURNING id
               ), placed AS (
                   INSERT INTO ferrex.broadcast_roots(library_id,origin,episodic,everyone,audience)
                   SELECT id,$5,$6,false,ARRAY[]::uuid[] FROM added RETURNING library_id
               )
               SELECT (EXISTS (SELECT FROM placed) OR
                   EXISTS (SELECT FROM ferrex.broadcast_roots WHERE library_id=$1 AND origin=$5 AND episodic=$6)) AS "restored!""#,
            library.id,library.name,library.library_type,library.created_at,origin,episodic
        ).fetch_one(connection).await?;
        if !restored {
            return Err(sqlx::Error::Protocol(
                "Recording library identity is in use".into(),
            ));
        }
        return Ok(());
    }
    // The kind and the owner of a library never change. Titles that are there
    // are numbered with the size of a batch, so that stays with them.
    sqlx::query!(
        "INSERT INTO ferrex.libraries
             (id, name, library_type, paths, enabled, auto_scan,
              scan_interval_minutes, watch_for_changes, analyze_on_scan,
              max_retry_attempts, movie_ref_batch_size, created_at,
              private_owner_id,anime_profile,anime_lookup,music_lookup)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,$14,$15,$16)
         ON CONFLICT (id) DO UPDATE
         SET name = EXCLUDED.name, paths = EXCLUDED.paths,
             anime_profile=EXCLUDED.anime_profile,
             anime_lookup=EXCLUDED.anime_lookup,
             music_lookup=EXCLUDED.music_lookup,
             enabled = EXCLUDED.enabled, auto_scan = EXCLUDED.auto_scan,
             scan_interval_minutes = EXCLUDED.scan_interval_minutes,
             watch_for_changes = EXCLUDED.watch_for_changes,
             analyze_on_scan = EXCLUDED.analyze_on_scan,
             max_retry_attempts = EXCLUDED.max_retry_attempts,
             created_at = EXCLUDED.created_at,
             movie_ref_batch_size = CASE WHEN EXISTS (
                 SELECT FROM ferrex.movie_references m
                 WHERE m.library_id = libraries.id
             ) THEN libraries.movie_ref_batch_size
             ELSE EXCLUDED.movie_ref_batch_size END",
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
        library.anime_profile,
        library.anime_lookup,
        library.music_lookup,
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

/// The way back belongs to what the database has. If that is something else
/// than in the file, only the title that it had before is left of it.
async fn put_match_back(
    connection: &mut PgConnection,
    one: &Match,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO ferrex.match_verdicts AS known
             (library_id, place, path, verdict, subject, tmdb_id, title, year,
              says, file_size, file_modified, was, decided_by, decided_at, before)
         SELECT l.id, $2,
                CASE WHEN starts_with($2, '/') THEN $2
                     ELSE rtrim(l.paths[1], '/') || '/' || $2 END,
                $3, $4, $5, $6, $7, $8, $9, $10, $11,
                (SELECT u.id FROM ferrex.users u WHERE u.id = $12), $13,
                CASE WHEN $3::text='local' THEN $14::jsonb END
         FROM ferrex.libraries l
         WHERE l.id = $1
         ON CONFLICT (library_id, place) DO UPDATE
         SET verdict = EXCLUDED.verdict, subject = EXCLUDED.subject,
             tmdb_id = EXCLUDED.tmdb_id, title = EXCLUDED.title,
             year = EXCLUDED.year, says = EXCLUDED.says,
             file_size = EXCLUDED.file_size,
             file_modified = EXCLUDED.file_modified, was = EXCLUDED.was,
             before = CASE WHEN EXCLUDED.verdict='local' THEN EXCLUDED.before WHEN known.decided_at = EXCLUDED.decided_at
                      THEN known.before END,
             decided_by = EXCLUDED.decided_by,
             decided_at = EXCLUDED.decided_at",
        one.library,
        one.place,
        one.verdict,
        one.subject,
        one.tmdb_id,
        one.title,
        one.year,
        one.says,
        one.file_size,
        one.file_modified,
        one.was,
        one.decided_by,
        one.decided_at,
        one.local_proposal.as_ref(),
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
