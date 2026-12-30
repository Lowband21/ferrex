//! Production Browse header and input checks over isolated catalogue data.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::{
    api::types::{catalog_indices::*, collection_authoring::*},
    player_prelude::{MediaID, MovieID, SeriesID},
};
use ferrex_player_ui::domains::ui::{
    library_ui::{LibraryUiMessage, all_libraries},
    shell_ui::{Destination, UiShellMessage},
    views::library_surface::ViewMode,
};
use iced::{
    Rectangle, Vector,
    advanced::{
        renderer::Headless,
        widget::{Id, Operation, operation},
    },
};
use iced_test::{
    core::{clipboard, mouse, renderer},
    runtime::{UserInterface, user_interface},
};

fn indexed_fixture(count: usize) -> State {
    indexed_fixture_counts(count * 4 / 5, count - count * 4 / 5)
}

pub(super) fn indexed_fixture_counts(movies: usize, series: usize) -> State {
    let count = movies + series;
    let mut state =
        super::browse_performance_tests::fixture_counts(movies, series);
    let grant = state.content_access.clone().unwrap();
    let api = std::sync::Arc::new(
        ferrex_player_ui::infra::testing::stubs::TestApiService::new(
            "http://127.0.0.1:9",
        ),
    );
    api.set_content_access_snapshot(Some(grant.snapshot().clone()));
    state.api_service = api.clone();
    drop(crate::update::update(&mut state, DomainMessage::NoOp));
    let movies_lib = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|lib| lib.library_type == ferrex_model::LibraryType::Movies)
        .unwrap()
        .id;
    let series_lib = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|lib| lib.library_type == ferrex_model::LibraryType::Series)
        .unwrap()
        .id;
    let items = (0..movies)
        .map(|i| CatalogIndexEntry {
            media_id: MediaID::Movie(MovieID(uuid::Uuid::from_u128(
                100_000 + i as u128,
            ))),
            library_id: movies_lib,
        })
        .chain((0..count - movies).map(|i| CatalogIndexEntry {
            media_id: MediaID::Series(SeriesID(uuid::Uuid::from_u128(
                200_000 + i as u128,
            ))),
            library_id: series_lib,
        }))
        .collect::<Vec<_>>();
    let query = CollectionBrowseQuery {
        filters: ferrex_core::query::types::MediaFilters {
            library_ids: grant
                .permitted_library_ids
                .iter()
                .map(|id| id.0)
                .collect(),
            ..Default::default()
        },
        sort: Default::default(),
        search: None,
        expression: None,
    };
    let ids = items.iter().map(|item| item.media_id).collect::<Vec<_>>();
    let request = all_libraries::pending_request(&state).unwrap();
    let authority =
        ferrex_player_ui::common::messages::ContentTaskAuthority::capture(
            &state,
        )
        .unwrap();
    let stamp = AllLibraryIndexStamp {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        catalog_sequence: 1,
        watch_sequence: 1,
    };
    let observation = BrowseCollectionObservation {
        query_hash: ferrex_core::application::lab_selection::canonical_hash(
            &query,
        )
        .unwrap(),
        ordered_membership_hash:
            ferrex_core::application::lab_selection::canonical_hash(&ids)
                .unwrap(),
        member_count: count,
        authority: CollectionAuthoringAuthority {
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        },
    };
    let response = AllLibraryIndicesResponse {
        sort_groups: vec![],
        sort_values: vec![],
        schema_version: 1,
        request_id: request,
        stamp,
        items,
        movies: (0..movies as u32).collect(),
        series: (movies as u32..count as u32).collect(),
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: movies,
                matched: movies,
            },
            series: CatalogPartitionCount {
                total: count - movies,
                matched: count - movies,
            },
        },
        complete: true,
        normalized_query: Some(query),
        observation: Some(observation),
    };
    api.set_all_library_indices_fixture(response.clone());
    drop(all_libraries::loaded(
        &mut state,
        request,
        authority,
        Ok(response),
    ));
    assert!(all_libraries::applied(&state).is_some());
    state
}
#[derive(Default)]
struct Probe {
    targets: Vec<(Id, Rectangle, bool)>,
    outer: Option<(Rectangle, f32)>,
}
impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self)
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        self.targets.push((
            id.cloned()
                .unwrap_or_else(|| Id::new("anonymous-native-focus-target")),
            bounds,
            state.is_focused(),
        ));
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&Id::new("browse-controls-scroll")) {
            self.outer = Some((bounds, translation.x));
        }
    }
}
fn probe(
    ui: &mut UserInterface<'_, DomainMessage, Theme, iced::Renderer>,
    renderer: &iced::Renderer,
) -> Probe {
    let mut p = Probe::default();
    ui.operate(renderer, &mut p);
    p
}
fn operate(
    ui: &mut UserInterface<'_, DomainMessage, Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    mut op: Box<dyn Operation<()>>,
) {
    loop {
        ui.operate(renderer, op.as_mut());
        match op.finish() {
            operation::Outcome::Chain(next) => op = next,
            _ => break,
        }
    }
}
fn capture(
    ui: &mut UserInterface<'_, DomainMessage, Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
    path: &Path,
    size: Size,
) {
    let physical = iced::Size::new(size.width as u32, size.height as u32);
    let mut rgba = vec![];
    for _ in 0..3 {
        ui.update(
            &[iced::Event::Window(window::Event::RedrawRequested(
                Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            renderer,
            &Theme::Dark,
            &renderer::Style {
                text_color: iced::Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = <iced::Renderer as Headless>::screenshot(
            renderer,
            physical,
            1.0,
            iced::Color::BLACK,
        );
    }
    write_png(path, &window::Screenshot::new(rgba, physical, 1.0)).unwrap();
}
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_browse_header_fits_and_preserves_actions_and_focus() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = indexed_fixture(1000);
    state = stage(
        state,
        &[Step::Input("move (10,150)")],
        &output.join("01-all-1280-posters.png"),
        Size::new(1280., 900.),
    );
    let scale = state.domains.ui.state.size_provider.scale;
    let header_height = state
        .domains
        .ui
        .state
        .library_surfaces
        .browse_controls
        .height;
    assert!(
        (header_height - 128.0 * scale).abs() < 1.0,
        "1280px must retain two rows, got {header_height} at scale {scale}"
    );
    state = stage(
        state,
        &[Step::Input("move (10,150)")],
        &output.join("02-all-880-posters.png"),
        Size::new(880., 900.),
    );
    state = stage(
        state,
        &[Step::Input("move (10,150)")],
        &output.join("03-all-650-posters.png"),
        Size::new(650., 900.),
    );
    assert_eq!(
        all_libraries::applied(&state)
            .unwrap()
            .counts
            .movies
            .matched,
        800
    );
    assert_eq!(
        all_libraries::applied(&state)
            .unwrap()
            .counts
            .series
            .matched,
        200
    );
    assert!(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_controls
            .height
            <= 128.0 * state.domains.ui.state.size_provider.scale,
        "measured height={} scale={}",
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_controls
            .height,
        state.domains.ui.state.size_provider.scale
    );
    state = stage(
        state,
        &[Step::Input("click \"Filters\""), Step::Input("type enter")],
        &output.join("04-native-open-filter-panel.png"),
        Size::new(650., 900.),
    );
    assert!(
        state.domains.ui.state.show_filter_panel,
        "toolbar popup must call existing Open filters"
    );
    let old_request = all_libraries::applied(&state).unwrap().request;
    state = stage(
        state,
        &[Step::Input("click \"Apply\"")],
        &output.join("05-native-filter-apply.png"),
        Size::new(650., 900.),
    );
    assert!(
        state.domains.ui.state.show_filter_panel,
        "Apply preserves the existing open panel behavior"
    );
    assert_ne!(
        all_libraries::applied(&state).unwrap().request,
        old_request,
        "Apply must submit an accepted query read"
    );
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::ToggleFilterPanel.into(),
            )),
            Step::Input("click \"Filters\""),
            Step::Input("type escape"),
        ],
        &output.join("06-native-popup-escape.png"),
        Size::new(650., 900.),
    );
    assert!(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_controls
            .menu
            .is_none()
    );
    // Use the exact whole-window native operations dispatched by Browse Tab,
    // retaining one widget tree so focus and scroll cannot be manufactured by
    // rebuilding the scene between assertions.
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        None,
    ))
    .unwrap();
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let size = Size::new(420., 900.);
    let mut ui = UserInterface::build(
        crate::view::view(&state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus::<()>(Id::new(
            "browse-save-as-collection",
        ))),
    );
    let p = probe(&mut ui, &renderer);
    let (viewport, x) = p.outer.unwrap();
    let (_, save, focused) = p
        .targets
        .iter()
        .find(|(id, _, _)| id == &Id::new("browse-save-as-collection"))
        .unwrap();
    assert!(*focused);
    assert!(
        x.abs() < 0.5,
        "420px controls must fit without horizontal scrolling"
    );
    assert!(
        save.x - x >= viewport.x - 0.5
            && save.x + save.width - x <= viewport.x + viewport.width + 0.5,
        "focused Save must be revealed before activation"
    );
    capture(
        &mut ui,
        &mut renderer,
        &output.join("07-native-focus-save-revealed.png"),
        size,
    );
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus::<()>(Id::new(
            "browse-filter-open",
        ))),
    );
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus_next()),
    );
    let p = probe(&mut ui, &renderer);
    let next = p
        .targets
        .iter()
        .find(|(_, _, focused)| *focused)
        .map(|(id, _, _)| id.clone());
    assert!(
        !format!("{next:?}").contains("browse-"),
        "Tab from last row item must leave the toolbar"
    );
    capture(
        &mut ui,
        &mut renderer,
        &output.join("08-native-tab-left-toolbar.png"),
        size,
    );
    let first = Id::new("browse-library-open");
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus::<()>(first.clone())),
    );
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus_previous()),
    );
    let p = probe(&mut ui, &renderer);
    let previous = p
        .targets
        .iter()
        .find(|(_, _, focused)| *focused)
        .map(|(id, _, _)| id.clone());
    assert!(
        !format!("{previous:?}").contains("browse-"),
        "Shift-Tab from first row item leaves the toolbar"
    );
    operate(
        &mut ui,
        &renderer,
        Box::new(operation::focusable::focus_next()),
    );
    let p = probe(&mut ui, &renderer);
    assert!(
        p.targets
            .iter()
            .any(|(id, _, focused)| id == &first && *focused),
        "Tab enters the toolbar in whole-window focus order"
    );
    drop(ui);
    // The archive fixture has index membership but no poster bootstrap
    // response. Use the visible layout control to show its scrollable Wide grid.
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(LibraryUiMessage::SetViewMode(ferrex_player_ui::domains::ui::views::library_surface::SurfaceId::BrowseAll, ViewMode::Wide).into())),
            Step::Input("click (417,800)"),
        ],
        &output.join("08b-window-edge-scrollbar.png"),
        size,
    );
    let surfaces = &state.domains.ui.state.library_surfaces;
    let browse_all =
        ferrex_player_ui::domains::ui::views::library_surface::SurfaceId::BrowseAll;
    assert_eq!(surfaces.preferences.mode(browse_all), ViewMode::Wide);
    assert!(
        surfaces
            .surfaces
            .get(&browse_all)
            .is_some_and(|surface| surface.scroll_y > 0.0),
        "window-edge scrollbar click must scroll results"
    );
    // Selected-library Posters use the established per-library grid and indices.
    let mut selected = PlayerScenario::DesktopLibraryHome.build(&config);
    let library = selected
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|lib| lib.library_type == ferrex_model::LibraryType::Movies)
        .unwrap()
        .clone();
    selected=stage(selected,&[Step::Message(DomainMessage::Ui(UiShellMessage::SelectDestination(Destination::Browse(library.id)).into())),Step::Message(DomainMessage::Ui(LibraryUiMessage::SetViewMode(ferrex_player_ui::domains::ui::views::library_surface::SurfaceId::Library(library.id),ViewMode::Posters).into()))],&output.join("09-library-1440-posters.png"),Size::new(1440.,900.));
    selected = stage(
        selected,
        &[],
        &output.join("10-library-880-posters.png"),
        Size::new(880., 900.),
    );
    assert!(
        matches!(selected.domains.ui.state.scope,ferrex_player_ui::domains::ui::shell_ui::Scope::Library(id)if id==library.id)
    );
    let other = selected
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|candidate| candidate.id != library.id)
        .unwrap()
        .clone();
    let open_picker = format!("click {:?}", library.name);
    let choose_other = format!("click {:?}", other.name);
    selected = stage(
        selected,
        &[Step::Input(&open_picker), Step::Input(&choose_other)],
        &output.join("11-library-picker-opened-target.png"),
        Size::new(1280., 900.),
    );
    assert_eq!(
        selected.domains.ui.state.scope,
        ferrex_player_ui::domains::ui::shell_ui::Scope::Library(other.id),
        "the header picker selects the authorized library"
    );
    selected = stage(
        selected,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::ToggleInterfaceMode.into(),
        ))],
        &output.join("12-couch-browse.png"),
        Size::new(1600., 900.),
    );
    selected = stage(selected, &[Step::Message(DomainMessage::Ui(ferrex_player_ui::domains::ui::shell_ui::tenfoot::Message::ToggleBrowseLibraries.into()))], &output.join("13-couch-library-chooser.png"), Size::new(1600.,900.));
    assert!(
        selected
            .domains
            .ui
            .state
            .tenfoot_shell
            .browse_library_picker
    );
    selected = stage(
        selected,
        &[Step::Message(DomainMessage::Ui(
            ferrex_player_ui::domains::ui::shell_ui::tenfoot::Message::Input(
                ferrex_player_ui::common::focus::SpatialAction::Back,
            )
            .into(),
        ))],
        &output.join("14-couch-picker-back.png"),
        Size::new(1600., 900.),
    );
    assert!(
        !selected
            .domains
            .ui
            .state
            .tenfoot_shell
            .browse_library_picker
    );
    assert_eq!(
        selected.domains.ui.state.scope,
        ferrex_player_ui::domains::ui::shell_ui::Scope::Library(other.id)
    );
    fs::write(output.join("verification.json"),serde_json::to_vec_pretty(&serde_json::json!({"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok(),"verified":["authoritative All count projection","two-row desktop and compact Browse header captures","native popup Open filters and Apply","popup Escape","focused Save remains visible without horizontal scrolling","whole-window Tab and Shift-Tab enter and leave toolbar","window-edge scrollbar click","selected-library Posters and scoped header picker"],"limits":["isolated prepared server responses","real service/filter/Save journey belongs to integration owner","headless native input and renderer, not physical device acceptance"],"outer_scroll_x_at_focused_save":x,"focused_after_save_tab":format!("{next:?}")})).unwrap()).unwrap();
}
