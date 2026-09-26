use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::routes::v1;
use ferrex_core::api::types::channels::*;
use ferrex_core::types::{LibraryId, MediaID, MovieID};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::json;
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

mod common;
use common::build_test_app_with_hooks;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

fn data_field<'a>(body: &'a serde_json::Value, key: &str) -> &'a str {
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

async fn register_named_user(
    server: &TestServer,
    username: &str,
) -> Result<(Uuid, String)> {
    let response = server
        .post(v1::auth::REGISTER)
        .json(&json!({
            "username": username,
            "display_name": format!("{username} display"),
            "password": "Password#123"
        }))
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let user_id = Uuid::parse_str(data_field(&body, "user_id"))?;
    Ok((user_id, data_field(&body, "access_token").to_string()))
}

async fn seed_movie(
    pool: &PgPool,
    movie_id: Uuid,
    file_id: Uuid,
    tmdb_id: i64,
    title: &str,
    is_available: bool,
) -> Result<Uuid> {
    let library_id = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")?;

    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, library_type, paths)
        VALUES ($1, 'collection routes', 'movies', ARRAY['/tmp'])
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(library_id)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename,
            file_size, is_available, tombstone_reason
        ) VALUES ($1, $2, $3, 'movie', $4, $5, 123, $6, $7)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(movie_id)
    .bind(format!("/tmp/{file_id}.mkv"))
    .bind(format!("{file_id}.mkv"))
    .bind(is_available)
    .bind((!is_available).then_some("QA tombstone"))
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title, batch_id)
        VALUES ($1, $2, $3, $4, $5, 1)
        "#,
    )
    .bind(movie_id)
    .bind(library_id)
    .bind(file_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await?;

    Ok(movie_id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn channel_routes_require_auth_preserve_preview_and_do_not_start_on_read(
    pool: PgPool,
) -> Result<()> {
    let movie = Uuid::now_v7();
    seed_movie(
        &pool,
        movie,
        Uuid::now_v7(),
        884,
        "Canonical fixture title",
        true,
    )
    .await?;
    let (server, _state, _tempdir) = build_server(pool.clone()).await?;
    server
        .get("/api/v1/channels")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get("/api/v1/channel-mode")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let (owner, token) = register_named_user(&server, "channel_owner").await?;
    let (_, other) = register_named_user(&server, "channel_other").await?;
    let request = ChannelPreviewRequest {
        title: "Quiet channel".into(),
        library_id: LibraryId(Uuid::parse_str(
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        )?),
        additional_library_ids: Vec::new(),
        source: ChannelSource::Manual {
            media_ids: vec![MediaID::Movie(MovieID(movie))],
        },
        policy: Default::default(),
    };
    let response = server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(&token))
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let preview: ChannelPreview = serde_json::from_value(body["data"].clone())?;
    assert_eq!(preview.entries[0].title, "Canonical fixture title");
    let save = SaveChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(&other))
        .json(&save)
        .await
        .assert_status(StatusCode::CONFLICT);
    let response = server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(&token))
        .json(&save)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let definition: ChannelDefinition =
        serde_json::from_value(body["data"].clone())?;
    let retry = server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(&token))
        .json(&save)
        .await;
    retry.assert_status_ok();
    assert_eq!(retry.json::<serde_json::Value>(), body);
    server
        .get(&format!("/api/v1/channels/{}", definition.id))
        .add_header("authorization", bearer(&other))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    for _ in 0..2 {
        let response = server
            .get("/api/v1/channel-mode")
            .add_header("authorization", bearer(&token))
            .await;
        response.assert_status_ok();
        let body: serde_json::Value = response.json();
        let state: ChannelModeResponse =
            serde_json::from_value(body["data"].clone())?;
        assert!(state.mode.active_channel_id.is_none());
        assert!(state.mode.device_id.is_none());
        assert_eq!(state.sessions[0].status, ChannelSessionStatus::Paused);
    }
    // A register-only token cannot claim any client device by submitting a UUID.
    server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(&token))
        .json(&ChannelCommandRequest {
            command_id: Uuid::now_v7(),
            expected_mode_revision: 0,
            expected_session_revision: Some(0),
            expected_definition_revision: None,
            device_id: Uuid::now_v7(),
            command: ChannelCommand::Start {
                channel_id: definition.id,
            },
        })
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let watch: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_watch_progress WHERE user_id=$1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(watch, 0);
    let response = server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(&token))
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let stale: ChannelPreview = serde_json::from_value(body["data"].clone())?;
    sqlx::query("UPDATE channel_previews SET expires_at=now()-interval '1 second' WHERE id=$1").bind(stale.preview_id).execute(&pool).await?;
    server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(&token))
        .json(&SaveChannelRequest {
            preview_id: stale.preview_id,
            command_id: Uuid::now_v7(),
        })
        .await
        .assert_status(StatusCode::CONFLICT);
    Ok(())
}
