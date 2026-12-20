//! Real channel view/effects with the production pure transition in an isolated API.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::ui::channels::ChannelsMessage,
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use ferrex_core::api::types::channels::*;
use std::sync::Arc;
use uuid::Uuid;

fn message(value: ChannelsMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(value.into()))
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
    state = stage(state, &[], &evidence.join("01-paused-upcoming.png"), size);

    // Move Copper Harbor after episode 2, then omit episode 3 from this session.
    state = stage(
        state,
        &[
            message(ChannelsMessage::TailMove(1, false)),
            message(ChannelsMessage::TailRemove(3)),
        ],
        &evidence.join("02-local-changes.png"),
        size,
    );
    assert!(api.channel_fixture_requests().is_empty());
    state = stage(
        state,
        &[
            I("click \"Undo last change\""),
            I("click \"Undo last change\""),
            message(ChannelsMessage::TailMove(1, false)),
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
            message(ChannelsMessage::TailMove(2, true)),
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
        "input":"Undo, Review, Apply and discard/reload use native pointer; occurrence-specific move/remove use production messages",
        "renderer_recreated_between_captures":true,
        "same_application_and_api_state_retained":true,
        "screenshots":7,
        "not_established":["live server", "engine playback", "arbitrary keyboard/remote navigation", "progress-checkpoint concurrency", "proposed intent-preserving reconciliation", "human visual acceptance"]
    })).unwrap()).unwrap();
}
