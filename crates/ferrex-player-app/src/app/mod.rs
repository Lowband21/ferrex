use std::sync::Arc;

use env_logger::{Builder, Target};
use iced::{
    Application, Element, Font, Preset, Program as IcedProgram, Settings, Task,
    Theme, window,
};
use iced_aw::ICED_AW_FONT_BYTES;
use log::LevelFilter;

use crate::{subscriptions, update, view};
use ferrex_player_ui::common::messages::DomainMessage;
use ferrex_player_ui::domains::ui::{
    shell_ui::UiShellMessage, theme::MediaServerTheme, windows::WindowKind,
};
use ferrex_player_ui::infra::theme::typeface;
use ferrex_player_ui::state::State;

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "macos"))]
mod appkit_color;
pub mod bootstrap;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod composited;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod cut_frame;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod gpu_host;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod hdr_overlay;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod hdr_smoke_readback;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "macos"))]
mod moltenvk;
pub(crate) mod native_service_qa;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod output_color;
pub mod presets;
pub(crate) mod quit;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
pub(crate) mod smoke_harness;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_display;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_host;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_identity;
#[cfg(all(feature = "tv-shell", not(feature = "mpv-vulkan-composited")))]
mod television;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod wayland_color;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "windows", test)
))]
mod windows_color;
#[cfg(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "windows", test)
))]
mod windows_vulkan;

pub use bootstrap::AppConfig;

#[cfg(target_os = "linux")]
const APPLICATION_ID: &str = "io.github.lowband21.FerrexPlayer";

/// Run the installed Ferrex player binary using environment-derived settings.
pub fn run() -> crate::Result {
    #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--probe-audio"))
    {
        // The ordinary diagnostic must never open a real audio sink.
        let speakers = std::env::args_os()
            .skip(2)
            .eq([std::ffi::OsStr::new("--speakers")]);
        if !speakers && std::env::args_os().nth(2).is_some() {
            return Err(iced::Error::WindowCreationFailed(Box::new(
                std::io::Error::other(
                    "Use --probe-audio alone or with --speakers to play two quiet tones",
                ),
            )));
        }
        return ferrex_player_ui::playback_runtime::probe_audio(speakers)
            .map_err(|reason| {
                iced::Error::WindowCreationFailed(Box::new(
                    std::io::Error::other(reason),
                ))
            });
    }
    init_runtime_hooks();
    let mut config = AppConfig::from_environment();
    config.design_preview = crate::design_preview::DesignPreviewConfig::parse(
        std::env::args().skip(1),
    )
    .map_err(|error| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
            error,
        )))
    })?;
    run_with_config(config)
}

/// Initialize logging and optional profiling integrations for the app runtime.
pub fn init_runtime_hooks() {
    if std::env::var("RUST_LOG").is_err() {
        init_default_logger();
        log::info!("RUST_LOG not set; using default logger");
    } else {
        let _ = env_logger::try_init();
        log::info!("Initialized logger from env");
    }

    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    ferrex_player_ui::infra::profiling::init();

    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    log::info!("Profiling system initialized");

    #[cfg(feature = "profile-with-puffin")]
    log::info!(
        "Puffin server listening on 127.0.0.1:8585 - connect with: puffin_viewer --url 127.0.0.1:8585"
    );

    #[cfg(feature = "profile-with-tracy")]
    tracy_client::Client::start();
}

struct StartupProfile {
    _owner: ferrex_player_auth::profile_instance::ProfileInstance,
    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    inputs: Option<native_service_qa::inputs::Inputs>,
}

impl StartupProfile {
    fn claim(_config: &AppConfig) -> Result<Self, iced::Error> {
        // Check that a generated test profile is genuinely empty *before* our
        // ordinary single-instance guard creates its persistent lock file.
        #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
        let probe_inputs = native_service_qa::Probe::preflight(_config)
            .map_err(|error| {
                iced::Error::WindowCreationFailed(Box::new(
                    std::io::Error::other(error),
                ))
            })?;
        // The existing stable identity/profile has one ordinary process owner.
        // Retain its OS lock across the complete blocking app runtime; process death
        // releases it without a remote fence, journal, or reconnect policy.
        let owner = ferrex_player_auth::DeviceIdentity::claim_profile()
            .map_err(|error| {
                eprintln!("Ferrex could not start: {error}");
                iced::Error::WindowCreationFailed(Box::new(
                    std::io::Error::other(error.to_string()),
                ))
            })?;
        Ok(Self {
            _owner: owner,
            #[cfg(all(
                feature = "mpv-vulkan-composited",
                target_os = "linux"
            ))]
            inputs: probe_inputs,
        })
    }
}

/// Run the Ferrex player daemon with an explicit app configuration.
pub fn run_with_config(config: AppConfig) -> crate::Result {
    let _profile = StartupProfile::claim(&config)?;
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    {
        #[cfg(target_os = "linux")]
        let result = composited::run(config, _profile.inputs);
        #[cfg(not(target_os = "linux"))]
        let result = composited::run(config);
        quit::runtime_finished();
        log::info!("FERREX_QUIT milestone=runtime_released");
        result
    }
    #[cfg(not(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )))]
    {
        if native_service_qa::requested() {
            return Err(iced::Error::WindowCreationFailed(Box::new(
                std::io::Error::other(
                    "normal-service QA requires Linux mpv-vulkan-composited",
                ),
            )));
        }
        let result = run_standard(config);
        quit::runtime_finished();
        log::info!("FERREX_QUIT milestone=runtime_released");
        result
    }
}

#[cfg(not(all(
    feature = "mpv-vulkan-composited",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
fn run_standard(config: AppConfig) -> crate::Result {
    let tenfoot_enabled = config.tenfoot_enabled();
    if tenfoot_enabled {
        log::info!("10-foot mode enabled via --10ft or FERREX_10FT=1");
        #[cfg(all(
            feature = "tv-shell",
            not(feature = "mpv-vulkan-composited")
        ))]
        return television::run(config);
    }
    let boot_config = config.clone();

    iced::daemon::<State, DomainMessage, Theme, iced_wgpu::Renderer>(
        move || daemon_boot(&boot_config, tenfoot_enabled),
        update::update,
        view::view,
    )
    .settings(daemon_settings())
    .subscription(subscriptions::subscription)
    .font(ICED_AW_FONT_BYTES)
    .font(lucide_icons::lucide_font_bytes())
    .title(daemon_title)
    .theme(|state: &State, window| {
        MediaServerTheme::theme_for_state(state, Some(window))
    })
    .run()
}

fn init_default_logger() {
    let mut builder = Builder::new();
    builder
        .target(Target::Stdout)
        .filter_level(LevelFilter::Info)
        .filter_module("ferrex_player", LevelFilter::Debug)
        .filter_module("ferrex_player_app", LevelFilter::Debug)
        .filter_module("ferrex_player_ui", LevelFilter::Debug);

    let _ = builder.try_init();
}

fn daemon_boot(
    config: &AppConfig,
    tenfoot_enabled: bool,
) -> (State, Task<DomainMessage>) {
    let (state, boot_task) =
        if let Some(preview) = config.design_preview.as_ref() {
            crate::design_preview::boot(config, preview)
        } else {
            #[cfg(all(
                feature = "mpv-vulkan-composited",
                any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "windows"
                )
            ))]
            {
                if smoke_harness::SmokeHarness::requested() {
                    let mut state = bootstrap::base_state(config);
                    state.is_authenticated = true;
                    (state, Task::none())
                } else {
                    bootstrap::runtime_boot(config)
                }
            }
            #[cfg(not(all(
                feature = "mpv-vulkan-composited",
                any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "windows"
                )
            )))]
            {
                bootstrap::runtime_boot(config)
            }
        };

    open_main(config, tenfoot_enabled, state, boot_task)
}

fn open_main(
    config: &AppConfig,
    tenfoot_enabled: bool,
    mut state: State,
    boot_task: Task<DomainMessage>,
) -> (State, Task<DomainMessage>) {
    let (size, _placement) =
        if let Some(preview) = config.design_preview.as_ref() {
            (preview.viewport, None)
        } else if tenfoot_enabled {
            (iced::Size::new(1920.0, 1080.0), None)
        } else {
            fit_main_window(iced::Size::new(1620.0, 1080.0))
        };
    let (main_id, open) = window::open(window::Settings {
        size,
        resizable: true,
        decorations: !tenfoot_enabled,
        transparent: true,
        exit_on_close_request: false,
        // Windows places a new window down and to the right of the last one;
        // centred in the work area, a fitted window stays wholly on screen.
        #[cfg(target_os = "windows")]
        position: _placement
            .map_or(window::Position::Default, window::Position::Specific),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: application_id().to_string(),
            ..Default::default()
        },
        ..Default::default()
    });

    state.windows.set(WindowKind::Main, main_id);

    let boot = Task::batch([
        boot_task,
        open.map(|_| DomainMessage::NoOp),
        Task::done(DomainMessage::Ui(
            UiShellMessage::MainWindowOpened(main_id).into(),
        )),
    ]);

    (state, boot)
}

/// Logical room a window's frame takes around its content on Windows: the
/// caption and the resize borders.
const WINDOW_FRAME: iced::Size = iced::Size::new(16.0, 40.0);

/// The main window's size, shrunk to fit the primary display's work area
/// where the platform reports one, and the outer position that centres it
/// there, so a 1080-pixel screen, or a scaled one, shows the whole window
/// above the taskbar.
fn fit_main_window(size: iced::Size) -> (iced::Size, Option<iced::Point>) {
    match work_area() {
        Some(area) => {
            let size = fit_within(size, area.size());
            (size, Some(centred_in(size, area)))
        }
        None => (size, None),
    }
}

fn fit_within(size: iced::Size, area: iced::Size) -> iced::Size {
    let room = iced::Size::new(
        (area.width - WINDOW_FRAME.width).max(320.0),
        (area.height - WINDOW_FRAME.height).max(240.0),
    );
    iced::Size::new(size.width.min(room.width), size.height.min(room.height))
}

/// The outer position that centres a window of content `size`, with its
/// frame, in `area`.
fn centred_in(size: iced::Size, area: iced::Rectangle) -> iced::Point {
    iced::Point::new(
        (area.x + (area.width - size.width - WINDOW_FRAME.width) / 2.0)
            .max(area.x)
            .round(),
        (area.y + (area.height - size.height - WINDOW_FRAME.height) / 2.0)
            .max(area.y)
            .round(),
    )
}

/// The primary display's work area in logical pixels. The event loop has made
/// the process aware of per-monitor DPI by the time the first window opens.
#[cfg(target_os = "windows")]
fn work_area() -> Option<iced::Rectangle> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SystemParametersInfoW,
    };

    let mut area = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT to the pointer it is given.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut area).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    // SAFETY: a plain query of the system's DPI.
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    (scale > 0.0).then(|| iced::Rectangle {
        x: area.left as f32 / scale,
        y: area.top as f32 / scale,
        width: (area.right - area.left) as f32 / scale,
        height: (area.bottom - area.top) as f32 / scale,
    })
}

#[cfg(not(target_os = "windows"))]
fn work_area() -> Option<iced::Rectangle> {
    None
}

fn daemon_settings() -> Settings {
    typeface::bring();
    Settings {
        id: Some("ferrex-player".to_string()),
        antialiasing: false,
        default_font: Font::with_name("Inter"),
        #[cfg(not(target_os = "macos"))]
        vsync: false,
        #[cfg(target_os = "macos")]
        vsync: true,
        ..Default::default()
    }
}

fn application_title() -> &'static str {
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    if crate::evaluation_transport::requested() {
        return "Ferrex — Discovery diagnostics";
    }
    "Ferrex Player"
}

#[cfg(target_os = "linux")]
fn application_id() -> &'static str {
    #[cfg(feature = "discovery-diagnostics")]
    if crate::evaluation_transport::requested() {
        return "io.github.lowband21.FerrexPlayer.DiscoveryDiagnostics";
    }
    APPLICATION_ID
}

fn daemon_title(state: &State, window_id: window::Id) -> String {
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    if crate::evaluation_transport::requested() {
        return application_title().into();
    }
    if state
        .windows
        .get(WindowKind::Search)
        .is_some_and(|id| id == window_id)
    {
        format!(
            "Ferrex {}",
            state.domains.ui.state.search_sessions.workspace.title()
        )
    } else {
        if let Some(preview) = state.design_preview.as_ref() {
            format!(
                "Ferrex Design Preview · {} · {}",
                preview.scenario,
                preview
                    .bundle
                    .as_ref()
                    .map(|b| b.revision.as_str())
                    .unwrap_or("compiled defaults")
            )
        } else {
            "Ferrex Player".to_string()
        }
    }
}

/// Build the Ferrex application using the provided configuration.
pub fn application(
    config: AppConfig,
) -> Application<
    impl IcedProgram<State = State, Message = DomainMessage, Theme = Theme>,
> {
    let config = Arc::new(config);

    let boot_config = Arc::clone(&config);
    iced::application(
        move || bootstrap::runtime_boot(&boot_config),
        update::update,
        view_adapter,
    )
    .settings(application_settings())
    .title(application_title())
    .subscription(subscriptions::subscription)
    .font(ICED_AW_FONT_BYTES)
    .font(lucide_icons::lucide_font_bytes())
    .theme(app_theme)
    .window(window::Settings {
        size: iced::Size::new(1280.0, 720.0),
        resizable: true,
        decorations: true,
        transparent: true,
        exit_on_close_request: false,
        ..Default::default()
    })
    .presets(presets::collect(&config))
}

fn application_settings() -> Settings {
    typeface::bring();
    Settings {
        id: Some("ferrex-player".to_string()),
        antialiasing: true,
        default_font: Font::with_name("Inter"),
        ..Default::default()
    }
}

fn app_theme(state: &State) -> Theme {
    MediaServerTheme::theme_for_state(state, None)
}

fn view_adapter(
    state: &State,
) -> Element<'_, DomainMessage, Theme, iced::Renderer> {
    if let Some(id) = state.windows.get(WindowKind::Main) {
        view::view(state, id)
    } else if !state.is_authenticated {
        ferrex_player_ui::domains::ui::views::auth::view_auth(state)
    } else {
        iced::widget::container(
            iced::widget::Space::new()
                .width(iced::Length::Fill)
                .height(iced::Length::Fill),
        )
        .into()
    }
}

/// Convenience helper for tests to construct an application with custom presets.
pub fn application_with_presets(
    config: AppConfig,
    custom_presets: Vec<Preset<State, DomainMessage>>,
) -> Application<
    impl IcedProgram<State = State, Message = DomainMessage, Theme = Theme>,
> {
    let config = Arc::new(config);
    let boot_config = Arc::clone(&config);

    iced::application(
        move || bootstrap::runtime_boot(&boot_config),
        update::update,
        view_adapter,
    )
    .settings(application_settings())
    .title(application_title())
    .subscription(subscriptions::subscription)
    .font(ICED_AW_FONT_BYTES)
    .font(lucide_icons::lucide_font_bytes())
    .theme(app_theme)
    .window(window::Settings {
        size: iced::Size::new(1280.0, 720.0),
        resizable: true,
        decorations: true,
        transparent: true,
        exit_on_close_request: false,
        ..Default::default()
    })
    .presets(custom_presets)
}

#[cfg(test)]
mod window_fit_tests {
    use super::{centred_in, fit_within};
    use iced::{Point, Rectangle, Size};

    #[test]
    fn the_main_window_shrinks_to_a_small_or_scaled_work_area() {
        let wanted = Size::new(1620.0, 1080.0);
        // 1920x1080 at 100% with a 48-pixel taskbar.
        assert_eq!(
            fit_within(wanted, Size::new(1920.0, 1032.0)),
            Size::new(1620.0, 992.0)
        );
        // The same screen at 150%.
        assert_eq!(
            fit_within(wanted, Size::new(1280.0, 688.0)),
            Size::new(1264.0, 648.0)
        );
        // A large screen leaves it alone.
        assert_eq!(fit_within(wanted, Size::new(2560.0, 1400.0)), wanted);
    }

    #[test]
    fn the_fitted_window_is_centred_above_the_taskbar() {
        let area = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1032.0,
        };
        let size = fit_within(Size::new(1620.0, 1080.0), area.size());
        let at = centred_in(size, area);
        assert_eq!(at, Point::new(142.0, 0.0));
        assert!(at.y + size.height + 40.0 <= area.height);
        // A work area that does not start at the origin keeps the window in it.
        let shifted = Rectangle {
            x: 100.0,
            y: 50.0,
            ..area
        };
        assert_eq!(centred_in(size, shifted), Point::new(242.0, 50.0));
    }
}
