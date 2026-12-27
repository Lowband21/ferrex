//! Styling helpers for playback overlay controls.
//!
//! Theme functions centralize colors, borders, shadows, and widget styles used by
//! the playback view.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::constants::player_controls;
use iced::{
    Background, Border, Color, Shadow, Vector,
    overlay::menu,
    widget::{
        button, container, pick_list, progress_bar, scrollable, slider, text,
        text_input,
    },
};

/// The accent as 0x00RRGGBB, see [`set_accent`].
static ACCENT: AtomicU32 = AtomicU32::new(0x85c6c8);

/// Takes the accent that somebody chose for the app. A dark one gets lighter,
/// until its words can be read in a panel and what has played stands out along
/// the time bar.
pub fn set_accent(mut color: Color) {
    while color.relative_contrast(CURRENT) < 5.5 {
        let lighter = |channel: f32| channel + (1.0 - channel) * 0.1;
        color = Color::from_rgb(
            lighter(color.r),
            lighter(color.g),
            lighter(color.b),
        );
    }
    let [r, g, b, _] = color.into_rgba8();
    ACCENT.store(u32::from_be_bytes([0, r, g, b]), Ordering::Relaxed);
}

/// The accent of the app, light enough for words and lines over a film.
pub fn accent() -> Color {
    let [_, r, g, b] = ACCENT.load(Ordering::Relaxed).to_be_bytes();
    Color::from_rgb8(r, g, b)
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

/// What can wait: a hint, a few facts. Its ground is solid, because a little
/// white over a dark panel comes out as a plain grey.
pub fn container_subtle(_theme: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgb8(16, 28, 35).into()),
        border: Border {
            color: Color::from_rgb8(51, 67, 76),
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

/// What can be pressed in a panel, with the ground and the words it has at
/// rest. Without a ground it gets one only under a hand.
fn in_panel(
    ground: Option<Color>,
    words: Color,
    status: button::Status,
) -> button::Style {
    let (ground, words) = match status {
        button::Status::Active => (ground, words),
        button::Status::Hovered => {
            (Some(Color::from_rgb8(42, 65, 77)), Color::WHITE)
        }
        button::Status::Pressed => {
            (Some(Color::from_rgb8(50, 79, 92)), Color::WHITE)
        }
        button::Status::Disabled => {
            (ground.map(|_| Color::from_rgb8(22, 31, 38)), OFF)
        }
    };
    button::Style {
        background: ground.map(Background::Color),
        text_color: words,
        ..Default::default()
    }
}

/// A command in a panel.
pub(crate) fn button_raised(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(Some(Color::from_rgb8(24, 40, 50)), Color::WHITE, status)
}

/// A quiet command, such as Close.
pub fn button_ghost(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(None, QUIET, status)
}

/// A row in the list of a panel, or a command that only helps beside it.
pub fn button_menu_item(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(None, Color::WHITE, status)
}

/// Contextual Play uses the same copper/ink role as title playback actions.
pub fn button_play(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let copper = match status {
        button::Status::Hovered => Color::from_rgb8(199, 138, 99),
        button::Status::Pressed => Color::from_rgb8(174, 114, 75),
        _ => Color::from_rgb8(183, 122, 83),
    };
    button::Style {
        background: Some(copper.into()),
        text_color: Color::from_rgb8(11, 21, 26),
        ..Default::default()
    }
}

/// What is on, or plays now. In the queue of a single film nothing can be
/// pressed, and what plays there still has to stand out.
pub fn button_player_active(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let (ground, line, words) = match status {
        button::Status::Active | button::Status::Disabled => {
            (0.01, 0.1, accent_hover())
        }
        button::Status::Hovered | button::Status::Pressed => {
            (0.16, 0.6, brighten(accent_hover(), 0.1))
        }
    };
    button::Style {
        background: Some(with_alpha(accent(), ground).into()),
        text_color: words,
        border: Border {
            color: with_alpha(accent(), line),
            width: 1.0,
            ..Border::default()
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
        text_color: if status == button::Status::Disabled {
            Color::WHITE.scale_alpha(0.42)
        } else {
            Color::WHITE
        },
        ..Default::default()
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

/// What is still to come, along the time bar.
const REST: Color = Color {
    a: 0.33,
    ..Color::WHITE
};

pub fn slider_seek(
    _theme: &iced::Theme,
    status: slider::Status,
) -> slider::Style {
    let (light, size, width) = match status {
        slider::Status::Active => (0., (8, 14.), 4.),
        slider::Status::Hovered => (0.06, (10, 18.), 6.),
        slider::Status::Dragged => (0.14, (12, 20.), 6.),
    };
    let played = brighten(accent_hover(), light);
    slider::Style {
        rail: slider::Rail {
            backgrounds: (played.into(), REST.into()),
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
        bar: accent_hover().into(),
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
        // White words can be read on it, however light the accent is.
        selection: with_alpha(
            accent(),
            3.0 / accent().relative_contrast(Color::BLACK),
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What is seen where one color lies on another. The renderer mixes light,
    /// so a little white counts for more than its share.
    fn on(top: Option<Background>, ground: Color) -> Color {
        let Some(Background::Color(top)) = top else {
            return ground;
        };
        let (over, under) = (top.into_linear(), ground.into_linear());
        let mixed = |i: usize| over[i] * top.a + under[i] * (1.0 - top.a);
        Color::from_linear_rgba(mixed(0), mixed(1), mixed(2), 1.0)
    }

    #[test]
    fn words_in_a_panel_can_be_read_on_every_ground() {
        use button::Status::{Active, Disabled, Hovered, Pressed};
        type Style = fn(&iced::Theme, button::Status) -> button::Style;
        let theme = &iced::Theme::Dark;
        let panel =
            on(container_settings_panel(theme).background, Color::BLACK);
        let styles: [(&str, Style); 5] = [
            ("a command", button_raised),
            ("a quiet command", button_ghost),
            ("a row", button_menu_item),
            ("what plays now", button_player_active),
            ("the one that leads", button_play),
        ];
        let sea = accent();
        for chosen in [
            Color::BLACK,
            Color::from_rgb8(150, 12, 20),
            Color::from_rgb8(27, 58, 107),
            Color::from_rgb8(221, 0, 221),
            Color::WHITE,
            sea,
        ] {
            set_accent(chosen);
            for (name, style) in styles {
                for status in [Active, Hovered, Pressed, Disabled] {
                    let style = style(theme, status);
                    let ground = on(style.background, panel);
                    let contrast = style.text_color.relative_contrast(ground);
                    assert!(
                        contrast >= 4.5,
                        "{name}, {status:?}, {chosen}: {contrast}"
                    );
                }
            }
            let field = text_input_dark(theme, text_input::Status::Active);
            let ground = on(Some(field.background), panel);
            let marked = on(Some(field.selection.into()), ground);
            assert!(field.value.relative_contrast(marked) >= 4.5, "{chosen}");
            assert!(marked.relative_contrast(ground) >= 3.0, "{chosen}");
            for ground in [panel, CURRENT] {
                assert!(accent().relative_contrast(ground) >= 4.5, "{chosen}");
                let rest = on(Some(REST.into()), ground);
                let contrast = accent_hover().relative_contrast(rest);
                assert!(contrast >= 1.4, "played, {chosen}: {contrast}");
            }
        }
        assert_eq!(accent(), sea, "a light accent stays as it is");
        let plate = on(container_subtle(theme).background, panel);
        for words in [text_muted(theme), text_dim(theme)] {
            let words = on(words.color.map(Background::Color), plate);
            let contrast = words.relative_contrast(plate);
            assert!(contrast >= 4.5, "words on a plate: {contrast}");
        }
    }
}
