//! What the server does in the background, for people to see and to repeat.

use crate::infra::{app_state::AppState, log::hide};
use anyhow::Context;
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::jobs::{Failure, Jobs, Which, Work};
use ferrex_core::{
    database::repositories::origins::{self, taken},
    domain::{
        scan::orchestration::{job::JobKind, problem::ProblemCode},
        server_changes::{Author, Change, Target},
    },
    types::LibraryId,
};
use serde_json::json;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// More would not be read.
const FAILURES: i64 = 100;

/// Each kind of work: its name, and what to call it.
const KINDS: [(JobKind, &str, &str); 8] = [
    (JobKind::FolderScan, "scan", "Reading folders"),
    (JobKind::SeriesResolve, "series", "Finding series"),
    (JobKind::MediaAnalyze, "analyze", "Looking into files"),
    (JobKind::EpisodeMatch, "episode", "Finding episodes"),
    (JobKind::MetadataEnrich, "metadata", "Getting details"),
    (JobKind::IndexUpsert, "index", "Adding to the library"),
    (JobKind::ImageFetch, "image", "Getting artwork"),
    (
        JobKind::TranscriptExtract,
        "transcript",
        "Reading subtitles",
    ),
];

fn title(kind: i16) -> (&'static str, &'static str) {
    let known = KINDS.iter().find(|(one, ..)| *one as i16 == kind);
    known.map_or(("other", "Other work"), |(_, name, title)| (name, title))
}

fn kind(name: &str) -> Option<i16> {
    let known = KINDS.iter().find(|(_, one, _)| *one == name);
    known.map(|(kind, ..)| *kind as i16)
}

/// What a job is about: the path or the id that its key ends with. A title of
/// a source is nowhere on a disk, so that one has its name instead.
fn about(key: &str, sources: &HashMap<Uuid, String>) -> String {
    // `metadata:LIBRARY:/media/Films/Arrival (2016)/Arrival.mkv`
    let what = key.splitn(3, ':').last().unwrap_or(key);
    let Some((source, title)) = taken::named(what) else {
        return what.to_owned();
    };
    match sources.get(&source) {
        Some(source) => format!("{title}, from {source}"),
        None => title.to_owned(),
    }
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Everything that is going on. What it is about is only told of libraries that
/// `reader` may see.
pub async fn read(state: &AppState, reader: Uuid) -> anyhow::Result<Jobs> {
    let postgres = state.postgres();
    let pool = postgres.pool();
    let sources = origins::all(pool).await?.into_iter();
    let sources = sources.map(|one| (one.id, one.name)).collect();
    Ok(Jobs {
        work: work(pool, reader, &sources).await?,
        failed: failed(pool, reader, &sources).await?,
        regular: state.regular().list(),
    })
}

async fn work(
    pool: &PgPool,
    reader: Uuid,
    sources: &HashMap<Uuid, String>,
) -> anyhow::Result<Vec<Work>> {
    let counts = sqlx::query!(
        r#"SELECT kind,
                  count(*) FILTER (WHERE state = 'leased') AS "running!",
                  count(*) FILTER (
                      WHERE state = 'ready' AND available_at <= now()
                  ) AS "waiting!",
                  count(*) FILTER (
                      WHERE state = 'deferred'
                         OR state = 'ready' AND available_at > now()
                  ) AS "later!",
                  count(*) FILTER (
                      WHERE state IN ('failed', 'dead_letter')
                  ) AS "failed!",
                  count(*) FILTER (
                      WHERE state = 'completed'
                        AND updated_at > now() - interval '24 hours'
                  ) AS "done!"
           FROM orchestrator_jobs
           GROUP BY kind"#
    )
    .fetch_all(pool)
    .await?;
    let running = sqlx::query!(
        "SELECT kind, dedupe_key FROM orchestrator_jobs
         WHERE state = 'leased'
           AND ferrex.content_account_can_read_library($1, library_id)
         ORDER BY available_at LIMIT 60",
        reader
    )
    .fetch_all(pool)
    .await?;
    let mut now: BTreeMap<i16, Vec<String>> = BTreeMap::new();
    for row in running {
        let some = now.entry(row.kind).or_default();
        if some.len() < 5 {
            some.push(about(&row.dedupe_key, sources));
        }
    }
    let count = |number: i64| u64::try_from(number).unwrap_or(0);
    let work = KINDS.into_iter().map(|(kind, name, title)| {
        let number = kind as i16;
        let counted = counts.iter().find(|row| row.kind == number);
        Work {
            kind: name.into(),
            title: title.into(),
            running: counted.map_or(0, |row| count(row.running)),
            waiting: counted.map_or(0, |row| count(row.waiting)),
            later: counted.map_or(0, |row| count(row.later)),
            failed: counted.map_or(0, |row| count(row.failed)),
            done: counted.map_or(0, |row| count(row.done)),
            now: now.remove(&number).unwrap_or_default(),
        }
    });
    Ok(work.collect())
}

async fn failed(
    pool: &PgPool,
    reader: Uuid,
    sources: &HashMap<Uuid, String>,
) -> anyhow::Result<Vec<Failure>> {
    let rows = sqlx::query!(
        r#"SELECT j.kind, j.library_id, l.name AS library,
                  COALESCE(j.last_error, '') AS "reason!",
                  l.library_type = 'tvshows' AS "is_series!",
                  count(*) AS "count!", max(j.updated_at) AS "at!",
                  (array_agg(j.dedupe_key ORDER BY j.updated_at DESC))[1:5]
                      AS "about!"
           FROM orchestrator_jobs j
           JOIN libraries l ON l.id = j.library_id
           WHERE j.state IN ('failed', 'dead_letter')
             AND ferrex.content_account_can_read_library($2, l.id)
           GROUP BY 1, 2, 3, 4, 5
           ORDER BY max(j.updated_at) DESC
           LIMIT $1"#,
        FAILURES,
        reader
    )
    .fetch_all(pool)
    .await?;
    let failures = rows.into_iter().map(|row| {
        let (name, title) = title(row.kind);
        Failure {
            title: title.into(),
            library: row.library,
            count: u64::try_from(row.count).unwrap_or(0),
            at: said(row.at),
            about: row.about.iter().map(|key| about(key, sources)).collect(),
            why: why(row.kind, row.is_series, &row.reason),
            which: Which {
                kind: name.into(),
                library: row.library_id.to_string(),
                reason: row.reason,
            },
        }
    });
    Ok(failures.collect())
}

/// What happened, in the words that scans have for files. Nobody has put
/// other errors into words, so they stay as they are.
fn why(kind: i16, about_episode: bool, error: &str) -> String {
    let Ok(kind) = JobKind::from_i16(kind) else {
        return error.to_owned();
    };
    match ProblemCode::of_failed_job(kind, about_episode, Some(error)) {
        ProblemCode::InternalError if !error.is_empty() => error.to_owned(),
        code => code.brief().to_owned(),
    }
}

/// What to do with work that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// Do it once more, as if it were new.
    TryAgain,
    /// Forget that it was tried.
    Forget,
}

/// Deals with a group of failed work. Returns how much that was.
pub async fn deal_with(
    pool: &PgPool,
    which: &Which,
    then: Then,
    author: &Author,
) -> anyhow::Result<u64> {
    let kind = kind(&which.kind).context("there is no such work")?;
    let library: Uuid = which.library.parse()?;
    let mut tx = pool.begin().await?;
    let done = match then {
        // The same work may be queued anew already. Two of them would only
        // get in each other's way, so the failed one goes then.
        Then::TryAgain => {
            let gone = sqlx::query!(
                "DELETE FROM orchestrator_jobs j
                 WHERE j.state IN ('failed', 'dead_letter') AND j.kind = $1
                   AND j.library_id = $2 AND COALESCE(j.last_error, '') = $3
                   AND EXISTS (
                       SELECT 1 FROM orchestrator_jobs other
                       WHERE other.dedupe_key = j.dedupe_key
                         AND other.state IN ('ready', 'deferred', 'leased')
                   )",
                kind,
                library,
                which.reason,
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            let again = sqlx::query!(
                "UPDATE orchestrator_jobs j
                 SET state = 'ready', attempts = 0, available_at = now(),
                     last_error = NULL, updated_at = now(),
                     lease_owner = NULL, lease_id = NULL,
                     lease_expires_at = NULL
                 WHERE j.id IN (
                     SELECT DISTINCT ON (dedupe_key) id
                     FROM orchestrator_jobs
                     WHERE state IN ('failed', 'dead_letter') AND kind = $1
                       AND library_id = $2
                       AND COALESCE(last_error, '') = $3
                     ORDER BY dedupe_key, updated_at DESC
                 )",
                kind,
                library,
                which.reason,
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            gone + again
        }
        Then::Forget => sqlx::query!(
            "DELETE FROM orchestrator_jobs
             WHERE state IN ('failed', 'dead_letter') AND kind = $1
               AND library_id = $2 AND COALESCE(last_error, '') = $3",
            kind,
            library,
            which.reason,
        )
        .execute(&mut *tx)
        .await?
        .rows_affected(),
    };
    if done > 0 {
        let library = LibraryId(library);
        let library = Target::find_library(&mut *tx, library).await?;
        let (action, words) = match then {
            Then::TryAgain => ("task.retry", "Tried failed work again"),
            Then::Forget => ("task.forget", "Forgot failed work"),
        };
        let title = title(kind).1;
        let summary = format!("{words} in {}: {title}", library.name());
        let change = Change::new(action, library, summary)
            .before(json!({"failed": done, "reason": hide(&which.reason)}));
        author.record(&mut *tx, change).await?;
    }
    tx.commit().await?;
    Ok(done)
}

/// A line for the log about a group of failed work.
pub fn say(which: &Which) -> String {
    let Some(kind) = kind(&which.kind) else {
        return format!("Other work: {}", which.reason);
    };
    format!("{}: {}", title(kind).1, why(kind, false, &which.reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_ends_with_what_the_job_is_about() {
        let library = Uuid::nil();
        let source = Uuid::from_u128(7);
        let sources = HashMap::from([(source, "North TV".to_owned())]);
        let about =
            |path: &str| about(&format!("metadata:{library}:{path}"), &sources);
        let path = "/media/Films/Alien: Covenant (2017)/film.mkv";
        assert_eq!(about(path), path);
        let named = |source| {
            format!("ferrex-source:/{source}/Heat (1995)/Heat (1995) [7].mkv")
        };
        assert_eq!(about(&named(source)), "Heat (1995), from North TV");
        assert_eq!(about(&named(library)), "Heat (1995)", "it is gone");
        assert_eq!(super::about("odd", &sources), "odd");
    }

    #[test]
    fn a_failure_is_put_into_words_where_there_are_any() {
        let words = |kind, error| why(kind as i16, false, error);
        for (kind, error, said) in [
            (
                JobKind::MetadataEnrich,
                "media_match_ambiguous",
                "Several titles fit the name equally well",
            ),
            (
                JobKind::ImageFetch,
                "TMDB request failed with status 404 Not Found",
                "The artwork does not exist any more",
            ),
            (JobKind::IndexUpsert, "row 7 is odd", "row 7 is odd"),
        ] {
            assert_eq!(words(kind, error), said, "{error}");
        }
    }

    #[test]
    fn every_kind_of_work_has_a_name() {
        for one in JobKind::all_kinds() {
            assert_ne!(title(*one as i16).0, "other", "{one:?}");
        }
    }
}
