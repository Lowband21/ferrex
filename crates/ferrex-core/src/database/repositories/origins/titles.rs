//! What the library has of a title that an origin offers as well.

use crate::{
    database::repositories::title_sources::{self, TitleSource},
    error::Result,
};
use ferrex_model::LibraryId;
use sqlx::PgPool;
use uuid::Uuid;

/// A film or a series of the library, with all that plays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Here {
    pub id: Uuid,
    pub library: LibraryId,
    pub name: String,
    pub year: Option<i32>,
    /// How long a film is.
    pub minutes: Option<i32>,
    /// Who directed a film.
    pub by: Option<String>,
    pub story: Option<String>,
    /// Where its pictures are at TMDB.
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    /// Comes first what plays unless somebody picks something else.
    pub plays: Vec<Plays>,
}

/// Something that plays a title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plays {
    /// The origin that has it, with its name. `None` for this server itself.
    pub from: Option<(Uuid, String)>,
    pub height: Option<i32>,
    pub hdr: bool,
    pub languages: Vec<String>,
    /// How many episodes of a series.
    pub episodes: Option<i64>,
}

impl Plays {
    fn of(one: TitleSource) -> Self {
        let height = one.quality.height;
        Self {
            from: one.from.map(|from| (from.id, from.name)),
            height: height.and_then(|height| i32::try_from(height).ok()),
            hdr: one.quality.hdr,
            languages: one.languages,
            episodes: None,
        }
    }
}

/// The title of the library with this number at TMDB, if there is one that
/// everybody may have. One that this server has itself comes first.
pub async fn numbered(
    pool: &PgPool,
    is_series: bool,
    tmdb_id: i64,
) -> Result<Option<Uuid>> {
    let id = sqlx::query_scalar!(
        r#"
        SELECT title.id AS "id!"
        FROM (
            SELECT film.id, film.library_id, film.discovered_at,
                   file.origin_id IS NULL AS own
            FROM ferrex.movie_references film
            JOIN ferrex.media_files file
              ON file.id = film.file_id AND file.is_available
            WHERE NOT $2 AND film.tmdb_id = $1
            UNION ALL
            SELECT show.id, show.library_id, show.discovered_at,
                   bool_or(file.origin_id IS NULL)
            FROM ferrex.series show
            JOIN ferrex.episode_references episode
              ON episode.series_id = show.id
            JOIN ferrex.media_files file
              ON file.id = episode.file_id AND file.is_available
            WHERE $2 AND show.tmdb_id = $1
            GROUP BY show.id
        ) title
        JOIN ferrex.libraries library ON library.id = title.library_id
        WHERE library.private_owner_id IS NULL AND library.enabled
        ORDER BY title.own DESC, title.discovered_at
        LIMIT 1
        "#,
        tmdb_id,
        is_series,
    );
    Ok(id.fetch_optional(pool).await?)
}

/// A title of the library, unless `reader` may not see it.
pub async fn read(
    pool: &PgPool,
    reader: Uuid,
    is_series: bool,
    id: Uuid,
) -> Result<Option<Here>> {
    match is_series {
        true => series(pool, reader, id).await,
        false => film(pool, reader, id).await,
    }
}

async fn film(pool: &PgPool, reader: Uuid, id: Uuid) -> Result<Option<Here>> {
    let row = sqlx::query!(
        r#"
        SELECT film.library_id, film.file_id, film.title,
               extract(year FROM about.release_date)::integer AS year,
               about.runtime AS "runtime?", about.overview AS "overview?",
               about.poster_path AS "poster?",
               about.backdrop_path AS "backdrop?",
               (SELECT string_agg(person.name, ', ' ORDER BY person.name)
                FROM ferrex.movie_crew crew
                JOIN ferrex.persons person ON person.id = crew.person_id
                WHERE crew.movie_id = film.id AND crew.job = 'Director')
                   AS by
        FROM ferrex.movie_references film
        LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
        WHERE film.id = $1
          AND ferrex.content_account_can_read_library($2, film.library_id)
        "#,
        id,
        reader,
    );
    let Some(row) = row.fetch_optional(pool).await? else {
        return Ok(None);
    };
    let plays = title_sources::of_film(pool, id, row.file_id).await?;
    Ok(Some(Here {
        id,
        library: LibraryId(row.library_id),
        name: row.title,
        year: row.year,
        minutes: row.runtime.filter(|long| *long > 0),
        by: row.by,
        story: row.overview.filter(|story| !story.is_empty()),
        poster: row.poster,
        backdrop: row.backdrop,
        plays: plays.into_iter().map(Plays::of).collect(),
    }))
}

async fn series(pool: &PgPool, reader: Uuid, id: Uuid) -> Result<Option<Here>> {
    let row = sqlx::query!(
        r#"
        SELECT show.library_id, show.title,
               extract(year FROM about.first_air_date)::integer AS year,
               about.overview AS "overview?", about.poster_path AS "poster?",
               about.backdrop_path AS "backdrop?"
        FROM ferrex.series show
        LEFT JOIN ferrex.series_metadata about ON about.series_id = show.id
        WHERE show.id = $1
          AND ferrex.content_account_can_read_library($2, show.library_id)
        "#,
        id,
        reader,
    );
    let Some(row) = row.fetch_optional(pool).await? else {
        return Ok(None);
    };
    // Whoever has the first file that an episode goes by comes first.
    let plays = sqlx::query!(
        r#"
        SELECT origin.id AS "origin?", origin.name AS "name?",
               count(DISTINCT member.episode_id) AS "episodes!",
               max(coalesce(offer.height, ferrex.catalog_index_number(
                   file.technical_metadata->>'height')::integer)) AS height,
               bool_or(coalesce(offer.hdr, file.technical_metadata
                   ->>'color_transfer' IN ('smpte2084', 'arib-std-b67'), false))
                   AS "hdr!",
               coalesce(array_agg(DISTINCT offer.language)
                   FILTER (WHERE offer.language IS NOT NULL), '{}')
                   AS "languages!"
        FROM ferrex.episode_references episode
        JOIN ferrex.episode_file_memberships member
          ON member.episode_id = episode.id
        JOIN ferrex.media_files file
          ON file.id = member.file_id AND file.is_available
         AND file.tombstoned_at IS NULL
        LEFT JOIN ferrex.origins origin ON origin.id = file.origin_id
        LEFT JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
        WHERE episode.series_id = $1
        GROUP BY origin.id, origin.name, origin.position
        ORDER BY count(DISTINCT episode.id)
                     FILTER (WHERE episode.file_id = file.id) DESC,
                 origin.position NULLS FIRST
        "#,
        id,
    );
    let plays = plays.fetch_all(pool).await?.into_iter().map(|row| Plays {
        from: row.origin.zip(row.name),
        height: row.height,
        hdr: row.hdr,
        languages: row.languages,
        episodes: Some(row.episodes),
    });
    Ok(Some(Here {
        id,
        library: LibraryId(row.library_id),
        name: row.title,
        year: row.year,
        minutes: None,
        by: None,
        story: row.overview.filter(|story| !story.is_empty()),
        poster: row.poster,
        backdrop: row.backdrop,
        plays: plays.collect(),
    }))
}
