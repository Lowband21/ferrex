//! Sources: what somebody else has and lets play here, how to connect it, and
//! what is taken from it.

mod catalogue;
mod rules;
mod shared;

use super::Parts;
use crate::{
    bench::Bench,
    controls::{
        Action, Field, action, bar, choice, facts, footer, guidance, ink,
        nothing_yet, segments, sign, statement, switch,
    },
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Message, Subject, Tab},
    origins::{Kind, Origin},
    page::Page,
    question::Question,
    sources::{
        draft::{Asked, Draft, Edit},
        shown::{ADD, AGREES, INVITES, JOIN, NONE, SAME},
        viewers::{CHOICES, MEANS, NOBODY, TITLE, Who},
    },
};
use uuid::Uuid;

const DETAILS: Seam = details_seam("sources.details");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    if desk.tab == Tab::Shared {
        return shared::view(bench);
    }
    let sources = &desk.console.sources;
    let Some(all) = &sources.all else {
        return match sources.trouble() {
            Some(why) => {
                let title = "The sources cannot be shown";
                let again = Message::Open(Page::Sources);
                Parts::new(lost(bench, title, why, again))
            }
            None => Parts::waiting(),
        };
    };
    let add = action(ADD).sign("plus");
    let add = add.on_press(Message::WriteSource(None));
    let join = action(JOIN).sign("users").on_press(Message::JoinServer);
    let both = |first: Action, second: Action| {
        let (first, second) = (first.view(bench), second.view(bench));
        rsx! { div { class: "group", {first} {second} } }
    };
    let main = match desk.tab {
        _ if all.is_empty() => {
            nothing_yet("cloud", NONE, INVITES, both(add.lead(), join))
        }
        Tab::Catalogue => return catalogue::view(bench),
        Tab::Taking => return rules::view(bench),
        _ => {
            let rows = all.iter().map(|one| row(bench, one));
            let (sum, both) = (sources.summary(), both(join, add));
            rsx! {
                div { class: "scroll",
                    {statement(&sum, sources.brings().as_deref(), Some(both))}
                    {rows}
                }
            }
        }
    };
    let details = match (&desk.source, &desk.subject) {
        (Some(draft), _) => Some(form(bench, draft)),
        (None, Some(Subject::Source(id))) => {
            sources.source(*id).map(|one| explained(bench, one))
        }
        _ => None,
    };
    Parts::new(main).details(DETAILS, details)
}

/// One source in the list. As with a library, its name is the button that
/// explains it, since there are others in the row.
fn row(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let id = one.id;
    let selected = desk.is_subject(&Subject::Source(id));
    let (status, mood) = one.status(clock);
    let look = move |_| bench.act(Message::Look(Subject::Source(id)));
    rsx! {
        div {
            key: "{id}",
            class: "shelf source",
            class: if selected { "selected" },
            onclick: look,
            {sign(one.kind.sign())}
            div { class: "words",
                button {
                    r#type: "button",
                    "aria-pressed": "{selected}",
                    onclick: move |event| { event.stop_propagation(); look(event) },
                    "{one.name}"
                }
                span { class: "soft", "{one.holds()}" }
                span { class: "status",
                    span { class: ink(mood), "{status}" }
                    if let Some(terms) = one.terms(clock) {
                        span { class: "dim", "{terms}" }
                    }
                }
            }
            if !one.waits() {
                span { class: "aside",
                    b { "{ferrex_console::capital(&one.titles.taken())}" }
                    span { "in your libraries" }
                }
                {looks(bench, one, true)}
                // It turns the source and does not explain it.
                div { onclick: move |event| event.stop_propagation(),
                    {turned(bench, one)}
                }
            }
        }
    }
}

/// The button for its catalogue, a small one in the list.
fn looks(bench: Bench, one: &Origin, small: bool) -> Element {
    let Some((word, begins)) = one.looks() else {
        return rsx! {};
    };
    let about = format!("look {}", one.id);
    let button = action(word)
        .busy(bench.desk.read().console.is_busy(&about))
        .on_press(Message::LookThrough(one.id, begins));
    let name = if begins { "refresh-cw" } else { "square" };
    let button = if small {
        button.only_sign(name)
    } else {
        button.sign(name)
    };
    button.view(bench)
}

/// Whether titles play from it.
fn turned(bench: Bench, one: &Origin) -> Element {
    let id = one.id;
    switch(&one.name, one.enabled, false, move |on| {
        bench.act(Message::SwitchSource(id, on));
    })
}

fn explained(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let (status, mood) = one.status(desk.console.clock());
    let id = one.id;
    let end = Question::LeaveSource {
        id,
        name: one.name.clone(),
        friend: one.kind == Kind::Peer,
    };
    let end = action(end.yes())
        .danger()
        .busy(desk.console.is_busy(&end.about()))
        .on_press(Message::Ask(end));
    let change = action("Change").on_press(Message::WriteSource(Some(id)));
    let change = one.can_change().then_some(change);
    rsx! {
        {bar(&one.name, "", vec![])}
        div { class: "scroll",
            div { class: "doing",
                p { class: ink(mood), "{status}" }
                if !one.waits() {
                    div { class: "both",
                        {looks(bench, one, false)}
                        {turned(bench, one)}
                    }
                }
            }
            if let Some(digits) = &one.code { {shared::compare(digits, SAME)} }
            if one.waits() {
                section { class: "why",
                    p { "{AGREES}" }
                    div { class: "ways", {looks(bench, one, false)} }
                }
            } else {
                {connected(bench, one)}
            }
        }
        {footer(bench, std::iter::once(end).chain(change))}
    }
}

/// What there is to know and to decide about a source that lets titles play
/// here.
fn connected(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let id = one.id;
    let leads = |word: &str, tab| {
        let open = Message::OpenSource(id, tab);
        action(word).on_press(open).view(bench)
    };
    rsx! {
        {facts(one.facts(clock))}
        section { class: "why",
            h3 { "Its titles" }
            if let Some(next) = one.next() { p { "{next}" } }
            div { class: "ways",
                {leads("Catalogue", Tab::Catalogue)}
                {leads("Rules", Tab::Taking)}
            }
        }
        {watched_by(bench, one)}
        if let Some(last) = &one.refresh {
            section { class: "why look",
                h3 { "{last.title()}" }
                {facts(last.facts(clock))}
                if let Some(held) = last.held() { p { "{held}" } }
            }
        }
    }
}

/// Who may watch from it.
fn watched_by(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let id = one.id;
    let decide = move |who| bench.act(Message::LetWatch(id, who));
    let everybody = sources.is_for_everybody(one);
    let choices = CHOICES.map(|(all, name)| (all, name.to_owned()));
    let choices = segments(choices, &everybody, false, move |all| {
        decide(Who::Everybody(all));
    });
    let all = sources.viewers(one, desk.console.people.as_ref());
    let accounts = all.iter().map(|(account, name, may)| {
        let (account, may) = (*account, *may);
        ticked(&account.to_string(), name, None, may, move || {
            decide(Who::Account(account, !may));
        })
    });
    rsx! {
        section { class: "why viewers",
            h3 { "{TITLE}" }
            {choices}
            if !all.is_empty() {
                div { class: "place ticks", div { class: "inside", {accounts} } }
            }
            if sources.is_for_nobody(one) { p { class: "warn", "{NOBODY}" } }
            p { "{MEANS}" }
        }
    }
}

/// Something to choose: a box, its name, and what there is to know about it.
fn ticked(
    key: &str,
    name: &str,
    aside: Option<String>,
    on: bool,
    turn: impl Fn() + 'static,
) -> Element {
    rsx! {
        button {
            key: "{key}",
            class: "tick",
            r#type: "button",
            role: "checkbox",
            "aria-checked": "{on}",
            onclick: move |_| turn(),
            i { if on { {sign("check")} } }
            span { "{name}" }
            if let Some(aside) = aside { b { "{aside}" } }
        }
    }
}

/// Which source a page is about, if there are several.
fn which(bench: Bench, tab: Tab) -> Option<Element> {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let all = sources.all.as_ref().filter(|all| all.len() > 1)?;
    let open = sources.open()?.id.to_string();
    let names = all.iter().map(|one| (one.id.to_string(), one.name.clone()));
    Some(choice("Source", names, &open, false, move |id| {
        if let Ok(id) = Uuid::parse_str(&id) {
            bench.act(Message::OpenSource(id, tab));
        }
    }))
}

/// Something could not be read, with a way to ask once more.
fn lost(bench: Bench, title: &str, why: &str, again: Message) -> Element {
    let again = action("Try again").on_press(again);
    let why = format!("{why}.");
    nothing_yet("triangle-alert", title, &why, again.view(bench))
}

/// A new source, or one that somebody changes.
fn form(bench: Bench, draft: &Draft) -> Element {
    let asks = draft.asks().iter().map(|one| blank(bench, draft, one));
    let clock = *bench.desk.read().console.clock();
    let said = match &draft.works {
        Some(account) => rsx! {
            p { class: "problem form-guidance works", role: "status",
                "{account.say(&clock)}."
            }
        },
        None => {
            let wrong = draft.wrong.as_ref();
            guidance(wrong.map(|(title, why)| format!("{title}. {why}.")))
        }
    };
    let trying = draft.can_try().then(|| {
        action("Try")
            .busy(draft.trying)
            .on_press(Message::TrySource)
    });
    let save = action(draft.saves())
        .lead()
        .busy(draft.sending)
        .on_press(Message::SaveSource);
    let cancel = action("Cancel").on_press(Message::Close);
    let actions = std::iter::once(cancel).chain(trying).chain([save]);
    rsx! {
        {bar(&draft.title(), "", vec![])}
        div {
            class: "scroll form",
            "aria-busy": "{draft.sending}",
            if let Some(intro) = draft.intro() { p { class: "dim", "{intro}" } }
            {asks}
        }
        {said}
        {footer(bench, actions)}
    }
}

fn blank(bench: Bench, draft: &Draft, one: &Asked) -> Element {
    let (blank, id) = (one.blank, one.blank.id());
    let field = Field {
        id: id.into(),
        name: one.name.into(),
        text: draft.text(blank).into(),
        placeholder: draft.example(one).into(),
        secret: blank.is_secret(),
        shown: bench.desk.read().revealed.as_deref() == Some(id),
        numeric: blank.is_number(),
        ..Field::default()
    };
    let typed = move |text| bench.act(Message::EditSource(Edit(blank, text)));
    asked(bench, field, one.help, typed, Message::SaveSource)
}

/// A field with its name above it, and below it what helps to fill it in.
fn asked(
    bench: Bench,
    field: Field,
    help: &str,
    typed: impl Fn(String) + 'static,
    save: Message,
) -> Element {
    let (id, name) = (field.id.clone(), field.name.clone());
    let submit = Box::new(move || bench.act(save.clone()));
    let field = field.view(typed, Some(submit), None);
    rsx! {
        div { key: "{id}", class: "connection-blank",
            label { r#for: "{id}", "{name}" }
            {field}
            if !help.is_empty() { p { class: "dim", "{help}" } }
        }
    }
}
