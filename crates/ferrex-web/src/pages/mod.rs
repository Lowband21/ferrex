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
    web,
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
    /// What the details become without room beside the work.
    look: &'static str,
    /// Whether the list has the page to itself where only one of them fits.
    is_at_list: bool,
}

impl Parts {
    fn new(main: Element) -> Self {
        Self {
            main,
            list: None,
            details: None,
            look: "",
            is_at_list: false,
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

    /// The same where nobody has asked for them. Without room beside the work
    /// they stay away, instead of covering it.
    fn unasked(self, is_unasked: bool) -> Self {
        Self {
            look: if is_unasked { "unasked" } else { "" },
            ..self
        }
    }

    /// Details that belong to the work and to nothing in it. Without room
    /// beside it, they stand once more at its end, in what is `inline`.
    fn along(self, seam: Seam, details: Element) -> Self {
        Self {
            look: "along",
            ..self.details(seam, Some(details))
        }
    }

    fn at_list(self, is_at_list: bool) -> Self {
        Self { is_at_list, ..self }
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
    let look = parts.look;
    let details = parts.details.map(|(seam, details)| {
        let width = panes.length(seam);
        let folded = panes.is_folded(seam);
        rsx! {
            Line { seam, after: true }
            aside {
                class: "pane details",
                class: if folded { "folded" },
                class: if unasked { "unasked" },
                class: "{look}",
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
        div {
            key: "{name}",
            class: "work {name}",
            class: if parts.is_at_list { "at-list" },
            {list}
            main { class: "pane", {parts.main} }
            {details}
        }
    }
}

/// Pages with several parts have them named along the top.
fn with_tabs(page: Page, bench: Bench) -> Parts {
    let parts = of(page, bench);
    // There, they belong to what is open and stand below its name.
    if page == Page::Sources {
        return parts;
    }
    let desk = bench.desk.read();
    let all = desk.console.access.tabs(page).map(|tab| (tab, None));
    let Some(tabs) = tabs(bench, all.collect()) else {
        return parts;
    };
    let main = rsx! {
        {tabs}
        {parts.main}
    };
    Parts { main, ..parts }
}

/// The parts of a page, with how much is in them. A single one needs no name.
fn tabs(bench: Bench, all: Vec<(Tab, Option<u32>)>) -> Option<Element> {
    if all.len() < 2 {
        return None;
    }
    let desk = bench.desk.read();
    let all = all.into_iter().map(|(tab, count)| {
        let (on, warns) = (tab == desk.tab, desk.warns(tab));
        rsx! {
            button {
                key: "{tab.title()}",
                r#type: "button",
                role: "tab",
                class: if on { "on" },
                class: if warns { "warn" },
                "aria-selected": "{on}",
                onclick: move |event| {
                    web::show_pressed(&event);
                    bench.act(Message::Tab(tab));
                },
                if warns { {crate::controls::sign("triangle-alert")} }
                "{tab.title()}"
                if let Some(count) = count { b { "{count}" } }
            }
        }
    });
    Some(rsx! { div { class: "tabs", role: "tablist", {all} } })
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
        Page::PlaybackMarkers => review::playback_markers(bench),
        Page::AllSettings => settings::all(bench),
        page => settings::page(bench, page),
    }
}

/// The sign of a device.
fn device(name: Option<&str>, platform: Option<&str>) -> &'static str {
    ferrex_console::activity::sign(name, platform)
}
