//! Reading-width form surface. Its parent supplies actual available bounds.
use crate::infra::design_tokens::SizeProvider;
use iced::{
    Element, Length, Theme,
    widget::{Container, container},
};

/// A bounded form frame. Supply a scrolling body or a `PinnedPanel` when the
/// form has navigation which must remain visible in a short window.
pub fn form_surface<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    sizes: &SizeProvider,
) -> Container<'a, Message> {
    container(content)
        .width(Length::Fill)
        .max_width(sizes.scale(640.0))
        .padding(sizes.spacing.lg)
        .style(|theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(palette.background.weak.color.into()),
                border: iced::Border {
                    color: palette.background.strong.color,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }
        })
}

/// Keep the thumb beside long form content so fields and their focus rings
/// remain visible even in a short window.
pub(crate) fn form_scrollbar(
    sizes: &SizeProvider,
) -> iced::widget::scrollable::Direction {
    use iced::widget::scrollable::{Direction, Scrollbar};
    Direction::Vertical(
        Scrollbar::default()
            .width(sizes.scale(6.))
            .scroller_width(sizes.scale(6.))
            .spacing(sizes.spacing.sm),
    )
}
