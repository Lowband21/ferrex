// Actual-manager, no-network credit-scope repair using unchanged Movie facts.
use super::*;
use ferrex_core::infra::intelligence::DiscoveryToolCall;

#[derive(Default)]
struct Transcript {
    initial_packet: Option<Value>,
    initial_schema: Option<Value>,
    entity_lookup_result: Option<Value>,
    previews: Vec<Value>,
    repair: Option<Value>,
}
struct ScopeRepairPlanner {
    person_id: i64,
    calls: AtomicUsize,
    forbidden: AtomicUsize,
    transcript: Mutex<Transcript>,
}
fn failure<T>(message: &str) -> IntelligenceProviderResult<T> {
    Err(IntelligenceProviderError::InvalidRequest {
        message: message.into(),
    })
}
fn expression(person: i64, narrow: bool) -> Value {
    let builder = if narrow {
        format!("credit(person={person},kind='cast',scope='movie')")
    } else {
        format!("credit(person={person},kind='cast')")
    };
    serde_json::to_value(
        ferrex_core::query::expression::compile_builder(&builder).unwrap(),
    )
    .unwrap()
}
fn call(ordinal: usize, person: i64) -> DiscoveryToolCall {
    let (name, arguments) = match ordinal {
        0 => (
            "entity_lookup",
            json!({"kind":"person","name":"Adam Sandler"}),
        ),
        1 => (
            "expression_preview",
            json!({"expression":expression(person,true)}),
        ),
        3 => (
            "compile_query",
            json!({"builder":format!("credit(person={person},kind='cast')")}),
        ),
        4 => (
            "expression_preview",
            json!({"expression":expression(person,false)}),
        ),
        _ => unreachable!(),
    };
    DiscoveryToolCall {
        id: format!("scope-repair-{ordinal}"),
        name: name.into(),
        arguments,
    }
}
#[async_trait]
impl DiscoveryPipelineProvider for ScopeRepairPlanner {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request.stage != DiscoveryGenerationStage::Planning {
            self.forbidden.fetch_add(1, Ordering::SeqCst);
            return failure(
                "Deterministic actor scope repair entered a later model stage",
            );
        }
        let ordinal = self.calls.fetch_add(1, Ordering::SeqCst);
        if ordinal >= 6 || request.tools.len() != 6 {
            return failure(
                "Actor scope repair exceeded its bounded planner workflow",
            );
        }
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
                    "Actor scope repair changed its immutable original packet or schema",
                );
            }
        } else {
            if packet["immutable_explicit_filters"]["media_kinds"] != json!([])
            {
                return failure(
                    "Unqualified actor fixture unexpectedly supplied a media-kind restriction",
                );
            }
            transcript.initial_packet = Some(packet.clone());
            transcript.initial_schema = Some(schema.clone());
        }
        if matches!(ordinal, 1 | 2 | 4 | 5) {
            let prior = call(ordinal - 1, self.person_id);
            let result: Value = serde_json::from_str(
                request
                    .messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message["role"] == "tool"
                            && message["tool_call_id"] == prior.id
                    })
                    .unwrap()["content"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            match ordinal {
                1 => {
                    if !result["entities"].as_array().is_some_and(|entities| {
                        entities.iter().any(|entity| {
                            entity["kind"] == "person"
                                && entity["id"].as_i64() == Some(self.person_id)
                                && entity["name"] == "Adam Sandler"
                        })
                    }) {
                        return failure(
                            "Actor fixture did not resolve the exact authorized person identity",
                        );
                    }
                    transcript.entity_lookup_result = Some(result);
                }
                2 | 5 => {
                    if result["complete"] != true
                        || result["expression"] != prior.arguments["expression"]
                        || result["matched"] != 10
                        || result["unknown"] != 0
                    {
                        return failure(
                            "Actor fixture did not preview the exact complete authorized credit expression",
                        );
                    }
                    transcript.previews.push(result);
                }
                4 => {
                    if result["validated"] != true
                        || result["expression"]
                            != expression(self.person_id, false)
                    {
                        return failure(
                            "Actor repair did not compile the unchanged person predicate with broad compatible scopes",
                        );
                    }
                }
                _ => unreachable!(),
            }
        }
        if ordinal == 3 {
            let text = request
                .messages
                .last()
                .filter(|message| message["role"] == "user")
                .and_then(|message| message["content"].as_str())
                .filter(|text| {
                    text.starts_with(
                        "Repair the query plan using the validation report below.",
                    )
                });
            let report = text
                .and_then(|text| text.find('{').map(|start| &text[start..]))
                .and_then(|text| {
                    serde_json::Deserializer::from_str(text)
                        .into_iter::<Value>()
                        .next()
                })
                .and_then(std::result::Result::ok);
            let Some(report) = report.filter(|report| {
                report["category"] == "query_plan_validation"
                    && report["attempt"] == 1
                    && report["error"].as_str().is_some_and(|error| {
                        error.contains("scopes=[]")
                            && error.contains(
                                "do not invent a gate from catalog coverage",
                            )
                            && error.chars().count() <= 256
                    })
            }) else {
                return failure(
                    "Previewed narrow actor scope was accepted or lacked bounded scope-specific correction feedback",
                );
            };
            transcript.repair = Some(report);
        }
        if !matches!(ordinal, 2 | 5) {
            let call = call(ordinal, self.person_id);
            return Ok(DiscoveryChatTurnResponse {
                message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}}]}),
                content: None,
                tool_calls: vec![call],
                model_snapshot: "scripted-actor-scope-no-model".into(),
                response_model: "scripted-actor-scope-no-model".into(),
                provider: "scripted".into(),
                usage: json!({"cost":0,"scripted":true}),
            });
        }
        let predicate = expression(self.person_id, ordinal == 2);
        let value = json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":null,"classification_disposition":"deterministic","deterministic_filters":[{"id":"actor","expression":predicate}],"expression":{"op":"filter","id":"actor"},"clause_mappings":[{"clause":"Adam Sandler acting roles","filter_ids":["actor"],"criterion_ids":[]}]}});
        // Both answers satisfy wire shape; only the fresh domain guard rejects
        // the previewed first answer's unauthorized narrowing.
        IntelligenceJsonSchema::new("scripted_credit_scope", schema)
            .validate(&value)?;
        let content = serde_json::to_string(&value).unwrap();
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":content}),
            content: Some(content),
            tool_calls: vec![],
            model_snapshot: "scripted-actor-scope-no-model".into(),
            response_model: "scripted-actor-scope-no-model".into(),
            provider: "scripted".into(),
            usage: json!({"cost":0,"scripted":true}),
        })
    }
    async fn classify(
        &self,
        _: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.forbidden.fetch_add(1, Ordering::SeqCst);
        failure("Deterministic actor scope repair dispatched classification")
    }
    async fn research(
        &self,
        _: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.forbidden.fetch_add(1, Ordering::SeqCst);
        failure("Deterministic actor scope repair dispatched research")
    }
}
pub(super) async fn run(
    pool: &PgPool,
    facts: &Facts,
    receipts: &Receipts,
    profile: DiscoveryPipelineProfile,
    facts_hash: &str,
) -> Result<()> {
    let person_id = facts
        .movies
        .iter()
        .flat_map(|movie| movie.cast.iter())
        .find(|credit| credit["name"] == "Adam Sandler")
        .and_then(|credit| credit["id"].as_i64())
        .ok_or("Actor scope fixture requires an exact factual cast identity")?;
    let mut case = facts
        .cases
        .iter()
        .find(|case| case.id == "era_exact")
        .ok_or("Actor scope fixture needs the unchanged controlled fixture")?
        .clone();
    case.id = "unqualified_actor_scope_repair".into();
    case.prompt = "Adam Sandler acting roles".into();
    let (corpus, access, library) = seed(pool, facts, &case).await?;
    let provider = Arc::new(ScopeRepairPlanner {
        person_id,
        calls: AtomicUsize::new(0),
        forbidden: AtomicUsize::new(0),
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
        target_count: 8,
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
    let (lookup, previews, repair) = {
        let transcript = provider.transcript.lock().unwrap();
        (
            transcript.entity_lookup_result.clone(),
            transcript.previews.clone(),
            transcript.repair.clone(),
        )
    };
    if provider.calls.load(Ordering::SeqCst) != 6
        || provider.forbidden.load(Ordering::SeqCst) != 0
        || previews.len() != 2
        || repair.is_none()
        || lookup.is_none()
    {
        return Err("Actor scope repair lost exact lookup, rejection, corrected preview or deterministic stage bypass".into());
    }
    let plan = proposal
        .query_plan
        .as_ref()
        .ok_or("Actor scope repair omitted its persisted corrected plan")?;
    if serde_json::to_value(
        &plan.logic.as_ref().unwrap().deterministic_filters[0].expression,
    )? != expression(person_id, false)
        || !plan.semantic_criteria.is_empty()
        || plan.hard_filters.media_kinds != vec![]
    {
        return Err("Actor scope repair published the narrow plan or invented a movie restriction".into());
    }
    let chosen: Vec<_> = proposal
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .collect();
    let expected: HashSet<_> = facts
        .movies
        .iter()
        .filter(|movie| {
            movie
                .cast
                .iter()
                .any(|credit| credit["id"].as_i64() == Some(person_id))
        })
        .map(|movie| {
            MediaID::Movie(MovieID(stable_id(&format!(
                "benchmark-{}-movie-{}",
                case.id, movie.tmdb_id
            ))))
        })
        .collect();
    if chosen.len() != 10
        || chosen.len() <= 8
        || chosen.iter().copied().collect::<HashSet<_>>() != expected
    {
        return Err("Actor scope repair changed complete authorized Movie cast membership".into());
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
                    .map(|snapshot| snapshot.revision.clone()),
                reviewed_media_ids: chosen.clone(),
                rule: operation.rule,
                title: "Scripted broad actor scope exact Save".into(),
                refresh_interval_minutes: 60,
                automatic: false,
                pinned_media_ids: vec![],
                excluded_media_ids: vec![],
            },
        )
        .await?;
    if saved.members != chosen {
        return Err(
            "Actor scope repair Save changed exact reviewed membership".into(),
        );
    }
    receipts.write(json!({"type":"scripted_credit_scope_check","scenario":"previewed_movie_only_scope_rejected_then_broad_scope_repaired","scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"planning_calls":6,"entity_lookup_calls":1,"compile_query_calls":1,"expression_preview_calls":2,"final_answer_calls":2,"validation_feedback":[repair.unwrap()],"classification_calls":0,"research_calls":0,"selection_calls":0,"matched_count":chosen.len(),"entity_lookup_result":lookup,"preview_results":previews,"proposal":proposal,"save_receipt":saved,"boundary":"Existing Movie-only factual fixture; independent typed Series/Guest Boolean witnesses and genuine guest projection regression remain separate evidence. No gold-label or paid-fixture changes."}))?;
    Ok(())
}
