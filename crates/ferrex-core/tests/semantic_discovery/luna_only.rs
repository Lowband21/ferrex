//! Configured policy crosses real preparation, durable storage and typed dispatch.
use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    database::repositories::live_collections::LiveCollectionRepository,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryModelProfile,
        DiscoveryResearchRequest, DiscoveryResearchResponse, LUNA_MODEL,
    },
};

// Deliberately distinguish the native receipt from the requested model alias.
const LUNA_RECEIPT_MODEL: &str = "openai/gpt-6-luna-scripted-20261007";
struct LunaOnlyProvider(Arc<ScriptedProvider>);
#[async_trait]
impl DiscoveryPipelineProvider for LunaOnlyProvider {
    fn hosted_only(&self) -> bool {
        true
    }
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        assert_eq!(request.profile, DiscoveryModelProfile::Hosted);
        let mut response = self.0.chat(request, options).await?;
        assert_eq!(response.response_model, LUNA_MODEL);
        assert_eq!(response.provider, "openai");
        response.model_snapshot = LUNA_RECEIPT_MODEL.into();
        Ok(response)
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.0.classify(request, options).await
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.0.research(request, options).await
    }
}
fn only_hosted_manager(
    pool: &PgPool,
    provider: Arc<ScriptedProvider>,
) -> IntelligenceRunManager {
    IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(LUNA_MODEL.into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(180),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        provider.clone(),
    )
    .with_discovery_pipeline_provider(Arc::new(LunaOnlyProvider(provider)))
}
fn qualified_keep(provider: &ScriptedProvider, f: &Fixture) {
    // The retained Keep must not consume a new evaluation or selection place,
    // regardless of the advice that would be returned if it were classified.
    provider.classification_overrides.lock().unwrap().insert(
        f.request.pinned_media_ids[0],
        typed_scripted_provider::ScriptedJudgment {
            aggregate_match: 0.7,
            aggregate_sufficient: true,
            criterion_match: 0.7,
            criterion_sufficiency: 0.9,
        },
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn hosted_only_advertises_actual_default_and_rejects_both_super_stages_before_reservation(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::with_profile(vec![], LUNA_MODEL, "openai");
    let runtime = only_hosted_manager(&pool, provider.clone());
    assert_eq!(
        runtime.discovery_pipeline_profiles(),
        vec![DiscoveryPipelineProfile::Hosted]
    );
    let profiles = runtime.discovery_provider_profiles();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, "luna");
    assert_eq!(profiles[0].model, LUNA_MODEL);
    assert!(profiles[0].is_default);
    assert!(runtime.local_discovery_profile().is_none());
    let generic = manager(
        &pool,
        ScriptedProvider::new(vec![]),
        Duration::from_secs(120),
    );
    assert_eq!(
        generic.discovery_pipeline_profiles(),
        vec![
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Hosted
        ]
    );
    assert!(generic.discovery_provider_profiles()[0].is_default);
    for (planner, selector) in [
        (
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Super,
        ),
        (
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Hosted,
        ),
        (
            DiscoveryPipelineProfile::Hosted,
            DiscoveryPipelineProfile::Super,
        ),
    ] {
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        request.pipeline.planner_profile = planner;
        request.pipeline.selector_profile = selector;
        let error = runtime
            .prepare_discovery(
                f.corpus.clone(),
                request.clone(),
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(error, ferrex_core::error::MediaError::InvalidMedia(ref text) if text.contains("Only the configured hosted"))
        );
        assert!(
            f.repository
                .lookup_request(&f.corpus, &request, false)
                .await
                .unwrap()
                .is_none()
        );
    }
    let counts: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM intelligence_runs WHERE user_id=$1), (SELECT count(*) FROM semantic_discovery_runs WHERE owner_id=$1)")
        .bind(f.owner).fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (0, 0));
    assert!(provider.calls.lock().unwrap().is_empty());
    assert!(provider.typed_calls.lock().unwrap().is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn hosted_only_executes_exact_luna_keeps_and_preserves_saved_super_history(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    f.request.target_count = 3;
    let super_provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    qualified_keep(&super_provider, &f);
    let old_runtime =
        manager(&pool, super_provider.clone(), Duration::from_secs(180));
    let prepared = old_runtime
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
    let old = old_runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(old.model, "scripted-reviewed-20261007");
    let old_audit: (String, Value) = sqlx::query_as(
        "SELECT model_name,metadata FROM intelligence_runs WHERE id=$1",
    )
    .bind(old.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old_audit.0, NEMOTRON_MODEL);
    assert_eq!(
        old_audit.1["request_metadata"]["semantic_discovery"]["profile"],
        "super"
    );
    let old_bytes = serde_json::to_vec(&old).unwrap();
    let old_operation = f
        .repository
        .operation_for_proposal(&f.corpus, old.id)
        .await
        .unwrap();
    let luna = ScriptedProvider::with_profile(
        vec![Step::Plan, Step::PickAll],
        LUNA_MODEL,
        "openai",
    );
    qualified_keep(&luna, &f);
    let runtime = only_hosted_manager(&pool, luna.clone());
    // A Continue inherits the historical profile. Policy does not rewrite that
    // stored plan/provenance or dispatch Super under a Luna display label.
    let instruction = DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        continue_evaluation: true,
        base_proposal_id: old.id,
        base_revision: old_operation.proposal_revision.clone().unwrap(),
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: String::new(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
        reviewed_media_ids: None,
    };
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, instruction)
        .await
        .unwrap();
    let error = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Only the configured hosted"));
    assert!(
        f.repository
            .operation(&f.corpus, effective.request_id)
            .await
            .is_err()
    );
    assert!(luna.typed_calls.lock().unwrap().is_empty());
    let reviewed: Vec<_> =
        old.choices.iter().map(|choice| choice.media_id).collect();
    let saved = LiveCollectionRepository::new(pool.clone()).create_from_proposal(&f.corpus,
        ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
            request_id: Uuid::new_v4(), authority: old_operation.authority,
            proposal_id: old.id, proposal_revision: old_operation.proposal_revision.unwrap(),
            evidence_revision: Some(old.evaluation.as_ref().unwrap().revision.clone()),
            reviewed_media_ids: reviewed.clone(), rule: old_operation.rule,
            title: "Previously reviewed Super results".into(), automatic: false,
            refresh_interval_minutes: 60, pinned_media_ids: vec![], excluded_media_ids: vec![],
        }).await.unwrap();
    assert_eq!(saved.members, reviewed);
    assert_eq!(
        saved.rule.pipeline.planner_profile,
        DiscoveryPipelineProfile::Super
    );
    f.request.request_id = Uuid::new_v4();
    f.request.pipeline.planner_profile = DiscoveryPipelineProfile::Hosted;
    f.request.pipeline.selector_profile = DiscoveryPipelineProfile::Hosted;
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
    let run_id = prepared.run_id;
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(proposal.model, LUNA_RECEIPT_MODEL);
    assert_eq!(proposal.choices.len(), 3);
    assert_eq!(proposal.choices[0].media_id, f.request.pinned_media_ids[0]);
    assert!(proposal.choices.iter().all(|choice| {
        !f.request
            .filters
            .exclude_media_ids
            .contains(&choice.media_id)
    }));
    {
        let requests = luna.typed_calls.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].stage, DiscoveryGenerationStage::Planning);
        assert_eq!(requests[1].stage, DiscoveryGenerationStage::Selection);
        assert!(
            requests
                .iter()
                .all(|request| request.profile == DiscoveryModelProfile::Hosted)
        );
    }
    assert_eq!(
        luna.researches.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(
        luna.classifications
            .load(std::sync::atomic::Ordering::Relaxed),
        4
    );
    assert!(
        luna.classification_identities
            .lock()
            .unwrap()
            .iter()
            .all(|id| { !f.request.pinned_media_ids.contains(id) })
    );
    let declared: (String, Value) = sqlx::query_as(
        "SELECT model_name,metadata FROM intelligence_runs WHERE id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(declared.0, LUNA_MODEL);
    assert_eq!(
        declared.1["request_metadata"]["semantic_discovery"]["profile"],
        "luna"
    );
    assert_eq!(
        serde_json::to_vec(
            &f.repository
                .read(&f.corpus, old.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        old_bytes
    );
    assert_eq!(super_provider.typed_calls.lock().unwrap().len(), 2);
}
