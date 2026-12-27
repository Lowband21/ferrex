//! What is asked over the channel pages, answered with the keyboard.
use super::{
    ChannelsMessage as M,
    authoring::personal::{self, model},
    desktop_rework_tests::{session, ticket},
    lineup::{Action, GuideAdvance, Intent},
    *,
};
use crate::testing::stage::Stage;
use iced::keyboard::{Modifiers, key::Named};

/// Somebody looks at a lineup of two titles that they saved.
fn saved() -> State {
    let mut state = State::new("http://127.0.0.1:9".into());
    state.domains.ui.state.view = ViewState::Channels;
    let channel = Uuid::new_v4();
    let mut run = session(ticket(channel, 2), 5);
    let mut last = run.lineup.entries[0].clone();
    last.occurrence_id = Uuid::new_v4();
    run.lineup.entries.push(last);
    let proposal_id = Uuid::new_v4();
    let s = &mut state.domains.ui.state.channels;
    s.definitions = vec![ChannelDefinition {
        id: channel,
        schema_version: 1,
        revision: 1,
        archived: false,
        collection_source_state: None,
        preview: ChannelPreview {
            preview_id: Uuid::new_v4(),
            schema_version: 1,
            expires_at: i64::MAX,
            content_hash: "saved".into(),
            request: ChannelPreviewRequest {
                title: "Sunday mysteries".into(),
                library_id: LibraryId(Uuid::new_v4()),
                additional_library_ids: vec![],
                source: ChannelSource::Proposal { proposal_id },
                policy: ChannelPolicy::default(),
            },
            entries: run.lineup.entries.clone(),
            warnings: vec![],
            authoring_provenance: None,
            collection_source: None,
        },
    }];
    s.mode.sessions = vec![run];
    s.selected = Some(channel);
    s.device_id = Uuid::new_v4();
    s.available = true;
    s.personal_finite = true;
    state
}

/// Makes a page ready and gives the message that asks.
type Open = fn(&mut State) -> M;
/// Whether a message does what was asked.
type Ahead = fn(&M) -> bool;

/// Each with a control of the page behind it.
const QUESTIONS: [(&str, &str, Open, Ahead); 6] = [
    (
        "Discard this draft?",
        "Keep draft & return",
        |state| {
            hear(state, M::Edit);
            M::Cancel
        },
        |m| matches!(m, M::Lineup(Action::Confirm(_, Intent::Discard))),
    ),
    (
        "Replace the saved source?",
        "Keep draft & return",
        |state| {
            hear(state, M::Edit);
            M::Lineup(Action::AskToReplace)
        },
        |m| matches!(m, M::Lineup(Action::Confirm(_, Intent::ReplaceSource))),
    ),
    (
        "Archive “Sunday mysteries”?",
        "Edit saved lineup",
        |_| M::Archive,
        |m| matches!(m, M::ConfirmArchive(_)),
    ),
    (
        "Skip the last title?",
        "Exit channel",
        |state| {
            let s = &mut state.domains.ui.state.channels;
            s.mode.mode.active_channel_id = s.selected;
            s.mode.mode.device_id = Some(s.device_id);
            s.mode.sessions[0].lineup.entries.truncate(1);
            let last = s.guide_delivery().expect("it plays here");
            M::GuideNext(GuideAdvance::Request(last))
        },
        |m| matches!(m, M::GuideNext(GuideAdvance::Finish(_))),
    ),
    (
        "Discard upcoming changes?",
        "Refresh",
        |state| {
            hear(state, M::BeginTailEdit);
            hear(state, M::TailRemove(0));
            M::TailDiscardPrompt(true)
        },
        |m| match m {
            M::UpcomingAction(_, m) => matches!(**m, M::DiscardTail),
            _ => false,
        },
    ),
    (
        "Discard this draft?",
        "Edit schedule",
        |state| {
            let s = &mut state.domains.ui.state.channels;
            s.personal_finite = false;
            let draft = model::Draft::new();
            s.personal.presentation.route = model::Route::Sources(draft.id);
            s.personal.draft = Some(draft);
            M::Personal(personal::Message::AskDiscard(true))
        },
        |m| match m {
            M::Personal(m) => {
                matches!(m, personal::Message::DiscardConfirmed { .. })
            }
            _ => false,
        },
    ),
];

/// Does what the app does when it hears this.
fn hear(state: &mut State, message: M) {
    if let M::Personal(message) = message {
        // The app would first ask whose channels these are.
        let personal = &mut state.domains.ui.state.channels.personal;
        personal::update(personal, message);
    } else {
        drop(update(state, message));
    }
}

fn press(stage: &mut Stage, state: &State, key: Named) -> Vec<M> {
    let said = stage.key(view(state), key, Modifiers::empty());
    let said = said.into_iter().map(|one| match one {
        UiMessage::Channels(one) => one,
        other => panic!("a question says {other:?}"),
    });
    said.collect()
}

#[tokio::test]
async fn a_question_starts_on_what_changes_nothing_and_covers_its_page() {
    for (title, behind, open, ahead) in QUESTIONS {
        let mut state = saved();
        let mut stage = Stage::new(1000.0, 700.0);
        let ask = open(&mut state);
        stage.wait(view(&state), 16);
        let place = stage.find(view(&state), behind).expect(behind);
        for key in [Named::Enter, Named::Escape] {
            hear(&mut state, ask.clone());
            stage.wait(view(&state), 16);
            assert!(stage.find(view(&state), title).is_some(), "{title}");
            stage.point(view(&state), place.center_x(), place.center_y());
            stage.press(view(&state));
            assert!(stage.release(view(&state)).is_empty(), "{title}");
            let said = press(&mut stage, &state, key);
            let [keep] = <[M; 1]>::try_from(said).expect(title);
            hear(&mut state, keep);
            stage.wait(view(&state), 16);
            assert_eq!(stage.find(view(&state), title), None);
            assert_eq!(stage.find(view(&state), behind), Some(place));
        }
        hear(&mut state, ask);
        stage.wait(view(&state), 16);
        assert!(press(&mut stage, &state, Named::ArrowRight).is_empty());
        let said = press(&mut stage, &state, Named::Enter);
        assert!(
            matches!(&said[..], [one] if ahead(one)),
            "{title}: {said:?}"
        );
    }
}

#[tokio::test]
async fn a_question_about_a_lineup_that_changed_can_still_be_closed() {
    let mut state = saved();
    let mut stage = Stage::new(1000.0, 700.0);
    let there = |stage: &mut Stage, state: &State| {
        ["Cancel", "Close"].map(|word| stage.find(view(state), word).is_some())
    };
    hear(&mut state, M::Archive);
    stage.wait(view(&state), 16);
    assert_eq!(there(&mut stage, &state), [true, false]);
    press(&mut stage, &state, Named::ArrowRight);
    // The button with the keyboard goes away.
    state.domains.ui.state.channels.definitions[0].revision += 1;
    stage.wait(view(&state), 16);
    assert_eq!(there(&mut stage, &state), [false, true]);
    let said = press(&mut stage, &state, Named::Enter);
    assert!(matches!(said[..], [M::Lineup(Action::Keep)]), "{said:?}");
}
