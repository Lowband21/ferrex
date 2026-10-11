//! Real production navigation/reducer/render journey over declared isolated media.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::domains::ui::{
    library_ui::LibraryUiMessage,
    shell_ui::{Destination, Scope, UiShellMessage},
    types::ViewState,
    views::library_surface::{SurfaceId, ViewMode},
};
use ferrex_core::player_prelude::{LibraryType, MediaID};

fn shell(message: UiShellMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(message.into()))
}

#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_library_surface_entry_detail_collection_return() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("collection fixture"),
    };
    // Explicit fixture provenance: these installed carts are locally known; the
    // receipt deliberately makes no server-exhaustiveness claim.
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                crate::infra::repository::CatalogueReceipt {
                    origin: crate::infra::repository::CatalogueOrigin::Online,
                    authority: Some(grant.clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts);
    let library = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.library_type == LibraryType::Movies)
        .unwrap()
        .id;
    let cards =
        crate::domains::ui::views::library::catalogue_cards(&state).unwrap();
    assert!(
        !cards.is_empty(),
        "fixture must drive real catalogue presentation"
    );
    let movie = cards
        .iter()
        .find_map(|c| match c.media?.media_id {
            MediaID::Movie(id) => Some(id),
            _ => None,
        })
        .unwrap();
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::Home)),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::BrowseAll,
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("01-home-entry.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Browse\"")],
        &output.join("02-browse-all-posters.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    state = stage(
        state,
        &[
            Step::Input("move (150,400)"),
            Step::Input("click right"),
            Step::Frames(64),
        ],
        &output.join("02b-poster-backface.png"),
        Size::new(1440.0, 900.0),
    );
    let flipped = state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("production right-click opens poster backface");
    assert!(
        state.domains.ui.state.poster_menu_states[&flipped]
            .angle
            .cos()
            < -0.95
    );
    let close_flip =
        DomainMessage::Ui(crate::domains::ui::messages::UiMessage::PosterMenu(
            crate::domains::ui::menu::PosterMenuMessage::Close(flipped),
        ));

    state = stage(
        state,
        &[
            Step::Message(close_flip),
            Step::Frames(64),
            Step::Input("click \"Wide\""),
        ],
        &output.join("03-browse-all-wide-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(
        state.domains.ui.state.library_surfaces.preferences.browse,
        ViewMode::Wide
    );
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::Browse(
                library,
            ))),
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("04-library-detail-return-wide.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[shell(UiShellMessage::ViewCollection(collection))],
        &output.join("05-opened-collection.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("06-collection-detail-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==collection)
    );
    state = stage(
        state,
        &[
            shell(UiShellMessage::NavigateBack),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::Library(library),
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("07-library-caller-posters-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::BrowseAll)),
            shell(UiShellMessage::ViewCollection(collection)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("08-browse-all-collection-return.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    // Missing art uses a real qualified record with absent IIDs, not a broken URL.
    if let Ok(ferrex_core::player_prelude::Media::Movie(mut missing)) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Movie(movie))
    {
        missing.details.primary_poster_iid = None;
        missing.details.primary_backdrop_iid = None;
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(
                ferrex_core::player_prelude::Media::Movie(missing),
                &library,
            )
            .unwrap();
        state.domains.ui.state.movie_yoke_cache.remove(&movie.0);
    }
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            LibraryUiMessage::SetViewMode(SurfaceId::BrowseAll, ViewMode::Wide)
                .into(),
        ))],
        &output.join("08b-missing-art-wide.png"),
        Size::new(900.0, 600.0),
    );
    state = stage(
        state,
        &[shell(UiShellMessage::OpenSearchOverlayWithSeed(
            "Quiet science fiction".into(),
        ))],
        &output.join("09-discovery-caller-entry.png"),
        Size::new(1440.0, 900.0),
    );
    // Declared read-only Discovery proposal fixture. No Journal, recovery command,
    // API submission or inference is manufactured. The exercised behavior is the
    // production child-navigation/restore of that existing caller.
    use ferrex_core::api::types::semantic_discovery::{
        DiscoveryProposal, DiscoveryRequest,
    };
    let proposal_id = uuid::Uuid::new_v4();
    let grant = state.content_access.clone().unwrap();
    state.domains.search.state.discovery = Some(DiscoveryProposal {
        selection_contract_version: None,
        eligibility: None,
        query_plan: None,
        evaluation: None,
        id: proposal_id,
        run_id: uuid::Uuid::new_v4(),
        owner_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        request: DiscoveryRequest {
            request_id: uuid::Uuid::new_v4(),
            pipeline: Default::default(),
            prompt: "Quiet science fiction".into(),
            library_ids: vec![library],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 8,
            use_watch_history: false,
            language: None,
        },
        candidates: vec![],
        reference_context: vec![],
        coverage: Default::default(),
        choices: vec![],
        notices: vec![],
        model: "declared native navigation fixture".into(),
    });
    let generation = state.domains.search.state.generation;
    let session = state.domains.ui.state.search_sessions.active;
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewCollection(collection)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("10-discovery-collection-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(state.domains.search.state.presentation.is_open());
    assert_eq!(state.domains.search.state.query, "Quiet science fiction");
    assert_eq!(state.domains.search.state.generation, generation);
    assert_eq!(state.domains.ui.state.search_sessions.active, session);
    assert_eq!(
        state.domains.search.state.discovery.as_ref().unwrap().id,
        proposal_id
    );
}

#[test]
#[ignore = "native renderer, isolated XDG and existing curated cinema assets required"]
fn native_library_surface_curated_art_reference() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                crate::infra::repository::CatalogueReceipt {
                    origin: crate::infra::repository::CatalogueOrigin::Online,
                    authority: Some(grant.clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts);
    assert!(
        crate::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .len()
            >= 7
    );
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::BrowseAll)),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::BrowseAll,
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("11-curated-posters-desktop.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Wide\"")],
        &output.join("12-curated-wide-desktop.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[],
        &output.join("13-curated-wide-short.png"),
        Size::new(900.0, 600.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Posters\"")],
        &output.join("14-curated-posters-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
}

#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_library_surface_post_save_collection_return() {
    use crate::domains::ui::{
        collection_save::CollectionSaveOutcome, tabs::TabId,
    };
    use crate::infra::testing::stubs::TestApiService;
    use std::sync::Arc;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopMovieDetail.build(&config);
    api.set_content_access_snapshot(state.content_access.clone());
    state.api_service = api.clone();
    let origin = format!("{:?}", state.domains.ui.state.view);
    let scope = state.domains.ui.state.scope;
    let tab = state.tab_manager.active_tab_id();
    let library = state.domains.ui.state.current_library_id;
    let depth = state.domains.ui.state.navigation_history.len();
    let size = Size::new(1440.0, 900.0);
    state = stage(
        state,
        &[],
        &output.join("15a-post-save-detail-entry.png"),
        size,
    );
    state = stage(
        state,
        &[
            Step::Input("click \"Save to collection\""),
            Step::Input("type enter"),
            Step::Input("type tab"),
            Step::Input("type enter"),
        ],
        &output.join("15-post-save-receipt.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome,
        Some(CollectionSaveOutcome::Added)
    );
    assert_eq!(api.collection_add_attempts(), 1);
    let collection = state.domains.ui.state.collection_save.selected.unwrap();
    let MediaID::Movie(movie) =
        state.domains.ui.state.collection_save.media_id.unwrap()
    else {
        panic!("movie fixture")
    };
    state = stage(
        state,
        &[Step::Input("click \"View Sample Collection\"")],
        &output.join("16-post-save-collection.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    let workspace = &crate::domains::ui::collections::collections_tab(&state)
        .unwrap()
        .workspaces[&collection];
    let published = workspace
        .published
        .as_ref()
        .expect("fenced Revisit observed");
    assert_eq!(published.detail.summary.identity.id, collection);
    assert!(
        !published.complete,
        "paginated reads are not an atomic edit snapshot"
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("17-post-save-nested-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    state = stage(
        state,
        &[shell(UiShellMessage::NavigateBack)],
        &output.join("18-post-save-caller-return.png"),
        size,
    );
    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    assert_eq!(state.domains.ui.state.scope, scope);
    assert_eq!(state.tab_manager.active_tab_id(), tab);
    assert_eq!(state.domains.ui.state.current_library_id, library);
    assert_eq!(state.domains.ui.state.navigation_history.len(), depth);
    assert!(state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
}
