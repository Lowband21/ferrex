//! What is taken from a source by itself: its rules, what they do, and what
//! they leave out.

use super::{
    ALONG, DETAILS, Give, Parts, State, beside, boxed,
    brings::meter,
    coloured, columns, film, give, group, help, inline, instead, lines, lost,
    middle, pane, piled, raised, stacked, states, tile, top, unsaved,
    wall::{Card, Place, wall},
};
use crate::window::Window;
use ferrex_console::{
    clock::count,
    desk::{Message, Tab},
    origins::{Asked, Only, Origin, Part},
    sources::rules::{
        ALL, Action, CHOOSE, CHOSEN, Choice, Edit, FIRST, Form, LATER, Law,
        Rules, TAKES, UNSURE, heading,
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, choice, decision, ends, field, footer,
    icon, keyed, label, loading,
    notice::working,
    paint::{Edges, Paint, Side},
    press, prose, ruled, scroll, segments,
    setting::{Source, origin},
    space, surface, switch, tone,
};
use iced::{
    Alignment, Element, Length, Size,
    widget::{Column, Row, column},
};

const ONE: &str = "Its first rule";

pub(super) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    narrow: bool,
) -> Parts<'a, Message> {
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let top = move |kit: &Kit, wide| top(desk, kit, one, wide);
    if !rules.is_known() {
        let work = move |kit: &Kit, room| match rules.trouble() {
            Some(why) => {
                let again = Message::OpenSource(one.id, Tab::Taking);
                let title = "The rules cannot be shown";
                instead(room, lost(kit, title, why, again))
            }
            None => instead(room, loading(kit, "Asking the server", "")),
        };
        return Parts::new(middle(desk, kit, top, work, None));
    }
    let saving = rules.is_saving();
    let below = sources.bar().map(|bar| {
        let discard = action(kit, "Discard")
            .id("rules:discard")
            .disabled(saving)
            .on_press(Message::Taking(Action::Discard));
        let apply = action(kit, "Apply")
            .lead()
            .id("rules:apply")
            .busy(saving)
            .disabled(!bar.can_save)
            .on_press(Message::Taking(Action::Save));
        unsaved(kit, bar, [discard, apply])
    });
    let work = move |kit: &Kit, room: Size| {
        let sides = columns(kit, room.width);
        let [left, right] = sides.unwrap_or([room.width; 2]);
        let is_wide = sides.is_some();
        let laws = laws(desk, kit);
        let foresees = foresees(desk, kit, right, is_wide);
        let outs = outs(kit, rules);
        match (is_wide, outs) {
            (true, Some(outs)) => {
                let laws = tile(laws, left);
                let side = piled(kit, laws, tile(outs, left), left);
                let all = beside(kit, [side, tile(foresees, right)]);
                lines(kit, room.height, None, all)
            }
            (true, None) => {
                let both = [tile(laws, left), tile(foresees, right)];
                lines(kit, room.height, None, beside(kit, both))
            }
            (false, outs) => stacked([laws, foresees].into_iter().chain(outs)),
        }
    };
    let main = middle(desk, kit, top, work, below);
    // Where it lies over the rest, somebody has to ask for it.
    let form = sources.form().filter(|_| !narrow || rules.is_opened());
    let form = form.map(|form| {
        let place = form.place;
        let remove = action(kit, "Remove")
            .id("rule:remove")
            .disabled(saving)
            .on_press(Message::Taking(Action::Remove(place)));
        let head = bar(kit, form.title.clone()).action(remove);
        let form = scroll(kit, padded(kit, written(kit, &form, true)));
        let form = keyed(format!("rule:{place}"), form);
        let below = narrow.then(|| meanwhile(kit, rules)).flatten();
        raised(column![head, form].push(below))
    });
    Parts::new(main).inspector(DETAILS, form)
}

fn padded<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    surface(Paint::none(), content)
        .width(Length::Fill)
        .padding(kit.px(space::EDGE))
        .into()
}

/// Every rule, and what somebody has decided about single titles.
fn laws<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let add = action(kit, "Add a rule")
        .icon(Icon::Plus)
        .id("rules:add")
        .disabled(rules.is_saving())
        .on_press(Message::Taking(Action::Add));
    let head = bar(kit, "Rules").note(rules.brings()).action(add).whole();
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    for one in sources.laws() {
        let is_first = rows.is_empty();
        rows.push(law(kit, one, is_first));
    }
    if rows.is_empty() {
        let none = "Without a rule, only what you choose yourself comes in.";
        rows.push(help(kit, none, Ink::Dim));
    }
    let chosen = rules.picks().map(|(some, left_out)| {
        let (name, words) = CHOSEN;
        let open = Asked {
            only: Some(Only::Decided),
            ..Asked::newest(rules.has_series())
        };
        let line = Row::new()
            .push(icon(kit, Icon::User).size(22.0).ink(Ink::Dim))
            .push(named_law(kit, name.into(), words.into(), None))
            .push(aside(kit, Some(some), left_out.unwrap_or_default()))
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center);
        ruled(kit, line)
            .height(66.0)
            .padding(kit.pad(9.0, space::EDGE))
            .id("rules:chosen")
            .on_press(Message::Offers(open))
    });
    column![head, Column::with_children(rows)]
        .push(chosen)
        .into()
}

fn law<'a>(kit: &Kit, one: Law, is_first: bool) -> Element<'a, Message> {
    let kit = &kit.lit(one.is_open);
    let line = Row::new()
        .push(icon(kit, film(one.series)).size(22.0).ink(Ink::Dim))
        .push(named_law(kit, one.name, one.words, one.draft))
        .push(aside(kit, one.count, one.into))
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    let row = ruled(kit, line)
        .height(66.0)
        .padding(kit.pad(9.0, space::EDGE))
        .selected(one.is_open)
        .id(format!("rule:{}", one.place))
        .on_press(Message::Taking(Action::Look(Some(one.place))));
    if is_first { row.first() } else { row }.into()
}

fn named_law<'a>(
    kit: &Kit,
    name: String,
    words: String,
    draft: Option<String>,
) -> Element<'a, Message> {
    let draft = draft.map(|draft| origin(kit, &Source::Pending, draft));
    column![
        label(kit, name).strong().fill(),
        label(kit, words).size(Type::Small).ink(Ink::Soft).fill(),
    ]
    .push(draft)
    .width(Length::Fill)
    .into()
}

fn aside<'a>(
    kit: &Kit,
    some: Option<String>,
    into: String,
) -> Element<'a, Message> {
    let some = some
        .map(|some| label(kit, some).size(Type::Small).strong().ink(Ink::Text));
    Column::new()
        .push(some)
        .push(label(kit, into).size(Type::Small).ink(Ink::Dim))
        .align_x(Alignment::End)
        .into()
}

/// What the rules do to titles as they are written now.
fn foresees<'a>(
    desk: &'a Window,
    kit: &Kit,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let rules = &desk.console.sources.rules;
    let whole = rules.is_whole();
    let has_titles = !rules.titles().is_empty();
    let head = bar(kit, rules.foresees());
    let head = match rules.is_looking() {
        true => head.trail(working(kit)),
        false => head,
    };
    // Where it has a side of its own, all of them are there anyway.
    let head = match has_titles && !is_wide {
        true => head.action(
            action(kit, if whole { "Show fewer" } else { "Show all" })
                .id("rules:whole")
                .on_press(Message::Taking(Action::Whole(!whole))),
        ),
        false => head,
    };
    let blind = rules.blind().map(|why| help(kit, why, Ink::Attention));
    let said: Element<'a, Message> = match rules.sentence() {
        // An older server tells no more than this.
        Some(said) => help(kit, said, Ink::Soft),
        None => states(
            kit,
            rules.happens().into_iter().map(|one| State {
                id: format!("foresees:{}", one.name),
                name: one.name,
                some: Some(count(one.count.unsigned_abs())),
                on: rules.part() == Some(one.part),
                warns: one.part == Part::Unclear && one.count > 0,
                sign: None,
                press: Message::Taking(Action::Show(one.part)),
            }),
            None,
            room,
        ),
    };
    let titles = has_titles.then(|| {
        let cards = rules.titles().iter().map(Card::offered).collect();
        let place = Place {
            room,
            is_wide,
            lines: (!whole && !is_wide).then_some(2),
        };
        wall(desk, kit, cards, place)
    });
    let more = (rules.has_more() && (whole || is_wide)).then(|| {
        let more = action(kit, "Show more")
            .id("rules:more")
            .on_press(Message::Taking(Action::More));
        footer(kit, [more])
    });
    Column::new()
        .push(head)
        .push(blind)
        .push(said)
        .push(titles)
        .push(more)
        .into()
}

/// Why everything else stays out, each with what leads to those titles.
fn outs<'a>(kit: &Kit, rules: &Rules) -> Option<Element<'a, Message>> {
    let (some, reasons) = rules.out()?;
    let series = rules.has_series();
    let rows = reasons.into_iter().enumerate().map(|(at, one)| {
        let open = Asked {
            why: one.why,
            only: one.why.is_none().then_some(Only::Decided),
            ..Asked::newest(series)
        };
        let id = format!("out:{}", one.name);
        let share = meter(kit, &[(one.share, kit.ink(Ink::Dim))]);
        let some = label(kit, count(one.count.unsigned_abs()));
        let some = some.size(Type::Small).strong().ink(Ink::Text);
        let name = label(kit, one.name).size(Type::Small).medium();
        let line = Row::new()
            .push(name.ink(Ink::Text).width(Length::FillPortion(5)))
            .push(surface(Paint::none(), share).width(Length::FillPortion(7)))
            .push(some.right().width(kit.px(72.0)))
            .spacing(kit.px(16.0))
            .align_y(Alignment::Center);
        let row = ruled(kit, line)
            .height(40.0)
            .id(id)
            .on_press(Message::Offers(open));
        if at == 0 { row.first() } else { row }.into()
    });
    let head = bar(kit, "Why the rest stays out").note(some).whole();
    Some(column![head, Column::with_children(rows)].into())
}

/// What the changes do, below a form that lies over the rest.
fn meanwhile<'a>(kit: &Kit, rules: &Rules) -> Option<Element<'a, Message>> {
    let effect = rules.effect()?;
    let show = action(kit, "Show them")
        .id("rule:show")
        .on_press(Message::Taking(Action::Look(None)));
    Some(decision(kit, "", [show]).summary(effect).whole().into())
}

/// A rule to write in. That of a new source has its sections elsewhere.
fn written<'a>(
    kit: &Kit,
    form: &Form<'a>,
    has_sections: bool,
) -> Element<'a, Message> {
    let (place, draft, notes) = (form.place, form.draft, &form.notes);
    let edit = move |edit| Message::Taking(Action::Edit(place, edit));
    let kinds = form.has_kinds.then(|| {
        let kinds = [false, true].map(|series| (series, heading(series)));
        let kinds = segments(kit, kinds, &draft.series, move |series| {
            edit(Edit::Series(series))
        });
        group(kit, "For", None, kinds.fill().id("rule:kind"))
    });
    let library = choice(
        kit,
        form.libraries.clone(),
        form.library.as_ref(),
        move |id| edit(Edit::Library(id)),
    )
    .placeholder(CHOOSE)
    .width(Length::Fill)
    .id("rule:library");
    let heights =
        segments(kit, form.heights.clone(), &draft.height, move |height| {
            edit(Edit::Height(height))
        });
    let unsure = draft.asks_for_more().then(|| {
        let takes = segments(kit, TAKES, &draft.unsure, move |takes| {
            edit(Edit::Unsure(takes))
        });
        let takes = takes.fill().id("rule:unsure");
        group(kit, UNSURE, notes.unsure.as_ref(), takes)
    });
    let adult = match draft.series {
        true => "Series for adults",
        false => "Films for adults",
    };
    let note = notes.adult.clone();
    let adult = label(kit, adult).size(Type::Small).ink(Ink::Text);
    let word = if draft.adult { "On" } else { "Off" };
    let turn = switch(kit, draft.adult, move |on| edit(Edit::Adult(on)))
        .id("rule:adult")
        .beside(label(kit, word).ink(Ink::Text));
    let turn = Row::new()
        .push(note.map(|note| origin(kit, &Source::Pending, note)))
        .push(turn)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let adult = ends(adult, turn).gap(kit.px(space::GAP));
    let sections = has_sections.then(|| {
        let sections = sections(kit, form);
        group(kit, "Sections", notes.sections.as_ref(), sections)
    });
    Column::new()
        .push(kinds)
        .push(group(kit, "Into", notes.library.as_ref(), library))
        .push(sections)
        .push(spoken(kit, form))
        .push(group(
            kit,
            "Picture",
            notes.height.as_ref(),
            heights.fill().id("rule:height"),
        ))
        .push(unsure)
        .push(adult)
        .spacing(kit.px(20.0))
        .width(Length::Fill)
        .into()
}

/// The sections to take from, with how much is in each.
fn sections<'a>(kit: &Kit, form: &Form<'a>) -> Element<'a, Message> {
    let (place, draft) = (form.place, form.draft);
    let edit = move |edit| Message::Taking(Action::Edit(place, edit));
    let find = form.has_search.then(|| {
        field::text(kit, draft.find.as_str())
            .placeholder("Find a section")
            .icon(Icon::Search)
            .id("rule:find")
            .on_input(move |text| edit(Edit::Find(text)))
    });
    let every = draft.find.trim().is_empty().then(|| {
        let every = Choice {
            key: String::new(),
            name: ALL.into(),
            count: None,
            on: draft.all,
            is_new: false,
        };
        tick(kit, &every, edit(Edit::All(!draft.all)))
    });
    let rows = form.sections.iter().map(|one| {
        tick(kit, one, edit(Edit::Section(one.key.clone(), !one.on)))
    });
    let rows: Vec<_> = every.into_iter().chain(rows).collect();
    let tall = (rows.len() as f32 * kit.px(TICK)).min(kit.px(190.0));
    let rows = scroll(kit, Column::with_children(rows)).height(tall);
    let rows = surface(Paint::well(), rows).width(Length::Fill);
    Column::new()
        .push(find)
        .push(rows)
        .spacing(kit.px(10.0))
        .into()
}

/// How high a line of those is.
const TICK: f32 = 34.0;

fn tick<'a>(kit: &Kit, one: &Choice, turn: Message) -> Element<'a, Message> {
    let some = one.count.clone();
    let some =
        some.map(|some| label(kit, some).size(Type::Small).ink(Ink::Dim));
    let line = Row::new()
        .push(boxed(kit, 16.0, one.on, one.is_new))
        .push(
            label(kit, one.name.clone())
                .size(Type::Small)
                .ink(Ink::Text)
                .fill(),
        )
        .push(some)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    press(kit, line, |status| Paint {
        fill: status.hovered.then_some(tone::hover()),
        edges: Edges::on(Side::Bottom, tone::seam()),
        ..Paint::none()
    })
    .width(Length::Fill)
    .height(kit.px(TICK))
    .padding(kit.pad(0.0, space::GAP))
    .named(one.name.clone())
    .id(format!("rule:section:{}", one.key))
    .on_press(turn)
    .into()
}

/// The languages to take, the most frequent first.
fn spoken<'a>(kit: &Kit, form: &Form<'a>) -> Option<Element<'a, Message>> {
    if form.languages.is_empty() {
        return None;
    }
    let place = form.place;
    let chips = form.languages.iter().map(|one| {
        let edit = Edit::Language(one.key.clone(), !one.on);
        chip(kit, one, Message::Taking(Action::Edit(place, edit)))
    });
    let more = (form.more > 0).then(|| {
        let (name, copy) = (format!("{} more", form.more), *kit);
        let word = label(kit, name.clone()).size(Type::Small);
        press(kit, word, move |status| coloured(&copy, status, true))
            .padding(kit.pad(0.0, 10.0))
            .height(kit.px(32.0))
            .named(name)
            .id("rule:languages")
            .on_press(Message::Taking(Action::Languages(true)))
            .into()
    });
    let chips = Row::with_children(chips.chain(more))
        .spacing(kit.px(6.0))
        .align_y(Alignment::Center)
        .wrap();
    Some(group(
        kit,
        "Spoken in",
        form.notes.languages.as_ref(),
        chips,
    ))
}

fn chip<'a>(kit: &Kit, one: &Choice, turn: Message) -> Element<'a, Message> {
    let (on, is_new) = (one.on, one.is_new);
    let copy = *kit;
    let some = one.count.clone();
    let some = some.map(|some| {
        let ink = if on { Ink::Soft } else { Ink::Dim };
        label(kit, some).size(Type::Small).ink(ink)
    });
    let word = Row::new()
        .push(label(kit, one.name.clone()).size(Type::Small))
        .push(some)
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    press(kit, word, move |status| {
        let fill = match (status.pressed, on, status.hovered) {
            (true, ..) => tone::pressed(),
            (_, true, _) => tone::selected(),
            (_, _, true) => tone::hover(),
            _ => tone::well(),
        };
        let line = match (is_new, on) {
            (true, _) => copy.ink(Ink::Lead),
            (_, true) => copy.mark(),
            (_, false) => tone::seam_strong(),
        };
        let ink = if on { Ink::Text } else { Ink::Soft };
        Paint::fill(fill)
            .edges(Edges::all(line))
            .text(copy.ink(ink))
    })
    .padding(kit.pad(0.0, 10.0))
    .height(kit.px(32.0))
    .named(one.name.clone())
    .id(format!("rule:language:{}", one.key))
    .on_press(turn)
    .into()
}

/// A source that nothing has come from yet, because nobody has said what
/// should. That is the first thing to do, and it makes its first rule.
pub(super) fn first<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
    narrow: bool,
) -> Parts<'a, Message> {
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let series = rules.has_series();
    let bar = sources.first();
    let single = match series {
        true => "Choose single series",
        false => "Choose single films",
    };
    let single = action(kit, single)
        .id("source:single")
        .on_press(Message::Offers(Asked::newest(series)));
    let take = action(kit, "Take them in")
        .lead()
        .id("rules:apply")
        .busy(rules.is_saving())
        .disabled(!bar.can_save)
        .on_press(Message::Taking(Action::Save));
    let below = unsaved(kit, bar, [single, take]);
    let work = move |kit: &Kit, room: Size| {
        let sides = columns(kit, room.width);
        let [left, right] = sides.unwrap_or([room.width; 2]);
        let is_wide = sides.is_some();
        let asks = asks(desk, kit, one);
        let comes = comes(desk, kit, one, right, is_wide);
        let all = match is_wide {
            true => {
                let both = [tile(asks, left), tile(comes, right)];
                lines(kit, room.height, None, beside(kit, both))
            }
            false => stacked([asks, comes]),
        };
        let more = narrow
            .then(|| inline(kit, ONE, padded(kit, rule(desk, kit)), None));
        column![all].push(more).into()
    };
    let top = move |kit: &Kit, wide| top(desk, kit, one, wide);
    let main = middle(desk, kit, top, work, Some(below));
    let along =
        (!narrow).then(|| pane(kit, ONE, padded(kit, rule(desk, kit)), None));
    Parts::new(main).inspector(ALONG, along)
}

/// The rule that this makes, without its sections.
fn rule<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let form = desk.console.sources.form();
    let form = form.map(|form| written(kit, &form, false));
    Column::new()
        .push(form)
        .push(prose(kit, LATER, Type::Small, Ink::Dim))
        .spacing(kit.px(20.0))
        .into()
}

/// What its catalogue has so far, section by section, to choose from.
fn asks<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Origin,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let clock = desk.console.clock();
    let now = one.refresh.as_ref().filter(|look| look.is_running());
    let so_far = so_far(one);
    let running = now.map(|now| {
        let words = label(kit, now.so_far(clock)).size(Type::Small);
        let done = now.done().map(|done| meter(kit, &[(done, kit.mark())]));
        let all = Column::new()
            .push(words.ink(Ink::Live).fill())
            .push(done)
            .spacing(kit.px(space::SMALL));
        surface(Paint::none(), all)
            .width(Length::Fill)
            .padding(kit.pad(space::GAP, space::EDGE))
            .edge(Side::Bottom, tone::seam())
    });
    let (title, note) = FIRST;
    let head = bar(kit, title).note(note).whole();
    let head = if sources.has_both() {
        let kinds = [false, true].map(|series| (series, heading(series)));
        let kinds =
            segments(kit, kinds, &sources.rules.has_series(), |series| {
                Message::Taking(Action::Begin(series))
            });
        head.trail(kinds.id("rules:kinds"))
    } else {
        head
    };
    let rows = sources.form().map(|form| {
        let (place, draft) = (form.place, form.draft);
        let edit = move |edit| Message::Taking(Action::Edit(place, edit));
        let films = if draft.series { "series" } else { "films" };
        let every = Give {
            id: "first:all".into(),
            name: ALL.into(),
            note: String::new(),
            aside: String::new(),
            picture: None,
            on: draft.all,
            turn: Some(edit(Edit::All(!draft.all))),
        };
        let rows = form.sections.into_iter().map(move |one| {
            let some = one.count;
            let some = some.map(|some| format!("{some} {films}{so_far}"));
            Give {
                id: format!("first:{}", one.key),
                name: one.name,
                note: String::new(),
                aside: some.unwrap_or_default(),
                picture: None,
                on: one.on,
                turn: Some(edit(Edit::Section(one.key, !one.on))),
            }
        });
        let rows = std::iter::once(every).chain(rows);
        Column::with_children(rows.map(|one| give(kit, one)))
    });
    Column::new().push(running).push(head).push(rows).into()
}

/// Titles that would come in with that.
fn comes<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &Origin,
    room: f32,
    is_wide: bool,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let some = rules.would_come();
    let some = some.map(|some| format!("{some}{}", so_far(one)));
    let head = bar(kit, "What would come in");
    let head = head.note(some.unwrap_or_default()).whole();
    if let Some(words) = sources.awaits() {
        return column![head, help(kit, words, Ink::Dim)].into();
    }
    let cards = rules.titles().iter().map(Card::offered).collect();
    let place = Place {
        room,
        is_wide,
        lines: (!is_wide).then_some(2),
    };
    column![head, wall(desk, kit, cards, place)].into()
}

/// What to add to a number while there can be more.
fn so_far(one: &Origin) -> &'static str {
    let is_running = one.refresh.as_ref().is_some_and(|one| one.is_running());
    if is_running { " so far" } else { "" }
}
