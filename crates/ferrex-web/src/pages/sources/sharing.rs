//! One share: an invitation, a server that asks to get in, and what the
//! people there watch from here.

use super::{
    ALONG, below, compared, gives, head, steps,
    wall::{Card, Wall},
};
use crate::{
    bench::Bench,
    charts,
    controls::{Action, action, bar, facts, footer, picture, sign, switch},
    pages::{Parts, tabs},
    web,
};
use dioxus::prelude::*;
use ferrex_console::{
    Mood,
    desk::{Message, Tab},
    shares::{Playing, Share, Use},
    sharing::shown::{AGREES, FREE, FULL, GONE, Guest, MADE_UP, ONCE, OVER},
};

pub fn view(bench: Bench, one: &Share) -> Parts {
    let desk = bench.desk.read();
    let main = match desk.tab {
        _ if one.is_asked() => asks(bench, one),
        _ if !one.is_agreed() => invited(bench, one),
        Tab::Given => return gives::view(bench, one),
        _ => watched(bench, one),
    };
    let main = rsx! {
        {top(bench, one)}
        {main}
    };
    Parts::new(main).along(ALONG, limits(bench, one))
}

/// Who it is for, and how it is, with its parts below once there are any.
pub fn top(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let (note, mood) = one.note(desk.console.clock());
    let id = one.id;
    let turn = one.runs().map(|runs| {
        let turn = switch(&one.name, runs, false, move |on| {
            bench.act(Message::PauseShare(id, !on));
        });
        rsx! { div { class: "both", {turn} } }
    });
    let parts = one.is_agreed().then(|| tabs(bench, desk.parts())).flatten();
    rsx! {
        {head(bench, &one.title(), (&note, mood), turn)}
        {parts}
    }
}

/// What it allows, which somebody can change as long as it has not ended.
pub fn limits(bench: Bench, one: &Share) -> Element {
    rsx! {
        {bar(&limits_of(one), "", vec![])}
        div { class: "scroll", {allowed(bench, one)} }
        {changes(bench, one)}
    }
}

/// The same at the end of the work, where there is no room beside it.
pub fn inline(bench: Bench, one: &Share) -> Element {
    rsx! {
        div { class: "inline",
            {bar(&limits_of(one), "", vec![])}
            {allowed(bench, one)}
            {changes(bench, one)}
        }
    }
}

fn limits_of(one: &Share) -> String {
    match one.is_agreed() {
        true => "Limits".into(),
        false => one.gets(),
    }
}

fn allowed(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let used = desk.console.sharing.used(one.id);
    facts(one.facts(desk.console.clock(), used))
}

fn changes(bench: Bench, one: &Share) -> Element {
    if one.is_over() {
        return rsx! {};
    }
    let change = Message::WriteShare(Some(one.id));
    let change = action("Change").on_press(change);
    let end = one.is_agreed().then(|| ends(bench, one, "End it"));
    footer(bench, end.into_iter().chain([change]))
}

/// The button that ends it, in whatever words fit.
fn ends(bench: Bench, one: &Share, word: &str) -> Action {
    let end = one.end();
    let busy = bench.desk.read().console.is_busy(&end.about());
    action(word).danger().busy(busy).on_press(Message::Ask(end))
}

/// An invitation that nobody has used yet.
fn invited(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let link = desk.console.sharing.link(one.id);
    let again = Message::InviteAgain(one.id);
    let busy = desk.share.as_ref().is_some_and(|draft| draft.sending);
    let back = ends(bench, one, "Take it back");
    let lead = match link {
        Some(link) => {
            let copy = action("Copy the link").id(web::NEXT).lead();
            copy.sign("copy").on_press(Message::Copy(link.to_owned()))
        }
        None => {
            let again = action("Make another one").lead().on_press(again);
            again.busy(busy)
        }
    };
    rsx! {
        div { class: "scroll",
            div { class: "apart",
                h2 { "The invitation" }
                if let Some(link) = link {
                    div { class: "linkbox", pre { "{link}" } }
                    p { "{ONCE}" }
                } else {
                    p { "{GONE}" }
                }
            }
            div { class: "ruled", {steps(&one.steps())} }
            {inline(bench, one)}
        }
        {below(bench, "", AGREES, Mood::Quiet, [back, lead])}
    }
}

/// A server that has used the invitation. Both owners see the same digits if
/// nobody is between them.
fn asks(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let (question, [same, other]) = one.compares();
    let (then, yes) = one.lets_in();
    let refuse = ends(bench, one, "Refuse");
    let agree = action(yes).lead();
    let agree = agree.busy(desk.console.is_busy(&format!("agree {}", one.id)));
    let agree = agree.on_press(Message::Agree(one.id));
    rsx! {
        div { class: "scroll",
            div { class: "apart",
                h2 { "{question}" }
                if let Some(code) = &one.code { {compared(code)} }
                p { "{same}" }
                p { "{other}" }
            }
            {inline(bench, one)}
        }
        {below(bench, "", &then, Mood::Quiet, [refuse, agree])}
    }
}

/// What plays there now, what they watched, who did, and when.
fn watched(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let over = one.is_over().then(|| {
        let again = action("Invite again");
        let again = again.on_press(Message::InviteAgain(one.id));
        below(bench, "", OVER, Mood::Quiet, [again])
    });
    let Some(used) = desk.console.sharing.used(one.id) else {
        return rsx! {
            div { class: "scroll", {inline(bench, one)} }
            {over}
        };
    };
    let lately = used.lately(clock);
    let most: Vec<_> = lately
        .titles
        .iter()
        .map(|one| Card::of(&one.title).note(one.say()))
        .collect();
    let guests = used.guests(&one.limits, clock);
    let who = match guests.len() {
        0 => String::new(),
        1 => "1 person".into(),
        some => format!("{some} people"),
    };
    let is_full = guests.iter().any(|one| one.can_go);
    let rows = guests.iter().map(|guest| row(bench, one, guest));
    let who = (!guests.is_empty()).then(|| {
        rsx! {
            section { class: "parts-of",
                {bar("Who", &who, vec![])}
                {rows}
                if is_full { p { class: "help warn", "{FULL}" } }
                p { class: "help dim", "{MADE_UP}" }
            }
        }
    });
    let now = one.plays(used).then(|| {
        rsx! {
            section { class: "needs",
                {bar("Now", &one.streams(), vec![])}
                {now(one, used)}
            }
        }
    });
    let when = (lately.times() > 0).then(|| {
        rsx! {
            section { class: "used-by",
                {bar("When", &lately.often(), vec![])}
                div { class: "used",
                    {charts::often(lately.bars(clock), &lately.axis(clock))}
                }
            }
        }
    });
    rsx! {
        div { class: "scroll brings friend",
            div { class: "all",
                {now}
                section { class: "new",
                    {bar("Watched most", &lately.several(), vec![])}
                    if most.is_empty() {
                        p { class: "help dim", "Nobody has watched anything lately." }
                    }
                    Wall { look: "some", cards: most }
                }
                {who}
                {when}
            }
            {inline(bench, one)}
        }
        {over}
    }
}

/// Everything that plays there at this moment, and how much more could.
fn now(one: &Share, used: &Use) -> Element {
    let free = (one.limits.streams as usize).saturating_sub(used.now.len());
    let tiles = used.now.iter().enumerate().map(|(at, play)| tile(at, play));
    rsx! {
        div { class: "tiles",
            {tiles}
            // Nobody counts more than a few of them.
            for at in 0..free.min(4) {
                div { key: "free {at}", class: "tile free", "Free" }
            }
        }
    }
}

fn tile(at: usize, one: &Playing) -> Element {
    let still = one.still().map(String::as_str);
    let size = one.picture().unwrap_or_default();
    let rate = one.rate().unwrap_or_default();
    rsx! {
        div { key: "{at}", class: "tile",
            {picture(still)}
            div { class: "words",
                b { "{one.named()}" }
                span { class: "who", {sign("user")} "{one.alias}" }
                span { class: "how",
                    span { class: "live", "{size}" }
                    b { "{rate}" }
                }
            }
        }
    }
}

/// Somebody there. If every place is taken, theirs can be given to another.
fn row(bench: Bench, one: &Share, guest: &Guest) -> Element {
    let free = guest.can_go.then(|| {
        let desk = bench.desk.read();
        let about = format!("free {}", guest.alias);
        let free = Message::FreeViewer(one.id, guest.alias.clone());
        let free = action(FREE)
            .busy(desk.console.is_busy(&about))
            .on_press(free);
        free.view(bench)
    });
    rsx! {
        div { key: "{guest.alias}", class: "entry",
            {sign("user")}
            span { class: "words",
                b { "{guest.alias}" }
                span {
                    class: if guest.is_here { "live" } else { "dim" },
                    "{guest.note}"
                }
            }
            span { class: "aside",
                b { "{guest.plays}" }
                span { if guest.plays == "1" { "play" } else { "plays" } }
            }
            {free}
        }
    }
}
