//! Fixed discovery phases. This is not an autonomous tool loop.
use super::*;
use crate::{
    api::types::{
        lab::{HardFilters, MediaKind},
        semantic_discovery::*,
    },
    database::{
        repositories::semantic_discovery::{
            CorpusWindowItem, SemanticDiscoveryRepository,
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::{
        content_access::AuthorizedCorpus,
        intelligence::{
            IntelligenceChatCompletionRequest, IntelligenceGenerationPolicy,
            IntelligenceJsonSchema,
        },
    },
    infra::media::providers::tmdb_api_provider::TmdbApiProvider,
};

mod comparison;
mod diagnostics;
#[cfg(feature = "discovery-diagnostics")]
pub fn diagnostic_evidence_export_admitted(
    owner: uuid::Uuid,
    proposal: uuid::Uuid,
    query: &crate::api::types::semantic_discovery::DiscoveryEvidenceExportRequest,
) -> bool {
    diagnostics::export_admitted(owner, proposal, query)
}
mod dispatch;
#[cfg(test)]
mod eligibility;
pub mod pipeline;
pub mod planning;
mod retrieval;
mod runtime_progress;
mod selection;
mod target_binding;
use crate::application::discovery_constraints::norm;
pub use crate::application::discovery_constraints::{
    matches_hard_filters, validate_discovery_request,
};
use crate::application::discovery_plan_edit::DiscoveryPlanEditRules;

pub struct PreparedDiscoveryRun {
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    diagnostics: diagnostics::Capture,
    corpus: AuthorizedCorpus,
    request: DiscoveryRequest,
    reliability: Option<Arc<dyn pipeline::DiscoveryPipelineProvider>>,
    provider_timeout: Duration,
    eligibility: Option<DiscoveryEligibility>,
    refinement: Option<DiscoveryRefinementContext>,
    plan_edit: Option<DiscoveryPlanEditAccepted>,
    comparison: Option<DiscoveryComparisonContext>,
    model_dispatches: dispatch::ModelDispatchBudget,
    usage_known: std::sync::atomic::AtomicBool,
    repository: Arc<SemanticDiscoveryRepository>,
    content_access: Arc<dyn ContentAccessRepository>,
    tmdb: Option<Arc<TmdbApiProvider>>,
    token: CancellationToken,
    progress: runtime_progress::DiscoveryProgressRecorder,
}
pub(super) fn initialize_diagnostics() {
    diagnostics::initialize();
}

impl PreparedDiscoveryRun {
    /// The server-computed refinement retentions fill mandatory reviewed slots.
    /// Candidate-selection expressions apply to the remaining slots, including
    /// when Continue carries these accepted decisions into the same plan.
    /// Current authorization and hard eligibility are revalidated separately.
    fn is_refinement_retention(&self, media_id: MediaID) -> bool {
        self.refinement.as_ref().is_some_and(|context| {
            context.retained_media_ids.contains(&media_id)
        })
    }

    fn reviewed_parent_id(&self) -> Option<Uuid> {
        self.refinement
            .as_ref()
            .map(|c| c.request.base_proposal_id)
            .or_else(|| {
                self.plan_edit.as_ref().map(|c| c.preview.base_proposal_id)
            })
    }

    /// Called only by authenticated HTTP start/refine after preparing a new run.
    /// Capture admission never changes execution authorization or accounting.
    pub fn admit_diagnostics(&mut self, wire_request: &impl serde::Serialize) {
        self.diagnostics = diagnostics::Capture::admit(
            self.corpus.account_id(),
            self.request.request_id,
            self.proposal_id,
            self.run_id,
            wire_request,
        );
        self.diagnostics.record("admitted", || json!({"wire_request":wire_request,"effective_request":self.request}));
    }

    fn selection_request(&self) -> DiscoveryRequest {
        let mut request = self.request.clone();
        if let Some(eligibility) = &self.eligibility {
            request.filters = eligibility.filters.clone();
        }
        request
    }
}
impl std::fmt::Debug for PreparedDiscoveryRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedDiscoveryRun")
            .field("proposal_id", &self.proposal_id)
            .field("run_id", &self.run_id)
            .finish_non_exhaustive()
    }
}

fn invalid(message: impl Into<String>) -> MediaError {
    MediaError::InvalidMedia(message.into())
}
fn eligible(request: &DiscoveryRequest, item: &DiscoveryEvidence) -> bool {
    matches_hard_filters(&request.filters, &item.metadata)
}
fn score(
    item: &DiscoveryEvidence,
    themes: &[String],
    references: &[DiscoveryEvidence],
) -> usize {
    let row = &item.metadata;
    // Retrieval only changes admission order. An absent clue never rejects a
    // candidate, and a lexical hit is not evidence of semantic suitability.
    let keywords = item
        .details
        .as_ref()
        .map(|d| d.keywords.join(" "))
        .unwrap_or_default();
    let text = format!(
        " {} ",
        norm(&format!(
            "{} {} {} {}",
            row.title,
            row.genres.join(" "),
            keywords,
            row.summary.as_deref().unwrap_or("")
        ))
    );
    let words = text
        .split_whitespace()
        .collect::<std::collections::HashSet<_>>();
    themes
        .iter()
        .map(|theme| {
            let matched = theme
                .split_whitespace()
                .filter(|w| w.len() > 2 && words.contains(w))
                .count();
            let exact = usize::from(
                !theme.is_empty() && text.contains(&format!(" {theme} ")),
            );
            matched + 4 * exact
        })
        .sum::<usize>()
        * 4
        + references
            .iter()
            .flat_map(|r| r.metadata.genres.iter())
            .filter(|g| row.genres.contains(g))
            .count()
}
fn facts(evidence: &DiscoveryEvidence) -> Vec<String> {
    let row = &evidence.metadata;
    let mut facts = Vec::new();
    if let Some(year) = row.year {
        facts.push(format!("Release year: {year}"));
    }
    if !row.genres.is_empty() {
        facts.push(format!("Genres: {}", row.genres.join(", ")));
    }
    if let Some(runtime) = row.runtime_minutes {
        facts.push(format!("Runtime: {runtime} minutes"));
    }
    if let Some(summary) = &row.summary {
        facts.push(format!(
            "Catalog summary: {}",
            summary.chars().take(360).collect::<String>()
        ));
    }
    if facts.is_empty() {
        facts.push(
            "Catalog metadata is limited; suitability is unverified".into(),
        );
    }
    facts
}
fn bounded(text: &str, bytes: usize) -> String {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
enum DiscoveryPreparationError {
    Ordinary(MediaError),
    PlanEdit(DiscoveryPlanEditError),
}
impl From<MediaError> for DiscoveryPreparationError {
    fn from(error: MediaError) -> Self {
        Self::Ordinary(error)
    }
}
impl DiscoveryPreparationError {
    fn into_media(self) -> MediaError {
        match self {
            Self::Ordinary(e) => e,
            Self::PlanEdit(e) => MediaError::Conflict(e.message),
        }
    }
    fn into_plan_edit(self) -> DiscoveryPlanEditError {
        match self {
            Self::PlanEdit(e) => e,
            Self::Ordinary(e) => {
                crate::application::discovery_plan_edit::media_error(
                    e,
                    DiscoveryPlanEditErrorCode::PreviewChanged,
                )
            }
        }
    }
}

impl IntelligenceRunManager {
    pub async fn prepare_discovery(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
        tmdb: Option<Arc<TmdbApiProvider>>,
        background: bool,
    ) -> Result<PreparedDiscoveryRun> {
        self.prepare_discovery_with_refinement(
            corpus,
            request,
            repository,
            content_access,
            tmdb,
            background,
            None,
        )
        .await
    }

    pub async fn prepare_discovery_with_refinement(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
        tmdb: Option<Arc<TmdbApiProvider>>,
        background: bool,
        refinement: Option<DiscoveryRefinementContext>,
    ) -> Result<PreparedDiscoveryRun> {
        self.prepare_discovery_operation(
            corpus,
            request,
            repository,
            content_access,
            tmdb,
            background,
            refinement,
            None,
        )
        .await
    }

    async fn prepare_discovery_operation(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
        tmdb: Option<Arc<TmdbApiProvider>>,
        background: bool,
        refinement: Option<DiscoveryRefinementContext>,
        comparison: Option<DiscoveryComparisonContext>,
    ) -> Result<PreparedDiscoveryRun> {
        Box::pin(self.prepare_discovery_operation_inner(
            corpus,
            request,
            repository,
            content_access,
            tmdb,
            background,
            refinement,
            comparison,
            None,
        ))
        .await
        .map_err(DiscoveryPreparationError::into_media)
    }

    /// Explicit accepted-plan start. The caller performs original-command recovery first.
    pub async fn prepare_discovery_plan_edit(
        &self,
        corpus: AuthorizedCorpus,
        accepted: DiscoveryPlanEditAccepted,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
        tmdb: Option<Arc<TmdbApiProvider>>,
    ) -> crate::application::discovery_plan_edit::PlanEditResult<
        PreparedDiscoveryRun,
    > {
        self.ensure_enabled().map_err(|_| {
            DiscoveryPlanEditError::new(
                DiscoveryPlanEditErrorCode::PlanEditUnavailable,
            )
        })?;
        let request = accepted.effective_request()?;
        Box::pin(self.prepare_discovery_operation_inner(
            corpus,
            request,
            repository,
            content_access,
            tmdb,
            false,
            None,
            None,
            Some(accepted),
        ))
        .await
        .map_err(DiscoveryPreparationError::into_plan_edit)
    }

    async fn prepare_discovery_operation_inner(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
        tmdb: Option<Arc<TmdbApiProvider>>,
        background: bool,
        refinement: Option<DiscoveryRefinementContext>,
        comparison: Option<DiscoveryComparisonContext>,
        plan_edit: Option<DiscoveryPlanEditAccepted>,
    ) -> std::result::Result<PreparedDiscoveryRun, DiscoveryPreparationError>
    {
        self.ensure_enabled()?;
        if let Some(context) = &comparison {
            let profile = match context.request.profile {
                DiscoveryComparisonProfile::Local => {
                    self.local_discovery_profile()
                }
                DiscoveryComparisonProfile::Hosted => {
                    self.hosted_discovery_profile()
                }
            };
            if (context.request.profile == DiscoveryComparisonProfile::Local
                && profile.is_none_or(|profile| profile.model != context.model))
                || background
                || refinement.is_some()
                || plan_edit.is_some()
            {
                return Err(invalid(
                    "Comparison requires its explicitly configured profile",
                )
                .into());
            }
        } else if self
            .config
            .default_model
            .as_ref()
            .is_none_or(|model| model.trim().is_empty())
            || !matches!(
                self.config.provider_name.as_str(),
                "openrouter" | "qwen4"
            )
        {
            return Err(invalid(
                "Semantic discovery requires an explicitly configured supported model",
            ).into());
        }
        validate_discovery_request(&request)?;
        let hosted_comparison = comparison.as_ref().is_some_and(|context| {
            context.request.profile == DiscoveryComparisonProfile::Hosted
        });
        if background {
            return Err(invalid(
                "Discovery refresh needs its own enabled collection budget policy",
            ).into());
        }
        // Ordinary discovery has one reviewed path. Only an explicitly selected
        // frozen Local comparison uses the separate completion provider.
        let reliability = if comparison.is_none() || hosted_comparison {
            Some(self.discovery_reliability_provider()?)
        } else {
            None
        };
        if hosted_comparison && comparison.as_ref().is_some_and(|context| {
            reliability.as_ref().and_then(|provider| provider.hosted_settings(crate::infra::intelligence::DiscoveryGenerationStage::Selection))
                .is_none_or(|settings| settings.model != context.model)
        }) {
            return Err(MediaError::Conflict("Discovery model settings changed during comparison preparation. Start the comparison again.".into()).into());
        }
        if comparison.is_none()
            && reliability
                .as_ref()
                .is_some_and(|provider| provider.hosted_only())
            && (request.pipeline.planner_profile
                != DiscoveryPipelineProfile::Hosted
                || request.pipeline.selector_profile
                    != DiscoveryPipelineProfile::Hosted)
        {
            let message = if reliability
                .as_ref()
                .is_some_and(|p| p.local_inference())
            {
                "Only the configured local Discovery profile is enabled. Start a new discovery."
            } else {
                "Only the configured hosted discovery profile is enabled; start a new discovery"
            };
            return Err(invalid(message).into());
        }
        let eligibility = comparison
            .as_ref()
            .and_then(|context| context.base_proposal.eligibility.clone());
        let slot = if background {
            None
        } else {
            Some(corpus.account_id())
        };
        let active_slot = self.reserve_active_slot(slot)?;
        let phases = if plan_edit.is_some() {
            vec![
                "validate_exact_plan",
                "retrieve",
                "enrich",
                "select",
                "validate",
            ]
        } else if comparison.is_some() {
            vec!["compare", "validate"]
        } else if refinement
            .as_ref()
            .is_some_and(|c| c.request.continue_evaluation)
        {
            vec![
                "reuse_saved_plan",
                "retrieve",
                "enrich",
                "select",
                "validate",
            ]
        } else {
            vec!["interpret", "retrieve", "enrich", "select", "validate"]
        };
        let audit_request = IntelligenceRunStartRequest {
            purpose: IntelligenceRunPurpose::Recommendation,
            library_id: None,
            media_id: None,
            prompt: request.prompt.clone(),
            idempotency_key: None,
            model: comparison
                .as_ref()
                .map(|context| context.model.clone())
                .or_else(|| {
                    Some(
                        match request.pipeline.planner_profile {
                            DiscoveryPipelineProfile::Hosted => {
                                reliability.as_ref().and_then(|provider| provider.hosted_settings(crate::infra::intelligence::DiscoveryGenerationStage::Planning))
                                    .map(|settings|settings.model).unwrap_or_else(|| self.config.default_model.clone().unwrap_or_default())
                            }
                            DiscoveryPipelineProfile::Super => NEMOTRON_MODEL.to_owned(),
                            DiscoveryPipelineProfile::Astra => {
                                crate::infra::intelligence::ASTRA_MODEL.to_owned()
                            }
                        }
                        .into(),
                    )
                }),
            caps: Default::default(),
            metadata: json!({"semantic_discovery":{"request_id":request.request_id,"selection_contract_version":DISCOVERY_SELECTION_CONTRACT_VERSION,"phases":phases,"profile":match comparison.as_ref().map(|context| context.request.profile){Some(DiscoveryComparisonProfile::Local)=>"local",Some(DiscoveryComparisonProfile::Hosted)=>"luna",None=>match request.pipeline.planner_profile{DiscoveryPipelineProfile::Hosted=>"luna",DiscoveryPipelineProfile::Astra=>"unsupported_astra",DiscoveryPipelineProfile::Super=>"super"}},"policy_revision":corpus.policy_revision(),"corpus_revision":corpus.corpus_revision(),"use_watch_history":request.use_watch_history,"background":background}}),
        };
        let run_id = match self
            .create_queued_run(
                Uuid::now_v7(),
                &audit_request,
                Some(corpus.account_id()),
            )
            .await
        {
            Ok(id) => id,
            Err(error) => {
                drop(active_slot);
                return Err(error.into());
            }
        };
        let proposal_id = Uuid::now_v7();
        let reservation = if let Some(accepted) = &plan_edit {
            repository
                .reserve_plan_edit_operation(
                    proposal_id,
                    run_id,
                    &corpus,
                    &request,
                    accepted,
                )
                .await
                .map_err(DiscoveryPreparationError::PlanEdit)
        } else {
            repository
                .reserve_operation(
                    proposal_id,
                    run_id,
                    &corpus,
                    &request,
                    background,
                    refinement.as_ref(),
                    comparison.as_ref(),
                )
                .await
                .map_err(DiscoveryPreparationError::Ordinary)
        };
        if let Err(error) = reservation {
            drop(active_slot);
            self.store
                .update_run(
                    run_id,
                    IntelligenceRunUpdate {
                        status: Some(StoreRunStatus::Failed),
                        finished_at: Some(Utc::now()),
                        error_excerpt: Some(
                            "Discovery reservation failed".into(),
                        ),
                        ..Default::default()
                    },
                )
                .await?;
            return Err(error.into());
        }
        let execution = if plan_edit.is_some() {
            DiscoveryProgressExecution::ExactPlan
        } else if comparison.is_some() {
            DiscoveryProgressExecution::Comparison
        } else if refinement
            .as_ref()
            .is_some_and(|c| c.request.continue_evaluation)
        {
            DiscoveryProgressExecution::Continued
        } else {
            DiscoveryProgressExecution::Planned
        };
        let progress = runtime_progress::DiscoveryProgressRecorder::new(
            request.request_id,
            run_id,
            execution,
        );
        if let Err(error) = progress.queued(self).await {
            let failure = terminal_failure(&error);
            let persisted = repository
                .finish_with_failure(proposal_id, None, Some(&failure), false)
                .await;
            drop(active_slot);
            persisted?;
            return Err(error.into());
        }
        let token = CancellationToken::new();
        self.register_active(run_id, active_slot, token.clone());
        let usage_known = reliability.is_none() || hosted_comparison;
        Ok(PreparedDiscoveryRun {
            proposal_id,
            run_id,
            diagnostics: diagnostics::Capture::default(),
            corpus,
            request,
            provider_timeout: if reliability
                .as_ref()
                .is_some_and(|p| p.local_inference())
            {
                self.config.model_timeout
            } else {
                self.config.model_timeout.min(Duration::from_secs(90))
            },
            reliability,
            eligibility,
            refinement,
            plan_edit,
            model_dispatches: dispatch::ModelDispatchBudget::new(
                comparison.is_some(),
            ),
            comparison,
            usage_known: std::sync::atomic::AtomicBool::new(usage_known),
            repository,
            content_access,
            tmdb,
            token,
            progress,
        })
    }
    /// Release a prepared run which will never be executed (for example when
    /// the durable live refresh job could not be written).
    pub async fn abandon_discovery(
        &self,
        run: PreparedDiscoveryRun,
    ) -> Result<()> {
        run.token.cancel();
        let abandoned = DiscoveryFailure::new(
            DiscoveryFailureKind::Cancelled,
            DiscoveryFailureStage::Execution,
            false,
            Default::default(),
        );
        let persisted = run
            .repository
            .finish_with_failure(run.proposal_id, None, Some(&abandoned), true)
            .await;
        run.diagnostics
            .finish("abandoned", || json!({"failure":abandoned}));
        self.unregister_active(run.run_id);
        if persisted? {
            let progress = run
                .progress
                .terminal(DiscoveryProgressState::Cancelled)
                .await?;
            self.append_event(run.run_id, IntelligenceRunEventKind::Cancelled, Some(ApiRunStatus::Cancelled), None, None, None,
                json!({"proposal_id":run.proposal_id,"discovery_progress_v1":progress}), None).await?;
        }
        Ok(())
    }
    pub async fn execute_discovery(
        &self,
        run: PreparedDiscoveryRun,
    ) -> Result<DiscoveryProposal> {
        // Keep the public future small for callers that perform several
        // Discovery operations on a normal Tokio/task or test-thread stack.
        Box::pin(self.execute_discovery_inner(run)).await
    }

    async fn execute_discovery_inner(
        &self,
        run: PreparedDiscoveryRun,
    ) -> Result<DiscoveryProposal> {
        let total_timeout = if !run.comparison.as_ref().is_some_and(|context| {
            context.request.profile == DiscoveryComparisonProfile::Local
        }) {
            self.config
                .total_timeout
                .max(Duration::from_secs(600))
                .min(Duration::from_secs(1800))
        } else {
            self.config.total_timeout
        };
        let deadline = Instant::now() + total_timeout;
        let result = if run.token.is_cancelled() {
            Err(MediaError::Cancelled("Discovery cancelled".into()))
        } else {
            tokio::select! {_=run.token.cancelled()=>Err(MediaError::Cancelled("Discovery cancelled".into())),result=time::timeout(total_timeout,self.discover(&run,deadline))=>result.unwrap_or_else(|_|Err(MediaError::DiscoveryFailed(DiscoveryFailure::new(DiscoveryFailureKind::Timeout, DiscoveryFailureStage::Execution, true, Default::default()))))}
        };
        let failure = result.as_ref().err().map(terminal_failure);
        run.diagnostics.record("execution_outcome", || json!({
            "failure":failure,"usage_known":run.usage_known.load(std::sync::atomic::Ordering::Relaxed),
            "proposal":result.as_ref().ok().map(|p| json!({"id":p.id,"choices":p.choices,"coverage":p.coverage,"evaluation":p.evaluation}))
        }));
        let error = failure.as_ref().map(ToString::to_string);
        if result.is_ok() {
            // Publication is real work after selection. Progress persistence
            // here cannot discard an already computed successful proposal.
            if run
                .progress
                .begin(
                    self,
                    DiscoveryProgressStage::Picks,
                    DiscoveryProgressActivity::Publishing,
                )
                .await
                .is_err()
            {
                tracing::warn!(run_id = %run.run_id, "Discovery publication progress unavailable");
            }
        }
        let persisted = run
            .repository
            .finish_with_failure(
                run.proposal_id,
                result.as_ref().ok(),
                failure.as_ref(),
                run.token.is_cancelled(),
            )
            .await;
        let terminal_written = match persisted {
            Ok(written) => written,
            Err(error) => {
                run.diagnostics.finish(
                    "persistence_failed",
                    || json!({"outcome":"terminal_persistence_failed"}),
                );
                self.unregister_active(run.run_id);
                return Err(error);
            }
        };
        if !terminal_written {
            run.diagnostics.finish(
                "terminal_conflict",
                || json!({"outcome":"already_terminal"}),
            );
            self.unregister_active(run.run_id);
            return Err(MediaError::Conflict(
                "Discovery attempt already reached a terminal state".into(),
            ));
        }
        let progress = run
            .progress
            .terminal(if result.is_ok() {
                DiscoveryProgressState::Finished
            } else if run.token.is_cancelled() {
                DiscoveryProgressState::Cancelled
            } else {
                DiscoveryProgressState::Failed
            })
            .await?;
        let event = self
            .append_event(
                run.run_id,
                if result.is_ok() {
                    IntelligenceRunEventKind::Completed
                } else if run.token.is_cancelled() {
                    IntelligenceRunEventKind::Cancelled
                } else {
                    IntelligenceRunEventKind::Failed
                },
                Some(if result.is_ok() {
                    ApiRunStatus::Succeeded
                } else if run.token.is_cancelled() {
                    ApiRunStatus::Cancelled
                } else {
                    ApiRunStatus::Failed
                }),
                None,
                None,
                Some(
                    error
                        .clone()
                        .unwrap_or_else(|| "Discovery completed".into()),
                ),
                json!({"proposal_id":run.proposal_id,"failure":failure,"discovery_progress_v1":progress}),
                None,
            )
            .await;
        self.unregister_active(run.run_id);
        run.diagnostics.finish(if result.is_ok() {"succeeded"} else {"failed"}, || json!({"failure":failure,"terminal_event_written":event.is_ok()}));
        event?;
        result
    }
    fn discovery_model_request(
        &self,
        run: &PreparedDiscoveryRun,
        messages: Vec<IntelligenceChatMessage>,
        schema: IntelligenceJsonSchema,
    ) -> IntelligenceChatCompletionRequest {
        let mut request =
            IntelligenceChatCompletionRequest::new(messages, schema);
        if request.response_schema.schema["properties"]["items"]["items"]
            ["properties"]
            .get("rationale")
            .is_some()
        {
            request.validation_schema = Some(request.response_schema.clone());
            request.response_schema.schema = selection::selection_wire_schema(
                &request.response_schema.schema,
            );
        }
        request.model = run
            .comparison
            .as_ref()
            .map(|context| context.model.clone())
            .or_else(|| self.config.default_model.clone());
        request.generation = Some(IntelligenceGenerationPolicy {
            max_output_tokens: 2500,
            provider: match run
                .comparison
                .as_ref()
                .map(|context| context.request.profile)
            {
                Some(DiscoveryComparisonProfile::Local) => "local".to_owned(),
                Some(DiscoveryComparisonProfile::Hosted) => run.reliability.as_ref().and_then(|provider| provider.hosted_settings(crate::infra::intelligence::DiscoveryGenerationStage::Selection))
                    .map(|settings|settings.provider).unwrap_or_default(),
                None => NEMOTRON_PROVIDER.to_owned(),
            }
            .into(),
            free_only: run.comparison.is_none(),
            reasoning_enabled: false,
        });
        request
    }
    async fn discovery_completion(
        &self,
        run: &PreparedDiscoveryRun,
        messages: Vec<IntelligenceChatMessage>,
        schema: IntelligenceJsonSchema,
        references: &[DiscoveryEvidence],
        deadline: Instant,
    ) -> Result<Value> {
        if run.comparison.is_none() {
            return Err(invalid(
                "Completion transport requires an explicit frozen comparison",
            ));
        }
        let messages = if run.comparison.as_ref().is_some_and(|context| {
            context.request.profile == DiscoveryComparisonProfile::Hosted
        }) {
            self.hosted_comparison_messages(run, messages).await?
        } else {
            messages
        };
        if serde_json::to_vec(&messages)?.len() > 64 * 1024 {
            return Err(invalid("Discovery prompt exceeds its input budget"));
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(self.config.model_timeout);
        let remaining = if run.comparison.as_ref().is_some_and(|context| {
            context.request.profile == DiscoveryComparisonProfile::Hosted
        }) {
            remaining.min(Duration::from_secs(90))
        } else {
            remaining
        };
        if remaining.is_zero() {
            return Err(invalid("Discovery reached its deadline"));
        }
        let request = self.discovery_model_request(run, messages, schema);
        if crate::infra::intelligence::bounded_chat_request_bytes(
            &request,
            run.comparison.is_some(),
        )? > 64 * 1024
        {
            return Err(invalid(
                "Discovery request envelope exceeds its input budget",
            ));
        }
        self.check_discovery_authority(run).await?;
        if let Some(context) = &run.refinement {
            run.repository
                .revalidate_refinement_parent(&run.corpus, context)
                .await?;
        }
        if let Some(context) = &run.comparison {
            // A schema correction is another disclosure of the entire frozen
            // packet, including candidates that were not originally selected.
            run.repository
                .revalidate_comparison_packet(
                    &run.corpus,
                    &context.base_proposal,
                )
                .await?;
        }
        target_binding::revalidate_references(run, references).await?;
        let ordinal = run.model_dispatches.reserve()?;
        // Persist before invoking the provider. If either persistence operation
        // fails, no model is called. The event is a conservative upper bound:
        // a timeout/cancellation may occur after reservation but before the wire.
        // Every phase shares this budget; adapters have zero retries/fallbacks.
        let schema_name = request.response_schema.name.clone();
        self.append_event(run.run_id, IntelligenceRunEventKind::StatusChanged,
            Some(ApiRunStatus::Running), None, None,
            Some("Discovery model dispatch reserved".into()),
            json!({"selection_contract_version":DISCOVERY_SELECTION_CONTRACT_VERSION,
                "model_dispatch_reservation":{"ordinal":ordinal,"limit":run.model_dispatches.limit,"schema":schema_name,"max_retries":0,"format_fallback":false}}), None).await?;
        run.repository
            .start_provider_request(run.proposal_id)
            .await?;
        let provider_activity = run
            .progress
            .provider(self, DiscoveryProgressStage::Picks, None)
            .await?;
        let response = tokio::select! {_=run.token.cancelled()=>return Err(MediaError::Cancelled("Discovery cancelled".into())),result=time::timeout(remaining,async {
            let options = IntelligenceProviderRequestOptions{timeout:Some(remaining),max_retries:Some(0),cancellation_token:Some(run.token.clone())};
            if run.comparison.as_ref().is_some_and(|context| context.request.profile == DiscoveryComparisonProfile::Hosted) {
                self.hosted_discovery_completion(run,request,options).await
            } else {
                self.provider.complete_chat(request,options).await.map(|response|(response,Value::Null))
            }
        })=>result};
        run.progress
            .provider_finished(
                self,
                provider_activity,
                if matches!(&response, Ok(Ok(_))) {
                    DiscoveryProgressOutcome::Finished
                } else {
                    DiscoveryProgressOutcome::Failed
                },
            )
            .await;
        let response =
            response.map_err(|_| invalid("Discovery provider timed out"))?;
        let (response, receipt) = match response {
            Ok(response) => response,
            Err(error) => {
                run.usage_known
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                let correctable = matches!(
                    error,
                    IntelligenceProviderError::MalformedOutput { .. }
                        | IntelligenceProviderError::SchemaViolation { .. }
                        | IntelligenceProviderError::RetryExhausted { .. }
                );
                let message = sanitized_provider_error(&error).message;
                return Err(invalid(if correctable {
                    format!("Correctable discovery output: {message}")
                } else {
                    message
                }));
            }
        };
        self.append_event(run.run_id, IntelligenceRunEventKind::StatusChanged,
            Some(ApiRunStatus::Running), None, None,
            Some("Discovery model response received".into()),
            json!({"model_dispatch_response":{"ordinal":ordinal,"schema":schema_name},"comparison_receipt":receipt}), None).await?;
        let known = run
            .repository
            .finish_provider_usage(
                run.proposal_id,
                &response.usage,
                run.usage_known.load(std::sync::atomic::Ordering::Relaxed),
            )
            .await?;
        run.usage_known
            .store(known, std::sync::atomic::Ordering::Relaxed);
        let expected_model = run
            .comparison
            .as_ref()
            .map(|context| context.model.as_str())
            .or(self.config.default_model.as_deref());
        if Some(response.model.as_str()) != expected_model {
            return Err(invalid(
                "Provider returned an unexpected discovery model",
            ));
        }
        if serde_json::to_vec(&response.content)?.len() > 32 * 1024 {
            return Err(invalid(
                "Discovery response exceeds its output budget",
            ));
        }
        Ok(response.content)
    }
    async fn check_discovery_authority(
        &self,
        run: &PreparedDiscoveryRun,
    ) -> Result<()> {
        let current = run
            .content_access
            .resolve_corpus(run.corpus.account_id())
            .await?;
        if current.policy_revision() != run.corpus.policy_revision()
            || current.corpus_revision() != run.corpus.corpus_revision()
            || current.server_id() != run.corpus.server_id()
        {
            return Err(MediaError::Conflict(
                "Discovery access changed; start again".into(),
            ));
        }
        Ok(())
    }
    async fn discover(
        &self,
        run: &PreparedDiscoveryRun,
        deadline: Instant,
    ) -> Result<DiscoveryProposal> {
        run.repository.mark_running(run.proposal_id).await?;
        self.store
            .update_run(
                run.run_id,
                IntelligenceRunUpdate {
                    status: Some(StoreRunStatus::Running),
                    started_at: Some(Utc::now()),
                    ..Default::default()
                },
            )
            .await?;
        self.append_event(
            run.run_id,
            IntelligenceRunEventKind::Started,
            Some(ApiRunStatus::Running),
            None,
            None,
            Some(
                if run.comparison.is_some() {
                    "Comparing the reviewed evidence"
                } else if run.plan_edit.is_some() {
                    "Evaluating the accepted discovery plan"
                } else if run
                    .refinement
                    .as_ref()
                    .is_some_and(|c| c.request.continue_evaluation)
                {
                    "Continuing the saved discovery evaluation"
                } else {
                    "Planning the reviewed discovery"
                }
                .into(),
            ),
            json!({"proposal_id":run.proposal_id}),
            None,
        )
        .await?;
        run.progress.started(self).await?;
        if let Some(context) = &run.comparison {
            let activity = run
                .progress
                .begin(
                    self,
                    DiscoveryProgressStage::Picks,
                    DiscoveryProgressActivity::Comparing,
                )
                .await?;
            let result = self.compare_packet(run, deadline, context).await;
            run.progress
                .end(self, activity, runtime_progress::outcome(&result))
                .await?;
            return result;
        }
        self.discover_pipeline(run, deadline).await
    }
}

/// Failures outside the typed provider boundary still receive safe, durable categories.
/// Never inspect or copy arbitrary error strings to infer a provider failure.
fn terminal_failure(error: &MediaError) -> DiscoveryFailure {
    let (kind, retryable) = match error {
        MediaError::DiscoveryFailed(failure) => return failure.sanitized(),
        MediaError::Cancelled(_) => (DiscoveryFailureKind::Cancelled, false),
        MediaError::Conflict(_)
        | MediaError::DiscoveryRetired(_)
        | MediaError::NotFound(_) => {
            (DiscoveryFailureKind::AccessChanged, false)
        }
        MediaError::InvalidMedia(_) | MediaError::Serialization(_) => {
            (DiscoveryFailureKind::Validation, false)
        }
        MediaError::ConcurrencyLimit(_) => {
            (DiscoveryFailureKind::ProviderUnavailable, true)
        }
        _ => (DiscoveryFailureKind::Internal, false),
    };
    DiscoveryFailure::new(
        kind,
        DiscoveryFailureStage::Execution,
        retryable,
        Default::default(),
    )
}
