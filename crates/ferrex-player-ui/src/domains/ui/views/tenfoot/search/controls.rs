//! Couch controls share native scale, semantic surfaces and named focus targets.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{theme, widgets::keyboard_action::couch_action},
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use iced::{
    Border, Color, Element, Font, Length,
    widget::{self, button, container, text},
};

pub(super) const INK: Color = Color::from_rgb8(10, 17, 23);
pub(super) const PANEL: Color = Color::from_rgb8(20, 35, 42);
pub(super) const WHITE: Color = Color::from_rgb8(242, 242, 235);
pub(super) const MUTED: Color = Color::from_rgb8(179, 192, 194);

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
            surfaces.secondary(MUTED)
        } else {
            surfaces.primary(WHITE)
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
    let id = id.into();
    // Inherit the button's ink so a disabled search or draft action
    // cannot look identical to the live controls beside it.
    let title: String = title.into();
    let control = button(
        text(title)
            .font(Font::with_name("Inter"))
            .size(sizes.scale_font(24.0))
            .width(width)
            .center(),
    )
    .width(width)
    .padding([sizes.scale(12.0), sizes.scale(18.0)])
    .on_press_maybe(message.clone())
    .style(move |_, status| button::Style {
        background: Some(
            surfaces
                .surface(if selected {
                    Color::from_rgb8(34, 52, 59)
                } else {
                    PANEL
                })
                .into(),
        ),
        text_color: if status == button::Status::Disabled {
            surfaces.secondary(MUTED).scale_alpha(0.72)
        } else {
            surfaces.primary(WHITE)
        },
        border: Border {
            color: if status == button::Status::Hovered {
                accent
            } else {
                surfaces.border(Color::from_rgb8(57, 79, 86))
            },
            width: if selected { 2.0 } else { 1.0 },
            radius: surfaces.control_radius(0.0).into(),
        },
        ..Default::default()
    });
    match message {
        Some(message) => couch_action(
            container(control).id(id.clone()).width(width),
            message,
            sizes.scale,
            id,
        ),
        None => container(control).id(id).width(width).into(),
    }
}
