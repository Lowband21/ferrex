//! Everything that a source has, and what becomes of each title.

use super::{
    BOX, DETAILS, NARROW, Parts, State, boxed, brief, in_a_line, instead, lost,
    middle, poster, raised, states, top, why, word,
};
use crate::{
    pages::{ink, known},
    window::Window,
};
use ferrex_console::{
    clock::count,
    desk::{Message, Subject},
    origins::{Offer, Only, Origin},
    sources::{
        catalogue::{Action, COUNTS},
        detail::Detail,
        offered::Edition,
        rules::{CHOOSE, heading},
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, attention, backdrop, choice, decision, empty,
    ends, field,
    focus::{Walk, arrows},
    icon, keyed, label, loading,
    paint::{Edges, Mark, Paint, Side},
    press, prose, scroll, segments, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Row, Space, column, row},
};

/// How high a title is, and how wide one is at least.
const OFFER: f32 = 63.0;
const LEAST: f32 = 470.0;

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Parts<'a, Message> {
    let top = move |kit: &Kit, wide| {
        let top = top(desk, kit, one, wide);
        column![top, filters(desk, kit, wide), marks(desk, kit, wide)].into()
    };
    let work = move |kit: &Kit, room| offers(desk, kit, one, room);
    let main = middle(desk, kit, top, work, chosen(desk, kit));
    let details = match &desk.subject {
        Some(Subject::Offer(_)) => desk.console.sources.looked(),
        _ => None,
    };
    let details = details.map(|title| raised(explained(desk, kit, one, title)));
    Parts::new(main).inspector(DETAILS, details)
}

/// Which titles these are. Others start at their top.
pub(super) fn titles(desk: &Window) -> String {
    let all = &desk.console.sources.catalogue;
    let key = (all.has_series(), all.section(), all.only(), all.why());
    format!("{key:?}:{}:{}", all.is_by_age(), all.words())
}

/// Films or series, words of the title, and a section.
fn filters<'a>(desk: &'a Window, kit: &Kit, wide: f32) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let all = &sources.catalogue;
    let series = all.has_series();
    let kinds = sources.has_both().then(|| {
        let kinds = [false, true].map(|series| (series, heading(series)));
        segments(kit, kinds, &series, |series| {
            Message::Catalogue(Action::Series(series))
        })
        .id("catalogue:kinds")
    });
    let find = match (wide < kit.px(460.0), series) {
        (true, _) => "Find",
        (_, true) => "Find a series",
        (_, false) => "Find a film",
    };
    let find = field::text(kit, all.words())
        .placeholder(find)
        .icon(Icon::Search)
        .id("catalogue:find")
        .on_input(|words| Message::Catalogue(Action::Find(words)));
    let every = (None, "All sections".to_owned());
    let sections = sources.sections(series);
    let sections =
        sections.map(|one| (Some(one.key.clone()), one.name.clone()));
    let sections: Vec<_> = std::iter::once(every).chain(sections).collect();
    let open = all.section().map(str::to_owned);
    let sections = choice(kit, sections, Some(&open), |key| {
        Message::Catalogue(Action::Section(key))
    })
    .id("catalogue:section");
    let gap = kit.px(space::GAP);
    let line = Row::new()
        .push(kinds)
        .spacing(gap)
        .align_y(Alignment::Center);
    let all = if wide < kit.px(400.0) {
        column![find, line.push(sections.width(Length::Fill))].spacing(gap)
    } else {
        // Words need more room than the name of a section.
        let most = (wide - kit.px(330.0)).clamp(kit.px(128.0), kit.px(190.0));
        column![line.push(find).push(sections.width(most))]
    };
    surface(Paint::none(), all)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE))
        .edge(Side::Bottom, tone::seam())
        .into()
}

/// The titles in a certain state, with how many those are, and the order.
fn marks<'a>(desk: &'a Window, kit: &Kit, wide: f32) -> Element<'a, Message> {
    let all = &desk.console.sources.catalogue;
    let numbers = all.numbers();
    let only = [None].into_iter().chain(Only::ALL.map(Some));
    let only = only.map(|only| {
        let some = numbers.map(|numbers| match only {
            None => numbers.all,
            Some(Only::Taken) => numbers.taken,
            Some(Only::Doubtful) => numbers.unclear,
            Some(Only::Decided) => numbers.decided,
        });
        let name = only.map_or("All", Only::title);
        State {
            id: format!("catalogue:{name}"),
            name,
            some: some.map(|some| count(some.unsigned_abs())),
            on: all.why().is_none() && all.only() == only,
            warns: only == Some(Only::Doubtful) && some != Some(0),
            sign: None,
            press: Message::Catalogue(Action::Only(only)),
        }
    });
    let why = all.why().map(|why| State {
        id: "catalogue:why".into(),
        name: why.title(all.has_series()),
        some: None,
        on: true,
        warns: false,
        sign: Some(Icon::X),
        press: Message::Catalogue(Action::Why(None)),
    });
    // An older server knows one order alone.
    let order = numbers.is_some().then(|| {
        let by_age = all.is_by_age();
        let name = if by_age { "Newest first" } else { "By title" };
        let order = match wide < kit.px(NARROW) {
            true => brief(kit, name, Icon::ArrowDownUp),
            false => word(kit, name, Some(Icon::ArrowDownUp), false),
        };
        order
            .height(kit.px(32.0))
            .padding(Padding::ZERO.left(kit.px(space::SMALL)))
            .named(format!("Order: {name}"))
            .id("catalogue:order")
            .on_press(Message::Catalogue(Action::Newest(!by_age)))
            .into()
    });
    states(kit, only.chain(why), order, wide)
}

fn offers<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    room: Size,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let all = &sources.catalogue;
    if all.offers().is_empty() {
        if let Some(why) = all.trouble() {
            let title = "The titles cannot be shown";
            let again = Message::Catalogue(Action::Only(all.only()));
            return instead(room, lost(kit, title, why, again));
        }
        if all.is_waiting() {
            return instead(room, loading(kit, "Asking the server", ""));
        }
        let (title, words) = sources.nothing(desk.console.clock());
        return instead(room, empty(kit, Icon::Film, title, words));
    }
    let many = in_a_line(room.width, kit.px(LEAST), 0.0);
    let wide = (room.width / many as f32).floor();
    let lines = all.offers().chunks(many).map(|line| {
        let line = line.iter().enumerate().map(|(at, title)| {
            // The last one takes what is left over.
            let wide = match at + 1 == many {
                true => Length::Fill,
                false => Length::Fixed(wide),
            };
            offer(desk, kit, one, title, wide)
        });
        Row::with_children(line).into()
    });
    // Each has two controls: itself, and the box to choose it.
    let lines = arrows(Walk::Around(2 * many), Column::with_children(lines));
    let trouble = all.trouble().map(|why| {
        attention(kit, "The server did not answer", format!("{why}."))
    });
    let more = all.has_more().then(|| {
        let more = action(kit, "Show more")
            .id("catalogue:more")
            .busy(all.is_waiting())
            .on_press(Message::Catalogue(Action::More));
        surface(Paint::none(), more).padding(kit.pad(14.0, space::EDGE))
    });
    column![lines.one_stop()].push(trouble).push(more).into()
}

/// A title: what it is, how it comes, and what becomes of it.
fn offer<'a>(
    desk: &'a Window,
    kit: &Kit,
    source: &Origin,
    one: &'a Offer,
    wide: Length,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let id = one.id;
    let (words, mood, reason) = sources.stands(one);
    let is_unclear = one.is_unclear();
    let open = match is_unclear {
        true => Message::Unclear(Some(source.id), Some(id)),
        false => Message::Look(Subject::Offer(id)),
    };
    let selected = desk.is_subject(&Subject::Offer(id));
    let kit = kit.lit(selected);
    let picked = sources.catalogue.is_picked(id);
    let choose = press(&kit, boxed(&kit, BOX, picked, false), |status| Paint {
        fill: status.hovered.then_some(tone::selected()),
        ..Paint::none()
    })
    .width(kit.px(50.0))
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .named(format!("Choose {}", one.named()))
    .id(format!("choose:{id}"))
    .on_press(Message::Catalogue(Action::Tick(id, !picked)));
    let size = Size::new(kit.px(32.0), kit.px(48.0));
    let cover = poster(desk, &kit, one.cover.as_deref(), one.series, size);
    // Nobody can be sure about that one.
    let year = one.year.filter(|_| !is_unclear);
    let year =
        year.map(|year| label(&kit, year.to_string()).ink(Ink::Dim).yields());
    let name = Row::new()
        .push(label(&kit, one.title.as_str()).strong())
        .push(year)
        .spacing(kit.px(5.0));
    let small = |words: String| label(&kit, words).size(Type::Small);
    let gap = kit.px(14.0);
    let words = column![
        ends(name, small(words).ink(ink(mood))).gap(gap),
        ends(small(one.tags()).ink(Ink::Dim), small(reason).ink(Ink::Dim))
            .gap(gap),
    ];
    let line = row![
        choose,
        cover,
        Space::new().width(gap),
        words.width(Length::Fill),
    ]
    .align_y(Alignment::Center);
    press(&kit, line, move |status| Paint {
        fill: match (status.pressed, selected, status.hovered) {
            (true, ..) => Some(tone::pressed()),
            (_, true, _) => Some(tone::selected()),
            (_, _, true) => Some(tone::hover()),
            _ => None,
        },
        edges: Edges::on(Side::Bottom, tone::seam())
            .with(Side::Right, tone::seam()),
        mark: selected.then(|| Mark::new(Side::Left, kit.px(3.0), kit.mark())),
        text: Some(kit.ink(Ink::Text)),
        ..Paint::none()
    })
    .width(wide)
    .height(kit.px(OFFER))
    .padding(Padding::ZERO.right(kit.px(space::EDGE)))
    .named(one.named())
    .id(format!("offer:{id}"))
    .on_press(open)
    .into()
}

/// What to do with all that are ticked.
fn chosen<'a>(desk: &'a Window, kit: &Kit) -> Option<Element<'a, Message>> {
    let sources = &desk.console.sources;
    let all = &sources.catalogue;
    let picked = all.picked()?;
    let busy = all.is_deciding(None);
    let many = |take| Message::Catalogue(Action::Many(take));
    let clear = action(kit, "Clear")
        .id("catalogue:clear")
        .disabled(busy)
        .on_press(Message::Catalogue(Action::Clear));
    let leave = action(kit, "Leave out")
        .id("catalogue:leave")
        .busy(busy)
        .on_press(many(Some(false)));
    let lacks = sources.lacks_library();
    let (_, library) = sources.libraries();
    let take = action(kit, picked.take)
        .lead()
        .id("catalogue:take")
        .busy(busy)
        .disabled(lacks && library.is_none())
        .on_press(many(Some(true)));
    let every = picked.all.map(|every| {
        word(kit, every, None, true)
            .id("catalogue:all")
            .on_press(Message::Catalogue(Action::All))
    });
    let into = lacks
        .then(|| surface(Paint::none(), into(desk, kit)).width(kit.px(200.0)));
    let also = [every.map(Element::from), into.map(Element::from)];
    let bar = decision(kit, COUNTS, [clear, leave, take]);
    let bar = bar.summary(picked.title).whole();
    let bar = also
        .into_iter()
        .flatten()
        .fold(bar, |bar, one| bar.also(one));
    Some(bar.into())
}

/// Which library titles go to, where no rule says that.
fn into<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let (all, chosen) = desk.console.sources.libraries();
    choice(kit, all, chosen.as_ref(), |id| {
        Message::Catalogue(Action::Into(id))
    })
    .placeholder(CHOOSE)
    .width(Length::Fill)
    .id("catalogue:into")
    .into()
}

/// One title: where it stands and why, what somebody can decide about that,
/// and what plays it.
fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    source: &'a Origin,
    one: Detail,
) -> Element<'a, Message> {
    let id = one.id;
    let series = desk.console.sources.catalogue.has_series();
    let names = column![
        label(kit, one.title)
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .lines(2)
            .fill(),
        label(kit, one.line)
            .size(Type::Small)
            .ink(Ink::Soft)
            .lines(2)
            .fill(),
    ]
    .width(Length::Fill);
    let edge = kit.px(space::EDGE);
    let head: Element<'a, Message> = match one.picture {
        Some((address, true)) => {
            let names = surface(Paint::none(), names)
                .fill()
                .align_y(Alignment::End)
                .padding(Padding {
                    top: 0.0,
                    right: edge,
                    bottom: kit.px(10.0),
                    left: edge,
                });
            let still = desk.picture(Some(&address));
            backdrop(kit, still, names)
                .onto(tone::raised())
                .height(kit.px(150.0))
                .into()
        }
        other => {
            let size = Size::new(kit.px(54.0), kit.px(81.0));
            let cover = other.map(|(address, _)| {
                poster(desk, kit, Some(&address), series, size)
            });
            let line = Row::new()
                .push(cover)
                .push(names)
                .spacing(kit.px(14.0))
                .align_y(Alignment::Center);
            surface(Paint::none(), line)
                .width(Length::Fill)
                .padding(kit.pad(14.0, space::EDGE))
                .into()
        }
    };
    let small = |words: String, ink| prose(kit, words, Type::Small, ink);
    let reason = (!one.why.is_empty()).then(|| small(one.why, Ink::Soft));
    let ways = (!one.ways.is_empty()).then(|| {
        let lacks = desk.console.sources.lacks_library();
        let ways = one.ways.into_iter().enumerate().map(|(at, way)| {
            let decide = Message::Catalogue(Action::Decide(id, way.take));
            let decide = (!one.is_deciding).then_some(decide);
            let note = (!way.note.is_empty())
                .then(|| label(kit, way.note).size(Type::Small).ink(Ink::Dim));
            let line = Row::new()
                .push(dot(kit, way.on))
                .push(label(kit, way.name).fill())
                .push(note)
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center);
            let line_above = (at > 0).then(tone::seam);
            press(kit, line, move |status| Paint {
                fill: status.hovered.then_some(tone::hover()),
                edges: Edges {
                    top: line_above,
                    ..Edges::NONE
                },
                ..Paint::none()
            })
            .width(Length::Fill)
            .at_least(kit.px(40.0))
            .padding(kit.pad(6.0, space::GAP))
            .align_y(Alignment::Center)
            .named(way.name)
            .id(format!("decide:{}", way.name))
            .on_press_maybe(decide)
            .into()
        });
        let ways = arrows(Walk::Down, Column::with_children(ways)).one_stop();
        let ways = surface(Paint::well(), ways).width(Length::Fill);
        Column::new()
            .push(lacks.then(|| into(desk, kit)))
            .push(ways)
            .spacing(kit.px(space::SMALL))
    });
    let stands = label(kit, one.stands).size(Type::Small).strong();
    let stands = stands.ink(match ink(one.mood) {
        Ink::Dim => Ink::Text,
        other => other,
    });
    let stands = Column::new()
        .push(stands.lines(2).fill())
        .push(reason)
        .push(ways.map(|ways| {
            surface(Paint::none(), ways)
                .width(Length::Fill)
                .padding(Padding::ZERO.top(kit.px(6.0)))
        }))
        .spacing(kit.px(space::TINY));
    let stands = surface(Paint::none(), stands)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam());
    let editions = (!one.editions.is_empty()).then(|| {
        let title = "Its editions, and what plays them";
        why(kit, title, editions(kit, source, one.editions))
    });
    let [title, words] = one.asks;
    let compare = action(kit, "Compare it")
        .id("source:compare")
        .width(Length::Fill)
        .on_press(Message::Unclear(Some(source.id), Some(id)));
    let compare =
        column![small(words.into(), Ink::Soft), compare].spacing(kit.px(10.0));
    let story = one.story.map(|story| small(story, Ink::Soft));
    let facts = Column::new()
        .push(story)
        .push(known(kit, one.facts))
        .spacing(kit.px(space::SMALL));
    let all = Column::new()
        .push(head)
        .push(stands)
        .push(editions)
        .push(why(kit, title, compare))
        .push(why(kit, format!("At {}", source.name), facts));
    keyed(format!("offer:{id}"), scroll(kit, all))
}

/// Which one of several it is, as a round mark.
fn dot<'a>(kit: &Kit, on: bool) -> Element<'a, Message> {
    let (side, inner) = (kit.px(16.0), kit.px(8.0));
    let line = if on { kit.mark() } else { tone::seam_strong() };
    let mark = on.then(|| {
        let paint = Paint::fill(kit.mark()).round(inner / 2.0);
        surface(paint, Space::new()).width(inner).height(inner)
    });
    let paint = Paint::fill(tone::well()).edges(Edges::all(line));
    surface(paint.round(side / 2.0), Row::new().push(mark))
        .width(side)
        .height(side)
        .center()
        .into()
}

/// Each edition that is in a library, and everything that plays it.
fn editions<'a>(
    kit: &Kit,
    source: &Origin,
    all: Vec<Edition>,
) -> Element<'a, Message> {
    let many = all.len();
    let all = all.into_iter().enumerate().map(|(nth, edition)| {
        let plays = edition.sources.len();
        let rows = edition.sources.into_iter().enumerate();
        let rows = rows.map(|(at, (own, name, note))| {
            let sign = match own {
                true => Icon::HardDrive,
                false => super::sign(source.kind.sign()),
            };
            let note = note
                .map(|note| label(kit, note).size(Type::Small).ink(Ink::Live));
            let line = Row::new()
                .push(icon(kit, sign).size(15.0).ink(Ink::Dim))
                .push(label(kit, name).size(Type::Small).ink(Ink::Soft).fill())
                .push(note)
                .spacing(kit.px(10.0))
                .align_y(Alignment::Center);
            let row = surface(Paint::none(), line)
                .width(Length::Fill)
                .height(kit.px(34.0))
                .align_y(Alignment::Center);
            let is_last = nth + 1 == many && at + 1 == plays;
            match is_last {
                true => row.into(),
                false => row.edge(Side::Bottom, tone::seam()).into(),
            }
        });
        let name = label(kit, edition.name).size(Type::Small).strong();
        column![name.ink(Ink::Text).fill(), Column::with_children(rows)].into()
    });
    surface(
        Paint::none(),
        Column::with_children(all).spacing(kit.px(10.0)),
    )
    .width(Length::Fill)
    .padding(Padding::ZERO.top(kit.px(6.0)))
    .into()
}
