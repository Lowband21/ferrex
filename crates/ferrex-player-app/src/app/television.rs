//! Reuse desktop TV mode and the application's normal endpoint boot.
use super::{
    AppConfig, ICED_AW_FONT_BYTES, daemon_boot, daemon_settings, daemon_title,
};
use crate::{subscriptions, update, view};
use ferrex_player_ui::{
    common::messages::DomainMessage, domains::ui::theme::MediaServerTheme,
    state::State,
};
use iced::{Element, Program, Settings, Task, Theme, window};

#[cfg(feature = "tv-shell-qa")]
mod qa;

pub(super) fn run(config: AppConfig) -> crate::Result {
    let program = Television {
        config,
        #[cfg(feature = "tv-shell-qa")]
        scenario: None,
    };
    #[cfg(feature = "tv-shell-qa")]
    let result = qa::run(program);
    #[cfg(not(feature = "tv-shell-qa"))]
    let result = ferrex_tv_shell::run(program);
    result.map_err(|e| {
        iced::Error::WindowCreationFailed(Box::new(std::io::Error::other(e)))
    })
}

struct Television {
    config: AppConfig,
    #[cfg(feature = "tv-shell-qa")]
    scenario: Option<super::presets::PlayerScenario>,
}

impl ferrex_tv_shell::TvProgram for Television {
    fn remote(
        &self,
        state: &State,
        window: window::Id,
        key: ferrex_tv_shell::Remote,
        repeat: bool,
    ) -> DomainMessage {
        use ferrex_player_ui::common::controller_input::{
            ControllerButton as Button, ControllerEvent, ControllerInputMapper,
        };
        use ferrex_player_ui::domains::ui::shell_ui::{
            UiShellMessage, tenfoot::Message,
        };
        use ferrex_tv_shell::Remote;
        if state.endpoint.draining() || state.app_quit.is_some() {
            return DomainMessage::NoOp;
        }
        let button = match key {
            Remote::Up => Button::DPadUp,
            Remote::Down => Button::DPadDown,
            Remote::Left => Button::DPadLeft,
            Remote::Right => Button::DPadRight,
            Remote::Enter => Button::South,
            Remote::Back => Button::East,
            Remote::Search => Button::Select,
            Remote::Menu => Button::Start,
        };
        let action = ControllerInputMapper::new()
            .handle_event(ControllerEvent::ButtonPressed(button));
        DomainMessage::EndpointScoped {
            epoch: state.connection.epoch(),
            message: Box::new(DomainMessage::Ui(
                UiShellMessage::TenFoot(Message::WindowInput {
                    window,
                    action,
                    repeat,
                })
                .into(),
            )),
        }
    }
}

impl Program for Television {
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = iced_wgpu::Renderer;
    type Executor = iced::executor::Default;
    fn name() -> &'static str {
        "ferrex_tv"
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
    fn boot(&self) -> (State, Task<DomainMessage>) {
        #[cfg(feature = "tv-shell-qa")]
        if let Some(scenario) = self.scenario {
            let (mut state, task) = scenario.build_with_task(&self.config);
            state.interface_mode = self.config.interface_mode();
            return super::open_main(&self.config, true, state, task);
        }
        daemon_boot(&self.config, true)
    }
    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> Task<DomainMessage> {
        update::update(state, message)
    }
    fn view<'a>(
        &self,
        state: &'a State,
        id: window::Id,
    ) -> Element<'a, DomainMessage, Theme, iced_wgpu::Renderer> {
        view::view(state, id)
    }
    fn title(&self, state: &State, id: window::Id) -> String {
        daemon_title(state, id)
    }
    fn theme(&self, state: &State, id: window::Id) -> Option<Theme> {
        Some(MediaServerTheme::theme_for_state(state, Some(id)))
    }
    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        subscriptions::subscription_with_controller(state, false)
    }
}
