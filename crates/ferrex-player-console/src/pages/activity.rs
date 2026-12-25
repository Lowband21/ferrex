//! Who is watching what, how it reaches them and why, with a way to end it.
//! And what was watched before.

use super::{Parts, known};
use crate::window::Window;
use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    activity, capital,
    desk::{Message, Subject, Tab},
    question::Question,
    viewing::{Counted, Statistics, length},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Shade, Type, action, artwork, backdrop, choice,
    color::mix,
    empty, entry, failed, field,
    focus::{Walk, arrows},
    footer,
    instrument::meter,
    label, loading,
    paint::{Paint, Side},
    panel, prose, scroll, segments, space, statement, surface,
    table::{column as wide, table},
    tip, tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length, Size,
    widget::{Column, Row, Space, column},
};
use std::borrow::Cow;

const DETAILS: Seam = inspector_seam("activity.details");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    match desk.tab {
        Tab::History => Parts::new(panel(history(desk, kit))),
        Tab::Statistics => Parts::new(panel(statistics(desk, kit))),
        _ => now(desk, kit),
    }
}

fn now<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(now) = &desk.console.activity else {
        return Parts::waiting(desk, kit);
    };
    let head = statement(kit, activity::summary(now));
    let head = match activity::going_out(now) {
        Some(rate) => head.note(rate, Ink::Soft),
        None => head,
    };
    let rest: Element<'a, Message> = if now.watching.is_empty() {
        let words = desk.nobody_watches();
        empty(kit, Icon::Tv, "Streams appear here", words).into()
    } else {
        let rows = now.watching.iter().map(|one| stream(desk, kit, one));
        scroll(kit, Column::with_children(rows)).into()
    };
    let chosen = now.watching.iter().find(|one| {
        one.key
            .is_some_and(|key| desk.is_subject(&Subject::Stream(key)))
    });
    Parts::new(panel(column![head, rest]))
        .inspector(DETAILS, chosen.map(|one| details(desk, kit, one)))
}

fn stream<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Watching,
) -> Element<'a, Message> {
    let size =
        Size::new(Length::Fixed(kit.px(85.0)), Length::Fixed(kit.px(48.0)));
    let picture = artwork(kit, desk.still(one), "", size);
    let ink = if one.converted { Ink::Live } else { Ink::Dim };
    let row = entry(kit, one.title.as_str())
        .lead(picture)
        .detail(format!("{} · {}", activity::who(one), one.plays), ink)
        .aside(
            activity::rate(one).unwrap_or_default(),
            activity::place(one).unwrap_or_default(),
        )
        .progress(activity::progress(one));
    let Some(key) = one.key else {
        return row.into();
    };
    let subject = Subject::Stream(key);
    row.id(format!("stream:{}:{}", key.user, key.file))
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .into()
}

fn details<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Watching,
) -> Element<'a, Message> {
    let title = column![
        label(kit, one.title.as_str())
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .fill(),
        label(kit, activity::who(one))
            .size(Type::Small)
            .ink(Ink::Soft)
            .fill(),
    ];
    let title = surface(Paint::none(), title)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill);
    let head: Element<'a, Message> = match desk.still(one) {
        Some(picture) => backdrop(kit, Some(picture), title)
            .height(kit.px(150.0))
            .onto(tone::RAISED)
            .into(),
        None => title.into(),
    };
    let why = one.why.as_deref().map(|why| {
        let title = label(kit, "Why it is not the original");
        column![
            title.size(Type::Small).strong(),
            prose(kit, format!("{why}."), Type::Small, Ink::Soft),
        ]
        .spacing(kit.px(space::TINY))
    });
    let words = Column::new()
        .push(known(kit, activity::facts(one)))
        .push(why)
        .spacing(kit.px(space::EDGE));
    let words = surface(Paint::none(), words)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill);
    let stop = one.key.and_then(|key| {
        let question = Question::Stop {
            key,
            person: one.user.clone(),
            title: one.title.clone(),
        };
        let busy = desk.console.is_busy(&question.about());
        let stop = action(kit, "Stop").danger().icon(Icon::Square);
        desk.offer(stop.busy(busy), Message::Ask(question))
    });
    let stop = stop.map(|stop| footer(kit, [stop]));
    let content = scroll(kit, column![head, words]);
    let all = Column::new().push(content).push(stop);
    surface(Paint::fill(tone::RAISED), all).fill().into()
}

fn history<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let viewing = &desk.console.viewing;
    let people = viewing.statistics().into_iter().flat_map(|all| &all.people);
    let people = std::iter::once((None, "Everybody"))
        .chain(people.map(|one| (Some(one.name.clone()), one.name.as_str())));
    let people: Vec<_> = people.collect();
    let person = viewing.person().map(str::to_owned);
    let filters = Row::new()
        .push(
            choice(kit, people, Some(&person), Message::Person)
                .width(kit.px(190.0)),
        )
        .push(
            field::text(kit, viewing.title())
                .icon(Icon::Search)
                .placeholder("Film or series")
                .id("history:find")
                .on_input(Message::Title),
        )
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let filters = surface(Paint::none(), filters)
        .measured(kit)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::SEAM);
    let all = viewing.viewings();
    let list: Element<'a, Message> = if !all.is_empty() {
        let clock = *desk.console.clock();
        let columns = [
            wide("title", "Watched", 200.0).grows(3),
            wide("person", "Who", 110.0).grows(1),
            wide("device", "On", 120.0).grows(1).leaves(2),
            wide("plays", "Sent as", 130.0).leaves(1),
            wide("length", "For", 84.0).right(),
            wide("at", "When", 130.0).right(),
        ];
        let cells = move |i: usize, kit: &Kit| {
            let one = &all[i];
            let small = |text: Cow<'a, str>, ink| {
                label(kit, text).size(Type::Small).ink(ink).fill()
            };
            let device = one.device.as_deref().unwrap_or("Unknown device");
            let ink = if one.converted { Ink::Live } else { Ink::Dim };
            vec![
                small(one.name().into(), Ink::Text).into(),
                small(one.person.as_str().into(), Ink::Soft).into(),
                small(device.into(), Ink::Dim).into(),
                small(one.plays.as_str().into(), ink).into(),
                small(length(one.seconds).into(), Ink::Soft).right().into(),
                small(capital(&clock.say(&one.started_at)).into(), Ink::Dim)
                    .right()
                    .into(),
            ]
        };
        table(kit, "history:viewings", columns, all.len(), cells)
            .measured()
            .row_height(36.0)
            .into()
    } else if viewing.is_waiting() {
        loading(kit, "Looking through the history", "").into()
    } else if let Some(why) = viewing.trouble() {
        lost(kit, "The history cannot be shown", why, Tab::History)
    } else if viewing.person().is_some() || !viewing.title().is_empty() {
        let words = "Try another person, or fewer letters.";
        empty(kit, Icon::Search, "Nothing fits", words).into()
    } else {
        empty(
            kit,
            Icon::History,
            "Nothing is written down yet",
            "What is watched from now on appears here.",
        )
        .into()
    };
    let older = viewing.has_more().then(|| {
        let older = action(kit, "Show older ones")
            .busy(viewing.is_waiting())
            .on_press(Message::OlderViewings);
        footer(kit, [older])
    });
    Column::new().push(filters).push(list).push(older).into()
}

/// Something could not be read, with a way to ask once more.
fn lost<'a>(
    kit: &Kit,
    title: &'a str,
    why: &str,
    tab: Tab,
) -> Element<'a, Message> {
    let again = action(kit, "Try again").on_press(Message::Tab(tab));
    failed(kit, title, format!("{why}.")).action(again).into()
}

const SPANS: [(u32, &str); 4] =
    [(7, "Week"), (30, "Month"), (90, "3 months"), (365, "Year")];

fn statistics<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let viewing = &desk.console.viewing;
    let Some(all) = viewing.statistics() else {
        let title = "The statistics cannot be shown";
        return match viewing.trouble() {
            Some(why) => lost(kit, title, why, Tab::Statistics),
            None => loading(kit, "Adding it up", "").into(),
        };
    };
    let spans = segments(kit, SPANS, &viewing.days(), Message::Days);
    let head = statement(kit, all.summary());
    let head = match all.converted() {
        Some(share) if share >= 0.005 => head.note(
            format!("{:.0}% with a converted picture", 100.0 * share),
            Ink::Soft,
        ),
        _ => head,
    };
    let title = |text: &'a str| {
        surface(Paint::none(), label(kit, text).strong())
            .padding(kit.pad(space::GAP, 0.0))
    };
    let columns = days(desk, kit, all);
    let ranks = [
        ranked(kit, "People", &all.people),
        ranked(kit, "Titles", &all.titles),
        ranked(kit, "Devices", &all.devices),
        ranked(kit, "How it was sent", &all.reasons),
    ];
    let ranks = Row::with_children(ranks)
        .spacing(kit.px(space::WIDE))
        .wrap()
        .vertical_spacing(kit.px(space::WIDE));
    let content = column![
        title("Every day"),
        columns,
        title("Hours of the week"),
        week(kit, all),
        Space::new().height(kit.px(space::WIDE)),
        ranks,
    ];
    let content = surface(Paint::none(), content)
        .measured(kit)
        .padding(kit.pad(0.0, space::EDGE))
        .width(Length::Fill);
    scroll(kit, column![head.trail(spans), content]).into()
}

/// One bar for each day, the converted part on top of the rest.
fn days<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &Statistics,
) -> Element<'a, Message> {
    let bars = all.bars(desk.console.clock());
    let tall = kit.px(150.0);
    let first = bars.first().map_or(String::new(), |bar| bar.day.clone());
    let last = bars.last().map_or(String::new(), |bar| bar.day.clone());
    // Air between the bars, and none so thick that it reads as a block.
    let gap = if bars.len() > 60 { 1.0 } else { kit.px(3.0) };
    let columns = bars.into_iter().map(|bar| {
        let part = |share: f32, shade| {
            let height = (share * tall).round();
            (height >= 1.0).then(|| {
                surface(Paint::fill(kit.shade(shade)), Space::new())
                    .width(Length::Fill)
                    .height(height)
            })
        };
        let (converted, original) = (
            part(bar.converted, Shade::Full),
            part(bar.original, Shade::Strong),
        );
        let between = (converted.is_some() && original.is_some())
            .then(|| Space::new().height(2.0));
        let empty = converted.is_none() && original.is_none();
        let nothing = empty.then(|| {
            surface(Paint::fill(tone::SEAM), Space::new())
                .width(Length::Fill)
                .height(1.0)
        });
        let stack = Column::new()
            .push(converted)
            .push(between)
            .push(original)
            .push(nothing)
            .max_width(kit.px(24.0));
        let slot = surface(Paint::none(), stack)
            .width(Length::Fill)
            .height(tall + 2.0)
            .align_x(Alignment::Center)
            .align_y(Alignment::End);
        tip(kit, slot, bar.words).stop().into()
    });
    let columns = Row::with_children(columns).spacing(gap);
    let columns = arrows(Walk::Across, columns).one_stop();
    let columns = surface(Paint::none(), columns)
        .width(Length::Fill)
        .edge(Side::Bottom, tone::SEAM_STRONG)
        .padding(iced::Padding::ZERO.bottom(1.0));
    let axis = Row::new()
        .push(label(kit, first).size(Type::Fine).ink(Ink::Dim).fill())
        .push(label(kit, last).size(Type::Fine).ink(Ink::Dim));
    let key = |shade, name: &'a str| {
        let square = surface(Paint::fill(kit.shade(shade)), Space::new())
            .width(kit.px(9.0))
            .height(kit.px(9.0));
        Row::new()
            .push(square)
            .push(label(kit, name).size(Type::Small).ink(Ink::Dim))
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
    };
    let keys = Row::new()
        .push(key(Shade::Strong, "Picture as it is"))
        .push(key(Shade::Full, "Picture converted"))
        .spacing(kit.px(space::EDGE));
    column![columns, axis, keys]
        .spacing(kit.px(space::SMALL))
        .into()
}

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// When people watch: a square for each hour, brighter the more it was.
fn week<'a>(kit: &Kit, all: &Statistics) -> Element<'a, Message> {
    let week = all.week();
    let side = kit.px(20.0);
    let name = kit.px(84.0);
    let rows = WEEKDAYS.iter().zip(week).map(|(day, hours)| {
        let squares = hours.into_iter().enumerate().map(|(hour, share)| {
            // Even a little is told apart from nothing.
            let light = if share > 0.0 {
                0.12 + 0.88 * share
            } else {
                0.0
            };
            let color = mix(tone::WELL, kit.mark(), light);
            let square = surface(Paint::fill(color), Space::new())
                .width(Length::Fill)
                .height(side);
            let seconds = all.by_hour.iter().find(|one| {
                usize::from(one.hour) == hour
                    && WEEKDAYS[usize::from(one.weekday.clamp(1, 7)) - 1]
                        == *day
            });
            let words =
                seconds.map_or("nothing".into(), |one| length(one.seconds));
            let words = format!("{day}, {hour:02}:00: {words}");
            tip(kit, square, words).stop().into()
        });
        let squares = Row::with_children(squares).spacing(2.0);
        let squares = arrows(Walk::Across, squares).one_stop();
        Row::new()
            .push(label(kit, *day).size(Type::Small).ink(Ink::Dim).width(name))
            .push(squares)
            .align_y(Alignment::Center)
            .into()
    });
    let hours = ["00:00", "06:00", "12:00", "18:00"].map(|hour| {
        label(kit, hour)
            .size(Type::Fine)
            .ink(Ink::Dim)
            .fill()
            .into()
    });
    let axis = Row::new()
        .push(Space::new().width(name))
        .push(Row::with_children(hours).width(Length::Fill));
    Column::with_children(rows).spacing(2.0).push(axis).into()
}

/// The longest watched first, each with a bar beside its amount.
fn ranked<'a>(
    kit: &Kit,
    title: &'a str,
    all: &'a [Counted],
) -> Element<'a, Message> {
    let most = all.first().map_or(1.0, |one| one.seconds.max(1.0));
    let rows = all.iter().take(8).map(|one| {
        let line = Row::new()
            .push(label(kit, one.name.as_str()).size(Type::Small).fill())
            .push(
                label(kit, length(one.seconds))
                    .size(Type::Small)
                    .ink(Ink::Dim),
            )
            .spacing(kit.px(space::SMALL));
        column![line, meter(kit, (one.seconds / most) as f32)]
            .spacing(kit.px(3.0))
            .into()
    });
    let none = all
        .is_empty()
        .then(|| label(kit, "Nothing yet").size(Type::Small).ink(Ink::Dim));
    Column::new()
        .push(label(kit, title).strong())
        .push(none)
        .extend(rows)
        .spacing(kit.px(space::GAP))
        .width(kit.px(300.0))
        .into()
}
