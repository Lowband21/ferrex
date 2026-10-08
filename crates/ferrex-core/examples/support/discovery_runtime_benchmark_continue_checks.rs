// Actual manager Continue regression using explicitly fictitious source data.
// No remote retrieval, provider credentials or quality labels are involved.
use super::*;
use ferrex_core::{
    application::lab_selection::canonical_hash,
    database::repositories::semantic_discovery::EvaluatedCandidate,
    infra::intelligence::{
        DiscoveryCriterion, DiscoveryCriterionJudgment,
        DiscoveryMissingValueStatus, DiscoverySourceExcerpt, DiscoveryToolCall,
    },
};
use std::collections::HashMap;

struct ScriptedContinuation {
    phase: AtomicUsize,
    planning: AtomicUsize,
    selection: AtomicUsize,
    research: AtomicUsize,
    classification: AtomicUsize,
    target: Mutex<Option<String>>,
    research_by_identity: Mutex<HashMap<String, usize>>,
    classification_by_identity: Mutex<HashMap<String, usize>>,
    timestamp: String,
}
impl ScriptedContinuation {
    fn counts(&self) -> Value {
        json!({"planning":self.planning.load(Ordering::SeqCst),"selection":self.selection.load(Ordering::SeqCst),"research":self.research.load(Ordering::SeqCst),"classification":self.classification.load(Ordering::SeqCst),"classification_by_identity":self.classification_by_identity.lock().unwrap().clone()})
    }
    fn check_criteria(
        &self,
        criteria: &[DiscoveryCriterion],
    ) -> IntelligenceProviderResult<()> {
        if criteria.len() != 1
            || criteria[0].id != "mood"
            || criteria[0].question
                != "Does the overview support a reflective dramatic mood?"
            || !criteria[0].negative_criteria.is_empty()
            || criteria[0].scope != "the individual film"
            || criteria[0].required_fields != ["description"]
            || criteria[0].positive_criteria
                != ["An overview supports a reflective dramatic mood"]
        {
            return Err(IntelligenceProviderError::InvalidRequest {
                message: "Continue changed the exact scoped criterion contract"
                    .into(),
            });
        }
        Ok(())
    }
    fn sources(
        &self,
        identity: &str,
        indexes: std::ops::Range<usize>,
    ) -> Vec<DiscoverySourceExcerpt> {
        indexes.map(|index|DiscoverySourceExcerpt {
            url:format!("https://example.invalid/continue-instrumentation/{}/{index}",digest(identity.as_bytes())),
            excerpt:format!("Fictitious Continue instrumentation source {index}; no real factual claim or remote retrieval."),
            retrieved_at:self.timestamp.clone(),
        }).collect()
    }
}
fn final_response(
    value: Value,
    request: &DiscoveryChatTurnRequest,
) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
    IntelligenceJsonSchema::new(
        "scripted_continue_contract",
        request.response_schema.clone().unwrap_or_else(|| {
            // Scripted answer validation is local; tool-active planning has no
            // final provider response format on the untouched request.
            assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
            assert!(!request.tools.is_empty());
            ferrex_core::query::discovery_logic::query_plan_json_schema()
        }),
    )
    .validate(&value)?;
    let content = serde_json::to_string(&value).unwrap();
    Ok(DiscoveryChatTurnResponse {
        message: json!({"role":"assistant","content":content}),
        content: Some(content),
        tool_calls: vec![],
        model_snapshot: "scripted-continue-no-model".into(),
        response_model: "scripted-continue-no-model".into(),
        provider: "scripted".into(),
        usage: json!({"cost":0,"scripted":true}),
    })
}
#[async_trait]
impl DiscoveryPipelineProvider for ScriptedContinuation {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        let packet: Value = serde_json::from_str(
            request
                .messages
                .iter()
                .find(|message| message["role"] == "user")
                .unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        if request.stage == DiscoveryGenerationStage::Planning {
            let planning_ordinal = self.planning.fetch_add(1, Ordering::SeqCst);
            if self.phase.load(Ordering::SeqCst) != 0 || planning_ordinal >= 2 {
                return Err(IntelligenceProviderError::InvalidRequest {
                    message: "Continue unexpectedly replanned".into(),
                });
            }
            let expression = ferrex_core::query::expression::compile_builder(
                "eq('media_kind','movie') and era(1980,1989)",
            )
            .unwrap();
            if planning_ordinal == 0 {
                return scripted_expression_preview(
                    serde_json::to_value(&expression).unwrap(),
                );
            }
            verify_scripted_preview(
                &request.messages,
                &serde_json::to_value(&expression).unwrap(),
            )?;
            return final_response(
                json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[{"id":"mood","question":"Does the overview support a reflective dramatic mood?","scope":"the individual film","positive_criteria":["An overview supports a reflective dramatic mood"],"negative_criteria":[],"required_fields":["description"]}],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":10,"classification_disposition":"mixed","deterministic_filters":[{"id":"era","expression":expression}],"expression":{"op":"all","expressions":[{"op":"filter","id":"era"},{"op":"criterion","id":"mood"}]},"clause_mappings":[{"clause":packet["request"]["prompt"],"filter_ids":["era"],"criterion_ids":[]},{"clause":"a reflective dramatic mood","filter_ids":[],"criterion_ids":["mood"]}]}}),
                &request,
            );
        }
        let ordinal = self.selection.fetch_add(1, Ordering::SeqCst);
        if self.phase.load(Ordering::SeqCst) == 0 && ordinal == 0 {
            let candidates = packet["initial_candidates"].as_array().unwrap();
            if candidates.len() != 10
                || self.research.load(Ordering::SeqCst) != 10
                || self.classification.load(Ordering::SeqCst) != 10
            {
                return Err(IntelligenceProviderError::InvalidRequest {message:"Continue parent lacks complete initial semantic coverage".into()});
            }
            let uncertain: Vec<_> = candidates
                .iter()
                .filter(|candidate| candidate["uncertain"] == true)
                .collect();
            if uncertain.len() != 1 {
                return Err(IntelligenceProviderError::InvalidRequest {message:"Continue parent needs exactly one scripted uncertain identity".into()});
            }
            let call = DiscoveryToolCall {
                id: "parent-additional-research".into(),
                name: "candidate_research".into(),
                arguments: json!({"reference":uncertain[0]["evidence"]["reference"]}),
            };
            return Ok(DiscoveryChatTurnResponse {
                message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}}]}),
                content: None,
                tool_calls: vec![call],
                model_snapshot: "scripted-continue-no-model".into(),
                response_model: "scripted-continue-no-model".into(),
                provider: "scripted".into(),
                usage: json!({"cost":0,"scripted":true}),
            });
        }
        // Leaving every row under Also considered avoids injecting a taste
        // judgment. This test measures evidence continuity and stage counts.
        final_response(json!({"items":[]}), &request)
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.check_criteria(&request.criteria)?;
        self.classification.fetch_add(1, Ordering::SeqCst);
        *self
            .classification_by_identity
            .lock()
            .unwrap()
            .entry(request.identity.clone())
            .or_default() += 1;
        let phase = self.phase.load(Ordering::SeqCst);
        let target = self.target.lock().unwrap().clone().unwrap();
        if phase == 1
            || phase == 3
            || ((phase == 2 || phase == 4) && request.identity != target)
        {
            return Err(IntelligenceProviderError::InvalidRequest {message:"Unchanged/current Continue evidence dispatched an unnecessary classifier".into()});
        }
        let sufficient =
            if request.identity != target || phase == 2 || phase == 4 {
                0.9
            } else {
                0.2
            };
        let expected_sources = if request.identity == target && phase == 4 {
            9
        } else if request.identity == target && phase == 2 {
            8
        } else if request.identity == target
            && self.research_by_identity.lock().unwrap()[&target] > 1
        {
            7
        } else {
            2
        };
        if request.state["details"]["research_sources"]
            .as_array()
            .unwrap()
            .len()
            != expected_sources
        {
            return Err(IntelligenceProviderError::InvalidRequest {message:"Classifier did not receive the cumulative identity-bound source context".into()});
        }
        let criteria = request
            .criteria
            .iter()
            .map(|criterion| DiscoveryCriterionJudgment {
                criterion_id: criterion.id.clone(),
                match_probability: Some(0.9),
                evidence_sufficiency_probability: Some(sufficient),
                match_missing: DiscoveryMissingValueStatus::Present,
                evidence_missing: DiscoveryMissingValueStatus::Present,
                raw: json!({"scripted":true}),
            })
            .collect();
        Ok(DiscoveryClassificationResponse {
            identity: request.identity,
            query_plan_version: request.query_plan_version,
            rubric_revision: request.rubric_revision,
            evidence_hash: request.evidence_hash,
            model_snapshot: "scripted-continue-jev-no-model".into(),
            match_probability: Some(0.9),
            evidence_sufficient: Some(sufficient > 0.5),
            evidence_sufficiency_probability: Some(sufficient),
            match_missing: DiscoveryMissingValueStatus::Present,
            evidence_missing: DiscoveryMissingValueStatus::Present,
            criteria,
            raw: json!({"scripted":true}),
            usage: json!({"cost":0,"scripted":true}),
            calibrated: false,
        })
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.check_criteria(&request.criteria)?;
        self.research.fetch_add(1, Ordering::SeqCst);
        let mut target = self.target.lock().unwrap();
        let target = target
            .get_or_insert_with(|| request.identity.clone())
            .clone();
        let phase = self.phase.load(Ordering::SeqCst);
        let mut counts = self.research_by_identity.lock().unwrap();
        let count = counts.entry(request.identity.clone()).or_default();
        *count += 1;
        let indexes = if phase == 0 {
            if *count == 1 {
                0..2
            } else {
                if request.identity != target || *count != 2 {
                    return Err(IntelligenceProviderError::InvalidRequest {
                        message:
                            "Unexpected parent additional research identity"
                                .into(),
                    });
                }
                2..7
            }
        } else {
            if request.identity != target
                || phase == 3
                || request.state["details"]["research_sources"]
                    .as_array()
                    .unwrap()
                    .len()
                    != if phase == 4 { 9 } else { 7 }
            {
                return Err(IntelligenceProviderError::InvalidRequest {message:"Continue research lost fresh parent context or researched a supported row".into()});
            }
            match phase {
                1 => 2..7,
                2 => 7..8,
                4 => 8..9,
                _ => unreachable!(),
            }
        };
        Ok(DiscoveryResearchResponse {
            identity: request.identity.clone(),
            evidence_hash: request.evidence_hash,
            sources: self.sources(&request.identity, indexes),
            model_snapshot: "scripted-continue-research-no-model".into(),
            usage: json!({"cost":0,"scripted":true}),
            cached: false,
        })
    }
}
fn source_context(
    candidate: &EvaluatedCandidate,
) -> &[DiscoveryResearchSource] {
    &candidate
        .evidence
        .details
        .as_ref()
        .unwrap()
        .research_sources
}
fn same_source(
    left: &DiscoveryResearchSource,
    right: &DiscoveryResearchSource,
) -> bool {
    left.url == right.url
        && left.excerpt == right.excerpt
        && left.retrieved_at == right.retrieved_at
}
fn cache_key(
    plan: &DiscoveryQueryPlan,
    candidate: &EvaluatedCandidate,
) -> Result<String> {
    Ok(canonical_hash(&(
        &plan.semantic_criteria,
        candidate
            .evidence
            .details
            .as_ref()
            .unwrap()
            .structured_metadata
            .as_ref(),
    ))?)
}
pub(super) async fn run(
    pool: &PgPool,
    facts: &Facts,
    receipts: &Receipts,
    profile: DiscoveryPipelineProfile,
    facts_hash: &str,
) -> Result<()> {
    let mut case = facts
        .cases
        .iter()
        .find(|case| case.id == "era_exact")
        .ok_or("Continue check needs frozen era fixture")?
        .clone();
    case.id = "scripted_continue_research".into();
    case.prompt =
        "Ten movies released in the 1980s with a reflective dramatic mood"
            .into();
    let (corpus, access, library) = seed(pool, facts, &case).await?;
    let provider = Arc::new(ScriptedContinuation {
        phase: AtomicUsize::new(0),
        planning: AtomicUsize::new(0),
        selection: AtomicUsize::new(0),
        research: AtomicUsize::new(0),
        classification: AtomicUsize::new(0),
        target: Mutex::new(None),
        research_by_identity: Mutex::new(HashMap::new()),
        classification_by_identity: Mutex::new(HashMap::new()),
        timestamp: Utc::now().to_rfc3339(),
    });
    let repository = Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
    let runtime = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(SUPER_MODEL.into()),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        Arc::new(NoIncumbent),
    )
    .with_discovery_pipeline_provider(provider.clone());
    let request = DiscoveryRequest {
        request_id: Uuid::new_v4(),
        pipeline: DiscoveryPipelineOptions {
            planner_profile: profile,
            selector_profile: profile,
            classifier_enabled: true,
            max_evaluated_candidates: 64,
        },
        prompt: case.prompt,
        library_ids: vec![library],
        filters: HardFilters::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 10,
        use_watch_history: false,
        language: None,
    };
    let prepared = runtime
        .prepare_discovery(
            corpus.clone(),
            request,
            repository.clone(),
            access.clone(),
            None,
            false,
        )
        .await?;
    let parent = runtime.execute_discovery(prepared).await?;
    let parent_bytes = serde_json::to_vec(&parent)?;
    let mut rows = repository
        .evaluated_window(parent.id, 0, 96, DiscoveryConsideredSort::Title)
        .await?;
    if rows.len() != 10
        || provider.counts()["research"] != 11
        || provider.counts()["classification"] != 11
        || provider.counts()["planning"] != 2
        || provider.counts()["selection"] != 2
    {
        return Err("Continue parent stage coverage differs".into());
    }
    let target_identity = provider.target.lock().unwrap().clone().unwrap();
    let target = rows
        .iter()
        .find(|candidate| {
            serde_json::to_string(&candidate.evidence.metadata.media_id)
                .unwrap()
                == target_identity
        })
        .unwrap()
        .clone();
    if source_context(&target).len() != 7 || !target.uncertain {
        return Err("Parent did not accumulate seven sources for its unresolved identity".into());
    }
    let plan = parent.query_plan.as_ref().unwrap();
    let query_hash = cache_key(plan, &target)?;
    let full_cache = repository
        .cached_research(&target.evidence, &query_hash)
        .await?
        .unwrap();
    if serde_json::to_value(&full_cache)?
        != serde_json::to_value(source_context(&target))?
    {
        return Err("Actual new parent research did not cache its cumulative seven-source context".into());
    }
    // Recreate the historical pre-fix cache shape using the public cache seam.
    // The immutable proposal/evaluated parent rows remain untouched.
    let old_subset = source_context(&target)[2..].to_vec();
    repository
        .cache_research(&target.evidence, &query_hash, &old_subset)
        .await?;
    if repository
        .cached_research(&target.evidence, &query_hash)
        .await?
        .unwrap()
        .len()
        != 5
    {
        return Err("Historical subset fixture was not established".into());
    }
    let mut current = parent.clone();
    for phase in 1..=4 {
        provider.phase.store(phase, Ordering::SeqCst);
        let before = provider.counts();
        let previous = rows
            .iter()
            .find(|candidate| {
                candidate.evidence.metadata.media_id
                    == target.evidence.metadata.media_id
            })
            .unwrap()
            .clone();
        if phase == 4 {
            let mut cached = source_context(&previous).to_vec();
            let fresh = provider.sources(&target_identity, 8..9).remove(0);
            cached.push(DiscoveryResearchSource {
                binding: None,
                url: fresh.url,
                excerpt: fresh.excerpt,
                retrieved_at: fresh.retrieved_at,
            });
            for (index, date) in [
                (9, (Utc::now() - chrono::Duration::days(31)).to_rfc3339()),
                (
                    10,
                    (Utc::now() + chrono::Duration::minutes(10)).to_rfc3339(),
                ),
                (11, "not-a-date".into()),
            ] {
                let source = provider
                    .sources(&target_identity, index..index + 1)
                    .remove(0);
                cached.push(DiscoveryResearchSource {
                    binding: None,
                    url: source.url,
                    excerpt: source.excerpt,
                    retrieved_at: date,
                });
            }
            // The cache row itself is fresh. Per-source timestamps must still
            // reject expired, far-future and malformed snippets.
            repository
                .cache_research(&previous.evidence, &query_hash, &cached)
                .await?;
        }
        let operation = repository
            .operation_for_proposal(&corpus, current.id)
            .await?;
        let refinement = DiscoveryRefinementRequest {
            request_id: Uuid::new_v4(),
            base_proposal_id: current.id,
            base_revision: operation.proposal_revision.unwrap(),
            reviewed_media_ids: None,
            continue_evaluation: true,
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: DiscoveryRefinementTarget::Results,
                instruction:
                    "Continue the same accepted query and evidence evaluation."
                        .into(),
            },
            keep_media_ids: vec![],
            exclude_media_ids: vec![],
        };
        let (request, context) = repository
            .prepare_refinement_request(&corpus, refinement)
            .await?;
        let prepared = runtime
            .prepare_discovery_with_refinement(
                corpus.clone(),
                request,
                repository.clone(),
                access.clone(),
                None,
                false,
                Some(context),
            )
            .await?;
        current = runtime.execute_discovery(prepared).await?;
        let next = repository
            .evaluated_window(current.id, 0, 96, DiscoveryConsideredSort::Title)
            .await?;
        let latest = next
            .iter()
            .find(|candidate| {
                candidate.evidence.metadata.media_id
                    == target.evidence.metadata.media_id
            })
            .unwrap();
        let after = provider.counts();
        let expected_research = usize::from(phase != 3);
        let expected_classification = usize::from(phase == 2 || phase == 4);
        if next.len() != 10
            || after["planning"] != before["planning"]
            || after["research"].as_u64().unwrap()
                - before["research"].as_u64().unwrap()
                != expected_research as u64
            || after["classification"].as_u64().unwrap()
                - before["classification"].as_u64().unwrap()
                != expected_classification as u64
            || after["selection"].as_u64().unwrap()
                - before["selection"].as_u64().unwrap()
                != 1
        {
            return Err("Continue dispatched unnecessary planning/research/classification work".into());
        }
        let expected_sources = match phase {
            1 => 7,
            4 => 9,
            _ => 8,
        };
        if source_context(latest).len() != expected_sources
            || source_context(&previous).iter().any(|source| {
                !source_context(latest)
                    .iter()
                    .any(|next| same_source(source, next))
            })
            || latest.judgment.as_ref().unwrap().evidence_hash
                != latest.evidence_hash
            || latest.judgment.as_ref().unwrap().media_id
                != target.evidence.metadata.media_id
        {
            return Err("Continue dropped parent context or failed exact judgment rebinding".into());
        }
        let latest_judgment = latest.judgment.as_ref().unwrap();
        if serde_json::to_value(&current.query_plan)?
            != serde_json::to_value(&parent.query_plan)?
            || latest_judgment.query_plan_version != plan.version
            || latest_judgment.rubric_revision != "ferrex_semantic_noul_v1"
            || latest_judgment.raw["criteria_hash"]
                != canonical_hash(&plan.semantic_criteria)?
        {
            return Err(
                "Continue changed its immutable scoped plan/judgment binding"
                    .into(),
            );
        }
        if phase != 2 && phase != 4 {
            let mut expected = previous.judgment.clone().unwrap();
            expected.evidence_hash = latest.evidence_hash.clone();
            if serde_json::to_value(&expected)?
                != serde_json::to_value(latest_judgment)?
            {
                return Err("Unchanged source content did not retain the exact prior advisory judgment".into());
            }
        }
        let history_growth = usize::from(phase == 2 || phase == 4);
        if latest.judgment_history.len()
            != previous.judgment_history.len() + history_growth
            || latest.uncertain != (phase == 1)
        {
            return Err("Continue retired an unchanged judgment or retained a stale changed-source judgment".into());
        }
        for prior in rows.iter().filter(|candidate| {
            candidate.evidence.metadata.media_id
                != target.evidence.metadata.media_id
        }) {
            let supported = next
                .iter()
                .find(|candidate| {
                    candidate.evidence.metadata.media_id
                        == prior.evidence.metadata.media_id
                })
                .unwrap();
            if supported.uncertain
                || serde_json::to_value(source_context(supported))?
                    != serde_json::to_value(source_context(prior))?
                || supported.judgment_history.len()
                    != prior.judgment_history.len()
            {
                return Err("Supported Continue row was needlessly changed/reclassified".into());
            }
        }
        let cached = repository
            .cached_research(&latest.evidence, &query_hash)
            .await?
            .unwrap();
        if serde_json::to_value(&cached)?
            != serde_json::to_value(source_context(latest))?
        {
            return Err(
                "Continue cache did not preserve cumulative fresh sources"
                    .into(),
            );
        }
        let persisted_parent = repository
            .operation_for_proposal(&corpus, parent.id)
            .await?
            .record
            .proposal
            .unwrap();
        if serde_json::to_vec(&persisted_parent)? != parent_bytes {
            return Err("Continue changed its immutable parent proposal".into());
        }
        receipts.write(json!({"type":"scripted_continue_research_check","phase":phase,"scenario":match phase {1=>"historical_subset_same_sources",2=>"new_source_reclassifies_once",3=>"supported_repeat_reuses_all",_=>"fresh_cache_counterevidence_retires_once"},"scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"historical_cache_subset_count":5,"parent_source_count":7,"source_count":expected_sources,"counts_before":before,"counts_after":after,"parent_immutable":true,"invalid_source_dates_rejected":if phase==4 {3} else {0},"target_candidate":latest,"proposal":current}))?;
        rows = next;
    }
    Ok(())
}
