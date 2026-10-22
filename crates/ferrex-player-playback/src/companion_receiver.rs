//! Mode-independent native receiver boundary. These are local engine types,
//! not a companion wire protocol or permission to write watch/channel state.
use std::time::{Duration, Instant};

use crate::{
    PlayerDomainState,
    channel_mode::{
        ChannelPlaybackTicket, IdentifiedPlaybackBinding,
        OrdinaryViewingBinding, PersonalChannelPlaybackTicket, PlaybackContext,
    },
    contract::{
        EventSequence, PlaybackSnapshot, PlaybackState, PlaybackTarget,
        SessionGeneration, TrackCatalog,
    },
};
use uuid::Uuid;

mod controls;
mod eof;
pub use eof::NativeEofBoundary;
pub(crate) mod selected_start;
#[cfg(feature = "mpv")]
pub use crate::mpv_adapter::silent_preparation::{
    SilentMediaReadiness, prepare_silent_media_blocking,
};
pub use selected_start::{
    AllocatedNativeRuntime, ConfirmedNativeChannelStart, ConfirmedNativeStart,
    EmptyRuntimeReadback, NativeChannelStartReadback, NativeStartPreferences,
    NativeStartReadback, PendingNativeChannelStart, PendingNativeStart,
};
#[cfg(all(feature = "mpv", target_os = "linux"))]
pub use selected_start::{EmptyNativeRuntimeBuild, PreparedEmptyNativeRuntime};
mod quiescence;
pub(crate) mod worker_join;
pub use quiescence::{
    ExecutorDrainFailure, ExecutorRetirementReadback, IdleCompanionQuiescence,
    NativeExecutorQuiescence, NativeOwnerIdentity, PendingExecutorRetirement,
};
#[cfg(feature = "mpv")]
pub(crate) mod pause_probe;
pub(crate) use controls::EngineControlWitness;
pub use controls::{
    ConfirmedNativeControl, NativeAction, NativeControlReadback, NativeEffect,
    PendingNativeControl,
};
#[cfg(feature = "mpv")]
pub(crate) mod control_probe;

/// Preserve the complete acknowledged authority. Personal playback never
/// travels through a fabricated finite ticket or an ordinary fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverPlaybackContext {
    Ordinary(OrdinaryViewingBinding),
    FiniteChannel(ChannelPlaybackTicket),
    PersonalChannel(PersonalChannelPlaybackTicket),
}

/// Captured engine identity, including local intent and backend mutation fences.
/// Constructed only from the retained player; no raw restore constructor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBinding {
    pub context: ReceiverPlaybackContext,
    ordinary_viewing_revision: Option<u64>,
    pub attempt: u64,
    pub generation: SessionGeneration,
    pub target: PlaybackTarget,
    local_epoch: u64,
    session_revision: u64,
    fallback_count: usize,
    track_catalog: TrackCatalog,
}

impl NativeBinding {
    /// Local stamp for Foundation to reconcile with the service-owned control
    /// epoch. This pair is not itself a wire epoch or execution authorization.
    pub fn local_control_stamp(&self) -> (u64, u64) {
        (self.local_epoch, self.session_revision)
    }
    /// Passive ordinary checkpoints advance only the separate row CAS. The
    /// immutable delivery binding and local control fence remain unchanged.
    pub fn admits_current(&self, current: &Self) -> bool {
        self.admits(current)
    }
    pub fn ordinary_viewing_revision(&self) -> Option<u64> {
        self.ordinary_viewing_revision
    }
    fn admits(&self, current: &Self) -> bool {
        let mut captured = self.clone();
        if captured.ordinary_viewing_revision.is_some_and(|old| {
            current
                .ordinary_viewing_revision
                .is_none_or(|row| row < old)
        }) {
            return false;
        }
        captured.ordinary_viewing_revision = current.ordinary_viewing_revision;
        if same_track_identity(&captured.track_catalog, &current.track_catalog)
        {
            captured.track_catalog = current.track_catalog.clone();
        }
        captured == *current
    }
}

pub(crate) fn same_track_identity(a: &TrackCatalog, b: &TrackCatalog) -> bool {
    a.audio.len() == b.audio.len()
        && a.audio
            .iter()
            .all(|track| b.audio.iter().any(|other| track.id == other.id))
        && a.subtitles.len() == b.subtitles.len()
        && a.subtitles
            .iter()
            .all(|track| b.subtitles.iter().any(|other| track.id == other.id))
        && a.selected_audio == b.selected_audio
        && a.selected_subtitle == b.selected_subtitle
}

/// Actual backend snapshot, including its tracks, selected tracks, capabilities,
/// normalized player volume and mute. No mirrored UI preference or stream URL.
#[derive(Debug, Clone, PartialEq)]
pub struct ReceiverReadback {
    pub binding: NativeBinding,
    pub snapshot: PlaybackSnapshot,
    /// Implemented engine evidence support; does not advertise service readiness.
    pub correlated_pause: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverRejection {
    Unavailable,
    Unidentified,
    BindingChanged,
    Unsupported,
    Busy,
    Expired,
    InvalidCorrelation,
    SubmissionFailed,
}

/// Consuming handle for exactly one submitted setter. It cannot be restored,
/// cloned or retried. A missing witness means unknown effect, never no effect.
#[derive(Debug)]
pub struct PendingNativePause {
    binding: NativeBinding,
    correlation: Uuid,
    paused: bool,
    deadline: Instant,
}

/// Produced only by the correlated native setter -> pause read -> position read
/// chain. The service adapter must still validate its grant and deadline.
#[derive(Debug)]
pub struct ConfirmedNativePause {
    readback: ReceiverReadback,
    pub binding: NativeBinding,
    pub correlation: Uuid,
    pub paused: bool,
    pub position: Duration,
    pub event_sequence: EventSequence,
    pub observed_at: Instant,
}

#[derive(Debug)]
pub enum NativePauseReadback {
    Pending(PendingNativePause),
    Confirmed(ConfirmedNativePause),
    /// The setter may already have taken effect. Never replay it.
    Unknown,
}

impl PlayerDomainState {
    /// Revoke at local intent before async server/auth/control work. This is
    /// independent of route, focus, presentation mode and HTTP completion.
    pub fn invalidate_companion_execution(&mut self) {
        if self.companion_epoch != 0 {
            self.companion_epoch =
                self.companion_epoch.checked_add(1).unwrap_or(0);
        }
        if let Some(session) = self.video_opt.as_mut() {
            session.invalidate_companion_execution();
        }
    }

    pub fn companion_readback(
        &mut self,
    ) -> Result<ReceiverReadback, ReceiverRejection> {
        if self.companion_idle_retirement.is_some() {
            return Err(ReceiverRejection::Unavailable);
        }
        self.video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?
            .synchronize_snapshot();
        let session = self
            .video_opt
            .as_ref()
            .ok_or(ReceiverRejection::Unavailable)?;
        let binding = self.capture_companion_binding(
            session.snapshot(),
            session.companion_revision(),
        )?;
        Ok(ReceiverReadback {
            binding,
            snapshot: session.snapshot().clone(),
            correlated_pause: session.supports_companion_pause(),
        })
    }

    pub(crate) fn capture_companion_binding(
        &self,
        snapshot: &PlaybackSnapshot,
        session_revision: Option<u64>,
    ) -> Result<NativeBinding, ReceiverRejection> {
        self.capture_companion_binding_inner(
            snapshot,
            session_revision,
            false,
            false,
        )
    }

    fn capture_companion_binding_inner(
        &self,
        snapshot: &PlaybackSnapshot,
        session_revision: Option<u64>,
        allow_seek: bool,
        allow_eof: bool,
    ) -> Result<NativeBinding, ReceiverRejection> {
        if self.companion_epoch == 0
            || self.companion_idle_retirement.is_some()
            || self.playback_attempt == 0
            || snapshot.generation != self.playback_generation
            || snapshot.generation.get() == 0
            || !(matches!(
                snapshot.state,
                PlaybackState::Playing
                    | PlaybackState::Paused
                    | PlaybackState::Buffering
            ) || (allow_seek && snapshot.state == PlaybackState::Seeking)
                || (allow_eof
                    && snapshot.state == PlaybackState::Ended
                    && snapshot.end_reason
                        == Some(crate::contract::EndReason::Eof)))
            || self.companion_start_unconfirmed
            || self.pending_source_attempt.is_some()
            || self.pending_identified_playback.is_some()
            || self.is_resolving_stream_url
            || self.dragging
            || (self.seeking && !allow_seek)
            || self.channel_suspended
        {
            return Err(ReceiverRejection::Unavailable);
        }
        let context = match (&self.identified_playback, &self.playback_context)
        {
            (
                Some(IdentifiedPlaybackBinding::Ordinary(binding)),
                PlaybackContext::Ordinary,
            ) if Some(binding.media_id) == self.current_media_id
                && crate::channel_mode::ordinary_binding_ledger_ranges(
                    binding,
                ) =>
            {
                if self
                    .ordinary_observations
                    .get(&binding.delivery_id)
                    .is_some_and(|queue| queue.binding() != binding)
                {
                    return Err(ReceiverRejection::BindingChanged);
                }
                ReceiverPlaybackContext::Ordinary(binding.clone())
            }
            (
                Some(IdentifiedPlaybackBinding::PersonalChannel(ticket)),
                PlaybackContext::Channel(engine),
            ) if ChannelPlaybackTicket::from(ticket.ticket.clone())
                == *engine
                && Some(ticket.ticket.media_id) == self.current_media_id =>
            {
                ReceiverPlaybackContext::PersonalChannel(ticket.clone())
            }
            (None, PlaybackContext::Channel(ticket))
                if Some(ticket.media_id) == self.current_media_id =>
            {
                ReceiverPlaybackContext::FiniteChannel(ticket.clone())
            }
            _ => return Err(ReceiverRejection::Unidentified),
        };
        let ordinary_viewing_revision = match &context {
            ReceiverPlaybackContext::Ordinary(binding) => self
                .ordinary_observations
                .get(&binding.delivery_id)
                .map(|queue| queue.viewing_revision()),
            _ => None,
        };
        Ok(NativeBinding {
            context,
            ordinary_viewing_revision,
            attempt: self.playback_attempt,
            generation: snapshot.generation,
            target: snapshot.target,
            local_epoch: self.companion_epoch,
            session_revision: session_revision
                .ok_or(ReceiverRejection::Unavailable)?,
            fallback_count: snapshot.fallback_chain.len(),
            track_catalog: snapshot.tracks.clone(),
        })
    }

    /// Invoke only after the service adapter has durably recorded a live,
    /// one-shot authorization. This method supplies no server authorization.
    /// It deliberately bypasses ordinary Pause/channel reducers and watch writes.
    pub fn submit_companion_pause(
        &mut self,
        expected: NativeBinding,
        correlation: Uuid,
        paused: bool,
        deadline: Instant,
    ) -> Result<PendingNativePause, ReceiverRejection> {
        if correlation.is_nil() {
            return Err(ReceiverRejection::InvalidCorrelation);
        }
        if Instant::now() >= deadline {
            return Err(ReceiverRejection::Expired);
        }
        let current = self.companion_readback()?;
        if !expected.admits(&current.binding) {
            return Err(ReceiverRejection::BindingChanged);
        }
        if !current.correlated_pause {
            return Err(ReceiverRejection::Unsupported);
        }
        self.video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?
            .submit_companion_pause(correlation, paused, deadline)?;
        // Submission changes the session fence once. Read without polling: a
        // fast reply/EOF cannot turn a successful dispatch into a safe retry.
        let session = self
            .video_opt
            .as_ref()
            .ok_or(ReceiverRejection::Unavailable)?;
        let mut binding = current.binding;
        binding.session_revision = session
            .companion_revision()
            .ok_or(ReceiverRejection::Unavailable)?;
        Ok(PendingNativePause {
            binding,
            correlation,
            paused,
            deadline,
        })
    }

    pub fn read_companion_pause(
        &mut self,
        pending: PendingNativePause,
    ) -> NativePauseReadback {
        let current = self.companion_readback();
        let Ok(current) = current else {
            log::warn!(
                "[CompanionTransfer] native_pause_readback_unavailable execution={} reason={:?}",
                pending.correlation,
                current.err()
            );
            self.discard_native_pause(&pending);
            return NativePauseReadback::Unknown;
        };
        if !pending.binding.admits(&current.binding)
            || Instant::now() >= pending.deadline
        {
            log::warn!(
                "[CompanionTransfer] native_pause_binding_rejected execution={} binding_current={} expired={} expected_stamp={:?} current_stamp={:?}",
                pending.correlation,
                pending.binding.admits(&current.binding),
                Instant::now() >= pending.deadline,
                pending.binding.local_control_stamp(),
                current.binding.local_control_stamp()
            );
            self.discard_native_pause(&pending);
            return NativePauseReadback::Unknown;
        }
        let Some(session) = self.video_opt.as_mut() else {
            return NativePauseReadback::Unknown;
        };
        match session.take_companion_pause(pending.correlation) {
            Some(Ok(witness)) => {
                NativePauseReadback::Confirmed(ConfirmedNativePause {
                    readback: ReceiverReadback {
                        binding: current.binding.clone(),
                        snapshot: witness.snapshot.clone(),
                        correlated_pause: current.correlated_pause,
                    },
                    binding: current.binding,
                    correlation: pending.correlation,
                    paused: pending.paused,
                    position: witness.snapshot.position,
                    event_sequence: witness.sequence,
                    observed_at: witness.observed_at,
                })
            }
            Some(Err(())) => {
                log::warn!(
                    "[CompanionTransfer] native_pause_getter_rejected execution={}",
                    pending.correlation
                );
                NativePauseReadback::Unknown
            }
            None => NativePauseReadback::Pending(pending),
        }
    }

    fn discard_native_pause(&mut self, pending: &PendingNativePause) {
        if let Some(session) = self.video_opt.as_mut()
            && session.snapshot().generation == pending.binding.generation
        {
            session.discard_companion_pause(pending.correlation);
        }
    }
}

#[cfg(test)]
mod tests;
