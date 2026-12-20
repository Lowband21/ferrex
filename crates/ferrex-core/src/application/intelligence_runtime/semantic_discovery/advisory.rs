//! Each invocation owns one provider call. Candidates share a rubric only
//! inside this operation. Claims, evidence and decisions remain per title.
use super::*;

fn batches(
    plan: &DiscoveryQueryPlan,
    candidates: Vec<EvaluatedCandidate>,
    capacity: usize,
) -> Vec<(DiscoveryQueryPlan, Vec<EvaluatedCandidate>)> {
    let mut batches: Vec<(DiscoveryQueryPlan, Vec<EvaluatedCandidate>)> =
        Vec::new();
    for candidate in candidates {
        let projected = unresolved_plan(plan, &candidate);
        // Full credit records can be large enough to need an entire
        // request. Never drop records just to batch them.
        let include_credits =
            projected.semantic_criteria.iter().any(|criterion| {
                criterion.required_fields.iter().any(|field| {
                    matches!(field, QueryField::Cast | QueryField::Crew)
                })
            });
        if !include_credits
            && let Some((prior, rows)) = batches.last_mut()
            && rows.len() < capacity
            && prior
                .semantic_criteria
                .iter()
                .map(|c| &c.id)
                .eq(projected.semantic_criteria.iter().map(|c| &c.id))
        {
            rows.push(candidate);
        } else {
            batches.push((projected, vec![candidate]));
        }
    }
    batches
}

fn prepare(
    plan: &DiscoveryQueryPlan,
    candidate: &EvaluatedCandidate,
    viewer: Option<&Value>,
) -> Result<crate::infra::PreparedDiscoveryClassification> {
    let mut state = evidence_packet_for_plan(&candidate.evidence, plan);
    if let Some(viewer) = viewer {
        state["viewer_request"] = viewer.clone();
    }
    if plan.version >= 4 {
        state["research_recipes"] = serde_json::to_value(
            plan.semantic_criteria
                .iter()
                .filter_map(|c| c.research_recipe.as_ref().map(|r| (&c.id, r)))
                .collect::<BTreeMap<_, _>>(),
        )?;
    }
    let identity =
        serde_json::to_string(&candidate.evidence.metadata.media_id)?;
    let classification_request = DiscoveryClassificationRequest {
        identity,
        query_plan_version: plan.version,
        rubric_revision: "ferrex_semantic_advisory_v3".into(),
        evidence_hash: candidate.evidence_hash.clone(),
        criteria: criteria(plan),
        state,
    };
    crate::infra::prepare_classification(classification_request)
        .map_err(evidence_provider_error)
}

/// Apply the same judgment and persistence rules before and after research.
/// A fresh excerpt changes evidence only for the titles it is bound to.
pub(super) struct Advisory<'a> {
    pub manager: &'a IntelligenceRunManager,
    pub run: &'a PreparedDiscoveryRun,
    pub provider: &'a dyn DiscoveryPipelineProvider,
    pub plan: &'a DiscoveryQueryPlan,
    pub request: &'a DiscoveryRequest,
    pub local_intent: Option<&'a Value>,
    pub deadline: Instant,
    pub paid_stop: &'a std::sync::atomic::AtomicBool,
}

impl Advisory<'_> {
    pub async fn evaluate(
        &self,
        candidates: Vec<EvaluatedCandidate>,
        partial_reason: &mut Option<String>,
    ) -> Result<()> {
        // A local model has one slot. Only claim work and start the clock
        // for a group that can actually dispatch.
        let concurrency = if self.provider.local_inference() {
            1
        } else {
            4
        };
        let groups = batches(
            self.plan,
            candidates,
            self.provider.classification_batch_size(),
        );
        let mut jobs =
            stream::iter(groups.into_iter().map(|(plan, group)| async move {
                let mut dispatched = Vec::new();
                let result =
                    self.classify_batch(&plan, group, &mut dispatched).await;
                if let Err(error) = &result
                    && paid_stop(self.provider, error)
                {
                    self.paid_stop
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let outcome = match &result {
                    Ok(()) => "judgment_complete",
                    Err(error) if provider_context_rejected(error) => {
                        "provider_context_rejected"
                    }
                    Err(_) => "error_or_timeout_unknown",
                };
                self.run
                    .repository
                    .finish_progress_batch(
                        self.run.proposal_id,
                        &dispatched,
                        outcome,
                    )
                    .await?;
                result
            }))
            .buffer_unordered(concurrency);
        while let Some(result) = jobs.next().await {
            if let Err(error) = result {
                if matches!(
                    error,
                    MediaError::Cancelled(_) | MediaError::Conflict(_)
                ) {
                    return Err(error);
                }
                *partial_reason = Some(format!(
                    "Evidence evaluation is partial: {}; attempts remain recorded across Continue",
                    redacted_excerpt(&error.to_string(), 256)
                ));
            }
        }
        Ok(())
    }

    async fn classify_batch(
        &self,
        plan: &DiscoveryQueryPlan,
        candidates: Vec<EvaluatedCandidate>,
        dispatched: &mut Vec<MediaID>,
    ) -> Result<()> {
        let Self {
            manager,
            run,
            request,
            provider,
            deadline,
            paid_stop: paid_stop_signal,
            ..
        } = *self;
        let stopped = || {
            paid_stop_signal.load(std::sync::atomic::Ordering::SeqCst)
                || provider.paid_work_stopped()
        };
        if stopped() || plan.semantic_criteria.is_empty() {
            return Ok(());
        }
        manager
            .revalidate_pipeline_evidence(
                run,
                request,
                &candidates
                    .iter()
                    .map(|c| c.evidence.clone())
                    .collect::<Vec<_>>(),
            )
            .await?;
        let mut work = Vec::new();
        for candidate in candidates {
            if !historical_classification_matches(plan, &candidate)? {
                let input = prepare(plan, &candidate, self.local_intent)?;
                work.push((candidate, input));
            }
        }
        if work.is_empty() || stopped() {
            return Ok(());
        }
        evidence_options(run, deadline)?;
        let evidence = work
            .iter()
            .map(|(c, _)| {
                (c.evidence.metadata.media_id, c.evidence_hash.as_str())
            })
            .collect::<Vec<_>>();
        let claimed = run
            .repository
            .claim_judgments(run.proposal_id, &evidence)
            .await?;
        let mut pending = Vec::new();
        let mut inputs = Vec::new();
        let diagnostic_call = Uuid::now_v7();
        for ((candidate, prepared), claimed) in work.into_iter().zip(claimed) {
            if !claimed {
                continue;
            }
            run.diagnostics.record("classifier_request", || {
                let hosted = (!provider.local_inference()).then(||prepared.body());
                json!({"call_id":diagnostic_call,"request":prepared.request(),"projection_revision":evidence_projection::VERSION,
                    "prepared_body_hash":hosted.and_then(|b|canonical_hash(b).ok()),
                    "prepared_body_bytes":hosted.and_then(|b|serde_json::to_vec(b).ok()).map(|v|v.len()),
                    "input_estimate_is_actual_usage":false})
            });
            pending.push((candidate, prepared.request().identity.clone()));
            inputs.push(prepared);
        }
        if stopped() || inputs.is_empty() {
            return Ok(());
        }
        manager.check_discovery_authority(run).await?;
        run.repository
            .start_provider_request(run.proposal_id)
            .await?;
        if stopped() {
            return Ok(());
        }
        let controls = evidence_options(run, deadline)?;
        let diagnostic_started = Instant::now();
        let provider_activity = run
            .progress
            .provider(manager, DiscoveryProgressStage::Evidence, None)
            .await?;
        dispatched
            .extend(pending.iter().map(|(c, _)| c.evidence.metadata.media_id));
        let timed_response = time::timeout(
            controls.timeout.unwrap(),
            provider.classify_batch(inputs, controls),
        )
        .await;
        run.progress
            .provider_finished(
                manager,
                provider_activity,
                if matches!(&timed_response, Ok(Ok(_))) {
                    DiscoveryProgressOutcome::Finished
                } else {
                    DiscoveryProgressOutcome::Failed
                },
            )
            .await;
        let response = timed_response.map_err(|_| {
            run.diagnostics.record("classifier_error", || json!({"call_id":diagnostic_call,"code":"timeout","latency_ms":diagnostic_started.elapsed().as_millis()}));
            invalid(format!(
                "{EVIDENCE_UNAVAILABLE}classifier stage deadline reached"
            ))
        })?
        .map_err(|error| {
            run.diagnostics.record("classifier_error", || json!({"call_id":diagnostic_call,"stage":"classification","provider":if provider.local_inference(){"local"}else{"typesafe"},"error":diagnostics::provider_error(&error),"latency_ms":diagnostic_started.elapsed().as_millis()}));
            if matches!(&error, IntelligenceProviderError::ProviderFailure { .. }) {
                return provider_error_at(error, DiscoveryFailureStage::Classification, 1);
            }
            if let Some(status) = error.provider_status()
                && !error.is_transient()
                && matches!(status, 400 | 404 | 413 | 422)
            {
                // Do not attribute an entire batch failure to its first
                // title, or disclose the upstream response to the viewer.
                let model = if provider.local_inference() { "Qwen" } else { "Jev" };
                let code = if error.is_context_limit() { "context_limit" } else { "request_rejected" };
                return invalid(format!("Classifier {model} rejected evidence (HTTP {status}, code={code})"));
            }
            evidence_provider_error(error)
        });

        let responses = match response {
            Ok(responses) => responses,
            Err(error) => {
                if provider_context_rejected(&error) {
                    for (mut candidate, _) in pending {
                        if plan.version < 4 {
                            candidate.uncertain = true;
                        }
                        run.repository
                            .store_evaluated(run.proposal_id, &candidate)
                            .await?;
                    }
                }
                return Err(error);
            }
        };
        if responses.len() != pending.len()
            || pending.iter().zip(&responses).any(
                |((candidate, identity), response)| {
                    response.identity != *identity
                        || response.evidence_hash != candidate.evidence_hash
                        || response.query_plan_version != plan.version
                        || response.rubric_revision
                            != "ferrex_semantic_advisory_v3"
                },
            )
        {
            return Err(invalid(
                "Classifier identity or evidence binding mismatch",
            ));
        }
        manager.check_discovery_authority(run).await?;
        // A batch is one dispatch. The first result owns its usage, including
        // the case where the provider returned no accounting at all.
        let response = &responses[0];
        let usage = IntelligenceTokenUsage {
            prompt_tokens: response.usage["prompt_tokens"].as_u64(),
            completion_tokens: response.usage["completion_tokens"].as_u64(),
            total_tokens: response.usage["total_tokens"].as_u64(),
            cost_microusd: None,
        };
        run.repository
            .finish_provider_usage(run.proposal_id, &usage, false)
            .await?;
        let criteria_hash = canonical_hash(&plan.semantic_criteria)?;
        for ((mut candidate, _), response) in pending.into_iter().zip(responses)
        {
            run.diagnostics.record("classifier_response", || json!({"call_id":diagnostic_call,"latency_ms":diagnostic_started.elapsed().as_millis(),
            "identity":response.identity,"evidence_hash":response.evidence_hash,"query_plan_version":response.query_plan_version,
            "rubric_revision":response.rubric_revision,"criteria":diagnostics::criterion_judgments(&response.criteria),"match_probability":response.match_probability,
            "evidence_sufficient":response.evidence_sufficient,"model_snapshot":response.model_snapshot,"usage":diagnostics::numeric_usage(&response.usage)}));
            if let Some(prior) = candidate.judgment.take() {
                candidate.judgment_history.push(prior);
            }
            let raw = json!({
                "research_action": response.raw["research_action"],
                "response": response.raw,
                "criteria": response.criteria,
                "criteria_hash": criteria_hash,
                "match_missing": response.match_missing,
                "evidence_missing": response.evidence_missing,
                "evidence_sufficiency_probability": response.evidence_sufficiency_probability
            });
            candidate.judgment = Some(DiscoveryClassifierJudgment {
                version: 1,
                media_id: candidate.evidence.metadata.media_id,
                model_snapshot: response.model_snapshot,
                rubric_revision: response.rubric_revision,
                query_plan_version: plan.version,
                evidence_hash: candidate.evidence_hash.clone(),
                match_probability: response.match_probability,
                evidence_sufficient: None,
                raw,
                usage: response.usage,
                calibrated: false,
            });
            // Operational absence only; fit/support/uncertainty remain raw model advice.
            candidate.uncertain = false;
            manager.check_discovery_authority(run).await?;
            run.repository
                .store_evaluated(run.proposal_id, &candidate)
                .await?;
        }
        Ok(())
    }
}
