//! Iced application program for caller-owned Vulkan presentation.
//! The desktop program uses ordinary domain messages. Only the Linux wrapper
//! needs the extra SteamOS input, keyboard, and display messages.
use std::sync::Arc;

use iced::{Element, Program, Settings, Task, Theme, window};

use super::{
    AppConfig, ICED_AW_FONT_BYTES, daemon_boot, daemon_settings, daemon_title,
    gpu_host, native_service_qa, smoke_harness,
};
use crate::{subscriptions, update, view};
use ferrex_player_ui::{
    common::messages::DomainMessage, domains::ui::theme::MediaServerTheme,
    state::State,
};

#[cfg(target_os = "linux")]
use super::{quit, steamos_host};
#[cfg(target_os = "linux")]
use std::sync::Mutex;

pub(super) fn run(
    config: AppConfig,
    #[cfg(target_os = "linux")] probe_inputs: Option<
        native_service_qa::inputs::Inputs,
    >,
) -> crate::Result {
    #[cfg(not(target_os = "linux"))]
    if native_service_qa::requested() {
        return Err(iced::Error::WindowCreationFailed(Box::new(
            std::io::Error::other(
                "normal-service QA requires Linux mpv-vulkan-composited",
            ),
        )));
    }
    #[cfg(target_os = "linux")]
    let host = steamos_host::Host::initialize().map_err(|error| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
            error,
        )))
    })?;
    #[cfg(target_os = "linux")]
    let native_qa =
        native_service_qa::Probe::prepare(probe_inputs).map_err(|error| {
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
    };
    #[cfg(target_os = "linux")]
    let program = LinuxProgram {
        desktop: program,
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
    #[cfg(target_os = "linux")]
    native_service_qa::Probe::verify_run(&native_qa).map_err(|error| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(
            error,
        )))
    })?;
    Ok(())
}

struct CompositedProgram {
    config: AppConfig,
    tenfoot_enabled: bool,
    broker: Arc<
        ferrex_player_playback::vulkan_compositor::MpvVulkanCompositorBroker,
    >,
    smoke_harness: Option<smoke_harness::SharedSmokeHarness>,
}

impl CompositedProgram {
    fn subscriptions(
        &self,
        state: &State,
        controller_active: bool,
    ) -> iced::Subscription<DomainMessage> {
        if smoke_harness::SmokeHarness::quiet_requested()
            && state.app_quit.is_none()
        {
            return super::quit::subscription(state);
        }
        let normal = subscriptions::subscription_with_controller(
            state,
            controller_active,
        );
        if self.smoke_harness.is_some() && state.app_quit.is_none() {
            iced::Subscription::batch([
                normal,
                iced::time::every(smoke_harness::TICK_INTERVAL)
                    .map(|_| DomainMessage::Tick),
            ])
        } else {
            normal
        }
    }
}

impl Program for CompositedProgram {
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = iced_wgpu::Renderer;
    type Executor = iced::executor::Default;

    fn name() -> &'static str {
        "ferrex_player"
    }

    fn settings(&self) -> Settings {
        let mut settings = daemon_settings();
        settings.fonts.push(ICED_AW_FONT_BYTES.into());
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
        (state, boot)
    }

    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> Task<DomainMessage> {
        let tick = matches!(
            ferrex_player_ui::endpoint::admitted(
                &message,
                state.connection.epoch()
            ),
            Some(DomainMessage::Tick)
        );
        let task = update::update(state, message);
        if tick {
            Task::batch([
                task,
                smoke_harness::SmokeHarness::tick(&self.smoke_harness, state),
            ])
        } else {
            task
        }
    }

    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> Element<'a, DomainMessage, Theme, iced_wgpu::Renderer> {
        view::view(state, window)
    }

    fn title(&self, state: &State, window: window::Id) -> String {
        daemon_title(state, window)
    }

    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        self.subscriptions(state, true)
    }

    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        Some(MediaServerTheme::theme_for_state(state, Some(window)))
    }
}

#[cfg(target_os = "linux")]
struct LinuxProgram {
    desktop: CompositedProgram,
    native_qa: Option<native_service_qa::SharedProbe>,
    host: Mutex<steamos_host::Host>,
}

#[cfg(target_os = "linux")]
impl Program for LinuxProgram {
    type State = State;
    type Message = steamos_host::Message;
    type Theme = Theme;
    type Renderer = iced_wgpu::Renderer;
    type Executor = iced::executor::Default;

    fn name() -> &'static str {
        CompositedProgram::name()
    }
    fn settings(&self) -> Settings {
        self.desktop.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.desktop.window()
    }
    fn boot(&self) -> (State, Task<Self::Message>) {
        let (mut state, boot) = self.desktop.boot();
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
        let app_task = self.desktop.update(state, message);
        let qa_task = native_service_qa::Probe::observe(
            &self.native_qa,
            state,
            qa_update,
        );

        let domain = if smoke_tick {
            Task::batch([
                app_task,
                qa_task,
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
            self.desktop.view(state, window),
        )
        .map(steamos_host::Message::Domain)
    }

    fn title(&self, state: &Self::State, window: window::Id) -> String {
        self.desktop.title(state, window)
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
        let normal = self.desktop.subscriptions(
            state,
            self.host.lock().unwrap().controller_active(),
        );
        let domain = if self.native_qa.is_some() {
            iced::Subscription::batch([
                normal,
                iced::time::every(native_service_qa::TICK_INTERVAL)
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

    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        self.desktop.theme(state, window)
    }
}
