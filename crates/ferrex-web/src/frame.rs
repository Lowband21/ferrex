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
use ferrex_console::{
    clock::Clock,
    desk::{Desk, Message},
    log::LOG,
};

/// The button that says no to a question. The keyboard starts there, because
/// whoever presses Enter twice has not said yes.
pub const CANCEL: &str = "cancel";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    Question,
    Error(u32),
    Issues,
}

impl Popup {
    fn active(desk: &Desk) -> Option<Self> {
        if desk.question.is_some() {
            Some(Self::Question)
        } else if let Some(notice) = desk.console.alert() {
            Some(Self::Error(notice.id))
        } else {
            desk.reviewing_issues.then_some(Self::Issues)
        }
    }

    fn close(self) -> Message {
        match self {
            Self::Question => Message::No,
            Self::Error(id) => Message::Dismiss(id),
            Self::Issues => Message::Issues(false),
        }
    }
}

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
    // Include the id so that the next queued error gets focus even when
    // there was no intervening frame without a dialog. A direct browser
    // callback (copy, sign out) can also report a failure.
    let active = use_memo(move || Popup::active(&bench.desk.read()));
    use_effect(move || {
        if active().is_some() {
            spawn(web::focus_soon(CANCEL));
        }
    });
    let asks = active().is_some();
    let rail = panes.length(RAIL);
    let strip = panes.length(STRIP);
    rsx! {
        div {
            class: "frame",
            // Nothing else can be reached until it is answered.
            "inert": asks.then_some("true"),
            // Details that lie over the work close, but not with a form that
            // somebody fills in.
            onkeydown: move |event| {
                if event.key() == Key::Escape && web::lies_over() {
                    bench.act(Message::Shut);
                }
            },
            Top {}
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
        if !asks {
            div { class: "toast-region", role: "status", "aria-live": "polite", "aria-relevant": "additions",
                for notice in bench.desk.read().console.toasts() {
                    Toast { key: "{notice.id}", id: notice.id, words: notice.text.clone() }
                }
            }
        }
        if let Some(popup) = active() { {question(bench, popup)} }
    }
}

#[component]
fn Top() -> Element {
    let bench = use_context::<Bench>();
    let desk = bench.desk.read();
    let health = desk.console.health.as_ref();
    let version = health.map_or("", |health| health.version.as_str());
    let lost = desk.console.lost_since().map(|since| {
        let since = desk.console.clock().since(&Clock::new(since, 0).written());
        format!("Offline · Last update {since}")
    });
    let alarms = desk.alarms();
    let text = desk.search.clone();
    let leaving = bench.leaving;
    rsx! {
        header { class: "top",
            div { class: "cell server",
                b { "Ferrex" }
                span { title: "{desk.place.server}", "{desk.place.server}" }
                if let Some(words) = lost {
                    span { class: "warn", role: "status", title: "{words}", "Offline" }
                } else {
                    span { class: "dim", "{version}" }
                }
            }
            label { class: "cell search",
                {sign("search")}
                span { class: "query",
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
                    span { "aria-hidden": "true", "Find" }
                }
                kbd { "Ctrl K" }
            }
            button {
                class: "cell issues",
                class: if alarms > 0 { "warn" },
                r#type: "button",
                title: "Server issues",
                "aria-label": "Server issues ({alarms})",
                "aria-haspopup": "dialog",
                onclick: move |_| bench.act(Message::Issues(true)),
                {sign("triangle-alert")}
                b { "{alarms}" }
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

/// A short confirmation. Its lifetime belongs to the shared console clock.
#[component]
fn Toast(id: u32, words: String) -> Element {
    let bench = use_context::<Bench>();
    let close = action("Dismiss")
        .quiet()
        .only_sign("x")
        .on_press(Message::Dismiss(id));
    crate::controls::toast(words, false, close.view(bench))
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

/// One decision at a time, with a safe initial focus and the work inert.
fn question(bench: Bench, popup: Popup) -> Element {
    let desk = bench.desk.read();
    let (title, words, cancel, yes) = match popup {
        Popup::Question => {
            let Some(question) = &desk.question else {
                return rsx! {};
            };
            let yes = action(question.yes()).danger().on_press(Message::Yes);
            (
                question.title(),
                question.consequence(),
                "Cancel",
                Some(yes.view(bench)),
            )
        }
        Popup::Error(_) => {
            let Some(notice) = desk.console.alert() else {
                return rsx! {};
            };
            ("Action failed".into(), notice.text.clone(), "Dismiss", None)
        }
        Popup::Issues => ("Server issues".into(), String::new(), "Close", None),
    };
    let issues = (popup == Popup::Issues).then(|| desk.issues());
    let cancel = action(cancel)
        .id(CANCEL)
        .on_press(popup.close())
        .view(bench);
    rsx! {
        div {
            class: "over",
            onclick: move |_| bench.act(popup.close()),
            onkeydown: move |event| {
                if event.key() == Key::Escape && !event.is_auto_repeating() {
                    bench.act(popup.close());
                }
                // Whoever still holds the key that led here has not answered.
                if event.key() == Key::Enter && event.is_auto_repeating() {
                    event.prevent_default();
                }
            },
            div {
                class: "dialog",
                role: if popup == Popup::Issues { "dialog" } else { "alertdialog" },
                // Whoever presses on its words can still close it with Escape.
                tabindex: "-1",
                "aria-modal": "true",
                "aria-labelledby": "question",
                "aria-describedby": "question-body",
                onclick: move |event| event.stop_propagation(),
                h1 { id: "question", "{title}" }
                if let Some(issues) = issues {
                    div { id: "question-body", class: "issue-list",
                        if issues.is_empty() {
                            p { "All issues have been resolved." }
                        }
                        for issue in issues {
                            section {
                                h2 { "{issue.title}" }
                                p { "{issue.detail}" }
                                if let Some((label, go, busy)) = issue.remedy {
                                    {action(label).busy(busy).on_press(go).view(bench)}
                                }
                            }
                        }
                    }
                } else {
                    p { id: "question-body", "{words}" }
                }
                div { class: "footer", {cancel} {yes} }
            }
        }
    }
}
