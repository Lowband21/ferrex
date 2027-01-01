//! Titles of the library that an origin has.
//!
//! A source joins the title where it is. Only a title that no library has goes
//! where the rules say.

use super::{REMOTE, withdraw};
use crate::{
    database::repositories::transaction_retry::{
        TransactionIsolation, retry_transaction,
    },
    error::Result,
};
use ferrex_model::{LibraryId, MediaFileMetadata};
use ferrex_sources::{
    name::Name,
    offer::{Claims, Release},
};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// An offer with all that taking it in needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Offered {
    pub id: Uuid,
    pub origin: Uuid,
    /// A whole series, and neither a film nor an episode.
    pub is_series: bool,
    /// The origin's own name for it.
    pub key: String,
    /// As the origin writes it.
    pub name: String,
    pub title: String,
    pub year: Option<u16>,
    /// The season and the number of an episode.
    pub place: Option<(u16, u16)>,
    pub claims: Claims,
    pub release: Release,
    /// Who it is at TMDB, if that is settled.
    pub tmdb_id: Option<u64>,
}

impl Offered {
    /// Every way to read its name, the likeliest first.
    pub fn names(&self) -> Vec<(String, Option<u16>)> {
        let first = (self.title.clone(), self.year);
        let other = Name::read(&self.name).with_bare_year();
        let other = other.map(|name| (name.title, name.year));
        [first].into_iter().chain(other).collect()
    }

    /// What players see of the file before anybody has looked into it.
    pub fn metadata(&self) -> MediaFileMetadata {
        let release = &self.release;
        let hdr = release.hdr == Some(true);
        MediaFileMetadata {
            duration: release.duration_ms.map(|ms| ms as f64 / 1000.0),
            width: release.width,
            height: release.height,
            video_codec: release.video.clone(),
            audio_codec: release.audio.clone(),
            bitrate: release.bit_rate,
            framerate: None,
            // Nobody knows before the first bytes arrive.
            file_size: 0,
            color_primaries: None,
            color_transfer: hdr.then(|| "smpte2084".to_owned()),
            color_space: None,
            bit_depth: None,
            parsed_info: None,
        }
    }
}

/// The made-up folder and path of a remote file. The path says what players
/// show as the name of the file, and names the offer.
pub fn path_of(
    origin: Uuid,
    title: &str,
    year: Option<u16>,
    offer: &Offered,
) -> (String, String) {
    // No part of a path may begin another one, or go up.
    let plain = |one: char| !one.is_control() && !"/\\[]".contains(one);
    let title: String = title.chars().filter(|one| plain(*one)).collect();
    let title: String =
        title.trim_matches(['.', ' ']).chars().take(120).collect();
    let title = if title.is_empty() { "Untitled" } else { &title };
    let named = match year {
        Some(year) => format!("{title} ({year})"),
        None => title.to_owned(),
    };
    let root = format!("{REMOTE}/{origin}/{named}");
    let is_plain = |kind: &&str| {
        (1..=8).contains(&kind.len())
            && kind.bytes().all(|one| one.is_ascii_alphanumeric())
    };
    let kind = offer.release.container.as_deref().filter(is_plain);
    let kind = kind.unwrap_or("mp4").to_ascii_lowercase();
    let id = offer.id;
    let path = match offer.place {
        None => format!("{root}/{named} [{id}].{kind}"),
        Some((season, episode)) => format!(
            "{root}/Season {season:02}/{title} S{season:02}E{episode:02} \
             [{id}].{kind}"
        ),
    };
    (root, path)
}

/// What people read in the place of such a path, which leads nowhere: the
/// origin, and a name such as `Heat (1995)` or `The Wire S01E02`.
pub fn named(path: &str) -> Option<(Uuid, &str)> {
    let path = path.strip_prefix(REMOTE)?.strip_prefix('/')?;
    let (origin, rest) = path.split_once('/')?;
    let name = rest.rsplit('/').next()?;
    let name = name.rsplit_once(" [").map_or(name, |(name, _)| name);
    Some((origin.parse().ok()?, name))
}

/// Offers by their ids, in no order.
pub async fn offered(pool: &PgPool, ids: &[Uuid]) -> Result<Vec<Offered>> {
    let rows = sqlx::query!(
        "SELECT id, origin_id, kind, key, name, title, year, season, episode,
                tmdb_claim, imdb_claim, release, tmdb_id
         FROM ferrex.origin_offers WHERE id = ANY($1)",
        ids,
    );
    let rows = rows.fetch_all(pool).await?;
    rows.into_iter()
        .map(|row| {
            let small = |one: i16| u16::try_from(one).ok();
            let number = |one: i64| u64::try_from(one).ok();
            let season = row.season.and_then(small);
            Ok(Offered {
                id: row.id,
                origin: row.origin_id,
                is_series: row.kind == "series",
                key: row.key,
                name: row.name,
                title: row.title,
                year: row.year.and_then(small),
                place: season.zip(row.episode.and_then(small)),
                claims: Claims {
                    tmdb: row.tmdb_claim.and_then(number),
                    imdb: row.imdb_claim,
                },
                release: serde_json::from_value(row.release)?,
                tmdb_id: row.tmdb_id.and_then(number),
            })
        })
        .collect()
}

/// Episodes that no available file stands for, or only one under another
/// series than the one that theirs is by now.
pub async fn missing_episodes(
    pool: &PgPool,
    series: Uuid,
    tmdb_id: u64,
) -> Result<Vec<Offered>> {
    let tmdb_id = i64::try_from(tmdb_id).unwrap_or(i64::MAX);
    let ids = sqlx::query_scalar!(
        "SELECT id FROM ferrex.origin_offers offer
         WHERE series_id = $1 AND withdrawn_at IS NULL AND NOT EXISTS (
             SELECT FROM ferrex.media_files file
             JOIN ferrex.episode_references episode ON episode.id = file.media_id
             JOIN ferrex.series show ON show.id = episode.series_id
             WHERE file.offer_id = offer.id AND file.is_available
               AND show.tmdb_id = $2)",
        series,
        tmdb_id,
    );
    let mut all = offered(pool, &ids.fetch_all(pool).await?).await?;
    all.sort_by_key(|one| one.place);
    Ok(all)
}

/// Whether an origin has ever listed an episode of a series, and has not taken
/// it back.
pub async fn has_episodes(pool: &PgPool, series: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT FROM ferrex.origin_offers
            WHERE series_id = $1 AND withdrawn_at IS NULL
        ) AS "has!"
        "#,
        series,
    )
    .fetch_one(pool)
    .await?)
}

/// Writes down that the episodes of a series have been read, unless it is
/// another one by now.
pub async fn read_episodes(
    pool: &PgPool,
    series: Uuid,
    tmdb_id: u64,
) -> Result<()> {
    let tmdb_id = i64::try_from(tmdb_id).unwrap_or(i64::MAX);
    sqlx::query!(
        "UPDATE ferrex.origin_offers SET episodes_at = now()
         WHERE id = $1 AND tmdb_id = $2",
        series,
        tmdb_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Writes down who an offer is, `None` if somebody has to say so. `false` if
/// somebody has said it meanwhile, or the origin has renamed it.
pub async fn settle(
    pool: &PgPool,
    offer: &Offered,
    tmdb_id: Option<u64>,
) -> Result<bool> {
    let tmdb_id = tmdb_id.and_then(|id| i64::try_from(id).ok());
    let matched = if tmdb_id.is_some() {
        "found"
    } else {
        "doubtful"
    };
    let year = offer.year.and_then(|year| i16::try_from(year).ok());
    let settled = sqlx::query!(
        "UPDATE ferrex.origin_offers SET matched = $2, tmdb_id = $3
         WHERE id = $1 AND matched IN ('open', 'renamed') AND title = $4
           AND year IS NOT DISTINCT FROM $5",
        offer.id,
        matched,
        tmdb_id,
        offer.title,
        year,
    );
    Ok(settled.execute(pool).await?.rows_affected() > 0)
}

/// Writes down which title an administrator says that an offer is. That counts
/// as long as the origin calls it the same. The next round puts what the
/// library has of it where it belongs.
pub async fn choose(
    connection: &mut PgConnection,
    origin: Uuid,
    offer: Uuid,
    tmdb_id: u64,
) -> Result<bool> {
    let Ok(tmdb_id) = i64::try_from(tmdb_id) else {
        return Ok(false);
    };
    let chosen = sqlx::query!(
        "UPDATE ferrex.origin_offers
         SET matched = 'chosen', tmdb_id = $3, episodes_at = NULL
         WHERE id = $2 AND origin_id = $1 AND kind <> 'episode'
           AND withdrawn_at IS NULL",
        origin,
        offer,
        tmdb_id,
    );
    Ok(chosen.execute(connection).await?.rows_affected() > 0)
}

/// Lets go of the file that stood for an offer until now, because the origin
/// means something else by the same key. What people watched of that stays with
/// it. A file at `path` stood for this one earlier, and does so again.
pub async fn release(
    pool: &PgPool,
    origin: Uuid,
    offer: Uuid,
    path: &str,
) -> Result<()> {
    retry_transaction(
        pool,
        TransactionIsolation::ReadCommitted,
        "release_origin_file",
        |tx| {
            let path = path.to_owned();
            Box::pin(async move {
                let files = sqlx::query_scalar!(
                    "SELECT id FROM ferrex.media_files WHERE offer_id = $1
                     ORDER BY id FOR NO KEY UPDATE",
                    offer,
                );
                let files = files.fetch_all(&mut **tx).await?;
                withdraw(tx, &files, "origin_replaced").await?;
                sqlx::query!(
                    "UPDATE ferrex.media_files SET offer_id = NULL
                     WHERE id = ANY($1)",
                    &files,
                )
                .execute(&mut **tx)
                .await?;
                sqlx::query!(
                    "UPDATE ferrex.media_files SET offer_id = $1
                     WHERE file_path = $2 AND origin_id = $3",
                    offer,
                    path,
                    origin,
                )
                .execute(&mut **tx)
                .await?;
                Ok(())
            })
        },
    )
    .await
}

/// Follows an origin that gives its episodes other numbers. A file stays with
/// the number that people know it by, and stands for what has that number now.
/// So everybody goes on with the episode that they were in. It comes back as
/// soon as that is stored.
pub async fn renumber(pool: &PgPool, series: Uuid) -> Result<()> {
    retry_transaction(
        pool,
        TransactionIsolation::ReadCommitted,
        "renumber_origin_series",
        |tx| {
            Box::pin(async move {
                let files = sqlx::query_scalar!(
                    "SELECT file.id
                     FROM ferrex.media_files file
                     JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
                     JOIN ferrex.episode_references episode
                       ON episode.id = file.media_id
                     WHERE offer.series_id = $1
                       AND (episode.season_number, episode.episode_number)
                           <> (offer.season, offer.episode)
                     ORDER BY file.id
                     FOR NO KEY UPDATE OF file",
                    series,
                );
                let files = files.fetch_all(&mut **tx).await?;
                if files.is_empty() {
                    return Ok(());
                }
                withdraw(tx, &files, "origin_renumbered").await?;
                // An offer has one file, so for a moment none of these has any.
                sqlx::query!(
                    "WITH looked AS (
                         DELETE FROM ferrex.media_inspections
                         WHERE media_file_id = ANY($1)
                     )
                     UPDATE ferrex.media_files
                     SET offer_id = NULL, file_size = 0 WHERE id = ANY($1)",
                    &files,
                )
                .execute(&mut **tx)
                .await?;
                sqlx::query!(
                    "UPDATE ferrex.media_files file SET offer_id = next.offer
                     FROM (
                         SELECT DISTINCT ON (offer.id)
                                offer.id AS offer, known.id AS file
                         FROM ferrex.media_files known
                         JOIN ferrex.episode_references episode
                           ON episode.id = known.media_id
                         JOIN ferrex.origin_offers offer
                           ON offer.season = episode.season_number
                          AND offer.episode = episode.episode_number
                         WHERE known.id = ANY($1) AND offer.series_id = $2
                           AND offer.withdrawn_at IS NULL
                           AND NOT EXISTS (
                               SELECT FROM ferrex.media_files other
                               WHERE other.offer_id = offer.id)
                         ORDER BY offer.id, known.id
                     ) next
                     WHERE file.id = next.file",
                    &files,
                    series,
                )
                .execute(&mut **tx)
                .await?;
                Ok(())
            })
        },
    )
    .await
}

/// Takes episodes out that still stand under another series than the one that
/// theirs is by now, because that does not have them.
pub async fn part(pool: &PgPool, series: Uuid, tmdb_id: u64) -> Result<()> {
    let tmdb_id = i64::try_from(tmdb_id).unwrap_or(i64::MAX);
    retry_transaction(
        pool,
        TransactionIsolation::ReadCommitted,
        "part_origin_series",
        |tx| {
            Box::pin(async move {
                let files = sqlx::query_scalar!(
                    "SELECT file.id
                     FROM ferrex.media_files file
                     JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
                     JOIN ferrex.episode_references episode
                       ON episode.id = file.media_id
                     JOIN ferrex.series show ON show.id = episode.series_id
                     WHERE offer.series_id = $1 AND file.is_available
                       AND show.tmdb_id <> $2
                     ORDER BY file.id
                     FOR NO KEY UPDATE OF file",
                    series,
                    tmdb_id,
                );
                let files = files.fetch_all(&mut **tx).await?;
                withdraw(tx, &files, "origin_retitled").await
            })
        },
    )
    .await
}

/// The library where a title is that everybody may have: one with a file of
/// this server first, and then the oldest. A private library keeps its titles
/// to itself.
pub async fn library_of(
    pool: &PgPool,
    series: bool,
    tmdb_id: u64,
) -> Result<Option<LibraryId>> {
    let tmdb_id = i64::try_from(tmdb_id).unwrap_or(i64::MAX);
    let library = sqlx::query_scalar!(
        r#"
        SELECT title.library_id AS "library!"
        FROM (
            SELECT film.library_id, film.discovered_at,
                   file.is_available AND file.origin_id IS NULL AS own
            FROM ferrex.movie_references film
            JOIN ferrex.media_files file ON file.id = film.file_id
            WHERE NOT $2 AND film.tmdb_id = $1
            UNION ALL
            SELECT show.library_id, show.discovered_at, EXISTS (
                SELECT FROM ferrex.episode_references episode
                JOIN ferrex.media_files file ON file.id = episode.file_id
                WHERE episode.series_id = show.id AND file.is_available
                  AND file.origin_id IS NULL)
            FROM ferrex.series show WHERE $2 AND show.tmdb_id = $1
        ) title
        JOIN ferrex.libraries library ON library.id = title.library_id
        WHERE library.private_owner_id IS NULL AND library.enabled
        ORDER BY title.own DESC, title.discovered_at
        LIMIT 1
        "#,
        tmdb_id,
        series,
    );
    Ok(library.fetch_optional(pool).await?.map(LibraryId))
}

/// A file whose title is in another library than what this server has of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Astray {
    /// The film or the episode.
    pub offer: Uuid,
    /// The series of an episode.
    pub series: Option<Uuid>,
    /// Where the title is now.
    pub library: LibraryId,
}

/// Files that belong into another library by now, because this server got a
/// copy of its own there. Everybody who sees them now can still see them then,
/// or they stay where they are.
pub async fn astray(pool: &PgPool, origin: Uuid) -> Result<Vec<Astray>> {
    let rows = sqlx::query!(
        r#"
        WITH twice AS (
            SELECT apart.id, apart.library_id AS from_here,
                   own.library_id AS home, true AS is_film
            FROM ferrex.movie_references apart
            JOIN ferrex.movie_references own
                ON own.tmdb_id = apart.tmdb_id
               AND own.library_id <> apart.library_id
            WHERE EXISTS (
                SELECT FROM ferrex.media_files file
                WHERE file.media_id = own.id AND file.is_available
                  AND file.origin_id IS NULL)
              AND NOT EXISTS (
                SELECT FROM ferrex.media_files file
                WHERE file.media_id = apart.id AND file.is_available
                  AND file.origin_id IS NULL)
            UNION ALL
            SELECT apart.id, apart.library_id, own.library_id, false
            FROM ferrex.series apart
            JOIN ferrex.series own
                ON own.tmdb_id = apart.tmdb_id
               AND own.library_id <> apart.library_id
            WHERE EXISTS (
                SELECT FROM ferrex.episode_references episode
                JOIN ferrex.media_files file ON file.id = episode.file_id
                WHERE episode.series_id = own.id AND file.is_available
                  AND file.origin_id IS NULL)
              AND NOT EXISTS (
                SELECT FROM ferrex.episode_references episode
                JOIN ferrex.media_files file ON file.id = episode.file_id
                WHERE episode.series_id = apart.id AND file.is_available
                  AND file.origin_id IS NULL)
        ), moves AS (
            SELECT DISTINCT ON (twice.id) twice.id, twice.is_film, twice.home
            FROM twice
            JOIN ferrex.libraries home ON home.id = twice.home
            JOIN ferrex.libraries from_here ON from_here.id = twice.from_here
            WHERE home.enabled AND home.private_owner_id IS NULL
              AND from_here.private_owner_id IS NULL
              AND NOT EXISTS (
                SELECT FROM ferrex.users one
                WHERE ferrex.content_account_can_read_library(
                          one.id, from_here.id)
                  AND NOT ferrex.content_account_can_read_library(
                          one.id, home.id))
            ORDER BY twice.id, home.created_at, home.id
        )
        SELECT offer.id AS "offer!", offer.series_id, moves.home AS "home!"
        FROM moves
        JOIN ferrex.media_files file ON CASE
            WHEN moves.is_film THEN file.media_id = moves.id
            ELSE file.media_id IN (
                SELECT episode.id FROM ferrex.episode_references episode
                WHERE episode.series_id = moves.id) END
        JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
        WHERE file.origin_id = $1 AND file.is_available
          AND offer.withdrawn_at IS NULL
        ORDER BY offer.series_id, offer.season, offer.episode, offer.id
        "#,
        origin,
    );
    let rows = rows.fetch_all(pool).await?;
    let rows = rows.into_iter().map(|row| Astray {
        offer: row.offer,
        series: row.series_id,
        library: LibraryId(row.home),
    });
    Ok(rows.collect())
}

/// The file that stood for an offer before, wherever it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    /// The same file comes back under it, and brings along what is known.
    pub path: String,
    /// The film or the series that it stands under.
    pub tmdb_id: Option<u64>,
}

pub async fn before(pool: &PgPool, offer: Uuid) -> Result<Option<Before>> {
    let file = sqlx::query!(
        r#"
        SELECT file.file_path,
               coalesce(film.tmdb_id, show.tmdb_id) AS tmdb_id
        FROM ferrex.media_files file
        LEFT JOIN ferrex.movie_references film ON film.id = file.media_id
        LEFT JOIN ferrex.episode_references episode
          ON episode.id = file.media_id
        LEFT JOIN ferrex.series show ON show.id = episode.series_id
        WHERE file.offer_id = $1
        "#,
        offer,
    );
    Ok(file.fetch_optional(pool).await?.map(|file| Before {
        path: file.file_path,
        tmdb_id: file.tmdb_id.and_then(|id| u64::try_from(id).ok()),
    }))
}

/// A file that an origin has, with all that opening it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: Uuid,
    pub origin: Uuid,
    /// What people call the origin.
    pub origin_name: String,
    /// The origin's own name for the file.
    pub key: String,
    pub is_episode: bool,
    pub container: Option<String>,
    /// How large it is, once somebody has opened it.
    pub size: Option<u64>,
}

/// A file of an origin. `None` for one of this server, and for one that no
/// origin offers any more.
pub async fn remote_file(
    pool: &PgPool,
    file: Uuid,
) -> Result<Option<RemoteFile>> {
    let row = sqlx::query!(
        r#"
        SELECT origin.id, origin.name, offer.key, offer.kind,
               offer.release ->> 'container' AS container, file.file_size
        FROM ferrex.media_files file
        JOIN ferrex.origins origin ON origin.id = file.origin_id
        JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
        WHERE file.id = $1 AND origin.removed_at IS NULL
          AND offer.withdrawn_at IS NULL
        "#,
        file,
    );
    let row = row.fetch_optional(pool).await?;
    Ok(row.map(|row| RemoteFile {
        id: file,
        origin: row.id,
        origin_name: row.name,
        key: row.key,
        is_episode: row.kind == "episode",
        container: row.container,
        size: u64::try_from(row.file_size).ok().filter(|size| *size > 0),
    }))
}

/// Writes down how large a file of an origin turned out to be. What was found
/// out about another one under the same name no longer counts.
pub async fn found_size(pool: &PgPool, file: Uuid, size: u64) -> Result<()> {
    let size = i64::try_from(size).unwrap_or(i64::MAX);
    sqlx::query!(
        "WITH changed AS (
             UPDATE ferrex.media_files SET file_size = $2, updated_at = now()
             WHERE id = $1 AND origin_id IS NOT NULL AND file_size <> $2
             RETURNING id
         )
         DELETE FROM ferrex.media_inspections looked USING changed
         WHERE looked.media_file_id = changed.id AND looked.source_size <> $2",
        file,
        size,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Takes out what the origin has withdrawn, and what nobody wants any more. A
/// little at a time, so that nobody waits for it.
pub async fn leave(pool: &PgPool, origin: Uuid) -> Result<u64> {
    let (mut left, mut after) = (0, Uuid::nil());
    loop {
        let (last, some) = retry_transaction(
            pool,
            TransactionIsolation::ReadCommitted,
            "leave_origin",
            |tx| {
                Box::pin(async move {
                    let files = sqlx::query!(
                        r#"
                        WITH next AS (
                            SELECT id, offer_id FROM ferrex.media_files
                            WHERE origin_id = $1 AND is_available AND id > $2
                            ORDER BY id LIMIT 1000
                        )
                        SELECT next.id AS "id!", whole.id AS "whole?", (
                            offer.id IS NULL
                            OR offer.withdrawn_at IS NOT NULL
                            OR whole.withdrawn_at IS NOT NULL
                            OR whole.verdict = 'leave' IS TRUE
                            -- Under a new name it may be another film.
                            OR whole.matched IN ('renamed', 'doubtful', 'none')
                            OR (whole.verdict IS NULL AND NOT EXISTS (
                                SELECT FROM ferrex.origin_rules rule
                                WHERE rule.origin_id = $1
                                  AND rule.holds = CASE whole.kind
                                      WHEN 'film' THEN 'films'
                                      ELSE 'series' END
                                  AND ferrex.origin_rule_takes(rule, whole)
                            ))) AS "leaves!"
                        FROM next
                        LEFT JOIN ferrex.origin_offers offer
                          ON offer.id = next.offer_id
                        LEFT JOIN ferrex.origin_offers whole
                          ON whole.id = coalesce(offer.series_id, offer.id)
                        ORDER BY next.id
                        "#,
                        origin,
                        after,
                    );
                    let files = files.fetch_all(&mut **tx).await?;
                    let last = files.last().map(|file| file.id);
                    let going = files.iter().filter(|file| file.leaves);
                    let going: Vec<_> = going.collect();
                    let files: Vec<_> =
                        going.iter().map(|file| file.id).collect();
                    withdraw(tx, &files, "origin_withdrew").await?;
                    // If a series is wanted again, its episodes come back.
                    let whole: Vec<_> =
                        going.iter().filter_map(|file| file.whole).collect();
                    sqlx::query!(
                        "UPDATE ferrex.origin_offers SET episodes_at = NULL
                         WHERE id = ANY($1) AND episodes_at IS NOT NULL",
                        &whole,
                    )
                    .execute(&mut **tx)
                    .await?;
                    Ok((last, files.len()))
                })
            },
        )
        .await?;
        left += some as u64;
        let Some(last) = last else { return Ok(left) };
        after = last;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(place: Option<(u16, u16)>) -> Offered {
        Offered {
            id: Uuid::from_u128(7),
            origin: Uuid::from_u128(1),
            is_series: false,
            key: "9".into(),
            name: "Heat 1995".into(),
            title: "Heat 1995".into(),
            year: None,
            place,
            claims: Claims::default(),
            release: Release {
                container: Some("mkv".into()),
                ..Release::default()
            },
            tmdb_id: None,
        }
    }

    #[test]
    fn a_path_names_its_offer_and_nothing_can_leave_it() {
        let origin = Uuid::from_u128(1);
        let (root, path) = path_of(origin, "Heat", Some(1995), &offer(None));
        assert_eq!(root, format!("{REMOTE}/{origin}/Heat (1995)"));
        assert!(path.starts_with(&format!("{root}/Heat (1995) [")));
        assert!(path.ends_with(&format!("[{}].mkv", Uuid::from_u128(7))));
        assert_eq!(named(&path), Some((origin, "Heat (1995)")));
        assert_eq!(named(&root), Some((origin, "Heat (1995)")));
        let (_, path) = path_of(origin, "The Wire", None, &offer(Some((1, 2))));
        assert!(path.contains("/Season 01/The Wire S01E02 ["));
        assert_eq!(named(&path), Some((origin, "The Wire S01E02")));
        assert_eq!(named("/media/Films/Heat (1995) [x]/Heat.mkv"), None);
        let mut odd = offer(None);
        for kind in ["../x", "", "MKV", "far too long"] {
            odd.release.container = Some(kind.into());
            let (_, path) = path_of(origin, "Heat", None, &odd);
            let ending = if kind == "MKV" { "].mkv" } else { "].mp4" };
            assert!(path.ends_with(ending), "{path}");
        }
        for title in ["../../etc", "a/b", "..", "", "[x]", "\u{0}a"] {
            let (root, path) = path_of(origin, title, None, &offer(None));
            assert_eq!(root.matches('/').count(), 2, "{title:?} in {root}");
            assert_eq!(path.matches('/').count(), 3, "{title:?} in {path}");
            assert!(!path.contains("/../"), "{path}");
        }
    }

    #[test]
    fn a_year_without_brackets_is_another_way_to_read_a_name() {
        let names = offer(None).names();
        assert_eq!(
            names,
            [("Heat 1995".into(), None), ("Heat".into(), Some(1995))]
        );
    }
}
