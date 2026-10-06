//! Native comparison routing uses the shared typed adapter, never Astra or a fallback.
use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryGenerationStage, DiscoveryModelProfile,
        DiscoveryResearchRequest, DiscoveryResearchResponse, DiscoveryToolCall,
        LUNA_MODEL,
    },
};

#[derive(Clone, Copy)]
enum LunaStep {
    Valid,
    BadIdentity,
    WrongSnapshot,
    WrongResponseModel,
    WrongProvider,
    UnexpectedTools,
    Unavailable,
}
struct LunaProvider {
    steps: Mutex<VecDeque<LunaStep>>,
    calls: Mutex<Vec<DiscoveryChatTurnRequest>>,
    preferred_reference: Mutex<Option<String>>,
    mutate_first: Mutex<Option<(PgPool, MediaID)>>,
}
impl LunaProvider {
    fn new(steps: Vec<LunaStep>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            calls: Mutex::new(Vec::new()),
            preferred_reference: Mutex::new(None),
            mutate_first: Mutex::new(None),
        })
    }
}
#[async_trait]
impl DiscoveryPipelineProvider for LunaProvider {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        assert_eq!(request.profile, DiscoveryModelProfile::Luna);
        assert_eq!(request.stage, DiscoveryGenerationStage::Selection);
        assert!(request.tools.is_empty());
        assert_eq!(options.max_retries, Some(0));
        assert!(request.messages.iter().all(|message| {
            matches!(message["role"].as_str(), Some("system" | "user"))
                && message["content"].is_string()
                && message.get("tool_calls").is_none()
        }));
        self.calls.lock().unwrap().push(request.clone());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .expect("bounded comparison call");
        if matches!(step, LunaStep::Unavailable) {
            return Err(IntelligenceProviderError::Unavailable {
                message: "fixture outage".into(),
            });
        }
        let input: Value = serde_json::from_str(
            request.messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        let count = input["target_count"].as_u64().unwrap() as usize;
        let candidates = input["candidates"].as_array().unwrap();
        let preferred = self.preferred_reference.lock().unwrap().clone();
        let mut chosen: Vec<_> = input["pinned_references"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|reference| {
                candidates
                    .iter()
                    .find(|candidate| candidate["reference"] == *reference)
            })
            .collect();
        if let Some(reference) = preferred.as_deref() {
            let alternative = candidates
                .iter()
                .find(|candidate| candidate["reference"] == reference)
                .unwrap_or_else(|| panic!("Expected alternative {reference} in frozen pool; coverage {}, first references {:?}",input["comparison_packet"],candidates.iter().take(6).map(|candidate|&candidate["reference"]).collect::<Vec<_>>()));
            if !chosen.contains(&alternative) {
                chosen.push(alternative);
            }
        }
        for candidate in candidates {
            if chosen.len() >= count {
                break;
            }
            if !chosen.contains(&candidate) {
                chosen.push(candidate);
            }
        }
        let mut items: Vec<Value> = chosen
            .into_iter()
            .take(count)
            .map(|candidate| {
                json!({"reference":candidate["reference"],
                "identity":candidate["identity"],"evidence_fields":["year"],
                "rationale":fixture_rationale(&candidate["identity"]["title"])})
            })
            .collect();
        let valid = json!({"items":items});
        validate_json_schema(&valid, request.response_schema.as_ref().unwrap())
            .unwrap();
        if matches!(step, LunaStep::BadIdentity) {
            items[0]["identity"]["year"] = json!(1991);
        } else {
            // Annotation formatting is advisory at the actual provider-validation seam.
            items[0]["evidence_fields"] = json!({"unusable":"annotation"});
        }
        let content = json!({"items":items});
        validate_json_schema(
            &content,
            request.validation_schema.as_ref().unwrap(),
        )
        .unwrap();
        let mutation = self.mutate_first.lock().unwrap().take();
        if let Some((pool, id)) = mutation {
            sqlx::query("UPDATE movie_metadata SET overview='Changed during comparison response' WHERE movie_id=$1")
                .bind(id.as_uuid()).execute(&pool).await.unwrap();
        }
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":content.to_string()}),
            content: Some(content.to_string()),
            tool_calls: if matches!(step, LunaStep::UnexpectedTools) {
                vec![DiscoveryToolCall {
                    id: "unexpected".into(),
                    name: "candidate_details".into(),
                    arguments: json!({}),
                }]
            } else {
                Vec::new()
            },
            model_snapshot: if matches!(step, LunaStep::WrongSnapshot) {
                "openai/gpt-6-astra-20260922".into()
            } else {
                "openai/gpt-6-luna-20260922".into()
            },
            response_model: if matches!(step, LunaStep::WrongResponseModel) {
                "openai/gpt-6-astra".into()
            } else {
                LUNA_MODEL.into()
            },
            provider: if matches!(step, LunaStep::WrongProvider) {
                "Nvidia".into()
            } else {
                "OpenAI".into()
            },
            usage: json!({"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}),
        })
    }
    async fn classify(
        &self,
        _: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        panic!("frozen comparison must not classify")
    }
    async fn research(
        &self,
        _: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        panic!("frozen comparison must not research")
    }
}
fn luna_manager(
    pool: &PgPool,
    ordinary: Arc<ScriptedProvider>,
    luna: Arc<LunaProvider>,
) -> IntelligenceRunManager {
    IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(NEMOTRON_MODEL.into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(120),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        ordinary,
    )
    .with_discovery_pipeline_provider(luna)
}
async fn parent(
    pool: &PgPool,
) -> (
    Fixture,
    Arc<ScriptedProvider>,
    DiscoveryProposal,
    DiscoveryComparisonRequest,
) {
    let mut f = fixture(pool, 6).await;
    f.request.target_count = 3;
    let ordinary = ScriptedProvider::new(vec![Step::Intent, Step::PickAll]);
    let runtime = manager(pool, ordinary.clone(), Duration::from_secs(120));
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
    let parent = runtime.execute_discovery(prepared).await.unwrap();
    let op = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let request = DiscoveryComparisonRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: parent.id,
        base_revision: op.proposal_revision.unwrap(),
        profile: DiscoveryComparisonProfile::Luna,
    };
    (f, ordinary, parent, request)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_binds_exact_packet_corrects_once_and_replays_without_dispatch(
    pool: PgPool,
) {
    let (f, ordinary, parent, request) = parent(&pool).await;
    let luna = LunaProvider::new(vec![LunaStep::BadIdentity, LunaStep::Valid]);
    let runtime = luna_manager(&pool, ordinary.clone(), luna.clone());
    assert_eq!(runtime.luna_discovery_profile().unwrap().model, LUNA_MODEL);
    assert!(runtime.local_discovery_profile().is_none());
    let prepared = runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            request.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let compared = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(compared.model, LUNA_MODEL);
    assert_eq!(compared.choices.len(), 3);
    assert!(
        compared.choices.iter().any(|choice| f
            .request
            .pinned_media_ids
            .contains(&choice.media_id))
    );
    assert_eq!(
        serde_json::to_value(&compared.candidates).unwrap(),
        serde_json::to_value(&parent.candidates).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&compared.eligibility).unwrap(),
        serde_json::to_value(&parent.eligibility).unwrap()
    );
    let calls = luna.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    let packet: Value =
        serde_json::from_str(calls[0].messages[1]["content"].as_str().unwrap())
            .unwrap();
    let ordinary_packet: Value = serde_json::from_str(
        &ordinary.calls.lock().unwrap()[1].messages[1].content,
    )
    .unwrap();
    for key in [
        "intent",
        "hard_filters",
        "target_count",
        "pinned_references",
        "candidates",
        "reference_context",
        "coverage",
    ] {
        assert_eq!(packet[key], ordinary_packet[key], "frozen {key}");
    }
    assert_eq!(calls[1].messages[..2], calls[0].messages);
    let operation = f
        .repository
        .operation(&f.corpus, request.request_id)
        .await
        .unwrap();
    let result = operation.comparison.unwrap();
    assert_eq!(result.request.profile, DiscoveryComparisonProfile::Luna);
    assert_eq!(result.requested_model, LUNA_MODEL);
    assert_eq!(result.actual_model.as_deref(), Some(LUNA_MODEL));
    assert_eq!(result.provider_requests, 2);
    assert!(result.usage_known);
    assert_eq!(result.accounted_tokens, 20);
    let revision = ferrex_core::application::lab_selection::canonical_hash(&json!({"source_snapshot":null,"query_plan":null,"included_packet":packet})).unwrap();
    assert_eq!(result.evidence_revision, revision);
    assert_eq!(
        f.repository
            .lookup_comparison(&f.corpus, &request)
            .await
            .unwrap()
            .unwrap()
            .proposal_id,
        compared.id
    );
    let mut changed = request;
    changed.profile = DiscoveryComparisonProfile::Local;
    assert!(matches!(
        f.repository.lookup_comparison(&f.corpus, &changed).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    assert_eq!(luna.calls.lock().unwrap().len(), 2);
    assert_eq!(
        ordinary.calls.lock().unwrap().len(),
        2,
        "comparison must not run Super again"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_wrong_receipts_and_outages_never_fall_back(
    pool: PgPool,
) {
    let (f, ordinary, parent, request) = parent(&pool).await;
    for step in [
        LunaStep::WrongSnapshot,
        LunaStep::WrongResponseModel,
        LunaStep::WrongProvider,
        LunaStep::UnexpectedTools,
        LunaStep::Unavailable,
    ] {
        let luna = LunaProvider::new(vec![step]);
        let runtime = luna_manager(&pool, ordinary.clone(), luna.clone());
        let mut request = request.clone();
        request.request_id = Uuid::new_v4();
        let prepared = runtime
            .prepare_discovery_comparison(
                f.corpus.clone(),
                request.clone(),
                f.repository.clone(),
                f.access.clone(),
            )
            .await
            .unwrap();
        assert!(runtime.execute_discovery(prepared).await.is_err());
        let operation = f
            .repository
            .operation(&f.corpus, request.request_id)
            .await
            .unwrap();
        assert!(matches!(operation.record.status, ProposalStatus::Failed));
        assert!(operation.record.proposal.is_none());
        assert_eq!(operation.comparison.unwrap().actual_model, None);
        assert_eq!(luna.calls.lock().unwrap().len(), 1);
    }
    assert_eq!(ordinary.calls.lock().unwrap().len(), 2);
    assert!(
        f.repository
            .read(&f.corpus, parent.id)
            .await
            .unwrap()
            .proposal
            .is_some()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_changed_unselected_evidence_rejects_before_paid_dispatch(
    pool: PgPool,
) {
    let (f, ordinary, parent, request) = parent(&pool).await;
    let luna = LunaProvider::new(vec![LunaStep::Valid]);
    let runtime = luna_manager(&pool, ordinary.clone(), luna.clone());
    let prepared = runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            request.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let unselected = parent
        .candidates
        .iter()
        .find(|candidate| {
            !parent
                .choices
                .iter()
                .any(|choice| choice.media_id == candidate.metadata.media_id)
        })
        .unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='Changed after comparison preparation' WHERE movie_id=$1")
        .bind(unselected.metadata.media_id.as_uuid()).execute(&pool).await.unwrap();
    assert!(matches!(
        runtime.execute_discovery(prepared).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    assert!(luna.calls.lock().unwrap().is_empty());
    let operation = f
        .repository
        .operation(&f.corpus, request.request_id)
        .await
        .unwrap();
    assert_eq!(operation.comparison.unwrap().provider_requests, 0);
    assert_eq!(ordinary.calls.lock().unwrap().len(), 2);
}

async fn pipeline_parent(
    pool: &PgPool,
) -> (
    Fixture,
    Arc<ScriptedProvider>,
    DiscoveryProposal,
    DiscoveryComparisonRequest,
) {
    use ferrex_core::database::repositories::semantic_discovery::EvaluatedCandidate;
    let mut f = fixture(pool, 300).await;
    f.request.target_count = 3;
    let ordinary = ScriptedProvider::new(vec![Step::Intent, Step::PickAll]);
    let runtime = manager(pool, ordinary.clone(), Duration::from_secs(120));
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
    let mut source = runtime.execute_discovery(prepared).await.unwrap();
    source.request.pipeline = Some(DiscoveryPipelineOptions::default());
    let hard_filters = source.eligibility.as_ref().unwrap().filters.clone();
    source.eligibility.as_mut().unwrap().version = 2;
    let plan = DiscoveryQueryPlan {
        logic: None,
        version:1,explicit_filters:source.request.filters.clone(),hard_filters,
        semantic_criteria:vec![DiscoverySemanticCriterion { id:"character".into(),question:"Does available evidence support a character-led dramatic story?".into(), ..Default::default() }],
        assumptions:vec![],recognized_clauses:vec![],conflicts:vec![],
    };
    let plan_revision = f
        .repository
        .begin_evaluation(source.id, &plan)
        .await
        .unwrap();
    let mut after = None;
    let mut all: Vec<EvaluatedCandidate> = Vec::new();
    loop {
        let window = f
            .repository
            .corpus_window(&f.corpus, &f.request.library_ids, after, false)
            .await
            .unwrap();
        let done = window.len() < 256;
        after = window.last().map(|row| row.key.clone());
        for mut item in window {
            if !ferrex_core::application::discovery_constraints::matches_hard_filters(&plan.hard_filters,&item.evidence.metadata) { continue; }
            item.evidence.reference = format!(
                "E{}.movie.{}",
                source.run_id,
                item.evidence.metadata.media_id.as_uuid()
            );
            let evidence_hash =
                ferrex_core::application::lab_selection::canonical_hash(
                    &item.evidence,
                )
                .unwrap();
            let primary = source.choices.iter().any(|choice| {
                choice.media_id == item.evidence.metadata.media_id
            });
            let judgment = DiscoveryClassifierJudgment {
                version: 1,
                media_id: item.evidence.metadata.media_id,
                model_snapshot: "fixture-jev".into(),
                rubric_revision: "fixture-character".into(),
                query_plan_version: 1,
                evidence_hash: evidence_hash.clone(),
                match_probability: Some(if primary { 0.01 } else { 0.8 }),
                evidence_sufficient: Some(!all.len().is_multiple_of(3)),
                raw: json!({"criterion":"character","fixture":true}),
                usage: json!({"fixture":true}),
                calibrated: false,
            };
            let row = EvaluatedCandidate {
                evidence: item.evidence,
                evidence_hash,
                judgment: Some(judgment),
                judgment_history: vec![],
                lexical_rank: all.len() as i64,
                inspected: primary,
                selected: false,
                uncertain: all.len().is_multiple_of(3),
                rank: 0,
            };
            f.repository.store_evaluated(source.id, &row).await.unwrap();
            all.push(row);
        }
        if done {
            break;
        }
    }
    for choice in &mut source.choices {
        let row = all
            .iter()
            .find(|row| row.evidence.metadata.media_id == choice.media_id)
            .unwrap();
        choice.evidence_reference = row.evidence.reference.clone();
        choice.uncertain = Some(row.uncertain);
    }
    source.candidates = source
        .choices
        .iter()
        .map(|choice| {
            all.iter()
                .find(|row| row.evidence.metadata.media_id == choice.media_id)
                .unwrap()
                .evidence
                .clone()
        })
        .collect();
    source.coverage.candidate_works = all.len();
    source.coverage.complete = true;
    source.query_plan = Some(plan);
    source.selection_contract_version = Some(3);
    source.evaluation = Some(
        f.repository
            .finalize_evaluation(
                source.id,
                plan_revision,
                true,
                None,
                &source.choices,
            )
            .await
            .unwrap(),
    );
    // The legacy seed run is already terminal; the normal finish API correctly
    // refuses to replace it. Seed the full v3 fixture explicitly instead.
    sqlx::query(
        "UPDATE semantic_discovery_runs SET request=$2,proposal=$3 WHERE id=$1",
    )
    .bind(source.id)
    .bind(serde_json::to_value(&source.request).unwrap())
    .bind(serde_json::to_value(&source).unwrap())
    .execute(pool)
    .await
    .unwrap();
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let request = DiscoveryComparisonRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: source.id,
        base_revision: operation.proposal_revision.unwrap(),
        profile: DiscoveryComparisonProfile::Luna,
    };
    (f, ordinary, source, request)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_uses_alternatives_and_preserves_full_child_snapshot_and_exact_save(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::live_collections::CreateLiveCollectionFromProposalRequest,
        database::repositories::live_collections::LiveCollectionRepository,
    };
    let (f, ordinary, parent, request) = pipeline_parent(&pool).await;
    assert_eq!(
        parent.candidates.len(),
        3,
        "production primary-only proposal shape"
    );
    let source_rows = f
        .repository
        .evaluated_window(parent.id, 0, 48, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    assert!(
        parent
            .choices
            .iter()
            .all(|choice| !source_rows.iter().any(|row| row
                .evidence
                .metadata
                .media_id
                == choice.media_id)),
        "primary ranks lie beyond the cutoff"
    );
    let alternative = source_rows.iter().find(|row| row.uncertain).unwrap();
    let luna = LunaProvider::new(vec![LunaStep::Valid]);
    *luna.preferred_reference.lock().unwrap() =
        Some(alternative.evidence.reference.clone());
    let runtime = luna_manager(&pool, ordinary.clone(), luna.clone());
    let prepared = runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            request.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(prepared).await.unwrap();
    assert!(child.choices.iter().any(|choice| choice.media_id
        == alternative.evidence.metadata.media_id
        && choice.uncertain == Some(alternative.uncertain)));
    let calls = luna.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    let packet: Value =
        serde_json::from_str(calls[0].messages[1]["content"].as_str().unwrap())
            .unwrap();
    assert_eq!(packet["comparison_packet"]["frozen_candidate_count"], 299);
    assert_eq!(packet["comparison_packet"]["complete"], false);
    assert_eq!(
        packet["comparison_packet"]["source_primary_included_count"],
        3
    );
    assert_eq!(
        packet["query_plan"],
        serde_json::to_value(&parent.query_plan).unwrap()
    );
    assert!(
        packet["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|candidate| candidate["advisory_classifier"]["calibrated"]
                == false)
    );
    let child_snapshot = child.evaluation.as_ref().unwrap();
    assert_eq!(child_snapshot.evaluated_count, 299);
    assert_eq!(
        child_snapshot.classified_count,
        parent.evaluation.as_ref().unwrap().classified_count
    );
    assert_eq!(child_snapshot.inspected_count, child.candidates.len());
    assert!(!child_snapshot.complete);
    assert!(
        child_snapshot
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("of 299")
    );
    assert_ne!(
        child_snapshot.revision,
        parent.evaluation.as_ref().unwrap().revision
    );
    assert!(
        child
            .notices
            .iter()
            .any(|notice| notice.contains("not a full-corpus"))
    );
    let page = f
        .repository
        .considered_page(
            &f.corpus,
            child.id,
            DiscoveryConsideredPageRequest {
                page_size: 96,
                sort: DiscoveryConsideredSort::Relevance,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.total, 299);
    assert_eq!(page.evidence_revision, child_snapshot.revision);
    assert!(page.items.iter().any(|row| {
        !child
            .candidates
            .iter()
            .any(|candidate| candidate.metadata.media_id == row.media_id)
    }));
    let ids: Vec<_> = page
        .items
        .iter()
        .map(|candidate| candidate.media_id)
        .collect();
    let original = f
        .repository
        .evaluated_for_ids(parent.id, &ids)
        .await
        .unwrap();
    for row in &page.items {
        let source = original
            .iter()
            .find(|source| source.evidence.metadata.media_id == row.media_id)
            .unwrap();
        assert_eq!(row.evidence_hash, source.evidence_hash);
        assert_eq!(row.uncertain, source.uncertain);
        assert_eq!(
            serde_json::to_value(&row.judgment).unwrap(),
            serde_json::to_value(&source.judgment).unwrap()
        );
        assert_eq!(
            row.estimated_match_probability,
            source
                .judgment
                .as_ref()
                .and_then(|judgment| judgment.match_probability)
        );
        assert_eq!(
            row.selected,
            child
                .choices
                .iter()
                .any(|choice| choice.media_id == row.media_id)
        );
        assert_eq!(
            row.inspected,
            child
                .candidates
                .iter()
                .any(|candidate| candidate.metadata.media_id == row.media_id)
        );
    }
    let op = f
        .repository
        .operation(&f.corpus, request.request_id)
        .await
        .unwrap();
    let expected_revision = ferrex_core::application::lab_selection::canonical_hash(&json!({
        "source_snapshot":parent.evaluation,"query_plan":parent.query_plan,"included_packet":packet,
    })).unwrap();
    assert_eq!(
        op.comparison.as_ref().unwrap().evidence_revision,
        expected_revision
    );
    let members: Vec<_> = page
        .items
        .iter()
        .skip(50)
        .take(35)
        .map(|row| row.media_id)
        .collect();
    assert_eq!(members.len(), 35);
    assert!(members.iter().all(|id| {
        !child
            .candidates
            .iter()
            .any(|candidate| candidate.metadata.media_id == *id)
    }));
    let save = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: op.authority,
        proposal_id: child.id,
        proposal_revision: op.proposal_revision.unwrap(),
        rule: op.rule,
        evidence_revision: Some(child_snapshot.revision.clone()),
        reviewed_media_ids: members.clone(),
        title: "Explicit Luna reviewed snapshot".into(),
        automatic: false,
        refresh_interval_minutes: 60,
        pinned_media_ids: vec![],
        excluded_media_ids: vec![],
    };
    let repository = LiveCollectionRepository::new(pool.clone());
    let receipt = repository
        .create_from_proposal(&f.corpus, save.clone())
        .await
        .unwrap();
    assert_eq!(receipt.members, members);
    assert!(receipt.pinned.is_empty());
    assert!(
        repository
            .create_from_proposal(&f.corpus, save)
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        luna.calls.lock().unwrap().len(),
        1,
        "stored review and Save never infer"
    );
    assert_eq!(ordinary.calls.lock().unwrap().len(), 2);
    assert_eq!(
        f.repository
            .evaluated_window(
                parent.id,
                0,
                48,
                DiscoveryConsideredSort::Relevance
            )
            .await
            .unwrap()
            .iter()
            .filter(|row| row.inspected)
            .count(),
        0,
        "source flags stay immutable"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_metadata_change_blocks_correction_before_second_dispatch(
    pool: PgPool,
) {
    let (f, ordinary, parent, request) = parent(&pool).await;
    let unselected = parent
        .candidates
        .iter()
        .find(|candidate| {
            !parent
                .choices
                .iter()
                .any(|choice| choice.media_id == candidate.metadata.media_id)
        })
        .unwrap();
    let luna = LunaProvider::new(vec![LunaStep::BadIdentity, LunaStep::Valid]);
    *luna.mutate_first.lock().unwrap() =
        Some((pool.clone(), unselected.metadata.media_id));
    let runtime = luna_manager(&pool, ordinary.clone(), luna.clone());
    let prepared = runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            request.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(
        runtime.execute_discovery(prepared).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    assert_eq!(luna.calls.lock().unwrap().len(), 1);
    assert_eq!(
        f.repository
            .operation(&f.corpus, request.request_id)
            .await
            .unwrap()
            .comparison
            .unwrap()
            .provider_requests,
        1
    );
    assert_eq!(ordinary.calls.lock().unwrap().len(), 2);
}
