//! What administrators see of a catalogue: every title with where it stands,
//! and what rules do with all of them.
//!
//! Rules come along with each question. So those that nobody has saved yet are
//! answered by the same code as those that count.

use super::rules::Rule;
use crate::{domain::scan::actors::provider::doubt::Evidence, error::Result};
use chrono::DateTime;
use ferrex_model::LibraryId;
use ferrex_sources::offer::{Section, SectionOf};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

/// How far a title gets with the rules for its kind. What counts is the one
/// that gets it furthest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// There is no rule for its kind.
    NoRule,
    /// No rule is about a section that it is in.
    Section,
    /// It is for adults only.
    Adult,
    /// It is in another language.
    Language,
    /// Its picture is too small.
    Small,
    /// The origin does not tell its language.
    NoLanguage,
    /// The origin does not tell its picture.
    NoPicture,
    /// A rule takes it.
    Taken,
}

impl Stage {
    fn of(number: Option<i32>) -> Self {
        match number {
            None => Self::NoRule,
            Some(0) => Self::Section,
            Some(1) => Self::Adult,
            Some(2) => Self::Language,
            Some(3) => Self::Small,
            Some(4) => Self::NoLanguage,
            Some(5) => Self::NoPicture,
            Some(_) => Self::Taken,
        }
    }

    /// The number of it, where a title without a rule has none.
    fn number(self) -> i32 {
        match self {
            Self::NoRule => -1,
            Self::Section => 0,
            Self::Adult => 1,
            Self::Language => 2,
            Self::Small => 3,
            Self::NoLanguage => 4,
            Self::NoPicture => 5,
            Self::Taken => 6,
        }
    }
}

/// Where a title stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A library has a file of it.
    In(LibraryId),
    /// It is wanted, and on its way into one.
    Soon,
    /// It is wanted, and somebody has to say which title it is.
    Unclear,
    /// An administrator has left it out.
    LeftOut,
    /// Nobody wants it. This is what keeps it out.
    Out(Stage),
}

/// What somebody wants to see of a catalogue.
#[derive(Debug, Clone, Default)]
pub struct Asked<'a> {
    pub series: bool,
    /// A part of the title.
    pub words: Option<&'a str>,
    pub section: Option<&'a str>,
    pub only: Option<Only>,
    /// Those alone that this keeps out.
    pub why: Option<Stage>,
    /// The newest first, and not by title.
    pub newest: bool,
    /// The last one of the page before.
    pub after: Option<Uuid>,
}

/// Titles in a certain state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    /// In a library.
    Taken,
    /// Wanted, and waiting for somebody to say which title it is.
    Unclear,
    /// Decided one by one.
    Decided,
    /// Not in a library, and the rules bring it into one.
    Comes,
    /// In a library, and nothing keeps it there.
    Leaves,
    /// In a library, and it stays there.
    Stays,
}

impl Only {
    fn word(self) -> &'static str {
        match self {
            Self::Taken => "taken",
            Self::Unclear => "unclear",
            Self::Decided => "decided",
            Self::Comes => "comes",
            Self::Leaves => "leaves",
            Self::Stays => "stays",
        }
    }
}

/// A title as an administrator sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub id: Uuid,
    pub origin: Uuid,
    pub is_series: bool,
    /// As the origin writes it.
    pub name: String,
    pub title: String,
    pub year: Option<i16>,
    pub language: Option<String>,
    pub height: Option<i32>,
    pub hdr: bool,
    pub adult: bool,
    pub sections: Vec<String>,
    /// Which title it is at TMDB, once somebody has found out.
    pub tmdb_id: Option<i64>,
    /// The number that the origin gives for it.
    pub claim: Option<i64>,
    /// Where the origin says that its poster is.
    pub cover: Option<String>,
    /// The word of an administrator, if there is one.
    pub take: Option<bool>,
    pub standing: Standing,
    /// The first rule that takes it, by its place among them.
    pub rule: Option<usize>,
    pub evidence: Option<Evidence>,
}

/// How many titles somebody sees at once.
pub const PAGE: i64 = 100;

/// Rules as `origin_standing` reads them.
pub(super) fn told(rules: &[Rule]) -> Value {
    let rule = |(place, rule): (usize, &Rule)| {
        // Only the order counts, and it comes back as the rule's number.
        let place = DateTime::from_timestamp(place as i64, 0);
        json!({
            "id": Uuid::nil(), "origin_id": Uuid::nil(),
            "holds": if rule.series { "series" } else { "films" },
            "library_id": rule.library.0, "sections": rule.sections,
            "languages": rule.languages, "min_height": rule.min_height,
            "adult": rule.adult, "unsure": rule.unsure,
            "created_at": place.unwrap_or_default(),
        })
    };
    rules.iter().enumerate().map(rule).collect()
}

/// Words as a part of a title. They stand for themselves, also those that
/// stand for anything in a pattern.
fn pattern(words: Option<&str>) -> Option<String> {
    let words = words.map(str::trim).filter(|words| !words.is_empty())?;
    let plain = words.replace('\\', r"\\");
    let plain = plain.replace('%', r"\%").replace('_', r"\_");
    Some(format!("%{plain}%"))
}

macro_rules! page {
    ($pool:expr, $origin:expr, $rules:expr, $asked:expr, $tail:literal) => {{
        let asked = $asked;
        sqlx::query!(
            r#"
            SELECT (seen.offer).id AS "id!", (seen.offer).name AS "name!",
                   (seen.offer).kind = 'series' AS "is_series!",
                   (seen.offer).title AS "title!", (seen.offer).year,
                   (seen.offer).language, (seen.offer).height,
                   (seen.offer).hdr AS "hdr!", (seen.offer).adult AS "adult!",
                   (seen.offer).sections AS "sections!",
                   (seen.offer).tmdb_id, (seen.offer).tmdb_claim,
                   (seen.offer).cover,
                   (seen.offer).verdict, (seen.offer).evidence,
                   seen.stage, seen.rule, seen.wanted AS "wanted!",
                   seen.unclear AS "unclear!", seen.library
            FROM ferrex.origin_standing($1, $2) seen
            WHERE (seen.offer).kind = CASE WHEN $3 THEN 'series' ELSE 'film' END
              AND ($4::text IS NULL OR (seen.offer).title ILIKE $4)
              AND ($5::text IS NULL OR (seen.offer).sections @> ARRAY[$5])
              AND CASE $6::text
                  WHEN 'taken' THEN seen.library IS NOT NULL
                  WHEN 'unclear' THEN seen.unclear AND seen.library IS NULL
                  WHEN 'decided' THEN (seen.offer).verdict IS NOT NULL
                  WHEN 'comes' THEN seen.wanted AND NOT seen.unclear
                      AND seen.library IS NULL
                  WHEN 'leaves' THEN seen.library IS NOT NULL
                      AND NOT seen.wanted
                  WHEN 'stays' THEN seen.library IS NOT NULL AND seen.wanted
                  ELSE true END
              AND ($9::integer IS NULL OR NOT seen.wanted
                   AND (seen.offer).verdict IS NULL
                   AND coalesce(seen.stage, -1) = $9) "#
                + $tail
                + " LIMIT $8",
            $origin,
            told($rules),
            asked.series,
            pattern(asked.words),
            asked.section,
            asked.only.map(Only::word),
            asked.after,
            PAGE,
            asked.why.map(Stage::number),
        )
        .fetch_all($pool)
        .await?
        .into_iter()
        .map(|row| {
            let standing = match (row.library, row.verdict.as_deref()) {
                (Some(library), _) => Standing::In(LibraryId(library)),
                (None, Some("leave")) => Standing::LeftOut,
                _ if row.unclear => Standing::Unclear,
                _ if row.wanted => Standing::Soon,
                _ => Standing::Out(Stage::of(row.stage)),
            };
            Listed {
                id: row.id,
                origin: $origin,
                is_series: row.is_series,
                name: row.name,
                title: row.title,
                year: row.year,
                language: row.language,
                height: row.height,
                hdr: row.hdr,
                adult: row.adult,
                sections: row.sections,
                tmdb_id: row.tmdb_id,
                claim: row.tmdb_claim,
                cover: row.cover,
                take: row.verdict.map(|verdict| verdict == "take"),
                standing,
                rule: row.rule.and_then(|rule| usize::try_from(rule).ok()),
                evidence: row
                    .evidence
                    .and_then(|known| serde_json::from_value(known).ok()),
            }
        })
        .collect()
    }};
}

/// A page of a catalogue, with where each title stands under these rules.
pub async fn page(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
    asked: &Asked<'_>,
) -> Result<Vec<Listed>> {
    Ok(if asked.newest {
        page!(
            pool,
            origin,
            rules,
            asked,
            r#"AND ($7::uuid IS NULL OR (
                   coalesce((seen.offer).changed_at, (seen.offer).first_seen),
                   (seen.offer).id) < (
                   SELECT coalesce(last.changed_at, last.first_seen), last.id
                   FROM ferrex.origin_offers last WHERE last.id = $7))
               ORDER BY coalesce(
                   (seen.offer).changed_at, (seen.offer).first_seen) DESC,
                   (seen.offer).id DESC"#
        )
    } else {
        page!(
            pool,
            origin,
            rules,
            asked,
            r#"AND ($7::uuid IS NULL OR
                   (lower((seen.offer).title), (seen.offer).id) > (
                   SELECT lower(last.title), last.id
                   FROM ferrex.origin_offers last WHERE last.id = $7))
               ORDER BY lower((seen.offer).title), (seen.offer).id"#
        )
    })
}

/// One title of a catalogue, wherever it is in it.
pub async fn find(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
    offer: Uuid,
) -> Result<Option<Listed>> {
    let series = sqlx::query_scalar!(
        "SELECT kind FROM ferrex.origin_offers
         WHERE id = $1 AND origin_id = $2 AND kind <> 'episode'
           AND withdrawn_at IS NULL",
        offer,
        origin,
    );
    let Some(kind) = series.fetch_optional(pool).await? else {
        return Ok(None);
    };
    let asked = Asked {
        series: kind == "series",
        after: Some(offer),
        ..Asked::default()
    };
    let found: Vec<Listed> = page!(
        pool,
        origin,
        rules,
        &asked,
        "AND (seen.offer).id = $7 ORDER BY 1"
    );
    Ok(found.into_iter().next())
}

/// How many titles a question is about, whatever their state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Numbers {
    pub all: i64,
    /// In a library.
    pub taken: i64,
    /// Waiting for somebody to say which title it is.
    pub unclear: i64,
    /// Decided one by one.
    pub decided: i64,
    /// On the way into a library.
    pub soon: i64,
}

/// Counts what [`page`] would show, and all of its states.
pub async fn numbers(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
    asked: &Asked<'_>,
) -> Result<Numbers> {
    Ok(sqlx::query_as!(
        Numbers,
        r#"
        SELECT count(*) AS "all!",
               count(*) FILTER (WHERE seen.library IS NOT NULL) AS "taken!",
               count(*) FILTER (
                   WHERE seen.unclear AND seen.library IS NULL) AS "unclear!",
               count(*) FILTER (
                   WHERE (seen.offer).verdict IS NOT NULL) AS "decided!",
               count(*) FILTER (
                   WHERE seen.wanted AND NOT seen.unclear
                     AND seen.library IS NULL) AS "soon!"
        FROM ferrex.origin_standing($1, $2) seen
        WHERE (seen.offer).kind = CASE WHEN $3 THEN 'series' ELSE 'film' END
          AND ($4::text IS NULL OR (seen.offer).title ILIKE $4)
          AND ($5::text IS NULL OR (seen.offer).sections @> ARRAY[$5])
        "#,
        origin,
        told(rules),
        asked.series,
        pattern(asked.words),
        asked.section,
    )
    .fetch_one(pool)
    .await?)
}

/// The same for all films at once, and for all series.
pub async fn numbers_of_all(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
) -> Result<[Numbers; 2]> {
    let rows = sqlx::query!(
        r#"
        SELECT (seen.offer).kind = 'series' AS "is_series!", count(*) AS "all!",
               count(*) FILTER (WHERE seen.library IS NOT NULL) AS "taken!",
               count(*) FILTER (
                   WHERE seen.unclear AND seen.library IS NULL) AS "unclear!",
               count(*) FILTER (
                   WHERE (seen.offer).verdict IS NOT NULL) AS "decided!",
               count(*) FILTER (
                   WHERE seen.wanted AND NOT seen.unclear
                     AND seen.library IS NULL) AS "soon!"
        FROM ferrex.origin_standing($1, $2) seen
        GROUP BY 1
        "#,
        origin,
        told(rules),
    );
    let mut all = [Numbers::default(); 2];
    for row in rows.fetch_all(pool).await? {
        all[usize::from(row.is_series)] = Numbers {
            all: row.all,
            taken: row.taken,
            unclear: row.unclear,
            decided: row.decided,
            soon: row.soon,
        };
    }
    Ok(all)
}

/// Every title that a question is about, for a decision about all of them.
pub async fn ids(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
    asked: &Asked<'_>,
) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT (seen.offer).id AS "id!"
        FROM ferrex.origin_standing($1, $2) seen
        WHERE (seen.offer).kind = CASE WHEN $3 THEN 'series' ELSE 'film' END
          AND ($4::text IS NULL OR (seen.offer).title ILIKE $4)
          AND ($5::text IS NULL OR (seen.offer).sections @> ARRAY[$5])
          AND CASE $6::text
              WHEN 'taken' THEN seen.library IS NOT NULL
              WHEN 'unclear' THEN seen.unclear AND seen.library IS NULL
              WHEN 'decided' THEN (seen.offer).verdict IS NOT NULL
              ELSE true END
          AND ($7::integer IS NULL OR NOT seen.wanted
               AND (seen.offer).verdict IS NULL
               AND coalesce(seen.stage, -1) = $7)
        "#,
        origin,
        told(rules),
        asked.series,
        pattern(asked.words),
        asked.section,
        asked.only.map(Only::word),
        asked.why.map(Stage::number),
    )
    .fetch_all(pool)
    .await?)
}

/// A section with how much is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub section: Section,
    pub titles: i64,
    /// In a library.
    pub taken: i64,
    /// Waiting for somebody to say which title it is.
    pub unclear: i64,
    /// On the way into a library.
    pub soon: i64,
}

/// The sections of an origin, in its own order.
pub async fn sections(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
) -> Result<Vec<Counted>> {
    let rows = sqlx::query!(
        r#"
        WITH titles AS (
            SELECT (seen.offer).kind AS kind, listed.under AS key,
                   count(*) AS many,
                   count(*) FILTER (WHERE seen.library IS NOT NULL) AS taken,
                   count(*) FILTER (
                       WHERE seen.unclear AND seen.library IS NULL) AS unclear,
                   count(*) FILTER (
                       WHERE seen.wanted AND NOT seen.unclear
                         AND seen.library IS NULL) AS soon
            FROM ferrex.origin_standing($1, $2) seen
            CROSS JOIN LATERAL unnest((seen.offer).sections) AS listed(under)
            GROUP BY 1, 2
        )
        SELECT section.key, section.holds, section.name,
               coalesce(titles.many, 0) AS "many!",
               coalesce(titles.taken, 0) AS "taken!",
               coalesce(titles.unclear, 0) AS "unclear!",
               coalesce(titles.soon, 0) AS "soon!"
        FROM ferrex.origin_sections section
        LEFT JOIN titles ON titles.key = section.key
         AND titles.kind = CASE section.holds WHEN 'films' THEN 'film'
                                              ELSE 'series' END
        WHERE section.origin_id = $1
        ORDER BY section.holds, section.position
        "#,
        origin,
        told(rules),
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Counted {
            section: Section {
                key: row.key,
                of: match row.holds.as_str() {
                    "films" => SectionOf::Films,
                    _ => SectionOf::Series,
                },
                name: row.name,
            },
            titles: row.many,
            taken: row.taken,
            unclear: row.unclear,
            soon: row.soon,
        })
        .collect())
}

/// How many films and series an origin lists, and how many of them are in a
/// library or wait for somebody.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub films: i64,
    pub series: i64,
    pub films_taken: i64,
    pub series_taken: i64,
    pub episodes_taken: i64,
    pub films_unclear: i64,
    pub series_unclear: i64,
}

/// What there is of an origin.
pub async fn totals(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
) -> Result<Totals> {
    Ok(sqlx::query_as!(
        Totals,
        r#"
        SELECT
            (SELECT count(*) FROM ferrex.origin_offers
             WHERE origin_id = $1 AND kind = 'film'
               AND withdrawn_at IS NULL) AS "films!",
            (SELECT count(*) FROM ferrex.origin_offers
             WHERE origin_id = $1 AND kind = 'series'
               AND withdrawn_at IS NULL) AS "series!",
            taken.films AS "films_taken!", taken.series AS "series_taken!",
            taken.episodes AS "episodes_taken!",
            unclear.films AS "films_unclear!",
            unclear.series AS "series_unclear!"
        FROM (
            SELECT count(*) FILTER (WHERE file.media_type = 'movie') AS films,
                   count(DISTINCT offer.series_id) AS series,
                   count(*) FILTER (WHERE file.media_type = 'episode')
                       AS episodes
            FROM ferrex.media_files file
            LEFT JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
            WHERE file.origin_id = $1 AND file.is_available
        ) taken
        CROSS JOIN (
            SELECT count(*) FILTER (WHERE (seen.offer).kind = 'film') AS films,
                   count(*) FILTER (WHERE (seen.offer).kind = 'series')
                       AS series
            FROM ferrex.origin_standing($1, $2) seen
            -- With this it only looks at the few that nobody was sure about.
            WHERE (seen.offer).matched IN ('doubtful', 'none')
              AND seen.unclear AND seen.library IS NULL
        ) unclear
        "#,
        origin,
        told(rules),
    )
    .fetch_one(pool)
    .await?)
}

/// How many titles of a kind are in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    pub code: String,
    pub is_series: bool,
    pub titles: i64,
}

/// The languages of a catalogue, the most frequent first.
pub async fn languages(pool: &PgPool, origin: Uuid) -> Result<Vec<Language>> {
    Ok(sqlx::query_as!(
        Language,
        r#"
        SELECT language AS "code!", kind = 'series' AS "is_series!",
               count(*) AS "titles!"
        FROM ferrex.origin_offers
        WHERE origin_id = $1 AND kind <> 'episode' AND withdrawn_at IS NULL
          AND language IS NOT NULL
        GROUP BY language, kind
        ORDER BY 3 DESC, 1
        "#,
        origin,
    )
    .fetch_all(pool)
    .await?)
}

/// What rules do with a catalogue as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effect {
    pub films: Side,
    pub series: Side,
    /// How many titles each rule brings. One that several take counts for the
    /// first of them, and one that somebody picked for none.
    pub rules: Vec<i64>,
    /// Of what comes in or is there, titles that this server has itself.
    pub own: i64,
}

/// The same for films or for series.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Side {
    /// Not in a library, and on the way into one.
    pub comes: i64,
    /// In a library, and nothing keeps it there.
    pub leaves: i64,
    /// In a library for good.
    pub stays: i64,
    /// Wanted, and waiting for somebody to say which title it is.
    pub unclear: i64,
    /// What an administrator has picked, and what they have left out.
    pub picked: i64,
    pub left_out: i64,
    /// What keeps the others out, with how many.
    pub out: Vec<(Stage, i64)>,
}

impl Side {
    /// Titles that belong in a library.
    pub fn wanted(&self) -> i64 {
        self.comes + self.stays + self.unclear
    }
}

/// What rules would do. Nothing is saved.
pub async fn effect(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
) -> Result<Effect> {
    let rows = sqlx::query!(
        r#"
        SELECT (seen.offer).kind AS "kind!", seen.stage, seen.rule,
               (seen.offer).verdict, seen.wanted AS "wanted!",
               seen.unclear AS "unclear!",
               seen.library IS NOT NULL AS "here!", count(*) AS "many!",
               count(*) FILTER (WHERE seen.wanted AND
                   CASE (seen.offer).kind WHEN 'film' THEN EXISTS (
                       SELECT FROM ferrex.movie_references film
                       JOIN ferrex.media_files file ON file.id = film.file_id
                       WHERE film.tmdb_id = coalesce(
                           (seen.offer).tmdb_id, (seen.offer).tmdb_claim)
                         AND file.is_available AND file.origin_id IS NULL)
                   ELSE EXISTS (
                       SELECT FROM ferrex.series show
                       JOIN ferrex.episode_references episode
                         ON episode.series_id = show.id
                       JOIN ferrex.media_files file
                         ON file.id = episode.file_id
                       WHERE show.tmdb_id = coalesce(
                           (seen.offer).tmdb_id, (seen.offer).tmdb_claim)
                         AND file.is_available AND file.origin_id IS NULL
                   ) END) AS "own!"
        FROM ferrex.origin_standing($1, $2) seen
        GROUP BY 1, 2, 3, 4, 5, 6, 7
        "#,
        origin,
        told(rules),
    );
    let mut all = Effect {
        rules: vec![0; rules.len()],
        ..Effect::default()
    };
    let mut out: HashMap<(bool, Stage), i64> = HashMap::new();
    for row in rows.fetch_all(pool).await? {
        let is_series = row.kind == "series";
        let many = row.many;
        let side = match is_series {
            true => &mut all.series,
            false => &mut all.films,
        };
        match row.verdict.as_deref() {
            Some("take") => side.picked += many,
            Some(_) => side.left_out += many,
            None => {}
        }
        all.own += row.own;
        match (row.here, row.wanted) {
            (true, true) => side.stays += many,
            (true, false) => side.leaves += many,
            (false, true) if row.unclear => side.unclear += many,
            (false, true) => side.comes += many,
            (false, false) => {}
        }
        if !row.wanted && row.verdict.is_none() {
            *out.entry((is_series, Stage::of(row.stage))).or_default() += many;
        }
        let rule = row.rule.and_then(|rule| usize::try_from(rule).ok());
        let brings = row.wanted && row.verdict.is_none();
        if let Some(rule) = rule.filter(|_| brings && !row.unclear)
            && let Some(count) = all.rules.get_mut(rule)
        {
            *count += many;
        }
    }
    for ((is_series, stage), many) in out {
        let side = match is_series {
            true => &mut all.series,
            false => &mut all.films,
        };
        side.out.push((stage, many));
    }
    for side in [&mut all.films, &mut all.series] {
        side.out.sort_by_key(|(stage, many)| (-many, *stage));
    }
    Ok(all)
}

/// What a library knows about a title that an origin has as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub offer: Uuid,
    /// The film or the series.
    pub title: Uuid,
    /// Where its poster is at TMDB.
    pub poster: Option<String>,
    /// This server has a file of its own for it.
    pub is_own: bool,
}

/// The same for several, in no order. Those that no library has are missing.
pub async fn known(pool: &PgPool, offers: &[Uuid]) -> Result<Vec<Known>> {
    Ok(sqlx::query_as!(
        Known,
        r#"
        SELECT file.offer_id AS "offer!", film.id AS "title!",
               about.poster_path AS poster, EXISTS (
                   SELECT FROM ferrex.media_files own
                   WHERE own.media_id = film.id AND own.is_available
                     AND own.origin_id IS NULL) AS "is_own!"
        FROM ferrex.media_files file
        JOIN ferrex.movie_references film ON film.id = file.media_id
        LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
        WHERE file.offer_id = ANY($1) AND file.is_available
        UNION ALL
        SELECT shows.offer, shows.series, about.poster_path, EXISTS (
                   SELECT FROM ferrex.episode_references episode
                   JOIN ferrex.media_files own ON own.media_id = episode.id
                   WHERE episode.series_id = shows.series AND own.is_available
                     AND own.origin_id IS NULL)
        FROM (
            SELECT DISTINCT ON (part.series_id)
                   part.series_id AS offer, episode.series_id AS series
            FROM ferrex.origin_offers part
            JOIN ferrex.media_files file
              ON file.offer_id = part.id AND file.is_available
            JOIN ferrex.episode_references episode ON episode.id = file.media_id
            WHERE part.series_id = ANY($1)
            ORDER BY part.series_id, episode.series_id
        ) shows
        LEFT JOIN ferrex.series_metadata about
          ON about.series_id = shows.series
        "#,
        offers,
    )
    .fetch_all(pool)
    .await?)
}
