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
        Ok(
            match self
                .authorize_connected_replacement(
                    actor, corpus, id, packet, false,
                )
                .await?
            {
                ChannelStartReply::Prepare { receipt, permit } => {
                    OrdinaryReplacementReply::Prepare { receipt, permit }
                }
                ChannelStartReply::Facts {
                    receipt,
                    target_failed_before_effect,
                    ..
                } => OrdinaryReplacementReply::Facts {
                    receipt,
                    target_failed_before_effect,
                },
            },
        )
    }
    pub async fn authorize_connected_channel_replacement(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeOrdinaryReplacement,
    ) -> Result<ChannelStartReply> {
        self.authorize_connected_replacement(actor, corpus, id, packet, true)
            .await
    }
    async fn authorize_connected_replacement(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeOrdinaryReplacement,
        channel_target: bool,
    ) -> Result<ChannelStartReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::NotFound);
        }
        let is_channel = matches!(
            stored.operation.request().action,
            Action::PlaySelected {
                target: StartTarget::FiniteChannel { .. }
                    | StartTarget::PersonalChannel { .. },
                placement: Placement::Now
            }
        );
        if is_channel != channel_target
            || channel_target && !self.connected_channel_starts
        {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        if let Some(receipt) = stored
            .operation
            .replacement_replay(&packet)
            .map_err(admission)?
        {
            let reply = ChannelStartReply::Facts {
                outcome: stored.operation.channel_start_outcome(),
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
        let target = stored
            .operation
            .selected_target()
            .ok_or(CompanionError::Conflict("unsupported_action"))?;
        self.preflight_connected_now_return(
            &mut tx,
            corpus,
            &receiver,
            &packet.source_snapshot,
            &stored.operation,
        )
        .await?;
        Self::verify_connected_next_episode(
            &mut tx,
            corpus,
            &packet.source_snapshot,
            &stored.operation,
        )
        .await?;
        Self::ordinary_replacement_authority(
            &mut tx, corpus, &receiver, &packet, &target,
        )
        .await?;
        self.apply_connected_now_return(
            &mut tx,
            corpus,
            &receiver,
            &stored.operation,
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
        let (prepared, outcome) = if let StartTarget::OrdinaryMedia {
            media_id,
            intent,
        } = target
        {
            (
                Some(
                    Self::apply_connected_ordinary_start(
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
                    .ok_or(CompanionError::Conflict(
                        "domain_phase_reconcile_required",
                    ))?,
                ),
                ChannelStartOutcome::Prepared,
            )
        } else {
            let selection =
                stored.operation.channel_selection().cloned().ok_or(
                    CompanionError::Conflict(
                        "domain_phase_evidence_unavailable",
                    ),
                )?;
            let super::super::phases::PhaseOutcome::Applied {
                receipt,
                prepared,
            } = self
                .apply_connected_domain_phase(
                    &mut tx,
                    corpus,
                    id,
                    &selection.request,
                    None,
                    selection.negotiation,
                )
                .await?
            else {
                return Err(CompanionError::Conflict(
                    "domain_phase_reconcile_required",
                ));
            };
            use crate::database::repositories::channels::continuation::DomainOutcome;
            match (receipt.outcome, prepared) {
                (DomainOutcome::Prepared, Some(prepared)) => {
                    (Some(prepared), ChannelStartOutcome::Prepared)
                }
                (DomainOutcome::Waiting, None) => {
                    (None, ChannelStartOutcome::Waiting)
                }
                (DomainOutcome::Exhausted, None) => {
                    (None, ChannelStartOutcome::Exhausted)
                }
                (DomainOutcome::NeedsAttention, None) => {
                    (None, ChannelStartOutcome::NeedsAttention)
                }
                _ => {
                    return Err(CompanionError::Conflict(
                        "domain_phase_reconcile_required",
                    ));
                }
            }
        };
        let permit = if let Some(prepared) = prepared {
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
            if channel_target {
                stored
                    .operation
                    .record_channel_replacement_outcome(outcome)
                    .map_err(admission)?;
            }
            Some(permit)
        } else {
            stored
                .operation
                .record_empty_channel_replacement(
                    packet.clone(),
                    outcome,
                    Self::now(&mut tx).await?,
                )
                .map_err(admission)?;
            None
        };
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(stored.incarnation).bind(packet.runtime.sequence as i64).bind(serde_json::to_value(&packet.runtime)?).execute(&mut *tx).await?;
        Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(match permit {
            Some(permit) => ChannelStartReply::Prepare { receipt, permit },
            None => ChannelStartReply::Facts {
                receipt,
                outcome: Some(outcome),
                target_failed_before_effect: None,
            },
        })
    }
}
