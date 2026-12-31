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
        let path = format!("/api/v1/stream/{file}/playback");
        self.ask(who, Method::POST, &path, body).await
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
    for _ in 0..100 {
        if house.provider.running().0 == 0 {
            break;
        }
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(house.provider.running().0, 0);
    assert_eq!(house.origin().await?.streams_in_use, 0);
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
