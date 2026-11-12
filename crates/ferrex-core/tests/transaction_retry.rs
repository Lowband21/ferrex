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
