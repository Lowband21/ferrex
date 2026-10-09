//! Route absence and explicit admission are independent of ordinary login.
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::routes::v1;
use ferrex_server::infra::startup::NoopStartupHooks;
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
mod common;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn diagnostic_export_route_requires_feature_and_fresh_admission(
    pool: PgPool,
) {
    let app = common::build_test_app_with_hooks(pool, &NoopStartupHooks)
        .await
        .unwrap();
    let (router, state, _temp) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .unwrap();
    let (_, token) =
        common::create_test_account(&server, &state, "export_owner")
            .await
            .unwrap();
    let path = format!(
        "{}?export_id={}&evaluation_revision={}&offset=0&limit=4",
        v1::discovery::EVALUATED_EVIDENCE
            .replace("{proposal_id}", &Uuid::new_v4().to_string()),
        Uuid::new_v4(),
        "a".repeat(64)
    );
    let result = server
        .get(&path)
        .add_header("Authorization", format!("Bearer {token}"))
        .await;
    #[cfg(feature = "discovery-diagnostics")]
    result.assert_status(StatusCode::FORBIDDEN);
    #[cfg(not(feature = "discovery-diagnostics"))]
    result.assert_status(StatusCode::NOT_FOUND);
}
