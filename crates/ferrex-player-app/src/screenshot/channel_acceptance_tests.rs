//! Accepted checkpoint through production Save/Retry/readback; no decoder claim.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::api::types::{channels::*, collections::*};
use ferrex_player_ui::{
    domains::ui::channels::authoring::{Payload, Phase},
    infra::{
        preset_stubs::api::ChannelAcceptanceWriteRequest,
        services::api::ApiService,
    },
};

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_channel_accepted_checkpoint_save_loss_retry_preserves_collection_and_program()
 {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temporary = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let (mut state, api) = presets::channels::acceptance_fixture(&config);
    let id = presets::collection_continuation::collection_id();
    let expected_members = executor::block_on(
        api.list_collection_items(id, ListCollectionItemsRequest::default()),
    )
    .unwrap()
    .items;
    assert_eq!(expected_members.len(), 8);
    let accepted = state.domains.ui.state.channels.preview.clone().unwrap();
    let expected_keys = [
        "lego-movie",
        "arcane-s01e01",
        "arcane-s01e02",
        "blood-zeus-s01e01",
        "apbio-s01e01",
    ];
    assert_eq!(
        accepted
            .entries
            .iter()
            .map(|e| e.media_id)
            .collect::<Vec<_>>(),
        expected_keys.map(presets::channels::acceptance_media_id)
    );
    assert!(
        accepted
            .entries
            .iter()
            .all(|e| !e.locked && e.resume_position_ms == 0)
    );
    assert!(
        accepted.entries[1..]
            .iter()
            .all(|e| e.duration_ms.is_none())
    );
    let seeded_guide_id = state.domains.ui.state.channels.definitions[0].id;
    let guide = &state.domains.ui.state.channels.definitions[0];
    assert_eq!(guide.preview.request.title, "Everyday detours");
    assert_eq!(guide.preview.entries.len(), 1);
    assert_eq!(
        guide.preview.entries[0].media_id,
        presets::collection_continuation::media_id("movie-02")
    );
    assert_eq!(
        state.domains.ui.state.channels.mode.sessions[0].position_ms,
        190_000
    );
    // The desktop header presents four 64-point icon cells at this size.
    const COLLECTIONS: &str = "click (160,32)";
    const CHANNELS: &str = "click (224,32)";
    let size = Size::new(1440.0, 1000.0);
    let started = Instant::now();
    state = stage(
        state,
        &[],
        &evidence.join("01-accepted-review-checkpoint.png"),
        size,
    );
    api.lose_next_channel_acceptance_save_response().unwrap();
    state = stage(
        state,
        &[Step::Input("click \"Save channel\"")],
        &evidence.join("02-save-unknown.png"),
        size,
    );
    let unknown =
        state.domains.ui.state.channels.save_attempt.clone().expect(
            "real API response must leave an immutable unknown attempt",
        );
    assert_eq!(unknown.phase, Phase::Unknown);
    assert_eq!(unknown.preview, accepted);
    let Payload::Create(payload) = unknown.payload.clone() else {
        panic!("initial accepted checkpoint creates a definition")
    };
    let committed = api.channel_acceptance_snapshot().unwrap();
    assert_eq!(committed.definitions.len(), 2); // guide seed + one actual Save
    let saved_id = committed
        .definitions
        .iter()
        .find(|d| d.id != seeded_guide_id)
        .unwrap()
        .id;
    assert_eq!(
        api.channel_acceptance_save_requests(),
        vec![ChannelAcceptanceWriteRequest::Save(payload.clone())]
    );
    assert!(api.channel_acceptance_effects().is_empty());
    state = stage(
        state,
        &[Step::Input(COLLECTIONS)],
        &evidence.join("03-collections-caller-before-detail.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ferrex_player_ui::domains::ui::types::ViewState::Library
    ));
    assert_eq!(
        state.domains.ui.state.scope,
        ferrex_player_ui::domains::ui::shell_ui::Scope::Collections
    );
    assert_eq!(
        state.tab_manager.active_tab_id(),
        ferrex_player_ui::domains::ui::tabs::TabId::Collections
    );
    state = stage(
        state,
        &[Step::Input("click \"Strange company\""), Step::Frames(16)],
        &evidence.join("04-source-collection-unknown-retained.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ferrex_player_ui::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .save_attempt
            .as_ref()
            .unwrap()
            .id,
        unknown.id
    );
    state = stage(
        state,
        &[Step::Input("click (32,32)")],
        &evidence.join("05-back-to-collections-caller.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ferrex_player_ui::domains::ui::types::ViewState::Library
    ));
    assert_eq!(
        state.domains.ui.state.scope,
        ferrex_player_ui::domains::ui::shell_ui::Scope::Collections
    );
    assert_eq!(
        state.tab_manager.active_tab_id(),
        ferrex_player_ui::domains::ui::tabs::TabId::Collections
    );
    state = stage(
        state,
        &[
            Step::Input(CHANNELS),
            Step::Input("click \"Continue lineup changes\""),
        ],
        &evidence.join("06-reopened-exact-retry.png"),
        size,
    );
    let reopened = state
        .domains
        .ui
        .state
        .channels
        .save_attempt
        .as_ref()
        .unwrap();
    assert_eq!(reopened.id, unknown.id);
    assert_eq!(reopened.preview, accepted);
    assert_eq!(reopened.payload, unknown.payload);
    // Expiry and lost availability do not invalidate an already committed exact
    // receipt; Retry reads that receipt before attempting a new write.
    api.expire_channel_acceptance_preview(accepted.preview_id)
        .unwrap();
    api.set_channel_acceptance_available(accepted.entries[0].media_id, false)
        .unwrap();
    state = stage(
        state,
        &[Step::Input("click \"Retry save\"")],
        &evidence.join("07-verified-saved-not-started.png"),
        size,
    );
    let channels = &state.domains.ui.state.channels;
    assert!(channels.save_attempt.is_none());
    assert!(channels.draft.is_none());
    assert_eq!(channels.selected, Some(saved_id));
    let final_snapshot = api.channel_acceptance_snapshot().unwrap();
    assert_eq!(final_snapshot.definitions.len(), 2);
    let saved = final_snapshot
        .definitions
        .iter()
        .find(|d| d.id == saved_id)
        .unwrap();
    assert_eq!(saved.preview, accepted);
    assert_eq!(saved.revision, 1);
    let session = final_snapshot
        .mode
        .sessions
        .iter()
        .find(|s| s.channel_id == saved_id)
        .unwrap();
    assert_eq!(session.lineup.entries, accepted.entries);
    assert_eq!(session.lineup.definition_revision, 1);
    assert_eq!(session.status, ChannelSessionStatus::Paused);
    assert_eq!(session.cursor, 0);
    assert_eq!(session.position_ms, 0);
    assert!(!session.has_started);
    assert!(session.ticket.is_none());
    assert!(final_snapshot.mode.mode.active_channel_id.is_none());
    assert_eq!(
        api.channel_acceptance_save_requests(),
        vec![
            ChannelAcceptanceWriteRequest::Save(payload.clone()),
            ChannelAcceptanceWriteRequest::Save(payload.clone())
        ]
    );
    assert!(api.channel_acceptance_command_requests().is_empty());
    state = stage(
        state,
        &[
            Step::Input(COLLECTIONS),
            Step::Input("click \"Strange company\""),
            Step::Frames(16),
        ],
        &evidence.join("08-source-collection-unchanged.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ferrex_player_ui::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
    );
    assert_eq!(
        executor::block_on(
            api.list_collection_items(
                id,
                ListCollectionItemsRequest::default()
            )
        )
        .unwrap()
        .items,
        expected_members
    );
    assert_eq!(api.collection_add_attempts(), 0);
    assert_eq!(api.collection_create_attempts(), 0);
    assert!(api.channel_acceptance_effects().is_empty());
    let _ = state;
    fs::write(evidence.join("journey-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "status": "passed-bounded-native-save-recovery",
        "elapsed_seconds": started.elapsed().as_secs_f64(),
        "entry": "Seeded accepted APBio review checkpoint, not a fresh provider/authoring request",
        "story": "design/fixtures/channel-acceptance-001.json",
        "native_input": ["Save channel", "Collections header and Strange company selection", "collection detail Back icon at(75,25) restores actual Collections caller", "Channels header reopen", "Retry save", "Collections and Strange company revisit"],
        "injected_navigation": [],
        "faults": ["fixture commits then loses Save response", "after commit and before retry only: preview expires and first item unavailable"],
        "write_attempts": api.channel_acceptance_save_requests().len(),
        "one_exact_payload": payload,
        "saved_definition": saved,
        "paused_session": session,
        "source_collection_members": expected_members,
        "collection_add_attempts": 0,
        "collection_create_attempts": 0,
        "runtime_command_attempts": 0,
        "limitations": ["Memory-only TestApiService receipts/session authority; no PostgreSQL/auth server", "No Start, decoder, observed position, watch persistence or playback pixels", "Authored episode, file and occurrence identities with unknown runtimes. Posters require the local study cache.", if std::env::var_os("FERREX_CHANNEL_TEST_COLD_POSTERS").is_some(){"Cold poster cache"}else{"Cached study artwork"}, "Manual source does not confer proposal locks or episode policy"]
    })).unwrap()).unwrap();
}
