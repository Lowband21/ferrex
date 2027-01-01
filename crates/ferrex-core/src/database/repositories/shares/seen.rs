//! What is in a share for whoever gets it, and what they do with it.

use super::Content;
use crate::{
    database::repositories::origins::overview::{Often, Title, Watched},
    error::Result,
};
use chrono::{DateTime, Utc};
use ferrex_model::LibraryId;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// A library that can be shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub library: LibraryId,
    pub name: String,
    pub is_series: bool,
    /// Films or series that this server has a file of.
    pub titles: i64,
    /// Those that only play from somewhere else. They stay here.
    pub others: i64,
    /// What the files take.
    pub bytes: i64,
}

/// Every library that can be shared, in the order of all others.
pub async fn choices(pool: &PgPool) -> Result<Vec<Choice>> {
    let rows = sqlx::query!(
        r#"
        WITH part AS (
            SELECT file.id, file.library_id, file.origin_id, file.file_size,
                   coalesce(episode.series_id, file.media_id) AS title
            FROM ferrex.media_files file
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
            WHERE file.is_available AND file.tombstoned_at IS NULL
        ), own AS (
            SELECT part.library_id, count(DISTINCT part.title) AS titles,
                   sum(part.file_size) AS bytes
            FROM part JOIN ferrex.own_files file ON file.id = part.id
            GROUP BY part.library_id
        ), lent AS (
            SELECT part.library_id, count(DISTINCT part.title) AS titles
            FROM part
            WHERE part.origin_id IS NOT NULL AND NOT EXISTS (
                SELECT FROM part other
                JOIN ferrex.own_files file ON file.id = other.id
                WHERE other.library_id = part.library_id
                  AND other.title = part.title)
            GROUP BY part.library_id
        )
        SELECT library.id, library.name,
               library.library_type = 'tvshows' AS "is_series!",
               coalesce(own.titles, 0) AS "titles!",
               coalesce(lent.titles, 0) AS "others!",
               coalesce(own.bytes, 0)::bigint AS "bytes!"
        FROM ferrex.libraries library
        LEFT JOIN own ON own.library_id = library.id
        LEFT JOIN lent ON lent.library_id = library.id
        WHERE library.enabled AND library.private_owner_id IS NULL
          AND library.library_type IN ('movies', 'tvshows')
        ORDER BY library.library_type, lower(library.name), library.id
        "#,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Choice {
            library: LibraryId(row.id),
            name: row.name,
            is_series: row.is_series,
            titles: row.titles,
            others: row.others,
            bytes: row.bytes,
        })
        .collect())
}

/// How many titles of a collection are in which library, of those that this
/// server has a file of: the collection, the library and the number.
pub async fn spread(pool: &PgPool) -> Result<Vec<(Uuid, LibraryId, i64)>> {
    let rows = sqlx::query!(
        r#"
        SELECT member.collection_id, title.library_id AS "library!",
               count(*) AS "titles!"
        FROM ferrex.open_collections kept
        JOIN ferrex.collection_manual_memberships member
          ON member.collection_id = kept.id
         AND member.media_type IN ('movie', 'series')
        JOIN (
            SELECT DISTINCT coalesce(episode.series_id, file.media_id) AS id,
                   file.library_id
            FROM ferrex.own_files file
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
        ) title ON title.id = member.media_id
        GROUP BY member.collection_id, title.library_id
        ORDER BY member.collection_id, count(*) DESC, title.library_id
        "#,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| (row.collection_id, LibraryId(row.library), row.titles))
        .collect())
}

/// What somebody sees of a share.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub films: i64,
    pub series: i64,
    /// Some of the films or of the series, the best known first.
    pub titles: Vec<Title>,
}

/// So many of them at once.
pub const PAGE: i64 = 120;

/// Which of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Which {
    pub series: bool,
    /// So many are known already.
    pub from: i64,
}

/// What the other side sees of a share.
pub async fn seen(
    connection: &mut PgConnection,
    share: Uuid,
    which: Which,
) -> Result<Seen> {
    let all = sqlx::query!(
        r#"
        SELECT DISTINCT file.kind = 'episode' AS "is_series!",
               coalesce(file.series_id, file.title_id) AS "id!"
        FROM ferrex.shared_files file WHERE file.share_id = $1
        "#,
        share,
    );
    let all = all.fetch_all(&mut *connection).await?;
    let (series, films): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|one| one.is_series);
    let wanted = if which.series { &series } else { &films };
    let wanted: Vec<Uuid> = wanted.iter().map(|one| one.id).collect();
    let titles = sqlx::query_as!(
        Title,
        r#"
        SELECT shown.id AS "id?", $2::boolean AS "is_series!",
               coalesce(film.title, show.title, '') AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster
        FROM unnest($1::uuid[]) AS shown(id)
        LEFT JOIN ferrex.movie_references film ON film.id = shown.id
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = shown.id
        LEFT JOIN ferrex.series show ON show.id = shown.id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = shown.id
        ORDER BY coalesce(seen.popularity, aired.popularity) DESC NULLS LAST,
                 shown.id
        LIMIT $3 OFFSET $4
        "#,
        &wanted,
        which.series,
        PAGE,
        which.from.max(0),
    );
    Ok(Seen {
        films: films.len() as i64,
        series: series.len() as i64,
        titles: titles.fetch_all(connection).await?,
    })
}

/// What a share with this content would show. It is a real one for that
/// moment, and nobody keeps it. So this says exactly what comes of it.
pub async fn would(
    pool: &PgPool,
    content: &Content,
    max_height: Option<i32>,
    which: Which,
) -> Result<Seen> {
    let mut transaction = pool.begin().await?;
    let share = sqlx::query_scalar!(
        "INSERT INTO ferrex.shares (name, own_name, max_height)
         VALUES ('-', '-', $1) RETURNING id",
        max_height,
    );
    let share = share.fetch_one(&mut *transaction).await?;
    super::fill(&mut transaction, share, content).await?;
    let seen = seen(&mut transaction, share, which).await?;
    transaction.rollback().await?;
    Ok(seen)
}

/// What the other side watched on so many days, the first of which begins
/// `since`.
pub async fn watched(
    pool: &PgPool,
    share: Uuid,
    since: DateTime<Utc>,
    days: usize,
) -> Result<Watched> {
    let by_day = sqlx::query!(
        r#"
        SELECT floor(extract(epoch FROM play.began_at - $2) / 86400)::integer
                   AS "day!", count(*) AS "times!"
        FROM ferrex.share_plays play
        WHERE play.share_id = $1 AND play.began_at >= $2 GROUP BY 1
        "#,
        share,
        since,
    );
    let people = sqlx::query_scalar!(
        r#"
        SELECT count(DISTINCT alias) AS "people!" FROM ferrex.share_plays
        WHERE share_id = $1 AND began_at >= $2
        "#,
        share,
        since,
    );
    // A title that is gone is still known by its name, with its episode.
    let titles = sqlx::query!(
        r#"
        SELECT often.id, often.is_series AS "is_series!",
               coalesce(film.title, show.title, often.name, '') AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster,
               often.times AS "times!"
        FROM (
            SELECT played.id, played.is_series, min(played.name) AS name,
                   CASE WHEN played.is_series THEN count(DISTINCT played.part)
                        ELSE count(*) END AS times
            FROM (
                SELECT coalesce(episode.series_id, file.media_id) AS id,
                       episode.id IS NOT NULL OR play.title ~ ' S\d+E\d+$'
                           AS is_series,
                       regexp_replace(play.title, ' S\d+E\d+$', '') AS name,
                       play.title AS part
                FROM ferrex.share_plays play
                LEFT JOIN ferrex.media_files file ON file.id = play.file_id
                LEFT JOIN ferrex.episode_references episode
                  ON episode.id = file.media_id
                WHERE play.share_id = $1 AND play.began_at >= $2
            ) played
            GROUP BY played.id, played.is_series,
                     CASE WHEN played.id IS NULL THEN played.name END
        ) often
        LEFT JOIN ferrex.movie_references film ON film.id = often.id
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = often.id
        LEFT JOIN ferrex.series show ON show.id = often.id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = often.id
        ORDER BY often.times DESC, 3
        LIMIT 60
        "#,
        share,
        since,
    );
    let (by_day, people, titles) = tokio::try_join!(
        by_day.fetch_all(pool),
        people.fetch_one(pool),
        titles.fetch_all(pool),
    )?;
    let mut all = vec![0; days];
    for row in by_day {
        let day = usize::try_from(row.day).ok();
        if let Some(day) = day.and_then(|day| all.get_mut(day)) {
            *day += row.times;
        }
    }
    let titles = titles.into_iter().map(|row| Often {
        title: Title {
            id: row.id,
            is_series: row.is_series,
            name: row.name,
            year: row.year,
            poster: row.poster,
        },
        times: row.times,
    });
    Ok(Watched {
        days: all,
        people,
        titles: titles.collect(),
    })
}

/// Somebody who has watched from a share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    pub alias: String,
    pub last_at: DateTime<Utc>,
    /// How many times since the day that somebody asks for.
    pub plays: i64,
}

/// Everybody who takes a place in a share, the last one first.
pub async fn viewers(
    pool: &PgPool,
    share: Uuid,
    since: DateTime<Utc>,
) -> Result<Vec<Viewer>> {
    Ok(sqlx::query_as!(
        Viewer,
        r#"
        SELECT viewer.alias, viewer.last_seen AS last_at,
               (SELECT count(*) FROM ferrex.share_plays play
                WHERE play.share_id = $1 AND play.alias = viewer.alias
                  AND play.began_at >= $2) AS "plays!"
        FROM ferrex.share_viewers viewer
        WHERE viewer.share_id = $1
        ORDER BY viewer.last_seen DESC, viewer.alias
        "#,
        share,
        since,
    )
    .fetch_all(pool)
    .await?)
}

/// A file of this server that somebody plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playing {
    pub file: Uuid,
    /// The film, or the series of an episode.
    pub title: Title,
    pub season: Option<i16>,
    pub episode: Option<i16>,
    pub height: Option<i32>,
    /// Bits in a second.
    pub bit_rate: Option<i64>,
    /// Where TMDB has a wide picture of it.
    pub backdrop: Option<String>,
}

/// What these files are.
pub async fn playing(pool: &PgPool, files: &[Uuid]) -> Result<Vec<Playing>> {
    let rows = sqlx::query!(
        r#"
        SELECT file.id AS "file!",
               coalesce(episode.series_id, file.media_id) AS id,
               episode.id IS NOT NULL AS "is_series!",
               coalesce(film.title, show.title, '') AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster,
               coalesce(seen.backdrop_path, aired.backdrop_path) AS backdrop,
               episode.season_number AS "season?",
               episode.episode_number AS "episode?",
               file.height::integer AS height,
               ferrex.catalog_index_number(file.metadata->>'bitrate')::bigint
                   AS bit_rate
        FROM ferrex.own_files file
        LEFT JOIN ferrex.movie_references film ON film.id = file.media_id
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = film.id
        LEFT JOIN ferrex.episode_references episode
          ON episode.id = file.media_id
        LEFT JOIN ferrex.series show ON show.id = episode.series_id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = show.id
        WHERE file.id = ANY($1)
        "#,
        files,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Playing {
            file: row.file,
            title: Title {
                id: row.id,
                is_series: row.is_series,
                name: row.name,
                year: row.year,
                poster: row.poster,
            },
            season: row.season,
            episode: row.episode,
            height: row.height,
            bit_rate: row.bit_rate,
            backdrop: row.backdrop,
        })
        .collect())
}
