//! Somebody decides in the console about files without a sure title.

use anyhow::{Context, Result, bail};
use axum::http::StatusCode;
use chrono::{TimeDelta, Utc};
use console::Console;
use ferrex_console::{
    libraries::{Kind, Libraries, RESET},
    review::{
        CASE, Case, DECIDE, Decided, Decision, EFFECT, Effect, Evidence, Fits,
        Group, Item, REVIEW, Review, SEARCH, Verdict,
    },
};
use ferrex_core::{
    database::repositories::{
        match_hints::{MatchHints, TitleIds},
        media::PostgresMediaRepository,
        reviews::Reviews,
    },
    domain::scan::orchestration::{
        MaintenanceLibrary, MaintenancePlanningLimits,
        PostgresCursorRepository, missing::MissingMediaSettler,
        plan_maintenance_sweep,
    },
};
use ferrex_server::infra::matches;
use scanned::{Scanned, film};
use serde_json::json;
use sqlx::PgPool;
use std::{fs, slice, sync::Arc, time::Duration};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

impl Scanned {
    async fn list(&self, group: Group) -> Review {
        let path = format!("{REVIEW}?group={}", group.name());
        self.console.get(&path).await
    }

    /// Waits until so many files are in a group.
    async fn wait(&self, group: Group, count: u64) -> Result<Vec<Item>> {
        for _ in 0..600 {
            let review = self.list(group).await;
            let mut groups = review.groups.iter();
            let now = groups.find(|one| one.group == group);
            if now.is_some_and(|one| one.count == count) {
                return Ok(review.items);
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("{group:?} is {:?}", self.list(group).await)
    }

    async fn case(&self, item: &Item) -> Case {
        self.console.get(&CASE.replace("{id}", &item.id)).await
    }

    async fn effect(&self, item: &Item, tmdb: u64) -> Effect {
        let path = EFFECT.replace("{id}", &item.id);
        self.console.get(&format!("{path}?tmdb={tmdb}")).await
    }

    async fn decide(&self, items: &[Item], verdict: Verdict) -> Result<()> {
        let ids: Vec<_> = items.iter().map(|item| item.id.clone()).collect();
        let decision = Decision {
            ids: ids.clone(),
            verdict,
        };
        let decided: Decided = self.post(DECIDE, json!(decision)).await?;
        assert_eq!((decided.done, decided.refused), (ids, vec![]));
        Ok(())
    }

    /// What the record of changes says about titles, with who did it.
    async fn recorded(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT concat(actor_name, ' ', action, ': ', summary) \
             FROM server_changes WHERE target_name = 'Films' \
             AND action ~ '(title|file|again)$' ORDER BY changed_at",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Waits until so many decisions are on record.
    async fn on_record(&self, count: usize) -> Result<Vec<String>> {
        for _ in 0..300 {
            let recorded = self.recorded().await?;
            if recorded.len() >= count {
                return Ok(recorded);
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("{:?}", self.recorded().await?)
    }

    /// What it says about each decision: how things were, and how they are.
    async fn changed(&self) -> Result<Vec<[serde_json::Value; 2]>> {
        let rows: Vec<(serde_json::Value, serde_json::Value)> = sqlx::query_as(
            "SELECT before, after FROM server_changes \
                 WHERE action ~ '(title|file|again)$' ORDER BY changed_at",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn numbers(&self) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT tmdb_id FROM movie_references UNION ALL SELECT tmdb_id FROM series ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// The names of all episodes.
    async fn episodes(&self) -> Result<Vec<String>> {
        Ok(
            sqlx::query_scalar("SELECT name FROM episode_metadata ORDER BY 1")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    /// Connects a program that brings films.
    fn connect(&self) -> Result<()> {
        let all = self.console.state.connections();
        let hash = format!("sha256:{}", "0".repeat(64));
        let text = format!(
            "[programs.finder]\nname = \"Film finder\"\nhash = \"{hash}\"\n"
        );
        fs::create_dir_all(all.path().parent().context("a folder")?)?;
        fs::write(all.path(), text)?;
        assert!(all.refresh(), "{:?}", all.problems());
        Ok(())
    }

    /// It says which film lies in a folder.
    async fn brought(&self, folder: &str, tmdb: i64) -> Result<()> {
        let program = MatchHints::new(self.pool.clone(), "finder");
        let ids = TitleIds {
            tmdb: Some(tmdb),
            ..TitleIds::default()
        };
        let folder = self.folder.join("Films").join(folder);
        Ok(program.hint(&folder, &ids).await?)
    }

    fn searched(&self, name: &str) -> usize {
        let asked = self.tmdb.asked.lock().unwrap();
        asked.iter().filter(|one| one.ends_with(name)).count()
    }

    /// Looks at every folder that was there, as the server does by itself some
    /// time later.
    async fn sweep(&self) -> Result<()> {
        let state = &self.console.state;
        let scans = state.scan_control().orchestrator();
        let cursors = PostgresCursorRepository::new(self.pool.clone());
        let later = Utc::now() + TimeDelta::hours(2);
        let limits = MaintenancePlanningLimits::new(50, 50);
        for library in state.unit_of_work().libraries.list_libraries().await? {
            let library = MaintenanceLibrary {
                auto_scan: true,
                ..MaintenanceLibrary::from_library(&library)
            };
            let plan =
                plan_maintenance_sweep(&library, &cursors, limits, later);
            for look in plan.await?.requests {
                scans.enqueue(look).await?;
            }
        }
        self.rest().await
    }

    /// Waits until every scan that somebody started is over. Without a network,
    /// it first tries five times to get the pictures.
    async fn end(&self) -> Result<()> {
        let scans = self.console.state.scan_control();
        for _ in 0..1800 {
            if scans.active_scans().await.is_empty() {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("they do not end: {:?}", scans.active_scans().await)
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_that_two_films_fit_gets_the_one_that_somebody_chose(
    pool: PgPool,
) -> Result<()> {
    let files = ["The Fall/The Fall.mkv", "Dune (1984)/Dune (1984).mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Unmatched, 1).await?;
    // The unmatched file can appear before the other film is catalogued.
    // The marker worker is off in this fixture. A queued file only becomes
    // eligible for analysis once the catalog identifies its title.
    desk.rest().await?;
    let marker_titles = || {
        sqlx::query_scalar::<_, i64>(
            "SELECT m.tmdb_id FROM playback_marker_sources s
             JOIN playback_marker_jobs j ON j.file_id=s.file_id
             JOIN movie_references m ON m.id=s.media_id AND m.file_id=s.file_id
             WHERE s.is_movie ORDER BY 1",
        )
        .fetch_all(&pool)
    };
    assert_eq!(marker_titles().await?, [841]);
    let [fall] = items.as_slice() else {
        bail!("{items:?}")
    };
    assert_eq!(
        (&*fall.name, &*fall.why),
        ("The Fall", "Two films have this title")
    );
    let review = desk.list(Group::Unmatched).await;
    assert_eq!((review.groups.len(), review.libraries), (5, 1));
    // Whoever has seen the list does not have to be told of it.
    let reviews = Reviews::new(pool.clone());
    let unseen = reviews.unseen().await?;
    assert_eq!((unseen.new, unseen.all), (0, 1));

    let case = desk.case(fall).await;
    let numbers: Vec<_> =
        case.candidates.iter().map(|title| title.tmdb).collect();
    assert_eq!(numbers, [14784, 621191]);
    assert_eq!(case.file.place, "Films / The Fall");
    assert_eq!(case.file.name, "The Fall.mkv");
    assert_eq!((case.now, &case.hint), (None, &None));
    assert_eq!(case.can, [Verdict::LookAgain, Verdict::Ignore]);
    assert!(case.story.starts_with("Both films fit the name"));

    // A search compares what it finds with the file.
    let path = SEARCH.replace("{id}", &fall.id);
    let link = "https%3A%2F%2Fwww.themoviedb.org%2Fmovie%2F14784-the-fall";
    let found: Vec<ferrex_console::review::Candidate> =
        desk.console.get(&format!("{path}?for={link}")).await;
    let [film] = found.as_slice() else {
        bail!("{found:?}")
    };
    assert_eq!(film.name(), "The Fall (2006)");
    assert_eq!(film.by.as_deref(), Some("Tarsem Singh"));
    let mut fits = film.fits.iter();
    let title = fits.find(|one| one.evidence == Evidence::Title);
    assert_eq!(title.map(|one| one.fits), Some(Fits::Same));
    assert_eq!(
        film.poster.as_deref(),
        Some("/api/v1/admin/review/art/w342/poster14784.jpg")
    );

    let effect = desk.effect(fall, 14784).await;
    assert_eq!((effect.files, effect.people), (1, 0));
    assert_eq!((&effect.replaces, &effect.joins), (&None, &None));
    assert_eq!(effect.folder.as_deref(), Some("The Fall (2006)"));

    let choose = Verdict::Choose { tmdb: 14784 };
    desk.decide(&items, choose).await?;
    assert_eq!(desk.numbers().await?, [841, 14784]);
    assert_eq!(marker_titles().await?, [841, 14784]);
    desk.wait(Group::Unmatched, 0).await?;
    let decided = desk.wait(Group::Decided, 1).await?;
    assert_eq!(decided[0].id, fall.id);
    assert_eq!(decided[0].why, "The Fall (2006), chosen by Anna");

    // Another scan keeps to it, and does not even ask.
    let searches = desk.searched("The Fall");
    desk.scan().await?;
    assert_eq!(desk.numbers().await?, [841, 14784]);
    assert_eq!(desk.searched("The Fall"), searches);

    desk.decide(&decided, Verdict::Undo).await?;
    assert_eq!(desk.numbers().await?, [841]);
    assert_eq!(marker_titles().await?, [841]);
    let again = desk.wait(Group::Unmatched, 1).await?;
    assert_eq!(again, items);
    let unseen = reviews.unseen().await?;
    assert_eq!(unseen.new, 0, "it is not news that it waits");
    assert_eq!(
        desk.recorded().await?,
        [
            "anna library.choose_title: \
         Chose The Fall (2006) for The Fall/The Fall.mkv",
            "anna library.undo_title: \
         Took back The Fall (2006) for The Fall/The Fall.mkv",
        ]
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nobody_asks_again_about_an_ignored_file(pool: PgPool) -> Result<()> {
    let file = "The Fall/The Fall.mkv";
    let desk = Scanned::open(&pool, &[(Kind::Films, &[file])]).await?;
    let items = desk.wait(Group::Unmatched, 1).await?;
    desk.decide(&items, Verdict::Ignore).await?;
    desk.wait(Group::Unmatched, 0).await?;
    let searches = desk.searched("The Fall");
    desk.scan().await?;
    assert_eq!(desk.searched("The Fall"), searches);
    desk.wait(Group::Unmatched, 0).await?;

    // It is another file now.
    film(&desk.folder.join("Films").join(file), 3)?;
    desk.scan().await?;
    let items = desk.wait(Group::Unmatched, 1).await?;
    assert!(desk.searched("The Fall") > searches);

    desk.decide(&items, Verdict::Ignore).await?;
    let ignored = desk.wait(Group::Decided, 1).await?;
    assert_eq!(ignored[0].why, "Ignored by Anna");
    desk.decide(&ignored, Verdict::Undo).await?;
    desk.wait(Group::Unmatched, 1).await?;

    let refused = Decision {
        ids: vec![items[0].id.clone(), "nonsense".into()],
        verdict: Verdict::ChooseBest,
    };
    let decided: Decided = desk.post(DECIDE, json!(refused)).await?;
    let why: Vec<_> =
        decided.refused.iter().map(|one| one.why.as_str()).collect();
    assert_eq!(
        why,
        ["No title fits it well enough", "It is not here any more"]
    );
    // What was refused did not happen.
    let ignored = "anna library.ignore_file: Ignored The Fall/The Fall.mkv";
    assert_eq!(
        desk.recorded().await?,
        [
            ignored,
            ignored,
            "anna library.undo_title: Stopped ignoring The Fall/The Fall.mkv",
        ]
    );
    Ok(())
}

/// Whoever ignores a doubtful title does not want it to go.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ignored_title_comes_back_whatever_happens(
    pool: PgPool,
) -> Result<()> {
    let films = [
        "1917 (2019)/1917 (2019).mkv",
        "Dune/Dune.mkv",
        "Rocky/Rocky.mkv",
        "The Fall/The Fall.mkv",
    ];
    let series = [
        "Harbour Lights (1974)/Season 1/Harbour Lights S01E01.mkv",
        "Lantern Street/Season 1/Lantern Street S01E01.mkv",
        "The Office/Season 1/The Office S01E01.mkv",
    ];
    let libraries = [(Kind::Films, &films[..]), (Kind::Series, &series[..])];
    let desk = Scanned::open(&pool, &libraries).await?;

    // An older server took one of the two films without a word.
    let unknown = desk.wait(Group::Unmatched, 3).await?;
    let mut dune = unknown.iter().filter(|one| one.name == "Dune");
    let dune = dune.next().context("Dune")?;
    desk.decide(slice::from_ref(dune), Verdict::Choose { tmdb: 841 })
        .await?;
    sqlx::raw_sql(
        "DELETE FROM match_verdicts;
         UPDATE match_decisions
         SET how = 'title_only', grade = 'doubtful',
             reasons = '{title_only}', waits_since = now()
         WHERE chosen = 841",
    )
    .execute(&pool)
    .await?;
    for (group, count) in [(Group::Doubtful, 3), (Group::Unmatched, 2)] {
        let items = desk.wait(group, count).await?;
        desk.decide(&items, Verdict::Ignore).await?;
    }
    desk.rest().await?;

    let searches =
        || ["The Fall", "The Office"].map(|name| desk.searched(name));
    let before = searches();
    let files = async || -> Result<Vec<String>> {
        let files =
            "SELECT filename FROM media_files WHERE is_available ORDER BY 1";
        Ok(sqlx::query_scalar(files).fetch_all(&pool).await?)
    };
    let titles = [841, 1366, 91974, 91975, 530915];
    let is_as_before = async || -> Result<()> {
        let expected = [
            "1917 (2019).mkv",
            "Dune.mkv",
            "Harbour Lights S01E01.mkv",
            "Lantern Street S01E01.mkv",
            "Rocky.mkv",
        ];
        assert_eq!(files().await?, expected);
        assert_eq!(desk.numbers().await?, titles);
        // Nobody asks what the others are.
        assert_eq!(searches(), before);
        desk.wait(Group::Doubtful, 0).await?;
        desk.wait(Group::Unmatched, 0).await?;
        Ok(())
    };
    is_as_before().await?;

    // The folders are away until the grace period is over.
    let away = desk.folder.join("Away");
    fs::create_dir(&away)?;
    let folders = [
        "Films/Dune",
        "Films/Rocky",
        "Films/The Fall",
        "Series/Lantern Street",
        "Series/The Office",
    ];
    let folders = folders.map(|folder| desk.folder.join(folder));
    // Both the regular look at every folder and a scan notice that.
    for sweeps in [true, false] {
        for (at, folder) in folders.iter().enumerate() {
            fs::rename(folder, away.join(at.to_string()))?;
        }
        if sweeps {
            desk.sweep().await?;
        } else {
            desk.scan().await?;
        }
        // Nothing leaves a library before that.
        desk.end().await?;
        let missed = "SELECT count(*) FROM media_files \
                      WHERE is_available AND missing_since IS NOT NULL";
        let mut count: i64 = 0;
        for _ in 0..300 {
            count = sqlx::query_scalar(missed).fetch_one(&pool).await?;
            if count == 3 {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(count, 3);
        let media = Arc::new(PostgresMediaRepository::new(pool.clone()));
        let settler = MissingMediaSettler::new(media, Duration::ZERO);
        assert_eq!(settler.settle(Utc::now()).await?.tombstoned, 3);
        let left = ["1917 (2019).mkv", "Harbour Lights S01E01.mkv"];
        assert_eq!(files().await?, left);
        // Another title for one of them has to wait, and changes nothing.
        let ignored = desk.wait(Group::Decided, 5).await?;
        let mut rocky = ignored.iter().filter(|one| one.name == "Rocky");
        let choice = Decision {
            ids: vec![rocky.next().context("Rocky")?.id.clone()],
            verdict: Verdict::Choose { tmdb: 14784 },
        };
        let decided: Decided = desk.post(DECIDE, json!(choice)).await?;
        let why = &decided.refused[0].why;
        assert_eq!(why, "The file cannot be read at the moment");
        for (at, folder) in folders.iter().enumerate() {
            fs::rename(away.join(at.to_string()), folder)?;
        }
        desk.scan().await?;
        is_as_before().await?;
    }

    // The first servers did not note which of them have a title.
    sqlx::query("UPDATE match_verdicts SET was = NULL")
        .execute(&pool)
        .await?;
    let stop = CancellationToken::new();
    let state = desk.console.state.clone();
    let started = tokio::spawn(matches::watch(state, stop.clone()));
    let mut noted: i64 = 0;
    for _ in 0..100 {
        sleep(Duration::from_millis(100)).await;
        noted = sqlx::query_scalar("SELECT count(was) FROM match_verdicts")
            .fetch_one(&pool)
            .await?;
        if noted == 3 {
            break;
        }
    }
    assert_eq!(noted, 3);
    stop.cancel();
    started.await?;

    // Both libraries start over.
    for library in &desk.libraries {
        let path = RESET.replace("{id}", &library.to_string());
        let _: Libraries = desk.post(&path, json!(null)).await?;
    }
    desk.rest().await?;
    is_as_before().await?;

    // Somebody wants to hear of all this again.
    let ignored = desk.wait(Group::Decided, 5).await?;
    desk.decide(&ignored, Verdict::Undo).await?;
    desk.wait(Group::Doubtful, 3).await?;
    desk.wait(Group::Unmatched, 2).await?;
    assert_eq!(desk.numbers().await?, titles);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_doubtful_film_is_confirmed_or_gets_another_title(
    pool: PgPool,
) -> Result<()> {
    let files = ["Rocky/Rocky.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 1).await?;
    assert_eq!(items[0].why, "Only the title fits");
    assert!(items[0].poster.is_some(), "it is in the library");
    let case = desk.case(&items[0]).await;
    assert_eq!(case.now, Some(1366));
    assert!(case.can.contains(&Verdict::Confirm));
    desk.decide(&items, Verdict::Confirm).await?;
    let decided = desk.wait(Group::Decided, 1).await?;
    assert_eq!(decided[0].why, "Rocky (1976), confirmed by Anna");
    desk.decide(&decided, Verdict::Undo).await?;
    assert_eq!(desk.wait(Group::Doubtful, 1).await?, items);

    let film = "SELECT id FROM movie_references";
    let before: Uuid = sqlx::query_scalar(film).fetch_one(&pool).await?;
    let effect = desk.effect(&items[0], 841).await;
    assert_eq!(effect.replaces.as_deref(), Some("Rocky (1976)"));
    desk.decide(&items, Verdict::Choose { tmdb: 841 }).await?;
    assert_eq!(desk.numbers().await?, [841]);
    let after: Uuid = sqlx::query_scalar(film).fetch_one(&pool).await?;
    assert_eq!(after, before);
    desk.decide(&items, Verdict::Undo).await?;
    assert_eq!(desk.numbers().await?, [1366]);
    assert_eq!(desk.wait(Group::Doubtful, 1).await?, items);

    let unknown = Decision {
        ids: vec![items[0].id.clone()],
        verdict: Verdict::Choose { tmdb: 5 },
    };
    let decided: Decided = desk.post(DECIDE, json!(unknown)).await?;
    assert_eq!(decided.refused[0].why, "TMDB has no such title");
    assert_eq!(desk.numbers().await?, [1366]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_counts_more_than_a_file_and_less_than_somebody_here(
    pool: PgPool,
) -> Result<()> {
    let files = ["Dune/Dune.mkv", "Rocky/Rocky.mkv", "The Fall/The Fall.mkv"];
    let mut desk = Scanned::open(&pool, &[]).await?;
    desk.connect()?;
    // TMDB has no number 5.
    for (folder, tmdb) in [("Dune", 841), ("Rocky", 5), ("The Fall", 14784)] {
        desk.brought(folder, tmdb).await?;
    }
    let films = desk.folder.join("Films");
    fs::create_dir_all(films.join("Dune"))?;
    let nfo = r#"<movie><uniqueid type="tmdb">438631</uniqueid></movie>"#;
    fs::write(films.join("Dune/Dune.nfo"), nfo)?;
    desk.add(Kind::Films, &files).await?;

    let items = desk.wait(Group::Doubtful, 2).await?;
    desk.rest().await?;
    assert_eq!(desk.numbers().await?, [841, 1366, 14784]);
    let named = |name: &str| {
        let mut all = items.iter();
        all.find(|one| one.name == name).context("an item")
    };
    let (dune, rocky) = (named("Dune")?, named("Rocky")?);
    assert_eq!(
        (&*dune.why, &*rocky.why),
        ("Its numbers disagree", "Only the title fits")
    );
    let notes = desk.case(dune).await.file.notes;
    let expected = ["TMDB 841 in Film finder", "TMDB 438631 in the NFO file"];
    assert_eq!(notes, expected);
    let notes = desk.case(rocky).await.file.notes;
    assert_eq!(notes, ["TMDB 5 in Film finder (unknown to TMDB)"]);
    let program = desk.effect(dune, 438631).await.program;
    assert_eq!(program.as_deref(), Some("Film finder"));

    // Somebody decides about both. Then the program says something else.
    desk.decide(slice::from_ref(rocky), Verdict::Confirm)
        .await?;
    let choose = Verdict::Choose { tmdb: 438631 };
    desk.decide(slice::from_ref(dune), choose).await?;
    for (folder, tmdb) in [("Rocky", 91961), ("The Fall", 621191)] {
        desk.brought(folder, tmdb).await?;
    }
    for file in files {
        film(&films.join(file), 3)?;
    }
    let asked = desk.searched("/movie/1366");
    desk.scan().await?;
    assert!(
        desk.searched("/movie/1366") > asked,
        "it was looked at again"
    );
    assert_eq!(desk.numbers().await?, [1366, 438631, 621191]);
    desk.wait(Group::Doubtful, 0).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_brings_another_film_than_somebody_chose(
    pool: PgPool,
) -> Result<()> {
    let old = "The Fall/The Fall.mkv";
    let desk = Scanned::open(&pool, &[(Kind::Films, &[old])]).await?;
    let items = desk.wait(Group::Unmatched, 1).await?;
    desk.decide(&items, Verdict::Choose { tmdb: 14784 }).await?;
    desk.wait(Group::Unmatched, 0).await?;

    // It can be a new film, or the mistake that somebody had corrected.
    desk.brought("The Fall", 621191).await?;
    let films = desk.folder.join("Films");
    let new = films.join("The Fall/The Fall (2019) Bluray-1080p.mkv");
    fs::remove_file(films.join(old))?;
    film(&new, 2)?;
    desk.scan().await?;
    let items = desk.wait(Group::Doubtful, 1).await?;
    assert_eq!(items[0].why, "Another film was chosen before");
    let case = desk.case(&items[0]).await;
    assert_eq!(case.now, Some(621191));
    assert_eq!(
        case.file.notes,
        [
            "TMDB 621191 in the program that brought it",
            "TMDB 14784 in an earlier choice"
        ],
        "it is not connected any more"
    );

    // It waits until somebody says which one it is.
    film(&new, 3)?;
    let asked = desk.searched("/movie/621191");
    desk.scan().await?;
    assert!(
        desk.searched("/movie/621191") > asked,
        "it was looked at again"
    );
    assert_eq!(desk.wait(Group::Doubtful, 1).await?, items);
    desk.decide(&items, Verdict::Confirm).await?;
    desk.wait(Group::Doubtful, 0).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_gets_its_title_with_all_episodes(pool: PgPool) -> Result<()> {
    const UK: u64 = 2996;
    const US: u64 = 2316;

    // The British one has only six episodes in each season.
    let files = [
        "The Office/Season 1/The Office S01E01.mkv",
        "The Office/Season 2/The Office S02E07.mkv",
    ];
    let desk = Scanned::open(&pool, &[(Kind::Series, &files)]).await?;
    let items = desk.wait(Group::Unmatched, 1).await?;
    assert_eq!(items[0].why, "Two series have this title");
    desk.rest().await?;
    let case = desk.case(&items[0]).await;
    assert_eq!(case.file.holds.as_deref(), Some("2 episodes"));

    desk.decide(&items, Verdict::Choose { tmdb: UK }).await?;
    let left = desk.wait(Group::Unmatched, 1).await?;
    assert_eq!(left[0].name, "The Office S02E07");
    assert_eq!(left[0].why, "The season has no such episode");
    desk.rest().await?;
    assert_eq!(desk.episodes().await?, ["2996 S1E1"]);

    // It was the other one. The first episode changes at once, and the scan
    // finds the second.
    let effect = desk.effect(&items[0], US).await;
    assert_eq!(effect.replaces.as_deref(), Some("The Office (2001)"));
    desk.decide(&items, Verdict::Choose { tmdb: US }).await?;
    assert_eq!(desk.numbers().await?, [US as i64]);
    assert!(desk.episodes().await?.contains(&"2316 S1E1".into()));
    desk.rest().await?;
    desk.wait(Group::Unmatched, 0).await?;
    assert_eq!(desk.episodes().await?, ["2316 S1E1", "2316 S2E7"]);

    desk.decide(&items, Verdict::Undo).await?;
    assert!(desk.numbers().await?.is_empty());
    let again = desk.wait(Group::Unmatched, 1).await?;
    assert_eq!(again[0].id, items[0].id);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn another_look_lets_go_of_what_was_moved(pool: PgPool) -> Result<()> {
    let files = [
        "Season 2/Nobody Knows S02E01.mkv",
        "Nobody Knows/Season 1/Nobody Knows S01E01.mkv",
    ];
    let desk = Scanned::open(&pool, &[(Kind::Series, &files)]).await?;
    let season = desk.wait(Group::Unreadable, 1).await?;
    let series = desk.wait(Group::Unmatched, 1).await?;
    assert_eq!(season[0].why, "The folder is in the wrong place");

    // It is where it was.
    let again = Decision {
        ids: vec![season[0].id.clone()],
        verdict: Verdict::LookAgain,
    };
    let decided: Decided = desk.post(DECIDE, json!(again)).await?;
    assert_eq!(decided.refused[0].why, season[0].why);
    desk.wait(Group::Unreadable, 1).await?;

    let folder = desk.folder.join("Series");
    let known = folder.join("Nobody Knows");
    fs::rename(folder.join("Season 2"), known.join("Season 2"))?;
    desk.decide(&season, Verdict::LookAgain).await?;
    desk.wait(Group::Unreadable, 0).await?;

    fs::rename(known, folder.join("Everybody Knows"))?;
    desk.decide(&series, Verdict::LookAgain).await?;
    desk.wait(Group::Unmatched, 0).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn one_decision_is_enough_for_all_versions_of_a_film(
    pool: PgPool,
) -> Result<()> {
    let files = ["Rocky/Rocky.720p.mkv", "Rocky/Rocky.1080p.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 2).await?;

    let choose = Verdict::Choose { tmdb: 841 };
    desk.decide(&items[..1], choose).await?;
    let left = desk.list(Group::Doubtful).await.items;
    assert!(left.is_empty(), "{left:?}");
    // A scan looks at the other one, too, and finds the same.
    desk.rest().await?;
    let left = desk.list(Group::Doubtful).await.items;
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(desk.numbers().await?, [841]);

    desk.decide(&items[..1], Verdict::Undo).await?;
    desk.rest().await?;
    let again = desk.wait(Group::Doubtful, 2).await?;
    assert_eq!(ids(&again), ids(&items));
    assert_eq!(desk.numbers().await?, [1366]);
    Ok(())
}

/// The list can have them in another order.
fn ids(items: &[Item]) -> Vec<&str> {
    let mut ids: Vec<_> = items.iter().map(|item| &*item.id).collect();
    ids.sort_unstable();
    ids
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_versions_with_different_titles_go_back_at_once(
    pool: PgPool,
) -> Result<()> {
    let files = ["Rocky/Rocky.720p.mkv", "Rocky/Rocky.1080p.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 2).await?;
    for order in [[0, 1], [1, 0]] {
        for (item, tmdb) in items.iter().zip([841, 14784]) {
            let choose = Verdict::Choose { tmdb };
            desk.decide(slice::from_ref(item), choose).await?;
            desk.rest().await?;
        }
        assert_eq!(desk.numbers().await?, [841, 14784]);
        desk.wait(Group::Decided, 2).await?;

        let both = order.map(|at| items[at].clone());
        desk.decide(&both, Verdict::Undo).await?;
        desk.rest().await?;
        assert_eq!(desk.numbers().await?, [1366]);
        let again = desk.wait(Group::Doubtful, 2).await?;
        assert_eq!(ids(&again), ids(&items));
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn one_decision_counts_for_a_series_on_two_disks(
    pool: PgPool,
) -> Result<()> {
    use ferrex_console::libraries::{LIBRARIES, Libraries, Wanted};
    const UK: u64 = 2996;
    const US: u64 = 2316;

    let desk = Scanned::open(&pool, &[]).await?;
    for file in [
        "Old disk/The Office/Season 1/The Office S01E01.mkv",
        "New disk/The Office/Season 1/The Office S01E02.mkv",
    ] {
        let path = desk.folder.join(file);
        std::fs::create_dir_all(path.parent().context("a folder")?)?;
        film(&path, 1)?;
    }
    let disk = |name: &str| desk.folder.join(name).display().to_string();
    let wanted = Wanted {
        name: "Series".into(),
        kind: Kind::Series,
        folders: vec![disk("Old disk"), disk("New disk")],
        on: true,
        watches: false,
        anime: None,
        lookup: None,
        music_lookup: None,
        regular: false,
        every_minutes: 60,
        seen: None,
    };
    let _: Libraries = desk.post(LIBRARIES, json!(wanted)).await?;
    let items = desk.wait(Group::Unmatched, 2).await?;
    desk.rest().await?;
    assert_eq!(desk.effect(&items[0], UK).await.files, 2);
    desk.decide(&items[..1], Verdict::Choose { tmdb: UK })
        .await?;
    desk.wait(Group::Unmatched, 0).await?;
    desk.rest().await?;
    assert_eq!(desk.episodes().await?, ["2996 S1E1", "2996 S1E2"]);

    // The other folder leads to the same decision, and both change at once.
    let case = desk.case(&items[1]).await;
    assert_eq!(case.item.id, items[1].id);
    assert_eq!(case.can, [Verdict::Undo]);
    desk.decide(&items[1..], Verdict::Choose { tmdb: US })
        .await?;
    assert_eq!(desk.numbers().await?, [US as i64]);
    assert_eq!(desk.episodes().await?, ["2316 S1E1", "2316 S1E2"]);
    desk.rest().await?;

    desk.decide(&items[1..], Verdict::Undo).await?;
    assert!(desk.numbers().await?.is_empty());
    assert_eq!(desk.wait(Group::Unmatched, 2).await?, items);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ignored_title_gives_everything_back_too(
    pool: PgPool,
) -> Result<()> {
    let files = ["Rocky/Rocky.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 1).await?;
    sqlx::query("WITH event AS (INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution) SELECT anna.id,uuidv7(),'v1:tmdb:movie:1366',jsonb_build_object('Movie',film.id),'baseline',1,true FROM users anna,movie_references film WHERE anna.username='anna' RETURNING owner_id,event_id) INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,latest_status_event_id) SELECT owner_id,'v1:tmdb:movie:1366',true,1,event_id FROM event")
        .execute(&pool)
        .await?;
    // Either another title or the same one again.
    for tmdb in [14784, 841] {
        for verdict in [
            Verdict::Choose { tmdb: 841 },
            Verdict::Ignore,
            Verdict::Choose { tmdb },
        ] {
            desk.decide(&items, verdict).await?;
        }
        assert_eq!(desk.numbers().await?, [tmdb as i64]);
        desk.decide(&items, Verdict::Undo).await?;
        assert_eq!(desk.numbers().await?, [1366]);
        let seen: Vec<String> = sqlx::query_scalar(
            "SELECT canonical_media_key FROM user_global_watch_state WHERE is_watched",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(seen, ["v1:tmdb:movie:1366"]);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_counted_before_still_does_if_a_title_cannot_be_stored(
    pool: PgPool,
) -> Result<()> {
    let files = [
        "Rocky/Rocky.mkv",
        "Night Train Home/Night Train Home.mkv",
        "The Fall/The Fall.mkv",
    ];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let doubtful = desk.wait(Group::Doubtful, 2).await?;
    let unmatched = desk.wait(Group::Unmatched, 1).await?;
    let items = [doubtful, unmatched].concat();
    let named = |name: &str| {
        let mut all = items.iter();
        all.find(|one| one.name == name).context("an item")
    };
    let rocky = named("Rocky")?;
    for (item, verdict) in [
        (rocky, Verdict::Choose { tmdb: 841 }),
        (rocky, Verdict::Ignore),
        (named("Night Train Home")?, Verdict::Confirm),
        (named("The Fall")?, Verdict::Choose { tmdb: 621191 }),
    ] {
        desk.decide(slice::from_ref(item), verdict).await?;
    }
    desk.rest().await?;
    let (server, state) = (&desk.console.server, &desk.console.state);
    let (ben, _) = common::create_test_account(server, state, "ben").await?;
    sqlx::query("UPDATE match_verdicts SET decided_by = $1")
        .bind(ben)
        .execute(&pool)
        .await?;

    // TMDB has the title that Anna chooses, but the server cannot store it.
    sqlx::raw_sql("CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected failure'; END $$; CREATE TRIGGER refuse BEFORE INSERT OR UPDATE ON movie_references FOR EACH ROW WHEN (NEW.tmdb_id = 14784) EXECUTE FUNCTION refuse()")
        .execute(&pool)
        .await?;
    let decision = Decision {
        ids: items.iter().map(|item| item.id.clone()).collect(),
        verdict: Verdict::Choose { tmdb: 14784 },
    };
    let decided: Decided = desk.post(DECIDE, json!(decision)).await?;
    assert_eq!((decided.done.len(), decided.refused.len()), (0, 3));
    desk.rest().await?;

    let numbers = [841, 91961, 621191];
    assert_eq!(desk.numbers().await?, numbers);
    let decisions = async || -> Result<Vec<String>> {
        let decided = desk.wait(Group::Decided, 3).await?;
        let mut why: Vec<_> = decided.into_iter().map(|one| one.why).collect();
        why.sort();
        Ok(why)
    };
    let confirmed = "Night Train Home (1961), confirmed by ben";
    let chosen = "The Fall (2019), chosen by ben";
    let ignored = "Ignored by ben";
    assert_eq!(decisions().await?, [ignored, confirmed, chosen]);
    desk.decide(slice::from_ref(rocky), Verdict::Undo).await?;
    // Ben only ignored what Anna had chosen.
    let rocky = "Dune (1984), chosen by Anna";
    assert_eq!(decisions().await?, [rocky, confirmed, chosen]);
    assert_eq!(desk.numbers().await?, numbers);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_record_says_what_a_decision_changed(pool: PgPool) -> Result<()> {
    let films = ["Rocky/Rocky.720p.mkv", "Rocky/Rocky.1080p.mkv"];
    let shows = ["The Office/Season 1/The Office S01E01.mkv"];
    let desk =
        Scanned::open(&pool, &[(Kind::Films, &films), (Kind::Series, &shows)])
            .await?;
    let items = desk.wait(Group::Doubtful, 2).await?;
    let series = desk.wait(Group::Unmatched, 1).await?;
    desk.rest().await?;
    let name = desk.case(&items[0]).await.file.name;
    let other = films.iter().find(|film| !film.ends_with(&name));
    for verdict in [
        Verdict::Choose { tmdb: 841 },
        Verdict::Ignore,
        Verdict::Undo,
        Verdict::Undo,
    ] {
        desk.decide(&items[..1], verdict).await?;
        desk.rest().await?;
    }
    let rocky =
        json!({"title": "Rocky (1976)", "tmdb": 1366, "state": "doubtful"});
    let dune = |state: &str| json!({"title": "Dune (1984)", "tmdb": 841, "state": state});
    let with_other = |mut state: serde_json::Value| {
        state["also"] = json!([other]);
        state
    };
    assert_eq!(
        desk.changed().await?,
        [
            [rocky.clone(), with_other(dune("chosen"))],
            [dune("chosen"), dune("ignored")],
            [dune("ignored"), dune("chosen")],
            [dune("chosen"), with_other(rocky)],
        ]
    );

    // Not all files of a long series are named.
    sqlx::query("INSERT INTO media_problems(library_id,path,code,kind,message,source,finding) SELECT library_id,path||'/'||number,'series_unresolved','unmatched','','',false FROM match_decisions,generate_series(1,52) number WHERE subject='series'")
        .execute(&pool)
        .await?;
    desk.decide(&series, Verdict::Choose { tmdb: 2996 }).await?;
    let [before, after] = desk.changed().await?.remove(4);
    let nothing = json!({"title": null, "tmdb": null, "state": "doubtful"});
    assert_eq!(before, nothing);
    assert_eq!(after["title"], "The Office (2001)");
    let named = after["also"].as_array().map(Vec::len);
    assert_eq!((named, &after["more"]), (Some(50), &json!(3)));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_decision_waits_until_another_one_is_done(
    pool: PgPool,
) -> Result<()> {
    use ferrex_server::infra::corrections::Corrections;

    let files = [
        "Rocky/Rocky.mkv",
        "Dune/Dune.mkv",
        "The Fall/The Fall.mkv",
        "Nachtzug/Nachtzug.mkv",
    ];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let rocky = desk.wait(Group::Doubtful, 1).await?;
    let others = desk.wait(Group::Unmatched, 3).await?;
    let all = [rocky.clone(), others].concat();

    // Somebody else decides about Rocky.
    let corrections = Corrections::of(&desk.console.state);
    let place = corrections.place(rocky[0].id.parse()?).await?;
    let turn = corrections.turn(place).await?;
    let ignores = desk.decide(&all, Verdict::Ignore);
    let watches = async {
        // What is done is on record, although not all of it is.
        desk.on_record(1).await?;
        sleep(Duration::from_millis(500)).await;
        let mut recorded = desk.recorded().await?.into_iter();
        assert!(recorded.all(|one| !one.contains("Rocky")));
        assert_eq!(desk.wait(Group::Doubtful, 1).await?, rocky);
        drop(turn);
        anyhow::Ok(())
    };
    tokio::try_join!(ignores, watches)?;
    assert_eq!(desk.recorded().await?.len(), 4);
    desk.wait(Group::Doubtful, 0).await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_people_can_decide_about_a_film_at_once(
    pool: PgPool,
) -> Result<()> {
    let files = ["Rocky/Rocky.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 1).await?;
    for _ in 0..5 {
        desk.decide(&items, Verdict::Choose { tmdb: 841 }).await?;
        tokio::try_join!(
            desk.decide(&items, Verdict::Undo),
            desk.decide(&items, Verdict::Choose { tmdb: 14784 }),
        )?;
        // Whoever comes last is right, and the decision says so.
        let decided = desk.list(Group::Decided).await.items.len();
        match (desk.numbers().await?.as_slice(), decided) {
            ([14784], 1) => desk.decide(&items, Verdict::Undo).await?,
            ([1366], 0) => {}
            mixed_up => bail!("{mixed_up:?}"),
        }
        assert_eq!(desk.wait(Group::Doubtful, 1).await?, items);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_decision_counts_even_if_nobody_waits_for_it(
    pool: PgPool,
) -> Result<()> {
    use ferrex_server::infra::corrections::Corrections;

    let files = ["Rocky/Rocky.mkv"];
    let desk = Scanned::open(&pool, &[(Kind::Films, &files)]).await?;
    let items = desk.wait(Group::Doubtful, 1).await?;
    desk.decide(&items, Verdict::Choose { tmdb: 841 }).await?;

    // It takes longer than an app has patience.
    let corrections = Corrections::of(&desk.console.state);
    let place = corrections.place(items[0].id.parse()?).await?;
    let turn = corrections.turn(place).await?;
    let undo = desk.decide(&items, Verdict::Undo);
    let answer = tokio::time::timeout(Duration::from_secs(1), undo).await;
    assert!(answer.is_err());
    assert_eq!(desk.numbers().await?, [841]);
    drop(turn);
    let recorded = desk.on_record(2).await?;
    assert_eq!(
        recorded[1],
        "anna library.undo_title: Took back Dune (1984) for Rocky/Rocky.mkv"
    );
    assert_eq!(desk.numbers().await?, [1366]);
    assert_eq!(desk.wait(Group::Doubtful, 1).await?, items);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_without_poster_can_be_chosen(pool: PgPool) -> Result<()> {
    let films = ["Nachtzug/Nachtzug.mkv"];
    let shows = ["Hafenlichter/Season 1/Hafenlichter S01E01.mkv"];
    let desk =
        Scanned::open(&pool, &[(Kind::Films, &films), (Kind::Series, &shows)])
            .await?;
    let items = desk.wait(Group::Unmatched, 2).await?;
    for (name, tmdb) in [("Nachtzug", 91961), ("Hafenlichter", 91974)] {
        let mut all = items.iter();
        let item = all.find(|one| one.name == name).context("an item")?;
        let path = SEARCH.replace("{id}", &item.id);
        let found: Vec<ferrex_console::review::Candidate> =
            desk.console.get(&format!("{path}?for=tmdb{tmdb}")).await;
        let pictures: Vec<_> =
            found.iter().map(|one| (one.tmdb, &one.poster)).collect();
        assert_eq!(pictures, [(tmdb, &None)]);
        let choose = Verdict::Choose { tmdb };
        desk.decide(slice::from_ref(item), choose).await?;
    }
    desk.rest().await?;
    assert_eq!(desk.numbers().await?, [91961, 91974]);
    assert_eq!(desk.episodes().await?, ["91974 S1E1"]);
    let decided = desk.wait(Group::Decided, 2).await?;
    assert!(decided.iter().all(|one| one.poster.is_none()));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_whoever_looks_after_the_server_sees_the_list(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_, token) =
        common::create_test_account(&console.server, &console.state, "ben")
            .await?;
    let bearer = format!("Bearer {token}");
    let picture = "/api/v1/admin/review/art/w342/a.jpg";
    for path in [REVIEW, picture] {
        let request = console.server.get(path);
        let answer = request.add_header("authorization", &bearer).await;
        answer.assert_status(StatusCode::FORBIDDEN);
        console.server.get(path).await.assert_status_unauthorized();
    }
    let odd = "/api/v1/admin/review/art/original/a.jpg";
    let request = console.server.get(odd);
    let answer = request.add_header("authorization", &console.bearer).await;
    answer.assert_status(StatusCode::NOT_FOUND);
    let review: Review = console.get(REVIEW).await;
    assert_eq!((review.open(), review.items), (0, vec![]));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_whoever_sees_every_library_has_seen_all_that_is_new(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (server, state) = (&console.server, &console.state);
    let (ben, token) =
        common::create_test_account(server, state, "ben").await?;
    let rbac = &state.unit_of_work().rbac;
    rbac.override_user_permission(ben, "libraries:scan", true, ben, None)
        .await?;
    let films: Uuid = sqlx::query_scalar(
        "WITH policy AS ( \
             UPDATE account_content_policies SET all_libraries = false \
             WHERE account_id = $1 \
         ) \
         INSERT INTO libraries (id, name, library_type, paths) \
         VALUES (gen_random_uuid(), 'Films', 'movies', '{/films}') \
         RETURNING id",
    )
    .bind(ben)
    .fetch_one(&pool)
    .await?;
    let (ben, anna) = (format!("Bearer {token}"), console.bearer.clone());
    let only_films = format!("{REVIEW}?library={films}");
    for (who, path, counts) in [
        (&ben, REVIEW, false),
        (&anna, only_films.as_str(), false),
        (&anna, REVIEW, true),
    ] {
        let answer = server.get(path).add_header("authorization", who).await;
        answer.assert_status_ok();
        let looked: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM review_looked)")
                .fetch_one(&pool)
                .await?;
        assert_eq!(looked, counts, "{path}");
    }
    Ok(())
}
