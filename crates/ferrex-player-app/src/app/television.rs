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
    let result =
        ferrex_tv_shell::Screen::open(&program).and_then(|mut screen| {
            #[cfg(all(
                feature = "webos",
                target_os = "linux",
                not(feature = "mpv-vulkan-composited")
            ))]
            let _plane =
                ferrex_player_playback::webos_presenter::VideoWindow::open(
                    "org.ferrexmedia.player",
                )?;
            screen.run_with(program, &mut ())
        });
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
    #[cfg(all(
        feature = "webos",
        target_os = "linux",
        not(feature = "mpv-vulkan-composited")
    ))]
    fn visibility(&self, state: &mut State, visible: bool) {
        if let Some(session) = &mut state.domains.player.state.video_opt {
            session.set_tv_visible(visible);
        }
    }
    fn memory_pressure(&self, state: &mut State) {
        state.image_service.memory_pressure();
    }
    fn retained_scroll(&self) -> bool {
        cfg!(all(
            feature = "webos",
            target_os = "linux",
            not(feature = "desktop-integration")
        ))
    }
    fn system_keyboard(
        &self,
        state: &State,
        cursor: iced::mouse::Cursor,
    ) -> bool {
        // Pointer focus asks the platform for its text editor. On the
        // remote, avoid popping up a second keyboard over Search.
        cursor.position().is_some()
            || !state.domains.search.state.tenfoot_keyboard.is_open()
    }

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
        let scoped = |message| DomainMessage::EndpointScoped {
            epoch: state.connection.epoch(),
            message: Box::new(message),
        };
        let transport = |message| {
            if repeat
                || !state.is_authenticated
                || state.domains.player.state.video_opt.is_none()
            {
                DomainMessage::NoOp
            } else {
                scoped(DomainMessage::Player(message))
            }
        };
        use ferrex_player_ui::domains::player::messages::PlayerMessage;
        let button = match key {
            Remote::Play => return transport(PlayerMessage::Play),
            Remote::Pause => return transport(PlayerMessage::Pause),
            Remote::PlayPause => return transport(PlayerMessage::PlayPause),
            Remote::Stop => return transport(PlayerMessage::Stop),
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
        scoped(DomainMessage::Ui(
            UiShellMessage::TenFoot(Message::WindowInput {
                window,
                action,
                repeat,
            })
            .into(),
        ))
    }
}

// The two scrollable documents are stable while their native scroll
// offsets change. New focus, row measurements, artwork, transitions, or
// changes to the underlying media or theme must invalidate immediately.
#[cfg(feature = "webos")]
fn translation_only(mut message: &DomainMessage) -> bool {
    use ferrex_player_ui::domains::ui::{
        messages::UiMessage,
        views::tenfoot::{
            detail::TenFootDetailMessage, home::TenFootHomeMessage,
        },
    };
    loop {
        match message {
            DomainMessage::EndpointScoped { message: inner, .. }
            | DomainMessage::ContentScoped { message: inner, .. } => {
                message = inner
            }
            DomainMessage::NoOp
            // Ping and controller deadlines affect the live overlays. The
            // tasks they produce still invalidate the document on changes.
            | DomainMessage::Remote(ferrex_player_ui::remote::Message::Tick)
            | DomainMessage::Ui(
                UiMessage::FrameTick(_)
                | UiMessage::NoOp
                | UiMessage::TenFootHome(TenFootHomeMessage::Scrolled(_))
                | UiMessage::TenFootDetail(TenFootDetailMessage::Scrolled(_)),
            ) => return true,
            _ => return false,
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
        #[cfg(feature = "webos")]
        if !translation_only(&message) {
            ferrex_tv_shell::scroll::invalidate();
        }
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
