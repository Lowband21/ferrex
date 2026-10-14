//! Busy ordinary replacement closes the exact source through its normal writer
//! and starts the target before publishing a one-time new-runtime load permit.
use super::super::phases::{OrdinaryClosePhase, OrdinaryStartPhase};
use super::*;
use crate::domain::watch::BeginOrdinaryViewingRequest;

impl PostgresCompanionRepository {
    /// Enables only the ordinary busy-source body. Native owners must implement
    /// quiesce/Stop/closure and empty allocation before integration enables it.
    pub fn with_connected_ordinary_replacements(mut self) -> Self {
        self.connected_ordinary_replacements = true;
        self
    }

    async fn ordinary_replacement_authority(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        packet: &AuthorizeOrdinaryReplacement,
        target: &StartTarget,
    ) -> Result<()> {
        let owner = corpus.account_id();
        let mode: Option<Value> = sqlx::query_scalar(
            "SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE",
        )
        .bind(owner)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(mode) = mode {
            let mode: ChannelMode = serde_json::from_value(mode)?;
            if mode.device_id == Some(receiver.client_device_id)
                && mode.active_channel_id.is_some()
            {
                return Err(CompanionError::Conflict("context_changed"));
            }
        }
        let current = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, owner)
            .await.map_err(domain_error)?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(CompanionError::NotFound);
        }
        Self::typed_queue_target(tx, corpus, target).await?;
        PostgresWatchStatusRepository::lock_watch_account(tx, owner)
            .await
            .map_err(domain_error)?;
        ledger::require_ready_on(tx, owner)
            .await
            .map_err(domain_error)?;
        let IdentifiedObservation::Ordinary { request: stopped } =
            &packet.stopped
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        let binding = &stopped.binding;
        let (_, key) = ledger::resolve_on(tx, corpus, binding.media_id)
            .await
            .map_err(domain_error)?;
        // A normal-first Stop may have closed this row. It must still describe
        // this original delivery; an older receipt cannot replace a new owner.
        let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2 AND media_id=$3 AND device_id=$4 AND delivery_id=$5 AND server_generation=$6 AND delivery_revision=$7 AND canonical_media_key=$8 AND progress_policy='ordinary' AND channel_id IS NULL)")
            .bind(owner).bind(binding.viewing_id).bind(serde_json::to_value(binding.media_id)?).bind(receiver.client_device_id)
            .bind(binding.delivery_id).bind(binding.server_generation as i64).bind(binding.revision as i64).bind(key.storage_key()).fetch_one(&mut **tx).await?;
        if !valid
            || binding.device_id != receiver.client_device_id
            || key != binding.canonical_media_key
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let other_open: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND viewing_id<>$3 AND NOT playback_closed)")
            .bind(owner).bind(receiver.client_device_id).bind(binding.viewing_id).fetch_one(&mut **tx).await?;
        if other_open {
            return Err(CompanionError::Conflict(
                "previous_viewing_unresolved",
            ));
        }
        Ok(())
    }

    pub async fn authorize_connected_ordinary_replacement(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeOrdinaryReplacement,
    ) -> Result<OrdinaryReplacementReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        if let Some(receipt) = stored
            .operation
            .replacement_replay(&packet)
            .map_err(admission)?
        {
            let reply = OrdinaryReplacementReply::Facts {
                receipt: receipt.clone(),
                target_failed_before_effect: stored
                    .operation
                    .target_failed_before_effect()
                    .cloned(),
            };
            // Facts take no later mode/watch locks. Fresh execution instead
            // checks corpus below, after mode, to preserve the domain order.
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            Self::finish(tx, actor).await?;
            return Ok(reply);
        }
        if !self.connected_ordinary_replacements {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let controller = CompanionActor {
            owner_id: actor.owner_id,
            auth_session_id: stored.controller,
        };
        let grant = self
            .connected_grant_on(
                &mut tx,
                controller,
                stored.operation.request().grant_id,
            )
            .await?;
        if grant.revision != stored.operation.request().grant_revision
            || grant.target_incarnation != stored.incarnation
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        let controller_authority =
            Self::authority(&mut tx, actor.owner_id, stored.controller).await?;
        let receiver_authority =
            Self::authority(&mut tx, actor.owner_id, stored.receiver).await?;
        let authority_expires_at = grant
            .expires_at
            .min(controller_authority.expires)
            .min(receiver_authority.expires)
            .min(receiver.expires_at);
        let now = Self::now(&mut tx).await?;
        stored
            .operation
            .validate_ordinary_source_closed(&packet, now)
            .map_err(admission)?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        packet
            .source_snapshot
            .admit_after(&latest)
            .map_err(admission)?;
        let Action::PlaySelected {
            target: StartTarget::OrdinaryMedia { media_id, intent },
            placement: Placement::Now,
        } = stored.operation.request().action
        else {
            return Err(CompanionError::Conflict("unsupported_action"));
        };
        let target = StartTarget::OrdinaryMedia { media_id, intent };
        Self::require_connected_now_queue(
            &mut tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        Self::ordinary_replacement_authority(
            &mut tx, corpus, &receiver, &packet, &target,
        )
        .await?;
        let IdentifiedObservation::Ordinary { request: stopped } =
            &packet.stopped
        else {
            unreachable!()
        };
        Self::apply_connected_ordinary_close(
            &mut tx,
            corpus,
            id,
            &OrdinaryClosePhase {
                device_id: receiver.client_device_id,
                request: stopped.clone(),
            },
        )
        .await?;
        let prepared = Self::apply_connected_ordinary_start(
            &mut tx,
            corpus,
            id,
            &OrdinaryStartPhase {
                device_id: receiver.client_device_id,
                request: BeginOrdinaryViewingRequest {
                    command_id: Uuid::now_v7(),
                    media_id,
                    intent,
                    resume_viewing_id: None,
                },
            },
        )
        .await?
        .ok_or(CompanionError::Conflict("domain_phase_reconcile_required"))?;
        let permit = stored
            .operation
            .authorize_ordinary_replacement_load(
                Uuid::now_v7(),
                packet.clone(),
                prepared,
                &self.control_support(),
                Self::now(&mut tx).await?,
                authority_expires_at,
            )
            .map_err(admission)?;
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(stored.incarnation).bind(packet.runtime.sequence as i64).bind(serde_json::to_value(&packet.runtime)?).execute(&mut *tx).await?;
        Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(OrdinaryReplacementReply::Prepare { receipt, permit })
    }
}
