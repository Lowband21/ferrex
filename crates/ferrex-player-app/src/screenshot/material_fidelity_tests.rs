//! Full-shell material evidence over authorized local cinema fixtures. Naming
//! phases are explicitly controlled presentation states, qualified by two real
//! read-only loopback HTTP requests; no save/receipt/durability result is claimed.
use super::{
    collection_save_tests::{Step, stage},
    *,
};
use ferrex_core::api::types::collection_authoring::*;
use ferrex_core::{api::types::collections::*, player_prelude::AuthToken};
use ferrex_player_api::ApiClient;
use ferrex_player_ui::domains::ui::{
    collections::{self, CollectionsMessage as C, state::BrowseSavePhase},
    shell_ui::{Destination, Scope},
    tabs::{CollectionsTabState, TabId, TabState},
    types::ViewState,
};
use ferrex_player_ui::infra::{
    services::api::ApiService, testing::stubs::TestApiService,
};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
};

fn shell(message: UiShellMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(message.into()))
}
fn collections_tab_mut(state: &mut State) -> &mut CollectionsTabState {
    match state.tab_manager.get_tab_mut(TabId::Collections) {
        Some(TabState::Collections(tab)) => tab,
        _ => panic!("material fixture requires its production collections tab"),
    }
}
fn receipts(state: &mut State) {
    let grant = state.content_access.clone().unwrap();
    let values = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|library| {
            (
                library.id,
                ferrex_player_repository::CatalogueReceipt {
                    origin: ferrex_player_repository::CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(values);
}
/// Keep the real cache while applying the task returned by the production Tab
/// intent. The screenshot emulator does not establish this operation/cache gate.
fn scoped_keyboard_close<P>(program: &P, mut state: State, size: Size) -> State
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
    .unwrap();
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let key = |named| {
        let key = iced::keyboard::Key::Named(named);
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let mut ui = UserInterface::build(
        program.view(&state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let mut messages = vec![];
    ui.update(
        &[key(iced::keyboard::key::Named::Tab)],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(
        matches!(
            messages.as_slice(),
            [DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                    C::BrowseSaveFocusNext(false)
                )
            )]
        ),
        "Native Tab must emit only modal focus traversal: {messages:?}"
    );
    let cache = ui.into_cache();
    let task = program.update(&mut state, messages.pop().unwrap());
    let mut ui = UserInterface::build(
        program.view(&state, window),
        size,
        cache,
        &mut renderer,
    );
    let mut stream = iced_test::runtime::task::into_stream(task)
        .expect("production Tab focus task");
    let mut widget_operations = 0;
    executor::block_on(async {
        while let Some(action) = stream.next().await {
            match action {
                iced_test::runtime::Action::Widget(mut operation) => {
                    widget_operations += 1;
                    loop {
                        ui.operate(&renderer, operation.as_mut());
                        match operation.finish() {
                            iced::advanced::widget::operation::Outcome::Chain(next) => operation = next,
                            iced::advanced::widget::operation::Outcome::None
                            | iced::advanced::widget::operation::Outcome::Some(()) => break,
                        }
                    }
                }
                _ => panic!(
                    "Tab must not dispatch an application/network action"
                ),
            }
        }
    });
    assert_eq!(widget_operations, 1);
    ui.update(
        &[key(iced::keyboard::key::Named::Enter)],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(
        matches!(
            messages.as_slice(),
            [DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                    C::CancelBrowseSave
                )
            )]
        ),
        "Modal-scoped Enter must emit Close only, never caller/Save/retry: {messages:?}"
    );
    drop(ui);
    let _ = program.update(&mut state, messages.pop().unwrap());
    state
}

/// Full production tree and shader, warm synchronous screenshots. Includes CPU
/// draw/readback on llvmpipe, not a hardware GPU frame-rate or input-latency claim.
fn render_cost<P>(program: &P, state: &State, size: Size, output: &Path)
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
    .unwrap();
    // This read-only renderer uses the same main route without booting a new app.
    let window = window::Id::unique();
    let mut ui = UserInterface::build(
        program.view(state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let theme = program.theme(state, window).unwrap();
    let style = program.style(state, &theme);
    let mut clipboard = clipboard::Null;
    let mut times = vec![];
    for frame in 0..9 {
        let start = Instant::now();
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
        let rgba = renderer.screenshot(
            iced_test::core::Size::new(size.width as u32, size.height as u32),
            1.0,
            style.background_color,
        );
        assert_eq!(rgba.len(), size.width as usize * size.height as usize * 4);
        if frame >= 3 {
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let mut ordered = times.clone();
    ordered.sort_by(f64::total_cmp);
    fs::write(output,serde_json::to_vec_pretty(&json!({"backend":"Vulkan llvmpipe, synchronous full-shell draw/readback","warm_frames_ms":times,"median_ms":ordered[ordered.len()/2],"maximum_ms":ordered.last(),"shader_bound":"128 taps only in reflected region;1 sharp sample; taps outside reflection image use ink; no derivative texture, CPU blur or readback in production","physical_gpu_performance":false})).unwrap()).unwrap();
}

#[test]
#[ignore = "explicit native renderer, local cinema assets and isolated XDG required"]
fn native_shared_card_and_full_shell_naming_materials() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    receipts(&mut state);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    state.api_service = api.clone();
    let cards =
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
            .unwrap();
    let selected: Vec<_> = cards
        .into_iter()
        .filter(|card| {
            matches!(
                card.title.as_str(),
                "Annihilation" | "Arrival" | "Blade Runner 2049"
            )
        })
        .collect();
    assert_eq!(selected.len(), 3);
    let id = executor::block_on(
        api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap()
    .collections[0]
        .identity
        .id;
    let initial = executor::block_on(
        api.list_collection_items(id, ListCollectionItemsRequest::default()),
    )
    .unwrap();
    executor::block_on(api.manual_remove_collection_items(
        id,
        ManualRemoveCollectionItemsRequest {
            item_keys: initial.items.into_iter().map(|m| m.item_key).collect(),
            expected_revision: None,
        },
    ))
    .unwrap();
    executor::block_on(
        api.manual_add_collection_items(
            id,
            ManualAddCollectionItemsRequest {
                items: selected
                    .iter()
                    .map(|card| CollectionManualAddItem {
                        media_id: card.media.unwrap().media_id,
                        title_override: Some(card.title.clone()),
                        position: None,
                    })
                    .collect(),
                duplicate_policy: None,
                expected_revision: None,
            },
        ),
    )
    .unwrap();
    let size = Size::new(1280.0, 900.0);
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::BrowseAll)),
            shell(UiShellMessage::ViewCollection(id)),
        ],
        &output.join("01-three-source-subjects.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==id)
    );
    let identities: Vec<_> =
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .members
            .iter()
            .map(|m| m.media_id)
            .collect();
    assert_eq!(identities.len(), 3);
    let program = app::application(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
    );
    render_cost(&program, &state, size, &output.join("render-cost.json"));
    let movie = selected
        .iter()
        .find(|c| c.title == "Arrival")
        .unwrap()
        .media
        .unwrap()
        .media_id;
    let ferrex_core::player_prelude::MediaID::Movie(movie_id) = movie else {
        panic!("movie")
    };
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewMovieDetails(movie_id)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("02-exact-details-return.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==id)
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .members
            .iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        identities
    );
    state.domains.ui.state.scaling_context.set_user_scale(1.5);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    state = stage(
        state,
        &[],
        &output.join("03-three-subjects-150-constrained.png"),
        Size::new(1100.0, 700.0),
    );
    assert_eq!(state.domains.ui.state.size_provider.scale, 1.5);
    state.domains.ui.state.scaling_context.set_user_scale(1.0);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    // Missing real fields stay absent; no new lookup or invented metadata.
    if let Ok(ferrex_core::player_prelude::Media::Movie(mut missing)) =
        state.domains.ui.state.repo_accessor.get(&movie)
    {
        let library = missing.library_id;
        missing.details.primary_backdrop_iid = None;
        missing.details.primary_poster_iid = None;
        missing.details.overview = None;
        missing.details.release_date = None;
        missing.details.runtime = None;
        missing.details.genres.clear();
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(
                ferrex_core::player_prelude::Media::Movie(missing),
                &library,
            )
            .unwrap();
        state.domains.ui.state.movie_yoke_cache.remove(&movie_id.0);
    }
    state = stage(
        state,
        &[],
        &output.join("04-missing-art-and-metadata.png"),
        size,
    );
    if std::env::var_os("FERREX_MATERIAL_C1_ONLY").is_some() {
        fs::write(output.join("c1-journey.json"), serde_json::to_vec_pretty(&json!({
            "passed": true,
            "source_revision": std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok(),
            "subjects": selected.iter().map(|c|c.title.clone()).collect::<Vec<_>>(),
            "checks": ["same authorized three subjects", "Details/Back retains exact membership identities", "unchanged150percent geometry", "real missing artwork/metadata fallback"],
            "limits": ["C3/focus source bytes unchanged; their accepted native proof is inherited, not rerun", "Approved037: vertical reflection depth uses source005 image-to-reading proportion; physical fidelity and hardware cost remain separate acceptance gates", "Software render/readback timing is not hardware performance acceptance"]
        })).unwrap()).unwrap();
        return;
    }
    // Production Begin creates its current authority/origin. Drop its unpolled
    // Task, then install qualified, controlled view phases; no write is sent.
    state = stage(
        state,
        &[shell(UiShellMessage::NavigateBack)],
        &output.join("05-browse-caller.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    let qualified = {
        let identity = state.content_access.clone().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let account = identity.account_id;
        let server = identity.server_id;
        let join = thread::spawn(move || {
            let replies = [
                json!({"status":"success","data":identity.snapshot()}),
                json!({"status":"success","data":{"schema_version":1,"browse_query_v1":true,"atomic_edit_v1":false,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100,"max_batch_edits":0}}),
            ];
            let mut requests = vec![];
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(8);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind()
                                == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("loopback fixture: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut buffer = [0; 4096];
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let request = String::from_utf8(bytes).unwrap();
                assert!(request.starts_with("GET "));
                requests.push(request.lines().next().unwrap().to_string());
                let body = reply.to_string();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            requests
        });
        let qualified = executor::block_on(async {
            client
                .set_token(Some(AuthToken {
                    access_token: "material-fixture".into(),
                    refresh_token: "material-fixture".into(),
                    expires_in: 3600,
                    session_id: None,
                    device_session_id: None,
                    user_id: None,
                    scope: Default::default(),
                }))
                .await;
            client
                .collection_authoring_session(account, server)
                .await
                .unwrap()
        });
        assert_eq!(join.join().unwrap().len(), 2);
        qualified
    };
    let mut query = CollectionBrowseQuery {
        filters: Default::default(),
        search: None,
        expression: None,
        sort: Default::default(),
    };
    query.filters.media_type =
        Some(ferrex_core::query::types::MediaTypeFilter::Movie);
    query.filters.genres = vec!["Science fiction".into()];
    let input = BrowseCollectionInput::Expression {
        query: query.clone(),
    };
    let request = CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: uuid::Uuid::new_v4(),
        title: "Movie night".into(),
        input: input.clone(),
        expected_observation: BrowseCollectionObservation {
            query_hash: "controlled-query".into(),
            authority: qualified.authority().clone(),
            ordered_membership_hash: "controlled-membership".into(),
            member_count: 12,
        },
    };
    let intent = qualified
        .prepare_create(request.clone())
        .unwrap()
        .stored_intent()
        .unwrap();
    let preview = BrowseCollectionPreview {
        schema_version: 1,
        normalized_query: query,
        observation: request.expected_observation,
        complete: true,
        sample: vec![],
        warnings: vec![],
    };
    let _ = collections::authoring::update_browse(
        &mut state,
        C::BeginBrowseSave(input),
    );
    let draft = collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap();
    draft.title = request.title;
    draft.phase = BrowseSavePhase::Ready {
        session: qualified.clone(),
        preview: preview.clone(),
    };
    state = stage(
        state,
        &[],
        &output.join("06-naming-ready-full-shell.png"),
        size,
    );
    assert!(collections::authoring::browse_save_visible(&state));
    let generation = collections::collections_tab(&state)
        .unwrap()
        .browse_save
        .as_ref()
        .unwrap()
        .generation;
    let operation = intent.operation_id();
    collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap()
        .phase = BrowseSavePhase::Submitting {
        session: qualified.clone(),
        operation_id: operation,
        intent: intent.clone(),
        preview: Some(preview),
    };
    state = stage(
        state,
        &[],
        &output.join("07-naming-writing-full-shell.png"),
        size,
    );
    state = stage(
        state,
        &[Step::Input("click \"Close\"")],
        &output.join("08-writing-close-keeps-caller.png"),
        size,
    );
    assert!(!collections::authoring::browse_save_visible(&state));
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    let draft = collections_tab_mut(&mut state)
        .browse_save
        .as_mut()
        .unwrap();
    assert_eq!(draft.generation, generation);
    assert!(
        matches!(draft.phase,BrowseSavePhase::Submitting {operation_id,..} if operation_id==operation)
    );
    draft.visible = true;
    draft.phase = BrowseSavePhase::Unknown {
        session: qualified,
        operation_id: operation,
        intent,
    };
    draft.result_checked = true;
    state = stage(
        state,
        &[],
        &output.join("09-naming-unknown-full-shell.png"),
        size,
    );
    state.domains.ui.state.scaling_context.set_user_scale(1.5);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    state = stage(
        state,
        &[],
        &output.join("10-naming-unknown-150-short.png"),
        Size::new(900.0, 500.0),
    );
    assert!(collections::authoring::browse_save_visible(&state));
    state = scoped_keyboard_close(&program, state, Size::new(900.0, 500.0));
    state = stage(
        state,
        &[],
        &output.join("11-unknown-close-retains-operation.png"),
        Size::new(900.0, 500.0),
    );
    let draft = collections::collections_tab(&state)
        .unwrap()
        .browse_save
        .as_ref()
        .unwrap();
    assert_eq!(draft.generation, generation);
    assert!(
        matches!(draft.phase,BrowseSavePhase::Unknown {operation_id,..} if operation_id==operation)
    );
    assert!(!draft.visible);
    fs::write(output.join("journey.json"),serde_json::to_vec_pretty(&json!({"passed":true,"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok(),"subjects":selected.iter().map(|c|c.title.clone()).collect::<Vec<_>>(),"cards":"production authorized catalogue/collection projection, local cached cinema assets; same identity after Details/Back","naming":"full production shell; current authority/origin from production Begin; session qualified by two read-only local HTTP GETs; controlled Ready/Writing/Unknown phases; no POST or receipt/durability claim","close":"native Writing Close and Unknown Tab-to-Close/Enter preserve caller, generation and original operation","geometry":"current card bounds, art strip, poster overlap, text sizes, dialog width and content unchanged; constrained150percent captures for review","limits":["No physical/HDR/minimum-device acceptance","No hardware GPU performance claim","C2 model/constructor changes remain held","Existing poster/flip/auth/virtualization logic unchanged; no broad repeated suite"]})).unwrap()).unwrap();
}
