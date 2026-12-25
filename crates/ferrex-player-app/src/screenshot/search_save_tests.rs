//! Ordinary in-app search uses the production Save chooser and exact caller return.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    domains::{
        search::{
            SearchMessage, SearchPresentation, SearchResponse, SearchService,
        },
        ui::{
            collection_save::{CollectionSaveFocus, SavePhase},
            types::ViewState,
        },
    },
    infra::{
        api_types::Media, services::api::ApiService,
        testing::stubs::TestApiService,
    },
};
use ferrex_core::{
    api::types::collections::{
        CollectionOwnerType, GetCollectionDetailRequest,
        ListCollectionItemsRequest, ListCollectionsRequest,
    },
    player_prelude::MediaOps,
    query::types::SearchField,
};
use ferrex_model::{MediaID, MovieID};
use std::sync::Arc;

// Inspect real production widget layout through public Iced APIs. These bounds
// are independent of the production scroll formula and fail for hidden rows.
fn assert_selected_row_visible(state: &State, size: Size) -> serde_json::Value {
    let selected = state.domains.search.state.selected_index.unwrap();
    let element =
        crate::domains::ui::views::components::view_search_overlay(state)
            .unwrap();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: iced::Font::MONOSPACE,
            ..Default::default()
        },
        size,
        element,
    );
    let row = ui
        .find(iced_test::selector::id(format!("search-result:{selected}")))
        .unwrap();
    let viewport = ui
        .find(iced_test::selector::id(
            crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
        ))
        .unwrap();
    let visible = row
        .visible_bounds()
        .expect("selected result must be on screen");
    let window = viewport.visible_bounds().unwrap();
    let target = crate::domains::ui::collection_save::search_media_id(
        state
            .domains
            .search
            .state
            .get_selected()
            .unwrap()
            .media_ref
            .as_ref()
            .unwrap(),
    )
    .unwrap();
    let save = ui
        .find(iced_test::selector::id(format!(
            "search-save:{}",
            target.as_uuid()
        )))
        .unwrap();
    let save_visible = save.visible_bounds().expect("Save must be visible");
    assert!(
        save_visible.width + 0.5 >= save.bounds().width
            && save_visible.height + 0.5 >= save.bounds().height,
        "entire Save control must be visible"
    );
    assert!(
        save_visible.x + save_visible.width <= window.x + window.width - 12.0,
        "Save must clear the existing10px overlay scrollbar and2px gap"
    );

    assert!(
        visible.height + 0.5 >= row.bounds().height,
        "selected row must be fully visible: {row:?}"
    );
    assert!(
        visible.width + 0.5 >= row.bounds().width,
        "adjacent Save must fit horizontally: {row:?}"
    );
    assert!(
        visible.y + 0.5 >= window.y
            && visible.y + visible.height <= window.y + window.height + 0.5
    );
    let iced_test::selector::Target::Scrollable { translation, .. } = viewport
    else {
        panic!("results must be a real Scrollable")
    };
    assert!(
        (translation.y - state.domains.search.state.window_scroll_offset).abs()
            < 0.5,
        "restored model offset must equal the actual widget offset"
    );
    serde_json::json!({"selected":selected,"row":{"x":visible.x,"y":visible.y,"width":visible.width,"height":visible.height},"viewport":{"x":window.x,"y":window.y,"width":window.width,"height":window.height},"save":{"x":save_visible.x,"y":save_visible.y,"width":save_visible.width,"height":save_visible.height},"actual_scroll":translation.y})
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_search_keyboard_save_revisit_restores_exact_results() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let style_reload =
        std::env::var_os("FERREX_SEARCH_SAVE_STYLE_RELOAD").is_some();
    let source_path = temp.path().join("tokens.json");
    let mut source: ferrex_design::DesignBundle =
        serde_json::from_str(include_str!("../../../../design/tokens.json"))
            .unwrap();
    source.revision = "search-save-surfaces-before".into();
    fs::write(&source_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let mut state = if style_reload {
        crate::design_preview::boot(
            &config,
            &crate::design_preview::DesignPreviewConfig {
                bundle: source_path.clone(),
                scenario: PlayerScenario::DesktopLibraryHome,
                viewport: Size::new(1280.0, 900.0),
                capture_dir: evidence.clone(),
                auto_capture: false,
                session_checkpoint: None,
            },
        )
        .0
    } else {
        PlayerScenario::DesktopLibraryHome.build(&config)
    };
    if style_reload {
        state.domains.ui.state.scaling_context.set_user_scale(1.25);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    }
    state.api_service = api.clone();
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    crate::connection::testing::bind(&mut state);
    // A generic system collection is read-only. Exercise the same owner
    // admission and the same writable manual destination as a real Save.
    let account = state.content_access.as_ref().unwrap().account_id;
    let editable = executor::block_on(async {
        let id = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections[0]
            .identity
            .id;
        let mut detail = api
            .get_collection_detail(id, GetCollectionDetailRequest::default())
            .await
            .unwrap()
            .collection;
        let items = api
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest::default(),
            )
            .await
            .unwrap()
            .items;
        detail.summary.owner.owner_type = CollectionOwnerType::User;
        detail.summary.owner.user_id = Some(account);
        api.upsert_collection(detail, items);
        id
    });
    let target = MediaID::Movie(MovieID(uuid::Uuid::from_u128(
        0x2000_0000_0000_7000_8000_0000_0000_0000,
    )));
    let accessor = &state.domains.library.state.repo_accessor;
    let mut media = accessor.get_all_media().unwrap();
    // The home fixture has two films. Add server-only movie cards so the
    // selected Movies page actually scrolls without counting series episodes.
    let Media::Movie(template) = accessor.get(&target).unwrap() else {
        unreachable!()
    };
    for (index, title) in [
        "After the rain",
        "Second act",
        "Blue harbour",
        "Polar lights",
        "Autumn road",
        "Red sails",
        "Last train",
        "Across the lake",
    ]
    .into_iter()
    .enumerate()
    {
        let mut movie = template.clone();
        movie.id = MovieID(uuid::Uuid::from_u128(
            0x2040_0000_0000_7000_8000_0000_0000_0000 + index as u128,
        ));
        movie.title = title.into();
        movie.details.title = title.to_owned();
        movie.tmdb_id = 70_000 + index as u64;
        movie.details.id = movie.tmdb_id;
        media.push(Media::Movie(movie));
    }
    let mut results: Vec<SearchResponse> = media
        .into_iter()
        .map(|media| {
            let title = match &media {
                Media::Movie(m) => m.title.to_string(),
                Media::Series(s) => s.title.to_string(),
                Media::Season(s) => {
                    format!("Signal Grove · Season {}", s.season_number.value())
                }
                Media::Episode(e) => e.details.name.clone(),
            };
            SearchResponse {
                media_ref: Some(media.clone()),
                title,
                subtitle: Some(
                    match &media {
                        Media::Movie(_) => "Movie",
                        Media::Series(_) => "Series",
                        Media::Season(_) => "Season",
                        Media::Episode(_) => "Episode",
                    }
                    .into(),
                ),
                year: None,
                poster_url: None,
                match_label: "Fixture title match".into(),
                search_match: None,
                group_id: match &media {
                    Media::Movie(m) => format!("movie:{}", m.id),
                    Media::Series(s) => format!("series:{}", s.id),
                    Media::Season(s) => format!("series:{}", s.series_id),
                    Media::Episode(e) => format!("series:{}", e.series_id),
                },
                is_episode_match: matches!(&media, Media::Episode(_)),
                discovery_facts: Vec::new(),
                discovery_interpretation: None,
                discovery_selection_rationale: None,
                match_field: SearchField::All,
                library_id: None,
            }
        })
        .collect();
    // Exercise the selected Movies page through the server-card transport.
    // The retired local search cache is deliberately not a source of results.
    use ferrex_core::api::types::search::{
        GlobalSearchCard, GlobalSearchEpisode, GlobalSearchGroup,
        GlobalSearchMatch, GlobalSearchMatchTier, GlobalSearchResponse,
    };
    let card = |row: &SearchResponse| {
        let media = row.media_ref.clone().unwrap();
        let library_id = match &media {
            Media::Movie(m) => m.library_id,
            Media::Series(m) => m.library_id,
            Media::Season(m) => m.library_id,
            Media::Episode(m) => m.library_id,
        };
        GlobalSearchCard {
            id: media.media_id().as_uuid().to_string(),
            media_id: media.media_id(),
            library_id,
            title: row.title.clone(),
            subtitle: row.subtitle.clone(),
            year: row.year.and_then(|year| year.try_into().ok()),
            poster_iid: None,
            poster_path: None,
            media,
        }
    };
    let matched = || GlobalSearchMatch {
        tier: GlobalSearchMatchTier::FullToken,
        field: SearchField::All,
        label: "Fixture title match".into(),
    };
    results.sort_by_key(|r| {
        r.media_ref
            .as_ref()
            .and_then(crate::domains::ui::collection_save::search_media_id)
            == Some(target)
    });
    let groups: Vec<_> = results
        .iter()
        .filter(|r| matches!(r.media_ref, Some(Media::Movie(_))))
        .map(|row| {
            let episodes: Vec<_> = results
                .iter()
                .filter(|r| r.is_episode_match && r.group_id == row.group_id)
                .map(|r| GlobalSearchEpisode {
                    card: card(r),
                    matched: matched(),
                })
                .collect();
            GlobalSearchGroup {
                id: row.group_id.clone(),
                card: card(row),
                primary_match: Some(matched()),
                total_matching_episodes: episodes.len(),
                episodes,
            }
        })
        .collect();
    let count: usize = groups.iter().map(|g| 1 + g.episodes.len()).sum();
    assert!(count > 5);
    let group_count = groups.len();
    api.set_global_search_response(GlobalSearchResponse {
        groups,
        total_groups: group_count,
        next_cursor: None,
        policy_revision: 1,
        group_type: Some(
            ferrex_core::api::types::search::GlobalSearchGroupType::Movie,
        ),
    });
    state.domains.search.service =
        Arc::new(SearchService::new(Some(api.clone()), None));
    // Search is allowed to return cards that have never arrived in a library
    // batch. Saving one must use that exact returned card, even from cold cache.
    state
        .domains
        .library
        .state
        .repo_accessor
        .delete(&target)
        .unwrap();
    let origin = state.tab_manager.active_tab_id();
    let size = Size::new(1280.0, 900.0);
    use Step::{Frames as W, Input as I, Message as M};
    state = stage(
        state,
        &[
            M(DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into())),
            W(2),
        ],
        &evidence.join("00-new-search.png"),
        size,
    );
    // Opening Search creates a fresh session. Set the non-default option on
    // that session before typing so Save and Back must retain it.
    state.domains.search.state.search_fields = vec![SearchField::All];
    state.domains.search.state.fuzzy_matching = false;
    let input = super::collection_save_tests::click_control(
        &state,
        size,
        crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
    );
    state = stage(
        state,
        &[I(&input), I("type \"a\""), I("type enter"), W(6)],
        &evidence.join("01-typed-query.png"),
        size,
    );
    let depth = state.domains.ui.state.navigation.depth();
    let session = state.domains.ui.state.search_sessions.active;
    let same_page = |state: &State| {
        assert!(matches!(state.domains.ui.state.view,
            ViewState::Search(crate::domains::ui::search_sessions::Route::Results(id)) if id == session));
        assert_eq!(state.domains.ui.state.search_sessions.active, session);
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Page
        );
        assert_eq!(state.domains.ui.state.navigation.depth(), depth);
        assert_eq!(state.tab_manager.active_tab_id(), origin);
    };
    same_page(&state);
    assert!(!state.domains.search.state.fuzzy_matching);
    assert_eq!(state.domains.search.state.query, "a");
    assert_eq!(state.domains.search.state.results.len(), count);
    assert!(!api.global_search_requests().is_empty());
    state = stage(
        state,
        &[I("type tab")],
        &evidence.join("02-result-focus.png"),
        size,
    );
    assert_eq!(state.domains.search.state.selected_index, Some(0));
    assert!(state.domains.search.state.escape_pending);
    assert!(!state.domains.search.state.save_focused);
    // The pinned parser cannot emit arrow keys. These are explicit production
    // navigation messages, not an assertion that physical arrows were replayed.
    let mut moves: Vec<_> = (1..count)
        .map(|_| M(DomainMessage::Search(SearchMessage::SelectNext)))
        .collect();
    // A complete real Tab cycle also delivers widget events after the explicit
    // navigation messages (the emulator does not broadcast redraw events).
    moves.extend([
        I("type tab"),
        I("type tab"),
        I("type tab"),
        I("release tab"),
    ]);
    state = stage(
        state,
        &moves,
        &evidence.join("03-scrolled-target.png"),
        size,
    );
    assert_eq!(state.domains.search.state.selected_index, Some(count - 1));
    let offset = state.domains.search.state.window_scroll_offset;
    assert!(
        offset > 0.0,
        "real production selection must scroll the results"
    );
    let selected_bounds = assert_selected_row_visible(&state, size);
    if std::env::var_os("FERREX_SEARCH_SAVE_GUTTER_CAPTURE_ONLY").is_some() {
        state = stage(
            state,
            &[I("type tab")],
            &evidence.join("04-focused-save.png"),
            size,
        );
        assert!(state.domains.search.state.save_focused);
        let focused_bounds = assert_selected_row_visible(&state, size);
        assert_eq!(api.collection_add_attempts(), 0);
        fs::write(evidence.join("gutter-render-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
            "scope":"focused final gutter render; full mutation/return journey is recorded separately",
            "actual_keys":["open Search from the header","query typing","Tab result/Save/query traversal","Tab focuses Save"],
            "controller_messages":["SelectNext"],"measured_widget_bounds":[selected_bounds,focused_bounds],"writes":0,
        })).unwrap()).unwrap();
        return;
    }

    state = stage(
        state,
        &[I("type tab"), I("type enter"), W(6)],
        &evidence.join("04-search-save-chooser.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state.domains.ui.state.collection_save.media_id(),
        Some(target)
    );
    assert_eq!(
        state.domains.ui.state.collection_save.title(),
        Some("Aurora Transit")
    );
    same_page(&state);
    let collection = ferrex_core::api::types::collections::CollectionId(
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .unwrap()
            .destinations
            .first()
            .expect("the current viewer’s manual collection")
            .key
            .0,
    );
    assert_eq!(collection, editable);
    assert_eq!(
        state.domains.ui.state.collection_save.focus,
        Some(CollectionSaveFocus::Destination(collection))
    );
    if style_reload {
        verify_warm_surface_reload(
            state,
            &api,
            &source_path,
            source,
            &evidence,
            size,
            target,
            offset,
            selected_bounds,
        );
        return;
    }
    state = stage(
        state,
        &[I("type escape")],
        &evidence.join("04a-cancel-search-return.png"),
        size,
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    same_page(&state);
    assert!(!state.domains.search.state.fuzzy_matching);
    assert_eq!(state.domains.search.state.query, "a");
    assert_eq!(state.domains.search.state.selected_index, Some(count - 1));
    assert!(state.domains.search.state.save_focused);
    assert!(
        (state.domains.search.state.window_scroll_offset - offset).abs() < 0.5
    );
    assert_eq!(api.collection_add_attempts(), 0);
    let cancel_bounds = assert_selected_row_visible(&state, size);
    state = stage(
        state,
        &[I("type enter"), W(6)],
        &evidence.join("04b-reopened-chooser.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state.domains.ui.state.collection_save.media_id(),
        Some(target)
    );
    // Modal keyboard remains the existing production path; it cannot navigate
    // background search or silently overwrite the original title/request.
    state = stage(
        state,
        &[I("type enter"), I("type tab"), I("type enter"), W(6)],
        &evidence.join("05-saved.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
    let page = executor::block_on(api.list_collection_items(
        collection,
        ListCollectionItemsRequest::default(),
    ))
    .unwrap();
    assert_eq!(
        page.items.iter().filter(|i| i.media_id == target).count(),
        1
    );
    state = stage(
        state,
        &[I("click \"View Sample Collection\""), W(6)],
        &evidence.join("06-collection-revisit.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==collection)
    );
    assert!(!state.domains.search.state.presentation.is_open());
    state = stage(
        state,
        &[M(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))],
        &evidence.join("07-exact-search-return.png"),
        size,
    );
    same_page(&state);
    let search = &state.domains.search.state;
    assert_eq!(search.query, "a");
    assert_eq!(search.search_fields, vec![SearchField::All]);
    assert!(!search.fuzzy_matching);
    assert_eq!(search.selected_index, Some(count - 1));
    assert!(search.save_focused);
    assert!((search.window_scroll_offset - offset).abs() < 0.5);
    assert_eq!(api.collection_add_attempts(), 1);
    assert!(state.domains.player.state.current_media_id.is_none());
    let returned_bounds = assert_selected_row_visible(&state, size);
    // Actual Tab back to the query followed by typing proves restored focus;
    // a state-only assignment cannot make the real text input accept this edit.
    state = stage(
        state,
        &[I("type tab"), I("type \"z\"")],
        &evidence.join("08-returned-query-edit.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "az");
    fs::write(evidence.join("proof.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "services":"isolated TestApiService; deterministic server cards through current SearchService; production search widgets/Save/effects",
        "actual_keys":["open Search from the header","typed initial query","Tab enters selected results","Tab focuses adjacent Save","Enter opens Save","Escape Cancel restores exact search and Enter reopens same Save target","chooser destination/Submit Tab/Enter","return Tab restores query focus and typed edit"],
        "controller_messages":["SelectNext drives nonzero results scroll because pinned parser lacks arrows","NavigateBack returns from collection"],
        "verified":["exact canonical media and one accepted membership addition","query, search fields, fuzzy flag, selected result, Save focus and nonzero results scroll retained","Cancel and collection revisit return to the original Search page","restored actual text input accepts query editing","no playback"],
        "not_established":["physical arrow/Ctrl+S replay","live server","restart","detached search window","phone/TV/ten-foot parity","all browse filter variants"],
        "measured_widget_bounds":[selected_bounds,cancel_bounds,returned_bounds],"search_scroll":offset,"result_count":count,"media_id":target.as_uuid(),"collection_id":collection.0
    })).unwrap()).unwrap();
}

/// A focused retained-state branch of the existing canonical Search/Save gate.
/// Only the headless renderer is recreated between captures, never the fixture,
/// API, selected caller, or design generation. No membership write occurs.
fn verify_warm_surface_reload(
    mut state: State,
    api: &Arc<TestApiService>,
    source_path: &Path,
    mut source: ferrex_design::DesignBundle,
    evidence: &Path,
    size: Size,
    target: MediaID,
    offset: f32,
    selected_bounds: serde_json::Value,
) {
    use crate::infra::design_preview::DesignPreviewMessage as Preview;
    use Step::{Frames as W, Input as I, Message as M};
    let generation = state.design_preview.as_ref().unwrap().generation;
    let selected = state.domains.search.state.selected_index;
    let context = state.domains.ui.state.scaling_context;
    assert_eq!(context.effective_scale(), 1.25);
    let identity = api.clone();
    let dialog = || "collection-save-dialog";
    let bounds = |state: &State| {
        let element =
            crate::domains::ui::views::collection_save::view_collection_save(
                state,
            )
            .unwrap();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: iced::Font::MONOSPACE,
                ..Default::default()
            },
            size,
            element,
        );
        ui.find(iced_test::selector::id(dialog())).unwrap().bounds()
    };
    let modal_bounds = bounds(&state);
    let before_metadata: serde_json::Value =
        serde_json::from_str(&crate::design_preview::capture_metadata(&state))
            .unwrap();
    source.revision = "search-save-surfaces-palette".into();
    for (key, value) in [
        ("color.background", "#1A1115"),
        ("color.surface", "#38262C"),
        ("color.text.primary", "#FFF3DC"),
        ("color.text.secondary", "#D2BBA6"),
        ("color.accent", "#A2593F"),
        ("color.focus", "#F9CC8B"),
    ] {
        source.tokens.get_mut(key).unwrap().value = serde_json::json!(value);
    }
    fs::write(source_path, serde_json::to_vec(&source).unwrap()).unwrap();
    state = stage(
        state,
        &[M(DomainMessage::DesignPreview(Preview::Reload))],
        &evidence.join("05-palette-save.png"),
        size,
    );
    assert_eq!(
        bounds(&state),
        modal_bounds,
        "palette must not change modal layout"
    );
    let palette_pixels = changed_pixels_in_bounds(
        &evidence.join("04-search-save-chooser.png"),
        &evidence.join("05-palette-save.png"),
        modal_bounds,
    );
    assert!(
        palette_pixels > 1000,
        "palette must change actual Save product pixels"
    );
    source.revision = "search-save-surfaces-radius".into();
    for (key, value) in [("radius.card", 3), ("radius.control", 2)] {
        source.tokens.get_mut(key).unwrap().value =
            serde_json::json!({"value":value,"unit":"logical"});
    }
    fs::write(source_path, serde_json::to_vec(&source).unwrap()).unwrap();
    state = stage(
        state,
        &[M(DomainMessage::DesignPreview(Preview::Reload))],
        &evidence.join("06-radius-save.png"),
        size,
    );
    assert_eq!(
        bounds(&state),
        modal_bounds,
        "radii must not change modal layout"
    );
    let radius_pixels = changed_pixels_in_bounds(
        &evidence.join("05-palette-save.png"),
        &evidence.join("06-radius-save.png"),
        modal_bounds,
    );
    assert!(
        radius_pixels > 100,
        "radius-only revision must change real rounded-edge pixels"
    );
    let accepted = state
        .design_preview
        .as_ref()
        .unwrap()
        .bundle
        .clone()
        .unwrap();
    let save_metadata: serde_json::Value =
        serde_json::from_str(&crate::design_preview::capture_metadata(&state))
            .unwrap();
    assert_eq!(
        save_metadata["component_token_coverage"]["ferrex.collectionSave.desktop"]
            ["visible_in_state"],
        true
    );
    assert!(save_metadata["component_token_coverage"]["ferrex.collectionSave.desktop"]["applied_tokens"].as_array().unwrap().contains(&serde_json::json!("radius.control")));
    state = stage(
        state,
        &[I("type escape")],
        &evidence.join("07-warm-search-return.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "a");
    assert_eq!(state.domains.search.state.selected_index, selected);
    assert_eq!(state.domains.search.state.window_scroll_offset, offset);
    let returned_bounds = assert_selected_row_visible(&state, size);
    let search_metadata: serde_json::Value =
        serde_json::from_str(&crate::design_preview::capture_metadata(&state))
            .unwrap();
    assert_eq!(
        search_metadata["component_token_coverage"]["ferrex.search.desktop"]["visible_in_state"],
        true
    );
    let element =
        crate::domains::ui::views::components::view_search_overlay(&state)
            .unwrap();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: iced::Font::MONOSPACE,
            ..Default::default()
        },
        size,
        element,
    );
    let search_roi = ui
        .find(iced_test::selector::id("search-desktop-panel"))
        .unwrap()
        .visible_bounds()
        .unwrap();
    drop(ui);
    let search_pixels = changed_pixels_in_bounds(
        &evidence.join("03-scrolled-target.png"),
        &evidence.join("07-warm-search-return.png"),
        search_roi,
    );
    assert!(
        search_pixels > 1000,
        "palette must change actual Search product pixels"
    );

    source.revision = "search-save-surfaces-invalid".into();
    source.tokens.get_mut("radius.control").unwrap().value =
        serde_json::json!({"value":100,"unit":"logical"});
    fs::write(source_path, serde_json::to_vec(&source).unwrap()).unwrap();
    state = stage(
        state,
        &[M(DomainMessage::DesignPreview(Preview::Reload))],
        &evidence.join("08-invalid-retained-search.png"),
        size,
    );
    assert!(
        state
            .design_preview
            .as_ref()
            .unwrap()
            .error
            .as_ref()
            .unwrap()
            .contains("radius.control")
    );
    assert!(Arc::ptr_eq(
        state
            .design_preview
            .as_ref()
            .unwrap()
            .bundle
            .as_ref()
            .unwrap(),
        &accepted
    ));
    let retained_search_pixels = changed_pixels_in_bounds(
        &evidence.join("07-warm-search-return.png"),
        &evidence.join("08-invalid-retained-search.png"),
        search_roi,
    );
    assert!(
        retained_search_pixels < 100,
        "invalid reload changed product Search pixels: {retained_search_pixels}"
    );
    let invalid_bounds = assert_selected_row_visible(&state, size);
    fs::write(source_path, b"{incomplete").unwrap();
    state = stage(
        state,
        &[
            M(DomainMessage::DesignPreview(Preview::Reload)),
            I("type enter"),
            W(6),
        ],
        &evidence.join("09-invalid-retained-save.png"),
        size,
    );
    assert!(state.design_preview.as_ref().unwrap().error.is_some());
    assert!(Arc::ptr_eq(
        state
            .design_preview
            .as_ref()
            .unwrap()
            .bundle
            .as_ref()
            .unwrap(),
        &accepted
    ));
    assert_eq!(
        state.domains.ui.state.collection_save.media_id(),
        Some(target)
    );
    assert_eq!(
        state.domains.ui.state.collection_save.title(),
        Some("Aurora Transit")
    );
    assert!(Arc::ptr_eq(
        &state.api_service,
        &(identity as Arc<dyn ApiService>)
    ));
    assert_eq!(
        state.design_preview.as_ref().unwrap().generation,
        generation
    );
    assert_eq!(
        state.domains.ui.state.scaling_context.effective_scale(),
        context.effective_scale()
    );
    assert_eq!(
        state.domains.ui.state.scaling_context.view_override,
        context.view_override
    );
    assert_eq!(api.collection_add_attempts(), 0);
    assert!(state.domains.player.state.current_media_id.is_none());
    let final_metadata: serde_json::Value =
        serde_json::from_str(&crate::design_preview::capture_metadata(&state))
            .unwrap();
    fs::write(evidence.join("surface-reload-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({
        "scope":"retained production Search/Save warm palette and separately isolated radius reload; no reset or collection write",
        "actual_keys":["query typing","Tab result/Save traversal","Enter canonical Save","Escape exact Search return","Enter same Save reopen"],
        "controller_messages":["OpenSearchOverlay (scaled preview)","SelectNext (parser lacks arrows)","DesignPreview Reload"],
        "renderer_recreated_between_captures":true,"state_api_and_generation_preserved":true,
        "user_scale":1.25,"writes":0,"palette_save_changed_pixels":palette_pixels,"radius_only_save_changed_pixels":radius_pixels,
        "warm_search_changed_pixels":search_pixels,"invalid_search_changed_pixels":retained_search_pixels,
        "bounds":[selected_bounds,returned_bounds,invalid_bounds],
        "before":before_metadata,"warm_save":save_metadata,"warm_search":search_metadata,"invalid_retained":final_metadata,
        "not_established":["live server","physical arrows/CtrlS","phone/TV/ten-foot styling","first-presented-frame latency","arbitrary scene/font replacement"]
    })).unwrap()).unwrap();
}

fn changed_pixels_in_bounds(
    before: &Path,
    after: &Path,
    bounds: iced::Rectangle,
) -> usize {
    let decode = |path: &Path| {
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            fs::File::open(path).unwrap(),
        ))
        .read_info()
        .unwrap();
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        (info.width, info.height, bytes)
    };
    let (width, height, a) = decode(before);
    let (w, h, b) = decode(after);
    assert_eq!((width, height), (w, h));
    let mut changed = 0;
    for y in bounds.y.max(0.0) as u32
        ..(bounds.y + bounds.height).min(height as f32) as u32
    {
        for x in bounds.x.max(0.0) as u32
            ..(bounds.x + bounds.width).min(width as f32) as u32
        {
            let i = ((y * width + x) * 4) as usize;
            if a[i..i + 4] != b[i..i + 4] {
                changed += 1;
            }
        }
    }
    changed
}

#[test]
fn search_save_origin_cannot_cross_api_or_logout_authority() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    for change_api in [true, false] {
        let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
        let mut state = PlayerScenario::DesktopLibraryHome.build(&config);
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let media = state
            .domains
            .library
            .state
            .repo_accessor
            .get_all_media()
            .unwrap()
            .into_iter()
            .find(|m| matches!(m, Media::Movie(_)))
            .unwrap();
        let target =
            crate::domains::ui::collection_save::search_media_id(&media)
                .unwrap();
        state.domains.search.state.query = "a".into();
        state.domains.search.state.presentation = SearchPresentation::Overlay;
        state.domains.search.state.results = vec![SearchResponse {
            media_ref: Some(media),
            title: "Aurora Transit".into(),
            subtitle: None,
            year: None,
            poster_url: None,
            match_label: "Fixture title match".into(),
            search_match: None,
            group_id: format!("movie:{}", target.as_uuid()),
            is_episode_match: false,
            discovery_facts: Vec::new(),
            discovery_interpretation: None,
            discovery_selection_rationale: None,
            match_field: SearchField::All,
            library_id: None,
        }];
        drop(crate::domains::ui::collection_save::update(&mut state,crate::domains::ui::collection_save::CollectionSaveMessage::OpenFromSearch(target)));
        assert!(state.domains.ui.state.collection_save.visible);
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Hidden
        );
        state.domains.search.state.query = "new context".into();
        if change_api {
            state.api_service =
                Arc::new(TestApiService::new("http://127.0.0.1:9"));
            // Another API is another session of the lifecycle (D6).
            crate::connection::testing::bind(&mut state);
        } else {
            state.is_authenticated = false;
            crate::connection::testing::unbind(&mut state);
        }
        drop(crate::domains::ui::collection_save::update(
            &mut state,
            crate::domains::ui::collection_save::CollectionSaveMessage::Dismiss,
        ));
        assert_eq!(state.domains.search.state.query, "new context");
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Hidden
        );
        assert!(!state.domains.ui.state.collection_save.visible);
        assert!(state.domains.ui.state.collection_save.media_id().is_none());
    }
}
