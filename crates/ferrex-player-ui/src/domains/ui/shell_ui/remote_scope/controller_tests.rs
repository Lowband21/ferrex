//! Actual native tree, existing root input reducer, and complete selected task
//! drainage. Normalized controller packets exercise UI admission without devices.
use super::*;
use crate::{
    common::{
        focus::{SpatialAction, SpatialDirection},
        input_focus,
    },
    domains::ui::{
        shell_ui::tenfoot,
        views::tenfoot::{access, search, settings, sidebar_width},
        windows::WindowKind,
    },
    infra::design_tokens::{ScalingContext, SizeProvider},
};
use futures::StreamExt;
use iced::{Font, Pixels, advanced::renderer::Headless, widget::container};

#[path = "controller_tests/broadcast.rs"]
mod broadcast;
#[path = "controller_tests/detail.rs"]
mod detail;
#[path = "controller_tests/lists.rs"]
mod lists;
#[cfg(feature = "mpv")]
#[path = "player_activity_tests.rs"]
mod player_activity_tests;

struct Frame {
    state: Box<State>,
    renderer: Renderer,
    tree: Tree,
    size: Size,
    cached_settings_focus: Option<crate::common::focus::SemanticFocusState>,
    endpoint: Option<String>,
    drop_native_lookup: bool,
    requested_quit: Option<iced::window::Id>,
    requested_focus: Option<iced::window::Id>,
    captured_channel_actions:
        Option<Vec<crate::domains::ui::channels::ChannelsMessage>>,
}
#[derive(Default)]
struct TextBounds(Vec<(String, Rectangle)>);
impl Operation for TextBounds {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, content: &str) {
        self.0.push((content.to_owned(), bounds));
    }
}
fn view(state: &State) -> Element<'_, DomainMessage> {
    if !state.is_authenticated && !state.interface_mode.is_tenfoot() {
        return crate::view::view(
            state,
            state.windows.get(WindowKind::Main).unwrap(),
        );
    }
    let content = if !state.is_authenticated || access::server_editing(state) {
        access::view(state)
    } else if state.domains.search.state.presentation.is_overlay() {
        super::search(state, search::view(state))
    } else {
        // Search history is a page too. Measure it with its left sidebar.
        return crate::view::view(
            state,
            state.windows.get(WindowKind::Main).unwrap(),
        );
    };
    container(content)
        .id(input_focus::scope_id(
            state.windows.get(WindowKind::Main).unwrap(),
            state.focus.input_generation(),
        ))
        .into()
}
impl Frame {
    async fn new(mut state: Box<State>) -> Self {
        state.window_size = Size::new(1280.0, 540.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.5));
        let window = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        drop(crate::update::update(
            &mut state,
            DomainMessage::WindowFocusObserved {
                window,
                focused: true,
            },
        ));
        input_focus::synchronize(&mut state);
        tenfoot::synchronize_controller(&mut state);
        let renderer = <Renderer as Headless>::new(
            Font::with_name("Fira Sans"),
            Pixels(16.0),
            None,
        )
        .await
        .expect("existing headless native renderer");
        let tree = Tree::new(&view(&state));
        Self {
            state,
            renderer,
            tree,
            size: Size::new(1280.0, 540.0),
            cached_settings_focus: None,
            endpoint: None,
            drop_native_lookup: false,
            requested_quit: None,
            requested_focus: None,
            captured_channel_actions: None,
        }
    }
    fn operate(&mut self, mut op: Box<dyn Operation>) {
        loop {
            let selected = self
                .state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .clone();
            if let Some(cached) = self.cached_settings_focus.as_ref() {
                self.state.domains.ui.state.tenfoot_shell.settings.focus =
                    cached.clone();
            }
            {
                let mut element = view(&self.state);
                self.tree.diff(&element);
                let node = element.as_widget_mut().layout(
                    &mut self.tree,
                    &self.renderer,
                    &layout::Limits::new(Size::ZERO, self.size),
                );
                element.as_widget_mut().operate(
                    &mut self.tree,
                    Layout::new(&node),
                    &self.renderer,
                    op.as_mut(),
                );
            }
            self.state.domains.ui.state.tenfoot_shell.settings.focus =
                selected.clone();
            if self.cached_settings_focus.is_some() {
                self.cached_settings_focus = Some(selected);
            }
            match op.finish() {
                operation::Outcome::Chain(next) => op = next,
                _ => break,
            }
        }
    }
    fn measurement(&mut self) -> Measure {
        let mut measured = Measure::default();
        let mut element = view(&self.state);
        self.tree.diff(&element);
        let node = element.as_widget_mut().layout(
            &mut self.tree,
            &self.renderer,
            &layout::Limits::new(Size::ZERO, self.size),
        );
        element.as_widget_mut().operate(
            &mut self.tree,
            Layout::new(&node),
            &self.renderer,
            &mut measured,
        );
        measured
    }
    fn text_bounds(&mut self) -> TextBounds {
        let mut texts = TextBounds::default();
        let mut element = view(&self.state);
        self.tree.diff(&element);
        let node = element.as_widget_mut().layout(
            &mut self.tree,
            &self.renderer,
            &layout::Limits::new(Size::ZERO, self.size),
        );
        element.as_widget_mut().operate(
            &mut self.tree,
            Layout::new(&node),
            &self.renderer,
            &mut texts,
        );
        texts
    }
    async fn click_text(&mut self, label: &str) {
        let texts = self.text_bounds();
        let bounds = texts.0.iter().find(|(text, _)| text == label).unwrap().1;
        assert!(
            bounds.y >= 0.0
                && bounds.y + bounds.height <= self.size.height
                && bounds.x >= 0.0
                && bounds.x + bounds.width <= self.size.width,
            "visible native text target: {label}, {bounds:?}"
        );
        for event in iced_test::simulator::click() {
            self.raw_input(event, mouse::Cursor::Available(bounds.center()))
                .await;
        }
    }
    fn output(
        &mut self,
        mut message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        loop {
            match message {
                DomainMessage::QuitRequested { window } => {
                    self.requested_quit = Some(window);
                    return iced::Task::none();
                }
                DomainMessage::ContentScoped {
                    authority,
                    message: inner,
                } => {
                    if !authority.is_current(&self.state) {
                        return iced::Task::none();
                    }
                    message = *inner;
                }
                DomainMessage::Ui(message) => {
                    if let crate::domains::ui::messages::UiMessage::Channels(
                        action,
                    ) = &message
                        && let Some(captured) =
                            self.captured_channel_actions.as_mut()
                    {
                        captured.push(action.clone());
                        return iced::Task::none();
                    }
                    let native_submit = matches!(
                        &message,
                        crate::domains::ui::messages::UiMessage::Shell(
                            UiShellMessage::TenFoot(Message::SearchKeyboard(
                                super::super::search_keyboard::Message::Submit(
                                    _
                                )
                            ))
                        )
                    );
                    let task = crate::domains::ui::update::update_ui(
                        &mut self.state,
                        message,
                    )
                    .task;
                    input_focus::synchronize(&mut self.state);
                    super::super::search_keyboard::synchronize(&mut self.state);
                    tenfoot::synchronize_controller(&mut self.state);
                    return if self.drop_native_lookup && native_submit {
                        // Drain the real session wrapper and Submit admission;
                        // only its resulting lookup future is outside this case.
                        iced::Task::none()
                    } else {
                        task
                    };
                }
                DomainMessage::Search(message) => {
                    return crate::domains::search::update::update(
                        &mut self.state,
                        message,
                    )
                    .task;
                }
                DomainMessage::Auth(message) => {
                    return crate::update::update(
                        &mut self.state,
                        DomainMessage::Auth(message),
                    );
                }
                DomainMessage::Focus(message) => {
                    return crate::update::update(
                        &mut self.state,
                        DomainMessage::Focus(message),
                    );
                }
                DomainMessage::Connection(message) => {
                    return crate::update::update(
                        &mut self.state,
                        DomainMessage::Connection(message),
                    );
                }
                DomainMessage::Player(message) => {
                    return crate::domains::player::update::update_player(
                        &mut self.state,
                        message,
                    )
                    .task;
                }
                DomainMessage::Remote(message) => {
                    return crate::update::update(
                        &mut self.state,
                        DomainMessage::Remote(message),
                    );
                }
                DomainMessage::Endpoint(crate::endpoint::Message::Select(
                    value,
                )) => {
                    assert!(
                        self.endpoint.is_none(),
                        "one current typed selection"
                    );
                    self.endpoint = Some(value);
                    return iced::Task::none();
                }
                DomainMessage::NoOp => return iced::Task::none(),
                DomainMessage::LibraryStartup(message) => {
                    return crate::domains::library::startup::update(
                        &mut self.state,
                        message,
                    );
                }
                other => panic!("unhandled selected native effect {other:?}"),
            }
        }
    }
    async fn drain(&mut self, task: iced::Task<DomainMessage>) {
        let mut pending = vec![task];
        let mut count = 0;
        while let Some(task) = pending.pop() {
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                while let Some(action) = stream.next().await {
                    count += 1;
                    assert!(count < 100, "bounded selected input effects");
                    match action {
                        iced_runtime::Action::Widget(op) => self.operate(op),
                        iced_runtime::Action::Output(message) => {
                            pending.push(self.output(message))
                        }
                        iced_runtime::Action::Window(
                            iced::window::Action::GainFocus(id),
                        ) => {
                            assert_eq!(
                                Some(id),
                                self.state.windows.get(WindowKind::Main)
                            );
                            self.requested_focus = Some(id);
                        }
                        other => panic!("unhandled selected effect {other:?}"),
                    }
                }
            }
        }
    }
    async fn controller(&mut self, action: SpatialAction) {
        let binding = tenfoot::controller_binding(&self.state)
            .expect("active native main window");
        let task = self.output(DomainMessage::Ui(
            crate::domains::ui::messages::UiMessage::Shell(
                crate::domains::ui::shell_ui::UiShellMessage::TenFoot(
                    Message::GamepadInput {
                        window: binding.window,
                        generation: binding.generation,
                        epoch: binding.epoch,
                        action,
                        repeat: false,
                    },
                ),
            ),
        ));
        self.drain(task).await;
    }
    fn assert_control_visible(&mut self, id: &Id) {
        let measured = self.measurement();
        let target = measured
            .containers
            .get(id)
            .expect("current selected native control");
        let clipped = clipped_bounds(
            target.bounds,
            &target.regions,
            Rectangle::with_size(self.size),
        )
        .expect("selected control visible");
        assert!(
            (clipped.height - target.bounds.height).abs() < 0.1,
            "fully reveal current measured control: {:?}, {clipped:?}",
            target.bounds
        );
    }
    fn assert_focused_input_visible(&mut self) {
        let measured = self.measurement();
        let target = measured
            .nodes
            .iter()
            .find(|node| node.focused && measured.inputs.contains(&node.id))
            .expect("actual focused native text input");
        let clipped = clipped_bounds(
            target.bounds,
            &target.regions,
            Rectangle::with_size(self.size),
        )
        .expect("native editor visible");
        assert!(
            (clipped.height - target.bounds.height).abs() <= 0.51
                && (clipped.width - target.bounds.width).abs() <= 0.51,
            "actual field/caret must fit its measured viewport: {:?}, {clipped:?}",
            target.bounds
        );
    }
    #[track_caller]
    fn assert_native_action_visible(&mut self, id: &Id) {
        let measured = self.measurement();
        let target = measured
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .unwrap_or_else(|| {
                panic!("current selected native action missing: {id:?}")
            });
        let clipped = clipped_bounds(
            target.bounds,
            &target.regions,
            Rectangle::with_size(self.size),
        )
        .unwrap_or_else(|| {
            panic!(
                "selected native action {id:?} is outside its viewport at {:?}",
                target.bounds
            )
        });
        assert!(
            (clipped.height - target.bounds.height).abs() < 0.1
                && (clipped.width - target.bounds.width).abs() < 0.1,
            "actual action {id:?} is only partially visible at {:?}, {clipped:?}",
            target.bounds
        );
    }

    fn assert_action_intrinsic_height(&mut self, id: &Id, title: &str) {
        let measured = self.measurement();
        let bounds = measured
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .expect("current actual native action")
            .bounds;
        let mut probe = crate::domains::ui::views::tenfoot::components::action(
            title,
            Id::unique(),
            crate::domains::ui::messages::UiMessage::NoOp,
            false,
            true,
            self.state.domains.ui.state.size_provider.scale,
        );
        let mut tree = Tree::new(&probe);
        let intrinsic = probe
            .as_widget_mut()
            .layout(
                &mut tree,
                &self.renderer,
                &layout::Limits::new(
                    Size::ZERO,
                    Size::new(bounds.width, 8192.0),
                ),
            )
            .bounds();
        assert!(
            bounds.height + 0.1 >= intrinsic.height,
            "actual action must accommodate its native paragraph at the same width: {bounds:?}, intrinsic {intrinsic:?}"
        );
    }

    async fn reveal_browse(&mut self) {
        let key = self
            .state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focused()
            .unwrap()
            .clone();
        let witness = crate::domains::ui::views::tenfoot::components::measure::LayoutWitness::capture(&self.state).unwrap();
        let task = crate::domains::ui::views::tenfoot::browse::layout_ready(
            &mut self.state,
            key,
            witness,
        )
        .task;
        self.drain(task).await;
    }

    fn raw_event(
        &mut self,
        event: &Event,
        cursor: mouse::Cursor,
    ) -> (bool, Vec<DomainMessage>) {
        let mut messages = Vec::new();
        let captured = {
            let mut element = view(&self.state);
            self.tree.diff(&element);
            let node = element.as_widget_mut().layout(
                &mut self.tree,
                &self.renderer,
                &layout::Limits::new(Size::ZERO, self.size),
            );
            let mut shell = Shell::new(&mut messages);
            // Popups receive input before the underlying dialog in Iced.
            // Otherwise Home and Enter operate the dialog behind a menu.
            if let Some(mut menu) = element.as_widget_mut().overlay(
                &mut self.tree,
                Layout::new(&node),
                &self.renderer,
                &Rectangle::with_size(self.size),
                iced::Vector::ZERO,
            ) {
                let layout =
                    menu.as_overlay_mut().layout(&self.renderer, self.size);
                menu.as_overlay_mut().update(
                    event,
                    Layout::new(&layout),
                    cursor,
                    &self.renderer,
                    &mut iced_test::core::clipboard::Null,
                    &mut shell,
                );
            }
            if !shell.is_event_captured() {
                element.as_widget_mut().update(
                    &mut self.tree,
                    event,
                    Layout::new(&node),
                    cursor,
                    &self.renderer,
                    &mut iced_test::core::clipboard::Null,
                    &mut shell,
                    &Rectangle::with_size(self.size),
                );
            }
            shell.is_event_captured()
        };
        (captured, messages)
    }

    fn raw_enter(&mut self) -> (bool, Vec<DomainMessage>) {
        let mut captured = false;
        let mut messages = Vec::new();
        for event in
            iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
        {
            let (status, output) =
                self.raw_event(&event, mouse::Cursor::Unavailable);
            captured |= status;
            messages.extend(output);
        }
        (captured, messages)
    }

    async fn raw_input(&mut self, event: Event, cursor: mouse::Cursor) -> bool {
        fn query_edit(message: &DomainMessage) -> bool {
            match message {
                DomainMessage::Search(
                    crate::domains::search::SearchMessage::UpdateQuery(_),
                ) => true,
                DomainMessage::ContentScoped { message, .. }
                | DomainMessage::Ui(
                    crate::domains::ui::messages::UiMessage::SearchSession(
                        crate::domains::ui::search_sessions::Message::Forward {
                            message,
                            ..
                        },
                    ),
                ) => query_edit(message),
                _ => false,
            }
        }
        let (captured, messages) = self.raw_event(&event, cursor);
        for message in messages {
            let editing = query_edit(&message);
            let task = self.output(message);
            if editing {
                // Exercise the real synchronous draft reducer; this input
                // regression does not submit each intermediate lookup debounce.
                drop(task);
            } else {
                self.drain(task).await;
            }
        }
        captured
    }

    async fn hardware_text(&mut self, text: &str) {
        for character in text.chars() {
            let key = if character == ' ' {
                Key::Named(Named::Space)
            } else {
                Key::Character(character.to_string().into())
            };
            for event in iced_test::simulator::tap_key(
                key,
                Some(character.to_string().into()),
            ) {
                self.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
    }

    async fn setup_tab(&mut self, backwards: bool) {
        let mut event =
            iced_test::simulator::press_key(Key::Named(Named::Tab), None);
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modifiers,
            ..
        }) = &mut event
        {
            *modifiers = if backwards {
                iced::keyboard::Modifiers::SHIFT
            } else {
                iced::keyboard::Modifiers::default()
            };
        }
        let captured = self
            .raw_input(event.clone(), mouse::Cursor::Unavailable)
            .await;
        // The production global subscription sees the same native status.
        // A local owner must capture Tab so this cannot advance a second time.
        if let Some(message) = crate::common::focus::on_event(
            event,
            if captured {
                iced::event::Status::Captured
            } else {
                iced::event::Status::Ignored
            },
            self.state.windows.get(WindowKind::Main).unwrap(),
        ) {
            let task = self.output(DomainMessage::Focus(message));
            self.drain(task).await;
        }
    }

    /// A narrow window can require scrolling. Use the actual Tab path so a
    /// clipped, skipped or unreachable choice cannot pass on its layout alone.
    async fn tab_to(&mut self, target: &Id) {
        let mut visited = Vec::new();
        for _ in 0..32 {
            let focus = self
                .measurement()
                .nodes
                .into_iter()
                .find(|n| n.focused)
                .map(|n| n.id);
            if focus.as_ref() == Some(target) {
                self.assert_native_action_visible(target);
                return;
            }
            visited.push(focus);
            self.setup_tab(false).await;
            self.layout_tick().await;
        }
        panic!("Keyboard could not reach {target:?}, visited {visited:?}");
    }

    async fn tap(&mut self, key: Named) {
        for event in iced_test::simulator::tap_key(Key::Named(key), None) {
            self.raw_input(event, mouse::Cursor::Unavailable).await;
        }
        self.layout_tick().await;
    }

    /// Goes to a control with Tab and presses it with Enter.
    async fn press(&mut self, id: impl Into<Id>) {
        self.tab_to(&id.into()).await;
        self.tap(Named::Enter).await;
    }

    #[track_caller]
    fn assert_focused(&mut self, id: impl Into<Id>) {
        let id = id.into();
        self.assert_native_action_visible(&id);
        let nodes = self.measurement().nodes;
        let focused = nodes.iter().find(|n| n.focused).map(|n| &n.id);
        assert!(
            nodes.iter().any(|n| n.focused && n.id == id),
            "{id:?} expected, focused {focused:?}"
        );
    }

    /// How far something is scrolled down.
    fn scrolled_in(&mut self, id: &'static str) -> f32 {
        let id = Some(Id::from(id));
        let regions = self.measurement().regions;
        let region = regions.iter().find(|region| region.id == id);
        region.unwrap().translation.y
    }

    fn settle_back_to_top(&mut self) {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        // A focus event may already have started the dwell on this frame.
        for ms in [0, 200, 400] {
            tenfoot::back_to_top::synchronize(
                &mut self.state,
                now + Duration::from_millis(ms),
            );
        }
    }

    async fn click_input_control(&mut self, id: Id) {
        let measured = self.measurement();
        let node = measured
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing control {id:?}"));
        let position = clipped_bounds(
            node.bounds,
            &node.regions,
            Rectangle::with_size(self.size),
        )
        .expect("the actual pointer target is visible")
        .center();
        for event in iced_test::simulator::click() {
            self.raw_input(event, mouse::Cursor::Available(position))
                .await;
        }
    }

    fn scroll_access_pointer_target(&mut self, id: Id) {
        let measured = self.measurement();
        let node = measured.nodes.iter().find(|node| node.id == id).unwrap();
        let scroll = self
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .scrollable_id
            .clone();
        let region = node
            .regions
            .iter()
            .find(|region| region.id.as_ref() == Some(&scroll))
            .unwrap();
        // Scroll to the actual editor before clicking it, without changing
        // focus or repairing the keyboard's previous field binding.
        let y = (node.bounds.y - region.content.y).max(0.0).floor();
        self.operate(Box::new(operation::scrollable::scroll_to::<()>(
            scroll,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y }.into(),
        )));
    }

    async fn layout_tick(&mut self) {
        let mut messages = Vec::new();
        {
            let mut element = view(&self.state);
            self.tree.diff(&element);
            let node = element.as_widget_mut().layout(
                &mut self.tree,
                &self.renderer,
                &layout::Limits::new(Size::ZERO, self.size),
            );
            let mut shell = Shell::new(&mut messages);
            element.as_widget_mut().update(
                &mut self.tree,
                &Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                )),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &self.renderer,
                &mut iced_test::core::clipboard::Null,
                &mut shell,
                &Rectangle::with_size(self.size),
            );
        }
        for message in messages {
            let task = self.output(message);
            self.drain(task).await;
        }
    }
}

#[tokio::test]
async fn d6_setup_native_tab_reverse_draft_and_resize_reveal() {
    use crate::common::focus::ids;
    use crate::domains::auth::{
        messages::AuthMessage,
        types::{AuthenticationFlow, SetupStep},
    };
    use crate::state::InterfaceMode;
    use ferrex_player_api::auth::SetupStatus;

    for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
        let mut frame = Frame::new(Box::new(State::new_with_interface_mode(
            "http://127.0.0.1:9".into(),
            mode,
        )))
        .await;
        frame.size = Size::new(1440.0, 900.0);
        frame.state.window_size = frame.size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        // Signed out on a server whose probe read that it needs setup (D6),
        // and the login flow lists no account.
        crate::connection::testing::signed_out_with(
            &mut frame.state,
            SetupStatus {
                needs_setup: true,
                ..Default::default()
            },
        );
        let task = frame.output(DomainMessage::Auth(AuthMessage::UsersLoaded(
            Ok(Vec::new()),
        )));
        frame.drain(task).await;
        let task =
            frame.output(DomainMessage::Auth(AuthMessage::SetupNextStep));
        frame.drain(task).await;
        frame.layout_tick().await;
        frame
            .click_input_control(ids::auth_first_run_username())
            .await;
        frame.hardware_text("synthetic").await;
        frame
            .raw_input(
                Event::InputMethod(
                    iced::advanced::input_method::Event::Preedit(
                        "pending".into(),
                        None,
                    ),
                ),
                mouse::Cursor::Unavailable,
            )
            .await;
        frame.setup_tab(false).await;
        assert!(
            frame
                .measurement()
                .nodes
                .iter()
                .any(|n| n.id == ids::auth_first_run_username() && n.focused),
            "Tab must retain an uncommitted composing editor in both modes"
        );
        frame
            .raw_input(
                Event::InputMethod(iced::advanced::input_method::Event::Closed),
                mouse::Cursor::Unavailable,
            )
            .await;
        for backwards in [false, true] {
            frame.setup_tab(backwards).await;
            let measured = frame.measurement();
            let focused = measured
                .nodes
                .iter()
                .find(|node| node.focused)
                .map(|node| node.id.clone());
            assert_eq!(
                focused,
                Some(if backwards {
                    ids::auth_first_run_username()
                } else {
                    ids::auth_first_run_display_name()
                }),
                "actual {mode:?} Tab routes once through the native owner"
            );
            frame
                .hardware_text(if backwards { "x" } else { "Display" })
                .await;
        }
        let AuthenticationFlow::FirstRunSetup {
            username,
            display_name,
            ..
        } = &frame.state.domains.auth.state.auth_flow
        else {
            panic!("retained setup")
        };
        assert_eq!(username, "syntheticx");
        assert_eq!(display_name, "Display");
        frame.size = Size::new(480.0, 270.0);
        frame.state.window_size = frame.size;
        frame.layout_tick().await;
        frame.assert_focused_input_visible();
        // Traverse all four live fields while compact. The measured reveal
        // follows the native editor instead of an estimated field position.
        for (expected, draft) in [
            (ids::auth_first_run_display_name(), ""),
            (ids::auth_first_run_password(), "synthetic-pass"),
            (ids::auth_first_run_confirm_password(), "synthetic-pass"),
        ] {
            frame.setup_tab(false).await;
            let measured = frame.measurement();
            assert_eq!(
                measured
                    .nodes
                    .iter()
                    .find(|n| n.focused)
                    .map(|n| n.id.clone()),
                Some(expected)
            );
            frame.assert_focused_input_visible();
            frame.hardware_text(draft).await;
        }
        let measured = frame.measurement();
        assert!(
            measured
                .regions
                .iter()
                .find(|r| r.id.as_ref()
                    == Some(&Id::from("auth-setup-step-body")))
                .unwrap()
                .translation
                .y
                > 0.0
        );
        // Returning through a genuine local previous/next transition preserves
        // owner drafts without submitting any account or claim request.
        let task =
            frame.output(DomainMessage::Auth(AuthMessage::SetupPreviousStep));
        frame.drain(task).await;
        let task =
            frame.output(DomainMessage::Auth(AuthMessage::SetupNextStep));
        frame.drain(task).await;
        if mode.is_tenfoot() {
            let endpoint = frame.state.server_url.clone();
            let texts = frame.text_bounds();
            assert!(texts.0.iter().any(|(text, _)| text == "Desktop mode"));
            frame.click_text("Change server").await;
            assert!(access::server_editing(&frame.state));
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
            assert!(!access::server_editing(&frame.state));
            assert_eq!(frame.state.server_url, endpoint);
            assert!(
                frame.endpoint.is_none(),
                "Cancel never requests an endpoint replacement"
            );
        }
        let AuthenticationFlow::FirstRunSetup {
            username,
            display_name,
            password,
            confirm_password,
            current_step,
            ..
        } = &mut frame.state.domains.auth.state.auth_flow
        else {
            panic!("retained setup")
        };
        assert_eq!(username, "syntheticx");
        assert_eq!(display_name, "Display");
        assert_eq!(password.as_str(), "synthetic-pass");
        assert_eq!(confirm_password.as_str(), "synthetic-pass");
        // A locally supplied already-verified PIN-step fixture exercises final
        // Review reflow; no device binding or final submission is executed.
        *current_step = SetupStep::Pin;
        input_focus::synchronize(&mut frame.state);
        let task =
            crate::domains::auth::update::focus_task_for_current_auth_flow(
                &frame.state,
            );
        frame.drain(task).await;
        frame.layout_tick().await;
        frame.setup_tab(false).await;
        frame.assert_focused_input_visible();
        let task = frame.output(DomainMessage::Auth(AuthMessage::SkipPinSetup));
        frame.drain(task).await;
        frame.layout_tick().await;
        let measured = frame.measurement();
        let body = measured
            .regions
            .iter()
            .find(|r| r.id.as_ref() == Some(&Id::from("auth-setup-step-body")))
            .unwrap();
        assert_eq!(
            body.translation.y, 0.0,
            "Review starts at its title, never the preceding editor offset"
        );
        assert!(body.content.width <= body.bounds.width + 0.1);
        let texts = frame.text_bounds();
        for label in [
            "Ferrex creates the account now and signs you in on this device.",
            "User name",
        ] {
            let bounds =
                texts.0.iter().find(|(text, _)| text == label).unwrap().1;
            assert!(
                bounds.x >= body.bounds.x - 0.1
                    && bounds.x + bounds.width
                        <= body.bounds.x + body.bounds.width + 0.1,
                "{mode:?} Review text wraps within its actual scrolling width: {label}, {bounds:?}"
            );
        }
        for label in ["Ready", "Back", "Create account"] {
            let bounds =
                texts.0.iter().find(|(text, _)| text == label).unwrap().1;
            assert!(
                Rectangle::with_size(frame.size).contains(bounds.position())
                    && bounds.y + bounds.height <= frame.size.height,
                "{mode:?} footer remains visible"
            );
        }
        assert!(!frame.state.is_authenticated);
    }
}

#[tokio::test]
async fn d6_constrained_browse_measures_each_pane_and_releases_native_enter_to_header()
 {
    use crate::domains::ui::{
        library_ui::all_libraries,
        shell_ui::{Scope, tenfoot::HeaderTarget},
        tabs::TabId,
        views::{
            library_surface::{self, MediaKey, SurfaceId, index::BrowseIndex},
            tenfoot::{browse, components::navigation as nav},
        },
    };
    use ferrex_core::{
        api::types::catalog_indices::*,
        player_prelude::{Library, LibraryType, MediaID, MovieID},
    };
    use ferrex_model::LibraryLikeMut;
    use std::sync::Arc;
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    let id = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let mut library =
        Library::new("Movies".into(), LibraryType::Movies, vec![]);
    library.id = id;
    state.domains.library.state.libraries = vec![library];
    state
        .tab_manager
        .set_libraries(&state.domains.library.state.libraries);
    state.tab_manager.get_or_create_tab(TabId::Library(id));
    state.tab_manager.set_active_tab(TabId::Library(id));
    state.domains.ui.state.scope = Scope::Library(id);
    let authority =
        crate::common::messages::ContentTaskAuthority::capture(&state).unwrap();
    let grant = authority.snapshot.as_ref().unwrap();
    let stamp = AllLibraryIndexStamp {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        catalog_sequence: 7,
        watch_sequence: 8,
    };
    let media = MediaKey {
        library_id: id,
        media_id: MediaID::Movie(MovieID(uuid::Uuid::from_u128(7))),
    };
    let applied = all_libraries::AppliedIndex {
        sort_groups: vec![],
        sort_values: vec![],
        authority,
        request: uuid::Uuid::new_v4(),
        filters: all_libraries::draft_spec(&state),
        stamp,
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: 1,
                matched: 1,
            },
            series: CatalogPartitionCount {
                total: 0,
                matched: 0,
            },
        },
        normalized_query: None,
        observation: None,
        index: BrowseIndex {
            movies: vec![media],
            series: vec![],
        },
    };
    library_surface::retained_mut(&mut state)
        .scoped_indices
        .insert(id, Arc::new(applied));
    library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::Library(id));
    library_surface::retained_mut(&mut state)
        .preferences
        .libraries
        .insert(id, library_surface::ViewMode::Wide);
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    let task = nav::prepare(&mut frame.state);
    frame.drain(task).await;
    let play = nav::key(
        format!("browse:{id}"),
        BrowseIndex::key(media).0.clone(),
        "play",
    );
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(play.clone())
    );
    frame.drain(input_focus::main(nav::widget_id(&play))).await;
    frame.size = Size::new(960.0, 540.0);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
    frame.state.domains.ui.state.scaled_layout =
        crate::infra::constants::layout::calculations::ScaledLayout::new(
            3.0,
            crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
        );
    input_focus::synchronize(&mut frame.state);
    tenfoot::synchronize_controller(&mut frame.state);
    frame.reveal_browse().await;
    frame.reveal_browse().await;
    let retained_details = nav::key(
        format!("browse:{id}"),
        BrowseIndex::key(media).0.clone(),
        "details",
    );
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&retained_details),
        "reflow of a removed standalone Play stays on the same media"
    );
    frame.assert_native_action_visible(&Id::from(nav::widget_id(
        &retained_details,
    )));
    assert!(
        browse::scene(&frame.state)
            .targets
            .iter()
            .all(|target| target.node.id.action != "play")
    );
    let library_key = nav::key("browse-controls", "library", "activate");
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(library_key.clone())
    );
    frame
        .drain(input_focus::main(nav::widget_id(&library_key)))
        .await;
    frame.reveal_browse().await;
    let key = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .unwrap()
        .clone();
    frame.assert_native_action_visible(&Id::from(nav::widget_id(&key)));

    // The library list is now a picker. Return from it before walking the
    // horizontal toolbar to the combined Sort & filter button.
    frame.controller(SpatialAction::Activate).await;
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .browse_library_picker
    );
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&nav::key("browse-libraries", id.to_string(), "activate"))
    );
    frame.controller(SpatialAction::Back).await;
    frame.reveal_browse().await;
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&library_key)
    );
    frame.assert_native_action_visible(&Id::from(nav::widget_id(&library_key)));
    let mut visited = vec![];
    for _ in 0..4 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Right))
            .await;
        frame.reveal_browse().await;
        let toolbar = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focused()
            .unwrap()
            .clone();
        assert_eq!(toolbar.region, "browse-controls");
        frame.assert_native_action_visible(&Id::from(nav::widget_id(&toolbar)));
        visited.push(toolbar.entity);
        if visited.last().unwrap() == "sort" {
            break;
        }
    }
    assert!(
        visited == ["wide", "posters", "sort"]
            || visited == ["wide", "posters", "save", "sort"],
        "only enabled actions on the way to Sort & filter: {visited:?}"
    );

    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    for _ in 0..3 {
        let selected = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focused()
            .unwrap()
            .clone();
        if selected.region != "browse-status" {
            break;
        }
        frame.reveal_browse().await;
        frame
            .assert_native_action_visible(&Id::from(nav::widget_id(&selected)));
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
    }
    frame.reveal_browse().await;
    let details = nav::key(
        format!("browse:{id}"),
        BrowseIndex::key(media).0.clone(),
        "details",
    );
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&details)
    );
    frame.assert_native_action_visible(&Id::from(nav::widget_id(&details)));
    let menu = details.clone();
    // X uses the existing Menu action directly from the poster. There is no
    // second shelf focus stop, including in the compact viewport.
    frame.controller(SpatialAction::Menu).await;
    let poster = browse::poster_key(media);
    for button in crate::domains::ui::menu::MenuButton::TENFOOT_ACTIONS {
        frame.layout_tick().await;
        frame.assert_control_visible(&crate::domains::ui::views::tenfoot::components::poster_reveal::reveal_id(&poster, button));
        if button != crate::domains::ui::menu::MenuButton::Connections {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
    }
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&menu)
    );
    frame.assert_native_action_visible(&Id::from(nav::widget_id(&menu)));

    // Retain the actually focused native child, then move keyboard ownership to
    // the header. Raw Enter must remain available to the existing dispatcher.
    drop(tenfoot::update(&mut frame.state, Message::FocusHeader));
    frame.state.domains.ui.state.tenfoot_shell.header_focus =
        Some(HeaderTarget::Search);
    let retained_native = Id::from(nav::widget_id(&menu));
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|node| node.id == retained_native && node.focused),
        "regression must retain the previously focused real native child"
    );
    let (captured, messages) = frame.raw_enter();
    assert!(!captured, "a stale native child must not consume header OK");
    assert!(
        messages.is_empty(),
        "inactive body must not publish its old action: {messages:?}"
    );
    let task = tenfoot::update(
        &mut frame.state,
        Message::Input(SpatialAction::Activate),
    )
    .task;
    assert!(frame.state.domains.search.state.presentation.is_open());
    drop(task);
    assert!(browse::constrained(&frame.state));

    frame.state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Hidden;
    frame.state.domains.search.state.tenfoot_keyboard = Default::default();
    frame.state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::UserSettings;
    frame.state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(3.0);
    frame.state.domains.ui.state.tenfoot_shell.header_focus = None;
    input_focus::synchronize(&mut frame.state);
    tenfoot::synchronize_controller(&mut frame.state);
    let task = settings::input(
        &mut frame.state,
        SpatialAction::Move(SpatialDirection::Down),
    )
    .task;
    frame.drain(task).await;
    let key = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .focused()
        .unwrap()
        .clone();
    let witness = crate::domains::ui::views::tenfoot::components::measure::LayoutWitness::capture(&frame.state).unwrap();
    let task =
        settings::layout_ready(&mut frame.state, key.clone(), witness).task;
    frame.drain(task).await;
    frame.assert_control_visible(&input_focus::reveal_id(&key));
}

// Keep the native tree and drain the focus tasks across Done. A fresh
// Simulator has no record of where the real layout returned the caret.
#[tokio::test]
async fn compact_keyboard_reveals_offscreen_done_and_returns_to_query_opener() {
    use crate::domains::{
        search::{
            keyboard::{TenFootKeyboardKey, TenFootKeyboardState},
            types::SearchPresentation,
        },
        ui::{
            messages::UiMessage,
            search_sessions::Message as Session,
            shell_ui::{
                search_keyboard::{self, Field, Message as KeyMessage},
                tenfoot::Message as TenFoot,
            },
            types::ViewState,
        },
    };

    fn key_message(message: &DomainMessage) -> Option<&KeyMessage> {
        match message {
            DomainMessage::Ui(UiMessage::Shell(UiShellMessage::TenFoot(
                TenFoot::SearchKeyboard(message),
            ))) => Some(message),
            DomainMessage::Ui(UiMessage::SearchSession(Session::Forward {
                message,
                ..
            })) => key_message(message),
            DomainMessage::ContentScoped { message, .. } => {
                key_message(message)
            }
            _ => None,
        }
    }
    async fn press(frame: &mut Frame, key: Named) {
        let mut count = 0;
        for event in iced_test::simulator::tap_key(Key::Named(key), None) {
            let (_, messages) =
                frame.raw_event(&event, mouse::Cursor::Unavailable);
            for message in messages {
                let matched = match key {
                    Named::Enter => matches!(key_message(&message),
                        Some(KeyMessage::Activate(binding)) if binding.field == Field::Query),
                    Named::Escape => matches!(
                        &message,
                        DomainMessage::Ui(UiMessage::SearchSession(
                            Session::Back
                        ))
                    ),
                    _ => matches!(key_message(&message),
                        Some(KeyMessage::Move(binding, _)) if binding.field == Field::Query),
                };
                count += usize::from(matched);
                let task = frame.output(message);
                frame.drain(task).await;
            }
        }
        assert_eq!(count, 1, "one action for {key:?}");
    }

    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view = ViewState::Channels;
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::Channels],
    );
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    state.domains.search.state.query = "Retained unsent intention".into();
    state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(1.5);
    let mut frame = Frame::new(Box::new(state)).await;
    let session = frame.state.domains.ui.state.search_sessions.active;
    let generation = frame.state.domains.search.state.generation;
    let query = frame.state.domains.search.state.query.clone();

    frame
        .click_input_control(Id::from(search_keyboard::TOGGLE_ID))
        .await;
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    let rows = TenFootKeyboardState::rows();
    let last = rows.len() - 1;
    let column = rows[last]
        .iter()
        .position(|key| *key == TenFootKeyboardKey::Done)
        .unwrap();
    let id = search::keyboard::key_id(last, column);
    let initial = frame.measurement();
    let done = initial.nodes.iter().find(|node| node.id == id).unwrap();
    let region = done
        .regions
        .iter()
        .find(|region| {
            region.id.as_ref()
                == Some(&Id::from("tenfoot-search-keyboard-scroll"))
        })
        .expect("compact scroll region");
    assert!(done.bounds.height <= region.bounds.height);
    assert!(
        clipped_bounds(
            done.bounds,
            &done.regions,
            Rectangle::with_size(frame.size)
        )
        .is_none(),
        "Done must actually start offscreen"
    );
    for _ in 0..rows.len() {
        if frame
            .state
            .domains
            .search
            .state
            .tenfoot_keyboard
            .focus()
            .row
            == last
        {
            break;
        }
        press(&mut frame, Named::ArrowDown).await;
    }
    assert_eq!(
        frame
            .state
            .domains
            .search
            .state
            .tenfoot_keyboard
            .focus()
            .row,
        last
    );
    for _ in 0..rows[last].len() {
        if frame
            .state
            .domains
            .search
            .state
            .tenfoot_keyboard
            .focus()
            .column
            == column
        {
            break;
        }
        press(&mut frame, Named::ArrowRight).await;
    }
    assert_eq!(
        frame
            .state
            .domains
            .search
            .state
            .tenfoot_keyboard
            .focused_key(),
        Some(TenFootKeyboardKey::Done)
    );
    frame.assert_native_action_visible(&id);
    press(&mut frame, Named::Enter).await;
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert_eq!(
        frame.state.domains.search.state.presentation,
        SearchPresentation::Overlay
    );
    assert_eq!(frame.state.domains.search.state.generation, generation);
    assert_eq!(frame.state.domains.search.state.query, query);
    assert_eq!(frame.state.domains.ui.state.search_sessions.active, session);
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|node| node.id == Field::Query.id() && node.focused)
    );
    frame.assert_focused_input_visible();

    assert_eq!(frame.requested_focus, None);
    press(&mut frame, Named::Escape).await;
    assert_eq!(
        frame.requested_focus,
        frame.state.windows.get(WindowKind::Main)
    );
    assert_eq!(
        frame.state.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Channels
    ));
    assert_eq!(frame.state.domains.search.state.query, query);
    assert_eq!(frame.state.domains.ui.state.search_sessions.active, session);
}

#[tokio::test]
async fn d6_couch_return_uses_native_query_submit_and_deliberate_virtual_key_ownership()
 {
    use crate::domains::ui::{
        messages::UiMessage, search_sessions,
        shell_ui::search_keyboard as keyboard, types::ViewState,
    };
    fn wrapped_submit(command: &DomainMessage, session: uuid::Uuid) -> bool {
        fn submit(command: &DomainMessage) -> bool {
            match command {
                DomainMessage::ContentScoped { message, .. } => submit(message),
                DomainMessage::Ui(UiMessage::Shell(
                    UiShellMessage::TenFoot(Message::SearchKeyboard(
                        keyboard::Message::Submit(_),
                    )),
                )) => true,
                _ => false,
            }
        }
        match command {
            DomainMessage::ContentScoped { message, .. } => {
                wrapped_submit(message, session)
            }
            DomainMessage::Ui(UiMessage::SearchSession(
                search_sessions::Message::Forward { id, message },
            )) => *id == session && submit(message),
            _ => false,
        }
    }
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view = ViewState::UserSettings;
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.query.clear();
    let mut frame = Frame::new(Box::new(state)).await;
    frame.drop_native_lookup = true;
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    frame.state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(1.0);
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    frame.controller(SpatialAction::Activate).await;
    frame.hardware_text("Back to the Future").await;
    frame.assert_focused_input_visible();
    let session = frame.state.domains.ui.state.search_sessions.active;
    // The same native editor is reused in both destinations. A late
    // submission for the other destination never borrows the current visit.
    let lookup = || DomainMessage::Search(SearchMessage::ExecuteSearch);
    let build = || DomainMessage::Search(SearchMessage::Discover);
    assert!(matches!(
        keyboard::bind_native_message(&frame.state, build()),
        DomainMessage::NoOp
    ));
    frame.state.domains.ui.state.search_sessions.workspace =
        search_sessions::Workspace::Builder;
    assert!(matches!(
        keyboard::bind_native_message(&frame.state, lookup()),
        DomainMessage::NoOp
    ));
    assert!(wrapped_submit(
        &keyboard::bind_native_message(
            &frame.state,
            search_sessions::bind(session, build())
        ),
        session
    ));
    frame.state.domains.ui.state.search_sessions.workspace =
        search_sessions::Workspace::Search;
    let foreign_session = uuid::Uuid::new_v4();
    let foreign = keyboard::bind_native_message(
        &frame.state,
        search_sessions::bind(
            foreign_session,
            DomainMessage::Search(SearchMessage::ExecuteSearch),
        ),
    );
    assert!(
        wrapped_submit(&foreign, foreign_session),
        "mapping must retain the exact session wrapper around guarded Submit"
    );
    let generation = frame.state.domains.search.state.generation;
    let task = frame.output(foreign);
    frame.drain(task).await;
    assert_eq!(frame.state.domains.ui.state.search_sessions.active, session);
    assert_eq!(frame.state.domains.search.state.generation, generation);
    assert!(
        frame.state.domains.search.state.tenfoot_keyboard.is_open(),
        "a foreign session wrapper cannot submit this current query"
    );
    let retired_editor = keyboard::message(keyboard::Message::NativeEditor(
        keyboard::token(&frame.state).unwrap(),
    ));
    let generation = frame.state.domains.search.state.generation;
    let (captured, messages) = frame.raw_enter();
    assert!(captured);
    assert!(
        messages
            .iter()
            .any(|message| wrapped_submit(message, session)),
        "the actual native Search view must deliver session-wrapped guarded Submit"
    );
    let retired_submit = messages.clone();
    for message in messages {
        let task = frame.output(message);
        frame.drain(task).await;
    }
    assert_eq!(frame.state.domains.search.state.query, "Back to the Future");
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert_eq!(
        frame.state.domains.search.state.generation,
        generation.wrapping_add(1)
    );
    assert!(frame.state.domains.search.state.is_searching);

    frame.controller(SpatialAction::Activate).await;
    frame.operate(Box::new(operation::text_input::move_cursor_to::<()>(
        keyboard::Field::Query.id(),
        4,
    )));
    frame.hardware_text("-").await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    assert!(keyboard::keys_focused(&frame.state));
    let before = frame.state.domains.search.state.query.clone();
    let generation = frame.state.domains.search.state.generation;
    for message in retired_submit {
        let task = frame.output(message);
        frame.drain(task).await;
    }
    drop(frame.output(retired_editor));
    assert_eq!(frame.state.domains.search.state.query, before);
    assert_eq!(frame.state.domains.search.state.generation, generation);
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(
        keyboard::keys_focused(&frame.state),
        "retired editor callback cannot take current key ownership"
    );
    for event in iced_test::simulator::tap_key(Key::Named(Named::Enter), None) {
        frame.raw_input(event, mouse::Cursor::Unavailable).await;
    }
    assert_eq!(
        frame.state.domains.search.state.query,
        "Back-b to the Future"
    );
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    frame.hardware_text("!").await;
    assert_eq!(
        frame.state.domains.search.state.query, "Back-b! to the Future",
        "native editing retains its caret after a deliberate virtual key"
    );
    assert!(!keyboard::keys_focused(&frame.state));
    let mut repeat = iced_test::simulator::press_key(Named::Enter, None);
    if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
        repeat, ..
    }) = &mut repeat
    {
        *repeat = true;
    }
    let (_, messages) = frame.raw_event(&repeat, mouse::Cursor::Unavailable);
    assert!(
        messages.is_empty(),
        "Return repeat must not submit or activate a key"
    );
    for event in iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
    {
        frame.raw_input(event, mouse::Cursor::Unavailable).await;
    }
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(frame.state.domains.search.state.presentation.is_open());
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert!(
        frame.state.domains.ui.state.navigation.depth() == 2
            && matches!(
                crate::domains::ui::shell_ui::navigation::below_view(
                    &frame.state
                ),
                Some(ViewState::Library)
            )
    );

    // A native caret also submits normally after the OSK has closed.
    let generation = frame.state.domains.search.state.generation;
    let (_, messages) = frame.raw_enter();
    for message in messages {
        let task = frame.output(message);
        frame.drain(task).await;
    }
    assert_eq!(
        frame.state.domains.search.state.generation,
        generation.wrapping_add(1)
    );
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
}

#[tokio::test]
async fn d6_couch_search_hardware_text_keeps_native_editor_and_remote_key_ownership()
 {
    use crate::domains::ui::{
        shell_ui::search_keyboard as keyboard, types::ViewState,
    };
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view = ViewState::UserSettings;
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.query.clear();
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(1440.0, 900.0);
    frame.controller(SpatialAction::Activate).await;
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    let remote_key = frame.state.domains.search.state.tenfoot_keyboard.focus();
    let query = "Lighthearted adventure movies where friends work together";
    frame.hardware_text(query).await;
    assert_eq!(frame.state.domains.search.state.query, query);
    assert_eq!(
        frame.state.domains.search.state.tenfoot_keyboard.focus(),
        remote_key
    );
    let input = keyboard::Field::Query.id();
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|node| node.id == input && node.focused)
    );

    frame.operate(Box::new(operation::text_input::move_cursor_to::<()>(
        input, 6,
    )));
    frame.hardware_text("-").await;
    let mut expected = query.to_owned();
    expected.insert(6, '-');
    assert_eq!(
        frame.state.domains.search.state.query, expected,
        "layout must retain an in-place native caret"
    );
    let mut space =
        iced_test::simulator::press_key(Named::Space, Some(" ".into()));
    if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
        repeat, ..
    }) = &mut space
    {
        *repeat = true;
    }
    frame.raw_input(space, mouse::Cursor::Unavailable).await;
    expected.insert(7, ' ');
    assert_eq!(
        frame.state.domains.search.state.query, expected,
        "hardware Space repeat edits text rather than activating A"
    );

    frame.controller(SpatialAction::Activate).await;
    expected.insert(8, 'a');
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    frame.controller(SpatialAction::Activate).await;
    expected.insert(9, 'b');
    assert_eq!(
        frame.state.domains.search.state.query, expected,
        "D-pad and OK still edit through the selected virtual key"
    );
    frame.controller(SpatialAction::Back).await;
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(frame.state.domains.search.state.presentation.is_open());
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert!(
        frame.state.domains.ui.state.navigation.depth() == 2
            && matches!(
                crate::domains::ui::shell_ui::navigation::below_view(
                    &frame.state
                ),
                Some(ViewState::Library)
            )
    );
}

#[tokio::test]
async fn d6_couch_search_pointer_close_targets_current_editor_and_retains_exact_caller()
 {
    use crate::domains::ui::{
        shell_ui::search_keyboard as keyboard, types::ViewState,
    };
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view = ViewState::UserSettings;
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.query = "Retained unsent intention".into();
    let session = state.domains.ui.state.search_sessions.active;
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(1440.0, 900.0);
    frame.controller(SpatialAction::Activate).await;
    let retired_close = keyboard::close_message(&frame.state);
    frame
        .click_input_control(Id::from(keyboard::TOGGLE_ID))
        .await;
    assert!(
        !frame.state.domains.search.state.tenfoot_keyboard.is_open(),
        "the visible Hide keyboard button must receive its pointer action"
    );
    frame.controller(SpatialAction::Activate).await;
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    let task = frame.output(retired_close);
    frame.drain(task).await;
    assert!(
        frame.state.domains.search.state.tenfoot_keyboard.is_open(),
        "a queued close from a retired visit cannot dismiss the reopened editor"
    );
    frame.click_input_control(keyboard::Field::Query.id()).await;
    assert!(
        !frame.state.domains.search.state.tenfoot_keyboard.is_open(),
        "clicking the bound editor closes OSK and delivers the native caret event"
    );
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|node| node.id == keyboard::Field::Query.id() && node.focused)
    );
    assert_eq!(
        frame.state.domains.search.state.query,
        "Retained unsent intention"
    );
    assert_eq!(frame.state.domains.ui.state.search_sessions.active, session);
    assert!(frame.state.domains.search.state.presentation.is_open());
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert!(
        frame.state.domains.ui.state.navigation.depth() == 2
            && matches!(
                crate::domains::ui::shell_ui::navigation::below_view(
                    &frame.state
                ),
                Some(ViewState::Library)
            )
    );
}

#[tokio::test]
async fn completion_gamepad_root_uses_measured_keyboard_and_rejects_retired_window_epoch()
 {
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::UserSettings;
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.query = "Retained unsent intention".into();
    let mut frame = Frame::new(Box::new(state)).await;
    frame.controller(SpatialAction::Activate).await;
    assert!(
        frame.state.domains.search.state.tenfoot_keyboard.is_open(),
        "current native query field opens its existing keyboard"
    );
    let before = frame.state.domains.search.state.query.clone();
    frame.controller(SpatialAction::Activate).await;
    assert_eq!(
        frame.state.domains.search.state.query.chars().count(),
        before.chars().count() + 1,
        "native current-key action edits the actual retained canonical query"
    );
    for _ in 0..4 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
    }
    for _ in 0..4 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Right))
            .await;
    }
    let focus = frame.state.domains.search.state.tenfoot_keyboard.focus();
    let id = crate::domains::ui::views::tenfoot::search::keyboard::key_id(
        focus.row,
        focus.column,
    );
    let measured = frame.measurement();
    let target = measured.nodes.iter().find(|n| n.id == id).unwrap();
    let clipped = clipped_bounds(
        target.bounds,
        &target.regions,
        Rectangle::with_size(frame.size),
    )
    .expect("measured keyboard key visible");
    // Pinned Iced rounds rendered scroll translation to whole logical pixels.
    // Allow half a pixel plus floating-point slack; real clipping still fails.
    assert!(
        (clipped.height - target.bounds.height).abs() <= 0.51,
        "selected key {:?}, clipped {:?}, scroll viewports {:?}",
        target.bounds,
        clipped,
        target
            .regions
            .iter()
            .map(|region| (region.bounds, region.translation))
            .collect::<Vec<_>>()
    );
    let retired = tenfoot::controller_binding(&frame.state).unwrap();
    drop(crate::update::update(
        &mut frame.state,
        DomainMessage::WindowFocusObserved {
            window: retired.window,
            focused: false,
        },
    ));
    assert!(tenfoot::controller_binding(&frame.state).is_none());
    drop(crate::update::update(
        &mut frame.state,
        DomainMessage::WindowFocusObserved {
            window: iced::window::Id::unique(),
            focused: true,
        },
    ));
    assert!(
        tenfoot::controller_binding(&frame.state).is_none(),
        "an unregistered window cannot become the controller recipient"
    );
    drop(crate::update::update(
        &mut frame.state,
        DomainMessage::WindowFocusObserved {
            window: retired.window,
            focused: true,
        },
    ));
    assert_ne!(
        retired.epoch,
        tenfoot::controller_binding(&frame.state).unwrap().epoch
    );
    let current_query = frame.state.domains.search.state.query.clone();
    let stale = tenfoot::update(
        &mut frame.state,
        Message::GamepadInput {
            window: retired.window,
            generation: retired.generation,
            epoch: retired.epoch,
            action: SpatialAction::Activate,
            repeat: false,
        },
    )
    .task;
    frame.drain(stale).await;
    assert_eq!(frame.state.domains.search.state.query, current_query);
    assert!(frame.state.domains.search.state.tenfoot_keyboard.is_open());
    frame.controller(SpatialAction::Back).await;
    assert!(!frame.state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(
        frame.state.domains.search.state.presentation.is_open(),
        "Back closes the keyboard before its Search parent"
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        crate::domains::ui::types::ViewState::UserSettings
    ));
}

#[tokio::test]
async fn completion_measured_access_and_settings_reveal_scaled_controls_with_wrapped_content()
 {
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::UserSettings;
    let mut frame = Frame::new(Box::new(state)).await;
    // Exercise the cached-interface boundary: the last rendered highlight
    // can precede the reducer's next selected control. Normal immediately
    // returned Winit actions rebuild their interfaces before operating.
    frame.cached_settings_focus = Some(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .focus
            .clone(),
    );
    for _ in 0..50 {
        let task = settings::input(
            &mut frame.state,
            SpatialAction::Move(SpatialDirection::Down),
        )
        .task;
        frame.drain(task).await;
        let selected = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .focus
            .focused()
            .unwrap()
            .clone();
        frame.assert_control_visible(&input_focus::reveal_id(&selected));
        if frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .focus
            .focused()
            .is_some_and(|k| k.entity == "back")
        {
            break;
        }
    }
    let key = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .focused()
        .unwrap()
        .clone();
    assert_eq!(key.entity, "back");
    let shell = frame.measurement();
    let target = shell.containers.get(&input_focus::reveal_id(&key)).unwrap();
    let settings = &frame.state.domains.ui.state.tenfoot_shell.settings;
    let viewport = target
        .regions
        .iter()
        .find(|region| region.id.as_ref() == Some(&settings.scrollable_id))
        .expect("Back is inside the Settings viewport");
    let sidebar = sidebar_width(&frame.state);
    assert!(
        sidebar > 0.0 && (viewport.bounds.x - sidebar).abs() < 1.0,
        "Settings starts at the right edge of the sidebar"
    );
    assert!(settings.scroll_y > 0.0);
    frame.assert_control_visible(&input_focus::reveal_id(&key));
    frame.settle_back_to_top();
    frame.assert_control_visible(&Id::from("tenfoot-header:BackToTop"));
    let task = tenfoot::update(&mut frame.state, Message::BackToTop).task;
    frame.drain(task).await;
    frame.layout_tick().await;
    let settings = &frame.state.domains.ui.state.tenfoot_shell.settings;
    assert_eq!(settings.scroll_y, 0.0);
    let first = settings.focus.focused().unwrap();
    assert_eq!(first.entity, "scale-smaller");
    let id = input_focus::reveal_id(first);
    frame.assert_control_visible(&id);

    frame.state.is_authenticated = false;
    frame.state.domains.auth.state.is_authenticated = false;
    frame.state.domains.auth.state.auth_flow = ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin {
        username: "Unsubmitted name".into(),
        password: ferrex_player_auth::security::SecureCredential::new("retained test draft".into()),
        show_password: false, remember_device: false,
        error: Some("A long current server error that wraps across the scaled form. ".repeat(30)), loading: false,
    };
    input_focus::synchronize(&mut frame.state);
    let task = access::update(
        &mut frame.state,
        access::Message::OpenKeyboard(access::Field::Username),
    )
    .task;
    frame.drain(task).await;
    for _ in 0..4 {
        let task = access::update(
            &mut frame.state,
            access::Message::Input(SpatialAction::Move(SpatialDirection::Down)),
        )
        .task;
        frame.drain(task).await;
    }
    for _ in 0..5 {
        let task = access::update(
            &mut frame.state,
            access::Message::Input(SpatialAction::Move(
                SpatialDirection::Right,
            )),
        )
        .task;
        frame.drain(task).await;
    }
    let key = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_shell
        .access
        .focus
        .focused()
        .unwrap()
        .clone();
    assert_eq!(key.entity, "Done");
    frame.assert_control_visible(&input_focus::reveal_id(&key));
    assert!(frame.state.domains.ui.state.tenfoot_shell.access.scroll_y > 0.0);
}

#[tokio::test]
async fn d6_couch_access_keyboard_keeps_edited_field_visible_through_keys_and_first_back()
 {
    use crate::domains::auth::{
        security::secure_credential::SecureCredential,
        types::AuthenticationFlow,
    };
    for field in [access::Field::Server, access::Field::Username] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.domains.ui.state.view =
            crate::domains::ui::types::ViewState::UserSettings;
        if field == access::Field::Username {
            state.is_authenticated = false;
            state.domains.auth.state.is_authenticated = false;
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::PreAuthLogin {
                    username: String::new(),
                    password: SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device: false,
                    error: None,
                    loading: false,
                };
        }
        let endpoint = state.server_url.clone();
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1440.0, 900.0);
        frame.state.window_size = frame.size;
        frame.state.domains.settings.preferences.user_scale =
            ferrex_core::player_prelude::UserScale::Custom(1.0);
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        if field == access::Field::Server {
            let task =
                access::update(&mut frame.state, access::Message::OpenServer)
                    .task;
            frame.drain(task).await;
        }
        access::synchronize(&mut frame.state);
        input_focus::synchronize(&mut frame.state);
        tenfoot::synchronize_controller(&mut frame.state);
        let field_focus = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused()
            .unwrap()
            .clone();
        frame.layout_tick().await;
        frame.controller(SpatialAction::Activate).await;
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_shell.access.keyboard,
            Some(field)
        );
        let editor = input_focus::reveal_id(&field_focus);
        frame.assert_control_visible(&editor);
        // Reproduce the real short Sign in crop after an earlier, taller form
        // measurement. Visibility must be repaired by the actual new layout,
        // not only by the opening task (our operate helper relayouts eagerly).
        frame.size = Size::new(480.0, 270.0);
        frame.state.window_size = frame.size;
        frame.operate(Box::new(operation::scrollable::scroll_to::<()>(
            frame
                .state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .scrollable_id
                .clone(),
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 }.into(),
        )));
        if field == access::Field::Username {
            let measured = frame.measurement();
            let target = measured
                .nodes
                .iter()
                .find(|node| node.focused && measured.inputs.contains(&node.id))
                .unwrap();
            let clipped = clipped_bounds(
                target.bounds,
                &target.regions,
                Rectangle::with_size(frame.size),
            )
            .unwrap();
            assert!(
                clipped.height < target.bounds.height,
                "fixture must expose the same cropped actual Sign in field"
            );
        }
        frame.layout_tick().await;
        frame.assert_focused_input_visible();
        let before =
            format!("{:?}", frame.state.domains.ui.state.tenfoot_shell.access);
        let (_, messages) = frame.raw_enter();
        for message in messages {
            let task = frame.output(message);
            frame.drain(task).await;
        }
        assert_eq!(
            format!("{:?}", frame.state.domains.ui.state.tenfoot_shell.access),
            before,
            "native Access Return must not append the selected OSK key or submit auth"
        );
        frame.hardware_text("u").await;
        frame.layout_tick().await;
        frame.assert_focused_input_visible();
        frame
            .controller(SpatialAction::Move(SpatialDirection::Right))
            .await;
        for event in
            iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
        {
            frame.raw_input(event, mouse::Cursor::Unavailable).await;
        }
        frame.assert_focused_input_visible();
        if field == access::Field::Username {
            assert!(matches!(&frame.state.domains.auth.state.auth_flow,
                AuthenticationFlow::PreAuthLogin { username, .. } if username == "u2"));
            let old_visit = access::keyboard_visit(&frame.state).unwrap();
            frame.scroll_access_pointer_target(
                crate::common::focus::ids::auth_pre_auth_password(),
            );
            frame
                .click_input_control(
                    crate::common::focus::ids::auth_pre_auth_password(),
                )
                .await;
            frame.layout_tick().await;
            frame.assert_focused_input_visible();
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.access.keyboard,
                Some(access::Field::Credential)
            );
            let generation = frame.state.focus.input_generation();
            drop(
                access::update(
                    &mut frame.state,
                    access::Message::EditorLayoutReady {
                        field,
                        visit: old_visit,
                        generation,
                    },
                )
                .task,
            );
            // The native input captures this press. The keyboard must follow
            // its real focus before any hardware edit can repair the binding.
            frame.scroll_access_pointer_target(
                crate::common::focus::ids::auth_pre_auth_username(),
            );
            frame
                .click_input_control(
                    crate::common::focus::ids::auth_pre_auth_username(),
                )
                .await;
            frame.layout_tick().await;
            frame.assert_focused_input_visible();
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.access.keyboard,
                Some(access::Field::Username)
            );
            let measured = frame.measurement();
            let q = input_focus::reveal_id(
                &crate::common::focus::SemanticFocusKey::new(
                    "keyboard-row:1",
                    "q",
                    "key",
                ),
            );
            let key = measured.containers.get(&q).unwrap();
            let position = clipped_bounds(
                key.bounds,
                &key.regions,
                Rectangle::with_size(frame.size),
            )
            .expect("current virtual q is visible")
            .center();
            for event in iced_test::simulator::click() {
                frame
                    .raw_input(event, mouse::Cursor::Available(position))
                    .await;
            }
            assert!(matches!(&frame.state.domains.auth.state.auth_flow,
                AuthenticationFlow::PreAuthLogin { username, password, .. }
                    if username.ends_with('q') && username.len() == 3
                        && password.is_empty()));
            // Pointer keys can release native caret focus. Deliberately return
            // to the editor before continuing the existing caret/resize checks.
            frame
                .click_input_control(
                    crate::common::focus::ids::auth_pre_auth_username(),
                )
                .await;
            frame.layout_tick().await;
            frame.assert_focused_input_visible();
        }
        for _ in 0..4 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
        for _ in 0..4 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Right))
                .await;
        }
        let key = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused()
            .unwrap()
            .clone();
        assert_eq!(key.entity, "Done");
        frame.assert_control_visible(&input_focus::reveal_id(&key));
        frame.assert_control_visible(&editor);
        for (size, scale) in [
            (Size::new(1440.0, 900.0), 1.5),
            (Size::new(480.0, 270.0), 1.0),
        ] {
            frame.size = size;
            frame.state.window_size = size;
            frame.state.domains.settings.preferences.user_scale =
                ferrex_core::player_prelude::UserScale::Custom(scale);
            frame.state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            frame.layout_tick().await;
            frame.assert_focused_input_visible();
            frame.assert_control_visible(&input_focus::reveal_id(&key));
        }
        for event in
            iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
        {
            frame.raw_input(event, mouse::Cursor::Unavailable).await;
        }
        assert!(
            frame
                .state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .keyboard
                .is_none()
        );
        frame.assert_control_visible(&editor);
        assert_eq!(
            frame
                .state
                .domains
                .ui
                .state
                .tenfoot_shell
                .access
                .focus
                .focused(),
            Some(&field_focus)
        );
        assert_eq!(frame.state.server_url, endpoint);
        assert!(
            frame.endpoint.is_none(),
            "editing and first Back must never Connect or Sign in"
        );
        if field == access::Field::Server {
            assert!(access::server_editing(&frame.state));
        } else {
            assert!(
                matches!(&frame.state.domains.auth.state.auth_flow, AuthenticationFlow::PreAuthLogin { username, password, .. } if username == "u2q" && password.is_empty())
            );
        }
    }
}

#[tokio::test]
async fn completion_native_server_editor_uses_current_field_keyboard_and_typed_endpoint_intent()
 {
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::UserSettings;
    let original_endpoint = state.server_url.clone();
    let mut frame = Frame::new(Box::new(state)).await;
    let task =
        access::update(&mut frame.state, access::Message::OpenServer).task;
    frame.drain(task).await;
    assert!(access::server_editing(&frame.state));
    let old_visit = access::server_visit(&frame.state).unwrap();
    let task = access::update(
        &mut frame.state,
        access::Message::ServerTyped {
            visit: old_visit,
            value: "http://127.0.0.1:3031".into(),
        },
    )
    .task;
    frame.drain(task).await;
    frame.controller(SpatialAction::Activate).await;
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_shell.access.keyboard,
        Some(access::Field::Server)
    );
    frame.controller(SpatialAction::Activate).await;
    frame.controller(SpatialAction::Back).await;
    assert!(access::server_editing(&frame.state));
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    frame.controller(SpatialAction::Activate).await;
    assert_eq!(
        frame.endpoint.as_deref(),
        Some("http://127.0.0.1:30311"),
        "actual native keyboard edits one current server draft and Connect emits its typed endpoint selection"
    );
    assert_eq!(
        frame.state.server_url, original_endpoint,
        "only the app endpoint factory may replace services"
    );
    frame.endpoint = None;
    let task =
        access::update(&mut frame.state, access::Message::CloseServer).task;
    frame.drain(task).await;
    let task =
        access::update(&mut frame.state, access::Message::OpenServer).task;
    frame.drain(task).await;
    assert_ne!(access::server_visit(&frame.state), Some(old_visit));
    let task = access::update(
        &mut frame.state,
        access::Message::ServerTyped {
            visit: old_visit,
            value: "http://retired.invalid".into(),
        },
    )
    .task;
    frame.drain(task).await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    frame.controller(SpatialAction::Activate).await;
    // The retired callback left the reopened draft on the current address:
    // Connect makes no choice, so the picker is cancelled (D6).
    assert_eq!(
        frame.endpoint, None,
        "retired editor callback cannot replace a reopened draft"
    );
    assert!(!access::server_editing(&frame.state));
    assert!(!frame.state.connection.picker_open());
}

#[tokio::test]
#[ignore = "requires fresh isolated XDG paths and refused loopback endpoint9"]
async fn completion_unavailable_server_retry_keeps_unknown_status_and_current_endpoint_fences()
 {
    use crate::common::focus::SemanticFocusKey;
    use crate::state::InterfaceMode;
    use ferrex_presentation::connection_lifecycle::{
        ConnectionState, OutageCause,
    };

    let root = std::env::var("FERREX_ENDPOINT_TEST_ROOT")
        .expect("fresh isolated root");
    for key in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ] {
        assert!(
            std::path::Path::new(&std::env::var(key).unwrap())
                .starts_with(&root)
        );
    }
    let address: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
    assert!(
        std::net::TcpStream::connect_timeout(
            &address,
            std::time::Duration::from_millis(200)
        )
        .is_err(),
        "refused loopback only; no running service may be used"
    );
    // Reuse the retained native Frame with the ordinary State/service factory.
    // The lifecycle runs on the ordinary executors (D6): the isolated profile
    // stores no session, and its probe of the refused address, the only
    // reachability check, is the one request; no registration/login/media
    // write.
    let mut frame = Frame::new(Box::new(State::new_with_interface_mode(
        "http://127.0.0.1:9".into(),
        InterfaceMode::TenFoot,
    )))
    .await;
    let task = crate::connection::start(&mut frame.state);
    frame.drain(task).await;
    let unavailable = |state: &State| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::Unavailable {
                authority: None,
                cause: OutageCause::Unreachable,
                ..
            })
        )
    };
    assert!(unavailable(&frame.state));
    assert!(
        !frame.state.is_authenticated
            && frame.state.domains.auth.state.user_permissions.is_none()
    );
    let epoch = frame.state.connection.epoch();
    access::synchronize(&mut frame.state);
    let retry = SemanticFocusKey::new(
        "access-actions",
        "retry-server-status",
        "activate",
    );
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused(),
        Some(&retry)
    );
    frame.assert_control_visible(&input_focus::reveal_id(&retry));
    frame.controller(SpatialAction::Activate).await;
    assert!(
        unavailable(&frame.state),
        "Retry probes the refused address again, never fabricating setup"
    );
    assert_eq!(frame.state.server_url, "http://127.0.0.1:9");
    assert_eq!(frame.state.connection.epoch(), epoch);

    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    let opener = SemanticFocusKey::new("access-actions", "server", "activate");
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused(),
        Some(&opener)
    );
    frame.controller(SpatialAction::Activate).await;
    assert!(access::server_editing(&frame.state));
    let visit = access::server_visit(&frame.state).unwrap();
    let task = access::update(
        &mut frame.state,
        access::Message::ServerTyped {
            visit,
            value: "http://127.0.0.1:10".into(),
        },
    )
    .task;
    frame.drain(task).await;
    frame.controller(SpatialAction::Back).await;
    assert!(!access::server_editing(&frame.state));
    assert_eq!(frame.state.server_url, "http://127.0.0.1:9");
    assert_eq!(frame.state.connection.epoch(), epoch);
    assert!(unavailable(&frame.state));
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .tenfoot_shell
            .access
            .focus
            .focused(),
        Some(&opener),
        "Cancel restores the still-valid Change server opener rather than the first Retry action"
    );
    frame.assert_control_visible(&input_focus::reveal_id(&opener));
}

#[tokio::test]
async fn home_portrait_x_flips_in_place_and_back_retains_exact_caller() {
    use crate::common::controller_input::{
        ControllerButton, ControllerEvent, ControllerInputMapper,
    };
    use crate::domains::ui::{
        home_rows::runtime::layout as home_layout,
        menu::MenuButton,
        views::tenfoot::{
            components::poster_reveal,
            home::{self, LayoutFocusId, TenFootFocusId},
        },
    };
    let mut state = home_layout::tests::fixture().await;
    home_layout::tests::mutate_projection(&mut state, |wire| {
        wire.rows[0].collection_id = None;
        let item = wire.rows[0].items[2].clone();
        wire.rows[0].items = vec![item.clone(), item];
    });
    let mut frame = Frame::new(Box::new(state)).await;
    // This case proves the complete portrait and native action fit. The shared
    // Frame default is an intentionally short, scaled viewport for form tests.
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    frame.state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(1.0);
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    frame.state.domains.ui.state.scaled_layout =
        crate::infra::constants::layout::calculations::ScaledLayout::new(
            1.0,
            crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
        );
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let caller = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    assert!(
        matches!(&caller, TenFootFocusId::Layout(LayoutFocusId::Item { occurrence, menu: false, .. }) if occurrence.ordinal == 1)
    );
    let offset = frame.state.domains.ui.state.tenfoot_home.scroll_y;
    frame.assert_native_action_visible(&Id::from(home::focus_name(&caller)));
    assert!(
        !frame
            .text_bounds()
            .0
            .iter()
            .any(|(text, _)| text == "Title actions" || text == "Details")
    );
    let x = ControllerInputMapper::new()
        .handle_event(ControllerEvent::ButtonPressed(ControllerButton::West));
    frame.controller(x).await;
    let poster = frame
        .state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("X flips the focused qualified occurrence");
    for button in MenuButton::TENFOOT_ACTIONS {
        frame.layout_tick().await;
        frame
            .assert_control_visible(&poster_reveal::reveal_id(&poster, button));
        if button != MenuButton::Connections {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
    }
    frame.controller(SpatialAction::Back).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert!(frame.state.domains.ui.state.poster_menu_open.is_none());
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&caller)
    );
    assert_eq!(frame.state.domains.ui.state.tenfoot_home.scroll_y, offset);
    frame.assert_native_action_visible(&Id::from(home::focus_name(&caller)));

    // The same occurrence survives an extreme resize. A complete poster cannot
    // fit here; the real selected backface action must still fit in full.
    frame.size = Size::new(960.0, 540.0);
    frame.state.window_size = frame.size;
    frame.state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(3.0);
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
    frame.state.domains.ui.state.scaled_layout =
        crate::infra::constants::layout::calculations::ScaledLayout::new(
            3.0,
            crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
        );
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&caller)
    );
    frame.controller(x).await;
    let compact_poster = frame
        .state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .unwrap();
    assert_eq!(compact_poster, poster);
    for button in MenuButton::TENFOOT_ACTIONS {
        frame.layout_tick().await;
        frame.assert_control_visible(&poster_reveal::reveal_id(
            &compact_poster,
            button,
        ));
        if button != MenuButton::Connections {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
    }
    frame.controller(SpatialAction::Back).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert!(frame.state.domains.ui.state.poster_menu_open.is_none());
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&caller)
    );
}

#[tokio::test]
async fn d6_home_details_read_retains_secondary_during_native_redraw() {
    use crate::domains::ui::{
        home_rows::runtime::layout as home_layout,
        menu::{MenuButton, PosterMenuMessage},
        types::ViewState,
        views::tenfoot::home,
    };
    use ferrex_core::api::types::{
        discovery::{
            DiscoveryMediaType, DiscoveryPlaybackAction, DiscoveryPlaybackHint,
        },
        home::HomeRowKind,
    };
    let mut state = home_layout::tests::fixture().await;
    home_layout::tests::mutate_projection(&mut state, |wire| {
        let row = &mut wire.rows[0];
        row.kind = HomeRowKind::ContinueWatching;
        row.collection_id = None;
        row.items.truncate(2);
        for item in &mut row.items {
            item.playback = Some(DiscoveryPlaybackAction {
                target_media_id: uuid::Uuid::from_u128(7),
                target_media_type: DiscoveryMediaType::Movie,
                hint: DiscoveryPlaybackHint::Play,
            });
        }
    });
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(960.0, 540.0);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let secondary = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    assert!(
        matches!(&secondary, home::TenFootFocusId::Layout(home::LayoutFocusId::Item { occurrence, menu: true, .. }) if occurrence.ordinal == 1)
    );
    let offset = frame.state.domains.ui.state.tenfoot_home.scroll_y;
    frame.assert_native_action_visible(&Id::from(home::focus_name(&secondary)));
    frame.controller(SpatialAction::Menu).await;
    let poster = frame
        .state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .unwrap();
    // The real shared actor sets its pending read synchronously. Keep its
    // future queued while actual native redraw/measurement receipts run.
    let read = frame.output(DomainMessage::Ui(
        crate::domains::ui::messages::UiMessage::PosterMenu(
            PosterMenuMessage::ButtonClicked(poster, MenuButton::Details),
        ),
    ));
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .home_rows
            .actions
            .has_pending_read()
    );
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&secondary),
        "pending Details hydration must not reinterpret its actual secondary caller as primary"
    );
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.scroll_y, offset,
        "pending read must not reveal the primary action instead"
    );
    let id = Id::from(home::focus_name(&secondary));
    assert!(
        frame.measurement().nodes.iter().all(|node| node.id != id),
        "the reserved action must not accept another press during a read"
    );
    // This fixture deliberately closed its bounded HTTP server after initial
    // admission. A failed read must also leave the caller usable. The existing
    // actor's cold-success check and the packaged native gate cover navigation.
    frame.drain(read).await;
    assert!(frame.state.domains.ui.state.error_message.is_some());
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    // The library error dialog owns input until the user dismisses it.
    // Check the caller again after returning control to Home.
    frame.press("library-dismiss-error").await;
    assert!(frame.state.domains.ui.state.error_message.is_none());
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&secondary)
    );
    frame.assert_native_action_visible(&Id::from(home::focus_name(&secondary)));
    assert_eq!(frame.state.domains.ui.state.tenfoot_home.scroll_y, offset);
    assert!(frame.state.domains.player.state.current_media_id.is_none());
    // A genuinely removed secondary still falls back to the same occurrence's
    // valid primary through the existing resolver.
    home_layout::tests::mutate_projection(&mut frame.state, |wire| {
        for item in &mut wire.rows[0].items {
            item.playback = None;
        }
    });
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let home::TenFootFocusId::Layout(home::LayoutFocusId::Item {
        visit,
        occurrence,
        ..
    }) = secondary
    else {
        panic!("qualified duplicate occurrence");
    };
    let primary = home::TenFootFocusId::Layout(home::LayoutFocusId::Item {
        visit,
        occurrence,
        menu: false,
    });
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&primary)
    );
    frame.assert_native_action_visible(&Id::from(home::focus_name(&primary)));

    // The remaining title can still lead to other work without a Play target.
    frame.controller(SpatialAction::Menu).await;
    assert_eq!(home::menu_selection(&frame.state), MenuButton::Details);
    for _ in 0..2 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
    }
    assert_eq!(home::menu_selection(&frame.state), MenuButton::Connections);
    frame.controller(SpatialAction::Back).await;
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&primary)
    );
}

#[tokio::test]
async fn d6_home_native_rows_reveal_current_occurrence_after_resize_and_menu_return()
 {
    use crate::domains::ui::home_rows::runtime::layout as home_layout;
    use crate::domains::ui::menu::MenuButton;
    use crate::domains::ui::views::tenfoot::{
        components::{measure::LayoutWitness, poster_reveal},
        home::{self, LayoutFocusId, TenFootFocusId},
    };
    use ferrex_core::api::types::home::HomeRowKind;
    let mut state = home_layout::tests::fixture().await;
    home_layout::tests::mutate_projection(&mut state, |wire| {
        let row = &mut wire.rows[0];
        row.kind = HomeRowKind::ContinueWatching;
        row.collection_id = None;
        row.title = "Continue watching with a long row heading".into();
        let item = row.items[2].clone();
        row.items = (0..16).map(|_| item.clone()).collect();
    });
    let mut frame = Frame::new(Box::new(state)).await;
    // Normal layout first, then the actual extreme viewport on the same tree.
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    let original = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    frame.assert_native_action_visible(&Id::from(home::focus_name(&original)));
    let old_witness = LayoutWitness::capture(&frame.state).unwrap();
    frame.size = Size::new(960.0, 540.0);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
    frame.state.domains.ui.state.scaled_layout =
        crate::infra::constants::layout::calculations::ScaledLayout::new(
            3.0,
            crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
        );
    input_focus::synchronize(&mut frame.state);
    tenfoot::synchronize_controller(&mut frame.state);
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&original)
    );
    frame.assert_native_action_visible(&Id::from(home::focus_name(&original)));
    let offset = frame.state.domains.ui.state.tenfoot_home.scroll_y;
    assert!(
        offset > 0.0,
        "actual selected command is below the naturally wrapped heading/artwork"
    );
    let task =
        home::layout_ready(&mut frame.state, original.clone(), old_witness)
            .task;
    frame.drain(task).await;
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.scroll_y, offset,
        "stale pre-resize receipt must not change the actual scroll"
    );
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let next = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    match (&original, &next) {
        (
            TenFootFocusId::Layout(LayoutFocusId::Item {
                occurrence: before,
                ..
            }),
            TenFootFocusId::Layout(LayoutFocusId::Item {
                occurrence: after,
                ..
            }),
        ) => {
            assert_eq!(
                before.media_id, after.media_id,
                "duplicate media retains distinct occurrences"
            );
            assert_eq!(after.ordinal, before.ordinal + 1);
        }
        other => panic!("current ordinary Home occurrences: {other:?}"),
    }
    frame.assert_native_action_visible(&Id::from(home::focus_name(&next)));
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let secondary = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    frame.assert_native_action_visible(&Id::from(home::focus_name(&secondary)));
    frame.assert_action_intrinsic_height(
        &Id::from(home::focus_name(&secondary)),
        "Title actions",
    );
    frame.controller(SpatialAction::Menu).await;
    let poster = frame
        .state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("same qualified Home occurrence menu");
    for button in MenuButton::TENFOOT_ACTIONS {
        frame.layout_tick().await;
        frame
            .assert_control_visible(&poster_reveal::reveal_id(&poster, button));
        if button != MenuButton::Connections {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
    }
    frame.controller(SpatialAction::Back).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&secondary)
    );
    frame.assert_native_action_visible(&Id::from(home::focus_name(&secondary)));
    // Header/content return retains this exact occurrence and native offset.
    let task = tenfoot::update(&mut frame.state, Message::FocusHeader).task;
    frame.drain(task).await;
    let task = tenfoot::update(&mut frame.state, Message::FocusContent).task;
    frame.drain(task).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
        Some(&secondary)
    );
    frame.assert_native_action_visible(&Id::from(home::focus_name(&secondary)));
}

#[tokio::test]
async fn back_to_top_pointer_resets_the_channel_directory_and_its_focus() {
    use crate::domains::ui::{
        channels::{
            self,
            authoring::personal::{guide::Facts, model::*},
        },
        types::ViewState,
    };
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(channels::personal_root::synchronize(&mut state));
    let channels = &mut state.domains.ui.state.channels;
    channels.personal_io = None;
    channels.personal_runtime = None;
    let p = &mut channels.personal;
    p.reads = Default::default();
    p.capability_checked = true;
    p.presentation.route = Route::Directory;
    for n in 0..36 {
        let id = uuid::Uuid::new_v4();
        p.channels.push(ChannelRow {
            id,
            title: format!("Channel {n}"),
            personal: false,
            archived: false,
        });
        p.guide.facts.insert(id, Facts::new(1, 2));
    }
    let mut frame = Frame::new(state).await;
    frame.layout_tick().await;
    let directory = "tenfoot-channels-directory";
    let first = frame
        .measurement()
        .nodes
        .into_iter()
        .find(|node| {
            node.regions
                .iter()
                .any(|r| r.id == Some(Id::from(directory)))
        })
        .unwrap()
        .id;
    for _ in 0..12 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
    }
    assert!(frame.scrolled_in(directory) >= frame.size.height);
    frame.settle_back_to_top();
    let arrow = Id::from("tenfoot-header:BackToTop");
    let center = frame.measurement().containers[&arrow].bounds.center();
    for event in iced_test::simulator::click() {
        frame
            .raw_input(event, mouse::Cursor::Available(center))
            .await;
    }
    frame.layout_tick().await;
    tenfoot::synchronize(&mut frame.state);
    assert_eq!(frame.scrolled_in(directory), 0.0);
    frame.assert_focused(first);
    assert!(!frame.measurement().containers.contains_key(&arrow));
}

#[tokio::test]
async fn channels_guide_remote_find_and_archive_have_their_own_back_target() {
    use crate::domains::ui::{
        channels::{
            self,
            authoring::personal::{
                self,
                guide::{Action, Facts},
                model::*,
            },
        },
        types::ViewState,
    };
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(channels::personal_root::synchronize(&mut state));
    let ask = {
        let channels = &mut state.domains.ui.state.channels;
        channels.personal_io = None;
        channels.personal_runtime = None;
        let p = &mut channels.personal;
        p.reads = Default::default();
        p.capability_checked = true;
        p.presentation.route = Route::Directory;
        for title in ["Early shows", "Afternoon", "Evening films", "Late night"]
        {
            let id = uuid::Uuid::new_v4();
            p.channels.push(ChannelRow {
                id,
                title: title.into(),
                personal: false,
                archived: false,
            });
            p.guide.facts.insert(id, Facts::new(1, 2));
        }
        p.guide.facts.get_mut(&p.channels[2].id).unwrap().selected = true;
        p.presentation.focus = Some(FocusKey::NewChannel);
        p.guide.offer(&p.channels[0]).unwrap()
    };
    let mut frame = Frame::new(state).await;
    frame.size = Size::new(1440., 900.);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    let active = frame.state.domains.ui.state.channels.personal.channels[2].id;
    let first = personal::focus_id(&FocusKey::Channel(active));
    frame.assert_native_action_visible(&first);
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|node| node.id == first && node.focused)
    );
    let id = |action| personal::action_id(&personal::Message::Guide(action));
    frame.click_input_control(id(Action::Find)).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    frame.assert_native_action_visible(&Id::from("channel-guide-key:0:0"));
    frame.controller(SpatialAction::Activate).await;
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .finding
            .as_ref()
            .unwrap()
            .1,
        "a"
    );
    frame.controller(SpatialAction::Back).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .finding
            .is_none()
    );
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .query
            .is_empty()
    );
    frame.click_input_control(id(Action::Ask(ask))).await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    frame.assert_native_action_visible(&id(Action::Cancel));
    frame.controller(SpatialAction::Back).await;
    let channels = &frame.state.domains.ui.state.channels.personal;
    assert_eq!(channels.presentation.route, Route::Directory);
    assert!(
        channels.guide.confirm.is_none() && channels.guide.sending.is_none()
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Channels
    ));
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    frame
        .click_input_control(personal::focus_id(&FocusKey::NewChannel))
        .await;
    for _ in 0..2 {
        frame.layout_tick().await;
    }
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .creating
    );
    frame.controller(SpatialAction::Back).await;
    assert!(
        !frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .creating
    );
    assert!(frame.state.interface_mode.is_tenfoot());
}

#[tokio::test]
async fn channel_artwork_remote_keeps_crop_and_back_in_the_current_editor() {
    use crate::domains::ui::{
        artwork,
        channels::{self, authoring::personal::model::Route},
        types::ViewState,
    };
    load_party_capture_fonts();
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(channels::personal_root::synchronize(&mut state));
    let id = uuid::Uuid::new_v4();
    state.domains.ui.state.channels.personal.presentation.route =
        Route::Board(id);
    artwork::seed_channel_artwork(&mut state, id);
    let mut frame = Frame::new(state).await;
    let capture = |frame: &mut Frame, name: &str| {
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            frame
                .capture_native_root(&std::path::PathBuf::from(dir).join(name));
        }
    };
    frame.size = Size::new(1280., 720.);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.));
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("artwork-Backdrop"));
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    frame.layout_tick().await;
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.id == Id::from("artwork-search") && n.focused)
    );
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("channel-entry:0:0"));
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    capture(&mut frame, "tv-art-input.png");
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    frame.click_input_control(Id::from("artwork-Zoom in")).await;
    frame.layout_tick().await;
    assert!(
        frame
            .text_bounds()
            .0
            .iter()
            .any(|(label, _)| label == "110%")
    );
    capture(&mut frame, "tv-art-zoom.png");
    frame.click_input_control(Id::from("artwork-Poster")).await;
    frame.layout_tick().await;
    assert!(
        !frame
            .text_bounds()
            .0
            .iter()
            .any(|(label, _)| label == "110%")
    );
    frame
        .click_input_control(Id::from("artwork-Backdrop"))
        .await;
    frame.size = Size::new(960., 540.);
    frame.state.window_size = frame.size;
    frame.layout_tick().await;
    capture(&mut frame, "tv-art-small.png");
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    frame.layout_tick().await;
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.id == Id::from("artwork-discard") && n.focused)
    );
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    capture(&mut frame, "tv-art-keep.png");
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.id == Id::from("artwork-keep") && n.focused)
    );
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    assert!(
        frame
            .text_bounds()
            .0
            .iter()
            .any(|(label, _)| label == "110%")
    );
    let s = &frame.state.domains.ui.state.channels;
    assert_eq!(s.personal.presentation.route, Route::Board(id));
    assert!(
        s.personal.writes.is_empty() && s.personal.playback_pending.is_none()
    );
}

#[tokio::test]
async fn channel_directory_native_opener_survives_sources_cancel_couch_back_and_current_guards()
 {
    use crate::domains::ui::{
        channels::{
            self,
            authoring::personal::{self, model::*},
        },
        types::ViewState,
    };
    let mut state = Box::new(
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await,
    );
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(channels::personal_root::synchronize(&mut state));
    let finite = uuid::Uuid::new_v4();
    let personal_id = uuid::Uuid::new_v4();
    {
        let channels = &mut state.domains.ui.state.channels;
        // Read-only current cache fixtures; no personal transport is exercised.
        channels.personal_io = None;
        channels.personal_runtime = None;
        let p = &mut channels.personal;
        p.capability_checked = true;
        p.limits = Some(Limits {
            max_sources: 12,
            max_turn_items: 6,
            max_forecast_items: 18,
            processing: vec![Processing::AfterTurn],
            source_orders: vec![SourceOrder::Ordered],
            turn_kinds: vec![TurnKind::OneItem],
            caught_up: vec![CaughtUp::Wait],
            refresh_seconds: 60,
            manual_watch: false,
            undo: false,
            follow: false,
        });
        p.channels = vec![
            ChannelRow {
                id: finite,
                title: "First finite channel".into(),
                personal: false,
                archived: false,
            },
            ChannelRow {
                id: personal_id,
                title: "Second personal channel".into(),
                personal: true,
                archived: false,
            },
        ];
        p.presentation.route = Route::Directory;
        // Reproduce the canonical focus left by a preceding finite return.
        p.presentation.focus = Some(FocusKey::Channel(finite));
        p.boards.insert(
            personal_id,
            Board {
                channel_id: personal_id,
                definition_revision: 3,
                session_revision: 7,
                title: "Second personal channel".into(),
                sources: vec![],
                source_order: SourceOrder::Ordered,
                turn_size: TurnSize::OneItem,
                status: PlaybackStatus::Ready,
                has_started: false,
                replaying: false,
                current: None,
                item_index: 0,
                future: ForecastView::default(),
            },
        );
    }
    let mut frame = Frame::new(state).await;
    frame.size = Size::new(1440.0, 900.0);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    frame.layout_tick().await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Down))
        .await;
    let opener = personal::focus_id(&FocusKey::Channel(personal_id));
    let measured = frame.measurement();
    assert!(
        measured
            .nodes
            .iter()
            .any(|node| node.id == opener && node.focused),
        "actual native Down selects the second channel"
    );
    frame.controller(SpatialAction::Activate).await;
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation
            .route,
        Route::Board(personal_id)
    );
    frame.layout_tick().await;
    frame
        .click_input_control(personal::action_id(&personal::Message::Edit(
            personal_id,
        )))
        .await;
    assert!(frame.state.interface_mode.is_tenfoot());
    frame.layout_tick().await;
    let draft_id = {
        let p = &frame.state.domains.ui.state.channels.personal;
        assert!(matches!(p.presentation.route, Route::Sources(_)));
        p.draft.as_ref().expect("remote draft").id
    };
    frame
        .click_input_control(Id::from("tenfoot-channel-editor"))
        .await;
    assert!(!frame.state.interface_mode.is_tenfoot());
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .expect("same draft in Desktop mode")
            .id,
        draft_id
    );
    assert!(matches!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation
            .route,
        Route::Sources(_)
    ));
    frame
        .click_input_control(personal::action_id(
            &personal::Message::AskDiscard(true),
        ))
        .await;
    frame.layout_tick().await;
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .is_some()
    );
    let p = &frame.state.domains.ui.state.channels.personal;
    let (draft, generation) = p.discard.expect("discard prompt");
    assert_eq!(draft, draft_id);
    frame
        .click_input_control(personal::action_id(
            &personal::Message::DiscardConfirmed {
                scene: p.scene,
                draft,
                generation,
            },
        ))
        .await;
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation
            .route,
        Route::Board(personal_id)
    );
    let task = frame.output(DomainMessage::Ui(
        UiShellMessage::ReturnFromDesktopEditor.into(),
    ));
    frame.drain(task).await;
    assert!(frame.state.interface_mode.is_tenfoot());
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation
            .route,
        Route::Board(personal_id)
    );
    frame.layout_tick().await;
    frame
        .raw_input(
            iced_test::simulator::press_key(Key::Named(Named::Escape), None),
            mouse::Cursor::Unavailable,
        )
        .await;
    frame.layout_tick().await;
    let p = &frame.state.domains.ui.state.channels.personal;
    assert_eq!(p.presentation.route, Route::Directory);
    assert_eq!(p.presentation.focus, Some(FocusKey::Channel(personal_id)));
    let measured = frame.measurement();
    assert!(
        measured
            .nodes
            .iter()
            .any(|node| node.id == opener && node.focused),
        "settled native Back restores the actual personal opener"
    );
    frame.assert_native_action_visible(&opener);
    // The same retained opener must remain fully readable and reachable after
    // the real short/large-scale layout and a board round trip at that size.
    for (size, scale) in [
        (Size::new(960.0, 540.0), 3.0),
        (Size::new(1440.0, 900.0), 1.0),
    ] {
        frame.size = size;
        frame.state.window_size = size;
        frame.state.domains.settings.preferences.user_scale =
            ferrex_core::player_prelude::UserScale::Custom(scale);
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        frame.layout_tick().await;
        frame.assert_native_action_visible(&opener);
        frame.controller(SpatialAction::Activate).await;
        assert_eq!(
            frame
                .state
                .domains
                .ui
                .state
                .channels
                .personal
                .presentation
                .route,
            Route::Board(personal_id)
        );
        frame.controller(SpatialAction::Back).await;
        frame.layout_tick().await;
        let p = &frame.state.domains.ui.state.channels.personal;
        assert_eq!(p.presentation.route, Route::Directory);
        assert_eq!(p.presentation.focus, Some(FocusKey::Channel(personal_id)));
        frame.assert_native_action_visible(&opener);
        assert!(
            frame
                .measurement()
                .nodes
                .iter()
                .any(|node| { node.id == opener && node.focused })
        );
        // The live Back starts a Directory refresh. The previous fixture left
        // that read pending forever, so it never removed the Loading row above
        // the retained opener. Supply an explicit current read completion and
        // check the actual settled geometry as well as the pending layout.
        let (key, limits, channels) = {
            let p = &mut frame.state.domains.ui.state.channels.personal;
            assert!(p.reads.in_flight(&ReadTarget::Directory));
            // This fixture has no transport. Replace its unconsumed refresh
            // with one explicit reducer read so the callback key is available.
            p.reads.leave_target(&ReadTarget::Directory);
            let effects = personal::update(p, personal::Message::Load);
            let key = effects
                .into_iter()
                .find_map(|effect| match effect {
                    personal::Effect::Read {
                        key,
                        request: personal::ReadRequest::Directory,
                    } => Some(key),
                    _ => None,
                })
                .expect("current Directory refresh");
            (key, p.limits.clone(), p.channels.clone())
        };
        frame.layout_tick().await;
        frame.assert_native_action_visible(&opener);
        let task = frame.output(DomainMessage::Ui(
            channels::ChannelsMessage::Personal(
                personal::Message::ReadCompleted {
                    key,
                    result: Ok(personal::ReadResponse::Directory {
                        limits,
                        channels,
                    }),
                },
            )
            .into(),
        ));
        frame.drain(task).await;
        frame.layout_tick().await;
        assert!(
            !frame
                .state
                .domains
                .ui
                .state
                .channels
                .personal
                .reads
                .in_flight(&ReadTarget::Directory)
        );
        frame.assert_native_action_visible(&opener);
        // A manual scroll is not content reflow and must remain under the
        // user's control on subsequent layouts with the same selected action.
        let directory_scroll = Id::from("tenfoot-channels-directory");
        frame.operate(Box::new(operation::scrollable::scroll_to::<()>(
            directory_scroll.clone(),
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 }.into(),
        )));
        frame.layout_tick().await;
        assert_eq!(
            frame
                .measurement()
                .regions
                .iter()
                .find(|region| region.id.as_ref() == Some(&directory_scroll))
                .unwrap()
                .translation
                .y,
            0.0
        );
    }
    let p = &mut frame.state.domains.ui.state.channels.personal;
    assert!(
        p.draft.is_none()
            && p.writes.is_empty()
            && p.playback_pending.is_none()
    );
    assert_eq!(p.boards[&personal_id].session_revision, 7);
    // An opener removed while away falls back to current directory contents.
    drop(personal::update(p, personal::Message::Open(personal_id)));
    p.channels
        .iter_mut()
        .find(|row| row.id == personal_id)
        .unwrap()
        .archived = true;
    drop(personal::update(p, personal::Message::Back));
    assert_eq!(p.presentation.route, Route::Directory);
    assert_eq!(p.presentation.focus, Some(FocusKey::Channel(finite)));
    let stale = p.presentation_return().unwrap();
    let scene = p.scene;
    p.authority.as_mut().unwrap().account_id = uuid::Uuid::new_v4();
    assert!(!p.restore_presentation(&stale));
    assert_eq!(p.scene, scene);
    assert_eq!(p.presentation.focus, Some(FocusKey::Channel(finite)));
    assert!(p.playback_pending.is_none() && p.writes.is_empty());
}

async fn home_with_shelves() -> Frame {
    use crate::domains::ui::home_rows::runtime::layout as home_layout;
    use ferrex_core::api::types::home::HomeRowKind;
    let mut state = home_layout::tests::fixture().await;
    home_layout::tests::mutate_projection(&mut state, |wire| {
        let first = wire.rows[0].clone();
        wire.rows = (0..6)
            .map(|index| {
                let mut row = first.clone();
                row.row_key = format!("home-context-row-{index}");
                row.title = if index == 0 {
                    "First Home row".into()
                } else {
                    format!("Later Home row {index}")
                };
                row.position = index;
                if index == 0 {
                    row.kind = HomeRowKind::ContinueWatching;
                    row.collection_id = None;
                }
                row
            })
            .collect();
    });
    Frame::new(Box::new(state)).await
}

#[tokio::test]
async fn back_to_top_restores_the_first_home_shelf() {
    use crate::domains::ui::views::tenfoot::home;
    let mut frame = home_with_shelves().await;
    for _ in 0..3 {
        frame.layout_tick().await;
    }
    let first = frame
        .state
        .domains
        .ui
        .state
        .tenfoot_home
        .focus_id
        .clone()
        .unwrap();
    let down = SpatialAction::Move(SpatialDirection::Down);
    for _ in 0..6 {
        frame.controller(down).await;
        frame.layout_tick().await;
    }
    frame.settle_back_to_top();
    frame.assert_control_visible(&Id::from("tenfoot-header:BackToTop"));
    let task = tenfoot::update(&mut frame.state, Message::BackToTop).task;
    frame.drain(task).await;
    frame.layout_tick().await;
    let page = &frame.state.domains.ui.state.tenfoot_home;
    assert_eq!(page.scroll_y, 0.0);
    assert_eq!(page.focus_id.as_ref(), Some(&first));
    frame.assert_native_action_visible(&Id::from(home::focus_name(&first)));
}

#[tokio::test]
async fn home_controller_return_reveals_first_row_heading_and_artwork_context()
{
    use crate::domains::ui::views::tenfoot::home;
    let mut frame = home_with_shelves().await;
    for (size, scale) in [
        (Size::new(1920.0, 1200.0), 1.0),
        (Size::new(3840.0, 2160.0), 1.2),
        (Size::new(1280.0, 800.0), 1.0),
    ] {
        frame.size = size;
        frame.state.window_size = size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        frame.state.domains.ui.state.scaled_layout =
            crate::infra::constants::layout::calculations::ScaledLayout::new(
                scale,
                crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
            );
        for _ in 0..3 {
            frame.layout_tick().await;
        }
        let first = frame
            .state
            .domains
            .ui
            .state
            .tenfoot_home
            .focus_id
            .clone()
            .unwrap();
        for _ in 0..4 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
        assert!(frame.state.domains.ui.state.tenfoot_home.scroll_y > 0.0);
        for _ in 0..12 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Up))
                .await;
            if frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref()
                == Some(&first)
            {
                break;
            }
        }
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_home.focus_id.as_ref(),
            Some(&first)
        );
        let id = Id::from(home::focus_name(&first));
        frame.assert_native_action_visible(&id);
        let measured = frame.measurement();
        let selected =
            measured.nodes.iter().find(|node| node.id == id).unwrap();
        let heading = frame
            .text_bounds()
            .0
            .into_iter()
            .find(|(text, _)| text == "First Home row")
            .unwrap()
            .1;
        let clipped = clipped_bounds(
            heading,
            &selected.regions,
            Rectangle::with_size(size),
        );
        assert!(
            clipped.is_some_and(|visible| (visible.height - heading.height)
                .abs()
                < 0.1),
            "return to first row must reveal its heading and artwork above the visible action: {size:?}, {heading:?}, {clipped:?}"
        );
    }
}

#[tokio::test]
async fn search_controller_return_reveals_first_media_card_after_later_rows() {
    use crate::domains::{
        search::types::{SearchMediaTab, SearchPresentation, SearchResponse},
        ui::types::ViewState,
    };
    use ferrex_core::player_prelude::{Media, MovieBatchId};

    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    let library =
        state.content_access.as_ref().unwrap().permitted_library_ids[0];
    state.domains.ui.state.view = ViewState::Library;
    let search = &mut state.domains.search.state;
    search.presentation = SearchPresentation::Overlay;
    search.media_tab = SearchMediaTab::Movies;
    search.query = "Movie".into();
    search.results = (0..12)
        .map(|index| {
            let movie =
                ferrex_player_api::testing::media_fixtures::movie_reference(
                    library,
                    MovieBatchId(1),
                    index,
                );
            SearchResponse {
                title: movie.title.as_ref().to_owned(),
                media_ref: Some(Media::Movie(Box::new(movie))),
                subtitle: None,
                year: None,
                poster_url: None,
                match_label: "Title".into(),
                search_match: None,
                group_id: format!("result-{index}"),
                is_episode_match: false,
                discovery_facts: vec![],
                discovery_interpretation: None,
                discovery_selection_rationale: None,
                match_field: ferrex_core::query::types::SearchField::Title,
                library_id: Some(library),
            }
        })
        .collect();
    let mut frame = Frame::new(Box::new(state)).await;
    let first_card = Id::from("search-result:0");
    for (size, scale) in [
        (Size::new(1920.0, 1080.0), 1.0),
        (Size::new(1920.0, 1200.0), 1.0),
        (Size::new(1280.0, 800.0), 1.0),
        (Size::new(1280.0, 800.0), 0.8),
    ] {
        // Resize the same retained tree, including the handheld budget and
        // the compact preference used by device QA.
        frame.size = size;
        frame.state.window_size = size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        let first_action = frame
            .measurement()
            .nodes
            .iter()
            .find(|node| node.owners.contains(&first_card))
            .unwrap()
            .id
            .clone();
        frame.operate(Box::new(SetFocus {
            id: first_action.clone(),
        }));
        frame.measurement();
        for _ in 0..3 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
        let moved = frame.measurement();
        assert!(
            moved
                .regions
                .iter()
                .any(|region| region.translation.y > 0.0)
        );
        for _ in 0..3 {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Up))
                .await;
        }
        assert!(
            frame
                .measurement()
                .nodes
                .iter()
                .any(|node| node.id == first_action && node.focused)
        );
        // The selected action alone can be visible while the first card's
        // title/artwork remain above the viewport. Verify that media context.
        frame.assert_control_visible(&first_card);
    }
}

#[tokio::test]
async fn controller_quit_is_visible_during_connection_and_in_account_settings()
{
    use crate::{
        common::focus::SemanticFocusKey, domains::ui::types::ViewState,
    };
    for authenticated in [false, true] {
        let state = if authenticated {
            let mut state =
                crate::domains::ui::home_rows::runtime::layout::tests::fixture(
                )
                .await;
            state.domains.ui.state.view = ViewState::UserSettings;
            state
        } else {
            let mut state = State::new("http://127.0.0.1:9".into());
            state.interface_mode = crate::state::InterfaceMode::TenFoot;
            // Connecting: the lifecycle reads the stored session, which
            // the fixture holds back. Its view lists Quit (D6).
            crate::connection::testing::fixture(&mut state);
            drop(crate::connection::start(&mut state));
            state
        };
        let quit = SemanticFocusKey::new(
            if authenticated {
                "settings"
            } else {
                "access-actions"
            },
            "quit",
            "activate",
        );
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1280.0, 800.0);
        frame.state.window_size = frame.size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        for _ in 0..40 {
            let selected = if authenticated {
                frame
                    .state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .settings
                    .focus
                    .focused()
            } else {
                frame
                    .state
                    .domains
                    .ui
                    .state
                    .tenfoot_shell
                    .access
                    .focus
                    .focused()
            };
            if selected == Some(&quit) {
                break;
            }
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
        frame.assert_control_visible(&input_focus::reveal_id(&quit));
        frame.controller(SpatialAction::Activate).await;
        assert_eq!(
            frame.requested_quit,
            frame.state.windows.get(WindowKind::Main)
        );
        assert!(frame.requested_quit.is_some());
    }
}

#[tokio::test]
async fn devices_stay_reachable_between_search_and_account_in_the_tv_sidebar() {
    use crate::domains::ui::shell_ui::tenfoot::HeaderTarget;
    use HeaderTarget::{
        Account, Browse, Channels, Collections, Home, NowPlaying, Search,
    };

    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.content_access = None;
    let mut frame = Frame::new(Box::new(state)).await;
    for (width, height, scale) in [
        (960., 800., 1.),
        (1280., 800., 1.),
        (500., 800., 1.),
        (960., 540., 3.),
    ] {
        frame.size = Size::new(width, height);
        frame.state.window_size = frame.size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        frame.state.domains.ui.state.tenfoot_shell.header_focus = Some(Home);
        let measured = frame.measurement();
        let bounds = |target| {
            measured.containers[&Id::from(format!("tenfoot-header:{target:?}"))]
                .bounds
        };
        let left = bounds(Home).x;
        let mut bottom = 0.;
        for target in [
            Home,
            Browse,
            Collections,
            Channels,
            Search,
            NowPlaying,
            Account,
        ] {
            let rect = bounds(target);
            assert!((rect.x - left).abs() < 0.1 && rect.x >= 0.);
            assert!(rect.y >= bottom && rect.height > 0.);
            assert!(rect.x + rect.width <= width && rect.width > 0.);
            bottom = rect.y + rect.height;
            assert!(bottom <= height);
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.header_focus,
                Some(target)
            );
            frame.assert_control_visible(&Id::from(format!(
                "tenfoot-header:{target:?}"
            )));
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
        }
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_shell.header_focus,
            Some(Account)
        );
        frame
            .controller(SpatialAction::Move(SpatialDirection::Up))
            .await;
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_shell.header_focus,
            Some(NowPlaying)
        );
        frame.controller(SpatialAction::Activate).await;
        frame.layout_tick().await;
        frame.assert_native_action_visible(&Id::from("remote-close"));
        frame.assert_native_action_visible(&Id::from("party-open"));
        frame.controller(SpatialAction::Back).await;
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_shell.header_focus,
            Some(NowPlaying)
        );
        frame
            .controller(SpatialAction::Move(SpatialDirection::Right))
            .await;
        assert_eq!(
            frame.state.domains.ui.state.tenfoot_shell.header_focus,
            None
        );
    }
}

#[tokio::test]
async fn remote_controller_native_entries_and_back_work_without_content_authority()
 {
    use crate::domains::ui::shell_ui::tenfoot::HeaderTarget;
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = mode;
        state.content_access = None;
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1280.0, 800.0);
        frame.state.window_size = frame.size;
        let attempt = frame.state.domains.player.state.playback_attempt;
        if mode.is_tenfoot() {
            frame.state.domains.ui.state.tenfoot_shell.header_focus =
                Some(HeaderTarget::Search);
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.header_focus,
                Some(HeaderTarget::NowPlaying)
            );
            frame
                .assert_control_visible(&Id::from("tenfoot-header:NowPlaying"));
            frame.controller(SpatialAction::Activate).await;
        } else {
            // The activity entry belongs to the header and accepts real native
            // focus/Enter; no floating text button remains over the scene.
            frame.assert_native_action_visible(&Id::from("remote-open"));
            assert!(
                !frame
                    .text_bounds()
                    .0
                    .iter()
                    .any(|(text, _)| text == "Devices")
            );
            frame.operate(Box::new(operation::focusable::focus::<()>(
                Id::from("remote-open"),
            )));
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
        assert!(crate::remote::controller::is_open(&frame.state));
        frame.layout_tick().await;
        frame.assert_native_action_visible(&Id::from("remote-close"));
        if mode.is_tenfoot() {
            frame.controller(SpatialAction::Back).await;
        } else {
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
        assert!(!crate::remote::controller::is_open(&frame.state));
        if mode.is_tenfoot() {
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.header_focus,
                Some(HeaderTarget::NowPlaying),
            );
            frame.controller(SpatialAction::Activate).await;
        } else {
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|node| node.id == Id::from("remote-open")
                        && node.focused)
            );
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
        assert!(crate::remote::controller::is_open(&frame.state));
        assert_eq!(frame.state.domains.player.state.playback_attempt, attempt);
    }
}

#[tokio::test]
async fn channel_player_recovery_controller_reaches_retry_skip_exit_and_back() {
    use crate::domains::ui::{
        channels::{
            ChannelsMessage, PlayerRecovery,
            desktop_rework_tests as channel_fixture,
        },
        types::ViewState,
    };
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Player;
    let ticket = channel_fixture::ticket(uuid::Uuid::new_v4(), 2);
    channel_fixture::native(&mut state, &ticket);
    let channels = &mut state.domains.ui.state.channels;
    channels.mode.mode.active_channel_id = Some(ticket.channel_id);
    channels.mode.mode.device_id = Some(channels.device_id);
    state.domains.ui.state.channels.mode.sessions =
        vec![channel_fixture::session(ticket, 5)];
    state.domains.ui.state.channels.error =
        Some("Could not advance the channel.".into());
    let mut frame = Frame::new(Box::new(state)).await;
    frame.captured_channel_actions = Some(vec![]);
    frame.controller(SpatialAction::Activate).await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    frame.controller(SpatialAction::Activate).await;
    frame
        .controller(SpatialAction::Move(SpatialDirection::Right))
        .await;
    frame.controller(SpatialAction::Activate).await;
    frame.controller(SpatialAction::Back).await;
    let actions = frame.captured_channel_actions.unwrap();
    assert!(
        matches!(
            actions.as_slice(),
            [
                ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(_)),
                ChannelsMessage::PlayerRecovery(PlayerRecovery::Skip(_)),
                ChannelsMessage::PlayerRecovery(PlayerRecovery::Exit(_)),
                ChannelsMessage::PlayerRecovery(PlayerRecovery::Exit(_))
            ]
        ),
        "actual controller actions: {actions:?}"
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Player
    ));
}

#[tokio::test]
async fn remote_device_long_names_keep_two_lines_and_aligned_actions_with_identical_row_and_button_intent()
 {
    use ferrex_remote_core::wire;
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = mode;
        state.content_access = None;
        let frames = crate::remote::test_protocol_frames(&state);
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1280.0, 800.0);
        frame.state.window_size = frame.size;
        let fixtures: Vec<wire::ServerFrame> =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/remote/server-v1.json"
            )))
            .unwrap();
        let mut roster = fixtures
            .into_iter()
            .find_map(|frame| {
                if let wire::ServerFrame::Roster(roster) = frame {
                    Some(roster)
                } else {
                    None
                }
            })
            .unwrap();
        let name="A living room device with a deliberately long friendly name that uses the account naming limit and must keep both action columns aligned".chars().take(128).collect::<String>();
        let mut long = roster.devices[0].clone();
        long.key.client_device_id = uuid::Uuid::new_v4();
        long.display_name = Some(wire::Text::new(name.clone()).unwrap());
        long.platform = wire::Text::new("android-phone").unwrap();
        long.presence = wire::Presence::Online;
        long.state.accepts_remote_start = true;
        long.caps.video = true;
        long.state.session = None;
        let mut short = long.clone();
        short.key.client_device_id = uuid::Uuid::new_v4();
        short.display_name = Some(wire::Text::new("Z study desktop").unwrap());
        short.platform = wire::Text::new("desktop").unwrap();
        roster.devices = vec![long.clone(), short.clone()];
        let task =
            frame.output(DomainMessage::Remote(crate::remote::Message::Wire {
                frame: wire::ServerFrame::Roster(roster),
                received: std::time::Instant::now(),
            }));
        frame.drain(task).await;
        let item = wire::Item {
            id: uuid::Uuid::new_v4(),
            kind: wire::Kind::Video,
        };
        for row_press in [true, false] {
            let task = frame.output(DomainMessage::Remote(
                crate::remote::Message::PlayOn {
                    item: item.clone(),
                    from: wire::From::Start,
                },
            ));
            frame.drain(task).await;
            frame.layout_tick().await;
            let texts = frame.text_bounds();
            let bounds = texts
                .0
                .iter()
                .find(|(text, _)| text == &name)
                .expect("actual long device-name paragraph")
                .1;
            // Desktop follows the user’s UI scale. The couch keeps its
            // existing fixed height. Verify that the long name uses both lines.
            let line = if mode.is_tenfoot() {
                22.
            } else {
                let kit = frame.state.domains.ui.state.size_provider.kit();
                kit.type_size(ferrex_player_kit::Type::Body).1
            };
            assert!(
                bounds.height > line && bounds.height <= 2. * line + 0.1,
                "two-line native name bound: {bounds:?}"
            );
            let measured = frame.measurement();
            let find = |key| {
                measured
                    .nodes
                    .iter()
                    .find(|node| {
                        node.id == Id::from(format!("remote-device:{key}"))
                    })
                    .unwrap()
                    .bounds
            };
            let a = find(long.key.client_device_id);
            let b = find(short.key.client_device_id);
            assert!(
                (a.x - b.x).abs() < 0.1 && (a.width - b.width).abs() < 0.1,
                "fixed native action column: {a:?}, {b:?}"
            );
            // On the desktop the row itself is the action. What it does
            // stands at its end.
            let action = if mode.is_tenfoot() {
                a
            } else {
                let mut words = texts.0.iter();
                let words = words.find(|(text, _)| text == "Play here");
                let words = words.expect("what the row does").1;
                assert!(words.x + words.width <= a.x + a.width);
                words
            };
            assert!(
                bounds.x + bounds.width <= action.x
                    && a.x + a.width <= frame.size.width
            );
            frame.assert_native_action_visible(&Id::from(format!(
                "remote-device:{}",
                long.key.client_device_id
            )));
            if row_press {
                frame.click_text(&name).await;
            } else {
                frame.click_text("Play here").await;
            }
            let mut frames = frames.lock().await;
            let mut intents = vec![];
            while let Ok(message) = frames.try_recv() {
                if let wire::ClientFrame::Intent { intent, .. } = message {
                    intents.push(intent);
                }
            }
            assert_eq!(
                intents.len(),
                1,
                "one explicit request per row/button press"
            );
            assert!(
                matches!(&intents[0],wire::Intent::Play {to,item:sent,mode:wire::Mode::Now,..} if *to==long.key && *sent==item)
            );
        }
    }
}

/// Draw the actual root view and native shader pipeline. This intentionally
/// does not process subscription timers or claim a composited desktop window.
impl Frame {
    fn capture_native_root(&mut self, path: &std::path::Path) {
        use iced::advanced::Renderer as _;
        for _ in 0..3 {
            self.renderer.reset(Rectangle::with_size(self.size));
            let mut element = view(&self.state);
            self.tree.diff(&element);
            let node = element.as_widget_mut().layout(
                &mut self.tree,
                &self.renderer,
                &layout::Limits::new(Size::ZERO, self.size),
            );
            // Iced computes button states during redraw. Drawing a fresh view
            // without this event paints enabled controls with disabled colors.
            let mut messages = Vec::new();
            element.as_widget_mut().update(
                &mut self.tree,
                &Event::Window(iced::window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                )),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &self.renderer,
                &mut iced_test::core::clipboard::Null,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(self.size),
            );
            element.as_widget().draw(
                &self.tree,
                &mut self.renderer,
                &crate::domains::ui::theme::MediaServerTheme::theme_for_state(
                    &self.state,
                    self.state.windows.get(WindowKind::Main),
                ),
                &renderer::Style {
                    text_color: iced::Color::WHITE,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &Rectangle::with_size(self.size),
            );
            if let Some(mut menu) = element.as_widget_mut().overlay(
                &mut self.tree,
                Layout::new(&node),
                &self.renderer,
                &Rectangle::with_size(self.size),
                iced::Vector::ZERO,
            ) {
                let layout =
                    menu.as_overlay_mut().layout(&self.renderer, self.size);
                menu.as_overlay_mut().update(
                    &Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    )),
                    Layout::new(&layout),
                    mouse::Cursor::Unavailable,
                    &self.renderer,
                    &mut iced_test::core::clipboard::Null,
                    &mut Shell::new(&mut messages),
                );
                // The compositor draws popups above the clipped layers of
                // the surrounding dialog, even when they share a viewport.
                let theme=crate::domains::ui::theme::MediaServerTheme::theme_for_state(
                    &self.state,self.state.windows.get(WindowKind::Main));
                self.renderer.with_layer(
                    Rectangle::with_size(self.size),
                    |renderer| {
                        menu.as_overlay().draw(
                            renderer,
                            &theme,
                            &renderer::Style {
                                text_color: iced::Color::WHITE,
                            },
                            Layout::new(&layout),
                            mouse::Cursor::Unavailable,
                        );
                    },
                );
            }
            let rgba = self.renderer.screenshot(
                &iced_wgpu::graphics::Viewport::with_physical_size(
                    Size::new(self.size.width as u32, self.size.height as u32),
                    1.0,
                ),
                iced::Color::from_rgb8(10, 17, 23),
            );
            image::save_buffer_with_format(
                path,
                &rgba,
                self.size.width as u32,
                self.size.height as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )
            .unwrap();
        }
    }
}

#[tokio::test]
#[ignore = "explicit native visual capture; isolated XDG, local artwork and renderer required"]
async fn native_continue_channel_collage_and_tenfoot_focus() {
    use crate::domains::ui::home_rows::{self, runtime::channels};
    let output = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("isolated capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!(
                "../../../../../../../design/assets/fonts/Inter.ttf"
            )
            .as_slice()
            .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let mut receipt = vec![];
    for (name, mode, size) in [
        (
            "desktop-mixed-all-cases",
            crate::state::InterfaceMode::Desktop,
            Size::new(2560.0, 1440.0),
        ),
        (
            "desktop-mixed-normal",
            crate::state::InterfaceMode::Desktop,
            Size::new(1440.0, 900.0),
        ),
        (
            "tenfoot-mixed",
            crate::state::InterfaceMode::TenFoot,
            Size::new(1920.0, 1080.0),
        ),
    ] {
        let (state, server) = channels::tests::native_visual_home().await;
        let mut frame = Frame::new(state).await;
        frame.size = size;
        frame.state.window_size = size;
        frame.state.interface_mode = mode;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        frame.state.domains.ui.state.scaled_layout =
            crate::infra::constants::layout::calculations::ScaledLayout::new(
                1.0,
                crate::infra::constants::layout::grid::EFFECTIVE_SPACING,
            );
        channels::tests::install_native_visual_cards(&mut frame.state).await;
        server.join().unwrap();
        if !mode.is_tenfoot() {
            // Match the real desktop's first redraw: the observer measures the
            // root's clipped viewport before ordinary Home artwork is admitted.
            // Deliver only that receipt; this capture fixture does not start
            // unrelated subscription/network work after its bounded SDK server.
            let mut messages = Vec::new();
            {
                let mut element = view(&frame.state);
                frame.tree.diff(&element);
                let node = element.as_widget_mut().layout(
                    &mut frame.tree,
                    &frame.renderer,
                    &layout::Limits::new(Size::ZERO, frame.size),
                );
                element.as_widget_mut().update(
                    &mut frame.tree,
                    &Event::Window(iced::window::Event::RedrawRequested(
                        std::time::Instant::now(),
                    )),
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &frame.renderer,
                    &mut iced_test::core::clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(frame.size),
                );
            }
            let mut receipts = 0;
            for message in messages {
                if let DomainMessage::Ui(
                    crate::domains::ui::messages::UiMessage::Library(
                        crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(
                            message @ home_rows::runtime::Message::LayoutVisible(_),
                        ),
                    ),
                ) = message {
                    drop(home_rows::runtime::update(&mut frame.state, message));
                    receipts += 1;
                }
            }
            assert_eq!(
                receipts, 1,
                "actual root must publish its desktop viewport"
            );
            let snapshot = home_rows::snapshot(&frame.state).unwrap();
            let ordinary = |row_key: &str| {
                let row = snapshot
                    .wire()
                    .rows
                    .iter()
                    .find(|row| row.row_key == row_key)
                    .unwrap();
                let (key, item) = snapshot.occurrences(row).next().unwrap();
                assert_eq!(item.title, "The Lighthouse");
                key
            };
            let later = ordinary("native-later-0");
            let mixed = ordinary("continue_watching");
            assert!(
                home_rows::runtime::layout::desktop_visible(&frame.state)
                    .contains(&later),
                "second-row Lighthouse must be admitted by actual geometry"
            );
            // Only the wide viewport can fit four channels and the interleaved
            // movie and the whole second-row poster simultaneously. The
            // normal-height capture intentionally shows a clipped later row.
            // Prove the full ordinary actions where they actually fit, rather
            // than accepting an off-screen wire entry as visual evidence.
            if name == "desktop-mixed-all-cases" {
                frame.assert_native_action_visible(&Id::from(format!(
                    "desktop-home-details:{}",
                    later.presentation_id(),
                )));
                frame.assert_native_action_visible(&Id::from(format!(
                    "desktop-home-action:{}:Play",
                    mixed.presentation_id(),
                )));
                assert!(
                    frame.text_bounds().0.iter().any(|(text, bounds)| text
                        == "The Lighthouse"
                        && bounds.x > size.width / 2.0
                        && bounds.y >= 0.0
                        && bounds.y + bounds.height <= size.height),
                    "mixed ordinary Lighthouse heading must actually be rendered"
                );
            }
        }
        let slots =
            home_rows::channel_slots_for_row(&frame.state, "continue_watching");
        assert_eq!(slots.len(), 4);
        let counts: Vec<_> = slots
            .iter()
            .map(|slot| channels::collage_artwork(&frame.state, slot).len())
            .collect();
        assert_eq!(
            counts,
            [2, 1, 0, 2],
            "only distinct disclosed loaded artwork may paint the collage"
        );
        // Admission/metadata alone are insufficient: prove the production root
        // actually selected Home and laid out a visible real channel action
        // before producing any screenshot artifact.
        assert!(!frame.state.loading);
        let texts = frame.text_bounds();
        if name == "desktop-mixed-all-cases" {
            assert!(
                texts
                    .0
                    .iter()
                    .any(|(text, bounds)| text.starts_with("An exceptionally")
                        && text.ends_with('…')
                        && bounds.x + bounds.width <= size.width + 0.1),
                "long channel titles should end in a visible ellipsis"
            );
        }
        for label in ["Continue Watching", "Evening cinema", "Resume"] {
            assert!(
                texts.0.iter().any(|(text, bounds)| text == label
                    && bounds.x >= 0.0
                    && bounds.y >= 0.0
                    && bounds.x + bounds.width <= size.width + 0.1
                    && bounds.y + bounds.height <= size.height + 0.1),
                "{name}: actual visible Home text missing: {label}"
            );
        }
        assert!(
            !texts
                .0
                .iter()
                .any(|(text, _)| text.starts_with("Loading library")),
            "{name}: startup loading is not a Home visual receipt"
        );
        frame.assert_native_action_visible(
            &slots[0]
                .action_id(home_rows::ChannelAction::PlayOrResume)
                .expect("qualified first Resume action"),
        );
        let body_id =
            slots[0].action_id(home_rows::ChannelAction::Open).unwrap();
        let measurement = frame.measurement();
        let artwork_action = measurement
            .nodes
            .iter()
            .find(|node| node.id == body_id)
            .unwrap();
        let programme = texts
            .0
            .iter()
            .find(|(text, bounds)| {
                text == "The Lighthouse"
                    && bounds.x >= artwork_action.bounds.x
                    && bounds.x
                        < artwork_action.bounds.x + artwork_action.bounds.width
                    && bounds.y
                        >= artwork_action.bounds.y
                            + artwork_action.bounds.height
            })
            .expect("programme below artwork focus");
        assert!(
            artwork_action.bounds.y + artwork_action.bounds.height
                <= programme.1.y,
            "native channel focus must exclude programme captions"
        );
        frame.capture_native_root(&output.join(format!("{name}.png")));
        if !mode.is_tenfoot() {
            // Inspect the real widget messages without starting playback.
            for action in [
                home_rows::ChannelAction::Open,
                home_rows::ChannelAction::PlayOrResume,
            ] {
                let id = slots[0].action_id(action).unwrap();
                let position = measurement
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
                    .unwrap()
                    .bounds
                    .center();
                let mut clicked = Vec::new();
                for event in iced_test::simulator::click() {
                    let cursor = mouse::Cursor::Available(position);
                    let (_, messages) = frame.raw_event(&event, cursor);
                    clicked.extend(messages);
                }
                frame.operate(Box::new(operation::focusable::focus::<()>(id)));
                let (_, entered) = frame.raw_enter();
                for messages in [clicked, entered] {
                    assert_eq!(
                        messages
                            .iter()
                            .filter_map(channels::tests::captured_action)
                            .collect::<Vec<_>>(),
                        [(slots[0].channel_id(), action)],
                    );
                }
            }
            let info = Id::from("home-row-info:continue_watching");
            frame.assert_native_action_visible(&info);
            assert!(!home_rows::runtime::row_info_open(
                &frame.state,
                "continue_watching"
            ));
            frame.operate(Box::new(operation::focusable::focus::<()>(
                info.clone(),
            )));
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
            assert!(home_rows::runtime::row_info_open(
                &frame.state,
                "continue_watching"
            ));
            assert!(frame.text_bounds().0.iter().any(|(text, _)| text ==
                "Resume your channels, movies and episodes from where you left off."));
            frame.capture_native_root(&output.join(format!("{name}-info.png")));
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
            {
                let captured = frame
                    .raw_input(event.clone(), mouse::Cursor::Unavailable)
                    .await;
                if home_rows::runtime::row_info_visible(&frame.state)
                    && let Some(message) = crate::domains::ui::messages::subscriptions::home_row_info_key_handler(
                        event, if captured { iced::event::Status::Captured } else { iced::event::Status::Ignored },
                        frame.state.windows.get(WindowKind::Main).unwrap()) {
                    let task = frame.output(message);
                    frame.drain(task).await;
                }
            }
            assert!(!home_rows::runtime::row_info_open(
                &frame.state,
                "continue_watching"
            ));
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|node| node.id == info && node.focused)
            );
            assert!(matches!(
                frame.state.domains.ui.state.scope,
                crate::domains::ui::shell_ui::Scope::Home
            ));
            frame.assert_native_action_visible(&Id::from(
                "home-row-all:native-later-0",
            ));
        }

        if mode.is_tenfoot() {
            use crate::domains::ui::views::tenfoot::home::{
                LayoutFocusId, TenFootFocusId, TenFootHomeMessage,
            };
            let slot = &slots[0];
            let focus = TenFootFocusId::Layout(LayoutFocusId::Channel {
                visit: home_rows::visit(&frame.state),
                row_key: slot.row_key().into(),
                channel_id: slot.channel_id(),
                key: slot.key(),
                action: home_rows::ChannelAction::PlayOrResume,
            });
            let task = frame.output(DomainMessage::Ui(
                TenFootHomeMessage::Focus(focus).into(),
            ));
            frame.drain(task).await;
            frame
                .controller(SpatialAction::Move(SpatialDirection::Right))
                .await;
            let focused = frame
                .state
                .domains
                .ui
                .state
                .tenfoot_home
                .focus_id
                .clone()
                .expect("production Home focus");
            let TenFootFocusId::Layout(LayoutFocusId::Channel {
                row_key,
                channel_id,
                action,
                ..
            }) = &focused
            else {
                panic!(
                    "Right must remain on a qualified channel action: {focused:?}"
                );
            };
            assert_eq!(row_key, "continue_watching");
            assert_eq!(*channel_id, slots[1].channel_id());
            assert_eq!(*action, home_rows::ChannelAction::PlayOrResume);
            let id = slots[1]
                .action_id(*action)
                .expect("actual native channel Resume ID");
            // Channel actions keep their source-qualified native identity; the
            // generic Home focus_name belongs only to ordinary item controls.
            frame.assert_native_action_visible(&id);
            frame
                .capture_native_root(&output.join("tenfoot-mixed-focused.png"));
        }
        receipt.push(serde_json::json!({"case":name,"size":[size.width,size.height],"collage_loaded_counts":counts,"row_channel_ids":slots.iter().map(|slot|slot.channel_id()).collect::<Vec<_>>(),"schema":home_rows::snapshot(&frame.state).unwrap().wire().schema_version}));
    }
    std::fs::write(output.join("native-channel-receipt.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "cases":receipt,"artwork":"existing local curated-cinema-001 manifest; no downloads",
        "authority":"real bounded loopback capabilities and schema-2 Home SDK admission; typed Home slots with summaries and image metadata explicitly seeded after that admission",
        "limits":["native production root view with actual shader renderer, not a composited window","capture-only Resume label; no playback start or backend mutation","fixed visual preconditions do not establish live visibility subscriptions or physical controller input"]
    })).unwrap()).unwrap();
}

fn load_party_capture_fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").is_some() {
            let mut fonts =
                iced_wgpu::graphics::text::font_system().write().unwrap();
            fonts.load_font(
                include_bytes!(
                    "../../../../../../../design/assets/fonts/Inter.ttf"
                )
                .as_slice()
                .into(),
            );
            fonts.load_font(lucide_icons::lucide_font_bytes().into());
        }
    });
}

#[tokio::test]
async fn watch_party_invitation_is_reachable_by_keyboard_and_couch_and_back_restores_the_caller()
 {
    use crate::remote::{self, Message as Remote};
    use ferrex_remote_core::{
        party::{PARTY_VERSION, PartyRequest},
        wire,
    };
    use uuid::Uuid;
    load_party_capture_fonts();
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = mode;
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(1280., 720.);
        frame.state.window_size = frame.size;
        let attempt = frame.state.domains.player.state.playback_attempt;
        for message in [
            Remote::Connected,
            Remote::Wire {
                received: std::time::Instant::now(),
                frame: wire::ServerFrame::Welcome {
                    you: wire::DeviceKey {
                        account_id: Uuid::new_v4(),
                        client_device_id: Uuid::new_v4(),
                    },
                    boot_id: Uuid::new_v4(),
                    server_us: 1000,
                    party_version: Some(PARTY_VERSION),
                },
            },
        ] {
            let task = frame.output(DomainMessage::Remote(message));
            frame.drain(task).await;
        }
        if mode.is_tenfoot() {
            frame.state.domains.ui.state.tenfoot_shell.header_focus =
                Some(tenfoot::HeaderTarget::Search);
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
            frame.controller(SpatialAction::Activate).await;
        } else {
            frame.assert_native_action_visible(&Id::from("remote-open"));
            frame.operate(Box::new(operation::focusable::focus::<()>(
                Id::from("remote-open"),
            )));
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
        frame.layout_tick().await;
        frame.assert_native_action_visible(&Id::from("party-open"));
        if mode.is_tenfoot() {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
            frame.controller(SpatialAction::Activate).await;
        } else {
            frame.click_text("Watch party").await;
        }
        frame.layout_tick().await;
        frame.assert_native_action_visible(&Id::from("remote-close"));
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            let name = if mode.is_tenfoot() {
                "party-tv.png"
            } else {
                "party-desktop.png"
            };
            frame
                .capture_native_root(&std::path::PathBuf::from(dir).join(name));
        }
        if mode.is_tenfoot() {
            // Start on the first letter and follow actual spatial movement
            // across six keys. Every activation must preserve native focus.
            for key in "ABCDEF".chars() {
                if key != 'A' {
                    frame
                        .controller(SpatialAction::Move(
                            SpatialDirection::Right,
                        ))
                        .await;
                }
                let id = Id::from(format!("party-key-{key}"));
                frame.assert_native_action_visible(&id);
                assert!(
                    frame
                        .measurement()
                        .nodes
                        .iter()
                        .any(|n| n.focused && n.id == id)
                );
                frame.controller(SpatialAction::Activate).await;
            }
            frame.layout_tick().await;
            let join = Id::from("party-join");
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|n| n.focused && n.id == join)
            );
            frame.assert_native_action_visible(&join);
            frame.controller(SpatialAction::Activate).await;
        } else {
            frame.assert_focused_input_visible();
            frame.hardware_text("abc-def").await;
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Enter), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
        }
        let protocol = remote::test_protocol_frames(&frame.state);
        let mut codes = Vec::new();
        while let Ok(frame) = protocol.lock().await.try_recv() {
            if let wire::ClientFrame::Intent {
                intent:
                    wire::Intent::Party {
                        request: PartyRequest::Join { code },
                    },
                ..
            } = frame
            {
                codes.push(code.as_str().to_owned());
            }
        }
        assert_eq!(codes, vec!["ABCDEF"]);
        assert_eq!(frame.state.domains.player.state.playback_attempt, attempt);
        if mode.is_tenfoot() {
            frame.controller(SpatialAction::Back).await;
            assert_eq!(
                frame.state.domains.ui.state.tenfoot_shell.header_focus,
                Some(tenfoot::HeaderTarget::NowPlaying)
            );
        } else {
            for event in
                iced_test::simulator::tap_key(Key::Named(Named::Escape), None)
            {
                frame.raw_input(event, mouse::Cursor::Unavailable).await;
            }
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|n| n.id == Id::from("remote-open") && n.focused)
            );
        }
        assert!(!remote::controller::is_open(&frame.state));
        assert!(matches!(
            protocol.lock().await.try_recv(),
            Ok(wire::ClientFrame::Intent {
                intent: wire::Intent::Party {
                    request: PartyRequest::Cancel { .. }
                },
                ..
            })
        ));
    }
}

/// Lets this device host a full room, and returns the last one in it.
///
/// Hydration and both real players have a separate native exercise. This is a
/// room in the measured shell with no authority over a local decoder.
fn host_a_party(state: &mut State) -> uuid::Uuid {
    party_screen(state, PartyScreen::Invitation)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PartyScreen {
    Invitation,
    SharedHost,
    SharedGuest,
    Follower,
}

fn party_screen(state: &mut State, screen: PartyScreen) -> uuid::Uuid {
    use ferrex_remote_core::{
        party::{
            CHANNEL_VERSION, PARTY_VERSION, PartyEvent, PartyHealth,
            PartyMedia, PartyMember, PartyRequest, PartySnapshot,
        },
        party_client::PartyInput,
        wire::{ClientFrame, PlaybackTimeline, Text},
    };
    use uuid::Uuid;
    let boot = Uuid::new_v4();
    let room = Uuid::new_v4();
    let invitation = screen == PartyScreen::Invitation;
    let client = crate::remote::party::test_client(state);
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(if invitation {
                PARTY_VERSION
            } else {
                CHANNEL_VERSION
            }),
        },
        0,
    );
    let media = PartyMedia {
        item: Uuid::new_v4(),
        file: Uuid::new_v4(),
        title: Text::new("Movie night").unwrap(),
        episode: false,
        duration_us: Some(6_000_000_000),
    };
    let host =
        matches!(screen, PartyScreen::Invitation | PartyScreen::SharedHost);
    let channel = Uuid::new_v4();
    let request = if invitation {
        PartyRequest::Create {
            target: media.target(),
            position_us: 12_000_000,
            shared: true,
        }
    } else {
        PartyRequest::WatchChannel {
            channel,
            alone: false,
        }
    };
    let create = client.step(PartyInput::Request { request }, 1);
    let ClientFrame::Intent { id, .. } = create.outgoing[0] else {
        panic!("missing create")
    };
    let members: Vec<_> = (0..if invitation { 10 } else { 2 })
        .map(|i| PartyMember {
            id: Uuid::new_v4(),
            name: Text::new(format!("Viewer {}", i + 1)).unwrap(),
            platform: Text::new("TV").unwrap(),
            health: PartyHealth::Ready,
            host: i == 0,
            yours: (i == 0) == host,
            can_host: invitation || i == 0,
        })
        .collect();
    let last = members.last().unwrap().id;
    let snapshot = PartySnapshot {
        room,
        code: invitation.then(|| Text::new("ABC234").unwrap()),
        programme: Some(ferrex_remote_core::party::PartyProgramme {
            order: None,
            live: (!invitation).then_some(
                ferrex_remote_core::party::ChannelLink {
                    next_turn: false,
                    playlist: None,
                    channel,
                    previous: true,
                    next: true,
                },
            ),
            occurrence: Some(room),
            channel: (!invitation).then(|| Text::new("Cinema").unwrap()),
            queue_revision: 1,
            blocked: false,
            queue: (1..=if invitation { 12 } else { 0 })
                .map(|n| ferrex_remote_core::party::PartyEntry {
                    id: Uuid::from_u128(n),
                    title: Some(Text::new(format!("Episode {n}")).unwrap()),
                    channel: false,
                })
                .collect(),
        }),
        media: Some(media),
        shared: screen != PartyScreen::Follower,
        waiting: false,
        near: false,
        members,
        revision: 7,
        sequence: 17,
        timeline: PlaybackTimeline {
            clock_id: boot,
            anchor_us: 2,
            position_us: 12_000_000,
            rate_ppm: 0,
        },
    };
    client.step(
        PartyInput::Received {
            event: PartyEvent::Joined {
                request: id,
                snapshot,
            },
        },
        2,
    );
    last
}

#[tokio::test]
async fn channel_screen_controls_follow_progress_on_desktop_and_tv() {
    use crate::{
        remote::{self, Message as Remote},
        state::InterfaceMode,
    };
    use ferrex_remote_core::{
        party::PartyRequest,
        wire::{ClientFrame, Intent},
    };
    load_party_capture_fonts();
    for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
        for screen in [
            PartyScreen::SharedHost,
            PartyScreen::SharedGuest,
            PartyScreen::Follower,
        ] {
            let mut state =
                crate::domains::ui::home_rows::runtime::layout::tests::fixture(
                )
                .await;
            state.interface_mode = mode;
            let mut frame = Frame::new(Box::new(state)).await;
            frame.size = Size::new(1440., 900.);
            frame.state.window_size = frame.size;
            let task = frame.output(DomainMessage::Remote(Remote::Connected));
            frame.drain(task).await;
            party_screen(&mut frame.state, screen);
            let protocol = remote::test_protocol_frames(&frame.state);
            let task =
                frame.output(DomainMessage::Remote(Remote::OpenController));
            frame.drain(task).await;
            frame.layout_tick().await;
            frame.click_input_control(Id::from("party-open")).await;
            frame.layout_tick().await;
            let nodes = frame.measurement().nodes;
            let has = |id: &'static str| {
                nodes.iter().any(|node| node.id == Id::from(id))
            };
            for id in [
                "party-copy",
                "party-share",
                "party-end",
                "party-queue",
                "remote-up-next",
            ] {
                assert!(!has(id), "unexpected {id} on {screen:?}");
            }
            for id in [
                "party-toggle",
                "party-stop",
                "channel-next",
                "channel-previous",
            ] {
                assert_eq!(
                    has(id),
                    screen != PartyScreen::Follower,
                    "{screen:?} {id}"
                );
            }
            // A channel host can't end the group through an invitation-only
            // confirmation, even when nobody else can take over the room.
            frame.click_input_control(Id::from("party-leave")).await;
            let mut frames = protocol.lock().await;
            let mut left = false;
            while let Ok(frame) = frames.try_recv() {
                if let ClientFrame::Intent {
                    intent: Intent::Party { request },
                    ..
                } = frame
                {
                    assert!(matches!(request, PartyRequest::Leave { .. }));
                    left = true;
                }
            }
            assert!(left, "no departure from {screen:?}");
        }
    }
}

#[tokio::test]
async fn watch_party_couch_reveals_the_full_roster_and_requires_a_separate_host_confirmation()
 {
    use crate::remote::{self, Message as Remote};
    use ferrex_remote_core::{
        party::{PartyEvent, PartyHealth, PartyRequest},
        party_client::PartyInput,
        wire::{ClientFrame, Intent, Text},
    };
    use uuid::Uuid;

    load_party_capture_fonts();
    let mut state =
        crate::domains::ui::home_rows::runtime::layout::tests::fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = Size::new(1280., 720.);
    frame.state.window_size = frame.size;
    let task = frame.output(DomainMessage::Remote(Remote::Connected));
    frame.drain(task).await;
    let last = host_a_party(&mut frame.state);
    let task = frame.output(DomainMessage::Remote(Remote::OpenController));
    frame.drain(task).await;
    frame.layout_tick().await;
    let capture = |frame: &mut Frame, name: &str| {
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            frame
                .capture_native_root(&std::path::PathBuf::from(dir).join(name));
        }
    };
    frame.click_input_control(Id::from("party-open")).await;
    frame.layout_tick().await;
    capture(&mut frame, "party-host.png");
    frame.click_text("Queue · 12").await;
    frame.layout_tick().await;
    capture(&mut frame, "party-queue.png");
    frame.assert_native_action_visible(&Id::from("party-find"));
    let last_entry = Id::from(format!("party-entry-{}", Uuid::from_u128(12)));
    for _ in 0..18 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
        frame.layout_tick().await;
        if frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.id == last_entry && n.focused)
        {
            break;
        }
    }
    frame.assert_native_action_visible(&last_entry);
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == last_entry)
    );
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("party-earlier"));
    frame.assert_native_action_visible(&Id::from("party-play-now"));
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&last_entry);
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == last_entry)
    );
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    let last_button = Id::from(format!("party-host-{last}"));
    let mut route = vec![];
    for _ in 0..20 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
        frame.layout_tick().await;
        let Some(focused) = frame.measurement().nodes.into_iter().find(|n| {
            n.focused && n.owners.contains(&Id::from("party-dialog"))
        }) else {
            panic!("D-pad lost party focus after {route:?}")
        };
        frame.assert_native_action_visible(&focused.id);
        route.push(focused.id.clone());
        if focused.id == last_button {
            break;
        }
    }
    capture(&mut frame, "party-roster.png");
    assert_eq!(route.last(), Some(&last_button), "route {route:?}");
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("party-confirm"));
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == Id::from("remote-close")),
        "focus Cancel before a transfer"
    );
    capture(&mut frame, "party-confirm.png");
    let protocol = remote::test_protocol_frames(&frame.state);
    while let Ok(frame) = protocol.lock().await.try_recv() {
        assert!(!matches!(
            frame,
            ClientFrame::Intent {
                intent: Intent::Party { .. },
                ..
            }
        ));
    }
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    assert!(remote::party::is_open(&frame.state));
    assert!(remote::party::active(&frame.state));
    frame.assert_native_action_visible(&last_button);
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == last_button),
        "Back returns to the chosen screen"
    );
    assert!(protocol.lock().await.try_recv().is_err());

    // With no host actions, scrolling must still reveal the last viewer.
    frame.controller(SpatialAction::Back).await;
    let client = remote::party::test_client(&mut frame.state);
    let mut guest = client.view().current.clone().unwrap();
    guest.sequence += 1;
    guest.revision += 1;
    guest.code = None;
    guest.shared = false;
    guest.members[0].host = false;
    guest.members[1].host = true;
    guest.members.last_mut().unwrap().health = PartyHealth::BestEffort;
    for member in &mut guest.members {
        member.can_host = false;
    }
    client.step(
        PartyInput::Received {
            event: PartyEvent::Changed { snapshot: guest },
        },
        3,
    );
    frame.layout_tick().await;
    assert!(remote::controller::is_open(&frame.state));
    frame.assert_native_action_visible(&Id::from("party-open"));
    frame.click_input_control(Id::from("party-open")).await;
    frame.layout_tick().await;
    let last_viewer = Id::from(format!("party-screen-{last}"));
    for _ in 0..16 {
        frame
            .controller(SpatialAction::Move(SpatialDirection::Down))
            .await;
        frame.layout_tick().await;
        if frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == last_viewer)
        {
            break;
        }
    }
    assert!(
        frame
            .measurement()
            .nodes
            .iter()
            .any(|n| n.focused && n.id == last_viewer)
    );
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&last_viewer);
    capture(&mut frame, "party-guest.png");
    assert!(protocol.lock().await.try_recv().is_err());

    // A remote user must be able to leave a series drill-down, even after
    // the episode page has replaced the original private search results.
    use ferrex_remote_core::party::{
        PartyCatalog, PartyChoice, PartyPage, PartyResult,
    };
    let focused = |frame: &mut Frame, id: &'static str| {
        let id = Id::from(id);
        frame.assert_native_action_visible(&id);
        assert!(
            frame
                .measurement()
                .nodes
                .iter()
                .any(|n| n.focused && n.id == id),
            "{id:?} expected, focused {:?}",
            frame
                .measurement()
                .nodes
                .iter()
                .rev()
                .find(|n| n.focused)
                .map(|n| &n.id)
        );
    };
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    assert!(!remote::party::is_open(&frame.state));
    frame.layout_tick().await;
    assert!(remote::controller::is_open(&frame.state));
    frame.assert_native_action_visible(&Id::from("party-open"));
    frame.click_input_control(Id::from("party-open")).await;
    frame.layout_tick().await;
    frame.assert_native_action_visible(&Id::from("party-queue"));
    frame.click_text("Queue · 12").await;
    frame.layout_tick().await;
    focused(&mut frame, "party-find");
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    focused(&mut frame, "party-letter-A");
    frame.controller(SpatialAction::Activate).await;
    frame.layout_tick().await;
    capture(&mut frame, "party-find.png");
    frame
        .controller(SpatialAction::Move(SpatialDirection::Up))
        .await;
    frame.layout_tick().await;
    focused(&mut frame, "party-search");
    frame.controller(SpatialAction::Activate).await;
    let series = Uuid::new_v4();
    for catalog in [
        PartyCatalog::Titles {
            query: Text::new("A").unwrap(),
        },
        PartyCatalog::Episodes { series },
    ] {
        let message = protocol.lock().await.try_recv();
        let Ok(ClientFrame::Intent {
            id,
            intent:
                Intent::Party {
                    request:
                        PartyRequest::Find {
                            catalog: request, ..
                        },
                },
        }) = message
        else {
            panic!("missing request for {catalog:?}, received {message:?}");
        };
        assert_eq!(request, catalog);
        let episodes = matches!(catalog, PartyCatalog::Episodes { .. });
        let item = PartyResult {
            choice: PartyChoice::Item {
                target: remote::party::test_client(&mut frame.state)
                    .view()
                    .current
                    .as_ref()
                    .unwrap()
                    .target()
                    .unwrap(),
            },
            title: Text::new("A movie").unwrap(),
        };
        let mut results = vec![item];
        if !episodes {
            results.push(PartyResult {
                choice: PartyChoice::Series { series },
                title: Text::new("A show").unwrap(),
            });
        }
        let event = PartyEvent::Results {
            request: id,
            page: PartyPage {
                catalog,
                offset: 0,
                more: false,
                results,
            },
        };
        frame.layout_tick().await;
        let task = frame.output(DomainMessage::Remote(Remote::Wire {
            received: std::time::Instant::now(),
            frame: ferrex_remote_core::wire::ServerFrame::Party(event),
        }));
        frame.drain(task).await;
        frame.layout_tick().await;
        focused(&mut frame, "party-result-0");
        if !episodes {
            frame
                .controller(SpatialAction::Move(SpatialDirection::Down))
                .await;
            frame.layout_tick().await;
            capture(&mut frame, "party-series.png");
            focused(&mut frame, "party-result-1");
            frame.controller(SpatialAction::Activate).await;
        }
    }
    for target in ["party-result-1", "party-search", "party-find"] {
        frame.controller(SpatialAction::Back).await;
        frame.layout_tick().await;
        if target == "party-result-1" {
            capture(&mut frame, "party-back.png");
        }
        focused(&mut frame, target);
    }
    assert!(protocol.lock().await.try_recv().is_err());
}

/// Everything that the desktop shows of a party, with the keyboard alone.
#[tokio::test]
async fn watch_party_pages_work_by_keyboard_on_the_desktop() {
    use crate::remote::{self, Message as Remote};
    use ferrex_remote_core::{
        party::{
            PartyCatalog, PartyChoice, PartyEvent, PartyPage, PartyRequest,
            PartyResult,
        },
        wire::{ClientFrame, Intent, ServerFrame, Text},
    };
    use uuid::Uuid;

    load_party_capture_fonts();
    // The text is larger in the smaller window, as if it were 667 by 467.
    for (name, size, scale) in [
        ("1440", Size::new(1440., 900.), 1.),
        ("1000-text-150", Size::new(1000., 700.), 1.5),
    ] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = size;
        frame.state.window_size = size;
        frame.state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        let task = frame.output(DomainMessage::Remote(Remote::Connected));
        frame.drain(task).await;
        let last = host_a_party(&mut frame.state);
        let protocol = remote::test_protocol_frames(&frame.state);
        let task = frame.output(DomainMessage::Remote(Remote::OpenController));
        frame.drain(task).await;
        frame.layout_tick().await;
        let capture = |frame: &mut Frame, page: &str| {
            if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
                let file = format!("party-desk-{page}-{name}.png");
                let dir = std::path::PathBuf::from(dir);
                frame.capture_native_root(&dir.join(file));
            }
        };
        let asked = async || {
            let mut frames = protocol.lock().await;
            let mut asked = Vec::new();
            while let Ok(frame) = frames.try_recv() {
                if let ClientFrame::Intent {
                    id,
                    intent: Intent::Party { request },
                } = frame
                {
                    asked.push((id, request));
                }
            }
            asked
        };

        frame.press("party-open").await;
        capture(&mut frame, "people");
        // The last screen lies far below the others.
        let host = format!("party-host-{last}");
        frame.press(host.clone()).await;
        frame.assert_focused("remote-close");
        capture(&mut frame, "question");
        frame.tap(Named::Escape).await;
        frame.assert_focused(host);
        assert!(asked().await.is_empty(), "nobody has become the host");
        frame.press("party-share").await;
        assert!(matches!(
            asked().await.as_slice(),
            [(_, PartyRequest::Share { shared: false, .. })]
        ));

        assert!(frame.scrolled_in("party-body") > 0.0);
        frame.press("party-queue").await;
        frame.assert_focused("party-find");
        assert_eq!(frame.scrolled_in("party-body"), 0.0, "another page");
        capture(&mut frame, "queue");
        frame
            .press(format!("party-entry-{}", Uuid::from_u128(12)))
            .await;
        capture(&mut frame, "queued");
        // The last one of the queue has nowhere further down to go.
        let nodes = frame.measurement().nodes;
        assert!(nodes.iter().any(|n| n.id == Id::from("party-earlier")));
        assert!(!nodes.iter().any(|n| n.id == Id::from("party-later")));
        frame.tap(Named::Escape).await;

        frame.press("party-find").await;
        frame.assert_focused_input_visible();
        frame.hardware_text("show").await;
        capture(&mut frame, "find");
        frame.tap(Named::Enter).await;
        let requests = asked().await;
        let Some((id, PartyRequest::Find { catalog, .. })) = requests.last()
        else {
            panic!("a search, and not {requests:?}");
        };
        let query = Text::new("show").unwrap();
        assert_eq!(*catalog, PartyCatalog::Titles { query });
        let found = |choice, title: &str| PartyResult {
            choice,
            title: Text::new(title).unwrap(),
        };
        let channel = Uuid::new_v4();
        let results = vec![
            found(
                PartyChoice::Channel {
                    channel,
                    revision: 1,
                },
                "A channel",
            ),
            found(PartyChoice::Series { series: channel }, "A show"),
        ];
        let event = PartyEvent::Results {
            request: *id,
            page: PartyPage {
                catalog: catalog.clone(),
                offset: 0,
                more: true,
                results,
            },
        };
        let task = frame.output(DomainMessage::Remote(Remote::Wire {
            received: std::time::Instant::now(),
            frame: ServerFrame::Party(event),
        }));
        frame.drain(task).await;
        frame.layout_tick().await;
        frame.assert_focused("party-result-0");
        capture(&mut frame, "results");
        frame.tap(Named::Enter).await;
        frame.assert_focused("party-add");
        capture(&mut frame, "choice");
        frame.tap(Named::Enter).await;
        assert!(matches!(
            asked().await.as_slice(),
            [(_, PartyRequest::Choose { play: false, .. })]
        ));
    }
}

#[tokio::test]
async fn playback_devices_split_add_move_and_remove_and_recheck_busy_screens() {
    use crate::remote::{self, Message as Remote};
    use ferrex_remote_core::{
        devices::{DeviceGroup, DeviceOperation, DeviceRouting},
        party::{PartyEvent, PartyHealth, PartyRequest},
        wire::*,
    };
    use uuid::Uuid;
    load_party_capture_fonts();
    for (mode, width, height, name) in [
        (crate::state::InterfaceMode::Desktop, 1280., 800., "desktop"),
        (crate::state::InterfaceMode::TenFoot, 1280., 720., "tv"),
        (crate::state::InterfaceMode::Desktop, 466., 690., "compact"),
    ] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = mode;
        state.content_access = None;
        remote::test_screen_name(&mut state, "Controls test");
        let frames = remote::test_protocol_frames(&state);
        let mut frame = Frame::new(Box::new(state)).await;
        frame.size = Size::new(width, height);
        frame.state.window_size = frame.size;

        let fixtures: Vec<ServerFrame> =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/remote/server-v1.json"
            )))
            .unwrap();
        let mut roster = fixtures
            .into_iter()
            .find_map(|f| {
                if let ServerFrame::Roster(r) = f {
                    Some(r)
                } else {
                    None
                }
            })
            .unwrap();
        let mut host = roster.devices[0].clone();
        host.display_name = Some(Text::new("Living room").unwrap());
        host.state.name = Text::new("Main test screen").unwrap();
        host.platform = Text::new("android-tv").unwrap();
        host.routing = Some(DeviceRouting {
            order_add: None,
            version: ferrex_remote_core::party::LISTED_VERSION,
            supported: true,
            group: None,
        });
        let session = host.state.session.as_mut().unwrap();
        session.duration_us = Some(6_540_000_000);
        session.timeline.position_us = 2_422_000_000;
        let source = session.id;
        let idle = |label: &str, platform: &str| {
            let mut d = host.clone();
            d.key.client_device_id = Uuid::new_v4();
            d.state.session = None;
            d.state.name = Text::new(label).unwrap();
            d.display_name = Some(Text::new(label).unwrap());
            d.platform = Text::new(platform).unwrap();
            d
        };
        let local = if mode.is_tenfoot() {
            idle("Cinema room", "tv")
        } else {
            idle("Studio Mac", "desktop")
        };
        let phone = idle("Pixel 9", "android-phone");
        let mut office = idle("Office monitor", "desktop");
        office.presence = Presence::Offline;
        roster.devices =
            vec![host.clone(), local.clone(), phone.clone(), office];
        let wire = |frame| Remote::Wire {
            received: std::time::Instant::now(),
            frame,
        };
        for message in [
            Remote::Connected,
            wire(ServerFrame::Welcome {
                you: local.key,
                boot_id: roster.boot_id,
                server_us: 1000,
                party_version: Some(ferrex_remote_core::party::LISTED_VERSION),
            }),
            wire(ServerFrame::Roster(roster.clone())),
            Remote::OpenController,
            Remote::FollowSession(source),
        ] {
            let task = frame.output(DomainMessage::Remote(message));
            frame.drain(task).await;
        }
        frame.layout_tick().await;
        let capture = |frame: &mut Frame, scene: &str| {
            if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
                frame.capture_native_root(
                    &std::path::PathBuf::from(dir)
                        .join(format!("devices-{scene}-{name}.png")),
                );
            }
        };
        capture(&mut frame, "playing");
        assert_eq!(
            remote::test_screen(&frame.state, "Main test screen")
                .unwrap()
                .key,
            host.key
        );
        assert!(
            remote::controller::switcher(
                &frame.state,
                remote::controller::Picker::Devices
            )
            .is_none()
        );
        if !mode.is_tenfoot() {
            frame.press("remote-up-next").await;
            frame.assert_focused("remote-queue-close");
            capture(&mut frame, "queue");
            frame.tap(Named::Escape).await;
        }
        let add =
            Id::from(format!("remote-add:{}", local.key.client_device_id));
        let move_to =
            Id::from(format!("remote-device:{}", local.key.client_device_id));
        let targets = frame.measurement();
        let rect = |id: &Id| {
            targets.nodes.iter().find(|n| n.id == *id).unwrap().bounds
        };
        assert!(rect(&add).intersection(&rect(&move_to)).is_none());
        assert!(
            !frame
                .text_bounds()
                .0
                .iter()
                .any(|(s, _)| s == "Office monitor")
        );
        frame.assert_native_action_visible(&Id::from("party-open"));
        if name == "compact" {
            frame.tab_to(&add).await;
            capture(&mut frame, "focus");
        } else {
            frame.assert_native_action_visible(&add);
            frame.assert_native_action_visible(&move_to);
        }
        if mode.is_tenfoot() {
            // Walk down through the summary and current screen. Both actions
            // on the next screen must be individually reachable and visible.
            let mut route = Vec::new();
            for _ in 0..10 {
                frame
                    .controller(SpatialAction::Move(SpatialDirection::Down))
                    .await;
                frame.layout_tick().await;
                let focus = frame
                    .measurement()
                    .nodes
                    .into_iter()
                    .find(|n| n.focused)
                    .expect("device panel focus")
                    .id;
                frame.assert_native_action_visible(&focus);
                route.push(focus.clone());
                if focus == move_to || focus == add {
                    break;
                }
            }
            if route.last() == Some(&move_to) {
                frame
                    .controller(SpatialAction::Move(SpatialDirection::Left))
                    .await;
                frame.layout_tick().await;
            }
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|n| n.focused && n.id == add),
                "Add must be reachable via the D-pad. Visited {route:?}"
            );
            frame.assert_native_action_visible(&add);
            capture(&mut frame, "focus");
            frame.controller(SpatialAction::Activate).await;
        } else {
            frame.click_input_control(add.clone()).await;
        }
        let next = async || {
            let mut rx = frames.lock().await;
            let mut intents = Vec::new();
            while let Ok(message) = rx.try_recv() {
                if let ClientFrame::Intent { id, intent } = message {
                    intents.push((id, intent));
                }
            }
            intents
        };
        let presses = next().await;
        assert!(
            matches!(&presses[..], [(_,Intent::Party{request:PartyRequest::Route{route}})]
            if route.action==DeviceOperation::Add && route.from==host.key && route.to==local.key)
        );
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::Party(PartyEvent::Routed {
                request: presses[0].0,
                room: Some(Uuid::new_v4()),
            }),
        )));
        frame.drain(task).await;
        frame.layout_tick().await;
        if name == "compact" {
            frame.tab_to(&move_to).await;
        }
        frame.click_input_control(move_to.clone()).await;
        let moves = next().await;
        assert!(
            matches!(&moves[..],[(_,Intent::Move{session,to,replace:false})] if *session==source && *to==local.key)
        );
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::IntentStatus {
                id: moves[0].0,
                status: Status::Done,
            },
        )));
        frame.drain(task).await;

        // Confirmation belongs to one exact session and title only.
        let mut occupied = host.state.session.clone().unwrap();
        occupied.id = SessionId(Uuid::new_v4());
        occupied.rendering = Rendering::Paused;
        roster.rev += 1;
        roster.devices[1].state.session = Some(occupied);
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::Roster(roster.clone()),
        )));
        frame.drain(task).await;
        frame.layout_tick().await;
        // This device now reports its own solo playback too. Switching
        // controls is a read-only operation until a transport is pressed.
        if !mode.is_tenfoot() {
            use remote::controller::PlaybackInput;
            let presented = roster.devices[1].state.session.as_ref().unwrap();
            let other = presented.id;
            let delayed = Remote::Playback(PlaybackInput::Command {
                device: local.key,
                expected: presented.into(),
                action: Action::Play,
            });

            frame.press("remote-switch").await;
            frame.layout_tick().await;
            capture(&mut frame, "chooser");
            frame.tap(Named::Home).await;
            frame.tap(Named::Enter).await;
            frame.layout_tick().await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                other
            );
            assert!(next().await.is_empty());
            // The selected playback survives unrelated roster updates and
            // remains selectable when the two sessions show the same item.
            let mut reversed = roster.clone();
            reversed.rev += 1;
            reversed.devices.reverse();
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(reversed),
            )));
            frame.drain(task).await;
            frame.layout_tick().await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                other
            );
            // Between an album and an inserted movie the renderer can
            // report one empty frame. Never operate the other player.
            let mut between = roster.clone();
            between.rev += 2;
            between.devices[1].state.session = None;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(between),
            )));
            frame.drain(task).await;
            assert!(
                remote::controller::followed_session(&frame.state).is_none()
            );
            let mut next_cut = roster.clone();
            next_cut.rev += 3;
            next_cut.devices[1].state.session.as_mut().unwrap().item.id =
                Uuid::new_v4();
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(next_cut),
            )));
            frame.drain(task).await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                other
            );
            let mut stale = roster.clone();
            stale.devices[1].state.session = None;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(stale),
            )));
            frame.drain(task).await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                other
            );
            frame.press("remote-switch").await;
            frame.tap(Named::End).await;
            frame.tap(Named::Enter).await;
            frame.layout_tick().await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                source
            );
            let task = frame.output(DomainMessage::Remote(delayed));
            frame.drain(task).await;
            assert!(
                next().await.is_empty(),
                "an old button must not control either session"
            );
            // The chosen host can also report a gap. The compact bar
            // must not silently offer the local renderer's Play button.
            let mut opening = roster.clone();
            opening.rev += 4;
            opening.devices[0].state.session = None;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(opening),
            )));
            frame.drain(task).await;
            assert!(
                remote::controller::followed_session(&frame.state).is_none()
            );
            assert!(remote::controller::remote_strip(&frame.state).is_some());
            assert!(
                remote::controller::selection_deadline(&frame.state).is_some()
            );
            assert!(next().await.is_empty());
            let mut changing_here = roster.clone();
            changing_here.rev += 5;
            changing_here.devices[1].state.session = None;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(changing_here),
            )));
            frame.drain(task).await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                source
            );
            assert!(remote::controller::remote_strip(&frame.state).is_some());
            assert!(
                remote::controller::switcher(
                    &frame.state,
                    remote::controller::Picker::Bar
                )
                .is_none()
            );
            assert!(
                remote::controller::selection_deadline(&frame.state).is_none()
            );
            assert!(next().await.is_empty());
            // Close the Devices dialog on an idle desktop. The explicit
            // remote selection remains accessible until dismissed.
            frame.press("remote-close").await;
            frame.layout_tick().await;
            assert!(!remote::controller::is_open(&frame.state));
            frame.assert_native_action_visible(&Id::from(
                "playing-remote-toggle",
            ));
            frame
                .assert_native_action_visible(&Id::from("playing-remote-hide"));
            capture(&mut frame, "remote-bar");
            frame.press("playing-remote-hide").await;
            frame.layout_tick().await;
            assert!(remote::controller::remote_strip(&frame.state).is_none());
            assert!(next().await.is_empty());
            let task =
                frame.output(DomainMessage::Remote(Remote::OpenController));
            frame.drain(task).await;
            roster.rev += 6;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(roster.clone()),
            )));
            frame.drain(task).await;
            frame.layout_tick().await;
            frame.press("remote-switch").await;
            frame.tap(Named::End).await;
            frame.tap(Named::Enter).await;
            frame.layout_tick().await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                source
            );
        } else {
            frame.press("remote-switch").await;
            frame.layout_tick().await;
            capture(&mut frame, "chooser");
            frame
                .press(format!(
                    "playback-source-{}",
                    local.key.client_device_id
                ))
                .await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                roster.devices[1].state.session.as_ref().unwrap().id
            );
            frame.press("remote-switch").await;
            frame.controller(SpatialAction::Back).await;
            frame.layout_tick().await;
            assert!(remote::controller::is_open(&frame.state));
            frame.press("remote-switch").await;
            frame
                .press(format!("playback-source-{}", host.key.client_device_id))
                .await;
            assert_eq!(
                remote::controller::followed_session(&frame.state)
                    .unwrap()
                    .id,
                source
            );
            assert!(next().await.is_empty());
        }
        capture(&mut frame, "occupied");
        // The screen has one action more now, and still room for each.
        let now = frame.measurement();
        let last = now.nodes.iter().find(|n| n.id == move_to).unwrap();
        assert_eq!(last.bounds.width, rect(&move_to).width);
        if name == "compact" {
            frame.tab_to(&add).await;
        }
        frame.click_input_control(add.clone()).await;
        frame.layout_tick().await;
        frame.assert_native_action_visible(&Id::from("remote-confirm"));
        assert!(next().await.is_empty());
        capture(&mut frame, "replace");
        roster.rev += 1;
        roster.devices[1].state.session.as_mut().unwrap().item.id =
            Uuid::new_v4();
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::Roster(roster.clone()),
        )));
        frame.drain(task).await;
        let task = frame.output(DomainMessage::Remote(Remote::ConfirmRoute));
        frame.drain(task).await;
        assert!(
            next().await.is_empty(),
            "a stale confirmation must not touch new playback"
        );
        let task =
            frame.output(DomainMessage::Remote(Remote::FollowSession(source)));
        frame.drain(task).await;
        let room = Uuid::new_v4();
        roster.rev += 1;
        roster.devices[1] = local.clone();
        for index in [0, 2] {
            roster.devices[index].routing.as_mut().unwrap().group =
                Some(DeviceGroup {
                    transport: None,
                    required_version:
                        ferrex_remote_core::devices::DEVICES_VERSION,
                    room,
                    member: Uuid::new_v4(),
                    occurrence: Some(room),
                    title: Some(Text::new("The Last Observatory").unwrap()),
                    playing: true,
                    health: PartyHealth::Ready,
                    host: index == 0,
                    screens: 2,
                    removable: true,
                });
        }
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::Roster(roster.clone()),
        )));
        frame.drain(task).await;
        frame.layout_tick().await;
        if !mode.is_tenfoot() {
            use ferrex_remote_core::devices::{
                GroupTransport, PlaybackSourceId,
            };
            use remote::controller::{Picker, PlaybackInput};
            // Two rooms can have the same media, title and even occurrence.
            // The old room command cannot be redirected to the new one.
            let mut second = roster.devices[0]
                .routing
                .as_ref()
                .unwrap()
                .group
                .clone()
                .unwrap();
            let other = Uuid::new_v4();
            second.room = other;
            second.member = Uuid::new_v4();
            second.transport = Some(GroupTransport {
                revision: 11,
                timeline: host.state.session.as_ref().unwrap().timeline,
                duration_us: Some(6_540_000_000),
            });
            roster.devices[1].routing.as_mut().unwrap().group = Some(second);
            roster.rev += 1;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(roster.clone()),
            )));
            frame.drain(task).await;
            frame.layout_tick().await;
            frame.press("remote-switch").await;
            let pick = Remote::Playback(PlaybackInput::Pick {
                picker: Picker::Devices,
                id: PlaybackSourceId::Group { room: other },
                source: local.key,
            });
            let task = frame.output(DomainMessage::Remote(pick));
            frame.drain(task).await;
            frame.layout_tick().await;
            assert!(
                remote::controller::test_device_controls(&frame.state, true)
                    .active
            );
            let elsewhere =
                remote::controller::test_device_controls(&frame.state, false);
            assert!(
                !elsewhere.active
                    && elsewhere.add.is_none()
                    && elsewhere.remove.is_none()
            );
            assert!(next().await.is_empty());
            frame.press("remote-toggle").await;
            assert!(
                matches!(&next().await[..],[(_,Intent::Party{request:PartyRequest::GroupControl{room:target,screen,revision:11,..}})] if *target==other && *screen==local.key)
            );
            roster.devices[1].routing.as_mut().unwrap().group = None;
            roster.rev += 1;
            let task = frame.output(DomainMessage::Remote(wire(
                ServerFrame::Roster(roster.clone()),
            )));
            frame.drain(task).await;
            frame.layout_tick().await;
            assert!(
                remote::controller::switcher(&frame.state, Picker::Devices)
                    .is_none()
            );
        }
        capture(&mut frame, "together");
        let remove =
            Id::from(format!("remote-remove:{}", host.key.client_device_id));
        if !mode.is_tenfoot() {
            frame.tab_to(&remove).await;
        }
        frame.assert_native_action_visible(&remove);
        let alternate =
            Id::from(format!("remote-select:{}", phone.key.client_device_id));
        if !mode.is_tenfoot() {
            frame.tab_to(&alternate).await;
        }
        frame.assert_native_action_visible(&alternate);
        frame.click_input_control(alternate).await;
        frame.layout_tick().await;
        assert!(
            frame
                .text_bounds()
                .0
                .iter()
                .any(|(s, _)| s.contains("from Pixel 9")),
            "Move must name the chosen screen"
        );
        // A grouped Move must name the chosen screen and leave controls on
        // its replacement, even when another screen in the room is the host.
        if mode.is_tenfoot() {
            for _ in 0..10 {
                let focus = frame
                    .measurement()
                    .nodes
                    .into_iter()
                    .find(|n| n.focused)
                    .map(|n| n.id);
                if focus.as_ref() == Some(&move_to) {
                    break;
                }
                let direction = if focus.as_ref() == Some(&add) {
                    SpatialDirection::Right
                } else {
                    SpatialDirection::Down
                };
                frame.controller(SpatialAction::Move(direction)).await;
                frame.layout_tick().await;
            }
            assert!(
                frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|n| n.id == move_to && n.focused)
            );
        } else {
            frame.tab_to(&move_to).await;
        }
        frame.assert_native_action_visible(&move_to);
        capture(&mut frame, "destination");
        frame.click_input_control(move_to.clone()).await;
        let grouped = next().await;
        assert!(
            matches!(&grouped[..],[(_,Intent::Party{request:PartyRequest::Route{route}})]
            if route.action==DeviceOperation::Move && route.from==phone.key && route.to==local.key)
        );
        // Another device can report an update after the hub acknowledges
        // Move, before the destination is present in the chosen group.
        roster.rev += 1;
        let mut interim = roster.clone();
        let mut unrelated = roster.devices[2]
            .routing
            .as_ref()
            .unwrap()
            .group
            .clone()
            .unwrap();
        unrelated.room = Uuid::new_v4();
        unrelated.member = Uuid::new_v4();
        interim.devices[1].routing.as_mut().unwrap().group = Some(unrelated);
        let mut member = roster.devices[2]
            .routing
            .as_mut()
            .unwrap()
            .group
            .take()
            .unwrap();
        member.member = Uuid::new_v4();
        roster.devices[1].routing.as_mut().unwrap().group = Some(member);
        roster.rev += 1;
        for received in [
            ServerFrame::Party(PartyEvent::Routed {
                request: grouped[0].0,
                room: roster.devices[1]
                    .routing
                    .as_ref()
                    .unwrap()
                    .group
                    .as_ref()
                    .map(|g| g.room),
            }),
            ServerFrame::Roster(interim),
        ] {
            let task = frame.output(DomainMessage::Remote(wire(received)));
            frame.drain(task).await;
        }
        assert!(
            !remote::controller::test_device_controls(&frame.state, true)
                .active,
            "an unrelated room temporarily on the destination cannot capture the controls"
        );
        let task = frame.output(DomainMessage::Remote(wire(
            ServerFrame::Roster(roster.clone()),
        )));
        frame.drain(task).await;
        frame.layout_tick().await;
        let from =
            format!("from {}", local.display_name.as_ref().unwrap().as_str());
        assert!(
            frame.text_bounds().0.iter().any(|(s, _)| s.contains(&from)),
            "Move must follow the new screen"
        );
        if mode.is_tenfoot() {
            for _ in 0..10 {
                if frame
                    .measurement()
                    .nodes
                    .iter()
                    .any(|n| n.id == remove && n.focused)
                {
                    break;
                }
                frame
                    .controller(SpatialAction::Move(SpatialDirection::Down))
                    .await;
                frame.layout_tick().await;
            }
            frame.assert_native_action_visible(&remove);
        } else {
            frame.tab_to(&remove).await;
        }
        frame.click_input_control(remove).await;
        let removal = next().await;
        assert!(
            matches!(&removal[..],[(_,Intent::Party{request:PartyRequest::Route{route}})]
                if route.action==DeviceOperation::Remove && route.to==host.key)
        );
        // At the end of a film the roster stays useful. No screen should
        // advertise a playback action until the next session starts.
        roster.rev += 1;
        for device in &mut roster.devices {
            device.routing.as_mut().unwrap().group = None;
            device.state.session = None;
        }
        let last = Id::from(format!(
            "remote-inspect:{}",
            roster.devices[3].key.client_device_id
        ));
        for received in [
            ServerFrame::Party(PartyEvent::Routed {
                request: removal[0].0,
                room: None,
            }),
            ServerFrame::Roster(roster),
        ] {
            let task = frame.output(DomainMessage::Remote(wire(received)));
            frame.drain(task).await;
        }
        frame.layout_tick().await;
        let offline = Id::from("remote-offline");
        assert!(
            !frame
                .measurement()
                .nodes
                .iter()
                .any(|n| n.id == last || n.id == add || n.id == move_to)
        );
        frame.tab_to(&offline).await;
        frame.click_input_control(offline).await;
        frame.layout_tick().await;
        frame.tab_to(&last).await;
        frame.click_input_control(last.clone()).await;
        frame.layout_tick().await;
        frame.assert_native_action_visible(&last);
        capture(&mut frame, "offline");
        assert!(next().await.is_empty());
    }
}
