//! What fits what somebody typed into the search at the top.

use super::{Parts, settings};
use crate::{
    bench::Bench,
    controls::{bar, entry, statement},
};
use dioxus::prelude::*;
use ferrex_console::{find::Find, libraries::Kind};

/// More would not be read.
const MOST: usize = 40;

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let leads = |one: &Find| {
        entry(one.name())
            .sign(match one {
                Find::Page(page) => page.icon(),
                Find::Library(_, _, Kind::Films) => "film",
                Find::Broadcast
                | Find::Library(_, _, Kind::Series | Kind::Anime) => "tv",
                Find::Library(_, _, Kind::Music) => "library",
                Find::Person(..) => "user",
                Find::Connection(..) => "plug",
                Find::Source(..) => "cloud",
                Find::Watched(_) => "history",
                Find::Lines(_) => "text",
            })
            .detail(one.what(), "dim")
            .on_press(one.message())
            .view(bench)
    };
    let others = desk.found();
    let found = desk.console.settings.find(&desk.search);
    let nothing = others.is_empty() && found.is_empty();
    let note = match found.len() {
        0 => String::new(),
        1 => "1 setting".into(),
        count => format!("{count} settings"),
    };
    let rows = found.iter().take(MOST).map(|one| settings::row(bench, one));
    let elsewhere = desk.elsewhere();
    let main = rsx! {
        {bar("Found", &note, vec![])}
        div { class: "scroll",
            if nothing {
                {statement(
                    "Nothing here has that name",
                    Some(desk.finds_nothing()),
                    None,
                )}
            }
            {others.iter().map(leads)}
            {rows}
            if !elsewhere.is_empty() {
                {statement("Look for it elsewhere", None, None)}
            }
            {elsewhere.iter().map(leads)}
        }
        {settings::changes(bench, found.iter().take(MOST).copied())}
    };
    let view = desk.console.settings.view();
    let all: Vec<_> = view.iter().flat_map(|view| &view.sections).collect();
    let details = settings::details(bench, &all);
    Parts::new(main).details(settings::EXPLAINED, details)
}
