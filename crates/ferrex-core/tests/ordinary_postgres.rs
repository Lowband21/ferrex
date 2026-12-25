#![cfg(feature = "database")]
//! Ferrex asks for nothing that an ordinary PostgreSQL does not have.

use anyhow::{Context, Result};
use chrono::Utc;
use ferrex_core::{MIGRATOR, database::PostgresDatabase};
use sqlx::{PgPool, Row};
use std::collections::BTreeSet;
use uuid::{Uuid, Variant};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ids_from_the_database_carry_their_time(pool: PgPool) -> Result<()> {
    let extension: Option<String> = sqlx::query_scalar(
        "SELECT extname::text FROM pg_extension WHERE extname = 'pg_uuidv7'",
    )
    .fetch_optional(&pool)
    .await?;
    assert_eq!(extension, None, "nothing asked for it");

    let before = Utc::now().timestamp_millis();
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT uuidv7() FROM generate_series(1, 1000)")
            .fetch_all(&pool)
            .await?;
    let after = Utc::now().timestamp_millis();
    for id in &ids {
        assert_eq!(id.get_version_num(), 7, "{id}");
        assert_eq!(id.get_variant(), Variant::RFC4122, "{id}");
        let (seconds, nanos) = id.get_timestamp().context("no time")?.to_unix();
        let millis = seconds as i64 * 1_000 + i64::from(nanos / 1_000_000);
        assert!((before..=after).contains(&millis), "{id}");
    }
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_database_that_has_the_extension_keeps_it(
    pool: PgPool,
) -> Result<()> {
    let available: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_available_extensions \
                        WHERE name = 'pg_uuidv7')",
    )
    .fetch_one(&pool)
    .await?;
    if !available {
        return Ok(());
    }
    sqlx::query("CREATE EXTENSION pg_uuidv7 WITH SCHEMA public")
        .execute(&pool)
        .await?;
    MIGRATOR.run(&pool).await?;
    let owner: String = sqlx::query_scalar(
        "SELECT e.extname::text FROM pg_depend d \
         JOIN pg_extension e ON e.oid = d.refobjid \
         WHERE d.deptype = 'e' \
           AND d.objid = 'public.uuid_generate_v7()'::regprocedure",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(owner, "pg_uuidv7");
    Ok(())
}

/// Whoever follows the advice gets a server that starts.
#[sqlx::test(migrations = false)]
async fn a_role_that_owns_its_database_is_enough(admin: PgPool) -> Result<()> {
    let role = format!("home_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {role} LOGIN"))
        .execute(&admin)
        .await?;
    let options = admin.connect_options().as_ref().clone().username(&role);
    let pool = PgPool::connect_with(options).await?;
    let database = PostgresDatabase::from_pool(pool.clone());

    let refusal = database.initialize_schema().await.unwrap_err().to_string();
    let advice = refusal.split_once("PostgreSQL: ");
    let (_, advice) = advice.with_context(|| refusal.clone())?;
    sqlx::raw_sql(advice).execute(&admin).await?;
    database.initialize_schema().await?;

    let row = sqlx::query(
        "SELECT rolsuper, (SELECT count(*) FROM ferrex._sqlx_migrations) \
         FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&pool)
    .await?;
    assert!(!row.get::<bool, _>(0));
    assert_eq!(row.get::<i64, _>(1), MIGRATOR.iter().count() as i64);

    pool.close().await;
    sqlx::raw_sql(&format!(
        "REASSIGN OWNED BY {role} TO CURRENT_USER; DROP OWNED BY {role}; \
         DROP ROLE {role}"
    ))
    .execute(&admin)
    .await?;
    Ok(())
}
