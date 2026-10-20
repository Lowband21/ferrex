//! Bounded layout only; each caller retains its editor, keyboard, scroll IDs,
//! native focus and scoped messages. Opening keys never remounts the editor.
use iced::{
    Element, Length, Size,
    widget::{column, container},
};

pub fn with_keyboard<'a, Message: 'a>(
    editor: Element<'a, Message>,
    keyboard: Option<Element<'a, Message>>,
    bounds: Size,
    scale: f32,
) -> Element<'a, Message> {
    let open = keyboard.is_some();
    column![
        container(editor).width(Length::Fill).height(Length::Fill),
        container(keyboard.unwrap_or_else(|| column![].into()))
            .width(Length::Fill)
            .max_height(bounds.height * 0.5),
    ]
    .spacing(if open { 8.0 * scale } else { 0.0 })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
