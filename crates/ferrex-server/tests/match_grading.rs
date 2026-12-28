//! Titles that were in the library before anybody kept why.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ferrex_core::{
    database::repositories::{
        match_decisions::{KeptDecision, MatchDecisions},
        match_hints::{MatchHints, TitleIds},
        match_verdicts::{ChosenTitle, MatchVerdicts, Verdict},
    },
    domain::scan::actors::provider::{
        choice::{Catalog, Found},
        decision::{Decision, Grade, MatchLog, Reason},
        evidence::{About, Fit, ProviderId, Said, Subject, Title},
    },
    infra::media::providers::ProviderError,
    types::LibraryId,
};
use ferrex_server::infra::{matches::Grader, playback::inspector::Inspector};
use ferrex_transcode::tools::Tools;
use serde_json::json;
use sqlx::PgPool;
use std::{path::Path, sync::Arc};
use tempfile::TempDir;
use uuid::Uuid;

/// Knows two films called Dune, and what a series is called in Germany.
struct Shelf;

fn dune(tmdb_id: u64, year: u16, minutes: u32) -> About {
    let title = Title {
        tmdb_id,
        name: "Dune".into(),
        original_name: "Dune".into(),
        year: Some(year),
        ..Title::default()
    };
    About {
        title,
        minutes: Some(minutes),
        spoken: vec!["en".into()],
        ..About::default()
    }
}

#[async_trait]
impl Catalog for Shelf {
    async fn search(
        &self,
        _subject: Subject,
        _name: &str,
        year: Option<u16>,
        _region: Option<&str>,
    ) -> Result<Found, ProviderError> {
        let films = [dune(841, 1984, 137), dune(438631, 2021, 155)];
        let titles = films.into_iter().map(|film| film.title);
        let titles = titles.filter(|film| year.is_none() || film.year == year);
        Ok(Found {
            titles: titles.collect(),
            more: false,
        })
    }

    async fn about(
        &self,
        _subject: Subject,
        tmdb_id: u64,
    ) -> Result<About, ProviderError> {
        match tmdb_id {
            841 => Ok(dune(841, 1984, 137)),
            438631 => Ok(dune(438631, 2021, 155)),
            71446 => Ok(About {
                title: Title {
                    tmdb_id,
                    name: "Money Heist".into(),
                    year: Some(2017),
                    ..Title::default()
                },
                other_names: vec!["Haus des Geldes".into()],
                ..About::default()
            }),
            _ => Err(ProviderError::NotFound),
        }
    }

    async fn number_of(
        &self,
        _subject: Subject,
        _id: &ProviderId,
    ) -> Result<Option<u64>, ProviderError> {
        Ok(None)
    }
}

struct Home {
    pool: PgPool,
    folder: TempDir,
    library: LibraryId,
    matches: MatchDecisions,
}

impl Home {
    async fn new(pool: PgPool, kind: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let library = LibraryId::new();
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,$2,ARRAY[$3])")
            .bind(library.to_uuid()).bind(kind).bind(folder.path().to_str().unwrap())
            .execute(&pool).await.unwrap();
        let matches = MatchDecisions::new(pool.clone());
        Self {
            pool,
            folder,
            library,
            matches,
        }
    }

    /// The library as after a restart.
    fn grader(&self) -> Grader {
        let tools = Tools::new("no-ffmpeg", "no-ffprobe");
        let inspector = Inspector::new(tools, self.pool.clone());
        let matches = MatchDecisions::new(self.pool.clone());
        Grader::new(matches, Arc::new(Shelf), Arc::new(inspector))
    }

    fn path(&self, name: &str) -> String {
        self.folder.path().join(name).display().to_string()
    }

    /// Puts a file into the library that has this film.
    async fn file(&self, name: &str, film: Uuid) -> Uuid {
        let path = self.path(name);
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(&path, b"synthetic").unwrap();
        sqlx::query_scalar("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,'movie',$3,$3,9) RETURNING id")
            .bind(self.library.to_uuid())
            .bind(film)
            .bind(path)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn film(
        &self,
        name: &str,
        tmdb_id: i64,
        title: &str,
        date: &str,
        minutes: i32,
    ) -> (Uuid, Uuid) {
        let film = Uuid::now_v7();
        let file = self.file(name, film).await;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)")
            .bind(film).bind(self.library.to_uuid()).bind(file).bind(tmdb_id).bind(title)
            .execute(&self.pool).await.unwrap();
        let poster = self.poster("movie", film).await;
        sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,release_date,runtime,primary_poster_image_id) VALUES($1,$2,1,$3,$4,$5::date,$6,$7)")
            .bind(film).bind(self.library.to_uuid()).bind(tmdb_id).bind(title).bind(date).bind(minutes).bind(poster)
            .execute(&self.pool).await.unwrap();
        sqlx::query("INSERT INTO movie_spoken_languages(movie_id,library_id,batch_id,iso_639_1,name) SELECT id,library_id,batch_id,'en','English' FROM movie_references WHERE id=$1")
            .bind(film).execute(&self.pool).await.unwrap();
        (film, file)
    }

    async fn poster(&self, kind: &str, of: Uuid) -> Uuid {
        sqlx::query_scalar("INSERT INTO tmdb_image_variants(image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES('poster',$1,$2,$3::media_type,1,1,0,0) RETURNING id")
            .bind(format!("/{}.jpg", of.simple())).bind(of).bind(kind)
            .fetch_one(&self.pool).await.unwrap()
    }

    /// Puts the folder of a series into the library.
    async fn series(
        &self,
        folder: &str,
        tmdb_id: i64,
        title: &str,
        date: &str,
    ) -> Uuid {
        std::fs::create_dir(self.path(folder)).unwrap();
        let series: Uuid = sqlx::query_scalar("INSERT INTO series(library_id,tmdb_id,title) VALUES($1,$2,$3) RETURNING id")
            .bind(self.library.to_uuid()).bind(tmdb_id).bind(title)
            .fetch_one(&self.pool).await.unwrap();
        let poster = self.poster("series", series).await;
        sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,first_air_date,primary_poster_image_id) VALUES($1,$2,$3,$4::date,$5)")
            .bind(series).bind(tmdb_id).bind(title).bind(date).bind(poster)
            .execute(&self.pool).await.unwrap();
        sqlx::query("INSERT INTO series_scan_state(library_id,series_root_path,status,series_id) VALUES($1,$2,'resolved',$3)")
            .bind(self.library.to_uuid()).bind(self.path(folder)).bind(series)
            .execute(&self.pool).await.unwrap();
        series
    }

    /// Adds the first episodes, which are this long at TMDB, and returns their
    /// files.
    async fn episodes(
        &self,
        series: Uuid,
        count: i16,
        minutes: i32,
    ) -> Vec<Uuid> {
        let season: Uuid = sqlx::query_scalar("INSERT INTO season_references(library_id,series_id,season_number,tmdb_series_id) SELECT library_id,id,1,tmdb_id FROM series WHERE id=$1 RETURNING id")
            .bind(series).fetch_one(&self.pool).await.unwrap();
        let mut files = Vec::new();
        for number in 1..=count {
            let episode = Uuid::now_v7();
            let file: Uuid = sqlx::query_scalar("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,'episode',$3,$3,9) RETURNING id")
                .bind(self.library.to_uuid()).bind(episode)
                .bind(self.path(&format!("S01E{number:02}.mkv")))
                .fetch_one(&self.pool).await.unwrap();
            sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) SELECT $1,series_id,id,$2,1,$3,tmdb_series_id FROM season_references WHERE id=$4")
                .bind(episode).bind(file).bind(number).bind(season)
                .execute(&self.pool).await.unwrap();
            sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,runtime) VALUES($1,$2,$3)")
                .bind(episode).bind(i64::from(number)).bind(minutes)
                .execute(&self.pool).await.unwrap();
            files.push(file);
        }
        files
    }

    /// Somebody looked into the file as it is now.
    async fn inspected(&self, file: Uuid, minutes: f64, language: &str) {
        let facts = json!({
            "container": "matroska", "duration": minutes * 60.0, "video": [],
            "audio": [{
                "index": 1, "codec": "aac", "channels": 2,
                "sample_rate": 48000, "language": language,
            }],
        });
        sqlx::query("INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,facts) SELECT id,file_size,0,1,true,$2 FROM media_files WHERE id=$1 ON CONFLICT(media_file_id) DO UPDATE SET source_size=EXCLUDED.source_size,facts=EXCLUDED.facts,failure=NULL,retry_at=NULL,inspected_at=now()")
            .bind(file).bind(facts).execute(&self.pool).await.unwrap();
    }

    /// Nobody could look into the file as it is now, but that may change soon.
    async fn not_inspected(&self, file: Uuid) {
        sqlx::query("INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,failure,retry_at) SELECT id,file_size,0,1,true,'The file was being written',now()+interval '10 minutes' FROM media_files WHERE id=$1 ON CONFLICT(media_file_id) DO UPDATE SET source_size=EXCLUDED.source_size,facts=NULL,failure=EXCLUDED.failure,retry_at=EXCLUDED.retry_at,inspected_at=now()")
            .bind(file).execute(&self.pool).await.unwrap();
    }

    async fn about(&self, name: &str) -> KeptDecision {
        let found = self.matches.about(self.library, &self.path(name)).await;
        found.unwrap().unwrap()
    }

    /// Everything that clients compare to see whether a title changed.
    async fn versions(&self) -> Vec<(DateTime<Utc>, Option<i64>)> {
        sqlx::query_as("SELECT film.updated_at, batch.version FROM movie_references film LEFT JOIN movie_reference_batches batch USING (library_id, batch_id) ORDER BY film.id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

fn verdict(kept: &KeptDecision) -> (Grade, &[Reason]) {
    (kept.decision.grade, &kept.decision.reasons)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_the_library_has_is_graded_once_and_stays_as_it_is(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let right = "Dune (2021)/film.mkv";
    let (dune, file) =
        home.film(right, 438631, "Dune", "2021-09-15", 155).await;
    // This file got the wrong Dune.
    let wrong = "Dune (1984)/film.mkv";
    home.file(wrong, dune).await;
    let (_, rocky) = home
        .film("Rocky/film.mkv", 1366, "Rocky", "1976-11-21", 120)
        .await;
    let loose = "Alien.1979.1080p.mkv";
    home.film(loose, 348, "Alien", "1979-05-25", 117).await;
    let away = "Heat (1995)/film.mkv";
    home.film(away, 949, "Heat", "1995-12-15", 171).await;
    std::fs::remove_file(home.path(away)).unwrap();
    let before = home.versions().await;

    // Without the catalog, names and years are compared.
    let grader = home.grader();
    assert_eq!(grader.round(false).await.unwrap(), 4);
    for fine in [right, loose] {
        assert_eq!(home.about(fine).await.decision.grade, Grade::Sure);
    }
    let doubtful = home.about(wrong).await;
    let reasons = &[Reason::YearDiffers][..];
    assert_eq!(verdict(&doubtful), (Grade::Doubtful, reasons));
    let reasons = &[Reason::TitleOnly][..];
    let only_title = home.about("Rocky/film.mkv").await;
    assert_eq!(verdict(&only_title), (Grade::Doubtful, reasons));
    let path = home.path(away);
    let nothing = home.matches.about(home.library, &path).await.unwrap();
    assert_eq!(nothing, None, "its disk is away");

    // Once files were looked into, that counts too.
    home.inspected(rocky, 119.2, "eng").await;
    home.inspected(file, 45.0, "eng").await;
    let grader = home.grader();
    assert_eq!(grader.round(true).await.unwrap(), 3);
    let reasons = &[Reason::TitleAndLength][..];
    let settled = home.about("Rocky/film.mkv").await;
    assert_eq!(verdict(&settled), (Grade::Likely, reasons));
    let too_short = home.about(right).await.decision;
    assert_eq!(too_short.reasons, [Reason::LengthDiffers]);
    assert_eq!(too_short.said.spoken, ["en"]);
    // People get every title to choose from, with its length.
    let titles: Vec<_> = too_short
        .candidates
        .iter()
        .map(|one| (one.tmdb_id, one.minutes, one.fits.length))
        .collect();
    assert_eq!(
        titles,
        [
            (438631, Some(155), Fit::Different),
            (841, Some(137), Fit::Different),
        ]
    );
    assert_eq!(too_short.media_id, Some(dune));

    assert_eq!(home.grader().round(true).await.unwrap(), 0, "all is done");
    assert_eq!(home.versions().await, before);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_plays_the_file_that_is_as_long_as_it_is(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let name = "Dune (2021)/Dune.mkv";
    let (film, whole) =
        home.film(name, 438631, "Dune", "2021-09-15", 155).await;
    let promo = home.file("Dune (2021)/Dune Promo.mkv", film).await;
    let plays = async |file: Option<Uuid>| -> Uuid {
        sqlx::query_scalar("UPDATE movie_references SET file_id=COALESCE($1,file_id) RETURNING file_id")
            .bind(file)
            .fetch_one(&home.pool)
            .await
            .unwrap()
    };
    // The last file that a scan stored is the one that plays.
    assert_eq!(plays(Some(promo)).await, promo);
    let whole_films = async || home.matches.play_whole_films().await.unwrap();
    assert_eq!(whole_films().await, 0, "nobody knows how long they are");
    home.inspected(promo, 2.5, "eng").await;
    home.inspected(whole, 60.0, "eng").await;
    assert_eq!(whole_films().await, 0, "that one is not whole either");
    home.inspected(whole, 152.0, "eng").await;
    assert_eq!(whole_films().await, 1);
    assert_eq!(plays(None).await, whole);
    assert_eq!(whole_films().await, 0);

    // The scan graded both.
    home.grader().round(false).await.unwrap();
    let short = home.matches.short_films(10).await.unwrap();
    let short: Vec<_> = short
        .iter()
        .map(|kept| (&kept.decision.path, kept.decision.said.minutes))
        .collect();
    let there = home.path("Dune (2021)/Dune Promo.mkv");
    assert_eq!(short, [(&there, Some(3))]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn names_that_downloads_have_raise_no_doubts(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let release = "Night.Train.Home.1961.1080p.BluRay.x264-GRP";
    let release = format!("{release}/{release}.mkv");
    for (name, tmdb_id, title, date) in [
        (release.as_str(), 91961, "Night Train Home", "1961-02-03"),
        (
            "The.Fall.2006.720p.WEB-DL-GRP/grp-tf720.mkv",
            14784,
            "The Fall",
            "2006-10-27",
        ),
        (
            "The Fall/The Fall (2019).mkv",
            621191,
            "The Fall",
            "2019-10-20",
        ),
        // Several films in one folder.
        ("Rocky Films/Rocky (1976).mkv", 1366, "Rocky", "1976-11-21"),
        (
            "Rocky Films/Rocky II (1979).mkv",
            1367,
            "Rocky II",
            "1979-06-15",
        ),
        (
            "Runner.1982-2017.1080p-GRP/Blade.Runner.2049.2017.mkv",
            335984,
            "Blade Runner 2049",
            "2017-10-04",
        ),
        // What follows the year is about the release.
        (
            "Alien (1979)/Alien.1979.Remastered.mkv",
            348,
            "Alien",
            "1979-05-25",
        ),
        ("Heat.1995.Remastered.1080p.mkv", 949, "Heat", "1995-12-15"),
        // Nothing says the year, but the length is right.
        ("For Kids/Cars.mkv", 920, "Cars", "2006-06-08"),
    ] {
        let (_, file) = home.film(name, tmdb_id, title, date, 100).await;
        home.inspected(file, 100.0, "eng").await;
    }
    assert!(home.grader().round(false).await.unwrap() >= 9);
    let doubts: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT path, reasons FROM match_decisions
         WHERE waits_since IS NOT NULL",
    )
    .fetch_all(&home.pool)
    .await
    .unwrap();
    assert_eq!(doubts, []);
    let decided: i64 =
        sqlx::query_scalar("SELECT count(*) FROM match_decisions")
            .fetch_one(&home.pool)
            .await
            .unwrap();
    assert_eq!(decided, 9);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_knows_which_film_it_brought(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let program = MatchHints::new(home.pool.clone(), "film-finder");
    for (folder, tmdb_id, title, date, brought) in [
        ("Dune", 438631, "Dune", "2021-09-15", 438631),
        ("Rocky", 1367, "Rocky II", "1979-06-15", 1366),
        ("The Fall", 14784, "The Fall", "2006-10-27", 14784),
    ] {
        let file = format!("{folder}/film.mkv");
        home.film(&file, tmdb_id, title, date, 120).await;
        let ids = TitleIds {
            tmdb: Some(brought),
            ..TitleIds::default()
        };
        let folder = home.path(folder);
        program.hint(Path::new(&folder), &ids).await.unwrap();
    }
    let nfo = "<movie><tmdbid>621191</tmdbid></movie>";
    std::fs::write(home.path("The Fall/film.nfo"), nfo).unwrap();
    assert_eq!(home.grader().round(false).await.unwrap(), 3);
    // Its name does not say which of the two it is.
    let dune = home.about("Dune/film.mkv").await;
    assert_eq!(verdict(&dune), (Grade::Sure, &[][..]));
    let rocky = home.about("Rocky/film.mkv").await.decision;
    assert_eq!(rocky.grade, Grade::Doubtful);
    assert_eq!(rocky.reasons[0], Reason::IdDiffers);
    // The file beside this one gives another number.
    let fall = home.about("The Fall/film.mkv").await;
    let reasons = &[Reason::IdsConflict][..];
    assert_eq!(verdict(&fall), (Grade::Doubtful, reasons));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_name_does_not_settle_which_film_it_is(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let chosen = ChosenTitle {
        tmdb_id: 438631,
        name: "Dune".into(),
        year: Some(2021),
    };
    let (old, nobody) = (home.path("Dune/old.mkv"), None::<Uuid>);
    let (subject, choose) = (Subject::Film, Verdict::Choose);
    MatchVerdicts::new(home.pool.clone())
        .choose(home.library, subject, &old, choose, &chosen, nobody)
        .await
        .unwrap();
    // A program brought the other one, and has renamed it since.
    let ids = TitleIds {
        tmdb: Some(841),
        ..TitleIds::default()
    };
    MatchHints::new(home.pool.clone(), "film-finder")
        .hint(Path::new(&home.path("Dune")), &ids)
        .await
        .unwrap();
    let new = "Dune/new.mkv";
    let (_, file) = home.film(new, 841, "Dune", "1984-12-14", 137).await;
    home.inspected(file, 137.0, "eng").await;

    assert_eq!(home.grader().round(true).await.unwrap(), 3);
    let dune = home.about(new).await;
    let reasons = &[Reason::IdsConflict][..];
    assert_eq!(verdict(&dune), (Grade::Doubtful, reasons));
    // People get both to choose from.
    let candidates = dune.decision.candidates.iter().map(|one| one.tmdb_id);
    assert_eq!(candidates.collect::<Vec<_>>(), [841, 438631]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_is_known_by_its_name_in_another_country(pool: PgPool) {
    let home = Home::new(pool, "tvshows").await;
    let folder = "Haus des Geldes (2017)";
    home.series(folder, 71446, "Money Heist", "2017-05-02")
        .await;

    // The library did not keep that name.
    let grader = home.grader();
    assert_eq!(grader.round(false).await.unwrap(), 1);
    let doubtful = home.about(folder).await;
    let reasons = &[Reason::TitleDiffers][..];
    assert_eq!(verdict(&doubtful), (Grade::Doubtful, reasons));
    // A series with a title waits until its episodes were looked into.
    assert_eq!(grader.round(true).await.unwrap(), 0);
    sqlx::query("UPDATE match_decisions SET measured=true")
        .execute(&home.pool)
        .await
        .unwrap();
    assert_eq!(grader.round(true).await.unwrap(), 1);
    let settled = home.about(folder).await;
    let reasons = &[Reason::OtherTitle][..];
    assert_eq!(verdict(&settled), (Grade::Likely, reasons));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_newer_decision_is_not_written_over(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let decision = |year| {
        Decision::of_known(
            home.library,
            Subject::Film,
            home.path("film.mkv"),
            Uuid::now_v7(),
            Said::default(),
            &dune(841, year, 137),
        )
    };
    home.matches.keep(&decision(1984)).await.unwrap();
    let mut late = home.about("film.mkv").await;
    let newer = decision(1985);
    home.matches.keep(&newer).await.unwrap();
    late.decision.compared = true;
    home.matches.refine(&late).await.unwrap();
    home.matches.add(&late.decision).await.unwrap();
    assert_eq!(home.about("film.mkv").await.decision, newer);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_is_measured_when_its_present_file_was_read(pool: PgPool) {
    let home = Home::new(pool, "movies").await;
    let name = "Rocky/film.mkv";
    let (_, file) = home.film(name, 1366, "Rocky", "1976-11-21", 120).await;
    home.inspected(file, 45.0, "eng").await;
    // Meanwhile a scan has found a better file in its place.
    sqlx::query("UPDATE media_files SET file_size=10,updated_at=now()+interval '1 minute'")
        .execute(&home.pool)
        .await
        .unwrap();
    let grader = home.grader();
    assert_eq!(grader.round(true).await.unwrap(), 1);
    assert!(!home.about(name).await.decision.measured);
    home.not_inspected(file).await;
    assert_eq!(grader.round(true).await.unwrap(), 0);
    assert!(!home.about(name).await.decision.measured);

    // Nobody waits for that longer than a day.
    sqlx::query(
        "UPDATE match_decisions SET decided_at=decided_at-interval '25 hours'",
    )
    .execute(&home.pool)
    .await
    .unwrap();
    assert_eq!(grader.round(true).await.unwrap(), 1);
    let prepared = home.about(name).await.decision;
    assert_eq!((prepared.measured, prepared.compared), (false, true));
    home.inspected(file, 119.2, "eng").await;
    assert_eq!(grader.round(true).await.unwrap(), 1);
    let reasons = &[Reason::TitleAndLength][..];
    let settled = home.about(name).await;
    assert_eq!(verdict(&settled), (Grade::Likely, reasons));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_few_episodes_tell_how_long_those_of_a_series_are(pool: PgPool) {
    let home = Home::new(pool, "tvshows").await;
    let folder = "Money Heist (2017)";
    let series = home
        .series(folder, 71446, "Money Heist", "2017-05-02")
        .await;
    let files = home.episodes(series, 3, 50).await;
    let grader = home.grader();
    assert_eq!(grader.round(false).await.unwrap(), 1);
    assert_eq!(home.about(folder).await.decision.grade, Grade::Sure);
    for file in &files {
        home.not_inspected(*file).await;
    }
    assert_eq!(grader.round(false).await.unwrap(), 0);
    // One is enough if there is nothing to learn from the others now.
    home.inspected(files[0], 25.0, "spa").await;
    assert_eq!(grader.round(false).await.unwrap(), 1);
    let too_short = home.about(folder).await;
    let reasons = &[Reason::LengthDiffers][..];
    assert_eq!(verdict(&too_short), (Grade::Doubtful, reasons));
}
