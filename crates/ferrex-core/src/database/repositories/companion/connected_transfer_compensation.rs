//! A linked, single-use compensation, never a replay of either old native permit.
use super::super::phases::domain::NegotiatedPhase;
use super::*;
use crate::database::repositories::channels::continuation::{
    ChannelNoDispatchProof, ReturnTransferRequest, TransferReturnEvidence,
};

impl PostgresCompanionRepository {
    pub async fn restore_connected_transfer_source(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RestoreTransferSource,
    ) -> Result<TransferSourceReturnReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        let source = Self::connected_own_receiver(
            &mut tx,
            actor,
            request.runtime.fence.incarnation,
        )
        .await?;
        if source.client_device_id != stored.accepted.source.client
            || source.device_session_id != stored.accepted.source.device_session
        {
            return Err(CompanionError::NotFound);
        }
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if let Some(old) = &stored.operation.compensation_request {
            if *old != request {
                return Err(CompanionError::Conflict(
                    "source_return_already_authorized",
                ));
            }
            if stored
                .operation
                .expire(Self::now(&mut tx).await?)
                .map_err(admission)?
            {
                Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
            }
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(TransferSourceReturnReply::Facts { receipt });
        }
        if !stored
            .operation
            .reliable_intent
            .as_ref()
            .is_some_and(|i| i.automatic_source_resume)
        {
            return Err(CompanionError::Conflict(
                "source_return_consent_required",
            ));
        }
        let witness =
            stored.operation.source_quiescence.as_ref().ok_or(
                CompanionError::Conflict("source_quiescence_required"),
            )?;
        if stored.operation.recovery_successor.is_some()
            || stored.operation.receipt.observed.is_some()
        {
            return Err(CompanionError::Conflict(
                "transfer_recovery_origin_consumed",
            ));
        }
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        request.runtime.admit_after(&latest).map_err(admission)?;
        if request.runtime.context.is_some()
            || request.runtime.state != RuntimeState::Idle
            || request.runtime.fence.incarnation
                == witness.snapshot.fence.incarnation
                && (request.runtime.fence.control_epoch
                    != witness.snapshot.fence.control_epoch
                    || request.runtime.fence.local_generation
                        <= witness.snapshot.fence.local_generation)
        {
            return Err(CompanionError::Conflict(
                "fresh_empty_runtime_required",
            ));
        }
        if source.incarnation != stored.accepted.source.incarnation {
            let closed = Self::closed_predecessor_chain(
                &mut tx,
                actor.owner_id,
                stored.accepted.source.incarnation,
                source.incarnation,
            )
            .await?;
            if !closed {
                return Err(CompanionError::Conflict(
                    "positive_executor_closure_required",
                ));
            }
        }
        let committed = stored.operation.receipt.ownership_committed;
        let evidence = if !committed {
            if stored.operation.receipt.destination_execution_id.is_some() {
                return Err(transfer_blocker(
                    &stored,
                    true,
                    "destination_closure_required",
                    vec![PlaybackRecoveryAction::WaitForDestinationClosure],
                ));
            }
            TransferReturnEvidence::DestinationNotAuthorized
        } else if let Some(proof) =
            &stored.operation.receipt.target_failed_before_effect
        {
            TransferReturnEvidence::NoDispatchProven {
                proof: ChannelNoDispatchProof {
                    operation_id: stored.accepted.destination_operation_id,
                    execution_id: proof.execution_id,
                    receiver_incarnation: proof.expected.incarnation,
                    control_epoch: proof.expected.control_epoch,
                    local_generation: proof.expected.local_generation,
                },
            }
        } else {
            let closure: Option<Value> = sqlx::query_scalar("SELECT request FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
                .bind(actor.owner_id).bind(stored.accepted.destination.incarnation).fetch_optional(&mut *tx).await?;
            let closure: ClosePreviousExecutor = closure
                .map(serde_json::from_value)
                .transpose()?
                .ok_or_else(|| {
                    transfer_blocker(
                        &stored,
                        true,
                        "destination_closure_required",
                        vec![PlaybackRecoveryAction::WaitForDestinationClosure],
                    )
                })?;
            let ExecutorClosureProof::ExclusiveProcessLock {
                witness_id, ..
            } = closure.proof;
            TransferReturnEvidence::ExecutorClosed {
                incarnation: stored.accepted.destination.incarnation,
                witness_id,
            }
        };
        let current_context = if committed {
            stored
                .operation
                .prepared_target()
                .ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?
                .context()
        } else {
            witness
                .snapshot
                .context
                .clone()
                .ok_or(CompanionError::Conflict("unsupported_context"))?
        };
        let expected =
            Self::domain_context_on(&mut tx, actor.owner_id, &current_context)
                .await?;
        let mut source_queue =
            Self::queue_preflight(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        let mut destination_queue = Self::queue_preflight(
            &mut tx,
            actor.owner_id,
            stored.accepted.destination.incarnation,
        )
        .await?;
        let source_revision = source_queue.snapshot().revision;
        let destination_revision = destination_queue.snapshot().revision;
        let mut retired_source_queue =
            if source.incarnation != stored.accepted.source.incarnation {
                let old = Self::queue_preflight(
                    &mut tx,
                    actor.owner_id,
                    stored.accepted.source.incarnation,
                )
                .await?;
                if !source_queue.snapshot().entries.is_empty()
                    || source_queue.retained_token_id().is_some()
                    || source_queue.snapshot().boundary_pending
                {
                    return Err(CompanionError::Conflict("queue_changed"));
                }
                Some(old)
            } else {
                None
            };
        let original_source_revision = retired_source_queue
            .as_ref()
            .map(|q| q.snapshot().revision)
            .unwrap_or(source_revision);
        if original_source_revision
            != stored.operation.receipt.source_queue_revision
            || committed
                && destination_revision
                    != stored.operation.receipt.destination_queue_revision
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        // Preflight may describe a never-used empty queue without storage.
        // Materialize that exact queue before a compensation history row makes
        // absence ambiguous. Existing history still cannot synthesize evidence.
        let persisted_source_queue = Self::load_connected_queue(
            &mut tx,
            actor.owner_id,
            source.incarnation,
        )
        .await?;
        if persisted_source_queue != source_queue {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        if let Some(old) = &mut retired_source_queue {
            if committed {
                if !old.snapshot().entries.is_empty()
                    || old.retained_token_id().is_some()
                    || old.snapshot().boundary_pending
                {
                    return Err(CompanionError::Conflict("queue_changed"));
                }
            } else if old.snapshot().boundary_pending {
                return Err(CompanionError::Conflict("queue_changed"));
            } else if !old.snapshot().entries.is_empty()
                || old.retained_token_id().is_some()
            {
                old.carry_same_device_to(
                    original_source_revision,
                    &mut source_queue,
                    source_revision,
                )
                .map_err(admission)?;
                Self::save_connected_queue(
                    &mut tx,
                    actor.owner_id,
                    stored.accepted.source.incarnation,
                    original_source_revision,
                    old,
                )
                .await?;
                Self::save_connected_queue(
                    &mut tx,
                    actor.owner_id,
                    source.incarnation,
                    source_revision,
                    &source_queue,
                )
                .await?;
            }
        }
        let current_queue = if committed {
            &destination_queue
        } else {
            &source_queue
        };
        let original = if committed {
            Some(
                Self::load_connected_phase::<NegotiatedPhase<TransferRequest>>(
                    &mut tx,
                    actor.owner_id,
                    stored.accepted.request.operation_id,
                )
                .await?
                .0
                .request,
            )
        } else {
            None
        };
        let successor = Uuid::now_v7();
        let domain = ReturnTransferRequest {
            command_id: Uuid::now_v7(),
            original,
            source_device_id: if committed {
                stored.accepted.destination.client
            } else {
                source.client_device_id
            },
            destination_device_id: source.client_device_id,
            expected,
            retained_continuation: current_queue
                .retained_token_id()
                .map(|token_id| ContinuationRef { token_id }),
            source_heartbeat: (!committed)
                .then(|| super::reliable::progress(witness.heartbeat.clone())),
            evidence,
        };
        let PhaseOutcome::Applied {
            receipt: returned,
            prepared: Some(prepared),
        } = self
            .apply_connected_domain_phase(
                &mut tx,
                corpus,
                successor,
                &domain,
                Some(stored.accepted.request.operation_id),
                ChannelNegotiation {
                    collection_source_version: Some(1),
                    personal_channels_version: Some(1),
                },
            )
            .await?
        else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        if committed {
            let continuation = match (
                returned.continuation,
                destination_queue.snapshot().continuation,
            ) {
                (Some(token), Some(context)) => Some(RetainedContinuation {
                    token_id: token.token_id,
                    context,
                }),
                (None, None) => None,
                _ => {
                    return Err(CompanionError::Conflict(
                        "domain_phase_fact_changed",
                    ));
                }
            };
            destination_queue
                .transfer_to(
                    destination_revision,
                    &mut source_queue,
                    source_revision,
                    continuation,
                )
                .map_err(admission)?;
            Self::save_connected_queue(
                &mut tx,
                actor.owner_id,
                source.incarnation,
                source_revision,
                &source_queue,
            )
            .await?;
            Self::save_connected_queue(
                &mut tx,
                actor.owner_id,
                stored.accepted.destination.incarnation,
                destination_revision,
                &destination_queue,
            )
            .await?;
        }
        let mut session = stored
            .operation
            .receipt
            .reliable
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_protocol"))?
            .session
            .clone();
        session.ownership_revision = session
            .ownership_revision
            .checked_add(1)
            .ok_or(CompanionError::Capacity)?;
        session.owner_client_device_id = source.client_device_id;
        session.owner_incarnation = source.incarnation;
        session.context = prepared.context();
        session.queue_revision = source_queue.snapshot().revision;
        let now = Self::now(&mut tx).await?;
        let authority =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let permit = stored
            .operation
            .authorize_source_return(
                request.clone(),
                prepared,
                session.clone(),
                successor,
                Uuid::now_v7(),
                now,
                authority.expires.min(source.expires_at),
            )
            .map_err(admission)?;
        Self::save_playback_session(&mut tx, actor.owner_id, &session).await?;
        // Capture a linked successor before retiring the destination claim. The
        // source gets exactly one newly allocated execution, under restored owner.
        stored.operation.recovery_successor = Some(successor);
        sqlx::query("UPDATE companion_receivers SET control_epoch=control_epoch+1 WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(stored.accepted.destination.incarnation).execute(&mut *tx).await?;
        Self::write_connected_snapshot_on(
            &mut tx,
            actor.owner_id,
            source.incarnation,
            &request.runtime,
        )
        .await?;
        // Retire the original pair first, then reserve the actual current source
        // incarnation for the linked successor under the shared unique index.
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id,kind) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'authorized',$10,$11,1,$12,$13,$14,$13,$14,'transfer_compensation')")
            .bind(actor.owner_id).bind(successor).bind(stored.accepted.controller).bind(actor.auth_session_id).bind(source.incarnation)
            .bind(stored.accepted.request.source.grant_id).bind(serde_json::to_value(&request)?).bind(&stored.digest)
            .bind(serde_json::to_value(&stored.operation)?).bind(permit.expires_at).bind(now+Duration::days(commands::RETENTION_DAYS))
            .bind(corpus.server_id()).bind(source.device_session_id).bind(source.client_device_id).execute(&mut *tx).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(TransferSourceReturnReply::Prepare { receipt, permit })
    }
    pub async fn observe_connected_transfer_source_return(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ObservedCommand,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        let source = Self::connected_own_receiver(
            &mut tx,
            actor,
            report.snapshot.fence.incarnation,
        )
        .await?;
        if source.client_device_id != stored.accepted.source.client
            || source.device_session_id != stored.accepted.source.device_session
        {
            return Err(CompanionError::NotFound);
        }
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if stored
            .operation
            .observe_source_return(report.clone())
            .map_err(admission)?
        {
            self.connected_context(
                &mut tx,
                actor.owner_id,
                &source,
                report.snapshot.context.as_ref(),
            )
            .await?;
            let latest =
                Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                    .await?;
            // The single-use compensation authorizes this empty-generation to
            // prepared-context transition, just like the ordinary start path.
            if report.snapshot.fence != latest.fence
                || (!report.snapshot.uses_native_order_with(&latest)
                    && report.snapshot.sequence <= latest.sequence)
            {
                return Err(CompanionError::Conflict("context_changed"));
            }
            if !report
                .snapshot
                .superseded_native_observation_by(&latest)
                .map_err(admission)?
            {
                if report.snapshot.uses_native_order_with(&latest) {
                    report
                        .snapshot
                        .admit_native_order_after(&latest)
                        .map_err(admission)?;
                }
                Self::write_connected_snapshot_on(
                    &mut tx,
                    actor.owner_id,
                    source.incarnation,
                    &report.snapshot,
                )
                .await?;
            }
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
}
