//! Titles as the libraries show them: a poster, a name, and a line about it.

use super::{in_a_line, poster};
use crate::window::Window;
use ferrex_console::{
    desk::Message,
    origins::{Asked, Offer, Title},
};
use ferrex_player_kit::{
    Ink, Kit, Type,
    focus::{Walk, arrows},
    label,
    paint::Paint,
    press, space, surface,
};
use iced::{
    Element, Length, Padding, Size,
    widget::{Column, Row, Space, column},
};

/// A title on the page of a source.
pub(super) struct Card {
    name: String,
    poster: Option<String>,
    is_series: bool,
    note: String,
    /// What shows it in the catalogue, if that is of any use here.
    asks: Option<Asked>,
}

impl Card {
    /// One of a library.
    pub(super) fn of(one: &Title) -> Self {
        Self {
            name: one.title.clone(),
            poster: one.poster.clone(),
            is_series: one.series,
            note: one.year.map(|year| year.to_string()).unwrap_or_default(),
            asks: None,
        }
    }

    /// One that came from a source. Whoever presses it gets to see it in the
    /// catalogue.
    pub(super) fn brought(one: &Title) -> Self {
        Self {
            asks: Some(Asked::like(one)),
            ..Self::of(one)
        }
    }

    /// One of a catalogue, which leads there.
    pub(super) fn offered(one: &Offer) -> Self {
        Self {
            name: one.title.clone(),
            poster: one.cover.clone(),
            is_series: one.series,
            note: one.year.map(|year| year.to_string()).unwrap_or_default(),
            asks: Some(Asked::of(one)),
        }
    }

    /// Something else below its name than the year.
    pub(super) fn note(self, note: String) -> Self {
        Self { note, ..self }
    }
}

/// Where there is a wall, and how large everything on it is.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// How wide it is, with the air at its sides.
    pub room: f32,
    /// Whether the page is wide, where everything is a little larger.
    pub is_wide: bool,
    /// How many lines of titles there are at most, where more follows.
    pub lines: Option<usize>,
}

/// Several beside each other, on as many lines as they take.
///
/// Those that lead somewhere are one stop for Tab together. The arrow keys
/// lead from one to the next.
pub(super) fn wall<'a>(
    desk: &'a Window,
    kit: &Kit,
    cards: Vec<Card>,
    place: Place,
) -> Element<'a, Message> {
    let (least, gap, down) = match place.is_wide {
        true => (132.0, 16.0, 22.0),
        false => (92.0, 12.0, 18.0),
    };
    let (gap, edge) = (kit.px(gap), kit.px(space::EDGE));
    let room = place.room - 2.0 * edge;
    let many = in_a_line(room, kit.px(least), gap);
    // Whole pixels, so that no poster is blurred. What is left over goes into
    // the gaps, and the last poster still ends where everything else does.
    let wide = ((room + gap) / many as f32 - gap).floor().max(1.0);
    let begins = |at: usize| {
        let step = (room - wide) / many.saturating_sub(1).max(1) as f32;
        (at as f32 * step).round()
    };
    let shown = place.lines.map_or(cards.len(), |lines| lines * many);
    let mut cards = cards.into_iter().take(shown).enumerate();
    let mut rows = Vec::new();
    loop {
        let row: Vec<Element<'a, Message>> = cards
            .by_ref()
            .take(many)
            .flat_map(|(nth, one)| {
                let at = nth % many;
                let gap = (at > 0).then(|| {
                    let gap = begins(at) - begins(at - 1) - wide;
                    Space::new().width(gap).into()
                });
                let id = format!("card:{nth}:{}", one.name);
                gap.into_iter().chain([card(desk, kit, one, wide, id)])
            })
            .collect();
        if row.is_empty() {
            break;
        }
        rows.push(Row::with_children(row).into());
    }
    let rows = Column::with_children(rows).spacing(kit.px(down));
    let rows = arrows(Walk::Around(many), rows).one_stop();
    surface(Paint::none(), rows)
        .width(Length::Fill)
        .padding(Padding {
            top: kit.px(14.0),
            right: edge,
            bottom: kit.px(20.0),
            left: edge,
        })
        .into()
}

fn card<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: Card,
    wide: f32,
    id: String,
) -> Element<'a, Message> {
    let size = Size::new(wide, (wide * 1.5).round());
    let poster = poster(desk, kit, one.poster.as_deref(), one.is_series, size);
    let words = column![
        label(kit, one.name.clone())
            .size(Type::Small)
            .medium()
            .width(size.width),
        label(kit, one.note)
            .size(Type::Small)
            .ink(Ink::Dim)
            .width(size.width),
    ];
    let all = column![poster, words]
        .spacing(kit.px(7.0))
        .width(size.width);
    let Some(asked) = one.asks else {
        return all.into();
    };
    press(kit, all, |_| Paint::none())
        .named(one.name)
        .id(id)
        .on_press(Message::Offers(asked))
        .into()
}
