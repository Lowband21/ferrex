//! What people changed on the server.

use super::Parts;
use crate::{
    bench::Bench,
    controls::{action, bar, choice, empty, facts, loading, sign},
    seam::{Seam, details as details_seam},
    table::{Table, column},
};
use dioxus::prelude::*;
use ferrex_api_types::api::types::server_changes::ServerChange;
use ferrex_console::{
    capital,
    changes::{Area, differences, facts as known, who},
    desk::{Message, Subject, Tab},
    people::PEOPLE,
};

const DETAILS: Seam = details_seam("changes.details");
const COLUMNS: [crate::table::Column; 4] = [
    column("What", "minmax(200px, 4fr)").or("minmax(0, 1fr)"),
    column("Who", "minmax(90px, 1fr)").or("clamp(48px, 15%, 110px)"),
    column("On", "minmax(100px, 1fr)").leaves(),
    column("When", "118px").right(),
];

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let record = &desk.console.changes;
    // Not everybody who reads the record may see who has an account.
    let who = desk.console.access.reads(PEOPLE).then(|| {
        let accounts = desk.console.people.iter().flat_map(|all| &all.accounts);
        let accounts =
            accounts.map(|one| (one.username.clone(), one.name.clone()));
        let everybody = (String::new(), "Everybody".to_owned());
        let people = std::iter::once(everybody).chain(accounts);
        let person = record.person().unwrap_or_default();
        choice("Who", people, person, false, move |name| {
            let name = Some(name).filter(|name| !name.is_empty());
            bench.act(Message::ChangesOf(name));
        })
    });
    let areas = Area::ALL.map(|area| area.title().to_owned());
    let areas = areas.map(|title| (title.clone(), title));
    let area = record.area().title();
    let what = choice("What", areas, area, false, move |title| {
        bench.act(Message::ChangesOn(Area::named(&title)));
    });
    let older = record.has_more().then(|| {
        let older = action("Show older ones").busy(record.is_waiting());
        older.on_press(Message::OlderChanges).view(bench)
    });
    let main = rsx! {
        div { class: "filters", {who} {what} }
        {list(bench)}
        if let Some(older) = older { div { class: "footer", {older} } }
    };
    let chosen = record
        .changes()
        .iter()
        .find(|one| desk.is_subject(&Subject::Change(one.id)));
    Parts::new(main).details(DETAILS, chosen.map(|one| explained(bench, one)))
}

fn list(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let record = &desk.console.changes;
    let count = record.changes().len();
    if count > 0 {
        let mut all = record.changes().iter();
        let chosen =
            all.position(|one| desk.is_subject(&Subject::Change(one.id)));
        return rsx! {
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
                        desk.console.changes.changes().get(row).map(|one| one.id)
                    };
                    if let Some(id) = id {
                        bench.act(Message::Look(Subject::Change(id)));
                    }
                },
            }
        };
    }
    if record.is_waiting() {
        return loading("Looking through the record");
    }
    if let Some(why) = record.trouble() {
        let again = action("Try again").on_press(Message::Tab(Tab::Changes));
        return rsx! {
            {empty("triangle-alert", "The record cannot be shown", &format!("{why}."))}
            div { class: "footer", {again.view(bench)} }
        };
    }
    let words = "What administrators change from now on appears here.";
    empty("history", "Nothing fits", words)
}

fn cells(bench: Bench, row: usize) -> Element {
    let desk = bench.desk.read();
    let Some(one) = desk.console.changes.changes().get(row) else {
        return rsx! {};
    };
    let device = one.device.as_deref().unwrap_or_default();
    let clock = desk.console.clock();
    let at = capital(&clock.say(&one.changed_at.to_rfc3339()));
    rsx! {
        span { "{one.summary}" }
        span { class: "soft", "{who(one)}" }
        span { class: "dim leaves", "{device}" }
        span { class: "dim right", "{at}" }
    }
}

fn explained(bench: Bench, one: &ServerChange) -> Element {
    let desk = bench.desk.read();
    let values = differences(one).into_iter().map(|value| {
        rsx! {
            section { key: "{value.name}", class: "why difference",
                h3 { "{value.name}" }
                if let Some(was) = &value.before {
                    p { class: "dim", {sign("minus")} span { "{was}" } }
                }
                if let Some(is) = &value.after {
                    p { {sign("plus")} span { "{is}" } }
                }
            }
        }
    });
    rsx! {
        {bar("Change", "", vec![])}
        div { class: "scroll",
            h2 { class: "summary", "{one.summary}" }
            {facts(known(one, desk.console.clock()))}
            if one.withheld {
                p { class: "help dim",
                    "The rest names a library that your account may not see."
                }
            }
            {values}
        }
    }
}
