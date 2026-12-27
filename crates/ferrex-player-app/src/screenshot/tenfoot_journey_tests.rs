//! Isolated production Home/input/return and shared Wide material evidence.
use super::collection_save_tests::{Step, stage, stage_live};
use super::*;
use ferrex_player_ui::common::focus::{SpatialAction, SpatialDirection};
use ferrex_player_ui::domains::ui::shell_ui::tenfoot::Message as CouchMessage;
use ferrex_player_ui::domains::ui::{
    home_rows,
    library_ui::LibraryUiMessage,
    shell_ui::{Scope, UiShellMessage},
    types::ViewState,
    views::library_surface::{SurfaceId, ViewMode},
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
    let visit = home_rows::visit(&state);
    let members = home_rows::snapshot(&state)
        .unwrap()
        .wire()
        .rows
        .iter()
        .find(|r| r.row_key == "continue_watching")
        .unwrap()
        .items
        .clone();
    assert_eq!(members.len(), 3);
    let remote = |action| {
        Step::Message(DomainMessage::Ui(
            UiShellMessage::TenFoot(CouchMessage::Input(action)).into(),
        ))
    };
    let move_focus = |direction| remote(SpatialAction::Move(direction));
    let state = stage_live(
        state,
        &[
            move_focus(SpatialDirection::Down),
            move_focus(SpatialDirection::Down),
            move_focus(SpatialDirection::Down),
            move_focus(SpatialDirection::Down),
        ],
        &output.join("home-scrolled-down.png"),
        size,
    );
    assert!(state.domains.ui.state.tenfoot_home.scroll_y > 0.0);
    let focus = state.domains.ui.state.tenfoot_home.focus_id.clone();
    let scroll = state.domains.ui.state.tenfoot_home.scroll_y;
    let grant = state.content_access.clone();
    assert_eq!(state.domains.library.state.libraries.len(), 2);

    let state = stage(
        state,
        &[
            remote(SpatialAction::Search),
            Step::Input("type \"Aurora\""),
        ],
        &output.join("home-search-typed.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "Aurora");
    let state = stage(
        state,
        &[remote(SpatialAction::Back), remote(SpatialAction::Back)],
        &output.join("home-search-return.png"),
        size,
    );
    assert!(!state.domains.search.state.presentation.is_open());
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
    assert_eq!(home_rows::visit(&state), visit);
    assert_eq!(
        home_rows::snapshot(&state)
            .unwrap()
            .wire()
            .rows
            .iter()
            .find(|r| r.row_key == "continue_watching")
            .unwrap()
            .items,
        members
    );
    assert_eq!(state.domains.ui.state.tenfoot_home.focus_id, focus);
    assert_eq!(state.domains.ui.state.tenfoot_home.scroll_y, scroll);
    assert_eq!(state.content_access, grant);

    let state = stage(
        state,
        &[
            move_focus(SpatialDirection::Up),
            move_focus(SpatialDirection::Up),
            move_focus(SpatialDirection::Up),
            move_focus(SpatialDirection::Up),
            move_focus(SpatialDirection::Up),
            move_focus(SpatialDirection::Up),
        ],
        &output.join("home-returned-to-top.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.tenfoot_home.scroll_y, 0.0);

    // This isolated preset supplies presentation data only. Production Details
    // hydration and exact Back are exercised by the real HTTP layout tests.
    // The same declared identities and image cache feed the ordinary Desktop
    // Wide surface. Mode is an explicit presentation fixture; query/summary
    // preparation and rendering still run through the production program.
    let mut state = state;
    state.interface_mode = ferrex_player_ui::state::InterfaceMode::Desktop;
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
    let index =
        ferrex_player_ui::domains::ui::library_ui::all_libraries::applied(
            &state,
        )
        .expect("bounded Desktop index");
    assert_eq!(index.index.movies.len() + index.index.series.len(), 3);
}
