//! Explicit old/new scope carry for known unused one-off recovery. Caller has
//! already proved same immutable device/client/server and original Full family.
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{ContinuationRef, DomainOutcome, DomainReceipt},
    },
    domain::companion::connected::{
        boundary::BoundaryOperation, queue::ConnectedQueue,
    },
};
impl PostgresCompanionRepository {
    /// A saved Waiting Resume proves that this origin never issued a target.
    /// This does not infer safety from timeout, Unknown or an idle publication.
    pub(super) async fn queue_for_explicit_resume(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        intent: &SubmitQueuePlaybackResume,
        channels: &[Uuid],
    ) -> Result<(ConnectedQueue, Uuid)> {
        let Some(retired) = &intent.retired_queue else {
            let queue =
                Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                    .await?;
            if queue.snapshot().revision != intent.expected_queue_revision {
                return Err(CompanionError::Conflict("queue_changed"));
            }
            return Ok((queue, receiver.incarnation));
        };
        if retired.origin_operation_id == intent.command.operation_id {
            return Err(CompanionError::Conflict("retired_queue_unavailable"));
        }
        let (_, origin) = Box::pin(self.retired_waiting_queue(
            tx,
            actor,
            corpus,
            receiver,
            retired.origin_operation_id,
        ))
        .await?;
        let queue = self
            .carry_retired_queue_for_recovery(
                tx,
                actor,
                corpus,
                receiver,
                origin,
                Some(retired.expected_queue_revision),
                intent.expected_queue_revision,
                channels,
            )
            .await?;
        Ok((queue, origin))
    }
    /// Pure origin/Full-family/Waiting proof shared by factual reads and carry.
    /// It takes no queue ownership or dispatch authority and writes no facts.
    pub(super) async fn retired_waiting_queue(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        origin_operation_id: Uuid,
    ) -> Result<(ConnectedQueue, Uuid)> {
        let row = sqlx::query("SELECT kind,document,receiver_session_id,incarnation,endpoint_identity_version,origin_server_id,receiver_device_session_id,receiver_client_device_id FROM companion_connected_operations WHERE owner_id=$1 AND id=$2 FOR UPDATE")
            .bind(actor.owner_id).bind(origin_operation_id).fetch_optional(&mut **tx).await?.ok_or(CompanionError::NotFound)?;
        if row.try_get::<Option<i16>, _>("endpoint_identity_version")?
            != Some(1)
            || row.try_get::<Option<Uuid>, _>("origin_server_id")?
                != Some(corpus.server_id())
            || row.try_get::<Option<Uuid>, _>("receiver_device_session_id")?
                != Some(receiver.device_session_id)
            || row.try_get::<Option<Uuid>, _>("receiver_client_device_id")?
                != Some(receiver.client_device_id)
        {
            return Err(CompanionError::NotFound);
        }
        let original_auth: Uuid = row.try_get("receiver_session_id")?;
        let origin: Uuid = row.try_get("incarnation")?;
        if origin == receiver.incarnation {
            return Err(CompanionError::Conflict("retired_queue_unavailable"));
        }
        if original_auth != receiver.auth_session_id
            && self
                .retired_operation_authority(
                    tx,
                    CompanionActor {
                        owner_id: actor.owner_id,
                        auth_session_id: receiver.auth_session_id,
                    },
                    corpus,
                    origin_operation_id,
                    original_auth,
                )
                .await?
                != RecoveredEndpoint::Receiver
        {
            return Err(CompanionError::NotFound);
        }
        let kind: String = row.try_get("kind")?;
        let document: Value = row.try_get("document")?;
        let known_waiting = match kind.as_str() {
            "queue_boundary" => {
                let old: BoundaryOperation = serde_json::from_value(document)?;
                old.receipt.eof_accepted
                    && old.receipt.state == QueueBoundaryState::Waiting
                    && old.receipt.execution_id.is_none()
                    && old.receipt.target_failed_before_effect.is_none()
            }
            "command" => {
                let old: ConnectedOperation = serde_json::from_value(document)?;
                old.queue_return_resume().is_some()
                    && old.channel_start_outcome()
                        == Some(ChannelStartOutcome::Waiting)
                    && old.receipt().execution == Execution::Observed
                    && old.receipt().execution_id.is_none()
            }
            _ => false,
        };
        if !known_waiting {
            return Err(CompanionError::Conflict(
                "known_waiting_return_required",
            ));
        }
        let source = Self::queue_preflight(tx, actor.owner_id, origin).await?;
        let token = source
            .retained_token_id()
            .ok_or(CompanionError::Conflict("continuation_unavailable"))?;
        let phase: Option<(Uuid, Option<Value>, Option<Uuid>)> = sqlx::query_as("SELECT domain_command_id,first_fact,output_token_id FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='resume' FOR UPDATE")
            .bind(actor.owner_id).bind(origin_operation_id).fetch_optional(&mut **tx).await?;
        let Some((command_id, Some(fact), Some(output))) = phase else {
            return Err(CompanionError::Conflict("queue_evidence_unavailable"));
        };
        let fact: DomainReceipt = serde_json::from_value(fact)?;
        if output != token
            || fact.command_id != command_id
            || fact.outcome != DomainOutcome::Waiting
            || fact.issued.is_some()
            || fact.observation_command_id.is_some()
            || fact.continuation.map(|c| c.token_id) != Some(token)
        {
            return Err(CompanionError::Conflict(
                "known_waiting_return_required",
            ));
        }
        Ok((source, origin))
    }
    pub(super) async fn carry_retired_queue_for_recovery(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        origin: Uuid,
        source_revision: Option<u64>,
        destination_revision: u64,
        channels: &[Uuid],
    ) -> Result<ConnectedQueue> {
        let destination =
            Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                .await?;
        if destination.snapshot().revision != destination_revision {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        if origin == receiver.incarnation {
            if source_revision.is_some() {
                return Err(CompanionError::Conflict(
                    "retired_queue_unavailable",
                ));
            }
            return Ok(destination);
        }
        let source = Self::queue_preflight(tx, actor.owner_id, origin).await?;
        if source.snapshot().entries.is_empty()
            && source.retained_token_id().is_none()
            && !source.snapshot().boundary_pending
        {
            if source_revision.is_some_and(|r| r != source.snapshot().revision)
            {
                return Err(CompanionError::Conflict("queue_changed"));
            }
            return Ok(destination);
        }
        let source_revision = source_revision
            .ok_or(CompanionError::Conflict("old_queue_recovery_required"))?;
        if source.snapshot().revision != source_revision
            || source.snapshot().boundary_pending
            || destination.snapshot().boundary_pending
            || !destination.snapshot().entries.is_empty()
            || destination.retained_token_id().is_some()
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let unresolved:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2 AND execution IN ('pending','authorized','unknown'))")
            .bind(actor.owner_id).bind(origin).fetch_one(&mut **tx).await?;
        if unresolved {
            return Err(CompanionError::Conflict(
                "old_queue_execution_unresolved",
            ));
        }
        let refs: Vec<_> =
            [source.retained_token_id(), destination.retained_token_id()]
                .into_iter()
                .flatten()
                .map(|token_id| ContinuationRef { token_id })
                .collect();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(tx, corpus, channels, &refs)
            .await
            .map_err(super::super::phases::domain_failure)?;
        let mut current_source =
            Self::load_connected_queue(tx, actor.owner_id, origin).await?;
        let mut current_destination = Self::load_connected_queue(
            tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        if current_source != source || current_destination != destination {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        current_source
            .carry_same_device_to(
                source_revision,
                &mut current_destination,
                destination_revision,
            )
            .map_err(admission)?;
        Self::save_connected_queue(
            tx,
            actor.owner_id,
            origin,
            source_revision,
            &current_source,
        )
        .await?;
        Self::save_connected_queue(
            tx,
            actor.owner_id,
            receiver.incarnation,
            destination_revision,
            &current_destination,
        )
        .await?;
        Ok(current_destination)
    }
}
