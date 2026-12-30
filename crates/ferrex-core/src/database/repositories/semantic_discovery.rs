//! Durable scoped discovery proposals, keyset corpus windows and spend reservations.
use crate::application::discovery_plan_edit::DiscoveryStoredRefinementContext;
use crate::{
    api::types::{
        lab::{ProposalStatus, SnapshotRow},
        semantic_discovery::*,
    },
    application::lab_selection::canonical_hash,
    domain::{
        content_access::AuthorizedCorpus,
        intelligence::IntelligenceTokenUsage,
        server_changes::{Author, Change, Target},
    },
    error::{MediaError, Result},
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeriesID};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[cfg(feature = "discovery-diagnostics")]
mod diagnostic_export;
mod evaluation;
mod plan_edit;
mod progress;
mod runtime_progress;
pub use progress::DiscoveryProgress;
mod failure;
mod stored_pipeline;
pub use evaluation::EvaluatedCandidate;
pub(super) use stored_pipeline::{
    require_context_pipelines, require_pipeline, require_proposal_pipeline,
};

#[derive(Debug, Clone)]
pub struct SemanticDiscoveryRepository {
    pool: PgPool,
}
#[derive(Debug, Clone)]
pub struct CorpusWindowItem {
    pub key: (String, Uuid),
    pub tmdb_id: Option<u64>,
    pub evidence: DiscoveryEvidence,
}
impl SemanticDiscoveryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    pub async fn card_for_id(
        &self,
        corpus: &AuthorizedCorpus,
        id: &MediaID,
    ) -> Result<crate::api::types::search::GlobalSearchCard> {
        use crate::database::repository_ports::media_references::MediaReferencesRepository;
        let media =
            super::media_references::PostgresMediaReferencesRepository::new(
                self.pool.clone(),
            )
            .get_media_reference(id)
            .await?;
        let card = super::global_search::card(media);
        if !corpus.permits_library(card.library_id) {
            return Err(MediaError::NotFound("Discovery work".into()));
        }
        Ok(card)
    }
    pub async fn reserve(
        &self,
        id: Uuid,
        run_id: Uuid,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        background: bool,
    ) -> Result<()> {
        self.reserve_with_refinement(
            id, run_id, corpus, request, background, None,
        )
        .await
    }

    pub async fn reserve_with_refinement(
        &self,
        id: Uuid,
        run_id: Uuid,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        background: bool,
        refinement: Option<&DiscoveryRefinementContext>,
    ) -> Result<()> {
        self.reserve_operation(
            id, run_id, corpus, request, background, refinement, None,
        )
        .await
    }

    pub async fn reserve_operation(
        &self,
        id: Uuid,
        run_id: Uuid,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        background: bool,
        refinement: Option<&DiscoveryRefinementContext>,
        comparison: Option<&DiscoveryComparisonContext>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let context = refinement.map(serde_json::to_value).transpose()?;
        self.reserve_operation_on(
            &mut tx, id, run_id, corpus, request, background, context,
            comparison,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn reserve_operation_on(
        &self,
        connection: &mut PgConnection,
        id: Uuid,
        run_id: Uuid,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        background: bool,
        refinement: Option<serde_json::Value>,
        comparison: Option<&DiscoveryComparisonContext>,
    ) -> Result<()> {
        let policy=sqlx::query!("SELECT background_enabled,monthly_token_budget,monthly_request_budget FROM semantic_discovery_budget WHERE singleton=true FOR UPDATE").fetch_one(&mut *connection).await?;
        // Worst-case bounded prompts + three 2500-token generations. Unknown
        // provider usage remains reserved rather than being recorded as zero.
        let reserved_tokens = DISCOVERY_RESERVED_TOKENS;
        if background {
            let interactive = sqlx::query!("SELECT EXISTS(SELECT 1 FROM semantic_discovery_runs WHERE NOT background AND status IN ('queued','running')) AS \"active!\"").fetch_one(&mut *connection).await?;
            if interactive.active {
                return Err(MediaError::ConcurrencyLimit(
                    "Interactive discovery takes priority over background work"
                        .into(),
                ));
            }
            if !policy.background_enabled {
                return Err(MediaError::InvalidMedia("Background discovery is disabled until an administrator sets a budget".into()));
            }
            let used=sqlx::query!(r#"SELECT COALESCE(SUM(CASE WHEN status IN ('queued','running') OR NOT usage_known THEN GREATEST(reserved_tokens,accounted_tokens) ELSE accounted_tokens END),0)::bigint AS "tokens!", COALESCE(SUM(CASE WHEN status IN ('queued','running') THEN 9 ELSE charged_requests END),0)::bigint AS "requests!" FROM semantic_discovery_runs WHERE background AND created_at>=date_trunc('month',now())"#).fetch_one(&mut *connection).await?;
            if used.tokens.saturating_add(reserved_tokens)
                > policy.monthly_token_budget
                || used.requests.saturating_add(DISCOVERY_RESERVED_REQUESTS)
                    > policy.monthly_request_budget
            {
                return Err(MediaError::ConcurrencyLimit(
                    "Background discovery budget is exhausted".into(),
                ));
            }
        }
        let payload = serde_json::to_value(request)?;
        let comparison = comparison.map(serde_json::to_value).transpose()?;
        let inserted=sqlx::query!("INSERT INTO semantic_discovery_runs(id,run_id,owner_id,request_id,policy_revision,corpus_revision,request,status,background,reserved_tokens,server_id,refinement,comparison) VALUES($1,$2,$3,$4,$5,$6,$7,'queued',$8,$9,$10,$11,$12)",id,run_id,corpus.account_id(),request.request_id,corpus.policy_revision(),corpus.corpus_revision(),payload,background,reserved_tokens,corpus.server_id(),refinement,comparison).execute(&mut *connection).await;
        if let Err(sqlx::Error::Database(error)) = &inserted {
            if error.is_unique_violation() {
                return Err(MediaError::ConcurrencyLimit("A discovery request is already active, or this request was already submitted".into()));
            }
        }
        inserted?;
        Ok(())
    }
    /// Mark a provider request before dispatch. A crash, timeout or missing usage
    /// retains the worst-case reservation rather than recording a zero charge.
    pub async fn start_provider_request(&self, id: Uuid) -> Result<()> {
        let updated = sqlx::query!("UPDATE semantic_discovery_runs SET charged_requests=charged_requests+1,usage_known=false WHERE id=$1 AND status='running'",id).execute(&self.pool).await?;
        if updated.rows_affected() != 1 {
            return Err(MediaError::Conflict(
                "Discovery is no longer running; model dispatch refused".into(),
            ));
        }
        Ok(())
    }
    pub async fn finish_provider_usage(
        &self,
        id: Uuid,
        usage: &IntelligenceTokenUsage,
        prior_usage_known: bool,
    ) -> Result<bool> {
        let tokens = usage.total_tokens.and_then(|v| i64::try_from(v).ok());
        let known = prior_usage_known && tokens.is_some();
        sqlx::query!("UPDATE semantic_discovery_runs SET accounted_tokens=accounted_tokens+COALESCE($2::bigint,0),usage_known=$3 WHERE id=$1",id,tokens,known).execute(&self.pool).await?;
        Ok(known)
    }
    pub async fn account_metadata_request(&self, id: Uuid) -> Result<()> {
        sqlx::query!("UPDATE semantic_discovery_runs SET charged_requests=charged_requests+1 WHERE id=$1 AND status='running'",id).execute(&self.pool).await?;
        Ok(())
    }
    /// Audit recovery runs before this on startup. Never replay uncertain work.
    pub async fn recover_stale(&self) -> Result<u64> {
        let failure = DiscoveryFailure::new(
            DiscoveryFailureKind::Interrupted,
            DiscoveryFailureStage::Execution,
            true,
            Default::default(),
        );
        let message = failure.to_string();
        let failure = serde_json::to_value(failure)?;
        Ok(sqlx::query!("WITH stale AS (UPDATE semantic_discovery_runs d SET status='failed',finished_at=now(),error=$1 FROM intelligence_runs r WHERE d.run_id=r.id AND d.status IN ('queued','running') AND r.status NOT IN ('queued','running') RETURNING d.run_id) UPDATE intelligence_runs r SET metadata=jsonb_set(r.metadata,'{discovery_failure}',$2::jsonb,true) WHERE r.id IN (SELECT run_id FROM stale)",message,failure).execute(&self.pool).await?.rows_affected())
    }
    pub async fn mark_running(&self, id: Uuid) -> Result<()> {
        sqlx::query!("UPDATE semantic_discovery_runs SET status='running' WHERE id=$1 AND status='queued'",id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn finish(
        &self,
        id: Uuid,
        proposal: Option<&DiscoveryProposal>,
        error: Option<&str>,
        cancelled: bool,
    ) -> Result<()> {
        // Compatibility entry point: arbitrary historical error text is never copied
        // into new typed metadata or a new public terminal error.
        let _ = error;
        self.finish_with_failure(id, proposal, None, cancelled)
            .await
            .map(|_| ())
    }
    /// Progress is server-owned and may be finalized after cancellation or a
    /// process restart. It does not authorize saving a changing running record.
    pub async fn checkpoint_proposal(
        &self,
        proposal: &DiscoveryProposal,
    ) -> Result<()> {
        sqlx::query!("UPDATE semantic_discovery_runs SET proposal=$2 WHERE id=$1 AND status IN ('queued','running','failed','cancelled')",proposal.id,serde_json::to_value(proposal)?).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn read(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<DiscoveryRunRecord> {
        self.read_record(corpus, id, true).await
    }

    async fn read_record(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        finalize_progress: bool,
    ) -> Result<DiscoveryRunRecord> {
        let row=sqlx::query!("SELECT run_id,status,proposal,error,policy_revision,corpus_revision,server_id FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2",id,corpus.account_id()).fetch_optional(&self.pool).await?.ok_or_else(||MediaError::NotFound("Discovery proposal".into()))?;
        if row.server_id != corpus.server_id()
            || row.policy_revision != corpus.policy_revision()
            || row.corpus_revision != corpus.corpus_revision()
        {
            return Err(MediaError::Conflict(
                "Discovery access changed; prepare a new proposal".into(),
            ));
        }
        // Reuse the operation query after the authority fence. Even a queued
        // record with no proposal must not become a runnable request by default.
        let stored = sqlx::query!("SELECT request_id,request,refinement,comparison,created_at,finished_at,accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", id, corpus.account_id()).fetch_one(&self.pool).await?;
        require_pipeline(&stored.request)?;
        require_context_pipelines(
            stored.refinement.as_ref(),
            stored.comparison.as_ref(),
        )?;
        if let Some(proposal) = &row.proposal {
            require_proposal_pipeline(proposal)?;
        }
        let mut proposal: Option<DiscoveryProposal> =
            row.proposal.map(serde_json::from_value).transpose()?;
        if finalize_progress
            && matches!(row.status.as_str(), "failed" | "cancelled")
            && let Some(progress) = proposal.as_mut()
            && progress.evaluation.is_none()
            && let Some(plan) = &progress.query_plan
        {
            let reason =
                "Interrupted evaluation; Continue reuses persisted progress"
                    .to_owned();
            let evaluation = self
                .finalize_evaluation(
                    progress.id,
                    canonical_hash(plan)?,
                    false,
                    Some(reason.clone()),
                    &progress.choices,
                )
                .await?;
            progress.coverage.candidate_works = evaluation.evaluated_count;
            progress.coverage.complete = false;
            progress.notices.push(reason);
            progress.evaluation = Some(evaluation);
            self.checkpoint_proposal(progress).await?;
        }
        let failure = self.read_failure(corpus, id, &row.status).await?;
        Ok(DiscoveryRunRecord {
            proposal_id: id,
            run_id: row.run_id,
            status: match row.status.as_str() {
                "queued" => ProposalStatus::Queued,
                "running" => ProposalStatus::Running,
                "succeeded" => ProposalStatus::Succeeded,
                "cancelled" => ProposalStatus::Cancelled,
                _ => ProposalStatus::Failed,
            },
            proposal,
            error: failure.as_ref().map(ToString::to_string),
            failure,
        })
    }
    /// Adopt an existing reservation after a crash between prepare and live-job
    /// recording. This never executes a model or changes the recorded payload.
    pub async fn lookup_request(
        &self,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        background: bool,
    ) -> Result<Option<DiscoveryRunRecord>> {
        let row=sqlx::query!("SELECT id,request,background,policy_revision,corpus_revision,server_id,refinement,comparison FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2",corpus.account_id(),request.request_id).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.server_id != corpus.server_id()
            || row.policy_revision != corpus.policy_revision()
            || row.corpus_revision != corpus.corpus_revision()
        {
            return Err(MediaError::Conflict("Discovery reservation authority changed; submit a new request ID".into()));
        }
        require_pipeline(&row.request)?;
        require_context_pipelines(
            row.refinement.as_ref(),
            row.comparison.as_ref(),
        )?;
        if row.refinement.is_some()
            || row.comparison.is_some()
            || row.request != serde_json::to_value(request)?
            || row.background != background
        {
            return Err(MediaError::Conflict("Discovery request ID already names a different payload or execution mode".into()));
        }
        self.read(corpus, row.id).await.map(Some)
    }
    /// Public original-request recovery; never dispatches inference.
    pub async fn operation(
        &self,
        corpus: &AuthorizedCorpus,
        request_id: Uuid,
    ) -> Result<DiscoveryOperation> {
        let row = sqlx::query!("SELECT id FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2 AND NOT background", corpus.account_id(), request_id)
            .fetch_optional(&self.pool).await?.ok_or_else(|| MediaError::NotFound("Discovery operation".into()))?;
        self.operation_for_proposal(corpus, row.id).await
    }

    pub async fn operation_for_proposal(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<DiscoveryOperation> {
        let record = self.read(corpus, id).await?;
        let row = sqlx::query!("SELECT request_id,request,refinement,comparison,created_at,finished_at,accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", id, corpus.account_id()).fetch_one(&self.pool).await?;
        require_pipeline(&row.request)?;
        require_context_pipelines(
            row.refinement.as_ref(),
            row.comparison.as_ref(),
        )?;
        let request: DiscoveryRequest = serde_json::from_value(row.request)?;
        let context: Option<DiscoveryStoredRefinementContext> =
            row.refinement.map(serde_json::from_value).transpose()?;
        let comparison: Option<DiscoveryComparisonContext> =
            row.comparison.map(serde_json::from_value).transpose()?;
        let rule = context
            .as_ref()
            .map(|c| c.rule().clone())
            .or_else(|| comparison.as_ref().map(|c| c.rule.clone()))
            .unwrap_or_else(|| DiscoveryRule::from_request(&request));
        let rule = record
            .proposal
            .as_ref()
            .map(|p| rule.clone().with_eligibility(p))
            .unwrap_or(rule);
        let proposal_revision = record
            .proposal
            .as_ref()
            .map(|p| {
                crate::application::discovery_refinement::proposal_revision(
                    p, &rule,
                )
            })
            .transpose()?;
        let comparison = comparison.map(|c| DiscoveryComparisonResult {
            request: c.request,
            evidence_revision: c.evidence_revision,
            requested_model: c.model,
            actual_model: record
                .proposal
                .as_ref()
                .filter(|_| row.charged_requests > 0)
                .map(|p| p.model.clone()),
            elapsed_ms: row
                .finished_at
                .map(|finished| (finished - row.created_at).num_milliseconds()),
            accounted_tokens: row.accounted_tokens,
            usage_known: row.usage_known,
            provider_requests: i64::from(row.charged_requests),
        });
        let progress = self
            .runtime_progress(corpus, id, row.request_id, record.run_id)
            .await?;
        Ok(DiscoveryOperation {
            request_id: row.request_id,
            authority: DiscoveryAuthority {
                owner_id: corpus.account_id(),
                server_id: corpus.server_id(),
                policy_revision: corpus.policy_revision(),
                corpus_revision: corpus.corpus_revision(),
            },
            record,
            proposal_revision,
            rule,
            refinement: context.as_ref().and_then(|c| match c {
                DiscoveryStoredRefinementContext::Legacy(c) => {
                    Some(c.request.clone())
                }
                DiscoveryStoredRefinementContext::PlanEdit(_) => None,
            }),
            plan_edit: context.and_then(|c| match c {
                DiscoveryStoredRefinementContext::PlanEdit(c) => Some(c),
                DiscoveryStoredRefinementContext::Legacy(_) => None,
            }),
            comparison,
            progress,
        })
    }

    pub async fn lookup_comparison(
        &self,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryComparisonRequest,
    ) -> Result<Option<DiscoveryRunRecord>> {
        let row = sqlx::query!("SELECT id,comparison FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2", corpus.account_id(), request.request_id).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        // Authorize and fence the stored contract before decoding command
        // context, without checkpointing progress for an unrelated command.
        self.read_record(corpus, row.id, false).await?;
        require_context_pipelines(None, row.comparison.as_ref())?;
        let context: Option<DiscoveryComparisonContext> =
            row.comparison.map(serde_json::from_value).transpose()?;
        if context
            .as_ref()
            .map(|c| serde_json::to_value(&c.request))
            .transpose()?
            != Some(serde_json::to_value(request)?)
        {
            return Err(MediaError::Conflict(
                "Discovery request identity was used with another command"
                    .into(),
            ));
        }
        self.read(corpus, row.id).await.map(Some)
    }

    pub async fn prepare_comparison_request(
        &self,
        corpus: &AuthorizedCorpus,
        request: DiscoveryComparisonRequest,
        model: String,
    ) -> Result<DiscoveryComparisonContext> {
        let operation = self
            .operation_for_proposal(corpus, request.base_proposal_id)
            .await?;
        if request.request_id.is_nil()
            || operation.proposal_revision.as_ref()
                != Some(&request.base_revision)
        {
            return Err(MediaError::Conflict(
                "Comparison parent changed".into(),
            ));
        }
        let base = operation
            .record
            .proposal
            .filter(|_| {
                matches!(operation.record.status, ProposalStatus::Succeeded)
            })
            .ok_or_else(|| {
                MediaError::Conflict(
                    "Comparison requires a completed proposal".into(),
                )
            })?;
        let row = sqlx::query!("SELECT refinement,comparison FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", base.id, corpus.account_id()).fetch_one(&self.pool).await?;
        require_context_pipelines(
            row.refinement.as_ref(),
            row.comparison.as_ref(),
        )?;
        let parent_comparison: Option<DiscoveryComparisonContext> =
            row.comparison.map(serde_json::from_value).transpose()?;
        let retained_order = match row.refinement
            .map(serde_json::from_value::<DiscoveryStoredRefinementContext>)
            .transpose()? {
                Some(DiscoveryStoredRefinementContext::Legacy(c)) => Some(c),
                Some(DiscoveryStoredRefinementContext::PlanEdit(_)) => return Err(MediaError::Conflict(
                    "Comparison of typed plan edits is not supported; reviewed results remain available".into())),
                None => parent_comparison.and_then(|c| c.retained_order),
            };
        let mut packet = serde_json::json!({"intent":base.request.prompt,"filters":base.request.filters,"target_count":base.request.target_count,"retained":base.request.pinned_media_ids,"candidates":base.candidates,"references":base.reference_context,"coverage":base.coverage});
        if let Some(eligibility) = &base.eligibility {
            packet["eligibility"] = serde_json::to_value(eligibility)?;
        }
        let evidence_revision = canonical_hash(&packet)?;
        if request.profile == DiscoveryComparisonProfile::Hosted
            && base.evaluation.is_some()
        {
            // The runtime next builds and validates a bounded packet from the
            // full frozen evaluation, not just the stored primary picks.
            let mut tx = self.pool.begin().await?;
            self.revalidate_reviewed_in_transaction(
                &mut tx,
                corpus,
                &base,
                &[],
                base.evaluation
                    .as_ref()
                    .map(|snapshot| snapshot.revision.as_str()),
            )
            .await?;
            tx.commit().await?;
        } else {
            self.revalidate_comparison_packet(corpus, &base).await?;
        }
        Ok(DiscoveryComparisonContext {
            request,
            rule: operation.rule,
            base_proposal: base,
            retained_order,
            model,
            evidence_revision,
        })
    }

    pub async fn revalidate_comparison_packet(
        &self,
        corpus: &AuthorizedCorpus,
        base: &DiscoveryProposal,
    ) -> Result<()> {
        if base.candidates.len() > DISCOVERY_CANDIDATE_LIMIT {
            return Err(MediaError::InvalidMedia(
                "Comparison packet is too large".into(),
            ));
        }
        let mut proof = base.clone();
        proof.choices = base
            .candidates
            .iter()
            .map(|e| DiscoveryChoice {
                selection_rationale: None,
                uncertain: None,
                card: None,
                media_id: e.metadata.media_id,
                title: e.metadata.title.clone(),
                evidence_reference: e.reference.clone(),
                facts: vec![],
                interpretation: String::new(),
            })
            .collect();
        let mut tx = self.pool.begin().await?;
        self.revalidate_proposal_in_transaction(&mut tx, corpus, &proof)
            .await?;
        if let Some(snapshot) = &base.evaluation {
            self.revalidate_reviewed_in_transaction(
                &mut tx,
                corpus,
                base,
                &proof
                    .choices
                    .iter()
                    .map(|choice| choice.media_id)
                    .collect::<Vec<_>>(),
                Some(&snapshot.revision),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn lookup_refinement(
        &self,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRefinementRequest,
    ) -> Result<Option<DiscoveryRunRecord>> {
        let row = sqlx::query!("SELECT id,refinement,background FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2", corpus.account_id(), request.request_id).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        self.read_record(corpus, row.id, false).await?;
        require_context_pipelines(row.refinement.as_ref(), None)?;
        let context = match row.refinement
            .map(serde_json::from_value::<DiscoveryStoredRefinementContext>)
            .transpose()? {
                Some(DiscoveryStoredRefinementContext::Legacy(c)) => Some(c),
                Some(DiscoveryStoredRefinementContext::PlanEdit(_)) => return Err(MediaError::Conflict(
                    "Discovery request identity was used with a different command".into())),
                None => None,
            };
        if row.background
            || context
                .as_ref()
                .map(|c| serde_json::to_value(&c.request))
                .transpose()?
                != Some(serde_json::to_value(request)?)
        {
            return Err(MediaError::Conflict(
                "Discovery request identity was used with a different command"
                    .into(),
            ));
        }
        self.read(corpus, row.id).await.map(Some)
    }

    pub async fn prepare_refinement_request(
        &self,
        corpus: &AuthorizedCorpus,
        request: DiscoveryRefinementRequest,
    ) -> Result<(DiscoveryRequest, DiscoveryRefinementContext)> {
        let operation = self
            .operation_for_proposal(corpus, request.base_proposal_id)
            .await?;
        let parent = operation
            .record
            .proposal
            .filter(|_| {
                matches!(operation.record.status, ProposalStatus::Succeeded)
                    || (request.continue_evaluation
                        && matches!(
                            operation.record.status,
                            ProposalStatus::Failed | ProposalStatus::Cancelled
                        ))
            })
            .ok_or_else(|| {
                MediaError::Conflict(
                    "Refinement requires a completed reviewed proposal".into(),
                )
            })?;
        let mut tx = self.pool.begin().await?;
        self.revalidate_proposal_in_transaction(&mut tx, corpus, &parent)
            .await?;
        let reviewed_evidence = match &request.reviewed_media_ids {
            Some(ids) => {
                self.revalidate_reviewed_for_refinement_in_transaction(
                    &mut tx,
                    corpus,
                    &parent,
                    ids,
                    parent.evaluation.as_ref().map(|s| s.revision.as_str()),
                )
                .await?
            }
            None => Vec::new(),
        };
        tx.commit().await?;
        let (effective, context) =
            crate::application::discovery_refinement::prepare_refinement_with_evidence(
                &parent,
                &operation.rule,
                request,
                &reviewed_evidence,
            )?;
        crate::application::intelligence_runtime::semantic_discovery::validate_discovery_request(&effective)?;
        Ok((effective, context))
    }

    pub async fn revalidate_refinement_parent(
        &self,
        corpus: &AuthorizedCorpus,
        context: &DiscoveryRefinementContext,
    ) -> Result<()> {
        let operation = self
            .operation_for_proposal(corpus, context.request.base_proposal_id)
            .await?;
        if operation.proposal_revision.as_ref()
            != Some(&context.request.base_revision)
        {
            return Err(MediaError::Conflict(
                "Refinement parent changed".into(),
            ));
        }
        let parent = operation.record.proposal.ok_or_else(|| {
            MediaError::Conflict("Refinement parent is unavailable".into())
        })?;
        let mut tx = self.pool.begin().await?;
        self.revalidate_proposal_in_transaction(&mut tx, corpus, &parent)
            .await?;
        if let Some(ids) = &context.request.reviewed_media_ids {
            self.revalidate_reviewed_for_refinement_in_transaction(
                &mut tx,
                corpus,
                &parent,
                ids,
                parent.evaluation.as_ref().map(|s| s.revision.as_str()),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn update_budget(
        &self,
        policy: DiscoveryBudgetPolicy,
        author: &Author,
    ) -> Result<DiscoveryBudgetPolicy> {
        if policy.monthly_token_budget < 0
            || policy.monthly_request_budget < 0
            || (policy.background_enabled
                && (policy.monthly_token_budget < DISCOVERY_RESERVED_TOKENS
                    || policy.monthly_request_budget
                        < DISCOVERY_RESERVED_REQUESTS))
        {
            return Err(MediaError::InvalidMedia("An enabled background budget must cover at least one bounded run (205000 tokens, 9 requests)".into()));
        }
        let mut tx = self.pool.begin().await?;
        let before = sqlx::query_as!(DiscoveryBudgetPolicy,"SELECT background_enabled,monthly_token_budget,monthly_request_budget FROM semantic_discovery_budget WHERE singleton=true FOR UPDATE").fetch_one(&mut *tx).await?;
        sqlx::query!("UPDATE semantic_discovery_budget SET background_enabled=$1,monthly_token_budget=$2,monthly_request_budget=$3,revision=revision+1,updated_at=now() WHERE singleton=true",policy.background_enabled,policy.monthly_token_budget,policy.monthly_request_budget).execute(&mut *tx).await?;
        let change = Change::edit(
            "settings.update",
            Target::settings("discovery_budget", "Discovery budget"),
            serde_json::to_value(before)?,
            serde_json::to_value(&policy)?,
            |names| format!("Changed the Discovery budget: {names}"),
        );
        author.record(&mut *tx, change).await?;
        tx.commit().await?;
        Ok(policy)
    }
    pub async fn budget(&self) -> Result<DiscoveryBudgetPolicy> {
        let row=sqlx::query!("SELECT background_enabled,monthly_token_budget,monthly_request_budget FROM semantic_discovery_budget WHERE singleton=true").fetch_one(&self.pool).await?;
        Ok(DiscoveryBudgetPolicy {
            background_enabled: row.background_enabled,
            monthly_token_budget: row.monthly_token_budget,
            monthly_request_budget: row.monthly_request_budget,
        })
    }
    /// No 2000-row snapshot cap. Each statement is a bounded authorized window.
    pub async fn corpus_window(
        &self,
        corpus: &AuthorizedCorpus,
        libraries: &[LibraryId],
        after: Option<(String, Uuid)>,
        use_watch_history: bool,
    ) -> Result<Vec<CorpusWindowItem>> {
        let libraries: Vec<_> = corpus
            .intersect_libraries(libraries)
            .iter()
            .map(|id| id.0)
            .collect();
        if libraries.is_empty() {
            return Ok(Vec::new());
        }
        let after_kind = after.as_ref().map(|(kind, _)| kind.as_str());
        let after_id = after.as_ref().map(|(_, id)| *id);
        let rows=sqlx::query!(r#"
            SELECT id AS "id!",library_id AS "library_id!",kind AS "kind!",tmdb_id,title AS "title!",year,summary,runtime_minutes,genres AS "genres!",watched AS "watched!" FROM (
                SELECT mr.id,mr.library_id,'movie'::text AS kind,mr.tmdb_id,COALESCE(mm.title,mr.title) AS title,EXTRACT(YEAR FROM mm.release_date)::int AS year,mm.overview AS summary,mm.runtime AS runtime_minutes,
                    ARRAY(SELECT name FROM movie_genres WHERE movie_id=mr.id ORDER BY name) AS genres,
                    ($4 AND (EXISTS(SELECT 1 FROM user_watch_progress w WHERE w.user_id=$5 AND w.media_uuid=mr.id AND w.position>0) OR EXISTS(SELECT 1 FROM ferrex.completed_watch_titles w WHERE w.user_id=$5 AND w.media_uuid=mr.id))) AS watched
                FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
                LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                WHERE mr.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL
                UNION ALL
                SELECT sr.id,sr.library_id,'series',sr.tmdb_id,COALESCE(sm.name,sr.title),EXTRACT(YEAR FROM sm.first_air_date)::int,sm.overview,NULL::int,
                    ARRAY(SELECT name FROM series_genres WHERE series_id=sr.id ORDER BY name),
                    ($4 AND (EXISTS(SELECT 1 FROM user_watch_progress w JOIN episode_references er ON er.id=w.media_uuid WHERE w.user_id=$5 AND er.series_id=sr.id AND w.position>0) OR EXISTS(SELECT 1 FROM ferrex.completed_watch_titles w WHERE w.user_id=$5 AND (w.media_uuid=sr.id OR EXISTS(SELECT 1 FROM episode_references er WHERE er.id=w.media_uuid AND er.series_id=sr.id)))))
                FROM series sr LEFT JOIN series_metadata sm ON sm.series_id=sr.id
                WHERE sr.library_id=ANY($1) AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=sr.library_id WHERE er.series_id=sr.id AND mf.is_available AND mf.tombstoned_at IS NULL)
            ) corpus WHERE ($2::text IS NULL OR (kind,id)>($2,$3::uuid)) ORDER BY kind,id LIMIT 256
        "#,&libraries,after_kind,after_id,use_watch_history,corpus.account_id()).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|row| {
                let media_id = if row.kind == "movie" {
                    MediaID::Movie(MovieID(row.id))
                } else {
                    MediaID::Series(SeriesID(row.id))
                };
                let metadata = SnapshotRow {
                    media_id,
                    title: row.title,
                    year: row.year,
                    genres: row.genres,
                    summary: row.summary,
                    runtime_minutes: row
                        .runtime_minutes
                        .and_then(|n| u32::try_from(n).ok()),
                    available: true,
                    synthetic_fields: Vec::new(),
                };
                let metadata_hash = canonical_hash(&metadata)?;
                Ok(CorpusWindowItem {
                    key: (row.kind, row.id),
                    tmdb_id: row.tmdb_id.and_then(|id| u64::try_from(id).ok()),
                    evidence: DiscoveryEvidence {
                        details: None,
                        reference: String::new(),
                        library_id: LibraryId(row.library_id),
                        metadata,
                        metadata_hash,
                        sources: vec!["server:canonical-catalog".into()],
                        supplement: None,
                        watch_context: use_watch_history.then(|| {
                            if row.watched {
                                "Previously watched or started".into()
                            } else {
                                "No recorded viewing".into()
                            }
                        }),
                    },
                })
            })
            .collect()
    }
    /// Recheck durable selections immediately before accepting a delayed proposal.
    /// The caller must also fence policy/availability in its commit transaction.
    pub async fn revalidate_proposal(
        &self,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
    ) -> Result<()> {
        if proposal.server_id != corpus.server_id()
            || proposal.owner_id != corpus.account_id()
            || proposal.policy_revision != corpus.policy_revision()
            || proposal.corpus_revision != corpus.corpus_revision()
        {
            return Err(MediaError::Conflict(
                "Discovery authority changed; prepare again".into(),
            ));
        }
        let ids: Vec<_> = proposal
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .chain(
                proposal
                    .reference_context
                    .iter()
                    .map(|e| e.metadata.media_id),
            )
            .collect();
        let current = self
            .evidence_for_ids(
                corpus,
                &proposal.request.library_ids,
                &ids,
                false,
            )
            .await?;
        for id in ids {
            let original = proposal
                .candidates
                .iter()
                .chain(proposal.reference_context.iter())
                .find(|e| e.metadata.media_id == id)
                .ok_or_else(|| {
                    MediaError::InvalidMedia(
                        "Selected discovery identity has no evidence".into(),
                    )
                })?;
            if !current.iter().any(|item| {
                item.evidence.metadata.media_id == id
                    && item.evidence.metadata_hash == original.metadata_hash
                    && (!proposal.choices.iter().any(|choice| choice.media_id == id)
                        || crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(
                            proposal.eligibility.as_ref().map(|e| &e.filters).unwrap_or(&proposal.request.filters),
                            &item.evidence.metadata))
            }) {
                return Err(MediaError::Conflict(
                    "Selected metadata or availability changed; prepare again"
                        .into(),
                ));
            }
        }
        Ok(())
    }
    /// Direct selected-ID read on the caller's SERIALIZABLE commit connection.
    /// Reading policy, account, server revision and selected catalog rows in this
    /// transaction lets PostgreSQL reject a concurrent change at commit.
    pub async fn revalidate_proposal_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
    ) -> Result<()> {
        if proposal.server_id != corpus.server_id()
            || proposal.owner_id != corpus.account_id()
            || proposal.policy_revision != corpus.policy_revision()
            || proposal.corpus_revision != corpus.corpus_revision()
        {
            return Err(MediaError::Conflict(
                "Discovery authority changed; prepare again".into(),
            ));
        }
        let ids: Vec<_> = proposal
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .chain(
                proposal
                    .reference_context
                    .iter()
                    .map(|e| e.metadata.media_id),
            )
            .collect();
        let current = self
            .evidence_for_ids_in_transaction(
                connection,
                corpus,
                &proposal.request.library_ids,
                &ids,
                false,
            )
            .await?;
        for id in ids {
            let original = proposal
                .candidates
                .iter()
                .chain(proposal.reference_context.iter())
                .find(|e| e.metadata.media_id == id)
                .ok_or_else(|| {
                    MediaError::InvalidMedia(
                        "Selected identity has no discovery evidence".into(),
                    )
                })?;
            if !current.iter().any(|item| {
                item.evidence.metadata.media_id == id
                    && item.evidence.metadata_hash == original.metadata_hash
                    && (!proposal.choices.iter().any(|choice| choice.media_id == id)
                        || crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(
                            proposal.eligibility.as_ref().map(|e| &e.filters).unwrap_or(&proposal.request.filters),
                            &item.evidence.metadata))
            }) {
                return Err(MediaError::Conflict("Selected or reference metadata/availability changed; prepare again".into()));
            }
        }
        Ok(())
    }
    pub async fn evidence_for_ids_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        libraries: &[LibraryId],
        ids: &[MediaID],
        use_watch_history: bool,
    ) -> Result<Vec<CorpusWindowItem>> {
        let authority=sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM account_content_policies p JOIN users u ON u.id=p.account_id CROSS JOIN content_access_server s WHERE p.account_id=$1 AND p.revision=$2 AND u.is_active AND s.server_id=$3 AND s.corpus_revision=$4) AS "current!""#,corpus.account_id(),corpus.policy_revision(),corpus.server_id(),corpus.corpus_revision()).fetch_one(&mut *connection).await?;
        if !authority {
            return Err(MediaError::Conflict(
                "Discovery authority changed; prepare again".into(),
            ));
        }
        let libraries: Vec<_> = corpus
            .intersect_libraries(libraries)
            .iter()
            .map(|id| id.0)
            .collect();
        let ids: Vec<_> = ids.iter().map(|id| *id.as_uuid()).collect();
        let rows=sqlx::query!(r#"
            SELECT id AS "id!",library_id AS "library_id!",kind AS "kind!",tmdb_id,title AS "title!",year,summary,runtime_minutes,genres AS "genres!",watched AS "watched!" FROM (
                SELECT mr.id,mr.library_id,'movie'::text AS kind,mr.tmdb_id,COALESCE(mm.title,mr.title) AS title,EXTRACT(YEAR FROM mm.release_date)::int AS year,mm.overview AS summary,mm.runtime AS runtime_minutes,
                    ARRAY(SELECT name FROM movie_genres WHERE movie_id=mr.id ORDER BY name) AS genres,
                    ($3 AND (EXISTS(SELECT 1 FROM user_watch_progress w WHERE w.user_id=$4 AND w.media_uuid=mr.id AND w.position>0) OR EXISTS(SELECT 1 FROM ferrex.completed_watch_titles w WHERE w.user_id=$4 AND w.media_uuid=mr.id))) AS watched
                FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
                LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                WHERE mr.library_id=ANY($1) AND mr.id=ANY($2) AND mf.is_available AND mf.tombstoned_at IS NULL
                UNION ALL
                SELECT sr.id,sr.library_id,'series',sr.tmdb_id,COALESCE(sm.name,sr.title),EXTRACT(YEAR FROM sm.first_air_date)::int,sm.overview,NULL::int,
                    ARRAY(SELECT name FROM series_genres WHERE series_id=sr.id ORDER BY name),
                    ($3 AND (EXISTS(SELECT 1 FROM user_watch_progress w JOIN episode_references er ON er.id=w.media_uuid WHERE w.user_id=$4 AND er.series_id=sr.id AND w.position>0) OR EXISTS(SELECT 1 FROM ferrex.completed_watch_titles w WHERE w.user_id=$4 AND (w.media_uuid=sr.id OR EXISTS(SELECT 1 FROM episode_references er WHERE er.id=w.media_uuid AND er.series_id=sr.id)))))
                FROM series sr LEFT JOIN series_metadata sm ON sm.series_id=sr.id
                WHERE sr.library_id=ANY($1) AND sr.id=ANY($2) AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=sr.library_id WHERE er.series_id=sr.id AND mf.is_available AND mf.tombstoned_at IS NULL)
            ) selected
        "#,&libraries,&ids,use_watch_history,corpus.account_id()).fetch_all(&mut *connection).await?;
        rows.into_iter()
            .map(|row| {
                let metadata = SnapshotRow {
                    media_id: if row.kind == "movie" {
                        MediaID::Movie(MovieID(row.id))
                    } else {
                        MediaID::Series(SeriesID(row.id))
                    },
                    title: row.title,
                    year: row.year,
                    genres: row.genres,
                    summary: row.summary,
                    runtime_minutes: row
                        .runtime_minutes
                        .and_then(|n| u32::try_from(n).ok()),
                    available: true,
                    synthetic_fields: Vec::new(),
                };
                let metadata_hash = canonical_hash(&metadata)?;
                Ok(CorpusWindowItem {
                    key: (row.kind, row.id),
                    tmdb_id: row.tmdb_id.and_then(|id| u64::try_from(id).ok()),
                    evidence: DiscoveryEvidence {
                        details: None,
                        reference: String::new(),
                        library_id: LibraryId(row.library_id),
                        metadata,
                        metadata_hash,
                        sources: vec!["server:canonical-catalog".into()],
                        supplement: None,
                        watch_context: use_watch_history.then(|| {
                            if row.watched {
                                "Previously watched or started".into()
                            } else {
                                "No recorded viewing".into()
                            }
                        }),
                    },
                })
            })
            .collect()
    }
    pub async fn evidence_for_ids(
        &self,
        corpus: &AuthorizedCorpus,
        libraries: &[LibraryId],
        ids: &[MediaID],
        use_watch_history: bool,
    ) -> Result<Vec<CorpusWindowItem>> {
        let mut connection = self.pool.acquire().await?;
        self.evidence_for_ids_in_transaction(
            &mut connection,
            corpus,
            libraries,
            ids,
            use_watch_history,
        )
        .await
    }
}
