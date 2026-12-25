use anyhow::{Context, Result};
use axum::Router;
use axum::http::{HeaderName, StatusCode, header};
use axum_test::{TestResponse, TestServer};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ed25519_dalek::SigningKey;
use ferrex_core::api::routes::{utils as route_utils, v1};
use ferrex_core::domain::users::user::User;
use ferrex_server::infra::app_state::AppState;
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::json;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::path::Path;
use tempfile::TempDir;
use uuid::Uuid;

mod common;
use common::build_test_app_with_hooks;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

fn extract_token_field<'a>(body: &'a serde_json::Value, key: &str) -> &'a str {
    body["data"][key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} missing"))
}

async fn build_server(pool: PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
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

async fn seed_user_and_login(
    server: &TestServer,
    state: &AppState,
    username: &str,
) -> Result<String> {
    let user = User {
        id: Uuid::now_v7(),
        username: username.into(),
        display_name: username.replace('_', " "),
        avatar_url: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        last_login: None,
        is_active: true,
        email: None,
        preferences: Default::default(),
    };
    let password_hash = state.auth_crypto().hash_password("Password#123")?;
    state
        .unit_of_work()
        .users
        .create_user_with_password(&user, &password_hash)
        .await?;
    common::give_role(state, user.id, "user").await?;
    let login = server
        .post(v1::auth::LOGIN)
        .json(&json!({
            "username": username,
            "password": "Password#123"
        }))
        .await;
    login.assert_status_ok();
    let body: serde_json::Value = login.json();
    Ok(extract_token_field(&body, "access_token").to_string())
}

async fn device_login_user(
    server: &TestServer,
    username: &str,
    remember_device: bool,
) -> Result<serde_json::Value> {
    let mut request = json!({
        "username": username,
        "password": "Password#123",
        "remember_device": remember_device,
        "device_info": {
            "device_id": Uuid::new_v4(),
            "device_name": "Living Room TV",
            "platform": "android",
            "app_version": "2.3.4",
            "hardware_id": "playback-ticket-test-hw"
        }
    });
    if remember_device {
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        request["device_public_key"] =
            json!(BASE64.encode(signing_key.verifying_key().to_bytes()));
        request["device_key_alg"] = json!("ed25519");
    }
    let response = server
        .post(v1::auth::device::LOGIN)
        .add_header("user-agent", "FerrexAndroid/1.0 (Android TV)")
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    Ok(body["data"].clone())
}

async fn seed_library(pool: &PgPool, id: Uuid) {
    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, library_type, paths)
        VALUES ($1, $2, 'movies', ARRAY['/tmp'])
        "#,
    )
    .bind(id)
    .bind(format!("playback-test-{id}"))
    .execute(pool)
    .await
    .expect("insert library");
}

async fn seed_media_file(
    pool: &PgPool,
    library_id: Uuid,
    logical_media_id: Uuid,
    file_id: Uuid,
    path: &Path,
    is_available: bool,
) {
    seed_media_file_with_size(
        pool,
        library_id,
        logical_media_id,
        file_id,
        path,
        is_available,
        10,
    )
    .await;
}

async fn seed_media_file_with_size(
    pool: &PgPool,
    library_id: Uuid,
    logical_media_id: Uuid,
    file_id: Uuid,
    path: &Path,
    is_available: bool,
    file_size: i64,
) {
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("playback-test.mkv");
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename,
            file_size, technical_metadata, is_available
        ) VALUES ($1, $2, $3, 'movie', $4, $5, $6, $7, $8)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(logical_media_id)
    .bind(path.to_string_lossy().to_string())
    .bind(filename)
    .bind(file_size)
    .bind(json!({ "duration": "legacy-invalid-shape" }))
    .bind(is_available)
    .execute(pool)
    .await
    .expect("insert media_file");
}

fn playback_ticket_path(file_id: Uuid) -> String {
    route_utils::replace_param(
        v1::stream::PLAYBACK_TICKET,
        "{id}",
        file_id.to_string(),
    )
}

fn playback_stream_path(file_id: Uuid) -> String {
    route_utils::replace_param(v1::stream::PLAY, "{id}", file_id.to_string())
}

fn playback_stream_ticket_path(file_id: Uuid, access_token: &str) -> String {
    route_utils::with_query(
        &playback_stream_path(file_id),
        &[("access_token", access_token)],
    )
}

fn assert_success_has_no_media_error(response: &TestResponse) {
    assert!(
        response
            .maybe_header(HeaderName::from_static("x-media-error"))
            .is_none(),
        "successful playback responses must not carry recovery errors"
    );
}

fn assert_not_media_response(response: &TestResponse, media_bytes: &[u8]) {
    assert_ne!(
        response.as_bytes().as_ref(),
        media_bytes,
        "auth failures must not stream media bytes"
    );
    assert!(
        response.maybe_header(header::ACCEPT_RANGES).is_none(),
        "auth failures must not advertise media streaming headers"
    );
}

fn assert_response_does_not_expose_token(response: &TestResponse, token: &str) {
    assert!(
        !response.text().contains(token),
        "response body exposed a raw token"
    );
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            assert!(
                !value.contains(token),
                "response header {name} exposed a raw token"
            );
        }
    }
}

fn media_error(response: &TestResponse) -> Result<String> {
    response
        .maybe_header(HeaderName::from_static("x-media-error"))
        .context("X-Media-Error header missing")?
        .to_str()
        .context("X-Media-Error header must be UTF-8")
        .map(ToOwned::to_owned)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_ticket_and_range_stream_ignore_corrupt_technical_metadata(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let access_token =
        seed_user_and_login(&server, &state, "playback_legacy_metadata")
            .await?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;

    let logical_media_id = Uuid::new_v4();
    let file_id = Uuid::new_v4();
    let media_path = tempdir.path().join("legacy-corrupt-metadata.mkv");
    let media_bytes = b"0123456789";
    tokio::fs::write(&media_path, media_bytes).await?;
    seed_media_file(
        &pool,
        library_id,
        logical_media_id,
        file_id,
        &media_path,
        true,
    )
    .await;

    let ticket = server
        .get(&playback_ticket_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    ticket.assert_status_ok();
    let ticket_body: serde_json::Value = ticket.json();
    assert_eq!(ticket_body["status"], "success");
    let ticket_token = ticket_body["data"]["access_token"]
        .as_str()
        .context("ticket response should include a playback token")?
        .to_string();
    assert!(!ticket_token.is_empty());
    assert_eq!(
        ticket_body["data"]["playback_defaults"]["subtitle_mode"],
        "auto"
    );
    let expires_in = ticket_body["data"]["expires_in"]
        .as_i64()
        .context("ticket response should include an expiry")?;
    assert!(
        (1..=6 * 60 * 60).contains(&expires_in),
        "ticket expiry should be positive and no longer than the configured lifetime"
    );

    let full_ticket_path = playback_stream_ticket_path(file_id, &ticket_token);
    let full_ticket_stream = server.get(&full_ticket_path).await;
    full_ticket_stream.assert_status_ok();
    assert_eq!(full_ticket_stream.as_bytes().as_ref(), media_bytes);
    assert_success_has_no_media_error(&full_ticket_stream);

    let ranged_ticket_path =
        playback_stream_ticket_path(file_id, &ticket_token);
    let ranged_ticket_stream = server
        .get(&ranged_ticket_path)
        .add_header("Range", "bytes=2-5")
        .await;
    ranged_ticket_stream.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranged_ticket_stream.as_bytes().as_ref(), b"2345");
    assert_eq!(
        ranged_ticket_stream
            .maybe_header(header::CONTENT_RANGE)
            .context("Content-Range header missing")?
            .to_str()?,
        "bytes 2-5/10",
    );
    assert_success_has_no_media_error(&ranged_ticket_stream);

    let bearer_range = server
        .get(&playback_stream_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .add_header("Range", "bytes=2-5")
        .await;
    bearer_range.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(bearer_range.as_bytes().as_ref(), b"2345");
    assert_success_has_no_media_error(&bearer_range);

    let past_end = server
        .get(&playback_stream_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .add_header("Range", "bytes=10-")
        .await;
    past_end.assert_status(StatusCode::RANGE_NOT_SATISFIABLE);
    assert!(past_end.as_bytes().is_empty());
    assert_eq!(
        past_end
            .maybe_header(header::CONTENT_RANGE)
            .context("Content-Range header missing")?
            .to_str()?,
        "bytes */10",
    );

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_stream_is_sized_from_the_file_not_the_scanned_size(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let access_token =
        seed_user_and_login(&server, &state, "playback_stale_size").await?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;
    let media_bytes = b"0123456789";

    // The last scan saw an older version of the file: shorter, then longer.
    for scanned_size in [7_i64, 20] {
        let file_id = Uuid::new_v4();
        let media_path =
            tempdir.path().join(format!("rescanned-{scanned_size}.mkv"));
        tokio::fs::write(&media_path, media_bytes).await?;
        seed_media_file_with_size(
            &pool,
            library_id,
            Uuid::new_v4(),
            file_id,
            &media_path,
            true,
            scanned_size,
        )
        .await;

        let full = server
            .get(&playback_stream_path(file_id))
            .add_header("Authorization", bearer(&access_token))
            .await;
        full.assert_status_ok();
        assert_eq!(full.as_bytes().as_ref(), media_bytes, "{scanned_size}");
        assert_eq!(
            full.maybe_header(header::CONTENT_LENGTH)
                .context("Content-Length header missing")?
                .to_str()?,
            "10",
            "{scanned_size}"
        );

        let tail = server
            .get(&playback_stream_path(file_id))
            .add_header("Authorization", bearer(&access_token))
            .add_header("Range", "bytes=8-")
            .await;
        tail.assert_status(StatusCode::PARTIAL_CONTENT);
        assert_eq!(tail.as_bytes().as_ref(), b"89", "{scanned_size}");
        assert_eq!(
            tail.maybe_header(header::CONTENT_RANGE)
                .context("Content-Range header missing")?
                .to_str()?,
            "bytes 8-9/10",
            "{scanned_size}"
        );

        // A resume is safe only for the same open-file generation. Replace
        // it with a different inode of the same length, without rescanning.
        #[cfg(unix)]
        {
            let etag = full
                .maybe_header(header::ETAG)
                .context("missing file validator")?
                .to_str()?
                .to_owned();
            assert_eq!(
                tail.maybe_header(header::ETAG)
                    .context("missing range validator")?
                    .to_str()?,
                etag
            );
            let resume = || {
                server
                    .get(&playback_stream_path(file_id))
                    .add_header("Authorization", bearer(&access_token))
                    .add_header("Range", "bytes=7-9")
                    .add_header("If-Range", etag.clone())
            };
            let same = resume().await;
            same.assert_status(StatusCode::PARTIAL_CONTENT);
            assert_eq!(same.as_bytes().as_ref(), b"789");

            // A weak validator, a date (there is no Last-Modified), or an
            // ambiguous condition must never authorize splicing a range.
            for condition in [
                format!("W/{etag}"),
                "Wed, 21 Oct 2015 07:28:00 GMT".to_owned(),
                format!("{etag}, {etag}"),
            ] {
                let unconfirmed = server
                    .get(&playback_stream_path(file_id))
                    .add_header("Authorization", bearer(&access_token))
                    .add_header("Range", "bytes=7-9")
                    .add_header("If-Range", condition)
                    .await;
                unconfirmed.assert_status_ok();
                assert_eq!(unconfirmed.as_bytes().as_ref(), media_bytes);
            }

            let replacement = media_path.with_extension("new");
            tokio::fs::write(&replacement, b"abcdefghij").await?;
            tokio::fs::rename(replacement, &media_path).await?;
            let changed = resume().await;
            changed.assert_status_ok();
            assert!(changed.maybe_header(header::CONTENT_RANGE).is_none());
            assert_ne!(
                changed
                    .maybe_header(header::ETAG)
                    .context("missing replacement validator")?
                    .to_str()?,
                etag
            );
            assert_eq!(changed.as_bytes().as_ref(), b"abcdefghij");
            let unauthenticated = server
                .get(&playback_stream_path(file_id))
                .add_header("Range", "bytes=7-9")
                .add_header("If-Range", etag.clone())
                .await;
            unauthenticated.assert_status(StatusCode::UNAUTHORIZED);
            assert!(unauthenticated.maybe_header(header::ETAG).is_none());
        }
    }

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn device_bound_playback_tickets_coexist_with_full_device_session(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let username = "playback_device_ticket";
    seed_user_and_login(&server, &state, username).await?;
    let device_login = device_login_user(&server, username, false).await?;
    assert_eq!(device_login["scope"], "full");
    let access_token = device_login["access_token"]
        .as_str()
        .context("device login should return an access token")?
        .to_string();
    let device_session_id: Uuid =
        serde_json::from_value(device_login["device_session_id"].clone())?;

    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;

    let file_id = Uuid::new_v4();
    let media_path = tempdir.path().join("device-bound-ticket.mkv");
    let media_bytes = b"0123456789";
    tokio::fs::write(&media_path, media_bytes).await?;
    seed_media_file(
        &pool,
        library_id,
        Uuid::new_v4(),
        file_id,
        &media_path,
        true,
    )
    .await;

    let first_ticket = server
        .get(&playback_ticket_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    first_ticket.assert_status_ok();
    let first_ticket_body: serde_json::Value = first_ticket.json();
    let first_ticket_token = first_ticket_body["data"]["access_token"]
        .as_str()
        .context("ticket response should include a playback token")?
        .to_string();

    let current_user = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(&access_token))
        .await;
    current_user.assert_status_ok();

    let second_ticket = server
        .get(&playback_ticket_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    second_ticket.assert_status_ok();
    let second_ticket_body: serde_json::Value = second_ticket.json();
    let second_ticket_token = second_ticket_body["data"]["access_token"]
        .as_str()
        .context("second ticket response should include a playback token")?
        .to_string();

    let full_ticket_path =
        playback_stream_ticket_path(file_id, &first_ticket_token);
    let full_ticket_stream = server.get(&full_ticket_path).await;
    full_ticket_stream.assert_status_ok();
    assert_eq!(full_ticket_stream.as_bytes().as_ref(), media_bytes);
    assert_success_has_no_media_error(&full_ticket_stream);

    let ranged_ticket_path =
        playback_stream_ticket_path(file_id, &second_ticket_token);
    let ranged_ticket_stream = server
        .get(&ranged_ticket_path)
        .add_header("Range", "bytes=2-5")
        .await;
    ranged_ticket_stream.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranged_ticket_stream.as_bytes().as_ref(), b"2345");
    assert_success_has_no_media_error(&ranged_ticket_stream);

    let revoke = server
        .post(v1::auth::device::REVOKE)
        .add_header("Authorization", bearer(&access_token))
        .json(&json!({ "device_id": device_session_id }))
        .await;
    revoke.assert_status_ok();

    let revoked_ticket_stream = server.get(&full_ticket_path).await;
    revoked_ticket_stream.assert_status(StatusCode::UNAUTHORIZED);
    assert_not_media_response(&revoked_ticket_stream, media_bytes);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_stream_auth_rejects_missing_and_invalid_tokens_without_serving_media(
    pool: PgPool,
) -> Result<()> {
    let (server, _state, tempdir) = build_server(pool.clone()).await?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;

    let file_id = Uuid::new_v4();
    let media_path = tempdir.path().join("protected-media.mkv");
    let media_bytes = b"0123456789";
    tokio::fs::write(&media_path, media_bytes).await?;
    seed_media_file(
        &pool,
        library_id,
        Uuid::new_v4(),
        file_id,
        &media_path,
        true,
    )
    .await;

    let stream_path = playback_stream_path(file_id);
    let missing = server.get(&stream_path).await;
    missing.assert_status(StatusCode::UNAUTHORIZED);
    assert_not_media_response(&missing, media_bytes);

    let invalid_token = "invalid-stream-token-secret";
    let invalid_query_path =
        playback_stream_ticket_path(file_id, invalid_token);
    let invalid_query = server.get(&invalid_query_path).await;
    invalid_query.assert_status(StatusCode::UNAUTHORIZED);
    assert_not_media_response(&invalid_query, media_bytes);
    assert_response_does_not_expose_token(&invalid_query, invalid_token);

    let invalid_bearer = server
        .get(&stream_path)
        .add_header("Authorization", bearer(invalid_token))
        .await;
    invalid_bearer.assert_status(StatusCode::UNAUTHORIZED);
    assert_not_media_response(&invalid_bearer, media_bytes);
    assert_response_does_not_expose_token(&invalid_bearer, invalid_token);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_tickets_are_rejected_by_account_apis(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let access_token =
        seed_user_and_login(&server, &state, "playback_scope_account_guard")
            .await?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;

    let file_id = Uuid::new_v4();
    let media_path = tempdir.path().join("scope-guard.mkv");
    tokio::fs::write(&media_path, b"0123456789").await?;
    seed_media_file(
        &pool,
        library_id,
        Uuid::new_v4(),
        file_id,
        &media_path,
        true,
    )
    .await;

    let ticket = server
        .get(&playback_ticket_path(file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    ticket.assert_status_ok();
    let ticket_body: serde_json::Value = ticket.json();
    let ticket_token = ticket_body["data"]["access_token"]
        .as_str()
        .context("ticket response should include a playback token")?
        .to_string();

    let current_user = server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(&ticket_token))
        .await;
    current_user.assert_status(StatusCode::FORBIDDEN);
    assert_response_does_not_expose_token(&current_user, &ticket_token);

    let admin_users = server
        .get(v1::admin::USERS)
        .add_header("Authorization", bearer(&ticket_token))
        .await;
    admin_users.assert_status(StatusCode::FORBIDDEN);
    assert_response_does_not_expose_token(&admin_users, &ticket_token);

    let query_account_path = route_utils::with_query(
        v1::users::CURRENT,
        &[("access_token", &ticket_token)],
    );
    let query_account = server.get(&query_account_path).await;
    query_account.assert_status(StatusCode::UNAUTHORIZED);
    assert_response_does_not_expose_token(&query_account, &ticket_token);

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_availability_failures_return_typed_recovery_headers(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let access_token =
        seed_user_and_login(&server, &state, "playback_typed_errors").await?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;

    let missing_media_id = Uuid::new_v4();
    let missing_ticket = server
        .get(&playback_ticket_path(missing_media_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    missing_ticket.assert_status(StatusCode::NOT_FOUND);
    assert_eq!(media_error(&missing_ticket)?, "media-not-found");

    let unavailable_id = Uuid::new_v4();
    let unavailable_path = tempdir.path().join("unavailable.mkv");
    tokio::fs::write(&unavailable_path, b"0123456789").await?;
    seed_media_file(
        &pool,
        library_id,
        Uuid::new_v4(),
        unavailable_id,
        &unavailable_path,
        false,
    )
    .await;
    let unavailable_ticket = server
        .get(&playback_ticket_path(unavailable_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    unavailable_ticket.assert_status(StatusCode::GONE);
    assert_eq!(media_error(&unavailable_ticket)?, "media-unavailable");

    let missing_file_id = Uuid::new_v4();
    let missing_file_path = tempdir.path().join("missing-on-disk.mkv");
    seed_media_file(
        &pool,
        library_id,
        Uuid::new_v4(),
        missing_file_id,
        &missing_file_path,
        true,
    )
    .await;
    let missing_file_ticket = server
        .get(&playback_ticket_path(missing_file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    missing_file_ticket.assert_status(StatusCode::NOT_FOUND);
    assert_eq!(media_error(&missing_file_ticket)?, "file-missing");

    let missing_file_stream = server
        .get(&playback_stream_path(missing_file_id))
        .add_header("Authorization", bearer(&access_token))
        .await;
    missing_file_stream.assert_status(StatusCode::NOT_FOUND);
    assert_eq!(media_error(&missing_file_stream)?, "file-missing");

    Ok(())
}

#[derive(Clone, Copy)]
enum Revocation {
    Logout,
    LogoutEverywhere,
    RevokeDevice,
}

/// Exercise real same-origin auth/stream handlers and transactional repositories.
/// Synthetic bytes establish HTTP range/auth semantics, not decoder acceptance.
async fn ticket_ranges_survive_refresh_until_revocation(
    pool: PgPool,
    revocation: Revocation,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let username = "range_refresh_fixture";
    seed_user_and_login(&server, &state, username).await?;
    let login = device_login_user(&server, username, true).await?;
    assert_eq!(login["scope"], "full");
    let access = login["access_token"].as_str().context("access token")?;
    let refresh = login["refresh_token"].as_str().context("refresh token")?;
    let device_session_id: Uuid =
        serde_json::from_value(login["device_session_id"].clone())?;
    let library_id = Uuid::new_v4();
    seed_library(&pool, library_id).await;
    let file_id = Uuid::new_v4();
    let path = tempdir.path().join("refresh-range-synthetic.mkv");
    let bytes = b"0123456789";
    tokio::fs::write(&path, bytes).await?;
    seed_media_file(&pool, library_id, Uuid::new_v4(), file_id, &path, true)
        .await;

    let issued = server
        .get(&playback_ticket_path(file_id))
        .add_header("Authorization", bearer(access))
        .await;
    issued.assert_status_ok();
    let issued_body: serde_json::Value = issued.json();
    let ticket = extract_token_field(&issued_body, "access_token");
    let stream = playback_stream_ticket_path(file_id, ticket);
    let first = server.get(&stream).add_header("Range", "bytes=2-5").await;
    first.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(first.as_bytes().as_ref(), b"2345");

    let rotated = server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": refresh}))
        .await;
    rotated.assert_status_ok();
    let rotated_body: serde_json::Value = rotated.json();
    assert_eq!(rotated_body["data"]["scope"], "full");
    let new_access = extract_token_field(&rotated_body, "access_token");
    assert_ne!(access, new_access);
    server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(access))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(new_access))
        .await
        .assert_status_ok();

    // Use the very same playback credential for a new seek/range after rotation.
    let second = server.get(&stream).add_header("Range", "bytes=6-9").await;
    second.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(second.as_bytes().as_ref(), b"6789");
    assert_eq!(
        second
            .maybe_header(header::CONTENT_RANGE)
            .context("range header")?
            .to_str()?,
        "bytes 6-9/10"
    );
    assert_success_has_no_media_error(&second);

    let revoke = || {
        let request = match revocation {
            Revocation::Logout => server.post(v1::auth::LOGOUT),
            Revocation::LogoutEverywhere => {
                server.post("/api/v1/auth/logout-everywhere")
            }
            Revocation::RevokeDevice => server
                .post(v1::auth::device::REVOKE)
                .json(&json!({"device_id": device_session_id})),
        };
        request.add_header("Authorization", bearer(new_access))
    };

    // Ordinary logout ends this login without revoking device trust or
    // releasing account channel mode. Only the other paths fence it.
    if matches!(revocation, Revocation::Logout) {
        revoke().await.assert_status(StatusCode::NO_CONTENT);
    } else {
        let owner: Uuid = sqlx::query_scalar(
            "SELECT user_id FROM auth_device_sessions WHERE id=$1",
        )
        .bind(device_session_id)
        .fetch_one(&pool)
        .await?;
        // Force a genuine channel-release failure after auth revocation has begun:
        // exhausting the durable generation must roll back the entire transaction.
        sqlx::query("INSERT INTO channel_modes(owner_id,document) VALUES($1,$2)")
            .bind(owner).bind(json!({"revision":0,"generation":u64::MAX,"active_channel_id":null,"device_id":null}))
            .execute(&pool).await?;
        let failed = revoke().await;
        assert!(
            failed.status_code().is_server_error(),
            "expected transactional revocation failure, got {}",
            failed.status_code()
        );
        server
            .get(v1::users::CURRENT)
            .add_header("Authorization", bearer(new_access))
            .await
            .assert_status_ok();
        server
            .get(&stream)
            .add_header("Range", "bytes=0-1")
            .await
            .assert_status(StatusCode::PARTIAL_CONTENT);
        sqlx::query("UPDATE channel_modes SET document=$2 WHERE owner_id=$1")
            .bind(owner).bind(json!({"revision":0,"generation":0,"active_channel_id":null,"device_id":null}))
            .execute(&pool).await?;

        let expected = match revocation {
            Revocation::RevokeDevice => StatusCode::OK,
            _ => StatusCode::NO_CONTENT,
        };
        revoke().await.assert_status(expected);
        let fenced: serde_json::Value = sqlx::query_scalar(
            "SELECT document FROM channel_modes WHERE owner_id=$1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await?;
        assert_eq!(fenced["generation"], 1);
        assert_eq!(fenced["revision"], 1);
        assert!(fenced["active_channel_id"].is_null());
    }
    server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(new_access))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let rejected = server.get(&stream).add_header("Range", "bytes=0-1").await;
    rejected.assert_status(StatusCode::UNAUTHORIZED);
    assert_not_media_response(&rejected, bytes);
    assert_response_does_not_expose_token(&rejected, ticket);
    server.post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": extract_token_field(&rotated_body, "refresh_token")}))
        .await.assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_range_survives_full_refresh_then_logout_revokes_it(
    pool: PgPool,
) -> Result<()> {
    ticket_ranges_survive_refresh_until_revocation(pool, Revocation::Logout)
        .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_range_survives_full_refresh_then_logout_everywhere_revokes_it(
    pool: PgPool,
) -> Result<()> {
    ticket_ranges_survive_refresh_until_revocation(
        pool,
        Revocation::LogoutEverywhere,
    )
    .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playback_range_survives_full_refresh_then_device_revoke_rejects_it(
    pool: PgPool,
) -> Result<()> {
    ticket_ranges_survive_refresh_until_revocation(
        pool,
        Revocation::RevokeDevice,
    )
    .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn native_cookie_is_media_login_bound_and_revocable(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::users::auth::domain::value_objects::RevocationReason;
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let login = seed_user_and_login(&server, &state, "native_cookie").await?;
    let library = Uuid::new_v4();
    seed_library(&pool, library).await;
    let media = Uuid::new_v4();
    let other = Uuid::new_v4();
    for id in [media, other] {
        let path = tempdir.path().join(format!("{id}.mp4"));
        tokio::fs::write(&path, b"0123456789").await?;
        seed_media_file(&pool, library, Uuid::new_v4(), id, &path, true).await;
    }
    let ticket_path =
        format!("{}?transport=cookie_v1", playback_ticket_path(media));
    let issue = server
        .get(&ticket_path)
        .add_header("Authorization", bearer(&login))
        .await;
    issue.assert_status_ok();
    assert_eq!(issue.header(header::CACHE_CONTROL), "private, no-store");
    let body: serde_json::Value = issue.json();
    let token = extract_token_field(&body, "access_token");
    assert_eq!(body["data"]["transport"], "cookie_v1");
    assert_eq!(body["data"]["cookie_name"], "ferrex_playback_v1");
    assert!((1..=300).contains(&body["data"]["expires_in"].as_i64().unwrap()));
    let cookie = format!("ferrex_playback_v1={token}");
    let stream = playback_stream_path(media);
    let seek = server
        .get(&stream)
        .add_header("Cookie", &cookie)
        .add_header("Range", "bytes=2-5")
        .await;
    seek.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(seek.as_bytes().as_ref(), b"2345");
    for (target, credential) in [
        (playback_stream_path(other), cookie.clone()),
        (stream.clone(), format!("ferrex_playback_v1={login}")),
        (
            playback_stream_path(other),
            cookie.replace(&media.to_string(), &other.to_string()),
        ),
    ] {
        let denied = server.get(&target).add_header("Cookie", credential).await;
        denied.assert_status(StatusCode::UNAUTHORIZED);
        assert_response_does_not_expose_token(&denied, token);
    }
    // Switching transport cannot bypass the bound media restriction.
    server
        .get(&playback_stream_ticket_path(other, token))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get(&playback_stream_path(other))
        .add_header("Authorization", bearer(token))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get(v1::users::CURRENT)
        .add_header("Authorization", bearer(token))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    // A native credential cannot mint a replacement (requires a real login).
    server
        .get(&ticket_path)
        .add_header("Authorization", bearer(token))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    // The same auth gate protects every HLS request before session/asset lookup.
    for asset in ["index.m3u8", "video.m3u8", "init.mp4", "segment00001.m4s"] {
        let hls = format!(
            "{stream}?transcode_session={}&asset={asset}",
            Uuid::new_v4()
        );
        server
            .get(&hls)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
        // Missing, closed and differently owned conversion sessions have
        // the same recovery response. A missing part of a live session is 404.
        let ended = server.get(&hls).add_header("Cookie", &cookie).await;
        ended.assert_status(StatusCode::GONE);
        assert_eq!(media_error(&ended)?, "playback-ended");
        assert_response_does_not_expose_token(&ended, token);
    }
    let validated = state.auth_service().validate_session_token(token).await?;
    sqlx::query("UPDATE auth_sessions SET created_at = NOW() - interval '2 seconds', expires_at = NOW() - interval '1 second' WHERE id = $1")
        .bind(validated.session_id).execute(&pool).await?;
    #[cfg(unix)]
    {
        let tag = seek
            .maybe_header(header::ETAG)
            .context("missing seek validator")?;
        let denied = server
            .get(&stream)
            .add_header("Cookie", &cookie)
            .add_header("Range", "bytes=6-9")
            .add_header("If-Range", tag.to_str()?.to_owned())
            .await;
        denied.assert_status(StatusCode::UNAUTHORIZED);
        assert!(denied.maybe_header(header::ETAG).is_none());
        assert!(denied.maybe_header(header::CONTENT_RANGE).is_none());
    }
    server
        .get(&stream)
        .add_header("Cookie", &cookie)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let renewed = server
        .get(&ticket_path)
        .add_header("Authorization", bearer(&login))
        .await;
    renewed.assert_status_ok();
    let renewed_body: serde_json::Value = renewed.json();
    let renewed_cookie = format!(
        "ferrex_playback_v1={}",
        extract_token_field(&renewed_body, "access_token")
    );
    server
        .get(&stream)
        .add_header("Cookie", &renewed_cookie)
        .await
        .assert_status_ok();
    let parent = state.auth_service().validate_session_token(&login).await?;
    state
        .auth_service()
        .revoke_session_by_id(parent.session_id, RevocationReason::UserLogout)
        .await?;
    server
        .get(&stream)
        .add_header("Cookie", &renewed_cookie)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get(&ticket_path)
        .add_header("Authorization", bearer(&login))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

async fn password_login(
    server: &TestServer,
    username: &str,
) -> Result<(String, String)> {
    let login = server
        .post(v1::auth::LOGIN)
        .json(&json!({"username": username, "password": "Password#123"}))
        .await;
    login.assert_status_ok();
    let body: serde_json::Value = login.json();
    Ok((
        extract_token_field(&body, "access_token").to_owned(),
        extract_token_field(&body, "refresh_token").to_owned(),
    ))
}

fn native_ticket_path(media: Uuid) -> String {
    format!("{}?transport=cookie_v1", playback_ticket_path(media))
}

/// A native (`cookie_v1`) ticket: its credential and `expires_in`.
async fn native_ticket(
    server: &TestServer,
    media: Uuid,
    login: &str,
) -> Result<(String, i64)> {
    let response = server
        .get(&native_ticket_path(media))
        .add_header("Authorization", bearer(login))
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    Ok((
        extract_token_field(&body, "access_token").to_owned(),
        body["data"]["expires_in"].as_i64().context("expires_in")?,
    ))
}

/// Status of a ranged media request authorized only by the playback cookie.
async fn cookie_range_status(
    server: &TestServer,
    media: Uuid,
    credential: &str,
) -> StatusCode {
    server
        .get(&playback_stream_path(media))
        .add_header("Cookie", format!("ferrex_playback_v1={credential}"))
        .add_header("Range", "bytes=2-5")
        .await
        .status_code()
}

/// Renewal through the ticket endpoint keeps the cookie a player already holds
/// while its grant is live. Lapse, revocation, logout, login rotation, media
/// binding and the login requirement behave exactly as for a fresh credential.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn native_cookie_renews_in_place_and_never_revives(
    pool: PgPool,
) -> Result<()> {
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let username = "native_renewal";
    let login = seed_user_and_login(&server, &state, username).await?;
    let library = Uuid::new_v4();
    seed_library(&pool, library).await;
    let media = Uuid::new_v4();
    let other = Uuid::new_v4();
    for id in [media, other] {
        let path = tempdir.path().join(format!("{id}.mp4"));
        tokio::fs::write(&path, b"0123456789").await?;
        seed_media_file(&pool, library, Uuid::new_v4(), id, &path, true).await;
    }
    let grant_of = |credential: String| {
        let state = state.clone();
        async move {
            anyhow::Ok(
                state
                    .auth_service()
                    .validate_session_token(&credential)
                    .await?
                    .session_id,
            )
        }
    };
    let expires_at = |grant: Uuid| {
        let pool = pool.clone();
        async move {
            anyhow::Ok(
                sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
                    "SELECT expires_at FROM auth_sessions WHERE id = $1",
                )
                .bind(grant)
                .fetch_one(&pool)
                .await?,
            )
        }
    };

    let (first, _) = native_ticket(&server, media, &login).await?;
    assert_eq!(
        cookie_range_status(&server, media, &first).await,
        StatusCode::PARTIAL_CONTENT
    );
    let grant = grant_of(first.clone()).await?;

    // Near the end of its window, asking again renews the same grant: the
    // same value, a full new window.
    sqlx::query(
        "UPDATE auth_sessions SET created_at = NOW() - interval '299 seconds', \
         expires_at = NOW() + interval '1 second' WHERE id = $1",
    )
    .bind(grant)
    .execute(&pool)
    .await?;
    let (renewed, expires_in) = native_ticket(&server, media, &login).await?;
    assert_eq!(renewed, first, "a live grant is renewed in place");
    assert!((290..=300).contains(&expires_in), "{expires_in}");
    // The same cookie still serves after its pre-renewal expiry.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        cookie_range_status(&server, media, &first).await,
        StatusCode::PARTIAL_CONTENT
    );

    // Another media file, or another login of the same account, gets its own
    // grant and never extends this one.
    let before = expires_at(grant).await?;
    let (for_other, _) = native_ticket(&server, other, &login).await?;
    assert_ne!(for_other, first);
    assert_eq!(
        cookie_range_status(&server, other, &first).await,
        StatusCode::UNAUTHORIZED
    );
    let (second_login, second_refresh) =
        password_login(&server, username).await?;
    let (second, _) = native_ticket(&server, media, &second_login).await?;
    assert_ne!(second, first);
    assert_eq!(expires_at(grant).await?, before);
    // The credential is not a login and cannot renew itself.
    server
        .get(&native_ticket_path(media))
        .add_header("Authorization", bearer(&first))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert_eq!(expires_at(grant).await?, before);

    // Login rotation fails the old login's grant closed; the new login gets a
    // new grant with a new value.
    let rotated = server
        .post(v1::auth::REFRESH)
        .json(&json!({"refresh_token": second_refresh}))
        .await;
    rotated.assert_status_ok();
    let rotated_body: serde_json::Value = rotated.json();
    let rotated_login = extract_token_field(&rotated_body, "access_token");
    assert_eq!(
        cookie_range_status(&server, media, &second).await,
        StatusCode::UNAUTHORIZED
    );
    let (after_rotation, _) =
        native_ticket(&server, media, rotated_login).await?;
    assert_ne!(after_rotation, second);
    assert_eq!(
        cookie_range_status(&server, media, &after_rotation).await,
        StatusCode::PARTIAL_CONTENT
    );

    // A grant that is not renewed still dies at the end of its window, and
    // asking again never revives it: the next ticket is a new grant.
    sqlx::query(
        "UPDATE auth_sessions SET created_at = NOW() - interval '2 seconds', \
         expires_at = NOW() - interval '1 second' WHERE id = $1",
    )
    .bind(grant)
    .execute(&pool)
    .await?;
    assert_eq!(
        cookie_range_status(&server, media, &first).await,
        StatusCode::UNAUTHORIZED
    );
    let (fresh, _) = native_ticket(&server, media, &login).await?;
    assert_ne!(fresh, first);
    assert!(expires_at(grant).await? < chrono::Utc::now());
    assert_eq!(
        cookie_range_status(&server, media, &first).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        cookie_range_status(&server, media, &fresh).await,
        StatusCode::PARTIAL_CONTENT
    );

    // A revoked grant is never extended either.
    let fresh_grant = grant_of(fresh.clone()).await?;
    sqlx::query(
        "UPDATE auth_sessions SET revoked = TRUE, revoked_at = NOW() \
         WHERE id = $1",
    )
    .bind(fresh_grant)
    .execute(&pool)
    .await?;
    let (replacement, _) = native_ticket(&server, media, &login).await?;
    assert_ne!(replacement, fresh);
    assert_eq!(
        cookie_range_status(&server, media, &fresh).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        cookie_range_status(&server, media, &replacement).await,
        StatusCode::PARTIAL_CONTENT
    );

    // Logout stops both streaming and renewal.
    server
        .post(v1::auth::LOGOUT)
        .add_header("Authorization", bearer(&login))
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert_eq!(
        cookie_range_status(&server, media, &replacement).await,
        StatusCode::UNAUTHORIZED
    );
    server
        .get(&native_ticket_path(media))
        .add_header("Authorization", bearer(&login))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

/// Server/transport proof only. AVFoundation and physical-device acceptance are
/// separate: reqwest deliberately attaches the cookie on each child request.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "real TLS/QUIC and FFmpeg playback authentication acceptance"]
async fn native_cookie_hls_over_tls_and_direct_quic(
    pool: PgPool,
) -> Result<()> {
    use anyhow::ensure;
    use ferrex_server::infra::direct_connect::DirectListener;
    let (_, state, temp) = common::build_test_app_with_transport_security(
        pool.clone(),
        &NoopStartupHooks,
    )
    .await?
    .into_parts();
    let router =
        ferrex_server::infra::http_app::create_app(state.clone(), true);
    let setup = TestServer::new(router.clone())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, login) =
        common::create_test_account(&setup, &state, "cookie_hls").await?;
    let library = Uuid::new_v4();
    seed_library(&pool, library).await;
    let media = Uuid::new_v4();
    let source = temp.path().join("source.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=13",
            "-f",
            "lavfi",
            "-i",
            "sine=sample_rate=48000:duration=13",
            "-c:v",
            "libx264",
            "-g",
            "48",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()?;
    ensure!(made.status.success(), "fixture generation failed");
    seed_media_file(&pool, library, Uuid::new_v4(), media, &source, true).await;
    let server_id: Uuid = sqlx::query_scalar(
        "SELECT server_id FROM content_access_server WHERE singleton=true",
    )
    .fetch_one(&pool)
    .await?;
    let key = ferrex_server::infra::direct_identity::load_or_create(
        &temp.path().join("identity.json"),
        temp.path(),
        server_id,
    )?;
    let listener = DirectListener::bind(
        key,
        "127.0.0.1:0".parse()?,
        false,
        None,
        router.clone(),
        server_id,
    )
    .await?;
    let bridge = ferrex_connect::Bridge::start(listener.descriptor()).await?;
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let pem = cert.cert.pem();
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        pem.clone().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await?;
    let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let handle = axum_server::Handle::new();
    let serving = tokio::spawn(
        axum_server::from_tcp_rustls(socket, tls)?
            .handle(handle.clone())
            .serve(router.into_make_service()),
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes())?)
        .timeout(std::time::Duration::from_secs(90))
        .build()?;
    for origin in [
        format!("https://localhost:{}", address.port()),
        bridge.base_url().to_owned(),
    ] {
        let stream = format!("{origin}/api/v1/stream/{media}");
        // A player that reads streams but no MP4 file.
        let opened: serde_json::Value = client
            .post(format!("{stream}/playback"))
            .bearer_auth(&login)
            .json(&json!({"device": {
                "players": [{
                    "name": "player",
                    "containers": ["matroska"],
                    "video": [{"codec": "h264", "max_width": 1920, "max_height": 1080}],
                    "audio": [{"codec": "aac", "max_channels": 2}],
                    "stream": {"video": ["h264"], "audio": ["aac"]},
                }],
                "screen": {"width": 1920, "height": 1080},
                "audio_channels": 2,
            }}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let session = opened["data"]["session"]
            .as_str()
            .context("HLS session missing")?;
        let issued: serde_json::Value = client
            .get(format!("{stream}/ticket?transport=cookie_v1"))
            .bearer_auth(&login)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let token = extract_token_field(&issued, "access_token");
        let cookie = format!("ferrex_playback_v1={token}");
        let address = opened["data"]["stream"]
            .as_str()
            .context("HLS address missing")?;
        let master_url = reqwest::Url::parse(&format!("{stream}{address}"))?;
        let master = client
            .get(master_url.clone())
            .header("Cookie", &cookie)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        ensure!(
            !master.contains(token) && !master.contains(&login),
            "playlist must not embed credentials"
        );
        let child = master
            .lines()
            .find(|s| !s.starts_with('#') && !s.is_empty())
            .context("missing variant")?;
        let variant_url = master_url.join(child)?;
        let variant = client
            .get(variant_url.clone())
            .header("Cookie", &cookie)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let init = variant
            .lines()
            .find_map(|s| s.strip_prefix("#EXT-X-MAP:URI=\""))
            .context("missing init")?
            .trim_end_matches('"');
        let segments: Vec<_> = variant
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .collect();
        ensure!(
            segments.len() >= 2,
            "need forward and backward seek fragments"
        );
        for reference in
            [child, init, segments[segments.len() - 1], segments[0]]
        {
            let url = master_url.join(reference)?;
            assert_eq!(url.path(), master_url.path());
            assert_eq!(url.origin(), master_url.origin());
            assert_eq!(client.get(url.clone()).send().await?.status(), 401);
            let response = client
                .get(url.clone())
                .header("Cookie", &cookie)
                .send()
                .await?
                .error_for_status()?;
            assert_eq!(
                response.headers()["cache-control"],
                "private, no-store"
            );
            let bytes = response.bytes().await?;
            ensure!(bytes.len() > 4, "empty HLS asset");
            let seek = client
                .get(url)
                .header("Cookie", &cookie)
                .header("Range", "bytes=1-3")
                .send()
                .await?;
            assert_eq!(seek.status(), 206);
            assert_eq!(seek.bytes().await?.as_ref(), &bytes[1..4]);
        }
        assert_eq!(
            client
                .delete(format!("{stream}/playback/{session}"))
                .bearer_auth(&login)
                .send()
                .await?
                .status(),
            204
        );
        let ended = client
            .get(master_url)
            .header("Cookie", &cookie)
            .send()
            .await?;
        assert_eq!(ended.status(), 410);
        assert_eq!(ended.headers()["x-media-error"], "playback-ended");
    }
    bridge.close().await;
    handle.shutdown();
    serving.await??;
    listener.close().await;
    Ok(())
}
