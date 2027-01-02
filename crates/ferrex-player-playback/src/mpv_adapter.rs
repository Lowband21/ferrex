//! In-process libmpv control, track selection and event delivery. Production
//! loads use the Ferrex GPU host or an explicitly enabled integrated presenter.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    sync::mpsc,
    time::Duration,
};

use std::sync::Arc;
use std::sync::Mutex;

use crate::companion_receiver::{
    ReceiverRejection,
    pause_probe::{PauseProbe, ProbeStep},
};
#[cfg(feature = "mpv-vulkan-composited")]
use ferrex_player_mpv::render::{MpvVulkanOutputMode, MpvVulkanOutputProfile};
use ferrex_player_mpv::{
    MpvAsyncReply, MpvCompatibilityReport, MpvConfigPolicy, MpvEndFileReason,
    MpvEvent, MpvFormat, MpvFunctionTable, MpvLogLevel, MpvMessageLevel,
    MpvNode, MpvPropertyChange, MpvRequestId, MpvSessionConfig, MpvWorker,
    MpvWorkerConfig,
};
use zeroize::Zeroizing;
#[cfg(not(test))]
mod companion_controls;
#[cfg(test)]
pub(crate) mod companion_controls;
mod companion_start;
mod cut_frame;
mod film;
mod gapless;
mod meter;
mod music_gain;
#[cfg(feature = "mpv")]
pub(crate) mod silent_preparation;
mod stereo_analysis;

#[cfg(all(
    test,
    feature = "mpv",
    feature = "test-support",
    target_os = "linux"
))]
mod audio_only_tests;
#[cfg(all(
    test,
    feature = "mpv",
    feature = "test-support",
    target_os = "linux"
))]
mod film_sound_tests;

#[cfg(feature = "mpv-vulkan-composited")]
use crate::vulkan_compositor::{
    MpvVulkanCompositorBroker, MpvVulkanSdrFallbackReason,
    MpvVulkanSessionLease, MpvVulkanSurfaceColorProfile,
};
use crate::{
    contract::{
        AudioTrack, BackendKind, BackendRequest, BufferState, Chapter,
        ChapterId, Edition, EditionId, EndReason, EventSequence,
        PlaybackCapabilities, PlaybackCommand, PlaybackError,
        PlaybackErrorKind, PlaybackEvent, PlaybackEventEnvelope,
        PlaybackEventSignal, PlaybackFilePath, PlaybackScreenshotMode,
        PlaybackSnapshot, PlaybackSource, PlaybackState, PlaybackTarget,
        SessionGeneration, SubtitleKind, SubtitleTrack, TrackCatalog, TrackId,
        VideoParameters, VideoProfileName, reduce_event,
    },
    diagnostics::{
        MpvClientApiDiagnostics, MpvConfigurationDiagnostics,
        MpvConfigurationPolicy, MpvLogVerbosity, PlaybackDiagnosticSnapshot,
        redact_playback_url,
    },
};

/// Without these FFmpeg leaves out every part of a stream that does not arrive
/// at once, and so runs to the end of the film when the network goes away. It
/// tries again after a pause that doubles each time.
const PATIENT_HTTP: &str = "reconnect=1,reconnect_streamed=1,\
    reconnect_on_network_error=1,reconnect_on_http_error=5xx,\
    reconnect_delay_max=600,reconnect_delay_total_max=4000";
/// Seconds of a film that mpv loads before it plays on once it has run out.
/// With less, a slow connection has it stop every other second.
const RESERVE: &str = "5";
/// The pieces of a stream begin half a second early for FFmpeg. mpv has to look
/// for a place that much earlier as well, or it may find the piece after it.
/// The difference is for sound that is decoded before the film begins.
const STREAM_LEAD: &str = "0.4";
/// FFmpeg would ask for the next piece of a stream together with each one, and
/// not go on until the server has begun to make that. It would also read the
/// first second of the film to find out how often pictures come, but each of
/// them says when it is due.
const WITHOUT_DELAY: &str = "http_multiple=0,fpsprobesize=0";

/// `MPV_ERROR_AO_INIT_FAILED`, which ends a file that has no picture.
const NO_AUDIO_OUTPUT: i64 = -14;
/// `MPV_ERROR_NOTHING_TO_PLAY`
const NOTHING_TO_PLAY: i64 = -16;

#[cfg(not(ferrex_webos))]
const MPV_CONFIG_POLICY_ENV: &str = "FERREX_MPV_CONFIG_POLICY";
const MPV_LOG_LEVEL_ENV: &str = "FERREX_MPV_LOG_LEVEL";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MpvLoggingPolicy {
    initial: MpvLogLevel,
    steady: MpvLogLevel,
    startup_verbose_capture: bool,
}

impl Default for MpvLoggingPolicy {
    fn default() -> Self {
        Self {
            initial: MpvLogLevel::Verbose,
            steady: MpvLogLevel::Info,
            startup_verbose_capture: true,
        }
    }
}

impl MpvLoggingPolicy {
    const fn fixed(level: MpvLogLevel) -> Self {
        Self {
            initial: level,
            steady: level,
            startup_verbose_capture: false,
        }
    }
}

const OBSERVED_PROPERTIES: &[(&str, MpvFormat)] = &[
    ("pause", MpvFormat::Flag),
    ("time-pos", MpvFormat::Double),
    ("duration", MpvFormat::Double),
    ("paused-for-cache", MpvFormat::Flag),
    ("cache-buffering-state", MpvFormat::Double),
    ("demuxer-cache-duration", MpvFormat::Double),
    ("demuxer-cache-state", MpvFormat::Node),
    ("core-idle", MpvFormat::Flag),
    ("seeking", MpvFormat::Flag),
    ("eof-reached", MpvFormat::Flag),
    ("idle-active", MpvFormat::Flag),
    ("track-list", MpvFormat::Node),
    ("audio-device", MpvFormat::String),
    ("current-ao", MpvFormat::String),
    ("audio-spdif", MpvFormat::Node),
    ("decoder-list", MpvFormat::Node),
    ("chapter-list", MpvFormat::Node),
    ("chapter", MpvFormat::Int64),
    ("edition-list", MpvFormat::Node),
    ("edition", MpvFormat::Int64),
    ("video-params", MpvFormat::Node),
    ("video-out-params", MpvFormat::Node),
    ("vo-configured", MpvFormat::Flag),
    ("current-vo", MpvFormat::String),
    ("current-gpu-context", MpvFormat::String),
    ("hwdec-current", MpvFormat::String),
    ("hwdec-interop", MpvFormat::String),
    ("frame-drop-count", MpvFormat::Int64),
    ("decoder-frame-drop-count", MpvFormat::Int64),
    ("mistimed-frame-count", MpvFormat::Int64),
    ("vo-delayed-frame-count", MpvFormat::Int64),
    ("avsync", MpvFormat::Double),
    ("mpv-version", MpvFormat::String),
    ("ffmpeg-version", MpvFormat::String),
    ("volume", MpvFormat::Double),
    ("mute", MpvFormat::Flag),
    ("speed", MpvFormat::Double),
    ("fullscreen", MpvFormat::Flag),
    ("glsl-shaders", MpvFormat::Node),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingAction {
    AppendRecording(uuid::Uuid),
    Load,
    Stop,
    Seek,
    SeekPosition(MpvRequestId),
    PositionSample {
        sent: std::time::Instant,
        sound: bool,
    },
    Spectrum,
    StereoAnalysis,
    Control(&'static str),
    CompanionPause,
    CompanionControl,
    CompanionStart,
    FilmSubtitles,
}

/// The speed that somebody chose, and the little on top of it that keeps
/// screens in one room in step.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tempo {
    speed: f64,
    pace_ppm: i32,
    /// Whether mpv keeps the pitch at another speed, as it does by itself.
    stretches: bool,
}

impl Default for Tempo {
    fn default() -> Self {
        Self {
            speed: 1.0,
            pace_ppm: 0,
            stretches: true,
        }
    }
}

impl Tempo {
    fn native(self) -> f64 {
        self.speed * (1.0 + f64::from(self.pace_ppm) / 1e6)
    }

    /// The speed to show, when mpv says at which one it plays.
    fn chosen(self, native: f64) -> f64 {
        if (native / self.speed - 1.0).abs() < 0.0015 {
            self.speed
        } else {
            native
        }
    }
}

/// Physical seeks are serialized through restart and a correlated position
/// query, not merely through mpv's command-accepted reply. The queued intent
/// supersedes confirmation of the active seek immediately.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SeekTarget {
    Absolute(Duration),
    Relative(f64),
}

#[derive(Debug, Default)]
struct AbsoluteSeekCoalescer {
    active: Option<MpvRequestId>,
    queued: Option<SeekTarget>,
    accepted: bool,
    saw_seek: bool,
    restarted: bool,
    query: Option<MpvRequestId>,
}

impl AbsoluteSeekCoalescer {
    fn enqueue(
        &mut self,
        target: SeekTarget,
    ) -> Result<Option<SeekTarget>, PlaybackError> {
        if self.active.is_none() {
            return Ok(Some(target));
        }
        self.queued = Some(match (self.queued, target) {
            (Some(SeekTarget::Absolute(base)), SeekTarget::Relative(delta)) => {
                let seconds = (base.as_secs_f64() + delta).max(0.0);
                SeekTarget::Absolute(
                    duration_from_seconds(seconds).ok_or_else(|| {
                        mpv_error(
                            PlaybackErrorKind::Command,
                            "queued seek exceeds duration range",
                            false,
                        )
                    })?,
                )
            }
            (Some(SeekTarget::Relative(base)), SeekTarget::Relative(delta)) => {
                let sum = base + delta;
                if !sum.is_finite() {
                    return Err(mpv_error(
                        PlaybackErrorKind::Command,
                        "queued relative seek must be finite",
                        false,
                    ));
                }
                SeekTarget::Relative(sum)
            }
            (_, latest) => latest,
        });
        Ok(None)
    }

    fn submitted(&mut self, id: MpvRequestId) {
        debug_assert!(self.active.is_none());
        self.active = Some(id);
        self.accepted = false;
        self.saw_seek = false;
        self.restarted = false;
        self.query = None;
    }

    fn accepted(&mut self, id: MpvRequestId) {
        if self.active == Some(id) {
            self.accepted = true;
        }
    }

    fn observe(&mut self, event: &MpvEvent) {
        if self.active.is_none() || self.query.is_some() {
            return;
        }
        match event {
            MpvEvent::Seek => {
                self.saw_seek = true;
                self.restarted = false;
            }
            MpvEvent::PlaybackRestart if self.saw_seek => self.restarted = true,
            _ => {}
        }
    }

    fn ready_to_query(&self) -> Option<MpvRequestId> {
        self.active.filter(|_| {
            self.accepted
                && self.saw_seek
                && self.restarted
                && self.query.is_none()
        })
    }

    fn confirms(&self, seek: MpvRequestId, query: MpvRequestId) -> bool {
        self.active == Some(seek)
            && self.query == Some(query)
            && self.queued.is_none()
            && self.accepted
            && self.saw_seek
            && self.restarted
    }

    fn confirmed_position(
        &self,
        seek: MpvRequestId,
        reply: &MpvAsyncReply,
    ) -> Option<Duration> {
        if !self.confirms(seek, reply.id) || reply.cancellation_requested {
            return None;
        }
        reply
            .result
            .as_ref()
            .ok()
            .and_then(|node| node_nonnegative_f64(node.as_ref()))
            .and_then(duration_from_seconds)
    }

    fn completed(&mut self, id: MpvRequestId) -> Option<SeekTarget> {
        if self.active != Some(id) {
            return None;
        }
        let queued = self.queued.take();
        self.clear();
        queued
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Native-window libmpv provider adapted to the Ferrex playback contract.
pub(crate) struct MpvPlaybackAdapter {
    automatic_tracks: crate::automatic_tracks::AutomaticTracks,
    audio_output: crate::audio_output::AudioOutputMonitor,
    audio_device: Option<String>,
    audio_driver: Option<String>,
    audio_passthrough: bool,
    tempo: Tempo,
    audio_decoders: Option<HashSet<String>>,
    automatic_release_pause: Option<bool>,
    automatic_file_loaded: Option<std::time::Instant>,
    playing: Option<film::Playing>,
    /// Has the owner poll again, as mpv's own events do.
    wake: mpsc::SyncSender<()>,
    background_teardown: bool,
    worker: Option<MpvWorker>,
    companion_worker_join:
        Option<crate::companion_receiver::worker_join::WorkerJoinObserver>,
    #[cfg(feature = "mpv-vulkan-composited")]
    compositor_lease: Option<MpvVulkanSessionLease>,
    #[cfg(feature = "mpv-vulkan-composited")]
    compositor_color_generation: Option<u64>,
    snapshot: PlaybackSnapshot,
    next_sequence: EventSequence,
    pending: HashMap<MpvRequestId, PendingAction>,
    cut: cut_frame::CutFrames,
    gapless: gapless::Handoff,
    meter: Option<meter::Meter>,
    gain: music_gain::SessionGain,
    stereo: stereo_analysis::StereoAnalysis,
    companion_outstanding: HashSet<MpvRequestId>,
    companion_seek_requests: HashSet<MpvRequestId>,
    companion_retired_requests: HashSet<MpvRequestId>,
    companion_drain_failure:
        Option<crate::companion_receiver::ExecutorDrainFailure>,
    absolute_seeks: AbsoluteSeekCoalescer,
    companion_pause: Option<PauseProbe>,
    backend_control_revision: Option<u64>,
    companion_control: Option<companion_controls::ControlProbe>,
    companion_control_action: Option<crate::companion_receiver::NativeAction>,
    companion_control_result: Option<(
        uuid::Uuid,
        Result<crate::companion_receiver::EngineControlWitness, ()>,
    )>,
    companion_start: Option<companion_start::StartProbe>,
    companion_start_result: Option<(
        uuid::Uuid,
        Result<
            crate::companion_receiver::selected_start::EngineStartedWitness,
            (),
        >,
    )>,
    companion_pause_expected: Option<bool>,
    companion_pause_result: Option<(
        uuid::Uuid,
        Result<crate::companion_receiver::EngineControlWitness, ()>,
    )>,
    mapper: MpvEventMapper,
    redactor: MpvSourceRedactor,
    compatibility: MpvCompatibilityReport,
    config_policy: MpvConfigPolicy,
    logging_policy: MpvLoggingPolicy,
    osc_enabled: bool,
    input_default_bindings_enabled: bool,
    input_vo_keyboard_enabled: bool,
    event_signal: PlaybackEventSignal,
    startup_diagnostics_active: bool,
    #[cfg(ferrex_webos)]
    pub(crate) output: Option<Arc<ferrex_player_mpv::webos::Output>>,
    #[cfg(ferrex_webos)]
    reported_tv_error: bool,
}

impl std::fmt::Debug for MpvPlaybackAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MpvPlaybackAdapter")
            .field("snapshot", &self.snapshot)
            .field("compatibility", &self.compatibility)
            .field("config_policy", &self.config_policy)
            .field("logging_policy", &self.logging_policy)
            .field("osc_enabled", &self.osc_enabled)
            .field(
                "input_bindings_enabled",
                &(self.input_default_bindings_enabled
                    && self.input_vo_keyboard_enabled),
            )
            .field("mpv_version", &self.mapper.mpv_version)
            .field("ffmpeg_version", &self.mapper.ffmpeg_version)
            .field("current_vo", &self.mapper.current_vo)
            .field("current_gpu_context", &self.mapper.current_gpu_context)
            .field("vo_configured", &self.mapper.vo_configured)
            .field(
                "native_window_id_observed",
                &self.mapper.native_window_id.is_some(),
            )
            .field("core_idle", &self.mapper.core_idle)
            .field(
                "startup_diagnostics_active",
                &self.startup_diagnostics_active,
            )
            .field("pending_requests", &self.pending.len())
            .field("absolute_seeks", &self.absolute_seeks)
            .finish_non_exhaustive()
    }
}

fn linked_mpv_functions() -> Result<MpvFunctionTable, PlaybackError> {
    #[cfg(feature = "mpv")]
    {
        Ok(MpvFunctionTable::linked())
    }
    #[cfg(not(feature = "mpv"))]
    {
        Err(crate::contract::embedded_playback_unavailable(
            "This build does not include libmpv.",
        ))
    }
}

/// Whether the libmpv of this build can be used at all. Opens nothing.
pub(crate) fn library_availability() -> Result<(), PlaybackError> {
    compatible_mpv_functions().map(|_| ())
}

fn compatible_mpv_functions()
-> Result<(MpvFunctionTable, MpvCompatibilityReport), PlaybackError> {
    let functions = linked_mpv_functions()?;
    let compatibility = functions.compatibility_report();
    if !compatibility.compatible {
        return Err(mpv_error(
            PlaybackErrorKind::BackendUnavailable,
            format!(
                "incompatible libmpv client API {}; Ferrex requires {}",
                compatibility.runtime, compatibility.minimum
            ),
            true,
        ));
    }
    Ok((functions, compatibility))
}

/// What an audio-only session plays of a source. Without a known mono or stereo
/// layout the spectrum is a video that FFmpeg draws, and there is no video here.
/// All channels then reach the output as they are, with no analysis.
fn without_picture(
    target: PlaybackTarget,
    source: &PlaybackSource,
) -> std::borrow::Cow<'_, PlaybackSource> {
    use std::borrow::Cow;
    if target.is_audio_only()
        && source.spectrum.is_some()
        && meter::layout(source).is_none()
    {
        let mut source = source.clone();
        source.spectrum = None;
        return Cow::Owned(source);
    }
    Cow::Borrowed(source)
}

impl MpvPlaybackAdapter {
    #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
    pub(crate) fn probe_driver(&self) -> Option<&'static str> {
        // Never print a device name, path or address.
        match self.audio_driver.as_deref()? {
            "null" => Some("null"),
            "pipewire" => Some("pipewire"),
            "pulse" => Some("pulse"),
            "alsa" => Some("alsa"),
            "jack" => Some("jack"),
            "sndio" => Some("sndio"),
            "oss" => Some("oss"),
            _ => None,
        }
    }

    pub(crate) fn track_intent(
        &self,
    ) -> Option<crate::contract::TrackPreferenceIntent> {
        self.automatic_tracks.intent()
    }

    pub(crate) fn observe_companion_worker_join(
        &mut self,
        observer: crate::companion_receiver::worker_join::WorkerJoinObserver,
    ) {
        if self.worker.is_some() && self.companion_worker_join.is_none() {
            self.companion_worker_join = Some(observer);
        }
    }
    /// Start one serialized libmpv owner and submit a per-file native-window
    /// load. Source credentials stay in process memory and are redacted before
    /// any copied mpv log reaches the application logger.
    #[cfg(test)]
    pub(crate) fn open(
        source: &PlaybackSource,
        start: Duration,
        generation: SessionGeneration,
    ) -> Result<Self, PlaybackError> {
        Self::open_for_target(
            source,
            start,
            generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
        )
    }

    /// Open mpv for an explicit presentation target. Integrated presenters
    /// keep OSC and VO input disabled so Iced remains the sole controls/input
    /// owner. Only the standalone test probe uses mpv's controls.
    #[cfg_attr(feature = "mpv-vulkan-composited", allow(dead_code))]
    pub(crate) fn open_for_target(
        source: &PlaybackSource,
        start: Duration,
        generation: SessionGeneration,
        target: PlaybackTarget,
    ) -> Result<Self, PlaybackError> {
        #[cfg(feature = "mpv-vulkan-composited")]
        {
            return Self::open_for_target_with_compositor(
                source, start, generation, target, None,
            );
        }

        #[cfg(not(feature = "mpv-vulkan-composited"))]
        Self::open_for_target_impl(Some(source), start, generation, target)
    }

    /// Open mpv with an explicit app-owned Vulkan compositor rendezvous.
    #[cfg(feature = "mpv-vulkan-composited")]
    pub(crate) fn open_for_target_with_compositor(
        source: &PlaybackSource,
        start: Duration,
        generation: SessionGeneration,
        target: PlaybackTarget,
        compositor: Option<Arc<MpvVulkanCompositorBroker>>,
    ) -> Result<Self, PlaybackError> {
        Self::open_for_target_impl(
            Some(source),
            start,
            generation,
            target,
            compositor,
        )
    }

    /// Allocate the real serialized worker without submitting a media load.
    /// The selected-start owner supplies the first source only after a fresh
    /// original authorization response; no sentinel URI reaches libmpv.
    pub(crate) fn open_empty_for_target(
        generation: SessionGeneration,
        target: PlaybackTarget,
        #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
            Arc<MpvVulkanCompositorBroker>,
        >,
    ) -> Result<Self, PlaybackError> {
        let mut adapter = Self::open_for_target_impl(
            None,
            Duration::ZERO,
            generation,
            target,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor,
        )?;
        adapter.background_teardown = true;
        Ok(adapter)
    }

    fn open_for_target_impl(
        source: Option<&PlaybackSource>,
        start: Duration,
        generation: SessionGeneration,
        target: PlaybackTarget,
        #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
            Arc<MpvVulkanCompositorBroker>,
        >,
    ) -> Result<Self, PlaybackError> {
        // A receiver without a source yet may be given a video.
        if target.is_audio_only()
            && !(cfg!(target_os = "linux")
                && source.is_some_and(PlaybackSource::audio_only))
        {
            return Err(crate::contract::embedded_playback_unavailable(
                "Playback without a picture is only for sound on Linux.",
            ));
        }
        #[cfg(not(any(test, feature = "test-support")))]
        if !target.is_audio_only()
            && Some(target) != crate::contract::default_in_process_mpv_target()
        {
            return Err(crate::contract::embedded_playback_unavailable(
                "The requested presentation mode is unavailable.",
            ));
        }
        // Empty companion runtimes bypass the UI opener. Enforce the same
        // host requirement here, before starting a worker or choosing a VO.
        if target.is_mpv_vulkan_composited()
            && !cfg!(feature = "mpv-vulkan-composited")
        {
            return Err(crate::contract::embedded_playback_unavailable(
                "This build lacks the embedded Vulkan renderer.",
            ));
        }
        let (functions, compatibility) = compatible_mpv_functions()?;

        // OSC and native input are enabled only for this explicit
        // test probe. User config and arbitrary
        // scripts remain disabled unless trusted-code mode was explicitly
        // selected through the developer-only policy switch.
        #[cfg(not(ferrex_webos))]
        let configured_config_policy = configured_mpv_config_policy();
        #[cfg(ferrex_webos)]
        let output = crate::webos_presenter::output()?;
        let logging_policy = configured_mpv_logging_policy();
        let native_controls = mpv_native_controls_enabled(target);
        let configure_session = |mut config: MpvSessionConfig| {
            config = config
                // Capture startup-only version, feature, GPU API, and adapter
                // lines, then return to concise informational logging after
                // the first file finishes initializing.
                .with_log_level(logging_policy.initial)
                .with_option("idle", "yes")
                .with_option("keep-open", "no")
                .with_option("save-position-on-quit", "no");
            // Use the packaged sound-only target. Silence the generated
            // diagnostic signal without changing the selected decoder.
            #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
            if source.is_some_and(|s| s.silent_probe) {
                return config.with_option("ao", "null");
            }
            // The opt-in end-to-end client trial uses a real decoder but has
            // neither a display server nor an audio device in its build slot.
            #[cfg(feature = "test-support")]
            if std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref() == Ok("1") {
                return config
                    .with_option("vo", "null")
                    .with_option("ao", "null")
                    .with_option("force-window", "no")
                    .with_option("hwdec", "no");
            }
            if native_controls {
                // An isolated software Wayland display has no hardware
                // device. mpv normally excludes CPU Vulkan drivers.
                #[cfg(all(test, target_os = "linux"))]
                if std::env::var("LIBGL_ALWAYS_SOFTWARE").as_deref() == Ok("1")
                    && std::env::var_os("VK_DRIVER_FILES").is_some()
                {
                    config = config
                        .with_option("gpu-sw", "yes")
                        .with_option("gpu-api", "vulkan")
                        .with_option("hwdec", "no");
                }
                config = config
                    .with_option("osc", "yes")
                    .with_option("input-default-bindings", "yes")
                    .with_option("input-vo-keyboard", "yes");
            }
            config
        };
        let (event_notifier, event_notifications) = mpsc::sync_channel(1);
        let wake = event_notifier.clone();
        #[cfg(ferrex_webos)]
        output.notify_on_subtitle(wake.clone());

        #[cfg(feature = "mpv-vulkan-composited")]
        let (
            worker,
            compositor_lease,
            config_policy,
            vulkan_surface_color_profile,
        ) = if target.is_mpv_vulkan_composited() {
            let compositor = compositor.ok_or_else(|| {
                mpv_error(
                    PlaybackErrorKind::BackendUnavailable,
                    "the Ferrex Vulkan compositing host is not attached",
                    true,
                )
            })?;
            let mut start = compositor
                .prepare_session(generation, event_notifier.clone())
                .map_err(|error| {
                    mpv_error(
                        PlaybackErrorKind::BackendInitialization,
                        format!(
                            "could not reserve the Ferrex Vulkan compositor: {error}"
                        ),
                        true,
                    )
                })?;
            let surface_color_profile = start.surface_color_profile();
            let output_profile = start.output_profile();
            let config = configure_session(mpv_session_config(
                target,
                configured_config_policy,
                Some(output_profile),
            ));
            // The composited profile is deliberately deterministic even when
            // native-window playback was opted into trusted user config.
            let config_policy = config.config_policy();
            let render_startup = start.take_render_startup().map_err(|error| {
                mpv_error(
                    PlaybackErrorKind::BackendInitialization,
                    format!(
                        "could not prepare the libmpv Vulkan renderer: {error}"
                    ),
                    true,
                )
            })?;
            let (worker, render_client) =
                MpvWorker::spawn_with_vulkan_renderer(
                    functions,
                    config,
                    MpvWorkerConfig::default(),
                    render_startup,
                )
                .map_err(|error| {
                    worker_error(
                        PlaybackErrorKind::BackendInitialization,
                        "could not initialize composited in-process mpv",
                        error,
                    )
                })?;
            let lease = match start.commit(render_client) {
                Ok(lease) => lease,
                Err(error) => {
                    let mut rejected = start.rejected_worker(worker);
                    let _ = rejected.shutdown();
                    return Err(mpv_error(
                        PlaybackErrorKind::BackendInitialization,
                        format!(
                            "could not attach the libmpv Vulkan renderer: {error}"
                        ),
                        true,
                    ));
                }
            };
            (
                worker,
                Some(lease),
                config_policy,
                Some(surface_color_profile),
            )
        } else {
            let config = configure_session(mpv_session_config(
                target,
                configured_config_policy,
                None,
            ));
            let config_policy = config.config_policy();
            (
                MpvWorker::spawn_with_event_notifier(
                    functions,
                    config,
                    MpvWorkerConfig::default(),
                    event_notifier,
                )
                .map_err(|error| {
                    worker_error(
                        PlaybackErrorKind::BackendInitialization,
                        "could not initialize in-process mpv",
                        error,
                    )
                })?,
                None,
                config_policy,
                None,
            )
        };

        #[cfg(not(feature = "mpv-vulkan-composited"))]
        let (worker, config_policy) = {
            #[cfg(ferrex_webos)]
            let config = {
                let mut packets = MpvSessionConfig::packets(output.clone());
                // The cross-built TLS library cannot use a build host's
                // certificate path on the television.
                if let Some(roots) = std::env::current_exe()
                    .ok()
                    .and_then(|exe| {
                        exe.parent().map(|dir| dir.join("ca-bundle.crt"))
                    })
                    .filter(|path| path.is_file())
                {
                    packets = packets.with_option(
                        "tls-ca-file",
                        roots.to_string_lossy().as_ref(),
                    );
                }
                if let Some(fonts) = std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|dir| dir.join("fonts")))
                    .filter(|fonts| fonts.join("Inter.ttf").is_file())
                {
                    packets = packets
                        .with_option(
                            "sub-fonts-dir",
                            fonts.to_string_lossy().as_ref(),
                        )
                        .with_option("sub-font", "Inter")
                        .with_option("sub-font-provider", "none");
                }
                configure_session(if target.is_audio_only() {
                    packets.with_option("vid", "no")
                } else {
                    packets
                })
            };
            #[cfg(not(ferrex_webos))]
            let config = configure_session(mpv_session_config(
                target,
                configured_config_policy,
            ));
            let config_policy = config.config_policy();
            let worker = MpvWorker::spawn_with_event_notifier(
                functions,
                config,
                MpvWorkerConfig::default(),
                event_notifier,
            )
            .map_err(|error| {
                worker_error(
                    PlaybackErrorKind::BackendInitialization,
                    "could not initialize in-process mpv",
                    error,
                )
            })?;
            (worker, config_policy)
        };

        let capabilities = mpv_capabilities(target, config_policy);
        #[cfg(feature = "mpv-vulkan-composited")]
        let capabilities = {
            let mut capabilities = capabilities;
            if target.is_mpv_vulkan_composited() {
                capabilities.native_hdr = vulkan_surface_color_profile
                    .is_some_and(|profile| {
                        profile.output_mode() == MpvVulkanOutputMode::ScRgb
                    });
            }
            capabilities
        };

        let snapshot = PlaybackSnapshot::new(generation, target, capabilities);
        #[cfg(feature = "mpv-vulkan-composited")]
        let mut snapshot = snapshot;
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(reason) = vulkan_surface_color_profile
            .and_then(MpvVulkanSurfaceColorProfile::fallback_reason)
        {
            log::warn!(
                "Ferrex Vulkan presentation fallback: code={:?}, detail={}",
                reason.code,
                reason.detail
            );
            snapshot.last_fallback = Some(reason.clone());
            snapshot.fallback_chain.push(reason);
        }

        let mut adapter = Self {
            automatic_tracks: Default::default(),
            audio_output: Default::default(),
            audio_device: None,
            audio_driver: None,
            audio_passthrough: true,
            tempo: Tempo::default(),
            audio_decoders: None,
            automatic_release_pause: None,
            automatic_file_loaded: None,
            playing: None,
            wake,
            worker: Some(worker),
            companion_worker_join: None,
            background_teardown: false,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor_lease,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor_color_generation: None,
            snapshot,
            next_sequence: EventSequence::FIRST,
            pending: HashMap::new(),
            cut: Default::default(),
            gapless: Default::default(),
            meter: None,
            gain: Default::default(),
            stereo: Default::default(),
            companion_outstanding: HashSet::new(),
            companion_seek_requests: HashSet::new(),
            companion_retired_requests: HashSet::new(),
            companion_drain_failure: None,
            absolute_seeks: AbsoluteSeekCoalescer::default(),
            companion_pause: None,
            backend_control_revision: Some(0),
            companion_control: None,
            companion_control_action: None,
            companion_control_result: None,
            companion_start: None,
            companion_start_result: None,
            companion_pause_expected: None,
            companion_pause_result: None,
            mapper: MpvEventMapper::default(),
            redactor: source
                .map_or_else(MpvSourceRedactor::empty, MpvSourceRedactor::new),
            compatibility,
            config_policy,
            logging_policy,
            osc_enabled: native_controls,
            input_default_bindings_enabled: native_controls,
            input_vo_keyboard_enabled: native_controls,
            event_signal: PlaybackEventSignal::new(
                generation,
                event_notifications,
            ),
            startup_diagnostics_active: logging_policy.startup_verbose_capture,
            #[cfg(ferrex_webos)]
            output: Some(output),
            #[cfg(ferrex_webos)]
            reported_tv_error: false,
        };
        adapter.register_observations()?;
        // Not among the options, where an mpv that does not know the value
        // would not start.
        if target.is_audio_only() {
            adapter.probe_stereo_analysis()?;
        } else {
            adapter.submit_property(
                "deinterlace",
                MpvNode::String("auto".into()),
                "deinterlace what is interlaced",
            )?;
        }
        if let Some(source) = source {
            adapter.submit_load(source, start)?;
        }
        adapter.poll_events();
        Ok(adapter)
    }

    pub(crate) fn snapshot(&self) -> &PlaybackSnapshot {
        &self.snapshot
    }

    pub(crate) fn is_empty_companion_runtime(&self) -> bool {
        self.worker.is_some()
            && self.config_policy == MpvConfigPolicy::Deterministic
            && !self.mapper.file_loaded
            && self.snapshot.state == PlaybackState::Idle
            && !self
                .pending
                .values()
                .any(|action| matches!(action, PendingAction::Load))
            && self.companion_drain_failure.is_none()
    }

    /// Run only on the background empty-runtime constructor. Initial native
    /// pause observations and mixer replies must settle before its local fence
    /// is captured; otherwise startup can obsolete the newly returned ticket.
    #[cfg(all(feature = "mpv", target_os = "linux"))]
    pub(crate) fn finish_empty_configuration(
        &mut self,
        deadline: std::time::Instant,
    ) -> Result<(), ReceiverRejection> {
        loop {
            self.poll_events();
            if !self.is_empty_companion_runtime() {
                return Err(ReceiverRejection::Unavailable);
            }
            if self.mapper.pause_observed && self.pending.is_empty() {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(ReceiverRejection::Expired);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(ferrex_native_ui)]
    pub(crate) fn configure_integrated_presentation(
        &mut self,
        capabilities: &crate::presenter::PresenterCapabilities,
    ) {
        self.snapshot.target = PlaybackTarget::MPV_INTEGRATED;
        self.snapshot.capabilities.integrated_presentation =
            capabilities.integrated_overlay;
        self.snapshot.capabilities.native_hdr = capabilities.native_hdr;
        self.snapshot.capabilities.fractional_scaling =
            capabilities.fractional_scaling;
    }

    #[cfg(ferrex_native_ui)]
    pub(crate) fn vo_configured(&self) -> bool {
        self.mapper.vo_configured
    }

    #[cfg(ferrex_native_ui)]
    pub(crate) fn native_window_id(&self) -> Option<i64> {
        self.mapper.native_window_id
    }

    #[cfg(ferrex_native_ui)]
    pub(crate) fn native_video_output_started(&self) -> bool {
        self.mapper.vo_configured
            || self.mapper.native_window_id.is_some()
            || self.mapper.current_vo.is_some()
    }

    #[cfg(ferrex_native_ui)]
    pub(crate) fn record_event(&mut self, event: PlaybackEvent) {
        self.record(event);
    }

    pub(crate) const fn compatibility_report(&self) -> MpvCompatibilityReport {
        self.compatibility
    }

    pub(crate) fn diagnostics(
        &self,
        requested_backend: BackendRequest,
    ) -> PlaybackDiagnosticSnapshot {
        let mut diagnostics = PlaybackDiagnosticSnapshot::from_snapshot(
            &self.snapshot,
            requested_backend,
        );
        diagnostics.versions.client_api = Some(MpvClientApiDiagnostics {
            bindings: self.compatibility.bindings.to_string(),
            runtime: self.compatibility.runtime.to_string(),
            minimum: self.compatibility.minimum.to_string(),
            compatible: self.compatibility.compatible,
        });
        diagnostics.mpv_configuration = Some(mpv_configuration_diagnostics(
            self.config_policy,
            self.logging_policy,
            self.osc_enabled,
            self.input_default_bindings_enabled
                && self.input_vo_keyboard_enabled,
        ));
        self.mapper.populate_diagnostics(&mut diagnostics);
        diagnostics
    }

    pub(crate) fn event_signal(&self) -> PlaybackEventSignal {
        self.event_signal.clone()
    }

    pub(crate) fn apply_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Result<(), PlaybackError> {
        // Record intent before polling: this poll may make the startup gate ready.
        match &command {
            PlaybackCommand::SetPaused(paused) => {
                if let Some(desired) = self.automatic_release_pause.as_mut() {
                    *desired = *paused;
                }
            }
            PlaybackCommand::Stop
            | PlaybackCommand::Shutdown
            | PlaybackCommand::Load(_) => {
                self.gapless = Default::default();
                self.automatic_release_pause = None;
                self.automatic_file_loaded = None;
            }
            _ => {}
        }
        self.invalidate_companion_pause();
        self.poll_events();
        self.invalidate_companion_control();
        self.invalidate_companion_start();
        let Some(command) = self.film_command(command) else {
            return Ok(());
        };

        match command {
            PlaybackCommand::Load(source) => {
                self.absolute_seeks.clear();
                self.begin_startup_diagnostics()?;
                self.redactor.replace_source(&source);
                self.mapper.reset_for_load();
                let result = self.submit_load(&source, Duration::ZERO);
                if result.is_err() {
                    self.finish_startup_diagnostics();
                }
                result
            }
            PlaybackCommand::SetPaused(paused) => {
                if self.automatic_release_pause.is_some() {
                    // Output remains paused until tracks and route are ready.
                    return Ok(());
                }
                self.submit_property(
                    "pause",
                    MpvNode::Bool(paused),
                    "set pause",
                )?;
                Ok(())
            }
            PlaybackCommand::SeekAbsolute(position) => {
                self.queue_seek(SeekTarget::Absolute(position))
            }
            PlaybackCommand::SeekRelative(delta) => {
                let seconds = delta.as_seconds_f64();
                if !seconds.is_finite() {
                    return Err(mpv_error(
                        PlaybackErrorKind::Command,
                        "relative seek must be finite",
                        false,
                    ));
                }
                self.queue_seek(SeekTarget::Relative(seconds))
            }
            PlaybackCommand::SetVolume(volume) => {
                if !volume.is_finite() {
                    return Err(mpv_error(
                        PlaybackErrorKind::Command,
                        "volume must be finite",
                        false,
                    ));
                }
                self.submit_property(
                    "volume",
                    MpvNode::Double(volume.clamp(0.0, 1.0) * 100.0),
                    "set volume",
                )?;
                Ok(())
            }
            PlaybackCommand::SetMuted(muted) => {
                self.submit_property("mute", MpvNode::Bool(muted), "set mute")?;
                Ok(())
            }
            PlaybackCommand::SetSpeed(speed) => {
                if !speed.is_finite() || speed <= 0.0 {
                    return Err(mpv_error(
                        PlaybackErrorKind::Command,
                        "playback speed must be finite and positive",
                        false,
                    ));
                }
                self.tempo.speed = speed;
                self.submit_tempo()
            }
            PlaybackCommand::SetPace(ppm) => {
                if self.tempo.pace_ppm == ppm {
                    return Ok(());
                }
                self.tempo.pace_ppm = ppm;
                self.submit_tempo()
            }
            PlaybackCommand::SetOutputGain(gain) => {
                if !gain.is_finite() {
                    return Err(mpv_error(
                        PlaybackErrorKind::Command,
                        "output gain must be finite",
                        false,
                    ));
                }
                // mpv's default volume-gain floor (-96 dB) is silence.
                let db = if gain <= 0.000_016 {
                    -96.0
                } else {
                    (20.0 * gain.min(1.0).log10()).max(-96.0)
                };
                self.submit_property(
                    "volume-gain",
                    MpvNode::Double(db),
                    "set output gain",
                )?;
                Ok(())
            }
            PlaybackCommand::SelectAudio(track_id) => {
                let native_id = self
                    .mapper
                    .audio_ids
                    .get(&track_id)
                    .copied()
                    .ok_or_else(|| {
                    mpv_error(
                        PlaybackErrorKind::Command,
                        format!("unknown mpv audio track identity: {track_id}"),
                        false,
                    )
                })?;
                self.submit_property(
                    "aid",
                    MpvNode::Int(native_id),
                    "select audio track",
                )?;
                self.automatic_tracks.manual_audio(track_id);
                Ok(())
            }
            PlaybackCommand::SelectSubtitle(track_id) => {
                let value = match &track_id {
                    Some(track_id) => {
                        let native_id = self
                            .mapper
                            .subtitle_ids
                            .get(track_id)
                            .copied()
                            .ok_or_else(|| {
                                mpv_error(
                                    PlaybackErrorKind::Command,
                                    format!(
                                        "unknown mpv subtitle track identity: {track_id}"
                                    ),
                                    false,
                                )
                            })?;
                        MpvNode::Int(native_id)
                    }
                    None => MpvNode::String("no".to_string()),
                };
                self.submit_property("sid", value, "select subtitle track")?;
                self.automatic_tracks.manual_subtitle(track_id);
                Ok(())
            }
            // Nothing but a film comes in several.
            PlaybackCommand::ChooseQuality(_)
            | PlaybackCommand::PickSource(_)
            | PlaybackCommand::WatchTogether => Ok(()),
            PlaybackCommand::AddExternalSubtitle { source, select } => {
                if !self.snapshot.capabilities.external_subtitle_loading {
                    return Err(unsupported_mpv_extension(
                        "external subtitle loading is unavailable",
                    ));
                }
                let command = build_external_subtitle_command(&source, select)?;
                self.redactor.remember_local_values(
                    std::iter::once(command[1].as_str())
                        .chain(command.iter().skip(3).map(String::as_str)),
                )?;
                let request = self.worker()?.command_async(command);
                self.track_request(
                    request,
                    PendingAction::Control("add external subtitle"),
                )?;
                Ok(())
            }
            PlaybackCommand::SelectChapter(chapter_id) => {
                let native_id = self
                    .mapper
                    .chapter_ids
                    .get(&chapter_id)
                    .copied()
                    .ok_or_else(|| {
                        mpv_error(
                            PlaybackErrorKind::Command,
                            format!(
                                "unknown mpv chapter identity: {}",
                                chapter_id.as_str()
                            ),
                            false,
                        )
                    })?;
                self.submit_property(
                    "chapter",
                    MpvNode::Int(native_id),
                    "select chapter",
                )?;
                Ok(())
            }
            PlaybackCommand::SelectEdition(edition_id) => {
                // mpv reports the `edition` property as unavailable for files
                // with a single default edition. Treat selecting that already
                // active catalog entry as an idempotent command.
                if self.snapshot.current_edition.as_ref() == Some(&edition_id) {
                    return Ok(());
                }
                let native_id = self
                    .mapper
                    .edition_ids
                    .get(&edition_id)
                    .copied()
                    .ok_or_else(|| {
                        mpv_error(
                            PlaybackErrorKind::Command,
                            format!(
                                "unknown mpv edition identity: {}",
                                edition_id.as_str()
                            ),
                            false,
                        )
                    })?;
                self.submit_property(
                    "edition",
                    MpvNode::Int(native_id),
                    "select edition",
                )?;
                Ok(())
            }
            PlaybackCommand::SetContentFit(content_fit) => {
                // Without a picture this only keeps the viewer's choice.
                if !self.snapshot.target.is_audio_only() {
                    for (name, value) in content_fit_properties(content_fit) {
                        self.submit_property(name, value, "set content fit")?;
                    }
                }
                self.record(PlaybackEvent::ContentFitChanged(content_fit));
                Ok(())
            }
            PlaybackCommand::SetFullscreen(fullscreen) => {
                if mpv_uses_native_fullscreen_property(self.snapshot.target) {
                    self.submit_property(
                        "fullscreen",
                        MpvNode::Bool(fullscreen),
                        "set fullscreen",
                    )?;
                } else {
                    // The Ferrex/Iced window goes fullscreen, whether it shows
                    // a composited video or music. Mirror that state in the playback
                    // snapshot without asking mpv to manage a native window.
                    self.record(PlaybackEvent::FullscreenChanged(fullscreen));
                }
                Ok(())
            }
            PlaybackCommand::ApplyVideoProfile(profile) => {
                if !self.snapshot.capabilities.video_profile_passthrough {
                    return Err(unsupported_mpv_extension(
                        "user video profiles require the trusted-user mpv configuration policy",
                    ));
                }
                let command = build_apply_profile_command(&profile)?;
                self.redactor.remember_local_values([command[1].as_str()])?;
                let request = self.worker()?.command_async(command);
                self.track_request(
                    request,
                    PendingAction::Control("apply video profile"),
                )?;
                Ok(())
            }
            PlaybackCommand::SetVideoShaders(shaders) => {
                if !self.snapshot.capabilities.video_shader_passthrough {
                    return Err(unsupported_mpv_extension(
                        "video shader passthrough is unavailable",
                    ));
                }
                let commands = build_shader_commands(&shaders)?;
                self.redactor.remember_local_values(
                    commands.iter().map(|command| command[3].as_str()),
                )?;
                for command in commands {
                    let request = self.worker()?.command_async(command);
                    self.track_request(
                        request,
                        PendingAction::Control("set video shaders"),
                    )?;
                }
                Ok(())
            }
            PlaybackCommand::CaptureScreenshot { output, mode } => {
                if !self.snapshot.capabilities.screenshot {
                    return Err(unsupported_mpv_extension(
                        "native video screenshots are unavailable",
                    ));
                }
                let command = build_screenshot_command(&output, mode)?;
                self.redactor.remember_local_values([command[1].as_str()])?;
                let request = self.worker()?.command_async(command);
                self.track_request(
                    request,
                    PendingAction::Control("capture screenshot"),
                )?;
                Ok(())
            }
            PlaybackCommand::Stop => {
                self.absolute_seeks.clear();
                if self.worker.is_none() {
                    return Ok(());
                }
                self.mapper.stopping = true;
                self.record(PlaybackEvent::StateChanged(
                    PlaybackState::Stopping,
                ));
                let request = self.worker()?.command_async(["stop"]);
                self.track_request(request, PendingAction::Stop)?;
                Ok(())
            }
            PlaybackCommand::Shutdown => self.shutdown(),
        }
    }

    pub(crate) fn submit_companion_pause(
        &mut self,
        correlation: uuid::Uuid,
        paused: bool,
        deadline: std::time::Instant,
    ) -> Result<(), ReceiverRejection> {
        // Caller already drained events and compared the captured binding.
        if self.film_interrupted()
            || self.companion_pause.is_some()
            || self.companion_pause_result.is_some()
            || self.companion_controls_busy()
            || self.absolute_seeks.active.is_some()
        {
            return Err(ReceiverRejection::Busy);
        }
        if std::time::Instant::now() >= deadline {
            return Err(ReceiverRejection::Expired);
        }
        if self.automatic_release_pause.is_some() {
            // Do not fabricate a native witness for a deferred Play or Pause.
            // Its original deadline and correlation survive until release.
            self.companion_pause =
                Some(PauseProbe::deferred(correlation, paused, deadline));
            return Ok(());
        }
        let request = self
            .worker()
            .map_err(|_| ReceiverRejection::Unavailable)?
            .set_property_async("pause", MpvNode::Bool(paused));
        let setter = self
            .track_request(request, PendingAction::CompanionPause)
            .map_err(|_| ReceiverRejection::SubmissionFailed)?;
        self.companion_pause =
            Some(PauseProbe::new(correlation, paused, deadline, setter));
        self.companion_pause_expected = Some(paused);
        Ok(())
    }

    pub(crate) fn invalidate_companion_pause(&mut self) {
        let correlation = self
            .companion_pause
            .take()
            .map(|p| p.correlation)
            .or_else(|| {
                self.companion_pause_result.as_ref().map(|(id, _)| *id)
            });
        if let Some(id) = correlation {
            self.companion_pause_result = Some((id, Err(())));
        }
        self.companion_pause_expected = None;
        self.pending
            .retain(|_, action| *action != PendingAction::CompanionPause);
    }

    pub(crate) fn take_companion_pause(
        &mut self,
        correlation: uuid::Uuid,
    ) -> Option<Result<crate::companion_receiver::EngineControlWitness, ()>>
    {
        if self
            .companion_pause_result
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation)
        {
            self.companion_pause_expected = None;
            self.companion_pause_result.take().map(|(_, value)| value)
        } else {
            None
        }
    }

    pub(crate) fn discard_companion_pause(&mut self, correlation: uuid::Uuid) {
        if self
            .companion_pause
            .as_ref()
            .is_some_and(|p| p.correlation == correlation)
        {
            self.companion_pause = None;
            self.pending
                .retain(|_, action| *action != PendingAction::CompanionPause);
        }
        if self
            .companion_pause_result
            .as_ref()
            .is_some_and(|(id, _)| *id == correlation)
        {
            self.companion_pause_result = None;
            self.companion_pause_expected = None;
        }
    }

    fn handle_companion_pause_reply(&mut self, reply: &MpvAsyncReply) {
        let Some(mut probe) = self.companion_pause.take() else {
            return;
        };
        let now = std::time::Instant::now();
        let step = probe.advance(reply, now);
        match step {
            ProbeStep::Ignore => self.companion_pause = Some(probe),
            ProbeStep::QueryPause | ProbeStep::QueryPosition => {
                if step == ProbeStep::QueryPosition
                    && let Some(paused) = self.companion_pause_expected
                {
                    self.mapper.paused = paused;
                    self.record(PlaybackEvent::StateChanged(
                        self.mapper.normal_state(),
                    ));
                }
                let (property, format) = if step == ProbeStep::QueryPause {
                    ("pause", MpvFormat::Flag)
                } else {
                    ("time-pos", MpvFormat::Double)
                };
                let request = self.worker().and_then(|worker| {
                    worker.get_property_async(property, format).map_err(
                        |error| {
                            worker_error(
                                PlaybackErrorKind::Command,
                                "companion readback failed",
                                error,
                            )
                        },
                    )
                });
                match request.and_then(|id| {
                    self.track_request(Ok(id), PendingAction::CompanionPause)
                }) {
                    Ok(id) => {
                        if step == ProbeStep::QueryPause {
                            probe.pause_query(id);
                        } else {
                            probe.position_query(id);
                        }
                        self.companion_pause = Some(probe);
                    }
                    Err(_) => {
                        self.companion_pause_result =
                            Some((probe.correlation, Err(())))
                    }
                }
            }
            ProbeStep::Confirmed(position) => {
                // This actual reply joins the same ordered engine event stream
                // as ordinary observations. No cached UI cursor/counter is used.
                let expected_sequence = self.next_sequence;
                self.record(PlaybackEvent::PositionChanged(position));
                let result = self
                    .snapshot
                    .last_position_sequence
                    .filter(|sequence| {
                        *sequence == expected_sequence && !self.mapper.terminal
                    })
                    .map(|sequence| {
                        crate::companion_receiver::EngineControlWitness {
                            snapshot: self.snapshot.clone(),
                            effect:
                                crate::companion_receiver::NativeEffect::Paused(
                                    self.companion_pause_expected.expect(
                                        "queried pause belongs to active probe",
                                    ),
                                ),
                            sequence,
                            observed_at: now,
                        }
                    })
                    .ok_or(());
                self.companion_pause_result = Some((probe.correlation, result));
            }
            ProbeStep::Unknown => {
                self.companion_pause_result = Some((probe.correlation, Err(())))
            }
        }
    }

    #[cfg(ferrex_webos)]
    pub(crate) fn set_tv_backgrounded(&mut self, hidden: bool) {
        if let Some(tv) = self.output.as_ref()
            && let Some(position) = tv.set_backgrounded(hidden)
            && self.snapshot.duration.is_some()
            && self.film_takes_seeks()
            && !self.mapper.stopping
            && !self.mapper.terminal
            && let Err(error) = self.queue_seek(SeekTarget::Absolute(position))
        {
            self.record(PlaybackEvent::Error(error));
        }
    }

    pub(crate) fn poll_events(&mut self) {
        #[cfg(ferrex_webos)]
        if !self.reported_tv_error
            && let Some(error) =
                self.output.as_ref().and_then(|tv| tv.status().error)
        {
            self.reported_tv_error = true;
            let _ = self.apply_command(PlaybackCommand::Stop);
            self.record(PlaybackEvent::Error(mpv_error(
                PlaybackErrorKind::Presenter,
                error.to_string(),
                true,
            )));
            return;
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        let presented = self.cut.presented_reply();
        let events = self
            .worker
            .as_ref()
            .map(MpvWorker::drain_events)
            .unwrap_or_default();
        for event in events {
            self.handle_event(event);
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(reply) = presented {
            self.cut.answer(reply);
        }
        self.apply_automatic_tracks();
        // Opening a different audio decoder also retires the paired video
        // decoder. Wait for mpv's stream refresh before asking for a fresh
        // keyframe. An immediate seek can race that refresh and lose the IDR.
        #[cfg(ferrex_webos)]
        if let Some(output) = self.output.as_ref()
            && let Some(at) = output.audio_restart(
                self.snapshot.duration.is_some()
                    && self.film_takes_seeks()
                    && !self.mapper.stopping
                    && !self.mapper.terminal,
            )
            && let Err(e) = self.queue_seek(SeekTarget::Absolute(at))
        {
            self.record(PlaybackEvent::Error(e));
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(lease) = self.compositor_lease.as_ref() {
            self.cut
                .note_shown(lease.shown(), std::time::Instant::now());
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        self.refresh_composited_output_diagnostics();
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(failure) = self
            .compositor_lease
            .as_ref()
            .and_then(MpvVulkanSessionLease::take_failure)
        {
            self.record(PlaybackEvent::Error(mpv_error(
                PlaybackErrorKind::Presenter,
                format!("Ferrex Vulkan composition failed: {failure}"),
                true,
            )));
        }
        self.follow_film();
        self.confirm_film_reload();
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    fn refresh_composited_output_diagnostics(&mut self) {
        let Some(lease) = self.compositor_lease.as_ref() else {
            return;
        };
        #[cfg(not(target_os = "linux"))]
        lease.set_input_transfer(
            self.mapper
                .input_video
                .as_ref()
                .and_then(|video| video.color_transfer.as_deref()),
        );
        let Some((profile, generation)) = lease.output_profile() else {
            self.snapshot.capabilities.native_hdr = false;
            return;
        };
        if self.compositor_color_generation == Some(generation) {
            return;
        }
        let initial = self.compositor_color_generation.is_none();
        self.compositor_color_generation = Some(generation);
        let hdr = profile.mode == MpvVulkanOutputMode::ScRgb;
        self.snapshot.capabilities.native_hdr = hdr;
        log::info!(
            "Ferrex playback output profile acknowledged: color_generation={generation}, profile={profile:?}"
        );
        if hdr {
            if self.snapshot.last_fallback.as_ref().is_some_and(|reason| {
                reason.from == Some(PlaybackTarget::MPV_VULKAN_COMPOSITED)
                    && reason.to == PlaybackTarget::MPV_VULKAN_COMPOSITED
            }) {
                self.snapshot.last_fallback = None;
            }
        } else if !initial || self.snapshot.last_fallback.is_none() {
            let reason = MpvVulkanSurfaceColorProfile::SdrFallback(
                MpvVulkanSdrFallbackReason::OutputSdr,
            )
            .fallback_reason()
            .expect("SDR profile has fallback diagnostics");
            if self.snapshot.last_fallback.as_ref() != Some(&reason) {
                self.record(PlaybackEvent::Fallback(reason));
            }
        }
    }

    pub(crate) fn refresh_tracks(&mut self) -> TrackCatalog {
        self.poll_events();
        self.snapshot.tracks.clone()
    }

    pub(crate) fn has_video(&self) -> bool {
        !matches!(
            self.snapshot.state,
            PlaybackState::Idle
                | PlaybackState::Failed
                | PlaybackState::Terminated
        )
    }

    /// Whether a play/pause toggle should treat playback as paused. A seek in
    /// flight reports `Seeking` ahead of `Paused`, so during one the observed
    /// mpv pause property decides rather than the snapshot state.
    pub(crate) fn paused(&self) -> bool {
        match self.snapshot.state {
            PlaybackState::Seeking => self.mapper.paused,
            state => state == PlaybackState::Paused,
        }
    }

    pub(crate) fn subtitles_enabled(&self) -> bool {
        self.snapshot.tracks.selected_subtitle.is_some()
    }

    pub(crate) fn set_subtitles_enabled(&mut self, enabled: bool) {
        self.automatic_tracks.manual_subtitles_enabled(enabled);
        if !enabled {
            let _ = self.apply_command(PlaybackCommand::SelectSubtitle(None));
        }
    }

    fn register_observations(&self) -> Result<(), PlaybackError> {
        for (name, format) in OBSERVED_PROPERTIES {
            if !mpv_property_is_observed(self.snapshot.target, name) {
                continue;
            }
            self.worker()?.observe_property(*name, *format).map_err(
                |error| {
                    worker_error(
                        PlaybackErrorKind::BackendInitialization,
                        "could not observe required mpv property",
                        error,
                    )
                },
            )?;
        }
        #[cfg(target_os = "windows")]
        if mpv_property_is_observed(self.snapshot.target, "window-id") {
            self.worker()?
                .observe_property("window-id", MpvFormat::Int64)
                .map_err(|error| {
                    worker_error(
                        PlaybackErrorKind::BackendInitialization,
                        "could not observe mpv's native window-id",
                        error,
                    )
                })?;
        }
        Ok(())
    }

    fn submit_load(
        &mut self,
        source: &PlaybackSource,
        start: Duration,
    ) -> Result<(), PlaybackError> {
        self.submit_load_request(source, start).map(|_| ())
    }
    fn submit_load_request(
        &mut self,
        source: &PlaybackSource,
        start: Duration,
    ) -> Result<MpvRequestId, PlaybackError> {
        let result = self.submit_load_request_with_preferences(
            source,
            start,
            &crate::companion_receiver::selected_start::NativeStartPreferences { paused: source.start_paused() || source.playback_defaults().is_some(), ..Default::default() },
        );
        if result.is_ok() && source.playback_defaults().is_some() {
            self.automatic_release_pause = Some(source.start_paused());
        }
        result
    }
    fn submit_load_request_with_preferences(
        &mut self,
        source: &PlaybackSource,
        start: Duration,
        preferences: &crate::companion_receiver::selected_start::NativeStartPreferences,
    ) -> Result<MpvRequestId, PlaybackError> {
        if self.snapshot.target.is_audio_only() && !source.audio_only() {
            return Err(unsupported_mpv_extension(
                "a video needs a session with a picture",
            ));
        }
        let source = &*without_picture(self.snapshot.target, source);
        let start = source.starts_at().unwrap_or(start);
        self.automatic_tracks = crate::automatic_tracks::AutomaticTracks::new(
            source.playback_defaults().cloned(),
        )
        .with_target(self.snapshot.target)
        .with_dialogue(source.dialogue())
        .with_native_controls()
        .with_intent(source.track_intent().cloned().or_else(|| {
            (preferences.audio_language.is_some() || preferences.subtitle_language.is_some() || preferences.subtitles_disabled).then(|| crate::contract::TrackPreferenceIntent {
                subtitle_mode: if preferences.subtitles_disabled { ferrex_core::api::types::playback_defaults::SubtitleMode::Off } else if preferences.subtitle_language.is_some() { ferrex_core::api::types::playback_defaults::SubtitleMode::On } else { source.playback_defaults().map_or(Default::default(), |d| d.subtitle_mode) },
                audio_language: preferences.audio_language.clone(),
                subtitle_language: preferences.subtitle_language.clone(),
                ..Default::default()
            })
        }));
        self.automatic_release_pause = None;
        self.automatic_file_loaded = None;
        let mut command =
            build_load_command_with_preferences(source, start, preferences)?;
        if self.snapshot.target.is_audio_only() {
            command = music_gain::without_file_gain(command);
            self.prepare_music_gain(source)?;
        }
        self.meter = meter::layout(source).map(|_| meter::Meter::default());
        let before = self.playing.take();
        self.playing = film::Playing::new(source, start, before);
        self.mapper.reset_for_load();
        self.cut.forget();
        // A replacement file must not expose selectable identities from the
        // previous demuxer while mpv is rebuilding its property catalogs.
        self.record(PlaybackEvent::TracksChanged(TrackCatalog::default()));
        self.record(PlaybackEvent::ChaptersChanged(Vec::new()));
        self.record(PlaybackEvent::ChapterChanged(None));
        self.record(PlaybackEvent::EditionsChanged(Vec::new()));
        self.record(PlaybackEvent::EditionChanged(None));
        self.record(PlaybackEvent::VideoParametersChanged(None));
        self.record(PlaybackEvent::DurationChanged(None));
        self.record(PlaybackEvent::StateChanged(PlaybackState::Loading));
        self.begin_film_reload();
        let request = self.worker()?.command_node_async(command);
        self.track_request(request, PendingAction::Load)
    }

    fn queue_seek(&mut self, target: SeekTarget) -> Result<(), PlaybackError> {
        if let Some(target) = self.absolute_seeks.enqueue(target)? {
            self.submit_seek(target)?;
        } else {
            // Superseding an active seek immediately invalidates its proof.
            self.mapper.seeking = true;
            self.record(PlaybackEvent::StateChanged(PlaybackState::Seeking));
        }
        Ok(())
    }

    fn submit_seek(&mut self, target: SeekTarget) -> Result<(), PlaybackError> {
        let (seconds, mode) = match target {
            SeekTarget::Absolute(position) => (
                finite_seconds(position)?,
                if cfg!(ferrex_webos) {
                    "absolute+keyframes"
                } else {
                    "absolute+exact"
                },
            ),
            SeekTarget::Relative(seconds) => (
                seconds.to_string(),
                if cfg!(ferrex_webos) {
                    "relative+keyframes"
                } else {
                    "relative+exact"
                },
            ),
        };
        let request = self.worker()?.command_async([
            "seek".to_string(),
            seconds,
            mode.to_string(),
        ]);
        let id = self.track_request(request, PendingAction::Seek)?;
        self.cut.interrupt();
        self.absolute_seeks.submitted(id);
        self.mapper.seeking = true;
        self.record(PlaybackEvent::StateChanged(PlaybackState::Seeking));
        Ok(())
    }

    fn finish_seek(&mut self, seek: MpvRequestId) {
        self.companion_seek_requests.remove(&seek);
        self.companion_seek_finished(seek);
        if let Some(target) = self.absolute_seeks.completed(seek)
            && let Err(error) = self.submit_seek(target)
        {
            self.absolute_seeks.clear();
            log::warn!("could not submit coalesced mpv seek: {error}");
        }
    }

    /// A seek during a replacement is only an instruction for the next
    /// source. A skip must go straight to this open decoder.
    pub(crate) fn cue_position_ready(&self) -> bool {
        self.story_position_ready()
            && self.can_park_film()
            && self.film_takes_seeks()
            && self.absolute_seeks.active.is_none()
            && !self.mapper.seeking
    }

    pub(crate) fn story_position_ready(&self) -> bool {
        self.mapper.story_position_ready(&self.snapshot)
    }

    /// Where a film is, by its sound. mpv counts `time-pos` by the picture
    /// that it hands over next, which is up to 50 ms before that picture is
    /// due. Screens in one room that go by it are heard apart.
    pub(crate) fn request_position_sample(&mut self) {
        // On the packet output mpv's empty video frame can lead the
        // physical decoder. In particular a paused seek must report the
        // keyframe LG can start from. Keep the ordinary query for startup
        // before the packet output has a position of its own.
        #[cfg(ferrex_webos)]
        if !self.mapper.seeking
            && let Some(tv) = &self.output
            && let Some(seconds) = tv.status().position
            && let Ok(position) = Duration::try_from_secs_f64(seconds)
        {
            let now = std::time::Instant::now();
            self.snapshot.native_sample =
                Some(crate::contract::NativePositionSample {
                    requested_at: now,
                    position,
                    sampled_at: now,
                    // The decoder thread updates this interpolated clock every tick.
                    uncertainty: Duration::from_millis(10),
                });
            return;
        }
        if self
            .pending
            .values()
            .any(|p| matches!(p, PendingAction::PositionSample { .. }))
        {
            return;
        }
        // Without a picture `time-pos` is the sound already. A film that
        // stands still has only its picture.
        self.query_position(
            !self.snapshot.target.is_audio_only()
                && self.snapshot.is_playing()
                && self.snapshot.tracks.selected_audio.is_some(),
        );
    }

    fn query_position(&mut self, sound: bool) {
        let name = if sound { "audio-pts" } else { "time-pos" };
        let sent = std::time::Instant::now();
        if let Ok(worker) = self.worker()
            && let Ok(id) = worker.get_property_async(name, MpvFormat::Double)
        {
            self.pending
                .insert(id, PendingAction::PositionSample { sent, sound });
        }
    }

    fn query_completed_seek(&mut self) {
        let Some(seek) = self.absolute_seeks.ready_to_query() else {
            return;
        };
        let request = self.worker().and_then(|worker| {
            worker
                .get_property_async("time-pos", MpvFormat::Double)
                .map_err(|error| {
                    mpv_error(
                        PlaybackErrorKind::Command,
                        format!("could not query completed seek: {error}"),
                        false,
                    )
                })
        });
        match request {
            Ok(query) => {
                self.pending
                    .insert(query, PendingAction::SeekPosition(seek));
                if self.is_companion_seek(seek) {
                    self.companion_outstanding.insert(query);
                }
                self.absolute_seeks.query = Some(query);
            }
            Err(error) => {
                log::warn!("{error}");
                self.finish_seek(seek);
            }
        }
    }

    fn submit_tempo(&mut self) -> Result<(), PlaybackError> {
        // At another speed mpv keeps voices as high as they are. It cuts and
        // joins the sound for that, so a pace goes by resampling.
        let stretch = match self.tempo {
            Tempo { speed, .. } if speed != 1.0 => true,
            Tempo { pace_ppm: 0, .. } => self.tempo.stretches,
            _ => false,
        };
        if stretch != self.tempo.stretches {
            self.tempo.stretches = stretch;
            self.submit_property(
                "audio-pitch-correction",
                MpvNode::Bool(stretch),
                "set pitch correction",
            )?;
        }
        self.submit_property(
            "speed",
            MpvNode::Double(self.tempo.native()),
            "set speed",
        )?;
        Ok(())
    }

    fn submit_property(
        &mut self,
        name: &str,
        value: MpvNode,
        operation: &'static str,
    ) -> Result<MpvRequestId, PlaybackError> {
        let request = self.worker()?.set_property_async(name, value);
        self.track_request(request, PendingAction::Control(operation))
    }

    fn track_request(
        &mut self,
        result: Result<MpvRequestId, ferrex_player_mpv::MpvWorkerError>,
        action: PendingAction,
    ) -> Result<MpvRequestId, PlaybackError> {
        let id = result.map_err(|error| {
            worker_error(
                if matches!(action, PendingAction::Load) {
                    PlaybackErrorKind::BackendInitialization
                } else {
                    PlaybackErrorKind::Command
                },
                "libmpv rejected an asynchronous request",
                error,
            )
        })?;
        if matches!(
            action,
            PendingAction::CompanionPause | PendingAction::CompanionControl
        ) {
            self.companion_outstanding.insert(id);
        }
        self.pending.insert(id, action);
        Ok(id)
    }

    fn handle_event(&mut self, event: MpvEvent) {
        match event {
            MpvEvent::Log(message) => {
                let text = self.redactor.redact(&message.text);
                self.mapper.observe_log(&message.prefix, &text);
                let line = format!("mpv[{}]: {text}", message.prefix);
                match message.level {
                    MpvMessageLevel::Fatal | MpvMessageLevel::Error => {
                        log::error!("{line}")
                    }
                    MpvMessageLevel::Warn => log::warn!("{line}"),
                    MpvMessageLevel::Info => log::info!("{line}"),
                    MpvMessageLevel::Verbose | MpvMessageLevel::Debug => {
                        log::debug!("{line}")
                    }
                    MpvMessageLevel::Trace => log::trace!("{line}"),
                    MpvMessageLevel::Unknown(_) => log::debug!("{line}"),
                }
            }
            MpvEvent::AsyncReply(reply) => {
                self.companion_outstanding.remove(&reply.id);
                self.observe_companion_start_reply(&reply);
                if self.companion_retired_requests.contains(&reply.id) {
                    return;
                }
                let action = self.pending.remove(&reply.id);
                if action == Some(PendingAction::Spectrum) {
                    if let Some(meter) = self.meter.as_mut() {
                        meter.update(&reply);
                    }
                    return;
                }
                if action == Some(PendingAction::StereoAnalysis) {
                    self.stereo.reply(&reply, std::time::Instant::now());
                    return;
                }
                if let Some(PendingAction::AppendRecording(ticket)) = action {
                    self.gapless.reply(
                        ticket,
                        reply.result.is_ok() && !reply.cancellation_requested,
                    );
                    return;
                }
                if let Some(PendingAction::PositionSample { sent, sound }) =
                    action
                {
                    if let Some(position) = reply
                        .result
                        .as_ref()
                        .ok()
                        .and_then(|node| node_nonnegative_f64(node.as_ref()))
                        .and_then(|p| Duration::try_from_secs_f64(p).ok())
                    {
                        let taken =
                            reply.received_at.saturating_duration_since(sent);
                        self.snapshot.native_sample =
                            Some(crate::contract::NativePositionSample {
                                requested_at: sent,
                                position,
                                sampled_at: sent + taken,
                                uncertainty: taken / 2,
                            });
                    } else if sound {
                        // The sound starts after the picture or ends first.
                        self.query_position(false);
                        return;
                    }
                    // An outstanding probe from the previous source may have
                    // prevented the paused replacement's one-shot query.
                    if self.mapper.paused
                        && matches!(
                            self.snapshot.film_reload,
                            Some(crate::contract::FilmReload::Pending(_))
                        )
                        && self
                            .mapper
                            .first_restart
                            .is_some_and(|(_, restart)| sent < restart)
                    {
                        self.request_position_sample();
                    }
                    return;
                }
                if action == Some(PendingAction::CompanionStart) {
                    return;
                }
                if action == Some(PendingAction::FilmSubtitles) {
                    self.film_subtitles_fetched(&reply);
                    return;
                }
                if action == Some(PendingAction::CompanionControl) {
                    self.handle_companion_control_reply(&reply);
                    return;
                }
                if action == Some(PendingAction::CompanionPause) {
                    self.handle_companion_pause_reply(&reply);
                    return;
                }
                if let Some(PendingAction::SeekPosition(seek)) = action {
                    if let Some(position) =
                        self.absolute_seeks.confirmed_position(seek, &reply)
                    {
                        self.record(PlaybackEvent::SeekCompleted { position });
                        self.complete_companion_seek(
                            seek,
                            position,
                            self.snapshot.last_seek_completion_sequence,
                            &reply,
                        );
                    }
                    // A stale query never releases a newer physical seek.
                    if self.absolute_seeks.query == Some(reply.id) {
                        self.finish_seek(seek);
                    }
                    return;
                }
                if matches!(action, Some(PendingAction::Seek)) {
                    if reply.result.is_ok()
                        && (!reply.cancellation_requested
                            || self.is_companion_seek(reply.id))
                    {
                        self.absolute_seeks.accepted(reply.id);
                        self.query_completed_seek();
                    } else {
                        if reply.result.is_err()
                            && self.absolute_seeks.active == Some(reply.id)
                            && self.absolute_seeks.queued.is_none()
                            && !self.absolute_seeks.saw_seek
                        {
                            self.record(PlaybackEvent::SeekRejected);
                            if self.mapper.file_loaded && !self.mapper.terminal
                            {
                                self.mapper.seeking = false;
                                self.record(PlaybackEvent::StateChanged(
                                    self.mapper.normal_state(),
                                ));
                            }
                        }
                        self.finish_seek(reply.id);
                    }
                }

                if let Err(error) = reply.result {
                    if matches!(action, Some(PendingAction::Load)) {
                        self.mapper.terminal = true;
                        self.record(PlaybackEvent::Error(native_error(
                            PlaybackErrorKind::UnsupportedMedia,
                            "mpv could not load the media source",
                            error.code,
                            true,
                        )));
                        self.finish_startup_diagnostics();
                    } else {
                        let operation = match action {
                            Some(PendingAction::PositionSample { .. }) => {
                                "sample position"
                            }
                            Some(
                                PendingAction::Spectrum
                                | PendingAction::StereoAnalysis,
                            ) => "sample spectrum",
                            Some(PendingAction::Stop) => "stop",
                            Some(PendingAction::Seek) => "seek",
                            Some(PendingAction::SeekPosition(_)) => {
                                "query completed seek"
                            }
                            Some(PendingAction::Control(operation)) => {
                                operation
                            }
                            Some(PendingAction::CompanionControl) => {
                                "companion control"
                            }
                            Some(PendingAction::CompanionPause) => {
                                "companion pause"
                            }
                            Some(PendingAction::CompanionStart) => {
                                "companion start source query"
                            }
                            Some(PendingAction::FilmSubtitles) => {
                                "load subtitles"
                            }
                            Some(PendingAction::AppendRecording(_)) => {
                                "append recording"
                            }
                            Some(PendingAction::Load) => "load",
                            None => "unknown request",
                        };
                        log::warn!(
                            "mpv {operation} request failed with native error {} ({})",
                            error.code,
                            error.description
                        );
                    }
                }
            }
            MpvEvent::Frame(reply) => self.cut.answer(reply),
            MpvEvent::PropertyChanged(change) => {
                self.handle_property_change(change);
            }
            MpvEvent::UnmatchedAsyncReply { id, kind, error } => {
                log::warn!(
                    "received unmatched mpv {kind:?} reply {}: {:?}",
                    id.get(),
                    error
                );
            }
            MpvEvent::Hook(hook) => {
                if let Some(worker) = self.worker.as_ref()
                    && let Err(error) = worker.continue_hook(hook.id)
                {
                    log::error!("could not continue mpv hook: {error}");
                }
            }
            MpvEvent::ClientMessage(arguments) => {
                log::debug!(
                    "received mpv client message with {} argument(s)",
                    arguments.len()
                );
            }
            MpvEvent::ProtocolError { event_id, message } => {
                if !self.companion_requests_quiescent() {
                    self.companion_drain_failure = Some(crate::companion_receiver::ExecutorDrainFailure::NativeEventLoss);
                }
                self.mapper.terminal = true;
                self.record(PlaybackEvent::Error(mpv_error(
                    PlaybackErrorKind::Protocol,
                    format!("invalid mpv event {event_id}: {message}"),
                    true,
                )));
                self.finish_startup_diagnostics();
            }
            MpvEvent::QueueOverflow => {
                if !self.companion_requests_quiescent() {
                    self.companion_drain_failure = Some(crate::companion_receiver::ExecutorDrainFailure::NativeEventLoss);
                }
                self.mapper.terminal = true;
                self.record(PlaybackEvent::Error(mpv_error(
                    PlaybackErrorKind::Protocol,
                    "mpv event queue overflowed",
                    true,
                )));
                self.finish_startup_diagnostics();
            }
            other => {
                self.cut.follow(&other);
                if matches!(
                    &other,
                    MpvEvent::StartFile { .. }
                        | MpvEvent::Seek
                        | MpvEvent::EndFile(_)
                        | MpvEvent::Shutdown
                ) {
                    self.stereo.reset();
                    if let Some(meter) = self.meter.as_mut() {
                        meter.reset();
                    }
                }
                if matches!(&other, MpvEvent::Seek) {
                    // Loading a saved offset can emit Seek after FileLoaded.
                    // It changes position, not the source whose load/query
                    // handshake is still completing.
                    self.observe_companion_seek_event();
                }
                if matches!(
                    &other,
                    MpvEvent::StartFile { .. }
                        | MpvEvent::EndFile(_)
                        | MpvEvent::Shutdown
                ) {
                    self.advance_backend_control_fence();
                    // Resetting the presentation/coalescer is not a join of a
                    // previously accepted companion seek. Without its exact
                    // completion, retirement remains unresolved for this owner.
                    if !self.companion_seek_requests.is_empty()
                        && self.companion_drain_failure.is_none()
                    {
                        self.companion_drain_failure = Some(crate::companion_receiver::ExecutorDrainFailure::SeekCompletionLost);
                    }
                    self.absolute_seeks.clear();
                }
                self.absolute_seeks.observe(&other);
                self.query_completed_seek();
                if matches!(&other, MpvEvent::FileLoaded) {
                    self.automatic_file_loaded =
                        Some(std::time::Instant::now());
                }
                let startup_complete = matches!(
                    &other,
                    MpvEvent::FileLoaded
                        | MpvEvent::EndFile(_)
                        | MpvEvent::Shutdown
                );
                if matches!(&other, MpvEvent::StartFile { .. }) {
                    self.film_begins();
                }
                let replaced =
                    self.audio_boundary(&other) || self.film_replaces(&other);
                for event in self.mapper.map_event(&other) {
                    if !replaced {
                        self.record(event);
                    }
                }
                if matches!(&other, MpvEvent::PlaybackRestart)
                    && self.mapper.first_restart.is_none()
                    && !replaced
                {
                    self.mapper.first_restart =
                        Some((self.next_sequence, std::time::Instant::now()));
                    // An exact start can leave time-pos unchanged while paused.
                    // Ask once so we don't have to wait for the viewer to play.
                    if self.mapper.paused {
                        self.request_position_sample();
                    }
                }
                if matches!(&other, MpvEvent::FileLoaded) {
                    self.film_opened();
                }
                self.observe_companion_start_event(&other);
                if startup_complete {
                    self.finish_startup_diagnostics();
                }
            }
        }
    }

    fn apply_automatic_tracks(&mut self) {
        let Some(loaded_at) = self.automatic_file_loaded else {
            return;
        };
        let output = self.audio_output.snapshot();
        let channels = output.channels.filter(|_| {
            crate::automatic_tracks::mpv_uses_default_output(
                self.audio_device.as_deref(),
                self.audio_driver.as_deref(),
                self.audio_passthrough,
            )
        });
        let route = crate::automatic_tracks::mpv_route_identity(
            self.audio_device.as_deref(),
            self.audio_driver.as_deref(),
            self.audio_passthrough,
            output.route_id.as_deref(),
        );
        let mut catalog = self.real_tracks();
        crate::automatic_tracks::apply_decoder_capabilities(
            &mut catalog,
            self.audio_decoders.as_ref(),
        );
        if let Some((audio, subtitle)) =
            self.automatic_tracks.decide(&catalog, channels, route)
        {
            if audio != self.snapshot.tracks.selected_audio
                && let Some(native) = audio
                    .as_ref()
                    .and_then(|id| self.mapper.audio_ids.get(id))
                    .copied()
            {
                if let Err(error) = self.submit_property(
                    "aid",
                    MpvNode::Int(native),
                    "automatic audio selection",
                ) {
                    log::warn!("{error}");
                    self.automatic_tracks.retry();
                }
            }
            if subtitle != catalog.selected_subtitle
                && !self.fetch_film_subtitles(subtitle.as_ref())
            {
                let value = subtitle
                    .as_ref()
                    .and_then(|id| self.mapper.subtitle_ids.get(id))
                    .copied()
                    .map(MpvNode::Int)
                    .unwrap_or_else(|| MpvNode::String("no".into()));
                if let Err(error) = self.submit_property(
                    "sid",
                    value,
                    "automatic subtitle selection",
                ) {
                    log::warn!("{error}");
                    self.automatic_tracks.retry();
                }
            }
        }
        // The ordered native command queue applies selections before releasing output.
        if (output.route_id.is_some()
            || loaded_at.elapsed() >= Duration::from_secs(3))
            && (!self.snapshot.tracks.audio.is_empty()
                || !self.snapshot.tracks.subtitles.is_empty()
                || loaded_at.elapsed() >= Duration::from_secs(3))
        {
            self.release_track_preparation();
        }
    }

    fn release_track_preparation(&mut self) {
        let Some(paused) = self.automatic_release_pause.take() else {
            return;
        };
        if let Some((requested, deadline)) = self
            .companion_pause
            .as_ref()
            .and_then(PauseProbe::deferred_request)
        {
            let probe = self
                .companion_pause
                .take()
                .expect("deferred request exists");
            if self
                .submit_companion_pause(probe.correlation, requested, deadline)
                .is_ok()
            {
                return;
            }
            // Expired/cancelled controls never execute after their deadline.
            self.companion_pause_result = Some((probe.correlation, Err(())));
        }
        if let Err(error) = self.submit_property(
            "pause",
            MpvNode::Bool(paused),
            "release track preparation",
        ) {
            log::warn!("{error}");
            self.automatic_release_pause = Some(paused);
            self.automatic_tracks.retry();
        }
    }

    fn handle_property_change(&mut self, change: MpvPropertyChange) {
        self.cut.note_property(&change);
        match change.name.as_str() {
            "audio-device" => {
                self.audio_device = node_string(change.value.as_ref())
            }
            "current-ao" => {
                self.audio_driver = node_string(change.value.as_ref())
            }
            "audio-spdif" => {
                self.audio_passthrough = match change.value.as_ref() {
                    Some(MpvNode::Array(values)) => !values.is_empty(),
                    Some(MpvNode::String(value)) => !value.is_empty(),
                    _ => true,
                }
            }
            "decoder-list" => {
                if let Some(MpvNode::Array(values)) = change.value.as_ref() {
                    self.audio_decoders = Some(
                        values
                            .iter()
                            .filter_map(node_map)
                            .filter_map(|fields| {
                                map_owned_string(fields, "codec")
                            })
                            .collect(),
                    );
                }
            }
            _ => {}
        }
        if change.name == "pause"
            && self.automatic_release_pause.is_some()
            && self.automatic_file_loaded.is_some()
            && self.mapper.paused
            && node_bool(change.value.as_ref()) == Some(false)
        {
            // Native OSC/keyboard controls took ownership after our startup hold.
            // Do not overwrite a subsequent native Pause when tracks become ready.
            self.automatic_release_pause = None;
        }
        if change.name == "pause"
            && node_bool(change.value.as_ref()).is_some_and(|paused| {
                paused != self.mapper.paused
                    && self.companion_pause_expected != Some(paused)
                    && !self.companion_start_expects_pause(paused)
            })
        {
            self.invalidate_companion_start();
            self.advance_backend_control_fence();
        }
        if change.name == "pause"
            && self.companion_pause_expected.is_some_and(|expected| {
                node_bool(change.value.as_ref()) != Some(expected)
            })
        {
            self.invalidate_companion_pause();
        }
        let previous_vo_configured = self.mapper.vo_configured;
        let previous_native_window_id = self.mapper.native_window_id;
        for event in self.mapper.map_property(&change) {
            self.record(event);
        }

        let vo_changed = previous_vo_configured != self.mapper.vo_configured;
        let window_id_changed =
            previous_native_window_id != self.mapper.native_window_id;
        if (change.name == "vo-configured" && vo_changed)
            || (change.name == "window-id" && window_id_changed)
        {
            log::debug!(
                "mpv native-output readiness transition: property={} vo_configured={} native_window_id_observed={} identity_changed={}",
                change.name,
                self.mapper.vo_configured,
                self.mapper.native_window_id.is_some(),
                previous_native_window_id.is_some()
                    && self.mapper.native_window_id.is_some()
                    && window_id_changed,
            );
        }
    }

    /// Retain the real, paused worker and its event stream while a replay
    /// borrows the single presentation surface.
    #[cfg(feature = "mpv-vulkan-composited")]
    pub(crate) fn park_renderer(&mut self) -> bool {
        self.compositor_lease
            .as_mut()
            .is_none_or(|lease| lease.park().is_ok())
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    pub(crate) fn resume_renderer(&mut self) -> bool {
        self.compositor_lease
            .as_mut()
            .is_none_or(|lease| lease.unpark().is_ok())
    }

    /// Begin process shutdown without joining the native owners on Iced's
    /// event loop. Retain the Vulkan lease until actual context destruction.
    pub fn begin_app_shutdown(&mut self) -> Result<(), PlaybackError> {
        self.playing = None;
        self.absolute_seeks.clear();
        if let Some(worker) = self.worker.as_ref() {
            // Stop is queued before revoking render clients. The worker's
            // own ordered shutdown also drains Stop/final events.
            if let Err(error) = worker.command_async(["stop"]) {
                log::warn!("App quit could not queue mpv stop: {error}");
            }
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(lease) = self.compositor_lease.as_mut() {
            lease.detach().map_err(|error| {
                mpv_error(PlaybackErrorKind::Shutdown, error.to_string(), false)
            })?;
        }
        if let Some(worker) = self.worker.as_mut() {
            worker.begin_shutdown().map_err(|error| {
                worker_error(
                    PlaybackErrorKind::Shutdown,
                    "begin app shutdown",
                    error,
                )
            })?;
        }
        Ok(())
    }

    /// Completion witnesses both render-context free and control-owner join;
    /// a submitted shutdown command alone is never sufficient.
    pub fn poll_app_shutdown(&mut self) -> Result<bool, PlaybackError> {
        let Some(worker) = self.worker.as_mut() else {
            return Ok(true);
        };
        let Some(report) = worker.try_finish_shutdown().map_err(|error| {
            worker_error(
                PlaybackErrorKind::Shutdown,
                "poll app shutdown",
                error,
            )
        })?
        else {
            return Ok(false);
        };
        if report.timed_out {
            log::warn!("libmpv stop drain reached its shutdown deadline");
        }
        self.worker.take();
        if let Some(observer) = self.companion_worker_join.take() {
            observer.complete();
        }
        #[cfg(feature = "mpv-vulkan-composited")]
        self.compositor_lease.take();
        self.mapper.terminal = true;
        self.record(PlaybackEvent::StateChanged(PlaybackState::Terminated));
        Ok(true)
    }

    fn shutdown(&mut self) -> Result<(), PlaybackError> {
        self.playing = None;
        self.cut.forget();
        self.automatic_release_pause = None;
        self.automatic_file_loaded = None;
        self.absolute_seeks.clear();
        #[cfg(feature = "mpv-vulkan-composited")]
        let mut compositor_lease = self.compositor_lease.take();
        #[cfg(feature = "mpv-vulkan-composited")]
        if let Some(lease) = compositor_lease.as_mut()
            && let Err(error) = lease.detach()
        {
            log::warn!(
                "could not unregister composited libmpv targets before shutdown: {error}"
            );
        }
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };

        // A receiver Stop/Back must keep Iced serviceable while native teardown
        // joins. The reaper alone publishes the actual worker-join witness.
        if self.background_teardown || self.companion_worker_join.is_some() {
            let result = reap_native_worker(
                worker,
                self.companion_worker_join.take(),
                #[cfg(feature = "mpv-vulkan-composited")]
                compositor_lease,
            );
            self.mapper.terminal = true;
            self.record(PlaybackEvent::StateChanged(PlaybackState::Terminated));
            return result;
        }

        {
            let mut worker = worker;
            let report = worker.shutdown().map_err(|error| {
                worker_error(
                    PlaybackErrorKind::Shutdown,
                    "ordered libmpv shutdown failed",
                    error,
                )
            })?;
            if let Some(observer) = self.companion_worker_join.take() {
                observer.complete();
            }
            for event in worker.drain_events() {
                self.handle_event(event);
            }
            if report.timed_out {
                log::warn!("libmpv stop drain reached its shutdown deadline");
            }
            self.mapper.terminal = true;
            self.record(PlaybackEvent::StateChanged(PlaybackState::Terminated));
            Ok(())
        }
    }

    fn begin_startup_diagnostics(&mut self) -> Result<(), PlaybackError> {
        if !self.logging_policy.startup_verbose_capture {
            return Ok(());
        }
        if self.startup_diagnostics_active {
            return Ok(());
        }
        self.worker()?.set_log_level(MpvLogLevel::Verbose).map_err(
            |error| {
                worker_error(
                    PlaybackErrorKind::Command,
                    "could not enable mpv startup diagnostics",
                    error,
                )
            },
        )?;
        self.startup_diagnostics_active = true;
        Ok(())
    }

    fn finish_startup_diagnostics(&mut self) {
        if !self.startup_diagnostics_active {
            return;
        }
        self.startup_diagnostics_active = false;
        if let Some(worker) = self.worker.as_ref()
            && let Err(error) = worker.set_log_level(self.logging_policy.steady)
        {
            log::warn!(
                "could not restore concise mpv logging after startup diagnostics: {error}"
            );
        }
    }

    fn worker(&self) -> Result<&MpvWorker, PlaybackError> {
        self.worker.as_ref().ok_or_else(|| {
            mpv_error(
                PlaybackErrorKind::Shutdown,
                "libmpv owner has already terminated",
                false,
            )
        })
    }

    fn record(&mut self, mut event: PlaybackEvent) {
        if let PlaybackEvent::SpeedChanged(speed) = &mut event {
            *speed = self.tempo.chosen(*speed);
        }
        if let Some(event) = self.film_event(event) {
            self.publish(event);
        }
    }

    fn publish(&mut self, event: PlaybackEvent) {
        self.observe_companion_control_event(&event);
        if let PlaybackEvent::TracksChanged(catalog) = &event
            && !crate::companion_receiver::same_track_identity(
                catalog,
                &self.snapshot.tracks,
            )
        {
            self.invalidate_companion_pause();
        }
        if matches!(
            event,
            PlaybackEvent::Ended(_)
                | PlaybackEvent::Error(_)
                | PlaybackEvent::Presenter(
                    crate::contract::PresenterEvent::Failure(_)
                )
                | PlaybackEvent::Fallback(_)
        ) {
            self.advance_backend_control_fence();
            self.invalidate_companion_start();
        }
        let sequence = self.next_sequence;
        let Some(next) = sequence.next() else {
            self.snapshot.state = PlaybackState::Failed;
            self.snapshot.last_error = Some(mpv_error(
                PlaybackErrorKind::Protocol,
                "mpv event sequence exhausted",
                false,
            ));
            return;
        };
        self.next_sequence = next;
        let generation = self.snapshot.generation;
        let _ = reduce_event(
            &mut self.snapshot,
            PlaybackEventEnvelope {
                generation,
                sequence,
                event,
            },
        );
    }
}

/// State retained by the native reaper until the libmpv owner has stopped.
///
/// The compositor lease deliberately follows the worker: it owns the Vulkan
/// graph backing raw pointers held by libmpv's render context.
struct NativeMpvReaperState {
    worker: MpvWorker,
    companion_worker_join:
        Option<crate::companion_receiver::worker_join::WorkerJoinObserver>,
    #[cfg(feature = "mpv-vulkan-composited")]
    compositor_lease: Option<MpvVulkanSessionLease>,
}

/// Hand a libmpv owner to a background reaper without dropping its blocking
/// worker on the UI thread. The extra `Arc<Mutex<Option<_>>>` matters on
/// the rare thread-spawn failure path: `Builder::spawn` consumes and drops its
/// closure on the caller, so capturing the worker directly would invoke its
/// blocking `Drop` exactly where it is unsafe.
fn reap_native_worker(
    worker: MpvWorker,
    companion_worker_join: Option<
        crate::companion_receiver::worker_join::WorkerJoinObserver,
    >,
    #[cfg(feature = "mpv-vulkan-composited")] compositor_lease: Option<
        MpvVulkanSessionLease,
    >,
) -> Result<(), PlaybackError> {
    let state = Arc::new(Mutex::new(Some(NativeMpvReaperState {
        worker,
        companion_worker_join,
        #[cfg(feature = "mpv-vulkan-composited")]
        compositor_lease,
    })));
    let reaper_state = Arc::clone(&state);
    let spawn = std::thread::Builder::new()
        .name("ferrex-libmpv-native-reaper".to_string())
        .spawn(move || {
            let mut state = reaper_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .expect("native mpv reaper owns one teardown state");
            let result = state.worker.shutdown();
            if result.is_ok() && let Some(observer) = state.companion_worker_join.take() {
                observer.complete();
            }
            match result {
                Ok(report) if report.timed_out => {
                    log::warn!(
                        "libmpv native stop drain reached its shutdown deadline"
                    );
                }
                Ok(_) => {
                    log::debug!("libmpv native reaper completed native teardown");
                }
                Err(error) => {
                    log::error!(
                        "libmpv native reaper could not complete ordered shutdown: {error}"
                    );
                }
            }
    });

    if let Err(error) = spawn {
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .expect("failed reaper spawn preserves the mpv teardown state");
        let begin_error = state.worker.begin_shutdown().err();

        // `MpvWorker::drop` is intentionally blocking. If no reaper thread can
        // be created, leaking this already-shutting-down handle and its Vulkan
        // lifetime lease is preferable to freezing Iced or invalidating raw
        // pointers still held by the render context. The owner receives the
        // shutdown request and may still finish native teardown once this
        // callback returns.
        std::mem::forget(state);

        let detail = begin_error.map_or_else(
            || format!("could not start the native libmpv reaper: {error}"),
            |begin_error| {
                format!(
                    "could not start the native libmpv reaper ({error}) or begin ordered shutdown ({begin_error})"
                )
            },
        );
        return Err(mpv_error(PlaybackErrorKind::Shutdown, detail, true));
    }

    Ok(())
}

impl Drop for MpvPlaybackAdapter {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[derive(Debug, Default)]
struct MpvEventMapper {
    first_restart: Option<(EventSequence, std::time::Instant)>,
    paused: bool,
    pause_observed: bool,
    buffering: bool,
    paused_for_cache: bool,
    cache_underrun: bool,
    core_idle: bool,
    seeking: bool,
    stopping: bool,
    file_loaded: bool,
    terminal: bool,
    buffer: BufferState,
    received: film::Received,
    /// Bits that come in a second.
    input_rate: Option<u64>,
    listing: film::Listing,
    audio_ids: HashMap<TrackId, i64>,
    subtitle_ids: HashMap<TrackId, i64>,
    chapter_ids: HashMap<ChapterId, i64>,
    current_chapter_id: Option<i64>,
    edition_ids: HashMap<EditionId, i64>,
    current_edition_id: Option<i64>,
    video: Option<VideoParameters>,
    input_video: Option<VideoParameters>,
    output_video: Option<VideoParameters>,
    vo_configured: bool,
    /// Opaque platform window identity. Never log or serialize this value.
    native_window_id: Option<i64>,
    current_vo: Option<String>,
    current_gpu_api: Option<String>,
    current_gpu_context: Option<String>,
    active_video_shader_count: Option<usize>,
    gpu_adapter: Option<String>,
    hardware_decoder: Option<String>,
    hardware_decoder_interop: Option<String>,
    decoder_frame_drop_count: Option<u64>,
    frame_drop_count: Option<u64>,
    mistimed_frame_count: Option<u64>,
    delayed_frame_count: Option<u64>,
    av_sync_seconds: Option<f64>,
    mpv_version: Option<String>,
    ffmpeg_version: Option<String>,
    libplacebo_version: Option<String>,
    compiled_features: Vec<String>,
}

impl MpvEventMapper {
    /// During a paused load mpv can report the requested offset before
    /// decoding a slightly different frame. Park only an observed frame
    /// position, since we must return to that exact position after replay.
    fn story_position_ready(&self, snapshot: &PlaybackSnapshot) -> bool {
        let Some((first, since)) = self.first_restart else {
            return false;
        };
        snapshot
            .last_position_sequence
            .is_some_and(|seq| seq >= first)
            || snapshot.native_sample.as_ref().is_some_and(|sample| {
                sample.requested_at >= since
                    && sample.position == snapshot.position
            })
    }

    fn reset_for_load(&mut self) {
        self.first_restart = None;
        self.buffering = false;
        self.paused_for_cache = false;
        self.cache_underrun = false;
        self.core_idle = true;
        self.seeking = false;
        self.stopping = false;
        self.file_loaded = false;
        self.terminal = false;
        self.buffer = BufferState::default();
        self.received = film::Received::default();
        self.input_rate = None;
        self.listing = film::Listing::default();
        self.audio_ids.clear();
        self.subtitle_ids.clear();
        self.chapter_ids.clear();
        self.current_chapter_id = None;
        self.edition_ids.clear();
        self.current_edition_id = None;
        self.video = None;
        self.input_video = None;
        self.output_video = None;
        self.vo_configured = false;
        self.native_window_id = None;
        self.current_vo = None;
        self.current_gpu_api = None;
        self.current_gpu_context = None;
        self.gpu_adapter = None;
        self.hardware_decoder = None;
        self.hardware_decoder_interop = None;
        self.decoder_frame_drop_count = None;
        self.frame_drop_count = None;
        self.mistimed_frame_count = None;
        self.delayed_frame_count = None;
        self.av_sync_seconds = None;
    }

    fn populate_diagnostics(
        &self,
        diagnostics: &mut PlaybackDiagnosticSnapshot,
    ) {
        diagnostics.versions.mpv = self.mpv_version.clone();
        diagnostics.versions.ffmpeg = self.ffmpeg_version.clone();
        diagnostics.versions.libplacebo = self.libplacebo_version.clone();
        diagnostics.versions.compiled_features = self.compiled_features.clone();
        diagnostics.output.vo_configured = Some(self.vo_configured);
        diagnostics.output.video_output = self.current_vo.clone();
        diagnostics.output.gpu_api = self.current_gpu_api.clone();
        diagnostics.output.gpu_context = self.current_gpu_context.clone();
        diagnostics.output.gpu_adapter = self.gpu_adapter.clone();
        diagnostics.output.hardware_decoder = self.hardware_decoder.clone();
        diagnostics.output.hardware_decoder_interop =
            self.hardware_decoder_interop.clone();
        diagnostics.output.input_video = self.input_video.clone();
        diagnostics.output.output_video = self.output_video.clone();
        diagnostics.output.frames.decoder_dropped =
            self.decoder_frame_drop_count;
        diagnostics.output.frames.output_dropped = self.frame_drop_count;
        diagnostics.output.frames.mistimed = self.mistimed_frame_count;
        diagnostics.output.frames.delayed = self.delayed_frame_count;
        diagnostics.output.frames.av_sync_seconds = self.av_sync_seconds;
        if let Some(configuration) = diagnostics.mpv_configuration.as_mut() {
            configuration.active_video_shader_count =
                self.active_video_shader_count;
        }
    }

    fn observe_log(&mut self, prefix: &str, text: &str) {
        if self.libplacebo_version.is_none()
            && (prefix.contains("libplacebo")
                || text.to_ascii_lowercase().contains("libplacebo"))
        {
            self.libplacebo_version = extract_libplacebo_version(text);
        }
        if self.compiled_features.is_empty() {
            self.compiled_features = parse_compiled_features(text);
        }
        if self.current_gpu_api.is_none() {
            self.current_gpu_api = gpu_api_from_log_prefix(prefix);
        }
        if self.gpu_adapter.is_none() {
            self.gpu_adapter = gpu_adapter_from_log(prefix, text);
        }
    }

    fn map_event(&mut self, event: &MpvEvent) -> Vec<PlaybackEvent> {
        match event {
            MpvEvent::StartFile { .. } => {
                self.reset_for_load();
                vec![
                    PlaybackEvent::StateChanged(PlaybackState::Loading),
                    PlaybackEvent::TracksChanged(TrackCatalog::default()),
                    PlaybackEvent::ChaptersChanged(Vec::new()),
                    PlaybackEvent::ChapterChanged(None),
                    PlaybackEvent::EditionsChanged(Vec::new()),
                    PlaybackEvent::EditionChanged(None),
                    PlaybackEvent::VideoParametersChanged(None),
                    PlaybackEvent::DurationChanged(None),
                ]
            }
            MpvEvent::FileLoaded => {
                self.file_loaded = true;
                vec![PlaybackEvent::StateChanged(self.normal_state())]
            }
            MpvEvent::PropertyChanged(change) => self.map_property(change),
            MpvEvent::Seek => {
                self.seeking = true;
                vec![PlaybackEvent::StateChanged(PlaybackState::Seeking)]
            }
            MpvEvent::PlaybackRestart => {
                self.file_loaded = true;
                self.seeking = false;
                vec![PlaybackEvent::StateChanged(self.normal_state())]
            }
            MpvEvent::EndFile(end) => {
                self.file_loaded = false;
                self.seeking = false;
                self.buffering = false;
                self.stopping = false;
                self.terminal = true;
                match end.reason {
                    MpvEndFileReason::Eof => {
                        vec![PlaybackEvent::Ended(EndReason::Eof)]
                    }
                    MpvEndFileReason::Stop => {
                        vec![PlaybackEvent::Ended(EndReason::Stopped)]
                    }
                    MpvEndFileReason::Redirect => {
                        vec![PlaybackEvent::Ended(EndReason::Replaced)]
                    }
                    MpvEndFileReason::Quit => {
                        vec![PlaybackEvent::Ended(EndReason::Closed)]
                    }
                    MpvEndFileReason::Unknown(_) => {
                        vec![PlaybackEvent::Ended(EndReason::BackendTerminated)]
                    }
                    MpvEndFileReason::Error => {
                        let code = end.error.map(|error| i64::from(error.code));
                        let (kind, message) = match code {
                            Some(NO_AUDIO_OUTPUT) => (
                                PlaybackErrorKind::BackendInitialization,
                                "No sound output could be opened. Check the sound settings of this computer.",
                            ),
                            Some(NOTHING_TO_PLAY) => (
                                PlaybackErrorKind::UnsupportedMedia,
                                "This file contains nothing that can be played.",
                            ),
                            _ => (
                                PlaybackErrorKind::UnsupportedMedia,
                                "mpv playback ended with a native media error",
                            ),
                        };
                        let mut error = mpv_error(kind, message, true);
                        error.code = code;
                        vec![PlaybackEvent::Error(error)]
                    }
                }
            }
            MpvEvent::Idle if !self.terminal => {
                self.file_loaded = false;
                vec![PlaybackEvent::StateChanged(PlaybackState::Idle)]
            }
            MpvEvent::Idle => Vec::new(),
            MpvEvent::Shutdown if self.terminal => Vec::new(),
            MpvEvent::Shutdown => {
                self.terminal = true;
                vec![PlaybackEvent::Ended(EndReason::BackendTerminated)]
            }
            MpvEvent::VideoReconfigured
            | MpvEvent::AudioReconfigured
            | MpvEvent::Tick
            | MpvEvent::Unknown { .. }
            | MpvEvent::Log(_)
            | MpvEvent::AsyncReply(_)
            | MpvEvent::Frame(_)
            | MpvEvent::UnmatchedAsyncReply { .. }
            | MpvEvent::ClientMessage(_)
            | MpvEvent::QueueOverflow
            | MpvEvent::Hook(_)
            | MpvEvent::ProtocolError { .. } => Vec::new(),
        }
    }

    fn map_property(
        &mut self,
        change: &MpvPropertyChange,
    ) -> Vec<PlaybackEvent> {
        match change.name.as_str() {
            "pause" => {
                if let Some(paused) = node_bool(change.value.as_ref()) {
                    self.paused = paused;
                    self.pause_observed = true;
                    if self.file_loaded && !self.terminal {
                        return vec![PlaybackEvent::StateChanged(
                            self.normal_state(),
                        )];
                    }
                }
                Vec::new()
            }
            // libmpv can clear both properties as it unloads the file
            // in the same event batch as EndFile. Preserve the terminal
            // clock until StartFile resets the duration.
            "time-pos" | "duration" if self.terminal => Vec::new(),
            "time-pos" => node_nonnegative_f64(change.value.as_ref())
                .and_then(duration_from_seconds)
                .map(PlaybackEvent::PositionChanged)
                .into_iter()
                .collect(),
            "duration" => vec![PlaybackEvent::DurationChanged(
                node_nonnegative_f64(change.value.as_ref())
                    .and_then(duration_from_seconds),
            )],
            "paused-for-cache" => {
                if let Some(paused_for_cache) = node_bool(change.value.as_ref())
                {
                    self.paused_for_cache = paused_for_cache;
                    self.buffering =
                        self.paused_for_cache || self.cache_underrun;
                    self.buffer.buffering = self.buffering;
                    let mut events =
                        vec![PlaybackEvent::BufferChanged(self.buffer.clone())];
                    if self.file_loaded && !self.terminal {
                        events.push(PlaybackEvent::StateChanged(
                            self.normal_state(),
                        ));
                    }
                    events
                } else {
                    Vec::new()
                }
            }
            "cache-buffering-state" => {
                self.buffer.percentage = node_f64(change.value.as_ref())
                    .filter(|value| value.is_finite())
                    .map(|value| (value / 100.0).clamp(0.0, 1.0));
                vec![PlaybackEvent::BufferChanged(self.buffer.clone())]
            }
            "demuxer-cache-duration" => {
                self.buffer.cached_duration =
                    node_nonnegative_f64(change.value.as_ref())
                        .and_then(duration_from_seconds);
                vec![PlaybackEvent::BufferChanged(self.buffer.clone())]
            }
            "demuxer-cache-state" => {
                if let Some(fields) = change.value.as_ref().and_then(node_map) {
                    self.buffer.cached_duration =
                        map_f64(fields, "cache-duration")
                            .and_then(duration_from_seconds);
                    let rate = map_i64(fields, "raw-input-rate")
                        .and_then(|bytes| u64::try_from(bytes).ok());
                    self.input_rate = rate.map(|bytes| bytes * 8);
                    let now = std::time::Instant::now();
                    self.received.note(now, rate.unwrap_or_default());
                    if let Some(underrun) = map_bool(fields, "underrun") {
                        self.cache_underrun = underrun;
                        self.buffering =
                            self.paused_for_cache || self.cache_underrun;
                        self.buffer.buffering = self.buffering;
                    }
                } else {
                    self.buffer.cached_duration = None;
                    self.input_rate = None;
                }
                let mut events =
                    vec![PlaybackEvent::BufferChanged(self.buffer.clone())];
                if self.file_loaded && !self.terminal {
                    events
                        .push(PlaybackEvent::StateChanged(self.normal_state()));
                }
                events
            }
            "core-idle" => {
                if let Some(core_idle) = node_bool(change.value.as_ref()) {
                    self.core_idle = core_idle;
                }
                Vec::new()
            }
            "seeking" => {
                if let Some(seeking) = node_bool(change.value.as_ref()) {
                    self.seeking = seeking;
                    if self.file_loaded && !self.terminal {
                        return vec![PlaybackEvent::StateChanged(
                            self.normal_state(),
                        )];
                    }
                }
                Vec::new()
            }
            // End-file is the authoritative terminal event. Keeping these
            // observations still exposes state and catches future reducer use.
            "eof-reached" => Vec::new(),
            "idle-active" => {
                if node_bool(change.value.as_ref()) == Some(true)
                    && !self.terminal
                {
                    self.file_loaded = false;
                    vec![PlaybackEvent::StateChanged(PlaybackState::Idle)]
                } else {
                    Vec::new()
                }
            }
            "track-list" => {
                let (catalog, audio_ids, subtitle_ids, selected_video_codec) =
                    parse_track_list(change.value.as_ref());
                self.listing = film::Listing::new(change.value.as_ref());
                self.audio_ids = audio_ids;
                self.subtitle_ids = subtitle_ids;
                if let Some(codec) = selected_video_codec {
                    let video =
                        self.video.get_or_insert_with(VideoParameters::default);
                    video.codec = Some(codec.clone());
                    let input = self
                        .input_video
                        .get_or_insert_with(VideoParameters::default);
                    input.codec = Some(codec);
                }
                let mut events = vec![PlaybackEvent::TracksChanged(catalog)];
                if self.video.is_some() {
                    events.push(PlaybackEvent::VideoParametersChanged(
                        self.video.clone(),
                    ));
                }
                events
            }
            "chapter-list" => {
                let (chapters, chapter_ids) =
                    parse_chapters(change.value.as_ref());
                self.chapter_ids = chapter_ids;
                vec![
                    PlaybackEvent::ChaptersChanged(chapters),
                    PlaybackEvent::ChapterChanged(self.current_chapter()),
                ]
            }
            "chapter" => {
                self.current_chapter_id = node_i64(change.value.as_ref())
                    .filter(|native_id| *native_id >= 0);
                vec![PlaybackEvent::ChapterChanged(self.current_chapter())]
            }
            "edition-list" => {
                let (editions, edition_ids) =
                    parse_editions(change.value.as_ref());
                if self.current_edition_id.is_none() {
                    self.current_edition_id = editions
                        .iter()
                        .find(|edition| edition.is_default)
                        .and_then(|edition| edition_ids.get(&edition.id))
                        .copied();
                }
                self.edition_ids = edition_ids;
                vec![
                    PlaybackEvent::EditionsChanged(editions),
                    PlaybackEvent::EditionChanged(self.current_edition()),
                ]
            }
            "edition" => {
                if let Some(native_id) = node_i64(change.value.as_ref())
                    .filter(|native_id| *native_id >= 0)
                {
                    self.current_edition_id = Some(native_id);
                } else if self.edition_ids.is_empty() {
                    self.current_edition_id = None;
                }
                vec![PlaybackEvent::EditionChanged(self.current_edition())]
            }
            "video-params" => {
                self.input_video = parse_video_parameters(
                    change.value.as_ref(),
                    self.input_video.take(),
                );
                self.video = parse_video_parameters(
                    change.value.as_ref(),
                    self.video.take(),
                );
                vec![PlaybackEvent::VideoParametersChanged(self.video.clone())]
            }
            "video-out-params" => {
                self.output_video = parse_video_parameters(
                    change.value.as_ref(),
                    self.output_video.take(),
                );
                self.video = parse_video_parameters(
                    change.value.as_ref(),
                    self.video.take(),
                );
                vec![PlaybackEvent::VideoParametersChanged(self.video.clone())]
            }
            "vo-configured" => {
                self.vo_configured =
                    node_bool(change.value.as_ref()).unwrap_or(false);
                Vec::new()
            }
            "window-id" => {
                self.native_window_id =
                    node_i64(change.value.as_ref()).filter(|value| *value > 0);
                Vec::new()
            }
            "current-vo" => {
                self.current_vo = node_string(change.value.as_ref());
                Vec::new()
            }
            "current-gpu-context" => {
                self.current_gpu_context = node_string(change.value.as_ref());
                if self.current_gpu_api.is_none() {
                    self.current_gpu_api = self
                        .current_gpu_context
                        .as_deref()
                        .and_then(gpu_api_from_context);
                }
                Vec::new()
            }
            "mpv-version" => {
                self.mpv_version = node_string(change.value.as_ref());
                Vec::new()
            }
            "ffmpeg-version" => {
                self.ffmpeg_version = node_string(change.value.as_ref());
                Vec::new()
            }
            "hwdec-current" => {
                let decoder = node_string(change.value.as_ref());
                #[cfg(target_os = "macos")]
                log::info!(
                    "FERREX_VIDEO event=decoder hwdec={}",
                    decoder.as_deref().unwrap_or("none")
                );
                self.hardware_decoder = decoder.clone();
                if decoder.is_some() || self.video.is_some() {
                    let video =
                        self.video.get_or_insert_with(VideoParameters::default);
                    video.hardware_decoder = decoder.clone();
                    let input = self
                        .input_video
                        .get_or_insert_with(VideoParameters::default);
                    input.hardware_decoder = decoder;
                    vec![PlaybackEvent::VideoParametersChanged(
                        self.video.clone(),
                    )]
                } else {
                    Vec::new()
                }
            }
            "hwdec-interop" => {
                self.hardware_decoder_interop =
                    node_string(change.value.as_ref());
                Vec::new()
            }
            "frame-drop-count" => {
                self.frame_drop_count =
                    node_nonnegative_u64(change.value.as_ref());
                Vec::new()
            }
            "decoder-frame-drop-count" => {
                self.decoder_frame_drop_count =
                    node_nonnegative_u64(change.value.as_ref());
                Vec::new()
            }
            "mistimed-frame-count" => {
                self.mistimed_frame_count =
                    node_nonnegative_u64(change.value.as_ref());
                Vec::new()
            }
            "vo-delayed-frame-count" => {
                self.delayed_frame_count =
                    node_nonnegative_u64(change.value.as_ref());
                Vec::new()
            }
            "avsync" => {
                self.av_sync_seconds = node_f64(change.value.as_ref())
                    .filter(|value| value.is_finite());
                Vec::new()
            }
            "volume" => node_f64(change.value.as_ref())
                .filter(|value| value.is_finite())
                .map(|value| PlaybackEvent::VolumeChanged(value / 100.0))
                .into_iter()
                .collect(),
            "mute" => node_bool(change.value.as_ref())
                .map(PlaybackEvent::MutedChanged)
                .into_iter()
                .collect(),
            "speed" => node_f64(change.value.as_ref())
                .filter(|value| value.is_finite() && *value > 0.0)
                .map(PlaybackEvent::SpeedChanged)
                .into_iter()
                .collect(),
            "fullscreen" => node_bool(change.value.as_ref())
                .map(PlaybackEvent::FullscreenChanged)
                .into_iter()
                .collect(),
            "glsl-shaders" => {
                self.active_video_shader_count = match change.value.as_ref() {
                    Some(MpvNode::Array(shaders))
                        if shaders.iter().all(|shader| {
                            matches!(shader, MpvNode::String(_))
                        }) =>
                    {
                        Some(shaders.len())
                    }
                    Some(MpvNode::String(shaders)) if shaders.is_empty() => {
                        Some(0)
                    }
                    Some(MpvNode::Null) => Some(0),
                    _ => None,
                };
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn current_chapter(&self) -> Option<ChapterId> {
        let native_id = self.current_chapter_id?;
        self.chapter_ids.iter().find_map(|(id, candidate)| {
            (*candidate == native_id).then(|| id.clone())
        })
    }

    fn current_edition(&self) -> Option<EditionId> {
        let native_id = self.current_edition_id?;
        self.edition_ids.iter().find_map(|(id, candidate)| {
            (*candidate == native_id).then(|| id.clone())
        })
    }

    fn normal_state(&self) -> PlaybackState {
        if self.stopping {
            PlaybackState::Stopping
        } else if self.seeking {
            PlaybackState::Seeking
        } else if self.paused {
            // Explicit user pause takes precedence over cache state so the
            // backend-neutral play/pause toggle retains the correct intent.
            PlaybackState::Paused
        } else if self.buffering {
            PlaybackState::Buffering
        } else {
            PlaybackState::Playing
        }
    }
}

fn build_external_subtitle_command(
    source: &PlaybackFilePath,
    select: bool,
) -> Result<Vec<String>, PlaybackError> {
    let path = local_path_argument("external subtitle path", source)?;
    let mut command = vec![
        "sub-add".to_string(),
        catalog_interval(&path, source.1.as_ref().and_then(|v| v.2)),
        if select { "select" } else { "auto" }.to_string(),
    ];
    if let Some((title, language, _)) = &source.1 {
        command.push(validate_extension_text("subtitle name", title, 256)?);
        command.push(validate_extension_text(
            "subtitle language",
            language,
            32,
        )?);
    }
    Ok(command)
}

fn build_apply_profile_command(
    profile: &VideoProfileName,
) -> Result<Vec<String>, PlaybackError> {
    let name =
        validate_extension_text("video profile name", profile.as_str(), 256)?;
    Ok(vec!["apply-profile".to_string(), name, "apply".to_string()])
}

fn build_shader_commands(
    shaders: &[PlaybackFilePath],
) -> Result<Vec<Vec<String>>, PlaybackError> {
    if shaders.is_empty() {
        return Ok(vec![vec![
            "change-list".to_string(),
            "glsl-shaders".to_string(),
            "clr".to_string(),
            String::new(),
        ]]);
    }

    shaders
        .iter()
        .enumerate()
        .map(|(index, path)| {
            Ok(vec![
                "change-list".to_string(),
                "glsl-shaders".to_string(),
                if index == 0 { "set" } else { "append" }.to_string(),
                local_path_argument("video shader path", path)?,
            ])
        })
        .collect()
}

fn build_screenshot_command(
    output: &PlaybackFilePath,
    mode: PlaybackScreenshotMode,
) -> Result<Vec<String>, PlaybackError> {
    let mode = match mode {
        PlaybackScreenshotMode::VideoOnly => "video",
        PlaybackScreenshotMode::VideoWithSubtitles => "subtitles",
        PlaybackScreenshotMode::Window => "window",
    };
    Ok(vec![
        "screenshot-to-file".to_string(),
        local_path_argument("screenshot output path", output)?,
        mode.to_string(),
    ])
}

fn local_path_argument(
    category: &'static str,
    path: &PlaybackFilePath,
) -> Result<String, PlaybackError> {
    let Some(path) = path.as_path().to_str() else {
        return Err(mpv_error(
            PlaybackErrorKind::Command,
            format!("{category} must be valid Unicode for libmpv"),
            false,
        ));
    };
    validate_extension_text(category, path, 32 * 1024)
}

fn validate_extension_text(
    category: &'static str,
    value: &str,
    maximum_bytes: usize,
) -> Result<String, PlaybackError> {
    if value.is_empty() {
        return Err(mpv_error(
            PlaybackErrorKind::Command,
            format!("{category} must not be empty"),
            false,
        ));
    }
    if value.len() > maximum_bytes {
        return Err(mpv_error(
            PlaybackErrorKind::Command,
            format!("{category} exceeds the supported length"),
            false,
        ));
    }
    if value.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
        return Err(mpv_error(
            PlaybackErrorKind::Command,
            format!("{category} contains a forbidden control character"),
            false,
        ));
    }
    Ok(value.to_string())
}

#[cfg(test)]
fn build_load_command(
    source: &PlaybackSource,
    start: Duration,
) -> Result<MpvNode, PlaybackError> {
    build_load_command_with_preferences(source, start, &Default::default())
}
fn build_load_command_with_preferences(
    source: &PlaybackSource,
    start: Duration,
    preferences: &crate::companion_receiver::selected_start::NativeStartPreferences,
) -> Result<MpvNode, PlaybackError> {
    let mut options = Vec::new();
    options.push((
        "pause".into(),
        MpvNode::String(if preferences.paused { "yes" } else { "no" }.into()),
    ));
    let locale = source.playback_defaults().and_then(|d| d.language.as_ref());
    for (name, language) in [
        (
            "alang",
            preferences
                .audio_language
                .as_ref()
                .or_else(|| {
                    source
                        .track_intent()
                        .and_then(|i| i.audio_language.as_ref())
                })
                .or(locale),
        ),
        (
            "slang",
            preferences
                .subtitle_language
                .as_ref()
                .or_else(|| {
                    source
                        .track_intent()
                        .and_then(|i| i.subtitle_language.as_ref())
                })
                .or(locale),
        ),
    ] {
        if let Some(language) = language.and_then(|value| {
            ferrex_presentation::track_selection::normalize_language_tag(value)
        }) {
            options.push((name.into(), MpvNode::String(language)));
        }
    }
    if preferences.subtitles_disabled || source.playback_defaults().is_some() {
        options.push(("sid".into(), MpvNode::String("no".into())));
    }
    if start > Duration::ZERO {
        options.push((
            "start".to_string(),
            MpvNode::String(start.as_secs_f64().to_string()),
        ));
    }
    if let Some(title) = source.title() {
        validate_single_line("media title", title)?;
        options.push((
            "force-media-title".to_string(),
            MpvNode::String(title.to_string()),
        ));
    }

    if source.audio_only() {
        if let Some(clock) = source.aac_clock {
            // Keep the priming packet. Expanding a simple edit into a
            // packet index drops its overlap on the first cold open.
            // We still honor the media offset and sample-accurate end.
            options.push((
                "demuxer-lavf-o".into(),
                MpvNode::String("advanced_editlist=0".into()),
            ));
            // mpv excludes samples at and beyond the stop point. Place the
            // stop strictly between sample indices to absorb rounding on
            // the container and player clocks, including on a resumed play.
            let end = (clock.frames as f64 + 0.5) / f64::from(clock.rate);
            options.push(("end".into(), MpvNode::String(format!("{end:.12}"))));
        }
        let bands = meter::layout(source);
        if let Some([red, green, blue]) =
            source.spectrum.filter(|_| bands.is_none())
        {
            // Preserve the source layout for surround and unknown audio.
            // The video graph can render these but cannot run gaplessly.
            // FFmpeg draws a channel without a color of its own in white.
            let bars =
                vec![format!("0x{red:02X}{green:02X}{blue:02X}"); 8].join("|");
            let graph = format!(
                "[aid1]asplit=2[ao][samples];[samples]showfreqs=s=1280x540:r=30:mode=bar:ascale=cbrt:fscale=log:win_size=4096:averaging=3:colors={bars},format=yuv420p[vo]"
            );
            options.push(("lavfi-complex".into(), MpvNode::String(graph)));
        } else {
            if let Some(layout) = bands {
                options
                    .push(("af".into(), MpvNode::String(meter::graph(layout))));
            }
            options.push(("vid".into(), MpvNode::String("no".into())));
            options
                .push(("gapless-audio".into(), MpvNode::String("weak".into())));
            options.push((
                "prefetch-playlist".into(),
                MpvNode::String("yes".into()),
            ));
        }
        options.push(("audio-display".into(), MpvNode::String("no".into())));
        let mode = music_gain::mode_name(source.music_gain);
        options.push(("replaygain".into(), MpvNode::String(mode.into())));
        options.push(("replaygain-clip".into(), MpvNode::String("no".into())));
    }
    if matches!(source.uri().scheme(), "http" | "https") {
        let mut protocol = PATIENT_HTTP.to_owned();
        if source.is_direct_bridge() {
            // The empty AVOption is significant: mpv's empty http-proxy option
            // alone leaves FFmpeg free to use the environment's http_proxy.
            protocol.push_str(",http_proxy=");
        }
        options.push(("stream-lavf-o".into(), MpvNode::String(protocol)));
        let reserve = MpvNode::String(
            if source.broadcast { "1" } else { RESERVE }.into(),
        );
        if source.broadcast {
            // A broadcast is a continuous HLS presentation. If mpv opens
            // the index as an ordinary M3U, each segment becomes a separate
            // file, resetting the playback clock and per-file pause state.
            options.push(("demuxer".into(), MpvNode::String("lavf".into())));
            options.push((
                "demuxer-lavf-format".into(),
                MpvNode::String("hls".into()),
            ));
            // Read from the cursor selected on the server, including the
            // beginning of an event. Never give a playlist a local protocol.
            const PROTOCOLS: &str = "http,https,tcp,tls";
            // The value contains commas. Use mpv's byte-count syntax so
            // the whole list reaches the demuxer as one AVOption.
            let mut hls = format!(
                "live_start_index=0,protocol_whitelist=%{}%{PROTOCOLS}",
                PROTOCOLS.len()
            );
            if source.is_direct_bridge() {
                hls.push_str(",http_proxy=");
            }
            options.push(("demuxer-lavf-o".into(), MpvNode::String(hls)));
            options.push((
                "demuxer-readahead-secs".into(),
                MpvNode::String("12".into()),
            ));
        }
        options.push(("cache-pause-wait".into(), reserve));
    }
    let form = source.film().map(|film| film.start());
    if let Some(form) = form.filter(|form| form.stream.is_some()) {
        let mut option = |name: &str, value: &str| {
            options.push((name.into(), MpvNode::String(value.into())));
        };
        option("hr-seek-demuxer-offset", STREAM_LEAD);
        option("demuxer-lavf-o", WITHOUT_DELAY);
        if form.connection.is_some() {
            // On a slow connection it would run out right after the start.
            option("cache-pause-initial", "yes");
        }
    }
    let mut headers = Vec::new();
    for header in source.headers() {
        validate_header_name(&header.name)?;
        let value = header.value.expose_secret();
        validate_single_line("HTTP header value", value)?;
        headers.push(format!("{}: {value}", header.name));
    }
    if !source.cookies().is_empty() {
        let mut cookies = Vec::new();
        for cookie in source.cookies() {
            validate_cookie_name(&cookie.name)?;
            let value = cookie.value.expose_secret();
            validate_single_line("cookie value", value)?;
            cookies.push(format!("{}={value}", cookie.name));
        }
        headers.push(format!("Cookie: {}", cookies.join("; ")));
    }
    if !headers.is_empty() {
        options.push((
            "http-header-fields".to_string(),
            MpvNode::String(encode_mpv_string_list(&headers)),
        ));
    }

    Ok(MpvNode::Array(vec![
        MpvNode::String("loadfile".to_string()),
        MpvNode::String(catalog_video_address(source)),
        MpvNode::String("replace".to_string()),
        MpvNode::Int(-1),
        MpvNode::Map(options),
    ]))
}

/// A single EDL track gives mpv an episode-relative playback clock,
/// including seeks, subtitles and EOF. Length-prefix the complete URL so
/// no punctuation in it can add another source or alter a boundary.
fn catalog_video_address(source: &PlaybackSource) -> String {
    catalog_interval(source.uri().as_str(), source.video_interval)
}

fn catalog_interval(uri: &str, interval: Option<(u64, u64)>) -> String {
    if let Some((start, duration)) = interval {
        format!(
            "edl://%{}%{},start={}.{:03},length={}.{:03}",
            uri.len(),
            uri,
            start / 1000,
            start % 1000,
            duration / 1000,
            duration % 1000
        )
    } else {
        uri.to_owned()
    }
}

fn encode_mpv_string_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| value.replace('\\', "\\\\").replace(',', "\\,"))
        .collect::<Vec<_>>()
        .join(",")
}

fn validate_header_name(name: &str) -> Result<(), PlaybackError> {
    if name.is_empty()
        || !name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
    {
        return Err(mpv_error(
            PlaybackErrorKind::InvalidSource,
            "HTTP header name is not a valid token",
            false,
        ));
    }
    Ok(())
}

fn validate_cookie_name(name: &str) -> Result<(), PlaybackError> {
    if name.is_empty()
        || name.bytes().any(|byte| {
            byte.is_ascii_control()
                || matches!(byte, b' ' | b'\t' | b'=' | b';' | b',')
        })
    {
        return Err(mpv_error(
            PlaybackErrorKind::InvalidSource,
            "cookie name contains an invalid character",
            false,
        ));
    }
    Ok(())
}

fn validate_single_line(
    category: &'static str,
    value: &str,
) -> Result<(), PlaybackError> {
    if value.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
        return Err(mpv_error(
            PlaybackErrorKind::InvalidSource,
            format!("{category} contains a forbidden control character"),
            false,
        ));
    }
    Ok(())
}

struct MpvSourceRedactor {
    source_values: Vec<Zeroizing<String>>,
    local_values: Vec<Zeroizing<String>>,
}

impl MpvSourceRedactor {
    const MAX_LOCAL_VALUES: usize = 4_096;

    fn empty() -> Self {
        Self {
            source_values: Vec::new(),
            local_values: Vec::new(),
        }
    }

    fn new(source: &PlaybackSource) -> Self {
        let mut source_values = Vec::new();
        source_values.push(Zeroizing::new(source.uri().as_str().to_string()));
        if let Some(password) = source.uri().password()
            && !password.is_empty()
        {
            source_values.push(Zeroizing::new(password.to_string()));
        }
        for (_, value) in source.uri().query_pairs() {
            if !value.is_empty() {
                source_values.push(Zeroizing::new(value.into_owned()));
            }
        }
        source_values.extend(
            source
                .headers()
                .iter()
                .map(|header| {
                    Zeroizing::new(header.value.expose_secret().to_string())
                })
                .chain(source.cookies().iter().map(|cookie| {
                    Zeroizing::new(cookie.value.expose_secret().to_string())
                }))
                .filter(|value| !value.is_empty()),
        );
        Self {
            source_values,
            local_values: Vec::new(),
        }
    }

    fn replace_source(&mut self, source: &PlaybackSource) {
        // Runtime profiles and shader options survive replacement loads. Keep
        // their redactions, and retain prior source values because end-file
        // logs copied after `loadfile replace` may still mention the old URI.
        let mut values = Self::new(source).source_values;
        for previous in std::mem::take(&mut self.source_values) {
            if !values
                .iter()
                .any(|current| current.as_str() == previous.as_str())
            {
                values.push(previous);
            }
        }
        self.source_values = values;
    }

    fn remember_local_values<'a>(
        &mut self,
        values: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), PlaybackError> {
        let mut additions = Vec::new();
        for value in values {
            if value.is_empty()
                || self
                    .source_values
                    .iter()
                    .chain(&self.local_values)
                    .any(|existing| existing.as_str() == value)
                || additions.contains(&value)
            {
                continue;
            }
            additions.push(value);
        }
        if self.local_values.len() + additions.len() > Self::MAX_LOCAL_VALUES {
            return Err(mpv_error(
                PlaybackErrorKind::Command,
                "local extension redaction capacity exhausted; restart playback before submitting more distinct paths",
                false,
            ));
        }
        self.local_values.extend(
            additions
                .into_iter()
                .map(|value| Zeroizing::new(value.to_string())),
        );
        Ok(())
    }

    fn redact(&self, input: &str) -> String {
        let mut output = input.to_string();
        for value in self.source_values.iter().chain(&self.local_values) {
            output = output.replace(value.as_str(), "<redacted>");
        }
        redact_playback_url(&output)
    }
}

fn parse_track_list(
    value: Option<&MpvNode>,
) -> (
    TrackCatalog,
    HashMap<TrackId, i64>,
    HashMap<TrackId, i64>,
    Option<String>,
) {
    let Some(MpvNode::Array(tracks)) = value else {
        return (
            TrackCatalog::default(),
            HashMap::new(),
            HashMap::new(),
            None,
        );
    };

    let mut catalog = TrackCatalog::default();
    let mut audio_ids = HashMap::new();
    let mut subtitle_ids = HashMap::new();
    let mut occurrences = HashMap::<String, usize>::new();
    let mut selected_video_codec = None;

    for track in tracks {
        let Some(fields) = node_map(track) else {
            continue;
        };
        let Some(native_id) = map_i64(fields, "id") else {
            continue;
        };
        let kind = map_str(fields, "type").unwrap_or_default();
        let title = map_owned_string(fields, "title");
        let language = map_owned_string(fields, "lang");
        let codec = map_owned_string(fields, "codec");
        let selected = map_bool(fields, "selected").unwrap_or(false);
        let source_id = map_i64(fields, "src-id");

        if kind == "video" {
            if selected {
                selected_video_codec = codec;
            }
            continue;
        }
        if kind != "audio" && kind != "sub" {
            continue;
        }

        let base = format!(
            "mpv:{kind}:{}:{}:{}:{}",
            source_id
                .map_or_else(|| "src-_".to_string(), |id| format!("src-{id}")),
            identity_component(language.as_deref()),
            identity_component(title.as_deref()),
            identity_component(codec.as_deref()),
        );
        let occurrence = occurrences.entry(base.clone()).or_default();
        let id = TrackId::new(format!("{base}#{occurrence}"));
        *occurrence += 1;

        if kind == "audio" {
            audio_ids.insert(id.clone(), native_id);
            if selected {
                catalog.selected_audio = Some(id.clone());
            }
            catalog.audio.push(AudioTrack {
                role: if map_bool(fields, "commentary").unwrap_or(false) { ferrex_presentation::track_selection::AudioTrackRole::Commentary }
                    else if map_bool(fields, "visual-impaired").unwrap_or(false) { ferrex_presentation::track_selection::AudioTrackRole::Description }
                    else { Default::default() },
                playable: true,
                id,
                title,
                language,
                codec,
                channels: map_i64(fields, "demux-channel-count")
                    .or_else(|| map_i64(fields, "audio-channels"))
                    .and_then(|value| u16::try_from(value).ok()),
                sample_rate: map_i64(fields, "demux-samplerate")
                    .and_then(|value| u32::try_from(value).ok()),
                is_default: map_bool(fields, "default").unwrap_or(false),
                is_forced: map_bool(fields, "forced").unwrap_or(false),
            });
        } else {
            subtitle_ids.insert(id.clone(), native_id);
            let is_primary = map_i64(fields, "main-selection")
                .is_none_or(|selection| selection == 0);
            if selected && is_primary {
                catalog.selected_subtitle = Some(id.clone());
            }
            let subtitle_kind = subtitle_kind(codec.as_deref());
            catalog.subtitles.push(SubtitleTrack {
                hearing_impaired: map_bool(fields, "hearing-impaired")
                    .unwrap_or(false),
                playable: true,
                id,
                title,
                language,
                codec,
                kind: subtitle_kind,
                is_default: map_bool(fields, "default").unwrap_or(false),
                is_forced: map_bool(fields, "forced").unwrap_or(false),
                is_external: map_bool(fields, "external").unwrap_or(false),
            });
        }
    }

    (catalog, audio_ids, subtitle_ids, selected_video_codec)
}

fn parse_chapters(
    value: Option<&MpvNode>,
) -> (Vec<Chapter>, HashMap<ChapterId, i64>) {
    let Some(MpvNode::Array(chapters)) = value else {
        return (Vec::new(), HashMap::new());
    };
    let mut parsed = chapters
        .iter()
        .enumerate()
        .filter_map(|(native_index, chapter)| {
            let native_index = i64::try_from(native_index).ok()?;
            let fields = node_map(chapter)?;
            let seconds = map_f64(fields, "time")?;
            let start = duration_from_seconds(seconds)?;
            Some((native_index, map_owned_string(fields, "title"), start))
        })
        .collect::<Vec<_>>();
    parsed.sort_by_key(|(_, _, start)| *start);

    let mut native_ids = HashMap::new();
    let chapters = parsed
        .iter()
        .enumerate()
        .map(|(sorted_index, (native_index, title, start))| {
            // The public identity follows presentation order and timestamp;
            // the separate map retains mpv's native list index for commands.
            let id = ChapterId::new(format!(
                "mpv:chapter:{sorted_index}:{}",
                start.as_millis()
            ));
            native_ids.insert(id.clone(), *native_index);
            Chapter {
                id,
                title: title.clone(),
                start: *start,
                end: parsed.get(sorted_index + 1).map(|(_, _, start)| *start),
            }
        })
        .collect();
    (chapters, native_ids)
}

fn parse_editions(
    value: Option<&MpvNode>,
) -> (Vec<Edition>, HashMap<EditionId, i64>) {
    let Some(MpvNode::Array(editions)) = value else {
        return (Vec::new(), HashMap::new());
    };
    let mut native_ids = HashMap::new();
    let editions = editions
        .iter()
        .filter_map(|edition| {
            let fields = node_map(edition)?;
            let native_id = map_i64(fields, "id")?;
            let id = EditionId::new(format!("mpv:edition:{native_id}"));
            native_ids.insert(id.clone(), native_id);
            Some(Edition {
                id,
                title: map_owned_string(fields, "title"),
                is_default: map_bool(fields, "default").unwrap_or(false),
            })
        })
        .collect();
    (editions, native_ids)
}

fn parse_video_parameters(
    value: Option<&MpvNode>,
    previous: Option<VideoParameters>,
) -> Option<VideoParameters> {
    let fields = value.and_then(node_map)?;
    let mut video = previous.unwrap_or_default();
    video.width =
        map_i64(fields, "w").and_then(|value| u32::try_from(value).ok());
    video.height =
        map_i64(fields, "h").and_then(|value| u32::try_from(value).ok());
    video.pixel_format = map_owned_string(fields, "pixelformat")
        .or_else(|| map_owned_string(fields, "hw-pixelformat"));
    video.bit_depth = video
        .pixel_format
        .as_deref()
        .and_then(pixel_format_bit_depth);
    video.color_primaries = map_owned_string(fields, "primaries");
    video.color_transfer = map_owned_string(fields, "gamma");
    video.color_matrix = map_owned_string(fields, "colormatrix");
    video.hdr_metadata_observed =
        ["min-luma", "max-luma", "max-cll", "max-fall", "max-pq-y"]
            .iter()
            .any(|key| map_f64(fields, key).is_some())
            || video.color_primaries.as_deref().is_some_and(|value| {
                value.to_ascii_lowercase().contains("2020")
            })
            || video.color_transfer.as_deref().is_some_and(|value| {
                let value = value.to_ascii_lowercase();
                value.contains("pq")
                    || value.contains("2084")
                    || value.contains("hlg")
                    || value.contains("arib")
            });
    Some(video)
}

fn pixel_format_bit_depth(format: &str) -> Option<u8> {
    let format = format.to_ascii_lowercase();
    for (marker, depth) in [
        ("p016", 16),
        ("p012", 12),
        ("p010", 10),
        ("p16", 16),
        ("p14", 14),
        ("p12", 12),
        ("p10", 10),
        ("p9", 9),
    ] {
        if format.contains(marker) {
            return Some(depth);
        }
    }
    matches!(
        format.as_str(),
        "nv12" | "yuv420p" | "yuv422p" | "yuv444p" | "rgb24" | "rgba"
    )
    .then_some(8)
}

fn subtitle_kind(codec: Option<&str>) -> SubtitleKind {
    let codec = codec.unwrap_or_default().to_ascii_lowercase();
    if [
        "ass", "ssa", "subrip", "srt", "webvtt", "mov_text", "text", "microdvd",
    ]
    .iter()
    .any(|candidate| codec.contains(candidate))
    {
        SubtitleKind::Text
    } else if ["pgs", "dvd_subtitle", "dvb_subtitle", "xsub", "vobsub"]
        .iter()
        .any(|candidate| codec.contains(candidate))
    {
        SubtitleKind::Bitmap
    } else {
        SubtitleKind::Unknown
    }
}

fn identity_component(value: Option<&str>) -> String {
    value
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric()
                        || matches!(character, '-' | '_' | '.')
                    {
                        character.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect()
        })
        .unwrap_or_else(|| "_".to_string())
}

fn node_map(node: &MpvNode) -> Option<&[(String, MpvNode)]> {
    match node {
        MpvNode::Map(values) => Some(values),
        _ => None,
    }
}

fn map_value<'a>(
    values: &'a [(String, MpvNode)],
    key: &str,
) -> Option<&'a MpvNode> {
    values
        .iter()
        .find_map(|(candidate, value)| (candidate == key).then_some(value))
}

fn map_str<'a>(values: &'a [(String, MpvNode)], key: &str) -> Option<&'a str> {
    match map_value(values, key) {
        Some(MpvNode::String(value)) => Some(value),
        _ => None,
    }
}

fn map_owned_string(values: &[(String, MpvNode)], key: &str) -> Option<String> {
    map_str(values, key).map(ToOwned::to_owned)
}

fn map_i64(values: &[(String, MpvNode)], key: &str) -> Option<i64> {
    match map_value(values, key) {
        Some(MpvNode::Int(value)) => Some(*value),
        _ => None,
    }
}

fn map_f64(values: &[(String, MpvNode)], key: &str) -> Option<f64> {
    node_f64(map_value(values, key))
}

fn map_bool(values: &[(String, MpvNode)], key: &str) -> Option<bool> {
    node_bool(map_value(values, key))
}

fn node_string(value: Option<&MpvNode>) -> Option<String> {
    match value {
        Some(MpvNode::String(value)) => Some(value.clone()),
        _ => None,
    }
}

fn node_bool(value: Option<&MpvNode>) -> Option<bool> {
    match value {
        Some(MpvNode::Bool(value)) => Some(*value),
        _ => None,
    }
}

fn node_i64(value: Option<&MpvNode>) -> Option<i64> {
    match value {
        Some(MpvNode::Int(value)) => Some(*value),
        _ => None,
    }
}

fn node_f64(value: Option<&MpvNode>) -> Option<f64> {
    match value {
        Some(MpvNode::Double(value)) => Some(*value),
        Some(MpvNode::Int(value)) => Some(*value as f64),
        _ => None,
    }
}

fn node_nonnegative_f64(value: Option<&MpvNode>) -> Option<f64> {
    node_f64(value).filter(|value| value.is_finite() && *value >= 0.0)
}

fn node_nonnegative_u64(value: Option<&MpvNode>) -> Option<u64> {
    match value {
        Some(MpvNode::Int(value)) => u64::try_from(*value).ok(),
        _ => None,
    }
}

fn extract_libplacebo_version(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let offset = lower.find("libplacebo")? + "libplacebo".len();
    text.get(offset..)?
        .split_whitespace()
        .map(|token| {
            token.trim_matches(|character: char| {
                matches!(character, ':' | ',' | '(' | ')' | '[' | ']')
            })
        })
        .find(|token| {
            let version = token.strip_prefix('v').unwrap_or(token);
            !version.is_empty()
                && version
                    .chars()
                    .next()
                    .is_some_and(|character| character.is_ascii_digit())
                && version.chars().all(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, '.' | '-' | '+' | '_')
                })
        })
        .map(ToOwned::to_owned)
}

fn parse_compiled_features(text: &str) -> Vec<String> {
    const MARKER: &str = "list of enabled features:";
    let lower = text.to_ascii_lowercase();
    let Some(offset) = lower.find(MARKER) else {
        return Vec::new();
    };
    text[offset + MARKER.len()..]
        .split_whitespace()
        .map(|feature| feature.trim_matches(','))
        .filter(|feature| {
            !feature.is_empty()
                && feature.len() <= 64
                && feature.chars().all(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, '-' | '_' | '.' | '+')
                })
        })
        .take(256)
        .map(ToOwned::to_owned)
        .collect()
}

fn gpu_api_from_log_prefix(prefix: &str) -> Option<String> {
    prefix
        .split('/')
        .map(str::to_ascii_lowercase)
        .find(|component| {
            matches!(
                component.as_str(),
                "vulkan" | "opengl" | "d3d11" | "metal"
            )
        })
}

fn gpu_api_from_context(context: &str) -> Option<String> {
    let context = context.to_ascii_lowercase();
    if context.contains("vulkan") || context.contains("vk") {
        Some("vulkan".to_string())
    } else if context.contains("d3d") {
        Some("d3d11".to_string())
    } else if context.contains("metal") {
        Some("metal".to_string())
    } else if ["opengl", "angle", "egl", "wayland", "x11"]
        .iter()
        .any(|marker| context.contains(marker))
    {
        Some("opengl".to_string())
    } else {
        None
    }
}

fn gpu_adapter_from_log(prefix: &str, text: &str) -> Option<String> {
    let prefix = prefix.to_ascii_lowercase();
    if !["vo/", "gpu", "libplacebo"]
        .iter()
        .any(|marker| prefix.contains(marker))
    {
        return None;
    }

    [
        "GL_RENDERER=",
        "GL_RENDERER:",
        "Vulkan device:",
        "deviceName:",
        "Device name:",
        "D3D11 adapter:",
        "Metal device:",
    ]
    .iter()
    .find_map(|marker| diagnostic_value_after_marker(text, marker))
}

fn diagnostic_value_after_marker(text: &str, marker: &str) -> Option<String> {
    let offset = text.find(marker)? + marker.len();
    let value = text[offset..]
        .lines()
        .next()?
        .trim()
        .trim_matches(|character| matches!(character, '\'' | '"'));
    (!value.is_empty()
        && value.len() <= 512
        && !value.chars().any(char::is_control))
    .then(|| value.to_string())
}

fn duration_from_seconds(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds).ok()
}

fn finite_seconds(duration: Duration) -> Result<String, PlaybackError> {
    let seconds = duration.as_secs_f64();
    if seconds.is_finite() {
        Ok(seconds.to_string())
    } else {
        Err(mpv_error(
            PlaybackErrorKind::Command,
            "seek position must be finite",
            false,
        ))
    }
}

fn content_fit_properties(
    content_fit: crate::contract::PlaybackContentFit,
) -> [(&'static str, MpvNode); 3] {
    use crate::contract::PlaybackContentFit;

    let (keep_aspect, video_unscaled, panscan) = match content_fit {
        PlaybackContentFit::Contain => (true, "no", 0.0),
        PlaybackContentFit::Cover => (true, "no", 1.0),
        PlaybackContentFit::Fill => (false, "no", 0.0),
        PlaybackContentFit::None => (true, "yes", 0.0),
        PlaybackContentFit::ScaleDown => (true, "downscale-big", 0.0),
    };

    [
        ("keepaspect", MpvNode::Bool(keep_aspect)),
        (
            "video-unscaled",
            MpvNode::String(video_unscaled.to_string()),
        ),
        ("panscan", MpvNode::Double(panscan)),
    ]
}

fn mpv_configuration_diagnostics(
    policy: MpvConfigPolicy,
    logging: MpvLoggingPolicy,
    osc_enabled: bool,
    input_bindings_enabled: bool,
) -> MpvConfigurationDiagnostics {
    MpvConfigurationDiagnostics {
        policy: match policy {
            MpvConfigPolicy::Deterministic => {
                MpvConfigurationPolicy::Deterministic
            }
            MpvConfigPolicy::TrustedUser => MpvConfigurationPolicy::TrustedUser,
        },
        user_config_enabled: policy.user_config_enabled(),
        user_scripts_enabled: policy.user_scripts_enabled(),
        osc_enabled,
        input_bindings_enabled,
        external_url_resolver_enabled: false,
        log_verbosity: diagnostic_log_verbosity(logging.steady),
        startup_verbose_capture: logging.startup_verbose_capture,
        active_video_shader_count: None,
    }
}

#[cfg(not(ferrex_webos))]
fn mpv_session_config(
    target: PlaybackTarget,
    config_policy: MpvConfigPolicy,
    #[cfg(feature = "mpv-vulkan-composited")] output_profile: Option<
        MpvVulkanOutputProfile,
    >,
) -> MpvSessionConfig {
    if target.is_audio_only() {
        return MpvSessionConfig::audio_only();
    }
    #[cfg(feature = "mpv-vulkan-composited")]
    if target.is_mpv_vulkan_composited() {
        return MpvSessionConfig::vulkan_composited_profile(
            output_profile
                .expect("composited target requires an output profile"),
        );
    }
    #[cfg(feature = "mpv-vulkan-composited")]
    let _ = output_profile;

    MpvSessionConfig::native_window_with_config_policy(config_policy)
}

fn mpv_native_controls_enabled(target: PlaybackTarget) -> bool {
    target == PlaybackTarget::MPV_NATIVE_WINDOW
}

fn mpv_uses_native_fullscreen_property(target: PlaybackTarget) -> bool {
    !target.host_owns_fullscreen()
}

fn mpv_property_is_observed(target: PlaybackTarget, name: &str) -> bool {
    !target.host_owns_fullscreen()
        || !matches!(name, "fullscreen" | "window-id")
}

const fn diagnostic_log_verbosity(level: MpvLogLevel) -> MpvLogVerbosity {
    match level {
        MpvLogLevel::None => MpvLogVerbosity::None,
        MpvLogLevel::Fatal => MpvLogVerbosity::Fatal,
        MpvLogLevel::Error => MpvLogVerbosity::Error,
        MpvLogLevel::Warn => MpvLogVerbosity::Warn,
        MpvLogLevel::Info => MpvLogVerbosity::Info,
        MpvLogLevel::Verbose => MpvLogVerbosity::Verbose,
        MpvLogLevel::Debug => MpvLogVerbosity::Debug,
        MpvLogLevel::Trace => MpvLogVerbosity::Trace,
    }
}

fn parse_mpv_logging_policy(
    value: Option<&OsStr>,
) -> Result<MpvLoggingPolicy, ()> {
    let level = match value.and_then(OsStr::to_str) {
        None if value.is_none() => return Ok(MpvLoggingPolicy::default()),
        Some("none") => MpvLogLevel::None,
        Some("fatal") => MpvLogLevel::Fatal,
        Some("error") => MpvLogLevel::Error,
        Some("warn") => MpvLogLevel::Warn,
        Some("info") => MpvLogLevel::Info,
        Some("verbose") => MpvLogLevel::Verbose,
        Some("debug") => MpvLogLevel::Debug,
        Some("trace") => MpvLogLevel::Trace,
        Some(_) | None => return Err(()),
    };
    Ok(MpvLoggingPolicy::fixed(level))
}

fn configured_mpv_logging_policy() -> MpvLoggingPolicy {
    match parse_mpv_logging_policy(
        std::env::var_os(MPV_LOG_LEVEL_ENV).as_deref(),
    ) {
        Ok(policy) => policy,
        Err(()) => {
            // Never echo an invalid value: environment configuration can be
            // populated accidentally with sensitive material.
            log::warn!(
                "Ignoring invalid {MPV_LOG_LEVEL_ENV}; expected none, fatal, error, warn, info, verbose, debug, or trace"
            );
            MpvLoggingPolicy::default()
        }
    }
}

#[cfg(any(not(ferrex_webos), test))]
fn parse_mpv_config_policy(
    value: Option<&OsStr>,
) -> Result<MpvConfigPolicy, ()> {
    match value.and_then(OsStr::to_str) {
        None if value.is_none() => Ok(MpvConfigPolicy::Deterministic),
        Some("deterministic") => Ok(MpvConfigPolicy::Deterministic),
        Some("trusted-user") => Ok(MpvConfigPolicy::TrustedUser),
        Some(_) | None => Err(()),
    }
}

#[cfg(not(ferrex_webos))]
fn configured_mpv_config_policy() -> MpvConfigPolicy {
    match parse_mpv_config_policy(
        std::env::var_os(MPV_CONFIG_POLICY_ENV).as_deref(),
    ) {
        Ok(MpvConfigPolicy::TrustedUser) => {
            log::warn!(
                "{MPV_CONFIG_POLICY_ENV}=trusted-user enables trusted mpv config and scripts inside the Ferrex process"
            );
            MpvConfigPolicy::TrustedUser
        }
        Ok(policy) => policy,
        Err(()) => {
            // Do not echo an arbitrary environment value into diagnostics: it
            // may have been populated accidentally with sensitive material.
            log::warn!(
                "Ignoring invalid {MPV_CONFIG_POLICY_ENV}; expected deterministic or trusted-user"
            );
            MpvConfigPolicy::Deterministic
        }
    }
}

fn mpv_capabilities(
    target: PlaybackTarget,
    config_policy: MpvConfigPolicy,
) -> PlaybackCapabilities {
    let picture = !target.is_audio_only();
    PlaybackCapabilities {
        seek: true,
        correlated_seek: true,
        audio_track_selection: true,
        subtitle_track_selection: true,
        external_subtitle_loading: true,
        chapter_selection: true,
        edition_selection: true,
        speed: true,
        content_fit: picture,
        fullscreen: true,
        screenshot: picture,
        video_shader_passthrough: picture,
        // Named user profiles come from standard mpv config and therefore
        // exist only under the explicit trusted-code policy.
        video_profile_passthrough: config_policy.user_config_enabled(),
        integrated_presentation: false,
        native_window_fallback: false,
        // These are observations, not promises based only on backend choice.
        native_hdr: false,
        fractional_scaling: false,
    }
}

fn unsupported_mpv_extension(message: &'static str) -> PlaybackError {
    let mut error =
        PlaybackError::new(PlaybackErrorKind::UnsupportedOperation, message);
    error.backend = Some(BackendKind::Mpv);
    error
}

fn worker_error(
    kind: PlaybackErrorKind,
    context: &str,
    error: impl std::fmt::Display,
) -> PlaybackError {
    mpv_error(kind, format!("{context}: {error}"), true)
}

fn native_error(
    kind: PlaybackErrorKind,
    context: &str,
    code: i32,
    recoverable: bool,
) -> PlaybackError {
    let mut error = mpv_error(
        kind,
        format!("{context} (libmpv error {code})"),
        recoverable,
    );
    error.code = Some(i64::from(code));
    error
}

fn mpv_error(
    kind: PlaybackErrorKind,
    message: impl Into<String>,
    recoverable: bool,
) -> PlaybackError {
    let mut error = PlaybackError::new(kind, message);
    error.backend = Some(BackendKind::Mpv);
    error.recoverable = recoverable;
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{DurationDelta, PlaybackContentFit};
    use ferrex_player_mpv::{MpvEndFile, MpvObservationId};

    #[test]
    fn story_waits_for_a_frame_after_paused_startup() {
        let mut mapper = MpvEventMapper::default();
        let mut snapshot = PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            mpv_capabilities(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                MpvConfigPolicy::Deterministic,
            ),
        );
        let requested = Duration::from_millis(2400);
        let decoded = Duration::from_millis(2417);
        snapshot.position = requested;
        snapshot.last_position_sequence = Some(EventSequence::new(39));
        assert!(!mapper.story_position_ready(&snapshot));

        let before = std::time::Instant::now();
        let restart = before + Duration::from_millis(1);
        mapper.first_restart = Some((EventSequence::new(58), restart));
        let sample =
            |requested_at, position| crate::contract::NativePositionSample {
                requested_at,
                position,
                sampled_at: requested_at,
                uncertainty: Duration::ZERO,
            };
        snapshot.native_sample = Some(sample(before, requested));
        assert!(!mapper.story_position_ready(&snapshot));
        snapshot.native_sample = Some(sample(restart, requested));
        assert!(mapper.story_position_ready(&snapshot));
        snapshot.native_sample = Some(sample(restart, decoded));
        assert!(!mapper.story_position_ready(&snapshot));

        snapshot.native_sample = None;
        snapshot.position = decoded;
        snapshot.last_position_sequence = Some(EventSequence::new(58));
        assert!(mapper.story_position_ready(&snapshot));
        mapper.reset_for_load();
        assert!(!mapper.story_position_ready(&snapshot));
    }

    fn property(name: &str, value: Option<MpvNode>) -> MpvPropertyChange {
        MpvPropertyChange {
            id: MpvObservationId::new(1),
            name: name.to_string(),
            value,
            registered: true,
        }
    }

    fn map(entries: Vec<(&str, MpvNode)>) -> MpvNode {
        MpvNode::Map(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
    }

    #[derive(Debug, Clone, Copy)]
    struct ProcessResourceSample {
        resident_kib: u64,
        open_fds: usize,
    }

    #[cfg(target_os = "linux")]
    fn process_resource_sample() -> Option<ProcessResourceSample> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let resident_kib = status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_ascii_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })?;
        let open_fds = std::fs::read_dir("/proc/self/fd").ok()?.count();
        Some(ProcessResourceSample {
            resident_kib,
            open_fds,
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn process_resource_sample() -> Option<ProcessResourceSample> {
        None
    }

    fn optional_stress_limit(name: &str) -> Option<u64> {
        std::env::var(name).ok().map(|value| {
            value
                .parse::<u64>()
                .unwrap_or_else(|_| panic!("{name} is a non-negative integer"))
        })
    }

    fn smoke_source_from_environment(title: &str) -> PlaybackSource {
        let source = if let Ok(url) = std::env::var("FERREX_MPV_SMOKE_URL") {
            let mut source = PlaybackSource::new(
                url.parse().expect("FERREX_MPV_SMOKE_URL is a valid URL"),
            );
            if let Ok(value) = std::env::var("FERREX_MPV_SMOKE_AUTHORIZATION") {
                source = source.with_header("Authorization", value);
            }
            if let Ok(value) = std::env::var("FERREX_MPV_SMOKE_COOKIE") {
                source = source.with_cookie("session", value);
            }
            source
        } else {
            let path = std::env::var("FERREX_MPV_SMOKE_MEDIA")
                .expect("set FERREX_MPV_SMOKE_MEDIA or FERREX_MPV_SMOKE_URL");
            let uri = url::Url::from_file_path(
                std::fs::canonicalize(path).expect("fixture path exists"),
            )
            .expect("fixture path converts to a file URL");
            PlaybackSource::new(uri)
        };
        source.with_title(title)
    }

    fn wait_for_smoke_playback(
        adapter: &mut MpvPlaybackAdapter,
        operation: &str,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            adapter.poll_events();
            match adapter.snapshot().state {
                PlaybackState::Playing | PlaybackState::Paused
                    if adapter.snapshot().duration.is_some() =>
                {
                    break;
                }
                PlaybackState::Failed => panic!(
                    "mpv {operation} failed: {:?}",
                    adapter.snapshot().last_error
                ),
                _ if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                state => panic!("mpv {operation} timed out: {state:?}"),
            }
        }
    }

    #[test]
    fn absolute_seek_coalescer_bounds_requests_and_keeps_latest_position() {
        let first = MpvRequestId::new(10);
        let second = MpvRequestId::new(11);
        let unrelated = MpvRequestId::new(99);
        let mut coalescer = AbsoluteSeekCoalescer::default();

        assert_eq!(
            coalescer
                .enqueue(SeekTarget::Absolute(Duration::from_secs(1)))
                .unwrap(),
            Some(SeekTarget::Absolute(Duration::from_secs(1)))
        );
        coalescer.submitted(first);
        assert_eq!(
            coalescer
                .enqueue(SeekTarget::Absolute(Duration::from_secs(2)))
                .unwrap(),
            None
        );
        assert_eq!(
            coalescer
                .enqueue(SeekTarget::Absolute(Duration::from_secs(3)))
                .unwrap(),
            None
        );

        assert_eq!(coalescer.completed(unrelated), None);
        assert_eq!(coalescer.active, Some(first));
        assert_eq!(
            coalescer.queued,
            Some(SeekTarget::Absolute(Duration::from_secs(3)))
        );

        assert_eq!(
            coalescer.completed(first),
            Some(SeekTarget::Absolute(Duration::from_secs(3)))
        );
        coalescer.submitted(second);
        assert_eq!(coalescer.completed(second), None);
        assert_eq!(coalescer.active, None);
        assert_eq!(coalescer.queued, None);
    }

    #[test]
    fn clearing_absolute_seek_coalescer_rejects_late_replies() {
        let request = MpvRequestId::new(12);
        let mut coalescer = AbsoluteSeekCoalescer::default();
        assert!(
            coalescer
                .enqueue(SeekTarget::Absolute(Duration::from_secs(4)))
                .unwrap()
                .is_some()
        );
        coalescer.submitted(request);
        assert!(
            coalescer
                .enqueue(SeekTarget::Absolute(Duration::from_secs(5)))
                .unwrap()
                .is_none()
        );

        coalescer.clear();

        assert_eq!(coalescer.completed(request), None);
        assert_eq!(coalescer.active, None);
        assert_eq!(coalescer.queued, None);
    }

    fn seek_position_reply(id: MpvRequestId, position: f64) -> MpvAsyncReply {
        MpvAsyncReply {
            id,
            kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
            cancellation_requested: false,
            result: Ok(Some(MpvNode::Double(position))),
            received_at: std::time::Instant::now(),
        }
    }

    fn restarted_seek() -> (AbsoluteSeekCoalescer, MpvRequestId, MpvRequestId) {
        let seek = MpvRequestId::new(20);
        let query = MpvRequestId::new(21);
        let mut tracker = AbsoluteSeekCoalescer::default();
        tracker.submitted(seek);
        tracker.accepted(seek);
        tracker.observe(&MpvEvent::Seek);
        tracker.observe(&MpvEvent::PlaybackRestart);
        assert_eq!(tracker.ready_to_query(), Some(seek));
        tracker.query = Some(query);
        (tracker, seek, query)
    }

    #[test]
    fn seek_confirmation_requires_acceptance_restart_and_correlated_position_query()
     {
        let seek = MpvRequestId::new(20);
        let mut tracker = AbsoluteSeekCoalescer::default();
        tracker.submitted(seek);
        // An old restart without this seek's start is not completion.
        tracker.observe(&MpvEvent::PlaybackRestart);
        tracker.accepted(seek);
        assert_eq!(tracker.ready_to_query(), None);
        // Generic delayed pre-seek samples never arm the completion query.
        tracker.observe(&MpvEvent::PropertyChanged(property(
            "time-pos",
            Some(MpvNode::Double(123.0)),
        )));
        assert_eq!(tracker.ready_to_query(), None);
        tracker.observe(&MpvEvent::Seek);
        assert_eq!(tracker.ready_to_query(), None);
        tracker.observe(&MpvEvent::PlaybackRestart);
        assert_eq!(tracker.ready_to_query(), Some(seek));
        let query = MpvRequestId::new(21);
        tracker.query = Some(query);
        assert_eq!(
            tracker.confirmed_position(
                seek,
                &seek_position_reply(MpvRequestId::new(19), 123.0)
            ),
            None
        );
        assert_eq!(
            tracker
                .confirmed_position(seek, &seek_position_reply(query, 42.25)),
            Some(Duration::from_millis(42_250))
        );
    }

    #[test]
    fn failed_cancelled_and_invalid_seek_queries_never_confirm() {
        let (tracker, seek, query) = restarted_seek();
        let mut reply = seek_position_reply(query, 42.0);
        reply.result = Err(ferrex_player_mpv::MpvError {
            code: -10,
            description: "unavailable",
        });
        assert_eq!(tracker.confirmed_position(seek, &reply), None);
        reply = seek_position_reply(query, 42.0);
        reply.cancellation_requested = true;
        assert_eq!(tracker.confirmed_position(seek, &reply), None);
        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(
                tracker.confirmed_position(
                    seek,
                    &seek_position_reply(query, invalid)
                ),
                None
            );
        }
    }

    #[test]
    fn superseding_seek_and_load_discard_older_query_and_restart_evidence() {
        let (mut tracker, old_seek, old_query) = restarted_seek();
        assert!(
            tracker
                .enqueue(SeekTarget::Absolute(Duration::from_secs(60)))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            tracker.confirmed_position(
                old_seek,
                &seek_position_reply(old_query, 42.0)
            ),
            None
        );
        assert_eq!(
            tracker.completed(old_seek),
            Some(SeekTarget::Absolute(Duration::from_secs(60)))
        );
        let next = MpvRequestId::new(22);
        tracker.submitted(next);
        tracker.accepted(next);
        tracker.observe(&MpvEvent::PlaybackRestart);
        assert_eq!(
            tracker.ready_to_query(),
            None,
            "old restart cannot complete newer seek without its Seek event"
        );
        assert_eq!(
            tracker.confirmed_position(
                old_seek,
                &seek_position_reply(old_query, 42.0)
            ),
            None
        );
        assert_eq!(tracker.completed(old_seek), None);
        assert_eq!(tracker.active, Some(next));
        // This is the same invalidation called by Load, Stop and shutdown.
        tracker.clear();
        tracker.observe(&MpvEvent::Seek);
        tracker.observe(&MpvEvent::PlaybackRestart);
        assert_eq!(tracker.ready_to_query(), None);
        assert_eq!(
            tracker.confirmed_position(
                old_seek,
                &seek_position_reply(old_query, 42.0)
            ),
            None
        );
    }

    #[test]
    fn queued_relative_seeks_accumulate_without_overlapping_physical_seeks() {
        let (mut tracker, seek, _) = restarted_seek();
        assert!(
            tracker
                .enqueue(SeekTarget::Relative(5.0))
                .unwrap()
                .is_none()
        );
        assert!(
            tracker
                .enqueue(SeekTarget::Relative(-2.0))
                .unwrap()
                .is_none()
        );
        assert_eq!(tracker.completed(seek), Some(SeekTarget::Relative(3.0)));
        tracker.submitted(MpvRequestId::new(30));
        tracker
            .enqueue(SeekTarget::Absolute(Duration::from_secs(10)))
            .unwrap();
        tracker.enqueue(SeekTarget::Relative(-3.0)).unwrap();
        assert_eq!(
            tracker.completed(MpvRequestId::new(30)),
            Some(SeekTarget::Absolute(Duration::from_secs(7)))
        );
    }

    #[test]
    fn catalog_segment_has_episode_relative_seek_and_bounded_length() {
        let uri = "http://127.0.0.1:9010/copy/a,b;c";
        let example = PlaybackSource::new(uri.parse().unwrap())
            .with_video_interval(Some(1_420_001), Some(1_338_090))
            .with_header("Authorization", "Bearer only-the-header");
        let command =
            build_load_command(&example, Duration::from_secs(60)).unwrap();
        let MpvNode::Array(arguments) = command else {
            panic!("expected loadfile")
        };
        assert_eq!(
            arguments[1],
            MpvNode::String(format!(
                "edl://%{}%{},start=1420.001,length=1338.090",
                uri.len(),
                uri
            ))
        );
    }

    #[test]
    fn authenticated_load_uses_per_file_options_and_rejects_injection() {
        let source = PlaybackSource::new(
            "https://ferrex.example/media?id=1&access_token=query-secret"
                .parse()
                .unwrap(),
        )
        .with_title("Episode 1")
        .with_header("Authorization", "Bearer header-secret")
        .with_header("X-Comma", "one,two")
        .with_cookie("session", "cookie-secret");

        let command =
            build_load_command(&source, Duration::from_millis(2_500)).unwrap();
        let MpvNode::Array(arguments) = command else {
            panic!("load command must be an array")
        };
        assert_eq!(arguments[0], MpvNode::String("loadfile".into()));
        assert_eq!(arguments[2], MpvNode::String("replace".into()));
        assert_eq!(arguments[3], MpvNode::Int(-1));
        let MpvNode::Map(options) = &arguments[4] else {
            panic!("per-file options must be a map")
        };
        assert_eq!(map_str(options, "start"), Some("2.5"));
        assert_eq!(map_str(options, "vid"), None);
        let MpvNode::Array(listening) = build_load_command(
            &source.clone().with_audio_only(true),
            Duration::ZERO,
        )
        .unwrap() else {
            panic!()
        };
        let MpvNode::Map(opts) = &listening[4] else {
            panic!()
        };
        assert_eq!(map_str(opts, "vid"), Some("no"));
        assert_eq!(map_str(opts, "audio-display"), Some("no"));
        assert_eq!(map_str(opts, "end"), None);
        let bounded = source.clone().with_audio_only(true).with_aac_clock(
            crate::contract::AacClock::source(11913, 48000, Some(248)),
        );
        let MpvNode::Array(aac) =
            build_load_command(&bounded, Duration::from_millis(100)).unwrap()
        else {
            panic!()
        };
        let MpvNode::Map(trim) = &aac[4] else {
            panic!()
        };
        assert_eq!(map_str(trim, "start"), Some("0.1"));
        assert_eq!(map_str(opts, "demuxer-lavf-o"), None);
        assert_eq!(
            map_str(trim, "demuxer-lavf-o"),
            Some("advanced_editlist=0")
        );
        let end: f64 = map_str(trim, "end").unwrap().parse().unwrap();
        assert!((end * 48000. - 11913.5).abs() < 0.0001);
        assert_eq!(map_str(opts, "lavfi-complex"), None);
        let visual = source.clone().with_audio_only(true).with_listening(
            crate::contract::MusicGain::Album,
            Some([0xE5, 0x5D, 0x0A]),
        );
        let MpvNode::Array(graph) =
            build_load_command(&visual, Duration::ZERO).unwrap()
        else {
            panic!()
        };
        let graph = node_map(&graph[4]).unwrap();
        assert_eq!(map_str(graph, "replaygain"), Some("album"));
        assert_eq!(map_str(graph, "replaygain-clip"), Some("no"));
        let filter = map_str(graph, "lavfi-complex").unwrap();
        assert!(filter.starts_with("[aid1]asplit=2[ao][samples]"));
        assert!(filter.contains("showfreqs=") && filter.ends_with("[vo]"));
        assert!(filter.contains(":colors=0xE55D0A|0xE55D0A|"));
        assert_eq!(map_str(options, "lavfi-complex"), None);
        let headers = map_str(options, "http-header-fields").unwrap();
        assert!(headers.contains("Authorization: Bearer header-secret"));
        assert!(headers.contains("X-Comma: one\\,two"));
        assert!(headers.contains("Cookie: session=cookie-secret"));
        let patience = map_str(options, "stream-lavf-o").unwrap();
        assert!(patience.contains("reconnect_on_network_error=1"));
        assert!(!patience.contains("http_proxy"));

        // Its address and headers are for this computer alone.
        let bridge = "http://127.0.0.1:4711/__ferrex_connect/one/film";
        let bridge = PlaybackSource::new(bridge.parse().unwrap());
        let command = build_load_command(&bridge, Duration::ZERO).unwrap();
        let MpvNode::Array(arguments) = command else {
            panic!("load command must be an array")
        };
        let options = node_map(&arguments[4]).unwrap();
        let patience = map_str(options, "stream-lavf-o").unwrap();
        assert!(patience.ends_with(",http_proxy="));

        let injected = PlaybackSource::new(
            "https://ferrex.example/media".parse().unwrap(),
        )
        .with_header("Authorization", "safe\r\nX-Injected: secret");
        let error = build_load_command(&injected, Duration::ZERO).unwrap_err();
        assert_eq!(error.kind, PlaybackErrorKind::InvalidSource);
        assert!(!error.message.contains("secret"));
    }

    #[test]
    fn source_aware_log_redaction_removes_url_and_custom_secrets() {
        let source = PlaybackSource::new(
            "https://user:password@example.test/private?ticket=query-secret"
                .parse()
                .unwrap(),
        )
        .with_header("X-Private", "header-secret")
        .with_cookie("session", "cookie-secret");
        let mut redactor = MpvSourceRedactor::new(&source);
        redactor
            .remember_local_values([
                "/home/private-user/shaders/private-name.hook",
                "private-profile",
            ])
            .unwrap();
        let output = redactor.redact(&format!(
            "opening {} X-Private=header-secret Cookie=session=cookie-secret password shader=/home/private-user/shaders/private-name.hook profile=private-profile",
            source.uri()
        ));

        for secret in [
            "password",
            "query-secret",
            "header-secret",
            "cookie-secret",
            "/private",
            "private-user",
            "private-name",
            "private-profile",
        ] {
            assert!(!output.contains(secret), "log leaked {secret}");
        }

        let replacement = PlaybackSource::new(
            "https://example.test/replacement?ticket=new-secret"
                .parse()
                .unwrap(),
        );
        redactor.replace_source(&replacement);
        let replacement_log = redactor.redact(
            "new-secret query-secret /home/private-user/shaders/private-name.hook private-profile",
        );
        assert!(!replacement_log.contains("new-secret"));
        assert!(!replacement_log.contains("query-secret"));
        assert!(!replacement_log.contains("private-user"));
        assert!(!replacement_log.contains("private-profile"));
    }

    #[test]
    fn observed_core_properties_map_to_contract_state() {
        let mut mapper = MpvEventMapper::default();
        assert_eq!(
            mapper.map_event(&MpvEvent::StartFile {
                playlist_entry_id: 1,
            }),
            vec![
                PlaybackEvent::StateChanged(PlaybackState::Loading),
                PlaybackEvent::TracksChanged(TrackCatalog::default()),
                PlaybackEvent::ChaptersChanged(Vec::new()),
                PlaybackEvent::ChapterChanged(None),
                PlaybackEvent::EditionsChanged(Vec::new()),
                PlaybackEvent::EditionChanged(None),
                PlaybackEvent::VideoParametersChanged(None),
                PlaybackEvent::DurationChanged(None),
            ]
        );
        mapper.map_property(&property("pause", Some(MpvNode::Bool(true))));
        assert_eq!(
            mapper.map_event(&MpvEvent::FileLoaded),
            vec![PlaybackEvent::StateChanged(PlaybackState::Paused)]
        );
        assert_eq!(
            mapper.map_property(&property(
                "time-pos",
                Some(MpvNode::Double(12.25)),
            )),
            vec![PlaybackEvent::PositionChanged(Duration::from_millis(
                12_250
            ))]
        );
        assert_eq!(
            mapper.map_property(&property(
                "duration",
                Some(MpvNode::Double(90.0)),
            )),
            vec![PlaybackEvent::DurationChanged(Some(Duration::from_secs(
                90
            )))]
        );
        mapper.map_property(&property("pause", Some(MpvNode::Bool(false))));
        let buffering = mapper.map_property(&property(
            "paused-for-cache",
            Some(MpvNode::Bool(true)),
        ));
        assert!(
            buffering.contains(&PlaybackEvent::StateChanged(
                PlaybackState::Buffering
            ))
        );
        let cache = mapper.map_property(&property(
            "demuxer-cache-state",
            Some(map(vec![
                ("cache-duration", MpvNode::Double(4.5)),
                ("underrun", MpvNode::Bool(false)),
            ])),
        ));
        assert!(cache.contains(&PlaybackEvent::BufferChanged(BufferState {
            buffering: true,
            percentage: None,
            cached_duration: Some(Duration::from_millis(4_500)),
        })));
        assert_eq!(
            mapper
                .map_property(&property("seeking", Some(MpvNode::Bool(true)),))
                .last(),
            Some(&PlaybackEvent::StateChanged(PlaybackState::Seeking))
        );

        let pointer_width_value = i64::from(u32::MAX) + 17;
        assert!(
            mapper
                .map_property(&property(
                    "window-id",
                    Some(MpvNode::Int(pointer_width_value)),
                ))
                .is_empty()
        );
        assert_eq!(mapper.native_window_id, Some(pointer_width_value));
    }

    #[test]
    fn tracks_chapters_editions_and_video_parameters_are_owned() {
        let tracks = MpvNode::Array(vec![
            map(vec![
                ("id", MpvNode::Int(7)),
                ("src-id", MpvNode::Int(42)),
                ("type", MpvNode::String("audio".into())),
                ("lang", MpvNode::String("eng".into())),
                ("title", MpvNode::String("Main".into())),
                ("codec", MpvNode::String("aac".into())),
                ("demux-channel-count", MpvNode::Int(6)),
                ("demux-samplerate", MpvNode::Int(48_000)),
                ("selected", MpvNode::Bool(true)),
            ]),
            map(vec![
                ("id", MpvNode::Int(3)),
                ("type", MpvNode::String("sub".into())),
                ("lang", MpvNode::String("eng".into())),
                ("codec", MpvNode::String("hdmv_pgs_subtitle".into())),
                ("forced", MpvNode::Bool(true)),
                ("selected", MpvNode::Bool(true)),
            ]),
            map(vec![
                ("id", MpvNode::Int(1)),
                ("type", MpvNode::String("video".into())),
                ("codec", MpvNode::String("hevc".into())),
                ("selected", MpvNode::Bool(true)),
            ]),
        ]);
        let (catalog, audio_ids, subtitle_ids, codec) =
            parse_track_list(Some(&tracks));
        assert_eq!(catalog.audio[0].channels, Some(6));
        assert_eq!(catalog.audio[0].sample_rate, Some(48_000));
        assert_eq!(catalog.subtitles[0].kind, SubtitleKind::Bitmap);
        assert!(catalog.subtitles[0].is_forced);
        assert_eq!(audio_ids[&catalog.audio[0].id], 7);
        assert_eq!(subtitle_ids[&catalog.subtitles[0].id], 3);
        assert_eq!(codec.as_deref(), Some("hevc"));

        // Presentation order is chronological even if the native list is not;
        // command lookup still retains the original mpv indices.
        let chapters = MpvNode::Array(vec![
            map(vec![
                ("title", MpvNode::String("Two".into())),
                ("time", MpvNode::Double(10.0)),
            ]),
            map(vec![
                ("title", MpvNode::String("One".into())),
                ("time", MpvNode::Double(0.0)),
            ]),
        ]);
        let (chapters, chapter_ids) = parse_chapters(Some(&chapters));
        assert_eq!(chapters[0].title.as_deref(), Some("One"));
        assert_eq!(chapters[0].end, Some(Duration::from_secs(10)));
        assert_eq!(chapter_ids[&chapters[0].id], 1);
        assert_eq!(chapter_ids[&chapters[1].id], 0);

        let editions = MpvNode::Array(vec![map(vec![
            ("id", MpvNode::Int(2)),
            ("title", MpvNode::String("Director".into())),
            ("default", MpvNode::Bool(true)),
        ])]);
        let (editions, edition_ids) = parse_editions(Some(&editions));
        assert!(editions[0].is_default);
        assert_eq!(edition_ids[&editions[0].id], 2);

        let params = map(vec![
            ("w", MpvNode::Int(3840)),
            ("h", MpvNode::Int(2160)),
            ("pixelformat", MpvNode::String("yuv420p10le".into())),
            ("primaries", MpvNode::String("bt.2020".into())),
            ("gamma", MpvNode::String("pq".into())),
            ("max-cll", MpvNode::Double(1_000.0)),
        ]);
        let params = parse_video_parameters(Some(&params), None).unwrap();
        assert_eq!(params.width, Some(3840));
        assert_eq!(params.bit_depth, Some(10));
        assert!(params.hdr_metadata_observed);
    }

    #[test]
    fn observed_chapter_and_edition_selection_use_owned_identities() {
        let mut mapper = MpvEventMapper::default();
        let chapter_list = MpvNode::Array(vec![
            map(vec![
                ("title", MpvNode::String("Opening".into())),
                ("time", MpvNode::Double(0.0)),
            ]),
            map(vec![
                ("title", MpvNode::String("Feature".into())),
                ("time", MpvNode::Double(10.0)),
            ]),
        ]);
        let chapter_events =
            mapper.map_property(&property("chapter-list", Some(chapter_list)));
        let chapters = match &chapter_events[0] {
            PlaybackEvent::ChaptersChanged(chapters) => chapters,
            event => panic!("unexpected chapter event: {event:?}"),
        };
        let selected_chapter = chapters[1].id.clone();
        assert_eq!(
            mapper.map_property(&property("chapter", Some(MpvNode::Int(1)))),
            vec![PlaybackEvent::ChapterChanged(Some(
                selected_chapter.clone()
            ))]
        );

        let edition_list = MpvNode::Array(vec![map(vec![
            ("id", MpvNode::Int(9)),
            ("title", MpvNode::String("Extended".into())),
        ])]);
        let edition_events =
            mapper.map_property(&property("edition-list", Some(edition_list)));
        let editions = match &edition_events[0] {
            PlaybackEvent::EditionsChanged(editions) => editions,
            event => panic!("unexpected edition event: {event:?}"),
        };
        let selected_edition = editions[0].id.clone();
        assert_eq!(
            mapper.map_property(&property("edition", Some(MpvNode::Int(9)))),
            vec![PlaybackEvent::EditionChanged(Some(
                selected_edition.clone()
            ))]
        );

        assert_eq!(mapper.chapter_ids[&selected_chapter], 1);
        assert_eq!(mapper.edition_ids[&selected_edition], 9);

        // mpv exposes a one-edition Matroska catalog but reports the scalar
        // `edition` property as unavailable. Its default entry is still the
        // deterministic active selection.
        let mut single_edition = MpvEventMapper::default();
        let events = single_edition.map_property(&property(
            "edition-list",
            Some(MpvNode::Array(vec![map(vec![
                ("id", MpvNode::Int(0)),
                ("default", MpvNode::Bool(true)),
            ])])),
        ));
        let inferred = match &events[1] {
            PlaybackEvent::EditionChanged(Some(id)) => id.clone(),
            event => panic!("unexpected inferred edition event: {event:?}"),
        };
        assert_eq!(
            single_edition.map_property(&property("edition", None)),
            vec![PlaybackEvent::EditionChanged(Some(inferred))]
        );
    }

    #[test]
    fn track_identity_survives_native_id_reordering() {
        fn audio(native_id: i64) -> MpvNode {
            map(vec![
                ("id", MpvNode::Int(native_id)),
                ("src-id", MpvNode::Int(99)),
                ("type", MpvNode::String("audio".into())),
                ("lang", MpvNode::String("jpn".into())),
                ("title", MpvNode::String("Main".into())),
                ("codec", MpvNode::String("flac".into())),
            ])
        }
        let first = MpvNode::Array(vec![audio(1)]);
        let reloaded = MpvNode::Array(vec![audio(8)]);
        let (first, _, _, _) = parse_track_list(Some(&first));
        let (reloaded, ids, _, _) = parse_track_list(Some(&reloaded));
        assert_eq!(first.audio[0].id, reloaded.audio[0].id);
        assert_eq!(ids[&reloaded.audio[0].id], 8);
    }

    #[test]
    fn stop_during_load_seek_and_eof_have_deterministic_terminal_events() {
        let mut mapper = MpvEventMapper::default();
        mapper.map_event(&MpvEvent::StartFile {
            playlist_entry_id: 1,
        });
        assert_eq!(
            mapper.map_event(&MpvEvent::Seek),
            vec![PlaybackEvent::StateChanged(PlaybackState::Seeking)]
        );
        assert_eq!(
            mapper.map_event(&MpvEvent::EndFile(MpvEndFile {
                reason: MpvEndFileReason::Stop,
                error: None,
                playlist_entry_id: 1,
                playlist_insert_id: 0,
                playlist_insert_count: 0,
            })),
            vec![PlaybackEvent::Ended(EndReason::Stopped)]
        );

        mapper.reset_for_load();
        assert_eq!(
            mapper.map_event(&MpvEvent::EndFile(MpvEndFile {
                reason: MpvEndFileReason::Eof,
                error: None,
                playlist_entry_id: 2,
                playlist_insert_id: 0,
                playlist_insert_count: 0,
            })),
            vec![PlaybackEvent::Ended(EndReason::Eof)]
        );
        assert!(mapper.map_property(&property("duration", None)).is_empty());
        assert!(
            mapper
                .map_property(&property("time-pos", Some(MpvNode::Double(0.0))))
                .is_empty()
        );
        mapper.map_event(&MpvEvent::StartFile {
            playlist_entry_id: 3,
        });
        assert_eq!(
            mapper.map_property(&property(
                "duration",
                Some(MpvNode::Double(3.0))
            )),
            vec![PlaybackEvent::DurationChanged(Some(Duration::from_secs(3)))]
        );
    }

    #[test]
    fn a_file_that_makes_no_sound_says_why() {
        for (code, kind, words) in [
            (
                -14,
                PlaybackErrorKind::BackendInitialization,
                "sound output",
            ),
            (-16, PlaybackErrorKind::UnsupportedMedia, "nothing that can"),
            (
                -13,
                PlaybackErrorKind::UnsupportedMedia,
                "native media error",
            ),
        ] {
            let events = MpvEventMapper::default().map_event(
                &MpvEvent::EndFile(MpvEndFile {
                    reason: MpvEndFileReason::Error,
                    error: Some(ferrex_player_mpv::MpvError {
                        code,
                        description: "",
                    }),
                    playlist_entry_id: 1,
                    playlist_insert_id: 0,
                    playlist_insert_count: 0,
                }),
            );
            let [PlaybackEvent::Error(error)] = events.as_slice() else {
                panic!("{events:?}");
            };
            assert_eq!((error.code, error.kind), (Some(code.into()), kind));
            assert!(error.message.contains(words), "{}", error.message);
        }
    }

    #[test]
    fn native_window_quit_is_distinct_from_unexpected_core_shutdown() {
        let mut mapper = MpvEventMapper::default();
        mapper.map_event(&MpvEvent::StartFile {
            playlist_entry_id: 1,
        });
        mapper.map_event(&MpvEvent::FileLoaded);

        assert_eq!(
            mapper.map_event(&MpvEvent::EndFile(MpvEndFile {
                reason: MpvEndFileReason::Quit,
                error: None,
                playlist_entry_id: 1,
                playlist_insert_id: 0,
                playlist_insert_count: 0,
            })),
            vec![PlaybackEvent::Ended(EndReason::Closed)]
        );
        assert!(mapper.map_event(&MpvEvent::Shutdown).is_empty());

        let mut unexpected = MpvEventMapper::default();
        assert_eq!(
            unexpected.map_event(&MpvEvent::Shutdown),
            vec![PlaybackEvent::Ended(EndReason::BackendTerminated)]
        );
    }

    #[test]
    fn mpv_string_list_escapes_separator_and_backslash() {
        assert_eq!(
            encode_mpv_string_list(&[
                "X-One: a,b".to_string(),
                "X-Two: c\\d".to_string(),
            ]),
            "X-One: a\\,b,X-Two: c\\\\d"
        );
    }

    #[test]
    fn diagnostic_snapshot_captures_versions_vo_gpu_hwdec_and_timing() {
        let mut mapper = MpvEventMapper::default();
        mapper.map_property(&property(
            "mpv-version",
            Some(MpvNode::String("mpv v0.41.0".into())),
        ));
        mapper.map_property(&property(
            "ffmpeg-version",
            Some(MpvNode::String("8.1".into())),
        ));
        mapper.map_property(&property(
            "current-vo",
            Some(MpvNode::String("gpu-next".into())),
        ));
        mapper.map_property(&property(
            "current-gpu-context",
            Some(MpvNode::String("waylandvk".into())),
        ));
        mapper.map_property(&property(
            "vo-configured",
            Some(MpvNode::Bool(true)),
        ));
        mapper.map_property(&property(
            "video-params",
            Some(map(vec![
                ("w", MpvNode::Int(3840)),
                ("h", MpvNode::Int(2160)),
                ("gamma", MpvNode::String("pq".into())),
            ])),
        ));
        mapper.map_property(&property(
            "video-out-params",
            Some(map(vec![
                ("w", MpvNode::Int(1920)),
                ("h", MpvNode::Int(1080)),
                ("gamma", MpvNode::String("gamma2.2".into())),
            ])),
        ));
        mapper.map_property(&property(
            "hwdec-current",
            Some(MpvNode::String("vaapi".into())),
        ));
        mapper.map_property(&property(
            "hwdec-interop",
            Some(MpvNode::String("dmabuf-wayland".into())),
        ));
        mapper.map_property(&property(
            "decoder-frame-drop-count",
            Some(MpvNode::Int(2)),
        ));
        mapper
            .map_property(&property("frame-drop-count", Some(MpvNode::Int(3))));
        mapper.map_property(&property(
            "mistimed-frame-count",
            Some(MpvNode::Int(4)),
        ));
        mapper.map_property(&property(
            "vo-delayed-frame-count",
            Some(MpvNode::Int(5)),
        ));
        mapper.map_property(&property(
            "glsl-shaders",
            Some(MpvNode::Array(vec![
                MpvNode::String("/private/a.hook".into()),
                MpvNode::String("/private/b.hook".into()),
            ])),
        ));
        mapper.map_property(&property("avsync", Some(MpvNode::Double(-0.01))));
        mapper.observe_log(
            "cplayer",
            "List of enabled features: vulkan wayland libplacebo",
        );
        mapper.observe_log(
            "vo/gpu-next/vulkan",
            "Initialized libplacebo v7.360.1 (API v360)",
        );
        mapper.observe_log(
            "vo/gpu-next/vulkan",
            "Vulkan device: AMD Radeon RX 6800",
        );

        let snapshot = PlaybackSnapshot::new(
            SessionGeneration::new(9),
            PlaybackTarget::MPV_NATIVE_WINDOW,
            mpv_capabilities(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                MpvConfigPolicy::Deterministic,
            ),
        );
        let mut diagnostics = PlaybackDiagnosticSnapshot::from_snapshot(
            &snapshot,
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
        );
        diagnostics.mpv_configuration = Some(mpv_configuration_diagnostics(
            MpvConfigPolicy::Deterministic,
            MpvLoggingPolicy::default(),
            true,
            true,
        ));
        mapper.populate_diagnostics(&mut diagnostics);

        assert_eq!(diagnostics.versions.mpv.as_deref(), Some("mpv v0.41.0"));
        assert_eq!(diagnostics.versions.ffmpeg.as_deref(), Some("8.1"));
        assert_eq!(
            diagnostics.versions.libplacebo.as_deref(),
            Some("v7.360.1")
        );
        assert_eq!(
            diagnostics.versions.compiled_features,
            ["vulkan", "wayland", "libplacebo"]
        );
        assert_eq!(
            diagnostics.output.video_output.as_deref(),
            Some("gpu-next")
        );
        assert_eq!(diagnostics.output.gpu_api.as_deref(), Some("vulkan"));
        assert_eq!(
            diagnostics.output.gpu_context.as_deref(),
            Some("waylandvk")
        );
        assert_eq!(
            diagnostics.output.gpu_adapter.as_deref(),
            Some("AMD Radeon RX 6800")
        );
        assert_eq!(
            diagnostics.output.hardware_decoder.as_deref(),
            Some("vaapi")
        );
        assert_eq!(
            diagnostics.output.hardware_decoder_interop.as_deref(),
            Some("dmabuf-wayland")
        );
        assert_eq!(
            diagnostics
                .output
                .input_video
                .as_ref()
                .and_then(|video| video.width),
            Some(3840)
        );
        assert_eq!(
            diagnostics
                .output
                .output_video
                .as_ref()
                .and_then(|video| video.width),
            Some(1920)
        );
        assert_eq!(diagnostics.output.frames.decoder_dropped, Some(2));
        assert_eq!(diagnostics.output.frames.output_dropped, Some(3));
        assert_eq!(diagnostics.output.frames.mistimed, Some(4));
        assert_eq!(diagnostics.output.frames.delayed, Some(5));
        assert_eq!(diagnostics.output.frames.av_sync_seconds, Some(-0.01));
        assert_eq!(
            diagnostics
                .mpv_configuration
                .as_ref()
                .and_then(|configuration| {
                    configuration.active_video_shader_count
                }),
            Some(2)
        );
        let serialized = serde_json::to_string(&diagnostics).unwrap();
        assert!(!serialized.contains("/private/a.hook"));
        assert!(!serialized.contains("/private/b.hook"));
    }

    #[test]
    fn extension_commands_use_argument_boundaries_and_redact_invalid_inputs() {
        let subtitle = PlaybackFilePath::new("/tmp/external subtitle.srt");
        assert_eq!(
            build_external_subtitle_command(&subtitle, true).unwrap(),
            ["sub-add", "/tmp/external subtitle.srt", "select"]
        );
        assert_eq!(
            build_external_subtitle_command(&subtitle, false).unwrap(),
            ["sub-add", "/tmp/external subtitle.srt", "auto"]
        );

        let profile = VideoProfileName::new("cinema");
        assert_eq!(
            build_apply_profile_command(&profile).unwrap(),
            ["apply-profile", "cinema", "apply"]
        );

        let shaders = [
            PlaybackFilePath::new("/tmp/a shader.hook"),
            PlaybackFilePath::new("/tmp/b.shader.glsl"),
        ];
        assert_eq!(
            build_shader_commands(&shaders).unwrap(),
            vec![
                vec![
                    "change-list",
                    "glsl-shaders",
                    "set",
                    "/tmp/a shader.hook"
                ],
                vec![
                    "change-list",
                    "glsl-shaders",
                    "append",
                    "/tmp/b.shader.glsl"
                ],
            ]
        );
        assert_eq!(
            build_shader_commands(&[]).unwrap(),
            vec![vec!["change-list", "glsl-shaders", "clr", ""]]
        );
        for (mode, flag) in [
            (PlaybackScreenshotMode::VideoOnly, "video"),
            (PlaybackScreenshotMode::VideoWithSubtitles, "subtitles"),
            (PlaybackScreenshotMode::Window, "window"),
        ] {
            assert_eq!(
                build_screenshot_command(
                    &PlaybackFilePath::new("/tmp/frame with subtitles.png",),
                    mode,
                )
                .unwrap(),
                ["screenshot-to-file", "/tmp/frame with subtitles.png", flag,]
            );
        }

        let invalid = VideoProfileName::new("private-profile\nsecret");
        let error = build_apply_profile_command(&invalid).unwrap_err();
        assert_eq!(error.kind, PlaybackErrorKind::Command);
        let debug = format!("{error:?}");
        assert!(!debug.contains("private-profile"));
        assert!(!debug.contains("secret"));

        let invalid_path =
            PlaybackFilePath::new("/tmp/private-path\nsecret.png");
        let error = build_screenshot_command(
            &invalid_path,
            PlaybackScreenshotMode::VideoOnly,
        )
        .unwrap_err();
        assert_eq!(error.kind, PlaybackErrorKind::Command);
        let debug = format!("{error:?}");
        assert!(!debug.contains("private-path"));
        assert!(!debug.contains("secret.png"));
    }

    #[test]
    fn native_window_capabilities_report_policy_gated_extensions() {
        let deterministic = mpv_capabilities(
            PlaybackTarget::MPV_NATIVE_WINDOW,
            MpvConfigPolicy::Deterministic,
        );
        assert!(!deterministic.integrated_presentation);
        assert!(!deterministic.native_window_fallback);
        assert!(!deterministic.native_hdr);
        assert!(deterministic.content_fit);
        assert!(deterministic.external_subtitle_loading);
        assert!(deterministic.chapter_selection);
        assert!(deterministic.edition_selection);
        assert!(deterministic.screenshot);
        assert!(deterministic.video_shader_passthrough);
        assert!(!deterministic.video_profile_passthrough);

        let trusted = mpv_capabilities(
            PlaybackTarget::MPV_NATIVE_WINDOW,
            MpvConfigPolicy::TrustedUser,
        );
        assert!(trusted.video_profile_passthrough);
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    #[test]
    fn vulkan_composited_target_selects_only_the_libmpv_profile() {
        let composited = mpv_session_config(
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            MpvConfigPolicy::TrustedUser,
            Some(MpvVulkanOutputProfile::for_mode(
                ferrex_player_mpv::render::MpvVulkanOutputMode::ScRgb,
            )),
        );
        assert_eq!(
            composited,
            MpvSessionConfig::vulkan_composited(
                ferrex_player_mpv::render::MpvVulkanOutputMode::ScRgb
            )
        );
        assert_eq!(
            composited.config_policy(),
            MpvConfigPolicy::Deterministic,
            "trusted native-window config must not leak into composition"
        );

        for target in [
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackTarget::MPV_INTEGRATED,
        ] {
            assert_eq!(
                mpv_session_config(target, MpvConfigPolicy::TrustedUser, None,),
                MpvSessionConfig::native_window_with_config_policy(
                    MpvConfigPolicy::TrustedUser
                )
            );
        }
    }

    #[test]
    fn mpv_config_policy_parser_is_fail_closed_and_does_not_need_global_env() {
        assert!(mpv_native_controls_enabled(
            PlaybackTarget::MPV_NATIVE_WINDOW
        ));
        assert!(!mpv_native_controls_enabled(PlaybackTarget::MPV_INTEGRATED));
        assert!(!mpv_native_controls_enabled(
            PlaybackTarget::MPV_VULKAN_COMPOSITED
        ));
        assert!(mpv_uses_native_fullscreen_property(
            PlaybackTarget::MPV_NATIVE_WINDOW
        ));
        assert!(!mpv_uses_native_fullscreen_property(
            PlaybackTarget::MPV_VULKAN_COMPOSITED
        ));
        assert!(!mpv_native_controls_enabled(PlaybackTarget::MPV_AUDIO_ONLY));
        assert!(!mpv_uses_native_fullscreen_property(
            PlaybackTarget::MPV_AUDIO_ONLY
        ));
        assert!(!mpv_property_is_observed(
            PlaybackTarget::MPV_AUDIO_ONLY,
            "window-id"
        ));
        assert!(mpv_property_is_observed(
            PlaybackTarget::MPV_NATIVE_WINDOW,
            "fullscreen"
        ));
        assert!(!mpv_property_is_observed(
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            "fullscreen"
        ));
        assert!(!mpv_property_is_observed(
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            "window-id"
        ));
        assert_eq!(
            parse_mpv_config_policy(None),
            Ok(MpvConfigPolicy::Deterministic)
        );
        assert_eq!(
            parse_mpv_config_policy(Some(OsStr::new("deterministic"))),
            Ok(MpvConfigPolicy::Deterministic)
        );
        assert_eq!(
            parse_mpv_config_policy(Some(OsStr::new("trusted-user"))),
            Ok(MpvConfigPolicy::TrustedUser)
        );
        assert_eq!(parse_mpv_config_policy(Some(OsStr::new("yes"))), Err(()));

        let deterministic = mpv_configuration_diagnostics(
            MpvConfigPolicy::Deterministic,
            MpvLoggingPolicy::default(),
            true,
            true,
        );
        assert_eq!(deterministic.policy, MpvConfigurationPolicy::Deterministic);
        assert!(!deterministic.user_config_enabled);
        assert!(!deterministic.user_scripts_enabled);
        assert!(deterministic.osc_enabled);
        assert!(deterministic.input_bindings_enabled);
        assert!(!deterministic.external_url_resolver_enabled);
        assert_eq!(deterministic.log_verbosity, MpvLogVerbosity::Info);
        assert!(deterministic.startup_verbose_capture);
        assert_eq!(deterministic.active_video_shader_count, None);

        let integrated = mpv_configuration_diagnostics(
            MpvConfigPolicy::Deterministic,
            MpvLoggingPolicy::default(),
            false,
            false,
        );
        assert!(!integrated.osc_enabled);
        assert!(!integrated.input_bindings_enabled);

        let trusted = mpv_configuration_diagnostics(
            MpvConfigPolicy::TrustedUser,
            MpvLoggingPolicy::fixed(MpvLogLevel::Trace),
            true,
            true,
        );
        assert_eq!(trusted.policy, MpvConfigurationPolicy::TrustedUser);
        assert!(trusted.user_config_enabled);
        assert!(trusted.user_scripts_enabled);
        let serialized = serde_json::to_value(trusted).unwrap();
        assert_eq!(serialized["policy"], "trusted_user");
        assert_eq!(serialized["external_url_resolver_enabled"], false);
        assert_eq!(serialized["log_verbosity"], "trace");
        assert_eq!(serialized["startup_verbose_capture"], false);
    }

    #[test]
    fn mpv_log_policy_is_explicit_fail_closed_and_secret_free() {
        assert_eq!(
            parse_mpv_logging_policy(None),
            Ok(MpvLoggingPolicy::default())
        );
        for (name, expected) in [
            ("none", MpvLogLevel::None),
            ("fatal", MpvLogLevel::Fatal),
            ("error", MpvLogLevel::Error),
            ("warn", MpvLogLevel::Warn),
            ("info", MpvLogLevel::Info),
            ("verbose", MpvLogLevel::Verbose),
            ("debug", MpvLogLevel::Debug),
            ("trace", MpvLogLevel::Trace),
        ] {
            let policy =
                parse_mpv_logging_policy(Some(OsStr::new(name))).unwrap();
            assert_eq!(policy, MpvLoggingPolicy::fixed(expected));
            assert!(!policy.startup_verbose_capture);
        }
        assert_eq!(
            parse_mpv_logging_policy(Some(OsStr::new("Bearer private"))),
            Err(())
        );
    }

    #[test]
    fn content_fit_maps_to_deterministic_native_vo_properties() {
        assert_eq!(
            content_fit_properties(PlaybackContentFit::Contain),
            [
                ("keepaspect", MpvNode::Bool(true)),
                ("video-unscaled", MpvNode::String("no".to_string())),
                ("panscan", MpvNode::Double(0.0)),
            ]
        );
        assert_eq!(
            content_fit_properties(PlaybackContentFit::Cover),
            [
                ("keepaspect", MpvNode::Bool(true)),
                ("video-unscaled", MpvNode::String("no".to_string())),
                ("panscan", MpvNode::Double(1.0)),
            ]
        );
        assert_eq!(
            content_fit_properties(PlaybackContentFit::Fill),
            [
                ("keepaspect", MpvNode::Bool(false)),
                ("video-unscaled", MpvNode::String("no".to_string())),
                ("panscan", MpvNode::Double(0.0)),
            ]
        );
        assert_eq!(
            content_fit_properties(PlaybackContentFit::None)[1],
            ("video-unscaled", MpvNode::String("yes".to_string()),)
        );
        assert_eq!(
            content_fit_properties(PlaybackContentFit::ScaleDown)[1],
            (
                "video-unscaled",
                MpvNode::String("downscale-big".to_string()),
            )
        );
    }

    /// Exercise the real worker and EndFile/property ordering on a complete
    /// file and an otherwise identical MP4 with its last few seconds missing.
    #[test]
    #[ignore = "requires finite fast-start MP4s in FERREX_CHANNEL_DIAGNOSTIC_MOVIE and FERREX_CHANNEL_DIAGNOSTIC_INTERRUPTED"]
    fn linked_channel_clock_survives_native_end_file() {
        for (var, interrupted) in [
            ("FERREX_CHANNEL_DIAGNOSTIC_MOVIE", false),
            ("FERREX_CHANNEL_DIAGNOSTIC_INTERRUPTED", true),
        ] {
            let path = std::env::var_os(var).expect("missing diagnostic file");
            let file =
                url::Url::from_file_path(path).expect("absolute file path");
            let mut adapter = MpvPlaybackAdapter::open_empty_for_target(
                SessionGeneration::INITIAL,
                PlaybackTarget::MPV_NATIVE_WINDOW,
                #[cfg(feature = "mpv-vulkan-composited")]
                None,
            )
            .expect("open idle libmpv");
            // Decode in real time without opening a window on the viewer's display.
            adapter
                .worker()
                .unwrap()
                .command_async(["set", "vo", "null"])
                .unwrap();
            adapter
                .apply_command(PlaybackCommand::Load(PlaybackSource::new(file)))
                .unwrap();
            wait_for_smoke_playback(&mut adapter, "channel load");
            adapter
                .apply_command(PlaybackCommand::SetPaused(false))
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                adapter.poll_events();
                let snapshot = adapter.snapshot();
                if snapshot.end_reason.is_some()
                    || snapshot.state == PlaybackState::Failed
                {
                    eprintln!(
                        "Channel native clock: {:?} {:?} / {:?}",
                        snapshot.end_reason,
                        snapshot.position,
                        snapshot.duration
                    );
                    assert_eq!(snapshot.end_reason, Some(EndReason::Eof));
                    assert!(
                        snapshot.last_position_sequence.is_some()
                            && snapshot.duration.is_some()
                    );
                    assert_eq!(
                        crate::update::incomplete_channel_end(snapshot),
                        interrupted
                    );
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "channel playback timed out at {:?}",
                    snapshot.position
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[cfg(all(feature = "mpv", feature = "test-support"))]
    #[test]
    #[ignore = "requires FFmpeg, linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
    fn broadcast_hls_opens_at_the_server_cursor_and_pauses() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
            time::Instant,
        };
        assert_eq!(
            std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(),
            Ok("1")
        );
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let fixture = std::process::Command::new("ffmpeg")
            .current_dir(&root)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=192x108:rate=20",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=channel_layout=mono:sample_rate=48000",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "1:a:0",
                "-c:a",
                "aac",
                "-metadata:s:a:0",
                "language=eng",
                "-metadata:s:a:1",
                "language=spa",
                "-t",
                "16",
                "-c:v",
                "mpeg2video",
                "-threads",
                "1",
                "-g",
                "20",
                "-sc_threshold",
                "1000000000",
                "-f",
                "segment",
                "-segment_time",
                "2",
                "-segment_format",
                "mpegts",
                "%d.ts",
            ])
            .status()
            .unwrap();
        assert!(fixture.success());
        let parts = (0..8)
            .map(|i| std::fs::read(root.join(format!("{i}.ts"))).unwrap())
            .collect::<Vec<_>>();
        std::fs::remove_dir_all(root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let thread = std::thread::spawn(move || {
            let mut requested = vec![];
            let mut starts = Vec::new();
            let mut pending = None;
            let until = Instant::now() + Duration::from_secs(65);
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = String::new();
                let mut input = BufReader::new(&socket);
                if !matches!(input.read_line(&mut request),Ok(n) if n>0) {
                    continue;
                }
                for line in input.lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    assert!(
                        !line
                            .to_ascii_lowercase()
                            .starts_with("authorization:")
                    );
                }
                let path = request.split_whitespace().nth(1).unwrap();
                let asset = path
                    .strip_prefix(
                        "/__ferrex_connect/fixture/api/v1/live/screens/1/",
                    )
                    .unwrap();
                let cursor = asset
                    .strip_prefix("index.m3u8?key=fixture&cursor=")
                    .and_then(|s| s.parse::<usize>().ok());
                let first = cursor.map_or(0, |n| (n / 2000).min(7));
                let mut playlist = format!(
                    "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n"
                );
                for i in first..8 {
                    playlist.push_str(&format!(
                        "#EXTINF:2.000,\n{i}.ts?key=fixture\n"
                    ));
                }
                let (mime, data) = if let Some(cursor) = cursor {
                    pending = Some(cursor);
                    ("application/vnd.apple.mpegurl", playlist.as_bytes())
                } else {
                    let index = asset
                        .strip_suffix(".ts?key=fixture")
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if let Some(cursor) = pending.take() {
                        starts.push((cursor, index));
                    }
                    requested.push(index);
                    ("video/mp2t", parts[index].as_slice())
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = socket.write_all(data);
            }
            (requested, starts)
        });
        // Match the desktop transport. Pause at the current presentation,
        // reopen the same screen further back, and finally jump to its edge.
        for cursor in [8000, 2000, 15999] {
            let url=url::Url::parse(&format!("http://{addr}/__ferrex_connect/fixture/api/v1/live/screens/1/index.m3u8?key=fixture&cursor={cursor}")).unwrap();
            let rewind = cursor == 2000;
            let source = PlaybackSource::new(url)
                .with_broadcast()
                .with_start_paused(rewind);
            let mut player = MpvPlaybackAdapter::open(
                &source,
                Duration::ZERO,
                SessionGeneration::INITIAL,
            )
            .unwrap();
            let until = Instant::now() + Duration::from_secs(18);
            if rewind {
                while Instant::now() < until {
                    player.poll_events();
                    if player.snapshot().last_position_sequence.is_some()
                        && player.snapshot().is_paused()
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert!(
                    player.snapshot().is_paused()
                        && player.snapshot().last_position_sequence.is_some(),
                    "paused rewind: {:?}",
                    player.snapshot()
                );
                let position = player.snapshot().position;
                for _ in 0..12 {
                    std::thread::sleep(Duration::from_millis(20));
                    player.poll_events();
                }
                assert!(
                    player.snapshot().is_paused()
                        && position.abs_diff(player.snapshot().position)
                            < Duration::from_millis(150)
                );
                player
                    .apply_command(PlaybackCommand::SetPaused(false))
                    .unwrap();
            }
            // The rewind must resume across a segment boundary without
            // resetting the playback clock or opening a different file.
            let threshold = if rewind { 2300 } else { 200 };
            let mut paused = false;
            while Instant::now() < until {
                player.poll_events();
                if !paused
                    && player.snapshot().position
                        > Duration::from_millis(threshold)
                {
                    player
                        .apply_command(PlaybackCommand::SetPaused(true))
                        .unwrap();
                    paused = true;
                } else if paused && player.snapshot().is_paused() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                paused && player.snapshot().is_paused(),
                "cursor {cursor}, decoder: {:?}",
                player.snapshot()
            );
            if cursor == 8000 {
                // Switching languages goes through the same player controls
                // as a movie. Keep the presentation and its pause intact.
                let tracks = &player.snapshot().tracks;
                assert_eq!(tracks.audio.len(), 2);
                let selected =
                    tracks.selected_audio.as_ref().expect("active audio track");
                let other = tracks
                    .audio
                    .iter()
                    .find(|track| &track.id != selected)
                    .unwrap()
                    .id
                    .clone();
                player
                    .apply_command(PlaybackCommand::SelectAudio(other.clone()))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                while player.snapshot().tracks.selected_audio.as_ref()
                    != Some(&other)
                    && Instant::now() < deadline
                {
                    player.poll_events();
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert_eq!(
                    player.snapshot().tracks.selected_audio.as_ref(),
                    Some(&other)
                );
                assert!(player.snapshot().is_paused());
            }
            player.apply_command(PlaybackCommand::Stop).unwrap();
        }
        stopped.store(true, Ordering::Relaxed);
        let (requested, starts) = thread.join().unwrap();
        for (cursor, expected) in [(8000, 4), (2000, 1), (15999, 7)] {
            assert_eq!(
                starts.iter().find(|(at, _)| *at == cursor),
                Some(&(cursor, expected)),
                "cursor {cursor}, starts {starts:?}, segments {requested:?}"
            );
        }
    }

    /// The 24 fps fixture has keyframes every two seconds. Seek inside a GOP
    /// to a frame at 6.25 s and retain the guard before a nominal scene edge.
    #[cfg(all(feature = "mpv", feature = "test-support"))]
    #[test]
    #[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
    fn linked_exact_cue_seek_waits_for_a_physical_landing() {
        use ferrex_client_core::playback::cues::CUE_GUARD_MS;
        use std::time::Instant;

        assert_eq!(
            std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(),
            Ok("1")
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ferrex-transcode/src/hardware/films/hd.mkv")
            .canonicalize()
            .unwrap();
        let source =
            PlaybackSource::new(url::Url::from_file_path(path).unwrap())
                .with_start_paused(true);
        let mut adapter = MpvPlaybackAdapter::open(
            &source,
            Duration::from_secs(2),
            SessionGeneration::INITIAL,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            adapter.poll_events();
            if adapter.cue_position_ready()
                && adapter.snapshot().is_paused()
                && adapter.snapshot().last_position_sequence.is_some()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "opening the fixture: {:?}",
                adapter.snapshot()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = adapter.snapshot().last_sequence.unwrap();
        let target = Duration::from_millis(6_250);
        // A real frame boundary 20 frames later. The guarded ideal
        // target at 6.283 s rounds down to the frame at 6.250 s.
        let onset = Duration::from_millis(7_083);
        adapter
            .apply_command(PlaybackCommand::SeekAbsolute(target))
            .unwrap();
        let seek = adapter.absolute_seeks.active.expect("submitted exact seek");
        assert!(!adapter.cue_position_ready());
        assert!(adapter.snapshot().last_seek_landing.is_none());
        assert!(adapter.snapshot().last_seek_completion_sequence.is_none());

        // Process real replies individually so a command acceptance and its
        // subsequent position query cannot be confused in a coalesced batch.
        let mut accepted = false;
        let mut moved = false;
        let mut restarted = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        let landing = 'wait: loop {
            let events = adapter.worker.as_ref().unwrap().drain_events();
            for event in events {
                match &event {
                    MpvEvent::Seek => moved = true,
                    MpvEvent::PlaybackRestart if moved => restarted = true,
                    MpvEvent::AsyncReply(reply) if reply.id == seek => {
                        assert!(reply.result.is_ok());
                        accepted = true;
                    }
                    _ => {}
                }
                let position_reply = matches!(&event, MpvEvent::AsyncReply(reply)
                    if Some(reply.id) == adapter.absolute_seeks.query);
                adapter.handle_event(event);
                let snapshot = adapter.snapshot();
                if position_reply {
                    assert!(accepted && moved && restarted);
                    let done = snapshot.last_seek_completion_sequence.unwrap();
                    assert!(done > before);
                    assert_eq!(snapshot.last_position_sequence, Some(done));
                    assert_eq!(
                        snapshot.last_seek_landing,
                        Some(snapshot.position)
                    );
                    break 'wait snapshot.position;
                }
                assert!(snapshot.last_seek_completion_sequence.is_none());
                assert!(snapshot.last_seek_landing.is_none());
                assert!(!adapter.cue_position_ready());
            }
            assert!(
                Instant::now() < deadline,
                "waiting for landing: {:?}",
                adapter.snapshot()
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let frame = Duration::from_millis(42);
        assert!(landing.abs_diff(target) <= frame, "landing {landing:?}");
        assert!(
            landing + Duration::from_millis(CUE_GUARD_MS) <= onset,
            "late scene landing {landing:?}"
        );
        adapter.apply_command(PlaybackCommand::Stop).unwrap();
    }

    #[test]
    #[ignore = "requires FERREX_MPV_SMOKE_MEDIA and a working desktop VO"]
    fn linked_idle_receiver_start_confirms_zero_and_resume_loads() {
        use std::time::Instant;
        let source = smoke_source_from_environment("Ferrex receiver start");
        for resume in [Duration::ZERO, Duration::from_secs(15)] {
            let mut adapter = MpvPlaybackAdapter::open_empty_for_target(
                SessionGeneration::INITIAL,
                PlaybackTarget::MPV_NATIVE_WINDOW,
                #[cfg(feature = "mpv-vulkan-composited")]
                None,
            )
            .expect("allocate the production idle receiver runtime");
            let id = uuid::Uuid::new_v4();
            let deadline = Instant::now() + Duration::from_secs(8);
            adapter
                .submit_companion_start_with_preferences(
                    id,
                    &source,
                    resume,
                    deadline,
                    Default::default(),
                )
                .expect("submit the first authorized load");
            let witness = loop {
                if let Some(result) = adapter.take_companion_start(id) {
                    break result.expect(
                        "the real native load must produce a Started witness",
                    );
                }
                assert!(
                    Instant::now() < deadline,
                    "no native Started witness: {:?}",
                    adapter.snapshot()
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(witness.correlation, id);
            assert!(witness.snapshot.state.is_active());
            assert!(witness.snapshot.last_sequence.is_some());
            while adapter.snapshot().position < resume {
                adapter.poll_events();
                assert!(
                    Instant::now() < deadline,
                    "saved offset was not observed"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            adapter.apply_command(PlaybackCommand::Stop).unwrap();
        }
    }

    #[test]
    #[ignore = "requires FERREX_MPV_SMOKE_MEDIA or FERREX_MPV_SMOKE_URL and a working desktop VO"]
    fn linked_native_window_load_control_fullscreen_stop_and_close_smoke() {
        let source = smoke_source_from_environment("Ferrex mpv smoke");
        let resume_position = Duration::from_millis(250);
        let mut adapter = MpvPlaybackAdapter::open(
            &source,
            resume_position,
            SessionGeneration::INITIAL,
        )
        .expect("native-window adapter starts");

        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            adapter.poll_events();
            match adapter.snapshot().state {
                PlaybackState::Playing | PlaybackState::Paused => break,
                PlaybackState::Failed => {
                    panic!(
                        "mpv load failed: {:?}",
                        adapter.snapshot().last_error
                    )
                }
                _ if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                state => panic!("mpv did not start before deadline: {state:?}"),
            }
        }

        let metadata_deadline =
            std::time::Instant::now() + Duration::from_secs(3);
        while (adapter.snapshot().duration.is_none()
            || adapter.snapshot().position < resume_position
            || adapter.snapshot().tracks.audio.is_empty()
            || adapter.snapshot().video.is_none()
            || adapter.mapper.mpv_version.is_none()
            || adapter.mapper.ffmpeg_version.is_none()
            || adapter.mapper.current_vo.is_none()
            || !adapter.mapper.vo_configured)
            && std::time::Instant::now() < metadata_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(adapter.snapshot().duration.is_some());
        assert!(adapter.snapshot().position >= resume_position);
        assert!(!adapter.snapshot().tracks.audio.is_empty());
        assert!(adapter.snapshot().video.is_some());
        assert!(adapter.mapper.mpv_version.is_some());
        assert!(adapter.mapper.ffmpeg_version.is_some());
        assert!(adapter.mapper.current_vo.is_some());
        assert!(adapter.mapper.vo_configured);
        let diagnostics = adapter.diagnostics(BackendRequest::Exact(
            PlaybackTarget::MPV_NATIVE_WINDOW,
        ));
        assert!(diagnostics.versions.client_api.is_some());
        assert!(diagnostics.versions.mpv.is_some());
        assert!(diagnostics.versions.ffmpeg.is_some());
        assert!(diagnostics.versions.libplacebo.is_some());
        let configuration = diagnostics
            .mpv_configuration
            .as_ref()
            .expect("mpv configuration policy is diagnostic");
        assert_eq!(
            configuration.policy,
            match adapter.config_policy {
                MpvConfigPolicy::Deterministic => {
                    MpvConfigurationPolicy::Deterministic
                }
                MpvConfigPolicy::TrustedUser => {
                    MpvConfigurationPolicy::TrustedUser
                }
            }
        );
        assert_eq!(
            configuration.user_config_enabled,
            adapter.config_policy.user_config_enabled()
        );
        assert!(!configuration.external_url_resolver_enabled);
        assert_eq!(diagnostics.output.vo_configured, Some(true));
        assert!(diagnostics.output.video_output.is_some());
        assert!(diagnostics.output.gpu_context.is_some());
        assert!(diagnostics.output.output_video.is_some());
        assert!(!adapter.startup_diagnostics_active);

        if let Some(path) =
            std::env::var_os("FERREX_MPV_SMOKE_EXTERNAL_SUBTITLE")
        {
            let path = std::fs::canonicalize(std::path::PathBuf::from(path))
                .expect("external subtitle fixture exists");
            let existing = adapter
                .snapshot()
                .tracks
                .subtitles
                .iter()
                .map(|track| track.id.clone())
                .collect::<Vec<_>>();
            adapter
                .apply_command(PlaybackCommand::AddExternalSubtitle {
                    source: PlaybackFilePath::new(path),
                    select: true,
                })
                .expect("external subtitle request is accepted");
            let subtitle_deadline =
                std::time::Instant::now() + Duration::from_secs(3);
            while !adapter.snapshot().tracks.subtitles.iter().any(|track| {
                track.is_external
                    && !existing.contains(&track.id)
                    && adapter.snapshot().tracks.selected_subtitle.as_ref()
                        == Some(&track.id)
            }) && std::time::Instant::now() < subtitle_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            let external = adapter
                .snapshot()
                .tracks
                .subtitles
                .iter()
                .find(|track| {
                    track.is_external && !existing.contains(&track.id)
                })
                .expect("mpv exposes the added external subtitle");
            assert_eq!(external.kind, SubtitleKind::Text);
            assert_eq!(
                adapter.snapshot().tracks.selected_subtitle.as_ref(),
                Some(&external.id)
            );
        }

        adapter
            .apply_command(PlaybackCommand::SetPaused(true))
            .expect("pause request is accepted");
        let pause_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while adapter.snapshot().state != PlaybackState::Paused
            && std::time::Instant::now() < pause_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(adapter.snapshot().state, PlaybackState::Paused);

        adapter
            .apply_command(PlaybackCommand::SetVolume(0.35))
            .expect("volume request is accepted");
        adapter
            .apply_command(PlaybackCommand::SetMuted(true))
            .expect("mute request is accepted");
        adapter
            .apply_command(PlaybackCommand::SetSpeed(1.25))
            .expect("speed request is accepted");
        adapter
            .apply_command(PlaybackCommand::SetContentFit(
                PlaybackContentFit::Cover,
            ))
            .expect("content-fit request is accepted");
        let controls_deadline =
            std::time::Instant::now() + Duration::from_secs(2);
        while ((adapter.snapshot().volume - 0.35).abs() > 0.001
            || !adapter.snapshot().muted
            || (adapter.snapshot().speed - 1.25).abs() > 0.001)
            && std::time::Instant::now() < controls_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!((adapter.snapshot().volume - 0.35).abs() <= 0.001);
        assert!(adapter.snapshot().muted);
        assert!((adapter.snapshot().speed - 1.25).abs() <= 0.001);
        assert_eq!(adapter.snapshot().content_fit, PlaybackContentFit::Cover);

        // Exercise explicit local extension inputs without relying on user
        // config. The observed shader count proves mpv accepted the runtime
        // list while diagnostics retain only the count, never the path.
        let artifact_stem = format!(
            "ferrex-mpv-smoke-{}-{}",
            std::process::id(),
            adapter.snapshot().generation.get()
        );
        let shader_path =
            std::env::temp_dir().join(format!("{artifact_stem}.hook"));
        let screenshot_path =
            std::env::temp_dir().join(format!("{artifact_stem}.png"));
        let _ = std::fs::remove_file(&shader_path);
        let _ = std::fs::remove_file(&screenshot_path);
        std::fs::write(
            &shader_path,
            "#!HOOK MAIN\n#!BIND HOOKED\nvec4 hook() { return HOOKED_tex(HOOKED_pos); }\n",
        )
        .expect("write temporary identity shader");
        adapter
            .apply_command(PlaybackCommand::SetVideoShaders(vec![
                PlaybackFilePath::new(shader_path.clone()),
            ]))
            .expect("shader passthrough request is accepted");
        let shader_deadline =
            std::time::Instant::now() + Duration::from_secs(3);
        while adapter.mapper.active_video_shader_count != Some(1)
            && std::time::Instant::now() < shader_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(adapter.mapper.active_video_shader_count, Some(1));

        adapter
            .apply_command(PlaybackCommand::CaptureScreenshot {
                output: PlaybackFilePath::new(screenshot_path.clone()),
                mode: PlaybackScreenshotMode::VideoWithSubtitles,
            })
            .expect("screenshot request is accepted");
        let screenshot_deadline =
            std::time::Instant::now() + Duration::from_secs(3);
        while std::fs::metadata(&screenshot_path)
            .map(|metadata| metadata.len() == 0)
            .unwrap_or(true)
            && std::time::Instant::now() < screenshot_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            std::fs::metadata(&screenshot_path)
                .is_ok_and(|metadata| metadata.len() > 0),
            "mpv did not write the requested screenshot"
        );

        adapter
            .apply_command(PlaybackCommand::SetVideoShaders(Vec::new()))
            .expect("shader clear request is accepted");
        let shader_clear_deadline =
            std::time::Instant::now() + Duration::from_secs(3);
        while adapter.mapper.active_video_shader_count != Some(0)
            && std::time::Instant::now() < shader_clear_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(adapter.mapper.active_video_shader_count, Some(0));
        std::fs::remove_file(shader_path).expect("remove temporary shader");
        std::fs::remove_file(screenshot_path)
            .expect("remove temporary screenshot");

        let audio_target = adapter
            .snapshot()
            .tracks
            .audio
            .iter()
            .find(|track| {
                Some(&track.id)
                    != adapter.snapshot().tracks.selected_audio.as_ref()
            })
            .or_else(|| adapter.snapshot().tracks.audio.first())
            .map(|track| track.id.clone())
            .expect("smoke fixture exposes an audio track");
        adapter
            .apply_command(PlaybackCommand::SelectAudio(audio_target.clone()))
            .expect("audio selection request is accepted");
        let audio_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while adapter.snapshot().tracks.selected_audio.as_ref()
            != Some(&audio_target)
            && std::time::Instant::now() < audio_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            adapter.snapshot().tracks.selected_audio.as_ref(),
            Some(&audio_target)
        );

        if let Some(subtitle_target) = adapter
            .snapshot()
            .tracks
            .subtitles
            .first()
            .map(|track| track.id.clone())
        {
            adapter
                .apply_command(PlaybackCommand::SelectSubtitle(Some(
                    subtitle_target.clone(),
                )))
                .expect("subtitle selection request is accepted");
            let subtitle_deadline =
                std::time::Instant::now() + Duration::from_secs(2);
            while adapter.snapshot().tracks.selected_subtitle.as_ref()
                != Some(&subtitle_target)
                && std::time::Instant::now() < subtitle_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                adapter.snapshot().tracks.selected_subtitle.as_ref(),
                Some(&subtitle_target)
            );

            adapter
                .apply_command(PlaybackCommand::SelectSubtitle(None))
                .expect("subtitle disable request is accepted");
            let subtitle_off_deadline =
                std::time::Instant::now() + Duration::from_secs(2);
            while adapter.snapshot().tracks.selected_subtitle.is_some()
                && std::time::Instant::now() < subtitle_off_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(adapter.snapshot().tracks.selected_subtitle.is_none());
        }

        if let Some(chapter_target) = adapter
            .snapshot()
            .chapters
            .get(1)
            .or_else(|| adapter.snapshot().chapters.first())
            .map(|chapter| chapter.id.clone())
        {
            adapter
                .apply_command(PlaybackCommand::SelectChapter(
                    chapter_target.clone(),
                ))
                .expect("chapter selection request is accepted");
            let chapter_deadline =
                std::time::Instant::now() + Duration::from_secs(2);
            while adapter.snapshot().current_chapter.as_ref()
                != Some(&chapter_target)
                && std::time::Instant::now() < chapter_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                adapter.snapshot().current_chapter.as_ref(),
                Some(&chapter_target)
            );
        }

        if let Some(edition_target) = adapter
            .snapshot()
            .editions
            .first()
            .map(|edition| edition.id.clone())
        {
            adapter
                .apply_command(PlaybackCommand::SelectEdition(
                    edition_target.clone(),
                ))
                .expect("edition selection request is accepted");
            let edition_deadline =
                std::time::Instant::now() + Duration::from_secs(2);
            while adapter.snapshot().current_edition.as_ref()
                != Some(&edition_target)
                && std::time::Instant::now() < edition_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                adapter.snapshot().current_edition.as_ref(),
                Some(&edition_target)
            );
        }

        for expected_fullscreen in [true, false] {
            adapter
                .apply_command(PlaybackCommand::SetFullscreen(
                    expected_fullscreen,
                ))
                .expect("fullscreen request is accepted");
            let fullscreen_deadline =
                std::time::Instant::now() + Duration::from_secs(3);
            while adapter.snapshot().fullscreen != expected_fullscreen
                && std::time::Instant::now() < fullscreen_deadline
            {
                adapter.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                adapter.snapshot().fullscreen,
                expected_fullscreen,
                "mpv did not confirm the requested fullscreen state"
            );
        }

        adapter
            .apply_command(PlaybackCommand::SeekAbsolute(
                Duration::from_millis(500),
            ))
            .expect("absolute seek request is accepted");
        let absolute_seek_deadline =
            std::time::Instant::now() + Duration::from_secs(2);
        while (adapter.snapshot().state == PlaybackState::Seeking
            || adapter.snapshot().position < Duration::from_millis(400))
            && std::time::Instant::now() < absolute_seek_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        let absolute_position = adapter.snapshot().position;
        assert!(absolute_position >= Duration::from_millis(400));

        adapter
            .apply_command(PlaybackCommand::SeekRelative(
                DurationDelta::Forward(Duration::from_millis(250)),
            ))
            .expect("relative seek request is accepted");
        let relative_seek_deadline =
            std::time::Instant::now() + Duration::from_secs(2);
        while (adapter.snapshot().state == PlaybackState::Seeking
            || adapter.snapshot().position
                < absolute_position.saturating_add(Duration::from_millis(100)))
            && std::time::Instant::now() < relative_seek_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            adapter.snapshot().position
                >= absolute_position.saturating_add(Duration::from_millis(100))
        );

        adapter
            .apply_command(PlaybackCommand::SetPaused(false))
            .expect("play request is accepted");
        let play_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while adapter.snapshot().state != PlaybackState::Playing
            && std::time::Instant::now() < play_deadline
        {
            adapter.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(adapter.snapshot().state, PlaybackState::Playing);

        adapter
            .apply_command(PlaybackCommand::Stop)
            .expect("stop request is accepted");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            adapter.poll_events();
            if adapter.snapshot().end_reason == Some(EndReason::Stopped) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "mpv stop did not produce a terminal event: {:?}",
                adapter.snapshot()
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // Exercise natural EOF independently from explicit stop, then load one
        // final generation to prove that a normal native-window close remains
        // distinguishable from EOF and cannot auto-advance an episode.
        adapter
            .apply_command(PlaybackCommand::Load(source.clone()))
            .expect("replacement load is accepted after stop");
        wait_for_smoke_playback(&mut adapter, "replacement load");
        let duration = adapter
            .snapshot()
            .duration
            .expect("smoke fixture has a finite duration");
        adapter
            .apply_command(PlaybackCommand::SeekAbsolute(
                duration.saturating_sub(Duration::from_millis(300)),
            ))
            .expect("near-EOF seek is accepted");
        adapter
            .apply_command(PlaybackCommand::SetPaused(false))
            .expect("near-EOF playback resumes");
        let eof_deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            adapter.poll_events();
            if adapter.snapshot().end_reason == Some(EndReason::Eof) {
                break;
            }
            assert!(
                std::time::Instant::now() < eof_deadline,
                "mpv did not produce natural EOF: {:?}",
                adapter.snapshot()
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        adapter
            .apply_command(PlaybackCommand::Load(source.clone()))
            .expect("post-EOF load is accepted");
        wait_for_smoke_playback(&mut adapter, "post-EOF load");

        adapter
            .worker()
            .expect("native owner remains available")
            .command_async(["quit"])
            .expect("native close-equivalent quit is accepted");
        let close_deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            adapter.poll_events();
            if adapter.snapshot().end_reason == Some(EndReason::Closed) {
                break;
            }
            assert!(
                std::time::Instant::now() < close_deadline,
                "mpv close did not produce an orderly terminal event: {:?}",
                adapter.snapshot()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "requires FERREX_MPV_SMOKE_MEDIA or FERREX_MPV_SMOKE_URL and a working desktop VO"]
    fn linked_native_window_load_stop_lifecycle_stress() {
        let source =
            smoke_source_from_environment("Ferrex mpv lifecycle stress");
        let cycles = std::env::var("FERREX_MPV_STRESS_CYCLES")
            .map(|value| {
                value
                    .parse::<u64>()
                    .expect("FERREX_MPV_STRESS_CYCLES is an integer")
            })
            .unwrap_or(100);
        assert!(
            (1..=1_000).contains(&cycles),
            "FERREX_MPV_STRESS_CYCLES must be between 1 and 1000"
        );

        let started = std::time::Instant::now();
        let mut baseline_resources = None;
        let mut final_resources = None;
        let mut peak_resident_kib = 0;
        let mut peak_open_fds = 0;
        for cycle in 1..=cycles {
            let mut adapter = MpvPlaybackAdapter::open(
                &source,
                Duration::ZERO,
                SessionGeneration::new(cycle),
            )
            .unwrap_or_else(|error| {
                panic!("native-window cycle {cycle}/{cycles} failed to start: {error}")
            });
            wait_for_smoke_playback(
                &mut adapter,
                &format!("lifecycle cycle {cycle}/{cycles}"),
            );
            assert!(
                adapter.mapper.vo_configured,
                "cycle {cycle}/{cycles} did not configure a native VO"
            );

            adapter.apply_command(PlaybackCommand::Stop).unwrap_or_else(
                |error| panic!("cycle {cycle}/{cycles} rejected stop: {error}"),
            );
            let stop_deadline =
                std::time::Instant::now() + Duration::from_secs(5);
            loop {
                adapter.poll_events();
                if adapter.snapshot().end_reason == Some(EndReason::Stopped) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < stop_deadline,
                    "cycle {cycle}/{cycles} did not stop cleanly: {:?}",
                    adapter.snapshot()
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(adapter);

            let resources = process_resource_sample();
            if let Some(resources) = resources {
                baseline_resources.get_or_insert(resources);
                final_resources = Some(resources);
                peak_resident_kib =
                    peak_resident_kib.max(resources.resident_kib);
                peak_open_fds = peak_open_fds.max(resources.open_fds);
            }
            if cycle == cycles || cycle % 10 == 0 {
                if let Some(resources) = resources {
                    eprintln!(
                        "native-mpv lifecycle stress: {cycle}/{cycles} cycles complete; rss={} KiB, fds={}",
                        resources.resident_kib, resources.open_fds
                    );
                } else {
                    eprintln!(
                        "native-mpv lifecycle stress: {cycle}/{cycles} cycles complete"
                    );
                }
            }
        }
        eprintln!(
            "native-mpv lifecycle stress completed {cycles} fresh load/stop/window cycles in {:.2?}",
            started.elapsed()
        );

        if let (Some(baseline), Some(final_sample)) =
            (baseline_resources, final_resources)
        {
            let resident_growth_kib = final_sample
                .resident_kib
                .saturating_sub(baseline.resident_kib);
            let fd_growth =
                final_sample.open_fds.saturating_sub(baseline.open_fds);
            eprintln!(
                "native-mpv lifecycle resources: baseline_rss={} KiB, final_rss={} KiB, peak_rss={} KiB, rss_growth={} KiB, baseline_fds={}, final_fds={}, peak_fds={}, fd_growth={}",
                baseline.resident_kib,
                final_sample.resident_kib,
                peak_resident_kib,
                resident_growth_kib,
                baseline.open_fds,
                final_sample.open_fds,
                peak_open_fds,
                fd_growth
            );

            if let Some(limit_mib) =
                optional_stress_limit("FERREX_MPV_STRESS_MAX_RSS_GROWTH_MIB")
            {
                assert!(
                    resident_growth_kib <= limit_mib.saturating_mul(1_024),
                    "native-mpv lifecycle RSS grew by {resident_growth_kib} KiB, above the configured {limit_mib} MiB limit"
                );
            }
            if let Some(limit) =
                optional_stress_limit("FERREX_MPV_STRESS_MAX_FD_GROWTH")
            {
                let limit = usize::try_from(limit).unwrap_or(usize::MAX);
                assert!(
                    fd_growth <= limit,
                    "native-mpv lifecycle file descriptors grew by {fd_growth}, above the configured limit {limit}"
                );
            }
        }
    }

    #[test]
    fn duration_delta_retains_signed_seconds_for_mpv_seek() {
        assert_eq!(
            DurationDelta::Backward(Duration::from_millis(1_500))
                .as_seconds_f64(),
            -1.5
        );
        assert_eq!(PlaybackContentFit::Contain, PlaybackContentFit::Contain);
    }
}
