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
    let directory = "/api/v1/channels/directory?version=1&personal_channels_version=1&collection_source_version=1";
    server
        .get(directory)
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
    let caps: serde_json::Value = server
        .get("/api/v1/channels/capabilities")
        .add_header("authorization", bearer(token))
        .await
        .json();
    assert_eq!(caps["data"]["directory_version"], 1);
    for invalid in [
        directory.replacen("version=1", "version=2", 1),
        directory.replace(
            "personal_channels_version=1",
            "personal_channels_version=2",
        ),
        directory.replace(
            "collection_source_version=1",
            "collection_source_version=2",
        ),
    ] {
        server
            .get(&invalid)
            .add_header("authorization", bearer(token))
            .await
            .assert_status(StatusCode::CONFLICT);
    }
    // A selected crop on an allowed image and an unknown override. Even
    // the directory's fast path must rederive sources and screen all IIDs.
    let selected = Uuid::now_v7();
    let unknown = Uuid::now_v7();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/fixture/guide.jpg',$2,'movie',100,150,0,0)")
        .bind(selected).bind(movie).execute(&pool).await?;
    let variant = |iid| json!({"iid":iid,"origin":"selected","crop":{"x":100,"y":50,"width":9800,"height":9900},"image_source":{"kind":"attached_blob"}});
    sqlx::query("UPDATE channels SET artwork=$1 WHERE id=$2 AND owner_id=$3")
        .bind(json!({"revision":3,"poster":variant(selected),"backdrop":variant(unknown)})).bind(definition.id).bind(owner).execute(&pool).await?;
    let response = server
        .get(&format!("/api/v1/artwork/channel/{}", definition.id))
        .add_header("authorization", bearer(token))
        .await;
    response.assert_status_ok();
    let standalone: ferrex_core::api::types::artwork::ArtworkPresentation =
        serde_json::from_value(
            response.json::<serde_json::Value>()["data"].clone(),
        )?;
    let poster = standalone.poster.as_ref().unwrap();
    assert_eq!((poster.iid, poster.crop.x), (selected, 100));
    assert_eq!(
        serde_json::to_value(poster.image_source)?["kind"],
        "catalog"
    );
    assert!(standalone.backdrop.is_none());
    for (account, count) in [(token, 1), (other, 0)] {
        let response = server
            .get(directory)
            .add_header("authorization", bearer(account))
            .await;
        response.assert_status_ok();
        let guide: ChannelDirectoryV1 = serde_json::from_value(
            response.json::<serde_json::Value>()["data"].clone(),
        )?;
        assert_eq!(guide.version, 1);
        assert_eq!(guide.entries.len(), count);
        if let Some(row) = guide.entries.first() {
            assert_eq!(row.id, definition.id);
            assert_eq!(row.count, definition.preview.entries.len());
            assert_eq!(row.kind, ChannelDirectoryKindV1::Finite);
            assert!(!row.selected);
            // Cover inclusion is best effort. Any supplied answer must
            // exactly match an independent, fully authorized read.
            if let Some(cover) = &row.artwork {
                assert_eq!(cover, &standalone);
            }
        }
    }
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
async fn channel_receipt_only_transport_is_strict_authenticated_and_never_submits_missing_commands(
    pool: PgPool,
) -> Result<()> {
    let movie = Uuid::now_v7();
    seed_movie(&pool, movie, Uuid::now_v7(), 99131, "Receipt fixture", true)
        .await?;
    let (server, state, _tempdir) = build_server(pool.clone()).await?;
    let account = authenticated_account(&pool, &state, "receipt_owner").await?;
    let other = authenticated_account(&pool, &state, "receipt_other").await?;
    let repo = ferrex_core::database::repositories::channels::PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            account.user_id,
            ChannelPreviewRequest {
                title: "Saved acknowledgement".into(),
                library_id: LibraryId(Uuid::parse_str(
                    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                )?),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![MediaID::Movie(MovieID(movie))],
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    let definition = repo
        .save_qualified(
            account.user_id,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    let request = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        device_id: account.client_device_id,
        expected_mode_revision: 0,
        expected_session_revision: Some(0),
        expected_definition_revision: Some(definition.revision),
        command: ChannelCommand::Start {
            channel_id: definition.id,
        },
    };
    let original = serde_json::to_value(&request)?;
    let query = "/api/v1/channel-mode/commands?personal_channels_version=1&collection_source_version=1&receipt_only_version=1";
    let facts_sql = "SELECT jsonb_build_object('channels',(SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM channels t WHERE owner_id=$1),'mode',(SELECT to_jsonb(t) FROM channel_modes t WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM channel_receipts t WHERE owner_id=$1),'watch_receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM watch_command_receipts t WHERE owner_id=$1),'viewings',(SELECT jsonb_agg(to_jsonb(t) ORDER BY viewing_id) FROM watch_viewings t WHERE owner_id=$1),'events',(SELECT jsonb_agg(to_jsonb(t) ORDER BY event_order) FROM watch_events t WHERE owner_id=$1),'global',(SELECT jsonb_agg(to_jsonb(t) ORDER BY canonical_media_key) FROM user_global_watch_state t WHERE owner_id=$1),'progress',(SELECT jsonb_agg(to_jsonb(t) ORDER BY media_uuid) FROM user_watch_progress t WHERE user_id=$1))";
    let before: serde_json::Value = sqlx::query_scalar(facts_sql)
        .bind(account.user_id)
        .fetch_one(&pool)
        .await?;
    server
        .post(query)
        .json(&original)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    for (path, status) in [
        (query.to_string(), StatusCode::NOT_FOUND),
        (
            query.replace("receipt_only_version=1", "receipt_only_version=2"),
            StatusCode::CONFLICT,
        ),
        (format!("{query}&unknown_field=1"), StatusCode::BAD_REQUEST),
        (
            "/api/v1/channel-mode/commands?receipt_only_version=1".into(),
            StatusCode::CONFLICT,
        ),
    ] {
        server
            .post(&path)
            .add_header("authorization", bearer(&account.token))
            .json(&original)
            .await
            .assert_status(status);
        let after: serde_json::Value = sqlx::query_scalar(facts_sql)
            .bind(account.user_id)
            .fetch_one(&pool)
            .await?;
        assert_eq!(after, before);
    }
    // This same original request is fresh and valid on normal submission:
    // the receipt-only missing case above therefore proves no reducer fallback.
    let started = server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(&account.token))
        .json(&original)
        .await;
    started.assert_status_ok();
    let started: ChannelCommandResponse = serde_json::from_value(
        started.json::<serde_json::Value>()["data"].clone(),
    )?;
    server
        .post("/api/v1/channel-mode/commands")
        .add_header("authorization", bearer(&account.token))
        .json(&ChannelCommandRequest {
            command_id: Uuid::now_v7(),
            device_id: account.client_device_id,
            expected_mode_revision: started.mode.revision,
            expected_session_revision: started
                .session
                .as_ref()
                .map(|s| s.revision),
            expected_definition_revision: None,
            command: ChannelCommand::Exit { observation: None },
        })
        .await
        .assert_status_ok();
    let before: serde_json::Value = sqlx::query_scalar(facts_sql)
        .bind(account.user_id)
        .fetch_one(&pool)
        .await?;
    let returned = server
        .post(query)
        .add_header("authorization", bearer(&account.token))
        .json(&original)
        .await;
    returned.assert_status_ok();
    let acknowledgement: NegotiatedChannelCommandResponse =
        serde_json::from_value(
            returned.json::<serde_json::Value>()["data"].clone(),
        )?;
    assert_eq!(acknowledgement.mode, started.mode);
    assert_eq!(acknowledgement.receipt.command_id, request.command_id);
    assert_eq!(acknowledgement.receipt.mode_revision, started.mode.revision);
    assert_eq!(
        acknowledgement.receipt.session_revision,
        started.session.as_ref().map(|s| s.revision)
    );
    assert!(
        acknowledgement.receipt.replayed
            && !acknowledgement.receipt.directive_current
    );
    assert!(
        acknowledgement.session.is_none()
            && acknowledgement.directive.is_none()
    );
    let after: serde_json::Value = sqlx::query_scalar(facts_sql)
        .bind(account.user_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(after, before);
    server
        .post(query)
        .add_header("authorization", bearer(&other.token))
        .json(&original)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post(query)
        .add_header("authorization", bearer(&account.device_less_token))
        .json(&original)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let mut wrong = original.clone();
    wrong["device_id"] = json!(Uuid::now_v7());
    server
        .post(query)
        .add_header("authorization", bearer(&account.token))
        .json(&wrong)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let after: serde_json::Value = sqlx::query_scalar(facts_sql)
        .bind(account.user_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(after, before);
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(account.user_id).execute(&pool).await?;
    server
        .post(query)
        .add_header("authorization", bearer(&account.token))
        .json(&original)
        .await
        .assert_status(StatusCode::CONFLICT);
    let after: serde_json::Value = sqlx::query_scalar(facts_sql)
        .bind(account.user_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(after, before);
    // The real implementation advertises the narrow signal; old/default
    // capability bytes omit it, so consumers cannot assume old-server support.
    assert!(
        serde_json::to_value(ChannelCapabilities::default())?
            .get("receipt_only_version")
            .is_none()
    );
    assert_eq!(
        serde_json::from_value::<ChannelCapabilities>(serde_json::to_value(
            ChannelCapabilities::default()
        )?)?
        .receipt_only_version,
        None
    );
    let cap = server
        .get("/api/v1/channels/capabilities")
        .add_header("authorization", bearer(&account.token))
        .await;
    cap.assert_status_ok();
    assert_eq!(
        cap.json::<serde_json::Value>()["data"]["receipt_only_version"],
        1
    );
    // An old strict query decoder rejects the new option, never normalizes it.
    let uri: axum::http::Uri = query.parse()?;
    assert!(
        axum::extract::Query::<ChannelNegotiation>::try_from_uri(&uri).is_err()
    );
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

async fn finite_review_fixture(
    pool: &PgPool,
) -> Result<(
    TestServer,
    AppState,
    TempDir,
    AccountFixture,
    ChannelDefinition,
)> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    let movie = Uuid::now_v7();
    seed_movie(
        pool,
        movie,
        Uuid::now_v7(),
        987_100,
        "Finite review fixture",
        true,
    )
    .await?;
    let (server, state, tempdir) = build_server(pool.clone()).await?;
    let account =
        authenticated_account(pool, &state, "finite_review_owner").await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            account.user_id,
            ChannelPreviewRequest {
                title: "Finite review".into(),
                library_id: LibraryId(Uuid::parse_str(
                    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                )?),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![MediaID::Movie(MovieID(movie))],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let saved = repo
        .save_qualified(
            account.user_id,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    Ok((server, state, tempdir, account, saved))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn finite_http_reads_retry_policy_conflicts_and_exhaust_as_rejected_503(
    pool: PgPool,
) -> Result<()> {
    use std::time::Duration;
    let (server, _state, _tempdir, account, saved) =
        finite_review_fixture(&pool).await?;
    let get_path =
        format!("/api/v1/channels/{}?collection_source_version=1", saved.id);
    let list_path = "/api/v1/channels?collection_source_version=1";
    let mut writer = pool.begin().await?;
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(account.user_id).execute(&mut *writer).await?;
    let release = async {
        tokio::time::timeout(Duration::from_secs(3),async {
            loop {
                let blocked:i64=sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%account_content_policies%' AND query LIKE '%FOR SHARE OF p,u,s%'").fetch_one(&pool).await.unwrap();
                if blocked>=2 {break;}
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        writer.commit().await?;
        Ok::<(), anyhow::Error>(())
    };
    let get = server
        .get(&get_path)
        .add_header("authorization", bearer(&account.token));
    let list = server
        .get(list_path)
        .add_header("authorization", bearer(&account.token));
    let (get, list, released) = tokio::join!(get, list, release);
    released?;
    get.assert_status_ok();
    list.assert_status_ok();
    let get: ChannelDefinition = serde_json::from_value(
        get.json::<serde_json::Value>()["data"].clone(),
    )?;
    let list: Vec<ChannelDefinition> = serde_json::from_value(
        list.json::<serde_json::Value>()["data"].clone(),
    )?;
    assert_eq!(get, saved);
    assert_eq!(list, vec![saved]);
    // PostgreSQL sequences survive rollback, exposing the exact attempt count.
    sqlx::query("CREATE SEQUENCE finite_read_retry_attempts")
        .execute(&pool)
        .await?;
    sqlx::query("CREATE OR REPLACE FUNCTION ferrex.content_account_can_read_channel_preview(p_account uuid,p_preview jsonb) RETURNS boolean LANGUAGE plpgsql AS $$ BEGIN PERFORM nextval('finite_read_retry_attempts'); RAISE EXCEPTION 'finite read serialization fixture' USING ERRCODE='40001'; END $$").execute(&pool).await?;
    let get = server
        .get(&get_path)
        .add_header("authorization", bearer(&account.token));
    let list = server
        .get(list_path)
        .add_header("authorization", bearer(&account.token));
    let (get, list) = tokio::join!(get, list);
    for response in [get, list] {
        response.assert_status(StatusCode::SERVICE_UNAVAILABLE);
        let value: serde_json::Value = response.json();
        assert_eq!(value["error"]["code"], "channel_retry");
        assert_eq!(value["error"]["delivery"], "rejected");
    }
    let attempts: i64 =
        sqlx::query_scalar("SELECT last_value FROM finite_read_retry_attempts")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        attempts, 6,
        "exactly three complete attempts for each finite read"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn finite_http_source_timeout_confirms_rollback_before_rejection(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    let (server, _state, _tempdir, account, saved) =
        finite_review_fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let mut draft = saved.preview.request.clone();
    draft.title = "Timeout candidate".into();
    let save_preview = repo.preview(account.user_id, draft.clone()).await?;
    let update_preview = repo.preview(account.user_id, draft).await?;
    sqlx::query("CREATE FUNCTION finite_source_timeout_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(10); RETURN NEW; END $$").execute(&pool).await?;
    sqlx::query("CREATE TRIGGER finite_source_timeout_fixture BEFORE INSERT OR UPDATE ON channels FOR EACH ROW EXECUTE FUNCTION finite_source_timeout_fixture()").execute(&pool).await?;
    let save = SaveChannelRequest {
        preview_id: save_preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    let update = UpdateChannelRequest {
        preview_id: update_preview.preview_id,
        command_id: Uuid::now_v7(),
        expected_revision: saved.revision,
    };
    let response = server
        .post("/api/v1/channels?collection_source_version=1")
        .add_header("authorization", bearer(&account.token))
        .json(&save)
        .await;
    response.assert_status(StatusCode::CONFLICT);
    let value: serde_json::Value = response.json();
    assert_eq!(value["error"]["code"], "channel_source_timeout");
    assert_eq!(value["error"]["delivery"], "rejected");
    // A rejected result must already have released its account writer fence.
    let mut unlocked = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='500ms'")
        .execute(&mut *unlocked)
        .await?;
    sqlx::query("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE").bind(account.user_id).fetch_one(&mut *unlocked).await?;
    unlocked.rollback().await?;
    let response = server
        .put(&format!(
            "/api/v1/channels/{}?collection_source_version=1",
            saved.id
        ))
        .add_header("authorization", bearer(&account.token))
        .json(&update)
        .await;
    response.assert_status(StatusCode::CONFLICT);
    let value: serde_json::Value = response.json();
    assert_eq!(value["error"]["code"], "channel_source_timeout");
    assert_eq!(value["error"]["delivery"], "rejected");
    let mut unlocked = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='500ms'")
        .execute(&mut *unlocked)
        .await?;
    sqlx::query("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE").bind(account.user_id).fetch_one(&mut *unlocked).await?;
    unlocked.rollback().await?;
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM channel_receipts WHERE owner_id=$1 AND command_id=ANY($2)").bind(account.user_id).bind(vec![save.command_id,update.command_id]).fetch_one(&pool).await?;
    assert_eq!(receipts, 0);
    let channels: i64 =
        sqlx::query_scalar("SELECT count(*) FROM channels WHERE owner_id=$1")
            .bind(account.user_id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(channels, 1);
    assert_eq!(
        repo.get_qualified(account.user_id, saved.id, Some(1))
            .await?,
        saved,
        "timed-out update leaves the accepted definition unchanged"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn channel_visibility_is_owner_only_and_readers_never_see_the_audience(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    use serde_json::Value;
    let movie =
        seed_movie(&pool, Uuid::now_v7(), Uuid::now_v7(), 879, "Movie", true)
            .await?;
    let (server, state, _temp) = build_server(pool.clone()).await?;
    let author = authenticated_account(&pool, &state, "publisher").await?;
    let viewer = authenticated_account(&pool, &state, "viewer").await?;
    let other = authenticated_account(&pool, &state, "other").await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            author.user_id,
            ChannelPreviewRequest {
                title: "Friday night".into(),
                library_id: LibraryId(Uuid::parse_str(
                    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                )?),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![MediaID::Movie(MovieID(movie))],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let channel = repo
        .save(
            author.user_id,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let item = format!("/api/v1/channels/{}", channel.id);
    let settings = format!("{item}/visibility");
    let get = |path: &str, who: &AccountFixture| {
        server
            .get(path)
            .add_header("authorization", bearer(&who.token))
    };
    let change = |who: &AccountFixture, value: Value| {
        server
            .put(&settings)
            .add_header("authorization", bearer(&who.token))
            .json(&value)
    };
    get(&settings, &viewer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let initial = get(&settings, &author).await.json::<Value>();
    assert_eq!(initial["data"]["visibility"], "private");
    assert_eq!(initial["data"]["channel_progress"], "shared");
    let selected = json!({"visibility":"shared","expected_revision":1,"shared_user_ids":[viewer.user_id]});
    change(&author, selected.clone())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let roles = state.unit_of_work().rbac.get_all_roles().await?;
    let role = roles.iter().find(|r| r.name == "admin").unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(author.user_id, role.id, author.user_id)
        .await?;
    change(&author, selected).await.assert_status_ok();
    let shared = get(&item, &viewer).await.json::<Value>();
    assert_eq!(
        shared["data"]["access"],
        json!({"is_owner":false,"visibility":"shared","channel_progress":"shared"})
    );
    let list=get("/api/v1/channels?personal_channels_version=1&collection_source_version=1",&viewer).await.json::<Value>();
    assert_eq!(
        list["data"][0]["definition"]["access"],
        shared["data"]["access"]
    );
    for path in [
        &settings,
        &item,
        &format!("{item}/session"),
        &format!("/api/v1/artwork/channel/{}", channel.id),
    ] {
        let result = get(path, &viewer).await;
        result.assert_status_ok();
        let body = result.json::<Value>().to_string();
        assert!(
            !body.contains("shared_user_ids")
                && !body.contains(&author.user_id.to_string())
        );
        get(path, &other).await.assert_status(StatusCode::NOT_FOUND);
    }
    let public = json!({"visibility":"public","expected_revision":2});
    change(&viewer, public.clone())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    change(&author, public).await.assert_status_ok();
    let public = get(&item, &other).await;
    public.assert_status_ok();
    assert_eq!(
        public.json::<Value>()["data"]["access"]["channel_progress"],
        "shared"
    );
    change(&author, json!({
        "visibility":"public","expected_revision":3,"channel_progress":"individual"
    })).await.assert_status_ok();
    // Older clients can edit the audience without changing who controls playback.
    change(&author, json!({
        "visibility":"shared","expected_revision":4,"shared_user_ids":[viewer.user_id]
    })).await.assert_status_ok();
    let individual = get(&item, &viewer).await.json::<Value>();
    assert_eq!(
        individual["data"]["access"]["channel_progress"],
        "individual"
    );
    get(&item, &other)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    change(
        &author,
        json!({"visibility":"private","expected_revision":5}),
    )
    .await
    .assert_status_ok();
    get(&item, &viewer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}
