//! Pointer entry through the production GPU poster, retaining the browse caller.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::ui::{
        collection_save::{LayerState, SavePhase},
        tabs::TabId,
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use ferrex_core::api::types::collections::ListCollectionItemsRequest;
use std::sync::Arc;

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_poster_save_preserves_browse_and_collection_return() {
    let _ = env_logger::builder().is_test(true).try_init();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopLibraryHome.build(&config);
    state.api_service = api.clone();
    let history_depth =
        (state.domains.ui.state.navigation.depth() as usize - 1);
    let size = Size::new(1280.0, 900.0);
    use Step::{Frames as W, Input as I};

    // Bounds inspected in the production DesktopLibraryHome capture: first
    // poster x29..227, y141..439. Its GPU text is not an iced_test text target.
    state = stage(
        state,
        &[I("move (128,280)"), I("click right"), W(64)],
        &evidence.join("01-poster-menu.png"),
        size,
    );
    let poster = state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("right-click must open the production flip menu");
    assert!(
        state.domains.ui.state.poster_menu_states[&poster]
            .angle
            .cos()
            < -0.95,
        "production frame ticks must finish flipping to the menu face"
    );
    state = stage(
        state,
        &[I("click (128,350)")],
        &evidence.join("02-chooser.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .map(|l| l.state),
        Some(LayerState::Choosing)
    );
    assert_eq!(
        state.domains.ui.state.collection_save.title(),
        Some("Aurora Transit")
    );
    let media = state.domains.ui.state.collection_save.media_id().unwrap();
    assert_eq!(*media.as_uuid(), poster.media_id);
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[I("click \"Close\"")],
        &evidence.join("03-cancel-to-browse.png"),
        size,
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Home);
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        history_depth
    );
    assert_eq!(api.collection_add_attempts(), 0);
    assert!(state.domains.ui.state.poster_menu_open.is_none());

    state = stage(
        state,
        &[
            I("move (128,280)"),
            I("click right"),
            W(64),
            I("click (128,350)"),
            I("type enter"),
            I("type tab"),
            I("type enter"),
        ],
        &evidence.join("04-saved-in-browse.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
    let collection = state.domains.ui.state.collection_save.selected().unwrap();
    let page = executor::block_on(api.list_collection_items(
        collection,
        ListCollectionItemsRequest::default(),
    ))
    .unwrap();
    assert_eq!(
        page.items
            .iter()
            .filter(|item| item.media_id == media)
            .count(),
        1
    );
    state = stage(
        state,
        &[I("click \"View Sample Collection\"")],
        &evidence.join("05-collection.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("06-back-to-browse.png"),
        size,
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Home);
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        history_depth
    );
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(state.domains.player.state.current_media.is_none());
    assert!(state.domains.player.state.current_media_id.is_none());
    assert!(!state.loading);
    fs::write(evidence.join("proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "services":"isolated in-memory API; production poster, views, updates and effects",
        "entry":"Home first movie → pointer right-click flip → Save",
        "verified":["pointer menu entry", "Save resolves original movie", "Cancel preserves browse route without writes", "accepted save adds exactly once with Undo available", "View collection then Back restores Home without reopening flip"],
        "inputs":"move then right-click (pinned parser silently drops spaced right-click coordinates), GPU menu position, chooser keyboard activation, pointer Close/View; Back uses production NavigateBack message",
        "animation":"harness delivers 64 production FrameTick messages per flip, each separated by at least 16ms task draining; wall time depends on headless work and is not a one-second timing proof; no angle/face injection",
        "continuous_reopen":"second right-click, all frame updates, visible Save click, destination selection and Save activation execute in one renderer stage",
        "renderer_recreated_between_captures":true,
        "same_application_and_api_state_retained":true,
        "not_established":["visual acceptance", "flip motion quality", "live server or media playback", "desktop keyboard poster entry", "nonzero scroll in this capture", "phone/TV adaptation"]
    })).unwrap()).unwrap();
}
