//! How the server plays a film, for the viewer: a few words where it converts
//! the film, all the details on request, and the sources and the qualities to
//! choose from.

use ferrex_client_core::playback::{
    FilmDetail, FilmQuality, FilmScale, FilmSource,
};
use iced::{
    Alignment, Border, Color, Element, Length, Theme,
    alignment::Horizontal,
    widget::{
        Space, Stack, button, column, container, pin, row, text, text::Wrapping,
    },
};

use super::theme;
use crate::{
    messages::PlayerMessage,
    ui_support::{Icon, icon_text_with_size},
};

/// The height of [`quality_scale`] at a scale of one.
pub const SCALE_HEIGHT: f32 = 74.0;
/// The height of [`source_heading`] at a scale of one.
pub const SOURCE_HEADING: f32 = 24.0;
/// The height of an entry of [`source_list`] with two lines, and its width.
pub const SOURCE_HEIGHT: f32 = 46.0;
pub const SOURCE_WIDTH: f32 = 480.0;
/// What a line with [`film_note`] adds to the title over it.
pub(crate) const NOTE_HEIGHT: f32 = 20.0;
/// What it leaves for Auto in front of the line.
const AUTO: f32 = 72.0;
/// Where the line is from the top.
const LINE: f32 = SCALE_HEIGHT / 2.0;

/// The word over [`source_list`].
pub fn source_heading(
    words: String,
    scale: f32,
) -> Element<'static, PlayerMessage> {
    let words = text(words).size(12.0 * scale).color(theme::quiet());
    container(words).height(SOURCE_HEADING * scale).into()
}

/// What can play the title, one below the other. A second line says how each
/// differs from the others, or why it cannot play now. `focus` is the file that
/// a remote control is on.
pub fn source_list(
    sources: &[FilmSource],
    couch: bool,
    focus: Option<&str>,
    scale: f32,
) -> Element<'static, PlayerMessage> {
    let entries = sources.iter().map(|one| {
        let plays = one.plays;
        let sign = icon_text_with_size(Icon::Check, 14.0 * scale);
        let sign = container(plays.then_some(sign)).width(14.0 * scale);
        let about = source_line(one);
        let about = (!about.is_empty())
            .then(|| text(about).size(12.0 * scale).color(theme::quiet()));
        let words = column![text(one.name.clone()).size(14.0 * scale)]
            .push(about)
            .spacing(2.0 * scale);
        // Large words take more than one line in a small window.
        let least = Space::new().height(SOURCE_HEIGHT * scale);
        let entry = row![least, sign, words]
            .spacing(8.0 * scale)
            .align_y(Alignment::Center);
        let focused = focus == Some(one.file.as_str());
        button(entry)
            .on_press(PlayerMessage::SourceSelected(one.file.clone()))
            .padding(0)
            .width(Length::Fill)
            .style(move |theme, status| {
                let mut style = theme::button_menu_item(theme, status);
                if plays {
                    style.text_color = theme::accent();
                }
                if plays && couch {
                    style.background = Some(theme::current().into());
                }
                if focused {
                    style.border.color = theme::accent();
                    style.border.width = 2.0 * scale;
                }
                style
            })
            .into()
    });
    column(entries).into()
}

/// `Director's cut, 1 h 56 min · 4K HDR · HEVC · 62 Mb/s`, unless there is a
/// reason why it cannot play now.
fn source_line(source: &FilmSource) -> String {
    if let Some(trouble) = &source.trouble {
        return trouble.clone();
    }
    let parts = [source.cut.as_deref(), Some(source.about.as_str())];
    let parts = parts.into_iter().flatten().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(" · ")
}

/// The qualities of a film along a line, few bits a second at the left. The
/// accent goes as far as the connection does. `focus` is where a remote
/// control is, if there is one.
pub fn quality_scale(
    film: &FilmScale,
    couch: bool,
    focus: Option<FilmQuality>,
    width: f32,
    scale: f32,
) -> Element<'static, PlayerMessage> {
    let start = AUTO * scale;
    let length = (width - start).max(1.0);
    let place = |at: u32| start + length * at as f32 / 1000.0;
    // No two steps are closer than this.
    let room = length * 0.155;
    let height = SCALE_HEIGHT * scale;
    let bar = |x: f32, (width, height): (f32, f32), color: Color| {
        let area = Space::new().width(width).height(height);
        let style = move |_: &Theme| container::Style {
            background: Some(color.into()),
            ..Default::default()
        };
        let bar = container(area).style(style);
        let y = LINE * scale - height / 2.0;
        Element::from(pin(bar).x(x).y(y))
    };
    let choice =
        |quality, label: Element<'static, PlayerMessage>, color, width| {
            let focused = focus == Some(quality);
            button(label)
                .on_press(PlayerMessage::QualitySelected(quality))
                .padding(0)
                .width(width)
                .height(height)
                .style(move |_, status| button::Style {
                    text_color: match status {
                        button::Status::Active => color,
                        _ => theme::accent_hover(),
                    },
                    border: Border {
                        color: theme::accent(),
                        width: if focused { 2.0 * scale } else { 0.0 },
                        ..Border::default()
                    },
                    ..Default::default()
                })
        };
    let name =
        |name: String| text(name).size(14.0 * scale).wrapping(Wrapping::None);

    let mut parts = vec![
        Space::new().width(width).height(height).into(),
        bar(start, (length, scale), Color::from_rgba(1.0, 1.0, 1.0, 0.4)),
    ];
    let reach = film.connection.as_ref().map(|connection| connection.at);
    if let Some(at) = reach {
        let carried = (place(at) - start, 3.0 * scale);
        parts.push(bar(start, carried, theme::accent()));
    }

    let automatic = film.chosen == FilmQuality::Auto;
    let color = if automatic {
        theme::accent()
    } else {
        Color::WHITE
    };
    let mut label = container(name("Auto".into())).center_y(Length::Fill);
    if couch {
        // The frame of the focus stays clear of the word.
        label = label.center_x(Length::Fill);
    }
    parts.push(
        choice(FilmQuality::Auto, label.into(), color, start * 0.75).into(),
    );

    // What the connection does not carry steps back.
    let (quiet_words, beyond_words) = (theme::quiet(), theme::off());
    for step in &film.steps {
        let marked = step.plays || step.quality == film.chosen;
        let beyond = reach.is_some_and(|reach| step.at > reach);
        let (color, quiet) = match (marked, beyond) {
            (true, _) => (theme::accent(), quiet_words),
            (_, true) => (beyond_words, beyond_words),
            _ => (Color::WHITE, quiet_words),
        };
        let x = place(step.at);
        let tick = if step.plays { (3.0, 15.0) } else { (1.0, 11.0) };
        let tick = (tick.0 * scale, tick.1 * scale);
        parts.push(bar(x - tick.0 / 2.0, tick, color));

        let title = match &step.about {
            Some(about) if room >= 130.0 * scale => {
                format!("{} · {about}", step.name)
            }
            _ => step.name.clone(),
        };
        let rate = step.rate.clone().unwrap_or_default();
        let unit = step.quality == FilmQuality::Original && !rate.is_empty();
        let rate = if unit { format!("{rate} Mb/s") } else { rate };
        let label = column![
            name(title),
            Space::new().height(18.0 * scale),
            text(rate).size(12.0 * scale).color(quiet),
        ]
        .width(Length::Fill)
        .align_x(Alignment::Center);
        let label =
            container(label).padding(iced::Padding::ZERO.top(10.0 * scale));
        let step = choice(step.quality, label.into(), color, room);
        parts.push(pin(step).x(x - room / 2.0).into());
    }

    if let Some(connection) = &film.connection {
        let icon = icon_text_with_size(Icon::Wifi, 13.0 * scale);
        let icon = icon.color(theme::accent());
        let y = 46.0 * scale;
        parts.push(match connection.label_at {
            Some(at) => {
                let rate = &connection.rate;
                let rate = if room >= 110.0 * scale {
                    format!("{rate} here")
                } else {
                    rate.clone()
                };
                let rate = text(rate)
                    .size(12.0 * scale)
                    .wrapping(Wrapping::None)
                    .color(theme::accent());
                let label = row![icon, rate]
                    .spacing(5.0 * scale)
                    .align_y(Alignment::Center);
                let label =
                    container(label).width(room).align_x(Horizontal::Center);
                pin(label).x(place(at) - room / 2.0).y(y).into()
            }
            None => pin(icon).x(place(1000) - 13.0 * scale).y(y).into(),
        });
    }
    Stack::with_children(parts)
        .width(width)
        .height(height)
        .into()
}

/// A few words that say what the server makes of the film.
pub fn film_note(note: &str, size: f32) -> Element<'_, PlayerMessage> {
    row![
        icon_text_with_size(Icon::RefreshCw, size).color(theme::quiet()),
        text(note).size(size).color(theme::quiet()),
    ]
    .spacing(size * 0.6)
    .align_y(Alignment::Center)
    .into()
}

/// One line for each thing there is to know about what plays.
pub fn film_details(
    details: Vec<FilmDetail>,
    scale: f32,
) -> Element<'static, PlayerMessage> {
    let lines = details.into_iter().map(|one| {
        row![
            text(one.label)
                .size(13.0 * scale)
                .width(76.0 * scale)
                .style(theme::text_muted),
            text(one.value)
                .size(13.0 * scale)
                .width(Length::Fill)
                .style(theme::text_bright),
        ]
        .into()
    });
    column(lines).spacing(7.0 * scale).into()
}
