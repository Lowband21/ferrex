// No-network production-manager checks for bounded planner completion.
use super::*;
use ferrex_core::{
    application::lab_selection::canonical_hash,
    infra::intelligence::DiscoveryToolCall,
};

#[derive(Clone, Copy)]
enum Mode {
    RepeatedPreview,
    FreshPreviewReset,
    ReservedFinalRepairs,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::RepeatedPreview => "repeated_preview_forces_final",
            Self::FreshPreviewReset => "fresh_complete_preview_resets_progress",
            Self::ReservedFinalRepairs => {
                "last_three_dispatches_preserve_final_and_two_repairs"
            }
        }
    }
    fn first_final(self) -> usize {
        match self {
            Self::RepeatedPreview => 4,
            Self::FreshPreviewReset => 7,
            Self::ReservedFinalRepairs => 21,
        }
    }
    fn dispatches(self) -> usize {
        self.first_final()
            + if matches!(self, Self::ReservedFinalRepairs) {
                3
            } else {
                1
            }
    }
    fn tool(self, ordinal: usize) -> DiscoveryToolCall {
        let arguments = if matches!(self, Self::ReservedFinalRepairs) {
            let end = if ordinal == 0 {
                "1989-12-31".into()
            } else {
                format!("1989-12-{ordinal:02}")
            };
            json!({"builder":format!("eq('media_kind','movie') and between('release_date', '1980-01-01', '{end}')")})
        } else {
            let expression = ferrex_core::query::expression::compile_builder(
                if matches!(self, Self::FreshPreviewReset) && ordinal >= 3 {
                    "eq('media_kind','movie') and between('release_date', '1980-01-01', '1985-12-31')"
                } else {
                    "eq('media_kind','movie') and between('release_date', '1980-01-01', '1989-12-31')"
                },
            )
            .unwrap();
            json!({"expression":expression})
        };
        DiscoveryToolCall {
            id: format!("planner-progress-{ordinal}"),
            name: if matches!(self, Self::ReservedFinalRepairs) {
                "compile_query"
            } else {
                "expression_preview"
            }
            .into(),
            arguments,
        }
    }
}
#[derive(Default)]
struct Transcript {
    packet_and_schema: Option<(Value, Value)>,
    tools: Vec<usize>,
    information_hashes: Vec<String>,
    reports: Vec<Value>,
}
struct ScriptedPlanner {
    mode: Mode,
    calls: AtomicUsize,
    forbidden: AtomicUsize,
    transcript: Mutex<Transcript>,
}
fn invalid<T>(text: &str) -> IntelligenceProviderResult<T> {
    Err(IntelligenceProviderError::InvalidRequest {
        message: text.into(),
    })
}
#[async_trait]
impl DiscoveryPipelineProvider for ScriptedPlanner {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request.stage != DiscoveryGenerationStage::Planning {
            self.forbidden.fetch_add(1, Ordering::SeqCst);
            return invalid(
                "Deterministic planner progress check entered a later model stage",
            );
        }
        let ordinal = self.calls.fetch_add(1, Ordering::SeqCst);
        if ordinal >= self.mode.dispatches() {
            return invalid(
                "Planner progress exceeded its expected dispatch bound",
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
        let mut transcript = self.transcript.lock().unwrap();
        transcript.tools.push(request.tools.len());
        let schema = request.response_schema.clone().unwrap_or_else(|| {
            // Scripted answer validation is local; tool-active planning has no
            // final provider response format on the untouched request.
            assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
            assert!(!request.tools.is_empty());
            ferrex_core::query::discovery_logic::query_plan_json_schema()
        });
        if let Some((initial, initial_schema)) = &transcript.packet_and_schema {
            if initial != &packet || initial_schema != &schema {
                return invalid(
                    "Planner completion changed its immutable packet or strict schema",
                );
            }
        } else {
            transcript.packet_and_schema =
                Some((packet.clone(), schema.clone()));
        }
        let finalizing = ordinal >= self.mode.first_final();
        if request.tools.len() != 9
            || request.response_schema.is_some()
            || ["read_plan", "edit_plan", "submit_plan"]
                .iter()
                .any(|name| {
                    !request.tools.iter().any(|tool| tool.name == *name)
                })
        {
            return invalid(
                "Planner progress lost the editable draft tools or imposed a whole-plan native final format",
            );
        }
        if finalizing
            && !request.messages.iter().any(|message| {
                message["role"] == "user"
                    && message["content"].as_str().is_some_and(|text| {
                        text.starts_with(
                            "Repeated reads supplied no new information.",
                        )
                    })
            })
        {
            return invalid(
                "Planner completion omitted its bounded draft-submit cue",
            );
        }
        if ordinal > 0 && ordinal <= self.mode.first_final() {
            let call = self.mode.tool(ordinal - 1);
            let result: Value = serde_json::from_str(
                request
                    .messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message["role"] == "tool"
                            && message["tool_call_id"] == call.id
                    })
                    .unwrap()["content"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            if call.name == "expression_preview" {
                if result["complete"] != true
                    || result["expression"] != call.arguments["expression"]
                {
                    return invalid(
                        "Planner progress did not receive the exact complete preview",
                    );
                }
            } else if result["validated"] != true {
                return invalid(
                    "Planner progress did not receive a successful complete compiler expression",
                );
            }
            transcript
                .information_hashes
                .push(canonical_hash(&(&call.name, &result)).unwrap());
        }
        if ordinal > self.mode.first_final() {
            let attempt = ordinal - self.mode.first_final();
            let report=request.messages.last().filter(|message|message["role"]=="user").and_then(|message|message["content"].as_str()).filter(|text|text.starts_with("This submission was rejected."))
                .and_then(|text|text.find('{').map(|start|&text[start..])).and_then(|text|serde_json::Deserializer::from_str(text).into_iter::<Value>().next()).and_then(std::result::Result::ok)
                .filter(|report|report["category"]=="query_plan_validation" && report["attempt"].as_u64()==Some(attempt as u64) && report["error"].as_str().is_some_and(|error|!error.is_empty() && error.len()<=256))
                .ok_or_else(||IntelligenceProviderError::InvalidRequest {message:"Reserved planner repair omitted bounded final-answer feedback".into()})?;
            transcript.reports.push(report);
        }
        if !finalizing {
            let call = self.mode.tool(ordinal);
            return Ok(DiscoveryChatTurnResponse {
                message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}}]}),
                content: None,
                tool_calls: vec![call],
                model_snapshot: "scripted-planner-progress-no-model".into(),
                response_model: "scripted-planner-progress-no-model".into(),
                provider: "scripted".into(),
                usage: json!({"cost":0,"scripted":true}),
            });
        }
        let expression = ferrex_core::query::expression::compile_builder(
            "eq('media_kind','movie') and between('release_date', '1980-01-01', '1989-12-31')",
        )
        .unwrap();
        let mut value = json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":null,"classification_disposition":"deterministic","deterministic_filters":[{"id":"era","expression":expression}],"expression":{"op":"filter","id":"era"},"clause_mappings":[{"clause":packet["request"]["prompt"],"filter_ids":["era"],"criterion_ids":[]}]}});
        if matches!(self.mode, Mode::ReservedFinalRepairs) {
            match ordinal - self.mode.first_final() {
                0 => value["logic"]["deterministic_filters"]
                    .as_array_mut()
                    .unwrap()
                    .push(
                        json!({"id":"unused_filter","expression":expression}),
                    ),
                1 => value["logic"]["clause_mappings"] = json!([]),
                _ => {}
            }
        }
        IntelligenceJsonSchema::new("scripted_planner_progress", schema)
            .validate(&value)?;
        let content = serde_json::to_string(&value).unwrap();
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":content}),
            content: Some(content),
            tool_calls: vec![],
            model_snapshot: "scripted-planner-progress-no-model".into(),
            response_model: "scripted-planner-progress-no-model".into(),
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
        invalid("Deterministic planner completion dispatched classification")
    }
    async fn research(
        &self,
        _: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.forbidden.fetch_add(1, Ordering::SeqCst);
        invalid("Deterministic planner completion dispatched research")
    }
}

pub(super) async fn run(
    pool: &PgPool,
    facts: &Facts,
    receipts: &Receipts,
    profile: DiscoveryPipelineProfile,
    facts_hash: &str,
) -> Result<()> {
    for mode in [
        Mode::RepeatedPreview,
        Mode::FreshPreviewReset,
        Mode::ReservedFinalRepairs,
    ] {
        let mut case = facts
            .cases
            .iter()
            .find(|case| case.id == "era_exact")
            .ok_or("Planner progress needs the frozen era fixture")?
            .clone();
        case.id = format!("planner_progress_{}", mode.label());
        let (corpus, access, library) = seed(pool, facts, &case).await?;
        let provider = Arc::new(ScriptedPlanner {
            mode,
            calls: AtomicUsize::new(0),
            forbidden: AtomicUsize::new(0),
            transcript: Mutex::new(Transcript::default()),
        });
        let repository =
            Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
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
        let (tools, hashes, reports) = {
            let transcript = provider.transcript.lock().unwrap();
            (
                transcript.tools.clone(),
                transcript.information_hashes.clone(),
                transcript.reports.clone(),
            )
        };
        let unique = hashes.iter().collect::<BTreeSet<_>>().len();
        let expected_unique = match mode {
            Mode::RepeatedPreview => 1,
            Mode::FreshPreviewReset => 2,
            Mode::ReservedFinalRepairs => 21,
        };
        if provider.calls.load(Ordering::SeqCst) != mode.dispatches()
            || provider.forbidden.load(Ordering::SeqCst) != 0
            || hashes.len() != mode.first_final()
            || unique != expected_unique
            || reports.len()
                != if matches!(mode, Mode::ReservedFinalRepairs) {
                    2
                } else {
                    0
                }
            || tools.iter().any(|count| *count != 9)
        {
            return Err("Planner completion violated novelty, reserved dispatch or deterministic bypass bounds".into());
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
                ("1980"..="1989").contains(&&movie.release_date[..4])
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
            return Err("Planner completion changed the complete accepted release range or exact result membership".into());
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
                    title: "Scripted planner completion exact Save".into(),
                    refresh_interval_minutes: 60,
                    automatic: false,
                    pinned_media_ids: vec![],
                    excluded_media_ids: vec![],
                },
            )
            .await?;
        if saved.members != chosen {
            return Err(
                "Planner completion Save changed exact reviewed identities"
                    .into(),
            );
        }
        receipts.write(json!({"type":"scripted_planner_progress_check","scenario":mode.label(),"scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"planning_calls":mode.dispatches(),"planning_protocol":"editable_server_owned_draft","first_completion_dispatch":mode.first_final()+1,"tools_retained_during_repairs":true,"tool_counts":tools,"complete_information_results":hashes.len(),"unique_information_results":unique,"validation_feedback":reports,"classification_calls":0,"research_calls":0,"selection_calls":0,"matched_count":chosen.len(),"proposal":proposal,"save_receipt":saved}))?;
    }
    Ok(())
}
