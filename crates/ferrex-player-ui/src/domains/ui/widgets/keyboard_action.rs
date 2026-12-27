//! Keyboard focus and activation come from the shared kit. The actions on
//! desktop artwork stay here, because they know this app's messages and menu,
//! and so does the ring of television, which has a color of its own.
use crate::{
    domains::ui::{
        interaction_ui::InteractionMessage, menu::DesktopMenu,
        messages::UiMessage,
    },
    infra::theme::{accent, accent::focus_on_slate},
};
use ferrex_player_kit::keyboard::{ArtworkBinding, Shortcut, artwork_action};
pub(crate) use ferrex_player_kit::keyboard::{
    FocusOutline, NativeAction, Ring, keyboard_action_with_ring,
};
pub use ferrex_player_kit::keyboard::{
    KeyedActionRow, keyboard_action_with_id, keyed_action_row,
};
use iced::{Color, Element, advanced::widget::Id, keyboard};

/// A desktop command on artwork. It is remembered as the one that opened the
/// next screen. The existing button is still the only source of pointer
/// actions. With a menu it also takes the keys of a card's back.
pub(crate) fn media_action<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    message: UiMessage,
    scale: f32,
    id: impl Into<Id>,
    menu: Option<DesktopMenu>,
) -> Element<'a, UiMessage> {
    let ring = Ring::Inside { corner: 0.0 };
    artwork_action(content, message, scale, id, ring, binding(menu))
}

/// A card of the desktop, remembered in the same way. Its caption lies flush
/// with its artwork, so the ring goes around both and follows the corner of
/// the cover.
pub(crate) fn media_card<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    message: UiMessage,
    scale: f32,
    id: impl Into<Id>,
    menu: Option<DesktopMenu>,
    corner: f32,
) -> Element<'a, UiMessage> {
    let ring = Ring::Around { corner };
    artwork_action(content, message, scale, id, ring, binding(menu))
}

fn binding(menu: Option<DesktopMenu>) -> ArtworkBinding<UiMessage> {
    ArtworkBinding {
        remember: |id| InteractionMessage::MediaFocus(id).into(),
        shortcut: menu.map(|menu| {
            Box::new(move |event: &keyboard::Event| menu.command(event))
                as Shortcut<_>
        }),
    }
}

/// An action on television, which draws a frame around what has the focus.
/// The ring lies on that frame.
pub(crate) fn couch_action<'a, Message: Clone + 'a + 'static>(
    content: impl Into<Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<Id>,
) -> Element<'a, Message> {
    couch_cover(content, message, scale, id, 0.0)
}

/// The same on the frame of a cover, which is as round as it says.
pub(crate) fn couch_cover<'a, Message: Clone + 'a + 'static>(
    content: impl Into<Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<Id>,
    corner: f32,
) -> Element<'a, Message> {
    let ring = couch_ring(focus_on_slate(accent()), 0.0, corner);
    keyboard_action_with_ring(content, message, scale, id, ring)
}

/// A filled action on television, with a ring in a color that its fill needs.
pub(crate) fn couch_action_with_ring<'a, Message: Clone + 'a + 'static>(
    content: impl Into<Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<Id>,
    color: Color,
) -> Element<'a, Message> {
    let ring = couch_ring(color, 1.0, 0.0);
    keyboard_action_with_ring(content, message, scale, id, ring)
}

fn couch_ring(color: Color, inset: f32, corner: f32) -> Ring {
    Ring::Outline(FocusOutline {
        color,
        width: 2.0,
        inset,
        corner,
    })
}
