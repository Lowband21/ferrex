//! What a source brings, what people watch from it, and how it is connected.

use super::{
    ALONG, leaves, top,
    wall::{Card, Wall},
};
use crate::{
    bench::Bench,
    charts,
    controls::{
        action, attention, bar, counted_segments, empty, entry, facts, footer,
    },
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::Message,
    origins::{Asked, Offer, Only, Origin, Overview, Watched},
    sources::{
        Fate, Share,
        rules::heading,
        shown::{NOTHING_CAME, OFF},
    },
};

pub fn view(bench: Bench, one: &Origin) -> Parts {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    if sources.is_fresh(one) {
        return super::rules::first(bench, one);
    }
    let main = match &sources.overview {
        _ if one.fault().is_some() || !one.enabled => rests(bench, one),
        overview => works(bench, one, overview.as_ref()),
    };
    let along = rsx! {
        {bar("Connection", "", vec![])}
        div { class: "scroll", {connection(bench, one)} }
        {changes(bench, one)}
    };
    let main = rsx! {
        {top(bench, one)}
        {main}
    };
    Parts::new(main).along(ALONG, along)
}

/// One that titles come from. An older server does not tell more than how
/// many.
fn works(bench: Bench, one: &Origin, overview: Option<&Overview>) -> Element {
    let needs = one.needs();
    let look = match (overview, &needs) {
        (None, _) => "bare",
        (Some(_), None) => "settled",
        (Some(_), Some(_)) => "",
    };
    let unclear = overview.map_or(&[][..], |all| &all.unclear);
    rsx! {
        div { class: "scroll brings",
            div { class: "all {look}",
                if let Some(needs) = needs {
                    {decides(bench, one, &needs, unclear)}
                }
                if let Some(all) = overview { {newest(bench, all)} }
                {offers(bench, one)}
                if let Some(all) = overview { {watched(bench, &all.watched)} }
            }
            {inline(bench, one)}
        }
    }
}

/// Titles that wait until somebody says which ones they are, and what helps
/// with that, where there is room for it.
fn decides(
    bench: Bench,
    one: &Origin,
    (title, words): &(String, &'static str),
    unclear: &[Offer],
) -> Element {
    let id = one.id;
    let decide = action("Decide").lead();
    let decide = decide.on_press(Message::Unclear(Some(id), None));
    let rows = unclear.iter().map(|offer| {
        let doubt = offer.doubt.as_ref();
        let row = entry(offer.title.clone()).poster(offer.cover.clone());
        let row = match doubt {
            Some(doubt) => {
                let (fits, by) = doubt.hint();
                row.detail(doubt.say(offer.series), "dim").aside(fits, by)
            }
            None => row,
        };
        row.on_press(Message::Unclear(Some(id), Some(offer.id)))
            .view(bench)
    });
    let more = one.titles.unclear() - unclear.len() as i64;
    rsx! {
        section { class: "needs",
            {attention(title, words, Some(decide.view(bench)))}
            div { class: "needs-more",
                {rows}
                if more > 0 && !unclear.is_empty() {
                    p { class: "help dim", "{more} more" }
                }
            }
        }
    }
}

/// What has come into the libraries from it.
fn newest(bench: Bench, all: &Overview) -> Element {
    let series = all.newest.first().is_some_and(|one| one.series);
    let every = Asked {
        only: Some(Only::Taken),
        ..Asked::newest(series)
    };
    let every = action("Show all").quiet().on_press(Message::Offers(every));
    let cards: Vec<_> = all.newest.iter().map(Card::brought).collect();
    let every = (!cards.is_empty()).then(|| every.view(bench));
    rsx! {
        section { class: "new",
            {bar("Newest from here", &all.came(), every.into_iter().collect())}
            if cards.is_empty() {
                p { class: "help dim", "{NOTHING_CAME}" }
            } else {
                Wall { look: "twice", cards }
            }
        }
    }
}

/// What it has, section by section, and how much of that is taken.
fn offers(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let series = sources.series;
    let kinds = sources.has_both().then(|| {
        let kinds = [false, true].map(|series| {
            let (all, ..) = one.titles.of(series);
            (series, heading(series).to_owned(), Some(counted(all)))
        });
        counted_segments(kinds, &series, false, move |series| {
            bench.act(Message::ShowSeries(series));
        })
    });
    let parts = sources.shares();
    let parts = parts.iter().map(|one| part(bench, series, one));
    let look = |fate| match fate {
        Fate::Here => "full",
        Fate::Soon => "soon",
        Fate::Unclear => "waits",
        Fate::Out => "rest",
    };
    rsx! {
        section { class: "parts-of",
            {bar("What it offers", "", kinds.into_iter().collect())}
            {parts}
            ul { class: "legend under",
                for (fate, name, some) in sources.fates() {
                    li { key: "{name}",
                        i { class: look(fate) }
                        "{name} "
                        b { "{some}" }
                    }
                }
            }
        }
    }
}

fn part(bench: Bench, series: bool, one: &Share) -> Element {
    let open = Asked {
        section: Some(one.key.clone()),
        ..Asked::newest(series)
    };
    let is_empty = one.has == 0.0;
    let shares = [(one.has, "have"), (one.soon, "soon"), (one.waits, "waits")];
    rsx! {
        button {
            key: "{one.key}",
            class: "part",
            class: if is_empty { "none" },
            r#type: "button",
            onclick: move |_| bench.act(Message::Offers(open.clone())),
            b { "{one.name}" }
            {charts::shares(&shares)}
            span {
                if let Some(taken) = &one.taken {
                    b { "{taken}" }
                    " of "
                }
                "{one.all}"
            }
        }
    }
}

/// How often somebody watched a title of it, and which ones.
fn watched(bench: Bench, watched: &Watched) -> Element {
    let desk = bench.desk.read();
    let clock = *desk.console.clock();
    let often = desk.console.sources.often(watched);
    let cards = watched.titles.iter();
    let cards = cards.map(|one| Card::brought(&one.title).note(one.say()));
    let cards: Vec<_> = cards.collect();
    rsx! {
        section { class: "used-by",
            {bar("Watched from here", &often, vec![])}
            if watched.times() > 0 {
                div { class: "used",
                    {charts::often(watched.bars(&clock), &watched.axis(&clock))}
                }
                Wall { look: "once", cards }
            }
        }
    }
}

/// One that nothing plays from at the moment: why, what helps, and what waits
/// for it.
fn rests(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let overview = sources.overview.as_ref();
    let waits = overview.and_then(|all| all.waits.as_ref());
    let trouble = one
        .fault()
        .map(|all| attention(all.title(), &all.advice(one.kind), None));
    let waits = waits.filter(|all| !all.titles.is_empty()).map(|all| {
        let (title, note) = one.waiting(all);
        let cards: Vec<_> = all.titles.iter().map(Card::of).collect();
        rsx! {
            div { class: "ruled", {bar(title, &note, vec![])} }
            Wall { look: "", cards }
        }
    });
    let nothing = sources.just_rests().then(|| empty("cloud", OFF.0, OFF.1));
    let (fields, save) = match &desk.login {
        Some(draft) => {
            let (fields, save) = super::form::again(bench, draft);
            (Some(fields), Some(save))
        }
        None => (None, None),
    };
    rsx! {
        div { class: "scroll rests",
            {trouble}
            {fields}
            {waits}
            {nothing}
            {inline(bench, one)}
        }
        {save}
    }
}

/// The connection once more, at the end of the work, where there is no room
/// beside it.
fn inline(bench: Bench, one: &Origin) -> Element {
    rsx! {
        div { class: "inline",
            {bar("Connection", "", vec![])}
            {connection(bench, one)}
            {changes(bench, one)}
        }
    }
}

/// Who watches from it now, what it allows, and how the last look went.
fn connection(bench: Bench, one: &Origin) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let people = desk.console.people.as_ref().map(|all| all.accounts.len());
    let (used, free) = one.places();
    let plays = one.enabled && one.fault().is_none();
    let has_places = plays && !(used.is_empty() && free == 0);
    let last = one.refresh.as_ref().map(|last| {
        let (title, now) = match last.is_running() {
            true => ("Looking through it", Some(last.so_far(clock))),
            false => ("Last look", None),
        };
        rsx! {
            section { class: "why",
                h3 { "{title}" }
                if let Some(now) = now { p { class: "live", "{now}" } }
                {facts(last.facts(clock))}
                if let Some(says) = last.says() { p { "{says}" } }
            }
        }
    });
    rsx! {
        if has_places {
            div { class: "streams",
                for (at, (who, what)) in used.iter().enumerate() {
                    div { key: "{at}", class: "film",
                        b { "{who}" }
                        span { class: "soft", "{what}" }
                    }
                }
                for at in 0..free { div { key: "free {at}" } }
            }
            p { class: "room", "{one.streams()}" }
        }
        {facts(one.facts(clock, people))}
        {last}
    }
}

/// To change the connection, or to end it.
fn changes(bench: Bench, one: &Origin) -> Element {
    let change = Message::WriteSource(Some(one.id));
    let change = action("Change").on_press(change);
    let change = one.can_change().then_some(change);
    let leave = leaves(bench, one, "Disconnect");
    footer(bench, std::iter::once(leave).chain(change))
}

fn counted(some: i64) -> String {
    ferrex_console::clock::count(some.max(0).unsigned_abs())
}
