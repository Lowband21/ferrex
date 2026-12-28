//! Trailers come with their films and series. None of them becomes a film, and
//! no film plays its trailer.

use anyhow::{Context, Result, bail};
use ferrex_console::{
    libraries::Kind,
    review::{
        CASE, Case, DECIDE, Decided, Decision, Group, Item, REVIEW, Review,
        Verdict,
    },
};
use ferrex_core::api::{
    routes::v1::media::item::TRAILERS, types::trailers::Trailer,
};
use ferrex_server::infra::{matches, playback::inspector};
use scanned::{Scanned, film};
use serde_json::json;
use sqlx::PgPool;
use std::{fs, path::Path, sync::Arc, time::Duration};
use tokio::time::sleep;
use tokio_util::sync::{CancellationToken, DropGuard};
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const DUNE: i64 = 438631;
const THE_FALL: i64 = 621191;
const ROCKY: i64 = 1366;
const LANTERN_STREET: i64 = 91975;

fn name(path: &str) -> String {
    let name = Path::new(path).file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl Scanned {
    /// Puts a film into a folder that can be new.
    fn put(&self, file: &str, seconds: u32) -> Result<()> {
        let file = self.folder.join(file);
        fs::create_dir_all(file.parent().context("a folder")?)?;
        film(&file, seconds)
    }

    /// Lets the server look into its files, and compare their lengths with
    /// those of their films.
    fn work(&self) -> DropGuard {
        let state = &self.console.state;
        let stop = CancellationToken::new();
        inspector::spawn(Arc::clone(state.inspector()), stop.child_token());
        tokio::spawn(matches::watch(state.clone(), stop.child_token()));
        stop.drop_guard()
    }

    /// Which file each film plays.
    async fn films(&self) -> Result<Vec<String>> {
        let films: Vec<String> = sqlx::query_scalar(
            "SELECT file.file_path FROM movie_references film
             JOIN media_files file ON file.id = film.file_id ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(films.iter().map(|film| name(film)).collect())
    }

    /// Every trailer that the page of a title offers, and its file.
    async fn trailers(&self, tmdb: i64) -> Result<Vec<(String, String)>> {
        let title: Uuid = sqlx::query_scalar(
            "SELECT id FROM movie_references WHERE tmdb_id = $1
             UNION ALL SELECT id FROM series WHERE tmdb_id = $1",
        )
        .bind(tmdb)
        .fetch_one(&self.pool)
        .await?;
        let path = TRAILERS.replace("{id}", &title.to_string());
        let trailers: Vec<Trailer> = self.console.get(&path).await;
        let mut offered = Vec::new();
        for trailer in trailers {
            let path: String = sqlx::query_scalar(
                "SELECT file_path FROM media_files WHERE id = $1",
            )
            .bind(trailer.id)
            .fetch_one(&self.pool)
            .await?;
            offered.push((trailer.name, name(&path)));
        }
        Ok(offered)
    }

    async fn expect(&self, tmdb: i64, trailers: &[(&str, &str)]) -> Result<()> {
        let offered = self.trailers(tmdb).await?;
        let offered: Vec<_> = offered
            .iter()
            .map(|(name, file)| (name.as_str(), file.as_str()))
            .collect();
        assert_eq!(offered, trailers);
        Ok(())
    }

    async fn list(&self, group: Group) -> Vec<Item> {
        let path = format!("{REVIEW}?group={}", group.name());
        let review: Review = self.console.get(&path).await;
        // Pictures do not come without a network.
        let items = review.items.into_iter();
        items.filter(|item| !item.why.contains("artwork")).collect()
    }

    /// Waits until the only thing in a group is there for this reason.
    async fn wait(&self, group: Group, why: &str) -> Result<Item> {
        for _ in 0..900 {
            let mut items = self.list(group).await;
            if items.len() == 1 && items[0].why == why {
                return Ok(items.remove(0));
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("{group:?} is {:?}", self.list(group).await)
    }

    /// Nothing waits for people.
    async fn is_clear(&self) {
        let groups = Group::ALL.into_iter();
        for group in groups.filter(|one| *one != Group::Decided) {
            let items = self.list(group).await;
            assert!(items.is_empty(), "{items:?}");
        }
    }

    async fn decide(&self, item: &Item, verdict: Verdict) -> Result<()> {
        let ids = vec![item.id.clone()];
        let decision = json!(Decision { ids, verdict });
        let decided: Decided = self.post(DECIDE, decision).await?;
        assert!(decided.refused.is_empty(), "{decided:?}");
        Ok(())
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_scan_leaves_trailers_with_their_film_or_series(
    pool: PgPool,
) -> Result<()> {
    let mut desk = Scanned::open(&pool, &[]).await?;
    for film in ["Dune (2021)/Dune (2021).mkv", "Rocky (1976).mkv"] {
        // A trailer is much smaller.
        desk.put(&format!("Films/{film}"), 20)?;
    }
    let films = [
        "Dune (2021)/Dune.2021.Official.Trailer.1080p.mkv",
        "Dune (2021)/Trailers/Sandworms.mkv",
        "Rocky (1976)-trailer.mkv",
        "Rocky (1976) Teaser.mkv",
    ];
    let series = [
        "Lantern Street (1998)/Season 1/Lantern Street S01E01.mkv",
        "Lantern Street (1998)/Season 1/Trailer.mkv",
        "Lantern Street (1998)/Lantern Street Teaser.mkv",
    ];
    desk.add(Kind::Films, &films).await?;
    desk.add(Kind::Series, &series).await?;
    desk.rest().await?;
    desk.is_clear().await;
    let whole = ["Dune (2021).mkv", "Rocky (1976).mkv"];
    assert_eq!(desk.films().await?, whole);
    let official = "Dune.2021.Official.Trailer.1080p.mkv";
    let of_dune = [("Trailer 1", official), ("Trailer 2", "Sandworms.mkv")];
    desk.expect(DUNE, &of_dune).await?;
    let teaser = ("Teaser", "Rocky (1976) Teaser.mkv");
    let of_rocky = [("Trailer", "Rocky (1976)-trailer.mkv"), teaser];
    desk.expect(ROCKY, &of_rocky).await?;
    let of_series = [
        ("Teaser", "Lantern Street Teaser.mkv"),
        ("Season 1 trailer", "Trailer.mkv"),
    ];
    desk.expect(LANTERN_STREET, &of_series).await?;

    // One goes away, and another one comes.
    let films = desk.folder.join("Films");
    fs::remove_file(films.join("Rocky (1976)-trailer.mkv"))?;
    desk.put("Films/Rocky (1976) Final Trailer.mkv", 1)?;
    fs::remove_dir_all(films.join("Dune (2021)/Trailers"))?;
    desk.scan().await?;
    let of_rocky = [("Trailer", "Rocky (1976) Final Trailer.mkv"), teaser];
    desk.expect(ROCKY, &of_rocky).await?;
    desk.expect(DUNE, &[("Trailer", official)]).await?;
    desk.is_clear().await;
    assert_eq!(desk.films().await?, whole);

    // Whoever may not see a film does not hear of its trailers either.
    sqlx::query(
        "UPDATE account_content_policies
         SET all_libraries = false, revision = revision + 1",
    )
    .execute(&pool)
    .await?;
    desk.expect(DUNE, &[]).await?;
    desk.expect(LANTERN_STREET, &[]).await?;
    Ok(())
}

/// It takes seven minutes, says TMDB. This file takes about as long.
const WHOLE: &str = "The Fall (2019).mkv";

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_length_tells_what_the_name_alone_does_not(
    pool: PgPool,
) -> Result<()> {
    let mut desk = Scanned::open(&pool, &[]).await?;
    desk.put(&format!("Films/The Fall (2019)/{WHOLE}"), 391)?;
    // This file is large for a trailer, so it could be the film as well.
    let teaser = "The.Fall.2019.Teaser.2160p.mkv";
    desk.put(&format!("Films/The Fall (2019)/{teaser}"), 209)?;
    // And nothing beside this one tells whose it is.
    let trailer = "The.Fall.2019.Trailer.720p.mkv";
    desk.add(Kind::Films, &[trailer]).await?;
    desk.rest().await?;
    desk.expect(THE_FALL, &[]).await?;
    let _work = desk.work();
    let both = [("Trailer", trailer), ("Teaser", teaser)];
    for _ in 0..900 {
        if desk.trailers(THE_FALL).await?.len() == both.len() {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    // A scan finds the same.
    for _ in 0..2 {
        desk.rest().await?;
        desk.expect(THE_FALL, &both).await?;
        assert_eq!(desk.films().await?, [WHOLE]);
        desk.is_clear().await;
        desk.scan().await?;
    }

    // Another film comes in its place, and is one.
    desk.put(&format!("Films/{trailer}"), 11 * 60)?;
    desk.scan().await?;
    desk.expect(THE_FALL, &both[1..]).await?;
    Ok(())
}

/// A file says nothing about being a trailer, and has the title of a film that
/// takes two hours.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn somebody_says_that_a_short_file_is_a_trailer(
    pool: PgPool,
) -> Result<()> {
    let promo = "Rocky (1976) Promo.mkv";
    let promo_there = format!("Rocky (1976)/{promo}");
    let files = [promo_there.as_str()];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    desk.rest().await?;
    assert_eq!(desk.films().await?, [promo]);
    let _work = desk.work();
    let item = desk.wait(Group::Doubtful, "Looks like a trailer").await?;
    assert!(item.is_short);
    let case: Case = desk.console.get(&CASE.replace("{id}", &item.id)).await;
    assert!(case.can.contains(&Verdict::Trailer), "{:?}", case.can);
    let extra = "It is probably a trailer or another extra.";
    assert!(case.story.contains(extra), "{}", case.story);

    // Its film is not there yet. As soon as it is, it has a trailer.
    desk.decide(&item, Verdict::Trailer).await?;
    let nothing: [String; 0] = [];
    assert_eq!(desk.films().await?, nothing);
    desk.is_clear().await;
    let kept = "Trailer of Rocky (1976), kept by Anna";
    let decided = desk.wait(Group::Decided, kept).await?;
    assert_eq!(decided.id, item.id);
    desk.put("Films/Rocky (1976)/Rocky (1976).mkv", 2)?;
    desk.scan().await?;
    assert_eq!(desk.films().await?, ["Rocky (1976).mkv"]);
    desk.expect(ROCKY, &[("Trailer", promo)]).await?;

    let (ids, verdict) = (vec![item.id.clone()], Verdict::Ignore);
    let ignore = json!(Decision { ids, verdict });
    let decided: Decided = desk.post(DECIDE, ignore).await?;
    let why = "It is a trailer, so nobody has to ignore it";
    assert_eq!(decided.refused[0].why, why);

    // Somebody can still say what film it is.
    let is_film = async || {
        desk.rest().await?;
        desk.expect(ROCKY, &[]).await?;
        let files: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM media_files file
             JOIN movie_references film ON film.id = file.media_id",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(files, 2);
        anyhow::Ok(())
    };
    let tmdb = ROCKY.unsigned_abs();
    desk.decide(&item, Verdict::Choose { tmdb }).await?;
    is_film().await?;
    desk.decide(&item, Verdict::Trailer).await?;
    desk.rest().await?;
    desk.expect(ROCKY, &[("Trailer", promo)]).await?;
    // Without that the choice counts again, and then what the name says.
    desk.decide(&item, Verdict::Undo).await?;
    is_film().await?;
    assert_eq!(desk.list(Group::Decided).await.len(), 1);
    desk.decide(&item, Verdict::Undo).await?;
    is_film().await?;
    assert!(desk.list(Group::Decided).await.is_empty());
    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT summary FROM server_changes
         WHERE action ~ '(title|file)$' ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    let expected = [
        format!("Kept {promo_there} as a trailer of Rocky (1976)"),
        format!("Chose Rocky (1976) for {promo_there}"),
        format!("Kept {promo_there} as a trailer of Rocky (1976)"),
        format!("{promo_there} is no trailer any more"),
        format!("Took back Rocky (1976) for {promo_there}"),
    ];
    assert_eq!(recorded, expected);
    Ok(())
}
