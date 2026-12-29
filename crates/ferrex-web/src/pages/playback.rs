//! What films are converted with, how much of it is allowed, and how the
//! library plays on each device.

use super::{Parts, device, settings};
use crate::{
    bench::Bench,
    charts::parts,
    controls::{action, bar, entry, loading, statement},
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_api_types::api::types::playback::{
    ConverterStatus, PlaybackCoverage, PlaybackDevice,
};
use ferrex_console::{
    activity,
    clock::{count, many},
    desk::{Message, Subject},
};

const DEVICE: Seam = details_seam("playback.device");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let console = &desk.console;
    let converters = console.activity.as_ref().map(|now| {
        // Both would be slower than they are.
        let free = now.conversions == 0 && !now.testing;
        let busy = now.testing || console.is_busy("converters");
        let again = action("Test hardware").busy(busy).off(!free);
        let again = again.on_press(Message::TryConverters);
        let rows = now.converters.iter().map(|one| converter(bench, one));
        rsx! {
            {statement(
                &activity::converting(now),
                Some(&activity::room(now)),
                Some(again.view(bench)),
            )}
            {rows}
        }
    });
    let view = console.settings.view();
    let mut sections = view.iter().flat_map(|view| &view.sections);
    let limits = sections.find(|one| one.id == "conversion");
    let devices = console.devices.as_ref().map(|devices| {
        let rows = devices.iter().map(|one| known(bench, one));
        rsx! {
            {statement(
                "Devices",
                Some("Choose one to see how your library plays on it"),
                None,
            )}
            if devices.is_empty() {
                p { class: "aside-note",
                    "A device appears here once it has played something."
                }
            }
            {rows}
        }
    });
    let main = rsx! {
        div { class: "scroll",
            {converters}
            if let Some(section) = limits {
                {statement("Limits", Some(&section.help), None)}
                {settings::rows(bench, section)}
            }
            {devices}
        }
        {settings::changes(bench, limits.into_iter().flat_map(|section| &section.settings))}
    };
    let sections: Vec<_> = limits.into_iter().collect();
    if let Some(details) = settings::details(bench, &sections) {
        return Parts::new(main).details(settings::EXPLAINED, Some(details));
    }
    let mut devices = console.devices.iter().flatten();
    let chosen = devices
        .find(|one| desk.is_subject(&Subject::Device(one.id.to_string())));
    Parts::new(main).details(DEVICE, chosen.map(|one| covered(bench, one)))
}

fn converter(bench: Bench, one: &ConverterStatus) -> Element {
    if !one.works {
        let title = format!("{} cannot be used", one.name);
        let row = entry(title)
            .sign("triangle-alert")
            .detail(one.about.as_str(), "warn")
            .aside("How to set it up", "")
            .view(bench);
        return rsx! {
            a { class: "setup-link", href: activity::HELP, target: "_blank", rel: "noopener noreferrer", {row} }
        };
    }
    let films = match one.films {
        0 => String::new(),
        films => many(films.into(), "film", "films"),
    };
    entry(one.name.as_str())
        .sign("cpu")
        .detail(one.about.as_str(), "dim")
        .aside(one.state.as_str(), films)
        .view(bench)
}

fn known(bench: Bench, one: &PlaybackDevice) -> Element {
    let desk = bench.desk.read();
    let subject = Subject::Device(one.id.to_string());
    let seen = desk.console.clock().ago(&one.seen_at.to_rfc3339());
    entry(one.name.as_str())
        .sign(device(Some(&one.name), one.platform.as_deref()))
        .detail(format!("Seen {seen}"), "dim")
        .selected(desk.is_subject(&subject))
        .on_press(Message::Look(subject))
        .view(bench)
}

/// How the library plays on one device, and what is in the way.
fn covered(bench: Bench, one: &PlaybackDevice) -> Element {
    let desk = bench.desk.read();
    let id = one.id.to_string();
    let content = match &desk.console.coverage {
        Some((device, coverage)) if *device == id => shares(coverage),
        _ => loading("Going through the library"),
    };
    rsx! { {bar(&one.name, "", vec![])} div { class: "scroll", {content} } }
}

fn shares(known: &PlaybackCoverage) -> Element {
    let files = |count: u32| many(count.into(), "file", "files");
    let hindrances = activity::hindrances(known);
    let lost = known.unplayable_files.iter().take(12);
    let lost: Vec<_> = lost.collect();
    rsx! {
        {parts(&activity::ways(known))}
        if known.waiting > 0 {
            p { class: "help dim", "{files(known.waiting)} not looked at yet." }
        }
        if known.unreadable > 0 {
            p { class: "help warn", "{files(known.unreadable)} cannot be read." }
        }
        if !hindrances.is_empty() {
            section { class: "why",
                h3 { "Why files are not played as they are" }
                dl { class: "facts wide",
                    for (name, files) in hindrances.into_iter().take(12) {
                        dt { "{name}" }
                        dd { "{count(files.into())}" }
                    }
                }
            }
        }
        if !lost.is_empty() {
            section { class: "why",
                h3 { "Files that do not play there" }
                ul { class: "paths",
                    for file in lost { li { "{file.filename}" } }
                }
            }
        }
    }
}
