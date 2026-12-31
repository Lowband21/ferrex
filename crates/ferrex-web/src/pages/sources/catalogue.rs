//! What a source offers, and what to do with a single title.

use super::{lost, which};
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, choice, empty, entry, facts, footer, ink, loading,
        segments,
    },
    pages::{
        Parts,
        review::{ANOTHER, another},
    },
    seam::{Seam, details as details_seam},
    table::{Column, Table, column},
};
use dioxus::prelude::*;
use ferrex_console::{
    clock::count,
    desk::{Message, Subject, Tab},
    origins::{Offer, Only},
    review::NOTHING,
    sources::{catalogue::Action, identity::WHICH, rules::heading},
};

const DETAILS: Seam = details_seam("sources.title");
const COLUMNS: [Column; 4] = [
    column("Title", "minmax(160px, 3fr)").or("minmax(0, 3fr)"),
    column("Language", "80px").leaves(),
    column("Picture", "90px").leaves(),
    column("How it stands", "minmax(170px, 2fr)").or("minmax(0, 2fr)"),
];

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let catalogue = &desk.console.sources.catalogue;
    let more = catalogue.has_more().then(|| {
        let more = action("Show more").busy(catalogue.is_waiting());
        footer(bench, [more.on_press(Message::Catalogue(Action::More))])
    });
    let main = rsx! { {filters(bench)} {titles(bench)} {more} };
    let chosen = match &desk.subject {
        Some(Subject::Offer(id)) => catalogue.offer(*id),
        _ => None,
    };
    let details = chosen.map(|one| explained(bench, one));
    Parts::new(main).details(DETAILS, details)
}

fn filters(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let catalogue = &sources.catalogue;
    let series = catalogue.has_series();
    let act = move |action| bench.act(Message::Catalogue(action));
    let kinds = [false, true].map(|one| (one, heading(one).to_owned()));
    let kinds = segments(kinds, &series, false, move |series| {
        act(Action::Series(series));
    });
    let sections = sources.sections(series).map(|one| {
        let titles = count(one.titles.unsigned_abs());
        (one.key.clone(), format!("{} ({titles})", one.name))
    });
    let all = |name: &str| std::iter::once((String::new(), name.to_owned()));
    let section = catalogue.section().unwrap_or_default();
    let sections = all("All sections").chain(sections);
    let sections = choice("Section", sections, section, false, move |key| {
        act(Action::Section(Some(key).filter(|key| !key.is_empty())));
    });
    let states = Only::ALL.map(|one| (one.name().into(), one.title().into()));
    let states = all("All titles").chain(states);
    let only = catalogue.only().map_or("", Only::name);
    let states = choice("State", states, only, false, move |name| {
        act(Action::Only(Only::named(&name)));
    });
    let find = Field {
        id: "find-offer".into(),
        name: "Words in a title".into(),
        text: catalogue.words().into(),
        placeholder: "Words in a title".into(),
        sign: Some("search"),
        ..Field::default()
    };
    let find = find.view(move |text| act(Action::Find(text)), None, None);
    rsx! {
        div { class: "filters",
            {which(bench, Tab::Catalogue)}
            {kinds}
            {sections}
            {states}
            {find}
        }
    }
}

fn titles(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let catalogue = &sources.catalogue;
    let count = catalogue.offers().len();
    if count == 0 {
        if catalogue.is_waiting() {
            return loading("Looking through the catalogue");
        }
        if let Some(why) = catalogue.trouble() {
            let title = "The catalogue cannot be shown";
            return lost(bench, title, why, Message::Tab(Tab::Catalogue));
        }
        let (title, words) = sources.nothing(desk.console.clock());
        return empty("cloud", &title, &words);
    }
    let mut all = catalogue.offers().iter();
    let chosen = all.position(|one| desk.is_subject(&Subject::Offer(one.id)));
    rsx! {
        Table {
            columns: COLUMNS.to_vec(),
            count,
            height: 36.0,
            measured: true,
            chosen,
            cells: move |row| cells(bench, row),
            onchoose: move |row: usize| {
                let id = {
                    let desk = bench.desk.peek();
                    let all = desk.console.sources.catalogue.offers();
                    all.get(row).map(|one| one.id)
                };
                if let Some(id) = id {
                    bench.act(Message::Look(Subject::Offer(id)));
                }
            },
        }
    }
}

fn cells(bench: Bench, row: usize) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let Some(one) = sources.catalogue.offers().get(row) else {
        return rsx! {};
    };
    let (status, mood) = sources.status(one);
    rsx! {
        span { "{one.named()}" }
        span { class: "soft leaves", "{one.speaks()}" }
        span { class: "soft leaves", "{one.picture()}" }
        span { class: ink(mood), "{status}" }
    }
}

fn explained(bench: Bench, one: &Offer) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let (status, mood) = sources.status(one);
    let (hinders, helps) = sources.hinders(one).unzip();
    let helps = helps.flatten();
    let helps =
        helps.map(|rule| action("Open the rules").on_press(rule).view(bench));
    let turn = sources.catalogue.turn(one).map(|(word, turn)| {
        action(word).on_press(Message::Catalogue(turn)).view(bench)
    });
    let is_asked = sources.catalogue.identity.is_open(one.id);
    let busy = sources.catalogue.is_deciding(one.id);
    let decisions = one.decisions().into_iter().map(|(word, take)| {
        let decide = Action::Decide(one.id, take);
        let button = action(word).busy(busy);
        let button = button.on_press(Message::Catalogue(decide));
        // Nothing comes of that yet while nobody knows which title it is.
        if take == Some(true) && !one.is_doubtful {
            button.lead()
        } else {
            button
        }
    });
    rsx! {
        {bar(&one.named(), "", vec![])}
        div { class: "scroll",
            div { class: "doing",
                p { class: ink(mood), "{status}" }
                if let Some(words) = hinders { p { class: "dim", "{words}" } }
                if let Some(helps) = helps { div { {helps} } }
                if let Some(turn) = turn { div { {turn} } }
            }
            if is_asked { {which_title(bench, one)} }
            {facts(one.facts(&sources.sections_of(one)))}
        }
        {footer(bench, decisions)}
    }
}

/// The titles that an entry could be, with a search for others.
fn which_title(bench: Bench, one: &Offer) -> Element {
    let desk = bench.desk.read();
    let catalogue = &desk.console.sources.catalogue;
    let identity = &catalogue.identity;
    let search = another(
        bench,
        ANOTHER,
        identity.words(),
        identity.is_searching(),
        |words| Message::Catalogue(Action::Words(words)),
        Message::Catalogue(Action::Search),
    );
    let titles = identity.found().unwrap_or_default().iter().map(|title| {
        let number = title.tmdb;
        let is_now = one.tmdb_id == i64::try_from(number).ok();
        let title = entry(title.name())
            .picture(title.poster.clone())
            .detail(title.made(), "dim")
            .selected(is_now)
            .on_press(Message::Catalogue(Action::Is(one.id, number)));
        rsx! { div { key: "{number}", {title.view(bench)} } }
    });
    let is_empty = identity.found().is_some_and(<[_]>::is_empty);
    rsx! {
        section { class: "which",
            h3 { "{WHICH}" }
            {search}
            if let Some(why) = identity.trouble() {
                p { class: "warn", "{why}." }
            } else if is_empty {
                p { b { "{NOTHING.0}" } }
                p { class: "dim", "{NOTHING.1}" }
            }
            {titles}
        }
    }
}
