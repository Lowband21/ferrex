//! What an origin has brought, what people watched from it, and what waits for
//! it while it is away.
//!
//! `reader` is the administrator who wants to know. They hear nothing about
//! libraries that they may not see.

use crate::error::Result;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

/// A film or a series of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title {
    /// Absent for one that the library has forgotten.
    pub id: Option<Uuid>,
    pub is_series: bool,
    pub name: String,
    pub year: Option<i32>,
    /// Where its poster is at TMDB.
    pub poster: Option<String>,
}

/// What an origin has brought last, the newest first.
pub async fn newest(
    pool: &PgPool,
    origin: Uuid,
    reader: Uuid,
    limit: i64,
) -> Result<Vec<Title>> {
    Ok(sqlx::query_as!(
        Title,
        r#"
        SELECT brought.id, brought.is_series AS "is_series!",
               coalesce(film.title, show.title, '') AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster
        FROM (
            SELECT coalesce(episode.series_id, file.media_id) AS id,
                   episode.id IS NOT NULL AS is_series,
                   min(file.discovered_at) AS at
            FROM ferrex.media_files file
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
            WHERE file.origin_id = $1 AND file.is_available
              AND file.library_id IN (
                  SELECT id FROM ferrex.libraries
                  WHERE ferrex.content_account_can_read_library($2, id))
            GROUP BY 1, 2
            ORDER BY 3 DESC, 1
            LIMIT $3
        ) brought
        LEFT JOIN ferrex.movie_references film ON film.id = brought.id
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = brought.id
        LEFT JOIN ferrex.series show ON show.id = brought.id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = brought.id
        ORDER BY brought.at DESC, brought.id
        "#,
        origin,
        reader,
        limit,
    )
    .fetch_all(pool)
    .await?)
}

/// What an origin calls these films and series of the library, as far as it
/// plays them. That can be another name than the one that they have here.
pub async fn listed(
    pool: &PgPool,
    origin: Uuid,
    titles: &[Uuid],
) -> Result<HashMap<Uuid, String>> {
    let rows = sqlx::query!(
        r#"
        SELECT title.id AS "id!", offer.title AS "title!"
        FROM unnest($2::uuid[]) AS title(id)
        CROSS JOIN LATERAL (
            SELECT coalesce(whole.title, part.title) AS title
            FROM ferrex.media_files file
            JOIN ferrex.origin_offers part ON part.id = file.offer_id
            LEFT JOIN ferrex.origin_offers whole ON whole.id = part.series_id
            WHERE file.origin_id = $1 AND file.media_id IN (
                SELECT title.id
                UNION ALL
                SELECT episode.id FROM ferrex.episode_references episode
                WHERE episode.series_id = title.id)
            ORDER BY file.is_available DESC, file.id
            LIMIT 1
        ) offer
        "#,
        origin,
        titles,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows.map(|row| (row.id, row.title)).collect())
}

/// How many titles an origin has brought since then.
pub async fn came_since(
    pool: &PgPool,
    origin: Uuid,
    since: DateTime<Utc>,
) -> Result<i64> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "many!"
        FROM (
            SELECT FROM ferrex.media_files file
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
            WHERE file.origin_id = $1 AND file.is_available
            GROUP BY coalesce(episode.series_id, file.media_id)
            HAVING min(file.discovered_at) >= $2
        ) title
        "#,
        origin,
        since,
    )
    .fetch_one(pool)
    .await?)
}

/// What people watched from an origin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watched {
    /// How many times on each day.
    pub days: Vec<i64>,
    /// How many people.
    pub people: i64,
    /// What they watched, the most frequent first.
    pub titles: Vec<Often>,
}

/// A title, and how many times somebody watched it. For a series, that is how
/// many of its episodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Often {
    pub title: Title,
    pub times: i64,
}

/// What people watched on so many days, the first of which begins `since`.
pub async fn watched(
    pool: &PgPool,
    origin: Uuid,
    reader: Uuid,
    since: DateTime<Utc>,
    days: usize,
) -> Result<Watched> {
    let by_day = sqlx::query!(
        r#"
        SELECT floor(extract(epoch FROM watched.started_at - $3) / 86400)
                   ::integer AS "day!",
               count(*) AS "times!"
        FROM ferrex.playback_history watched
        WHERE watched.origin_id = $1 AND watched.started_at >= $3
          AND ferrex.content_account_can_read_library($2, watched.library_id)
        GROUP BY 1
        "#,
        origin,
        reader,
        since,
    );
    let people = sqlx::query_scalar!(
        r#"
        SELECT count(DISTINCT watched.user_id) AS "people!"
        FROM ferrex.playback_history watched
        WHERE watched.origin_id = $1 AND watched.started_at >= $3
          AND ferrex.content_account_can_read_library($2, watched.library_id)
        "#,
        origin,
        reader,
        since,
    );
    let titles = sqlx::query!(
        r#"
        SELECT often.id, often.is_series AS "is_series!", often.name AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster,
               often.times AS "times!"
        FROM (
            SELECT watched.title_id AS id,
                   watched.episode IS NOT NULL AS is_series,
                   max(watched.title) AS name,
                   CASE WHEN watched.episode IS NULL THEN count(*)
                        ELSE count(DISTINCT (watched.season, watched.episode))
                   END AS times
            FROM ferrex.playback_history watched
            WHERE watched.origin_id = $1 AND watched.started_at >= $3
              AND ferrex.content_account_can_read_library(
                  $2, watched.library_id)
            GROUP BY watched.title_id, watched.episode IS NULL,
                     watched.episode IS NOT NULL,
                     CASE WHEN watched.title_id IS NULL
                          THEN watched.title END
        ) often
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = often.id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = often.id
        ORDER BY often.times DESC, lower(often.name)
        LIMIT 30
        "#,
        origin,
        reader,
        since,
    );
    let (by_day, people, titles) = tokio::try_join!(
        by_day.fetch_all(pool),
        people.fetch_one(pool),
        titles.fetch_all(pool),
    )?;
    let mut all = Watched {
        days: vec![0; days],
        people,
        titles: Vec::new(),
    };
    for row in by_day {
        let day = usize::try_from(row.day).ok();
        if let Some(day) = day.and_then(|day| all.days.get_mut(day)) {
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
    all.titles = titles.collect();
    Ok(all)
}

/// Somebody with an account here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    /// They may watch from the origin.
    pub may: bool,
    /// When they last did.
    pub last_at: Option<DateTime<Utc>>,
}

/// Everybody who can sign in, by name.
pub async fn people(
    pool: &PgPool,
    origin: Uuid,
    reader: Uuid,
) -> Result<Vec<Person>> {
    Ok(sqlx::query_as!(
        Person,
        r#"
        SELECT account.id, account.display_name AS name,
               ferrex.may_watch_from(account.id, $1) AS "may!",
               (SELECT max(watched.ended_at)
                FROM ferrex.playback_history watched
                WHERE watched.origin_id = $1
                  AND watched.user_id = account.id
                  AND ferrex.content_account_can_read_library(
                      $2, watched.library_id)) AS last_at
        FROM ferrex.users account
        WHERE account.is_active
        ORDER BY lower(account.display_name), account.id
        "#,
        origin,
        reader,
    )
    .fetch_all(pool)
    .await?)
}

/// Somebody who watches a file at this moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watching {
    pub user: Uuid,
    /// What they are called.
    pub name: String,
    pub file: Uuid,
    /// The film, or the series of an episode.
    pub title: String,
    pub season: Option<i16>,
    pub episode: Option<i16>,
    /// How large its picture is.
    pub height: Option<i32>,
}

/// What these people watch, for each account with its file. Those that
/// `reader` may not hear of are missing.
pub async fn watching(
    pool: &PgPool,
    reader: Uuid,
    now: &[(Uuid, Uuid)],
) -> Result<Vec<Watching>> {
    let (users, files): (Vec<Uuid>, Vec<Uuid>) = now.iter().copied().unzip();
    Ok(sqlx::query_as!(
        Watching,
        r#"
        SELECT DISTINCT ON (account.id, file.id)
               account.id AS user, account.display_name AS name,
               file.id AS file,
               coalesce(film.title, show.title, file.filename) AS "title!",
               episode.season_number AS "season?",
               episode.episode_number AS "episode?",
               coalesce(offer.height, ferrex.catalog_index_number(
                   file.technical_metadata->>'height')::integer) AS height
        FROM unnest($2::uuid[], $3::uuid[]) AS now(user_id, file_id)
        JOIN ferrex.users account ON account.id = now.user_id
        JOIN ferrex.media_files file ON file.id = now.file_id
        LEFT JOIN ferrex.movie_references film ON film.id = file.media_id
        LEFT JOIN ferrex.episode_references episode
          ON episode.id = file.media_id
        LEFT JOIN ferrex.series show ON show.id = episode.series_id
        LEFT JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
        WHERE ferrex.content_account_can_read_library($1, file.library_id)
        ORDER BY account.id, file.id
        "#,
        reader,
        &users,
        &files,
    )
    .fetch_all(pool)
    .await?)
}

/// What nobody can play while an origin is away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waits {
    /// How many films and series that nothing else plays.
    pub films: i64,
    pub series: i64,
    /// Some of them, the best known first.
    pub titles: Vec<Title>,
}

/// Titles that play from this origin and from nowhere else. A series is one of
/// them as soon as one of its episodes is.
pub async fn waits(
    pool: &PgPool,
    origin: Uuid,
    reader: Uuid,
    limit: i64,
) -> Result<Waits> {
    let rows = sqlx::query!(
        r#"
        SELECT alone.id, alone.is_series AS "is_series!",
               coalesce(film.title, show.title, '') AS "name!",
               extract(year FROM coalesce(
                   seen.release_date, aired.first_air_date))::integer AS year,
               coalesce(seen.poster_path, aired.poster_path) AS poster,
               count(*) FILTER (WHERE NOT alone.is_series) OVER () AS "films!",
               count(*) FILTER (WHERE alone.is_series) OVER () AS "series!"
        FROM (
            SELECT DISTINCT coalesce(episode.series_id, file.media_id) AS id,
                   episode.id IS NOT NULL AS is_series
            FROM ferrex.media_files file
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
            WHERE file.origin_id = $1 AND file.is_available
              AND file.library_id IN (
                  SELECT id FROM ferrex.libraries
                  WHERE ferrex.content_account_can_read_library($2, id))
              AND NOT EXISTS (
                  SELECT FROM ferrex.media_files other
                  LEFT JOIN ferrex.origins another
                    ON another.id = other.origin_id
                  WHERE other.media_id = file.media_id AND other.is_available
                    AND other.origin_id IS DISTINCT FROM $1
                    AND (other.origin_id IS NULL OR another.enabled
                         AND another.trouble IS NULL))
        ) alone
        LEFT JOIN ferrex.movie_references film ON film.id = alone.id
        LEFT JOIN ferrex.movie_metadata seen ON seen.movie_id = alone.id
        LEFT JOIN ferrex.series show ON show.id = alone.id
        LEFT JOIN ferrex.series_metadata aired ON aired.series_id = alone.id
        ORDER BY coalesce(seen.popularity, aired.popularity) DESC NULLS LAST,
                 alone.id
        LIMIT $3
        "#,
        origin,
        reader,
        limit,
    );
    let rows = rows.fetch_all(pool).await?;
    let (films, series) =
        rows.first().map_or((0, 0), |row| (row.films, row.series));
    let titles = rows.into_iter().map(|row| Title {
        id: row.id,
        is_series: row.is_series,
        name: row.name,
        year: row.year,
        poster: row.poster,
    });
    Ok(Waits {
        films,
        series,
        titles: titles.collect(),
    })
}
