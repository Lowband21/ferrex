use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_model::{LibraryId, MediaID, MovieID};

fn ready() -> ChannelsState {
    let channel = Uuid::new_v4();
    let media = MediaID::Movie(MovieID(Uuid::new_v4()));
    let entry = ChannelEntry {
        occurrence_id: Uuid::new_v4(),
        media_id: media,
        title: "Accepted item".into(),
        duration_ms: Some(180_000),
        resume_position_ms: 0,
        source_media_id: media,
        locked: false,
    };
    ChannelsState {
        selected: Some(channel),
        available: true,
        device_id: Uuid::new_v4(),
        definitions: vec![ChannelDefinition {
            id: channel,
            revision: 1,
            schema_version: 1,
            archived: false,
            collection_source_state: None,
            preview: ChannelPreview {
                preview_id: Uuid::new_v4(),
                schema_version: 1,
                expires_at: i64::MAX,
                content_hash: "accepted".into(),
                entries: vec![entry],
                warnings: vec![],
                authoring_provenance: None,
                collection_source: None,
                request: ChannelPreviewRequest {
                    title: "Finite saved channel".into(),
                    library_id: LibraryId(Uuid::new_v4()),
                    additional_library_ids: vec![],
                    source: ChannelSource::Manual {
                        media_ids: vec![media],
                    },
                    policy: ChannelPolicy::default(),
                },
            },
        }],
        ..Default::default()
    }
}
fn has(
    actions: &[FiniteAction],
    test: impl Fn(&ChannelsMessage) -> bool,
) -> bool {
    actions.iter().any(|action| {
        matches!(&action.message,
        Some(DomainMessage::Ui(UiMessage::Channels(message))) if test(message))
    })
}

#[tokio::test]
async fn second_device_primary_action_joins_even_after_a_previous_transfer_offer()
 {
    use ferrex_core::api::types::sharing::{
        ChannelProgress, SharingVisibility,
    };
    for progress in [ChannelProgress::Shared, ChannelProgress::Individual] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        let mut lineup = ready();
        let channel = lineup.selected.unwrap();
        let other = Uuid::new_v4();
        lineup.mode.mode.active_channel_id = Some(channel);
        lineup.mode.mode.device_id = Some(other);
        lineup.personal_finite = true;
        lineup.takeover_offer = Some((channel, Uuid::new_v4()));
        lineup
            .personal
            .guide
            .facts
            .entry(channel)
            .or_default()
            .access = Some(ChannelAccess {
            visibility: SharingVisibility::Shared,
            is_owner: true,
            channel_progress: Some(progress),
            shared_bookmark: None,
        });
        let focus = finite_tenfoot_preferred_focus(&lineup, None);
        let Some(DomainMessage::Ui(UiMessage::Channels(message))) =
            finite_tenfoot_actions(&lineup, None)
                .into_iter()
                .find(|a| a.id == focus && a.primary)
                .and_then(|a| a.message)
        else {
            panic!("expected a focused channel action")
        };
        state.domains.ui.state.channels = lineup;
        drop(crate::domains::ui::channels::update(&mut state, message));
        crate::remote::party::expect_test_channel_join(&mut state, channel)
            .await;
        let channels = &state.domains.ui.state.channels;
        assert!(channels.commands.pending.is_none());
        assert_eq!(channels.mode.mode.device_id, Some(other));
    }
}

#[tokio::test]
async fn idle_private_lineup_uses_a_single_guarded_command_even_after_an_old_move_offer()
 {
    for same in [false, true] {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        let mut lineup = ready();
        let channel = lineup.selected.unwrap();
        lineup.mode.mode.revision = 17;
        lineup.mode.mode.active_channel_id =
            Some(if same { channel } else { Uuid::new_v4() });
        lineup.mode.mode.device_id = Some(Uuid::new_v4());
        lineup.personal_finite = true;
        lineup.takeover_offer = Some((channel, Uuid::new_v4()));
        let mut session =
            ferrex_core::application::channels::new_channel_session(
                &lineup.definitions[0],
            );
        session.has_started = true;
        session.revision = 19;
        lineup.mode.sessions.push(session);
        let device = lineup.device_id;
        state.domains.ui.state.channels = lineup;
        drop(crate::domains::ui::channels::update(
            &mut state,
            ChannelsMessage::Resume,
        ));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        crate::remote::party::admit_test_channel_with_presence(
            &mut state, channel, true,
        )
        .await;
        let command = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .as_ref()
            .unwrap();
        assert_eq!(
            command.command,
            ChannelCommand::AcquireIdle {
                channel_id: channel
            }
        );
        assert_eq!(command.device_id, device);
        assert_eq!(command.expected_mode_revision, 17);
        assert_eq!(command.expected_session_revision, Some(19));
    }
}

#[test]
fn shared_lineup_hides_the_stored_run_and_individual_progress_restores_it() {
    use ferrex_core::api::types::sharing::{
        ChannelProgress, SharingVisibility,
    };
    let mut state = ready();
    let channel = state.selected.unwrap();
    state.personal_finite = true;
    let mut run = ferrex_core::application::channels::new_channel_session(
        &state.definitions[0],
    );
    run.has_started = true;
    run.position_ms = 27_000;
    run.lineup.entries[0].title = "Earlier order".into();
    state.mode.sessions.push(run);
    state.definitions[0].revision += 1;
    state.takeover_offer = Some((channel, Uuid::new_v4()));
    let facts = state.personal.guide.facts.entry(channel).or_default();
    facts.access = Some(ChannelAccess {
        visibility: SharingVisibility::Public,
        is_owner: false,
        channel_progress: Some(ChannelProgress::Shared),
        shared_bookmark: None,
    });
    facts.title = Some("Group programme".into());
    let actions = finite_tenfoot_actions(&state, None);
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(Some(channel), "together")
    );
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::Resume
    )));
    assert!(!has(&actions, |message| matches!(
        message,
        ChannelsMessage::PlayAlone
            | ChannelsMessage::BeginTailEdit
            | ChannelsMessage::MovePlaybackHere(..)
            | ChannelsMessage::SavedOrder(_)
    )));
    assert!(state.displayed_session().is_none());
    assert!(state.saved_order().is_none());
    assert_eq!(
        program(&state),
        state.definitions[0].preview.entries.as_slice()
    );
    assert_eq!(
        state.personal.guide.shared_bookmark(channel).as_deref(),
        Some("Group programme")
    );
    state
        .personal
        .guide
        .facts
        .get_mut(&channel)
        .unwrap()
        .access
        .as_mut()
        .unwrap()
        .channel_progress = Some(ChannelProgress::Individual);
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(Some(channel), "join")
    );
    assert!(has(
        &finite_tenfoot_actions(&state, None),
        |message| matches!(message, ChannelsMessage::MovePlaybackHere(..))
    ));
    state.takeover_offer = None;
    assert_eq!(state.displayed_session().unwrap().position_ms, 27_000);
    assert_eq!(program(&state)[0].title, "Earlier order");
    let actions = finite_tenfoot_actions(&state, None);
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::PlayAlone
    )));
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::SavedOrder(_)
    )));
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(Some(channel), "resume")
    );
}

#[test]
fn finite_tenfoot_native_pending_keeps_original_retry_and_blocks_new_playback()
{
    let mut state = ready();
    let request = ChannelCommandRequest {
        command_id: Uuid::new_v4(),
        expected_mode_revision: 0,
        expected_session_revision: Some(0),
        expected_definition_revision: Some(1),
        device_id: state.device_id,
        command: ChannelCommand::Start {
            channel_id: state.selected.unwrap(),
        },
    };
    state.commands.begin(request.clone()).unwrap();
    let actions = finite_tenfoot_actions(&state, None);
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::RetryCommand
    )));
    assert!(!has(&actions, |message| matches!(
        message,
        ChannelsMessage::Start
            | ChannelsMessage::Resume
            | ChannelsMessage::Switch
    )));
    assert_eq!(state.commands.pending.as_ref(), Some(&request));
    let retry = actions
        .iter()
        .find(|action| {
            matches!(
                &action.message,
                Some(DomainMessage::Ui(UiMessage::Channels(
                    ChannelsMessage::RetryCommand
                )))
            )
        })
        .unwrap();
    assert_eq!(finite_tenfoot_preferred_focus(&state, None), retry.id);
    state.busy = true;
    let focus = finite_tenfoot_focus_ids(&state, None);
    assert!(focus.contains(&id(state.selected, "start")));
    assert!(has(
        &finite_tenfoot_actions(&state, None),
        |message| matches!(message, ChannelsMessage::PersonalDirectory)
    ));
    assert_eq!(state.commands.pending.as_ref(), Some(&request));
}

#[test]
fn finite_tenfoot_native_program_uses_committed_lineup_and_next_is_finite() {
    let mut state = ready();
    let channel = state.selected.unwrap();
    let original = state.definitions[0].preview.entries[0].clone();
    let session_id = Uuid::new_v4();
    state.mode.mode.active_channel_id = Some(channel);
    state.mode.mode.device_id = Some(state.device_id);
    state.mode.sessions.push(ChannelSession {
        id: session_id,
        channel_id: channel,
        revision: 3,
        lineup: ChannelLineup {
            id: Uuid::new_v4(),
            definition_revision: 1,
            content_hash: "fixed".into(),
            entries: vec![original.clone()],
        },
        cursor: 0,
        has_started: true,
        position_ms: 45_000,
        duration_ms: Some(180_000),
        status: ChannelSessionStatus::Paused,
        last_engine_generation: None,
        last_event_sequence: None,
        ticket: Some(ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: channel,
            session_id,
            occurrence_id: original.occurrence_id,
            server_generation: 2,
            lease_epoch: None,
            media_id: original.media_id,
            resume_position_ms: 45_000,
        }),
    });
    state.definitions[0].revision = 2;
    state.definitions[0].preview.entries[0].title =
        "Changed future saved program".into();
    state.definitions[0].preview.entries[0].occurrence_id = Uuid::new_v4();
    assert_eq!(program(&state), [original]);
    let actions = finite_tenfoot_actions(&state, None);
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::Resume
    )));
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::GuideNext(lineup::GuideAdvance::Request(_))
    )));
    assert!(!has(&actions, |message| matches!(
        message,
        ChannelsMessage::Personal(_)
    )));
    let occurrence = state.mode.sessions[0].lineup.entries[0].occurrence_id;
    assert!(
        finite_tenfoot_focus_ids(&state, None)
            .contains(&id(state.selected, format!("item:{occurrence}")))
    );
    // Pause checkpoints can arrive behind this question. A replacement
    // delivery or a second prompt must invalidate a delayed remote press.
    let choice = lineup::GuideAdvance::Request(state.guide_delivery().unwrap());
    assert!(!state.choose_advance(choice));
    let first = state.ending_lineup().unwrap();
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(state.selected, "keep-watching")
    );
    assert!(!state.choose_advance(lineup::GuideAdvance::Cancel(first)));
    assert!(!state.choose_advance(choice));
    let second = state.ending_lineup().unwrap();
    assert!(!state.choose_advance(lineup::GuideAdvance::Finish(first)));
    state.mode.sessions[0].revision += 1;
    assert!(state.choose_advance(lineup::GuideAdvance::Finish(second)));
    assert!(!state.choose_advance(lineup::GuideAdvance::Finish(second)));
    assert!(!state.choose_advance(choice));
    let stale = state.ending_lineup().unwrap();
    state.mode.sessions[0].ticket.as_mut().unwrap().directive_id =
        Uuid::new_v4();
    assert!(!state.choose_advance(lineup::GuideAdvance::Finish(stale)));
    assert!(!state.choose_advance(choice));
    assert_eq!(state.ending_lineup(), None);
    state.mode.mode.active_channel_id = None;
    state.mode.sessions[0].ticket = None;
    let order = state.saved_order().unwrap();
    let choices = finite_tenfoot_actions(&state, None);
    assert!(has(&choices, |message| matches!(
        message,
        ChannelsMessage::Resume
    )));
    assert!(has(&choices, |message| matches!(
        message,
        ChannelsMessage::SavedOrder(lineup::OrderAction::Review(_))
    )));
    assert!(!has(&choices, |message| matches!(
        message,
        ChannelsMessage::Start
    )));
    state.choose_order(lineup::OrderAction::Review(order));
    assert_eq!(
        program(&state),
        state.definitions[0].preview.entries.as_slice()
    );
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(state.selected, "cancel-update")
    );
    assert!(has(
        &finite_tenfoot_actions(&state, None),
        |message| matches!(
            message,
            ChannelsMessage::SavedOrder(lineup::OrderAction::Start(_))
        )
    ));
    state.choose_order(lineup::OrderAction::Cancel(order));
    assert_eq!(program(&state)[0].occurrence_id, occurrence);
    state.definitions[0].preview.entries.clear();
    assert!(has(
        &finite_tenfoot_actions(&state, None),
        |message| matches!(message, ChannelsMessage::Resume)
    ));
    assert_eq!(program(&state)[0].occurrence_id, occurrence);
}

#[test]
fn finite_tenfoot_native_unavailable_has_back_and_never_dispatches_raw_editor()
{
    let mut state = ready();
    state.available = false;
    state.error = Some("Reload required".into());
    let actions = finite_tenfoot_actions(&state, None);
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::PersonalDirectory
    )));
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::Refresh
    )));
    assert!(!has(&actions, |message| matches!(
        message,
        ChannelsMessage::Edit
            | ChannelsMessage::EditDraft
            | ChannelsMessage::BeginTailEdit
    )));
    let editor = actions
        .iter()
        .find(|action| action.id == id(state.selected, "editor"))
        .unwrap();
    assert!(editor.message.is_none());
    assert_eq!(
        finite_tenfoot_preferred_focus(&state, None),
        id(state.selected, "back")
    );
}

#[tokio::test]
async fn finite_tenfoot_native_retained_save_recovery_preserves_payload_and_identity()
 {
    let mut state = ready();
    let root = State::new("http://127.0.0.1:9".into());
    let mut save = authoring::SaveAttempt::new(
        authoring::Scope::capture(&root),
        state.definitions[0].preview.clone(),
        Some((state.selected.unwrap(), 1)),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    save.phase = authoring::Phase::Unknown;
    let payload = save.payload.clone();
    let save_id = save.id;
    state.save_attempt = Some(save.clone());
    let actions = finite_tenfoot_actions(&state, None);
    assert!(has(&actions, |message| matches!(
        message,
        ChannelsMessage::Save
    )));
    assert_eq!(state.save_attempt.as_ref().unwrap().payload, payload);
    assert_eq!(state.save_attempt.as_ref().unwrap().id, save_id);
    state.save_attempt = None;
    state.unresolved_saves.push(save);
    assert!(has(
        &finite_tenfoot_actions(&state, None),
        |message| matches!(message, ChannelsMessage::RetryRetainedSave(id) if *id == save_id)
    ));
    assert_eq!(state.unresolved_saves[0].payload, payload);
}

#[test]
fn two_showings_of_one_movie_have_distinct_targets_and_current_appears_first() {
    let mut state = ready();
    state.personal_finite = true;
    let mut session = ferrex_core::application::channels::new_channel_session(
        &state.definitions[0],
    );
    let mut repeat = session.lineup.entries[0].clone();
    repeat.occurrence_id = Uuid::new_v4();
    session.lineup.entries.push(repeat);
    session.cursor = 1;
    session.has_started = true;
    state.mode.sessions.push(session);
    let entries = program(&state);
    let a = lineup::Programme::target(&state, &entries[0]).unwrap();
    let b = lineup::Programme::target(&state, &entries[1]).unwrap();
    assert_ne!(a, b);
    assert_eq!(
        lineup::display_order(selected_session(&state), entries.len()),
        vec![
            (1, Some("Current programme")),
            (0, Some("Earlier in this lineup"))
        ]
    );
    state.mode.sessions[0].lineup.entries.remove(1);
    let originals = program(&state);
    assert_eq!(lineup::Programme::target(&state, &originals[0]), Some(a));
    state.definitions[0].archived = true;
    assert!(lineup::Programme::target(&state, &program(&state)[0]).is_none());
}
