//! Stateful native pair continuation, with production detail and Save effects.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::{
    app::presets::pair::{collection_id, media_id},
    domains::ui::{
        collection_save::{SaveActionKind, SaveOutcome, WriteKind},
        tabs::{TabId, TabState},
        types::ViewState,
    },
    infra::design_preview::pair::{
        Action, Operation, Outcome, Route, Session, Status,
    },
};

fn pair(state: &State) -> &Session {
    state
        .design_preview
        .as_ref()
        .unwrap()
        .pair
        .as_ref()
        .unwrap()
}
fn action(a: Action) -> Step<'static> {
    Step::Message(crate::pair_preview::message(a))
}
fn back() -> Step<'static> {
    Step::Message(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_pair_repeated_correction_detail_return_and_independent_save() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let (mut state, api) = crate::pair_preview::tests::fixture();
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(state, &[], &evidence.join("01-existing-browse.png"), size);
    state = stage(state, &[
        Step::Message(DomainMessage::Ui(crate::domains::ui::interaction_ui::InteractionMessage::HomeFocusNext.into())),
        Step::Frames(20),
    ], &evidence.join("01b-browse-position.png"), size);
    let initial_tab = state.tab_manager.active_tab_id();
    let initial_history =
        format!("{:?}", state.domains.ui.state.navigation_history);
    let initial_view = format!("{:?}", state.domains.ui.state.view);
    let initial_focus = format!("{:?}", state.domains.ui.state.carousel_focus);
    let (initial_scroll, initial_rail) =
        match state.tab_manager.get_tab(TabId::Home).unwrap() {
            TabState::Home(home) => {
                (home.focus.scroll_y, home.focus.active_carousel.clone())
            }
            _ => unreachable!(),
        };
    assert!(
        initial_scroll > 0.0,
        "the return gate needs a real nonzero browse position"
    );
    state = stage(
        state,
        &[I("click \"Unexpected connection\""), Step::Frames(20)],
        &evidence.join("02-first-pair.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Comparison);
    assert_eq!(
        pair(&state).current.as_ref().unwrap().pair,
        [media_id("movie-02"), media_id("series-03")]
    );
    let series = match media_id("series-03") {
        ferrex_model::MediaID::Series(id) => id,
        _ => unreachable!(),
    };
    let season = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_seasons(&series)
        .unwrap()[0]
        .id;
    let episode = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&season)
        .unwrap()[0]
        .id;
    state = stage(
        state,
        &[action(Action::Inspect(media_id("series-03")))],
        &evidence.join("03-series-inspection.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::SeriesDetail { series_id, .. } if series_id == series)
    );
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::ViewSeason(series, season).into(),
            )),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::ViewEpisode(episode).into(),
            )),
        ],
        &evidence.join("04-episode-descent.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::EpisodeDetail { episode_id, .. } if episode_id == episode)
    );
    state = stage(
        state,
        &[back()],
        &evidence.join("05-back-to-season.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::SeasonDetail { season_id, .. } if season_id == season)
    );
    assert_eq!(pair(&state).route, Route::Inspect);
    state = stage(
        state,
        &[back()],
        &evidence.join("06-back-to-series.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::SeriesDetail { .. }
    ));
    state = stage(
        state,
        &[back()],
        &evidence.join("07-back-to-pair.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Comparison);
    assert_eq!(state.tab_manager.active_tab_id(), initial_tab);
    assert_eq!(
        format!("{:?}", state.domains.ui.state.navigation_history),
        initial_history
    );

    state = stage(
        state,
        &[
            I("click \"Reject connection\""),
            I("click \"Replace\""),
            Step::Frames(20),
        ],
        &evidence.join("08-corrected-left.png"),
        size,
    );
    assert_eq!(pair(&state).rejected.len(), 1);
    assert_eq!(
        pair(&state).current.as_ref().unwrap().pair,
        [media_id("movie-05"), media_id("series-03")]
    );
    assert_eq!(
        pair(&state).works.len(),
        6,
        "reject affects the relation, never either title"
    );
    state = stage(
        state,
        &[I("click \"Save\""), I("click \"Strange company\"")],
        &evidence.join("09-production-save.png"),
        size,
    );
    let comparison = pair(&state).current.clone();
    state = stage(
        state,
        &[back()],
        &evidence.join("10-modal-first-back.png"),
        size,
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    assert_eq!(pair(&state).route, Route::Comparison);
    assert_eq!(pair(&state).current, comparison);
    state = stage(
        state,
        &[I("click \"Save\""), I("click \"Strange company\"")],
        &evidence.join("11-save-ready.png"),
        size,
    );
    api.lose_next_collection_add_response();
    api.fail_next_collection_query("Preview readback unavailable");
    state = stage(
        state,
        &[I("click \"Save The Ides of March → Strange company\"")],
        &evidence.join("12-save-unconfirmed.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .collection_save
            .offers(SaveActionKind::CheckMembership)
    );
    assert_eq!(api.collection_add_attempts(), 1);
    state = stage(
        state,
        &[back(), I("click \"Different pair\""), Step::Frames(20)],
        &evidence.join("13-different-save-retained.png"),
        size,
    );
    assert_eq!(pair(&state).membership.len(), 1);
    assert_eq!(pair(&state).membership[0].media, media_id("movie-05"));
    assert_eq!(pair(&state).membership[0].status, "Save unconfirmed");
    assert_ne!(pair(&state).current, comparison);
    state = stage(
        state,
        &[I("click \"Review save\"")],
        &evidence.join("14-review-independent-save.png"),
        size,
    );
    // Opening a receipt restores the production uncertainty rather than inventing a new save.
    state = stage(
        state,
        &[I("click \"Check membership\"")],
        &evidence.join("15-membership-confirmed.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SaveOutcome::PresentAfterRead {
            kind: WriteKind::Save
        })
    );
    assert!(!state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
    assert_eq!(pair(&state).membership[0].status, "In collection");
    state = stage(
        state,
        &[I("click \"View Strange company\"")],
        &evidence.join("16-real-art-collection.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id: id } if id == collection_id())
    );
    state = stage(
        state,
        &[back()],
        &evidence.join("17-collection-return-pair.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Comparison);
    let retained = pair(&state).current.clone();
    state = stage(
        state,
        &[
            action(Action::SetOutcome(Outcome::Failure)),
            I("click \"Different pair\""),
            Step::Frames(20),
        ],
        &evidence.join("18-request-failed.png"),
        size,
    );
    assert_eq!(pair(&state).status, Status::Failed);
    assert_eq!(pair(&state).current, retained);
    state = stage(
        state,
        &[I("click \"Try again\""), Step::Frames(20)],
        &evidence.join("19-fresh-retry.png"),
        size,
    );
    assert_ne!(pair(&state).current, retained);
    state = stage(
        state,
        &[I("click \"Different pair\""), Step::Frames(20)],
        &evidence.join("20-authored-exhaustion.png"),
        size,
    );
    assert_eq!(pair(&state).status, Status::Exhausted);
    assert!(
        pair(&state)
            .controls()
            .iter()
            .any(|(_, a)| matches!(a, Action::Request(Operation::Left)))
    );
    state = stage(
        state,
        &[I("click \"Back to browsing\"")],
        &evidence.join("21-exact-browse-return.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Browse);
    assert_eq!(format!("{:?}", state.domains.ui.state.view), initial_view);
    assert_eq!(
        format!("{:?}", state.domains.ui.state.navigation_history),
        initial_history
    );
    assert_eq!(
        format!("{:?}", state.domains.ui.state.carousel_focus),
        initial_focus
    );
    assert_eq!(state.tab_manager.active_tab_id(), initial_tab);
    assert!(matches!(
        state.tab_manager.get_tab(TabId::Home),
        Some(TabState::Home(_))
    ));
    if let Some(TabState::Home(home)) = state.tab_manager.get_tab(TabId::Home) {
        assert_eq!(home.focus.scroll_y, initial_scroll);
        assert_eq!(home.focus.active_carousel, initial_rail);
    }
    assert_eq!(api.collection_add_attempts(), 1);
    fs::write(evidence.join("pair-native-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "fixture": "pair-agency-001", "packet_sha256":pair(&state).packet_hash,
        "session":pair(&state), "native_viewport":[1280,900],
        "isolated_collection_add_attempts":api.collection_add_attempts(),
        "model_calls":0,"live_backend_writes":0,
        "assertions":["continued corrections preserve held side", "relation rejection preserves titles", "nested production detail Back returns exactly", "modal Back precedes comparison Back", "unknown Save survives changed pair and resolves by readback without resubmit or Undo", "real cached artwork uses synthetic typed fixture IDs", "failure and authored exhaustion retain pair and controls", "existing browse context restored"],
        "limits":["four authored relationships; no provider quality claim", "episode rows explicitly synthetic navigation fixtures", "desktop pointer and focused keyboard path only; no TV/phone approval", "cached artwork is local study input, not an installed asset bundle"]
    })).unwrap()).unwrap();
}

/// Rendering diagnostic only: the full journey above proves real entry and effects.
#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_pair_mixed_artwork_capture() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let (mut state, _) = crate::pair_preview::tests::fixture();
    crate::pair_preview::tests::receive_initial(&mut state);
    let width = std::env::var("FERREX_PAIR_CAPTURE_WIDTH")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| (480.0..=2560.0).contains(v))
        .unwrap_or(1440.0);
    let mut state = stage(
        state,
        &[],
        &evidence.join("mixed-pair.png"),
        Size::new(width, 900.0),
    );
    assert_eq!(pair(&state).route, Route::Comparison);
    if std::env::var_os("FERREX_PAIR_CAPTURE_MENU").is_some() {
        assert_eq!(
            width, 1440.0,
            "menu pointer is inspected at the desktop composition viewport"
        );
        let original = pair(&state).current.clone();
        state = stage(
            state,
            &[
                Step::Input("move (150,300)"),
                Step::Input("click right"),
                Step::Frames(64),
            ],
            &evidence.join("poster-menu.png"),
            Size::new(width, 900.0),
        );
        let instance = state.domains.ui.state.poster_menu_open.clone().expect(
            "actual right-click opens the enlarged production poster menu",
        );
        assert_eq!(instance.media_id, *media_id("movie-02").as_uuid());
        assert!(
            state.domains.ui.state.poster_menu_states[&instance]
                .angle
                .cos()
                < -0.95
        );
        assert_eq!(pair(&state).current, original);
        state = stage(
            state,
            &[
                Step::Input("move (150,300)"),
                Step::Input("click right"),
                Step::Frames(64),
            ],
            &evidence.join("poster-restored.png"),
            Size::new(width, 900.0),
        );
        assert!(
            state.domains.ui.state.poster_menu_states[&instance]
                .angle
                .cos()
                > 0.95
        );
        assert_eq!(pair(&state).current, original);
        assert_eq!(pair(&state).route, Route::Comparison);
    }
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_pair_keyboard_correction_and_modal_return() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let (mut state, _) = crate::pair_preview::tests::fixture();
    crate::pair_preview::tests::receive_initial(&mut state);
    let size = Size::new(1280.0, 900.0);
    use Step::Input as I;
    state = stage(
        state,
        &[
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type tab"),
            I("type enter"),
            Step::Frames(20),
        ],
        &evidence.join("01-keyboard-replace-right.png"),
        size,
    );
    assert_eq!(
        pair(&state).current.as_ref().unwrap().pair,
        [media_id("movie-02"), media_id("series-11")]
    );
    // Each result begins at the visible left Inspect control; the next Tab
    // reaches Save in that same panel before moving to its Replace control.
    state = stage(
        state,
        &[I("type tab"), I("type enter")],
        &evidence.join("02-keyboard-save.png"),
        size,
    );
    assert!(state.domains.ui.state.collection_save.visible);
    assert_eq!(
        state.domains.ui.state.collection_save.media_id(),
        Some(media_id("movie-02"))
    );
    state = stage(
        state,
        &[I("type escape")],
        &evidence.join("03-modal-escape-retains-pair.png"),
        size,
    );
    assert!(!state.domains.ui.state.collection_save.visible);
    assert_eq!(pair(&state).route, Route::Comparison);
    state = stage(
        state,
        &[
            action(Action::Inspect(media_id("movie-02"))),
            I("click (75,24)"),
        ],
        &evidence.join("04-detail-back-returns-pair.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Comparison);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[I("type escape")],
        &evidence.join("05-pair-escape-returns-browse.png"),
        size,
    );
    assert_eq!(pair(&state).route, Route::Browse);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
}
