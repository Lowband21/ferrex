//! Real production Search route, history actions, keyboard and modal isolation.
use super::*;
use ferrex_player_ui::domains::ui::{
    messages::UiMessage,
    search_sessions::{
        self, Checkpoint, Focus, Message as Session, SearchCheckpoint,
        history::Store,
    },
};
use iced::{
    Color, Event as InputEvent, Point, Rectangle, Renderer,
    advanced::{
        mouse,
        renderer::Headless,
        widget::{Id, Operation},
    },
    keyboard::{self, Key, Modifiers, key::Named},
};
use iced_test::{
    core::{clipboard, renderer},
    runtime::{UserInterface, user_interface},
};
use uuid::Uuid;
#[derive(Default)]
struct Bounds {
    ids: Vec<Id>,
    found: Vec<(Id, Rectangle)>,
    translation: iced::Vector,
}
impl Operation for Bounds {
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        translation: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&Id::new("history-scroll")) {
            self.translation = translation;
        }
    }

    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(id) = id.filter(|id| self.ids.contains(id)) {
            self.found.push((id.clone(), bounds));
        }
    }
}
fn input(
    ui: &mut UserInterface<'_, DomainMessage, Theme, Renderer>,
    renderer: &mut Renderer,
    events: &[InputEvent],
    at: Option<Point>,
) -> Vec<DomainMessage> {
    let mut out = vec![];
    ui.update(
        events,
        at.map(mouse::Cursor::Available)
            .unwrap_or(mouse::Cursor::Unavailable),
        renderer,
        &mut clipboard::Null,
        &mut out,
    );
    out
}
fn key(named: Named) -> InputEvent {
    InputEvent::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Named(named),
        modified_key: Key::Named(named),
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    })
}
fn capture(
    ui: &mut UserInterface<'_, DomainMessage, Theme, Renderer>,
    renderer: &mut Renderer,
    size: Size,
    path: &Path,
) {
    let mut bytes = vec![];
    for _ in 0..3 {
        let _ = input(
            ui,
            renderer,
            &[InputEvent::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))],
            None,
        );
        ui.draw(
            renderer,
            &Theme::Dark,
            &renderer::Style {
                text_color: Color::from_rgb8(242, 242, 235),
            },
            mouse::Cursor::Unavailable,
        );
        bytes = <Renderer as Headless>::screenshot(
            renderer,
            Size::new(size.width as u32, size.height as u32),
            1.0,
            Color::BLACK,
        );
    }
    write_png(
        path,
        &window::Screenshot::new(
            bytes,
            Size::new(size.width as u32, size.height as u32),
            1.0,
        ),
    )
    .unwrap();
}
fn session(messages: &[DomainMessage]) -> &Session {
    assert_eq!(
        messages.len(),
        1,
        "exactly one action, no bubbling: {messages:?}"
    );
    match &messages[0] {
        DomainMessage::Ui(UiMessage::SearchSession(m)) => m,
        m => panic!("unexpected {m:?}"),
    }
}
#[test]
#[ignore = "native production route and keyboard capture"]
fn native_search_history_entry_and_confirmation() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let out =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&out).unwrap();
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
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopMovieDetail.build(&config);
    let grant = state.content_access.as_ref().unwrap();
    let owner = grant.account_id;
    let server = grant.server_id;
    let store = executor::block_on(Store::open(
        state.server_url.clone(),
        owner,
        server,
    ))
    .unwrap();
    for (index, title) in [
        "The Grand Budapest Hotel",
        "Strange worlds, a little wonder, less menace",
        "Wes Anderson",
        "The Fall",
        "Arrival",
    ]
    .iter()
    .enumerate()
    {
        let record=Checkpoint{version:1,id:Uuid::from_u128(index as u128+1),server_url:state.server_url.clone(),authority:ferrex_core::api::types::semantic_discovery::DiscoveryAuthority{owner_id:owner,server_id:server,policy_revision:grant.policy_revision,corpus_revision:grant.corpus_revision},updated_at:chrono::Utc::now().timestamp_millis()-(index as i64)*60_000,search:SearchCheckpoint{query:title.to_string(),fields:vec![],filters:Default::default(),fuzzy:true,library:None,scroll_y:0.0,card_offsets:Default::default(),series:false,tab_offsets:[0.0;2],selected_group:None},journal:None,legacy:false};
        // Keep one real typed Discovery checkpoint in the existing native route.
        // Its reopen still requires authorized operation readback, never inference.
        let record = if index == 1 {
            let mut value = serde_json::to_value(&record).unwrap();
            value["journal"] = serde_json::json!({
                "version": 2, "server_url": record.server_url,
                "authority": record.authority, "current_request": Uuid::from_u128(100),
                "keeps": [], "excluded": [], "scroll_y": 0.0, "pipeline": {}
            });
            serde_json::from_value(value).unwrap()
        } else {
            record
        };
        executor::block_on(store.save(store.ticket(), record)).unwrap();
    }
    state.domains.ui.state.search_sessions.rows = store.summaries();
    state.domains.ui.state.search_sessions.store = Some(store);
    let _ = search_sessions::fresh(&mut state, None);
    let main = window::Id::unique();
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let draft = Uuid::from_u128(2);
    let first = Uuid::from_u128(1);
    assert_eq!(state.domains.ui.state.search_sessions.row_count(), 4);
    assert!(
        !state
            .domains
            .ui
            .state
            .search_sessions
            .visible_rows()
            .any(|entry| entry.id == draft)
    );
    let open = Focus::Open(first).id();
    let delete = Focus::Delete(first).id();
    let size = Size::new(1440.0, 1080.0);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let mut bounds = Bounds {
        ids: vec![open.clone(), delete.clone()],
        ..Default::default()
    };
    ui.operate(&renderer, &mut bounds);
    let bounds_for = |id: &Id| {
        bounds
            .found
            .iter()
            .find(|(i, _)| i == id)
            .expect("production control visible")
            .1
    };
    let open_rect = bounds_for(&open);
    let delete_rect = bounds_for(&delete);
    assert!(open_rect.x + open_rect.width <= delete_rect.x);
    let events = iced_test::simulator::click().collect::<Vec<_>>();
    assert!(
        matches!(session(&input(&mut ui,&mut renderer,&events,Some(delete_rect.center()))),Session::Delete(id) if *id==first)
    );
    assert!(
        matches!(session(&input(&mut ui,&mut renderer,&events,Some(open_rect.center()))),Session::Resume(id) if *id==first)
    );
    capture(&mut ui, &mut renderer, size, &out.join("entry.png"));
    let messages = input(&mut ui, &mut renderer, &[key(Named::Tab)], None);
    assert!(matches!(
        session(&messages),
        Session::Step { reverse: false, .. }
    ));
    let cache = ui.into_cache();
    let _ = search_sessions::update(
        &mut state,
        Session::Step {
            reverse: false,
            controls: Vec::new(),
        },
    );
    assert_eq!(
        state.domains.ui.state.search_sessions.focused,
        Some(Focus::Back)
    );
    // Traverse to the independent row-delete action using the production reducer.
    let _ = search_sessions::update(
        &mut state,
        Session::Step {
            reverse: false,
            controls: Vec::new(),
        },
    );
    let _ = search_sessions::update(
        &mut state,
        Session::Step {
            reverse: false,
            controls: Vec::new(),
        },
    );
    assert_eq!(
        state.domains.ui.state.search_sessions.focused,
        Some(Focus::Delete(first))
    );
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        size,
        cache,
        &mut renderer,
    );
    assert!(matches!(
        session(&input(&mut ui, &mut renderer, &[key(Named::Enter)], None)),
        Session::Activate
    ));
    capture(
        &mut ui,
        &mut renderer,
        size,
        &out.join("keyboard-delete.png"),
    );
    let cache = ui.into_cache();
    let _ = search_sessions::update(&mut state, Session::History);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        size,
        cache,
        &mut renderer,
    );
    capture(&mut ui, &mut renderer, size, &out.join("history.png"));
    let cache = ui.into_cache();
    let _ = search_sessions::update(&mut state, Session::AskClear);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        size,
        cache,
        &mut renderer,
    );
    capture(
        &mut ui,
        &mut renderer,
        size,
        &out.join("clear-confirmation.png"),
    );
    // Clicking a history row through the scrim dismisses, never reopens/deletes.
    assert!(matches!(
        session(&input(
            &mut ui,
            &mut renderer,
            &events,
            Some(delete_rect.center())
        )),
        Session::CancelClear
    ));
    assert!(matches!(
        session(&input(&mut ui, &mut renderer, &[key(Named::Escape)], None)),
        Session::CancelClear
    ));
    let cache = ui.into_cache();
    let _ = search_sessions::update(&mut state, Session::CancelClear);
    let _ = search_sessions::update(&mut state, Session::BuildCollection);
    let _ = search_sessions::update(&mut state, Session::History);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        size,
        cache,
        &mut renderer,
    );
    let draft_row = Focus::Open(draft).id();
    let mut draft_bounds = Bounds {
        ids: vec![draft_row.clone(), open.clone()],
        ..Default::default()
    };
    ui.operate(&renderer, &mut draft_bounds);
    assert!(draft_bounds.found.iter().any(|(id, _)| id == &draft_row));
    assert!(!draft_bounds.found.iter().any(|(id, _)| id == &open));
    capture(&mut ui, &mut renderer, size, &out.join("draft-history.png"));
    let cache = ui.into_cache();
    let _ = search_sessions::fresh(&mut state, None);
    state.domains.ui.state.size_provider =
        ferrex_player_ui::infra::design_tokens::SizeProvider::new(
            ferrex_player_ui::infra::design_tokens::ScalingContext::default()
                .with_user_scale(1.5),
        );
    state.domains.ui.state.search_sessions.focused = Some(Focus::History);
    let small = Size::new(740.0, 540.0);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        small,
        cache,
        &mut renderer,
    );
    capture(
        &mut ui,
        &mut renderer,
        small,
        &out.join("short-large-history-focus.png"),
    );
    let mut bounds = Bounds {
        ids: vec![Focus::History.id()],
        ..Default::default()
    };
    ui.operate(&renderer, &mut bounds);
    let mut history = bounds.found[0].1;
    history.y -= bounds.translation.y;
    assert!(
        history.y >= 0.0 && history.y + history.height <= small.height + 1.0,
        "keyboard focus must reveal the final history card: {history:?}"
    );
    assert!(matches!(
        session(&input(
            &mut ui,
            &mut renderer,
            &events,
            Some(history.center())
        )),
        Session::History
    ));
    let cache = ui.into_cache();
    let _ = search_sessions::update(&mut state, Session::AskClear);
    let mut ui = UserInterface::build(
        crate::view::view(&state, main),
        small,
        cache,
        &mut renderer,
    );
    capture(
        &mut ui,
        &mut renderer,
        small,
        &out.join("short-large-confirmation.png"),
    );
    let mut bounds = Bounds {
        ids: vec![Focus::Cancel.id(), Focus::Confirm.id()],
        ..Default::default()
    };
    ui.operate(&renderer, &mut bounds);
    for (_, b) in &bounds.found {
        assert!(
            b.y >= 50.0 && b.y + b.height <= small.height,
            "confirmation actions remain visible: {b:?}"
        );
    }
    assert_eq!(bounds.found.len(), 2);
    let confirm = bounds
        .found
        .iter()
        .find(|(id, _)| id == &Focus::Confirm.id())
        .unwrap()
        .1;
    assert!(matches!(
        session(&input(
            &mut ui,
            &mut renderer,
            &events,
            Some(confirm.center())
        )),
        Session::Clear
    ));
}

#[test]
#[ignore = "native registered History route captures with Search and Discovery checkpoints"]
fn history_b2_native_search_discovery_history_reference() {
    native_search_history_entry_and_confirmation();
}
