//! Actual mounted admin route, authorization and bounded JSON admission; no external provider calls.
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_server::{
    handlers::users::{CreateUserParams, UserService},
    infra::startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
mod common;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn discovery_model_routes_require_admin_and_bound_updates_before_provider_access(
    pool: PgPool,
) -> anyhow::Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temporary) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let path = "/api/v1/admin/discovery/model";
    server
        .get(path)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let (_, regular) =
        common::create_test_account(&server, &state, "discovery-settings-user")
            .await?;
    let auth = format!("Bearer {regular}");
    server
        .get(path)
        .add_header("authorization", &auth)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .put(path)
        .add_header("authorization", &auth)
        .json(&json!({"expected_revision":0,"override":null}))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let role: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM ferrex.roles WHERE name='admin'")
            .fetch_one(&pool)
            .await?;
    UserService::new(&state)
        .create_user(CreateUserParams {
            username: "discovery-settings-admin".into(),
            display_name: "Synthetic admin".into(),
            password: "Password#123".into(),
            is_active: true,
            role_ids: vec![role],
            ..Default::default()
        })
        .await?;
    let response=server.post("/api/v1/auth/login").json(&json!({"username":"discovery-settings-admin","password":"Password#123"})).await;
    response.assert_status_ok();
    let body: Value = response.json();
    let admin =
        format!("Bearer {}", body["data"]["access_token"].as_str().unwrap());
    let current = server.get(path).add_header("authorization", &admin).await;
    current.assert_status_ok();
    let revision = current.json::<Value>()["data"]["revision"].clone();
    server.put(path).add_header("authorization",&admin).json(&json!({"expected_revision":0,"override":{"model":"vendor/model?injected=true","provider":"provider"}})).await.assert_status(StatusCode::BAD_REQUEST);
    server
        .put(path)
        .add_header("authorization", &admin)
        .json(&json!({"expected_revision":9,"override":null}))
        .await
        .assert_status(StatusCode::CONFLICT);
    server.put(path).add_header("authorization",&admin).json(&json!({"expected_revision":0,"override":{"model":format!("vendor/{}","x".repeat(5000)),"provider":"provider"}})).await.assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    // The fixture has no Discovery runtime. A well-formed request cannot activate one.
    server
        .put(path)
        .add_header("authorization", &admin)
        .json(&json!({"expected_revision":revision,"override":null}))
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}
