//! Local channel identity when no artwork has been chosen. Keep the same
//! title-based colour assignment as Android and iOS, including non-ASCII titles.
use ferrex_player_kit::Kit;
use iced::{
    Color, Element, Length, Point, Size, Theme,
    border::{self, Radius},
    font::Weight,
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
        // Only straight edges cut a canvas. At this height the rings leave
        // the round corners beside them free, on a wide cover and on a
        // portrait.
        let origin = Point::new(bounds.width * 1.04, bounds.height * 0.71);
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

/// It stands for the cover of a channel, with the corners of one.
pub(crate) fn mark<'a, M: 'a>(
    title: &str,
    size: Size,
    corners: impl Into<Radius>,
) -> Element<'a, M> {
    let Size { width, height } = size;
    let corners = corners.into();
    let ink = tint(title);
    let edge = width.min(height);
    let base = Color::from_rgb8(17, 33, 42);
    let end = Color::from_rgb(
        base.r + ink.r * 0.23,
        base.g + ink.g * 0.23,
        base.b + ink.b * 0.23,
    );
    let initials = container(
        text(initials(title))
            .size(edge * 0.32)
            .color(ink)
            .font(Kit::font(Weight::Semibold)),
    )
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
        border: border::rounded(corners),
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

/// Match the first choices on phone and TV. A single control covers both
/// the heading and explanation, with one focus target per offered choice.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Starter {
    Builder,
    Personal,
    Lineup,
    Collection,
    Reruns,
    Following,
}
impl Starter {
    pub(crate) fn view<'a, M: Clone + 'static>(
        self,
        c: super::authoring::personal::PresentationContext<'a>,
        title: &'static str,
        explanation: &'static str,
        message: Option<M>,
        id: iced::widget::Id,
    ) -> Element<'a, M> {
        use crate::common::ui_utils::{Icon, icon_text_with_size};
        use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
        use iced::{
            Alignment, Border,
            widget::{button, column, row},
        };
        let enabled = message.is_some();
        let remote = c.root.interface_mode.is_tenfoot();
        let scale = if remote { 1.5 } else { 1. };
        let p = c.palette;
        let (glyph, ink) = match self {
            Self::Builder => (Icon::Sparkles, p.accent),
            Self::Personal => (Icon::Repeat, Color::from_rgb8(114, 221, 204)),
            Self::Reruns => (Icon::Star, Color::from_rgb8(243, 181, 137)),
            Self::Following => (Icon::Tv, Color::from_rgb8(195, 220, 145)),
            Self::Lineup => (Icon::ListVideo, Color::from_rgb8(168, 186, 255)),
            Self::Collection => (Icon::Layers, Color::from_rgb8(203, 180, 255)),
        };
        let ink = if enabled { ink } else { p.muted };
        let header = row![
            icon_text_with_size(glyph, c.scale(21. * scale)).color(ink),
            c.label(title, 17. * scale)
                .font(Kit::font(Weight::Semibold))
                .width(Length::Fill),
            icon_text_with_size(Icon::ChevronRight, c.scale(17. * scale))
                .color(ink)
        ]
        .align_y(Alignment::Center)
        .spacing(c.scale(10. * scale));
        let body = column![header, c.muted(explanation, 14. * scale)]
            .width(Length::Fill)
            .spacing(c.scale(7. * scale));
        let action = button(body)
            .padding(c.scale(14. * scale))
            .width(Length::Fill)
            .on_press_maybe(message.clone())
            .style(move |_, status| {
                let hovered = matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
                button::Style {
                    background: Some(
                        if hovered { p.raised } else { p.panel }.into(),
                    ),
                    text_color: p.ink,
                    border: Border {
                        color: if hovered { ink } else { p.line },
                        width: 1.,
                        ..Default::default()
                    },
                    ..Default::default()
                }
            });
        let action = container(action).id(id.clone()).width(Length::Fill);
        if let Some(message) = message {
            keyboard_action_with_id(action, message, c.scale(1.), id)
        } else {
            action.into()
        }
    }
}
