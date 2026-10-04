//! Content-first collection revisit with production effects and retained drafts.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::ui::{
        collections::{self, CollectionsMessage},
        tabs::{CollectionDetailLoadState, TabId, TabState},
        types::ViewState,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
};
use ferrex_core::api::types::collections::{
    CollectionManualAddItem, CollectionMediaScope, GetCollectionDetailRequest,
    ManualAddCollectionItemsRequest, UpdateCollectionRequest,
};
use ferrex_core::player_prelude::{MediaID, SeriesID, SeriesLike};
use std::sync::Arc;

fn message(value: CollectionsMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(value.into()))
}

#[test]
#[ignore = "visual capture requires native renderer and isolated XDG directories"]
fn native_collection_production_poster_gallery_capture() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let state = PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("expected native collection fixture"),
    };
    let state = stage(
        state,
        &[message(CollectionsMessage::ToggleEditor(collection))],
        &evidence.join("production-poster-gallery.png"),
        Size::new(1280.0, 900.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert!(
        !collections::collections_tab(&state)
            .unwrap()
            .editor_is_open(collection)
    );
}

#[test]
#[ignore = "diagnostic capture requires cached study JPEGs and native renderer"]
fn native_collection_cached_jpeg_gallery_capture() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let (state, _) = crate::app::presets::pair::fixture(&config);
    let collection = crate::app::presets::pair::collection_id();
    let state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::ViewCollection(collection).into(),
        ))],
        &evidence.join("cached-jpeg-gallery.png"),
        Size::new(1280.0, 900.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_landing_retains_drafts_and_recovers_conflicts() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopMovieDetail.build(&config);
    state.api_service = api.clone();
    let origin = format!("{:?}", state.domains.ui.state.view);
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(
        state,
        &[
            I("click \"Save to collection\""),
            I("type enter"),
            I("type tab"),
            I("type enter"),
            I("click \"View Sample Collection\""),
        ],
        &evidence.join("01-members-first.png"),
        size,
    );
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("expected collection revisit"),
    };
    assert!(
        !collections::collections_tab(&state)
            .unwrap()
            .editor_is_open(collection)
    );
    // Add one real seeded series through the isolated API so the gallery must
    // render both production movie and series poster requests, plus the two
    // existing unknown-metadata sample members. No live service is used.
    let series = match state.tab_manager.get_tab(TabId::Home).unwrap() {
        TabState::Home(home) => SeriesID(home.recent_series[0]),
        _ => panic!("expected seeded Home series"),
    };
    let series_title = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_yoke(&MediaID::Series(series))
        .unwrap()
        .get()
        .title()
        .to_string();
    executor::block_on(api.update_collection(
        collection,
        UpdateCollectionRequest {
            media_scope: Some(CollectionMediaScope::All),
            ..Default::default()
        },
    ))
    .unwrap();
    executor::block_on(api.manual_add_collection_items(
        collection,
        ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id: MediaID::Series(series),
                title_override: Some(series_title.clone()),
                position: None,
            }],
            duplicate_policy: None,
            expected_revision: None,
        },
    ))
    .unwrap();
    state = stage(
        state,
        &[message(CollectionsMessage::ReloadAfterConflict(collection))],
        &evidence.join("01b-mixed-production-posters.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().item_states[&collection]
            .items
            .len(),
        4
    );
    // The native capture fixes this viewport's movie poster at x=482..681,
    // y=286..583. Click its artwork away from the shader's Play/Menu controls;
    // this exercises shader/button event routing, not only the caption target.
    state = stage(
        state,
        &[I("click (520,350)")],
        &evidence.join("02-inspect-saved-member.png"),
        size,
    );
    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("03-return-to-members.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );

    let series_click = format!("click {series_title:?}");
    state = stage(
        state,
        &[I(&series_click)],
        &evidence.join("03b-inspect-series-member.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::SeriesDetail { series_id, .. } if series_id == series)
    );
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("03c-return-from-series.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().item_states[&collection]
            .items
            .len(),
        4
    );

    let draft = "Evenings to return to";
    state = stage(
        state,
        &[
            I("click \"Edit collection\""),
            message(CollectionsMessage::EditTitleChanged(
                collection,
                draft.into(),
            )),
            I("click \"Close editor\""),
        ],
        &evidence.join("04-draft-retained-closed.png"),
        size,
    );
    let tab = collections::collections_tab(&state).unwrap();
    assert!(!tab.editor_is_open(collection));
    assert_eq!(tab.edit_forms[&collection].title, draft);
    assert!(tab.edit_forms[&collection].is_dirty);
    state = stage(
        state,
        &[I("click \"Edit collection\"")],
        &evidence.join("05-resumed-draft.png"),
        size,
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().edit_forms[&collection]
            .title,
        draft
    );
    let prior = executor::block_on(api.get_collection_detail(
        collection,
        GetCollectionDetailRequest::default(),
    ))
    .unwrap();
    executor::block_on(api.update_collection(
        collection,
        UpdateCollectionRequest {
            title: Some("A concurrent rename".into()),
            expected_revision: Some(prior.collection.summary.version.revision),
            ..Default::default()
        },
    ))
    .unwrap();
    state = stage(
        state,
        &[I("click \"Save metadata\""), I("click \"Close editor\"")],
        &evidence.join("06-conflict-visible-closed.png"),
        size,
    );
    let form =
        &collections::collections_tab(&state).unwrap().edit_forms[&collection];
    assert!(form.conflict && form.is_dirty && form.error.is_some());
    assert_eq!(form.title, draft);
    state = stage(
        state,
        &[I("click \"Edit collection\""), I("click \"Reload latest\"")],
        &evidence.join("07-latest-replaces-draft.png"),
        size,
    );
    let form =
        &collections::collections_tab(&state).unwrap().edit_forms[&collection];
    assert_eq!(form.title, "A concurrent rename");
    assert!(!form.is_dirty && !form.conflict);
    state = stage(
        state,
        &[
            message(CollectionsMessage::EditTitleChanged(
                collection,
                draft.into(),
            )),
            I("click \"Save metadata\""),
            I("click \"Close editor\""),
        ],
        &evidence.join("08-renamed-collection.png"),
        size,
    );
    let tab = collections::collections_tab(&state).unwrap();
    match tab.detail_state(collection) {
        CollectionDetailLoadState::Loaded(detail) => {
            assert_eq!(detail.summary.title, draft);
        }
        other => panic!("expected loaded collection detail, got {other:?}"),
    }
    assert!(!tab.edit_forms[&collection].is_dirty);
    assert_eq!(tab.item_states[&collection].items.len(), 4);
    let saved = executor::block_on(api.get_collection_detail(
        collection,
        GetCollectionDetailRequest::default(),
    ))
    .unwrap();
    assert_eq!(saved.collection.summary.title, draft);
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::NavigateBack.into(),
        ))],
        &evidence.join("09-origin-detail.png"),
        size,
    );
    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    fs::write(evidence.join("native-collection-landing-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "services":"isolated in-memory ApiService, production view/update/effects; no live account writes",
        "entry":"movie detail → Save → View collection",
        "verified":["production shader movie/series posters plus unknown-metadata fallbacks", "saved movie visible and artwork-pointer-openable without scrolling", "movie detail returns to collection", "exact seeded series caption-pointer inspection returns to same collection", "Close editor preserves dirty metadata draft", "reopen restores draft", "concurrent rename produces conflict", "conflict remains visible with editor closed", "Reload latest explicitly replaces draft", "reapplied rename succeeds without changing membership", "Back restores original title"],
        "artwork":"generated gradient seed pixels for known movie/series; unknown-metadata production placeholders; final catalogue artwork aesthetics not established",
        "capture":"retained production view presented three times on the same native renderer/UI, 800ms apart, for atlas transfer and the default shader fade; no artwork or animation overrides",
        "draft_input":"production EditTitleChanged message; text typing not exercised",
        "back_input":"production NavigateBack message; global keyboard Back not exercised",
        "renderer_recreated_between_captures":true,
        "same_application_and_api_state_retained":true,
        "screenshots":12,
        "not_established":["live server", "phone/TV", "all manual-editor account/callback races", "arbitrary collection scale and scrolling"]
    })).unwrap()).unwrap();
}
