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

const LUNA_CAVEAT: &str = "This is a plausible fit; the supplied evidence does not establish every requested quality.";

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
    fn hosted_settings(
        &self,
        _stage: DiscoveryGenerationStage,
    ) -> Option<ferrex_core::infra::intelligence::DiscoveryStageSettings> {
        Some(ferrex_core::infra::intelligence::DiscoveryStageSettings {
            model: LUNA_MODEL.into(),
            provider: "openai".into(),
        })
    }
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        assert_eq!(request.profile, DiscoveryModelProfile::Hosted);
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
                "evidence_handles":[],"basis":["catalog"],"caveat":LUNA_CAVEAT,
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
    let ordinary = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    ordinary.classification_overrides.lock().unwrap().insert(
        f.request.pinned_media_ids[0],
        typed_scripted_provider::ScriptedJudgment {
            aggregate_match: 0.7,
            aggregate_sufficient: true,
            criterion_match: 0.7,
            criterion_sufficiency: 0.9,
        },
    );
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
        profile: DiscoveryComparisonProfile::Hosted,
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
    assert_eq!(
        runtime.hosted_discovery_profile().unwrap().model,
        LUNA_MODEL
    );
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
    let source_rows = f
        .repository
        .evaluated_window(parent.id, 0, 48, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    assert_eq!(source_rows.len(), 5);
    assert_eq!(compared.candidates.len(), 5);
    for evidence in &compared.candidates {
        let row = source_rows
            .iter()
            .find(|row| {
                row.evidence.metadata.media_id == evidence.metadata.media_id
            })
            .unwrap();
        assert_eq!(
            serde_json::to_value(evidence).unwrap(),
            serde_json::to_value(&row.evidence).unwrap()
        );
    }
    assert_eq!(
        serde_json::to_value(&compared.eligibility).unwrap(),
        serde_json::to_value(&parent.eligibility).unwrap()
    );
    let calls = luna.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    let packet: Value =
        serde_json::from_str(calls[0].messages[1]["content"].as_str().unwrap())
            .unwrap();
    assert_eq!(packet["target_count"], parent.request.target_count);
    assert_eq!(
        packet["hard_filters"],
        serde_json::to_value(&parent.query_plan.as_ref().unwrap().hard_filters)
            .unwrap()
    );
    for evidence in &parent.candidates {
        assert!(
            packet["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|candidate| candidate["reference"] == evidence.reference)
        );
    }
    assert_eq!(calls[1].messages[..2], calls[0].messages);
    let operation = f
        .repository
        .operation(&f.corpus, request.request_id)
        .await
        .unwrap();
    let result = operation.comparison.unwrap();
    assert_eq!(result.request.profile, DiscoveryComparisonProfile::Hosted);
    assert_eq!(result.requested_model, LUNA_MODEL);
    assert_eq!(result.actual_model.as_deref(), Some(LUNA_MODEL));
    assert_eq!(result.provider_requests, 2);
    assert!(result.usage_known);
    assert_eq!(result.accounted_tokens, 20);
    let revision = ferrex_core::application::lab_selection::canonical_hash(&json!({"source_snapshot":parent.evaluation,"query_plan":parent.query_plan,"included_packet":packet})).unwrap();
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
    let source_rows = f
        .repository
        .evaluated_window(parent.id, 0, 48, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    let unselected = source_rows
        .iter()
        .find(|row| {
            !parent
                .choices
                .iter()
                .any(|choice| choice.media_id == row.evidence.metadata.media_id)
        })
        .unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='Changed after comparison preparation' WHERE movie_id=$1")
        .bind(unselected.evidence.metadata.media_id.as_uuid()).execute(&pool).await.unwrap();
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
    let mut f = fixture(pool, 300).await;
    f.request.target_count = 3;
    let eligible_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE library_id=$1 AND id<>$2 ORDER BY id",
    ).bind(f.request.library_ids[0].0)
        .bind(f.request.reference_media_ids[0].as_uuid())
        .fetch_all(pool).await.unwrap();
    assert_eq!(eligible_ids.len(), 299);
    let mut primary_ids = f.request.pinned_media_ids.clone();
    primary_ids.extend(
        eligible_ids
            .iter()
            .map(|id| MediaID::Movie(MovieID(*id)))
            .filter(|id| !f.request.pinned_media_ids.contains(id))
            .take(2),
    );
    assert_eq!(primary_ids.len(), 3);
    let selected_ids: Vec<Uuid> = primary_ids
        .iter()
        .filter(|id| !f.request.pinned_media_ids.contains(id))
        .map(|id| *id.as_uuid())
        .collect();
    // Model packets deliberately contain opaque references, not database IDs.
    // These fixture titles are unique; the answer copies the supplied identity.
    let selected_titles: Vec<String> = sqlx::query_scalar(
        "SELECT title FROM movie_references WHERE id=ANY($1) ORDER BY id",
    )
    .bind(&selected_ids)
    .fetch_all(pool)
    .await
    .unwrap();
    let ordinary = ScriptedProvider::new(vec![
        Step::Plan,
        Step::PickTitles(selected_titles),
    ]);
    ordinary
        .candidate_window
        .store(400, std::sync::atomic::Ordering::Relaxed);
    {
        let mut judgments = ordinary.classification_overrides.lock().unwrap();
        for id in eligible_ids {
            let id = MediaID::Movie(MovieID(id));
            let primary = primary_ids.contains(&id);
            judgments.insert(
                id,
                typed_scripted_provider::ScriptedJudgment {
                    aggregate_match: if primary { 0.01 } else { 0.8 },
                    aggregate_sufficient: false,
                    // The final model deliberately selects low-ranked identities.
                    // Conflicting and incomplete classifier advice stays advisory.
                    criterion_match: 0.8,
                    criterion_sufficiency: if primary { 0.9 } else { 0.1 },
                },
            );
        }
    }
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
    let source = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(source.evaluation.as_ref().unwrap().evaluated_count, 299);
    assert_eq!(source.evaluation.as_ref().unwrap().classified_count, 298);
    assert_eq!(source.choices.len(), 3);
    assert!(
        source
            .choices
            .iter()
            .all(|choice| primary_ids.contains(&choice.media_id))
    );
    let selected_rows = f
        .repository
        .evaluated_for_ids(source.id, &primary_ids)
        .await
        .unwrap();
    assert_eq!(selected_rows.len(), 3);
    for row in &selected_rows {
        if f.request
            .pinned_media_ids
            .contains(&row.evidence.metadata.media_id)
        {
            assert!(
                row.judgment.is_none(),
                "The retained Keep is not reclassified"
            );
            continue;
        }
        let judgment = row.judgment.as_ref().unwrap();
        assert_eq!(judgment.match_probability, Some(0.01));
        assert_eq!(judgment.evidence_sufficient, None);
        assert_eq!(judgment.raw["criteria"][0]["match_probability"], 0.8);
        assert_eq!(
            judgment.raw["criteria"][0]["evidence_sufficiency_probability"],
            0.9
        );
        let choice = source
            .choices
            .iter()
            .find(|choice| choice.media_id == row.evidence.metadata.media_id)
            .unwrap();
        assert_eq!(choice.uncertain, None);
        assert!(
            choice
                .selection_rationale
                .as_ref()
                .unwrap()
                .caveat
                .is_some()
        );
    }
    let calls = ordinary.typed_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].stage, DiscoveryGenerationStage::Planning);
    assert_eq!(calls[1].stage, DiscoveryGenerationStage::Selection);
    assert!(calls[1].messages.iter().all(|message| {
        message["role"] != "tool" && message.get("tool_calls").is_none()
    }));
    let packet: Value =
        serde_json::from_str(calls[1].messages[1]["content"].as_str().unwrap())
            .unwrap();
    assert_eq!(packet["eligible_pool_complete"], true);
    assert_eq!(packet["target_count_this_round"], 2);
    let candidates = packet["initial_candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 298);
    let references: std::collections::HashSet<_> = candidates
        .iter()
        .map(|row| row["evidence"]["reference"].as_str().unwrap())
        .collect();
    assert_eq!(references.len(), 298);
    for choice in source
        .choices
        .iter()
        .filter(|choice| !f.request.pinned_media_ids.contains(&choice.media_id))
    {
        let row = candidates.iter().find(|row| {
            row["evidence"]["reference"] == choice.evidence_reference
        }).expect("Every selected low-ranked identity was visible in the initial packet");
        let stored = selected_rows
            .iter()
            .find(|candidate| {
                candidate.evidence.metadata.media_id == choice.media_id
            })
            .unwrap();
        assert_eq!(
            row["evidence"]["identity"],
            json!({
                "title":stored.evidence.metadata.title,
                "year":stored.evidence.metadata.year,
                "media_kind":"movie",
            })
        );
    }
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let request = DiscoveryComparisonRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: source.id,
        base_revision: operation.proposal_revision.unwrap(),
        profile: DiscoveryComparisonProfile::Hosted,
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
    let alternative = source_rows
        .iter()
        .find(|row| {
            row.judgment.as_ref().is_some_and(|judgment| {
                judgment.raw["criteria"][0]["evidence_sufficiency_probability"]
                    == 0.1
            }) && !parent
                .choices
                .iter()
                .any(|choice| choice.media_id == row.evidence.metadata.media_id)
        })
        .unwrap();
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
    let alternative_choice = child
        .choices
        .iter()
        .find(|choice| {
            choice.media_id == alternative.evidence.metadata.media_id
        })
        .unwrap();
    assert_eq!(alternative_choice.uncertain, None);
    let rationale = alternative_choice.selection_rationale.as_ref().unwrap();
    assert_eq!(rationale.version, 2);
    assert_eq!(rationale.caveat.as_deref(), Some(LUNA_CAVEAT));
    assert_eq!(
        serde_json::to_value(&rationale.basis).unwrap(),
        json!(["catalog"])
    );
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
            .all(|candidate| {
                if candidate["classification_available"] == false {
                    candidate["advisory_classifier"].is_null()
                } else {
                    candidate["advisory_classifier"]["calibrated"] == false
                }
            })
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
    let source_after = f
        .repository
        .evaluated_window(parent.id, 0, 48, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&source_after).unwrap(),
        serde_json::to_value(&source_rows).unwrap(),
        "source evidence and flags stay immutable"
    );
    let stored_parent = f
        .repository
        .read(&f.corpus, parent.id)
        .await
        .unwrap()
        .proposal
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&stored_parent).unwrap(),
        serde_json::to_vec(&parent).unwrap(),
        "comparison and Save preserve exact parent proposal bytes"
    );
    assert_eq!(
        stored_parent.evaluation.as_ref().unwrap().revision,
        parent.evaluation.as_ref().unwrap().revision
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn luna_comparison_metadata_change_blocks_correction_before_second_dispatch(
    pool: PgPool,
) {
    let (f, ordinary, parent, request) = parent(&pool).await;
    let source_rows = f
        .repository
        .evaluated_window(parent.id, 0, 48, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    let unselected = source_rows
        .iter()
        .find(|row| {
            !parent
                .choices
                .iter()
                .any(|choice| choice.media_id == row.evidence.metadata.media_id)
        })
        .unwrap();
    let luna = LunaProvider::new(vec![LunaStep::BadIdentity, LunaStep::Valid]);
    *luna.mutate_first.lock().unwrap() =
        Some((pool.clone(), unselected.evidence.metadata.media_id));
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
