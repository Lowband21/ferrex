//! Native gate for the production collection-save path, with an isolated API.
use super::*;
use crate::app::presets::save_fixture;
use ferrex_core::api::types::collections::{
    CollectionId, CollectionIdentity, GetCollectionDetailRequest,
    ListCollectionItemsRequest, ListCollectionsRequest,
};
use ferrex_player_ui::{
    domains::ui::{
        collection_save::{
            CollectionSaveFocus, LayerState, SaveActionKind, SavePhase,
        },
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use std::sync::Arc;

pub(super) enum Step<'a> {
    Input(&'a str),
    Message(DomainMessage),
    /// Number of real production frame updates, not elapsed milliseconds.
    Frames(u16),
}

impl Step<'_> {
    /// Send a directional press through the same focus dispatcher as a remote.
    pub(super) fn move_focus(
        direction: ferrex_player_ui::common::focus::SpatialDirection,
    ) -> Self {
        use ferrex_player_ui::common::focus::SpatialAction;
        use ferrex_player_ui::domains::ui::shell_ui::{
            UiShellMessage, tenfoot,
        };
        Step::Message(DomainMessage::Ui(
            UiShellMessage::TenFoot(tenfoot::Message::Input(
                SpatialAction::Move(direction),
            ))
            .into(),
        ))
    }
}

/// Use the visible portion of a specific control. Labels such as
/// “Details” can occur in both the toolbar and several different rows.
pub(super) fn click_control(
    state: &State,
    size: Size,
    id: impl Into<iced::widget::Id>,
) -> String {
    let center = control_center(state, size, id);
    format!("click ({},{})", center.x, center.y)
}

pub(super) fn control_center(
    state: &State,
    size: Size,
    id: impl Into<iced::widget::Id>,
) -> iced::Point {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut ui = iced_test::Simulator::with_size(
        Program::settings(&program),
        size,
        program.view(state, window),
    );
    let id = id.into();
    let bounds = ui
        .find(iced_test::selector::id(id.clone()))
        .unwrap_or_else(|_| panic!("missing {id:?}"))
        .visible_bounds()
        .and_then(|b| b.intersection(&iced::Rectangle::with_size(size)))
        .unwrap_or_else(|| panic!("outside viewport: {id:?}"));
    bounds.center()
}

/// Retain the exact State and API across stages; recreate the interaction
/// renderer, then render the retained production view after its shader fade.
pub(super) fn stage(
    state: State,
    steps: &[Step<'_>],
    output: &Path,
    size: Size,
) -> State {
    run_stage(state, steps, output, size, false)
}

/// Capture the same widget tree that received the input, including its scroll offset.
pub(super) fn stage_live(
    state: State,
    steps: &[Step<'_>],
    output: &Path,
    size: Size,
) -> State {
    run_stage(state, steps, output, size, true)
}

fn run_stage(
    mut state: State,
    steps: &[Step<'_>],
    output: &Path,
    size: Size,
    live: bool,
) -> State {
    // A renderer's window IDs are local to its lifetime.
    state.windows =
        ferrex_player_ui::domains::ui::windows::WindowManager::default();
    let retained = std::cell::RefCell::new(Some(state));
    let preset = iced::Preset::new("CollectionSaveJourney", move || {
        (retained.borrow_mut().take().unwrap(), iced::Task::none())
    });
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![preset],
    );
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in Program::settings(&program).fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        Program::presets(&program).first(),
    )
    .expect("this explicitly requested native gate requires a renderer");
    wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
    ensure_main_window(&mut emulator, &program, &mut receiver).unwrap();
    inject_viewport(
        &mut emulator,
        &program,
        &mut receiver,
        Viewport {
            width: size.width as u32,
            height: size.height as u32,
        },
    )
    .unwrap();
    settle(&mut emulator, &program, &mut receiver, 100).unwrap();
    for step in steps {
        match step {
            Step::Input(instruction) => {
                emulator.run(
                    &program,
                    iced_test::Instruction::parse(instruction).unwrap(),
                );
                wait_until_ready(&mut emulator, &program, &mut receiver, None)
                    .unwrap();
            }
            Step::Message(message) => {
                emulator.update(&program, message.clone())
            }
            Step::Frames(count) => {
                // iced_test does not broadcast redraws to app subscriptions.
                // Deliver the production frame message at real frame intervals;
                // do not force a poster angle or replace its animation physics.
                // Expensive headless layout/subscription work can consume a
                // wall-time deadline after only one or two updates. Count
                // delivered frames so the animation gets a bounded sequence.
                for _ in 0..*count {
                    emulator.update(
                        &program,
                        DomainMessage::Ui(
                            ferrex_player_ui::domains::ui::messages::UiMessage::FrameTick(
                                Instant::now(),
                            ),
                        ),
                    );
                    settle(&mut emulator, &program, &mut receiver, 16).unwrap();
                }
            }
        }
        settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    }
    if live {
        let theme = emulator.theme(&program).unwrap_or(Theme::Dark);
        let pixels = emulator.screenshot(&program, &theme, 1.0);
        write_png(output, &pixels).unwrap();
        return emulator.into_state().0;
    }
    let (state, window) = emulator.into_state();
    let pixels = settled_screenshot(&program, &state, window, size);
    write_png(output, &pixels).unwrap();
    state
}

/// The pinned Emulator screenshot consumes its private UI cache. Drawing the
/// retained view with public Iced APIs lets the same renderer present three
/// times: initial atlas transfer, texture arrival/fade, then the settled frame.
/// This changes no application state, artwork, poster angle, or animation speed.
pub(super) fn settled_screenshot<P>(
    program: &P,
    state: &State,
    window: window::Id,
    size: Size,
) -> window::Screenshot
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
{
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
    .expect("native capture requires a renderer");
    let theme = program.theme(state, window).unwrap();
    let style = program.style(state, &theme);
    let mut clipboard = clipboard::Null;
    let physical_size = iced_test::core::Size::new(
        size.width.round() as u32,
        size.height.round() as u32,
    );
    let mut rgba = Vec::new();
    // Diagnostic captures can request more presentations for byte-backed image
    // decoding/upload. Keep this bounded and retain production animation timing.
    let presentations = std::env::var("FERREX_CAPTURE_PRESENTATIONS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(3)
        .clamp(3, 12);
    let mut ui = UserInterface::build(
        program.view(state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    // This diagnostic renderer starts with a fresh widget cache. Restore the
    // preview's measured scroll offsets, just as production Back does; never
    // manufacture a scroll event or mutate the retained application state.
    if matches!(state.domains.ui.state.view, ViewState::Library) {
        if let Some(session) = state
            .design_preview
            .as_ref()
            .and_then(|p| p.atmosphere.as_ref())
        {
            let regions: Vec<(usize, bool, f32)> =
                if let Some(i) = session.expanded_region {
                    vec![(i, true, session.expanded_offsets[i])]
                } else {
                    (0..3)
                        .map(|i| (i, false, session.overview_offsets[i]))
                        .collect()
                };
            for (i, expanded, y) in regions {
                let mut operation = iced_test::core::widget::operation::scrollable::scroll_to::<()>(
                    iced_test::core::widget::Id::new(ferrex_player_ui::infra::design_preview::atmosphere::region_scroll_id(i, expanded)),
                    iced_test::core::widget::operation::scrollable::AbsoluteOffset { x: Some(0.), y: Some(y) },
                );
                ui.operate(&renderer, &mut operation);
            }
        }
    }
    for frame in 0..presentations {
        let _ = ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut Vec::new(),
        );
        ui.draw(
            &mut renderer,
            &theme,
            &iced_test::core::renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = renderer.screenshot(physical_size, 1.0, style.background_color);
        if frame + 1 < presentations {
            thread::sleep(Duration::from_millis(800));
        }
    }
    window::Screenshot {
        rgba: rgba.into(),
        size: physical_size,
        scale_factor: 1.0,
    }
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_collection_save_journey_and_uncertain_readback() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime_context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state =
        save_fixture(&config, api.clone(), PlayerScenario::DesktopMovieDetail);
    let origin = state.domains.ui.state.view.clone();
    let origin_history =
        (state.domains.ui.state.navigation.depth() as usize - 1);
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;

    state = stage(
        state,
        &[I("click \"Save\""), I("click (25,25)"), I("type \"p\"")],
        &evidence.join("01-chooser.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.state(),
        Some(LayerState::Choosing)
    );
    let collection = ferrex_core::api::types::collections::CollectionId(
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .unwrap()
            .destinations[0]
            .key
            .0,
    );
    let media = state.domains.ui.state.collection_save.media_id().unwrap();
    let title = state
        .domains
        .ui
        .state
        .collection_save
        .title()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        state.domains.ui.state.collection_save.focus,
        Some(CollectionSaveFocus::Destination(collection))
    );
    assert_eq!(
        format!("{:?}", state.domains.ui.state.view),
        format!("{origin:?}")
    );
    assert!(!state.domains.search.state.presentation.is_open());

    // Keyboard activation must reach the actual overlay, not background actions.
    state = stage(
        state,
        &[I("type enter"), I("type tab"), I("type enter")],
        &evidence.join("02-added.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { .. }
    ));

    // Dismiss is focused after completion; Tab wraps to the attributable Undo.
    state = stage(
        state,
        &[I("type tab"), I("type enter")],
        &evidence.join("03-undone.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(!state.domains.ui.state.collection_save.can_undo());
    let page = executor::block_on(api.list_collection_items(
        collection,
        ListCollectionItemsRequest::default(),
    ))
    .unwrap();
    assert!(!page.items.iter().any(|item| item.media_id == media));

    state = stage(
        state,
        &[I("type tab"), I("type enter")],
        &evidence.join("04-saved-again.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    state = stage(
        state,
        &[I("click \"View Sample Collection\"")],
        &evidence.join("05-collection.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    let page = executor::block_on(api.list_collection_items(
        collection,
        ListCollectionItemsRequest::default(),
    ))
    .unwrap();
    assert_eq!(
        page.items
            .iter()
            .filter(|item| item.media_id == media)
            .count(),
        1
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("06-return.png"),
        size,
    );
    assert_eq!(
        format!("{:?}", state.domains.ui.state.view),
        format!("{origin:?}")
    );
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        origin_history
    );

    // A fresh isolated service commits the addition then loses its response.
    // Production effects must read back membership, never resubmit or claim Undo.
    let uncertain_api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    uncertain_api.lose_next_collection_add_response();
    // Keep an earlier service's Added receipt out of this new session.
    let mut state = save_fixture(
        &config,
        uncertain_api.clone(),
        PlayerScenario::DesktopMovieDetail,
    );
    state = stage(
        state,
        &[
            I("click \"Save\""),
            I("type enter"),
            I("type tab"),
            I("type enter"),
        ],
        &evidence.join("07-confirmed-after-uncertain.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(!state.domains.ui.state.collection_save.can_undo());
    assert!(
        !state
            .domains
            .ui
            .state
            .collection_save
            .offers(SaveActionKind::SaveAgain)
    );
    assert_eq!(uncertain_api.collection_add_attempts(), 1);
    state = stage(
        state,
        &[I("type escape")],
        &evidence.join("08-dismissed.png"),
        size,
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    assert_eq!(
        format!("{:?}", state.domains.ui.state.view),
        format!("{origin:?}")
    );

    // Long destinations, a short viewport, and larger user text must leave the
    // selected destination and submit action reachable with visible focus.
    let listed = executor::block_on(
        uncertain_api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap();
    let original = executor::block_on(uncertain_api.get_collection_detail(
        listed.collections[0].identity.id,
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
        uncertain_api.upsert_collection(detail, vec![]);
    }
    state.domains.ui.state.size_provider =
        ferrex_player_ui::infra::design_tokens::SizeProvider::new(
            ferrex_player_ui::infra::design_tokens::ScalingContext::default()
                .with_user_scale(1.5),
        );
    // Open at the original viewport so this part tests the modal itself, not the
    // unrelated detail page's small-window entry layout.
    state = stage(
        state,
        &[I("click \"Save\"")],
        &evidence.join("09-many-destinations.png"),
        size,
    );
    // A settled readback has no attributable Undo. Open refreshes the
    // destinations directly, including the six long names added above.
    let save = &state.domains.ui.state.collection_save;
    assert_eq!(save.state(), Some(LayerState::Choosing));
    assert_eq!(save.layer().unwrap().page.as_ref().unwrap().total, 7);
    state = stage(
        state,
        &[
            I("type enter"),
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type tab"),
        ],
        &evidence.join("10-short-scaled-submit-focus.png"),
        Size::new(740.0, 540.0),
    );
    assert_eq!(
        state.domains.ui.state.collection_save.focus,
        Some(CollectionSaveFocus::Action(SaveActionKind::Submit))
    );
    assert_eq!(uncertain_api.collection_add_attempts(), 1);
    state = stage(
        state,
        &[I("click \"Close\"")],
        &evidence.join("11-short-dismissed.png"),
        Size::new(740.0, 540.0),
    );
    assert!(!state.domains.ui.state.collection_save.visible);

    let series_api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    // Retain the movie-only destination alongside the mixed one.
    let mut mixed = original.collection;
    let mixed_id = CollectionId::new();
    mixed.summary.identity = CollectionIdentity::for_id(mixed_id);
    mixed.summary.title = "Mixed collection".into();
    mixed.summary.media_scope =
        ferrex_core::api::types::collections::CollectionMediaScope::All;
    series_api.upsert_collection(mixed, vec![]);
    let mut series_state = save_fixture(
        &config,
        series_api.clone(),
        PlayerScenario::DesktopSeriesDetail,
    );
    series_state = stage(
        series_state,
        &[I("click \"Save\"")],
        &evidence.join("12-series-chooser.png"),
        size,
    );
    // Only the chooser lists destinations. A settled receipt describes
    // the one collection that was actually changed.
    let save = &series_state.domains.ui.state.collection_save;
    let chooser = save.layer().unwrap();
    assert_eq!(chooser.state, LayerState::Choosing);
    assert_eq!(chooser.page.as_ref().unwrap().total, 1);
    assert_eq!(chooser.destinations[0].key.0, mixed_id.0);
    series_state = stage(
        series_state,
        &[I("type enter"), I("type tab"), I("type enter")],
        &evidence.join("12-series-added.png"),
        size,
    );
    assert!(matches!(
        series_state.domains.ui.state.collection_save.media_id(),
        Some(ferrex_model::MediaID::Series(_))
    ));
    assert_eq!(
        series_state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    let save = &series_state.domains.ui.state.collection_save;
    let receipt = save.layer().unwrap();
    assert_eq!(receipt.destination_key.unwrap().0, mixed_id.0);
    assert_eq!(series_api.collection_add_attempts(), 1);

    fs::write(evidence.join("native-journey-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "entry": "production movie detail, plus separate series detail save", "title": title,
        "services": "isolated in-memory ApiService; no live server or user collection writes",
        "native_input": ["pointer entry and collection revisit", "Tab/Enter select/save/Undo", "Escape closes overlay", "overlay captures outside Home click and ordinary typing"],
        "back": "production NavigateBack message; global keyboard subscription not exercised by iced_test",
        "assertions": ["Added receipt permits Undo", "Undo removes only saved title", "re-save and revisit contains one saved title", "Back restores source view and history depth", "lost response triggers readback without resubmission or Undo", "larger text and short modal expose keyboard Submit and clickable Close", "Escape preserves underlying detail", "series save excludes movie-only destination"],
        "renderer_recreated_between_captures": true,
        "same_application_and_api_state_retained_within_each_journey": true,
        "full_restart_persistence": false
    })).unwrap()).unwrap();
}
