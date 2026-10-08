// Populated-parent Continue regression through the production manager and DB.
// All source snippets and provider answers are explicitly fictitious control
// data. This measures continuity/authority, never recommendation quality.
use super::*;
use ferrex_core::{
    application::lab_selection::canonical_hash,
    database::repositories::semantic_discovery::EvaluatedCandidate,
    database::repository_ports::intelligence::{
        IntelligenceRepository, IntelligenceRunCreate,
        IntelligenceRunKind as AuditRunKind, IntelligenceRunListFilter,
        IntelligenceRunStatus as AuditRunStatus, IntelligenceRunUpdate,
    },
    error::MediaError,
    infra::intelligence::{
        DiscoveryCriterion, DiscoveryCriterionJudgment,
        DiscoveryMissingValueStatus, DiscoverySourceExcerpt,
    },
};

struct PopulatedContinuation {
    phase: AtomicUsize,
    planning: AtomicUsize,
    selection: AtomicUsize,
    phase_selection: AtomicUsize,
    research: AtomicUsize,
    classification: AtomicUsize,
    target_identity: Mutex<Option<String>>,
    target_title: Mutex<Option<String>>,
    addition_title: Mutex<Option<String>>,
    timestamp: String,
}
impl PopulatedContinuation {
    fn counts(&self) -> Value {
        json!({"planning":self.planning.load(Ordering::SeqCst),"selection":self.selection.load(Ordering::SeqCst),"research":self.research.load(Ordering::SeqCst),"classification":self.classification.load(Ordering::SeqCst)})
    }
    fn check_criteria(
        &self,
        criteria: &[DiscoveryCriterion],
    ) -> IntelligenceProviderResult<()> {
        if criteria.len() != 1
            || criteria[0].id != "mood"
            || criteria[0].question
                != "Does the overview support a reflective dramatic mood?"
            || criteria[0].scope != "the individual film"
            || criteria[0].positive_criteria
                != ["An overview supports a reflective dramatic mood"]
            || !criteria[0].negative_criteria.is_empty()
            || criteria[0].required_fields != ["description"]
        {
            return Err(IntelligenceProviderError::InvalidRequest {
                message: "Populated Continue changed the scoped criterion"
                    .into(),
            });
        }
        Ok(())
    }
    fn source(&self, identity: &str, index: usize) -> DiscoverySourceExcerpt {
        DiscoverySourceExcerpt {
            url: format!(
                "https://example.invalid/populated-continue/{}/{index}",
                digest(identity.as_bytes())
            ),
            excerpt: format!(
                "Fictitious populated Continue instrumentation source {index}; no factual claim or remote retrieval."
            ),
            retrieved_at: self.timestamp.clone(),
        }
    }
}

fn final_reply(
    value: Value,
    request: &DiscoveryChatTurnRequest,
) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
    IntelligenceJsonSchema::new(
        "scripted_populated_continue",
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
        model_snapshot: "scripted-populated-continue-no-model".into(),
        response_model: "scripted-populated-continue-no-model".into(),
        provider: "scripted".into(),
        usage: json!({"cost":0,"scripted":true}),
    })
}
fn selected_item(candidate: &Value) -> Value {
    let title = candidate["evidence"]["identity"]["title"].as_str().unwrap();
    json!({
        "reference":candidate["evidence"]["reference"],
        "identity":candidate["evidence"]["identity"],
        "evidence_fields":["year","summary"],
        "rationale":format!("For {title}, this scripted selection connects the requested release decade with the separately evaluated reflective mood. The reason is qualified advisory interpretation, distinct from catalog facts, and makes no real quality claim.")
    })
}
#[async_trait]
impl DiscoveryPipelineProvider for PopulatedContinuation {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        let packet: Value = serde_json::from_str(
            request
                .messages
                .iter()
                .find(|m| m["role"] == "user")
                .unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let phase = self.phase.load(Ordering::SeqCst);
        if request.stage == DiscoveryGenerationStage::Planning {
            let ordinal = self.planning.fetch_add(1, Ordering::SeqCst);
            if !matches!(phase, 0 | 3)
                || (phase == 0 && ordinal >= 2)
                || (phase == 3 && !(2..4).contains(&ordinal))
            {
                return Err(IntelligenceProviderError::InvalidRequest {
                    message: "Continue unexpectedly replanned".into(),
                });
            }
            let expression = ferrex_core::query::expression::compile_builder(
                "eq('media_kind','movie') and era(1980,1989)",
            )
            .unwrap();
            if ordinal % 2 == 0 {
                return scripted_expression_preview(
                    serde_json::to_value(&expression).unwrap(),
                );
            }
            verify_scripted_preview(
                &request.messages,
                &serde_json::to_value(&expression).unwrap(),
            )?;
            return final_reply(
                json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[{"id":"mood","question":"Does the overview support a reflective dramatic mood?","scope":"the individual film","positive_criteria":["An overview supports a reflective dramatic mood"],"negative_criteria":[],"required_fields":["description"]}],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":10,"classification_disposition":"mixed","deterministic_filters":[{"id":"era","expression":expression}],"expression":{"op":"all","expressions":[{"op":"filter","id":"era"},{"op":"criterion","id":"mood"}]},"clause_mappings":[{"clause":packet["request"]["prompt"],"filter_ids":["era"],"criterion_ids":[]},{"clause":"a reflective dramatic mood","filter_ids":[],"criterion_ids":["mood"]}]}}),
                &request,
            );
        }
        self.selection.fetch_add(1, Ordering::SeqCst);
        let ordinal = self.phase_selection.fetch_add(1, Ordering::SeqCst);
        if matches!(phase, 5 | 6) {
            return Err(IntelligenceProviderError::InvalidRequest {
                message: "A lost-support Continue reached final selection"
                    .into(),
            });
        }
        let candidates = packet["initial_candidates"].as_array().unwrap();
        let mut selected = Vec::new();
        if phase == 0 && ordinal == 0 {
            if candidates.len() != 10
                || self.research.load(Ordering::SeqCst) != 10
                || self.classification.load(Ordering::SeqCst) != 10
            {
                return Err(IntelligenceProviderError::InvalidRequest {
                    message: "Parent needs complete ten-row semantic coverage"
                        .into(),
                });
            }
            let target = self.target_title.lock().unwrap().clone().unwrap();
            let mut ordered: Vec<_> = candidates.iter().collect();
            // Include the qualified aggregate-insufficient row among the eight
            // accepted choices, independent of the retrieval's row ordering.
            ordered
                .sort_by_key(|c| c["evidence"]["identity"]["title"] != target);
            selected.extend(ordered.into_iter().take(8).map(selected_item));
        } else if matches!(phase, 2 | 3) {
            let title = self.addition_title.lock().unwrap().clone().unwrap();
            selected.extend(
                candidates
                    .iter()
                    .filter(|c| c["evidence"]["identity"]["title"] == title)
                    .map(selected_item),
            );
        }
        // Phases 1/4/7 omit every prior selection. Phase 2 names only a new
        // candidate, likewise omitting all eight retained choices.
        final_reply(json!({"items":selected}), &request)
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.check_criteria(&request.criteria)?;
        self.research.fetch_add(1, Ordering::SeqCst);
        // Research jobs are parallel. Bind the identity/title pair under one
        // lock so the first two jobs cannot choose different target halves.
        let mut target = self.target_identity.lock().unwrap();
        if target.is_none() {
            *self.target_title.lock().unwrap() = Some(
                request.state["identity"]["title"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
            *target = Some(request.identity.clone());
        }
        drop(target);
        let phase = self.phase.load(Ordering::SeqCst);
        if !matches!(phase, 0 | 3)
            && (phase < 5
                || request.identity
                    != self.target_identity.lock().unwrap().clone().unwrap())
        {
            return Err(IntelligenceProviderError::InvalidRequest {
                message: "Unchanged supported Continue needlessly researched"
                    .into(),
            });
        }
        let index = if phase >= 5 { phase } else { 0 };
        Ok(DiscoveryResearchResponse {
            identity: request.identity.clone(),
            evidence_hash: request.evidence_hash,
            sources: vec![self.source(&request.identity, index)],
            model_snapshot: "scripted-populated-continue-research".into(),
            usage: json!({"cost":0,"scripted":true}),
            cached: false,
        })
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.check_criteria(&request.criteria)?;
        self.classification.fetch_add(1, Ordering::SeqCst);
        let phase = self.phase.load(Ordering::SeqCst);
        let target = request.identity
            == self.target_identity.lock().unwrap().clone().unwrap();
        if !matches!(phase, 0 | 3) && (phase < 5 || !target) {
            return Err(IntelligenceProviderError::InvalidRequest {
                message: "Unchanged supported Continue needlessly classified"
                    .into(),
            });
        }
        let (probability, sufficiency) = match (phase, target) {
            (5 | 7, true) => (0.1, 0.9), // False with sufficient evidence.
            (6, true) => (0.9, 0.2),     // Unknown, never a confident negative.
            (_, true) => (0.51, 0.55),   // True with a qualified aggregate.
            _ => (0.9, 0.9),
        };
        let criteria = request
            .criteria
            .iter()
            .map(|c| DiscoveryCriterionJudgment {
                criterion_id: c.id.clone(),
                match_probability: Some(probability),
                evidence_sufficiency_probability: Some(sufficiency),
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
            model_snapshot: "scripted-populated-continue-classifier".into(),
            match_probability: Some(if target { 0.5 } else { 0.9 }),
            evidence_sufficient: Some(!target),
            evidence_sufficiency_probability: Some(if target {
                0.48
            } else {
                0.9
            }),
            match_missing: DiscoveryMissingValueStatus::Present,
            evidence_missing: DiscoveryMissingValueStatus::Present,
            criteria,
            raw: json!({"scripted":true}),
            usage: json!({"cost":0,"scripted":true}),
            calibrated: false,
        })
    }
}

fn choice_ids(proposal: &DiscoveryProposal) -> Vec<MediaID> {
    proposal
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .collect()
}
fn sources(candidate: &EvaluatedCandidate) -> &[DiscoveryResearchSource] {
    &candidate
        .evidence
        .details
        .as_ref()
        .unwrap()
        .research_sources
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
fn check_retained(
    parent: &DiscoveryProposal,
    child: &DiscoveryProposal,
    ids: &[MediaID],
) -> Result<()> {
    let retained: Vec<_> = child
        .choices
        .iter()
        .filter(|c| ids.contains(&c.media_id))
        .collect();
    if retained.iter().map(|c| c.media_id).collect::<Vec<_>>() != ids {
        return Err("Continue lost or reordered retained choices".into());
    }
    for choice in retained {
        let prior = parent
            .choices
            .iter()
            .find(|c| c.media_id == choice.media_id)
            .unwrap();
        if choice.title != prior.title
            || serde_json::to_vec(&choice.selection_rationale)?
                != serde_json::to_vec(&prior.selection_rationale)?
        {
            return Err(
                "Continue changed retained identity or reason bytes/version"
                    .into(),
            );
        }
    }
    Ok(())
}

// Bounded existing audit read proves a rejected submission did not create the
// run reservation used by the real handler. No new SQL surface is introduced.
async fn audit_run_ids(
    store: &PostgresIntelligenceRepository,
    corpus: &AuthorizedCorpus,
) -> Result<Vec<Uuid>> {
    let rows = store
        .list_runs(IntelligenceRunListFilter {
            user_id: Some(corpus.account_id()),
            limit: 64,
            ..Default::default()
        })
        .await?;
    if rows.len() >= 64 {
        return Err(
            "Early rejection audit exceeded its exact bounded window".into()
        );
    }
    let mut ids: Vec<_> = rows.into_iter().map(|row| row.run_id).collect();
    ids.sort();
    Ok(ids)
}

fn empty_continue_request(
    base: &DiscoveryProposal,
    revision: &str,
) -> DiscoveryRefinementRequest {
    DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: base.id,
        base_revision: revision.into(),
        reviewed_media_ids: None,
        continue_evaluation: true,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: String::new(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
    }
}

async fn rejected_submission(
    repository: &SemanticDiscoveryRepository,
    store: &PostgresIntelligenceRepository,
    corpus: &AuthorizedCorpus,
    provider: &PopulatedContinuation,
    receipts: &Receipts,
    facts_hash: &str,
    scenario: &str,
    request: DiscoveryRefinementRequest,
    expected_error: &str,
) -> Result<()> {
    let audit_before = audit_run_ids(store, corpus).await?;
    let counts_before = provider.counts();
    let parent_before = repository
        .operation_for_proposal(corpus, request.base_proposal_id)
        .await?;
    let stored_parent = parent_before
        .record
        .proposal
        .as_ref()
        .ok_or("Rejected-command fixture lost its stored parent")?;
    if parent_before.record.proposal_id != request.base_proposal_id
        || stored_parent.id != parent_before.record.proposal_id
        || stored_parent.run_id != parent_before.record.run_id
        || stored_parent.request.request_id != parent_before.request_id
    {
        return Err("Early rejection fixture started from mismatched operation identity".into());
    }
    if repository
        .lookup_refinement(corpus, &request)
        .await?
        .is_some()
    {
        return Err(
            "Rejected-command fixture reused a reserved request identity"
                .into(),
        );
    }
    // This is the handler's real first preparation seam, before it can call
    // manager.prepare_discovery_with_refinement and reserve provider work.
    let error =
        match repository
            .prepare_refinement_request(corpus, request.clone())
            .await
        {
            Err(error) => error,
            Ok(_) => return Err(format!(
                "Invalid {scenario} reached the manager reservation boundary"
            )
            .into()),
        };
    if !matches!(error, MediaError::InvalidMedia(_) | MediaError::Conflict(_))
        || !error.to_string().contains(expected_error)
    {
        return Err(format!("Unrelated {scenario} rejection: {error}").into());
    }
    let audit_after = audit_run_ids(store, corpus).await?;
    let counts_after = provider.counts();
    let parent_after = repository
        .operation_for_proposal(corpus, request.base_proposal_id)
        .await?;
    if audit_before != audit_after
        || counts_before != counts_after
        || repository
            .lookup_refinement(corpus, &request)
            .await?
            .is_some()
        || serde_json::to_vec(&parent_before)?
            != serde_json::to_vec(&parent_after)?
    {
        return Err("Rejected refinement reserved/dispatched work or changed its parent".into());
    }
    receipts.write(json!({
        "type":"scripted_continue_submission_check", "scenario":scenario,
        "scripted":true,"paid_dispatch":false,"quality_measured":false,
        "facts_sha256":facts_hash,"request":request,"rejection":error.to_string(),
        "counts_before":counts_before,"counts_after":counts_after,
        "audit_run_ids_before":audit_before,"audit_run_ids_after":audit_after,
        "new_audit_runs":0,"refinement_operation_reserved":false,
        "provider_dispatched":false,"parent_immutable":true,"parent_operation_identity_checked":true,
        "boundary":"Real repository preparation rejects before the handler's manager reservation seam; malformed evaluation controls keep explicit pipeline configuration and are not provider-quality evidence."
    }))?;
    Ok(())
}

async fn stored_noncontinuable_parent(
    repository: &SemanticDiscoveryRepository,
    store: &PostgresIntelligenceRepository,
    corpus: &AuthorizedCorpus,
    parent: &DiscoveryProposal,
    scenario: &str,
) -> Result<DiscoveryProposal> {
    // Seed a historical stored state through existing ports. The original
    // actual-manager parent, provider counters and its evaluated rows remain
    // immutable. Each control gets a distinct completed audit and proposal.
    let mut historical = parent.clone();
    historical.id = Uuid::new_v4();
    historical.request.request_id = Uuid::new_v4();
    match scenario {
        "missing_plan_empty_continue" => historical.query_plan = None,
        "missing_evaluation_empty_continue" => historical.evaluation = None,
        "mismatched_plan_binding_empty_continue" => {
            historical.evaluation.as_mut().unwrap().query_plan_revision =
                "scripted-mismatched-plan-binding".into();
        }
        _ => return Err("Unknown historical Continue control".into()),
    }
    let run_id = store
        .create_run(IntelligenceRunCreate {
            run_id: None,
            run_kind: AuditRunKind::Recommend,
            library_id: None,
            user_id: Some(corpus.account_id()),
            media_id: None,
            idempotency_key: None,
            provider_name: Some("scripted-historical-seed-no-provider".into()),
            model_name: None,
            request_hash: None,
            prompt_excerpt: Some("Stored historical Continue control".into()),
            metadata: json!({"scripted":true,"paid_dispatch":false,"fixture_seed":scenario}),
        })
        .await?;
    historical.run_id = run_id;
    repository
        .reserve(historical.id, run_id, corpus, &historical.request, false)
        .await?;
    repository
        .finish(historical.id, Some(&historical), None, false)
        .await?;
    store
        .update_run(
            run_id,
            IntelligenceRunUpdate {
                status: Some(AuditRunStatus::Succeeded),
                finished_at: Some(Utc::now()),
                ..Default::default()
            },
        )
        .await?;
    let seeded = repository
        .operation_for_proposal(corpus, historical.id)
        .await?;
    let saved = seeded
        .record
        .proposal
        .as_ref()
        .ok_or("Historical control lost its stored proposal")?;
    if seeded.request_id != historical.request.request_id
        || seeded.record.proposal_id != historical.id
        || seeded.record.run_id != run_id
        || saved.id != historical.id
        || saved.run_id != run_id
        || saved.request.request_id != historical.request.request_id
    {
        return Err("Stored historical Continue control has inconsistent operation/proposal/run identity".into());
    }
    Ok(historical)
}

async fn save_exact_reviewed(
    pool: &PgPool,
    repository: &SemanticDiscoveryRepository,
    corpus: &AuthorizedCorpus,
    proposal: &DiscoveryProposal,
    ids: &[MediaID],
    title: &str,
) -> Result<Value> {
    let operation = repository
        .operation_for_proposal(corpus, proposal.id)
        .await?;
    let collection = LiveCollectionRepository::new(pool.clone())
        .create_from_proposal(
            corpus,
            CreateLiveCollectionFromProposalRequest {
                request_id: Uuid::new_v4(),
                authority: operation.authority,
                proposal_id: proposal.id,
                proposal_revision: operation.proposal_revision.unwrap(),
                evidence_revision: proposal
                    .evaluation
                    .as_ref()
                    .map(|e| e.revision.clone()),
                reviewed_media_ids: ids.to_vec(),
                rule: operation.rule,
                title: title.into(),
                refresh_interval_minutes: 60,
                automatic: false,
                pinned_media_ids: vec![],
                excluded_media_ids: vec![],
            },
        )
        .await?;
    if collection.members != ids {
        return Err(
            "Continue Save changed its exact reviewed identities/order".into(),
        );
    }
    Ok(serde_json::to_value(collection)?)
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
        .find(|c| c.id == "era_exact")
        .ok_or("Populated Continue needs frozen era fixture")?
        .clone();
    case.id = "scripted_populated_continue".into();
    case.prompt =
        "Ten movies released in the 1980s with a reflective dramatic mood"
            .into();
    let (corpus, access, library) = seed(pool, facts, &case).await?;
    let provider = Arc::new(PopulatedContinuation {
        phase: AtomicUsize::new(0),
        planning: AtomicUsize::new(0),
        selection: AtomicUsize::new(0),
        phase_selection: AtomicUsize::new(0),
        research: AtomicUsize::new(0),
        classification: AtomicUsize::new(0),
        target_identity: Mutex::new(None),
        target_title: Mutex::new(None),
        addition_title: Mutex::new(None),
        timestamp: Utc::now().to_rfc3339(),
    });
    let repository = Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
    let audit_store =
        Arc::new(PostgresIntelligenceRepository::new(pool.clone()));
    let runtime = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "openrouter".into(),
            default_model: Some(SUPER_MODEL.into()),
            ..Default::default()
        },
        audit_store.clone(),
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
    let parent_ids = choice_ids(&parent);
    let parent_rows = repository
        .evaluated_window(parent.id, 0, 96, DiscoveryConsideredSort::Title)
        .await?;
    let parent_rows_bytes = serde_json::to_vec(&parent_rows)?;
    let target_identity =
        provider.target_identity.lock().unwrap().clone().unwrap();
    let target = parent_rows
        .iter()
        .find(|row| {
            serde_json::to_string(&row.evidence.metadata.media_id).unwrap()
                == target_identity
        })
        .unwrap();
    let target_id = target.evidence.metadata.media_id;
    let omitted: Vec<_> = parent_rows
        .iter()
        .filter(|row| !parent_ids.contains(&row.evidence.metadata.media_id))
        .collect();
    if parent_ids.len() != 8
        || parent_rows.len() != 10
        || omitted.len() != 2
        || !parent_ids.contains(&target_id)
        || !parent.request.pinned_media_ids.is_empty()
        || parent.choices.iter().any(|c| {
            c.selection_rationale.as_ref().is_none_or(|r| {
                r.version != 1 || r.text.split_whitespace().count() < 20
            })
        })
        || target.uncertain
        || target.judgment.as_ref().unwrap().evidence_sufficient != Some(false)
        || target.judgment.as_ref().unwrap().raw["criteria"][0]["match_probability"]
            != json!(0.51)
        || target.judgment.as_ref().unwrap().raw["criteria"][0]["evidence_sufficiency_probability"]
            != json!(0.55)
    {
        return Err("Populated parent lacks eight authored qualified supported picks without user Keeps".into());
    }
    let added_id = omitted[0].evidence.metadata.media_id;
    *provider.addition_title.lock().unwrap() =
        Some(omitted[0].evidence.metadata.title.clone());
    let plan = parent.query_plan.as_ref().unwrap();
    let query_hash = cache_key(plan, target)?;
    let operation = repository
        .operation_for_proposal(&corpus, parent.id)
        .await?;
    let revision = operation.proposal_revision.as_deref().unwrap();
    for scenario in [
        "ordinary_empty_refine",
        "stale_revision_empty_continue",
        "foreign_identity_empty_continue",
        "retained_exclusion_empty_continue",
    ] {
        let mut invalid = empty_continue_request(&parent, revision);
        let expected_error = match scenario {
            "ordinary_empty_refine" => {
                invalid.continue_evaluation = false;
                invalid.steering.instruction = " \t\n".into();
                "Invalid refinement instruction or decisions"
            }
            "stale_revision_empty_continue" => {
                invalid.base_revision =
                    "scripted-stale-proposal-revision".into();
                "Refinement parent changed"
            }
            "foreign_identity_empty_continue" => {
                invalid.reviewed_media_ids =
                    Some(vec![MediaID::Movie(MovieID(Uuid::new_v4()))]);
                "Reviewed membership is outside this evaluation snapshot"
            }
            _ => {
                invalid.exclude_media_ids = vec![parent_ids[0]];
                "An exclusion cannot discard a retained reviewed result"
            }
        };
        rejected_submission(
            &repository,
            &audit_store,
            &corpus,
            &provider,
            receipts,
            facts_hash,
            scenario,
            invalid,
            expected_error,
        )
        .await?;
    }
    // Decode malformed wire before any typed request can reach repository or
    // manager preparation. A missing/null pipeline is not a session variant.
    let audit_before = audit_run_ids(&audit_store, &corpus).await?;
    let counts_before = provider.counts();
    let parent_operation_bytes = serde_json::to_vec(&operation)?;
    let mut wire_rejections = Vec::new();
    for null in [false, true] {
        for kind in ["request", "rule", "proposal"] {
            let mut wire = match kind {
                "request" => serde_json::to_value(&parent.request)?,
                "rule" => serde_json::to_value(&operation.rule)?,
                _ => serde_json::to_value(&parent)?,
            };
            let config = if kind == "proposal" {
                wire["request"].as_object_mut().unwrap()
            } else {
                wire.as_object_mut().unwrap()
            };
            if null {
                config.insert("pipeline".into(), Value::Null);
            } else {
                config.remove("pipeline");
            }
            let error = match kind {
                "request" => {
                    serde_json::from_value::<DiscoveryRequest>(wire).err()
                }
                "rule" => serde_json::from_value::<DiscoveryRule>(wire).err(),
                _ => serde_json::from_value::<DiscoveryProposal>(wire).err(),
            }
            .ok_or(
                "Missing/null pipeline was admitted as a typed discovery value",
            )?;
            wire_rejections.push(json!({"kind":kind,"pipeline":if null {"null"} else {"missing"},"rejection":error.to_string()}));
        }
    }
    let audit_after = audit_run_ids(&audit_store, &corpus).await?;
    let counts_after = provider.counts();
    let parent_after = repository
        .operation_for_proposal(&corpus, parent.id)
        .await?;
    if audit_before != audit_after
        || counts_before != counts_after
        || parent_operation_bytes != serde_json::to_vec(&parent_after)?
    {
        return Err(
            "Wire rejection reserved work or changed the typed parent".into()
        );
    }
    receipts.write(json!({
        "type":"scripted_continue_submission_check","scenario":"missing_or_null_pipeline_wire_rejected",
        "scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,
        "wire_rejection_count":6,"wire_rejections":wire_rejections,
        "counts_before":counts_before,"counts_after":counts_after,
        "audit_run_ids_before":audit_before,"audit_run_ids_after":audit_after,
        "new_audit_runs":0,"refinement_operation_reserved":false,"provider_dispatched":false,
        "parent_immutable":true,"parent_operation_identity_checked":true,
        "boundary":"Required pipeline decoding rejects before typed preparation, audit reservation or provider dispatch."
    }))?;
    for scenario in [
        "missing_plan_empty_continue",
        "missing_evaluation_empty_continue",
        "mismatched_plan_binding_empty_continue",
    ] {
        let historical = stored_noncontinuable_parent(
            &repository,
            &audit_store,
            &corpus,
            &parent,
            scenario,
        )
        .await?;
        let historical_operation = repository
            .operation_for_proposal(&corpus, historical.id)
            .await?;
        let invalid = empty_continue_request(
            &historical,
            historical_operation.proposal_revision.as_deref().unwrap(),
        );
        rejected_submission(
            &repository,
            &audit_store,
            &corpus,
            &provider,
            receipts,
            facts_hash,
            scenario,
            invalid,
            "matching saved evaluation to continue",
        )
        .await?;
    }
    for phase in 1..=7 {
        provider.phase.store(phase, Ordering::SeqCst);
        provider.phase_selection.store(0, Ordering::SeqCst);
        let before = provider.counts();
        if phase >= 5 {
            // Add one genuinely different, fresh identity-bound source through
            // the public cache seam. Runtime must merge it, retire/reclassify
            // the prior answer, then enforce the current full Boolean result.
            let fresh = provider.source(&target_identity, phase);
            let mut changed = sources(target).to_vec();
            changed.push(DiscoveryResearchSource {
                binding: None,
                url: fresh.url,
                excerpt: fresh.excerpt,
                retrieved_at: fresh.retrieved_at,
            });
            repository
                .cache_research(&target.evidence, &query_hash, &changed)
                .await?;
        }
        let reviewed = if phase == 4 {
            let mut ids = parent_ids[..7].to_vec();
            ids.push(added_id);
            Some(ids)
        } else {
            None
        };
        let refinement = DiscoveryRefinementRequest {
            request_id: Uuid::new_v4(),
            base_proposal_id: parent.id,
            base_revision: operation.proposal_revision.clone().unwrap(),
            reviewed_media_ids: reviewed.clone(),
            continue_evaluation: phase != 3,
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: DiscoveryRefinementTarget::Results,
                instruction: if phase == 1 {
                    // Exact UI request: Continue supplies no new instruction.
                    String::new()
                } else if phase == 2 {
                    // Empty after trimming is the same Continue intent.
                    " \t\n".into()
                } else if phase == 3 {
                    "Replace the results using the same scoped criterion."
                        .into()
                } else {
                    "Continue the same accepted query and evidence evaluation."
                        .into()
                },
            },
            keep_media_ids: if phase == 7 { vec![target_id] } else { vec![] },
            exclude_media_ids: vec![],
        };
        let ui_instruction = refinement.steering.instruction.clone();
        let (request, context) = repository
            .prepare_refinement_request(&corpus, refinement)
            .await?;
        let expected_retained =
            reviewed.clone().unwrap_or_else(|| parent_ids.clone());
        if context.request.steering.instruction != ui_instruction
            || phase != 3 && context.retained_media_ids != expected_retained
            || phase == 3 && !context.retained_media_ids.is_empty()
            || context.request.keep_media_ids
                != if phase == 7 { vec![target_id] } else { vec![] }
        {
            return Err("Continue/Refine changed reviewed membership or conflated retention with explicit Keeps".into());
        }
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
        let child_id = prepared.proposal_id;
        let outcome = runtime.execute_discovery(prepared).await;
        let mut saved = None;
        let child = match outcome {
            Err(MediaError::Conflict(message)) if matches!(phase,5|6) => {
                if !message.contains("Current evidence no longer supports a retained Continue result") {
                    return Err(format!("Unrelated Continue conflict: {message}").into());
                }
                None
            },
            Err(error) => return Err(error.into()),
            Ok(_) if matches!(phase,5|6) => return Err("Lost-support Continue silently retained or replaced a prior True selection".into()),
            Ok(child) => Some(child),
        };
        let current_rows = repository
            .evaluated_window(child_id, 0, 96, DiscoveryConsideredSort::Title)
            .await?;
        let current_target = current_rows
            .iter()
            .find(|row| row.evidence.metadata.media_id == target_id)
            .unwrap();
        let after = provider.counts();
        if phase != 3 {
            let expected_new = u64::from(phase >= 5);
            if after["planning"] != before["planning"]
                || after["research"].as_u64().unwrap()
                    - before["research"].as_u64().unwrap()
                    != expected_new
                || after["classification"].as_u64().unwrap()
                    - before["classification"].as_u64().unwrap()
                    != expected_new
            {
                return Err("Continue changed plan or needlessly reran unchanged supported evidence".into());
            }
        } else if after["planning"].as_u64().unwrap()
            - before["planning"].as_u64().unwrap()
            != 2
        {
            return Err("Ordinary Refine did not execute its independent previewed plan".into());
        }
        if !matches!(phase, 5 | 6)
            && after["selection"].as_u64().unwrap()
                <= before["selection"].as_u64().unwrap()
        {
            return Err("Populated Continue did not exercise its scripted selector omission/replacement".into());
        }
        if current_rows.len() != 10
            || current_rows
                .iter()
                .map(|r| r.evidence.metadata.media_id)
                .collect::<HashSet<_>>()
                != parent_rows
                    .iter()
                    .map(|r| r.evidence.metadata.media_id)
                    .collect::<HashSet<_>>()
            || current_rows.iter().any(|row| {
                row.judgment.as_ref().is_none_or(|j| {
                    j.media_id != row.evidence.metadata.media_id
                        || j.evidence_hash != row.evidence_hash
                        || j.query_plan_version != plan.version
                })
            })
        {
            return Err("Continue lost evaluated rows or current identity/evidence binding".into());
        }
        if phase >= 5 {
            let judgment = current_target.judgment.as_ref().unwrap();
            let expected_p = if phase == 6 { 0.9 } else { 0.1 };
            let expected_s = if phase == 6 { 0.2 } else { 0.9 };
            if sources(current_target).len() != 2
                || current_target.judgment_history.len()
                    != target.judgment_history.len() + 1
                || judgment.raw["criteria"][0]["match_probability"]
                    != json!(expected_p)
                || judgment.raw["criteria"][0]["evidence_sufficiency_probability"]
                    != json!(expected_s)
                || current_target.uncertain != (phase == 6)
                || matches!(phase, 5 | 6)
                    && after["selection"] != before["selection"]
            {
                return Err("Changed evidence did not cause exactly one current False/Unknown classification before retention".into());
            }
        }
        if let Some(child) = &child {
            if phase != 3
                && serde_json::to_value(&child.query_plan)?
                    != serde_json::to_value(&parent.query_plan)?
            {
                return Err(
                    "Continue changed its accepted scoped query plan".into()
                );
            }
            let ids = choice_ids(child);
            match phase {
                1 | 7 => {
                    check_retained(&parent, child, &parent_ids)?;
                    if ids != parent_ids {
                        return Err("Continue promoted an omitted candidate or lost a retained one".into());
                    }
                    if phase == 1 {
                        saved = Some(
                            save_exact_reviewed(
                                pool,
                                &repository,
                                &corpus,
                                child,
                                &ids,
                                "Scripted UI empty Continue exact Save",
                            )
                            .await?,
                        );
                    }
                }
                2 => {
                    check_retained(&parent, child, &parent_ids)?;
                    let mut expected = parent_ids.clone();
                    expected.push(added_id);
                    if ids != expected
                        || ids.len() != 9
                        || !child.evaluation.as_ref().unwrap().complete
                        || child
                            .choices
                            .last()
                            .unwrap()
                            .selection_rationale
                            .as_ref()
                            .is_none_or(|r| {
                                r.version != 1
                                    || r.text.split_whitespace().count() < 20
                            })
                    {
                        return Err("Continue did not add only the genuinely selected ninth work".into());
                    }
                    saved = Some(
                        save_exact_reviewed(
                            pool,
                            &repository,
                            &corpus,
                            child,
                            &ids,
                            "Scripted populated Continue exact Save",
                        )
                        .await?,
                    );
                }
                3 => {
                    if ids != vec![added_id] {
                        return Err("Ordinary Refine incorrectly retained the prior selections".into());
                    }
                }
                4 => {
                    check_retained(&parent, child, &parent_ids[..7])?;
                    if ids != expected_retained
                        || child
                            .choices
                            .last()
                            .unwrap()
                            .selection_rationale
                            .is_some()
                    {
                        return Err("Continue failed explicitly reviewed membership/manual addition semantics".into());
                    }
                }
                _ => unreachable!(),
            }
            for choice in &child.choices {
                let row = current_rows
                    .iter()
                    .find(|r| r.evidence.metadata.media_id == choice.media_id)
                    .unwrap();
                if choice.evidence_reference != row.evidence.reference
                    || choice.title != row.evidence.metadata.title
                    || choice.uncertain != Some(row.uncertain)
                {
                    return Err("Retained selection contains stale evidence or uncertainty".into());
                }
            }
        }
        let persisted = repository
            .operation_for_proposal(&corpus, parent.id)
            .await?
            .record
            .proposal
            .unwrap();
        let persisted_rows = repository
            .evaluated_window(parent.id, 0, 96, DiscoveryConsideredSort::Title)
            .await?;
        if serde_json::to_vec(&persisted)? != parent_bytes
            || serde_json::to_vec(&persisted_rows)? != parent_rows_bytes
        {
            return Err("Continue/Refine changed immutable parent proposal or evaluated rows".into());
        }
        receipts.write(json!({"type":"scripted_continue_selection_check","phase":phase,"scenario":match phase {1=>"ui_empty_continue_omit_all_retains_eight",2=>"whitespace_continue_select_only_new_save_nine",3=>"ordinary_refine_replaces",4=>"reviewed_membership_manual_addition",5=>"true_to_false_conflicts",6=>"true_to_unknown_conflicts",_=>"explicit_keep_current_false"},"scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"parent_choice_count":8,"parent_authored_rationale_count":8,"parent_user_keep_count":0,"qualified_aggregate_insufficient_criterion_true":true,"counts_before":before,"counts_after":after,"ui_steering_instruction":ui_instruction,"empty_instruction_continue":matches!(phase,1|2),"parent_immutable":true,"parent_evaluations_immutable":true,"retained_order_and_reason_bytes_checked":matches!(phase,1|2|4|7),"expected_current_support_conflict":matches!(phase,5|6),"parent_proposal":parent,"proposal":child,"target_candidate":current_target,"saved_collection":saved}))?;
    }
    Ok(())
}
