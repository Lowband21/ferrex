//! What fits what somebody typed into the search at the top.

use super::{Parts, settings};
use crate::{
    bench::Bench,
    controls::{bar, empty, entry},
};
use dioxus::prelude::*;
use ferrex_console::desk::Message;

/// More would not be read.
const MOST: usize = 40;

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let pages: Vec<_> = desk
        .found_pages()
        .map(|page| {
            entry(page.title())
                .sign(page.icon())
                .detail("Page", "dim")
                .on_press(Message::Open(page))
                .view(bench)
        })
        .collect();
    let found = desk.console.settings.find(&desk.search);
    if pages.is_empty() && found.is_empty() {
        let words = "Try one word of what it does, or the name of a variable.";
        return Parts::new(empty("search", "Nothing fits", words));
    }
    let note = match found.len() {
        0 => String::new(),
        1 => "1 setting".into(),
        count => format!("{count} settings"),
    };
    let rows = found.iter().take(MOST).map(|one| settings::row(bench, one));
    let main = rsx! {
        {bar("Found", &note, vec![])}
        div { class: "scroll",
            for page in pages { {page} }
            {rows}
        }
        {settings::changes(bench)}
    };
    let view = desk.console.settings.view();
    let all: Vec<_> = view.iter().flat_map(|view| &view.sections).collect();
    let details = settings::details(bench, &all);
    Parts::new(main).details(settings::EXPLAINED, details)
}
