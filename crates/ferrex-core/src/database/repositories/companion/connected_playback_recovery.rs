//! Explicit repair of a positively unused ordinary Resume or channel Next issue.
use super::super::phases::{
    PhaseOutcome,
    domain::{ChannelNextPhase, NegotiatedPhase},
    domain_failure,
};
use super::transfer_resume::action_target;
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ChannelIssueDispatchEvidence, ChannelNoDispatchProof,
            ContinuationRef, DomainContext, DomainOutcome,
            PlaybackIssuanceOrigin, ResumeRequest,
            RetainNoDispatchPlaybackRequest,
        },
    },
    domain::companion::connected::{
        PlaybackNoDispatchHold, TransferRecoverySelection,
    },
};

fn context(prepared: &PreparedPlayback) -> DomainContext {
    match prepared {
        PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            ..
        } => DomainContext::Ordinary {
            binding: binding.clone(),
            viewing_revision: *initial_viewing_revision,
        },
        PreparedPlayback::FiniteChannel {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => DomainContext::Finite {
            ticket: ticket.clone(),
            mode_revision: *mode_revision,
            session_revision: *session_revision,
            viewing_revision: *initial_viewing_revision,
        },
        PreparedPlayback::PersonalChannel {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => DomainContext::Personal {
            ticket: ticket.clone(),
            mode_revision: *mode_revision,
            session_revision: *session_revision,
            viewing_revision: *initial_viewing_revision,
        },
    }
}
fn channels(expected: &DomainContext) -> Vec<Uuid> {
    match expected {
        DomainContext::Ordinary { .. } => vec![],
        DomainContext::Finite { ticket, .. } => vec![ticket.channel_id],
        DomainContext::Personal { ticket, .. } => {
            vec![ticket.ticket.channel_id]
        }
    }
}
fn target(expected: &DomainContext) -> StartTarget {
    match expected {
        DomainContext::Ordinary { binding, .. } => StartTarget::OrdinaryMedia {
            media_id: binding.media_id,
            intent: crate::domain::watch::OrdinaryViewingStartIntent::Resume,
        },
        DomainContext::Finite { ticket, .. } => StartTarget::FiniteChannel {
            channel_id: ticket.channel_id,
        },
        DomainContext::Personal { ticket, .. } => {
            StartTarget::PersonalChannel {
                channel_id: ticket.ticket.channel_id,
            }
        }
    }
}

impl PostgresCompanionRepository {
    async fn preflight_playback_hold(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        original_incarnation: Uuid,
        current_incarnation: Uuid,
        request: &RetainNoDispatchPlaybackRequest,
        held: Option<ContinuationRef>,
    ) -> Result<()> {
        let queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            original_incarnation,
        )
        .await?;
        let current =
            Self::queue_preflight(tx, corpus.account_id(), current_incarnation)
                .await?;
        let mut refs: Vec<_> = [
            queue.retained_token_id(),
            current.retained_token_id(),
            held.map(|r| r.token_id),
        ]
        .into_iter()
        .flatten()
        .map(|token_id| ContinuationRef { token_id })
        .collect();
        let mut source_channels = channels(&request.expected);
        match &request.origin {
            PlaybackIssuanceOrigin::OrdinaryResume { request } => {
                refs.push(request.continuation)
            }
            PlaybackIssuanceOrigin::FiniteNext { expected, .. }
            | PlaybackIssuanceOrigin::PersonalSkip { expected, .. } => {
                source_channels.extend(channels(expected))
            }
        }
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &source_channels,
                &refs,
            )
            .await
            .map_err(domain_failure)?;
        Ok(())
    }

    async fn retain_unused_playback(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        old: &mut StoredCommand,
        current_incarnation: Uuid,
    ) -> Result<PlaybackNoDispatchHold> {
        if let Some(hold) = old.operation.playback_no_dispatch().cloned() {
            self.preflight_playback_hold(
                tx,
                corpus,
                old.incarnation,
                current_incarnation,
                &hold.request,
                hold.retained.continuation,
            )
            .await?;
            return Ok(hold);
        }
        let prepared =
            old.operation
                .prepared_start()
                .ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?;
        let expected = context(prepared);
        let (origin, negotiation, fact) =
            if matches!(expected, DomainContext::Ordinary { .. }) {
                let (saved, fact) = Self::load_connected_phase::<
                    NegotiatedPhase<ResumeRequest>,
                >(
                    tx,
                    corpus.account_id(),
                    old.operation.request().operation_id,
                )
                .await?;
                (
                    PlaybackIssuanceOrigin::OrdinaryResume {
                        request: saved.request,
                    },
                    saved.negotiation,
                    fact,
                )
            } else if old.operation.is_channel_next() {
                let (saved, fact) = Self::load_connected_phase::<
                    NegotiatedPhase<ChannelNextPhase>,
                >(
                    tx,
                    corpus.account_id(),
                    old.operation.request().operation_id,
                )
                .await?;
                let origin = match saved.request {
                    ChannelNextPhase::Finite { expected, request } => {
                        PlaybackIssuanceOrigin::FiniteNext { expected, request }
                    }
                    ChannelNextPhase::Personal { expected, request } => {
                        PlaybackIssuanceOrigin::PersonalSkip {
                            expected,
                            request,
                        }
                    }
                };
                (origin, saved.negotiation, fact)
            } else {
                return Err(CompanionError::Conflict("unsupported_context"));
            };
        let fact = fact.ok_or(CompanionError::Conflict(
            "domain_phase_evidence_unavailable",
        ))?;
        if fact.outcome != DomainOutcome::Prepared
            || fact.issued.is_none()
            || fact.continuation.is_some()
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        // Personal Skip's original source observation is legitimate ancestry.
        let expected_observation = match &origin {
            PlaybackIssuanceOrigin::PersonalSkip { request, .. } => {
                Some(request.command_id)
            }
            _ => None,
        };
        if fact.observation_command_id != expected_observation {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let positive = old
            .operation
            .target_failed_before_effect()
            .ok_or(CompanionError::Conflict("positive_no_dispatch_required"))?;
        if positive.expected.incarnation != old.incarnation {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let device = match &expected {
            DomainContext::Ordinary { binding, .. } => binding.device_id,
            DomainContext::Finite { ticket, .. } => {
                fact.issued
                    .as_ref()
                    .filter(|f| f.delivery_id == ticket.directive_id)
                    .ok_or(CompanionError::Conflict(
                        "domain_phase_fact_changed",
                    ))?
                    .device_id
            }
            DomainContext::Personal { ticket, .. } => {
                fact.issued
                    .as_ref()
                    .filter(|f| f.delivery_id == ticket.ticket.directive_id)
                    .ok_or(CompanionError::Conflict(
                        "domain_phase_fact_changed",
                    ))?
                    .device_id
            }
        };
        let request = RetainNoDispatchPlaybackRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            origin,
            expected,
            dispatch_evidence: ChannelIssueDispatchEvidence::NoDispatchProven {
                proof: ChannelNoDispatchProof {
                    operation_id: old.operation.request().operation_id,
                    execution_id: positive.execution_id,
                    receiver_incarnation: old.incarnation,
                    control_epoch: positive.expected.control_epoch,
                    local_generation: positive.expected.local_generation,
                },
            },
        };
        self.preflight_playback_hold(
            tx,
            corpus,
            old.incarnation,
            current_incarnation,
            &request,
            None,
        )
        .await?;
        let outcome = self
            .apply_connected_domain_phase(
                tx,
                corpus,
                old.operation.request().operation_id,
                &request,
                None,
                negotiation,
            )
            .await?;
        let retained = match outcome {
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
        if retained.outcome != DomainOutcome::Retained
            || retained.continuation.is_none()
            || retained.issued.is_some()
            || retained.observation_command_id.is_some()
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let hold = PlaybackNoDispatchHold {
            request,
            negotiation,
            retained,
        };
        old.operation
            .record_playback_no_dispatch(hold.clone())
            .map_err(admission)?;
        Ok(hold)
    }

    pub async fn submit_connected_playback_recovery(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitPlaybackRecovery,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let request = &intent.command;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)")
            .bind(actor.owner_id).bind(request.operation_id).fetch_one(&mut *tx).await?;
        if exists {
            let mut stored = Self::load_command(
                &mut tx,
                actor.owner_id,
                request.operation_id,
            )
            .await?;
            if stored.controller != actor.auth_session_id {
                return Err(CompanionError::NotFound);
            }
            if stored.operation.request() != request
                || stored
                    .operation
                    .transfer_recovery()
                    .is_none_or(|s| s.intent != intent || !s.command_origin)
            {
                return Err(CompanionError::Conflict("operation_id_reused"));
            }
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            self.refresh_command(&mut tx, actor, &mut stored).await?;
            let receipt = stored.operation.receipt().clone();
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        crate::domain::companion::connected::boundary::fresh_id(
            request.operation_id,
            request.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        if intent.origin_operation_id == request.operation_id
            || intent.expected_origin_sequence == 0
            || intent.expected_queue_revision == 0
        {
            return Err(CompanionError::Invalid("invalid_recovery_origin"));
        }
        let requested = action_target(&request.action)?;
        let supported = match requested {
            StartTarget::OrdinaryMedia { .. } => self.connected_idle_starts,
            _ => self.connected_channel_next && self.connected_channel_starts,
        };
        if !supported {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let grant = self
            .connected_grant_on(&mut tx, actor, request.grant_id)
            .await?;
        if grant.revision != request.grant_revision
            || grant.target_incarnation != request.expected.fence.incarnation
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        let controller =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let receiver_authority =
            Self::authority(&mut tx, actor.owner_id, receiver.auth_session_id)
                .await?;
        if receiver_authority.device != receiver.device_session_id
            || receiver_authority.client != receiver.client_device_id
        {
            return Err(CompanionError::NotFound);
        }
        let row = sqlx::query("SELECT receiver_session_id,endpoint_identity_version,origin_server_id,receiver_device_session_id,receiver_client_device_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 AND kind='command' FOR UPDATE")
            .bind(actor.owner_id).bind(intent.origin_operation_id).fetch_optional(&mut *tx).await?.ok_or(CompanionError::NotFound)?;
        if row.try_get::<Option<i16>, _>("endpoint_identity_version")?
            != Some(1)
            || row.try_get::<Option<Uuid>, _>("origin_server_id")?
                != Some(corpus.server_id())
            || row.try_get::<Option<Uuid>, _>("receiver_device_session_id")?
                != Some(receiver.device_session_id)
            || row.try_get::<Option<Uuid>, _>("receiver_client_device_id")?
                != Some(receiver.client_device_id)
        {
            return Err(CompanionError::NotFound);
        }
        let original_auth: Uuid = row.try_get("receiver_session_id")?;
        if original_auth != receiver.auth_session_id
            && self
                .retired_operation_authority(
                    &mut tx,
                    CompanionActor {
                        owner_id: actor.owner_id,
                        auth_session_id: receiver.auth_session_id,
                    },
                    corpus,
                    intent.origin_operation_id,
                    original_auth,
                )
                .await?
                != RecoveredEndpoint::Receiver
        {
            return Err(CompanionError::NotFound);
        }
        let mut old = Self::load_command(
            &mut tx,
            actor.owner_id,
            intent.origin_operation_id,
        )
        .await?;
        if old.operation.receipt().sequence != intent.expected_origin_sequence {
            return Err(CompanionError::Conflict("operation_changed"));
        }
        if old.operation.playback_recovery_consumed() {
            return Err(CompanionError::Conflict(
                "playback_recovery_origin_consumed",
            ));
        }
        let positive =
            old.operation.target_failed_before_effect().cloned().ok_or(
                CompanionError::Conflict("positive_no_dispatch_required"),
            )?;
        Self::command_content(&mut tx, actor.owner_id, &old).await?;
        let expected = context(old.operation.prepared_start().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?);
        if requested != target(&expected) {
            return Err(CompanionError::Conflict("original_target_changed"));
        }
        let hold = Box::pin(self.retain_unused_playback(
            &mut tx,
            corpus,
            &mut old,
            receiver.incarnation,
        ))
        .await?;
        old.operation.invalidate(true).map_err(admission)?;
        Self::save_command(&mut tx, actor.owner_id, &old).await?;
        let source_channels = channels(&hold.request.expected);
        let queue = Box::pin(self.carry_retired_queue_for_recovery(
            &mut tx,
            actor,
            corpus,
            &receiver,
            old.incarnation,
            intent.retired_queue_revision,
            intent.expected_queue_revision,
            &source_channels,
        ))
        .await?;
        let held_ordinary_viewing = match &hold.request.expected {
            DomainContext::Ordinary { binding, .. } => Some(binding.viewing_id),
            _ => None,
        };
        let selection = TransferRecoverySelection {
            intent: intent.clone(),
            request: ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: receiver.client_device_id,
                continuation: hold.retained.continuation.ok_or(
                    CompanionError::Conflict(
                        "domain_phase_evidence_unavailable",
                    ),
                )?,
            },
            negotiation: hold.negotiation,
            origin_operation_id: intent.origin_operation_id,
            queue_revision: queue.snapshot().revision,
            retained_token_id: queue.retained_token_id(),
            source_channels,
            held_ordinary_viewing,
            command_origin: true,
        };
        self.preflight_transfer_recovery(
            &mut tx, corpus, &receiver, &selection,
        )
        .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        if snapshot.fence.incarnation == positive.expected.incarnation
            && (snapshot.fence.control_epoch < positive.expected.control_epoch
                || snapshot.fence.control_epoch
                    == positive.expected.control_epoch
                    && snapshot.fence.local_generation
                        <= positive.expected.local_generation)
        {
            return Err(CompanionError::Conflict(
                "fresh_empty_runtime_required",
            ));
        }
        Self::idle_selected_resume_authority(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &snapshot,
            &request.action,
            held_ordinary_viewing,
        )
        .await?;
        let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_one(&mut *tx).await?;
        if busy {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        let now = Self::now(&mut tx).await?;
        let mut operation = ConnectedOperation::accept(
            request.clone(),
            &snapshot,
            &self.control_support(),
            now,
        )
        .map_err(admission)?;
        operation
            .capture_transfer_recovery(selection.clone())
            .map_err(admission)?;
        let payload = serde_json::to_value(request)?;
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
        sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'pending',$10,$11,1,$12,$13,$14,$15,$16)")
            .bind(actor.owner_id).bind(request.operation_id).bind(actor.auth_session_id).bind(receiver.auth_session_id).bind(receiver.incarnation).bind(grant.grant_id)
            .bind(payload).bind(&digest).bind(serde_json::to_value(&operation)?).bind(request.expires_at).bind(now+Duration::days(RETENTION_DAYS))
            .bind(corpus.server_id()).bind(controller.device).bind(controller.client).bind(receiver_authority.device).bind(receiver_authority.client).execute(&mut *tx).await?;
        Self::capture_connected_phase_with_origin(
            &mut tx,
            actor.owner_id,
            request.operation_id,
            &NegotiatedPhase {
                request: selection.request,
                negotiation: selection.negotiation,
            },
            Some(selection.origin_operation_id),
        )
        .await?;
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let (count, active): (i64,i64) = sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE execution IN ('pending','authorized','unknown')) FROM companion_connected_operations WHERE owner_id=$1")
            .bind(actor.owner_id).fetch_one(&mut *tx).await?;
        if count > MAX_OPERATIONS || active > MAX_ACTIVE {
            return Err(CompanionError::Capacity);
        }
        let stored = StoredCommand {
            controller: actor.auth_session_id,
            receiver: receiver.auth_session_id,
            incarnation: receiver.incarnation,
            digest,
            delivered: false,
            operation,
        };
        Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub(super) async fn claim_playback_recovery_origin(
        tx: &mut Tx<'_>,
        owner: Uuid,
        origin: Uuid,
        successor: Uuid,
    ) -> Result<()> {
        let mut old = Self::load_command(tx, owner, origin).await?;
        if old.operation.playback_recovery_consumed() {
            return Err(CompanionError::Conflict(
                "playback_recovery_origin_consumed",
            ));
        }
        old.operation
            .claim_playback_recovery(successor)
            .map_err(admission)?;
        Self::save_command(tx, owner, &old).await
    }
}
