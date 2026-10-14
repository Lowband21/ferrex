//! Explicit permanent Now consumes only the eligible automatic return, before
//! its source Close or target Start can change a protected ordinary fence.
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ContinuationRef, DomainOutcome, SupersedeChannelReturnRequest,
        },
    },
    domain::{
        companion::connected::{ConnectedOperation, NowReturn},
        content_access::AuthorizedCorpus,
    },
};
use phases::{PhaseOutcome, domain_failure};

fn channel_ids(snapshot: &ReceiverSnapshot, action: &Action) -> Vec<Uuid> {
    let mut ids = match &snapshot.context {
        Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
            vec![ticket.channel_id]
        }
        Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
            vec![ticket.ticket.channel_id]
        }
        _ => vec![],
    };
    if let Action::PlaySelected {
        target:
            StartTarget::FiniteChannel { channel_id }
            | StartTarget::PersonalChannel { channel_id },
        ..
    } = action
    {
        ids.push(*channel_id);
    }
    ids
}

impl PostgresCompanionRepository {
    pub(super) async fn capture_connected_now_return(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        action: &Action,
    ) -> Result<Option<NowReturn>> {
        let queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            receiver.incarnation,
        )
        .await?;
        if queue.snapshot().boundary_pending {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        let Some(token_id) = queue.retained_token_id() else {
            PostgresChannelRepository::new(self.pool.clone())
                .lock_connected_sources_in_transaction(
                    tx,
                    corpus,
                    &channel_ids(snapshot, action),
                    &[],
                )
                .await
                .map_err(domain_failure)?;
            return Ok(None);
        };
        if !matches!(
            queue.snapshot().continuation,
            Some(ContextKind::FiniteChannel | ContextKind::PersonalChannel)
        ) || snapshot.context.is_some()
            && !matches!(
                snapshot.context,
                Some(PlaybackContext::Ordinary { .. })
            )
        {
            return Err(CompanionError::Conflict(
                "queue_return_requires_reconciliation",
            ));
        }
        let mode = PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &channel_ids(snapshot, action),
                &[ContinuationRef { token_id }],
            )
            .await
            .map_err(domain_failure)?;
        Ok(Some(NowReturn {
            request: SupersedeChannelReturnRequest {
                command_id: Uuid::now_v7(),
                device_id: receiver.client_device_id,
                continuation: ContinuationRef { token_id },
                expected_mode_revision: mode.revision,
            },
            negotiation: ChannelNegotiation {
                collection_source_version: Some(1),
                personal_channels_version: Some(1),
            },
        }))
    }

    pub(super) async fn preflight_connected_now_return(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        operation: &ConnectedOperation,
    ) -> Result<()> {
        let queue = Self::queue_preflight(
            tx,
            corpus.account_id(),
            receiver.incarnation,
        )
        .await?;
        if queue.snapshot().boundary_pending {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        let saved = operation
            .now_return()
            .map(|r| r.request.continuation.token_id);
        if queue.retained_token_id() != saved {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let refs: Vec<_> = saved
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &channel_ids(snapshot, &operation.request().action),
                &refs,
            )
            .await
            .map_err(domain_failure)?;
        Ok(())
    }

    pub(super) async fn apply_connected_now_return(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        operation: &ConnectedOperation,
    ) -> Result<()> {
        let Some(saved) = operation.now_return() else {
            return Ok(());
        };
        let mut queue = Self::load_connected_queue(
            tx,
            corpus.account_id(),
            receiver.incarnation,
        )
        .await?;
        if queue.retained_token_id()
            != Some(saved.request.continuation.token_id)
        {
            return Err(CompanionError::Conflict("queue_changed"));
        }
        let before = queue.snapshot().revision;
        match self
            .apply_connected_domain_phase(
                tx,
                corpus,
                operation.request().operation_id,
                &saved.request,
                None,
                saved.negotiation,
            )
            .await?
        {
            PhaseOutcome::Applied {
                receipt,
                prepared: None,
            } if receipt.outcome == DomainOutcome::ReturnSuperseded
                && receipt.issued.is_none()
                && receipt.continuation.is_none()
                && receipt.observation_command_id.is_none() =>
            {
                ()
            }
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_reconcile_required",
                ));
            }
        }
        queue
            .superseded_return(before, saved.request.continuation.token_id)
            .map_err(admission)?;
        Self::save_connected_queue(
            tx,
            corpus.account_id(),
            receiver.incarnation,
            before,
            &queue,
        )
        .await
    }
}
