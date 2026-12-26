//! Who watches what on the server, what it converts films with, and how much
//! of that its owner allows. While it is open the page keeps itself up to date.

use super::{
    SettingsSection,
    workspace::{self, Location, Route},
};
use crate::{
    common::{
        ViewState,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::settings_ui::SettingsUiMessage,
    state::State,
};
use ferrex_core::api::{
    routes::v1::admin::playback as routes,
    types::playback::{ConversionLimits, PlaybackActivity},
};
use iced::Task;
use reqwest::Method;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};

/// What to do about a device that films are not converted with.
const HELP: &str = "https://docs.ferrexmedia.org/operator/conversion/";

#[derive(Debug, Clone)]
pub enum Message {
    /// Time to look again.
    Tick,
    Limit(ConversionLimits),
    TestAgain,
    Help,
    /// Whether a browser took the page.
    Helped(bool),
    Told(u64, Result<PlaybackActivity, String>),
}

#[derive(Debug, Default)]
pub struct Page {
    asked: Option<Asked>,
    /// Chosen before the last change was answered. The server could get two of
    /// them in the wrong order.
    next: Option<ConversionLimits>,
    /// The error on the page is that the server could not be asked. It goes
    /// away with the next answer, while one about a change stays.
    lost: bool,
}

/// The last request. What comes of an earlier one is out of date.
#[derive(Debug)]
struct Asked {
    number: u64,
    change: bool,
}

pub fn is_shown(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && workspace::location(state)
            == Location::Account {
                section: SettingsSection::Server,
                route: Route::Playback,
            }
}

fn message(message: Message) -> DomainMessage {
    let message = workspace::Message::Playback(message);
    DomainMessage::Ui(SettingsUiMessage::Workspace(message).into())
}

pub fn update(state: &mut State, action: Message) -> DomainUpdateResult {
    let shown = is_shown(state);
    let w = &mut state.domains.settings.workspace;
    let changing = w.playback.asked.as_ref().is_some_and(|one| one.change);
    let task = match action {
        Message::Told(number, answer) => {
            w.told_playback(number, answer);
            w.next_limits().map(|limits| w.set_limits(limits))
        }
        Message::Help => Some(Task::perform(browse(HELP), |opened| {
            message(Message::Helped(opened))
        })),
        Message::Helped(opened) => {
            if !opened {
                w.error = Some(format!("Open {HELP} in a browser."));
            }
            None
        }
        _ if !shown || w.busy => None,
        Message::Tick if w.playback.asked.is_none() => {
            Some(w.ask_playback(Method::GET, routes::ACTIVITY, None))
        }
        Message::Limit(limits) if changing => {
            w.show_limits(limits);
            w.playback.next = Some(limits);
            None
        }
        Message::Limit(limits) => Some(w.set_limits(limits)),
        Message::TestAgain if !changing => {
            if let Some(now) = &mut w.loaded.playback {
                now.testing = true;
            }
            Some(w.ask_playback(Method::POST, routes::TEST, None))
        }
        Message::Tick | Message::TestAgain => None,
    };
    DomainUpdateResult::task(task.unwrap_or_else(Task::none))
}

/// Opens a page in the browser, unless there is none.
async fn browse(address: &'static str) -> bool {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut command = tokio::process::Command::new(program);
    command
        .arg(address)
        // The browser has its own libraries.
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = tokio::time::timeout(Duration::from_secs(5), command.status());
    match status.await {
        // Explorer reports a failure in any case.
        Ok(Ok(status)) => status.success() || cfg!(windows),
        Ok(Err(_)) => false,
        // It is the browser itself.
        Err(_) => true,
    }
}

impl workspace::Workspace {
    fn ask_playback(
        &mut self,
        method: Method,
        path: &'static str,
        body: Option<Value>,
    ) -> Task<DomainMessage> {
        let Some(session) = self.session.clone() else {
            return Task::none();
        };
        let number = workspace::next_request();
        let change = method != Method::GET;
        self.playback.asked = Some(Asked { number, change });
        let ask = async move {
            let answer = session.request(method, path, body).await;
            answer.map_err(|error| error.message)
        };
        Task::perform(ask, move |answer| message(Message::Told(number, answer)))
    }

    fn show_limits(&mut self, limits: ConversionLimits) {
        if let Some(now) = &mut self.loaded.playback {
            now.limits = limits;
        }
    }

    fn set_limits(&mut self, limits: ConversionLimits) -> Task<DomainMessage> {
        self.show_limits(limits);
        self.ask_playback(Method::PUT, routes::LIMITS, Some(json!(limits)))
    }

    /// What was chosen meanwhile, once the last change is answered.
    fn next_limits(&mut self) -> Option<ConversionLimits> {
        let page = &mut self.playback;
        page.next.take_if(|_| page.asked.is_none())
    }

    fn told_playback(
        &mut self,
        number: u64,
        answer: Result<PlaybackActivity, String>,
    ) {
        let page = &mut self.playback;
        let Some(asked) = page.asked.take_if(|one| one.number == number) else {
            return;
        };
        match answer {
            Ok(now) => {
                self.loaded.playback = Some(now);
                if asked.change || page.lost {
                    self.error = None;
                }
                page.lost = false;
            }
            Err(error) => {
                self.error = Some(error);
                page.lost = !asked.change;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::settings::workspace::Workspace;

    #[test]
    fn only_the_last_answer_counts_and_a_refusal_stays_on_the_page() {
        let now = |films| PlaybackActivity {
            watching: vec![],
            conversions: films,
            room: 4,
            converters: vec![],
            testing: false,
            limits: ConversionLimits::default(),
        };
        let mut w = Workspace::default();
        let mut ask = |w: &mut Workspace, number, change| {
            w.playback.asked = Some(Asked { number, change });
        };
        let films = |w: &Workspace| {
            w.loaded.playback.as_ref().map(|now| now.conversions)
        };
        ask(&mut w, 1, false);
        w.told_playback(1, Err("Connection interrupted.".into()));
        assert!(w.error.is_some());
        ask(&mut w, 2, false);
        w.told_playback(2, Ok(now(1)));
        assert_eq!((films(&w), &w.error), (Some(1), &None));

        // The owner changes something while the page looks again.
        ask(&mut w, 3, false);
        ask(&mut w, 4, true);
        // And something else before that is answered.
        let off = ConversionLimits {
            convert: false,
            ..ConversionLimits::default()
        };
        w.playback.next = Some(off);
        w.told_playback(3, Ok(now(2)));
        assert_eq!((films(&w), w.next_limits()), (Some(1), None));
        w.told_playback(4, Err("Not allowed.".into()));
        assert_eq!(w.next_limits(), Some(off));
        assert_eq!(w.next_limits(), None);
        ask(&mut w, 5, false);
        w.told_playback(5, Ok(now(3)));
        assert_eq!(films(&w), Some(3));
        assert_eq!(w.error.as_deref(), Some("Not allowed."));
        ask(&mut w, 6, true);
        w.told_playback(6, Ok(now(3)));
        assert_eq!(w.error, None);
    }
}
