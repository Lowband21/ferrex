//! Discovery-only content receipts and atomic exact-plan reservations.
use super::*;
use crate::application::discovery_plan_edit::{
    self as edits, DiscoveryPlanEditRules, PlanEditResult,
};
use DiscoveryPlanEditErrorCode as Code;

impl SemanticDiscoveryRepository {
    /// Raw command recovery deliberately precedes current parent/evidence gates.
    /// It returns only already-owned operation IDs, never stale media metadata.
    pub async fn lookup_plan_edit(
        &self,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryPlanEditCommitRequest,
    ) -> PlanEditResult<Option<DiscoveryStartResponse>> {
        let row=sqlx::query!("SELECT id,request,background,policy_revision,corpus_revision,server_id,refinement,comparison FROM semantic_discovery_runs WHERE owner_id=$1 AND request_id=$2",corpus.account_id(),request.request_id)
            .fetch_optional(&self.pool).await.map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.server_id != corpus.server_id() {
            return Err(DiscoveryPlanEditError::new(Code::NotFound));
        }
        let context = row
            .refinement
            .map(serde_json::from_value::<DiscoveryStoredRefinementContext>)
            .transpose()
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        let Some(DiscoveryStoredRefinementContext::PlanEdit(accepted)) =
            context
        else {
            return Err(DiscoveryPlanEditError::new(Code::RequestConflict));
        };
        if row.background
            || row.comparison.is_some()
            || canonical_hash(&accepted.request)
                .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
                != canonical_hash(request)
                    .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
        {
            return Err(DiscoveryPlanEditError::new(Code::RequestConflict));
        }
        let record=sqlx::query!("SELECT run_id,status,proposal,error,policy_revision,corpus_revision,server_id FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2",row.id,corpus.account_id())
            .fetch_one(&self.pool).await.map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        Ok(Some(DiscoveryStartResponse {
            proposal_id: row.id,
            run_id: record.run_id,
        }))
    }

    pub async fn preview_plan_edit(
        &self,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryPlanEditPreviewRequest,
    ) -> PlanEditResult<DiscoveryPlanEditPreview> {
        edits::validate_preview_request(request)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        let preview =
            self.preview_plan_edit_on(&mut tx, corpus, request).await?;
        tx.commit()
            .await
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        Ok(preview)
    }

    async fn preview_plan_edit_on(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryPlanEditPreviewRequest,
    ) -> PlanEditResult<DiscoveryPlanEditPreview> {
        edits::validate_preview_request(request)?;
        if request.expected_authority.owner_id != corpus.account_id()
            || request.expected_authority.server_id != corpus.server_id()
        {
            return Err(DiscoveryPlanEditError::new(Code::NotFound));
        }
        let row=sqlx::query!("SELECT run_id,status,proposal,error,policy_revision,corpus_revision,server_id FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2",request.base_proposal_id,corpus.account_id())
            .fetch_optional(&mut *connection).await.map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
            .ok_or_else(|| DiscoveryPlanEditError::new(Code::NotFound))?;
        if row.server_id != corpus.server_id() {
            return Err(DiscoveryPlanEditError::new(Code::NotFound));
        }
        let authority = DiscoveryAuthority {
            owner_id: corpus.account_id(),
            server_id: corpus.server_id(),
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
        };
        if request.expected_authority != authority
            || row.policy_revision != authority.policy_revision
            || row.corpus_revision != authority.corpus_revision
        {
            return Err(DiscoveryPlanEditError::new(Code::AuthorityChanged));
        }
        if row.status != "succeeded" {
            return Err(DiscoveryPlanEditError::new(Code::UnsupportedBase));
        }
        let payload = row.proposal.ok_or_else(|| {
            DiscoveryPlanEditError::new(Code::UnsupportedBase)
        })?;
        require_proposal_pipeline(&payload)
            .map_err(|e| edits::media_error(e, Code::UnsupportedBase))?;
        let parent: DiscoveryProposal = serde_json::from_value(payload)
            .map_err(|_| DiscoveryPlanEditError::new(Code::UnsupportedBase))?;
        if parent.query_plan.as_ref().is_none_or(|p| p.version != 4) {
            return Err(DiscoveryPlanEditError::new(Code::UnsupportedBase));
        }
        let stored = sqlx::query!("SELECT request_id,request,refinement,comparison,created_at,finished_at,accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", parent.id, corpus.account_id())
            .fetch_one(&mut *connection).await.map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        require_pipeline(&stored.request)
            .map_err(|e| edits::media_error(e, Code::UnsupportedBase))?;
        require_context_pipelines(
            stored.refinement.as_ref(),
            stored.comparison.as_ref(),
        )
        .map_err(|e| edits::media_error(e, Code::UnsupportedBase))?;
        let context = stored
            .refinement
            .map(serde_json::from_value::<DiscoveryStoredRefinementContext>)
            .transpose()
            .map_err(|_| DiscoveryPlanEditError::new(Code::UnsupportedBase))?;
        let comparison = stored
            .comparison
            .map(serde_json::from_value::<DiscoveryComparisonContext>)
            .transpose()
            .map_err(|_| DiscoveryPlanEditError::new(Code::UnsupportedBase))?;
        let original: DiscoveryRequest = serde_json::from_value(stored.request)
            .map_err(|_| DiscoveryPlanEditError::new(Code::UnsupportedBase))?;
        let rule = context
            .as_ref()
            .map(|c| c.rule().clone())
            .or_else(|| comparison.as_ref().map(|c| c.rule.clone()))
            .unwrap_or_else(|| DiscoveryRule::from_request(&original))
            .with_eligibility(&parent);
        if crate::application::discovery_refinement::proposal_revision(
            &parent, &rule,
        )
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
            != request.base_revision
        {
            return Err(DiscoveryPlanEditError::new(Code::BaseChanged));
        }
        // Separate live authority refusal from later identity/metadata conflicts.
        self.evidence_for_ids_in_transaction(
            connection,
            corpus,
            &parent.request.library_ids,
            &[],
            false,
        )
        .await
        .map_err(|e| edits::media_error(e, Code::AuthorityChanged))?;
        self.revalidate_proposal_in_transaction(connection, corpus, &parent)
            .await
            .map_err(|e| edits::media_error(e, Code::EvidenceChanged))?;
        let evidence = self
            .revalidate_reviewed_for_refinement_in_transaction(
                connection,
                corpus,
                &parent,
                &request.reviewed_media_ids,
                parent.evaluation.as_ref().map(|s| s.revision.as_str()),
            )
            .await
            .map_err(|e| edits::media_error(e, Code::EvidenceChanged))?;
        let metadata = super::super::query_expression::query_metadata_for_ids_in_connection(
            connection, corpus, &request.reviewed_media_ids).await
            .map_err(|e| edits::media_error(e, Code::EvidenceChanged))?;
        edits::prepare_preview(
            &parent, &rule, &authority, request, &evidence, &metadata,
        )
    }

    pub async fn prepare_plan_edit_commit(
        &self,
        corpus: &AuthorizedCorpus,
        request: DiscoveryPlanEditCommitRequest,
    ) -> PlanEditResult<DiscoveryPlanEditAccepted> {
        let preview = self
            .preview_plan_edit(corpus, &request.preview_request)
            .await?;
        edits::accept_preview(request, preview)
    }

    pub async fn reserve_plan_edit_operation(
        &self,
        id: Uuid,
        run_id: Uuid,
        corpus: &AuthorizedCorpus,
        request: &DiscoveryRequest,
        accepted: &DiscoveryPlanEditAccepted,
    ) -> PlanEditResult<()> {
        accepted.validate()?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        let preview = self
            .preview_plan_edit_on(
                &mut tx,
                corpus,
                &accepted.request.preview_request,
            )
            .await?;
        let fresh = edits::accept_preview(accepted.request.clone(), preview)?;
        if canonical_hash(request)
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
            != canonical_hash(&fresh.effective_request()?)
                .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
        {
            return Err(DiscoveryPlanEditError::new(Code::PreviewChanged));
        }
        let context = serde_json::to_value(
            DiscoveryStoredRefinementContext::PlanEdit(fresh),
        )
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        self.reserve_operation_on(
            &mut tx,
            id,
            run_id,
            corpus,
            request,
            false,
            Some(context),
            None,
        )
        .await
        .map_err(|e| edits::media_error(e, Code::PreviewChanged))?;
        tx.commit()
            .await
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
        Ok(())
    }

    pub async fn revalidate_plan_edit_parent(
        &self,
        corpus: &AuthorizedCorpus,
        accepted: &DiscoveryPlanEditAccepted,
    ) -> Result<()> {
        let fresh = self
            .preview_plan_edit(corpus, &accepted.request.preview_request)
            .await
            .map_err(|e| MediaError::Conflict(e.message))?;
        edits::accept_preview(accepted.request.clone(), fresh)
            .map(|_| ())
            .map_err(|e| MediaError::Conflict(e.message))
    }
}
