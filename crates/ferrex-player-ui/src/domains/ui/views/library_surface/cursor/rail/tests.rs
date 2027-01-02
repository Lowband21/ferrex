use super::super::{
    Display, Group, Layout as GridLayout, SurfaceGeometry, SurfaceId, Target,
    ViewMode,
};
use super::*;
use iced::{
    Color,
    keyboard::key::{NativeCode, Physical},
};

fn fixture(groups: &[Group], active: usize) -> Track<'_> {
    let surface = SurfaceId::BrowseAll;
    let order = Order {
        surface,
        request: uuid::Uuid::nil(),
        mode: ViewMode::Posters,
        tenfoot: false,
    };
    let grid = SurfaceGeometry {
        columns: 3,
        row_height: 160.,
        card_width: 98.,
        card_height: 148.,
        gap: 12.,
    };
    let layout =
        GridLayout::new(surface, grid, groups.len() * 11, 0, 480., false);
    Track(View {
        target: Target {
            order,
            layout,
            single: false,
        },
        groups,
        active,
        stop: active,
        field: SortBy::Title,
        selection: None,
        scale: 1.0,
        accent: Color::WHITE,
        paper: None,
        reduced: false,
    })
}

fn groups() -> Vec<Group> {
    "ACFNS"
        .chars()
        .enumerate()
        .map(|(i, c)| Group {
            label: c.to_string(),
            start: i * 11,
            count: 11,
            series: false,
        })
        .collect()
}

fn key(name: Named) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Named(name),
        modified_key: Key::Named(name),
        physical_key: Physical::Unidentified(NativeCode::Unidentified),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    })
}

fn send(
    track: &Track<'_>,
    input: &mut Input,
    event: Event,
    at: Point,
) -> (bool, Option<usize>) {
    let mut messages = vec![];
    let bounds = Rectangle::new(Point::new(20., 90.), Size::new(640., 480.));
    let mut shell = Shell::new(&mut messages);
    track.handle(
        input,
        &event,
        bounds,
        mouse::Cursor::Available(at),
        &mut shell,
        &bounds,
    );
    let captured = shell.is_event_captured();
    let destination = match messages.as_slice() {
        [] => None,
        [
            UiMessage::Library(LibraryUiMessage::Cursor(Message::Choose(
                _,
                stop,
            ))),
        ] => Some(*stop),
        _ => panic!("the edge must only seek, never activate a card"),
    };
    (captured, destination)
}

#[test]
fn drag_owns_one_pointer_and_release_even_outside_the_track() {
    let groups = groups();
    let track = fixture(&groups, 2);
    let mut input = Input::default();
    let start = Point::new(652., 103.);
    let end = Point::new(50., 600.);
    let id = touch::Finger(11);
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Touch(touch::Event::FingerPressed {
                id,
                position: start
            }),
            start
        ),
        (true, Some(0))
    );
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Touch(touch::Event::FingerMoved {
                id: touch::Finger(12),
                position: end
            }),
            end
        ),
        (false, None)
    );
    let movement =
        Event::Touch(touch::Event::FingerMoved { id, position: end });
    assert_eq!(
        send(&track, &mut input, movement.clone(), end),
        (true, Some(4))
    );
    assert_eq!(
        send(&track, &mut input, movement.clone(), end),
        (true, None)
    );
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Touch(touch::Event::FingerLost { id, position: end }),
            end
        ),
        (true, None)
    );
    assert_eq!(send(&track, &mut input, movement, start), (false, None));
}

#[test]
fn passive_panel_does_not_steal_wheel_and_keyboard_can_leave_the_track() {
    let groups = groups();
    let track = fixture(&groups, 2);
    let mut input = Input::default();
    let mouse = Point::new(600., 389.);
    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0., y: -1. },
    });
    assert_eq!(
        send(&track, &mut input, wheel.clone(), mouse),
        (false, None)
    );
    send(
        &track,
        &mut input,
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(650., 330.),
        }),
        Point::new(650., 330.),
    );
    send(
        &track,
        &mut input,
        Event::Mouse(mouse::Event::CursorMoved { position: mouse }),
        mouse,
    );
    assert_eq!(send(&track, &mut input, wheel, mouse), (true, Some(3)));
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            mouse
        ),
        (true, Some(3))
    );
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            mouse
        ),
        (true, None)
    );
    for (name, stop) in [
        (Named::ArrowUp, 1),
        (Named::ArrowDown, 3),
        (Named::Home, 0),
        (Named::End, 4),
    ] {
        assert_eq!(
            send(&track, &mut input, key(name), mouse),
            (true, Some(stop))
        );
    }
    assert_eq!(
        send(&track, &mut input, key(Named::Escape), mouse),
        (true, None)
    );
    assert_eq!(
        send(&track, &mut input, key(Named::Home), mouse),
        (false, None)
    );
}

#[test]
fn a_late_first_frame_uses_the_grid_sweep_clock() {
    let groups = groups();
    let mut track = fixture(&groups, 2);
    let mut input = Input::default();
    let now = Instant::now();
    let start = now - Duration::from_millis(230);
    track.0.selection = Some(super::super::Selection {
        order: track.0.target.order,
        stop: 2,
        entered: start,
        last_motion: start,
        landing: None,
        display: Display::Transient,
    });
    send(
        &track,
        &mut input,
        Event::Window(window::Event::RedrawRequested(now)),
        Point::ORIGIN,
    );
    assert_eq!(input.opened, Some(start));
    track.0.reduced = true;
    send(
        &track,
        &mut input,
        Event::Window(window::Event::RedrawRequested(now)),
        Point::ORIGIN,
    );
    assert!(input.opened.is_none());
}

#[test]
fn desktop_labels_follow_the_grip_and_only_cover_their_own_rows() {
    let groups = groups();
    for field in [SortBy::Title, SortBy::DateAdded, SortBy::Runtime] {
        for (w, h, scale) in
            [(640., 480., 1.), (230., 125., 2.), (480., 398., 1.5)]
        {
            let bounds = Rectangle::new(Point::new(20., 90.), Size::new(w, h));
            for active in 0..groups.len() {
                let mut view = fixture(&groups, active).0;
                view.field = field;
                view.scale = scale;
                let panel = Panel::new(view, bounds, None);
                let row = panel.row(active);
                assert!(
                    panel.body.x >= bounds.x && panel.body.y >= bounds.y - 0.01
                );
                assert!(
                    panel.body.y + panel.body.height <= bounds.y + h + 0.01
                );
                assert!(row.contains(Point::new(row.center_x(), panel.thumb)));
                assert_eq!(
                    panel.destination(panel.thumb, view.last()).stop,
                    active
                );
                assert!(
                    panel.track.contains(Point::new(panel.grip(), panel.thumb))
                );
                for i in panel.first..panel.end {
                    let at = panel.row(i).center();
                    assert_eq!(panel.hit(at), Some(i));
                    assert!(panel.contains(at));
                    if i != active {
                        assert!(panel.row(i).width < row.width);
                        assert!(!panel.contains(Point::new(row.x + 1., at.y)));
                    }
                }
            }
        }
    }
}

#[test]
fn grip_tracks_the_pointer_without_reseeking_within_a_group() {
    let groups = groups();
    let track = fixture(&groups, 2);
    let mut input = Input::default();
    let start = Point::new(650., 330.);
    let moved = Point::new(430., 365.);
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            start
        ),
        (true, Some(2))
    );
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::CursorMoved { position: moved }),
            moved
        ),
        (true, None)
    );
    let bounds = Rectangle::new(Point::new(20., 90.), Size::new(640., 480.));
    let held = Panel::new(track.0, bounds, input.drag);
    assert!((held.thumb - moved.y).abs() < 0.01);
    assert!((held.row(2).center_y() - moved.y).abs() < 0.01);
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            moved
        ),
        (true, None)
    );
    assert!(input.drag.is_none());
    let released = Panel::new(track.0, bounds, input.drag);
    assert!((released.thumb - start.y).abs() < 0.01);
}

#[test]
fn the_whole_open_tab_can_grab_and_keep_its_vertical_offset() {
    let groups = groups();
    let mut track = fixture(&groups, 2);
    track.0.reduced = true;
    let bounds = Rectangle::new(Point::new(20., 90.), Size::new(640., 480.));
    let panel = Panel::new(track.0, bounds, None);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release =
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    for at in [
        Point::new(panel.grip() - 20., panel.thumb - 19.),
        Point::new(panel.row(2).center_x(), panel.thumb + 23.),
    ] {
        let mut input = Input {
            hover: true,
            ..Input::default()
        };
        assert_eq!(
            send(&track, &mut input, press.clone(), at),
            (true, Some(2))
        );
        let held = Panel::new(track.0, bounds, input.drag);
        assert_eq!(
            held.thumb, panel.thumb,
            "pressing off center must not shift the handle"
        );
        let position = Point::new(24., at.y + 30.);
        let moved = Event::Mouse(mouse::Event::CursorMoved { position });
        assert_eq!(send(&track, &mut input, moved, position), (true, None));
        let held = Panel::new(track.0, bounds, input.drag);
        assert!((held.thumb - panel.thumb - 30.).abs() < 0.01);
        // A child may mask the cursor position while the held pointer moves
        // across the grid. Keep using the coordinates on the mouse event.
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        track.handle(
            &mut input,
            &Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(20., 569.),
            }),
            bounds,
            mouse::Cursor::Unavailable,
            &mut shell,
            &bounds,
        );
        assert!(shell.is_event_captured());
        assert_eq!(input.drag.unwrap().stop, 4);
        assert_eq!(
            send(&track, &mut input, release.clone(), position),
            (true, None)
        );
        assert!(!input.pressed && input.drag.is_none());
    }
}

#[test]
fn a_press_at_either_edge_of_the_open_label_still_reaches_both_ends() {
    let groups = groups();
    let mut track = fixture(&groups, 2);
    track.0.reduced = true;
    let bounds = Rectangle::new(Point::new(20., 90.), Size::new(640., 480.));
    let panel = Panel::new(track.0, bounds, None);
    for offset in [-34., 34.] {
        let at = Point::new(panel.row(2).center_x(), panel.thumb + offset);
        let mut input = Input {
            hover: true,
            ..Input::default()
        };
        let press =
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        assert_eq!(send(&track, &mut input, press, at), (true, Some(2)));
        for (y, expected) in [(at.y, 0.5), (91., 0.), (569., 1.), (at.y, 0.5)] {
            let position = Point::new(24., y);
            let moved = Event::Mouse(mouse::Event::CursorMoved { position });
            assert!(send(&track, &mut input, moved, position).0);
            assert!((input.drag.unwrap().fraction - expected).abs() < 0.0001);
        }
    }
}

#[test]
fn collapsed_sides_never_intercept_the_artwork() {
    let groups = groups();
    let track = fixture(&groups, 2);
    let mut input = Input {
        hover: true,
        ..Default::default()
    };
    let outside = Point::new(555., 431.);
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            outside
        ),
        (false, None)
    );
    let neighbor = Point::new(623., 431.);
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            neighbor
        ),
        (true, Some(4))
    );
}

#[test]
fn escape_releases_the_card_under_the_selected_label_until_new_motion() {
    let groups = groups();
    let mut track = fixture(&groups, 2);
    let now = Instant::now();
    track.0.selection = Some(super::super::Selection {
        order: track.0.target.order,
        stop: 2,
        entered: now,
        last_motion: now,
        landing: None,
        display: Display::Transient,
    });
    let mut input = Input {
        focus: true,
        keyboard: true,
        ..Default::default()
    };
    let point = Point::new(599., 330.);
    assert_eq!(
        send(&track, &mut input, key(Named::Escape), point),
        (true, None)
    );
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    assert_eq!(
        send(&track, &mut input, press.clone(), point),
        (false, None)
    );
    track.0.selection.as_mut().unwrap().last_motion += Duration::from_millis(1);
    assert_eq!(send(&track, &mut input, press, point), (true, Some(2)));
}

#[test]
fn crossing_a_gap_from_the_grip_keeps_nearby_labels_reachable() {
    let groups = groups();
    let track = fixture(&groups, 2);
    let mut input = Input::default();
    let grip = Point::new(650., 330.);
    let gap = Point::new(570., 389.);
    let neighbor = Point::new(615., 389.);
    for position in [grip, gap, neighbor] {
        let event = Event::Mouse(mouse::Event::CursorMoved { position });
        assert_eq!(send(&track, &mut input, event, position), (false, None));
    }
    assert_eq!(
        send(
            &track,
            &mut input,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            neighbor
        ),
        (true, Some(3))
    );
}

#[tokio::test]
#[ignore = "needs native WGPU and an isolated application profile"]
async fn native_cursor_wallpaper_ripple_settles_and_respects_reduced_motion() {
    use super::super::Selection;
    use crate::{
        infra::{shader_widgets::wallpaper::Swatch, wallpaper},
        state::State,
    };
    use iced::advanced::renderer::Headless;
    use iced_runtime::{UserInterface, user_interface};
    ferrex_player_kit::typeface::bring();
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    let mut renderer = <Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    wallpaper::paint_now(&mut state);
    let swatch = Swatch {
        wallpaper: state.wallpapers.behind().unwrap(),
        shows: wallpaper::share(&state),
    };
    let initials = groups();
    let mut groups = initials.clone();
    for (group, min) in groups.iter_mut().zip([150, 135, 120, 105, 90]) {
        group.label = format!("{min}–{} min", min + 14);
    }
    let entered = Instant::now();
    let size_at = |scale: f32| {
        Size::new((218. * scale).round() as u32, (300. * scale).round() as u32)
    };
    let mut at_scale = |ms, reduced, paper, title: bool, scale: f32| {
        let mut track = fixture(if title { &initials } else { &groups }, 2);
        let view = &mut track.0;
        view.accent = state.domains.ui.state.size_provider.kit().mark();
        view.paper = paper;
        view.field = if title {
            SortBy::Title
        } else {
            SortBy::Runtime
        };
        view.reduced = reduced;
        view.selection = Some(Selection {
            order: view.target.order,
            stop: 2,
            entered,
            last_motion: entered,
            landing: None,
            display: Display::Transient,
        });
        let mut ui = UserInterface::build(
            iced::Element::<UiMessage>::new(track),
            Size::new(218., 300.),
            user_interface::Cache::default(),
            &mut renderer,
        );
        let _ = ui.update(
            &[Event::Window(window::Event::RedrawRequested(
                entered + Duration::from_millis(ms),
            ))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            &mut renderer,
            &Theme::Dark,
            &renderer::Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        <Renderer as Headless>::screenshot(
            &mut renderer,
            size_at(scale),
            scale,
            Color::from_rgb8(10, 17, 23),
        )
    };
    for scale in [1., 1.25, 1.5, 2.] {
        let size = size_at(scale);
        let pixels = at_scale(408, false, Some(swatch), false, scale);
        if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            image::save_buffer_with_format(
                std::path::PathBuf::from(dir)
                    .join(format!("edge-{}.png", (scale * 100.) as u32)),
                &pixels,
                size.width,
                size.height,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )
            .unwrap();
        }
        // Read the outside edge of the left corners before reaching the fill
        // or the wallpaper. A hard stroke switches straight from background
        // to the same opaque color, even in a high-resolution screenshot.
        let left = (60. * scale) as usize;
        let mut coverage = std::collections::BTreeSet::new();
        for (y, row) in pixels.chunks_exact(size.width as usize * 4).enumerate()
        {
            let distance = (y as f32 / scale - 150.).abs();
            if (18.0..35.0).contains(&distance)
                && let Some(px) =
                    row.chunks_exact(4).take(left).find(|px| px[1] > row[1] + 2)
            {
                coverage.insert(px[1]);
            }
        }
        assert!(
            coverage.len() > 5,
            "hard tab edge at {scale}×: {coverage:?}"
        );
    }
    let size = size_at(2.);
    let mut render =
        |ms, reduced, paper, title| at_scale(ms, reduced, paper, title, 2.);
    let rest = render(720, false, Some(swatch), false);
    if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
        let frames = (0..=720)
            .step_by(24)
            .chain((1090..1250).step_by(24))
            .chain([1250]);
        for (base, title) in [("wave", false), ("initial", true)] {
            for ms in frames.clone() {
                let rgba = render(ms, false, Some(swatch), title);
                image::save_buffer_with_format(
                    std::path::PathBuf::from(&dir)
                        .join(format!("{base}-{ms}.png")),
                    &rgba,
                    size.width,
                    size.height,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )
                .unwrap();
            }
        }
    }
    // A canvas batch rendered over the lettering can still animate.
    // Demand bright glyphs inside the label, away from the outline and grip.
    let letters = rest
        .chunks_exact(4)
        .enumerate()
        .filter(|(i, px)| {
            (110..390).contains(&(i % 436))
                && (250..310).contains(&(i / 436))
                && px[..3].iter().all(|channel| *channel > 210)
        })
        .count();
    assert!(
        letters > 120,
        "missing group label ({letters} bright pixels)"
    );
    // Compare pixels strictly inside the tab. The moving rim, neighbors and
    // grip cannot make this pass if the shader is covered by the canvas.
    let changed = |frame: &[u8]| {
        rest.chunks_exact(4)
            .zip(frame.chunks_exact(4))
            .enumerate()
            .filter(|(i, (a, b))| {
                (110..394).contains(&(i % 436))
                    && (242..354).contains(&(i / 436))
                    && a != b
            })
            .count()
    };
    assert!(changed(&render(360, false, Some(swatch), false)) > 1000);
    assert!(changed(&render(720, false, None, false)) > 1000);
    assert!(rest == render(950, false, Some(swatch), false));
    assert!(rest == render(48, true, Some(swatch), false));
    assert!(rest == render(360, true, Some(swatch), false));
}
