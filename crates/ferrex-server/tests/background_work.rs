//! Failed work can be seen and repeated, and old rows go while those that
//! somebody needs stay.

use anyhow::Result;
use chrono::Utc;
use ferrex_console::jobs::Which;
use ferrex_core::domain::server_changes::Author;
use ferrex_server::infra::{
    jobs::{Then, deal_with},
    upkeep::clean,
};
use sqlx::PgPool;
use uuid::Uuid;

async fn library(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries(id, name, library_type, paths) \
         VALUES ($1, 'Films', 'movies', ARRAY['/media/films'])",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(id)
}

struct Job<'a> {
    library: Uuid,
    key: &'a str,
    state: &'a str,
    reason: Option<&'a str>,
    days_ago: i32,
    run: Option<Uuid>,
}

async fn job(pool: &PgPool, job: Job<'_>) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO orchestrator_jobs \
             (id, library_id, kind, payload, priority, state, attempts, \
              dedupe_key, last_error, updated_at, correlation_id) \
         VALUES ($1, $2, 3, '{}', 1, $3, 5, $4, $5, \
                 now() - make_interval(days => $6), $7)",
    )
    .bind(id)
    .bind(job.library)
    .bind(job.state)
    .bind(job.key)
    .bind(job.reason)
    .bind(job.days_ago)
    .bind(job.run)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn states(pool: &PgPool) -> Result<Vec<(String, String, i32)>> {
    let rows = sqlx::query_as(
        "SELECT dedupe_key, state::text, attempts FROM orchestrator_jobs \
         ORDER BY 1, 2",
    );
    Ok(rows.fetch_all(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn failed_work_is_repeated_once(pool: PgPool) -> Result<()> {
    let library = library(&pool).await?;
    let failed = |key, reason| Job {
        library,
        key,
        state: "dead_letter",
        reason: Some(reason),
        days_ago: 1,
        run: None,
    };
    // The same film failed twice, and a newer try waits for another one.
    job(&pool, failed("metadata:l:/a", "no answer")).await?;
    job(&pool, failed("metadata:l:/a", "no answer")).await?;
    job(&pool, failed("metadata:l:/b", "no answer")).await?;
    let waits = Job {
        state: "ready",
        ..failed("metadata:l:/b", "")
    };
    job(&pool, waits).await?;
    job(&pool, failed("metadata:l:/c", "no such title")).await?;

    let which = Which {
        kind: "metadata".into(),
        library: library.to_string(),
        reason: "no answer".into(),
    };
    let author = Author::default();
    let deal_with = async |then| deal_with(&pool, &which, then, &author).await;
    assert_eq!(deal_with(Then::TryAgain).await?, 2);
    let now = states(&pool).await?;
    let ready = |key: &str| {
        now.iter()
            .filter(|(k, s, _)| k == key && s == "ready")
            .count()
    };
    assert_eq!((ready("metadata:l:/a"), ready("metadata:l:/b")), (1, 1));
    assert_eq!(ready("metadata:l:/c"), 0, "it failed for another reason");

    assert_eq!(deal_with(Then::Forget).await?, 1);
    assert_eq!(deal_with(Then::Forget).await?, 0);
    let recorded: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT summary, before FROM server_changes ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    let [again, forgot] = [
        ("Tried failed work again", 2),
        ("Forgot failed work", 1),
    ]
    .map(|(words, failed)| {
        let summary = format!("{words} in Films: Getting details");
        let before =
            serde_json::json!({"failed": failed, "reason": "no answer"});
        (summary, before)
    });
    assert_eq!(
        recorded,
        [again, forgot],
        "once each, and only what was done"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_what_nobody_needs_is_removed(pool: PgPool) -> Result<()> {
    let library = library(&pool).await?;
    let done = |key, days_ago| Job {
        library,
        key,
        state: "completed",
        reason: None,
        days_ago,
        run: None,
    };
    job(&pool, done("old", 9)).await?;
    job(&pool, done("new", 1)).await?;
    job(
        &pool,
        Job {
            state: "dead_letter",
            ..done("failed", 90)
        },
    )
    .await?;

    let user = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO users(id, username, display_name) VALUES ($1, 'a', 'A')",
    )
    .bind(user)
    .execute(&pool)
    .await?;
    for (mark, days) in [("a", 60), ("b", 5)] {
        sqlx::query(
            "INSERT INTO auth_sessions \
                 (user_id, session_token_hash, created_at, expires_at) \
             VALUES ($1, $2, now() - interval '90 days', \
                     now() - make_interval(days => $3))",
        )
        .bind(user)
        .bind(mark.repeat(64))
        .bind(days)
        .execute(&pool)
        .await?;
    }

    for days in [31, 29] {
        sqlx::query(
            "INSERT INTO known_titles (kind, key, id, since) \
             VALUES ('movie', $1, uuidv7(), \
                     now() - make_interval(days => $2))",
        )
        .bind(format!("a film from {days} days ago"))
        .bind(days)
        .execute(&pool)
        .await?;
    }

    let said = clean(&pool, Utc::now(), 0).await?;
    assert_eq!(
        said,
        "Removed 1 finished job, 1 expired sign-in, 1 old title id"
    );
    let left: Vec<_> = states(&pool)
        .await?
        .into_iter()
        .map(|(key, ..)| key)
        .collect();
    assert_eq!(left, ["failed", "new"]);
    assert_eq!(clean(&pool, Utc::now(), 0).await?, "Nothing to remove");
    Ok(())
}
