//! A film from the question of how to play it to its last piece, over HTTP
//! and with a real FFmpeg.

use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::{TestRequest, TestResponse, TestServer};
use ferrex_core::{
    api::routes::{utils::replace_param, v1},
    domain::users::user::User,
};
use ferrex_model::playback::plan::{Method, Playback, ReasonKind};
use ferrex_server::infra::{
    app_state::AppState, playback::service, startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, path::Path, process::Command, sync::Arc};
use tempfile::TempDir;
use uuid::Uuid;

mod common;

struct Server {
    http: TestServer,
    state: AppState,
    _files: TempDir,
}

/// A server on this database, as after a restart.
async fn server(pool: &PgPool) -> Result<Server> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _files) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let http = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(Server {
        http,
        state,
        _files,
    })
}

impl Server {
    async fn login(&self, name: &str) -> Result<String> {
        let user = User {
            id: Uuid::now_v7(),
            username: name.into(),
            display_name: name.into(),
            avatar_url: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        };
        let password =
            self.state.auth_crypto().hash_password("Password#123")?;
        let users = &self.state.unit_of_work().users;
        users.create_user_with_password(&user, &password).await?;
        let login = self
            .http
            .post(v1::auth::device::LOGIN)
            .json(&json!({
                "username": name,
                "password": "Password#123",
                "device_info": {
                    "device_id": Uuid::new_v4(),
                    "device_name": format!("{name}'s television"),
                    "platform": "android",
                    "app_version": "1.0.0",
                }
            }))
            .await;
        login.assert_status_ok();
        let token = &login.json::<Value>()["data"]["session_token"];
        Ok(token.as_str().unwrap().to_owned())
    }

    async fn open(
        &self,
        token: &str,
        media: Uuid,
        request: &Value,
    ) -> TestResponse {
        let path =
            replace_param(v1::stream::PLAYBACK, "{id}", media.to_string());
        self.http
            .post(&path)
            .add_header("Authorization", format!("Bearer {token}"))
            .json(request)
            .await
    }

    /// Follows an address the way a player does, relative to the film's own.
    fn get(&self, token: &str, media: Uuid, address: &str) -> TestRequest {
        assert!(address.starts_with('?'), "{address}");
        let path = replace_param(v1::stream::PLAY, "{id}", media.to_string());
        self.http
            .get(&format!("{path}{address}"))
            .add_header("Authorization", format!("Bearer {token}"))
    }
}

/// The picture is numbered and the sound is Dolby Digital 5.1.
fn film(path: &Path) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc2=s=640x360:r=24:d=20", "-f", "lavfi"])
        .args(["-i", "sine=f=440:b=4:r=48000:d=20", "-c:v", "libx264"])
        .args(["-preset", "veryfast", "-g", "48", "-c:a", "ac3", "-ac", "6"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

async fn add_film(pool: &PgPool, path: &Path) -> Uuid {
    let (library, id) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, $2, 'movies', ARRAY['/films'])")
        .bind(library)
        .bind(library.to_string())
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size)
         VALUES ($1, $2, $3, 'movie', $4, 'film.mkv', 1)",
    )
    .bind(id)
    .bind(library)
    .bind(Uuid::now_v7())
    .bind(path.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A television that plays H.264 with the sound it is given here.
fn television(sound: &str, stream: bool) -> Value {
    let mut player = json!({
        "name": "player",
        "containers": ["matroska", "mp4"],
        "video": [{"codec": "h264", "max_width": 1920, "max_height": 1080}],
        "audio": [{"codec": sound, "max_channels": 6}],
    });
    if stream {
        player["stream"] = json!({"video": ["h264"], "audio": [sound]});
    }
    json!({"device": {
        "players": [player],
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
    }})
}

fn opened(response: &TestResponse) -> Playback {
    response.assert_status_ok();
    serde_json::from_value(response.json::<Value>()["data"].clone()).unwrap()
}

/// Everything a playlist refers to.
fn addresses(playlist: &str) -> Vec<String> {
    let quoted = playlist.split("URI=\"").skip(1);
    let quoted = quoted.filter_map(|rest| rest.split('"').next());
    let lines = playlist.lines().filter(|line| line.starts_with('?'));
    quoted.chain(lines).map(str::to_owned).collect()
}

fn media_error(response: &TestResponse) -> String {
    let error = response.header("x-media-error");
    error.to_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_stream_is_delivered_and_outlives_the_server(
    pool: PgPool,
) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let first = server(&pool).await?;
    let token = first.login("viewer").await?;

    // Nothing is converted for a device that plays the film.
    let playback =
        opened(&first.open(&token, media, &television("ac3", true)).await);
    assert_eq!(playback.method, Method::Original);
    assert_eq!((playback.stream, playback.note), (None, None));
    assert_eq!(playback.source.unwrap().audio[0].channels, 6);

    // This one lacks the sound only, so the picture stays as it is.
    let mut request = television("aac", true);
    request["position"] = json!(9.0);
    let playback = opened(&first.open(&token, media, &request).await);
    assert_eq!(playback.method, Method::AudioConverted);
    assert_eq!(playback.reasons[0].kind, ReasonKind::AudioCodec);
    assert!(playback.video.as_ref().unwrap().original);
    let main = playback.stream.clone().unwrap();
    let playlist = first.get(&token, media, &main).await;
    playlist.assert_status_ok();
    playlist.assert_header("content-type", "application/vnd.apple.mpegurl");
    let tracks = addresses(&playlist.text());
    assert_eq!(tracks.len(), 2, "{}", playlist.text());

    let mut last_pieces = Vec::new();
    for (track, packets) in tracks.iter().zip([939, 480]) {
        let parts = addresses(&first.get(&token, media, track).await.text());
        let mut bytes = Vec::new();
        for part in &parts {
            let part = first.get(&token, media, part).await;
            part.assert_status_ok();
            part.assert_header("content-type", "video/mp4");
            bytes.extend_from_slice(part.as_bytes());
        }
        let whole = films.path().join("whole.mp4");
        std::fs::write(&whole, bytes)?;
        assert_eq!(count_packets(&whole), packets);
        last_pieces.push(parts.last().unwrap().clone());
    }
    let last = &last_pieces[1];
    let piece = first.get(&token, media, last).await;
    let part = first
        .get(&token, media, last)
        .add_header("Range", "bytes=0-7")
        .await;
    part.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.as_bytes()[..], piece.as_bytes()[..8]);
    // Some players always ask like this, and get it as it is made.
    let all = first
        .get(&token, media, last)
        .add_header("Range", "bytes=0-")
        .await;
    all.assert_status_ok();
    assert_eq!(all.as_bytes(), piece.as_bytes());
    let missing = main.replace("main.m3u8", "v0-999.m4s");
    let missing = first.get(&token, media, &missing).await;
    missing.assert_status(StatusCode::NOT_FOUND);

    // The server restarts. The player asks for its next piece as before.
    drop(first);
    let second = server(&pool).await?;
    // Half of a piece from before need not fit what is made now.
    let rest = second
        .get(&token, media, last)
        .add_header("Range", "bytes=100-")
        .await;
    rest.assert_status(StatusCode::RANGE_NOT_SATISFIABLE);
    let again = second.get(&token, media, last).await;
    again.assert_status_ok();
    assert_eq!(again.as_bytes(), piece.as_bytes());

    // Nobody else can fetch it, not even someone who may watch the film.
    let other = second.login("neighbour").await?;
    let refused = second.get(&other, media, last).await;
    refused.assert_status(StatusCode::GONE);

    // Another choice replaces the stream, and closing ends it.
    request["replaces"] = json!(playback.session);
    let next = opened(&second.open(&token, media, &request).await);
    let refused = second.get(&token, media, &main).await;
    refused.assert_status(StatusCode::GONE);
    assert_eq!(media_error(&refused), "playback-ended");
    let address = next.stream.unwrap();
    second.get(&token, media, &address).await.assert_status_ok();
    let item =
        replace_param(v1::stream::PLAYBACK_ITEM, "{id}", media.to_string());
    let item = replace_param(&item, "{playback}", next.session.to_string());
    let closed = second
        .http
        .delete(&item)
        .add_header("Authorization", format!("Bearer {token}"))
        .await;
    closed.assert_status(StatusCode::NO_CONTENT);
    let refused = second.get(&token, media, &address).await;
    refused.assert_status(StatusCode::GONE);
    Ok(())
}

fn count_packets(path: &Path) -> usize {
    let read = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=pts",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(read.stderr.is_empty(), "{read:?}");
    String::from_utf8(read.stdout).unwrap().lines().count()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_cannot_be_played_is_explained(pool: PgPool) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let token = server.login("viewer").await?;

    // A player that only opens files, and not with this sound.
    let refused = server.open(&token, media, &television("aac", false)).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(media_error(&refused), "unplayable");
    let body = refused.json::<Value>();
    assert_eq!(
        body["error"],
        "This device cannot play this video: Dolby Digital 5.1 cannot be played here"
    );
    assert_eq!(body["data"]["reasons"][0]["kind"], "audio_codec");

    // A file nothing is known about is worth a try, but only one.
    let damaged = films.path().join("damaged.mkv");
    std::fs::write(&damaged, vec![7; 4096])?;
    let damaged = add_film(&pool, &damaged).await;
    let mut request = television("aac", true);
    let playback = opened(&server.open(&token, damaged, &request).await);
    assert_eq!(playback.method, Method::Original);
    assert_eq!(playback.source, None);
    request["failed"] = json!([{"player": "player", "method": "original"}]);
    let refused = server.open(&token, damaged, &request).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    // The owner sees what this device makes of the library.
    let stop = tokio_util::sync::CancellationToken::new();
    let worker =
        service::spawn(Arc::clone(server.state.playbacks()), stop.clone());
    server
        .open(&token, media, &request)
        .await
        .assert_status_ok();
    let devices = server.state.playbacks().devices().await?;
    assert_eq!(devices.len(), 1);
    let coverage = server.state.playbacks().coverage(devices[0].id).await?;
    let coverage = coverage.unwrap();
    assert_eq!((coverage.original, coverage.audio_converted), (0, 1));
    assert_eq!((coverage.unreadable, coverage.waiting), (0, 1));
    assert_eq!(
        coverage.reasons[0].detail.as_deref(),
        Some("Dolby Digital 5.1")
    );
    let refused = server
        .http
        .get(v1::admin::playback::DEVICES)
        .add_header("Authorization", format!("Bearer {token}"))
        .await;
    refused.assert_status(StatusCode::FORBIDDEN);
    stop.cancel();
    worker.await?;
    Ok(())
}
