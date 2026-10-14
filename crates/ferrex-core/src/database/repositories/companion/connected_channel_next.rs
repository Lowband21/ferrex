//! Canonical manual Next for an empty queue without a retained return.
use super::super::phases::{
    PhaseOutcome, domain::ChannelNextPhase, domain_failure,
};
use super::*;
use crate::{
    api::types::channels::{
        ChannelAdvanceReason, ChannelCommand, ChannelCommandRequest,
        ChannelNegotiation, PersonalChannelCommand,
    },
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{DomainContext, DomainOutcome},
    },
};

impl PostgresCompanionRepository {
    /// Integration policy only; the normal constructor remains disabled.
    pub fn with_connected_channel_next(mut self) -> Self {
        self.connected_channel_next = true;
        self
    }

    pub(super) async fn preflight_connected_channel_next(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        revision: Option<u64>,
    ) -> Result<()> {
        if !self.connected_channel_next {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        snapshot.validate().map_err(admission)?;
        if corpus.account_id() != actor.owner_id
            || !matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let channel = match &snapshot.context {
            Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
                ticket.channel_id
            }
            Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
                ticket.ticket.channel_id
            }
            _ => return Err(CompanionError::Conflict("unsupported_context")),
        };
        let queue =
            Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                .await?;
        if revision.is_some_and(|r| queue.snapshot().revision != r)
            || queue.snapshot().boundary_pending
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        if !queue.snapshot().entries.is_empty()
            || queue.retained_token_id().is_some()
        {
            return Err(CompanionError::Conflict(
                "manual_next_queue_policy_pending",
            ));
        }
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(tx, corpus, &[channel], &[])
            .await
            .map_err(domain_failure)?;
        self.connected_context(
            tx,
            actor.owner_id,
            receiver,
            snapshot.context.as_ref(),
        )
        .await
    }

    pub async fn authorize_connected_channel_next(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeChannelNext,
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
            .channel_next_replay(&packet)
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
        stored
            .operation
            .validate_channel_next_closed(&packet, Self::now(&mut tx).await?)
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
        self.preflight_connected_channel_next(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &packet.source_snapshot,
            Some(packet.expected_queue_revision),
        )
        .await?;
        let context = packet
            .source_snapshot
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("context_changed"))?;
        let repository = PostgresChannelRepository::new(self.pool.clone());
        let initial =
            Self::domain_context_on(&mut tx, actor.owner_id, context).await?;
        let initial = repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                receiver.client_device_id,
                &initial,
            )
            .await
            .map_err(domain_failure)?;
        let delivery = match context {
            PlaybackContext::FiniteChannel { ticket, .. } => {
                ticket.directive_id
            }
            PlaybackContext::PersonalChannel { ticket, .. } => {
                ticket.ticket.directive_id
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
        let negotiation = ChannelNegotiation {
            collection_source_version: Some(1),
            personal_channels_version: Some(1),
        };
        let phase =
            match (&stored.operation.request().action, &packet.observation) {
                (
                    Action::NextItem,
                    IdentifiedObservation::FiniteChannel { request },
                ) => {
                    if request.device_id != receiver.client_device_id {
                        return Err(CompanionError::NotFound);
                    }
                    let ChannelCommand::Checkpoint { observation } =
                        &request.command
                    else {
                        return Err(CompanionError::Invalid(
                            "invalid_domain_request",
                        ));
                    };
                    // The original normal Checkpoint owns the actual sample. UserSkip
                    // itself does not write progress. Capture its post-checkpoint CAS.
                    repository
                        .command_with_source_in_transaction(
                            &mut tx,
                            actor.owner_id,
                            request.clone(),
                            negotiation.collection_source_version,
                        )
                        .await
                        .map_err(domain_error)?;
                    let current = repository
                        .current_domain_context_in_transaction(
                            &mut tx,
                            corpus,
                            receiver.client_device_id,
                            &initial,
                        )
                        .await
                        .map_err(domain_failure)?;
                    let DomainContext::Finite {
                        ticket,
                        mode_revision,
                        session_revision,
                        ..
                    } = &current
                    else {
                        return Err(CompanionError::Conflict(
                            "context_changed",
                        ));
                    };
                    let raw = ChannelCommandRequest {
                        command_id: Uuid::now_v7(),
                        device_id: receiver.client_device_id,
                        expected_mode_revision: *mode_revision,
                        expected_session_revision: Some(*session_revision),
                        expected_definition_revision: request
                            .expected_definition_revision,
                        command: ChannelCommand::Advance {
                            ticket: ticket.clone(),
                            reason: ChannelAdvanceReason::UserSkip,
                            observation: Some(observation.clone()),
                        },
                    };
                    ChannelNextPhase::Finite {
                        expected: current,
                        request: raw,
                    }
                }
                (
                    Action::NextTurn,
                    IdentifiedObservation::PersonalChannel { request },
                ) => {
                    if request.device_id != receiver.client_device_id
                        || !matches!(
                            request.command,
                            PersonalChannelCommand::SkipTurn { .. }
                        )
                    {
                        return Err(CompanionError::Invalid(
                            "invalid_domain_request",
                        ));
                    }
                    ChannelNextPhase::Personal {
                        expected: initial,
                        request: request.clone(),
                    }
                }
                _ => {
                    return Err(CompanionError::Conflict(
                        "unsupported_context",
                    ));
                }
            };
        let PhaseOutcome::Applied {
            receipt: fact,
            prepared,
        } = self
            .apply_connected_domain_phase(
                &mut tx,
                corpus,
                id,
                &phase,
                None,
                negotiation,
            )
            .await?
        else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        let outcome = match fact.outcome {
            DomainOutcome::Prepared
                if prepared.is_some() && fact.issued.is_some() =>
            {
                ChannelStartOutcome::Prepared
            }
            DomainOutcome::Exhausted
                if prepared.is_none() && fact.issued.is_none() =>
            {
                ChannelStartOutcome::Exhausted
            }
            DomainOutcome::Waiting
                if prepared.is_none() && fact.issued.is_none() =>
            {
                ChannelStartOutcome::Waiting
            }
            DomainOutcome::NeedsAttention
                if prepared.is_none() && fact.issued.is_none() =>
            {
                ChannelStartOutcome::NeedsAttention
            }
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_fact_changed",
                ));
            }
        };
        let permit = stored
            .operation
            .record_channel_next(
                packet.clone(),
                prepared,
                outcome,
                &self.control_support(),
                Self::now(&mut tx).await?,
                expires,
            )
            .map_err(admission)?;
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
