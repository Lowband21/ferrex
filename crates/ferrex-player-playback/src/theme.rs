//! Styling helpers for playback overlay controls.
//!
//! Theme functions centralize colors, borders, shadows, and widget styles used by
//! the playback view.

use crate::constants::player_controls;
use iced::{
    Background, Border, Color, Shadow, Vector,
    overlay::menu,
    widget::{
        button, container, pick_list, progress_bar, scrollable, slider, text,
        text_input,
    },
};

pub(crate) fn accent() -> iced::Color {
    iced::Color::from_rgb8(133, 198, 200)
}

pub(crate) fn accent_hover() -> iced::Color {
    brighten(accent(), 0.08)
}

fn brighten(color: iced::Color, amount: f32) -> iced::Color {
    iced::Color {
        r: (color.r + amount).min(1.0),
        g: (color.g + amount).min(1.0),
        b: (color.b + amount).min(1.0),
        a: color.a,
    }
}

fn with_alpha(color: iced::Color, alpha: f32) -> iced::Color {
    iced::Color { a: alpha, ..color }
}

// Container styles
pub fn container_player(_theme: &iced::Theme) -> container::Style {
    container::Style {
        // Keep the composited video visible behind the controls.
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: Some(Color::WHITE),
        ..Default::default()
    }
}

fn playback_shade(stops: &[(f32, f32)]) -> container::Style {
    let gradient = stops.iter().fold(
        iced::gradient::Linear::new(iced::Radians::PI),
        |gradient, &(offset, alpha)| {
            gradient
                .add_stop(offset, Color::from_rgba(0.017, 0.035, 0.046, alpha))
        },
    );
    container::Style {
        background: Some(Background::Gradient(gradient.into())),
        ..Default::default()
    }
}

// The soft edge occupies only the padding next to the picture. Keep a
// dark, nearly level backing under the buttons, text and timeline.
pub(crate) fn title_shade(end: f32) -> container::Style {
    let fade = 1. - end;
    playback_shade(&[
        (0., 0.94),
        (end, 0.863),
        (end + 0.12 * fade, 0.81),
        (end + 0.28 * fade, 0.655),
        (end + 0.48 * fade, 0.385),
        (end + 0.66 * fade, 0.167),
        (end + 0.84 * fade, 0.038),
        (1., 0.),
    ])
}

pub(crate) fn transport_shade(start: f32) -> container::Style {
    playback_shade(&[
        (0., 0.),
        (0.16 * start, 0.042),
        (0.34 * start, 0.181),
        (0.52 * start, 0.42),
        (0.72 * start, 0.716),
        (0.88 * start, 0.893),
        (start, 0.935),
        (1., 0.89),
    ])
}

pub fn container_notification(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.9,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.2),
            width: 1.0,
            ..Border::default()
        },
        ..Default::default()
    }
}

/// Dark enough at the top for a line of text over any picture.
pub fn container_film_note(_theme: &iced::Theme) -> container::Style {
    let down = iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI));
    let shade = down
        .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.7))
        .add_stop(1.0, Color::TRANSPARENT);
    container::Style {
        background: Some(Background::Gradient(shade.into())),
        ..Default::default()
    }
}

pub fn container_playback_status(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.02, 0.02, 0.02, 0.82,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            width: 1.0,
            ..Border::default()
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
        ..Default::default()
    }
}

pub fn container_settings_panel(_theme: &iced::Theme) -> container::Style {
    container::Style {
        // A menu is a reading surface. Even a small transparent contribution
        // leaves bright video/HUD primitives visible after linear blending.
        background: Some(Background::Color(Color::from_rgb8(11, 21, 26))),
        text_color: Some(Color::WHITE),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.2),
            width: 1.0,
            ..Border::default()
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
            offset: Vector::new(0.0, 5.0),
            blur_radius: 15.0,
        },
        ..Default::default()
    }
}

/// What explains a control. It opens over the film or over the time bar, so it
/// brings a ground of its own.
pub fn container_tip(theme: &iced::Theme) -> container::Style {
    container::Style {
        shadow: Shadow::default(),
        ..container_settings_panel(theme)
    }
}

pub fn container_playback_menu_backdrop(
    _theme: &iced::Theme,
) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.55,
        ))),
        ..Default::default()
    }
}

/// What just happened, or what has to be known first. It stands where
/// [`container_subtle`] says something that can wait.
pub(crate) fn container_news(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(CURRENT.into()),
        text_color: Some(Color::WHITE),
        ..Default::default()
    }
}

pub fn container_subtle(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.05,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            width: 1.0,
            ..Border::default()
        },
        ..Default::default()
    }
}

pub fn container_hdr_badge(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.6,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 0.8, 0.0, 0.5),
            width: 1.0,
            ..Border::default()
        },
        ..Default::default()
    }
}

/// The words of what deletes something, as in the rest of the app.
pub const DELETES: Color = Color::from_rgb8(255, 122, 112);
/// Words that explain, beside the white of what they are about.
pub const QUIET: Color = Color::from_rgb8(179, 192, 194);
/// The words of what cannot be used now. They have to stay readable.
pub const OFF: Color = Color::from_rgb8(146, 159, 164);
/// The ground of what goes on now.
pub(crate) const CURRENT: Color = Color::from_rgb8(31, 54, 60);

// Button styles
pub fn button_player(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let (fill, ink) = match status {
        button::Status::Active => (0.1, 1.0),
        button::Status::Hovered => (0.2, 1.0),
        button::Status::Pressed => (0.3, 1.0),
        button::Status::Disabled => (0.05, 0.3),
    };
    button::Style {
        background: Some(Color::WHITE.scale_alpha(fill).into()),
        text_color: Color::WHITE.scale_alpha(ink),
        ..Default::default()
    }
}

/// Contextual Play uses the same copper/ink role as title playback actions.
pub fn button_play(
    theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let mut style = button_player(theme, status);
    style.background = Some(Background::Color(match status {
        button::Status::Hovered => Color::from_rgb8(199, 138, 99),
        button::Status::Pressed => Color::from_rgb8(174, 114, 75),
        _ => Color::from_rgb8(183, 122, 83),
    }));
    style.text_color = Color::from_rgb8(11, 21, 26);
    style
}

pub fn button_player_active(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(with_alpha(accent(), 0.01))),
            text_color: accent_hover(),
            border: Border {
                color: with_alpha(accent(), 0.1),
                width: 1.0,
                ..Border::default()
            },
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(with_alpha(accent(), 0.4))),
            text_color: brighten(accent_hover(), 0.1),
            border: Border {
                color: with_alpha(accent(), 0.6),
                width: 1.0,
                ..Border::default()
            },
            ..Default::default()
        },
        _ => button_player(_theme, status),
    }
}

pub fn button_transparent(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let opacity = match status {
        button::Status::Hovered => 0.15,
        button::Status::Pressed => 0.26,
        _ => 0.,
    };
    button::Style {
        background: (opacity > 0.)
            .then(|| Color::WHITE.scale_alpha(opacity).into()),
        text_color: if status == button::Status::Disabled {
            Color::WHITE.scale_alpha(0.42)
        } else {
            Color::WHITE
        },
        ..Default::default()
    }
}

pub fn button_ghost(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.8),
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.1,
            ))),
            text_color: Color::WHITE,
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.2,
            ))),
            text_color: Color::WHITE,
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            border: Border::default(),
            ..Default::default()
        },
    }
}

pub fn button_menu_item(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.9),
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(with_alpha(accent(), 0.2))),
            text_color: Color::WHITE,
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(with_alpha(accent(), 0.3))),
            text_color: Color::WHITE,
            border: Border::default(),
            ..Default::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            border: Border::default(),
            ..Default::default()
        },
    }
}

/// The place of a slider that can be hit is taller than what it shows, and Iced
/// draws a rectangular handle as tall as that place. Only the middle of it is
/// filled, so that no post stands over the film.
fn block(
    (width, height): (u16, f32),
    place: f32,
    color: Color,
) -> slider::Handle {
    // Closer than this, two stops of a gradient fall together.
    const EDGE: f32 = 0.001;
    let start = (1. - height / place) / 2.;
    let clear = color.scale_alpha(0.);
    let middle = iced::gradient::Linear::new(iced::Radians::PI)
        .add_stop(start, clear)
        .add_stop(start + EDGE, color)
        .add_stop(1. - start - EDGE, color)
        .add_stop(1. - start, clear);
    slider::Handle {
        shape: slider::HandleShape::Rectangle {
            width,
            border_radius: 0.0.into(),
        },
        background: Background::Gradient(middle.into()),
        border_color: Color::TRANSPARENT,
        border_width: 0.,
    }
}

/// What has played, along the time bar.
const PLAYED: Color = Color::from_rgb8(137, 221, 220);
/// What is still to come.
const REST: Color = Color {
    a: 0.33,
    ..Color::WHITE
};

pub fn slider_seek(
    _theme: &iced::Theme,
    status: slider::Status,
) -> slider::Style {
    let (fill, size, width) = match status {
        slider::Status::Active => (PLAYED, (8, 14.), 4.),
        slider::Status::Hovered => {
            (Color::from_rgb8(161, 236, 235), (10, 18.), 6.)
        }
        slider::Status::Dragged => {
            (Color::from_rgb8(195, 248, 247), (12, 20.), 6.)
        }
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (fill.into(), REST.into()),
            width,
            border: Border::default(),
        },
        handle: block(
            size,
            player_controls::SEEK_BAR_HIT_ZONE_HEIGHT,
            Color::WHITE,
        ),
    }
}

pub fn slider_volume(
    _theme: &iced::Theme,
    status: slider::Status,
) -> slider::Style {
    let handle = match status {
        slider::Status::Active => Color::WHITE.scale_alpha(0.8),
        slider::Status::Hovered | slider::Status::Dragged => Color::WHITE,
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Color::WHITE.scale_alpha(0.86).into(),
                Color::WHITE.scale_alpha(0.38).into(),
            ),
            width: 3.0,
            border: Border::default(),
        },
        handle: block(
            (8, 12.),
            player_controls::VOLUME_BAR_HIT_ZONE_HEIGHT,
            handle,
        ),
    }
}

/// How far a title has come, where nobody can move it.
pub fn progress(_theme: &iced::Theme) -> progress_bar::Style {
    progress_bar::Style {
        background: REST.into(),
        bar: PLAYED.into(),
        border: Border::default(),
    }
}

// Text styles
pub fn text_bright(_theme: &iced::Theme) -> text::Style {
    text::Style {
        color: Some(Color::WHITE),
    }
}

pub fn text_muted(_theme: &iced::Theme) -> text::Style {
    text::Style {
        color: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.6)),
    }
}

pub fn text_dim(_theme: &iced::Theme) -> text::Style {
    text::Style {
        color: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.4)),
    }
}

// Pick list style
pub fn pick_list_dark<T>(
    _theme: &iced::Theme,
    _status: pick_list::Status,
) -> pick_list::Style {
    pick_list::Style {
        text_color: Color::WHITE,
        placeholder_color: Color::from_rgba(1.0, 1.0, 1.0, 0.5),
        handle_color: Color::from_rgba(1.0, 1.0, 1.0, 0.8),
        background: Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            width: 1.0,
            ..Border::default()
        },
    }
}

/// The list that a choice opens above its panel.
pub fn pick_list_menu(_theme: &iced::Theme) -> menu::Style {
    menu::Style {
        background: Color::from_rgb8(24, 40, 50).into(),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            width: 1.0,
            ..Border::default()
        },
        text_color: Color::WHITE,
        selected_text_color: Color::WHITE,
        selected_background: Color::from_rgb8(50, 79, 92).into(),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
            offset: Vector::new(0.0, 5.0),
            blur_radius: 15.0,
        },
    }
}

/// An input in a panel over the film.
pub fn text_input_dark(
    _theme: &iced::Theme,
    status: text_input::Status,
) -> text_input::Style {
    let (line, width) = match status {
        text_input::Status::Focused { .. } => (accent(), 2.0),
        text_input::Status::Hovered => (Color::WHITE.scale_alpha(0.5), 1.0),
        text_input::Status::Active => (Color::WHITE.scale_alpha(0.3), 1.0),
        text_input::Status::Disabled => (Color::WHITE.scale_alpha(0.15), 1.0),
    };
    let off = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: Color::BLACK
            .scale_alpha(if off { 0.2 } else { 0.5 })
            .into(),
        border: Border {
            color: line,
            width,
            ..Border::default()
        },
        icon: Color::WHITE.scale_alpha(0.8),
        placeholder: OFF,
        value: if off { OFF } else { Color::WHITE },
        selection: with_alpha(accent(), 0.35),
    }
}

/// Quiet beside what scrolls, and plain to see for a hand near it.
pub fn scrollable_dark(
    theme: &iced::Theme,
    status: scrollable::Status,
) -> scrollable::Style {
    let strength = match status {
        scrollable::Status::Dragged { .. }
        | scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } => 0.7,
        scrollable::Status::Hovered { .. } => 0.4,
        scrollable::Status::Active { .. } => 0.25,
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Color::WHITE.scale_alpha(strength).into(),
            border: Border::default(),
        },
    };
    scrollable::Style {
        vertical_rail: rail,
        horizontal_rail: rail,
        ..scrollable::default(theme, status)
    }
}
