//! Actual manager/repository recovery with no network or paid model calls.
use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    error::MediaError,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryResearchRequest,
        DiscoveryResearchResponse,
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};

struct RecoveryProvider {
    scripted: Arc<ScriptedProvider>,
    stage: DiscoveryGenerationStage,
    failures: usize,
    reason: IntelligenceOutputFinishReason,
    first_limit: u32,
    missing_usage: bool,
    requests: Mutex<Vec<DiscoveryChatTurnRequest>>,
    matching_calls: AtomicUsize,
    change_access: Mutex<Option<(PgPool, Uuid)>>,
    stopped: std::sync::atomic::AtomicBool,
    stop_after_failure: bool,
}
impl RecoveryProvider {
    fn new(
        stage: DiscoveryGenerationStage,
        failures: usize,
        reason: IntelligenceOutputFinishReason,
    ) -> Arc<Self> {
        Arc::new(Self {
            scripted: ScriptedProvider::new(vec![Step::Plan, Step::PickAll]),
            stage,
            failures,
            reason,
            first_limit: 4096,
            missing_usage: false,
            requests: Mutex::new(Vec::new()),
            matching_calls: AtomicUsize::new(0),
            change_access: Mutex::new(None),
            stopped: std::sync::atomic::AtomicBool::new(false),
            stop_after_failure: false,
        })
    }
}
#[async_trait]
impl DiscoveryPipelineProvider for RecoveryProvider {
    fn paid_work_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        self.requests.lock().unwrap().push(request.clone());
        if request.stage == self.stage {
            let ordinal = self.matching_calls.fetch_add(1, Ordering::Relaxed);
            if ordinal < self.failures {
                let access_change = self.change_access.lock().unwrap().take();
                if let Some((pool, owner)) = access_change {
                    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await.unwrap();
                }
                if self.stop_after_failure {
                    self.stopped.store(true, Ordering::Relaxed);
                }
                return Err(IntelligenceProviderError::IncompleteOutput {
                    reason: self.reason,
                    max_output_tokens: request
                        .max_output_tokens
                        .unwrap_or(self.first_limit),
                    usage: if self.missing_usage {
                        IntelligenceTokenUsage::default()
                    } else {
                        IntelligenceTokenUsage {
                            prompt_tokens: Some(4114),
                            completion_tokens: Some(4096),
                            total_tokens: Some(8210),
                            cost_microusd: None,
                        }
                    },
                });
            }
        }
        DiscoveryPipelineProvider::chat(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(
            self.scripted.as_ref(),
            request,
            options,
        )
        .await
    }
}
fn recovery_manager(
    pool: &PgPool,
    provider: Arc<RecoveryProvider>,
    total: Duration,
) -> Arc<IntelligenceRunManager> {
    Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                total_timeout: total,
                model_timeout: total.min(Duration::from_secs(60)),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            ScriptedProvider::new(vec![]),
        )
        .with_discovery_pipeline_provider(provider),
    )
}
async fn recovery_fixture(pool: &PgPool) -> Fixture {
    let mut f = fixture(pool, 6).await;
    f.request.prompt = "Character-focused dramatic appeal".into();
    f.request.target_count = 3;
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f
}
async fn run_recovery(
    f: &Fixture,
    runtime: &IntelligenceRunManager,
) -> (Uuid, Result<DiscoveryProposal, MediaError>) {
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
    let id = run.proposal_id;
    (id, runtime.execute_discovery(run).await)
}
async fn usage(pool: &PgPool, id: Uuid) -> (i64, bool, i32) {
    sqlx::query_as("SELECT accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(id).fetch_one(pool).await.unwrap()
}
fn assert_recovery_transcript(
    requests: &[DiscoveryChatTurnRequest],
    stage: DiscoveryGenerationStage,
) {
    let matching: Vec<_> =
        requests.iter().filter(|r| r.stage == stage).collect();
    assert_eq!(matching.len(), 2);
    assert_eq!(matching[0].max_output_tokens, None);
    assert_eq!(matching[1].max_output_tokens, Some(8192));
    assert_eq!(matching[0].response_schema, matching[1].response_schema);
    assert_eq!(matching[0].validation_schema, matching[1].validation_schema);
    // Only a server instruction is appended; no discarded assistant/tool turn enters replay.
    assert_eq!(matching[1].messages.len(), matching[0].messages.len() + 1);
    assert_eq!(
        &matching[1].messages[..matching[0].messages.len()],
        matching[0].messages.as_slice()
    );
    assert_eq!(matching[1].messages.last().unwrap()["role"], "user");
    assert!(
        matching[1].messages.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains(
                "none of its text or function calls was accepted or executed"
            )
    );
    if stage == DiscoveryGenerationStage::Planning {
        assert_eq!(
            serde_json::to_value(&matching[0].tools).unwrap(),
            serde_json::to_value(&matching[1].tools).unwrap()
        );
    } else {
        assert!(matching[1].tools.is_empty());
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn first_planner_limit_recovers_once_from_complete_transcript_and_accounts_both_attempts(
    pool: PgPool,
) {
    for missing_usage in [false, true] {
        let f = recovery_fixture(&pool).await;
        let mut provider = RecoveryProvider::new(
            DiscoveryGenerationStage::Planning,
            1,
            IntelligenceOutputFinishReason::OutputLimit,
        );
        Arc::get_mut(&mut provider).unwrap().missing_usage = missing_usage;
        let runtime =
            recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
        let (id, result) = run_recovery(&f, &runtime).await;
        let proposal = result.unwrap();
        assert_eq!(proposal.choices.len(), 3);
        assert!(proposal.evaluation.as_ref().unwrap().complete);
        assert_eq!(
            proposal.evaluation.as_ref().unwrap().query_plan_revision,
            ferrex_core::application::lab_selection::canonical_hash(
                proposal.query_plan.as_ref().unwrap()
            )
            .unwrap()
        );
        assert_recovery_transcript(
            &provider.requests.lock().unwrap(),
            DiscoveryGenerationStage::Planning,
        );
        assert_eq!(provider.matching_calls.load(Ordering::Relaxed), 2);
        assert_eq!(provider.scripted.calls.lock().unwrap().len(), 2);
        let (tokens, known, requests) = usage(&pool, id).await;
        assert_eq!(
            tokens,
            if missing_usage { 20 } else { 8230 },
            "Known rejected8210 is counted; missing rejected usage remains unknown rather than invented. Successful planner10/selector10, classifier/research explicit0"
        );
        assert!(
            !known,
            "Existing conservative pipeline usage policy must not become known from one receipt"
        );
        assert_eq!(
            requests,
            provider.requests.lock().unwrap().len() as i32
                + provider.scripted.classifications.load(Ordering::Relaxed)
                    as i32
                + provider.scripted.researches.load(Ordering::Relaxed) as i32
        );
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn second_planner_limit_is_typed_failure_after_exactly_two_accounted_attempts(
    pool: PgPool,
) {
    let f = recovery_fixture(&pool).await;
    let provider = RecoveryProvider::new(
        DiscoveryGenerationStage::Planning,
        2,
        IntelligenceOutputFinishReason::OutputLimit,
    );
    let runtime =
        recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
    let (id, result) = run_recovery(&f, &runtime).await;
    let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
        panic!("Expected typed output limit")
    };
    assert_eq!(failure.kind, DiscoveryFailureKind::OutputLimit);
    assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
    assert_eq!(failure.details.max_output_tokens, Some(8192));
    assert_eq!(failure.details.attempts, Some(2));
    assert_recovery_transcript(
        &provider.requests.lock().unwrap(),
        DiscoveryGenerationStage::Planning,
    );
    assert_eq!(usage(&pool, id).await, (16420, false, 2));
    assert!(provider.scripted.calls.lock().unwrap().is_empty());
    assert_eq!(provider.scripted.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(provider.scripted.researches.load(Ordering::Relaxed), 0);
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn policy_and_invalid_termination_never_receive_automatic_output_recovery(
    pool: PgPool,
) {
    for (reason, kind) in [
        (
            IntelligenceOutputFinishReason::ContentFilter,
            DiscoveryFailureKind::ContentFilter,
        ),
        (
            IntelligenceOutputFinishReason::Interrupted,
            DiscoveryFailureKind::Interrupted,
        ),
        (
            IntelligenceOutputFinishReason::InvalidFinish,
            DiscoveryFailureKind::ProviderOutput,
        ),
    ] {
        let f = recovery_fixture(&pool).await;
        let provider = RecoveryProvider::new(
            DiscoveryGenerationStage::Planning,
            1,
            reason,
        );
        let runtime =
            recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
        let (id, result) = run_recovery(&f, &runtime).await;
        let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
            panic!("Expected typed provider termination")
        };
        assert_eq!(failure.kind, kind);
        assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
        assert_eq!(
            failure.retryable,
            reason != IntelligenceOutputFinishReason::ContentFilter
        );
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
        assert_eq!(usage(&pool, id).await, (8210, false, 1));
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn output_recovery_cannot_redisclose_a_revoked_authority(pool: PgPool) {
    let f = recovery_fixture(&pool).await;
    let provider = RecoveryProvider::new(
        DiscoveryGenerationStage::Planning,
        1,
        IntelligenceOutputFinishReason::OutputLimit,
    );
    *provider.change_access.lock().unwrap() = Some((pool.clone(), f.owner));
    let runtime =
        recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
    let (_, result) = run_recovery(&f, &runtime).await;
    assert!(matches!(result, Err(MediaError::Conflict(_))));
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    assert!(provider.scripted.calls.lock().unwrap().is_empty());
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn output_recovery_respects_existing_ceiling_and_paid_stop(pool: PgPool) {
    for boundary in ["ceiling", "paid_stop"] {
        let f = recovery_fixture(&pool).await;
        let mut provider = RecoveryProvider::new(
            DiscoveryGenerationStage::Planning,
            1,
            IntelligenceOutputFinishReason::OutputLimit,
        );
        let inner = Arc::get_mut(&mut provider).unwrap();
        inner.first_limit = if boundary == "ceiling" { 8192 } else { 4096 };
        inner.stop_after_failure = boundary == "paid_stop";
        let runtime =
            recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
        let (id, result) = run_recovery(&f, &runtime).await;
        let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
            panic!("Expected bounded output failure")
        };
        assert_eq!(failure.kind, DiscoveryFailureKind::OutputLimit);
        assert_eq!(failure.details.attempts, Some(1));
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
        assert_eq!(usage(&pool, id).await, (8210, false, 1));
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn selector_limit_uses_its_single_correction_and_preserves_supported_exact_results(
    pool: PgPool,
) {
    let f = recovery_fixture(&pool).await;
    let provider = RecoveryProvider::new(
        DiscoveryGenerationStage::Selection,
        1,
        IntelligenceOutputFinishReason::OutputLimit,
    );
    let runtime =
        recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
    let (id, result) = run_recovery(&f, &runtime).await;
    let p = result.unwrap();
    assert_eq!(p.choices.len(), 3);
    assert!(p.evaluation.as_ref().unwrap().complete);
    assert_recovery_transcript(
        &provider.requests.lock().unwrap(),
        DiscoveryGenerationStage::Selection,
    );
    assert_eq!(provider.matching_calls.load(Ordering::Relaxed), 2);
    assert_eq!(usage(&pool, id).await.0, 8230);
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn exhausted_selector_retains_keep_and_evaluation_for_empty_continue_without_replanning(
    pool: PgPool,
) {
    let mut f = recovery_fixture(&pool).await;
    let keep = MediaID::Movie(MovieID(sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM movie_references WHERE library_id=$1 ORDER BY title LIMIT 1",
    ).bind(f.request.library_ids[0].0).fetch_one(&pool).await.unwrap()));
    f.request.pinned_media_ids = vec![keep];
    let provider = RecoveryProvider::new(
        DiscoveryGenerationStage::Selection,
        2,
        IntelligenceOutputFinishReason::OutputLimit,
    );
    // Keep remains genuinely supported, below the .8 alternatives. It cannot
    // consume a raw seed slot and make this two-new-work Continue need another chunk.
    provider
        .scripted
        .classification_overrides
        .lock()
        .unwrap()
        .insert(
            keep,
            typed_scripted_provider::ScriptedJudgment {
                aggregate_match: 0.7,
                aggregate_sufficient: true,
                criterion_match: 0.7,
                criterion_sufficiency: 0.9,
            },
        );
    let runtime =
        recovery_manager(&pool, provider.clone(), Duration::from_secs(120));
    let (id, result) = run_recovery(&f, &runtime).await;
    let parent = result.unwrap();
    assert_eq!(
        parent
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        vec![keep]
    );
    assert!(!parent.evaluation.as_ref().unwrap().complete);
    assert!(parent.can_continue_evaluation());
    assert_eq!(parent.evaluation.as_ref().unwrap().evaluated_count, 6);
    assert_eq!(provider.matching_calls.load(Ordering::Relaxed), 2);
    assert_eq!(usage(&pool, id).await.0, 16430);
    assert_recovery_transcript(
        &provider.requests.lock().unwrap(),
        DiscoveryGenerationStage::Selection,
    );
    let parent_bytes = serde_json::to_vec(&parent).unwrap();
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, id)
        .await
        .unwrap();
    let instruction = DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        continue_evaluation: true,
        base_proposal_id: id,
        base_revision: operation.proposal_revision.clone().unwrap(),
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
    let next_provider = ScriptedProvider::new(vec![Step::PickAll]);
    let next = manager(&pool, next_provider.clone(), Duration::from_secs(120));
    let run = next
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let continued = next.execute_discovery(run).await.unwrap();
    assert_eq!(continued.choices.len(), 3);
    assert_eq!(continued.choices[0].media_id, keep);
    assert_eq!(
        serde_json::to_value(&continued.query_plan).unwrap(),
        serde_json::to_value(&parent.query_plan).unwrap()
    );
    assert_eq!(next_provider.typed_calls.lock().unwrap().len(), 1);
    assert!(
        next_provider
            .typed_calls
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.stage == DiscoveryGenerationStage::Selection)
    );
    let child_operation = f
        .repository
        .operation_for_proposal(&f.corpus, continued.id)
        .await
        .unwrap();
    let reviewed: Vec<_> =
        continued.choices.iter().map(|c| c.media_id).collect();
    let saved = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone()).create_from_proposal(&f.corpus,
        ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
            evidence_revision: Some(continued.evaluation.as_ref().unwrap().revision.clone()),
            request_id: Uuid::new_v4(), authority: child_operation.authority.clone(),
            proposal_id: continued.id, proposal_revision: child_operation.proposal_revision.clone().unwrap(),
            reviewed_media_ids: reviewed.clone(), rule: child_operation.rule.clone(),
            title: "Continued output-limit progress".into(), automatic: false, refresh_interval_minutes:60,
            pinned_media_ids: vec![], excluded_media_ids: vec![],
        }).await.unwrap();
    assert_eq!(saved.members, reviewed);
    assert!(saved.pinned.is_empty());
    assert_eq!(
        next_provider.typed_calls.lock().unwrap().len(),
        1,
        "Save dispatches no model"
    );
    assert_eq!(
        serde_json::to_vec(
            &f.repository
                .read(&f.corpus, id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        parent_bytes
    );
}
