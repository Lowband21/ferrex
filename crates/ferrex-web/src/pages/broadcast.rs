//! Source and disk administration. Submitted addresses never come back.
use super::Parts;
use crate::{
    bench::Bench,
    controls::{Field, action, switch},
};
use dioxus::prelude::*;
use ferrex_console::{
    broadcast::{Action, Field as Setting, Line},
    desk::Message,
};

pub(super) fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let busy = desk.broadcast.busy();
    let rows = desk.broadcast.lines().into_iter().enumerate().map(|(i, row)| {
        match row {
            Line::Heading(words) => rsx! { h3 { key: "heading-{i}", "{words}" } },
            Line::Summary(values) => rsx! {
                dl {key:"summary-{i}",class:"broadcast-summary",
                    for (label, value) in values {
                        dt { "{label}" }
                        dd { "{value}" }
                    }
                }
            },
            Line::Note(words) => rsx! {
                p { key: "note-{i}", class: "dim", role: if busy { "status" }, "{words}" }
            },
            Line::Problem(words) => rsx! {
                p { key: "problem-{i}", class: "problem", role: "status", "{words}" }
            },
            Line::Buttons(list) => {
                let items = list.into_iter().map(|button| {
                    let control = action(button.title).off(button.disabled);
                    let control = if button.danger {
                        control.danger()
                    } else if button.lead {
                        control.lead()
                    } else {
                        control
                    };
                    control.on_press(Message::Broadcast(button.action)).view(bench)
                });
                rsx! { div { key: "actions-{i}", class: "broadcast-actions", {items} } }
            }
            Line::Switch(name, on, edit) => {
                let control = switch(&name, on, false, move |_| {
                    bench.act(Message::Broadcast(edit.clone()))
                });
                rsx! {
                    div { key: "toggle-{i}", class: "broadcast-toggle",
                        span { "{name}" }
                        {control}
                    }
                }
            }
            Line::Input(form, key) => {
                let id = format!("live-{key:?}");
                let name = key.label();
                let wrong = form.field_problem(key);
                let field = Field {
                    id: id.clone(),
                    name: name.to_owned(),
                    text: form.get(key).to_owned(),
                    placeholder: form.hint(key).to_owned(),
                    secret: key.secret(),
                    shown: desk.revealed.as_deref() == Some(id.as_str()),
                    numeric: key.numeric(),
                    validates: wrong.is_some(),
                    wrong: wrong.map(str::to_owned),
                    ..Field::default()
                };
                let submit = (key == Setting::Channel).then(|| {
                    Box::new(move || bench.act(Message::Broadcast(Action::Find))) as Box<dyn Fn()>
                });
                let field = field.view(
                    move |text| bench.act(Message::Broadcast(Action::Input(key, text))),
                    submit,
                    None,
                );
                rsx! {
                    div { key: "{id}", class: "connection-blank",
                        label { r#for: "{id}", "{name}" }
                        {field}
                    }
                }
            }
        }
    });
    Parts::new(rsx! {
        div { class: "scroll form",
            div { class: "broadcast-form", {rows} }
        }
    })
}
