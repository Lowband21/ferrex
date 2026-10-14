//! Positive old-executor retirement. Facts only; no auth, watch, queue, grant,
//! playback start/stop or permit mutation is performed here.
use super::*;

impl PostgresCompanionRepository {
    pub async fn retire_connected_receiver_command(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RetireReceiverCommand,
    ) -> Result<RetiredReceiverFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let (mut stored, endpoint) = self
            .retired_command_authority(
                &mut tx,
                actor,
                corpus,
                id,
                request.original_auth_session_id,
            )
            .await?;
        if endpoint != RecoveredEndpoint::Receiver {
            return Err(CompanionError::NotFound);
        }
        // Exact historical replay is factual even after the short fresh-request
        // window. A different body cannot replace an already captured witness.
        if stored.operation.retirement().is_none() {
            let now = Self::now(&mut tx).await?;
            let stamp = request
                .request_id
                .get_timestamp()
                .filter(|_| request.request_id.get_version_num() == 7)
                .and_then(|t| {
                    let (seconds, nanos) = t.to_unix();
                    DateTime::from_timestamp(
                        i64::try_from(seconds).ok()?,
                        nanos,
                    )
                })
                .ok_or(CompanionError::Invalid("request_id_time_required"))?;
            if (stamp - request.issued_at)
                .num_milliseconds()
                .unsigned_abs()
                > 1000
                || request.issued_at > now + Duration::seconds(5)
                || now - request.issued_at > Duration::seconds(30)
            {
                return Err(CompanionError::Invalid(
                    "request_id_time_mismatch",
                ));
            }
        }
        if stored
            .operation
            .retire_receiver(request.clone())
            .map_err(admission)?
        {
            Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt().clone();
        let facts = RetiredReceiverFacts {
            version: PROTOCOL_VERSION,
            operation_id: id,
            request_id: request.request_id,
            witness_id: request.quiescence.witness_id,
            authority_retired: true,
            requires_fresh_selection: true,
            effect_unknown: !matches!(
                receipt.execution,
                Execution::Observed | Execution::FailedBeforeEffect
            ),
            receipt,
            target_failed_before_effect: stored
                .operation
                .target_failed_before_effect()
                .cloned(),
        };
        Self::finish(tx, actor).await?;
        Ok(facts)
    }
}
