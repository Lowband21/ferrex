//! Compact feedback for an entire desktop view. The caller owns recovery.
use crate::{
    domains::ui::theme::MediaServerTheme, infra::design_tokens::SizeProvider,
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, text},
};

pub(crate) fn status_panel<'a, Message: 'a>(
    sizes: &SizeProvider,
    heading: impl Into<String>,
    explanation: impl Into<String>,
    actions: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut body = column![
        text(heading.into())
            .size(sizes.font.title)
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::with_name("Inter")
            })
            .color(MediaServerTheme::TEXT_PRIMARY)
            .shaping(text::Shaping::Advanced)
            .center(),
        text(explanation.into())
            .size(sizes.font.body)
            .line_height(iced::advanced::text::LineHeight::Relative(1.4))
            .color(MediaServerTheme::TEXT_SECONDARY)
            .shaping(text::Shaping::Advanced)
            .center(),
    ]
    .align_x(Alignment::Center)
    .spacing(sizes.spacing.md)
    .max_width(460. * sizes.scale);
    if let Some(actions) = actions {
        body = body.push(actions);
    }
    container(container(body).padding(sizes.spacing.lg).style(|_| {
        container::Style {
            background: Some(iced::Color::from_rgba8(14, 27, 34, 0.97).into()),
            border: iced::Border::default().rounded(10),
            ..Default::default()
        }
    }))
    .padding(sizes.spacing.md)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}
