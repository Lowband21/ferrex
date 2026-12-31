//! What is taken from an origin, and where it goes.
//!
//! Nothing is, until an administrator makes a rule or picks a title. What they
//! say about a single title counts more than any rule.

use super::offers::Which;
use crate::error::{MediaError, Result};
use ferrex_model::LibraryId;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Takes a part of a catalogue by itself, now and after every refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Takes series instead of films.
    pub series: bool,
    /// Where titles go that this server does not have yet.
    pub library: LibraryId,
    /// Sections by their key. `None` stands for all of them.
    pub sections: Option<Vec<String>>,
    /// Two small letters each. `None` stands for all of them.
    pub languages: Option<Vec<String>>,
    /// The smallest picture.
    pub min_height: Option<i32>,
    /// Takes what is meant for adults only as well.
    pub adult: bool,
    /// Takes titles as well whose picture or language the origin does not
    /// tell, where the rule asks for one.
    pub unsure: bool,
}

/// What rules would do, before anybody lets them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Preview {
    /// Titles that the rules take.
    pub taken: i64,
    /// Of these, titles that a library here has already. They get another
    /// source and no second entry.
    pub here: i64,
    /// Of these, titles that somebody has to look at first.
    pub doubtful: i64,
    /// Titles that are left out only because the origin does not tell their
    /// picture or language.
    pub untold: i64,
}

/// The rules of an origin.
pub async fn all(pool: &PgPool, origin: Uuid) -> Result<Vec<Rule>> {
    let rows = sqlx::query!(
        "SELECT holds, library_id, sections, languages, min_height, adult,
                unsure
         FROM ferrex.origin_rules WHERE origin_id = $1
         ORDER BY created_at, id",
        origin,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Rule {
            series: row.holds == "series",
            library: LibraryId(row.library_id),
            sections: row.sections,
            languages: row.languages,
            min_height: row.min_height,
            adult: row.adult,
            unsure: row.unsure,
        })
        .collect())
}

/// Puts these rules in place of those that an origin has.
pub async fn replace(
    connection: &mut PgConnection,
    origin: Uuid,
    rules: &[Rule],
) -> Result<()> {
    sqlx::query!(
        "DELETE FROM ferrex.origin_rules WHERE origin_id = $1",
        origin
    )
    .execute(&mut *connection)
    .await?;
    for rule in rules {
        let (holds, kind) = match rule.series {
            true => ("series", "tvshows"),
            false => ("films", "movies"),
        };
        let added = sqlx::query!(
            "INSERT INTO ferrex.origin_rules (
                 origin_id, holds, library_id, sections, languages, min_height,
                 adult, unsure
             )
             SELECT $1, $2, library.id, $4, $5, $6, $7, $8
             FROM ferrex.libraries library
             WHERE library.id = $3 AND library.library_type = $9
               AND NOT EXISTS (SELECT FROM ferrex.broadcast_roots recording
                               WHERE recording.library_id = library.id)",
            origin,
            holds,
            rule.library.0,
            rule.sections.as_deref(),
            rule.languages.as_deref(),
            rule.min_height,
            rule.adult,
            rule.unsure,
            kind,
        );
        if added.execute(&mut *connection).await?.rows_affected() == 0 {
            return Err(MediaError::InvalidMedia(format!(
                "Choose a library of {holds} outside Live TV for these titles"
            )));
        }
    }
    // Somebody waits for what these take, also for a series that was here once.
    sqlx::query!(
        "UPDATE ferrex.origin_offers offer SET episodes_at = NULL
         WHERE origin_id = $1 AND kind = 'series' AND episodes_at IS NOT NULL
           AND NOT EXISTS (
               SELECT FROM ferrex.origin_offers part
               JOIN ferrex.media_files file
                 ON file.offer_id = part.id AND file.is_available
               WHERE part.series_id = offer.id)",
        origin,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Decides about a single title, whatever the rules say. `None` leaves it to
/// them again.
pub async fn decide(
    connection: &mut PgConnection,
    origin: Uuid,
    offer: Uuid,
    take: Option<bool>,
) -> Result<bool> {
    let verdict = take.map(|take| if take { "take" } else { "leave" });
    let decided = sqlx::query!(
        "UPDATE ferrex.origin_offers SET verdict = $3
         WHERE id = $2 AND origin_id = $1 AND kind <> 'episode'",
        origin,
        offer,
        verdict,
    );
    Ok(decided.execute(connection).await?.rows_affected() > 0)
}

/// An offer that belongs in the library, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Take {
    pub offer: Uuid,
    /// Where it goes if no library has the title.
    pub library: LibraryId,
}

/// Films or series that belong in the library: what somebody picked, and what
/// a rule takes. `after` is the last one of the page before. With `open` only
/// those that still need something: films without a file or with one under
/// another title, and series of which there is no episode or whose episodes
/// nobody has read since the origin changed them. What waits for somebody to
/// say who it is needs nothing.
///
/// What was picked without any rule goes where the first rule for its kind
/// would put it.
pub async fn taken(
    pool: &PgPool,
    origin: Uuid,
    which: Which,
    open: bool,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Take>> {
    let (kind, holds) = match which {
        Which::Films => ("film", "films"),
        Which::Series => ("series", "series"),
        Which::EpisodesOf(_) => return Ok(Vec::new()),
    };
    let rows = sqlx::query!(
        r#"
        SELECT offer.id, rule.library_id
        FROM ferrex.origin_offers offer
        CROSS JOIN LATERAL (
            SELECT rule.library_id
            FROM ferrex.origin_rules rule
            WHERE rule.origin_id = offer.origin_id AND rule.holds = $3
              AND (offer.verdict = 'take'
                   OR ferrex.origin_rule_takes(rule, offer))
            ORDER BY ferrex.origin_rule_takes(rule, offer) DESC,
                     rule.created_at, rule.id
            LIMIT 1
        ) rule
        WHERE offer.origin_id = $1 AND offer.kind = $2
          AND offer.withdrawn_at IS NULL
          AND offer.verdict IS DISTINCT FROM 'leave'
          AND ($4::uuid IS NULL OR offer.id > $4)
          AND (NOT $6 OR offer.matched IN ('open', 'renamed') OR (
              offer.matched IN ('found', 'chosen') AND CASE $2
              WHEN 'film' THEN NOT EXISTS (
                  SELECT FROM ferrex.media_files file
                  JOIN ferrex.movie_references film ON film.id = file.media_id
                  WHERE file.offer_id = offer.id AND file.is_available
                    AND film.tmdb_id = offer.tmdb_id)
              ELSE offer.episodes_at IS NULL
                   OR offer.episodes_at < coalesce(
                       offer.changed_at, now() - interval '1 day')
                   -- They can go without the origin, as with their library.
                   OR (offer.episodes_at < now() - interval '1 hour'
                       AND NOT EXISTS (
                           SELECT FROM ferrex.origin_offers part
                           JOIN ferrex.media_files file
                             ON file.offer_id = part.id AND file.is_available
                           WHERE part.series_id = offer.id))
              END))
        ORDER BY offer.id
        LIMIT $5
        "#,
        origin,
        kind,
        holds,
        after,
        limit,
        open,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Take {
            offer: row.id,
            library: LibraryId(row.library_id),
        })
        .collect())
}

/// What the rules of an origin do with the catalogue as it is.
pub async fn preview(
    connection: &mut PgConnection,
    origin: Uuid,
) -> Result<Preview> {
    Ok(sqlx::query_as!(
        Preview,
        r#"
        WITH asked AS (
            SELECT offer.kind, offer.matched, offer.tmdb_id, offer.tmdb_claim,
                   offer.verdict = 'take' IS TRUE
                   OR bool_or(ferrex.origin_rule_takes(rule, offer)) AS taken
            FROM ferrex.origin_offers offer
            JOIN ferrex.origin_rules rule ON rule.origin_id = offer.origin_id
             AND rule.holds = CASE offer.kind WHEN 'film' THEN 'films'
                                              ELSE 'series' END
            WHERE offer.origin_id = $1 AND offer.kind <> 'episode'
              AND offer.withdrawn_at IS NULL
              AND offer.verdict IS DISTINCT FROM 'leave'
              AND (offer.verdict = 'take' IS TRUE
                   OR ferrex.origin_rule_covers(rule, offer))
            GROUP BY offer.id
        )
        SELECT count(*) FILTER (WHERE taken) AS "taken!",
               count(*) FILTER (WHERE taken AND (
                   CASE kind WHEN 'film' THEN EXISTS (
                       SELECT FROM ferrex.movie_references film
                       JOIN ferrex.media_files file ON file.id = film.file_id
                       WHERE film.tmdb_id = coalesce(asked.tmdb_id, tmdb_claim)
                         AND file.is_available AND file.origin_id IS NULL)
                   ELSE EXISTS (
                       SELECT FROM ferrex.series series
                       WHERE series.tmdb_id = coalesce(asked.tmdb_id, tmdb_claim)
                   ) END)) AS "here!",
               count(*) FILTER (WHERE taken
                   AND matched IN ('doubtful', 'none')) AS "doubtful!",
               count(*) FILTER (WHERE NOT taken) AS "untold!"
        FROM asked
        "#,
        origin,
    )
    .fetch_one(connection)
    .await?)
}
