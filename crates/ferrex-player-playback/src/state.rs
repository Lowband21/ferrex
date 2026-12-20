//! Playback state container for media, stream, controls, and track selection.
//!
//! The state intentionally separates runtime video handles from serializable-ish
//! UI/control flags so reducers and app shells can reason about playback without
//! coupling every caller to the concrete video backend.

use crate::{
    channel_mode::PlaybackContext,
    contract::{
        AudioTrack, BackendKind, BackendRequest, EndReason,
        PlaybackCapabilities, PlaybackCommand, PlaybackSnapshot,
        PlaybackSource, PlaybackState, PlaybackTarget, SessionGeneration,
        SubtitleTrack, TrackId,
    },
    diagnostics::{PlaybackDiagnosticSnapshot, redact_playback_url},
    session::PlaybackSession,
};
use ferrex_core::player_prelude::{MediaFile, MediaID};
use iced::ContentFit;
use std::{
    fmt,
    time::{Duration, Instant},
};

#[cfg(feature = "mpv-vulkan-composited")]
use std::sync::Arc;

#[cfg(feature = "mpv-vulkan-composited")]
use crate::vulkan_compositor::MpvVulkanCompositorBroker;

// Seek bar interaction constants
/// Visible height of the seek bar in pixels.
pub const SEEK_BAR_VISUAL_HEIGHT: f32 = 4.0;
/// Click tolerance multiplier around the visible seek bar height.
pub const SEEK_BAR_CLICK_TOLERANCE_MULTIPLIER: f32 = 7.0;

/// Relative seek distances for the desktop shortcuts and skip buttons, in
/// seconds. Backward distances are positive, as the settings store them.
#[derive(Debug, Clone, Copy)]
pub struct SeekAmounts {
    pub forward_coarse: f64,
    pub backward_coarse: f64,
    pub forward_fine: f64,
    pub backward_fine: f64,
}

impl Default for SeekAmounts {
    fn default() -> Self {
        use crate::constants::seeking::*;
        Self {
            forward_coarse: SEEK_FORWARD_COURSE,
            backward_coarse: SEEK_BACKWARD_COURSE.abs(),
            forward_fine: SEEK_FORWARD_FINE,
            backward_fine: SEEK_BACKWARD_FINE.abs(),
        }
    }
}

/// The amounts are part of the keyboard subscription's identity, so a changed
/// setting replaces the running listener.
impl std::hash::Hash for SeekAmounts {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for amount in [
            self.forward_coarse,
            self.backward_coarse,
            self.forward_fine,
            self.backward_fine,
        ] {
            amount.to_bits().hash(state);
        }
    }
}

/// Optional extra control for the local lineup. A followed queue cannot
/// acquire a control by copying the current row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLineupAction {
    SkipTurn,
    LastTitle,
}

/// Mutable playback state owned by the playback domain.
pub struct PlayerDomainState {
    pub(crate) companion_worker_joins:
        crate::companion_receiver::worker_join::WorkerJoins,
    pub(crate) companion_epoch: u64,
    pub(crate) companion_idle_retirement: Option<uuid::Uuid>,
    pub(crate) companion_start_unconfirmed: bool,
    pub(crate) companion_eof_broker: bool,
    pub(crate) companion_eof_frame:
        Option<crate::companion_receiver::NativeEofBoundary>,
    /// Local request identity allocated before asynchronous source resolution.
    pub playback_attempt: u64,
    pub last_finished_attempt: Option<u64>,
    pub pending_source_attempt: Option<u64>,
    pub pending_eof: Option<(u64, PlaybackSnapshot)>,
    pub delivered_eof: Option<(u64, SessionGeneration)>,
    pub channel_suspended: bool,
    /// Suspension can replace the terminal clock with a paused snapshot
    /// before the failure receipt arrives. Keep its cause on that directive.
    pub interrupted_channel_directive: Option<uuid::Uuid>,
    pub playback_context: crate::channel_mode::PlaybackContext,
    pub identified_playback:
        Option<crate::channel_mode::IdentifiedPlaybackBinding>,
    pub pending_identified_playback:
        Option<crate::channel_mode::IdentifiedPlaybackBinding>,
    /// Outgoing deliveries survive reset/replacement until their matching receipt.
    pub ordinary_observations: std::collections::HashMap<
        uuid::Uuid,
        crate::channel_mode::OrdinaryObservationQueue,
    >,
    pub accepted_ordinary_deliveries: std::collections::HashSet<uuid::Uuid>,
    pub ordinary_recovery_pending: bool,
    pub accepted_channel_directives: std::collections::HashSet<uuid::Uuid>,
    pub pending_channel_ticket:
        Option<crate::channel_mode::ChannelPlaybackTicket>,
    pub channel_seek_after: Option<crate::contract::EventSequence>,
    pub last_channel_observation: Option<(SessionGeneration, u64)>,
    pub last_channel_checkpoint: Option<Instant>,
    pub last_channel_paused: bool,
    // Current media
    pub current_media: Option<MediaFile>,
    pub current_media_id: Option<MediaID>,
    /// Catalog presentation metadata scoped to the requested media identity.
    pub presentation_title: Option<(MediaID, String)>,
    /// Compatibility URI used by legacy streaming/external-player code.
    /// In-process backends consume `current_source` so credentials can travel
    /// in headers instead of this URL.
    pub current_url: Option<url::Url>,
    pub current_source: Option<PlaybackSource>,
    pub is_resolving_stream_url: bool,
    pub stream_url_resolution_failed: bool,

    // Video instance (unified)
    pub video_opt: Option<PlaybackSession>,
    pub playback_generation: SessionGeneration,
    /// Explicit app-owned GPU rendezvous. It contains no source or credential
    /// data and is preserved across normal player-state resets.
    #[cfg(feature = "mpv-vulkan-composited")]
    pub mpv_vulkan_compositor: Option<Arc<MpvVulkanCompositorBroker>>,
    /// Explicit backend request for the next/current load. Auto preserves the
    /// migration default; native-window mpv is opt-in.
    pub backend_request: BackendRequest,
    /// Prevent repeated terminal handling while a polling subscription remains
    /// alive for one final turn of the UI event loop.
    pub terminal_generation_handled: Option<SessionGeneration>,
    /// Playback generation for which the shell has already received the
    /// native-presenter attached handoff. Presenter snapshots can be delivered
    /// repeatedly without repeating the window side effect.
    pub native_presenter_attached_generation: Option<SessionGeneration>,
    /// Playback generation for which the shell has already received the
    /// native-presenter unavailable handoff. This remains separate from the
    /// attached marker because an attached presenter may still fail over later
    /// in the same playback generation.
    pub native_presenter_unavailable_generation: Option<SessionGeneration>,

    // Watch progress tracking
    pub last_progress_update: Option<Instant>,
    pub last_progress_sent: f64,
    pub start_paused: bool,
    pub pending_track_intent:
        Option<(MediaID, crate::contract::TrackPreferenceIntent)>,
    pub pending_resume_position: Option<f32>, // Position to resume at when video loads

    // Playback state
    pub buffered_percentage: f64, // Percentage of video buffered (0.0 to 1.0)
    pub dragging: bool,
    pub last_seek_position: Option<f64>,
    pub last_mouse_y: Option<f32>, // Track vertical mouse position for seek bar validation
    pub seek_bar_hovered: bool, // Track if mouse is hovering over the seek bar
    pub seeking: bool,
    pub seek_started_time: Option<Instant>,

    // Controls visibility
    pub controls: bool,
    pub controls_time: Instant,

    // Player settings
    pub is_fullscreen: bool,
    pub volume: f64,
    pub is_muted: bool,
    pub playback_speed: f64,
    pub content_fit: ContentFit,
    /// Configured skip distances for the transport buttons; the app shell
    /// keeps this in step with its settings.
    pub seek_amounts: SeekAmounts,

    // Playlist control (NEW - for Phase 2 direct commands)
    pub is_shuffle_enabled: bool,
    pub is_repeat_enabled: bool,

    // Settings panel
    pub show_settings: bool,
    pub queue: Option<ferrex_presentation::queue::Queue>,
    pub queue_items: Vec<ferrex_presentation::queue::QueueItem>,
    /// Projection of the server's channel transport capabilities for this queue.
    pub channel_item_navigation: bool,
    pub channel_lineup_action: Option<ChannelLineupAction>,
    pub(crate) lineup_end: Option<(uuid::Uuid, uuid::Uuid)>,
    pub queue_open: bool,
    pub queue_offset: u32,
    pub queue_catalogue_generation: Option<u64>,
    pub last_queue_episode: Option<SeriesQueueReturnOrigin>,
    pub show_diagnostics: bool,

    // Click tracking for double-click, with the pause state before the
    // first click so a double-click can restore it
    pub last_click_time: Option<(Instant, Option<bool>)>,

    // Track selection (NEW)
    pub available_audio_tracks: Vec<AudioTrack>,
    /// Generation that established the mirrored track catalog. Selection
    /// notices are emitted only for later changes in this same generation.
    pub track_catalog_generation: Option<SessionGeneration>,
    pub current_audio_track: Option<TrackId>,
    pub available_subtitle_tracks: Vec<SubtitleTrack>,
    pub current_subtitle_track: Option<TrackId>,
    pub last_subtitle_track: Option<TrackId>,
    pub subtitles_enabled: bool,

    pub track_notification: Option<TrackNotification>,

    pub show_subtitle_menu: bool,

    pub show_quality_menu: bool,
    pub current_quality_profile: Option<String>,

    pub last_seek_time: Option<Instant>,
    pub pending_seek_position: Option<f64>,

    pub last_valid_position: f64,
    pub last_valid_duration: f64,

    pub is_hdr_content: bool,
    pub is_loading_video: bool, // Flag to prevent duplicate video loading
    pub source_duration: Option<f64>, // Original source video duration (never changes)

    /// Process owner for the explicit legacy external-mpv compatibility path.
    /// Playback state exposed to domain/view policy lives in
    /// `external_mpv_snapshot`, not in this native handle.
    pub external_mpv_handle:
        Option<Box<crate::external_mpv::ExternalMpvHandle>>,
    /// Backend-neutral projection of the retained external process. Keeping a
    /// snapshot beside the process owner lets views, progress persistence, and
    /// episode policy use the same state model as in-process backends.
    pub external_mpv_snapshot: Option<PlaybackSnapshot>,
}

/// Existing playback/navigation identities captured before asynchronous completion.
#[derive(Debug, Clone, Copy)]
pub struct SeriesQueueReturnOrigin {
    pub attempt: u64,
    pub episode: ferrex_core::player_prelude::EpisodeID,
    pub caller: ferrex_presentation::navigation::CallerToken,
    pub layer: Option<ferrex_presentation::OpId>,
}

impl fmt::Debug for PlayerDomainState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let current_url = self
            .current_url
            .as_ref()
            .map(|url| redact_playback_url(url.as_str()));
        let current_source = self.current_source.as_ref();
        let video_opt = self.video_opt.as_ref().map(|_| "PlaybackSession(..)");

        f.debug_struct("PlayerDomainState")
            .field("current_media", &self.current_media)
            .field("current_media_id", &self.current_media_id)
            .field("current_url", &current_url)
            .field("current_source", &current_source)
            .field("is_resolving_stream_url", &self.is_resolving_stream_url)
            .field(
                "stream_url_resolution_failed",
                &self.stream_url_resolution_failed,
            )
            .field("video_opt", &video_opt)
            .field("playback_generation", &self.playback_generation)
            .field("backend_request", &self.backend_request)
            .field(
                "terminal_generation_handled",
                &self.terminal_generation_handled,
            )
            .field(
                "native_presenter_attached_generation",
                &self.native_presenter_attached_generation,
            )
            .field(
                "native_presenter_unavailable_generation",
                &self.native_presenter_unavailable_generation,
            )
            .field("last_progress_update", &self.last_progress_update)
            .field("last_progress_sent", &self.last_progress_sent)
            .field("pending_resume_position", &self.pending_resume_position)
            .field("buffered_percentage", &self.buffered_percentage)
            .field("dragging", &self.dragging)
            .field("last_seek_position", &self.last_seek_position)
            .field("last_mouse_y", &self.last_mouse_y)
            .field("seek_bar_hovered", &self.seek_bar_hovered)
            .field("seeking", &self.seeking)
            .field("seek_started_time", &self.seek_started_time)
            .field("controls", &self.controls)
            .field("controls_time", &self.controls_time)
            .field("is_fullscreen", &self.is_fullscreen)
            .field("volume", &self.volume)
            .field("is_muted", &self.is_muted)
            .field("playback_speed", &self.playback_speed)
            .field("content_fit", &self.content_fit)
            .field("is_shuffle_enabled", &self.is_shuffle_enabled)
            .field("is_repeat_enabled", &self.is_repeat_enabled)
            .field("show_settings", &self.show_settings)
            .field("last_click_time", &self.last_click_time)
            .field("available_audio_tracks", &self.available_audio_tracks)
            .field("track_catalog_generation", &self.track_catalog_generation)
            .field("current_audio_track", &self.current_audio_track)
            .field("available_subtitle_tracks", &self.available_subtitle_tracks)
            .field("current_subtitle_track", &self.current_subtitle_track)
            .field("last_subtitle_track", &self.last_subtitle_track)
            .field("subtitles_enabled", &self.subtitles_enabled)
            .field("track_notification", &self.track_notification)
            .field("show_subtitle_menu", &self.show_subtitle_menu)
            .field("show_quality_menu", &self.show_quality_menu)
            .field("current_quality_profile", &self.current_quality_profile)
            .field("last_seek_time", &self.last_seek_time)
            .field("pending_seek_position", &self.pending_seek_position)
            .field("last_valid_position", &self.last_valid_position)
            .field("last_valid_duration", &self.last_valid_duration)
            .field("is_hdr_content", &self.is_hdr_content)
            .field("is_loading_video", &self.is_loading_video)
            .field("source_duration", &self.source_duration)
            .field("external_mpv_handle", &self.external_mpv_handle)
            .field("external_mpv_snapshot", &self.external_mpv_snapshot)
            .finish()
    }
}

/// Short-lived notification shown after track selection changes.
#[derive(Debug, Clone)]
pub struct TrackNotification {
    /// Human-readable notification text.
    pub message: String,
    /// Instant the notification became visible.
    pub show_time: Instant,
}

impl Default for PlayerDomainState {
    fn default() -> Self {
        Self {
            companion_epoch: 1,
            companion_idle_retirement: None,
            companion_start_unconfirmed: false,
            companion_eof_broker: false,
            companion_eof_frame: None,
            playback_attempt: 0,
            last_finished_attempt: None,
            pending_source_attempt: None,
            pending_eof: None,
            delivered_eof: None,
            channel_suspended: false,
            interrupted_channel_directive: None,
            playback_context: Default::default(),
            companion_worker_joins: Default::default(),
            identified_playback: None,
            pending_identified_playback: None,
            ordinary_observations: Default::default(),
            accepted_ordinary_deliveries: Default::default(),
            ordinary_recovery_pending: false,
            accepted_channel_directives: Default::default(),
            pending_channel_ticket: None,
            channel_seek_after: None,
            last_channel_observation: None,
            last_channel_checkpoint: None,
            last_channel_paused: false,
            current_media: None,
            current_media_id: None,
            presentation_title: None,
            current_url: None,
            current_source: None,
            is_resolving_stream_url: false,
            stream_url_resolution_failed: false,
            video_opt: None,
            playback_generation: SessionGeneration::new(0),
            #[cfg(feature = "mpv-vulkan-composited")]
            mpv_vulkan_compositor: None,
            backend_request: BackendRequest::Auto,
            terminal_generation_handled: None,
            native_presenter_attached_generation: None,
            native_presenter_unavailable_generation: None,
            last_progress_update: None,
            last_progress_sent: 0.0,
            start_paused: false,
            pending_track_intent: None,
            pending_resume_position: None,
            buffered_percentage: 0.0, // Start with no buffer
            dragging: false,
            last_seek_position: None,
            last_mouse_y: None,
            seek_bar_hovered: false,
            seeking: false,
            seek_started_time: None,
            controls: true,
            controls_time: Instant::now(),
            is_fullscreen: false,
            volume: 1.0,
            is_muted: false,
            playback_speed: 1.0,
            content_fit: ContentFit::Contain,
            seek_amounts: SeekAmounts::default(),
            is_shuffle_enabled: false,
            is_repeat_enabled: false,
            show_settings: false,
            queue: None,
            queue_items: Vec::new(),
            channel_item_navigation: false,
            channel_lineup_action: None,
            lineup_end: None,
            queue_open: false,
            queue_offset: 0,
            queue_catalogue_generation: None,
            last_queue_episode: None,
            show_diagnostics: false,
            last_click_time: None,
            available_audio_tracks: Vec::new(),
            track_catalog_generation: None,
            current_audio_track: None,
            available_subtitle_tracks: Vec::new(),
            current_subtitle_track: None,
            last_subtitle_track: None,
            subtitles_enabled: false,
            track_notification: None,
            show_subtitle_menu: false,
            show_quality_menu: false,
            current_quality_profile: None,
            last_seek_time: None,
            pending_seek_position: None,
            last_valid_position: 0.0,
            last_valid_duration: 0.0,
            is_hdr_content: false,
            is_loading_video: false,
            source_duration: None,
            external_mpv_handle: None,
            external_mpv_snapshot: None,
        }
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl PlayerDomainState {
    /// The ordinary Next key stays disabled at the end. Explicitly
    /// finishing a lineup is a separate choice inside the open panel.
    pub fn last_title_id(&self) -> Option<uuid::Uuid> {
        let PlaybackContext::Channel(ticket) = &self.playback_context else {
            return None;
        };
        let queue = self.queue.as_ref()?;
        (self.queue_open
            && !self.channel_suspended
            && self.identified_playback.is_none()
            && self.channel_lineup_action
                == Some(ChannelLineupAction::LastTitle)
            && queue.facts.source
                == ferrex_presentation::queue::QueueSource::Channel
            && queue.facts.current_key.as_ref()
                == Some(&ticket.occurrence_id.to_string()))
        .then_some(ticket.directive_id)
    }

    /// A fresh prompt token keeps a late confirmation from answering a
    /// later prompt, even when playback hasn't left this delivery.
    pub fn reviewing_lineup_end(&self) -> Option<uuid::Uuid> {
        let (prompt, delivery) = self.lineup_end?;
        (self.last_title_id() == Some(delivery)).then_some(prompt)
    }

    /// Keep Next turn separate from Next title. A turn can be
    /// suspended even on its last title, except during item replay.
    pub fn skip_turn_id(&self) -> Option<uuid::Uuid> {
        let crate::channel_mode::PlaybackContext::Channel(ticket) =
            &self.playback_context
        else {
            return None;
        };
        let queue = self.queue.as_ref()?;
        (self.channel_item_navigation && self.channel_lineup_action == Some(ChannelLineupAction::SkipTurn) && !self.channel_suspended
            && queue.facts.source == ferrex_presentation::queue::QueueSource::Channel && queue.can_next
            && queue.facts.current_key.as_ref() == Some(&ticket.occurrence_id.to_string())
            && matches!(&self.identified_playback,
                Some(crate::channel_mode::IdentifiedPlaybackBinding::PersonalChannel(current))
                if &crate::channel_mode::ChannelPlaybackTicket::from(current.ticket.clone()) == ticket))
            .then_some(ticket.directive_id)
    }

    /// The native EOF still belongs to this admitted installation. The
    /// ordinary progress writer and party queue use the same boundary.
    pub fn admits_playback_end(
        &self,
        attempt: u64,
        generation: SessionGeneration,
        sequence: u64,
    ) -> bool {
        !self.companion_start_unconfirmed
            && (self.pending_identified_playback.is_none()
                || self.identified_playback.is_some())
            && attempt == self.playback_attempt
            && generation == self.playback_generation
            && self.delivered_eof != Some((attempt, generation))
            && self.pending_eof.as_ref().is_some_and(|(origin, snapshot)| {
                *origin == attempt
                    && snapshot.generation == generation
                    && snapshot.last_sequence.map_or(0, |s| s.get()) == sequence
            })
    }

    /// Invalidate older network/terminal deliveries before a replacement starts.
    pub fn begin_playback_attempt(&mut self) -> Option<u64> {
        self.companion_start_unconfirmed = false;
        self.companion_eof_frame = None;
        self.invalidate_companion_execution();
        self.pending_source_attempt = None;
        self.last_finished_attempt = None;
        let next = self.playback_attempt.checked_add(1)?;
        self.playback_attempt = next;
        self.channel_seek_after = None;
        self.pending_eof = None;
        self.delivered_eof = None;
        self.last_channel_observation = None;
        self.last_channel_checkpoint = None;
        self.last_channel_paused = false;
        Some(next)
    }

    pub fn display_title(&self) -> Option<&str> {
        self.presentation_title
            .as_ref()
            .filter(|(id, _)| Some(*id) == self.current_media_id)
            .map(|(_, title)| title.as_str())
            .or_else(|| {
                self.current_source
                    .as_ref()
                    .and_then(|source| source.title())
            })
            .or_else(|| {
                self.current_media
                    .as_ref()
                    .map(|media| media.filename.as_str())
            })
    }

    pub fn reset(&mut self) {
        let finished = self.playback_attempt;
        self.begin_playback_attempt();
        self.last_finished_attempt = Some(finished);
        self.channel_suspended = false;
        self.interrupted_channel_directive = None;
        self.channel_item_navigation = false;
        self.channel_lineup_action = None;
        self.lineup_end = None;
        self.playback_context = Default::default();
        self.identified_playback = None;
        self.pending_identified_playback = None;
        self.ordinary_recovery_pending = false;
        self.pending_channel_ticket = None;
        self.channel_seek_after = None;
        self.current_media = None;
        self.current_media_id = None;
        self.presentation_title = None;
        self.current_url = None;
        self.current_source = None;
        self.is_resolving_stream_url = false;
        self.stream_url_resolution_failed = false;
        self.video_opt = None;
        self.backend_request = BackendRequest::Auto;
        self.terminal_generation_handled = None;
        self.native_presenter_attached_generation = None;
        self.native_presenter_unavailable_generation = None;
        self.last_progress_update = None;
        self.last_progress_sent = 0.0;
        self.start_paused = false;
        self.pending_resume_position = None;
        self.pending_track_intent = None;
        self.last_valid_position = 0.0;
        self.last_valid_duration = 0.0;
        self.buffered_percentage = 0.0; // Start with no buffer
        self.dragging = false;
        self.last_seek_position = None;
        self.last_mouse_y = None;
        self.seeking = false;
        self.seek_started_time = None;
        self.available_audio_tracks.clear();
        self.track_catalog_generation = None;
        self.current_audio_track = None;
        self.available_subtitle_tracks.clear();
        self.current_subtitle_track = None;
        self.last_subtitle_track = None;
        self.subtitles_enabled = false;
        self.track_notification = None;
        self.queue_open = false;
        self.show_settings = false;
        self.show_subtitle_menu = false;
        self.show_quality_menu = false;
        self.is_hdr_content = false;
        self.is_loading_video = false;
        self.source_duration = None;
        self.content_fit = ContentFit::Contain;
        self.clear_external_playback();
    }

    /// Replace the current in-process source and keep the compatibility URI
    /// synchronized for code that does not yet understand authenticated
    /// headers.
    pub fn playback_track_intent(
        &self,
    ) -> Option<crate::contract::TrackPreferenceIntent> {
        self.video_opt
            .as_ref()
            .and_then(|video| video.track_intent())
            .or_else(|| {
                self.external_mpv_handle
                    .as_ref()
                    .and_then(|handle| handle.track_intent())
            })
            .or_else(|| {
                self.current_source
                    .as_ref()
                    .and_then(|source| source.track_intent().cloned())
            })
    }

    pub fn preserve_track_intent(&mut self) {
        if let Some(intent) = self.playback_track_intent() {
            if let Some(source) = self.current_source.take() {
                self.current_source =
                    Some(source.with_track_intent(Some(intent.clone())));
            }
            if let Some(id) = self.current_media_id {
                self.pending_track_intent = Some((id, intent));
            }
        }
    }

    pub fn set_playback_source(&mut self, mut source: PlaybackSource) {
        if let Some((id, intent)) = self.pending_track_intent.take() {
            if Some(id) == self.current_media_id {
                source = source.with_track_intent(Some(intent));
            }
        }
        self.current_url = Some(source.uri().clone());
        self.current_source = Some(source);
    }

    /// Set a URI-only source for unauthenticated compatibility paths.
    /// Credential-bearing HTTP streams must use [`Self::set_playback_source`]
    /// so authentication cannot be lost or reconstructed in the URI.
    pub fn set_playback_url(&mut self, url: url::Url) {
        self.set_playback_source(PlaybackSource::new(url));
    }

    pub fn playback_snapshot(&self) -> Option<&PlaybackSnapshot> {
        self.video_opt
            .as_ref()
            .map(PlaybackSession::snapshot)
            .or(self.external_mpv_snapshot.as_ref())
    }

    /// Channel seeking requires observed completion, in addition to seek support.
    pub fn channel_seek_supported(&self) -> bool {
        !self.channel_suspended
            && self.playback_snapshot().is_some_and(|snapshot| {
                snapshot.generation == self.playback_generation
                    && snapshot.capabilities.seek
                    && snapshot.capabilities.correlated_seek
            })
    }

    /// Ordinary playback retains its existing seek behavior.
    pub fn seek_controls_enabled(&self) -> bool {
        !matches!(self.playback_context, PlaybackContext::Channel(_))
            || self.channel_seek_supported()
    }

    /// Whether an in-process backend currently owns a presentation session.
    pub fn has_internal_session(&self) -> bool {
        self.video_opt.is_some()
    }

    /// Build the backend-owned presentation element without exposing its
    /// session handle to player views. Playback state still comes exclusively
    /// from `playback_snapshot`.
    #[cfg(feature = "ui")]
    pub fn playback_widget<'a>(
        &'a self,
        native_host_window: Option<iced::window::Id>,
    ) -> Option<
        iced::Element<
            'a,
            crate::PlayerMessage,
            iced::Theme,
            iced_wgpu::Renderer,
        >,
    > {
        self.video_opt.as_ref().map(|session| {
            // The first child establishes the overlay's bounds in both
            // player layouts. Small embedded videos may request only
            // their intrinsic size. Centre them without shrinking the
            // transport controls, pointer hit area or lineup panel.
            iced::widget::container(
                session.widget(self.content_fit, native_host_window),
            )
            .center(iced::Length::Fill)
            .into()
        })
    }

    /// Whether the selected snapshot belongs to the retained external process.
    pub fn is_external_playback(&self) -> bool {
        self.playback_snapshot().is_some_and(|snapshot| {
            snapshot.target.backend == BackendKind::ExternalMpv
        })
    }

    /// Whether external-mpv polling should remain active.
    pub fn external_playback_active(&self) -> bool {
        self.external_mpv_snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.target.backend == BackendKind::ExternalMpv
                && snapshot.state.is_active()
        })
    }

    /// Whether any backend-neutral playback lifecycle is currently active.
    pub fn has_active_playback(&self) -> bool {
        self.playback_snapshot()
            .is_some_and(PlaybackSnapshot::has_active_session)
    }

    /// Start the reduced external-player lifecycle after process creation.
    pub fn begin_external_playback(
        &mut self,
        generation: SessionGeneration,
        position: f64,
        duration: f64,
        fullscreen: bool,
    ) {
        let mut snapshot = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::EXTERNAL_MPV,
            PlaybackCapabilities {
                seek: true,
                fullscreen: true,
                native_window_fallback: true,
                ..PlaybackCapabilities::default()
            },
        );
        snapshot.state = PlaybackState::Loading;
        snapshot.position =
            valid_external_duration(position).unwrap_or(Duration::ZERO);
        snapshot.duration = valid_external_duration(duration)
            .filter(|duration| *duration > Duration::ZERO);
        snapshot.fullscreen = fullscreen;
        self.external_mpv_snapshot = Some(snapshot);
    }

    /// Mark the spawned process ready without exposing its native handle.
    pub fn mark_external_playback_started(&mut self) {
        if let Some(snapshot) = self.external_mpv_snapshot.as_mut()
            && snapshot.state == PlaybackState::Loading
        {
            snapshot.state = PlaybackState::Playing;
            snapshot.end_reason = None;
        }
    }

    /// Reduce one copied IPC observation into the external snapshot.
    pub fn update_external_playback_snapshot(
        &mut self,
        position: f64,
        duration: f64,
    ) {
        let Some(snapshot) = self.external_mpv_snapshot.as_mut() else {
            return;
        };
        if let Some(position) = valid_external_duration(position) {
            snapshot.position = position;
        }
        if let Some(duration) = valid_external_duration(duration)
            && duration > Duration::ZERO
        {
            snapshot.duration = Some(duration);
        }
        if snapshot.state.is_active() {
            snapshot.state = PlaybackState::Playing;
        }
    }

    /// Capture the final copied IPC state before dropping the process owner.
    pub fn finish_external_playback(
        &mut self,
        position: f64,
        duration: f64,
        fullscreen: bool,
        reason: EndReason,
    ) {
        self.update_external_playback_snapshot(position, duration);
        if let Some(snapshot) = self.external_mpv_snapshot.as_mut() {
            snapshot.state = PlaybackState::Ended;
            snapshot.end_reason = Some(reason);
            snapshot.fullscreen = fullscreen;
        }
    }

    /// Drop the external process owner and its reduced lifecycle together.
    pub fn clear_external_playback(&mut self) {
        self.external_mpv_handle = None;
        self.external_mpv_snapshot = None;
    }

    pub fn playback_diagnostics(&self) -> Option<PlaybackDiagnosticSnapshot> {
        self.video_opt
            .as_ref()
            .map(PlaybackSession::diagnostics)
            .or_else(|| {
                self.external_mpv_snapshot.as_ref().map(|snapshot| {
                    PlaybackDiagnosticSnapshot::from_snapshot(
                        snapshot,
                        BackendRequest::Exact(PlaybackTarget::EXTERNAL_MPV),
                    )
                })
            })
    }

    pub fn is_playing(&self) -> bool {
        self.playback_snapshot()
            .is_some_and(PlaybackSnapshot::is_playing)
    }

    pub fn menu_is_open(&self) -> bool {
        self.queue_open
            || self.show_settings
            || self.show_subtitle_menu
            || self.show_quality_menu
    }

    pub fn update_controls(&mut self, in_use: bool) {
        if in_use || !self.has_video() || self.menu_is_open() {
            self.controls = true;
            self.controls_time = Instant::now();
        } else if self.controls
            && self.controls_time.elapsed() > Duration::from_secs(3)
        {
            self.controls = false;
        }
    }

    pub fn has_video(&self) -> bool {
        self.video_opt
            .as_ref()
            .map(|v| v.has_video())
            .unwrap_or(false)
    }

    pub fn show_track_notification(&mut self, message: String) {
        self.track_notification = Some(TrackNotification {
            message,
            show_time: Instant::now(),
        });
    }

    pub fn update_track_notification(&mut self) {
        if let Some(notification) = &self.track_notification
            && notification.show_time.elapsed() > Duration::from_secs(2)
        {
            self.track_notification = None;
        }
    }

    /// Stop native/internal playback and release the video handle without resetting all state
    pub fn stop_native_playback(&mut self) {
        if let Some(mut video) = self.video_opt.take() {
            let _ = video.apply_command(PlaybackCommand::Stop);
            drop(video);
        }
        self.seeking = false;
        self.dragging = false;
        self.last_seek_position = None;
        self.pending_seek_position = None;
        self.last_seek_time = None;
    }
}

fn valid_external_duration(seconds: f64) -> Option<Duration> {
    (seconds.is_finite() && seconds >= 0.0)
        .then(|| Duration::try_from_secs_f64(seconds).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_does_not_reuse_session_generation() {
        let mut state = PlayerDomainState {
            playback_generation: SessionGeneration::new(42),
            native_presenter_attached_generation: Some(SessionGeneration::new(
                41,
            )),
            native_presenter_unavailable_generation: Some(
                SessionGeneration::new(41),
            ),
            current_source: Some(
                PlaybackSource::new(
                    "https://ferrex.example/api/v1/stream/media"
                        .parse()
                        .unwrap(),
                )
                .with_header("Authorization", "Bearer secret"),
            ),
            ..PlayerDomainState::default()
        };

        state.reset();

        assert_eq!(state.playback_generation, SessionGeneration::new(42));
        assert_eq!(state.backend_request, BackendRequest::Auto);
        assert_eq!(state.terminal_generation_handled, None);
        assert_eq!(state.native_presenter_attached_generation, None);
        assert_eq!(state.native_presenter_unavailable_generation, None);
        assert!(state.current_url.is_none());
        assert!(state.current_source.is_none());
    }

    #[test]
    fn reset_closes_player_menus() {
        let mut state = PlayerDomainState {
            queue_open: true,
            show_settings: true,
            show_subtitle_menu: true,
            show_quality_menu: true,
            ..PlayerDomainState::default()
        };

        state.reset();

        assert!(!state.menu_is_open());
    }

    #[test]
    fn external_process_lifecycle_reduces_into_the_neutral_snapshot() {
        let mut state = PlayerDomainState::default();
        let generation = SessionGeneration::new(9);

        state.begin_external_playback(
            generation,
            f64::NAN,
            f64::INFINITY,
            true,
        );
        let snapshot = state.playback_snapshot().expect("external snapshot");
        assert_eq!(snapshot.generation, generation);
        assert_eq!(snapshot.target, PlaybackTarget::EXTERNAL_MPV);
        assert_eq!(snapshot.state, PlaybackState::Loading);
        assert_eq!(snapshot.position, Duration::ZERO);
        assert_eq!(snapshot.duration, None);
        assert!(snapshot.fullscreen);
        assert!(state.external_playback_active());

        state.mark_external_playback_started();
        state.update_external_playback_snapshot(12.5, 100.0);
        let snapshot = state.playback_snapshot().expect("updated snapshot");
        assert_eq!(snapshot.state, PlaybackState::Playing);
        assert_eq!(snapshot.position, Duration::from_millis(12_500));
        assert_eq!(snapshot.duration, Some(Duration::from_secs(100)));
        assert!(state.is_external_playback());
        assert!(state.has_active_playback());

        state.finish_external_playback(42.0, 100.0, false, EndReason::Eof);
        let snapshot = state.playback_snapshot().expect("terminal snapshot");
        assert_eq!(snapshot.state, PlaybackState::Ended);
        assert_eq!(snapshot.end_reason, Some(EndReason::Eof));
        assert!(!state.external_playback_active());
        let diagnostics = state
            .playback_diagnostics()
            .expect("external playback remains diagnosable after exit");
        assert_eq!(diagnostics.selected_target, PlaybackTarget::EXTERNAL_MPV);
        assert_eq!(
            diagnostics.requested_backend,
            BackendRequest::Exact(PlaybackTarget::EXTERNAL_MPV)
        );
        assert_eq!(
            diagnostics.summary().selected_backend,
            "mpv (external process)"
        );

        state.clear_external_playback();
        assert!(state.playback_snapshot().is_none());
    }

    #[test]
    fn reset_clears_external_snapshot_ownership() {
        let mut state = PlayerDomainState::default();
        state.begin_external_playback(
            SessionGeneration::new(4),
            3.0,
            20.0,
            false,
        );

        state.reset();

        assert!(state.external_mpv_snapshot.is_none());
        assert!(state.external_mpv_handle.is_none());
        assert!(!state.is_external_playback());
    }

    #[test]
    fn debug_redacts_current_stream_access_token() {
        let state = PlayerDomainState {
            current_url: Some(
                "https://ferrex.example/api/v1/stream/file?access_token=raw-secret"
                    .parse()
                    .expect("valid url"),
            ),
            current_source: Some(
                PlaybackSource::new(
                    "https://ferrex.example/api/v1/stream/file"
                        .parse()
                        .unwrap(),
                )
                .with_header("Authorization", "Bearer header-secret"),
            ),
            ..PlayerDomainState::default()
        };

        let debug = format!("{state:?}");

        assert!(debug.contains("access_token=<redacted>"));
        assert!(debug.contains("Authorization"));
        assert!(!debug.contains("raw-secret"));
        assert!(!debug.contains("header-secret"));
    }
}
