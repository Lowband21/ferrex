//! Native empty-destination create/add and same-operation recovery, using isolated services.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::ui::{
        collection_save::{
            CollectionSaveFocus, LayerState, SaveActionKind, SavePhase,
        },
        tabs::TabId,
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use ferrex_core::api::types::collections::*;
use std::sync::Arc;

fn align_fixture_account(state: &mut State, api: &TestApiService) {
    let current = executor::block_on(api.fetch_current_user()).unwrap();
    if let crate::domains::auth::types::AuthenticationFlow::Authenticated {
        user,
        ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *user = current.clone();
    } else {
        panic!("native preset must be authenticated");
    }
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .user_id = current.id;
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_inline_collection_create_and_same_request_recovery() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    // All deletion here is restricted to this new in-memory test service.
    let initial = executor::block_on(
        api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap();
    for summary in initial.collections {
        executor::block_on(api.delete_collection(
            summary.identity.id,
            DeleteCollectionRequest {
                reason: None,
                expected_revision: Some(summary.version.revision),
            },
        ))
        .unwrap();
    }
    let mut state = PlayerScenario::DesktopLibraryHome.build(&config);
    state.api_service = api.clone();
    align_fixture_account(&mut state, &api);
    let history = (state.domains.ui.state.navigation.depth() as usize - 1);
    let size = Size::new(1280.0, 900.0);
    use Step::{Frames as F, Input as I};
    state = stage(
        state,
        &[
            I("move (128,280)"),
            I("click right"),
            F(64),
            I("click (128,350)"),
        ],
        &evidence.join("01-empty-chooser.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .is_some_and(|layer| layer.destinations.is_empty())
    );
    assert_eq!(
        state.domains.ui.state.collection_save.focus,
        Some(CollectionSaveFocus::Action(SaveActionKind::NewCollection))
    );
    assert_eq!(api.collection_create_attempts(), 0);
    let media = state.domains.ui.state.collection_save.media_id().unwrap();
    let title = state
        .domains
        .ui
        .state
        .collection_save
        .title()
        .unwrap_or_default()
        .to_owned();
    state = stage(
        state,
        &[I("type enter")],
        &evidence.join("02-suggested-name.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.state(),
        Some(LayerState::Naming)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .collection_save
            .new_collection_name()
            .map(str::to_owned)
            .unwrap_or_default(),
        title
    );
    state = stage(
        state,
        &[I("type enter")],
        &evidence.join("03-created-and-saved.png"),
        size,
    );
    let collection = state.domains.ui.state.collection_save.selected().unwrap();
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert_eq!(
        state.domains.ui.state.collection_save.selected(),
        Some(collection)
    );
    assert_eq!(api.collection_create_attempts(), 1);
    assert_eq!(api.collection_add_attempts(), 1);
    assert!(state.domains.ui.state.collection_save.can_undo());
    let undo = format!("click \"Undo saving {title}\"");
    state = stage(
        state,
        &[I(&undo)],
        &evidence.join("04-undo-keeps-collection.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    let detail = executor::block_on(api.get_collection_detail_for_edit(
        collection,
        GetCollectionDetailRequest::default(),
    ))
    .unwrap();
    assert_eq!(detail.collection.summary.title, title);
    let items = executor::block_on(api.list_collection_items_for_edit(
        collection,
        ListCollectionItemsRequest::default(),
    ))
    .unwrap();
    assert!(!items.items.iter().any(|item| item.media_id == media));
    let view = format!("click \"View {title}\"");
    state = stage(
        state,
        &[I(&view)],
        &evidence.join("05-empty-created-collection.png"),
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
        history
    );
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(state.domains.player.state.current_media.is_none());
    assert!(state.domains.player.state.current_media_id.is_none());
    assert!(!state.loading);

    // A separate fixture exercises editable input and a lost create response.
    // It uses the same production detail entry, modal, API effects and keyboard path.
    let recovery_api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let count_before = executor::block_on(
        recovery_api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap()
    .collections
    .len();
    let mut recovery = PlayerScenario::DesktopMovieDetail.build(&config);
    recovery.api_service = recovery_api.clone();
    align_fixture_account(&mut recovery, &recovery_api);
    recovery = stage(
        recovery,
        &[
            I("click \"Save to collection\""),
            I("click \"New collection\""),
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type \" evening\""),
        ],
        &evidence.join("07-edited-name.png"),
        size,
    );
    let name = format!(
        "{} evening",
        recovery
            .domains
            .ui
            .state
            .collection_save
            .title()
            .unwrap_or_default()
    );
    assert_eq!(
        recovery
            .domains
            .ui
            .state
            .collection_save
            .new_collection_name()
            .map(str::to_owned)
            .unwrap_or_default(),
        name
    );
    assert_eq!(
        recovery.domains.ui.state.collection_save.focus,
        Some(CollectionSaveFocus::NameField)
    );
    assert_eq!(
        recovery_api.collection_create_attempts(),
        0,
        "typing spaces must not activate Create"
    );
    recovery_api.lose_next_collection_create_response();
    recovery = stage(
        recovery,
        &[I("type enter")],
        &evidence.join("08-unconfirmed-creation.png"),
        size,
    );
    assert_eq!(
        recovery.domains.ui.state.collection_save.state(),
        Some(LayerState::CreationUncertain)
    );
    assert_eq!(recovery_api.collection_create_attempts(), 1);
    assert_eq!(recovery_api.collection_add_attempts(), 0);
    recovery = stage(
        recovery,
        &[
            I("click \"Close\""),
            // D24: Save on the title shows its unresolved creation, already
            // continuing the same request.
            I("click \"Save to collection\""),
            Step::Frames(20),
        ],
        &evidence.join("09-same-request-recovered.png"),
        size,
    );
    assert_eq!(
        recovery.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert_eq!(
        recovery
            .domains
            .ui
            .state
            .collection_save
            .destination_title(),
        Some(name.as_str())
    );
    assert_eq!(recovery_api.collection_create_attempts(), 2);
    assert_eq!(recovery_api.collection_add_attempts(), 1);
    let after = executor::block_on(
        recovery_api.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap();
    assert_eq!(
        after.collections.len(),
        count_before + 1,
        "same-request recovery must not create a second collection"
    );
    assert!(!recovery.domains.search.state.presentation.is_open());
    assert!(recovery.domains.player.state.current_media.is_none());
    assert!(recovery.domains.player.state.current_media_id.is_none());
    fs::write(evidence.join("proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "services": "new isolated in-memory APIs; production poster/detail entry, native modal, update and API effects",
        "verified": ["empty chooser from ordinary Home poster Save", "editable suggested name without required typing", "explicit create then add", "Undo retains empty collection", "View then Back restores Home", "typed spaces remain text input", "lost create response issues no add", "Close and reopen retain immutable request", "same-request recovery creates exactly one collection then saves"],
        "inputs": "actual pointer and keyboard except collection Back uses production NavigateBack; no injected form text or create completion messages",
        "renderer_recreated_between_captures": true,
        "same_application_and_api_state_retained_within_each_case": true,
        "not_established": ["live-server behavior", "process-restart recovery", "actual operating-system IME composition", "nonzero browse scroll", "phone/TV adaptation", "visual acceptance"]
    })).unwrap()).unwrap();
}
