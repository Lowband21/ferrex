//! What is taken from a source by itself.

use super::{TICKED, lost, ticked, which, within};
use crate::{pages::Parts, window::Window};
use ferrex_console::{
    clock::count,
    desk::{Message, Tab},
    health::Remedy,
    sources::{
        rules::{
            ADULT, Action, CHOOSE, Draft, Edit, Extent, HEIGHT, LANGUAGES,
            LIBRARY, NONE, SECTIONS, UNSURE, Words, heading,
        },
        shown::RULES,
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, above, action, bar, choice, decision, field, icon,
    label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, segments, setting, space, statement, surface,
    switch, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row},
};

/// So many sections can be seen at once, and more need a search.
const FEW: usize = 12;
/// The most height that they take together.
const TOGETHER: f32 = 232.0;

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let Some(source) = sources.open().filter(|_| rules.is_known()) else {
        let Some(why) = rules.trouble() else {
            return Parts::waiting(desk, kit);
        };
        let title = "The rules cannot be shown";
        let again = Message::Tab(Tab::Taking);
        return Parts::new(panel(lost(kit, title, why, again)));
    };
    let head = statement(kit, format!("What is taken from {}", source.name))
        .note(RULES, Ink::Dim)
        .trail(which(desk, kit, Tab::Taking));
    let content = Column::new()
        .push(head)
        .extend(of(desk, kit, false))
        .extend(of(desk, kit, true));
    let said = match (rules.wrong(), rules.preview()) {
        (Some(wrong), _) => Some((Icon::TriangleAlert, Ink::Attention, wrong)),
        (None, seen) => seen.map(|words| (Icon::Eye, Ink::Live, words)),
    };
    let said = said.map(|(sign, ink, words)| {
        let line = Row::new()
            .push(icon(kit, sign).ink(ink))
            .push(prose(kit, words, Type::Body, Ink::Text).width(Length::Fill))
            .spacing(kit.px(space::GAP));
        surface(Paint::fill(tone::raised()), line)
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam_strong())
    });
    let page = Column::new().push(scroll(kit, content)).push(said);
    Parts::new(above(panel(page), Some(buttons(desk, kit))))
}

/// The rules for films, or those for series.
fn of<'a>(
    desk: &'a Window,
    kit: &Kit,
    series: bool,
) -> Vec<Element<'a, Message>> {
    let all: Vec<_> = desk.console.sources.rules.of(series).collect();
    let add = action(kit, "Add a rule")
        .icon(Icon::Plus)
        .id(format!("rule:add:{series}"));
    let add = desk.offer(add, Message::Taking(Action::Add(series)));
    let note = if all.is_empty() { NONE } else { "" };
    let head = bar(kit, heading(series)).note(note).action(add);
    let many = all.len() > 1;
    let all = all.into_iter().enumerate().flat_map(|(nth, (at, draft))| {
        let name = match many {
            true => format!("Rule {}", nth + 1),
            false => "Rule".into(),
        };
        rule(desk, kit, at, name, draft)
    });
    std::iter::once(head.into()).chain(all).collect()
}

/// A part of a rule: what it is called, what it means, and its control.
fn part<'a>(
    kit: &Kit,
    (name, help): Words,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    setting(kit, name, control).help(help).plain().into()
}

fn rule<'a>(
    desk: &'a Window,
    kit: &Kit,
    at: usize,
    name: String,
    draft: &'a Draft,
) -> Vec<Element<'a, Message>> {
    let edit = move |edit| Message::Taking(Action::Edit(at, edit));
    let id = |part: &str| format!("rule:{at}:{part}");
    let head = Row::new()
        .push(label(kit, name).strong().fill())
        .push(
            action(kit, "Remove")
                .quiet()
                .icon(Icon::X)
                .id(id("remove"))
                .on_press(Message::Taking(Action::Remove(at))),
        )
        .align_y(Alignment::Center);
    let extents = Extent::ALL.map(|one| (one, one.title()));
    let extents = segments(kit, extents, &draft.extent, move |extent| {
        edit(Edit::Extent(extent))
    });
    let mut all: Vec<Element<'a, Message>> = vec![
        ruled(kit, head).measured().height(44.0).into(),
        part(kit, LIBRARY, library(desk, kit, at, draft)),
        part(
            kit,
            (SECTIONS, draft.extent.help()),
            extents.id(id("extent")),
        ),
    ];
    if draft.extent == Extent::Picked {
        return all;
    }
    if draft.extent == Extent::Some {
        all.push(sections(desk, kit, at, draft));
    }
    let languages = field::text(kit, &draft.languages)
        .placeholder("All")
        .id(id("languages"))
        .on_input(move |text| edit(Edit::Languages(text)))
        .on_submit(Message::Taking(Action::Preview));
    let heights =
        segments(kit, draft.heights(), &draft.height, move |height| {
            edit(Edit::Height(height))
        });
    let adult = switch(kit, draft.adult, move |on| edit(Edit::Adult(on)));
    all.extend([
        part(kit, LANGUAGES, languages),
        part(kit, HEIGHT, heights.id(id("height"))),
        part(kit, ADULT, adult.id(id("adult"))),
    ]);
    if draft.asks_for_more() {
        let unsure =
            switch(kit, draft.unsure, move |on| edit(Edit::Unsure(on)));
        all.push(part(kit, UNSURE, unsure.id(id("unsure"))));
    }
    all
}

/// Where its titles go. Without a library for them, there is a way to one.
fn library<'a>(
    desk: &'a Window,
    kit: &Kit,
    at: usize,
    draft: &'a Draft,
) -> Option<Element<'a, Message>> {
    let fit = draft.libraries(desk.console.libraries.as_ref());
    if fit.is_empty() {
        let add = Remedy::OpenLibrary { id: String::new() };
        let add =
            desk.offer(action(kit, "Add a library"), Message::Remedy(add));
        return add.map(Element::from);
    }
    let choice = choice(kit, fit, draft.library.as_ref(), move |library| {
        Message::Taking(Action::Edit(at, Edit::Library(library)))
    });
    let choice = choice.placeholder(CHOOSE).width(Length::Fill);
    Some(choice.id(format!("rule:{at}:library")).into())
}

/// The sections to choose from, each with how much is in it.
fn sections<'a>(
    desk: &'a Window,
    kit: &Kit,
    at: usize,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let known = sources.sections(draft.series).count();
    let edit = move |edit| Message::Taking(Action::Edit(at, edit));
    let find = (known > FEW).then(|| {
        field::text(kit, &draft.find)
            .icon(Icon::Search)
            .placeholder("Words in a section")
            .id(format!("rule:{at}:find"))
            .on_input(move |text| edit(Edit::Find(text)))
    });
    let rows = draft.choices(sources.sections(draft.series));
    let rows = rows.map(|(one, on)| {
        let id = format!("rule:{at}:section:{}", one.key);
        let titles = count(one.titles.unsigned_abs());
        let turn = edit(Edit::Section(one.key.clone(), !on));
        ticked(kit, &id, one.name.clone(), Some(titles), on, turn)
    });
    let rows: Vec<_> = rows.collect();
    let height = (rows.len() as f32 * TICKED).clamp(TICKED, TOGETHER);
    let rows = scroll(kit, Column::with_children(rows));
    let rows = surface(Paint::well(), rows)
        .width(Length::Fill)
        .height(kit.px(height));
    let chosen = label(kit, draft.chosen(known));
    let all = Column::new()
        .push(find)
        .push(rows)
        .push(chosen.size(Type::Small).ink(Ink::Dim))
        .spacing(kit.px(space::SMALL));
    within(kit, surface(Paint::none(), all).measured(kit))
}

/// The bar at the bottom. Nothing is saved before somebody has seen what it
/// would take.
fn buttons<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let rules = &desk.console.sources.rules;
    let (changed, looks) = (rules.is_changed(), rules.needs_a_look());
    let bar = rules.bar();
    let discard = action(kit, "Discard")
        .id("rules:discard")
        .disabled(!changed)
        .on_press(Message::Taking(Action::Discard));
    let preview = action(kit, "Preview")
        .id("rules:preview")
        .disabled(!changed)
        .on_press(Message::Taking(Action::Preview));
    let save = action(kit, "Save")
        .id("rules:save")
        .disabled(!changed || looks)
        .on_press(Message::Taking(Action::Save));
    let all = match looks {
        true => [discard, preview.lead(), save],
        false => [discard, preview, save.lead()],
    };
    decision(kit, bar.next, all)
        .summary(bar.title)
        .busy(rules.is_looking() || rules.is_saving())
        .into()
}
