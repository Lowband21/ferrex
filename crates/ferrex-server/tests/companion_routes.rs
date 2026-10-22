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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn retired_pause_routes_cannot_admit_a_second_control_executor(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp) = server(pool.clone()).await?;
    let account = owner(&pool).await?;
    let (token, _, _) = login(&pool, &state, account).await?;
    let response = server
        .get("/api/v1/companion/operations/capabilities")
        .add_header("authorization", &token)
        .await;
    response.assert_status_ok();
    assert_eq!(response.json::<Value>()["data"]["pause_lifecycle"], false);
    for path in [
        "/api/v1/companion/operations".to_string(),
        "/api/v1/companion/grants/pause".into(),
        format!("/api/v1/companion/receivers/{}/protocol", Uuid::new_v4()),
        format!("/api/v1/companion/operations/{}/authorize", Uuid::new_v4()),
    ] {
        server
            .post(&path)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
        let response = server
            .post(&path)
            .add_header("authorization", &token)
            .json(&json!({}))
            .await;
        response.assert_status(StatusCode::CONFLICT);
        assert!(response.text().contains("live_control_required"));
    }
    let operations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_operations WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(operations, 0);
    Ok(())
}

// These use the protected production router and real WebSockets. No player,
// journal, content-cache lease or queue document is needed to join the directory.
type LiveSocket = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;
async fn live_connect(
    s: &TestServer,
    token: &str,
    run: Uuid,
) -> Result<(LiveSocket, live::Target)> {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let mut url = s.server_address().unwrap().join(live::PATH)?;
    url.set_scheme("ws").unwrap();
    let mut request = url.as_str().into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", token.parse()?);
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await?;
    socket
        .send(Message::Text(
            serde_json::to_string(&live::ClientMessage::Hello {
                version: live::VERSION,
                platform: ReceiverPlatform::Iced,
                run_id: run,
            })?
            .into(),
        ))
        .await?;
    let live::ServerMessage::Welcome { target, .. } =
        live_next(&mut socket).await?
    else {
        anyhow::bail!("missing welcome")
    };
    Ok((socket, target))
}
async fn live_next(socket: &mut LiveSocket) -> Result<live::ServerMessage> {
    use futures_util::StreamExt;
    loop {
        let message = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            socket.next(),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("socket closed"))??;
        if let tokio_tungstenite::tungstenite::Message::Text(text) = message {
            return Ok(serde_json::from_str(&text)?);
        }
    }
}
async fn live_send(
    socket: &mut LiveSocket,
    value: live::ClientMessage,
) -> Result<()> {
    use futures_util::SinkExt;
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::to_string(&value)?.into(),
        ))
        .await?;
    Ok(())
}
async fn live_until(
    socket: &mut LiveSocket,
    predicate: impl Fn(&live::ServerMessage) -> bool,
) -> Result<live::ServerMessage> {
    for _ in 0..20 {
        let message = live_next(socket).await?;
        if predicate(&message) {
            return Ok(message);
        }
    }
    anyhow::bail!("expected live message absent")
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_route_presence_control_recovery_and_account_isolation(
    pool: PgPool,
) -> Result<()> {
    use connected::{PlayerVolume, RuntimeState};
    use live::{
        ClientMessage as C, Control, ControlOutcome, ServerMessage as S,
    };
    let (server, state, _temp) = server(pool.clone()).await?;
    let account = owner(&pool).await?;
    let foreign = owner(&pool).await?;
    let (receiver_token, _, receiver_device) =
        login(&pool, &state, account).await?;
    let (controller_token, controller_auth, controller_device) =
        login(&pool, &state, account).await?;
    // Real Android password logins leave these devices pending when the user
    // does not remember them. Exercise the entire live path in that state.
    sqlx::query("UPDATE auth_device_sessions SET status='pending',trusted_until=NULL,metadata=metadata || '{\"remember_device\":false}'::jsonb WHERE id=ANY($1)")
        .bind(vec![receiver_device, controller_device]).execute(&pool).await?;
    let (foreign_token, _, _) = login(&pool, &state, foreign).await?;
    server
        .get(live::PATH)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let run = Uuid::new_v4();
    let (mut receiver, target) =
        live_connect(&server, &receiver_token, run).await?;
    let (mut controller, _) =
        live_connect(&server, &controller_token, Uuid::new_v4()).await?;
    let (mut stranger, _) =
        live_connect(&server, &foreign_token, Uuid::new_v4()).await?;
    let S::Directory { targets } =
        live_until(&mut stranger, |m| matches!(m, S::Directory { .. })).await?
    else {
        unreachable!()
    };
    assert!(targets.iter().all(|t| t.key.account_id == foreign));
    let queues: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_queues WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(queues, 0, "idle presence must not open durable queues");
    live_send(
        &mut controller,
        C::Subscribe {
            target: Some(target.key.clone()),
        },
    )
    .await?;
    let mut playback = live::PlaybackState::idle(1, 1);
    playback.state = RuntimeState::Playing;
    playback.volume = Some(PlayerVolume {
        level: 700,
        muted: false,
    });
    live_send(
        &mut receiver,
        C::Publish {
            state: playback.clone(),
        },
    )
    .await?;
    let S::State {
        state: observed, ..
    } = live_until(&mut controller, |m| matches!(m, S::State { .. })).await?
    else {
        unreachable!()
    };
    assert_eq!(observed, playback);
    let command = Uuid::new_v4();
    let request = C::Control {
        id: command,
        sequence: 1,
        target: target.key.clone(),
        incarnation: target.receiver.incarnation,
        session: None,
        control_epoch: 0,
        action: Control::Pause,
    };
    live_send(&mut controller, request.clone()).await?;
    let S::Execute {
        id,
        controller_id,
        action,
        ..
    } = live_until(&mut receiver, |m| matches!(m, S::Execute { .. })).await?
    else {
        unreachable!()
    };
    assert_eq!(id, command);
    assert!(!controller_id.is_nil());
    assert_eq!(action, Control::Pause);
    playback.sequence += 1;
    playback.state = RuntimeState::Paused;
    live_send(
        &mut receiver,
        C::Publish {
            state: playback.clone(),
        },
    )
    .await?;
    live_send(
        &mut receiver,
        C::Result {
            id,
            outcome: ControlOutcome::Observed,
            state_sequence: Some(playback.sequence),
        },
    )
    .await?;
    let S::Result {
        outcome,
        state_sequence,
        ..
    } = live_until(&mut controller, |m| matches!(m, S::Result { .. })).await?
    else {
        unreachable!()
    };
    assert_eq!(outcome, ControlOutcome::Observed);
    assert_eq!(state_sequence, Some(2));
    let operations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(operations, 0, "ordinary control has no durable transaction");
    // Same request cannot execute again after its result was consumed.
    live_send(&mut controller, request).await?;
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            live_until(&mut receiver, |m| matches!(m, S::Execute { .. }))
        )
        .await
        .is_err()
    );
    receiver.close(None).await?;
    live_until(&mut controller, |m| matches!(m, S::Directory { targets } if targets.iter().all(|t| t.key != target.key))).await?;
    let (mut receiver, mut resumed) =
        live_connect(&server, &receiver_token, run).await?;
    assert_eq!(resumed.key, target.key);
    assert_eq!(resumed.receiver.incarnation, target.receiver.incarnation);
    // The existing subscription follows the stable device automatically. A
    // complete snapshot is needed; the relay never rebuilds it from commands.
    playback.sequence += 1;
    playback.generation += 1;
    playback.state = RuntimeState::Playing;
    live_send(
        &mut receiver,
        C::Publish {
            state: playback.clone(),
        },
    )
    .await?;
    let S::State {
        state: followed, ..
    } = live_until(&mut controller, |m| matches!(m, S::State { .. })).await?
    else {
        unreachable!()
    };
    assert_eq!(followed.generation, 2);
    let (replacement, restarted) =
        live_connect(&server, &receiver_token, Uuid::new_v4()).await?;
    assert_eq!(restarted.key, resumed.key);
    assert_ne!(restarted.receiver.incarnation, resumed.receiver.incarnation);
    live_until(&mut receiver, |m| matches!(m, S::Replaced)).await?;
    receiver = replacement;
    resumed = restarted;
    live_send(
        &mut receiver,
        C::Publish {
            state: live::PlaybackState::idle(1, 1),
        },
    )
    .await?;
    let S::State { target: followed_target, state: idle, .. } = live_until(&mut controller, |m| matches!(m, S::State { target, .. } if target.receiver.incarnation == resumed.receiver.incarnation)).await? else { unreachable!() };
    assert_eq!(followed_target.key, target.key);
    assert_eq!(idle.state, RuntimeState::Idle);
    // A controller disconnect/revocation withdraws admitted inputs still waiting
    // at the target. The target must discard them before any delayed dispatch.
    let abandoned = Uuid::new_v4();
    live_send(
        &mut controller,
        C::Control {
            id: abandoned,
            sequence: 2,
            target: target.key.clone(),
            incarnation: resumed.receiver.incarnation,
            session: None,
            control_epoch: 0,
            action: Control::Play,
        },
    )
    .await?;
    live_until(
        &mut receiver,
        |m| matches!(m, S::Execute { id, .. } if *id == abandoned),
    )
    .await?;
    // A revoked session loses both input and observation authority on the live socket.
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(controller_auth)
        .execute(&pool)
        .await?;
    live_send(&mut controller, C::Ping).await?;
    assert!(
        live_until(&mut controller, |m| matches!(m, S::Pong { .. }))
            .await
            .is_err()
    );
    live_until(
        &mut receiver,
        |m| matches!(m, S::Cancel { id } if *id == abandoned),
    )
    .await?;
    live_send(
        &mut stranger,
        C::Subscribe {
            target: Some(target.key.clone()),
        },
    )
    .await?;
    assert!(
        live_until(&mut stranger, |m| matches!(m, S::State { .. }))
            .await
            .is_err()
    );
    receiver.close(None).await?;
    let application_pool = state.postgres().pool().clone();
    drop(receiver);
    drop(controller);
    drop(stranger);
    drop(server);
    drop(state);
    application_pool.close().await;
    pool.close().await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn controller_only_http_negotiates_busy_recovery_without_native_executor(
    pool: PgPool,
) -> Result<()> {
    use connected::*;
    use ferrex_model::{MediaID, MovieID};
    let (s, state, _temp) = server(pool.clone()).await?;
    let account = owner(&pool).await?;
    let (tv, _, _) = login(&pool, &state, account).await?;
    let (phone, phone_session, _) = login(&pool, &state, account).await?;
    let other_account = owner(&pool).await?;
    let (other, _, _) = login(&pool, &state, other_account).await?;
    let library = Uuid::now_v7();
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Controller recovery fixture','movies',ARRAY['/fixture/recovery'],false,false)")
        .bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'recovery.mkv',100)")
        .bind(file).bind(library).bind(media).bind(format!("/fixture/recovery/{media}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,550,'Controller recovery fixture',1)")
        .bind(media).bind(library).bind(file).execute(&pool).await?;
    let registered = s
        .post("/api/v1/companion/receivers")
        .add_header("authorization", &tv)
        .json(&register())
        .await;
    registered.assert_status_ok();
    let target: ReceiverPresence =
        serde_json::from_value(registered.json::<Value>()["data"].clone())?;
    let snapshot = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: target.incarnation,
            control_epoch: 0,
            local_generation: 1,
        },
        sequence: 1,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![ActionKind::PlaySelected],
        },
    };
    s.put(&format!(
        "/api/v1/companion/connected/receivers/{}/state",
        target.incarnation
    ))
    .add_header("authorization", &tv)
    .json(&snapshot)
    .await
    .assert_status_ok();
    let selection = s
        .post("/api/v1/companion/grants")
        .add_header("authorization", &phone)
        .json(&SelectTarget {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            target_device_session_id: target.device_session_id,
            expected_incarnation: target.incarnation,
        })
        .await;
    selection.assert_status_ok();
    let selection: SelectionGrant =
        serde_json::from_value(selection.json::<Value>()["data"].clone())?;
    let connected = s
        .post("/api/v1/companion/connected/grants")
        .add_header("authorization", &phone)
        .json(&ConnectSelection {
            request_id: Uuid::now_v7(),
            issued_at: Utc::now(),
            selection_grant_id: selection.grant_id,
            expected_revision: selection.revision as u64,
        })
        .await;
    connected.assert_status_ok();
    let grant: ConnectedGrant =
        serde_json::from_value(connected.json::<Value>()["data"].clone())?;
    let old_caps = s
        .get("/api/v1/companion/connected/capabilities")
        .add_header("authorization", &phone)
        .await;
    old_caps.assert_status_ok();
    assert!(
        old_caps.json::<Value>()["data"]
            .get("playback_session_version")
            .is_none()
    );
    let modern_caps = s.get("/api/v1/companion/connected/capabilities?playback_session_version=1").add_header("authorization", &phone).await;
    modern_caps.assert_status_ok();
    assert_eq!(
        modern_caps.json::<Value>()["data"]["playback_session_version"],
        1
    );
    let projection_path = format!(
        "/api/v1/companion/connected/grants/{}/playback?playback_session_version=1",
        grant.grant_id
    );
    s.get(&projection_path)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    s.get(&projection_path)
        .add_header("authorization", &other)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let projection = s
        .get(&projection_path)
        .add_header("authorization", &phone)
        .await;
    projection.assert_status_ok();
    let projection: SessionPlaybackProjection =
        serde_json::from_value(projection.json::<Value>()["data"].clone())?;
    assert_eq!(projection.observation, snapshot);
    assert_eq!(projection.output.client_device_id, target.client_device_id);
    assert!(
        projection.session.is_none()
            && projection.timeline.is_none()
            && projection.blocker.is_none()
    );
    s.get(&format!("/api/v1/companion/connected/receivers/{}/playback?playback_session_version=1", target.incarnation))
        .add_header("authorization", &phone).await.assert_status(StatusCode::NOT_FOUND);
    let issued_at = Utc::now();
    let mut command = SubmitCommand {
        version: 1, operation_id: Uuid::now_v7(), issued_at, expires_at: issued_at+Duration::seconds(30),
        grant_id: grant.grant_id, grant_revision: grant.revision, expected: snapshot.expected(),
        action: Action::PlaySelected { target: StartTarget::OrdinaryMedia { media_id: MediaID::Movie(MovieID(media)), intent: ferrex_core::domain::watch::OrdinaryViewingStartIntent::Resume }, placement: Placement::Now },
    };
    let path = "/api/v1/companion/connected/commands";
    let accepted = s
        .post(path)
        .add_header("authorization", &phone)
        .json(&command)
        .await;
    accepted.assert_status_ok();
    let accepted: CommandReceipt =
        serde_json::from_value(accepted.json::<Value>()["data"].clone())?;
    // Shared negotiation is consumed before strict endpoint Query DTOs. Polling
    // still delivers the original command and respects its cursor.
    let events_path = format!(
        "/api/v1/companion/connected/receivers/{}/commands",
        target.incarnation
    );
    let events = s
        .get(&format!(
            "{events_path}?after=0&native_observation_version=1"
        ))
        .add_header("authorization", &tv)
        .await;
    events.assert_status_ok();
    let events: CommandEventPage =
        serde_json::from_value(events.json::<Value>()["data"].clone())?;
    assert_eq!(events.events.len(), 1);
    assert_eq!(events.events[0].receipt.operation_id, accepted.operation_id);
    let next = s
        .get(&format!(
            "{events_path}?native_observation_version=1&after={}",
            events.next_sequence
        ))
        .add_header("authorization", &tv)
        .await;
    next.assert_status_ok();
    assert!(
        next.json::<Value>()["data"]["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for query in [
        "after=bad&native_observation_version=1",
        "after=0&after=1&native_observation_version=1",
        "after=0&unexpected=1&native_observation_version=1",
    ] {
        s.get(&format!("{events_path}?{query}"))
            .add_header("authorization", &tv)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    let unsupported = s
        .get(&format!(
            "{events_path}?after=0&native_observation_version=999"
        ))
        .add_header("authorization", &tv)
        .await;
    unsupported.assert_status(StatusCode::CONFLICT);
    assert_eq!(
        unsupported.json::<Value>()["error"]["code"],
        "unsupported_protocol"
    );
    for query in [
        "after=0&native_observation_version=bad",
        "after=0&native_observation_version=1&native_observation_version=1",
    ] {
        s.get(&format!("{events_path}?{query}"))
            .add_header("authorization", &tv)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    // Other strict shared recovery/return-target DTOs receive only their own
    // fields. Missing disposable locators reach domain 404, not query rejection.
    let missing = Uuid::now_v7();
    for path in [
        format!(
            "/api/v1/companion/connected/commands/{missing}/recovery?original_auth_session_id={phone_session}&channel_start_outcome_version=1"
        ),
        format!(
            "/api/v1/companion/connected/queue-boundaries/{missing}/retired?original_auth_session_id={phone_session}"
        ),
        format!(
            "/api/v1/companion/connected/transfers/{missing}/recovery?original_auth_session_id={phone_session}"
        ),
    ] {
        s.get(&format!("{path}&native_observation_version=1"))
            .add_header("authorization", &phone)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    let return_path = format!(
        "/api/v1/companion/connected/grants/{}/queue/return-target?origin_operation_id={missing}",
        grant.grant_id
    );
    let legacy_return = s
        .get(&return_path)
        .add_header("authorization", &phone)
        .await;
    let modern_return = s
        .get(&format!("{return_path}&native_observation_version=1"))
        .add_header("authorization", &phone)
        .await;
    assert_ne!(legacy_return.status_code(), StatusCode::BAD_REQUEST);
    assert_eq!(modern_return.status_code(), legacy_return.status_code());
    assert_eq!(modern_return.json::<Value>(), legacy_return.json::<Value>());
    s.get(&format!("/api/v1/companion/connected/receivers/{}/transfers?after=0&native_observation_version=1", target.incarnation))
        .add_header("authorization", &tv).await.assert_status_ok();
    command.operation_id = Uuid::now_v7();
    let native: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_receivers WHERE owner_id=$1 AND auth_session_id=$2)")
        .bind(account).bind(phone_session).fetch_one(&pool).await?;
    assert!(
        !native,
        "controller has neither receiver enrollment nor executor"
    );
    let negotiated = format!("{path}?reliable_transfer_version=2");
    s.post(&negotiated)
        .json(&command)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let foreign = s
        .post(&negotiated)
        .add_header("authorization", &other)
        .json(&command)
        .await;
    foreign.assert_status(StatusCode::NOT_FOUND);
    assert!(foreign.json::<Value>()["error"].get("blocker").is_none());
    let legacy = s
        .post(path)
        .add_header("authorization", &phone)
        .json(&command)
        .await;
    legacy.assert_status(StatusCode::CONFLICT);
    assert_eq!(
        legacy.json::<Value>()["error"],
        json!({"code":"receiver_busy","delivery":"rejected"})
    );
    for version in [1, 999] {
        let unsupported = s
            .post(&format!("{path}?reliable_transfer_version={version}"))
            .add_header("authorization", &phone)
            .json(&command)
            .await;
        unsupported.assert_status(StatusCode::CONFLICT);
        assert_eq!(
            unsupported.json::<Value>()["error"],
            json!({"code":"unsupported_protocol","delivery":"rejected"})
        );
    }
    let rejected = s
        .post(&negotiated)
        .add_header("authorization", &phone)
        .json(&command)
        .await;
    rejected.assert_status(StatusCode::CONFLICT);
    let error = rejected.json::<Value>()["error"].clone();
    assert_eq!(error["code"], "receiver_busy");
    assert_eq!(error["delivery"], "rejected");
    let blocker: PlaybackBlocker =
        serde_json::from_value(error["blocker"].clone())?;
    assert_eq!(blocker.operation_id, Some(accepted.operation_id));
    assert_eq!(blocker.expected_sequence, Some(accepted.sequence));
    assert_eq!(blocker.incarnation, Some(target.incarnation));
    assert_eq!(blocker.client_device_id, Some(target.client_device_id));
    let projection = s
        .get(&projection_path)
        .add_header("authorization", &phone)
        .await;
    projection.assert_status_ok();
    let projection: SessionPlaybackProjection =
        serde_json::from_value(projection.json::<Value>()["data"].clone())?;
    assert_eq!(
        projection.blocker,
        Some(blocker),
        "readback and admission share one claim projection"
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 1, "rejections must not create another command");
    let mut stamped = snapshot.clone();
    stamped.sequence += 1;
    stamped.native_observation_revision = Some(5);
    let published = s.put(&format!("/api/v1/companion/connected/receivers/{}/state?native_observation_version=1", target.incarnation))
        .add_header("authorization", &tv).json(&stamped).await;
    published.assert_status_ok();
    assert_eq!(
        published.json::<Value>()["data"]["native_observation_revision"],
        5
    );
    let legacy_projection = s
        .get(&projection_path)
        .add_header("authorization", &phone)
        .await;
    legacy_projection.assert_status_ok();
    assert!(
        legacy_projection.json::<Value>()["data"]["observation"]
            .get("native_observation_revision")
            .is_none()
    );
    let modern_projection = s
        .get(&format!("{projection_path}&native_observation_version=1"))
        .add_header("authorization", &phone)
        .await;
    modern_projection.assert_status_ok();
    assert_eq!(
        modern_projection.json::<Value>()["data"]["observation"]["native_observation_revision"],
        5
    );
    let modern_caps = s.get("/api/v1/companion/connected/capabilities?native_observation_version=1").add_header("authorization", &phone).await;
    modern_caps.assert_status_ok();
    assert_eq!(
        modern_caps.json::<Value>()["data"]["native_observation_version"],
        1
    );
    let passive = s.get("/api/v1/companion/connected/capabilities?passive_quiescence_version=1").add_header("authorization", &phone).await;
    passive.assert_status_ok();
    assert_eq!(
        passive.json::<Value>()["data"]["passive_quiescence_version"],
        1
    );
    assert!(
        old_caps.json::<Value>()["data"]
            .get("passive_quiescence_version")
            .is_none()
    );
    s.get("/api/v1/companion/connected/capabilities?passive_quiescence_version=999").add_header("authorization", &phone).await.assert_status(StatusCode::CONFLICT);

    assert!(
        old_caps.json::<Value>()["data"]
            .get("native_observation_version")
            .is_none()
    );
    Ok(())
}
