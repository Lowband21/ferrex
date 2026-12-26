use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
use chrono::Utc;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

use ferrex_console::browser::OURS;
use ferrex_core::api::routes::v1;
use ferrex_server::handlers::users::setup::claim::reset_claim_rate_limiter_for_tests;
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};

mod common;
use common::build_test_app_with_hooks;

/// A server that has no account yet.
async fn new_server(pool: PgPool) -> Result<(TestServer, AppState, TempDir)> {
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
    Ok((server, state, tempdir))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn claim_flow_allows_admin_creation(pool: PgPool) -> Result<()> {
    reset_claim_rate_limiter_for_tests().await;
    let (server, state, _tempdir) = new_server(pool).await?;

    let start = server
        .post(v1::setup::CLAIM_START)
        .json(&json!({"device_name": "Player"}))
        .await;
    start.assert_status_ok();
    let start_body: serde_json::Value = start.json();
    let claim_code = start_body["data"]["claim_code"]
        .as_str()
        .expect("claim code present")
        .to_string();

    let confirm = server
        .post(v1::setup::CLAIM_CONFIRM)
        .json(&json!({"claim_code": claim_code}))
        .await;
    confirm.assert_status_ok();
    let confirm_body: serde_json::Value = confirm.json();
    let claim_token = confirm_body["data"]["claim_token"]
        .as_str()
        .expect("claim token present")
        .to_string();

    let password = format!("Setup-Fixture-9!{}", Uuid::new_v4());
    let status: serde_json::Value = server.get(v1::setup::STATUS).await.json();
    assert_eq!(status["data"]["requires_setup_token"], true);
    for guess in [json!(null), json!("AAAA-AAAA-AAAA")] {
        let stranger = server
            .post(v1::setup::CREATE_ADMIN)
            .json(&json!({
                "username": "stranger",
                "display_name": "Stranger",
                "password": password,
                "setup_token": guess,
                "claim_token": claim_token
            }))
            .await;
        stranger.assert_status(StatusCode::UNAUTHORIZED);
    }
    let create_admin = server
        .post(v1::setup::CREATE_ADMIN)
        .json(&json!({
            "username": "PrimaryAdmin ",
            "display_name": "Administrator",
            "password": password,
            "setup_token": state.setup_code().code(),
            "claim_token": claim_token
        }))
        .await;
    assert_eq!(create_admin.status_code(), StatusCode::OK);
    let created: serde_json::Value = create_admin.json();
    let bearer = format!(
        "Bearer {}",
        created["data"]["access_token"]
            .as_str()
            .expect("setup access token present")
    );
    let current = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer.clone())
        .await;
    assert_eq!(current.status_code(), StatusCode::OK);
    let current_body: serde_json::Value = current.json();
    assert_eq!(current_body["data"]["username"], "primaryadmin");
    let user_id = current_body["data"]["id"]
        .as_str()
        .expect("user id present");
    let recorded: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT actor_id, summary FROM server_changes ORDER BY changed_at",
    )
    .fetch_all(state.postgres().pool())
    .await?;
    let summary = "Set up the server and created the account primaryadmin";
    assert_eq!(recorded, [(user_id.parse()?, summary.into())]);
    let permissions = server
        .get(v1::roles::MY_PERMISSIONS)
        .add_header("Authorization", bearer)
        .await;
    assert_eq!(permissions.status_code(), StatusCode::OK);
    let permissions_body: serde_json::Value = permissions.json();
    assert_eq!(permissions_body["data"]["user_id"], user_id);
    assert!(
        permissions_body["data"]["roles"]
            .as_array()
            .expect("roles present")
            .iter()
            .any(|role| role["name"] == "admin")
    );

    // Desktop setup next exchanges the new account password for a device session.
    let device_login = server
        .post(v1::auth::device::LOGIN)
        .json(&json!({
            "username": "primaryadmin",
            "password": password,
            "remember_device": false,
            "device_info": {
                "device_id": Uuid::new_v4(),
                "device_name": "Setup fixture desktop",
                "platform": "linux",
                "app_version": "1.0.0"
            }
        }))
        .await;
    assert_eq!(device_login.status_code(), StatusCode::OK);
    let device_body: serde_json::Value = device_login.json();
    let device_bearer = format!(
        "Bearer {}",
        device_body["data"]["access_token"]
            .as_str()
            .expect("device access token present")
    );
    let device_current = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", device_bearer)
        .await;
    assert_eq!(device_current.status_code(), StatusCode::OK);
    let device_current_body: serde_json::Value = device_current.json();
    assert_eq!(device_current_body["data"]["id"], user_id);

    let second_attempt = server
        .post(v1::setup::CREATE_ADMIN)
        .json(&json!({
            "username": "admin2",
            "display_name": "Duplicate",
            "password": "StrongPass9",
            "claim_token": "ignored"
        }))
        .await;
    second_attempt.assert_status(StatusCode::FORBIDDEN);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn claim_reset_revokes_pending_codes(pool: PgPool) -> Result<()> {
    reset_claim_rate_limiter_for_tests().await;
    let (server, state, _tempdir) = new_server(pool).await?;

    let start = server
        .post(v1::setup::CLAIM_START)
        .json(&json!({"device_name": "Living Room"}))
        .await;
    start.assert_status_ok();
    let start_body: serde_json::Value = start.json();
    let claim_code = start_body["data"]["claim_code"]
        .as_str()
        .expect("claim code present")
        .to_string();

    let confirm = server
        .post(v1::setup::CLAIM_CONFIRM)
        .json(&json!({"claim_code": claim_code}))
        .await;
    confirm.assert_status_ok();
    let confirmed: serde_json::Value = confirm.json();
    let old_token = confirmed["data"]["claim_token"]
        .as_str()
        .expect("claim token present");
    let password = format!("Setup-Recovery-9!{}", Uuid::new_v4());

    let revoked = state
        .setup_claim_service()
        .revoke_all(Some("integration-test reset"))
        .await?;
    assert_eq!(revoked, 1);

    state.setup_claim_service().purge_stale(Utc::now()).await?;

    let reuse = server
        .post(v1::setup::CLAIM_CONFIRM)
        .json(&json!({"claim_code": claim_code}))
        .await;
    reuse.assert_status(StatusCode::BAD_REQUEST);

    let stale_submission = server
        .post(v1::setup::CREATE_ADMIN)
        .json(&json!({
            "username": "recoveredadmin",
            "display_name": "Recovered Administrator",
            "password": password,
            "setup_token": state.setup_code().code(),
            "claim_token": old_token
        }))
        .await;
    assert_eq!(stale_submission.status_code(), StatusCode::FORBIDDEN);

    reset_claim_rate_limiter_for_tests().await;

    let restart = server
        .post(v1::setup::CLAIM_START)
        .json(&json!({"device_name": "Living Room"}))
        .await;
    restart.assert_status_ok();
    let restart_body: serde_json::Value = restart.json();
    let new_code = restart_body["data"]["claim_code"]
        .as_str()
        .expect("new claim code present");
    assert_ne!(new_code, claim_code);
    let reconfirm = server
        .post(v1::setup::CLAIM_CONFIRM)
        .json(&json!({"claim_code": new_code}))
        .await;
    assert_eq!(reconfirm.status_code(), StatusCode::OK);
    let reconfirmed: serde_json::Value = reconfirm.json();
    let new_token = reconfirmed["data"]["claim_token"]
        .as_str()
        .expect("replacement claim token present");
    let recovered = server
        .post(v1::setup::CREATE_ADMIN)
        .json(&json!({
            "username": "recoveredadmin",
            "display_name": "Recovered Administrator",
            "password": password,
            "setup_token": state.setup_code().code(),
            "claim_token": new_token
        }))
        .await;
    assert_eq!(recovered.status_code(), StatusCode::OK);
    let recovered_body: serde_json::Value = recovered.json();
    let bearer = format!(
        "Bearer {}",
        recovered_body["data"]["access_token"]
            .as_str()
            .expect("recovered access token present")
    );
    let current = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer)
        .await;
    assert_eq!(current.status_code(), StatusCode::OK);
    let current_body: serde_json::Value = current.json();
    assert_eq!(current_body["data"]["username"], "recoveredadmin");

    Ok(())
}

/// A browser signs in by itself afterwards, because it needs cookies. Tokens
/// that it drops would be a sign-in that nobody recognises.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_browser_that_sets_the_server_up_is_not_signed_in_by_it(
    pool: PgPool,
) -> Result<()> {
    reset_claim_rate_limiter_for_tests().await;
    let (server, state, _tempdir) = new_server(pool).await?;
    let send = async |path: &str, body: Value| {
        let request = server.post(path).add_header(OURS, "1");
        let answer = request.json(&body).await;
        answer.assert_status_ok();
        answer.json::<Value>()["data"].clone()
    };
    let device = json!({"device_name": "Browser"});
    let claim = send(v1::setup::CLAIM_START, device).await;
    let code = json!({"claim_code": claim["claim_code"]});
    let claim = send(v1::setup::CLAIM_CONFIRM, code).await;
    let account = json!({
        "username": "anna",
        "display_name": "Anna",
        "password": format!("Setup-Fixture-9!{}", Uuid::new_v4()),
        "setup_token": state.setup_code().code(),
        "claim_token": claim["claim_token"],
    });
    let made = send(v1::setup::CREATE_ADMIN, account).await;
    assert_eq!(made, Value::Null);
    let count = |table: &str| {
        let count = format!("SELECT count(*) FROM {table}");
        let pool = state.postgres().pool().clone();
        async move { sqlx::query_scalar::<_, i64>(&count).fetch_one(&pool).await }
    };
    assert_eq!(
        (count("users").await?, count("auth_sessions").await?),
        (1, 0)
    );
    Ok(())
}

/// Whoever never got the answer to a start does not have to wait until that
/// claim has expired.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_claim_replaces_one_that_nobody_confirmed(
    pool: PgPool,
) -> Result<()> {
    let (server, _state, _tempdir) = new_server(pool).await?;
    let start = || {
        let device = json!({"device_name": "Browser"});
        server.post(v1::setup::CLAIM_START).json(&device)
    };
    let confirm = |claim: &Value| {
        let code = json!({"claim_code": claim["data"]["claim_code"]});
        server.post(v1::setup::CLAIM_CONFIRM).json(&code)
    };
    let lost = start().await;
    lost.assert_status_ok();
    let next = start().await;
    next.assert_status_ok();
    let old = confirm(&lost.json()).await;
    assert_eq!(old.status_code(), StatusCode::BAD_REQUEST);
    confirm(&next.json()).await.assert_status_ok();
    Ok(())
}
