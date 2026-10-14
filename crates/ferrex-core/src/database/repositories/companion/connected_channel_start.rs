//! Canonical channel Start for a positively empty receiver. Selection fences
//! are captured at acceptance; only the first committed result can carry a load.
use super::super::phases::{PhaseOutcome, domain_failure};
use super::*;
use crate::domain::companion::connected::ChannelSelection;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            DomainOutcome, StartChannelRequest, StartChannelTarget,
        },
    },
};

fn target(action: &Action) -> Result<(Uuid, StartChannelTarget)> {
    match action {
        Action::PlaySelected {
            target: StartTarget::FiniteChannel { channel_id },
            placement: Placement::Now,
        } => Ok((
            *channel_id,
            StartChannelTarget::Finite {
                channel_id: *channel_id,
            },
        )),
        Action::PlaySelected {
            target: StartTarget::PersonalChannel { channel_id },
            placement: Placement::Now,
        } => Ok((
            *channel_id,
            StartChannelTarget::Personal {
                channel_id: *channel_id,
            },
        )),
        _ => Err(CompanionError::Conflict("unsupported_action")),
    }
}

impl PostgresCompanionRepository {
    pub fn with_connected_channel_starts(mut self) -> Self {
        self.connected_channel_starts = true;
        self
    }

    async fn idle_channel_preflight(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        _incarnation: Uuid,
        channel: Uuid,
    ) -> Result<ChannelMode> {
        // The outer caller already preflighted its complete retained-source
        // union; this selected subset cannot replace that first lock set.
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(tx, corpus, &[channel], &[])
            .await
            .map_err(domain_failure)
    }

    pub(super) async fn capture_idle_channel_selection(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        action: &Action,
    ) -> Result<ChannelSelection> {
        let (id, selected) = target(action)?;
        let mode = self
            .idle_channel_preflight(tx, corpus, receiver.incarnation, id)
            .await?;
        if snapshot.context.is_some() {
            self.selected_source_authority(
                tx, actor, corpus, receiver, snapshot,
            )
            .await?;
            let Action::PlaySelected { target, .. } = action else {
                unreachable!()
            };
            Self::typed_queue_target(tx, corpus, target).await?;
        } else {
            Self::idle_selected_authority(
                tx, actor, corpus, receiver, snapshot, action,
            )
            .await?;
        }
        let document: Value = sqlx::query_scalar(
            "SELECT document FROM channels WHERE owner_id=$1 AND id=$2",
        )
        .bind(actor.owner_id)
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        let revision = |part: &str| {
            document
                .get(part)
                .and_then(|p| p.get("revision"))
                .and_then(Value::as_u64)
                .filter(|r| *r <= i64::MAX as u64)
                .ok_or(CompanionError::Conflict("context_changed"))
        };
        Ok(ChannelSelection {
            request: StartChannelRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: receiver.client_device_id,
                target: selected,
                expected_mode_revision: mode.revision,
                expected_session_revision: revision("session")?,
                expected_definition_revision: revision("definition")?,
            },
            negotiation: ChannelNegotiation {
                collection_source_version: Some(1),
                personal_channels_version: Some(1),
            },
        })
    }

    pub async fn connected_channel_start_facts(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<ChannelStartReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        Self::command_visible(actor, &stored)?;
        if !matches!(
            stored.operation.request().action,
            Action::NextItem
                | Action::NextTurn
                | Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
        ) {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        Self::command_content(&mut tx, actor.owner_id, &stored).await?;
        self.refresh_command(&mut tx, actor, &mut stored).await?;
        let reply = ChannelStartReply::Facts {
            receipt: stored.operation.receipt().clone(),
            outcome: stored.operation.channel_start_outcome(),
            target_failed_before_effect: stored
                .operation
                .target_failed_before_effect()
                .cloned(),
        };
        Self::finish(tx, actor).await?;
        Ok(reply)
    }

    pub async fn authorize_connected_channel_start(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeCommand,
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
        let (channel, _) = target(&stored.operation.request().action)?;
        if stored.digest != packet.payload_digest || !stored.delivered {
            return Err(CompanionError::Conflict("delivery_digest_changed"));
        }
        if stored
            .operation
            .channel_start_replay(&packet)
            .map_err(admission)?
        {
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            self.refresh_command(&mut tx, actor, &mut stored).await?;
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
        if !self.connected_channel_starts {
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
        if stored.operation.receipt().execution != Execution::Pending
            || now >= stored.operation.request().expires_at
            || now >= expires
        {
            return Err(CompanionError::Conflict("operation_not_pending"));
        }
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        packet.snapshot.admit_after(&latest).map_err(admission)?;
        crate::domain::companion::connected::admit_action(
            &stored.operation.request().action,
            &packet.snapshot,
            &self.control_support(),
        )
        .map_err(admission)?;
        let expected = &stored.operation.request().expected;
        if latest.context.is_some()
            || latest.fence != expected.fence
            || packet.snapshot.context.is_some()
            || packet.snapshot.state != RuntimeState::Idle
            || packet.snapshot.fence.incarnation != expected.fence.incarnation
            || packet.snapshot.fence.control_epoch
                != expected.fence.control_epoch
            || packet.snapshot.fence.local_generation
                <= expected.fence.local_generation
            || packet.snapshot.sequence <= expected.snapshot_sequence
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let result = if stored.operation.queue_return_resume().is_some() {
            self.apply_connected_queue_return_resume(
                &mut tx,
                corpus,
                &receiver,
                &stored.operation,
            )
            .await?
        } else if stored.operation.transfer_recovery().is_some() {
            self.apply_connected_transfer_recovery(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &stored.operation,
                &packet.snapshot,
            )
            .await?
        } else if stored.operation.channel_recovery().is_some() {
            self.apply_connected_channel_recovery(
                &mut tx,
                corpus,
                &receiver,
                &mut stored.operation,
            )
            .await?
        } else {
            self.preflight_connected_now_return(
                &mut tx,
                corpus,
                &receiver,
                &packet.snapshot,
                &stored.operation,
            )
            .await?;
            self.idle_channel_preflight(
                &mut tx,
                corpus,
                stored.incarnation,
                channel,
            )
            .await?;
            Self::idle_selected_authority(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &packet.snapshot,
                &stored.operation.request().action,
            )
            .await?;
            let selection =
                stored.operation.channel_selection().cloned().ok_or(
                    CompanionError::Conflict(
                        "domain_phase_evidence_unavailable",
                    ),
                )?;
            self.apply_connected_now_return(
                &mut tx,
                corpus,
                &receiver,
                &stored.operation,
            )
            .await?;
            let result = self
                .apply_connected_domain_phase(
                    &mut tx,
                    corpus,
                    id,
                    &selection.request,
                    None,
                    selection.negotiation,
                )
                .await?;
            result
        };
        let PhaseOutcome::Applied { receipt, prepared } = result else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        let (outcome, permit) = match (receipt.outcome, prepared) {
            (DomainOutcome::Prepared, Some(prepared)) => {
                let permit = stored
                    .operation
                    .authorize_idle_start(
                        Uuid::now_v7(),
                        &packet.snapshot,
                        &self.control_support(),
                        prepared,
                        now,
                        expires,
                    )
                    .map_err(admission)?;
                (ChannelStartOutcome::Prepared, Some(permit))
            }
            (DomainOutcome::Waiting, None) => {
                (ChannelStartOutcome::Waiting, None)
            }
            (DomainOutcome::Exhausted, None) => {
                (ChannelStartOutcome::Exhausted, None)
            }
            (DomainOutcome::NeedsAttention, None) => {
                (ChannelStartOutcome::NeedsAttention, None)
            }
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_reconcile_required",
                ));
            }
        };
        stored
            .operation
            .record_channel_start(packet.clone(), outcome)
            .map_err(admission)?;
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(stored.incarnation).bind(packet.snapshot.sequence as i64).bind(serde_json::to_value(&packet.snapshot)?).execute(&mut *tx).await?;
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
