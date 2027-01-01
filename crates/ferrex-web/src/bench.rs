//! The desk in this browser, and what it asks the browser to do.

use crate::{
    look,
    pages::settings,
    seam::Panes,
    sign_in::{self, State},
    web,
};
use dioxus::{core::spawn_forever, prelude::*};
use ferrex_console::{
    ask::Request,
    browser::Person,
    desk::{Desk, Effect, Message, Place},
    page::Page,
};

/// Everything that is drawn. It lives as long as the page, so that an answer
/// always finds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bench {
    /// Who is here.
    pub state: Signal<State>,
    /// Self-service is available even without console permissions.
    pub security: Signal<bool>,
    /// A change is issuing one-time codes, or they still need to be saved.
    pub keeping_codes: Signal<bool>,
    /// Which visit this is. Whoever comes or goes begins the next one.
    pub visit: Signal<u32>,
    /// What the server told, and what is open.
    pub desk: Signal<Desk>,
    /// How large the panes are in this browser.
    pub panes: Signal<Panes>,
    /// Whether the log is open below every page.
    pub log: Signal<bool>,
    /// Whether somebody is being signed out.
    pub leaving: Signal<bool>,
}

impl Bench {
    /// What this browser remembers, and nobody signed in yet.
    pub fn new() -> Self {
        Self {
            state: Signal::new(State::Unknown),
            security: Signal::new(false),
            keeping_codes: Signal::new(false),
            visit: Signal::new(0),
            desk: Signal::new(Desk::default()),
            panes: Signal::new(Panes::recall()),
            log: Signal::new(web::recall("log").is_some()),
            leaving: Signal::new(false),
        }
    }

    /// Asks who is signed in here.
    pub async fn look(self) {
        if let Some(state) = self.wait(sign_in::look()).await {
            self.welcome(state);
        }
    }

    /// Waits for an answer. It is worth nothing if somebody came or went
    /// meanwhile, and an answer can take minutes on a bad connection.
    pub async fn wait<T>(self, answer: impl Future<Output = T>) -> Option<T> {
        let visit = *self.visit.peek();
        let answer = answer.await;
        (*self.visit.peek() == visit).then_some(answer)
    }

    /// Somebody came or went. Everybody gets a desk of their own.
    pub fn welcome(mut self, state: State) {
        if *self.state.peek() == state {
            return;
        }
        *self.visit.write() += 1;
        self.desk.write().console.review.markers.dismiss_edge();
        self.keeping_codes.set(false);
        if let State::In(Person { name, access }) = &state {
            look::welcome(name);
            let place = Place {
                server: web::host(),
                person: name.clone(),
            };
            let mut desk = Desk::new(place, access.clone());
            desk.console.open_log(*self.log.peek());
            self.desk.set(desk);
            self.security.set(web::place() == "security");
            if access.looks_after() && !*self.security.peek() {
                self.act(Message::Tick(web::now()));
                self.follow();
            }
        }
        self.state.set(state);
    }

    /// Opens the page that the address names. If it names none, it gets the
    /// open one, because the way back leads there as well.
    pub fn follow(mut self) {
        let security = web::place() == "security";
        // Following a different hash would unmount the only copy of the
        // recovery codes, possibly returning to a desk we just signed out.
        if *self.keeping_codes.peek() && !security {
            web::rename("security");
            return;
        }
        let returning = *self.security.peek() && !security;
        self.security.set(security);
        if security
            || matches!(&*self.state.peek(), State::In(p) if !p.access.looks_after())
        {
            self.desk.write().console.review.markers.dismiss_edge();
            return;
        }
        if returning {
            self.act(Message::Tick(web::now()));
        }
        let open = self.desk.peek().page();
        match Page::named(&web::place()) {
            None => web::rename(open.name()),
            Some(page) if page != open => self.act(Message::Open(page)),
            Some(_) => {}
        }
    }

    /// The open page, and whether a question waits on it.
    fn open(self) -> (Page, bool) {
        let desk = self.desk.peek();
        (desk.page(), desk.question.is_some())
    }

    /// Something happened.
    pub fn act(mut self, message: Message) {
        let (before, asked) = self.open();
        let effects = self.desk.write().update(message);
        let (page, asks) = self.open();
        // The way back in the browser changes the address before anybody is
        // asked whether they want to go.
        let strayed = asked && !asks && {
            let named = Page::named(&web::place());
            named.is_some_and(|named| named != page)
        };
        if !*self.security.peek() && (page != before || strayed) {
            web::go(page.name());
        }
        for effect in effects {
            self.carry_out(effect);
        }
    }

    fn carry_out(self, effect: Effect) {
        match effect {
            // Whoever pressed the button may be gone before the answer comes.
            Effect::Ask(request) => {
                spawn_forever(self.ask(request));
            }
            Effect::Save(file) => web::download(&file.path, &file.name),
            Effect::Bring(path) => {
                let chosen = web::choose(".tar");
                let brought = async move {
                    let file = chosen.await?;
                    Some(web::bring(&path, &file).await)
                };
                spawn_forever(async move {
                    if let Some(answer) = self.wait(brought).await {
                        self.act(Message::Brought(answer));
                    }
                });
            }
            Effect::Copy(text) => {
                let mut desk = self.desk;
                spawn_forever(async move {
                    let copied = web::copy(&text).await;
                    let said = if copied {
                        "Copied"
                    } else {
                        "The browser did not copy it. Select the text and \
                         copy it yourself."
                    };
                    desk.write().console.tell(said.into(), !copied);
                });
            }
            Effect::Show(key) => {
                spawn_forever(web::lead_into(settings::place(&key)));
            }
            Effect::Reveal(part) => {
                spawn_forever(web::reveal(part));
            }
            // There is nothing else here that somebody could go back to.
            Effect::Leave => {
                spawn_forever(self.leave());
            }
            // The page asks for its pictures itself, and its links open by
            // themselves.
            Effect::Picture(_) | Effect::Browse(_) => {}
        }
    }

    async fn ask(self, request: Request) {
        let Some(answer) = self.wait(web::ask(&request)).await else {
            return;
        };
        if !matches!(answer, Ok((401, _))) {
            self.act(Message::Answered(request.ask, answer));
            return;
        }
        // Keep completed replies for any desk the person comes back to.
        // A stale refusal must not dismiss a one-time recovery-code display.
        if *self.security.peek() {
            return;
        }
        // All accounts may be gone. Several requests may notice that at once,
        // and somebody may be back before the last one does.
        if let Some(state) = self.wait(sign_in::nobody()).await
            && !*self.security.peek()
        {
            self.welcome(state);
        }
    }

    /// Signs out of this browser.
    async fn leave(mut self) {
        if *self.leaving.peek() {
            return;
        }
        self.leaving.set(true);
        let left = self.wait(sign_in::leave()).await;
        self.leaving.set(false);
        match left {
            None => {}
            Some(Ok(())) => self.welcome(State::Out),
            Some(Err(trouble)) => {
                let why = trouble.message;
                let text = format!("You are still signed in. {why}.");
                self.desk.write().console.tell(text, true);
            }
        }
    }

    /// Opens or closes the log below every page.
    pub fn flip_log(mut self) {
        let open = !*self.log.peek();
        self.log.set(open);
        self.desk.write().console.open_log(open);
        if open {
            web::remember("log", "open");
        } else {
            web::forget("log");
        }
    }
}
