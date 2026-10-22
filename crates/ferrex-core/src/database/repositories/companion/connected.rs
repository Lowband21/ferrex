//! Additive status/selection service. Pure-control lifecycle is not exposed as a
//! capability before its receiver path and durable command storage are composed.
use super::*;
use crate::{
    api::types::companion::connected::*, domain::companion::connected as rules,
};
use sqlx::Row;

fn admission(error: rules::ConnectedError) -> CompanionError {
    use rules::ConnectedError::*;
    match error {
        Invalid => CompanionError::Invalid("invalid_request"),
        UnsupportedProtocol => CompanionError::Conflict("unsupported_protocol"),
        UnsupportedAction => CompanionError::Conflict("unsupported_action"),
        UnsupportedContext => CompanionError::Conflict("unsupported_context"),
        ContextChanged => CompanionError::Conflict("context_changed"),
        CommandIdReused => CompanionError::Conflict("command_id_reused"),
        AlreadyAuthorized => {
            CompanionError::Conflict("execution_already_authorized")
        }
        ObservationMismatch => CompanionError::Conflict("observation_mismatch"),
        Expired => CompanionError::Conflict("operation_expired"),
        NotPending => CompanionError::Conflict("operation_not_pending"),
    }
}
impl PostgresCompanionRepository {
    pub async fn connected_receiver_enrollment(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
    ) -> Result<ReceiverEnrollment> {
        let mut tx = self.begin(actor).await?;
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let presence =
            Self::presence(&mut tx, actor.owner_id, &receiver).await?;
        let row = sqlx::query("SELECT control_epoch,local_sequence FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).fetch_one(&mut *tx).await?;
        let published: Option<(i64, Value, Option<Value>)> = sqlx::query_as("SELECT sequence,snapshot,publication_receipt FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).fetch_optional(&mut *tx).await?;
        let sequence = if let Some((canonical_sequence, snapshot, receipt)) =
            published
        {
            let snapshot: ReceiverSnapshot = serde_json::from_value(snapshot)?;
            if snapshot.native_observation_revision.is_some() {
                receipt
                    .map(serde_json::from_value::<ReceiverSnapshot>)
                    .transpose()?
                    .map(|publication| publication.sequence)
            } else {
                Some(canonical_sequence as u64)
            }
        } else {
            None
        };
        let enrollment = ReceiverEnrollment {
            version: rules::VERSION,
            receiver: presence,
            control_epoch: row.try_get::<i64, _>("control_epoch")? as u64,
            local_sequence: row.try_get::<i64, _>("local_sequence")? as u64,
            snapshot_sequence: sequence,
            server_time: Self::now(&mut tx).await?,
        };
        Self::finish(tx, actor).await?;
        Ok(enrollment)
    }
    pub async fn connected_capabilities(
        &self,
        actor: CompanionActor,
    ) -> Result<ConnectedServiceCapabilities> {
        let tx = self.begin(actor).await?;
        Self::finish(tx, actor).await?;
        let mut capabilities = rules::service_capabilities();
        capabilities.target_state = true;
        // Service capability union; each selected endpoint still intersects its
        // native claims, current context and existing queue policy facts.
        let implemented = self.control_support();
        capabilities.command_lifecycle = !implemented.actions.is_empty();
        capabilities.queue = self.connected_queue_enabled;
        capabilities.transfer = self.connected_transfers_enabled;

        capabilities.contexts = implemented.contexts;
        capabilities.actions = implemented.actions;
        Ok(capabilities)
    }
    async fn connected_own_receiver(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        incarnation: Uuid,
    ) -> Result<ReceiverRow> {
        let row = Self::receiver(tx, actor.owner_id, incarnation).await?;
        if row.auth_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        if Self::presence(tx, actor.owner_id, &row).await?.state
            != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        Ok(row)
    }
    /// Read only the genuine acknowledged ordinary binding. User FOR UPDATE
    /// from begin excludes the watch writer's owner-share lock. No watch write,
    /// count, initialization or copied channel context is performed here.
    async fn connected_context(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
        context: Option<&PlaybackContext>,
    ) -> Result<()> {
        let Some(context) = context else {
            return Ok(());
        };
        let PlaybackContext::Ordinary { binding } = context else {
            use crate::database::repositories::channels::{
                PostgresChannelRepository, continuation::DomainContext,
            };
            // Context publication is a domain-linked read. Lock all sources
            // before current_domain_context, which also takes watch-account.
            sqlx::query("SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE")
                .bind(owner).fetch_optional(&mut **tx).await?;
            let corpus = crate::database::repositories::collections::channel_source::corpus_on(&mut **tx, owner)
                .await.map_err(commands::domain_error)?;
            let channel = match context {
                PlaybackContext::FiniteChannel { ticket, .. } => {
                    ticket.channel_id
                }
                PlaybackContext::PersonalChannel { ticket, .. } => {
                    ticket.ticket.channel_id
                }
                _ => unreachable!(),
            };
            let repository = PostgresChannelRepository::new(self.pool.clone());
            repository
                .lock_connected_sources_in_transaction(
                    tx,
                    &corpus,
                    &[channel],
                    &[],
                )
                .await
                .map_err(phases::domain_failure)?;
            let expected = Self::domain_context_on(tx, owner, context).await?;
            let actual = repository
                .current_domain_context_in_transaction(
                    tx,
                    &corpus,
                    receiver.client_device_id,
                    &expected,
                )
                .await
                .map_err(phases::domain_failure)?;
            let revisions_valid = match (&expected, &actual) {
                (
                    DomainContext::Finite {
                        mode_revision: m,
                        session_revision: s,
                        ..
                    },
                    DomainContext::Finite {
                        mode_revision: a,
                        session_revision: b,
                        ..
                    },
                )
                | (
                    DomainContext::Personal {
                        mode_revision: m,
                        session_revision: s,
                        ..
                    },
                    DomainContext::Personal {
                        mode_revision: a,
                        session_revision: b,
                        ..
                    },
                ) => m <= a && s <= b,
                _ => false,
            };
            return if revisions_valid {
                Ok(())
            } else {
                Err(CompanionError::Conflict("context_changed"))
            };
        };
        let readable: bool =
            sqlx::query_scalar("SELECT content_account_can_read_media($1,$2)")
                .bind(owner)
                .bind(binding.media_id.as_uuid())
                .fetch_one(&mut **tx)
                .await?;
        if !readable {
            return Err(CompanionError::NotFound);
        }
        let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2 AND media_id=$3 AND device_id=$4 AND delivery_id=$5 AND server_generation=$6 AND delivery_revision=$7 AND canonical_media_key=$8 AND progress_policy='ordinary' AND channel_id IS NULL AND NOT playback_closed)")
            .bind(owner).bind(binding.viewing_id).bind(serde_json::to_value(binding.media_id)?).bind(receiver.client_device_id)
            .bind(binding.delivery_id).bind(binding.server_generation as i64).bind(binding.revision as i64).bind(binding.canonical_media_key.storage_key())
            .fetch_one(&mut **tx).await?;
        if !valid || binding.device_id != receiver.client_device_id {
            return Err(CompanionError::Conflict("context_changed"));
        }
        Ok(())
    }
    pub async fn publish_connected_state(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        snapshot: ReceiverSnapshot,
    ) -> Result<ReceiverSnapshot> {
        snapshot.validate().map_err(admission)?;
        if snapshot.fence.incarnation != incarnation {
            return Err(CompanionError::Invalid("receiver_identity_mismatch"));
        }
        // Retry only errors PostgreSQL guarantees aborted the entire transaction.
        // Keep the caller's fence/sequence/payload immutable and recheck all
        // authority in a fresh transaction. Never retry an IO/commit ambiguity.
        for attempt in 0..3 {
            let result = self
                .publish_connected_state_once(actor, incarnation, &snapshot)
                .await;
            let aborted = matches!(&result,
                Err(CompanionError::Storage(sqlx::Error::Database(error)))
                    if matches!(error.code().as_deref(), Some("40001" | "40P01")));
            if !aborted || attempt == 2 {
                return result;
            }
            tokio::time::sleep(std::time::Duration::from_millis(
                25 * (attempt + 1),
            ))
            .await;
        }
        unreachable!("bounded retry returns on its final attempt")
    }

    async fn publish_connected_state_once(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        snapshot: &ReceiverSnapshot,
    ) -> Result<ReceiverSnapshot> {
        let mut tx = self.connected_command_tx(actor).await?;
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).fetch_one(&mut *tx).await?;
        if snapshot.fence.control_epoch != epoch as u64 {
            return Err(CompanionError::Conflict("context_changed"));
        }
        self.connected_context(
            &mut tx,
            actor.owner_id,
            &receiver,
            snapshot.context.as_ref(),
        )
        .await?;
        let previous: Option<(Value, Option<Value>)> = sqlx::query_as("SELECT snapshot,publication_receipt FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).fetch_optional(&mut *tx).await?;
        if let Some((previous, receipt)) = previous {
            let previous: ReceiverSnapshot = serde_json::from_value(previous)?;
            // Original HTTP cursor/payload is a replay identity. The canonical
            // observation may have advanced independently via WS or a factual
            // operation; never compare this cursor to its server revision.
            let receipt: Option<ReceiverSnapshot> =
                receipt.map(serde_json::from_value).transpose()?;
            if let Some(receipt) = &receipt {
                if snapshot.sequence == receipt.sequence && snapshot == receipt
                {
                    Self::finish(tx, actor).await?;
                    return Ok(snapshot.clone());
                }
                if snapshot.sequence <= receipt.sequence {
                    return Err(CompanionError::Conflict("context_changed"));
                }
            }
            if !snapshot.admit_after(&previous).map_err(admission)? {
                // This frame can already be canonical through an operation or
                // live update. Still acknowledge/store this original HTTP body
                // so its own exact lost-ack retry remains idempotent.
                if snapshot.native_observation_revision.is_some() {
                    Self::write_connected_snapshot_on(
                        &mut tx,
                        actor.owner_id,
                        incarnation,
                        snapshot,
                    )
                    .await?;
                }
                sqlx::query("UPDATE companion_connected_states SET publication_receipt=$3 WHERE owner_id=$1 AND incarnation=$2")
                    .bind(actor.owner_id).bind(incarnation).bind(serde_json::to_value(snapshot)?).execute(&mut *tx).await?;
                Self::finish(tx, actor).await?;
                return Ok(snapshot.clone());
            }
        }
        Self::project_connected_session(
            &mut tx,
            actor.owner_id,
            &receiver,
            snapshot,
        )
        .await?;
        Self::write_connected_snapshot_on(
            &mut tx,
            actor.owner_id,
            incarnation,
            snapshot,
        )
        .await?;
        sqlx::query("UPDATE companion_connected_states SET publication_receipt=$3 WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).bind(serde_json::to_value(snapshot)?).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(snapshot.clone())
    }
    pub async fn connect_selection(
        &self,
        actor: CompanionActor,
        request: ConnectSelection,
    ) -> Result<ConnectedGrant> {
        if request.selection_grant_id.is_nil()
            || request.expected_revision > i64::MAX as u64
        {
            return Err(CompanionError::Invalid("invalid_request"));
        }
        let mut tx = self.begin(actor).await?;
        let payload = serde_json::to_value(&request)?;
        if let Some(old) = Self::receipt::<ConnectedGrant>(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "connected_grant",
            &payload,
        )
        .await?
        {
            let current = self
                .connected_grant_on(&mut tx, actor, old.grant_id)
                .await?;
            Self::finish(tx, actor).await?;
            return Ok(current);
        }
        let selected =
            Self::grant(&mut tx, actor.owner_id, request.selection_grant_id)
                .await?;
        if selected.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let selection =
            Self::selection(&mut tx, actor.owner_id, &selected).await?;
        if selected.scope != "read_target"
            || selected.revision as u64 != request.expected_revision
            || selection.state != SelectionState::Active
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        // Same selection may coexist with another endpoint's grant; never
        // rewrite the phone's visible destination or revoke the source here.
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_grants WHERE owner_id=$1 AND expires_at>clock_timestamp() AND NOT revoked")
            .bind(actor.owner_id).fetch_one(&mut *tx).await?;
        if count >= MAX_GRANTS {
            return Err(CompanionError::Capacity);
        }
        sqlx::query("DELETE FROM companion_connected_grants WHERE owner_id=$1 AND expires_at<clock_timestamp()-interval '7 days'")
            .bind(actor.owner_id).execute(&mut *tx).await?;
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO companion_connected_grants(owner_id,id,selection_grant_id,controller_session_id,expires_at) VALUES($1,$2,$3,$4,$5)")
            .bind(actor.owner_id).bind(id).bind(selected.id).bind(actor.auth_session_id).bind(selected.expires_at).execute(&mut *tx).await?;
        let grant = self.connected_grant_on(&mut tx, actor, id).await?;
        Self::save_receipt(
            &mut tx,
            actor,
            request.request_id,
            request.issued_at,
            "connected_grant",
            payload,
            &grant,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(grant)
    }
    async fn connected_grant_on(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        id: Uuid,
    ) -> Result<ConnectedGrant> {
        let row = sqlx::query("SELECT selection_grant_id,controller_session_id,revision,expires_at,revoked FROM companion_connected_grants WHERE owner_id=$1 AND id=$2")
            .bind(actor.owner_id).bind(id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        let controller: Uuid = row.try_get("controller_session_id")?;
        if controller != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let selection_id: Uuid = row.try_get("selection_grant_id")?;
        let selected = Self::grant(tx, actor.owner_id, selection_id).await?;
        if selected.controller_session_id != actor.auth_session_id {
            return Err(CompanionError::NotFound);
        }
        let selection = Self::selection(tx, actor.owner_id, &selected).await?;
        let expires: DateTime<Utc> = row.try_get("expires_at")?;
        let revoked: bool = row.try_get("revoked")?;
        if revoked
            || expires <= Self::now(tx).await?
            || selection.state != SelectionState::Active
        {
            return Err(CompanionError::Conflict("selection_changed"));
        }
        let snapshot: Option<Value> = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(selection.target.incarnation).fetch_optional(&mut **tx).await?;
        let snapshot: Option<ReceiverSnapshot> =
            snapshot.map(serde_json::from_value).transpose()?;
        let actions = match snapshot {
            Some(s) => {
                self.connected_actions_for_snapshot(tx, actor.owner_id, &s)
                    .await?
            }
            None => vec![],
        };
        Ok(ConnectedGrant {
            grant_id: id,
            revision: row.try_get::<i64, _>("revision")? as u64,
            selection_grant_id: selection_id,
            target_incarnation: selection.target.incarnation,
            expires_at: expires.min(selection.expires_at),
            actions,
        })
    }
    pub async fn read_connected_state(
        &self,
        actor: CompanionActor,
        grant_id: Uuid,
    ) -> Result<Option<ReceiverSnapshot>> {
        let mut tx = self.connected_command_tx(actor).await?;
        let grant = self.connected_grant_on(&mut tx, actor, grant_id).await?;
        let row =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        let value: Option<Value> = sqlx::query_scalar("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(grant.target_incarnation).fetch_optional(&mut *tx).await?;
        let mut snapshot: Option<ReceiverSnapshot> =
            value.map(serde_json::from_value).transpose()?;
        if let Some(s) = &snapshot {
            let epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
                .bind(actor.owner_id).bind(grant.target_incarnation).fetch_one(&mut *tx).await?;
            if s.fence.control_epoch != epoch as u64 {
                return Err(CompanionError::Conflict("context_changed"));
            }
            self.connected_context(
                &mut tx,
                actor.owner_id,
                &row,
                s.context.as_ref(),
            )
            .await?;
        }
        if let Some(s) = &mut snapshot {
            // A native claim alone cannot enable a service action. Default
            // repository policy remains empty until actual paths are composed.
            s.capabilities.actions = self
                .connected_actions_for_snapshot(&mut tx, actor.owner_id, s)
                .await?;
        }
        Self::finish(tx, actor).await?;
        Ok(snapshot)
    }
}

#[path = "connected_commands.rs"]
mod commands;

#[path = "connected_channel_failure.rs"]
mod channel_failure;

#[path = "connected_now_return.rs"]
mod now_return;
#[path = "connected_queue.rs"]
mod queue;
#[path = "connected_transfer.rs"]
mod transfer;

#[path = "connected_phases.rs"]
mod phases;

#[path = "connected_boundary.rs"]
mod boundary;

#[path = "connected_sessions.rs"]
mod sessions;

#[path = "connected_separate_start.rs"]
mod separate_start;

#[path = "connected_closure_reconciliation.rs"]
mod closure_reconciliation;

#[path = "connected_authority.rs"]
mod authority;

#[path = "connected_session_projection.rs"]
mod session_projection;

impl PostgresCompanionRepository {
    pub(in super::super) async fn connected_busy_error(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        receiver: &ReceiverRow,
        recovery_details: bool,
    ) -> Result<CompanionError> {
        let negotiated: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_receivers r JOIN companion_receiver_executors e ON e.owner_id=r.owner_id AND e.incarnation=r.incarnation WHERE r.owner_id=$1 AND r.auth_session_id=$2 AND r.is_current AND NOT r.withdrawn)")
            .bind(actor.owner_id).bind(actor.auth_session_id).fetch_one(&mut **tx).await?;
        if !recovery_details && !negotiated {
            return Ok(CompanionError::Conflict("receiver_busy"));
        }
        let blocker =
            Self::active_execution_blocker_on(tx, actor.owner_id, receiver)
                .await?
                .ok_or(CompanionError::Conflict("receiver_state_changed"))?;
        Ok(CompanionError::PlaybackBlocked {
            code: "receiver_busy",
            blocker,
        })
    }
}
