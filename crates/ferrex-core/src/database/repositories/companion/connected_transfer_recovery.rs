//! Facts and explicit closure never issue playback authority or compensate a
//! committed handoff. Original Full-family proof is reused per immutable leg.
use super::*;
use crate::database::repositories::channels::continuation::DomainHookError;

fn role(
    stored: &StoredTransfer,
    original: Uuid,
) -> Result<TransferEndpointRole> {
    if original == stored.accepted.source.auth {
        Ok(TransferEndpointRole::Source)
    } else if original == stored.accepted.destination.auth {
        Ok(TransferEndpointRole::Destination)
    } else if original == stored.accepted.controller {
        Ok(TransferEndpointRole::Controller)
    } else {
        Err(CompanionError::NotFound)
    }
}

impl PostgresCompanionRepository {
    async fn retain_unused_transfer_destination(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        stored: &mut StoredTransfer,
    ) -> Result<bool> {
        use super::super::phases::domain::NegotiatedPhase;
        use crate::{
            database::repositories::channels::continuation::{
                ChannelIssueDispatchEvidence, ChannelNoDispatchProof,
                DomainOutcome, RetainNoDispatchTransferRequest,
            },
            domain::companion::connected::transfer::TransferNoDispatchHold,
        };
        if stored.operation.no_dispatch_hold.is_some() {
            return Ok(false);
        }
        let proof = stored
            .operation
            .receipt
            .target_failed_before_effect
            .as_ref()
            .ok_or(CompanionError::Conflict("positive_no_dispatch_required"))?;
        let (origin, fact) =
            Self::load_connected_phase::<NegotiatedPhase<TransferRequest>>(
                tx,
                stored.owner,
                stored.accepted.request.operation_id,
            )
            .await?;
        let fact = fact.ok_or(CompanionError::Conflict(
            "domain_phase_evidence_unavailable",
        ))?;
        if fact.outcome != DomainOutcome::Transferred || fact.issued.is_none() {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let prepared = stored.operation.prepared_target().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?;
        let context = prepared.context();
        let source_queue = Self::queue_preflight(
            tx,
            stored.owner,
            stored.accepted.source.incarnation,
        )
        .await?;
        let destination_queue = Self::queue_preflight(
            tx,
            stored.owner,
            stored.accepted.destination.incarnation,
        )
        .await?;
        let mut ids =
            channels(stored.accepted.request.source.expected.context.as_ref());
        ids.extend(channels(Some(&context)));
        ids.sort();
        ids.dedup();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &ids,
                &tokens(&source_queue, &destination_queue),
            )
            .await
            .map_err(domain_failure)?;
        let expected =
            Self::domain_context_on(tx, stored.owner, &context).await?;
        let request = RetainNoDispatchTransferRequest {
            command_id: Uuid::now_v7(),
            device_id: stored.accepted.destination.client,
            origin: origin.request,
            expected,
            dispatch_evidence: ChannelIssueDispatchEvidence::NoDispatchProven {
                proof: ChannelNoDispatchProof {
                    operation_id: stored.accepted.destination_operation_id,
                    execution_id: proof.execution_id,
                    receiver_incarnation: proof.expected.incarnation,
                    control_epoch: proof.expected.control_epoch,
                    local_generation: proof.expected.local_generation,
                },
            },
        };
        let result = self
            .apply_connected_domain_phase(
                tx,
                corpus,
                stored.accepted.destination_operation_id,
                &request,
                Some(stored.accepted.request.operation_id),
                origin.negotiation,
            )
            .await?;
        let receipt = match result {
            PhaseOutcome::Applied {
                receipt,
                prepared: None,
            }
            | PhaseOutcome::Replayed { receipt } => receipt,
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_fact_changed",
                ));
            }
        };
        if receipt.outcome != DomainOutcome::Retained
            || receipt.continuation.is_none()
            || receipt.issued.is_some()
            || receipt.observation_command_id.is_some()
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        stored.operation.no_dispatch_hold =
            Some(Box::new(TransferNoDispatchHold {
                request,
                negotiation: origin.negotiation,
                retained: receipt,
            }));
        Ok(true)
    }

    pub(in super::super) async fn connected_transfer_recovery_evidence(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        origin: Uuid,
        sequence: u64,
    ) -> Result<TransferRecoveryEvidence> {
        let mut stored =
            Self::load_transfer(tx, actor.owner_id, origin).await?;
        if stored.accepted.request.operation_id != origin
            || stored.accepted.destination.device_session
                != receiver.device_session_id
            || stored.accepted.destination.client != receiver.client_device_id
        {
            return Err(CompanionError::NotFound);
        }
        let server: Option<Uuid> = sqlx::query_scalar("SELECT origin_server_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
            .bind(actor.owner_id).bind(origin).fetch_one(&mut **tx).await?;
        if server != Some(corpus.server_id()) {
            return Err(CompanionError::NotFound);
        }
        if stored.accepted.destination.auth != receiver.auth_session_id {
            let (recovered, role) = self
                .retired_transfer_authority(
                    tx,
                    CompanionActor {
                        owner_id: actor.owner_id,
                        auth_session_id: receiver.auth_session_id,
                    },
                    corpus,
                    origin,
                    stored.accepted.destination.auth,
                )
                .await?;
            if role != TransferEndpointRole::Destination {
                return Err(CompanionError::NotFound);
            }
            stored = recovered;
        }
        if stored.operation.receipt.sequence != sequence {
            return Err(CompanionError::Conflict("operation_changed"));
        }
        if stored.operation.recovery_successor.is_some() {
            return Err(CompanionError::Conflict(
                "transfer_recovery_origin_consumed",
            ));
        }
        if stored
            .operation
            .receipt
            .target_failed_before_effect
            .is_none()
            || !stored.operation.receipt.ownership_committed
        {
            return Err(CompanionError::Conflict(
                "positive_no_dispatch_required",
            ));
        }
        Self::transfer_content(tx, corpus, &stored).await?;
        let retained = self
            .retain_unused_transfer_destination(tx, corpus, &mut stored)
            .await?;
        let superseded = stored
            .operation
            .select_explicit_recovery()
            .map_err(admission)?;
        if retained || superseded {
            Self::save_transfer(tx, actor.owner_id, &stored).await?;
        }
        let hold = stored.operation.no_dispatch_hold.clone().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?;
        let target = target(
            &stored
                .operation
                .prepared_target()
                .ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?
                .context(),
        );
        Ok(TransferRecoveryEvidence {
            destination_operation_id: stored.accepted.destination_operation_id,
            incarnation: stored.accepted.destination.incarnation,
            target,
            hold,
        })
    }

    pub(in super::super) async fn claim_transfer_recovery_origin(
        tx: &mut Tx<'_>,
        owner: Uuid,
        parent: Uuid,
        child: Uuid,
        successor: Uuid,
    ) -> Result<()> {
        let mut stored = Self::load_transfer(tx, owner, parent).await?;
        if stored.accepted.destination_operation_id != child
            || stored.operation.recovery_successor.is_some()
        {
            return Err(CompanionError::Conflict(
                "transfer_recovery_origin_consumed",
            ));
        }
        stored.operation.recovery_successor = Some(successor);
        // Private tombstone only; immutable public receipts/requests do not change.
        sqlx::query("UPDATE companion_connected_operations SET document=$3 WHERE owner_id=$1 AND id=ANY($2::uuid[]) AND kind='transfer'")
            .bind(owner).bind(vec![parent, child]).bind(serde_json::to_value(&stored.operation)?).execute(&mut **tx).await?;
        Ok(())
    }

    async fn verify_transfer_source_ownership(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        stored: &StoredTransfer,
    ) -> Result<bool> {
        Self::transfer_content(tx, corpus, stored).await?;
        let source_queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            stored.accepted.source.incarnation,
        )
        .await?;
        let destination_queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            stored.accepted.destination.incarnation,
        )
        .await?;
        let mode: Option<Value> = sqlx::query_scalar(
            "SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE",
        )
        .bind(corpus.account_id())
        .fetch_optional(&mut **tx)
        .await?;
        let mut ids =
            channels(stored.accepted.request.source.expected.context.as_ref());
        ids.extend(channels(
            stored
                .accepted
                .request
                .destination
                .expected
                .context
                .as_ref(),
        ));
        if let Some(mode) = mode {
            let mode: crate::api::types::channels::ChannelMode =
                serde_json::from_value(mode)?;
            ids.extend(mode.active_channel_id);
        }
        let repository = PostgresChannelRepository::new(self.pool.clone());
        repository
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &ids,
                &tokens(&source_queue, &destination_queue),
            )
            .await
            .map_err(domain_failure)?;
        let expected = match Self::domain_context_on(
            tx,
            corpus.account_id(),
            stored
                .accepted
                .request
                .source
                .expected
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await
        {
            Ok(context) => context,
            Err(
                CompanionError::NotFound
                | CompanionError::Conflict("context_changed"),
            ) => return Ok(false),
            Err(error) => return Err(error),
        };
        match repository
            .current_domain_context_in_transaction(
                tx,
                corpus,
                stored.accepted.source.client,
                &expected,
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(
                DomainHookError::Superseded
                | DomainHookError::Consumed
                | DomainHookError::Unsupported,
            ) => Ok(false),
            Err(DomainHookError::Domain(
                crate::error::MediaError::Conflict(_)
                | crate::error::MediaError::NotFound(_)
                | crate::error::MediaError::InvalidMedia(_),
            )) => Ok(false),
            Err(error) => Err(domain_failure(error)),
        }
    }

    pub async fn cancel_connected_transfer(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: CancelCommand,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        role(&stored, actor.auth_session_id)?;
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if stored.operation.receipt.ownership_committed {
            return Err(CompanionError::Conflict("transfer_recovery_required"));
        }
        if stored.operation.source_execution_unresolved() {
            return Err(CompanionError::Conflict("source_quiescence_required"));
        }
        let verified = self
            .verify_transfer_source_ownership(&mut tx, corpus, &stored)
            .await?;
        if stored
            .operation
            .cancel(request.expected_sequence, verified)
            .map_err(admission)?
        {
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn fail_connected_transfer_source(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ReportFailure,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        Self::transfer_endpoint(&mut tx, actor, &stored.accepted.source)
            .await?;
        let verified = if report.kind == FailureKind::BeforeEffect {
            self.verify_transfer_source_ownership(&mut tx, corpus, &stored)
                .await?
        } else {
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            false
        };
        if stored
            .operation
            .fail_source(&report, verified)
            .map_err(admission)?
        {
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn fail_connected_transfer_destination(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ReportFailure,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        Self::transfer_endpoint(&mut tx, actor, &stored.accepted.destination)
            .await?;
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if stored
            .operation
            .fail_destination(&report)
            .map_err(admission)?
        {
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    async fn retired_transfer_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        original: Uuid,
    ) -> Result<(StoredTransfer, TransferEndpointRole)> {
        let stored = Self::load_transfer(tx, actor.owner_id, id).await?;
        let role = role(&stored, original)?;
        let leg = if role == TransferEndpointRole::Destination {
            stored.accepted.destination_operation_id
        } else {
            stored.accepted.request.operation_id
        };
        let endpoint = self
            .retired_operation_authority(tx, actor, corpus, leg, original)
            .await?;
        if (role == TransferEndpointRole::Controller
            && endpoint != RecoveredEndpoint::Controller)
            || (role != TransferEndpointRole::Controller
                && endpoint != RecoveredEndpoint::Receiver)
        {
            return Err(CompanionError::NotFound);
        }
        Self::transfer_content(tx, corpus, &stored).await?;
        Ok((stored, role))
    }

    async fn retired_transfer_facts(
        tx: &mut Tx<'_>,
        owner: Uuid,
        original: Uuid,
        role: TransferEndpointRole,
        stored: &StoredTransfer,
    ) -> Result<RetiredTransferFacts> {
        Ok(RetiredTransferFacts {
            version: 1,
            original_auth_session_id: original,
            endpoint: role,
            authority_retired: true,
            requires_fresh_selection: true,
            receipt: stored.operation.receipt.clone(),
            source_queue: Self::queue_snapshot_on(
                tx,
                owner,
                stored.accepted.source.incarnation,
            )
            .await?,
            destination_queue: Self::queue_snapshot_on(
                tx,
                owner,
                stored.accepted.destination.incarnation,
            )
            .await?,
            source_pause_effect_unknown: stored
                .operation
                .source_pause_effect_unknown(),
            destination_load_effect_unknown: stored
                .operation
                .destination_load_effect_unknown(),
            source_retirement_witness_id: stored
                .operation
                .source_retirement
                .as_ref()
                .map(|r| r.quiescence.witness_id),
            destination_retirement_witness_id: stored
                .operation
                .destination_retirement
                .as_ref()
                .map(|r| r.quiescence.witness_id),
        })
    }

    pub async fn recover_connected_transfer(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RecoverCommand,
    ) -> Result<RetiredTransferFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let (stored, role) = self
            .retired_transfer_authority(
                &mut tx,
                actor,
                corpus,
                id,
                request.original_auth_session_id,
            )
            .await?;
        let facts = Self::retired_transfer_facts(
            &mut tx,
            actor.owner_id,
            request.original_auth_session_id,
            role,
            &stored,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(facts)
    }

    pub async fn retire_connected_transfer_endpoint(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: RetireTransferEndpoint,
    ) -> Result<RetiredTransferFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let (mut stored, role) = self
            .retired_transfer_authority(
                &mut tx,
                actor,
                corpus,
                id,
                request.original_auth_session_id,
            )
            .await?;
        if role == TransferEndpointRole::Controller {
            return Err(CompanionError::NotFound);
        }
        let destination = role == TransferEndpointRole::Destination;
        if destination
            && !stored.operation.receipt.ownership_committed
            && stored.operation.source_execution_unresolved()
        {
            return Err(CompanionError::Conflict("source_quiescence_required"));
        }
        let saved = if destination {
            &stored.operation.destination_retirement
        } else {
            &stored.operation.source_retirement
        };
        if saved.is_none() {
            crate::domain::companion::connected::boundary::fresh_id(
                request.request_id,
                request.issued_at,
                Self::now(&mut tx).await?,
            )
            .map_err(admission)?;
        }
        let verified = if !stored.operation.receipt.ownership_committed {
            self.verify_transfer_source_ownership(&mut tx, corpus, &stored)
                .await?
        } else {
            false
        };
        if stored
            .operation
            .retire(destination, request.clone(), verified)
            .map_err(admission)?
        {
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let facts = Self::retired_transfer_facts(
            &mut tx,
            actor.owner_id,
            request.original_auth_session_id,
            role,
            &stored,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(facts)
    }
}
