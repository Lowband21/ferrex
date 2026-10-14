//! A new explicit command owns recovery; no old native authorization is rebound.
use super::super::phases::{
    PhaseOutcome, domain::NegotiatedPhase, domain_failure,
};
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ChannelIssuanceOrigin, ChannelIssueDispatchEvidence, DomainContext,
            DomainOutcome, ResumeRequest,
        },
    },
    domain::companion::connected::{
        ChannelNoDispatchHold, ChannelRecoverySelection,
        boundary::BoundaryOperation,
    },
};

fn selected_channel(action: &Action) -> Result<(Uuid, ContextKind)> {
    match action {
        Action::PlaySelected {
            target: StartTarget::FiniteChannel { channel_id },
            placement: Placement::Now,
        } => Ok((*channel_id, ContextKind::FiniteChannel)),
        Action::PlaySelected {
            target: StartTarget::PersonalChannel { channel_id },
            placement: Placement::Now,
        } => Ok((*channel_id, ContextKind::PersonalChannel)),
        _ => Err(CompanionError::Conflict("unsupported_action")),
    }
}
fn held_channel(hold: &ChannelNoDispatchHold) -> Result<(Uuid, ContextKind)> {
    match &hold.request.expected {
        DomainContext::Finite { ticket, .. } => {
            Ok((ticket.channel_id, ContextKind::FiniteChannel))
        }
        DomainContext::Personal { ticket, .. } => {
            Ok((ticket.ticket.channel_id, ContextKind::PersonalChannel))
        }
        _ => Err(CompanionError::Conflict("unsupported_context")),
    }
}
impl PostgresCompanionRepository {
    async fn channel_recovery_preflight(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        incarnation: Uuid,
        selection: &ChannelRecoverySelection,
    ) -> Result<()> {
        let queue =
            Self::queue_preflight(tx, corpus.account_id(), incarnation).await?;
        if queue.snapshot().revision != selection.intent.expected_queue_revision
            || queue.snapshot().boundary_pending
            || queue.retained_token_id().is_some()
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let mut refs = Vec::new();
        if let Some(token) = selection
            .hold
            .retained
            .as_ref()
            .and_then(|r| r.continuation)
        {
            refs.push(token);
        }
        if let ChannelIssuanceOrigin::Resume { request } =
            &selection.hold.request.origin
        {
            refs.push(request.continuation);
        }
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &[held_channel(&selection.hold)?.0],
                &refs,
            )
            .await
            .map_err(domain_failure)?;
        Ok(())
    }

    pub async fn submit_connected_channel_recovery(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitChannelRecovery,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let request = &intent.command;
        if let Some(value) = sqlx::query_scalar::<_,Value>("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 AND kind='command'")
            .bind(actor.owner_id).bind(request.operation_id).fetch_optional(&mut *tx).await?
        {
            let operation: ConnectedOperation = serde_json::from_value(value)?;
            let mut stored = Self::load_command(&mut tx, actor.owner_id, request.operation_id).await?;
            if stored.controller != actor.auth_session_id { return Err(CompanionError::NotFound); }
            if operation.request() != request || operation.channel_recovery().is_none_or(|r| r.intent != intent) {
                return Err(CompanionError::Conflict("operation_id_reused"));
            }
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            self.refresh_command(&mut tx, actor, &mut stored).await?;
            let receipt = stored.operation.receipt().clone();
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        if !self.connected_channel_starts {
            return Err(CompanionError::Conflict("unsupported_action"));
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
        let row = sqlx::query("SELECT kind,document,receiver_session_id,incarnation,endpoint_identity_version,origin_server_id,receiver_device_session_id,receiver_client_device_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 FOR UPDATE")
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
        let kind: String = row.try_get("kind")?;
        let document: Value = row.try_get("document")?;
        let (sequence, positive, hold) = match kind.as_str() {
            "command" => {
                let old: ConnectedOperation = serde_json::from_value(document)?;
                (
                    old.receipt().sequence,
                    old.target_failed_before_effect().cloned(),
                    old.channel_no_dispatch().cloned(),
                )
            }
            "queue_boundary" => {
                let old: BoundaryOperation = serde_json::from_value(document)?;
                (
                    old.receipt.sequence,
                    old.receipt.target_failed_before_effect,
                    old.channel_no_dispatch,
                )
            }
            _ => return Err(CompanionError::NotFound),
        };
        if sequence != intent.expected_origin_sequence {
            return Err(CompanionError::Conflict("operation_changed"));
        }
        let positive = positive
            .ok_or(CompanionError::Conflict("positive_no_dispatch_required"))?;
        let hold = hold.ok_or(CompanionError::Conflict(
            "domain_phase_evidence_unavailable",
        ))?;
        let ChannelIssueDispatchEvidence::NoDispatchProven { proof } =
            &hold.request.dispatch_evidence
        else {
            return Err(CompanionError::Conflict(
                "positive_no_dispatch_required",
            ));
        };
        if proof.operation_id != intent.origin_operation_id
            || proof.execution_id != positive.execution_id
            || proof.receiver_incarnation
                != row.try_get::<Uuid, _>("incarnation")?
            || proof.receiver_incarnation != positive.expected.incarnation
            || proof.control_epoch != positive.expected.control_epoch
            || proof.local_generation != positive.expected.local_generation
            || hold.request.device_id != receiver.client_device_id
            || selected_channel(&request.action)? != held_channel(&hold)?
        {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        if snapshot.context.is_some()
            || snapshot.state != RuntimeState::Idle
            || !snapshot
                .capabilities
                .contexts
                .contains(&selected_channel(&request.action)?.1)
            || snapshot.fence.incarnation == positive.expected.incarnation
                && (snapshot.fence.control_epoch
                    < positive.expected.control_epoch
                    || snapshot.fence.control_epoch
                        == positive.expected.control_epoch
                        && snapshot.fence.local_generation
                            <= positive.expected.local_generation)
        {
            return Err(CompanionError::Conflict(
                "fresh_empty_runtime_required",
            ));
        }
        let mut selection = ChannelRecoverySelection {
            intent: intent.clone(),
            hold,
            resume_command_id: Uuid::now_v7(),
            resume: None,
        };
        self.channel_recovery_preflight(
            &mut tx,
            corpus,
            receiver.incarnation,
            &selection,
        )
        .await?;
        Self::typed_queue_target(
            &mut tx,
            corpus,
            match &request.action {
                Action::PlaySelected { target, .. } => target,
                _ => unreachable!(),
            },
        )
        .await?;
        // Positive original no-dispatch permits releasing only this reservation.
        if kind == "command" {
            let mut old = Self::load_command(
                &mut tx,
                actor.owner_id,
                intent.origin_operation_id,
            )
            .await?;
            let before = old.operation.receipt().sequence;
            old.operation.invalidate(true).map_err(admission)?;
            if before != old.operation.receipt().sequence {
                Self::save_command(&mut tx, actor.owner_id, &old).await?;
            }
        }
        let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_one(&mut *tx).await?;
        if busy {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        if let Some(token) = selection
            .hold
            .retained
            .as_ref()
            .and_then(|r| r.continuation)
        {
            selection.resume = Some(ResumeRequest {
                command_id: selection.resume_command_id,
                destination_device_id: receiver.client_device_id,
                continuation: token,
            });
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
            .capture_channel_recovery(selection.clone())
            .map_err(admission)?;
        let payload = serde_json::to_value(request)?;
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
        sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'pending',$10,$11,1,$12,$13,$14,$15,$16)")
            .bind(actor.owner_id).bind(request.operation_id).bind(actor.auth_session_id).bind(receiver.auth_session_id).bind(receiver.incarnation).bind(grant.grant_id)
            .bind(payload).bind(&digest).bind(serde_json::to_value(&operation)?).bind(request.expires_at).bind(now+Duration::days(RETENTION_DAYS))
            .bind(corpus.server_id()).bind(controller.device).bind(controller.client).bind(receiver_authority.device).bind(receiver_authority.client).execute(&mut *tx).await?;
        if let Some(resume) = &selection.resume {
            Self::capture_connected_phase_with_origin(
                &mut tx,
                actor.owner_id,
                request.operation_id,
                &NegotiatedPhase {
                    request: resume.clone(),
                    negotiation: selection.hold.negotiation,
                },
                Some(intent.origin_operation_id),
            )
            .await?;
        } else {
            Self::capture_connected_phase_with_origin(
                &mut tx,
                actor.owner_id,
                request.operation_id,
                &NegotiatedPhase {
                    request: selection.hold.request.clone(),
                    negotiation: selection.hold.negotiation,
                },
                Some(intent.origin_operation_id),
            )
            .await?;
        }
        // Pin the exact origin before releasing any eligible expired history.
        // The new pending row is included in these post-prune capacity counts.
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let (count, active): (i64,i64) = sqlx::query_as("SELECT count(*),count(*) FILTER (WHERE execution IN ('pending','authorized','unknown')) FROM companion_connected_operations WHERE owner_id=$1")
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

    pub(super) async fn apply_connected_channel_recovery(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        operation: &mut ConnectedOperation,
    ) -> Result<PhaseOutcome> {
        let mut selection = operation.channel_recovery().cloned().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?;
        self.channel_recovery_preflight(
            tx,
            corpus,
            receiver.incarnation,
            &selection,
        )
        .await?;
        let id = operation.request().operation_id;
        let origin = Some(selection.intent.origin_operation_id);
        if selection.hold.retained.is_none() {
            let result = self
                .apply_connected_domain_phase(
                    tx,
                    corpus,
                    id,
                    &selection.hold.request,
                    origin,
                    selection.hold.negotiation,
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
                || receipt.issued.is_some()
                || receipt.observation_command_id.is_some()
                || receipt.continuation.is_none()
            {
                return Err(CompanionError::Conflict(
                    "domain_phase_fact_changed",
                ));
            }
            selection.hold.retained = Some(receipt);
        }
        let token = selection
            .hold
            .retained
            .as_ref()
            .and_then(|r| r.continuation)
            .ok_or(CompanionError::Conflict("domain_phase_fact_changed"))?;
        let resume = ResumeRequest {
            command_id: selection.resume_command_id,
            destination_device_id: receiver.client_device_id,
            continuation: token,
        };
        if selection.resume.as_ref().is_some_and(|old| old != &resume) {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        let result = self
            .apply_connected_domain_phase(
                tx,
                corpus,
                id,
                &resume,
                origin,
                selection.hold.negotiation,
            )
            .await?;
        selection.resume = Some(resume);
        operation
            .record_channel_recovery(selection)
            .map_err(admission)?;
        Ok(result)
    }
}
