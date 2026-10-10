//! Real native rendering and sibling-action checks for approved J primitives.
use super::*;
use ferrex_player_ui::{
    domains::ui::views::components::primitives::{
        ControlState, action_row, icon_action, material_surface,
    },
    infra::{
        design_tokens::{ScalingContext, SizeProvider},
        shader_widgets::material::{
            AtmosphereMaterial, AtmosphereSource, MaterialStyle,
        },
    },
};
use iced::{
    Color, Element, Event as InputEvent, Length, Point, Rectangle, Renderer,
    advanced::{
        mouse,
        renderer::Headless,
        widget::{Id, Operation},
    },
    widget::{Space, column, container, row, scrollable, text},
};
use iced_test::{
    core::{clipboard, renderer},
    runtime::{UserInterface, user_interface},
};
use lucide_icons::Icon;

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Open(usize),
    Delete(usize),
    History,
}
fn scene(
    source: Option<AtmosphereSource>,
    bounds: Size,
    scale: f32,
) -> Element<'static, Action> {
    let sizes =
        SizeProvider::new(ScalingContext::default().with_user_scale(scale));
    let material = |style| AtmosphereMaterial {
        source: source.clone(),
        scene: Rectangle::with_size(bounds),
        style,
    };
    let mut entries = column![].spacing(12.0 * scale);
    for (i, (title, meta, icon)) in [
        (
            "Strange worlds, a little wonder, less menace",
            "Discover · Today",
            Icon::Sparkles,
        ),
        ("Wes Anderson", "Search · Today", Icon::Search),
        (
            "A quieter kind of science fiction",
            "Discover · Yesterday",
            Icon::Sparkles,
        ),
        ("The Fall", "Search · Yesterday", Icon::Search),
        (
            "Movies directed by Wes Anderson",
            "Discover · Monday",
            Icon::Sparkles,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let delete = icon_action(
            Icon::X,
            format!("Delete {title} from history"),
            format!("delete-{i}"),
            Some(Action::Delete(i)),
            ControlState::default(),
            &sizes,
        );
        let entry = action_row(
            title,
            Some(meta.into()),
            icon,
            format!("open-{i}"),
            Some(Action::Open(i)),
            Some(delete),
            ControlState::default(),
            &sizes,
        );
        entries = entries.push(material_surface(
            entry,
            material(MaterialStyle::history(scale)),
        ));
    }
    entries = entries.push(material_surface(
        action_row(
            "View history",
            None,
            Icon::History,
            "history",
            Some(Action::History),
            None,
            ControlState::default(),
            &sizes,
        ),
        material(MaterialStyle::history(scale)),
    ));
    let history = container(
        column![
            text("Recent explorations").size(23.0 * scale),
            Space::new().height(24.0 * scale),
            entries
        ]
        .spacing(0),
    )
    .width(520.0 * scale);
    let body = scrollable(
        container(history)
            .padding(
                iced::Padding::ZERO
                    .top(72.0 * scale)
                    .left(24.0 * scale)
                    .right(24.0 * scale)
                    .bottom(24.0 * scale),
            )
            .center_x(Length::Fill),
    )
    .height(Length::Fill)
    .id("history-scroll");
    let nav = container(
        row![
            text("FERREX").size(23.0 * scale),
            Space::new().width(70.0 * scale),
            text("Library"),
            Space::new().width(30.0 * scale),
            text("Collections"),
            Space::new().width(30.0 * scale),
            text("Channels")
        ]
        .align_y(iced::Alignment::Center),
    )
    .height(64.0 * scale)
    .padding([18.0 * scale, 28.0 * scale])
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(Color::from_rgb8(16, 33, 41).into()),
        ..Default::default()
    });
    let search = material_surface(
        container(
            row![
                ferrex_player_ui::common::ui_utils::icon_text_with_size(
                    Icon::Search,
                    23.0 * scale
                ),
                text("Titles, people, or an idea…").size(20.0 * scale)
            ]
            .spacing(20.0 * scale)
            .align_y(iced::Alignment::Center),
        )
        .padding([20.0 * scale, 46.0 * scale])
        .height(74.0 * scale)
        .width(Length::Fill),
        material(MaterialStyle::search(scale)),
    );
    material_surface(
        column![nav, search, body].height(Length::Fill),
        material(MaterialStyle::atmosphere()),
    )
}
#[derive(Default)]
struct Bounds(std::collections::HashMap<String, Rectangle>);
impl Operation for Bounds {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(id) = id {
            for name in ["open-0", "delete-0", "history"] {
                if id == &Id::new(name) {
                    self.0.insert(name.into(), bounds);
                }
            }
        }
    }
}
fn click(
    ui: &mut UserInterface<'_, Action, Theme, Renderer>,
    renderer: &mut Renderer,
    at: Point,
) -> Vec<Action> {
    let mut messages = vec![];
    ui.update(
        &iced_test::simulator::click().collect::<Vec<_>>(),
        mouse::Cursor::Available(at),
        renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    messages
}
#[test]
#[ignore = "native WGPU material capture and pointer isolation"]
fn native_discovery_material_and_actions() {
    let out = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("isolated evidence directory"),
    );
    fs::create_dir_all(&out).unwrap();
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let source = AtmosphereSource::from_encoded(include_bytes!(
        "../../../../design/assets/atmosphere-001/teal.png"
    ))
    .unwrap();
    let mut renderer = executor::block_on(<Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    ))
    .expect("native renderer");
    for (name, size, scale, density, art) in [
        ("approved-j", Size::new(1440.0, 1080.0), 1.0, 1.0, true),
        ("short-large", Size::new(740.0, 540.0), 1.5, 1.0, true),
        ("density-2", Size::new(1440.0, 1080.0), 1.0, 2.0, true),
        (
            "opaque-fallback",
            Size::new(1440.0, 1080.0),
            1.0,
            1.0,
            false,
        ),
    ] {
        let mut ui = UserInterface::build(
            scene(art.then(|| source.clone()), size, scale),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut bounds = Bounds::default();
        ui.operate(&renderer, &mut bounds);
        let open = bounds.0["open-0"];
        let delete = bounds.0["delete-0"];
        assert!(
            open.x + open.width <= delete.x + 0.1,
            "overlapping sibling actions"
        );
        assert_eq!(
            click(&mut ui, &mut renderer, delete.center()),
            [Action::Delete(0)]
        );
        assert_eq!(
            click(&mut ui, &mut renderer, open.center()),
            [Action::Open(0)]
        );
        let physical = Size::new(
            (size.width * density) as u32,
            (size.height * density) as u32,
        );
        let rgba = pixels(&mut ui, &mut renderer, size, density);
        write_png(
            &out.join(format!("{name}.png")),
            &window::Screenshot::new(rgba, physical, density),
        )
        .unwrap();
    }
    // A transparent, unblurred surface must be invisible over the same source,
    // even after Iced translates it while scrolling. This catches local UVs and
    // incorrect use of pre-transform layout bounds, not just a padding value.
    let size = Size::new(640.0, 480.0);
    let material = AtmosphereMaterial {
        source: Some(source),
        scene: Rectangle::with_size(size),
        style: MaterialStyle::atmosphere(),
    };
    let mut baseline = UserInterface::build(
        material_surface(
            Space::new().width(Length::Fill).height(Length::Fill),
            material.clone(),
        ),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    let reference = pixels(&mut baseline, &mut renderer, size, 1.0);
    let content = scrollable(column![
        Space::new().height(200),
        material_surface(
            Space::new().width(Length::Fill).height(200),
            material.clone()
        ),
        Space::new().height(500)
    ])
    .id("alignment-scroll");
    let mut ui = UserInterface::build(
        material_surface(content, material),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    ui.operate(
        &renderer,
        &mut iced::advanced::widget::operation::scrollable::snap_to(
            Id::new("alignment-scroll"),
            iced::widget::scrollable::RelativeOffset {
                x: Some(0.0),
                y: Some(0.3),
            },
        ),
    );
    let actual = pixels(&mut ui, &mut renderer, size, 1.0);
    for y in (96..256).step_by(8) {
        for x in (80..560).step_by(8) {
            let offset = (y * 640 + x) * 4;
            for c in 0..3 {
                assert!(
                    reference[offset + c].abs_diff(actual[offset + c]) <= 2,
                    "material crop shifted at {x},{y}: {:?} vs {:?}",
                    &reference[offset..offset + 3],
                    &actual[offset..offset + 3]
                );
            }
        }
    }
    write_png(
        &out.join("scroll-alignment.png"),
        &window::Screenshot::new(actual, Size::new(640, 480), 1.0),
    )
    .unwrap();
}

fn pixels(
    ui: &mut UserInterface<'_, Action, Theme, Renderer>,
    renderer: &mut Renderer,
    size: Size,
    density: f32,
) -> Vec<u8> {
    let physical = Size::new(
        (size.width * density) as u32,
        (size.height * density) as u32,
    );
    let mut rgba = vec![];
    for _ in 0..3 {
        ui.update(
            &[InputEvent::Window(window::Event::RedrawRequested(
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
                text_color: Color::from_rgb8(242, 242, 235),
            },
            mouse::Cursor::Unavailable,
        );
        rgba = <Renderer as Headless>::screenshot(
            renderer,
            physical,
            density,
            Color::BLACK,
        );
    }
    rgba
}
