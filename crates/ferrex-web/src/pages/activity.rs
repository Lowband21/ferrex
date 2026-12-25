//! Who is watching what, how it reaches them and why, with a way to end it.
//! And what was watched before.

use super::Parts;
use crate::{
    bench::Bench,
    charts::{days, ranked, week},
    controls::{
        Field, action, choice, empty, entry, facts, footer, loading, picture,
        segments, statement,
    },
    seam::{Seam, details as details_seam},
    table::{Column, Table, column},
};
use dioxus::prelude::*;
use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    activity, capital,
    desk::{Message, Subject, Tab},
    question::Question,
    viewing::length,
};

const DETAILS: Seam = details_seam("activity.details");
pub fn view(bench: Bench) -> Parts {
    match bench.desk.read().tab {
        Tab::History => Parts::new(history(bench)),
        Tab::Statistics => Parts::new(statistics(bench)),
        _ => now(bench),
    }
}

fn now(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(now) = &desk.console.activity else {
        return Parts::waiting();
    };
    let note = activity::going_out(now);
    let rows = now.watching.iter().map(|one| stream(bench, one));
    let main = rsx! {
        {statement(&activity::summary(now), note.as_deref(), None)}
        if now.watching.is_empty() {
            {empty(
                "tv",
                "Streams appear here",
                "You see who watches what, how it is sent to them and why, \
                 and can end it.",
            )}
        }
        div { class: "scroll", {rows} }
    };
    let chosen = now.watching.iter().find(|one| {
        one.key
            .is_some_and(|key| desk.is_subject(&Subject::Stream(key)))
    });
    Parts::new(main).details(DETAILS, chosen.map(|one| explained(bench, one)))
}

fn stream(bench: Bench, one: &Watching) -> Element {
    let ink = if one.converted { "live" } else { "dim" };
    let row = entry(one.title.as_str())
        .picture(one.backdrop.map(activity::picture))
        .detail(format!("{} · {}", activity::who(one), one.plays), ink)
        .aside(
            activity::rate(one).unwrap_or_default(),
            activity::place(one).unwrap_or_default(),
        )
        .progress(activity::progress(one));
    let Some(key) = one.key else {
        return row.view(bench);
    };
    let subject = Subject::Stream(key);
    row.selected(bench.desk.read().is_subject(&subject))
        .on_press(Message::Look(subject))
        .view(bench)
}

fn explained(bench: Bench, one: &Watching) -> Element {
    let stop = one.key.map(|key| {
        let question = Question::Stop {
            key,
            person: one.user.clone(),
            title: one.title.clone(),
        };
        let busy = bench.desk.read().console.is_busy(&question.about());
        let stop = action("Stop").danger().sign("square").busy(busy);
        footer(bench, [stop.on_press(Message::Ask(question))])
    });
    rsx! {
        div { class: "scroll",
            div { class: "still",
                {picture(one.backdrop.map(activity::picture).as_deref())}
                h2 { "{one.title}" }
                p { "{activity::who(one)}" }
            }
            {facts(activity::facts(one))}
            if let Some(why) = &one.why {
                section { class: "why",
                    h3 { "Why it is not the original" }
                    p { "{why}." }
                }
            }
        }
        {stop}
    }
}

const HISTORY: [Column; 6] = [
    column("Watched", "minmax(120px, 3fr)").or("minmax(0, 2fr)"),
    column("Who", "minmax(60px, 1fr)").or("minmax(0, 1fr)"),
    column("On", "minmax(80px, 1fr)").leaves(),
    column("Sent as", "118px").leaves(),
    column("For", "76px").right().leaves(),
    column("When", "116px").right(),
];

fn history(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let viewing = &desk.console.viewing;
    let people = viewing.statistics().into_iter().flat_map(|all| &all.people);
    let people = std::iter::once((String::new(), "Everybody".to_owned()))
        .chain(people.map(|one| (one.name.clone(), one.name.clone())));
    let person = viewing.person().unwrap_or_default();
    let who = choice("Who", people, person, false, move |name| {
        let name = Some(name).filter(|name| !name.is_empty());
        bench.act(Message::Person(name));
    });
    let find = Field {
        id: "find-title".into(),
        name: "Film or series".into(),
        text: viewing.title().into(),
        placeholder: "Film or series".into(),
        sign: Some("search"),
        ..Field::default()
    };
    let find =
        find.view(move |text| bench.act(Message::Title(text)), None, None);
    let count = viewing.viewings().len();
    let list = if count > 0 {
        rsx! {
            Table {
                columns: HISTORY.to_vec(),
                count,
                height: 36.0,
                cells: move |row| cells(bench, row),
            }
        }
    } else if viewing.is_waiting() {
        loading("Looking through the history")
    } else if let Some(why) = viewing.trouble() {
        lost(bench, "The history cannot be shown", why, Tab::History)
    } else if viewing.person().is_some() || !viewing.title().is_empty() {
        let words = "Try another person, or fewer letters.";
        empty("search", "Nothing fits", words)
    } else {
        let words = "What is watched from now on appears here.";
        empty("history", "Nothing is written down yet", words)
    };
    let older = viewing.has_more().then(|| {
        let older = action("Show older ones").busy(viewing.is_waiting());
        footer(bench, [older.on_press(Message::OlderViewings)])
    });
    rsx! { div { class: "filters", {who} {find} } {list} {older} }
}

fn cells(bench: Bench, row: usize) -> Element {
    let desk = bench.desk.read();
    let Some(one) = desk.console.viewing.viewings().get(row) else {
        return rsx! {};
    };
    let device = one.device.as_deref().unwrap_or("Unknown device");
    let at = capital(&desk.console.clock().say(&one.started_at));
    rsx! {
        span { "{one.name()}" }
        span { class: "soft", "{one.person}" }
        span { class: "dim leaves", "{device}" }
        span {
            class: if one.converted { "live leaves" } else { "dim leaves" },
            "{one.plays}"
        }
        span { class: "soft right leaves", "{length(one.seconds)}" }
        span { class: "dim right", "{at}" }
    }
}

/// Something could not be read, with a way to ask once more.
fn lost(bench: Bench, title: &str, why: &str, tab: Tab) -> Element {
    let again = action("Try again").on_press(Message::Tab(tab));
    rsx! {
        div { class: "empty",
            {crate::controls::sign("triangle-alert")}
            h3 { "{title}" }
            p { "{why}." }
            {again.view(bench)}
        }
    }
}

const SPANS: [(u32, &str); 4] =
    [(7, "Week"), (30, "Month"), (90, "3 months"), (365, "Year")];

fn statistics(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let viewing = &desk.console.viewing;
    let Some(all) = viewing.statistics() else {
        let title = "The statistics cannot be shown";
        return match viewing.trouble() {
            Some(why) => lost(bench, title, why, Tab::Statistics),
            None => loading("Adding it up"),
        };
    };
    let spans = SPANS.map(|(days, name)| (days, name.to_owned()));
    let spans = segments(spans, &viewing.days(), false, move |days| {
        bench.act(Message::Days(days));
    });
    let note = all.converted().filter(|share| *share >= 0.005);
    let note = note
        .map(|share| format!("{:.0}% with a converted picture", 100.0 * share));
    rsx! {
        div { class: "scroll",
            {statement(&all.summary(), note.as_deref(), Some(spans))}
            div { class: "charts",
                h2 { "Every day" }
                {days(&all.bars(desk.console.clock()))}
                h2 { "Hours of the week" }
                {week(all)}
                div { class: "ranks",
                    {ranked("People", &all.people)}
                    {ranked("Titles", &all.titles)}
                    {ranked("Devices", &all.devices)}
                    {ranked("How it was sent", &all.reasons)}
                }
            }
        }
    }
}
