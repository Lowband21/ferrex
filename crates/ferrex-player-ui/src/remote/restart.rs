//! Says what playback waits for while the server is away. Most of the time
//! that is nothing: what plays goes on with what it has loaded, and nobody
//! needs to hear of a restart. But a film that stalls or a title that does not
//! begin looks like a fault without a word.
use super::*;
use crate::domains::ui::{
    feedback_ui::{ToastId, ToastNotification},
    playback_ui,
};
use ferrex_player_playback::{PATIENCE, contract::PlaybackState};
use ferrex_remote_core::party_client::PartyRestart;

const ENDED: Duration = Duration::from_secs(8);
/// Something plays again after a shorter stop than this before anyone wonders.
const SHORT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Restart {
    /// When the server said so itself. It is not back yet.
    announced: Option<Instant>,
    wait: Option<Wait>,
    toast: Option<ToastId>,
}

/// Playback on this screen waits for the server.
#[derive(Clone, Copy)]
struct Wait {
    since: Instant,
    /// What the viewer was told about it. They may have closed it.
    told: Option<&'static str>,
}

/// The server said that it restarts, and is not back yet.
pub(crate) fn ongoing(state: &State) -> bool {
    let announced = state.remote.restart.announced;
    announced.is_some_and(|at| at.elapsed() < PATIENCE)
}

pub(super) fn begun(state: &mut State) {
    state.remote.restart.announced = Some(Instant::now());
}

pub(super) fn welcomed(state: &mut State) {
    state.remote.restart.announced = None;
}

/// A party that goes on needs no word. One that ended does.
pub(super) fn party(state: &mut State, outcome: PartyRestart, music: bool) {
    let words = match (outcome, music) {
        (PartyRestart::Kept, _) => return,
        (PartyRestart::Lost, false) => {
            "The server restarted, and that ended the watch party. This screen goes on by itself."
        }
        (PartyRestart::Lost, true) => {
            "The server restarted, and that ended group listening."
        }
    };
    say(state, words, ENDED);
}

/// Playback on this screen has stopped, or cannot begin. A viewer who paused
/// it waits for nothing.
pub(super) fn stands_still(state: &State) -> bool {
    let player = &state.domains.player.state;
    playback_ui::waits(state)
        || player.is_loading_video
        || player.is_resolving_stream_url
        || player.playback_snapshot().is_some_and(|now| {
            matches!(
                now.state,
                PlaybackState::Loading
                    | PlaybackState::Buffering
                    | PlaybackState::Seeking
            )
        })
}

/// What playback would have to wait for.
fn reason(state: &State) -> Option<&'static str> {
    if ongoing(state) {
        Some("The server is restarting…")
    } else if state.connection.away() || state.ordinary_playback.server_away() {
        Some("Waiting for the server…")
    } else {
        None
    }
}

/// Follows what plays here, after every update.
pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some(words) = reason(state).filter(|_| stands_still(state)) else {
        state.remote.restart.wait = None;
        if let Some(toast) = state.remote.restart.toast.take() {
            state.domains.ui.state.toast_manager.dismiss(toast);
        }
        return Task::none();
    };
    let now = Instant::now();
    let Some(wait) = &mut state.remote.restart.wait else {
        state.remote.restart.wait = Some(Wait {
            since: now,
            told: None,
        });
        return Task::perform(
            async { tokio::time::sleep(SHORT).await },
            |()| DomainMessage::NoOp,
        );
    };
    if now.saturating_duration_since(wait.since) < SHORT
        || wait.told == Some(words)
    {
        return Task::none();
    }
    wait.told = Some(words);
    if let Some(toast) = state.remote.restart.toast.take() {
        state.domains.ui.state.toast_manager.dismiss(toast);
    }
    state.remote.restart.toast = Some(say(state, words, PATIENCE));
    Task::none()
}

fn say(state: &mut State, words: &'static str, time: Duration) -> ToastId {
    let notice = ToastNotification::info(words).where_it_plays();
    state.domains.ui.state.toast_manager.push(notice, time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connection::testing,
        domains::ui::{feedback_ui::alerts, windows::WindowKind},
    };
    use ferrex_player_playback::contract::{
        PlaybackCapabilities, PlaybackSnapshot, PlaybackTarget,
    };
    use ferrex_presentation::connection_lifecycle::ConnectionFailure;
    use ferrex_remote_core::party::*;

    const RESTARTS: &str = "The server is restarting…";
    const WAITS: &str = "Waiting for the server…";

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

    /// A device that is linked to its server.
    fn linked() -> (State, DeviceKey) {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        let you = device();
        comes(&mut state, you, Uuid::new_v4());
        (state, you)
    }

    fn film(state: &mut State, now: PlaybackState) {
        let player = &mut state.domains.player.state;
        let mut film = PlaybackSnapshot::new(
            player.playback_generation,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackCapabilities::default(),
        );
        film.state = now;
        player.test_snapshot = Some(film);
    }

    /// What the viewer reads after the next update, `later` or at once.
    fn said(state: &mut State, later: bool) -> Vec<String> {
        if later && let Some(wait) = &mut state.remote.restart.wait {
            wait.since = wait.since.checked_sub(SHORT).unwrap();
        }
        drop(synchronize(state));
        let toasts = &state.domains.ui.state.toast_manager.toasts;
        toasts.iter().map(|t| t.message.clone()).collect()
    }

    #[tokio::test]
    async fn a_film_that_goes_on_needs_no_word_of_a_restart() {
        let (mut state, you) = linked();
        for now in [PlaybackState::Playing, PlaybackState::Paused] {
            film(&mut state, now);
            goes(&mut state);
            assert!(ongoing(&state));
            for _ in 0..3 {
                assert!(said(&mut state, true).is_empty(), "{now:?}");
            }
            comes(&mut state, you, Uuid::new_v4());
            assert!(!ongoing(&state));
            assert!(said(&mut state, true).is_empty(), "{now:?}");
        }
        // Nobody who only looks around waits for anything either.
        state.domains.player.state.test_snapshot = None;
        goes(&mut state);
        assert!(said(&mut state, true).is_empty());
        assert!(said(&mut state, true).is_empty());
    }

    #[tokio::test]
    async fn a_film_that_stops_says_what_it_waits_for() {
        for announced in [true, false] {
            let (mut state, _) = linked();
            film(&mut state, PlaybackState::Buffering);
            assert!(said(&mut state, true).is_empty(), "the server is there");
            let words = if announced {
                goes(&mut state);
                RESTARTS
            } else {
                // A server that is killed announces nothing.
                let lost = Err(ConnectionFailure::Network);
                drop(testing::reverify(&mut state, lost));
                assert!(state.connection.away());
                WAITS
            };
            assert!(said(&mut state, false).is_empty(), "it may go on yet");
            assert!(said(&mut state, false).is_empty());
            assert_eq!(said(&mut state, true), [words]);
            assert_eq!(said(&mut state, true), [words], "told once");

            film(&mut state, PlaybackState::Playing);
            assert!(said(&mut state, false).is_empty(), "it goes on");
            film(&mut state, PlaybackState::Buffering);
            assert!(said(&mut state, false).is_empty());
            assert_eq!(said(&mut state, true), [words]);

            // Who closed it knows by now.
            state.domains.ui.state.toast_manager.toasts.clear();
            assert!(said(&mut state, true).is_empty());
        }
    }

    #[tokio::test]
    async fn a_title_that_cannot_begin_says_so_as_well() {
        let (mut state, you) = linked();
        state.domains.player.state.is_resolving_stream_url = true;
        goes(&mut state);
        said(&mut state, false);
        assert_eq!(said(&mut state, true), [RESTARTS]);
        // The server is back, and what is left of the wait is its own.
        comes(&mut state, you, Uuid::new_v4());
        assert!(said(&mut state, true).is_empty());
    }

    #[tokio::test]
    async fn it_is_told_where_the_film_plays() {
        fn shows(state: &State, window: WindowKind) -> bool {
            let page = iced::widget::Space::new().into();
            let page = alerts::compose(state, window, page);
            iced_test::Simulator::new(page).find(RESTARTS).is_ok()
        }
        let (mut state, _) = linked();
        film(&mut state, PlaybackState::Buffering);
        goes(&mut state);
        said(&mut state, false);
        assert_eq!(said(&mut state, true), [RESTARTS]);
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
    async fn a_party_speaks_up_only_when_it_is_over() {
        for (refused, words) in [
            (None, None),
            (
                Some(PartyProblem::Ended),
                Some(
                    "The server restarted, and that ended the watch party. \
                     This screen goes on by itself.",
                ),
            ),
            // The panel says why.
            (Some(PartyProblem::Unavailable), None),
        ] {
            let mut state = State::new("http://127.0.0.1:9".into());
            let you = device();
            comes(&mut state, you, Uuid::new_v4());
            drop(party::load_tests::enter_party(&mut state, None));
            drop(update(&mut state, Message::CloseController));
            let snapshot = party::view(&state).current.clone().unwrap();
            goes(&mut state);
            asked(&state);

            let boot = Uuid::new_v4();
            comes(&mut state, you, boot);
            assert!(said(&mut state, true).is_empty(), "it is not back yet");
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
            let words: Vec<_> = words.into_iter().collect();
            assert_eq!(said(&mut state, true), words);
            assert_eq!(party::active(&state), refused.is_none());
            let shown = refused == Some(PartyProblem::Unavailable);
            assert_eq!(party::is_open(&state), shown);
        }
    }
}
