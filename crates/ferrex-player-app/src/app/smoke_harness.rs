//! Opt-in, state-driven smoke exercise for the real composited player runtime.
//!
//! The harness is intentionally unavailable outside the desktop
//! `mpv-vulkan-composited` build. Even there, it remains inert unless an
//! absolute local media path is supplied through [`SMOKE_MEDIA_ENV`].

pub(super) mod picture;

use std::{
    ffi::OsStr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use ferrex_player_playback::contract::{
    BackendRequest, PlaybackSource, PlaybackTarget,
};
use iced::{Task, window};

use ferrex_player_ui::{
    common::messages::DomainMessage,
    domains::{
        player::messages::PlayerMessage,
        ui::{window_ui::WindowUiMessage, windows::WindowKind},
    },
    state::State,
};

use super::gpu_host::{PrimarySurfaceTelemetry, primary_surface_telemetry};

pub(crate) const SMOKE_MEDIA_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_MEDIA";
const SMOKE_TIMEOUT_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS";
const SMOKE_REOPEN_COUNT_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT";
const SMOKE_SEEK_SECONDS_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_SEEK_SECONDS";
const SMOKE_HOLD_SECONDS_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_HOLD_SECS";
const SMOKE_STRICT_RESIZE_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_STRICT_RESIZE";
const SMOKE_HDR_CONTROL_ENV: &str = "FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR";

pub(crate) const TICK_INTERVAL: Duration = Duration::from_millis(250);
const HDR_QUIET_DURATION: Duration = Duration::from_secs(6);
static HDR_QUIET: AtomicBool = AtomicBool::new(false);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_REOPEN_COUNT: u32 = 3;
const DEFAULT_SEEK_SECONDS: f64 = 5.0;
const DEFAULT_HOLD: Duration = Duration::from_secs(2);
const RESIZE_TOLERANCE: f32 = 2.0;
const PHYSICAL_EXTENT_TOLERANCE: u32 = 2;
const RESIZE_MIN_DISTINCT_IMAGES: usize = 2;
const RESIZE_MIN_PRESENTED_FRAMES: u64 = 2;
const RESIZE_PLAYBACK_PROGRESS: f64 = 0.05;
const RESIZE_MAX_WIDTH_DELTA: f32 = 160.0;
const RESIZE_MAX_HEIGHT_DELTA: f32 = 90.0;
const RESIZE_MAX_SHRINK_FRACTION: f32 = 0.25;
const WINDOW_TIMEOUT: Duration = Duration::from_secs(15);
const PLAYBACK_START_TIMEOUT: Duration = Duration::from_secs(30);
const SEEK_CONFIRM_TIMEOUT: Duration = Duration::from_secs(2);
const WINDOW_ACTION_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) type SharedSmokeHarness = Arc<Mutex<SmokeHarness>>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum SmokeConfigError {
    #[error("composited smoke media must be an absolute local path")]
    RelativeMediaPath,
    #[error("composited smoke media must be an accessible regular file")]
    MediaNotRegularFile,
    #[error("composited smoke media could not be represented as a file URI")]
    InvalidFileUri,
    #[error("invalid value for composited smoke option {0}")]
    InvalidOption(&'static str),
}

#[derive(Clone, Debug)]
struct SmokeConfig {
    source: PlaybackSource,
    timeout: Duration,
    reopen_count: u32,
    seek_seconds: f64,
    hold: Duration,
    resize_policy: ResizePolicy,
    hdr_control_dir: Option<PathBuf>,
    expect_unavailable: bool,
    #[cfg(not(target_os = "linux"))]
    resize_burst: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizePolicy {
    AllowFullscreenReconfiguration,
    RequireClientResize,
}

impl ResizePolicy {
    const fn from_strict(strict: bool) -> Self {
        if strict {
            Self::RequireClientResize
        } else {
            Self::AllowFullscreenReconfiguration
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::AllowFullscreenReconfiguration => {
                "allow_fullscreen_reconfiguration"
            }
            Self::RequireClientResize => "require_client_resize",
        }
    }
}

impl SmokeConfig {
    fn from_environment() -> Result<Option<Self>, SmokeConfigError> {
        let Some(path) = std::env::var_os(SMOKE_MEDIA_ENV) else {
            return Ok(None);
        };

        let timeout_secs =
            env_u64(SMOKE_TIMEOUT_ENV, DEFAULT_TIMEOUT.as_secs(), 10..=600)?;
        let reopen_count = env_u64(
            SMOKE_REOPEN_COUNT_ENV,
            u64::from(DEFAULT_REOPEN_COUNT),
            2..=20,
        )? as u32;
        let seek_seconds =
            env_f64(SMOKE_SEEK_SECONDS_ENV, DEFAULT_SEEK_SECONDS, 3.0..=120.0)?;
        let hold_secs =
            env_u64(SMOKE_HOLD_SECONDS_ENV, DEFAULT_HOLD.as_secs(), 1..=60)?;
        let resize_policy = ResizePolicy::from_strict(env_bool(
            SMOKE_STRICT_RESIZE_ENV,
            false,
        )?);

        let mut config = Self::from_path(
            PathBuf::from(path),
            Duration::from_secs(timeout_secs),
            reopen_count,
            seek_seconds,
            Duration::from_secs(hold_secs),
        )?;
        config.resize_policy = resize_policy;
        #[cfg(not(target_os = "linux"))]
        {
            config.resize_burst =
                env_bool("FERREX_MPV_VULKAN_SMOKE_RESIZE_BURST", false)?;
        }
        config.expect_unavailable =
            env_bool("FERREX_MPV_VULKAN_SMOKE_EXPECT_UNAVAILABLE", false)?;
        if let Some(path) = std::env::var_os(SMOKE_HDR_CONTROL_ENV) {
            let path = PathBuf::from(path);
            if !path.is_absolute() || !path.is_dir() {
                return Err(SmokeConfigError::InvalidOption(
                    SMOKE_HDR_CONTROL_ENV,
                ));
            }
            config.hdr_control_dir = Some(path);
        }
        Ok(Some(config))
    }

    fn from_path(
        path: PathBuf,
        timeout: Duration,
        reopen_count: u32,
        seek_seconds: f64,
        hold: Duration,
    ) -> Result<Self, SmokeConfigError> {
        if !path.is_absolute() {
            return Err(SmokeConfigError::RelativeMediaPath);
        }

        let metadata = std::fs::metadata(&path)
            .map_err(|_| SmokeConfigError::MediaNotRegularFile)?;
        if !metadata.is_file() {
            return Err(SmokeConfigError::MediaNotRegularFile);
        }

        let canonical = std::fs::canonicalize(path)
            .map_err(|_| SmokeConfigError::MediaNotRegularFile)?;
        let uri = url::Url::from_file_path(canonical)
            .map_err(|_| SmokeConfigError::InvalidFileUri)?;

        Ok(Self {
            source: PlaybackSource::new(uri)
                .with_title("Ferrex composited smoke"),
            timeout,
            reopen_count,
            seek_seconds,
            hold,
            resize_policy: ResizePolicy::AllowFullscreenReconfiguration,
            hdr_control_dir: None,
            expect_unavailable: false,
            #[cfg(not(target_os = "linux"))]
            resize_burst: false,
        })
    }
}

fn env_u64(
    name: &'static str,
    default: u64,
    range: std::ops::RangeInclusive<u64>,
) -> Result<u64, SmokeConfigError> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(default);
    };
    let value = value
        .to_str()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| range.contains(value))
        .ok_or(SmokeConfigError::InvalidOption(name))?;
    Ok(value)
}

fn env_f64(
    name: &'static str,
    default: f64,
    range: std::ops::RangeInclusive<f64>,
) -> Result<f64, SmokeConfigError> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(default);
    };
    let value = value
        .to_str()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && range.contains(value))
        .ok_or(SmokeConfigError::InvalidOption(name))?;
    Ok(value)
}

fn env_bool(
    name: &'static str,
    default: bool,
) -> Result<bool, SmokeConfigError> {
    let value = std::env::var_os(name);
    parse_env_bool(name, value.as_deref(), default)
}

fn parse_env_bool(
    name: &'static str,
    value: Option<&OsStr>,
    default: bool,
) -> Result<bool, SmokeConfigError> {
    let Some(value) = value else {
        return Ok(default);
    };
    let Some(value) = value.to_str() else {
        return Err(SmokeConfigError::InvalidOption(name));
    };

    if ["1", "true", "yes", "on"]
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
    {
        Ok(true)
    } else if ["0", "false", "no", "off"]
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
    {
        Ok(false)
    } else {
        Err(SmokeConfigError::InvalidOption(name))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    AwaitWindow,
    AwaitInitialPlayback,
    InitialHold,
    AwaitForwardSeek {
        baseline: f64,
    },
    AwaitBackwardSeek {
        baseline: f64,
    },
    AwaitWindowedForResize {
        target: iced::Size,
    },
    AwaitResizeBaseline {
        target: iced::Size,
    },
    AwaitResize {
        target: iced::Size,
        baseline: ResizeBaseline,
    },
    AwaitFullscreen {
        expected: bool,
        deferred_resize: Option<ResizeBaseline>,
    },
    FullscreenHold {
        restore_to: bool,
    },
    AwaitFullscreenRestore {
        expected: bool,
    },
    AwaitStopped {
        remaining: u32,
        completed: u32,
    },
    AwaitReopen {
        remaining: u32,
        attempt: u32,
    },
    ReopenHold {
        remaining: u32,
        attempt: u32,
    },
    Complete,
    Failed,
}

impl Phase {
    const fn name(self) -> &'static str {
        match self {
            Self::AwaitWindow => "await_window",
            Self::AwaitInitialPlayback => "await_initial_playback",
            Self::InitialHold => "initial_hold",
            Self::AwaitForwardSeek { .. } => "await_forward_seek",
            Self::AwaitBackwardSeek { .. } => "await_backward_seek",
            Self::AwaitWindowedForResize { .. } => "await_windowed_for_resize",
            Self::AwaitResizeBaseline { .. } => "await_resize_baseline",
            Self::AwaitResize { .. } => "await_resize",
            Self::AwaitFullscreen { .. } => "await_fullscreen",
            Self::FullscreenHold { .. } => "fullscreen_hold",
            Self::AwaitFullscreenRestore { .. } => "await_fullscreen_restore",
            Self::AwaitStopped { .. } => "await_stopped",
            Self::AwaitReopen { .. } => "await_reopen",
            Self::ReopenHold { .. } => "reopen_hold",
            Self::Complete => "complete",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    None,
    Open {
        attempt: u32,
    },
    SeekRelative(f64),
    Resize(iced::Size),
    DeferResizeToFullscreen {
        target: iced::Size,
        baseline: ResizeBaseline,
    },
    QuerySize,
    ToggleFullscreen {
        expected: bool,
    },
    QueryFullscreen,
    Stop {
        completed_reopens: u32,
    },
    ExitSuccess,
    ExitFailure(SmokeFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SmokeFailure {
    Timeout,
    WrongPresentationTarget,
    PlaybackBackendFailed,
    PlaybackEndedEarly,
    WindowNotReady,
    CompositorNotReady,
    PlaybackNotReady,
    SeekNotObserved,
    ResizeNotObserved,
    FullscreenNotObserved,
    FullscreenReconfigurationNotObserved,
    StopNotObserved,
    HarnessStateUnavailable,
    PlaybackAttemptExhausted,
    HdrControlUnavailable,
}

impl std::fmt::Display for SmokeFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Timeout => "timeout",
            Self::WrongPresentationTarget => "wrong_presentation_target",
            Self::PlaybackBackendFailed => "playback_backend_failed",
            Self::PlaybackEndedEarly => "playback_ended_early",
            Self::WindowNotReady => "window_not_ready",
            Self::CompositorNotReady => "compositor_not_ready",
            Self::PlaybackNotReady => "playback_not_ready",
            Self::SeekNotObserved => "seek_not_observed",
            Self::ResizeNotObserved => "resize_not_observed",
            Self::FullscreenNotObserved => "fullscreen_not_observed",
            Self::FullscreenReconfigurationNotObserved => {
                "fullscreen_reconfiguration_not_observed"
            }
            Self::StopNotObserved => "stop_not_observed",
            Self::HarnessStateUnavailable => "harness_state_unavailable",
            Self::PlaybackAttemptExhausted => "playback_attempt_exhausted",
            Self::HdrControlUnavailable => "hdr_control_unavailable",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PlaybackObservation {
    playing: bool,
    position: f64,
    exact_target: bool,
    failed: bool,
    ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Observation {
    window_ready: bool,
    compositor_ready: bool,
    window_size: iced::Size,
    fullscreen: bool,
    playback: Option<PlaybackObservation>,
    primary_surface: Option<PrimarySurfaceTelemetry>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ResizeBaseline {
    logical_size: iced::Size,
    surface: PrimarySurfaceTelemetry,
    playback_position: f64,
}

struct SmokeMachine {
    phase: Phase,
    reopen_count: u32,
    seek_seconds: f64,
    hold: Duration,
    initial_fullscreen: Option<bool>,
    resize_policy: ResizePolicy,
}

impl SmokeMachine {
    fn new(config: &SmokeConfig) -> Self {
        Self {
            phase: Phase::AwaitWindow,
            reopen_count: config.reopen_count,
            seek_seconds: config.seek_seconds,
            hold: config.hold,
            initial_fullscreen: None,
            resize_policy: config.resize_policy,
        }
    }

    fn advance(
        &mut self,
        observation: Observation,
        phase_elapsed: Duration,
    ) -> Action {
        if !matches!(
            self.phase,
            Phase::AwaitWindow
                | Phase::AwaitStopped { .. }
                | Phase::Complete
                | Phase::Failed
        ) && let Some(playback) = observation.playback
        {
            if !playback.exact_target {
                return self.fail(SmokeFailure::WrongPresentationTarget);
            }
            if playback.failed {
                return self.fail(SmokeFailure::PlaybackBackendFailed);
            }
            if playback.ended {
                return self.fail(SmokeFailure::PlaybackEndedEarly);
            }
        }

        match self.phase {
            Phase::AwaitWindow
                if observation.window_ready && observation.compositor_ready =>
            {
                self.initial_fullscreen = Some(observation.fullscreen);
                self.phase = Phase::AwaitInitialPlayback;
                Action::Open { attempt: 0 }
            }
            Phase::AwaitWindow if phase_elapsed > WINDOW_TIMEOUT => {
                self.fail(if observation.window_ready {
                    SmokeFailure::CompositorNotReady
                } else {
                    SmokeFailure::WindowNotReady
                })
            }
            Phase::AwaitWindow => Action::None,
            Phase::AwaitInitialPlayback => {
                if observation.playback.is_some_and(|playback| {
                    playback.playing && playback.exact_target
                }) {
                    self.phase = Phase::InitialHold;
                } else if phase_elapsed > PLAYBACK_START_TIMEOUT {
                    return self.fail(SmokeFailure::PlaybackNotReady);
                }
                Action::None
            }
            Phase::InitialHold if phase_elapsed >= self.hold => {
                let baseline = observation
                    .playback
                    .map_or(0.0, |playback| playback.position);
                self.phase = Phase::AwaitForwardSeek { baseline };
                Action::SeekRelative(self.seek_seconds)
            }
            Phase::InitialHold => Action::None,
            Phase::AwaitForwardSeek { baseline } => {
                let seek_confirmed =
                    observation.playback.is_some_and(|playback| {
                        playback.position - baseline >= self.seek_seconds * 0.75
                    });
                if seek_confirmed {
                    let baseline = observation
                        .playback
                        .map_or(baseline + self.seek_seconds, |playback| {
                            playback.position
                        });
                    self.phase = Phase::AwaitBackwardSeek { baseline };
                    Action::SeekRelative(-self.seek_seconds)
                } else if phase_elapsed > SEEK_CONFIRM_TIMEOUT {
                    self.fail(SmokeFailure::SeekNotObserved)
                } else {
                    Action::None
                }
            }
            Phase::AwaitBackwardSeek { baseline } => {
                // Playback continues advancing while the asynchronous relative
                // seek is acknowledged. Requiring half of the requested rewind
                // still proves a real backwards discontinuity while leaving a
                // bounded margin for that progress.
                let seek_confirmed =
                    observation.playback.is_some_and(|playback| {
                        baseline - playback.position >= self.seek_seconds * 0.5
                    });
                if seek_confirmed {
                    let target = alternate_resize(observation.window_size);
                    if observation.fullscreen {
                        self.phase = Phase::AwaitWindowedForResize { target };
                        Action::ToggleFullscreen { expected: false }
                    } else {
                        self.begin_resize(observation, target)
                    }
                } else if phase_elapsed > SEEK_CONFIRM_TIMEOUT {
                    self.fail(SmokeFailure::SeekNotObserved)
                } else {
                    Action::None
                }
            }
            Phase::AwaitWindowedForResize { target } => {
                if !observation.fullscreen {
                    self.begin_resize(observation, target)
                } else if phase_elapsed > WINDOW_ACTION_TIMEOUT {
                    self.fail(SmokeFailure::FullscreenNotObserved)
                } else {
                    Action::QueryFullscreen
                }
            }
            Phase::AwaitResizeBaseline { target } => {
                if resize_baseline(observation).is_some() {
                    self.begin_resize(observation, target)
                } else if phase_elapsed > WINDOW_ACTION_TIMEOUT {
                    self.fail(SmokeFailure::ResizeNotObserved)
                } else {
                    Action::None
                }
            }
            Phase::AwaitResize { target, baseline } => {
                if resize_is_proven(observation, target, baseline) {
                    self.phase = Phase::AwaitFullscreen {
                        expected: true,
                        // AppKit can report fullscreen during a transition
                        // which it then cancels. Require rotating video on
                        // the new swapchain before starting the hold.
                        deferred_resize: if !cfg!(target_os = "linux") {
                            resize_baseline(observation)
                        } else {
                            None
                        },
                    };
                    Action::ToggleFullscreen { expected: true }
                } else if phase_elapsed > WINDOW_ACTION_TIMEOUT {
                    match self.resize_policy {
                        ResizePolicy::RequireClientResize => {
                            self.fail(SmokeFailure::ResizeNotObserved)
                        }
                        ResizePolicy::AllowFullscreenReconfiguration => {
                            let Some(fullscreen_baseline) =
                                resize_baseline(observation)
                            else {
                                return self
                                    .fail(SmokeFailure::ResizeNotObserved);
                            };
                            self.phase = Phase::AwaitFullscreen {
                                expected: true,
                                deferred_resize: Some(fullscreen_baseline),
                            };
                            Action::DeferResizeToFullscreen {
                                target,
                                baseline: fullscreen_baseline,
                            }
                        }
                    }
                } else {
                    Action::QuerySize
                }
            }
            Phase::AwaitFullscreen {
                expected,
                deferred_resize,
            } => {
                let fullscreen_ready = observation.fullscreen == expected;
                let reconfiguration_ready =
                    deferred_resize.is_none_or(|baseline| {
                        fullscreen_reconfiguration_is_proven(
                            observation,
                            baseline,
                        )
                    });
                if fullscreen_ready && reconfiguration_ready {
                    self.phase = Phase::FullscreenHold {
                        restore_to: self.initial_fullscreen.unwrap_or(false),
                    };
                    Action::None
                } else if phase_elapsed > WINDOW_ACTION_TIMEOUT {
                    self.fail(if fullscreen_ready {
                        SmokeFailure::FullscreenReconfigurationNotObserved
                    } else {
                        SmokeFailure::FullscreenNotObserved
                    })
                } else {
                    Action::QueryFullscreen
                }
            }
            Phase::FullscreenHold { restore_to }
                if phase_elapsed >= self.hold =>
            {
                if observation.fullscreen == restore_to {
                    self.begin_stop_cycles()
                } else {
                    self.phase = Phase::AwaitFullscreenRestore {
                        expected: restore_to,
                    };
                    Action::ToggleFullscreen {
                        expected: restore_to,
                    }
                }
            }
            Phase::FullscreenHold { .. } => Action::None,
            Phase::AwaitFullscreenRestore { expected } => {
                if observation.fullscreen == expected {
                    self.begin_stop_cycles()
                } else if phase_elapsed > WINDOW_ACTION_TIMEOUT {
                    self.fail(SmokeFailure::FullscreenNotObserved)
                } else {
                    Action::QueryFullscreen
                }
            }
            Phase::AwaitStopped {
                remaining,
                completed,
            } => {
                if observation.playback.is_none() {
                    if remaining == 0 {
                        self.phase = Phase::Complete;
                        Action::ExitSuccess
                    } else {
                        let attempt = completed + 1;
                        self.phase = Phase::AwaitReopen { remaining, attempt };
                        Action::Open { attempt }
                    }
                } else if phase_elapsed > STOP_TIMEOUT {
                    self.fail(SmokeFailure::StopNotObserved)
                } else {
                    Action::None
                }
            }
            Phase::AwaitReopen { remaining, attempt } => {
                if observation.playback.is_some_and(|playback| {
                    playback.playing && playback.exact_target
                }) {
                    self.phase = Phase::ReopenHold { remaining, attempt };
                } else if phase_elapsed > PLAYBACK_START_TIMEOUT {
                    return self.fail(SmokeFailure::PlaybackNotReady);
                }
                Action::None
            }
            Phase::ReopenHold { remaining, attempt }
                if phase_elapsed >= self.hold =>
            {
                self.phase = Phase::AwaitStopped {
                    remaining: remaining - 1,
                    completed: attempt,
                };
                Action::Stop {
                    completed_reopens: attempt,
                }
            }
            Phase::ReopenHold { .. } => Action::None,
            Phase::Complete | Phase::Failed => Action::None,
        }
    }

    fn fail(&mut self, failure: SmokeFailure) -> Action {
        self.phase = Phase::Failed;
        Action::ExitFailure(failure)
    }

    fn begin_stop_cycles(&mut self) -> Action {
        self.phase = Phase::AwaitStopped {
            remaining: self.reopen_count,
            completed: 0,
        };
        Action::Stop {
            completed_reopens: 0,
        }
    }

    fn begin_resize(
        &mut self,
        observation: Observation,
        target: iced::Size,
    ) -> Action {
        let Some(baseline) = resize_baseline(observation) else {
            self.phase = Phase::AwaitResizeBaseline { target };
            return Action::None;
        };
        self.phase = Phase::AwaitResize { target, baseline };
        Action::Resize(target)
    }
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum HdrControlAction {
    Pause,
    Resume,
    QuietPaused,
    Finish,
    /// Seek by the configured distance, forward or back. The receipt's
    /// position is the proof.
    SeekForward,
    SeekBackward,
    /// Toggle the player's fullscreen mode; the receipt's `fullscreen` and
    /// surface extent are the proof.
    ToggleFullscreen,
    /// Select the next audio or subtitle track; the receipt's selected
    /// tracks are the proof.
    CycleAudio,
    CycleSubtitle,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HdrControlCommand {
    sequence: u64,
    action: HdrControlAction,
}

pub(crate) struct SmokeHarness {
    picture: Option<picture::Trial>,
    config: SmokeConfig,
    machine: SmokeMachine,
    started_at: Instant,
    phase_started_at: Instant,
    last_reported_generation: Option<u64>,
    hdr_command_sequence: u64,
    hdr_observation_sequence: u64,
    outcome: Option<SmokeOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmokeOutcome {
    Passed,
    Failed(SmokeFailure),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SmokeRunError {
    #[error("composited smoke validation failed: {0}")]
    Failed(SmokeFailure),
    #[error("composited smoke validation ended without a terminal result")]
    Incomplete,
    #[error("composited smoke validation state is unavailable")]
    StateUnavailable,
}

impl SmokeHarness {
    pub(crate) fn shared_from_environment()
    -> Result<Option<SharedSmokeHarness>, SmokeConfigError> {
        let Some(config) = SmokeConfig::from_environment()? else {
            return Ok(None);
        };
        let now = Instant::now();
        log::info!(
            "FERREX_SMOKE event=enabled timeout_s={} reopen_count={} seek_seconds={:.1} hold_s={} resize_policy={}",
            config.timeout.as_secs(),
            config.reopen_count,
            config.seek_seconds,
            config.hold.as_secs(),
            config.resize_policy.name(),
        );
        Ok(Some(Arc::new(Mutex::new(Self {
            machine: SmokeMachine::new(&config),
            config,
            started_at: now,
            phase_started_at: now,
            last_reported_generation: None,
            hdr_command_sequence: 0,
            picture: picture::Trial::configured(),
            hdr_observation_sequence: 0,
            outcome: None,
        }))))
    }

    pub(crate) fn requested() -> bool {
        std::env::var_os(SMOKE_MEDIA_ENV).is_some()
    }

    /// A bounded native-idle check must not wake Iced via any app subscription.
    /// The one outstanding task restores normal subscriptions after six seconds.
    pub(crate) fn quiet_requested() -> bool {
        HDR_QUIET.load(Ordering::Acquire)
    }

    /// Converts the harness terminal marker into the process-level result
    /// after Iced has completed orderly GPU/window teardown.
    pub(crate) fn verify_run(
        shared: &Option<SharedSmokeHarness>,
    ) -> Result<(), SmokeRunError> {
        let Some(shared) = shared else {
            return Ok(());
        };
        let harness =
            shared.lock().map_err(|_| SmokeRunError::StateUnavailable)?;
        verify_outcome(harness.outcome)
    }

    pub(crate) fn tick(
        shared: &Option<SharedSmokeHarness>,
        state: &mut State,
    ) -> Task<DomainMessage> {
        if Self::quiet_requested() {
            return Task::none();
        }
        let Some(shared) = shared else {
            return Task::none();
        };
        let Ok(mut harness) = shared.lock() else {
            log::error!(
                "FERREX_SMOKE event=failed reason={}",
                SmokeFailure::HarnessStateUnavailable
            );
            return iced::Task::done(
                ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                    ferrex_player_ui::common::quit::Message::Request,
                ),
            );
        };
        harness.poll(state)
    }

    fn poll(&mut self, state: &mut State) -> Task<DomainMessage> {
        let now = Instant::now();
        if now.saturating_duration_since(self.started_at) > self.config.timeout
        {
            let action = self.machine.fail(SmokeFailure::Timeout);
            return self.execute(state, action);
        }

        if self.config.expect_unavailable {
            return self.check_unavailable(state);
        }
        self.report_new_generation(state);
        if matches!(self.machine.phase, Phase::InitialHold)
            && let Some(trial) = self.picture.as_mut()
        {
            match trial.poll(state) {
                Ok(Some(task)) => return task,
                Ok(None) => self.picture = None,
                Err(failure) => {
                    let action = self.machine.fail(failure);
                    return self.execute(state, action);
                }
            }
        }
        if self.config.hdr_control_dir.is_some()
            && matches!(self.machine.phase, Phase::InitialHold)
        {
            return self.poll_hdr_control(state);
        }
        let observation = observe(state);
        let previous = self.machine.phase;
        let action = self.machine.advance(
            observation,
            now.saturating_duration_since(self.phase_started_at),
        );
        if self.machine.phase != previous {
            self.phase_started_at = now;
            log::info!(
                "FERREX_SMOKE event=phase phase={}",
                self.machine.phase.name()
            );
        }
        self.report_seek_proof(previous, observation);
        self.report_resize_proof(previous, observation, action);
        self.report_fullscreen_reconfiguration(previous, observation);
        self.execute(state, action)
    }

    /// This opt-in mailbox holds one real playback session while an external
    /// runner changes output state. A command is dispatched once per sequence;
    /// observed native pause/position and surface presentation are the receipt.
    fn poll_hdr_control(&mut self, state: &mut State) -> Task<DomainMessage> {
        let result = self.hdr_control_action(state);
        match result {
            Ok(Some(command)) => {
                self.hdr_command_sequence = command.sequence;
                log::info!(
                    "FERREX_HDR_SMOKE event=command sequence={} action={:?}",
                    command.sequence,
                    command.action,
                );
                match command.action {
                    HdrControlAction::QuietPaused => {
                        if !state
                            .domains
                            .player
                            .state
                            .playback_snapshot()
                            .is_some_and(|snapshot| snapshot.is_paused())
                        {
                            let action = self
                                .machine
                                .fail(SmokeFailure::HdrControlUnavailable);
                            return self.execute(state, action);
                        }
                        HDR_QUIET.store(true, Ordering::Release);
                        if let Err(failure) = self.publish_hdr_receipt(state) {
                            HDR_QUIET.store(false, Ordering::Release);
                            let action = self.machine.fail(failure);
                            return self.execute(state, action);
                        }
                        Task::perform(
                            async {
                                tokio::time::sleep(HDR_QUIET_DURATION).await;
                                HDR_QUIET.store(false, Ordering::Release);
                            },
                            |()| DomainMessage::Tick,
                        )
                    }
                    HdrControlAction::Finish => {
                        self.execute(state, Action::ExitSuccess)
                    }
                    HdrControlAction::SeekForward => Task::done(
                        DomainMessage::Player(PlayerMessage::SeekRelative(
                            self.config.seek_seconds,
                        )),
                    ),
                    HdrControlAction::SeekBackward => Task::done(
                        DomainMessage::Player(PlayerMessage::SeekRelative(
                            -self.config.seek_seconds,
                        )),
                    ),
                    HdrControlAction::ToggleFullscreen => Task::done(
                        DomainMessage::Player(PlayerMessage::ToggleFullscreen),
                    ),
                    HdrControlAction::CycleAudio => Task::done(
                        DomainMessage::Player(PlayerMessage::CycleAudioTrack),
                    ),
                    HdrControlAction::CycleSubtitle => {
                        Task::done(DomainMessage::Player(
                            PlayerMessage::CycleSubtitleTrack,
                        ))
                    }
                    HdrControlAction::Pause | HdrControlAction::Resume => {
                        let snapshot =
                            state.domains.player.state.playback_snapshot();
                        let already_observed =
                            snapshot.is_some_and(|snapshot| {
                                match command.action {
                                    HdrControlAction::Pause => {
                                        snapshot.is_paused()
                                    }
                                    HdrControlAction::Resume => {
                                        snapshot.is_playing()
                                    }
                                    _ => false,
                                }
                            });
                        if already_observed {
                            Task::none()
                        } else {
                            Task::done(DomainMessage::Player(
                                PlayerMessage::PlayPause,
                            ))
                        }
                    }
                }
            }
            Ok(None) => Task::none(),
            Err(failure) => {
                let action = self.machine.fail(failure);
                self.execute(state, action)
            }
        }
    }

    fn hdr_control_action(
        &mut self,
        state: &State,
    ) -> Result<Option<HdrControlCommand>, SmokeFailure> {
        self.publish_hdr_receipt(state)?;
        let directory = self
            .config
            .hdr_control_dir
            .as_ref()
            .ok_or(SmokeFailure::HdrControlUnavailable)?;
        let input = match std::fs::read(directory.join("command.json")) {
            Ok(input) => input,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(_) => return Err(SmokeFailure::HdrControlUnavailable),
        };
        if input.len() > 1024 {
            return Err(SmokeFailure::HdrControlUnavailable);
        }
        let command: HdrControlCommand = serde_json::from_slice(&input)
            .map_err(|_| SmokeFailure::HdrControlUnavailable)?;
        Ok((command.sequence > self.hdr_command_sequence).then_some(command))
    }

    fn publish_hdr_receipt(
        &mut self,
        state: &State,
    ) -> Result<(), SmokeFailure> {
        let directory = self
            .config
            .hdr_control_dir
            .as_ref()
            .ok_or(SmokeFailure::HdrControlUnavailable)?;
        let snapshot = state
            .domains
            .player
            .state
            .playback_snapshot()
            .ok_or(SmokeFailure::PlaybackNotReady)?;
        if snapshot.target != PlaybackTarget::MPV_VULKAN_COMPOSITED {
            return Err(SmokeFailure::WrongPresentationTarget);
        }
        if snapshot.last_error.is_some() {
            return Err(SmokeFailure::PlaybackBackendFailed);
        }
        if snapshot.end_reason.is_some() {
            return Err(SmokeFailure::PlaybackEndedEarly);
        }
        self.hdr_observation_sequence += 1;
        let surface = primary_surface_telemetry().map(|surface| {
            serde_json::json!({
                "generation": surface.generation,
                "extent": surface.extent,
                "distinct_images": surface.distinct_images,
                "presented_frames": surface.presented_frames,
                "color_generation": surface.color_generation,
                "hdr": surface.hdr,
                "reference_white_nits": surface.reference_white_nits,
                "peak_nits": surface.peak_nits,
            })
        });
        let receipt = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "observation_sequence": self.hdr_observation_sequence,
            "command_sequence": self.hdr_command_sequence,
            "quiet": Self::quiet_requested(),
            "quiet_duration_ms": HDR_QUIET_DURATION.as_millis(),
            "playback_generation": snapshot.generation.get(),
            "playing": snapshot.is_playing(),
            "paused": snapshot.is_paused(),
            "controls_visible": state.domains.player.state.controls,
            "position_seconds": snapshot.position.as_secs_f64(),
            "native_hdr": snapshot.capabilities.native_hdr,
            "fullscreen": snapshot.fullscreen,
            "target": format!("{:?}", snapshot.target),
            "audio_tracks": snapshot.tracks.audio.len(),
            "subtitle_tracks": snapshot.tracks.subtitles.len(),
            "selected_audio": snapshot
                .tracks
                .selected_audio
                .as_ref()
                .map(ToString::to_string),
            "selected_subtitle": snapshot
                .tracks
                .selected_subtitle
                .as_ref()
                .map(ToString::to_string),
            "surface": surface,
        });
        let temporary = directory.join("state.json.tmp");
        let destination = directory.join("state.json");
        std::fs::write(&temporary, receipt.to_string())
            .map_err(|_| SmokeFailure::HdrControlUnavailable)?;
        match std::fs::rename(&temporary, &destination) {
            Ok(()) => Ok(()),
            // Windows refuses to replace a file a reader holds open. The
            // next tick publishes a newer receipt; the runner sees no gap.
            Err(error)
                if cfg!(target_os = "windows")
                    && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                Ok(())
            }
            Err(_) => Err(SmokeFailure::HdrControlUnavailable),
        }
    }

    fn report_seek_proof(&self, previous: Phase, observation: Observation) {
        let Some(playback) = observation.playback else {
            return;
        };
        match previous {
            Phase::AwaitForwardSeek { baseline }
                if matches!(
                    self.machine.phase,
                    Phase::AwaitBackwardSeek { .. }
                ) =>
            {
                log::info!(
                    "FERREX_SMOKE event=seek_verified direction=forward baseline={baseline:.3} observed={:.3} delta={:.3}",
                    playback.position,
                    playback.position - baseline,
                );
            }
            Phase::AwaitBackwardSeek { baseline }
                if !matches!(
                    self.machine.phase,
                    Phase::AwaitBackwardSeek { .. } | Phase::Failed
                ) =>
            {
                log::info!(
                    "FERREX_SMOKE event=seek_verified direction=backward baseline={baseline:.3} observed={:.3} delta={:.3}",
                    playback.position,
                    baseline - playback.position,
                );
            }
            _ => {}
        }
    }

    fn report_resize_proof(
        &self,
        previous: Phase,
        observation: Observation,
        action: Action,
    ) {
        let Phase::AwaitResize { target, baseline } = previous else {
            return;
        };
        if !matches!(action, Action::ToggleFullscreen { expected: true }) {
            return;
        }
        let Some(surface) = observation.primary_surface else {
            return;
        };
        let expected = expected_physical_extent(baseline, target)
            .unwrap_or(surface.extent);
        let position = observation
            .playback
            .map_or(baseline.playback_position, |playback| playback.position);
        log::info!(
            "FERREX_SMOKE event=resize_verified logical={}x{} \
             baseline_generation={} generation={} expected_physical={}x{} \
             physical={}x{} distinct_images={} presented_frames={} \
             playback_delta={:.3}",
            target.width.round(),
            target.height.round(),
            baseline.surface.generation,
            surface.generation,
            expected[0],
            expected[1],
            surface.extent[0],
            surface.extent[1],
            surface.distinct_images,
            surface.presented_frames,
            position - baseline.playback_position,
        );
    }

    fn report_fullscreen_reconfiguration(
        &self,
        previous: Phase,
        observation: Observation,
    ) {
        let Phase::AwaitFullscreen {
            expected: true,
            deferred_resize: Some(baseline),
        } = previous
        else {
            return;
        };
        if !matches!(self.machine.phase, Phase::FullscreenHold { .. }) {
            return;
        }
        let Some(surface) = observation.primary_surface else {
            return;
        };
        let position = observation
            .playback
            .map_or(baseline.playback_position, |playback| playback.position);
        #[cfg(target_os = "macos")]
        report_macos_windows();
        log::info!(
            "FERREX_SMOKE event=fullscreen_reconfiguration_verified \
             baseline_generation={} generation={} \
             baseline_physical={}x{} physical={}x{} \
             distinct_images={} presented_frames={} playback_delta={:.3}",
            baseline.surface.generation,
            surface.generation,
            baseline.surface.extent[0],
            baseline.surface.extent[1],
            surface.extent[0],
            surface.extent[1],
            surface.distinct_images,
            surface.presented_frames,
            position - baseline.playback_position,
        );
    }

    /// Exercise Auto on a host that cannot provide embedded video.
    /// Allow a redraw before checking the terminal view and window ownership.
    fn check_unavailable(&mut self, state: &mut State) -> Task<DomainMessage> {
        use ferrex_player_ui::domains::ui::types::ViewState;

        let observation = observe(state);
        if observation.compositor_ready || observation.playback.is_some() {
            return self.execute(
                state,
                Action::ExitFailure(SmokeFailure::WrongPresentationTarget),
            );
        }
        match self.machine.phase {
            Phase::AwaitWindow if observation.window_ready => {
                self.machine.phase = Phase::AwaitInitialPlayback;
                self.phase_started_at = Instant::now();
                self.execute(state, Action::Open { attempt: 0 })
            }
            Phase::AwaitInitialPlayback
                if self.phase_started_at.elapsed()
                    >= Duration::from_secs(1) =>
            {
                if matches!(&state.domains.ui.state.view,
                    ViewState::VideoError { message, .. } if message.contains("embedded mpv playback"))
                {
                    self.machine.phase = Phase::Complete;
                    #[cfg(target_os = "macos")]
                    report_macos_windows();
                    log::info!("FERREX_SMOKE event=embedded_error_visible");
                    self.execute(state, Action::ExitSuccess)
                } else {
                    self.execute(
                        state,
                        Action::ExitFailure(
                            SmokeFailure::PlaybackBackendFailed,
                        ),
                    )
                }
            }
            _ => Task::none(),
        }
    }

    fn report_new_generation(&mut self, state: &State) {
        let Some(snapshot) = state.domains.player.state.playback_snapshot()
        else {
            return;
        };
        let generation = snapshot.generation.get();
        if self.last_reported_generation == Some(generation)
            || !snapshot.is_playing()
        {
            return;
        }
        self.last_reported_generation = Some(generation);
        #[cfg(target_os = "macos")]
        report_macos_windows();
        log::info!(
            "FERREX_SMOKE event=playback_ready generation={} target={:?} native_hdr={} fallback_count={} last_fallback={:?}",
            generation,
            snapshot.target,
            snapshot.capabilities.native_hdr,
            snapshot.fallback_chain.len(),
            snapshot.last_fallback.as_ref().map(|reason| reason.code)
        );
    }

    fn execute(
        &mut self,
        state: &mut State,
        action: Action,
    ) -> Task<DomainMessage> {
        match action {
            Action::None => Task::none(),
            Action::Open { attempt } => {
                if state
                    .domains
                    .player
                    .state
                    .begin_playback_attempt()
                    .is_none()
                {
                    let failure = self
                        .machine
                        .fail(SmokeFailure::PlaybackAttemptExhausted);
                    return self.execute(state, failure);
                }
                // Generated acceptance fixtures are silent; mute the session as well.
                state.domains.player.state.volume = 0.0;
                state.domains.player.state.is_muted = true;
                // Exercise the same default request as the normal 10-foot
                // launch. Observation still fails closed unless Auto resolves
                // to the in-process composited mpv target for every generation.
                state.domains.player.state.backend_request =
                    BackendRequest::Auto;
                log::info!(
                    "FERREX_SMOKE event=open attempt={} request=auto expected_target=mpv_vulkan_composited",
                    attempt
                );
                Task::done(DomainMessage::Player(
                    PlayerMessage::SetStreamSource(self.config.source.clone()),
                ))
            }
            Action::SeekRelative(seconds) => {
                let direction = if seconds.is_sign_negative() {
                    "backward"
                } else {
                    "forward"
                };
                log::info!(
                    "FERREX_SMOKE event=seek_relative direction={direction} seconds={seconds:.1}"
                );
                Task::done(DomainMessage::Player(PlayerMessage::SeekRelative(
                    seconds,
                )))
            }
            Action::Resize(size) => {
                if let Phase::AwaitResize { baseline, .. } = self.machine.phase
                {
                    let expected = expected_physical_extent(baseline, size)
                        .unwrap_or(baseline.surface.extent);
                    log::info!(
                        "FERREX_SMOKE event=resize width={:.0} height={:.0} \
                         baseline_logical={:.0}x{:.0} baseline_generation={} \
                         baseline_physical={}x{} baseline_distinct_images={} \
                         baseline_presented_frames={} expected_physical={}x{}",
                        size.width,
                        size.height,
                        baseline.logical_size.width,
                        baseline.logical_size.height,
                        baseline.surface.generation,
                        baseline.surface.extent[0],
                        baseline.surface.extent[1],
                        baseline.surface.distinct_images,
                        baseline.surface.presented_frames,
                        expected[0],
                        expected[1],
                    );
                    #[cfg(not(target_os = "linux"))]
                    if self.config.resize_burst
                        && let Some(id) = main_window(state)
                    {
                        return resize_burst(id, baseline.logical_size, size);
                    }
                } else {
                    log::info!(
                        "FERREX_SMOKE event=resize width={:.0} height={:.0}",
                        size.width,
                        size.height
                    );
                }
                main_window(state)
                    .map_or_else(Task::none, |id| window::resize(id, size))
            }
            Action::DeferResizeToFullscreen { target, baseline } => {
                log::info!(
                    "FERREX_SMOKE event=resize_deferred \
                     reason=client_request_not_observed \
                     requested_logical={:.0}x{:.0} observed_logical={:.0}x{:.0} \
                     baseline_generation={} baseline_physical={}x{} \
                     fullscreen_reconfiguration_required=true",
                    target.width,
                    target.height,
                    baseline.logical_size.width,
                    baseline.logical_size.height,
                    baseline.surface.generation,
                    baseline.surface.extent[0],
                    baseline.surface.extent[1],
                );
                log::info!(
                    "FERREX_SMOKE event=toggle_fullscreen expected=true \
                     reason=deferred_client_resize"
                );
                Task::done(DomainMessage::Player(
                    PlayerMessage::ToggleFullscreen,
                ))
            }
            Action::QuerySize => {
                let observed_at_size = state.window_size;
                main_window(state).map_or_else(Task::none, |id| {
                    window::size(id).map(move |size| {
                        DomainMessage::Ui(
                            WindowUiMessage::MainWindowSizeObserved {
                                id,
                                observed_at_size,
                                size,
                            }
                            .into(),
                        )
                    })
                })
            }
            Action::ToggleFullscreen { expected } => {
                log::info!(
                    "FERREX_SMOKE event=toggle_fullscreen expected={expected}"
                );
                Task::done(DomainMessage::Player(
                    PlayerMessage::ToggleFullscreen,
                ))
            }
            Action::QueryFullscreen => {
                let observed_at_size = state.window_size;
                main_window(state).map_or_else(Task::none, |id| {
                    window::mode(id).map(move |mode| {
                        DomainMessage::Ui(
                            WindowUiMessage::MainWindowModeObserved {
                                id,
                                size: observed_at_size,
                                mode,
                            }
                            .into(),
                        )
                    })
                })
            }
            Action::Stop { completed_reopens } => {
                log::info!(
                    "FERREX_SMOKE event=stop completed_reopens={completed_reopens}"
                );
                Task::done(DomainMessage::Player(PlayerMessage::Stop))
            }
            Action::ExitSuccess => {
                self.outcome = Some(SmokeOutcome::Passed);
                if self.config.expect_unavailable {
                    log::info!(
                        "FERREX_SMOKE event=complete status=passed unavailable=true"
                    );
                } else if self.config.hdr_control_dir.is_some() {
                    log::info!(
                        "FERREX_HDR_SMOKE event=complete status=passed command_sequence={}",
                        self.hdr_command_sequence,
                    );
                } else {
                    log::info!(
                        "FERREX_SMOKE event=complete status=passed reopen_count={}",
                        self.config.reopen_count,
                    );
                }
                iced::Task::done(
                    ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                        ferrex_player_ui::common::quit::Message::Request,
                    ),
                )
            }
            Action::ExitFailure(failure) => {
                self.outcome = Some(SmokeOutcome::Failed(failure));
                log::error!(
                    "FERREX_SMOKE event=complete status=failed reason={failure}"
                );
                // Exit is intentionally not conditional on a graceful stop: a
                // broken backend must not leave unattended validation hanging.
                iced::Task::done(
                    ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                        ferrex_player_ui::common::quit::Message::Request,
                    ),
                )
            }
        }
    }
}

fn verify_outcome(outcome: Option<SmokeOutcome>) -> Result<(), SmokeRunError> {
    match outcome {
        Some(SmokeOutcome::Passed) => Ok(()),
        Some(SmokeOutcome::Failed(failure)) => {
            Err(SmokeRunError::Failed(failure))
        }
        None => Err(SmokeRunError::Incomplete),
    }
}

// Send real AppKit resizes at a fixed cadence, independent of the render
// thread. AppKit may coalesce requests. The ordinary strict resize proof
// still checks the final extent, image rotation and playback progress.
#[cfg(not(target_os = "linux"))]
fn resize_burst(
    id: window::Id,
    from: iced::Size,
    to: iced::Size,
) -> Task<DomainMessage> {
    use iced::futures::{StreamExt as _, stream};
    let start = *RESIZE_START.get_or_init(Instant::now);
    let sizes = stream::iter(1..=30u32).then(move |step| async move {
        let deadline = start + Duration::from_secs_f64(f64::from(step) / 60.0);
        tokio::time::sleep_until(deadline.into()).await;
        let t = step as f32 / 30.0;
        iced::Size::new(
            (from.width + t * (to.width - from.width)).round(),
            (from.height + t * (to.height - from.height)).round(),
        )
    });
    Task::run(sizes, std::convert::identity)
        .then(move |size| window::resize(id, size))
}

#[cfg(not(target_os = "linux"))]
static RESIZE_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

// Follow each reconfiguration to the first frame actually handed to the
// presenter. Only an explicit burst starts this clock.
#[cfg(not(target_os = "linux"))]
pub(super) struct ResizeTiming {
    origin: Instant,
    started: Instant,
    configured: Instant,
    video: Instant,
    composition: super::gpu_host::GpuHostFrameComposition,
}

#[cfg(not(target_os = "linux"))]
impl ResizeTiming {
    pub(super) fn begin() -> Option<Self> {
        let origin = *RESIZE_START.get()?;
        let started = Instant::now();
        Some(Self {
            origin,
            started,
            configured: started,
            video: started,
            composition: Default::default(),
        })
    }

    pub(super) fn configured(&mut self) {
        self.configured = Instant::now();
    }

    pub(super) fn video(
        &mut self,
        composition: super::gpu_host::GpuHostFrameComposition,
    ) {
        self.video = Instant::now();
        self.composition = composition;
    }

    pub(super) fn presented(self, size: iced::Size<u32>) {
        let now = Instant::now();
        log::info!(
            "FERREX_SMOKE event=resize_present extent={}x{} at_us={} configure_us={} video_us={} ui_us={} composition={:?}",
            size.width,
            size.height,
            now.duration_since(self.origin).as_micros(),
            self.configured.duration_since(self.started).as_micros(),
            self.video.duration_since(self.configured).as_micros(),
            now.duration_since(self.video).as_micros(),
            self.composition
        );
    }
}

fn main_window(state: &State) -> Option<window::Id> {
    state.windows.get(WindowKind::Main)
}

#[cfg(target_os = "macos")]
fn report_macos_windows() {
    // Only inspect this process's windows on the Iced event loop.
    let visible = objc2::MainThreadMarker::new().map_or(0, |main| {
        let windows =
            objc2_app_kit::NSApplication::sharedApplication(main).windows();
        (0..windows.count())
            .filter(|&i| windows.objectAtIndex(i).isVisible())
            .count()
    });
    log::info!(
        "FERREX_SMOKE event=macos_presentation visible_windows={visible}"
    );
}

fn observe(state: &State) -> Observation {
    let playback =
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .map(|snapshot| PlaybackObservation {
                playing: snapshot.is_playing(),
                position: snapshot.position.as_secs_f64(),
                exact_target: snapshot.target
                    == PlaybackTarget::MPV_VULKAN_COMPOSITED,
                failed: snapshot.last_error.is_some(),
                ended: snapshot.end_reason.is_some(),
            });
    Observation {
        window_ready: main_window(state).is_some(),
        compositor_ready: state
            .domains
            .player
            .state
            .mpv_vulkan_compositor
            .as_ref()
            .is_some_and(|broker| broker.is_ready()),
        window_size: state.window_size,
        fullscreen: state.is_fullscreen,
        playback,
        primary_surface: primary_surface_telemetry(),
    }
}

fn alternate_resize(current: iced::Size) -> iced::Size {
    let width = current.width.max(1.0);
    let height = current.height.max(1.0);
    let shrink_fraction = (RESIZE_MAX_WIDTH_DELTA / width)
        .min(RESIZE_MAX_HEIGHT_DELTA / height)
        .min(RESIZE_MAX_SHRINK_FRACTION);

    iced::Size::new(
        (width * (1.0 - shrink_fraction)).round().max(1.0),
        (height * (1.0 - shrink_fraction)).round().max(1.0),
    )
}

fn resize_baseline(observation: Observation) -> Option<ResizeBaseline> {
    let playback = observation.playback.filter(|playback| playback.playing)?;
    Some(ResizeBaseline {
        logical_size: observation.window_size,
        surface: observation.primary_surface?,
        playback_position: playback.position,
    })
}

fn expected_physical_extent(
    baseline: ResizeBaseline,
    target: iced::Size,
) -> Option<[u32; 2]> {
    if baseline.logical_size.width <= 0.0
        || baseline.logical_size.height <= 0.0
        || target.width <= 0.0
        || target.height <= 0.0
    {
        return None;
    }

    // `State::window_size` and `window::resize` use logical pixels, while the
    // wgpu surface configuration is physical. Deriving the per-axis scale from
    // the simultaneously observed pre-resize pair handles fractional scaling
    // without assuming 1x. This bounded resize does not migrate outputs, so
    // that scale is stable for the corresponding replacement generation.
    let scale_x =
        baseline.surface.extent[0] as f32 / baseline.logical_size.width;
    let scale_y =
        baseline.surface.extent[1] as f32 / baseline.logical_size.height;
    let expected_width = target.width * scale_x;
    let expected_height = target.height * scale_y;
    if !scale_x.is_finite()
        || !scale_y.is_finite()
        || scale_x <= 0.0
        || scale_y <= 0.0
        || !expected_width.is_finite()
        || !expected_height.is_finite()
        || expected_width > u32::MAX as f32
        || expected_height > u32::MAX as f32
    {
        return None;
    }

    Some([
        expected_width.round() as u32,
        expected_height.round() as u32,
    ])
}

fn resize_is_proven(
    observation: Observation,
    target: iced::Size,
    baseline: ResizeBaseline,
) -> bool {
    let Some(surface) = observation.primary_surface else {
        return false;
    };
    let Some(expected_extent) = expected_physical_extent(baseline, target)
    else {
        return false;
    };
    let playback_continued = observation.playback.is_some_and(|playback| {
        playback.playing
            && playback.position
                >= baseline.playback_position + RESIZE_PLAYBACK_PROGRESS
    });

    sizes_match(observation.window_size, target)
        && surface.generation > baseline.surface.generation
        && extents_match(surface.extent, expected_extent)
        && surface.distinct_images >= RESIZE_MIN_DISTINCT_IMAGES
        && surface.presented_frames >= RESIZE_MIN_PRESENTED_FRAMES
        && playback_continued
}

fn fullscreen_reconfiguration_is_proven(
    observation: Observation,
    baseline: ResizeBaseline,
) -> bool {
    let Some(surface) = observation.primary_surface else {
        return false;
    };
    let playback_continued = observation.playback.is_some_and(|playback| {
        playback.playing
            && playback.position
                >= baseline.playback_position + RESIZE_PLAYBACK_PROGRESS
    });

    surface.generation > baseline.surface.generation
        && surface.distinct_images >= RESIZE_MIN_DISTINCT_IMAGES
        && surface.presented_frames >= RESIZE_MIN_PRESENTED_FRAMES
        && playback_continued
}

fn extents_match(left: [u32; 2], right: [u32; 2]) -> bool {
    left[0].abs_diff(right[0]) <= PHYSICAL_EXTENT_TOLERANCE
        && left[1].abs_diff(right[1]) <= PHYSICAL_EXTENT_TOLERANCE
}

fn sizes_match(left: iced::Size, right: iced::Size) -> bool {
    (left.width - right.width).abs() <= RESIZE_TOLERANCE
        && (left.height - right.height).abs() <= RESIZE_TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(reopen_count: u32) -> SmokeConfig {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.mkv");
        std::fs::write(&path, b"fixture").unwrap();
        SmokeConfig::from_path(
            path,
            Duration::from_secs(60),
            reopen_count,
            4.0,
            Duration::from_secs(1),
        )
        .unwrap()
    }

    fn observation(
        window_ready: bool,
        window_size: iced::Size,
        fullscreen: bool,
        playback: Option<PlaybackObservation>,
    ) -> Observation {
        Observation {
            window_ready,
            compositor_ready: window_ready,
            window_size,
            fullscreen,
            playback,
            primary_surface: Some(surface_telemetry(
                1,
                [
                    window_size.width.round() as u32,
                    window_size.height.round() as u32,
                ],
                3,
                10,
            )),
        }
    }

    fn surface_telemetry(
        generation: u64,
        extent: [u32; 2],
        distinct_images: usize,
        presented_frames: u64,
    ) -> PrimarySurfaceTelemetry {
        PrimarySurfaceTelemetry {
            generation,
            extent,
            distinct_images,
            presented_frames,
            color_generation: 1,
            hdr: false,
            reference_white_nits: 80,
            peak_nits: 80,
        }
    }

    fn playing(_generation: u64, position: f64) -> PlaybackObservation {
        PlaybackObservation {
            playing: true,
            position,
            exact_target: true,
            failed: false,
            ended: false,
        }
    }

    #[test]
    fn relative_or_non_file_media_is_rejected_without_echoing_the_path() {
        let relative = SmokeConfig::from_path(
            PathBuf::from("private-title.mkv"),
            Duration::from_secs(60),
            2,
            4.0,
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(
            relative.to_string(),
            "composited smoke media must be an absolute local path"
        );
        assert!(!relative.to_string().contains("private-title"));

        let directory = tempfile::tempdir().unwrap();
        let not_file = SmokeConfig::from_path(
            directory.path().to_path_buf(),
            Duration::from_secs(60),
            2,
            4.0,
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(
            not_file.to_string(),
            "composited smoke media must be an accessible regular file"
        );
    }

    #[test]
    fn strict_resize_environment_option_accepts_explicit_boole() {
        for value in ["1", "true", "TRUE", "yes", "on"] {
            assert_eq!(
                parse_env_bool(
                    SMOKE_STRICT_RESIZE_ENV,
                    Some(std::ffi::OsStr::new(value)),
                    false,
                )
                .unwrap(),
                true,
            );
        }
        for value in ["0", "false", "FALSE", "no", "off"] {
            assert_eq!(
                parse_env_bool(
                    SMOKE_STRICT_RESIZE_ENV,
                    Some(std::ffi::OsStr::new(value)),
                    true,
                )
                .unwrap(),
                false,
            );
        }
        assert_eq!(
            parse_env_bool(SMOKE_STRICT_RESIZE_ENV, None, false).unwrap(),
            false,
        );
        assert_eq!(
            parse_env_bool(SMOKE_STRICT_RESIZE_ENV, None, true).unwrap(),
            true,
        );
        assert!(matches!(
            parse_env_bool(
                SMOKE_STRICT_RESIZE_ENV,
                Some(std::ffi::OsStr::new("sometimes")),
                false,
            ),
            Err(SmokeConfigError::InvalidOption(SMOKE_STRICT_RESIZE_ENV))
        ));
    }

    #[test]
    fn machine_exercises_forward_and_backward_seek_resize_fullscreen_and_two_reopens()
     {
        let config = config(2);
        let mut machine = SmokeMachine::new(&config);
        let windowed =
            observation(true, iced::Size::new(1620.0, 1080.0), false, None);

        assert_eq!(
            machine.advance(windowed, Duration::ZERO),
            Action::Open { attempt: 0 }
        );
        let initial = observation(
            true,
            windowed.window_size,
            false,
            Some(playing(1, 0.0)),
        );
        assert_eq!(machine.advance(initial, Duration::ZERO), Action::None);
        assert_eq!(
            machine.advance(initial, config.hold),
            Action::SeekRelative(4.0)
        );

        let forward_sought = observation(
            true,
            windowed.window_size,
            false,
            Some(playing(1, 4.0)),
        );
        assert_eq!(
            machine.advance(forward_sought, Duration::ZERO),
            Action::SeekRelative(-4.0)
        );
        let backward_sought = observation(
            true,
            windowed.window_size,
            false,
            Some(playing(1, 0.0)),
        );
        let resize_target = alternate_resize(windowed.window_size);
        assert_eq!(
            machine.advance(backward_sought, Duration::ZERO),
            Action::Resize(resize_target)
        );
        let resized = Observation {
            primary_surface: Some(surface_telemetry(
                2,
                [
                    resize_target.width.round() as u32,
                    resize_target.height.round() as u32,
                ],
                2,
                2,
            )),
            ..observation(true, resize_target, false, Some(playing(1, 0.5)))
        };
        assert_eq!(
            machine.advance(resized, Duration::ZERO),
            Action::ToggleFullscreen { expected: true }
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            machine.advance(
                Observation {
                    fullscreen: true,
                    ..resized
                },
                Duration::ZERO,
            ),
            Action::QueryFullscreen,
        );
        let fullscreen = Observation {
            primary_surface: Some(surface_telemetry(3, [1920, 1200], 3, 5)),
            ..observation(
                true,
                iced::Size::new(1920.0, 1200.0),
                true,
                Some(playing(1, 1.0)),
            )
        };
        assert_eq!(machine.advance(fullscreen, Duration::ZERO), Action::None);
        assert_eq!(
            machine.advance(fullscreen, config.hold),
            Action::ToggleFullscreen { expected: false }
        );
        assert_eq!(
            machine.advance(resized, Duration::ZERO),
            Action::Stop {
                completed_reopens: 0
            }
        );

        let stopped = observation(true, resized.window_size, false, None);
        assert_eq!(
            machine.advance(stopped, Duration::ZERO),
            Action::Open { attempt: 1 }
        );
        let reopen_one = Observation {
            playback: Some(playing(2, 0.0)),
            ..stopped
        };
        assert_eq!(machine.advance(reopen_one, Duration::ZERO), Action::None);
        assert_eq!(
            machine.advance(reopen_one, config.hold),
            Action::Stop {
                completed_reopens: 1
            }
        );
        assert_eq!(
            machine.advance(stopped, Duration::ZERO),
            Action::Open { attempt: 2 }
        );
        let reopen_two = Observation {
            playback: Some(playing(3, 0.0)),
            ..stopped
        };
        assert_eq!(machine.advance(reopen_two, Duration::ZERO), Action::None);
        assert_eq!(
            machine.advance(reopen_two, config.hold),
            Action::Stop {
                completed_reopens: 2
            }
        );
        assert_eq!(
            machine.advance(stopped, Duration::ZERO),
            Action::ExitSuccess
        );
    }

    #[test]
    fn normal_policy_defers_unobserved_client_resize_to_proven_fullscreen() {
        let config = config(2);
        assert_eq!(
            config.resize_policy,
            ResizePolicy::AllowFullscreenReconfiguration
        );
        let mut machine = SmokeMachine::new(&config);
        machine.initial_fullscreen = Some(false);

        let window_size = iced::Size::new(1620.0, 1080.0);
        let target = alternate_resize(window_size);
        let windowed = Observation {
            primary_surface: Some(surface_telemetry(7, [1620, 1080], 3, 300)),
            ..observation(true, window_size, false, Some(playing(1, 10.0)))
        };
        let resize_baseline = resize_baseline(windowed).unwrap();
        machine.phase = Phase::AwaitResize {
            target,
            baseline: resize_baseline,
        };

        assert_eq!(
            machine.advance(windowed, WINDOW_ACTION_TIMEOUT + TICK_INTERVAL),
            Action::DeferResizeToFullscreen {
                target,
                baseline: resize_baseline,
            }
        );
        assert_eq!(
            machine.phase,
            Phase::AwaitFullscreen {
                expected: true,
                deferred_resize: Some(resize_baseline),
            }
        );

        let fullscreen_without_reconfiguration = Observation {
            fullscreen: true,
            playback: Some(playing(1, 10.5)),
            ..windowed
        };
        assert_eq!(
            machine.advance(fullscreen_without_reconfiguration, Duration::ZERO),
            Action::QueryFullscreen
        );

        let fullscreen_reconfigured = Observation {
            primary_surface: Some(surface_telemetry(8, [3840, 2160], 2, 2)),
            ..fullscreen_without_reconfiguration
        };
        assert_eq!(
            machine.advance(fullscreen_reconfigured, TICK_INTERVAL),
            Action::None
        );
        assert_eq!(machine.phase, Phase::FullscreenHold { restore_to: false });
    }

    #[test]
    fn deferred_resize_fails_if_fullscreen_never_reconfigures_the_surface() {
        let config = config(2);
        let mut machine = SmokeMachine::new(&config);
        machine.initial_fullscreen = Some(false);

        let window_size = iced::Size::new(1620.0, 1080.0);
        let target = alternate_resize(window_size);
        let windowed = Observation {
            primary_surface: Some(surface_telemetry(7, [1620, 1080], 3, 300)),
            ..observation(true, window_size, false, Some(playing(1, 10.0)))
        };
        machine.phase = Phase::AwaitResize {
            target,
            baseline: resize_baseline(windowed).unwrap(),
        };
        assert!(matches!(
            machine.advance(windowed, WINDOW_ACTION_TIMEOUT + TICK_INTERVAL),
            Action::DeferResizeToFullscreen { .. }
        ));

        let fullscreen_without_reconfiguration = Observation {
            fullscreen: true,
            playback: Some(playing(1, 20.0)),
            ..windowed
        };
        assert_eq!(
            machine.advance(
                fullscreen_without_reconfiguration,
                WINDOW_ACTION_TIMEOUT + TICK_INTERVAL,
            ),
            Action::ExitFailure(
                SmokeFailure::FullscreenReconfigurationNotObserved
            )
        );
    }

    #[test]
    fn strict_policy_requires_the_requested_client_resize() {
        let mut config = config(2);
        config.resize_policy = ResizePolicy::RequireClientResize;
        let mut machine = SmokeMachine::new(&config);

        let window_size = iced::Size::new(1620.0, 1080.0);
        let target = alternate_resize(window_size);
        let windowed = Observation {
            primary_surface: Some(surface_telemetry(7, [1620, 1080], 3, 300)),
            ..observation(true, window_size, false, Some(playing(1, 10.0)))
        };
        machine.phase = Phase::AwaitResize {
            target,
            baseline: resize_baseline(windowed).unwrap(),
        };

        assert_eq!(
            machine.advance(windowed, WINDOW_ACTION_TIMEOUT + TICK_INTERVAL),
            Action::ExitFailure(SmokeFailure::ResizeNotObserved)
        );
    }

    #[test]
    fn fullscreen_start_returns_windowed_before_requesting_resize() {
        let config = config(2);
        let mut machine = SmokeMachine::new(&config);
        let fullscreen =
            observation(true, iced::Size::new(3840.0, 2160.0), true, None);
        assert_eq!(
            machine.advance(fullscreen, Duration::ZERO),
            Action::Open { attempt: 0 }
        );
        let playing_fullscreen = Observation {
            playback: Some(playing(1, 0.0)),
            ..fullscreen
        };
        assert_eq!(
            machine.advance(playing_fullscreen, Duration::ZERO),
            Action::None
        );
        assert_eq!(
            machine.advance(playing_fullscreen, config.hold),
            Action::SeekRelative(4.0)
        );
        let forward_sought = Observation {
            playback: Some(playing(1, 4.0)),
            ..fullscreen
        };
        assert_eq!(
            machine.advance(forward_sought, Duration::ZERO),
            Action::SeekRelative(-4.0)
        );
        let backward_sought = Observation {
            playback: Some(playing(1, 0.0)),
            ..fullscreen
        };
        assert_eq!(
            machine.advance(backward_sought, Duration::ZERO),
            Action::ToggleFullscreen { expected: false }
        );
        let windowed = Observation {
            fullscreen: false,
            ..backward_sought
        };
        assert_eq!(
            machine.advance(windowed, Duration::ZERO),
            Action::Resize(alternate_resize(windowed.window_size))
        );
    }

    #[test]
    fn config_debug_never_contains_the_local_media_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private-smoke-title.mkv");
        std::fs::write(&path, b"fixture").unwrap();
        let config = SmokeConfig::from_path(
            path,
            Duration::from_secs(60),
            2,
            4.0,
            Duration::from_secs(1),
        )
        .unwrap();

        let diagnostic = format!("{config:?}");
        assert!(!diagnostic.contains("private-smoke-title"));
        assert!(diagnostic.contains("file:<redacted>"));
    }

    #[test]
    fn wrong_target_fails_instead_of_validating_a_fallback_backend() {
        let config = config(2);
        let mut machine = SmokeMachine::new(&config);
        let window =
            observation(true, iced::Size::new(1280.0, 720.0), false, None);
        assert_eq!(
            machine.advance(window, Duration::ZERO),
            Action::Open { attempt: 0 }
        );
        let wrong = PlaybackObservation {
            exact_target: false,
            ..playing(1, 0.0)
        };
        assert_eq!(
            machine.advance(
                Observation {
                    playback: Some(wrong),
                    ..window
                },
                Duration::ZERO,
            ),
            Action::ExitFailure(SmokeFailure::WrongPresentationTarget)
        );
    }

    #[test]
    fn open_waits_for_the_registered_compositor_device() {
        let config = config(2);
        let mut machine = SmokeMachine::new(&config);
        let mut not_ready =
            observation(true, iced::Size::new(1280.0, 720.0), false, None);
        not_ready.compositor_ready = false;

        assert_eq!(machine.advance(not_ready, Duration::ZERO), Action::None);
        assert_eq!(
            machine.advance(not_ready, WINDOW_TIMEOUT + TICK_INTERVAL),
            Action::ExitFailure(SmokeFailure::CompositorNotReady)
        );
    }

    #[test]
    fn terminal_outcome_controls_the_process_level_result() {
        assert!(verify_outcome(Some(SmokeOutcome::Passed)).is_ok());
        assert!(matches!(
            verify_outcome(Some(SmokeOutcome::Failed(
                SmokeFailure::PlaybackBackendFailed
            ))),
            Err(SmokeRunError::Failed(SmokeFailure::PlaybackBackendFailed))
        ));
        assert!(matches!(
            verify_outcome(None),
            Err(SmokeRunError::Incomplete)
        ));
    }

    #[test]
    fn resize_target_is_a_bounded_shrink() {
        assert_eq!(
            alternate_resize(iced::Size::new(1280.0, 720.0)),
            iced::Size::new(1120.0, 630.0)
        );
        assert_eq!(
            alternate_resize(iced::Size::new(1620.0, 1080.0)),
            iced::Size::new(1485.0, 990.0)
        );

        for current in [
            iced::Size::new(1280.0, 720.0),
            iced::Size::new(1620.0, 1080.0),
            iced::Size::new(3840.0, 2160.0),
        ] {
            let target = alternate_resize(current);
            assert!(target.width < current.width);
            assert!(target.height < current.height);
            assert!(current.width - target.width <= RESIZE_MAX_WIDTH_DELTA);
            assert!(current.height - target.height <= RESIZE_MAX_HEIGHT_DELTA);
        }
    }

    #[test]
    fn resize_proof_requires_new_scaled_rotating_surface_and_progress() {
        let target = iced::Size::new(1120.0, 630.0);
        let baseline = ResizeBaseline {
            logical_size: iced::Size::new(1280.0, 720.0),
            surface: surface_telemetry(7, [1920, 1080], 3, 240),
            playback_position: 4.0,
        };
        assert_eq!(
            expected_physical_extent(baseline, target),
            Some([1680, 945])
        );

        let proven = Observation {
            window_ready: true,
            compositor_ready: true,
            window_size: target,
            fullscreen: false,
            playback: Some(playing(1, 4.5)),
            primary_surface: Some(surface_telemetry(8, [1680, 945], 2, 2)),
        };
        assert!(resize_is_proven(proven, target, baseline));

        let logical_only = Observation {
            primary_surface: Some(surface_telemetry(7, [1920, 1080], 3, 241)),
            ..proven
        };
        assert!(!resize_is_proven(logical_only, target, baseline));

        let wrong_physical_extent = Observation {
            primary_surface: Some(surface_telemetry(8, [1120, 630], 2, 2)),
            ..proven
        };
        assert!(!resize_is_proven(wrong_physical_extent, target, baseline));

        let one_image = Observation {
            primary_surface: Some(surface_telemetry(8, [1680, 945], 1, 2)),
            ..proven
        };
        assert!(!resize_is_proven(one_image, target, baseline));

        let no_present_progress = Observation {
            primary_surface: Some(surface_telemetry(8, [1680, 945], 2, 1)),
            ..proven
        };
        assert!(!resize_is_proven(no_present_progress, target, baseline));

        let no_playback_progress = Observation {
            playback: Some(playing(1, 4.0)),
            ..proven
        };
        assert!(!resize_is_proven(no_playback_progress, target, baseline));
    }

    #[test]
    fn fullscreen_reconfiguration_proof_requires_rotation_and_progress() {
        let baseline = ResizeBaseline {
            logical_size: iced::Size::new(1620.0, 1080.0),
            surface: surface_telemetry(7, [1620, 1080], 3, 300),
            playback_position: 10.0,
        };
        let proven = Observation {
            window_ready: true,
            compositor_ready: true,
            window_size: iced::Size::new(3840.0, 2160.0),
            fullscreen: true,
            playback: Some(playing(1, 10.5)),
            primary_surface: Some(surface_telemetry(8, [3840, 2160], 2, 2)),
        };
        assert!(fullscreen_reconfiguration_is_proven(proven, baseline));

        let same_generation = Observation {
            primary_surface: Some(surface_telemetry(7, [3840, 2160], 2, 2)),
            ..proven
        };
        assert!(!fullscreen_reconfiguration_is_proven(
            same_generation,
            baseline
        ));

        let one_image = Observation {
            primary_surface: Some(surface_telemetry(8, [3840, 2160], 1, 2)),
            ..proven
        };
        assert!(!fullscreen_reconfiguration_is_proven(one_image, baseline));

        let no_present_progress = Observation {
            primary_surface: Some(surface_telemetry(8, [3840, 2160], 2, 1)),
            ..proven
        };
        assert!(!fullscreen_reconfiguration_is_proven(
            no_present_progress,
            baseline
        ));

        let no_playback_progress = Observation {
            playback: Some(playing(1, 10.0)),
            ..proven
        };
        assert!(!fullscreen_reconfiguration_is_proven(
            no_playback_progress,
            baseline
        ));
    }
}
