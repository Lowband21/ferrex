//! A new source, a change of one, and another login for one that refuses what
//! it has.

use super::{ALONG, below, head};
use crate::{
    bench::Bench,
    controls::{Field, action, bar, ink, segments, sign},
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    Mood,
    desk::Message,
    sources::draft::{ANSWER, Asked, Draft, Edit, KINDS, RETRY},
};

pub fn view(bench: Bench, draft: &Draft) -> Parts {
    let (title, note) = draft.title();
    let kinds = draft.is_new().then(|| {
        let kinds = KINDS.map(|(joins, name)| (joins, name.to_owned()));
        let turn = move |joins| {
            bench.act(match joins {
                true => Message::JoinServer,
                false => Message::WriteSource(None),
            });
        };
        segments(kinds, &draft.joins(), draft.sending, turn)
    });
    let lines = draft.asks().iter().map(|one| {
        line(bench, draft, one, Message::EditSource, Message::SaveSource)
    });
    let cancel = action("Cancel").quiet().on_press(Message::Close);
    let tries = draft.can_try().then(|| {
        let tries = action("Try it").busy(draft.trying).off(draft.sending);
        tries.on_press(Message::TrySource)
    });
    let save = action(draft.saves()).lead().busy(draft.sending);
    let save = save.off(!draft.can_save()).on_press(Message::SaveSource);
    let actions = std::iter::once(cancel).chain(tries).chain([save]);
    let main = rsx! {
        {head(bench, &title, (note, Mood::Quiet), None)}
        if let Some(kinds) = kinds { div { class: "kinds", {kinds} } }
        div { class: "scroll",
            div { class: "fields", "aria-busy": "{draft.sending}", {lines} }
            {answer(bench, draft)}
            div { class: "inline",
                {bar("Good to know", "", vec![])}
                {about(draft)}
            }
        }
        {below(bench, "", draft.note(), Mood::Quiet, actions)}
    };
    let along = rsx! {
        {bar("Good to know", "", vec![])}
        div { class: "scroll", {about(draft)} }
    };
    Parts::new(main).along(ALONG, along)
}

/// Another login, and what sends it.
pub fn again(bench: Bench, draft: &Draft) -> (Element, Element) {
    let lines = draft.asks().iter().map(|one| {
        line(bench, draft, one, Message::EditLogin, Message::SaveLogin)
    });
    let fields = rsx! {
        div { class: "fields", "aria-busy": "{draft.sending}", {lines} }
        {answer(bench, draft)}
    };
    let save = action(draft.saves()).lead().busy(draft.sending);
    let save = save.on_press(Message::SaveLogin);
    let save = below(bench, RETRY, draft.note(), Mood::Quiet, [save]);
    (fields, save)
}

/// Something to fill in, with what helps with that beside it.
fn line(
    bench: Bench,
    draft: &Draft,
    one: &Asked,
    edit: fn(Edit) -> Message,
    save: Message,
) -> Element {
    let (blank, id) = (one.blank, one.blank.id());
    let field = Field {
        id: id.into(),
        name: one.name.into(),
        text: draft.text(blank).into(),
        placeholder: draft.example(one).into(),
        secret: blank.is_secret(),
        shown: bench.desk.read().revealed.as_deref() == Some(id),
        numeric: blank.is_number(),
        ..Field::default()
    };
    let steps = blank.is_number().then(|| {
        let [less, more] = [-1, 1].map(|by| draft.step(blank, by));
        let step = move |by| {
            let one = if by > 0 { &more } else { &less };
            bench.act(edit(one.clone()));
        };
        Box::new(step) as Box<dyn Fn(i32)>
    });
    let typed = move |text| bench.act(edit(Edit(blank, text)));
    let save = Box::new(move || bench.act(save.clone()));
    let field = field.view(typed, Some(save), steps);
    rsx! {
        div { key: "{id}", class: "setting plain",
            label { class: "words", r#for: "{id}",
                b { "{one.name}" }
                if !one.help.is_empty() { span { "{one.help}" } }
            }
            div { class: "control", {field} }
        }
    }
}

/// What the server says about it: that it works, or what is wrong.
fn answer(bench: Bench, draft: &Draft) -> Element {
    let clock = *bench.desk.read().console.clock();
    let (mood, words) = match (&draft.works, &draft.wrong) {
        (Some(account), _) => (Mood::Quiet, account.say(&clock)),
        (None, Some((title, why))) => (
            Mood::Wrong,
            format!("{title}. {}.", why.trim_end_matches('.')),
        ),
        (None, None) => return rsx! { div { role: "status" } },
    };
    let is_wrong = mood == Mood::Wrong;
    let look = if is_wrong { ink(mood) } else { "" };
    rsx! {
        div {
            id: ANSWER,
            class: "answer {look}",
            role: "status",
            {sign(if is_wrong { "triangle-alert" } else { "check" })}
            span { "{words}" }
        }
    }
}

/// What is good to know about it, as headings with texts below each.
fn about(draft: &Draft) -> Element {
    let parts = draft.about().iter().map(|(title, texts)| {
        let texts = texts.iter().map(|text| rsx! { p { "{text}" } });
        rsx! {
            section { key: "{title}", class: "why", h3 { "{title}" } {texts} }
        }
    });
    rsx! { {parts} }
}
