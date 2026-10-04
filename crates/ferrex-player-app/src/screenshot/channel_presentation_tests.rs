//! Short-viewport presentation and the new review-to-editor boundary.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::domains::ui::channels::{ChannelsMessage, authoring::Phase};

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
        &[Step::Input("click \"Edit program\"")],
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
        crate::infra::design_tokens::SizeProvider::new(
            crate::infra::design_tokens::ScalingContext::default()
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
