//! What the device picker and the guest pages share: on the desktop the kit's
//! parts, and on the television its own scale and contrast.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        shell_ui::remote_scope,
        theme::MediaServerTheme as Palette,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::keyboard_action::{
            FocusOutline, Ring, keyboard_action_with_ring,
        },
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
    state::State,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action as kit_action,
    action::Action,
    arrange::Ends,
    ends, icon, keyed, label,
    paint::{Paint, Side},
    panel, prose,
    row::Ruled,
    ruled, space, surface, tone, word,
};
use iced::{
    Alignment, Color, Element, Font, Length,
    advanced::text::IntoFragment,
    widget::{Column, Id, Row, opaque, stack},
};
use std::borrow::Cow;

/// An action as the desktop has it.
pub(super) fn step<'a>(
    kit: &Kit,
    glyph: Option<Icon>,
    words: impl Into<String>,
    role: ControlRole,
    message: DomainMessage,
    id: impl Into<Id>,
) -> Action<'a, DomainMessage> {
    let step = kit_action(kit, words.into()).id(id).on_press(message);
    let step = match glyph {
        Some(glyph) => step.icon(glyph),
        None => step,
    };
    match role {
        ControlRole::Primary => step.lead(),
        ControlRole::Secondary => step,
        ControlRole::Quiet => step.quiet(),
    }
}

/// One row of a panel on the desktop.
pub(super) fn line<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, DomainMessage>>,
) -> Ruled<'a, DomainMessage> {
    ruled(kit, content).padding(kit.pad(10.0, space::EDGE))
}

/// A name and what there is to say about it, with a control at the end.
pub(super) fn fact<'a>(
    kit: &Kit,
    name: impl IntoFragment<'a>,
    words: impl IntoFragment<'a>,
    control: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    let words = Column::new()
        .push(label(kit, name).strong().fill())
        .push(prose(kit, words, Type::Small, Ink::Dim))
        .width(Length::Fill);
    line(kit, apart(kit, words, control)).into()
}

/// Two things at the ends of a row. The second one goes below the first where
/// it would crowd it.
pub(super) fn apart<'a>(
    kit: &Kit,
    lead: impl Into<Element<'a, DomainMessage>>,
    trail: impl Into<Element<'a, DomainMessage>>,
) -> Ends<'a, DomainMessage> {
    ends(lead, trail)
        .gap(kit.px(space::GAP))
        .keep(kit.px(190.0))
        .wraps()
}

/// The part of a panel on the desktop that everything below it is about. It
/// comes first.
pub(super) fn stage<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    panel(content)
        .width(Length::Fill)
        .padding(kit.px(space::EDGE))
        .into()
}

/// What the rows below it have in common, with a remark at the right.
pub(super) fn group<'a>(
    kit: &Kit,
    name: &'static str,
    remark: Option<String>,
) -> Element<'a, DomainMessage> {
    let name = label(kit, name).size(Type::Small).ink(Ink::Dim).strong();
    let remark = remark.map(|remark| {
        label(kit, remark)
            .size(Type::Small)
            .ink(Ink::Dim)
            .right()
            .fill()
    });
    let words = Row::new()
        .push(name)
        .push(remark)
        .spacing(kit.px(space::WIDE))
        .align_y(Alignment::Center);
    surface(Paint::fill(tone::TRACK), words)
        .width(Length::Fill)
        .height(kit.px(32.0))
        .padding(kit.pad(0.0, space::EDGE))
        .align_y(Alignment::Center)
        .edge(Side::Top, tone::SEAM_STRONG)
        .into()
}

/// Words with a sign before them, on the desktop.
pub(super) fn remark<'a>(
    kit: &Kit,
    glyph: Icon,
    words: impl Into<String>,
) -> Element<'a, DomainMessage> {
    let words = prose(kit, words.into(), Type::Small, Ink::Soft);
    Row::new()
        .push(icon(kit, glyph).ink(Ink::Live))
        .push(words.width(Length::Fill))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .into()
}

/// Puts a panel of the desktop over what is there, and moves the keyboard
/// inside it.
///
/// A panel with another name starts at its top, however far the one before was
/// scrolled. A question keeps the name of the panel that it is about, so that
/// the panel is where it was after the answer.
pub(super) fn over<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
    name: &'static str,
    panel: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    let panel = opaque(keyed(name, panel));
    let panel = remote_scope::controller_scope(state, panel);
    stack![content, panel].into()
}

pub(super) fn panel_sizes(state: &State) -> Cow<'_, SizeProvider> {
    // The couch shell is authored at 720p. Preserve its legible minimum
    // at low resolutions and the user's larger type on bigger displays.
    let base = &state.domains.ui.state.size_provider;
    if !state.interface_mode.is_tenfoot() {
        return Cow::Borrowed(base);
    }
    let scale = (state.window_size.height / 720.)
        .min(state.window_size.width / 1280.)
        .clamp(1., base.scale.max(1.));
    let mut fitted = SizeProvider::new(base.context.with_override(scale));
    if let Some(design) = &base.design {
        fitted = fitted.with_design(design.clone());
    }
    Cow::Owned(fitted)
}

pub(super) fn semibold() -> Font {
    Font {
        weight: iced::font::Weight::Semibold,
        ..Font::with_name("Inter")
    }
}

pub(super) fn tint(base: Color, overlay: Color, amount: f32) -> Color {
    Color::from_rgb(
        base.r + (overlay.r - base.r) * amount,
        base.g + (overlay.g - base.g) * amount,
        base.b + (overlay.b - base.b) * amount,
    )
}

pub(super) fn card_color(
    colors: SurfaceTokens,
    focus: Color,
    active: bool,
) -> Color {
    let plane = colors.surface(Palette::BACKGROUND_DARK);
    if active {
        tint(plane, focus, 0.12)
    } else {
        tint(plane, colors.primary(Palette::TEXT_PRIMARY), 0.035)
    }
}

/// Keep the play action visually distinct from a selected tab or TV focus.
pub(super) fn control<'a>(
    button: iced::widget::Button<'a, DomainMessage>,
    role: ControlRole,
    sizes: &SizeProvider,
    focus: Color,
) -> (iced::widget::Button<'a, DomainMessage>, Color) {
    let ring = if matches!(role, ControlRole::Primary) {
        word::ON_LEAD
    } else {
        focus
    };
    let style =
        ControlStyle::couch(sizes).button(role, ControlState::default());
    (button.style(style), ring)
}

pub(super) fn action<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    message: DomainMessage,
    id: impl Into<iced::widget::Id>,
    sizes: &SizeProvider,
    color: Color,
) -> Element<'a, DomainMessage> {
    let ring = Ring::Outline(FocusOutline {
        color,
        width: 3.5,
        inset: 1.,
        corner: 0.,
    });
    keyboard_action_with_ring(content, message, sizes.scale, id, ring)
}

#[cfg(test)]
mod tests {
    use super::super::{Message, controller, party::Input, update};
    use crate::{
        common::messages::DomainMessage,
        domains::ui::windows::WindowKind,
        state::State,
        testing::{connection, tour::Tour},
    };
    use ferrex_remote_core::party::PARTY_VERSION;
    use iced::{Element, Length, widget::Space};
    use serde_json::{Value, json};
    use std::time::Instant;
    use uuid::Uuid;

    /// Something plays on a television, and two more devices are there.
    fn connected() -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        connection::sign_in(&mut state);
        let main = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, main);
        let frames = include_str!("../../../../fixtures/remote/server-v1.json");
        let mut frames: Vec<Value> = serde_json::from_str(frames).unwrap();
        frames.truncate(2);
        frames[0]["Welcome"]["party_version"] = json!(PARTY_VERSION);
        let devices = &mut frames[1]["Roster"]["devices"];
        let devices = devices.as_array_mut().unwrap();
        for (at, name) in [(3, "Kitchen"), (4, "Bedroom")] {
            let mut device = devices[0].clone();
            device["key"]["client_device_id"] = json!(Uuid::from_u128(at));
            device["display_name"] = json!(name);
            device["state"]["session"] = Value::Null;
            devices.push(device);
        }
        drop(update(&mut state, Message::Connected));
        for frame in frames {
            let frame = serde_json::from_value(frame).unwrap();
            let received = Instant::now();
            drop(update(&mut state, Message::Wire { frame, received }));
        }
        state
    }

    /// The panel, without the page that it lies on.
    fn panel(state: &State) -> Element<'_, DomainMessage> {
        let main = state.windows.get(WindowKind::Main).unwrap();
        // The panel gets the room of what lies below it.
        let page = Space::new().width(Length::Fill).height(Length::Fill);
        controller::wrap(state, page.into(), main)
    }

    #[tokio::test]
    async fn devices_and_parties_can_be_used_with_the_keyboard_alone() {
        let mut state = connected();
        let mut tour = Tour::new();
        drop(update(&mut state, Message::OpenController));
        tour.visit_only(&mut state, "Kitchen", panel);
        let party = Message::Party(Box::new(Input::Open));
        drop(update(&mut state, party));
        tour.visit_only(&mut state, "Join with a code", panel);
        tour.end();
    }
}
