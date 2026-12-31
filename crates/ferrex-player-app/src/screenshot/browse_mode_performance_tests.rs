//! Comparable real production view/layout CPU profiles for both Browse modes.
//! Fixture preparation and accepted index installation are outside redraw timing.
use super::*;
use ferrex_core::player_prelude::{LibraryType, MediaIDLike};
use ferrex_player_ui::domains::ui::{
    library_ui::LibraryUiMessage,
    shell_ui::Scope,
    tabs::{TabId, TabState},
    views::{
        library,
        library_surface::{SurfaceId, ViewMode},
    },
};
use iced::advanced::{
    renderer::Headless,
    widget::{Operation, operation},
};
use iced_test::runtime::{UserInterface, user_interface};
use serde_json::json;

pub(super) fn setup(titles: usize, scope: &str) -> (State, SurfaceId, usize) {
    let (movies, series) = match scope {
        "All" => (titles * 4 / 5, titles - titles * 4 / 5),
        "Movies" => (titles, titles / 4),
        "Series" => (titles / 4, titles),
        _ => unreachable!(),
    };
    let mut state =
        super::browse_control_row_tests::indexed_fixture_counts(movies, series);
    state.window_size = Size::new(1440., 900.);
    let id = if scope == "All" {
        SurfaceId::BrowseAll
    } else {
        let kind = if scope == "Movies" {
            LibraryType::Movies
        } else {
            LibraryType::Series
        };
        let library = state
            .domains
            .library
            .state
            .libraries
            .iter()
            .find(|l| l.library_type == kind)
            .unwrap()
            .id;
        assert!(state.tab_manager.set_active_tab(TabId::Library(library)));
        // Explicit isolated server response: reversed canonical title positions.
        // Never seed a locally sorted fallback in production rendering.
        let positions: Vec<_> = (0..titles as u32).rev().collect();
        let TabState::Library(tab) = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
        else {
            unreachable!()
        };
        assert!(tab.apply_sorted_positions(&positions, None));
        assert_eq!(tab.cached_index_ids.len(), titles);
        tab.grid_state
            .resize_with_scale(1440., &state.domains.ui.state.scaled_layout);
        tab.grid_state.viewport_height = 786.;
        tab.grid_state.calculate_visible_range();
        state.domains.ui.state.scope = Scope::Library(library);
        SurfaceId::Library(library)
    };
    state
        .domains
        .ui
        .state
        .library_surfaces
        .surface_mut(id)
        .viewport_height = 786.;
    ferrex_player_ui::testing::preloaded_catalogue(&mut state);
    (state, id, movies + series)
}

struct ResultsViewport {
    target: iced::advanced::widget::Id,
    found: bool,
}
impl Operation for ResultsViewport {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self)
    }
    fn scrollable(
        &mut self,
        id: Option<&iced::advanced::widget::Id>,
        bounds: iced::Rectangle,
        content: iced::Rectangle,
        _: iced::Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&self.target)
            && bounds.height > 0.
            && content.height > bounds.height
        {
            self.found = true;
        }
    }
}

fn ordered_ids(state: &State, id: SurfaceId) -> Vec<uuid::Uuid> {
    match id {
        SurfaceId::BrowseAll => {
            ferrex_player_ui::domains::ui::library_ui::all_libraries::applied(
                state,
            )
            .unwrap()
            .index
            .groups()
            .into_iter()
            .flat_map(|group| group.iter().map(|m| m.media_id.to_uuid()))
            .collect()
        }
        SurfaceId::Library(library) => {
            match state.tab_manager.get_tab(TabId::Library(library)).unwrap() {
                TabState::Library(tab) => tab.cached_index_ids.clone(),
                _ => unreachable!(),
            }
        }
        _ => unreachable!(),
    }
}
pub(super) fn set_viewport(
    state: &mut State,
    id: SurfaceId,
    size: Size,
    offset: f32,
) {
    state.window_size = size;
    let surface = state.domains.ui.state.library_surfaces.surface_mut(id);
    surface.scroll_y = offset;
    surface.viewport_height = 786.;
    if let SurfaceId::Library(library) = id {
        let TabState::Library(tab) = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
        else {
            unreachable!()
        };
        tab.grid_state.resize_with_scale(
            size.width,
            &state.domains.ui.state.scaled_layout,
        );
        tab.grid_state.viewport_height = 786.;
        tab.grid_state.scroll_position = offset;
        tab.grid_state.calculate_visible_range();
    }
}
pub(super) fn scroll_id(
    state: &State,
    id: SurfaceId,
    mode: ViewMode,
) -> iced::advanced::widget::Id {
    if let SurfaceId::Library(library) = id
        && mode == ViewMode::Posters
    {
        return state
            .tab_manager
            .get_tab(TabId::Library(library))
            .unwrap()
            .grid_state()
            .unwrap()
            .scrollable_id
            .clone();
    }
    state.domains.ui.state.library_surfaces.surfaces[&id]
        .scroll_id
        .clone()
}
fn sample(
    state: &State,
    size: Size,
    cache: user_interface::Cache,
    renderer: &mut iced::Renderer,
    scroll: Option<(iced::advanced::widget::Id, f32)>,
) -> (user_interface::Cache, f64, serde_json::Value) {
    let before =
        ferrex_player_ui::domains::ui::views::library_surface::wide_text_profile(state);
    let start = Instant::now();
    let mut ui = UserInterface::build(
        library::view_library(state),
        size,
        cache,
        renderer,
    );
    if let Some((id, y)) = scroll {
        let mut op: Box<dyn Operation<()>> =
            Box::new(operation::scrollable::scroll_to(
                id,
                operation::scrollable::AbsoluteOffset {
                    x: Some(0.),
                    y: Some(y),
                },
            ));
        loop {
            ui.operate(renderer, op.as_mut());
            match op.finish() {
                operation::Outcome::Chain(next) => op = next,
                _ => break,
            }
        }
    }
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    // Verify the actual result list outside the timing interval, including
    // after the navigation reducer changes the active scope or preferences.
    let id =
        ferrex_player_ui::domains::ui::views::library_surface::current_surface(
            state,
        )
        .expect("Browse surface");
    let mode = state.domains.ui.state.library_surfaces.preferences.mode(id);
    let mut results = ResultsViewport {
        target: scroll_id(state, id, mode),
        found: false,
    };
    ui.operate(renderer, &mut results);
    assert!(
        results.found,
        "expected a populated {id:?} {mode:?} viewport"
    );
    let cache = ui.into_cache();
    let after =
        ferrex_player_ui::domains::ui::views::library_surface::wide_text_profile(state);
    (
        cache,
        elapsed,
        json!({"native_text_layout_ms":(after.layout_ns-before.layout_ns) as f64 / 1_000_000.0,"native_text_layouts":after.layouts-before.layouts,"cache_lookups":after.lookups-before.lookups,"cache_hits":after.hits-before.hits,"cache_entries":after.entries}),
    )
}
fn transition(state: &mut State, id: SurfaceId, mode: ViewMode) -> f64 {
    let start = Instant::now();
    drop(crate::update::update(
        state,
        DomainMessage::Ui(LibraryUiMessage::SetViewMode(id, mode).into()),
    ));
    start.elapsed().as_secs_f64() * 1000.
}
#[test]
#[ignore = "explicit native CPU profile with isolated XDG"]
fn browse_modes_and_scopes_scale_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    // Resolve the same fonts as the desktop before timing native layout.
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        Vec::new(),
    );
    let settings = Program::settings(&program);
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in settings.fonts {
            fonts.load_font(font);
        }
    }
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .unwrap();
    let mut results = vec![];
    for titles in [1000, 10_000, 50_000] {
        for scope in ["All", "Movies", "Series"] {
            let (mut state, id, catalogue_titles) = setup(titles, scope);
            let accepted = ordered_ids(&state, id);
            assert_eq!(accepted.len(), titles);
            for mode in [ViewMode::Posters, ViewMode::Wide] {
                state
                    .domains
                    .ui
                    .state
                    .library_surfaces
                    .preferences
                    .set(id, mode);
                set_viewport(&mut state, id, Size::new(1440., 900.), 0.);
                let (mut cache, cold_ms, cold_text) = sample(
                    &state,
                    Size::new(1440., 900.),
                    user_interface::Cache::default(),
                    &mut renderer,
                    None,
                );
                let mut redraw = vec![];
                let mut redraw_text = vec![];
                for i in 0..8 {
                    let size =
                        Size::new(if i % 2 == 0 { 1440. } else { 1400. }, 900.);
                    set_viewport(&mut state, id, size, 0.);
                    state.domains.ui.state.hovered_media_id = (i%2==0).then(||ferrex_player_ui::infra::shader_widgets::poster::PosterInstanceKey::library_grid(accepted[0]));
                    // Production frame reducer; no timer-only substitute view.
                    drop(crate::update::update(
                        &mut state,
                        DomainMessage::Ui(
                            ferrex_player_ui::domains::ui::messages::UiMessage::FrameTick(
                                Instant::now(),
                            ),
                        ),
                    ));
                    assert_eq!(
                        state
                            .domains
                            .ui
                            .state
                            .library_surfaces
                            .preferences
                            .mode(id),
                        mode
                    );
                    let (next, ms, text) =
                        sample(&state, size, cache, &mut renderer, None);
                    cache = next;
                    redraw.push(ms);
                    redraw_text.push(text);
                }
                // Ordinary row movement and distant scrollbar jumps exercise
                // new unique paragraphs, rather than only reusing the warm top.
                let (columns, row_height) = if let SurfaceId::Library(library) =
                    id
                    && mode == ViewMode::Posters
                {
                    let grid = state
                        .tab_manager
                        .get_tab(TabId::Library(library))
                        .unwrap()
                        .grid_state()
                        .unwrap();
                    (grid.columns.max(1), grid.row_height)
                } else {
                    let geometry = library::geometry(&state, mode, 1440.);
                    (geometry.columns.max(1), geometry.row_height)
                };
                let rows = titles.div_ceil(columns);
                let normal_offsets = (1..=8)
                    .map(|row| row as f32 * row_height)
                    .collect::<Vec<_>>();
                let far_offsets =
                    [rows / 3, rows * 2 / 3, rows.saturating_sub(8), 0]
                        .map(|row| row as f32 * row_height);
                let mut row_scroll = vec![];
                let mut row_scroll_text = vec![];
                let mut far_jump = vec![];
                let mut far_jump_text = vec![];
                for (offsets, samples, native) in [
                    (
                        normal_offsets.as_slice(),
                        &mut row_scroll,
                        &mut row_scroll_text,
                    ),
                    (far_offsets.as_slice(), &mut far_jump, &mut far_jump_text),
                ] {
                    for &offset in offsets {
                        set_viewport(
                            &mut state,
                            id,
                            Size::new(1440., 900.),
                            offset,
                        );
                        let (next, ms, text) = sample(
                            &state,
                            Size::new(1440., 900.),
                            cache,
                            &mut renderer,
                            Some((scroll_id(&state, id, mode), offset)),
                        );
                        cache = next;
                        samples.push(ms);
                        native.push(text);
                    }
                }
                let mut scroll = vec![];
                let mut scroll_text = vec![];
                for offset in [2500., 5000., 0.] {
                    set_viewport(
                        &mut state,
                        id,
                        Size::new(1440., 900.),
                        offset,
                    );
                    let (next, ms, text) = sample(
                        &state,
                        Size::new(1440., 900.),
                        cache,
                        &mut renderer,
                        Some((scroll_id(&state, id, mode), offset)),
                    );
                    cache = next;
                    scroll.push(ms);
                    scroll_text.push(text);
                }
                let other = if mode == ViewMode::Wide {
                    ViewMode::Posters
                } else {
                    ViewMode::Wide
                };
                let mode_change_ms = [
                    transition(&mut state, id, other),
                    transition(&mut state, id, mode),
                ];
                assert_eq!(
                    ordered_ids(&state, id),
                    accepted,
                    "redraw, scroll and reflow preserve server membership/order"
                );
                results.push(json!({"scope":scope,"mode":format!("{mode:?}"),"titles":titles,"catalogue_titles":catalogue_titles,"first_view_layout_ms":cold_ms,"hover_frame_resize_redraw_ms":redraw,"retained_scroll_view_layout_ms":scroll,"ordinary_row_scroll_view_layout_ms":row_scroll,"ordinary_row_scroll_native_text":row_scroll_text,"ordinary_row_scroll_offsets":normal_offsets,"distant_jump_view_layout_ms":far_jump,"distant_jump_native_text":far_jump_text,"distant_jump_offsets":far_offsets,"mode_change_reducer_ms":mode_change_ms,"first_native_text":cold_text,"redraw_native_text":redraw_text,"scroll_native_text":scroll_text,"preserved_ordered_ids":true}));
                println!("BROWSE_MODE_CASE {}", results.last().unwrap());
            }
        }
    }
    let report = json!({"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").unwrap_or_default(),"build_profile":std::env::var("FERREX_BROWSE_BUILD_PROFILE").unwrap_or_else(|_| "cargo test debug".into()),"rich_metadata":std::env::var_os("FERREX_BROWSE_RICH_METADATA").is_some(),"unique_synopses":std::env::var_os("FERREX_BROWSE_UNIQUE_SYNOPSIS").is_some(),"rich_fixture_per_title":{"overview_bytes":5312,"cast":48,"crew":24,"keywords":32,"recommendations":48,"similar":48},"measures":"CPU production Browse view construction + native responsive layout; retained-scroll cases also apply the actual native scroll operation to the retained widget cache. Ordinary rows run first after hover/resize; distant jumps then legacy fixed offsets run against the same bounded text cache. Frame reducers execute outside the redraw timer; mode-change reducers are timed separately.","fixtures":"All has 80/20 movies/series. Individual-library scope has exactly the requested number of titles plus 25% in the other library. Server-position fixture reverses canonical title positions before timing. Authorized archived batches/bundles and accepted isolated All index responses.","limits":["No real server/network or account writes","No draw, GPU presentation, frame pacing, FPS or physical input latency claim","Controlled retained offsets are applied to production State and native widget cache; not a timed physical scrolling journey"],"results":results});
    if let Some(path) = std::env::var_os("FERREX_BROWSE_PROFILE_JSON") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    println!("BROWSE_MODE_PROFILE {report}");
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[samples.len() / 2]
}
fn write_profile(name: &str, results: serde_json::Value) {
    let report = json!({"profile":name,"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").unwrap_or_default(),"build_profile":std::env::var("FERREX_BROWSE_BUILD_PROFILE").unwrap_or_else(|_| "cargo test debug".into()),"rich_metadata":std::env::var_os("FERREX_BROWSE_RICH_METADATA").is_some(),"limits":["CPU reducer/scene/index work only; no draw, GPU, frame pacing or physical input latency claim","Debug build: compare relative numbers only"],"results":results});
    if let Some(path) = std::env::var_os("FERREX_BROWSE_PROFILE_JSON") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    println!("BROWSE_PROFILE {name} {report}");
}

/// Full post-reducer tail cost of the messages a pointer storm used to emit.
fn reducer_tail_profile() -> serde_json::Value {
    use ferrex_player_ui::domains::ui::interaction_ui::InteractionMessage;
    const MESSAGES: usize = 1000;
    let (mut state, id, _) = setup(10_000, "All");
    state.domains.ui.state.library_surfaces.preferences.browse = ViewMode::Wide;
    set_viewport(&mut state, id, Size::new(1440., 900.), 0.);
    drop(crate::update::update(&mut state, DomainMessage::NoOp));
    let messages: [(&str, fn() -> DomainMessage); 2] = [
        ("NoOp", || DomainMessage::NoOp),
        ("MouseMoved", || {
            DomainMessage::Ui(InteractionMessage::MouseMoved.into())
        }),
    ];
    let mut per_message = serde_json::Map::new();
    for (name, message) in messages {
        let start = Instant::now();
        for _ in 0..MESSAGES {
            drop(crate::update::update(&mut state, message()));
        }
        per_message.insert(
            name.into(),
            json!(start.elapsed().as_secs_f64() * 1e6 / MESSAGES as f64),
        );
    }
    json!({"scope":"All","mode":"Wide","titles":10_000,"messages":MESSAGES,"reducer_tail_us_per_message":per_message})
}

/// Ten-foot concrete-library scene construction and one D-pad move.
fn tenfoot_scene_profile(titles: usize) -> serde_json::Value {
    use ferrex_core::api::types::catalog_indices::{
        CatalogPartitionCount, CatalogPartitionCounts,
    };
    use ferrex_player_ui::{
        common::focus::{SpatialAction, SpatialDirection},
        domains::ui::{
            library_ui::all_libraries::{self, AppliedIndex},
            views::{
                library_surface::{MediaKey, index::BrowseIndex},
                tenfoot::browse,
            },
        },
    };
    let (mut state, id, _) = setup(titles, "Movies");
    let SurfaceId::Library(library) = id else {
        unreachable!()
    };
    let all = all_libraries::applied(&state).unwrap();
    let movies = all
        .index
        .movies
        .iter()
        .copied()
        .filter(|key| key.library_id == library)
        .collect::<Vec<MediaKey>>();
    assert_eq!(movies.len(), titles);
    // Accepted server-owned scoped order, as the scoped index reducer installs.
    let scoped = AppliedIndex {
        sort_groups: vec![],
        sort_values: vec![],
        authority: all.authority.clone(),
        request: uuid::Uuid::new_v4(),
        filters: all.filters.clone(),
        stamp: all.stamp.clone(),
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: titles,
                matched: titles,
            },
            series: CatalogPartitionCount {
                total: 0,
                matched: 0,
            },
        },
        normalized_query: None,
        observation: None,
        index: BrowseIndex {
            movies,
            series: vec![],
        },
    };
    let surfaces = &mut state.domains.ui.state.library_surfaces;
    surfaces
        .scoped_indices
        .insert(library, std::sync::Arc::new(scoped));
    surfaces
        .preferences
        .libraries
        .insert(library, ViewMode::Wide);
    state.interface_mode = ferrex_player_ui::state::InterfaceMode::TenFoot;
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let targets = browse::scene(&state).targets.len();
    assert!(targets >= 2 * titles, "scene must register every title");
    let mut scene_ms = vec![];
    for _ in 0..10 {
        let start = Instant::now();
        drop(browse::scene(&state));
        scene_ms.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let mut input_ms = vec![];
    for _ in 0..10 {
        let start = Instant::now();
        drop(browse::input(
            &mut state,
            SpatialAction::Move(SpatialDirection::Down),
        ));
        input_ms.push(start.elapsed().as_secs_f64() * 1000.);
    }
    json!({"titles":titles,"mode":"Wide","targets":targets,"scene_ms_median":median_ms(scene_ms.clone()),"scene_ms":scene_ms,"input_move_down_ms_median":median_ms(input_ms.clone()),"input_move_down_ms":input_ms})
}

#[test]
#[ignore = "explicit native CPU profile with isolated XDG"]
fn browse_input_tail_and_tenfoot_scene_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let tail = reducer_tail_profile();
    println!("BROWSE_INPUT_CASE {tail}");
    let scenes = [1000, 10_000]
        .map(|titles| {
            let case = tenfoot_scene_profile(titles);
            println!("BROWSE_INPUT_CASE {case}");
            case
        })
        .to_vec();
    write_profile(
        "browse_input_tail_and_tenfoot_scene",
        json!({"reducer_tail":tail,"tenfoot_browse":scenes}),
    );
}

/// Canonical Title/Asc index rebuilds during library load and server positions.
#[test]
#[ignore = "explicit native CPU profile with isolated XDG"]
fn browse_title_index_refresh_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut results = vec![];
    for titles in [10_000, 50_000] {
        let (mut state, id, _) = setup(titles, "Movies");
        let SurfaceId::Library(library) = id else {
            unreachable!()
        };
        let positions: Vec<_> = (0..titles as u32).rev().collect();
        let TabState::Library(tab) = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
        else {
            unreachable!()
        };
        let mut apply_ms = vec![];
        for _ in 0..5 {
            let start = Instant::now();
            assert!(tab.apply_sorted_positions(&positions, None));
            apply_ms.push(start.elapsed().as_secs_f64() * 1000.);
        }
        let reversed = tab.cached_index_ids.clone();
        let mut refresh_ms = vec![];
        for _ in 0..5 {
            tab.needs_refresh = true;
            let start = Instant::now();
            tab.refresh_from_repo();
            refresh_ms.push(start.elapsed().as_secs_f64() * 1000.);
            assert!(!tab.needs_refresh);
        }
        assert_eq!(tab.cached_index_ids.len(), titles);
        assert_eq!(
            tab.cached_index_ids
                .iter()
                .rev()
                .copied()
                .collect::<Vec<_>>(),
            reversed,
            "reversed server positions over the canonical Title/Asc index"
        );
        let case = json!({"titles":titles,"apply_sorted_positions_ms_median":median_ms(apply_ms.clone()),"apply_sorted_positions_ms":apply_ms,"refresh_from_repo_ms_median":median_ms(refresh_ms.clone()),"refresh_from_repo_ms":refresh_ms});
        println!("BROWSE_INDEX_CASE {case}");
        results.push(case);
    }
    write_profile("browse_title_index_refresh", json!(results));
}

/// These activations have to go through a single retained native widget tree.
/// A route string or a cached focus id alone cannot cause the final Enter.
#[test]
#[ignore = "requires the native WGPU renderer and isolated XDG directories"]
fn native_media_keyboard_return_and_save_focus() {
    use super::collection_save_tests::{Step, stage_live};
    use ferrex_core::player_prelude::{MediaID, MovieID, UserWatchState};
    use ferrex_player_ui::common::{
        focus::FocusMessage,
        input_focus::{Action, Placement},
    };
    use ferrex_player_ui::domains::ui::{
        channels::authoring::personal::model::GlobalItem,
        shell_ui::UiShellMessage, types::ViewState, windows::WindowKind,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_path_buf());
    std::fs::create_dir_all(&output).unwrap();
    let (mut state, id, _) = setup(100, "All");
    let first = ordered_ids(&state, id)[0];
    let size = state.window_size;
    // iced_test emits widget keys but does not broadcast the window Tab
    // subscription. Send its real traversal message to the retained tree.
    let tab = || {
        Step::Message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: false,
        }))
    };
    let focus = |id: String| {
        Step::Message(DomainMessage::Focus(FocusMessage::Request {
            window: WindowKind::Main,
            action: Action::Focus {
                target: iced::widget::Id::from(id),
                placement: Placement::Preserve,
            },
        }))
    };
    state
        .domains
        .ui
        .state
        .library_surfaces
        .preferences
        .set(id, ViewMode::Posters);
    let state = stage_live(
        state,
        &[
            // Begin at the end of the toolbar. Tab must reach the first
            // movie as a single stop including both caption and artwork.
            focus("browse-filter-open".into()),
            tab(),
            Step::Input("type enter"),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            )),
            Step::Input("type enter"),
        ],
        &output.join("keyboard-reopened-detail.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail{movie_id} if movie_id.to_uuid()==first)
    );
    // A movie watched before has something to keep behind More.
    let mut state = state;
    let media = MediaID::Movie(MovieID(first));
    let personal = &mut state.domains.ui.state.channels.personal;
    personal.watch_error = None;
    personal.global.observe(GlobalItem {
        media_id: media,
        canonical_key: "movie:watched-before".into(),
        watched: true,
        completion_count: 1,
        revision: 1,
    });
    state
        .domains
        .media
        .state
        .user_watch_state
        .get_or_insert_with(UserWatchState::new)
        .completed
        .insert(first);
    let state = stage_live(
        state,
        &[
            focus("detail-action-save-to-collection".into()),
            tab(),
            Step::Input("type enter"),
            Step::Input("type escape"),
            Step::Input("type enter"),
        ],
        &output.join("keyboard-reopened-more.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.navigation.watch_menu(), Some("more"));
    let state = stage_live(
        state,
        &[Step::Input("click (84,648)")],
        &output.join("closed-more.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.navigation.watch_menu(), None);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail{movie_id} if movie_id.to_uuid()==first)
    );
    let state = stage_live(
        state,
        &[
            focus("detail-action-play".into()),
            tab(),
            Step::Input("type enter"),
            Step::Input("type escape"),
            // Stale focus targets must not blur a valid, restored action.
            focus("removed-action".into()),
            Step::Input("type enter"),
        ],
        &output.join("keyboard-reopened-save.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .collection_save
            .media_id()
            .unwrap()
            .to_uuid(),
        first
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id} if movie_id.to_uuid()==first)
    );
}

/// Take a real scrollbar jump, click a visible poster or its caption,
/// then activate the restored action without another click or Tab press.
#[test]
#[ignore = "requires the native WGPU renderer and isolated XDG directories"]
fn native_media_pointer_return_at_depth() {
    use super::collection_save_tests::{Step, stage_live};
    use ferrex_player_ui::domains::ui::{
        shell_ui::UiShellMessage, types::ViewState,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_path_buf());
    std::fs::create_dir_all(&output).unwrap();
    let mut expected = None;
    for (source, click) in
        [("art", "click (159,265)"), ("caption", "click (150,415)")]
    {
        let (mut state, id, _) = setup(200, "All");
        let size = state.window_size;
        state
            .domains
            .ui
            .state
            .library_surfaces
            .preferences
            .set(id, ViewMode::Posters);
        let state = stage_live(
            state,
            &[Step::Input("click (1435,400)"), Step::Input(click)],
            &output.join(format!("pointer-{source}-detail.png")),
            size,
        );
        let y = state.domains.ui.state.library_surfaces.surfaces[&id].scroll_y;
        assert!(
            y > size.height,
            "jump did not reach the middle of the library: {y}"
        );
        let ViewState::MovieDetail { movie_id: opened } =
            state.domains.ui.state.view
        else {
            panic!(
                "expected a visible movie at offset {y}, got {:?}",
                state.domains.ui.state.view
            );
        };
        let state = stage_live(
            state,
            &[
                Step::Message(DomainMessage::Ui(
                    UiShellMessage::NavigateBack.into(),
                )),
                Step::Input("type enter"),
            ],
            &output.join(format!("pointer-{source}-reopened.png")),
            size,
        );
        assert!(
            matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id} if movie_id==opened)
        );
        let state = stage_live(
            state,
            &[Step::Message(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            ))],
            &output.join(format!("pointer-{source}-origin.png")),
            size,
        );
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        let restored =
            state.domains.ui.state.library_surfaces.surfaces[&id].scroll_y;
        assert!(
            (restored - y).abs() <= 1.,
            "initial offset {y}, restored {restored}"
        );
        assert_eq!(
            *expected.get_or_insert(opened),
            opened,
            "poster and title must open the same movie"
        );
    }
}
