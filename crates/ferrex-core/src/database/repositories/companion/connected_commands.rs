//! Consequential playback operations and historical control receipts.
//! Fresh ordinary controls use the live connection exclusively.
use super::*;
use crate::api::types::channels::ChannelMode;
use crate::database::repositories::watch_status::{
    PostgresWatchStatusRepository, ledger,
};
use crate::domain::{
    companion::connected::ConnectedOperation, content_access::AuthorizedCorpus,
};
use sha2::{Digest, Sha256};

pub(super) const RETENTION_DAYS: i64 = 7;
pub(super) const MAX_OPERATIONS: i64 = 4096;
pub(super) const MAX_ACTIVE: i64 = 64;

#[path = "connected_selected_start.rs"]
mod selected_start;

#[path = "connected_ordinary_replacement.rs"]
mod ordinary_replacement;

#[path = "connected_channel_next.rs"]
mod channel_next;
#[path = "connected_channel_source.rs"]
mod channel_source;

#[path = "connected_channel_controls.rs"]
mod channel_controls;

#[path = "connected_next_episode.rs"]
mod next_episode;

#[path = "connected_playback_recovery.rs"]
mod playback_recovery;
#[path = "connected_transfer_resume.rs"]
mod transfer_resume;

#[path = "connected_queued_entry.rs"]
mod queued_entry;

#[path = "connected_queue_carry.rs"]
mod queue_carry;

#[path = "connected_queued_recovery.rs"]
mod queued_recovery;

#[path = "connected_queue_resume.rs"]
mod queue_resume;

#[path = "connected_channel_recovery.rs"]
mod channel_recovery;

#[path = "connected_channel_start.rs"]
mod channel_start;

struct StoredCommand {
    controller: Uuid,
    receiver: Uuid,
    incarnation: Uuid,
    digest: String,
    delivered: bool,
    operation: ConnectedOperation,
}
pub(super) fn execution_name(execution: Execution) -> &'static str {
    match execution {
        Execution::Pending => "pending",
        Execution::Authorized => "authorized",
        Execution::Observed => "observed",
        Execution::FailedBeforeEffect => "failed_before_effect",
        Execution::Unknown => "unknown",
        Execution::Cancelled => "cancelled",
        Execution::Superseded => "superseded",
        Execution::Expired => "expired",
    }
}
pub(super) fn domain_error(error: crate::error::MediaError) -> CompanionError {
    use crate::error::MediaError;
    match error {
        MediaError::NotFound(_) => CompanionError::NotFound,
        MediaError::Conflict(code)
            if code == "watch_state_initialization_required" =>
        {
            CompanionError::Conflict("watch_state_initialization_required")
        }
        MediaError::Conflict(_) | MediaError::InvalidMedia(_) => {
            CompanionError::Conflict("context_changed")
        }
        other => CompanionError::Channel(other),
    }
}
impl PostgresCompanionRepository {
    /// In-process integration policy, never deserialized from a request. Root
    /// enables only concrete service+receiver paths; new() always remains off.
    pub fn with_connected_controls(
        mut self,
        actions: &[ActionKind],
    ) -> Result<Self> {
        let pure = [
            ActionKind::Play,
            ActionKind::Pause,
            ActionKind::Seek,
            ActionKind::SetVolume,
            ActionKind::SetMuted,
            ActionKind::SelectAudio,
            ActionKind::SelectSubtitle,
        ];
        if actions
            .iter()
            .enumerate()
            .any(|(i, a)| !pure.contains(a) || actions[..i].contains(a))
        {
            return Err(CompanionError::Invalid("unsupported_action"));
        }
        self.connected_controls = actions.to_vec();
        Ok(self)
    }
    pub(super) fn control_support(&self) -> ReceiverCapabilities {
        let mut actions = self.connected_controls.clone();
        if self.connected_next_episode {
            actions.push(ActionKind::NextEpisode);
        }
        if self.connected_channel_next {
            actions.extend([ActionKind::NextItem, ActionKind::NextTurn]);
        }
        if self.connected_transfers_enabled {
            actions.push(ActionKind::Transfer);
        }
        if self.connected_idle_starts
            || self.connected_ordinary_replacements
            || self.connected_channel_starts
            || self.connected_channel_replacements
        {
            actions.push(ActionKind::PlaySelected);
        }
        if self.connected_queue_enabled {
            if !actions.contains(&ActionKind::PlaySelected) {
                actions.push(ActionKind::PlaySelected);
            }
            actions.extend([ActionKind::QueueRemove, ActionKind::QueueMove]);
        }
        ReceiverCapabilities {
            contexts: if self.connected_queue_enabled
                || self.connected_channel_starts
                || self.connected_channel_replacements
                || self.connected_channel_controls
                || self.connected_transfers_enabled
                || self.connected_channel_next
            {
                vec![
                    ContextKind::Ordinary,
                    ContextKind::FiniteChannel,
                    ContextKind::PersonalChannel,
                ]
            } else {
                vec![ContextKind::Ordinary]
            },
            actions,
        }
    }
    pub(super) async fn connected_actions_for_snapshot(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        snapshot: &ReceiverSnapshot,
    ) -> Result<Vec<ActionKind>> {
        // This is the existing read-only queue preflight, without queue/token or
        // watch mutation. Missing evidence never means an empty destination.
        let queue = if self.connected_queue_enabled
            || self.connected_transfers_enabled
            || self.connected_next_episode
            || self.connected_channel_next
        {
            match Self::queue_preflight(tx, owner, snapshot.fence.incarnation)
                .await
            {
                Ok(queue) => Some(queue.snapshot()),
                Err(CompanionError::Conflict("queue_evidence_unavailable")) => {
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let queue_ready = queue.as_ref().is_some_and(|q| !q.boundary_pending);
        let empty_queue = queue.as_ref().is_some_and(|q| {
            !q.boundary_pending
                && q.entries.is_empty()
                && q.continuation.is_none()
        });
        let active = matches!(
            snapshot.state,
            RuntimeState::Playing | RuntimeState::Paused
        );
        // Ordinary capabilities belong to the live snapshot. This projection
        // advertises only operations this durable endpoint can admit.
        let mut actions = vec![];
        if self.connected_transfers_enabled
            && queue_ready
            && (snapshot.context.is_some() && active
                || snapshot.context.is_none()
                    && snapshot.state == RuntimeState::Idle
                    && empty_queue)
        {
            actions.push(ActionKind::Transfer);
        }
        if ((self.connected_idle_starts
            && snapshot
                .capabilities
                .contexts
                .contains(&ContextKind::Ordinary))
            || (self.connected_channel_starts
                && snapshot.capabilities.contexts.iter().any(|kind| {
                    matches!(
                        kind,
                        ContextKind::FiniteChannel
                            | ContextKind::PersonalChannel
                    )
                })))
            && snapshot.context.is_none()
            && snapshot.state == RuntimeState::Idle
        {
            actions.push(ActionKind::PlaySelected);
        }
        if self.connected_queue_enabled
            && queue_ready
            && (snapshot.context.is_some()
                || snapshot.state == RuntimeState::Idle)
        {
            // Queue edits do not require an ordinary target load. The final
            // intersection still requires each actual endpoint/native claim.
            actions.extend([ActionKind::QueueMove, ActionKind::QueueRemove]);
            if snapshot
                .capabilities
                .contexts
                .contains(&ContextKind::Ordinary)
                && [
                    ActionKind::PlaySelected,
                    ActionKind::QueueMove,
                    ActionKind::QueueRemove,
                ]
                .iter()
                .all(|action| snapshot.capabilities.actions.contains(action))
                && !actions.contains(&ActionKind::PlaySelected)
            {
                actions.push(ActionKind::PlaySelected);
            }
        }
        if self.connected_ordinary_replacements
            && matches!(
                snapshot.context,
                Some(PlaybackContext::Ordinary { .. })
            )
            && matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
            && !actions.contains(&ActionKind::PlaySelected)
        {
            actions.push(ActionKind::PlaySelected);
        }
        if self.connected_channel_replacements
            && matches!(
                snapshot.context,
                Some(
                    PlaybackContext::FiniteChannel { .. }
                        | PlaybackContext::PersonalChannel { .. }
                )
            )
            && matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
            && !actions.contains(&ActionKind::PlaySelected)
        {
            actions.push(ActionKind::PlaySelected);
        }
        if self.connected_next_episode
            && empty_queue
            && matches!(snapshot.context, Some(PlaybackContext::Ordinary { ref binding }) if matches!(binding.media_id, ferrex_model::MediaID::Episode(_)))
            && matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
        {
            actions.push(ActionKind::NextEpisode);
        }
        if self.connected_channel_next
            && empty_queue
            && matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
        {
            match snapshot.context {
                Some(PlaybackContext::FiniteChannel { .. }) => {
                    actions.push(ActionKind::NextItem)
                }
                Some(PlaybackContext::PersonalChannel { .. }) => {
                    actions.push(ActionKind::NextTurn)
                }
                _ => {}
            }
        }
        actions.retain(|action| snapshot.capabilities.actions.contains(action));
        Ok(actions)
    }
    pub(super) async fn connected_command_tx(
        &self,
        actor: CompanionActor,
    ) -> Result<Tx<'_>> {
        let mut tx = self.pool.begin().await?;
        // Identical to source_command_transaction, before the first query.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        Self::begin_on(tx, actor).await
    }
    /// One guarded native-state writer. Operation-specific authority and HTTP
    /// replay admission remain with their owners; none may bypass native order.
    pub(super) async fn write_connected_snapshot_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
        snapshot: &ReceiverSnapshot,
    ) -> Result<()> {
        snapshot.validate().map_err(admission)?;
        if snapshot.fence.incarnation != incarnation {
            return Err(CompanionError::Invalid("receiver_identity_mismatch"));
        }
        let previous: Option<Value> = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(owner).bind(incarnation).fetch_optional(&mut **tx).await?;
        let mut canonical = snapshot.clone();
        if let Some(previous) = previous {
            let previous: ReceiverSnapshot = serde_json::from_value(previous)?;
            snapshot
                .admit_native_revision_after(&previous)
                .map_err(admission)?;
            if snapshot.native_observation_revision.is_some() {
                snapshot
                    .admit_native_order_after(&previous)
                    .map_err(admission)?;
                // Each accepted native publication is a fresh attestation,
                // including unchanged Paused frames. HTTP exact retries return
                // before this writer; they never refresh subscriber freshness.
                canonical.sequence = previous
                    .sequence
                    .checked_add(1)
                    .filter(|sequence| *sequence <= i64::MAX as u64)
                    .ok_or(CompanionError::Capacity)?;
            }
        } else if snapshot.native_observation_revision.is_some() {
            canonical.sequence = 1;
        }
        sqlx::query("INSERT INTO companion_connected_states(owner_id,incarnation,sequence,snapshot) VALUES($1,$2,$3,$4) ON CONFLICT(owner_id,incarnation) DO UPDATE SET sequence=EXCLUDED.sequence,snapshot=EXCLUDED.snapshot,updated_at=clock_timestamp()")
            .bind(owner).bind(incarnation).bind(canonical.sequence as i64).bind(serde_json::to_value(&canonical)?).execute(&mut **tx).await?;
        Ok(())
    }

    pub(super) async fn snapshot_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<ReceiverSnapshot> {
        let value: Value = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(owner).bind(incarnation).fetch_optional(&mut **tx).await?.ok_or(CompanionError::Conflict("receiver_state_unavailable"))?;
        let snapshot: ReceiverSnapshot = serde_json::from_value(value)?;
        let epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(owner).bind(incarnation).fetch_one(&mut **tx).await?;
        if snapshot.fence.control_epoch != epoch as u64 {
            return Err(CompanionError::Conflict("context_changed"));
        }
        Ok(snapshot)
    }
    async fn ordinary_control_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        fresh: bool,
    ) -> Result<()> {
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        snapshot.validate().map_err(admission)?;
        let Some(PlaybackContext::Ordinary { binding }) = &snapshot.context
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        // Establish mode before corpus/source/watch locks, even for an ordinary
        // context. A target-owned active channel cannot be controlled as ordinary.
        let mode: Option<Value> = sqlx::query_scalar(
            "SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE",
        )
        .bind(actor.owner_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(mode) = mode {
            let mode: ChannelMode = serde_json::from_value(mode)?;
            if mode.device_id == Some(receiver.client_device_id)
                && mode.active_channel_id.is_some()
            {
                return Err(CompanionError::Conflict("context_changed"));
            }
        }
        let current = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, actor.owner_id)
            .await.map_err(domain_error)?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(CompanionError::NotFound);
        }
        PostgresWatchStatusRepository::lock_watch_account(tx, actor.owner_id)
            .await
            .map_err(domain_error)?;
        if fresh {
            ledger::require_ready_on(tx, actor.owner_id)
                .await
                .map_err(domain_error)?;
        }
        let (_, key) = ledger::resolve_on(tx, corpus, binding.media_id)
            .await
            .map_err(domain_error)?;
        if key != binding.canonical_media_key {
            return Err(CompanionError::Conflict("context_changed"));
        }
        self.connected_context(
            tx,
            actor.owner_id,
            receiver,
            snapshot.context.as_ref(),
        )
        .await
    }
    async fn load_command(
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<StoredCommand> {
        let row = sqlx::query("SELECT controller_session_id,receiver_session_id,incarnation,digest,delivered,document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 AND kind='command'")
            .bind(owner).bind(id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        Ok(StoredCommand {
            controller: row.try_get("controller_session_id")?,
            receiver: row.try_get("receiver_session_id")?,
            incarnation: row.try_get("incarnation")?,
            digest: row.try_get("digest")?,
            delivered: row.try_get("delivered")?,
            operation: serde_json::from_value(row.try_get("document")?)?,
        })
    }
    async fn save_command(
        tx: &mut Tx<'_>,
        owner: Uuid,
        stored: &StoredCommand,
    ) -> Result<()> {
        let id = stored.operation.receipt().operation_id;
        sqlx::query("UPDATE companion_connected_operations o SET document=$3,execution=CASE WHEN companion_execution_authority_retired(o) THEN 'superseded' ELSE $4 END,delivered=$5 WHERE owner_id=$1 AND id=$2")
            .bind(owner).bind(id).bind(serde_json::to_value(&stored.operation)?).bind(execution_name(stored.operation.receipt().execution)).bind(stored.delivered).execute(&mut **tx).await?;
        let sequence: i64 = sqlx::query_scalar("INSERT INTO companion_connected_sequences(owner_id,sequence) VALUES($1,1) ON CONFLICT(owner_id) DO UPDATE SET sequence=companion_connected_sequences.sequence+1 RETURNING sequence")
            .bind(owner).fetch_one(&mut **tx).await?;
        sqlx::query("INSERT INTO companion_connected_events(owner_id,sequence,incarnation,operation_id) VALUES($1,$2,$3,$4)")
            .bind(owner).bind(sequence).bind(stored.incarnation).bind(id).execute(&mut **tx).await?;
        Ok(())
    }
    async fn refresh_command(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        stored: &mut StoredCommand,
    ) -> Result<()> {
        let before = stored.operation.receipt().sequence;
        stored
            .operation
            .expire(Self::now(tx).await?)
            .map_err(admission)?;
        if matches!(
            stored.operation.receipt().execution,
            Execution::Pending | Execution::Authorized | Execution::Unknown
        ) {
            let controller = CompanionActor {
                owner_id: actor.owner_id,
                auth_session_id: stored.controller,
            };
            let authority = self
                .connected_grant_on(
                    tx,
                    controller,
                    stored.operation.request().grant_id,
                )
                .await;
            match authority {
                Ok(grant) => {
                    let current = Self::snapshot_on(
                        tx,
                        actor.owner_id,
                        stored.incarnation,
                    )
                    .await;
                    match current {
                        Ok(snapshot)
                            if &snapshot.fence
                                == stored.operation.current_fence() => {}
                        Ok(_) => {
                            stored
                                .operation
                                .invalidate(true)
                                .map_err(admission)?;
                        }
                        Err(
                            CompanionError::Conflict(_)
                            | CompanionError::NotFound,
                        ) => {
                            stored
                                .operation
                                .invalidate(true)
                                .map_err(admission)?;
                        }
                        Err(error) => return Err(error),
                    }
                    if grant.target_incarnation != stored.incarnation
                        || grant.revision
                            != stored.operation.request().grant_revision
                    {
                        stored
                            .operation
                            .invalidate(false)
                            .map_err(admission)?;
                    }
                }
                Err(
                    CompanionError::Conflict(_)
                    | CompanionError::Unauthorized
                    | CompanionError::Ineligible
                    | CompanionError::NotFound,
                ) => {
                    stored.operation.invalidate(false).map_err(admission)?;
                }
                Err(error) => return Err(error),
            }
        }
        if before != stored.operation.receipt().sequence {
            Self::save_command(tx, actor.owner_id, stored).await?;
        }
        Ok(())
    }
    fn command_visible(
        actor: CompanionActor,
        command: &StoredCommand,
    ) -> Result<()> {
        if actor.auth_session_id != command.controller
            && actor.auth_session_id != command.receiver
        {
            return Err(CompanionError::NotFound);
        }
        Ok(())
    }
    async fn command_content(
        tx: &mut Tx<'_>,
        owner: Uuid,
        command: &StoredCommand,
    ) -> Result<()> {
        if command.operation.request().expected.context.is_none()
            && matches!(
                command.operation.request().action,
                Action::SetVolume { .. } | Action::SetMuted { .. }
            )
        {
            return Ok(());
        }
        if let Action::PlaySelected {
            target,
            placement: Placement::Now,
        } = &command.operation.request().action
        {
            let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, owner)
                .await.map_err(domain_error)?;
            Self::typed_queue_target(tx, &corpus, target).await?;
            return Ok(());
        }
        let media = command
            .operation
            .request()
            .expected
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_context"))?
            .media_id();
        let allowed: bool =
            sqlx::query_scalar("SELECT content_account_can_read_media($1,$2)")
                .bind(owner)
                .bind(media.as_uuid())
                .fetch_one(&mut **tx)
                .await?;
        if !allowed {
            return Err(CompanionError::NotFound);
        }
        Ok(())
    }
    pub async fn submit_connected_command(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitCommand,
    ) -> Result<CommandReceipt> {
        self.submit_connected_command_negotiated(actor, corpus, request, None)
            .await
    }
    /// Recovery detail opt-in belongs to the controller request, independently
    /// of whether that controller also owns a native receiver process.
    pub async fn submit_connected_command_negotiated(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitCommand,
        reliable_transfer_version: Option<u16>,
    ) -> Result<CommandReceipt> {
        if reliable_transfer_version
            .is_some_and(|v| v != RELIABLE_TRANSFER_VERSION)
        {
            return Err(CompanionError::Conflict("unsupported_protocol"));
        }
        let mut tx = self.connected_command_tx(actor).await?;
        let receipt = self
            .submit_connected_command_on(
                &mut tx,
                actor,
                corpus,
                request,
                reliable_transfer_version,
            )
            .await?;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    /// Shared admission boundary for ordinary and explicitly separate starts.
    /// The caller owns the account transaction, including consent/retirement.
    pub(in super::super) async fn submit_connected_command_on(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitCommand,
        reliable_transfer_version: Option<u16>,
    ) -> Result<CommandReceipt> {
        // A historical immutable request reconciles before current expiry/CAS.
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND id=$2)")
            .bind(actor.owner_id).bind(request.operation_id).fetch_one(&mut **tx).await?;
        if exists {
            let mut stored =
                Self::load_command(tx, actor.owner_id, request.operation_id)
                    .await?;
            if stored.controller != actor.auth_session_id {
                return Err(CompanionError::NotFound);
            }
            Self::command_content(tx, actor.owner_id, &stored).await?;
            stored.operation.replay(&request).map_err(admission)?;
            self.refresh_command(tx, actor, &mut stored).await?;
            let receipt = stored.operation.receipt().clone();
            return Ok(receipt);
        }
        let queue_command = Self::is_connected_queue_action(&request.action);
        if matches!(
            request.action,
            Action::Play
                | Action::Pause
                | Action::Seek { .. }
                | Action::SetVolume { .. }
                | Action::SetMuted { .. }
                | Action::SelectAudio { .. }
                | Action::SelectSubtitle { .. }
        ) {
            return Err(CompanionError::Conflict("live_control_required"));
        }
        let channel_next =
            matches!(request.action, Action::NextItem | Action::NextTurn);
        let selected_start = matches!(
            request.action,
            Action::NextEpisode
                | Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
        );
        if (channel_next && !self.connected_channel_next)
            || (queue_command && !self.connected_queue_enabled)
            || (selected_start
                && !self.connected_idle_starts
                && !self.connected_ordinary_replacements
                && !self.connected_channel_starts
                && !self.connected_channel_replacements)
            || (!queue_command
                && !selected_start
                && !channel_next
                && self.connected_controls.is_empty())
        {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        if request.action == Action::NextEpisode && !self.connected_next_episode
        {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        // Reuse the existing companion timestamp-bound UUIDv7 convention, so
        // deleting expired retained rows cannot revive an ancient operation ID.
        let stamp = request
            .operation_id
            .get_timestamp()
            .filter(|_| request.operation_id.get_version_num() == 7)
            .and_then(|t| {
                let (seconds, nanos) = t.to_unix();
                DateTime::from_timestamp(i64::try_from(seconds).ok()?, nanos)
            })
            .ok_or(CompanionError::Invalid("operation_id_time_required"))?;
        if (stamp - request.issued_at)
            .num_milliseconds()
            .unsigned_abs()
            > 1000
        {
            return Err(CompanionError::Invalid("operation_id_time_mismatch"));
        }
        let grant =
            self.connected_grant_on(tx, actor, request.grant_id).await?;
        if grant.revision != request.grant_revision
            || grant.target_incarnation != request.expected.fence.incarnation
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        let receiver =
            Self::receiver(tx, actor.owner_id, grant.target_incarnation)
                .await?;
        // Immutable acceptance-time identities, captured before mode/watch locks.
        let controller_identity =
            Self::authority(tx, actor.owner_id, actor.auth_session_id).await?;
        let receiver_identity =
            Self::authority(tx, actor.owner_id, receiver.auth_session_id)
                .await?;
        if receiver_identity.device != receiver.device_session_id
            || receiver_identity.client != receiver.client_device_id
        {
            return Err(CompanionError::NotFound);
        }
        let snapshot =
            Self::snapshot_on(tx, actor.owner_id, grant.target_incarnation)
                .await?;
        // Account-wide active work is bounded by MAX_ACTIVE. Reconcile retired
        // incarnations too, so never-executable pending rows cannot pin quota.
        let pending: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companion_active_execution_claims WHERE owner_id=$1 AND kind='command' AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(actor.owner_id).fetch_all(&mut **tx).await?;
        for id in pending {
            let mut old = Self::load_command(tx, actor.owner_id, id).await?;
            self.refresh_command(tx, actor, &mut old).await?;
        }
        let busy = Self::has_active_execution(
            tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        if busy && !queue_command {
            return Err(Self::connected_busy_error(
                tx,
                actor,
                &receiver,
                reliable_transfer_version == Some(RELIABLE_TRANSFER_VERSION),
            )
            .await?);
        }
        Self::prune_connected_history(tx, actor.owner_id).await?;
        let (count, active) =
            Self::connected_operation_counts(tx, actor.owner_id).await?;
        if count >= MAX_OPERATIONS || (!queue_command && active >= MAX_ACTIVE) {
            return Err(CompanionError::Capacity);
        }
        // Establish queue evidence before the first durable operation is stored.
        // Registration and live control never enter this path.
        Self::load_connected_queue(tx, actor.owner_id, receiver.incarnation)
            .await?;
        let now_return = if selected_start {
            self.capture_connected_now_return(
                tx,
                corpus,
                &receiver,
                &snapshot,
                &request.action,
            )
            .await?
        } else {
            None
        };
        let next_episode = if request.action == Action::NextEpisode {
            Some(
                Self::capture_connected_next_episode(tx, corpus, &snapshot)
                    .await?,
            )
        } else {
            None
        };
        let selected_target = next_episode
            .as_ref()
            .map(|s| s.target.clone())
            .or_else(|| match &request.action {
                Action::PlaySelected { target, .. } => Some(target.clone()),
                _ => None,
            });
        let channel_selection = if selected_start
            && matches!(
                &request.action,
                Action::PlaySelected {
                    target: StartTarget::FiniteChannel { .. }
                        | StartTarget::PersonalChannel { .. },
                    ..
                }
            ) {
            if !self.connected_channel_starts {
                return Err(CompanionError::Conflict("unsupported_action"));
            }
            Some(
                self.capture_idle_channel_selection(
                    tx,
                    actor,
                    corpus,
                    &receiver,
                    &snapshot,
                    &request.action,
                )
                .await?,
            )
        } else {
            None
        };
        if selected_start
            && matches!(
                snapshot.context,
                Some(
                    PlaybackContext::FiniteChannel { .. }
                        | PlaybackContext::PersonalChannel { .. }
                )
            )
            && matches!(
                request.action,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia { .. },
                    ..
                }
            )
            && !self.connected_idle_starts
        {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        if selected_start && channel_selection.is_none() {
            if snapshot.context.is_some() {
                if !matches!(
                    snapshot.state,
                    RuntimeState::Playing | RuntimeState::Paused
                ) {
                    return Err(CompanionError::Conflict("context_changed"));
                }
                self.selected_source_authority(
                    tx, actor, corpus, &receiver, &snapshot,
                )
                .await?;
                Self::typed_queue_target(
                    tx,
                    corpus,
                    selected_target.as_ref().ok_or(
                        CompanionError::Conflict(
                            "domain_phase_evidence_unavailable",
                        ),
                    )?,
                )
                .await?;
            } else {
                if !self.connected_idle_starts {
                    return Err(CompanionError::Conflict("unsupported_action"));
                }
                Self::idle_selected_authority(
                    tx,
                    actor,
                    corpus,
                    &receiver,
                    &snapshot,
                    &request.action,
                )
                .await?;
            }
        } else if channel_selection.is_some() {
            // Selection captured after complete-source preflight above.
        } else if channel_next {
            self.preflight_connected_channel_next(
                tx, actor, corpus, &receiver, &snapshot, None,
            )
            .await?;
        } else if queue_command && snapshot.context.is_none() {
            self.idle_connected_queue_authority(
                tx, actor, corpus, &receiver, &snapshot,
            )
            .await?;
        } else if queue_command
            && matches!(
                snapshot.context,
                Some(
                    PlaybackContext::FiniteChannel { .. }
                        | PlaybackContext::PersonalChannel { .. }
                )
            )
        {
            self.connected_context(
                tx,
                actor.owner_id,
                &receiver,
                snapshot.context.as_ref(),
            )
            .await?;
        } else {
            self.connected_control_authority(
                tx,
                actor,
                corpus,
                &receiver,
                &snapshot,
                true,
                &request.action,
            )
            .await?;
        }
        let now = Self::now(tx).await?;
        let mut operation = ConnectedOperation::accept(
            request.clone(),
            &snapshot,
            &self.control_support(),
            now,
        )
        .map_err(admission)?;
        if let Some(selection) = next_episode {
            operation
                .capture_next_episode(selection)
                .map_err(admission)?;
        }
        if let Some(saved) = now_return {
            operation.capture_now_return(saved).map_err(admission)?;
        }
        if let Some(selection) = channel_selection {
            operation
                .capture_channel_selection(selection)
                .map_err(admission)?;
        }
        if queue_command {
            let (revision, entry_id) = Self::apply_connected_queue_action(
                tx,
                corpus,
                receiver.incarnation,
                &request,
            )
            .await?;
            operation
                .record_queue_fact(revision, entry_id)
                .map_err(admission)?;
        }
        let payload = serde_json::to_value(&request)?;
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
        sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until,endpoint_identity_version,origin_server_id,controller_device_session_id,controller_client_device_id,receiver_device_session_id,receiver_client_device_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$17,$10,$11,1,$12,$13,$14,$15,$16)")
            .bind(actor.owner_id).bind(request.operation_id).bind(actor.auth_session_id).bind(receiver.auth_session_id).bind(receiver.incarnation).bind(grant.grant_id)
            .bind(payload).bind(&digest).bind(serde_json::to_value(&operation)?).bind(request.expires_at).bind(now+Duration::days(RETENTION_DAYS))
            .bind(corpus.server_id()).bind(controller_identity.device).bind(controller_identity.client).bind(receiver_identity.device).bind(receiver_identity.client).bind(execution_name(operation.receipt().execution)).execute(&mut **tx).await?;
        let stored = StoredCommand {
            controller: actor.auth_session_id,
            receiver: receiver.auth_session_id,
            incarnation: receiver.incarnation,
            digest,
            delivered: false,
            operation,
        };
        Self::save_command(tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt().clone();
        Ok(receipt)
    }
    pub async fn connected_command_receipt(
        &self,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        Self::command_visible(actor, &stored)?;
        Self::command_content(&mut tx, actor.owner_id, &stored).await?;
        self.refresh_command(&mut tx, actor, &mut stored).await?;
        let result = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(result)
    }
    pub async fn connected_command_events(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        after: u64,
    ) -> Result<CommandEventPage> {
        let after = i64::try_from(after)
            .map_err(|_| CompanionError::Invalid("invalid_event_cursor"))?;
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let ids: Vec<Uuid>=sqlx::query_scalar("SELECT id FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2 AND kind='command' AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(actor.owner_id).bind(incarnation).fetch_all(&mut *tx).await?;
        for id in ids {
            let mut command =
                Self::load_command(&mut tx, actor.owner_id, id).await?;
            self.refresh_command(&mut tx, actor, &mut command).await?;
        }
        let rows=sqlx::query("SELECT e.sequence,e.operation_id FROM companion_connected_events e JOIN companion_connected_operations o ON o.owner_id=e.owner_id AND o.id=e.operation_id WHERE e.owner_id=$1 AND e.incarnation=$2 AND e.sequence>$3 AND o.kind='command' ORDER BY e.sequence LIMIT 64")
            .bind(actor.owner_id).bind(incarnation).bind(after).fetch_all(&mut *tx).await?;
        let mut next = after as u64;
        let mut events = vec![];
        for row in rows {
            let seq: i64 = row.try_get("sequence")?;
            next = seq as u64;
            let id: Uuid = row.try_get("operation_id")?;
            let stored =
                Self::load_command(&mut tx, actor.owner_id, id).await?;
            match Self::command_content(&mut tx, actor.owner_id, &stored).await
            {
                Ok(()) => events.push(CommandDelivery {
                    event_sequence: next,
                    receipt: stored.operation.receipt().clone(),
                    payload_digest: stored.digest,
                }),
                Err(CompanionError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Self::finish(tx, actor).await?;
        Ok(CommandEventPage {
            next_sequence: next,
            events,
        })
    }
    pub async fn connected_command_delivered(
        &self,
        actor: CompanionActor,
        id: Uuid,
        request: AcknowledgeDelivery,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
            .await?;
        Self::command_content(&mut tx, actor.owner_id, &stored).await?;
        if request.payload_digest != stored.digest {
            return Err(CompanionError::Conflict("delivery_digest_changed"));
        }
        self.refresh_command(&mut tx, actor, &mut stored).await?;
        if !stored.delivered {
            stored.delivered = true;
            Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    pub async fn authorize_connected_command(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        request: AuthorizeCommand,
    ) -> Result<ExecutionPermit> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if matches!(
            stored.operation.request().action,
            Action::Play
                | Action::Pause
                | Action::Seek { .. }
                | Action::SetVolume { .. }
                | Action::SetMuted { .. }
                | Action::SelectAudio { .. }
                | Action::SelectSubtitle { .. }
        ) {
            return Err(CompanionError::Conflict("live_control_required"));
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        if stored.digest != request.payload_digest || !stored.delivered {
            return Err(CompanionError::Conflict("delivery_digest_changed"));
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
        // Current authority can expire earlier than it did at selection. Read
        // both session/trust bounds before taking mode/corpus/watch locks.
        let controller_authority =
            Self::authority(&mut tx, actor.owner_id, stored.controller).await?;
        let receiver_authority =
            Self::authority(&mut tx, actor.owner_id, stored.receiver).await?;
        let authority_expires_at = grant
            .expires_at
            .min(controller_authority.expires)
            .min(receiver_authority.expires)
            .min(receiver.expires_at);
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        request.snapshot.admit_after(&latest).map_err(admission)?;
        let permit = if stored.operation.transfer_recovery().is_some() {
            Box::pin(self.authorize_connected_transfer_recovery(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &mut stored,
                &request.snapshot,
                &latest,
                authority_expires_at,
            ))
            .await?
        } else if stored.operation.queued_entry_resume().is_some() {
            Box::pin(self.authorize_connected_queued_entry(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &mut stored,
                &request.snapshot,
                &latest,
                authority_expires_at,
            ))
            .await?
        } else if stored.operation.queued_playback_recovery().is_some() {
            Box::pin(self.authorize_connected_queued_recovery(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &mut stored,
                &request.snapshot,
                &latest,
                authority_expires_at,
            ))
            .await?
        } else if stored.operation.is_channel_next() {
            self.preflight_connected_channel_next(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &request.snapshot,
                None,
            )
            .await?;
            stored
                .operation
                .authorize_selected_quiesce(
                    Uuid::now_v7(),
                    &request.snapshot,
                    &self.control_support(),
                    Self::now(&mut tx).await?,
                    authority_expires_at,
                )
                .map_err(admission)?
        } else if matches!(
            stored.operation.request().action,
            Action::NextEpisode
                | Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
        ) {
            self.preflight_connected_now_return(
                &mut tx,
                corpus,
                &receiver,
                &request.snapshot,
                &stored.operation,
            )
            .await?;
            if stored.operation.request().expected.context.is_some() {
                self.selected_source_authority(
                    &mut tx,
                    actor,
                    corpus,
                    &receiver,
                    &request.snapshot,
                )
                .await?;
                Self::verify_connected_next_episode(
                    &mut tx,
                    corpus,
                    &request.snapshot,
                    &stored.operation,
                )
                .await?;
                Self::typed_queue_target(
                    &mut tx,
                    corpus,
                    &stored.operation.selected_target().ok_or(
                        CompanionError::Conflict(
                            "domain_phase_evidence_unavailable",
                        ),
                    )?,
                )
                .await?;
                stored
                    .operation
                    .authorize_selected_quiesce(
                        Uuid::now_v7(),
                        &request.snapshot,
                        &self.control_support(),
                        Self::now(&mut tx).await?,
                        authority_expires_at,
                    )
                    .map_err(admission)?
            } else {
                self.authorize_idle_selected(
                    &mut tx,
                    actor,
                    corpus,
                    &receiver,
                    &mut stored,
                    &request.snapshot,
                    &latest,
                    authority_expires_at,
                )
                .await?
            }
        } else {
            self.connected_control_authority(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &request.snapshot,
                true,
                &stored.operation.request().action,
            )
            .await?;
            let now = Self::now(&mut tx).await?;
            stored
                .operation
                .authorize_until(
                    Uuid::now_v7(),
                    &request.snapshot,
                    &self.control_support(),
                    now,
                    authority_expires_at,
                )
                .map_err(admission)?
        };
        // Publish the actual authorization baseline and one-shot execution fact
        // in the same commit. An uncertain response never creates a new permit.
        Self::write_connected_snapshot_on(
            &mut tx,
            actor.owner_id,
            stored.incarnation,
            &request.snapshot,
        )
        .await?;
        Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        Self::finish(tx, actor).await?;
        Ok(permit)
    }
    pub async fn observe_connected_command(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        report: ObservedCommand,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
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
        if matches!(
            &report.snapshot.context,
            Some(
                PlaybackContext::FiniteChannel { .. }
                    | PlaybackContext::PersonalChannel { .. }
            )
        ) {
            if report.progress.is_some() {
                return Err(CompanionError::Conflict("unsupported_context"));
            }
            if matches!(
                stored.operation.request().action,
                Action::PlaySelected { .. }
                    | Action::NextEpisode
                    | Action::NextItem
                    | Action::NextTurn
            ) {
                self.connected_context(
                    &mut tx,
                    actor.owner_id,
                    &receiver,
                    report.snapshot.context.as_ref(),
                )
                .await?;
            } else {
                self.connected_control_authority(
                    &mut tx,
                    actor,
                    corpus,
                    &receiver,
                    &report.snapshot,
                    false,
                    &stored.operation.request().action,
                )
                .await?;
            }
        } else {
            self.connected_control_authority(
                &mut tx,
                actor,
                corpus,
                &receiver,
                &report.snapshot,
                false,
                &stored.operation.request().action,
            )
            .await?;
        }
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, stored.incarnation)
                .await?;
        // Idempotent observation replay can precede a newer passive status. It
        // settles its own immutable report without replacing that latest state.
        let before = stored.operation.receipt().sequence;
        stored
            .operation
            .observe(report.clone())
            .map_err(admission)?;
        if stored.operation.receipt().sequence != before {
            // A first correlated completion may arrive behind passive status.
            // Settle its own evidence without rewinding the latest projection.
            let publish_status = if report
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
                if stored.operation.admits_started_transition(&report, &latest)
                {
                    true
                } else {
                    report.snapshot.admit_after(&latest).map_err(admission)?
                }
            } else if report.snapshot.sequence >= latest.sequence {
                if stored.operation.admits_started_transition(&report, &latest)
                {
                    true
                } else {
                    report.snapshot.admit_after(&latest).map_err(admission)?
                }
            } else {
                if report.snapshot.fence != latest.fence {
                    return Err(CompanionError::Conflict("context_changed"));
                }
                latest.admit_after(&report.snapshot).map_err(admission)?;
                false
            };
            if let Some(progress) = &report.progress {
                let IdentifiedObservation::Ordinary { request } = progress
                else {
                    return Err(CompanionError::Conflict(
                        "unsupported_context",
                    ));
                };
                let Some(PlaybackContext::Ordinary { binding }) =
                    &report.snapshot.context
                else {
                    return Err(CompanionError::Conflict(
                        "unsupported_context",
                    ));
                };
                if &request.binding!=binding || report.snapshot.position.as_ref().is_none_or(|p| request.position_ms!=p.position_ms || request.duration_ms!=p.duration_ms)
                    || request.terminal!=crate::domain::watch::OrdinaryViewingTerminal::Heartbeat {
                    return Err(CompanionError::Conflict("observation_mismatch"));
                }
                // The exact normal reporter request is the only progress owner.
                // Replaying its receipt avoids an equal-sequence new-ID write.
                if Self::capture_connected_phase(
                    &mut tx,
                    actor.owner_id,
                    id,
                    request,
                )
                .await?
                .is_none()
                {
                    let fact = ledger::observe_ordinary_viewing_in_transaction(
                        &mut tx,
                        corpus,
                        receiver.client_device_id,
                        binding.viewing_id,
                        request,
                    )
                    .await
                    .map_err(domain_error)?;
                    Self::complete_connected_phase(
                        &mut tx,
                        actor.owner_id,
                        id,
                        request,
                        &fact,
                    )
                    .await?;
                }
            }
            if publish_status {
                let queue = Self::queue_preflight(
                    &mut tx,
                    actor.owner_id,
                    receiver.incarnation,
                )
                .await?;
                let continuing = matches!(
                    stored.operation.request().action,
                    Action::NextEpisode | Action::NextItem | Action::NextTurn
                ) || queue.snapshot().continuation.is_some();
                if continuing {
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
                }
                Self::project_connected_session(
                    &mut tx,
                    actor.owner_id,
                    &receiver,
                    &report.snapshot,
                )
                .await?;
                Self::write_connected_snapshot_on(
                    &mut tx,
                    actor.owner_id,
                    stored.incarnation,
                    &report.snapshot,
                )
                .await?;
            }
            Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    pub async fn cancel_connected_command(
        &self,
        actor: CompanionActor,
        id: Uuid,
        request: CancelCommand,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.controller != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        Self::command_content(&mut tx, actor.owner_id, &stored).await?;
        if stored.operation.receipt().execution != Execution::Cancelled
            && stored.operation.receipt().sequence != request.expected_sequence
        {
            return Err(CompanionError::Conflict("receipt_sequence_changed"));
        }
        let before = stored.operation.receipt().sequence;
        stored.operation.cancel().map_err(admission)?;
        if before != stored.operation.receipt().sequence {
            Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    pub async fn fail_connected_command(
        &self,
        actor: CompanionActor,
        id: Uuid,
        report: ReportFailure,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_command(&mut tx, actor.owner_id, id).await?;
        if stored.receiver != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, stored.incarnation)
                .await?;
        let before = stored.operation.receipt().sequence;
        if report.kind == FailureKind::BeforeEffect
            && stored.operation.transfer_recovery().is_none()
            && matches!(
                stored.operation.prepared_start(),
                Some(PreparedPlayback::Ordinary { .. })
            )
        {
            // Ordinary cancellation touches only the issued target. Establish
            // mode before corpus/watch even if a newer local context exists.
            sqlx::query("SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE")
                .bind(actor.owner_id).fetch_optional(&mut *tx).await?;
            let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut *tx, actor.owner_id)
                .await.map_err(domain_error)?;
            stored.operation.fail(&report).map_err(admission)?;
            Self::cancel_connected_ordinary_start(
                &mut tx,
                &corpus,
                receiver.client_device_id,
                &mut stored.operation,
                &report,
            )
            .await?;
        } else if report.kind == FailureKind::BeforeEffect
            && !stored.operation.is_channel_next()
            && matches!(
                stored.operation.prepared_start(),
                Some(
                    PreparedPlayback::FiniteChannel { .. }
                        | PreparedPlayback::PersonalChannel { .. }
                )
            )
        {
            sqlx::query("SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE")
                .bind(actor.owner_id).fetch_optional(&mut *tx).await?;
            let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut *tx, actor.owner_id)
                .await.map_err(domain_error)?;
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            stored.operation.fail(&report).map_err(admission)?;
            let hold = self
                .retain_connected_channel_issue(
                    &mut tx,
                    &corpus,
                    super::channel_failure::ChannelIssueFailure {
                        operation: id,
                        incarnation: stored.incarnation,
                        device: receiver.client_device_id,
                        positive: stored
                            .operation
                            .target_failed_before_effect()
                            .ok_or(CompanionError::Conflict(
                                "domain_phase_evidence_unavailable",
                            ))?,
                        prepared: stored.operation.prepared_start().ok_or(
                            CompanionError::Conflict(
                                "domain_phase_evidence_unavailable",
                            ),
                        )?,
                        source: stored
                            .operation
                            .request()
                            .expected
                            .context
                            .as_ref(),
                        saved: stored.operation.channel_no_dispatch(),
                    },
                )
                .await?;
            stored
                .operation
                .record_channel_no_dispatch(hold)
                .map_err(admission)?;
        } else {
            Self::command_content(&mut tx, actor.owner_id, &stored).await?;
            stored.operation.fail(&report).map_err(admission)?;
        }
        if before != stored.operation.receipt().sequence {
            Self::save_command(&mut tx, actor.owner_id, &stored).await?;
        }
        let receipt = stored.operation.receipt().clone();
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
    pub(in crate::database::repositories::companion) async fn supersede_connected_commands(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<()> {
        let ids:Vec<Uuid>=sqlx::query_scalar("SELECT id FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2 AND kind='command' AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(owner).bind(incarnation).fetch_all(&mut **tx).await?;
        for id in ids {
            let mut stored = Self::load_command(tx, owner, id).await?;
            stored.operation.invalidate(true).map_err(admission)?;
            Self::save_command(tx, owner, &stored).await?;
        }
        Ok(())
    }
}

#[path = "connected_recovery.rs"]
mod recovery;
