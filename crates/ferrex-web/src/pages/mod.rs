//! What each page shows. The sentences come from the shared crate, so the
//! desktop says the same.

mod activity;
mod backups;
mod broadcast;
mod changes;
mod connections;
mod found;
mod jobs;
mod libraries;
pub mod log;
mod overview;
mod people;
mod playback;
mod review;
pub mod settings;
mod sources;

use crate::{
    bench::Bench,
    controls::{empty, loading},
    seam::{Line, Seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Message, Tab},
    page::Page,
};

/// What a page hands to the bench around it.
pub struct Parts {
    /// The work in the middle.
    main: Element,
    /// A list to choose from, on its left.
    list: Option<(Seam, Element)>,
    /// The details of what is chosen, on its right.
    details: Option<(Seam, Element)>,
}

impl Parts {
    fn new(main: Element) -> Self {
        Self {
            main,
            list: None,
            details: None,
        }
    }

    fn list(self, seam: Seam, list: Element) -> Self {
        Self {
            list: Some((seam, list)),
            ..self
        }
    }

    fn details(self, seam: Seam, details: Option<Element>) -> Self {
        Self {
            details: details.map(|details| (seam, details)),
            ..self
        }
    }

    /// Nothing is known yet.
    fn waiting() -> Self {
        Self::new(loading("Asking the server"))
    }
}

/// The open page with what lies beside it.
pub fn view(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let page = desk.page();
    let (name, parts) = if !desk.search.trim().is_empty() {
        ("found", found::view(bench))
    } else if desk.console.is_denied(page) {
        let title = "Your account may not see this";
        let words = desk.help_with(page);
        (page.name(), Parts::new(empty("lock", title, &words)))
    } else {
        (page.name(), with_tabs(page, bench))
    };
    let panes = bench.panes.read();
    let list = parts.list.map(|(seam, list)| {
        let width = panes.length(seam);
        let folded = panes.is_folded(seam);
        rsx! {
            section {
                class: "pane list",
                class: if folded { "folded" },
                width: "{width}",
                {list}
            }
            Line { seam }
        }
    });
    let unasked = desk.explains_unasked();
    let details = parts.details.map(|(seam, details)| {
        let width = panes.length(seam);
        let folded = panes.is_folded(seam);
        rsx! {
            Line { seam, after: true }
            aside {
                class: "pane details",
                class: if folded { "folded" },
                class: if unasked { "unasked" },
                width: "{width}",
                "aria-label": "Details",
                button {
                    class: "action quiet close",
                    r#type: "button",
                    onclick: move |_| bench.act(Message::Close),
                    {crate::controls::sign("x")}
                    span { "Close" }
                }
                {details}
            }
        }
    });
    rsx! {
        // Another page starts at its top.
        div { key: "{name}", class: "work {name}",
            {list}
            main { class: "pane", {parts.main} }
            {details}
        }
    }
}

/// Pages with several parts have them named along the top.
fn with_tabs(page: Page, bench: Bench) -> Parts {
    let parts = of(page, bench);
    let desk = bench.desk.read();
    let tabs: Vec<_> = desk.console.access.tabs(page).collect();
    if tabs.len() < 2 {
        return parts;
    }
    let tabs = tabs.into_iter().map(|tab| {
        let (on, warns) = (tab == desk.tab, desk.warns(tab));
        rsx! {
            button {
                key: "{tab.title()}",
                r#type: "button",
                role: "tab",
                class: if on { "on" },
                class: if warns { "warn" },
                "aria-selected": "{on}",
                onclick: move |_| bench.act(Message::Tab(tab)),
                if warns { {crate::controls::sign("triangle-alert")} }
                "{tab.title()}"
            }
        }
    });
    let main = rsx! {
        div { class: "tabs", role: "tablist", {tabs} }
        {parts.main}
    };
    Parts { main, ..parts }
}

fn of(page: Page, bench: Bench) -> Parts {
    match page {
        Page::Overview => overview::view(bench),
        Page::Activity => activity::view(bench),
        Page::Jobs => jobs::view(bench),
        Page::Log => log::view(bench),
        Page::Playback => playback::view(bench),
        Page::Backups => backups::view(bench),
        Page::Connections => connections::view(bench),
        Page::Sources => sources::view(bench),
        Page::People if bench.desk.read().tab == Tab::Accounts => {
            people::view(bench)
        }
        Page::People if bench.desk.read().tab == Tab::Changes => {
            changes::view(bench)
        }
        Page::Libraries if bench.desk.read().tab == Tab::Broadcast => {
            broadcast::view(bench)
        }
        Page::Libraries if bench.desk.read().tab == Tab::Libraries => {
            libraries::view(bench)
        }
        Page::Review => review::view(bench),
        Page::AllSettings => settings::all(bench),
        page => settings::page(bench, page),
    }
}

/// The sign of a device.
fn device(name: Option<&str>, platform: Option<&str>) -> &'static str {
    ferrex_console::activity::sign(name, platform)
}
