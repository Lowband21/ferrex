//! First selected-target body: an idle receiver starts ordinary media. Busy
//! replacement and channel starts require their existing domain-owner hooks.
use super::super::phases::OrdinaryStartPhase;
use super::*;
use crate::domain::watch::BeginOrdinaryViewingRequest;

impl PostgresCompanionRepository {
    /// Integration policy for this concrete body. Production remains off until
    /// a receiver implements actual empty-runtime allocation and Started.
    pub fn with_connected_idle_starts(mut self) -> Self {
        self.connected_idle_starts = true;
        self
    }

    pub(in super::super) async fn idle_selected_authority(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        action: &Action,
    ) -> Result<()> {
        Self::idle_selected_resume_authority(
            tx, actor, corpus, receiver, snapshot, action, None,
        )
        .await
    }
    pub(in super::super) async fn idle_selected_resume_authority(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        action: &Action,
        held_ordinary_viewing: Option<Uuid>,
    ) -> Result<()> {
        snapshot.validate().map_err(admission)?;
        if snapshot.context.is_some() || snapshot.state != RuntimeState::Idle {
            return Err(CompanionError::Conflict(
                "busy_start_requires_quiescence",
            ));
        }
        let Action::PlaySelected {
            target,
            placement: Placement::Now,
        } = action
        else {
            return Err(CompanionError::Conflict("unsupported_action"));
        };
        let kind = match target {
            StartTarget::OrdinaryMedia { .. } => ContextKind::Ordinary,
            StartTarget::FiniteChannel { .. } => ContextKind::FiniteChannel,
            StartTarget::PersonalChannel { .. } => ContextKind::PersonalChannel,
        };
        if !snapshot.capabilities.contexts.contains(&kind) {
            return Err(CompanionError::Conflict("unsupported_context"));
        }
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
        if corpus.account_id() != actor.owner_id
            || current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(CompanionError::NotFound);
        }
        Self::typed_queue_target(tx, corpus, target).await?;
        PostgresWatchStatusRepository::lock_watch_account(tx, actor.owner_id)
            .await
            .map_err(domain_error)?;
        ledger::require_ready_on(tx, actor.owner_id)
            .await
            .map_err(domain_error)?;
        Self::retire_idle_ordinary_deliveries(
            tx,
            actor,
            receiver,
            snapshot,
            held_ordinary_viewing,
        )
        .await?;
        // Undelivered viewings retain Resume/history without authorizing a
        // decoder. Channel delivery still belongs to its existing domain owner.
        let open: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND NOT playback_closed AND delivery_id IS NOT NULL)")
            .bind(actor.owner_id).bind(receiver.client_device_id).fetch_one(&mut **tx).await?;
        if open {
            return Err(CompanionError::Conflict(
                "previous_viewing_unresolved",
            ));
        }
        Ok(())
    }

    /// A current target's factual idle runtime revokes obsolete ordinary
    /// delivery authority at consequential admission, never during a passive
    /// status publication. No Stop, progress, completion, or receipt is invented.
    async fn retire_idle_ordinary_deliveries(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        held_ordinary_viewing: Option<Uuid>,
    ) -> Result<()> {
        if snapshot.fence.incarnation != receiver.incarnation
            || !receiver.is_current
            || receiver.withdrawn
            || receiver.expires_at <= Self::now(tx).await?
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        let epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_one(&mut **tx).await?;
        let published =
            Self::snapshot_on(tx, actor.owner_id, receiver.incarnation).await?;
        if snapshot.fence.control_epoch != epoch as u64
            || published.fence.control_epoch != snapshot.fence.control_epoch
            || published.context.is_some()
            || published.state != RuntimeState::Idle
        {
            return Err(CompanionError::Conflict("context_changed"));
        }
        // Authorization may carry a newer, freshly allocated empty runtime;
        // it must still descend from the persisted idle target's exact epoch.
        snapshot.admit_after(&published).map_err(admission)?;
        let deliveries: Vec<Uuid> = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND device_id=$2 AND channel_id IS NULL AND NOT playback_closed AND delivery_id IS NOT NULL AND viewing_id<>$3 ORDER BY viewing_id FOR UPDATE")
            .bind(actor.owner_id).bind(receiver.client_device_id).bind(held_ordinary_viewing.unwrap_or(Uuid::nil())).fetch_all(&mut **tx).await?;
        if deliveries.is_empty() {
            return Ok(());
        }
        // A restarted receiver must not bypass an outstanding ownership move.
        // Inspect both immutable endpoint identities, including retired receiver
        // incarnations; terminal transfer history does not reserve the device.
        let transferring: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_operations WHERE owner_id=$1 AND kind='transfer' AND execution IN ('pending','authorized','unknown') AND (request#>>'{source,client}'=$2 OR request#>>'{destination,client}'=$2))")
            .bind(actor.owner_id).bind(receiver.client_device_id.to_string()).fetch_one(&mut **tx).await?;
        if transferring {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        for viewing in deliveries {
            ledger::suspend_viewing_on(tx, actor.owner_id, viewing)
                .await
                .map_err(domain_error)?;
        }
        Ok(())
    }

    pub(super) async fn authorize_idle_selected(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        stored: &mut StoredCommand,
        runtime: &ReceiverSnapshot,
        latest: &ReceiverSnapshot,
        authority_expires_at: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if !self.connected_idle_starts {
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
        let request = stored.operation.request();
        let Action::PlaySelected {
            target: StartTarget::OrdinaryMedia { media_id, intent },
            placement: Placement::Now,
        } = request.action
        else {
            return Err(CompanionError::Conflict("unsupported_action"));
        };
        // Allocate locally, then authorize before publishing the replacement.
        // The saved source fence must still be current at this commit.
        if latest.context.is_some() || latest.fence != request.expected.fence {
            return Err(CompanionError::Conflict("context_changed"));
        }
        Self::idle_selected_authority(
            tx,
            actor,
            corpus,
            receiver,
            runtime,
            &request.action,
        )
        .await?;
        self.apply_connected_now_return(
            tx,
            corpus,
            receiver,
            &stored.operation,
        )
        .await?;
        let phase = OrdinaryStartPhase {
            device_id: receiver.client_device_id,
            request: BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id,
                intent,
                resume_viewing_id: None,
            },
        };
        let prepared = Self::apply_connected_ordinary_start(
            tx,
            corpus,
            request.operation_id,
            &phase,
        )
        .await?
        .ok_or(CompanionError::Conflict("domain_phase_reconcile_required"))?;
        let now = Self::now(tx).await?;
        stored
            .operation
            .authorize_idle_start(
                Uuid::now_v7(),
                runtime,
                &self.control_support(),
                prepared,
                now,
                authority_expires_at,
            )
            .map_err(admission)
    }
}
