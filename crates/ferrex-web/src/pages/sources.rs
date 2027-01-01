//! Sources and shares: what somebody else has and lets play here, what is
//! taken from it, and what friends may play from this server.

mod brings;
mod catalogue;
mod form;
mod gives;
mod list;
mod rules;
mod sharing;
mod viewers;
mod wall;

use super::{Parts, tabs};
use crate::{
    bench::Bench,
    controls::{
        Action, action, bar, ink, nothing_yet, sign, statement, switch,
    },
    seam::{Seam, companion, details, list as list_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    Mood,
    desk::{FIRST, Message, Middle, Tab},
    origins::{Kind, Origin},
    page::Page,
    question::Question,
    sources::{
        rules::Bar,
        shown::{AGREES, COMPARE, Reached, Step, digits},
    },
};

/// The list of both.
const LIST: Seam = list_seam("sources.list");
/// What belongs to the open one, such as its connection.
const ALONG: Seam = companion("sources.along");
/// A title that it has, or a rule.
const DETAILS: Seam = details("sources.details");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let parts = match desk.middle() {
        Middle::Nothing(None) => return Parts::waiting(),
        Middle::Nothing(Some(why)) => {
            let title = "The sources cannot be shown";
            let again = Message::Open(Page::Sources);
            return Parts::new(lost(bench, title, why, again));
        }
        Middle::First => return Parts::new(first(bench)),
        Middle::Connects(draft) => form::view(bench, draft),
        Middle::Source(one) => match desk.tab {
            _ if one.waits() => waits(bench, one),
            Tab::Catalogue => catalogue::view(bench, one),
            Tab::Taking => rules::view(bench, one),
            Tab::Viewers => viewers::view(bench, one),
            _ => brings::view(bench, one),
        },
        Middle::Shares(draft) => gives::write(bench, draft),
        Middle::Share(one) => sharing::view(bench, one),
    };
    let list = list::view(bench);
    parts.list(LIST, list).at_list(desk.is_at_list())
}

/// Before there is anything: what there can be, and how to begin.
fn first(bench: Bench) -> Element {
    let (title, words) = FIRST;
    let starts = bench.desk.read().starts().into_iter().map(|one| {
        let begin = action(one.does).on_press(one.open);
        rsx! {
            section { key: "{one.name}", class: "start",
                {sign(one.sign)}
                h2 { "{one.name}" }
                p { "{one.words}" }
                {begin.view(bench)}
            }
        }
    });
    rsx! {
        {statement(title, Some(words), None)}
        div { class: "scroll starts", div { class: "all", {starts} } }
    }
}

/// A friend's server whose owner still has to agree. There is nothing to
/// switch or to look through yet, only digits to compare.
fn waits(bench: Bench, one: &Origin) -> Parts {
    let [call, differ] = one.compares();
    let give_up = leaves(bench, one, "Give it up");
    let actions = std::iter::once(give_up).chain(looks(bench, one));
    let main = rsx! {
        {top(bench, one)}
        div { class: "scroll",
            div { class: "apart",
                if let Some(code) = &one.code {
                    h2 { "{COMPARE}" }
                    {compared(code)}
                    p { "{call}" }
                    p { "{differ}" }
                } else {
                    p { "{AGREES}" }
                }
            }
            div { class: "inline",
                {bar("What happens next", "", vec![])}
                {steps(&one.steps())}
            }
        }
        {below(bench, "", AGREES, Mood::Quiet, actions)}
    };
    let next = rsx! {
        {bar("What happens next", "", vec![])}
        div { class: "scroll", {steps(&one.steps())} }
    };
    Parts::new(main).along(ALONG, next)
}

/// The name of what is open, how it is, and what somebody can do about that.
/// Where there is no room for the list, this has the way back to it.
fn head(
    bench: Bench,
    title: &str,
    (note, mood): (&str, Mood),
    trail: Option<Element>,
) -> Element {
    let look = match mood {
        Mood::Quiet => "",
        other => ink(other),
    };
    rsx! {
        button {
            class: "back",
            r#type: "button",
            onclick: move |_| bench.act(Message::ToList),
            {sign("chevron-right")}
            span { "{Page::Sources.title()}" }
        }
        div { class: "statement",
            div { class: "words",
                h1 { "{title}" }
                p { class: "{look}", "{note}" }
            }
            {trail}
        }
    }
}

/// The same for a source, with its parts below.
fn top(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let (note, mood) = one.note(desk.console.clock());
    // There, a whole panel says what is wrong.
    let mood = if desk.tab == Tab::Sources {
        Mood::Quiet
    } else {
        mood
    };
    let id = one.id;
    let (trail, tabs) = match one.waits() {
        true => (None, None),
        false => {
            let look = looks(bench, one).map(|look| look.view(bench));
            let turn = switch(&one.name, one.enabled, false, move |on| {
                bench.act(Message::SwitchSource(id, on));
            });
            let trail = rsx! { div { class: "both", {look} {turn} } };
            (Some(trail), tabs(bench, desk.parts()))
        }
    };
    rsx! {
        {head(bench, &one.name, (&note, mood), trail)}
        {tabs}
    }
}

/// The button that has the server go through its catalogue, or stops that.
/// One that would do nothing is not there.
fn looks(bench: Bench, one: &Origin) -> Option<Action> {
    let (word, begins) = one.looks()?;
    let about = format!("look {}", one.id);
    let look = action(word)
        .sign(if begins { "refresh-cw" } else { "square" })
        .busy(bench.desk.read().console.is_busy(&about));
    Some(look.on_press(Message::LookThrough(one.id, begins)))
}

/// The button that disconnects it.
fn leaves(bench: Bench, one: &Origin, word: &str) -> Action {
    let end = Question::LeaveSource {
        id: one.id,
        name: one.name.clone(),
        friend: one.kind == Kind::Peer,
    };
    let busy = bench.desk.read().console.is_busy(&end.about());
    action(word).danger().busy(busy).on_press(Message::Ask(end))
}

/// What somebody can do with the whole page, along its bottom.
fn below(
    bench: Bench,
    title: &str,
    note: &str,
    mood: Mood,
    actions: impl IntoIterator<Item = Action>,
) -> Element {
    along_bottom(bench, "decision", (title, note, mood), actions)
}

/// The same about something that is not saved yet, which is to be noticed.
fn unsaved(
    bench: Bench,
    bar: &Bar,
    actions: impl IntoIterator<Item = Action>,
) -> Element {
    let words = (bar.title.as_str(), bar.note.as_str(), bar.mood);
    along_bottom(bench, "", words, actions)
}

fn along_bottom(
    bench: Bench,
    look: &str,
    (title, note, mood): (&str, &str, Mood),
    actions: impl IntoIterator<Item = Action>,
) -> Element {
    let ink = match mood {
        Mood::Quiet => "",
        other => ink(other),
    };
    rsx! {
        div { class: "changes {look}",
            div {
                if !title.is_empty() { b { "{title}" } }
                p { class: "{ink}", "{note}" }
            }
            for action in actions { {action.view(bench)} }
        }
    }
}

/// Digits that two people read to each other.
fn compared(code: &str) -> Element {
    let all = digits(code);
    let (first, second) = all.split_at(all.len() / 2);
    let text = |some: &[char]| some.iter().collect::<String>();
    let read = format!("{} {}", text(first), text(second));
    let all = all.iter().enumerate();
    rsx! {
        div { class: "digits", role: "img", "aria-label": "{read}",
            for (at, one) in all { i { key: "{at}", "{one}" } }
        }
    }
}

/// What two people do one after the other.
fn steps(all: &[Step]) -> Element {
    let all = all.iter().zip(1..).map(|(one, at)| {
        let is_next = one.reached == Reached::Next;
        rsx! {
            li {
                key: "{at}",
                class: if is_next { "next" },
                "aria-current": if is_next { "step" },
                span { class: "nth",
                    if one.reached == Reached::Done {
                        {sign("check")}
                    } else {
                        "{at}"
                    }
                }
                div {
                    h3 { "{one.title}" }
                    if !one.note.is_empty() { p { "{one.note}" } }
                }
            }
        }
    });
    rsx! { ol { class: "begin flat", {all} } }
}

/// Something to choose: a box, its name, and what there is to know about it.
fn give(
    name: &str,
    note: &str,
    aside: &str,
    picture: Element,
    on: bool,
    turn: impl Fn(bool) + 'static,
) -> Element {
    rsx! {
        button {
            class: "give",
            r#type: "button",
            role: "checkbox",
            "aria-checked": "{on}",
            onclick: move |_| turn(!on),
            {boxed(on)}
            {picture}
            span { class: "words",
                b { "{name}" }
                if !note.is_empty() { span { "{note}" } }
            }
            if !aside.is_empty() { span { class: "dim", "{aside}" } }
        }
    }
}

/// The box of something to choose, ticked or not.
fn boxed(on: bool) -> Element {
    rsx! { i { class: "box", if on { {sign("check")} } } }
}

/// Something could not be read, with a way to ask once more.
fn lost(bench: Bench, title: &str, why: &str, again: Message) -> Element {
    let again = action("Try again").on_press(again);
    let why = format!("{}.", why.trim_end_matches('.'));
    nothing_yet("triangle-alert", title, &why, again.view(bench))
}
