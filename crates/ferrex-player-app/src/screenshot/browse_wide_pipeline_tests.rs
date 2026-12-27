//! Visible Wide ordering, anchor, authorization and ordinary image-cache checks.
use super::*;
use ferrex_core::player_prelude::{
    ImageRequest, ImageSize, Media, MediaID, MovieID, PosterSize, Priority,
    SeriesID,
};
use ferrex_player_ui::domains::metadata::{
    demand_planner::{build_desired_set, start_planner},
    image_service::UnifiedImageService,
};
use ferrex_player_ui::domains::ui::{
    tabs::{TabId, TabState},
    views::library_surface::{
        self, MediaKey, SurfaceId, ViewMode, index::BrowseIndex, wide_images,
    },
};
use iced::advanced::{
    renderer::Headless,
    widget::{Id, Operation},
};
use iced_test::runtime::{UserInterface, user_interface};

#[derive(Default)]
struct Titles(Vec<String>, Vec<String>);
impl Operation for Titles {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn text(&mut self, _: Option<&Id>, _: iced::Rectangle, text: &str) {
        self.1.push(text.to_owned());
        if text.starts_with("Movie ") || text.starts_with("Series ") {
            self.0.push(text.to_owned());
        }
    }
}
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn wide_renders_server_position_order_and_preserves_native_poster_anchor() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        None,
    ))
    .unwrap();
    for scope in ["Movies", "Series"] {
        let (mut state, id, _) =
            super::browse_mode_performance_tests::setup(100, scope);
        let SurfaceId::Library(library) = id else {
            unreachable!()
        };
        let positions = [
            99, 4, 75, 3, 49, 20, 1, 80, 2, 69, 30, 5, 60, 7, 9, 10, 12, 14,
        ];
        let (ids, columns, row_height, scroll_id) = {
            let TabState::Library(tab) = state
                .tab_manager
                .get_tab_mut(TabId::Library(library))
                .unwrap()
            else {
                unreachable!()
            };
            assert!(tab.apply_sorted_positions(&positions, None));
            (
                tab.cached_index_ids.clone(),
                tab.grid_state.columns,
                tab.grid_state.row_height,
                tab.grid_state.scrollable_id.clone(),
            )
        };
        state.domains.ui.state.library_surfaces.preferences.browse =
            ViewMode::Wide;
        let expected = ids
            .iter()
            .map(|uuid| {
                let media_id = if scope == "Movies" {
                    MediaID::Movie(MovieID(*uuid))
                } else {
                    MediaID::Series(SeriesID(*uuid))
                };
                match state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&media_id)
                    .unwrap()
                {
                    Media::Movie(m) => m.title.to_string(),
                    Media::Series(s) => s.title.to_string(),
                    _ => unreachable!(),
                }
            })
            .collect::<Vec<_>>();
        let mut ui = UserInterface::build(
            ferrex_player_ui::domains::ui::views::library::view_library(&state),
            Size::new(1440., 900.),
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut titles = Titles::default();
        ui.operate(&renderer, &mut titles);
        assert!(!titles.0.is_empty());
        assert!(
            titles.0.len() < ids.len(),
            "native viewport must not create offscreen Wide cards"
        );
        assert_eq!(
            titles.0,
            expected[..titles.0.len()],
            "Wide must preserve the non-title-sorted server position response"
        );
        drop(ui);
        state.domains.ui.state.library_surfaces.preferences.browse =
            ViewMode::Posters;
        let first = columns * 2;
        let TabState::Library(tab) = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
        else {
            unreachable!()
        };
        tab.grid_state.scroll_position = 2. * row_height;
        tab.grid_state.calculate_visible_range();
        let media_id = if scope == "Movies" {
            MediaID::Movie(MovieID(ids[first]))
        } else {
            MediaID::Series(SeriesID(ids[first]))
        };
        drop(crate::update::update(
            &mut state,
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::library_ui::LibraryUiMessage::SetViewMode(
                    id,
                    ViewMode::Wide,
                )
                .into(),
            ),
        ));
        assert_eq!(
            library_surface::retained(&state).surfaces[&id].anchor,
            Some(BrowseIndex::key(MediaKey {
                library_id: library,
                media_id
            }))
        );
        let TabState::Library(tab) =
            state.tab_manager.get_tab(TabId::Library(library)).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(tab.cached_index_ids, ids);
        assert_eq!(tab.grid_state.columns, columns);
        assert_eq!(tab.grid_state.row_height, row_height);
        assert_eq!(tab.grid_state.scrollable_id, scroll_id);
    }

    // A collapsed toolbar must describe accepted results even while another
    // genre is staged in the editor. Inspect the actual native text operation.
    let (mut state, id, _) =
        super::browse_mode_performance_tests::setup(100, "All");
    let applied = std::sync::Arc::get_mut(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_all
            .applied
            .as_mut()
            .unwrap(),
    )
    .unwrap();
    applied.filters.genres = vec!["Action".into()];
    state.domains.ui.state.selected_genres = vec![
        ferrex_core::player_prelude::UiGenre::Action,
        ferrex_core::player_prelude::UiGenre::Drama,
    ];
    let mut ui = UserInterface::build(
        ferrex_player_ui::domains::ui::views::library::view_library(&state),
        Size::new(1440., 900.),
        user_interface::Cache::default(),
        &mut renderer,
    );
    let mut text = Titles::default();
    ui.operate(&renderer, &mut text);
    assert!(text.1.iter().any(|text| text == "1 active"));
    assert!(!text.1.iter().any(|text| text == "2 active"));
    drop(ui);

    for mode in [ViewMode::Wide, ViewMode::Posters] {
        drop(crate::update::update(
            &mut state,
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::library_ui::LibraryUiMessage::SetViewMode(
                    id, mode,
                )
                .into(),
            ),
        ));
        assert_eq!(
            library_surface::retained(&state).surfaces[&id].scroll_y,
            0.0
        );
    }
    // A real nonzero Poster position must still preserve its typed anchor.
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = library_surface::SurfaceGeometry::new(
        ViewMode::Posters,
        state.window_size.width
            - 2.0
                * library_surface::view::content_inset(
                    state.window_size.width,
                    layout.scale,
                ),
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    let anchor =
        ferrex_player_ui::domains::ui::library_ui::all_libraries::applied(
            &state,
        )
        .unwrap()
        .index
        .anchor(geometry, 2500.)
        .unwrap();
    state
        .domains
        .ui
        .state
        .library_surfaces
        .surface_mut(id)
        .scroll_y = 2500.;
    drop(crate::update::update(
        &mut state,
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::library_ui::LibraryUiMessage::SetViewMode(
                id,
                ViewMode::Wide,
            )
            .into(),
        ),
    ));
    let surface = &library_surface::retained(&state).surfaces[&id];
    assert_eq!(surface.anchor, Some(BrowseIndex::key(anchor)));
    assert!(surface.scroll_y > 0.0);
}

#[tokio::test]
async fn wide_demand_is_bounded_authorized_and_reuses_regular_poster_cache() {
    let mut state =
        super::browse_control_row_tests::indexed_fixture_counts(100, 25);
    state.window_size = Size::new(1440., 900.);
    state.domains.ui.state.library_surfaces.preferences.browse = ViewMode::Wide;
    let grant = state.content_access.clone().unwrap();
    let snapshot = state
        .domains
        .ui
        .state
        .repo_accessor
        .local_catalogue_snapshot(&grant, None)
        .unwrap();
    // Distinct authorized image IDs make catalogue-wide or duplicate demand
    // visible. Install through the same repository upsert as reference hydration.
    for (i, record) in snapshot.records.into_iter().enumerate() {
        let mut media = record.media;
        let poster = Some(uuid::Uuid::from_u128(8_000_000 + i as u128 * 2));
        let backdrop = Some(uuid::Uuid::from_u128(8_000_001 + i as u128 * 2));
        match &mut media {
            Media::Movie(m) => {
                m.details.primary_poster_iid = poster;
                m.details.primary_backdrop_iid = backdrop;
            }
            Media::Series(s) => {
                s.details.primary_poster_iid = poster;
                s.details.primary_backdrop_iid = backdrop;
            }
            _ => continue,
        };
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(media, &record.key.library_id)
            .unwrap();
    }
    let (service, _wake) = UnifiedImageService::new(4);
    state.image_service = std::sync::Arc::new(service);
    let plan = wide_images::demand(&state, Instant::now()).unwrap();
    assert!(!plan.visible_ids.is_empty());
    assert!(!plan.prefetch_ids.is_empty());
    let desired = build_desired_set(
        plan.visible_ids.clone(),
        plan.prefetch_ids.clone(),
        plan.background_ids.clone(),
        plan.poster_size,
        plan.context.as_ref(),
    );
    assert!(desired.len() <= 96 && desired.len() < 125 * 2);
    assert!(desired.iter().any(|(_, p)| *p == Priority::Visible));
    assert!(desired.iter().any(|(_, p)| *p == Priority::Preload));
    assert!(desired.iter().all(|(r, _)| matches!(
        r.size,
        ImageSize::Poster(PosterSize::W92)
            | ImageSize::Backdrop(
                ferrex_core::player_prelude::BackdropSize::W780
            )
    )));
    for (request, priority) in &desired {
        state
            .image_service
            .request_image(request.clone().with_priority(*priority));
        state
            .image_service
            .request_image(request.clone().with_priority(*priority));
    }
    assert_eq!(
        state.image_service.queue_len(),
        desired.len(),
        "repeat Wide redraw uses existing deduplicated queue"
    );
    let poster = desired
        .iter()
        .find(|(r, _)| matches!(r.size, ImageSize::Poster(_)))
        .unwrap()
        .0
        .clone();
    let regular =
        ImageRequest::new(poster.iid, ImageSize::Poster(PosterSize::W342));
    state.image_service.mark_loaded(
        &regular,
        iced::widget::image::Handle::from_rgba(
            342,
            513,
            vec![127; 342 * 513 * 4],
        ),
        (342 * 513 * 4) as u64,
    );
    assert_eq!(wide_images::poster_size(&state, None, 1.), PosterSize::W92);
    let window = iced::window::Id::unique();
    state.windows.set(
        ferrex_player_ui::domains::ui::windows::WindowKind::Main,
        window,
    );
    let observed = state.window_size;
    let request = state
        .domains
        .ui
        .state
        .library_surfaces
        .display_pixel_ratio_request;
    let observe = |id, request, pixel_ratio| {
        DomainMessage::Ui(ferrex_player_ui::domains::ui::window_ui::WindowUiMessage::MainWindowPixelRatioObserved {id, observed_at_size:observed,request,pixel_ratio}.into())
    };
    drop(crate::update::update(
        &mut state,
        observe(iced::window::Id::unique(), request, 2.),
    ));
    assert_eq!(wide_images::pixel_ratio(&state), 1.);
    drop(crate::update::update(
        &mut state,
        observe(window, request.wrapping_add(1), 2.),
    ));
    assert_eq!(wide_images::pixel_ratio(&state), 1.);
    drop(crate::update::update(
        &mut state,
        observe(window, request, 2.),
    ));
    assert_eq!(wide_images::pixel_ratio(&state), 2.);
    assert_eq!(wide_images::poster_size(&state, None, 1.), PosterSize::W154);
    assert_eq!(
        wide_images::backdrop_size(&state, uuid::Uuid::nil(), 450.),
        ferrex_core::player_prelude::BackdropSize::W1280
    );
    assert_eq!(
        wide_images::poster_size(&state, Some(poster.iid), 1.),
        PosterSize::W342,
        "sufficient regular Poster cache survives 2x"
    );
    state.domains.ui.state.library_surfaces.display_pixel_ratio = Some(1.);
    assert_eq!(
        wide_images::poster_size(&state, Some(poster.iid), 1.),
        PosterSize::W342,
        "warm regular poster must be reused without a second smaller download"
    );
    let warm_bytes = state.image_service.resident_bytes().as_bytes();
    assert_eq!(warm_bytes, (342 * 513 * 4) as u64);
    let plan = wide_images::demand(&state, Instant::now()).unwrap();
    let (handle, task) = start_planner(state.image_service.clone());
    handle.send(plan);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(state.image_service.is_loaded(&regular));
    assert!(
        !state.image_service.is_queued(&poster),
        "ordinary planner trims the now-unneeded smaller request"
    );
    assert!(
        !state.image_service.is_queued(&regular),
        "loaded ordinary poster is not fetched again"
    );
    assert_eq!(
        state.image_service.resident_bytes().as_bytes(),
        warm_bytes,
        "Wide cache reuse does not allocate another decoded poster"
    );
    task.abort();
    state.content_access = None;
    assert!(
        wide_images::demand(&state, Instant::now()).is_none(),
        "no authority means no new Wide image demand"
    );
}
