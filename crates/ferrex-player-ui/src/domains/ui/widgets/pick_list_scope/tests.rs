use crate::{
    common::messages::DomainMessage,
    domains::{
        settings::{SettingsSection, sections::theme::background},
        ui::{
            messages::UiMessage,
            settings_ui::{SettingsUiMessage, keyboard as settings_keyboard},
            shell_ui::UiShellMessage,
            types::ViewState,
            update::update_ui,
            views::settings,
            windows::WindowKind,
        },
    },
    state::State,
};
use futures::StreamExt;
use iced::{
    Event, Point, Rectangle, Size, Vector,
    advanced::{
        renderer::Headless,
        widget::{Id, Operation, operation},
    },
    event::Status,
    keyboard::{Key, key::Named},
    mouse,
};
use iced_runtime::{UserInterface, user_interface::Cache};
use iced_test::Selector;
use std::collections::VecDeque;

struct Frame {
    state: Box<State>,
    renderer: iced::Renderer,
    cache: Cache,
    size: Size,
}
fn view(state: &State) -> iced::Element<'_, DomainMessage> {
    let page = iced::widget::column![
        crate::domains::ui::views::header::view_header(state)
            .map(DomainMessage::Ui),
        settings::view(state).map(DomainMessage::Ui),
    ]
    .height(iced::Length::Fill)
    .into();
    if let Some(modal) =
        crate::domains::ui::views::admin::view_library_maintenance_confirmation(
            state,
        )
    {
        iced::widget::stack![page, modal.map(DomainMessage::Ui)].into()
    } else {
        page
    }
}
#[derive(Default)]
struct Scrolls(Vec<(Option<Id>, Vector)>);
impl Operation for Scrolls {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id.is_some() {
            self.0.push((id.cloned(), translation));
        }
    }
}
impl Frame {
    async fn new(section: SettingsSection, size: Size, scale: f32) -> Self {
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            let path =
                std::path::PathBuf::from(std::env::var_os(name).unwrap());
            assert!(
                path.starts_with(std::env::temp_dir())
                    && path != std::env::temp_dir()
            );
        }
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.window_size = size;
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        let design = state.domains.ui.state.size_provider.design.clone();
        state.domains.ui.state.size_provider =
            crate::infra::design_tokens::SizeProvider::new(
                state.domains.ui.state.scaling_context,
            );
        if let Some(design) = design {
            state.domains.ui.state.size_provider = state
                .domains
                .ui
                .state
                .size_provider
                .clone()
                .with_design(design);
        }
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.settings.current_section = section;
        let current = state.domains.ui.state.view.clone();
        crate::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, current],
        );
        iced::advanced::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../design/assets/fonts/Inter.ttf"
                ))
                .into(),
            );
        let renderer = <iced::Renderer as Headless>::new(
            iced::Font::with_name("Inter"),
            iced::Pixels(16.0),
            None,
        )
        .await
        .unwrap();
        Self {
            state,
            renderer,
            cache: Cache::default(),
            size,
        }
    }
    fn point(&mut self, id: &str) -> Option<Point> {
        let mut ui = UserInterface::build(
            view(&self.state),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut finder = Id::from(id.to_owned()).find();
        ui.operate(&self.renderer, &mut operation::black_box(&mut finder));
        let operation::Outcome::Some(target) = finder.finish() else {
            panic!("production dropdown {id}")
        };
        let point = target
            .unwrap()
            .visible_bounds()
            .map(|bounds| bounds.center());
        self.cache = ui.into_cache();
        point
    }
    fn event(
        &mut self,
        events: &[Event],
        cursor: mouse::Cursor,
    ) -> (Vec<Status>, Vec<DomainMessage>) {
        let mut ui = UserInterface::build(
            view(&self.state),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = vec![];
        let (_, statuses) = ui.update(
            events,
            cursor,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        (statuses, messages)
    }
    fn open(&mut self, id: &str) {
        let mut point = self.point(id);
        for _ in 0..8 {
            if point.is_some() {
                break;
            }
            self.event(
                &[Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -160.0 },
                })],
                mouse::Cursor::Available(Point::new(
                    self.size.width * 0.7,
                    self.size.height * 0.5,
                )),
            );
            point = self.point(id);
        }
        let (_, messages) = self.event(
            &iced_test::simulator::click().collect::<Vec<_>>(),
            mouse::Cursor::Available(
                point.expect("actual dropdown must be reachable"),
            ),
        );
        assert!(
            messages.is_empty(),
            "opening a menu changes no setting: {messages:?}"
        );
    }
    fn scrolls(&mut self) -> Vec<(Option<Id>, Vector)> {
        let mut ui = UserInterface::build(
            view(&self.state),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut scrolls = Scrolls::default();
        ui.operate(&self.renderer, &mut scrolls);
        self.cache = ui.into_cache();
        scrolls.0
    }
    fn escape(&mut self, repeat: bool) -> (Event, Status) {
        let mut event =
            iced_test::simulator::press_key(Key::Named(Named::Escape), None);
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
            repeat: value,
            ..
        }) = &mut event
        {
            *value = repeat;
        }
        let (statuses, messages) = self
            .event(std::slice::from_ref(&event), mouse::Cursor::Unavailable);
        assert!(
            messages.is_empty(),
            "menu dismissal changes no setting: {messages:?}"
        );
        assert_eq!(statuses.len(), 1);
        (event, statuses[0])
    }

    fn window(&self) -> iced::window::Id {
        self.state.windows.get(WindowKind::Main).unwrap()
    }

    fn route_escape(
        &self,
        event: Event,
        status: Status,
        window: iced::window::Id,
    ) -> Option<DomainMessage> {
        settings_keyboard::owner(&self.state).and_then(|owner| {
            settings_keyboard::ignored_escape_window(event, status, window)
                .and_then(|window| {
                    settings_keyboard::escape_for_owner(owner, window)
                })
        })
    }

    async fn dispatch(&mut self, messages: Vec<DomainMessage>) -> usize {
        let mut messages = VecDeque::from(messages);
        let mut backs = 0;
        while let Some(message) = messages.pop_front() {
            let DomainMessage::Ui(message) = message else {
                assert!(
                    matches!(message, DomainMessage::Focus(_)),
                    "unexpected effect: {message:?}"
                );
                continue;
            };
            let back = matches!(
                &message,
                UiMessage::Shell(UiShellMessage::NavigateBack)
            );
            assert!(
                back || matches!(
                    &message,
                    UiMessage::Settings(
                        SettingsUiMessage::Escape(_)
                            | SettingsUiMessage::HideLibraryMaintenanceConfirm
                            | SettingsUiMessage::Workspace(
                                crate::domains::settings::workspace::Message::Cancel
                            )
                    )
                ),
                "Escape must cancel or return, never execute a settings action: {message:?}"
            );
            let result = update_ui(&mut self.state, message);
            if back {
                // The real Back reducer ran; restoration tasks are outside this keyboard check.
                backs += 1;
                continue;
            }
            if let Some(mut output) =
                iced_runtime::task::into_stream(result.task)
            {
                while let Some(action) = output.next().await {
                    if let iced_runtime::Action::Output(message) = action {
                        messages.push_back(message);
                    }
                }
            }
        }
        backs
    }

    async fn routed_escape(&mut self, repeat: bool) -> (Status, usize) {
        let mut event =
            iced_test::simulator::press_key(Key::Named(Named::Escape), None);
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
            repeat: value,
            ..
        }) = &mut event
        {
            *value = repeat;
        }
        let (statuses, mut messages) = self
            .event(std::slice::from_ref(&event), mouse::Cursor::Unavailable);
        let status = statuses[0];
        if let Some(message) = self.route_escape(event, status, self.window()) {
            messages.push(message);
        }
        (status, self.dispatch(messages).await)
    }

    fn release_escape(&mut self) {
        self.event(
            &[iced_test::simulator::release_key(Key::Named(Named::Escape))],
            mouse::Cursor::Unavailable,
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_dismisses_menu_before_exact_parent_back()
 {
    let mut frame =
        Frame::new(SettingsSection::Display, Size::new(1440.0, 900.0), 1.0)
            .await;
    let original = frame.state.domains.settings.display.detail_poster_quality;
    frame.open("settings-dropdown:Posters on a film's page");
    let scrolls = frame.scrolls();
    let window = frame.window();
    let (event, status) = frame.escape(false);
    assert_eq!(status, Status::Captured);
    assert!(frame.route_escape(event, status, window).is_none());
    assert_eq!(
        frame.scrolls(),
        scrolls,
        "menu dismissal preserves the actual page scroll tree"
    );
    assert_eq!(
        frame.state.domains.settings.display.detail_poster_quality,
        original
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(
        (frame.state.domains.ui.state.navigation.depth() as usize - 1),
        1
    );
    let (event, status) = frame.escape(true);
    assert!(
        frame.route_escape(event, status, window).is_none(),
        "holding the dismissal key cannot navigate behind the menu"
    );
    frame.event(
        &[iced_test::simulator::release_key(Key::Named(Named::Escape))],
        mouse::Cursor::Unavailable,
    );
    let (event, status) = frame.escape(false);
    assert_eq!(
        status,
        Status::Ignored,
        "closed native dropdown yields normal page Back"
    );
    let message = frame
        .route_escape(event, status, window)
        .expect("shared Settings page shortcut remains active");
    let backs = frame.dispatch(vec![message]).await;
    assert_eq!(backs, 1);
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    assert!(frame.state.domains.ui.state.navigation.depth() == 1);
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_in_large_and_small_windows() {
    let target = "settings-dropdown:Posters in lists";
    for (size, scale) in [
        (Size::new(1440.0, 900.0), 1.0),
        // The rail shows only its signs, and controls lie below their names.
        (Size::new(960.0, 540.0), 2.0),
    ] {
        let mut frame = Frame::new(SettingsSection::Display, size, scale).await;
        let original =
            frame.state.domains.settings.display.library_poster_quality;
        frame.open(target);
        let scrolls = frame.scrolls();
        assert_eq!(frame.routed_escape(false).await, (Status::Captured, 0));
        assert_eq!(frame.scrolls(), scrolls);
        assert_eq!(frame.routed_escape(true).await.1, 0);
        assert_eq!(
            frame.state.domains.settings.display.library_poster_quality,
            original
        );
        assert_eq!(
            frame.state.domains.settings.current_section,
            SettingsSection::Display
        );
        assert_eq!(
            (frame.state.domains.ui.state.navigation.depth() as usize - 1),
            1
        );
        frame.release_escape();
        assert_eq!(frame.routed_escape(false).await, (Status::Ignored, 1));
        assert!(matches!(
            frame.state.domains.ui.state.view,
            ViewState::Library
        ));
        assert!(frame.state.domains.ui.state.navigation.depth() == 1);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_confirmation_keeps_draft_before_page_back()
 {
    use crate::domains::settings::workspace::{Action, Draft, Route};
    let mut frame =
        Frame::new(SettingsSection::Display, Size::new(1440.0, 900.0), 1.0)
            .await;
    let mut draft = Draft::default();
    draft
        .fields
        .insert("display_name".into(), "Keep this edit".into());
    frame
        .state
        .domains
        .settings
        .workspace
        .drafts
        .insert(Route::Profile, draft);
    let (event, status) = frame.escape(false);
    let queued = frame.route_escape(event, status, frame.window()).unwrap();
    frame.state.domains.settings.workspace.confirm = Some(Action::Save);
    assert_eq!(frame.dispatch(vec![queued]).await, 0);
    assert!(
        frame.state.domains.settings.workspace.confirm.is_some(),
        "queued page Escape cannot dismiss a newly opened child"
    );
    frame.release_escape();

    assert_eq!(frame.routed_escape(false).await, (Status::Captured, 0));
    assert!(frame.state.domains.settings.workspace.confirm.is_none());
    assert_eq!(
        frame.state.domains.settings.workspace.drafts[&Route::Profile]
            .text("display_name"),
        "Keep this edit"
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(
        (frame.state.domains.ui.state.navigation.depth() as usize - 1),
        1
    );

    frame.release_escape();
    assert_eq!(frame.routed_escape(false).await, (Status::Ignored, 1));
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    assert_eq!(
        frame.state.domains.settings.workspace.drafts[&Route::Profile]
            .text("display_name"),
        "Keep this edit"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_maintenance_cancels_before_page_back()
{
    let mut frame =
        Frame::new(SettingsSection::Display, Size::new(1440.0, 900.0), 1.0)
            .await;
    frame
        .state
        .domains
        .ui
        .state
        .library_maintenance_confirmation =
        Some(crate::domains::ui::LibraryMaintenanceAction::ClearAllData);
    assert_eq!(frame.routed_escape(false).await.1, 0);
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_none()
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(
        (frame.state.domains.ui.state.navigation.depth() as usize - 1),
        1
    );
    assert_eq!(frame.routed_escape(true).await.1, 0);
    frame.release_escape();
    assert_eq!(frame.routed_escape(false).await, (Status::Ignored, 1));
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_form_opens_and_closes_without_moving_the_page() {
    let mut frame =
        Frame::new(SettingsSection::Security, Size::new(960.0, 540.0), 2.0)
            .await;
    let page = Point::new(frame.size.width * 0.7, frame.size.height * 0.5);
    let wheel = mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -160.0 },
    };
    frame.event(&[Event::Mouse(wheel)], mouse::Cursor::Available(page));
    let before = frame.scrolls();
    assert!(before.iter().any(|(_, moved)| moved.y > 0.0));
    for open in [true, false] {
        frame
            .state
            .domains
            .settings
            .security
            .showing_password_change = open;
        assert_eq!(frame.scrolls(), before, "open: {open}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_escape_leaves_without_the_new_background() {
    let mut frame =
        Frame::new(SettingsSection::Theme, Size::new(1440.0, 900.0), 1.0).await;
    let (source, pair) = crate::infra::background::tests::fixture();
    frame.state.background.loaded = true;
    frame.state.background.selected_source = Some(source);
    frame.state.background.selected = pair;
    drop(background::update(
        &mut frame.state,
        background::Message::Regenerate,
    ));
    drop(background::update(
        &mut frame.state,
        background::Message::SetHue(14564),
    ));
    let hue = frame.state.background.hue;

    // Holding the key down does nothing. Only a press leaves.
    assert_eq!(frame.routed_escape(true).await.1, 0);
    assert!(frame.state.background.candidate.is_some());
    frame.release_escape();
    assert_eq!(frame.routed_escape(false).await.1, 1);
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    assert!(frame.state.background.candidate.is_none());
    assert_eq!(frame.state.background.hue, hue);
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_rejects_other_and_replaced_windows() {
    let mut frame =
        Frame::new(SettingsSection::Display, Size::new(1440.0, 900.0), 1.0)
            .await;
    let owner = frame.window();
    assert!(
        settings_keyboard::ignored_escape_window(
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(30.0, 40.0)
            }),
            Status::Ignored,
            owner,
        )
        .is_none(),
        "pointer events never enter the Settings subscription stream"
    );
    let other = iced::window::Id::unique();
    frame.state.windows.set(WindowKind::Search, other);
    let (event, status) = frame.escape(false);
    assert_eq!(status, Status::Ignored);
    assert!(frame.route_escape(event.clone(), status, other).is_none());
    assert_eq!(
        frame
            .dispatch(vec![DomainMessage::Ui(
                SettingsUiMessage::Escape(other).into()
            )])
            .await,
        0
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(
        (frame.state.domains.ui.state.navigation.depth() as usize - 1),
        1
    );

    let queued = frame.route_escape(event, status, owner).unwrap();
    frame
        .state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    assert_eq!(frame.dispatch(vec![queued]).await, 0);
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(
        (frame.state.domains.ui.state.navigation.depth() as usize - 1),
        1
    );
}
