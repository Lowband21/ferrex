//! Explicit resume of an eligible retained return is fresh intent. It never
//! resubmits an accepted EOF or adopts a historical prepared ticket.
use super::super::phases::{
    PhaseOutcome, domain::NegotiatedPhase, domain_failure,
};
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ContinuationRef, DomainOutcome, ResumeRequest, StartChannelTarget,
        },
    },
    domain::companion::connected::{
        QueueReturnResumeSelection, queue::RetainedContinuation,
    },
};
fn channel(action: &Action) -> Result<(Uuid, ContextKind)> {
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
impl PostgresCompanionRepository {
    async fn verify_queue_return_target(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        action: &Action,
        reference: ContinuationRef,
    ) -> Result<()> {
        let (channel_id, kind) = channel(action)?;
        let expected = match kind {
            ContextKind::FiniteChannel => {
                StartChannelTarget::Finite { channel_id }
            }
            ContextKind::PersonalChannel => {
                StartChannelTarget::Personal { channel_id }
            }
            _ => return Err(CompanionError::Conflict("unsupported_context")),
        };
        // Access to both sources does not prove identity. The owner resolves the
        // opaque ref under current authority; bind kind AND ID even with no load.
        let actual = PostgresChannelRepository::new(self.pool.clone())
            .connected_return_target_in_transaction(
                tx,
                corpus,
                receiver.client_device_id,
                reference,
            )
            .await
            .map_err(domain_failure)?;
        if actual != expected {
            return Err(CompanionError::Conflict(
                "retained_return_target_changed",
            ));
        }
        Ok(())
    }
    pub async fn read_connected_queue_return_target(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        grant_id: Uuid,
        query: ReadQueueReturnTarget,
    ) -> Result<Option<QueueReturnTargetFacts>> {
        let mut tx = self.connected_command_tx(actor).await?;
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let grant = self.connected_grant_on(&mut tx, actor, grant_id).await?;
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        let authority =
            Self::authority(&mut tx, actor.owner_id, receiver.auth_session_id)
                .await?;
        if authority.device != receiver.device_session_id
            || authority.client != receiver.client_device_id
        {
            return Err(CompanionError::NotFound);
        }
        let destination = Self::queue_preflight(
            &mut tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        let (source, retired_queue) =
            if let Some(origin) = query.origin_operation_id {
                let (source, _) = Box::pin(self.retired_waiting_queue(
                    &mut tx, actor, corpus, &receiver, origin,
                ))
                .await?;
                let retained = RetiredWaitingQueue {
                    origin_operation_id: origin,
                    expected_queue_revision: source.snapshot().revision,
                };
                (source, Some(retained))
            } else {
                (destination.clone(), None)
            };
        let Some(token_id) = source.retained_token_id() else {
            Self::finish(tx, actor).await?;
            return Ok(None);
        };
        // Preflight current + old retained sources together before the owner's
        // identity lookup takes any watch locks. No queue/token state is repaired.
        let snapshot: Option<Value> = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_optional(&mut *tx).await?;
        let current: Option<ReceiverSnapshot> =
            snapshot.map(serde_json::from_value).transpose()?;
        let channels = match current
            .as_ref()
            .and_then(|snapshot| snapshot.context.as_ref())
        {
            Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
                vec![ticket.channel_id]
            }
            Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
                vec![ticket.ticket.channel_id]
            }
            _ => vec![],
        };
        let refs: Vec<_> =
            [source.retained_token_id(), destination.retained_token_id()]
                .into_iter()
                .flatten()
                .map(|token_id| ContinuationRef { token_id })
                .collect();
        let channels_repo = PostgresChannelRepository::new(self.pool.clone());
        channels_repo
            .lock_connected_sources_in_transaction(
                &mut tx, corpus, &channels, &refs,
            )
            .await
            .map_err(domain_failure)?;
        let actual = channels_repo
            .connected_return_target_in_transaction(
                &mut tx,
                corpus,
                receiver.client_device_id,
                ContinuationRef { token_id },
            )
            .await
            .map_err(domain_failure)?;
        let (target, kind) = match actual {
            StartChannelTarget::Finite { channel_id } => (
                StartTarget::FiniteChannel { channel_id },
                ContextKind::FiniteChannel,
            ),
            StartChannelTarget::Personal { channel_id } => (
                StartTarget::PersonalChannel { channel_id },
                ContextKind::PersonalChannel,
            ),
        };
        if source.snapshot().continuation != Some(kind) {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        }
        let facts = QueueReturnTargetFacts {
            version: crate::domain::companion::connected::VERSION,
            queue_revision: destination.snapshot().revision,
            target,
            retired_queue,
        };
        Self::finish(tx, actor).await?;
        Ok(Some(facts))
    }
    pub async fn submit_connected_queue_return_resume(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitQueueReturnResume,
    ) -> Result<CommandReceipt> {
        if matches!(
            intent.command.action,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia { .. },
                placement: Placement::Now
            }
        ) {
            return Box::pin(
                self.submit_connected_queued_entry_resume(
                    actor, corpus, intent,
                ),
            )
            .await;
        }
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
                    .queue_return_resume()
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
        if !self.connected_queue_enabled || !self.connected_channel_starts {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        crate::domain::companion::connected::boundary::fresh_id(
            request.operation_id,
            request.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        let (channel, kind) = channel(&request.action)?;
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
        let (queue, origin_incarnation) =
            Box::pin(self.queue_for_explicit_resume(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &intent,
                &[channel],
            ))
            .await?;
        if queue.snapshot().boundary_pending
            || !queue.snapshot().entries.is_empty()
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        if queue.snapshot().continuation != Some(kind) {
            return Err(CompanionError::Conflict("continuation_unavailable"));
        }
        let token = ContinuationRef {
            token_id: queue
                .retained_token_id()
                .ok_or(CompanionError::Conflict("continuation_unavailable"))?,
        };
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                &mut tx,
                corpus,
                &[channel],
                &[token],
            )
            .await
            .map_err(domain_failure)?;
        self.verify_queue_return_target(
            &mut tx,
            corpus,
            &receiver,
            &request.action,
            token,
        )
        .await?;
        let origins: Vec<Uuid> = sqlx::query_scalar("SELECT a.operation_id FROM companion_connected_domain_attempts a JOIN companion_connected_operations o ON o.owner_id=a.owner_id AND o.id=a.operation_id WHERE a.owner_id=$1 AND a.output_token_id=$2 AND a.first_fact IS NOT NULL AND o.incarnation=$3 AND o.origin_server_id=$4 AND o.receiver_device_session_id=$5 AND o.receiver_client_device_id=$6 ORDER BY a.operation_id LIMIT 2")
            .bind(actor.owner_id).bind(token.token_id).bind(origin_incarnation).bind(corpus.server_id()).bind(receiver.device_session_id).bind(receiver.client_device_id).fetch_all(&mut *tx).await?;
        let [origin] = origins.as_slice() else {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        };
        if *origin == request.operation_id {
            return Err(CompanionError::Conflict("operation_id_reused"));
        }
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
        let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_one(&mut *tx).await?;
        if busy {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let (count,active): (i64,i64) = sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE execution IN ('pending','authorized','unknown')) FROM companion_connected_operations WHERE owner_id=$1")
            .bind(actor.owner_id).fetch_one(&mut *tx).await?;
        if count >= MAX_OPERATIONS || active >= MAX_ACTIVE {
            return Err(CompanionError::Capacity);
        }
        let negotiation = ChannelNegotiation {
            collection_source_version: Some(1),
            personal_channels_version: Some(1),
        };
        let selection = QueueReturnResumeSelection {
            intent: intent.clone(),
            request: ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: receiver.client_device_id,
                continuation: token,
            },
            negotiation,
            origin_operation_id: *origin,
            queue_revision: Some(queue.snapshot().revision),
        };
        let now = Self::now(&mut tx).await?;
        let mut operation = ConnectedOperation::accept(
            request.clone(),
            &snapshot,
            &self.control_support(),
            now,
        )
        .map_err(admission)?;
        operation
            .capture_queue_return_resume(selection.clone())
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
                negotiation,
            },
            Some(*origin),
        )
        .await?;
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
    pub(super) async fn apply_connected_queue_return_resume(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        operation: &ConnectedOperation,
    ) -> Result<PhaseOutcome> {
        let selection =
            operation
                .queue_return_resume()
                .ok_or(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ))?;
        let (channel, kind) = channel(&selection.intent.command.action)?;
        let mut queue = Self::load_connected_queue(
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
            || !queue.snapshot().entries.is_empty()
            || queue.retained_token_id()
                != Some(selection.request.continuation.token_id)
            || queue.snapshot().continuation != Some(kind)
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &[channel],
                &[selection.request.continuation],
            )
            .await
            .map_err(domain_failure)?;
        self.verify_queue_return_target(
            tx,
            corpus,
            receiver,
            &selection.intent.command.action,
            selection.request.continuation,
        )
        .await?;
        let snapshot =
            Self::snapshot_on(tx, corpus.account_id(), receiver.incarnation)
                .await?;
        Self::idle_selected_authority(
            tx,
            CompanionActor {
                owner_id: corpus.account_id(),
                auth_session_id: receiver.auth_session_id,
            },
            corpus,
            receiver,
            &snapshot,
            &selection.intent.command.action,
        )
        .await?;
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
        let PhaseOutcome::Applied { receipt, prepared } = &result else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        if !matches!(
            (receipt.outcome, prepared),
            (DomainOutcome::Prepared, Some(_))
                | (
                    DomainOutcome::Waiting
                        | DomainOutcome::Exhausted
                        | DomainOutcome::NeedsAttention,
                    None
                )
        ) {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let before = queue.snapshot().revision;
        queue
            .explicitly_resumed_return(
                before,
                selection.request.continuation.token_id,
                receipt.continuation.map(|c| RetainedContinuation {
                    token_id: c.token_id,
                    context: kind,
                }),
            )
            .map_err(admission)?;
        Self::save_connected_queue(
            tx,
            corpus.account_id(),
            receiver.incarnation,
            before,
            &queue,
        )
        .await?;
        Ok(result)
    }
}
