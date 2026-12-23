//! Native component fixture, distinct from a completed Discover journey.
//! Uses production panel/control primitives and the pinned Iced input renderer.
use super::*;
use crate::{
    domains::ui::views::components::primitives::{
        ControlRole, ControlState, ControlStyle, PinnedPanel,
    },
    infra::design_tokens::{ScalingContext, SizeProvider},
};
use iced::{
    Color, Element, Event as InputEvent, Length, Point, Rectangle, Renderer,
    Vector,
    advanced::{
        mouse,
        renderer::Headless,
        widget::{Id, Operation, operation},
    },
    widget::{button, column, container, row, scrollable, text, text_input},
};
use iced_test::{
    core::{clipboard, renderer},
    runtime::{UserInterface, user_interface},
};

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Action(&'static str),
    Note(String),
}

const NOTE: &str =
    "Keep the sense of wonder. Less threat; room for stranger connections.";
const TARGET: &str = "Spirited Away — the journey through an unfamiliar world and the people who help us find our way home";

fn fixture(
    sizes: &SizeProvider,
    control_focus: bool,
) -> Element<'static, Message> {
    let controls = ControlStyle::new(sizes).contextual();
    let control = |label, selected, focused| {
        button(text(label).size(sizes.font.body))
            .on_press(Message::Action(label))
            .padding([sizes.spacing.sm, sizes.spacing.md])
            .width(Length::Fill)
            .style(controls.button(
                ControlRole::Secondary,
                ControlState { selected, focused },
            ))
    };
    let header = container(
        column![
            text("Refine").size(sizes.font.title),
            text(TARGET)
                .size(sizes.font.body)
                .color(Color::from_rgb8(179, 192, 194)),
        ]
        .spacing(sizes.spacing.sm),
    )
    .id("primitive-header");
    let body = column![
        text("Apply to").size(sizes.font.caption),
        row![control("This title", false, false), control("Remaining", true, false)].spacing(sizes.spacing.xs),
        text("Atmosphere").size(sizes.font.body),
        row![control("Less", false, false), control("Keep", true, false), control("More", false, control_focus)].spacing(sizes.spacing.xs),
        text("Note").size(sizes.font.caption),
        text_input("Optional note", NOTE).id("primitive-note").size(sizes.font.body).padding(sizes.spacing.sm).on_input(Message::Note),
        text("Connection").size(sizes.font.body_lg),
        text("A world reached through a child's unfamiliar journey. Preserve the unexpected encounters and the feeling that ordinary places might open into something extraordinary.").size(sizes.font.body),
        text("The characters can be uncertain without losing their warmth. Let quieter discoveries sit beside the more spectacular moments, and leave room for a surprising alternative.").size(sizes.font.body),
        control("Reconsider this direction", false, false),
    ].spacing(sizes.spacing.md);
    let footer = container(
        row![
            container(control("Cancel", false, false))
                .id("primitive-cancel")
                .width(Length::Fill),
            container(
                button(text("Apply").size(sizes.font.body))
                    .width(Length::Fill)
                    .padding([sizes.spacing.sm, sizes.spacing.md])
                    // Intentionally no handler: verify real disabled input, even with
                    // stale domain focus and selection supplied to presentation.
                    .style(controls.button(
                        ControlRole::Primary,
                        ControlState {
                            focused: true,
                            selected: true
                        }
                    ))
            )
            .id("primitive-disabled")
            .width(Length::Fill),
        ]
        .spacing(sizes.spacing.sm),
    )
    .id("primitive-footer");
    container(
        container(
            PinnedPanel::new(
                scrollable(body)
                    .id("primitive-body")
                    .spacing(sizes.spacing.sm)
                    .height(Length::Shrink),
                footer,
            )
            .header(header)
            .spacing(sizes.spacing.md),
        )
        .padding(sizes.spacing.lg)
        .width(sizes.scale(430.0))
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(47, 42, 55).into()),
            text_color: Some(Color::from_rgb8(242, 242, 235)),
            border: iced::Border {
                color: Color::from_rgb8(104, 87, 106),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }),
    )
    .padding(sizes.spacing.md)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .style(|_| container::Style {
        background: Some(Color::from_rgb8(10, 17, 23).into()),
        ..Default::default()
    })
    .into()
}

#[derive(Default)]
struct Probe {
    header: Option<Rectangle>,
    footer: Option<Rectangle>,
    cancel: Option<Rectangle>,
    disabled: Option<Rectangle>,
    note: Option<Rectangle>,
    focused: bool,
    body: Option<Rectangle>,
    scroll_y: f32,
}
impl Operation for Probe {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        for (name, target) in [
            ("primitive-header", &mut self.header),
            ("primitive-footer", &mut self.footer),
            ("primitive-cancel", &mut self.cancel),
            ("primitive-disabled", &mut self.disabled),
        ] {
            if id == Some(&Id::new(name)) {
                *target = Some(bounds);
            }
        }
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&Id::new("primitive-note")) {
            self.note = Some(bounds);
            self.focused = state.is_focused();
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&Id::new("primitive-body")) {
            self.body = Some(bounds);
            self.scroll_y = translation.y;
        }
    }
}
fn probe(
    ui: &mut UserInterface<'_, Message, Theme, Renderer>,
    renderer: &Renderer,
) -> Probe {
    let mut probe = Probe::default();
    ui.operate(renderer, &mut probe);
    probe
}
fn send(
    ui: &mut UserInterface<'_, Message, Theme, Renderer>,
    renderer: &mut Renderer,
    events: Vec<InputEvent>,
    cursor: Point,
) -> Vec<Message> {
    let mut messages = vec![];
    ui.update(
        &events,
        mouse::Cursor::Available(cursor),
        renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    messages
}
fn click(
    ui: &mut UserInterface<'_, Message, Theme, Renderer>,
    renderer: &mut Renderer,
    at: Point,
) -> Vec<Message> {
    send(ui, renderer, iced_test::simulator::click().collect(), at)
}
fn capture(
    ui: &mut UserInterface<'_, Message, Theme, Renderer>,
    renderer: &mut Renderer,
    path: &Path,
    bounds: Size,
    density: f32,
    cursor: mouse::Cursor,
) {
    let background = Color::from_rgb8(10, 17, 23);
    let mut rgba = vec![];
    let physical = iced::Size::new(
        (bounds.width * density) as u32,
        (bounds.height * density) as u32,
    );
    for _ in 0..3 {
        ui.update(
            &[InputEvent::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            renderer,
            &Theme::Dark,
            &renderer::Style {
                text_color: Color::from_rgb8(242, 242, 235),
            },
            cursor,
        );
        rgba = <Renderer as Headless>::screenshot(
            renderer, physical, density, background,
        );
    }
    write_png(path, &window::Screenshot::new(rgba, physical, density)).unwrap();
}

#[test]
#[ignore = "requires native WGPU renderer; captures real component input and resize"]
fn native_panel_control_resize_and_disabled_input() {
    let evidence = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit isolated capture directory"),
    );
    fs::create_dir_all(&evidence).unwrap();
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .expect("native renderer required");
    let mut receipts = vec![];
    for (name, scale) in [("desktop", 1.0), ("large", 1.5)] {
        let sizes =
            SizeProvider::new(ScalingContext::default().with_user_scale(scale));
        let mut ui = UserInterface::build(
            fixture(&sizes, false),
            Size::new(1280.0, 1000.0),
            user_interface::Cache::default(),
            &mut renderer,
        );
        let p = probe(&mut ui, &renderer);
        assert!(
            click(&mut ui, &mut renderer, p.note.unwrap().center()).is_empty()
        );
        assert!(probe(&mut ui, &renderer).focused);
        // Same widget tree, renderer and focused text input across all bounds.
        for (layout, bounds, density) in [
            ("balanced", Size::new(1280.0, 1000.0), 1.0),
            ("short", Size::new(740.0, 540.0), 1.0),
            ("expansive", Size::new(2560.0, 1440.0), 1.0),
            ("density-2", Size::new(1280.0, 900.0), 2.0),
        ] {
            ui = ui.relayout(bounds, &mut renderer);
            let p = probe(&mut ui, &renderer);
            assert!(p.focused, "note focus lost at {name}/{layout}");
            let header = p.header.unwrap();
            let footer = p.footer.unwrap();
            let body = p.body.unwrap();
            assert!(
                header.y >= 0.0 && header.y + header.height <= body.y + 0.5
            );
            assert!(body.y + body.height <= footer.y + 0.5);
            assert!(
                footer.y + footer.height <= bounds.height,
                "footer unreachable at {name}/{layout}"
            );
            let path = evidence.join(format!("{name}-{layout}.png"));
            capture(
                &mut ui,
                &mut renderer,
                &path,
                bounds,
                density,
                mouse::Cursor::Unavailable,
            );
            receipts.push(serde_json::json!({"capture":path,"logical":[bounds.width,bounds.height],"raster_scale":density,"user_scale":scale,"footer":[footer.x,footer.y,footer.width,footer.height],"note_focus_before_pointer":true}));
            assert!(
                click(&mut ui, &mut renderer, p.disabled.unwrap().center())
                    .is_empty(),
                "disabled Apply emitted a message"
            );
            // Disabled click can legitimately blur the note. Focus it through
            // Iced's normal operation before the next resize.
            ui.operate(
                &renderer,
                &mut operation::focusable::focus::<()>(Id::new(
                    "primitive-note",
                )),
            );
        }
        ui = ui.relayout(Size::new(740.0, 540.0), &mut renderer);
        let p = probe(&mut ui, &renderer);
        let at = p.body.unwrap().center();
        send(
            &mut ui,
            &mut renderer,
            vec![InputEvent::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -1000.0 },
            })],
            at,
        );
        let scrolled = probe(&mut ui, &renderer);
        assert!(
            scrolled.scroll_y > 0.0,
            "body must scroll while footer remains pinned"
        );
        ui = ui.relayout(Size::new(800.0, 580.0), &mut renderer);
        let resized = probe(&mut ui, &renderer);
        assert!(
            resized.scroll_y > 0.0,
            "resize discarded the body scroll state"
        );
        let messages = send(
            &mut ui,
            &mut renderer,
            iced_test::simulator::typewrite("!").collect(),
            Point::ORIGIN,
        );
        assert!(
            messages.iter().any(
                |m| matches!(m, Message::Note(value) if value.replace('!', "") == NOTE && value.len() == NOTE.len() + 1)
            ),
            "focused text input stopped receiving keyboard events after resize"
        );
        let cancel = resized.cancel.unwrap().center();
        capture(
            &mut ui,
            &mut renderer,
            &evidence.join(format!("{name}-scrolled-hover.png")),
            Size::new(800.0, 580.0),
            1.0,
            mouse::Cursor::Available(cancel),
        );
        assert_eq!(
            click(&mut ui, &mut renderer, cancel),
            vec![Message::Action("Cancel")]
        );
        drop(ui);
        // Separate appearance sample: one caller-focused control, no focused
        // text input. Do not depict two competing keyboard focus owners.
        let bounds = Size::new(1280.0, 1000.0);
        let mut appearance = UserInterface::build(
            fixture(&sizes, true),
            bounds,
            user_interface::Cache::default(),
            &mut renderer,
        );
        capture(
            &mut appearance,
            &mut renderer,
            &evidence.join(format!("{name}-control-states.png")),
            bounds,
            1.0,
            mouse::Cursor::Unavailable,
        );
    }
    fs::write(evidence.join("primitive-input-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "captures":receipts,
        "verified":["measured header/body/footer stay disjoint", "footer pointer action remains reachable", "disabled primary emits no action even with stale selected/focus flags", "same native widget tree retains input focus and nonzero body scroll across resize", "keyboard note input still delivered after resize", "hover, selection and explicit control focus rendered independently"],
        "boundary":"Authored primitive fixture; control focus is caller-provided. Production keyboard routing is checked separately through the Save adoption journey. Raster density is offscreen WGPU, not physical monitor/device acceptance. No artwork cache or service is constructed. Primitives have no motion."
    })).unwrap()).unwrap();
}

// Observe the unchanged production controller while keeping one input renderer
// and widget cache for every step in a journey. The stock screenshot method
// consumes Emulator's cache, so captures use a separate, persistent renderer.
struct SaveProgram<P> {
    inner: P,
    observed: std::cell::RefCell<
        crate::domains::ui::collection_save::CollectionSaveState,
    >,
}
impl<P> Program for SaveProgram<P>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
{
    type State = State;
    type Message = DomainMessage;
    type Theme = Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;
    fn name() -> &'static str {
        "native_save_primitive_adoption"
    }
    fn settings(&self) -> iced::Settings {
        self.inner.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.inner.window()
    }
    fn boot(&self) -> (State, iced::Task<DomainMessage>) {
        self.inner.boot()
    }
    fn presets(&self) -> &[Preset<State, DomainMessage>] {
        self.inner.presets()
    }
    fn subscription(&self, state: &State) -> iced::Subscription<DomainMessage> {
        self.inner.subscription(state)
    }
    fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
        self.inner.theme(state, window)
    }
    fn style(
        &self,
        state: &State,
        theme: &Theme,
    ) -> iced_test::core::theme::Style {
        self.inner.style(state, theme)
    }
    fn scale_factor(&self, state: &State, window: window::Id) -> f32 {
        self.inner.scale_factor(state, window)
    }
    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> Element<'a, DomainMessage, Theme, Self::Renderer> {
        self.inner.view(state, window)
    }
    fn update(
        &self,
        state: &mut State,
        message: DomainMessage,
    ) -> iced::Task<DomainMessage> {
        let task = self.inner.update(state, message);
        *self.observed.borrow_mut() =
            state.domains.ui.state.collection_save.clone();
        task
    }
}

/// Bound both ready waits and settling. No mutation is intercepted or fabricated.
fn pump<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    ready_required: bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ready = !ready_required;
    // A live player has periodic subscriptions. Bound the settling window
    // from Ready, otherwise a regular clock tick can defer it forever.
    let mut settle_until = Instant::now() + Duration::from_millis(150);
    loop {
        assert!(
            Instant::now() < deadline,
            "native fixture event pump timed out"
        );
        match receiver.try_recv() {
            Ok(Event::Action(action)) => {
                emulator.perform(program, action);
            }
            Ok(Event::Failed(instruction)) => {
                panic!("native input failed: {instruction}")
            }
            Ok(Event::Ready) if !ready => {
                ready = true;
                settle_until = Instant::now() + Duration::from_millis(150);
            }
            Ok(Event::Ready) => {}
            Err(_) if ready && Instant::now() >= settle_until => break,
            Err(_) => thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn save_input<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    instruction: &str,
) {
    eprintln!("[native-primitives] input {instruction}");
    emulator.run(program, iced_test::Instruction::parse(instruction).unwrap());
    pump(emulator, program, receiver, true);
}

fn capture_renderer<P: Program>(program: &P) -> P::Renderer {
    let settings = program.settings();
    executor::block_on(P::Renderer::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .unwrap()
}

fn save_capture<P>(
    emulator: &Emulator<P>,
    program: &P,
    renderer: &mut P::Renderer,
    output: &Path,
    size: Size,
) where
    P: Program<Theme = Theme> + 'static,
{
    eprintln!("[native-primitives] capture {}", output.display());
    let theme = emulator.theme(program).unwrap();
    // application_with_presets uses the theme's default appearance.
    let style = iced_test::core::theme::Base::base(&theme);
    let mut ui = UserInterface::build(
        emulator.view(program),
        size,
        user_interface::Cache::default(),
        renderer,
    );
    let mut rgba = vec![];
    let physical = Size::new(size.width as u32, size.height as u32);
    for frame in 0..4 {
        ui.update(
            &[InputEvent::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            renderer,
            &theme,
            &renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = renderer.screenshot(physical, 1.0, style.background_color);
        if frame < 3 {
            thread::sleep(Duration::from_millis(200));
        }
    }
    write_png(output, &window::Screenshot::new(rgba, physical, 1.0)).unwrap();
}

fn save_journey(
    mut state: State,
    api: &crate::infra::testing::stubs::TestApiService,
    size: Size,
    evidence: &Path,
    short: bool,
) -> State {
    use crate::domains::ui::collection_save::{
        CollectionSaveFocus, LayerState, SaveActionKind, SavePhase,
    };
    let target = match state.domains.ui.state.view {
        crate::domains::ui::types::ViewState::MovieDetail {
            movie_id, ..
        } => ferrex_model::MediaID::Movie(movie_id),
        _ => panic!("the adoption fixture must retain its detail caller"),
    };
    state.windows = crate::domains::ui::windows::WindowManager::default();
    let observed =
        std::cell::RefCell::new(state.domains.ui.state.collection_save.clone());
    let retained = std::cell::RefCell::new(Some(state));
    let preset = iced::Preset::new("NativeSavePrimitives", move || {
        (retained.borrow_mut().take().unwrap(), iced::Task::none())
    });
    let program = SaveProgram {
        inner: app::application_with_presets(
            AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
            vec![preset],
        ),
        observed,
    };
    let settings = program.settings();
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in settings.fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    eprintln!(
        "[native-primitives] create {} session",
        if short { "short" } else { "balanced" }
    );
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        program.presets().first(),
    )
    .unwrap();
    pump(&mut emulator, &program, &mut receiver, true);
    emulator.update(
        &program,
        DomainMessage::Ui(
            UiShellMessage::MainWindowOpened(window::Id::unique()).into(),
        ),
    );
    emulator.update(
        &program,
        DomainMessage::Ui(WindowUiMessage::WindowResized(size).into()),
    );
    pump(&mut emulator, &program, &mut receiver, false);
    let mut renderer = capture_renderer(&program);
    macro_rules! input {
        ($text:expr) => {
            save_input(&mut emulator, &program, &mut receiver, $text)
        };
    }
    macro_rules! shot {
        ($name:expr) => {
            save_capture(
                &emulator,
                &program,
                &mut renderer,
                &evidence.join($name),
                size,
            )
        };
    }
    if short {
        // Isolate modal small-window behavior from the detail entry layout.
        // Route its real Open message; loading, grant checks and all subsequent
        // keyboard/pointer input remain production behavior.
        emulator.update(&program, DomainMessage::Ui(crate::domains::ui::collection_save::CollectionSaveMessage::Open(target).into()));
        pump(&mut emulator, &program, &mut receiver, false);
        assert_eq!(
            program.observed.borrow().state(),
            Some(LayerState::Choosing)
        );
        shot!("07-production-short-long-destinations.png");
        input!("type enter");
        for _ in 0..5 {
            input!("type tab");
        }
        assert_eq!(
            program.observed.borrow().focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit))
        );
        assert_eq!(api.collection_add_attempts(), 0);
        shot!("08-production-short-focus.png");
        input!("click \"Close\"");
        assert!(!program.observed.borrow().visible);
        shot!("09-production-short-close.png");
    } else {
        shot!("00-detail-entry.png");
        input!("click \"Save to collection\"");
        assert_eq!(
            program.observed.borrow().state(),
            Some(LayerState::Choosing)
        );
        assert_eq!(api.collection_add_attempts(), 0);
        shot!("01-production-chooser.png");
        input!("type enter");
        shot!("01b-production-selected.png");
        input!("type tab");
        shot!("01c-production-submit-focus.png");
        input!("type enter");
        assert_eq!(program.observed.borrow().outcome(), Some(SavePhase::Done));
        assert_eq!(api.collection_add_attempts(), 1);
        shot!("02-production-saved.png");
        let undo = format!(
            "click \"Undo saving {}\"",
            program.observed.borrow().title().unwrap_or_default()
        );
        input!(&undo);
        assert_eq!(program.observed.borrow().outcome(), Some(SavePhase::Done));
        shot!("03-production-undo.png");
        input!("click \"Close\"");
        assert!(!program.observed.borrow().visible);
        shot!("04-production-close.png");
        api.lose_next_collection_add_response();
        input!("click \"Save to collection\"");
        // After a definitive removal the controller opens a new chooser.
        // Select the destination again before exercising a lost response.
        assert_eq!(
            program.observed.borrow().state(),
            Some(LayerState::Choosing)
        );
        input!("type enter");
        let submit = {
            let save = program.observed.borrow();
            format!(
                "click \"Save {} → {}\"",
                save.title().unwrap_or_default(),
                save.destination_title().unwrap()
            )
        };
        input!(&submit);
        assert_eq!(program.observed.borrow().outcome(), Some(SavePhase::Done));
        assert_eq!(
            api.collection_add_attempts(),
            2,
            "uncertain acknowledgement must not resubmit"
        );
        assert!(!program.observed.borrow().can_undo());
        shot!("05-production-readback.png");
        input!("type escape");
        assert!(!program.observed.borrow().visible);
        shot!("06-production-escape.png");
    }
    emulator.into_state().0
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_production_save_panel_journey() {
    production_save_fixture(false);
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_production_save_panel_short() {
    production_save_fixture(true);
}

fn production_save_fixture(short: bool) {
    use crate::infra::{
        services::api::ApiService, testing::stubs::TestApiService,
    };
    use ferrex_core::api::types::collections::{
        GetCollectionDetailRequest, ListCollectionsRequest,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = std::sync::Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = crate::app::presets::save_fixture(
        &config,
        api.clone(),
        PlayerScenario::DesktopMovieDetail,
    );
    let origin = format!("{:?}", state.domains.ui.state.view);
    let history = (state.domains.ui.state.navigation.depth() as usize - 1);
    if short {
        let list = executor::block_on(
            api.list_collections(ListCollectionsRequest::default()),
        )
        .unwrap();
        let original = executor::block_on(api.get_collection_detail(
            list.collections[0].identity.id,
            GetCollectionDetailRequest::default(),
        ))
        .unwrap();
        for index in 0..6 {
            let mut detail = original.collection.clone();
            detail.summary.identity =
            ferrex_core::api::types::collections::CollectionIdentity::for_id(
                ferrex_core::api::types::collections::CollectionId::new(),
            );
            detail.summary.title = format!(
                "{index} · Quietly unsettling journeys across unfamiliar places with people who do not quite belong"
            );
            api.upsert_collection(detail, vec![]);
        }
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::default().with_user_scale(1.5));
    }
    let size = if short {
        Size::new(740.0, 540.0)
    } else {
        Size::new(1280.0, 900.0)
    };
    state = save_journey(state, &api, size, &evidence, short);

    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        history
    );
    fs::write(evidence.join("production-save-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "verified": if short {
            vec!["long destinations at 150 percent and 740x540", "native Tab reveals measured Submit without submitting", "pointer Close remains reachable and preserves detail caller/history"]
        } else {
            vec!["production root detail pointer entry", "Tab/Enter selection and acknowledged Save", "pointer Undo and Close", "same-operation uncertain readback without resubmission or Undo claim", "Escape preserves detail caller/history"]
        },
        "entry": if short { "production Open message; this case does not claim short-window detail-entry usability" } else { "actual detail button pointer input" },
        "services":"isolated in-memory TestApiService with aligned final actor and content grant; no production account or model",
        "renderer":"separate processes for balanced and short cases, one native input renderer and retained widget cache per case; a separate persistent WGPU capture renderer draws the same production root. Continuous widget-tree resize is proved separately by primitive fixture",
        "boundary":"No live-server, physical display, phone/TV or general Discovery journey acceptance."
    })).unwrap()).unwrap();
}

#[test]
#[ignore = "native alignment/r4 specimen; explicit isolated capture directory"]
fn native_alignment_and_poster_radius_preview() {
    use crate::{
        domains::ui::views::{
            grid::cards::{PosterCardLayout, movie_reference_card_with_layout},
            header::view_header,
        },
        infra::{
            constants::layout::calculations::ScaledLayout,
            shader_widgets::poster::{Poster, PosterFace},
        },
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let source: ferrex_design::DesignBundle =
        serde_json::from_str(include_str!("../../../../design/tokens.json"))
            .unwrap();
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(iced_aw::ICED_AW_FONT_BYTES.into());
    let handle = crate::infra::design_preview::atmosphere::fixture_image(
        include_bytes!(
            "../../../../design/assets/curated-cinema-001/stalker/poster.jpg"
        ),
        500,
    )
    .unwrap();
    for scale in [1.0, 1.5] {
        let mut design =
            source.resolve(ferrex_design::Platform::Desktop).unwrap();
        design
            .dimensions
            .insert("media.poster.cornerRadius".into(), 4.0);
        design
            .dimensions
            .insert("preview.header.contentInset".into(), 48.0);
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::default().with_user_scale(scale))
                .with_design(std::sync::Arc::new(design.clone()));
        let header = view_header(&state).map(|_| Message::Action("header"));
        let mut specimens = row![].spacing(24.0 * scale);
        for (index, width) in [128.0, 192.0, 250.0].into_iter().enumerate() {
            design.dimensions.insert("poster.width".into(), width);
            design
                .dimensions
                .insert("poster.height".into(), width * 1.5);
            let layout = ScaledLayout::with_design(scale, 24.0, Some(&design));
            let front: Element<'_, crate::domains::ui::messages::UiMessage> =
                Poster::new(handle.clone(), Some(100 + index as u64))
                    .width(layout.poster_width)
                    .height(layout.poster_height)
                    .radius(layout.corner_radius)
                    .hover_scale_enabled(false)
                    .into();
            let back: Element<'_, crate::domains::ui::messages::UiMessage> =
                Poster::new(handle.clone(), Some(200 + index as u64))
                    .width(layout.poster_width)
                    .height(layout.poster_height)
                    .radius(layout.corner_radius)
                    .face(PosterFace::Back)
                    .rotation_y(std::f32::consts::PI)
                    .hover_scale_enabled(false)
                    .into();
            let fallback = movie_reference_card_with_layout(
                &state,
                ferrex_core::player_prelude::MovieID(uuid::Uuid::from_u128(
                    1000 + index as u128,
                )),
                false,
                false,
                None,
                None,
                PosterCardLayout {
                    geometry: layout,
                    caption: false,
                },
            );
            specimens = specimens.push(
                column![
                    text(format!("{width} · front / back / unavailable"))
                        .size(14.0 * scale)
                        .height(40.0 * scale),
                    front.map(|_| Message::Action("front")),
                    back.map(|_| Message::Action("back")),
                    fallback.map(|_| Message::Action("fallback"))
                ]
                .spacing(16.0 * scale)
                .width(layout.poster_width),
            );
        }
        let bounds = Size::new(1440.0 * scale, 1500.0 * scale);
        let element = column![
            header,
            container(specimens).padding([24.0 * scale, 48.0 * scale])
        ];
        let mut ui = UserInterface::build(
            element,
            bounds,
            user_interface::Cache::default(),
            &mut renderer,
        );
        capture(
            &mut ui,
            &mut renderer,
            &evidence.join(format!("alignment-r4-{scale}.png")),
            bounds,
            1.0,
            mouse::Cursor::Unavailable,
        );
    }
}

struct MarkerProbe {
    id: Id,
    bounds: Option<Rectangle>,
}
impl Operation for MarkerProbe {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.id) {
            self.bounds = Some(bounds);
        }
    }
}
fn marker_bounds(
    ui: &mut UserInterface<'_, Message, Theme, Renderer>,
    renderer: &Renderer,
    id: &str,
) -> Rectangle {
    let mut probe = MarkerProbe {
        id: Id::from(id.to_owned()),
        bounds: None,
    };
    ui.operate(renderer, &mut probe);
    probe.bounds.expect("marker target must exist")
}

#[test]
#[ignore = "native quiet-marker state/input matrix with isolated captures"]
fn native_quiet_marker_state_and_input_matrix() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let effective = crate::infra::theme::accent::accent();
    let mut receipts = Vec::new();
    for (accent_name, accent) in [
        ("effective", effective),
        ("custom-amber", Color::from_rgb8(230, 170, 75)),
    ] {
        for scale in [1.0, 1.5] {
            let source: ferrex_design::DesignBundle = serde_json::from_str(
                include_str!("../../../../design/tokens.json"),
            )
            .unwrap();
            let mut design =
                source.resolve(ferrex_design::Platform::Desktop).unwrap();
            design
                .numbers
                .insert("preview.controls.quietMarkers".into(), 1.0);
            let sizes = SizeProvider::new(
                ScalingContext::default().with_user_scale(scale),
            );
            let mut state = State::new("http://127.0.0.1:9".into());
            state.domains.ui.state.size_provider =
                sizes.clone().with_design(std::sync::Arc::new(design));
            let header = crate::domains::ui::views::header::view_header(&state)
                .map(|_| Message::Action("header"));
            let mut matrix = column![text(format!("Quiet markers · {accent_name} · text scale {scale}")).size(sizes.font.title), text("Header uses the existing effective preference; matrix uses the named caller accent.").size(sizes.font.caption), header].spacing(12.0 * scale);
            for (index, (label, selected, focused, enabled)) in [
                ("Idle", false, false, true),
                ("Hover", false, false, true),
                ("Selected", true, false, true),
                ("Focus", false, true, true),
                ("Selected + focus", true, true, true),
                ("Disabled (stale flags)", true, true, false),
            ]
            .into_iter()
            .enumerate()
            {
                let control_state = ControlState { selected, focused };
                matrix = matrix.push(
                    row![
                        text(label).size(sizes.font.body).width(220.0 * scale),
                        ControlStyle::quiet_navigation(
                            "Browse",
                            format!("nav-{index}"),
                            enabled.then_some(Message::Action("navigate")),
                            control_state,
                            &sizes,
                            accent
                        ),
                        ControlStyle::quiet_choice(
                            "Keep this choice",
                            format!("choice-{index}"),
                            enabled.then_some(Message::Action("choose")),
                            control_state,
                            &sizes,
                            accent
                        ),
                        ControlStyle::quiet_choice(
                            "Independent",
                            format!("trailing-{index}"),
                            Some(Message::Action("trailing")),
                            ControlState::default(),
                            &sizes,
                            accent
                        ),
                    ]
                    .spacing(24.0 * scale)
                    .align_y(iced::Alignment::Center),
                );
            }
            let bounds = Size::new(1250.0 * scale, 760.0 * scale);
            let mut ui = UserInterface::build(
                container(matrix).padding(24.0 * scale),
                bounds,
                user_interface::Cache::default(),
                &mut renderer,
            );
            let hover = marker_bounds(&mut ui, &renderer, "nav-1");
            capture(
                &mut ui,
                &mut renderer,
                &evidence
                    .join(format!("quiet-markers-{accent_name}-{scale}.png")),
                bounds,
                1.0,
                mouse::Cursor::Available(hover.center()),
            );
            let selected = marker_bounds(&mut ui, &renderer, "choice-2");
            let trailing = marker_bounds(&mut ui, &renderer, "trailing-2");
            assert!(selected.x + selected.width < trailing.x);
            // The marker decoration is inside the same target: clicking it emits
            // exactly the caller action, never a second ancestor/selection action.
            assert_eq!(
                click(
                    &mut ui,
                    &mut renderer,
                    Point::new(selected.x + 20.0 * scale, selected.center_y())
                ),
                vec![Message::Action("choose")]
            );
            assert_eq!(
                click(&mut ui, &mut renderer, trailing.center()),
                vec![Message::Action("trailing")]
            );
            for id in ["nav-5", "choice-5"] {
                let disabled = marker_bounds(&mut ui, &renderer, id);
                assert!(
                    click(&mut ui, &mut renderer, disabled.center()).is_empty()
                );
            }
            let focus = marker_bounds(&mut ui, &renderer, "nav-3");
            assert_eq!(
                click(&mut ui, &mut renderer, focus.center()),
                vec![Message::Action("navigate")]
            );
            receipts.push(serde_json::json!({"accent":accent_name,"scale":scale,"independent_targets":true,"disabled_no_action":true,"decoration_single_action":true}));
        }
    }
    // A caller-supplied preview accent must not mutate the persisted/effective preference.
    assert_eq!(crate::infra::theme::accent::accent(), effective);
    fs::write(
        evidence.join("quiet-markers.json"),
        serde_json::to_vec_pretty(&receipts).unwrap(),
    )
    .unwrap();
}

/// Layout reference only: direct production controls, no player surface/backend.
#[test]
#[ignore = "requires native WGPU renderer and isolated capture directory"]
fn native_ordinary_player_controls_reference() {
    use crate::domains::player::state::PlayerDomainState;
    use ferrex_core::player_prelude::{LibraryId, MediaFile, MediaID, MovieID};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit isolated capture directory"),
    );
    fs::create_dir_all(&evidence).unwrap();
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .expect("native renderer required");
    let mut player = PlayerDomainState::default();
    let media_id = MediaID::Movie(MovieID(uuid::Uuid::from_u128(0x1101)));
    player.current_media = Some(MediaFile {
        id: uuid::Uuid::from_u128(0x1102),
        media_id,
        path: PathBuf::from("/fixture/aurora-transit.mkv"),
        filename: "Aurora Transit (2024).mkv".into(),
        size: 0,
        discovered_at: chrono::Utc::now(),
        created_at: chrono::Utc::now(),
        media_file_metadata: None,
        library_id: LibraryId(uuid::Uuid::from_u128(0x1103)),
    });
    player.current_media_id = Some(media_id);
    player.controls = true;
    player.last_valid_position = 1842.0;
    player.last_valid_duration = 7260.0;
    player.source_duration = Some(7260.0);
    player.buffered_percentage = 0.6;
    player.volume = 0.75;
    // Drive the Pause icon with a renderer-free observation.
    use ferrex_player_playback::contract::{
        PlaybackSnapshot, PlaybackState, PlaybackTarget,
    };
    let mut snapshot = PlaybackSnapshot::new(
        player.playback_generation,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        Default::default(),
    );
    snapshot.position = std::time::Duration::from_secs(1842);
    snapshot.duration = Some(std::time::Duration::from_secs(7260));
    snapshot.state = PlaybackState::Playing;
    player.test_snapshot = Some(snapshot);
    assert!(player.is_playing());
    assert!(player.video_opt.is_none());
    let mut captures = Vec::new();
    for (name, bounds) in [
        ("desktop", Size::new(1440.0, 900.0)),
        ("short-window", Size::new(1120.0, 560.0)),
        ("compact-controls", Size::new(480.0, 360.0)),
    ] {
        // No rebuilt buttons or replacement glyphs: render the existing native
        // top bar, seek bar and entire bottom controls row at their own spacing.
        let element =
            container(player.build_controls(bounds.width).map(|message| {
                use ferrex_player_playback::messages::PlayerMessage;
                match message {
                    PlayerMessage::Seek(seconds) => {
                        Message::Note(seconds.to_string())
                    }
                    PlayerMessage::SeekRelease => Message::Action("release"),
                    PlayerMessage::PlayPause => Message::Action("play-pause"),
                    PlayerMessage::Stop => Message::Action("stop"),
                    _ => Message::Action("player-control"),
                }
            }))
            .width(Length::Fill)
            .height(Length::Fill);
        let mut ui = UserInterface::build(
            element,
            bounds,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let filename = format!("ordinary-player-controls-{name}.png");
        capture(
            &mut ui,
            &mut renderer,
            &evidence.join(&filename),
            bounds,
            1.0,
            mouse::Cursor::Unavailable,
        );
        // Exercise the native pointer path. The inset cannot seek and a
        // click at three quarters of the rail must issue one bounded seek
        // and release. The central action stays on the screen centre.
        use ferrex_player_playback::constants::player_controls::SEEK_BAR_CENTER_FROM_BOTTOM;
        let compact = name == "compact-controls";
        // At this size the time readout sits under the tools. Probe actual
        // window coordinates to detect clipped rows or mismatched hit testing.
        let (y, play_y, stop) = if compact {
            (189., 234., Point::new(186., 326.))
        } else {
            (
                bounds.height - SEEK_BAR_CENTER_FROM_BOTTOM,
                bounds.height - 46.,
                Point::new(44., bounds.height - 46.),
            )
        };
        assert!(click(&mut ui, &mut renderer, Point::new(5., y)).is_empty());
        let messages =
            click(&mut ui, &mut renderer, Point::new(bounds.width * 0.75, y));
        let [Message::Note(value), Message::Action("release")] =
            messages.as_slice()
        else {
            panic!(
                "expected a single pointer seek and release at {name}: {messages:?}"
            );
        };
        let fraction =
            value.parse::<f64>().unwrap() / player.last_valid_duration;
        assert!((0.74..0.78).contains(&fraction), "{name}: {fraction}");
        assert_eq!(
            click(
                &mut ui,
                &mut renderer,
                Point::new(bounds.width * 0.5, play_y)
            ),
            vec![Message::Action("play-pause")]
        );
        assert_eq!(
            click(&mut ui, &mut renderer, stop),
            vec![Message::Action("stop")]
        );
        captures.push(serde_json::json!({"file":filename,"width":bounds.width,"height":bounds.height,"scale":1.0}));
    }
    fs::write(evidence.join("ordinary-player-controls.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "component":"PlayerDomainState::build_controls()",
        "fixture":{"state":"Playing","snapshot_holder":"embedded mpv test snapshot","title":"Aurora Transit (2024).mkv","position_seconds":1842,"duration_seconds":7260,"volume":0.75,"muted":false,"fullscreen":false,"hdr":false,"controls_visible":true,"subtitle_tracks":0,"menus_open":false,"playback_context":"ordinary non-channel","backend_widget":false},
        "fonts":["bundled Inter","original lucide_icons font bytes"],
        "captures":captures,
        "limits":["native control-component layout fixture only","no video pixels, decoder, process, whole-player composition or real playback","no input, keyboard, physical-device or accessibility acceptance"]
    })).unwrap()).unwrap();
}
