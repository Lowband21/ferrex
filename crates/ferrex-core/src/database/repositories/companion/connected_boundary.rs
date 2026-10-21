//! Single receiver EOF owner. Selection precedes normal completion; retained
//! Finish and later Start/Resume use the original caller-owned transactions.
use super::phases::{OrdinaryStartPhase, PhaseOutcome, domain_failure};
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::{
        channels::{
            PostgresChannelRepository,
            continuation::{
                ContinuationRef, DomainContext, DomainOutcome, FinishRequest,
                ProgressIdentity, ResumeRequest,
            },
        },
        watch_status::ledger,
    },
    domain::{
        companion::connected::{
            boundary::BoundaryOperation,
            queue::{
                BoundaryChoice, ConnectedQueue, EofBoundary,
                RetainedContinuation,
            },
        },
        content_access::AuthorizedCorpus,
        watch::BeginOrdinaryViewingRequest,
    },
};
use sha2::{Digest, Sha256};

struct StoredBoundary {
    receiver: Uuid,
    incarnation: Uuid,
    operation: BoundaryOperation,
}
#[path = "connected_boundary_failure.rs"]
mod failure;
fn negotiation() -> ChannelNegotiation {
    ChannelNegotiation {
        collection_source_version: Some(1),
        personal_channels_version: Some(1),
    }
}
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
fn execution(operation: &BoundaryOperation) -> &'static str {
    match operation.receipt.state {
        QueueBoundaryState::Selected => "pending",
        QueueBoundaryState::LoadAuthorized => "authorized",
        QueueBoundaryState::LoadUnknown => "unknown",
        QueueBoundaryState::LoadFailedBeforeEffect => "failed_before_effect",
        QueueBoundaryState::Superseded => "superseded",
        _ => "observed",
    }
}
impl PostgresCompanionRepository {
    async fn boundary_content(
        tx: &mut Tx<'_>,
        owner: Uuid,
        operation: &BoundaryOperation,
    ) -> Result<()> {
        let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, owner).await.map_err(super::commands::domain_error)?;
        let target = match &operation.receipt.observed {
            Some(ObservedEffect::Started { context, .. }) => {
                StartTarget::OrdinaryMedia {
                    media_id: context.media_id(),
                    intent:
                        crate::domain::watch::OrdinaryViewingStartIntent::Resume,
                }
            }
            _ => match &operation.receipt.choice {
                QueueBoundaryChoice::StartEntry { entry } => {
                    entry.target.clone()
                }
                _ => StartTarget::OrdinaryMedia {
                    media_id: operation
                        .request
                        .snapshot
                        .context
                        .as_ref()
                        .ok_or(CompanionError::Conflict("unsupported_context"))?
                        .media_id(),
                    intent:
                        crate::domain::watch::OrdinaryViewingStartIntent::Resume,
                },
            },
        };
        Self::typed_queue_target(tx, &corpus, &target).await?;
        Ok(())
    }
    pub async fn prepare_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: PrepareQueueBoundary,
    ) -> Result<QueueBoundaryReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_boundary(&mut tx, actor.owner_id, id).await?;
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
            .prepare_replay(&request)
            .map_err(admission)?
        {
            Self::boundary_content(&mut tx, actor.owner_id, &stored.operation)
                .await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(QueueBoundaryReply::Facts { receipt });
        }
        if !self.connected_queue_enabled {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let authority =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        if latest.fence != stored.operation.request.snapshot.fence {
            return Err(CompanionError::Conflict("context_changed"));
        }
        request.runtime.admit_after(&latest).map_err(admission)?;
        let preview =
            Self::queue_preflight(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        let tokens: Vec<_> = preview
            .retained_token_id()
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        let repository = PostgresChannelRepository::new(self.pool.clone());
        repository
            .lock_connected_sources_in_transaction(
                &mut tx,
                corpus,
                &channels(stored.operation.request.snapshot.context.as_ref()),
                &tokens,
            )
            .await
            .map_err(domain_failure)?;
        let mut queue = Self::load_connected_queue(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
        )
        .await?;
        if queue != preview || queue.boundary_operation_id() != Some(id) {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let before = queue.snapshot().revision;
        let (prepared, terminal) = match &stored.operation.receipt.choice {
            QueueBoundaryChoice::StartEntry { entry } => {
                let StartTarget::OrdinaryMedia { media_id, intent } =
                    Self::typed_queue_target(&mut tx, corpus, &entry.target)
                        .await?
                else {
                    return Err(CompanionError::Conflict("unsupported_action"));
                };
                let prepared =
                    Self::apply_connected_ordinary_start_with_origin(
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
                        Some(entry.operation_id),
                    )
                    .await?
                    .ok_or(CompanionError::Conflict(
                        "domain_phase_reconcile_required",
                    ))?;
                queue.started_entry(id, entry.entry_id).map_err(admission)?;
                (Some(prepared), None)
            }
            QueueBoundaryChoice::ResumeContinuation { context } => {
                let token_id = queue.retained_token_id().ok_or(
                    CompanionError::Conflict("continuation_unavailable"),
                )?;
                let outcome = self
                    .apply_connected_domain_phase(
                        &mut tx,
                        corpus,
                        id,
                        &ResumeRequest {
                            command_id: Uuid::now_v7(),
                            destination_device_id: receiver.client_device_id,
                            continuation: ContinuationRef { token_id },
                        },
                        None,
                        negotiation(),
                    )
                    .await?;
                let PhaseOutcome::Applied { receipt, prepared } = outcome
                else {
                    return Err(CompanionError::Conflict(
                        "domain_phase_reconcile_required",
                    ));
                };
                let replacement =
                    receipt.continuation.map(|c| RetainedContinuation {
                        token_id: c.token_id,
                        context: *context,
                    });
                let terminal = if prepared.is_some() {
                    None
                } else {
                    Some(match receipt.outcome {
                        DomainOutcome::Waiting => QueueBoundaryState::Waiting,
                        DomainOutcome::Exhausted => {
                            QueueBoundaryState::Exhausted
                        }
                        _ => {
                            return Err(CompanionError::Conflict(
                                "domain_phase_reconcile_required",
                            ));
                        }
                    })
                };
                queue.resumed(id, replacement).map_err(admission)?;
                (prepared, terminal)
            }
            QueueBoundaryChoice::AdvanceNormally => {
                return Err(CompanionError::Conflict("operation_not_pending"));
            }
        };
        let permit = stored
            .operation
            .authorize(
                request.clone(),
                prepared,
                terminal,
                queue.snapshot().revision,
                Uuid::now_v7(),
                Self::now(&mut tx).await?,
                authority.expires.min(receiver.expires_at),
            )
            .map_err(admission)?;
        Self::save_connected_queue(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
            before,
            &queue,
        )
        .await?;
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(stored.incarnation).bind(request.runtime.sequence as i64).bind(serde_json::to_value(&request.runtime)?).execute(&mut *tx).await?;
        Self::save_boundary(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(match permit {
            Some(permit) => QueueBoundaryReply::Prepare { receipt, permit },
            None => QueueBoundaryReply::Facts { receipt },
        })
    }
    pub async fn connected_queue_boundary_receipt(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<QueueBoundaryReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_boundary(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
            .await?;
        Self::boundary_content(&mut tx, actor.owner_id, &stored.operation)
            .await?;
        let changed = match Self::snapshot_on(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
        )
        .await
        {
            Ok(latest) => stored
                .operation
                .refresh(&latest, Self::now(&mut tx).await?)
                .map_err(admission)?,
            Err(CompanionError::Conflict(_) | CompanionError::NotFound) => {
                stored.operation.scope_lost().map_err(admission)?
            }
            Err(error) => return Err(error),
        };
        if changed {
            Self::save_boundary(&mut tx, actor.owner_id, &stored).await?
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    pub async fn observe_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ObservedCommand,
    ) -> Result<QueueBoundaryReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_boundary(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        self.connected_context(
            &mut tx,
            actor.owner_id,
            &receiver,
            report.snapshot.context.as_ref(),
        )
        .await?;
        if stored
            .operation
            .observe(report.clone())
            .map_err(admission)?
        {
            let publish = if report.snapshot.sequence >= latest.sequence {
                if latest.context.is_none()
                    && latest.fence == report.snapshot.fence
                {
                    latest.sequence < report.snapshot.sequence
                } else {
                    report.snapshot.admit_after(&latest).map_err(admission)?
                }
            } else {
                latest.admit_after(&report.snapshot).map_err(admission)?;
                false
            };
            if let Some(IdentifiedObservation::Ordinary { request }) =
                &report.progress
            {
                let Some(PlaybackContext::Ordinary { binding }) =
                    &report.snapshot.context
                else {
                    return Err(CompanionError::Conflict(
                        "observation_mismatch",
                    ));
                };
                if &request.binding != binding
                    || request.terminal != crate::domain::watch::OrdinaryViewingTerminal::Heartbeat
                    || report.snapshot.position.as_ref().is_none_or(|p| p.position_ms != request.position_ms || p.duration_ms != request.duration_ms)
                { return Err(CompanionError::Conflict("observation_mismatch")) }
                if Self::capture_connected_phase(
                    &mut tx,
                    actor.owner_id,
                    id,
                    request,
                )
                .await?
                .is_none()
                {
                    let receipt =
                        ledger::observe_ordinary_viewing_in_transaction(
                            &mut tx,
                            corpus,
                            receiver.client_device_id,
                            binding.viewing_id,
                            request,
                        )
                        .await
                        .map_err(super::commands::domain_error)?;
                    Self::complete_connected_phase(
                        &mut tx,
                        actor.owner_id,
                        id,
                        request,
                        &receipt,
                    )
                    .await?;
                }
            } else if report.progress.is_some() {
                return Err(CompanionError::Conflict(
                    "unsupported_linked_observation",
                ));
            }
            if publish {
                let queue = Self::queue_preflight(
                    &mut tx,
                    actor.owner_id,
                    receiver.incarnation,
                )
                .await?;
                if let Some(context) = &report.snapshot.context {
                    Self::continue_playback_session(
                        &mut tx,
                        actor.owner_id,
                        &receiver,
                        context,
                        queue.snapshot().revision,
                    )
                    .await?;
                }
                sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
                .bind(actor.owner_id).bind(stored.incarnation).bind(report.snapshot.sequence as i64).bind(serde_json::to_value(&report.snapshot)?).execute(&mut *tx).await?;
            }
            Self::save_boundary(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    /// Actual queue service integration policy; production publishes it only
    /// after the receiver's EOF/closure/allocation/load path is composed.
    pub fn with_connected_queue(mut self) -> Self {
        self.connected_queue_enabled = true;
        self
    }
    async fn load_boundary(
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<StoredBoundary> {
        let row = sqlx::query("SELECT receiver_session_id,incarnation,document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 AND kind='queue_boundary'")
            .bind(owner).bind(id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        Ok(StoredBoundary {
            receiver: row.try_get("receiver_session_id")?,
            incarnation: row.try_get("incarnation")?,
            operation: serde_json::from_value(row.try_get("document")?)?,
        })
    }
    async fn save_boundary(
        tx: &mut Tx<'_>,
        owner: Uuid,
        stored: &StoredBoundary,
    ) -> Result<()> {
        let id = stored.operation.receipt.operation_id;
        sqlx::query("UPDATE companion_connected_operations o SET document=$3,execution=CASE WHEN EXISTS(SELECT 1 FROM companion_executor_closures c WHERE c.owner_id=o.owner_id AND c.previous_incarnation=o.incarnation) OR EXISTS(SELECT 1 FROM companion_native_closures n WHERE n.owner_id=o.owner_id AND n.incarnation=o.incarnation AND n.control_epoch>=COALESCE((o.request#>>'{snapshot,fence,control_epoch}')::bigint,0)) OR EXISTS(SELECT 1 FROM companion_separate_starts s WHERE s.owner_id=o.owner_id AND s.blocker_operation_id=o.id) THEN 'superseded' ELSE $4 END WHERE owner_id=$1 AND id=$2 AND kind='queue_boundary'")
            .bind(owner).bind(id).bind(serde_json::to_value(&stored.operation)?).bind(execution(&stored.operation)).execute(&mut **tx).await?;
        let sequence: i64 = sqlx::query_scalar("INSERT INTO companion_connected_sequences(owner_id,sequence) VALUES($1,1) ON CONFLICT(owner_id) DO UPDATE SET sequence=companion_connected_sequences.sequence+1 RETURNING sequence")
            .bind(owner).fetch_one(&mut **tx).await?;
        sqlx::query("INSERT INTO companion_connected_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)")
            .bind(owner).bind(sequence).bind(stored.incarnation).bind(id).execute(&mut **tx).await?;
        Ok(())
    }
    pub(super) async fn queue_preflight(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<ConnectedQueue> {
        // Read opaque reference IDs without queue locks before mode/source/watch.
        // The users fence serializes Companion writers; compare again afterwards.
        let value: Option<Value> = sqlx::query_scalar("SELECT document FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
            .bind(owner).bind(incarnation).fetch_optional(&mut **tx).await?;
        if let Some(value) = value {
            return Ok(serde_json::from_value(value)?);
        }
        // A never-used queue is empty without allocating storage during
        // capability discovery. Missing evidence after any durable operation
        // remains an error; it must never masquerade as an empty queue.
        let history: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2)")
            .bind(owner).bind(incarnation).fetch_one(&mut **tx).await?;
        if history {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        }
        Ok(ConnectedQueue::default())
    }
    pub(super) async fn domain_context_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        context: &PlaybackContext,
    ) -> Result<DomainContext> {
        let delivery = match context {
            PlaybackContext::Ordinary { binding } => binding.delivery_id,
            PlaybackContext::FiniteChannel { ticket, .. } => {
                ticket.directive_id
            }
            PlaybackContext::PersonalChannel { ticket, .. } => {
                ticket.ticket.directive_id
            }
        };
        let revisions: Vec<i64> = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND delivery_id=$2 LIMIT 2")
            .bind(owner).bind(delivery).fetch_all(&mut **tx).await?;
        let [revision] = revisions.as_slice() else {
            return Err(CompanionError::Conflict("context_changed"));
        };
        let viewing_revision = u64::try_from(*revision)
            .map_err(|_| CompanionError::Conflict("context_changed"))?;
        Ok(match context {
            PlaybackContext::Ordinary { binding } => DomainContext::Ordinary {
                binding: binding.clone(),
                viewing_revision,
            },
            PlaybackContext::FiniteChannel {
                ticket,
                mode_revision,
                session_revision,
            } => DomainContext::Finite {
                ticket: ticket.clone(),
                mode_revision: *mode_revision,
                session_revision: *session_revision,
                viewing_revision,
            },
            PlaybackContext::PersonalChannel {
                ticket,
                mode_revision,
                session_revision,
            } => DomainContext::Personal {
                ticket: ticket.clone(),
                mode_revision: *mode_revision,
                session_revision: *session_revision,
                viewing_revision,
            },
        })
    }
    pub async fn submit_connected_queue_boundary(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        incarnation: Uuid,
        request: SubmitQueueBoundary,
    ) -> Result<QueueBoundaryReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        if corpus.account_id() != actor.owner_id
            || request.snapshot.fence.incarnation != incarnation
        {
            return Err(CompanionError::NotFound);
        }
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)")
            .bind(actor.owner_id).bind(request.operation_id).fetch_one(&mut *tx).await?;
        if exists {
            let stored = Self::load_boundary(
                &mut tx,
                actor.owner_id,
                request.operation_id,
            )
            .await?;
            if stored.receiver != actor.auth_session_id
                || stored.incarnation != incarnation
            {
                return Err(CompanionError::NotFound);
            }
            stored.operation.replay(&request).map_err(admission)?;
            Self::boundary_content(&mut tx, actor.owner_id, &stored.operation)
                .await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(QueueBoundaryReply::Facts { receipt });
        }
        if !self.connected_queue_enabled {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let identity =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, incarnation).await?;
        let delivery = match request.snapshot.context.as_ref() {
            Some(PlaybackContext::Ordinary { binding }) => binding.delivery_id,
            Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
                ticket.directive_id
            }
            Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
                ticket.ticket.directive_id
            }
            None => {
                return Err(CompanionError::Conflict("unsupported_context"));
            }
        };
        let eof_id = match &request.eof {
            IdentifiedObservation::Ordinary { request } => request.command_id,
            IdentifiedObservation::FiniteChannel { request } => {
                request.command_id
            }
            IdentifiedObservation::PersonalChannel { request } => {
                request.command_id
            }
        };
        // A delivery has one terminal completion owner. Later getter samples,
        // reporter UUIDs or receiver incarnations cannot choose another owner
        // while the original normal SDK is still completing that same source.
        let duplicate: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND kind='queue_boundary' AND ((request#>>'{eof,request,command_id}')=$3 OR COALESCE(request#>>'{snapshot,context,binding,delivery_id}',request#>>'{snapshot,context,ticket,directive_id}',request#>>'{snapshot,context,ticket,ticket,directive_id}')=$2))")
            .bind(actor.owner_id).bind(delivery.to_string()).bind(eof_id.to_string()).fetch_one(&mut *tx).await?;
        if duplicate {
            return Err(CompanionError::Conflict(
                "eof_boundary_already_selected",
            ));
        }
        let preview =
            Self::queue_preflight(&mut tx, actor.owner_id, incarnation).await?;
        let tokens: Vec<_> = preview
            .retained_token_id()
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        let repository = PostgresChannelRepository::new(self.pool.clone());
        repository
            .lock_connected_sources_in_transaction(
                &mut tx,
                corpus,
                &channels(request.snapshot.context.as_ref()),
                &tokens,
            )
            .await
            .map_err(domain_failure)?;
        let mut queue =
            Self::load_connected_queue(&mut tx, actor.owner_id, incarnation)
                .await?;
        if queue != preview {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let before = queue.snapshot().revision;
        let chosen = queue
            .select_eof(EofBoundary {
                operation_id: request.operation_id,
                expected_queue_revision: request.expected_queue_revision,
                expected: request.expected.clone(),
                eof: request.eof.clone(),
            })
            .map_err(admission)?;
        let choice = match &chosen {
            BoundaryChoice::AdvanceNormally => {
                QueueBoundaryChoice::AdvanceNormally
            }
            BoundaryChoice::StartEntry { entry } => {
                QueueBoundaryChoice::StartEntry {
                    entry: entry.clone(),
                }
            }
            BoundaryChoice::ResumeRetained { continuation } => {
                QueueBoundaryChoice::ResumeContinuation {
                    context: continuation.context,
                }
            }
        };
        let now = Self::now(&mut tx).await?;
        let mut operation = BoundaryOperation::accept(
            request.clone(),
            &latest,
            choice,
            queue.snapshot().revision,
            now,
        )
        .map_err(admission)?;
        // The source's positively closed executor fences prior ordinary work;
        // its past effects remain unknown, never failed_before_effect.
        Self::supersede_connected_commands(
            &mut tx,
            actor.owner_id,
            incarnation,
        )
        .await?;
        let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
            .bind(actor.owner_id).bind(incarnation).fetch_one(&mut *tx).await?;
        if busy {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let counts: (i64,i64) = sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE execution IN ('pending','authorized','unknown')) FROM companion_connected_operations WHERE owner_id=$1")
            .bind(actor.owner_id).fetch_one(&mut *tx).await?;
        if counts.0 >= 4096 || counts.1 >= 64 {
            return Err(CompanionError::Capacity);
        }
        let payload = serde_json::to_value(&request)?;
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
        sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,kind,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) VALUES($1,$2,'queue_boundary',$3,$3,$4,NULL,$5,$6,$7,$8,$9,$10,1,$11,$12,$13,$12,$13)")
            .bind(actor.owner_id).bind(request.operation_id).bind(actor.auth_session_id).bind(incarnation).bind(payload).bind(digest)
            .bind(serde_json::to_value(&operation)?).bind(execution(&operation)).bind(request.expires_at).bind(now+Duration::days(7))
            .bind(corpus.server_id()).bind(identity.device).bind(identity.client).execute(&mut *tx).await?;
        let normal = matches!(chosen, BoundaryChoice::AdvanceNormally);
        let context = request
            .snapshot
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_context"))?;
        let expected =
            Self::domain_context_on(&mut tx, actor.owner_id, context).await?;
        match &request.eof {
            IdentifiedObservation::Ordinary { request }
                if request.binding.device_id == receiver.client_device_id =>
            {
                ()
            }
            IdentifiedObservation::FiniteChannel { request }
                if request.device_id == receiver.client_device_id =>
            {
                ()
            }
            IdentifiedObservation::PersonalChannel { request }
                if request.device_id == receiver.client_device_id =>
            {
                ()
            }
            _ => return Err(CompanionError::Conflict("observation_mismatch")),
        }
        if normal {
            repository
                .current_domain_context_in_transaction(
                    &mut tx,
                    corpus,
                    receiver.client_device_id,
                    &expected,
                )
                .await
                .map_err(domain_failure)?;
            // This is a completed server decision, not an accepted EOF. Only
            // its first response delegates to the unchanged normal EOF owner.
            queue
                .advanced_normally(request.operation_id)
                .map_err(admission)?;
            operation.receipt.queue_revision = queue.snapshot().revision;
        } else {
            let progress = match &request.eof {
                IdentifiedObservation::Ordinary { request } => {
                    ProgressIdentity::Ordinary {
                        request: request.clone(),
                        receipt: None,
                    }
                }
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
            };
            let outcome = self
                .apply_connected_domain_phase(
                    &mut tx,
                    corpus,
                    request.operation_id,
                    &FinishRequest {
                        command_id: Uuid::now_v7(),
                        source_device_id: receiver.client_device_id,
                        expected,
                        eof: progress,
                    },
                    None,
                    negotiation(),
                )
                .await?;
            let PhaseOutcome::Applied {
                receipt,
                prepared: None,
            } = outcome
            else {
                return Err(CompanionError::Conflict(
                    "domain_phase_reconcile_required",
                ));
            };
            let continuation =
                receipt.continuation.map(|c| RetainedContinuation {
                    token_id: c.token_id,
                    context: request.snapshot.context.as_ref().unwrap().kind(),
                });
            queue
                .finished(request.operation_id, continuation)
                .map_err(admission)?;
            operation
                .finished(queue.snapshot().revision)
                .map_err(admission)?;
        }
        Self::save_connected_queue(
            &mut tx,
            actor.owner_id,
            incarnation,
            before,
            &queue,
        )
        .await?;
        let stored = StoredBoundary {
            receiver: actor.auth_session_id,
            incarnation,
            operation,
        };
        Self::save_boundary(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(if normal {
            QueueBoundaryReply::AdvanceNormally { receipt }
        } else {
            QueueBoundaryReply::AwaitRuntime { receipt }
        })
    }
}
