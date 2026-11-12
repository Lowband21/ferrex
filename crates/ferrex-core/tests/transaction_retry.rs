//! Retry only complete transactions with a PostgreSQL-confirmed rollback.
use anyhow::Result;
use ferrex_core::{
    database::repositories::transaction_retry::*, error::MediaError,
};
use sqlx::PgPool;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use uuid::Uuid;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn retry_rolls_back_every_attempt_and_preserves_command_identity(
    pool: PgPool,
) -> Result<()> {
    sqlx::query("CREATE TABLE retry_proof (command_id uuid PRIMARY KEY)")
        .execute(&pool)
        .await?;
    for state in ["40001", "40P01"] {
        let attempts = Arc::new(AtomicUsize::new(0));
        let command = Uuid::now_v7();
        let value = retry_transaction(&pool, TransactionIsolation::RepeatableRead, "watch_retry", |tx| {
            let attempts = attempts.clone();
            Box::pin(async move {
                sqlx::query("INSERT INTO retry_proof VALUES ($1)").bind(command).execute(&mut **tx).await?;
                if attempts.fetch_add(1, Ordering::SeqCst) < 2 {
                    let sql = format!("DO $$ BEGIN RAISE EXCEPTION 'retry fixture' USING ERRCODE = '{state}'; END $$");
                    sqlx::query(&sql).execute(&mut **tx).await?;
                }
                Ok(command)
            })
        }).await?;
        assert_eq!(value, command);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM retry_proof WHERE command_id=$1",
        )
        .bind(command)
        .fetch_one(&pool)
        .await?;
        assert_eq!(rows, 1, "aborted attempts must not leak writes");
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let command = Uuid::now_v7();
    let result: Result<(), MediaError> = retry_transaction(&pool, TransactionIsolation::ReadCommitted, "watch_retry", |tx| {
        let attempts = attempts.clone();
        Box::pin(async move {
            attempts.fetch_add(1, Ordering::SeqCst);
            sqlx::query("INSERT INTO retry_proof VALUES ($1)").bind(command).execute(&mut **tx).await?;
            sqlx::query("DO $$ BEGIN RAISE EXCEPTION 'retry fixture' USING ERRCODE = '40001'; END $$").execute(&mut **tx).await?;
            Ok(())
        })
    }).await;
    assert!(matches!(
        result,
        Err(MediaError::RetryableTransaction("watch_retry"))
    ));
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM retry_proof WHERE command_id=$1",
    )
    .bind(command)
    .fetch_one(&pool)
    .await?;
    assert_eq!(rows, 0);
    // A non-rollback-class database failure never gets replayed.
    let attempts = Arc::new(AtomicUsize::new(0));
    let result: Result<(), MediaError> = retry_transaction(
        &pool,
        TransactionIsolation::ReadCommitted,
        "watch_retry",
        |tx| {
            let attempts = attempts.clone();
            Box::pin(async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                sqlx::query("SELECT 1 / 0").execute(&mut **tx).await?;
                Ok(())
            })
        },
    )
    .await;
    assert!(matches!(result, Err(MediaError::Database(_))));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn actual_postgres_deadlock_retries_entire_operation(
    pool: PgPool,
) -> Result<()> {
    sqlx::query(
        "CREATE TABLE retry_deadlock (id int PRIMARY KEY, value int NOT NULL)",
    )
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO retry_deadlock VALUES (1,0),(2,0)")
        .execute(&pool)
        .await?;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let attempts = Arc::new(AtomicUsize::new(0));
    async fn update_both(
        pool: PgPool,
        first: i32,
        second: i32,
        barrier: Arc<tokio::sync::Barrier>,
        attempts: Arc<AtomicUsize>,
    ) -> Result<()> {
        let local = Arc::new(AtomicUsize::new(0));
        retry_transaction(
            &pool,
            TransactionIsolation::ReadCommitted,
            "watch_retry",
            |tx| {
                let local = local.clone();
                let barrier = barrier.clone();
                let attempts = attempts.clone();
                Box::pin(async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    sqlx::query("SET LOCAL deadlock_timeout = '50ms'")
                        .execute(&mut **tx)
                        .await?;
                    sqlx::query(
                        "UPDATE retry_deadlock SET value=value+1 WHERE id=$1",
                    )
                    .bind(first)
                    .execute(&mut **tx)
                    .await?;
                    if local.fetch_add(1, Ordering::SeqCst) == 0 {
                        barrier.wait().await;
                    }
                    sqlx::query(
                        "UPDATE retry_deadlock SET value=value+1 WHERE id=$1",
                    )
                    .bind(second)
                    .execute(&mut **tx)
                    .await?;
                    Ok(())
                })
            },
        )
        .await?;
        Ok(())
    }
    let (a, b) = tokio::join!(
        update_both(pool.clone(), 1, 2, barrier.clone(), attempts.clone()),
        update_both(pool.clone(), 2, 1, barrier, attempts.clone())
    );
    a?;
    b?;
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        3,
        "one real deadlock victim must retry"
    );
    let values: Vec<i32> =
        sqlx::query_scalar("SELECT value FROM retry_deadlock ORDER BY id")
            .fetch_all(&pool)
            .await?;
    assert_eq!(
        values,
        vec![2, 2],
        "each complete transaction applies exactly once"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn requested_isolation_overrides_session_default_on_every_attempt(
    pool: PgPool,
) -> Result<()> {
    let configured = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query(
                    "SET default_transaction_isolation = 'serializable'",
                )
                .execute(connection)
                .await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await?;
    for (isolation, expected) in [
        (TransactionIsolation::ReadCommitted, "read committed"),
        (TransactionIsolation::RepeatableRead, "repeatable read"),
    ] {
        let attempts = Arc::new(AtomicUsize::new(0));
        let level=retry_transaction(&configured, isolation, "watch_retry", |tx| {
            let attempts=attempts.clone();
            Box::pin(async move {
                let default: String=sqlx::query_scalar("SHOW default_transaction_isolation").fetch_one(&mut **tx).await?;
                assert_eq!(default,"serializable");
                let current: String=sqlx::query_scalar("SHOW transaction_isolation").fetch_one(&mut **tx).await?;
                assert_eq!(current,expected);
                if attempts.fetch_add(1, Ordering::SeqCst)<2 {
                    sqlx::query("DO $$ BEGIN RAISE EXCEPTION 'isolation retry fixture' USING ERRCODE='40001'; END $$").execute(&mut **tx).await?;
                }
                Ok(current)
            })
        }).await?;
        assert_eq!(level, expected);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }
    configured.close().await;
    Ok(())
}
