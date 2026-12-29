//! Settings as rows, each with its control and where its value comes from,
//! and what explains the chosen one.

use super::Parts;
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, choice, code, entry, footer, segments, statement,
        switch,
    },
    seam::{Seam, details as details_seam, list},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Message, Subject},
    page::Page,
    settings::{Mark, say, step},
};
use ferrex_settings::{
    Origin, Value,
    wire::{SectionView, SettingView, Shape},
};

const SECTIONS: Seam = list("settings.sections");
/// Beside every page that has settings.
pub const EXPLAINED: Seam = details_seam("settings.explained");

/// Every setting there is, one section after the other.
pub fn all(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(view) = desk.console.settings.view() else {
        return Parts::waiting();
    };
    let wanted = desk.section.as_deref();
    let open = view.sections.iter().find(|one| Some(&*one.id) == wanted);
    let open = open.or(view.sections.first());
    let entries = view.sections.iter().map(|section| {
        let set = section.settings.iter();
        let set = set.filter(|one| one.origin == Origin::Set).count();
        let count = section.settings.len();
        let detail = match set {
            0 => format!("{count} settings"),
            set => format!("{count} settings, {set} set here"),
        };
        entry(section.title.as_str())
            .detail(detail, "dim")
            .selected(open.is_some_and(|open| open.id == section.id))
            .on_press(Message::Section(section.id.clone()))
            .view(bench)
    });
    let list = rsx! {
        {bar("All settings", "", vec![])}
        div { class: "scroll", {entries} }
    };
    let sections: Vec<_> = open.into_iter().collect();
    of(bench, &sections).list(SECTIONS, list)
}

/// A page that consists of the settings it is about.
pub fn page(bench: Bench, page: Page) -> Parts {
    let desk = bench.desk.read();
    let Some(view) = desk.console.settings.view() else {
        return Parts::waiting();
    };
    let sections: Vec<_> = page
        .sections()
        .iter()
        .filter_map(|id| view.sections.iter().find(|one| one.id == *id))
        .collect();
    of(bench, &sections)
}

/// The rows of some sections, with the bar for what is not applied and the
/// explanation of the chosen setting.
fn of(bench: Bench, sections: &[&SectionView]) -> Parts {
    let shown = sections.iter().map(|section| {
        rsx! {
            div { key: "{section.id}",
                {statement(&section.title, Some(&section.help), None)}
                {rows(bench, section)}
            }
        }
    });
    let main = rsx! {
        div { class: "scroll",
            {shown}
            if sections.iter().any(|section| section.id == "metadata") {
                {metadata_credits()}
            }
        }
        {changes(bench, sections.iter().flat_map(|section| &section.settings))}
    };
    Parts::new(main).details(EXPLAINED, details(bench, sections))
}

/// Explains the setting that was chosen, if it is in one of these sections.
pub fn details(bench: Bench, sections: &[&SectionView]) -> Option<Element> {
    let desk = bench.desk.read();
    let Some(Subject::Setting(key)) = &desk.subject else {
        return None;
    };
    let mut shown = sections.iter().flat_map(|section| &section.settings);
    let one = shown.find(|one| one.key == *key)?;
    Some(explanation(bench, one))
}

/// Keep the editing controls in a stable footer.
pub fn changes<'a>(
    bench: Bench,
    shown: impl IntoIterator<Item = &'a SettingView>,
) -> Element {
    let desk = bench.desk.read();
    let settings = &desk.console.settings;
    let Some(bar) = settings.footer(shown) else {
        return rsx! {};
    };
    let discard = action("Discard")
        .off(!bar.pending || settings.is_sending())
        .on_press(Message::Discard);
    let apply = action("Apply").lead().busy(settings.is_sending());
    let apply = apply.off(!bar.ready).on_press(Message::Apply);
    rsx! {
        div { class: "changes settings-footer", class: if !bar.pending { "idle" },
            div { b { "{bar.title}" } p { "{bar.effect}" } }
            {discard.view(bench)}
            {apply.view(bench)}
        }
    }
}

pub fn rows(bench: Bench, section: &SectionView) -> Element {
    let rows = section.settings.iter().map(|one| row(bench, one));
    rsx! { {rows} }
}

/// The name of a setting's row on the page.
pub fn place(key: &str) -> String {
    format!("setting-{}", key.replace('.', "-"))
}

/// One setting with its control. Its name explains it beside the page.
pub fn row(bench: Bench, one: &SettingView) -> Element {
    let desk = bench.desk.read();
    let settings = &desk.console.settings;
    let subject = Subject::Setting(one.key.clone());
    let selected = desk.is_subject(&subject);
    let mark = look(settings.mark(&one.key));
    rsx! {
        div {
            key: "{one.key}",
            id: place(&one.key),
            class: "setting",
            class: if selected { "selected" },
            button {
                class: "words",
                r#type: "button",
                "aria-expanded": "{selected}",
                onclick: move |_| bench.act(Message::Look(subject.clone())),
                b { "{one.title}" }
                span { "{one.help}" }
            }
            div { class: "control", {control(bench, one)} }
            span { class: "origin {mark}", "{settings.source(&one.key)}" }
        }
    }
}

fn look(mark: Mark) -> &'static str {
    match mark {
        Mark::Default => "default",
        Mark::Declared => "declared",
        Mark::Set => "here",
        Mark::Locked => "locked",
        Mark::Draft => "draft",
    }
}

fn control(bench: Bench, one: &SettingView) -> Element {
    let desk = bench.desk.read();
    let settings = &desk.console.settings;
    let locked = !settings.may_change(one);
    let now = settings.value(&one.key);
    let key = one.key.clone();
    let choose = move |value: Value| {
        bench.act(Message::Choose(key.clone(), value));
    };
    let mut field = Field {
        id: format!("field-{}", one.key.replace('.', "-")),
        name: one.title.clone(),
        text: settings.text(&one.key).to_owned(),
        wrong: settings.wrong(&one.key).map(str::to_owned),
        validates: true,
        locked,
        ..Field::default()
    };
    let mut steps: Option<Box<dyn Fn(i32)>> = None;
    match &one.shape {
        Shape::Switch => {
            let on = now == Some(Value::Switch(true));
            let turn = move |on| choose(Value::Switch(on));
            return switch(&one.title, on, locked, turn);
        }
        Shape::Choice { of } => {
            let now = match now {
                Some(Value::Text(text)) => text,
                _ => String::new(),
            };
            let entries = of
                .iter()
                .map(|entry| (entry.value.clone(), entry.title.clone()));
            let choose = move |value: String| choose(Value::Text(value));
            // A few short words fit beside each other. A long list opens.
            let letters: usize = of.iter().map(|one| one.title.len()).sum();
            return if of.len() <= 4 && letters <= 34 {
                segments(entries, &now, locked, choose)
            } else {
                choice(&one.title, entries, &now, locked, choose)
            };
        }
        Shape::Unknown => {
            let value = one.value.as_ref();
            let value = value.map(|value| say(&one.shape, value));
            let value = value.unwrap_or_default();
            return rsx! { span { "{value}" } };
        }
        Shape::Number { .. } | Shape::Time { .. } | Shape::Size { .. } => {
            field.numeric = true;
            field.unit = settings.unit(&one.key).unwrap_or_default().to_owned();
            if matches!(
                one.shape,
                Shape::Number {
                    automatic: true,
                    ..
                }
            ) {
                field.placeholder = "Automatic".into();
            }
            let key = one.key.clone();
            steps = Some(Box::new(move |steps| {
                bench.act(Message::Step(key.clone(), steps));
            }));
        }
        Shape::Secret { .. } => {
            let set = one.secret.as_ref().is_some_and(|one| one.present);
            field.secret = true;
            field.shown = desk.revealed.as_ref() == Some(&field.id);
            field.sign = Some("key-round");
            let words = if set {
                "Set. Type to replace it"
            } else {
                "Not set"
            };
            field.placeholder = words.into();
        }
        _ => field.placeholder = settings.unfilled(&one.key).to_owned(),
    }
    let key = one.key.clone();
    let typed = move |text| bench.act(Message::Type(key.clone(), text));
    let submit = Box::new(move || bench.act(Message::Apply));
    field.view(typed, Some(submit), steps)
}

/// Everything about one setting: what it does, every value that could count,
/// how to keep it elsewhere, and who changed it.
fn explanation(bench: Bench, one: &SettingView) -> Element {
    let desk = bench.desk.read();
    let settings = &desk.console.settings;
    let layers = settings.layers(&one.key).into_iter().map(|layer| {
        rsx! {
            li {
                key: "{layer.name}",
                class: if layer.counts { "counts" },
                span { class: "origin {look(layer.mark)}", "{layer.name}" }
                b { "{layer.value}" }
            }
        }
    });
    let elsewhere = settings
        .elsewhere(&one.key)
        .map(|(title, text)| code(bench, title, text));
    let back = settings.way_back(&one.key).map(|word| {
        let back = action(word).sign("corner-down-left");
        footer(bench, [back.on_press(Message::Unset(one.key.clone()))])
    });
    let tone = match settings.is_waiting(one) {
        true => "warn",
        false => "dim",
    };
    rsx! {
        {bar(&one.title, "", vec![])}
        div { class: "scroll",
            p { class: "help", "{one.help}" }
            p { class: "help {tone}", "{settings.when(one)}" }
            if settings.changed_elsewhere(&one.key) {
                p { class: "help warn",
                    "Somebody else changed it in the meantime."
                }
            }
            ul { class: "layers", {layers} }
            {elsewhere}
            {earlier(bench, one)}
        }
        {back}
    }
}

/// Who changed it before, with a way back.
fn earlier(bench: Bench, one: &SettingView) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let known = desk.console.history.as_ref();
    let known = known.filter(|(key, _)| *key == one.key);
    let words = match known {
        None => Some("Asking the server"),
        Some((_, entries)) if entries.is_empty() => {
            Some("Nobody changed it yet")
        }
        _ => None,
    };
    let entries = known.into_iter().flat_map(|(_, entries)| entries);
    let entries = entries.take(5).enumerate().map(|(at, entry)| {
        // Only the latest change can be taken back without surprises.
        let undo = at == 0 && entry.steps.iter().all(|step| !step.secret);
        let undo = undo.then(|| {
            let undo = action("Undo").quiet();
            undo.on_press(Message::Undo(entry.id)).view(bench)
        });
        let words = step(one, entry, clock);
        rsx! { li { key: "{entry.id}", span { "{words}" } {undo} } }
    });
    rsx! {
        section { class: "earlier",
            h3 { "Earlier changes" }
            if let Some(words) = words { p { class: "dim", "{words}" } }
            ul { {entries} }
        }
    }
}

/// The credit is part of the app. A visit to Settings makes no provider
/// request and needs no exception to the console's network policy.
fn metadata_credits() -> Element {
    use std::fmt::Write;
    let mut logo = String::from("data:image/svg+xml,");
    for b in include_bytes!("../../../../design/assets/credits/tmdb.svg") {
        let _ = write!(&mut logo, "%{b:02X}");
    }
    rsx! {
        section {
            h3 { "Metadata credits" }
            img { src: logo, alt: "The Movie Database", width: "124" }
            p { "This product uses the TMDB API but is not endorsed or certified by TMDB." }
        }
    }
}
