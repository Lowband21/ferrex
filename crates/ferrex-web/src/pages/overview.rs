//! Is all well, who is watching, and what needs someone.

use super::{Parts, device};
use crate::{
    bench::Bench,
    charts::{Lane, capacity, ribbon},
    controls::{
        action, attention, bar, empty, ink, loading, picture, progress, sign,
    },
    seam::{Line, Seam, share},
};
use dioxus::prelude::*;
use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    activity,
    clock::lasting,
    desk::{Message, Subject},
    first::{self, Step},
    health::{Need, Remedy},
    libraries::Library,
    page::{Page, Tile},
};

const TOP: Seam = share("overview.top", 43.0);
const MIDDLE: Seam = share("overview.middle", 31.0);
const WATCHING: Seam = share("overview.watching", 68.0);
const MACHINE: Seam = share("overview.machine", 38.0);
const CONVERSION: Seam = share("overview.conversion", 31.0);
const LIBRARIES: Seam = share("overview.libraries", 40.0);

/// A part of the wall, what draws it, and the seam to the one beside it.
type Part = (Tile, fn(Bench) -> Element, Option<Seam>);

/// The parts beside each other, and the seam to those below them.
const WALL: [(&[Part], Option<Seam>); 3] = [
    (
        &[
            (Tile::Watching, watching, Some(WATCHING)),
            (Tile::Needed, needed, None),
        ],
        Some(TOP),
    ),
    (
        &[
            (Tile::Machine, machine, Some(MACHINE)),
            (Tile::Conversion, converter, Some(CONVERSION)),
            (Tile::Storage, storage, None),
        ],
        Some(MIDDLE),
    ),
    (
        &[
            (Tile::Libraries, libraries, Some(LIBRARIES)),
            (Tile::Day, day, None),
        ],
        None,
    ),
];

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let shows = |part: &&Part| desk.console.access.shows(part.0);
    let thirds = WALL.iter().filter_map(|(parts, below)| {
        let parts: Vec<_> = parts.iter().filter(shows).collect();
        (!parts.is_empty()).then_some((parts, *below))
    });
    let thirds: Vec<_> = thirds.collect();
    let count = thirds.len();
    let panes = bench.panes.read();
    let length = |seam: Option<Seam>| seam.map(|seam| panes.length(seam));
    // The last one of each takes the room that is left.
    let thirds = thirds.into_iter().enumerate().map(|(at, (parts, below))| {
        let below = below.filter(|_| at + 1 < count);
        let count = parts.len();
        let parts = parts.into_iter().enumerate().map(|(at, part)| {
            let (tile, draw, beside) = *part;
            let beside = beside.filter(|_| at + 1 < count);
            rsx! {
                section {
                    key: "{at}",
                    class: "pane",
                    class: if tile == Tile::Needed { "needs" },
                    width: length(beside),
                    {draw(bench)}
                }
                if let Some(seam) = beside { Line { seam } }
            }
        });
        rsx! {
            div { key: "{at}", class: "third", height: length(below), {parts} }
            if let Some(seam) = below { Line { seam, down: true } }
        }
    });
    Parts::new(rsx! { div { class: "wall", {thirds} } })
}

/// Everyone who is watching, each on an image of what is playing.
fn watching(bench: Bench) -> Element {
    let desk = bench.desk.read();
    // Nobody can watch anything yet.
    if let Some(steps) = first::steps(&desk.console) {
        return beginning(bench, &steps);
    }
    let title = "Watching now";
    let Some(now) = &desk.console.activity else {
        return waiting(title);
    };
    let note = activity::going_out(now).unwrap_or_default();
    let tiles = now.watching.iter().enumerate();
    let tiles = tiles.map(|(at, one)| tile(bench, at, one));
    rsx! {
        {bar(title, &note, vec![])}
        if now.watching.is_empty() {
            {empty(
                "tv",
                "Nobody is watching",
                "Streams appear here as soon as someone presses play.",
            )}
        }
        div { class: "tiles", {tiles} }
    }
}

/// What leads to the first film. The next step stands out.
fn beginning(bench: Bench, steps: &[Step]) -> Element {
    let next = steps.iter().position(|step| !step.done);
    let lines = steps.iter().enumerate().map(|(at, step)| {
        let leads = next == Some(at);
        let remedy = step.remedy.clone().and_then(|remedy| {
            let button = action(remedy.word()?);
            let button = if leads { button.lead() } else { button };
            Some(button.on_press(Message::Remedy(remedy)).view(bench))
        });
        rsx! {
            li { key: "{step.title}", class: if leads { "next" },
                span { class: "nth",
                    if step.done { {sign("check")} } else { "{at + 1}" }
                }
                div { h3 { "{step.title}" } p { "{step.words}" } }
                {remedy}
            }
        }
    });
    rsx! {
        {bar(&first::title(steps), "", vec![])}
        ol { class: "scroll begin", {lines} }
    }
}

fn tile(bench: Bench, at: usize, one: &Watching) -> Element {
    let look = one.key.map(|key| Message::Look(Subject::Stream(key)));
    let sound = sign(device(one.device.as_deref(), one.platform.as_deref()));
    let rate = activity::rate(one).unwrap_or_default();
    let why = one.why.as_deref().unwrap_or("");
    rsx! {
        button {
            key: "{at}",
            class: "tile",
            r#type: "button",
            onclick: move |_| {
                if let Some(look) = look.clone() { bench.act(look); }
            },
            {picture(one.backdrop.map(activity::picture).as_deref())}
            span { class: "words",
                b { "{one.title}" }
                span { class: "who", {sound} "{activity::who(one)}" }
                span { class: "how",
                    span { class: if one.converted { "live" }, "{one.plays}" }
                    b { "{rate}" }
                }
                span { class: "dim reason", "{why}" }
            }
            if let Some(done) = activity::progress(one) { {progress(done)} }
        }
    }
}

/// What needs someone, or that all is well.
fn needed(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let Some(health) = &desk.console.health else {
        return waiting("The server");
    };
    if health.needs.is_empty() {
        let running = health.running(clock).unwrap_or_default();
        return rsx! {
            div { class: "calm",
                {sign("check")}
                h2 { "Everything is well" }
                p { class: "soft", "{running}" }
                p { class: "dim", "Version {health.version}" }
            }
        };
    }
    let needs = health.needs.iter().enumerate().map(|(at, need)| {
        let remedy = remedy(bench, at == 0, need);
        rsx! {
            div { key: "{need.key}",
                {attention(&need.title, &need.said(clock), remedy)}
            }
        }
    });
    rsx! {
        div { class: "warm",
            {bar(&health.title(), "", vec![])}
            div { class: "scroll", {needs} }
        }
    }
}

pub fn remedy(bench: Bench, first: bool, need: &Need) -> Option<Element> {
    let desk = bench.desk.read();
    let (remedy, word) = desk.remedy(need)?;
    let looks = remedy == Remedy::LookAgain;
    let busy = looks && desk.console.is_busy("look again");
    let button = action(word).busy(busy);
    let button = button.on_press(Message::Remedy(remedy));
    // The heaviest need comes first, and its remedy leads.
    Some(if first { button.lead() } else { button }.view(bench))
}

fn machine(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let samples = desk.console.machine.samples();
    let Some(first) = samples.first() else {
        return waiting("Machine");
    };
    let clock = *desk.console.clock();
    let longest = samples.iter().map(|one| one.samples.len()).max();
    let seconds = longest.unwrap_or(0) as i64 * first.every_ms / 1_000;
    let note = format!("Last {}", lasting(seconds.max(60).unsigned_abs()));
    rsx! {
        {bar("Machine", &note, vec![])}
        div { class: "lanes",
            for samples in samples {
                Lane { key: "{samples.lane.id}", samples, clock }
            }
        }
    }
}

fn converter(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let Some(now) = &desk.console.activity else {
        return waiting("Conversion");
    };
    let note = activity::converter(now).unwrap_or_default();
    let films = now.watching.iter().filter(|one| one.converted);
    let films: Vec<_> = films.collect();
    let free = now.room.saturating_sub(now.conversions).min(12);
    rsx! {
        {bar("Conversion", note, vec![])}
        div { class: "slots",
            for one in films {
                div { class: "film", b { "{one.user}" } span { "{one.plays}" } }
            }
            for _ in 0..free { div {} }
        }
        p { class: "room", "{activity::room(now)}" }
    }
}

/// How full the disks are, and with what.
fn storage(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let title = "Storage";
    let Some(all) = &desk.console.libraries else {
        return waiting(title);
    };
    let (whole, parts) = all.together();
    if whole.size == 0 {
        let words = "It appears as soon as a library has a folder.";
        return rsx! {
            {bar(title, "", vec![])}
            {empty("hard-drive", "No disk is known yet", words)}
        };
    }
    rsx! {
        {bar(title, &whole.room(), vec![])}
        div { class: "storage",
            {capacity(parts, whole.free)}
            if let Some(words) = all.crowded() {
                p { class: "crowded", {sign("triangle-alert")} "{words}" }
            }
        }
    }
}

/// Every library in one line each.
fn libraries(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let title = "Libraries";
    let Some(all) = &desk.console.libraries else {
        return waiting(title);
    };
    if all.all.is_empty() {
        let add = Remedy::OpenLibrary { id: String::new() };
        let add = action("Add a library").on_press(Message::Remedy(add));
        let words = desk.without_library("Add one with your films or series.");
        let nothing = "There is no library yet";
        let add = add.view(bench);
        return rsx! {
            {bar(title, "", vec![])}
            {crate::controls::nothing_yet("library", nothing, &words, add)}
        };
    }
    let idle = all.idle().next().is_some();
    let every = action("Scan all").quiet().off(!idle);
    let every = every.on_press(Message::ScanAll);
    let lines = all.all.iter().map(|one| line(bench, one));
    rsx! {
        {bar(title, "", vec![every.view(bench)])}
        div { class: "scroll", {lines} }
    }
}

fn line(bench: Bench, one: &Library) -> Element {
    let desk = bench.desk.read();
    let (status, mood) = one.brief(desk.console.clock());
    let id = one.id;
    let problems = match one.problems {
        0 => String::new(),
        1 => "1 problem".into(),
        some => format!("{some} problems"),
    };
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    rsx! {
        button {
            key: "{id}",
            class: "line",
            r#type: "button",
            onclick: move |_| bench.act(Message::Look(Subject::Library(id))),
            b { "{one.name}" }
            span { class: "soft", "{one.titles()}" }
            span { class: "how",
                span { class: ink(mood), "{status}" }
                span { class: "warn", "{problems}" }
            }
            if let Some(done) = share { {progress(done)} }
        }
    }
}

/// What the server did since yesterday.
fn day(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let title = "Last 24 hours";
    let Some(day) = &desk.console.day else {
        return waiting(title);
    };
    let jobs = action("Jobs").quiet();
    let jobs = jobs.on_press(Message::Open(Page::Jobs)).view(bench);
    let note = day.failures().unwrap_or_default();
    rsx! {
        {bar(title, &note, vec![jobs])}
        div { class: "scroll", {ribbon(day, desk.console.clock())} }
    }
}

/// A panel whose content is on its way.
fn waiting(title: &str) -> Element {
    rsx! { {bar(title, "", vec![])} {loading("Asking the server")} }
}
