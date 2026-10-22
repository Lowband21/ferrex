//! Two immutable endpoint rows reserve both receivers under the existing055
//! kind. Only the domain owner rotates delivery; readback never yields a load.
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{ContinuationRef, ProgressIdentity, TransferRequest},
    },
    domain::{
        companion::connected::{
            queue::{ConnectedQueue, RetainedContinuation},
            transfer::TransferOperation,
        },
        content_access::AuthorizedCorpus,
    },
};
use phases::{PhaseOutcome, domain_failure};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    auth: Uuid,
    incarnation: Uuid,
    device_session: Uuid,
    client: Uuid,
}
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptedTransfer {
    request: SubmitTransfer,
    controller: Uuid,
    source: Endpoint,
    destination: Endpoint,
    destination_operation_id: Uuid,
    source_queue: ConnectedQueue,
    destination_queue: ConnectedQueue,
}
pub(super) struct TransferRecoveryEvidence {
    pub destination_operation_id: Uuid,
    pub incarnation: Uuid,
    pub target: StartTarget,
    pub hold: Box<
        crate::domain::companion::connected::transfer::TransferNoDispatchHold,
    >,
}
struct StoredTransfer {
    owner: Uuid,
    accepted: AcceptedTransfer,
    operation: TransferOperation,
    digest: String,
    source_delivered: bool,
    destination_delivered: bool,
}
#[path = "connected_transfer_compensation.rs"]
mod compensation;
#[path = "connected_transfer_recovery.rs"]
mod recovery;
#[path = "connected_transfer_reliable.rs"]
mod reliable;
fn transfer_blocker(
    stored: &StoredTransfer,
    destination: bool,
    code: &'static str,
    recovery_actions: Vec<PlaybackRecoveryAction>,
) -> CompanionError {
    let endpoint = if destination {
        &stored.accepted.destination
    } else {
        &stored.accepted.source
    };
    CompanionError::PlaybackBlocked {
        code,
        blocker: PlaybackBlocker {
            operation_id: Some(if destination {
                stored.accepted.destination_operation_id
            } else {
                stored.accepted.request.operation_id
            }),
            expected_sequence: Some(stored.operation.receipt.sequence),
            client_device_id: Some(endpoint.client),
            incarnation: Some(endpoint.incarnation),
            recovery_actions,
        },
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
fn tokens(a: &ConnectedQueue, b: &ConnectedQueue) -> Vec<ContinuationRef> {
    [a.retained_token_id(), b.retained_token_id()]
        .into_iter()
        .flatten()
        .map(|token_id| ContinuationRef { token_id })
        .collect()
}
fn target(context: &PlaybackContext) -> StartTarget {
    match context {
        PlaybackContext::Ordinary { binding } => StartTarget::OrdinaryMedia {
            media_id: binding.media_id,
            intent: crate::domain::watch::OrdinaryViewingStartIntent::Resume,
        },
        PlaybackContext::FiniteChannel { ticket, .. } => {
            StartTarget::FiniteChannel {
                channel_id: ticket.channel_id,
            }
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            StartTarget::PersonalChannel {
                channel_id: ticket.ticket.channel_id,
            }
        }
    }
}
fn queue_support(snapshot: &ReceiverSnapshot, queue: &ConnectedQueue) -> bool {
    let queue = queue.snapshot();
    (queue.entries.is_empty() && queue.continuation.is_none())
        || snapshot
            .capabilities
            .contexts
            .contains(&ContextKind::Ordinary)
            && queue
                .continuation
                .is_none_or(|c| snapshot.capabilities.contexts.contains(&c))
            && [
                ActionKind::PlaySelected,
                ActionKind::QueueMove,
                ActionKind::QueueRemove,
            ]
            .iter()
            .all(|a| snapshot.capabilities.actions.contains(a))
}
fn sql_execution(
    operation: &TransferOperation,
    destination: bool,
) -> &'static str {
    let endpoint_incarnation = if destination {
        operation.receipt.destination_incarnation
    } else {
        operation.receipt.source_incarnation
    };
    if operation
        .withdrawn_executor_incarnations
        .contains(&endpoint_incarnation)
    {
        return "superseded";
    }
    if operation.compensation_permit.is_some() {
        return "superseded";
    }
    let incarnation = if destination {
        operation.receipt.destination_incarnation
    } else {
        operation.receipt.source_incarnation
    };
    if operation
        .closed_executor_incarnations
        .contains(&incarnation)
    {
        return "superseded";
    }
    // Once ownership has moved, a positively drained source has no executable
    // authority left. Historical destination uncertainty does not reserve it.
    if !destination
        && operation.receipt.ownership_committed
        && operation.source_quiescence.is_some()
    {
        return "superseded";
    }
    if !destination
        && operation.receipt.state == TransferState::Superseded
        && operation.source_execution_unresolved()
        && !operation
            .withdrawn_executor_incarnations
            .contains(&operation.receipt.source_incarnation)
    {
        return "unknown";
    }
    match operation.receipt.state {
        TransferState::Accepted | TransferState::SourcePausedObserved => {
            "pending"
        }
        TransferState::SourcePauseAuthorized => {
            if destination {
                "pending"
            } else {
                "authorized"
            }
        }
        TransferState::SourcePauseUnknown
        | TransferState::DestinationStartUnknown => "unknown",
        TransferState::DestinationStartAuthorized => {
            if destination {
                "authorized"
            } else {
                "unknown"
            }
        }
        TransferState::DestinationStarted => "observed",
        TransferState::Cancelled => "cancelled",
        TransferState::Superseded => "superseded",
        TransferState::Expired => "expired",
    }
}

impl PostgresCompanionRepository {
    pub fn with_connected_transfers(mut self) -> Self {
        self.connected_transfers_enabled = true;
        self
    }

    pub(super) async fn prune_connected_transfer_pairs(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<()> {
        // Either pinned leg keeps the entire pair. Generic history pruning must
        // not remove the unpinned destination while the source phase/token lives.
        sqlx::query("WITH eligible AS (SELECT s.id AS source,d.id AS destination FROM companion_connected_operations s JOIN companion_connected_operations d ON d.owner_id=s.owner_id AND d.id::text=s.request->>'destination_operation_id' AND d.kind='transfer' WHERE s.owner_id=$1 AND s.kind='transfer' AND s.id::text=s.request#>>'{request,operation_id}' AND s.retained_until<clock_timestamp() AND d.retained_until<clock_timestamp() AND s.execution NOT IN ('pending','authorized','unknown') AND d.execution NOT IN ('pending','authorized','unknown') AND NOT companion_connected_operation_in_queue(s.owner_id,s.id) AND NOT companion_connected_operation_in_queue(d.owner_id,d.id) AND NOT EXISTS(SELECT 1 FROM companion_connected_domain_attempts a WHERE a.owner_id=s.owner_id AND (a.operation_id IN (s.id,d.id) OR a.origin_operation_id IN (s.id,d.id)))) DELETE FROM companion_connected_operations o USING eligible e WHERE o.owner_id=$1 AND o.kind='transfer' AND o.id IN (e.source,e.destination)")
            .bind(owner).execute(&mut **tx).await?;
        Ok(())
    }

    async fn transfer_endpoint(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        endpoint: &Endpoint,
    ) -> Result<ReceiverRow> {
        if endpoint.auth != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(tx, actor, endpoint.incarnation)
                .await?;
        if receiver.device_session_id != endpoint.device_session
            || receiver.client_device_id != endpoint.client
        {
            return Err(CompanionError::NotFound);
        }
        Ok(receiver)
    }

    async fn load_transfer(
        tx: &mut Tx<'_>,
        owner: Uuid,
        leg: Uuid,
    ) -> Result<StoredTransfer> {
        let row = sqlx::query("SELECT request FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 AND kind='transfer'")
            .bind(owner).bind(leg).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        let accepted: AcceptedTransfer =
            serde_json::from_value(row.try_get("request")?)?;
        if leg != accepted.request.operation_id
            && leg != accepted.destination_operation_id
        {
            return Err(CompanionError::NotFound);
        }
        let rows = sqlx::query("SELECT id,document,digest,delivered,request FROM companion_connected_operations WHERE owner_id=$1 AND id=ANY($2::uuid[]) AND kind='transfer' ORDER BY id")
            .bind(owner).bind(vec![accepted.request.operation_id, accepted.destination_operation_id]).fetch_all(&mut **tx).await?;
        if rows.len() != 2 {
            return Err(CompanionError::Conflict(
                "transfer_evidence_unavailable",
            ));
        }
        let exact = serde_json::to_value(&accepted)?;
        if rows.iter().any(|r| {
            r.try_get::<Value, _>("request").ok().as_ref() != Some(&exact)
        }) {
            return Err(CompanionError::Conflict("transfer_evidence_changed"));
        }
        // Compare persisted evidence before serde defaults can normalize it.
        let document: Value = rows[0].try_get("document")?;
        if rows[1].try_get::<Value, _>("document")? != document {
            return Err(CompanionError::Conflict("transfer_evidence_changed"));
        }
        let operation: TransferOperation = serde_json::from_value(document)?;
        if operation.request != accepted.request
            || operation.receipt.operation_id != accepted.request.operation_id
            || operation.receipt.destination_operation_id
                != accepted.destination_operation_id
            || operation.receipt.source_incarnation
                != accepted.source.incarnation
            || operation.receipt.destination_incarnation
                != accepted.destination.incarnation
        {
            return Err(CompanionError::Conflict("transfer_evidence_changed"));
        }
        let source = rows
            .iter()
            .find(|r| {
                r.try_get::<Uuid, _>("id").ok()
                    == Some(accepted.request.operation_id)
            })
            .ok_or(CompanionError::NotFound)?;
        let destination = rows
            .iter()
            .find(|r| {
                r.try_get::<Uuid, _>("id").ok()
                    == Some(accepted.destination_operation_id)
            })
            .ok_or(CompanionError::NotFound)?;
        let digest: String = source.try_get("digest")?;
        if destination.try_get::<String, _>("digest")? != digest {
            return Err(CompanionError::Conflict("transfer_evidence_changed"));
        }
        Ok(StoredTransfer {
            owner,
            accepted,
            operation,
            digest,
            source_delivered: source.try_get("delivered")?,
            destination_delivered: destination.try_get("delivered")?,
        })
    }

    async fn save_transfer(
        tx: &mut Tx<'_>,
        owner: Uuid,
        stored: &StoredTransfer,
    ) -> Result<()> {
        for (destination, endpoint, id) in [
            (
                false,
                &stored.accepted.source,
                stored.accepted.request.operation_id,
            ),
            (
                true,
                &stored.accepted.destination,
                stored.accepted.destination_operation_id,
            ),
        ] {
            sqlx::query("UPDATE companion_connected_operations o SET document=$3,execution=CASE WHEN companion_execution_authority_retired(o) THEN 'superseded' ELSE $4 END WHERE owner_id=$1 AND id=$2 AND kind='transfer'")
                .bind(owner).bind(id).bind(serde_json::to_value(&stored.operation)?).bind(sql_execution(&stored.operation, destination)).execute(&mut **tx).await?;
            let sequence: i64 = sqlx::query_scalar("INSERT INTO companion_connected_sequences(owner_id,sequence) VALUES($1,1) ON CONFLICT(owner_id) DO UPDATE SET sequence=companion_connected_sequences.sequence+1 RETURNING sequence")
                .bind(owner).fetch_one(&mut **tx).await?;
            sqlx::query("INSERT INTO companion_connected_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)")
                .bind(owner).bind(sequence).bind(endpoint.incarnation).bind(id).execute(&mut **tx).await?;
        }
        if let Some(compensation) = stored
            .operation
            .receipt
            .reliable
            .as_ref()
            .and_then(|r| r.compensation.as_ref())
        {
            let execution = match compensation.state {
                CompensationState::Authorized => "authorized",
                CompensationState::Unknown => "unknown",
                CompensationState::Observed => "observed",
            };
            sqlx::query("UPDATE companion_connected_operations o SET document=$3,execution=CASE WHEN companion_execution_authority_retired(o) THEN 'superseded' ELSE $4 END WHERE o.owner_id=$1 AND o.id=$2 AND o.kind='transfer_compensation'")
                .bind(owner).bind(compensation.operation_id).bind(serde_json::to_value(&stored.operation)?).bind(execution).execute(&mut **tx).await?;
        }
        Ok(())
    }

    async fn transfer_content(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        stored: &StoredTransfer,
    ) -> Result<()> {
        if corpus.account_id() != stored.owner {
            return Err(CompanionError::NotFound);
        }
        let context = stored
            .accepted
            .request
            .source
            .expected
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_context"))?;
        Self::typed_queue_target(tx, corpus, &target(context)).await?;
        Ok(())
    }

    async fn transfer_pair_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        stored: &StoredTransfer,
    ) -> Result<(ReceiverRow, ReceiverRow, DateTime<Utc>)> {
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let controller = CompanionActor {
            owner_id: actor.owner_id,
            auth_session_id: stored.accepted.controller,
        };
        let controller_identity =
            Self::authority(tx, actor.owner_id, controller.auth_session_id)
                .await?;
        let mut expires = controller_identity.expires;
        for (endpoint, requested) in [
            (&stored.accepted.source, &stored.accepted.request.source),
            (
                &stored.accepted.destination,
                &stored.accepted.request.destination,
            ),
        ] {
            let authority =
                Self::authority(tx, actor.owner_id, endpoint.auth).await?;
            let grant = self
                .connected_grant_on(tx, controller, requested.grant_id)
                .await?;
            if authority.device != endpoint.device_session
                || authority.client != endpoint.client
                || grant.revision != requested.grant_revision
                || grant.target_incarnation != endpoint.incarnation
                || !grant.actions.contains(&ActionKind::Transfer)
            {
                return Err(CompanionError::Conflict("selection_changed"));
            }
            expires = expires.min(authority.expires).min(grant.expires_at);
        }
        let source = Self::receiver(
            tx,
            actor.owner_id,
            stored.accepted.source.incarnation,
        )
        .await?;
        let destination = Self::receiver(
            tx,
            actor.owner_id,
            stored.accepted.destination.incarnation,
        )
        .await?;
        if source.auth_session_id != stored.accepted.source.auth
            || destination.auth_session_id != stored.accepted.destination.auth
            || source.device_session_id != stored.accepted.source.device_session
            || source.client_device_id != stored.accepted.source.client
            || destination.device_session_id
                != stored.accepted.destination.device_session
            || destination.client_device_id
                != stored.accepted.destination.client
        {
            return Err(CompanionError::NotFound);
        }
        expires = expires.min(source.expires_at).min(destination.expires_at);
        Ok((source, destination, expires))
    }

    async fn transfer_preflight(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        accepted: &AcceptedTransfer,
    ) -> Result<PostgresChannelRepository> {
        let source_queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            accepted.source.incarnation,
        )
        .await?;
        let destination_queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            accepted.destination.incarnation,
        )
        .await?;
        if source_queue != accepted.source_queue
            || destination_queue != accepted.destination_queue
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let mut ids =
            channels(accepted.request.source.expected.context.as_ref());
        ids.extend(channels(
            accepted.request.destination.expected.context.as_ref(),
        ));
        let repository = PostgresChannelRepository::new(self.pool.clone());
        repository
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &ids,
                &tokens(&source_queue, &destination_queue),
            )
            .await
            .map_err(domain_failure)?;
        Ok(repository)
    }

    pub async fn submit_connected_transfer(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitTransfer,
    ) -> Result<TransferReceipt> {
        if request.version != rules::VERSION {
            return Err(CompanionError::Conflict(
                "reliable_move_intent_required",
            ));
        }
        self.submit_transfer_intent(actor, corpus, request, None)
            .await
    }
    pub async fn submit_reliable_transfer(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        intent: SubmitReliableTransfer,
    ) -> Result<TransferReceipt> {
        if intent.transfer.version != RELIABLE_TRANSFER_VERSION {
            return Err(CompanionError::Conflict("unsupported_protocol"));
        }
        self.submit_transfer_intent(
            actor,
            corpus,
            intent.transfer.clone(),
            Some(intent),
        )
        .await
    }
    async fn submit_transfer_intent(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitTransfer,
        reliable_intent: Option<SubmitReliableTransfer>,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)")
            .bind(actor.owner_id).bind(request.operation_id).fetch_one(&mut *tx).await?;
        if exists {
            let stored = Self::load_transfer(
                &mut tx,
                actor.owner_id,
                request.operation_id,
            )
            .await?;
            if stored.accepted.controller != actor.auth_session_id {
                return Err(CompanionError::NotFound);
            }
            if stored.accepted.request != request
                || stored.operation.reliable_intent != reliable_intent
            {
                return Err(CompanionError::Conflict("command_id_reused"));
            }
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        if !self.connected_transfers_enabled {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let controller =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        let source_grant = self
            .connected_grant_on(&mut tx, actor, request.source.grant_id)
            .await?;
        let destination_grant = self
            .connected_grant_on(&mut tx, actor, request.destination.grant_id)
            .await?;
        if source_grant.revision != request.source.grant_revision
            || destination_grant.revision != request.destination.grant_revision
            || source_grant.target_incarnation
                != request.source.expected.fence.incarnation
            || destination_grant.target_incarnation
                != request.destination.expected.fence.incarnation
            || !source_grant.actions.contains(&ActionKind::Transfer)
            || !destination_grant.actions.contains(&ActionKind::Transfer)
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        let source = Self::receiver(
            &mut tx,
            actor.owner_id,
            source_grant.target_incarnation,
        )
        .await?;
        let destination = Self::receiver(
            &mut tx,
            actor.owner_id,
            destination_grant.target_incarnation,
        )
        .await?;
        let source_identity =
            Self::authority(&mut tx, actor.owner_id, source.auth_session_id)
                .await?;
        let destination_identity = Self::authority(
            &mut tx,
            actor.owner_id,
            destination.auth_session_id,
        )
        .await?;
        if source_identity.device != source.device_session_id
            || source_identity.client != source.client_device_id
            || destination_identity.device != destination.device_session_id
            || destination_identity.client != destination.client_device_id
        {
            return Err(CompanionError::NotFound);
        }
        let source_snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        let destination_snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, destination.incarnation)
                .await?;
        if let Some(intent) = &reliable_intent {
            Self::require_reliable_executor(
                &mut tx,
                actor.owner_id,
                source.incarnation,
            )
            .await?;
            Self::require_reliable_executor(
                &mut tx,
                actor.owner_id,
                destination.incarnation,
            )
            .await?;
            match (&destination_snapshot.context, &intent.replacement) {
                (Some(context), Some(consent)) => {
                    if consent.expected != request.destination.expected
                        || consent.expected_queue_revision
                            != request.destination.expected_queue_revision
                    {
                        return Err(CompanionError::Conflict(
                            "replacement_consent_changed",
                        ));
                    }
                    let session = Self::ensure_playback_session(
                        &mut tx,
                        actor.owner_id,
                        &destination,
                        context,
                        consent.expected_queue_revision,
                    )
                    .await?;
                    if session.id != consent.session.id
                        || session.ownership_revision
                            != consent.session.ownership_revision
                    {
                        return Err(CompanionError::Conflict(
                            "replacement_consent_changed",
                        ));
                    }
                }
                (None, None) => {}
                _ => {
                    return Err(CompanionError::Conflict(
                        "replacement_consent_required",
                    ));
                }
            }
        }
        if destination_snapshot.context.is_some() && reliable_intent.is_none() {
            return Err(CompanionError::Conflict(
                "destination_queue_policy_unresolved",
            ));
        }
        for endpoint in [&source, &destination] {
            if Self::has_active_execution(
                &mut tx,
                actor.owner_id,
                endpoint.incarnation,
            )
            .await?
            {
                let receiver = Self::receiver(
                    &mut tx,
                    actor.owner_id,
                    endpoint.incarnation,
                )
                .await?;
                return Err(Self::connected_busy_error(
                    &mut tx,
                    actor,
                    &receiver,
                    reliable_intent.is_some(),
                )
                .await?);
            }
        }
        Self::prune_connected_history(&mut tx, actor.owner_id).await?;
        let (count, active) =
            Self::connected_operation_counts(&mut tx, actor.owner_id).await?;
        if count + 2 > commands::MAX_OPERATIONS
            || active + 2 > commands::MAX_ACTIVE
        {
            return Err(CompanionError::Capacity);
        }
        let source_queue =
            Self::queue_preflight(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        let destination_queue = Self::queue_preflight(
            &mut tx,
            actor.owner_id,
            destination.incarnation,
        )
        .await?;
        if source_queue.snapshot().revision
            != request.source.expected_queue_revision
            || destination_queue.snapshot().revision
                != request.destination.expected_queue_revision
        {
            return Err(CompanionError::Conflict("queue_revision_changed"));
        }
        if source_queue.snapshot().boundary_pending
            || destination_queue.snapshot().boundary_pending
        {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        if reliable_intent
            .as_ref()
            .is_none_or(|i| i.replacement.is_none())
            && (!destination_queue.snapshot().entries.is_empty()
                || destination_queue.retained_token_id().is_some())
        {
            return Err(CompanionError::Conflict(
                "destination_queue_policy_unresolved",
            ));
        }
        if !queue_support(&destination_snapshot, &source_queue)
            || (!self.connected_queue_enabled
                && (!source_queue.snapshot().entries.is_empty()
                    || source_queue.retained_token_id().is_some()))
        {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let destination_operation_id = Uuid::now_v7();
        let accepted = AcceptedTransfer {
            request: request.clone(),
            controller: actor.auth_session_id,
            source: Endpoint {
                auth: source.auth_session_id,
                incarnation: source.incarnation,
                device_session: source_identity.device,
                client: source_identity.client,
            },
            destination: Endpoint {
                auth: destination.auth_session_id,
                incarnation: destination.incarnation,
                device_session: destination_identity.device,
                client: destination_identity.client,
            },
            destination_operation_id,
            source_queue,
            destination_queue,
        };
        let repository =
            self.transfer_preflight(&mut tx, corpus, &accepted).await?;
        let source_context = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            source_snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await?;
        repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                source.client_device_id,
                &source_context,
            )
            .await
            .map_err(domain_failure)?;
        if reliable_intent
            .as_ref()
            .is_none_or(|i| i.replacement.is_none())
        {
            Self::idle_selected_authority(
                &mut tx,
                actor,
                corpus,
                &destination,
                &destination_snapshot,
                &Action::PlaySelected {
                    target: target(source_snapshot.context.as_ref().unwrap()),
                    placement: Placement::Now,
                },
            )
            .await?;
        }
        let now = Self::now(&mut tx).await?;
        let mut operation = TransferOperation::accept(
            request.clone(),
            destination_operation_id,
            &source_snapshot,
            &destination_snapshot,
            now,
        )
        .map_err(admission)?;
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&request)?));
        let session = Self::ensure_playback_session(
            &mut tx,
            actor.owner_id,
            &source,
            source_snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
            accepted.source_queue.snapshot().revision,
        )
        .await?;
        operation.logical_session = Some(session.clone());
        if let Some(intent) = reliable_intent {
            operation
                .capture_reliable_intent(intent, session, &source_snapshot)
                .map_err(admission)?;
        }
        let stored = StoredTransfer {
            owner: actor.owner_id,
            accepted,
            operation,
            digest,
            source_delivered: false,
            destination_delivered: false,
        };
        for (is_destination, endpoint, id, grant) in [
            (
                false,
                &stored.accepted.source,
                request.operation_id,
                request.source.grant_id,
            ),
            (
                true,
                &stored.accepted.destination,
                destination_operation_id,
                request.destination.grant_id,
            ),
        ] {
            sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id,kind) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,1,$13,$14,$15,$16,$17,'transfer')")
                .bind(actor.owner_id).bind(id).bind(actor.auth_session_id).bind(endpoint.auth).bind(endpoint.incarnation).bind(grant)
                .bind(serde_json::to_value(&stored.accepted)?).bind(&stored.digest).bind(serde_json::to_value(&stored.operation)?).bind(sql_execution(&stored.operation,is_destination))
                .bind(request.expires_at).bind(now+Duration::days(commands::RETENTION_DAYS)).bind(corpus.server_id()).bind(controller.device).bind(controller.client).bind(endpoint.device_session).bind(endpoint.client).execute(&mut *tx).await?;
        }
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn connected_transfer_receipt(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        if ![
            stored.accepted.controller,
            stored.accepted.source.auth,
            stored.accepted.destination.auth,
        ]
        .contains(&actor.auth_session_id)
        {
            return Err(CompanionError::NotFound);
        }
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if stored
            .operation
            .expire(Self::now(&mut tx).await?)
            .map_err(admission)?
        {
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn connected_transfer_delivered(
        &self,
        actor: CompanionActor,
        id: Uuid,
        request: AcknowledgeDelivery,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let stored = Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        let endpoint = if id == stored.accepted.request.operation_id {
            &stored.accepted.source
        } else {
            &stored.accepted.destination
        };
        Self::transfer_endpoint(&mut tx, actor, endpoint).await?;
        if request.payload_digest != stored.digest {
            return Err(CompanionError::Conflict("delivery_digest_changed"));
        }
        sqlx::query("UPDATE companion_connected_operations SET delivered=true WHERE owner_id=$1 AND id=$2 AND kind='transfer'")
            .bind(actor.owner_id).bind(id).execute(&mut *tx).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn connected_transfer_events(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        incarnation: Uuid,
        after: u64,
    ) -> Result<TransferEventPage> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let after = i64::try_from(after)
            .map_err(|_| CompanionError::Invalid("invalid_cursor"))?;
        let rows = sqlx::query("SELECT e.sequence,e.operation_id FROM companion_connected_events e JOIN companion_connected_operations o ON o.owner_id=e.owner_id AND o.id=e.operation_id WHERE e.owner_id=$1 AND e.incarnation=$2 AND e.sequence>$3 AND o.kind='transfer' ORDER BY e.sequence LIMIT 65")
            .bind(actor.owner_id).bind(incarnation).bind(after).fetch_all(&mut *tx).await?;
        let more = rows.len() > 64;
        let mut events = Vec::new();
        let mut next = after as u64;
        for row in rows.into_iter().take(64) {
            let id: Uuid = row.try_get("operation_id")?;
            let stored =
                Self::load_transfer(&mut tx, actor.owner_id, id).await?;
            let endpoint = if id == stored.accepted.request.operation_id {
                &stored.accepted.source
            } else {
                &stored.accepted.destination
            };
            Self::transfer_endpoint(&mut tx, actor, endpoint).await?;
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            next = row.try_get::<i64, _>("sequence")? as u64;
            events.push(TransferEvent {
                sequence: next,
                delivery: TransferDelivery {
                    endpoint_operation_id: id,
                    payload_digest: stored.digest,
                    request: stored.accepted.request,
                    receipt: stored.operation.receipt,
                },
            });
        }
        Self::finish(tx, actor).await?;
        Ok(TransferEventPage {
            events,
            next_sequence: next,
            more,
        })
    }

    pub async fn authorize_connected_transfer_source(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: AuthorizeTransferSource,
    ) -> Result<TransferReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        Self::transfer_endpoint(&mut tx, actor, &stored.accepted.source)
            .await?;
        if stored.operation.source_authorization.as_ref() == Some(&packet) {
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(TransferReply::Facts { receipt });
        }
        if !self.connected_transfers_enabled || !stored.source_delivered {
            return Err(CompanionError::Conflict("delivery_required"));
        }
        if stored.operation.request.version == RELIABLE_TRANSFER_VERSION
            && stored.operation.destination_readiness.is_none()
        {
            return Err(transfer_blocker(
                &stored,
                true,
                "destination_readiness_required",
                vec![PlaybackRecoveryAction::WaitForDestinationClosure],
            ));
        }
        let (source, _, expires) = self
            .transfer_pair_authority(&mut tx, actor, corpus, &stored)
            .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        packet.snapshot.admit_after(&latest).map_err(admission)?;
        let repository = self
            .transfer_preflight(&mut tx, corpus, &stored.accepted)
            .await?;
        let context = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            packet
                .snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await?;
        repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                source.client_device_id,
                &context,
            )
            .await
            .map_err(domain_failure)?;
        let permit = stored
            .operation
            .authorize_source(
                packet,
                Uuid::now_v7(),
                Self::now(&mut tx).await?,
                expires,
            )
            .map_err(admission)?;
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(match permit {
            Some(permit) => TransferReply::Quiesce { receipt, permit },
            None => TransferReply::Facts { receipt },
        })
    }

    pub async fn observe_connected_transfer_source(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: QuiescedTransferSource,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        let source =
            Self::transfer_endpoint(&mut tx, actor, &stored.accepted.source)
                .await?;
        if stored.operation.source_quiescence.as_ref() == Some(&packet) {
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        let overtaken = packet
            .snapshot
            .superseded_native_observation_by(&latest)
            .map_err(admission)?;
        if overtaken {
            let opted_in: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2 AND registration->>'passive_quiescence_version'='1')")
                .bind(actor.owner_id).bind(source.incarnation).fetch_one(&mut *tx).await?;
            let same_position = packet
                .snapshot
                .position
                .as_ref()
                .zip(latest.position.as_ref())
                .is_some_and(|(reported, current)| {
                    reported.position_ms == current.position_ms
                        && reported.duration_ms == current.duration_ms
                });
            let session = stored
                .operation
                .logical_session
                .as_ref()
                .ok_or(CompanionError::Conflict("session_owner_changed"))?;
            let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_active_sessions a JOIN companion_playback_sessions s ON s.owner_id=a.owner_id AND s.id=a.session_id WHERE a.owner_id=$1 AND a.incarnation=$2 AND s.id=$3 AND s.owner_incarnation=$2 AND s.owner_client_device_id=$4 AND s.ownership_revision=$5)")
                .bind(actor.owner_id).bind(source.incarnation).bind(session.id).bind(source.client_device_id).bind(session.ownership_revision as i64).fetch_one(&mut *tx).await?;
            if !opted_in
                || !owned
                || packet.snapshot.fence != latest.fence
                || packet.snapshot.context != latest.context
                || packet.snapshot.state != RuntimeState::Paused
                || latest.state != RuntimeState::Paused
                || !same_position
            {
                return Err(CompanionError::Conflict("context_changed"));
            }
        } else {
            packet.snapshot.admit_after(&latest).map_err(admission)?;
        }
        let repository = self
            .transfer_preflight(&mut tx, corpus, &stored.accepted)
            .await?;
        let context = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            packet
                .snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await?;
        repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                source.client_device_id,
                &context,
            )
            .await
            .map_err(domain_failure)?;
        if stored
            .operation
            .observe_source(packet.clone(), Self::now(&mut tx).await?)
            .map_err(admission)?
        {
            // Settle the exact original execution/drain/checkpoint fact without
            // republishing a historical native snapshot over current telemetry.
            if !overtaken {
                Self::write_connected_snapshot_on(
                    &mut tx,
                    actor.owner_id,
                    source.incarnation,
                    &packet.snapshot,
                )
                .await?;
            }
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn prepare_connected_transfer_destination(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: PrepareTransferDestination,
    ) -> Result<TransferReply> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        Self::transfer_endpoint(&mut tx, actor, &stored.accepted.destination)
            .await?;
        if let Some(old) = &stored.operation.destination_preparation {
            if old != &packet {
                return Err(CompanionError::Conflict("domain_phase_changed"));
            }
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(TransferReply::Facts { receipt });
        }
        if !self.connected_transfers_enabled || !stored.destination_delivered {
            return Err(CompanionError::Conflict("delivery_required"));
        }
        let (source, destination, expires) = self
            .transfer_pair_authority(&mut tx, actor, corpus, &stored)
            .await?;
        let source_witness =
            stored.operation.source_quiescence.clone().ok_or(
                CompanionError::Conflict("source_quiescence_required"),
            )?;
        let source_latest =
            Self::snapshot_on(&mut tx, actor.owner_id, source.incarnation)
                .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, destination.incarnation)
                .await?;
        source_latest
            .admit_after(&source_witness.snapshot)
            .map_err(admission)?;
        if source_latest.fence != source_witness.snapshot.fence
            || source_latest
                .position
                .as_ref()
                .map(|p| (p.position_ms, p.duration_ms))
                != source_witness
                    .snapshot
                    .position
                    .as_ref()
                    .map(|p| (p.position_ms, p.duration_ms))
            || source_latest.state != RuntimeState::Paused
            || latest.fence
                != stored
                    .operation
                    .destination_readiness
                    .as_ref()
                    .map(|r| &r.runtime.fence)
                    .unwrap_or(
                        &stored.accepted.request.destination.expected.fence,
                    )
                    .clone()
            || latest.context.is_some()
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        packet.runtime.admit_after(&latest).map_err(admission)?;
        if !queue_support(&packet.runtime, &stored.accepted.source_queue) {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        let repository = self
            .transfer_preflight(&mut tx, corpus, &stored.accepted)
            .await?;
        let expected = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            source_witness
                .snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await?;
        let actual = repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                source.client_device_id,
                &expected,
            )
            .await
            .map_err(domain_failure)?;
        Self::idle_selected_authority(
            &mut tx,
            actor,
            corpus,
            &destination,
            &packet.runtime,
            &Action::PlaySelected {
                target: target(
                    source_witness.snapshot.context.as_ref().unwrap(),
                ),
                placement: Placement::Now,
            },
        )
        .await?;
        let mut source_queue = Self::load_connected_queue(
            &mut tx,
            actor.owner_id,
            source.incarnation,
        )
        .await?;
        let mut destination_queue = Self::load_connected_queue(
            &mut tx,
            actor.owner_id,
            destination.incarnation,
        )
        .await?;
        let source_revision = source_queue.snapshot().revision;
        let destination_revision = destination_queue.snapshot().revision;
        if stored
            .operation
            .reliable_intent
            .as_ref()
            .is_some_and(|i| i.replacement.is_some())
        {
            destination_queue
                .park_for_replacement(destination_revision)
                .map_err(admission)?;
        }
        let heartbeat = match source_witness.heartbeat {
            IdentifiedObservation::Ordinary { request } => {
                ProgressIdentity::Ordinary {
                    request,
                    receipt: None,
                }
            }
            IdentifiedObservation::FiniteChannel { request } => {
                ProgressIdentity::Finite {
                    request,
                    receipt: None,
                }
            }
            IdentifiedObservation::PersonalChannel { request } => {
                ProgressIdentity::Personal {
                    request,
                    receipt: None,
                }
            }
        };
        if stored.operation.logical_session.is_none() {
            stored.operation.logical_session = Some(
                Self::ensure_playback_session(
                    &mut tx,
                    actor.owner_id,
                    &source,
                    source_witness.snapshot.context.as_ref().ok_or(
                        CompanionError::Conflict("unsupported_context"),
                    )?,
                    source_revision,
                )
                .await?,
            );
        }
        let request = TransferRequest {
            command_id: Uuid::now_v7(),
            source_device_id: source.client_device_id,
            destination_device_id: destination.client_device_id,
            expected: actual,
            quiescent_heartbeat: heartbeat,
            retained_continuation: source_queue
                .retained_token_id()
                .map(|token_id| ContinuationRef { token_id }),
        };
        let PhaseOutcome::Applied {
            receipt,
            prepared: Some(prepared),
        } = self
            .apply_connected_domain_phase(
                &mut tx,
                corpus,
                stored.accepted.request.operation_id,
                &request,
                None,
                ChannelNegotiation {
                    collection_source_version: Some(1),
                    personal_channels_version: Some(1),
                },
            )
            .await?
        else {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        };
        let acknowledged_context = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            &prepared.context(),
        )
        .await?;
        repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                destination.client_device_id,
                &acknowledged_context,
            )
            .await
            .map_err(domain_failure)?;
        let successor = match (
            receipt.continuation,
            source_queue.snapshot().continuation,
        ) {
            (Some(token), Some(context)) => Some(RetainedContinuation {
                token_id: token.token_id,
                context,
            }),
            (None, None) => None,
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_fact_changed",
                ));
            }
        };
        let destination_transfer_revision =
            destination_queue.snapshot().revision;
        source_queue
            .transfer_to(
                source_revision,
                &mut destination_queue,
                destination_transfer_revision,
                successor,
            )
            .map_err(admission)?;
        let session = stored
            .operation
            .logical_session
            .as_mut()
            .ok_or(CompanionError::Conflict("session_facts_unavailable"))?;
        session.ownership_revision = session
            .ownership_revision
            .checked_add(1)
            .ok_or(CompanionError::Capacity)?;
        session.owner_client_device_id = destination.client_device_id;
        session.owner_incarnation = destination.incarnation;
        session.context = prepared.context();
        session.queue_revision = destination_queue.snapshot().revision;
        Self::save_playback_session(&mut tx, actor.owner_id, session).await?;
        if let Some(facts) = &mut stored.operation.receipt.reliable {
            facts.session = session.clone();
        }
        let permit = stored
            .operation
            .prepare_destination(
                packet.clone(),
                prepared,
                Uuid::now_v7(),
                source_queue.snapshot().revision,
                destination_queue.snapshot().revision,
                Self::now(&mut tx).await?,
                expires,
            )
            .map_err(admission)?;
        Self::save_connected_queue(
            &mut tx,
            actor.owner_id,
            source.incarnation,
            source_revision,
            &source_queue,
        )
        .await?;
        Self::save_connected_queue(
            &mut tx,
            actor.owner_id,
            destination.incarnation,
            destination_revision,
            &destination_queue,
        )
        .await?;
        Self::write_connected_snapshot_on(
            &mut tx,
            actor.owner_id,
            destination.incarnation,
            &packet.runtime,
        )
        .await?;
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(TransferReply::Prepare { receipt, permit })
    }

    pub async fn observe_connected_transfer_destination(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ObservedCommand,
    ) -> Result<TransferReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        let destination = Self::transfer_endpoint(
            &mut tx,
            actor,
            &stored.accepted.destination,
        )
        .await?;
        if !stored
            .operation
            .observe_destination(report.clone())
            .map_err(admission)?
        {
            Self::transfer_content(&mut tx, corpus, &stored).await?;
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        let source_queue = Self::queue_preflight(
            &mut tx,
            actor.owner_id,
            stored.accepted.source.incarnation,
        )
        .await?;
        let destination_queue = Self::queue_preflight(
            &mut tx,
            actor.owner_id,
            destination.incarnation,
        )
        .await?;
        let mut ids =
            channels(stored.accepted.request.source.expected.context.as_ref());
        ids.extend(channels(report.snapshot.context.as_ref()));
        let repository = PostgresChannelRepository::new(self.pool.clone());
        repository
            .lock_connected_sources_in_transaction(
                &mut tx,
                corpus,
                &ids,
                &tokens(&source_queue, &destination_queue),
            )
            .await
            .map_err(domain_failure)?;
        let context = Self::domain_context_on(
            &mut tx,
            actor.owner_id,
            report
                .snapshot
                .context
                .as_ref()
                .ok_or(CompanionError::Conflict("unsupported_context"))?,
        )
        .await?;
        repository
            .current_domain_context_in_transaction(
                &mut tx,
                corpus,
                destination.client_device_id,
                &context,
            )
            .await
            .map_err(domain_failure)?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, destination.incarnation)
                .await?;
        if report.snapshot.fence != latest.fence {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let publish = if report
            .snapshot
            .superseded_native_observation_by(&latest)
            .map_err(admission)?
        {
            false
        } else if report.snapshot.uses_native_order_with(&latest) {
            report
                .snapshot
                .admit_native_order_after(&latest)
                .map_err(admission)?;
            if latest.context.is_some() {
                report.snapshot.admit_after(&latest).map_err(admission)?
            } else {
                report.snapshot.observed_after(&latest)
            }
        } else if report.snapshot.sequence > latest.sequence {
            if latest.context.is_some() {
                report.snapshot.admit_after(&latest).map_err(admission)?;
            }
            true
        } else {
            latest.admit_after(&report.snapshot).map_err(admission)?;
            false
        };
        if let Some(progress) = &report.progress {
            let (
                Some(PlaybackContext::Ordinary { binding }),
                IdentifiedObservation::Ordinary { request },
            ) = (&report.snapshot.context, progress)
            else {
                return Err(CompanionError::Conflict(
                    "unsupported_linked_observation",
                ));
            };
            if &request.binding != binding
                || request.terminal
                    != crate::domain::watch::OrdinaryViewingTerminal::Heartbeat
                || report.snapshot.position.as_ref().is_none_or(|p| {
                    p.position_ms != request.position_ms
                        || p.duration_ms != request.duration_ms
                })
            {
                return Err(CompanionError::Conflict("observation_mismatch"));
            }
            if Self::capture_connected_phase(
                &mut tx,
                actor.owner_id,
                stored.accepted.destination_operation_id,
                request,
            )
            .await?
            .is_none()
            {
                let receipt = crate::database::repositories::watch_status::ledger::observe_ordinary_viewing_in_transaction(&mut tx, corpus, destination.client_device_id, binding.viewing_id, request)
                    .await.map_err(commands::domain_error)?;
                Self::complete_connected_phase(
                    &mut tx,
                    actor.owner_id,
                    stored.accepted.destination_operation_id,
                    request,
                    &receipt,
                )
                .await?;
            }
        }
        if publish {
            Self::write_connected_snapshot_on(
                &mut tx,
                actor.owner_id,
                destination.incarnation,
                &report.snapshot,
            )
            .await?;
        }
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
}
