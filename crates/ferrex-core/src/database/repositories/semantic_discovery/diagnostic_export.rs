//! Read-only, owner-scoped export of original finalized evidence.
use super::*;
impl SemanticDiscoveryRepository {
    pub async fn diagnostic_evidence_export(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        query: &DiscoveryEvidenceExportRequest,
    ) -> Result<DiscoveryEvidenceExportPage> {
        if !query.valid() {
            return Err(MediaError::InvalidMedia(
                "Invalid evidence export bounds".into(),
            ));
        }
        // Unlike operation_for_proposal/read, this may never finalize or checkpoint.
        let record = self.read_record(corpus, id, false).await?;
        let proposal = record.proposal.ok_or_else(|| {
            MediaError::Conflict("Frozen proposal unavailable".into())
        })?;
        let evaluation = proposal.evaluation.as_ref().ok_or_else(|| {
            MediaError::Conflict("Finalized evaluation required".into())
        })?;
        if evaluation.revision != query.evaluation_revision
            || query.offset > evaluation.evaluated_count
        {
            return Err(MediaError::Conflict(
                "Evaluation revision or cursor changed".into(),
            ));
        }
        let plan = proposal.query_plan.as_ref().ok_or_else(|| {
            MediaError::Conflict("Original query plan unavailable".into())
        })?;
        if canonical_hash(plan)? != evaluation.query_plan_revision {
            return Err(MediaError::Conflict(
                "Original query plan integrity changed".into(),
            ));
        }
        let rows = self
            .evaluated_window(
                id,
                query.offset,
                query.limit,
                DiscoveryConsideredSort::Title,
            )
            .await?;
        let expected =
            query.limit.min(evaluation.evaluated_count - query.offset);
        if rows.len() != expected {
            return Err(MediaError::Conflict(
                "Frozen evaluation row count changed".into(),
            ));
        }
        let ids: Vec<_> =
            rows.iter().map(|r| r.evidence.metadata.media_id).collect();
        let mut tx = self.pool.begin().await?;
        let original = self
            .revalidate_reviewed_in_transaction(
                &mut tx,
                corpus,
                &proposal,
                &ids,
                Some(&query.evaluation_revision),
            )
            .await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let evidence = original
                .iter()
                .find(|e| e.metadata.media_id == row.evidence.metadata.media_id)
                .ok_or_else(|| {
                    MediaError::Conflict(
                        "Frozen evidence identity changed".into(),
                    )
                })?;
            if canonical_hash(evidence)? != row.evidence_hash {
                return Err(MediaError::Conflict(
                    "Frozen evidence integrity changed".into(),
                ));
            }
            // Never serialize classifier judgments: their raw/history fields may
            // contain provider-native annotations unrelated to the evidence.
            items.push(DiscoveryEvidenceExportItem {
                evidence_hash: row.evidence_hash,
                evidence: evidence.clone(),
            });
        }
        let next = query.offset + items.len();
        let page = DiscoveryEvidenceExportPage {
            version: 1,
            proposal_id: id,
            run_id: record.run_id,
            evaluation: evaluation.clone(),
            query_plan: plan.clone(),
            request: proposal.request.clone(),
            items,
            offset: query.offset,
            next_offset: (next < evaluation.evaluated_count).then_some(next),
            total: evaluation.evaluated_count,
        };
        // Leave room for the native receipt's authority and integrity envelope.
        if serde_json::to_vec(&page)?.len() > 3 * 1024 * 1024 {
            return Err(MediaError::InvalidMedia(
                "Evidence export exceeds bound; retry a smaller page".into(),
            ));
        }
        // Explicit rollback documents the absence of persistent mutations.
        tx.rollback().await?;
        Ok(page)
    }
}
