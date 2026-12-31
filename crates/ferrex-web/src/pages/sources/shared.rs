//! What the servers of friends may play from here.

use super::{asked, lost, ticked};
use crate::{
    bench::Bench,
    controls::{
        Action, Field, action, bar, entry, facts, footer, guidance, ink, lines,
        nothing_yet, segments, sign, statement, switch,
    },
    pages::{Parts, review::another},
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    clock::count,
    desk::{Message, Subject},
    page::Page,
    shares::{Share, Title, Use},
    sharing::{
        draft::{
            APART, Asked, Blank, COLLECTIONS, Draft, Edit, LATER, LIBRARIES,
            NOTHING, PICTURE, SINGLES, STATES, WHOLE,
        },
        shown::{
            ADD, CONTENT, FREE, INVITES, NO_PLAYS, NONE, ONCE, OVER, PLACES,
            PLAYS, SAME, VIEWERS,
        },
    },
    sources::shown::COMPARE,
};

const DETAILS: Seam = details_seam("sources.share");

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let sharing = &desk.console.sharing;
    let Some(all) = &sharing.all else {
        return match sharing.trouble() {
            Some(why) => {
                let title = "The shares cannot be shown";
                let again = Message::Open(Page::Sources);
                Parts::new(lost(bench, title, why, again))
            }
            None => Parts::waiting(),
        };
    };
    let add = action(ADD).sign("plus").on_press(Message::WriteShare(None));
    let main = if all.is_empty() {
        nothing_yet("users", NONE, INVITES, add.lead().view(bench))
    } else {
        let rows = all.iter().map(|one| row(bench, one));
        let add = add.view(bench);
        rsx! {
            div { class: "scroll",
                {statement(&sharing.summary(), None, Some(add))}
                {rows}
            }
        }
    };
    let details = match (&desk.share, &desk.subject) {
        (Some(draft), _) => Some(form(bench, draft)),
        (None, Some(Subject::Share(id))) => {
            sharing.share(*id).map(|one| explained(bench, one))
        }
        _ => None,
    };
    Parts::new(main).details(DETAILS, details)
}

/// One share in the list. Its name is the button that explains it.
fn row(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let id = one.id;
    let selected = desk.is_subject(&Subject::Share(id));
    let (status, mood) = one.status(clock);
    let look = move |_| bench.act(Message::Look(Subject::Share(id)));
    rsx! {
        div {
            key: "{id}",
            class: "shelf source",
            class: if selected { "selected" },
            onclick: look,
            {sign("users")}
            div { class: "words",
                button {
                    r#type: "button",
                    "aria-pressed": "{selected}",
                    onclick: move |event| { event.stop_propagation(); look(event) },
                    "{one.name}"
                }
                span { class: "soft", "{one.limits.say(clock)}" }
                span { class: "status",
                    span { class: ink(mood), "{status}" }
                }
            }
            // It turns the share and does not explain it.
            div { onclick: move |event| event.stop_propagation(),
                {runs(bench, one)}
            }
        }
    }
}

/// Whether titles play from here, if somebody can switch that.
fn runs(bench: Bench, one: &Share) -> Option<Element> {
    let id = one.id;
    Some(switch(&one.name, one.runs()?, false, move |on| {
        bench.act(Message::PauseShare(id, !on));
    }))
}

fn explained(bench: Bench, one: &Share) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let used = desk.console.sharing.used(one.id);
    let (status, mood) = one.status(clock);
    let digits = one.code.as_ref().filter(|_| one.is_asked());
    rsx! {
        {bar(&one.name, "", vec![])}
        div { class: "scroll",
            div { class: "doing",
                p { class: ink(mood), "{status}" }
                if one.is_over() { p { class: "dim", "{OVER}" } }
                if let Some(runs) = runs(bench, one) {
                    div { class: "both", {runs} }
                }
            }
            if let Some(digits) = digits { {compare(digits, SAME)} }
            {facts(one.facts(clock))}
            if let Some(used) = used { {seen(bench, one, used)} }
        }
        {footer(bench, actions(bench, one, used.is_some()))}
    }
}

/// What somebody can do about it. Nobody changes what they have not seen yet.
fn actions(bench: Bench, one: &Share, is_seen: bool) -> Vec<Action> {
    let desk = bench.desk.read();
    let id = one.id;
    if one.is_over() {
        let again = action("Invite again").off(!is_seen);
        return vec![again.on_press(Message::InviteAgain(id))];
    }
    let end = one.end();
    let ends = action(end.yes())
        .danger()
        .busy(desk.console.is_busy(&end.about()))
        .on_press(Message::Ask(end));
    let change = action("Change").off(!is_seen);
    let change = change.on_press(Message::WriteShare(Some(id)));
    let agree = action("Let it in")
        .lead()
        .busy(desk.console.is_busy(&format!("agree {id}")))
        .on_press(Message::Agree(id));
    let agree = one.is_asked().then_some(agree);
    [ends, change].into_iter().chain(agree).collect()
}

/// Digits that two owners compare.
pub(super) fn compare(digits: &str, help: &str) -> Element {
    rsx! {
        section { class: "why digits",
            h3 { "{COMPARE}" }
            b { "{digits}" }
            p { "{help}" }
        }
    }
}

/// What is in a share, and what was watched.
fn seen(bench: Bench, one: &Share, used: &Use) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let id = one.id;
    let limited = one.limits.viewers.is_some() && !one.is_over();
    let viewers = used.viewers().into_iter().filter(|_| limited);
    let viewers = viewers.map(|alias| {
        let free = action(FREE)
            .quiet()
            .busy(desk.console.is_busy(&format!("free {alias}")))
            .on_press(Message::FreeViewer(id, alias.to_owned()));
        rsx! {
            div { key: "{alias}", class: "device",
                {sign("user")}
                div { b { "{alias}" } }
                {free.view(bench)}
            }
        }
    });
    let plays = used.recent().enumerate().map(|(at, play)| {
        let row = entry(play.title.clone()).detail(play.say(clock), "dim");
        rsx! { div { key: "{at}", {row.view(bench)} } }
    });
    let is_quiet = used.plays.is_empty();
    let libraries = desk.console.libraries.as_ref();
    let content = used.facts(libraries, desk.console.sharing.collections());
    rsx! {
        section { class: "why look",
            h3 { "{CONTENT}" }
            {facts(content)}
        }
        if limited && !is_quiet {
            section { class: "why devices",
                h3 { "{VIEWERS}" }
                p { class: "before-rows", "{PLACES}" }
                {viewers}
            }
        }
        section { class: "why",
            h3 { "{PLAYS}" }
            if is_quiet { p { "{NO_PLAYS}" } }
        }
        {plays}
    }
}

/// A new share, or one that somebody changes. An invitation that was just
/// made takes its place.
fn form(bench: Bench, draft: &Draft) -> Element {
    if let Some(link) = &draft.link {
        // Nobody can see it again, so this is the one thing to do here.
        let copy = action("Copy").sign("copy").lead();
        let copy = copy.on_press(Message::Copy(link.clone()));
        let done = action("Done").on_press(Message::Close);
        return rsx! {
            {bar(draft.text(Blank::Name), "", vec![])}
            div { class: "scroll",
                {lines("Invitation", link, None)}
                p { class: "help", "{ONCE}" }
            }
            {footer(bench, [done, copy])}
        };
    }
    let edit = move |edit| bench.act(Message::EditShare(edit));
    let asks = draft.asks().map(|one| blank(bench, draft, one));
    let heights =
        segments(draft.heights(), &draft.height(), false, move |height| {
            edit(Edit::Height(height));
        });
    let desk = bench.desk.read();
    let libraries = draft.libraries(desk.console.libraries.as_ref());
    let libraries = libraries.map(|(one, on)| {
        let (id, titles) = (one.id, Some(count(one.titles)));
        ticked(&id.to_string(), &one.name, titles, on, move || {
            edit(Edit::Library(id, !on));
        })
    });
    let known = desk.console.sharing.collections();
    let collections = draft.collections(known).map(|(one, on)| {
        let titles = Some(count(one.titles.unsigned_abs()));
        let id = one.id;
        ticked(&id.to_string(), &one.title, titles, on, move || {
            edit(Edit::Collection(id, !on));
        })
    });
    let wrong = draft.wrong.as_ref();
    let wrong = guidance(wrong.map(|why| format!("Not saved yet. {why}.")));
    let actions = [
        action("Cancel").on_press(Message::Close),
        action(draft.saves())
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveShare),
    ];
    rsx! {
        {bar(&draft.title(), "", vec![])}
        div {
            class: "scroll form",
            "aria-busy": "{draft.sending}",
            {asks}
            h3 { "{PICTURE}" }
            div { class: "connection-ways", {heights} }
            h3 { "{LIBRARIES}" }
            div { class: "place ticks", div { class: "inside", {libraries} } }
            p { class: "dim", "{WHOLE}" }
            if !known.is_empty() {
                h3 { "{COLLECTIONS}" }
                div { class: "place ticks",
                    div { class: "inside", {collections} }
                }
                p { class: "dim", "{LATER}" }
            }
            h3 { "{SINGLES}" }
            p { class: "dim before-rows", "{APART}" }
            {singles(bench, draft)}
        }
        {wrong}
        {footer(bench, actions)}
    }
}

/// Titles that are in it or not whatever the libraries say, and a search for
/// more.
fn singles(bench: Bench, draft: &Draft) -> Element {
    let chosen = draft.singles().iter().map(|(title, is_in)| {
        let (id, name) = (title.id, title.named());
        let forget = action(format!("Leave {name} to the libraries"));
        let forget = forget.quiet().only_sign("x");
        let forget = forget.on_press(Message::EditShare(Edit::Forget(id)));
        let states = STATES.map(|(is_in, word)| (is_in, word.to_owned()));
        let one = title.clone();
        let states = segments(states, is_in, false, move |is_in| {
            let single = Edit::Single(one.clone(), is_in);
            bench.act(Message::EditShare(single));
        });
        rsx! {
            div { key: "{id}", class: "device single",
                {sign(kind(title))}
                div { role: "group", "aria-label": "{name}",
                    b { "{name}" }
                    {states}
                }
                {forget.view(bench)}
            }
        }
    });
    let found = draft.found().map(|(title, word, is_in)| {
        let single = Edit::Single(title.clone(), is_in);
        let row = entry(title.named())
            .sign(kind(title))
            .detail(word, "live")
            .on_press(Message::EditShare(single));
        rsx! { div { key: "{title.id}", {row.view(bench)} } }
    });
    let words = "Words in a title";
    let search = another(
        bench,
        (words, words),
        draft.find(),
        draft.is_searching(),
        |words| Message::EditShare(Edit::Find(words)),
        Message::FindToShare,
    );
    rsx! {
        {chosen}
        div { class: "singles",
            {search}
            if draft.finds_nothing() { p { class: "dim", "{NOTHING}" } }
            {found}
        }
    }
}

fn kind(title: &Title) -> &'static str {
    if title.series { "tv" } else { "film" }
}

fn blank(bench: Bench, draft: &Draft, one: &Asked) -> Element {
    let blank = one.blank;
    let field = Field {
        id: blank.id().into(),
        name: one.name.into(),
        text: draft.text(blank).into(),
        placeholder: one.example.into(),
        numeric: blank.is_number(),
        ..Field::default()
    };
    let typed =
        move |text| bench.act(Message::EditShare(Edit::Text(blank, text)));
    asked(bench, field, one.help, typed, Message::SaveShare)
}
