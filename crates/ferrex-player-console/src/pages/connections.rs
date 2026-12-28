//! Programs that bring films and series, places that messages go to, and
//! keys for other programs.

use super::{
    Parts, ink, known, libraries::turned, offered, settings::attended,
};
use crate::window::Window;
use ferrex_console::{
    connections::{
        By, Connections, Folder, May, Part, Program, Wish,
        draft::{Asked, Blank, Draft, Edit, SENT, Way},
        shown::Row as Line,
    },
    desk::{Message, Subject},
    question::Question,
};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Seam, Type,
    action::{Action, action},
    attention, bar, code, empty, entry, field, footer, icon, label,
    paint::{Paint, Side},
    panel, prose, ruled, scroll, segments, space, statement, surface, tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column},
};

const DETAILS: Seam = inspector_seam("connections.details");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let Some(all) = &desk.console.connections else {
        return Parts::waiting(desk, kit);
    };
    let part = Part::on(desk.tab).unwrap_or(Part::Program);
    let mistakes = desk.mistakes().map(|need| attended(desk, kit, need));
    let content = Column::with_children(mistakes);
    let add = action(kit, part.add()).icon(Icon::Plus);
    let rows = all.rows(part, desk.console.clock());
    let list: Element<'_, Message> = if rows.is_empty() {
        let add = desk.offer(add.lead(), Message::Connect(part));
        let first = empty(kit, sign(part.sign()), part.title(), part.invites());
        content.push(first.action(add)).into()
    } else {
        let head = statement(kit, all.summary(part))
            .note(part.purpose(), Ink::Dim)
            .trail(desk.offer(add, Message::Connect(part)));
        let rows = rows.into_iter().map(|one| row(desk, kit, part, one));
        let note = format!("{}.", all.note());
        let note = prose(kit, note, Type::Small, Ink::Dim);
        let note = surface(Paint::none(), note)
            .measured(kit)
            .padding(kit.px(space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam());
        scroll(kit, content.push(head).extend(rows).push(note)).into()
    };
    let details = match (&desk.connection, &desk.subject) {
        (Some(draft), _) => Some(form(desk, kit, draft)),
        (None, Some(Subject::Connection(part, id))) => {
            explained(desk, kit, all, *part, id)
        }
        _ => None,
    };
    Parts::new(panel(list)).inspector(DETAILS, details)
}

fn row<'a>(
    desk: &'a Window,
    kit: &Kit,
    part: Part,
    one: Line,
) -> Element<'a, Message> {
    let subject = Subject::Connection(part, one.id.clone());
    entry(kit, one.name)
        .icon(sign(one.sign))
        .detail(one.status, ink(one.mood))
        .aside(one.last, one.what)
        .selected(desk.is_subject(&subject))
        .id(format!("connection:{}", one.id))
        .on_press(Message::Look(subject))
        .into()
}

/// A sign by its name in the shared core.
fn sign(name: &str) -> Icon {
    match name {
        "film" => Icon::Film,
        "tv" => Icon::Tv,
        "bell" => Icon::Bell,
        "message-square" => Icon::MessageSquare,
        "mail" => Icon::Mail,
        "webhook" => Icon::Webhook,
        "key-round" => Icon::KeyRound,
        _ => Icon::Plug,
    }
}

fn title<'a>(kit: &Kit, words: &'a str) -> Element<'a, Message> {
    surface(Paint::none(), label(kit, words).strong())
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    all: &'a Connections,
    part: Part,
    id: &'a str,
) -> Option<Element<'a, Message>> {
    let clock = desk.console.clock();
    let (name, trouble, facts) = match part {
        Part::Program => {
            let one = all.program(id)?;
            (&one.name, one.trouble(), one.facts(clock))
        }
        Part::Target => {
            let one = all.target(id)?;
            (&one.name, one.trouble(), one.facts(clock))
        }
        Part::Key | Part::Unknown => {
            let one = all.key(id)?;
            (&one.name, one.trouble(), one.facts(clock))
        }
    };
    let trouble = trouble.map(|(title, why)| attention(kit, title, why));
    let facts = surface(Paint::none(), known(kit, facts))
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill);
    let mut content = Column::new().push(trouble).push(facts);
    let program = all.program(id).filter(|_| part == Part::Program);
    let program = program.filter(|one| one.folders.len() + one.hidden > 0);
    if let Some(one) = program {
        let folders = one.folders.iter();
        content = content
            .push(title(kit, "Folders"))
            .extend(folders.map(|folder| place(desk, kit, one, folder)))
            .push(kept_back(kit, one.hidden));
    }
    let end = Question::Disconnect {
        part,
        id: id.to_owned(),
        name: name.clone(),
    };
    let busy = desk.console.is_busy(&end.about());
    let ends = action(kit, end.yes()).danger().busy(busy);
    let more = all.tries(part, id).map(|(word, tries)| {
        let busy = desk.console.is_busy(&format!("try {id}"));
        let change = action(kit, "Change");
        [
            desk.offer(action(kit, word).busy(busy), tries),
            desk.offer(change, Message::Reconnect(part, id.to_owned())),
        ]
    });
    let more = more.into_iter().flatten();
    let ends = desk.offer(ends, Message::Ask(end));
    let actions = offered(std::iter::once(ends).chain(more));
    let all = Column::new()
        .push(bar(kit, name.as_str()))
        .push(scroll(kit, content))
        .push(actions.map(|all| footer(kit, all)));
    Some(surface(Paint::fill(tone::raised()), all).fill().into())
}

/// A folder of a program, what it is here, and what helps if that is nothing.
fn place<'a>(
    desk: &Window,
    kit: &Kit,
    of: &Program,
    folder: &'a Folder,
) -> Element<'a, Message> {
    let (status, mood) = folder.status();
    let help = folder
        .help(of)
        .and_then(|(word, help)| desk.offer(action(kit, word).quiet(), help));
    let words = column![
        label(kit, folder.there.as_str())
            .elide(Elide::Middle)
            .fill(),
        prose(kit, status, Type::Small, ink(mood)),
    ]
    .width(Length::Fill);
    let line = Row::new()
        .push(icon(kit, Icon::Folder).ink(Ink::Dim))
        .push(words)
        .push(help)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    ruled(kit, line)
        .height(56.0)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .into()
}

/// Folders that are not listed, if there are any.
fn kept_back<'a>(kit: &Kit, hidden: usize) -> Option<Element<'a, Message>> {
    let words = prose(kit, Folder::hidden(hidden)?, Type::Small, Ink::Dim);
    let line = surface(Paint::none(), words)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam());
    Some(line.into())
}

/// Something new, or something that somebody changes.
fn form<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let edit = Message::EditConnection;
    let padded = |content: Column<'a, Message>| {
        surface(Paint::none(), content.spacing(kit.px(space::GAP)))
            .padding(kit.px(space::EDGE))
            .width(Length::Fill)
    };
    if !draft.made.is_empty() {
        let made = draft.made.iter().map(|(name, text)| {
            code(kit, *name, text.as_str(), Message::Copy(text.clone()))
        });
        let content = Column::with_children(made).push(prose(
            kit,
            draft.once(),
            Type::Body,
            Ink::Soft,
        ));
        let done = action(kit, "Done").lead().on_press(Message::Close);
        let all = column![
            bar(kit, draft.text(Blank::Name)),
            scroll(kit, padded(content)),
            footer(kit, [done]),
        ];
        return surface(Paint::fill(tone::raised()), all).fill().into();
    }

    let mut first = Column::new();
    if draft.id.is_none() && draft.part == Part::Program {
        let ways = Way::ALL.map(|way| (way, way.title()));
        let ways =
            segments(kit, ways, &draft.way, move |way| edit(Edit::Way(way)));
        let help = format!("{}.", draft.way.help());
        first = first.push(asked(kit, "It is set up", ways)).push(prose(
            kit,
            help,
            Type::Small,
            Ink::Dim,
        ));
    }
    if draft.id.is_none() && draft.part == Part::Target {
        let ways = By::ALL.map(|by| (by, by.title()));
        let ways = segments(kit, ways, &draft.by, move |by| edit(Edit::By(by)));
        first = first.push(ways);
    }
    let asks = draft.asks().iter();
    first = first.extend(asks.map(|one| blank(desk, kit, draft, one)));
    if draft.part == Part::Key {
        let levels = May::ALL.map(|may| (may, may.title()));
        let levels =
            segments(kit, levels, &draft.may, move |may| edit(Edit::May(may)));
        first = first.push(asked(kit, "It may", levels)).push(prose(
            kit,
            draft.may.help(),
            Type::Small,
            Ink::Dim,
        ));
    }
    if draft.makes() {
        first = first.push(prose(kit, draft.once(), Type::Body, Ink::Soft));
    }
    let more = draft.asks_more().iter();
    let more = more.map(|one| blank(desk, kit, draft, one));
    let more = Column::new().extend(more);
    let mut content = Column::new().push(padded(first));
    if let Some(found) = &draft.found {
        let folders = found.folders.iter().enumerate();
        let folders = folders.map(|(at, folder)| mapped(kit, at, folder));
        let head = match draft.answered {
            true => told(kit, found.title()),
            false => title(kit, "Folders"),
        };
        let hidden = kept_back(kit, found.hidden);
        content = content.push(head).extend(folders).push(hidden);
    }
    if !draft.asks_more().is_empty() {
        content = content.push(padded(more));
    }
    if draft.part == Part::Target {
        let wishes = Wish::ALL.map(|wish| {
            let on = draft.wants.contains(&wish);
            let turn = move |on| edit(Edit::Wish(wish, on));
            turned(kit, wish.title(), wish.help(), on, turn)
        });
        content = content
            .push(title(kit, "It hears when"))
            .push(padded(Column::with_children(wishes)));
    }
    let answer: Option<Element<'_, Message>> =
        match (&draft.wrong, draft.arrived) {
            (Some((title, why)), _) => {
                Some(attention(kit, *title, format!("{why}.")).into())
            }
            (None, true) => Some(told(kit, format!("{SENT}."))),
            (None, false) => None,
        };
    let all = Column::new()
        .push(bar(kit, draft.title()))
        .push(scroll(kit, content))
        .push(answer)
        .push(footer(kit, buttons(kit, draft)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

fn buttons<'a>(kit: &Kit, draft: &Draft) -> Vec<Action<'a, Message>> {
    let look = draft.needs_a_look();
    let save = action(kit, draft.saves())
        .busy(draft.sending)
        .on_press_maybe((!look).then_some(Message::SaveConnection));
    let trying = draft.tries().map(|word| {
        let button = action(kit, word)
            .busy(draft.trying)
            .on_press(Message::TryDraft);
        if look { button.lead() } else { button }
    });
    let cancel = action(kit, "Cancel").on_press(Message::Close);
    let save = if look { save } else { save.lead() };
    std::iter::once(cancel)
        .chain(trying)
        .chain([save])
        .collect()
}

/// Good news, with a check before them.
fn told<'a>(kit: &Kit, words: String) -> Element<'a, Message> {
    let line = Row::new()
        .push(icon(kit, Icon::Check).ink(Ink::Live))
        .push(prose(kit, words, Type::Body, Ink::Text))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    surface(Paint::none(), line)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}

fn asked<'a>(
    kit: &Kit,
    name: &'a str,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let name = label(kit, name).size(Type::Small).ink(Ink::Dim);
    let control: Element<'a, Message> = control.into();
    column![name, control].spacing(kit.px(space::TINY)).into()
}

/// A field with its name above it, and below it what helps to fill it in.
fn blank<'a>(
    desk: &'a Window,
    kit: &Kit,
    draft: &'a Draft,
    one: &'static Asked,
) -> Element<'a, Message> {
    let (blank, id) = (one.blank, one.blank.id());
    let text = draft.text(blank);
    let control = if blank.is_secret() {
        let shown = desk.revealed.as_deref() == Some(id);
        field::secret(kit, text, shown, Message::Reveal(id.into()))
    } else {
        field::text(kit, text)
    };
    let submit = match draft.needs_a_look() {
        true => Message::TryDraft,
        false => Message::SaveConnection,
    };
    let control = control
        .placeholder(draft.example(one))
        .id(id)
        .on_input(move |text| Message::EditConnection(Edit::Text(blank, text)))
        .on_submit(submit);
    let help = (!one.help.is_empty())
        .then(|| prose(kit, one.help, Type::Small, Ink::Dim));
    let offer = draft.offers(blank).map(|(words, edit)| {
        action(kit, words)
            .id("connection-offer")
            .on_press(Message::EditConnection(edit))
    });
    Column::new()
        .push(asked(kit, one.name, control))
        .push(help)
        .push(offer)
        .spacing(kit.px(space::TINY))
        .into()
}

/// A folder of the program, with a field for what it is called here.
fn mapped<'a>(
    kit: &Kit,
    at: usize,
    folder: &'a Folder,
) -> Element<'a, Message> {
    let turn = |there: String, here: String| {
        Message::EditConnection(Edit::Folder(there, here))
    };
    let there = folder.there.clone();
    let leave = folder.is_lost().then(|| {
        action(kit, "Leave it out")
            .quiet()
            .id(format!("connection-leave-{at}"))
            .on_press(turn(there.clone(), String::new()))
    });
    let head = Row::new()
        .push(icon(kit, Icon::Folder).ink(Ink::Dim))
        .push(
            label(kit, folder.there.as_str())
                .strong()
                .elide(Elide::Middle)
                .fill(),
        )
        .push(leave)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let control = field::text(kit, folder.written())
        .placeholder(Folder::EXAMPLE)
        .id(format!("connection-folder-{at}"))
        .on_input(move |here| turn(there.clone(), here));
    let (words, mood) = folder.belongs();
    let content =
        column![head, control, prose(kit, words, Type::Small, ink(mood)),]
            .spacing(kit.px(space::TINY));
    surface(Paint::none(), content)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam())
        .into()
}
