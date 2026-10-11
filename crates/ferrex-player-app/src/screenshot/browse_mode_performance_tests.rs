//! Comparable real production view/layout CPU profiles for both Browse modes.
//! Fixture preparation and accepted index installation are outside redraw timing.
use super::*;
use crate::domains::ui::{
    library_ui::LibraryUiMessage,
    shell_ui::Scope,
    tabs::{TabId, TabState},
    views::{
        library,
        library_surface::{SurfaceId, ViewMode},
    },
};
use ferrex_core::player_prelude::{LibraryType, MediaIDLike};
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
    (state, id, movies + series)
}

fn ordered_ids(state: &State, id: SurfaceId) -> Vec<uuid::Uuid> {
    match id {
        SurfaceId::BrowseAll => {
            crate::domains::ui::library_ui::all_libraries::applied(state)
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
fn set_viewport(state: &mut State, id: SurfaceId, size: Size, offset: f32) {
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
fn scroll_id(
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
        crate::domains::ui::views::library_surface::wide_text_profile(state);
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
    let cache = ui.into_cache();
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    let after =
        crate::domains::ui::views::library_surface::wide_text_profile(state);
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
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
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
                state.domains.ui.state.library_surfaces.preferences.browse =
                    mode;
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
                    state.domains.ui.state.hovered_media_id = (i%2==0).then(||crate::infra::shader_widgets::poster::PosterInstanceKey::new(accepted[0],None));
                    // Production frame reducer; no timer-only substitute view.
                    drop(crate::update::update(
                        &mut state,
                        DomainMessage::Ui(
                            crate::domains::ui::messages::UiMessage::FrameTick(
                                Instant::now(),
                            ),
                        ),
                    ));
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
