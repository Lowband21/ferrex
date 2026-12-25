//! Required wire decoding and preparation fences precede all dispatch/reservation.
use super::*;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn missing_reviewed_provider_fails_before_any_audit_or_proposal_reservation(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(NEMOTRON_MODEL.into()),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        provider.clone(),
    );
    let before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM intelligence_runs WHERE user_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let error = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("disabled")
            || error.to_string().contains("budget")
    );
    assert!(
        f.repository
            .lookup_request(&f.corpus, &f.request, false)
            .await
            .unwrap()
            .is_none()
    );
    let after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM intelligence_runs WHERE user_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    assert!(provider.calls.lock().unwrap().is_empty());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn old_background_token_policy_cannot_authorize_reviewed_pipeline_refresh(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    f.repository
        .update_budget(
            DiscoveryBudgetPolicy {
                background_enabled: true,
                monthly_token_budget: DISCOVERY_RESERVED_TOKENS,
                monthly_request_budget: 99,
            },
            &Default::default(),
        )
        .await
        .unwrap();
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM intelligence_runs WHERE user_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let error = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            true,
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("budget policy"));
    assert!(
        f.repository
            .lookup_request(&f.corpus, &f.request, true)
            .await
            .unwrap()
            .is_none()
    );
    let after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM intelligence_runs WHERE user_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    assert!(provider.calls.lock().unwrap().is_empty());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
}
