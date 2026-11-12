//! SteamOS window and native keyboard effects stay in the desktop host.
use std::time::{Duration, Instant};

use iced::{
    Rectangle, Task,
    advanced::widget::{Operation, operation},
    widget::Id,
    window,
};

use super::steamos_identity::Identity;
use crate::domains::ui::{
    messages::UiMessage,
    shell_ui::{search_keyboard, tenfoot},
    views::tenfoot::access,
};
use crate::{
    common::{focus::SpatialAction, messages::DomainMessage},
    state::State,
};

pub(super) const TICK_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub(super) enum Message {
    Domain(DomainMessage),
    ForwardDomain(DomainMessage),
    ShortcutFocused {
        shortcut: Shortcut,
        field: Option<Id>,
    },
    Tick,
    Display(super::steamos_display::Message),
    FieldFocus {
        nonce: u64,
        focused: bool,
    },
    KeyboardOpened {
        nonce: u64,
        result: Result<(), String>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct Shortcut {
    message: DomainMessage,
    binding: tenfoot::ControllerBinding,
    epoch: u64,
}
impl Shortcut {
    fn current(&self, state: &State) -> bool {
        self.epoch == state.connection.epoch()
            && tenfoot::controller_binding(state) == Some(self.binding)
    }
}

struct FocusedField {
    text_input: bool,
    focused: Option<Id>,
}
impl Operation<Option<Id>> for FocusedField {
    fn traverse(
        &mut self,
        visit: &mut dyn FnMut(&mut dyn Operation<Option<Id>>),
    ) {
        self.text_input = false;
        visit(self);
    }
    fn text_input(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::TextInput,
    ) {
        self.text_input = true;
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if let Some(id) = id
            && self.text_input
            && state.is_focused()
        {
            self.focused = Some(id.clone());
        }
        self.text_input = false;
    }
    fn finish(&self) -> operation::Outcome<Option<Id>> {
        operation::Outcome::Some(self.focused.clone())
    }
}

#[derive(Debug)]
struct KeyboardRequest {
    nonce: u64,
    field: Id,
    window: window::Id,
    epoch: u64,
    generation: u64,
    started: Instant,
    query_in_flight: bool,
    opening: bool,
}
impl KeyboardRequest {
    fn current(&self, state: &State) -> bool {
        self.epoch == state.connection.epoch()
            && self.generation == state.focus.input_generation()
            && state.windows.get_kind(self.window).is_some()
            && state.interface_mode.is_tenfoot()
    }
    fn probe(&mut self) -> Task<Message> {
        self.query_in_flight = true;
        let nonce = self.nonce;
        // Always report false if the target has not appeared yet. Iced's
        // stock query returns no message for an absent target, which would
        // otherwise leave a request waiting forever after the first frame.
        iced::advanced::widget::operate(operation::scope(
            crate::common::input_focus::scope_id(self.window, self.generation),
            FieldFocused {
                field: self.field.clone(),
                focused: false,
            },
        ))
        .map(move |focused| Message::FieldFocus { nonce, focused })
    }
}

struct FieldFocused {
    field: Id,
    focused: bool,
}
impl Operation<bool> for FieldFocused {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<bool>)) {
        visit(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.field) {
            self.focused = state.is_focused();
        }
    }
    fn finish(&self) -> operation::Outcome<bool> {
        operation::Outcome::Some(self.focused)
    }
}

#[derive(Debug)]
pub(super) struct Host {
    identity: Option<Identity>,
    pending: Option<KeyboardRequest>,
    nonce: u64,
    controller_active: bool,
    display: Option<super::steamos_display::Display>,
}
impl Host {
    pub(super) fn initialize() -> Result<Self, String> {
        Ok(Self {
            identity: Identity::from_environment()?,
            pending: None,
            nonce: 0,
            controller_active: false,
            display: super::steamos_display::Display::for_environment(),
        })
    }
    pub(super) fn active(&self) -> bool {
        self.identity.is_some()
    }
    pub(super) fn needs_tick(&self) -> bool {
        self.active() || self.display.is_some()
    }
    pub(super) fn controller_active(&self) -> bool {
        !self.active() || self.controller_active
    }

    pub(super) fn refresh_controller_focus(&mut self, state: &mut State) {
        let Some(identity) = &self.identity else {
            return;
        };
        let active = identity.controller_focused().unwrap_or(false);
        if active != self.controller_active {
            self.controller_active = active;
            if !active {
                self.pending = None;
            }
            // Retire queued packets as well as the producer. Restarting the
            // subscription snapshots held controls and requires fresh presses.
            state.domains.ui.state.tenfoot_shell.controller_epoch =
                Default::default();
            log::debug!("SteamOS application controller ownership: {active}");
        }
    }

    pub(super) fn input_admitted(
        &mut self,
        state: &mut State,
        message: &DomainMessage,
    ) -> bool {
        let mut inner = message;
        while let DomainMessage::EndpointScoped { message, .. } = inner {
            inner = message;
        }
        let gamepad = matches!(
            inner,
            DomainMessage::Ui(UiMessage::Shell(
                crate::domains::ui::shell_ui::UiShellMessage::TenFoot(
                    tenfoot::Message::GamepadInput { .. }
                )
            ))
        );
        if gamepad {
            self.refresh_controller_focus(state);
        }
        !gamepad || self.controller_active()
    }

    pub(super) fn window_shortcut(
        &mut self,
        state: &State,
        message: &DomainMessage,
    ) -> Option<Task<Message>> {
        use crate::{
            common::messages::CrossDomainEvent,
            domains::player::messages::PlayerMessage,
        };
        let display = self.display.as_mut()?;
        let mut inner = message;
        loop {
            match inner {
                DomainMessage::EndpointScoped { epoch, message } => {
                    if *epoch != state.connection.epoch() {
                        return None;
                    }
                    inner = message;
                }
                DomainMessage::ContentScoped { authority, message } => {
                    if !authority.is_current(state) {
                        return None;
                    }
                    inner = message;
                }
                _ => break,
            }
        }
        let restore = matches!(
            inner,
            DomainMessage::Event(CrossDomainEvent::RestoreWindow(_))
        );
        if !restore && !matches!(inner,
            DomainMessage::Player(PlayerMessage::ToggleFullscreen)
            | DomainMessage::Ui(UiMessage::Shell(crate::domains::ui::shell_ui::UiShellMessage::ToggleFullscreen))
            | DomainMessage::Event(CrossDomainEvent::MediaToggleFullscreen
                | CrossDomainEvent::SetWindowMode(window::Mode::Fullscreen)))
        {
            return None;
        }
        let fit = display.request_fit(state).map(Message::Display);
        let restore = if restore {
            state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                .map(|window| window::minimize(window, false))
                .unwrap_or_else(Task::none)
        } else {
            Task::none()
        };
        Some(Task::batch([restore, fit]))
    }

    /// X edits the selected native field. Elsewhere it retains Ferrex's Search
    /// action. Inspect the retained widget tree, rather than a second focus cache.
    pub(super) fn text_shortcut(
        &self,
        state: &State,
        original: &DomainMessage,
    ) -> Option<Task<Message>> {
        if !self.active() {
            return None;
        }
        let message = ferrex_player_ui::endpoint::admitted(
            original,
            state.connection.epoch(),
        )?;
        let DomainMessage::Ui(UiMessage::Shell(tenfoot_shell)) = message else {
            return None;
        };
        let crate::domains::ui::shell_ui::UiShellMessage::TenFoot(
            tenfoot::Message::GamepadInput {
                window,
                generation,
                epoch,
                action: SpatialAction::Search,
                repeat: false,
            },
        ) = tenfoot_shell
        else {
            return None;
        };
        let shortcut = Shortcut {
            message: original.clone(),
            binding: tenfoot::ControllerBinding {
                window: *window,
                generation: *generation,
                epoch: *epoch,
            },
            epoch: state.connection.epoch(),
        };
        if !shortcut.current(state) {
            return None;
        }
        Some(
            iced::advanced::widget::operate(operation::scope(
                crate::common::input_focus::scope_id(*window, *generation),
                FocusedField {
                    text_input: false,
                    focused: None,
                },
            ))
            .map(move |field| Message::ShortcutFocused {
                shortcut: shortcut.clone(),
                field,
            }),
        )
    }

    fn request_keyboard(&mut self, state: &State, field: Id) -> Task<Message> {
        let Some(window) = state.windows.focused else {
            return Task::none();
        };
        self.nonce = self.nonce.wrapping_add(1);
        let mut request = KeyboardRequest {
            nonce: self.nonce,
            field,
            window,
            epoch: state.connection.epoch(),
            generation: state.focus.input_generation(),
            started: Instant::now(),
            query_in_flight: false,
            opening: false,
        };
        let task = request.probe();
        self.pending = Some(request);
        task
    }

    /// Consume the existing semantic keyboard request without displaying the
    /// built-in key grid. Keep the canonical native TextInput and its draft.
    pub(super) fn reconcile(&mut self, state: &mut State) -> Task<Message> {
        state.windows.set_native_display_fit(self.display.is_some());
        let display = self
            .display
            .as_mut()
            .map(|display| display.probe(state).map(Message::Display))
            .unwrap_or_else(Task::none);
        if !self.active() {
            return display;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|request| !request.current(state))
        {
            self.pending = None;
        }
        let mut tasks = vec![display];
        let target = if let Some(field) =
            state.domains.ui.state.tenfoot_shell.access.keyboard
        {
            let target = field.widget_id(&state.domains.auth.state.auth_flow);
            tasks.push(
                access::update(state, access::Message::CloseKeyboard)
                    .task
                    .map(Message::Domain),
            );
            Some(target)
        } else if let Some(binding) = search_keyboard::token(state) {
            let target = binding.field.id();
            tasks.push(search_keyboard::close(state).task.map(Message::Domain));
            Some(target)
        } else {
            None
        };
        if let Some(field) = target {
            crate::common::input_focus::synchronize(state);
            tenfoot::synchronize_controller(state);
            tasks.push(self.request_keyboard(state, field));
        }
        Task::batch(tasks)
    }

    pub(super) fn update(
        &mut self,
        state: &mut State,
        message: Message,
    ) -> Task<Message> {
        match message {
            Message::Display(message) => {
                let pixels = self
                    .identity
                    .as_ref()
                    .and_then(|identity| identity.display_pixels().ok());
                return self
                    .display
                    .as_mut()
                    .map(|display| {
                        display
                            .update(state, message, pixels)
                            .map(Message::Display)
                    })
                    .unwrap_or_else(Task::none);
            }
            Message::ShortcutFocused { shortcut, field } => {
                self.refresh_controller_focus(state);
                if !self.controller_active() {
                    return Task::none();
                }
                if !shortcut.current(state) {
                    return Task::none();
                }
                return if let Some(field) = field {
                    self.request_keyboard(state, field)
                } else {
                    Task::done(Message::ForwardDomain(shortcut.message))
                };
            }
            Message::Tick => {
                self.refresh_controller_focus(state);
                if let Some(identity) = &self.identity {
                    match identity.close_requested() {
                        Ok(true) => {
                            return iced::Task::done(Message::Domain(
                                DomainMessage::AppQuit(
                                    crate::common::quit::Message::Request,
                                ),
                            ));
                        }
                        Err(error) => {
                            log::error!(
                                "SteamOS window identity lost: {error}"
                            );
                            return iced::Task::done(Message::Domain(
                                DomainMessage::AppQuit(
                                    crate::common::quit::Message::Request,
                                ),
                            ));
                        }
                        Ok(false) => {}
                    }
                }
                let display = self
                    .display
                    .as_mut()
                    .map(|display| display.probe(state).map(Message::Display))
                    .unwrap_or_else(Task::none);
                if let Some(request) = &mut self.pending {
                    if !request.current(state)
                        || (!request.opening
                            && request.started.elapsed()
                                > Duration::from_secs(2))
                    {
                        self.pending = None;
                    } else if !request.query_in_flight && !request.opening {
                        return Task::batch([display, request.probe()]);
                    }
                }
                return display;
            }
            Message::FieldFocus { nonce, focused } => {
                self.refresh_controller_focus(state);
                if !self.controller_active() {
                    return Task::none();
                }
                let Some(request) = &mut self.pending else {
                    return Task::none();
                };
                if request.nonce != nonce || !request.current(state) {
                    return Task::none();
                }
                request.query_in_flight = false;
                if focused
                    && state.windows.focused == Some(request.window)
                    && !request.opening
                {
                    request.opening = true;
                    return Task::perform(open_keyboard(), move |result| {
                        Message::KeyboardOpened { nonce, result }
                    });
                }
            }
            Message::KeyboardOpened { nonce, result } => {
                if self.pending.as_ref().is_some_and(|request| {
                    request.nonce == nonce && request.current(state)
                }) {
                    if let Err(error) = result {
                        log::warn!("SteamOS keyboard request failed: {error}");
                        state.domains.ui.state.tenfoot_shell.notice = Some(
                            "Use Steam + X to open the SteamOS keyboard."
                                .into(),
                        );
                    }
                    self.pending = None;
                }
            }
            Message::Domain(_) | Message::ForwardDomain(_) => {}
        }
        Task::none()
    }
}

async fn open_keyboard() -> Result<(), String> {
    // xdg-open in the Flatpak runtime uses the desktop portal. No Steamworks
    // App ID, host execution permission, text payload or text callback is used.
    let mut command = tokio::process::Command::new("xdg-open");
    command
        .arg("steam://open/keyboard")
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let status = tokio::time::timeout(Duration::from_secs(5), command.status())
        .await
        .map_err(|_| "keyboard portal request timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("keyboard portal returned {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn gaming_fullscreen_intents_fit_native_viewport_without_setting_window_mode()
     {
        use crate::{
            common::messages::CrossDomainEvent,
            domains::player::messages::PlayerMessage,
        };
        use iced::futures::StreamExt;
        use iced_runtime::{Action, task::into_stream};
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        let window = window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, window);
        let mut host = Host {
            identity: None,
            pending: None,
            nonce: 0,
            controller_active: false,
            display: Some(super::super::steamos_display::Display::new()),
        };
        drop(host.reconcile(&mut state));
        assert!(state.windows.native_display_fit());
        assert!(
            host.window_shortcut(
                &state,
                &DomainMessage::EndpointScoped {
                    epoch: state.connection.epoch() - 1,
                    message: Box::new(DomainMessage::Player(
                        PlayerMessage::ToggleFullscreen
                    )),
                }
            )
            .is_none(),
            "a retired player's completion must not refit this endpoint"
        );
        for intent in [
            DomainMessage::Player(PlayerMessage::ToggleFullscreen),
            DomainMessage::Event(CrossDomainEvent::MediaToggleFullscreen),
            DomainMessage::Event(CrossDomainEvent::SetWindowMode(
                window::Mode::Fullscreen,
            )),
        ] {
            let task = host.window_shortcut(&state, &intent).unwrap();
            let mut query = into_stream(task).unwrap();
            let Some(Action::Window(window::Action::GetMonitorSize(
                id,
                channel,
            ))) = query.next().await
            else {
                panic!("native display query");
            };
            assert_eq!(id, window);
            channel.send(Some(iced::Size::new(1920.0, 1200.0))).unwrap();
            let Some(Action::Output(message)) = query.next().await else {
                panic!("native display reply");
            };
            let mut result =
                into_stream(host.update(&mut state, message)).unwrap();
            assert!(matches!(result.next().await,
                Some(Action::Window(window::Action::Resize(id, size)))
                    if id == window && size == iced::Size::new(1920.0, 1200.0)));
            assert!(
                result.next().await.is_none(),
                "no game-resolution/fullscreen mode request"
            );
        }
        host.display = None;
        assert!(
            host.window_shortcut(
                &state,
                &DomainMessage::Player(PlayerMessage::ToggleFullscreen)
            )
            .is_none()
        );
    }
    use iced::{
        Element, Size,
        advanced::{Layout, layout, widget::Tree},
        widget::{container, text_input},
    };

    #[test]
    fn native_keyboard_focus_probe_preserves_selection_and_refuses_retired_scenes()
     {
        let window = window::Id::unique();
        let scope = crate::common::input_focus::scope_id(window, 3);
        let field = Id::from("native-keyboard-test");
        let mut view: Element<'_, (), iced::Theme, ()> = container(
            text_input("", "abcd").id(field.clone()).on_input(|_| ()),
        )
        .id(scope.clone())
        .into();
        let mut tree = Tree::new(&view);
        let input = tree.state.downcast_mut::<text_input::State<()>>();
        input.focus();
        input.select_range(3, 1);
        let node = view.as_widget_mut().layout(
            &mut tree,
            &(),
            &layout::Limits::new(Size::ZERO, Size::new(400., 60.)),
        );
        for (generation, expected) in [(3, Some(field.clone())), (2, None)] {
            let mut probe = operation::scope(
                crate::common::input_focus::scope_id(window, generation),
                FocusedField {
                    text_input: false,
                    focused: None,
                },
            );
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &(),
                &mut operation::black_box(&mut probe),
            );
            assert!(
                matches!(probe.finish(), operation::Outcome::Some(actual) if actual == expected)
            );
        }
        let input = tree.state.downcast_ref::<text_input::State<()>>();
        assert_eq!(
            input.cursor().state(&text_input::Value::new("abcd")),
            text_input::cursor::State::Selection { start: 3, end: 1 }
        );
    }
}
