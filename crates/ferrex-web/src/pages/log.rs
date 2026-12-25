//! What the server wrote down, the latest first.

use super::Parts;
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, choice, code, empty, footer, loading, segments,
    },
    seam::{Seam, details},
    table::{Column, Table, column},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Download, Message, Subject},
    log::{Level, Line, REPORT},
};

const LINE: Seam = details("log.line");
const LEVELS: [(Level, &str); 4] = [
    (Level::Trace, "All"),
    (Level::Info, "Normal"),
    (Level::Warn, "Warnings"),
    (Level::Error, "Errors"),
];

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let log = &desk.console.log;
    let follows = log.is_followed();
    let note = match (follows, log.is_waiting()) {
        (_, true) => "Looking",
        (true, _) => "Live",
        (false, _) => "Paused",
    };
    let (word, name) = if follows {
        ("Pause", "pause")
    } else {
        ("Go on", "play")
    };
    let follow = action(word).quiet().sign(name);
    let follow = follow.on_press(Message::Follow(!follows)).view(bench);
    let report = action("Report").quiet().sign("download");
    let report = report.on_press(Message::Save(Download {
        path: REPORT.into(),
        name: "ferrex-report.txt".into(),
    }));
    let list = if !log.lines().is_empty() {
        lines(bench)
    } else if log.is_waiting() {
        loading("Looking through the log")
    } else {
        let words =
            "Choose less important lines, or search for something else.";
        empty("text", "No line fits", words)
    };
    let older = log.has_more().then(|| {
        let older = action("Show older lines").busy(log.is_waiting());
        footer(bench, [older.on_press(Message::LogBack)])
    });
    let main = rsx! {
        {bar("Log", note, vec![follow, report.view(bench)])}
        {filters(bench)}
        {list}
        {older}
    };
    let mut lines = log.lines().iter();
    let chosen = lines.find(|line| desk.is_subject(&Subject::Line(line.id)));
    Parts::new(main).details(LINE, chosen.map(|line| whole(bench, line)))
}

/// The same lines below any other page.
pub fn strip(bench: Bench) -> Element {
    if bench.desk.read().console.log.lines().is_empty() {
        return loading("Nothing was written yet");
    }
    lines(bench)
}

fn filters(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let question = desk.console.log.question();
    // Details and steps are one choice.
    let level = match question.level {
        Level::Debug => Level::Trace,
        level => level,
    };
    let levels = LEVELS.map(|(level, name)| (level, name.to_owned()));
    let levels = segments(levels, &level, false, move |level| {
        bench.act(Message::LogLevel(level));
    });
    let parts = desk.console.log.parts().iter();
    let parts = std::iter::once((String::new(), "Everything".to_owned()))
        .chain(parts.map(|part| (part.clone(), part.clone())));
    let part = question.part.as_deref().unwrap_or_default();
    let parts = choice("Part of the server", parts, part, false, move |part| {
        let part = Some(part).filter(|part| !part.is_empty());
        bench.act(Message::LogPart(part));
    });
    let find = Field {
        id: "find-line".into(),
        name: "Words in a line".into(),
        text: desk.find.clone(),
        placeholder: "Words in a line".into(),
        sign: Some("search"),
        ..Field::default()
    };
    let find =
        find.view(move |text| bench.act(Message::LogFind(text)), None, None);
    rsx! { div { class: "filters", {levels} {parts} {find} } }
}

fn ink(level: Level) -> &'static str {
    match level {
        Level::Error => "bad",
        Level::Warn => "warn",
        Level::Info => "soft",
        Level::Debug | Level::Trace => "dim",
    }
}

const COLUMNS: [Column; 4] = [
    column("Time", "74px"),
    column("", "70px").leaves(),
    column("Part", "110px").leaves(),
    column("What happened", "minmax(200px, 1fr)"),
];

fn lines(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let lines = desk.console.log.lines();
    let count = lines.len();
    let mut all = lines.iter().rev();
    let chosen = all.position(|line| desk.is_subject(&Subject::Line(line.id)));
    rsx! {
        Table {
            columns: COLUMNS.to_vec(),
            count,
            height: 30.0,
            chosen,
            cells: move |row| cells(bench, row),
            onchoose: move |row| {
                let id = nth(bench, row, |line| line.id);
                if let Some(id) = id {
                    bench.act(Message::Look(Subject::Line(id)));
                }
            },
        }
    }
}

/// The line in a row. The latest one is on top.
fn nth<T>(bench: Bench, row: usize, take: fn(&Line) -> T) -> Option<T> {
    let desk = bench.desk.read();
    desk.console.log.lines().iter().rev().nth(row).map(take)
}

fn cells(bench: Bench, row: usize) -> Element {
    let Some(line) = nth(bench, row, Line::clone) else {
        return rsx! {};
    };
    let time = bench.desk.read().console.clock().exact(&line.at);
    let words = if line.level >= Level::Warn {
        ""
    } else {
        "soft"
    };
    rsx! {
        span { class: "dim", "{time}" }
        span { class: "{ink(line.level)} leaves", "{line.level.title()}" }
        span { class: "dim leaves", "{line.part}" }
        span { class: "{words}", "{line.text}" }
    }
}

/// All of a line, since the list has only room for its beginning.
fn whole(bench: Bench, line: &Line) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let (at, ago) = (clock.exact(&line.at), clock.ago(&line.at));
    rsx! {
        {bar(line.level.title(), &line.part, vec![])}
        div { class: "scroll",
            p { class: "dim when", "{at} ({ago})" }
            p { class: "lead-words", "{line.text}" }
            dl { class: "facts",
                for (name, value) in &line.about {
                    dt { "{name}" }
                    dd { "{value}" }
                }
            }
            {code(bench, "The whole line", line.plain())}
        }
    }
}
