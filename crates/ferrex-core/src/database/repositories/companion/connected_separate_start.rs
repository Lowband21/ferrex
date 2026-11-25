//! Explicit separate playback is consent to historical uncertainty, never a
//! closure witness or compensation. Old authority cannot be resumed by readback.
use super::*;
use crate::domain::content_access::AuthorizedCorpus;

impl PostgresCompanionRepository {
    pub async fn submit_separate_connected_playback(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        request: SubmitSeparatePlayback,
    ) -> Result<CommandReceipt> {
        let mut tx = self.connected_command_tx(actor).await?;
        if !request.acknowledge_previous_output_may_continue
            || request.expected_blocker_sequence == 0
            || !matches!(
                request.command.action,
                Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
            )
            || request.command.operation_id == request.blocker_operation_id
        {
            return Err(CompanionError::Invalid(
                "separate_playback_consent_required",
            ));
        }
        let saved: Option<Value> = sqlx::query_scalar!("SELECT request FROM companion_separate_starts WHERE owner_id=$1 AND operation_id=$2",
            actor.owner_id, request.command.operation_id).fetch_optional(&mut *tx).await?;
        if let Some(saved) = saved {
            if saved != serde_json::to_value(&request)? {
                return Err(CompanionError::Conflict("command_id_reused"));
            }
            let receipt = self
                .submit_connected_command_on(
                    &mut tx,
                    actor,
                    corpus,
                    request.command,
                    Some(RELIABLE_TRANSFER_VERSION),
                )
                .await?;
            Self::finish(tx, actor).await?;
            return Ok(receipt);
        }
        Self::prune_reliable_history(&mut tx, actor.owner_id).await?;
        rules::boundary::fresh_id(
            request.command.operation_id,
            request.command.issued_at,
            Self::now(&mut tx).await?,
        )
        .map_err(admission)?;
        let grant = self
            .connected_grant_on(&mut tx, actor, request.command.grant_id)
            .await?;
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        Self::require_reliable_executor(
            &mut tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        let snapshot =
            Self::snapshot_on(&mut tx, actor.owner_id, receiver.incarnation)
                .await?;
        if grant.revision != request.command.grant_revision
            || snapshot.expected() != request.command.expected
            || snapshot.state != RuntimeState::Idle
            || snapshot.context.is_some()
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::Conflict(
                "fresh_empty_runtime_required",
            ));
        }
        let blocker = sqlx::query!("SELECT incarnation AS \"incarnation!\",receiver_client_device_id,receiver_device_session_id,kind AS \"kind!\",execution AS \"execution!\",document AS \"document!\" FROM companion_active_execution_claims WHERE owner_id=$1 AND id=$2",
            actor.owner_id, request.blocker_operation_id).fetch_optional(&mut *tx).await?.ok_or(CompanionError::NotFound)?;
        let previous: Uuid = blocker.incarnation;
        if previous == receiver.incarnation
            // Nullable column, decoded only past the short-circuit as before.
            || blocker.receiver_client_device_id.ok_or_else(|| {
                sqlx::Error::ColumnDecode {
                    index: "\"receiver_client_device_id\"".to_owned(),
                    source: Box::new(sqlx::error::UnexpectedNullError),
                }
            })? != receiver.client_device_id
            || !matches!(
                blocker.execution.as_str(),
                "pending" | "authorized" | "unknown"
            )
        {
            return Err(CompanionError::Conflict(
                "separate_playback_blocker_changed",
            ));
        }
        let previous_row =
            Self::receiver(&mut tx, actor.owner_id, previous).await?;
        if blocker.receiver_device_session_id
            != Some(previous_row.device_session_id)
        {
            return Err(CompanionError::Conflict(
                "separate_playback_blocker_changed",
            ));
        }
        if !Self::can_start_separately_on(
            &mut tx,
            actor.owner_id,
            &receiver,
            &previous_row,
        )
        .await?
        {
            return Err(Self::connected_busy_error(
                &mut tx, actor, &receiver, true,
            )
            .await?);
        }
        if blocker.kind == "transfer" {
            Self::withdraw_transfer_for_separate_start(
                &mut tx,
                actor,
                corpus,
                request.blocker_operation_id,
                previous,
                request.expected_blocker_sequence,
            )
            .await?;
        } else {
            let document: Value = blocker.document;
            if document
                .pointer("/receipt/sequence")
                .and_then(Value::as_u64)
                != Some(request.expected_blocker_sequence)
            {
                return Err(CompanionError::Conflict("operation_changed"));
            }
            sqlx::query!("UPDATE companion_connected_operations SET execution='superseded' WHERE owner_id=$1 AND id=$2",
                actor.owner_id, request.blocker_operation_id).execute(&mut *tx).await?;
        }
        sqlx::query!("UPDATE companion_receivers SET withdrawn=true,is_current=false,control_epoch=control_epoch+1 WHERE owner_id=$1 AND incarnation=$2",
            actor.owner_id, previous).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO companion_separate_starts(owner_id,operation_id,blocker_operation_id,previous_incarnation,request) VALUES($1,$2,$3,$4,$5)",
            actor.owner_id, request.command.operation_id, request.blocker_operation_id, previous, serde_json::to_value(&request)?).execute(&mut *tx).await?;
        let receipt = self
            .submit_connected_command_on(
                &mut tx,
                actor,
                corpus,
                request.command,
                Some(RELIABLE_TRANSFER_VERSION),
            )
            .await?;
        Self::finish(tx, actor).await?;
        Ok(receipt)
    }
}
