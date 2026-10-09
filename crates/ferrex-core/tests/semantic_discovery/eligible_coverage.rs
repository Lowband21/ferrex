use super::*;
use ferrex_core::{
    api::types::live_collections::{
        CreateLiveCollectionFromProposalRequest, RefreshLiveCollectionRequest,
    },
    application::{
        discovery_refinement::prepare_refinement,
        intelligence_runtime::semantic_discovery::matches_hard_filters,
    },
    database::repositories::live_collections::LiveCollectionRepository,
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn explicit_eligibility_is_applied_before_ranking_and_survives_reviewed_operations(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 245).await;
    let library = f.request.library_ids[0];
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE library_id=$1 ORDER BY id",
    )
    .bind(library.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    // 120 qualifying films; high-keyword modern distractors and boundary/missing metadata.
    sqlx::query("UPDATE movie_metadata SET release_date=CASE WHEN movie_id=ANY($1) THEN '2009-01-01'::date ELSE '2010-01-01'::date END,overview=CASE WHEN movie_id=ANY($1) THEN repeat('A catalog adventure. ',30) ELSE repeat('animated comedy date night ',30) END WHERE library_id=$2").bind(&ids[..120]).bind(library.0).execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM movie_genres WHERE library_id=$1")
        .bind(library.0)
        .execute(&pool)
        .await
        .unwrap();
    for (id, name) in [(16, "Animation"), (35, "Comedy")] {
        sqlx::query("INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name) SELECT id,library_id,1,$2,$3 FROM movie_references WHERE library_id=$1").bind(library.0).bind(id).bind(name).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE movie_metadata SET release_date='2009-01-01' WHERE movie_id=ANY($1)").bind(&ids[240..]).execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM movie_genres WHERE (movie_id=$1 AND name='Animation') OR (movie_id=$2 AND name='Comedy')").bind(ids[240]).bind(ids[241]).execute(&pool).await.unwrap();
    sqlx::query(
        "UPDATE movie_metadata SET release_date=NULL WHERE movie_id=$1",
    )
    .bind(ids[242])
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(ids[244])
        .execute(&pool)
        .await
        .unwrap();
    let _other_account = fixture(&pool, 2).await;
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f.request.prompt =
        "older animated comedies prior to 2010 for date night".into();
    f.request.filters = HardFilters {
        // Explicit typed requirements replace the removed lexical intent pass.
        max_year: Some(2009),
        genres_all: vec!["Animation".into(), "Comedy".into()],
        genres_any: vec!["Drama".into(), "Comedy".into()],
        exclude_media_ids: vec![MediaID::Movie(MovieID(ids[243]))],
        ..Default::default()
    };
    f.request.reference_media_ids.clear();
    f.request.pinned_media_ids = vec![MediaID::Movie(MovieID(ids[119]))];
    f.request.target_count = 8;
    let original = serde_json::to_value(&f.request).unwrap();
    let provider =
        ScriptedProvider::new(vec![Step::AnimationPlan, Step::PickAll]);
    provider.candidate_window.store(120, Ordering::Relaxed);
    // This single-selection-batch control retains a qualified Keep below the
    // first selectable seed, rather than depending on randomly assigned UUIDs.
    provider.classification_overrides.lock().unwrap().insert(
        f.request.pinned_media_ids[0],
        typed_scripted_provider::ScriptedJudgment {
            aggregate_match: 0.7,
            aggregate_sufficient: true,
            criterion_match: 0.7,
            criterion_sufficiency: 0.9,
        },
    );
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let prepared = runtime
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
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(serde_json::to_value(&proposal.request).unwrap(), original);
    let eligibility = proposal.eligibility.as_ref().unwrap();
    assert_eq!(eligibility.filters.max_year, Some(2009));
    assert_eq!(eligibility.filters.genres_all, ["Animation", "Comedy"]);
    assert_eq!(eligibility.filters.genres_any, ["Drama", "Comedy"]);
    assert_eq!(proposal.coverage.scanned_works, 244);
    assert_eq!(proposal.coverage.eligible_works, 120);
    assert!(proposal.coverage.complete);
    assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 120);
    assert_eq!(proposal.coverage.candidate_works, 120);
    assert_eq!(proposal.choices.len(), 8);
    assert!(
        proposal
            .choices
            .iter()
            .any(|c| c.media_id == f.request.pinned_media_ids[0])
    );
    assert!(
        proposal
            .candidates
            .iter()
            .all(|e| matches_hard_filters(&eligibility.filters, &e.metadata))
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&operation.rule.filters).unwrap(),
        serde_json::to_value(&eligibility.filters).unwrap()
    );
    let (refined, _context) = prepare_refinement(
        &proposal,
        &operation.rule,
        DiscoveryRefinementRequest {
            continue_evaluation: false,
            reviewed_media_ids: None,
            request_id: Uuid::new_v4(),
            base_proposal_id: proposal.id,
            base_revision: operation.proposal_revision.clone().unwrap(),
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: DiscoveryRefinementTarget::Results,
                instruction: "gentler date-night mood".into(),
            },
            keep_media_ids: vec![proposal.choices[0].media_id],
            exclude_media_ids: vec![],
        },
    )
    .unwrap();
    // Refine reuses the original explicit controls; execution still enforces
    // the server's available-only bound in the accepted hard filters.
    let accepted_filters = eligibility.filters.clone();
    assert!(
        proposal
            .query_plan
            .as_ref()
            .unwrap()
            .hard_filters
            .available_only
    );
    assert_eq!(
        serde_json::to_value(&refined.filters).unwrap(),
        serde_json::to_value(
            &proposal.query_plan.as_ref().unwrap().explicit_filters
        )
        .unwrap()
    );
    let local_provider = ScriptedProvider::with_profile(
        vec![Step::PickAll],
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
                base_revision: operation.proposal_revision.clone().unwrap(),
                profile: DiscoveryComparisonProfile::Local,
            },
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let comparison = local.execute_discovery(run).await.unwrap();
    assert_eq!(
        serde_json::to_value(&comparison.eligibility).unwrap(),
        serde_json::to_value(&proposal.eligibility).unwrap()
    );
    let packet: Value = serde_json::from_str(
        &local_provider.calls.lock().unwrap()[0].messages[1].content,
    )
    .unwrap();
    assert_eq!(
        packet["hard_filters"],
        serde_json::to_value(&accepted_filters).unwrap()
    );
    assert_eq!(
        packet["candidates"].as_array().unwrap().len(),
        proposal.candidates.len()
    );
    let live = LiveCollectionRepository::new(pool.clone());
    let saved = live
        .create_from_proposal(
            &f.corpus,
            CreateLiveCollectionFromProposalRequest {
                evidence_revision: Some(
                    proposal.evaluation.as_ref().unwrap().revision.clone(),
                ),
                request_id: Uuid::new_v4(),
                authority: operation.authority,
                proposal_id: proposal.id,
                proposal_revision: operation.proposal_revision.unwrap(),
                rule: operation.rule,
                reviewed_media_ids: proposal
                    .choices
                    .iter()
                    .map(|c| c.media_id)
                    .collect(),
                title: "Eligible fixture".into(),
                automatic: false,
                refresh_interval_minutes: 60,
                pinned_media_ids: vec![],
                excluded_media_ids: vec![],
            },
        )
        .await
        .unwrap();
    let refresh_error = live
        .refresh_request(
            &f.corpus,
            saved.collection_id,
            RefreshLiveCollectionRequest {
                request_id: Uuid::new_v4(),
                expected: saved.version,
            },
        )
        .await
        .unwrap_err();
    assert!(
        refresh_error
            .to_string()
            .contains("separate enabled budget policy")
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 2);
    assert_eq!(local_provider.calls.lock().unwrap().len(), 1);
    let state = live.state(f.owner, saved.collection_id).await.unwrap();
    let ferrex_core::api::types::live_collections::LiveCollectionPolicyState::Configured { policy } = state.policy
    else { panic!("The accepted concrete policy must remain readable"); };
    assert_eq!(
        serde_json::to_value(&policy.discovery.filters).unwrap(),
        serde_json::to_value(&eligibility.filters).unwrap()
    );
    assert_eq!(state.version, saved.version);
    assert_eq!(state.pinned, saved.pinned);
    // A conflicting pin cannot be relaxed into the otherwise eligible subset.
    f.request.request_id = Uuid::new_v4();
    f.request.pinned_media_ids = vec![MediaID::Movie(MovieID(ids[120]))];
    let blocked = ScriptedProvider::new(vec![Step::AnimationPlan]);
    let runtime = manager(&pool, blocked.clone(), Duration::from_secs(120));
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
    assert!(
        runtime
            .execute_discovery(run)
            .await
            .unwrap_err()
            .to_string()
            .contains("Keep")
    );
    assert_eq!(blocked.calls.lock().unwrap().len(), 1);
    assert_eq!(
        live.state(f.owner, saved.collection_id)
            .await
            .unwrap()
            .members,
        proposal
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>()
    );
    // Contradictory explicit limits are rejected before reservation or inference.
    f.request.request_id = Uuid::new_v4();
    f.request.filters.min_year = Some(2010);
    let counts_before: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM intelligence_runs WHERE user_id=$1), (SELECT count(*) FROM semantic_discovery_runs WHERE owner_id=$1)",
    ).bind(f.owner).fetch_one(&pool).await.unwrap();
    let error = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request,
            f.repository,
            f.access,
            None,
            false,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, ferrex_core::error::MediaError::InvalidMedia(ref message)
        if message == "Discovery request exceeds its bounds")
    );
    let counts_after: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM intelligence_runs WHERE user_id=$1), (SELECT count(*) FROM semantic_discovery_runs WHERE owner_id=$1)",
    ).bind(f.owner).fetch_one(&pool).await.unwrap();
    assert_eq!(
        counts_after, counts_before,
        "Contradictory typed bounds reserve no proposal or audit run"
    );
    assert_eq!(blocked.calls.lock().unwrap().len(), 1);
}
