//! Display metadata never decides player availability. Prove name writes under concurrency.
use anyhow::Result;
use ferrex_core::domain::users::auth::{
    AuthCrypto,
    domain::{
        aggregates::DeviceSession, repositories::DeviceSessionRepository,
        value_objects::DeviceFingerprint,
    },
    infrastructure::repositories::{
        PostgresDeviceSessionRepository,
        device_session_repository::rename_device,
    },
};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn defaults_and_renames_are_unique_and_stale_login_cannot_undo_rename(
    pool: PgPool,
) -> Result<()> {
    let user = Uuid::new_v4();
    let other = Uuid::new_v4();
    for id in [user, other] {
        sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Name fixture')").bind(id).bind(id.to_string()).execute(&pool).await?;
    }
    let repo = PostgresDeviceSessionRepository::new(
        pool.clone(),
        Arc::new(AuthCrypto::new("fixture-pepper", "fixture-token")?),
    );
    let fingerprint = |name: &str| {
        DeviceFingerprint::new(name.to_owned(), None, None, None, None).unwrap()
    };
    let first =
        DeviceSession::new(user, fingerprint("first"), "Living room".into());
    let second =
        DeviceSession::new(user, fingerprint("second"), "Living room".into());
    tokio::try_join!(repo.insert(&first), repo.insert(&second))?;
    let mut names: Vec<String> = sqlx::query_scalar(
        "SELECT device_name FROM auth_device_sessions WHERE user_id=$1",
    )
    .bind(user)
    .fetch_all(&pool)
    .await?;
    names.sort();
    assert_eq!(names, vec!["Living room", "Living room (2)"]);
    let (a, b) = tokio::try_join!(
        rename_device(&pool, user, first.id(), "Bedroom"),
        rename_device(&pool, user, second.id(), "Bedroom")
    )?;
    let a = a.unwrap().1;
    let b = b.unwrap().1;
    assert_ne!(a, b);
    repo.save(&first).await?;
    let stored: String = sqlx::query_scalar(
        "SELECT device_name FROM auth_device_sessions WHERE id=$1",
    )
    .bind(first.id())
    .fetch_one(&pool)
    .await?;
    assert_eq!(stored, a);
    assert!(
        rename_device(&pool, other, first.id(), "Another account")
            .await?
            .is_none()
    );
    Ok(())
}
