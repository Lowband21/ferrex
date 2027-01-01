//! Measurements and counts as drawings. Each of them tells its numbers in
//! words as well, to whoever points at it and to a screen reader.

use dioxus::prelude::*;
use ferrex_console::{
    clock::Clock,
    day::{Day, Kind, Went, times},
    libraries::{self, size},
    machine::Samples,
    viewing::{Bar, Counted, Statistics, length},
};
use std::fmt::Write as _;

/// A row of the machine's panel: a name, its line over time, and its value.
#[component]
pub fn Lane(samples: Samples, clock: Clock) -> Element {
    // Where the pointer is, from 0 to 1.
    let mut at = use_signal(|| None::<f64>);
    let count = samples.samples.len();
    let last = count.saturating_sub(1).max(1) as f32;
    let mut line = String::new();
    for (at, value) in samples.samples.iter().enumerate() {
        let x = 1_000.0 * at as f32 / last;
        let _ = write!(line, "{x:.1},{:.1} ", 98.0 - 94.0 * value);
    }
    let below = format!("0,100 {line}1000,100");
    let now = samples.lane.say(samples.now);
    let read = at().map(|at| {
        let index = (at * f64::from(last)).round() as usize;
        (100.0 * at, samples.say(index, &clock))
    });
    let name = &samples.lane.title;
    rsx! {
        div { class: "lane",
            span { class: "name", "{name}" }
            div {
                class: "trace",
                role: "img",
                "aria-label": "{name}: {now}",
                onpointermove: move |event| {
                    at.set(crate::web::share(&event, ".trace"));
                },
                onpointerleave: move |_| at.set(None),
                svg {
                    view_box: "0 0 1000 100",
                    preserve_aspect_ratio: "none",
                    polygon { points: "{below}" }
                    polyline { points: "{line}" }
                }
                if let Some((place, words)) = read {
                    i { class: "at", left: "{place:.2}%" }
                    span {
                        class: if place > 50.0 { "read left" } else { "read" },
                        left: "{place:.2}%",
                        "{words}"
                    }
                }
            }
            b { "{now}" }
        }
    }
}

/// A share of something, from 0 to 1.
pub fn meter(share: f32) -> Element {
    let share = 100.0 * share.clamp(0.0, 1.0);
    rsx! { span { class: "meter", i { width: "{share:.1}%" } } }
}

/// Several shares of something beside each other, each from 0 to 1 and with
/// its look. Even a small one is to be seen.
pub fn shares(all: &[(f64, &'static str)]) -> Element {
    let some = all.iter().filter(|(share, _)| *share > 0.0);
    rsx! {
        span { class: "meter",
            for (share, look) in some {
                i {
                    key: "{look}",
                    class: "{look}",
                    width: "{(100.0 * share).clamp(0.6, 100.0):.2}%",
                }
            }
        }
    }
}

/// Parts of a whole beside each other, and what they are.
pub fn parts(parts: &[(&'static str, u32)]) -> Element {
    let all: u32 = parts.iter().map(|(_, count)| count).sum();
    let shown = parts.iter().enumerate();
    let shown: Vec<_> = shown
        .map(|(shade, (name, count))| {
            let share = 100.0 * f64::from(*count) / f64::from(all.max(1));
            let count = ferrex_console::clock::count((*count).into());
            (shade, *name, count, share)
        })
        .collect();
    rsx! {
        div { class: "parts",
            for (shade, name, count, share) in shown.clone() {
                i {
                    class: "shade-{shade}",
                    width: "{share:.2}%",
                    title: "{name}: {count}",
                }
            }
        }
        ul { class: "legend",
            for (shade, name, count, share) in shown {
                li {
                    i { class: "shade-{shade}" }
                    span { "{name}" }
                    b { "{count}" }
                    span { class: "dim", "{share:.0}%" }
                }
            }
        }
    }
}

/// What a disk is filled with, and how much more fits.
pub fn capacity(parts: Vec<libraries::Part>, free: u64) -> Element {
    let all: u64 = parts.iter().map(|part| part.bytes).sum::<u64>() + free;
    let share = |bytes: u64| 100.0 * bytes as f64 / all.max(1) as f64;
    let used = parts.into_iter().enumerate().map(|(at, part)| {
        // Everything after the fifth is a small rest in any case.
        let shade = format!("room-{}", at.min(4));
        let words = part.say();
        let name = part.name.unwrap_or_else(|| "Other files".into());
        (shade, name, size(part.bytes), share(part.bytes), words)
    });
    let left = format!("Free, {}", size(free));
    let left = (
        "room-free".into(),
        "Free".into(),
        size(free),
        share(free),
        left,
    );
    let shown: Vec<_> = used.chain([left]).collect();
    rsx! {
        div { class: "capacity",
            for (shade, name, _, share, words) in shown.clone() {
                i {
                    key: "{name}",
                    class: "{shade}",
                    width: "{share:.2}%",
                    "data-words": "{words}",
                }
            }
        }
        ul { class: "legend",
            for (shade, name, amount, ..) in shown {
                li { key: "{name}",
                    i { class: "{shade}" }
                    span { "{name}" }
                    span { class: "dim", "{amount}" }
                }
            }
        }
    }
}

/// What the server did in the last 24 hours, one line for each kind of work.
pub fn ribbon(day: &Day, clock: &Clock) -> Element {
    let lines = Kind::ALL.map(|kind| {
        let marks = day.marks(kind, clock).into_iter().enumerate();
        let marks = marks.map(|(at, mark)| {
            let look = match mark.went {
                Went::Well => "",
                Went::Failed => "failed",
                Went::GoesOn => "now",
            };
            let from = 100.0 * mark.start;
            let long = 100.0 * mark.length;
            // Words near the right end would leave the picture.
            let side = if mark.start > 0.6 { "late" } else { "early" };
            rsx! {
                i {
                    key: "{at}",
                    class: "{look} {side}",
                    left: "min({from:.2}%, 100% - 3px)",
                    width: "max({long:.2}%, 3px)",
                    "data-words": "{mark.words}",
                }
            }
        });
        rsx! {
            div { key: "{kind.title()}", class: "ribbon",
                span { "{kind.title()}" }
                div { {marks} }
            }
        }
    });
    let times = times(clock);
    rsx! {
        div { class: "ribbons",
            {lines.into_iter()}
            div { class: "axis",
                for time in times { span { key: "{time}", "{time}" } }
            }
        }
    }
}

/// Values beside each other, each with its words and what is drawn for it. All
/// of them are one stop for Tab, and the arrow keys lead from one to the next.
#[component]
fn Values(values: Vec<(String, Element)>) -> Element {
    // The one that Tab leads to.
    let mut at = use_signal(|| 0_usize);
    let last = values.len().saturating_sub(1);
    let here = at().min(last);
    rsx! {
        div {
            class: "values",
            onkeydown: move |event| {
                let to = match event.key() {
                    Key::ArrowLeft => here.saturating_sub(1),
                    Key::ArrowRight => (here + 1).min(last),
                    Key::Home => 0,
                    Key::End => last,
                    _ => return,
                };
                event.prevent_default();
                at.set(to);
                crate::web::lead_to(&event, ".values", to);
            },
            for (one, (words, drawn)) in values.into_iter().enumerate() {
                i {
                    key: "{one}",
                    role: "img",
                    tabindex: if one == here { "0" } else { "-1" },
                    "aria-label": "{words}",
                    "data-words": "{words}",
                    // Whoever presses one goes on from there.
                    onfocus: move |_| at.set(one),
                    ..vec![beside(one, last)],
                    {drawn}
                }
            }
        }
    }
}

/// How far to the left of a value its words begin. Those of the first one go
/// to the right and those of the last one to the left, so that none of them
/// leave the drawing.
fn beside(one: usize, last: usize) -> Attribute {
    let share = 100.0 * one as f64 / last.max(1) as f64;
    Attribute::new("--beside", format!("{share:.1}%"), Some("style"), false)
}

/// One bar for each day, the converted part on top of the rest.
pub fn days(bars: &[Bar]) -> Element {
    let first = bars.first().map_or("", |bar| bar.day.as_str());
    let last = bars.last().map_or("", |bar| bar.day.as_str());
    let values = bars.iter().map(|bar| {
        let drawn = rsx! {
            if bar.converted > 0.004 {
                i { class: "full", height: "{100.0 * bar.converted:.1}%" }
            }
            if bar.original > 0.004 {
                i { class: "strong", height: "{100.0 * bar.original:.1}%" }
            }
        };
        (bar.words.clone(), drawn)
    });
    let values: Vec<_> = values.collect();
    rsx! {
        figure { class: "days",
            Values { values }
            div { class: "axis", span { "{first}" } span { "{last}" } }
            ul { class: "legend",
                li { i { class: "strong" } span { "Picture as it is" } }
                li { i { class: "full" } span { "Picture converted" } }
            }
        }
    }
}

/// One bar for each day up to today. `days` are the first one and the one in
/// the middle.
pub fn often(bars: Vec<(String, f64)>, days: &[String; 2]) -> Element {
    let values = bars.into_iter().map(|(words, share)| {
        let drawn = rsx! {
            if share > 0.0 { i { class: "full", height: "{100.0 * share:.1}%" } }
        };
        (words, drawn)
    });
    let values: Vec<_> = values.collect();
    let [first, middle] = days;
    rsx! {
        figure { class: "days",
            Values { values }
            div { class: "axis",
                span { "{first}" }
                span { "{middle}" }
                span { "Today" }
            }
        }
    }
}

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// When people watch: a square for each hour, brighter the more it was.
pub fn week(all: &Statistics) -> Element {
    let seconds = |day: usize, hour: usize| {
        let mut hours = all.by_hour.iter();
        let found = hours.find(|one| {
            usize::from(one.weekday) == day + 1 && usize::from(one.hour) == hour
        });
        found.map_or("nothing".to_owned(), |one| length(one.seconds))
    };
    let rows = all.week().into_iter().enumerate().map(|(day, hours)| {
        let name = WEEKDAYS[day];
        let values = hours.into_iter().enumerate().map(|(hour, share)| {
            // Even a little is told apart from nothing.
            let light = if share > 0.0 {
                0.12 + 0.88 * share
            } else {
                0.0
            };
            let words = format!("{name}, {hour:02}:00: {}", seconds(day, hour));
            (words, rsx! { u { opacity: "{light:.2}" } })
        });
        let values: Vec<_> = values.collect();
        rsx! {
            div { key: "{name}", class: "day",
                span { "{name}" }
                Values { values }
            }
        }
    });
    rsx! {
        figure { class: "week",
            {rows}
            div { class: "axis",
                span { "00:00" } span { "06:00" }
                span { "12:00" } span { "18:00" }
            }
        }
    }
}

/// The longest first, each with a bar beside its amount.
pub fn ranked(title: &str, all: &[Counted]) -> Element {
    let most = all.first().map_or(1.0, |one| one.seconds.max(1.0));
    rsx! {
        section { class: "ranked",
            h2 { "{title}" }
            if all.is_empty() { p { class: "dim", "Nothing yet" } }
            for one in all.iter().take(8) {
                div { key: "{one.name}",
                    span { "{one.name}" }
                    b { "{length(one.seconds)}" }
                    {meter((one.seconds / most) as f32)}
                }
            }
        }
    }
}
