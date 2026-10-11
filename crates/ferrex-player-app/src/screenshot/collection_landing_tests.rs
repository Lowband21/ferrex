//! Content-first collection revisit with production effects and retained drafts.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::ui::{
        collections::{self, CollectionsMessage},
        tabs::TabId,
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use ferrex_core::api::types::collections::{
    CollectionManualAddItem, CollectionMediaScope, ListCollectionsRequest,
    ManualAddCollectionItemsRequest, UpdateCollectionRequest,
};
use ferrex_core::player_prelude::{MediaID, MovieLike};
use std::sync::Arc;

fn message(value: CollectionsMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(value.into()))
}

#[test]
#[ignore = "visual capture requires native renderer and isolated XDG directories"]
fn native_collection_production_poster_gallery_capture() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("expected native collection fixture"),
    };
    let state = stage(
        state,
        &[message(CollectionsMessage::ToggleEditor(collection))],
        &evidence.join("production-poster-gallery.png"),
        Size::new(1280.0, 900.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert!(
        !collections::collections_tab(&state)
            .unwrap()
            .editor_is_open(collection)
    );
}

#[test]
#[ignore = "diagnostic capture requires cached study JPEGs and native renderer"]
fn native_collection_cached_jpeg_gallery_capture() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let (state, _) = crate::app::presets::pair::fixture(&config);
    let collection = crate::app::presets::pair::collection_id();
    let state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::ViewCollection(collection).into(),
        ))],
        &evidence.join("cached-jpeg-gallery.png"),
        Size::new(1280.0, 900.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_shared_library_read_and_return() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|library| {
            (
                library.id,
                crate::infra::repository::CatalogueReceipt {
                    origin: crate::infra::repository::CatalogueOrigin::Online,
                    authority: Some(grant.clone()),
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
        .set_catalogue_receipts(receipts);
    assert!(
        !crate::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .is_empty()
    );
    api.set_content_access_snapshot(state.content_access.clone());
    state.api_service = api.clone();
    let movie = crate::domains::ui::views::library::catalogue_cards(&state)
        .unwrap()
        .iter()
        .find_map(|card| match card.media?.media_id {
            MediaID::Movie(id) => Some(id),
            _ => None,
        })
        .expect("curated movie fixture");
    let movie_title = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_movie_yoke(&MediaID::Movie(movie))
        .unwrap()
        .get()
        .title()
        .to_string();
    let collection = executor::block_on(
        api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap()
    .collections[0]
        .identity
        .id;
    executor::block_on(api.manual_add_collection_items(
        collection,
        ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id: MediaID::Movie(movie),
                title_override: Some(movie_title),
                position: None,
            }],
            duplicate_policy: None,
            expected_revision: None,
        },
    ))
    .unwrap();
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::SelectDestination(
                    crate::domains::ui::shell_ui::Destination::Home,
                )
                .into(),
            )),
            I("click \"Collections\""),
        ],
        &evidence.join("00-collections-entry.png"),
        size,
    );
    let origin = format!("{:?}", state.domains.ui.state.view);
    state = stage(
        state,
        &[I("click \"Sample Collection\"")],
        &evidence.join("01-members-first.png"),
        size,
    );
    assert!(
        !collections::collections_tab(&state)
            .unwrap()
            .editor_is_open(collection)
    );
    // Reuse a second curated local movie plus the two deliberate missing-details
    // members. This visual run uses no network assets or live service.
    let additional_movie =
        crate::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .iter()
            .find_map(|card| match card.media?.media_id {
                MediaID::Movie(id) if id != movie => Some(id),
                _ => None,
            })
            .expect("second curated movie fixture");
    let additional_title = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_movie_yoke(&MediaID::Movie(additional_movie))
        .unwrap()
        .get()
        .title()
        .to_string();
    executor::block_on(api.update_collection(
        collection,
        UpdateCollectionRequest {
            media_scope: Some(CollectionMediaScope::All),
            ..Default::default()
        },
    ))
    .unwrap();
    executor::block_on(api.manual_add_collection_items(
        collection,
        ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id: MediaID::Movie(additional_movie),
                title_override: Some(additional_title.clone()),
                position: None,
            }],
            duplicate_policy: None,
            expected_revision: None,
        },
    ))
    .unwrap();
    state = stage(
        state,
        &[message(CollectionsMessage::ReloadAfterConflict(collection))],
        &evidence.join("01b-mixed-production-posters.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().item_states[&collection]
            .items
            .len(),
        4
    );
    use crate::domains::ui::collections::{
        commands::CollectionWorkspaceCommand as Command,
        model::CollectionViewOrder,
    };
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
    let original = collections::collections_tab(&state).unwrap().workspaces
        [&collection]
        .published()
        .unwrap()
        .clone();
    assert!(
        !original.complete,
        "legacy pages must not grant edit completeness"
    );
    let writes = (
        api.collection_create_attempts(),
        api.collection_add_attempts(),
    );
    let intent = |command| {
        message(CollectionsMessage::Workspace {
            collection_id: collection,
            command,
        })
    };
    state = stage(
        state,
        &[
            intent(Command::Query("title absent from the fixture".into())),
            intent(Command::Order(CollectionViewOrder::TitleDescending)),
        ],
        &evidence.join("02-filtered-read-only.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .published(),
        Some(&original)
    );
    state = stage(
        state,
        &[
            I("click \"Filters\""),
            I("click \"Reset view\""),
            I("click \"Posters\""),
        ],
        &evidence.join("03-posters.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .view,
        Default::default()
    );
    state = stage(
        state,
        &[I("click \"Wide\"")],
        &evidence.join("04-wide-short.png"),
        Size::new(1100.0, 620.0),
    );
    state = stage(
        state,
        &[I("click \"Details\"")],
        &evidence.join("05-movie-detail.png"),
        size,
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("06-return-collection.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .published(),
        Some(&original)
    );
    assert_eq!(
        (
            api.collection_create_attempts(),
            api.collection_add_attempts()
        ),
        writes
    );
    assert!(
        !collections::collections_tab(&state).unwrap().workspaces[&collection]
            .is_editing()
    );
    assert_details_return_focus(&state, collection, size);
    // Keep Back and Enter in the same native widget cache. Enter must reopen
    // Details; a Play target would leave this view (and emit a playback intent).
    state = stage(
        state,
        &[
            message(CollectionsMessage::MemberAction {
                collection_id: collection,
                item_key: original
                    .members
                    .iter()
                    .find(|member| member.media_id == MediaID::Movie(movie))
                    .unwrap()
                    .item_key
                    .clone(),
                play: false,
            }),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            )),
            I("type enter"),
        ],
        &evidence.join("06b-keyboard-details-return.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail { .. }),
        "Enter after Back must reopen Details"
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("06c-return-after-keyboard.png"),
        size,
    );
    // Extend only this final focus case with the remaining curated titles.
    // The target must be absent from the top-of-list virtual window.
    let extra = crate::domains::ui::views::library::catalogue_cards(&state)
        .unwrap()
        .into_iter()
        .filter_map(|card| {
            let media = card.media?.media_id;
            (media != MediaID::Movie(movie)
                && media != MediaID::Movie(additional_movie))
            .then_some(CollectionManualAddItem {
                media_id: media,
                title_override: Some(card.title),
                position: None,
            })
        })
        .collect();
    executor::block_on(api.manual_add_collection_items(
        collection,
        ManualAddCollectionItemsRequest {
            items: extra,
            duplicate_policy: None,
            expected_revision: None,
        },
    ))
    .unwrap();
    let focus_size = Size::new(1100.0, 900.0);
    state = stage(
        state,
        &[message(CollectionsMessage::ReloadAfterConflict(collection))],
        &evidence.join("08-virtualized-top.png"),
        focus_size,
    );
    let members = collections::collections_tab(&state).unwrap().workspaces
        [&collection]
        .published()
        .unwrap()
        .members
        .clone();
    let target = members
        .get(8)
        .expect("enough curated members for off-screen focus")
        .clone();
    use crate::domains::ui::views::library_surface::{
        self, SurfaceGeometry, SurfaceId, SurfaceState, ViewMode,
    };
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = SurfaceGeometry::new(
        ViewMode::Wide,
        focus_size.width - 32.0,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    let surface_id = SurfaceId::Collection(collection);
    let viewport =
        library_surface::retained(&state).surfaces[&surface_id].viewport_height;
    assert!(
        !geometry
            .visible(
                members.len(),
                &SurfaceState {
                    viewport_height: viewport,
                    ..Default::default()
                }
            )
            .contains(&8),
        "target must start outside the virtualized tree"
    );
    let offset = (8 / geometry.columns) as f32 * geometry.row_height;
    library_surface::retained_mut(&mut state)
        .surface_mut(surface_id)
        .scroll_y = offset;
    state = offscreen_focus_stage(
        state,
        collection,
        target.item_key.clone(),
        focus_size,
        &evidence.join("09-offscreen-back-focus-ring.png"),
        false,
    );
    let returned =
        library_surface::retained(&state).surfaces[&surface_id].scroll_y;
    assert!(
        returned > geometry.row_height,
        "Back must retain a nonzero collection scroll"
    );
    assert!(
        (returned - offset).abs() < 2.0,
        "Back must preserve the target row offset: {returned} vs {offset}"
    );
    assert_details_return_focus(&state, collection, focus_size);
    state = offscreen_focus_stage(
        state,
        collection,
        target.item_key,
        focus_size,
        &evidence.join("10-offscreen-back-enter.png"),
        true,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail {movie_id,..} if MediaID::Movie(movie_id)==target.media_id),
        "same-cache Enter must reopen the exact off-screen member"
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("11-offscreen-return.png"),
        focus_size,
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("07-original-caller.png"),
        size,
    );
    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    // A settled, matching-content visual comparison is separate from the
    // missing-details and off-screen focus acceptance fixtures above.
    let comparison_members: std::collections::HashSet<_> =
        crate::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .iter()
            .take(3)
            .filter_map(|card| card.media.map(|media| media.media_id))
            .collect();
    let comparison_remove =
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .published()
            .unwrap()
            .members
            .iter()
            .filter(|member| !comparison_members.contains(&member.media_id))
            .map(|member| member.item_key.clone())
            .collect();
    executor::block_on(api.manual_remove_collection_items(collection,
        ferrex_core::api::types::collections::ManualRemoveCollectionItemsRequest {
            item_keys:comparison_remove,expected_revision:None,
        }
    )).unwrap();
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::ViewCollection(collection).into(),
            )),
            message(CollectionsMessage::ReloadAfterConflict(collection)),
            intent(Command::ResetView),
        ],
        &evidence.join("12-source-content-comparison.png"),
        size,
    );
    let mut reachability = vec![collection_toolbar_reachability(&state, size)];
    for (name, bounds, scale) in [
        ("13-toolbar-lower-width", Size::new(1100.0, 900.0), 1.0),
        ("14-toolbar-minimum-window", Size::new(400.0, 360.0), 1.0),
        ("15-toolbar-large-text", size, 1.5),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        state =
            stage(state, &[], &evidence.join(format!("{name}.png")), bounds);
        reachability.push(collection_toolbar_reachability(&state, bounds));
    }
    // The production refresh updates shared poster runtime scale as well.
    state.domains.ui.state.scaling_context.set_user_scale(1.0);
    crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    fs::write(
        evidence.join("toolbar-reachability.json"),
        serde_json::to_vec_pretty(&reachability).unwrap(),
    )
    .unwrap();
    fs::write(evidence.join("collection-library-acceptance.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "fixture":"isolated TestApiService with curated local cinema assets and deliberate missing-detail rows",
        "verified":["visible Collections tab and collection card open", "shared Wide and shader Posters", "filter/reset preserve published identity and order", "short window", "movie Details Back restores one exact action; Enter emits Details only", "off-screen virtualized member retains nonzero scroll and exact Details target across same-cache Back/Enter", "same-cache focus ring capture", "Back restores original caller", "view actions add no create/add calls", "legacy pages remain read-only"],
        "not_established":["atomic server Save", "coherent editable read", "live service", "physical input", "phone/TV"]
    })).unwrap()).unwrap();
}

/// Record clipped native control targets without dispatching their messages.
/// These diagnostics expose unapproved responsive composition gaps.
fn collection_toolbar_reachability(
    state: &State,
    size: Size,
) -> serde_json::Value {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    let window = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut controls = vec![];
    for label in [
        "Filters",
        "Saved order",
        "Wide",
        "Posters",
        "Edit",
        "Details ▾",
    ] {
        let mut ui = iced_test::Simulator::with_size(
            Program::settings(&program),
            size,
            program.view(state, window),
        );
        let target = ui.find(label).unwrap();
        let bounds = target.bounds();
        // The selector can retain bounds beyond the physical viewport.
        // A real pointer can only click its intersection with the window.
        let visible = target.visible_bounds().and_then(|bounds| {
            bounds.intersection(&iced::Rectangle::with_size(size))
        });
        let click = visible.is_some_and(|bounds| {
            ui.point_at(bounds.center());
            ui.simulate(iced_test::simulator::click())
                .contains(&iced::event::Status::Captured)
        });
        let emitted: Vec<_> = ui
            .into_messages()
            .map(|message| format!("{message:?}"))
            .collect();
        controls.push(serde_json::json!({
            "label":label,
            "bounds":{"x":bounds.x,"y":bounds.y,"width":bounds.width,"height":bounds.height},
            "visible_bounds":visible.map(|b|serde_json::json!({"x":b.x,"y":b.y,"width":b.width,"height":b.height})),
            "native_click_captured":click,
            "emitted_but_not_dispatched":emitted,
            "messages_dispatched":0,
        }));
    }
    serde_json::json!({"width":size.width,"height":size.height,"user_scale":state.domains.ui.state.scaling_context.user_scale,"controls":controls})
}

/// Inspect the production widget tree and exact production return operation.
/// This also asserts the emitted Enter intent, before any playback dispatcher.
fn assert_details_return_focus(
    state: &State,
    collection: ferrex_core::api::types::collections::CollectionId,
    size: Size,
) {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    inspect_details_return_focus(&program, state, collection, size);
}
fn inspect_details_return_focus<
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
>(
    program: &P,
    state: &State,
    collection: ferrex_core::api::types::collections::CollectionId,
    size: Size,
) {
    use iced::advanced::{
        renderer::Headless,
        widget::{Operation, operation::Focusable},
    };
    use iced_test::{
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    #[derive(Default)]
    struct Count(usize);
    impl Operation for Count {
        fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
            children(self);
        }
        fn focusable(
            &mut self,
            _: Option<&iced::widget::Id>,
            _: iced::Rectangle,
            state: &mut dyn Focusable,
        ) {
            self.0 += usize::from(state.is_focused());
        }
    }
    let mut renderer = executor::block_on(<P::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let mut ui = UserInterface::build(
        program.view(
            state,
            state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                .unwrap(),
        ),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let task = collections::restore_collection_member_focus(state, collection);
    let mut stream = iced_test::runtime::task::into_stream(task).unwrap();
    executor::block_on(async {
        while let Some(action) = stream.next().await {
            if let iced_test::runtime::Action::Widget(mut operation) = action {
                ui.operate(&renderer, operation.as_mut());
            }
        }
    });
    let mut count = Count::default();
    ui.operate(&renderer, &mut count);
    assert_eq!(count.0, 1, "Back must focus exactly one control");
    let key = iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
    let event = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: iced::keyboard::key::Physical::Unidentified(
            iced::keyboard::key::NativeCode::Unidentified,
        ),
        location: iced::keyboard::Location::Standard,
        modifiers: iced::keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut messages = vec![];
    let _ = ui.update(
        &[event],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert_eq!(messages.len(), 1, "Enter must emit exactly one intent");
    assert!(
        matches!(&messages[0], DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Collections(CollectionsMessage::MemberAction { collection_id, play: false, .. })) if *collection_id == collection),
        "Enter must emit Details, never Play: {messages:?}"
    );
}

/// The pinned screenshot consumes the cache, so capture only at the end. This
/// keeps actual Back operations and optional Enter in one emulator widget tree.
fn offscreen_focus_stage(
    mut state: State,
    collection: ferrex_core::api::types::collections::CollectionId,
    key: ferrex_core::api::types::collections::CollectionMemberKey,
    size: Size,
    output: &Path,
    enter: bool,
) -> State {
    state.windows = crate::domains::ui::windows::WindowManager::default();
    let theme = crate::domains::ui::theme::MediaServerTheme::theme_for_state(
        &state, None,
    );
    let retained = std::cell::RefCell::new(Some(state));
    let preset = iced::Preset::new("OffscreenCollectionFocus", move || {
        let state = retained.borrow_mut().take().unwrap();
        let task =
            collections::restore_collection_detail_scroll(&state, collection);
        (state, task)
    });
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![preset],
    );
    let (sender, mut receiver) = mpsc::channel(100);
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        Program::presets(&program).first(),
    )
    .unwrap();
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
    settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    emulator.update(
        &program,
        DomainMessage::Ui(
            CollectionsMessage::MemberAction {
                collection_id: collection,
                item_key: key,
                play: false,
            }
            .into(),
        ),
    );
    settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    emulator.update(
        &program,
        DomainMessage::Ui(UiShellMessage::NavigateBack.into()),
    );
    settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    if enter {
        emulator.run(
            &program,
            iced_test::Instruction::parse("type enter").unwrap(),
        );
        wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
        settle(&mut emulator, &program, &mut receiver, 150).unwrap();
    }
    let pixels = emulator.screenshot(&program, &theme, 1.0);
    write_png(output, &pixels).unwrap();
    emulator.into_state().0
}
