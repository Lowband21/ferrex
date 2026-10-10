//! Exercise actual protected routing and middleware, without real accounts/devices.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use chrono::{Duration, Utc};
use ferrex_core::api::types::companion::*;
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;
mod common;

async fn server(pool: PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app =
        common::build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok((server, state, temp))
}
async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'C1 route fixture')").bind(id).bind(format!("c1-{id}")).execute(pool).await?;
    Ok(id)
}
async fn login(
    pool: &PgPool,
    state: &AppState,
    owner: Uuid,
) -> Result<(String, Uuid, Uuid)> {
    let session = Uuid::now_v7();
    let device = Uuid::now_v7();
    let token = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Route TV','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(owner).bind(device.simple().to_string().repeat(2)).bind(json!({"device_id":Uuid::now_v7()})).execute(pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(session).bind(owner).bind(device).bind(state.auth_crypto().hash_token(&token)).execute(pool).await?;
    Ok((format!("Bearer {token}"), session, device))
}
fn register() -> Value {
    json!({"request_id":Uuid::now_v7(),"issued_at":Utc::now()-Duration::seconds(1),"expected_incarnation":null,"platform":"android_tv","protocol_version":1,"supported_actions":[]})
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn real_routes_bind_login_and_hide_foreign_targets(
    pool: PgPool,
) -> Result<()> {
    let (s, state, _temp) = server(pool.clone()).await?;
    let own = owner(&pool).await?;
    let foreign = owner(&pool).await?;
    let (tv, tv_session, _) = login(&pool, &state, own).await?;
    let (phone, _, _) = login(&pool, &state, own).await?;
    let (other, _, _) = login(&pool, &state, foreign).await?;
    s.get("/api/v1/companion/targets")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let caps = s
        .get("/api/v1/companion/capabilities")
        .add_header("authorization", &phone)
        .await;
    caps.assert_status_ok();
    let body: Value = caps.json();
    assert_eq!(body["data"]["command_actions"], json!([]));
    assert_eq!(body["data"]["transfer"], false);
    assert_eq!(body["data"]["tv_code_login"], false);
    let reg = register();
    let r = s
        .post("/api/v1/companion/receivers")
        .add_header("authorization", &tv)
        .json(&reg)
        .await;
    r.assert_status_ok();
    let body: Value = r.json();
    let target: ReceiverPresence =
        serde_json::from_value(body["data"].clone())?;
    let reg_path = format!(
        "/api/v1/companion/registrations/{}",
        reg["request_id"].as_str().unwrap()
    );
    s.get(&reg_path)
        .add_header("authorization", &tv)
        .await
        .assert_status_ok();
    s.get(&reg_path)
        .add_header("authorization", &phone)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let listed: Value = s
        .get("/api/v1/companion/targets")
        .add_header("authorization", &other)
        .await
        .json();
    assert_eq!(listed["data"], json!([]));
    let selection = json!({"request_id":Uuid::now_v7(),"issued_at":Utc::now()-Duration::seconds(1),"target_device_session_id":target.device_session_id,"expected_incarnation":target.incarnation});
    s.post("/api/v1/companion/grants")
        .add_header("authorization", &other)
        .json(&selection)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let selected = s
        .post("/api/v1/companion/grants")
        .add_header("authorization", &phone)
        .json(&selection)
        .await;
    selected.assert_status_ok();
    let body: Value = selected.json();
    let grant: SelectionGrant = serde_json::from_value(body["data"].clone())?;
    let grant_path = format!("/api/v1/companion/grants/{}", grant.grant_id);
    s.get(&grant_path)
        .add_header("authorization", &other)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    s.post(&format!(
        "/api/v1/companion/receivers/{}/heartbeat",
        target.incarnation
    ))
    .add_header("authorization", &phone)
    .json(&json!({"sequence":1}))
    .await
    .assert_status(StatusCode::NOT_FOUND);
    let renewal = json!({"request_id":Uuid::now_v7(),"issued_at":Utc::now()-Duration::seconds(1),"expected_revision":1});
    s.put(&grant_path)
        .add_header("authorization", &phone)
        .json(&renewal)
        .await
        .assert_status_ok();
    // Same endpoint after a new app/router instance recovers DB authority.
    drop(s);
    let (s, _, _temp2) = server(pool.clone()).await?;
    let recovered: Value = s
        .get(&grant_path)
        .add_header("authorization", &phone)
        .await
        .json();
    assert_eq!(recovered["data"]["revision"], 2);
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(tv_session)
        .execute(&pool)
        .await?;
    s.get("/api/v1/companion/targets")
        .add_header("authorization", &tv)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let unavailable: Value = s
        .get(&grant_path)
        .add_header("authorization", &phone)
        .await
        .json();
    assert_eq!(unavailable["data"]["state"], "target_unavailable");
    assert_eq!(unavailable["data"]["allowed_actions"], json!([]));
    // Replay does not return the historical Active state or renew authority.
    let replay: Value = s
        .post("/api/v1/companion/grants")
        .add_header("authorization", &phone)
        .json(&selection)
        .await
        .json();
    assert_eq!(replay["data"]["state"], "target_unavailable");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn scopes_legacy_sessions_payload_forgery_and_body_bounds(
    pool: PgPool,
) -> Result<()> {
    let (s, state, _temp) = server(pool.clone()).await?;
    let own = owner(&pool).await?;
    let (token, session, device) = login(&pool, &state, own).await?;
    let mut forged = register();
    forged["owner_id"] = json!(Uuid::now_v7());
    s.post("/api/v1/companion/receivers")
        .add_header("authorization", &token)
        .json(&forged)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let mut oversized = register();
    oversized["supported_actions"] = json!(["x".repeat(17000)]);
    s.post("/api/v1/companion/receivers")
        .add_header("authorization", &token)
        .json(&oversized)
        .await
        .assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    sqlx::query("UPDATE auth_sessions SET scope='playback' WHERE id=$1")
        .bind(session)
        .execute(&pool)
        .await?;
    s.get("/api/v1/companion/targets")
        .add_header("authorization", &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    sqlx::query("UPDATE auth_sessions SET scope='full',device_session_id=NULL WHERE id=$1").bind(session).execute(&pool).await?;
    s.get("/api/v1/companion/targets")
        .add_header("authorization", &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    sqlx::query("UPDATE auth_sessions SET device_session_id=$2 WHERE id=$1")
        .bind(session)
        .bind(device)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE auth_device_sessions SET status='revoked',revoked_at=now() WHERE id=$1").bind(device).execute(&pool).await?;
    s.get("/api/v1/companion/targets")
        .add_header("authorization", &token)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    s.post("/api/v1/companion/commands")
        .add_header("authorization", &token)
        .json(&json!({}))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn fresh_login_recovers_own_prior_incarnation_through_protected_route(
    pool: PgPool,
) -> Result<()> {
    let (s, state, _temp) = server(pool.clone()).await?;
    let own = owner(&pool).await?;
    let (tv, tv_session, device) = login(&pool, &state, own).await?;
    let (phone, _, _) = login(&pool, &state, own).await?;
    let registered = s
        .post("/api/v1/companion/receivers")
        .add_header("authorization", &tv)
        .json(&register())
        .await;
    registered.assert_status_ok();
    let registered: Value = registered.json();
    let selection = json!({"request_id":Uuid::now_v7(),"issued_at":Utc::now()-Duration::seconds(1),"target_device_session_id":registered["data"]["device_session_id"],"expected_incarnation":registered["data"]["incarnation"]});
    let selected = s
        .post("/api/v1/companion/grants")
        .add_header("authorization", &phone)
        .json(&selection)
        .await;
    selected.assert_status_ok();
    let selected: Value = selected.json();
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(tv_session)
        .execute(&pool)
        .await?;
    let session = Uuid::now_v7();
    let token = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(session).bind(own).bind(device).bind(state.auth_crypto().hash_token(&token)).execute(&pool).await?;
    let auth = format!("Bearer {token}");
    // The restarted receiver knows only its new login, not the old request ID
    // or incarnation. Recover it without affecting authority or its deadline.
    let current = s
        .get("/api/v1/companion/receivers/current")
        .add_header("authorization", &auth)
        .await;
    current.assert_status_ok();
    let current: Value = current.json();
    assert_eq!(current["data"]["state"], "revoked");
    let sibling: Value = s
        .get(&format!(
            "/api/v1/companion/receivers/current?device_session_id={device}"
        ))
        .add_header("authorization", &phone)
        .await
        .json();
    assert!(sibling["data"].is_null());
    let foreign_owner = owner(&pool).await?;
    let (foreign, _, _) = login(&pool, &state, foreign_owner).await?;
    let foreign_read: Value = s
        .get("/api/v1/companion/receivers/current")
        .add_header("authorization", &foreign)
        .await
        .json();
    assert!(foreign_read["data"].is_null());
    let mut cas = register();
    cas["expected_incarnation"] = current["data"]["incarnation"].clone();
    let replacement = s
        .post("/api/v1/companion/receivers")
        .add_header("authorization", &auth)
        .json(&cas)
        .await;
    replacement.assert_status_ok();
    let replacement: Value = replacement.json();
    assert_ne!(
        replacement["data"]["incarnation"],
        current["data"]["incarnation"]
    );
    let grant_path = format!(
        "/api/v1/companion/grants/{}",
        selected["data"]["grant_id"].as_str().unwrap()
    );
    let old_grant: Value = s
        .get(&grant_path)
        .add_header("authorization", &phone)
        .await
        .json();
    assert_eq!(old_grant["data"]["state"], "target_unavailable");
    assert_eq!(old_grant["data"]["allowed_actions"], json!([]));
    Ok(())
}
