//! One server-owned worker, with a database lease across server processes.
use ferrex_core::database::catalog_projection::{
    PublicationTiming, defer_failed, publish_observed, stage_next,
};
use sqlx::PgPool;
use std::time::Duration;
use tokio::{sync::broadcast, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use tracing::warn;

pub struct CatalogProjectionWorker {
    cancel: CancellationToken,
    task: JoinHandle<()>,
    timings: broadcast::Sender<PublicationTiming>,
}
impl CatalogProjectionWorker {
    pub fn spawn(pool: PgPool) -> Self {
        Self::spawn_with_cancellation(pool, CancellationToken::new())
    }

    pub fn spawn_with_cancellation(
        pool: PgPool,
        cancel: CancellationToken,
    ) -> Self {
        let token = cancel.clone();
        let (timings, _) = broadcast::channel(256);
        let observer = timings.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = token.cancelled() => return,
                    result = maintain(&pool,&observer) => {
                        if let Err(error) = result {
                            warn!(%error, "catalog projection refresh failed; retrying persisted dirty state");
                        }
                    }
                }
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        });
        Self {
            cancel,
            task,
            timings,
        }
    }

    /// Diagnostic only; bounded ring, never a readiness or publication receipt.
    pub fn subscribe_publications(
        &self,
    ) -> broadcast::Receiver<PublicationTiming> {
        self.timings.subscribe()
    }

    pub async fn shutdown(&mut self) {
        self.cancel.cancel();
        if tokio::time::timeout(Duration::from_secs(5), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}
impl Drop for CatalogProjectionWorker {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}
async fn maintain(
    pool: &PgPool,
    timings: &broadcast::Sender<PublicationTiming>,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    // A canceled worker must close its session, never return a session advisory
    // lock to the pool. PostgreSQL releases the lease when the socket closes.
    connection.close_on_drop();
    let acquired = sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_lock(764835091234::bigint) AS "acquired!""#
    )
    .fetch_one(&mut *connection)
    .await?;
    if !acquired {
        return Ok(());
    }
    // The old worker lease can disappear before a separately owned interrupted
    // publication socket finishes closing. Do no source/staging work until its
    // transaction advisory fence is actually released by PostgreSQL.
    let publication_clear = sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_lock(764835091235::bigint) AS "clear!""#
    )
    .fetch_one(&mut *connection)
    .await?;
    if !publication_clear {
        return Ok(());
    }
    sqlx::query_scalar!(
        r#"SELECT pg_advisory_unlock(764835091235::bigint) AS "released!""#
    )
    .fetch_one(&mut *connection)
    .await?;
    sqlx::query!("SET statement_timeout='60s'")
        .execute(&mut *connection)
        .await?;
    // Recover a crash after publish committed but before version retirement.
    // This bulk cleanup runs outside the global publication lock.
    sqlx::query!("DELETE FROM catalog_index_entries e WHERE NOT EXISTS(SELECT 1 FROM catalog_index_ready r WHERE r.library_id=e.library_id AND r.storage_generation=e.generation) AND NOT EXISTS(SELECT 1 FROM catalog_index_staging s WHERE s.library_id=e.library_id AND s.storage_generation=e.generation)")
        .execute(&mut *connection).await?;
    loop {
        match stage_next(&mut connection).await {
            Ok(Some(staged)) => {
                let (_, sample) = publish_observed(pool, staged).await?;
                let _ = timings.send(sample);
            }
            Ok(None) => tokio::time::sleep(Duration::from_millis(25)).await,
            Err(error) => {
                let Some(staged) = error.staged else {
                    return Err(error.source);
                };
                warn!(library_id=%staged.library_id, work_token=staged.work_token, storage_generation=staged.storage_generation, error=%error.source,
                    "catalog library extraction failed; deferring this generation for 30 seconds");
                defer_failed(&mut connection, staged).await?;
            }
        }
        // One persisted dirty row per library coalesces bursts. Yield between
        // libraries so cancellation and foreground tasks remain responsive.
        tokio::task::yield_now().await;
    }
}
