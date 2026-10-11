//! Durable typed catch-up over retained scalar staging generations.
use sqlx::{Connection, PgConnection, PgPool};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// Publication owns its detached socket. Cancellation never returns an
/// unfinished transaction to the pool; hard shutdown is explicitly scheduled.
struct PublicationConnection(Option<PgConnection>);
impl std::ops::Deref for PublicationConnection {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        self.0.as_ref().expect("publication socket is open")
    }
}
impl std::ops::DerefMut for PublicationConnection {
    fn deref_mut(&mut self) -> &mut PgConnection {
        self.0.as_mut().expect("publication socket is open")
    }
}
impl PublicationConnection {
    async fn close_before(&mut self, deadline: Instant) {
        if let Some(raw) = self.0.take() {
            let _ = tokio::time::timeout_at(deadline, raw.close_hard()).await;
        }
    }
}
impl Drop for PublicationConnection {
    fn drop(&mut self) {
        if let Some(raw) = self.0.take() {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(20),
                    raw.close_hard(),
                )
                .await;
            });
        }
    }
}

pub const BACKGROUND_PATCH_LIMIT: i64 = 128;
pub const PUBLICATION_PATCH_LIMIT: i64 = 32;
pub const PUBLICATION_DEADLINE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogProjectionGeneration {
    pub library_id: Uuid,
    pub generation: i64,
    pub observed_revision: i64,
}

#[derive(Debug, thiserror::Error)]
#[error("catalog extraction failed: {source}")]
pub struct CatalogProjectionStageError {
    pub staged: Option<CatalogProjectionGeneration>,
    #[source]
    pub source: sqlx::Error,
}
impl From<sqlx::Error> for CatalogProjectionStageError {
    fn from(source: sqlx::Error) -> Self {
        Self {
            staged: None,
            source,
        }
    }
}
struct JournalEntry {
    kind: String,
    media_id: Uuid,
    revision: i64,
}

/// Persist fair attempt order. Full extraction happens only once; later source
/// revisions resume the same staging rows after cancellation or worker restart.
pub async fn stage_next(
    connection: &mut PgConnection,
) -> Result<Option<CatalogProjectionGeneration>, CatalogProjectionStageError> {
    let next=sqlx::query!("UPDATE catalog_index_dirty SET last_attempted_at=clock_timestamp() WHERE library_id=(SELECT library_id FROM catalog_index_dirty WHERE retry_after<=clock_timestamp() ORDER BY last_attempted_at,generation,library_id LIMIT 1) RETURNING library_id,generation")
        .fetch_optional(&mut *connection).await?;
    let Some(next) = next else { return Ok(None) };
    let mut staged = CatalogProjectionGeneration {
        library_id: next.library_id,
        generation: next.generation,
        observed_revision: next.generation,
    };
    let result=async {
        if let Some(generation)=sqlx::query_scalar!("SELECT generation FROM catalog_index_staging WHERE library_id=$1",staged.library_id).fetch_optional(&mut *connection).await? {
            staged.generation=generation;
        } else {
            let mut tx=connection.begin().await?;
            sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ").execute(&mut *tx).await?;
            sqlx::query!("SET LOCAL statement_timeout='60s'").execute(&mut *tx).await?;
            let Some(revision)=sqlx::query_scalar!("SELECT generation FROM catalog_index_dirty WHERE library_id=$1",staged.library_id).fetch_optional(&mut *tx).await? else {tx.commit().await?;return Ok(None)};
            staged.generation=revision;
            staged.observed_revision=revision;
            sqlx::query!("DELETE FROM catalog_index_entries e WHERE e.library_id=$1 AND NOT EXISTS(SELECT 1 FROM catalog_index_ready r WHERE r.library_id=e.library_id AND r.generation=e.generation)",staged.library_id).execute(&mut *tx).await?;
            let ready=sqlx::query_scalar!("SELECT generation FROM catalog_index_ready WHERE library_id=$1",staged.library_id).fetch_optional(&mut *tx).await?;
            let snapshot_sequence=if let Some(ready)=ready {
                sqlx::query_file!("src/database/catalog_projection_copy.sql",staged.library_id,staged.generation,ready).execute(&mut *tx).await?;
                -1
            } else {
                let sequence=sqlx::query_scalar!("SELECT sequence FROM catalog_index_state").fetch_one(&mut *tx).await?;
                sqlx::query!("INSERT INTO catalog_index_entries SELECT s.*,$2::bigint FROM catalog_index_source s WHERE s.library_id=$1",staged.library_id,staged.generation).execute(&mut *tx).await?;
                sequence
            };
            sqlx::query!("INSERT INTO catalog_index_staging(library_id,generation,snapshot_sequence) VALUES($1,$2,$3)",staged.library_id,staged.generation,snapshot_sequence).execute(&mut *tx).await?;
            tx.commit().await?;
        }
        let mut tx=connection.begin().await?;
        sqlx::query!("SET LOCAL statement_timeout='60s'").execute(&mut *tx).await?;
        patch_on(&mut tx,staged,BACKGROUND_PATCH_LIMIT,None).await?;
        tx.commit().await?;
        Ok::<_,sqlx::Error>(Some(staged))
    }.await;
    result.map_err(|source| CatalogProjectionStageError {
        staged: Some(staged),
        source,
    })
}

/// Acknowledge exactly the captured owner + kind + identity + revision, in the
/// same transaction as its scalar update. A later same-key write stays queued.
async fn patch_on(
    connection: &mut PgConnection,
    staged: CatalogProjectionGeneration,
    limit: i64,
    deadline: Option<Instant>,
) -> Result<usize, sqlx::Error> {
    budget(connection, deadline).await?;
    let rows=sqlx::query_as!(JournalEntry,"SELECT kind,media_id,revision FROM catalog_index_journal WHERE library_id=$1 ORDER BY revision,kind,media_id LIMIT $2",staged.library_id,limit).fetch_all(&mut *connection).await?;
    budget(connection, deadline).await?;
    let snapshot_sequence=sqlx::query_scalar!("SELECT snapshot_sequence FROM catalog_index_staging WHERE library_id=$1 AND generation=$2",staged.library_id,staged.generation).fetch_one(&mut *connection).await?;
    let refresh = rows
        .iter()
        .filter(|r| r.revision > snapshot_sequence)
        .collect::<Vec<_>>();
    let kinds = refresh.iter().map(|r| r.kind.clone()).collect::<Vec<_>>();
    let ids = refresh.iter().map(|r| r.media_id).collect::<Vec<_>>();
    if !ids.is_empty() {
        budget(connection, deadline).await?;
        sqlx::query!("DELETE FROM catalog_index_entries e USING unnest($3::text[],$4::uuid[]) q(kind,media_id) WHERE e.library_id=$1 AND e.generation=$2 AND e.kind=q.kind AND e.media_id=q.media_id",staged.library_id,staged.generation,&kinds,&ids).execute(&mut *connection).await?;
        budget(connection, deadline).await?;
        sqlx::query_file!(
            "src/database/catalog_projection_patch.sql",
            staged.library_id,
            staged.generation,
            &kinds,
            &ids
        )
        .execute(&mut *connection)
        .await?;
    }
    if !rows.is_empty() {
        let kinds = rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>();
        let ids = rows.iter().map(|r| r.media_id).collect::<Vec<_>>();
        let revisions = rows.iter().map(|r| r.revision).collect::<Vec<_>>();
        budget(connection, deadline).await?;
        sqlx::query!("DELETE FROM catalog_index_journal j USING unnest($2::text[],$3::uuid[],$4::bigint[]) q(kind,media_id,revision) WHERE j.library_id=$1 AND j.kind=q.kind AND j.media_id=q.media_id AND j.revision=q.revision",staged.library_id,&kinds,&ids,&revisions).execute(&mut *connection).await?;
    }
    Ok(rows.len())
}

/// Every statement receives the remaining absolute budget, including lock wait.
/// The enclosing timeout also covers Rust work and commit acknowledgement.
async fn budget(
    connection: &mut PgConnection,
    deadline: Option<Instant>,
) -> Result<(), sqlx::Error> {
    if let Some(deadline) = deadline {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(sqlx::Error::PoolTimedOut)?;
        // Reserve a little time for protocol/rollback/commit work. This is a
        // ceiling, never a desired duration for identity refreshes.
        let millis = remaining.as_millis().saturating_sub(10);
        if millis == 0 {
            return Err(sqlx::Error::PoolTimedOut);
        }
        let value = format!("{millis}ms");
        sqlx::query!("SELECT set_config('statement_timeout',$1,true)", value)
            .fetch_one(connection)
            .await?;
    }
    Ok(())
}

pub async fn defer_failed(
    connection: &mut PgConnection,
    staged: CatalogProjectionGeneration,
) -> Result<(), sqlx::Error> {
    let mut tx = connection.begin().await?;
    sqlx::query!("SET LOCAL statement_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query!("UPDATE catalog_index_dirty SET retry_after=clock_timestamp()+interval '30 seconds' WHERE library_id=$1 AND generation=$2",staged.library_id,staged.observed_revision).execute(&mut *tx).await?;
    tx.commit().await
}

/// Fresh READ COMMITTED catch-up, catalog before journal. Source reads use MVCC
/// without row locks: source writers can be waiting in the invalidation trigger.
/// More than 32 identities returns to resumable background work immediately.
pub async fn publish(
    pool: &PgPool,
    staged: CatalogProjectionGeneration,
) -> Result<bool, sqlx::Error> {
    let deadline = Instant::now() + PUBLICATION_DEADLINE;
    // Leave transport shutdown time inside the 500ms fence ceiling. This
    // connection owns only publication; the worker's advisory lease is separate.
    let work_deadline = deadline - Duration::from_millis(20);
    let mut connection =
        match tokio::time::timeout_at(work_deadline, pool.acquire()).await {
            Ok(Ok(connection)) => {
                PublicationConnection(Some(connection.detach()))
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Ok(false),
        };
    let mut backend = None;
    let result=tokio::time::timeout_at(work_deadline,async {
        backend=Some(sqlx::query_scalar!(r#"SELECT pg_backend_pid() AS "pid!""#).fetch_one(&mut *connection).await?);
        let mut tx=connection.begin().await?;
        budget(&mut tx,Some(work_deadline)).await?;
        // A replacement lease owner gates startup on this transaction lock.
        // It cannot overlap a canceled publication whose backend still exists.
        sqlx::query!("DO $$BEGIN PERFORM pg_advisory_xact_lock(764835091235::bigint); END$$").execute(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        sqlx::query!("SELECT sequence FROM catalog_index_state FOR UPDATE").fetch_one(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        let current=sqlx::query_scalar!("SELECT generation FROM catalog_index_staging WHERE library_id=$1",staged.library_id).fetch_optional(&mut *tx).await?;
        if current!=Some(staged.generation) {tx.rollback().await?;return Ok(false)}
        budget(&mut tx,Some(work_deadline)).await?;
        let pending=sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM (SELECT 1 FROM catalog_index_journal WHERE library_id=$1 LIMIT 33) q"#,staged.library_id).fetch_one(&mut *tx).await?;
        if pending>PUBLICATION_PATCH_LIMIT {tx.rollback().await?;return Ok(false)}
        patch_on(&mut tx,staged,PUBLICATION_PATCH_LIMIT,Some(work_deadline)).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        sqlx::query!("INSERT INTO catalog_index_ready(library_id,generation) SELECT id,$2 FROM libraries WHERE id=$1 ON CONFLICT(library_id) DO UPDATE SET generation=EXCLUDED.generation",staged.library_id,staged.generation).execute(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        sqlx::query!("DELETE FROM catalog_index_ready r WHERE r.library_id=$1 AND NOT EXISTS(SELECT 1 FROM libraries l WHERE l.id=r.library_id)",staged.library_id).execute(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        sqlx::query!("DELETE FROM catalog_index_dirty WHERE library_id=$1",staged.library_id).execute(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        sqlx::query!("DELETE FROM catalog_index_staging WHERE library_id=$1 AND generation=$2",staged.library_id,staged.generation).execute(&mut *tx).await?;
        budget(&mut tx,Some(work_deadline)).await?;
        tx.commit().await?;
        Ok::<_,sqlx::Error>(true)
    }).await;
    let published = match result {
        Ok(Ok(published)) => {
            drop(connection);
            published
        }
        result => {
            // Dropping a SQLx transaction merely queues rollback. Dispose of
            // its socket explicitly, before independent bounded reconciliation;
            // never issue another query on the possibly active transaction.
            connection.close_before(deadline).await;
            if let Ok(Err(error)) = result {
                if !matches!(error, sqlx::Error::PoolTimedOut)
                    && !matches!(&error,sqlx::Error::Database(e) if e.code().as_deref()==Some("57014"))
                {
                    return Err(error);
                }
            }
            match backend {
                Some(backend) => reconcile(pool, staged, backend).await?,
                None => false,
            }
        }
    };
    if published {
        // Bulk retirement is outside the publication fence.
        sqlx::query!("DELETE FROM catalog_index_entries e WHERE e.library_id=$1 AND NOT EXISTS(SELECT 1 FROM catalog_index_ready r WHERE r.library_id=e.library_id AND r.generation=e.generation) AND NOT EXISTS(SELECT 1 FROM catalog_index_staging s WHERE s.library_id=e.library_id AND s.generation=e.generation)",staged.library_id).execute(pool).await?;
    }
    Ok(published)
}

async fn reconcile(
    pool: &PgPool,
    staged: CatalogProjectionGeneration,
    backend: i32,
) -> Result<bool, sqlx::Error> {
    tokio::time::timeout(Duration::from_millis(100),async {
        let mut connection=pool.acquire().await?;
        let mut tx=connection.begin().await?;
        sqlx::query!("SET LOCAL statement_timeout='90ms'").execute(&mut *tx).await?;
        loop {
            sqlx::query!("DO $$BEGIN PERFORM pg_stat_clear_snapshot(); END$$").execute(&mut *tx).await?;
            let gone=sqlx::query_scalar!(r#"SELECT NOT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1) AS "gone!""#,backend).fetch_one(&mut *tx).await?;
            if gone {break}
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // COMMIT acknowledgement can be lost. Read all durable obligations,
        // after the old backend has exited and released its fence.
        let state=sqlx::query!(r#"SELECT
            (EXISTS(SELECT 1 FROM catalog_index_ready WHERE library_id=$1 AND generation=$2)
                OR NOT EXISTS(SELECT 1 FROM libraries WHERE id=$1)) AS "ready!",
            (SELECT generation FROM catalog_index_staging WHERE library_id=$1) AS staging,
            (SELECT generation FROM catalog_index_dirty WHERE library_id=$1) AS dirty,
            (SELECT count(*) FROM catalog_index_journal WHERE library_id=$1) AS "pending!""#,staged.library_id,staged.generation).fetch_one(&mut *tx).await?;
        let published=state.ready && state.staging!=Some(staged.generation);
        // Readback never clears surviving work, including a new dirty revision
        // committed after an uncertain but successful publication.
        let _=(state.dirty,state.pending);
        tx.rollback().await?;
        Ok(published)
    }).await.map_err(|_|sqlx::Error::PoolTimedOut)?
}
