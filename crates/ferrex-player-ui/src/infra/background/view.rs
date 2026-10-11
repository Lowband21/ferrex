//! Shared center-cover static layer; navigation and resizing never change recipe.
use super::Pair;
use iced::{ContentFit, Element, Length, widget::image};
pub fn layer<'a, Message: 'a>(
    pair: &Pair,
    reduced: bool,
) -> Element<'a, Message> {
    image(if reduced {
        pair.reduced.clone()
    } else {
        pair.normal.clone()
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .content_fit(ContentFit::Cover)
    .into()
}
