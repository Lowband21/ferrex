//! An unused queued one-off gets a new ordinary issuance. Its accepted EOF and
//! retained channel return are not replayed, cancelled, superseded or recreated.
use super::super::phases::{OrdinaryStartPhase, domain_failure};
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository, continuation::ContinuationRef,
    },
    domain::{
        companion::connected::{
            QueuedPlaybackRecoverySelection, boundary::BoundaryOperation,
        },
        watch::BeginOrdinaryViewingRequest,
    },
};
fn channels(context: Option<&PlaybackContext>) -> Vec<Uuid> {
    match context {
        Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
            vec![ticket.channel_id]
        }
        Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
            vec![ticket.ticket.channel_id]
        }
        _ => vec![],
    }
}
impl PostgresCompanionRepository {
    async fn queued_recovery_origin_available(
        tx: &mut Tx<'_>,
        owner: Uuid,
        origin: Uuid,
    ) -> Result<()> {
        let consumed: bool = sqlx::query_scalar("SELECT o.document->>'queued_recovery_successor' IS NOT NULL OR EXISTS(SELECT 1 FROM companion_connected_domain_attempts a JOIN companion_connected_operations child ON child.owner_id=a.owner_id AND child.id=a.operation_id WHERE a.owner_id=o.owner_id AND a.origin_operation_id=o.id AND a.phase='start' AND a.first_fact IS NOT NULL AND child.kind='command' AND child.document#>>'{queued_playback_recovery,intent,origin_operation_id}'=o.id::text) FROM companion_connected_operations o WHERE o.owner_id=$1 AND o.id=$2 FOR UPDATE OF o")
            .bind(owner).bind(origin).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        if consumed {
            return Err(CompanionError::Conflict(
                "queued_recovery_origin_consumed",
            ));
        }
        Ok(())
    }
    async fn claim_queued_recovery_origin(
        tx: &mut Tx<'_>,
        owner: Uuid,
        origin: Uuid,
        successor: Uuid,
    ) -> Result<()> {
        Self::queued_recovery_origin_available(tx, owner, origin).await?;
        // The first actual Begin/permit and this private origin tombstone commit
        // together. It survives successor pruning without rewriting old facts.
        sqlx::query("UPDATE companion_connected_operations SET document=jsonb_set(document,'{queued_recovery_successor}',to_jsonb($3::uuid)) WHERE owner_id=$1 AND id=$2")
            .bind(owner).bind(origin).bind(successor).execute(&mut **tx).await?;
        Ok(())
    }
    pub(in super::super) async fn retain_queued_recovery_consumption(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<()> {
        // Older issued successors may predate the private marker. Seal that
        // evidence before pruning any first fact that currently proves it.
        sqlx::query("UPDATE companion_connected_operations origin SET document=jsonb_set(origin.document,'{queued_recovery_successor}',to_jsonb(issued.successor)) FROM (SELECT DISTINCT ON(a.owner_id,a.origin_operation_id) a.owner_id,a.origin_operation_id,a.operation_id AS successor FROM companion_connected_domain_attempts a JOIN companion_connected_operations child ON child.owner_id=a.owner_id AND child.id=a.operation_id WHERE a.owner_id=$1 AND a.origin_operation_id IS NOT NULL AND a.phase='start' AND a.first_fact IS NOT NULL AND child.kind='command' AND child.document#>>'{queued_playback_recovery,intent,origin_operation_id}'=a.origin_operation_id::text ORDER BY a.owner_id,a.origin_operation_id,a.operation_id) issued WHERE origin.owner_id=issued.owner_id AND origin.id=issued.origin_operation_id AND origin.kind IN ('command','queue_boundary') AND origin.document->>'queued_recovery_successor' IS NULL")
            .bind(owner).execute(&mut **tx).await?;
        Ok(())
    }
    async fn queued_recovery_preflight(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        selection: &QueuedPlaybackRecoverySelection,
    ) -> Result<()> {
        let queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            receiver.incarnation,
        )
        .await?;
        if queue.snapshot().revision
            != selection
                .queue_revision
                .unwrap_or(selection.intent.expected_queue_revision)
            || queue.snapshot().boundary_pending
            || queue.retained_token_id() != selection.retained_token_id
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let refs: Vec<_> = selection
            .retained_token_id
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &selection.source_channels,
                &refs,
            )
            .await
            .map_err(domain_failure)?;
        Self::typed_queue_target(tx, corpus, &selection.original_entry.target)
            .await?;
        Ok(())
    }
    pub async fn submit_connected_queued_playback_recovery(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitQueuedPlaybackRecovery,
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
                    .queued_playback_recovery()
                    .is_none_or(|s| s.intent != intent)
            {
                return Err(CompanionError::Conflict("operation_id_reused"));
            }
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            self.refresh_command(&mut tx, actor, &mut stored).await?;
            let receipt = stored.operation.receipt().clone();
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        if !self.connected_queue_enabled || !self.connected_idle_starts {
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
        let origin_incarnation: Uuid = row.try_get("incarnation")?;
        let kind: String = row.try_get("kind")?;
        let document: Value = row.try_get("document")?;
        let (sequence, entry, source_channels, proof, cancellation) = match kind
            .as_str()
        {
            "queue_boundary" => {
                let old: BoundaryOperation = serde_json::from_value(document)?;
                if !old.receipt.eof_accepted {
                    return Err(CompanionError::Conflict(
                        "accepted_eof_required",
                    ));
                }
                let QueueBoundaryChoice::StartEntry { entry } =
                    old.receipt.choice
                else {
                    return Err(CompanionError::Conflict(
                        "unsupported_context",
                    ));
                };
                (
                    old.receipt.sequence,
                    entry,
                    channels(old.request.snapshot.context.as_ref()),
                    old.receipt.target_failed_before_effect,
                    old.start_cancellation,
                )
            }
            "command" => {
                let old: ConnectedOperation = serde_json::from_value(document)?;
                let (entry, source_channels) =
                    if let Some(saved) = old.queued_playback_recovery() {
                        (
                            saved.original_entry.clone(),
                            saved.source_channels.clone(),
                        )
                    } else if let Some(saved) = old.queued_entry_resume() {
                        (saved.entry.clone(), Vec::new())
                    } else {
                        return Err(CompanionError::Conflict(
                            "unsupported_context",
                        ));
                    };
                let proof = if old.receipt().execution
                    == Execution::FailedBeforeEffect
                {
                    old.receipt().execution_id.map(|execution_id| {
                        ReplacementTargetBeforeEffect {
                            execution_id,
                            expected: old.current_fence().clone(),
                        }
                    })
                } else {
                    old.target_failed_before_effect().cloned()
                };
                (
                    old.receipt().sequence,
                    entry,
                    source_channels,
                    proof,
                    old.start_cancellation().cloned(),
                )
            }
            _ => return Err(CompanionError::NotFound),
        };
        if sequence != intent.expected_origin_sequence {
            return Err(CompanionError::Conflict("operation_changed"));
        }
        let proof = proof
            .ok_or(CompanionError::Conflict("positive_no_dispatch_required"))?;
        let _cancellation = cancellation
            .filter(|c| {
                c.execution_id == proof.execution_id && c.receipt.is_some()
            })
            .ok_or(CompanionError::Conflict("ordinary_cleanup_required"))?;
        Self::queued_recovery_origin_available(
            &mut tx,
            actor.owner_id,
            intent.origin_operation_id,
        )
        .await?;
        let Action::PlaySelected {
            target:
                StartTarget::OrdinaryMedia {
                    media_id,
                    intent: start_intent,
                },
            placement: Placement::Now,
        } = request.action
        else {
            return Err(CompanionError::Conflict("unsupported_action"));
        };
        if entry.target
            != (StartTarget::OrdinaryMedia {
                media_id,
                intent: start_intent,
            })
        {
            return Err(CompanionError::Conflict("original_target_changed"));
        }
        let queue = self
            .carry_retired_queue_for_recovery(
                &mut tx,
                actor,
                corpus,
                &receiver,
                origin_incarnation,
                intent.retired_queue_revision,
                intent.expected_queue_revision,
                &source_channels,
            )
            .await?;
        let selection = QueuedPlaybackRecoverySelection {
            intent: intent.clone(),
            original_entry: entry,
            source_channels,
            retained_token_id: queue.retained_token_id(),
            queue_revision: Some(queue.snapshot().revision),
            start: BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id,
                intent: start_intent,
                resume_viewing_id: None,
            },
        };
        self.queued_recovery_preflight(&mut tx, corpus, &receiver, &selection)
            .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        if snapshot.fence.incarnation == proof.expected.incarnation
            && (snapshot.fence.control_epoch < proof.expected.control_epoch
                || snapshot.fence.control_epoch == proof.expected.control_epoch
                    && snapshot.fence.local_generation
                        <= proof.expected.local_generation)
        {
            return Err(CompanionError::Conflict(
                "fresh_empty_runtime_required",
            ));
        }
        Self::idle_selected_authority(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &snapshot,
            &request.action,
        )
        .await?;
        // Only the actual saved positive cleanup admits this new intent.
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
        let busy: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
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
            .capture_queued_playback_recovery(selection.clone())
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
            &OrdinaryStartPhase {
                device_id: receiver.client_device_id,
                request: selection.start,
            },
            Some(intent.origin_operation_id),
        )
        .await?;
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let (count,active):(i64,i64)=sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE execution IN ('pending','authorized','unknown')) FROM companion_connected_operations WHERE owner_id=$1")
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
    pub(super) async fn authorize_connected_queued_recovery(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        stored: &mut StoredCommand,
        runtime: &ReceiverSnapshot,
        latest: &ReceiverSnapshot,
        authority_expires: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if !self.connected_queue_enabled || !self.connected_idle_starts {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        if stored.operation.receipt().execution_id.is_some() {
            return Err(CompanionError::Conflict(
                "execution_already_authorized",
            ));
        }
        if stored.operation.receipt().execution != Execution::Pending {
            return Err(CompanionError::Conflict("operation_not_pending"));
        }
        let selection =
            stored.operation.queued_playback_recovery().cloned().ok_or(
                CompanionError::Conflict("domain_phase_evidence_unavailable"),
            )?;
        if latest.context.is_some()
            || latest.fence != stored.operation.request().expected.fence
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        Self::claim_queued_recovery_origin(
            tx,
            actor.owner_id,
            selection.intent.origin_operation_id,
            stored.operation.request().operation_id,
        )
        .await?;
        self.queued_recovery_preflight(tx, corpus, receiver, &selection)
            .await?;
        Self::idle_selected_authority(
            tx,
            actor,
            corpus,
            receiver,
            runtime,
            &stored.operation.request().action,
        )
        .await?;
        let prepared = Self::apply_connected_ordinary_start_with_origin(
            tx,
            corpus,
            stored.operation.request().operation_id,
            &OrdinaryStartPhase {
                device_id: receiver.client_device_id,
                request: selection.start,
            },
            Some(selection.intent.origin_operation_id),
        )
        .await?
        .ok_or(CompanionError::Conflict("domain_phase_reconcile_required"))?;
        stored
            .operation
            .authorize_idle_start(
                Uuid::now_v7(),
                runtime,
                &self.control_support(),
                prepared,
                Self::now(tx).await?,
                authority_expires,
            )
            .map_err(admission)
    }
}
