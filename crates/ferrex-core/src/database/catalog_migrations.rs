//! Hold legacy worker exclusion across every pending migration, including 047.
use sqlx::{
    PgConnection, Postgres,
    migrate::{MigrateError, Migrator},
    pool::PoolConnection,
};
use std::time::Duration;
use tokio::time::Instant;

/// Consumes a dedicated connection. Its detached socket is disposed on every
/// return/cancellation, so an uncertain lock query is never unlocked or reused.
/// Current-schema starts do not exclude already-running current workers.
pub async fn run_guarded(
    connection: PoolConnection<Postgres>,
    migrator: &Migrator,
) -> Result<(), MigrateError> {
    let mut connection = connection.detach();
    let ledger: bool = sqlx::query_scalar!(
        r#"SELECT to_regclass('_sqlx_migrations') IS NOT NULL AS "exists!""#,
    )
    .fetch_one(&mut connection)
    .await?;
    let applied: i64 = if ledger {
        sqlx::query_scalar!(
            r#"SELECT coalesce(max(version),0)::bigint AS "version!" FROM _sqlx_migrations"#,
        )
        .fetch_one(&mut connection)
        .await?
    } else {
        0
    };
    let latest = migrator.iter().map(|m| m.version).max().unwrap_or(0);
    if applied >= latest {
        // Establish stable, validated ledger authority before SQLx creates
        // or resolves its history. Its normal checksum validation still runs.
        super::migration_bootstrap::prepare(&mut connection, migrator).await?;
        return migrator.run(&mut connection).await;
    }
    // A stopped worker's publication socket may still be draining. Retry both
    // gates within one bounded window before acquiring migration/table locks.
    let deadline = Instant::now() + Duration::from_secs(3);
    if !acquire_until(&mut connection, 764835091234, deadline).await? {
        return Err(MigrateError::Execute(sqlx::Error::Protocol(
            "catalog_schema_worker_active".into(),
        )));
    }
    if !acquire_until(&mut connection, 764835091235, deadline).await? {
        return Err(MigrateError::Execute(sqlx::Error::Protocol(
            "catalog_schema_publication_active".into(),
        )));
    }
    // Keep both session locks through migration commit. Disposing the owned
    // raw socket releases them without issuing SQL on a canceled query stream.
    super::migration_bootstrap::prepare(&mut connection, migrator).await?;
    migrator.run(&mut connection).await
}

async fn acquire_until(
    connection: &mut PgConnection,
    key: i64,
    deadline: Instant,
) -> Result<bool, sqlx::Error> {
    loop {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let acquired = tokio::time::timeout_at(
            deadline,
            sqlx::query_scalar!(
                r#"SELECT pg_try_advisory_lock($1) AS "acquired!""#,
                key
            )
            .fetch_one(&mut *connection),
        )
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)??;
        // timeout_at may poll an already-ready query first after a delayed wake.
        // Even a successful response cannot admit migration after expiry.
        if Instant::now() >= deadline {
            return Err(sqlx::Error::PoolTimedOut);
        }
        if acquired {
            return Ok(true);
        }
        tokio::time::sleep_until(
            (Instant::now() + Duration::from_millis(25)).min(deadline),
        )
        .await;
    }
}
