//! Shared scale and contrast for the device picker and the guest pages.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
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
use ferrex_player_kit::word;
use iced::{Color, Element, Font};
use std::borrow::Cow;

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

/// Which controls these pages have.
pub(super) fn controls(sizes: &SizeProvider, couch: bool) -> ControlStyle {
    if couch {
        ControlStyle::couch(sizes)
    } else {
        ControlStyle::desktop(sizes)
    }
}

/// Television rounds its corners.
pub(super) fn corner(sizes: &SizeProvider, radius: f32, couch: bool) -> f32 {
    if couch { sizes.scale(radius) } else { 0. }
}

/// Keep the play action visually distinct from a selected tab or TV focus.
pub(super) fn control<'a>(
    button: iced::widget::Button<'a, DomainMessage>,
    role: ControlRole,
    sizes: &SizeProvider,
    focus: Color,
    couch: bool,
) -> (iced::widget::Button<'a, DomainMessage>, Color) {
    let ring = if matches!(role, ControlRole::Primary) {
        word::ON_LEAD
    } else {
        focus
    };
    let style = controls(sizes, couch).button(role, ControlState::default());
    (button.style(style), ring)
}

pub(super) fn action<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    message: DomainMessage,
    id: impl Into<iced::widget::Id>,
    sizes: &SizeProvider,
    color: Color,
    couch: bool,
) -> Element<'a, DomainMessage> {
    let ring = if couch {
        Ring::Outline(FocusOutline {
            color,
            radius: SurfaceTokens::from_sizes(sizes)
                .control_radius(sizes.scale(7.))
                / sizes.scale,
            width: 3.5,
            inset: 1.,
        })
    } else {
        Ring::Inside
    };
    keyboard_action_with_ring(content, message, sizes.scale, id, ring)
}
