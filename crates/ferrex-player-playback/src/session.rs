//! Backend-neutral playback session handle used by player state and views.

use std::time::Duration;

#[cfg(feature = "mpv")]
use std::ops::{Deref, DerefMut};

#[cfg(all(
    feature = "mpv",
    feature = "ui",
    any(target_os = "windows", target_os = "macos")
))]
use crate::contract::PresenterEvent;
#[cfg(all(
    feature = "mpv",
    feature = "ui",
    any(target_os = "windows", target_os = "macos")
))]
use crate::native_presentation::NativePresentation;
use crate::{
    contract::{
        BackendRequest, ChapterId, EditionId, PlaybackCommand, PlaybackError,
        PlaybackEventSignal, PlaybackFilePath, PlaybackScreenshotMode,
        PlaybackSnapshot, TrackCatalog, TrackId, VideoProfileName,
    },
    diagnostics::PlaybackDiagnosticSnapshot,
    subwave_adapter::SubwavePlaybackAdapter,
};
#[cfg(feature = "mpv")]
use crate::{
    contract::{FallbackReason, PlaybackErrorKind, PlaybackTarget},
    mpv_adapter::MpvPlaybackAdapter,
};

/// Active in-process playback session.
///
/// Backend variants remain private so domain and view code cannot branch on a
/// concrete engine. Capability and target differences are read from
/// [`PlaybackSnapshot`].
pub struct PlaybackSession {
    native_owner_id: uuid::Uuid,
    companion_retirement: Option<u64>,
    companion_retirement_counter: u64,
    companion_revision: Option<u64>,
    requested_backend: BackendRequest,
    backend: BackendSession,
}

enum BackendSession {
    Subwave(Box<SubwavePlaybackAdapter>),
    #[cfg(feature = "mpv")]
    Mpv(Box<MpvBackendSession>),
}

/// Preflight result that chooses the mpv option set before its worker starts.
/// A live platform presenter is retained here only on supported UI targets.
#[cfg(feature = "mpv")]
pub(crate) struct MpvPresentationPlan {
    target: PlaybackTarget,
    fallback: Option<FallbackReason>,
    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
    presentation: Option<NativePresentation>,
}

#[cfg(feature = "mpv")]
impl MpvPresentationPlan {
    pub(crate) const fn target(&self) -> PlaybackTarget {
        self.target
    }
}

#[cfg(feature = "mpv")]
struct MpvBackendSession {
    adapter: Box<MpvPlaybackAdapter>,
    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
    presentation: Option<NativePresentation>,
}

#[cfg(feature = "mpv")]
impl Deref for MpvBackendSession {
    type Target = MpvPlaybackAdapter;

    fn deref(&self) -> &Self::Target {
        &self.adapter
    }
}

#[cfg(feature = "mpv")]
impl DerefMut for MpvBackendSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.adapter
    }
}

#[cfg(feature = "mpv")]
impl MpvBackendSession {
    fn new(adapter: MpvPlaybackAdapter, plan: MpvPresentationPlan) -> Self {
        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        let mut adapter = adapter;

        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        let presentation = plan.presentation;

        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        if let Some(presentation) = presentation.as_ref() {
            adapter.configure_integrated_presentation(
                &presentation.capabilities(),
            );
        }

        #[cfg(not(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        )))]
        let _ = plan;

        Self {
            adapter: Box::new(adapter),
            #[cfg(all(
                feature = "ui",
                any(target_os = "windows", target_os = "macos")
            ))]
            presentation,
        }
    }

    fn apply_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Result<(), PlaybackError> {
        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        {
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
        self.adapter.poll_events();
        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        if let Err(error) = self.synchronize_presenter() {
            log::warn!("Could not synchronize native presenter: {error}");
        }
    }

    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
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

    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
    fn drain_presenter_state(&mut self) -> Result<(), PlaybackError> {
        let Some(presentation) = self.presentation.as_ref() else {
            return Ok(());
        };

        if let Some(fullscreen) = presentation.take_fullscreen_request() {
            self.adapter
                .apply_command(PlaybackCommand::SetFullscreen(fullscreen))?;
        }

        let events = presentation.drain_events();
        let mut fallback = false;
        for event in events {
            let fallback_reason = match &event {
                PresenterEvent::FallbackRequested(reason) => {
                    Some(reason.clone())
                }
                _ => None,
            };
            self.adapter
                .record_event(crate::contract::PlaybackEvent::Presenter(event));
            if let Some(reason) = fallback_reason {
                if reason.to == PlaybackTarget::MPV_NATIVE_WINDOW {
                    self.adapter.commit_native_window_fallback(reason);
                } else {
                    self.adapter.record_event(
                        crate::contract::PlaybackEvent::Fallback(reason),
                    );
                }
                fallback = true;
            }
        }
        if fallback {
            presentation.detach();
            self.presentation = None;
        }
        Ok(())
    }

    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
    fn fail_host_capture(
        &mut self,
        window_id: iced::window::Id,
        detail: String,
    ) {
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.fail_host_capture(window_id, detail);
            let _ = self.drain_presenter_state();
        }
    }

    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
    fn refresh_presenter(&mut self) -> Result<(), PlaybackError> {
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.refresh_platform_window();
        }
        self.drain_presenter_state()
    }

    #[cfg(all(
        feature = "ui",
        any(target_os = "windows", target_os = "macos")
    ))]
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
    /// Resolve integrated presenter availability before libmpv receives its
    /// immutable startup option set. A failed preflight therefore starts the
    /// ordinary native-window path with OSC and native input enabled.
    #[cfg(feature = "mpv")]
    pub(crate) fn preflight_mpv_presentation(
        requested_target: PlaybackTarget,
        generation: crate::contract::SessionGeneration,
    ) -> MpvPresentationPlan {
        if requested_target != PlaybackTarget::MPV_INTEGRATED {
            return MpvPresentationPlan {
                target: requested_target,
                fallback: None,
                #[cfg(all(
                    feature = "ui",
                    any(target_os = "windows", target_os = "macos")
                ))]
                presentation: None,
            };
        }

        #[cfg(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        {
            return match NativePresentation::try_new(generation) {
                Ok(presentation) => MpvPresentationPlan {
                    target: requested_target,
                    fallback: None,
                    presentation: Some(presentation),
                },
                Err(reason) => MpvPresentationPlan {
                    target: PlaybackTarget::MPV_NATIVE_WINDOW,
                    fallback: Some(reason),
                    presentation: None,
                },
            };
        }

        #[cfg(not(all(
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        )))]
        {
            let _ = generation;
            MpvPresentationPlan {
                target: PlaybackTarget::MPV_NATIVE_WINDOW,
                fallback: Some(FallbackReason {
                    code: crate::contract::FallbackReasonCode::UnsupportedPlatform,
                    from: Some(PlaybackTarget::MPV_INTEGRATED),
                    to: PlaybackTarget::MPV_NATIVE_WINDOW,
                    detail: "integrated mpv presentation is unavailable on this UI target"
                        .to_owned(),
                }),
            }
        }
    }

    pub(crate) fn from_subwave(
        adapter: SubwavePlaybackAdapter,
        requested_backend: BackendRequest,
    ) -> Self {
        Self {
            requested_backend,
            backend: BackendSession::Subwave(Box::new(adapter)),
            companion_revision: Some(1),
            native_owner_id: uuid::Uuid::new_v4(),
            companion_retirement: None,
            companion_retirement_counter: 0,
        }
    }

    #[cfg(feature = "mpv")]
    pub(crate) fn from_mpv(
        mut adapter: MpvPlaybackAdapter,
        requested_backend: BackendRequest,
        mut plan: MpvPresentationPlan,
    ) -> Self {
        debug_assert_eq!(adapter.snapshot().target, plan.target);
        if let Some(reason) = plan.fallback.take() {
            adapter.record_fallback(reason);
        }
        Self {
            requested_backend,
            backend: BackendSession::Mpv(Box::new(MpvBackendSession::new(
                adapter, plan,
            ))),
            companion_revision: Some(1),
            native_owner_id: uuid::Uuid::new_v4(),
            companion_retirement: None,
            companion_retirement_counter: 0,
        }
    }

    pub fn snapshot(&self) -> &PlaybackSnapshot {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.snapshot(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.snapshot(),
        }
    }

    /// Redacted backend, lifecycle, version, and native-output observations.
    pub fn diagnostics(&self) -> PlaybackDiagnosticSnapshot {
        match &self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.diagnostics(self.requested_backend)
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.diagnostics(self.requested_backend)
            }
        }
    }

    pub fn apply_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Result<(), PlaybackError> {
        self.invalidate_companion_execution();
        match &mut self.backend {
            BackendSession::Subwave(adapter) => adapter.apply_command(command),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.apply_command(command),
        }
    }

    /// Request a new native position observation, including stationary paused playback.
    pub fn request_position_sample(&mut self) {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.request_position_sample()
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.request_position_sample(),
        }
    }

    pub fn synchronize_snapshot(&mut self) {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.synchronize_core_properties();
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.poll_events(),
        }
    }

    pub(crate) fn companion_revision(&self) -> Option<u64> {
        let backend = match &self.backend {
            BackendSession::Subwave(_) => Some(0),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.backend_companion_revision()
            }
        };
        self.companion_revision?.checked_add(backend?)
    }

    pub(crate) fn is_empty_companion_runtime(&self) -> bool {
        if self.companion_retirement.is_some() {
            return false;
        }
        self.is_empty_native_source()
    }
    pub(crate) fn is_empty_native_source(&self) -> bool {
        match &self.backend {
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.is_empty_companion_runtime()
            }
            _ => false,
        }
    }
    pub(crate) fn submit_companion_start(
        &mut self,
        correlation: uuid::Uuid,
        source: &crate::contract::PlaybackSource,
        start: Duration,
        deadline: std::time::Instant,
    ) -> Result<(), crate::companion_receiver::ReceiverRejection> {
        self.submit_companion_start_with_preferences(
            correlation,
            source,
            start,
            deadline,
            Default::default(),
        )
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
        match &mut self.backend {
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                #[cfg(all(
                    feature = "ui",
                    any(target_os = "windows", target_os = "macos")
                ))]
                if let Some(presentation) = adapter.presentation.as_ref() {
                    presentation.begin_media_load();
                }
                adapter.submit_companion_start_with_preferences(
                    correlation,
                    source,
                    start,
                    deadline,
                    preferences,
                )?;
                self.companion_revision = Some(next);
                Ok(())
            }
            _ => {
                let _ =
                    (correlation, source, start, deadline, next, preferences);
                Err(ReceiverRejection::Unsupported)
            }
        }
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
        match &mut self.backend {
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.take_companion_start(correlation)
            }
            _ => {
                let _ = correlation;
                Some(Err(()))
            }
        }
    }

    pub(crate) fn invalidate_companion_execution(&mut self) {
        self.companion_revision =
            self.companion_revision.and_then(|n| n.checked_add(1));
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.invalidate_companion_pause();
            adapter.invalidate_companion_control();
            adapter.invalidate_companion_start();
        }
    }

    pub(crate) fn supports_companion_pause(&self) -> bool {
        if self.companion_retirement.is_some() {
            return false;
        }
        match &self.backend {
            BackendSession::Subwave(_) => false,
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => self.companion_revision().is_some(),
        }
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
        match &mut self.backend {
            BackendSession::Subwave(_) => {
                let _ = (correlation, paused, deadline, next);
                Err(ReceiverRejection::Unsupported)
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.submit_companion_pause(
                    correlation,
                    paused,
                    deadline,
                )?;
                self.companion_revision = Some(next);
                Ok(())
            }
        }
    }

    pub(crate) fn take_companion_pause(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<Result<crate::companion_receiver::EngineControlWitness, ()>>
    {
        match &mut self.backend {
            BackendSession::Subwave(_) => {
                let _ = correlation;
                Some(Err(()))
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.take_companion_pause(correlation)
            }
        }
    }

    pub(crate) fn discard_companion_pause(&mut self, correlation: uuid::Uuid) {
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.discard_companion_pause(correlation);
        }
        let _ = correlation;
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
        match &mut self.backend {
            BackendSession::Subwave(_) => {
                let _ = (correlation, action, deadline, next);
                Err(crate::companion_receiver::ReceiverRejection::Unsupported)
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.submit_companion_control(
                    correlation,
                    action,
                    deadline,
                )?;
                self.companion_revision = Some(next);
                Ok(())
            }
        }
    }
    pub(crate) fn take_companion_control(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<Result<crate::companion_receiver::EngineControlWitness, ()>>
    {
        match &mut self.backend {
            BackendSession::Subwave(_) => {
                let _ = correlation;
                Some(Err(()))
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.take_companion_control(correlation)
            }
        }
    }
    pub(crate) fn discard_companion_control(
        &mut self,
        correlation: uuid::Uuid,
    ) {
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.discard_companion_control(correlation);
        }
        let _ = correlation;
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
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.observe_companion_worker_join(observer);
            return;
        }
        let _ = observer;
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
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.retire_companion_requests();
        }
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
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &self.backend
            && let Some(reason) = adapter.companion_drain_failure()
        {
            return ExecutorRetirementReadback::Unprovable(reason);
        }
        let quiescent = match &self.backend {
            BackendSession::Subwave(_) => true,
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.companion_requests_quiescent()
            }
        };
        if !quiescent {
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
        #[cfg(feature = "mpv")]
        if let BackendSession::Mpv(adapter) = &self.backend
            && (!adapter.companion_requests_quiescent()
                || adapter.companion_drain_failure().is_some())
        {
            return false;
        }
        true
    }
    pub fn track_intent(
        &self,
    ) -> Option<crate::contract::TrackPreferenceIntent> {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.track_intent(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.track_intent(),
        }
    }

    pub fn refresh_tracks(&mut self) -> TrackCatalog {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => adapter.refresh_tracks(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.refresh_tracks(),
        }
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
        match &mut self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.set_subtitles_enabled(enabled);
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                adapter.set_subtitles_enabled(enabled);
            }
        }
    }

    pub fn subtitles_enabled(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.subtitles_enabled(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.subtitles_enabled(),
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if let Err(error) =
            self.apply_command(PlaybackCommand::SetPaused(paused))
        {
            log::error!("Failed to set playback pause state: {error}");
        }
    }

    pub fn paused(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.snapshot().is_paused(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.paused(),
        }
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
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.has_video(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.has_video(),
        }
    }

    /// Legacy Subwave diagnostic retained during migration. This does not
    /// represent a generic playback capability.
    pub fn is_appsink(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.is_appsink(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => false,
        }
    }

    pub fn uses_wayland_surface(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.uses_wayland_surface(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => false,
        }
    }

    pub fn toggle_diagnostic_backend(&mut self) -> Result<(), PlaybackError> {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.toggle_diagnostic_backend()
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => Err(PlaybackError::new(
                PlaybackErrorKind::Command,
                "Subwave diagnostic backend toggle is unavailable for mpv",
            )),
        }
    }

    pub fn force_appsink(&mut self) -> Result<(), PlaybackError> {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => adapter.force_appsink(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => Err(PlaybackError::new(
                PlaybackErrorKind::Command,
                "Subwave appsink mode is unavailable for mpv",
            )),
        }
    }

    /// Backend-neutral readiness signal for copied asynchronous events.
    pub fn event_signal(&self) -> Option<PlaybackEventSignal> {
        match &self.backend {
            BackendSession::Subwave(_) => None,
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => Some(adapter.event_signal()),
        }
    }

    /// Only poll the legacy in-process decoder during preparation or playback.
    pub fn needs_snapshot_tick(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.needs_snapshot_tick(),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => false,
        }
    }

    /// Whether snapshot changes arrive through a push signal instead of the
    /// migration-only bounded legacy synchronization timer.
    pub fn uses_event_driven_snapshots(&self) -> bool {
        match &self.backend {
            BackendSession::Subwave(_) => false,
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(_) => true,
        }
    }

    /// Convert a failed Iced raw-host capture into the normal presenter
    /// failure/fallback transition for this session generation.
    pub fn native_host_capture_failed(
        &mut self,
        window_id: iced::window::Id,
        detail: String,
    ) {
        #[cfg(all(
            feature = "mpv",
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            adapter.fail_host_capture(window_id, detail);
        }

        #[cfg(not(all(
            feature = "mpv",
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        )))]
        let _ = (window_id, detail);
    }

    /// Re-query a platform-owned native video root from the UI thread. This is
    /// intentionally separate from decoded-frame/event polling because window
    /// movement and occlusion can change without producing an mpv event.
    pub fn refresh_native_presenter(&mut self) {
        #[cfg(all(
            feature = "mpv",
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        if let BackendSession::Mpv(adapter) = &mut self.backend
            && let Err(error) = adapter.refresh_presenter()
        {
            log::warn!("Could not refresh native presenter: {error}");
        }
    }

    /// Complete the shell-controlled visibility handoff for an integrated
    /// native presenter. The presenter attaches while hidden; the shell calls
    /// this only after its retained main window has been hidden.
    pub fn set_native_presenter_host_visible(&mut self, visible: bool) -> bool {
        #[cfg(all(
            feature = "mpv",
            feature = "ui",
            any(target_os = "windows", target_os = "macos")
        ))]
        if let BackendSession::Mpv(adapter) = &mut self.backend {
            return match adapter.set_presenter_host_visible(visible) {
                Ok(available) => available,
                Err(error) => {
                    log::warn!(
                        "Could not update native presenter host visibility: {error}"
                    );
                    false
                }
            };
        }

        let _ = visible;
        false
    }

    #[cfg(feature = "ui")]
    pub fn widget<'a, Theme>(
        &'a self,
        content_fit: iced::ContentFit,
        _native_host_window: Option<iced::window::Id>,
    ) -> iced::Element<'a, crate::PlayerMessage, Theme, iced_wgpu::Renderer>
    where
        Theme: 'a,
    {
        match &self.backend {
            BackendSession::Subwave(adapter) => adapter.widget(content_fit),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                if let (Some(presentation), Some(window_id)) =
                    (adapter.presentation.as_ref(), _native_host_window)
                {
                    use crate::{
                        contract::PresenterState,
                        native_video_slot::{
                            NativeVideoSlot, NativeVideoSlotAppearance,
                        },
                    };

                    let appearance = match adapter.snapshot().presenter {
                        PresenterState::Attached
                        | PresenterState::Hidden
                        | PresenterState::Suspended => {
                            NativeVideoSlotAppearance::Transparent
                        }
                        PresenterState::Failed => {
                            NativeVideoSlotAppearance::Failed
                        }
                        PresenterState::Detached
                        | PresenterState::AwaitingHost
                        | PresenterState::AwaitingVideoOutput => {
                            NativeVideoSlotAppearance::Loading
                        }
                    };
                    return NativeVideoSlot::new(
                        presentation.slot_handle(window_id),
                        crate::PlayerMessage::CaptureNativeVideoHost,
                    )
                    .appearance(appearance)
                    .on_presenter_update(|| {
                        crate::PlayerMessage::NativePresenterUpdated
                    })
                    .into();
                }

                let _ = adapter;
                iced::widget::Space::new()
                    .width(iced::Length::Fill)
                    .height(iced::Length::Fill)
                    .into()
            }
        }
    }
}

impl PlaybackSession {
    /// Start app-owned shutdown while leaving the native window event loop
    /// serviceable. The caller must keep polling before releasing its GPU.
    pub fn begin_app_shutdown(&mut self) -> Result<(), PlaybackError> {
        match &mut self.backend {
            BackendSession::Subwave(adapter) => {
                adapter.apply_command(PlaybackCommand::Shutdown)
            }
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => {
                #[cfg(all(
                    feature = "ui",
                    any(target_os = "windows", target_os = "macos")
                ))]
                if let Some(presentation) = adapter.presentation.as_ref() {
                    // Preserve the native-view detach performed by the
                    // ordinary Shutdown command before starting owner teardown.
                    presentation.detach();
                }
                adapter.begin_app_shutdown()
            }
        }
    }

    /// True only after the native owner and its render context have stopped.
    pub fn poll_app_shutdown(&mut self) -> Result<bool, PlaybackError> {
        match &mut self.backend {
            BackendSession::Subwave(_) => Ok(true),
            #[cfg(feature = "mpv")]
            BackendSession::Mpv(adapter) => adapter.poll_app_shutdown(),
        }
    }
}

impl Drop for PlaybackSession {
    fn drop(&mut self) {
        let _ = self.apply_command(PlaybackCommand::Shutdown);
    }
}

#[cfg(all(
    test,
    feature = "mpv",
    not(any(target_os = "windows", target_os = "macos"))
))]
mod tests {
    use super::*;
    use crate::contract::SessionGeneration;

    #[test]
    fn integrated_preflight_selects_native_controls_before_worker_spawn() {
        let plan = PlaybackSession::preflight_mpv_presentation(
            PlaybackTarget::MPV_INTEGRATED,
            SessionGeneration::new(5),
        );

        assert_eq!(plan.target(), PlaybackTarget::MPV_NATIVE_WINDOW);
        let fallback = plan.fallback.expect("unsupported presenter fallback");
        assert_eq!(fallback.from, Some(PlaybackTarget::MPV_INTEGRATED));
        assert_eq!(fallback.to, PlaybackTarget::MPV_NATIVE_WINDOW);
        assert_eq!(
            fallback.code,
            crate::contract::FallbackReasonCode::UnsupportedPlatform
        );
    }
}
