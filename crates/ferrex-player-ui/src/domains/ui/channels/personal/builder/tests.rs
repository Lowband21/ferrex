use super::*;
use crate::domains::ui::channels::authoring::personal::{self, tests::ready};
use ferrex_core::api::types::channels as wire;
use ferrex_model::{SeriesID, channels::ChannelProgressPolicy};

fn send_action(state: &mut PersonalState, action: Action) -> Vec<Effect> {
    personal::update(state, Message::Builder(action))
}

fn enter() -> PersonalState {
    let mut state = ready();
    state.builder_available = true;
    state.collection_lineups = true;
    let limits = state.limits.as_mut().unwrap();
    limits.source_orders.push(SourceOrder::Ordered);
    limits
        .turn_kinds
        .extend([TurnKind::EpisodeCount, TurnKind::ApproximateTime]);
    limits.processing.push(Processing::AfterSeries);
    limits.caught_up.push(CaughtUp::Repeat);
    assert!(matches!(
        send_action(&mut state, Action::Open).as_slice(),
        [Effect::Focus(_)]
    ));
    assert_eq!(state.presentation.route, Route::Builder);
    send_action(&mut state, Action::Example(0));
    state
}

fn build(
    state: &mut PersonalState,
    action: Action,
) -> (ReadKey, ChannelBuildRequest) {
    let mut effects = send_action(state, action);
    assert_eq!(effects.len(), 1);
    let Some(Effect::Read {
        key,
        request: ReadRequest::Build(request),
    }) = effects.pop()
    else {
        panic!("expected exactly one planning request")
    };
    (key, *request)
}

fn reply(
    state: &mut PersonalState,
    (key, request): (ReadKey, ChannelBuildRequest),
    suggestion: ChannelSuggestion,
) -> Vec<Effect> {
    personal::update(
        state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Built(Box::new(ChannelBuildResponse {
                request_id: request.request_id,
                suggestion,
            }))),
        },
    )
}

/// Run a scripted planning response against an already bound desktop login.
pub(crate) fn seed_collection_step(state: &mut PersonalState) {
    state.builder_available = true;
    state.collection_lineups = true;
    state.limits = enter().limits;
    send_action(state, Action::Open);
    send_action(state, Action::Example(1));
    let request = build(state, Action::Submit);
    let mut idea = theme();
    if let SourceIdea::BuildCollection { target_count, .. } = &mut idea {
        *target_count = Some(6);
    }
    reply(state, request, schedule(vec![idea]));
}

fn question() -> ChannelSuggestion {
    ChannelSuggestion::Question {
        question: "What happens after the last episode?".into(),
        choices: vec!["Wait for new releases".into(), "Play again".into()],
    }
}

fn theme() -> SourceIdea {
    SourceIdea::BuildCollection {
        title: "Crime".into(),
        prompt: "Quiet detective dramas".into(),
        target_count: None,
    }
}

fn schedule(ideas: Vec<SourceIdea>) -> ChannelSuggestion {
    ChannelSuggestion::Personal {
        title: "Two at a time".into(),
        source_order: wire::SourceOrder::Ordered,
        turn_length: wire::TurnLength::EpisodeCount { episodes: 2 },
        sources: ideas
            .into_iter()
            .map(|idea| PlannedSource {
                idea,
                collection_processing: wire::CollectionProcessing::AfterSeries,
                progress_policy: ChannelProgressPolicy::Independent,
                independent_start: Some(wire::IndependentStart::Beginning),
                caught_up: wire::CaughtUpBehavior::Repeat,
            })
            .collect(),
    }
}

fn series(name: &str) -> PickerItem {
    PickerItem {
        target: SourceTarget::Series(SeriesID(Uuid::new_v4())),
        title: name.into(),
        subtitle: None,
        series_key: None,
    }
}
fn page(
    state: &mut PersonalState,
    effects: &[Effect],
    rows: Vec<PickerItem>,
) -> Vec<Effect> {
    let [
        Effect::Read {
            key,
            request: ReadRequest::Picker { .. },
        },
    ] = effects
    else {
        panic!("expected one authorized lookup")
    };
    personal::update(
        state,
        Message::ReadCompleted {
            key: key.clone(),
            result: Ok(ReadResponse::Picker {
                items: rows,
                next_cursor: None,
                append: false,
            }),
        },
    )
}

#[tokio::test]
async fn channel_builder_desktop_controls_work_with_the_keyboard() {
    use crate::{state::State, testing::stage::Stage};
    use ferrex_player_kit::focus;
    use iced::keyboard::{Modifiers, key::Named};

    let root = State::new("http://127.0.0.1:9".into());
    let mut state = enter();
    let mut stage = Stage::new(960., 620.);
    let press = |stage: &mut Stage, state: &PersonalState, id, key| {
        stage.operate(personal::view(state, &root), focus::on::<()>(id));
        stage.key(personal::view(state, &root), key, Modifiers::empty())
    };
    let sent = press(&mut stage, &state, Action::Submit.id(), Named::Enter);
    assert!(matches!(
        sent.as_slice(),
        [Message::Builder(Action::Submit)]
    ));
    let request = build(&mut state, Action::Submit);
    let back = press(&mut stage, &state, Action::Cancel.id(), Named::Enter);
    assert!(matches!(
        back.as_slice(),
        [Message::Builder(Action::Cancel)]
    ));
    reply(&mut state, request, question());
    let edit = press(&mut stage, &state, Action::Edit.id(), Named::Enter);
    assert!(matches!(edit.as_slice(), [Message::Builder(Action::Edit)]));
    let request = build(&mut state, Action::Defaults);
    reply(&mut state, request, schedule(vec![theme()]));
    let tabs = iced::widget::Id::new("channel-builder-collection-mode");
    let choose = press(&mut stage, &state, tabs.clone(), Named::ArrowRight);
    assert!(matches!(
        choose.as_slice(),
        [Message::Builder(Action::SavedInstead)]
    ));
    let lookup = send_action(&mut state, Action::SavedInstead);
    page(&mut state, &lookup, vec![]);
    let back = press(&mut stage, &state, tabs, Named::ArrowLeft);
    assert!(matches!(
        back.as_slice(),
        [Message::Builder(Action::NewInstead)]
    ));
    send_action(&mut state, Action::NewInstead);
    let open = press(
        &mut stage,
        &state,
        Action::BuildCollection.id(),
        Named::Enter,
    );
    assert!(matches!(
        open.as_slice(),
        [Message::Builder(Action::BuildCollection)]
    ));
    assert!(state.draft.is_none() && state.writes.is_empty());
}

#[test]
fn channel_builder_turns_are_explicit_bounded_and_editable() {
    let mut state = enter();
    let first = build(&mut state, Action::Submit);
    let question_id = first.1.request_id;
    assert!(send_action(&mut state, Action::Submit).is_empty());
    assert!(matches!(
        reply(&mut state, first, question()).as_slice(),
        [Effect::Focus(_)]
    ));
    assert!(
        send_action(&mut state, Action::Choice(Uuid::new_v4(), 0)).is_empty()
    );
    let second = build(&mut state, Action::Choice(question_id, 1));
    assert_eq!(second.1.answers.len(), 1);
    assert_eq!(second.1.answers[0].answer, "Play again");
    assert_ne!(second.1.request_id, question_id);
    reply(
        &mut state,
        second,
        ChannelSuggestion::Question {
            question: "How many at a time?".into(),
            choices: vec!["One".into(), "Two".into()],
        },
    );
    send_action(&mut state, Action::Input("About 40 minutes".into()));
    let third = build(&mut state, Action::Submit);
    assert_eq!(third.1.answers[1].answer, "About 40 minutes");
    let original = third.1.prompt.clone();
    send_action(&mut state, Action::Cancel);
    assert!(reply(&mut state, third, schedule(vec![theme()])).is_empty());
    let defaults = build(&mut state, Action::Defaults);
    assert!(defaults.1.use_defaults);
    assert_eq!(defaults.1.answers.len(), 1);
    reply(&mut state, defaults, question());
    assert!(state.builder.error.is_some());
    send_action(&mut state, Action::Edit);
    assert_eq!(state.builder.prompt, original);
    assert!(
        state.builder.answers.is_empty() && state.builder.question.is_none()
    );
    assert!(state.writes.is_empty() && state.draft.is_none());
}

#[test]
fn channel_builder_unavailable_schedule_keeps_the_question_editable() {
    let mut state = enter();
    state.collection_lineups = false;
    let first = build(&mut state, Action::Submit);
    reply(&mut state, first, question());
    send_action(&mut state, Action::Input("Just once".into()));
    let answered = build(&mut state, Action::Submit);
    reply(
        &mut state,
        answered,
        ChannelSuggestion::Lineup {
            title: "Movie night".into(),
            collection: theme(),
            max_entries: 2,
        },
    );
    assert!(state.builder.error.is_some());
    assert_eq!(state.builder.question.as_ref().unwrap().typed, "Just once");
    send_action(&mut state, Action::Input("Keep repeating".into()));
    let next = build(&mut state, Action::Submit);
    assert_eq!(next.1.answers.len(), 1);
    assert_eq!(next.1.answers[0].answer, "Keep repeating");
    reply(&mut state, next, schedule(vec![theme()]));
    assert!(state.builder.error.is_none());
    assert!(state.builder.collection_prompt().is_some());
}

#[test]
fn channel_builder_unique_match_then_disambiguation_opens_editor_with_normal_preview()
 {
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    let lookup = reply(
        &mut state,
        request,
        schedule(vec![
            SourceIdea::Series {
                title: "North".into(),
            },
            SourceIdea::Series {
                title: "South".into(),
            },
        ]),
    );
    let one = series("NORTH");
    let two = series("South");
    let next =
        page(&mut state, &lookup, vec![series("North Sea"), one.clone()]);
    let effects = page(&mut state, &next, vec![series("South"), two.clone()]);
    assert!(matches!(effects.as_slice(), [Effect::Focus(_)]));
    assert!(state.draft.is_none());
    assert!(
        send_action(&mut state, Action::Pick(Uuid::new_v4(), 1)).is_empty()
    );
    let key = state.builder.plan.as_ref().unwrap().search.page.generation;
    let effects = send_action(&mut state, Action::Pick(key, 1));
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(state.presentation.route, Route::Sources(draft.id));
    assert_eq!(draft.source_order, SourceOrder::Ordered);
    assert_eq!(
        draft.turn_size(state.limits.as_ref().unwrap()).unwrap(),
        TurnSize::EpisodeCount(2)
    );
    assert_eq!(draft.sources[0].target, one.target);
    assert_eq!(draft.sources[1].target, two.target);
    assert!(
        draft
            .sources
            .iter()
            .all(|s| s.progress == Progress::Independent
                && s.start == Some(StartAt::Beginning)
                && s.caught_up == CaughtUp::Repeat
                && s.processing == Processing::AfterSeries)
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::Read {
            request: ReadRequest::Preview(_),
            ..
        }
    )));
    assert!(state.writes.is_empty() && state.playback_pending.is_none());
    personal::update(&mut state, Message::Back);
    assert_eq!(state.presentation.route, Route::Directory);
}

#[test]
fn channel_builder_only_attaches_a_confirmed_collection_from_its_own_session() {
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    assert!(reply(&mut state, request, schedule(vec![theme()])).is_empty());
    assert!(matches!(
        send_action(&mut state, Action::BuildCollection).as_slice(),
        [Effect::BuildCollection]
    ));
    let session = Uuid::new_v4();
    let parent = FrameId(81);
    state.builder.begin_collection(session, parent);
    assert_eq!(
        state.builder.collection_context(session),
        Some(("Two at a time", "Crime"))
    );
    assert_eq!(state.builder.collection_count(session), None);
    personal::update(&mut state, Message::Visible(false));
    let collection = CollectionId(Uuid::new_v4());
    assert!(
        state
            .builder
            .saved(Uuid::new_v4(), collection, "Wrong".into())
            .is_none()
    );
    assert!(
        state
            .builder
            .saved(session, CollectionId(Uuid::nil()), "Missing".into())
            .is_none()
    );
    assert_eq!(
        state
            .builder
            .saved(session, collection, "Edited title".into()),
        Some(parent)
    );
    assert!(
        state
            .builder
            .saved(session, collection, "Duplicate".into())
            .is_none()
    );
    assert!(state.draft.is_none());
    personal::update(&mut state, Message::Visible(true));
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(
        draft.sources[0].target,
        SourceTarget::Collection(collection)
    );
    assert_eq!(draft.sources[0].title, "Edited title");
    assert!(state.builder.handoff().is_none());
    assert!(state.writes.is_empty());
}

#[test]
fn channel_builder_has_a_reusable_saved_collection_escape_and_one_shot_lineup()
{
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    reply(
        &mut state,
        request,
        ChannelSuggestion::Lineup {
            title: "Movie night".into(),
            max_entries: 3,
            collection: theme(),
        },
    );
    let session = Uuid::new_v4();
    state.builder.begin_collection(session, FrameId(55));
    assert_eq!(state.builder.collection_count(session), Some(3));
    assert_eq!(state.builder.collection_count(Uuid::new_v4()), None);
    state.builder.unavailable(session);
    assert!(state.builder.handoff().is_none());
    let lookup = send_action(&mut state, Action::SavedInstead);
    let id = CollectionId(Uuid::new_v4());
    page(
        &mut state,
        &lookup,
        vec![PickerItem {
            target: SourceTarget::Collection(id),
            title: "Keepers".into(),
            subtitle: None,
            series_key: None,
        }],
    );
    let key = state.builder.plan.as_ref().unwrap().search.page.generation;
    let result = send_action(&mut state, Action::Pick(key, 0));
    assert!(matches!(result.as_slice(), [Effect::BuildLineup(lineup)]
        if lineup.max_entries == 3 && lineup.id == id && lineup.collection_title == "Keepers"));
    assert!(state.writes.is_empty() && state.draft.is_none());
}

#[test]
fn channel_builder_missing_collection_can_be_described_before_discovery() {
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    let lookup = reply(
        &mut state,
        request,
        schedule(vec![SourceIdea::SavedCollection {
            title: "Holiday".into(),
        }]),
    );
    page(&mut state, &lookup, vec![]);
    send_action(&mut state, Action::EditCollection);
    assert_eq!(state.builder.collection_prompt(), Some("Holiday"));
    send_action(&mut state, Action::Input("  ".into()));
    assert!(send_action(&mut state, Action::BuildCollection).is_empty());
    send_action(&mut state, Action::Input("Snowy mysteries".into()));
    assert_eq!(state.builder.collection_prompt(), Some("Snowy mysteries"));
    assert!(matches!(
        send_action(&mut state, Action::BuildCollection).as_slice(),
        [Effect::BuildCollection]
    ));
    assert!(state.writes.is_empty());
}

#[test]
fn channel_builder_busy_and_retry_keep_the_answer_until_the_login_changes() {
    use ferrex_player_api::channels::{PersonalChannelError, PersonalDelivery};
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    let question_id = request.1.request_id;
    reply(&mut state, request, question());
    let (key, answer) = build(&mut state, Action::Choice(question_id, 0));
    personal::update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Err(PersonalChannelError {
                code: PersonalChannelCode::Protocol,
                status: Some(429),
                message: None,
                delivery: PersonalDelivery::ReadOnly,
            }),
        },
    );
    assert!(state.builder.error.as_deref().unwrap().contains("busy"));
    let retry = build(&mut state, Action::Submit);
    assert_eq!(retry.1.answers, answer.answers);
    assert_ne!(retry.1.request_id, answer.request_id);
    let mut authority = state.authority.clone().unwrap();
    authority.account_id = Uuid::new_v4();
    personal::update(&mut state, Message::Bind(authority));
    assert!(reply(&mut state, retry, schedule(vec![theme()])).is_empty());
    assert!(!state.builder.in_progress());
    assert!(!state.builder_available);
    assert!(state.draft.is_none());
}

#[test]
fn channel_builder_stale_requests_do_not_displace_manual_work() {
    let mut state = ready();
    assert!(send_action(&mut state, Action::Open).is_empty());
    let mut state = enter();
    let request = build(&mut state, Action::Submit);
    personal::update(&mut state, Message::Back);
    personal::update(&mut state, Message::New);
    let draft_id = state.draft.as_ref().unwrap().id;
    assert!(reply(&mut state, request, schedule(vec![theme()])).is_empty());
    assert_eq!(state.draft.as_ref().unwrap().id, draft_id);
    assert!(state.builder.plan.is_none());
    assert!(state.builder.pending.is_none());
}
