//! Real channel view/effects with the production pure transition in an isolated API.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_player_ui::{
    domains::ui::channels::ChannelsMessage,
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use std::sync::Arc;
use uuid::Uuid;

fn message(value: ChannelsMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(value.into()))
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_tenfoot_upcoming_changes_preserve_the_current_title_and_saved_order()
{
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::TenFootChannelsLineup.build(&config);
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    let s = &mut state.domains.ui.state.channels;
    s.mode.sessions[0].lineup.entries[2].locked = true;
    s.definitions[1].preview.entries[2].locked = true;
    let original = s.mode.sessions[0].clone();
    let definitions = s.definitions.clone();
    api.set_channel_fixture(definitions.clone(), s.mode.clone())
        .unwrap();
    state.api_service = api.clone();
    use Step::Input as I;
    let size = Size::new(1280., 720.);
    state = stage(
        state,
        &[I("click \"Edit upcoming\"")],
        &evidence.join("tv-order-edit.png"),
        size,
    );
    assert!(state.interface_mode.is_tenfoot());
    assert!(state.domains.ui.state.channels.upcoming.is_some());
    state = stage_live(
        state,
        &[
            I("click \"Remove\""),
            I("click \"Undo\""),
            I("click \"Down\""),
            I("type enter"),
        ],
        &evidence.join("tv-order-move.png"),
        size,
    );
    let ids = [2, 1].map(|index| original.lineup.entries[index].occurrence_id);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .order,
        ids
    );
    use ferrex_player_ui::common::focus::SpatialDirection::{Left, Right};
    state = stage_live(
        state,
        &[Step::move_focus(Left), I("type enter"), I("type enter")],
        &evidence.join("tv-order-original.png"),
        size,
    );
    assert!(
        !state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .is_dirty()
    );
    state = stage_live(
        state,
        &[Step::move_focus(Right), I("type enter")],
        &evidence.join("tv-order-redo.png"),
        size,
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .order,
        ids
    );
    state = stage(
        state,
        &[
            I("click \"Discard changes…\""),
            Step::move_focus(Right),
            I("type escape"),
        ],
        &evidence.join("tv-order-keep.png"),
        size,
    );
    let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
    assert_eq!(draft.order, ids);
    state = stage(
        state,
        &[I("click \"Discard changes…\""), I("type enter")],
        &evidence.join("tv-order-keep-again.png"),
        size,
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .order,
        ids
    );
    state = stage(
        state,
        &[I("click \"Review changes\"")],
        &evidence.join("tv-order-review.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .is_reviewed()
    );
    assert!(api.channel_fixture_requests().is_empty());
    // Leave the focus on Apply, go back and reopen. Pressing OK twice
    // must return to editing without sending a change.
    use super::collection_save_tests::stage_live;
    state = stage_live(
        state,
        &[Step::move_focus(Right), I("type escape")],
        &evidence.join("tv-order-back.png"),
        size,
    );
    assert!(
        !state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .is_reviewed()
    );
    state = stage_live(
        state,
        &[I("click \"Review changes\""), I("type enter")],
        &evidence.join("tv-order-repeated.png"),
        size,
    );
    let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
    assert!(!draft.is_reviewed());
    assert_eq!(draft.order, ids);
    assert!(api.channel_fixture_requests().is_empty());
    state = stage_live(
        state,
        &[
            I("click \"Review changes\""),
            Step::move_focus(Right),
            I("type enter"),
        ],
        &evidence.join("tv-order-applied.png"),
        size,
    );
    assert!(state.interface_mode.is_tenfoot());
    assert!(state.domains.ui.state.channels.upcoming.is_none());
    let saved = executor::block_on(api.channel_mode()).unwrap();
    let session = &saved.sessions[0];
    assert_eq!(session.position_ms, original.position_ms);
    assert_eq!(session.lineup.entries[0], original.lineup.entries[0]);
    assert_eq!(session.lineup.entries[1], original.lineup.entries[2]);
    assert_eq!(session.lineup.entries[2], original.lineup.entries[1]);
    assert_eq!(
        executor::block_on(api.list_channels()).unwrap(),
        definitions
    );
    assert_eq!(api.channel_fixture_requests().len(), 1);
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_upcoming_review_applies_only_reviewed_future_and_recovers_conflict() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopChannelsUpcoming.build(&config);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let channels = &state.domains.ui.state.channels;
    let definitions = channels.definitions.clone();
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    api.set_channel_fixture(definitions.clone(), channels.mode.clone())
        .unwrap();
    let channel = channels.selected.unwrap();
    let original = channels
        .mode
        .sessions
        .iter()
        .find(|s| s.channel_id == channel)
        .unwrap()
        .clone();
    let device_id = channels.device_id;
    state.api_service = api.clone();
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(
        state,
        &[I("click \"Edit upcoming\"")],
        &evidence.join("01-paused-upcoming.png"),
        size,
    );

    // Use each occurrence's actual control. Moving a title changes the
    // order and invalidates the previous set of buttons.
    let id = |state: &State, name: &str, index: usize| {
        let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
        let occurrence = draft.order.get(index).unwrap();
        format!("lineup:{name}:Some({occurrence})")
    };
    // The third upcoming title is required. Its arrows should stay in
    // the same column as the arrows above it even though it has no remove.
    assert!(original.lineup.entries[3].locked);
    let arrow_x = |row| {
        collection_save_tests::control_center(
            &state,
            size,
            id(&state, "Down", row),
        )
        .x
    };
    assert!((arrow_x(1) - arrow_x(2)).abs() < 1.0);
    let down = collection_save_tests::click_control(
        &state,
        size,
        id(&state, "Down", 1),
    );
    state = stage(state, &[I(&down)], &evidence.join("01-moved.png"), size);
    let remove = collection_save_tests::click_control(
        &state,
        size,
        id(&state, "Remove", 3),
    );
    state = stage(
        state,
        &[I(&remove)],
        &evidence.join("02-local-changes.png"),
        size,
    );
    let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
    assert_eq!(
        draft.order,
        [1, 3, 2].map(|i| original.lineup.entries[i].occurrence_id)
    );
    assert!(api.channel_fixture_requests().is_empty());
    state = stage(
        state,
        &[
            I("click \"Discard changes…\""),
            I("click \"Keep editing\""),
            I("click \"Undo last change\""),
            I("click \"Undo last change\""),
            message(ChannelsMessage::TailMove(1, 2)),
            message(ChannelsMessage::TailRemove(3)),
            I("click \"Review changes\""),
        ],
        &evidence.join("03-review.png"),
        size,
    );
    assert!(api.channel_fixture_requests().is_empty());
    state = stage(
        state,
        &[I("click \"Apply upcoming changes\"")],
        &evidence.join("04-applied.png"),
        size,
    );
    let saved = executor::block_on(api.channel_mode()).unwrap();
    let session = saved
        .sessions
        .iter()
        .find(|s| s.channel_id == channel)
        .unwrap();
    assert_eq!(
        session
            .lineup
            .entries
            .iter()
            .map(|e| e.occurrence_id)
            .collect::<Vec<_>>(),
        [0, 1, 3, 2].map(|i| original.lineup.entries[i].occurrence_id)
    );
    assert_eq!(session.cursor, original.cursor);
    assert_eq!(session.position_ms, original.position_ms);
    assert_eq!(session.status, original.status);
    assert_eq!(session.ticket, original.ticket);
    assert_eq!(
        executor::block_on(api.list_channels()).unwrap(),
        definitions
    );
    assert_eq!(api.channel_fixture_requests().len(), 1);
    assert!(state.domains.ui.state.channels.upcoming.is_none());

    // A real second client command changes authority after this draft was made.
    state = stage(
        state,
        &[
            message(ChannelsMessage::TailMove(2, 1)),
            I("click \"Review changes\""),
        ],
        &evidence.join("05-second-review.png"),
        size,
    );
    executor::block_on(api.channel_command(ChannelCommandRequest {
        command_id: Uuid::new_v4(),
        expected_mode_revision: saved.mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: None,
        device_id,
        command: ChannelCommand::ApplyUpcoming {
            channel_id: channel,
            occurrence_ids: vec![
                original.lineup.entries[1].occurrence_id,
                original.lineup.entries[3].occurrence_id,
            ],
        },
    }))
    .unwrap();
    state = stage(
        state,
        &[I("click \"Apply upcoming changes\"")],
        &evidence.join("06-conflict-retains-draft.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.error.is_some());
    assert!(state.domains.ui.state.channels.upcoming.is_some());
    assert!(state.domains.ui.state.channels.commands.pending.is_some());
    let sent = api.channel_fixture_requests();
    let latest = executor::block_on(api.channel_mode()).unwrap();
    let session = latest
        .sessions
        .iter()
        .find(|s| s.channel_id == channel)
        .unwrap();
    assert_eq!(session.lineup.entries.len(), 3);
    assert_eq!(session.position_ms, original.position_ms);
    state = stage(
        state,
        &[I("click \"Discard changes and reload\"")],
        &evidence.join("07-reloaded.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.upcoming.is_none());
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
    assert_eq!(state.domains.ui.state.channels.mode, latest);
    assert_eq!(
        api.channel_fixture_requests(),
        sent,
        "Reload must never resend the edit"
    );
    let effects = api.channel_fixture_effects();
    assert_eq!(effects.len(), 2);
    assert!(
        effects
            .iter()
            .all(|e| e.directive.is_none() && e.watch_observation.is_none())
    );
    fs::write(evidence.join("native-channel-upcoming-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "services":"isolated TestApiService with production apply_channel_command; no network, persistence or playback",
        "verified":["local move/remove/Undo before any request", "explicit review before Apply", "actual API acknowledgment changes only future occurrences", "saved definition unchanged", "current cursor, position, status and ticket retained", "concurrent API command produces real revision conflict", "rejected draft retained", "explicit Reload discards draft and loads authority", "no playback directive or watch observation emitted"],
        "input":"Native pointer for Edit upcoming, move, remove, undo, review, apply and recovery. Production messages repeat the changes and stage the second edit.",
        "renderer_recreated_between_captures":true,
        "same_application_and_api_state_retained":true,
        "screenshots":8,
        "not_established":["live server", "engine playback", "arbitrary keyboard/remote navigation", "progress-checkpoint concurrency", "proposed intent-preserving reconciliation", "human visual acceptance"]
    })).unwrap()).unwrap();
}
