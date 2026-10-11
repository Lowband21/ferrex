//! Actual socket requests through production authentication routes.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use ferrex_core::{
    api::types::tv_authorization::*,
    domain::users::auth::{
        device::Platform,
        domain::services::{tv_action_proof, tv_create_proof},
    },
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
mod common;
async fn server(
    pool: PgPool,
    peer: bool,
) -> Result<(TestServer, AppState, tempfile::TempDir)> {
    let app =
        common::build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let s = if peer {
        TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
    } else {
        TestServer::builder()
            .http_transport()
            .build(router.into_make_service())
    }
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok((s, state, temp))
}
async fn login(pool: &PgPool, state: &AppState, scope: &str) -> Result<String> {
    let id = Uuid::now_v7();
    let token = id.to_string();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'T1 HTTP fixture')").bind(id).bind(&token).execute(pool).await?;
    sqlx::query(
        "INSERT INTO user_credentials(user_id,password_hash) VALUES($1,$2)",
    )
    .bind(id)
    .bind(state.auth_crypto().hash_password("FixturePassword123!")?)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO auth_sessions(user_id,session_token_hash,expires_at,scope) VALUES($1,$2,now()+interval '1 hour',$3)").bind(id).bind(state.auth_crypto().hash_token(&token)).bind(scope).execute(pool).await?;
    Ok(format!("Bearer {token}"))
}
fn request(server_id: Uuid) -> (TvCreate, SigningKey) {
    let key = SigningKey::from_bytes(&[7; 32]);
    let mut r = TvCreate {
        server_id,
        create_id: Uuid::now_v7(),
        issued_at_ms: chrono::Utc::now().timestamp_millis().to_string(),
        device: TvDevice {
            device_id: Uuid::now_v7(),
            key_algorithm: "ed25519".into(),
            public_key: STANDARD.encode(key.verifying_key().as_bytes()),
            platform: Platform::Android,
            app_version: "1".into(),
            device_name: "TV".into(),
            hardware_id: None,
            user_agent: "TV-Fixture".into(),
            remember_device: false,
        },
        poll_secret: STANDARD.encode([9; 32]),
        signature: String::new(),
    };
    r.signature =
        STANDARD.encode(key.sign(&tv_create_proof(&r).unwrap()).to_bytes());
    (r, key)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn full_review_single_delivery_and_no_credentials_on_replay(
    pool: PgPool,
) -> Result<()> {
    let (s, state, _temp) = server(pool.clone(), true).await?;
    let full = login(&pool, &state, "full").await?;
    let playback = login(&pool, &state, "playback").await?;
    let caps = s.get("/api/v1/auth/tv/capabilities").await;
    caps.assert_status_ok();
    let caps: Value = caps.json();
    assert_eq!(caps["data"]["native_client_verified"], false);
    let (r, key) =
        request(serde_json::from_value(caps["data"]["server_id"].clone())?);
    let created = s
        .post("/api/v1/auth/tv/requests")
        .add_header("user-agent", "TV-Fixture")
        .json(&r)
        .await;
    created.assert_status_ok();
    assert_eq!(created.header("cache-control"), "no-store");
    let body: Value = created.json();
    let created: TvCreated = serde_json::from_value(body["data"].clone())?;
    let review = json!({"code":created.code});
    s.post("/api/v1/auth/tv/review")
        .json(&review)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    s.post("/api/v1/auth/tv/review")
        .add_header("authorization", &playback)
        .json(&review)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let reviewed = s
        .post("/api/v1/auth/tv/review")
        .add_header("authorization", &full)
        .json(&review)
        .await;
    reviewed.assert_status_ok();
    let reviewed: Value = reviewed.json();
    let reviewed: TvReview = serde_json::from_value(reviewed["data"].clone())?;
    let path =
        format!("/api/v1/auth/tv/requests/{}", created.status.challenge_id);
    let decision = TvDecision {
        decision_id: Uuid::now_v7(),
        expected_revision: reviewed.status.revision,
        request_digest: reviewed.request_digest,
        review_handle: reviewed.review_handle,
        approve: true,
    };
    let approved = s
        .post(&format!("{path}/decision"))
        .add_header("authorization", &full)
        .json(&decision)
        .await;
    approved.assert_status_ok();
    let approved: Value = approved.json();
    let mut action = TvAction {
        server_id: r.server_id,
        create_id: r.create_id,
        action_id: Uuid::now_v7(),
        expected_revision: approved["data"]["revision"]
            .as_str()
            .unwrap()
            .into(),
        request_digest: created.request_digest,
        poll_secret: r.poll_secret,
        signature: String::new(),
        original_redeem_id: None,
    };
    action.signature = STANDARD.encode(
        key.sign(
            &tv_action_proof("redeem", created.status.challenge_id, &action)
                .unwrap(),
        )
        .to_bytes(),
    );
    let issued = s.post(&format!("{path}/redeem")).json(&action).await;
    issued.assert_status_ok();
    let issued: Value = issued.json();
    assert_eq!(issued["data"]["credentials"]["scope"], "full");
    assert!(issued["data"]["credentials"]["access_token"].is_string());
    let replay = s.post(&format!("{path}/redeem")).json(&action).await;
    replay.assert_status_ok();
    let replay: Value = replay.json();
    assert!(replay["data"].get("credentials").is_none());
    assert_eq!(replay["data"]["status"]["state"], "issued");
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn forged_forwarding_cannot_change_counter_and_missing_peer_fails(
    pool: PgPool,
) -> Result<()> {
    let (s, _state, _temp) = server(pool.clone(), true).await?;
    let caps: Value = s.get("/api/v1/auth/tv/capabilities").await.json();
    let id = serde_json::from_value(caps["data"]["server_id"].clone())?;
    for n in 0..6 {
        let (mut r, _) = request(id);
        r.signature = STANDARD.encode([0; 64]);
        let response = s
            .post("/api/v1/auth/tv/requests")
            .add_header("user-agent", "TV-Fixture")
            .add_header("x-forwarded-for", format!("192.0.2.{n}"))
            .add_header("forwarded", format!("for=192.0.2.{n};proto=https"))
            .json(&r)
            .await;
        if n == 5 {
            assert_eq!(response.header("retry-after"), "300");
        }
        response.assert_status(if n < 5 {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::TOO_MANY_REQUESTS
        });
    }
    let (no_peer, _, _temp2) = server(pool, false).await?;
    let (r, _) = request(id);
    no_peer
        .post("/api/v1/auth/tv/requests")
        .add_header("user-agent", "TV-Fixture")
        .json(&r)
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn expired_code_and_changed_create_payload_never_recreate(
    pool: PgPool,
) -> Result<()> {
    let (s, state, _temp) = server(pool.clone(), true).await?;
    let full = login(&pool, &state, "full").await?;
    let caps: Value = s.get("/api/v1/auth/tv/capabilities").await.json();
    let (mut r, key) =
        request(serde_json::from_value(caps["data"]["server_id"].clone())?);
    let created = s
        .post("/api/v1/auth/tv/requests")
        .add_header("user-agent", "TV-Fixture")
        .json(&r)
        .await;
    created.assert_status_ok();
    let created: Value = created.json();
    let created: TvCreated = serde_json::from_value(created["data"].clone())?;
    sqlx::query("UPDATE tv_authorization_requests SET created_at=now()-interval '10 minutes',expires_at=now()-interval '1 second' WHERE id=$1").bind(created.status.challenge_id).execute(&pool).await?;
    s.post("/api/v1/auth/tv/review")
        .add_header("authorization", &full)
        .json(&json!({"code":created.code}))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let replay = s
        .post("/api/v1/auth/tv/requests")
        .add_header("user-agent", "TV-Fixture")
        .json(&r)
        .await;
    replay.assert_status_ok();
    let replay: Value = replay.json();
    assert_eq!(replay["data"]["status"]["state"], "expired");
    assert!(replay["data"]["code"].is_null());
    r.device.device_name = "Changed".into();
    r.signature =
        STANDARD.encode(key.sign(&tv_create_proof(&r).unwrap()).to_bytes());
    s.post("/api/v1/auth/tv/requests")
        .add_header("user-agent", "TV-Fixture")
        .json(&r)
        .await
        .assert_status(StatusCode::CONFLICT);
    Ok(())
}
