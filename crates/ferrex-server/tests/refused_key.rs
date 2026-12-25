//! TMDB stops accepting the key, and somebody enters another one later.

use anyhow::{Result, ensure};
use fake::Fake;
use ferrex_console::{
    connections::{By, WantedTarget, Wish},
    health::{HEALTH, Health},
    libraries::Kind,
};
use ferrex_server::infra::{connections::notify::watch, needs};
use ferrex_settings::{catalog::metadata::TMDB_KEY, wire};
use scanned::Scanned;
use serde_json::json;
use sqlx::PgPool;
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/fake.rs"]
#[allow(dead_code)]
mod fake;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const ANOTHER_KEY: &str = "another-key-of-this-account";

impl Scanned {
    /// Somebody enters a key in the settings.
    async fn enter(&self, key: &str) -> Result<()> {
        let change = json!({"key": TMDB_KEY.name(), "value": key});
        let request = self.console.server.put(wire::SETTINGS);
        let request = request.json(&json!({"changes": [change]}));
        let bearer = &self.console.bearer;
        let answer = request.add_header("authorization", bearer).await;
        ensure!(answer.status_code().is_success(), "{}", answer.text());
        Ok(())
    }

    async fn needs(&self) -> Vec<String> {
        let health: Health = self.console.get(HEALTH).await;
        health.needs.into_iter().map(|need| need.key).collect()
    }

    /// Everything that has a title, by its number at TMDB.
    async fn titles(&self) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT tmdb_id FROM movie_metadata
             UNION ALL SELECT series_tmdb_id FROM episode_metadata ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await?)
    }
}

/// Tries for up to a minute.
macro_rules! until {
    ($holds:expr, $why:expr) => {{
        let mut tries = 0;
        while !$holds {
            tries += 1;
            ensure!(tries < 600, "{}", $why);
            sleep(Duration::from_millis(100)).await;
        }
    }};
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn no_answer_changes_nothing_about_a_refused_key(
    pool: PgPool,
) -> Result<()> {
    let scanned = Scanned::open(&pool, &[]).await?;
    scanned.enter(tmdb::KEY).await?;
    *scanned.tmdb.key.lock().unwrap() = ANOTHER_KEY;
    let state = &scanned.console.state;
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(state.clone(), stop.child_token()));
    let is_refused = async || {
        state.needs().look_again().await;
        scanned.needs().await.contains(&"metadata:refused".into())
    };
    assert!(is_refused().await);
    // Nothing answers there.
    state.metadata_provider().ask_at("http://127.0.0.1:1");
    assert!(is_refused().await, "that is no answer");
    scanned.enter("a-key-that-nobody-has-tried").await?;
    assert!(!is_refused().await, "it may be the right one");
    stop.cancel();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn everything_goes_on_by_itself_once_the_key_is_right(
    pool: PgPool,
) -> Result<()> {
    let mut scanned = Scanned::open(&pool, &[]).await?;
    scanned.enter(tmdb::KEY).await?;
    *scanned.tmdb.key.lock().unwrap() = ANOTHER_KEY;

    let films = [
        "Dune (1984)/film.mkv",
        "Rocky (1976)/film.mkv",
        "The Fall (2006)/film.mkv",
    ];
    let shows = [
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
    ];
    scanned.add(Kind::Films, &films).await?;
    scanned.add(Kind::Series, &shows).await?;
    scanned.rest().await?;
    assert!(scanned.titles().await?.is_empty());
    let codes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT code, count(*) FROM media_problems
         WHERE resolved_at IS NULL GROUP BY code ORDER BY code",
    )
    .fetch_all(&pool)
    .await?;
    let expected = [("provider_key_refused", 4), ("series_unresolved", 2)];
    let expected = expected.map(|(code, count)| (code.to_owned(), count));
    assert_eq!(codes, expected);
    let asked = scanned.tmdb.asked.lock().unwrap().clone();
    let of_files = asked.iter().filter(|one| !one.contains("/authentication"));
    let of_files: Vec<_> = of_files.collect();
    assert_eq!(of_files.len(), 1, "one file asks for all: {of_files:?}");

    let stop = CancellationToken::new();
    let state = &scanned.console.state;
    tokio::spawn(needs::watch(state.clone(), stop.child_token()));
    until!(
        scanned.needs().await.contains(&"metadata:refused".into()),
        "nobody is told"
    );
    let phone = Fake::saying(204, "").await;
    state.connections().add_target(WantedTarget {
        name: "Phone".into(),
        by: By::Webhook,
        address: phone.address.clone(),
        wants: vec![Wish::Needs],
        ..WantedTarget::default()
    })?;
    tokio::spawn(watch::watch(state.clone(), stop.child_token()));
    until!(
        phone
            .asked()
            .iter()
            .any(|one| one.body["about"] == "metadata:refused"),
        "nobody hears of it who is not looking"
    );

    // Nobody starts a scan after this.
    scanned.enter(ANOTHER_KEY).await?;
    let all = [841, 1366, 14784, 91974, 91974];
    until!(scanned.titles().await? == all, "something is missing");
    scanned.rest().await?;
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM media_problems
         WHERE resolved_at IS NULL AND kind <> 'artwork'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(open, 0);
    let needs = scanned.needs().await;
    assert!(!needs.contains(&"metadata:refused".into()), "{needs:?}");
    stop.cancel();
    Ok(())
}
