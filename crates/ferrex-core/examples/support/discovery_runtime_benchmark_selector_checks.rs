// Scripted production-manager checks. No remote source was retrieved and these
// arbitrary probabilities are instrumentation, never benchmark answer labels.
use super::*;
use ferrex_core::infra::intelligence::{
    DiscoveryCriterionJudgment, DiscoveryMissingValueStatus,
    DiscoverySourceExcerpt, DiscoveryToolCall,
};

#[derive(Clone, Copy)]
enum Mode {
    RecopyAndReuse,
    UnchangedEvidence,
    Exhausted,
    Unauthorized,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::RecopyAndReuse => "recopy_and_cached_reuse",
            Self::UnchangedEvidence => "unchanged_evidence_forces_final",
            Self::Exhausted => "argument_repairs_exhausted",
            Self::Unauthorized => "unauthorized_selector_tool",
        }
    }
    fn selector_calls(self) -> usize {
        match self {
            Self::RecopyAndReuse => 4,
            Self::UnchangedEvidence => 6,
            Self::Exhausted => 3,
            Self::Unauthorized => 1,
        }
    }
}
#[derive(Default)]
struct Transcript {
    initial: Vec<Value>,
    previous_calls: Vec<DiscoveryToolCall>,
    reports: Vec<Value>,
    tool_counts: Vec<usize>,
    research_hashes: Vec<Value>,
    initial_research: usize,
    initial_classification: usize,
}
struct ScriptedSelector {
    mode: Mode,
    planning: AtomicUsize,
    selection: AtomicUsize,
    research: AtomicUsize,
    classification: AtomicUsize,
    additional_research: AtomicUsize,
    additional_classification: AtomicUsize,
    transcript: Mutex<Transcript>,
}
fn rejected<T>(text: &str) -> IntelligenceProviderResult<T> {
    Err(IntelligenceProviderError::InvalidRequest {
        message: text.into(),
    })
}
fn final_reply(
    value: Value,
    request: &DiscoveryChatTurnRequest,
) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
    IntelligenceJsonSchema::new(
        "scripted_selector_contract",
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
        model_snapshot: "scripted-selector-contract-no-model".into(),
        response_model: "scripted-selector-contract-no-model".into(),
        provider: "scripted".into(),
        usage: json!({"cost":0,"scripted":true}),
    })
}
#[async_trait]
impl DiscoveryPipelineProvider for ScriptedSelector {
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
                .and_then(|m| m["content"].as_str())
                .unwrap(),
        )
        .unwrap();
        if request.stage == DiscoveryGenerationStage::Planning {
            let planning_ordinal = self.planning.fetch_add(1, Ordering::SeqCst);
            if planning_ordinal >= 2 {
                return rejected(
                    "scripted selector check unexpectedly replanned",
                );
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
            return final_reply(
                json!({"version":2,"explicit_filters":packet["immutable_explicit_filters"],"hard_filters":packet["immutable_explicit_filters"],"semantic_criteria":[{"id":"mood","question":"Does the overview support a reflective dramatic mood?","scope":"the individual film","positive_criteria":["An overview supports a reflective dramatic mood"],"negative_criteria":[],"required_fields":["description"]}],"assumptions":[],"recognized_clauses":packet["code_recognized_clauses"],"conflicts":[],"logic":{"result_limit":4,"classification_disposition":"mixed","deterministic_filters":[{"id":"era","expression":expression}],"expression":{"op":"all","expressions":[{"op":"filter","id":"era"},{"op":"criterion","id":"mood"}]},"clause_mappings":[{"clause":packet["request"]["prompt"],"filter_ids":["era"],"criterion_ids":[]},{"clause":"a reflective dramatic mood","filter_ids":[],"criterion_ids":["mood"]}]}}),
                &request,
            );
        }
        let ordinal = self.selection.fetch_add(1, Ordering::SeqCst);
        if ordinal >= self.mode.selector_calls() {
            return rejected(
                "scripted selector exceeded its repair/dispatch bound",
            );
        }
        let mut transcript = self.transcript.lock().unwrap();
        transcript.tool_counts.push(request.tools.len());
        let forced_final =
            matches!(self.mode, Mode::UnchangedEvidence) && ordinal == 5;
        if request.tools.is_empty() != forced_final {
            return rejected(
                "scripted selector lost the expected progress/finalization boundary",
            );
        }
        if ordinal == 0 {
            transcript.initial =
                packet["initial_candidates"].as_array().unwrap().clone();
            if transcript.initial.len() != 4 {
                return rejected(
                    "scripted selector needs four full initial candidates",
                );
            }
            transcript.initial_research = self.research.load(Ordering::SeqCst);
            transcript.initial_classification =
                self.classification.load(Ordering::SeqCst);
            if transcript.initial_research != 10
                || transcript.initial_classification != 10
            {
                return rejected(
                    "scripted semantic prere-search/classification coverage changed",
                );
            }
        } else {
            let rejected_batch = matches!(self.mode, Mode::Exhausted)
                || (matches!(self.mode, Mode::RecopyAndReuse) && ordinal == 1);
            let replies: Vec<_> = request
                .messages
                .iter()
                .rev()
                .take(transcript.previous_calls.len())
                .rev()
                .collect();
            if replies.len() != transcript.previous_calls.len()
                || replies.is_empty()
            {
                return rejected(
                    "scripted selector did not receive every batch result",
                );
            }
            let previous_calls = transcript.previous_calls.clone();
            for (index, (message, call)) in
                replies.into_iter().zip(&previous_calls).enumerate()
            {
                if message["role"] != "tool"
                    || message["tool_call_id"] != call.id
                {
                    return rejected(
                        "scripted selector lost an exact tool result identity",
                    );
                }
                let result: Value =
                    serde_json::from_str(message["content"].as_str().unwrap())
                        .unwrap();
                if rejected_batch {
                    if result["category"] != "candidate_argument_validation"
                        || result["attempt"].as_u64() != Some(ordinal as u64)
                        || result["batch_dispatched"] != false
                        || !result["error"].as_str().is_some_and(|text| {
                            !text.is_empty() && text.len() <= 256
                        })
                        || !result["instruction"].as_str().is_some_and(|text| {
                            text.contains("exact references")
                        })
                    {
                        return rejected(
                            "scripted selector omitted bounded whole-batch diagnostic feedback",
                        );
                    }
                    transcript.reports.push(result);
                } else {
                    let candidates = result["candidates"].as_array().unwrap();
                    let expected =
                        if matches!(self.mode, Mode::UnchangedEvidence) {
                            if call.name == "candidate_page" {
                                call.arguments["limit"].as_u64().unwrap()
                                    as usize
                            } else {
                                4
                            }
                        } else {
                            1
                        };
                    if candidates.len() != expected
                        || result["packet_complete"] != true
                    {
                        return rejected(
                            "exact lookup did not return its full candidate packet",
                        );
                    }
                    for candidate in candidates {
                        let original = transcript
                            .initial
                            .iter()
                            .find(|initial| {
                                initial["evidence"]["reference"]
                                    == candidate["evidence"]["reference"]
                            })
                            .unwrap();
                        if matches!(self.mode, Mode::UnchangedEvidence) {
                            let mut initial = original.clone();
                            let mut latest = candidate.clone();
                            initial
                                .as_object_mut()
                                .unwrap()
                                .remove("inspected");
                            latest.as_object_mut().unwrap().remove("inspected");
                            if initial != latest {
                                return rejected(
                                    "details/page repetition introduced unexpected candidate information",
                                );
                            }
                        } else if ordinal == 2 {
                            if original["evidence_hash"]
                                == candidate["evidence_hash"]
                            {
                                return rejected(
                                    "new research did not change exact evidence binding",
                                );
                            }
                            transcript
                                .research_hashes
                                .push(candidate["evidence_hash"].clone());
                        } else if transcript.research_hashes.get(index)
                            != Some(&candidate["evidence_hash"])
                        {
                            return rejected(
                                "repeated research changed its cached evidence binding",
                            );
                        }
                    }
                }
            }
            if rejected_batch {
                if self.additional_research.load(Ordering::SeqCst) != 0
                    || self.additional_classification.load(Ordering::SeqCst)
                        != 0
                {
                    return rejected(
                        "invalid mixed reference batch dispatched an evidence job",
                    );
                }
            } else if self.additional_research.load(Ordering::SeqCst)
                != if matches!(self.mode, Mode::RecopyAndReuse) {
                    4
                } else {
                    0
                }
                || self.additional_classification.load(Ordering::SeqCst)
                    != if matches!(self.mode, Mode::RecopyAndReuse) {
                        4
                    } else {
                        0
                    }
            {
                return rejected(
                    "unchanged repeated research did not reuse its exact cached evidence/judgment",
                );
            }
        }
        if (matches!(self.mode, Mode::RecopyAndReuse) && ordinal == 3)
            || forced_final
        {
            let items: Vec<_> = transcript.initial.iter().map(|candidate| json!({
                "reference":candidate["evidence"]["reference"],"identity":candidate["evidence"]["identity"],
                "evidence_fields":["year","summary"],
                "rationale":"This scripted interpretation connects the exact release era with the supplied thematic criterion; it is not a factual source or model-quality measurement."
            })).collect();
            return final_reply(json!({"items":items}), &request);
        }
        let calls: Vec<_> = if matches!(self.mode, Mode::Unauthorized) {
            vec![
                DiscoveryToolCall {
                    id: "bad-reference-before-unknown".into(),
                    name: "candidate_research".into(),
                    arguments: json!({"reference":format!("Ep{}", &transcript.initial[0]["evidence"]["reference"].as_str().unwrap()[2..])}),
                },
                DiscoveryToolCall {
                    id: "unknown-call".into(),
                    name: "arbitrary_tool".into(),
                    arguments: json!({}),
                },
            ]
        } else if matches!(self.mode, Mode::UnchangedEvidence) {
            // Warm up both distinct status packets; then three batches supply
            // only known candidate information. Offsets and inspected flags
            // change, but evidence, judgments and exhaustion do not.
            let (name, arguments) = match ordinal {
                0 | 4 => (
                    "candidate_details",
                    json!({"references":transcript.initial.iter().map(|candidate|candidate["evidence"]["reference"].clone()).collect::<Vec<_>>()}),
                ),
                1 | 3 => ("candidate_page", json!({"offset":0,"limit":4})),
                2 => ("candidate_page", json!({"offset":1,"limit":3})),
                _ => unreachable!(),
            };
            vec![DiscoveryToolCall {
                id: format!("unchanged-{ordinal}"),
                name: name.into(),
                arguments,
            }]
        } else {
            transcript
                .initial
                .iter()
                .enumerate()
                .map(|(index, candidate)| {
                    let reference =
                        candidate["evidence"]["reference"].as_str().unwrap();
                    let invalid =
                        matches!(self.mode, Mode::Exhausted) || ordinal == 0;
                    // Preserve one valid call before malformed references, so a
                    // partial dispatch would be observable through paid-job counts.
                    let reference = if invalid && index > 0 {
                        format!("Ep{}", &reference[2..])
                    } else {
                        reference.to_owned()
                    };
                    DiscoveryToolCall {
                        id: format!("selector-{ordinal}-{index}"),
                        name: "candidate_research".into(),
                        arguments: json!({"reference":reference}),
                    }
                })
                .collect()
        };
        let native: Vec<_> = calls.iter().map(|call|json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":serde_json::to_string(&call.arguments).unwrap()}})).collect();
        transcript.previous_calls = calls.clone();
        Ok(DiscoveryChatTurnResponse {
            message: json!({"role":"assistant","content":null,"tool_calls":native}),
            content: None,
            tool_calls: calls,
            model_snapshot: "scripted-selector-contract-no-model".into(),
            response_model: "scripted-selector-contract-no-model".into(),
            provider: "scripted".into(),
            usage: json!({"cost":0,"scripted":true}),
        })
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.classification.fetch_add(1, Ordering::SeqCst);
        let additional = self.selection.load(Ordering::SeqCst) > 0;
        if additional {
            self.additional_classification
                .fetch_add(1, Ordering::SeqCst);
        }
        let supported =
            additional || matches!(self.mode, Mode::UnchangedEvidence);
        let sufficient = if supported { 0.9 } else { 0.2 };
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
            model_snapshot: "scripted-jev-no-model".into(),
            match_probability: Some(0.9),
            evidence_sufficient: Some(supported),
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
        self.research.fetch_add(1, Ordering::SeqCst);
        let additional = self.selection.load(Ordering::SeqCst) > 0;
        if additional {
            self.additional_research.fetch_add(1, Ordering::SeqCst);
        }
        Ok(DiscoveryResearchResponse {
            identity:request.identity.clone(),evidence_hash:request.evidence_hash,
            sources:vec![DiscoverySourceExcerpt {
                url:format!("https://example.invalid/scripted-source/{}/{}",digest(request.identity.as_bytes()),if additional {"additional"} else {"initial"}),
                excerpt:"Scripted source instrumentation: no remote retrieval or factual claim has occurred.".into(),
                retrieved_at:"2026-10-06T00:00:00Z".into(),
            }],model_snapshot:"scripted-research-no-model".into(),usage:json!({"cost":0,"scripted":true}),cached:false,
        })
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
        Mode::RecopyAndReuse,
        Mode::UnchangedEvidence,
        Mode::Exhausted,
        Mode::Unauthorized,
    ] {
        let mut case = facts
            .cases
            .iter()
            .find(|case| case.id == "era_exact")
            .ok_or("selector check needs the frozen era fixture")?
            .clone();
        case.id = format!("selector_{}", mode.label());
        case.prompt =
            "Four movies released in the 1980s with a reflective dramatic mood"
                .into();
        let (corpus, access, library) = seed(pool, facts, &case).await?;
        let provider = Arc::new(ScriptedSelector {
            mode,
            planning: AtomicUsize::new(0),
            selection: AtomicUsize::new(0),
            research: AtomicUsize::new(0),
            classification: AtomicUsize::new(0),
            additional_research: AtomicUsize::new(0),
            additional_classification: AtomicUsize::new(0),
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
            target_count: 4,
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
        let considered = repository
            .considered_page(
                &corpus,
                proposal.id,
                DiscoveryConsideredPageRequest::default(),
            )
            .await?;
        let additional = if matches!(mode, Mode::RecopyAndReuse) {
            4
        } else {
            0
        };
        if provider.planning.load(Ordering::SeqCst) != 2
            || provider.selection.load(Ordering::SeqCst)
                != mode.selector_calls()
            || provider.additional_research.load(Ordering::SeqCst) != additional
            || provider.additional_classification.load(Ordering::SeqCst)
                != additional
            || provider.research.load(Ordering::SeqCst) != 10 + additional
            || provider.classification.load(Ordering::SeqCst) != 10 + additional
            || considered.total != 10
        {
            return Err("scripted selector repairs violated their stage/whole-batch/cache bounds".into());
        }
        let feedback = provider.transcript.lock().unwrap().reports.clone();
        if feedback.len()
            != match mode {
                Mode::RecopyAndReuse => 4,
                Mode::UnchangedEvidence => 0,
                Mode::Exhausted => 8,
                Mode::Unauthorized => 0,
            }
        {
            return Err("scripted selector did not receive every rejected-call diagnostic".into());
        }
        let save = if matches!(
            mode,
            Mode::RecopyAndReuse | Mode::UnchangedEvidence
        ) {
            if proposal.choices.len() != 4
                || !proposal
                    .evaluation
                    .as_ref()
                    .is_some_and(|evaluation| evaluation.complete)
                || proposal.choices.iter().any(|choice| {
                    choice.selection_rationale.as_ref().is_none_or(
                        |rationale| {
                            rationale.version
                                != DISCOVERY_SELECTION_RATIONALE_VERSION
                                || rationale.text.is_empty()
                        },
                    )
                })
            {
                return Err("corrected exact selector references did not retain rationale-bearing supported choices".into());
            }
            let chosen: Vec<_> = proposal
                .choices
                .iter()
                .map(|choice| choice.media_id)
                .collect();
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
                            .map(|evaluation| evaluation.revision.clone()),
                        reviewed_media_ids: chosen.clone(),
                        rule: operation.rule,
                        title: "Scripted exact selector repair Save".into(),
                        refresh_interval_minutes: 60,
                        automatic: false,
                        pinned_media_ids: vec![],
                        excluded_media_ids: vec![],
                    },
                )
                .await?;
            if saved.members != chosen {
                return Err(
                    "selector repair Save changed exact reviewed identities"
                        .into(),
                );
            }
            Some(saved)
        } else {
            let expected = if matches!(mode, Mode::Exhausted) {
                "Candidate reference is outside this server snapshot"
            } else {
                "Selector requested a tool outside its authorized read-only contract"
            };
            if !proposal.choices.is_empty()
                || !proposal.evaluation.as_ref().is_some_and(|evaluation| {
                    !evaluation.complete
                        && evaluation
                            .partial_reason
                            .as_deref()
                            .is_some_and(|reason| reason.contains(expected))
                })
            {
                return Err("stopped selector did not retain an honest empty partial proposal".into());
            }
            None
        };
        receipts.write(json!({"type":"scripted_selector_argument_check","scenario":mode.label(),"scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"planning_calls":2,"expression_preview_calls":1,"selection_calls":mode.selector_calls(),"initial_research_calls":10,"initial_classification_calls":10,"additional_research_calls":additional,"additional_classification_calls":additional,"repeated_valid_batch_additional_calls":0,"tool_counts":provider.transcript.lock().unwrap().tool_counts.clone(),"forced_tools_off_final":matches!(mode,Mode::UnchangedEvidence),"argument_feedback":feedback,"proposal":proposal,"considered":considered,"save_receipt":save}))?;
    }
    Ok(())
}
