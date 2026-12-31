//! Somebody moves films and series to another folder, disk or library.

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use axum::http::{Method, StatusCode};
use chrono::Utc;
use ferrex_console::{
    health::{Health, LOOK_AGAIN},
    libraries::{Draft, Edit, Kind, LIBRARIES, LIBRARY, Libraries, Wanted},
    review::{DECIDE, Decided, Decision, Group, Item, REVIEW, Review, Verdict},
};
use ferrex_core::{
    api::routes::v1::libraries::{COLLECTION, ITEM},
    database::repositories::media::PostgresMediaRepository,
    domain::scan::orchestration::missing::MissingMediaSettler,
    types::LibraryId,
};
use ferrex_server::infra::needs;
use scanned::Scanned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, os::unix::fs::symlink, sync::Arc, time::Duration};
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

/// The library of a title, its numbers at TMDB, and its file.
type Title = (String, String, String);

const MISSED: &str = "is_available AND missing_since IS NOT NULL";
const AWAY: &str = "NOT is_available OR missing_since IS NOT NULL";
/// While somebody still knows what was in the first folders. The look at the
/// end of a scan forgets that last.
const KNOWN: &str = "EXISTS (SELECT FROM scan_cursors WHERE folder_path_norm ~ '/(Films|Series)(/|$)')";
/// While a scan runs, or is paused.
const SCANS: &str =
    "EXISTS (SELECT FROM library_scan_runs WHERE terminal_at IS NULL)";

impl Scanned {
    /// Films and series that are all scanned. For one of each, somebody had to
    /// choose the title. Both libraries have a second folder with a note, as an
    /// empty one could belong to a share that is off.
    async fn with_choices(pool: &PgPool) -> Result<Self> {
        let films = [
            "1917 (2019)/1917 (2019).mkv",
            "Dune/Dune.mkv",
            "Rocky (1976)/Rocky (1976).mkv",
        ];
        let series = [
            "The Office/Season 1/The Office S01E01.mkv",
            "The Office/Season 1/The Office S01E02.mkv",
        ];
        let libraries: [(Kind, &[&str]); 2] =
            [(Kind::Films, &films), (Kind::Series, &series)];
        let desk = Self::open(pool, &libraries).await?;
        for (library, name) in [(0, "Other films"), (1, "Other series")] {
            desk.note(name)?;
            desk.save(library, &[Edit::Take(desk.path(name))]).await?;
        }
        for (name, tmdb) in [("Dune", 841), ("The Office", 2996)] {
            desk.choose(name, tmdb).await?;
        }
        desk.rest().await?;
        assert_eq!(desk.titles().await?.len(), 5);
        Ok(desk)
    }

    fn path(&self, name: &str) -> String {
        self.folder.join(name).display().to_string()
    }

    /// Puts a file that is no film into a folder.
    fn note(&self, name: &str) -> Result<()> {
        let folder = self.folder.join(name);
        fs::create_dir_all(&folder)?;
        Ok(fs::write(folder.join("notes.txt"), "for me")?)
    }

    /// Changes a library as the form in the console does.
    async fn save(&self, library: usize, edits: &[Edit]) -> Result<()> {
        let all: Libraries = self.console.get(LIBRARIES).await;
        let library = all.library(self.libraries[library]);
        let library = library.context("a library")?;
        let mut form = Draft::of(library);
        for edit in edits {
            form.edit(edit.clone());
        }
        let wanted = form.wanted().map_err(Error::msg)?;
        let path = LIBRARY.replace("{id}", &library.id.to_string());
        let request = self.console.server.method(Method::PUT, &path);
        let request = request.json(&wanted);
        let answer = request
            .add_header("authorization", &self.console.bearer)
            .await;
        let status = answer.status_code();
        ensure!(status == StatusCode::OK, "{status} {}", answer.text());
        Ok(())
    }

    /// Begins to look through the first library again, and waits then.
    async fn pause(&self) -> Result<()> {
        let scans = self.console.state.scan_control();
        let library = LibraryId(self.libraries[0]);
        let scan = scans.scan_anew(library).await;
        let scan = scan.map_err(|error| anyhow!(error.message()))?.scan_id;
        let paused = scans.pause_scan(library, &scan).await;
        paused.map_err(|error| anyhow!(error.message()))?;
        Ok(())
    }

    /// Nobody has chosen a title any more, so the libraries only keep them. The
    /// names of two of them can mean others as well.
    async fn forget_choices(&self) -> Result<()> {
        let forget = sqlx::query("DELETE FROM match_verdicts");
        forget.execute(&self.pool).await?;
        Ok(())
    }

    /// What Ferrex has no title for.
    async fn asks(&self) -> Vec<Item> {
        let path = format!("{REVIEW}?group={}", Group::Unmatched.name());
        self.console.get::<Review>(&path).await.items
    }

    /// Says which film or series it is as soon as Ferrex asks.
    async fn choose(&self, name: &str, tmdb: u64) -> Result<()> {
        for _ in 0..600 {
            let mut items = self.asks().await.into_iter();
            if let Some(item) = items.find(|item| item.name == name) {
                let decision = Decision {
                    ids: vec![item.id],
                    verdict: Verdict::Choose { tmdb },
                };
                let said: Decided = self.post(DECIDE, json!(decision)).await?;
                ensure!(said.refused.is_empty(), "{:?}", said.refused);
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("nobody asks about {name}")
    }

    /// Everything that can be played.
    async fn titles(&self) -> Result<Vec<Title>> {
        let mut titles: Vec<Title> = sqlx::query_as(
            r#"
            SELECT library.name, film.tmdb_id::text, file.file_path
            FROM movie_references film
            JOIN media_files file
              ON file.id = film.file_id AND file.library_id = film.library_id
            JOIN libraries library ON library.id = film.library_id
            WHERE file.is_available
            UNION ALL
            SELECT library.name,
                   concat_ws(' ', series.tmdb_id, episode.season_number,
                             episode.episode_number),
                   file.file_path
            FROM series
            JOIN episode_references episode ON episode.series_id = series.id
            JOIN media_files file
              ON file.id = episode.file_id
             AND file.library_id = series.library_id
            JOIN libraries library ON library.id = series.library_id
            WHERE file.is_available
            "#,
        )
        .fetch_all(&self.pool)
        .await?;
        let folder = self.path("");
        for (_, _, file) in &mut titles {
            *file = file.replace(&folder, "");
        }
        titles.sort();
        Ok(titles)
    }

    /// Everything else that people have goes by these.
    async fn ids(&self) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM movie_references UNION ALL SELECT id FROM series UNION ALL SELECT id FROM episode_references ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Waits until this is true of so many files. A scan says at its very end
    /// what is missed, and before that it asks five times for its pictures.
    async fn wait(&self, count: i64, files: &str) -> Result<()> {
        let sql = format!("SELECT count(*) FROM media_files WHERE {files}");
        let mut now = 0;
        for _ in 0..1800 {
            now = sqlx::query_scalar(&sql).fetch_one(&self.pool).await?;
            if now == count {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("{files} is true of {now} files, and not of {count}")
    }

    /// Lets everything leave that has been missed for so long.
    async fn settle(&self, grace: Duration) -> Result<()> {
        let files = Arc::new(PostgresMediaRepository::new(self.pool.clone()));
        let settler = MissingMediaSettler::new(files, grace);
        settler.settle(Utc::now()).await?;
        Ok(())
    }

    /// Fails if one of these titles goes, be it only for a moment.
    async fn watch(&self, titles: &[Title], grace: Duration) -> Result<()> {
        loop {
            self.settle(grace).await?;
            let now = self.titles().await?;
            for (_, title, _) in titles {
                let is_there = now.iter().any(|(_, one, _)| one == title);
                ensure!(is_there, "{title} is gone, there is only {now:?}");
            }
            sleep(Duration::from_millis(20)).await;
        }
    }

    /// Does something that no title may go for.
    async fn keeping_all(
        &self,
        grace: Duration,
        work: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        let titles = self.titles().await?;
        tokio::select! {
            done = work => done,
            gone = self.watch(&titles, grace) => gone,
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn titles_leave_with_their_folder_and_come_back_with_it(
    pool: PgPool,
) -> Result<()> {
    let desk = Scanned::with_choices(&pool).await?;
    let (titles, ids) = (desk.titles().await?, desk.ids().await?);
    let folders = ["Films", "Series"].map(|name| desk.path(name));
    for is_gone in [false, true] {
        if is_gone {
            // At its end, the last scan would notice as well what has left.
            desk.wait(0, SCANS).await?;
        }
        for (library, folder) in folders.iter().enumerate() {
            // Somebody can also do that while they have switched it off.
            let leave = [Edit::Leave(folder.clone()), Edit::On(!is_gone)];
            desk.save(library, &leave).await?;
            if is_gone {
                desk.save(library, &[Edit::On(true)]).await?;
            }
        }
        desk.wait(5, MISSED).await?;
        assert_eq!(desk.titles().await?, titles, "they stay for a while");
        if is_gone {
            desk.settle(Duration::ZERO).await?;
            let left = desk.titles().await?;
            assert!(left.is_empty(), "{left:?}");
        }

        for (library, folder) in folders.iter().enumerate() {
            desk.save(library, &[Edit::Take(folder.clone())]).await?;
        }
        desk.wait(0, AWAY).await?;
        assert_eq!(desk.titles().await?, titles);
        assert_eq!(desk.ids().await?, ids);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn everything_moves_to_another_disk_in_one_go(
    pool: PgPool,
) -> Result<()> {
    let desk = Scanned::with_choices(&pool).await?;
    let ids = desk.ids().await?;
    // This one has begun with the old folders.
    desk.pause().await?;
    desk.forget_choices().await?;
    let since = Utc::now();
    let path = |name: &str| desk.folder.join(name);
    for folder in ["New films", "New films/1917 (2019)"] {
        fs::create_dir(path(folder))?;
    }
    for (old, new) in [
        ("Films/Dune", "New films/Dune"),
        // This one gets another name on the way.
        ("Films/Rocky (1976)", "New films/Rocky"),
        ("Series", "New series"),
    ] {
        fs::rename(path(old), path(new))?;
    }
    // Of this one, the old file is still there.
    let copied = "1917 (2019)/1917 (2019).mkv";
    fs::copy(path("Films").join(copied), path("New films").join(copied))?;

    desk.keeping_all(Duration::ZERO, async {
        for (library, old, new) in
            [(0, "Films", "New films"), (1, "Series", "New series")]
        {
            let (old, new) = (desk.path(old), desk.path(new));
            desk.save(library, &[Edit::Leave(old), Edit::Take(new)])
                .await?;
        }
        desk.rest().await?;
        desk.wait(0, KNOWN).await
    })
    .await?;
    let titles: [Title; 5] = [
        ("Films", "1366", "New films/Rocky/Rocky (1976).mkv"),
        ("Films", "530915", "New films/1917 (2019)/1917 (2019).mkv"),
        ("Films", "841", "New films/Dune/Dune.mkv"),
        (
            "Series",
            "2996 1 1",
            "New series/The Office/Season 1/The Office S01E01.mkv",
        ),
        (
            "Series",
            "2996 1 2",
            "New series/The Office/Season 1/The Office S01E02.mkv",
        ),
    ]
    .map(|(library, title, file)| (library.into(), title.into(), file.into()));
    assert_eq!(desk.titles().await?, titles);
    assert_eq!(desk.ids().await?, ids);
    assert_eq!(desk.asks().await, []);
    // Nothing is new, not even the copy.
    desk.wait(0, &format!("discovered_at > '{since}'")).await
}

/// The folder of a share that is off is empty. Nobody knows which films are on
/// it, so those of another folder stay until it is back.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn no_title_leaves_while_a_folder_of_its_library_is_empty(
    pool: PgPool,
) -> Result<()> {
    let film = "1917 (2019)/1917 (2019).mkv";
    let desk = Scanned::open(&pool, &[(Kind::Films, &[film])]).await?;
    desk.rest().await?;
    let titles = desk.titles().await?;
    assert_eq!(titles.len(), 1);
    let (films, share) = (desk.path("Films"), desk.path("Share"));
    fs::create_dir(&share)?;
    let exchange = [Edit::Leave(films.clone()), Edit::Take(share.clone())];
    let refused = desk.save(0, &exchange).await.unwrap_err().to_string();
    let words = format!("The folder {share} is empty. Is its disk connected?");
    assert!(refused.contains(&words), "{refused}");

    // Beside another one it can still be filled.
    for edit in [Edit::Take(share), Edit::Leave(films)] {
        desk.save(0, &[edit]).await?;
    }
    desk.wait(0, SCANS).await?;
    sleep(Duration::from_millis(500)).await;
    desk.wait(0, AWAY).await?;
    assert_eq!(desk.titles().await?, titles);
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(desk.console.state.clone(), stop.clone()));
    let health: Health = desk.post(LOOK_AGAIN, Value::Null).await?;
    stop.cancel();
    let mut needs = health.needs.iter();
    let need = needs.find(|need| need.title == "A folder of Films is empty");
    let why = &need.context("nobody says why")?.detail;
    let words = "Titles of a folder that you took out stay until this one can";
    assert!(why.contains(words), "{why}");

    desk.note("Share")?;
    desk.scan().await?;
    desk.wait(1, MISSED).await
}

/// Until December 2026, scans took links to films. Such a film has the place of
/// its link, so it lies in its library like all others.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_behind_a_link_stays_for_as_long_as_the_link(
    pool: PgPool,
) -> Result<()> {
    let film = "1917 (2019)/1917.mkv";
    let desk = Scanned::open(&pool, &[(Kind::Films, &[film])]).await?;
    desk.rest().await?;
    assert_eq!(desk.titles().await?.len(), 1);
    let (folders, moved) = ([desk.path("Films")], desk.path("1917.mkv"));
    let link = desk.folder.join("Films").join(film);
    fs::rename(&link, &moved)?;
    symlink(&moved, &link)?;

    let files = Arc::new(PostgresMediaRepository::new(pool));
    let settler = MissingMediaSettler::new(files, Duration::ZERO);
    let library = LibraryId(desk.libraries[0]);
    let look = async || -> Result<usize> {
        desk.scan().await?;
        desk.wait(0, SCANS).await?;
        let outside = settler.miss_outside(library, &folders).await?;
        assert_eq!(outside, 0);
        settler.settle(Utc::now()).await?;
        Ok(desk.titles().await?.len())
    };
    assert_eq!(look().await?, 1);
    fs::remove_file(&link)?;
    assert_eq!(look().await?, 0);
    Ok(())
}

/// A file can only be in one library, whatever somebody calls its folder.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn no_folder_is_in_two_libraries(pool: PgPool) -> Result<()> {
    let mut desk = Scanned::open(&pool, &[]).await?;
    for (kind, name) in [(Kind::Films, "Films"), (Kind::Series, "Series")] {
        desk.note(name)?;
        desk.add(kind, &[]).await?;
    }
    // Somebody has moved the films and left a link.
    let (films, moved) = (desk.path("Films"), desk.path("Moved"));
    fs::rename(&films, &moved)?;
    symlink(&moved, &films)?;

    let take = [Edit::Take(moved.clone())];
    let refused = desk.save(1, &take).await.unwrap_err().to_string();
    let words = format!("Films has the folder {films} already");
    assert!(refused.contains(&words), "{refused}");
    // Older apps ask in another way.
    let words = format!("Files in {moved} belong to another library");
    let new = json!({"name": "More films", "library_type": "Movies",
        "paths": [&moved], "start_scan": false});
    let more = json!({"paths": [desk.path("Series"), moved]});
    let series = ITEM.replace("{id}", &desk.libraries[1].to_string());
    for (method, path, body) in [
        (Method::POST, COLLECTION, new),
        (Method::PUT, &*series, more),
    ] {
        let request = desk.console.server.method(method, path).json(&body);
        let bearer = &desk.console.bearer;
        let answer = request.add_header("authorization", bearer).await.text();
        assert!(answer.contains(&words), "{path}: {answer}");
    }
    let folders: Vec<Vec<String>> =
        sqlx::query_scalar("SELECT paths FROM libraries ORDER BY name")
            .fetch_all(&pool)
            .await?;
    assert_eq!(folders, [[films], [desk.path("Series")]]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn folders_go_to_other_libraries_and_come_back(
    pool: PgPool,
) -> Result<()> {
    let mut desk = Scanned::with_choices(&pool).await?;
    for (kind, name) in
        [(Kind::Films, "More films"), (Kind::Series, "More series")]
    {
        desk.note(name)?;
        let wanted = Wanted {
            name: name.into(),
            kind,
            folders: vec![desk.path(name)],
            on: true,
            watches: false,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: false,
            every_minutes: 60,
            seen: None,
        };
        let all: Libraries = desk.post(LIBRARIES, json!(wanted)).await?;
        let new = all.all.iter().find(|one| one.name == name);
        let new = new.context("a library")?.id;
        desk.libraries.push(new);
    }
    let titles = desk.titles().await?;
    let folders = ["Films", "Series"].map(|name| desk.path(name));
    for (from, to, names) in [
        ([0, 1], [2, 3], ["More films", "More series"]),
        ([2, 3], [0, 1], ["Films", "Series"]),
    ] {
        if to == [0, 1] {
            desk.forget_choices().await?;
        }
        for (library, folder) in from.into_iter().zip(&folders) {
            let leave = Edit::Leave(folder.clone());
            desk.save(library, &[leave]).await?;
        }
        desk.wait(5, MISSED).await?;
        // The two scans did not end together.
        sqlx::query("UPDATE media_files SET missing_since = now()")
            .execute(&pool)
            .await?;
        desk.keeping_all(Duration::from_secs(20), async {
            for (library, folder) in to.into_iter().zip(&folders) {
                desk.save(library, &[Edit::Take(folder.clone())]).await?;
            }
            desk.rest().await
        })
        .await?;
        desk.settle(Duration::ZERO).await?;
        let mut expected = titles.clone();
        for (library, _, _) in &mut expected {
            let is_series = library == "Series";
            *library = names[usize::from(is_series)].into();
        }
        assert_eq!(desk.titles().await?, expected);
        assert_eq!(desk.asks().await, []);
    }
    Ok(())
}
