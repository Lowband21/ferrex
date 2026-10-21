//! Actual empty native allocation before selected-start authorization.
use super::{NativeOwnerIdentity, PlayerDomainState, ReceiverRejection};
use crate::contract::{PlaybackSnapshot, PlaybackState};
use crate::{
    channel_mode::{IdentifiedPlaybackBinding, OrdinaryViewingBinding},
    contract::PlaybackSource,
};
use std::time::{Duration, Instant};
use uuid::Uuid;
#[cfg(all(feature = "mpv", target_os = "linux"))]
mod async_runtime;
mod channel;
#[cfg(all(feature = "mpv", target_os = "linux"))]
pub use async_runtime::{EmptyNativeRuntimeBuild, PreparedEmptyNativeRuntime};
/// Semantic preferences apply before media can produce output. Native track IDs
/// and device volume deliberately remain local to the destination.
#[derive(Debug, Clone, Default)]
pub struct NativeStartPreferences {
    pub paused: bool,
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    pub subtitles_disabled: bool,
}
pub use channel::{
    ConfirmedNativeChannelStart, NativeChannelStartReadback,
    PendingNativeChannelStart,
};

#[derive(Debug)]
pub(crate) struct EngineStartedWitness {
    pub(crate) correlation: uuid::Uuid,
    pub(crate) snapshot: PlaybackSnapshot,
}
#[derive(Debug)]
pub struct PendingNativeStart {
    owner: NativeOwnerIdentity,
    attempt: u64,
    epoch: u64,
    correlation: Uuid,
    deadline: Instant,
    binding: OrdinaryViewingBinding,
}
#[derive(Debug)]
pub struct ConfirmedNativeStart {
    pending: PendingNativeStart,
    snapshot: PlaybackSnapshot,
    revision: u64,
}
impl ConfirmedNativeStart {
    pub fn snapshot(&self) -> &PlaybackSnapshot {
        &self.snapshot
    }
    pub fn binding(&self) -> &OrdinaryViewingBinding {
        &self.pending.binding
    }
    pub fn correlation(&self) -> Uuid {
        self.pending.correlation
    }
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.pending.owner
    }
    pub fn local_control_stamp(&self) -> (u64, u64) {
        (self.pending.epoch, self.revision)
    }
}
#[derive(Debug)]
pub enum NativeStartReadback {
    Pending(PendingNativeStart),
    Started(ConfirmedNativeStart),
    Unknown,
}

/// A process-local ownership ticket for the real newly allocated session.
/// It cannot be restored, cloned or assembled from a wire fence.
#[derive(Debug)]
pub struct AllocatedNativeRuntime {
    owner: NativeOwnerIdentity,
    attempt: u64,
    epoch: u64,
    revision: u64,
}
impl AllocatedNativeRuntime {
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.owner
    }
    pub fn local_control_stamp(&self) -> (u64, u64) {
        (self.epoch, self.revision)
    }
}

/// Snapshot from the allocated session, captured while it is still genuinely
/// empty. This carries no playback context or guessed position observation.
#[derive(Debug, Clone)]
pub struct EmptyRuntimeReadback {
    snapshot: PlaybackSnapshot,
    owner: NativeOwnerIdentity,
    pub(crate) epoch: u64,
    pub(crate) revision: u64,
}
impl EmptyRuntimeReadback {
    pub fn snapshot(&self) -> &PlaybackSnapshot {
        &self.snapshot
    }
    pub fn owner(&self) -> NativeOwnerIdentity {
        self.owner
    }
    pub fn local_control_stamp(&self) -> (u64, u64) {
        (self.epoch, self.revision)
    }
}
impl PlayerDomainState {
    /// The feature supplies only its fresh original Prepared Ordinary response.
    /// This loads within the existing allocation, preserving its generation.
    pub fn submit_companion_ordinary_start(
        &mut self,
        ticket: AllocatedNativeRuntime,
        correlation: Uuid,
        binding: OrdinaryViewingBinding,
        source: PlaybackSource,
        resume: Duration,
        deadline: Instant,
    ) -> Result<PendingNativeStart, ReceiverRejection> {
        self.submit_companion_ordinary_start_with_preferences(
            ticket,
            correlation,
            binding,
            source,
            resume,
            deadline,
            NativeStartPreferences::default(),
        )
    }
    pub fn submit_companion_ordinary_start_with_preferences(
        &mut self,
        ticket: AllocatedNativeRuntime,
        correlation: Uuid,
        binding: OrdinaryViewingBinding,
        source: PlaybackSource,
        resume: Duration,
        deadline: Instant,
        preferences: NativeStartPreferences,
    ) -> Result<PendingNativeStart, ReceiverRejection> {
        self.read_empty_companion_runtime(&ticket)?;
        if correlation.is_nil()
            || Instant::now() >= deadline
            || binding.version != 1
            || !crate::channel_mode::ordinary_binding_ledger_ranges(&binding)
            || binding.viewing_id.is_nil()
            || binding.delivery_id.is_nil()
            || binding.device_id.is_nil()
            || !binding.canonical_media_key.is_valid()
            || binding.progress_policy!=ferrex_core::api::types::channels::ChannelProgressPolicy::Ordinary
            || !matches!(
                binding.media_id,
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
        self.current_media_id = Some(binding.media_id);
        self.companion_start_unconfirmed = true;
        self.set_playback_source(source);
        self.pending_identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()));
        Ok(PendingNativeStart {
            owner: ticket.owner,
            attempt: ticket.attempt,
            epoch: ticket.epoch,
            correlation,
            deadline,
            binding,
        })
    }
    pub fn read_companion_start(
        &mut self,
        pending: PendingNativeStart,
    ) -> NativeStartReadback {
        if Instant::now() >= pending.deadline
            || !self.admits_pending_start(&pending)
        {
            if let Some(session) = self.video_opt.as_mut() {
                session.invalidate_companion_execution();
            }
            return NativeStartReadback::Unknown;
        }
        match self
            .video_opt
            .as_mut()
            .unwrap()
            .take_companion_start(pending.correlation)
        {
            None => NativeStartReadback::Pending(pending),
            Some(Ok(witness))
                if witness.correlation == pending.correlation
                    && witness.snapshot.generation
                        == pending.owner.generation()
                    && witness.snapshot.last_sequence.is_some()
                    && witness.snapshot.state.is_active() =>
            {
                NativeStartReadback::Started(ConfirmedNativeStart {
                    pending,
                    snapshot: witness.snapshot,
                    revision: self
                        .video_opt
                        .as_ref()
                        .unwrap()
                        .companion_revision()
                        .unwrap_or(0),
                })
            }
            _ => NativeStartReadback::Unknown,
        }
    }
    pub fn abandon_companion_start(&mut self, pending: PendingNativeStart) {
        if self.native_owner_identity() == Some(pending.owner) {
            self.video_opt
                .as_mut()
                .unwrap()
                .invalidate_companion_execution();
        }
    }
    /// Called only after the feature validates the matching Started receipt.
    /// Normal reporter ownership begins here; no second Begin is required.
    pub fn commit_companion_started(
        &mut self,
        witness: ConfirmedNativeStart,
        initial_viewing_revision: u64,
    ) -> bool {
        if !self.admits_pending_start(&witness.pending)
            || initial_viewing_revision > i64::MAX as u64
            || witness.revision == 0
            || self
                .video_opt
                .as_ref()
                .and_then(|session| session.companion_revision())
                != Some(witness.revision)
        {
            return false;
        }
        let binding = witness.pending.binding;
        let Some(reporter)=crate::channel_mode::OrdinaryObservationQueue::with_viewing_revision(binding.clone(),initial_viewing_revision) else {return false;};
        self.ordinary_observations
            .insert(binding.delivery_id, reporter);
        self.accepted_ordinary_deliveries
            .insert(binding.delivery_id);
        self.pending_identified_playback = None;
        self.companion_start_unconfirmed = false;
        self.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding));
        self.last_valid_position = witness.snapshot.position.as_secs_f64();
        self.last_valid_duration = witness
            .snapshot
            .duration
            .map_or(0.0, |duration| duration.as_secs_f64());
        true
    }
    fn admits_pending_start(&self, pending: &PendingNativeStart) -> bool {
        self.companion_epoch == pending.epoch
            && self.playback_attempt == pending.attempt
            && self.native_owner_identity() == Some(pending.owner)
            && self.current_media_id == Some(pending.binding.media_id)
            && matches!(self.pending_identified_playback.as_ref(),Some(IdentifiedPlaybackBinding::Ordinary(binding)) if binding==&pending.binding)
            && self.identified_playback.is_none()
    }
    pub fn allocate_empty_companion_runtime(
        &mut self,
    ) -> Result<AllocatedNativeRuntime, ReceiverRejection> {
        if self.video_opt.is_some()
            || !self.has_empty_selected_source()
            || self.companion_idle_retirement.is_some()
            || self.companion_epoch == 0
        {
            return Err(ReceiverRejection::Unavailable);
        }
        #[cfg(not(feature = "mpv"))]
        {
            Err(ReceiverRejection::Unavailable)
        }
        #[cfg(feature = "mpv")]
        {
            use crate::{
                contract::{BackendRequest, default_in_process_mpv_target},
                mpv_adapter::MpvPlaybackAdapter,
                session::PlaybackSession,
            };
            let target = match self.backend_request {
                BackendRequest::Auto => default_in_process_mpv_target(),
                BackendRequest::Exact(target) if target.is_in_process_mpv() => {
                    Some(target)
                }
                _ => None,
            }
            .ok_or(ReceiverRejection::Unavailable)?;
            let generation = self
                .playback_generation
                .next()
                .ok_or(ReceiverRejection::Unavailable)?;
            self.begin_playback_attempt()
                .ok_or(ReceiverRejection::Unavailable)?;
            // Reserve before the actual worker starts, just like normal loading.
            // Failed native construction cannot cause generation reuse.
            self.playback_generation = generation;
            let plan =
                PlaybackSession::preflight_mpv_presentation(target, generation);
            let adapter = MpvPlaybackAdapter::open_empty_for_target(
                generation,
                plan.target(),
                #[cfg(feature = "mpv-vulkan-composited")]
                self.mpv_vulkan_compositor.clone(),
            )
            .map_err(|_| ReceiverRejection::Unavailable)?;
            let mut session =
                PlaybackSession::from_mpv(adapter, self.backend_request, plan);
            // Empty generation rotation stays on this device's mixer settings.
            // Source track language/state preferences never carry volume.
            session.set_volume(self.volume);
            session.set_muted(self.is_muted);
            if !session.is_empty_companion_runtime() {
                return Err(ReceiverRejection::Unavailable);
            }
            let ticket = AllocatedNativeRuntime {
                owner: session.native_owner_identity(),
                attempt: self.playback_attempt,
                epoch: self.companion_epoch,
                revision: session
                    .companion_revision()
                    .ok_or(ReceiverRejection::Unavailable)?,
            };
            self.video_opt = Some(session);
            self.observe_companion_worker_join();
            Ok(ticket)
        }
    }
    /// A factual C1 refresh may retain the already existing empty session. This
    /// captures that actual owner; it never seeds a generation from server data.
    pub fn capture_empty_companion_runtime(
        &mut self,
    ) -> Result<AllocatedNativeRuntime, ReceiverRejection> {
        if !self.has_empty_selected_source()
            || self.companion_idle_retirement.is_some()
            || self.companion_epoch == 0
            || self.playback_attempt == 0
        {
            return Err(ReceiverRejection::Unavailable);
        }
        let session = self
            .video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?;
        session.synchronize_snapshot();
        if !session.is_empty_companion_runtime()
            || session.snapshot().generation.get() == 0
        {
            return Err(ReceiverRejection::Unavailable);
        }
        Ok(AllocatedNativeRuntime {
            owner: session.native_owner_identity(),
            attempt: self.playback_attempt,
            epoch: self.companion_epoch,
            revision: session
                .companion_revision()
                .ok_or(ReceiverRejection::Unavailable)?,
        })
    }
    pub fn read_empty_companion_runtime(
        &mut self,
        ticket: &AllocatedNativeRuntime,
    ) -> Result<EmptyRuntimeReadback, ReceiverRejection> {
        if !self.has_empty_selected_source()
            || self.companion_idle_retirement.is_some()
            || self.companion_epoch != ticket.epoch
            || self.playback_attempt != ticket.attempt
        {
            return Err(ReceiverRejection::BindingChanged);
        }
        let session = self
            .video_opt
            .as_mut()
            .ok_or(ReceiverRejection::Unavailable)?;
        session.synchronize_snapshot();
        if session.native_owner_identity() != ticket.owner
            || !session.is_empty_companion_runtime()
            || session.companion_revision() != Some(ticket.revision)
            || session.snapshot().state != PlaybackState::Idle
        {
            return Err(ReceiverRejection::BindingChanged);
        }
        Ok(EmptyRuntimeReadback {
            snapshot: session.snapshot().clone(),
            owner: ticket.owner,
            epoch: ticket.epoch,
            revision: ticket.revision,
        })
    }
    /// Release an abandoned allocation only while its captured owner and local
    /// admission fence still describe a genuinely empty runtime. A newer local
    /// intent or media load retains ownership instead of being stopped here.
    pub fn release_empty_companion_runtime(
        &mut self,
        ticket: AllocatedNativeRuntime,
    ) -> bool {
        if self.read_empty_companion_runtime(&ticket).is_err() {
            return false;
        }
        drop(self.video_opt.take());
        self.invalidate_companion_execution();
        true
    }
    /// A later explicit idle selection may replace a positively joined empty
    /// native session. The consuming native witness comes from that actual
    /// owner, never its durable archive or a synthetic missing-player branch.
    pub fn release_closed_empty_companion_runtime(
        &mut self,
        native: &super::NativeExecutorQuiescence,
    ) -> bool {
        if !self.has_empty_selected_source()
            || self.native_owner_identity() != Some(native.owner())
        {
            return false;
        }
        if !self.video_opt.as_ref().is_some_and(|session| {
            session.is_empty_native_source()
                && session.admits_companion_quiescence(native)
        }) {
            return false;
        }
        drop(self.video_opt.take());
        self.invalidate_companion_execution();
        true
    }
    fn has_empty_selected_source(&self) -> bool {
        self.current_media.is_none()
            && self.current_media_id.is_none()
            && self.current_url.is_none()
            && self.current_source.is_none()
            && self.pending_source_attempt.is_none()
            && self.pending_identified_playback.is_none()
            && self.identified_playback.is_none()
            && self.pending_channel_ticket.is_none()
            && !self.is_resolving_stream_url
            && !self.is_loading_video
            && !self.companion_start_unconfirmed
    }
}

#[cfg(all(test, feature = "mpv"))]
mod tests {
    use super::*;
    use crate::{
        channel_mode::OrdinaryEngineObservation,
        contract::{BackendRequest, PlaybackTarget},
        session::PlaybackSession,
    };
    use ferrex_core::{
        api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        },
        domain::watch::OrdinaryViewingTerminal,
        player_prelude::{MediaID, MovieID},
    };
    // Existing absent-worker native fixture: validates ownership/reporting
    // transitions and counters, not real decoder/output or server acceptance.
    fn ready() -> (PlayerDomainState, ConfirmedNativeStart) {
        let adapter = crate::mpv_adapter::companion_controls::tests::fixture();
        let snapshot = adapter.snapshot().clone();
        let session = PlaybackSession::from_mpv(
            adapter,
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
            PlaybackSession::preflight_mpv_presentation(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                snapshot.generation,
            ),
        );
        let owner = session.native_owner_identity();
        let revision = session.companion_revision().unwrap();
        let binding = OrdinaryViewingBinding {
            version: 1,
            viewing_id: Uuid::from_u128(5),
            media_id: MediaID::Movie(MovieID::new_uuid()),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            device_id: Uuid::from_u128(6),
            delivery_id: Uuid::from_u128(7),
            server_generation: 3,
            revision: 9,
            progress_policy: ChannelProgressPolicy::Ordinary,
        };
        let state = PlayerDomainState {
            video_opt: Some(session),
            playback_generation: snapshot.generation,
            playback_attempt: 2,
            current_media_id: Some(binding.media_id),
            pending_identified_playback: Some(
                IdentifiedPlaybackBinding::Ordinary(binding.clone()),
            ),
            ..Default::default()
        };
        let pending = PendingNativeStart {
            owner,
            attempt: 2,
            epoch: state.companion_epoch,
            correlation: Uuid::from_u128(8),
            deadline: Instant::now() + Duration::from_secs(15),
            binding,
        };
        (
            state,
            ConfirmedNativeStart {
                pending,
                snapshot,
                revision,
            },
        )
    }
    #[test]
    fn selected_started_ack_uses_actual_initial_row_revision_without_changing_issuance_or_native_counters()
     {
        let (mut state, witness) = ready();
        let binding = witness.binding().clone();
        let generation = witness.snapshot().generation;
        let position = witness.snapshot().position;
        assert!(state.commit_companion_started(witness, 9));
        assert_eq!(
            state.identified_playback,
            Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()))
        );
        let queue = state
            .ordinary_observations
            .get_mut(&binding.delivery_id)
            .unwrap();
        assert_eq!(queue.binding().revision, binding.revision);
        assert_eq!(queue.viewing_revision(), 9);
        assert!(queue.capture(OrdinaryEngineObservation {
            local_engine_generation: generation.get(),
            event_sequence: 2,
            position_ms: position.as_millis() as u64,
            duration_ms: None,
            terminal: OrdinaryViewingTerminal::Heartbeat
        }));
        let request = queue.dispatch().unwrap();
        assert_eq!(request.expected_viewing_revision, 9);
        assert_eq!(request.event_sequence, 2);
        assert_eq!(request.local_engine_generation, generation.get());
        assert_eq!(binding.revision, 9);
        assert_eq!(request.binding, binding);
        let first_bytes = serde_json::to_vec(&request).unwrap();
        assert!(queue.acknowledge(
            &request,
            &ferrex_core::domain::watch::OrdinaryViewingReceipt {
                command_id: request.command_id,
                viewing_id: binding.viewing_id,
                accepted_event_sequence: request.event_sequence,
                viewing_revision: 10,
                ordinary_watch_revision: 17,
                global_watch_revision: 28,
                completion_applied: false,
                playback_closed: false,
            }
        ));
        assert!(queue.capture(OrdinaryEngineObservation {
            local_engine_generation: generation.get(),
            event_sequence: 3,
            position_ms: position.as_millis() as u64,
            duration_ms: None,
            terminal: OrdinaryViewingTerminal::Heartbeat
        }));
        let next = queue.dispatch().unwrap();
        assert_eq!(next.binding, binding);
        assert_eq!(next.expected_viewing_revision, 10);
        assert_eq!(serde_json::to_vec(&request).unwrap(), first_bytes);
        let (mut invalid, witness) = ready();
        assert!(!invalid.commit_companion_started(witness, 0));
        assert!(invalid.ordinary_observations.is_empty());
    }
    #[test]
    fn selected_started_ack_cannot_rearm_after_native_or_local_owner_changes() {
        for native in [false, true] {
            let (mut state, witness) = ready();
            if native {
                state
                    .video_opt
                    .as_mut()
                    .unwrap()
                    .invalidate_companion_execution();
            } else {
                state.begin_playback_attempt();
            }
            assert!(!state.commit_companion_started(witness, 19));
            assert!(state.ordinary_observations.is_empty());
            assert!(state.identified_playback.is_none());
        }
    }
}
