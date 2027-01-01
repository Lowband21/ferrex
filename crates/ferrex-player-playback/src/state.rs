//! Playback state container for media, stream, controls, and track selection.
//!
//! The state intentionally separates runtime video handles from serializable-ish
//! UI/control flags so reducers and app shells can reason about playback without
//! coupling every caller to the concrete video backend.

use crate::{
    channel_mode::PlaybackContext,
    contract::{
        AudioTrack, BackendRequest, EventSequence, PlaybackCommand,
        PlaybackSnapshot, PlaybackSource, SessionGeneration, SubtitleTrack,
        TrackId,
    },
    diagnostics::{PlaybackDiagnosticSnapshot, redact_playback_url},
    film::OpenFilm,
    session::PlaybackSession,
};
use ferrex_client_core::playback::{FilmDetail, FilmScale, FilmSource};
use ferrex_core::player_prelude::{MediaFile, MediaID};
use iced_core::ContentFit;
use std::{
    fmt,
    time::{Duration, Instant},
};

#[cfg(feature = "mpv-vulkan-composited")]
use std::sync::Arc;

#[cfg(feature = "mpv-vulkan-composited")]
use crate::vulkan_compositor::MpvVulkanCompositorBroker;

pub use crate::film::{Offer, Refusal};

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

/// What plays without being a title of the library. Nobody's progress is
/// reported for it, and no other device can take it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Untitled {
    /// A server-owned live buffer or a recording still in progress.
    Broadcast(String),
    /// A catalog rendition with a library-qualified position writer.
    Catalog,
    /// A trailer, with the words that say so: "Dune (2021) · Trailer".
    Trailer(String),
    /// An EDL-bounded extra scene opened from details. No ordinary watch.
    ExtraScene(String),
}

/// Logical pixels the pointer must move from where it last counted to be user
/// activity. A resting mouse can still report a pixel or two of sensor jitter.
const POINTER_MOVE_THRESHOLD: f32 = 4.0;

/// How long the viewer sees by itself what the server makes of a film.
const NOTE_TIME: Duration = Duration::from_secs(6);

/// Mutable playback state owned by the playback domain.
pub struct PlayerDomainState {
    pub story: crate::story::Controls,
    pub cues: crate::cues::Controls,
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
    /// Source teardown can precede the final position delivery and its
    /// ResetAttempt. Do not admit the next queue item in that interval.
    pub(crate) awaiting_exit_reset: bool,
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
    pub untitled: Option<Untitled>,
    pub current_media: Option<MediaFile>,
    pub current_media_id: Option<MediaID>,
    /// Catalog presentation metadata scoped to the requested media identity.
    pub presentation_title: Option<(MediaID, String)>,
    /// URI mirror for stream selection without authentication material.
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
    /// Where the pointer was when it last counted as activity over the player.
    /// Pointer reports that stay near it, from a resting mouse or a window
    /// system reporting the pointer again, must not hold up the controls.
    pub last_pointer: Option<iced_core::Point>,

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
    /// Whether the episodes beside the current one are known.
    pub series_episodes: SeriesEpisodes,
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
    /// The last sentence from a snapshot that was shown. Snapshots keep it.
    pub last_notice: Option<(SessionGeneration, EventSequence)>,

    pub show_subtitle_menu: bool,

    /// The sources and the qualities of the film, over the time bar.
    pub show_quality_scale: bool,
    /// Other screens show the same at the same time, or a channel says what
    /// comes when. The app shell knows. Another cut would put them out of step.
    pub in_step: bool,
    /// A watch party says what opens here next. The app knows that before
    /// every message for the player.
    pub in_party: bool,
    /// What would play in place of a film that does not, and where the viewer
    /// was in that, in seconds.
    pub(crate) offer: Option<(Offer, f32)>,
    /// The title that opens next from a source which the viewer has picked, the
    /// file there, and where to begin.
    pub(crate) pending_pick: Option<(MediaID, String, f32)>,
    pub show_film_details: bool,
    /// What the server makes of the film, and since when it plays so.
    pub(crate) film_note: Option<(String, Instant)>,

    pub last_seek_time: Option<Instant>,
    pub pending_seek_position: Option<f64>,

    pub last_valid_position: f64,
    pub last_valid_duration: f64,

    pub is_hdr_content: bool,
    pub is_loading_video: bool, // Flag to prevent duplicate video loading
    pub source_duration: Option<f64>, // Original source video duration (never changes)

    /// Snapshot fixture for reducer and UI tests without a native session.
    #[cfg(any(test, feature = "test-support"))]
    pub test_snapshot: Option<PlaybackSnapshot>,
}

/// What the host holds of the series that the current episode belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SeriesEpisodes {
    /// All of them, or the title belongs to no series.
    #[default]
    Known,
    Loading,
    Failed,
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
            .field("show_quality_scale", &self.show_quality_scale)
            .field("show_film_details", &self.show_film_details)
            .field("film_note", &self.film_note)
            .field("last_seek_time", &self.last_seek_time)
            .field("pending_seek_position", &self.pending_seek_position)
            .field("last_valid_position", &self.last_valid_position)
            .field("last_valid_duration", &self.last_valid_duration)
            .field("is_hdr_content", &self.is_hdr_content)
            .field("is_loading_video", &self.is_loading_video)
            .field("source_duration", &self.source_duration)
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
            story: Default::default(),
            cues: Default::default(),
            playback_attempt: 0,
            last_finished_attempt: None,
            awaiting_exit_reset: false,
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
            untitled: None,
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
            last_pointer: None,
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
            series_episodes: SeriesEpisodes::Known,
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
            last_notice: None,
            show_subtitle_menu: false,
            show_quality_scale: false,
            in_step: false,
            in_party: false,
            offer: None,
            pending_pick: None,
            show_film_details: false,
            film_note: None,
            last_seek_time: None,
            pending_seek_position: None,
            last_valid_position: 0.0,
            last_valid_duration: 0.0,
            is_hdr_content: false,
            is_loading_video: false,
            source_duration: None,
            #[cfg(any(test, feature = "test-support"))]
            test_snapshot: None,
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

    /// A transferred player cannot be parked for a Story replay before
    /// the receiving installation has acknowledged its start.
    pub fn companion_start_pending(&self) -> bool {
        self.companion_start_unconfirmed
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

    /// A paused transport can still have an outstanding seek. Both
    /// progress and Story wait for the same correlated position.
    pub fn ordinary_seek_confirmed(&self, snapshot: &PlaybackSnapshot) -> bool {
        use crate::contract::FilmReload;
        let replacement = match snapshot.film_reload {
            Some(FilmReload::Pending(_)) => return false,
            Some(FilmReload::Confirmed(start)) => Some(start),
            None => None,
        };
        let position_sequence = snapshot.last_position_sequence;
        self.channel_seek_after.is_none_or(|after| {
            position_sequence.is_some_and(|position| position > after)
                && (!snapshot.capabilities.correlated_seek
                    || replacement.is_some_and(|start| start > after)
                    || snapshot.last_seek_completion_sequence.is_some_and(
                        |completed| {
                            completed > after
                                && position_sequence.is_some_and(|position| {
                                    position >= completed
                                })
                        },
                    ))
        })
    }

    /// Invalidate older network/terminal deliveries before a replacement starts.
    pub fn begin_playback_attempt(&mut self) -> Option<u64> {
        self.story = Default::default();
        self.cues = Default::default();
        self.offer = None;
        self.companion_start_unconfirmed = false;
        self.companion_eof_frame = None;
        self.invalidate_companion_execution();
        self.pending_source_attempt = None;
        self.last_finished_attempt = None;
        self.awaiting_exit_reset = false;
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

    /// The local decoder has closed, but its final position and reset
    /// still have to be processed before another session can start.
    pub fn awaiting_exit_reset(&self) -> bool {
        self.awaiting_exit_reset
    }

    /// Whether this output can start a new session without waiting for
    /// a pending start or the previous player's final reset.
    pub fn idle(&self) -> bool {
        !self.awaiting_exit_reset
            && self.current_source.is_none()
            && self.pending_source_attempt.is_none()
            && self.pending_identified_playback.is_none()
            && self.pending_channel_ticket.is_none()
            && !self.channel_suspended
            && !self.ordinary_recovery_pending
            && !self.is_resolving_stream_url
            && !self.is_loading_video
            && self.video_opt.is_none()
    }

    pub(crate) fn named_title(&self) -> Option<&str> {
        if let Some(
            Untitled::Trailer(words)
            | Untitled::ExtraScene(words)
            | Untitled::Broadcast(words),
        ) = &self.untitled
        {
            return Some(words);
        }
        self.presentation_title
            .as_ref()
            .filter(|(id, _)| Some(*id) == self.current_media_id)
            .map(|(_, title)| title.as_str())
            .or_else(|| {
                self.current_source
                    .as_ref()
                    .and_then(|source| source.title())
            })
    }

    pub fn display_title(&self) -> Option<&str> {
        self.named_title().or_else(|| {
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
        self.untitled = None;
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
        self.pending_pick = None;
        self.last_valid_position = 0.0;
        self.last_valid_duration = 0.0;
        self.buffered_percentage = 0.0; // Start with no buffer
        self.dragging = false;
        self.last_seek_position = None;
        self.last_mouse_y = None;
        self.last_pointer = None;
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
        self.show_quality_scale = false;
        self.show_film_details = false;
        self.film_note = None;
        self.is_hdr_content = false;
        self.is_loading_video = false;
        self.source_duration = None;
        self.content_fit = ContentFit::Contain;
        #[cfg(any(test, feature = "test-support"))]
        {
            self.test_snapshot = None;
        }
    }

    /// Preserve local track choices across a retry of the same source.
    pub fn playback_track_intent(
        &self,
    ) -> Option<crate::contract::TrackPreferenceIntent> {
        self.video_opt
            .as_ref()
            .and_then(|video| video.track_intent())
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
        // The library may have finished loading before the ticket.
        // A new order also matters when the current item has not changed.
        let previous = self
            .current_source
            .as_ref()
            .and_then(|s| s.episode_sequence());
        if source.episode_sequence() != previous
            && matches!(
                self.playback_context,
                crate::channel_mode::PlaybackContext::Ordinary
            )
        {
            self.queue = None;
            self.queue_items.clear();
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
        // A private replay normally exposes its parked parent. After an
        // abandoned opening there may be no parent, and no public clock.
        let live = self
            .video_opt
            .as_ref()
            .map(PlaybackSession::snapshot)
            .filter(|s| s.generation.get() <= i64::MAX as u64);
        #[cfg(any(test, feature = "test-support"))]
        let live = live.or(self.test_snapshot.as_ref());
        live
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
            iced::widget::container(session.widget(native_host_window))
                .center(iced::Length::Fill)
                .into()
        })
    }

    /// Whether any backend-neutral playback lifecycle is currently active.
    pub fn has_active_playback(&self) -> bool {
        self.playback_snapshot()
            .is_some_and(PlaybackSnapshot::has_active_session)
    }

    pub fn playback_diagnostics(&self) -> Option<PlaybackDiagnosticSnapshot> {
        self.video_opt.as_ref().map(PlaybackSession::diagnostics)
    }

    pub fn is_playing(&self) -> bool {
        self.playback_snapshot()
            .is_some_and(PlaybackSnapshot::is_playing)
    }

    pub fn menu_is_open(&self) -> bool {
        self.story.open
            || self.queue_open
            || self.show_settings
            || self.show_subtitle_menu
            || self.show_quality_scale
            || self.show_film_details
    }

    /// The current direct-play plan, including a change of quality.
    pub fn original_session(&self) -> Option<uuid::Uuid> {
        self.film()?.original_session()
    }

    pub(crate) fn film(&self) -> Option<&OpenFilm> {
        self.current_source.as_ref()?.film()
    }

    /// The qualities of the film, if there are any to choose from.
    pub fn quality_scale(&self) -> Option<FilmScale> {
        self.film()?.scale()
    }

    /// Everything that can play the title, if there is a choice.
    pub fn sources(&self) -> Vec<FilmSource> {
        let film = self.film().filter(|_| !self.in_step);
        film.map(OpenFilm::sources).unwrap_or_default()
    }

    /// Has the film on the screen know whether others watch along, or can. All
    /// of them have to see the same cut.
    pub fn watch_together(&mut self, together: bool) {
        let film = self.film();
        if film.is_some_and(|film| film.watch_together(together))
            && let Some(video) = &mut self.video_opt
            && let Err(error) = video.watch_together()
        {
            log::warn!("Could not ask for the cut that others see: {error}");
        }
    }

    /// What there is to choose from about the film, if anything.
    pub fn film_choice(&self) -> Option<&'static str> {
        match (self.sources().is_empty(), self.quality_scale()) {
            (true, None) => None,
            (true, Some(_)) => Some("Quality"),
            (false, None) => Some("Source"),
            (false, Some(_)) => Some("Quality and source"),
        }
    }

    /// Whether the viewer looks at that.
    pub(crate) fn chooses_film(&self) -> bool {
        self.show_quality_scale && self.film_choice().is_some()
    }

    /// What would play in place of a film that does not, if they agree.
    pub fn offer(&self) -> Option<&Offer> {
        let offer = self.offer.as_ref().filter(|_| !self.in_step)?;
        Some(&offer.0)
    }

    /// Whether the title plays from the file that it goes by. What is known
    /// about the times in that one says nothing about another.
    pub fn plays_own_file(&self) -> bool {
        self.film().is_none_or(OpenFilm::plays_own_file)
    }

    /// Whether what plays is known to be HDR. The library only knows that
    /// about the title's own file.
    pub(crate) fn is_hdr(&self) -> bool {
        self.is_hdr_content && self.plays_own_file()
    }

    /// All there is to know about how the film plays.
    pub fn film_details(&self) -> Vec<FilmDetail> {
        self.film().map(OpenFilm::details).unwrap_or_default()
    }

    pub fn has_film_details(&self) -> bool {
        !self.film_details().is_empty()
    }

    /// A few words about a film that the server converts.
    pub fn film_note(&self) -> Option<&str> {
        self.film_note.as_ref().map(|(note, _)| note.as_str())
    }

    /// The same while it is news.
    pub fn new_film_note(&self) -> Option<&str> {
        let new = |one: &&(String, Instant)| one.1.elapsed() < NOTE_TIME;
        let note = self.film_note.as_ref().filter(new)?;
        Some(&note.0)
    }

    pub(crate) fn follow_film_note(&mut self) {
        let note = self.film().and_then(OpenFilm::note);
        if self.film_note() != note.as_deref() {
            self.film_note = note.map(|note| (note, Instant::now()));
        }
    }

    /// A pointer report over the player. Returns whether the pointer moved
    /// far enough from where it last counted to be user activity.
    pub fn pointer_moved(&mut self, at: iced_core::Point) -> bool {
        let distance = self.last_pointer.map(|last| last.distance(at));
        let moved = distance.is_none_or(|d| d >= POINTER_MOVE_THRESHOLD);
        log::debug!(
            "FERREX_CONTROLS event=pointer x={:.1} y={:.1} distance={:?} counted={moved} controls={}",
            at.x,
            at.y,
            distance,
            self.controls
        );
        if moved {
            if !self.controls {
                log::info!(
                    "FERREX_CONTROLS event=shown reason=pointer distance={:?}",
                    distance
                );
            }
            self.last_pointer = Some(at);
        }
        moved
    }

    pub fn update_controls(&mut self, in_use: bool) {
        if in_use || !self.has_video() || self.menu_is_open() {
            self.controls = true;
            self.controls_time = Instant::now();
        } else {
            self.hide_idle_controls();
        }
    }

    pub(crate) fn hide_idle_controls(&mut self) {
        if self.controls
            && self.controls_time.elapsed() > Duration::from_secs(3)
        {
            self.hide_controls();
        }
    }

    pub(crate) fn hide_controls(&mut self) {
        if !self.dragging && !self.menu_is_open() {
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
        if let Some(notification) = &self.track_notification {
            // Long enough to be read.
            let letters = notification.message.chars().count() as f64;
            let time = Duration::from_secs_f64((letters / 16.0).max(2.0));
            if notification.show_time.elapsed() > time {
                self.track_notification = None;
            }
        }
    }

    /// Stop embedded playback and release the session without resetting navigation.
    pub fn stop_native_playback(&mut self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            self.test_snapshot = None;
        }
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

#[cfg(test)]
mod tests {
    #[test]
    fn story_waits_for_the_receiving_installation() {
        let mut state = PlayerDomainState {
            companion_start_unconfirmed: true,
            ..Default::default()
        };
        assert!(state.companion_start_pending());
        let _ = state.begin_playback_attempt();
        assert!(!state.companion_start_pending());
    }

    #[test]
    fn only_a_real_pointer_move_counts_as_activity() {
        use iced_core::Point;

        let mut state = PlayerDomainState::default();
        assert!(state.pointer_moved(Point::new(400.0, 300.0)));
        // A resting mouse's reports near the same place do not count.
        assert!(!state.pointer_moved(Point::new(400.0, 300.0)));
        assert!(!state.pointer_moved(Point::new(401.5, 299.0)));
        assert!(!state.pointer_moved(Point::new(402.0, 302.0)));
        // A deliberate move does, and becomes the new resting place.
        assert!(state.pointer_moved(Point::new(420.0, 300.0)));
        assert!(!state.pointer_moved(Point::new(421.0, 301.0)));
    }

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
            show_quality_scale: true,
            show_film_details: true,
            ..PlayerDomainState::default()
        };

        state.reset();

        assert!(!state.menu_is_open());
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
