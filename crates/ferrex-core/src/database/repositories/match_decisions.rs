//! Why each film and each series has its title.

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use ferrex_model::playback::facts::AudioTrack;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::PgPool;
use std::path::Path;
use uuid::Uuid;

use super::{
    match_hints,
    match_verdicts::{chosen_on, found, title_before},
};
use crate::{
    domain::scan::actors::provider::{
        decision::{Decision, MatchLog, Measured},
        evidence::{About, Household, ProviderId, Subject, Title, spoken},
    },
    error::{MediaError, Result},
    types::LibraryId,
};

#[derive(Clone, Debug)]
pub struct MatchDecisions {
    pool: PgPool,
}

/// A decision as it is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptDecision {
    pub id: Uuid,
    pub decided_at: DateTime<Utc>,
    pub decision: Decision,
}

/// Something that the library has, and nobody knows why it has that title.
#[derive(Clone, Debug, PartialEq)]
pub struct Undecided {
    pub library_id: LibraryId,
    /// The file of a film or the folder of a series.
    pub path: String,
    pub media_id: Uuid,
    /// Whether a film has its folder for itself.
    pub own_folder: bool,
    pub about: About,
}

impl MatchDecisions {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The decision about a film file or the folder of a series.
    pub async fn about(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<KeptDecision>> {
        let id = sqlx::query_scalar!(
            r#"SELECT ferrex.place_id($1, $2) AS "id!""#,
            library_id.to_uuid(),
            path,
        )
        .fetch_one(&self.pool)
        .await?;
        self.get(id).await
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<KeptDecision>> {
        sqlx::query_as!(
            DecisionRow,
            r#"
            SELECT id AS "id!", library_id, subject, path, media_id, said,
                   candidates, chosen, how, grade, reasons, decided_at,
                   measured, compared
            FROM ferrex.match_decisions
            WHERE id = $1
            "#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?
        .map(KeptDecision::try_from)
        .transpose()
    }

    /// The decisions with these ids, as far as there are any.
    pub async fn of(&self, ids: &[Uuid]) -> Result<Vec<KeptDecision>> {
        sqlx::query_as!(
            DecisionRow,
            r#"
            SELECT id AS "id!", library_id, subject, path, media_id, said,
                   candidates, chosen, how, grade, reasons, decided_at,
                   measured, compared
            FROM ferrex.match_decisions
            WHERE id = ANY($1)
            "#,
            ids,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(KeptDecision::try_from)
        .collect()
    }

    /// Films without a decision, in the order of their paths after this one.
    /// A file that was renamed is one of them.
    pub async fn undecided_films(
        &self,
        after: &str,
        limit: i64,
    ) -> Result<Vec<Undecided>> {
        let rows = sqlx::query!(
            r#"
            SELECT file.library_id, file.file_path, film.id AS media_id,
                   film.tmdb_id AS "tmdb_id!", about.title, about.original_title,
                   about.release_date, about.runtime, about.poster_path,
                   about.backdrop_path, about.vote_count, about.imdb_id,
                   (
                       SELECT whole.payload->>'original_language'
                       FROM media_metadata_snapshots whole
                       WHERE whole.media_kind = 'movie'
                         AND whole.media_id = film.id
                   ) AS language,
                   ARRAY(
                       SELECT other.title
                       FROM movie_alternative_titles other
                       WHERE other.movie_id = film.id
                       UNION
                       SELECT other.title
                       FROM movie_translations other
                       WHERE other.movie_id = film.id AND other.title <> ''
                   ) AS "other_names!",
                   ARRAY(
                       SELECT language.iso_639_1
                       FROM movie_spoken_languages language
                       WHERE language.movie_id = film.id
                         AND language.iso_639_1 IS NOT NULL
                   ) AS "spoken!",
                   ARRAY(
                       SELECT DISTINCT person.name
                       FROM movie_crew crew
                       JOIN persons person ON person.id = crew.person_id
                       WHERE crew.movie_id = film.id AND crew.job = 'Director'
                   ) AS "by!",
                   NOT EXISTS (
                       SELECT 1
                       FROM unnest(library.paths) AS root(path)
                       WHERE rtrim(root.path, '/')
                           = regexp_replace(file.file_path, '/[^/]*$', '')
                   ) AS "own_folder!"
            FROM media_files file
            JOIN movie_references film ON film.id = file.media_id
            JOIN movie_metadata about ON about.movie_id = film.id
            JOIN libraries library ON library.id = file.library_id
            WHERE file.media_type = 'movie'
              AND file.is_available
              AND file.file_path > $1
              AND film.tmdb_id > 0
              AND NOT EXISTS (
                  SELECT 1
                  FROM ferrex.match_decisions known
                  WHERE known.id
                      = ferrex.place_id(file.library_id, file.file_path)
              )
            ORDER BY file.file_path
            LIMIT $2
            "#,
            after,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| Undecided {
                library_id: LibraryId(row.library_id),
                path: row.file_path,
                media_id: row.media_id,
                own_folder: row.own_folder,
                about: About {
                    numbers: numbers(Some(row.tmdb_id), row.imdb_id, None),
                    title: Title {
                        tmdb_id: row.tmdb_id.unsigned_abs(),
                        name: row.title,
                        original_name: row.original_title.unwrap_or_default(),
                        year: year(row.release_date),
                        language: row.language,
                        poster_path: row.poster_path,
                        backdrop_path: row.backdrop_path,
                        votes: count(row.vote_count),
                        popularity: 0.0,
                    },
                    other_names: row.other_names,
                    minutes: row.runtime.map(i32::unsigned_abs),
                    spoken: row.spoken,
                    by: row.by,
                },
            })
            .collect())
    }

    /// The same for the folders of series.
    pub async fn undecided_series(
        &self,
        after: &str,
        limit: i64,
    ) -> Result<Vec<Undecided>> {
        let rows = sqlx::query!(
            r#"
            SELECT folder.library_id, folder.series_root_path,
                   series.id AS media_id, series.tmdb_id AS "tmdb_id!",
                   about.name, about.original_name, about.first_air_date,
                   about.poster_path, about.backdrop_path, about.vote_count,
                   about.imdb_id, about.tvdb_id,
                   (
                       SELECT whole.payload->>'original_language'
                       FROM media_metadata_snapshots whole
                       WHERE whole.media_kind = 'series'
                         AND whole.media_id = series.id
                   ) AS language,
                   ARRAY(
                       SELECT other.title
                       FROM series_translations other
                       WHERE other.series_id = series.id AND other.title <> ''
                   ) AS "other_names!",
                   ARRAY(
                       SELECT language.iso_639_1
                       FROM series_spoken_languages language
                       WHERE language.series_id = series.id
                         AND language.iso_639_1 IS NOT NULL
                   ) AS "spoken!"
            FROM series_scan_state folder
            JOIN series ON series.id = folder.series_id
            JOIN series_metadata about ON about.series_id = series.id
            WHERE folder.series_root_path > $1
              AND series.tmdb_id > 0
              AND NOT EXISTS (
                  SELECT 1
                  FROM ferrex.match_decisions known
                  WHERE known.id = ferrex.place_id(
                      folder.library_id, folder.series_root_path
                  )
              )
            ORDER BY folder.series_root_path
            LIMIT $2
            "#,
            after,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| Undecided {
                library_id: LibraryId(row.library_id),
                path: row.series_root_path,
                media_id: row.media_id,
                own_folder: true,
                about: About {
                    numbers: numbers(
                        Some(row.tmdb_id),
                        row.imdb_id,
                        row.tvdb_id,
                    ),
                    title: Title {
                        tmdb_id: row.tmdb_id.unsigned_abs(),
                        name: row.name,
                        original_name: row.original_name.unwrap_or_default(),
                        year: year(row.first_air_date),
                        language: row.language,
                        poster_path: row.poster_path,
                        backdrop_path: row.backdrop_path,
                        votes: count(row.vote_count),
                        popularity: 0.0,
                    },
                    other_names: row.other_names,
                    spoken: row.spoken,
                    ..About::default()
                },
            })
            .collect())
    }

    /// What the inspection of files found since these were decided, for some
    /// of them. An inspection does not count if the file is another one since
    /// then, or if it will be tried again.
    pub async fn unmeasured(
        &self,
        limit: i64,
    ) -> Result<Vec<(Uuid, Measured)>> {
        let films = sqlx::query!(
            r#"
            SELECT decision.id AS "id!",
                   (seen.facts->>'duration')::float8 / 60 AS minutes,
                   COALESCE(seen.facts->'audio', '[]') AS "audio!"
            FROM ferrex.match_decisions decision
            JOIN media_files file ON file.id = decision.file_id
            JOIN media_inspections seen ON seen.media_file_id = file.id
            WHERE NOT decision.measured
              AND seen.complete
              AND seen.retry_at IS NULL
              AND (
                  file.updated_at > seen.inspected_at
                  AND (
                      file.file_size <> seen.source_size
                      OR file.fingerprint_mtime_ms <> seen.source_modified_ms
                  )
              ) IS NOT TRUE
            ORDER BY decision.id
            LIMIT $1
            "#,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        // A few episodes say enough about a series. A file with several of
        // them is as long as they are together, so it does not count.
        let series = sqlx::query!(
            r#"
            SELECT decision.id AS "id!", episodes.minutes, episodes.episode,
                   COALESCE(episodes.audio, '[]') AS "audio!"
            FROM ferrex.match_decisions decision
            CROSS JOIN LATERAL (
                SELECT count(DISTINCT file.id) AS files,
                       count(DISTINCT seen.media_file_id) AS tried,
                       count(DISTINCT seen.media_file_id) FILTER (
                           WHERE seen.complete AND seen.retry_at IS NULL
                       ) AS seen,
                       COALESCE(
                           percentile_disc(0.5) WITHIN GROUP (
                               ORDER BY (seen.facts->>'duration')::float8 / 60
                           ) FILTER (WHERE about.runtime > 0),
                           percentile_disc(0.5) WITHIN GROUP (
                               ORDER BY (seen.facts->>'duration')::float8 / 60
                           )
                       ) AS minutes,
                       percentile_disc(0.5) WITHIN GROUP (
                           ORDER BY about.runtime
                       ) FILTER (
                           WHERE about.runtime > 0
                             AND seen.facts->>'duration' IS NOT NULL
                       ) AS episode,
                       jsonb_agg(track.audio) AS audio
                FROM episode_references episode
                JOIN media_files file
                  ON file.id = episode.file_id AND file.is_available
                LEFT JOIN episode_metadata about
                  ON about.episode_id = episode.id
                LEFT JOIN media_inspections seen
                  ON seen.media_file_id = file.id
                 AND (
                     file.updated_at > seen.inspected_at
                     AND (
                         file.file_size <> seen.source_size
                         OR file.fingerprint_mtime_ms
                             <> seen.source_modified_ms
                     )
                 ) IS NOT TRUE
                LEFT JOIN LATERAL jsonb_array_elements(seen.facts->'audio')
                  AS track(audio) ON true
                WHERE episode.series_id = decision.media_id
                  AND NOT EXISTS (
                      SELECT 1
                      FROM episode_references other
                      WHERE other.file_id = episode.file_id
                        AND other.id <> episode.id
                  )
            ) episodes
            WHERE decision.subject = 'series'
              AND NOT decision.measured
              AND decision.media_id IS NOT NULL
              AND episodes.seen > 0
              AND (episodes.seen >= 5 OR episodes.tried = episodes.files)
            ORDER BY decision.id
            LIMIT $1
            "#,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        let films = films.into_iter().map(|row| {
            let found = Measured {
                minutes: row.minutes.map(whole),
                spoken: languages(row.audio),
                episode: None,
            };
            (row.id, found)
        });
        let series = series.into_iter().map(|row| {
            let found = Measured {
                minutes: row.minutes.map(whole),
                spoken: languages(row.audio),
                episode: row.episode.map(i32::unsigned_abs),
            };
            (row.id, found)
        });
        Ok(films.chain(series).collect())
    }

    /// Films in files that take so many minutes at most, and such files without
    /// a title, as far as somebody has looked into them.
    pub async fn short_films(&self, minutes: u32) -> Result<Vec<KeptDecision>> {
        sqlx::query_as!(
            DecisionRow,
            r#"
            SELECT decision.id AS "id!", decision.library_id, decision.subject,
                   decision.path, decision.media_id, decision.said,
                   decision.candidates, decision.chosen, decision.how,
                   decision.grade, decision.reasons, decision.decided_at,
                   decision.measured, decision.compared
            FROM ferrex.match_decisions decision
            WHERE decision.subject = 'film' AND decision.measured
              AND (decision.said->>'minutes')::bigint <= $1
              AND (
                  decision.media_id IS NULL
                  OR EXISTS (
                      SELECT
                      FROM ferrex.media_files file
                      WHERE file.id = decision.file_id
                        AND file.is_available AND file.missing_since IS NULL
                  )
              )
            ORDER BY decision.path
            "#,
            i64::from(minutes),
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(KeptDecision::try_from)
        .collect()
    }

    /// The last file that a scan stored is the one that a film plays. If that
    /// is much too short, the film plays one that is about as long as it is
    /// from now on. Says how many films there were.
    pub async fn play_whole_films(&self) -> Result<u64> {
        let changed = sqlx::query!(
            r#"
            WITH whole AS (
                SELECT DISTINCT ON (film.id) film.id, file.id AS file_id
                FROM ferrex.movie_references film
                JOIN ferrex.movie_metadata about ON about.movie_id = film.id
                JOIN ferrex.media_inspections short
                  ON short.media_file_id = film.file_id
                JOIN ferrex.media_files file
                  ON file.media_id = film.id AND file.id <> film.file_id
                 AND file.is_available AND file.missing_since IS NULL
                JOIN ferrex.media_inspections seen
                  ON seen.media_file_id = file.id
                WHERE (short.facts->>'duration')::float8 * 3
                      < about.runtime * 60
                  AND (seen.facts->>'duration')::float8 * 2
                      > about.runtime * 60
                ORDER BY film.id, file.discovered_at DESC, file.id
            )
            UPDATE ferrex.movie_references film
            SET file_id = whole.file_id
            FROM whole
            WHERE film.id = whole.id
            "#
        )
        .execute(&self.pool)
        .await?;
        Ok(changed.rows_affected())
    }

    /// Doubtful and missing titles whose candidates nobody has compared yet,
    /// the latest first. They wait for the inspection, but some files cannot
    /// be inspected for a long time.
    pub async fn uncompared(&self, limit: i64) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar!(
            r#"
            SELECT id AS "id!"
            FROM ferrex.match_decisions
            WHERE grade IN ('doubtful','unmatched')
              AND NOT compared
              AND (
                  measured
                  OR media_id IS NULL
                  OR decided_at < now() - interval '1 day'
              )
            ORDER BY decided_at DESC, id DESC
            LIMIT $1
            "#,
            limit,
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Languages that at least a fifth of the files of a library are in.
    pub async fn household(&self, library_id: LibraryId) -> Result<Household> {
        let rows = sqlx::query!(
            r#"
            WITH heard AS (
                SELECT file.id, seen.facts->'audio' AS audio
                FROM media_files file
                JOIN media_inspections seen ON seen.media_file_id = file.id
                WHERE file.library_id = $1 AND file.is_available
                  AND seen.facts IS NOT NULL
                  -- People take trailers in any language.
                  AND NOT EXISTS (
                      SELECT
                      FROM ferrex.trailers kept
                      WHERE kept.file_id = file.id
                  )
            )
            SELECT track.audio->>'language' AS "language!",
                   count(DISTINCT heard.id) AS "files!",
                   (SELECT count(*) FROM heard) AS "all!"
            FROM heard
            CROSS JOIN LATERAL jsonb_array_elements(heard.audio)
              AS track(audio)
            WHERE track.audio->>'language' IS NOT NULL
            GROUP BY 1
            "#,
            library_id.to_uuid(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter(|row| row.files * 5 >= row.all)
            .filter_map(|row| spoken(&row.language))
            .collect())
    }

    /// Keeps a decision unless there is one already.
    pub async fn add(&self, decision: &Decision) -> Result<()> {
        self.write(decision, false).await
    }

    /// Keeps what was found out about a decision, unless there is a new one
    /// meanwhile.
    pub async fn refine(&self, kept: &KeptDecision) -> Result<()> {
        let decision = &kept.decision;
        sqlx::query!(
            r#"
            UPDATE ferrex.match_decisions
            SET said = $3, candidates = $4, grade = $5, reasons = $6,
                measured = $7, compared = $8,
                waits_since = CASE WHEN $5::text IN ('doubtful','unmatched')
                              THEN COALESCE(waits_since, now()) END
            WHERE id = $1 AND decided_at = $2
            "#,
            kept.id,
            kept.decided_at,
            serde_json::to_value(&decision.said)?,
            serde_json::to_value(&decision.candidates)?,
            word(&decision.grade)?,
            &words(&decision.reasons)?,
            decision.measured,
            decision.compared,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn write(&self, decision: &Decision, replace: bool) -> Result<()> {
        sqlx::query!(
            r#"
            WITH file AS (
                SELECT id
                FROM media_files
                WHERE library_id = $1 AND file_path = $3 AND $2 = 'film'
            ),
            moved AS (
                -- The file was somewhere else the last time.
                DELETE FROM ferrex.match_decisions old
                USING file
                WHERE old.file_id = file.id AND old.path <> $3
            )
            INSERT INTO ferrex.match_decisions AS known (
                library_id, subject, path, file_id, media_id, said, candidates,
                chosen, how, grade, reasons, measured, compared, waits_since
            )
            SELECT $1, $2, $3, (SELECT id FROM file), $4, $5, $6, $7, $8, $9,
                   $10, $11, $12,
                   CASE WHEN $9::text IN ('doubtful','unmatched') THEN now() END
            -- It can have turned out to be a trailer in the meantime.
            WHERE NOT EXISTS (
                SELECT
                FROM ferrex.trailers kept
                JOIN file ON file.id = kept.file_id
            )
            ON CONFLICT (id) DO UPDATE
            SET subject = EXCLUDED.subject,
                file_id = EXCLUDED.file_id,
                media_id = EXCLUDED.media_id,
                said = EXCLUDED.said,
                candidates = EXCLUDED.candidates,
                chosen = EXCLUDED.chosen,
                how = EXCLUDED.how,
                grade = EXCLUDED.grade,
                reasons = EXCLUDED.reasons,
                measured = EXCLUDED.measured,
                compared = EXCLUDED.compared,
                decided_at = CASE WHEN known.how='local' AND EXCLUDED.how='local'
                      AND (known.subject,known.path,known.media_id,known.said)
                          IS NOT DISTINCT FROM (EXCLUDED.subject,EXCLUDED.path,EXCLUDED.media_id,EXCLUDED.said)
                    THEN known.decided_at ELSE now() END,
                waits_since = CASE WHEN EXCLUDED.waits_since IS NOT NULL
                              THEN COALESCE(known.waits_since, now()) END
            WHERE $13
            "#,
            decision.library_id.to_uuid(),
            word(&decision.subject)?,
            decision.path,
            decision.media_id,
            serde_json::to_value(&decision.said)?,
            serde_json::to_value(&decision.candidates)?,
            decision.chosen.map(number).transpose()?,
            word(&decision.how)?,
            word(&decision.grade)?,
            &words(&decision.reasons)?,
            decision.measured,
            decision.compared,
            replace,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[async_trait]
impl MatchLog for MatchDecisions {
    async fn chosen(
        &self,
        library_id: LibraryId,
        subject: Subject,
        path: &str,
    ) -> Result<Option<u64>> {
        let mut connection = self.pool.acquire().await?;
        let library = library_id.to_uuid();
        let chosen = chosen_on(&mut connection, library, subject, path).await?;
        Ok(chosen.and_then(|chosen| chosen.tmdb_id))
    }

    async fn before(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<u64>> {
        title_before(&self.pool, library_id.to_uuid(), path).await
    }

    async fn local_approval(
        &self,
        decision: &Decision,
    ) -> Result<Option<bool>> {
        Ok(sqlx::query_scalar!(r#"SELECT (
            verdict='local' AND path=$2 AND before #>> '{decision,subject}'=$3 AND
            before #> '{decision,said}'=$4::jsonb
        ) IS TRUE AS "approved!" FROM ferrex.match_verdicts
        WHERE library_id=$1 AND (place=$2 OR place=ferrex.place_in($1,$2))
        ORDER BY (place=$2) DESC LIMIT 1"#,
            decision.library_id.to_uuid(),&decision.path,word(&decision.subject)?,
            serde_json::to_value(&decision.said)?)
            .fetch_optional(&self.pool).await?)
    }

    async fn was_local(&self, item: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT FROM ferrex.local_watch_subjects WHERE item_id=$1) AS "known!""#,item)
            .fetch_one(&self.pool).await?)
    }

    async fn hinted(&self, path: &str) -> Result<Vec<ProviderId>> {
        let hint = match_hints::hinted(&self.pool, Path::new(path)).await?;
        let ids = hint.map(|hint| hint.ids).unwrap_or_default();
        Ok(numbers(ids.tmdb, ids.imdb, ids.tvdb))
    }

    async fn chosen_beside(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<u64>> {
        let chosen = sqlx::query_scalar!(
            r#"
            SELECT said.tmdb_id AS "tmdb_id!"
            FROM (SELECT ferrex.place_in($1, $2) AS place) here
            JOIN ferrex.match_verdicts said ON said.library_id = $1
            WHERE said.subject = 'film' AND said.verdict <> 'trailer'
              AND regexp_replace(said.place, '[^/]*$', '')
                  = regexp_replace(here.place, '[^/]*$', '')
              -- Any other folder can have several films.
              AND EXISTS (
                  SELECT
                  FROM ferrex.match_hints hint
                  WHERE hint.path = regexp_replace($2, '/[^/]*$', '')
              )
            ORDER BY said.decided_at DESC
            LIMIT 1
            "#,
            library_id.to_uuid(),
            path,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(chosen.map(i64::unsigned_abs))
    }

    async fn keep(&self, decision: &Decision) -> Result<()> {
        self.write(decision, true).await?;
        let mut connection = self.pool.acquire().await?;
        let library = decision.library_id.to_uuid();
        found(&mut connection, library, &decision.path).await
    }
}

/// Forgets what was decided about paths that are gone, with everything below
/// them. A file that the library still knows may come back.
pub(super) async fn forget(
    pool: &PgPool,
    library_id: LibraryId,
    paths: &[String],
) -> Result<()> {
    sqlx::query!(
        r#"
        DELETE FROM ferrex.match_decisions decision
        WHERE library_id = $1
          AND file_id IS NULL
          AND EXISTS (
              SELECT 1
              FROM unnest($2::text[]) AS gone(path)
              WHERE decision.path = gone.path
                 OR starts_with(decision.path, gone.path || '/')
          )
        "#,
        library_id.to_uuid(),
        paths,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A decision that was kept as a whole row.
pub(super) fn decision_from(row: Value) -> Result<Decision> {
    let row: DecisionRow = serde_json::from_value(row)?;
    Ok(KeptDecision::try_from(row)?.decision)
}

#[derive(Deserialize)]
struct DecisionRow {
    id: Uuid,
    library_id: Uuid,
    subject: String,
    path: String,
    media_id: Option<Uuid>,
    said: Value,
    candidates: Value,
    chosen: Option<i64>,
    how: String,
    grade: String,
    reasons: Vec<String>,
    decided_at: DateTime<Utc>,
    measured: bool,
    compared: bool,
}

impl TryFrom<DecisionRow> for KeptDecision {
    type Error = MediaError;

    fn try_from(row: DecisionRow) -> Result<Self> {
        Ok(Self {
            id: row.id,
            decided_at: row.decided_at,
            decision: Decision {
                library_id: LibraryId(row.library_id),
                subject: meaning(row.subject)?,
                path: row.path,
                media_id: row.media_id,
                said: serde_json::from_value(row.said)?,
                candidates: serde_json::from_value(row.candidates)?,
                chosen: row.chosen.map(i64::unsigned_abs),
                how: meaning(row.how)?,
                grade: meaning(row.grade)?,
                reasons: row
                    .reasons
                    .into_iter()
                    .map(meaning)
                    .collect::<Result<_>>()?,
                measured: row.measured,
                compared: row.compared,
            },
        })
    }
}

/// The word that a value is kept as.
fn word<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        Value::String(word) => Ok(word),
        other => Err(MediaError::Internal(format!("{other} is not a word"))),
    }
}

fn words<T: Serialize>(values: &[T]) -> Result<Vec<String>> {
    values.iter().map(word).collect()
}

fn meaning<T: DeserializeOwned>(word: String) -> Result<T> {
    Ok(serde_json::from_value(Value::String(word))?)
}

fn number(tmdb_id: u64) -> Result<i64> {
    i64::try_from(tmdb_id).map_err(|_| {
        MediaError::InvalidMedia(format!("{tmdb_id} is no number of TMDB"))
    })
}

fn numbers(
    tmdb: Option<i64>,
    imdb: Option<String>,
    tvdb: Option<i64>,
) -> Vec<ProviderId> {
    let tmdb = tmdb.map(|id| ProviderId::Tmdb(id.unsigned_abs()));
    let imdb = imdb.map(ProviderId::Imdb);
    let tvdb = tvdb.map(|id| ProviderId::Tvdb(id.unsigned_abs()));
    [tmdb, imdb, tvdb].into_iter().flatten().collect()
}

fn year(date: Option<NaiveDate>) -> Option<u16> {
    date.and_then(|date| u16::try_from(date.year()).ok())
}

fn count(votes: Option<i32>) -> u64 {
    votes.map_or(0, |votes| votes.unsigned_abs().into())
}

fn whole(minutes: f64) -> u32 {
    minutes.round().max(0.0) as u32
}

/// What people speak in a film. Those who talk about it do not count.
fn languages(audio: Value) -> Vec<String> {
    let tracks: Vec<Option<AudioTrack>> =
        serde_json::from_value(audio).unwrap_or_default();
    let mut languages: Vec<_> = tracks
        .into_iter()
        .flatten()
        .filter(|track| !track.label.commentary)
        .filter_map(|track| spoken(&track.label.language?))
        .collect();
    languages.sort_unstable();
    languages.dedup();
    languages
}
