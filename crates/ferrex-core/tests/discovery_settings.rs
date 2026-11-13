//! Durable restart/readback and concurrent-administrator compare-and-set behavior.
#![cfg(feature = "database")]
use ferrex_core::{
    api::types::discovery_settings::DiscoveryModelOverride,
    database::repositories::discovery_settings::DiscoveryModelSettingsRepository,
    error::MediaError,
};
use sqlx::PgPool;
use uuid::Uuid;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn model_override_survives_reopen_rejects_stale_writer_and_resets_to_environment(
    pool: PgPool,
) {
    let first = DiscoveryModelSettingsRepository::new(pool.clone());
    assert_eq!(first.get().await.unwrap().revision, 0);
    let value = DiscoveryModelOverride {
        model: "vendor/model".into(),
        provider: "pinned-provider".into(),
    };
    let saved = first
        .compare_and_set(0, Some(&value), Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert!(saved.updated_at.is_some());
    let reopened = DiscoveryModelSettingsRepository::new(pool.clone());
    assert_eq!(reopened.get().await.unwrap(), saved);
    assert!(matches!(
        first.compare_and_set(0, None, Uuid::new_v4()).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(reopened.get().await.unwrap(), saved);
    let other = DiscoveryModelOverride {
        model: "vendor/other".into(),
        provider: "pinned-provider".into(),
    };
    let (a, b) = tokio::join!(
        first.compare_and_set(1, None, Uuid::new_v4()),
        reopened.compare_and_set(1, Some(&other), Uuid::new_v4())
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let current = reopened.get().await.unwrap();
    assert_eq!(current.revision, 2);
    let reset = first
        .compare_and_set(2, None, Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(reset.revision, 3);
    assert_eq!(reset.model_override, None);
}
