//! Local channel identity when no artwork has been chosen. Keep the same
//! title-based colour assignment as Android and iOS, including non-ASCII titles.
use iced::{
    Color, Element, Font, Length, Point, Theme,
    widget::{canvas, container, stack, text},
};

#[derive(Debug, Clone, Copy)]
struct Signal(Color);
impl<M> canvas::Program<M> for Signal {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let edge = bounds.width.min(bounds.height);
        let origin = Point::new(bounds.width * 1.04, bounds.height * 0.8);
        for i in 0..6 {
            let ring =
                canvas::Path::circle(origin, edge * (0.19 + 0.14 * i as f32));
            frame.stroke(
                &ring,
                canvas::Stroke::default()
                    .with_color(self.0.scale_alpha(0.78 - 0.12 * i as f32))
                    .with_width(edge * 0.052),
            );
        }
        vec![frame.into_geometry()]
    }
}

fn tint(title: &str) -> Color {
    match title.encode_utf16().fold(0_u32, |hash, c| {
        hash.wrapping_mul(31).wrapping_add(u32::from(c))
    }) & 3
    {
        0 => Color::from_rgb8(82, 207, 191),
        1 => Color::from_rgb8(143, 176, 227),
        2 => Color::from_rgb8(163, 156, 222),
        _ => Color::from_rgb8(176, 204, 135),
    }
}

fn initials(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .take(2)
        .collect()
}

pub(crate) fn mark<'a, M: 'a>(
    title: &str,
    width: f32,
    height: f32,
) -> Element<'a, M> {
    let ink = tint(title);
    let edge = width.min(height);
    let base = Color::from_rgb8(17, 33, 42);
    let end = Color::from_rgb(
        base.r + ink.r * 0.23,
        base.g + ink.g * 0.23,
        base.b + ink.b * 0.23,
    );
    let initials =
        container(text(initials(title)).size(edge * 0.32).color(ink).font(
            Font {
                weight: iced::font::Weight::Bold,
                ..Font::DEFAULT
            },
        ))
        .padding(iced::Padding::ZERO.left(edge * 0.16))
        .width(Length::Fill)
        .center_y(Length::Fill);
    container(stack![
        canvas(Signal(ink)).width(width).height(height),
        initials
    ])
    .width(width)
    .height(height)
    .clip(true)
    .style(move |_| container::Style {
        border: iced::border::rounded(edge * 0.1),
        background: Some(
            iced::gradient::Linear::new(iced::Radians::PI * 0.72)
                .add_stop(0.0, base)
                .add_stop(1.0, end)
                .into(),
        ),
        ..Default::default()
    })
    .into()
}
