//! Explicit playback of the exact accepted head from a genuinely idle receiver.
//! Future entries and the retained return remain in their original order.
use super::super::phases::{OrdinaryStartPhase, domain_failure};
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository, continuation::ContinuationRef,
    },
    domain::{
        companion::connected::QueuedEntryResumeSelection,
        watch::BeginOrdinaryViewingRequest,
    },
};
impl PostgresCompanionRepository {
    async fn queued_entry_preflight(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        selection: &QueuedEntryResumeSelection,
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
            || queue.snapshot().entries.first() != Some(&selection.entry)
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
            .lock_connected_sources_in_transaction(tx, corpus, &[], &refs)
            .await
            .map_err(domain_failure)?;
        Self::typed_queue_target(tx, corpus, &selection.entry.target).await?;
        Ok(())
    }
    pub async fn submit_connected_queued_entry_resume(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitQueuePlaybackResume,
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
                    .queued_entry_resume()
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
        let (queue, _) = Box::pin(self.queue_for_explicit_resume(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &intent,
            &[],
        ))
        .await?;
        if queue.snapshot().boundary_pending {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let entry = queue
            .snapshot()
            .entries
            .first()
            .cloned()
            .ok_or(CompanionError::Conflict("queue_empty"))?;
        if entry.target
            != (StartTarget::OrdinaryMedia {
                media_id,
                intent: start_intent,
            })
        {
            return Err(CompanionError::Conflict("queue_head_changed"));
        }
        // The head is an already accepted enqueue, possibly moved by a transfer.
        // Its origin binds account/server and exact target, not the old receiver.
        let origin: Option<(String, Option<Uuid>, Value, Value)> = sqlx::query_as("SELECT kind,origin_server_id,request,document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 FOR UPDATE")
            .bind(actor.owner_id).bind(entry.operation_id).fetch_optional(&mut *tx).await?;
        let Some((kind, server, original, document)) = origin else {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        };
        let original: SubmitCommand = serde_json::from_value(original)?;
        let accepted: ConnectedOperation = serde_json::from_value(document)?;
        if kind != "command"
            || server != Some(corpus.server_id())
            || accepted.request() != &original
            || accepted.receipt().execution != Execution::Observed
            || !matches!(&original.action, Action::PlaySelected { target, placement: Placement::Next } if target == &entry.target)
        {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        }
        let selection = QueuedEntryResumeSelection {
            intent: intent.clone(),
            entry,
            retained_token_id: queue.retained_token_id(),
            queue_revision: Some(queue.snapshot().revision),
            start: BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id,
                intent: start_intent,
                resume_viewing_id: None,
            },
        };
        self.queued_entry_preflight(&mut tx, corpus, &receiver, &selection)
            .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        Self::idle_selected_authority(
            &mut tx,
            actor,
            corpus,
            &receiver,
            &snapshot,
            &request.action,
        )
        .await?;
        let active: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companion_connected_operations WHERE owner_id=$1 AND kind='command' AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(actor.owner_id).fetch_all(&mut *tx).await?;
        for id in active {
            let mut old =
                Self::load_command(&mut tx, actor.owner_id, id).await?;
            self.refresh_command(&mut tx, actor, &mut old).await?;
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
            .capture_queued_entry_resume(selection.clone())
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
            Some(selection.entry.operation_id),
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
    pub(super) async fn authorize_connected_queued_entry(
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
        let selection = stored.operation.queued_entry_resume().cloned().ok_or(
            CompanionError::Conflict("domain_phase_evidence_unavailable"),
        )?;
        if latest.context.is_some()
            || latest.fence != stored.operation.request().expected.fence
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        self.queued_entry_preflight(tx, corpus, receiver, &selection)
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
            Some(selection.entry.operation_id),
        )
        .await?
        .ok_or(CompanionError::Conflict("domain_phase_reconcile_required"))?;
        let mut queue = Self::load_connected_queue(
            tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        queue
            .explicitly_started_head(
                selection
                    .queue_revision
                    .unwrap_or(selection.intent.expected_queue_revision),
                &selection.entry,
            )
            .map_err(admission)?;
        Self::save_connected_queue(
            tx,
            actor.owner_id,
            receiver.incarnation,
            selection
                .queue_revision
                .unwrap_or(selection.intent.expected_queue_revision),
            &queue,
        )
        .await?;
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
