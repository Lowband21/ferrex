use std::{
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};

pub use ferrex_client_core::playback::FilmQuality;
use serde::Serialize;
use url::Url;
use zeroize::Zeroize;

use crate::film::OpenFilm;

/// Monotonically increasing identity for a playback session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionGeneration(u64);

impl SessionGeneration {
    pub const INITIAL: Self = Self(1);

    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// Ordering assigned by the serialized backend event owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventSequence(u64);

impl EventSequence {
    pub const FIRST: Self = Self(1);

    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// A value that must not reveal its contents through normal diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct SensitiveValue(String);

impl SensitiveValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Deliberately expose this value to a backend adapter.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SensitiveValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

impl Drop for SensitiveValue {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PlaybackHttpHeader {
    pub name: String,
    pub value: SensitiveValue,
}

impl PlaybackHttpHeader {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: SensitiveValue::new(value),
        }
    }
}

impl fmt::Debug for PlaybackHttpHeader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaybackHttpHeader")
            .field("name", &self.name)
            .field("value", &self.value)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PlaybackCookie {
    pub name: String,
    pub value: SensitiveValue,
}

impl PlaybackCookie {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: SensitiveValue::new(value),
        }
    }
}

impl fmt::Debug for PlaybackCookie {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaybackCookie")
            .field("name", &self.name)
            .field("value", &self.value)
            .finish()
    }
}

/// Semantic user intent plus local identities retained only for same-provider retries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackPreferenceIntent {
    pub local_target: Option<PlaybackTarget>,
    pub local_audio_id: Option<TrackId>,
    pub local_subtitle_id: Option<TrackId>,
    pub subtitle_mode: ferrex_core::api::types::playback_defaults::SubtitleMode,
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
}

/// File-local listening preferences. The backend reads ReplayGain tags
/// directly and leaves untagged audio at unity gain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MusicGain {
    #[default]
    Off,
    Track,
    Album,
}

impl MusicGain {
    pub fn next_mode(self) -> Self {
        match self {
            Self::Off => Self::Track,
            Self::Track => Self::Album,
            Self::Album => Self::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Leveling off",
            Self::Track => "Track gain",
            Self::Album => "Album gain",
        }
    }
}

/// Media source plus authentication material.
///
/// `Debug` intentionally omits the path, query, fragment, header values, and
/// cookie values. Adapters must pass this structure directly instead of
/// reconstructing a URL in a loggable command line.
#[derive(Clone, PartialEq, Eq)]
pub struct PlaybackSource {
    film: Option<OpenFilm>,
    track_intent: Option<TrackPreferenceIntent>,
    dialogue: Option<String>,
    episode_sequence: Option<
        std::sync::Arc<ferrex_core::api::types::catalog::EpisodeSequence>,
    >,
    playback_defaults:
        Option<ferrex_core::api::types::playback_defaults::PlaybackDefaults>,
    uri: Url,
    title: Option<String>,
    audio_only: bool,
    /// Only the built-in, pre-login audio diagnostic can set this.
    #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
    pub(crate) silent_probe: bool,
    pub(crate) broadcast: bool,
    pub(crate) aac_clock: Option<super::AacClock>,
    pub(crate) video_interval: Option<(u64, u64)>,
    pub(crate) music_gain: MusicGain,
    /// The color of the bars, as red, green and blue.
    pub(crate) spectrum: Option<[u8; 3]>,
    pub(crate) music_format: Option<(u16, u32)>,
    start_paused: bool,
    headers: Vec<PlaybackHttpHeader>,
    cookies: Vec<PlaybackCookie>,
}

impl PlaybackSource {
    /// Process-owned local HTTP facade; backend proxy discovery must not send
    /// this capability or its authorization material to an external proxy.
    pub fn is_direct_bridge(&self) -> bool {
        self.uri.scheme() == "http"
            && self.uri.host_str() == Some("127.0.0.1")
            && self.uri.port().is_some()
            && self.uri.path().starts_with("/__ferrex_connect/")
    }

    pub fn new(uri: Url) -> Self {
        Self {
            film: None,
            uri,
            playback_defaults: None,
            episode_sequence: None,
            track_intent: None,
            dialogue: None,
            title: None,
            audio_only: false,
            #[cfg(all(
                target_os = "linux",
                feature = "mpv-vulkan-composited"
            ))]
            silent_probe: false,
            broadcast: false,
            aac_clock: None,
            video_interval: None,
            music_gain: MusicGain::Off,
            spectrum: None,
            music_format: None,
            start_paused: false,
            headers: Vec::new(),
            cookies: Vec::new(),
        }
    }

    /// Where this came from, which is also where another one comes from when
    /// mpv does not get on with it.
    pub(crate) fn with_film(mut self, film: OpenFilm) -> Self {
        self.film = Some(film);
        self
    }

    pub(crate) fn film(&self) -> Option<&OpenFilm> {
        self.film.as_ref()
    }

    /// Where this begins, whatever place anybody had in mind: it is another
    /// cut, where that place means nothing.
    pub(crate) fn starts_at(&self) -> Option<Duration> {
        let at = self.film()?.start().starts_at_ms?;
        Some(Duration::from_millis(at))
    }

    /// Isolate one bounded scene on the original clock. A child must never
    /// replan, select the parent's queue or publish the parent's session.
    pub fn scene_source(
        &self,
        session: uuid::Uuid,
        target_ms: u64,
        end_ms: u64,
    ) -> Option<Self> {
        let film = self.film()?;
        if film.start().stream.is_some()
            || film.original_session() != Some(session)
            || target_ms >= end_ms
            || self.video_interval.is_some()
        {
            return None;
        }
        let mut clip = self.clone();
        clip.film = None;
        clip.episode_sequence = None;
        clip.video_interval = Some((target_ms, end_ms - target_ms));
        clip.start_paused = false;
        Some(clip.with_title("Extra scene"))
    }

    pub fn original_session(&self) -> Option<uuid::Uuid> {
        self.film()?.original_session()
    }

    pub fn with_track_intent(
        mut self,
        intent: Option<TrackPreferenceIntent>,
    ) -> Self {
        self.track_intent = intent;
        self
    }
    pub fn track_intent(&self) -> Option<&TrackPreferenceIntent> {
        self.track_intent.as_ref()
    }

    pub fn with_dialogue(mut self, dialogue: Option<String>) -> Self {
        if dialogue.is_some() {
            self.playback_defaults.get_or_insert_default();
        }
        self.dialogue = dialogue;
        self
    }

    pub(crate) fn dialogue(&self) -> Option<&str> {
        self.dialogue.as_deref()
    }

    pub fn with_episode_sequence(
        mut self,
        sequence: Option<ferrex_core::api::types::catalog::EpisodeSequence>,
    ) -> Self {
        self.episode_sequence = sequence.map(std::sync::Arc::new);
        self
    }

    pub fn episode_sequence(
        &self,
    ) -> Option<
        &std::sync::Arc<ferrex_core::api::types::catalog::EpisodeSequence>,
    > {
        self.episode_sequence.as_ref()
    }

    pub fn with_playback_defaults(
        mut self,
        defaults: Option<
            ferrex_core::api::types::playback_defaults::PlaybackDefaults,
        >,
    ) -> Self {
        self.playback_defaults = defaults;
        self
    }

    pub fn playback_defaults(
        &self,
    ) -> Option<&ferrex_core::api::types::playback_defaults::PlaybackDefaults>
    {
        self.playback_defaults.as_ref()
    }

    /// Local origin and duration of an explicitly bounded video episode.
    pub fn with_video_interval(
        mut self,
        start_ms: Option<u64>,
        length_ms: Option<u64>,
    ) -> Self {
        self.video_interval = start_ms.zip(length_ms);
        self
    }

    /// Suppress video streams and attached pictures on a listening plan.
    pub fn with_audio_only(mut self, audio_only: bool) -> Self {
        self.audio_only = audio_only;
        self
    }

    /// End AAC in MP4 at the edit list's end, before any padded samples.
    pub fn with_aac_clock(mut self, clock: Option<super::AacClock>) -> Self {
        self.aac_clock = clock;
        self
    }

    /// Use decoded samples from the first audio stream for an optional
    /// spectrum in the given color. Video editions keep their original
    /// picture and levels.
    pub fn with_listening(
        mut self,
        gain: MusicGain,
        spectrum: Option<[u8; 3]>,
    ) -> Self {
        self.music_gain = gain;
        self.spectrum = spectrum;
        self
    }

    /// Use the delivered audio layout to analyze mono or stereo without
    /// opening a video output. An unspecified layout keeps the original graph.
    pub fn with_music_format(mut self, format: Option<(u16, u32)>) -> Self {
        self.music_format = format;
        self
    }

    pub(crate) fn audio_only(&self) -> bool {
        self.audio_only
    }

    /// Read the server-selected first segment of an in-progress presentation.
    pub fn with_broadcast(mut self) -> Self {
        self.broadcast = true;
        self
    }

    pub fn with_start_paused(mut self, paused: bool) -> Self {
        self.start_paused = paused;
        self
    }
    pub fn start_paused(&self) -> bool {
        self.start_paused
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.headers.push(PlaybackHttpHeader::new(name, value));
        self
    }

    pub fn with_cookie(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.cookies.push(PlaybackCookie::new(name, value));
        self
    }

    pub fn uri(&self) -> &Url {
        &self.uri
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn headers(&self) -> &[PlaybackHttpHeader] {
        &self.headers
    }

    pub fn cookies(&self) -> &[PlaybackCookie] {
        &self.cookies
    }

    fn redacted_uri(&self) -> String {
        match self.uri.host() {
            Some(host) => {
                let port = self
                    .uri
                    .port()
                    .map(|port| format!(":{port}"))
                    .unwrap_or_default();
                format!("{}://{host}{port}/<redacted>", self.uri.scheme())
            }
            None => format!("{}:<redacted>", self.uri.scheme()),
        }
    }
}

impl fmt::Debug for PlaybackSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaybackSource")
            .field("uri", &self.redacted_uri())
            .field("has_title", &self.title.is_some())
            .field("headers", &self.headers)
            .field("cookies", &self.cookies)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Mpv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentationMode {
    /// Native video surface integrated with the Iced host.
    IntegratedNative,
    /// Backend video and Iced UI composed into a Ferrex-owned GPU target.
    GpuComposited,
    /// Backend-owned ordinary top-level window.
    NativeWindow,
    /// Sound alone. There is no video output, surface or renderer.
    AudioOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct PlaybackTarget {
    pub backend: BackendKind,
    pub presentation: PresentationMode,
}

impl PlaybackTarget {
    pub const MPV_INTEGRATED: Self = Self {
        backend: BackendKind::Mpv,
        presentation: PresentationMode::IntegratedNative,
    };
    pub const MPV_VULKAN_COMPOSITED: Self = Self {
        backend: BackendKind::Mpv,
        presentation: PresentationMode::GpuComposited,
    };
    pub const MPV_NATIVE_WINDOW: Self = Self {
        backend: BackendKind::Mpv,
        presentation: PresentationMode::NativeWindow,
    };
    pub const MPV_AUDIO_ONLY: Self = Self {
        backend: BackendKind::Mpv,
        presentation: PresentationMode::AudioOnly,
    };

    /// Whether this session has no picture. Nothing needs to be reserved or
    /// drawn for it, and it says nothing about the state of the renderer.
    pub const fn is_audio_only(self) -> bool {
        matches!(self.presentation, PresentationMode::AudioOnly)
    }

    /// Whether the app's own window is what goes fullscreen, not the backend's.
    pub const fn host_owns_fullscreen(self) -> bool {
        self.is_mpv_vulkan_composited()
            || self.is_audio_only()
            || (cfg!(ferrex_webos) && self.uses_native_presenter())
    }

    /// Whether this target uses the in-process mpv backend.
    pub const fn is_in_process_mpv(self) -> bool {
        matches!(self.backend, BackendKind::Mpv)
    }

    /// Whether mpv and Iced must render into a Ferrex-owned Vulkan target.
    pub const fn is_mpv_vulkan_composited(self) -> bool {
        matches!(self.backend, BackendKind::Mpv)
            && matches!(self.presentation, PresentationMode::GpuComposited)
    }

    /// Only native presenters that own a separate root need a second
    /// controls window. The TV uses a plane behind the main window.
    pub const fn needs_overlay_window(self) -> bool {
        self.uses_native_presenter() && !cfg!(ferrex_webos)
    }

    /// Whether this target uses the platform native-surface presenter.
    pub const fn uses_native_presenter(self) -> bool {
        matches!(self.backend, BackendKind::Mpv)
            && matches!(self.presentation, PresentationMode::IntegratedNative)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackContentFit {
    Contain,
    Cover,
    Fill,
    None,
    ScaleDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationDelta {
    Forward(Duration),
    Backward(Duration),
}

impl DurationDelta {
    pub fn from_seconds(seconds: f64) -> Option<Self> {
        if !seconds.is_finite() {
            return None;
        }

        let duration = Duration::try_from_secs_f64(seconds.abs()).ok()?;
        Some(if seconds.is_sign_negative() {
            Self::Backward(duration)
        } else {
            Self::Forward(duration)
        })
    }

    pub const fn magnitude(self) -> Duration {
        match self {
            Self::Forward(duration) | Self::Backward(duration) => duration,
        }
    }

    pub fn as_seconds_f64(self) -> f64 {
        match self {
            Self::Forward(duration) => duration.as_secs_f64(),
            Self::Backward(duration) => -duration.as_secs_f64(),
        }
    }
}

/// Local path passed intentionally to a playback backend.
///
/// Debug output is redacted because home-directory components and filenames
/// can contain private account or media information. Backends must likewise
/// avoid copying the raw path into normal logs or diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct PlaybackFilePath(
    PathBuf,
    pub(crate) Option<(String, String, Option<(u64, u64)>)>,
);

impl PlaybackFilePath {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into(), None)
    }

    /// Preserve subtitle name, language and the source's cut on a
    /// generation-owned temporary file. Labels never become filenames.
    pub fn with_subtitle_info(
        mut self,
        title: String,
        language: String,
        interval: Option<(u64, u64)>,
    ) -> Self {
        self.1 = Some((title, language, interval));
        self
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl fmt::Debug for PlaybackFilePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted-local-path>")
    }
}

/// Name of a backend video profile selected explicitly by the user.
///
/// Profile names are omitted from normal debug output because they originate
/// in trusted user configuration and are not needed in issue diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct VideoProfileName(String);

impl VideoProfileName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for VideoProfileName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted-video-profile>")
    }
}

/// Portion of native video output included in a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackScreenshotMode {
    /// Video after scaling/color processing, without rendered subtitles.
    VideoOnly,
    /// Video plus backend-rendered subtitles. OSD inclusion remains a
    /// backend/video-output detail; use `Window` when it is required.
    VideoWithSubtitles,
    /// Complete native playback window when the backend supports it.
    Window,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackCommand {
    Load(PlaybackSource),
    SetPaused(bool),
    SeekAbsolute(Duration),
    SeekRelative(DurationDelta),
    SetVolume(f64),
    SetMuted(bool),
    SetSpeed(f64),
    /// Parts in a million on top of the speed, which keep this screen in step
    /// with one that can be heard next to it. Never reported as the speed.
    SetPace(i32),
    /// Output gain in `[0, 1]` applied on top of the user's volume and mute
    /// (remote acquisition muting); never reported as the user's volume.
    SetOutputGain(f64),
    SelectAudio(TrackId),
    SelectSubtitle(Option<TrackId>),
    /// How much of a film the server is to send.
    ChooseQuality(FilmQuality),
    /// The file that it is to play the title from.
    PickSource(String),
    /// Others watch along from now on, and see another cut of the film.
    WatchTogether,
    /// Add a local sidecar subtitle to the current media generation.
    AddExternalSubtitle {
        source: PlaybackFilePath,
        select: bool,
    },
    SelectChapter(ChapterId),
    SelectEdition(EditionId),
    SetContentFit(PlaybackContentFit),
    SetFullscreen(bool),
    /// Apply a named backend video profile. Capability-gated because user
    /// profiles may depend on explicitly trusted backend configuration.
    ApplyVideoProfile(VideoProfileName),
    /// Replace the ordered local shader chain used by native video output.
    SetVideoShaders(Vec<PlaybackFilePath>),
    /// Capture one native-output screenshot at an explicit local path.
    CaptureScreenshot {
        output: PlaybackFilePath,
        mode: PlaybackScreenshotMode,
    },
    Stop,
    /// Terminate the backend owner after ordered stop/cleanup.
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    Buffering,
    Seeking,
    Stopping,
    Ended,
    Failed,
    Terminated,
}

impl PlaybackState {
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Loading
                | Self::Playing
                | Self::Paused
                | Self::Buffering
                | Self::Seeking
                | Self::Stopping
        )
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BufferState {
    pub buffering: bool,
    pub percentage: Option<f64>,
    pub cached_duration: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackId(String);

impl TrackId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TrackId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub role: ferrex_presentation::track_selection::AudioTrackRole,
    pub playable: bool,
    pub id: TrackId,
    pub title: Option<String>,
    pub language: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    pub is_default: bool,
    pub is_forced: bool,
}

impl AudioTrack {
    pub fn display_name(&self) -> &str {
        self.title
            .as_deref()
            .or(self.language.as_deref())
            .unwrap_or(self.id.as_str())
    }
}

impl fmt::Display for AudioTrack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleKind {
    Text,
    Bitmap,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub hearing_impaired: bool,
    pub playable: bool,
    pub id: TrackId,
    pub title: Option<String>,
    pub language: Option<String>,
    pub codec: Option<String>,
    pub kind: SubtitleKind,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_external: bool,
}

impl SubtitleTrack {
    pub fn display_name(&self) -> &str {
        self.title
            .as_deref()
            .or(self.language.as_deref())
            .unwrap_or(self.id.as_str())
    }
}

impl fmt::Display for SubtitleTrack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackCatalog {
    pub audio: Vec<AudioTrack>,
    pub subtitles: Vec<SubtitleTrack>,
    pub selected_audio: Option<TrackId>,
    pub selected_subtitle: Option<TrackId>,
}

impl TrackCatalog {
    /// Drop selections that do not exist in this catalog.
    pub fn normalize_selections(&mut self) {
        if self.selected_audio.as_ref().is_some_and(|selected| {
            !self.audio.iter().any(|track| &track.id == selected)
        }) {
            self.selected_audio = None;
        }

        if self.selected_subtitle.as_ref().is_some_and(|selected| {
            !self.subtitles.iter().any(|track| &track.id == selected)
        }) {
            self.selected_subtitle = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChapterId(String);

impl ChapterId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub id: ChapterId,
    pub title: Option<String>,
    pub start: Duration,
    pub end: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EditionId(String);

impl EditionId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edition {
    pub id: EditionId,
    pub title: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct VideoParameters {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codec: Option<String>,
    pub pixel_format: Option<String>,
    pub bit_depth: Option<u8>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_matrix: Option<String>,
    pub hardware_decoder: Option<String>,
    pub hdr_metadata_observed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct PlaybackCapabilities {
    pub seek: bool,
    /// Can correlate accepted seeks with backend completion and a fresh
    /// observed position. Channel seeks require this in addition to `seek`;
    /// ordinary playback can seek without this stronger evidence guarantee.
    pub correlated_seek: bool,
    pub audio_track_selection: bool,
    pub subtitle_track_selection: bool,
    pub external_subtitle_loading: bool,
    pub chapter_selection: bool,
    pub edition_selection: bool,
    pub speed: bool,
    pub content_fit: bool,
    pub fullscreen: bool,
    pub screenshot: bool,
    pub video_shader_passthrough: bool,
    pub video_profile_passthrough: bool,
    pub integrated_presentation: bool,
    /// Retained in diagnostics schema v7. Always false for embedded playback.
    pub native_window_fallback: bool,
    pub native_hdr: bool,
    pub fractional_scaling: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stopped,
    Replaced,
    /// The backend-owned native window requested an orderly quit.
    Closed,
    /// The backend core terminated without an earlier, more specific reason.
    BackendTerminated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackErrorKind {
    InvalidSource,
    Authentication,
    Connection,
    UnsupportedMedia,
    UnsupportedOperation,
    BackendUnavailable,
    BackendInitialization,
    Command,
    Presenter,
    Protocol,
    Shutdown,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{kind:?}: {message}")]
pub struct PlaybackError {
    pub kind: PlaybackErrorKind,
    pub code: Option<i64>,
    pub message: String,
    pub recoverable: bool,
    pub backend: Option<BackendKind>,
}

impl PlaybackError {
    pub fn new(kind: PlaybackErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            code: None,
            message: message.into(),
            recoverable: false,
            backend: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReasonCode {
    RequestedUnavailable,
    MissingCapability,
    BackendDisabled,
    RuntimeIncompatible,
    InitializationFailed,
    BackendFailed,
    PresenterFailed,
    UnsupportedPlatform,
    Policy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FallbackReason {
    pub code: FallbackReasonCode,
    pub from: Option<PlaybackTarget>,
    pub to: PlaybackTarget,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenterState {
    Detached,
    AwaitingHost,
    AwaitingVideoOutput,
    Attached,
    Hidden,
    Suspended,
    Failed,
}

/// Monotonically increasing host geometry revision.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize,
)]
pub struct GeometryRevision(u64);

impl GeometryRevision {
    /// First valid geometry revision.
    pub const INITIAL: Self = Self(1);

    /// Construct a geometry revision.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Return the numeric revision.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Advance without wrapping.
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// Axis-aligned rectangle in host logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    /// Construct a logical rectangle.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn is_finite(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    fn has_nonnegative_extent(self) -> bool {
        self.width >= 0.0 && self.height >= 0.0
    }

    fn has_area(self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }
}

/// Validated geometry reserved by the host layout for native video.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SurfaceGeometry {
    /// Revision assigned by the host layout/redraw owner.
    pub revision: GeometryRevision,
    /// Complete logical slot bounds.
    pub logical_bounds: LogicalRect,
    /// Slot after inherited clipping; `None` means fully clipped.
    pub visible_bounds: Option<LogicalRect>,
    /// Logical-to-physical host scale.
    pub scale_factor: f64,
}

impl SurfaceGeometry {
    /// Construct one geometry observation.
    pub const fn new(
        revision: GeometryRevision,
        logical_bounds: LogicalRect,
        visible_bounds: Option<LogicalRect>,
        scale_factor: f64,
    ) -> Self {
        Self {
            revision,
            logical_bounds,
            visible_bounds,
            scale_factor,
        }
    }

    /// Validate finite coordinates, nonnegative extents, and positive scale.
    pub fn validate(self) -> Result<(), SurfaceGeometryError> {
        if !self.logical_bounds.is_finite()
            || self
                .visible_bounds
                .is_some_and(|bounds| !bounds.is_finite())
        {
            return Err(SurfaceGeometryError::NonFiniteBounds);
        }
        if !self.logical_bounds.has_nonnegative_extent()
            || self
                .visible_bounds
                .is_some_and(|bounds| !bounds.has_nonnegative_extent())
        {
            return Err(SurfaceGeometryError::NegativeExtent);
        }
        if !self.scale_factor.is_finite() || self.scale_factor <= 0.0 {
            return Err(SurfaceGeometryError::InvalidScale);
        }
        Ok(())
    }

    /// Whether the slot has nonzero logical and clipped area.
    pub fn is_visible(self) -> bool {
        self.validate().is_ok()
            && self.logical_bounds.has_area()
            && self.visible_bounds.is_some_and(LogicalRect::has_area)
    }

    pub(crate) fn same_layout(self, other: Self) -> bool {
        self.logical_bounds == other.logical_bounds
            && self.visible_bounds == other.visible_bounds
            && self.scale_factor == other.scale_factor
    }
}

/// Invalid host geometry that cannot cross into a native API safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SurfaceGeometryError {
    #[error("presenter geometry contains a non-finite coordinate")]
    NonFiniteBounds,
    #[error("presenter geometry contains a negative extent")]
    NegativeExtent,
    #[error("presenter scale factor must be finite and positive")]
    InvalidScale,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PresenterEvent {
    StateChanged(PresenterState),
    /// Latest accepted host geometry, or `None` after host detach/loss.
    GeometryChanged(Option<SurfaceGeometry>),
    FullscreenChanged(bool),
    Failure(PlaybackError),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackEvent {
    StateChanged(PlaybackState),
    PositionChanged(Duration),
    /// A cursor requested while a new source is opening. It can update the
    /// controls without supplying any evidence of where playback landed.
    SeekPreviewed {
        position: Duration,
    },
    /// A backend-correlated seek restart followed by a fresh position query.
    SeekCompleted {
        position: Duration,
    },
    /// The latest physical seek was explicitly rejected before any move.
    SeekRejected,
    DurationChanged(Option<Duration>),
    BufferChanged(BufferState),
    TracksChanged(TrackCatalog),
    ChaptersChanged(Vec<Chapter>),
    ChapterChanged(Option<ChapterId>),
    EditionsChanged(Vec<Edition>),
    EditionChanged(Option<EditionId>),
    VideoParametersChanged(Option<VideoParameters>),
    CapabilitiesChanged(PlaybackCapabilities),
    VolumeChanged(f64),
    MutedChanged(bool),
    SpeedChanged(f64),
    ContentFitChanged(PlaybackContentFit),
    FullscreenChanged(bool),
    Ended(EndReason),
    Error(PlaybackError),
    /// A sentence for the viewer. Playback goes on.
    Notice(String),
    Presenter(PresenterEvent),
    Fallback(FallbackReason),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackEventEnvelope {
    pub generation: SessionGeneration,
    pub sequence: EventSequence,
    pub event: PlaybackEvent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackPositionObservation {
    pub sequence: EventSequence,
    pub position: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativePositionSample {
    pub requested_at: std::time::Instant,
    pub position: Duration,
    pub sampled_at: std::time::Instant,
    pub uncertainty: Duration,
}

/// Same-generation replacement of a film's source. Only a new, observed
/// position after the replacement decoder restarts can retire an older seek.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilmReload {
    Pending(EventSequence),
    Confirmed(EventSequence),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackSnapshot {
    pub(crate) film_reload: Option<FilmReload>,
    pub native_sample: Option<NativePositionSample>,
    pub generation: SessionGeneration,
    pub last_sequence: Option<EventSequence>,
    pub last_position_sequence: Option<EventSequence>,
    /// Last interruption, even if a subsequent playing position was observed
    /// in the same batch. An interval must never straddle that event.
    pub last_continuity_break: Option<EventSequence>,
    pub last_seek_completion_sequence: Option<EventSequence>,
    /// Keep the first decoder observation even when a newer time-pos event
    /// is in the same batch. This is what verifies a guarded landing.
    pub last_seek_landing: Option<Duration>,
    pub last_rejected_seek: Option<EventSequence>,
    /// First accepted position event while Playing in this session generation.
    /// Read-only evidence: loading cursors and the phase transition itself do
    /// not establish this observation. Ordinary playback decisions ignore it.
    pub first_playing_position: Option<PlaybackPositionObservation>,
    pub target: PlaybackTarget,
    pub state: PlaybackState,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub buffer: BufferState,
    pub tracks: TrackCatalog,
    pub chapters: Vec<Chapter>,
    pub current_chapter: Option<ChapterId>,
    pub editions: Vec<Edition>,
    pub current_edition: Option<EditionId>,
    pub video: Option<VideoParameters>,
    pub capabilities: PlaybackCapabilities,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub content_fit: PlaybackContentFit,
    pub fullscreen: bool,
    pub presenter: PresenterState,
    pub presenter_geometry: Option<SurfaceGeometry>,
    pub end_reason: Option<EndReason>,
    pub last_error: Option<PlaybackError>,
    /// The last thing to tell the viewer, and the event that brought it.
    pub notice: Option<(EventSequence, String)>,
    pub last_fallback: Option<FallbackReason>,
    pub fallback_chain: Vec<FallbackReason>,
}

impl PlaybackSnapshot {
    pub fn new(
        generation: SessionGeneration,
        target: PlaybackTarget,
        capabilities: PlaybackCapabilities,
    ) -> Self {
        Self {
            generation,
            native_sample: None,
            last_sequence: None,
            last_position_sequence: None,
            last_continuity_break: None,
            last_seek_completion_sequence: None,
            last_seek_landing: None,
            last_rejected_seek: None,
            film_reload: None,
            first_playing_position: None,
            target,
            state: PlaybackState::Idle,
            position: Duration::ZERO,
            duration: None,
            buffer: BufferState::default(),
            tracks: TrackCatalog::default(),
            chapters: Vec::new(),
            current_chapter: None,
            editions: Vec::new(),
            current_edition: None,
            video: None,
            capabilities,
            volume: 1.0,
            muted: false,
            speed: 1.0,
            content_fit: PlaybackContentFit::Contain,
            fullscreen: false,
            presenter: PresenterState::Detached,
            presenter_geometry: None,
            end_reason: None,
            last_error: None,
            notice: None,
            last_fallback: None,
            fallback_chain: Vec::new(),
        }
    }

    /// Clock for drawing short cues between ordinary position events. A
    /// prediction must never drive seeks, history, EOF or synchronization.
    /// Fall back to the decoded position if a reply is slow, stale or on
    /// the wrong side of a seek.
    pub fn display_position(&self, now: std::time::Instant) -> Duration {
        if self.is_playing()
            && !self.buffer.buffering
            && let Some(sample) = &self.native_sample
            && sample.uncertainty <= Duration::from_millis(25)
            && let Some(age) = now.checked_duration_since(sample.sampled_at)
            && age <= Duration::from_millis(100)
            && let Ok(step) =
                Duration::try_from_secs_f64(age.as_secs_f64() * self.speed)
            && let Some(at) = sample.position.checked_add(step)
            && at.abs_diff(self.position) <= Duration::from_millis(300)
        {
            return self.duration.map_or(at, |end| at.min(end));
        }
        self.position
    }

    pub const fn is_playing(&self) -> bool {
        matches!(self.state, PlaybackState::Playing)
    }

    pub const fn is_paused(&self) -> bool {
        matches!(self.state, PlaybackState::Paused)
    }

    pub const fn has_active_session(&self) -> bool {
        self.state.is_active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_continuation_draws_only_from_a_current_clock_and_keeps_progress_unchanged()
     {
        let mut snapshot = PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_INTEGRATED,
            PlaybackCapabilities::default(),
        );
        let ms = Duration::from_millis;
        let start = std::time::Instant::now();
        snapshot.native_sample = Some(NativePositionSample {
            requested_at: start,
            position: ms(1040),
            sampled_at: start + ms(5),
            uncertainty: ms(5),
        });
        snapshot.speed = 1.5;
        snapshot.position = ms(1000);
        let now = start + ms(45);
        assert_eq!(snapshot.display_position(now), ms(1000));
        snapshot.state = PlaybackState::Playing;
        assert_eq!(snapshot.display_position(now), ms(1100));
        assert_eq!(snapshot.position, ms(1000));
        assert_eq!(snapshot.display_position(start), ms(1000));
        assert_eq!(snapshot.display_position(start + ms(115)), ms(1000));
        snapshot.duration = Some(ms(1080));
        assert_eq!(snapshot.display_position(now), ms(1080));
        snapshot.buffer.buffering = true;
        assert_eq!(snapshot.display_position(now), ms(1000));
        snapshot.buffer.buffering = false;
        snapshot.position = ms(50);
        assert_eq!(snapshot.display_position(now), ms(50));
        snapshot.position = ms(1000);
        snapshot.native_sample.as_mut().unwrap().uncertainty = ms(26);
        assert_eq!(snapshot.display_position(now), ms(1000));
        snapshot.native_sample.as_mut().unwrap().uncertainty = ms(5);
        snapshot.state = PlaybackState::Paused;
        assert_eq!(snapshot.display_position(now), ms(1000));
    }

    #[test]
    fn vulkan_composited_target_has_distinct_serialized_semantics() {
        let target = PlaybackTarget::MPV_VULKAN_COMPOSITED;

        assert!(target.is_in_process_mpv());
        assert!(target.is_mpv_vulkan_composited());
        assert!(!target.uses_native_presenter());
        assert!(PlaybackTarget::MPV_INTEGRATED.uses_native_presenter());
        assert!(!PlaybackTarget::MPV_NATIVE_WINDOW.uses_native_presenter());

        assert_eq!(
            serde_json::to_value(target).unwrap(),
            serde_json::json!({
                "backend": "mpv",
                "presentation": "gpu_composited",
            })
        );
    }

    #[test]
    fn runtime_backend_failure_has_a_stable_serialized_code() {
        assert_eq!(
            serde_json::to_value(FallbackReasonCode::BackendFailed).unwrap(),
            serde_json::json!("backend_failed")
        );
    }

    #[test]
    fn local_extension_inputs_are_redacted_from_debug_output() {
        let path = PlaybackFilePath::new(
            "/home/private-user/Videos/private-title.screenshot.png",
        );
        let profile = VideoProfileName::new("private-user-profile");
        let command = PlaybackCommand::CaptureScreenshot {
            output: path.clone(),
            mode: PlaybackScreenshotMode::VideoWithSubtitles,
        };

        assert_eq!(format!("{path:?}"), "<redacted-local-path>");
        assert_eq!(format!("{profile:?}"), "<redacted-video-profile>");
        let debug = format!("{command:?}");
        assert!(debug.contains("CaptureScreenshot"));
        assert!(!debug.contains("private-user"));
        assert!(!debug.contains("private-title"));
    }

    #[test]
    fn source_debug_redacts_all_authentication_material() {
        let source = PlaybackSource::new(
            Url::parse(
                "https://user:password@example.test/private/media-id?access_token=query-secret#fragment",
            )
            .unwrap(),
        )
        .with_title("private-title")
        .with_header("Authorization", "Bearer header-secret")
        .with_cookie("session", "cookie-secret");

        let debug = format!("{source:?}");

        assert!(debug.contains("example.test"));
        assert!(debug.contains("Authorization"));
        assert!(debug.contains("session"));
        for secret in [
            "user",
            "password",
            "private",
            "media-id",
            "access_token",
            "query-secret",
            "fragment",
            "header-secret",
            "cookie-secret",
        ] {
            assert!(!debug.contains(secret), "debug output leaked {secret}");
        }
    }

    #[test]
    fn pause_intent_is_not_inferred_from_transient_non_playing_states() {
        let mut snapshot = PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );

        for state in [
            PlaybackState::Loading,
            PlaybackState::Buffering,
            PlaybackState::Seeking,
        ] {
            snapshot.state = state;
            assert!(!snapshot.is_paused());
        }
        snapshot.state = PlaybackState::Paused;
        assert!(snapshot.is_paused());
    }

    #[test]
    fn signed_duration_rejects_non_finite_values() {
        assert!(DurationDelta::from_seconds(f64::NAN).is_none());
        assert!(DurationDelta::from_seconds(f64::INFINITY).is_none());
        assert_eq!(
            DurationDelta::from_seconds(-2.5).unwrap(),
            DurationDelta::Backward(Duration::from_millis(2_500))
        );
    }
}
