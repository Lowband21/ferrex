//! The same retained native EOF, captured before any normal completion writer.
use super::*;
use crate::contract::EndReason;
#[derive(Debug)]
pub struct NativeEofBoundary {
    owner: NativeOwnerIdentity,
    readback: ReceiverReadback,
}
impl NativeEofBoundary {
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.owner
    }
    pub fn readback(&self) -> &ReceiverReadback {
        &self.readback
    }
    pub fn attempt(&self) -> u64 {
        self.readback.binding.attempt
    }
}
impl PlayerDomainState {
    /// Foundation enables this only with the real retained receiver and its
    /// normal SDK producer/continuation bindings installed for every context.
    pub fn set_companion_eof_broker(&mut self, enabled: bool) {
        self.companion_eof_broker = enabled;
    }

    pub(crate) fn record_companion_eof_frame(
        &mut self,
        snapshot: &PlaybackSnapshot,
    ) {
        if self.companion_eof_frame.is_some()
            || snapshot.state != PlaybackState::Ended
            || snapshot.end_reason != Some(EndReason::Eof)
            || snapshot.last_sequence.is_none()
            || snapshot.last_position_sequence.is_none()
        {
            return;
        }
        let Some(session) = self.video_opt.as_ref() else {
            return;
        };
        let Ok(binding) = self.capture_companion_binding_inner(
            snapshot,
            session.companion_revision(),
            false,
            true,
        ) else {
            return;
        };
        self.companion_eof_frame = Some(NativeEofBoundary {
            owner: session.native_owner_identity(),
            readback: ReceiverReadback {
                binding,
                snapshot: snapshot.clone(),
                correlated_pause: session.supports_companion_pause(),
            },
        });
    }
    pub fn capture_companion_eof(
        &mut self,
    ) -> Result<NativeEofBoundary, ReceiverRejection> {
        let eof = self
            .companion_eof_frame
            .take()
            .ok_or(ReceiverRejection::Unavailable)?;
        if !self.admits_companion_eof(&eof) {
            self.companion_eof_frame = Some(eof);
            return Err(ReceiverRejection::BindingChanged);
        }
        Ok(eof)
    }
    pub fn admits_companion_eof(&self, eof: &NativeEofBoundary) -> bool {
        self.native_owner_identity() == Some(eof.owner)
            && self.playback_attempt == eof.attempt()
            && self.companion_epoch == eof.readback.binding.local_epoch
            && self.video_opt.as_ref().is_some_and(|session| {
                session.companion_revision()
                    == Some(eof.readback.binding.session_revision)
                    && session.snapshot().generation
                        == eof.readback.snapshot.generation
                    && session.snapshot().state == PlaybackState::Ended
                    && session.snapshot().end_reason == Some(EndReason::Eof)
                    && session.snapshot().last_sequence
                        >= eof.readback.snapshot.last_sequence
            })
    }
    /// Drop only this already ended, positively joined original session. No
    /// timeout, wire packet or archived metadata can substitute for either seal.
    pub fn release_closed_companion_eof(
        &mut self,
        eof: &NativeEofBoundary,
        native: &NativeExecutorQuiescence,
    ) -> bool {
        if self.native_owner_identity() != Some(eof.owner)
            || native.owner() != eof.owner
            || self.playback_attempt != eof.attempt()
            || !self.video_opt.as_ref().is_some_and(|session| {
                session.admits_companion_quiescence(native)
                    && session.snapshot().state == PlaybackState::Ended
                    && session.snapshot().end_reason == Some(EndReason::Eof)
                    && session.snapshot().last_sequence
                        >= eof.readback.snapshot.last_sequence
            })
        {
            return false;
        }
        self.clear_closed_companion_source();
        true
    }
    /// A selected replacement keeps the actual paused sample and the original
    /// reporter queue. Only the same positively joined source may be released.
    pub fn release_closed_companion_source(
        &mut self,
        binding: &NativeBinding,
        native: &NativeExecutorQuiescence,
    ) -> bool {
        if self.playback_attempt != binding.attempt
            || self.native_owner_identity() != Some(native.owner())
            || native.owner().generation() != binding.generation
            || !self.video_opt.as_ref().is_some_and(|session| {
                session.admits_companion_quiescence(native)
                    && matches!(
                        session.snapshot().state,
                        PlaybackState::Paused | PlaybackState::Ended
                    )
                    && self
                        .capture_companion_binding_inner(
                            session.snapshot(),
                            session.companion_revision(),
                            false,
                            true,
                        )
                        .is_ok_and(|current| {
                            current.context == binding.context
                                && current.target == binding.target
                        })
            })
        {
            return false;
        }
        self.clear_closed_companion_source();
        true
    }
    fn clear_closed_companion_source(&mut self) {
        drop(self.video_opt.take());
        self.current_media = None;
        self.current_media_id = None;
        self.current_source = None;
        self.current_url = None;
        self.identified_playback = None;
        self.pending_identified_playback = None;
        self.pending_channel_ticket = None;
        self.pending_source_attempt = None;
        self.is_resolving_stream_url = false;
        self.is_loading_video = false;
        self.track_notification = None;
        self.playback_context = PlaybackContext::Ordinary;
        self.companion_start_unconfirmed = false;
        self.invalidate_companion_execution();
    }
}
