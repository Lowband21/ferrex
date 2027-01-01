//! What a source brings, what people watch from it, and how it is connected.

use super::{
    ALONG, LEAST, Parts, beside, columns, help, inline, instead, leaves, lines,
    middle, pane, piled, poster, stacked, tile, top,
    wall::{Card, Place, wall},
    why,
};
use crate::{pages::known, window::Window};
use ferrex_console::{
    clock::count,
    desk::Message,
    origins::{Asked, Only, Origin, Overview, Watched},
    sources::{
        Fate, Share,
        rules::heading,
        shown::{NOTHING_CAME, OFF},
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Shade, Type, action, attention, bar, empty, entry,
    focus::{Walk, arrows},
    footer, label,
    paint::{Edges, Paint, Side},
    prose, ruled, segments, space, surface, tip, tone,
};
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    widget::{Column, Row, Space, column, row},
};

const CONNECTION: &str = "Connection";

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    narrow: bool,
) -> Parts<'a, Message> {
    if desk.console.sources.is_fresh(one) {
        return super::rules::first(desk, kit, one, narrow);
    }
    let login = desk.login.as_ref();
    let below = login.map(|draft| super::form::tries(kit, draft));
    let work = move |kit: &Kit, room: Size| {
        let work = match one.fault().is_some() || !one.enabled {
            true => rests(desk, kit, one, room, narrow),
            false => works(desk, kit, one, room),
        };
        let more = narrow.then(|| follows(desk, kit, one));
        column![work].push(more).into()
    };
    let top = move |kit: &Kit, wide| top(desk, kit, one, wide);
    let main = middle(desk, kit, top, work, below);
    let along = (!narrow).then(|| {
        let known = connection(desk, kit, one);
        pane(kit, CONNECTION, known, Some(changes(desk, kit, one)))
    });
    Parts::new(main).inspector(ALONG, along)
}

/// The connection once more, at the end of the work, where there is no room
/// beside it.
fn follows<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Element<'a, Message> {
    let known = connection(desk, kit, one);
    inline(kit, CONNECTION, known, Some(changes(desk, kit, one)))
}

/// One that titles come from. An older server does not tell more than how
/// many.
fn works<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    room: Size,
) -> Element<'a, Message> {
    let overview = desk.console.sources.overview.as_ref();
    let sides = columns(kit, room.width).filter(|_| overview.is_some());
    let [left, right] = sides.unwrap_or([room.width; 2]);
    let is_wide = sides.is_some();
    let needs = one.needs();
    let needs = needs.map(|needs| decides(desk, kit, one, needs, is_wide));
    let offers = offers(desk, kit, one);
    match overview {
        Some(all) if is_wide => {
            let new = tile(newest(desk, kit, all, right, true), right);
            let used = watched(desk, kit, &all.watched, right, true);
            let used = tile(used, right);
            let offers = tile(offers, left);
            match needs {
                Some(needs) => {
                    let upper = beside(kit, [tile(needs, left), new]);
                    let last = beside(kit, [offers, used]);
                    lines(kit, room.height, Some(upper), last)
                }
                None => {
                    let side = piled(kit, new, used, right);
                    let all = beside(kit, [offers, side]);
                    lines(kit, room.height, None, all)
                }
            }
        }
        Some(all) => {
            let new = newest(desk, kit, all, room.width, false);
            let used = watched(desk, kit, &all.watched, room.width, false);
            stacked(needs.into_iter().chain([new, offers, used]))
        }
        None => stacked(needs.into_iter().chain([offers])),
    }
}

/// Titles that wait until somebody says which ones they are, and what helps
/// with that, where there is room for it.
fn decides<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
    (title, words): (String, &'static str),
    is_wide: bool,
) -> Element<'a, Message> {
    let id = one.id;
    let decide = action(kit, "Decide").lead().id("source:decide");
    let decide = decide.on_press(Message::Unclear(Some(id), None));
    let head = attention(kit, title, words).action(decide);
    let overview = desk.console.sources.overview.as_ref();
    let unclear = overview.map_or(&[][..], |all| &all.unclear);
    if !is_wide || unclear.is_empty() {
        return head.into();
    }
    let rows = unclear.iter().map(|offer| {
        let size = Size::new(kit.px(32.0), kit.px(48.0));
        let cover = offer.cover.as_deref();
        let row = entry(kit, offer.title.as_str())
            .lead(poster(desk, kit, cover, offer.series, size))
            .id(format!("doubt:{}", offer.id))
            .on_press(Message::Unclear(Some(id), Some(offer.id)));
        let row = match &offer.doubt {
            Some(doubt) => {
                let (fits, by) = doubt.hint();
                let why = doubt.say(offer.series);
                row.detail(why, Ink::Dim).counted(fits, by)
            }
            None => row,
        };
        row.into()
    });
    let more = one.titles.unclear() - unclear.len() as i64;
    let more = (more > 0).then(|| help(kit, format!("{more} more"), Ink::Dim));
    column![head, Column::with_children(rows)].push(more).into()
}

/// What has come into the libraries from it.
fn newest<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &'a Overview,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let head = bar(kit, "Newest from here").note(all.came()).whole();
    if all.newest.is_empty() {
        return column![head, help(kit, NOTHING_CAME, Ink::Dim)].into();
    }
    let series = all.newest.first().is_some_and(|one| one.series);
    let every = Asked {
        only: Some(Only::Taken),
        ..Asked::newest(series)
    };
    let every = action(kit, "Show all")
        .id("source:newest")
        .on_press(Message::Offers(every));
    let cards = all.newest.iter().map(Card::brought);
    let place = Place {
        room,
        is_wide,
        lines: Some(if is_wide { 2 } else { 1 }),
    };
    let wall = wall(desk, kit, cards.collect(), place);
    column![head.action(every), wall].into()
}

/// What it has, section by section, and how much of that is taken.
fn offers<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let series = sources.series;
    let head = bar(kit, "What it offers");
    let head = if sources.has_both() {
        let kinds = [false, true].map(|series| {
            let (all, ..) = one.titles.of(series);
            (series, format!("{} {}", heading(series), counted(all)))
        });
        let kinds = segments(kit, kinds, &series, Message::ShowSeries);
        head.trail(kinds.id("source:kinds"))
    } else {
        head
    };
    let shares = sources.shares().into_iter().enumerate();
    let shares = shares.map(|(at, one)| {
        let row = section(kit, series, one);
        if at == 0 { row.first() } else { row }.into()
    });
    let legend = sources.fates().into_iter().map(|(fate, name, some)| {
        let paint = match fate {
            Fate::Here => Paint::fill(kit.amount()),
            Fate::Soon => Paint::fill(kit.shade(Shade::Strong)),
            Fate::Unclear => Paint::fill(kit.ink(Ink::Attention)),
            Fate::Out => Paint::well().edges(Edges::all(tone::seam_strong())),
        };
        let side = kit.px(9.0);
        row![
            surface(paint, Space::new()).width(side).height(side),
            label(kit, name).size(Type::Small).ink(Ink::Soft),
            label(kit, some).size(Type::Small).ink(Ink::Dim),
        ]
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center)
        .into()
    });
    let legend = Row::with_children(legend)
        .spacing(kit.px(space::EDGE))
        .wrap();
    let legend = surface(Paint::none(), legend)
        .width(Length::Fill)
        .padding(Padding {
            top: kit.px(10.0),
            right: kit.px(space::EDGE),
            bottom: kit.px(14.0),
            left: kit.px(space::EDGE),
        })
        .edge(Side::Top, tone::seam());
    column![head, Column::with_children(shares), legend].into()
}

fn section<'a>(
    kit: &Kit,
    series: bool,
    one: Share,
) -> ferrex_player_kit::row::Ruled<'a, Message> {
    let open = Asked {
        section: Some(one.key.clone()),
        ..Asked::newest(series)
    };
    let id = format!("section:{}", one.key);
    let name = label(kit, one.name).size(Type::Small);
    let name = match one.has > 0.0 {
        true => name.medium().ink(Ink::Text),
        false => name.ink(Ink::Soft),
    };
    let all = match &one.taken {
        Some(_) => format!("of {}", one.all),
        None => one.all,
    };
    let some = one
        .taken
        .map(|some| label(kit, some).size(Type::Small).strong().ink(Ink::Text));
    let some = Row::new()
        .push(some)
        .push(label(kit, all).size(Type::Small).ink(Ink::Dim))
        .spacing(kit.px(space::TINY));
    let some = surface(Paint::none(), some)
        .width(kit.px(112.0))
        .align_x(Alignment::End);
    let meter = meter(
        kit,
        &[
            (one.has, kit.amount()),
            (one.soon, kit.shade(Shade::Strong)),
            (one.waits, kit.ink(Ink::Attention)),
        ],
    );
    let line = Row::new()
        .push(name.width(Length::FillPortion(5)))
        .push(surface(Paint::none(), meter).width(Length::FillPortion(7)))
        .push(some)
        .spacing(kit.px(16.0))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .height(40.0)
        .id(id)
        .on_press(Message::Offers(open))
}

/// How much of something is one thing or another, each from 0 to 1. Even a
/// little is to be seen.
pub(super) fn meter<'a>(
    kit: &Kit,
    shares: &[(f64, Color)],
) -> Element<'a, Message> {
    const WHOLE: u16 = 1_000;
    let mut left = WHOLE;
    let mut parts: Vec<Element<'a, Message>> = Vec::new();
    for (share, color) in shares.iter().filter(|(share, _)| *share > 0.0) {
        let part = (share * f64::from(WHOLE)).round() as u16;
        let part = part.clamp(5, WHOLE).min(left);
        if part == 0 {
            continue;
        }
        left -= part;
        let part = surface(Paint::fill(*color), Space::new())
            .width(Length::FillPortion(part))
            .height(Length::Fill);
        parts.push(part.into());
    }
    if left > 0 {
        let rest = Space::new().width(Length::FillPortion(left));
        parts.push(rest.into());
    }
    surface(Paint::well(), Row::with_children(parts).spacing(1.0))
        .width(Length::Fill)
        .height(kit.px(8.0))
        .into()
}

/// How often somebody watched a title of it, and which ones.
fn watched<'a>(
    desk: &'a Window,
    kit: &Kit,
    watched: &'a Watched,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let said = desk.console.sources.often(watched);
    let head = bar(kit, "Watched from here").note(said).whole();
    if watched.times() == 0 {
        return column![head].into();
    }
    let days = often(kit, watched.bars(clock), watched.axis(clock), is_wide);
    let cards = watched.titles.iter();
    let cards = cards.map(|one| Card::brought(&one.title).note(one.say()));
    let place = Place {
        room,
        is_wide,
        lines: Some(1),
    };
    let wall = wall(desk, kit, cards.collect(), place);
    column![head, days, wall].into()
}

/// One bar for each day, with the first and the middle one named below.
pub(super) fn often<'a>(
    kit: &Kit,
    bars: Vec<(String, f64)>,
    [first, middle]: [String; 2],
    is_wide: bool,
) -> Element<'a, Message> {
    let tall = kit.px(if is_wide { 168.0 } else { 92.0 });
    let bars = bars.into_iter().map(|(words, share)| {
        let height = (share as f32 * tall).round();
        let (color, height) = match share > 0.0 {
            true => (kit.shade(Shade::Full), height.max(2.0)),
            false => (tone::seam(), 1.0),
        };
        let one = surface(Paint::fill(color), Space::new())
            .width(Length::Fill)
            .height(height);
        let slot = surface(
            Paint::none(),
            Column::new().push(one).max_width(kit.px(24.0)),
        )
        .width(Length::Fill)
        .height(tall + 2.0)
        .align_x(Alignment::Center)
        .align_y(Alignment::End);
        tip(kit, slot, words).stop().into()
    });
    let bars = Row::with_children(bars).spacing(kit.px(3.0));
    let bars = surface(Paint::none(), arrows(Walk::Across, bars).one_stop())
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam_strong())
        .padding(Padding::ZERO.bottom(1.0));
    let name = |words: String| label(kit, words).size(Type::Fine).ink(Ink::Dim);
    let axis = row![
        name(first).fill(),
        name(middle).center().fill(),
        name("Today".into()).right().fill(),
    ];
    surface(
        Paint::none(),
        column![bars, axis].spacing(kit.px(space::SMALL)),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: kit.px(14.0),
        right: kit.px(space::EDGE),
        bottom: kit.px(space::TINY),
        left: kit.px(space::EDGE),
    })
    .into()
}

/// One that nothing plays from at the moment: why, what helps, and what waits
/// for it. Another login can be saved below it.
fn rests<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    room: Size,
    narrow: bool,
) -> Element<'a, Message> {
    let trouble = one
        .fault()
        .map(|all| attention(kit, all.title(), all.advice(one.kind)));
    let login = desk.login.as_ref();
    let fields = login.map(|draft| super::form::again(desk, kit, draft));
    let sources = &desk.console.sources;
    let overview = sources.overview.as_ref();
    let waits = overview.and_then(|all| all.waits.as_ref());
    let waits = waits.filter(|all| !all.titles.is_empty()).map(|all| {
        let (title, note) = one.waiting(all);
        let cards = all.titles.iter().map(Card::of).collect();
        let place = Place {
            room: room.width,
            is_wide: columns(kit, room.width).is_some(),
            lines: None,
        };
        let wall = wall(desk, kit, cards, place);
        surface(
            Paint::none(),
            column![bar(kit, title).note(note).whole(), wall],
        )
        .width(Length::Fill)
        .edge(Side::Top, tone::seam_strong())
    });
    let nothing = sources.just_rests().then(|| {
        // Its connection follows where there is no room beside it.
        let tall = if narrow { kit.px(LEAST) } else { room.height };
        let room = Size::new(room.width, tall);
        instead(room, empty(kit, Icon::Cloud, OFF.0, OFF.1))
    });
    Column::new()
        .push(trouble)
        .push(fields)
        .push(waits)
        .push(nothing)
        .into()
}

/// Who watches from it now, what it allows, and how the last look went.
fn connection<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Element<'a, Message> {
    let clock = desk.console.clock();
    let people = desk.console.people.as_ref().map(|all| all.accounts.len());
    let (used, free) = one.places();
    let plays = one.enabled && one.fault().is_none();
    let has_places = plays && !(used.is_empty() && free == 0);
    let places = has_places.then(|| {
        let used = used.into_iter().map(|(who, what)| {
            let words = column![
                label(kit, who)
                    .size(Type::Small)
                    .strong()
                    .ink(Ink::Text)
                    .fill(),
                label(kit, what).size(Type::Small).ink(Ink::Soft).fill(),
            ];
            surface(Paint::fill(kit.shade(Shade::Deep)), words)
                .fill()
                .padding(kit.pad(space::SMALL, space::GAP))
                .align_y(Alignment::Center)
                .into()
        });
        let free = (0..free)
            .map(|_| surface(Paint::well(), Space::new()).fill().into());
        let places = Row::with_children(used.chain(free))
            .spacing(kit.px(space::TINY))
            .height(kit.px(74.0));
        let streams = label(kit, one.streams()).size(Type::Small);
        column![places, streams.ink(Ink::Soft)].spacing(kit.px(space::GAP))
    });
    let facts = Column::new()
        .push(places)
        .push(known(kit, one.facts(clock, people)))
        .spacing(kit.px(space::WIDE));
    let facts = surface(Paint::none(), facts)
        .width(Length::Fill)
        .padding(kit.px(space::EDGE));
    let last = one.refresh.as_ref().map(|last| {
        let (title, now) = match last.is_running() {
            true => ("Looking through it", Some(last.so_far(clock))),
            false => ("Last look", None),
        };
        let now = now.map(|now| prose(kit, now, Type::Small, Ink::Live));
        let says = last.says();
        let says = says.map(|says| prose(kit, says, Type::Small, Ink::Soft));
        let all = Column::new()
            .push(now)
            .push(known(kit, last.facts(clock)))
            .push(says)
            .spacing(kit.px(space::SMALL));
        why(kit, title, all)
    });
    column![facts].push(last).into()
}

/// To change the connection, or to end it.
fn changes<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
) -> Element<'a, Message> {
    let change = action(kit, "Change")
        .id("source:change")
        .on_press(Message::WriteSource(Some(one.id)));
    let change = one.can_change().then_some(change);
    let leave = leaves(desk, kit, one, "Disconnect");
    footer(kit, std::iter::once(leave).chain(change)).into()
}

fn counted(some: i64) -> String {
    count(some.max(0).unsigned_abs())
}
