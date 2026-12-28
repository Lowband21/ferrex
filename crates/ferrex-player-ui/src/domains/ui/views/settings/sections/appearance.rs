//! How the app looks: its size, its accent and the pattern behind it.

use super::{changed, measured};
use crate::{
    domains::{
        settings::{
            AccentColorConfig,
            sections::theme::{
                ThemeMessage,
                background::{Background, Message, Phase, REGENERATE_ID},
            },
        },
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    infra::{background::Pair, design_tokens::ScalePreset},
    state::State,
};
use ferrex_core::player_prelude::UserScale;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, field, icon, joined, label,
    paint::{Edges, Mark, Paint, Side},
    press, setting,
    setting::Setting,
    slider, space, statement, surface, tip, tone, word,
};
use iced::{
    Alignment, Color, ContentFit, Element, Length,
    widget::{Column, Row, image},
};
use std::ops::RangeInclusive;

pub(in super::super) fn appearance<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let rows = Column::new()
        .push(
            statement(kit, "Appearance")
                .note("Changes count at once, on this device", Ink::Dim),
        )
        .extend(size(state, kit))
        .extend(accent(state, kit))
        .push(
            bar(kit, "Background")
                .note("Behind Home, Browse, Collections, Channels and Search"),
        )
        .extend(background(&state.background, kit));
    super::super::scrolls(state, kit, rows)
}

fn theme(message: ThemeMessage) -> UiMessage {
    SettingsUiMessage::Theme(message).into()
}

/// The sizes to choose from, and any other one.
fn size<'a>(state: &State, kit: &Kit) -> [Element<'a, UiMessage>; 2] {
    let ui = &state.domains.ui.state;
    let now = ui.scaling_context.user_scale;
    let cells = ScalePreset::ALL.iter().map(|&preset| {
        let scale = preset.scale_factor();
        let percent = format!("{:.0}%", 100.0 * scale);
        let chosen = (now - scale).abs() < 0.005;
        // Each one is shown as large as it makes the app.
        let real = Kit::new(kit.scale() / now * scale);
        let kit = kit.lit(chosen);
        let sample = surface(Paint::none(), label(&real, "Aa").strong())
            .height(kit.px(36.0))
            .align_y(Alignment::Center);
        let ink = if chosen { Ink::Text } else { Ink::Dim };
        let content = Column::new()
            .push(sample)
            .push(label(&kit, percent.clone()).size(Type::Small).ink(ink))
            .align_x(Alignment::Center);
        let cell = press(&kit, content, move |status| Paint {
            fill: if chosen {
                Some(tone::selected())
            } else if status.hovered {
                Some(tone::hover())
            } else {
                Some(tone::track())
            },
            mark: chosen
                .then(|| Mark::new(Side::Bottom, kit.px(3.0), kit.mark())),
            text: Some(kit.ink(Ink::Soft)),
            ..Paint::default()
        })
        .width(Length::Fill)
        .height(kit.px(68.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .named(percent)
        .id(format!("display-scale-{preset:?}"))
        .on_press(SettingsUiMessage::SetScalePreset(preset).into());
        tip(&kit, cell, preset.display_name()).into()
    });
    let sizes = joined(cells).line(tone::seam_strong()).around().even();
    let sizes = setting(kit, "Size", sizes)
        .help("Text, posters and controls grow alike.");
    let usual = (now - 1.0).abs() < 0.005;
    let undo = SettingsUiMessage::SetScalePreset(ScalePreset::Default);
    let sizes = changed(sizes, (!usual).then(|| undo.into()));

    // Everything would jump away from below the pointer, so the size changes
    // when the slide ends.
    let shown = percent(ui.scale_slider_preview.unwrap_or(now));
    let slid = slider(kit, SIZES, shown, |percent| {
        SettingsUiMessage::ScaleSliderPreview(percent / 100.0).into()
    })
    .rest(100.0)
    .on_release(SettingsUiMessage::ScaleSettled.into())
    .id("display-scale");
    let typed = ui.scale_typed.as_deref();
    let entered = typed.and_then(typed_size);
    let words = typed.map_or_else(|| shown.to_string(), str::to_owned);
    let amount = field::number(kit, words, "%")
        .width(kit.px(104.0))
        .id("display-scale-typed")
        .on_input(|typed| SettingsUiMessage::ScaleTyped(typed).into());
    let amount = match entered {
        Some(size) => {
            let size = SettingsUiMessage::SetUserScale(UserScale::Custom(size));
            amount.on_submit(size.into())
        }
        None => amount,
    };
    let exact = Row::new()
        .push(slid)
        .push(amount)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .width(Length::Fill);
    let help = match (typed, entered) {
        (None, _) => "It counts when you let go.",
        (_, None) => "It can be anything from 50 to 300 percent.",
        (_, Some(_)) => "It counts when you press Enter.",
    };
    let exact = setting(kit, "Exactly", exact).help(help).plain();
    [sizes.into(), exact.into()]
}

/// The sizes that the app is made for, in percent.
const SIZES: RangeInclusive<f32> = 50.0..=300.0;

/// A size in percent, to a tenth.
fn percent(size: f32) -> f32 {
    (1000.0 * size).round() / 10.0
}

/// What somebody typed as a size in percent, if the app can have it.
fn typed_size(typed: &str) -> Option<f32> {
    let typed = typed.trim().trim_end_matches('%').trim_end();
    let size: f32 = typed.replace(',', ".").parse().ok()?;
    SIZES.contains(&size).then_some(size / 100.0)
}

/// Accents that go well with the panels. None of them means anything else in
/// the app, as amber, copper and red do.
const ACCENTS: [(&str, Color); 7] = [
    ("Sea", Color::from_rgb8(133, 198, 200)),
    ("Sky", Color::from_rgb8(138, 184, 230)),
    ("Violet", Color::from_rgb8(185, 167, 232)),
    ("Rose", Color::from_rgb8(227, 160, 188)),
    ("Leaf", Color::from_rgb8(156, 203, 143)),
    ("Sand", Color::from_rgb8(214, 192, 137)),
    ("Stone", Color::from_rgb8(181, 189, 196)),
];

/// The one color that is the user's own: some to pick from, and any other.
fn accent<'a>(state: &State, kit: &Kit) -> [Element<'a, UiMessage>; 4] {
    let now = state.domains.settings.theme.accent_color;
    let choose = |accent| theme(ThemeMessage::SetAccent(accent));
    let swatches = ACCENTS.map(|(name, color)| {
        let accent = AccentColorConfig::from(color);
        let chosen = is_near(&now, &accent);
        let sign = chosen.then(|| icon(kit, Icon::Check));
        press(kit, Row::new().push(sign), move |status| Paint {
            fill: Some(color),
            edges: Edges::all(if chosen || status.hovered {
                word::text()
            } else {
                tone::seam_strong()
            }),
            text: Some(tone::canvas()),
            ..Paint::default()
        })
        .width(kit.px(36.0))
        .height(kit.px(36.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .named(name)
        .on_press(choose(accent))
        .into()
    });
    let swatches = Row::with_children(swatches)
        .spacing(kit.px(space::SMALL))
        .wrap();
    let swatches = setting(kit, "Accent", swatches).help(
        "Marks what is chosen, where the keyboard is, and what is going on.",
    );
    let usual = is_near(&now, &AccentColorConfig::default());
    let undo = || theme(ThemeMessage::ResetToDefault);
    let swatches = changed(swatches, (!usual).then(undo));

    // Every rail shows the colors that it leads to.
    let mix = |name: &'static str,
               help: &'static str,
               amount: f32,
               most: f32,
               unit: &'static str,
               with: fn(AccentColorConfig, f32) -> AccentColorConfig|
     -> Setting<'a, UiMessage> {
        let rail = slider(kit, 0.0..=most, amount, move |amount| {
            choose(with(now, amount))
        })
        .shows(move |amount| with(now, amount).primary_color())
        .id(format!("accent:{name}"));
        let rail = measured(kit, rail, format!("{amount:.0}{unit}"));
        setting(kit, name, rail).help(help).plain()
    };
    [
        swatches.into(),
        mix(
            "Any other color",
            "Its place on the color wheel.",
            now.primary_hue,
            359.0,
            "°",
            |accent, primary_hue| AccentColorConfig {
                primary_hue,
                ..accent
            },
        )
        .aside(code(kit, now.primary_color()))
        .into(),
        mix(
            "How strong",
            "Strong ones draw the eye away from posters.",
            now.primary_saturation,
            100.0,
            "%",
            |accent, primary_saturation| AccentColorConfig {
                primary_saturation,
                ..accent
            },
        )
        .into(),
        mix(
            "How light",
            "Dark ones are hard to see on the panels.",
            now.lightness,
            100.0,
            "%",
            |accent, lightness| AccentColorConfig {
                lightness,
                ..accent
            },
        )
        .into(),
    ]
}

/// The accent as other programs write it. A press copies it.
fn code<'a>(kit: &Kit, accent: Color) -> Element<'a, UiMessage> {
    let value = accent.to_string();
    let content = Row::new()
        .push(icon(kit, Icon::Copy).size(12.0))
        .push(label(kit, value.clone()).size(Type::Small))
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let kit = *kit;
    let copy = press(&kit, content, move |status| {
        let ink = if status.hovered { Ink::Text } else { Ink::Soft };
        Paint::none().text(kit.ink(ink))
    })
    .named(format!("Copy {value}"))
    .padding(kit.pad(4.0, 0.0))
    .id("accent-code")
    .on_press(SettingsUiMessage::CopyAccent.into());
    tip(&kit, copy, "Copy").into()
}

/// Whether two accents look the same.
fn is_near(one: &AccentColorConfig, other: &AccentColorConfig) -> bool {
    let [one, other] = [one, other].map(|one| one.primary_color());
    let far = |one: f32, other: f32| (one - other).abs() > 0.012;
    !(far(one.r, other.r) || far(one.g, other.g) || far(one.b, other.b))
}

/// The pattern behind most pages: how it looks, its color, and another one.
fn background<'a>(
    background: &'a Background,
    kit: &Kit,
) -> [Element<'a, UiMessage>; 3] {
    let candidate = background.candidate.as_ref();
    let new = candidate.and_then(|candidate| candidate.pair.as_ref());
    let name = if new.is_some() { "Now" } else { "As it is" };
    let pictures = Row::new()
        .push(picture(kit, name, &background.selected))
        .push(new.map(|new| picture(kit, "The new one", new)))
        .spacing(kit.px(space::EDGE))
        .wrap();
    let pictures = surface(Paint::none(), pictures)
        .width(Length::Fill)
        .padding(kit.pad(18.0, space::EDGE));

    let color = slider(kit, 0.0..=359.0, background.hue_degrees(), |hue| {
        Message::SetHue(turn(hue)).ui()
    })
    .rest(BLUE)
    .shows(|hue| hsl(hue, 0.45, 0.6))
    .disabled(!background.editable())
    .id("appearance-background-color");
    let degrees = format!("{:.0}°", background.hue_degrees());
    let color = measured(kit, color, degrees);
    let wrong = background.color_error.as_deref();
    let color = setting(kit, "Color", color)
        .help(wrong.unwrap_or("The pattern stays as it is."));
    let undo = (background.hue.turn != 0 && background.editable())
        .then(|| Message::SetHue(0).ui());
    let color = changed(color, undo);

    let mut said = saying(background).to_owned();
    if !matches!(background.phase, Phase::Uncertain | Phase::Checking)
        && let Some(error) = &background.error
    {
        said = format!("{said} {error}");
    }
    let steps = Row::with_children(steps(background, kit))
        .spacing(kit.px(space::SMALL))
        .wrap();
    let pattern = setting(kit, "Pattern", steps).help(said).plain();
    [pictures.into(), color.into(), pattern.into()]
}

fn picture<'a>(
    kit: &Kit,
    name: &'a str,
    pair: &Pair,
) -> Element<'a, UiMessage> {
    let picture = image(pair.normal.clone())
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(ContentFit::Cover);
    let picture = surface(Paint::none(), picture)
        .width(kit.px(288.0))
        .height(kit.px(192.0))
        .padding(1.0)
        .outline(tone::seam_strong());
    Column::new()
        .push(label(kit, name).size(Type::Small).ink(Ink::Dim))
        .push(picture)
        .spacing(kit.px(space::TINY))
        .into()
}

/// How things are with the pattern.
fn saying(background: &Background) -> &'static str {
    if !background.loaded {
        return if background.error.is_some() {
            "The one you kept could not be read, so this is the first one. \
             Open the app again to try once more."
        } else {
            "The one you kept is on its way."
        };
    }
    match background.phase {
        Phase::Idle => "The app draws it by itself, and never the same twice.",
        Phase::Generating => "Another one is being drawn. Yours stays.",
        Phase::Coloring => "It gets its new color.",
        Phase::Ready => {
            "Take the new one, or keep yours. The color can still change."
        }
        Phase::GenerationError => "No new one came of it. Yours stays.",
        Phase::Applying => "The new one is being kept.",
        Phase::ApplyError => {
            "The new one could not be kept. Yours stays until it is."
        }
        Phase::Uncertain => {
            "Nobody can say yet which one was kept. Try again to find out."
        }
        Phase::Checking => "Looking which one was kept.",
    }
}

/// What can be done about the pattern now.
fn steps<'a>(
    background: &Background,
    kit: &Kit,
) -> Vec<Element<'a, UiMessage>> {
    let take = || {
        action(kit, "Use it")
            .lead()
            .busy(background.phase == Phase::Applying)
            .id("background-use")
            .on_press_maybe(background.can_use().then(|| Message::Use.ui()))
    };
    let keep = |word| {
        action(kit, word).id("background-cancel").on_press_maybe(
            background.can_cancel().then(|| Message::Cancel.ui()),
        )
    };
    let retry = || {
        let checking = background.phase == Phase::Checking;
        action(kit, "Try again")
            .busy(checking)
            .id("background-retry")
            .on_press(Message::Retry.ui())
    };
    match background.phase {
        Phase::Ready | Phase::Applying => {
            vec![take().into(), keep("Keep mine").into()]
        }
        Phase::Generating | Phase::Coloring
            if background.candidate.is_some() =>
        {
            vec![keep("Stop").into()]
        }
        Phase::GenerationError
        | Phase::ApplyError
        | Phase::Uncertain
        | Phase::Checking => {
            vec![retry().into(), keep("Keep mine").into()]
        }
        _ => vec![
            action(kit, "Draw another one")
                .id(REGENERATE_ID)
                .on_press_maybe(
                    background.editable().then(|| Message::Regenerate.ui()),
                )
                .into(),
        ],
    }
}

/// The hue of the first pattern.
const BLUE: f32 = 190.0;

/// How far a hue is turned away from blue, as the pattern stores it.
fn turn(hue: f32) -> u16 {
    let share = (hue - BLUE).rem_euclid(360.0) / 360.0;
    ((share * 65536.0).round() as u32 % 65536) as u16
}

fn hsl(hue: f32, saturation: f32, lightness: f32) -> Color {
    let hue = hue.rem_euclid(360.0) / 60.0;
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let base = lightness - chroma / 2.0;
    Color::from_rgb(r + base, g + base, b + base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::settings_ui::update::update_settings_ui;
    use iced::{Settings, Size, keyboard::key::Named};
    use iced_test::{Simulator, selector::id};

    #[tokio::test]
    async fn a_size_can_be_typed_and_counts_with_enter() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let sizes = [
            ("115", 1.15),
            // Too small, and no size at all.
            ("15", 1.15),
            ("large", 1.15),
            ("87,5 %", 0.875),
        ];
        for (typed, size) in sizes {
            let typed = SettingsUiMessage::ScaleTyped(typed.into());
            drop(update_settings_ui(&mut state, typed));
            let page = appearance(&state, &Kit::new(1.0));
            let window = Size::new(1000.0, 800.0);
            let mut ui =
                Simulator::with_size(Settings::default(), window, page);
            assert!(ui.click(id("display-scale-typed")).is_ok());
            ui.tap_key(Named::Enter);
            let said: Vec<_> = ui.into_messages().collect();
            for one in said {
                if let UiMessage::Settings(one) = one {
                    drop(update_settings_ui(&mut state, one));
                }
            }
            let now = state.domains.ui.state.scaling_context.user_scale;
            assert_eq!(percent(now), percent(size));
        }
        assert_eq!(state.domains.ui.state.scale_typed, None);
    }

    #[test]
    fn every_accent_to_pick_is_found_again_and_is_like_no_other() {
        for (name, color) in ACCENTS {
            let kept = AccentColorConfig::from(color);
            let like = |(other, color): &(&'static str, Color)| {
                is_near(&kept, &AccentColorConfig::from(*color))
                    .then_some(*other)
            };
            let found: Vec<_> = ACCENTS.iter().filter_map(like).collect();
            assert_eq!(found, [name]);
        }
        let usual = AccentColorConfig::default();
        assert!(is_near(&usual, &AccentColorConfig::from(ACCENTS[0].1)));
    }

    #[test]
    fn a_hue_is_stored_as_a_turn_away_from_blue() {
        assert_eq!(turn(BLUE), 0);
        // Violet and rose, as they were always stored.
        assert_eq!(turn(270.0), 14564);
        assert_eq!(turn(340.0), 27307);
        assert_eq!(turn(10.0), 32768);
    }

    #[test]
    fn hues_have_the_colors_of_their_names() {
        let [r, g, b, _] = hsl(0.0, 1.0, 0.5).into_rgba8();
        assert_eq!((r, g, b), (255, 0, 0));
        let [r, g, b, _] = hsl(240.0, 1.0, 0.5).into_rgba8();
        assert_eq!((r, g, b), (0, 0, 255));
        let [r, g, b, _] = hsl(359.9, 0.0, 0.4).into_rgba8();
        assert_eq!((r, g, b), (102, 102, 102));
    }
}
