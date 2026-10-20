use crate::{
    common::messages::DomainMessage,
    domains::{
        settings::{SettingsSection, sections::theme::background},
        ui::{
            messages::UiMessage,
            shell_ui::{UiShellMessage, update_shell_ui},
            types::ViewState,
            views::settings::view_unified_settings,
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

struct Frame {
    state: Box<State>,
    renderer: iced::Renderer,
    cache: Cache,
    size: Size,
}
fn view(state: &State) -> iced::Element<'_, DomainMessage> {
    iced::widget::column![
        crate::domains::ui::views::header::view_header(state)
            .map(DomainMessage::Ui),
        view_unified_settings(state).map(DomainMessage::Ui),
    ]
    .height(iced::Length::Fill)
    .into()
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
        state.domains.ui.state.navigation_history = vec![ViewState::Library];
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
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_dismisses_menu_before_exact_parent_back()
 {
    let mut frame =
        Frame::new(SettingsSection::Theme, Size::new(1440.0, 900.0), 1.0).await;
    let original_harmony =
        frame.state.domains.settings.theme.accent_color.harmony_mode;
    frame.open("settings-dropdown:Color Harmony");
    let scrolls = frame.scrolls();
    let window = iced::window::Id::unique();
    let (event, status) = frame.escape(false);
    assert_eq!(status, Status::Captured);
    assert!(background::escape_key_event(event, status, window).is_none());
    assert_eq!(
        frame.scrolls(),
        scrolls,
        "menu dismissal preserves the actual page scroll tree"
    );
    assert_eq!(
        frame.state.domains.settings.theme.accent_color.harmony_mode,
        original_harmony
    );
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert_eq!(frame.state.domains.ui.state.navigation_history.len(), 1);
    let (event, status) = frame.escape(true);
    assert!(
        background::escape_key_event(event, status, window).is_none(),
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
    let message = background::escape_key_event(event, status, window)
        .expect("original page shortcut remains active");
    let DomainMessage::Ui(UiMessage::Settings(
        crate::domains::ui::settings_ui::SettingsUiMessage::Background(message),
    )) = message
    else {
        panic!("existing appearance shortcut")
    };
    let mut output = iced_runtime::task::into_stream(
        background::update(&mut frame.state, message).task,
    )
    .unwrap();
    let mut backs = 0;
    while let Some(action) = output.next().await {
        let iced_runtime::Action::Output(DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::NavigateBack,
        ))) = action
        else {
            panic!("one original Back effect")
        };
        backs += 1;
        drop(update_shell_ui(
            &mut frame.state,
            UiShellMessage::NavigateBack,
        ));
    }
    assert_eq!(backs, 1);
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    assert!(frame.state.domains.ui.state.navigation_history.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn native_settings_dropdown_escape_shared_quality_and_compact_selector() {
    for (size, scale, target) in [
        (
            Size::new(1440.0, 900.0),
            1.0,
            "settings-dropdown:Library Grid",
        ),
        (Size::new(960.0, 540.0), 2.0, "settings-section-selector"),
    ] {
        let mut frame = Frame::new(SettingsSection::Display, size, scale).await;
        let original =
            frame.state.domains.settings.display.library_poster_quality;
        frame.open(target);
        let scrolls = frame.scrolls();
        assert_eq!(frame.escape(false).1, Status::Captured);
        assert_eq!(frame.scrolls(), scrolls);
        assert_eq!(frame.escape(false).1, Status::Ignored);
        assert_eq!(
            frame.state.domains.settings.display.library_poster_quality,
            original
        );
        assert_eq!(
            frame.state.domains.settings.current_section,
            SettingsSection::Display
        );
        assert_eq!(frame.state.domains.ui.state.navigation_history.len(), 1);
    }
}
