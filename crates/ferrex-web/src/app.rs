//! Whether somebody is signed in decides what is shown.

use crate::{
    bench::Bench,
    controls::loading,
    frame::Frame,
    look,
    sign_in::{SignIn, State},
    web,
};
use dioxus::{core::spawn_forever, prelude::*};
use ferrex_console::desk::Message;

/// The seconds until the page asks again how it should look.
const LOOK_AGAIN: u32 = 60;

/// Everything.
#[component]
pub fn App() -> Element {
    let bench = use_context_provider(Bench::new);
    let is_here = move || matches!(&*bench.state.peek(), State::In(_));
    use_hook(look::recall);
    use_hook(web::follow_the_keyboard);
    use_hook(|| {
        web::ask_before_closing(move || {
            *bench.keeping_codes.peek()
                || (is_here() && bench.desk.peek().has_drafts())
        });
    });
    use_future(move || bench.look());
    // Time goes on while somebody can see it.
    use_future(move || async move {
        loop {
            let at_desk = matches!(&*bench.state.peek(), State::In(person) if person.access.looks_after());
            if at_desk && !*bench.security.peek() && web::is_visible() {
                bench.act(Message::Tick(web::now()));
            }
            web::sleep(1_000).await;
        }
    });
    // Another person has other colors, and everybody can choose new ones in
    // the desktop app. Time does not wait for the answer, which may never come.
    use_future(move || async move {
        let (mut visit, mut wait) = (None, 0);
        loop {
            let now = Some(*bench.visit.peek());
            let due = now != visit || wait == 0;
            if due && is_here() && web::is_visible() {
                spawn_forever(look::follow(bench));
                (visit, wait) = (now, LOOK_AGAIN);
            }
            web::sleep(1_000).await;
            wait = wait.saturating_sub(1);
        }
    });
    // The server may only just start. Time does not wait for these looks,
    // because one of them may never get an answer.
    use_future(move || async move {
        loop {
            web::sleep(3_000).await;
            let is_lost = *bench.state.peek() == State::Lost;
            if is_lost && web::is_visible() {
                bench.look().await;
            }
        }
    });
    // The address names the page, so the way back works as everywhere else.
    use_future(move || async move {
        loop {
            web::moved().await;
            if is_here() {
                bench.follow();
            }
        }
    });
    match bench.state.read().clone() {
        State::Unknown => rsx! {
            main { class: "alone", {loading("Asking the server")} }
        },
        State::In(person)
            if person.access.looks_after() && !*bench.security.read() =>
        {
            rsx! { Frame {} }
        }
        State::In(person) => rsx! {
            crate::security::Account { name: person.name, console: person.access.looks_after() }
        },
        away => rsx! { SignIn { away } },
    }
}
