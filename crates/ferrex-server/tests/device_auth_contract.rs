use anyhow::{Context, Result};
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signer, SigningKey};
use ferrex_core::{
    api::routes::{utils::replace_param, v1},
    domain::users::{auth::device::Platform, user::User},
};
use ferrex_server::{
    infra::app_state::AppState, infra::startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

mod common;
#[path = "device_auth_contract/removal.rs"]
mod removal;
#[path = "device_auth_contract/security.rs"]
mod security;
#[path = "device_auth_contract/story.rs"]
mod story;
use common::build_test_app_with_hooks;

const USER_AGENT: &str = "FerrexAndroid/1.0 (Android TV)";
const PIN_PROOF: &str = "client-derived-pin-proof";

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn spawn(pool: PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    serve(app)
}

fn serve(app: common::TestApp) -> Result<(TestServer, AppState, TempDir)> {
    let (router, state, tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let make_service =
        router.into_make_service_with_connect_info::<SocketAddr>();
    let server = TestServer::builder()
        .http_transport()
        .build(make_service)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    Ok((server, state, tempdir))
}

async fn create_user(
    state: &AppState,
    username: &str,
    password: &str,
) -> Result<Uuid> {
    let user_id = Uuid::now_v7();
    let password_hash = state
        .auth_crypto()
        .hash_password(password)
        .context("password hash")?;
    let user = User {
        id: user_id,
        username: username.to_string(),
        display_name: format!("{username} Display"),
        avatar_url: Some(format!("https://example.invalid/{username}.png")),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        last_login: None,
        is_active: true,
        email: Some(format!("{username}@example.invalid")),
        preferences: Default::default(),
    };

    state
        .unit_of_work()
        .users
        .create_user_with_password(&user, &password_hash)
        .await?;
    common::give_role(state, user_id, "user").await?;

    Ok(user_id)
}

fn test_device_info(device_id: Uuid, hardware_id: &str) -> Value {
    json!({
        "device_id": device_id,
        "device_name": "Living Room TV",
        "platform": Platform::Android,
        "app_version": "2.3.4",
        "hardware_id": hardware_id,
    })
}

fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7_u8; 32])
}

fn public_key_b64(signing_key: &SigningKey) -> String {
    BASE64.encode(signing_key.verifying_key().to_bytes())
}

fn sign_challenge(
    signing_key: &SigningKey,
    challenge_id: Uuid,
    nonce_b64: &str,
    user_id: Uuid,
) -> Result<String> {
    let nonce = BASE64.decode(nonce_b64)?;
    const CTX: &[u8] = b"Ferrex-PIN-v1";
    let mut msg = Vec::with_capacity(CTX.len() + 16 + nonce.len() + 16);
    msg.extend_from_slice(CTX);
    msg.extend_from_slice(challenge_id.as_bytes());
    msg.extend_from_slice(&nonce);
    msg.extend_from_slice(user_id.as_bytes());
    Ok(BASE64.encode(signing_key.sign(&msg).to_bytes()))
}

async fn issue_challenge(
    server: &TestServer,
    device_session_id: Uuid,
) -> Result<Value> {
    let response = server
        .post(v1::auth::device::PIN_CHALLENGE)
        .json(&json!({ "device_id": device_session_id }))
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    Ok(body["data"].clone())
}

async fn set_pin(
    server: &TestServer,
    access_token: &str,
    signing_key: &SigningKey,
    user_id: Uuid,
    device_session_id: Uuid,
) -> Result<()> {
    let challenge = issue_challenge(server, device_session_id).await?;
    let challenge_id: Uuid =
        serde_json::from_value(challenge["challenge_id"].clone())?;
    let signature = sign_challenge(
        signing_key,
        challenge_id,
        challenge["nonce"].as_str().context("nonce")?,
        user_id,
    )?;

    let response = server
        .post(v1::auth::device::SET_PIN)
        .add_header("Authorization", bearer(access_token))
        .json(&json!({
            "device_id": device_session_id,
            "client_proof": PIN_PROOF,
            "challenge_id": challenge_id,
            "device_signature": signature,
        }))
        .await;
    response.assert_status_ok();
    Ok(())
}

async fn assert_pin_viewer_bootstrap(
    server: &TestServer,
    token: &str,
    user_id: Uuid,
) -> Result<()> {
    let profile = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(token))
        .await;
    profile.assert_status_ok();
    assert_eq!(profile.json::<Value>()["data"]["id"], json!(user_id));

    // Playback sessions can read the guide and see a viewing-only surface.
    let guide = server
        .get("/api/v1/live/guide")
        .add_header("Authorization", bearer(token))
        .await;
    guide.assert_status_ok();
    assert_eq!(guide.json::<Value>()["data"]["read_only"], true);
    server
        .post("/api/v1/live/recordings")
        .add_header("Authorization", bearer(token))
        .json(&json!({"op":"restore","recording":Uuid::nil()}))
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let initial: Value = server
        .get(v1::users::CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(token))
        .await
        .json();
    for mode in ["on", "off", "auto"] {
        let saved = server
            .put(v1::users::CURRENT_PREFERENCES)
            .add_header("Authorization", bearer(token))
            .json(&json!({"subtitle_mode": mode}))
            .await;
        saved.assert_status_ok();
        assert_eq!(saved.json::<Value>()["data"]["subtitle_mode"], mode);
    }
    for body in [
        json!({"auto_login_enabled": true}),
        json!({"subtitle_mode": "off", "auto_login_enabled": false}),
    ] {
        server
            .put(v1::users::CURRENT_PREFERENCES)
            .add_header("Authorization", bearer(token))
            .json(&body)
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    // The colors that somebody chose are there, and can be chosen.
    for request in [
        server.get(v1::users::LOOK),
        server
            .put(v1::users::LOOK)
            .json(&json!({"chosen": {"wallpaper": 3}})),
    ] {
        request
            .add_header("Authorization", bearer(token))
            .await
            .assert_status_ok();
    }
    let unchanged: Value = server
        .get(v1::users::CURRENT_PREFERENCES)
        .add_header("Authorization", bearer(token))
        .await
        .json();
    assert_eq!(unchanged["data"]["subtitle_mode"], "auto");
    assert_eq!(
        unchanged["data"]["auto_login_enabled"],
        initial["data"]["auto_login_enabled"]
    );

    for route in [
        v1::roles::MY_PERMISSIONS,
        v1::libraries::INDEX_CAPABILITIES,
        v1::libraries::COLLECTION,
        v1::watch::CONTINUE,
        v1::collections::COLLECTION,
    ] {
        server
            .get(route)
            .add_header("Authorization", bearer(token))
            .await
            .assert_status_ok();
    }

    let snapshot = server
        .get("/api/v1/users/me/content-access")
        .add_header("Authorization", bearer(token))
        .await;
    snapshot.assert_status_ok();
    let verified = server
        .post("/api/v1/users/me/content-access/verify")
        .add_header("Authorization", bearer(token))
        .json(&snapshot.json::<Value>()["data"])
        .await;
    verified.assert_status_ok();
    assert_eq!(verified.json::<Value>()["data"], json!(true));

    let home = server
        .post(v1::home::READ_ROWS)
        .add_header("Authorization", bearer(token))
        .json(&json!({
            "schema_version": 1,
            "request_id": Uuid::now_v7(),
            "expected": null,
            "windows": [{"row_key": {"kind": "continue_watching"}, "query": null, "start": 0, "limit": 1}],
        }))
        .await;
    home.assert_status_ok();
    assert_eq!(
        home.json::<Value>()["data"]["windows"][0]["state"],
        json!("empty")
    );

    for route in [v1::media::RESOLVE_CARDS, v1::media::RESOLVE_REFERENCES] {
        server
            .post(route)
            .add_header("Authorization", bearer(token))
            .json(&json!({
                "schema_version": 1,
                "request_id": Uuid::now_v7(),
                "media_ids": [{"Movie": Uuid::now_v7()}],
                "expected": null,
            }))
            .await
            .assert_status_ok();
    }

    // The film does not exist, but the viewer may ask how to play it.
    let film = Uuid::now_v7().to_string();
    let open = replace_param(v1::stream::PLAYBACK, "{id}", &film);
    server
        .post(&open)
        .add_header("Authorization", bearer(token))
        .json(&json!({"device": {
            "players": [{"name": "player"}],
            "screen": {"width": 1920, "height": 1080},
            "audio_channels": 2,
        }}))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let close = replace_param(v1::stream::PLAYBACK_ITEM, "{id}", &film);
    server
        .delete(&replace_param(&close, "{playback}", &film))
        .add_header("Authorization", bearer(token))
        .await
        .assert_status(StatusCode::NO_CONTENT);

    // These include privileged routes outside the /admin router, and mutation
    // methods on the same library path that the viewer is allowed to GET.
    for route in [v1::admin::USERS, v1::auth::device::LIST] {
        server
            .get(route)
            .add_header("Authorization", bearer(token))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    for route in [
        v1::users::COLLECTION,
        v1::auth::device::SET_PIN,
        v1::auth::device::REVOKE,
        v1::auth::device::REMOVE,
        v1::libraries::COLLECTION,
        v1::admin::dev::RESET_DATABASE,
        &replace_param(
            ferrex_core::api::types::collections::LISTENING_PATH,
            "{collection_id}",
            &film,
        ),
        v1::home::ALBUM_COLLECTION,
        ferrex_core::api::types::channels::programme::PROGRAMME_PATH,
        v1::home::ATTACH,
        v1::home::DETACH,
    ] {
        server
            .post(route)
            .add_header("Authorization", bearer(token))
            .json(&json!({}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    server
        .put(v1::users::CHANGE_PASSWORD)
        .add_header("Authorization", bearer(token))
        .json(&json!({}))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .put(v1::home::LAYOUT)
        .add_header("Authorization", bearer(token))
        .json(&json!({}))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    Ok(())
}

async fn login_with_pin(
    server: &TestServer,
    signing_key: &SigningKey,
    user_id: Uuid,
    device_session_id: Uuid,
) -> Result<Value> {
    let challenge = issue_challenge(server, device_session_id).await?;
    let challenge_id =
        serde_json::from_value(challenge["challenge_id"].clone())?;
    let signature = sign_challenge(
        signing_key,
        challenge_id,
        challenge["nonce"].as_str().context("nonce")?,
        user_id,
    )?;
    let response = server
        .post(v1::auth::device::PIN_LOGIN)
        .json(&json!({
            "device_id": device_session_id,
            "client_proof": PIN_PROOF,
            "challenge_id": challenge_id,
            "device_signature": signature,
        }))
        .await;
    response.assert_status_ok();
    Ok(response.json::<Value>()["data"].clone())
}

async fn device_login(
    server: &TestServer,
    username: &str,
    password: &str,
    device_info: Value,
    public_key: Option<&str>,
    remember_device: bool,
) -> Value {
    let mut request = json!({
        "username": username,
        "password": password,
        "device_info": device_info,
        "remember_device": remember_device,
    });
    if let Some(public_key) = public_key {
        request["device_public_key"] = json!(public_key);
        request["device_key_alg"] = json!("ed25519");
    }

    let response = server
        .post(v1::auth::device::LOGIN)
        .add_header("user-agent", USER_AGENT)
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    body["data"].clone()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn password_device_login_returns_auth_token_and_persists_metadata(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = spawn(pool.clone()).await?;
    let username = "device_contract_user";
    let password = "DeviceSecret#123";
    let user_id = create_user(&state, username, password).await?;
    let device_id = Uuid::now_v7();
    let device_info = test_device_info(device_id, "living-room-hw");
    let signing_key = signing_key();
    let public_key = public_key_b64(&signing_key);

    let missing_key = server
        .post(v1::auth::device::LOGIN)
        .add_header("user-agent", USER_AGENT)
        .json(&json!({
            "username": username,
            "password": password,
            "device_info": device_info,
            "remember_device": true,
        }))
        .await;
    missing_key.assert_status(StatusCode::BAD_REQUEST);

    let data = device_login(
        &server,
        username,
        password,
        test_device_info(device_id, "living-room-hw"),
        Some(&public_key),
        true,
    )
    .await;

    assert!(data["access_token"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(data["session_token"], data["access_token"]);
    assert!(
        data["refresh_token"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(data["expires_in"].as_u64().is_some_and(|v| v > 0));
    assert_eq!(data["user_id"], json!(user_id));
    assert_eq!(data["scope"], json!("full"));
    assert_eq!(data["requires_pin_setup"], json!(true));

    let session_id: Uuid = serde_json::from_value(data["session_id"].clone())?;
    let device_session_id: Uuid =
        serde_json::from_value(data["device_session_id"].clone())?;
    let registration = &data["device_registration"];
    assert_eq!(registration["id"], json!(device_session_id));
    assert_eq!(registration["device_id"], json!(device_id));
    assert_eq!(registration["platform"], json!("android"));
    assert_eq!(registration["app_version"], json!("2.3.4"));

    let row = sqlx::query!(
        r#"
        SELECT platform,
               app_version,
               hardware_id,
               auto_login_enabled,
               trusted_until,
               device_public_key,
               device_key_alg::text AS "device_key_alg?",
               metadata
        FROM auth_device_sessions
        WHERE id = $1
        "#,
        device_session_id
    )
    .fetch_one(&pool)
    .await?;

    assert_eq!(row.platform.as_deref(), Some("android"));
    assert_eq!(row.app_version.as_deref(), Some("2.3.4"));
    assert_eq!(row.hardware_id.as_deref(), Some("living-room-hw"));
    assert!(
        row.auto_login_enabled,
        "remember_device should be per-device"
    );
    assert!(
        row.trusted_until.is_some(),
        "trusted_until should be persisted"
    );
    assert_eq!(row.device_public_key.as_deref(), Some(public_key.as_str()));
    assert_eq!(row.device_key_alg.as_deref(), Some("ed25519"));
    assert_eq!(row.metadata["device_id"], json!(device_id));

    let refreshed = server
        .post(v1::auth::REFRESH)
        .json(&json!({ "refresh_token": data["refresh_token"] }))
        .await;
    refreshed.assert_status_ok();
    let refreshed_body: Value = refreshed.json();
    assert_eq!(
        refreshed_body["data"]["device_session_id"],
        json!(device_session_id)
    );
    assert_ne!(refreshed_body["data"]["session_id"], json!(session_id));
    assert_eq!(refreshed_body["data"]["scope"], json!("full"));

    let unknown_profiles = server
        .post(v1::auth::device::KNOWN_USERS)
        .add_header("user-agent", USER_AGENT)
        .json(&json!({
            "device_info": test_device_info(Uuid::now_v7(), "unknown-hw")
        }))
        .await;
    unknown_profiles.assert_status_ok();
    let unknown_body: Value = unknown_profiles.json();
    assert_eq!(unknown_body["data"]["known_device"], json!(false));
    assert_eq!(unknown_body["data"]["users"].as_array().unwrap().len(), 0);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pin_login_profiles_lockout_and_revoked_fallback(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::catalog::{VERSION, VERSION_HEADER};
    let media = tempfile::tempdir()?;
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        media.path().to_owned(),
    )
    .await?;
    let (server, state, _tempdir) = serve(app)?;
    let username = "pin_contract_user";
    let password = "PinSecret#123";
    let user_id = create_user(&state, username, password).await?;
    sqlx::query("INSERT INTO user_roles(user_id,role_id) SELECT $1,id FROM roles WHERE name='admin'")
        .bind(user_id)
        .execute(&pool)
        .await?;
    let device_id = Uuid::now_v7();
    let signing_key = signing_key();
    let public_key = public_key_b64(&signing_key);

    let login = device_login(
        &server,
        username,
        password,
        test_device_info(device_id, "pin-hw"),
        Some(&public_key),
        true,
    )
    .await;
    let access_token = login["access_token"].as_str().unwrap().to_string();
    let device_session_id: Uuid =
        serde_json::from_value(login["device_session_id"].clone())?;

    set_pin(
        &server,
        &access_token,
        &signing_key,
        user_id,
        device_session_id,
    )
    .await?;

    server
        .get(v1::admin::USERS)
        .add_header("Authorization", bearer(&access_token))
        .await
        .assert_status_ok();

    let profiles = server
        .post(v1::auth::device::KNOWN_USERS)
        .add_header("user-agent", USER_AGENT)
        .json(&json!({
            "device_info": test_device_info(device_id, "pin-hw")
        }))
        .await;
    profiles.assert_status_ok();
    let profiles_body: Value = profiles.json();
    assert_eq!(profiles_body["data"]["known_device"], json!(true));
    let users = profiles_body["data"]["users"].as_array().unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0]["id"], json!(user_id));
    assert_eq!(users[0]["username"], json!(username));
    assert_eq!(users[0]["has_pin"], json!(true));
    assert!(
        users[0].get("email").is_none(),
        "profile card must be minimal"
    );

    let challenge = issue_challenge(&server, device_session_id).await?;
    let challenge_id: Uuid =
        serde_json::from_value(challenge["challenge_id"].clone())?;
    let signature = sign_challenge(
        &signing_key,
        challenge_id,
        challenge["nonce"].as_str().context("nonce")?,
        user_id,
    )?;
    let pin_login = server
        .post(v1::auth::device::PIN_LOGIN)
        .json(&json!({
            "device_id": device_session_id,
            "client_proof": PIN_PROOF,
            "challenge_id": challenge_id,
            "device_signature": signature,
        }))
        .await;
    pin_login.assert_status_ok();
    let pin_body: Value = pin_login.json();
    assert_eq!(pin_body["data"]["user_id"], json!(user_id));
    assert_eq!(
        pin_body["data"]["device_session_id"],
        json!(device_session_id)
    );
    assert_eq!(pin_body["data"]["scope"], json!("playback"));
    assert!(
        pin_body["data"]["refresh_token"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(pin_body["data"]["session_id"].as_str().is_some());
    assert_eq!(
        pin_body["data"]["device_registration"]["id"],
        json!(device_session_id)
    );

    let pin_access = pin_body["data"]["access_token"].as_str().unwrap();
    assert_pin_viewer_bootstrap(&server, pin_access, user_id).await?;

    // A viewing login may read the user's own catalog. The POST on that
    // same path and all library administration require a full login,
    // even when the account itself is an administrator.
    let catalog = |token: &str| {
        server
            .get(v1::catalog::LIBRARIES)
            .add_header("Authorization", bearer(token))
            .add_header(VERSION_HEADER, VERSION)
    };
    catalog(pin_access).await.assert_status_ok();
    for request in [
        server.post(v1::catalog::LIBRARIES),
        server.put(v1::catalog::MEMBERSHIP),
        server.post(
            &v1::catalog::SCAN
                .replace("{library}", &Uuid::new_v4().to_string()),
        ),
    ] {
        request
            .add_header("Authorization", bearer(pin_access))
            .add_header(VERSION_HEADER, VERSION)
            .json(&json!({}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }

    // Even a URL ticket bound to this trusted device has no PIN provenance.
    for binding in [None, Some(device_session_id)] {
        let ticket = state
            .auth_service()
            .issue_playback_session(
                user_id,
                binding,
                chrono::Duration::hours(1),
            )
            .await?;
        catalog(ticket.as_str())
            .await
            .assert_status(StatusCode::FORBIDDEN);
        server
            .put(v1::users::CURRENT_PREFERENCES)
            .add_header("Authorization", bearer(ticket.as_str()))
            .json(&json!({"subtitle_mode": "on"}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
        for route in [v1::users::CURRENT, v1::libraries::INDEX_CAPABILITIES] {
            server
                .get(route)
                .add_header("Authorization", bearer(ticket.as_str()))
                .await
                .assert_status(StatusCode::FORBIDDEN);
        }
        server
            .post(v1::home::READ_ROWS)
            .add_header("Authorization", bearer(ticket.as_str()))
            .json(&json!({
                "schema_version": 1,
                "request_id": Uuid::now_v7(),
                "expected": null,
                "windows": [{"row_key": {"kind": "continue_watching"}, "query": null, "start": 0, "limit": 1}],
            }))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }

    let consumed_reuse = server
        .post(v1::auth::device::PIN_LOGIN)
        .json(&json!({
            "device_id": device_session_id,
            "client_proof": PIN_PROOF,
            "challenge_id": challenge_id,
            "device_signature": signature,
        }))
        .await;
    consumed_reuse.assert_status(StatusCode::UNAUTHORIZED);

    let renewal = json!({"refresh_token": pin_body["data"]["refresh_token"]});
    let renew = || server.post(v1::auth::REFRESH).json(&renewal);
    // The first answer gets lost on its way.
    renew().await.assert_status_ok();
    let pin_refresh = renew().await;
    pin_refresh.assert_status_ok();
    let pin_refresh_body: Value = pin_refresh.json();
    assert_eq!(
        pin_refresh_body["data"]["device_session_id"],
        json!(device_session_id)
    );
    assert_eq!(pin_refresh_body["data"]["scope"], json!("playback"));
    assert_pin_viewer_bootstrap(
        &server,
        pin_refresh_body["data"]["access_token"].as_str().unwrap(),
        user_id,
    )
    .await?;

    for attempt in 1..=3 {
        let challenge = issue_challenge(&server, device_session_id).await?;
        let challenge_id: Uuid =
            serde_json::from_value(challenge["challenge_id"].clone())?;
        let signature = sign_challenge(
            &signing_key,
            challenge_id,
            challenge["nonce"].as_str().context("nonce")?,
            user_id,
        )?;
        let response = server
            .post(v1::auth::device::PIN_LOGIN)
            .json(&json!({
                "device_id": device_session_id,
                "client_proof": "wrong-proof",
                "challenge_id": challenge_id,
                "device_signature": signature,
            }))
            .await;
        if attempt < 3 {
            response.assert_status(StatusCode::UNAUTHORIZED);
        } else {
            response.assert_status(StatusCode::TOO_MANY_REQUESTS);
        }
    }

    let locked_until: Option<DateTime<Utc>> = sqlx::query_scalar!(
        "SELECT locked_until FROM auth_device_sessions WHERE id = $1",
        device_session_id
    )
    .fetch_one(&pool)
    .await?;
    assert!(locked_until.is_some(), "lockout deadline should persist");

    let refreshed_access = pin_refresh_body["data"]["access_token"]
        .as_str()
        .context("refreshed access token")?;
    let playback_scoped_revoke = server
        .post(v1::auth::device::REVOKE)
        .add_header("Authorization", bearer(refreshed_access))
        .json(&json!({ "device_id": device_session_id }))
        .await;
    playback_scoped_revoke.assert_status(StatusCode::FORBIDDEN);

    let full_login = device_login(
        &server,
        username,
        password,
        test_device_info(device_id, "pin-hw"),
        Some(&public_key),
        true,
    )
    .await;
    assert_eq!(full_login["scope"], json!("full"));
    let full_access_token = full_login["access_token"]
        .as_str()
        .context("full access token")?;
    let revoke = server
        .post(v1::auth::device::REVOKE)
        .add_header("Authorization", bearer(full_access_token))
        .json(&json!({ "device_id": device_session_id }))
        .await;
    revoke.assert_status_ok();

    let profiles_after_revoke = server
        .post(v1::auth::device::KNOWN_USERS)
        .add_header("user-agent", USER_AGENT)
        .json(&json!({
            "device_info": test_device_info(device_id, "pin-hw")
        }))
        .await;
    profiles_after_revoke.assert_status_ok();
    let after_revoke_body: Value = profiles_after_revoke.json();
    assert_eq!(after_revoke_body["data"]["known_device"], json!(false));
    assert_eq!(
        after_revoke_body["data"]["users"].as_array().unwrap().len(),
        0
    );

    let stale_refresh = server
        .post(v1::auth::REFRESH)
        .json(&json!({
            "refresh_token": pin_refresh_body["data"]["refresh_token"],
        }))
        .await;
    stale_refresh.assert_status(StatusCode::UNAUTHORIZED);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn pin_refresh_requires_persisted_matching_provenance(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = spawn(pool.clone()).await?;
    let user_id =
        create_user(&state, "pin_provenance_user", "Secret#123").await?;
    let signing_key = signing_key();
    let public_key = public_key_b64(&signing_key);
    let login = device_login(
        &server,
        "pin_provenance_user",
        "Secret#123",
        test_device_info(Uuid::now_v7(), "provenance-hw"),
        Some(&public_key),
        true,
    )
    .await;
    let device_session_id =
        serde_json::from_value(login["device_session_id"].clone())?;
    set_pin(
        &server,
        login["access_token"].as_str().unwrap(),
        &signing_key,
        user_id,
        device_session_id,
    )
    .await?;
    let pin = login_with_pin(&server, &signing_key, user_id, device_session_id)
        .await?;
    let session_id: Uuid = serde_json::from_value(pin["session_id"].clone())?;

    // A legacy PIN row is indistinguishable from a stream-only row. Neither
    // device binding nor a usable refresh token may silently promote it.
    sqlx::query("UPDATE auth_sessions SET metadata = metadata - 'ferrex_pin_login_v1' WHERE id=$1")
        .bind(session_id)
        .execute(&pool)
        .await?;
    server
        .get(v1::users::CURRENT)
        .add_header(
            "Authorization",
            bearer(pin["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let rotated = server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": pin["refresh_token"]}))
        .await;
    rotated.assert_status_ok();
    let rotated = rotated.json::<Value>();
    assert_eq!(rotated["data"]["scope"], json!("playback"));
    server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header(
            "Authorization",
            bearer(rotated["data"]["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::FORBIDDEN);

    // Fresh PIN + possession proof can establish provenance again. A refresh
    // whose persisted device association differs must fail, not copy the marker.
    let fresh =
        login_with_pin(&server, &signing_key, user_id, device_session_id)
            .await?;
    let session_id: Uuid = serde_json::from_value(fresh["session_id"].clone())?;
    sqlx::query("UPDATE auth_refresh_tokens SET device_session_id=NULL WHERE session_id=$1")
        .bind(session_id)
        .execute(&pool)
        .await?;
    server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": fresh["refresh_token"]}))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

async fn enrollment_challenge(
    server: &TestServer,
    token: &str,
    device: Uuid,
    purpose: &str,
) -> Value {
    let r = server
        .post(v1::auth::device::ENROLLMENT_CHALLENGE)
        .add_header("Authorization", bearer(token))
        .json(&json!({"device_id":device,"purpose":purpose}))
        .await;
    r.assert_status_ok();
    r.json::<Value>()["data"].clone()
}
fn enrollment_body(
    c: &Value,
    key: &SigningKey,
    user: Uuid,
    device: Uuid,
    proof: &str,
) -> Result<Value> {
    let id = serde_json::from_value(c["challenge_id"].clone())?;
    Ok(
        json!({"device_id":device,"challenge_id":id,"client_proof":proof,
        "device_signature":sign_challenge(key,id,c["nonce"].as_str().unwrap(),user)?}),
    )
}
async fn enroll(server: &TestServer, token: &str, body: &Value) -> Value {
    let r = server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(token))
        .json(body)
        .await;
    r.assert_status_ok();
    r.json::<Value>()["data"].clone()
}
async fn enrollment_login(
    server: &TestServer,
    username: &str,
    key: &SigningKey,
    hardware: &str,
) -> Result<(String, Uuid)> {
    let login = device_login(
        server,
        username,
        "Enrollment password!123",
        test_device_info(Uuid::now_v7(), hardware),
        Some(&public_key_b64(key)),
        true,
    )
    .await;
    Ok((
        login["access_token"].as_str().unwrap().into(),
        serde_json::from_value(login["device_session_id"].clone())?,
    ))
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn enrollment_preserves_pin_and_reconciles_completed_attempts(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = spawn(pool.clone()).await?;
    let user =
        create_user(&state, "enroll_existing", "Enrollment password!123")
            .await?;
    let key = signing_key();
    let (first, device1) =
        enrollment_login(&server, "enroll_existing", &key, "first").await?;
    set_pin(&server, &first, &key, user, device1).await?;
    let hash: String = sqlx::query_scalar(
        "SELECT pin_hash FROM user_credentials WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    let (token, device) =
        enrollment_login(&server, "enroll_existing", &key, "second").await?;
    let status = server
        .get(&format!(
            "{}?device_id={device}",
            v1::auth::device::ENROLLMENT
        ))
        .add_header("Authorization", bearer(&token))
        .await;
    status.assert_status_ok();
    assert_eq!(status.json::<Value>()["data"]["account_has_pin"], true);
    assert_eq!(status.json::<Value>()["data"]["trusted"], false);
    let c =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    let body = enrollment_body(&c, &key, user, device, PIN_PROOF)?;
    let result = enroll(&server, &token, &body).await;
    assert_eq!(result["operation"]["state"], "succeeded");
    assert_eq!(result["trusted"], true);
    // Simulate losing the successful HTTP response: authoritative GET retains it
    // even after challenge expiry; replay cannot extend trust again.
    sqlx::query("UPDATE auth_device_enrollments SET expires_at=now()-interval '1 second' WHERE id=$1").bind(Uuid::parse_str(c["challenge_id"].as_str().unwrap())?).execute(&pool).await?;
    let until: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT trusted_until FROM auth_device_sessions WHERE id=$1",
    )
    .bind(device)
    .fetch_one(&pool)
    .await?;
    let get = server
        .get(&format!(
            "{}?device_id={device}&challenge_id={}",
            v1::auth::device::ENROLLMENT,
            c["challenge_id"].as_str().unwrap()
        ))
        .add_header("Authorization", bearer(&token))
        .await;
    get.assert_status_ok();
    assert_eq!(
        get.json::<Value>()["data"]["operation"]["state"],
        "succeeded"
    );
    assert_eq!(
        enroll(&server, &token, &body).await["operation"]["state"],
        "succeeded"
    );
    assert_eq!(
        until,
        sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
            "SELECT trusted_until FROM auth_device_sessions WHERE id=$1"
        )
        .bind(device)
        .fetch_one(&pool)
        .await?
    );
    assert_eq!(
        hash,
        sqlx::query_scalar::<_, String>(
            "SELECT pin_hash FROM user_credentials WHERE user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?
    );
    // Device A's Full bearer cannot act on device B. PIN bearer cannot enroll.
    server
        .get(&format!(
            "{}?device_id={device}",
            v1::auth::device::ENROLLMENT
        ))
        .add_header("Authorization", bearer(&first))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let pin = login_with_pin(&server, &key, user, device).await?;
    server
        .get(&format!(
            "{}?device_id={device}",
            v1::auth::device::ENROLLMENT
        ))
        .add_header(
            "Authorization",
            bearer(pin["access_token"].as_str().unwrap()),
        )
        .await
        .assert_status(StatusCode::FORBIDDEN);
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(Uuid::parse_str(result["session_id"].as_str().unwrap())?)
        .execute(&pool)
        .await?;
    server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(&token))
        .json(&body)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn enrollment_absent_only_concurrency_and_transaction_rollback(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = spawn(pool.clone()).await?;
    let user =
        create_user(&state, "enroll_absent", "Enrollment password!123").await?;
    let key = signing_key();
    let (a, da) =
        enrollment_login(&server, "enroll_absent", &key, "create-a").await?;
    let (b, db) =
        enrollment_login(&server, "enroll_absent", &key, "create-b").await?;
    let ca = enrollment_challenge(&server, &a, da, "create_if_absent").await;
    let cb = enrollment_challenge(&server, &b, db, "create_if_absent").await;
    let ba = enrollment_body(&ca, &key, user, da, "first derived proof")?;
    let bb = enrollment_body(&cb, &key, user, db, "second derived proof")?;
    // A late storage failure must roll back PIN creation, trust and receipt.
    sqlx::raw_sql("CREATE FUNCTION reject_enrollment() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='succeeded' THEN RAISE EXCEPTION 'injected enrollment failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_enrollment BEFORE UPDATE ON auth_device_enrollments FOR EACH ROW EXECUTE FUNCTION reject_enrollment();").execute(&pool).await?;
    server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(&a))
        .json(&ba)
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT pin_hash IS NOT NULL FROM user_credentials WHERE user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM auth_device_enrollments WHERE id=$1"
        )
        .bind(Uuid::parse_str(ca["challenge_id"].as_str().unwrap())?)
        .fetch_one(&pool)
        .await?,
        "pending"
    );
    sqlx::query("DROP TRIGGER reject_enrollment ON auth_device_enrollments")
        .execute(&pool)
        .await?;
    let (ra, rb) =
        tokio::join!(enroll(&server, &a, &ba), enroll(&server, &b, &bb));
    let states = [
        ra["operation"]["state"].as_str().unwrap(),
        rb["operation"]["state"].as_str().unwrap(),
    ];
    assert_eq!(states.iter().filter(|s| **s == "succeeded").count(), 1);
    assert_eq!(
        states.iter().filter(|s| **s == "pin_state_changed").count(),
        1
    );
    let hash: String = sqlx::query_scalar(
        "SELECT pin_hash FROM user_credentials WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    let winning_proof = if states[0] == "succeeded" {
        "first derived proof"
    } else {
        "second derived proof"
    };
    assert!(state.auth_crypto().verify_password(winning_proof, &hash)?);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM auth_device_sessions WHERE user_id=$1 AND status='trusted'").bind(user).fetch_one(&pool).await?,1);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn enrollment_attempt_lockout_and_possession_guards(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = spawn(pool.clone()).await?;
    let user =
        create_user(&state, "enroll_guards", "Enrollment password!123").await?;
    let key = signing_key();
    let (first, da) =
        enrollment_login(&server, "enroll_guards", &key, "guard-a").await?;
    set_pin(&server, &first, &key, user, da).await?;
    let (token, device) =
        enrollment_login(&server, "enroll_guards", &key, "guard-b").await?;
    let stale =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    sqlx::query("UPDATE auth_device_enrollments SET expires_at=now()-interval '1 second' WHERE id=$1").bind(Uuid::parse_str(stale["challenge_id"].as_str().unwrap())?).execute(&pool).await?;
    assert_eq!(
        enroll(
            &server,
            &token,
            &enrollment_body(&stale, &key, user, device, PIN_PROOF)?
        )
        .await["operation"]["state"],
        "expired"
    );
    let wrong =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    let wrong_key = SigningKey::from_bytes(&[9u8; 32]);
    assert_eq!(
        enroll(
            &server,
            &token,
            &enrollment_body(&wrong, &wrong_key, user, device, PIN_PROOF)?
        )
        .await["operation"]["state"],
        "proof_invalid"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i16>(
            "SELECT failed_attempts FROM auth_device_sessions WHERE id=$1"
        )
        .bind(device)
        .fetch_one(&pool)
        .await?,
        0
    );
    let c =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    // Possession challenges from legacy PIN login cannot enroll a device.
    let legacy = issue_challenge(&server, device).await?;
    server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(&token))
        .json(&enrollment_body(&legacy, &key, user, device, PIN_PROOF)?)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    // Another valid Full session for the same account/device still cannot use
    // this operation: its session identity is part of the challenge binding.
    let original_session: Uuid =
        serde_json::from_value(c["status"]["session_id"].clone())?;
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE id=$1")
        .bind(original_session)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE auth_sessions SET device_session_id=$1 WHERE session_token_hash=$2")
        .bind(device).bind(state.auth_crypto().hash_token(&first)).execute(&pool).await?;
    server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(&first))
        .json(&enrollment_body(&c, &key, user, device, PIN_PROOF)?)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    sqlx::query(
        "UPDATE auth_sessions SET revoked=true WHERE session_token_hash=$1",
    )
    .bind(state.auth_crypto().hash_token(&first))
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE auth_sessions SET revoked=false WHERE id=$1")
        .bind(original_session)
        .execute(&pool)
        .await?;
    // Rotating the bound key after challenge creation rejects the old proof.
    sqlx::query(
        "UPDATE auth_device_sessions SET device_public_key=$1 WHERE id=$2",
    )
    .bind(public_key_b64(&wrong_key))
    .bind(device)
    .execute(&pool)
    .await?;
    server
        .post(v1::auth::device::ENROLLMENT)
        .add_header("Authorization", bearer(&token))
        .json(&enrollment_body(&c, &key, user, device, PIN_PROOF)?)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    sqlx::query(
        "UPDATE auth_device_sessions SET device_public_key=$1 WHERE id=$2",
    )
    .bind(public_key_b64(&key))
    .bind(device)
    .execute(&pool)
    .await?;
    let max = c["status"]["device_trust_policy"]["pin_max_attempts"]
        .as_u64()
        .unwrap();
    for attempt in 1..=max {
        let c = if attempt == 1 {
            c.clone()
        } else {
            enrollment_challenge(&server, &token, device, "verify_existing")
                .await
        };
        let body =
            enrollment_body(&c, &key, user, device, "wrong derived proof")?;
        let result = enroll(&server, &token, &body).await;
        assert_eq!(
            result["operation"]["state"],
            if attempt == max {
                "locked"
            } else {
                "pin_invalid"
            }
        );
        assert_eq!(result["remaining_attempts"], max - attempt);
        // Repeated failed command cannot charge another PIN attempt.
        assert_eq!(
            enroll(&server, &token, &body).await["remaining_attempts"],
            max - attempt
        );
    }
    let locked =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    assert_eq!(
        enroll(
            &server,
            &token,
            &enrollment_body(&locked, &key, user, device, PIN_PROOF)?
        )
        .await["operation"]["state"],
        "locked"
    );
    sqlx::query("UPDATE auth_device_sessions SET locked_until=now()-interval '1 second' WHERE id=$1").bind(device).execute(&pool).await?;
    let fresh =
        enrollment_challenge(&server, &token, device, "verify_existing").await;
    let success = enroll(
        &server,
        &token,
        &enrollment_body(&fresh, &key, user, device, PIN_PROOF)?,
    )
    .await;
    assert_eq!(success["operation"]["state"], "succeeded");
    assert_eq!(success["remaining_attempts"], max);
    Ok(())
}

/// Staging-only disposable PostgreSQL test: real PIN sign-in and the mounted
/// auth-only upgrade; no personal catalog or deployed server is involved.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn remote_pin_upgrade_rejects_stream_ticket_survives_refresh_and_observes_service_revoke(
    pool: PgPool,
) -> Result<()> {
    use ferrex_remote_core::wire::*;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    let (server, state, _tempdir) = spawn(pool).await?;
    let user = create_user(&state, "remote_pin_user", "Secret#123").await?;
    let signing = signing_key();
    let public = public_key_b64(&signing);
    let client = Uuid::now_v7();
    let login = device_login(
        &server,
        "remote_pin_user",
        "Secret#123",
        test_device_info(client, "remote-fixture"),
        Some(&public),
        true,
    )
    .await;
    let device = serde_json::from_value(login["device_session_id"].clone())?;
    set_pin(
        &server,
        login["access_token"].as_str().unwrap(),
        &signing,
        user,
        device,
    )
    .await?;
    let pin = login_with_pin(&server, &signing, user, device).await?;
    let mut url = server.server_address().unwrap();
    url.set_scheme("ws").unwrap();
    url.set_path("/api/v1/remote");
    let request = |token: &str| {
        let mut request = url.as_str().into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Authorization", bearer(token).parse().unwrap());
        request
    };
    let ticket = state
        .auth_service()
        .issue_playback_session(user, Some(device), chrono::Duration::hours(1))
        .await?;
    let error = connect_async(request(ticket.as_str())).await.unwrap_err();
    assert!(
        matches!(error,tokio_tungstenite::tungstenite::Error::Http(response) if response.status()==StatusCode::FORBIDDEN)
    );
    let (mut socket, _) =
        connect_async(request(pin["access_token"].as_str().unwrap())).await?;
    let fixtures: Vec<ClientFrame> = serde_json::from_str(include_str!(
        "../../../fixtures/remote/client-v1.json"
    ))?;
    let mut hello = fixtures
        .into_iter()
        .find(|frame| matches!(frame, ClientFrame::Hello(_)))
        .unwrap();
    let key = DeviceKey {
        account_id: user,
        client_device_id: client,
    };
    if let ClientFrame::Hello(hello) = &mut hello {
        if let Some(session) = &mut hello.state.session {
            session.outputs = Limited::new(
                session
                    .outputs
                    .iter()
                    .cloned()
                    .map(|mut output| {
                        output.device = key;
                        output
                    })
                    .collect(),
            )
            .unwrap();
            session.members = Limited::new(
                session
                    .members
                    .iter()
                    .cloned()
                    .map(|mut member| {
                        member.user = user;
                        member
                    })
                    .collect(),
            )
            .unwrap();
        }
        hello.state.last_intents = Limited::new(
            hello
                .state
                .last_intents
                .iter()
                .cloned()
                .map(|mut receipt| {
                    receipt.intent.controller = key;
                    receipt
                })
                .collect(),
        )
        .unwrap();
    }
    socket
        .send(Message::Text(serde_json::to_string(&hello)?.into()))
        .await?;
    let welcome = socket.next().await.unwrap()?;
    let Message::Text(text) = welcome else {
        panic!("Welcome JSON")
    };
    assert!(
        matches!(serde_json::from_str::<ServerFrame>(&text)?,ServerFrame::Welcome {you,..} if you==DeviceKey {account_id:user,client_device_id:client})
    );
    socket.next().await.unwrap()?; // Initial roster.
    let refreshed = server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token":pin["refresh_token"]}))
        .await;
    refreshed.assert_status_ok();
    let refreshed: Value = refreshed.json();
    // An authenticated upgrade is already observed, even before its Hello.
    let (mut before_hello, _) = connect_async(request(
        refreshed["data"]["access_token"].as_str().unwrap(),
    ))
    .await?;
    socket
        .send(Message::Text(
            serde_json::to_string(&ClientFrame::Ping {
                c0: 123,
                rtt_us: None,
            })?
            .into(),
        ))
        .await?;
    let Message::Text(text) = socket.next().await.unwrap()? else {
        panic!("Pong JSON")
    };
    assert!(matches!(
        serde_json::from_str::<ServerFrame>(&text)?,
        ServerFrame::Pong { c0: 123, .. }
    ));
    // Bypass the HTTP facade deliberately: the real committed auth service owns notification.
    state
        .auth_service()
        .revoke_sessions_for_device(user, device)
        .await?;
    let Message::Text(text) =
        tokio::time::timeout(Duration::from_millis(500), socket.next())
            .await?
            .unwrap()?
    else {
        panic!("Revoked JSON")
    };
    assert_eq!(
        serde_json::from_str::<ServerFrame>(&text)?,
        ServerFrame::Error {
            code: ErrorCode::Revoked
        }
    );
    let Message::Text(text) =
        tokio::time::timeout(Duration::from_millis(500), before_hello.next())
            .await?
            .unwrap()?
    else {
        panic!("pre-Hello Revoked JSON")
    };
    assert_eq!(
        serde_json::from_str::<ServerFrame>(&text)?,
        ServerFrame::Error {
            code: ErrorCode::Revoked
        }
    );
    // A delayed Hello cannot resurrect the authenticated-but-revoked socket.
    let _ = before_hello
        .send(Message::Text(serde_json::to_string(&hello)?.into()))
        .await;
    if let Some(Ok(Message::Text(text))) =
        tokio::time::timeout(Duration::from_millis(500), before_hello.next())
            .await?
    {
        assert!(!matches!(
            serde_json::from_str::<ServerFrame>(&text)?,
            ServerFrame::Welcome { .. }
        ));
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mounted_idle_image_sse_releases_real_http_drain_on_application_shutdown(
    pool: PgPool,
) -> Result<()> {
    use std::time::{Duration, Instant};
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let (router, state, _temp) = app.into_parts();
    let bootstrap = TestServer::builder()
        .http_transport()
        .build(
            router
                .clone()
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    create_user(&state, "sse_shutdown_user", "Secret#123").await?;
    let login = device_login(
        &bootstrap,
        "sse_shutdown_user",
        "Secret#123",
        test_device_info(Uuid::new_v4(), "sse-shutdown"),
        None,
        false,
    )
    .await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let handle = axum_server::Handle::new();
    let shutdown = state.context().shutdown_token();
    let server = axum_server::from_tcp(listener)?
        .handle(handle.clone())
        .serve(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        );
    let mut serving =
        tokio::spawn(ferrex_server::infra::lifecycle::serve_with_shutdown(
            server,
            handle.clone(),
            shutdown.clone(),
            Duration::from_secs(5),
        ));
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/api/v1/images/events"))
        .bearer_auth(login["access_token"].as_str().unwrap())
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()?
            .starts_with("text/event-stream")
    );
    // Hold the actual mounted, idle SSE body open through HTTP shutdown. The
    // existing five-second grace is a ceiling, never a reason to retain it.
    let started = Instant::now();
    shutdown.cancel();
    let result =
        tokio::time::timeout(Duration::from_millis(500), &mut serving).await;
    if result.is_err() {
        handle.shutdown();
        let _ = serving.await;
    }
    drop(response);
    assert!(
        result.is_ok(),
        "idle SSE outlived application shutdown and held real HTTP drain: {:?}",
        started.elapsed()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn display_name_rename_racing_hello_is_pushed_and_offline_revoke_removes_row(
    pool: PgPool,
) -> Result<()> {
    use ferrex_remote_core::wire::*;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    let (server, state, _temp) = spawn(pool.clone()).await?;
    let account = create_user(&state, "display_names", "Secret#123").await?;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let a = device_login(
        &server,
        "display_names",
        "Secret#123",
        test_device_info(first, "name-first"),
        None,
        false,
    )
    .await;
    let b = device_login(
        &server,
        "display_names",
        "Secret#123",
        test_device_info(second, "name-second"),
        None,
        false,
    )
    .await;
    let names:Vec<String>=sqlx::query_scalar("SELECT device_name FROM auth_device_sessions WHERE user_id=$1 ORDER BY device_name").bind(account).fetch_all(&pool).await?;
    assert_eq!(names, vec!["Living Room TV", "Living Room TV (2)"]);
    let mut url = server.server_address().unwrap();
    url.set_scheme("ws").unwrap();
    url.set_path("/api/v1/remote");
    let request = |token: &str| {
        let mut r = url.as_str().into_client_request().unwrap();
        r.headers_mut()
            .insert("Authorization", bearer(token).parse().unwrap());
        r
    };
    let (mut target, _) =
        connect_async(request(b["access_token"].as_str().unwrap())).await?;
    let renamed=server.patch(v1::auth::device::LIST).add_header("Authorization",bearer(a["access_token"].as_str().unwrap())).json(&json!({"device_id":b["device_session_id"],"device_name":"Bedroom"})).await;
    renamed.assert_status_ok();
    let hello = |platform: &str| {
        ClientFrame::Hello(Hello {
            protocol: PROTOCOL,
            party_version: Some(ferrex_remote_core::party::PARTY_VERSION),
            run: Uuid::new_v4(),
            roles: Limited::new(vec![LinkRole::Output, LinkRole::Controller])
                .unwrap(),
            platform: Text::new(platform).unwrap(),
            caps: Caps {
                video: true,
                audio: false,
            },
            state: DeviceState {
                name: Text::new("Client cannot clobber stored name").unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
        })
    };
    target
        .send(Message::Text(
            serde_json::to_string(&hello("android-tv"))?.into(),
        ))
        .await?;
    let (mut controller, _) =
        connect_async(request(a["access_token"].as_str().unwrap())).await?;
    controller
        .send(Message::Text(
            serde_json::to_string(&hello("desktop"))?.into(),
        ))
        .await?;
    let frame = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(Ok(Message::Text(raw))) = controller.next().await {
                if let ServerFrame::Roster(roster) =
                    serde_json::from_str::<ServerFrame>(&raw).unwrap()
                {
                    if roster.devices.len() == 2 {
                        break roster;
                    }
                }
            }
        }
    })
    .await
    .context("initial named roster with both devices")?;
    let device = frame
        .devices
        .iter()
        .find(|d| d.key.client_device_id == second)
        .unwrap();
    assert_eq!(device.display_name.as_ref().unwrap().as_str(), "Bedroom");
    assert_eq!(device.platform.as_str(), "android-tv");
    target
        .send(Message::Text(
            serde_json::to_string(&ClientFrame::Bye)?.into(),
        ))
        .await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(Ok(Message::Text(raw))) = controller.next().await {
                if let ServerFrame::Roster(roster) =
                    serde_json::from_str::<ServerFrame>(&raw).unwrap()
                {
                    if roster.devices.iter().any(|d| {
                        d.key.client_device_id == second
                            && d.presence == Presence::Offline
                    }) {
                        break;
                    }
                }
            }
        }
    })
    .await
    .context("target Bye offline roster")?;
    let revoked = server
        .post(v1::auth::device::REVOKE)
        .add_header(
            "Authorization",
            bearer(a["access_token"].as_str().unwrap()),
        )
        .json(&json!({"device_id":b["device_session_id"]}))
        .await;
    revoked.assert_status_ok();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(Ok(Message::Text(raw))) = controller.next().await {
                if let ServerFrame::Roster(roster) =
                    serde_json::from_str::<ServerFrame>(&raw).unwrap()
                {
                    if roster
                        .devices
                        .iter()
                        .all(|d| d.key.client_device_id != second)
                    {
                        break;
                    }
                }
            }
        }
    })
    .await
    .context("offline device revocation roster removal")?;
    Ok(())
}

/// The iOS client's sign-in, with the exact request shape it sends: a plain
/// device login opens the remote channel, the remember login adds the
/// possession key that enrolment needs on the same device record, and a
/// password-only session can do neither.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ios_device_login_opens_remote_and_remember_unlocks_enrollment(
    pool: PgPool,
) -> Result<()> {
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Error as WsError, client::IntoClientRequest},
    };
    const IOS_USER_AGENT: &str = "FerrexIOS/1";
    let (server, state, _tempdir) = spawn(pool).await?;
    create_user(&state, "ios_phone_user", "Secret#123").await?;
    let client = Uuid::now_v7();
    let login = |remember: bool, key: Option<String>| {
        let mut body = json!({
            "username": "ios_phone_user",
            "password": "Secret#123",
            "device_info": {
                "device_id": client.to_string(),
                "device_name": "Test iPhone",
                "platform": "ios",
                "app_version": "0.45.0",
            },
            "remember_device": remember,
        });
        if let Some(key) = key {
            body["device_public_key"] = json!(key);
            body["device_key_alg"] = json!("ed25519");
        }
        server
            .post(v1::auth::device::LOGIN)
            .add_header("user-agent", IOS_USER_AGENT)
            .json(&body)
    };
    let mut url = server.server_address().unwrap();
    url.set_scheme("ws").unwrap();
    url.set_path("/api/v1/remote");
    let remote = |token: &str| {
        let mut request = url.as_str().into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Authorization", bearer(token).parse().unwrap());
        connect_async(request)
    };
    let refused = |error: WsError, status: StatusCode| matches!(error, WsError::Http(response) if response.status() == status);
    let enrollment = |token: &str, device: &Value| {
        server
            .get(v1::auth::device::ENROLLMENT)
            .add_header("Authorization", bearer(token))
            .add_query_param("device_id", device.as_str().unwrap())
    };

    let plain = login(false, None).await;
    plain.assert_status_ok();
    let plain = plain.json::<Value>()["data"].clone();
    assert_eq!(plain["scope"], json!("full"));
    assert_eq!(plain["device_registration"]["platform"], json!("ios"));
    assert_eq!(plain["device_registration"]["device_id"], json!(client));
    let plain_token = plain["access_token"].as_str().unwrap();
    let (socket, _) = remote(plain_token).await?;
    drop(socket);
    enrollment(plain_token, &plain["device_session_id"])
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let password = server
        .post(v1::auth::LOGIN)
        .json(&json!({"username": "ios_phone_user", "password": "Secret#123"}))
        .await;
    password.assert_status_ok();
    let password_token =
        password.json::<Value>()["data"]["access_token"].clone();
    let password_token = password_token.as_str().unwrap();
    assert!(refused(
        remote(password_token).await.unwrap_err(),
        StatusCode::FORBIDDEN
    ));
    enrollment(password_token, &plain["device_session_id"])
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let remembered = login(true, Some(public_key_b64(&signing_key()))).await;
    remembered.assert_status_ok();
    let remembered = remembered.json::<Value>()["data"].clone();
    assert_eq!(
        remembered["device_session_id"], plain["device_session_id"],
        "the same device information and user agent keep one device record"
    );
    let remembered_token = remembered["access_token"].as_str().unwrap();
    assert!(
        refused(
            remote(plain_token).await.unwrap_err(),
            StatusCode::UNAUTHORIZED
        ),
        "the remember login replaced the plain login's session"
    );
    let status =
        enrollment(remembered_token, &remembered["device_session_id"]).await;
    status.assert_status_ok();
    assert_eq!(
        status.json::<Value>()["data"]["device_id"],
        remembered["device_session_id"]
    );

    let refreshed = server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": remembered["refresh_token"]}))
        .await;
    refreshed.assert_status_ok();
    let refreshed = refreshed.json::<Value>()["data"].clone();
    assert_eq!(
        refreshed["device_session_id"],
        remembered["device_session_id"]
    );
    assert_eq!(refreshed["scope"], json!("full"));
    let refreshed_token = refreshed["access_token"].as_str().unwrap();
    let (socket, _) = remote(refreshed_token).await?;
    drop(socket);

    // iOS sign-out revokes the login on the server; signing in again keeps
    // the device record, its possession key and so its enrolment.
    server
        .post(v1::auth::LOGOUT)
        .add_header("Authorization", bearer(refreshed_token))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert!(refused(
        remote(refreshed_token).await.unwrap_err(),
        StatusCode::UNAUTHORIZED
    ));
    let again = login(false, None).await;
    again.assert_status_ok();
    let again = again.json::<Value>()["data"].clone();
    assert_eq!(again["device_session_id"], plain["device_session_id"]);
    let again_token = again["access_token"].as_str().unwrap();
    let (socket, _) = remote(again_token).await?;
    drop(socket);
    enrollment(again_token, &again["device_session_id"])
        .await
        .assert_status_ok();
    Ok(())
}

// Exercise the production upgrade, device lookup, content resolver, actor
// and clock on isolated sign-ins. No media bytes or deployed service.
#[path = "fixtures/home_rows.rs"]
#[allow(dead_code)]
mod party_fixture;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_party_checks_each_viewer_and_keeps_account_rosters_private(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::content_access::UpdateContentAccessRequest,
        types::LibraryId,
    };
    use ferrex_remote_core::{party::*, wire::*};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;
    async fn next(socket: &mut Socket, account: Uuid) -> Result<PartyEvent> {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let message =
                    socket.next().await.context("remote closed")??;
                match serde_json::from_str::<ServerFrame>(message.to_text()?)? {
                    ServerFrame::Party(event) => return Ok(event),
                    ServerFrame::Roster(roster) => assert!(
                        roster
                            .devices
                            .iter()
                            .all(|d| d.key.account_id == account)
                    ),
                    ServerFrame::Welcome {
                        you, party_version, ..
                    } => {
                        assert_eq!(you.account_id, account);
                        assert_eq!(party_version, Some(PARTY_VERSION));
                    }
                    unexpected => {
                        anyhow::bail!("unexpected response {unexpected:?}")
                    }
                }
            }
        })
        .await?
    }

    async fn send(socket: &mut Socket, request: PartyRequest) -> Result<()> {
        let frame = ClientFrame::Intent {
            id: Uuid::new_v4(),
            intent: Intent::Party { request },
        };
        socket
            .send(Message::Text(serde_json::to_string(&frame)?.into()))
            .await?;
        Ok(())
    }

    let (server, state, _temp) = spawn(pool.clone()).await?;
    let libraries = party_fixture::Libraries::new();
    party_fixture::seed(&pool, libraries, 4, 1, false).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,season_number,episode_number,name)
        SELECT id,tmdb_series_id + 100 + episode_number,season_number,episode_number,'Part ' || episode_number FROM episode_references")
        .execute(&pool).await?;
    party_fixture::refresh(&pool).await?;
    let mut url = server.server_address().unwrap();
    url.set_scheme("ws").unwrap();
    url.set_path("/api/v1/remote");
    let host = create_user(&state, "party_host", "Secret#123").await?;
    let viewer = create_user(&state, "party_viewer", "Secret#123").await?;
    let rbac = state.unit_of_work().rbac.clone();
    ferrex_core::application::rbac_bootstrap::RbacBootstrapService::new(
        rbac.clone(),
    )
    .ensure_defaults()
    .await?;
    let role = rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "user")
        .unwrap();
    for id in [host, viewer] {
        rbac.assign_user_role(id, role.id, host).await?;
    }
    let policy = |expected_revision, library| UpdateContentAccessRequest {
        expected_revision,
        all_libraries: false,
        library_ids: vec![LibraryId(library)],
    };
    state
        .unit_of_work()
        .content_access
        .update_policy(viewer, host, policy(1, libraries.empty))
        .await?;
    let mut sockets = Vec::new();
    let mut logins = Vec::new();
    for (name, hardware) in [
        ("party_host", "screen-a"),
        ("party_host", "screen-b"),
        ("party_viewer", "screen-c"),
    ] {
        let login = device_login(
            &server,
            name,
            "Secret#123",
            test_device_info(Uuid::new_v4(), hardware),
            None,
            false,
        )
        .await;
        let mut request = url.as_str().into_client_request()?;
        let auth = bearer(login["access_token"].as_str().unwrap());
        request.headers_mut().insert("Authorization", auth.parse()?);
        logins.push(auth);
        let (mut socket, _) = connect_async(request).await?;
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL,
            party_version: Some(ferrex_remote_core::party::PARTY_VERSION),
            run: Uuid::new_v4(),
            roles: Limited::new(vec![LinkRole::Output, LinkRole::Controller])
                .unwrap(),
            platform: Text::new("desktop").unwrap(),
            caps: Caps {
                video: true,
                audio: false,
            },
            state: DeviceState {
                name: Text::new("private name").unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
        });
        socket
            .send(Message::Text(serde_json::to_string(&hello)?.into()))
            .await?;
        sockets.push(socket);
    }
    let [mut first, mut second, mut third]: [Socket; 3] =
        sockets.try_into().ok().unwrap();
    // Movie 1 and series 1 intentionally share a UUID in this catalog.
    // Use movie 2 for identified progress, which rejects ambiguous ownership.
    // The creator is already playing before anyone can join.
    let a = begin(&server, &logins[0]).await?;
    let prior = begin(&server, &logins[1]).await?;
    send(
        &mut first,
        PartyRequest::Create {
            target: PartyTarget {
                item: party_fixture::id(2),
                file: party_fixture::movie_file(2),
                episode: false,
            },
            position_us: 3_500_000,
            shared: true,
        },
    )
    .await?;
    let PartyEvent::Joined { snapshot, .. } = next(&mut first, host).await?
    else {
        anyhow::bail!("creation refused")
    };
    assert_eq!(
        snapshot.media.as_ref().unwrap().file,
        party_fixture::movie_file(2)
    );
    let code = snapshot.code.clone().unwrap();
    send(
        &mut second,
        PartyRequest::JoinOwn {
            room: snapshot.room,
        },
    )
    .await?;
    assert!(
        matches!(next(&mut second, host).await?,PartyEvent::Joined { snapshot, .. } if snapshot.members.len() == 2)
    );
    send(&mut third, PartyRequest::Join { code: code.clone() }).await?;
    assert!(matches!(
        next(&mut third, viewer).await?,
        PartyEvent::Refused {
            problem: PartyProblem::Unavailable,
            ..
        }
    ));
    state
        .unit_of_work()
        .content_access
        .update_policy(viewer, host, policy(2, libraries.movies))
        .await?;
    // An allowed library and a valid invitation cannot override a user-specific denial.
    for permission in ["sync:join", "media:stream"] {
        rbac.override_user_permission(viewer, permission, false, host, None)
            .await?;
        send(&mut third, PartyRequest::Join { code: code.clone() }).await?;
        assert!(matches!(
            next(&mut third, viewer).await?,
            PartyEvent::Refused {
                problem: PartyProblem::Unavailable,
                ..
            }
        ));
        rbac.override_user_permission(viewer, permission, true, host, None)
            .await?;
    }
    rbac.override_user_permission(viewer, "sync:create", false, host, None)
        .await?;
    send(
        &mut third,
        PartyRequest::Create {
            target: snapshot.target().unwrap(),
            position_us: 0,
            shared: true,
        },
    )
    .await?;
    assert!(matches!(
        next(&mut third, viewer).await?,
        PartyEvent::Refused {
            problem: PartyProblem::Unavailable,
            ..
        }
    ));
    send(&mut third, PartyRequest::Join { code }).await?;
    let PartyEvent::Joined { snapshot, .. } = next(&mut third, viewer).await?
    else {
        anyhow::bail!("viewer refused")
    };
    assert_eq!(snapshot.members.len(), 3);
    assert!(snapshot.code.is_none());
    send(
        &mut third,
        PartyRequest::Control {
            room: snapshot.room,
            revision: snapshot.revision,
            action: Action::Play,
        },
    )
    .await?;
    let mut anchors = Vec::new();
    for (socket, account) in [
        (&mut first, host),
        (&mut second, host),
        (&mut third, viewer),
    ] {
        loop {
            if let PartyEvent::Changed { snapshot } =
                next(socket, account).await?
                && snapshot.timeline.rate_ppm > 0
            {
                anchors.push(snapshot.timeline);
                break;
            }
        }
    }
    assert_eq!(anchors[0], anchors[1]);
    assert_eq!(anchors[1], anchors[2]);
    assert_eq!(anchors[0].position_us, 3_500_000);

    // Each screen still owns the real ordinary delivery and every event
    // receipt. Only the completion contribution is shared within an account.
    use ferrex_core::domain::watch::{
        BeginOrdinaryViewingRequest, OrdinaryViewingBinding,
        OrdinaryViewingObservationRequest, OrdinaryViewingReceipt,
        OrdinaryViewingStartIntent, OrdinaryViewingTerminal,
    };
    async fn begin(
        server: &TestServer,
        auth: &str,
    ) -> Result<OrdinaryViewingObservationRequest> {
        begin_with_id(server, auth, Uuid::now_v7()).await
    }
    async fn begin_with_id(
        server: &TestServer,
        auth: &str,
        command_id: Uuid,
    ) -> Result<OrdinaryViewingObservationRequest> {
        let response = server
            .post("/api/v1/watch/viewings")
            .add_header("authorization", auth)
            .json(&BeginOrdinaryViewingRequest {
                command_id,
                media_id: ferrex_core::types::MediaID::Movie(
                    ferrex_core::types::MovieID(party_fixture::id(2)),
                ),
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            })
            .await;
        response.assert_status_ok();
        let binding: OrdinaryViewingBinding =
            serde_json::from_value(response.json::<Value>()["data"].clone())?;
        Ok(OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            expected_viewing_revision: binding.revision,
            binding,
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms: 600_000,
            duration_ms: Some(600_000),
            terminal: OrdinaryViewingTerminal::Eof,
        })
    }
    async fn finish(
        server: &TestServer,
        auth: &str,
        observation: &OrdinaryViewingObservationRequest,
    ) -> Result<OrdinaryViewingReceipt> {
        let response = server
            .post(&format!(
                "/api/v1/watch/viewings/{}/observations",
                observation.binding.viewing_id
            ))
            .add_header("authorization", auth)
            .json(observation)
            .await;
        response.assert_status_ok();
        let result: OrdinaryViewingReceipt =
            serde_json::from_value(response.json::<Value>()["data"].clone())?;
        assert!(result.playback_closed);
        assert_eq!(result.command_id, observation.command_id);
        Ok(result)
    }

    // Joining does not turn a delayed solo EOF for the same title into
    // the room's completion. The guest has yet to open the new delivery.
    let solo_result = finish(&server, &logins[1], &prior).await?;
    assert!(solo_result.completion_applied);
    let b = begin(&server, &logins[1]).await?;
    let c = begin(&server, &logins[2]).await?;
    assert_ne!(a.binding.viewing_id, b.binding.viewing_id);
    // The WebSocket leave can overtake this exact delivery's final HTTP request.
    send(
        &mut second,
        PartyRequest::Leave {
            room: snapshot.room,
        },
    )
    .await?;
    while !matches!(next(&mut second, host).await?, PartyEvent::Left { .. }) {}
    assert!(finish(&server, &logins[2], &c).await?.completion_applied);
    // Closing the room can also overtake the *creator's* first observation.
    send(
        &mut first,
        PartyRequest::End {
            room: snapshot.room,
        },
    )
    .await?;
    while !matches!(next(&mut first, host).await?, PartyEvent::Left { .. }) {}
    let (first_result, second_result) = tokio::try_join!(
        finish(&server, &logins[0], &a),
        finish(&server, &logins[1], &b)
    )?;
    assert_ne!(
        first_result.completion_applied,
        second_result.completion_applied
    );
    assert_eq!(finish(&server, &logins[1], &b).await?, second_result);
    for (account, count) in [(host, 2), (viewer, 1)] {
        let corpus = state
            .unit_of_work()
            .content_access
            .resolve_corpus(account)
            .await?;
        let history = state
            .postgres()
            .query_global_watch_authorized(
                &corpus,
                &ferrex_core::domain::watch::GlobalWatchQuery {
                    version: ferrex_core::domain::watch::GLOBAL_WATCH_VERSION,
                    media_ids: vec![a.binding.media_id],
                },
            )
            .await?;
        assert_eq!(history.items[0].completion_count, count);
    }
    // A fresh solo play on the departed device never inherits the group.
    let solo = begin(&server, &logins[1]).await?;
    assert!(finish(&server, &logins[1], &solo).await?.completion_applied);

    // An empty room accepts the same screens without an ordinary delivery.
    // Tune a private two-film channel then continue into a guest's queue entry.
    use ferrex_core::{
        api::types::channels::{
            ChannelPreviewRequest, ChannelSource, SaveChannelRequest,
        },
        database::repositories::channels::PostgresChannelRepository,
        types::{MediaID, MovieID},
    };
    async fn room_update(
        socket: &mut Socket,
        account: Uuid,
        accept: impl Fn(&PartySnapshot) -> bool,
    ) -> Result<PartySnapshot> {
        loop {
            match next(socket, account).await? {
                PartyEvent::Changed { snapshot }
                | PartyEvent::Joined { snapshot, .. }
                    if accept(&snapshot) =>
                {
                    return Ok(snapshot);
                }
                PartyEvent::Refused { problem, .. } => {
                    anyhow::bail!("party update refused {problem:?}")
                }
                _ => {}
            }
        }
    }
    async fn results(
        socket: &mut Socket,
        account: Uuid,
        room: Uuid,
        catalog: PartyCatalog,
    ) -> Result<Vec<PartyResult>> {
        send(
            socket,
            PartyRequest::Find {
                room,
                catalog: catalog.clone(),
                offset: 0,
            },
        )
        .await?;
        loop {
            match next(socket, account).await? {
                PartyEvent::Results { page, .. } => return Ok(page.results),
                PartyEvent::Refused { problem, .. } => {
                    anyhow::bail!("catalog {catalog:?} refused {problem:?}")
                }
                _ => {}
            }
        }
    }
    let channels = PostgresChannelRepository::new(pool.clone());
    let preview = channels
        .preview(
            host,
            ChannelPreviewRequest {
                title: "Friday night".into(),
                library_id: LibraryId(libraries.movies),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![
                        MediaID::Movie(MovieID(party_fixture::id(3))),
                        MediaID::Movie(MovieID(party_fixture::id(4))),
                    ],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let channel = channels
        .save(
            host,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let private = channels.session(host, channel.id).await?;
    send(&mut first, PartyRequest::Open { shared: true }).await?;
    let opened = room_update(&mut first, host, |s| s.media.is_none()).await?;
    let room = opened.room;
    send(
        &mut third,
        PartyRequest::Join {
            code: opened.code.clone().unwrap(),
        },
    )
    .await?;
    room_update(&mut third, viewer, |s| s.room == room).await?;
    send(&mut second, PartyRequest::JoinOwn { room }).await?;
    room_update(&mut first, host, |s| s.members.len() == 3).await?;
    assert!(
        results(&mut third, viewer, room, PartyCatalog::Channels)
            .await?
            .is_empty()
    );
    let schedule =
        results(&mut first, host, room, PartyCatalog::Channels).await?;
    assert_eq!(schedule[0].title.as_str(), "Friday night");
    let parent = ferrex_core::types::SeriesID(party_fixture::id(1));
    let series = results(
        &mut first,
        host,
        room,
        PartyCatalog::Episodes { series: parent.0 },
    )
    .await?;
    assert_eq!(series.len(), 3);
    let choose = |choice, play| PartyRequest::Choose {
        room,
        revision: opened.revision,
        choice,
        play,
    };
    send(&mut first, choose(series[0].choice.clone(), true)).await?;
    assert!(matches!(
        next(&mut first, host).await?,
        PartyEvent::Refused {
            problem: PartyProblem::CannotShare,
            ..
        }
    ));
    let viewer_results = results(
        &mut third,
        viewer,
        room,
        PartyCatalog::Titles {
            query: Text::new("Alpha").unwrap(),
        },
    )
    .await?;
    assert!(
        !viewer_results
            .iter()
            .any(|item| matches!(item.choice, PartyChoice::Series { .. }))
    );
    let film = viewer_results.into_iter().find(|item|
        matches!(item.choice,PartyChoice::Item{target} if target.file==party_fixture::movie_file(2))).context("authorized title")?;
    send(&mut third, choose(film.choice.clone(), false)).await?;
    room_update(&mut first, host, |s| {
        s.programme.as_ref().unwrap().queue.len() == 1
    })
    .await?;
    send(&mut first, choose(schedule[0].choice.clone(), true)).await?;
    for n in [3, 4, 2] {
        let mut occurrence = None;
        let mut revision = 0;
        for (socket, account) in [
            (&mut first, host),
            (&mut second, host),
            (&mut third, viewer),
        ] {
            let playing = room_update(socket, account, |s| {
                s.target()
                    .is_some_and(|t| t.file == party_fixture::movie_file(n))
            })
            .await?;
            assert_eq!(playing.room, room);
            assert_eq!(playing.timeline.rate_ppm, 1_000_000);
            assert_eq!(
                playing.programme.as_ref().unwrap().channel.is_some(),
                n != 2
            );
            assert_eq!(
                playing.programme.as_ref().unwrap().queue.len(),
                usize::from(n != 2)
            );
            if let Some(id) = occurrence {
                assert_eq!(playing.occurrence(), Some(id));
            }
            occurrence = playing.occurrence();
            revision = playing.revision;
        }
        if n != 2 {
            send(
                &mut first,
                PartyRequest::Finished {
                    room,
                    occurrence: occurrence.unwrap(),
                    revision,
                },
            )
            .await?;
        } else {
            let occurrence = occurrence.unwrap();
            for watching in [false, true] {
                send(
                    &mut first,
                    PartyRequest::Watching {
                        room,
                        occurrence,
                        watching,
                    },
                )
                .await?;
            }
            while !matches!(
                next(&mut first, host).await?,
                PartyEvent::Watching { .. }
            ) {}
            let command = Uuid::now_v7();
            let x = begin_with_id(&server, &logins[0], command).await?;
            let y = begin(&server, &logins[1]).await?;
            // A retry arriving after a repeat play must not move the old
            // delivery into that play or count the same completion twice.
            send(
                &mut first,
                PartyRequest::Choose {
                    room,
                    revision,
                    choice: film.choice.clone(),
                    play: true,
                },
            )
            .await?;
            let repeat = room_update(&mut first, host, |s| {
                s.occurrence().is_some_and(|id| id != occurrence)
            })
            .await?;
            assert_eq!(
                repeat.media.as_ref().unwrap().file,
                party_fixture::movie_file(2)
            );
            let retried = begin_with_id(&server, &logins[0], command).await?;
            assert_eq!(retried.binding, x.binding);
            send(
                &mut first,
                PartyRequest::Stop {
                    room,
                    revision: repeat.revision,
                },
            )
            .await?;
            let idle =
                room_update(&mut third, viewer, |s| s.media.is_none()).await?;
            assert_eq!(idle.members.len(), 3);
            let (x, y) = tokio::try_join!(
                finish(&server, &logins[0], &x),
                finish(&server, &logins[1], &y)
            )?;
            assert_ne!(x.completion_applied, y.completion_applied);
        }
    }
    assert_eq!(channels.session(host, channel.id).await?, private);

    // A personal schedule is a forecast, not an instruction to advance
    // the owner's independent viewing cursor. Rejoin before tuning to
    // exercise title redaction and the fresh all-viewer check on start.
    use ferrex_core::api::types::channels::{
        COLLECTION_SOURCE_VERSION, CaughtUpBehavior, ChannelNegotiation,
        ChannelProgressPolicy, CollectionProcessing, IndependentStart,
        PERSONAL_CHANNELS_VERSION, PersonalChannelDraft,
        PersonalChannelPreviewRequest, PersonalChannelSource, SourceEntry,
        SourceOrder, TurnLength,
    };
    let versions = ChannelNegotiation {
        personal_channels_version: Some(PERSONAL_CHANNELS_VERSION),
        collection_source_version: Some(COLLECTION_SOURCE_VERSION),
    };
    let preview = channels
        .personal_preview(
            host,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Episode night".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntry {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: MediaID::Series(parent),
                        },
                        collection_processing:
                            CollectionProcessing::AfterEpisode,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: Some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            versions,
        )
        .await?;
    let station = channels
        .save_personal(
            host,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            versions,
        )
        .await?;
    let personal = channels
        .personal_session(host, station.id, versions)
        .await?;
    let choice = PartyChoice::Channel {
        channel: station.id,
        revision: station.revision,
    };
    send(&mut third, PartyRequest::Leave { room }).await?;
    while !matches!(next(&mut third, viewer).await?, PartyEvent::Left { .. }) {}
    let between = room_update(&mut first, host, |s| {
        s.members.len() == 2 && s.media.is_none()
    })
    .await?;
    send(
        &mut first,
        PartyRequest::Choose {
            room,
            revision: between.revision,
            choice: choice.clone(),
            play: false,
        },
    )
    .await?;
    let queued = room_update(&mut first, host, |s| {
        !s.programme.as_ref().unwrap().queue.is_empty()
    })
    .await?;
    let entry = &queued.programme.as_ref().unwrap().queue[0];
    assert!(
        entry.channel
            && entry.title.as_ref().unwrap().as_str() == "Episode night"
    );
    send(
        &mut third,
        PartyRequest::Join {
            code: opened.code.unwrap(),
        },
    )
    .await?;
    let redacted = room_update(&mut third, viewer, |s| s.room == room).await?;
    assert!(redacted.programme.unwrap().queue[0].title.is_none());
    let play = PartyRequest::Choose {
        room,
        revision: queued.revision,
        choice: PartyChoice::Queued { entry: entry.id },
        play: true,
    };
    room_update(&mut first, host, |s| s.members.len() == 3).await?;
    send(&mut first, play.clone()).await?;
    assert!(matches!(
        next(&mut first, host).await?,
        PartyEvent::Refused {
            problem: PartyProblem::CannotShare,
            ..
        }
    ));
    send(&mut third, PartyRequest::Leave { room }).await?;
    room_update(&mut first, host, |s| s.members.len() == 2).await?;
    send(&mut first, play).await?;
    for result in &series[..2] {
        let PartyChoice::Item { target } = result.choice else {
            panic!("playable episode")
        };
        let live =
            room_update(&mut first, host, |s| s.target() == Some(target))
                .await?;
        let other =
            room_update(&mut second, host, |s| s.target() == Some(target))
                .await?;
        assert_eq!(live.occurrence(), other.occurrence());
        assert_eq!(
            live.programme
                .as_ref()
                .unwrap()
                .channel
                .as_ref()
                .unwrap()
                .as_str(),
            "Episode night"
        );
        if result == &series[0] {
            send(
                &mut first,
                PartyRequest::Finished {
                    room,
                    revision: live.revision,
                    occurrence: live.occurrence().unwrap(),
                },
            )
            .await?;
        } else {
            send(
                &mut first,
                PartyRequest::Stop {
                    room,
                    revision: live.revision,
                },
            )
            .await?;
        }
    }
    room_update(&mut second, host, |s| s.media.is_none()).await?;
    let after = channels
        .personal_session(host, station.id, versions)
        .await?;
    assert_eq!(personal.revision, after.revision);
    assert_eq!(personal.current_turn, after.current_turn);
    assert_eq!(personal.future.turns, after.future.turns);
    Ok(())
}
