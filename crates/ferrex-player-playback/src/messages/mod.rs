//! Playback domain messages and subscription payloads.
//!
//! Messages describe media loading, controls, seek/track interactions, stream URL
//! resolution, and progress updates independent of the final app state.

/// Playback subscription DTOs.
pub mod subscriptions;

use crate::contract::{ChapterId, EditionId, PlaybackSource, TrackId};
use ferrex_core::player_prelude::{MediaFile, MediaID};
use iced::ContentFit;
use std::fmt;
use std::time::Duration;

#[derive(Clone)]
pub enum PlayerMessage {
    /// Foundation must pass only the current acknowledged executable delivery.
    PlayPersonalChannelDirective {
        ticket: crate::channel_mode::PersonalChannelPlaybackTicket,
        media: MediaFile,
    },
    PlayIdentifiedOrdinary {
        binding: crate::channel_mode::OrdinaryViewingBinding,
        media: MediaFile,
    },
    OrdinaryViewingAcknowledged {
        request: crate::channel_mode::OrdinaryViewingObservationRequest,
        receipt: crate::channel_mode::OrdinaryViewingReceipt,
    },
    /// The shell retains typed delivery failures; uncertain requests retry exactly.
    RetryOrdinaryViewingObservation {
        delivery_id: uuid::Uuid,
    },
    /// Load an acknowledged channel directive; ordinary entry points stay separate.
    PlayChannelDirective {
        ticket: crate::channel_mode::ChannelPlaybackTicket,
        media: MediaFile,
    },
    /// A network completion bound to the selection which started it.
    StreamSourceResolved {
        attempt: u64,
        result: Result<PlaybackSource, String>,
    },
    /// Terminal delivery preserves engine identity across the UI task queue.
    PlaybackEnded {
        attempt: u64,
        generation: crate::contract::SessionGeneration,
        sequence: u64,
    },
    ResetAttempt(u64),
    VideoLoadCompleted {
        attempt: u64,
        generation: crate::contract::SessionGeneration,
        success: bool,
    },
    ExternalPlaybackFinished {
        attempt: u64,
        generation: crate::contract::SessionGeneration,
    },
    // Media control
    PlayMedia(MediaFile),
    PlayMediaWithId(MediaFile, MediaID),
    ContinueMediaIfCurrent {
        media: MediaFile,
        media_id: MediaID,
        attempt: u64,
    },
    /// Accept media and bind an external handoff to the resulting attempt in
    /// one reducer turn, rather than predicting a future attempt identity.
    ContinueMediaExternallyIfCurrent {
        media: MediaFile,
        media_id: MediaID,
        attempt: u64,
    },
    NavigateBack, // Navigate to previous view
    NavigateHome, // Navigate to home/library view

    // Playback control
    Play,
    Pause,
    PlayPause,
    Stop,
    /// Release ordinary playback for a route already chosen by the shell.
    /// Checkpoint observed progress without scheduling Back or Home.
    StopForNavigation,
    ResetAfterStop, // Internal message to reset state after progress update

    // Seeking
    Seek(f64),
    SeekTo(Duration), // Direct command for seeking to specific duration
    SeekRelative(f64),
    /// Skip while preserving the current transport controls visibility.
    SeekRelativeWithoutControls(f64),
    SeekRelease,
    /// End a lost pointer capture without issuing its pending seek or progress.
    SeekDragCancelled,
    SeekBarPressed,
    SeekDone, // Seek operation completed

    // Volume
    SetVolume(f64),
    AdjustVolume(f64),
    SetMuted(bool),
    ToggleMute,

    // Playlist control (NEW - for Phase 2 direct commands)
    ToggleShuffle,
    ToggleRepeat,

    // Episode navigation
    NextEpisode,
    PreviousEpisode,
    /// Move past the remaining titles of this specific personal turn.
    SkipChannelTurn(uuid::Uuid),

    // Video events
    VideoLoaded(bool), // Success flag
    VideoReadyToPlay, // Video is ready to be loaded and played (from streaming domain)
    EndOfStream,
    /// Synchronize a legacy adapter snapshot on the bounded controls timer,
    /// independently of decoded-frame presentation.
    PlaybackSnapshotTick,
    /// Drain copied events from asynchronous native backends without tying
    /// state updates to decoded-frame redraws.
    PlaybackEventsReady,
    /// Capture the renderer window's raw host on the Iced event-loop thread.
    CaptureNativeVideoHost(iced::window::Id),
    /// Completion of one raw-host capture. The native handle itself never
    /// enters the message channel.
    NativeVideoHostCaptured {
        window_id: iced::window::Id,
        result: Result<(), String>,
    },
    /// Drain UI-thread-local presenter effects into `PlaybackSnapshot`.
    NativePresenterUpdated,
    /// Refresh native-root geometry/visibility independently of mpv events.
    NativePresenterRefresh,
    Reload,

    // External player control
    PlayExternal,
    /// Queued handoff/retry owned by the accepted media start attempt.
    PlayExternalIfCurrent(u64),
    // Internal: set a resolved, redacted source and trigger playback.
    SetStreamSource(PlaybackSource),
    // Internal: surface stream authorization failures before opening a renderer
    StreamUrlResolutionFailed(String),

    // UI control
    ShowControls,
    ToggleFullscreen,
    DisableFullscreen,
    ToggleSettings,
    ToggleQueue,
    ReviewLineupEnd(uuid::Uuid),
    CancelLineupEnd(uuid::Uuid),
    FinishLineup(uuid::Uuid),
    OpenOutputPicker,
    QueueJump(String, u64),
    QueuePage(u32),
    ToggleDiagnostics,
    MouseMoved(iced::Point),
    VideoClicked,
    VideoDoubleClicked,

    // Settings
    SetPlaybackSpeed(f64),
    SetContentFit(ContentFit),
    QualityProfileSelected(String),

    // Track selection
    AudioTrackSelected(TrackId),
    SubtitleTrackSelected(Option<TrackId>),
    ChapterSelected(ChapterId),
    EditionSelected(EditionId),
    ToggleSubtitles,
    ToggleSubtitleMenu,
    ToggleQualityMenu,
    ToggleAppsinkBackend,
    CycleAudioTrack,
    CycleSubtitleTrack,
    CycleSubtitleSimple, // Simple subtitle cycling for left-click
    TracksLoaded,

    // Overlay hide timer
    CheckControlsVisibility,

    // External player status messages
    ExternalPlaybackStarted,
    ExternalPlaybackUpdate {
        position: f64,
        duration: f64,
    },
    ExternalPlaybackEnded,
    PollExternalMpv,
    ProgressHeartbeat,
}

impl fmt::Debug for PlayerMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Using write! macro directly is more efficient than the derived version
        // which builds up intermediate structures
        match self {
            PlayerMessage::PlayPersonalChannelDirective { ticket, .. } => {
                write!(
                    f,
                    "PlayPersonalChannelDirective({})",
                    ticket.ticket.directive_id
                )
            }
            PlayerMessage::PlayIdentifiedOrdinary { binding, .. } => {
                write!(f, "PlayIdentifiedOrdinary({})", binding.delivery_id)
            }
            PlayerMessage::OrdinaryViewingAcknowledged { receipt, .. } => {
                write!(f, "OrdinaryViewingAcknowledged({})", receipt.command_id)
            }
            PlayerMessage::RetryOrdinaryViewingObservation { delivery_id } => {
                write!(f, "RetryOrdinaryViewingObservation({delivery_id})")
            }
            PlayerMessage::PlayChannelDirective { ticket, .. } => {
                write!(f, "PlayChannelDirective({})", ticket.directive_id)
            }
            PlayerMessage::StreamSourceResolved { attempt, .. } => {
                write!(f, "StreamSourceResolved({attempt}, <redacted>)")
            }
            PlayerMessage::PlaybackEnded { .. } => write!(f, "EndOfStream"),
            PlayerMessage::ResetAttempt(_) => write!(f, "ResetAfterStop"),
            PlayerMessage::VideoLoadCompleted { success, .. } => {
                write!(f, "VideoLoaded({success})")
            }
            PlayerMessage::ExternalPlaybackFinished { .. } => {
                write!(f, "ExternalPlaybackEnded")
            }
            // Media control
            PlayerMessage::PlayMedia(media) => {
                write!(f, "PlayMedia({:?})", media)
            }
            PlayerMessage::ContinueMediaIfCurrent { attempt, .. } => {
                write!(f, "ContinueMediaIfCurrent({attempt})")
            }
            PlayerMessage::ContinueMediaExternallyIfCurrent {
                attempt, ..
            } => {
                write!(f, "ContinueMediaExternallyIfCurrent({attempt})")
            }
            PlayerMessage::PlayMediaWithId(media, id) => {
                write!(f, "PlayMediaWithId({:?}, {:?})", media, id)
            }
            PlayerMessage::NavigateBack => write!(f, "NavigateBack"),
            PlayerMessage::NavigateHome => write!(f, "NavigateHome"),

            // Playback control - grouping simple variants
            PlayerMessage::Play => write!(f, "Play"),
            PlayerMessage::Pause => write!(f, "Pause"),
            PlayerMessage::PlayPause => write!(f, "PlayPause"),
            PlayerMessage::Stop => write!(f, "Stop"),
            PlayerMessage::StopForNavigation => write!(f, "StopForNavigation"),
            PlayerMessage::ResetAfterStop => write!(f, "ResetAfterStop"),

            // Seeking
            PlayerMessage::Seek(pos) => write!(f, "Seek({})", pos),
            PlayerMessage::SeekTo(duration) => {
                write!(f, "SeekTo({:?})", duration)
            }
            PlayerMessage::SeekRelative(delta) => {
                write!(f, "SeekRelative({})", delta)
            }
            PlayerMessage::SeekRelativeWithoutControls(delta) => {
                write!(f, "SeekRelativeWithoutControls({})", delta)
            }
            PlayerMessage::SeekRelease => write!(f, "SeekRelease"),
            PlayerMessage::SeekDragCancelled => write!(f, "SeekDragCancelled"),
            PlayerMessage::SeekBarPressed => write!(f, "SeekBarPressed"),
            PlayerMessage::SeekDone => write!(f, "SeekDone"),

            // Volume
            PlayerMessage::SetVolume(vol) => write!(f, "SetVolume({})", vol),
            PlayerMessage::AdjustVolume(delta) => {
                write!(f, "AdjustVolume({})", delta)
            }
            PlayerMessage::SetMuted(muted) => write!(f, "SetMuted({})", muted),
            PlayerMessage::ToggleMute => write!(f, "ToggleMute"),

            // Playlist control
            PlayerMessage::ToggleShuffle => write!(f, "ToggleShuffle"),
            PlayerMessage::ToggleRepeat => write!(f, "ToggleRepeat"),

            // Episode navigation
            PlayerMessage::NextEpisode => write!(f, "NextEpisode"),
            PlayerMessage::PreviousEpisode => write!(f, "PreviousEpisode"),
            PlayerMessage::SkipChannelTurn(_) => write!(f, "SkipChannelTurn"),

            // Video events
            PlayerMessage::VideoLoaded(success) => {
                write!(f, "VideoLoaded({})", success)
            }
            PlayerMessage::VideoReadyToPlay => write!(f, "VideoReadyToPlay"),
            PlayerMessage::EndOfStream => write!(f, "EndOfStream"),
            PlayerMessage::PlaybackSnapshotTick => {
                write!(f, "PlaybackSnapshotTick")
            }
            PlayerMessage::PlaybackEventsReady => {
                write!(f, "PlaybackEventsReady")
            }
            PlayerMessage::CaptureNativeVideoHost(_) => {
                write!(f, "CaptureNativeVideoHost(<window>)")
            }
            PlayerMessage::NativeVideoHostCaptured { result, .. } => {
                write!(
                    f,
                    "NativeVideoHostCaptured({})",
                    if result.is_ok() { "ok" } else { "error" }
                )
            }
            PlayerMessage::NativePresenterUpdated => {
                write!(f, "NativePresenterUpdated")
            }
            PlayerMessage::NativePresenterRefresh => {
                write!(f, "NativePresenterRefresh")
            }
            PlayerMessage::Reload => write!(f, "Reload"),

            // External player control
            PlayerMessage::PlayExternal => write!(f, "PlayExternal"),
            PlayerMessage::PlayExternalIfCurrent(attempt) => {
                write!(f, "PlayExternalIfCurrent({attempt})")
            }
            PlayerMessage::SetStreamSource(_) => {
                write!(f, "SetStreamSource(<redacted>)")
            }
            PlayerMessage::StreamUrlResolutionFailed(_) => {
                write!(f, "StreamUrlResolutionFailed(<redacted>)")
            }

            // UI control
            PlayerMessage::ShowControls => write!(f, "ShowControls"),
            PlayerMessage::ToggleFullscreen => write!(f, "ToggleFullscreen"),
            PlayerMessage::DisableFullscreen => write!(f, "DisableFullscreen"),
            PlayerMessage::ToggleSettings => write!(f, "ToggleSettings"),
            PlayerMessage::ToggleQueue => write!(f, "ToggleQueue"),
            PlayerMessage::ReviewLineupEnd(_) => write!(f, "ReviewLineupEnd"),
            PlayerMessage::CancelLineupEnd(_) => write!(f, "CancelLineupEnd"),
            PlayerMessage::FinishLineup(_) => write!(f, "FinishLineup"),
            PlayerMessage::OpenOutputPicker => write!(f, "OpenOutputPicker"),
            PlayerMessage::QueueJump(_, _) => write!(f, "QueueJump"),
            PlayerMessage::QueuePage(offset) => {
                write!(f, "QueuePage({offset})")
            }
            PlayerMessage::ToggleDiagnostics => write!(f, "ToggleDiagnostics"),
            PlayerMessage::MouseMoved(point) => {
                write!(f, "MouseMoved({:?})", point)
            }
            PlayerMessage::VideoClicked => write!(f, "VideoClicked"),
            PlayerMessage::VideoDoubleClicked => {
                write!(f, "VideoDoubleClicked")
            }

            // Settings
            PlayerMessage::SetPlaybackSpeed(speed) => {
                write!(f, "SetPlaybackSpeed({})", speed)
            }
            PlayerMessage::SetContentFit(fit) => {
                write!(f, "SetContentFit({:?})", fit)
            }
            PlayerMessage::QualityProfileSelected(profile) => {
                write!(f, "QualityProfileSelected({profile})")
            }

            // Track selection
            PlayerMessage::AudioTrackSelected(track) => {
                write!(f, "AudioTrackSelected({})", track)
            }
            PlayerMessage::SubtitleTrackSelected(track) => match track {
                Some(t) => write!(f, "SubtitleTrackSelected(Some({}))", t),
                None => write!(f, "SubtitleTrackSelected(None)"),
            },
            PlayerMessage::ChapterSelected(chapter) => {
                write!(f, "ChapterSelected({})", chapter.as_str())
            }
            PlayerMessage::EditionSelected(edition) => {
                write!(f, "EditionSelected({})", edition.as_str())
            }
            PlayerMessage::ToggleSubtitles => write!(f, "ToggleSubtitles"),
            PlayerMessage::ToggleSubtitleMenu => {
                write!(f, "ToggleSubtitleMenu")
            }
            PlayerMessage::ToggleQualityMenu => write!(f, "ToggleQualityMenu"),
            PlayerMessage::ToggleAppsinkBackend => {
                write!(f, "ToggleAppsinkBackend")
            }
            PlayerMessage::CycleAudioTrack => write!(f, "CycleAudioTrack"),
            PlayerMessage::CycleSubtitleTrack => {
                write!(f, "CycleSubtitleTrack")
            }
            PlayerMessage::CycleSubtitleSimple => {
                write!(f, "CycleSubtitleSimple")
            }
            PlayerMessage::TracksLoaded => write!(f, "TracksLoaded"),
            PlayerMessage::CheckControlsVisibility => {
                write!(f, "CheckControlsVisibility")
            }
            PlayerMessage::ExternalPlaybackStarted => {
                write!(f, "ExternalPlaybackStarted")
            }
            PlayerMessage::ProgressHeartbeat => write!(f, "ProgressHeartbeat"),
            PlayerMessage::ExternalPlaybackUpdate { position, duration } => {
                write!(
                    f,
                    "ExternalPlaybackUpdate {{ position: {}, duration: {} }}",
                    position, duration
                )
            }
            PlayerMessage::ExternalPlaybackEnded => {
                write!(f, "ExternalPlaybackEnded")
            }
            PlayerMessage::PollExternalMpv => write!(f, "PollExternalMpv"),
        }
    }
}
