//! What stays while the pages change: the header, the sections, the line at
//! the bottom with the log, and questions that wait for a yes.

use crate::{
    bench::Bench,
    controls::{action, sign},
    pages,
    seam::{Line, RAIL, STRIP},
    web,
};
use dioxus::prelude::*;
use ferrex_console::{clock::Clock, desk::Message, log::LOG, page::Page};

/// The button that says no to a question. The keyboard starts there, because
/// whoever presses Enter twice has not said yes.
pub const CANCEL: &str = "cancel";

/// The whole console.
#[component]
pub fn Frame() -> Element {
    let bench = use_context::<Bench>();
    let page = use_memo(move || bench.desk.read().page());
    use_effect(move || {
        page();
        web::show_open_page();
    });
    // Whatever goes away does so because the desk changed. Whoever used it
    // goes on where they were.
    use_effect(move || {
        drop(bench.desk.read());
        web::give_back();
    });
    let panes = bench.panes.read();
    let logs = bench.desk.read().console.access.reads(LOG);
    let open = *bench.log.read();
    let asks = bench.desk.read().question.is_some();
    let rail = panes.length(RAIL);
    let strip = panes.length(STRIP);
    rsx! {
        div {
            class: "frame",
            // Nothing else can be reached until it is answered.
            "inert": asks.then_some(""),
            // Details that lie over the work close, but not with a form that
            // somebody fills in.
            onkeydown: move |event| {
                if event.key() == Key::Escape && web::lies_over() {
                    bench.act(Message::Shut);
                }
            },
            Top {}
            {lost(bench)}
            {notices(bench)}
            div { class: "bench",
                nav { class: "rail", width: "{rail}", "aria-label": "Pages",
                    {sections(bench)}
                }
                Line { seam: RAIL }
                {pages::view(bench)}
            }
            if logs {
                footer { class: "foot",
                    {latest(bench)}
                    button {
                        class: "action quiet",
                        r#type: "button",
                        "aria-expanded": "{open}",
                        onclick: move |_| bench.flip_log(),
                        {sign(if open { "chevron-down" } else { "chevron-up" })}
                        span { "Log" }
                    }
                }
            }
            if logs && open {
                Line { seam: STRIP, down: true, after: true }
                section { class: "strip", height: "{strip}", {pages::log::strip(bench)} }
            }
        }
        {question(bench)}
    }
}

#[component]
fn Top() -> Element {
    let bench = use_context::<Bench>();
    let desk = bench.desk.read();
    let health = desk.console.health.as_ref();
    let version = health.map_or("", |health| health.version.as_str());
    let alarms = desk.alarms();
    let text = desk.search.clone();
    let leaving = bench.leaving;
    rsx! {
        header { class: "top",
            div { class: "cell server",
                b { "Ferrex" }
                span { "{desk.place.server}" }
                span { class: "dim", "{version}" }
            }
            label { class: "cell search",
                {sign("search")}
                input {
                    id: "search",
                    r#type: "search",
                    "aria-label": "{desk.finds()}",
                    placeholder: "{desk.finds()}",
                    autocomplete: "off",
                    spellcheck: "false",
                    value: "{text}",
                    oninput: move |event| {
                        bench.act(Message::Search(event.value()));
                    },
                }
                kbd { "Ctrl K" }
            }
            if alarms > 0 {
                button {
                    class: "cell warn",
                    r#type: "button",
                    "aria-label": "{alarms} things need you",
                    onclick: move |_| bench.act(Message::Open(Page::Overview)),
                    {sign("triangle-alert")}
                    b { "{alarms}" }
                }
            }
            div { class: "cell person",
                span { "{desk.place.person}" }
                button {
                    class: "action quiet square",
                    r#type: "button",
                    title: "Account security",
                    "aria-label": "Account security",
                    onclick: move |_| web::go("security"),
                    {sign("lock")}
                }
                button {
                    class: "action quiet square",
                    class: if leaving() { "busy" },
                    r#type: "button",
                    title: "Sign out",
                    "aria-label": "Sign out",
                    "aria-disabled": if leaving() { "true" },
                    onclick: move |_| bench.act(Message::SignOut),
                    {sign("log-out")}
                }
            }
        }
    }
}

/// What was known stays on the page, so it has to say how old that is.
fn lost(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let Some(since) = desk.console.lost_since() else {
        return rsx! {};
    };
    let since = desk.console.clock().since(&Clock::new(since, 0).written());
    rsx! {
        div { class: "notice wrong", role: "alert",
            {sign("triangle-alert")}
            p { "The server does not answer {since}. This is how it was then." }
        }
    }
}

fn notices(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let notices = desk.console.notices().iter().map(|notice| {
        let id = notice.id;
        let close = notice.wrong.then(|| {
            let close = action("Close").quiet().only_sign("x");
            close.on_press(Message::Dismiss(id)).view(bench)
        });
        let name = if notice.wrong {
            "triangle-alert"
        } else {
            "check"
        };
        rsx! {
            div {
                key: "{id}",
                class: if notice.wrong { "notice wrong" } else { "notice" },
                role: "status",
                {sign(name)}
                p { "{notice.text}" }
                {close}
            }
        }
    });
    rsx! { {notices} }
}

fn sections(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let searching = !desk.search.trim().is_empty();
    let groups = desk.console.access.menu().map(|(title, pages)| {
        let pages = pages.into_iter().map(|page| {
            let news = desk.news(page);
            let on = !searching && desk.page() == page;
            rsx! {
                button {
                    key: "{page.name()}",
                    r#type: "button",
                    class: if on { "on" },
                    "aria-current": if on { "page" },
                    title: "{page.title()}",
                    onclick: move |_| bench.act(Message::Open(page)),
                    {sign(page.icon())}
                    span { "{page.title()}" }
                    if news.warns { {sign("triangle-alert")} }
                    if news.count > 0 { b { "{news.count}" } }
                }
            }
        });
        rsx! {
            div { key: "{title}", class: "pages",
                h2 { "{title}" }
                {pages}
            }
        }
    });
    rsx! { {groups} }
}

fn latest(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let Some(line) = desk.console.log.latest() else {
        return rsx! {};
    };
    let time = desk.console.clock().exact(&line.at);
    rsx! {
        span { class: "dim", "{time}" }
        span { class: "latest", "{line.text}" }
    }
}

/// Something that waits for a yes lies over everything else.
fn question(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let Some(question) = &desk.question else {
        return rsx! {};
    };
    let cancel = action("Cancel").id(CANCEL).on_press(Message::No);
    let cancel = cancel.view(bench);
    let yes = action(question.yes()).danger().on_press(Message::Yes);
    let yes = yes.view(bench);
    rsx! {
        div {
            class: "over",
            onclick: move |_| bench.act(Message::No),
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    bench.act(Message::No);
                }
                // Whoever still holds the key that led here has not answered.
                if event.key() == Key::Enter && event.is_auto_repeating() {
                    event.prevent_default();
                }
            },
            div {
                class: "dialog",
                role: "alertdialog",
                // Whoever presses on its words can still close it with Escape.
                tabindex: "-1",
                "aria-modal": "true",
                "aria-labelledby": "question",
                onclick: move |event| event.stop_propagation(),
                h1 { id: "question", "{question.title()}" }
                p { "{question.consequence()}" }
                div { class: "footer", {cancel} {yes} }
            }
        }
    }
}
