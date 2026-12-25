//! Another transaction that needs the same rows.

use sqlx::PgPool;
use std::time::Duration;

/// Runs a change while somebody else has the rows that it takes first. As soon
/// as it waits for them, the other one goes on to take the next rows. If the
/// change had any of those already, both would wait for each other.
pub async fn beside<T>(
    pool: &PgPool,
    held: &str,
    next: &[&str],
    change: impl Future<Output = T>,
) -> T {
    let lock = |rows: &str| format!("SELECT FROM {rows} FOR UPDATE NOWAIT");
    let waits = "SELECT EXISTS(SELECT FROM pg_locks WHERE NOT granted AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))";
    let mut other = pool.begin().await.unwrap();
    sqlx::query(&lock(held)).execute(&mut *other).await.unwrap();
    let goes_on = async move {
        while !sqlx::query_scalar::<_, bool>(waits)
            .fetch_one(&mut *other)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for rows in next {
            let taken = sqlx::query(&lock(rows)).execute(&mut *other).await;
            assert!(taken.is_ok(), "the change has {rows} already: {taken:?}");
        }
        other.commit().await.unwrap();
    };
    let both = async { tokio::join!(change, goes_on).0 };
    let done = tokio::time::timeout(Duration::from_secs(20), both).await;
    done.expect("the change never waits, or never ends")
}
