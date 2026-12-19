//! Per-request authentication round trips on the mounted router.
//!
//! Captures `sqlx::query` tracing events around single requests to prove the
//! image routes authenticate without RBAC and that a recently active session
//! skips the no-op `last_activity` UPDATE, while every content-access and
//! session rule still applies on the very next request.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::routes::{utils::replace_param, v1},
    infra::cache::ImageFileStore,
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::json;
use sqlx::{PgPool, Row};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*};
use uuid::Uuid;

mod common;

/// Records the SQL text of every `sqlx::query` event on this thread.
#[derive(Clone, Default)]
struct StatementLog(Arc<Mutex<Vec<String>>>);

struct StatementVisitor {
    summary: String,
    statement: String,
}

impl tracing::field::Visit for StatementVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "summary" => self.summary = value.to_owned(),
            "db.statement" => self.statement = value.to_owned(),
            _ => {}
        }
    }
    fn record_debug(
        &mut self,
        field: &tracing::field::Field,
        value: &dyn std::fmt::Debug,
    ) {
        if matches!(field.name(), "summary" | "db.statement") {
            let text = format!("{value:?}");
            let text = text.trim_matches('"').replace("\\n", "\n");
            self.record_str(field, &text);
        }
    }
}

impl<S: tracing::Subscriber> Layer<S> for StatementLog {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut visitor = StatementVisitor {
            summary: String::new(),
            statement: String::new(),
        };
        event.record(&mut visitor);
        let sql = if visitor.statement.trim().is_empty() {
            visitor.summary
        } else {
            visitor.statement
        };
        self.0
            .lock()
            .unwrap()
            .push(sql.split_whitespace().collect::<Vec<_>>().join(" "));
    }
}

/// Run one request with statement capture. `sqlx::test` drives a
/// current-thread runtime, so the thread-local subscriber sees every
/// statement the mock-transport request executes.
async fn capture<F, T>(request: F) -> (T, Vec<String>)
where
    F: std::future::Future<Output = T>,
{
    let log = StatementLog::default();
    let subscriber = tracing_subscriber::registry().with(log.clone());
    let guard = tracing::subscriber::set_default(subscriber);
    let output = request.await;
    drop(guard);
    let statements = log.0.lock().unwrap().clone();
    (output, statements)
}

fn count(statements: &[String], needle: &str) -> usize {
    statements.iter().filter(|sql| sql.contains(needle)).count()
}

/// Exact statements the authentication layer issues, matched by distinctive
/// text of each query (whitespace-normalized) so they hold on the base tree
/// and on this one, and handler SQL never counts.
const MIDDLEWARE_STATEMENTS: [(&str, &str); 5] = [
    // AuthSessionRepository::find_by_hash
    (
        "session",
        "FROM auth_sessions WHERE session_token_hash = $1",
    ),
    // AuthSessionRepository::touch
    (
        "touch",
        "UPDATE auth_sessions SET last_activity = NOW() WHERE id = $1",
    ),
    // UsersRepository::get_user_by_id
    (
        "user",
        "is_active, email, preferences FROM users WHERE id = $1",
    ),
    // ContentAccessRepository::resolve_corpus
    (
        "corpus",
        "SELECT s.server_id, p.revision, s.corpus_revision, ferrex.content_library_ids(p.account_id)",
    ),
    // RbacRepository::get_user_permissions (roles, grants, overrides)
    ("rbac", "user_roles ur"),
];

fn statement_kind(sql: &str) -> Option<&'static str> {
    MIDDLEWARE_STATEMENTS
        .iter()
        .find(|(_, needle)| sql.contains(needle))
        .map(|(kind, _)| *kind)
        .or_else(|| sql.contains("FROM user_permissions up").then_some("rbac"))
}

fn rbac_statements(statements: &[String]) -> usize {
    statements
        .iter()
        .filter(|sql| statement_kind(sql) == Some("rbac"))
        .count()
}

/// Statements the authentication layer itself issues (session, touch,
/// account, corpus, RBAC).
fn middleware_statements(
    statements: &[String],
) -> Vec<(&'static str, &String)> {
    statements
        .iter()
        .filter_map(|sql| statement_kind(sql).map(|kind| (kind, sql)))
        .collect()
}

fn kinds(statements: &[(&'static str, &String)]) -> Vec<&'static str> {
    statements.iter().map(|(kind, _)| *kind).collect()
}

async fn grant_admin(state: &AppState, user: Uuid) -> Result<()> {
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|role| role.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(user, role.id, user)
        .await?;
    Ok(())
}

async fn last_activity(
    pool: &PgPool,
    user: Uuid,
) -> Result<chrono::DateTime<chrono::Utc>> {
    Ok(sqlx::query_scalar(
        "SELECT last_activity FROM auth_sessions WHERE user_id=$1 AND revoked=FALSE ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user)
    .fetch_one(pool)
    .await?)
}

async fn age_session(pool: &PgPool, user: Uuid) -> Result<()> {
    sqlx::query("UPDATE auth_sessions SET last_activity = NOW() - interval '1 hour' WHERE user_id=$1")
        .bind(user)
        .execute(pool)
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn image_requests_skip_rbac_and_fresh_touch_but_keep_every_rule(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .mock_transport()
        .build(router)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "round_trip_owner")
            .await?;
    let (account, token) =
        common::create_test_account(&server, &state, "round_trip_viewer")
            .await?;
    grant_admin(&state, owner).await?;
    let owner_bearer = format!("Bearer {owner_token}");
    let bearer = format!("Bearer {token}");

    let library = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Round Trip Library','movies',ARRAY['/round-trip'])").bind(library).execute(&pool).await?;
    let movie = Uuid::new_v4();
    let file = Uuid::new_v4();
    let image = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/round-trip/movie.mkv','movie.mkv',100)").bind(file).bind(library).bind(movie).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,321,'Round Trip',1)").bind(movie).bind(library).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/round-trip.jpg',$2,'movie',100,150,0,0)").bind(image).bind(movie).execute(&pool).await?;
    let integrity = "sha256-round-trip-image";
    let blob = ImageFileStore::token_from_integrity(integrity);
    sqlx::query("INSERT INTO cached_images(image_id,image_variant,width,height,size_variant,cache_key,integrity,byte_len) VALUES($1,'poster',100,150,'original','round-trip-art',$2,20)").bind(image).bind(integrity).execute(&pool).await?;
    let policy_path = format!("/api/v1/admin/users/{account}/content-access");
    server
        .put(&policy_path)
        .add_header("authorization", owner_bearer.as_str())
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[library]}))
        .await
        .assert_status_ok();

    let blob_path = replace_param(v1::images::BLOB_ITEM, "{token}", &blob);
    let etag = format!("\"{blob}\"");
    let blob_get = || {
        server
            .get(&blob_path)
            .add_header("authorization", bearer.as_str())
            .add_header("if-none-match", etag.as_str())
    };

    // Warm-up so connection setup statements do not count below.
    blob_get().await.assert_status(StatusCode::NOT_MODIFIED);

    // Capture fresh and stale requests before asserting, so the same file
    // also reports the counts when run against the base tree.
    let before = last_activity(&pool, account).await?;
    let (fresh_response, fresh) = capture(blob_get().into_future()).await;
    let after_fresh = last_activity(&pool, account).await?;
    let fresh_middleware = middleware_statements(&fresh);
    println!(
        "fresh blob GET: {} statements total, {} in auth middleware {:?}",
        fresh.len(),
        fresh_middleware.len(),
        kinds(&fresh_middleware)
    );
    age_session(&pool, account).await?;
    let aged = last_activity(&pool, account).await?;
    let (stale_response, stale) = capture(blob_get().into_future()).await;
    let touched = last_activity(&pool, account).await?;
    let stale_middleware = middleware_statements(&stale);
    println!(
        "stale blob GET: {} statements total, {} in auth middleware {:?}",
        stale.len(),
        stale_middleware.len(),
        kinds(&stale_middleware)
    );

    // Fresh session: session lookup, account and corpus only.
    fresh_response.assert_status(StatusCode::NOT_MODIFIED);
    assert_eq!(rbac_statements(&fresh), 0, "image auth loads no RBAC");
    assert_eq!(
        kinds(&fresh_middleware),
        ["session", "user", "corpus"],
        "{fresh:#?}"
    );
    assert_eq!(count(&fresh, "UPDATE auth_sessions"), 0);
    assert_eq!(count(&fresh, "auth_sessions"), 1);
    assert_eq!(after_fresh, before);

    // Stale session: the same plus exactly one guarded touch, which lands.
    stale_response.assert_status(StatusCode::NOT_MODIFIED);
    assert_eq!(
        kinds(&stale_middleware),
        ["session", "touch", "user", "corpus"],
        "{stale:#?}"
    );
    assert_eq!(count(&stale, "UPDATE auth_sessions"), 1);
    assert!(touched > aged + chrono::Duration::minutes(50));

    // Protected routes keep RBAC, now as two statements.
    let (response, protected) = capture(
        server
            .get(v1::users::CURRENT)
            .add_header("authorization", bearer.as_str())
            .into_future(),
    )
    .await;
    response.assert_status_ok();
    assert_eq!(rbac_statements(&protected), 2, "{protected:#?}");
    assert_eq!(count(&protected, "UPDATE auth_sessions"), 0);

    // A revoked library grant applies on the very next image request.
    server
        .put(&policy_path)
        .add_header("authorization", owner_bearer.as_str())
        .json(&json!({"expected_revision":2,"all_libraries":false,"library_ids":[]}))
        .await
        .assert_status_ok();
    blob_get().await.assert_status(StatusCode::NOT_FOUND);

    // A disallowed PIN/playback scope is refused before any content work.
    sqlx::query(
        "UPDATE auth_sessions SET scope='playback' WHERE user_id=$1 AND revoked=FALSE",
    )
    .bind(account)
    .execute(&pool)
    .await?;
    blob_get().await.assert_status(StatusCode::FORBIDDEN);
    sqlx::query(
        "UPDATE auth_sessions SET scope='full' WHERE user_id=$1 AND revoked=FALSE",
    )
    .bind(account)
    .execute(&pool)
    .await?;

    // Expired and revoked sessions are rejected without a touch.
    age_session(&pool, account).await?;
    sqlx::query("UPDATE auth_sessions SET created_at = NOW() - interval '3 hours', expires_at = NOW() - interval '2 hours' WHERE user_id=$1")
        .bind(account)
        .execute(&pool)
        .await?;
    let aged = last_activity(&pool, account).await?;
    let (response, expired) = capture(blob_get().into_future()).await;
    response.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(count(&expired, "UPDATE auth_sessions"), 0);
    assert_eq!(last_activity(&pool, account).await?, aged);
    sqlx::query("UPDATE auth_sessions SET expires_at = NOW() + interval '1 hour', revoked = TRUE WHERE user_id=$1")
        .bind(account)
        .execute(&pool)
        .await?;
    let revoked_activity: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT last_activity FROM auth_sessions WHERE user_id=$1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    let (response, revoked) = capture(blob_get().into_future()).await;
    response.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(count(&revoked, "UPDATE auth_sessions"), 0);
    let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT last_activity FROM auth_sessions WHERE user_id=$1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(after, revoked_activity);

    // A deactivated account is a 401 on the next image request.
    sqlx::query("UPDATE users SET is_active=FALSE WHERE id=$1")
        .bind(owner)
        .execute(&pool)
        .await?;
    server
        .get(&blob_path)
        .add_header("authorization", owner_bearer.as_str())
        .add_header("if-none-match", etag.as_str())
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

/// The former three-statement fold, kept verbatim as the parity reference.
async fn legacy_permissions(
    pool: &PgPool,
    user: Uuid,
) -> Result<(Vec<Uuid>, HashMap<String, bool>)> {
    let roles: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM roles r INNER JOIN user_roles ur ON r.id = ur.role_id WHERE ur.user_id = $1 ORDER BY r.name",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    let role_permissions = sqlx::query(
        "SELECT DISTINCT p.name, true as granted FROM permissions p INNER JOIN role_permissions rp ON p.id = rp.permission_id INNER JOIN user_roles ur ON rp.role_id = ur.role_id WHERE ur.user_id = $1",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    let overrides = sqlx::query(
        "SELECT p.name, up.granted FROM user_permissions up INNER JOIN permissions p ON up.permission_id = p.id WHERE up.user_id = $1",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    let mut permissions = HashMap::new();
    for row in role_permissions {
        permissions.insert(row.try_get::<String, _>("name")?, true);
    }
    for row in overrides {
        permissions.insert(
            row.try_get::<String, _>("name")?,
            row.try_get::<bool, _>("granted")?,
        );
    }
    Ok((roles, permissions))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_statement_rbac_matches_the_legacy_fold(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (_router, state, _tempdir) = app.into_parts();
    let permissions: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM permissions ORDER BY name")
            .fetch_all(&pool)
            .await?;
    assert!(permissions.len() >= 6, "seeded permission catalogue");
    let user = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name,is_active) VALUES($1,'rbac_parity','rbac parity',TRUE)")
        .bind(user)
        .execute(&pool)
        .await?;

    // Two overlapping roles (shared permission => DISTINCT), named so their
    // order differs from insertion order.
    let zeta = Uuid::now_v7();
    let alpha = Uuid::now_v7();
    for (id, name) in [(zeta, "zeta-parity"), (alpha, "alpha-parity")] {
        sqlx::query("INSERT INTO roles(id,name,description,is_system) VALUES($1,$2,NULL,FALSE)")
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO user_roles(user_id,role_id,granted_by) VALUES($1,$2,$1)")
            .bind(user)
            .bind(id)
            .execute(&pool)
            .await?;
    }
    for (role, index) in [(zeta, 0), (zeta, 1), (alpha, 1), (alpha, 2)] {
        sqlx::query(
            "INSERT INTO role_permissions(role_id,permission_id) VALUES($1,$2)",
        )
        .bind(role)
        .bind(permissions[index].0)
        .execute(&pool)
        .await?;
    }

    let compare = |label: &'static str| {
        let state = state.clone();
        let pool = pool.clone();
        async move {
            let current =
                state.unit_of_work().rbac.get_user_permissions(user).await?;
            let (roles, legacy) = legacy_permissions(&pool, user).await?;
            assert_eq!(
                current.roles.iter().map(|role| role.id).collect::<Vec<_>>(),
                roles,
                "{label}: role order"
            );
            assert_eq!(current.permissions, legacy, "{label}: permissions");
            assert!(current.permission_details.is_none());
            anyhow::Ok(current)
        }
    };

    let roles_only = compare("roles only").await?;
    assert_eq!(roles_only.permissions.len(), 3);
    assert_eq!(
        roles_only
            .roles
            .iter()
            .map(|role| role.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha-parity", "zeta-parity"]
    );

    // A granted=false override revokes a role grant; a granted=true
    // override adds a permission no role carries; a false override on a
    // permission no role carries is recorded as denied.
    for (index, granted) in [(1, false), (3, true), (4, false)] {
        sqlx::query("INSERT INTO user_permissions(user_id,permission_id,granted,granted_by) VALUES($1,$2,$3,$1)")
            .bind(user)
            .bind(permissions[index].0)
            .bind(granted)
            .execute(&pool)
            .await?;
    }
    let overridden = compare("with overrides").await?;
    assert_eq!(overridden.permissions.get(&permissions[1].1), Some(&false));
    assert!(!overridden.has_permission(&permissions[1].1));
    assert!(overridden.has_permission(&permissions[3].1));
    assert_eq!(overridden.permissions.get(&permissions[4].1), Some(&false));

    // No roles at all: overrides alone.
    sqlx::query("DELETE FROM user_roles WHERE user_id=$1")
        .bind(user)
        .execute(&pool)
        .await?;
    let overrides_only = compare("overrides only").await?;
    assert!(overrides_only.roles.is_empty());
    assert_eq!(overrides_only.permissions.len(), 3);
    Ok(())
}
