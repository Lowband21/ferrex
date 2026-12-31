//! Titles that a provider has play through this server, like its own.

use anyhow::{Context, Result};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::origins::{self, Origin};
use ferrex_core::database::repositories::origins::taken;
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use provider::{PASSWORD, Provider, USER};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

mod common;
#[path = "fixtures/provider.rs"]
mod provider;

struct House {
    server: TestServer,
    /// Where it is, for a player that reads as it likes.
    address: String,
    state: AppState,
    pool: PgPool,
    ann: String,
    ben: String,
    provider: Provider,
    library: Uuid,
    _dir: TempDir,
}

/// Bytes that are different everywhere.
fn film(length: usize) -> Vec<u8> {
    let mut last = 7_u32;
    let next = |_| {
        last = last.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (last >> 24) as u8
    };
    (0..length).map(next).collect()
}

impl House {
    async fn new(pool: PgPool, streams: Option<u32>) -> Result<Self> {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
        let app =
            common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
                .await?;
        let (router, state, dir) = app.into_parts();
        let router: Router<()> = router.with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        let service =
            router.into_make_service_with_connect_info::<SocketAddr>();
        let served = service.clone();
        tokio::spawn(async move { axum::serve(listener, served).await });
        let server = TestServer::builder()
            .http_transport()
            .build(service)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, ann) =
            common::create_test_account(&server, &state, "ann").await?;
        let rbac = &state.unit_of_work().rbac;
        let roles = rbac.get_all_roles().await?;
        let role = roles.iter().find(|role| role.name == "admin");
        rbac.assign_user_role(id, role.context("no role")?.id, id)
            .await?;
        let (_, ben) =
            common::create_test_account(&server, &state, "ben").await?;
        let provider = Provider::start().await;
        let library = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO ferrex.libraries (id, name, library_type, paths)
             VALUES ($1, 'Films', 'movies', '{}')",
        )
        .bind(library)
        .execute(&pool)
        .await?;
        let house = Self {
            server,
            address,
            state,
            pool,
            ann,
            ben,
            provider,
            library,
            _dir: dir,
        };
        let wanted = json!({
            "kind": "xtream", "name": "Aunt Olive", "user": USER,
            "address": house.provider.address, "password": PASSWORD,
            "stream_limit": streams,
        });
        let answer =
            house.ask(&house.ann, Method::POST, origins::ORIGINS, wanted);
        answer.await.assert_status_success();
        Ok(house)
    }

    async fn ask(
        &self,
        who: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResponse {
        self.server
            .method(method, path)
            .add_header("authorization", format!("Bearer {who}"))
            .json(&body)
            .await
    }

    async fn origin(&self) -> Result<Origin> {
        let all =
            self.ask(&self.ann, Method::GET, origins::ORIGINS, json!(null));
        let mut all: Value = all.await.json();
        Ok(serde_json::from_value(all["data"][0].take())?)
    }

    /// A film in the library that only the provider has.
    async fn film(&self, key: u32, bytes: Vec<u8>) -> Result<Uuid> {
        self.provider.media(key, bytes);
        self.provider.films(&[(key, "Heat (1995)", 1, Some(949))]);
        let origin = self.origin().await?.id;
        let stop = tokio_util::sync::CancellationToken::new();
        self.state.origins().refresh(origin, &stop);
        while self.state.origins().refreshing(origin).is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        let offer: Uuid = sqlx::query_scalar(
            "SELECT id FROM ferrex.origin_offers WHERE key = $1",
        )
        .bind(key.to_string())
        .fetch_one(&self.pool)
        .await?;
        let offer = taken::offered(&self.pool, &[offer]).await?.remove(0);
        let (_, path) = taken::path_of(origin, "Heat", Some(1995), &offer);
        let (film, file) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO ferrex.media_files (id, library_id, media_id,
                 media_type, file_path, filename, file_size)
             VALUES ($1, $2, $3, 'movie', $4, 'Heat.mkv', 0)",
        )
        .bind(file)
        .bind(self.library)
        .bind(film)
        .bind(path)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "INSERT INTO ferrex.movie_references
                 (id, library_id, file_id, tmdb_id, title, batch_id)
             VALUES ($1, $2, $3, 949, 'Heat', 1)",
        )
        .bind(film)
        .bind(self.library)
        .bind(file)
        .execute(&self.pool)
        .await?;
        Ok(file)
    }

    /// Asks how to play a file, as every app does.
    async fn plan(&self, who: &str, file: Uuid) -> TestResponse {
        let body = json!({ "device": {
            "players": [{ "name": "mpv" }],
            "screen": { "width": 1920, "height": 1080 },
            "audio_channels": 2,
        }});
        self.plan_for(who, file, body).await
    }

    async fn plan_for(
        &self,
        who: &str,
        file: Uuid,
        device: Value,
    ) -> TestResponse {
        let path = format!("/api/v1/stream/{file}/playback");
        self.ask(who, Method::POST, &path, device).await
    }

    /// Follows an address of a converted stream, relative to the film's own.
    async fn follow(
        &self,
        who: &str,
        file: Uuid,
        address: &str,
    ) -> TestResponse {
        let path = format!("/api/v1/stream/{file}{address}");
        self.ask(who, Method::GET, &path, json!(null)).await
    }

    /// Nobody reads from the provider any more.
    async fn rests(&self) {
        for _ in 0..200 {
            if self.provider.running().0 == 0 {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("the provider still sends something");
    }

    /// Asks for a part of a file, and reads nothing of the answer yet.
    async fn part(
        &self,
        who: &str,
        file: Uuid,
        range: &str,
    ) -> Result<reqwest::Response> {
        let address = format!("{}/api/v1/stream/{file}", self.address);
        let request = reqwest::Client::new()
            .get(address)
            .bearer_auth(who)
            .header("range", range);
        Ok(request.send().await?)
    }
}

fn code(answer: &reqwest::Response) -> Option<&str> {
    answer.headers().get("x-media-error")?.to_str().ok()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_plays_from_anywhere_and_says_where_it_is(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, None).await?;
    let bytes = film(300_000);
    let file = house.film(1, bytes.clone()).await?;

    let plan = house.plan(&house.ben, file).await;
    plan.assert_status_success();
    let shown = plan.text();
    let plan: Value = plan.json();
    assert_eq!(plan["data"]["method"], "original");
    let source = json!([{ "label": "Source", "value": "Aunt Olive" }]);
    assert_eq!(plan["data"]["details"], source);
    let host = house.provider.address.trim_start_matches("http://");
    for secret in [host, USER, PASSWORD] {
        assert!(!shown.contains(secret), "{shown}");
    }

    for (range, from, to) in [
        ("bytes=0-", 0, 299_999),
        ("bytes=1000-1999", 1000, 1999),
        ("bytes=299000-", 299_000, 299_999),
        ("bytes=-500", 299_500, 299_999),
        ("bytes=299990-400000", 299_990, 299_999),
    ] {
        let answer = house.part(&house.ben, file, range).await?;
        assert_eq!(answer.status(), StatusCode::PARTIAL_CONTENT, "{range}");
        let said = answer.headers()["content-range"].to_str()?.to_owned();
        assert_eq!(said, format!("bytes {from}-{to}/300000"));
        for (_, value) in answer.headers() {
            assert!(!value.to_str().unwrap_or_default().contains(host));
        }
        let got = answer.bytes().await?;
        assert!(got == bytes[from..=to], "other bytes for {range}");
    }
    let beyond = house.part(&house.ben, file, "bytes=300000-").await?;
    assert_eq!(beyond.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    // Nobody reads any more, so nothing of it is in use.
    house.rests().await;
    assert_eq!(house.origin().await?.streams_in_use, 0);
    Ok(())
}

/// A film with Dolby Digital and a line of subtitles, and nothing at its start
/// that tells where anything is.
fn made(path: &Path) -> Vec<u8> {
    const WORDS: &str = "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n";
    let words = path.with_extension("srt");
    std::fs::write(&words, WORDS).unwrap();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc2=s=640x360:r=24:d=20", "-f", "lavfi"])
        .args(["-i", "sine=f=440:b=4:r=48000:d=20", "-i"])
        .arg(&words)
        .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264"])
        .args(["-preset", "veryfast", "-g", "48", "-c:a", "ac3", "-ac", "6"])
        .args(["-c:s", "srt"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read(path).unwrap()
}

/// A television that plays the picture, and only this kind of sound.
fn television(sound: &str) -> Value {
    json!({ "device": {
        "players": [{
            "name": "player",
            "containers": ["matroska", "mp4"],
            "video": [
                { "codec": "h264", "max_width": 1920, "max_height": 1080 },
            ],
            "audio": [{ "codec": sound, "max_channels": 6 }],
            "subtitle_files": ["srt"],
            "stream": {
                "video": ["h264"], "audio": [sound], "adaptive": true,
                "subtitles": true,
            },
        }],
        "screen": { "width": 1920, "height": 1080 },
        "audio_channels": 2,
    }})
}

/// Everything a playlist refers to.
fn addresses(playlist: &str) -> Vec<String> {
    let quoted = playlist.split("URI=\"").skip(1);
    let quoted = quoted.filter_map(|rest| rest.split('"').next());
    let lines = playlist.lines().filter(|line| line.starts_with('?'));
    quoted.chain(lines).map(str::to_owned).collect()
}

fn packets(path: &Path) -> usize {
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
async fn what_a_device_lacks_is_converted_here(pool: PgPool) -> Result<()> {
    let house = House::new(pool, Some(1)).await?;
    let films = tempfile::tempdir()?;
    let bytes = made(&films.path().join("film.mkv"));
    let file = house.film(1, bytes).await?;

    // Somebody looks into it once, and then it plays as it is.
    let plan = house.plan_for(&house.ben, file, television("ac3")).await;
    let plan: Value = plan.json();
    let plan = &plan["data"];
    assert_eq!(plan["method"], "original", "{plan}");
    assert_eq!(plan["source"]["audio"][0]["channels"], 6);
    let details = plan["details"].as_array().context("no details")?;
    let source = json!({ "label": "Source", "value": "Aunt Olive" });
    assert_eq!(details.last(), Some(&source));
    // Its words would cost a whole film, so nobody is sent for them.
    assert!(
        !plan["subtitles"].to_string().contains("?subtitle="),
        "{plan}"
    );
    house.rests().await;
    let looked = house.provider.opened().len();
    house.plan_for(&house.ben, file, television("ac3")).await;
    assert_eq!(house.provider.opened().len(), looked);

    // This one lacks the sound. A break on the way changes nothing.
    house.provider.break_next(1, 200_000);
    let plan = house.plan_for(&house.ben, file, television("aac")).await;
    plan.assert_status_success();
    let plan: Value = plan.json();
    let plan = &plan["data"];
    assert_eq!(plan["method"], "audio_converted", "{plan}");
    let details = plan["details"].as_array().context("no details")?;
    assert_eq!(details.last(), Some(&source));
    let main = plan["stream"].as_str().context("no stream")?;
    let main = house.follow(&house.ben, file, main).await.text();
    let tracks = addresses(&main);
    assert_eq!(tracks.len(), 3, "{main}");
    let whole = films.path().join("whole.mp4");
    let mut found = Vec::new();
    for track in &tracks {
        let list = house.follow(&house.ben, file, track).await.text();
        let mut all = Vec::new();
        for part in addresses(&list) {
            let part = house.follow(&house.ben, file, &part).await;
            part.assert_status_success();
            all.extend_from_slice(part.as_bytes());
        }
        if all.starts_with(b"WEBVTT") {
            let words = String::from_utf8(all)?;
            assert!(words.contains("Hello"), "{words}");
            continue;
        }
        std::fs::write(&whole, all)?;
        found.push(packets(&whole));
    }
    found.sort_unstable();
    assert_eq!(found, [480, 939], "pictures and blocks of sound");
    assert_eq!(house.provider.running().1, 1, "never two at once");

    // Whoever has no luck with the provider hears it before anything plays.
    let playback = plan["session"].as_str().context("no session")?;
    let closed = format!("/api/v1/stream/{file}/playback/{playback}");
    let closed = house
        .ask(&house.ben, Method::DELETE, &closed, json!(null))
        .await;
    closed.assert_status_success();
    house.rests().await;
    house.provider.go_down(true);
    let began = Instant::now();
    let plan = house.plan_for(&house.ann, file, television("aac")).await;
    assert_eq!(plan.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(plan.header("x-media-error"), "source-offline");
    assert!(began.elapsed() < Duration::from_secs(20));
    let broken = house.state.playbacks().broken();
    assert!(
        broken.is_empty(),
        "nothing is wrong with the film: {broken:?}"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_break_on_the_way_goes_unnoticed(pool: PgPool) -> Result<()> {
    let house = House::new(pool, Some(1)).await?;
    let bytes = film(400_000);
    let file = house.film(1, bytes.clone()).await?;
    house.plan(&house.ben, file).await.assert_status_success();
    house.provider.break_next(2, 100_000);
    let answer = house.part(&house.ben, file, "bytes=50000-").await?;
    assert_eq!(answer.status(), StatusCode::PARTIAL_CONTENT);
    let got = answer.bytes().await?;
    assert!(got == bytes[50_000..], "{} bytes arrived", got.len());
    let opened = house.provider.opened();
    let ranges = opened.iter().rev().take(3).rev();
    let ranges: Vec<_> = ranges.map(|(_, range)| range.as_str()).collect();
    let expected = [
        "bytes=50000-399999",
        "bytes=150000-399999",
        "bytes=250000-399999",
    ];
    assert_eq!(ranges, expected);
    assert_eq!(house.provider.running().1, 1, "never two at once");

    // One that breaks again and again ends, and does not go on for ever.
    house.provider.break_next(50, 0);
    let answer = house.part(&house.ben, file, "bytes=0-").await?;
    let got = timeout(Duration::from_secs(20), answer.bytes()).await?;
    assert!(got.is_err());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nobody_takes_more_streams_than_the_provider_allows(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, Some(1)).await?;
    // More than all the buffers on the way hold.
    let bytes = film(40_000_000);
    let file = house.film(1, bytes.clone()).await?;
    house.plan(&house.ben, file).await.assert_status_success();
    let mut paused = house.part(&house.ben, file, "bytes=0-").await?;
    let first = paused.chunk().await?.context("nothing arrives")?;
    assert!(bytes.starts_with(&first));

    // Somebody else has to wait, and reads why.
    let refused = house.part(&house.ann, file, "bytes=0-").await?;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(code(&refused), Some("source-busy"));
    let words = refused.text().await?;
    assert!(
        words.contains("Every stream that Aunt Olive allows"),
        "{words}"
    );

    // The same player goes somewhere else in the film. Its old stream makes
    // room, although nobody has read it to the end.
    let jump = house.part(&house.ben, file, "bytes=30000000-30000999");
    let jump = timeout(Duration::from_secs(5), jump).await??;
    assert_eq!(jump.status(), StatusCode::PARTIAL_CONTENT);
    assert!(jump.bytes().await? == bytes[30_000_000..30_001_000]);
    assert_eq!(house.provider.running().1, 1, "never two at once");
    drop(paused);

    let mut now = house.part(&house.ann, file, "bytes=0-99").await?;
    for _ in 0..50 {
        if now.status() == StatusCode::PARTIAL_CONTENT {
            break;
        }
        sleep(Duration::from_millis(50)).await;
        now = house.part(&house.ann, file, "bytes=0-99").await?;
    }
    assert!(now.bytes().await? == bytes[..100]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn trouble_with_a_provider_is_told_and_stays_there(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, None).await?;
    let file = house.film(1, film(10_000)).await?;
    house.provider.go_down(true);
    let began = Instant::now();
    let plan = house.plan(&house.ben, file).await;
    assert_eq!(plan.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(plan.text().contains("Aunt Olive, which does not answer"));
    assert_eq!(plan.header("x-media-error"), "source-offline");
    assert!(began.elapsed() < Duration::from_secs(5));
    let trouble = house.origin().await?.trouble.context("nobody noted it")?;
    assert_eq!(trouble.code, "source-offline");

    // It is well again as soon as it answers.
    house.provider.go_down(false);
    house.plan(&house.ben, file).await.assert_status_success();
    let part = house.part(&house.ben, file, "bytes=0-9").await?;
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);

    // An administrator switches it off, and that counts at once.
    let id = house.origin().await?.id.to_string();
    let path = origins::SWITCH.replace("{id}", &id);
    let off = json!({ "enabled": false });
    let answer = house.ask(&house.ann, Method::PUT, &path, off).await;
    answer.assert_status_success();
    let part = house.part(&house.ben, file, "bytes=0-9").await?;
    assert_eq!(code(&part), Some("source-off"));
    let plan = house.plan(&house.ben, file).await;
    assert!(plan.text().contains("An administrator can look into it"));
    Ok(())
}
