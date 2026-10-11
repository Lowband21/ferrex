use anyhow::Result;
use axum::Router;
use axum::http::StatusCode;
use axum_test::TestServer;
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

struct AccountFixture {
    user_id: Uuid,
    token: String,
    client_device_id: Uuid,
    device_less_token: String,
}

async fn authenticated_account(
    pool: &PgPool,
    state: &AppState,
    username: &str,
) -> Result<AccountFixture> {
    let user_id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(user_id)
        .bind(username)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO user_credentials(user_id,password_hash) VALUES($1,$2)",
    )
    .bind(user_id)
    .bind(
        state
            .auth_crypto()
            .hash_password("isolated-channel-fixture-only")?,
    )
    .execute(pool)
    .await?;
    let device = Uuid::now_v7();
    let client_device_id = Uuid::now_v7();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Channel fixture','trusted',$2,now()+interval '1 day',$4)")
        .bind(device).bind(user_id).bind(device.simple().to_string().repeat(2)).bind(json!({"device_id":client_device_id})).execute(pool).await?;
    let token = Uuid::now_v7().to_string();
    let device_less_token = Uuid::now_v7().to_string();
    for (token, device_id) in
        [(&token, Some(device)), (&device_less_token, None)]
    {
        sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
            .bind(Uuid::now_v7()).bind(user_id).bind(device_id).bind(state.auth_crypto().hash_token(token)).execute(pool).await?;
    }
    Ok(AccountFixture {
        user_id,
        token,
        client_device_id,
        device_less_token,
    })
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
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    server
        .get("/api/v1/channels")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .get("/api/v1/channel-mode")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let account = authenticated_account(&pool, &state, "channel_owner").await?;
    let other_account =
        authenticated_account(&pool, &state, "channel_other").await?;
    let owner = account.user_id;
    let token = &account.token;
    let other = &other_account.token;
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
        .add_header("authorization", bearer(token))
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
        .add_header("authorization", bearer(other))
        .json(&save)
        .await
        .assert_status(StatusCode::CONFLICT);
    let response = server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(token))
        .json(&save)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let definition: ChannelDefinition =
        serde_json::from_value(body["data"].clone())?;
    let retry = server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(token))
        .json(&save)
        .await;
    retry.assert_status_ok();
    assert_eq!(retry.json::<serde_json::Value>(), body);
    server
        .get(&format!("/api/v1/channels/{}", definition.id))
        .add_header("authorization", bearer(other))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    for _ in 0..2 {
        let response = server
            .get("/api/v1/channel-mode")
            .add_header("authorization", bearer(token))
            .await;
        response.assert_status_ok();
        let body: serde_json::Value = response.json();
        let state: ChannelModeResponse =
            serde_json::from_value(body["data"].clone())?;
        assert!(state.mode.active_channel_id.is_none());
        assert!(state.mode.device_id.is_none());
        assert_eq!(state.sessions[0].status, ChannelSessionStatus::Paused);
    }
    // A full session without device registration cannot claim a client UUID.
    server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(&account.device_less_token))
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
        .add_header("authorization", bearer(token))
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let stale: ChannelPreview = serde_json::from_value(body["data"].clone())?;
    sqlx::query("UPDATE channel_previews SET expires_at=now()-interval '1 second' WHERE id=$1").bind(stale.preview_id).execute(&pool).await?;
    server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(token))
        .json(&SaveChannelRequest {
            preview_id: stale.preview_id,
            command_id: Uuid::now_v7(),
        })
        .await
        .assert_status(StatusCode::CONFLICT);
    let current = server
        .get("/api/v1/channel-mode")
        .add_header("authorization", bearer(token))
        .await;
    current.assert_status_ok();
    let current: ChannelModeResponse = serde_json::from_value(
        current.json::<serde_json::Value>()["data"].clone(),
    )?;
    let start = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: current.mode.revision,
        expected_session_revision: Some(current.sessions[0].revision),
        expected_definition_revision: None,
        device_id: account.client_device_id,
        command: ChannelCommand::Start {
            channel_id: definition.id,
        },
    };
    // A different authenticated device cannot impersonate the selected device.
    server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(other))
        .json(&start)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let started = server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(token))
        .json(&start)
        .await;
    started.assert_status_ok();
    let started_body: serde_json::Value = started.json();
    let started: ChannelCommandResponse =
        serde_json::from_value(started_body["data"].clone())?;
    assert_eq!(started.mode.active_channel_id, Some(definition.id));
    assert_eq!(started.mode.device_id, Some(account.client_device_id));
    assert_eq!(
        started.session.as_ref().unwrap().status,
        ChannelSessionStatus::Playing
    );
    let replay = server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(token))
        .json(&start)
        .await;
    replay.assert_status_ok();
    assert_eq!(replay.json::<serde_json::Value>(), started_body);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn collection_channel_http_negotiates_source_and_fences_disclosure(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::{ApiResponse, types::collections::*},
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::CollectionRepository,
        },
    };
    let id = Uuid::now_v7();
    seed_movie(
        &pool,
        id,
        Uuid::now_v7(),
        998,
        "Authorized collection movie",
        true,
    )
    .await?;
    let (server, state, _temp) = build_server(pool.clone()).await?;
    let account =
        authenticated_account(&pool, &state, "collection_channel_owner")
            .await?;
    let other =
        authenticated_account(&pool, &state, "collection_channel_other")
            .await?;
    let token = bearer(&account.token);
    let collections = PostgresCollectionRepository::new(pool.clone());
    let create: CreateCollectionRequest = serde_json::from_value(
        json!({"title":"Private collection source","owner":{"owner_type":"user","user_id":account.user_id}}),
    )?;
    let source = collections
        .create_collection(create)
        .await?
        .summary
        .identity
        .id;
    collections
        .manual_add_collection_items(
            source,
            ManualAddCollectionItemsRequest {
                items: vec![CollectionManualAddItem {
                    media_id: MediaID::Movie(MovieID(id)),
                    title_override: None,
                    position: None,
                }],
                expected_revision: None,
                duplicate_policy: None,
            },
            Some(account.user_id),
        )
        .await?;
    let request = CollectionChannelPreviewRequest {
        title: "Derived channel".into(),
        collection_id: source,
        policy: ChannelPolicy::default(),
    };
    let endpoint = "/api/v1/channels/collection-preview";
    server
        .post(endpoint)
        .json(&request)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(endpoint)
        .add_header("authorization", token.as_str())
        .json(&request)
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .post(&format!("{endpoint}?collection_source_version=2"))
        .add_header("authorization", token.as_str())
        .json(&request)
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .post(&format!("{endpoint}?collection_source_version=1"))
        .add_header("authorization", bearer(&other.token))
        .json(&request)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let capabilities = server
        .get("/api/v1/channels/capabilities")
        .add_header("authorization", token.as_str())
        .await
        .json::<ApiResponse<ChannelCapabilities>>()
        .data
        .unwrap();
    assert_eq!(capabilities.collection_source.unwrap().version, 1);
    let preview = server
        .post(&format!("{endpoint}?collection_source_version=1"))
        .add_header("authorization", token.as_str())
        .json(&request)
        .await;
    preview.assert_status_ok();
    let preview = preview.json::<ApiResponse<ChannelPreview>>().data.unwrap();
    assert_eq!(preview.entries[0].title, "Authorized collection movie");
    assert!(preview.collection_source.as_ref().unwrap().complete);
    let save = SaveChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    server
        .post("/api/v1/channels")
        .add_header("authorization", token.as_str())
        .json(&save)
        .await
        .assert_status(StatusCode::CONFLICT);
    let saved = server
        .post("/api/v1/channels?collection_source_version=1")
        .add_header("authorization", token.as_str())
        .json(&save)
        .await;
    saved.assert_status_ok();
    let saved = saved.json::<ApiResponse<ChannelDefinition>>().data.unwrap();
    server
        .get("/api/v1/channels")
        .add_header("authorization", token.as_str())
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .get(&format!("/api/v1/channels/{}", saved.id))
        .add_header("authorization", token.as_str())
        .await
        .assert_status(StatusCode::CONFLICT);
    let read = server
        .get(&format!(
            "/api/v1/channels/{}?collection_source_version=1",
            saved.id
        ))
        .add_header("authorization", token.as_str())
        .await;
    read.assert_status_ok();
    assert_eq!(
        read.json::<ApiResponse<ChannelDefinition>>()
            .data
            .unwrap()
            .preview
            .request
            .source,
        ChannelSource::Collection {
            collection_id: source
        }
    );
    // Changing source ownership cannot expose its new owner's metadata, and a
    // replay acknowledges the historical channel without resurrecting a source.
    sqlx::query("UPDATE collection_definitions SET owner_user_id=$2,title='FOREIGN SECRET',revision=revision+1 WHERE id=$1").bind(source.0).bind(other.user_id).execute(&pool).await?;
    let replay = server
        .post("/api/v1/channels?collection_source_version=1")
        .add_header("authorization", token.as_str())
        .json(&save)
        .await;
    replay.assert_status_ok();
    let value: serde_json::Value = replay.json();
    assert!(!value.to_string().contains("FOREIGN SECRET"));
    let replay: ApiResponse<ChannelDefinition> = serde_json::from_value(value)?;
    let replay = replay.data.unwrap();
    assert_eq!(replay.id, saved.id);
    assert_eq!(
        replay.collection_source_state,
        Some(CollectionSourceState::Unavailable)
    );
    let archived = server
        .post(&format!(
            "/api/v1/channels/{}/archive?collection_source_version=1",
            saved.id
        ))
        .add_header("authorization", token.as_str())
        .json(&ArchiveChannelRequest {
            expected_revision: saved.revision,
            archived: true,
        })
        .await;
    archived.assert_status_ok();
    let ack = archived
        .json::<ApiResponse<CollectionChannelArchiveReceipt>>()
        .data
        .unwrap();
    assert_eq!(ack.channel_id, saved.id);
    assert!(ack.archived);
    assert!(
        server
            .get("/api/v1/channel-mode")
            .add_header("authorization", token.as_str())
            .await
            .json::<ApiResponse<ChannelModeResponse>>()
            .data
            .unwrap()
            .mode
            .active_channel_id
            .is_none()
    );
    Ok(())
}
