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
