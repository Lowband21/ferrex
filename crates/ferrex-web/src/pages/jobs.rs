//! What works in the background: what runs and waits, what failed and why,
//! and what happens every day.

use super::Parts;
use crate::{
    bench::Bench,
    controls::{action, bar, entry, facts, footer, ink, statement},
    seam::{Seam, details},
};
use dioxus::prelude::*;
use ferrex_console::{
    clock::count,
    desk::{Message, Subject},
    jobs::{Failure, Regular, Work},
};

const FAILURE: Seam = details("jobs.failure");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(jobs) = &desk.console.jobs else {
        return Parts::waiting();
    };
    let idle = jobs.busy().next().is_none();
    let busy = jobs.busy().map(work);
    let failed = jobs.failed.iter().map(|one| failure(bench, one));
    let regular = jobs.regular.iter().map(|one| regular(bench, one));
    let main = rsx! {
        div { class: "scroll",
            {statement(&jobs.summary(), None, None)}
            if idle {
                p { class: "aside-note",
                    "Scans, artwork and details appear here while they are \
                     being worked on."
                }
            }
            {busy}
            if let Some(words) = jobs.failures() {
                {statement(&words, None, None)}
            }
            {failed}
            {statement("Every day", None, None)}
            {regular}
        }
    };
    let chosen = jobs
        .failed
        .iter()
        .find(|one| desk.is_subject(&Subject::Failure(one.which.clone())));
    Parts::new(main).details(FAILURE, chosen.map(|one| explained(bench, one)))
}

fn work(one: &Work) -> Element {
    let numbers = one.numbers().map(|(name, number)| {
        let look = match (number, name) {
            (0, _) => "dim",
            (_, "running") => "live",
            _ => "",
        };
        rsx! {
            span { key: "{name}", class: "number",
                b { class: "{look}", "{count(number)}" }
                span { "{name}" }
            }
        }
    });
    let now = one.now.first().map_or("", String::as_str);
    rsx! {
        div { key: "{one.kind}", class: "entry",
            span { class: "words",
                b { "{one.title}" }
                // The end of a path says which film it is.
                span { class: "dim path", bdi { "{now}" } }
            }
            {numbers.into_iter()}
        }
    }
}

fn failure(bench: Bench, one: &Failure) -> Element {
    let desk = bench.desk.read();
    let subject = Subject::Failure(one.which.clone());
    let row = entry(one.words())
        .sign("triangle-alert")
        .detail(format!("{} in {}", one.title, one.library), "dim")
        .aside(count(one.count), desk.console.clock().say(&one.at))
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject));
    row.view(bench)
}

fn regular(bench: Bench, one: &Regular) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let (words, mood) = one.said(clock);
    let due = one.due(clock).unwrap_or_default();
    let busy = desk.console.is_busy(&format!("run {}", one.task));
    let run = action("Run now").busy(one.running || busy);
    let run = run.on_press(Message::Run(one.task.clone())).view(bench);
    rsx! {
        div { key: "{one.task}", class: "entry",
            span { class: "words",
                b { "{one.title}" }
                span { class: ink(mood), "{words}" }
            }
            span { class: "dim due", "{due}" }
            {run}
        }
    }
}

fn explained(bench: Bench, one: &Failure) -> Element {
    let desk = bench.desk.read();
    let busy = desk.console.is_busy("jobs");
    let forget = Message::Forget(one.which.clone());
    let again = Message::TryAgain(one.which.clone());
    let actions = [
        action("Forget").on_press_maybe((!busy).then_some(forget)),
        action("Try again").busy(busy).on_press(again),
    ];
    let more = one.more();
    rsx! {
        {bar(&one.title, "", vec![])}
        div { class: "scroll",
            p { class: "lead-words", "{one.words()}." }
            {facts(one.facts(desk.console.clock()))}
            ul { class: "paths",
                for path in &one.about { li { "{path}" } }
                if more > 0 { li { class: "dim", "and {count(more)} more" } }
            }
        }
        {footer(bench, actions)}
    }
}
