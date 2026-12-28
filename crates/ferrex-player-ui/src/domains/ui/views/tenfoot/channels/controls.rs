use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::{
            ChannelsMessage,
            authoring::personal::{self, Message, PresentationContext},
        },
        views::components::primitives::{
            COUCH_LIST, ControlRole, ControlState, ControlStyle, couch_choice,
            couch_entry, couch_helper,
        },
        widgets::keyboard_action::couch_action_with_ring,
    },
};
use ferrex_player_kit::Icon;
use iced::{
    Border, Element, Length, Padding,
    widget::{Container, Id, button, container, scrollable},
};

/// A page that scrolls, with this much room around what it shows. The bar lies
/// in the room at the right and not on the edge of the rows.
pub(in crate::domains::ui) fn scrolled<'a>(
    id: impl Into<Id>,
    room: f32,
    content: impl Into<Element<'a, DomainMessage>>,
) -> Container<'a, DomainMessage> {
    let content = container(content).padding(Padding::ZERO.right(room));
    container(scrollable(content).id(id))
        .padding(Padding::from(room).right(0.0))
        .width(Length::Fill)
        .height(Length::Fill)
}

pub(super) fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(ChannelsMessage::Personal(message).into())
}

pub(super) fn action<'a>(
    c: PresentationContext<'a>,
    label: impl Into<String>,
    action: Message,
    enabled: bool,
    selected: bool,
) -> Element<'a, DomainMessage> {
    let id = personal::action_id(&action);
    domain_action(c, id, label, enabled.then(|| message(action)), selected)
}

pub(in crate::domains::ui) fn domain_action<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    label: impl Into<String>,
    action: Option<DomainMessage>,
    selected: bool,
) -> Element<'a, DomainMessage> {
    retained_domain_action(c, id, label, action, selected, false)
}

/// One of several views or lists, of which one is shown. Only that one has a
/// ground.
pub(super) fn tab<'a>(
    c: PresentationContext<'a>,
    label: impl Into<String>,
    action: Message,
    shown: bool,
) -> Element<'a, DomainMessage> {
    let id = personal::action_id(&action);
    let action = message(action);
    let sizes = &c.root.domains.ui.state.size_provider;
    let look = ControlState {
        selected: shown,
        ..Default::default()
    };
    let control = button(c.label(label.into(), 24.0))
        .on_press(action.clone())
        .padding([c.scale(12.0), c.scale(18.0)])
        .style(ControlStyle::couch(sizes).button(ControlRole::Quiet, look));
    let control = couch_choice(control, shown, sizes.scale);
    reached(c, id, control, Some(action), Length::Shrink)
}

/// One entry of a list, over what else there is to know about it. Only the
/// current one has a ground.
pub(super) fn entry<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    title: String,
    detail: String,
    action: Option<DomainMessage>,
    current: bool,
) -> Element<'a, DomainMessage> {
    let sizes = &c.root.domains.ui.state.size_provider;
    let control = couch_entry(sizes, title, detail, action.clone(), current);
    let entry = reached(c, id, control, action, Length::Fill);
    container(entry).max_width(c.scale(COUCH_LIST)).into()
}

/// A command that only helps beside what the page shows, or stands in every
/// row of a list.
pub(super) fn helper<'a>(
    c: PresentationContext<'a>,
    sign: Icon,
    label: impl Into<String>,
    action: Message,
    enabled: bool,
) -> Element<'a, DomainMessage> {
    let id = personal::action_id(&action);
    domain_helper(c, id, sign, label, enabled.then(|| message(action)))
}

pub(super) fn domain_helper<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    sign: Icon,
    label: impl Into<String>,
    action: Option<DomainMessage>,
) -> Element<'a, DomainMessage> {
    let sizes = &c.root.domains.ui.state.size_provider;
    let control = couch_helper(sizes, sign, label.into(), c.reading(24.0))
        .on_press_maybe(action.clone());
    reached(c, id, control, action, Length::Shrink)
}

/// Keep a busy playback opener in the native focus tree. Its disabled button
/// sends no command; OK on the retained wrapper is the canonical NoOp.
pub(super) fn retained_domain_action<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    label: impl Into<String>,
    action: Option<DomainMessage>,
    selected: bool,
    retain_disabled_focus: bool,
) -> Element<'a, DomainMessage> {
    let p = c.palette;
    let enabled = action.is_some();
    let text = c.label(label.into(), 24.0).color(if enabled {
        p.ink
    } else {
        p.muted.scale_alpha(0.55)
    });
    let control = button(text)
        .on_press_maybe(action.clone())
        .padding([c.scale(12.0), c.scale(18.0)])
        .style(move |_, status| button::Style {
            background: Some(if selected { p.raised } else { p.panel }.into()),
            text_color: if status == button::Status::Disabled {
                p.muted.scale_alpha(0.5)
            } else {
                p.ink
            },
            border: Border {
                color: if selected && enabled {
                    p.accent.scale_alpha(0.72)
                } else if status == button::Status::Hovered {
                    p.muted
                } else {
                    p.line
                },
                width: if selected { 2.0 } else { 1.0 },
                ..Default::default()
            },
            ..Default::default()
        });
    let kept = || retain_disabled_focus.then_some(DomainMessage::NoOp);
    reached(c, id, control, action.or_else(kept), Length::Shrink)
}

/// Selection and remote focus are independent. The accent marks a selected
/// tab or primary action. A high-contrast inset marks only the button that OK
/// will activate, even on a previously selected row.
fn reached<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    control: impl Into<Element<'a, DomainMessage>>,
    action: Option<DomainMessage>,
    width: Length,
) -> Element<'a, DomainMessage> {
    let control = container(control).id(id.clone()).width(width);
    let ring = c.palette.ink;
    match action {
        Some(action) => {
            couch_action_with_ring(control, action, c.scale(1.5), id, ring)
        }
        None => control.into(),
    }
}

pub(super) fn errors<'a>(
    state: &'a personal::PersonalState,
    c: PresentationContext<'a>,
) -> Element<'a, DomainMessage> {
    let mut content = iced::widget::column![].spacing(c.scale(12.0));
    if let Some(error) = &state.error {
        content = content.push(c.label(error, 24.0)).push(helper(
            c,
            Icon::RefreshCw,
            "Reload",
            Message::Refresh,
            true,
        ));
    }
    content.into()
}
