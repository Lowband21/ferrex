//! Full finite/personal identity through the existing allocated native owner.
use super::*;
use crate::{
    channel_mode::{ChannelPlaybackTicket, PlaybackContext},
    companion_receiver::ReceiverPlaybackContext,
};
#[derive(Debug)]
pub struct PendingNativeChannelStart {
    owner: NativeOwnerIdentity,
    attempt: u64,
    epoch: u64,
    correlation: Uuid,
    deadline: Instant,
    context: ReceiverPlaybackContext,
}
#[derive(Debug)]
pub struct ConfirmedNativeChannelStart {
    pending: PendingNativeChannelStart,
    snapshot: PlaybackSnapshot,
    revision: u64,
}
impl ConfirmedNativeChannelStart {
    pub fn snapshot(&self) -> &PlaybackSnapshot {
        &self.snapshot
    }
    pub fn context(&self) -> &ReceiverPlaybackContext {
        &self.pending.context
    }
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.pending.owner
    }
    pub fn correlation(&self) -> Uuid {
        self.pending.correlation
    }
    pub fn local_control_stamp(&self) -> (u64, u64) {
        (self.pending.epoch, self.revision)
    }
}
#[derive(Debug)]
pub enum NativeChannelStartReadback {
    Pending(PendingNativeChannelStart),
    Started(ConfirmedNativeChannelStart),
    Unknown,
}
fn media(
    context: &ReceiverPlaybackContext,
) -> Option<ferrex_core::player_prelude::MediaID> {
    match context {
        ReceiverPlaybackContext::FiniteChannel(ticket) => Some(ticket.media_id),
        ReceiverPlaybackContext::PersonalChannel(ticket) => {
            Some(ticket.ticket.media_id)
        }
        _ => None,
    }
}
impl PlayerDomainState {
    pub fn submit_companion_channel_start(
        &mut self,
        ticket: AllocatedNativeRuntime,
        correlation: Uuid,
        context: ReceiverPlaybackContext,
        source: PlaybackSource,
        resume: Duration,
        deadline: Instant,
    ) -> Result<PendingNativeChannelStart, ReceiverRejection> {
        self.submit_companion_channel_start_with_preferences(
            ticket,
            correlation,
            context,
            source,
            resume,
            deadline,
            NativeStartPreferences::default(),
        )
    }
    pub fn submit_companion_channel_start_with_preferences(
        &mut self,
        ticket: AllocatedNativeRuntime,
        correlation: Uuid,
        context: ReceiverPlaybackContext,
        source: PlaybackSource,
        resume: Duration,
        deadline: Instant,
        preferences: NativeStartPreferences,
    ) -> Result<PendingNativeChannelStart, ReceiverRejection> {
        self.read_empty_companion_runtime(&ticket)?;
        let media = media(&context).ok_or(ReceiverRejection::Unsupported)?;
        if correlation.is_nil()
            || Instant::now() >= deadline
            || !matches!(
                media,
                ferrex_core::player_prelude::MediaID::Movie(_)
                    | ferrex_core::player_prelude::MediaID::Episode(_)
            )
        {
            return Err(ReceiverRejection::InvalidCorrelation);
        }
        self.video_opt
            .as_mut()
            .unwrap()
            .submit_companion_start_with_preferences(
                correlation,
                &source,
                resume,
                deadline,
                preferences,
            )?;
        self.current_media_id = Some(media);
        self.set_playback_source(source);
        self.companion_start_unconfirmed = true;
        // Canonical mode/ticket/reporter are adopted only at the correlated ACK.
        Ok(PendingNativeChannelStart {
            owner: ticket.owner,
            attempt: ticket.attempt,
            epoch: ticket.epoch,
            correlation,
            deadline,
            context,
        })
    }
    fn admits_pending_channel(
        &self,
        pending: &PendingNativeChannelStart,
    ) -> bool {
        self.companion_start_unconfirmed
            && self.companion_epoch == pending.epoch
            && self.playback_attempt == pending.attempt
            && self.native_owner_identity() == Some(pending.owner)
            && self.current_media_id == media(&pending.context)
            && self.identified_playback.is_none()
            && self.pending_identified_playback.is_none()
    }
    pub fn read_companion_channel_start(
        &mut self,
        pending: PendingNativeChannelStart,
    ) -> NativeChannelStartReadback {
        if Instant::now() >= pending.deadline
            || !self.admits_pending_channel(&pending)
        {
            self.abandon_companion_channel_start(pending);
            return NativeChannelStartReadback::Unknown;
        }
        match self
            .video_opt
            .as_mut()
            .unwrap()
            .take_companion_start(pending.correlation)
        {
            None => NativeChannelStartReadback::Pending(pending),
            Some(Ok(witness))
                if witness.correlation == pending.correlation
                    && witness.snapshot.generation
                        == pending.owner.generation()
                    && witness.snapshot.last_sequence.is_some()
                    && witness.snapshot.state.is_active() =>
            {
                let revision = self
                    .video_opt
                    .as_ref()
                    .unwrap()
                    .companion_revision()
                    .unwrap_or(0);
                NativeChannelStartReadback::Started(
                    ConfirmedNativeChannelStart {
                        pending,
                        snapshot: witness.snapshot,
                        revision,
                    },
                )
            }
            _ => {
                self.abandon_companion_channel_start(pending);
                NativeChannelStartReadback::Unknown
            }
        }
    }
    pub fn abandon_companion_channel_start(
        &mut self,
        pending: PendingNativeChannelStart,
    ) {
        if self.native_owner_identity() == Some(pending.owner) {
            self.video_opt
                .as_mut()
                .unwrap()
                .invalidate_companion_execution();
        }
    }
    pub fn commit_companion_channel_started(
        &mut self,
        witness: ConfirmedNativeChannelStart,
    ) -> bool {
        if !self.admits_pending_channel(&witness.pending)
            || witness.revision == 0
            || self
                .video_opt
                .as_ref()
                .and_then(|session| session.companion_revision())
                != Some(witness.revision)
        {
            return false;
        }
        match witness.pending.context {
            ReceiverPlaybackContext::FiniteChannel(ticket) => {
                self.accepted_channel_directives.insert(ticket.directive_id);
                self.playback_context = PlaybackContext::Channel(ticket);
                self.identified_playback = None;
            }
            ReceiverPlaybackContext::PersonalChannel(ticket) => {
                self.accepted_channel_directives
                    .insert(ticket.ticket.directive_id);
                let engine: ChannelPlaybackTicket =
                    ticket.ticket.clone().into();
                self.playback_context = PlaybackContext::Channel(engine);
                self.identified_playback =
                    Some(IdentifiedPlaybackBinding::PersonalChannel(ticket));
            }
            _ => return false,
        }
        self.companion_start_unconfirmed = false;
        self.pending_channel_ticket = None;
        self.last_valid_position = witness.snapshot.position.as_secs_f64();
        self.last_valid_duration = witness
            .snapshot
            .duration
            .map_or(0.0, |value| value.as_secs_f64());
        true
    }
}
