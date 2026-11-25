//! Session facts share the existing account transaction and domain identities.
use super::*;
use crate::domain::content_access::AuthorizedCorpus;

fn identity(context: &PlaybackContext) -> String {
    match context {
        PlaybackContext::Ordinary { binding } => {
            format!("ordinary:{}", binding.viewing_id)
        }
        PlaybackContext::FiniteChannel { ticket, .. } => {
            format!("finite:{}", ticket.session_id)
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            format!("personal:{}", ticket.ticket.session_id)
        }
    }
}
/// Exactly the `companion_playback_sessions` columns a [`PlaybackSession`]
/// is decoded from.
struct SessionRow {
    id: Uuid,
    ownership_revision: i64,
    owner_client_device_id: Uuid,
    owner_incarnation: Uuid,
    context: Value,
    queue_revision: i64,
}
fn session(row: SessionRow) -> Result<PlaybackSession> {
    Ok(PlaybackSession {
        id: row.id,
        ownership_revision: row.ownership_revision as u64,
        owner_client_device_id: row.owner_client_device_id,
        owner_incarnation: row.owner_incarnation,
        context: serde_json::from_value(row.context)?,
        queue_revision: row.queue_revision as u64,
    })
}
impl PostgresCompanionRepository {
    pub(in super::super) async fn ensure_playback_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
        context: &PlaybackContext,
        queue_revision: u64,
    ) -> Result<PlaybackSession> {
        let key = identity(context);
        let previous = sqlx::query_as!(SessionRow, "SELECT id,ownership_revision,owner_client_device_id,owner_incarnation,context,queue_revision FROM companion_playback_sessions WHERE owner_id=$1 AND identity_key=$2 FOR UPDATE",
            owner, &key).fetch_optional(&mut **tx).await?;
        if let Some(previous) = previous {
            let mut value = session(previous)?;
            if value.owner_client_device_id != receiver.client_device_id {
                return Err(CompanionError::Conflict("session_owner_changed"));
            }
            if value.owner_incarnation != receiver.incarnation {
                let closed = Self::closed_predecessor_chain(
                    tx,
                    owner,
                    value.owner_incarnation,
                    receiver.incarnation,
                )
                .await?;
                if !closed {
                    // Separate playback is an explicitly new logical session,
                    // even when Resume legitimately reuses the same viewing.
                    // A server-owned issuance fact must match this exact delivery.
                    let delivery = match context {
                        PlaybackContext::Ordinary { binding } => {
                            binding.delivery_id
                        }
                        PlaybackContext::FiniteChannel { ticket, .. } => {
                            ticket.directive_id
                        }
                        PlaybackContext::PersonalChannel { ticket, .. } => {
                            ticket.ticket.directive_id
                        }
                    };
                    let separate: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_separate_starts s JOIN companion_connected_domain_attempts a ON a.owner_id=s.owner_id AND a.operation_id=s.operation_id WHERE s.owner_id=$1 AND s.previous_incarnation=$2 AND s.request#>>'{command,expected,fence,incarnation}'=$3 AND (a.first_fact#>>'{binding,delivery_id}'=$4 OR a.first_fact#>>'{issued,delivery_id}'=$4)) AS "separate!""#,
                        owner, value.owner_incarnation, receiver.incarnation.to_string(), delivery.to_string()).fetch_one(&mut **tx).await?;
                    if separate {
                        let count: i64 = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM companion_playback_sessions WHERE owner_id=$1"#,
                            owner).fetch_one(&mut **tx).await?;
                        if count >= commands::MAX_OPERATIONS {
                            return Err(CompanionError::Capacity);
                        }
                        sqlx::query!("UPDATE companion_playback_sessions SET identity_key=identity_key||':separate-history:'||id::text WHERE owner_id=$1 AND id=$2",
                            owner, value.id).execute(&mut **tx).await?;
                        let fresh = PlaybackSession {
                            id: Uuid::now_v7(),
                            ownership_revision: 1,
                            owner_client_device_id: receiver.client_device_id,
                            owner_incarnation: receiver.incarnation,
                            context: context.clone(),
                            queue_revision,
                        };
                        sqlx::query!("INSERT INTO companion_playback_sessions(owner_id,id,identity_key,owner_client_device_id,owner_incarnation,ownership_revision,context,queue_revision) VALUES($1,$2,$3,$4,$5,1,$6,$7)",
                            owner, fresh.id, &key, fresh.owner_client_device_id, fresh.owner_incarnation,
                            serde_json::to_value(context)?, queue_revision as i64).execute(&mut **tx).await?;
                        Self::select_active_session(tx, owner, &fresh).await?;
                        return Ok(fresh);
                    }
                    return Err(CompanionError::Conflict(
                        "previous_executor_closure_required",
                    ));
                }
                value.ownership_revision = value
                    .ownership_revision
                    .checked_add(1)
                    .ok_or(CompanionError::Capacity)?;
            }
            value.owner_incarnation = receiver.incarnation;
            value.context = context.clone();
            value.queue_revision = queue_revision;
            Self::save_playback_session(tx, owner, &value).await?;
            return Ok(value);
        }
        // History is bounded, but an active native context or unresolved move is
        // never removed merely to make room for another session.
        sqlx::query!("DELETE FROM companion_playback_sessions s WHERE owner_id=$1 AND updated_at<clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM companion_active_sessions a JOIN companion_receivers r ON r.owner_id=a.owner_id AND r.incarnation=a.incarnation WHERE a.owner_id=s.owner_id AND a.session_id=s.id AND r.is_current AND NOT r.withdrawn) AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=s.owner_id AND o.execution IN ('pending','authorized','unknown') AND (o.document#>>'{receipt,reliable,session,id}'=s.id::text OR o.document#>>'{logical_session,id}'=s.id::text))",
            owner).execute(&mut **tx).await?;
        let count: i64 = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM companion_playback_sessions WHERE owner_id=$1"#,
            owner).fetch_one(&mut **tx).await?;
        if count >= commands::MAX_OPERATIONS {
            return Err(CompanionError::Capacity);
        }
        let value = PlaybackSession {
            id: Uuid::now_v7(),
            ownership_revision: 1,
            owner_client_device_id: receiver.client_device_id,
            owner_incarnation: receiver.incarnation,
            context: context.clone(),
            queue_revision,
        };
        sqlx::query!("INSERT INTO companion_playback_sessions(owner_id,id,identity_key,owner_client_device_id,owner_incarnation,ownership_revision,context,queue_revision) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            owner, value.id, key, value.owner_client_device_id, value.owner_incarnation,
            value.ownership_revision as i64, serde_json::to_value(context)?, queue_revision as i64)
            .execute(&mut **tx).await?;
        Self::select_active_session(tx, owner, &value).await?;
        Ok(value)
    }
    async fn select_active_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        value: &PlaybackSession,
    ) -> Result<()> {
        sqlx::query!("DELETE FROM companion_active_sessions WHERE owner_id=$1 AND session_id=$2 AND incarnation<>$3",
            owner, value.id, value.owner_incarnation).execute(&mut **tx).await?;
        sqlx::query!("INSERT INTO companion_active_sessions(owner_id,incarnation,session_id) VALUES($1,$2,$3) ON CONFLICT(owner_id,incarnation) DO UPDATE SET session_id=EXCLUDED.session_id",
            owner, value.owner_incarnation, value.id).execute(&mut **tx).await?;
        Ok(())
    }
    pub(in super::super) async fn save_playback_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        value: &PlaybackSession,
    ) -> Result<()> {
        sqlx::query!("UPDATE companion_playback_sessions SET owner_client_device_id=$3,owner_incarnation=$4,ownership_revision=$5,context=$6,queue_revision=$7,updated_at=clock_timestamp() WHERE owner_id=$1 AND id=$2",
            owner, value.id, value.owner_client_device_id, value.owner_incarnation,
            value.ownership_revision as i64, serde_json::to_value(&value.context)?, value.queue_revision as i64)
            .execute(&mut **tx).await?;
        Self::select_active_session(tx, owner, value).await?;
        Ok(())
    }
    pub async fn connected_playback_session(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        grant_id: Uuid,
    ) -> Result<Option<PlaybackSession>> {
        let mut tx = self.connected_command_tx(actor).await?;
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let grant = self.connected_grant_on(&mut tx, actor, grant_id).await?;
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        self.connected_context(
            &mut tx,
            actor.owner_id,
            &receiver,
            snapshot.context.as_ref(),
        )
        .await?;
        let value = if let Some(context) = snapshot.context {
            let queue = Self::queue_preflight(
                &mut tx,
                actor.owner_id,
                receiver.incarnation,
            )
            .await?;
            Some(
                Self::ensure_playback_session(
                    &mut tx,
                    actor.owner_id,
                    &receiver,
                    &context,
                    queue.snapshot().revision,
                )
                .await?,
            )
        } else {
            None
        };
        Self::finish(tx, actor).await?;
        Ok(value)
    }
    pub async fn register_connected_executor(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        request: RegisterReceiverExecutor,
    ) -> Result<RegisterReceiverExecutor> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let old: Option<Value> = sqlx::query_scalar!("SELECT registration FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation).fetch_optional(&mut *tx).await?;
        if let Some(old) = old {
            let old: RegisterReceiverExecutor = serde_json::from_value(old)?;
            if old != request {
                return Err(CompanionError::Conflict(
                    "executor_identity_changed",
                ));
            }
            Self::finish(tx, actor).await?;
            return Ok(old);
        }
        rules::boundary::fresh_id(
            request.request_id,
            request.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        if request.reliable_transfer_version != RELIABLE_TRANSFER_VERSION
            || request
                .passive_quiescence_version
                .is_some_and(|version| version != PASSIVE_QUIESCENCE_VERSION)
            || request.executor_instance_id.is_nil()
        {
            return Err(CompanionError::Conflict("unsupported_protocol"));
        }
        sqlx::query!("INSERT INTO companion_receiver_executors(owner_id,incarnation,executor_instance_id,registration) VALUES($1,$2,$3,$4)",
            actor.owner_id, incarnation, request.executor_instance_id, serde_json::to_value(&request)?)
            .execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(request)
    }
    pub(in super::super) async fn require_reliable_executor(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<Uuid> {
        sqlx::query_scalar!("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2",
            owner, incarnation).fetch_optional(&mut **tx).await?
            .ok_or(CompanionError::Conflict("reliable_transfer_upgrade_required"))
    }
}

impl PostgresCompanionRepository {
    /// Live sequence/generation belongs to the native publisher. Logical owner
    /// and control epoch come from this same durable session authority.
    pub async fn project_live_playback_state(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        state: crate::api::types::companion::live::PlaybackState,
    ) -> Result<crate::api::types::companion::live::PlaybackState> {
        self.project_live_playback_state_on(actor, incarnation, None, state)
            .await
    }

    /// Server-owned transport identity; no public request can choose or resume
    /// another connection's publication baseline. Reconnect resets transport
    /// sequence only: native generation belongs to the receiver incarnation and
    /// its high-water must survive socket replacement. It is not output closure.
    pub async fn begin_live_playback_publications(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        connection: Uuid,
    ) -> Result<()> {
        if connection.is_nil() {
            return Err(CompanionError::Invalid("invalid_connection"));
        }
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        sqlx::query!("UPDATE companion_receivers SET live_publication_connection=$3,live_observation_sequence=0 WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation, connection).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(())
    }

    pub async fn project_live_playback_state_for_connection(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        connection: Uuid,
        state: crate::api::types::companion::live::PlaybackState,
    ) -> Result<crate::api::types::companion::live::PlaybackState> {
        self.project_live_playback_state_on(
            actor,
            incarnation,
            Some(connection),
            state,
        )
        .await
    }

    async fn project_live_playback_state_on(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        connection: Option<Uuid>,
        mut state: crate::api::types::companion::live::PlaybackState,
    ) -> Result<crate::api::types::companion::live::PlaybackState> {
        let mut tx = self.connected_command_tx(actor).await?;
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let epoch: i64 = sqlx::query_scalar!("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
        let reliable: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2) AS "reliable!""#,
            actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
        if reliable && state.control_epoch != epoch as u64 {
            return Err(CompanionError::Conflict("context_changed"));
        }
        if !state.valid() {
            return Err(CompanionError::Invalid("invalid_request"));
        }
        let live = sqlx::query!("SELECT live_publication_connection,live_observation_sequence,live_output_generation FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
        let (current_connection, sequence, generation): (
            Option<Uuid>,
            i64,
            i64,
        ) = (
            live.live_publication_connection,
            live.live_observation_sequence,
            live.live_output_generation,
        );
        if connection != current_connection {
            return Err(CompanionError::Conflict(
                "publication_connection_changed",
            ));
        }
        if state.sequence > i64::MAX as u64
            || state.generation > i64::MAX as u64
            || state.sequence <= sequence as u64
            || state.generation < generation as u64
        {
            return Err(CompanionError::Conflict("stale_native_observation"));
        }
        self.connected_context(
            &mut tx,
            actor.owner_id,
            &receiver,
            state.context.as_ref(),
        )
        .await?;
        state.control_epoch = epoch as u64;
        sqlx::query!("UPDATE companion_receivers SET live_observation_sequence=$3,live_output_generation=$4 WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation, state.sequence as i64, state.generation as i64).execute(&mut *tx).await?;
        state.session = if let Some(context) = &state.context {
            let queue =
                Self::queue_preflight(&mut tx, actor.owner_id, incarnation)
                    .await?;
            let session = Self::ensure_playback_session(
                &mut tx,
                actor.owner_id,
                &receiver,
                context,
                queue.snapshot().revision,
            )
            .await?;
            Self::record_session_timeline(
                &mut tx,
                actor.owner_id,
                &session,
                state.state,
                state.position.as_ref(),
            )
            .await?;
            Some(PlaybackSessionFence {
                id: session.id,
                ownership_revision: session.ownership_revision,
            })
        } else {
            sqlx::query!("DELETE FROM companion_active_sessions a WHERE a.owner_id=$1 AND a.incarnation=$2 AND NOT EXISTS(SELECT 1 FROM companion_active_execution_claims o WHERE o.owner_id=a.owner_id AND o.incarnation=a.incarnation AND o.execution IN ('pending','authorized','unknown'))",
                actor.owner_id, incarnation).execute(&mut *tx).await?;
            Self::own_playback_authority_on(
                &mut tx,
                actor.owner_id,
                incarnation,
            )
            .await?
            .session
        };
        // HTTP and socket publication counters are independent. Retain the
        // HTTP cursor and advertised durable actions, but commit actual native
        // facts to the same snapshot used by admission and controller reads.
        // Legacy live-only publishers do not manufacture a durable cursor.
        let previous: Option<Value> = sqlx::query_scalar!("SELECT snapshot FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation).fetch_optional(&mut *tx).await?;
        if let Some(previous) = previous {
            let previous: ReceiverSnapshot = serde_json::from_value(previous)?;
            let mut observed = previous.clone();
            observed.native_observation_revision =
                state.native_observation_revision;
            observed.fence.local_generation = state.generation;
            observed.fence.control_epoch = state.control_epoch;
            observed.context = state.context.clone();
            observed.state = state.state;
            observed.position = state.position.clone();
            observed.volume = state.volume.clone();
            observed.audio_tracks = state.audio_tracks.clone();
            observed.subtitle_tracks = state.subtitle_tracks.clone();
            observed.selected_audio = state.selected_audio.clone();
            observed.selected_subtitle = state.selected_subtitle.clone();
            observed.admit_native_after(&previous).map_err(admission)?;
            Self::write_connected_snapshot_on(
                &mut tx,
                actor.owner_id,
                incarnation,
                &observed,
            )
            .await?;
        }
        Self::finish(tx, actor).await?;
        Ok(state)
    }
    pub async fn admit_live_playback_control(
        &self,
        actor: CompanionActor,
        client: Uuid,
        incarnation: Uuid,
        expected: Option<PlaybackSessionFence>,
        control_epoch: u64,
        action: &crate::api::types::companion::live::Control,
    ) -> Result<Option<PlaybackSessionFence>> {
        let mut tx = self.connected_command_tx(actor).await?;
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, incarnation).await?;
        if receiver.client_device_id != client
            || Self::presence(&mut tx, actor.owner_id, &receiver)
                .await?
                .state
                != PresenceState::Fresh
        {
            return Err(CompanionError::Conflict("receiver_unavailable"));
        }
        let epoch: i64 = sqlx::query_scalar!("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
        let reliable: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2) AS "reliable!""#,
            actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
        let actual = if let Some(expected) = &expected {
            let actual: Option<(Uuid,i64)> = sqlx::query!("SELECT s.id,s.ownership_revision FROM companion_playback_sessions s JOIN companion_active_sessions a ON a.owner_id=s.owner_id AND a.session_id=s.id AND a.incarnation=s.owner_incarnation WHERE s.owner_id=$1 AND s.id=$2 AND s.owner_incarnation=$3 AND s.owner_client_device_id=$4",
                actor.owner_id, expected.id, incarnation, client).fetch_optional(&mut *tx).await?
                .map(|r| (r.id, r.ownership_revision));
            actual.map(|(id, revision)| PlaybackSessionFence {
                id,
                ownership_revision: revision as u64,
            })
        } else {
            None
        };
        let require_fence = reliable
            || matches!(
                action,
                crate::api::types::companion::live::Control::Stop
            );
        if require_fence
            && (control_epoch != epoch as u64 || expected != actual)
        {
            return Err(CompanionError::Conflict("session_owner_changed"));
        }
        if require_fence && expected.is_none() {
            let playing: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_active_sessions WHERE owner_id=$1 AND incarnation=$2) AS "playing!""#,
                actor.owner_id, incarnation).fetch_one(&mut *tx).await?;
            if playing {
                return Err(CompanionError::Conflict("session_fence_required"));
            }
        }
        if matches!(
            action,
            crate::api::types::companion::live::Control::Play
                | crate::api::types::companion::live::Control::Seek { .. }
        ) {
            let busy: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_active_execution_claims WHERE owner_id=$1 AND (incarnation=$2 OR receiver_client_device_id=$3) AND kind IN ('transfer','transfer_compensation') AND execution IN ('pending','authorized','unknown')) AS "busy!""#,
                actor.owner_id, incarnation, client).fetch_one(&mut *tx).await?;
            if busy {
                return Err(CompanionError::Conflict("handoff_in_progress"));
            }
        }
        if let Some(generation) = action.generation() {
            let snapshot =
                Self::snapshot_on(&mut tx, actor.owner_id, incarnation).await?;
            if snapshot.fence.local_generation != generation {
                return Err(CompanionError::Conflict("context_changed"));
            }
        }
        Self::finish(tx, actor).await?;
        Ok(actual)
    }
}

impl PostgresCompanionRepository {
    pub async fn own_connected_playback_authority(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
    ) -> Result<ReceiverPlaybackAuthority> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let authority = Self::own_playback_authority_on(
            &mut tx,
            actor.owner_id,
            incarnation,
        )
        .await?;
        Self::finish(tx, actor).await?;
        Ok(authority)
    }
    pub(in super::super) async fn own_playback_authority_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<ReceiverPlaybackAuthority> {
        let epoch: i64 = sqlx::query_scalar!("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2",
            owner, incarnation).fetch_one(&mut **tx).await?;
        let active =
            Self::active_playback_session_on(tx, owner, incarnation).await?;
        let session = active.as_ref().map(|s| PlaybackSessionFence {
            id: s.id,
            ownership_revision: s.ownership_revision,
        });
        let context = active.map(|s| s.context);
        Ok(ReceiverPlaybackAuthority {
            incarnation,
            control_epoch: epoch as u64,
            session,
            context,
        })
    }
    pub(in super::super) async fn active_playback_session_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<Option<PlaybackSession>> {
        let row = sqlx::query_as!(SessionRow, "SELECT s.id,s.ownership_revision,s.owner_client_device_id,s.owner_incarnation,s.context,s.queue_revision FROM companion_active_sessions a JOIN companion_playback_sessions s ON s.owner_id=a.owner_id AND s.id=a.session_id AND s.owner_incarnation=a.incarnation WHERE a.owner_id=$1 AND a.incarnation=$2",
            owner, incarnation).fetch_optional(&mut **tx).await?;
        row.map(session).transpose()
    }
    pub(in super::super) async fn project_connected_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
    ) -> Result<()> {
        if let Some(context) = &snapshot.context {
            let queue =
                Self::queue_preflight(tx, owner, receiver.incarnation).await?;
            let session = Self::ensure_playback_session(
                tx,
                owner,
                receiver,
                context,
                queue.snapshot().revision,
            )
            .await?;
            Self::record_session_timeline(
                tx,
                owner,
                &session,
                snapshot.state,
                snapshot.position.as_ref(),
            )
            .await?;
        } else {
            sqlx::query!("DELETE FROM companion_active_sessions a WHERE a.owner_id=$1 AND a.incarnation=$2 AND NOT EXISTS(SELECT 1 FROM companion_active_execution_claims o WHERE o.owner_id=a.owner_id AND o.incarnation=a.incarnation AND o.execution IN ('pending','authorized','unknown'))",
                owner, receiver.incarnation).execute(&mut **tx).await?;
        }
        Ok(())
    }
}

impl PostgresCompanionRepository {
    pub async fn live_stop_closure_observed(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        previous_epoch: u64,
    ) -> Result<bool> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let exists: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_native_closures WHERE owner_id=$1 AND incarnation=$2 AND control_epoch=$3) AS "exists!""#,
            actor.owner_id, incarnation, previous_epoch as i64).fetch_one(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(exists)
    }
}

impl PostgresCompanionRepository {
    pub async fn bind_connected_executor_live_run(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        run: Uuid,
    ) -> Result<()> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        if run.is_nil() {
            return Err(CompanionError::Invalid("invalid_live_run"));
        }
        let updated = sqlx::query!("UPDATE companion_receiver_executors SET live_run_id=$3 WHERE owner_id=$1 AND incarnation=$2 AND (live_run_id IS NULL OR live_run_id=$3)",
            actor.owner_id, incarnation, run).execute(&mut *tx).await?;
        if updated.rows_affected() != 1 {
            return Err(CompanionError::Conflict("executor_identity_changed"));
        }
        Self::finish(tx, actor).await?;
        Ok(())
    }
    pub async fn resume_connected_executor_live_run(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        run: Uuid,
    ) -> Result<Option<ReceiverPresence>> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut receiver =
            Self::receiver(&mut tx, actor.owner_id, incarnation).await?;
        if receiver.auth_session_id != actor.auth_session_id
            || !receiver.is_current
            || receiver.withdrawn
        {
            return Err(CompanionError::NotFound);
        }
        let matching: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2 AND live_run_id=$3) AS "matching!""#,
            actor.owner_id, incarnation, run).fetch_one(&mut *tx).await?;
        if !matching {
            Self::finish(tx, actor).await?;
            return Ok(None);
        }
        let authority =
            Self::authority(&mut tx, actor.owner_id, actor.auth_session_id)
                .await?;
        receiver.sequence = receiver
            .sequence
            .checked_add(1)
            .ok_or(CompanionError::Capacity)?;
        receiver.expires_at = (Self::now(&mut tx).await?
            + Duration::seconds(PRESENCE_SECONDS))
        .min(authority.expires);
        sqlx::query!("UPDATE companion_receivers SET sequence=$3,expires_at=$4 WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, incarnation, receiver.sequence, receiver.expires_at).execute(&mut *tx).await?;
        let presence =
            Self::presence(&mut tx, actor.owner_id, &receiver).await?;
        Self::finish(tx, actor).await?;
        Ok(Some(presence))
    }
}

impl PostgresCompanionRepository {
    pub(in super::super) async fn closed_predecessor_chain(
        tx: &mut Tx<'_>,
        owner: Uuid,
        previous: Uuid,
        current: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"WITH RECURSIVE closed(incarnation,depth) AS (SELECT $2::uuid,0 UNION ALL SELECT f.current_incarnation,c.depth+1 FROM closed c JOIN companion_executor_closures f ON f.owner_id=$1 AND f.previous_incarnation=c.incarnation WHERE c.depth<64) SELECT EXISTS(SELECT 1 FROM closed WHERE incarnation=$3) AS "closed!""#,
            owner, previous, current).fetch_one(&mut **tx).await?)
    }
}

impl PostgresCompanionRepository {
    pub(in super::super) async fn prune_reliable_history(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<()> {
        sqlx::query!("DELETE FROM companion_closure_attempts a WHERE a.owner_id=$1 AND a.created_at<clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=a.owner_id AND o.incarnation IN (a.previous_incarnation,a.endpoint_incarnation) AND o.execution IN ('pending','authorized','unknown'))",
            owner).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM companion_executor_closures c WHERE c.owner_id=$1 AND c.created_at<clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM companion_playback_sessions s WHERE s.owner_id=c.owner_id AND s.owner_incarnation=c.previous_incarnation) AND NOT EXISTS(SELECT 1 FROM companion_executor_closures p WHERE p.owner_id=c.owner_id AND p.current_incarnation=c.previous_incarnation) AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=c.owner_id AND o.incarnation=c.previous_incarnation AND (o.execution IN ('pending','authorized','unknown') OR o.retained_until>clock_timestamp()))",
            owner).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM companion_native_closures c WHERE c.owner_id=$1 AND c.created_at<clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=c.owner_id AND o.incarnation=c.incarnation AND (o.execution IN ('pending','authorized','unknown') OR o.retained_until>clock_timestamp()))",
            owner).execute(&mut **tx).await?;
        sqlx::query!("DELETE FROM companion_separate_starts s WHERE s.owner_id=$1 AND s.created_at<clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM companion_connected_operations o WHERE o.owner_id=s.owner_id AND o.id IN (s.operation_id,s.blocker_operation_id) AND (o.execution IN ('pending','authorized','unknown') OR o.retained_until>clock_timestamp()))",
            owner).execute(&mut **tx).await?;
        let count: i64 = sqlx::query_scalar!(r#"SELECT (SELECT count(*) FROM companion_executor_closures WHERE owner_id=$1)+(SELECT count(*) FROM companion_native_closures WHERE owner_id=$1)+(SELECT count(*) FROM companion_separate_starts WHERE owner_id=$1)+(SELECT count(*) FROM companion_closure_attempts WHERE owner_id=$1) AS "count!""#,
            owner).fetch_one(&mut **tx).await?;
        if count >= commands::MAX_OPERATIONS {
            return Err(CompanionError::Capacity);
        }
        Ok(())
    }
}

impl PostgresCompanionRepository {
    /// Used only after an explicit recovery's domain phase proved the original
    /// delivery positively unused and issued this exact successor. Passive
    /// publication/readback must continue using ensure_playback_session.
    pub(in super::super) async fn establish_explicit_recovery_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
        context: &PlaybackContext,
        queue_revision: u64,
    ) -> Result<()> {
        let row = sqlx::query_as!(SessionRow, "SELECT id,ownership_revision,owner_client_device_id,owner_incarnation,context,queue_revision FROM companion_playback_sessions WHERE owner_id=$1 AND identity_key=$2 FOR UPDATE",
            owner, identity(context)).fetch_optional(&mut **tx).await?;
        if let Some(row) = row {
            let mut value = session(row)?;
            if value.owner_client_device_id != receiver.client_device_id {
                return Err(CompanionError::Conflict("session_owner_changed"));
            }
            if value.owner_incarnation != receiver.incarnation {
                value.ownership_revision = value
                    .ownership_revision
                    .checked_add(1)
                    .ok_or(CompanionError::Capacity)?;
            }
            value.owner_incarnation = receiver.incarnation;
            value.context = context.clone();
            value.queue_revision = queue_revision;
            Self::save_playback_session(tx, owner, &value).await?;
        } else {
            Self::ensure_playback_session(
                tx,
                owner,
                receiver,
                context,
                queue_revision,
            )
            .await?;
        }
        Ok(())
    }
}

impl PostgresCompanionRepository {
    /// Queue/channel continuation changes the native item, not the user's
    /// logical playback session. Called only from an observed domain successor.
    pub(in super::super) async fn continue_playback_session(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
        context: &PlaybackContext,
        queue_revision: u64,
    ) -> Result<()> {
        let row = sqlx::query_as!(SessionRow, "SELECT s.id,s.ownership_revision,s.owner_client_device_id,s.owner_incarnation,s.context,s.queue_revision FROM companion_active_sessions a JOIN companion_playback_sessions s ON s.owner_id=a.owner_id AND s.id=a.session_id WHERE a.owner_id=$1 AND a.incarnation=$2 FOR UPDATE OF s",
            owner, receiver.incarnation).fetch_optional(&mut **tx).await?;
        let Some(row) = row else {
            Self::ensure_playback_session(
                tx,
                owner,
                receiver,
                context,
                queue_revision,
            )
            .await?;
            return Ok(());
        };
        let mut value = session(row)?;
        if value.owner_client_device_id != receiver.client_device_id
            || value.owner_incarnation != receiver.incarnation
        {
            return Err(CompanionError::Conflict("session_owner_changed"));
        }
        let key = identity(context);
        let conflicting: Option<Uuid> = sqlx::query_scalar!("SELECT id FROM companion_playback_sessions WHERE owner_id=$1 AND identity_key=$2 AND id<>$3 FOR UPDATE",
            owner, &key, value.id).fetch_optional(&mut **tx).await?;
        if let Some(conflicting) = conflicting {
            let active: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM companion_active_sessions a JOIN companion_receivers r ON r.owner_id=a.owner_id AND r.incarnation=a.incarnation WHERE a.owner_id=$1 AND a.session_id=$2 AND r.is_current AND NOT r.withdrawn) AS "active!""#,
                owner, conflicting).fetch_one(&mut **tx).await?;
            if active {
                return Err(CompanionError::Conflict("session_owner_changed"));
            }
            sqlx::query!("UPDATE companion_playback_sessions SET identity_key=identity_key||':continued-history:'||id::text WHERE owner_id=$1 AND id=$2",
                owner, conflicting).execute(&mut **tx).await?;
        }
        sqlx::query!("UPDATE companion_playback_sessions SET identity_key=$3 WHERE owner_id=$1 AND id=$2",
            owner, value.id, key).execute(&mut **tx).await?;
        value.context = context.clone();
        value.queue_revision = queue_revision;
        Self::save_playback_session(tx, owner, &value).await?;
        Ok(())
    }
}

impl PostgresCompanionRepository {
    /// Only for whole-process termination + held exclusive-lock proof. Normal
    /// native-generation closure and executable permits retain exact fencing.
    pub(in super::super) async fn historical_process_fence_is_bound(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
        known: &ReceiverFence,
        terminated_executor: Option<Uuid>,
    ) -> Result<bool> {
        if known.incarnation != incarnation {
            return Ok(false);
        }
        let row = sqlx::query!(r#"SELECT r.control_epoch,s.snapshot AS "snapshot?",e.executor_instance_id AS "executor_instance_id?" FROM companion_receivers r LEFT JOIN companion_connected_states s ON s.owner_id=r.owner_id AND s.incarnation=r.incarnation LEFT JOIN companion_receiver_executors e ON e.owner_id=r.owner_id AND e.incarnation=r.incarnation WHERE r.owner_id=$1 AND r.incarnation=$2"#,
            owner, incarnation).fetch_one(&mut **tx).await?;
        let epoch: i64 = row.control_epoch;
        if epoch < 0
            || known.control_epoch > epoch as u64
            || known.local_generation == 0
            || known.local_generation > i64::MAX as u64
        {
            return Ok(false);
        }
        let registered_death = terminated_executor.is_some()
            && terminated_executor == row.executor_instance_id;
        if let Some(value) = row.snapshot {
            // A retired projection can lag the server's fencing epoch. Read it
            // as history. Exact registered process death also covers a journal
            // generation whose publication never committed.
            let snapshot: ReceiverSnapshot = serde_json::from_value(value)?;
            return Ok(snapshot.fence.incarnation == known.incarnation
                && snapshot.fence.control_epoch <= epoch as u64
                && (known.local_generation
                    <= snapshot.fence.local_generation
                    || registered_death));
        }
        // Whole-process death also covers generations never published. Require
        // the exact registered process; never invent a historical snapshot.
        Ok(registered_death)
    }
}
