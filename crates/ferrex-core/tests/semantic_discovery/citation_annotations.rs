use super::*;

async fn setup(pool: &PgPool) -> Fixture {
    let mut f = fixture(pool, 12).await;
    sqlx::query("UPDATE movie_metadata SET runtime=0,overview=repeat('Catalog drama. ',64) WHERE library_id=$1")
        .bind(f.request.library_ids[0].0)
        .execute(pool)
        .await
        .unwrap();
    f.request.target_count = 8;
    f.request.pinned_media_ids.clear();
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn all_eight_citation_failures_are_retained_without_correction_in_discovery_and_comparison(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::BadCitations]);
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
    assert_eq!(proposal.selection_contract_version, Some(3));
    assert!(proposal.choices.iter().all(|choice| {
        choice
            .selection_rationale
            .as_ref()
            .is_none_or(|reason| reason.text != "MODEL INVENTION")
    }));
    assert!(!proposal.notices.iter().any(|n| n.contains("omitted")));
    assert!(proposal.choices[0].interpretation.starts_with("Catalog"));
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    let events:Vec<Value>=sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 ORDER BY sequence").bind(proposal.run_id).fetch_all(&pool).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.get("validation").is_some())
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.get("endpoint_model_snapshot").is_some())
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
    assert_eq!(
        compared
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect::<Vec<_>>(),
        proposal
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect::<Vec<_>>()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn citation_failures_remain_nonfatal_after_the_shared_correction_is_spent(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider = ScriptedProvider::new(vec![
        Step::BadPlan,
        Step::Plan,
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
    let mut f = setup(&pool).await;
    let pin=MediaID::Movie(MovieID(sqlx::query_scalar::<_,Uuid>("SELECT id FROM movie_references WHERE library_id=$1 AND title<>'Known Reference' ORDER BY title LIMIT 1").bind(f.request.library_ids[0].0).fetch_one(&pool).await.unwrap()));
    f.request.pinned_media_ids = vec![pin];
    let provider = ScriptedProvider::new(vec![
        Step::Plan,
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
    assert_eq!(proposal.choices.len(), 1);
    assert!(proposal.choices.iter().any(|c| c.media_id == pin));
    assert!(
        proposal
            .evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("Final selection stopped")
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    let audit: Value = sqlx::query_scalar("SELECT payload FROM intelligence_run_events WHERE run_id=$1 AND payload ? 'validation' ORDER BY sequence LIMIT 1")
        .bind(proposal.run_id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        audit["validation"]["rejection_counts"]["identity_mismatch"],
        1
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn advisory_annotations_cannot_publish_after_access_changes(
    pool: PgPool,
) {
    let f = setup(&pool).await;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::BadCitations]);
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
    assert!(saved.is_none_or(|proposal| {
        proposal["choices"].as_array().unwrap().is_empty()
    }));
}
