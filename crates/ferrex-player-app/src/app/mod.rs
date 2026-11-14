use std::sync::Arc;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
use std::sync::Mutex;

use env_logger::{Builder, Target};
use iced::{
    Application, Element, Font, Preset, Program as IcedProgram, Settings, Task,
    Theme, window,
};
use iced_aw::ICED_AW_FONT_BYTES;
const SEARCH_FONT: &[u8] =
    include_bytes!("../../../../design/assets/fonts/Inter.ttf");
use log::LevelFilter;

use crate::common::messages::DomainMessage;
use crate::domains::ui::{
    shell_ui::UiShellMessage, theme::MediaServerTheme, windows::WindowKind,
};
use crate::state::State;
use crate::{subscriptions, update, view};

pub mod bootstrap;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod gpu_host;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod hdr_overlay;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod hdr_smoke_readback;
pub(crate) mod native_service_qa;
pub mod presets;
pub(crate) mod quit;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
pub(crate) mod smoke_harness;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_display;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_host;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod steamos_identity;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod wayland_color;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod wayland_presentation;

pub use bootstrap::AppConfig;

#[cfg(target_os = "linux")]
const APPLICATION_ID: &str = "io.github.lowband21.FerrexPlayer";

/// Run the installed Ferrex player binary using environment-derived settings.
pub fn run() -> crate::Result {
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
    crate::infra::profiling::init();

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

/// Run the Ferrex player daemon with an explicit app configuration.
pub fn run_with_config(config: AppConfig) -> crate::Result {
    // The existing stable identity/profile has one ordinary process owner.
    // Retain its OS lock across the complete blocking app runtime; process death
    // releases it without a remote fence, journal, or reconnect policy.
    let _profile_owner = crate::domains::auth::DeviceIdentity::claim_profile()
        .map_err(|error| {
            eprintln!("Ferrex could not start: {error}");
            iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
                error.to_string(),
            )))
        })?;
    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    {
        let result = run_composited(config);
        quit::runtime_finished();
        log::info!("FERREX_QUIT milestone=runtime_released");
        result
    }
    #[cfg(not(all(feature = "mpv-vulkan-composited", target_os = "linux")))]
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

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
fn run_composited(config: AppConfig) -> crate::Result {
    let host = steamos_host::Host::initialize().map_err(|error| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
            error,
        )))
    })?;
    let native_qa = native_service_qa::Probe::from_environment(&config)
        .map_err(|error| {
            iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
                error,
            )))
        })?;
    let smoke_harness = smoke_harness::SmokeHarness::shared_from_environment()
        .map_err(|error| iced::Error::WindowCreationFailed(Box::new(error)))?;
    let broker = gpu_host::install();
    let runtime_broker = Arc::clone(&broker);
    let program = CompositedProgram {
        tenfoot_enabled: config.tenfoot_enabled(),
        config,
        broker,
        smoke_harness: smoke_harness.clone(),
        native_qa: native_qa.clone(),
        host: Mutex::new(host),
    };

    iced_winit::run_with_compositor(
        program,
        move |settings, _display, window, shell| {
            gpu_host::Compositor::request(
                settings,
                window,
                shell,
                Arc::clone(&runtime_broker),
            )
        },
    )?;
    smoke_harness::SmokeHarness::verify_run(&smoke_harness)
        .map_err(|error| iced::Error::WindowCreationFailed(Box::new(error)))?;
    native_service_qa::Probe::verify_run(&native_qa).map_err(|error| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
            error,
        )))
    })
}

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
struct CompositedProgram {
    config: AppConfig,
    tenfoot_enabled: bool,
    broker: Arc<
        ferrex_player_playback::vulkan_compositor::MpvVulkanCompositorBroker,
    >,
    smoke_harness: Option<smoke_harness::SharedSmokeHarness>,
    native_qa: Option<native_service_qa::SharedProbe>,
    host: Mutex<steamos_host::Host>,
}

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
impl IcedProgram for CompositedProgram {
    type State = State;
    type Message = steamos_host::Message;
    type Theme = Theme;
    type Renderer = iced_wgpu::Renderer;
    type Executor = iced::executor::Default;

    fn name() -> &'static str {
        "ferrex_player"
    }

    fn settings(&self) -> Settings {
        let mut settings = daemon_settings();
        settings.fonts.push(ICED_AW_FONT_BYTES.into());
        settings.fonts.push(SEARCH_FONT.into());
        settings
            .fonts
            .push(lucide_icons::lucide_font_bytes().into());
        settings
    }

    fn window(&self) -> Option<window::Settings> {
        None
    }

    fn boot(&self) -> (Self::State, Task<Self::Message>) {
        let (mut state, boot) = daemon_boot(&self.config, self.tenfoot_enabled);
        state.domains.player.state.mpv_vulkan_compositor =
            Some(Arc::clone(&self.broker));
        let host = self.host.lock().unwrap().reconcile(&mut state);
        (
            state,
            Task::batch([boot.map(steamos_host::Message::Domain), host]),
        )
    }

    fn update(
        &self,
        state: &mut Self::State,
        message: Self::Message,
    ) -> Task<Self::Message> {
        if let steamos_host::Message::Domain(message)
        | steamos_host::Message::ForwardDomain(message) = &message
        {
            if quit::handles(state, message) {
                return update::update(state, message.clone())
                    .map(steamos_host::Message::Domain);
            }
        } else if state.app_quit.is_some() {
            return Task::none();
        }
        let mut message = match message {
            steamos_host::Message::Domain(message) => {
                let mut host = self.host.lock().unwrap();
                if !host.input_admitted(state, &message) {
                    return Task::none();
                }
                if let Some(task) = host.text_shortcut(state, &message) {
                    return task;
                }
                if let Some(task) = host.window_shortcut(state, &message) {
                    return task;
                }
                message
            }
            steamos_host::Message::ForwardDomain(message) => {
                let mut host = self.host.lock().unwrap();
                if !host.input_admitted(state, &message) {
                    return Task::none();
                }
                if let Some(task) = host.window_shortcut(state, &message) {
                    return task;
                }
                message
            }
            host_message => {
                return self.host.lock().unwrap().update(state, host_message);
            }
        };
        let smoke_tick = matches!(
            ferrex_player_ui::endpoint::admitted(
                &message,
                state.connection.epoch()
            ),
            Some(DomainMessage::Tick)
        );
        let qa_update = native_service_qa::Probe::before_update(
            &self.native_qa,
            state,
            &mut message,
        );
        let app_task = update::update(state, message);
        let qa_task = native_service_qa::Probe::observe(
            &self.native_qa,
            state,
            qa_update,
        );

        let domain = if smoke_tick {
            Task::batch([
                app_task,
                qa_task,
                smoke_harness::SmokeHarness::tick(&self.smoke_harness, state),
                native_service_qa::Probe::tick(&self.native_qa, state),
            ])
        } else {
            Task::batch([app_task, qa_task])
        };
        let host = self.host.lock().unwrap().reconcile(state);
        Task::batch([domain.map(steamos_host::Message::Domain), host])
    }

    fn view<'a>(
        &self,
        state: &'a Self::State,
        window: window::Id,
    ) -> Element<'a, Self::Message, Self::Theme, Self::Renderer> {
        native_service_qa::Probe::view(
            &self.native_qa,
            state,
            window,
            view::view(state, window),
        )
        .map(steamos_host::Message::Domain)
    }

    fn title(&self, state: &Self::State, window: window::Id) -> String {
        daemon_title(state, window)
    }

    fn subscription(
        &self,
        state: &Self::State,
    ) -> iced::Subscription<Self::Message> {
        if state.app_quit.is_some() {
            return subscriptions::subscription(state)
                .map(steamos_host::Message::Domain);
        }
        let host = if self.host.lock().unwrap().needs_tick() {
            iced::time::every(steamos_host::TICK_INTERVAL)
                .map(|_| steamos_host::Message::Tick)
        } else {
            iced::Subscription::none()
        };
        if smoke_harness::SmokeHarness::quiet_requested() {
            return iced::Subscription::batch([
                host,
                quit::subscription(state).map(steamos_host::Message::Domain),
            ]);
        }
        let normal = subscriptions::subscription_with_controller(
            state,
            self.host.lock().unwrap().controller_active(),
        );
        let domain = if self.native_qa.is_some() {
            iced::Subscription::batch([
                normal,
                iced::time::every(native_service_qa::TICK_INTERVAL)
                    .map(|_| DomainMessage::Tick),
            ])
        } else if self.smoke_harness.is_some() {
            iced::Subscription::batch([
                normal,
                iced::time::every(smoke_harness::TICK_INTERVAL)
                    .map(|_| DomainMessage::Tick),
            ])
        } else {
            normal
        };
        iced::Subscription::batch([
            domain.map(steamos_host::Message::Domain),
            host,
        ])
    }

    fn theme(
        &self,
        state: &Self::State,
        window: window::Id,
    ) -> Option<Self::Theme> {
        Some(MediaServerTheme::theme_for_state(state, Some(window)))
    }
}

#[cfg(not(all(feature = "mpv-vulkan-composited", target_os = "linux")))]
fn run_standard(config: AppConfig) -> crate::Result {
    let tenfoot_enabled = config.tenfoot_enabled();
    if tenfoot_enabled {
        log::info!("10-foot mode enabled via --10ft or FERREX_10FT=1");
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
    .font(SEARCH_FONT)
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
    let (mut state, boot_task) =
        if let Some(preview) = config.design_preview.as_ref() {
            crate::design_preview::boot(config, preview)
        } else {
            #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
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
                target_os = "linux"
            )))]
            {
                bootstrap::runtime_boot(config)
            }
        };

    let (main_id, open) = window::open(window::Settings {
        size: if let Some(preview) = config.design_preview.as_ref() {
            preview.viewport
        } else if tenfoot_enabled {
            iced::Size::new(1920.0, 1080.0)
        } else {
            iced::Size::new(1620.0, 1080.0)
        },
        resizable: true,
        decorations: !tenfoot_enabled,
        transparent: true,
        exit_on_close_request: false,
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

fn daemon_settings() -> Settings {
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
        "Ferrex Search".to_string()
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
    .font(SEARCH_FONT)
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
        crate::domains::ui::views::auth::view_auth(
            state,
            &state.domains.auth.state.auth_flow,
            state.domains.auth.state.user_permissions.as_ref(),
        )
        .map(DomainMessage::from)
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
    .font(SEARCH_FONT)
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
