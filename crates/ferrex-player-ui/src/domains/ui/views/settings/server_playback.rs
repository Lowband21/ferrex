//! Who watches what on the server, what it converts films with, and the few
//! limits: plain rows, the most important ones first.

use crate::{
    common::ui_utils::icon_text_with_size,
    domains::{
        settings::{server_playback::Message, workspace},
        ui::{
            messages::UiMessage,
            settings_ui::SettingsUiMessage,
            theme::{MediaServerTheme, design_accent},
            widgets::{
                keyboard_action::keyboard_action_with_id,
                pick_list_scope::dismiss_on_escape,
            },
        },
    },
    infra::design_tokens::SizeProvider,
    state::State,
};
use ferrex_core::api::types::playback::{
    ConversionLimits, ConverterStatus, PlaybackActivity, Watching,
};
use ferrex_model::playback::{names, plan::Quality};
use iced::{
    Alignment, Background, Color, Element, Length, Padding,
    widget::{
        Row, button, column, container, pick_list, rich_text, row, rule, span,
        stack, text, toggler,
    },
};
use lucide_icons::Icon;
use std::fmt;

const LINE: Color = Color::from_rgb8(28, 42, 51);
const PLAIN: Color = MediaServerTheme::TEXT_PRIMARY;
const SOFT: Color = MediaServerTheme::TEXT_SUBDUED;
const WARNING: Color = Color::from_rgb8(255, 176, 103);

/// Below this many units a row would have too many columns.
const WIDE: f32 = 1080.0;

pub(super) const MAX_WIDTH: f32 = 1142.0;

fn send(message: Message) -> UiMessage {
    let message = workspace::Message::Playback(message);
    SettingsUiMessage::Workspace(message).into()
}

pub(super) fn view<'a>(
    state: &'a State,
    now: &'a PlaybackActivity,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let size = state.window_size;
    let wide = sizes.viewport(size.width, size.height).design_width >= WIDE;
    let watching: Vec<_> = if now.watching.is_empty() {
        vec![words(sizes, "Nobody is watching.", SOFT).into()]
    } else {
        let row = if wide { watching } else { watching_narrow };
        now.watching.iter().map(|one| row(sizes, one)).collect()
    };
    let converters = now.converters.iter().map(|one| converter(sizes, one));
    column![
        section(
            sizes,
            "Watching now",
            Some(words(sizes, in_use(now), SOFT).into()),
            watching,
        ),
        section(
            sizes,
            "Converting with",
            Some(test_again(sizes, now)),
            converters.collect(),
        ),
        section(sizes, "Limits", None, limits(sizes, now)),
    ]
    .spacing(sizes.scale(24.0))
    .into()
}

fn in_use(now: &PlaybackActivity) -> String {
    let films = now.conversions;
    let limits = now.limits;
    if !now.converters.iter().any(|one| one.works) {
        return "Films cannot be converted".into();
    }
    match (limits.convert, limits.at_once) {
        (false, _) if films == 0 => "Films are not converted".into(),
        (false, _) if films == 1 => "1 film is still being converted".into(),
        (false, _) => format!("{films} films are still being converted"),
        (true, Some(most)) if most <= now.room => {
            format!("{films} of {most} conversions in use")
        }
        (true, _) => {
            format!("{films} of about {} conversions in use", now.room)
        }
    }
}

fn words<'a>(
    sizes: &SizeProvider,
    words: impl text::IntoFragment<'a>,
    color: Color,
) -> text::Text<'a> {
    text(words)
        .size(sizes.font.caption)
        .color(color)
        .shaping(text::Shaping::Advanced)
}

fn icon(
    sizes: &SizeProvider,
    icon: Icon,
    color: Color,
) -> Element<'static, UiMessage> {
    let icon = icon_text_with_size(icon, sizes.scale(17.0));
    icon.color(color).into()
}

fn section<'a>(
    sizes: &SizeProvider,
    title: &'static str,
    aside: Option<Element<'a, UiMessage>>,
    rows: Vec<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let title = words(sizes, title, SOFT)
        .font(super::heading())
        .width(Length::Fill);
    let title = row![title].push(aside).align_y(Alignment::Center);
    let below = Padding::ZERO.bottom(sizes.scale(8.0));
    let mut section = column![container(title).padding(below)];
    for row in rows {
        let line = rule::horizontal(1).style(|_| rule::Style {
            color: LINE,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        });
        let row = container(row)
            .padding([sizes.scale(9.0), 0.0])
            .width(Length::Fill);
        section = section.push(line).push(row);
    }
    section.into()
}

fn cells<'a, const N: usize>(
    sizes: &SizeProvider,
    cells: [(Element<'a, UiMessage>, Length); N],
) -> Row<'a, UiMessage> {
    let cells = cells
        .into_iter()
        .map(|(cell, width)| container(cell).width(width).into());
    Row::with_children(cells)
        .spacing(sizes.scale(14.0))
        .align_y(Alignment::Center)
}

fn watching<'a>(
    sizes: &SizeProvider,
    one: &'a Watching,
) -> Element<'a, UiMessage> {
    use Length::FillPortion as Share;
    let device = row![
        icon(sizes, device_icon(one), MediaServerTheme::TEXT_DIMMED),
        words(sizes, device(one), PLAIN),
    ]
    .spacing(sizes.scale(8.0))
    .align_y(Alignment::Center);
    let rate = container(rate(sizes, one)).align_right(Length::Fill);
    cells(
        sizes,
        [
            (device.into(), Share(4)),
            (words(sizes, &*one.user, PLAIN).into(), Share(2)),
            (title(sizes, one), Share(7)),
            (words(sizes, &*one.plays, plays_color(one)).into(), Share(3)),
            (words(sizes, why(one), SOFT).into(), Share(7)),
            (rate.into(), Length::Fixed(sizes.scale(76.0))),
        ],
    )
    .into()
}

fn watching_narrow<'a>(
    sizes: &SizeProvider,
    one: &'a Watching,
) -> Element<'a, UiMessage> {
    let who = format!("{} · {}", one.user, device(one));
    let why = why(one);
    let why = (!why.is_empty()).then(|| words(sizes, why, SOFT));
    let plays = words(sizes, &*one.plays, plays_color(one));
    let film = column![title(sizes, one), words(sizes, who, SOFT)].push(why);
    row![
        icon(sizes, device_icon(one), MediaServerTheme::TEXT_DIMMED),
        film.spacing(sizes.scale(2.0)).width(Length::Fill),
        column![plays, rate(sizes, one)]
            .spacing(sizes.scale(2.0))
            .align_x(Alignment::End),
    ]
    .spacing(sizes.scale(10.0))
    .into()
}

fn title<'a>(
    sizes: &SizeProvider,
    one: &'a Watching,
) -> Element<'a, UiMessage> {
    let place = place(one.position, one.duration);
    let place = place.map(|place| format!("  ·  {place}"));
    let parts: Vec<text::Span<'a, ()>> = vec![
        span(&*one.title).color(PLAIN),
        span(place.unwrap_or_default()).color(SOFT),
    ];
    rich_text(parts).size(sizes.font.caption).into()
}

fn rate<'a>(sizes: &SizeProvider, one: &Watching) -> text::Text<'a> {
    let rate = one.bit_rate.map(names::rate).unwrap_or_default();
    words(sizes, rate, PLAIN)
}

fn device(one: &Watching) -> &str {
    one.device.as_deref().unwrap_or("Unknown device")
}

fn device_icon(one: &Watching) -> Icon {
    let platform = one.platform.as_deref().unwrap_or_default();
    // A television signs in as any other Android device.
    if platform == "tvos" || device(one).to_lowercase().contains("tv") {
        Icon::Tv
    } else if matches!(platform, "android" | "ios") {
        Icon::Smartphone
    } else {
        Icon::Monitor
    }
}

fn plays_color(one: &Watching) -> Color {
    if one.converted { design_accent() } else { SOFT }
}

fn why(one: &Watching) -> String {
    let speed = one.speed.map(|speed| format!("{speed:.1}× speed"));
    let parts = one.why.clone().into_iter().chain(speed);
    parts.collect::<Vec<_>>().join(" · ")
}

/// `1:12 of 2:42`, in hours and minutes.
fn place(position: Option<f64>, duration: Option<f64>) -> Option<String> {
    let clock = |seconds: f64| {
        let minutes = (seconds.max(0.0) / 60.0) as u64;
        format!("{}:{:02}", minutes / 60, minutes % 60)
    };
    match (position.map(clock), duration.map(clock)) {
        (Some(position), Some(duration)) => {
            Some(format!("{position} of {duration}"))
        }
        (position, duration) => position.or(duration),
    }
}

fn converter<'a>(
    sizes: &SizeProvider,
    one: &'a ConverterStatus,
) -> Element<'a, UiMessage> {
    let mark = if one.works {
        icon(sizes, Icon::Check, design_accent())
    } else {
        icon(sizes, Icon::TriangleAlert, WARNING)
    };
    let name = row![mark, words(sizes, &*one.name, PLAIN)]
        .spacing(sizes.scale(7.0))
        .align_y(Alignment::Center);
    let color = if one.films > 0 { PLAIN } else { SOFT };
    let state = words(sizes, &*one.state, color).into();
    let about = words(sizes, &*one.about, SOFT);
    let about = if one.works {
        about.into()
    } else {
        let id = format!("server-playback-help-{}", one.name);
        let help = action(sizes, "Docs", Message::Help, id);
        row![about, help].spacing(sizes.scale(8.0)).wrap().into()
    };
    setting(sizes, name.into(), about, state)
}

/// A word that does something.
fn action<'a>(
    sizes: &SizeProvider,
    label: &'static str,
    message: Message,
    id: impl Into<iced::advanced::widget::Id>,
) -> Element<'a, UiMessage> {
    let press = send(message);
    let action = button(words(sizes, label, design_accent()))
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press(press.clone());
    keyboard_action_with_id(action, press, sizes.scale, id)
}

/// What it is, what there is to know about it, and what it is set to.
fn setting<'a>(
    sizes: &SizeProvider,
    name: Element<'a, UiMessage>,
    about: Element<'a, UiMessage>,
    value: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    cells(
        sizes,
        [
            (name, Length::Fixed(sizes.scale(220.0))),
            (about, Length::Fill),
            (value, Length::Shrink),
        ],
    )
    .into()
}

fn test_again<'a>(
    sizes: &SizeProvider,
    now: &PlaybackActivity,
) -> Element<'a, UiMessage> {
    // Both would be slower than they are.
    let label = match (now.testing, now.conversions) {
        (true, _) => "Testing…",
        (false, 0) => {
            let id = "server-playback-test";
            return action(sizes, "Test again", Message::TestAgain, id);
        }
        _ => "Test again when no film is converted",
    };
    words(sizes, label, SOFT).into()
}

fn limits<'a>(
    sizes: &SizeProvider,
    now: &PlaybackActivity,
) -> Vec<Element<'a, UiMessage>> {
    let limits = now.limits;
    let name = |name| words(sizes, name, PLAIN).into();
    let soft = |about: String| words(sizes, about, SOFT).into();
    let change = |limits| send(Message::Limit(limits));

    let turned = move |convert| change(ConversionLimits { convert, ..limits });
    let convert = toggler(limits.convert)
        .size(sizes.scale(16.0))
        .style(toggle_style)
        .on_toggle(turned);
    let id = "server-playback-convert";
    let other = turned(!limits.convert);
    let convert = keyboard_action_with_id(convert, other, sizes.scale, id);

    let room = now.room;
    let at_once = |films| AtOnce { films, room };
    let most = limits.at_once.unwrap_or(0).max(8);
    let choices = std::iter::once(None).chain((1..=most).map(Some));
    let choices = choices.map(at_once).collect::<Vec<_>>();
    let chosen = at_once(limits.at_once);
    let about = match limits.at_once {
        None => "By what this machine can do".to_owned(),
        Some(_) => format!("This machine can do about {room}"),
    };
    let films = choice(sizes, "at-once", choices, chosen, move |one| {
        let at_once = one.films;
        change(ConversionLimits { at_once, ..limits })
    });

    let choices = Quality::REDUCED.map(Largest).to_vec();
    let chosen = Largest(limits.largest);
    let largest = choice(
        sizes,
        "largest",
        choices,
        chosen,
        move |Largest(largest)| change(ConversionLimits { largest, ..limits }),
    );
    vec![
        setting(
            sizes,
            name("Convert films"),
            soft("Off: every app plays only what it can play as it is".into()),
            convert,
        ),
        setting(sizes, name("At the same time"), soft(about), films),
        setting(
            sizes,
            name("Largest picture"),
            soft("For converted films only".into()),
            largest,
        ),
    ]
}

/// Films converted at the same time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AtOnce {
    films: Option<u32>,
    /// How many the server manages by its own account.
    room: u32,
}

impl fmt::Display for AtOnce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.films, self.room) {
            (Some(films), _) => write!(f, "{films}"),
            (None, 0) => f.write_str("Automatic"),
            (None, room) => write!(f, "Automatic ({room})"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Largest(Quality);

impl fmt::Display for Largest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Quality::P2160 => "4K",
            Quality::P1080 => "1080p",
            Quality::P720 => "720p",
            Quality::P480 => "480p",
            Quality::Auto | Quality::Original => "Original",
        })
    }
}

fn choice<'a, T>(
    sizes: &SizeProvider,
    id: &'static str,
    choices: Vec<T>,
    chosen: T,
    choose: impl Fn(T) -> UiMessage + 'a,
) -> Element<'a, UiMessage>
where
    T: fmt::Display + Clone + PartialEq + 'a,
{
    // The list is as wide as its widest value and puts all of them at its
    // left. This one goes to its arrow at the right.
    let value = container(words(sizes, chosen.to_string(), PLAIN))
        .padding(Padding::ZERO.right(sizes.font.caption))
        .align_right(Length::Fill)
        .center_y(Length::Fill);
    let list = pick_list(choices, Some(chosen), choose)
        .text_size(sizes.font.caption)
        .padding(0)
        .style(|_, status| pick_list::Style {
            text_color: Color::TRANSPARENT,
            placeholder_color: Color::TRANSPARENT,
            handle_color: match status {
                pick_list::Status::Active => MediaServerTheme::TEXT_DIMMED,
                _ => design_accent(),
            },
            background: Background::Color(Color::TRANSPARENT),
            border: iced::Border::default(),
        });
    let list = dismiss_on_escape(format!("server-playback-{id}"), list);
    stack![list, value].into()
}

fn toggle_style(_: &iced::Theme, status: toggler::Status) -> toggler::Style {
    let on = match status {
        toggler::Status::Active { is_toggled }
        | toggler::Status::Hovered { is_toggled }
        | toggler::Status::Disabled { is_toggled } => is_toggled,
    };
    let (background, foreground) = if on {
        (design_accent(), MediaServerTheme::BACKGROUND)
    } else {
        (Color::TRANSPARENT, SOFT)
    };
    toggler::Style {
        background: background.into(),
        background_border_width: 1.0,
        background_border_color: if on { background } else { SOFT },
        foreground: foreground.into(),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: Some(0.0.into()),
        padding_ratio: 0.12,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_in_a_film_is_told_in_hours_and_minutes() {
        let told = |position, duration| place(position, duration).unwrap();
        assert_eq!(told(Some(4_325.0), Some(9_779.9)), "1:12 of 2:42");
        assert_eq!(told(None, Some(300.0)), "0:05");
        assert_eq!(place(None, None), None);
    }
}
