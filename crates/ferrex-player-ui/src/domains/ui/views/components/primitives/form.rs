//! Reading-width form surface. Its parent supplies actual available bounds.
use crate::{domains::ui::theme, infra::design_tokens::SizeProvider};
use iced::{
    Element, Length,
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
        .style(theme::Container::Card.style())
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
