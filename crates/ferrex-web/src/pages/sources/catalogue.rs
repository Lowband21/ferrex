//! Everything that a source has, and what becomes of each title.

use super::{DETAILS, lost, top};
use crate::{
    bench::Bench,
    controls::{
        Field, action, attention, choice, empty, facts, ink, loading, picture,
        segments, sign, tick,
    },
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    Mood,
    clock::count,
    desk::{Message, Subject},
    origins::{Offer, Only, Origin},
    sources::{
        catalogue::{Action, COUNTS},
        detail::Detail,
        rules::{CHOOSE, heading},
    },
};
use uuid::Uuid;

pub fn view(bench: Bench, one: &Origin) -> Parts {
    let desk = bench.desk.read();
    let main = rsx! {
        {top(bench, one)}
        {filters(bench)}
        {states(bench)}
        {offers(bench, one)}
        {chosen(bench)}
    };
    let details = match &desk.subject {
        Some(Subject::Offer(_)) => desk.console.sources.looked(),
        _ => None,
    };
    let details = details.map(|title| explained(bench, one, &title));
    Parts::new(main).details(DETAILS, details)
}

fn act(bench: Bench, action: Action) {
    bench.act(Message::Catalogue(action));
}

/// Films or series, words of the title, and a section.
fn filters(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let all = &sources.catalogue;
    let series = all.has_series();
    let kinds = sources.has_both().then(|| {
        let kinds =
            [false, true].map(|series| (series, heading(series).to_owned()));
        segments(kinds, &series, false, move |series| {
            act(bench, Action::Series(series));
        })
    });
    let find = if series {
        "Find a series"
    } else {
        "Find a film"
    };
    let find = Field {
        id: "catalogue-find".into(),
        name: find.into(),
        text: all.words().to_owned(),
        placeholder: find.into(),
        sign: Some("search"),
        ..Field::default()
    };
    let find =
        find.view(move |words| act(bench, Action::Find(words)), None, None);
    let sections = sources.sections(series);
    let sections = sections.map(|one| (one.key.clone(), one.name.clone()));
    let sections = std::iter::once((String::new(), "All sections".to_owned()))
        .chain(sections);
    let open = all.section().unwrap_or_default();
    let sections = choice("Section", sections, open, false, move |key| {
        let key = Some(key).filter(|key| !key.is_empty());
        act(bench, Action::Section(key));
    });
    rsx! { div { class: "filters one", {kinds} {find} {sections} } }
}

/// The titles in a certain state, with how many those are, and the order.
fn states(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let all = &desk.console.sources.catalogue;
    let numbers = all.numbers();
    let only = [None].into_iter().chain(Only::ALL.map(Some));
    let only = only.map(|only| {
        let name = only.map_or("All", Only::title);
        let some = numbers.map(|numbers| match only {
            None => numbers.all,
            Some(Only::Taken) => numbers.taken,
            Some(Only::Doubtful) => numbers.unclear,
            Some(Only::Decided) => numbers.decided,
        });
        let on = all.why().is_none() && all.only() == only;
        let warns = only == Some(Only::Doubtful) && some != Some(0);
        rsx! {
            button {
                key: "{name}",
                r#type: "button",
                class: if on { "on" },
                "aria-pressed": "{on}",
                onclick: move |_| act(bench, Action::Only(only)),
                "{name} "
                if let Some(some) = some {
                    b {
                        class: if warns { "warn" },
                        "{count(some.unsigned_abs())}"
                    }
                }
            }
        }
    });
    let why = all.why().map(|why| {
        let name = why.title(all.has_series());
        rsx! {
            button {
                class: "on why-out",
                r#type: "button",
                title: "Show all again",
                "aria-pressed": "true",
                onclick: move |_| act(bench, Action::Why(None)),
                "{name}"
                {sign("x")}
            }
        }
    });
    // An older server knows one order alone.
    let order = numbers.is_some().then(|| {
        let by_age = all.is_by_age();
        let name = if by_age { "Newest first" } else { "By title" };
        rsx! {
            button {
                class: "last",
                r#type: "button",
                title: "{name}",
                "aria-label": "Order: {name}",
                onclick: move |_| act(bench, Action::Newest(!by_age)),
                {sign("arrow-down-up")}
                span { "{name}" }
            }
        }
    });
    rsx! { div { class: "states", {only} {why} {order} } }
}

fn offers(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let all = &sources.catalogue;
    if all.offers().is_empty() {
        if let Some(why) = all.trouble() {
            let title = "The titles cannot be shown";
            let again = Message::Catalogue(Action::Only(all.only()));
            return lost(bench, title, why, again);
        }
        if all.is_waiting() {
            return loading("Asking the server");
        }
        let (title, words) = sources.nothing(desk.console.clock());
        return empty("film", &title, &words);
    }
    let rows = all.offers().iter().map(|title| offer(bench, one, title));
    let more = all.has_more().then(|| {
        let more = action("Show more").busy(all.is_waiting());
        more.on_press(Message::Catalogue(Action::More)).view(bench)
    });
    let trouble = all.trouble().map(|why| {
        attention("The server did not answer", &format!("{why}."), None)
    });
    rsx! {
        div { class: "scroll offers",
            div { class: "all", {rows} }
            {trouble}
            if let Some(more) = more { div { class: "further", {more} } }
        }
    }
}

/// A title: what it is, how it comes, and what becomes of it.
fn offer(bench: Bench, source: &Origin, one: &Offer) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let id = one.id;
    let (words, mood, why) = sources.stands(one);
    let is_unclear = one.is_unclear();
    let open = match is_unclear {
        true => Message::Unclear(Some(source.id), Some(id)),
        false => Message::Look(Subject::Offer(id)),
    };
    let selected = desk.is_subject(&Subject::Offer(id));
    let picked = sources.catalogue.is_picked(id);
    let choose = format!("Choose {}", one.named());
    let choose = tick(&choose, picked, move |on| {
        act(bench, Action::Tick(id, on));
    });
    // Nobody can be sure about that one.
    let year = one.year.filter(|_| !is_unclear);
    let film = if one.series { "tv" } else { "film" };
    rsx! {
        div {
            key: "{id}",
            class: "offer",
            class: if selected { "selected" },
            {choose}
            button {
                r#type: "button",
                "aria-pressed": "{selected}",
                onclick: move |_| bench.act(open.clone()),
                span { class: "thumb tall",
                    if one.cover.is_some() {
                        {picture(one.cover.as_deref())}
                    } else {
                        {sign(film)}
                    }
                }
                span { class: "words",
                    span { class: "pair",
                        b {
                            "{one.title}"
                            if let Some(year) = year { " " i { "{year}" } }
                        }
                        em { class: ink(mood), "{words}" }
                    }
                    span { class: "pair",
                        span { "{one.tags()}" }
                        if !why.is_empty() {
                            em { class: "dim", "{why}" }
                        }
                    }
                }
            }
        }
    }
}

/// What to do with all that are ticked.
fn chosen(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let all = &desk.console.sources.catalogue;
    let Some(picked) = all.picked() else {
        return rsx! {};
    };
    let lacks = desk.console.sources.lacks_library();
    let busy = all.is_deciding(None);
    let many = |take| Message::Catalogue(Action::Many(take));
    let clear = action("Clear").off(busy);
    let clear = clear
        .on_press(Message::Catalogue(Action::Clear))
        .view(bench);
    let leave = action("Leave out").busy(busy);
    let leave = leave.on_press(many(Some(false))).view(bench);
    let take = action(&*picked.take).lead().busy(busy);
    let (_, library) = desk.console.sources.libraries();
    let take = take.off(lacks && library.is_none());
    let take = take.on_press(many(Some(true))).view(bench);
    rsx! {
        div { class: "changes decision",
            div {
                div {
                    b { "{picked.title}" }
                    if let Some(every) = &picked.all {
                        button {
                            class: "linked",
                            r#type: "button",
                            onclick: move |_| act(bench, Action::All),
                            "{every}"
                        }
                    }
                }
                p { "{COUNTS}" }
            }
            if lacks { div { class: "into", {into(bench)} } }
            {clear}
            {leave}
            {take}
        }
    }
}

/// Which library titles go to, where no rule says that.
fn into(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let (all, chosen) = desk.console.sources.libraries();
    let all = all.into_iter().map(|(id, name)| (id.to_string(), name));
    let none = chosen.is_none();
    let first = none.then(|| (String::new(), CHOOSE.to_owned()));
    let chosen = chosen.map(|id| id.to_string()).unwrap_or_default();
    let all = first.into_iter().chain(all);
    choice("Into", all, &chosen, false, move |id| {
        if let Ok(id) = Uuid::parse_str(&id) {
            act(bench, Action::Into(id));
        }
    })
}

/// One title: where it stands and why, what somebody can decide about that,
/// and what plays it.
fn explained(bench: Bench, source: &Origin, one: &Detail) -> Element {
    let lacks = bench.desk.read().console.sources.lacks_library();
    let id = one.id;
    let compare = Message::Unclear(Some(source.id), Some(id));
    let ways = one.ways.iter().map(|way| {
        let take = way.take;
        rsx! {
            button {
                key: "{way.name}",
                r#type: "button",
                role: "radio",
                "aria-checked": "{way.on}",
                disabled: one.is_deciding,
                onclick: move |_| act(bench, Action::Decide(id, take)),
                i { class: "dot" }
                span { "{way.name}" }
                if !way.note.is_empty() {
                    span { class: "dim", "{way.note}" }
                }
            }
        }
    });
    let editions = one.editions.iter().map(|edition| {
        let all = edition.sources.iter().enumerate();
        let all = all.map(|(at, (own, name, note))| {
            rsx! {
                div { key: "{at}",
                    {sign(if *own { "hard-drive" } else { source.kind.sign() })}
                    span { "{name}" }
                    if let Some(note) = note { em { "{note}" } }
                }
            }
        });
        rsx! {
            div { key: "{edition.name}", class: "edition",
                b { "{edition.name}" }
                {all}
            }
        }
    });
    // That is a heading, so nothing special about it is no reason to hide it.
    let look = match one.mood {
        Mood::Quiet => "",
        mood => ink(mood),
    };
    let (wide, poster) = match &one.picture {
        Some((address, true)) => (Some(address), None),
        Some((address, false)) => (None, Some(address)),
        None => (None, None),
    };
    rsx! {
        div { class: "scroll",
            div {
                class: if wide.is_some() { "still" } else { "named" },
                if let Some(address) = wide { {picture(Some(address))} }
                if let Some(address) = poster {
                    span { class: "thumb tall", {picture(Some(address))} }
                }
                div {
                    h2 { "{one.title}" }
                    p { "{one.line}" }
                }
            }
            section { class: "why",
                h3 { class: look, "{one.stands}" }
                if !one.why.is_empty() { p { "{one.why}" } }
                if !one.ways.is_empty() {
                    if lacks { {into(bench)} }
                    div {
                        class: "ways-in",
                        class: if one.is_deciding { "busy" },
                        role: "radiogroup",
                        {ways}
                    }
                }
            }
            if !one.editions.is_empty() {
                section { class: "why",
                    h3 { "Its editions, and what plays them" }
                    {editions}
                }
            }
            section { class: "why",
                h3 { "{one.asks[0]}" }
                p { "{one.asks[1]}" }
                div { class: "ways",
                    {action("Compare it").on_press(compare).view(bench)}
                }
            }
            section { class: "why",
                h3 { "At {source.name}" }
                if let Some(story) = &one.story { p { "{story}" } }
                {facts(one.facts.clone())}
            }
        }
    }
}
