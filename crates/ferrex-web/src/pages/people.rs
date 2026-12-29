//! Everybody with an account: what they may do and see, and their devices.

use super::{Parts, device};
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, entry, facts, footer, segments, sign, statement,
        switch,
    },
    seam::{Seam, details as details_seam},
};
use dioxus::prelude::*;
use ferrex_console::{
    capital,
    desk::{Message, Subject},
    people::{Account, Device, Draft, Edit, People},
    question::Question,
    rights::{Held, Rights},
};

const DETAILS: Seam = details_seam("people.details");
const PASSWORD: &str = "account-password";

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let Some(all) = &desk.console.people else {
        return Parts::waiting();
    };
    let clock = desk.console.clock();
    let add = action("Add a person").sign("plus");
    let add = add.on_press(Message::WriteAccount(None)).view(bench);
    let rows = all.accounts.iter().map(|one| {
        let subject = Subject::Account(one.id);
        let seen = one.seen_at.as_ref();
        let seen =
            seen.map_or("Never here".into(), |at| capital(&clock.ago(at)));
        let you = if one.you { " (you)" } else { "" };
        entry(format!("{}{you}", one.name))
            .sign("user")
            .detail(one.detail(all), if one.active { "dim" } else { "warn" })
            .aside(all.sees(one), seen)
            .selected(desk.is_subject(&subject))
            .on_press(Message::Look(subject))
            .view(bench)
    });
    let main = rsx! {
        {statement(&all.summary(clock), None, Some(add))}
        div { class: "scroll", {rows} }
    };
    let mut accounts = all.accounts.iter();
    let chosen =
        accounts.find(|one| desk.is_subject(&Subject::Account(one.id)));
    let details = match &desk.account {
        Some(draft) => Some(form(bench, all, draft)),
        None => chosen.map(|one| explained(bench, all, one)),
    };
    Parts::new(main).details(DETAILS, details)
}

fn explained(bench: Bench, all: &People, one: &Account) -> Element {
    let desk = bench.desk.read();
    let clock = desk.console.clock();
    let devices = one.devices.iter().map(|used| {
        let ask = Question::RemoveDevice {
            account: one.id,
            id: used.id,
            name: used.name.clone(),
        };
        let busy = desk.console.is_busy(&ask.about());
        owned(bench, used, &used.seen(clock), busy, ask)
    });
    let rights = one.rights(all);
    // An older server does not tell.
    let told = rights != Rights::default();
    let rights = rights_of(bench, rights, explained_right);
    let (id, name) = (one.id, one.name.clone());
    let remove = Question::RemoveAccount {
        id,
        name: name.clone(),
    };
    let leave = Question::SignOut { id, name };
    let busy = desk.console.is_busy(&leave.about());
    let actions = [
        action("Delete").danger().on_press(Message::Ask(remove)),
        action("Sign out").busy(busy).on_press(Message::Ask(leave)),
        action("Change").on_press(Message::WriteAccount(Some(id))),
    ];
    rsx! {
        {bar(&one.name, "", vec![])}
        div { class: "scroll",
            {facts(all.facts(one, clock))}
            if told {
                section { class: "why rights", h3 { "Rights" } {rights} }
            }
            section { class: "why devices",
                h3 { "Devices" }
                if one.devices.is_empty() {
                    p { "They are not signed in anywhere." }
                }
                {devices}
                if let Some(more) = one.not_listed() {
                    p { "{more}" }
                }
            }
        }
        {footer(bench, actions)}
    }
}

/// What somebody may do: what was decided for them alone, and the rest once
/// somebody wants to see it. `row` draws a right.
fn rights_of(
    bench: Bench,
    rights: Rights<'_>,
    row: impl Fn(Held<'_>) -> Element,
) -> Element {
    let open = bench.desk.read().all_rights;
    let more = rights.more(open).map(|word| {
        let more = action(word).on_press(Message::AllRights(!open));
        rsx! { div { class: "all-rights", {more.view(bench)} } }
    });
    let own = rights.own.into_iter().map(&row);
    let others = rights.others.into_iter().filter(|_| open);
    let others = others.map(|(group, some)| {
        let some = some.into_iter().map(&row);
        rsx! { div { key: "{group}", h4 { "{group}" } {some} } }
    });
    rsx! {
        if let Some(said) = &rights.said { p { class: "dim", "{said}" } }
        {own}
        {more}
        {others}
    }
}

/// Whether somebody may do something, and why.
fn explained_right(held: Held<'_>) -> Element {
    let Held {
        right,
        allowed,
        why,
        ..
    } = held;
    rsx! {
        div {
            key: "{right.name}",
            class: "device",
            class: if allowed { "may" },
            title: "{right.help}",
            {sign(if allowed { "check" } else { "x" })}
            div { b { "{right.title}" } p { class: "dim", "{why}" } }
        }
    }
}

/// A right, and what is decided about it for one person.
fn choose_right(bench: Bench, held: Held<'_>) -> Element {
    let edit = move |edit| bench.act(Message::EditAccount(edit));
    let choices = bench.desk.read().choices(&held);
    if choices.len() < 2 {
        return explained_right(held);
    }
    let right = held.right;
    let (name, choice) = (right.name.clone(), held.choice());
    let choices = choices
        .into_iter()
        .map(|(choice, word)| (choice, word.to_owned()));
    let choices = segments(choices, &choice, false, move |choice| {
        edit(Edit::Right(name.clone(), choice));
    });
    let reason = held.exception.map(|one| {
        let field = Field {
            id: format!("why-{}", right.name.replace([':', '_'], "-")),
            name: format!("Why: {}", right.title),
            text: one.reason.clone().unwrap_or_default(),
            placeholder: "Why, for whoever looks later".into(),
            ..Field::default()
        };
        let name = right.name.clone();
        let save: Box<dyn Fn()> =
            Box::new(move || bench.act(Message::SaveAccount));
        let typed = move |why| edit(Edit::Reason(name.clone(), why));
        field.view(typed, Some(save), None)
    });
    rsx! {
        div {
            key: "{right.name}",
            class: "right-choice",
            role: "group",
            "aria-label": "{right.title}",
            b { "{right.title}" }
            p { class: "dim", "{right.help}" }
            {choices}
            if let Some(reason) = reason {
                {reason}
            } else {
                p { class: "dim", "{held.why}" }
            }
        }
    }
}

fn owned(
    bench: Bench,
    used: &Device,
    seen: &str,
    busy: bool,
    ask: Question,
) -> Element {
    let name = device(Some(&used.name), used.platform.as_deref());
    let leave = action("Sign out").quiet().busy(busy);
    let leave = leave.on_press(Message::Ask(ask)).view(bench);
    rsx! {
        div { key: "{used.id}", class: "device",
            {sign(name)}
            div {
                b { "{used.name}" }
                p { class: "dim", "{seen}" }
                if let Some(place) = used.place() {
                    p { class: "dim", "{place}" }
                }
            }
            {leave}
        }
    }
}

/// A new account, or one that somebody changes.
fn form(bench: Bench, all: &People, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let new = draft.id.is_none();
    let decides = desk.may_decide();
    let text = |id: &str, name: &str, text: &str| Field {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        ..Field::default()
    };
    let save = || -> Option<Box<dyn Fn()>> {
        Some(Box::new(move || bench.act(Message::SaveAccount)))
    };
    let edit = move |edit| bench.act(Message::EditAccount(edit));
    let name = desk.may_edit(&Edit::Name(String::new())).then(|| {
        let field = text("account-name", "Name", &draft.name);
        field.view(move |text| edit(Edit::Name(text)), save(), None)
    });
    let username = new.then(|| {
        let field = text("account-username", "Signs in as", &draft.username);
        field.view(move |text| edit(Edit::Username(text)), save(), None)
    });
    let password = desk.may_edit(&Edit::Password(String::new())).then(|| {
        let field = Field {
            secret: true,
            shown: desk.revealed.as_deref() == Some(PASSWORD),
            placeholder: if new { "" } else { "Stays as it is" }.into(),
            ..text(PASSWORD, "Password", &draft.password)
        };
        field.view(move |text| edit(Edit::Password(text)), save(), None)
    });
    let roles = all.roles.iter().map(|role| {
        let (id, on) = (role.id, draft.roles.contains(&role.id));
        let explained = all.explained(role).filter(|_| on);
        let off = !desk.may_edit(&Edit::Role(id, !on));
        let name =
            choose(&role.title(), on, off, move |on| edit(Edit::Role(id, on)));
        rsx! {
            div { key: "{id}",
                {name}
                if let Some(words) = explained {
                    p { class: "dim explained", "{words}" }
                }
            }
        }
    });
    let rights =
        rights_of(bench, draft.rights(all), |held| choose_right(bench, held));
    let some = draft.libraries.iter().flat_map(|some| {
        all.libraries.iter().map(move |library| {
            let (id, on) = (library.id, some.contains(&library.id));
            choose(&library.name, on, false, move |on| {
                edit(Edit::Library(id, on));
            })
        })
    });
    let everything =
        choose("Everything", draft.libraries.is_none(), false, move |on| {
            edit(Edit::Everything(on));
        });
    let active = desk.may_edit(&Edit::Active(!draft.active)).then(|| {
        choose("Sign in", draft.active, false, move |on| {
            edit(Edit::Active(on));
        })
    });
    let wrong = crate::controls::guidance(
        draft
            .wrong
            .as_ref()
            .map(|why| format!("Not saved yet. {why}.")),
    );
    // What else happens has to be there before somebody saves it.
    let besides = |words: Option<&'static str>| {
        rsx! { p { class: "besides", role: "status", {words.unwrap_or_default()} } }
    };
    let actions = [
        action("Cancel").on_press(Message::Close),
        action("Save")
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveAccount),
    ];
    rsx! {
        {bar(&draft.title(), "", vec![])}
        div {
            class: "scroll form",
            "aria-busy": "{draft.sending}",
            if let Some(name) = name {
                label { r#for: "account-name", "Name" }
                {name}
            }
            if let Some(username) = username {
                label { r#for: "account-username", "Signs in as" }
                {username}
            }
            if let Some(password) = password {
                label { r#for: PASSWORD, "Password" }
                {password}
                if !new { {besides(draft.after_password())} }
            }
            if decides {
                h3 { "They are" }
                {roles}
                h3 { "They see" }
                {everything}
                {some}
            } else if new {
                p { class: "dim", "{all.ordinary()}" }
            }
            if decides || active.is_some() {
                h3 { "They may" }
                {active}
                if !new { {besides(draft.after_switching_off())} }
            }
            if decides { {rights} }
        }
        {wrong}
        {footer(bench, actions)}
    }
}

/// A name with a switch at its end.
fn choose(
    name: &str,
    on: bool,
    off: bool,
    turn: impl Fn(bool) + 'static,
) -> Element {
    rsx! {
        div { key: "{name}", class: "choose",
            span { "{name}" }
            {switch(name, on, off, turn)}
        }
    }
}
