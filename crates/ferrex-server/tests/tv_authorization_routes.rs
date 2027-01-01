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

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum PhoneCase {
    LostCreate,
    Denied,
    Expired,
    Cancelled,
    LostDelivery,
}

#[derive(Default)]
struct Attempts {
    creates: std::sync::atomic::AtomicUsize,
    redeems: std::sync::atomic::AtomicUsize,
}

async fn television_login(pool: PgPool, case: PhoneCase) -> Result<()> {
    use axum::{
        extract::Request,
        middleware::{Next, from_fn},
        response::IntoResponse,
    };
    use ferrex_player_api::ApiClient;
    use ferrex_player_auth::{
        AuthManager,
        manager::television::{self, Failure, Progress},
        storage::AuthStorage,
    };
    use std::{
        sync::{Arc, atomic::Ordering},
        time::Duration,
    };

    let attempts = Arc::new(Attempts::default());
    let counter = attempts.clone();
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _directory) = app.into_parts();
    // Lose the response *after* the real database transaction commits.
    let router: Router<()> = router.with_state(state.clone()).layer(from_fn(
        move |request: Request, next: Next| {
            let counter = counter.clone();
            async move {
                let path = request.uri().path();
                let discard = if path == "/api/v1/auth/tv/requests" {
                    counter.creates.fetch_add(1, Ordering::Relaxed) == 0
                        && case == PhoneCase::LostCreate
                } else if path.ends_with("/redeem") {
                    counter.redeems.fetch_add(1, Ordering::Relaxed);
                    case == PhoneCase::LostDelivery
                } else {
                    false
                };
                let reply = next.run(request).await;
                if discard && reply.status().is_success() {
                    StatusCode::BAD_GATEWAY.into_response()
                } else {
                    reply
                }
            }
        },
    ));
    let s = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let full = login(&pool, &state, "full").await?;
    let api = ApiClient::new(s.server_address().unwrap().to_string());
    let profile = tempfile::tempdir()?;
    let storage = Arc::new(AuthStorage::with_cache_path(
        profile.path().join("auth.enc"),
    ));
    let player = AuthManager::with_context(
        api.clone(),
        storage,
        profile.path().join("device.json"),
    );

    let (control, login, mut progress) = television::channel();
    let phone = async {
        let Some(Progress::Code { code, server }) = progress.recv().await
        else {
            anyhow::bail!("player did not display an approval code");
        };
        let caps: Value = s.get("/api/v1/auth/tv/capabilities").await.json();
        assert_eq!(caps["data"]["server_id"], server.to_string());
        let reviewed = s
            .post("/api/v1/auth/tv/review")
            .add_header("authorization", &full)
            .json(&json!({"code": code}))
            .await;
        reviewed.assert_status_ok();
        let reviewed: Value = reviewed.json();
        let reviewed: TvReview =
            serde_json::from_value(reviewed["data"].clone())?;
        assert_eq!(reviewed.device.device_name, "Living room");
        assert!(reviewed.device.remember_device);
        let id = reviewed.status.challenge_id;
        match case {
            PhoneCase::Expired => {
                sqlx::query("UPDATE tv_authorization_requests SET created_at=now()-interval '10 minutes',expires_at=now()-interval '1 second' WHERE id=$1").bind(id).execute(&pool).await?;
            }
            PhoneCase::Cancelled => assert!(control.cancel()),
            _ => {
                s.post(&format!("/api/v1/auth/tv/requests/{id}/decision"))
                    .add_header("authorization", &full)
                    .json(&TvDecision {
                        decision_id: Uuid::now_v7(),
                        expected_revision: reviewed.status.revision,
                        request_digest: reviewed.request_digest,
                        review_handle: reviewed.review_handle,
                        approve: case != PhoneCase::Denied,
                    })
                    .await
                    .assert_status_ok();
            }
        }
        Ok::<_, anyhow::Error>(id)
    };
    let (result, id) = tokio::time::timeout(Duration::from_secs(40), async {
        tokio::join!(
            player.sign_in_with_phone("Living room".into(), login),
            phone
        )
    })
    .await?;
    let id = id?;
    let state: String = sqlx::query_scalar(
        "SELECT state FROM tv_authorization_requests WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    let (stored_state, failure, creates, redeems) = match case {
        PhoneCase::LostCreate => ("issued", None, 2, 1),
        PhoneCase::Denied => ("denied", Some(Failure::Declined), 1, 0),
        PhoneCase::Expired => ("expired", Some(Failure::Expired), 1, 0),
        PhoneCase::Cancelled => ("cancelled", Some(Failure::Cancelled), 1, 0),
        PhoneCase::LostDelivery => ("abandoned", Some(Failure::Lost), 1, 1),
    };
    assert_eq!(state, stored_state);
    assert_eq!(attempts.creates.load(Ordering::Relaxed), creates);
    assert_eq!(attempts.redeems.load(Ordering::Relaxed), redeems);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tv_authorization_requests"
        )
        .fetch_one(&pool)
        .await?,
        1
    );
    let stored = player.load_stored_auth().await?;
    if let Some(error) = failure {
        assert_eq!(result.err(), Some(error));
        assert!(api.get_token().await.is_none());
        assert!(stored.is_none());
    } else {
        let admitted = result?;
        assert_eq!(admitted.user.username, full.trim_start_matches("Bearer "));
        let stored = stored.expect("remembered sign-in");
        assert_eq!(stored.user.id, admitted.user.id);
        assert!(api.get_token().await.is_some());
        assert!(stored.token.device_session_id.is_some());
        assert_eq!(
            stored.token.device_session_id,
            player.current_device_session_id().await?
        );
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn player_phone_lost_create(pool: PgPool) -> Result<()> {
    television_login(pool, PhoneCase::LostCreate).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn player_phone_denied(pool: PgPool) -> Result<()> {
    television_login(pool, PhoneCase::Denied).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn player_phone_expired(pool: PgPool) -> Result<()> {
    television_login(pool, PhoneCase::Expired).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn player_phone_cancelled(pool: PgPool) -> Result<()> {
    television_login(pool, PhoneCase::Cancelled).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn player_phone_lost_delivery(pool: PgPool) -> Result<()> {
    television_login(pool, PhoneCase::LostDelivery).await
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "fixtures/home_rows.rs"]
mod home;

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "scripts/qa/tv-shell supplies the native TV client, isolated profile and QR scanner"]
async fn tv_shell_sign_in_to_a_film(pool: PgPool) -> Result<()> {
    use anyhow::{Context, ensure};
    use ferrex_core::api::types::content_access::UpdateContentAccessRequest;
    use ferrex_model::LibraryId;
    use std::{env, path::PathBuf, time::Duration};
    use tokio::{
        process::Command,
        time::{sleep, timeout},
    };

    let binary = env::var_os("FERREX_TV_CLIENT_BINARY").context("TV client")?;
    let scanner = env::var_os("FERREX_TV_QR_SCANNER").context("QR scanner")?;
    let frames = PathBuf::from(
        env::var_os("XDG_DATA_HOME").context("Isolated profile")?,
    )
    .join("tv-exercise");
    ensure!(
        frames.is_dir() && !frames.join("Pair.png").exists(),
        "Use a fresh TV profile"
    );

    let (s, state, _temp) = server(pool.clone(), true).await?;
    let (user, token) =
        common::create_test_account(&s, &state, "tv_viewer").await?;
    common::give_role(&state, user, "admin").await?;
    let libraries = home::Libraries::new();
    home::seed(&pool, libraries, 8, 0, false).await?;
    state
        .unit_of_work()
        .content_access
        .update_policy(
            user,
            user,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![LibraryId(libraries.movies)],
            },
        )
        .await?;
    home::movie_progress(
        &pool,
        user,
        home::id(1),
        600.,
        7200.,
        chrono::Utc::now().timestamp(),
        0,
    )
    .await?;
    home::refresh(&pool).await?;
    let caps: Value = s.get("/api/v1/auth/tv/capabilities").await.json();
    let server_id = caps["data"]["server_id"]
        .as_str()
        .context("Server identity")?;

    let mut player = Command::new(binary)
        .arg("--10ft")
        .env(
            "FERREX_SERVER_URL",
            s.server_address().context("HTTP listener")?.to_string(),
        )
        .env("FERREX_TV_QA", "service")
        .env("RUST_LOG", "error,ferrex_tv_shell=info")
        .kill_on_drop(true)
        .spawn()?;

    // Scan the displayed pixels. No side channel between UI state and the phone.
    // Keep the invite, challenge and approval credentials out of the log.
    let code = timeout(Duration::from_secs(55), async {
        let pair = frames.join("Pair.png");
        loop {
            ensure!(
                player.try_wait()?.is_none(),
                "TV player exited before sign-in"
            );
            if pair.is_file() {
                let scan = Command::new(&scanner)
                    .args(["--quiet", "--raw"])
                    .arg(&pair)
                    .output()
                    .await?;
                if scan.status.success() {
                    let link = url::Url::parse(
                        std::str::from_utf8(&scan.stdout)?.trim(),
                    )?;
                    ensure!(
                        link.scheme() == "ferrex"
                            && link.host_str() == Some("tv-authorize"),
                        "Wrong QR type"
                    );
                    let field = |name: &str| {
                        link.query_pairs()
                            .find(|(k, _)| k == name)
                            .map(|(_, v)| v.into_owned())
                    };
                    ensure!(
                        field("server_id").as_deref() == Some(server_id),
                        "Wrong QR server"
                    );
                    let code =
                        field("code").context("Missing approval code")?;
                    ensure!(code.len() == 8, "Bad approval code length");
                    break Ok::<_, anyhow::Error>(code);
                }
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .context("Scanning TV invite")??;
    let full = format!("Bearer {token}");
    let reply = s
        .post("/api/v1/auth/tv/review")
        .add_header("authorization", &full)
        .json(&json!({"code":code}))
        .await;
    reply.assert_status_ok();
    let review: TvReview =
        serde_json::from_value(reply.json::<Value>()["data"].clone())?;
    if env::var_os("FERREX_TV_EXPECT_WEBOS").is_some() {
        ensure!(
            review.device.platform == Platform::WebOS,
            "TV reported an unexpected device type"
        );
        ensure!(
            review.device.device_name == "LG TV",
            "Unexpected TV name in the phone approval"
        );
    }
    let id = review.status.challenge_id;
    s.post(&format!("/api/v1/auth/tv/requests/{id}/decision"))
        .add_header("authorization", &full)
        .json(&TvDecision {
            decision_id: Uuid::now_v7(),
            expected_revision: review.status.revision,
            request_digest: review.request_digest,
            review_handle: review.review_handle,
            approve: true,
        })
        .await
        .assert_status_ok();
    eprintln!("Phone decoded and approved the TV invite");
    let status = timeout(Duration::from_secs(60), player.wait()).await??;
    ensure!(status.success(), "TV player exited with {status}");
    for label in ["SignIn", "Pair", "Library", "Movie", "LibraryRestored"] {
        ensure!(
            frames.join(format!("{label}.png")).metadata()?.len() > 1000,
            "Missing TV frame {label}"
        );
    }
    Ok(())
}
