//! Opted-in readiness and factual cold executor closure. Same transfer aggregate.
use super::*;
use crate::database::repositories::channels::continuation::SuspendRequest;

pub(super) fn progress(observation: IdentifiedObservation) -> ProgressIdentity {
    match observation {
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
    }
}
impl PostgresCompanionRepository {
    pub(in super::super) async fn withdraw_transfer_for_separate_start(
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        previous: Uuid,
        expected_sequence: u64,
    ) -> Result<()> {
        let mut stored = Self::load_transfer(tx, actor.owner_id, id).await?;
        Self::transfer_content(tx, corpus, &stored).await?;
        if stored.operation.receipt.sequence != expected_sequence {
            return Err(CompanionError::Conflict("operation_changed"));
        }
        stored
            .operation
            .withdraw_for_separate_playback(previous)
            .map_err(admission)?;
        Self::save_transfer(tx, actor.owner_id, &stored).await?;
        Ok(())
    }

    pub async fn connected_transfer_preflight(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<TransferPreflightDescriptor> {
        let mut tx = self.connected_command_tx(actor).await?;
        let mut stored =
            Self::load_transfer(&mut tx, actor.owner_id, id).await?;
        Self::transfer_endpoint(&mut tx, actor, &stored.accepted.destination)
            .await?;
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        self.transfer_pair_authority(&mut tx, actor, corpus, &stored)
            .await?;
        self.transfer_preflight(&mut tx, corpus, &stored.accepted)
            .await?;
        let now = Self::now(&mut tx).await?;
        if stored.operation.receipt.state != TransferState::Accepted
            || now >= stored.operation.request.expires_at
        {
            return Err(CompanionError::Conflict("operation_expired"));
        }
        let facts = stored
            .operation
            .receipt
            .reliable
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_protocol"))?;
        let media = stored
            .operation
            .request
            .source
            .expected
            .context
            .as_ref()
            .ok_or(CompanionError::Conflict("unsupported_context"))?
            .media_id();
        let libraries: Vec<Uuid> =
            corpus.library_ids().iter().map(|l| l.0).collect();
        let query = match media {
            ferrex_model::MediaID::Movie(_) => {
                "SELECT m.file_id FROM movie_references m JOIN media_files f ON f.id=m.file_id WHERE m.id=$1 AND m.library_id=ANY($2::uuid[]) AND f.library_id=m.library_id AND f.media_id=m.id AND f.media_type='movie' AND f.is_available"
            }
            ferrex_model::MediaID::Episode(_) => {
                "SELECT e.file_id FROM episode_references e JOIN series s ON s.id=e.series_id JOIN media_files f ON f.id=e.file_id WHERE e.id=$1 AND s.library_id=ANY($2::uuid[]) AND f.library_id=s.library_id AND f.media_id=e.id AND f.media_type='episode' AND f.is_available"
            }
            _ => return Err(CompanionError::Conflict("unsupported_context")),
        };
        let file: Uuid = sqlx::query_scalar(query)
            .bind(media.as_uuid())
            .bind(libraries)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(CompanionError::NotFound)?;
        let descriptor = match &stored.operation.destination_preflight {
            Some(old) if old.file_id == file && old.media_id == media => {
                old.clone()
            }
            Some(_) => {
                return Err(CompanionError::Conflict(
                    "preflight_media_changed",
                ));
            }
            None => TransferPreflightDescriptor {
                version: 1,
                operation_id: stored.accepted.request.operation_id,
                preparation_id: Uuid::now_v7(),
                media_id: media,
                file_id: file,
                ticket_path: format!("/api/v1/stream/{file}/ticket"),
                stream_path: format!("/api/v1/stream/{file}"),
                expires_at: stored.operation.request.expires_at,
                desired_state: facts.desired_state,
                track_preferences: facts.track_preferences.clone(),
            },
        };
        if stored.operation.destination_preflight.is_none() {
            stored.operation.destination_preflight = Some(descriptor.clone());
            Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        }
        Self::finish(tx, actor).await?;
        Ok(descriptor)
    }

    pub async fn ready_connected_transfer_destination(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        packet: ReadyTransferDestination,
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
        Self::transfer_content(&mut tx, corpus, &stored).await?;
        if stored.operation.destination_readiness.as_ref() == Some(&packet) {
            let receipt = stored.operation.receipt;
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        if !stored.destination_delivered {
            return Err(CompanionError::Conflict("delivery_required"));
        }
        self.transfer_pair_authority(&mut tx, actor, corpus, &stored)
            .await?;
        let repository = self
            .transfer_preflight(&mut tx, corpus, &stored.accepted)
            .await?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, destination.incarnation)
                .await?;
        packet.runtime.admit_after(&latest).map_err(admission)?;
        if !queue_support(&packet.runtime, &stored.accepted.source_queue) {
            return Err(CompanionError::Conflict("unsupported_action"));
        }
        stored
            .operation
            .ready_destination(packet.clone(), Self::now(&mut tx).await?)
            .map_err(admission)?;
        if let Some(closed) = &packet.replaced {
            closed.snapshot.admit_after(&latest).map_err(admission)?;
            let context = closed.snapshot.context.as_ref().ok_or(
                CompanionError::Conflict("replacement_consent_changed"),
            )?;
            let expected =
                Self::domain_context_on(&mut tx, actor.owner_id, context)
                    .await?;
            repository
                .current_domain_context_in_transaction(
                    &mut tx,
                    corpus,
                    destination.client_device_id,
                    &expected,
                )
                .await
                .map_err(domain_failure)?;
            let request = SuspendRequest {
                command_id: Uuid::now_v7(),
                source_device_id: destination.client_device_id,
                expected,
                heartbeat: progress(closed.heartbeat.clone()),
            };
            let outcome = self
                .apply_connected_domain_phase(
                    &mut tx,
                    corpus,
                    stored.accepted.destination_operation_id,
                    &request,
                    Some(id),
                    ChannelNegotiation {
                        collection_source_version: Some(1),
                        personal_channels_version: Some(1),
                    },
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
            let consent = stored
                .operation
                .reliable_intent
                .as_ref()
                .and_then(|i| i.replacement.as_ref())
                .ok_or(CompanionError::Conflict(
                    "replacement_consent_required",
                ))?;
            // Dormant history is not an active receiver reservation. Preserve
            // the original queue and opaque continuation for later explicit use.
            sqlx::query("UPDATE companion_playback_sessions SET parked_queue=$3,parked_continuation=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND id=$2 AND ownership_revision=$5")
                .bind(actor.owner_id).bind(consent.session.id).bind(serde_json::to_value(&stored.accepted.destination_queue)?)
                .bind(serde_json::to_value(receipt.continuation)?).bind(consent.session.ownership_revision as i64).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM companion_active_sessions WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(destination.incarnation).execute(&mut *tx).await?;
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(destination.incarnation).bind(packet.runtime.sequence as i64).bind(serde_json::to_value(&packet.runtime)?).execute(&mut *tx).await?;
        Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
        let receipt = stored.operation.receipt;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }

    pub async fn stop_connected_receiver_playback(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        request: StoppedReceiverPlayback,
    ) -> Result<ReceiverPlaybackAuthority> {
        let mut tx = self.connected_command_tx(actor).await?;
        Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        Self::require_reliable_executor(&mut tx, actor.owner_id, incarnation)
            .await?;
        let saved = sqlx::query("SELECT request,authority FROM companion_native_closures WHERE owner_id=$1 AND incarnation=$2 AND control_epoch=$3 AND local_generation=$4")
            .bind(actor.owner_id).bind(incarnation).bind(request.expected.control_epoch as i64).bind(request.expected.local_generation as i64).fetch_optional(&mut *tx).await?;
        if let Some(saved) = saved {
            if saved.try_get::<Value, _>("request")?
                != serde_json::to_value(&request)?
            {
                return Err(CompanionError::Conflict("native_closure_changed"));
            }
            let authority =
                serde_json::from_value(saved.try_get("authority")?)?;
            Self::finish(tx, actor).await?;
            return Ok(authority);
        }
        Self::prune_reliable_history(&mut tx, actor.owner_id).await?;
        rules::boundary::fresh_id(
            request.request_id,
            request.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        request.snapshot.validate().map_err(admission)?;
        let latest =
            Self::snapshot_on(&mut tx, actor.owner_id, incarnation).await?;
        let epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).fetch_one(&mut *tx).await?;
        if request.version != 1
            || request.expected != latest.fence
            || request.expected.control_epoch != epoch as u64
            || request.expected.incarnation != incarnation
            || request.snapshot.fence.incarnation != incarnation
            || request.snapshot.fence.control_epoch
                != request
                    .expected
                    .control_epoch
                    .checked_add(1)
                    .ok_or(CompanionError::Capacity)?
            || request.snapshot.fence.local_generation
                <= request.expected.local_generation
            || request.snapshot.state != RuntimeState::Idle
            || request.snapshot.context.is_some()
            || request.snapshot.sequence <= latest.sequence
            || request.closed_executor.witness_id.get_version_num() != 7
            || request.closed_executor.executor_instance_id.is_nil()
            || request.closed_executor.dispatch_barrier > i64::MAX as u64
            || request.closed_executor.dispatch_barrier
                != request.closed_executor.drained_through
        {
            return Err(CompanionError::Conflict(
                "positive_native_stop_closure_required",
            ));
        }
        sqlx::query("UPDATE companion_receivers SET control_epoch=$3 WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).bind(request.snapshot.fence.control_epoch as i64).execute(&mut *tx).await?;
        let rows = sqlx::query("SELECT id,kind FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(actor.owner_id).bind(incarnation).fetch_all(&mut *tx).await?;
        for row in rows {
            let id: Uuid = row.try_get("id")?;
            if row.try_get::<String, _>("kind")? == "transfer" {
                let mut stored =
                    Self::load_transfer(&mut tx, actor.owner_id, id).await?;
                stored
                    .operation
                    .close_executor(incarnation)
                    .map_err(admission)?;
                // Explicit Stop revokes the original automatic fallback consent.
                // Later reconciliation cannot undo a user Stop by resuming.
                stored.operation.automatic_resume_revoked = true;
                Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
            } else {
                sqlx::query("UPDATE companion_connected_operations SET execution='superseded' WHERE owner_id=$1 AND id=$2")
                    .bind(actor.owner_id).bind(id).execute(&mut *tx).await?;
            }
        }
        sqlx::query("DELETE FROM companion_active_sessions WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).execute(&mut *tx).await?;
        sqlx::query("UPDATE companion_connected_states SET sequence=$3,snapshot=$4,updated_at=clock_timestamp() WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(incarnation).bind(request.snapshot.sequence as i64).bind(serde_json::to_value(&request.snapshot)?).execute(&mut *tx).await?;
        let authority = Self::own_playback_authority_on(
            &mut tx,
            actor.owner_id,
            incarnation,
        )
        .await?;
        sqlx::query("INSERT INTO companion_native_closures(owner_id,incarnation,control_epoch,local_generation,request,authority) VALUES($1,$2,$3,$4,$5,$6)")
            .bind(actor.owner_id).bind(incarnation).bind(request.expected.control_epoch as i64).bind(request.expected.local_generation as i64)
            .bind(serde_json::to_value(&request)?).bind(serde_json::to_value(&authority)?).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(authority)
    }

    pub async fn close_previous_connected_executor(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        request: ClosePreviousExecutor,
    ) -> Result<ExecutorClosureFacts> {
        let mut tx = self.connected_command_tx(actor).await?;
        let current =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        // Exact saved closure is historical readback, even if its original
        // successor also restarted or the old presence rows were pruned.
        let saved = sqlx::query("SELECT request,facts,client_device_id,device_session_id FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
            .bind(actor.owner_id).bind(request.previous_incarnation).fetch_optional(&mut *tx).await?;
        if let Some(saved) = saved {
            if saved.try_get::<Uuid, _>("client_device_id")?
                != current.client_device_id
                || saved.try_get::<Uuid, _>("device_session_id")?
                    != current.device_session_id
            {
                return Err(CompanionError::NotFound);
            }
            if saved.try_get::<Value, _>("request")?
                != serde_json::to_value(&request)?
            {
                let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_closure_attempts WHERE owner_id=$1 AND request_id=$2 AND previous_incarnation=$3 AND client_device_id=$4 AND device_session_id=$5 AND request=$6)")
                    .bind(actor.owner_id).bind(request.request_id).bind(request.previous_incarnation)
                    .bind(current.client_device_id).bind(current.device_session_id).bind(serde_json::to_value(&request)?).fetch_one(&mut *tx).await?;
                if !linked {
                    return Err(CompanionError::Conflict(
                        "executor_closure_changed",
                    ));
                }
            }
            let facts = serde_json::from_value(saved.try_get("facts")?)?;
            Self::finish(tx, actor).await?;
            return Ok(facts);
        }
        let previous = Self::receiver(
            &mut tx,
            actor.owner_id,
            request.previous_incarnation,
        )
        .await?;
        if previous.client_device_id != current.client_device_id
            || previous.device_session_id != current.device_session_id
            || previous.incarnation == current.incarnation
            || previous.is_current
        {
            return Err(CompanionError::NotFound);
        }
        Self::prune_reliable_history(&mut tx, actor.owner_id).await?;
        rules::boundary::fresh_id(
            request.request_id,
            request.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        let old_snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, previous.incarnation)
                .await?;
        let old_epoch: i64 = sqlx::query_scalar("SELECT control_epoch FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(previous.incarnation).fetch_one(&mut *tx).await?;
        let mut authoritative_fence = old_snapshot.fence.clone();
        authoritative_fence.control_epoch = old_epoch as u64;
        let new_snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, incarnation).await?;
        let current_executor = Self::require_reliable_executor(
            &mut tx,
            actor.owner_id,
            incarnation,
        )
        .await?;
        let old_executor: Option<Uuid> = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(previous.incarnation).fetch_optional(&mut *tx).await?;
        let ExecutorClosureProof::ExclusiveProcessLock {
            witness_id,
            exclusive_lock_id,
            terminated_executor_instance_id,
        } = &request.proof;
        if request.version != 1
            || !Self::historical_process_fence_is_bound(
                &request.expected,
                &authoritative_fence,
            )
            || request.expected.incarnation != previous.incarnation
            || request.executor_instance_id != current_executor
            || old_executor == Some(current_executor)
            || *terminated_executor_instance_id != old_executor
            || witness_id.get_version_num() != 7
            || exclusive_lock_id.is_nil()
            || new_snapshot.context.is_some()
            || new_snapshot.state != RuntimeState::Idle
        {
            return Err(CompanionError::Conflict(
                "positive_executor_closure_required",
            ));
        }
        // A native exclusive-lock attestation is necessary. The DB additionally
        // fences all future authorizations against the retired incarnation.
        sqlx::query("UPDATE companion_receivers SET withdrawn=true,is_current=false,control_epoch=control_epoch+1 WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(previous.incarnation).execute(&mut *tx).await?;
        let rows = sqlx::query("SELECT id,kind,execution FROM companion_connected_operations WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown') ORDER BY id")
            .bind(actor.owner_id).bind(previous.incarnation).fetch_all(&mut *tx).await?;
        let mut effect_unknown = false;
        for row in &rows {
            let id: Uuid = row.try_get("id")?;
            if row.try_get::<String, _>("kind")? == "transfer" {
                let mut stored =
                    Self::load_transfer(&mut tx, actor.owner_id, id).await?;
                effect_unknown |= if previous.incarnation
                    == stored.accepted.source.incarnation
                {
                    stored.operation.source_pause_effect_unknown()
                } else {
                    stored.operation.destination_load_effect_unknown()
                };
                stored
                    .operation
                    .close_executor(previous.incarnation)
                    .map_err(admission)?;
                Self::save_transfer(&mut tx, actor.owner_id, &stored).await?;
            } else {
                effect_unknown |= matches!(
                    row.try_get::<String, _>("execution")?.as_str(),
                    "authorized" | "unknown"
                );
                // The historical document is deliberately retained. Closure
                // retires execution authority, not an unknown historical effect.
                sqlx::query("UPDATE companion_connected_operations SET execution='superseded' WHERE owner_id=$1 AND id=$2")
                    .bind(actor.owner_id).bind(id).execute(&mut *tx).await?;
            }
        }
        let facts = ExecutorClosureFacts {
            authority_retired: true,
            effect_unknown,
            requires_fresh_selection: true,
            retired_operations: rows.len() as u64,
        };
        sqlx::query("INSERT INTO companion_executor_closures(owner_id,previous_incarnation,current_incarnation,request,facts,client_device_id,device_session_id) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(actor.owner_id).bind(previous.incarnation).bind(incarnation).bind(serde_json::to_value(&request)?).bind(serde_json::to_value(&facts)?).bind(current.client_device_id).bind(current.device_session_id).execute(&mut *tx).await?;
        Self::finish(tx, actor).await?;
        Ok(facts)
    }
}
