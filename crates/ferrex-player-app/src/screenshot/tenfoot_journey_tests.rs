//! Isolated production Home/input/return and shared Wide material evidence.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::domains::ui::{
    home_rows::demand::RowKey,
    library_ui::LibraryUiMessage,
    shell_ui::{Scope, UiShellMessage},
    types::ViewState,
    views::{
        library_surface::{SurfaceId, ViewMode},
        virtual_carousel::types::CarouselKey,
    },
};

#[test]
#[ignore = "native renderer and isolated XDG required; no live services"]
fn native_tenfoot_populated_home_search_return_and_wide_material() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("isolated capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(1920.0, 1080.0);
    let state = PlayerScenario::TenFootHome.build(&config);
    let state = stage(state, &[], &output.join("home-settled.png"), size);
    let row = RowKey {
        carousel: CarouselKey::Custom("ContinueWatching"),
        query: "home-v1".into(),
    };
    let home = &state.domains.ui.state.home_rows.rows;
    let visit = home.visit();
    let members = home
        .loaded(&row)
        .expect("populated Continue")
        .members
        .clone();
    assert_eq!(members.len(), 3);
    let movie = members[0].card.media_id;
    let other_movie = members[1].card.media_id;
    assert!(state.domains.ui.state.repo_accessor.get(&movie).is_err());
    let focus = state.domains.ui.state.tenfoot_home.focus_id.clone();
    let scroll = state.domains.ui.state.tenfoot_home.scroll_y;
    let grant = state.content_access.clone();
    assert_eq!(state.domains.library.state.libraries.len(), 2);

    let state = stage(
        state,
        &[
            Step::Input("click \"Search\""),
            Step::Input("type \"Aurora\""),
        ],
        &output.join("home-search-typed.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "Aurora");
    let state = stage(
        state,
        &[Step::Input("click \"Back\"")],
        &output.join("home-search-return.png"),
        size,
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
    assert_eq!(state.domains.ui.state.home_rows.rows.visit(), visit);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .home_rows
            .rows
            .loaded(&row)
            .unwrap()
            .members,
        members
    );
    assert_eq!(state.domains.ui.state.tenfoot_home.focus_id, focus);
    assert_eq!(state.domains.ui.state.tenfoot_home.scroll_y, scroll);
    assert_eq!(state.content_access, grant);

    // The first Recently Added poster is below Continue in the reviewed 1080
    // viewport. Native pointer activation must prepare the cold selected movie
    // before navigating; the other fixture movie must remain unhydrated.
    let state = stage(
        state,
        &[Step::Input("click (120,720)")],
        &output.join("home-movie-detail.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { movie_id, .. }
            if ferrex_core::player_prelude::MediaID::Movie(movie_id) == movie
    ));
    assert!(state.domains.ui.state.repo_accessor.get(&movie).is_ok());
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&other_movie)
            .is_err()
    );
    let detail_caller = state.domains.ui.state.tenfoot_home.focus_id.clone();
    // Activating a partly visible poster first reveals its complete card, then
    // captures the Detail caller. Back preserves that updated origin.
    let detail_caller_scroll = state.domains.ui.state.tenfoot_home.scroll_y;
    // Pinned iced_test sends instructions to widgets but does not broadcast
    // ignored events to global subscriptions. Use the visible native control;
    // this gate does not claim physical/global Escape delivery.
    let state = stage(
        state,
        &[Step::Input("click \"Back\"")],
        &output.join("home-detail-return.png"),
        size,
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
    assert_eq!(state.domains.ui.state.home_rows.rows.visit(), visit);
    assert_eq!(state.domains.ui.state.tenfoot_home.focus_id, detail_caller);
    fs::write(
        output.join("home-return-state.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "before_poster_activation_scroll": scroll,
            "captured_detail_caller_scroll": detail_caller_scroll,
            "returned_home_scroll": state.domains.ui.state.tenfoot_home.scroll_y,
            "home_visit": visit,
            "continue_member_count": members.len(),
            "selected_movie": movie,
            "other_movie_remains_cold": state.domains.ui.state.repo_accessor.get(&other_movie).is_err(),
            "global_keyboard_subscription_exercised": false
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        state.domains.ui.state.tenfoot_home.scroll_y,
        detail_caller_scroll
    );
    assert_eq!(state.content_access, grant);

    // The same declared identities and image cache feed the ordinary Desktop
    // Wide surface. Mode is an explicit presentation fixture; query/summary
    // preparation and rendering still run through the production program.
    let mut state = state;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::BrowseAll,
                    ViewMode::Wide,
                )
                .into(),
            )),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::SelectScope(Scope::BrowseAll).into(),
            )),
        ],
        &output.join("desktop-wide-same-art.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    assert_eq!(
        state.domains.ui.state.library_surfaces.preferences.browse,
        ViewMode::Wide
    );
    let index = crate::domains::ui::library_ui::all_libraries::applied(&state)
        .expect("bounded Desktop index");
    assert_eq!(index.index.movies.len() + index.index.series.len(), 3);
}
