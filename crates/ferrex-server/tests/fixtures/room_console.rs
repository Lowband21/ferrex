//! Go through the actual signed-in detail, room and revocation routes.
//! The only substitute is the remote Music Assistant HTTP listener.
use super::{Console, common, console, data};
use anyhow::Result;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use ferrex_console::connections::{KEY, NewKey};
use ferrex_core::api::{
    routes::v1::catalog as route,
    types::catalog::{
        CatalogReply, Detail, ItemId, ItemRef, LibraryId, RoomAction,
        RoomRequest, VERSION, VERSION_HEADER,
    },
};
use ferrex_server::infra::startup::NoopStartupHooks;
use ferrex_settings::{Layer, Value as Setting, catalog::experimental};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::path::PathBuf;
use uuid::Uuid;

async fn detail(c: &Console, target: ItemRef) -> CatalogReply<Detail> {
    let reply = c
        .server
        .post(route::DETAIL)
        .add_header("authorization", &c.bearer)
        .add_header(VERSION_HEADER, VERSION)
        .json(&target)
        .await;
    reply.assert_status_ok();
    data(reply.json())
}

async fn control(c: &Console, request: &RoomRequest, status: StatusCode) {
    let reply = c
        .server
        .post(route::ROOM)
        .add_header("authorization", &c.bearer)
        .add_header(VERSION_HEADER, VERSION)
        .json(request)
        .await;
    reply.assert_status(status);
    if status == StatusCode::OK {
        let response: CatalogReply<Detail> = data(reply.json());
        assert_eq!(response.scope, request.expected);
        assert_eq!(response.value.summary.target, request.target);
        assert_eq!(response.value.media.unwrap().rooms.len(), 2);
    }
}

pub(super) async fn exercise(
    pool: PgPool,
    console: Console,
    media: PathBuf,
    mut settings: Layer,
    made: &NewKey,
    library: Uuid,
    song: &Value,
) -> Result<()> {
    let recording = ItemRef {
        library: LibraryId(library),
        item: ItemId(song["id"].as_str().unwrap().parse()?),
    };
    let album = ItemRef {
        item: ItemId(song["albumId"].as_str().unwrap().parse()?),
        ..recording
    };
    let before = detail(&console, recording).await;
    assert!(before.value.media.unwrap().rooms.is_empty());
    let folder = console.into_folder().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let token = Uuid::new_v4().to_string();
    let config = json!({
        "endpoint":format!("http://{}/api",listener.local_addr()?),
        "token":token,
        "provider":"opensubsonic_test",
        "key_id":made.id,
        "accounts":[before.scope.account_id],
        "queues":{"Desk":"test-queue-a","Kitchen":"test-queue-b"},
        "volume_players":{"Desk":"test-player"}
    });
    settings.set(
        experimental::MUSIC_ROOMS.setting(),
        Some(Setting::Text(config.to_string())),
    );
    let (tx, mut received) = tokio::sync::mpsc::unbounded_channel();
    let api = Router::new().route(
        "/api",
        post(
            move |headers: HeaderMap, Json(body): Json<Value>| async move {
                if headers.get("authorization").and_then(|h| h.to_str().ok())
                    != Some(format!("Bearer {token}").as_str())
                {
                    return StatusCode::UNAUTHORIZED;
                }
                tx.send(body).unwrap();
                StatusCode::NO_CONTENT
            },
        ),
    );
    let peer = tokio::spawn(async move { axum::serve(listener, api).await });
    let app = common::build_test_app_from_presets(
        pool.clone(),
        &NoopStartupHooks,
        media,
        settings,
        Some(folder),
    )
    .await?;
    let c = Console::start(&pool, app).await?;
    let track = detail(&c, recording).await;
    assert_eq!(track.scope.server_id, before.scope.server_id);
    let release = detail(&c, album).await;
    let rooms = track.value.media.unwrap().rooms;
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms, release.value.media.unwrap().rooms);
    let desk = &rooms[0];
    let kitchen = &rooms[1];
    assert!(desk.volume && !kitchen.volume);
    assert_eq!(desk.name, "Desk");
    assert_eq!(kitchen.name, "Kitchen");
    assert!(rooms.iter().all(|r| r.valid()));
    let other:(Uuid,Uuid)=sqlx::query_as(
        "SELECT library_id,item_id FROM catalog_media_notes WHERE library_id<>$1 AND notes->'music' IS NOT NULL LIMIT 1"
    ).bind(library).fetch_one(&pool).await?;
    let elsewhere = ItemRef {
        library: LibraryId(other.0),
        item: ItemId(other.1),
    };
    assert!(
        detail(&c, elsewhere)
            .await
            .value
            .media
            .unwrap()
            .rooms
            .is_empty()
    );

    let play = RoomRequest {
        expected: track.scope,
        target: album,
        room: desk.clone(),
        destination: None,
        action: RoomAction::Replace,
    };
    let mut stale = play.clone();
    stale.expected.policy_revision += 1;
    control(&c, &stale, StatusCode::CONFLICT).await;
    let mut forged = play.clone();
    forged.room.key = kitchen.key.clone();
    control(&c, &forged, StatusCode::CONFLICT).await;
    control(
        &c,
        &RoomRequest {
            target: elsewhere,
            ..play.clone()
        },
        StatusCode::NOT_FOUND,
    )
    .await;
    control(
        &c,
        &RoomRequest {
            action: RoomAction::Transfer,
            destination: Some(desk.clone()),
            ..play.clone()
        },
        StatusCode::CONFLICT,
    )
    .await;
    control(
        &c,
        &RoomRequest {
            room: kitchen.clone(),
            action: RoomAction::Louder,
            ..play.clone()
        },
        StatusCode::CONFLICT,
    )
    .await;
    assert!(received.try_recv().is_err());
    for (request, command, args) in [
        (
            play.clone(),
            "player_queues/play_media",
            json!({"queue_id":"test-queue-a","media":format!("opensubsonic_test://album/{}",album.item.0),"option":"replace"}),
        ),
        (
            RoomRequest {
                target: recording,
                action: RoomAction::Append,
                ..play.clone()
            },
            "player_queues/play_media",
            json!({"queue_id":"test-queue-a","media":format!("opensubsonic_test://track/{}",recording.item.0),"option":"add"}),
        ),
        (
            RoomRequest {
                action: RoomAction::Quieter,
                ..play.clone()
            },
            "players/cmd/volume_down",
            json!({"player_id":"test-player"}),
        ),
        (
            RoomRequest {
                action: RoomAction::Transfer,
                destination: Some(kitchen.clone()),
                ..play.clone()
            },
            "player_queues/transfer",
            json!({"source_queue_id":"test-queue-a","target_queue_id":"test-queue-b"}),
        ),
        (
            RoomRequest {
                room: kitchen.clone(),
                action: RoomAction::Pause,
                ..play.clone()
            },
            "player_queues/pause",
            json!({"queue_id":"test-queue-b"}),
        ),
    ] {
        control(&c, &request, StatusCode::OK).await;
        let msg = received.try_recv()?;
        assert!(msg["message_id"].as_str().unwrap().parse::<Uuid>().is_ok());
        assert_eq!(msg["command"], command);
        assert_eq!(msg["args"], args);
    }
    let revoked = c
        .server
        .delete(&KEY.replace("{id}", &made.id))
        .add_header("authorization", &c.bearer)
        .await;
    assert!(revoked.status_code().is_success());
    let after = detail(&c, recording).await;
    assert!(after.value.media.unwrap().rooms.is_empty());
    control(
        &c,
        &RoomRequest {
            expected: after.scope,
            ..play
        },
        StatusCode::NOT_FOUND,
    )
    .await;
    assert!(received.try_recv().is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_history")
            .fetch_one(&pool)
            .await?,
        0
    );
    peer.abort();
    let _ = peer.await;
    console::finish_server(c, pool).await
}
