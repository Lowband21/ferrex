//! Whether somebody is signed in decides what is shown.

use crate::{
    bench::Bench,
    controls::loading,
    frame::Frame,
    sign_in::{SignIn, State},
    web,
};
use dioxus::prelude::*;
use ferrex_console::desk::Message;

/// Everything.
#[component]
pub fn App() -> Element {
    let bench = use_context_provider(Bench::new);
    use_hook(web::listen_for_search);
    use_hook(|| {
        web::ask_before_closing(move || {
            let is_here = matches!(&*bench.state.peek(), State::In(_));
            is_here && bench.desk.peek().has_drafts()
        });
    });
    use_future(move || bench.look());
    // Time goes on while somebody can see it.
    use_future(move || async move {
        loop {
            let state = bench.state.peek().clone();
            let mut pause = 1_000;
            match state {
                State::In(_) if web::is_visible() => {
                    bench.act(Message::Tick(web::now()));
                }
                // The server may only just start.
                State::Lost if web::is_visible() => {
                    bench.look().await;
                    pause = 3_000;
                }
                _ => {}
            }
            web::sleep(pause).await;
        }
    });
    // The address names the page, so the way back works as everywhere else.
    use_future(move || async move {
        loop {
            web::moved().await;
            bench.follow();
        }
    });
    match bench.state.read().clone() {
        State::Unknown => rsx! {
            main { class: "alone", {loading("Asking the server")} }
        },
        State::In(person) if person.looks_after => rsx! { Frame {} },
        away => rsx! { SignIn { away } },
    }
}
