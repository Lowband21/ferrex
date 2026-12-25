//! Keyboard focus and activation come from the shared kit. The actions on
//! desktop artwork stay here, because they know this app's messages and menu.
use crate::domains::ui::{
    interaction_ui::InteractionMessage, menu::DesktopMenu, messages::UiMessage,
};
use ferrex_player_kit::keyboard::{ArtworkBinding, Shortcut, artwork_action};
pub(crate) use ferrex_player_kit::keyboard::{
    FocusOutline, NativeAction, outlined_action,
};
pub use ferrex_player_kit::keyboard::{
    KeyedActionRow, keyboard_action, keyboard_action_with_id,
    keyboard_action_with_id_and_focus_ring, keyed_action_row,
};
use iced::{Color, Element, advanced::widget::Id, keyboard};

/// Remember which desktop media command opened the next screen. The
/// existing button or poster is still the only source of pointer actions.
pub(crate) fn media_action<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    message: UiMessage,
    scale: f32,
    id: impl Into<Id>,
    ring: Option<Color>,
) -> Element<'a, UiMessage> {
    media_action_with_menu(content, message, scale, id, ring, None)
}

pub(crate) fn media_action_with_menu<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    message: UiMessage,
    scale: f32,
    id: impl Into<Id>,
    ring: Option<Color>,
    menu: Option<DesktopMenu>,
) -> Element<'a, UiMessage> {
    let binding = ArtworkBinding {
        remember: |id| InteractionMessage::MediaFocus(id).into(),
        shortcut: menu.map(|menu| {
            Box::new(move |event: &keyboard::Event| menu.command(event))
                as Shortcut<_>
        }),
    };
    artwork_action(content, message, scale, id, ring, binding)
}
