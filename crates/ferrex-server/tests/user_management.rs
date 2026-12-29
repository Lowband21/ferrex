use std::net::SocketAddr;

use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::routes::{self, utils as route_utils};
use ferrex_server::infra::app_state::AppState;
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

mod common;
use common::build_test_app_with_hooks;

fn bearer(token: &str) -> String {
    format!("Bearer {}", token)
}

fn extract_token_field<'a>(body: &'a Value, key: &str) -> &'a str {
    body["data"][key]
        .as_str()
        .unwrap_or_else(|| panic!("missing token field: {key}"))
}

// Registration is intentionally closed in production. Seed fixture accounts
// through the same administration service, then obtain real password sessions.
async fn register_user(
    server: &TestServer,
    state: &AppState,
    username: &str,
    password: &str,
) -> Result<(String, String, String)> {
    let user = ferrex_server::handlers::users::UserService::new(state)
        .create_user(ferrex_server::handlers::users::CreateUserParams {
            username: username.into(),
            display_name: format!("{username} display"),
            password: password.into(),
            is_active: true,
            ..Default::default()
        })
        .await?;
    let response = server
        .post(routes::v1::auth::LOGIN)
        .json(&json!({"username":username, "password":password}))
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    Ok((
        user.id.to_string(),
        extract_token_field(&body, "access_token").to_string(),
        extract_token_field(&body, "refresh_token").to_string(),
    ))
}

async fn promote_to_admin(state: &AppState, user_id: Uuid) -> Result<()> {
    let unit_of_work = state.unit_of_work();
    let roles = unit_of_work.rbac.get_all_roles().await?;
    let admin_role = roles
        .into_iter()
        .find(|role| role.name == "admin")
        .expect("admin role seeded");

    unit_of_work
        .rbac
        .assign_user_role(user_id, admin_role.id, user_id)
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn user_management_requires_permissions(pool: PgPool) -> Result<()> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, tempdir) = app.into_parts();
    assert!(
        tempdir.path().join("cache").exists(),
        "test app should create cache directory structure"
    );

    let router: Router<()> = router.with_state(state.clone());
    let make_service =
        router.into_make_service_with_connect_info::<SocketAddr>();
    let server = TestServer::builder()
        .http_transport()
        .build(make_service)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;

    let (user_id, access_token, _) =
        register_user(&server, &state, "standard_user", "Password#123").await?;

    // List users should be forbidden without the admin users:read permission.
    let list = server
        .get(routes::v1::users::COLLECTION)
        .add_header("Authorization", bearer(&access_token))
        .await;
    list.assert_status(StatusCode::FORBIDDEN);

    // Creating a new user should also be forbidden.
    let create = server
        .post(routes::v1::users::COLLECTION)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "username": "another_user",
            "display_name": "Another",
            "password": "Another#123"
        }))
        .await;
    create.assert_status(StatusCode::FORBIDDEN);

    // Updating an existing user without permissions should fail.
    let update_path =
        route_utils::replace_param(routes::v1::users::ITEM, "{id}", &user_id);
    let update = server
        .put(&update_path)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({
            "display_name": "Updated",
        }))
        .await;
    update.assert_status(StatusCode::FORBIDDEN);

    // Deleting a user without permissions should fail before self-deletion guard.
    let delete = server
        .delete(&update_path)
        .add_header("Authorization", bearer(&access_token))
        .await;
    delete.assert_status(StatusCode::FORBIDDEN);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn admin_user_crud_flow_is_recorded(pool: PgPool) -> Result<()> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, tempdir) = app.into_parts();
    assert!(
        tempdir.path().join("cache").exists(),
        "test app should create cache directory structure"
    );

    let router: Router<()> = router.with_state(state.clone());
    let make_service =
        router.into_make_service_with_connect_info::<SocketAddr>();
    let server = TestServer::builder()
        .http_transport()
        .build(make_service)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;

    // Seed an admin user and promote them to the admin role so that they have the required permissions.
    let (admin_id_raw, admin_access, _admin_refresh) =
        register_user(&server, &state, "admin_user", "Admin#Pass123").await?;
    let admin_id = Uuid::parse_str(&admin_id_raw)?;
    promote_to_admin(&state, admin_id).await?;

    let recorded = "SELECT count(*) FROM server_changes";
    let changes_before: i64 = sqlx::query_scalar(recorded)
        .fetch_one(state.postgres().pool())
        .await?;

    // Create a managed user through the admin API.
    let create_response = server
        .post(routes::v1::users::COLLECTION)
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({
            "username": "managed_user",
            "display_name": "Managed User",
            "password": "Managed#Pass123",
            "email": "managed@example.com"
        }))
        .await;
    create_response.assert_status_ok();
    let created_body: Value = create_response.json();
    let managed_id_raw = created_body["data"]["id"]
        .as_str()
        .expect("id present")
        .to_string();
    let managed_id = Uuid::parse_str(&managed_id_raw)?;

    // Verify the user exists in the repository with the expected fields.
    let stored_user = state
        .unit_of_work()
        .users
        .get_user_by_id(managed_id)
        .await?
        .expect("user persisted");
    assert_eq!(stored_user.username, "managed_user");
    assert_eq!(stored_user.display_name, "Managed User");
    assert!(stored_user.is_active);

    // Admin listing should include the newly created user.
    let list_response = server
        .get(routes::v1::users::COLLECTION)
        .add_header("Authorization", bearer(&admin_access))
        .await;
    list_response.assert_status_ok();
    let list_body: Value = list_response.json();
    let users = list_body["data"]["users"].as_array().expect("users array");
    let managed_entry = users
        .iter()
        .find(|entry| entry["username"].as_str() == Some("managed_user"))
        .expect("managed_user present in listing");
    assert_eq!(managed_entry["session_count"].as_u64(), Some(0));

    // Update the managed user profile.
    let update_path = route_utils::replace_param(
        routes::v1::users::ITEM,
        "{id}",
        &managed_id_raw,
    );
    let update_response = server
        .put(&update_path)
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({
            "display_name": "Updated Managed",
            "email": "updated@example.com",
        }))
        .await;
    update_response.assert_status_ok();
    let updated_user = state
        .unit_of_work()
        .users
        .get_user_by_id(managed_id)
        .await?
        .expect("user updated");
    assert_eq!(updated_user.display_name, "Updated Managed");
    assert_eq!(updated_user.email.as_deref(), Some("updated@example.com"));

    // Log in as the managed user to create active sessions and refresh tokens.
    let login_response = server
        .post(routes::v1::auth::LOGIN)
        .json(&json!({
            "username": "managed_user",
            "password": "Managed#Pass123"
        }))
        .await;
    login_response.assert_status_ok();
    let login_body: Value = login_response.json();
    let managed_access =
        extract_token_field(&login_body, "access_token").to_string();
    let managed_refresh =
        extract_token_field(&login_body, "refresh_token").to_string();
    assert!(!managed_access.is_empty());
    assert!(!managed_refresh.is_empty());

    // The listing should now show one active session for the managed user.
    let list_after_login = server
        .get(routes::v1::users::COLLECTION)
        .add_header("Authorization", bearer(&admin_access))
        .await;
    list_after_login.assert_status_ok();
    let list_after_login_body: Value = list_after_login.json();
    let users_after_login =
        list_after_login_body["data"]["users"].as_array().unwrap();
    let managed_entry_after_login = users_after_login
        .iter()
        .find(|entry| entry["username"].as_str() == Some("managed_user"))
        .expect("managed_user present after login");
    assert_eq!(managed_entry_after_login["session_count"].as_u64(), Some(1));

    // Confirm the database reflects the active session and refresh token before deletion.
    let sessions_before: i64 = sqlx::query!(
        "SELECT COUNT(*) as \"count!\" FROM auth_sessions WHERE user_id = $1",
        managed_id
    )
    .fetch_one(state.postgres().pool())
    .await?
    .count;
    assert_eq!(
        sessions_before, 1,
        "expected one active session before deletion"
    );

    let refresh_before: i64 = sqlx::query!(
        "SELECT COUNT(*) as \"count!\" FROM auth_refresh_tokens WHERE user_id = $1",
        managed_id
    )
    .fetch_one(state.postgres().pool())
    .await?
    .count;
    assert_eq!(
        refresh_before, 1,
        "expected one refresh token before deletion"
    );

    // Delete the managed user and ensure the response code is 204 NO CONTENT.
    let delete_response = server
        .delete(&update_path)
        .add_header("Authorization", bearer(&admin_access))
        .await;
    delete_response.assert_status(StatusCode::NO_CONTENT);

    // The user should now be absent from the repository and all sessions should be gone.
    let deleted_user = state
        .unit_of_work()
        .users
        .get_user_by_id(managed_id)
        .await?;
    assert!(deleted_user.is_none(), "user record should be removed");

    let sessions_after: i64 = sqlx::query!(
        "SELECT COUNT(*) as \"count!\" FROM auth_sessions WHERE user_id = $1",
        managed_id
    )
    .fetch_one(state.postgres().pool())
    .await?
    .count;
    assert_eq!(
        sessions_after, 0,
        "all sessions must be revoked after deletion"
    );

    let refresh_after: i64 = sqlx::query!(
        "SELECT COUNT(*) as \"count!\" FROM auth_refresh_tokens WHERE user_id = $1",
        managed_id
    )
    .fetch_one(state.postgres().pool())
    .await?
    .count;
    assert_eq!(
        refresh_after, 0,
        "all refresh tokens must be removed after deletion"
    );

    let changes_after: i64 = sqlx::query_scalar(recorded)
        .fetch_one(state.postgres().pool())
        .await?;
    assert_eq!(
        changes_after - changes_before,
        3,
        "create, update and delete are each recorded once"
    );

    Ok(())
}

/// The public role aliases must not let an authenticated viewer promote itself.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn role_endpoints_enforce_authority_and_preserve_assignments(
    pool: PgPool,
) -> Result<()> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer_id, viewer_access, _) =
        register_user(&server, &state, "viewer", "Viewer#Pass123").await?;
    let (admin_id, admin_access, _) =
        register_user(&server, &state, "operator", "Operator#Pass123").await?;
    promote_to_admin(&state, Uuid::parse_str(&admin_id)?).await?;
    let admin_role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .override_user_permission(
            Uuid::parse_str(&viewer_id)?,
            "users:read",
            false,
            Uuid::parse_str(&admin_id)?,
            None,
        )
        .await?;
    let viewer_roles = format!("/api/v1/users/{viewer_id}/roles");
    server
        .put(&viewer_roles)
        .add_header("Authorization", bearer(&viewer_access))
        .json(&json!([admin_role.id]))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server.post(&format!("/api/v1/users/{viewer_id}/permissions/override"))
        .add_header("Authorization", bearer(&viewer_access))
        .json(&json!({"user_id":viewer_id,"permission":"users:manage_roles", "granted":true, "reason":null}))
        .await.assert_status(StatusCode::FORBIDDEN);
    server
        .get(&format!("/api/v1/users/{admin_id}/permissions"))
        .add_header("Authorization", bearer(&viewer_access))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .get(&format!("/api/v1/users/{viewer_id}/permissions"))
        .add_header("Authorization", bearer(&viewer_access))
        .await
        .assert_status_ok();

    let before = state
        .unit_of_work()
        .rbac
        .get_user_permissions(Uuid::parse_str(&viewer_id)?)
        .await?;
    let before_ids: Vec<_> = before.roles.iter().map(|r| r.id).collect();
    server
        .put(&viewer_roles)
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!([Uuid::now_v7()]))
        .await
        .assert_status(StatusCode::CONFLICT);
    let after = state
        .unit_of_work()
        .rbac
        .get_user_permissions(Uuid::parse_str(&viewer_id)?)
        .await?;
    assert_eq!(
        before_ids,
        after.roles.iter().map(|r| r.id).collect::<Vec<_>>()
    );
    // Replaying the same replacement is safe and never duplicates assignments.
    for _ in 0..2 {
        server
            .put(&viewer_roles)
            .add_header("Authorization", bearer(&admin_access))
            .json(&json!(before_ids))
            .await
            .assert_status_ok();
    }
    server
        .put(&format!("/api/v1/users/{admin_id}/roles"))
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!([]))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let roles: Value = server
        .get("/api/v1/roles")
        .add_header("Authorization", bearer(&admin_access))
        .await
        .json();
    assert!(
        roles["data"]["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "admin")
            .unwrap()["permissions"]
            .as_array()
            .unwrap()
            .len()
            > 0
    );
    // Even an administrator needs a full password session for administration.
    sqlx::query(
        "UPDATE auth_sessions SET scope = 'playback' WHERE user_id = $1",
    )
    .bind(Uuid::parse_str(&admin_id)?)
    .execute(state.postgres().pool())
    .await?;
    server
        .put(&viewer_roles)
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!(before_ids))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .put(&format!("/api/v1/admin/users/{viewer_id}"))
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({"display_name":"Forbidden"}))
        .await
        .assert_status(StatusCode::FORBIDDEN);

    Ok(())
}

/// A failure after profile, credential and role writes must roll everything back.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn account_mutation_rolls_back_credentials_roles_sessions_and_audit(
    pool: PgPool,
) -> Result<()> {
    let app =
        build_test_app_with_hooks(pool.clone(), &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (admin_id, admin_access, _) =
        register_user(&server, &state, "operator", "Operator#Pass123").await?;
    promote_to_admin(&state, Uuid::parse_str(&admin_id)?).await?;
    let (user_id, user_access, _) =
        register_user(&server, &state, "managed", "Managed#Pass123").await?;
    let id = Uuid::parse_str(&user_id)?;
    let before = state
        .unit_of_work()
        .users
        .get_user_by_id(id)
        .await?
        .unwrap();
    let hash = state
        .unit_of_work()
        .users
        .get_user_password_hash(id)
        .await?
        .unwrap();
    let roles = state
        .unit_of_work()
        .rbac
        .get_user_permissions(id)
        .await?
        .roles;
    sqlx::raw_sql("CREATE FUNCTION reject_account_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected audit failure'; END $$; CREATE TRIGGER reject_account_audit BEFORE INSERT ON server_changes FOR EACH ROW EXECUTE FUNCTION reject_account_audit();").execute(&pool).await?;

    server.post("/api/v1/admin/users").add_header("Authorization", bearer(&admin_access))
        .json(&json!({"username":"failed_create", "display_name":"Uncommitted", "password":"Created#Pass123"}))
        .await.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        state
            .unit_of_work()
            .users
            .get_user_by_username("failed_create")
            .await?
            .is_none()
    );
    server.put(&format!("/api/v1/admin/users/{user_id}"))
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({"display_name":"Uncommitted", "new_password":"Changed#Pass123", "role_ids":[]}))
        .await.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    let after = state
        .unit_of_work()
        .users
        .get_user_by_id(id)
        .await?
        .unwrap();
    assert_eq!(before.display_name, after.display_name);
    assert_eq!(
        hash,
        state
            .unit_of_work()
            .users
            .get_user_password_hash(id)
            .await?
            .unwrap()
    );
    assert_eq!(
        roles.iter().map(|r| r.id).collect::<Vec<_>>(),
        state
            .unit_of_work()
            .rbac
            .get_user_permissions(id)
            .await?
            .roles
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    );
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&user_access))
        .await
        .assert_status_ok();
    sqlx::query("DROP TRIGGER reject_account_audit ON server_changes")
        .execute(&pool)
        .await?;

    // A successful repeat commits the complete edit and invalidates the old bearer.
    server.put(&format!("/api/v1/admin/users/{user_id}"))
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({"display_name":"Committed", "new_password":"Changed#Pass123", "role_ids":[]}))
        .await.assert_status_ok();
    assert_eq!(
        state
            .unit_of_work()
            .users
            .get_user_by_id(id)
            .await?
            .unwrap()
            .display_name,
        "Committed"
    );
    assert!(
        state
            .unit_of_work()
            .rbac
            .get_user_permissions(id)
            .await?
            .roles
            .is_empty()
    );
    assert!(
        state.auth_crypto().verify_password(
            "Changed#Pass123",
            &state
                .unit_of_work()
                .users
                .get_user_password_hash(id)
                .await?
                .unwrap()
        )?
    );
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&user_access))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn self_profile_edit_is_atomic_and_inactive_bearers_are_denied(
    pool: PgPool,
) -> Result<()> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (user_id, access, _) =
        register_user(&server, &state, "profile", "Profile#Pass123").await?;
    server.put("/api/v1/users/me").add_header("Authorization", bearer(&access))
        .json(&json!({"display_name":"Rejected", "new_password":"Changed#Pass123", "current_password":"wrong"}))
        .await.assert_status(StatusCode::FORBIDDEN);
    assert_eq!(
        state
            .unit_of_work()
            .users
            .get_user_by_id(Uuid::parse_str(&user_id)?)
            .await?
            .unwrap()
            .display_name,
        "profile display"
    );
    let saved: Value = server
        .put("/api/v1/users/me")
        .add_header("Authorization", bearer(&access))
        .json(&json!({"display_name":"My profile"}))
        .await
        .json();
    assert_eq!(saved["display_name"], "My profile");
    let (admin_id, admin_access, _) =
        register_user(&server, &state, "operator", "Operator#Pass123").await?;
    promote_to_admin(&state, Uuid::parse_str(&admin_id)?).await?;
    server
        .put(&format!("/api/v1/admin/users/{user_id}"))
        .add_header("Authorization", bearer(&admin_access))
        .json(&json!({"is_active":false}))
        .await
        .assert_status_ok();
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&access))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let listing: Value = server
        .get("/api/v1/users?include_inactive=true&search=profile")
        .add_header("Authorization", bearer(&admin_access))
        .await
        .json();
    assert_eq!(listing["data"]["users"][0]["is_active"], false);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn account_retries_conflicts_and_concurrent_admin_removal(
    pool: PgPool,
) -> Result<()> {
    use ferrex_server::handlers::users::{UpdateUserParams, UserService};
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (a, access, _) =
        register_user(&server, &state, "admin_a", "Operator#Pass123").await?;
    let (b, _, _) =
        register_user(&server, &state, "admin_b", "Operator#Pass123").await?;
    let a = Uuid::parse_str(&a)?;
    let b = Uuid::parse_str(&b)?;
    promote_to_admin(&state, a).await?;
    promote_to_admin(&state, b).await?;
    let create = json!({"username":"Create_Once", "display_name":"Created", "password":"Created#Pass123", "email":"one@example.com"});
    server
        .post("/api/v1/admin/users")
        .add_header("Authorization", bearer(&access))
        .json(&create)
        .await
        .assert_status_ok();
    server
        .post("/api/v1/admin/users")
        .add_header("Authorization", bearer(&access))
        .json(&create)
        .await
        .assert_status(StatusCode::CONFLICT);
    let created = state
        .unit_of_work()
        .users
        .get_user_by_username("Create_Once")
        .await?
        .unwrap();
    // A duplicate-email conflict must not commit the accompanying profile edit.
    let (other, _, _) =
        register_user(&server, &state, "other", "Other#Pass123").await?;
    server
        .put(&format!("/api/v1/admin/users/{other}"))
        .add_header("Authorization", bearer(&access))
        .json(&json!({"display_name":"Rejected", "email":"one@example.com"}))
        .await
        .assert_status(StatusCode::CONFLICT);
    assert_eq!(
        state
            .unit_of_work()
            .users
            .get_user_by_id(Uuid::parse_str(&other)?)
            .await?
            .unwrap()
            .display_name,
        "other display"
    );
    server
        .put(&format!("/api/v1/admin/users/{}", created.id))
        .add_header("Authorization", bearer(&access))
        .json(&json!({"email":"", "avatar_url":""}))
        .await
        .assert_status_ok();
    assert!(
        state
            .unit_of_work()
            .users
            .get_user_by_id(created.id)
            .await?
            .unwrap()
            .email
            .is_none()
    );

    // Opposing edits cannot both observe the other administrator as a survivor.
    let service_a = UserService::new(&state);
    let service_b = UserService::new(&state);
    let (remove_a, remove_b) = tokio::join!(
        service_a.update_user(
            a,
            UpdateUserParams {
                role_ids: Some(vec![]),
                updated_by: b,
                ..Default::default()
            }
        ),
        service_b.update_user(
            b,
            UpdateUserParams {
                role_ids: Some(vec![]),
                updated_by: a,
                ..Default::default()
            }
        ),
    );
    assert_ne!(remove_a.is_ok(), remove_b.is_ok());
    assert_eq!(
        state
            .unit_of_work()
            .rbac
            .get_users_with_role("admin")
            .await?
            .len(),
        1
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn session_lists_include_the_registered_device_name(
    pool: PgPool,
) -> Result<()> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let (user_id, _, _) =
        register_user(&server, &state, "named_sessions", "Session#Pass123")
            .await?;
    let login = server.post("/api/v1/auth/device/login").json(&json!({
        "username":"named_sessions", "password":"Session#Pass123", "remember_device":false,
        "device_info":{"device_id":Uuid::new_v4(), "device_name":"Living room QA", "platform":"linux", "app_version":"test"}
    })).await;
    login.assert_status_ok();
    let login: Value = login.json();
    let access = extract_token_field(&login, "access_token");
    let session_id = extract_token_field(&login, "session_id");
    let own: Value = server
        .get("/api/v1/users/sessions")
        .add_header("Authorization", bearer(access))
        .await
        .json();
    assert_eq!(
        own.as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == session_id)
            .unwrap()["device_name"],
        "Living room QA"
    );
    promote_to_admin(&state, Uuid::parse_str(&user_id)?).await?;
    let admin: Value = server
        .get(&format!("/api/v1/admin/users/{user_id}/sessions"))
        .add_header("Authorization", bearer(access))
        .await
        .json();
    let sessions = admin.get("data").unwrap_or(&admin).as_array().unwrap();
    assert_eq!(
        sessions
            .iter()
            .find(|session| session["id"] == session_id)
            .unwrap()["device_name"],
        "Living room QA"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn self_sessions_enforce_ownership_and_logout_rolls_back_on_failure(
    pool: PgPool,
) -> Result<()> {
    let app =
        build_test_app_with_hooks(pool.clone(), &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (a, access_a, _) =
        register_user(&server, &state, "session_a", "Session#Pass123").await?;
    let (b, access_b, _) =
        register_user(&server, &state, "session_b", "Session#Pass123").await?;
    let list: Value = server
        .get("/api/v1/users/sessions")
        .add_header("Authorization", bearer(&access_b))
        .await
        .json();
    assert_eq!(list.as_array().unwrap().len(), 1);
    let session_b = list[0]["id"].as_str().unwrap();
    server
        .delete(&format!("/api/v1/users/sessions/{session_b}"))
        .add_header("Authorization", bearer(&access_a))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&access_b))
        .await
        .assert_status_ok();
    server
        .delete(&format!("/api/v1/users/sessions/{session_b}"))
        .add_header("Authorization", bearer(&access_b))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&access_b))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    assert!(
        state
            .auth_service()
            .list_sessions_for_user(Uuid::parse_str(&b)?)
            .await?
            .is_empty()
    );

    sqlx::query("UPDATE users SET preferences = jsonb_set(preferences, '{auto_login_enabled}', 'true'::jsonb, true) WHERE id = $1")
        .bind(Uuid::parse_str(&a)?).execute(&pool).await?;
    sqlx::raw_sql("CREATE FUNCTION reject_logout() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected revocation failure'; END $$; CREATE TRIGGER reject_logout BEFORE UPDATE ON auth_refresh_tokens FOR EACH ROW EXECUTE FUNCTION reject_logout();").execute(&pool).await?;
    for route in ["/api/v1/auth/logout", "/api/v1/auth/logout-everywhere"] {
        server
            .post(route)
            .add_header("Authorization", bearer(&access_a))
            .await
            .assert_status(StatusCode::INTERNAL_SERVER_ERROR);
        server
            .get("/api/v1/users/me")
            .add_header("Authorization", bearer(&access_a))
            .await
            .assert_status_ok();
    }
    assert!(
        state
            .unit_of_work()
            .users
            .get_user_by_id(Uuid::parse_str(&a)?)
            .await?
            .unwrap()
            .preferences
            .auto_login_enabled
    );
    sqlx::query("DROP TRIGGER reject_logout ON auth_refresh_tokens")
        .execute(&pool)
        .await?;
    // Signing out one device leaves the choice to stay signed in. Signing out
    // everywhere takes it back.
    server
        .post("/api/v1/auth/logout-everywhere")
        .add_header("Authorization", bearer(&access_a))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert!(
        !state
            .unit_of_work()
            .users
            .get_user_by_id(Uuid::parse_str(&a)?)
            .await?
            .unwrap()
            .preferences
            .auto_login_enabled
    );
    server
        .get("/api/v1/users/me")
        .add_header("Authorization", bearer(&access_a))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_look_reaches_every_app_of_the_account(pool: PgPool) -> Result<()> {
    use routes::v1::users::{CURRENT, CURRENT_PREFERENCES, LOOK};
    let app =
        build_test_app_with_hooks(pool.clone(), &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (user_id, access, _) =
        register_user(&server, &state, "looks", "Looks#Pass123").await?;
    let (_, other, _) =
        register_user(&server, &state, "plain", "Plain#Pass123").await?;
    let read = async |access: &str, path: &str| {
        server
            .get(path)
            .add_header("Authorization", bearer(access))
            .await
    };
    let choose = async |look: &Value, ago: u64| {
        let chosen = server
            .put(LOOK)
            .add_header("Authorization", bearer(&access))
            .json(&json!({"chosen": look, "seconds_ago": ago}))
            .await;
        chosen.assert_status_ok();
        chosen.json::<Value>()["data"].clone()
    };
    server
        .get(LOOK)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    // Nobody has chosen one, so it is the usual one.
    let usual = read(&access, LOOK).await.json::<Value>()["data"].clone();
    assert!(usual["chosen"].is_null());
    assert_eq!(usual["colors"]["color.accent"], "#85C6C8FF");

    // The apps for phones and televisions get other colors and a picture.
    let violet = json!({
        "colors": {
            "seed": {"hue": 300.0, "strength": 60.0, "light": 70.0},
            "pairing": "Alone",
            "panels": 150.0,
        },
        "wallpaper": 7,
        "wallpaper_shows": 80.0,
    });
    let chosen = choose(&violet, 60).await;
    assert_eq!(chosen["chosen"], violet);
    assert_ne!(
        chosen["colors"]["color.accent"],
        usual["colors"]["color.accent"]
    );
    assert_ne!(chosen["picture"], usual["picture"]);
    let again = read(&access, LOOK).await.json::<Value>();
    assert_eq!(again["data"], chosen);
    // A computer that was offline tells of an older choice only now.
    let older = choose(&json!({"wallpaper": 9}), 3600).await;
    assert_eq!(older, chosen);
    let again = read(&access, LOOK).await.json::<Value>();
    assert_eq!(again["data"], chosen);
    let picture = |look: &Value| {
        format!("{LOOK}/pictures/{}", look["picture"].as_str().unwrap())
    };
    let painted = read(&access, &picture(&chosen)).await;
    painted.assert_status_ok();
    assert_eq!(painted.header("content-type"), "image/png");
    let kept = painted.header("cache-control");
    assert!(kept.to_str()?.contains("immutable"));
    let painted = image::load_from_memory(painted.as_bytes())?.into_rgb8();
    assert_eq!(painted.dimensions(), (1536, 1024));
    let average = |channel: usize| {
        let all = painted.pixels().map(|point| u64::from(point.0[channel]));
        all.sum::<u64>() / u64::from(1536_u32 * 1024)
    };
    // A picture in violet has more red and blue than green.
    assert!(average(0) > average(1) && average(2) > average(1));

    // Everybody has a look and a picture of their own.
    let theirs = read(&other, LOOK).await.json::<Value>();
    assert_eq!(theirs["data"], usual);
    read(&other, &picture(&chosen))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    read(&other, &picture(&usual)).await.assert_status_ok();
    read(&access, &picture(&usual))
        .await
        .assert_status(StatusCode::NOT_FOUND);

    // What makes no sense becomes the nearest one that there is.
    let strange = json!({"wallpaper_shows": 1e60, "colors": {"panels": -5.0}});
    let nearest = choose(&strange, 0).await;
    assert_eq!(nearest["chosen"]["wallpaper_shows"], 50.0);
    assert_eq!(nearest["chosen"]["colors"]["panels"], 0.0);
    server
        .put(LOOK)
        .add_header("Authorization", bearer(&access))
        .json(&json!({"chosen": {"colors": {"pairing": "nobody knows"}}}))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    // Other preferences stay, and one that only a newer version can read
    // keeps nobody out.
    server
        .put(CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(&access))
        .json(&json!({"subtitle_mode": "on"}))
        .await
        .assert_status_ok();
    assert_eq!(choose(&violet, 0).await, chosen);
    let preferences = read(&access, CURRENT_PREFERENCES).await;
    assert_eq!(preferences.json::<Value>()["data"]["subtitle_mode"], "on");
    sqlx::query(
        "UPDATE users SET preferences = jsonb_set(preferences, '{look}', \
         '{\"colors\": \"of a newer version\"}') WHERE id = $1",
    )
    .bind(Uuid::parse_str(&user_id)?)
    .execute(&pool)
    .await?;
    read(&access, CURRENT).await.assert_status_ok();
    let unreadable = read(&access, LOOK).await.json::<Value>();
    assert_eq!(unreadable["data"], usual);

    // An account without any preferences keeps the first one as well.
    sqlx::query("UPDATE users SET preferences = '{}' WHERE id = $1")
        .bind(Uuid::parse_str(&user_id)?)
        .execute(&pool)
        .await?;
    assert_eq!(choose(&violet, 0).await, chosen);
    let again = read(&access, LOOK).await.json::<Value>();
    assert_eq!(again["data"], chosen);

    // The clock of the server was ahead when this one was chosen.
    sqlx::query(
        "UPDATE users SET preferences = jsonb_set(preferences, '{look,at}', \
         '9999999999') WHERE id = $1",
    )
    .bind(Uuid::parse_str(&user_id)?)
    .execute(&pool)
    .await?;
    let ninth = choose(&json!({"wallpaper": 9}), 60).await;
    assert_eq!(ninth["chosen"]["wallpaper"], 9);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn preference_update_keeps_a_concurrent_deactivation(
    pool: PgPool,
) -> Result<()> {
    use axum::{Extension, Json, extract::State};
    use ferrex_server::handlers::users::auth::user_preferences::{
        UpdatePreferencesRequest, update_preferences,
    };
    let app =
        build_test_app_with_hooks(pool.clone(), &NoopStartupHooks).await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (user_id, access, _) =
        register_user(&server, &state, "prefs", "Prefs#Pass123").await?;
    let saved: Value = server
        .put(routes::v1::users::CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(&access))
        .json(&json!({"auto_login_enabled": true}))
        .await
        .json();
    assert_eq!(saved["data"]["auto_login_enabled"], true);
    let read: Value = server
        .get(routes::v1::users::CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(&access))
        .await
        .json();
    assert_eq!(read["data"]["auto_login_enabled"], true);

    for mode in ["off", "on", "auto"] {
        let written: Value = server
            .put(routes::v1::users::CURRENT_PREFERENCES)
            .add_header("Authorization", bearer(&access))
            .json(&json!({"subtitle_mode": mode}))
            .await
            .json();
        assert_eq!(written["data"]["subtitle_mode"], mode);
        let read: Value = server
            .get(routes::v1::users::CURRENT_PREFERENCES)
            .add_header("Authorization", bearer(&access))
            .await
            .json();
        assert_eq!(read["data"]["subtitle_mode"], mode);
        assert_eq!(read["data"]["auto_login_enabled"], true);
    }
    server
        .put(routes::v1::users::CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(&access))
        .json(&json!({"subtitle_mode": "invalid"}))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    // The middleware loaded this copy before an admin renamed and
    // deactivated the account; the preference write must not restore it.
    let id = Uuid::parse_str(&user_id)?;
    let snapshot = state
        .unit_of_work()
        .users
        .get_user_by_id(id)
        .await?
        .unwrap();
    sqlx::query(
        "UPDATE users SET display_name = 'Renamed', is_active = false WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await?;
    let Json(response) = update_preferences(
        State(state.clone()),
        Extension(snapshot),
        Extension(None),
        Extension(ferrex_core::domain::users::auth::domain::value_objects::SessionScope::Full),
        Json(UpdatePreferencesRequest {
            auto_login_enabled: Some(false),
            subtitle_mode: Some(
                ferrex_core::api::types::playback_defaults::SubtitleMode::Off,
            ),
        }),
    )
    .await?;
    assert!(!response.data.unwrap().auto_login_enabled);
    let stored = state
        .unit_of_work()
        .users
        .get_user_by_id(id)
        .await?
        .unwrap();
    assert!(!stored.is_active);
    assert_eq!(stored.display_name, "Renamed");
    assert_eq!(
        stored.preferences.subtitle_preferences.effective_mode(),
        ferrex_core::api::types::playback_defaults::SubtitleMode::Off
    );
    assert!(!stored.preferences.auto_login_enabled);
    Ok(())
}
