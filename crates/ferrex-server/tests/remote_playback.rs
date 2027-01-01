//! Titles that a provider has play through this server, like its own.

use anyhow::{Context, Result};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::origins::{self, Origin};
use ferrex_core::{
    api::{routes::v1, types::plays_from::PlaysFrom},
    database::repositories::{origins::taken, title_sources},
};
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
        house.connect("Aunt Olive", &house.provider, streams).await;
        Ok(house)
    }

    async fn connect(
        &self,
        name: &str,
        provider: &Provider,
        streams: Option<u32>,
    ) {
        let wanted = json!({
            "kind": "xtream", "name": name, "user": USER,
            "address": provider.address, "password": PASSWORD,
            "stream_limit": streams,
        });
        let answer =
            self.ask(&self.ann, Method::POST, origins::ORIGINS, wanted);
        answer.await.assert_status_success();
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
        self.origin_called("Aunt Olive").await
    }

    async fn origin_called(&self, name: &str) -> Result<Origin> {
        let all =
            self.ask(&self.ann, Method::GET, origins::ORIGINS, json!(null));
        let mut all: Value = all.await.json();
        let all: Vec<Origin> = serde_json::from_value(all["data"].take())?;
        let mut all = all.into_iter();
        all.find(|one| one.name == name).context("no such origin")
    }

    /// A film in the library that only the provider has.
    async fn film(&self, key: u32, bytes: Vec<u8>) -> Result<Uuid> {
        let film = Uuid::now_v7();
        let file = self
            .file_at("Aunt Olive", &self.provider, film, key, bytes)
            .await?;
        self.title(film, file).await?;
        Ok(file)
    }

    async fn title(&self, film: Uuid, file: Uuid) -> Result<()> {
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
        Ok(())
    }

    /// A file of the film that a provider has.
    async fn file_at(
        &self,
        name: &str,
        provider: &Provider,
        film: Uuid,
        key: u32,
        bytes: Vec<u8>,
    ) -> Result<Uuid> {
        provider.media(key, bytes);
        provider.films(&[(key, "Heat (1995)", 1, Some(949))]);
        let origin = self.origin_called(name).await?.id;
        let stop = tokio_util::sync::CancellationToken::new();
        self.state.origins().refresh(origin, &stop);
        while self.state.origins().refreshing(origin).is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        let offer: Uuid = sqlx::query_scalar(
            "SELECT id FROM ferrex.origin_offers
             WHERE key = $1 AND origin_id = $2",
        )
        .bind(key.to_string())
        .bind(origin)
        .fetch_one(&self.pool)
        .await?;
        let offer = taken::offered(&self.pool, &[offer]).await?.remove(0);
        let (_, path) = taken::path_of(origin, "Heat", Some(1995), &offer);
        let file = Uuid::now_v7();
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
        Ok(file)
    }

    async fn account(&self, name: &str) -> Result<Uuid> {
        let id = sqlx::query_scalar(
            "SELECT id FROM ferrex.users WHERE username = $1",
        );
        Ok(id.bind(name).fetch_one(&self.pool).await?)
    }

    /// A file of this server for a title.
    async fn own_file(&self, title: Uuid, path: &str) -> Result<Uuid> {
        let file = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO ferrex.media_files (id, library_id, media_id,
                 media_type, file_path, filename, file_size)
             VALUES ($1, $2, $3, 'movie', $4, 'own.mkv', 1)",
        )
        .bind(file)
        .bind(self.library)
        .bind(title)
        .bind(path)
        .execute(&self.pool)
        .await?;
        Ok(file)
    }

    /// A series with these files as its episodes: its id, that of its only
    /// season, and those of the episodes.
    async fn series(&self, files: &[Uuid]) -> Result<(Uuid, Uuid, Vec<Uuid>)> {
        let (library, series, season) =
            (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO ferrex.libraries (id, name, library_type, paths)
             VALUES ($1, 'Series', 'tvshows', '{}')",
        )
        .bind(library)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "INSERT INTO ferrex.series (id, library_id, tmdb_id, title)
             VALUES ($1, $2, 70523, 'Dark')",
        )
        .bind(series)
        .bind(library)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "INSERT INTO ferrex.season_references
                 (id, series_id, library_id, season_number, tmdb_series_id)
             VALUES ($1, $2, $3, 1, 70523)",
        )
        .bind(season)
        .bind(series)
        .bind(library)
        .execute(&self.pool)
        .await?;
        let mut episodes = Vec::new();
        for (file, number) in files.iter().zip(1_i16..) {
            let episode = Uuid::now_v7();
            sqlx::query(
                "UPDATE ferrex.media_files SET media_type = 'episode',
                     media_id = $2, library_id = $3 WHERE id = $1",
            )
            .bind(file)
            .bind(episode)
            .bind(library)
            .execute(&self.pool)
            .await?;
            sqlx::query(
                "INSERT INTO ferrex.episode_references
                     (id, series_id, season_id, file_id, season_number,
                      episode_number, tmdb_series_id)
                 VALUES ($1, $2, $3, $4, 1, $5, 70523)",
            )
            .bind(episode)
            .bind(series)
            .bind(season)
            .bind(file)
            .bind(number)
            .execute(&self.pool)
            .await?;
            sqlx::query(
                "INSERT INTO ferrex.episode_file_memberships
                     (file_id, episode_id, position)
                 VALUES ($1, $2, 0) ON CONFLICT DO NOTHING",
            )
            .bind(file)
            .bind(episode)
            .execute(&self.pool)
            .await?;
            episodes.push(episode);
        }
        Ok((series, season, episodes))
    }

    /// What the page of a title says about its source, and whether nothing
    /// comes from there.
    async fn line(&self, who: &str, title: Uuid) -> (Option<String>, bool) {
        let path = v1::media::item::FROM.replace("{id}", &title.to_string());
        let answer = self.ask(who, Method::GET, &path, json!(null)).await;
        answer.assert_status_ok();
        let mut body: Value = answer.json();
        let line: PlaysFrom =
            serde_json::from_value(body["data"].take()).unwrap();
        (line.words, line.is_away)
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
        // Every app needs a ticket before it asks how to play.
        let ticket = format!("/api/v1/stream/{file}/ticket");
        let ticket = self.ask(who, Method::GET, &ticket, json!(null)).await;
        ticket.assert_status_ok();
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
    // Nothing is sent any more. Whoever has loaded that much still watches.
    house.rests().await;
    let origin = house.origin().await?;
    let now = origin.now.iter().map(|one| (&*one.name, &*one.title));
    assert_eq!(now.collect::<Vec<_>>(), [("ben", "Heat")]);
    assert_eq!(origin.streams_in_use, 1);
    Ok(())
}

/// A film with Dolby Digital and a line of subtitles, and nothing at its start
/// that tells where anything is.
fn made(path: &Path) -> Vec<u8> {
    made_of(path, 20, "640x360")
}

fn made_of(path: &Path, seconds: u32, size: &str) -> Vec<u8> {
    const WORDS: &str = "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n";
    let words = path.with_extension("srt");
    std::fs::write(&words, WORDS).unwrap();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi"])
        .args(["-i", &format!("testsrc2=s={size}:r=24:d={seconds}")])
        .args(["-f", "lavfi"])
        .args(["-i", &format!("sine=f=440:b=4:r=48000:d={seconds}"), "-i"])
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
    assert_eq!(house.origin().await?.trouble, None, "it still answers");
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
    // Administrators see who it is.
    let now = house.origin().await?.now;
    let watching = now.iter().map(|one| (&*one.name, &*one.title));
    assert_eq!(watching.collect::<Vec<_>>(), [("ben", "Heat")]);

    // Somebody else has to wait, and reads why.
    let refused = house.plan(&house.ann, file).await;
    assert_eq!(refused.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.header("x-media-error"), "source-busy");
    let words = refused.text();
    assert!(
        words.contains("Every stream that Aunt Olive allows"),
        "{words}"
    );
    // A player that is too late has its app ask again.
    let late = house.part(&house.ann, file, "bytes=0-").await?;
    assert_eq!(late.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&late), Some("internal"));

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

    // One that fails in the middle of a film is asked before the next answer,
    // so nobody is sent to it in vain.
    let part = house.part(&house.ben, file, "bytes=0-9").await?;
    assert_eq!(part.status(), StatusCode::SERVICE_UNAVAILABLE);
    let plan = house.plan(&house.ben, file).await;
    assert_eq!(plan.header("x-media-error"), "source-offline");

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
    assert_eq!(part.status(), StatusCode::SERVICE_UNAVAILABLE);
    let plan = house.plan(&house.ben, file).await;
    assert!(plan.text().contains("An administrator can look into it"));
    Ok(())
}

/// A viewer's app that plays anything.
fn app(pick: Option<Uuid>) -> Value {
    let mut asked = television("ac3");
    asked["pick"] = json!(pick);
    asked
}

fn sources(plan: &Value) -> Vec<(&str, bool, Option<&str>)> {
    let all = plan["sources"].as_array().into_iter().flatten();
    all.map(|one| {
        let name = one["name"].as_str().unwrap();
        (name, one["plays"] == true, one["trouble"].as_str())
    })
    .collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_equal_file_steps_in_and_a_different_one_asks(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, None).await?;
    let bob = Provider::start().await;
    house.connect("Uncle Bob", &bob, None).await;
    let films = tempfile::tempdir()?;
    // Running times differ by a share, so short films show it as well.
    let own_path = films.path().join("Heat (1995).mkv");
    let own_bytes = made(&own_path);
    let same = made_of(&films.path().join("same.mkv"), 20, "800x450");
    let longer = made_of(&films.path().join("longer.mkv"), 26, "640x360");
    let (film, own) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO ferrex.media_files (id, library_id, media_id, media_type,
             file_path, filename, file_size)
         VALUES ($1, $2, $3, 'movie', $4, 'Heat (1995).mkv', $5)",
    )
    .bind(own)
    .bind(house.library)
    .bind(film)
    .bind(own_path.to_str())
    .bind(own_bytes.len() as i64)
    .execute(&house.pool)
    .await?;
    house.title(film, own).await?;
    let olive = &house.provider;
    house
        .file_at("Aunt Olive", olive, film, 1, same.clone())
        .await?;
    let at_bob = house
        .file_at("Uncle Bob", &bob, film, 7, longer.clone())
        .await?;
    let open = async |pick| {
        let plan = house.plan_for(&house.ben, own, app(pick)).await;
        let status = plan.status_code();
        let plan: Value = plan.json();
        (status, plan)
    };
    let loads = async || -> Result<Vec<u8>> {
        let answer = house.part(&house.ben, own, "bytes=0-").await?;
        anyhow::ensure!(answer.status().is_success(), "{}", answer.status());
        Ok(answer.bytes().await?.to_vec())
    };

    // The file here plays, and the others can be picked.
    let (status, plan) = open(None).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let plan = &plan["data"];
    assert_eq!(
        sources(plan),
        [
            ("This server", true, None),
            ("Aunt Olive", false, None),
            ("Uncle Bob", false, None)
        ]
    );
    assert!(loads().await? == own_bytes);

    // Its disk goes. Olive's file has the same length, once somebody has
    // looked, and plays under the name that the app knows.
    std::fs::rename(&own_path, films.path().join("gone.mkv"))?;
    let answer = house.part(&house.ben, own, "bytes=0-").await?;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&answer), Some("internal"), "apps ask again after that");
    let (status, plan) = open(None).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let plan = &plan["data"];
    let source = json!({ "label": "Source", "value": "Aunt Olive" });
    let details = plan["details"].as_array().context("no details")?;
    assert_eq!(details.last(), Some(&source));
    assert_eq!(plan["note"], "Plays from Aunt Olive");
    assert_eq!(
        sources(plan)[0],
        ("This server", false, Some("Does not answer"))
    );
    assert!(loads().await? == same);

    // She does not answer either. What Bob has is longer, so that is a
    // question and not an answer.
    house.provider.go_down(true);
    house.rests().await;
    // Nobody asks her whether she is there before somebody loads the film.
    assert_eq!(open(None).await.0, StatusCode::OK);
    let broken = house.part(&house.ben, own, "bytes=0-").await?;
    assert_eq!(broken.status(), StatusCode::SERVICE_UNAVAILABLE);
    let (status, refused) = open(None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["data"]["offer"], json!(at_bob), "{refused}");
    let why = refused["error"].as_str().context("no words")?;
    assert!(why.contains("Uncle Bob has another cut"), "{why}");

    // Ben was in the middle of the usual cut, and now picks the longer one.
    let stopped = async |position: f32, duration: f32| {
        sqlx::query(
            "INSERT INTO ferrex.user_watch_progress (user_id, position,
                 duration, last_watched, updated_at, media_uuid, media_type)
             SELECT id, $1, $2, 1, 1, $3, 0 FROM ferrex.users
             WHERE username = 'ben'
             ON CONFLICT (user_id, media_uuid) DO UPDATE
             SET position = $1, duration = $2",
        )
        .bind(position)
        .bind(duration)
        .bind(film)
        .execute(&house.pool)
        .await
    };
    stopped(12.0, 20.0).await?;
    let (status, plan) = open(Some(at_bob)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["starts_at"], json!(0.0), "it is another cut");
    assert!(loads().await? == longer);
    stopped(3.0, 26.0).await?;

    // Another day everything is there again. The longer one still plays,
    // because Ben picked it, and goes on where he left it.
    house.provider.go_down(false);
    std::fs::rename(films.path().join("gone.mkv"), &own_path)?;
    let (_, plan) = open(None).await;
    let plan = &plan["data"];
    let plays = |plan: &Value| {
        let all = sources(plan).into_iter();
        let mut all = all.filter(|(_, plays, _)| *plays);
        all.next().map(|(name, ..)| name.to_owned())
    };
    assert_eq!(plays(plan).as_deref(), Some("Uncle Bob"));
    assert_eq!(plan["starts_at"], json!(null), "the app knows where");
    let cuts = plan["sources"].as_array().context("no sources")?;
    assert!(cuts.iter().all(|one| one["cut"].is_string()), "{plan}");

    // With others he sees what they see, from the place that they are at.
    let with_others = async || {
        let mut asked = app(Some(at_bob));
        asked["together"] = json!(true);
        let plan = house.plan_for(&house.ben, own, asked).await;
        let status = plan.status_code();
        (status, plan.json::<Value>())
    };
    let (status, plan) = with_others().await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let names = sources(&plan["data"]);
    assert_eq!(
        names,
        [("This server", true, None), ("Aunt Olive", false, None)]
    );
    assert_eq!(plan["data"]["starts_at"], json!(null));
    assert!(loads().await? == own_bytes);
    std::fs::rename(&own_path, films.path().join("gone.mkv"))?;
    let (_, plan) = with_others().await;
    assert_eq!(plays(&plan["data"]).as_deref(), Some("Aunt Olive"));
    assert!(loads().await? == same);
    house.provider.go_down(true);
    house.rests().await;
    assert_eq!(with_others().await.0, StatusCode::OK);
    let broken = house.part(&house.ben, own, "bytes=0-").await?;
    assert_eq!(broken.status(), StatusCode::SERVICE_UNAVAILABLE);
    let (status, refused) = with_others().await;
    assert!(!status.is_success(), "Bob has another cut: {refused}");
    assert!(refused["data"].get("offer").is_none(), "{refused}");
    house.provider.go_down(false);
    std::fs::rename(films.path().join("gone.mkv"), &own_path)?;
    // By himself he still has the cut that he picked.
    let (_, plan) = open(None).await;
    assert_eq!(plays(&plan["data"]).as_deref(), Some("Uncle Bob"));

    // Back in the usual cut, the place there is still known.
    let (_, plan) = open(Some(own)).await;
    assert_eq!(plays(&plan["data"]).as_deref(), Some("This server"));
    assert_eq!(plan["data"]["starts_at"], json!(12.0));
    assert!(loads().await? == own_bytes);

    // Ann has picked nothing, and nothing changed for her.
    let ann = house.plan_for(&house.ann, own, app(None)).await;
    let ann: Value = ann.json();
    assert_eq!(plays(&ann["data"]).as_deref(), Some("This server"));
    assert_eq!(ann["data"]["starts_at"], json!(null));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_source_can_be_kept_to_some_accounts(pool: PgPool) -> Result<()> {
    let house = House::new(pool, None).await?;
    let file = house.film(1, film(10_000)).await?;
    house.plan(&house.ben, file).await.assert_status_success();
    assert_eq!(house.origin().await?.viewers, None);
    let ann = house.account("ann").await?;
    let id = house.origin().await?.id.to_string();
    let path = origins::AUDIENCE.replace("{id}", &id);
    let keep = async |who: &str, viewers: Value| {
        let audience = json!({ "viewers": viewers });
        house.ask(who, Method::PUT, &path, audience).await
    };
    let refused = keep(&house.ben, json!([])).await;
    assert_eq!(refused.status_code(), StatusCode::FORBIDDEN);
    keep(&house.ann, json!([ann])).await.assert_status_success();
    assert_eq!(house.origin().await?.viewers, Some(vec![ann]));

    // Ben still sees the film, and reads why it does not play for him. His
    // player gets nothing either, however it asks.
    let plan = house.plan(&house.ben, file).await;
    assert_eq!(plan.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(plan.header("x-media-error"), "source-not-allowed");
    let words = plan.text();
    assert!(words.contains("may not watch from Aunt Olive"), "{words}");
    let asked = house.provider.opened().len();
    let part = house.part(&house.ben, file, "bytes=0-9").await?;
    assert_eq!(part.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(house.provider.opened().len(), asked, "nobody was bothered");
    house.plan(&house.ann, file).await.assert_status_success();
    let part = house.part(&house.ann, file, "bytes=0-9").await?;
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);

    keep(&house.ann, json!(null)).await.assert_status_success();
    house.plan(&house.ben, file).await.assert_status_success();
    Ok(())
}

/// What [`House::line`] says with these words.
fn says(words: &str) -> (Option<String>, bool) {
    (Some(words.to_owned()), false)
}

fn warns(words: &str) -> (Option<String>, bool) {
    (Some(words.to_owned()), true)
}

const NOTHING: (Option<String>, bool) = (None, false);

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_page_of_a_film_names_its_source(pool: PgPool) -> Result<()> {
    let house = House::new(pool, None).await?;
    let (ann, ben) = (&*house.ann, &*house.ben);
    let heat = Uuid::now_v7();
    let (olive, bytes) = (&house.provider, film(10_000));
    let hers = house.file_at("Aunt Olive", olive, heat, 1, bytes).await?;
    house.title(heat, hers).await?;
    let asked = olive.asked().len();
    assert_eq!(house.line(ben, heat).await, says("From Aunt Olive"));
    assert_eq!(olive.asked().len(), asked, "nobody asks her for that");
    assert_eq!(house.line(ben, Uuid::now_v7()).await, NOTHING);

    // Ben tries to watch it, and after that the page knows better.
    olive.go_down(true);
    house.plan(ben, hers).await;
    let silent = warns("Aunt Olive does not answer");
    assert_eq!(house.line(ben, heat).await, silent);
    olive.go_down(false);
    house.plan(ben, hers).await.assert_status_success();
    assert_eq!(house.line(ben, heat).await, says("From Aunt Olive"));

    let origin = house.origin().await?.id.to_string();
    let path = origins::AUDIENCE.replace("{id}", &origin);
    let kept = json!({ "viewers": [house.account("ann").await?] });
    let answer = house.ask(ann, Method::PUT, &path, kept).await;
    answer.assert_status_success();
    let not_his = warns("Aunt Olive is not for this account");
    assert_eq!(house.line(ben, heat).await, not_his);
    assert_eq!(house.line(ann, heat).await, says("From Aunt Olive"));
    let all = json!({ "viewers": null });
    let answer = house.ask(ann, Method::PUT, &path, all).await;
    answer.assert_status_success();

    let path = origins::SWITCH.replace("{id}", &origin);
    for (enabled, line) in [
        (false, warns("No access to Aunt Olive")),
        (true, says("From Aunt Olive")),
    ] {
        let switch = json!({ "enabled": enabled });
        let answer = house.ask(ann, Method::PUT, &path, switch).await;
        answer.assert_status_success();
        assert_eq!(house.line(ben, heat).await, line);
    }

    // A file of one's own plays first, unless somebody has picked another.
    let own = house.own_file(heat, "/films/Heat (1995).mkv").await?;
    sqlx::query("UPDATE ferrex.movie_references SET file_id = $1")
        .bind(own)
        .execute(&house.pool)
        .await?;
    assert_eq!(house.line(ben, heat).await, NOTHING);
    let id = house.account("ben").await?;
    title_sources::pick(&house.pool, id, heat, hers).await?;
    assert_eq!(house.line(ben, heat).await, says("From Aunt Olive"));
    assert_eq!(house.line(ann, heat).await, NOTHING);

    // Somebody who may not see the library hears nothing of it.
    sqlx::query(
        "UPDATE ferrex.account_content_policies SET all_libraries = false
         WHERE account_id = $1",
    )
    .bind(id)
    .execute(&house.pool)
    .await?;
    assert_eq!(house.line(ben, heat).await, NOTHING);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_page_of_a_series_says_who_has_its_episodes(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, None).await?;
    let ben = &*house.ben;
    let own = house.own_file(Uuid::now_v7(), "/series/Dark 1.mkv").await?;
    let hers = house
        .file_at("Aunt Olive", &house.provider, Uuid::now_v7(), 1, film(100))
        .await?;
    let (series, season, episodes) = house.series(&[own, hers]).await?;
    let some = says("Some episodes from Aunt Olive");
    assert_eq!(house.line(ben, series).await, some);
    assert_eq!(house.line(ben, season).await, some);
    assert_eq!(house.line(ben, episodes[0]).await, NOTHING);
    assert_eq!(house.line(ben, episodes[1]).await, says("From Aunt Olive"));

    // The disk of the other one is gone, and a scan has noticed that.
    sqlx::query(
        "UPDATE ferrex.media_files SET is_available = false WHERE id = $1",
    )
    .bind(own)
    .execute(&house.pool)
    .await?;
    assert_eq!(house.line(ben, series).await, says("From Aunt Olive"));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_broken_file_says_nothing_about_the_others(
    pool: PgPool,
) -> Result<()> {
    let house = House::new(pool, None).await?;
    let (ben, olive) = (&*house.ben, &house.provider);
    let heat = Uuid::now_v7();
    let mut files = Vec::new();
    for key in [1, 2] {
        let bytes = film(10_000);
        files.push(house.file_at("Aunt Olive", olive, heat, key, bytes).await?);
        olive.breaks_at(key);
    }
    house.title(heat, files[0]).await?;
    // She lists one at a time here, and has both.
    sqlx::query("UPDATE ferrex.origin_offers SET withdrawn_at = NULL")
        .execute(&house.pool)
        .await?;
    let breaks = async |file: Uuid| -> Result<()> {
        let part = house.part(ben, file, "bytes=0-9").await?;
        assert_eq!(part.status(), StatusCode::SERVICE_UNAVAILABLE);
        Ok(())
    };
    // Ben tries it again and again, and she still answers for her account.
    for _ in 0..3 {
        breaks(files[0]).await?;
        assert_eq!(house.origin().await?.trouble, None);
        assert_eq!(house.line(ben, heat).await, says("From Aunt Olive"));
    }
    // With the next one it is no longer a matter of the file.
    breaks(files[1]).await?;
    let silent = warns("Aunt Olive does not answer");
    assert_eq!(house.line(ben, heat).await, silent);
    Ok(())
}
