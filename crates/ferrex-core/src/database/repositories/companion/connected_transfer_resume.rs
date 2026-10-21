//! Fresh explicit Resume of a positively unused transferred destination. The
//! original transfer/ownership and all historical observations remain factual.
use super::super::phases::{
    PhaseOutcome, domain::NegotiatedPhase, domain_failure,
};
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ChannelIssueDispatchEvidence, ContinuationRef, DomainContext,
            ResumeRequest,
        },
    },
    domain::companion::connected::TransferRecoverySelection,
};

impl PostgresCompanionRepository {
    pub(super) async fn preflight_transfer_recovery(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        selection: &TransferRecoverySelection,
    ) -> Result<()> {
        let queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            receiver.incarnation,
        )
        .await?;
        if queue.snapshot().revision != selection.queue_revision
            || queue.snapshot().boundary_pending
            || queue.retained_token_id() != selection.retained_token_id
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let mut refs = vec![selection.request.continuation];
        refs.extend(
            selection
                .retained_token_id
                .map(|token_id| ContinuationRef { token_id }),
        );
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &selection.source_channels,
                &refs,
            )
            .await
            .map_err(domain_failure)?;
        Self::typed_queue_target(
            tx,
            corpus,
            &action_target(&selection.intent.command.action)?,
        )
        .await?;
        if selection.held_ordinary_viewing.is_none() {
            let actual = PostgresChannelRepository::new(self.pool.clone())
                .connected_return_target_in_transaction(
                    tx,
                    corpus,
                    receiver.client_device_id,
                    selection.request.continuation,
                )
                .await
                .map_err(domain_failure)?;
            let expected = match action_target(&selection.intent.command.action)? {
                StartTarget::FiniteChannel { channel_id } => crate::database::repositories::channels::continuation::StartChannelTarget::Finite { channel_id },
                StartTarget::PersonalChannel { channel_id } => crate::database::repositories::channels::continuation::StartChannelTarget::Personal { channel_id },
                _ => return Err(CompanionError::Conflict("unsupported_context")),
            };
            if actual != expected {
                return Err(CompanionError::Conflict(
                    "retained_return_target_changed",
                ));
            }
        }
        Ok(())
    }

    pub async fn submit_connected_transfer_recovery(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitTransferRecovery,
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
                    .is_none_or(|s| s.intent != intent || s.command_origin)
            {
                return Err(CompanionError::Conflict("operation_id_reused"));
            }
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            self.refresh_command(&mut tx, actor, &mut stored).await?;
            let receipt = stored.operation.receipt().clone();
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        let target = action_target(&request.action)?;
        let supported = match target {
            StartTarget::OrdinaryMedia { .. } => self.connected_idle_starts,
            _ => self.connected_channel_starts,
        };
        if !self.connected_transfers_enabled || !supported {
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
        let evidence = Box::pin(self.connected_transfer_recovery_evidence(
            &mut tx,
            actor,
            corpus,
            &receiver,
            intent.origin_operation_id,
            intent.expected_origin_sequence,
        ))
        .await?;
        if target != evidence.target {
            return Err(CompanionError::Conflict("original_target_changed"));
        }
        let source_channels = match target {
            StartTarget::FiniteChannel { channel_id }
            | StartTarget::PersonalChannel { channel_id } => vec![channel_id],
            _ => vec![],
        };
        let held_ordinary_viewing = match &evidence.hold.request.expected {
            DomainContext::Ordinary { binding, .. } => Some(binding.viewing_id),
            _ => None,
        };
        let queue = Box::pin(self.carry_retired_queue_for_recovery(
            &mut tx,
            actor,
            corpus,
            &receiver,
            evidence.incarnation,
            intent.retired_queue_revision,
            intent.expected_queue_revision,
            &source_channels,
        ))
        .await?;
        let selection = TransferRecoverySelection {
            intent: intent.clone(),
            request: ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: receiver.client_device_id,
                continuation: evidence.hold.retained.continuation.ok_or(
                    CompanionError::Conflict(
                        "domain_phase_evidence_unavailable",
                    ),
                )?,
            },
            negotiation: evidence.hold.negotiation,
            origin_operation_id: evidence.destination_operation_id,
            queue_revision: queue.snapshot().revision,
            retained_token_id: queue.retained_token_id(),
            source_channels,
            held_ordinary_viewing,
            command_origin: false,
        };
        self.preflight_transfer_recovery(
            &mut tx, corpus, &receiver, &selection,
        )
        .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        let ChannelIssueDispatchEvidence::NoDispatchProven { proof } =
            &evidence.hold.request.dispatch_evidence
        else {
            return Err(CompanionError::Conflict(
                "positive_no_dispatch_required",
            ));
        };
        if snapshot.fence.incarnation == proof.receiver_incarnation
            && (snapshot.fence.control_epoch < proof.control_epoch
                || snapshot.fence.control_epoch == proof.control_epoch
                    && snapshot.fence.local_generation
                        <= proof.local_generation)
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

    pub(super) async fn apply_connected_transfer_recovery(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        operation: &ConnectedOperation,
        runtime: &ReceiverSnapshot,
    ) -> Result<PhaseOutcome> {
        let selection =
            operation
                .transfer_recovery()
                .ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?;
        if !selection.command_origin && !self.connected_transfers_enabled {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let supported = match action_target(&operation.request().action)? {
            StartTarget::OrdinaryMedia { .. } => self.connected_idle_starts,
            _ => {
                self.connected_channel_starts
                    && (!selection.command_origin
                        || self.connected_channel_next)
            }
        };
        if !supported {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        self.preflight_transfer_recovery(tx, corpus, receiver, selection)
            .await?;
        Self::idle_selected_resume_authority(
            tx,
            actor,
            corpus,
            receiver,
            runtime,
            &operation.request().action,
            selection.held_ordinary_viewing,
        )
        .await?;
        if selection.command_origin {
            Self::claim_playback_recovery_origin(
                tx,
                actor.owner_id,
                selection.origin_operation_id,
                operation.request().operation_id,
            )
            .await?;
        } else {
            Self::claim_transfer_recovery_origin(
                tx,
                actor.owner_id,
                selection.intent.origin_operation_id,
                selection.origin_operation_id,
                operation.request().operation_id,
            )
            .await?;
        }
        let result = self
            .apply_connected_domain_phase(
                tx,
                corpus,
                operation.request().operation_id,
                &selection.request,
                Some(selection.origin_operation_id),
                selection.negotiation,
            )
            .await?;
        if let PhaseOutcome::Applied {
            prepared: Some(prepared),
            ..
        } = &result
        {
            let queue =
                Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                    .await?;
            Self::establish_explicit_recovery_session(
                tx,
                actor.owner_id,
                receiver,
                &prepared.context(),
                queue.snapshot().revision,
            )
            .await?;
        }
        Ok(result)
    }

    pub(super) async fn authorize_connected_transfer_recovery(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        stored: &mut StoredCommand,
        runtime: &ReceiverSnapshot,
        latest: &ReceiverSnapshot,
        expires: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if stored.operation.receipt().execution_id.is_some() {
            return Err(CompanionError::Conflict(
                "execution_already_authorized",
            ));
        }
        if stored.operation.receipt().execution != Execution::Pending {
            return Err(CompanionError::Conflict("operation_not_pending"));
        }
        if latest.context.is_some()
            || latest.fence != stored.operation.request().expected.fence
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        if !matches!(
            action_target(&stored.operation.request().action)?,
            StartTarget::OrdinaryMedia { .. }
        ) {
            return Err(CompanionError::Conflict("unsupported_context"));
        }
        let PhaseOutcome::Applied {
            prepared: Some(prepared),
            ..
        } = self
            .apply_connected_transfer_recovery(
                tx,
                actor,
                corpus,
                receiver,
                &stored.operation,
                runtime,
            )
            .await?
        else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        stored
            .operation
            .authorize_idle_start(
                Uuid::now_v7(),
                runtime,
                &self.control_support(),
                prepared,
                Self::now(tx).await?,
                expires,
            )
            .map_err(admission)
    }
}
pub(super) fn action_target(action: &Action) -> Result<StartTarget> {
    match action {
        Action::PlaySelected {
            target,
            placement: Placement::Now,
        } => Ok(target.clone()),
        _ => Err(CompanionError::Conflict("unsupported_action")),
    }
}
