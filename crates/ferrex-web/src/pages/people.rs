//! Everybody with an account: what they may do and see, and their devices.

use super::{Parts, device};
use crate::{
    bench::Bench,
    controls::{
        Field, action, attention, bar, entry, facts, footer, sign, statement,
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
        owned(bench, used, &clock.ago(&used.seen_at), busy, ask)
    });
    let (id, name) = (one.id, one.name.clone());
    let remove = Question::RemoveAccount {
        id,
        name: name.clone(),
    };
    let leave = Question::SignOut { id, name };
    let busy = desk.console.is_busy(&leave.about());
    let actions = [
        // Nobody should lock themselves out by a slip.
        action("Delete")
            .danger()
            .on_press_maybe((!one.you).then_some(Message::Ask(remove))),
        action("Sign out").busy(busy).on_press(Message::Ask(leave)),
        action("Change").on_press(Message::WriteAccount(Some(id))),
    ];
    rsx! {
        {bar(&one.name, "", vec![])}
        div { class: "scroll",
            {facts(all.facts(one, clock))}
            section { class: "why devices",
                h3 { "Devices" }
                if one.devices.is_empty() {
                    p { "They have not signed in with an app yet." }
                }
                {devices}
            }
        }
        {footer(bench, actions)}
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
    let detail = match &used.version {
        Some(version) => format!("Seen {seen}, {version}"),
        None => format!("Seen {seen}"),
    };
    let leave = action("Sign out").quiet().busy(busy);
    let leave = leave.on_press(Message::Ask(ask)).view(bench);
    rsx! {
        div { key: "{used.id}", class: "device",
            {sign(name)}
            div { b { "{used.name}" } p { class: "dim", "{detail}" } }
            {leave}
        }
    }
}

/// A new account, or one that somebody changes.
fn form(bench: Bench, all: &People, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let new = draft.id.is_none();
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
    let name = text("account-name", "Name", &draft.name);
    let name = name.view(move |text| edit(Edit::Name(text)), save(), None);
    let username = new.then(|| {
        let field = text("account-username", "Signs in as", &draft.username);
        field.view(move |text| edit(Edit::Username(text)), save(), None)
    });
    let password = Field {
        secret: true,
        shown: desk.revealed.as_deref() == Some(PASSWORD),
        placeholder: if new { "" } else { "Stays as it is" }.into(),
        ..text(PASSWORD, "Password", &draft.password)
    };
    let password =
        password.view(move |text| edit(Edit::Password(text)), save(), None);
    let roles = all.roles.iter().map(|role| {
        let (id, on) = (role.id, draft.roles.contains(&role.id));
        choose(&role.title(), on, move |on| edit(Edit::Role(id, on)))
    });
    let some = draft.libraries.iter().flat_map(|some| {
        all.libraries.iter().map(move |library| {
            let (id, on) = (library.id, some.contains(&library.id));
            choose(&library.name, on, move |on| edit(Edit::Library(id, on)))
        })
    });
    let everything =
        choose("Everything", draft.libraries.is_none(), move |on| {
            edit(Edit::Everything(on));
        });
    let active =
        choose("Sign in", draft.active, move |on| edit(Edit::Active(on)));
    let wrong = draft.wrong.as_deref().map(|wrong| {
        attention("It is not saved yet", &format!("{wrong}."), None)
    });
    let head = match draft.id {
        None => "New account".into(),
        Some(_) => format!("Change {}", draft.name),
    };
    let actions = [
        action("Cancel").on_press(Message::Close),
        action("Save")
            .lead()
            .busy(draft.sending)
            .on_press(Message::SaveAccount),
    ];
    rsx! {
        {bar(&head, "", vec![])}
        div { class: "scroll form",
            label { r#for: "account-name", "Name" }
            {name}
            if let Some(username) = username {
                label { r#for: "account-username", "Signs in as" }
                {username}
            }
            label { r#for: PASSWORD, "Password" }
            {password}
            h3 { "They are" }
            {roles}
            h3 { "They see" }
            {everything}
            {some}
            h3 { "They may" }
            {active}
        }
        {wrong}
        {footer(bench, actions)}
    }
}

/// A name with a switch at its end.
fn choose(name: &str, on: bool, turn: impl Fn(bool) + 'static) -> Element {
    rsx! {
        div { key: "{name}", class: "choose",
            span { "{name}" }
            {switch(name, on, false, turn)}
        }
    }
}
