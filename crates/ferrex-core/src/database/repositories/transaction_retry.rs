//! Bounded retries of entire PostgreSQL transactions with confirmed rollback.
use crate::error::{MediaError, Result};
use futures::future::BoxFuture;
use sqlx::{Connection, PgPool, Postgres, Transaction};
use std::time::Duration;

/// Snapshot policy for one complete repository operation.
#[derive(Clone, Copy, Debug)]
pub enum TransactionIsolation {
    ReadCommitted,
    RepeatableRead,
}

/// True only for PostgreSQL failures which guarantee the transaction aborted.
pub fn is_transaction_retry(error: &MediaError) -> bool {
    matches!(error, MediaError::Database(sqlx::Error::Database(db))
        if matches!(db.code().as_deref(), Some("40001" | "40P01")))
}

/// Run at most three whole attempts, preserving the caller's command identity.
/// The callback must perform all work through `tx` and have no external effects.
/// It must clone any immutable captured request into each returned future.
/// Only confirmed PostgreSQL rollback permits retry; an unknown COMMIT outcome
/// is returned unchanged and must never be presented as rejected delivery.
pub async fn retry_transaction<T: Send>(
    pool: &PgPool,
    isolation: TransactionIsolation,
    exhausted_code: &'static str,
    mut operation: impl for<'a> FnMut(
        &'a mut Transaction<'static, Postgres>,
    ) -> BoxFuture<'a, Result<T>>,
) -> Result<T> {
    for attempt in 1..=3 {
        let mut tx = pool.begin().await?;
        match isolation {
            TransactionIsolation::ReadCommitted => {
                sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .execute(&mut *tx)
                    .await?
            }
            TransactionIsolation::RepeatableRead => {
                sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                    .execute(&mut *tx)
                    .await?
            }
        };
        sqlx::query!("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        let failure = match operation(&mut tx).await {
            Ok(value) => match tx.commit().await {
                Ok(()) => return Ok(value),
                Err(error) => {
                    let error = MediaError::Database(error);
                    // COMMIT returning one of these SQLSTATEs is PostgreSQL's
                    // confirmation that this transaction was rolled back.
                    if !is_transaction_retry(&error) {
                        return Err(error);
                    }
                    error
                }
            },
            Err(error) => {
                let retryable = is_transaction_retry(&error);
                // A canceled query future may leave its PostgreSQL response
                // unread. Drain it before asking SQLx to send ROLLBACK; a
                // pending query error is not a failed rollback. A second flush
                // must reach ReadyForQuery, then rollback must be acknowledged.
                match tx.flush().await {
                    Ok(()) => {}
                    Err(sqlx::Error::Database(_)) => tx.flush().await?,
                    Err(error) => return Err(error.into()),
                }
                // Do not claim rejection if rollback itself cannot be confirmed.
                tx.rollback().await?;
                if !retryable {
                    return Err(error);
                }
                error
            }
        };
        tracing::warn!(attempt, code = exhausted_code, error = %failure,
            "PostgreSQL transaction rolled back; retrying whole operation");
        if attempt == 3 {
            return Err(MediaError::RetryableTransaction(exhausted_code));
        }
        let jitter = 10 + u64::from(rand::random::<u8>()) % 31;
        tokio::time::sleep(Duration::from_millis(jitter * attempt)).await;
    }
    unreachable!("three bounded attempts return a result")
}
