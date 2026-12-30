//! Exercise native input, card rendering and the retained position together.
use super::{
    browse_mode_performance_tests::setup,
    collection_save_tests::{Step, stage_live},
    *,
};
use ferrex_player_ui::domains::ui::{
    library_ui::all_libraries,
    shell_ui::Scope,
    types::ViewState,
    views::library_surface::{
        SurfaceId, ViewMode, cursor::Group, index::BrowseIndex,
    },
};

fn runtime_grid(mode: ViewMode) -> State {
    use ferrex_core::player_prelude::{SortBy, SortOrder};
    let (mut state, id, _) = setup(251, "All");
    let ui = &mut state.domains.ui.state;
    ui.sort_by = SortBy::Runtime;
    ui.sort_order = SortOrder::Descending;
    let surfaces = &mut ui.library_surfaces;
    surfaces.browse_all.sort = ui.sort_by;
    surfaces.browse_all.order = ui.sort_order;
    surfaces.preferences.set(id, mode);
    let applied =
        std::sync::Arc::get_mut(surfaces.browse_all.applied.as_mut().unwrap())
            .unwrap();
    applied.filters.sort = Some(ui.sort_by);
    applied.filters.order = Some(ui.sort_order);
    let movie_count = applied.index.movies.len();
    let mut groups = Vec::new();
    applied.sort_values.clear();
    for (series, len, base) in [
        (false, movie_count, 0),
        (true, applied.index.series.len(), movie_count),
    ] {
        let step = len.div_ceil(9);
        for (i, start) in (0..len).step_by(step).enumerate() {
            let min = 180 - 15 * i;
            applied.sort_values.extend(
                (0..step.min(len - start))
                    .map(|n| Some((min + 14 - n.min(14)) as i64)),
            );
            groups.push(Group {
                label: format!("{min}–{} min", min + 14),
                start: base + start,
                count: step.min(len - start),
                series,
            });
        }
    }
    applied.sort_groups = groups;
    state
}

/// A wheel gesture can open the panel under a stationary pointer. Only a
/// deliberate move onto the panel may switch the wheel to stepping by group.
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_sort_cursor_shares_wheel_and_keyboard_input_with_the_grid() {
    use ferrex_player_ui::domains::ui::views::library;
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        None,
    ))
    .unwrap();
    let mut state = runtime_grid(ViewMode::Wide);
    let id = SurfaceId::BrowseAll;
    let mut cache = user_interface::Cache::default();
    let mut last_y = 0.;
    for i in 0..3 {
        let position =
            iced::Point::new(if i == 2 { 1350. } else { 1360. }, 162.);
        let mut ui = UserInterface::build(
            library::view_library(&state),
            state.window_size,
            cache,
            &mut renderer,
        );
        let mut events = Vec::new();
        if i != 1 {
            events.push(iced::Event::Mouse(mouse::Event::CursorMoved {
                position,
            }));
        }
        events.push(iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0., y: -48. },
        }));
        let mut messages = vec![];
        ui.update(
            &events,
            mouse::Cursor::Available(position),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            drop(crate::update::update(
                &mut state,
                DomainMessage::Ui(message),
            ));
        }
        let surface = &state.domains.ui.state.library_surfaces.surfaces[&id];
        let y = surface.scroll_y;
        if i < 2 {
            assert!(
                y > last_y && y - last_y < 200.,
                "expected smooth motion at step {i}: {last_y} -> {y}"
            );
        } else {
            assert!(
                y - last_y > state.window_size.height,
                "expected a deliberate group jump: {last_y} -> {y}"
            );
        }
        last_y = y;
    }

    // Starting outside the results, Shift+Tab should reach the edge in
    // one step. Traversing again must release its navigation keys.
    use ferrex_player_ui::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
        views::library_surface::cursor::Message,
    };
    use iced::{
        advanced::widget::{Operation, operation},
        keyboard::{
            self, Key,
            key::{Named, NativeCode, Physical},
        },
    };
    let last = all_libraries::applied(&state).unwrap().sort_groups.len() - 1;
    let mut ui = UserInterface::build(
        library::view_library(&state),
        state.window_size,
        cache,
        &mut renderer,
    );
    for active in [true, false] {
        let mut op: Box<dyn Operation> =
            Box::new(operation::focusable::focus_previous());
        loop {
            ui.operate(&renderer, op.as_mut());
            match op.finish() {
                operation::Outcome::Chain(next) => op = next,
                _ => break,
            }
        }
        let end = Key::Named(Named::End);
        let mut messages = vec![];
        let _ = ui.update(
            &[iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: end.clone(),
                modified_key: end,
                physical_key: Physical::Unidentified(NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        assert_eq!(messages.iter().any(|m| matches!(m,
            UiMessage::Library(LibraryUiMessage::Cursor(Message::Choose(_, stop))) if *stop == last
        )), active, "End should seek only while the track owns focus");
    }
}

/// Rebuild the actual virtual grid across a long drag. The retained track
/// must continue to scrub even over the first column in another section.
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_sort_cursor_holds_the_mouse_over_the_far_side_of_the_grid() {
    use ferrex_player_ui::domains::ui::{
        library_ui::LibraryUiMessage, messages::UiMessage,
        views::library_surface::cursor::Message, windows::WindowKind,
    };
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        None,
    ))
    .unwrap();
    for mode in [ViewMode::Wide, ViewMode::Posters] {
        let mut state = runtime_grid(mode);
        let window = window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        let last =
            all_libraries::applied(&state).unwrap().sort_groups.len() - 1;
        let mut cache = user_interface::Cache::default();
        let start = iced::Point::new(1431., 325.);
        let left = iced::Point::new(12., 892.);
        let card = iced::Point::new(125., 288.);
        let moved = |position| mouse::Event::CursorMoved { position };
        let mut stops = vec![];
        for (position, event) in [
            (start, mouse::Event::ButtonPressed(mouse::Button::Left)),
            (left, moved(left)),
            (card, moved(card)),
            (card, mouse::Event::ButtonReleased(mouse::Button::Left)),
            (left, moved(left)),
        ] {
            let mut ui = UserInterface::build(
                crate::view::view(&state, window),
                state.window_size,
                cache,
                &mut renderer,
            );
            let mut messages = vec![];
            let _ = ui.update(
                &[iced::Event::Mouse(event)],
                mouse::Cursor::Available(position),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            cache = ui.into_cache();
            for message in messages {
                if let DomainMessage::Ui(UiMessage::Library(
                    LibraryUiMessage::Cursor(Message::Choose(_, stop)),
                )) = &message
                {
                    stops.push(*stop);
                }
                drop(crate::update::update(&mut state, message));
            }
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        }
        assert_eq!(
            stops.len(),
            3,
            "only the press and two held moves seek: {stops:?}"
        );
        assert_eq!(stops[1], last);
        assert!(stops[2] < last / 2);
    }
}

/// Exercise the actual Widget -> message -> virtual grid path. The last movie
/// row and first series row deliberately have different occupancies.
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_sort_cursor_reaches_both_sections_in_both_layouts() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_path_buf());
    std::fs::create_dir_all(&output).unwrap();
    for (mode, name) in
        [(ViewMode::Posters, "posters"), (ViewMode::Wide, "wide")]
    {
        let state = runtime_grid(mode);
        let id = SurfaceId::BrowseAll;
        let size = state.window_size;
        let state = stage_live(
            state,
            &[Step::Input("click (1432,325)")],
            &output.join(format!("cursor-desktop-{name}.png")),
            size,
        );
        let surfaces = &state.domains.ui.state.library_surfaces;
        let applied = surfaces.browse_all.applied.as_ref().unwrap();
        let first = &surfaces.surfaces[&id];
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert!(
            first.scroll_y > size.height,
            "did not jump: {}",
            first.scroll_y
        );
        assert!(
            applied.sort_groups.iter().any(|g| !g.series
                && first.anchor
                    == Some(BrowseIndex::key(applied.index.movies[g.start]))),
            "must retain the first movie of the selected group, even in a mixed row"
        );
        let movie_count = applied.index.movies.len();
        let last = applied.sort_groups.last().unwrap();
        let expected =
            BrowseIndex::key(applied.index.series[last.start - movie_count]);
        let state = stage_live(
            state,
            &[Step::Input("click (1432,884)")],
            &output.join(format!("cursor-series-{name}.png")),
            size,
        );
        assert_eq!(
            state.domains.ui.state.library_surfaces.surfaces[&id].anchor,
            Some(expected)
        );
    }
}

/// The Fall and Fantastic Mr. Fox share a row with a different initial.
/// Clicking F from G must land on the exact first match and leave whichever
/// poster is under the unfolded thumb alone.
#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_sort_cursor_selects_a_neighbor_over_loaded_artwork() {
    use ferrex_core::api::types::catalog_indices::{
        AllLibraryIndicesRequest, CatalogSortGroup,
    };
    use ferrex_player_repository::{CatalogueOrigin, CatalogueReceipt};
    use ferrex_player_ui::common::messages::ContentTaskAuthority;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_path_buf());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(1440., 900.);
    use ferrex_core::player_prelude::{SortBy, SortOrder};
    for (mode, name, sort) in [
        (ViewMode::Posters, "posters", SortBy::Title),
        (ViewMode::Wide, "wide", SortBy::Title),
        (ViewMode::Posters, "posters", SortBy::Bitrate),
        (ViewMode::Wide, "wide", SortBy::Bitrate),
        (ViewMode::Wide, "wide", SortBy::DateAdded),
    ] {
        let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
        state.window_size = size;
        let grant = state.content_access.as_ref().unwrap().snapshot().clone();
        let receipts = state
            .domains
            .library
            .state
            .libraries
            .iter()
            .map(|l| {
                (
                    l.id,
                    CatalogueReceipt {
                        origin: CatalogueOrigin::Online,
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
        state.domains.ui.state.scope = Scope::BrowseAll;
        let id = SurfaceId::BrowseAll;
        state
            .domains
            .ui
            .state
            .library_surfaces
            .preferences
            .set(id, mode);
        drop(crate::update::update(&mut state, DomainMessage::NoOp));
        let request_id = all_libraries::pending_request(&state).unwrap();
        let mut response = runtime
            .block_on(state.api_service.all_library_indices(
                AllLibraryIndicesRequest {
                    request_id,
                    schema_version: 1,
                    library_id: None,
                    filters: all_libraries::draft_spec(&state),
                    expected: None,
                },
            ))
            .unwrap();
        response.sort_groups = [
            (0, "A"),
            (2, "B"),
            (3, "F"),
            (5, "G"),
            (6, "L"),
            (7, "S"),
            (9, "T"),
        ]
        .into_iter()
        .map(|(start, label)| CatalogSortGroup {
            start,
            label: label.into(),
        })
        .collect();
        let authority = ContentTaskAuthority::capture(&state).unwrap();
        drop(all_libraries::loaded(
            &mut state,
            request_id,
            authority,
            Ok(response),
        ));
        if sort != SortBy::Title {
            // Also exercise a short admitted list without cursor stops. The
            // visible cards keep their archive facts on a new scalar order.
            let ui = &mut state.domains.ui.state;
            ui.sort_by = sort;
            ui.sort_order = SortOrder::Descending;
            let all = &mut ui.library_surfaces.browse_all;
            all.sort = sort;
            all.order = ui.sort_order;
            let applied =
                std::sync::Arc::get_mut(all.applied.as_mut().unwrap()).unwrap();
            applied.filters.sort = Some(sort);
            applied.filters.order = Some(ui.sort_order);
            applied.sort_groups.clear();
            let movies = applied.index.movies.len();
            applied.sort_values = (0..movies + applied.index.series.len())
                .map(|i| {
                    if sort == SortBy::DateAdded {
                        Some(20_196 - i as i64 * 51)
                    } else {
                        (i < movies)
                            .then_some(19_820_000 - i as i64 * 1_425_000)
                    }
                })
                .collect();
            let output = output.join(format!("facts-{sort:?}-{name}.png"));
            let first = if sort == SortBy::DateAdded {
                "Added "
            } else {
                "19.8 Mbps"
            };
            select_over_artwork(&mut state, &output, Some(first));
            continue;
        }
        let order = all_libraries::applied(&state).unwrap();
        let expected = BrowseIndex::key(order.index.movies[3]);
        select_over_artwork(
            &mut state,
            &output.join(format!("cursor-title-{name}.png")),
            None,
        );
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(
            state.domains.ui.state.library_surfaces.surfaces[&id].anchor,
            Some(expected)
        );
    }
}

/// Use one renderer across uploads and both clicks. The emulator's single
/// screenshot consumes its private UI cache before the atlas is ready.
fn select_over_artwork(
    state: &mut State,
    output: &Path,
    expected: Option<&str>,
) {
    use iced::advanced::widget::{Id, Operation};
    #[derive(Default)]
    struct Labels(Vec<String>);
    impl Operation for Labels {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn text(&mut self, _: Option<&Id>, _: iced::Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }
    let interact = expected.is_none();
    use ferrex_player_ui::{
        domains::ui::windows::WindowKind, infra::wallpaper,
    };
    use iced::{Event, Point, advanced::widget::operation::scrollable};
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };

    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    let settings = Program::settings(&program);
    for font in settings.fonts {
        iced_wgpu::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(font);
    }
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .unwrap();
    let window = window::Id::unique();
    state.windows.set(WindowKind::Main, window);
    wallpaper::paint_now(state);
    let size = state.window_size;
    let pixels = Size::new(size.width as u32, size.height as u32);
    let theme = Program::theme(&program, state, window).unwrap();
    let style = Program::style(&program, state, &theme);
    let mut cache = user_interface::Cache::default();

    let steps = [
        Some(Point::new(1432., 514.)),
        Some(Point::new(1392., 457.)),
        None,
    ];
    for (step, next) in
        steps
            .into_iter()
            .enumerate()
            .skip(if interact { 0 } else { 2 })
    {
        let mut ui = UserInterface::build(
            crate::view::view(state, window),
            size,
            cache,
            &mut renderer,
        );
        if let Some(surface) = state
            .domains
            .ui
            .state
            .library_surfaces
            .surfaces
            .get(&SurfaceId::BrowseAll)
        {
            // Apply the same offset emitted by the reducer to the retained tree.
            ui.operate(
                &renderer,
                &mut scrollable::scroll_to::<()>(
                    surface.scroll_id.clone(),
                    scrollable::AbsoluteOffset {
                        x: Some(0.),
                        y: Some(surface.scroll_y),
                    },
                ),
            );
        }

        let mut rgba = vec![];
        let frames = if next.is_some() || !interact { 3 } else { 1 };
        for frame in 0..frames {
            if frame > 0 || next.is_none() {
                thread::sleep(Duration::from_millis(260));
            }
            let _ = ui.update(
                &[Event::Window(
                    window::Event::RedrawRequested(Instant::now()),
                )],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut vec![],
            );
            ui.draw(
                &mut renderer,
                &theme,
                &iced::advanced::renderer::Style {
                    text_color: style.text_color,
                },
                mouse::Cursor::Unavailable,
            );
            rgba = <iced::Renderer as Headless>::screenshot(
                &mut renderer,
                pixels,
                1.,
                style.background_color,
            );
        }
        if interact && step == 0 && output.ends_with("cursor-title-wide.png") {
            write_png(
                &output.with_file_name("facts-Title-wide.png"),
                &window::Screenshot {
                    rgba: rgba.clone().into(),
                    size: pixels,
                    scale_factor: 1.,
                },
            )
            .unwrap();
        }
        let Some(position) = next else {
            if let Some(expected) = expected {
                let mut labels = Labels::default();
                ui.operate(&renderer, &mut labels);
                assert!(
                    labels.0.iter().any(|line| line.starts_with(expected)),
                    "{:?}",
                    labels.0
                );
                assert!(
                    labels.0.iter().any(|line| line.contains(" GB"))
                        || labels
                            .0
                            .iter()
                            .any(|line| line.starts_with("18.4 Mbps"))
                );
            }
            write_png(
                output,
                &window::Screenshot {
                    rgba: rgba.into(),
                    size: pixels,
                    scale_factor: 1.,
                },
            )
            .unwrap();
            return;
        };
        let mut messages = vec![];
        let _ = ui.update(
            &[
                Event::Mouse(mouse::Event::CursorMoved { position }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(position),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            drop(crate::update::update(state, message));
        }
    }
}
