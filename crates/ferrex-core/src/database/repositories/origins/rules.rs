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

/// What a rule takes, for the database and for people, and the type of a
/// library that has room for it.
fn kind(rule: &Rule) -> (&'static str, &'static str) {
    match rule.series {
        true => ("series", "tvshows"),
        false => ("films", "movies"),
    }
}

fn unfit(holds: &str) -> MediaError {
    MediaError::InvalidMedia(format!(
        "Choose a library of {holds} outside Live TV for these titles"
    ))
}

/// Makes sure that each rule leads to a library that can have its titles, as
/// [`replace`] does, but without saving anything.
pub async fn check(pool: &PgPool, rules: &[Rule]) -> Result<()> {
    for rule in rules {
        let (holds, kind) = kind(rule);
        let fits = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT FROM ferrex.libraries library
                WHERE library.id = $1 AND library.library_type = $2
                  AND NOT EXISTS (
                      SELECT FROM ferrex.broadcast_roots recording
                      WHERE recording.library_id = library.id)
            ) AS "fits!"
            "#,
            rule.library.0,
            kind,
        );
        if !fits.fetch_one(pool).await? {
            return Err(unfit(holds));
        }
    }
    Ok(())
}

/// Puts these rules in place of those that an origin has. The first one that
/// takes a title decides where it goes, so they stay in this order.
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
    for (place, rule) in (0_i32..).zip(rules) {
        let (holds, kind) = kind(rule);
        let added = sqlx::query!(
            "INSERT INTO ferrex.origin_rules (
                 origin_id, holds, library_id, sections, languages, min_height,
                 adult, unsure, created_at
             )
             SELECT $1, $2, library.id, $4, $5, $6, $7, $8,
                    now() + $10::integer * interval '1 microsecond'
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
            place,
        );
        if added.execute(&mut *connection).await?.rows_affected() == 0 {
            return Err(unfit(holds));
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

/// Decides about titles, whatever the rules say. `None` leaves them to the
/// rules again. Says how many there were.
pub async fn decide(
    connection: &mut PgConnection,
    origin: Uuid,
    offers: &[Uuid],
    take: Option<bool>,
) -> Result<u64> {
    let verdict = take.map(|take| if take { "take" } else { "leave" });
    let decided = sqlx::query!(
        "UPDATE ferrex.origin_offers SET verdict = $3
         WHERE id = ANY($2) AND origin_id = $1 AND kind <> 'episode'
           AND withdrawn_at IS NULL",
        origin,
        offers,
        verdict,
    );
    Ok(decided.execute(connection).await?.rows_affected())
}

/// An offer that belongs in the library, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Take {
    pub offer: Uuid,
    /// Where it goes if no library has the title.
    pub library: LibraryId,
}

/// Which of the titles that belong in the library somebody asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Titles {
    All,
    /// Those that still need something: films without a file or with one under
    /// another title, and series of which there is no episode or whose
    /// episodes nobody has read since the origin changed them. What waits for
    /// somebody to say who it is needs nothing.
    Open,
    /// This one, if it still needs something.
    Only(Uuid),
}

/// Films or series that belong in the library: what somebody picked, and what
/// a rule takes. `after` is the last one of the page before.
///
/// What was picked without any rule goes where the first rule for its kind
/// would put it.
pub async fn taken(
    pool: &PgPool,
    origin: Uuid,
    which: Which,
    titles: Titles,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Take>> {
    let (kind, holds) = match which {
        Which::Films => ("film", "films"),
        Which::Series => ("series", "series"),
        Which::EpisodesOf(_) => return Ok(Vec::new()),
    };
    let open = titles != Titles::All;
    let only = match titles {
        Titles::Only(offer) => Some(offer),
        Titles::All | Titles::Open => None,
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
          AND ($7::uuid IS NULL OR offer.id = $7)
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
        only,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Take {
            offer: row.id,
            library: LibraryId(row.library_id),
        })
        .collect())
}
