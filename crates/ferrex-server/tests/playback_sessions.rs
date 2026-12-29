//! A film from the question of how to play it to its last piece, over HTTP
//! and with a real FFmpeg.

use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::{TestRequest, TestResponse, TestServer};
use ferrex_core::{
    api::{
        routes::{utils::replace_param, v1},
        types::playback::{PlaybackActivity, WatchingKey},
    },
    domain::users::user::User,
};
use ferrex_model::playback::{
    device::SubtitleFormat,
    plan::{Method, Playback, ReasonKind, SubtitleChoice, SubtitleDelivery},
};
use ferrex_server::infra::{
    app_state::AppState, playback::service, startup::NoopStartupHooks,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, path::Path, process::Command, sync::Arc};
use tempfile::TempDir;
use uuid::Uuid;

mod common;
#[cfg(target_os = "linux")]
#[path = "playback_sessions/markers.rs"]
mod markers;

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
        common::give_role(&self.state, user.id, "user").await?;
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

    async fn administrator(&self, pool: &PgPool) -> Result<(String, Uuid)> {
        let token = self.login("owner").await?;
        let id: Uuid =
            sqlx::query_scalar("SELECT id FROM users WHERE username = 'owner'")
                .fetch_one(pool)
                .await?;
        let rbac = &self.state.unit_of_work().rbac;
        let roles = rbac.get_all_roles().await?;
        let admin = roles.iter().find(|role| role.name == "admin").unwrap();
        rbac.assign_user_role(id, admin.id, id).await?;
        Ok((token, id))
    }

    async fn stop(&self, token: &str, key: &WatchingKey) -> TestResponse {
        self.http
            .post(v1::admin::playback::STOP)
            .add_header("Authorization", format!("Bearer {token}"))
            .json(key)
            .await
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

    async fn close(&self, token: &str, media: Uuid, playback: Uuid) {
        let path = v1::stream::PLAYBACK_ITEM;
        let path = replace_param(path, "{id}", media.to_string());
        let path = replace_param(&path, "{playback}", playback.to_string());
        let closed = self
            .http
            .delete(&path)
            .add_header("Authorization", format!("Bearer {token}"))
            .await;
        closed.assert_status(StatusCode::NO_CONTENT);
    }

    async fn activity(&self, token: &str) -> TestResponse {
        self.http
            .get(v1::admin::playback::ACTIVITY)
            .add_header("Authorization", format!("Bearer {token}"))
            .await
    }

    async fn limit(&self, token: &str, limits: &Value) -> TestResponse {
        self.http
            .put(v1::admin::playback::LIMITS)
            .add_header("Authorization", format!("Bearer {token}"))
            .json(limits)
            .await
    }
}

/// The picture is numbered and the sound is Dolby Digital 5.1. The same words
/// are in the film and in a file beside it.
fn film(path: &Path) {
    film_of(path, 20);
}

fn film_of(path: &Path, seconds: u32) {
    let picture = format!("testsrc2=s=640x360:r=24:d={seconds}");
    let sound = format!("sine=f=440:b=4:r=48000:d={seconds}");
    let words = path.with_extension("en & more.srt");
    std::fs::write(&words, WORDS).unwrap();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(["-f", "lavfi", "-i", &picture])
        .args(["-f", "lavfi", "-i", &sound, "-i"])
        .arg(&words)
        .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264"])
        .args(["-preset", "veryfast", "-g", "48", "-c:a", "ac3", "-ac", "6"])
        .args(["-c:s", "srt"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

const WORDS: &str = "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n";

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
        player["stream"] =
            json!({"video": ["h264"], "audio": [sound], "adaptive": true});
    }
    json!({"device": {
        "players": [player],
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
    }})
}

fn opened(response: &TestResponse) -> Playback {
    data(response)
}

fn data<T: DeserializeOwned>(response: &TestResponse) -> T {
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

    // Another choice replaces the stream. It is made twice, and the app never
    // hears of the first answer.
    request["replaces"] = json!(playback.session);
    let unheard = opened(&second.open(&token, media, &request).await);
    let next = opened(&second.open(&token, media, &request).await);
    for gone in [&main, &unheard.stream.unwrap()] {
        let refused = second.get(&token, media, gone).await;
        refused.assert_status(StatusCode::GONE);
        assert_eq!(media_error(&refused), "playback-ended");
    }

    // A stream that plays only ends when it is replaced or closed.
    let address = next.stream.unwrap();
    second.get(&token, media, &address).await.assert_status_ok();
    request["replaces"] = Value::Null;
    opened(&second.open(&token, media, &request).await);
    second.get(&token, media, &address).await.assert_status_ok();
    second.close(&token, media, next.session).await;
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
async fn text_subtitles_come_with_any_playback(pool: PgPool) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let token = server.login("viewer").await?;
    let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello\n";

    // Beside the original, in the form this player takes.
    let mut request = television("ac3", true);
    let player = &mut request["device"]["players"][0];
    player["subtitle_files"] = json!(["srt"]);
    let playback = opened(&server.open(&token, media, &request).await);
    assert_eq!(playback.method, Method::Original);
    let choices = playback.subtitles.iter().map(|one| one.choice.clone());
    assert_eq!(
        choices.collect::<Vec<_>>(),
        [
            SubtitleChoice::Track(2),
            SubtitleChoice::File("film.en & more.srt".into())
        ]
    );
    for one in &playback.subtitles {
        let SubtitleDelivery::File { address, format } = &one.delivery else {
            panic!("{one:?}");
        };
        assert_eq!(*format, SubtitleFormat::Srt);
        let file = server.get(&token, media, address).await;
        file.assert_status_ok();
        file.assert_text(WORDS);
        let kind = "application/x-subrip; charset=utf-8";
        file.assert_header("content-type", kind);
        let file = address.replace("format=srt", "format=webvtt");
        server.get(&token, media, &file).await.assert_text(vtt);
    }
    for missing in [
        "?subtitle=1&format=srt",
        "?subtitle=2&format=ass",
        "?subtitle=film.srt&format=srt",
        "?subtitle=..%2Ffilm.en%20%26%20more.srt&format=srt",
    ] {
        let missing = server.get(&token, media, missing).await;
        missing.assert_status(StatusCode::NOT_FOUND);
    }
    let anyone = replace_param(v1::stream::PLAY, "{id}", media.to_string());
    let refused = server.http.get(&format!("{anyone}?subtitle=2")).await;
    refused.assert_status(StatusCode::UNAUTHORIZED);

    // Inside a stream, where the player finds it by its name.
    let mut request = television("aac", true);
    request["device"]["players"][0]["stream"]["subtitles"] = json!(true);
    let playback = opened(&server.open(&token, media, &request).await);
    let SubtitleDelivery::Player { name: Some(name) } =
        &playback.subtitles[0].delivery
    else {
        panic!("{:?}", playback.subtitles);
    };
    let main = playback.stream.unwrap();
    let main = server.get(&token, media, &main).await.text();
    let entry = main.lines().find(|line| line.contains("TYPE=SUBTITLES"));
    let entry = entry.unwrap();
    assert!(entry.contains(&format!("NAME=\"{name}\"")), "{main}");
    let list = server.get(&token, media, &addresses(entry)[0]).await.text();
    let piece = server.get(&token, media, &addresses(&list)[0]).await;
    piece.assert_header("content-type", "text/vtt; charset=utf-8");
    assert!(piece.text().ends_with(&vtt["WEBVTT\n".len()..]));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_cannot_be_played_is_explained(pool: PgPool) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let token = server.login("viewer").await?;

    // A player that only opens files, and says that it lacks this sound. It
    // may be wrong.
    let mut request = television("aac", false);
    let playback = opened(&server.open(&token, media, &request).await);
    assert_eq!(playback.method, Method::Original);
    request["failed"] = json!([{"player": "player", "method": "original"}]);
    let refused = server.open(&token, media, &request).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(media_error(&refused), "unplayable");
    let body = refused.json::<Value>();
    assert_eq!(
        body["error"],
        "This device cannot play this video: the original did not play, \
         Dolby Digital 5.1 cannot be played here"
    );
    assert_eq!(body["data"]["reasons"][1]["kind"], "audio_codec");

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
    let reader =
        sqlx::query_scalar("SELECT id FROM users WHERE username = 'viewer'");
    let reader: Uuid = reader.fetch_one(&pool).await?;
    let coverage = async || {
        let access = &server.state.unit_of_work().content_access;
        let corpus = access.resolve_corpus(reader).await?;
        let (playbacks, device) = (server.state.playbacks(), devices[0].id);
        let coverage = playbacks.coverage(device, Default::default(), &corpus);
        anyhow::Ok(coverage.await?.unwrap())
    };
    let coverage_now = coverage().await?;
    let counted = (coverage_now.original, coverage_now.audio_converted);
    assert_eq!(counted, (0, 1));
    assert_eq!((coverage_now.unreadable, coverage_now.waiting), (0, 1));
    assert_eq!(
        coverage_now.reasons[0].detail.as_deref(),
        Some("Dolby Digital 5.1")
    );

    // Files nothing plays are named, but only to those who may see them.
    let helpless = television("aac", false);
    server
        .open(&token, damaged, &helpless)
        .await
        .assert_status_ok();
    let listed = coverage().await?;
    assert_eq!(listed.unplayable, 1);
    assert_eq!(listed.unplayable_files[0].filename, "film.mkv");
    sqlx::query(
        "UPDATE account_content_policies SET all_libraries = false \
         WHERE account_id = $1",
    )
    .bind(reader)
    .execute(&pool)
    .await?;
    let kept_back = coverage().await?;
    assert_eq!(kept_back.unplayable, 1);
    assert_eq!(kept_back.unplayable_files, []);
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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_owner_sees_who_watches_what_and_sets_limits(
    pool: PgPool,
) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let first = server(&pool).await?;
    let viewer = first.login("viewer").await?;
    let (owner, id) = first.administrator(&pool).await?;
    let refused = first.activity(&viewer).await;
    refused.assert_status(StatusCode::FORBIDDEN);
    let now: PlaybackActivity = data(&first.activity(&owner).await);
    assert_eq!((now.watching, now.conversions), (vec![], 0));

    // Whoever loads the original watches it, until the app says otherwise.
    let original = television("ac3", true);
    let playback = opened(&first.open(&viewer, media, &original).await);
    let part = first.get(&viewer, media, "?");
    let part = part.add_header("Range", "bytes=0-9").await;
    part.assert_status(StatusCode::PARTIAL_CONTENT);
    let now: PlaybackActivity = data(&first.activity(&owner).await);
    assert_eq!(now.watching.len(), 1);
    let one = &now.watching[0];
    assert_eq!((&*one.user, &*one.title), ("viewer", "film.mkv"));
    assert_eq!(one.device.as_deref(), Some("viewer's television"));
    assert_eq!((&*one.plays, &one.why), ("Original", &None));
    assert_eq!(one.duration.map(f64::round), Some(20.0));
    first.close(&viewer, media, playback.session).await;
    let now: PlaybackActivity = data(&first.activity(&owner).await);
    assert_eq!(now.watching, []);

    // A device that lacks the sound gets a stream.
    let stream = television("aac", true);
    let mut playback = opened(&first.open(&viewer, media, &stream).await);
    let now: PlaybackActivity = data(&first.activity(&owner).await);
    assert_eq!(now.watching.len(), 1);
    let one = &now.watching[0];
    assert_eq!((&*one.plays, one.converted), ("Sound converted", false));
    let why = "Dolby Digital 5.1 cannot be played there";
    assert_eq!(one.why.as_deref(), Some(why));

    // Whoever sees only a part of the library still looks after the server,
    // but does not learn what is watched from the rest.
    sqlx::query(
        "UPDATE account_content_policies SET all_libraries = false \
         WHERE account_id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await?;
    let now: PlaybackActivity = data(&first.activity(&owner).await);
    assert_eq!(now.watching, []);

    // Without converting it cannot play the film. What plays goes on.
    for wrong in [json!({"at_once": 0}), json!({"largest": "auto"})] {
        let refused = first.limit(&owner, &wrong).await;
        refused.assert_status(StatusCode::BAD_REQUEST);
    }
    let off = json!({"convert": false, "largest": "1080p"});
    first
        .limit(&viewer, &off)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let now: PlaybackActivity = data(&first.limit(&owner, &off).await);
    assert!(!now.limits.convert);
    let address = playback.stream.take().unwrap();
    first.get(&viewer, media, &address).await.assert_status_ok();
    // The next start finds the limits in the settings file.
    let second = server(&pool).await?;
    let home =
        |server: &Server| server.state.settings_store().home().to_owned();
    std::fs::create_dir_all(home(&second))?;
    std::fs::copy(
        home(&first).join("ferrex.toml"),
        home(&second).join("ferrex.toml"),
    )?;
    second.state.settings_store().refresh();
    ferrex_server::infra::settings::start(&second.state);
    let limits = second.state.playbacks().activity(id).await?.limits;
    assert_eq!(limits, now.limits);
    let mut again = stream.clone();
    again["replaces"] = json!(playback.session);
    let goes_on = opened(&second.open(&viewer, media, &again).await);
    assert!(goes_on.stream.is_some());
    let mut tried = stream;
    tried["failed"] = json!([{"player": "player", "method": "original"}]);
    let refused = second.open(&viewer, media, &tried).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused.json::<Value>()["error"],
        "This device cannot play this video: the original did not play, \
         Dolby Digital 5.1 cannot be played here, and the server does not \
         convert films"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_administrator_ends_what_someone_watches(
    pool: PgPool,
) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    film(&path);
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let (owner, _) = server.administrator(&pool).await?;
    let viewer = server.login("viewer").await?;
    let other = server.login("other").await?;
    let part = |token: String| {
        let part = server.get(&token, media, "?");
        async move { part.add_header("Range", "bytes=0-9").await }
    };
    let watching = async |name: &str| {
        let now: PlaybackActivity = data(&server.activity(&owner).await);
        let mut all = now.watching.into_iter();
        all.find(|one| one.user == name).and_then(|one| one.key)
    };

    // The original, which only its player keeps going.
    let original = television("ac3", true);
    opened(&server.open(&viewer, media, &original).await);
    part(viewer.clone())
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    part(other.clone())
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    let key = watching("viewer").await.expect("they watch");
    let refused = server.stop(&viewer, &key).await;
    refused.assert_status(StatusCode::FORBIDDEN);
    server.stop(&owner, &key).await.assert_status_ok();
    assert_eq!(watching("viewer").await, None);
    assert!(watching("other").await.is_some(), "nobody else is stopped");
    part(viewer.clone())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let refused = server.open(&viewer, media, &original).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let said = refused.json::<Value>()["error"].clone();
    assert!(said.as_str().unwrap().contains("administrator"), "{said}");
    let gone = server.stop(&owner, &key).await;
    gone.assert_status(StatusCode::NOT_FOUND);

    // A converted stream ends as well, and its converter with it.
    let stream = television("aac", true);
    let playback = opened(&server.open(&other, media, &stream).await);
    let address = playback.stream.unwrap();
    server.get(&other, media, &address).await.assert_status_ok();
    let key = watching("other").await.expect("they watch");
    server.stop(&owner, &key).await.assert_status_ok();
    let ended = server.get(&other, media, &address).await;
    assert!(ended.status_code().is_client_error());
    assert_eq!(watching("other").await, None);

    type Row = (String, Value);
    let recorded: Vec<Row> = sqlx::query_as(
        "SELECT summary, before FROM server_changes \
         WHERE action = 'playback.stop' ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    let stopped = |who: &str| {
        let summary = format!("Stopped what {who} was watching");
        let device = format!("{who}'s television");
        (summary, json!({"title": "film.mkv", "device": device}))
    };
    assert_eq!(recorded, [stopped("viewer"), stopped("other")]);

    // Before a server forgets everybody, it ends all of it at once.
    let [third, fourth] =
        [server.login("third").await?, server.login("fourth").await?];
    part(third.clone())
        .await
        .assert_status(StatusCode::PARTIAL_CONTENT);
    let playback = opened(&server.open(&fourth, media, &stream).await);
    let address = playback.stream.unwrap();
    server
        .get(&fourth, media, &address)
        .await
        .assert_status_ok();
    server.state.playbacks().stop_all().await?;
    let now: PlaybackActivity = data(&server.activity(&owner).await);
    assert_eq!(now.watching, []);
    part(third).await.assert_status(StatusCode::FORBIDDEN);
    let ended = server.get(&fourth, media, &address).await;
    assert!(ended.status_code().is_client_error());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_that_breaks_is_told_until_it_works_again(
    pool: PgPool,
) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    // The server makes the beginning as soon as a film is opened. The end of
    // one this long waits until somebody asks for it.
    film_of(&path, 120);
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let viewer = server.login("viewer").await?;
    let request = television("aac", true);
    let picture = async |main: &str| {
        let playlist = server.get(&viewer, media, main).await;
        playlist.assert_status_ok();
        let track = addresses(&playlist.text()).remove(1);
        let parts = server.get(&viewer, media, &track).await;
        parts.assert_status_ok();
        addresses(&parts.text())
    };

    // The share with the film goes while somebody watches it. Their player
    // gets nothing of the end, and opens the stream once more.
    let playback = opened(&server.open(&viewer, media, &request).await);
    let main = playback.stream.unwrap();
    let end = picture(&main).await.pop().unwrap();
    let away = films.path().join("away.mkv");
    std::fs::rename(&path, &away)?;
    for address in [&end, &main] {
        let failed = server.get(&viewer, media, address).await;
        assert!(failed.status_code().is_server_error(), "{}", failed.text());
    }
    let broken = server.state.playbacks().broken();
    let [one] = broken.as_slice() else {
        panic!("{broken:?}")
    };
    assert_eq!((one.file, one.user.as_str()), (media, "viewer"));
    assert!(!one.why.is_empty());

    std::fs::rename(&away, &path)?;
    let playback = opened(&server.open(&viewer, media, &request).await);
    let head = picture(&playback.stream.unwrap()).await.remove(0);
    server.get(&viewer, media, &head).await.assert_status_ok();
    assert!(server.state.playbacks().broken().is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_accounts_that_may_play_get_a_film(pool: PgPool) -> Result<()> {
    let films = tempfile::tempdir()?;
    let path = films.path().join("film.mkv");
    std::fs::write(&path, vec![7; 4096])?;
    let media = add_film(&pool, &path).await;
    let server = server(&pool).await?;
    let request = television("aac", true);
    let id = async |name: &str| -> Result<Uuid> {
        let id = sqlx::query_scalar("SELECT id FROM users WHERE username = $1");
        Ok(id.bind(name).fetch_one(&pool).await?)
    };
    let ticket = async |token: &str, options: &str| {
        let path = v1::stream::PLAYBACK_TICKET;
        let path = replace_param(path, "{id}", media.to_string());
        server
            .http
            .get(&format!("{path}{options}"))
            .add_header("Authorization", format!("Bearer {token}"))
            .await
    };
    let answers = async |token: &str| {
        [
            server.open(token, media, &request).await,
            ticket(token, "").await,
            ticket(token, "?transport=cookie_v1").await,
            server.get(token, media, "?").await,
        ]
    };
    let rbac = &server.state.unit_of_work().rbac;
    let roles = rbac.get_all_roles().await?;
    let role = |name: &str| roles.iter().find(|one| one.name == name).unwrap();

    let viewer = server.login("viewer").await?;
    let given = ticket(&viewer, "").await.json::<Value>();
    let given = given["data"]["access_token"].as_str().unwrap().to_owned();
    let viewer_id = id("viewer").await?;
    rbac.override_user_permission(
        viewer_id,
        "media:stream",
        false,
        viewer_id,
        None,
    )
    .await?;
    for refused in answers(&viewer).await {
        refused.assert_status(StatusCode::FORBIDDEN);
        assert_eq!(media_error(&refused), "playback-not-allowed");
    }
    // They can still look around, and a film that already plays goes on.
    let libraries = server
        .http
        .get(v1::libraries::COLLECTION)
        .add_header("Authorization", format!("Bearer {viewer}"))
        .await;
    libraries.assert_status_ok();
    server.get(&given, media, "?").await.assert_status_ok();

    // A guest may play, and so may an administrator whatever is denied them.
    let guest = server.login("guest").await?;
    let guest_id = id("guest").await?;
    rbac.assign_user_role(guest_id, role("guest").id, guest_id)
        .await?;
    rbac.remove_user_role(guest_id, role("user").id).await?;
    let owner = server.login("owner").await?;
    let owner_id = id("owner").await?;
    rbac.assign_user_role(owner_id, role("admin").id, owner_id)
        .await?;
    rbac.override_user_permission(
        owner_id,
        "media:stream",
        false,
        owner_id,
        None,
    )
    .await?;
    for token in [&guest, &owner] {
        for answer in answers(token).await {
            answer.assert_status_ok();
        }
    }
    // Without any role there is nothing left.
    rbac.remove_user_role(guest_id, role("guest").id).await?;
    for refused in answers(&guest).await {
        refused.assert_status(StatusCode::FORBIDDEN);
    }
    Ok(())
}
