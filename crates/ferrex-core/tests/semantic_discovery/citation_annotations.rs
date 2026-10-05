use super::*;

async fn setup(pool: &PgPool) -> Fixture {
    let mut f = fixture(pool, 12).await;
    sqlx::query("UPDATE movie_metadata SET runtime=0 WHERE library_id=$1")
        .bind(f.request.library_ids[0].0)
        .execute(pool)
        .await
        .unwrap();
    f.request.target_count = 8;
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn all_eight_citation_failures_are_retained_without_correction_in_discovery_and_comparison(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider =
        ScriptedProvider::new(vec![Step::Intent, Step::BadCitations]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(proposal.choices.len(), 8);
    assert_eq!(proposal.selection_contract_version, Some(2));
    assert!(
        proposal
            .choices
            .iter()
            .any(|c| c.media_id == f.request.pinned_media_ids[0])
    );
    assert!(!proposal.notices.iter().any(|n| n.contains("omitted")));
    assert!(
        proposal.choices[0]
            .interpretation
            .starts_with("Catalog details")
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    let events:Vec<Value>=sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 ORDER BY sequence").bind(proposal.run_id).fetch_all(&pool).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.get("citation_adjustment").is_some())
            .count(),
        8
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.get("model_dispatch_reservation").is_some())
            .count(),
        2
    );
    assert!(!events.iter().any(|e| e.get("rejection").is_some()));
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("MODEL INVENTION")
    );
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let local_provider = ScriptedProvider::with_profile(
        vec![Step::BadCitations],
        "fixture-local",
        "local",
    );
    let local = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "local-discovery-comparison".into(),
            default_model: Some("fixture-local".into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(120),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        local_provider.clone(),
    );
    let run = local
        .prepare_discovery_comparison(
            f.corpus.clone(),
            DiscoveryComparisonRequest {
                request_id: Uuid::new_v4(),
                base_proposal_id: proposal.id,
                base_revision: operation.proposal_revision.unwrap(),
                profile: DiscoveryComparisonProfile::Local,
            },
            f.repository,
            f.access,
        )
        .await
        .unwrap();
    let compared = local.execute_discovery(run).await.unwrap();
    assert_eq!(compared.choices.len(), 8);
    assert_eq!(local_provider.calls.lock().unwrap().len(), 1);
    assert!(
        compared
            .choices
            .iter()
            .any(|c| c.media_id == f.request.pinned_media_ids[0])
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn citation_failures_remain_nonfatal_after_the_shared_correction_is_spent(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider = ScriptedProvider::new(vec![
        Step::BadIntent,
        Step::Intent,
        Step::BadCitations,
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus,
            f.request,
            f.repository,
            f.access,
            None,
            false,
        )
        .await
        .unwrap();
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(proposal.choices.len(), 8);
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn genuine_identity_failure_still_returns_only_valid_subset_and_preserves_keep(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let pin = f.request.pinned_media_ids[0];
    let provider = ScriptedProvider::new(vec![
        Step::Intent,
        Step::BadCitationsWrongIdentity,
        Step::BadPick,
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus,
            f.request,
            f.repository,
            f.access,
            None,
            false,
        )
        .await
        .unwrap();
    let proposal = runtime.execute_discovery(run).await.unwrap();
    assert_eq!(proposal.choices.len(), 7);
    assert!(proposal.choices.iter().any(|c| c.media_id == pin));
    assert!(proposal.notices.iter().any(|n|n.contains("1 suggestions omitted: 1 identity mismatches")));
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn advisory_annotations_cannot_publish_after_access_changes(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider =
        ScriptedProvider::new(vec![Step::Intent, Step::BadCitations]);
    *provider.revoke_on_bad_pick.lock().unwrap() =
        Some((pool.clone(), f.owner));
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let run = runtime
        .prepare_discovery(
            f.corpus,
            f.request,
            f.repository,
            f.access,
            None,
            false,
        )
        .await
        .unwrap();
    let proposal_id = run.proposal_id;
    assert!(runtime.execute_discovery(run).await.is_err());
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    let saved: Option<Value> = sqlx::query_scalar(
        "SELECT proposal FROM semantic_discovery_runs WHERE id=$1",
    )
    .bind(proposal_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(saved.is_none());
}
