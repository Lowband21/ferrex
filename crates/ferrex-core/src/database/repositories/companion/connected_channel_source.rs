//! A channel source is suspended with its original Checkpoint; selecting Now
//! never fabricates a terminal or automatically returns to the interrupted item.
use super::super::phases::{OrdinaryStartPhase, PhaseOutcome, domain_failure};
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{DomainOutcome, ProgressIdentity, SuspendRequest},
    },
};
impl PostgresCompanionRepository {
    pub fn with_connected_channel_replacements(mut self) -> Self {
        self.connected_channel_replacements = true;
        self
    }
    pub(super) async fn selected_source_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
    ) -> Result<()> {
        match snapshot.context {
            Some(PlaybackContext::Ordinary { .. })
                if self.connected_ordinary_replacements =>
            {
                self.ordinary_control_authority(
                    tx, actor, corpus, receiver, snapshot, true,
                )
                .await
            }
            Some(
                PlaybackContext::FiniteChannel { .. }
                | PlaybackContext::PersonalChannel { .. },
            ) if self.connected_channel_replacements => {
                snapshot.validate().map_err(admission)?;
                if corpus.account_id() != actor.owner_id
                    || !matches!(
                        snapshot.state,
                        RuntimeState::Playing | RuntimeState::Paused
                    )
                {
                    return Err(CompanionError::Conflict("context_changed"));
                }
                self.connected_context(
                    tx,
                    actor.owner_id,
                    receiver,
                    snapshot.context.as_ref(),
                )
                .await
            }
            _ => {
                Err(CompanionError::Conflict("busy_start_requires_quiescence"))
            }
        }
    }
    pub async fn authorize_connected_channel_source_replacement(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeChannelSourceReplacement,
    ) -> Result<ChannelStartReply> {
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
        if stored
            .operation
            .channel_source_replay(&packet)
            .map_err(admission)?
        {
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            let reply = ChannelStartReply::Facts {
                receipt: stored.operation.receipt().clone(),
                outcome: stored.operation.channel_start_outcome(),
                target_failed_before_effect: stored
                    .operation
                    .target_failed_before_effect()
                    .cloned(),
            };
            Self::finish(tx, actor).await?;
            return Ok(reply);
        }
        if !self.connected_channel_replacements {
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
        let expires = grant
            .expires_at
            .min(controller_authority.expires)
            .min(receiver_authority.expires)
            .min(receiver.expires_at);
        let now = Self::now(&mut tx).await?;
        stored
            .operation
            .validate_channel_source_closed(&packet, now)
            .map_err(admission)?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        packet
            .source_snapshot
            .admit_after(&latest)
            .map_err(admission)?;
        if latest.fence != packet.source_snapshot.fence {
            return Err(CompanionError::Conflict("context_changed"));
        }
        self.preflight_connected_now_return(
            &mut tx,
            corpus,
            &receiver,
            &packet.source_snapshot,
            &stored.operation,
        )
        .await?;
        let queue =
            Self::queue_preflight(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        if queue.snapshot().revision != packet.expected_queue_revision
            || queue.snapshot().boundary_pending
            || queue.retained_token_id().is_some()
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        self.selected_source_authority(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &packet.source_snapshot,
        )
        .await?;
        let Action::PlaySelected {
            target,
            placement: Placement::Now,
        } = stored.operation.request().action.clone()
        else {
            return Err(CompanionError::Conflict("unsupported_action"));
        };
        Self::typed_queue_target(&mut tx, corpus, &target).await?;
        let repository = PostgresChannelRepository::new(self.pool.clone());
        let context = packet
            .source_snapshot
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("context_changed"))?;
        let actual =
            Self::domain_context_on(&mut tx, actor.owner_id, context).await?;
        let actual = repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                receiver.client_device_id,
                &actual,
            )
            .await
            .map_err(domain_failure)?;
        let (source_channel, delivery) = match context {
            PlaybackContext::FiniteChannel { ticket, .. } => {
                (ticket.channel_id, ticket.directive_id)
            }
            PlaybackContext::PersonalChannel { ticket, .. } => {
                (ticket.ticket.channel_id, ticket.ticket.directive_id)
            }
            _ => return Err(CompanionError::Conflict("unsupported_context")),
        };
        let other: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND NOT playback_closed AND delivery_id IS NOT NULL AND delivery_id<>$3)")
            .bind(actor.owner_id).bind(receiver.client_device_id).bind(delivery).fetch_one(&mut *tx).await?;
        if other {
            return Err(CompanionError::Conflict(
                "previous_viewing_unresolved",
            ));
        }
        let mut selection = stored.operation.channel_selection().cloned();
        if let Some(selection) = &selection {
            let target_channel = match selection.request.target { crate::database::repositories::channels::continuation::StartChannelTarget::Finite { channel_id } | crate::database::repositories::channels::continuation::StartChannelTarget::Personal { channel_id } => channel_id };
            let doc: Value = sqlx::query_scalar(
                "SELECT document FROM channels WHERE owner_id=$1 AND id=$2",
            )
            .bind(actor.owner_id)
            .bind(target_channel)
            .fetch_one(&mut *tx)
            .await?;
            let definition = doc["definition"]["revision"].as_u64();
            let session = doc["session"]["revision"].as_u64();
            if definition
                != Some(selection.request.expected_definition_revision)
                || session.is_none_or(|r| {
                    if target_channel == source_channel {
                        r < selection.request.expected_session_revision
                    } else {
                        r != selection.request.expected_session_revision
                    }
                })
            {
                return Err(CompanionError::Conflict("selection_changed"));
            }
        }
        let heartbeat = match &packet.checkpoint {
            IdentifiedObservation::FiniteChannel { request } => {
                ProgressIdentity::Finite {
                    request: request.clone(),
                    receipt: None,
                }
            }
            IdentifiedObservation::PersonalChannel { request } => {
                ProgressIdentity::Personal {
                    request: request.clone(),
                    receipt: None,
                }
            }
            _ => return Err(CompanionError::Conflict("unsupported_context")),
        };
        let negotiation = ChannelNegotiation {
            collection_source_version: Some(1),
            personal_channels_version: Some(1),
        };
        let PhaseOutcome::Applied {
            receipt,
            prepared: None,
        } = self
            .apply_connected_domain_phase(
                &mut tx,
                corpus,
                id,
                &SuspendRequest {
                    command_id: Uuid::now_v7(),
                    source_device_id: receiver.client_device_id,
                    expected: actual,
                    heartbeat,
                },
                None,
                negotiation,
            )
            .await?
        else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        if receipt.outcome != DomainOutcome::Retained
            || receipt.continuation.is_none()
            || receipt.issued.is_some()
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let (prepared, outcome) = if let StartTarget::OrdinaryMedia {
            media_id,
            intent,
        } = target
        {
            if !self.connected_idle_starts {
                return Err(CompanionError::Conflict("unsupported_action"));
            }
            let prepared = Self::apply_connected_ordinary_start(
                &mut tx,
                corpus,
                id,
                &OrdinaryStartPhase {
                    device_id: receiver.client_device_id,
                    request:
                        crate::domain::watch::BeginOrdinaryViewingRequest {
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
            ))?;
            (Some(prepared), ChannelStartOutcome::Prepared)
        } else {
            if !self.connected_channel_starts {
                return Err(CompanionError::Conflict("unsupported_action"));
            }
            let selection = selection.as_mut().ok_or(
                CompanionError::Conflict("domain_phase_evidence_unavailable"),
            )?;
            let mode: Value = sqlx::query_scalar(
                "SELECT document FROM channel_modes WHERE owner_id=$1",
            )
            .bind(actor.owner_id)
            .fetch_one(&mut *tx)
            .await?;
            selection.request.expected_mode_revision = mode["revision"]
                .as_u64()
                .ok_or(CompanionError::Conflict("context_changed"))?;
            let target_channel = match selection.request.target { crate::database::repositories::channels::continuation::StartChannelTarget::Finite { channel_id } | crate::database::repositories::channels::continuation::StartChannelTarget::Personal { channel_id } => channel_id };
            if target_channel == source_channel {
                let doc: Value = sqlx::query_scalar(
                    "SELECT document FROM channels WHERE owner_id=$1 AND id=$2",
                )
                .bind(actor.owner_id)
                .bind(target_channel)
                .fetch_one(&mut *tx)
                .await?;
                selection.request.expected_session_revision =
                    doc["session"]["revision"]
                        .as_u64()
                        .ok_or(CompanionError::Conflict("context_changed"))?;
            }
            let PhaseOutcome::Applied { receipt, prepared } = self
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
            Some(
                stored
                    .operation
                    .authorize_channel_source_load(
                        packet.clone(),
                        prepared,
                        Uuid::now_v7(),
                        &self.control_support(),
                        Self::now(&mut tx).await?,
                        expires,
                    )
                    .map_err(admission)?,
            )
        } else {
            stored
                .operation
                .record_empty_channel_source(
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
