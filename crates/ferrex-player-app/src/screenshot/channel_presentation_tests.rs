//! Short-viewport presentation and the new review-to-editor boundary.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_player_ui::domains::ui::channels::{
    ChannelsMessage, authoring::Phase,
};

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_channel_review_edit_and_unknown_save_at_large_scale() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temporary = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let (mut state, api) = presets::channels::acceptance_fixture(&config);
    let accepted = state.domains.ui.state.channels.preview.clone().unwrap();
    state = stage(
        state,
        &[],
        &evidence.join("01-review-artwork.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Edit lineup\"")],
        &evidence.join("02-editor-return.png"),
        Size::new(1440.0, 900.0),
    );
    assert!(state.domains.ui.state.channels.preview.is_none());
    let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
    assert_eq!(draft.title, accepted.request.title);
    assert_eq!(
        draft.items.iter().map(|v| v.0).collect::<Vec<_>>(),
        accepted
            .entries
            .iter()
            .map(|v| v.media_id)
            .collect::<Vec<_>>()
    );
    assert!(api.channel_acceptance_save_requests().is_empty());
    assert!(api.channel_acceptance_effects().is_empty());

    // A second explicitly seeded checkpoint isolates large text/short viewport
    // recovery. It is not presented as a continuous authoring return journey.
    let (mut state, api) = presets::channels::acceptance_fixture(&config);
    state.domains.ui.state.size_provider =
        ferrex_player_ui::infra::design_tokens::SizeProvider::new(
            ferrex_player_ui::infra::design_tokens::ScalingContext::default()
                .with_user_scale(1.5),
        );
    api.lose_next_channel_acceptance_save_response().unwrap();
    let size = Size::new(1100.0, 760.0);
    state = stage(
        state,
        &[Step::Input("click \"Save channel\"")],
        &evidence.join("03-unknown-large-scale.png"),
        size,
    );
    let before = state
        .domains
        .ui
        .state
        .channels
        .save_attempt
        .clone()
        .unwrap();
    assert_eq!(before.phase, Phase::Unknown);
    let generation = state.domains.ui.state.channels.draft_generation;
    // Reject delayed authoring messages as well as hiding the product controls.
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(ChannelsMessage::EditDraft.into())),
            Step::Message(DomainMessage::Ui(
                ChannelsMessage::BeginTailEdit.into(),
            )),
        ],
        &evidence.join("04-unknown-retained.png"),
        size,
    );
    let after = state
        .domains
        .ui
        .state
        .channels
        .save_attempt
        .as_ref()
        .unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.preview, before.preview);
    assert_eq!(state.domains.ui.state.channels.draft_generation, generation);
    assert!(state.domains.ui.state.channels.upcoming.is_none());
    state = stage(
        state,
        &[Step::Input("click \"Retry save\"")],
        &evidence.join("05-saved-large-scale.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.save_attempt.is_none());
    assert!(state.domains.ui.state.channels.draft.is_none());
    let requests = api.channel_acceptance_save_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    assert!(api.channel_acceptance_effects().is_empty());
}

#[test]
#[ignore = "native WGPU, isolated XDG directories and cold fixture artwork required"]
fn native_tenfoot_lineup_form_review_and_same_save_retry() {
    use super::collection_save_tests::stage_live;
    use Step::Input as I;
    use ferrex_player_ui::state::InterfaceMode;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(1280., 720.);
    let (mut state, api) = presets::channels::acceptance_fixture(&config);
    state.interface_mode = InterfaceMode::TenFoot;
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let accepted = state.domains.ui.state.channels.preview.clone().unwrap();
    state = stage_live(
        state,
        &[I("click \"Edit lineup\"")],
        &output.join("couch-lineup.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.preview.is_none());
    state = stage_live(
        state,
        &[I("type enter"), I("click \"Clear\""), I("type escape")],
        &output.join("couch-name-cancelled.png"),
        size,
    );
    let s = &state.domains.ui.state.channels;
    assert_eq!(s.draft.as_ref().unwrap().title, accepted.request.title);
    let generation = s.draft_generation;
    state = stage_live(
        state,
        &[I("click \"Desktop editor\"")],
        &output.join("couch-desktop.png"),
        size,
    );
    assert_eq!(state.interface_mode, InterfaceMode::Desktop);
    assert_eq!(state.domains.ui.state.channels.draft_generation, generation);
    state = stage_live(
        state,
        &[I("click \"Return to couch view\"")],
        &output.join("couch-return.png"),
        size,
    );
    assert!(state.interface_mode.is_tenfoot());
    let s = &state.domains.ui.state.channels;
    assert!(s.draft.is_some());
    assert_eq!(s.draft_generation, generation);
    assert_eq!(s.draft.as_ref().unwrap().title, accepted.request.title);
    state = stage_live(
        state,
        &[I("click \"Discard draft\""), I("type enter")],
        &output.join("couch-lineup-kept.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.draft.is_some());
    state = stage_live(
        state,
        &[I("click \"Review lineup\"")],
        &output.join("couch-review.png"),
        size,
    );
    let reviewed = state.domains.ui.state.channels.preview.clone().unwrap();
    assert_ne!(reviewed.preview_id, accepted.preview_id);
    assert!(
        reviewed
            .entries
            .iter()
            .map(|e| e.media_id)
            .eq(accepted.entries.iter().map(|e| e.media_id))
    );
    assert!(api.channel_acceptance_save_requests().is_empty());
    api.lose_next_channel_acceptance_save_response().unwrap();
    state = stage_live(
        state,
        &[I("click \"Save channel\"")],
        &output.join("couch-unknown.png"),
        size,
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
            .phase,
        Phase::Unknown
    );
    state = stage_live(
        state,
        &[I("click \"Retry save\"")],
        &output.join("couch-saved.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.draft.is_none());
    assert!(state.interface_mode.is_tenfoot());
    let writes = api.channel_acceptance_save_requests();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0], writes[1]);
    assert!(api.channel_acceptance_effects().is_empty());
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_channel_guide_recovers_the_exact_save_after_the_draft_is_gone() {
    use super::collection_save_tests::stage_live;
    use Step::Input as I;
    use ferrex_player_ui::state::InterfaceMode;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temporary = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().to_owned());
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    for (name, mode, size) in [
        ("desktop", InterfaceMode::Desktop, Size::new(1100., 720.)),
        ("tv", InterfaceMode::TenFoot, Size::new(1280., 720.)),
    ] {
        let (mut state, api) = presets::channels::acceptance_fixture(&config);
        state.interface_mode = mode;
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        let shot =
            |step: &str| output.join(format!("{name}-check-save-{step}.png"));
        api.lose_next_channel_acceptance_save_response().unwrap();
        state = stage_live(
            state,
            &[I("click \"Save channel\"")],
            &shot("lost"),
            size,
        );
        let s = &mut state.domains.ui.state.channels;
        let original = s.save_attempt.take().unwrap();
        assert_eq!(original.phase, Phase::Unknown);
        // Start at the parked checkpoint after a rejected retry and a
        // closed draft. The controller tests exercise that transition.
        s.unresolved_saves.push(original.clone());
        s.draft = None;
        s.preview = None;
        s.draft_generation = uuid::Uuid::new_v4();
        s.save_command_id = None;
        s.error = None;
        api.expire_channel_acceptance_preview(original.preview.preview_id)
            .unwrap();
        state = stage_live(
            state,
            &[Step::Message(DomainMessage::Ui(
                ChannelsMessage::PersonalDirectory.into(),
            ))],
            &shot("guide"),
            size,
        );
        for step in ["inspect", "reopen"] {
            let steps = if state.interface_mode.is_tenfoot() {
                use ferrex_player_ui::common::focus::SpatialDirection::Up;
                // This empty guide opens on Build a lineup, just below the
                // parked save. Back should restore focus to that save.
                if step == "inspect" {
                    vec![Step::move_focus(Up), I("type enter")]
                } else {
                    vec![I("type enter")]
                }
            } else {
                vec![I("click \"Check save · Strange company\"")]
            };
            state = stage_live(state, &steps, &shot(step), size);
            let s = &state.domains.ui.state.channels;
            assert!(s.draft.is_none());
            let shown = s.save_attempt.as_ref().unwrap();
            assert_eq!(shown.id, original.id);
            assert_eq!(shown.preview, original.preview);
            assert_eq!(api.channel_acceptance_save_requests().len(), 1);
            if step == "inspect" {
                let back = if state.interface_mode.is_tenfoot() {
                    "type escape"
                } else {
                    "click \"All channels\""
                };
                state = stage_live(state, &[I(back)], &shot("return"), size);
                let s = &state.domains.ui.state.channels;
                assert!(s.save_attempt.is_none());
                assert_eq!(s.unresolved_saves.len(), 1);
            }
        }
        state = stage_live(
            state,
            &[I("click \"Retry save\"")],
            &shot("saved"),
            size,
        );
        let s = &state.domains.ui.state.channels;
        assert!(s.unresolved_saves.is_empty() && s.save_attempt.is_none());
        assert!(s.selected.is_some() && s.draft.is_none());
        let writes = api.channel_acceptance_save_requests();
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0], writes[1]);
        assert!(api.channel_acceptance_effects().is_empty());
        assert!(api.channel_acceptance_command_requests().is_empty());
    }
}
