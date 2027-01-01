//! What is taken from a source by itself: its rules, what they do, and what
//! they leave out.

use super::{
    ALONG, DETAILS, boxed, give, lost, top, unsaved,
    wall::{Card, Wall},
};
use crate::{
    bench::Bench,
    charts,
    controls::{
        Field, action, bar, choice, footer, loading, segments, sign, switch,
    },
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    clock::count,
    desk::{Message, Tab},
    origins::{Asked, Only, Origin, Part},
    sources::rules::{
        ALL, Action, CHOOSE, CHOSEN, Edit, FIRST, Form, LATER, Law, Reason,
        Rules, TAKES, UNSURE, heading,
    },
};
use uuid::Uuid;

pub fn view(bench: Bench, one: &Origin) -> Parts {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    if !rules.is_known() {
        let main = match rules.trouble() {
            Some(why) => {
                let again = Message::OpenSource(one.id, Tab::Taking);
                lost(bench, "The rules cannot be shown", why, again)
            }
            None => loading("Asking the server"),
        };
        return Parts::new(rsx! { {top(bench, one)} {main} });
    }
    let changes = sources.bar().map(|bar| {
        let discard = action("Discard").quiet().off(rules.is_saving());
        let discard = discard.on_press(Message::Taking(Action::Discard));
        let apply = action("Apply").lead().busy(rules.is_saving());
        let apply = apply.off(!bar.can_save);
        let apply = apply.on_press(Message::Taking(Action::Save));
        unsaved(bench, &bar, [discard, apply])
    });
    let main = rsx! {
        {top(bench, one)}
        div { class: "scroll rules",
            div { class: "all",
                {laws(bench, rules, sources.laws())}
                {foresees(bench, rules)}
                {outs(bench, rules)}
            }
        }
        {changes}
    };
    let form = sources.form().map(|form| {
        let remove = Message::Taking(Action::Remove(form.place));
        let remove = action("Remove").quiet().on_press(remove);
        let remove = remove.off(rules.is_saving()).view(bench);
        rsx! {
            {bar(&form.title, "", vec![remove])}
            div {
                class: "scroll form",
                "aria-busy": "{rules.is_saving()}",
                {written(bench, &form, true)}
            }
            {meanwhile(bench, rules)}
        }
    });
    Parts::new(main)
        .details(DETAILS, form)
        .unasked(!rules.is_opened())
}

/// Every rule, and what somebody has decided about single titles.
fn laws(bench: Bench, rules: &Rules, all: Vec<Law>) -> Element {
    let add = action("Add a rule").quiet().sign("plus");
    let add = add.off(rules.is_saving());
    let add = add.on_press(Message::Taking(Action::Add)).view(bench);
    let is_empty = all.is_empty();
    let all = all.into_iter().map(|one| {
        let place = one.place;
        let look = Message::Taking(Action::Look(Some(place)));
        rsx! {
            button {
                key: "{place}",
                class: "law",
                class: if one.is_open { "selected" },
                r#type: "button",
                "aria-pressed": "{one.is_open}",
                onclick: move |_| bench.act(look.clone()),
                {sign(if one.series { "tv" } else { "film" })}
                span { class: "words",
                    b { "{one.name}" }
                    span { "{one.words}" }
                    if let Some(draft) = &one.draft {
                        span { class: "origin draft", "{draft}" }
                    }
                }
                span { class: "aside",
                    if let Some(count) = &one.count { b { "{count}" } }
                    span { "{one.into}" }
                }
            }
        }
    });
    let chosen = rules.picks().map(|(some, left_out)| {
        let (name, words) = CHOSEN;
        let open = Asked {
            only: Some(Only::Decided),
            ..Asked::newest(rules.has_series())
        };
        rsx! {
            button {
                class: "law",
                r#type: "button",
                onclick: move |_| bench.act(Message::Offers(open.clone())),
                {sign("user")}
                span { class: "words", b { "{name}" } span { "{words}" } }
                span { class: "aside",
                    b { "{some}" }
                    if let Some(out) = left_out { span { "{out}" } }
                }
            }
        }
    });
    rsx! {
        section { class: "laws",
            {bar("Rules", &rules.brings(), vec![add])}
            {all}
            if is_empty {
                p { class: "help dim",
                    "Without a rule, only what you choose yourself comes in."
                }
            }
            {chosen}
        }
    }
}

/// What the rules do to titles as they are written now.
fn foresees(bench: Bench, rules: &Rules) -> Element {
    let whole = rules.is_whole();
    let look = if whole { "" } else { "some" };
    let all = action(if whole { "Show fewer" } else { "Show all" }).quiet();
    let all = all.on_press(Message::Taking(Action::Whole(!whole)));
    let cards: Vec<_> = rules.titles().iter().map(Card::offered).collect();
    let mut actions = Vec::new();
    if rules.is_looking() {
        actions.push(rsx! { i { class: "wait", role: "status" } });
    }
    if !cards.is_empty() {
        actions.push(all.view(bench));
    }
    let states = rules.happens().into_iter().map(|one| {
        let (part, on) = (one.part, rules.part() == Some(one.part));
        let warns = part == Part::Unclear && one.count > 0;
        rsx! {
            button {
                key: "{one.name}",
                r#type: "button",
                class: if on { "on" },
                "aria-pressed": "{on}",
                onclick: move |_| {
                    bench.act(Message::Taking(Action::Show(part)));
                },
                "{one.name} "
                b {
                    class: if warns { "warn" },
                    "{count(one.count.unsigned_abs())}"
                }
            }
        }
    });
    let more = rules.has_more().then(|| {
        footer(
            bench,
            [action("Show more").on_press(Message::Taking(Action::More))],
        )
    });
    rsx! {
        section {
            class: "foresees",
            class: if whole { "whole" },
            {bar(rules.foresees(), "", actions)}
            if let Some(why) = rules.blind() {
                p { class: "help warn", "{why}" }
            }
            // An older server tells no more than this.
            if let Some(said) = rules.sentence() {
                p { class: "help", "{said}" }
            } else {
                div { class: "states", {states} }
            }
            if !cards.is_empty() {
                Wall { look, cards }
            }
            {more}
        }
    }
}

/// Why everything else stays out, each with what leads to those titles.
fn outs(bench: Bench, rules: &Rules) -> Element {
    let Some((some, reasons)) = rules.out() else {
        return rsx! {};
    };
    let series = rules.has_series();
    let reasons = reasons.into_iter().map(|one| {
        let Reason {
            why,
            name,
            count: some,
            share,
        } = one;
        let only = why.is_none().then_some(Only::Decided);
        let open = Asked {
            why,
            only,
            ..Asked::newest(series)
        };
        rsx! {
            button {
                key: "{name}",
                class: "part out",
                r#type: "button",
                onclick: move |_| bench.act(Message::Offers(open.clone())),
                b { "{name}" }
                {charts::shares(&[(share, "out")])}
                span { b { "{count(some.unsigned_abs())}" } }
            }
        }
    });
    rsx! {
        section { class: "outs",
            {bar("Why the rest stays out", &some, vec![])}
            {reasons}
        }
    }
}

/// What the changes do, below a form that lies over the rest.
fn meanwhile(bench: Bench, rules: &Rules) -> Element {
    let show =
        action("Show them").on_press(Message::Taking(Action::Look(None)));
    let Some(effect) = rules.effect() else {
        return rsx! {};
    };
    rsx! {
        div { class: "meanwhile",
            b { "{effect}" }
            {show.view(bench)}
        }
    }
}

/// A rule to write in. That of a new source has its sections elsewhere.
fn written(bench: Bench, form: &Form<'_>, has_sections: bool) -> Element {
    let (place, draft, notes) = (form.place, form.draft, &form.notes);
    let edit =
        move |edit| bench.act(Message::Taking(Action::Edit(place, edit)));
    let kinds = form.has_kinds.then(|| {
        let kinds =
            [false, true].map(|series| (series, heading(series).to_owned()));
        let kinds = segments(kinds, &draft.series, false, move |series| {
            edit(Edit::Series(series));
        });
        rsx! { h3 { "For" } {kinds} }
    });
    let homes = form.libraries.iter();
    let homes = homes.map(|(id, name)| (id.to_string(), name.clone()));
    let none = form.library.is_none();
    let first = none.then(|| (String::new(), CHOOSE.to_owned()));
    let library = form.library.map(|id| id.to_string()).unwrap_or_default();
    let library = choice(
        "Library",
        first.into_iter().chain(homes),
        &library,
        false,
        {
            move |id| {
                if let Ok(id) = Uuid::parse_str(&id) {
                    edit(Edit::Library(id));
                }
            }
        },
    );
    let heights =
        segments(form.heights.clone(), &draft.height, false, move |height| {
            edit(Edit::Height(height));
        });
    let unsure = draft.asks_for_more().then(|| {
        let takes = TAKES.map(|(takes, name)| (takes, name.to_owned()));
        let takes = segments(takes, &draft.unsure, false, move |takes| {
            edit(Edit::Unsure(takes));
        });
        rsx! { {named(UNSURE, notes.unsure.as_ref())} {takes} }
    });
    let adult = match draft.series {
        true => "Series for adults",
        false => "Films for adults",
    };
    rsx! {
        {kinds}
        {named("Into", notes.library.as_ref())}
        {library}
        if has_sections {
            {named("Sections", notes.sections.as_ref())}
            {sections(bench, form)}
        }
        {spoken(bench, form)}
        {named("Picture", notes.height.as_ref())}
        {heights}
        {unsure}
        div { class: "asks",
            span { "{adult}" }
            if let Some(note) = &notes.adult {
                span { class: "origin draft", "{note}" }
            }
            {switch(adult, draft.adult, false, move |on| edit(Edit::Adult(on)))}
        }
    }
}

/// The words above a part of a rule, and what is not applied yet about it.
fn named(name: &str, note: Option<&String>) -> Element {
    rsx! {
        h3 {
            "{name}"
            if let Some(note) = note {
                " "
                span { class: "origin draft", "{note}" }
            }
        }
    }
}

/// The sections to take from, with how much is in each.
fn sections(bench: Bench, form: &Form<'_>) -> Element {
    let (place, draft) = (form.place, form.draft);
    let edit =
        move |edit| bench.act(Message::Taking(Action::Edit(place, edit)));
    let find = form.has_search.then(|| {
        let field = Field {
            id: "rule-find".into(),
            name: "Find a section".into(),
            text: draft.find.clone(),
            placeholder: "Find a section".into(),
            sign: Some("search"),
            ..Field::default()
        };
        field.view(move |text| edit(Edit::Find(text)), None, None)
    });
    let all = draft.all;
    let rows = form.sections.iter().map(|one| {
        let (key, on) = (one.key.clone(), one.on);
        rsx! {
            button {
                key: "{one.key}",
                r#type: "button",
                role: "checkbox",
                class: if one.is_new { "draft" },
                "aria-checked": "{on}",
                onclick: move |_| edit(Edit::Section(key.clone(), !on)),
                {boxed(on)}
                span { "{one.name}" }
                if let Some(count) = &one.count { b { "{count}" } }
            }
        }
    });
    rsx! {
        {find}
        div { class: "place ticks",
            div { class: "inside",
                if draft.find.trim().is_empty() {
                    button {
                        r#type: "button",
                        role: "checkbox",
                        "aria-checked": "{all}",
                        onclick: move |_| edit(Edit::All(!all)),
                        {boxed(all)}
                        span { "{ALL}" }
                    }
                }
                {rows}
            }
        }
    }
}

/// The languages to take, the most frequent first.
fn spoken(bench: Bench, form: &Form<'_>) -> Element {
    let place = form.place;
    let chips = form.languages.iter().map(|one| {
        let (code, on) = (one.key.clone(), one.on);
        rsx! {
            button {
                key: "{one.key}",
                r#type: "button",
                role: "checkbox",
                class: if one.is_new { "draft" },
                "aria-checked": "{on}",
                onclick: move |_| {
                    let edit = Edit::Language(code.clone(), !on);
                    bench.act(Message::Taking(Action::Edit(place, edit)));
                },
                "{one.name}"
                if let Some(count) = &one.count {
                    " "
                    b { "{count}" }
                }
            }
        }
    });
    let more = (form.more > 0).then(|| {
        rsx! {
            button {
                class: "more",
                r#type: "button",
                onclick: move |_| {
                    bench.act(Message::Taking(Action::Languages(true)));
                },
                "{form.more} more"
            }
        }
    });
    if form.languages.is_empty() {
        return rsx! {};
    }
    rsx! {
        {named("Spoken in", form.notes.languages.as_ref())}
        div { class: "chips", {chips} {more} }
    }
}

/// A source that nothing has come from yet, because nobody has said what
/// should. That is the first thing to do, and it makes its first rule.
pub fn first(bench: Bench, one: &Origin) -> Parts {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let clock = desk.console.clock();
    let now = one.refresh.as_ref().filter(|look| look.is_running());
    let running = now.map(|now| {
        rsx! {
            div { class: "doing now",
                p { class: "live", role: "status", "{now.so_far(clock)}" }
                if let Some(done) = now.done() {
                    {charts::shares(&[(done, "have")])}
                }
            }
        }
    });
    let form = sources.form();
    let (title, note) = FIRST;
    let kinds = sources.has_both().then(|| {
        let kinds =
            [false, true].map(|series| (series, heading(series).to_owned()));
        segments(kinds, &rules.has_series(), false, move |series| {
            bench.act(Message::Taking(Action::Begin(series)));
        })
    });
    let so_far = if now.is_some() { " so far" } else { "" };
    let rows = form.as_ref().map(|form| {
        let (place, draft) = (form.place, form.draft);
        let edit =
            move |edit| bench.act(Message::Taking(Action::Edit(place, edit)));
        let film = if draft.series { "series" } else { "films" };
        let rows = form.sections.iter().map(|one| {
            let key = one.key.clone();
            let some = one.count.as_ref();
            let some = some.map(|some| format!("{some} {film}{so_far}"));
            let some = some.unwrap_or_default();
            let turn = move |on| edit(Edit::Section(key.clone(), on));
            give(&one.name, "", &some, rsx! {}, one.on, turn)
        });
        let all = draft.all;
        rsx! {
            {give(ALL, "", "", rsx! {}, all, move |on| edit(Edit::All(on)))}
            {rows}
        }
    });
    let cards: Vec<_> = rules.titles().iter().map(Card::offered).collect();
    let some = rules.would_come();
    let some = some
        .map(|some| format!("{some}{so_far}"))
        .unwrap_or_default();
    let foreseen = match sources.awaits() {
        Some(words) => rsx! { p { class: "help dim", "{words}" } },
        None => rsx! { Wall { look: "some", cards } },
    };
    let bar_below = sources.first();
    let single = match rules.has_series() {
        true => "Choose single series",
        false => "Choose single films",
    };
    let asked = Message::Offers(Asked::newest(rules.has_series()));
    let single = action(single).quiet().on_press(asked);
    let take = action("Take them in").lead().busy(rules.is_saving());
    let take = take.off(!bar_below.can_save);
    let take = take.on_press(Message::Taking(Action::Save));
    let rule = || {
        let rule = form.as_ref().map(|form| written(bench, form, false));
        rsx! {
            div { class: "form",
                {rule}
                p { class: "help", "{LATER}" }
            }
        }
    };
    let main = rsx! {
        {top(bench, one)}
        div { class: "scroll rules",
            div { class: "all",
                section { class: "laws",
                    {running}
                    {bar(title, note, kinds.into_iter().collect())}
                    {rows}
                }
                section { class: "foresees",
                    {bar("What would come in", &some, vec![])}
                    {foreseen}
                }
            }
            div { class: "inline", {bar("Its first rule", "", vec![])} {rule()} }
        }
        {unsaved(bench, &bar_below, [single, take])}
    };
    let along = rsx! {
        {bar("Its first rule", "", vec![])}
        div { class: "scroll", {rule()} }
    };
    Parts::new(main).along(ALONG, along)
}
