//! What is taken from a source by itself.

use super::{lost, ticked, which};
use crate::{
    bench::Bench,
    controls::{Field, action, bar, choice, segments, sign, statement, switch},
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    clock::count,
    desk::{Message, Tab},
    health::Remedy,
    sources::{
        rules::{
            ADULT, Action, CHOOSE, Draft, Edit, Extent, HEIGHT, LANGUAGES,
            LIBRARY, NONE, SECTIONS, UNSURE, heading,
        },
        shown::RULES,
    },
};
use uuid::Uuid;

/// So many sections can be seen at once without a search.
const FEW: usize = 12;

fn act(bench: Bench, action: Action) {
    bench.act(Message::Taking(action));
}

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let rules = &sources.rules;
    let Some(source) = sources.open().filter(|_| rules.is_known()) else {
        let Some(why) = rules.trouble() else {
            return Parts::waiting();
        };
        let title = "The rules cannot be shown";
        let again = Message::Tab(Tab::Taking);
        return Parts::new(lost(bench, title, why, again));
    };
    let title = format!("What is taken from {}", source.name);
    let which = which(bench, Tab::Taking);
    Parts::new(rsx! {
        div { class: "scroll",
            {statement(&title, Some(RULES), which)}
            {of(bench, false)}
            {of(bench, true)}
        }
        if let Some(wrong) = rules.wrong() {
            div { class: "foreseen warn", role: "status",
                {sign("triangle-alert")}
                p { "{wrong}" }
            }
        } else if let Some(preview) = rules.preview() {
            div { class: "foreseen", role: "status",
                {sign("eye")}
                p { "{preview}" }
            }
        }
        {buttons(bench)}
    })
}

/// The rules for films, or those for series.
fn of(bench: Bench, series: bool) -> Element {
    let desk = bench.desk.read();
    let all: Vec<_> = desk.console.sources.rules.of(series).collect();
    let add = Message::Taking(Action::Add(series));
    let add = action("Add a rule").sign("plus").on_press(add).view(bench);
    let note = if all.is_empty() { NONE } else { "" };
    let many = all.len() > 1;
    let all = all.into_iter().enumerate().map(|(nth, (at, draft))| {
        let name = match many {
            true => format!("Rule {}", nth + 1),
            false => "Rule".into(),
        };
        rule(bench, at, &name, draft)
    });
    rsx! { {bar(heading(series), note, vec![add])} {all} }
}

fn rule(bench: Bench, at: usize, name: &str, draft: &Draft) -> Element {
    let edit = move |edit| act(bench, Action::Edit(at, edit));
    let remove = Message::Taking(Action::Remove(at));
    let remove = action("Remove").quiet().sign("x").on_press(remove);
    let extents = Extent::ALL.map(|one| (one, one.title().to_owned()));
    let extents = segments(extents, &draft.extent, false, move |extent| {
        edit(Edit::Extent(extent));
    });
    let languages = Field {
        id: format!("rule-languages-{at}"),
        name: LANGUAGES.0.into(),
        text: draft.languages.clone(),
        placeholder: "All".into(),
        ..Field::default()
    };
    let languages = languages.view(
        move |text| edit(Edit::Languages(text)),
        Some(Box::new(move || act(bench, Action::Preview))),
        None,
    );
    let heights =
        segments(draft.heights(), &draft.height, false, move |height| {
            edit(Edit::Height(height));
        });
    let adult = switch(ADULT.0, draft.adult, false, move |on| {
        edit(Edit::Adult(on));
    });
    let unsure = switch(UNSURE.0, draft.unsure, false, move |on| {
        edit(Edit::Unsure(on));
    });
    rsx! {
        section { key: "{at}", class: "rule", "aria-label": "{name}",
            div { class: "head", h3 { "{name}" } {remove.view(bench)} }
            {part(LIBRARY, library(bench, at, draft))}
            {part((SECTIONS, draft.extent.help()), extents)}
            if draft.extent == Extent::Some { {sections(bench, at, draft)} }
            if draft.extent != Extent::Picked {
                {part(LANGUAGES, languages)}
                {part(HEIGHT, heights)}
                {part(ADULT, adult)}
            }
            if draft.extent != Extent::Picked && draft.asks_for_more() {
                {part(UNSURE, unsure)}
            }
        }
    }
}

/// A part of a rule: what it is called, what it means, and its control.
fn part((name, help): (&str, &str), control: Element) -> Element {
    rsx! {
        div { class: "setting plain",
            div { class: "words", b { "{name}" } span { "{help}" } }
            div { class: "control", {control} }
        }
    }
}

/// Where its titles go. Without a library for them, there is a way to one.
fn library(bench: Bench, at: usize, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let fit = draft.libraries(desk.console.libraries.as_ref());
    if fit.is_empty() {
        let add = Remedy::OpenLibrary { id: String::new() };
        let add = action("Add a library").on_press(Message::Remedy(add));
        return add.view(bench);
    }
    let first = draft.library.is_none();
    let first = first.then(|| (String::new(), CHOOSE.to_owned()));
    let fit = fit.into_iter().map(|(id, name)| (id.to_string(), name));
    let chosen = draft.library.map(|id| id.to_string()).unwrap_or_default();
    let all = first.into_iter().chain(fit);
    choice(LIBRARY.0, all, &chosen, false, move |id| {
        if let Ok(id) = Uuid::parse_str(&id) {
            act(bench, Action::Edit(at, Edit::Library(id)));
        }
    })
}

/// The sections to choose from, each with how much is in it.
fn sections(bench: Bench, at: usize, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let sources = &desk.console.sources;
    let known = sources.sections(draft.series).count();
    let edit = move |edit| act(bench, Action::Edit(at, edit));
    let find = (known > FEW).then(|| {
        let field = Field {
            id: format!("rule-section-{at}"),
            name: "Words in a section".into(),
            text: draft.find.clone(),
            placeholder: "Words in a section".into(),
            sign: Some("search"),
            ..Field::default()
        };
        field.view(move |text| edit(Edit::Find(text)), None, None)
    });
    let all = draft.choices(sources.sections(draft.series));
    let all = all.map(|(one, on)| {
        let key = one.key.clone();
        let titles = count(one.titles.unsigned_abs());
        ticked(&one.key, &one.name, Some(titles), on, move || {
            edit(Edit::Section(key.clone(), !on));
        })
    });
    rsx! {
        div { class: "place ticks",
            {find}
            div { class: "inside", {all} }
            p { class: "dim", "{draft.chosen(known)}" }
        }
    }
}

/// The bar at the bottom. Nothing is saved before somebody has seen what it
/// would take.
fn buttons(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let rules = &desk.console.sources.rules;
    let (changed, looks) = (rules.is_changed(), rules.needs_a_look());
    let saving = rules.is_saving();
    let on = Message::Taking;
    let discard = action("Discard")
        .off(!changed || saving)
        .on_press(on(Action::Discard));
    let preview = action("Preview")
        .off(!changed || saving)
        .busy(rules.is_looking())
        .on_press(on(Action::Preview));
    let preview = if looks { preview.lead() } else { preview };
    let save = action("Save")
        .off(!changed || looks)
        .busy(saving)
        .on_press(on(Action::Save));
    let save = if looks { save } else { save.lead() };
    let bar = rules.bar();
    rsx! {
        div { class: "changes settings-footer", class: if !changed { "idle" },
            div { b { "{bar.title}" } p { "{bar.next}" } }
            {discard.view(bench)}
            {preview.view(bench)}
            {save.view(bench)}
        }
    }
}
