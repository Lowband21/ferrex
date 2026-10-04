use super::*;

impl IntelligenceRunManager {
    /// This profile exists only on the dedicated loopback-only manager created
    /// by server bootstrap. Normal Discovery never selects it implicitly.
    pub fn local_discovery_profile(&self) -> Option<DiscoveryProviderProfile> {
        (self.config.enabled
            && self.config.provider_name == "local-discovery-comparison")
            .then(|| self.config.default_model.clone())
            .flatten()
            .filter(|model| !model.trim().is_empty())
            .map(|model| DiscoveryProviderProfile {
                id: "local".into(),
                model,
                is_default: false,
                max_output_tokens: 2500,
            })
    }

    pub async fn prepare_discovery_comparison(
        &self,
        corpus: AuthorizedCorpus,
        request: DiscoveryComparisonRequest,
        repository: Arc<SemanticDiscoveryRepository>,
        content_access: Arc<dyn ContentAccessRepository>,
    ) -> Result<PreparedDiscoveryRun> {
        let profile = self
            .local_discovery_profile()
            .ok_or_else(|| invalid("Local comparison is not configured"))?;
        let context = repository
            .prepare_comparison_request(&corpus, request, profile.model)
            .await?;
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
        let (schema, mut messages) = selection_input(
            &run.request,
            &parent.candidates,
            &parent.reference_context,
            &parent.coverage,
        )?;
        let mut corrections = 1;
        let mut choices = if parent.candidates.is_empty() {
            Vec::new()
        } else {
            loop {
                let content = self
                    .discovery_completion(
                        run,
                        messages.clone(),
                        schema.clone(),
                        &parent.reference_context,
                        deadline,
                    )
                    .await;
                let checked = match content {
                    Ok(content) => schema
                        .validate(&content)
                        .map_err(|_| invalid("Choice schema violation"))
                        .and_then(|_| {
                            serde_json::from_value::<ModelSelection>(content)
                                .map_err(Into::into)
                        })
                        .and_then(|selection| {
                            validate_selection(
                                selection,
                                &run.request,
                                &parent.candidates,
                            )
                        }),
                    Err(error) if matches!(&error, MediaError::InvalidMedia(message) if message.starts_with("Correctable discovery output:")) => {
                        Err(error)
                    }
                    Err(error) => return Err(error),
                };
                match checked {
                    Ok(choices) => break choices,
                    Err(error) if corrections > 0 => {
                        corrections -= 1;
                        messages.push(IntelligenceChatMessage::user(format!("Correct once with the same evidence and constraints: {error}")));
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        if let Some(order) = &context.retained_order {
            crate::application::discovery_refinement::order_refinement_choices(
                &mut choices,
                order,
            );
        }
        run.repository
            .revalidate_comparison_packet(&run.corpus, parent)
            .await?;
        for choice in &mut choices {
            choice.card = Some(
                run.repository
                    .card_for_id(&run.corpus, &choice.media_id)
                    .await?,
            );
        }
        self.check_discovery_authority(run).await?;
        let mut notices = vec!["Explicit local comparison using the original authorized evidence and constraints; no new retrieval or enrichment".into()];
        if parent.candidates.is_empty() {
            notices.push("The reviewed packet has no eligible candidates; no model was called".into());
        }
        if choices.len() < run.request.target_count {
            notices.push("The local model returned fewer supported choices than requested; this is not corpus exhaustion".into());
        }
        Ok(DiscoveryProposal {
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
