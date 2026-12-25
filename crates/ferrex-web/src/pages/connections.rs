//! Programs that bring films and series, places that messages go to, and
//! keys for other programs.

use super::{Parts, libraries::turned, settings::attended};
use crate::{
    bench::Bench,
    controls::{
        Action, Field, action, attention, bar, code, empty, entry, facts,
        footer, ink, segments, sign, statement,
    },
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    connections::{
        By, Connections, Folder, May, Part, Program, Wish,
        draft::{Asked, Blank, Draft, Edit, SENT, Way},
        shown::Row,
    },
    desk::{Message, Subject},
    question::Question,
};

const DETAILS: Seam = details_seam("connections.details");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(all) = &desk.console.connections else {
        return Parts::waiting();
    };
    let part = Part::on(desk.tab).unwrap_or(Part::Program);
    let mistakes = desk.mistakes().map(|need| attended(bench, need));
    let add = action(part.add()).sign("plus");
    let add = add.on_press(Message::Connect(part));
    let rows = all.rows(part, desk.console.clock());
    let main = if rows.is_empty() {
        rsx! {
            {mistakes}
            {empty(part.sign(), part.title(), &part.invites())}
            div { class: "first", {add.lead().view(bench)} }
        }
    } else {
        let add = add.view(bench);
        let rows = rows.into_iter().map(|one| row(bench, part, one));
        rsx! {
            div { class: "scroll",
                {mistakes}
                {statement(&all.summary(part), Some(part.purpose()), Some(add))}
                {rows}
                p { class: "aside-note connection-file", "{all.note()}." }
            }
        }
    };
    let details = match (&desk.connection, &desk.subject) {
        (Some(draft), _) => Some(form(bench, draft)),
        (None, Some(Subject::Connection(part, id))) => {
            explained(bench, all, *part, id)
        }
        _ => None,
    };
    Parts::new(main).details(DETAILS, details)
}

fn row(bench: Bench, part: Part, one: Row) -> Element {
    let subject = Subject::Connection(part, one.id);
    entry(one.name)
        .sign(one.sign)
        .detail(one.status, ink(one.mood))
        .aside(one.last, one.what)
        .selected(bench.desk.read().is_subject(&subject))
        .on_press(Message::Look(subject))
        .view(bench)
}

fn explained(
    bench: Bench,
    all: &Connections,
    part: Part,
    id: &str,
) -> Option<Element> {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let (name, trouble, known) = match part {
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
    let trouble =
        trouble.map(|(title, detail)| attention(title, &detail, None));
    let program = all.program(id).filter(|_| part == Part::Program);
    let folders = program.into_iter().flat_map(|one| {
        let folders = one.folders.iter();
        folders.map(|folder| place(bench, one, folder))
    });
    let hidden = program.and_then(|one| Folder::hidden(one.hidden));
    let has_folders =
        program.is_some_and(|one| one.folders.len() + one.hidden > 0);
    let end = Question::Disconnect {
        part,
        id: id.to_owned(),
        name: name.clone(),
    };
    let busy = |about: &str| desk.console.is_busy(about);
    let end = action(end.yes())
        .danger()
        .busy(busy(&end.about()))
        .on_press(Message::Ask(end));
    let more = all.tries(part, id).map(|(word, tries)| {
        [
            action(word)
                .busy(busy(&format!("try {id}")))
                .on_press(tries),
            action("Change").on_press(Message::Reconnect(part, id.to_owned())),
        ]
    });
    let actions = std::iter::once(end).chain(more.into_iter().flatten());
    Some(rsx! {
        {bar(name, "", vec![])}
        div { class: "scroll",
            {trouble}
            {facts(known)}
            if has_folders {
                section { class: "why devices",
                    h3 { "Folders" }
                    {folders}
                    if let Some(hidden) = hidden {
                        p { class: "dim", "{hidden}" }
                    }
                }
            }
        }
        {footer(bench, actions)}
    })
}

/// A folder of a program, what it is here, and what helps if that is nothing.
fn place(bench: Bench, of: &Program, folder: &Folder) -> Element {
    let (status, mood) = folder.status();
    let help = folder
        .help(of)
        .map(|(word, help)| action(word).quiet().on_press(help).view(bench));
    rsx! {
        div { key: "{folder.there}", class: "device",
            {sign("folder")}
            div {
                b { "{folder.there}" }
                p { class: ink(mood), "{status}" }
            }
            {help}
        }
    }
}

/// Something new, or something that somebody changes.
fn form(bench: Bench, draft: &Draft) -> Element {
    if !draft.made.is_empty() {
        let done = action("Done").lead().on_press(Message::Close);
        let made = draft.made.iter();
        let made = made.map(|(name, text)| code(bench, name, text.clone()));
        return rsx! {
            {bar(draft.text(Blank::Name), "", vec![])}
            div { class: "scroll",
                {made}
                p { class: "help", "{draft.once()}" }
            }
            {footer(bench, [done])}
        };
    }
    let edit = move |edit| bench.act(Message::EditConnection(edit));
    let ways = match (draft.part, &draft.id) {
        (Part::Program, None) => {
            let ways = Way::ALL.map(|way| (way, way.title().to_owned()));
            let ways = segments(ways, &draft.way, false, move |way| {
                edit(Edit::Way(way));
            });
            Some(rsx! {
                h3 { "It is set up" }
                div { class: "connection-ways", {ways} }
                p { class: "dim", "{draft.way.help()}." }
            })
        }
        (Part::Target, None) => {
            let ways = By::ALL.map(|by| (by, by.title().to_owned()));
            let ways =
                segments(ways, &draft.by, false, move |by| edit(Edit::By(by)));
            Some(rsx! { div { class: "connection-ways", {ways} } })
        }
        _ => None,
    };
    let asks = draft.asks().iter().map(|one| blank(bench, draft, one));
    let level = (draft.part == Part::Key).then(|| {
        let levels = May::ALL.map(|may| (may, may.title().to_owned()));
        let levels = segments(levels, &draft.may, false, move |may| {
            edit(Edit::May(may));
        });
        rsx! {
            h3 { "It may" }
            div { class: "connection-ways", {levels} }
            p { class: "dim", "{draft.may.help()}" }
        }
    });
    let found = draft.found.as_ref().map(|found| {
        let folders = found.folders.iter().enumerate();
        let folders = folders.map(|(at, folder)| mapped(bench, at, folder));
        let hidden = Folder::hidden(found.hidden);
        rsx! {
            if draft.answered {
                h3 { class: "connection-answer",
                    {sign("check")}
                    "{found.title()}"
                }
            } else {
                h3 { "Folders" }
            }
            {folders}
            if let Some(hidden) = hidden { p { class: "dim", "{hidden}" } }
        }
    });
    let more = draft.asks_more().iter().map(|one| blank(bench, draft, one));
    let wishes = Wish::ALL.into_iter().map(|wish| {
        let on = draft.wants.contains(&wish);
        let turn = move |on| edit(Edit::Wish(wish, on));
        rsx! {
            div { key: "{wish.title()}",
                {turned(wish.title(), wish.help(), on, turn)}
            }
        }
    });
    let wrong = draft.wrong.as_ref();
    let wrong =
        wrong.map(|(title, why)| attention(title, &format!("{why}."), None));
    rsx! {
        {bar(&draft.title(), "", vec![])}
        div {
            class: "scroll form",
            "aria-busy": "{draft.sending}",
            {ways}
            {asks}
            {level}
            if draft.makes() {
                p { class: "connection-once", "{draft.once()}" }
            }
            {found}
            {more}
            if draft.part == Part::Target {
                h3 { "It hears when" }
                {wishes}
            }
        }
        {wrong}
        if draft.arrived {
            p { class: "connection-sent", role: "status",
                {sign("check")}
                "{SENT}."
            }
        }
        {footer(bench, buttons(draft))}
    }
}

fn buttons(draft: &Draft) -> Vec<Action> {
    let look = draft.needs_a_look();
    let save = action(draft.saves())
        .busy(draft.sending)
        .on_press_maybe((!look).then_some(Message::SaveConnection));
    let trying = draft.tries().map(|word| {
        let button =
            action(word).busy(draft.trying).on_press(Message::TryDraft);
        if look { button.lead() } else { button }
    });
    let cancel = action("Cancel").on_press(Message::Close);
    let save = if look { save } else { save.lead() };
    std::iter::once(cancel)
        .chain(trying)
        .chain([save])
        .collect()
}

/// A field with its name above it, and below it what helps to fill it in.
fn blank(bench: Bench, draft: &Draft, one: &Asked) -> Element {
    let desk = bench.desk.read();
    let (blank, id) = (one.blank, one.blank.id());
    let field = Field {
        id: id.into(),
        name: one.name.into(),
        text: draft.text(blank).into(),
        placeholder: draft.example(one).into(),
        secret: blank.is_secret(),
        shown: desk.revealed.as_deref() == Some(id),
        ..Field::default()
    };
    let submit = match draft.needs_a_look() {
        true => Message::TryDraft,
        false => Message::SaveConnection,
    };
    let submit: Box<dyn Fn()> = Box::new(move || bench.act(submit.clone()));
    let typed = move |text| {
        bench.act(Message::EditConnection(Edit::Text(blank, text)));
    };
    let field = field.view(typed, Some(submit), None);
    let offer = draft.offers(blank).map(|(words, edit)| {
        action(words)
            .on_press(Message::EditConnection(edit))
            .view(bench)
    });
    rsx! {
        div { key: "{id}", class: "connection-blank",
            label { r#for: "{id}", "{one.name}" }
            {field}
            if !one.help.is_empty() { p { class: "dim", "{one.help}" } }
            if let Some(offer) = offer {
                div { class: "connection-offer", {offer} }
            }
        }
    }
}

/// A folder of the program, with a field for what it is called here.
fn mapped(bench: Bench, at: usize, folder: &Folder) -> Element {
    let turn = |there: String, here: String| {
        Message::EditConnection(Edit::Folder(there, here))
    };
    let there = folder.there.clone();
    let leave = folder.is_lost().then(|| {
        let leave = action("Leave it out").quiet();
        leave
            .on_press(turn(there.clone(), String::new()))
            .view(bench)
    });
    let field = Field {
        id: format!("connection-folder-{at}"),
        name: format!("What {there} is called here"),
        text: folder.written().into(),
        placeholder: Folder::EXAMPLE.into(),
        ..Field::default()
    };
    let typed = move |here| bench.act(turn(there.clone(), here));
    let field = field.view(typed, None, None);
    let (words, mood) = folder.belongs();
    rsx! {
        div { key: "{folder.there}", class: "connection-folder",
            div { class: "head",
                {sign("folder")}
                b { "{folder.there}" }
                {leave}
            }
            {field}
            p { class: ink(mood), "{words}" }
        }
    }
}
