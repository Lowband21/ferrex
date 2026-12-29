//! Content-first collection revisit with production effects and retained drafts.
use super::collection_save_tests::{Step, click_control, stage};
use super::*;
use ferrex_core::api::types::collections::{
    CollectionManualAddItem, CollectionMediaScope, ListCollectionsRequest,
    ManualAddCollectionItemsRequest, UpdateCollectionRequest,
};
use ferrex_core::player_prelude::{MediaID, MovieLike};
use ferrex_player_ui::{
    domains::ui::{
        collections::{self, CollectionsMessage},
        tabs::TabId,
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use sha2::Digest;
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
        .set_catalogue_receipts(receipts);
    assert!(
        !ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .is_empty()
    );
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    // Use the catalogue's grant for the summary probe. Curated titles
    // resolve locally and the two uncatalogued examples stay unavailable.
    api.set_home_rows_fixture(
        ferrex_player_ui::infra::testing::stubs::api::HomeRowsFixture {
            stamp:
                ferrex_core::api::types::catalog_indices::AllLibraryIndexStamp {
                    account_id: grant.account_id,
                    server_id: grant.server_id,
                    policy_revision: grant.policy_revision,
                    corpus_revision: grant.corpus_revision,
                    catalog_sequence: 1,
                    watch_sequence: 1,
                },
            rows: vec![],
        },
    );
    state.api_service = api.clone();
    let movie =
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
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
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::SelectDestination(
                ferrex_player_ui::domains::ui::shell_ui::Destination::Home,
            )
            .into(),
        ))],
        &evidence.join("00-home.png"),
        size,
    );
    let open = click_control(&state, size, "global-Collections");
    state = stage(
        state,
        &[I(&open)],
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
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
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
    use ferrex_player_ui::domains::ui::collections::{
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
        &[I("click \"Reset view\""), I("click \"Posters\"")],
        &evidence.join("03-posters.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .view,
        Default::default()
    );
    let movie_member = original
        .members
        .iter()
        .find(|member| member.media_id == MediaID::Movie(movie))
        .unwrap();
    // Mix pointer and keyboard on the *turned* third member. The back
    // must keep focus, and so must the front after returning from Details.
    let position = click_control(
        &state,
        size,
        collections::collection_action_focus_id(
            collection,
            &movie_member.item_key,
            false,
        ),
    )
    .replacen("click", "move", 1);
    state = stage(
        state,
        &[
            I(&position),
            I("click right"),
            Step::Frames(30),
            I("type enter"),
        ],
        &evidence.join("03b-poster-menu-details.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id} if movie_id==movie)
    );
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    let back = || {
        Step::Message(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))
    };
    state = stage(
        state,
        &[back(), I("type enter")],
        &evidence.join("03c-reopened-member.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id} if movie_id==movie)
    );
    state = stage(
        state,
        &[back()],
        &evidence.join("03d-poster-return.png"),
        size,
    );
    state = stage(
        state,
        &[I("click \"Wide\"")],
        &evidence.join("04-wide-short.png"),
        Size::new(1100.0, 620.0),
    );
    // Return to the three-column view before locating the third member.
    state = stage(state, &[], &evidence.join("04-wide.png"), size);
    let details = click_control(
        &state,
        size,
        collections::collection_action_focus_id(
            collection,
            &movie_member.item_key,
            false,
        ),
    );
    state = stage(
        state,
        &[I(&details)],
        &evidence.join("05-movie-detail.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail {movie_id,..} if movie_id==movie)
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
    assert_details_return_focus(
        &state,
        collection,
        &movie_member.item_key,
        size,
    );
    // Keep Back and Enter in the same native widget cache. Enter must reopen
    // Details; a Play target would leave this view (and emit a playback intent).
    state = stage(
        state,
        &[
            message(CollectionsMessage::MemberAction {
                collection_id: collection,
                item_key: movie_member.item_key.clone(),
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
    let extra =
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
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
    use ferrex_player_ui::domains::ui::views::library_surface::{
        self, SurfaceId, SurfaceState, ViewMode,
    };
    let geometry = ferrex_player_ui::domains::ui::views::collections::geometry(
        &state,
        ViewMode::Wide,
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
    assert_details_return_focus(
        &state,
        collection,
        &target.item_key,
        focus_size,
    );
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
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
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
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state =
            stage(state, &[], &evidence.join(format!("{name}.png")), bounds);
        reachability.push(collection_toolbar_reachability(&state, bounds));
    }
    // The production refresh updates shared poster runtime scale as well.
    state.domains.ui.state.scaling_context.set_user_scale(1.0);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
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

/// Measure the visible trigger at each width. When a command folds into a
/// menu, record the menu opener separately from the command it leads to.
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
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut controls = vec![];
    for (label, direct) in [
        ("Filters", "filters"),
        ("Saved order", "sort"),
        ("Wide", "wide"),
        ("Posters", "posters"),
        ("Edit", "edit"),
        ("Details ▾", "details"),
    ] {
        let mut ui = iced_test::Simulator::with_size(
            Program::settings(&program),
            size,
            program.view(state, window),
        );
        let mode = matches!(direct, "wide" | "posters").then_some("mode");
        let more = (direct != "edit").then_some("more");
        let (trigger, bounds, visible) = [Some(direct), mode, more]
            .into_iter()
            .flatten()
            .find_map(|name| {
                let id = format!("collection-toolbar-{name}");
                let target = ui.find(iced_test::selector::id(id)).ok()?;
                Some((name, target.bounds(), target.visible_bounds()))
            })
            .unwrap_or_else(|| {
                panic!("missing {label} and its menu at {size:?}")
            });
        let visible = visible
            .and_then(|b| b.intersection(&iced::Rectangle::with_size(size)));
        assert!(
            visible.is_some(),
            "{label} via {trigger} is clipped at {size:?}"
        );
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
            "trigger":trigger,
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
    expected: &ferrex_core::api::types::collections::CollectionMemberKey,
    size: Size,
) {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    inspect_details_return_focus(&program, state, collection, expected, size);
}
fn inspect_details_return_focus<
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
>(
    program: &P,
    state: &State,
    collection: ferrex_core::api::types::collections::CollectionId,
    expected: &ferrex_core::api::types::collections::CollectionMemberKey,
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
                .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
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
    use ferrex_player_ui::domains::ui::{
        interaction_ui::InteractionMessage, messages::UiMessage,
    };
    assert!(
        matches!(
            &messages[..],
            [
                DomainMessage::Ui(UiMessage::Interaction(
                    InteractionMessage::MediaFocus(target)
                )),
                DomainMessage::Ui(UiMessage::Collections(
                    CollectionsMessage::MemberAction {
                        collection_id, item_key, play: false
                    }
                ))
            ] if *collection_id == collection && item_key == expected
                && target == &collections::collection_action_focus_id(
                    collection, expected, false
                )
        ),
        "Enter must remember the focused action and open that title’s details once: {messages:?}"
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
    state.windows =
        ferrex_player_ui::domains::ui::windows::WindowManager::default();
    let theme =
        ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(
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

/// Same-cache resize checks protect action identity across the responsive plans.
#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_toolbar026_focus_reflow() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let id = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("collection"),
    };
    state = stage(
        state,
        &[message(CollectionsMessage::ToggleEditor(id))],
        &PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap())
            .join("reflow-seed.png"),
        Size::new(1280.0, 900.0),
    );
    let mut detail = match collections::collections_tab(&state)
        .unwrap()
        .detail_state(id)
    {
        ferrex_player_ui::domains::ui::tabs::CollectionDetailLoadState::Loaded(detail) => {
            detail
        }
        other => panic!("detail: {other:?}"),
    };
    detail.summary.owner.owner_type =
        ferrex_core::api::types::collections::CollectionOwnerType::User;
    detail.summary.owner.user_id =
        Some(state.content_access.as_ref().unwrap().account_id);
    detail.summary.visibility =
        ferrex_core::api::types::collections::CollectionVisibility::Private;
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::DetailLoaded {
            collection_id: id,
            result: Ok(detail),
        },
    );
    let program = app::application_with_presets(config, vec![]);
    toolbar026_reflow_with_program(&program, &state);
    toolbar026_focus_with_program(
        &program,
        &mut state,
        id,
        Size::new(800.0, 900.0),
        collections::state::CollectionToolbarPanel::Mode,
        Some((
            Size::new(400.0, 360.0),
            collections::state::CollectionToolbarPanel::More,
        )),
    );
}

fn toolbar026_reflow_with_program<
    Pg: Program<State = State, Message = DomainMessage, Theme = Theme>,
>(
    program: &Pg,
    state: &State,
) {
    use iced::advanced::renderer::Headless;
    use iced_test::{
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut renderer = executor::block_on(<Pg::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let key = iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
    let enter = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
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
    #[derive(Default)]
    struct FocusId(Option<iced::widget::Id>);
    impl iced::advanced::widget::Operation for FocusId {
        fn traverse(
            &mut self,
            children: &mut dyn FnMut(
                &mut dyn iced::advanced::widget::Operation,
            ),
        ) {
            children(self);
        }
        fn focusable(
            &mut self,
            id: Option<&iced::widget::Id>,
            _: iced::Rectangle,
            state: &mut dyn iced::advanced::widget::operation::Focusable,
        ) {
            if state.is_focused() {
                self.0 = id.cloned();
            }
        }
    }
    let mut evidence = vec![];
    let mut failures = vec![];
    for (target, from, to, retained) in [
        ("collection-toolbar-sort", 1280.0, 400.0, false),
        ("collection-toolbar-wide", 1280.0, 800.0, false),
        ("collection-toolbar-mode", 800.0, 400.0, false),
        ("collection-toolbar-edit", 1280.0, 400.0, true),
        ("collection-toolbar-edit", 400.0, 1280.0, true),
        ("collection-toolbar-more", 400.0, 600.0, true),
        ("collection-toolbar-more", 400.0, 800.0, false),
        ("collection-title-filter", 1280.0, 400.0, false),
        ("collection-toolbar-query", 400.0, 1280.0, false),
    ] {
        let mut ui = UserInterface::build(
            program.view(&state, window),
            Size::new(from, 900.0),
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut focus = iced::advanced::widget::operation::focusable::focus(
            iced::widget::Id::new(target),
        );
        ui.operate(&renderer, &mut focus);
        let mut before = vec![];
        ui.update(
            &[enter.clone()],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut before,
        );
        let mut initial = FocusId::default();
        ui.operate(&renderer, &mut initial);
        assert_eq!(
            initial.0,
            Some(iced::widget::Id::new(target)),
            "source must be focused"
        );
        if target != "collection-title-filter" {
            assert_eq!(before.len(), 1, "source activation: {target}");
        }
        let cache = ui.into_cache();
        let mut ui = UserInterface::build(
            program.view(&state, window),
            Size::new(to, 900.0),
            cache,
            &mut renderer,
        );
        let mut after = vec![];
        ui.update(
            &[enter.clone()],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut after,
        );
        let before_text = format!("{before:?}");
        let after_text = format!("{after:?}");
        let mut focused = FocusId::default();
        ui.operate(&renderer, &mut focused);
        let expected_id = if retained {
            target
        } else {
            match target {
                "collection-toolbar-wide" => "collection-toolbar-mode",
                "collection-toolbar-more" => "collection-toolbar-details",
                "collection-title-filter" => "collection-toolbar-query",
                "collection-toolbar-query" => "collection-title-filter",
                _ => "collection-toolbar-more",
            }
        };
        let safe_focus = focused.0 == Some(iced::widget::Id::new(expected_id));
        let safe_message = if retained {
            before_text == after_text
        } else if expected_id == "collection-title-filter" {
            after.is_empty()
        } else if expected_id == "collection-toolbar-details" {
            matches!(
                &after[..],
                [DomainMessage::Ui(
                    ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                        CollectionsMessage::ToggleDetails(_)
                    )
                )]
            )
        } else {
            let expected = match expected_id {
                "collection-toolbar-mode" => {
                    collections::state::CollectionToolbarPanel::Mode
                }
                "collection-toolbar-query" => {
                    collections::state::CollectionToolbarPanel::Query
                }
                _ => collections::state::CollectionToolbarPanel::More,
            };
            matches!(&after[..],[DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Toolbar {action:collections::state::CollectionToolbarAction::Open(panel),..}))] if *panel==expected)
        };
        let safe = safe_focus && safe_message;
        evidence.push(serde_json::json!({"target":target,"from":from,"to":to,"retained":retained,"before":before_text,"after":after_text,"safe":safe,"expected_focus":expected_id,"focused_after":format!("{:?}",focused.0)}));
        if !safe {
            failures.push(evidence.last().unwrap().clone());
        }
    }
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    );
    fs::create_dir_all(&output).unwrap();
    fs::write(
        output.join("toolbar026-focus-reflow.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    assert!(
        failures.is_empty(),
        "responsive action identity changed: {failures:#?}"
    );
}

/// Smallest foundation-owned failure: one action changes identity in the same slot.
#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_toolbar026_shared_focus_identity() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    use ferrex_player_ui::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
    use iced::advanced::renderer::Headless;
    use iced_test::{
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let control = |id| {
        keyboard_action_with_id(
            iced::widget::button(iced::widget::text(id)).on_press(id),
            id,
            1.0,
            id,
        )
    };
    let size = Size::new(400.0, 100.0);
    let mut ui = UserInterface::build(
        control("sort"),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    ui.operate(
        &renderer,
        &mut iced::advanced::widget::operation::focusable::focus(
            iced::widget::Id::new("sort"),
        ),
    );
    let cache = ui.into_cache();
    let mut ui =
        UserInterface::build(control("edit"), size, cache, &mut renderer);
    let key = iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
    let mut messages = vec![];
    ui.update(
        &[iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::write(output.join("toolbar026-shared-focus-repro.json"),serde_json::to_vec_pretty(&serde_json::json!({"steps":["build keyboard_action_with_id sort","focus sort via native operation","rebuild keyboard_action_with_id edit using the same cache","Enter"],"messages":messages,"expected":[],"dependency":"cb08e0cb21305c0442ab153544f0d8b1bdc76518"})).unwrap()).unwrap();
    assert!(
        messages.is_empty(),
        "replacing a shared action ID must not inherit focus: {messages:?}"
    );
}

/// New 026 composition evidence. Pointer messages are inspected before write
/// dispatch; the only HTTP is two isolated session-qualification GETs.
#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_toolbar026_responsive_access() {
    use collections::state::{
        CollectionToolbarAction as A, CollectionToolbarPanel as P,
    };
    use ferrex_core::api::types::collection_authoring::*;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    );
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let id = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("collection"),
    };
    let size = Size::new(1280.0, 900.0);
    state = stage(
        state,
        &[message(CollectionsMessage::ToggleEditor(id))],
        &evidence.join("00-roomy-read.png"),
        size,
    );
    let mut owned_detail = match collections::collections_tab(&state)
        .unwrap()
        .detail_state(id)
    {
        ferrex_player_ui::domains::ui::tabs::CollectionDetailLoadState::Loaded(detail) => {
            detail
        }
        other => panic!("expected seeded detail: {other:?}"),
    };
    owned_detail.summary.owner.owner_type =
        ferrex_core::api::types::collections::CollectionOwnerType::User;
    owned_detail.summary.owner.user_id =
        Some(state.content_access.as_ref().unwrap().account_id);
    owned_detail.summary.visibility =
        ferrex_core::api::types::collections::CollectionVisibility::Private;
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::DetailLoaded {
            collection_id: id,
            result: Ok(owned_detail),
        },
    );
    let mut observations = vec![];
    let cases = [
        ("roomy", size, 1.0),
        ("lower", Size::new(1100.0, 900.0), 1.0),
        ("minimum", Size::new(400.0, 360.0), 1.0),
        ("large", size, 1.5),
        ("combined", Size::new(400.0, 360.0), 1.5),
    ];
    for (name, size, scale) in cases {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[],
            &evidence.join(format!("01-{name}-read.png")),
            size,
        );
        observations.push(toolbar026_probe(&state, size, false));
    }
    let minimum = Size::new(400.0, 360.0);
    toolbar026_click(&mut state, minimum, "collection-toolbar-query");
    {
        let program = app::application_with_presets(config.clone(), vec![]);
        let window = state
            .windows
            .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
            .unwrap();
        let mut ui = iced_test::Simulator::with_size(
            Program::settings(&program),
            minimum,
            program.view(&state, window),
        );
        ui.click(iced::widget::Id::new("collection-title-filter"))
            .unwrap();
        ui.typewrite("Copper");
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.iter().any(|m|matches!(m,DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Workspace {command:collections::commands::CollectionWorkspaceCommand::Query(q),..})) if q=="Copper")));
        for message in messages {
            if let DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                    m,
                ),
            ) = message
            {
                let _ = collections::update_collections_ui(&mut state, m);
            }
        }
    }
    state = stage(
        state,
        &[],
        &evidence.join("02-combined-query-retained.png"),
        minimum,
    );
    toolbar026_popup_header(&state, minimum, true);
    toolbar026_focus_return(&mut state, id, minimum, P::Query);
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .view
            .title_query,
        "Copper"
    );
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Toolbar {
            collection_id: id,
            action: A::Close,
        },
    );
    toolbar026_click(&mut state, minimum, "collection-toolbar-more");
    toolbar026_scroll_menu(
        &state,
        minimum,
        &evidence.join("03-combined-more-scrolled.png"),
    );
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Toolbar {
            collection_id: id,
            action: A::Close,
        },
    );
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Workspace {
            collection_id: id,
            command:
                collections::commands::CollectionWorkspaceCommand::ResetView,
        },
    );
    let (client, qualification_thread) = toolbar026_client(&state);
    let grant = state.content_access.as_ref().unwrap();
    let session = executor::block_on(
        client.collection_authoring_session(grant.account_id, grant.server_id),
    )
    .unwrap();
    let qualification = qualification_thread.join().unwrap();
    let published = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
    let authority = session.authority().clone();
    let observation = CollectionEditObservation {
        definition_revision: published.detail.summary.version.revision,
        authority: authority.clone(),
        live_version: None,
        ordered_membership_hash: "a".repeat(64),
        member_count: published.members.len(),
    };
    let snapshot = CollectionEditableSnapshot {
        schema_version: 1,
        state: CollectionAuthoringState {
            schema_version: 1,
            collection_id: id,
            definition_revision: published.detail.summary.version.revision,
            title: published.detail.summary.title.clone(),
            duplicate_policy: published.detail.summary.duplicate_policy,
            definition: CollectionAuthoringDefinition::Manual,
            authority,
        },
        observation,
        items: published
            .members
            .iter()
            .map(|m| CollectionEditableMember {
                item_key: m.item_key.clone(),
                position: m.position,
                media_id: Some(m.media_id),
                title: Some(m.title.clone()),
                availability: CollectionEditableAvailability::Available,
            })
            .collect(),
        complete: true,
    };
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::EditSnapshotLoaded {
            collection_id: id,
            result: Ok((session.clone(), snapshot.clone(), None)),
        },
    );
    assert!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .is_editing()
    );
    for (name, size, scale) in cases {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[],
            &evidence.join(format!("04-{name}-ready.png")),
            size,
        );
        observations.push(toolbar026_probe(&state, size, true));
    }
    toolbar026_click(&mut state, minimum, "collection-toolbar-actions");
    state = stage(
        state,
        &[],
        &evidence.join("05-combined-actions.png"),
        minimum,
    );
    toolbar026_scroll_menu(
        &state,
        minimum,
        &evidence.join("06-combined-actions-scrolled.png"),
    );
    toolbar026_focus_return(&mut state, id, minimum, P::Actions);
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Toolbar {
            collection_id: id,
            action: A::Close,
        },
    );
    let mut request = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .edit_request(uuid::Uuid::now_v7())
        .unwrap();
    request.title = Some("Original retained Save name".into());
    let original = session
        .prepare_edits(id, request)
        .unwrap()
        .stored_intent()
        .unwrap();
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Workspace {
            collection_id: id,
            command:
                collections::commands::CollectionWorkspaceCommand::CancelEdit,
        },
    );
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::EditSnapshotLoaded {
            collection_id: id,
            result: Ok((session, snapshot, Some(original.clone()))),
        },
    );
    state = stage(
        state,
        &[],
        &evidence.join("07-combined-unknown.png"),
        minimum,
    );
    observations.push(toolbar026_probe(&state, minimum, true));
    toolbar026_click(&mut state, minimum, "collection-toolbar-check");
    state = stage(
        state,
        &[],
        &evidence.join("08-combined-original-save.png"),
        minimum,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .original_save(),
        Some(&original)
    );
    toolbar026_popup_header(&state, minimum, false);
    toolbar026_focus_return(&mut state, id, minimum, P::OriginalSave);
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .original_save(),
        Some(&original)
    );
    fs::write(evidence.join("toolbar026-observations.json"),serde_json::to_vec_pretty(&serde_json::json!({"cases":observations,"qualification_gets":qualification,"write_requests":0,"unknown_fixture":"real qualified immutable request supplied through existing restart completion; no journal or receipt check executed","original_operation":original.operation_id(),"original_body_sha256":format!("{:x}",sha2::Sha256::digest(original.request_bytes()))})).unwrap()).unwrap();
}

fn toolbar026_click(state: &mut State, size: Size, focus_id: &'static str) {
    let messages = {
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
        ui.click(iced::widget::Id::new(focus_id)).unwrap();
        ui.into_messages().collect::<Vec<_>>()
    };
    assert_eq!(messages.len(), 1, "{focus_id}: {messages:?}");
    for message in messages {
        if let DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                message,
            ),
        ) = message
        {
            let _ = collections::update_collections_ui(state, message);
        }
    }
}
fn toolbar026_probe(
    state: &State,
    size: Size,
    editing: bool,
) -> serde_json::Value {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut controls = vec![];
    let mut centers = vec![];
    for key in [
        "collection-toolbar-query",
        "collection-title-filter",
        "collection-toolbar-filters",
        "collection-toolbar-sort",
        "collection-toolbar-mode",
        "collection-toolbar-wide",
        "collection-toolbar-posters",
        "collection-toolbar-more",
        "collection-toolbar-actions",
        "collection-toolbar-edit",
        "collection-toolbar-cancel",
        "collection-toolbar-save",
        "collection-toolbar-check",
        "collection-toolbar-details",
    ] {
        let mut ui = iced_test::Simulator::with_size(
            Program::settings(&program),
            size,
            program.view(state, window),
        );
        let Ok(target) = ui.find(iced::widget::Id::new(key)) else {
            continue;
        };
        let b = target.bounds();
        assert!(
            b.x >= 0.0
                && b.y >= 0.0
                && b.x + b.width <= size.width + 0.5
                && b.y + b.height <= size.height + 0.5,
            "{key} outside {size:?}: {b:?}"
        );
        centers.push(b.center_y());
        ui.point_at(b.center());
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        controls.push(serde_json::json!({"id":key,"bounds":{"x":b.x,"y":b.y,"width":b.width,"height":b.height},"messages":messages.iter().map(|m|format!("{m:?}")).collect::<Vec<_>>() }));
        if key == "collection-toolbar-cancel" {
            let unknown = collections::collections_tab(state)
                .unwrap()
                .workspaces
                .values()
                .any(|w| w.original_save().is_some());
            if unknown {
                assert!(messages.is_empty(), "Unknown must disable Cancel");
            } else {
                assert!(matches!(&messages[..],[DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Workspace {command:collections::commands::CollectionWorkspaceCommand::CancelEdit,..}))]));
            }
        }
        if key == "collection-toolbar-check" {
            assert!(matches!(&messages[..],[DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Toolbar {action:collections::state::CollectionToolbarAction::CheckOriginal,..}))]));
        }
        if key == "collection-toolbar-edit" {
            assert!(matches!(
                &messages[..],
                [DomainMessage::Ui(
                    ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                        CollectionsMessage::LoadEditSnapshot(_)
                    )
                )]
            ));
        }
        if key == "collection-toolbar-wide"
            || key == "collection-toolbar-posters"
        {
            assert!(matches!(
                &messages[..],
                [DomainMessage::Ui(
                    ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                        CollectionsMessage::ChangeViewMode { .. }
                    )
                )]
            ));
        }
        if key == "collection-toolbar-save" {
            assert!(
                matches!(
                    &messages[..],
                    [DomainMessage::Ui(
                        ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                            CollectionsMessage::SubmitEdits(_)
                        )
                    )]
                ),
                "direct Save must emit original production Submit"
            );
        }
    }
    assert!(
        centers.iter().all(|y| (y - centers[0]).abs() < 2.0),
        "controls must share one row: {centers:?}"
    );
    for required in if editing {
        vec!["collection-toolbar-actions", "collection-toolbar-cancel"]
    } else {
        vec!["collection-toolbar-edit"]
    } {
        assert!(
            controls.iter().any(|c| c["id"] == required),
            "missing {required}"
        );
    }
    assert!(
        controls.iter().any(|c| c["id"]
            == if editing {
                "collection-toolbar-save"
            } else {
                "collection-toolbar-query"
            })
            || controls.iter().any(|c| c["id"]
                == if editing {
                    "collection-toolbar-check"
                } else {
                    "collection-title-filter"
                })
    );
    serde_json::json!({"size":[size.width,size.height],"scale":state.domains.ui.state.scaling_context.user_scale,"editing":editing,"controls":controls})
}
/// The approved pinned header must leave the query visible before any scroll.
fn toolbar026_popup_header(state: &State, size: Size, query: bool) {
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
    let header = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-header"))
        .unwrap()
        .bounds();
    let scroll = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-scroll"))
        .unwrap()
        .bounds();
    let close = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-close"))
        .unwrap()
        .bounds();
    let panel = ui
        .find(iced::widget::Id::new("collection-toolbar-panel"))
        .unwrap()
        .bounds();
    assert!(
        header.x >= panel.x
            && header.x + header.width <= panel.x + panel.width + 0.5,
        "header exceeds panel: {header:?} {panel:?}"
    );
    assert!(
        close.x >= panel.x
            && close.x + close.width <= panel.x + panel.width + 0.5,
        "close exceeds panel: {close:?} {panel:?}"
    );
    assert!(
        header.y + header.height <= scroll.y + 0.5,
        "header must be above body: {header:?} {scroll:?}"
    );
    assert!(
        header.contains(close.center()),
        "Close stays in pinned header"
    );
    assert!(
        close.width >= 50.0 && close.height >= 60.0,
        "a cell of the kit's bar with large text {close:?}"
    );
    if query {
        let field = ui
            .find(iced::widget::Id::new("collection-title-filter"))
            .unwrap()
            .bounds();
        assert!(
            field.y >= scroll.y
                && field.y + field.height <= scroll.y + scroll.height + 0.5,
            "query must be fully visible before scrolling: {field:?} {scroll:?}"
        );
    }
    if !query {
        let back = ui
            .find(iced::widget::Id::new("collection-toolbar-panel-back"))
            .unwrap()
            .bounds();
        assert!(
            header.contains(back.center()) && back.width >= 50.0,
            "Back remains in the pinned header"
        );
        let mut back_ui = iced_test::Simulator::with_size(
            Program::settings(&program),
            size,
            program.view(state, window),
        );
        back_ui
            .click(iced::widget::Id::new("collection-toolbar-panel-back"))
            .unwrap();
        assert!(matches!(&back_ui.into_messages().collect::<Vec<_>>()[..],[DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Toolbar {action:collections::state::CollectionToolbarAction::Open(collections::state::CollectionToolbarPanel::Actions),..}))]));
    }
    ui.click(iced::widget::Id::new("collection-toolbar-panel-close"))
        .unwrap();
    assert!(matches!(
        &ui.into_messages().collect::<Vec<_>>()[..],
        [DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                CollectionsMessage::Toolbar {
                    action: collections::state::CollectionToolbarAction::Close,
                    ..
                }
            )
        )]
    ));
}

fn toolbar026_scroll_menu(state: &State, size: Size, output: &Path) {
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
    let panel = ui
        .find(iced::widget::Id::new("collection-toolbar-panel"))
        .unwrap()
        .bounds();
    assert!(
        panel.x >= 0.0
            && panel.y >= 0.0
            && panel.x + panel.width <= size.width + 0.5
            && panel.y + panel.height <= size.height + 0.5,
        "panel clipped {panel:?}"
    );
    let header = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-header"))
        .unwrap()
        .bounds();
    let close = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-close"))
        .unwrap()
        .bounds();
    assert!(
        header.x >= panel.x
            && header.x + header.width <= panel.x + panel.width + 0.5,
        "header exceeds panel: {header:?} {panel:?}"
    );
    assert!(
        close.x >= panel.x
            && close.x + close.width <= panel.x + panel.width + 0.5,
        "close exceeds panel: {close:?} {panel:?}"
    );
    let target = ui.find("Collection Details").unwrap();
    assert!(
        target.visible_bounds().is_none(),
        "long menu must start with lower action out of view"
    );
    let scroll = ui
        .find(iced::widget::Id::new("collection-toolbar-panel-scroll"))
        .unwrap()
        .bounds();
    ui.point_at(scroll.center());
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -40.0 },
    })]);
    assert_eq!(
        ui.find(iced::widget::Id::new("collection-toolbar-panel-header"))
            .unwrap()
            .bounds(),
        header,
        "header must remain pinned while scrolling"
    );
    assert_eq!(
        ui.find(iced::widget::Id::new("collection-toolbar-panel-close"))
            .unwrap()
            .bounds(),
        close,
        "Close must remain pinned while scrolling"
    );
    let target = ui.find("Collection Details").unwrap();
    let visible = target
        .visible_bounds()
        .and_then(|b| b.intersection(&iced::Rectangle::with_size(size)))
        .expect("scrolled action is visible");
    ui.point_at(visible.center());
    ui.simulate(iced_test::simulator::click());
    let theme =
        ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(
            state, None,
        );
    assert!(ui.snapshot(&theme).unwrap().matches_image(output).unwrap());
    assert!(ui.into_messages().any(|m| matches!(
        m,
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                CollectionsMessage::ToggleDetails(_)
            )
        )
    )));
}

fn toolbar026_client(
    state: &State,
) -> (
    ferrex_player_api::ApiClient,
    std::thread::JoinHandle<Vec<String>>,
) {
    use ferrex_core::player_prelude::AuthToken;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let grant = state.content_access.as_ref().unwrap().clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let join = std::thread::spawn(move || {
        let mut requests = vec![];
        for data in [
            serde_json::to_value(grant.snapshot()).unwrap(),
            serde_json::json!({"schema_version":1,"browse_query_v1":true,"atomic_edit_v1":true,"live_order_v1":true,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":1000,"max_batch_edits":1000}),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut bytes = vec![];
            loop {
                let mut buf = [0; 2048];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if bytes.windows(4).any(|b| b == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(bytes).unwrap();
            assert!(request.starts_with("GET "));
            requests.push(request.lines().next().unwrap().to_owned());
            let body =
                serde_json::json!({"status":"success","data":data}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        requests
    });
    let client = ferrex_player_api::ApiClient::new(url);
    executor::block_on(client.set_token(Some(AuthToken {
        access_token: "toolbar026-fixture".into(),
        refresh_token: "toolbar026-fixture".into(),
        expires_in: 3600,
        session_id: None,
        device_session_id: None,
        user_id: None,
        scope: Default::default(),
    })));
    (client, join)
}

/// Escape and Enter run on one renderer/cache, with actual production focus
/// operations applied across the closed/open widget-tree transition.
fn toolbar026_focus_return(
    state: &mut State,
    id: ferrex_core::api::types::collections::CollectionId,
    size: Size,
    panel: collections::state::CollectionToolbarPanel,
) {
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    toolbar026_focus_with_program(&program, state, id, size, panel, None);
}
fn toolbar026_focus_with_program<
    Pg: Program<State = State, Message = DomainMessage, Theme = Theme>,
>(
    program: &Pg,
    state: &mut State,
    id: ferrex_core::api::types::collections::CollectionId,
    size: Size,
    panel: collections::state::CollectionToolbarPanel,
    resize: Option<(Size, collections::state::CollectionToolbarPanel)>,
) {
    use collections::state::{
        CollectionToolbarAction as A, CollectionToolbarPanel as P,
    };
    use iced::advanced::renderer::Headless;
    use iced_test::{
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    let mut renderer = executor::block_on(<Pg::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    macro_rules! apply_native_operations {
        ($task:expr,$ui:expr) => {
            if let Some(mut stream)=iced_test::runtime::task::into_stream($task) {
                executor::block_on(async {
                    while let Some(action)=stream.next().await {
                        if let iced_test::runtime::Action::Widget(mut op)=action {
                            loop {
                                $ui.operate(&renderer,op.as_mut());
                                match op.finish() {
                                    iced::advanced::widget::operation::Outcome::Chain(next)=>op=next,
                                    _=>break,
                                }
                            }
                        }
                    }
                });
            }
        };
    }
    let open = collections::update_collections_ui(
        state,
        CollectionsMessage::Toolbar {
            collection_id: id,
            action: A::Open(panel),
        },
    )
    .task;
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut ui = UserInterface::build(
        program.view(state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    apply_native_operations!(open, ui);
    if panel == P::Query {
        let theme =
            ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(
                state, None,
            );
        ui.draw(
            &mut renderer,
            &theme,
            &iced::advanced::renderer::Style {
                text_color: iced::Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        let pixels = renderer.screenshot(
            iced::Size::new(size.width as u32, size.height as u32),
            1.0,
            iced::Color::BLACK,
        );
        let screenshot = iced::window::Screenshot::new(
            pixels,
            iced::Size::new(size.width as u32, size.height as u32),
            1.0,
        );
        write_png(
            &PathBuf::from(
                std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap(),
            )
            .join("02b-query-native-focus.png"),
            &screenshot,
        )
        .unwrap();
    }
    let key_event = |named| {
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
    if panel == P::Actions {
        #[derive(Default)]
        struct FocusView {
            focused: Option<(iced::widget::Id, iced::Rectangle)>,
            scroll: Option<(iced::Rectangle, iced::Vector)>,
        }
        impl iced::advanced::widget::Operation for FocusView {
            fn traverse(
                &mut self,
                children: &mut dyn FnMut(
                    &mut dyn iced::advanced::widget::Operation,
                ),
            ) {
                children(self);
            }
            fn focusable(
                &mut self,
                id: Option<&iced::widget::Id>,
                bounds: iced::Rectangle,
                state: &mut dyn iced::advanced::widget::operation::Focusable,
            ) {
                if state.is_focused() {
                    self.focused = id.cloned().map(|id| (id, bounds));
                }
            }
            fn scrollable(
                &mut self,
                id: Option<&iced::widget::Id>,
                bounds: iced::Rectangle,
                _: iced::Rectangle,
                translation: iced::Vector,
                _: &mut dyn iced::advanced::widget::operation::Scrollable,
            ) {
                if id
                    == Some(&iced::widget::Id::new(
                        "collection-toolbar-panel-scroll",
                    ))
                {
                    self.scroll = Some((bounds, translation));
                }
            }
        }
        let mut reached = false;
        for _ in 0..24 {
            let mut navigation = vec![];
            ui.update(
                &[key_event(iced::keyboard::key::Named::Tab)],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut navigation,
            );
            assert!(matches!(
                &navigation[..],
                [DomainMessage::Ui(
                    ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                        CollectionsMessage::Toolbar {
                            action: A::FocusNext(false),
                            ..
                        }
                    )
                )]
            ));
            let cache = ui.into_cache();
            let traversal = collections::update_collections_ui(
                state,
                CollectionsMessage::Toolbar {
                    collection_id: id,
                    action: A::FocusNext(false),
                },
            )
            .task;
            let window = state
                .windows
                .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
                .unwrap();
            ui = UserInterface::build(
                program.view(state, window),
                size,
                cache,
                &mut renderer,
            );
            apply_native_operations!(traversal, ui);
            let mut focus = FocusView::default();
            ui.operate(&renderer, &mut focus);
            if let Some((target, bounds)) = focus.focused {
                if target
                    == iced::widget::Id::from(
                        "collection-toolbar-menu-Collection Details".to_owned(),
                    )
                {
                    let (viewport, offset) = focus.scroll.expect("menu scroll");
                    let center = bounds.center() - offset;
                    assert!(
                        viewport.contains(center),
                        "Tab must reveal its action: {bounds:?} {viewport:?} {offset:?}"
                    );
                    let theme=ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(state,None);
                    ui.draw(
                        &mut renderer,
                        &theme,
                        &iced::advanced::renderer::Style {
                            text_color: iced::Color::WHITE,
                        },
                        mouse::Cursor::Unavailable,
                    );
                    let pixels = renderer.screenshot(
                        iced::Size::new(size.width as u32, size.height as u32),
                        1.0,
                        iced::Color::BLACK,
                    );
                    let screenshot = iced::window::Screenshot::new(
                        pixels,
                        iced::Size::new(size.width as u32, size.height as u32),
                        1.0,
                    );
                    write_png(
                        &PathBuf::from(
                            std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
                                .unwrap(),
                        )
                        .join("06b-keyboard-menu-focus.png"),
                        &screenshot,
                    )
                    .unwrap();
                    reached = true;
                    break;
                }
            }
        }
        assert!(
            reached,
            "Tab must reach the lower Collection Details action"
        );
        let mut close_reached = false;
        for _ in 0..24 {
            let mut navigation = vec![];
            ui.update(
                &[key_event(iced::keyboard::key::Named::Tab)],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut navigation,
            );
            let cache = ui.into_cache();
            let traversal = collections::update_collections_ui(
                state,
                CollectionsMessage::Toolbar {
                    collection_id: id,
                    action: A::FocusNext(false),
                },
            )
            .task;
            let window = state
                .windows
                .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
                .unwrap();
            ui = UserInterface::build(
                program.view(state, window),
                size,
                cache,
                &mut renderer,
            );
            apply_native_operations!(traversal, ui);
            let mut focus = FocusView::default();
            ui.operate(&renderer, &mut focus);
            if focus.focused.is_some_and(|(target, _)| {
                target
                    == iced::widget::Id::new("collection-toolbar-panel-close")
            }) {
                let mut activation = vec![];
                ui.update(
                    &[key_event(iced::keyboard::key::Named::Enter)],
                    mouse::Cursor::Unavailable,
                    &mut renderer,
                    &mut clipboard::Null,
                    &mut activation,
                );
                assert!(matches!(
                    &activation[..],
                    [DomainMessage::Ui(
                        ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                            CollectionsMessage::Toolbar {
                                action: A::Close,
                                ..
                            }
                        )
                    )]
                ));
                let theme=ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(state,None);
                ui.draw(
                    &mut renderer,
                    &theme,
                    &iced::advanced::renderer::Style {
                        text_color: iced::Color::WHITE,
                    },
                    mouse::Cursor::Unavailable,
                );
                let pixels = renderer.screenshot(
                    iced::Size::new(size.width as u32, size.height as u32),
                    1.0,
                    iced::Color::BLACK,
                );
                let screenshot = iced::window::Screenshot::new(
                    pixels,
                    iced::Size::new(size.width as u32, size.height as u32),
                    1.0,
                );
                write_png(
                    &PathBuf::from(
                        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap(),
                    )
                    .join("06c-pinned-header-close-focus.png"),
                    &screenshot,
                )
                .unwrap();
                close_reached = true;
                break;
            }
        }
        assert!(
            close_reached,
            "Tab must reach pinned Close and Enter must emit Close"
        );
    }
    let (size, expected_panel) = resize.unwrap_or((size, panel));
    if resize.is_some() {
        let cache = ui.into_cache();
        let window = state
            .windows
            .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
            .unwrap();
        ui = UserInterface::build(
            program.view(state, window),
            size,
            cache,
            &mut renderer,
        );
    }
    let mut messages = vec![];
    ui.update(
        &[key_event(iced::keyboard::key::Named::Escape)],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(
        matches!(
            &messages[..],
            [DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                    CollectionsMessage::Toolbar {
                        action: A::Close,
                        ..
                    }
                )
            )]
        ),
        "Escape must close only the panel: {messages:?}"
    );
    let cache = ui.into_cache();
    let close = collections::update_collections_ui(
        state,
        CollectionsMessage::Toolbar {
            collection_id: id,
            action: A::Close,
        },
    )
    .task;
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut ui = UserInterface::build(
        program.view(state, window),
        size,
        cache,
        &mut renderer,
    );
    apply_native_operations!(close, ui);
    messages.clear();
    ui.update(
        &[key_event(iced::keyboard::key::Named::Enter)],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert!(
        matches!(&messages[..],[DomainMessage::Ui(ferrex_player_ui::domains::ui::messages::UiMessage::Collections(CollectionsMessage::Toolbar {action:A::Open(p),..}))] if *p==expected_panel)
            || (panel == P::OriginalSave
                && matches!(
                    &messages[..],
                    [DomainMessage::Ui(
                        ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                            CollectionsMessage::Toolbar {
                                action: A::CheckOriginal,
                                ..
                            }
                        )
                    )]
                )),
        "Enter must return to the exact trigger: {messages:?}"
    );
    drop(ui);
    for message in messages {
        if let DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::Collections(m),
        ) = message
        {
            let _ = collections::update_collections_ui(state, m);
        }
    }
}

/// Approved035 local interaction gate. Production native input and task effects
/// drive Add/Back/Undo; service Save/readback is a separate frozen-fixture gate.
#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_edit035_candidate_return_and_undo() {
    use collections::{
        commands::CollectionWorkspaceCommand as C, model::CollectionViewOrder,
    };
    use ferrex_core::api::types::collection_authoring::*;
    use ferrex_player_ui::domains::ui::views::library_surface::{
        self, ItemKey, SurfaceId, ViewMode,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let id = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("collection fixture"),
    };
    let size = Size::new(1280., 600.);
    state = stage(
        state,
        &[message(CollectionsMessage::ToggleEditor(id))],
        &output.join("035-00-read.png"),
        size,
    );
    let mut detail = match collections::collections_tab(&state)
        .unwrap()
        .detail_state(id)
    {
        ferrex_player_ui::domains::ui::tabs::CollectionDetailLoadState::Loaded(d) => d,
        _ => panic!("loaded detail"),
    };
    detail.summary.owner.owner_type =
        ferrex_core::api::types::collections::CollectionOwnerType::User;
    detail.summary.owner.user_id =
        Some(state.content_access.as_ref().unwrap().account_id);
    detail.summary.visibility =
        ferrex_core::api::types::collections::CollectionVisibility::Private;
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::DetailLoaded {
            collection_id: id,
            result: Ok(detail),
        },
    );
    let published = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
    let (client, server) = toolbar026_client(&state);
    let grant = state.content_access.as_ref().unwrap();
    let session = executor::block_on(
        client.collection_authoring_session(grant.account_id, grant.server_id),
    )
    .unwrap();
    server.join().unwrap();
    let authority = session.authority().clone();
    let snapshot = CollectionEditableSnapshot {
        schema_version: 1,
        state: CollectionAuthoringState {
            schema_version: 1,
            collection_id: id,
            definition_revision: published.detail.summary.version.revision,
            title: published.detail.summary.title.clone(),
            duplicate_policy: published.detail.summary.duplicate_policy,
            definition: CollectionAuthoringDefinition::Manual,
            authority: authority.clone(),
        },
        observation: CollectionEditObservation {
            definition_revision: published.detail.summary.version.revision,
            authority,
            live_version: None,
            ordered_membership_hash: "035-native-fixture".into(),
            member_count: published.members.len(),
        },
        items: published
            .members
            .iter()
            .map(|m| CollectionEditableMember {
                item_key: m.item_key.clone(),
                position: m.position,
                media_id: Some(m.media_id),
                title: Some(m.title.clone()),
                availability: CollectionEditableAvailability::Available,
            })
            .collect(),
        complete: true,
    };
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::EditSnapshotLoaded {
            collection_id: id,
            result: Ok((session, snapshot, None)),
        },
    );
    let published = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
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
        .set_catalogue_receipts(receipts);
    let catalogue =
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
            .unwrap();
    let original = published.members[0].clone();
    let candidate_media = catalogue
        .iter()
        .filter_map(|c| c.media)
        .find(|r| {
            matches!(r.media_id, MediaID::Movie(_))
                && !published.members[1..]
                    .iter()
                    .any(|m| m.media_id == r.media_id)
        })
        .expect("disclosed fixture candidate")
        .media_id;
    let other = published
        .members
        .iter()
        .find(|m| m.item_key != original.item_key)
        .unwrap()
        .clone();
    let command = |command| {
        message(CollectionsMessage::Workspace {
            collection_id: id,
            command,
        })
    };
    state = stage(
        state,
        &[
            command(C::Remove(original.item_key.clone())),
            command(C::Query(other.title.clone())),
            command(C::Order(CollectionViewOrder::TitleDescending)),
            command(C::Select {
                key: other.item_key.clone(),
                selected: true,
            }),
        ],
        &output.join("035-01-member-context.png"),
        size,
    );
    let sid = SurfaceId::Collection(id);
    let surface = library_surface::retained_mut(&mut state).surface_mut(sid);
    surface.scroll_y = 37.;
    surface.anchor = Some(ItemKey("035-return-anchor".into()));
    surface.focused = Some(ItemKey("035-return-focus".into()));
    let before = surface.clone();
    let before_mode = library_surface::retained(&state).preferences.mode(sid);
    let picker_mode = match before_mode {
        ViewMode::Posters => ViewMode::Wide,
        ViewMode::Wide => ViewMode::Posters,
    };
    state = stage(
        state,
        &[
            Step::Input("click \"Actions\""),
            Step::Input("click \"Add titles\""),
        ],
        &output.join("035-02-candidates.png"),
        size,
    );
    let candidate = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .library_input()
        .unwrap()
        .rows
        .iter()
        .find(|m| m.media_id == candidate_media)
        .expect("candidate seed")
        .item_key
        .clone();
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .selected_visible_count(),
        0
    );
    state = stage(
        state,
        &[
            command(C::Select {
                key: candidate,
                selected: true,
            }),
            Step::Input("click \"Actions\""),
            Step::Input("click \"Add selected titles\""),
            message(CollectionsMessage::Toolbar {
                collection_id: id,
                action: collections::state::CollectionToolbarAction::Close,
            }),
            message(CollectionsMessage::ChangeViewMode {
                collection_id: id,
                mode: picker_mode,
            }),
        ],
        &output.join("035-03-add-staged.png"),
        size,
    );
    assert_eq!(
        library_surface::retained(&state).preferences.mode(sid),
        picker_mode
    );
    let back = click_control(&state, size, "collection-candidate-back");
    state = stage(
        state,
        &[Step::Input(&back), Step::Input("type enter")],
        &output.join("035-04-return.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .toolbar_panel,
        Some(collections::state::CollectionToolbarPanel::Actions),
        "Back must restore real native Actions focus for Enter"
    );
    state = stage(
        state,
        &[message(CollectionsMessage::Toolbar {
            collection_id: id,
            action: collections::state::CollectionToolbarAction::Close,
        })],
        &output.join("035-04b-return-focus.png"),
        size,
    );
    let w = &collections::collections_tab(&state).unwrap().workspaces[&id];
    assert_eq!(w.view.title_query, other.title);
    assert_eq!(w.view.order, CollectionViewOrder::TitleDescending);
    assert!(w.is_selected(&other.item_key));
    assert_eq!(
        library_surface::retained(&state).preferences.mode(sid),
        before_mode
    );
    let returned = &library_surface::retained(&state).surfaces[&sid];
    assert_eq!(returned.anchor, before.anchor);
    assert_eq!(returned.focused, before.focused);
    assert_eq!(
        returned.scroll_y, before.scroll_y,
        "Back restores captured member scroll"
    );
    let request = w.edit_request(uuid::Uuid::new_v4()).unwrap();
    assert!(request.edits.iter().any(|e|matches!(e,CollectionEdit::Add {media_id,..} if *media_id==candidate_media)));
    state = stage(
        state,
        &[
            Step::Input("click \"Actions\""),
            Step::Input("click \"Undo last change\""),
            Step::Input("click \"Undo last change\""),
        ],
        &output.join("035-05-repeat-undo.png"),
        size,
    );
    let w = &collections::collections_tab(&state).unwrap().workspaces[&id];
    assert!(
        w.edit_request(uuid::Uuid::new_v4())
            .unwrap()
            .edits
            .is_empty()
    );
    assert_eq!(w.published().unwrap(), &published);
    state = stage(
        state,
        &[
            message(CollectionsMessage::Toolbar {
                collection_id: id,
                action: collections::state::CollectionToolbarAction::Close,
            }),
            Step::Input("click \"Actions\""),
            Step::Input("click \"Add titles\""),
            message(CollectionsMessage::ChangeViewMode {
                collection_id: id,
                mode: picker_mode,
            }),
            Step::Input("click \"Cancel\""),
        ],
        &output.join("035-06-candidate-cancel.png"),
        size,
    );
    let w = &collections::collections_tab(&state).unwrap().workspaces[&id];
    assert!(!w.is_editing());
    assert_eq!(w.view, Default::default());
    assert_eq!(
        library_surface::retained(&state).preferences.mode(sid),
        before_mode
    );
    assert_eq!(w.published().unwrap(), &published);

    fs::write(output.join("035-local-observations.json"),serde_json::to_vec_pretty(&serde_json::json!({"native_inputs":["Actions","Add titles","Add selected titles","Back","Undo last change twice"],"member_query_restored":other.title,"member_order_restored":"title_descending","member_selection_restored":true,"mode_restored":true,"anchor_restored":true,"focus_intent_restored":true,"captured_scroll_y":before.scroll_y,"save_executed":false,"qualification":"two local GETs; captured native edit base supplied; separate real-service gate required"})).unwrap()).unwrap();
}

/// Real035 adapter: observes production messages/state without replacing APIs,
/// credentials, catalogue authority, qualified snapshots or Save completions.
mod edit035_service {
    use super::*;
    use ferrex_player_ui::domains::ui::{
        shell_ui::{Scope, UiShellMessage},
        views::library_surface::{self},
    };
    use serde_json::{Value, json};
    use std::{cell::RefCell, rc::Rc};
    struct Harness<P> {
        inner: P,
        latest: Rc<RefCell<Value>>,
        events: Rc<RefCell<Vec<Value>>>,
        scrolls: RefCell<Vec<(iced::widget::Id, f32)>>,
        library: ferrex_core::player_prelude::LibraryId,
        evidence: PathBuf,
    }
    fn event(message: &DomainMessage) -> Option<Value> {
        match message {
            DomainMessage::ContentScoped { message, .. } => event(message),
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::NavigateBack,
                ),
            ) => Some(json!({"kind":"native_back"})),
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::ViewCollection(id),
                ),
            ) => Some(json!({"kind":"native_collection_entry","id":id})),
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Collections(
                    m,
                ),
            ) => collection_event(m),
            _ => None,
        }
    }
    fn collection_event(m: &CollectionsMessage) -> Option<Value> {
        match m {
            CollectionsMessage::RequestCompleted { completion, .. } => {
                collection_event(completion)
            }
            CollectionsMessage::QualifiedEditSnapshotLoaded {
                collection_id,
                result: Ok((_, snapshot, _)),
                ..
            } => Some(
                json!({"kind":"qualified","id":collection_id,"snapshot":snapshot.snapshot()}),
            ),
            CollectionsMessage::EditsCompleted {
                collection_id,
                operation,
                result,
                ..
            } => Some(match result {
                Ok(outcome) => match &outcome.result {
                    collections::authoring::WriteResult::Saved(receipt) => {
                        json!({"kind":"receipt","id":collection_id,"operation":operation,"receipt":receipt})
                    }
                    _ => {
                        json!({"kind":"write_not_saved","id":collection_id,"operation":operation})
                    }
                },
                Err(_) => {
                    json!({"kind":"write_not_saved","id":collection_id,"operation":operation})
                }
            }),
            CollectionsMessage::EditsReadbackLoaded {
                collection_id,
                result: Ok(readback),
                ..
            } => Some(
                json!({"kind":"readback","id":collection_id,"snapshot":readback.snapshot.snapshot()}),
            ),
            CollectionsMessage::EditsReadbackLoaded {
                collection_id,
                result: Err(_),
                ..
            } => Some(json!({"kind":"readback_failed","id":collection_id})),
            _ => None,
        }
    }
    impl<P> Harness<P> {
        fn observe(&self, state: &State) {
            let surfaces = library_surface::retained(state);
            *self.scrolls.borrow_mut() = surfaces
                .surfaces
                .values()
                .map(|s| (s.scroll_id.clone(), s.scroll_y))
                .collect();
            let directory = collections::collections_tab(state);
            let directory_scroll = state
                .domains
                .ui
                .state
                .scroll_manager
                .get_tab_scroll(&TabId::Collections)
                .map_or(0.0, |s| s.position);
            if let Some(tab) = directory {
                self.scrolls
                    .borrow_mut()
                    .push((tab.scrollable_id.clone(), directory_scroll));
            }
            let browse = surfaces
                .surfaces
                .get(&library_surface::SurfaceId::Library(self.library));
            let origin_context = json!({
                "route":format!("{:?}",state.domains.ui.state.view),
                "scope":format!("{:?}",state.domains.ui.state.scope),
                "active_tab":format!("{:?}",state.tab_manager.active_tab_id()),
                "history":format!("{:?}",state.domains.ui.state.navigation.view()),
                "directory":{"scroll_y":directory_scroll,"query":null,"order":"server summary order","mode":"fixed collection cards","anchor":null,"focus":null,"limitation":"Directory has no query/sort/mode controls or retained anchor/focus identity; null is unavailable, not a verified widget focus."},
                "retained_browse":{"query":ferrex_player_ui::domains::ui::library_ui::browse_query_view(state),"search_draft":state.domains.search.state.query,"sort_by":format!("{:?}",state.domains.ui.state.sort_by),"sort_order":format!("{:?}",state.domains.ui.state.sort_order),"mode":surfaces.preferences.mode(library_surface::SurfaceId::Library(self.library)),"scroll_y":browse.map_or(0.0,|s|s.scroll_y),"anchor":browse.and_then(|s|s.anchor.as_ref()).map(|k|k.0.clone()),"focus":browse.and_then(|s|s.focused.as_ref()).map(|k|k.0.clone())}
            });
            let collection = match state.domains.ui.state.view {
                ViewState::CollectionDetail { collection_id } => {
                    Some(collection_id)
                }
                _ => None,
            };
            let w = collection.and_then(|id| {
                collections::collections_tab(state)?.workspaces.get(&id)
            });
            let rows=w.and_then(|w|w.library_input()).map(|i|i.rows.into_iter().map(|m|json!({"key":m.item_key,"media":m.media_id,"title":m.title})).collect::<Vec<_>>()).unwrap_or_default();
            let request = w.and_then(|w| w.original_save()).map(|s| {
                serde_json::from_slice::<Value>(s.request_bytes()).unwrap()
            });
            let catalogue =
                ferrex_player_ui::domains::ui::views::library::catalogue_cards(
                    state,
                )
                .map_or(0, |v| v.len());
            *self.latest.borrow_mut() = json!({"origin_context":origin_context,"directory":directory.map(|t|t.summaries.iter().map(|c|json!({"id":c.identity.id,"title":c.title})).collect::<Vec<_>>()),"authenticated":state.is_authenticated,"preauth":matches!(state.domains.auth.state.auth_flow,ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin {..}),"grant":state.content_access.as_ref().map(|g|json!({"account_id":g.account_id,"server_id":g.server_id})),"libraries":state.domains.library.state.libraries.len(),"catalogue":catalogue,"collection":collection,"editing":w.is_some_and(|w|w.is_editing()),"loading":w.is_some_and(|w|w.edit_loading),"error":w.and_then(|w|w.error.as_ref()),"rows":rows,"original_request":request,"original_body":w.and_then(|w|w.original_save()).map(|s|String::from_utf8(s.request_bytes().to_vec()).expect("JSON request bytes")),"published":w.and_then(|w|w.published()).map(|p|json!({"revision":p.detail.summary.version.revision,"complete":p.complete,"members":p.members.iter().map(|m|m.media_id).collect::<Vec<_>>()}))});
        }
    }
    impl<P: Program<State = State, Message = DomainMessage, Theme = Theme>>
        Program for Harness<P>
    where
        P::Renderer: 'static,
    {
        type State = State;
        type Message = DomainMessage;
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
        fn boot(&self) -> (State, iced::Task<DomainMessage>) {
            let r = self.inner.boot();
            self.observe(&r.0);
            r
        }
        fn update(
            &self,
            state: &mut State,
            message: DomainMessage,
        ) -> iced::Task<DomainMessage> {
            let e = event(&message);
            let task = self.inner.update(state, message);
            self.observe(state);
            if let Some(mut e) = e {
                e["state_after"] = self.latest.borrow().clone();
                self.events.borrow_mut().push(e);
                fs::write(
                    self.evidence.join("035-events.json"),
                    serde_json::to_vec_pretty(&*self.events.borrow()).unwrap(),
                )
                .unwrap();
            }
            // The prepared body/operation is captured synchronously before its
            // returned production Task may send HTTP. No credentials are logged.
            fs::write(
                self.evidence.join("035-latest-state.json"),
                serde_json::to_vec_pretty(&*self.latest.borrow()).unwrap(),
            )
            .unwrap();
            if let Some(request) = self
                .latest
                .borrow()
                .get("original_request")
                .filter(|r| !r.is_null())
            {
                let operation = request["operation_id"]
                    .as_str()
                    .expect("prepared operation UUID");
                let path = self
                    .evidence
                    .join(format!("035-operation-{operation}.json"));
                let bytes = self.latest.borrow()["original_body"]
                    .as_str()
                    .expect("exact prepared JSON bytes")
                    .as_bytes()
                    .to_vec();
                if path.exists() {
                    assert_eq!(
                        fs::read(path).unwrap(),
                        bytes,
                        "same operation must retain its exact request"
                    );
                } else {
                    use std::io::Write;
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)
                        .unwrap();
                    file.write_all(&bytes).unwrap();
                    file.sync_all().unwrap();
                }
            }
            task
        }
        fn view<'a>(
            &self,
            state: &'a State,
            window: window::Id,
        ) -> iced::Element<'a, DomainMessage, Theme, Self::Renderer> {
            self.inner.view(state, window)
        }
        fn subscription(
            &self,
            state: &State,
        ) -> iced::Subscription<DomainMessage> {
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
            assert!(
                Instant::now() < deadline,
                "035 stage {label}: {}",
                latest.borrow()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn input<P: Program + 'static>(
        emulator: &mut Emulator<P>,
        program: &P,
        receiver: &mut mpsc::Receiver<Event<P>>,
        instruction: &str,
    ) {
        emulator
            .run(program, iced_test::Instruction::parse(instruction).unwrap());
        settle(emulator, program, receiver, 150).unwrap();
    }
    fn last_event(
        events: &RefCell<Vec<Value>>,
        kind: &str,
        id: &Value,
    ) -> Option<Value> {
        events
            .borrow()
            .iter()
            .rev()
            .find(|e| e["kind"] == kind && &e["id"] == id)
            .cloned()
    }
    fn checkpoint(
        path: &Path,
        label: &str,
        latest: &RefCell<Value>,
        events: &RefCell<Vec<Value>>,
        trace: &mut Vec<Value>,
    ) {
        trace.push(json!({"stage":label,"state":latest.borrow().clone()}));
        fs::write(
            path,
            serde_json::to_vec_pretty(
                &json!({"trace":trace,"events":events.borrow().clone()}),
            )
            .unwrap(),
        )
        .unwrap();
    }

    fn capture<
        P: Program<State = State, Message = DomainMessage, Theme = Theme>
            + 'static,
    >(
        emulator: &Emulator<Harness<P>>,
        program: &Harness<P>,
        path: &Path,
        size: Size,
    ) where
        P::Renderer: 'static,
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
        .expect("native capture renderer");
        let theme = emulator.theme(program).unwrap();
        let style = iced_test::core::theme::Base::base(&theme);
        let mut ui = UserInterface::build(
            emulator.view(program),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        for (id, y) in program.scrolls.borrow().iter() {
            let mut operation=iced_test::core::widget::operation::scrollable::scroll_to(id.clone(),iced_test::core::widget::operation::scrollable::AbsoluteOffset{x:Some(0.0),y:Some(*y)});
            ui.operate(&renderer, &mut operation);
        }
        let mut clipboard = clipboard::Null;
        let physical_size =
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
            rgba =
                renderer.screenshot(physical_size, 1.0, style.background_color);
            thread::sleep(Duration::from_millis(40));
        }
        write_png(
            path,
            &window::Screenshot {
                rgba: rgba.into(),
                size: physical_size,
                scale_factor: 1.0,
            },
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires root-reviewed continuation; committed Live is read-only and Manual gets one explicit Save"]
    fn native_collection_edit035_continue_after_live() {
        use collections::commands::CollectionWorkspaceCommand as C;
        use ferrex_core::api::types::collections::CollectionId;
        use ferrex_player_auth::{DeviceIdentity, messages::AuthMessage};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _context = runtime.enter();
        let manifest_path = PathBuf::from(
            std::env::var_os("FERREX_NATIVE_SERVICE_MANIFEST")
                .expect("frozen035 manifest"),
        );
        let bytes = fs::read(&manifest_path).unwrap();
        assert_eq!(
            format!("{:x}", sha2::Sha256::digest(&bytes)),
            "c170427cc79a5456d1fd89dc362f98d5143e68dbe4307f26cd3929ab70e2d953"
        );
        let manifest: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(manifest["fixture"], "035");
        let source = std::env::var("FERREX_NATIVE_SOURCE_REVISION")
            .expect("root released composed source");
        let binding: Value = serde_json::from_slice(
            &fs::read(
                std::env::var_os("FERREX_NATIVE_SOURCE_BINDING")
                    .expect("root release binding"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(binding["source_revision"], source);
        assert_eq!(
            binding["fixture_manifest_sha256"],
            "c170427cc79a5456d1fd89dc362f98d5143e68dbe4307f26cd3929ab70e2d953"
        );
        let root = manifest_path.parent().unwrap();
        const PRIOR_OPERATION: &str = "9b0a072f-3a79-474e-be59-0910e22eaf20";
        const PRIOR_EVENTS_HASH: &str =
            "00f3a1cc59456cca654f2ba0aea0b0b9037674a7fbf155934357bd9c55a96ef6";
        assert_eq!(binding["continuation_operation"], PRIOR_OPERATION);
        assert_eq!(binding["prior_events_sha256"], PRIOR_EVENTS_HASH);
        let prior = root.join("native-2589f91dd51a/evidence");
        let bound_json = |path: PathBuf, expected: &str| -> Value {
            let bytes = fs::read(path).unwrap();
            assert_eq!(
                format!("{:x}", sha2::Sha256::digest(&bytes)),
                expected,
                "preserved evidence changed"
            );
            serde_json::from_slice(&bytes).unwrap()
        };
        let prior_events =
            bound_json(prior.join("035-events.json"), PRIOR_EVENTS_HASH);
        let prior_trace = bound_json(
            prior.join("035-service-trace.json"),
            "86c0fbf817bc720a03fe3897fa6afabcd5cb2c1cb6e08d3a01e69b93535e4f9f",
        );
        let prior_request = bound_json(
            prior.join(format!("035-operation-{PRIOR_OPERATION}.json")),
            "a2dad477cdae71e0c2e27a651f905b776e907e880571c72931ecdc7ae43556bb",
        );
        let post_failure = bound_json(
            root.join("native-2589f91dd51a/post-failure-readback.json"),
            "5ac7c5c070eb7eaeb20bcdff30bc915ae0c29b2d618e82992c5ef96572dcd585",
        );
        assert_eq!(
            post_failure["database_counts"],
            json!({"operations":1,"live_receipts":0,"discovery_runs":0})
        );
        let manual_baseline = bound_json(
            root.join("initial-manual-snapshot.json"),
            "0fdb08ef6237d882743371557780116962ec756d3b82a24a71f096ac4c69f256",
        );
        let receipts: Vec<_> = prior_events
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "receipt")
            .collect();
        assert_eq!(receipts.len(), 1);
        let prior_receipt = receipts[0]["receipt"].clone();
        assert_eq!(prior_receipt["operation_id"], PRIOR_OPERATION);
        assert_eq!(prior_request["operation_id"], PRIOR_OPERATION);
        assert_eq!(prior_receipt["result_revision"], 2);
        let mut initial_receipt = prior_receipt.clone();
        let mut checked_receipt = post_failure["receipt"].clone();
        initial_receipt.as_object_mut().unwrap().remove("replayed");
        checked_receipt.as_object_mut().unwrap().remove("replayed");
        assert_eq!(
            initial_receipt, checked_receipt,
            "GET replay flag is transport context; every immutable receipt field must match"
        );
        let prior_live = prior_events
            .as_array()
            .unwrap()
            .iter()
            .find(|e| {
                e["kind"] == "readback"
                    && e["id"] == prior_receipt["collection_id"]
            })
            .unwrap()["snapshot"]
            .clone();
        assert_eq!(post_failure["snapshots"]["live"], prior_live);
        assert_eq!(post_failure["snapshots"]["manual"], manual_baseline);
        assert_eq!(
            prior_live["observation"]["definition_revision"],
            prior_receipt["result_revision"]
        );
        assert_eq!(
            prior_live["observation"]["live_version"],
            prior_receipt["live_version"]
        );
        assert_eq!(
            prior_live["observation"]["ordered_membership_hash"],
            prior_receipt["membership_hash"]
        );
        assert_eq!(
            prior_live["observation"]["member_count"],
            prior_receipt["member_count"]
        );

        let output = PathBuf::from(
            std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap(),
        );
        assert!(output.starts_with(root));
        fs::create_dir_all(&output).unwrap();
        assert!(
            fs::read_dir(&output).unwrap().next().is_none(),
            "fresh evidence directory required; never overwrite an attempted journey"
        );
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            assert!(
                PathBuf::from(std::env::var_os(name).unwrap())
                    .starts_with(root)
            );
        }
        let origin = manifest["origin"].as_str().unwrap();
        assert!(
            origin
                .strip_prefix("http://127.0.0.1:")
                .unwrap()
                .parse::<u16>()
                .unwrap()
                > 0
        );
        #[derive(serde::Deserialize)]
        struct Credentials {
            username: String,
            password: String,
            device_id: uuid::Uuid,
        }
        let credentials_path = PathBuf::from(
            std::env::var_os("FERREX_NATIVE_SERVICE_CREDENTIALS").unwrap(),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&credentials_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let credentials: Credentials =
            serde_json::from_slice(&fs::read(credentials_path).unwrap())
                .unwrap();
        executor::block_on(
            DeviceIdentity {
                id: credentials.device_id,
                fingerprint: format!(
                    "native035-{}",
                    manifest["fixture_id"].as_str().unwrap()
                ),
                created_at: chrono::Utc::now(),
                name: "Isolated035 native gate".into(),
            }
            .save(),
        )
        .unwrap();
        let identities = &manifest["identities"];
        let library =
            serde_json::from_value(identities["permitted_library_id"].clone())
                .unwrap();
        let live: CollectionId =
            serde_json::from_value(identities["live_collection_id"].clone())
                .unwrap();
        let manual: CollectionId =
            serde_json::from_value(identities["manual_collection_id"].clone())
                .unwrap();
        let latest = Rc::new(RefCell::new(Value::Null));
        let events = Rc::new(RefCell::new(vec![]));
        let program = Harness {
            inner: app::application(
                AppConfig::new(origin).with_test_stubs(false),
            ),
            latest: latest.clone(),
            events: events.clone(),
            scrolls: RefCell::new(vec![]),
            library,
            evidence: output.clone(),
        };
        {
            let mut fonts =
                iced_wgpu::graphics::text::font_system().write().unwrap();
            for font in program.settings().fonts {
                fonts.load_font(font);
            }
        }
        let (sender, mut receiver) = mpsc::channel(100);
        let size = Size::new(1280., 900.);
        let mut emulator =
            create_emulator(sender, &program, Mode::Immediate, size, None)
                .expect("native035 renderer");
        let path = output.join("035-service-trace.json");
        assert!(!path.exists(), "preserve prior run evidence");
        let mut trace = vec![
            json!({"source":source,"fixture":manifest["fixture_id"],"stubs":false,"continuation":true,"prior_source":"2589f91dd51a30994b6e77fc01643d0cf9f61404","prior_operation":PRIOR_OPERATION,"prior_events_sha256":PRIOR_EVENTS_HASH,"provenance":"Linked runs: Live mutation/matched readback occurred previously. This run only revalidates Live and return; Manual is the sole new Save."}),
        ];
        fs::write(output.join("035-prior-link.json"),serde_json::to_vec_pretty(&json!({"receipt":prior_receipt,"request":prior_request,"matched_snapshot":prior_live,"prior_trace":prior_trace,"post_failure":post_failure})).unwrap()).unwrap();
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            "normal preauth",
            |s| s["preauth"] == true,
        );
        emulator.update(
            &program,
            DomainMessage::Ui(
                UiShellMessage::MainWindowOpened(window::Id::unique()).into(),
            ),
        );
        emulator.update(
            &program,
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::window_ui::WindowUiMessage::WindowResized(
                    size,
                )
                .into(),
            ),
        );
        for m in [
            AuthMessage::PreAuthUpdateUsername(credentials.username),
            AuthMessage::UpdateCredential(credentials.password),
            AuthMessage::PreAuthSubmit,
        ] {
            emulator.update(&program, DomainMessage::Auth(m));
        }
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            "protected login",
            |s| {
                s["authenticated"] == true
                    && s["grant"]["account_id"] == identities["account_id"]
                    && s["grant"]["server_id"] == identities["server_id"]
                    && s["libraries"].as_u64().unwrap_or(0) > 0
            },
        );
        emulator.update(
            &program,
            DomainMessage::Ui(
                UiShellMessage::SelectScope(Scope::Library(library)).into(),
            ),
        );
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            "authorized catalogue",
            |s| s["catalogue"].as_u64().unwrap_or(0) >= 7,
        );
        input(
            &mut emulator,
            &program,
            &mut receiver,
            "click \"Collections\"",
        );
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            "normal Collections directory",
            |s| {
                s["origin_context"]["active_tab"] == "Collections"
                    && s["directory"].as_array().is_some_and(|rows| {
                        rows.iter().any(|r| r["id"] == json!(live))
                            && rows.iter().any(|r| r["id"] == json!(manual))
                    })
            },
        );
        for (id, is_live) in [(live, true), (manual, false)] {
            let origin_context = latest.borrow()["origin_context"].clone();
            if is_live {
                assert_eq!(
                    origin_context,
                    prior_trace["trace"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|t| t["stage"] == "recorded directory origin")
                        .unwrap()["state"]["origin_context"],
                    "continuation starts from the same recorded origin, with linked-run provenance"
                );
            }
            let title = latest.borrow()["directory"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == json!(id))
                .unwrap()["title"]
                .as_str()
                .unwrap()
                .to_owned();
            checkpoint(
                &path,
                "recorded directory origin",
                &latest,
                &events,
                &mut trace,
            );
            capture(
                &emulator,
                &program,
                &output.join(format!("035-{id}-origin.png")),
                size,
            );
            let entries = events
                .borrow()
                .iter()
                .filter(|e| e["kind"] == "native_collection_entry")
                .count();
            input(
                &mut emulator,
                &program,
                &mut receiver,
                &format!("click {:?}", title),
            );
            assert_eq!(
                events
                    .borrow()
                    .iter()
                    .filter(|e| e["kind"] == "native_collection_entry")
                    .count(),
                entries + 1,
                "actual card must dispatch production entry"
            );
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                "collection read",
                |s| {
                    s["collection"] == json!(id)
                        && s["rows"].as_array().is_some_and(|r| r.len() >= 2)
                },
            );
            input(&mut emulator, &program, &mut receiver, "click \"Edit\"");
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                "qualified edit",
                |s| s["editing"] == true && s["loading"] == false,
            );
            let qualified = last_event(&events, "qualified", &json!(id))
                .expect("production qualified read");
            if is_live {
                assert_eq!(
                    qualified["snapshot"], prior_live,
                    "Live must still be the exact committed revision2 snapshot; refuse continuation on drift"
                );
                let names: Vec<_> = qualified["snapshot"]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["media_id"].clone())
                    .collect();
                assert_eq!(
                    names,
                    vec![
                        identities["visible_media"]["A"].clone(),
                        identities["visible_media"]["B"].clone(),
                        identities["visible_media"]["D"].clone()
                    ]
                );
                input(
                    &mut emulator,
                    &program,
                    &mut receiver,
                    "click \"Cancel\"",
                );
                checkpoint(
                    &path,
                    "continuation: committed Live revision2 revalidated read-only",
                    &latest,
                    &events,
                    &mut trace,
                );
                capture(
                    &emulator,
                    &program,
                    &output.join("035-live-continuation-read-only.png"),
                    size,
                );
                let backs = events
                    .borrow()
                    .iter()
                    .filter(|e| e["kind"] == "native_back")
                    .count();
                // At1280px/scale1 the native header inset is1280/30-16=26.67;
                // its50px button is centered vertically in64px: bounds26.67..76.67,
                // y7..57. The earlier(25,25) missed. Click its center, not the gutter.
                input(&mut emulator, &program, &mut receiver, "click (52,32)");
                assert_eq!(
                    events
                        .borrow()
                        .iter()
                        .filter(|e| e["kind"] == "native_back")
                        .count(),
                    backs + 1,
                    "native Back must dispatch before waiting for route restoration"
                );
                until(
                    &mut emulator,
                    &program,
                    &mut receiver,
                    &latest,
                    "exact originating view return",
                    |s| s["origin_context"] == origin_context,
                );
                assert_eq!(
                    events
                        .borrow()
                        .iter()
                        .filter(|e| e["kind"] == "native_back")
                        .count(),
                    backs + 1
                );
                assert_eq!(latest.borrow()["origin_context"], origin_context);
                checkpoint(
                    &path,
                    "native Back restored exact recorded origin",
                    &latest,
                    &events,
                    &mut trace,
                );
                capture(
                    &emulator,
                    &program,
                    &output.join(format!("035-{id}-final-return.png")),
                    size,
                );
                assert!(
                    !events.borrow().iter().any(|e| e["kind"] == "receipt"),
                    "continuation must never Save Live"
                );
                continue;
            }
            assert_eq!(
                qualified["snapshot"], manual_baseline,
                "Manual must still exactly match pristine frozen baseline before its sole Save"
            );
            assert_eq!(
                qualified["snapshot"]["state"]["definition_revision"], 1,
                "baseline already consumed; do not replay/reset"
            );
            let key_for=|label:&str|->ferrex_core::api::types::collections::CollectionMemberKey {serde_json::from_value(qualified["snapshot"]["items"].as_array().unwrap().iter().find(|m|m["media_id"]==identities["visible_media"][label]).unwrap()["item_key"].clone()).unwrap()};
            let send = |emulator: &mut Emulator<_>, command| {
                emulator.update(
                    &program,
                    DomainMessage::Ui(
                        CollectionsMessage::Workspace {
                            collection_id: id,
                            command,
                        }
                        .into(),
                    ),
                )
            };

            send(
                &mut emulator,
                C::Select {
                    key: key_for("Left"),
                    selected: true,
                },
            );
            input(&mut emulator, &program, &mut receiver, "click \"Actions\"");
            input(
                &mut emulator,
                &program,
                &mut receiver,
                "click \"Move later\"",
            );
            let right = qualified["snapshot"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["media_id"] == identities["visible_media"]["Right"])
                .unwrap()["title"]
                .as_str()
                .unwrap();
            input(
                &mut emulator,
                &program,
                &mut receiver,
                &format!("click {:?}", format!("Move after {right}")),
            );
            emulator.update(
                &program,
                DomainMessage::Ui(
                    CollectionsMessage::Toolbar {
                        collection_id: id,
                        action:
                            collections::state::CollectionToolbarAction::Close,
                    }
                    .into(),
                ),
            );
            checkpoint(
                &path,
                if is_live {
                    "Live draft keeps current titles"
                } else {
                    "Manual named visible move preserves opaque slot"
                },
                &latest,
                &events,
                &mut trace,
            );
            capture(
                &emulator,
                &program,
                &output.join(format!("035-{id}-staged.png")),
                size,
            );
            input(
                &mut emulator,
                &program,
                &mut receiver,
                "click \"Save changes\"",
            );
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                "Save and correlated readback",
                |s| {
                    !s["editing"].as_bool().unwrap_or(true)
                        && last_event(&events, "readback", &json!(id)).is_some()
                },
            );
            let receipt = last_event(&events, "receipt", &json!(id))
                .expect("actual Save acknowledgement");
            let readback = last_event(&events, "readback", &json!(id)).unwrap();
            let r = &receipt["receipt"];
            let snap = &readback["snapshot"];
            let o = &snap["observation"];
            assert_eq!(r["result_revision"], o["definition_revision"]);
            assert_eq!(r["live_version"], o["live_version"]);
            assert_eq!(r["membership_hash"], o["ordered_membership_hash"]);
            assert_eq!(r["member_count"], o["member_count"]);
            assert_eq!(
                r["member_count"].as_u64().unwrap() as usize,
                snap["items"].as_array().unwrap().len()
            );
            assert_eq!(receipt["state_after"]["editing"], false);
            assert_eq!(
                receipt["state_after"]["published"]["revision"], 1,
                "ack alone must not attribute old cards to the new revision"
            );
            if is_live {
                let actual: Vec<_> = snap["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["media_id"].clone())
                    .collect();
                assert_eq!(
                    actual,
                    vec![
                        identities["visible_media"]["A"].clone(),
                        identities["visible_media"]["B"].clone(),
                        identities["visible_media"]["D"].clone()
                    ]
                );
                assert!(
                    latest.borrow()["original_request"]["live_order_intent"]
                        .is_object()
                );
            } else {
                assert_eq!(
                    snap["items"][0]["media_id"],
                    identities["visible_media"]["Right"]
                );
                assert_eq!(
                    snap["items"][1]["item_key"],
                    manifest["manual"]["opaque_item_key"]
                );
                assert_eq!(snap["items"][1]["media_id"], Value::Null);
                assert_eq!(
                    snap["items"][2]["media_id"],
                    identities["visible_media"]["Left"]
                );
            }
            checkpoint(
                &path,
                "matched authoritative Save readback",
                &latest,
                &events,
                &mut trace,
            );
            assert!(
                latest.borrow()["error"].is_null(),
                "readback event must actually install without error"
            );
            assert_eq!(
                latest.borrow()["published"]["revision"],
                r["result_revision"]
            );
            capture(
                &emulator,
                &program,
                &output.join(format!("035-{id}-matched-readback.png")),
                size,
            );
            input(&mut emulator, &program, &mut receiver, "click \"Edit\"");
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                "reopened qualified edit",
                |s| s["editing"] == true,
            );
            assert_eq!(
                last_event(&events, "qualified", &json!(id)).unwrap()["snapshot"]
                    ["observation"],
                o.clone()
            );
            input(&mut emulator, &program, &mut receiver, "click \"Cancel\"");
            checkpoint(
                &path,
                "reopen then Cancel returns to read mode",
                &latest,
                &events,
                &mut trace,
            );
            let backs = events
                .borrow()
                .iter()
                .filter(|e| e["kind"] == "native_back")
                .count();
            // At1280px/scale1 the native header inset is1280/30-16=26.67;
            // its50px button is centered vertically in64px: bounds26.67..76.67,
            // y7..57. The earlier(25,25) missed. Click its center, not the gutter.
            input(&mut emulator, &program, &mut receiver, "click (52,32)");
            assert_eq!(
                events
                    .borrow()
                    .iter()
                    .filter(|e| e["kind"] == "native_back")
                    .count(),
                backs + 1,
                "native Back must dispatch before waiting for route restoration"
            );
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                "exact originating view return",
                |s| s["origin_context"] == origin_context,
            );
            assert_eq!(
                events
                    .borrow()
                    .iter()
                    .filter(|e| e["kind"] == "native_back")
                    .count(),
                backs + 1
            );
            assert_eq!(latest.borrow()["origin_context"], origin_context);
            checkpoint(
                &path,
                "native Back restored exact recorded origin",
                &latest,
                &events,
                &mut trace,
            );
            capture(
                &emulator,
                &program,
                &output.join(format!("035-{id}-final-return.png")),
                size,
            );
        }
        let theme = emulator.theme(&program).unwrap();
        write_png(
            &output.join("035-service-final.png"),
            &emulator.screenshot(&program, &theme, 1.0),
        )
        .unwrap();
        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|e| e["kind"] == "receipt")
                .count(),
            1
        );
        let operations: std::collections::HashSet<_> = events
            .borrow()
            .iter()
            .filter(|e| e["kind"] == "receipt")
            .map(|e| e["operation"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            operations.len(),
            1,
            "exactly one new explicit Manual Save in continuation"
        );
        assert!(!operations.contains(PRIOR_OPERATION));
        assert!(
            events
                .borrow()
                .iter()
                .filter(|e| e["kind"] == "receipt")
                .all(|e| e["id"] == json!(manual))
        );
    }
}
