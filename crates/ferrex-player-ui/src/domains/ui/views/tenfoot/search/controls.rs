//! Couch controls share native scale, semantic surfaces and named focus targets.
use super::super::components;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        theme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle, couch_choice, couch_entry,
            couch_helper,
        },
        widgets::keyboard_action::couch_action,
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use ferrex_player_kit::{Icon, tone, word};
use iced::{
    Border, Element, Font, Length, Theme,
    widget::{self, button, container, text},
};

pub(in crate::domains::ui::views::tenfoot) fn label<'a>(
    state: &State,
    value: impl text::IntoFragment<'a>,
    size: f32,
    muted: bool,
) -> widget::Text<'a> {
    let sizes = &state.domains.ui.state.size_provider;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    text(value)
        .font(Font::with_name("Inter"))
        .size(sizes.scale_font(size))
        .color(if muted {
            surfaces.secondary(word::soft())
        } else {
            surfaces.primary(word::text())
        })
}

pub(in crate::domains::ui::views::tenfoot) fn action<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    title: impl Into<String>,
    message: Option<DomainMessage>,
    selected: bool,
) -> Element<'a, DomainMessage> {
    action_with_width(state, id, title, message, selected, Length::Shrink)
}

/// One of several lists, of which one is shown. Only that one has a ground.
pub(super) fn tab<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    title: impl Into<String>,
    message: DomainMessage,
    shown: bool,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let look = ControlState {
        selected: shown,
        ..Default::default()
    };
    let control = word(state, title, Length::Shrink)
        .on_press(message.clone())
        .style(ControlStyle::couch(sizes).button(ControlRole::Quiet, look));
    let control = couch_choice(control, shown, sizes.scale);
    reached(state, id, control, Some(message), Length::Shrink)
}

/// One entry of a list, over what else there is to know about it.
pub(super) fn entry<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    title: String,
    detail: String,
    message: DomainMessage,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let action = Some(message);
    let control = couch_entry(sizes, title, detail, action.clone(), false);
    reached(state, id, control, action, Length::Fill)
}

/// One of a list of examples, behind its sign and as wide as the others.
pub(super) fn example<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    title: &'static str,
    message: DomainMessage,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let action = Some(message);
    let control = couch_helper(sizes, Icon::ArrowUpLeft, title, 24.0)
        .width(Length::Fill)
        .on_press_maybe(action.clone());
    reached(state, id, control, action, Length::Fill)
}

/// A command that only helps beside the results, behind its sign.
pub(in crate::domains::ui::views::tenfoot) fn helper<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    sign: Icon,
    title: impl Into<String>,
    message: Option<DomainMessage>,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let control = couch_helper(sizes, sign, title.into(), 24.0)
        .on_press_maybe(message.clone());
    reached(state, id, control, message, Length::Shrink)
}

pub(super) fn action_with_width<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    title: impl Into<String>,
    message: Option<DomainMessage>,
    selected: bool,
    width: Length,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let accent = theme::design_accent();
    let look = move |_: &Theme, status: button::Status| button::Style {
        background: Some(
            surfaces
                .surface(if selected {
                    tone::selected()
                } else {
                    tone::raised()
                })
                .into(),
        ),
        text_color: if status == button::Status::Disabled {
            surfaces.secondary(word::soft()).scale_alpha(0.72)
        } else {
            surfaces.primary(word::text())
        },
        border: Border {
            color: if status == button::Status::Hovered {
                accent
            } else {
                surfaces.border(components::edge())
            },
            width: if selected { 2.0 } else { 1.0 },
            radius: surfaces.control_radius(0.0).into(),
        },
        ..Default::default()
    };
    let control = word(state, title, width)
        .on_press_maybe(message.clone())
        .style(look);
    reached(state, id, control, message, width)
}

fn word<'a>(
    state: &State,
    title: impl Into<String>,
    width: Length,
) -> button::Button<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    // Inherit the button's ink so a disabled search or draft action
    // cannot look identical to the live controls beside it.
    let title: String = title.into();
    let title = text(title)
        .font(Font::with_name("Inter"))
        .size(sizes.scale_font(24.0))
        .width(width)
        .center();
    button(title)
        .width(width)
        .padding([sizes.scale(12.0), sizes.scale(18.0)])
}

/// Lets the remote and the pointer reach a control that has a message.
fn reached<'a>(
    state: &State,
    id: impl Into<iced::widget::Id>,
    control: impl Into<Element<'a, DomainMessage>>,
    message: Option<DomainMessage>,
    width: Length,
) -> Element<'a, DomainMessage> {
    let id = id.into();
    let control = container(control).id(id.clone()).width(width);
    let scale = state.domains.ui.state.size_provider.scale;
    match message {
        Some(message) => couch_action(control, message, scale, id),
        None => control.into(),
    }
}
