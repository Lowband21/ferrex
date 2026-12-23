//! Styling helpers for playback overlay controls.
//!
//! Theme functions centralize colors, borders, shadows, and widget styles used by
//! the playback view.

use iced::{
    Background, Border, Color, Shadow, Vector,
    widget::{button, container, pick_list, slider, text, toggler},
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

pub fn container_controls_overlay(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.8,
        ))),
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
            radius: 8.0.into(),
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
            radius: 10.0.into(),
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
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
            offset: Vector::new(0.0, 5.0),
            blur_radius: 15.0,
        },
        ..Default::default()
    }
}

pub fn container_settings_panel_wrapper(
    _theme: &iced::Theme,
) -> container::Style {
    container::Style::default()
}

pub fn container_subtitle_menu(_theme: &iced::Theme) -> container::Style {
    container_settings_panel(_theme)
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

pub fn container_subtitle_menu_wrapper(
    _theme: &iced::Theme,
) -> container::Style {
    container::Style::default()
}

pub fn container_subtle(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.05,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            width: 1.0,
            radius: 6.0.into(),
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
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

// Seek bar container styles
pub fn container_seek_bar_background(
    _theme: &iced::Theme,
    hovered: bool,
) -> container::Style {
    let background_color = if hovered {
        // Light grey when hovered
        Color::from_rgba(0.6, 0.6, 0.6, 0.6)
    } else {
        // Dark grey when not hovered
        Color::from_rgba(0.3, 0.3, 0.3, 0.5)
    };

    container::Style {
        background: Some(Background::Color(background_color)),
        ..Default::default()
    }
}

pub fn container_seek_bar_buffered(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.25,
        ))),
        ..Default::default()
    }
}

pub fn container_seek_bar_progress(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(accent())),
        ..Default::default()
    }
}

pub fn container_subtitle(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.85,
        ))),
        border: Border {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.2),
            width: 2.0,
            radius: 4.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.1),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 4.0,
        },
        ..Default::default()
    }
}

// Button styles
pub fn button_player(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.1,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.2,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.3,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, 0.05,
            ))),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        },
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
                radius: 4.0.into(),
            },
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(with_alpha(accent(), 0.4))),
            text_color: brighten(accent_hover(), 0.1),
            border: Border {
                color: with_alpha(accent(), 0.6),
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        },
        _ => button_player(_theme, status),
    }
}

pub fn button_player_disabled(
    _theme: &iced::Theme,
    _status: button::Status,
) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.02,
        ))),
        text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.2),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        },
        ..Default::default()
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
        border: Border {
            radius: 7.0.into(),
            ..Default::default()
        },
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

// Seek bar button style (transparent, no visible button styling)
pub fn button_seek_bar(
    _theme: &iced::Theme,
    _status: button::Status,
) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: Color::TRANSPARENT,
        border: Border::default(),
        shadow: Shadow::default(),
        snap: false,
    }
}

// Slider styles
pub fn slider_seek(
    _theme: &iced::Theme,
    status: slider::Status,
) -> slider::Style {
    let (fill, radius, width) = match status {
        slider::Status::Active => (Color::from_rgb8(137, 221, 220), 7., 4.),
        slider::Status::Hovered => (Color::from_rgb8(161, 236, 235), 9., 6.),
        slider::Status::Dragged => (Color::from_rgb8(195, 248, 247), 10., 6.),
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (fill.into(), Color::WHITE.scale_alpha(0.33).into()),
            width,
            border: Border {
                radius: (width / 2.).into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius },
            background: Color::WHITE.into(),
            border_color: Color::from_rgb8(10, 17, 23),
            border_width: 2.,
        },
    }
}

// Invisible slider for seek bar interaction
pub fn slider_seek_invisible(
    _theme: &iced::Theme,
    _status: slider::Status,
) -> slider::Style {
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(Color::TRANSPARENT),
                Background::Color(Color::TRANSPARENT),
            ),
            width: 4.0,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 0.0.into(),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Rectangle {
                width: 0,
                border_radius: 0.0.into(),
            },
            background: Background::Color(Color::TRANSPARENT),
            border_color: Color::TRANSPARENT,
            border_width: 0.0,
        },
    }
}

pub fn slider_volume(
    _theme: &iced::Theme,
    status: slider::Status,
) -> slider::Style {
    let handle_color = match status {
        slider::Status::Active => Color::from_rgba(1.0, 1.0, 1.0, 0.8),
        slider::Status::Hovered => Color::WHITE,
        slider::Status::Dragged => Color::WHITE,
    };

    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(Color::WHITE.scale_alpha(0.86)),
                Background::Color(Color::WHITE.scale_alpha(0.38)),
            ),
            width: 3.0,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 1.5.into(),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.0 },
            background: Background::Color(handle_color),
            border_color: Color::TRANSPARENT,
            border_width: 0.0,
        },
    }
}

// Glassy button style (for settings panel)
pub fn button_glassy(
    _theme: &iced::Theme,
    _status: button::Status,
) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.3,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            width: 1.0,
            radius: 4.0.into(),
        },
        text_color: Color::WHITE,
        ..button::Style::default()
    }
}

// Active setting button style
pub fn button_active_setting(
    _theme: &iced::Theme,
    _status: button::Status,
) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.2,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            width: 1.0,
            radius: 4.0.into(),
        },
        text_color: Color::WHITE,
        ..button::Style::default()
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
            radius: 4.0.into(),
        },
    }
}

// Toggler style
pub fn toggler_dark(
    _theme: &iced::Theme,
    status: toggler::Status,
) -> toggler::Style {
    // Extract the actual toggle state from the status
    let is_toggled = match status {
        toggler::Status::Active { is_toggled } => is_toggled,
        toggler::Status::Hovered { is_toggled } => is_toggled,
        toggler::Status::Disabled { is_toggled } => is_toggled,
    };

    toggler::Style {
        background: iced::Background::Color(if is_toggled {
            accent()
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.2)
        }),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground: iced::Background::Color(Color::WHITE),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.1,
    }
}
