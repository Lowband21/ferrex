//! Files and folders that a scan could not use, for the people who run the
//! server.
//!
//! The queue writes a problem in the transaction that ends its job, and solves
//! it when the same job ends well. Problem rows are always locked after the
//! queue row of their job, and among each other in the order of path and code.

use std::collections::HashSet;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction};
use tracing::warn;
use uuid::Uuid;

use super::{match_decisions, match_verdicts};
use crate::{
    api::types::{MediaProblem, MediaProblemKind, MediaProblemsResponse},
    domain::scan::orchestration::{
        job::{ImageFetchJob, JobKind, JobPayload},
        lease::JobLease,
        persistence::lock_job_lineage,
        problem::{Ignored, MediaProblemLog, ProblemCode},
        work_planning::PlanningError,
    },
    error::{MediaError, Result},
    types::{LibraryId, VideoMediaType},
};

#[derive(Clone, Debug)]
pub struct MediaProblems {
    pool: PgPool,
}

/// Which problems to list.
#[derive(Clone, Debug)]
pub struct MediaProblemFilter {
    pub libraries: Vec<LibraryId>,
    pub kind: Option<MediaProblemKind>,
    pub unresolved: bool,
}

/// Who says that something is wrong.
struct Reporter<'a> {
    library_id: Uuid,
    source: &'a str,
    finding: bool,
    correlation_id: Option<Uuid>,
}

/// A job that has just failed for good.
pub(crate) struct FailedJob<'a> {
    pub library_id: LibraryId,
    pub dedupe_key: &'a str,
    pub payload: &'a JobPayload,
    pub correlation_id: Option<Uuid>,
    pub error: Option<&'a str>,
}

impl MediaProblems {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Problems by the time they were last seen, latest first.
    pub async fn list(
        &self,
        filter: &MediaProblemFilter,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<MediaProblemsResponse> {
        let (before, before_id) = match cursor {
            Some(cursor) => {
                let (before, before_id) = parse_cursor(cursor)?;
                (Some(before), Some(before_id))
            }
            None => (None, None),
        };
        let libraries: Vec<Uuid> =
            filter.libraries.iter().map(|id| id.to_uuid()).collect();
        let mut rows = sqlx::query!(
            r#"
            SELECT id, library_id, path, media_file_id, code, kind, message,
                   last_run_id, first_seen, last_seen, occurrences, resolved_at
            FROM ferrex.media_problems
            WHERE library_id = ANY($1)
              AND ($2::text IS NULL OR kind = $2)
              AND (resolved_at IS NULL OR NOT $3)
              AND (last_seen, id) < (
                  COALESCE($4, 'infinity'::timestamptz),
                  COALESCE($5, 'ffffffff-ffff-ffff-ffff-ffffffffffff'::uuid)
              )
            ORDER BY last_seen DESC, id DESC
            LIMIT $6
            "#,
            &libraries,
            filter.kind.map(MediaProblemKind::as_str),
            filter.unresolved,
            before,
            before_id,
            i64::from(limit) + 1,
        )
        .fetch_all(&self.pool)
        .await?;

        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = match rows.last() {
            Some(last) if more => Some(cursor_after(last.last_seen, last.id)?),
            _ => None,
        };
        let problems = rows
            .into_iter()
            .map(|row| {
                Ok(MediaProblem {
                    id: row.id,
                    library_id: LibraryId(row.library_id),
                    path: row.path,
                    media_file_id: row.media_file_id,
                    kind: MediaProblemKind::parse(&row.kind).ok_or_else(
                        || {
                            MediaError::Internal(format!(
                                "unknown kind of media problem '{}'",
                                row.kind
                            ))
                        },
                    )?,
                    code: row.code,
                    message: row.message,
                    last_run_id: row.last_run_id,
                    first_seen: row.first_seen,
                    last_seen: row.last_seen,
                    occurrences: row.occurrences.max(1) as u32,
                    resolved_at: row.resolved_at,
                })
            })
            .collect::<Result<_>>()?;
        Ok(MediaProblemsResponse {
            problems,
            next_cursor,
        })
    }

    /// Keep the folders that a scan or a sweep could not plan. The ones that
    /// failed to be planned before and are not among them are solved.
    pub async fn report_planning(
        &self,
        library_id: LibraryId,
        correlation_id: Option<Uuid>,
        errors: &[PlanningError],
    ) -> Result<()> {
        let source = format!("plan:{library_id}");
        let problems: Vec<_> = errors
            .iter()
            .map(|error| (error.path.clone(), error.code))
            .collect();
        let mut tx = self.pool.begin().await?;
        let reporter = Reporter {
            library_id: library_id.to_uuid(),
            source: &source,
            finding: false,
            correlation_id,
        };
        store(&mut tx, &reporter, &problems).await?;
        // A folder can have another problem than before.
        let (paths, codes): (Vec<_>, Vec<_>) = problems
            .into_iter()
            .map(|(path, code)| (path, code.as_str().to_owned()))
            .unzip();
        sqlx::query!(
            r#"
            UPDATE ferrex.media_problems
            SET resolved_at = NOW()
            WHERE source = $1 AND resolved_at IS NULL
              AND (path, code) NOT IN (
                  SELECT * FROM unnest($2::text[], $3::text[])
              )
            "#,
            source,
            &paths,
            &codes,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

impl MediaProblems {
    /// Puts back into the queue what failed for this reason alone, now that it
    /// is gone. Returns how many files and folders that are. The episodes of a
    /// series wait for it once more.
    pub async fn try_again(&self, code: ProblemCode) -> Result<u64> {
        let libraries = sqlx::query_scalar!(
            r#"
            SELECT DISTINCT library_id
            FROM ferrex.media_problems
            WHERE code = $1 AND resolved_at IS NULL
            ORDER BY library_id
            "#,
            code.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        let mut files = 0;
        for library in libraries {
            let mut tx = self.pool.begin().await?;
            lock_job_lineage(&mut tx, library).await?;
            files += put_back(&mut tx, library, code).await?;
            tx.commit().await?;
        }
        Ok(files)
    }
}

#[async_trait]
impl MediaProblemLog for MediaProblems {
    async fn report(
        &self,
        lease: &JobLease,
        found: Vec<(String, ProblemCode)>,
    ) -> Result<()> {
        if found.is_empty() {
            return Ok(());
        }
        let mut connection = self.pool.acquire().await?;
        let reporter = Reporter {
            library_id: lease.job.payload.library_id().to_uuid(),
            source: &lease.job.dedupe_key,
            finding: true,
            correlation_id: lease.job.correlation_id,
        };
        store(&mut connection, &reporter, &found).await
    }

    async fn open_in_folder(
        &self,
        library_id: LibraryId,
        folder: &str,
    ) -> Result<HashSet<String>> {
        Ok(sqlx::query_scalar!(
            r#"
            SELECT path
            FROM ferrex.media_problems
            WHERE library_id = $1 AND folder = $2 AND resolved_at IS NULL
            "#,
            library_id.to_uuid(),
            folder,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect())
    }

    async fn ignored_in_folder(
        &self,
        library_id: LibraryId,
        folder: &str,
    ) -> Result<Ignored> {
        match_verdicts::ignored(&self.pool, library_id.to_uuid(), folder).await
    }

    async fn notice_again(
        &self,
        library_id: LibraryId,
        paths: Vec<String>,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let library = library_id.to_uuid();
        match_verdicts::notice_again(&self.pool, library, &paths).await
    }

    async fn forget_paths(
        &self,
        library_id: LibraryId,
        paths: Vec<String>,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        sqlx::query!(
            r#"
            UPDATE ferrex.media_problems
            SET resolved_at = NOW()
            WHERE id IN (
                SELECT problem.id
                FROM ferrex.media_problems problem
                WHERE problem.library_id = $1
                  AND problem.resolved_at IS NULL
                  AND EXISTS (
                      SELECT 1
                      FROM unnest($2::text[]) AS gone(path)
                      WHERE problem.path = gone.path
                         OR starts_with(problem.path, gone.path || '/')
                  )
                ORDER BY problem.path, problem.code
                FOR UPDATE
            )
            "#,
            library_id.to_uuid(),
            &paths,
        )
        .execute(&self.pool)
        .await?;
        match_decisions::forget(&self.pool, library_id, &paths).await
    }
}

/// Keep why a job failed, as a part of the transaction that ends it. A problem
/// that cannot be stored must not hold the job in the queue.
pub(crate) async fn record_failed_job(
    tx: &mut Transaction<'_, Postgres>,
    job: FailedJob<'_>,
) {
    let stored = async {
        let mut savepoint = tx.begin().await?;
        store_failed_job(&mut savepoint, &job).await?;
        savepoint.commit().await?;
        Ok::<_, MediaError>(())
    }
    .await;
    if let Err(error) = stored {
        warn!(job = %job.dedupe_key, %error, "failed to store why a scan job failed");
    }
}

async fn store_failed_job(
    connection: &mut PgConnection,
    job: &FailedJob<'_>,
) -> Result<()> {
    let library_id = job.library_id.to_uuid();
    let path = match job.payload {
        JobPayload::ImageFetch(image) => {
            image_path(connection, library_id, image).await?
        }
        JobPayload::TranscriptExtract(transcript) => {
            Some(transcript.path_norm.clone())
        }
        payload => payload
            .kind()
            .stored_path(job.dedupe_key)
            .map(str::to_owned),
    };
    // A portrait belongs to a person and to no file.
    let Some(path) = path else {
        return Ok(());
    };
    let about_episode = match job.payload {
        JobPayload::EpisodeMatch(_) => true,
        JobPayload::MetadataEnrich(job) => {
            job.variant == VideoMediaType::Episode
        }
        _ => false,
    };
    let code = ProblemCode::of_failed_job(
        job.payload.kind(),
        about_episode,
        job.error,
    );
    let reporter = Reporter {
        library_id,
        source: job.dedupe_key,
        finding: false,
        correlation_id: job.correlation_id,
    };
    // The job can fail for another reason than last time.
    sqlx::query!(
        r#"
        WITH known AS (
            SELECT id
            FROM ferrex.media_problems
            WHERE library_id = $1 AND path = $2
            ORDER BY code
            FOR UPDATE
        )
        UPDATE ferrex.media_problems problem
        SET resolved_at = NOW()
        FROM known
        WHERE problem.id = known.id
          AND problem.source = $3 AND problem.code <> $4
          AND NOT problem.finding AND problem.resolved_at IS NULL
        "#,
        library_id,
        path,
        job.dedupe_key,
        code.as_str(),
    )
    .execute(&mut *connection)
    .await?;
    store(connection, &reporter, &[(path, code)]).await
}

async fn put_back(
    connection: &mut PgConnection,
    library: Uuid,
    code: ProblemCode,
) -> Result<u64> {
    // A series that has failed lets its episodes go at once, so it has to be
    // open again before they wait for it.
    let series = sqlx::query_scalar!(
        r#"
        WITH failed AS (
            SELECT root.series_root_path
            FROM ferrex.series_scan_state root
            WHERE root.library_id = $1 AND root.status = 'failed'
              AND EXISTS (
                  SELECT
                  FROM ferrex.media_problems problem
                  JOIN ferrex.orchestrator_jobs job
                    ON job.dedupe_key = problem.source AND job.kind = $3
                   AND job.state <> 'completed'
                  WHERE problem.library_id = $1 AND problem.code = $2
                    AND problem.path = root.series_root_path
                    AND problem.resolved_at IS NULL
              )
            ORDER BY root.series_root_path
            FOR UPDATE OF root
        )
        UPDATE ferrex.series_scan_state root
        SET status = 'discovered', failed_at = NULL, failure_reason = NULL,
            updated_at = now()
        FROM failed
        WHERE root.library_id = $1
          AND root.series_root_path = failed.series_root_path
        RETURNING root.series_root_path
        "#,
        library,
        code.as_str(),
        JobKind::SeriesResolve as i16,
    )
    .fetch_all(&mut *connection)
    .await?;
    let jobs = sqlx::query!(
        r#"
        WITH wanted AS (
            SELECT problem.source, NULL AS waits_for
            FROM ferrex.media_problems problem
            WHERE problem.library_id = $1 AND problem.code = $2
              AND problem.resolved_at IS NULL
            UNION ALL
            SELECT problem.source, 'series_root:' || root.path
            FROM unnest($3::text[]) AS root(path)
            JOIN ferrex.media_problems problem
              ON problem.library_id = $1
             AND starts_with(problem.path, root.path || '/')
            WHERE problem.code = 'series_unresolved'
              AND problem.resolved_at IS NULL
        )
        SELECT DISTINCT ON (job.dedupe_key)
               job.id,
               CASE WHEN job.kind = $4 THEN wanted.waits_for END AS waits_for
        FROM wanted
        JOIN ferrex.orchestrator_jobs job ON job.dedupe_key = wanted.source
        WHERE job.library_id = $1 AND job.state IN ('failed','dead_letter')
        ORDER BY job.dedupe_key, job.updated_at DESC
        "#,
        library,
        code.as_str(),
        &series,
        JobKind::EpisodeMatch as i16,
    )
    .fetch_all(&mut *connection)
    .await?;
    let (jobs, waits): (Vec<_>, Vec<_>) =
        jobs.into_iter().map(|job| (job.id, job.waits_for)).unzip();
    // The same work may be queued anew already. Two of them would only get in
    // each other's way.
    sqlx::query!(
        r#"
        DELETE FROM ferrex.orchestrator_jobs job
        WHERE job.id = ANY($1)
          AND EXISTS (
              SELECT
              FROM ferrex.orchestrator_jobs other
              WHERE other.dedupe_key = job.dedupe_key
                AND other.state IN ('ready','deferred','leased')
          )
        "#,
        &jobs,
    )
    .execute(&mut *connection)
    .await?;
    // The scan that wanted this may be over or cancelled, so that it goes on
    // for its own sake.
    sqlx::query!(
        r#"
        WITH again AS (
            UPDATE ferrex.orchestrator_jobs job
            SET state = CASE WHEN one.waits_for IS NULL THEN 'ready'
                        ELSE 'deferred' END,
                dependency_key = one.waits_for, correlation_id = NULL,
                attempts = 0, available_at = now(), last_error = NULL,
                lease_owner = NULL, lease_id = NULL, lease_expires_at = NULL,
                updated_at = now()
            FROM unnest($1::uuid[], $2::text[]) AS one(id, waits_for)
            WHERE job.id = one.id
            RETURNING job.id
        )
        INSERT INTO ferrex.orchestrator_job_enrollments (correlation_id, job_id)
        SELECT id, id FROM again
        ON CONFLICT DO NOTHING
        "#,
        &jobs,
        &waits as &[Option<String>],
    )
    .execute(&mut *connection)
    .await?;
    // Somebody can have removed the work since. Then a scan finds the file.
    let alone = sqlx::query_scalar!(
        r#"
        SELECT problem.path
        FROM ferrex.media_problems problem
        WHERE problem.library_id = $1 AND problem.code = $2
          AND problem.resolved_at IS NULL
          AND NOT EXISTS (
              SELECT
              FROM ferrex.orchestrator_jobs job
              WHERE job.dedupe_key = problem.source
                AND job.state <> 'completed'
          )
        "#,
        library,
        code.as_str(),
    )
    .fetch_all(&mut *connection)
    .await?;
    if !alone.is_empty() {
        match_verdicts::look_again(connection, library, &alone).await?;
    }
    Ok((jobs.len() + alone.len()) as u64)
}

/// The film, episode or series folder that an artwork belongs to.
async fn image_path(
    connection: &mut PgConnection,
    library_id: Uuid,
    image: &ImageFetchJob,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT COALESCE(
            (
                SELECT file.file_path
                FROM media_files file
                WHERE file.media_id = image.media_id
                  AND file.library_id = $1
                ORDER BY file.is_available DESC, file.file_path
                LIMIT 1
            ),
            (
                SELECT state.series_root_path
                FROM series_scan_state state
                WHERE state.library_id = $1
                  AND state.series_id = COALESCE(
                      (
                          SELECT season.series_id
                          FROM season_references season
                          WHERE season.id = image.media_id
                      ),
                      image.media_id
                  )
                ORDER BY state.series_root_path
                LIMIT 1
            )
        ) AS path
        FROM tmdb_image_variants image
        WHERE image.id = $2
        "#,
        library_id,
        image.iid,
    )
    .fetch_optional(connection)
    .await?
    .flatten())
}

async fn store(
    connection: &mut PgConnection,
    reporter: &Reporter<'_>,
    problems: &[(String, ProblemCode)],
) -> Result<()> {
    if problems.is_empty() {
        return Ok(());
    }
    let column = |value: fn(ProblemCode) -> &'static str| -> Vec<String> {
        problems
            .iter()
            .map(|(_, code)| value(*code).to_owned())
            .collect()
    };
    let paths: Vec<String> =
        problems.iter().map(|(path, _)| path.clone()).collect();
    sqlx::query!(
        r#"
        INSERT INTO ferrex.media_problems AS problem (
            library_id, path, media_file_id, code, kind, message,
            source, finding, last_run_id
        )
        SELECT DISTINCT ON (seen.path, seen.code)
               $1::uuid, seen.path, file.id, seen.code, seen.kind, seen.message,
               $2::text, $3::boolean, (
                   SELECT run.scan_id
                   FROM library_scan_runs run
                   WHERE run.correlation_id = $4
                   LIMIT 1
               )
        FROM unnest($5::text[], $6::text[], $7::text[], $8::text[])
             AS seen(path, code, kind, message)
        LEFT JOIN media_files file
          ON file.file_path = seen.path AND file.library_id = $1
        WHERE NOT EXISTS (
            SELECT
            FROM ferrex.match_verdicts said
            WHERE said.library_id = $1
              AND said.place = ferrex.place_in($1, seen.path)
              AND said.verdict = 'ignore'
        )
        ORDER BY seen.path, seen.code
        ON CONFLICT (library_id, path, code) DO UPDATE
        SET media_file_id = COALESCE(EXCLUDED.media_file_id, problem.media_file_id),
            kind = EXCLUDED.kind,
            message = EXCLUDED.message,
            source = EXCLUDED.source,
            finding = EXCLUDED.finding,
            last_run_id = EXCLUDED.last_run_id,
            last_seen = NOW(),
            occurrences = problem.occurrences + 1,
            resolved_at = NULL
        "#,
        reporter.library_id,
        reporter.source,
        reporter.finding,
        reporter.correlation_id,
        &paths,
        &column(ProblemCode::as_str),
        &column(|code| code.kind().as_str()),
        &column(ProblemCode::message),
    )
    .execute(connection)
    .await?;
    Ok(())
}

fn cursor_after(last_seen: DateTime<Utc>, id: Uuid) -> Result<String> {
    let position = serde_json::to_vec(&(last_seen, id))?;
    Ok(URL_SAFE_NO_PAD.encode(position))
}

fn parse_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid)> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|position| serde_json::from_slice(&position).ok())
        .ok_or_else(|| {
            MediaError::InvalidMedia("invalid_problem_cursor".into())
        })
}
