//! A target no-dispatch fact never erases the already accepted source EOF.
use super::*;
use crate::domain::companion::connected::OrdinaryStartCancellation;

impl PostgresCompanionRepository {
    async fn retired_boundary_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        original: Uuid,
    ) -> Result<StoredBoundary> {
        if self
            .retired_operation_authority(tx, actor, corpus, id, original)
            .await?
            != RecoveredEndpoint::Receiver
        {
            return Err(CompanionError::NotFound);
        }
        let stored = Self::load_boundary(tx, actor.owner_id, id).await?;
        let queue_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2)")
            .bind(actor.owner_id).bind(stored.incarnation).fetch_one(&mut **tx).await?;
        if !queue_exists {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        }
        Self::boundary_content(tx, actor.owner_id, &stored.operation).await?;
        Ok(stored)
    }

    fn retired_boundary_facts(
        original: Uuid,
        operation: &BoundaryOperation,
        queue: QueueSnapshot,
    ) -> RetiredQueueBoundaryFacts {
        RetiredQueueBoundaryFacts {
            version: 1,
            original_auth_session_id: original,
            authority_retired: true,
            requires_fresh_selection: true,
            last_receipt: operation.receipt.clone(),
            queue,
            load_effect_unknown: operation.load_effect_unknown(),
            retirement_request_id: operation
                .retirement
                .as_ref()
                .map(|r| r.request_id),
            witness_id: operation
                .retirement
                .as_ref()
                .map(|r| r.quiescence.witness_id),
        }
    }

    pub async fn recover_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RecoverCommand,
    ) -> Result<RetiredQueueBoundaryFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let stored = self
            .retired_boundary_authority(
                &mut tx,
                actor,
                corpus,
                id,
                request.original_auth_session_id,
            )
            .await?;
        let queue = Self::queue_snapshot_on(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
        )
        .await?;
        let facts = Self::retired_boundary_facts(
            request.original_auth_session_id,
            &stored.operation,
            queue,
        );
        Self::finish(tx, actor).await?;
        Ok(facts)
    }

    pub async fn retire_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RetireQueueBoundary,
    ) -> Result<RetiredQueueBoundaryFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored = self
            .retired_boundary_authority(
                &mut tx,
                actor,
                corpus,
                id,
                request.original_auth_session_id,
            )
            .await?;
        if stored.operation.retirement.is_none() {
            crate::domain::companion::connected::boundary::fresh_id(
                request.request_id,
                request.issued_at,
                Self::now(&mut tx).await?,
            )
            .map_err(admission)?;
        }
        if stored
            .operation
            .retire(request.clone())
            .map_err(admission)?
        {
            Self::save_boundary(&mut tx, actor.owner_id, &stored).await?;
        }
        let queue = Self::queue_snapshot_on(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
        )
        .await?;
        let facts = Self::retired_boundary_facts(
            request.original_auth_session_id,
            &stored.operation,
            queue,
        );
        Self::finish(tx, actor).await?;
        Ok(facts)
    }

    pub async fn fail_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ReportFailure,
    ) -> Result<QueueBoundaryReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_boundary(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        let mut changed = stored.operation.fail(&report).map_err(admission)?;
        if report.kind == FailureKind::BeforeEffect
            && matches!(
                stored.operation.prepared(),
                Some(PreparedPlayback::Ordinary { .. })
            )
        {
            let queue = Self::queue_preflight(
                &mut tx,
                actor.owner_id,
                stored.incarnation,
            )
            .await?;
            let tokens: Vec<_> = queue
                .retained_token_id()
                .map(|token_id| ContinuationRef { token_id })
                .into_iter()
                .collect();
            PostgresChannelRepository::new(self.pool.clone())
                .lock_connected_sources_in_transaction(
                    &mut tx,
                    corpus,
                    &channels(
                        stored.operation.request.snapshot.context.as_ref(),
                    ),
                    &tokens,
                )
                .await
                .map_err(domain_failure)?;
            let command_id = stored
                .operation
                .start_cancellation
                .as_ref()
                .map(|c| c.request.command_id)
                .unwrap_or_else(Uuid::now_v7);
            let request = Self::connected_ordinary_cancellation_request(
                &mut tx,
                corpus,
                receiver.client_device_id,
                id,
                stored.operation.prepared().ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?,
                command_id,
            )
            .await?;
            if let Some(saved) = &stored.operation.start_cancellation {
                if saved.execution_id != report.execution_id
                    || saved.request != request
                {
                    return Err(CompanionError::Conflict(
                        "domain_phase_changed",
                    ));
                }
            } else {
                stored.operation.start_cancellation =
                    Some(OrdinaryStartCancellation {
                        execution_id: report.execution_id,
                        request: request.clone(),
                        receipt: None,
                    });
            }
            if stored
                .operation
                .start_cancellation
                .as_ref()
                .is_none_or(|c| c.receipt.is_none())
            {
                sqlx::query("UPDATE companion_connected_operations SET document=$3,execution=$4 WHERE owner_id=$1 AND id=$2 AND kind='queue_boundary'")
                    .bind(actor.owner_id).bind(id).bind(serde_json::to_value(&stored.operation)?).bind(execution(&stored.operation)).execute(&mut *tx).await?;
                let receipt =
                    ledger::cancel_unobserved_ordinary_in_transaction(
                        &mut tx, corpus, &request,
                    )
                    .await
                    .map_err(super::super::commands::domain_error)?;
                stored
                    .operation
                    .start_cancellation
                    .as_mut()
                    .ok_or(CompanionError::Conflict(
                        "domain_phase_evidence_unavailable",
                    ))?
                    .receipt = Some(receipt);
                changed = true;
            }
        } else if report.kind == FailureKind::BeforeEffect
            && matches!(
                stored.operation.prepared(),
                Some(
                    PreparedPlayback::FiniteChannel { .. }
                        | PreparedPlayback::PersonalChannel { .. }
                )
            )
        {
            Self::boundary_content(&mut tx, actor.owner_id, &stored.operation)
                .await?;
            let hold = self
                .retain_connected_channel_issue(
                    &mut tx,
                    corpus,
                    super::super::channel_failure::ChannelIssueFailure {
                        operation: id,
                        incarnation: stored.incarnation,
                        device: receiver.client_device_id,
                        positive: stored
                            .operation
                            .receipt
                            .target_failed_before_effect
                            .as_ref()
                            .ok_or(CompanionError::Conflict(
                                "domain_phase_evidence_unavailable",
                            ))?,
                        prepared: stored.operation.prepared().ok_or(
                            CompanionError::Conflict(
                                "domain_phase_evidence_unavailable",
                            ),
                        )?,
                        source: stored
                            .operation
                            .request
                            .snapshot
                            .context
                            .as_ref(),
                        saved: stored.operation.channel_no_dispatch.as_ref(),
                    },
                )
                .await?;
            changed |= stored
                .operation
                .record_channel_no_dispatch(hold)
                .map_err(admission)?;
        } else {
            Self::boundary_content(&mut tx, actor.owner_id, &stored.operation)
                .await?;
        }
        if changed {
            Self::save_boundary(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
}
