//! Files with awkward names go through a real scan. Every doubtful one waits
//! for somebody with the right reason, and no clear one does.

use Group::{Doubtful, Unmatched, Unreadable};
use Title::{Always, Before, Never, Now, Wrong};
use anyhow::{Context, Result, ensure};
use ferrex_console::{
    libraries::Kind,
    review::{
        CASE, Case, DECIDE, Decided, Decision, Group, Item, REVIEW, Review,
        Verdict,
    },
};
use ferrex_core::{
    database::repositories::match_decisions::MatchDecisions,
    domain::scan::actors::provider::choice::Catalog,
};
use ferrex_server::infra::matches::Grader;
use scanned::{Scanned, film};
use serde_json::json;
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::Arc,
};

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

/// Which title a file has after a scan. Before is when Ferrex did not keep
/// why a title fits: whatever it found then, it has to find now, unless that
/// was wrong.
#[derive(Clone, Copy)]
enum Title {
    /// This one, now and before.
    Always(&'static str),
    /// This one. It had none before.
    Now(&'static str),
    /// None. It had this one before, although its file and its folder say two.
    Before(&'static str),
    /// None. It had this one before, which is another film.
    Wrong(&'static str),
    /// None, now and before.
    Never,
}

/// What Review says about a file or its folder.
type Said = Option<(Group, &'static str)>;
type Row = (&'static str, Title, Said);

const TITLE_ONLY: Said = Some((Doubtful, "Only the title fits"));
const TWO_NAMES: Said = Some((Unmatched, "File and folder disagree"));
const LINKS: Said = Some((
    Unreadable,
    "Ferrex does not follow the links in this folder",
));

const FALL: &str = "The Fall/The Fall.mkv";
const NOTES: &str = "Papers/notes.txt";
const BELOW: &str = "Old Films/Rocky Set/Rocky.mkv";
const DAMAGED: &str = "1917 (2019)/1917.mkv";
const EMPTY: &str = "Rocky (1976)/Rocky.mkv";
const OFFICE: &str = "The Office/Season 1/The Office S01E01.mkv";
const LINKED_FILM: &str = "Dune (2021)/Dune 4K.mkv";
const LINKED_SEASON: &str = "The Office (2010)/Season 2";
const LINKED_FOLDER: &str = "On Another Disk";
/// Stands for all links in a folder, which have a line of their own.
const ALL_LINKS: &str = "*";

const FILMS: &[Row] = &[
    // Their names say the title and the year, each in its own way.
    ("Dune (1984)/Dune (1984).mkv", Always("Dune (1984)"), None),
    ("Rocky.1976.720p.mkv", Always("Rocky (1976)"), None),
    ("The_Fall_2019_720p.mkv", Always("The Fall (2019)"), None),
    (
        "The Fall (2006) [1080p]/The.Fall.2006.1080p.BluRay.x264-[GRP].mp4",
        Always("The Fall (2006)"),
        None,
    ),
    (
        "Night.Train.Home.1961.1080p.BluRay.x264-GRP/\
         Night.Train.Home.1961.1080p.BluRay.x264-GRP.mkv",
        Always("Night Train Home (1961)"),
        None,
    ),
    (
        "The.Fall.2006.720p.WEB-DL.AAC2.0.H.264-GRP/grp-tf720.mkv",
        Now("The Fall (2006)"),
        None,
    ),
    (
        "Rocky.1976.Remastered.2160p.UHD.BluRay.x265.10bit.HDR-GRP.mkv",
        Now("Rocky (1976)"),
        None,
    ),
    // Its apostrophe is missing.
    (
        "Oceans.Eleven.2001.1080p.BluRay.x264-GRP.mkv",
        Now("Ocean's Eleven (2001)"),
        None,
    ),
    // Something else is in front of the title or right behind it.
    ("01. Rocky (1976).mkv", Now("Rocky (1976)"), None),
    ("1984 - Dune.mkv", Now("Dune (1984)"), None),
    (
        "www.Site.org - The Fall (2019).mkv",
        Now("The Fall (2019)"),
        None,
    ),
    (
        "Night.Train.Home.Directors.Cut.1961.1080p.BluRay.x264-GRP.mkv",
        Now("Night Train Home (1961)"),
        None,
    ),
    (
        "Rocky.German.DL.1080p.BluRay.x264-GRP.mkv",
        Now("Rocky (1976)"),
        TITLE_ONLY,
    ),
    // The folder says something else, or several films are in it.
    (
        "Old Films/Dune.1984.1080p.BluRay.mkv",
        Always("Dune (1984)"),
        None,
    ),
    (
        "Blade Runner/Blade Runner (1982).mkv",
        Always("Blade Runner (1982)"),
        None,
    ),
    (
        "Blade Runner/Blade Runner 2049 (2017).mkv",
        Always("Blade Runner 2049 (2017)"),
        None,
    ),
    (
        "The Fall (2006-2019) 1080p/The Fall (2006).mkv",
        Always("The Fall (2006)"),
        None,
    ),
    (
        "The Fall (2006-2019) 1080p/The Fall 2.mkv",
        Never,
        Some((Unmatched, "Nothing found")),
    ),
    (
        "Rocky 1-3 (1976-1982) [1080p]/Rocky.mkv",
        Always("Rocky (1976)"),
        TITLE_ONLY,
    ),
    (
        "2012/Rocky part 1.mkv",
        Wrong("2012 (2009)"),
        Some((Unmatched, "Nothing found")),
    ),
    // Only the folder says which film it is.
    (
        "Dune (1984) + Extras (1080p x265)/Dune.mkv",
        Now("Dune (1984)"),
        None,
    ),
    (
        "Blade Runner (1982)/disc 1.mkv",
        Always("Blade Runner (1982)"),
        None,
    ),
    (
        "Blade Runner (1982)/Blade.Runner.The.Final.Cut.2007.mkv",
        Always("Blade Runner (1982)"),
        None,
    ),
    // The title looks like a year.
    ("1917.2019.1080p.mkv", Always("1917 (2019)"), None),
    ("2012 (2009)/2012.mkv", Always("2012 (2009)"), None),
    (
        "Blade Runner 2049.mkv",
        Now("Blade Runner 2049 (2017)"),
        TITLE_ONLY,
    ),
    // The year is one off, or wrong.
    ("Dune (2020)/Dune (2020).mkv", Always("Dune (2021)"), None),
    (
        "Rocky (1990)/Rocky (1990).mkv",
        Never,
        Some((Unmatched, "Nothing fits")),
    ),
    (
        "Rocky (1990) [1080p]/Rocky.mkv",
        Always("Rocky (1976)"),
        Some((Doubtful, "Listed as Rocky (1976)")),
    ),
    // Without a year. TMDB knows two films with some of these titles.
    ("Rocky/Rocky.mkv", Always("Rocky (1976)"), TITLE_ONLY),
    (
        "Dune/Dune.mkv",
        Never,
        Some((Unmatched, "Two films have this title")),
    ),
    (FALL, Never, Some((Unmatched, "Two films have this title"))),
    (
        "The Intouchables/The Intouchables part 1.mkv",
        Always("The Intouchables (2011)"),
        TITLE_ONLY,
    ),
    (
        "Blade Runner 2049/Blade Runner 2049 part 1.mkv",
        Always("Blade Runner 2049 (2017)"),
        TITLE_ONLY,
    ),
    (
        "Night Train/Night Train.mkv",
        Never,
        Some((Unmatched, "Name was cut short")),
    ),
    // What the film is called in Germany.
    (
        "Ziemlich beste Freunde (2011)/Ziemlich beste Freunde.mkv",
        Always("The Intouchables (2011)"),
        None,
    ),
    // TMDB knows no more than the title.
    (
        "Quiet Water/Quiet Water.mkv",
        Always("Quiet Water"),
        TITLE_ONLY,
    ),
    // The file is called like one film, and the folder like another.
    (
        "Dune (1984)/Dune.2021.mkv",
        Before("Dune (1984)"),
        TWO_NAMES,
    ),
    (
        "The.Fall.2006.1080p.BluRay-GRP/Rocky.mkv",
        Before("Rocky (1976)"),
        TWO_NAMES,
    ),
    // Nobody looks for films below the folder of a film.
    (
        BELOW,
        Never,
        Some((Unreadable, "The folder is in the wrong place")),
    ),
    (
        "Rocky Films/Rocky (1976)/Rocky.mkv",
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    (
        "Rocky 1976 Disc/BDMV/STREAM/00001.m2ts",
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    // Nobody follows links. Another line about their folder says so.
    ("Dune (2021)/Dune (2021).mkv", Always("Dune (2021)"), None),
    (LINKED_FILM, Never, LINKS),
    (LINKED_FOLDER, Never, LINKS),
    // What comes along with a film needs no title.
    ("Dune (1984)/Dune (1984)-trailer.mkv", Never, None),
    ("Dune (1984)/sample.mkv", Never, None),
    ("Dune (1984)/Trailers/Dune.mkv", Never, None),
    ("Dune (1984)/Making Of/Worms.mkv", Never, None),
    // No film at all.
    (
        "Extras disc 3.mkv",
        Never,
        Some((Unmatched, "Not a film or episode")),
    ),
    (
        "holiday_export_final.mp4",
        Never,
        Some((Unmatched, "Nothing found")),
    ),
    (
        "The Office S01E02.mkv",
        Never,
        Some((Unreadable, "This is an episode among films")),
    ),
    (
        NOTES,
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    // The name is clear, but nobody can play them.
    (
        DAMAGED,
        Always("1917 (2019)"),
        Some((Unreadable, "The file is damaged or not complete")),
    ),
    // An empty one never gets into the library.
    (EMPTY, Never, Some((Unreadable, "The file is empty"))),
];

const SERIES: &[Row] = &[
    // One or more episodes in a file, each with its number.
    (
        "Lantern Street (1998)/Season 1/Lantern Street S01E01.mkv",
        Always("Lantern Street (1998) S1E1"),
        None,
    ),
    (
        "Lantern Street (1998)/Season 1/1x04.mkv",
        Always("Lantern Street (1998) S1E4"),
        None,
    ),
    (
        "Lantern Street (1998)/Season 2/Lantern Street S02E14E15.mkv",
        Always("Lantern Street (1998) S2E14 S2E15"),
        None,
    ),
    (
        "Lantern Street (1998)/Specials/Lantern Street S00E01.mkv",
        Always("Lantern Street (1998) S0E1"),
        None,
    ),
    (
        "Harbour Lights (1974)/Season 1/Part 2.mkv",
        Always("Harbour Lights (1974) S1E2"),
        None,
    ),
    // One episode in two files.
    (
        "Lantern Street (1998)/Season 2/Lantern Street S02E05 part 1.mkv",
        Always("Lantern Street (1998) S2E5"),
        None,
    ),
    (
        "Lantern Street (1998)/Season 2/Lantern Street S02E05 part 2.mkv",
        Always("Lantern Street (1998) S2E5"),
        None,
    ),
    // Something is wrong with the number.
    (
        "Lantern Street (1998)/Season 1/Lantern Street S01E07.mkv",
        Never,
        Some((Unmatched, "The season has no such episode")),
    ),
    (
        "Lantern Street (1998)/Season 1/Lantern Street S02E03.mkv",
        Never,
        Some((Unmatched, "The folder is for another season")),
    ),
    (
        "Harbour Lights (1974)/Part 1.mkv",
        Never,
        Some((Unmatched, "The name has no episode number")),
    ),
    // Nobody looks for episodes in folders that are no season.
    (
        "Lantern Street (1998)/Lantern.Street.S03.1080p-GRP/S03E01.mkv",
        Never,
        Some((Unreadable, "The folder is not named like a season")),
    ),
    (
        "Lantern Street (1998)/Season 1/Lantern.Street.S01E02-GRP/S01E02.mkv",
        Never,
        Some((Unreadable, "The folder is in the wrong place")),
    ),
    (
        "Lantern Street (1998)/Season 3/BDMV/STREAM/00001.m2ts",
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    ("Lantern Street (1998)/Extras/Interview.mkv", Never, None),
    // A whole series is too deep, and what is beside it changes nothing.
    (
        "Old Shows/Harbour Lights (1974)/Season 1/Part 1.mkv",
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    (
        "Old Shows/Extras/Interview.mkv",
        Never,
        Some((Unreadable, "The folder has no video that fits")),
    ),
    // TMDB knows two series with this title, from 2001 and 2005.
    (
        OFFICE,
        Never,
        Some((Unmatched, "Two series have this title")),
    ),
    (
        "The Office (2002)/Season 1/The Office S01E02.mkv",
        Now("The Office (2001) S1E2"),
        None,
    ),
    (
        "The Office (2010)/Season 1/The Office S01E03.mkv",
        Never,
        Some((Unmatched, "Nothing fits")),
    ),
    (LINKED_SEASON, Never, LINKS),
    (LINKED_FOLDER, Never, LINKS),
    // Nothing says which series it is.
    (
        "Season 1/S01E01.mkv",
        Never,
        Some((Unreadable, "The folder is in the wrong place")),
    ),
];

/// The title of each file, with the year and all its episodes.
const TITLES: &str = "
SELECT file.file_path,
       concat(film.title, to_char(film.release_date, ' (YYYY)'))
FROM media_files file
JOIN movie_metadata film ON film.movie_id = file.media_id
UNION ALL
SELECT file.file_path,
       concat(series.name, to_char(series.first_air_date, ' (YYYY)'),
              string_agg(
                  format(' S%sE%s', episode.season_number,
                         episode.episode_number),
                  '' ORDER BY membership.position))
FROM episode_file_memberships membership
JOIN media_files file ON file.id = membership.file_id
JOIN episode_references episode ON episode.id = membership.episode_id
JOIN series_metadata series ON series.series_id = episode.series_id
GROUP BY file.file_path, series.name, series.first_air_date";

impl Title {
    fn now(self) -> &'static str {
        match self {
            Always(title) | Now(title) => title,
            Before(_) | Wrong(_) | Never => "",
        }
    }
}

impl Scanned {
    fn place(&self, path: &str) -> Result<PathBuf> {
        Ok(Path::new(path).strip_prefix(&self.folder)?.to_owned())
    }

    async fn titles(&self) -> Result<HashMap<PathBuf, String>> {
        let titles: Vec<(String, String)> =
            sqlx::query_as(TITLES).fetch_all(&self.pool).await?;
        let titles = titles.into_iter();
        titles
            .map(|(path, title)| Ok((self.place(&path)?, title)))
            .collect()
    }

    /// Everything that waits in Review.
    async fn listed(&self) -> Result<HashMap<PathBuf, Item>> {
        let mut listed = HashMap::new();
        let groups = Group::ALL.into_iter();
        for group in groups.filter(|one| *one != Group::Decided) {
            let path = format!("{REVIEW}?group={}", group.name());
            let review: Review = self.console.get(&path).await;
            ensure!(review.next.is_none(), "{group:?} has another page");
            for item in review.items {
                let path = self.case(&item).await.file.path;
                let mut place = self.place(&path)?;
                if Some((item.group, &*item.why)) == LINKS {
                    place.push(ALL_LINKS);
                }
                // Pictures do not come without a network.
                if !item.why.contains("artwork") {
                    listed.insert(place, item);
                }
            }
        }
        Ok(listed)
    }

    async fn case(&self, item: &Item) -> Case {
        self.console.get(&CASE.replace("{id}", &item.id)).await
    }

    async fn decide(&self, item: &Item, verdict: Verdict) -> Result<()> {
        let ids = vec![item.id.clone()];
        let decision = json!(Decision { ids, verdict });
        let decided: Decided = self.post(DECIDE, decision).await?;
        ensure!(decided.refused.is_empty(), "{decided:?}");
        Ok(())
    }

    /// Whatever is not as the table says, except for files with another title
    /// that somebody chose.
    async fn surprises(&self, chosen: &[(&str, &str)]) -> Result<Vec<String>> {
        let titles = self.titles().await?;
        let listed = self.listed().await?;
        let (mut surprises, mut known) = (Vec::new(), HashSet::new());
        let films = FILMS.iter().map(|row| ("Films", row));
        let series = SERIES.iter().map(|row| ("Series", row));
        for (kind, &(file, title, said)) in films.chain(series) {
            let mut chosen = chosen.iter();
            let expected = match chosen.find(|(one, _)| *one == file) {
                Some((_, title)) => (*title, None),
                None => (title.now(), said),
            };
            let mut path = Path::new(kind).join(file);
            let found = titles.get(&path).map_or("", String::as_str);
            if self.folder.join(&path).is_symlink() {
                path.set_file_name(ALL_LINKS);
            }
            // The folder of a series waits for all its files.
            let mut places = path.ancestors();
            let place = places.find(|place| listed.contains_key(*place));
            let item = place.map(|place| &listed[place]);
            let is = (found, item.map(|item| (item.group, item.why.as_str())));
            if is != expected {
                surprises.push(format!("{file}: {is:?}"));
            }
            known.extend(place.map(Path::to_owned));
        }
        let more = listed.iter().filter(|(place, _)| !known.contains(*place));
        surprises.extend(more.map(|(place, item)| {
            format!("{}: {:?} {}", place.display(), item.group, item.why)
        }));
        Ok(surprises)
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn every_doubtful_file_waits_for_somebody_and_no_clear_one(
    pool: PgPool,
) -> Result<()> {
    for (file, title, said) in FILMS.iter().chain(SERIES) {
        // There is no other reason to find less than before.
        assert!(!matches!(title, Before(_)) || *said == TWO_NAMES, "{file}");
    }
    let mut desk = Scanned::open(&pool, &[]).await?;
    let films = desk.folder.join("Films");
    let series = desk.folder.join("Series");
    // Nothing is in there yet.
    fs::create_dir_all(films.join("Blade Runner/More/Box"))?;
    for file in [FALL, NOTES, DAMAGED, EMPTY] {
        fs::create_dir_all(films.join(file).parent().context("a folder")?)?;
    }
    // One film with this title takes seven minutes, the other two hours.
    film(&films.join(FALL), 7 * 60)?;
    fs::write(films.join(NOTES), "Buy popcorn")?;
    fs::write(films.join(DAMAGED), "This was a film once")?;
    fs::write(films.join(EMPTY), "")?;
    let elsewhere = desk.folder.join("Elsewhere");
    fs::create_dir_all(&elsewhere)?;
    film(&elsewhere.join("Rocky.mkv"), 1)?;
    let links = [
        (elsewhere.join("Rocky.mkv"), films.join(LINKED_FILM)),
        (elsewhere.clone(), films.join(LINKED_FOLDER)),
        (elsewhere.clone(), series.join(LINKED_SEASON)),
        (elsewhere, series.join(LINKED_FOLDER)),
    ];
    for (target, link) in &links {
        fs::create_dir_all(link.parent().context("a folder")?)?;
        symlink(target, link)?;
    }
    for (kind, rows) in [(Kind::Films, FILMS), (Kind::Series, SERIES)] {
        let folder = desk.folder.join(format!("{kind:?}"));
        let files = rows.iter().map(|row| row.0);
        let new = files.filter(|file| !folder.join(file).exists());
        desk.add(kind, &new.collect::<Vec<_>>()).await?;
    }
    desk.rest().await?;
    let nothing: [String; 0] = [];
    assert_eq!(desk.surprises(&[]).await?, nothing);
    // Whatever is wrong with a file, the server has not failed.
    let failed: Vec<(String, String)> = sqlx::query_as(
        "SELECT path, code FROM media_problems WHERE kind = 'internal' AND resolved_at IS NULL",
    )
    .fetch_all(&pool)
    .await?;
    assert!(failed.is_empty(), "{failed:?}");

    // A closer look prepares everything for people, but decides nothing.
    let state = &desk.console.state;
    let grader = Grader::new(
        MatchDecisions::new(pool.clone()),
        Arc::clone(state.metadata_provider()) as Arc<dyn Catalog>,
        Arc::clone(state.inspector()),
    );
    while grader.round(true).await? > 0 {}
    assert_eq!(desk.surprises(&[]).await?, nothing);
    let listed = desk.listed().await?;
    let fall = &listed[&Path::new("Films").join(FALL)];
    let hint = desk.case(fall).await.hint;
    assert_eq!(hint.as_deref(), Some("The length points to 2019"));
    let library = desk.case(&listed[Path::new("Films/*")]).await.file;
    assert_eq!((&*library.name, &*library.place), ("Films", "Films"));

    desk.decide(fall, Verdict::ChooseBest).await?;
    let office = &listed[Path::new("Series/The Office")];
    desk.decide(office, Verdict::Choose { tmdb: 2316 }).await?;
    desk.rest().await?;
    // The scan has to look at both files again.
    film(&films.join(FALL), 3)?;
    film(&series.join(OFFICE), 3)?;
    desk.scan().await?;
    let chosen = [
        (FALL, "The Fall (2019)"),
        (OFFICE, "The Office (2005) S1E1"),
    ];
    assert_eq!(desk.surprises(&chosen).await?, nothing);

    // Somebody knows of the links in the folder of a series. It waits for a
    // title all the same, and scans still see what is new in there.
    let folder = Path::new("Series/The Office (2010)");
    let (links_here, new) = (folder.join(ALL_LINKS), folder.join("More"));
    fs::create_dir(desk.folder.join(&new))?;
    film(&desk.folder.join(&new).join("Rocky.mkv"), 1)?;
    desk.decide(&listed[&links_here], Verdict::Ignore).await?;
    desk.scan().await?;
    let now = desk.listed().await?;
    assert!(!now.contains_key(&links_here));
    assert_eq!(now[folder].why, "Nothing fits");
    assert_eq!(now[&new].why, "The folder is not named like a season");
    let decided = format!("{REVIEW}?group={}", Group::Decided.name());
    let decided: Review = desk.console.get(&decided).await;
    let mut decided = decided.items.iter();
    assert!(decided.any(|item| item.why == "Links ignored by Anna"));
    desk.decide(&listed[&links_here], Verdict::Undo).await?;
    assert!(desk.listed().await?.contains_key(&links_here));
    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT summary FROM server_changes WHERE summary LIKE '%links%' ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    let expected = [
        "Ignored the links in The Office (2010)",
        "Stopped ignoring the links in The Office (2010)",
    ];
    assert_eq!(recorded, expected);
    // No scan looks at the folder of a library with series itself.
    let library = &listed[Path::new("Series/*")];
    let still = desk.decide(library, Verdict::LookAgain).await;
    let still = still.unwrap_err().to_string();
    assert!(still.contains("does not follow the links"), "{still}");

    // Somebody puts one film where it belongs, and another one far below the
    // folder of a film. That one still has the same things in it as before.
    // The links go away.
    let below = Path::new(BELOW).parent().context("a folder")?;
    fs::rename(films.join(below), films.join("Rocky Set"))?;
    film(&films.join("Blade Runner/More/Box/Rocky.mkv"), 1)?;
    for (_, link) in &links {
        fs::remove_file(link)?;
    }
    desk.scan().await?;
    let listed = desk.listed().await?;
    let why = |place: &Path| {
        let item = listed.get(&Path::new("Films").join(place));
        item.map(|item| item.why.as_str())
    };
    assert_eq!(why(below), None);
    let set = why(Path::new("Rocky Set/Rocky.mkv"));
    assert_eq!(set, Some("Only the title fits"));
    let more = why(Path::new("Blade Runner/More"));
    assert_eq!(more, Some("The folder is in the wrong place"));
    let mut left = listed.values().map(|item| (item.group, &*item.why));
    assert!(left.all(|said| Some(said) != LINKS));
    Ok(())
}
