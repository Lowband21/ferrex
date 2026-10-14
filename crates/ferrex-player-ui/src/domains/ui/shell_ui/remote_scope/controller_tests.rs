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
        views::tenfoot::{access, search, settings},
        windows::WindowKind,
    },
    infra::design_tokens::{ScalingContext, SizeProvider},
};
use futures::StreamExt;
use iced::{Font, Pixels, advanced::renderer::Headless, widget::container};

struct Frame {
    state: Box<State>,
    renderer: Renderer,
    tree: Tree,
    size: Size,
    cached_settings_focus: Option<crate::common::focus::SemanticFocusState>,
    endpoint: Option<String>,
}
fn view(state: &State) -> Element<'_, DomainMessage> {
    let content = if !state.is_authenticated || access::server_editing(state) {
        access::view(state)
    } else if state.domains.search.state.presentation.is_open() {
        super::search(state, search::view(state))
    } else {
        // Actual nonzero shell header/content layout, not an origin-zero leaf.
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
    fn output(
        &mut self,
        mut message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        loop {
            match message {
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
                    let task = crate::domains::ui::update::update_ui(
                        &mut self.state,
                        message,
                    )
                    .task;
                    input_focus::synchronize(&mut self.state);
                    super::super::search_keyboard::synchronize(&mut self.state);
                    tenfoot::synchronize_controller(&mut self.state);
                    return task;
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
                        other => panic!("unhandled selected effect {other:?}"),
                    }
                }
            }
        }
    }
    async fn controller(&mut self, action: SpatialAction) {
        let binding = tenfoot::controller_binding(&self.state)
            .expect("active native main window");
        let task = tenfoot::update(
            &mut self.state,
            Message::GamepadInput {
                window: binding.window,
                generation: binding.generation,
                epoch: binding.epoch,
                action,
                repeat: false,
            },
        )
        .task;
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
    assert!((clipped.height - target.bounds.height).abs() < 0.1);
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
    assert!(
        target.regions.iter().any(|region| region.bounds.y > 0.0),
        "actual root shell supplies a nonzero scroll viewport origin"
    );
    frame.assert_control_visible(&input_focus::reveal_id(&key));
    assert!(frame.state.domains.ui.state.tenfoot_shell.settings.scroll_y > 0.0);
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
    assert_eq!(
        frame.endpoint.as_deref(),
        Some(original_endpoint.as_str()),
        "retired editor callback cannot replace a reopened draft"
    );
}

#[tokio::test]
#[ignore = "requires fresh isolated XDG paths and refused loopback endpoint9"]
async fn completion_unavailable_server_retry_keeps_unknown_status_and_current_endpoint_fences()
 {
    use crate::common::focus::SemanticFocusKey;
    use crate::domains::auth::{
        messages::{AuthMessage, SetupField},
        types::AuthenticationFlow,
    };
    use crate::state::InterfaceMode;
    use ferrex_player_api::auth::SetupStatus;
    use ferrex_player_api::services::api::ApiService;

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
    // Only its original setup GET runs; no registration/login/media write.
    let mut frame = Frame::new(Box::new(State::new_with_interface_mode(
        "http://127.0.0.1:9".into(),
        InterfaceMode::TenFoot,
    )))
    .await;
    let endpoint = frame.state.endpoint.generation;
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::CheckSetupStatus),
    );
    frame.drain(task).await;
    assert!(matches!(
        frame.state.domains.auth.state.auth_flow,
        AuthenticationFlow::SetupStatusUnavailable
    ));
    assert!(frame.state.domains.auth.state.setup_status_failed);
    assert!(
        !frame.state.is_authenticated
            && frame.state.domains.auth.state.user_permissions.is_none()
    );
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
        matches!(
            frame.state.domains.auth.state.auth_flow,
            AuthenticationFlow::SetupStatusUnavailable
        ),
        "the current native Retry runs the original refused read, never fabricating setup"
    );
    assert_eq!(frame.state.server_url, "http://127.0.0.1:9");
    assert_eq!(frame.state.endpoint.generation, endpoint);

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
    assert_eq!(frame.state.endpoint.generation, endpoint);
    assert!(frame.state.domains.auth.state.setup_status_failed);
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

    let positive = SetupStatus {
        needs_setup: true,
        ..Default::default()
    };
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::EndpointScoped {
            generation: uuid::Uuid::new_v4(),
            message: Box::new(DomainMessage::Auth(
                AuthMessage::SetupStatusChecked(positive.clone()),
            )),
        },
    );
    frame.drain(task).await;
    assert!(
        matches!(
            frame.state.domains.auth.state.auth_flow,
            AuthenticationFlow::SetupStatusUnavailable
        ),
        "an obsolete endpoint's status cannot diagnose this one"
    );

    // Separately supply an acknowledged status fixture to test preservation of
    // known current-endpoint facts/draft when its next actual read fails.
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::SetupStatusChecked(positive.clone())),
    );
    frame.drain(task).await;
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::UpdateSetupField(
            SetupField::Username("Retained setup draft".into()),
        )),
    );
    frame.drain(task).await;
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::CheckSetupStatus),
    );
    frame.drain(task).await;
    assert!(frame.state.domains.auth.state.setup_status_failed);
    assert!(
        matches!(&frame.state.domains.auth.state.auth_flow, AuthenticationFlow::FirstRunSetup { username, loading: false, .. } if username == "Retained setup draft")
    );
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::SetupStatusChecked(positive)),
    );
    frame.drain(task).await;
    assert!(!frame.state.domains.auth.state.setup_status_failed);
    assert!(
        matches!(&frame.state.domains.auth.state.auth_flow, AuthenticationFlow::FirstRunSetup { username, .. } if username == "Retained setup draft")
    );

    // Reuse the existing TestApiService's account data only. The current
    // ordinary factory/service remains unchanged on refused endpoint9.
    let known_user =
        ferrex_player_api::testing::TestApiService::new("http://127.0.0.1:9")
            .fetch_current_user()
            .await
            .unwrap();
    let known_user_id = known_user.id;
    frame.state.domains.auth.state.auth_flow =
        AuthenticationFlow::CheckingDevice { user: known_user };
    let task = crate::update::update(
        &mut frame.state,
        DomainMessage::Auth(AuthMessage::CheckSetupStatus),
    );
    frame.drain(task).await;
    assert!(frame.state.domains.auth.state.setup_status_failed);
    assert!(
        matches!(&frame.state.domains.auth.state.auth_flow, AuthenticationFlow::CheckingDevice { user } if user.id == known_user_id),
        "a failed setup probe keeps the already selected current-endpoint account"
    );
}
