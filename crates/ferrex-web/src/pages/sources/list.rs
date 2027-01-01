//! Everybody whose titles come from elsewhere, and everybody who gets some of
//! the ones here.

use crate::{
    bench::Bench,
    controls::{action, bar, entry, ink},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Message, Middle, Tab},
    sources::shown::Row,
};

pub fn view(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let (sources, sharing) = (&desk.console.sources, &desk.console.sharing);
    let clock = desk.console.clock();
    // What the page is about. A new one has no number yet.
    let (source, share) = match desk.middle() {
        Middle::Connects(draft) => (Some(draft.id), None),
        Middle::Source(one) => (Some(Some(one.id)), None),
        Middle::Shares(draft) => (None, Some(draft.id)),
        Middle::Share(one) => (None, Some(Some(one.id))),
        Middle::Nothing(_) | Middle::First => (None, None),
    };
    let from = sources.all.iter().flatten().map(|one| Line {
        sign: one.kind.sign(),
        name: &one.name,
        row: one.row(clock),
        on: source == Some(Some(one.id)),
        open: Message::OpenSource(one.id, Tab::Sources),
    });
    let to = sharing.all.iter().flatten().map(|one| Line {
        sign: "users",
        name: &one.name,
        row: one.row(clock),
        on: share == Some(Some(one.id)),
        open: Message::OpenShare(one.id, Tab::Shared),
    });
    let reads = |tab: Tab| desk.console.access.reads(tab.reads());
    let new_source = (source == Some(None)).then_some((
        "cloud",
        "New source",
        "Not connected yet",
    ));
    let new_share =
        (share == Some(None)).then_some(("users", "New share", "Not sent yet"));
    let add = action("Add").quiet().sign("plus");
    let add = add.on_press(Message::WriteSource(None)).view(bench);
    let give = action("Share").quiet().sign("plus");
    let give = give.on_press(Message::WriteShare(None)).view(bench);
    rsx! {
        div { class: "scroll",
            if reads(Tab::Sources) {
                {bar("Sources", "", vec![add])}
                {lines(bench, from.collect(), new_source, sources.trouble())}
            }
            if reads(Tab::Shared) {
                {bar("Shared with", "", vec![give])}
                {lines(bench, to.collect(), new_share, sharing.trouble())}
            }
        }
    }
}

/// One of them.
struct Line<'a> {
    sign: &'static str,
    name: &'a str,
    row: Row,
    on: bool,
    open: Message,
}

/// All of a kind, and one that somebody writes at the moment.
fn lines(
    bench: Bench,
    all: Vec<Line<'_>>,
    new: Option<(&'static str, &str, &str)>,
    trouble: Option<&str>,
) -> Element {
    let is_empty = all.is_empty() && new.is_none();
    let all = all.into_iter().map(|one| {
        let Row {
            words,
            mood,
            aside,
            done,
        } = one.row;
        let line = entry(one.name).sign(one.sign).detail(words, ink(mood));
        let line = match aside {
            Some((some, what)) => line.aside(some, what),
            None => line,
        };
        let line = line.progress(done.map(|done| done as f32));
        line.selected(one.on).on_press(one.open).view(bench)
    });
    let new = new.map(|(sign, name, words)| {
        entry(name)
            .sign(sign)
            .detail(words, "dim")
            .selected(true)
            .view(bench)
    });
    rsx! {
        {all}
        {new}
        if let Some(why) = trouble {
            p { class: "help warn", "{why}" }
        } else if is_empty {
            p { class: "help dim", "None yet" }
        }
    }
}
