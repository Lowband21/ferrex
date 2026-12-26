//! Scripted answers cross the real reviewed runtime transport. The completion
//! provider remains a tripwire for ordinary discovery and serves only frozen
//! Local comparisons. Normalized call records are test inspection projections.
use super::*;
use ferrex_core::{
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryCriterionJudgment, DiscoveryGenerationStage,
        DiscoveryMissingValueStatus, DiscoveryResearchRequest,
        DiscoveryResearchResponse,
    },
};

#[derive(Clone, Copy)]
pub(super) struct ScriptedJudgment {
    pub aggregate_match: f64,
    pub aggregate_sufficient: bool,
    pub criterion_match: f64,
    pub criterion_sufficiency: f64,
}

pub(super) fn plan_from_packet(
    request: &IntelligenceChatCompletionRequest,
) -> Value {
    let data: Value =
        serde_json::from_str(&request.messages[1].content).unwrap();
    let original: DiscoveryRequest =
        serde_json::from_value(data["request"].clone()).unwrap();
    let mut filters = serde_json::to_value(&original.filters).unwrap();
    filters["genres_all"] = json!(original.filters.genres_all);
    let mut plan = json!({
        "version":4,"explicit_filters":filters,"hard_filters":filters,
        "semantic_criteria":[{"id":"appeal","question":"Does available evidence support the requested dramatic appeal?",
            "scope":"the requested story and tone","positive_criteria":["character-focused dramatic appeal"],
            "negative_criteria":[],"research_recipe":{"version":2,"kind":"interpretive","question":"Does exact work evidence establish the requested criterion?","required_evidence":["Evidence of the requested quality in this work"],"scope":"this exact work","requires_external_evidence":false,"shared_targets":[],"obvious_gap_fields":[]},"required_fields":["description"]}],
        "assumptions":[],"recognized_clauses":[],"conflicts":[],
        "logic":{"result_limit":original.target_count,"deterministic_filters":[],
            "expression":{"op":"criterion","id":"appeal"},
            "clause_mappings":[{"clause":original.prompt,"filter_ids":[],"criterion_ids":["appeal"]}],
            "classification_disposition":"semantic"}
    });
    request
        .response_schema
        .validate(&plan)
        .expect("Scripted plan must satisfy the supplied planning schema");
    bind_intent_sources(&mut plan, &data);
    plan
}

// Controlled providers explicitly author the private coverage contract, after
// validating their canonical plan fixture. This is not a production fallback.
pub(super) fn bind_intent_sources(plan: &mut Value, packet: &Value) {
    if let Some(sources) = packet["intent_sources"]["sources"].as_array() {
        plan["logic"]["clause_mappings"][0]["source_refs"] = json!(
            sources
                .iter()
                .map(|source| source["ref"].clone())
                .collect::<Vec<_>>()
        );
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for ScriptedProvider {
    fn local_inference(&self) -> bool {
        self.direct
    }
    fn hosted_settings(
        &self,
        _stage: DiscoveryGenerationStage,
    ) -> Option<ferrex_core::infra::intelligence::DiscoveryStageSettings> {
        Some(ferrex_core::infra::intelligence::DiscoveryStageSettings {
            model: self.model.clone(),
            provider: self.provider.clone(),
        })
    }
    fn evaluation_policy(&self) -> DiscoveryEvaluationPolicy {
        DiscoveryEvaluationPolicy {
            candidate_window: self.candidate_window.load(Ordering::Relaxed),
            research_requests_per_operation: self
                .research_limit
                .load(Ordering::SeqCst),
            ..Default::default()
        }
    }

    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if request
            .response_schema
            .as_ref()
            .is_some_and(|schema| schema.pointer("/properties/step").is_some())
        {
            // The channel planner is a single tool-free call outside the
            // collection pipeline's inspection and cancellation protocol.
            assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
            assert!(request.tools.is_empty());
            assert_eq!(options.max_retries, Some(0));
            let Some(Step::MediaIntent(reply)) =
                self.steps.lock().unwrap().pop_front()
            else {
                panic!("expected a channel planning step")
            };
            let content = reply.to_string();
            self.typed_calls.lock().unwrap().push(request);
            return Ok(DiscoveryChatTurnResponse {
                message: json!({"role":"assistant","content":content}),
                content: Some(content),
                tool_calls: vec![],
                model_snapshot: "channel-fixture".into(),
                response_model: self.model.clone(),
                provider: self.provider.clone(),
                usage: Value::Null,
            });
        }
        assert_eq!(
            options.max_retries, None,
            "router configuration owns the bounded retry policy"
        );
        if request.stage == DiscoveryGenerationStage::Planning {
            assert!(
                serde_json::to_vec(&request.messages).unwrap().len()
                    <= 96 * 1024
            );
        }
        self.typed_calls.lock().unwrap().push(request.clone());
        let tools = request.tools.clone();
        if request.stage == DiscoveryGenerationStage::Planning {
            assert_eq!(request.response_schema.is_none(), !tools.is_empty());
        }
        // This inspection projection validates scripted final drafts locally;
        // typed_calls above preserves the actual provider request with no final
        // response format during native-tool inspection.
        let local_schema =
            request.response_schema.clone().unwrap_or_else(|| {
                assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
                assert!(!tools.is_empty());
                ferrex_core::query::discovery_logic::query_plan_json_schema()
            });
        let messages = request
            .messages
            .iter()
            .map(|message| {
                let mut content =
                    message["content"].as_str().unwrap().to_owned();
                if request.stage == DiscoveryGenerationStage::Selection
                    && let Ok(mut data) =
                        serde_json::from_str::<Value>(&content)
                    && let Some(rows) = data["initial_candidates"]
                        .as_array()
                        .or_else(|| data["candidates"].as_array())
                {
                    // The shared answer script reads the actual candidates.
                    // Move the projection rather than duplicating full evidence;
                    // typed_calls above retains the untouched wire transcript.
                    data["candidates"] = json!(
                        rows.iter()
                            .map(|row| row
                                .get("evidence")
                                .unwrap_or(row)
                                .clone())
                            .collect::<Vec<_>>()
                    );
                    data.as_object_mut().unwrap().remove("initial_candidates");
                    content = data.to_string();
                }
                match message["role"].as_str().unwrap() {
                    "system" => IntelligenceChatMessage::system(content),
                    "assistant" => IntelligenceChatMessage::assistant(content),
                    "user" => IntelligenceChatMessage::user(content),
                    // Inspection projection only: the untouched typed transcript
                    // above retains the server tool role and exact call binding.
                    "tool" => IntelligenceChatMessage::user(content),
                    other => {
                        panic!("Unexpected scripted transcript role {other}")
                    }
                }
            })
            .collect();
        let response = self
            .respond(
                IntelligenceChatCompletionRequest {
                    model: Some(self.model.clone()),
                    messages,
                    response_schema: IntelligenceJsonSchema::new(
                        "scripted_typed_answer",
                        local_schema,
                    ),
                    validation_schema: request.validation_schema.map(
                        |schema| {
                            IntelligenceJsonSchema::new(
                                "scripted_local_validation",
                                schema,
                            )
                        },
                    ),
                    temperature: None,
                    generation: Some(IntelligenceGenerationPolicy {
                        max_output_tokens: 2500,
                        provider: self.provider.clone(),
                        free_only: self.provider == NEMOTRON_PROVIDER,
                        reasoning_enabled: false,
                    }),
                },
                options,
            )
            .await?;
        let content = response.content.to_string();
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":content}),
            content: Some(content),
            tool_calls: vec![],
            model_snapshot: "scripted-reviewed-20261007".into(),
            response_model: self.model.clone(),
            provider: self.provider.clone(),
            usage: json!({"total_tokens":10}),
        })
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        let ordinal = self
            .classifications
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.rolling_probe.load(std::sync::atomic::Ordering::SeqCst) {
            if ordinal == 0 {
                tokio::time::timeout(Duration::from_secs(3), self.rolling_gate.notified()).await.expect("a fifth candidate must start while the first remains in flight; chunks-of-four deadlock here");
            } else if ordinal == 4 {
                self.rolling_gate.notify_one();
            }
        }
        let identity: MediaID =
            serde_json::from_str(&request.identity).unwrap();
        self.classification_state_bytes
            .lock()
            .unwrap()
            .push(serde_json::to_vec(&request.state).unwrap().len());
        self.classification_identities
            .lock()
            .unwrap()
            .push(identity);
        if self
            .classification_context_rejections
            .lock()
            .unwrap()
            .contains(&identity)
        {
            return Err(IntelligenceProviderError::ProviderStatus {status:413,message:"Upstream provider rejected discovery context (HTTP 413); code=context_limit".into()});
        }
        let judgment = self
            .classification_overrides
            .lock()
            .unwrap()
            .get(&identity)
            .copied()
            .unwrap_or(ScriptedJudgment {
                aggregate_match: 0.8,
                aggregate_sufficient: true,
                criterion_match: 0.8,
                criterion_sufficiency: 0.9,
            });
        Ok(DiscoveryClassificationResponse {
            identity: request.identity,
            query_plan_version: request.query_plan_version,
            rubric_revision: request.rubric_revision,
            evidence_hash: request.evidence_hash,
            model_snapshot: "scripted-classifier-20261007".into(),
            match_probability: Some(judgment.aggregate_match),
            evidence_sufficient: Some(judgment.aggregate_sufficient),
            evidence_sufficiency_probability: Some(0.9),
            match_missing: DiscoveryMissingValueStatus::Present,
            evidence_missing: DiscoveryMissingValueStatus::Present,
            criteria: request
                .criteria
                .iter()
                .map(|criterion| DiscoveryCriterionJudgment {
                    criterion_id: criterion.id.clone(),
                    match_probability: Some(judgment.criterion_match),
                    evidence_sufficiency_probability: Some(
                        judgment.criterion_sufficiency,
                    ),
                    match_missing: DiscoveryMissingValueStatus::Present,
                    evidence_missing: DiscoveryMissingValueStatus::Present,
                    raw: json!({"scripted":true}),
                })
                .collect(),
            raw: json!({"scripted":true,"research_action":{"priority":self.research_actions.lock().unwrap().get(&identity).copied().unwrap_or("none"),"criterion_id":request.criteria.first().map(|c|c.id.as_str())}}),
            usage: json!({"total_tokens":0}),
            calibrated: false,
        })
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        self.researches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let sources =
            if self.direct && request.identity.starts_with("planning:") {
                vec![ferrex_core::infra::intelligence::DiscoverySourceExcerpt {
                    url: "https://festival.invalid/categories".into(),
                    excerpt: "The Cobalt retrospective covers films from 1994."
                        .into(),
                    retrieved_at: chrono::Utc::now().to_rfc3339(),
                }]
            } else {
                Vec::new()
            };
        Ok(DiscoveryResearchResponse {
            identity: request.identity,
            evidence_hash: request.evidence_hash,
            sources,
            model_snapshot: "scripted-research-20261007".into(),
            usage: json!({"total_tokens":0}),
            cached: false,
        })
    }
}
