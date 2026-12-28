//! What the steps of signing in share: a square panel in the middle of the
//! window, and beside it who or what it is about.

use crate::{
    common::{
        focus::{FocusMessage, ids},
        input_focus::{Action as Focus, Placement},
        messages::DomainMessage,
    },
    domains::{
        auth::{messages::AuthMessage, server_recovery::message},
        ui::windows::WindowKind,
    },
    state::State,
};
use ferrex_player_auth::messages::ServerRecoveryMessage;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    alone,
    dialog::{ASIDE, Dialog},
    field, icon, label,
    paint::{Paint, Side},
    space, surface, tone,
};
use iced::{
    Alignment, Element, Length,
    advanced::text::IntoFragment,
    font::Weight,
    widget::{Column, Id},
};

/// The part of the panel that scrolls.
pub(super) const BODY_ID: &str = "auth-form-body";
/// The least height of the panel in units. Its actions stay in one place from
/// step to step.
const TALL: f32 = 440.0;

/// The kit in the text size of this device.
pub(super) fn kit(state: &State) -> Kit {
    state.domains.ui.state.size_provider.kit()
}

/// The message for something that happens in a step.
pub(super) fn auth(message: AuthMessage) -> DomainMessage {
    DomainMessage::Auth(message)
}

/// Enter leads to the next input.
pub(super) fn onwards(next: Id) -> DomainMessage {
    DomainMessage::Focus(FocusMessage::Request {
        window: WindowKind::Main,
        action: Focus::Focus {
            target: next,
            placement: Placement::Preserve,
        },
    })
}

/// The panel of one step, with something beside it where there is room.
pub(super) fn panel<'a>(
    kit: &Kit,
    title: impl IntoFragment<'a>,
    aside: Element<'a, DomainMessage>,
) -> Dialog<'a, DomainMessage> {
    alone(kit, title)
        .aside(aside)
        .at_least(TALL)
        .scrolls(BODY_ID)
}

/// The way to another server. The television has its own beside the panel.
pub(super) fn elsewhere<'a>(
    state: &State,
    kit: &Kit,
    busy: bool,
) -> Option<Action<'a, DomainMessage>> {
    if state.interface_mode.is_tenfoot() {
        return None;
    }
    let open = message(ServerRecoveryMessage::Open {
        epoch: state.connection.epoch(),
    });
    let change = action(kit, "Change server")
        .quiet()
        .id(ids::auth_server_change())
        .on_press_maybe((!busy).then_some(open));
    Some(change)
}

/// Removes saved people and keys from this device.
pub(super) fn forget<'a>(kit: &Kit) -> Action<'a, DomainMessage> {
    action(kit, "Forget saved sign-ins")
        .explained("Everybody needs the password again on this device.")
        .id("auth-forget")
        .on_press(auth(AuthMessage::ResetLocalAuthState))
}

/// The input for the name under which the device appears among the others.
pub(super) fn device<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, DomainMessage> {
    let name = field::text(kit, state.remote.proposed_name())
        .id("auth-device-name")
        .on_input(|name| {
            DomainMessage::Remote(crate::remote::Message::ProposedName(name))
        });
    field::named(kit, "Name of this device", name)
}

/// The mark of the app and its name, in the middle of what stands aside.
pub(super) fn brand<'a>(kit: &Kit) -> Element<'a, DomainMessage> {
    let content = Column::new()
        .push(mark(kit, 72.0))
        .push(label(kit, "Ferrex").size(Type::Statement).strong())
        .spacing(kit.px(space::EDGE))
        .align_x(Alignment::Center);
    surface(Paint::none(), content).fill().center().into()
}

/// The mark of the app: a screen that is ready to play.
pub(super) fn mark<'a>(kit: &Kit, side: f32) -> Element<'a, DomainMessage> {
    let sign = icon(kit, Icon::Play).size(side * 0.44).ink(Ink::Text);
    let screen = surface(Paint::fill(tone::canvas()), sign).fill().center();
    surface(Paint::fill(kit.mark()), screen)
        .width(kit.px(side))
        .height(kit.px(side))
        .padding(kit.px(side * 0.06))
        .into()
}

/// The person that a step is about: a square with the first letter of the
/// name, and the name below it.
pub(super) fn person<'a>(
    kit: &Kit,
    name: &'a str,
    user_name: &'a str,
) -> Element<'a, DomainMessage> {
    let shown = shown_name(name, user_name);
    let words = Column::new()
        .push(label(kit, shown).size(Type::Title).strong().fill())
        .push(label(kit, user_name).size(Type::Small).ink(Ink::Dim).fill())
        .spacing(kit.px(space::TINY));
    Column::new()
        .push(portrait(kit, shown, ASIDE))
        .push(surface(Paint::none(), words).padding(kit.px(space::EDGE)))
        .into()
}

/// The first letter of a name in a block of its own. It stands in for a
/// picture, so it is as large as one.
pub(super) fn portrait<'a>(
    kit: &Kit,
    name: &str,
    height: f32,
) -> Element<'a, DomainMessage> {
    let letter = name.trim().chars().next().unwrap_or('?');
    let letter: String = letter.to_uppercase().collect();
    let letter = iced::widget::text(letter)
        .size(kit.px(height * 0.42))
        .font(Kit::font(Weight::Semibold))
        .shaping(iced::advanced::text::Shaping::Advanced)
        .color(kit.ink(Ink::Text));
    surface(Paint::fill(tone::pressed()), letter)
        .width(Length::Fill)
        .height(kit.px(height))
        .center()
        .edge(Side::Bottom, tone::seam_strong())
        .into()
}

/// The name that others see, or the one to sign in with if there is none.
pub(super) fn shown_name<'a>(name: &'a str, user_name: &'a str) -> &'a str {
    if name.trim().is_empty() {
        user_name
    } else {
        name
    }
}
