//! Typed terminal failure and status are committed together; retries never overwrite a terminal attempt.
use super::*;

impl SemanticDiscoveryRepository {
    pub async fn finish_with_failure(
        &self,
        id: Uuid,
        proposal: Option<&DiscoveryProposal>,
        failure: Option<&DiscoveryFailure>,
        cancelled: bool,
    ) -> Result<bool> {
        let payload = proposal.map(serde_json::to_value).transpose()?;
        let summary = proposal.map(|proposal| {
            format!(
                "{} grounded discovery choices; {} works scanned",
                proposal.choices.len(),
                proposal.coverage.scanned_works
            )
        });
        let status = if proposal.is_some() {
            "succeeded"
        } else if cancelled {
            "cancelled"
        } else {
            "failed"
        };
        let failure = if proposal.is_some() {
            None
        } else {
            Some(failure.map(DiscoveryFailure::sanitized).unwrap_or_else(
                || {
                    DiscoveryFailure::new(
                        if cancelled {
                            DiscoveryFailureKind::Cancelled
                        } else {
                            DiscoveryFailureKind::Interrupted
                        },
                        DiscoveryFailureStage::Execution,
                        !cancelled,
                        Default::default(),
                    )
                },
            ))
        };
        let safe_error = failure.as_ref().map(ToString::to_string);
        let failure_value =
            failure.as_ref().map(serde_json::to_value).transpose()?;
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query!("UPDATE semantic_discovery_runs SET status=$2,proposal=COALESCE($3,proposal),error=$4,finished_at=now() WHERE id=$1 AND status IN ('queued','running') RETURNING run_id", id,status,payload,safe_error).fetch_optional(&mut *tx).await?;
        let terminal_written = changed.is_some();
        if let Some(changed) = changed {
            sqlx::query!("UPDATE intelligence_runs SET status=$3,error_excerpt=$4,result_summary=$5,finished_at=now(),updated_at=now(),metadata=CASE WHEN $2::jsonb IS NULL THEN metadata - 'discovery_failure' ELSE jsonb_set(metadata,'{discovery_failure}',$2::jsonb,true) END WHERE id=$1",changed.run_id,failure_value,status,safe_error,summary).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(terminal_written)
    }

    /// Called only after the owning discovery row and current authority are verified.
    pub(super) async fn read_failure(
        &self,
        corpus: &AuthorizedCorpus,
        proposal_id: Uuid,
        status: &str,
    ) -> Result<Option<DiscoveryFailure>> {
        if !matches!(status, "failed" | "cancelled") {
            return Ok(None);
        }
        let row = sqlx::query!("SELECT r.metadata->'discovery_failure' AS failure FROM intelligence_runs r JOIN semantic_discovery_runs d ON d.run_id=r.id WHERE d.id=$1 AND d.owner_id=$2 AND r.user_id=$2",proposal_id,corpus.account_id()).fetch_optional(&self.pool).await?.ok_or_else(||MediaError::NotFound("Discovery run".into()))?;
        Ok(Some(match row.failure {
            Some(value) => serde_json::from_value::<DiscoveryFailure>(value)
                .unwrap_or_else(|_| {
                    DiscoveryFailure::new(
                        DiscoveryFailureKind::Internal,
                        DiscoveryFailureStage::Execution,
                        false,
                        Default::default(),
                    )
                }),
            None => DiscoveryFailure::new(
                if status == "cancelled" {
                    DiscoveryFailureKind::Cancelled
                } else {
                    DiscoveryFailureKind::Interrupted
                },
                DiscoveryFailureStage::Execution,
                status != "cancelled",
                Default::default(),
            ),
        }))
    }
}
