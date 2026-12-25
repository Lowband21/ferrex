//! Removes what nobody needs any more.
//!
//! Every scan, sign-in and changed file leaves rows behind. Without this the
//! database grows for as long as the server lives.

use crate::infra::{app_state::AppState, regular::Task};
use chrono::{DateTime, Utc};
use ferrex_console::clock::many;
use sqlx::{PgPool, postgres::PgQueryResult};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// So many rows at a time, so that nobody has to wait for a lock.
const STEP: i64 = 2_000;
/// Between two steps, for everyone else who uses the database.
const PAUSE: Duration = Duration::from_millis(50);
/// After the start, and between two rounds.
const SETTLE: Duration = Duration::from_secs(20 * 60);
const DAY: Duration = Duration::from_secs(24 * 3_600);

/// Goes on until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let regular = state.regular().clone();
    let mut pause = SETTLE;
    loop {
        let next = Utc::now() + pause;
        regular.due(Task::Upkeep, Some(next));
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(pause) => {}
            () = regular.wanted(Task::Upkeep) => {}
        }
        regular.begin(Task::Upkeep);
        let pool = state.postgres().pool().clone();
        let done = tokio::select! {
            () = stop.cancelled() => return,
            done = clean(&pool, Utc::now()) => done,
        };
        match &done {
            Ok(words) => info!("upkeep: {words}"),
            Err(error) => warn!(%error, "upkeep failed"),
        }
        let failed = done.is_err();
        regular.end(Task::Upkeep, done.map_err(|error| error.to_string()));
        pause = if failed { SETTLE } else { DAY };
    }
}

/// Removes everything that is old enough. Says what it was.
pub async fn clean(
    pool: &PgPool,
    now: DateTime<Utc>,
) -> Result<String, sqlx::Error> {
    let days = |days| now - chrono::TimeDelta::days(days);
    let mut said = Vec::new();
    let mut tell = |count: u64, one, more| {
        if count > 0 {
            said.push(many(count, one, more));
        }
    };

    // A scan that is still going on may count what its jobs came to.
    let jobs = steps(|| {
        sqlx::query!(
            "DELETE FROM orchestrator_jobs WHERE id IN (
                 SELECT j.id FROM orchestrator_jobs j
                 WHERE j.state = 'completed' AND j.updated_at < $1
                   AND NOT EXISTS (
                       SELECT 1 FROM library_scan_runs r
                       WHERE r.correlation_id = j.correlation_id
                         AND r.terminal_at IS NULL
                   )
                 LIMIT $2
             )",
            days(3),
            STEP,
        )
        .execute(pool)
    });
    tell(jobs.await?, "finished job", "finished jobs");

    // Everybody who follows a library has to be past an event.
    let events = steps(|| {
        sqlx::query!(
            "DELETE FROM file_watch_events WHERE id IN (
                 SELECT e.id FROM file_watch_events e
                 WHERE e.detected_at < $1
                   AND EXISTS (
                       SELECT 1 FROM file_watch_consumer_offsets o
                       WHERE o.library_id = e.library_id
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM file_watch_consumer_offsets o
                       WHERE o.library_id = e.library_id
                         AND (o.last_detected_at IS NULL
                              OR o.last_detected_at <= e.detected_at)
                   )
                 LIMIT $2
             )",
            days(7),
            STEP,
        )
        .execute(pool)
    });
    tell(events.await?, "file event", "file events");

    let tokens = steps(|| {
        sqlx::query!(
            "DELETE FROM auth_refresh_tokens WHERE id IN (
                 SELECT id FROM auth_refresh_tokens
                 WHERE expires_at < $1 OR revoked_at < $1 LIMIT $2
             )",
            days(30),
            STEP,
        )
        .execute(pool)
    });
    let sessions = steps(|| {
        sqlx::query!(
            "DELETE FROM auth_sessions WHERE id IN (
                 SELECT id FROM auth_sessions
                 WHERE expires_at < $1 OR revoked_at < $1 LIMIT $2
             )",
            days(30),
            STEP,
        )
        .execute(pool)
    });
    let expired = tokens.await? + sessions.await?;
    tell(expired, "expired sign-in", "expired sign-ins");

    let entries = steps(|| {
        sqlx::query!(
            "DELETE FROM auth_events WHERE id IN (
                 SELECT id FROM auth_events WHERE created_at < $1 LIMIT $2
             )",
            days(180),
            STEP,
        )
        .execute(pool)
    });
    tell(entries.await?, "old sign-in record", "old sign-in records");

    Ok(match said.as_slice() {
        [] => "Nothing to remove".into(),
        some => format!("Removed {}", some.join(", ")),
    })
}

/// Repeats a step until it finds less than it could take.
async fn steps<Step>(mut step: impl FnMut() -> Step) -> sqlx::Result<u64>
where
    Step: Future<Output = sqlx::Result<PgQueryResult>>,
{
    let mut all = 0;
    loop {
        let gone = step().await?.rows_affected();
        all += gone;
        if gone < STEP as u64 {
            return Ok(all);
        }
        tokio::time::sleep(PAUSE).await;
    }
}
