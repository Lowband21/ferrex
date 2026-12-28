//! Files whose match is missing or doubtful, beside the titles they could be.

use super::Parts;
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, choice, empty, footer, loading, picture, sign,
        statement,
    },
    seam::{Line, Seam, companion, list, pixels},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::Message,
    page::Page,
    review::{Candidate, Case, Fits, Group, Item, Review, Verdict},
};
use uuid::Uuid;

const LIST: Seam = list("review.list");
const DETAILS: Seam = companion("review.details");
/// Five groups below their heading.
const GROUPS: Seam = pixels("review.groups", 225.0, 81.0, 420.0);
/// The names of what is compared, and the least that a title needs.
const NAMES: usize = 122;
const TITLE: usize = 150;
/// How wide they get where there is more room than that.
const WIDEST: usize = 320;

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let Some(known) = review.known() else {
        let Some(why) = review.trouble() else {
            return Parts::waiting();
        };
        let again = action("Try again").on_press(Message::Open(Page::Review));
        return Parts::new(rsx! {
            div { class: "empty",
                {sign("triangle-alert")}
                h3 { "The list cannot be shown" }
                p { "{why}." }
                {again.view(bench)}
            }
        });
    };
    let height = bench.panes.read().length(GROUPS);
    let files = known.items.iter().map(|item| file(bench, item));
    let older = known.next.is_some().then(|| {
        let older = action("Show older ones").busy(review.is_waiting());
        footer(bench, [older.on_press(Message::OlderReview)])
    });
    let list = rsx! {
        div { class: "groups", height: "{height}",
            {bar("Review", &known.summary(), vec![])}
            div { class: "scroll", {groups(bench, known)} }
        }
        Line { seam: GROUPS, down: true }
        {libraries(bench)}
        div { class: "scroll", {files} {older} }
    };
    let details = review.case().map(|case| details(bench, case));
    Parts::new(middle(bench))
        .list(LIST, list)
        .details(DETAILS, details)
}

fn groups(bench: Bench, known: &Review) -> Element {
    let open = bench.desk.read().console.review.group();
    let groups = known
        .groups
        .iter()
        .filter(|one| one.group != Group::Unknown);
    let groups = groups.map(|one| {
        let (group, on) = (one.group, one.group == open);
        let waits = on && one.count > 0 && group != Group::Decided;
        rsx! {
            button {
                key: "{group.name()}",
                r#type: "button",
                class: if on { "selected" },
                "aria-pressed": "{on}",
                onclick: move |_| bench.act(Message::ReviewGroup(group)),
                span { "{group.title()}" }
                b { class: if waits { "warn" }, "{one.count}" }
            }
        }
    });
    rsx! { {groups} }
}

/// Shows one library alone, if there are several.
fn libraries(bench: Bench) -> Option<Element> {
    let desk = bench.desk.read();
    let all = &desk.console.libraries.as_ref()?.all;
    if all.len() < 2 {
        return None;
    }
    let every = (String::new(), "All libraries".to_owned());
    let names = all.iter().map(|one| (one.id.to_string(), one.name.clone()));
    let of = desk.console.review.library();
    let of = of.map(|id| id.to_string()).unwrap_or_default();
    let names = std::iter::once(every).chain(names);
    let choice = choice("Library", names, &of, false, move |id| {
        let id = Uuid::parse_str(&id).ok();
        bench.act(Message::ReviewLibrary(id));
    });
    Some(rsx! { div { class: "filters", {choice} } })
}

/// One file or series, with a box to decide about several together.
fn file(bench: Bench, item: &Item) -> Element {
    let desk = bench.desk.read();
    let on = desk.console.review.is_picked(&item.id);
    let (pick, also) = (item.id.clone(), Message::Also(item.id.clone()));
    let ticks = desk.may(&also);
    rsx! {
        div {
            key: "{item.id}",
            class: "file",
            class: if on { "selected" },
            button {
                r#type: "button",
                "aria-pressed": "{on}",
                onclick: move |_| bench.act(Message::Pick(pick.clone())),
                span { class: "thumb tall", {picture(item.poster.as_deref())} }
                span { class: "words",
                    b { "{item.name}" }
                    span { class: if on { "warn" } else { "dim" }, "{item.why}" }
                }
            }
            if ticks {
                button {
                    class: "tick",
                    r#type: "button",
                    role: "checkbox",
                    title: "Decide about several together",
                    "aria-label": "Also {item.name}",
                    "aria-checked": "{on}",
                    onclick: move |_| bench.act(also.clone()),
                    i { if on { {sign("check")} } }
                }
            }
        }
    }
}

fn middle(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let picked = review.picked().count();
    let page = match review.case() {
        Some(case) => compared(bench, case),
        None if picked > 1 => together(bench, picked),
        None => match review.trouble() {
            Some(why) => empty(
                "triangle-alert",
                "This cannot be shown",
                &format!("{why}."),
            ),
            None if picked == 1 || review.is_waiting() => {
                loading("Asking the server")
            }
            None => {
                let (title, words) = review.group().nothing();
                empty("list-checks", title, words)
            }
        },
    };
    rsx! { {page} {buttons(bench)} }
}

/// The bar at the bottom, whose last button does what helps the most.
fn buttons(bench: Bench) -> Option<Element> {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let busy = review.is_deciding();
    let others = review.others().into_iter().map(|(word, verdict)| {
        action(word).off(busy).on_press(Message::Decide(verdict))
    });
    let lead = review.lead().map(|(word, verdict)| {
        action(word)
            .lead()
            .busy(busy)
            .on_press(Message::Decide(verdict))
    });
    let all: Vec<_> = others.chain(lead).collect();
    if all.is_empty() || !desk.may(&Message::Decide(Verdict::Ignore)) {
        return None;
    }
    let words = match review.group() {
        Group::Decided => "What you take back comes up again.",
        _ => "Scans keep your choice.",
    };
    let all = all.into_iter().map(|one| one.view(bench));
    Some(rsx! {
        div { class: "changes decision", div { p { "{words}" } } {all} }
    })
}

/// The file and the titles it could be, side by side.
fn compared(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let titles = review.titles();
    // What is damaged or without its artwork has the right title already.
    let asks = !matches!(case.item.group, Group::Unreadable | Group::Details)
        && desk.may(&Message::FindTitle);
    let least = NAMES + TITLE * (titles.len() + 1);
    let most = NAMES + WIDEST * (titles.len() + 1);
    let heads = titles.iter().map(|title| head(bench, title));
    let lines = case.lines(titles.iter());
    let lines = lines.iter().map(|line| {
        let (file, known) = &line.file;
        let said = line.titles.iter().zip(titles).map(
            |((words, fits), title)| {
                let (name, ink) = match fits {
                    Fits::Same => (Some("check"), "same"),
                    Fits::Close => (Some("check"), "close"),
                    Fits::Different => (Some("x"), "warn"),
                    Fits::Unknown => (None, "dim"),
                };
                let tmdb = title.tmdb;
                rsx! {
                    td {
                        key: "{tmdb}",
                        class: if is_chosen(bench, tmdb) { "chosen" },
                        onclick: move |_| bench.act(Message::ChooseTitle(tmdb)),
                        span { class: "{ink}",
                            if let Some(name) = name { {sign(name)} }
                            "{words}"
                        }
                    }
                }
            },
        );
        rsx! {
            tr { key: "{line.name}",
                th { scope: "row", "{line.name}" }
                td { class: if !known { "dim" }, "{file}" }
                {said}
            }
        }
    });
    let file = &case.file;
    let yours = if file.holds.is_some() {
        "Your folder"
    } else {
        "Your file"
    };
    let place = file.holds.as_deref().unwrap_or(&file.place);
    let none = review.is_searched() && titles.is_empty();
    rsx! {
        {statement(&case.item.why, case.hint.as_deref(), None)}
        div { class: "scroll compared",
            div { class: "across",
                table { min_width: "{least}px", max_width: "{most}px",
                    thead {
                        tr {
                            td {}
                            th { scope: "col",
                                span { class: "poster", {sign("square-play")} }
                                b { "{yours}" }
                                span { class: "soft", title: "{file.name}",
                                    "{file.name}"
                                }
                                span { class: "dim", "{place}" }
                            }
                            {heads}
                        }
                    }
                    tbody { {lines} }
                }
            }
            if asks {
                {search(bench)}
                if none {
                    {empty(
                        "search",
                        "Nothing has that title",
                        "Fewer words find more. A link or number from TMDB, \
                         IMDb or TVDB always works.",
                    )}
                }
            }
            div { class: "inline",
                {explained(bench, case)}
                {asides(bench, case)}
            }
        }
    }
}

fn is_chosen(bench: Bench, tmdb: u64) -> bool {
    let desk = bench.desk.read();
    desk.console
        .review
        .chosen()
        .is_some_and(|one| one.tmdb == tmdb)
}

/// The name and the poster of a title. Whoever presses it sees what it would
/// change to take it.
fn head(bench: Bench, title: &Candidate) -> Element {
    let (tmdb, on) = (title.tmdb, is_chosen(bench, title.tmdb));
    let by = title.by.as_deref().unwrap_or_default();
    rsx! {
        th { key: "{tmdb}", scope: "col", class: if on { "chosen" },
            button {
                r#type: "button",
                "aria-pressed": "{on}",
                onclick: move |_| bench.act(Message::ChooseTitle(tmdb)),
                span { class: "poster",
                    if title.poster.is_some() {
                        {picture(title.poster.as_deref())}
                    } else {
                        "No artwork"
                    }
                }
                b { "{title.title}" }
                span { class: "soft", "{title.when()}" }
                span { class: "dim", "{by}" }
            }
        }
    }
}

fn search(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let field = Field {
        id: "review-find".into(),
        name: "Another title".into(),
        text: review.find().to_owned(),
        placeholder: "Title, year or a TMDB link".into(),
        ..Field::default()
    };
    let typed = move |text| bench.act(Message::TypeTitle(text));
    let submit = Box::new(move || bench.act(Message::FindTitle));
    let field = field.view(typed, Some(submit), None);
    let some = !review.find().trim().is_empty();
    let find = action("Search").busy(review.is_searching()).off(!some);
    let find = find.on_press(Message::FindTitle);
    rsx! {
        div { class: "another",
            span { class: "dim", "Another title" }
            {field}
            {find.view(bench)}
        }
    }
}

/// Several files that somebody decides about together.
fn together(bench: Bench, picked: usize) -> Element {
    let desk = bench.desk.read();
    let rows = desk.console.review.picked().map(|item| {
        let best = match &item.best {
            Some(best) => format!("Fits best: {best}"),
            None if item.is_short => "Short enough for a trailer".into(),
            None => "Nothing fits well".into(),
        };
        let out = action("Leave out").quiet().only_sign("x");
        let out = out.on_press(Message::Also(item.id.clone()));
        rsx! {
            div { key: "{item.id}", class: "entry",
                span { class: "thumb tall", {picture(item.poster.as_deref())} }
                span { class: "words",
                    b { "{item.name}" }
                    span { class: "dim", "{item.why}" }
                }
                span { class: "words", span { class: "soft", "{best}" } }
                {out.view(bench)}
            }
        }
    });
    let words = "What you decide goes for all of them";
    rsx! {
        {statement(&format!("{picked} files"), Some(words), None)}
        div { class: "scroll", {rows} }
    }
}

/// Why it is here, what a choice changes, and how to avoid the question.
fn details(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let head = match desk.console.review.chosen() {
        Some(title) => rsx! {
            div { class: "still",
                {picture(title.backdrop.as_deref())}
                h2 { "{title.title}" }
                p { "{title.about()}" }
            }
        },
        None => bar(&case.item.name, "", vec![]),
    };
    rsx! {
        div { class: "scroll", {head} {explained(bench, case)} }
        {asides(bench, case)}
    }
}

/// Everything there is to say about it, part by part.
fn explained(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let effect = desk.console.review.effect();
    let next = effect.and_then(|effect| effect.advice());
    rsx! {
        {part(bench, "Why it is here", &case.story, None)}
        if let Some((name, words)) = case.as_trailer() {
            {part(bench, name, words, None)}
        }
        if let Some(effect) = effect {
            {part(bench, "What this choice changes", &effect.say(), None)}
        }
        if let Some((words, folder)) = next {
            {part(bench, "So it matches by itself next time", &words, Some(folder))}
        }
        {part(bench, "Where it is", "", Some(&case.file.path))}
    }
}

/// What does not decide anything.
fn asides(bench: Bench, case: &Case) -> Element {
    let busy = bench.desk.read().console.review.is_deciding();
    let again = case.can.contains(&Verdict::LookAgain).then(|| {
        let again = action("Look again").busy(busy);
        again.on_press(Message::Decide(Verdict::LookAgain))
    });
    let copy = action("Copy the path");
    let copy = copy.on_press(Message::Copy(case.file.path.clone()));
    footer(bench, again.into_iter().chain([copy]))
}

/// A heading with some words, and perhaps a name to take over as it is.
fn part(bench: Bench, name: &str, words: &str, code: Option<&str>) -> Element {
    let code = code.map(|code| {
        let copy = action("Copy").only_sign("copy");
        let copy = copy.on_press(Message::Copy(code.to_owned()));
        rsx! { div { class: "taken", pre { "{code}" } {copy.view(bench)} } }
    });
    rsx! {
        section { class: "why",
            h3 { "{name}" }
            if !words.is_empty() { p { "{words}" } }
            {code}
        }
    }
}
