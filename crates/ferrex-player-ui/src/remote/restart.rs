//! Says that the server restarted. What plays goes on with what it has
//! loaded, so nobody has to do anything. Without a word, though, a film that
//! stalls or a party that waits looks like a fault.
use super::*;
use crate::domains::ui::feedback_ui::{ToastId, ToastNotification};
use ferrex_remote_core::party_client::PartyRestart;

/// A server is back within a minute or so. After this the page tells by
/// itself that there is no connection.
const AWAY: Duration = Duration::from_secs(120);
const BACK: Duration = Duration::from_secs(8);
/// Whoever comes back to the computer later did not miss the server.
const NEWS: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Restart {
    /// The server said so itself, and is not back yet.
    ongoing: bool,
    /// When the connection ended.
    lost: Option<Instant>,
    toast: Option<ToastId>,
}

pub(super) fn ongoing(state: &State) -> bool {
    state.remote.restart.ongoing
}

pub(super) fn lost(state: &mut State) {
    state.remote.restart.lost.get_or_insert_with(Instant::now);
}

pub(super) fn begun(state: &mut State) {
    state.remote.restart.ongoing = true;
    say(state, "The server is restarting…", AWAY);
}

/// The server answers. A screen that was in a party hears of that first.
pub(super) fn welcomed(state: &mut State, restarted: bool) {
    let restart = &mut state.remote.restart;
    let told = std::mem::take(&mut restart.ongoing);
    let news = restart.lost.take().is_none_or(|at| at.elapsed() < NEWS);
    if !restarted || !(told || news) {
        clear(state);
    } else if !party::active(state) {
        say(state, "The server restarted.", BACK);
    }
}

pub(super) fn party(state: &mut State, outcome: PartyRestart, music: bool) {
    let words = match (outcome, music) {
        (PartyRestart::Kept, false) => {
            "The server restarted. You are still watching together."
        }
        (PartyRestart::Kept, true) => {
            "The server restarted. You are still listening together."
        }
        (PartyRestart::Lost, false) => {
            "The server restarted, and that ended the watch party. This screen goes on by itself."
        }
        (PartyRestart::Lost, true) => {
            "The server restarted, and that ended group listening."
        }
    };
    say(state, words, BACK);
}

/// The party no longer waits for the server, and a restart was not the
/// reason.
pub(super) fn settled(state: &mut State) {
    if !ongoing(state) {
        clear(state);
    }
}

fn clear(state: &mut State) {
    if let Some(toast) = state.remote.restart.toast.take() {
        state.domains.ui.state.toast_manager.dismiss(toast);
    }
}

fn say(state: &mut State, words: &'static str, time: Duration) {
    clear(state);
    let notice = ToastNotification::info(words).where_it_plays();
    let toast = state.domains.ui.state.toast_manager.push(notice, time);
    state.remote.restart.toast = Some(toast);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connection::testing,
        domains::ui::{feedback_ui::alerts, windows::WindowKind},
    };
    use ferrex_remote_core::party::*;

    const BEGUN: &str = "The server is restarting…";
    const OVER: &str = "The server restarted.";

    fn device() -> DeviceKey {
        DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        }
    }

    fn wire(state: &mut State, frame: ServerFrame) {
        let received = Instant::now();
        drop(update(state, Message::Wire { frame, received }));
    }

    fn goes(state: &mut State) {
        let code = ErrorCode::ServerRestarting;
        wire(state, ServerFrame::Error { code });
        drop(update(state, Message::Disconnected));
    }

    fn comes(state: &mut State, you: DeviceKey, boot_id: Uuid) {
        drop(update(state, Message::Connected));
        let party_version = Some(party_protocol());
        wire(
            state,
            ServerFrame::Welcome {
                you,
                boot_id,
                server_us: 0,
                party_version,
            },
        );
    }

    fn said(state: &State) -> Vec<&str> {
        let toasts = &state.domains.ui.state.toast_manager.toasts;
        toasts.iter().map(|t| t.message.as_str()).collect()
    }

    #[tokio::test]
    async fn a_restart_is_told_and_a_lost_connection_is_not() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let (you, boot) = (device(), Uuid::new_v4());
        comes(&mut state, you, boot);
        assert!(said(&state).is_empty(), "nothing was there before");
        drop(update(&mut state, Message::Disconnected));
        comes(&mut state, you, boot);
        assert!(said(&state).is_empty(), "it is still the same server");

        goes(&mut state);
        assert_eq!(said(&state), [BEGUN]);
        comes(&mut state, you, Uuid::new_v4());
        assert_eq!(said(&state), [OVER]);

        // A server that was killed could not announce it.
        state.domains.ui.state.toast_manager.toasts.clear();
        drop(update(&mut state, Message::Disconnected));
        assert!(said(&state).is_empty());
        comes(&mut state, you, Uuid::new_v4());
        assert_eq!(said(&state), [OVER]);

        // Signed in as somebody else.
        state.domains.ui.state.toast_manager.toasts.clear();
        drop(update(&mut state, Message::Disconnected));
        comes(&mut state, device(), Uuid::new_v4());
        assert!(said(&state).is_empty());
    }

    #[tokio::test]
    async fn an_old_restart_is_no_news() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let you = device();
        comes(&mut state, you, Uuid::new_v4());
        drop(update(&mut state, Message::Disconnected));
        state.remote.restart.lost = Some(Instant::now() - NEWS);
        // Each failed attempt to connect ends like this as well.
        drop(update(&mut state, Message::Disconnected));
        comes(&mut state, you, Uuid::new_v4());
        assert!(said(&state).is_empty());
    }

    #[tokio::test]
    async fn it_is_told_where_the_film_plays() {
        fn shows(state: &State, window: WindowKind) -> bool {
            let page = iced::widget::Space::new().into();
            let page = alerts::compose(state, window, page);
            iced_test::Simulator::new(page).find(BEGUN).is_ok()
        }
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        comes(&mut state, device(), Uuid::new_v4());
        goes(&mut state);
        assert!(shows(&state, WindowKind::Main));
        // The controls of the native player are in a window of their own.
        let overlay = iced::window::Id::unique();
        state.windows.set(WindowKind::PlayerOverlay, overlay);
        assert!(shows(&state, WindowKind::PlayerOverlay));
        assert!(!shows(&state, WindowKind::Main));
    }

    /// What this screen asked of the party, and the identity of the request.
    fn asked(state: &State) -> Vec<(Uuid, PartyRequest)> {
        let frames = test_protocol_frames(state);
        let mut frames = frames.try_lock().unwrap();
        std::iter::from_fn(|| frames.try_recv().ok())
            .filter_map(|frame| match frame {
                ClientFrame::Intent {
                    id,
                    intent: Intent::Party { request },
                } => Some((id, request)),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_party_says_what_became_of_it() {
        for (refused, words) in [
            (
                None,
                Some("The server restarted. You are still watching together."),
            ),
            (
                Some(PartyProblem::Ended),
                Some(
                    "The server restarted, and that ended the watch party. \
                     This screen goes on by itself.",
                ),
            ),
            // The panel says why, and the server is back.
            (Some(PartyProblem::Unavailable), None),
        ] {
            let mut state = State::new("http://127.0.0.1:9".into());
            let you = device();
            comes(&mut state, you, Uuid::new_v4());
            drop(party::load_tests::enter_party(&mut state, None));
            drop(update(&mut state, Message::CloseController));
            let snapshot = party::view(&state).current.clone().unwrap();
            goes(&mut state);
            assert_eq!(said(&state), [BEGUN]);
            asked(&state);

            let boot = Uuid::new_v4();
            comes(&mut state, you, boot);
            assert_eq!(said(&state), [BEGUN], "the party is not back yet");
            let [(request, PartyRequest::Return { room, start: None })] =
                asked(&state)[..]
            else {
                panic!("the seat was not asked for")
            };
            assert_eq!(room, snapshot.room);
            let event = match refused {
                None => {
                    let mut snapshot = snapshot;
                    snapshot.timeline.clock_id = boot;
                    PartyEvent::Joined { request, snapshot }
                }
                Some(problem) => PartyEvent::Refused { request, problem },
            };
            wire(&mut state, ServerFrame::Party(event));
            assert_eq!(said(&state), words.into_iter().collect::<Vec<_>>());
            assert_eq!(party::active(&state), refused.is_none());
            assert_eq!(party::is_open(&state), words.is_none());
        }
    }
}
