//! Who may watch from a source.

use super::{ALONG, give, top};
use crate::{
    bench::Bench,
    controls::{bar, segments, sign},
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::Message,
    origins::Origin,
    sources::viewers::{CHOICES, NOBODY, Who},
};

/// The words beside the two choices, for a screen reader.
const TITLE: &str = "What that means";

pub fn view(bench: Bench, one: &Origin) -> Parts {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let id = one.id;
    let decide = move |who| bench.act(Message::LetWatch(id, who));
    let choices = CHOICES.map(|(all, name)| (all, name.to_owned()));
    let everybody = sources.is_for_everybody(one);
    let choices = segments(choices, &everybody, false, move |all| {
        decide(Who::Everybody(all));
    });
    let people = desk.console.people.as_ref();
    let all = sources.viewers(one, people, desk.console.clock());
    let rows = all.into_iter().map(|one| {
        let turn = move |on| decide(Who::Account(one.id, on));
        give(&one.name, &one.note, "", sign("user"), one.may, turn)
    });
    let meaning = || {
        let parts = sources.meaning(one).into_iter().map(|(title, text)| {
            rsx! {
                section { key: "{title}", class: "why",
                    h3 { "{title}" }
                    p { "{text}" }
                }
            }
        });
        rsx! { {parts} }
    };
    let main = rsx! {
        {top(bench, one)}
        div { class: "kinds", {choices} }
        div { class: "scroll ruled",
            if sources.is_for_nobody(one) {
                p { class: "help warn", role: "status", "{NOBODY}" }
            }
            {rows}
            div { class: "inline",
                {bar(TITLE, "", vec![])}
                {meaning()}
            }
        }
    };
    let along = rsx! {
        {bar(TITLE, "", vec![])}
        div { class: "scroll", {meaning()} }
    };
    Parts::new(main).along(ALONG, along)
}
