//! Pure native controls keep their original channel delivery. They do not
//! manufacture domain Pause/Resume/Checkpoint or alter watch completion state.
use super::*;
use crate::database::repositories::channels::{
    PostgresChannelRepository, continuation::ContinuationRef,
};
impl PostgresCompanionRepository {
    pub fn with_connected_channel_controls(mut self) -> Self {
        self.connected_channel_controls = true;
        self
    }
    pub(super) async fn connected_control_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
        fresh: bool,
        action: &Action,
    ) -> Result<()> {
        let channel = match snapshot.context.as_ref() {
            Some(PlaybackContext::Ordinary { .. }) => {
                return self
                    .ordinary_control_authority(
                        tx, actor, corpus, receiver, snapshot, fresh,
                    )
                    .await;
            }
            Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
                ticket.channel_id
            }
            Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
                ticket.ticket.channel_id
            }
            None if snapshot.state == RuntimeState::Idle
                && matches!(
                    action,
                    Action::SetVolume { .. } | Action::SetMuted { .. }
                ) =>
            {
                return self
                    .idle_connected_queue_authority(
                        tx, actor, corpus, receiver, snapshot,
                    )
                    .await;
            }
            None => {
                return Err(CompanionError::Conflict("unsupported_context"));
            }
        };
        if !self.connected_channel_controls {
            return Err(CompanionError::Conflict("unsupported_context"));
        }
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        snapshot.validate().map_err(admission)?;
        let queue =
            Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                .await?;
        if queue.snapshot().boundary_pending {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        let refs: Vec<_> = queue
            .retained_token_id()
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &[channel],
                &refs,
            )
            .await
            .map_err(super::super::phases::domain_failure)?;
        // Real server-owned delivery/device/mode/session validation remains the
        // shared channel context reader; native state alone grants no control.
        self.connected_context(
            tx,
            actor.owner_id,
            receiver,
            snapshot.context.as_ref(),
        )
        .await
    }
    pub(super) async fn idle_connected_queue_authority(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
        snapshot: &ReceiverSnapshot,
    ) -> Result<()> {
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        snapshot.validate().map_err(admission)?;
        if snapshot.context.is_some() || snapshot.state != RuntimeState::Idle {
            return Err(CompanionError::Conflict("context_changed"));
        }
        let queue =
            Self::queue_preflight(tx, actor.owner_id, receiver.incarnation)
                .await?;
        if queue.snapshot().boundary_pending {
            return Err(CompanionError::Conflict("receiver_busy"));
        }
        let refs: Vec<_> = queue
            .retained_token_id()
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(tx, corpus, &[], &refs)
            .await
            .map_err(super::super::phases::domain_failure)?;
        Ok(())
    }
}
