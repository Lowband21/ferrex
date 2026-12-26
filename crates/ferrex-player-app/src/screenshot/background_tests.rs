//! Production Appearance controls, real background worker/store, isolated API
//! fixture. No fabricated worker results or saved preferences enter State.
use super::*;
use ferrex_player_ui::domains::ui::{shell_ui::Destination, types::ViewState};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[derive(Clone)]
enum Message {
    Production(DomainMessage),
    ScrollAppearance,
    ControlledChannelGuide,
    PublicationFault(
        Option<ferrex_player_ui::infra::background::store::Fault>,
        bool,
    ),
    ControlledDiscovery(
        ferrex_core::api::types::semantic_discovery::DiscoveryProposal,
    ),
}
impl From<DomainMessage> for Message {
    fn from(message: DomainMessage) -> Self {
        Self::Production(message)
    }
}
struct Harness<P> {
    inner: P,
    window: Cell<Option<window::Id>>,
    initial: RefCell<Option<State>>,
    latest: Rc<RefCell<Value>>,
    pair: Rc<RefCell<Option<Arc<ferrex_player_ui::infra::background::Pair>>>>,
}
struct ScrollContent;
impl<T> iced::advanced::widget::Operation<T> for ScrollContent {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<T>),
    ) {
        operate(self);
    }
    fn scrollable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        bounds: iced::Rectangle,
        _content: iced::Rectangle,
        _translation: iced::Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if bounds.x >= 200.0 {
            state.scroll_to(
                iced::advanced::widget::operation::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(10000.0),
                },
            );
        }
    }
}
impl<P> Harness<P> {
    fn observe(&self, state: &State) {
        let bg = &state.background;
        *self.pair.borrow_mut() = Some(bg.selected.clone());
        *self.latest.borrow_mut() = json!({
            "scope":bg.scope,"loaded":bg.loaded,"view":format!("{:?}",state.domains.ui.state.view),
            "destination":format!("{:?}",state.domains.ui.state.scope), "section":format!("{:?}",state.domains.settings.current_section),
            "selection_revision":bg.selection_revision,"structure":bg.structure,"transported":bg.selected_source.as_ref().map(|s|s.pixels.sha256()),
            "normal":bg.selected.normal_sha256,"material":bg.selected.material,"hue":bg.hue,
            "phase":format!("{:?}",bg.phase),
            "candidate":bg.candidate.as_ref().map(|c|json!({"epoch":c.epoch,"structure":c.recipe,"transported":c.source.as_ref().map(|s|s.pixels.sha256()),"normal":c.pair.as_ref().map(|p|&p.normal_sha256),"material":c.pair.as_ref().map(|p|&p.material)})),
            "operation":bg.commit.as_ref().map(|c|c.operation),"can_use":bg.can_use(),"can_cancel":bg.can_cancel(),
            "commit_material":bg.commit.as_ref().map(|c| &c.pair.material),
            "search_results":state.domains.search.state.results.len(),"discovery":state.domains.search.state.discovery.is_some(),
            "scale":state.domains.ui.state.size_provider.scale,"error":bg.error,"color_error":bg.color_error,"size":[state.window_size.width,state.window_size.height],
            "cpu_live":bg.worker.as_ref().map(|w|w.budget().live()),
            "cpu_peak":bg.worker.as_ref().map(|w|w.budget().peak()),
            "structure_starts":bg.worker.as_ref().map(|w|w.metrics().structure_starts.load(std::sync::atomic::Ordering::Relaxed)),
        });
    }
}
impl<P: Program<State = State, Message = DomainMessage, Theme = Theme>> Program
    for Harness<P>
where
    P::Renderer: 'static,
{
    type State = State;
    type Message = Message;
    type Theme = Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;
    fn name() -> &'static str {
        P::name()
    }
    fn settings(&self) -> iced_test::core::Settings {
        self.inner.settings()
    }
    fn window(&self) -> Option<window::Settings> {
        self.inner.window()
    }
    fn boot(&self) -> (State, iced::Task<Message>) {
        let state = self.initial.borrow_mut().take().unwrap();
        self.observe(&state);
        (state, iced::Task::none())
    }
    fn update(
        &self,
        state: &mut State,
        message: Message,
    ) -> iced::Task<Message> {
        let task = match message {
            Message::PublicationFault(fault, hold) => {
                state
                    .background
                    .worker
                    .as_ref()
                    .unwrap()
                    .testing_publication(fault, hold);
                iced::Task::none()
            }
            Message::ControlledChannelGuide => {
                presets::channels::refresh_builder_guide(state);
                iced::Task::none()
            }
            Message::ControlledDiscovery(proposal) => {
                // Controlled catalog presentation only. No worker/store result
                // or preference is fabricated, and no provider is invoked.
                state.domains.search.state.results =
                    ferrex_player_ui::domains::search::SearchService::discovery_results(
                        &proposal,
                    );
                state.domains.search.state.discovery = Some(proposal);
                iced::Task::none()
            }
            Message::Production(message) => {
                self.inner.update(state, message).map(Message::Production)
            }
            // A native widget scroll operation exposes the appended section.
            // It changes neither application state nor the worker outcome.
            Message::ScrollAppearance => {
                iced::advanced::widget::operate(ScrollContent)
            }
        };
        self.observe(state);
        task
    }
    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> iced::Element<'a, Message, Theme, Self::Renderer> {
        self.window.set(Some(window));
        self.inner.view(state, window).map(Message::Production)
    }
    fn subscription(&self, state: &State) -> iced::Subscription<Message> {
        self.inner.subscription(state).map(Message::Production)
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
}
fn harness(
    state: State,
    config: AppConfig,
    latest: Rc<RefCell<Value>>,
    pair: Rc<RefCell<Option<Arc<ferrex_player_ui::infra::background::Pair>>>>,
) -> Harness<impl Program<State = State, Message = DomainMessage, Theme = Theme>>
{
    Harness {
        inner: app::application(config),
        window: Cell::new(None),
        initial: RefCell::new(Some(state)),
        latest,
        pair,
    }
}
fn send<P: Program<Message = Message> + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    message: DomainMessage,
) {
    emulator.update(program, Message::Production(message));
}
fn input_now<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    instruction: &str,
) {
    emulator.run(program, iced_test::Instruction::parse(instruction).unwrap());
}
fn input<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    instruction: &str,
) {
    input_now(emulator, program, instruction);
    settle(emulator, program, receiver, 150).unwrap();
}
fn until<P: Program + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
    latest: &RefCell<Value>,
    label: &str,
    predicate: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        drain_available(emulator, program, receiver, None).unwrap();
        if predicate(&latest.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "{label}: {}", latest.borrow());
        thread::sleep(Duration::from_millis(5));
    }
}
fn record(
    output: &Path,
    label: &str,
    latest: &RefCell<Value>,
    trace: &mut Vec<Value>,
) {
    trace.push(json!({"stage":label,"state":latest.borrow().clone()}));
    fs::write(
        output.join("trace.json"),
        serde_json::to_vec_pretty(trace).unwrap(),
    )
    .unwrap();
}
fn scroll<P: Program<Message = Message> + 'static>(
    emulator: &mut Emulator<P>,
    program: &P,
    receiver: &mut mpsc::Receiver<Event<P>>,
) {
    emulator.update(program, Message::ScrollAppearance);
    settle(emulator, program, receiver, 150).unwrap();
}
fn capture<P: Program<Theme = Theme> + 'static>(
    emulator: &Emulator<P>,
    program: &P,
    path: &Path,
    size: Size,
    appearance: bool,
) -> Vec<u8> {
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };
    let settings = program.settings();
    let mut renderer = executor::block_on(P::Renderer::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .unwrap();
    let theme = emulator.theme(program).unwrap();
    let style = iced_test::core::theme::Base::base(&theme);
    let mut ui = UserInterface::build(
        emulator.view(program),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    if appearance {
        let mut operation = ScrollContent;
        ui.operate(&renderer, &mut operation);
    }
    let mut clipboard = clipboard::Null;
    let physical =
        iced_test::core::Size::new(size.width as u32, size.height as u32);
    let mut rgba = vec![];
    for _ in 0..3 {
        ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut vec![],
        );
        ui.draw(
            &mut renderer,
            &theme,
            &iced_test::core::renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = renderer.screenshot(physical, 1.0, style.background_color);
        thread::sleep(Duration::from_millis(40));
    }
    write_png(
        path,
        &window::Screenshot {
            rgba: rgba.clone().into(),
            size: physical,
            scale_factor: 1.0,
        },
    )
    .unwrap();
    rgba
}
// Dedicated native image-layer capture for direct source/pixel comparison.
pub(super) fn render_pair(
    pair: &ferrex_player_ui::infra::background::Pair,
    size: Size,
) -> Vec<u8> {
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };
    let physical =
        iced_test::core::Size::new(size.width as u32, size.height as u32);
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let mut ui = UserInterface::build(
        ferrex_player_ui::infra::background::view::layer::<DomainMessage>(
            pair, false,
        ),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let mut clipboard = clipboard::Null;
    let mut rgba = vec![];
    for _ in 0..6 {
        ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut vec![],
        );
        ui.draw(
            &mut renderer,
            &Theme::Dark,
            &iced_test::core::renderer::Style {
                text_color: iced::Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = <iced::Renderer as Headless>::screenshot(
            &mut renderer,
            physical,
            1.0,
            iced::Color::BLACK,
        );
        thread::sleep(Duration::from_millis(60));
    }
    rgba
}
fn capture_pair(
    pair: &ferrex_player_ui::infra::background::Pair,
    output: &Path,
    label: &str,
) {
    let rgba = render_pair(pair, Size::new(1536.0, 1024.0));
    let physical = iced_test::core::Size::new(1536, 1024);
    write_png(
        &output.join(format!("layer-{label}.png")),
        &window::Screenshot {
            rgba: rgba.into(),
            size: physical,
            scale_factor: 1.0,
        },
    )
    .unwrap();
    if let iced::widget::image::Handle::Rgba { pixels, .. } = &pair.normal {
        fs::write(output.join(format!("layer-{label}.rgba")), pixels.as_ref())
            .unwrap();
    } else {
        panic!("off-UI decoded pair required")
    }
}
// Uncovered right-edge samples compare the actual assembled route to the
// selected image rendered at the same full-window cover crop. This catches an
// opaque/old feature background even when controller identity is unchanged.
pub(super) fn visible_background(
    actual: &[u8],
    selected: &[u8],
    size: Size,
    label: &str,
) {
    let width = size.width as usize;
    let height = size.height as usize;
    for y in (height * 3 / 5..height * 9 / 10).step_by(10) {
        for x in width - 4..width - 1 {
            let index = (y * width + x) * 4;
            for channel in 0..3 {
                assert!(
                    actual[index + channel].abs_diff(selected[index + channel])
                        <= 1,
                    "{label}: selected background is covered at {x},{y} channel {channel}: {} versus {}",
                    actual[index + channel],
                    selected[index + channel]
                );
            }
        }
    }
}
fn configured_search(
    state: &mut State,
) -> (
    Arc<ferrex_player_ui::infra::preset_stubs::TestApiService>,
    Vec<ferrex_core::api::types::search::GlobalSearchCard>,
) {
    use ferrex_core::api::types::search::*;
    use ferrex_player_ui::infra::api_types::Media;
    let cards: Vec<_> = state
        .domains
        .library
        .state
        .repo_accessor
        .get_all_media()
        .unwrap()
        .into_iter()
        .filter_map(|media| {
            let Media::Movie(movie) = &media else {
                return None;
            };
            Some(GlobalSearchCard {
                id: movie.id.to_string(),
                media_id: ferrex_model::MediaID::Movie(movie.id),
                library_id: movie.library_id,
                title: movie.title.to_string(),
                subtitle: Some("Controlled movie fixture".into()),
                year: Some(2024),
                poster_iid: movie.details.primary_poster_iid,
                poster_path: None,
                media: media.clone(),
            })
        })
        .take(2)
        .collect();
    assert_eq!(cards.len(), 2);
    let api =
        Arc::new(ferrex_player_ui::infra::preset_stubs::TestApiService::new(
            "http://127.0.0.1:9",
        ));
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    api.set_global_search_response(GlobalSearchResponse {
        groups: cards
            .iter()
            .cloned()
            .map(|card| GlobalSearchGroup {
                id: card.id.clone(),
                card,
                primary_match: Some(GlobalSearchMatch {
                    tier: GlobalSearchMatchTier::Exact,
                    field: ferrex_core::query::types::SearchField::Title,
                    label: "Controlled catalog fixture".into(),
                }),
                episodes: vec![],
                total_matching_episodes: 0,
            })
            .collect(),
        total_groups: 2,
        next_cursor: None,
        policy_revision: 1,
        group_type: Some(
            ferrex_core::api::types::search::GlobalSearchGroupType::Movie,
        ),
    });
    state.domains.search.service =
        Arc::new(ferrex_player_ui::domains::search::SearchService::new(
            Some(api.clone()),
            Some(Arc::new(state.domains.ui.state.repo_accessor.clone())),
        ));
    (api, cards)
}
fn controlled_discovery(
    cards: Vec<ferrex_core::api::types::search::GlobalSearchCard>,
) -> ferrex_core::api::types::semantic_discovery::DiscoveryProposal {
    use ferrex_core::api::types::semantic_discovery::*;
    DiscoveryProposal {
        query_plan: None,
        evaluation: None,
        eligibility: None,
        selection_contract_version: Some(2),
        id: uuid::Uuid::new_v4(),
        run_id: uuid::Uuid::new_v4(),
        owner_id: uuid::Uuid::nil(),
        server_id: uuid::Uuid::nil(),
        policy_revision: 1,
        corpus_revision: 1,
        request: DiscoveryRequest {
            pipeline: Default::default(),
            request_id: uuid::Uuid::new_v4(),
            prompt: "Background fixture".into(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 2,
            use_watch_history: false,
            language: None,
        },
        candidates: vec![],
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            candidate_works: 2,
            ..Default::default()
        },
        choices:
            cards
                .into_iter()
                .map(|card| DiscoveryChoice {
                    selection_rationale: None,
                    uncertain: None,
                    media_id: card.media_id,
                    title: card.title.clone(),
                    evidence_reference: card.id.clone(),
                    facts: vec!["Controlled catalog fixture".into()],
                    interpretation:
                        "Controlled presentation for background verification"
                            .into(),
                    card: Some(card),
                })
                .collect(),
        notices: vec![],
        model: "Controlled background capture; no provider call".into(),
    }
}
fn begin<
    P: Program<State = State, Message = DomainMessage, Theme = Theme> + 'static,
>(
    program: &Harness<P>,
    size: Size,
) -> (Emulator<Harness<P>>, mpsc::Receiver<Event<Harness<P>>>)
where
    P::Renderer: 'static,
{
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    let mut emulator =
        create_emulator(sender, program, Mode::Immediate, size, None).unwrap();
    wait_until_ready(&mut emulator, program, &mut receiver, None).unwrap();
    drop(emulator.view(program));
    let actual_window = program.window.get().unwrap();
    send(
        &mut emulator,
        program,
        DomainMessage::Ui(
            UiShellMessage::MainWindowOpened(actual_window).into(),
        ),
    );
    send(
        &mut emulator,
        program,
        DomainMessage::Ui(WindowUiMessage::WindowResized(size).into()),
    );
    settle(&mut emulator, program, &mut receiver, 100).unwrap();
    (emulator, receiver)
}
fn shell(message: UiShellMessage) -> DomainMessage {
    DomainMessage::Ui(message.into())
}

#[test]
#[ignore = "native renderer and isolated XDG directories required"]
fn native_channel_background_follows_appearance_selection() {
    use ferrex_player_ui::domains::{
        settings::{sections::theme::background, state::SettingsSection},
        ui::settings_ui::SettingsUiMessage,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_owned());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9")
        .with_test_stubs(true)
        .with_background_store(temp.path().into());
    let state = PlayerScenario::DesktopChannelsBrowse.build(&config);
    let latest = Rc::new(RefCell::new(json!({})));
    let pair = Rc::new(RefCell::new(None));
    let size = Size::new(1440., 900.);
    let program = harness(state, config, latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "initial background",
        |s| s["loaded"] == true && s["transported"].is_string(),
    );
    let original = latest.borrow()["normal"].clone();
    // Exercise the real color worker and the settings slider's message.
    // The result must survive navigation and be visible under the guide.
    for change in [
        SettingsUiMessage::ShowSettings,
        SettingsUiMessage::NavigateToSection(SettingsSection::Theme),
        SettingsUiMessage::Background(background::Message::SetHue(14564)),
    ] {
        send(&mut emulator, &program, DomainMessage::Ui(change.into()));
        settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    }
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "recolored selection",
        |s| s["material"]["hue_turn_u16"] == 14564,
    );
    let recolored = latest.borrow()["normal"].clone();
    assert_ne!(original, recolored);
    let selected = render_pair(pair.borrow().as_ref().unwrap(), size);
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Channels)),
    );
    settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    assert_eq!(latest.borrow()["view"], "Channels");
    assert_eq!(latest.borrow()["normal"], recolored);
    // The worker and selection are live. Only replace the unavailable
    // catalog response with the same fixture used for the default hue.
    emulator.update(&program, Message::ControlledChannelGuide);
    assert_eq!(latest.borrow()["normal"], recolored);
    let pixels = capture(
        &emulator,
        &program,
        &output.join("07-channels-same-selection.png"),
        size,
        false,
    );
    visible_background(&pixels, &selected, size, "Channels");
}

#[test]
#[ignore = "explicit native renderer and isolated XDG required"]
fn native_background_appearance_worker_navigation_restart() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let config = AppConfig::new("http://127.0.0.1:9")
        .with_test_stubs(true)
        .with_background_store(temp.path().into());
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let (search_api, search_cards) = configured_search(&mut state);
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("fixture"),
    };
    let latest = Rc::new(RefCell::new(json!({})));
    let pair = Rc::new(RefCell::new(None));
    let size = Size::new(1440.0, 900.0);
    let mut trace = vec![];
    let require_focus =
        std::env::var("FERREX_BACKGROUND_FOCUS_CHECK").as_deref() == Ok("1");
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "off-UI startup",
        |s| s["loaded"] == true && s["transported"].is_string(),
    );
    record(&output, "loaded-home", &latest, &mut trace);
    capture_pair(pair.borrow().as_ref().unwrap(), &output, "blue");
    let original = latest.borrow()["normal"].clone();
    let source_identity = latest.borrow()["transported"].clone();
    capture(
        &emulator,
        &program,
        &output.join("01-home-blue.png"),
        size,
        false,
    );
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    input(&mut emulator, &program, &mut receiver, "click \"Theme\"");
    scroll(&mut emulator, &program, &mut receiver);
    assert_eq!(latest.borrow()["view"], "UserSettings");
    assert_eq!(latest.borrow()["section"], "Theme");
    capture(
        &emulator,
        &program,
        &output.join("02-appearance-blue.png"),
        size,
        true,
    );
    input(&mut emulator, &program, &mut receiver, "click \"Blue\"");
    input(&mut emulator, &program, &mut receiver, "click \"Violet\"");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "immediate selected hue",
        |s| s["material"]["hue_turn_u16"] == 14564,
    );
    assert_eq!(latest.borrow()["transported"], source_identity);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    record(
        &output,
        "violet-without-structure-generation",
        &latest,
        &mut trace,
    );
    capture_pair(pair.borrow().as_ref().unwrap(), &output, "violet");
    capture(
        &emulator,
        &program,
        &output.join("03-appearance-violet-editor.png"),
        size,
        true,
    );
    let inset =
        (ferrex_player_ui::domains::ui::views::library_surface::view::content_inset(
            size.width, 1.0,
        ) - 16.0)
            .max(0.0);
    let back = format!("click ({},32)", inset + 75.0);
    input(&mut emulator, &program, &mut receiver, &back);
    assert_eq!(latest.borrow()["view"], "UserSettings");
    assert_eq!(latest.borrow()["editor"], false);
    if require_focus {
        input(&mut emulator, &program, &mut receiver, "type enter");
        assert_eq!(
            latest.borrow()["editor"],
            true,
            "Back returns keyboard focus to the color opener"
        );
        input(&mut emulator, &program, &mut receiver, "click \"×\"");
    }
    scroll(&mut emulator, &program, &mut receiver);
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Regenerate background\"",
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "candidate ready",
        |s| s["can_use"] == true,
    );
    let candidate = latest.borrow()["candidate"].clone();
    assert_ne!(candidate["structure"], latest.borrow()["structure"]);
    capture(
        &emulator,
        &program,
        &output.join("04-candidate-violet.png"),
        size,
        true,
    );
    input(&mut emulator, &program, &mut receiver, "click \"Violet\"");
    input(&mut emulator, &program, &mut receiver, "click \"Rose\"");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "both previews recolored",
        |s| {
            s["material"]["hue_turn_u16"] == 27307
                && s["candidate"]["material"]["hue_turn_u16"] == 27307
        },
    );
    assert_eq!(
        latest.borrow()["candidate"]["structure"],
        candidate["structure"]
    );
    assert_eq!(latest.borrow()["transported"], source_identity);
    record(&output, "both-targets-rose", &latest, &mut trace);
    capture_pair(pair.borrow().as_ref().unwrap(), &output, "rose");
    capture(
        &emulator,
        &program,
        &output.join("05-both-rose.png"),
        size,
        true,
    );
    input(&mut emulator, &program, &mut receiver, "click \"×\"");
    scroll(&mut emulator, &program, &mut receiver);
    input(&mut emulator, &program, &mut receiver, "click \"Cancel\"");
    assert!(latest.borrow()["candidate"].is_null());
    assert_eq!(latest.borrow()["hue"]["turn"], 27307);
    assert_eq!(latest.borrow()["transported"], source_identity);
    assert_ne!(latest.borrow()["normal"], original);
    record(&output, "cancel-preserves-rose", &latest, &mut trace);
    capture(
        &emulator,
        &program,
        &output.join("06-cancel-preserves-rose.png"),
        size,
        true,
    );
    input(
        &mut emulator,
        &program,
        &mut receiver,
        if require_focus {
            "type enter"
        } else {
            "click \"Regenerate background\""
        },
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "second candidate",
        |s| s["can_use"] == true,
    );
    let candidate = latest.borrow()["candidate"].clone();
    input_now(&mut emulator, &program, "click \"Use background\"");
    assert_eq!(latest.borrow()["phase"], "Applying");
    let operation = latest.borrow()["operation"].clone();
    record(&output, "use-accepted-before-result", &latest, &mut trace);
    input_now(&mut emulator, &program, &back);
    assert_ne!(latest.borrow()["view"], "UserSettings");
    assert_eq!(latest.borrow()["phase"], "Applying");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "Use finishes away",
        |s| s["selection_revision"] == 1 && s["phase"] == "Idle",
    );
    assert_eq!(latest.borrow()["transported"], candidate["transported"]);
    assert_eq!(latest.borrow()["hue"]["turn"], 27307);
    record(&output, "use-finished-away", &latest, &mut trace);
    let selected = latest.borrow().clone();
    let selected_pixels = render_pair(pair.borrow().as_ref().unwrap(), size);
    let saved: Value = serde_json::from_slice(
        &fs::read(temp.path().join("selection.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["operation"], operation);
    for (label, destination) in [
        ("home", Destination::Home),
        ("browse", Destination::BrowseAll),
        ("collections", Destination::Collections),
        ("channels", Destination::Channels),
    ] {
        send(
            &mut emulator,
            &program,
            shell(UiShellMessage::SelectDestination(destination)),
        );
        settle(&mut emulator, &program, &mut receiver, 100).unwrap();
        assert_eq!(latest.borrow()["transported"], selected["transported"]);
        assert_eq!(latest.borrow()["normal"], selected["normal"]);
        assert_eq!(latest.borrow()["scope"], selected["scope"]);
        record(&output, label, &latest, &mut trace);
        capture(
            &emulator,
            &program,
            &output.join(format!("07-{label}-same-selection.png")),
            size,
            false,
        );
    }
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::OpenSearchOverlay),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    assert!(
        latest.borrow()["view"]
            .as_str()
            .unwrap()
            .starts_with("Search(")
    );
    assert_eq!(latest.borrow()["transported"], selected["transported"]);
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    assert_eq!(latest.borrow()["scope"], selected["scope"]);
    record(
        &output,
        "primary-search-same-selection",
        &latest,
        &mut trace,
    );
    capture(
        &emulator,
        &program,
        &output.join("07-primary-search-same-selection.png"),
        size,
        false,
    );
    let pixels = capture(
        &emulator,
        &program,
        &output.join("07-primary-search-entry-visible.png"),
        size,
        false,
    );
    visible_background(&pixels, &selected_pixels, size, "Search entry");
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"View history\"",
    );
    assert!(
        latest.borrow()["view"]
            .as_str()
            .unwrap()
            .contains("History")
    );
    let pixels = capture(
        &emulator,
        &program,
        &output.join("07-primary-history-visible.png"),
        size,
        false,
    );
    visible_background(&pixels, &selected_pixels, size, "Search history");
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::OpenSearchOverlay),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::UpdateSearchQuery(
            "Background fixture".into(),
        )),
    );
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::ExecuteSearch),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "populated primary Search",
        |s| {
            s["search_results"] == 2
                && s["view"].as_str().is_some_and(|v| v.contains("Results"))
        },
    );
    let pixels = capture(
        &emulator,
        &program,
        &output.join("07-populated-search-visible.png"),
        size,
        false,
    );
    visible_background(&pixels, &selected_pixels, size, "populated Search");
    assert!(!search_api.global_search_requests().is_empty());
    emulator.update(
        &program,
        Message::ControlledDiscovery(controlled_discovery(search_cards)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    let pixels = capture(
        &emulator,
        &program,
        &output.join("07-populated-discovery-visible.png"),
        size,
        false,
    );
    visible_background(
        &pixels,
        &selected_pixels,
        size,
        "controlled populated Discovery",
    );
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    assert_eq!(latest.borrow()["scope"], selected["scope"]);
    assert!(search_api.discovery_requests().is_empty());
    record(
        &output,
        "search-history-results-discovery-visible-same-selection",
        &latest,
        &mut trace,
    );
    send(&mut emulator, &program, shell(UiShellMessage::CloseSearch));
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::ViewCollection(collection)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    record(
        &output,
        "collection-detail-same-selection",
        &latest,
        &mut trace,
    );
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    scroll(&mut emulator, &program, &mut receiver);
    record(&output, "reopened-appearance", &latest, &mut trace);
    capture(
        &emulator,
        &program,
        &output.join("08-reopened-selected-rose.png"),
        size,
        true,
    );
    assert!(
        latest.borrow()["cpu_peak"].as_u64().unwrap()
            <= ferrex_player_ui::infra::background::CPU_LIMIT as u64
    );
    let (mut state, _) = emulator.into_state();
    state.windows =
        ferrex_player_ui::domains::ui::windows::WindowManager::default();
    drop(program);
    let small = Size::new(900.0, 600.0);
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, small);
    scroll(&mut emulator, &program, &mut receiver);
    assert_eq!(latest.borrow()["scope"], selected["scope"]);
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    record(
        &output,
        "resized-same-controller-and-selection",
        &latest,
        &mut trace,
    );
    capture(
        &emulator,
        &program,
        &output.join("09-resized-appearance.png"),
        small,
        true,
    );
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::settings_ui::SettingsUiMessage::SetUserScale(
                ferrex_core::player_prelude::UserScale::Custom(1.5),
            )
            .into(),
        ),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    assert_eq!(latest.borrow()["scale"], 1.5);
    scroll(&mut emulator, &program, &mut receiver);
    capture(
        &emulator,
        &program,
        &output.join("09-scale-150-short-narrow.png"),
        small,
        true,
    );
    // Open the native hue editor at the actual 150% content width.
    input(&mut emulator, &program, &mut receiver, "click \"Rose\"");
    scroll(&mut emulator, &program, &mut receiver);
    capture(
        &emulator,
        &program,
        &output.join("09-scale-150-short-narrow-editor.png"),
        small,
        true,
    );
    assert_eq!(latest.borrow()["scope"], selected["scope"]);
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    record(
        &output,
        "150-percent-short-narrow-same-selection",
        &latest,
        &mut trace,
    );
    drop(emulator);
    drop(program);
    state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "real store restart",
        |s| {
            s["loaded"] == true
                && s["material"]["hue_turn_u16"] == 27307
                && s["selection_revision"] == 1
        },
    );
    assert_ne!(latest.borrow()["scope"], selected["scope"]);
    assert_eq!(latest.borrow()["transported"], selected["transported"]);
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    input(&mut emulator, &program, &mut receiver, "click \"Theme\"");
    scroll(&mut emulator, &program, &mut receiver);
    record(
        &output,
        "restart-restored-saved-pattern-and-hue",
        &latest,
        &mut trace,
    );
    capture(
        &emulator,
        &program,
        &output.join("10-restarted-appearance.png"),
        size,
        true,
    );
    fs::write(
        output.join("selection.json"),
        fs::read(temp.path().join("selection.json")).unwrap(),
    )
    .unwrap();
    fs::write(
        output.join("appearance.json"),
        fs::read(temp.path().join("appearance.json")).unwrap(),
    )
    .unwrap();
    let theme = emulator.theme(&program).unwrap();
    write_png(
        &output.join("11-runtime-cache-final.png"),
        &emulator.screenshot(&program, &theme, 1.0),
    )
    .unwrap();
    fs::write(output.join("journey.json"),serde_json::to_vec_pretty(&json!({"passed":true,"api":"isolated preset stub","background":"production worker and real temporary filesystem","native_input":"Account/Theme/color presets/Regenerate/Cancel/Use/header Back","capture":"separate read-only native renderer except final actual cache","scroll":"native widget operation; no wheel or physical display claim","same_selection_across_navigation_resize_restart":true,"discovery_scope":"Controlled populated Discovery presentation on primary Search; no provider request issued","visible_primary_search_background_checked":true,"focus_return_checked":require_focus,"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok()})).unwrap()).unwrap();
}

#[test]
#[ignore = "explicit native renderer and isolated XDG required"]
fn native_background_publication_recovery() {
    use ferrex_player_ui::infra::background::store::Fault;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    )
    .join("recovery-028");
    fs::create_dir_all(&output).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let config = AppConfig::new("http://127.0.0.1:9")
        .with_test_stubs(true)
        .with_background_store(temp.path().into());
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let latest = Rc::new(RefCell::new(json!({})));
    let pair = Rc::new(RefCell::new(None));
    let size = Size::new(1440.0, 900.0);
    let mut trace = vec![];
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "restore default",
        |s| s["loaded"] == true && !s["transported"].is_null(),
    );
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    input(&mut emulator, &program, &mut receiver, "click \"Theme\"");
    scroll(&mut emulator, &program, &mut receiver);
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Regenerate background\"",
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "candidate ready",
        |s| s["can_use"] == true,
    );
    let old = latest.borrow().clone();
    let candidate = old["candidate"].clone();
    emulator.update(
        &program,
        Message::PublicationFault(Some(Fault::ReconcileSync), false),
    );
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Use background\"",
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "actual publication uncertain",
        |s| s["phase"] == "Uncertain",
    );
    let operation = latest.borrow()["operation"].clone();
    assert_eq!(latest.borrow()["normal"], old["normal"]);
    assert_eq!(latest.borrow()["candidate"], candidate);
    assert_eq!(latest.borrow()["can_cancel"], false);
    input(&mut emulator, &program, &mut receiver, "click \"Cancel\"");
    assert_eq!(latest.borrow()["operation"], operation);
    capture(
        &emulator,
        &program,
        &output.join("01-uncertain-current-preview.png"),
        size,
        true,
    );
    let journal = fs::read(temp.path().join("publication.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&journal).unwrap()["finished"],
        false
    );
    settle(&mut emulator, &program, &mut receiver, 200).unwrap();
    assert_eq!(latest.borrow()["phase"], "Uncertain");
    assert_eq!(latest.borrow()["structure_starts"], old["structure_starts"]);
    assert_eq!(
        fs::read(temp.path().join("publication.json")).unwrap(),
        journal
    );
    record(
        &output,
        "uncertain-no-automatic-retry-cancel-disabled",
        &latest,
        &mut trace,
    );
    input(&mut emulator, &program, &mut receiver, "click \"Blue\"");
    input(&mut emulator, &program, &mut receiver, "click \"Rose\"");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "both uncertain previews rose",
        |s| {
            s["material"]["hue_turn_u16"] == 27307
                && s["candidate"]["material"]["hue_turn_u16"] == 27307
        },
    );
    assert_eq!(latest.borrow()["commit_material"]["hue_turn_u16"], 0);
    input(&mut emulator, &program, &mut receiver, "click \"×\"");
    let inset =
        (ferrex_player_ui::domains::ui::views::library_surface::view::content_inset(
            size.width, 1.0,
        ) - 16.0)
            .max(0.0);
    let back = format!("click ({},32)", inset + 75.0);
    input(&mut emulator, &program, &mut receiver, &back);
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    scroll(&mut emulator, &program, &mut receiver);
    assert_eq!(latest.borrow()["phase"], "Uncertain");
    assert_eq!(latest.borrow()["operation"], operation);
    capture(
        &emulator,
        &program,
        &output.join("02-leave-return-rose.png"),
        size,
        true,
    );
    record(
        &output,
        "leave-return-retains-original-operation-latest-hue",
        &latest,
        &mut trace,
    );
    let unresolved = latest.borrow().clone();
    fs::write(output.join("publication-unresolved.json"), &journal).unwrap();
    drop(emulator);
    drop(program);
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "restart pending with latest hue",
        |s| {
            s["phase"] == "Uncertain"
                && s["material"]["hue_turn_u16"] == 27307
                && s["candidate"]["material"]["hue_turn_u16"] == 27307
        },
    );
    assert_ne!(latest.borrow()["scope"], unresolved["scope"]);
    assert_eq!(latest.borrow()["operation"], operation);
    assert_eq!(latest.borrow()["transported"], old["transported"]);
    assert_eq!(
        latest.borrow()["candidate"]["transported"],
        candidate["transported"]
    );
    assert_eq!(latest.borrow()["normal"], unresolved["normal"]);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    assert_eq!(
        fs::read(temp.path().join("publication.json")).unwrap(),
        journal
    );
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    input(&mut emulator, &program, &mut receiver, "click \"Theme\"");
    scroll(&mut emulator, &program, &mut receiver);
    capture(
        &emulator,
        &program,
        &output.join("03-restart-uncertain-latest-hue.png"),
        size,
        true,
    );
    record(
        &output,
        "restart-does-not-finalize-reroll-or-restore-old-hue",
        &latest,
        &mut trace,
    );
    emulator.update(&program, Message::PublicationFault(None, true));
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Try again\"",
    );
    assert_eq!(latest.borrow()["phase"], "Checking");
    assert_eq!(latest.borrow()["normal"], unresolved["normal"]);
    input(&mut emulator, &program, &mut receiver, "click \"Cancel\"");
    input(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Try again\"",
    );
    assert_eq!(latest.borrow()["operation"], operation);
    assert_eq!(latest.borrow()["phase"], "Checking");
    capture(
        &emulator,
        &program,
        &output.join("04-checking-current-preview.png"),
        size,
        true,
    );
    record(
        &output,
        "explicit-retry-checking-disabled-duplicate-and-cancel",
        &latest,
        &mut trace,
    );
    input(&mut emulator, &program, &mut receiver, "click \"Rose\"");
    input(&mut emulator, &program, &mut receiver, "click \"Violet\"");
    assert_eq!(latest.borrow()["hue"]["turn"], 14564);
    assert_eq!(latest.borrow()["commit_material"]["hue_turn_u16"], 0);
    input(&mut emulator, &program, &mut receiver, "click \"×\"");
    emulator.update(&program, Message::PublicationFault(None, false));
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "same operation finalizes with latest hue",
        |s| {
            s["phase"] == "Idle"
                && s["selection_revision"] == 1
                && s["material"]["hue_turn_u16"] == 14564
        },
    );
    assert_eq!(latest.borrow()["transported"], candidate["transported"]);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    let selected = latest.borrow().clone();
    let saved: Value = serde_json::from_slice(
        &fs::read(temp.path().join("selection.json")).unwrap(),
    )
    .unwrap();
    let finished: Value = serde_json::from_slice(
        &fs::read(temp.path().join("publication.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["operation"], operation);
    assert_eq!(saved["revision"], 1);
    assert_eq!(finished["finished"], true);
    capture(
        &emulator,
        &program,
        &output.join("05-resolved-selected-latest-hue.png"),
        size,
        true,
    );
    record(
        &output,
        "same-operation-finalized-latest-hue-no-generation",
        &latest,
        &mut trace,
    );
    for file in ["selection.json", "publication.json", "appearance.json"] {
        fs::copy(temp.path().join(file), output.join(file)).unwrap();
    }
    assert!(
        latest.borrow()["cpu_peak"].as_u64().unwrap()
            <= ferrex_player_ui::infra::background::CPU_LIMIT as u64
    );
    drop(emulator);
    drop(program);
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let program = harness(state, config.clone(), latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "restart resolved",
        |s| {
            s["loaded"] == true
                && s["selection_revision"] == 1
                && s["material"]["hue_turn_u16"] == 14564
        },
    );
    assert_eq!(latest.borrow()["phase"], "Idle");
    assert!(latest.borrow()["operation"].is_null());
    assert_eq!(latest.borrow()["normal"], selected["normal"]);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    record(
        &output,
        "resolved-restart-ordinary-selection",
        &latest,
        &mut trace,
    );
    drop(emulator);
    drop(program);
    // Actual unsupported filesystem input must show a truthful startup error,
    // rather than an indefinite Loading status or enabled generation.
    let failed = tempfile::tempdir().unwrap();
    fs::write(
        failed.path().join("appearance.json"),
        br#"{"schema":255,"revision":0,"turn":0}"#,
    )
    .unwrap();
    let config = AppConfig::new("http://127.0.0.1:9")
        .with_test_stubs(true)
        .with_background_store(failed.path().into());
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let program = harness(state, config, latest.clone(), pair.clone());
    let (mut emulator, mut receiver) = begin(&program, size);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        "truthful startup failure",
        |s| !s["error"].is_null(),
    );
    send(
        &mut emulator,
        &program,
        shell(UiShellMessage::SelectDestination(Destination::Home)),
    );
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    input(&mut emulator, &program, &mut receiver, "click \"Account\"");
    input(&mut emulator, &program, &mut receiver, "click \"Theme\"");
    scroll(&mut emulator, &program, &mut receiver);
    capture(
        &emulator,
        &program,
        &output.join("06-startup-failure-truthful.png"),
        size,
        true,
    );
    assert_eq!(latest.borrow()["loaded"], false);
    assert_eq!(latest.borrow()["structure_starts"], 0);
    record(
        &output,
        "startup-failure-bundled-preview-truthful-restart-guidance",
        &latest,
        &mut trace,
    );
    fs::write(output.join("journey.json"),serde_json::to_vec_pretty(&json!({"passed":true,"background":"actual worker and real temporary store; only filesystem fault and dispatch gate controlled","publication":"same original operation, no automatic finalization or reroll","restart":"previous display and candidate restored; latest independent hue retained","source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok()})).unwrap()).unwrap();
}
