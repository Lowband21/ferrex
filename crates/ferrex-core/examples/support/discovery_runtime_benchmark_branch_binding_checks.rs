// Actual-manager instrumentation, not factual labels or model-quality evidence.
use super::*;
use ferrex_core::infra::intelligence::{
    DiscoveryCriterionJudgment, DiscoveryMissingValueStatus,
    DiscoverySourceExcerpt, DiscoveryToolCall,
};

#[derive(Default)]
struct Transcript {
    initial_packet: Option<Value>,
    initial_schema: Option<Value>,
    repair: Option<Value>,
    previews: Vec<Value>,
    research_identities: Vec<String>,
    classification_identities: Vec<String>,
    selection_batches: Vec<Vec<Value>>,
}
struct BranchRepairProvider {
    director: i64,
    actor: i64,
    semantic_identities: HashSet<String>,
    planning: AtomicUsize,
    selection: AtomicUsize,
    transcript: Mutex<Transcript>,
}
fn failure<T>(text: &str) -> IntelligenceProviderResult<T> {
    Err(IntelligenceProviderError::InvalidRequest {
        message: text.into(),
    })
}
fn branch_expression(director: i64, actor: i64, branch: &str) -> Value {
    let a = format!(
        "eq('media_kind','movie') and credit(person={director},kind='crew',job='Director')"
    );
    let b = format!("credit(person={actor},kind='cast')");
    let builder = match branch {
        "director" => a,
        "actor" => b,
        "whole_or" => format!("({a}) or ({b})"),
        _ => unreachable!(),
    };
    serde_json::to_value(
        ferrex_core::query::expression::compile_builder(&builder).unwrap(),
    )
    .unwrap()
}
fn tool(id: &str, name: &str, arguments: Value) -> DiscoveryToolCall {
    DiscoveryToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}
fn tool_reply(
    calls: Vec<DiscoveryToolCall>,
) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
    let native:Vec<_>=calls.iter().map(|call|json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}})).collect();
    Ok(DiscoveryChatTurnResponse {
        message: json!({"role":"assistant","content":null,"tool_calls":native}),
        content: None,
        tool_calls: calls,
        model_snapshot: "scripted-branch-binding-no-model".into(),
        response_model: "scripted-branch-binding-no-model".into(),
        provider: "scripted".into(),
        usage: json!({"cost":0,"scripted":true}),
    })
}
fn final_reply(
    value: Value,
    request: &DiscoveryChatTurnRequest,
) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
    IntelligenceJsonSchema::new(
        "scripted_branch_binding",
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
        model_snapshot: "scripted-branch-binding-no-model".into(),
        response_model: "scripted-branch-binding-no-model".into(),
        provider: "scripted".into(),
        usage: json!({"cost":0,"scripted":true}),
    })
}
fn result(messages: &[Value], id: &str) -> Value {
    serde_json::from_str(
        messages
            .iter()
            .rev()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
            .unwrap()["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}
impl BranchRepairProvider {
    fn expression(&self, branch: &str) -> Value {
        branch_expression(self.director, self.actor, branch)
    }
    fn plan(&self, packet: &Value) -> Value {
        json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[{"id":"serious-role","question":"Does the acting role have serious dramatic substance?","scope":"the acting performance, including roles in comedies","positive_criteria":["Scripted instrumentation marks the role supported"],"negative_criteria":["Scripted instrumentation marks the role unsupported"],"required_fields":["description"]}],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":null,"classification_disposition":"mixed","deterministic_filters":[{"id":"director-films","expression":self.expression("director")},{"id":"actor-cast","expression":self.expression("actor")}],"expression":{"op":"any","expressions":[{"op":"filter","id":"director-films"},{"op":"all","expressions":[{"op":"filter","id":"actor-cast"},{"op":"criterion","id":"serious-role"}]}]},"clause_mappings":[{"clause":"Nolan films","filter_ids":["director-films"],"criterion_ids":[]},{"clause":"serious Adam Sandler roles","filter_ids":["actor-cast"],"criterion_ids":["serious-role"]}]}})
    }
}
#[async_trait]
impl DiscoveryPipelineProvider for BranchRepairProvider {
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
        if request.stage == DiscoveryGenerationStage::Selection {
            let ordinal = self.selection.fetch_add(1, Ordering::SeqCst);
            if ordinal >= 6 {
                return failure(
                    "Branch repair exceeded bounded scripted selection",
                );
            }
            let candidates = packet["initial_candidates"].as_array().unwrap();
            if candidates.is_empty() {
                return failure(
                    "Branch repair supplied an empty selection packet",
                );
            }
            self.transcript
                .lock()
                .unwrap()
                .selection_batches
                .push(candidates.clone());
            let items:Vec<_>=candidates.iter().map(|candidate|json!({"reference":candidate["evidence"]["reference"],"identity":candidate["evidence"]["identity"],"evidence_fields":["year","summary"],"rationale":"This scripted candidate satisfies the compiled branch used by this regression. It verifies selection and exact Save plumbing; it is not a model-quality or factual judgment."})).collect();
            return final_reply(json!({"items":items}), &request);
        }
        let ordinal = self.planning.fetch_add(1, Ordering::SeqCst);
        if ordinal >= 6 || request.tools.len() != 6 {
            return failure("Branch repair exceeded bounded planner workflow");
        }
        let schema = request.response_schema.clone().unwrap_or_else(|| {
            // Scripted answer validation is local; tool-active planning has no
            // final provider response format on the untouched request.
            assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
            assert!(!request.tools.is_empty());
            ferrex_core::query::discovery_logic::query_plan_json_schema()
        });
        let mut transcript = self.transcript.lock().unwrap();
        if let Some(initial) = &transcript.initial_packet {
            if initial != &packet
                || transcript.initial_schema.as_ref() != Some(&schema)
            {
                return failure(
                    "Branch repair changed immutable packet or final schema",
                );
            }
        } else {
            if packet["immutable_explicit_filters"]["media_kinds"] != json!([])
            {
                return failure(
                    "Branch fixture supplied unintended global kind gate",
                );
            }
            transcript.initial_packet = Some(packet.clone());
            transcript.initial_schema = Some(schema);
        }
        match ordinal {
            0 => tool_reply(vec![
                tool(
                    "branch-director-lookup",
                    "entity_lookup",
                    json!({"kind":"person","name":"Christopher Nolan"}),
                ),
                tool(
                    "branch-actor-lookup",
                    "entity_lookup",
                    json!({"kind":"person","name":"Adam Sandler"}),
                ),
            ]),
            1 => {
                for (id, person) in [
                    ("branch-director-lookup", self.director),
                    ("branch-actor-lookup", self.actor),
                ] {
                    if !result(&request.messages, id)["entities"]
                        .as_array()
                        .is_some_and(|entities| {
                            entities.iter().any(|e| {
                                e["kind"] == "person"
                                    && e["id"].as_i64() == Some(person)
                            })
                        })
                    {
                        return failure(
                            "Branch repair lost exact authorized lookup identity",
                        );
                    }
                }
                tool_reply(vec![tool(
                    "branch-whole-compile",
                    "compile_query",
                    json!({"builder":format!("(eq('media_kind','movie') and credit(person={},kind='crew',job='Director')) or credit(person={},kind='cast')",self.director,self.actor)}),
                )])
            }
            2 => {
                let compiled =
                    result(&request.messages, "branch-whole-compile");
                if compiled["validated"] != true
                    || compiled["expression"] != self.expression("whole_or")
                {
                    return failure(
                        "Branch repair did not compile the whole retrieval OR",
                    );
                }
                tool_reply(vec![tool(
                    "branch-whole-preview",
                    "expression_preview",
                    json!({"expression":self.expression("whole_or")}),
                )])
            }
            3 => {
                let preview = result(&request.messages, "branch-whole-preview");
                if preview["complete"] != true
                    || preview["matched"] != 12
                    || preview["unknown"] != 0
                    || preview["expression"] != self.expression("whole_or")
                {
                    return failure(
                        "Whole retrieval preview changed exact branch membership",
                    );
                }
                transcript.previews.push(preview);
                final_reply(self.plan(&packet), &request)
            }
            4 => {
                let text = request
                    .messages
                    .last()
                    .filter(|m| m["role"] == "user")
                    .and_then(|m| m["content"].as_str())
                    .unwrap();
                if !text.starts_with(
                    "Repair the query plan using the validation report below.",
                ) {
                    return failure(
                        "Whole-expression children were incorrectly accepted as independently bound filters",
                    );
                }
                let report: Value = serde_json::Deserializer::from_str(
                    &text[text.find('{').unwrap()..],
                )
                .into_iter::<Value>()
                .next()
                .unwrap()
                .unwrap();
                let bindings = &report["expression_bindings"];
                if report["category"] != "query_plan_validation"
                    || report["attempt"] != 1
                    || bindings["unbound_filter_count"] != 2
                    || bindings["omitted_filter_count"] != 0
                {
                    return failure(
                        "Branch repair omitted both unbound-filter diagnostics",
                    );
                }
                let unbound = bindings["unbound_filters"].as_array().unwrap();
                if unbound.len() != 2
                    || serde_json::to_vec(bindings).unwrap().len() > 8192
                    || ![
                        ("director-films", "director"),
                        ("actor-cast", "actor"),
                    ]
                    .iter()
                    .all(|(id, branch)| {
                        unbound.iter().any(|f| {
                            f["id"] == *id
                                && f["expression"] == self.expression(branch)
                        })
                    })
                {
                    return failure(
                        "Branch repair diagnostic did not preserve exact independent whole-filter expressions",
                    );
                }
                transcript.repair = Some(report);
                tool_reply(vec![
                    tool(
                        "branch-director-preview",
                        "expression_preview",
                        json!({"expression":self.expression("director")}),
                    ),
                    tool(
                        "branch-actor-preview",
                        "expression_preview",
                        json!({"expression":self.expression("actor")}),
                    ),
                ])
            }
            5 => {
                for (id, branch, count) in [
                    ("branch-director-preview", "director", 2),
                    ("branch-actor-preview", "actor", 10),
                ] {
                    let preview = result(&request.messages, id);
                    if preview["complete"] != true
                        || preview["matched"] != count
                        || preview["unknown"] != 0
                        || preview["expression"] != self.expression(branch)
                    {
                        return failure(
                            "Parallel independent branch previews changed exact membership",
                        );
                    }
                    transcript.previews.push(preview);
                }
                final_reply(self.plan(&packet), &request)
            }
            _ => unreachable!(),
        }
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        if !self.semantic_identities.contains(&request.identity)
            || request.criteria.len() != 1
            || request.criteria[0].id != "serious-role"
        {
            return failure(
                "Deterministic director branch or unrelated candidate reached Jev",
            );
        }
        self.transcript
            .lock()
            .unwrap()
            .classification_identities
            .push(request.identity.clone());
        Ok(DiscoveryClassificationResponse {
            identity: request.identity,
            query_plan_version: request.query_plan_version,
            rubric_revision: request.rubric_revision,
            evidence_hash: request.evidence_hash,
            model_snapshot: "scripted-jev-no-model".into(),
            match_probability: Some(0.9),
            evidence_sufficient: Some(true),
            evidence_sufficiency_probability: Some(0.9),
            match_missing: DiscoveryMissingValueStatus::Present,
            evidence_missing: DiscoveryMissingValueStatus::Present,
            criteria: vec![DiscoveryCriterionJudgment {
                criterion_id: "serious-role".into(),
                match_probability: Some(0.9),
                evidence_sufficiency_probability: Some(0.9),
                match_missing: DiscoveryMissingValueStatus::Present,
                evidence_missing: DiscoveryMissingValueStatus::Present,
                raw: json!({"scripted":true}),
            }],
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
        if !self.semantic_identities.contains(&request.identity)
            || request.criteria.len() != 1
            || request.criteria[0].id != "serious-role"
        {
            return failure(
                "Deterministic director branch or unrelated candidate reached research",
            );
        }
        self.transcript
            .lock()
            .unwrap()
            .research_identities
            .push(request.identity.clone());
        Ok(DiscoveryResearchResponse {identity:request.identity.clone(),evidence_hash:request.evidence_hash,sources:vec![DiscoverySourceExcerpt {url:format!("https://example.invalid/branch-binding/{}",digest(request.identity.as_bytes())),excerpt:"Scripted transport instrumentation only; no remote source was retrieved and no factual judgment is asserted.".into(),retrieved_at:"2026-10-06T00:00:00Z".into()}],model_snapshot:"scripted-research-no-model".into(),usage:json!({"cost":0,"scripted":true}),cached:false})
    }
}
pub(super) async fn run(
    pool: &PgPool,
    facts: &Facts,
    receipts: &Receipts,
    profile: DiscoveryPipelineProfile,
    facts_hash: &str,
) -> Result<()> {
    let director = facts
        .movies
        .iter()
        .flat_map(|m| m.crew.iter())
        .find(|c| c["name"] == "Christopher Nolan")
        .and_then(|c| c["id"].as_i64())
        .ok_or("Branch fixture requires exact authorized director credits")?;
    let actor = facts
        .movies
        .iter()
        .flat_map(|m| m.cast.iter())
        .find(|c| c["name"] == "Adam Sandler")
        .and_then(|c| c["id"].as_i64())
        .ok_or("Branch fixture requires exact authorized actor credits")?;
    let mut case = facts
        .cases
        .iter()
        .find(|c| c.id == "era_exact")
        .ok_or("Branch fixture needs unchanged controlled Movie facts")?
        .clone();
    case.id = "independent_branch_binding_repair".into();
    case.prompt = "Nolan films OR serious Adam Sandler roles".into();
    let media_id = |tmdb_id| {
        MediaID::Movie(MovieID(stable_id(&format!(
            "benchmark-{}-movie-{tmdb_id}",
            case.id
        ))))
    };
    let semantic: HashSet<_> = facts
        .movies
        .iter()
        .filter(|m| m.cast.iter().any(|c| c["id"].as_i64() == Some(actor)))
        .map(|m| media_id(m.tmdb_id))
        .collect();
    let deterministic: HashSet<_> = facts
        .movies
        .iter()
        .filter(|m| {
            m.crew.iter().any(|c| {
                c["id"].as_i64() == Some(director) && c["job"] == "Director"
            })
        })
        .map(|m| media_id(m.tmdb_id))
        .collect();
    if semantic.len() != 10
        || deterministic.len() != 2
        || !semantic.is_disjoint(&deterministic)
    {
        return Err("Branch fixture factual credit membership changed".into());
    }
    let expected: HashSet<_> =
        semantic.union(&deterministic).copied().collect();
    let identities: HashSet<_> = semantic
        .iter()
        .map(|id| serde_json::to_string(id).unwrap())
        .collect();
    let (corpus, access, library) = seed(pool, facts, &case).await?;
    let provider = Arc::new(BranchRepairProvider {
        director,
        actor,
        semantic_identities: identities.clone(),
        planning: AtomicUsize::new(0),
        selection: AtomicUsize::new(0),
        transcript: Mutex::new(Transcript::default()),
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
        target_count: 16,
        use_watch_history: false,
        language: None,
    };
    let prepared = runtime
        .prepare_discovery(
            corpus.clone(),
            request,
            repository.clone(),
            access,
            None,
            false,
        )
        .await?;
    let proposal = runtime.execute_discovery(prepared).await?;
    let transcript = provider.transcript.lock().unwrap();
    if provider.planning.load(Ordering::SeqCst) != 6
        || transcript.previews.len() != 3
        || transcript.repair.is_none()
        || transcript.research_identities.len() != 10
        || transcript.classification_identities.len() != 10
        || transcript
            .research_identities
            .iter()
            .cloned()
            .collect::<HashSet<_>>()
            != identities
        || transcript
            .classification_identities
            .iter()
            .cloned()
            .collect::<HashSet<_>>()
            != identities
    {
        return Err("Branch repair lost bounded planning, exact semantic coverage or deterministic bypass".into());
    }
    let repair = transcript.repair.clone();
    let previews = transcript.previews.clone();
    let research_ids = transcript.research_identities.clone();
    let classification_ids = transcript.classification_identities.clone();
    let selection_batches = transcript.selection_batches.clone();
    drop(transcript);
    let plan = proposal
        .query_plan
        .as_ref()
        .ok_or("Branch repair lost persisted plan")?;
    let expected_plan: DiscoveryQueryPlan = serde_json::from_value(
        provider.plan(
            &provider
                .transcript
                .lock()
                .unwrap()
                .initial_packet
                .clone()
                .unwrap(),
        ),
    )?;
    // Both sides pass through the deployed type, which omits a None limit.
    // Exact filter ASTs, branch scope and clause mappings still must agree.
    if serde_json::to_value(plan.logic.as_ref().unwrap())?
        != serde_json::to_value(expected_plan.logic.as_ref().unwrap())?
        || !plan.hard_filters.media_kinds.is_empty()
    {
        return Err(
            "Branch repair changed its independent gated OR plan".into()
        );
    }
    let chosen: Vec<_> = proposal.choices.iter().map(|c| c.media_id).collect();
    if chosen.len() != 12
        || chosen.iter().copied().collect::<HashSet<_>>() != expected
        || !proposal
            .evaluation
            .as_ref()
            .is_some_and(|e| e.complete && e.classified_count == 10)
    {
        return Err("Branch repair selection changed exact 12-member membership or complete semantic coverage".into());
    }
    let considered = repository
        .considered_page(
            &corpus,
            proposal.id,
            DiscoveryConsideredPageRequest {
                cursor: None,
                page_size: 32,
                sort: DiscoveryConsideredSort::Relevance,
            },
        )
        .await?;
    if considered.total != 12
        || considered.items.iter().any(|c| {
            deterministic.contains(&c.media_id)
                && (!c.deterministic_match
                    || c.classified
                    || c.judgment.is_some())
        })
        || considered.items.iter().any(|c| {
            semantic.contains(&c.media_id)
                && (c.deterministic_match || !c.classified)
        })
    {
        return Err("Branch repair did not retain separate deterministic and semantic considered witnesses".into());
    }
    let operation = repository
        .operation_for_proposal(&corpus, proposal.id)
        .await?;
    let saved = LiveCollectionRepository::new(pool.clone())
        .create_from_proposal(
            &corpus,
            CreateLiveCollectionFromProposalRequest {
                request_id: Uuid::new_v4(),
                authority: operation.authority,
                proposal_id: proposal.id,
                proposal_revision: operation.proposal_revision.unwrap(),
                evidence_revision: proposal
                    .evaluation
                    .as_ref()
                    .map(|e| e.revision.clone()),
                reviewed_media_ids: chosen.clone(),
                rule: operation.rule,
                title: "Scripted independent branch-filter exact Save".into(),
                refresh_interval_minutes: 60,
                automatic: false,
                pinned_media_ids: vec![],
                excluded_media_ids: vec![],
            },
        )
        .await?;
    if saved.members != chosen {
        return Err(
            "Branch repair Save changed exact reviewed membership".into()
        );
    }
    receipts.write(json!({"type":"scripted_branch_binding_check","scenario":"whole_or_children_rejected_then_parallel_independent_branch_previews","scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"planning_calls":6,"entity_lookup_calls":2,"compile_query_calls":1,"expression_preview_calls":3,"parallel_branch_preview_calls":2,"final_answer_calls":2,"validation_feedback":[repair.unwrap()],"research_calls":research_ids.len(),"classification_calls":classification_ids.len(),"research_identities":research_ids,"classification_identities":classification_ids,"deterministic_branch_media_ids":deterministic,"semantic_branch_media_ids":semantic,"selection_calls":provider.selection.load(Ordering::SeqCst),"selection_batches":selection_batches,"preview_results":previews,"matched_count":chosen.len(),"proposal":proposal,"considered":considered,"save_receipt":saved,"boundary":"Only unchanged factual Movie cast/crew memberships are asserted. Semantic probabilities and authored reasons are scripted instrumentation; no benchmark labels, provider quality or Series/Guest ingestion claims are created."}))?;
    Ok(())
}
