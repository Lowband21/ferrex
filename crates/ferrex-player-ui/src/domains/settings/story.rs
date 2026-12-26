//! Account access without an open title, including after the last accessible
//! film is removed. No consent or local mirror is persisted in preferences.
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::settings_ui::SettingsUiMessage,
    state::State,
};
use ferrex_player_api::{
    catalog::story::StoryConnection, history::HistoryFailure,
};
use iced::Task;
use uuid::Uuid;

#[derive(Default)]
pub struct StateData(Option<Session>);

impl std::fmt::Debug for StateData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorySettings").finish_non_exhaustive()
    }
}

struct Session {
    id: Uuid,
    login: ContentTaskAuthority,
    connection: StoryConnection,
    phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Loading,
    Saving,
    Off,
    On,
    Confirm,
    Unsupported,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Check,
    TurnOn(Uuid),
    HideOnPause(Uuid, bool),
    Review(Uuid),
    Keep(Uuid),
    Erase(Uuid),
    Finished(Uuid, Result<bool, HistoryFailure>),
}

pub(crate) struct Panel {
    pub text: &'static str,
    pub buttons: Vec<(&'static str, &'static str, Message)>,
}

fn available(state: &State) -> bool {
    state.is_authenticated
        && state.connection.network_actions()
        && state.content_access.is_some()
        && state.connection.authority().is_some()
        && state.companion_api.story_management_allowed()
}

fn current(state: &State) -> Option<&Session> {
    state.domains.settings.story.0.as_ref().filter(|p| {
        p.login.server_url == state.server_url
            && p.login.is_current(state)
            && p.connection.current()
    })
}

pub(crate) fn panel(state: &State) -> Option<Panel> {
    use Message::*;
    if !available(state) {
        return None;
    }
    let check = ("story-check", "Check Story status", Check);
    let Some(session) = current(state) else {
        return Some(Panel {
            text: "Revisit earlier scenes and catch up across devices. Check this account’s Story setting.",
            buttons: vec![check],
        });
    };
    said(state, session.id, session.phase)
}

/// The same for a page that asks in a dialog of its own. Behind the question
/// Story is still on.
pub(crate) fn row(state: &State) -> Option<Panel> {
    match current(state).filter(|_| asked(state).is_some()) {
        Some(session) => said(state, session.id, Phase::On),
        None => panel(state),
    }
}

/// The answers to the question before Story is turned off: to keep it, and to
/// delete what it knows.
pub(crate) fn asked(state: &State) -> Option<[Message; 2]> {
    let session = current(state).filter(|_| available(state))?;
    let id = session.id;
    (session.phase == Phase::Confirm)
        .then_some([Message::Keep(id), Message::Erase(id)])
}

fn said(state: &State, id: Uuid, phase: Phase) -> Option<Panel> {
    use Message::*;
    let check = ("story-check", "Check Story status", Check);
    let (text, mut buttons) = match phase {
        Phase::Unsupported => return None,
        Phase::Loading => ("Checking Story on this server…", vec![]),
        Phase::Saving => ("Saving your Story setting…", vec![]),
        Phase::Off => (
            "Story is off. Turning it on lets this server remember the parts you watch and read their subtitles on pause or when you ask.",
            vec![("story-enable", "Turn on Story", TurnOn(id)), check],
        ),
        Phase::On => (
            "Story is on. Hiding suggestions on this device keeps your history. Open Story in the player for a recap.",
            vec![("story-review", "Turn off Story…", Review(id)), check],
        ),
        Phase::Confirm => (
            "Turn off Story and delete your played ranges, saved edits and edit progress on this server for all devices? Export any edits you want to keep first. Ordinary watch history stays intact.",
            vec![
                ("story-cancel", "Keep Story on", Keep(id)),
                ("story-erase", "Turn off Story and delete", Erase(id)),
            ],
        ),
        Phase::Failed => (
            "Could not verify your Story setting. Check again before making changes.",
            vec![check],
        ),
    };
    if matches!(phase, Phase::Off | Phase::On) {
        let hidden = state.domains.settings.playback.hide_story_on_pause;
        buttons.push((
            "story-pause",
            if hidden {
                "Show Story on pause"
            } else {
                "Hide Story on pause"
            },
            HideOnPause(id, !hidden),
        ));
    }
    Some(Panel { text, buttons })
}

pub(crate) fn message(m: Message) -> DomainMessage {
    DomainMessage::Ui(SettingsUiMessage::Story(m).into())
}

pub(crate) fn update(state: &mut State, m: Message) -> DomainUpdateResult {
    DomainUpdateResult::task(handle(state, m))
}

pub(crate) fn refresh(state: &mut State) -> Task<DomainMessage> {
    handle(state, Message::Check)
}

/// A local display preference. This path never calls the account API.
pub(crate) fn set_hidden(state: &mut State, hidden: bool) -> bool {
    use super::persistence;
    state.domains.settings.playback.hide_story_on_pause = hidden;
    state.domains.player.state.story.pause.hidden = hidden;
    let saved = persistence::save(state);
    let ok = saved.is_ok();
    persistence::record_save(
        &mut state.domains.settings.preferences.error,
        saved,
        persistence::APPLIED_NOT_SAVED,
    );
    ok
}

fn handle(state: &mut State, m: Message) -> Task<DomainMessage> {
    use Message::*;
    if !available(state) {
        state.domains.settings.story = StateData::default();
        return Task::none();
    }
    if current(state).is_none() {
        state.domains.settings.story = StateData::default();
    }
    let request = Uuid::new_v4();
    if matches!(m, Check) {
        if current(state)
            .is_some_and(|p| matches!(p.phase, Phase::Loading | Phase::Saving))
        {
            return Task::none();
        }
        let Some(login) = ContentTaskAuthority::capture(state) else {
            return Task::none();
        };
        let Ok(connection) =
            state.companion_api.story_connection(login.account_id)
        else {
            return Task::none();
        };
        state.domains.settings.story.0 = Some(Session {
            id: request,
            login,
            connection: connection.clone(),
            phase: Phase::Loading,
        });
        return Task::perform(
            async move { connection.enabled().await.map_err(|e| e.failure) },
            move |result| message(Finished(request, result)),
        );
    }
    let Some(session) = state.domains.settings.story.0.as_mut() else {
        return Task::none();
    };
    let id = session.id;
    if let HideOnPause(key, hidden) = m {
        if id == key && matches!(session.phase, Phase::On | Phase::Off) {
            session.id = request;
            set_hidden(state, hidden);
        }
        return Task::none();
    }
    // Every transition changes the action token. A second click, a queued
    // confirmation or a reply to an older request cannot alter another view.
    let next =
        match (session.phase, m) {
            (Phase::Loading | Phase::Saving, Finished(key, result))
                if key == id =>
            {
                match result {
                    Ok(true) => Phase::On,
                    Ok(false) => Phase::Off,
                    Err(
                        HistoryFailure::Missing | HistoryFailure::Unsupported,
                    ) if session.phase == Phase::Loading => Phase::Unsupported,
                    Err(_) => Phase::Failed,
                }
            }
            (Phase::On, Review(key)) if key == id => Phase::Confirm,
            (Phase::Confirm, Keep(key)) if key == id => Phase::On,
            (Phase::Off, TurnOn(key)) | (Phase::Confirm, Erase(key))
                if key == id =>
            {
                Phase::Saving
            }
            _ => return Task::none(),
        };
    session.id = request;
    session.phase = next;
    if next != Phase::Saving {
        return Task::none();
    }
    let connection = session.connection.clone();
    let enabled = matches!(m, TurnOn(_));
    Task::perform(
        async move {
            connection
                .set_enabled(enabled)
                .await
                .map(|()| enabled)
                .map_err(|e| e.failure)
        },
        move |result| message(Finished(request, result)),
    )
}

/// As if the server had just said that Story is on.
#[cfg(test)]
pub(crate) fn answer_on(state: &mut State) {
    drop(refresh(state));
    let asked = current(state).expect("the server was asked").id;
    drop(handle(state, Message::Finished(asked, Ok(true))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn story_settings_cannot_repeat_an_uncertain_write_or_expose_an_unsupported_control()
     {
        use Message::*;
        let (mut state, _, _) =
            crate::domains::player::story::tests::fixture().await;
        let id = |s: &State| current(s).unwrap().id;
        drop(refresh(&mut state));
        let read = id(&state);
        drop(handle(
            &mut state,
            Finished(read, Err(HistoryFailure::Missing)),
        ));
        assert!(panel(&state).is_none());
        drop(refresh(&mut state));
        let read = id(&state);
        drop(handle(&mut state, Finished(read, Ok(false))));
        let off = id(&state);
        drop(handle(&mut state, TurnOn(off)));
        let put = id(&state);
        drop(handle(
            &mut state,
            Finished(put, Err(HistoryFailure::Unavailable)),
        ));
        assert_eq!(panel(&state).unwrap().buttons.len(), 1);
        assert_eq!(panel(&state).unwrap().buttons[0].2, Check);
        drop(handle(&mut state, TurnOn(off)));
        assert_eq!(current(&state).unwrap().phase, Phase::Failed);
        state.server_url = "http://127.0.0.1:8".to_owned();
        assert!(current(&state).is_none());
        assert_eq!(panel(&state).unwrap().buttons[0].2, Check);
    }

    #[tokio::test]
    async fn story_settings_require_a_current_full_login_and_a_fresh_confirmation()
     {
        use Message::*;
        let (mut state, _, _) =
            crate::domains::player::story::tests::fixture().await;
        state.domains.player.state.current_media = None;
        let id = |s: &State| current(s).unwrap().id;
        drop(refresh(&mut state));
        let read = id(&state);
        drop(handle(&mut state, Finished(read, Ok(true))));
        let loaded = id(&state);
        drop(handle(&mut state, Erase(loaded)));
        assert_eq!(current(&state).unwrap().phase, Phase::On);
        assert!(asked(&state).is_none());
        let on = row(&state).unwrap().text;
        drop(handle(&mut state, Review(loaded)));
        let modal = id(&state);
        let panel = panel(&state).unwrap();
        assert_eq!(panel.buttons[0].2, Keep(modal));
        assert!(panel.text.contains("saved edits"));
        assert_eq!(asked(&state), Some([Keep(modal), Erase(modal)]));
        assert_eq!(row(&state).unwrap().text, on, "until it is confirmed");
        drop(handle(&mut state, Keep(modal)));
        let again = id(&state);
        drop(handle(&mut state, Review(again)));
        drop(handle(&mut state, Erase(modal)));
        assert_eq!(current(&state).unwrap().phase, Phase::Confirm);
        let ready = id(&state);
        drop(handle(&mut state, Erase(ready)));
        let put = id(&state);
        assert_eq!(current(&state).unwrap().phase, Phase::Saving);
        drop(handle(&mut state, Finished(read, Ok(false))));
        assert_eq!(current(&state).unwrap().phase, Phase::Saving);
        state.is_authenticated = false;
        drop(handle(&mut state, Finished(put, Ok(false))));
        assert!(state.domains.settings.story.0.is_none());
    }
}
