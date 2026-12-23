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
    let body = column![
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
    .width(Length::Fill);
    // Reserve the recovery command before laying out long explanations.
    let body = iced::widget::scrollable(body)
        .direction(super::form_scrollbar(sizes))
        .height(Length::Shrink);
    let panel: Element<'a, Message> = if let Some(actions) = actions {
        super::PinnedPanel::new(body, container(actions).center_x(Length::Fill))
            .spacing(sizes.spacing.md)
            .into()
    } else {
        body.into()
    };
    let radius = sizes.scale(10.);
    let card = container(panel)
        .max_width(sizes.scale(504.))
        .padding(sizes.spacing.lg)
        .style(move |_| container::Style {
            background: Some(iced::Color::from_rgba8(14, 27, 34, 0.97).into()),
            border: iced::Border::default().rounded(radius),
            ..Default::default()
        });
    container(card)
        .padding(sizes.spacing.md)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

/// A recovery command on a desktop status panel or missing card.
pub(crate) fn recovery_action<Message: Clone + 'static>(
    sizes: &SizeProvider,
    label: &'static str,
    message: Message,
    id: impl Into<iced::widget::Id>,
) -> Element<'static, Message> {
    super::text_action(
        sizes,
        label,
        id,
        Some(message),
        super::ControlRole::Secondary,
    )
}
