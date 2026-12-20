use super::*;
use crate::{
    application::lab_selection::canonical_hash,
    database::repositories::semantic_discovery::EvaluatedCandidate,
    domain::intelligence::{
        IntelligenceChatCompletion, IntelligenceTokenUsage,
    },
    infra::intelligence::{
        DEFAULT_HOSTED_MODEL, DiscoveryChatTurnRequest,
        DiscoveryGenerationStage, DiscoveryModelProfile,
        DiscoveryReliabilityProvider, DiscoveryStageSettings,
    },
};

const HOSTED_PACKET_CANDIDATES: usize = 48;
// Leave the existing correction-message reserve inside the adapter's 64 KiB cap.
const HOSTED_PACKET_BYTES: usize = 56 * 1024;

fn hosted_wire_schema(schema: &IntelligenceJsonSchema) -> Value {
    selection::selection_wire_schema(&schema.schema)
}

fn hosted_turn_request(
    messages: &[IntelligenceChatMessage],
    schema: &IntelligenceJsonSchema,
    validation_schema: Option<&IntelligenceJsonSchema>,
) -> Result<DiscoveryChatTurnRequest> {
    Ok(DiscoveryChatTurnRequest {
        stage: DiscoveryGenerationStage::Selection,
        profile: DiscoveryModelProfile::Hosted,
        output_recovery: false,
        messages: messages
            .iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<Vec<_>, _>>()?,
        tools: Vec::new(),
        response_schema: Some(hosted_wire_schema(schema)),
        validation_schema: Some(
            validation_schema.unwrap_or(schema).schema.clone(),
        ),
    })
}

fn hosted_messages(
    context: &DiscoveryComparisonContext,
    mut messages: Vec<IntelligenceChatMessage>,
    rows: &[EvaluatedCandidate],
) -> Result<Vec<IntelligenceChatMessage>> {
    let mut packet: Value = serde_json::from_str(&messages[1].content)?;
    let total = context
        .base_proposal
        .evaluation
        .as_ref()
        .map(|snapshot| snapshot.evaluated_count)
        .unwrap_or(context.base_proposal.coverage.candidate_works);
    packet["comparison_packet"] = json!({"candidate_count":context.base_proposal.candidates.len(),
        "frozen_candidate_count":total,"complete":context.base_proposal.candidates.len()==total,
        "max_candidate_count":HOSTED_PACKET_CANDIDATES,
        "source_primary_count":context.base_proposal.choices.len(),
        "source_primary_included_count":context.base_proposal.choices.iter().filter(|choice|
            context.base_proposal.candidates.iter().any(|candidate|candidate.metadata.media_id==choice.media_id)).count()});
    if let Some(plan) = &context.base_proposal.query_plan {
        packet["query_plan"] = serde_json::to_value(plan)?;
        packet["source_evaluation_revision"] = json!(
            context
                .base_proposal
                .evaluation
                .as_ref()
                .map(|snapshot| &snapshot.revision)
        );
        for candidate in packet["candidates"].as_array_mut().unwrap() {
            let row = rows
                .iter()
                .find(|row| row.evidence.reference == candidate["reference"])
                .ok_or_else(|| {
                    invalid("Frozen Hosted candidate evidence is unavailable")
                })?;
            if canonical_hash(&row.evidence)? != row.evidence_hash
                || row.judgment.as_ref().is_some_and(|judgment| {
                    judgment.evidence_hash != row.evidence_hash
                        || judgment.media_id != row.evidence.metadata.media_id
                })
            {
                return Err(MediaError::Conflict(
                    "Frozen Hosted evidence or classifier binding changed"
                        .into(),
                ));
            }
            candidate["evidence_hash"] = json!(row.evidence_hash);
            candidate["advisory_classifier"] = row
                .judgment
                .as_ref()
                .map(|judgment| {
                    selection::advisory_classifier_packet(judgment, Some(plan))
                })
                .unwrap_or(Value::Null);
            candidate["classification_available"] =
                json!(row.judgment.is_some());
            if let Some(details) = &row.evidence.details {
                candidate["catalog_details"] = json!({
                    "credits":details.credits.iter().take(8).map(|s|bounded(s,160)).collect::<Vec<_>>(),
                    "keywords":details.keywords.iter().take(16).map(|s|bounded(s,120)).collect::<Vec<_>>(),
                    "context":details.context.iter().take(6).map(|s|bounded(s,240)).collect::<Vec<_>>(),
                    "missing_information":details.missing_information.iter().take(8).map(|s|bounded(s,160)).collect::<Vec<_>>(),
                    "research_sources":details.research_sources.iter().take(3).collect::<Vec<_>>()
                });
            }
        }
    }
    messages[0].content.push_str(" This is a bounded comparison of a frozen candidate packet. Evaluate the user's intent and any supplied query-plan semantic criteria. Persisted classifier probabilities are uncalibrated advisory evidence, never rejection thresholds or proof of suitability. Uncertainty cannot waive a hard filter, identity check or required Keep. The packet coverage reports its bounds; do not claim to have evaluated omitted candidates.");
    messages[1].content = serde_json::to_string(&packet)?;
    Ok(messages)
}

fn hosted_packet_revision(
    context: &DiscoveryComparisonContext,
    messages: &[IntelligenceChatMessage],
) -> Result<String> {
    let packet: Value = serde_json::from_str(&messages[1].content)?;
    canonical_hash(&json!({"source_snapshot":context.base_proposal.evaluation,
        "query_plan":context.base_proposal.query_plan,"included_packet":packet}))
}

impl IntelligenceRunManager {
    pub(super) fn discovery_reliability_provider(
        &self,
    ) -> Result<Arc<dyn pipeline::DiscoveryPipelineProvider>> {
        self.current_discovery_settings_provider()
            .map_err(|error| invalid(sanitized_provider_error(&error).message))
    }

    pub(super) fn hosted_stage_settings(
        &self,
        stage: DiscoveryGenerationStage,
    ) -> DiscoveryStageSettings {
        if let Some(settings) =
            self.reliability_provider.lock().ok().and_then(|provider| {
                provider.as_ref().and_then(|p| p.hosted_settings(stage))
            })
        {
            return settings;
        }
        if self.config.provider_name == "qwen4" {
            return crate::infra::intelligence::QwenDiscovery::settings();
        }
        let name = match stage {
            DiscoveryGenerationStage::Planning => "PLANNING",
            DiscoveryGenerationStage::Selection => "SELECTION",
        };
        let model =
            std::env::var(format!("FERREX_DISCOVERY_RELIABILITY_{name}_MODEL"))
                .ok()
                .or_else(|| self.config.default_model.clone())
                .unwrap_or_else(|| DEFAULT_HOSTED_MODEL.into());
        let provider = std::env::var(format!(
            "FERREX_DISCOVERY_RELIABILITY_{name}_PROVIDER"
        ))
        .unwrap_or_else(|_| {
            model.split('/').next().unwrap_or("inception").into()
        });
        DiscoveryStageSettings { model, provider }
    }

    fn discovery_hosted_only(&self) -> bool {
        self.reliability_provider
            .lock()
            .ok()
            .and_then(|provider| {
                provider.as_ref().map(|provider| provider.hosted_only())
            })
            .unwrap_or_else(|| {
                DiscoveryReliabilityProvider::configured_hosted_only()
                    .unwrap_or(true)
            })
    }

    /// Advertise the same routing policy used before reserving new discovery work.
    pub fn discovery_pipeline_profiles(&self) -> Vec<DiscoveryPipelineProfile> {
        let enabled = self
            .reliability_provider
            .lock()
            .ok()
            .is_some_and(|provider| provider.is_some())
            || std::env::var("FERREX_DISCOVERY_RELIABILITY_ENABLED")
                .is_ok_and(|value| matches!(value.as_str(), "1" | "true"));
        if !enabled
            || !self.config.enabled
            || !matches!(
                self.config.provider_name.as_str(),
                "openrouter" | "qwen4"
            )
            || self
                .config
                .default_model
                .as_ref()
                .is_none_or(|model| model.trim().is_empty())
        {
            return Vec::new();
        }
        if self.discovery_hosted_only() {
            vec![DiscoveryPipelineProfile::Hosted]
        } else {
            vec![
                DiscoveryPipelineProfile::Super,
                DiscoveryPipelineProfile::Hosted,
            ]
        }
    }

    pub fn discovery_provider_profiles(&self) -> Vec<DiscoveryProviderProfile> {
        let only_hosted = self.discovery_hosted_only();
        let hosted =
            self.hosted_stage_settings(DiscoveryGenerationStage::Selection);
        self.discovery_pipeline_profiles()
            .into_iter()
            .map(|profile| match profile {
                DiscoveryPipelineProfile::Hosted => DiscoveryProviderProfile {
                    id: "luna".into(),
                    model: hosted.model.clone(),
                    is_default: only_hosted
                        || self.config.default_model.as_deref()
                            != Some(NEMOTRON_MODEL),
                },
                DiscoveryPipelineProfile::Super => DiscoveryProviderProfile {
                    id: "super".into(),
                    model: NEMOTRON_MODEL.into(),
                    is_default: !only_hosted
                        && self.config.default_model.as_deref()
                            == Some(NEMOTRON_MODEL),
                },
                DiscoveryPipelineProfile::Astra => {
                    unreachable!("Astra is never an available profile")
                }
            })
            .collect()
    }

    /// Hosted supports reviewed planning/selection and explicit frozen comparisons.
    pub fn hosted_discovery_profile(&self) -> Option<DiscoveryProviderProfile> {
        self.discovery_provider_profiles()
            .into_iter()
            .find(|profile| profile.id == "luna")
            .map(|mut profile| {
                profile.model = self
                    .hosted_stage_settings(DiscoveryGenerationStage::Selection)
                    .model;
                profile
            })
    }

    /// This profile exists only on the dedicated loopback-only manager created
    /// by server bootstrap. Normal Discovery never selects it implicitly.
    pub fn local_discovery_profile(&self) -> Option<DiscoveryProviderProfile> {
        (self.config.enabled
            && !self.discovery_hosted_only()
            && self.config.provider_name == "local-discovery-comparison")
            .then(|| self.config.default_model.clone())
            .flatten()
            .filter(|model| !model.trim().is_empty())
            .map(|model| DiscoveryProviderProfile {
                id: "local".into(),
                model,
                is_default: false,
            })
    }

    pub async fn prepare_discovery_comparison(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryComparisonRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
    ) -> Result<PreparedDiscoveryRun> {
        let profile = match request.profile {
            DiscoveryComparisonProfile::Local => self.local_discovery_profile(),
            DiscoveryComparisonProfile::Hosted => {
                self.hosted_discovery_profile()
            }
        }
        .ok_or_else(|| {
            invalid("The requested comparison profile is not configured")
        })?;
        let mut context = repository
            .prepare_comparison_request(&corpus, request, profile.model)
            .await?;
        if context.request.profile == DiscoveryComparisonProfile::Hosted {
            self.prepare_hosted_packet(&repository, &corpus, &mut context)
                .await?;
        }
        let mut effective = context.base_proposal.request.clone();
        effective.request_id = context.request.request_id;
        self.prepare_discovery_operation(
            corpus,
            effective,
            repository,
            content_access,
            None,
            false,
            None,
            Some(context),
        )
        .await
    }

    async fn prepare_hosted_packet(
        &self,
        repository: &SemanticDiscoveryRepository,
        corpus: &AuthorizedCorpus,
        context: &mut DiscoveryComparisonContext,
    ) -> Result<()> {
        let parent = &context.base_proposal;
        if parent.request.pinned_media_ids.len() > HOSTED_PACKET_CANDIDATES {
            return Err(invalid(
                "Required Keeps exceed the bounded Hosted packet; no model was called",
            ));
        }
        let rows = if parent.evaluation.is_some() {
            if parent.query_plan.is_none() {
                return Err(invalid(
                    "Frozen Hosted evaluation has no query plan",
                ));
            }
            let mut preferred = parent.request.pinned_media_ids.clone();
            for choice in &parent.choices {
                if preferred.len() >= HOSTED_PACKET_CANDIDATES {
                    break;
                }
                if !preferred.contains(&choice.media_id) {
                    preferred.push(choice.media_id);
                }
            }
            let fetched =
                repository.evaluated_for_ids(parent.id, &preferred).await?;
            if fetched.len() != preferred.len() {
                return Err(MediaError::Conflict("A required Keep or source primary is outside the frozen evaluation".into()));
            }
            let mut rows: Vec<_> = preferred
                .iter()
                .map(|id| {
                    fetched
                        .iter()
                        .find(|row| row.evidence.metadata.media_id == *id)
                        .unwrap()
                        .clone()
                })
                .collect();
            for candidate in repository
                .evaluated_window(
                    parent.id,
                    0,
                    HOSTED_PACKET_CANDIDATES,
                    DiscoveryConsideredSort::Relevance,
                )
                .await?
            {
                if !rows.iter().any(|row| {
                    row.evidence.metadata.media_id
                        == candidate.evidence.metadata.media_id
                }) {
                    rows.push(candidate);
                }
            }
            rows.truncate(HOSTED_PACKET_CANDIDATES);
            rows
        } else {
            Vec::new()
        };
        let mut candidates: Vec<_> = if parent.evaluation.is_some() {
            rows.iter().map(|row| row.evidence.clone()).collect()
        } else {
            let mut candidates: Vec<_> = parent
                .candidates
                .iter()
                .filter(|evidence| {
                    parent
                        .request
                        .pinned_media_ids
                        .contains(&evidence.metadata.media_id)
                })
                .cloned()
                .collect();
            for evidence in &parent.candidates {
                if !candidates.iter().any(|candidate| {
                    candidate.metadata.media_id == evidence.metadata.media_id
                }) {
                    candidates.push(evidence.clone());
                }
            }
            candidates.truncate(HOSTED_PACKET_CANDIDATES);
            candidates
        };
        let mut request = parent.request.clone();
        if let Some(eligibility) = &parent.eligibility {
            request.filters = eligibility.filters.clone();
        }
        loop {
            context.base_proposal.candidates = candidates.clone();
            let (schema, messages) = selection::selection_input(
                &request,
                &candidates,
                &context.base_proposal.reference_context,
                &context.base_proposal.coverage,
                context.base_proposal.eligibility.is_some(),
            )?;
            let messages = hosted_messages(context, messages, &rows)?;
            if serde_json::to_vec(&hosted_turn_request(
                &messages,
                &schema,
                Some(&schema),
            )?)?
            .len()
                <= HOSTED_PACKET_BYTES
            {
                context.evidence_revision =
                    hosted_packet_revision(context, &messages)?;
                break;
            }
            let index = candidates.iter().rposition(|candidate| !request.pinned_media_ids.contains(&candidate.metadata.media_id))
                .ok_or_else(|| invalid("Required Keeps exceed the Hosted input-byte budget; no model was called"))?;
            candidates.remove(index);
        }
        repository
            .revalidate_comparison_packet(corpus, &context.base_proposal)
            .await?;
        Ok(())
    }

    pub(super) async fn hosted_comparison_messages(
        &self,
        run: &PreparedDiscoveryRun,
        messages: Vec<IntelligenceChatMessage>,
    ) -> Result<Vec<IntelligenceChatMessage>> {
        let context = run
            .comparison
            .as_ref()
            .ok_or_else(|| invalid("Hosted comparison context is missing"))?;
        let rows = if context.base_proposal.evaluation.is_some() {
            run.repository
                .evaluated_for_ids(
                    context.base_proposal.id,
                    &context
                        .base_proposal
                        .candidates
                        .iter()
                        .map(|candidate| candidate.metadata.media_id)
                        .collect::<Vec<_>>(),
                )
                .await?
        } else {
            Vec::new()
        };
        let messages = hosted_messages(context, messages, &rows)?;
        if hosted_packet_revision(context, &messages)?
            != context.evidence_revision
        {
            return Err(MediaError::Conflict(
                "Frozen Hosted packet revision changed".into(),
            ));
        }
        Ok(messages)
    }

    /// Adapts the frozen-packet comparison to the existing shared-budget transport.
    /// The advisory local schema stays permissive; the hosted wire schema is strict.
    pub(super) async fn hosted_discovery_completion(
        &self,
        run: &PreparedDiscoveryRun,
        request: IntelligenceChatCompletionRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<(IntelligenceChatCompletion, Value)> {
        let invalid_request =
            |message: &str| IntelligenceProviderError::InvalidRequest {
                message: message.into(),
            };
        let hosted = run
            .reliability
            .as_ref()
            .and_then(|provider| {
                provider.hosted_settings(DiscoveryGenerationStage::Selection)
            })
            .ok_or_else(|| {
                invalid_request(
                    "Hosted comparison has no captured routing settings",
                )
            })?;
        if request.model.as_deref() != Some(hosted.model.as_str()) {
            return Err(invalid_request(
                "Hosted comparison has an unexpected model binding",
            ));
        }
        let provider = run.reliability.as_ref().ok_or_else(|| {
            invalid_request("Hosted comparison has no shared-budget provider")
        })?;
        let turn = hosted_turn_request(
            &request.messages,
            &request.response_schema,
            request.validation_schema.as_ref(),
        )
        .map_err(|_| {
            invalid_request("Hosted comparison messages could not be encoded")
        })?;
        let response = provider.chat(turn, options).await?;
        // The real adapter checks the pinned endpoint and receipt. Also keep this
        // boundary strict for injected providers and prevent accidental routing drift.
        let family = response
            .model_snapshot
            .rsplit_once('-')
            .map(|(family, _)| family)
            .unwrap_or(&response.model_snapshot);
        if (response.model_snapshot != hosted.model && family != hosted.model)
            || !response.provider.eq_ignore_ascii_case(&hosted.provider)
            || (response.response_model != hosted.model
                && response.response_model != response.model_snapshot)
            || !response.tool_calls.is_empty()
        {
            return Err(IntelligenceProviderError::ProviderRejectedOptions {
                message: "Hosted comparison received a different model/provider or unexpected tools".into(),
            });
        }
        let content = response.content.as_deref().ok_or_else(|| {
            IntelligenceProviderError::MalformedOutput {
                message: "Hosted comparison omitted its selection".into(),
            }
        })?;
        let content = serde_json::from_str(content).map_err(|_| {
            IntelligenceProviderError::MalformedOutput {
                message: "Hosted comparison returned invalid selection JSON"
                    .into(),
            }
        })?;
        let receipt = json!({"profile":"luna","requested_model":hosted.model,
            "endpoint_model_snapshot":response.model_snapshot,"response_model":response.response_model,
            "provider":response.provider,"usage":response.usage});
        Ok((
            IntelligenceChatCompletion {
                model: hosted.model,
                content,
                attempts: 1,
                usage: IntelligenceTokenUsage {
                    prompt_tokens: response.usage["prompt_tokens"].as_u64(),
                    completion_tokens: response.usage["completion_tokens"]
                        .as_u64(),
                    total_tokens: response.usage["total_tokens"].as_u64(),
                    cost_microusd: None,
                },
            },
            receipt,
        ))
    }

    pub(super) async fn compare_packet(
        &self,
        run: &PreparedDiscoveryRun,
        deadline: Instant,
        context: &DiscoveryComparisonContext,
    ) -> Result<DiscoveryProposal> {
        let parent = &context.base_proposal;
        run.repository
            .revalidate_comparison_packet(&run.corpus, parent)
            .await?;
        let copied_plan = if context.request.profile
            == DiscoveryComparisonProfile::Hosted
            && parent.evaluation.is_some()
        {
            let revision = run
                .repository
                .copy_frozen_evaluation(&run.corpus, parent, run.proposal_id)
                .await?;
            run.repository
                .mark_inspected(
                    run.proposal_id,
                    &parent
                        .candidates
                        .iter()
                        .map(|candidate| candidate.metadata.media_id)
                        .collect::<Vec<_>>(),
                )
                .await?;
            Some(revision)
        } else {
            None
        };
        let mut corrections = 1;
        let selected = self
            .select_discovery_packet(
                run,
                &parent.candidates,
                &parent.reference_context,
                &parent.coverage,
                &mut corrections,
                deadline,
            )
            .await?;
        let mut choices = selected.choices;
        if copied_plan.is_some() {
            let rows = run
                .repository
                .evaluated_for_ids(
                    run.proposal_id,
                    &choices
                        .iter()
                        .map(|choice| choice.media_id)
                        .collect::<Vec<_>>(),
                )
                .await?;
            for choice in &mut choices {
                let row = rows
                    .iter()
                    .find(|row| {
                        row.evidence.metadata.media_id == choice.media_id
                    })
                    .ok_or_else(|| {
                        invalid(
                            "Hosted choice is outside its copied evaluation",
                        )
                    })?;
                choice.uncertain = None;
                let read_handles = row
                    .evidence
                    .details
                    .iter()
                    .flat_map(|d| d.research_sources.iter().take(3))
                    .filter_map(|s| s.binding.as_ref())
                    .map(|b| {
                        (row.evidence.metadata.media_id, b.source_hash.clone())
                    })
                    .collect();
                selection::validate_source_provenance(
                    choice,
                    &row.evidence,
                    &read_handles,
                );
            }
        }
        if let Some(order) = &context.retained_order {
            crate::application::discovery_refinement::order_refinement_choices(
                &mut choices,
                order,
            );
        }
        run.repository
            .revalidate_comparison_packet(&run.corpus, parent)
            .await?;
        selection::hydrate_choices(self, run, &mut choices, &parent.candidates)
            .await?;
        run.repository
            .revalidate_comparison_packet(&run.corpus, parent)
            .await?;
        target_binding::revalidate_references(run, &parent.reference_context)
            .await?;
        self.check_discovery_authority(run).await?;
        let label = match context.request.profile {
            DiscoveryComparisonProfile::Local => "local",
            DiscoveryComparisonProfile::Hosted => "Hosted",
        };
        let mut notices = vec![format!(
            "Explicit {label} comparison using the original authorized candidate packet and constraints; no new retrieval, classification or research"
        )];
        let packet_total = parent
            .evaluation
            .as_ref()
            .map(|snapshot| snapshot.evaluated_count)
            .unwrap_or(parent.coverage.candidate_works);
        let packet_partial = parent.candidates.len() < packet_total;
        let partial = packet_partial.then(|| format!("The configured model inspected a bounded packet of {} of {packet_total} frozen candidates; this is not a full-corpus model comparison",parent.candidates.len()));
        if context.request.profile == DiscoveryComparisonProfile::Hosted {
            notices.push(format!("Hosted packet coverage: {} of {packet_total} frozen candidates; required Keeps and source primary choices precede advisory-relevance alternatives, subject to the input-byte bound",parent.candidates.len()));
            if let Some(reason) = &partial {
                notices.push(reason.clone());
            }
        }
        notices.extend(selected.notices);
        notices.push("Comparison uses current advisory citation handling: missing or unusable citations do not discard identity-valid, eligible choices".into());
        if copied_plan.is_none()
            && parent.selection_contract_version
                != Some(DISCOVERY_SELECTION_CONTRACT_VERSION)
        {
            notices.push("Catalog evidence was reused, but the earlier result used a different selection contract".into());
        }
        if parent.candidates.is_empty() {
            notices.push("The reviewed packet has no eligible candidates; no model was called".into());
        }
        if choices.len() < run.request.target_count {
            notices.push(format!("The {label} model returned fewer supported choices than requested; this is not corpus exhaustion"));
        }
        let evaluation = match copied_plan {
            Some(revision) => {
                let source = parent.evaluation.as_ref().unwrap();
                let reason = match (source.partial_reason.as_ref(), partial) {
                    (Some(original), Some(packet)) => {
                        Some(format!("{original}; {packet}"))
                    }
                    (Some(original), None) => Some(original.clone()),
                    (None, reason) => reason,
                };
                Some(
                    run.repository
                        .finalize_evaluation(
                            run.proposal_id,
                            revision,
                            source.complete && !packet_partial,
                            reason,
                            &choices,
                        )
                        .await?,
                )
            }
            None => None,
        };
        run.repository
            .revalidate_comparison_packet(&run.corpus, parent)
            .await?;
        target_binding::revalidate_references(run, &parent.reference_context)
            .await?;
        self.check_discovery_authority(run).await?;
        Ok(DiscoveryProposal {
            query_plan: evaluation.as_ref().and(parent.query_plan.clone()),
            selection_contract_version: Some(if evaluation.is_some() {
                if parent.query_plan.as_ref().is_some_and(|p| p.version >= 3) {
                    5
                } else {
                    parent.selection_contract_version.unwrap_or(3)
                }
            } else {
                DISCOVERY_SELECTION_CONTRACT_VERSION
            }),
            evaluation,
            eligibility: parent.eligibility.clone(),
            id: run.proposal_id,
            run_id: run.run_id,
            owner_id: run.corpus.account_id(),
            server_id: run.corpus.server_id(),
            policy_revision: run.corpus.policy_revision(),
            corpus_revision: run.corpus.corpus_revision(),
            request: run.request.clone(),
            candidates: parent.candidates.clone(),
            reference_context: parent.reference_context.clone(),
            coverage: parent.coverage.clone(),
            choices,
            notices,
            model: context.model.clone(),
        })
    }
}
