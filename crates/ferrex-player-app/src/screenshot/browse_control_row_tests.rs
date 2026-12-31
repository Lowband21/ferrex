//! Production Browse header and input checks over isolated catalogue data.
use super::collection_save_tests::{Step, stage, stage_live};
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

pub(super) fn indexed_fixture_counts(movies: usize, series: usize) -> State {
    indexed_fixture(movies, series, None)
}

fn indexed_fixture(
    movies: usize,
    series: usize,
    next_genre: Option<&str>,
) -> State {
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
    let mut response = AllLibraryIndicesResponse {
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
    drop(all_libraries::loaded(
        &mut state,
        request,
        authority,
        Ok(response.clone()),
    ));
    assert!(all_libraries::applied(&state).is_some());
    // Give the filter action a smaller, matching server reply so the header
    // and results can both be checked after Apply.
    if let Some(genre) = next_genre {
        use ferrex_core::application::lab_selection::{
            canonical_hash, canonical_hash_media_ids,
        };
        let matched = movies / 2;
        response.items.truncate(matched);
        response.movies.truncate(matched);
        response.series.clear();
        response.counts.movies.matched = matched;
        response.counts.series.matched = 0;
        let query = response.normalized_query.as_mut().unwrap();
        query.filters.genres.push(genre.to_owned());
        let observation = response.observation.as_mut().unwrap();
        observation.query_hash = canonical_hash(query).unwrap();
        observation.member_count = matched;
        observation.ordered_membership_hash =
            canonical_hash_media_ids(&ids[..matched]).unwrap();
    }
    api.set_all_library_indices_fixture(response);
    state
}
#[derive(Default)]
struct Probe {
    targets: Vec<(Id, Rectangle, bool)>,
    outer: Option<(Rectangle, f32)>,
    scrolls: Vec<(Id, Rectangle, Vector)>,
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
        if let Some(id) = id {
            self.scrolls.push((id.clone(), bounds, translation));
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
/// Use one retained tree per layout. Rebuilding the grid at its saved offset
/// between steps would hide a jump back to the top.
#[tokio::test]
#[ignore = "native renderer and isolated XDG required"]
async fn browse_filter_popup_keeps_the_scrolled_results_in_place() {
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    for scope in ["All", "Movies", "Series"] {
        check_filter_viewport(&mut renderer, scope);
    }
}

fn check_filter_viewport(renderer: &mut iced::Renderer, scope: &str) {
    use super::browse_mode_performance_tests::{
        scroll_id, set_viewport, setup,
    };
    use ferrex_player_ui::domains::ui::views::{
        browse_controls::{self, Menu, Message},
        library_filter_panel::{Edit, Group},
    };
    use iced::advanced::widget::operation::scrollable::{
        AbsoluteOffset, scroll_to,
    };
    let (mut state, id, _) = setup(100, scope);
    let window = window::Id::unique();
    state.windows.set(
        ferrex_player_ui::domains::ui::windows::WindowKind::Main,
        window,
    );
    let size = Size::new(1280., 540.);
    set_viewport(&mut state, id, size, 600.);
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        state
            .domains
            .ui
            .state
            .library_surfaces
            .preferences
            .set(id, mode);
        let scroll = scroll_id(&state, id, mode);
        let mut previous = None;
        let mut cache = user_interface::Cache::default();
        for step in [
            None,
            Some(Message::Toggle(Menu::Filters)),
            Some(Message::EditFilters(Edit::Expand(Group::Genres))),
            Some(Message::EditFilters(Edit::Genre(
                ferrex_core::player_prelude::UiGenre::Drama,
            ))),
            Some(Message::Close),
        ] {
            let expanded =
                matches!(step, Some(Message::EditFilters(Edit::Expand(_))));
            if let Some(message) = step {
                drop(browse_controls::update(&mut state, message));
            }
            let mut ui = UserInterface::build(
                crate::view::view(&state, window),
                size,
                cache,
                renderer,
            );
            if previous.is_none() {
                operate(
                    &mut ui,
                    renderer,
                    Box::new(scroll_to(
                        scroll.clone(),
                        AbsoluteOffset {
                            x: None,
                            y: Some(600.),
                        },
                    )),
                );
            }
            if expanded {
                // The pointer is over both the choices and the grid below.
                let pointer =
                    mouse::Cursor::Available(iced::Point::new(1100., 310.));
                let wheel = mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0., y: -3. },
                };
                ui.update(
                    &[iced::Event::Mouse(wheel)],
                    pointer,
                    renderer,
                    &mut clipboard::Null,
                    &mut vec![],
                );
            }
            let p = probe(&mut ui, renderer);
            if expanded {
                assert!(p.scrolls.iter().any(|(id, _, delta)| id
                    == &Id::new("browse-filter-body")
                    && delta.y > 0.));
            }
            let (_, bounds, offset) = p
                .scrolls
                .iter()
                .find(|(id, _, _)| id == &scroll)
                .expect("Browse results viewport");
            assert!(offset.y > 0.);
            assert_eq!(
                p.targets
                    .iter()
                    .any(|(id, _, _)| id == &Id::new("browse-filter-apply")),
                state.domains.ui.state.library_surfaces.browse_controls.menu
                    == Some(Menu::Filters)
            );
            let current = (*bounds, *offset);
            assert_eq!(
                *previous.get_or_insert(current),
                current,
                "{scope} {mode:?}"
            );
            cache = ui.into_cache();
        }
    }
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
    let mut state = indexed_fixture(800, 200, Some("Drama"));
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
        &[Step::Input("click \"Filters\"")],
        &output.join("04-native-open-filter-panel.png"),
        Size::new(650., 900.),
    );
    use ferrex_player_ui::domains::ui::views::browse_controls::Menu;
    assert_eq!(
        state.domains.ui.state.library_surfaces.browse_controls.menu,
        Some(Menu::Filters),
        "one click opens the editor"
    );
    let old_request = all_libraries::applied(&state).unwrap().request;
    state = stage(
        state,
        &[
            Step::Input("click \"Genres\""),
            Step::Input("click \"Drama\""),
        ],
        &output.join("04b-native-genres.png"),
        Size::new(1280., 720.),
    );
    assert_eq!(all_libraries::applied(&state).unwrap().request, old_request);
    assert!(all_libraries::pending_request(&state).is_none());
    state = stage(
        state,
        &[Step::Input("click \"Apply\"")],
        &output.join("05-native-filter-apply.png"),
        Size::new(650., 900.),
    );
    assert_eq!(
        state.domains.ui.state.library_surfaces.browse_controls.menu, None,
        "Apply returns to Browse"
    );
    assert_eq!(
        all_libraries::applied(&state).unwrap().filters.genres,
        ["Drama"]
    );
    let counts = &all_libraries::applied(&state).unwrap().counts;
    assert_eq!((counts.movies.matched, counts.series.matched), (400, 0));
    assert_ne!(
        all_libraries::applied(&state).unwrap().request,
        old_request,
        "Apply must submit an accepted query read"
    );
    state = stage(
        state,
        &[
            Step::Input("click \"Filters\""),
            Step::Input("click \"Clear all\""),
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
    assert_eq!(
        all_libraries::applied(&state).unwrap().filters.genres,
        ["Drama"]
    );
    let applied = all_libraries::applied(&state).unwrap().request;
    state = stage(
        state,
        &[
            Step::Input("click \"Filters\""),
            Step::Input("click \"Parental rating\""),
            Step::Input("click \"PG-13\""),
            Step::Input("click \"Not rated\""),
            Step::Input("click \"Decade\""),
            Step::Input("click \"1990s\""),
            Step::Input("click \"Resolution\""),
            Step::Input("click \"1080p\""),
            Step::Input("click \"Watch status\""),
            Step::Input("click \"In Progress\""),
            Step::Input("click \"Watch status\""),
        ],
        &output.join("06a-native-draft.png"),
        Size::new(1280., 800.),
    );
    assert_eq!(all_libraries::applied(&state).unwrap().request, applied);
    state = stage_live(
        state,
        &[
            Step::Input("click \"Cancel\""),
            // Cancel returns the keyboard to the opener.
            Step::Input("type enter"),
            Step::Input("click \"Watch status\""),
            Step::Input("click \"In Progress\""),
        ],
        &output.join("06b-native-watch-status.png"),
        Size::new(860., 500.),
    );
    assert_eq!(
        state.domains.ui.state.library_surfaces.browse_controls.menu,
        Some(Menu::Filters)
    );
    state = stage(
        state,
        &[Step::Input("click (20,32)")],
        &output.join("06c-native-outside.png"),
        Size::new(860., 500.),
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
    assert!(matches!(
        state.domains.ui.state.view,
        ferrex_player_ui::domains::ui::types::ViewState::Library
    ));
    assert_eq!(all_libraries::applied(&state).unwrap().request, applied);
    assert_eq!(all_libraries::draft_spec(&state).genres, ["Drama"]);
    assert!(all_libraries::draft_spec(&state).watch_status.is_none());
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
    let report = serde_json::json!({
        "source_revision": std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok(),
        "verified": [
            "All libraries shows the accepted result counts",
            "The Browse header fits desktop and compact windows",
            "Filters opens directly and Apply installs the filtered results",
            "Escape discards Clear all",
            "Cancel returns keyboard focus to Filters",
            "Clicking outside dismisses pending edits and keeps Browse open",
            "Save stays visible without horizontal scrolling",
            "Tab and Shift-Tab enter and leave the toolbar",
            "The scrollbar works at the window edge",
            "The library picker changes the scope in Posters view"
        ],
        "limits": [
            "Isolated catalogue responses",
            "Headless rendering and scripted native input"
        ],
        "outer_scroll_x_at_focused_save": x,
        "focused_after_save_tab": format!("{next:?}")
    });
    fs::write(
        output.join("verification.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}
