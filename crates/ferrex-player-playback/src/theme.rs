//! Styling helpers for playback overlay controls.
//!
//! Theme functions centralize colors, borders, shadows, and widget styles used by
//! the playback view. What is written on a film itself is white. All else has
//! the colors of the app, see [`use_palette`].

use std::sync::{PoisonError, RwLock};

use crate::constants::player_controls;
use ferrex_design::palette::{Palette, Rgb};
use iced::{
    Background, Border, Color, Shadow, Vector,
    overlay::menu,
    widget::{
        button, container, pick_list, progress_bar, scrollable, slider, text,
        text_input,
    },
};

/// The colors in use, see [`use_palette`].
static IN_USE: RwLock<Look> = RwLock::new(Look {
    palette: Palette::DRAWN,
    accent: shown(Palette::DRAWN.first),
    amount: shown(Palette::DRAWN.third),
});

/// A palette, and those of its colors that need enough light over a film.
#[derive(Debug, Clone, Copy)]
struct Look {
    palette: Palette,
    accent: Color,
    amount: Color,
}

/// Takes the colors of the app. A dark accent gets lighter, until its words can
/// be read in a panel and what has played stands out along the time bar.
pub fn use_palette(palette: Palette) {
    let current = shown(palette.selected);
    let lit = |color| {
        let mut color = shown(color);
        while color.relative_contrast(current) < 5.5 {
            color = toward(color, Color::WHITE, 0.1);
        }
        color
    };
    let look = Look {
        palette,
        accent: lit(palette.first),
        amount: lit(palette.third),
    };
    *IN_USE.write().unwrap_or_else(PoisonError::into_inner) = look;
}

fn look() -> Look {
    *IN_USE.read().unwrap_or_else(PoisonError::into_inner)
}

const fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

/// A step from one color to another, from 0 to 1.
fn toward(from: Color, to: Color, step: f32) -> Color {
    let on = |from: f32, to: f32| from + (to - from) * step;
    Color::from_rgb(on(from.r, to.r), on(from.g, to.g), on(from.b, to.b))
}

/// The accent of the app, light enough for words and lines over a film.
pub fn accent() -> Color {
    look().accent
}

/// What fills a bar as far as something has come.
pub fn amount() -> Color {
    brighten(look().amount, 0.08)
}

/// The words of what deletes something, as in the rest of the app.
pub fn deletes() -> Color {
    shown(look().palette.danger)
}

/// Words that explain, beside the white of what they are about.
pub fn quiet() -> Color {
    shown(look().palette.soft)
}

/// The words of what cannot be used now. They have to stay readable.
pub fn off() -> Color {
    shown(look().palette.dim_lit)
}

/// The ground of what goes on now.
pub(crate) fn current() -> Color {
    shown(look().palette.selected)
}

/// The ground of a command.
pub(crate) fn raised() -> Color {
    shown(look().palette.raised)
}

/// The same under a hand, and while it is held down. Both are a little lighter
/// than in the app, because a film is watched from further away.
fn touched(held: bool) -> Color {
    let ground = shown(look().palette.pressed);
    toward(ground, Color::WHITE, if held { 0.04 } else { 0.0 })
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
    let shade = toward(shown(look().palette.well), Color::BLACK, 0.35);
    let gradient = stops.iter().fold(
        iced::gradient::Linear::new(iced::Radians::PI),
        |gradient, &(offset, alpha)| {
            gradient.add_stop(offset, with_alpha(shade, alpha))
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
        background: Some(shown(look().palette.track).into()),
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
        background: Some(current().into()),
        text_color: Some(Color::WHITE),
        ..Default::default()
    }
}

/// What can wait: a hint, a few facts. Its ground is solid, because a little
/// white over a dark panel comes out as a plain grey.
pub fn container_subtle(_theme: &iced::Theme) -> container::Style {
    let palette = look().palette;
    container::Style {
        background: Some(shown(palette.panel).into()),
        border: Border {
            color: shown(palette.seam_strong),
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
        button::Status::Hovered => (Some(touched(false)), Color::WHITE),
        button::Status::Pressed => (Some(touched(true)), Color::WHITE),
        button::Status::Disabled => {
            (ground.map(|_| shown(look().palette.panel)), off())
        }
    };
    button::Style {
        background: ground.map(Background::Color),
        text_color: words,
        ..Default::default()
    }
}

/// A command in a panel.
pub fn button_raised(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(Some(raised()), Color::WHITE, status)
}

/// A quiet command, such as Close.
pub fn button_ghost(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(None, quiet(), status)
}

/// A row in the list of a panel, or a command that only helps beside it.
pub fn button_menu_item(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    in_panel(None, Color::WHITE, status)
}

/// Contextual Play leads like the playback actions of a title.
pub fn button_play(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let Palette { second, canvas, .. } = look().palette;
    let (lead, words) = (shown(second), shown(canvas));
    let ground = match status {
        button::Status::Hovered => toward(lead, Color::WHITE, 0.14),
        button::Status::Pressed => toward(lead, words, 0.08),
        _ => lead,
    };
    button::Style {
        background: Some(ground.into()),
        text_color: words,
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
    let played = brighten(amount(), light);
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
        bar: amount().into(),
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
        background: raised().into(),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.3),
            width: 1.0,
            ..Border::default()
        },
        text_color: Color::WHITE,
        selected_text_color: Color::WHITE,
        selected_background: touched(true).into(),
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
    let disabled = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: Color::BLACK
            .scale_alpha(if disabled { 0.2 } else { 0.5 })
            .into(),
        border: Border {
            color: line,
            width,
            ..Border::default()
        },
        icon: Color::WHITE.scale_alpha(0.8),
        placeholder: off(),
        value: if disabled { off() } else { Color::WHITE },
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
    use ferrex_design::palette::{Colors, Pairing, Seed};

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
        let styles: [(&str, Style); 5] = [
            ("a command", button_raised),
            ("a quiet command", button_ghost),
            ("a row", button_menu_item),
            ("what plays now", button_player_active),
            ("the one that leads", button_play),
        ];
        let whole = |seed, pairing, panels| {
            Palette::from(Colors {
                seed,
                pairing,
                panels,
            })
        };
        let first = |rgb| Palette {
            first: Rgb(rgb),
            third: Rgb(rgb),
            ..Palette::DRAWN
        };
        let rose = Seed::from(Rgb::hex(0xe3a0bc));
        let violet = Seed {
            strength: 100.0,
            light: 30.0,
            ..Seed::from(Rgb::hex(0xb9a7e8))
        };
        for palette in [
            first([0, 0, 0]),
            first([150, 12, 20]),
            first([27, 58, 107]),
            first([221, 0, 221]),
            first([255, 255, 255]),
            whole(rose, Pairing::Opposite, 100.0),
            whole(rose, Pairing::Three, 0.0),
            whole(violet, Pairing::Split, 200.0),
            whole(violet, Pairing::Alone, 200.0),
            Palette::DRAWN,
        ] {
            use_palette(palette);
            let panel =
                on(container_settings_panel(theme).background, Color::BLACK);
            for (name, style) in styles {
                for status in [Active, Hovered, Pressed, Disabled] {
                    let style = style(theme, status);
                    let ground = on(style.background, panel);
                    let contrast = style.text_color.relative_contrast(ground);
                    assert!(
                        contrast >= 4.5,
                        "{name}, {status:?}, {palette:?}: {contrast}"
                    );
                }
            }
            let field = text_input_dark(theme, text_input::Status::Active);
            let ground = on(Some(field.background), panel);
            let marked = on(Some(field.selection.into()), ground);
            assert!(
                field.value.relative_contrast(marked) >= 4.5,
                "{palette:?}"
            );
            assert!(marked.relative_contrast(ground) >= 3.0, "{palette:?}");
            for ground in [panel, current()] {
                let contrast = accent().relative_contrast(ground);
                assert!(contrast >= 4.5, "{palette:?}: {contrast}");
                let rest = on(Some(REST.into()), ground);
                let contrast = amount().relative_contrast(rest);
                assert!(contrast >= 1.4, "played, {palette:?}: {contrast}");
            }
            let plate = on(container_subtle(theme).background, panel);
            for words in [text_muted(theme), text_dim(theme)] {
                let words = on(words.color.map(Background::Color), plate);
                let contrast = words.relative_contrast(plate);
                assert!(contrast >= 4.5, "words on a plate: {contrast}");
            }
        }
        let sea = shown(Palette::DRAWN.first);
        assert_eq!(accent(), sea, "a light accent stays as it is");
    }
}
