//! How the app looks: its size, its colors and what is behind the pages.

use super::{changed, measured};
use crate::{
    domains::{
        settings::{
            sections::theme::{Look, ThemeMessage},
            shared_look,
        },
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    infra::{
        design_tokens::ScalePreset,
        shader_widgets::wallpaper::wallpaper,
        wallpaper::{Message, share},
    },
    state::State,
};
use ferrex_core::player_prelude::UserScale;
use ferrex_design::palette::{Colors, Pairing, Palette, Rgb, Seed};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar,
    color::mix,
    ends, field, icon, joined, label,
    paint::{Mark, Paint, Side},
    press,
    press::Status,
    prose, sample, segments, setting, slider, space, statement, surface, tip,
    tone, wheel,
};
use iced::{
    Alignment, Color, Element, Length,
    widget::{Column, Row, Space, Stack},
};
use std::{ops::RangeInclusive, sync::LazyLock};

pub(in super::super) fn appearance<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let rows = Column::new()
        .push(
            statement(kit, "Appearance")
                .note(shared_look::reach(state), Ink::Dim),
        )
        .extend(size(state, kit))
        .extend(colors(state, kit))
        .extend(background(state, kit));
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
        let cell = press(&kit, content, tile(kit, chosen))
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

/// The paint of something to pick, one of several that touch.
fn tile(kit: Kit, chosen: bool) -> impl Fn(Status) -> Paint {
    move |status| Paint {
        fill: Some(if chosen {
            tone::selected()
        } else if status.hovered {
            tone::hover()
        } else {
            tone::track()
        }),
        mark: chosen.then(|| Mark::new(Side::Bottom, kit.px(3.0), kit.mark())),
        text: Some(kit.ink(Ink::Soft)),
        ..Paint::default()
    }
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

/// A set to start from: its name, what somebody would have chosen for it, and
/// what comes of that.
type Set = (&'static str, Colors, Palette);

/// How many sets lie side by side.
const SETS_IN_A_ROW: usize = 5;

static SETS: LazyLock<[Set; 10]> = LazyLock::new(|| {
    let set = |name, seed, pairing| {
        let seed = Rgb::hex(seed).into();
        let colors = Colors {
            seed,
            pairing,
            ..Colors::default()
        };
        (name, colors)
    };
    [
        ("Sea", Colors::default()),
        set("Sky", 0x8ab8e6, Pairing::Opposite),
        set("Indigo", 0x8f9df0, Pairing::Split),
        set("Violet", 0xb9a7e8, Pairing::Opposite),
        set("Rose", 0xe3a0bc, Pairing::Opposite),
        set("Coral", 0xf0957d, Pairing::Opposite),
        set("Sand", 0xd6c089, Pairing::Opposite),
        set("Leaf", 0x9ccb8f, Pairing::Opposite),
        set("Mint", 0x79d0a5, Pairing::Three),
        set("Stone", 0xb5bdc4, Pairing::Alone),
    ]
    .map(|(name, colors)| (name, colors, colors.into()))
});

/// How light a seed may be, in percent. Darker ones could not be told from the
/// panels, and lighter ones not from white.
const LIGHT: RangeInclusive<f32> = 35.0..=95.0;

/// One color that somebody picks, and everything that follows from it.
fn colors<'a>(state: &State, kit: &Kit) -> [Element<'a, UiMessage>; 6] {
    let now = state.domains.settings.theme.colors;
    let head = bar(kit, "Colors")
        .note("Pick one, and all others are made to go with it")
        .action((!is_usual(now)).then(|| {
            action(kit, "Back to the usual ones")
                .icon(Icon::RotateCcw)
                .id("colors-usual")
                .on_press(choose(Colors::default()))
        }));

    let light = slider(kit, LIGHT, now.seed.light, move |light| {
        try_out(with_light(now, light))
    })
    .rest(Seed::SEA.light)
    .shows(move |light| shown(with_light(now, light).seed.color()))
    .on_release(theme(ThemeMessage::Keep))
    .id("colors-light");
    let light = measured(kit, light, format!("{:.0}%", now.seed.light));
    let light = setting(kit, "How light", light)
        .help("Dark ones are hard to see on the panels.")
        .plain();

    let with_panels = move |panels| Colors { panels, ..now };
    let [gray, deep] = [0.0, Colors::MOST_PANELS]
        .map(|panels| shown(Palette::from(with_panels(panels)).pressed));
    let panels = 0.0..=Colors::MOST_PANELS;
    let panels = slider(kit, panels, now.panels, move |panels| {
        try_out(with_panels(panels.round()))
    })
    .rest(100.0)
    .shows(move |panels| mix(gray, deep, panels / Colors::MOST_PANELS))
    .on_release(theme(ThemeMessage::Keep))
    .id("colors-panels");
    let panels = measured(kit, panels, format!("{:.0}%", now.panels));
    let panels = setting(kit, "Panels", panels)
        .help("How much of the color they take. Without any they are gray.");
    let undo = (now.panels != 100.0).then(|| choose(with_panels(100.0)));
    let panels = changed(panels, undo);

    [
        head.into(),
        sets(kit, now),
        on_the_wheel(kit, now),
        light.into(),
        code(state, kit, now),
        panels.into(),
    ]
}

fn choose(colors: Colors) -> UiMessage {
    theme(ThemeMessage::Choose(colors))
}

/// Shows colors at once. They are kept when the pointer lets go.
fn try_out(colors: Colors) -> UiMessage {
    theme(ThemeMessage::Try(colors))
}

fn with_light(colors: Colors, light: f32) -> Colors {
    let seed = Seed {
        light,
        ..colors.seed
    };
    Colors { seed, ..colors }
}

fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

fn is_usual(colors: Colors) -> bool {
    is_near(colors, Colors::default()) && colors.panels == 100.0
}

/// Whether two choices look the same, no matter how much the panels take.
fn is_near(one: Colors, other: Colors) -> bool {
    let [seed, its] = [one, other].map(|colors| colors.seed.color().0);
    let far = |(one, other): (u8, u8)| one.abs_diff(other) > 2;
    one.pairing == other.pairing && !seed.into_iter().zip(its).any(far)
}

/// Sets that look good as they are. Each one is shown as the app would be.
fn sets<'a>(kit: &Kit, now: Colors) -> Element<'a, UiMessage> {
    let cell = |(name, colors, palette): &Set| {
        let chosen = is_near(now, *colors);
        let kit = kit.lit(chosen);
        let ink = if chosen { Ink::Text } else { Ink::Soft };
        let content = Column::new()
            .push(sample(&kit, *palette, 66.0))
            .push(label(&kit, *name).size(Type::Small).ink(ink))
            .spacing(kit.px(space::TINY))
            .align_x(Alignment::Center);
        let colors = Colors {
            panels: now.panels,
            ..*colors
        };
        press(&kit, content, tile(kit, chosen))
            .width(Length::Fill)
            .padding(kit.pad(8.0, 8.0))
            .named(*name)
            .id(format!("colors-set-{name}"))
            .on_press(choose(colors))
            .into()
    };
    tiles(kit, SETS_IN_A_ROW, SETS.iter().map(cell))
}

/// Things to pick, so many side by side, with a line around each of them.
fn tiles<'a>(
    kit: &Kit,
    side_by_side: usize,
    cells: impl Iterator<Item = Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let line = tone::seam_strong();
    let mut cells = cells.peekable();
    let mut rows = Column::new();
    while cells.peek().is_some() {
        let row = joined(cells.by_ref().take(side_by_side)).line(line);
        let row = surface(Paint::none(), row.even()).width(Length::Fill);
        let last = cells.peek().is_none();
        rows = rows.push(if last {
            row
        } else {
            row.edge(Side::Bottom, line)
        });
    }
    framed(kit, rows)
}

/// Puts a line around something, and a margin that leaves room for the bar
/// which scrolls the page.
fn framed<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let frame = surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(1.0)
        .outline(tone::seam_strong());
    surface(Paint::none(), frame)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE))
        .into()
}

/// How the others are chosen: a word for it, and what comes of it.
fn paired(pairing: Pairing) -> [&'static str; 2] {
    match pairing {
        Pairing::Alone => ["One color", "Everything in shades of the one."],
        Pairing::Neighbors => {
            ["Neighbors", "The two that lie beside it. They look calm."]
        }
        Pairing::Opposite => [
            "Opposite",
            "The one across. Each makes the other stand out.",
        ],
        Pairing::Split => {
            ["Split", "The two beside the one across. They clash less."]
        }
        Pairing::Three => {
            ["Three", "Three as far apart as can be. They look lively."]
        }
    }
}

/// The wheel with the color that somebody picked, and beside it which ones go
/// with it and what each of them is for.
fn on_the_wheel<'a>(kit: &Kit, now: Colors) -> Element<'a, UiMessage> {
    let disc = wheel(kit, now, try_out)
        .on_release(theme(ThemeMessage::Keep))
        .id("colors-wheel");

    let words = Pairing::ALL.map(|pairing| (pairing, paired(pairing)[0]));
    let pairings = segments(kit, words, &now.pairing, move |pairing| {
        choose(Colors { pairing, ..now })
    })
    .fill()
    .id("colors-pairing");
    let about = prose(kit, paired(now.pairing)[1], Type::Small, Ink::Dim);
    let pairings = Column::new()
        .push(pairings)
        .push(about)
        .spacing(kit.px(space::SMALL));

    let palette = Palette::from(now);
    let parts = [
        ("What is chosen", palette.first),
        ("The main button", palette.second),
        ("Sliders and progress", palette.third),
    ];
    let parts = parts.map(|(name, color)| part(kit, name, color));
    let parts = joined(parts).line(tone::seam_strong()).around().even();
    let surprise = action(kit, "Surprise me")
        .icon(Icon::Dices)
        .id("colors-surprise")
        .on_press(choose(now.another()));

    let beside = Column::new()
        .push(pairings)
        .push(parts)
        .push(surprise)
        .spacing(kit.px(space::GAP))
        .width(Length::Fill);
    let block = ends(disc, beside)
        .leads()
        .gap(kit.px(space::EDGE))
        .keep(kit.px(340.0))
        .wraps();
    surface(Paint::none(), block)
        .width(Length::Fill)
        .padding(kit.pad(18.0, space::EDGE))
        .into()
}

/// One of the colors, and what it is for. A press copies it.
fn part<'a>(
    kit: &Kit,
    name: &'static str,
    color: Rgb,
) -> Element<'a, UiMessage> {
    let code = color.to_string();
    let field = surface(Paint::fill(shown(color)), Space::new())
        .width(Length::Fill)
        .height(kit.px(40.0));
    let copied = Row::new()
        .push(icon(kit, Icon::Copy).size(12.0))
        .push(label(kit, code.clone()).size(Type::Small))
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let words = Column::new()
        .push(label(kit, name).size(Type::Small).ink(Ink::Text).fill())
        .push(copied);
    let words = surface(Paint::none(), words)
        .width(Length::Fill)
        .padding(kit.pad(8.0, 10.0));
    let content = Column::new().push(field).push(words);
    let cell = press(kit, content, tile(*kit, false))
        .width(Length::Fill)
        .named(format!("Copy {code}"))
        .id(format!("colors-copy:{name}"))
        .on_press(SettingsUiMessage::CopyColor(color).into());
    tip(kit, cell, "Copy").into()
}

/// The seed as other programs write it, to read or to type.
fn code<'a>(state: &State, kit: &Kit, now: Colors) -> Element<'a, UiMessage> {
    let typed = state.domains.ui.state.color_typed.as_deref();
    let entered = typed.and_then(Rgb::read);
    let words =
        typed.map_or_else(|| now.seed.color().to_string(), str::to_owned);
    let input = field::text(kit, words)
        .id("colors-code")
        .on_input(|typed| SettingsUiMessage::ColorTyped(typed).into());
    let input = match entered {
        Some(color) => {
            let seed = color.into();
            input.on_submit(choose(Colors { seed, ..now }))
        }
        None => input,
    };
    let help = match (typed, entered) {
        (None, _) => "To use one from somewhere else.",
        (_, None) => "It has six digits, such as #85c6c8.",
        (_, Some(_)) => "It counts when you press Enter.",
    };
    setting(kit, "Color code", input).help(help).plain().into()
}

/// How many wallpapers lie side by side.
const WALLPAPERS_IN_A_ROW: usize = 3;

/// What is behind the pages: the one of now, and others to take instead.
fn background<'a>(state: &State, kit: &Kit) -> [Element<'a, UiMessage>; 5] {
    let Look {
        wallpaper: now,
        wallpaper_shows: shows,
        ..
    } = state.domains.settings.theme;
    let usual = Look::default();
    let head = bar(kit, "Background")
        .note("Behind Home, Browse, Collections, Channels and Search")
        .action((now != usual.wallpaper).then(|| {
            action(kit, "Back to the usual one")
                .icon(Icon::RotateCcw)
                .id("wallpaper-usual")
                .on_press(theme(ThemeMessage::Wallpaper(usual.wallpaper)))
        }));

    let more = slider(kit, 0.0..=100.0, shows, |shows| {
        theme(ThemeMessage::WallpaperShows(shows.round()))
    })
    .rest(usual.wallpaper_shows)
    .on_release(theme(ThemeMessage::Keep))
    .id("wallpaper-shows");
    let more = measured(kit, more, format!("{shows:.0}%"));
    let more = setting(kit, "How much it shows", more)
        .help("With less of it, words are easier to read.")
        .plain();

    let offers = state.wallpapers.offers(now).into_iter().enumerate();
    let offers =
        offers.map(|(at, number)| wallpaper_tile(state, kit, at + 1, number));
    let offers = tiles(kit, WALLPAPERS_IN_A_ROW, offers);
    let others = action(kit, "Draw others")
        .icon(Icon::Dices)
        .id("wallpaper-others")
        .on_press(SettingsUiMessage::Wallpaper(Message::Others).into());
    let others = setting(kit, "Other ones", others)
        .help("The app paints them in the colors above.")
        .plain();
    let look = framed(kit, behind_words(state, kit));
    [head.into(), look, more.into(), offers, others.into()]
}

/// The wallpaper of now as strong as it is behind the pages, with words in
/// front of it. The panels here cover the one behind this page.
fn behind_words<'a>(state: &State, kit: &Kit) -> Element<'a, UiMessage> {
    let picture = match state.wallpapers.behind() {
        Some(painted) => wallpaper(painted.clone(), share(state)),
        None => Space::new().into(),
    };
    let picture = surface(Paint::fill(tone::canvas()), picture)
        .width(Length::Fill)
        .height(kit.px(200.0));
    let small = "Small words like these are the first to get lost.";
    let words = Column::new()
        .push(
            label(kit, "This is how it looks")
                .size(Type::Title)
                .strong(),
        )
        .push(label(kit, "Names and text stand in front.").ink(Ink::Soft))
        .push(label(kit, small).size(Type::Small).ink(Ink::Dim))
        .spacing(kit.px(space::TINY));
    let words = surface(Paint::none(), words)
        .fill()
        .padding(kit.px(space::EDGE))
        .align_y(Alignment::End);
    Stack::new().push(picture).push(words).into()
}

/// One of the wallpapers. It is small, so it has to show well, however much of
/// it there is behind the pages.
fn wallpaper_tile<'a>(
    state: &State,
    kit: &Kit,
    at: usize,
    number: u32,
) -> Element<'a, UiMessage> {
    let chosen = number == state.domains.settings.theme.wallpaper;
    let kit = kit.lit(chosen);
    let picture = match state.wallpapers.small(number) {
        Some(painted) => wallpaper(painted.clone(), share(state).max(0.7)),
        None => Space::new().into(),
    };
    let picture = surface(Paint::fill(tone::well()), picture)
        .width(Length::Fill)
        .height(kit.px(150.0));
    press(&kit, picture, tile(kit, chosen))
        .width(Length::Fill)
        .padding(kit.pad(8.0, 8.0))
        .named(format!("Background {at}"))
        .id(format!("wallpaper-{at}"))
        .on_press(theme(ThemeMessage::Wallpaper(number)))
        .into()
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
    fn every_set_is_found_again_and_is_like_no_other() {
        for (name, colors, palette) in SETS.iter() {
            // As it comes back from the file, and with other panels.
            let kept = serde_json::to_string(colors).unwrap();
            let kept: Colors = serde_json::from_str(&kept).unwrap();
            assert_eq!(Palette::from(kept), *palette);
            let kept = Colors {
                panels: 40.0,
                ..kept
            };
            let like = SETS.iter().filter(|set| is_near(kept, set.1));
            let found: Vec<_> = like.map(|set| set.0).collect();
            assert_eq!(found, [*name]);
        }
        assert!(is_usual(SETS[0].1));
    }
}
