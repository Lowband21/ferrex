//! Libraries: what they hold, where their files are, and their scans.

use super::Parts;
use crate::{
    bench::Bench,
    charts::{capacity, meter},
    controls::{
        Field, action, bar, entry, facts, footer, ink, nothing_yet, progress,
        segments, sign, statement, switch,
    },
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    capital,
    desk::{Message, Subject},
    libraries::{
        Draft, Edit, Ended, Folder, How, Kind, Libraries, Library, Order,
        Place, size,
    },
    question::Question,
};

const DETAILS: Seam = details_seam("libraries.details");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(all) = &desk.console.libraries else {
        return Parts::waiting();
    };
    let add = action("Add a library").sign("plus");
    let add = add.on_press(Message::WriteLibrary(None));
    let main = if all.all.is_empty() {
        let words = "Choose a library type and its folders. Ferrex only reads \
                     the files and never changes them.";
        let words = desk.without_library(words);
        let add = add.lead().view(bench);
        nothing_yet("library", "There is no library yet", &words, add)
    } else {
        let idle = all.idle().next().is_some();
        let every = action("Scan all").off(!idle);
        let every = every.on_press(Message::ScanAll);
        let trail = rsx! {
            div { class: "group", {every.view(bench)} {add.view(bench)} }
        };
        let shelves = all.all.iter().map(|one| shelf(bench, one));
        let disks = (0..all.disks.len()).map(|at| disk(all, at));
        rsx! {
            div { class: "scroll",
                {statement(&all.summary(), None, Some(trail))}
                {shelves}
                // Titles that only come from sources are on no disk here.
                if !all.disks.is_empty() {
                    {bar("Where they are", "", vec![])}
                }
                {disks}
            }
        }
    };
    let chosen = all
        .all
        .iter()
        .find(|one| desk.is_subject(&Subject::Library(one.id)));
    let details = match &desk.library {
        Some(draft) => Some(form(bench, draft, all)),
        None => chosen.map(|one| explained(bench, all, one)),
    };
    Parts::new(main).details(DETAILS, details)
}

fn sign_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "film",
        Kind::Series | Kind::Anime => "tv",
        Kind::Music => "library",
    }
}

/// One library in the list. The row itself is no button, since there are
/// buttons in it. Its name is one.
fn shelf(bench: Bench, one: &Library) -> Element {
    let desk = bench.desk.read();
    let id = one.id;
    let subject = Subject::Library(id);
    let selected = desk.is_subject(&subject);
    let (status, mood) = one.status(desk.console.clock());
    let place = one.looks_at().unwrap_or_default();
    let problems = one.problems().filter(|_| one.scan.is_none());
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    let look = move |_| bench.act(Message::Look(Subject::Library(id)));
    rsx! {
        div {
            key: "{id}",
            class: "shelf",
            class: if selected { "selected" },
            onclick: look,
            {sign(sign_of(one.kind))}
            div { class: "words",
                button {
                    r#type: "button",
                    "aria-pressed": "{selected}",
                    onclick: move |event| { event.stop_propagation(); look(event) },
                    "{one.name}"
                }
                span { class: "soft", "{one.holds()}" }
                span { class: "status",
                    if let Some(problems) = problems {
                        span { class: "warn", title: "{problems}", {sign("triangle-alert")} "{one.problems}" }
                    }
                    span { class: ink(mood), "{status}" }
                    if !place.is_empty() { span { class: "dim", "{place}" } }
                }
            }
            {orders(bench, one, true)}
            if let Some(done) = share { {progress(done)} }
        }
    }
}

/// The buttons for the scan of a library, small ones in the list.
fn orders(bench: Bench, one: &Library, small: bool) -> Element {
    let desk = bench.desk.read();
    let busy = desk.console.is_busy(&format!("scan {}", one.id));
    let id = one.id;
    let orders = one.orders().iter().map(|order| {
        let name = match order {
            Order::Start => "refresh-cw",
            Order::Pause => "pause",
            Order::Resume => "play",
            Order::Stop => "square",
        };
        let button = action(order.word()).busy(busy);
        let button = button.on_press(Message::Scan(id, *order));
        if small {
            button.only_sign(name)
        } else {
            button.sign(name)
        }
        .view(bench)
    });
    rsx! { div { class: "group", {orders} } }
}

/// What is on a disk and how much more fits.
fn disk(all: &Libraries, at: usize) -> Element {
    let one = &all.disks[at];
    rsx! {
        div { key: "{one.place}", class: "disk",
            div { class: "head",
                {sign("hard-drive")}
                b { "{one.place}" }
                span { class: if one.is_full() { "warn" } else { "dim" },
                    "{one.room()}"
                }
            }
            {capacity(all.parts(at), one.free)}
        }
    }
}

fn explained(bench: Bench, all: &Libraries, one: &Library) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let (status, mood) = one.status(clock);
    let place = one.looks_at().unwrap_or_default();
    let share = one.scan.as_ref().and_then(|scan| scan.share());
    let progress = all.progress(one.id).map(|report| {
        let matching = report.matching();
        let artwork = report.artwork();
        let scanned = report.completed.as_ref().map(|at| clock.say(at));
        let cause = report.next(clock);
        let review = desk
            .album_matches(one.id)
            .filter(|_| {
                report.enabled
                    && desk.may(&Message::ReviewLibrary(Some(one.id)))
            })
            .map(|open| {
                action("Review album matches").on_press(open).view(bench)
            });
        rsx! {
            section {class:"why",
                h3 {"Music matching"}
                p {"{matching}"}
                p {"{artwork}"}
                if let Some(at)=scanned{p {class:"dim","Scan completed {at}"}}
                if let Some(words)=cause {p {class:"warn","{words}"}}
                {review}
            }
        }
    });
    let folders = one.folders.iter().map(|folder| place_of(all, folder));
    let scans = one.ended.iter().enumerate().map(|(at, scan)| {
        let bad = scan.how == How::Failed || scan.problems > 0;
        let row = entry(scan.title(clock))
            .sign(sign_for(scan))
            .detail(scan.detail(), if bad { "warn" } else { "dim" })
            .aside(capital(&clock.say(&scan.at)), "")
            .view(bench);
        rsx! { div { key: "{at}", {row} } }
    });
    let (id, name) = (one.id, one.name.clone());
    let remove = Question::RemoveLibrary {
        id,
        name: name.clone(),
    };
    let again = Question::ResetLibrary { id, name };
    let busy = |about: String| desk.console.is_busy(&about);
    let remove = action("Delete")
        .danger()
        .busy(busy(remove.about()))
        .on_press(Message::Ask(remove));
    let again = action("Start over")
        .busy(busy(again.about()))
        .on_press(Message::Ask(again));
    // Without a folder, no scan finds anything again.
    let again = (!one.folders.is_empty()).then_some(again);
    let change = action("Change").on_press(Message::WriteLibrary(Some(id)));
    let actions = std::iter::once(remove).chain(again).chain([change]);
    rsx! {
        {bar(&one.name, "", vec![])}
        div { class: "scroll",
            div { class: "doing",
                p { class: ink(mood), "{status}" }
                if !place.is_empty() { p { class: "dim", "{place}" } }
                if let Some(share) = share { {meter(share)} }
                {orders(bench, one, false)}
            }
            {facts(one.facts())}
            {progress}
            if !one.recordings {
                section { class: "why devices",
                    h3 { "Folders" }
                    {folders}
                    if let Some(words) = one.without_folders() {
                        p { "{words}" }
                    }
                }
            }
            if !one.ended.is_empty() {
                section { class: "why", h3 { "Last scans" } }
                {scans}
            }
        }
        if !one.recordings { {footer(bench, actions)} }
    }
}

fn sign_for(scan: &Ended) -> &'static str {
    match scan.how {
        How::Done => "check",
        How::Stopped => "square",
        How::Failed => "triangle-alert",
    }
}

fn place_of(all: &Libraries, folder: &Folder) -> Element {
    let (detail, look) = match (&folder.wrong, all.disk_of(folder)) {
        (Some(wrong), _) => (capital(wrong), "warn"),
        (None, Some(disk)) if disk.is_full() => (disk.room(), "warn"),
        (None, Some(disk)) => (disk.room(), "dim"),
        (None, None) => (String::new(), "dim"),
    };
    rsx! {
        div { key: "{folder.path}", class: "device",
            {sign("folder")}
            div { b { "{folder.path}" } p { class: "{look}", "{detail}" } }
            span { class: "soft amount", "{size(folder.bytes)}" }
        }
    }
}

/// A new library, or one that somebody changes.
fn form(bench: Bench, draft: &Draft, all: &Libraries) -> Element {
    let edit = move |edit| bench.act(Message::EditLibrary(edit));
    let save = || -> Option<Box<dyn Fn()>> {
        Some(Box::new(move || bench.act(Message::SaveLibrary)))
    };
    let new = draft.id.is_none();
    // What is in a library is decided once.
    let kinds = all.choices().map(|kind| (kind, kind.title().to_owned()));
    let kinds = segments(kinds, &draft.kind, false, move |kind| {
        edit(Edit::Kind(kind))
    });
    let name = Field {
        id: "library-name".into(),
        name: "Name".into(),
        text: draft.name.clone(),
        ..Field::default()
    };
    let name = name.view(move |text| edit(Edit::Name(text)), save(), None);
    let folders = draft.folders.iter().map(|path| {
        let leave = action(format!("Leave {path} out")).quiet().only_sign("x");
        let leave =
            leave.on_press(Message::EditLibrary(Edit::Leave(path.clone())));
        rsx! {
            div { key: "{path}", class: "device",
                {sign("folder")}
                div { b { "{path}" } }
                {leave.view(bench)}
            }
        }
    });
    let look = action("Add a folder").sign("folder-plus");
    let look = look.on_press(Message::LookInto(None));
    let every = Field {
        id: "library-every".into(),
        name: "Minutes between scans".into(),
        text: draft.every_minutes.clone(),
        unit: "minutes".into(),
        numeric: true,
        ..Field::default()
    };
    let every = every.view(move |text| edit(Edit::Every(text)), save(), None);
    let progress = draft
        .id
        .and_then(|id| all.progress(id))
        .filter(|report| {
            Some(report.enabled) == draft.music_lookup && report.enabled
        })
        .map(|report| format!("{} · {}", report.matching(), report.artwork()));
    let lookups = draft.lookup_controls().into_iter().map(move |setting| {
        turned(setting.name, setting.help, setting.on, move |on| {
            edit((setting.edit)(on))
        })
    });
    let wrong = crate::controls::guidance(
        draft
            .wrong
            .as_ref()
            .map(|why| format!("Not saved yet. {why}.")),
    );
    let actions = [
        action("Cancel").on_press(Message::Close),
        action("Save")
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveLibrary),
    ];
    rsx! {
        {bar(&draft.title(), "", vec![])}
        div {
            class: "scroll form",
            "aria-busy": "{draft.sending}",
            if new {
                h3 { "It has" }
                {kinds}
                p { class: "dim", "{draft.kind.help()}" }
            }
            label { r#for: "library-name", "Name" }
            {name}
            h3 { "Folders" }
            {folders}
            if let Some(words) = draft.about_folders() {
                p { class: "dim", "{words}" }
            }
            if let Some(place) = &draft.place {
                {choose_in(bench, draft, place)}
            } else {
                {look.view(bench)}
            }
            h3 { "Scanning" }
            {lookups}
            if let Some(words)=progress {p {class:"dim","{words}"}}
            if let Some(on) = draft.anime {
                {turned(
                    "Anime matching",
                    "Read release names and absolute episode numbers. Approve local-only matches in Review. Existing matches and watch history stay in place.",
                    on,
                    move |on| edit(Edit::Anime(on)),
                )}
            }
            {turned(
                "Keep it up to date",
                "Without it, nothing is scanned and nothing new is found",
                draft.on,
                move |on| edit(Edit::On(on)),
            )}
            if draft.on {
                {turned(
                    "Notice new files at once",
                    "Works for disks in the server and for many network shares",
                    draft.watches,
                    move |on| edit(Edit::Watches(on)),
                )}
                {turned(
                    "Scan regularly",
                    "Finds what was missed, and files that are gone",
                    draft.regular,
                    move |on| edit(Edit::Regular(on)),
                )}
            }
            if draft.on && draft.regular {
                label { r#for: "library-every", "Every" }
                {every}
            }
            if draft.may_wait() {
                {turned(
                    "Scan it now",
                    "Without it, what is in the folders waits until somebody \
                     scans it",
                    draft.now,
                    move |on| edit(Edit::Now(on)),
                )}
            }
        }
        {wrong}
        {footer(bench, actions)}
    }
}

/// The folders of the server, to go into them and take one.
fn choose_in(bench: Bench, draft: &Draft, place: &Place) -> Element {
    let look = |path: String| Message::LookInto(Some(path));
    let up = action("One folder up").quiet().only_sign("arrow-up");
    let up = up.on_press_maybe(place.above.clone().map(look));
    let folders = place.folders.iter().map(|name| {
        let inside = place.inside(name);
        rsx! {
            button {
                key: "{name}",
                r#type: "button",
                onclick: move |_| {
                    bench.act(Message::LookInto(Some(inside.clone())));
                },
                {sign("folder")}
                span { "{name}" }
                {sign("chevron-right")}
            }
        }
    });
    let take = |path: &str| Message::EditLibrary(Edit::Take(path.to_owned()));
    let this = action("Take this folder").on_press(take(&place.path));
    let typed = Field {
        id: "library-path".into(),
        name: "The path of a folder".into(),
        text: draft.path.clone(),
        placeholder: "Or type its path".into(),
        ..Field::default()
    };
    let (path, empty) = (draft.path.clone(), draft.path.trim().is_empty());
    let submit: Box<dyn Fn()> = Box::new(move || {
        bench.act(Message::EditLibrary(Edit::Take(path.clone())));
    });
    let typed = typed.view(
        move |text| bench.act(Message::EditLibrary(Edit::Path(text))),
        Some(submit),
        None,
    );
    let add = action("Add");
    let add = add.on_press_maybe((!empty).then(|| take(&draft.path)));
    rsx! {
        div { class: "place",
            div { class: "head", {up.view(bench)} b { "{place.path}" } }
            div { class: "inside", {folders} }
            div { class: "below",
                span { class: "dim", "{place.holds()}" }
                {this.view(bench)}
            }
            div { class: "below", {typed} {add.view(bench)} }
        }
    }
}

/// A name and what it means, with a switch at its end.
pub(super) fn turned(
    name: &str,
    help: &str,
    on: bool,
    turn: impl Fn(bool) + 'static,
) -> Element {
    rsx! {
        div { class: "turned",
            div { span { "{name}" } p { class: "dim", "{help}" } }
            {switch(name, on, false, turn)}
        }
    }
}
