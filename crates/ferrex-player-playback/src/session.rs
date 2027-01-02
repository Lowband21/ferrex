//! Embedded libmpv session handle used by player state and views.

use std::{
    ops::{Deref, DerefMut},
    time::Duration,
};

#[cfg(ferrex_native_ui)]
use crate::contract::PresenterEvent;
#[cfg(not(ferrex_native_ui))]
use crate::contract::embedded_playback_unavailable;
#[cfg(ferrex_native_ui)]
use crate::native_presentation::NativePresentation;
use crate::{
    contract::{
        BackendRequest, ChapterId, EditionId, EndReason, FilmQuality,
        PlaybackCommand, PlaybackError, PlaybackEventSignal, PlaybackFilePath,
        PlaybackScreenshotMode, PlaybackSnapshot, PlaybackSource,
        PlaybackState, PlaybackTarget, TrackCatalog, TrackId, VideoProfileName,
    },
    diagnostics::PlaybackDiagnosticSnapshot,
    mpv_adapter::MpvPlaybackAdapter,
};

/// Active in-process playback session.
///
/// Presentation capabilities come from the current playback snapshot.
pub struct PlaybackSession {
    /// The private replay decoder must never publish its clock, tracks, or
    /// terminal events to ordinary viewing, remote output or queue observers.
    story_parent: Option<Box<PlaybackSession>>,
    native_owner_id: uuid::Uuid,
    companion_retirement: Option<u64>,
    companion_retirement_counter: u64,
    companion_revision: Option<u64>,
    requested_backend: BackendRequest,
    backend: MpvBackendSession,
}

/// Preflight result that chooses the mpv option set before its worker starts.
/// A live platform presenter is retained here only on supported UI targets.
pub(crate) struct MpvPresentationPlan {
    target: PlaybackTarget,
    #[cfg(ferrex_native_ui)]
    presentation: Option<NativePresentation>,
}

impl MpvPresentationPlan {
    pub(crate) const fn target(&self) -> PlaybackTarget {
        self.target
    }
}

struct MpvBackendSession {
    adapter: Box<MpvPlaybackAdapter>,
    #[cfg(ferrex_webos)]
    captions: crate::webos_presenter::Captions,
    #[cfg(ferrex_native_ui)]
    presentation: Option<NativePresentation>,
}

impl Deref for MpvBackendSession {
    type Target = MpvPlaybackAdapter;

    fn deref(&self) -> &Self::Target {
        &self.adapter
    }
}

impl DerefMut for MpvBackendSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.adapter
    }
}

impl MpvBackendSession {
    fn new(adapter: MpvPlaybackAdapter, plan: MpvPresentationPlan) -> Self {
        #[cfg(ferrex_native_ui)]
        let mut adapter = adapter;

        #[cfg(ferrex_native_ui)]
        let presentation = plan.presentation;

        #[cfg(ferrex_native_ui)]
        if let Some(presentation) = presentation.as_ref() {
            #[cfg(ferrex_webos)]
            if let Some(output) = &adapter.output {
                presentation.set_output(output.clone());
            }
            adapter.configure_integrated_presentation(
                &presentation.capabilities(),
            );
        }

        #[cfg(not(ferrex_native_ui))]
        let _ = plan;

        Self {
            adapter: Box::new(adapter),
            #[cfg(ferrex_webos)]
            captions: Default::default(),
            #[cfg(ferrex_native_ui)]
            presentation,
        }
    }

    fn apply_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Result<(), PlaybackError> {
        #[cfg(ferrex_native_ui)]
        {
            if matches!(
                &command,
                PlaybackCommand::SetPaused(_) | PlaybackCommand::Stop
            ) && let Some(presentation) = self.presentation.as_ref()
            {
                presentation.cancel_story_resume();
            }
            if let PlaybackCommand::SetFullscreen(fullscreen) = &command
                && self.presentation.is_some()
                && self.adapter.snapshot().target
                    == crate::contract::PlaybackTarget::MPV_INTEGRATED
            {
                self.presentation
                    .as_ref()
                    .expect("checked")
                    .request_fullscreen(*fullscreen);
                self.drain_presenter_state()?;
                return Ok(());
            }
            if matches!(&command, PlaybackCommand::Load(_))
                && let Some(presentation) = self.presentation.as_ref()
            {
                presentation.begin_media_load();
            }
            if matches!(&command, PlaybackCommand::Shutdown)
                && let Some(presentation) = self.presentation.as_ref()
            {
                presentation.detach();
            }
        }

        self.adapter.apply_command(command)
    }

    fn poll_events(&mut self) {
        #[cfg(ferrex_native_ui)]
        if self.adapter.snapshot().presenter
            == crate::contract::PresenterState::Failed
        {
            // Preserve the terminal error until the shell has dismissed the overlay.
            return;
        }
        self.adapter.poll_events();
        if self.adapter.has_film_to_load() {
            #[cfg(ferrex_native_ui)]
            if let Some(presentation) = self.presentation.as_ref() {
                presentation.begin_media_load();
            }
            self.adapter.load_film();
        }
        #[cfg(ferrex_native_ui)]
        if let Err(error) = self.synchronize_presenter() {
            log::warn!("Could not synchronize native presenter: {error}");
        }
    }

    #[cfg(ferrex_native_ui)]
    fn synchronize_presenter(&mut self) -> Result<(), PlaybackError> {
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.synchronize_native_output(
                self.adapter.native_window_id(),
                self.adapter.vo_configured(),
                self.adapter.native_video_output_started(),
                self.adapter.snapshot().fullscreen,
            );
        }
        self.drain_presenter_state()
    }

    #[cfg(ferrex_native_ui)]
    fn drain_presenter_state(&mut self) -> Result<(), PlaybackError> {
        let Some(presentation) = self.presentation.as_ref() else {
            return Ok(());
        };

        if let Some(fullscreen) = presentation.take_fullscreen_request() {
            self.adapter
                .apply_command(PlaybackCommand::SetFullscreen(fullscreen))?;
        }

        for event in presentation.drain_events() {
            let failed = matches!(&event, PresenterEvent::Failure(_));
            self.adapter
                .record_event(crate::contract::PlaybackEvent::Presenter(event));
            if failed {
                presentation.detach();
                self.presentation = None;
                break;
            }
        }
        if self
            .presentation
            .as_ref()
            .is_some_and(NativePresentation::take_story_resume)
            && self.adapter.snapshot().is_paused()
            && let Err(error) = self
                .adapter
                .apply_command(PlaybackCommand::SetPaused(false))
        {
            self.adapter
                .record_event(crate::contract::PlaybackEvent::Error(error));
        }
        Ok(())
    }

    #[cfg(ferrex_native_ui)]
    fn fail_host_capture(
        &mut self,
        window_id: iced_core::window::Id,
        detail: String,
    ) {
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.fail_host_capture(window_id, detail);
            let _ = self.drain_presenter_state();
        }
    }

    #[cfg(ferrex_native_ui)]
    fn refresh_presenter(&mut self) -> Result<(), PlaybackError> {
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.refresh_platform_window();
        }
        self.drain_presenter_state()
    }

    #[cfg(ferrex_native_ui)]
    fn set_presenter_host_visible(
        &mut self,
        visible: bool,
    ) -> Result<bool, PlaybackError> {
        let Some(presentation) = self.presentation.as_ref() else {
            return Ok(false);
        };
        presentation.set_host_visible(visible);
        self.drain_presenter_state()?;
        Ok(self.presentation.is_some()
            && self.adapter.snapshot().target == PlaybackTarget::MPV_INTEGRATED
            && (!visible
                || matches!(
                    self.adapter.snapshot().presenter,
                    crate::contract::PresenterState::Attached
                        | crate::contract::PresenterState::Hidden
                        | crate::contract::PresenterState::Suspended
                )))
    }
}

impl std::fmt::Debug for PlaybackSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlaybackSession")
            .field("requested_backend", &self.requested_backend)
            .field("snapshot", self.snapshot())
            .finish_non_exhaustive()
    }
}

impl PlaybackSession {
    /// Resolve the host before libmpv receives immutable startup options.
    pub(crate) fn preflight_mpv_presentation(
        target: PlaybackTarget,
        _generation: crate::contract::SessionGeneration,
    ) -> Result<MpvPresentationPlan, PlaybackError> {
        #[cfg(ferrex_native_ui)]
        let presentation = target
            .uses_native_presenter()
            .then(|| NativePresentation::try_new(_generation))
            .transpose()?;
        #[cfg(not(ferrex_native_ui))]
        if target.uses_native_presenter() {
            return Err(embedded_playback_unavailable(
                "The integrated presenter is unavailable on this platform.",
            ));
        }
        Ok(MpvPresentationPlan {
            target,
            #[cfg(ferrex_native_ui)]
            presentation,
        })
    }

    pub(crate) fn from_mpv(
        adapter: MpvPlaybackAdapter,
        requested_backend: BackendRequest,
        plan: MpvPresentationPlan,
    ) -> Self {
        debug_assert_eq!(adapter.snapshot().target, plan.target);
        Self {
            story_parent: None,
            requested_backend,
            backend: MpvBackendSession::new(adapter, plan),
            companion_revision: Some(1),
            native_owner_id: uuid::Uuid::new_v4(),
            companion_retirement: None,
            companion_retirement_counter: 0,
        }
    }

    #[cfg(all(
        test,
        feature = "mpv",
        feature = "test-support",
        target_os = "linux"
    ))]
    pub(crate) fn test_adapter(&mut self) -> &mut MpvPlaybackAdapter {
        &mut self.backend
    }

    /// Change ReplayGain without a restart. It applies to the playing song, to
    /// one staged behind it and to every later one of this session, whatever
    /// mode their sources ask for. `Ok` means that mpv was sent the change.
    ///
    /// Only an audio-only session can do this. Any other returns
    /// [`crate::contract::PlaybackErrorKind::UnsupportedOperation`] and stays
    /// as it is.
    pub fn set_music_gain(
        &mut self,
        gain: crate::contract::MusicGain,
    ) -> Result<(), PlaybackError> {
        self.backend.set_music_gain(gain)
    }

    /// Whether [`Self::stereo_spectrum`] can work here. `None` for the moment
    /// that it takes to find out. Only Ferrex's own libmpv for Linux can, and
    /// only for sound without a picture.
    pub fn stereo_analysis_supported(&self) -> Option<bool> {
        self.backend.stereo_analysis_supported()
    }

    /// Turn the analysis on while a visualizer shows. It starts off in every
    /// session, and its samples go when it is turned off or the session ends.
    /// It never touches the sound.
    ///
    /// Without support this returns
    /// [`crate::contract::PlaybackErrorKind::UnsupportedOperation`].
    pub fn set_stereo_analysis(
        &mut self,
        on: bool,
    ) -> Result<(), PlaybackError> {
        self.backend.set_stereo_analysis(on)
    }

    /// The levels of what is heard now. Call this for each picture: it also
    /// asks for the next levels. `None` means that there are none of now, as in
    /// a pause, after a seek or in the last moments of the song before.
    pub fn stereo_spectrum(
        &mut self,
    ) -> Option<crate::contract::StereoSpectrum> {
        self.backend.stereo_spectrum()
    }

    /// Read a frame from the running local audio filter, if enabled.
    pub fn request_spectrum(&mut self) {
        self.backend.request_spectrum()
    }

    /// Live frequency levels, kept out of persisted snapshots and remote control.
    /// An empty slice means no frame has been reported by the decoder.
    pub fn spectrum(&self) -> Option<&[f32]> {
        self.backend.spectrum()
    }

    #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
    pub(crate) fn probe_driver(&self) -> Option<&'static str> {
        self.backend.probe_driver()
    }

    /// Keep the user paused when webOS restores the application. Re-read
    /// the preceding keyframe after the former decoder has been retired.
    #[cfg(ferrex_webos)]
    pub fn set_tv_visible(&mut self, visible: bool) {
        if !visible {
            self.set_paused(true);
        }
        self.set_native_presenter_host_visible(visible);
        self.backend.adapter.set_tv_backgrounded(!visible);
    }

    #[cfg(ferrex_webos)]
    pub fn tv_status(&self) -> ferrex_player_mpv::webos::Status {
        self.backend
            .adapter
            .output
            .as_ref()
            .map(|o| o.status())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> &PlaybackSnapshot {
        self.story_parent.as_ref().map_or_else(
            || self.backend.snapshot(),
            |parent| parent.backend.snapshot(),
        )
    }

    /// The startup pause while selecting tracks can look like a paused
    /// episode. Keep the way to stop a slow opening until output is ready.
    pub fn started_for_cut(&self) -> bool {
        self.story_parent.is_none() && self.backend.started_for_cut()
    }

    /// Only a settled main decoder can accept a contextual jump.
    pub fn cue_position_ready(&self) -> bool {
        self.story_parent.is_none() && self.backend.cue_position_ready()
    }

    pub(crate) fn scene_source(
        &self,
        selected: &PlaybackSource,
        session: uuid::Uuid,
        target_ms: u64,
        end_ms: u64,
    ) -> Option<PlaybackSource> {
        if self.story_parent.is_some() {
            return None;
        }
        self.backend
            .scene_source(selected, session, target_ms, end_ms)
    }

    pub(crate) fn story_position_ready(&self) -> bool {
        self.backend.story_position_ready()
    }

    pub(crate) fn park_for_story(&mut self) -> bool {
        self.backend.snapshot().is_paused() && self.park()
    }

    /// Like a story, but a cut can also begin where a file has ended.
    pub(crate) fn park_for_cut(&mut self) -> bool {
        self.rests() && self.park()
    }

    /// Paused, or at the end of its file. In the second case mpv has unloaded
    /// it: there is no picture any more, and no place to seek or play from.
    fn rests(&self) -> bool {
        let snapshot = self.backend.snapshot();
        snapshot.is_paused()
            || snapshot.state == PlaybackState::Ended
                && snapshot.end_reason == Some(EndReason::Eof)
    }

    fn park(&mut self) -> bool {
        // A story cannot borrow the single system decoder from a paused film.
        #[cfg(ferrex_webos)]
        if self.backend.adapter.output.is_some() {
            return false;
        }
        if self.story_parent.is_some() || !self.backend.can_park_film() {
            return false;
        }
        #[cfg(ferrex_native_ui)]
        if self.backend.presentation.is_some()
            && self.backend.snapshot().presenter
                != crate::contract::PresenterState::Attached
        {
            return false;
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        if !self.backend.park_renderer() {
            return false;
        }
        #[cfg(ferrex_native_ui)]
        if self.backend.presentation.is_some()
            && !self.set_native_presenter_host_visible(false)
        {
            self.unpark();
            return false;
        }
        true
    }

    pub(crate) fn resume_from_story(&mut self) -> bool {
        self.unpark() && self.backend.snapshot().is_paused()
    }

    /// The counterpart of [`Self::park_for_cut`].
    pub(crate) fn resume_from_cut(&mut self) -> bool {
        self.unpark() && self.rests()
    }

    fn unpark(&mut self) -> bool {
        #[cfg(feature = "mpv-vulkan-composited")]
        if !self.backend.resume_renderer() {
            return false;
        }
        #[cfg(ferrex_native_ui)]
        if let Some(presentation) = self.backend.presentation.as_ref() {
            presentation.restore_story_host();
        }
        self.synchronize_snapshot();
        true
    }

    /// Called only after the restored parent passed its generation and
    /// position checks. Keep it paused until the native overlay reattaches.
    pub(crate) fn play_after_story(&mut self) -> bool {
        #[cfg(ferrex_native_ui)]
        if self
            .backend
            .presentation
            .as_ref()
            .is_some_and(NativePresentation::defer_story_resume)
        {
            self.invalidate_companion_execution();
            return true;
        }
        self.apply_command(PlaybackCommand::SetPaused(false))
            .is_ok()
    }

    pub(crate) fn isolate_story(&mut self, parent: PlaybackSession) {
        self.story_parent = Some(Box::new(parent));
        self.companion_revision = None;
    }

    pub(crate) fn take_story_parent(&mut self) -> Option<PlaybackSession> {
        self.story_parent.take().map(|parent| *parent)
    }

    pub fn story_snapshot(&self) -> Option<&PlaybackSnapshot> {
        self.story_parent.as_ref().map(|_| self.backend.snapshot())
    }

    pub(crate) fn parked_parent(&self, snapshot: &PlaybackSnapshot) -> bool {
        self.story_parent
            .as_ref()
            .is_some_and(|parent| parent.backend.snapshot() == snapshot)
    }

    /// Redacted backend, lifecycle, version, and native-output observations.
    pub fn diagnostics(&self) -> PlaybackDiagnosticSnapshot {
        self.backend.diagnostics(self.requested_backend)
    }

    pub fn apply_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Result<(), PlaybackError> {
        self.invalidate_companion_execution();
        self.backend.apply_command(command)
    }

    /// Arm one authenticated local song behind the playing recording.
    pub fn stage_recording(
        &mut self,
        ticket: uuid::Uuid,
        source: &crate::contract::PlaybackSource,
    ) -> bool {
        self.story_parent.is_none()
            && self.backend.stage_recording(ticket, source)
    }

    /// A false result means the track already changed. Stop this decoder
    /// before presenting a different order.
    pub fn clear_recording(&mut self) -> bool {
        self.backend.clear_recording()
    }

    /// Exactly one occurrence, after the preceding EOF and its own start.
    pub fn take_recording(&mut self) -> Option<uuid::Uuid> {
        self.backend.take_recording()
    }

    /// Request a new native position observation, including stationary paused playback.
    pub fn request_position_sample(&mut self) {
        self.backend.request_position_sample()
    }

    pub fn synchronize_snapshot(&mut self) {
        self.backend.poll_events()
    }

    /// Ask for a small copy of the picture on the screen, for the cut between
    /// two episodes. It fits within 960 × 540 and has no subtitles.
    ///
    /// This never waits for the decoder. False means that there is none to be
    /// had now, or that an earlier request is still out. Ask again later. While
    /// a film plays there is none either if making it would hold up the next
    /// picture, as in 4K. A pause has time for it.
    ///
    /// After true, [`Self::take_cut_frame`] has the picture as soon as
    /// [`Self::synchronize_snapshot`] has seen it come. If playback goes
    /// elsewhere first, or mpv fails to make a copy, it never does, and nothing
    /// says so. Another request can follow either way.
    ///
    /// There is none of a private replay.
    pub fn request_cut_frame(&mut self, tag: u64) -> bool {
        self.story_parent.is_none() && self.backend.request_cut_frame(tag)
    }

    /// The newest copy, once: the tag it was asked for with, its width and
    /// height, and opaque RGBA in rows from the top. It outlasts the end of its
    /// file, but not the start of the next.
    pub fn take_cut_frame(&mut self) -> Option<(u64, u32, u32, Vec<u8>)> {
        if self.story_parent.is_some() {
            return None;
        }
        self.backend.take_cut_frame()
    }

    pub(crate) fn companion_revision(&self) -> Option<u64> {
        let backend = self.backend.backend_companion_revision();
        self.companion_revision?.checked_add(backend?)
    }

    pub(crate) fn is_empty_companion_runtime(&self) -> bool {
        if self.companion_retirement.is_some() {
            return false;
        }
        self.is_empty_native_source()
    }
    pub(crate) fn is_empty_native_source(&self) -> bool {
        self.backend.is_empty_companion_runtime()
    }
    pub(crate) fn submit_companion_start_with_preferences(
        &mut self,
        correlation: uuid::Uuid,
        source: &crate::contract::PlaybackSource,
        start: Duration,
        deadline: std::time::Instant,
        preferences: crate::companion_receiver::selected_start::NativeStartPreferences,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        use crate::companion_receiver::ReceiverRejection;
        if self.companion_retirement.is_some() {
            return Err(ReceiverRejection::Unavailable);
        }
        let next = self
            .companion_revision
            .and_then(|n| n.checked_add(1))
            .ok_or(ReceiverRejection::Unavailable)?;
        #[cfg(ferrex_native_ui)]
        if let Some(presentation) = self.backend.presentation.as_ref() {
            presentation.begin_media_load();
        }
        self.backend.submit_companion_start_with_preferences(
            correlation,
            source,
            start,
            deadline,
            preferences,
        )?;
        self.companion_revision = Some(next);
        Ok(())
    }
    pub(crate) fn take_companion_start(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<
        Result<
            crate::companion_receiver::selected_start::EngineStartedWitness,
            (),
        >,
    > {
        self.backend.take_companion_start(correlation)
    }

    pub(crate) fn invalidate_companion_execution(&mut self) {
        self.companion_revision =
            self.companion_revision.and_then(|n| n.checked_add(1));
        self.backend.invalidate_companion_pause();
        self.backend.invalidate_companion_control();
        self.backend.invalidate_companion_start();
    }

    pub(crate) fn supports_companion_pause(&self) -> bool {
        if self.companion_retirement.is_some() {
            return false;
        }
        self.companion_revision().is_some()
    }

    pub(crate) fn submit_companion_pause(
        &mut self,
        correlation: uuid::Uuid,
        paused: bool,
        deadline: std::time::Instant,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        use crate::companion_receiver::ReceiverRejection;
        if self.companion_retirement.is_some() {
            return Err(ReceiverRejection::Unavailable);
        }
        let next = self
            .companion_revision
            .and_then(|n| n.checked_add(1))
            .ok_or(ReceiverRejection::Unavailable)?;
        self.backend
            .submit_companion_pause(correlation, paused, deadline)?;
        #[cfg(ferrex_native_ui)]
        if let Some(presentation) = self.backend.presentation.as_ref() {
            presentation.cancel_story_resume();
        }
        self.companion_revision = Some(next);
        Ok(())
    }

    pub(crate) fn take_companion_pause(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<Result<crate::companion_receiver::EngineControlWitness, ()>>
    {
        self.backend.take_companion_pause(correlation)
    }

    pub(crate) fn discard_companion_pause(&mut self, correlation: uuid::Uuid) {
        self.backend.discard_companion_pause(correlation);
    }

    pub(crate) fn submit_companion_control(
        &mut self,
        correlation: uuid::Uuid,
        action: crate::companion_receiver::NativeAction,
        deadline: std::time::Instant,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        if self.companion_retirement.is_some() {
            return Err(
                crate::companion_receiver::ReceiverRejection::Unavailable,
            );
        }
        let next = self
            .companion_revision
            .and_then(|n| n.checked_add(1))
            .ok_or(crate::companion_receiver::ReceiverRejection::Unavailable)?;
        self.backend
            .submit_companion_control(correlation, action, deadline)?;
        self.companion_revision = Some(next);
        Ok(())
    }
    pub(crate) fn take_companion_control(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<Result<crate::companion_receiver::EngineControlWitness, ()>>
    {
        self.backend.take_companion_control(correlation)
    }
    pub(crate) fn discard_companion_control(
        &mut self,
        correlation: uuid::Uuid,
    ) {
        self.backend.discard_companion_control(correlation);
    }
    pub fn native_owner_identity(
        &self,
    ) -> crate::companion_receiver::NativeOwnerIdentity {
        crate::companion_receiver::NativeOwnerIdentity {
            id: self.native_owner_id,
            generation: self.snapshot().generation,
        }
    }
    pub(crate) fn observe_companion_worker_join(
        &mut self,
        observer: crate::companion_receiver::worker_join::WorkerJoinObserver,
    ) {
        self.backend.observe_companion_worker_join(observer);
    }
    pub(crate) fn retire_companion_executor(
        &mut self,
    ) -> Result<
        crate::companion_receiver::PendingExecutorRetirement,
        crate::companion_receiver::ReceiverRejection,
    > {
        if self.companion_retirement.is_some() {
            return Err(crate::companion_receiver::ReceiverRejection::Busy);
        }
        let retirement = self
            .companion_retirement_counter
            .checked_add(1)
            .ok_or(crate::companion_receiver::ReceiverRejection::Unavailable)?;
        self.companion_retirement_counter = retirement;
        self.companion_retirement = Some(retirement);
        self.invalidate_companion_execution();
        self.backend.retire_companion_requests();
        Ok(crate::companion_receiver::PendingExecutorRetirement {
            owner: self.native_owner_identity(),
            retirement,
        })
    }
    pub(crate) fn read_executor_retirement(
        &mut self,
        pending: crate::companion_receiver::PendingExecutorRetirement,
    ) -> crate::companion_receiver::ExecutorRetirementReadback {
        use crate::companion_receiver::{
            ExecutorRetirementReadback, NativeExecutorQuiescence,
        };
        if pending.owner != self.native_owner_identity()
            || self.companion_retirement != Some(pending.retirement)
        {
            return ExecutorRetirementReadback::OwnerChanged;
        }
        self.synchronize_snapshot();
        if pending.owner != self.native_owner_identity() {
            return ExecutorRetirementReadback::OwnerChanged;
        }
        if let Some(reason) = self.backend.companion_drain_failure() {
            return ExecutorRetirementReadback::Unprovable(reason);
        }
        if !self.backend.companion_requests_quiescent() {
            return ExecutorRetirementReadback::Pending(pending);
        }
        ExecutorRetirementReadback::Quiescent(NativeExecutorQuiescence {
            owner: pending.owner,
            retirement: pending.retirement,
            worker_joined: false,
        })
    }
    pub(crate) fn reopen_companion_executor(
        &mut self,
        witness: crate::companion_receiver::NativeExecutorQuiescence,
    ) -> bool {
        if !self.admits_companion_quiescence(&witness) {
            return false;
        }
        self.invalidate_companion_execution();
        self.companion_retirement = None;
        true
    }
    pub(crate) fn admits_companion_quiescence(
        &self,
        witness: &crate::companion_receiver::NativeExecutorQuiescence,
    ) -> bool {
        if witness.worker_joined
            || witness.owner != self.native_owner_identity()
            || self.companion_retirement != Some(witness.retirement)
        {
            return false;
        }
        if !self.backend.companion_requests_quiescent()
            || self.backend.companion_drain_failure().is_some()
        {
            return false;
        }
        true
    }
    pub fn track_intent(
        &self,
    ) -> Option<crate::contract::TrackPreferenceIntent> {
        self.story_parent.as_ref().map_or_else(
            || self.backend.track_intent(),
            |parent| parent.backend.track_intent(),
        )
    }

    pub fn refresh_tracks(&mut self) -> TrackCatalog {
        self.backend.refresh_tracks()
    }

    pub fn select_audio_track(
        &mut self,
        track_id: &TrackId,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SelectAudio(track_id.clone()))
    }

    pub fn select_subtitle_track(
        &mut self,
        track_id: Option<&TrackId>,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SelectSubtitle(track_id.cloned()))
    }

    pub fn choose_quality(
        &mut self,
        quality: FilmQuality,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::ChooseQuality(quality))
    }

    /// Has the title play from another of its sources. What plays goes on
    /// until that one is there.
    pub fn pick_source(&mut self, file: String) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::PickSource(file))
    }

    /// Has the title play in the cut that others see who watch along now. What
    /// plays goes on until that one is there.
    pub fn watch_together(&mut self) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::WatchTogether)
    }

    /// Add a local sidecar subtitle to the current playback generation.
    /// `select=true` requests immediate selection; `false` leaves selection to
    /// the backend's automatic track policy.
    pub fn add_external_subtitle(
        &mut self,
        source: PlaybackFilePath,
        select: bool,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::AddExternalSubtitle {
            source,
            select,
        })
    }

    pub fn select_chapter(
        &mut self,
        chapter_id: &ChapterId,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SelectChapter(chapter_id.clone()))
    }

    pub fn select_edition(
        &mut self,
        edition_id: &EditionId,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SelectEdition(edition_id.clone()))
    }

    pub fn set_subtitles_enabled(&mut self, enabled: bool) {
        self.invalidate_companion_execution();
        self.backend.set_subtitles_enabled(enabled);
    }

    pub fn subtitles_enabled(&self) -> bool {
        self.backend.subtitles_enabled()
    }

    pub fn set_paused(&mut self, paused: bool) {
        if let Err(error) =
            self.apply_command(PlaybackCommand::SetPaused(paused))
        {
            log::error!("Failed to set playback pause state: {error}");
        }
    }

    pub fn paused(&self) -> bool {
        self.story_parent.is_some() || self.backend.paused()
    }

    pub fn position(&mut self) -> Duration {
        self.synchronize_snapshot();
        self.snapshot().position
    }

    pub fn duration(&mut self) -> Duration {
        self.synchronize_snapshot();
        self.snapshot().duration.unwrap_or(Duration::ZERO)
    }

    pub fn seek(
        &mut self,
        position: Duration,
        _accurate: bool,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SeekAbsolute(position))
    }

    pub fn set_volume(&mut self, volume: f64) {
        if let Err(error) =
            self.apply_command(PlaybackCommand::SetVolume(volume))
        {
            log::error!("Failed to set playback volume: {error}");
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        if let Err(error) = self.apply_command(PlaybackCommand::SetMuted(muted))
        {
            log::error!("Failed to set playback mute state: {error}");
        }
    }

    pub fn set_speed(&mut self, speed: f64) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SetSpeed(speed))
    }

    /// Plays this many parts in a million faster, up to a thousand, without
    /// changing the speed that a viewer sees. 0 ends it.
    pub fn set_pace(&mut self, ppm: i32) {
        if let Err(error) = self.apply_command(PlaybackCommand::SetPace(ppm)) {
            log::warn!("Failed to set the playback pace: {error}");
        }
    }

    /// Remote acquisition gain; independent of the user's volume and mute.
    pub fn set_output_gain(&mut self, gain: f64) {
        if let Err(error) =
            self.apply_command(PlaybackCommand::SetOutputGain(gain))
        {
            log::warn!("Failed to set playback output gain: {error}");
        }
    }

    /// Apply a capability-gated named video profile. User-defined mpv profiles
    /// require the explicit trusted-user configuration policy.
    pub fn apply_video_profile(
        &mut self,
        profile: VideoProfileName,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::ApplyVideoProfile(profile))
    }

    /// Replace the ordered native-video shader chain. Unsupported backends
    /// return [`crate::contract::PlaybackErrorKind::UnsupportedOperation`].
    pub fn set_video_shaders(
        &mut self,
        shaders: Vec<PlaybackFilePath>,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::SetVideoShaders(shaders))
    }

    /// Capture one native-output screenshot at an explicit local destination.
    pub fn capture_screenshot(
        &mut self,
        output: PlaybackFilePath,
        mode: PlaybackScreenshotMode,
    ) -> Result<(), PlaybackError> {
        self.apply_command(PlaybackCommand::CaptureScreenshot { output, mode })
    }

    pub fn has_video(&self) -> bool {
        self.backend.has_video()
    }

    /// Every session receives a coalesced wakeup when events are ready.
    pub fn event_signal(&self) -> PlaybackEventSignal {
        self.backend.event_signal()
    }

    /// Convert a failed Iced raw-host capture into the normal presenter
    /// failure transition for this session generation.
    pub fn native_host_capture_failed(
        &mut self,
        window_id: iced_core::window::Id,
        detail: String,
    ) {
        #[cfg(ferrex_native_ui)]
        self.backend.fail_host_capture(window_id, detail);
        #[cfg(not(ferrex_native_ui))]
        let _ = (window_id, detail);
    }

    /// Re-query a platform-owned native video root from the UI thread. This is
    /// intentionally separate from decoded-frame/event polling because window
    /// movement and occlusion can change without producing an mpv event.
    pub fn refresh_native_presenter(&mut self) {
        #[cfg(ferrex_native_ui)]
        if let Err(error) = self.backend.refresh_presenter() {
            log::warn!("Could not refresh native presenter: {error}");
        }
    }

    /// Complete the shell-controlled visibility handoff for an integrated
    /// native presenter. The presenter attaches while hidden; the shell calls
    /// this only after its retained main window has been hidden.
    pub fn set_native_presenter_host_visible(&mut self, visible: bool) -> bool {
        #[cfg(ferrex_native_ui)]
        {
            match self.backend.set_presenter_host_visible(visible) {
                Ok(available) => available,
                Err(error) => {
                    log::warn!(
                        "Could not update native presenter host visibility: {error}"
                    );
                    false
                }
            }
        }
        #[cfg(not(ferrex_native_ui))]
        {
            let _ = visible;
            false
        }
    }

    #[cfg(feature = "ui")]
    pub fn widget<'a, Theme>(
        &'a self,
        _native_host_window: Option<iced_core::window::Id>,
    ) -> iced::Element<'a, crate::PlayerMessage, Theme, iced_wgpu::Renderer>
    where
        Theme: 'a,
    {
        #[cfg(ferrex_native_ui)]
        if let (Some(presentation), Some(window_id)) =
            (self.backend.presentation.as_ref(), _native_host_window)
        {
            use crate::{
                contract::PresenterState,
                native_video_slot::{
                    NativeVideoSlot, NativeVideoSlotAppearance,
                },
            };

            let appearance = match self.backend.snapshot().presenter {
                PresenterState::Attached
                | PresenterState::Hidden
                | PresenterState::Suspended => {
                    NativeVideoSlotAppearance::Transparent
                }
                PresenterState::Failed => NativeVideoSlotAppearance::Failed,
                PresenterState::Detached
                | PresenterState::AwaitingHost
                | PresenterState::AwaitingVideoOutput => {
                    NativeVideoSlotAppearance::Loading
                }
            };
            let slot: iced::Element<'a, _, Theme, iced_wgpu::Renderer> =
                NativeVideoSlot::new(
                    presentation.slot_handle(window_id),
                    crate::PlayerMessage::CaptureNativeVideoHost,
                )
                .appearance(appearance)
                .on_presenter_update(|| {
                    crate::PlayerMessage::NativePresenterUpdated
                })
                .into();
            #[cfg(ferrex_webos)]
            let slot = self
                .backend
                .captions
                .place(slot, self.backend.adapter.output.as_deref());
            return slot;
        }

        iced::widget::Space::new()
            .width(iced::Length::Fill)
            .height(iced::Length::Fill)
            .into()
    }
}

impl PlaybackSession {
    /// Start app-owned shutdown while leaving the native window event loop
    /// serviceable. The caller must keep polling before releasing its GPU.
    pub fn begin_app_shutdown(&mut self) -> Result<(), PlaybackError> {
        #[cfg(ferrex_native_ui)]
        if let Some(presentation) = self.backend.presentation.as_ref() {
            // Preserve the native-view detach performed by the
            // ordinary Shutdown command before starting owner teardown.
            presentation.detach();
        }
        let child = self.backend.begin_app_shutdown();
        if let Some(parent) = self.story_parent.as_mut() {
            parent.begin_app_shutdown()?;
        }
        child
    }

    /// True only after the native owner and its render context have stopped.
    pub fn poll_app_shutdown(&mut self) -> Result<bool, PlaybackError> {
        let child = self.backend.poll_app_shutdown()?;
        if let Some(parent) = self.story_parent.as_mut() {
            return Ok(parent.poll_app_shutdown()? && child);
        }
        Ok(child)
    }
}

impl Drop for PlaybackSession {
    fn drop(&mut self) {
        let _ = self.apply_command(PlaybackCommand::Shutdown);
    }
}
