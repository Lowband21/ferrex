//! Production view + program + retained Iced cache, including every emitted task.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_player_auth::types::AuthenticationFlow;
use ferrex_player_ui::domains::{
    search::SearchPresentation, ui::shell_ui::UiShellMessage,
};

fn fixture(config: &AppConfig) -> State {
    let mut state = PlayerScenario::DesktopLibraryHome.build(config);
    let api = std::sync::Arc::new(
        ferrex_player_ui::infra::testing::stubs::TestApiService::new(
            "http://127.0.0.1:9",
        ),
    );
    // The production subscription verifies access on its first poll. Keep the
    // API grant consistent with the authenticated, generated scenario.
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    state.api_service = api.clone();
    state.domains.search.service = std::sync::Arc::new(
        ferrex_player_ui::domains::search::SearchService::new(Some(api), None),
    );
    state
}

fn start_click(state: &State, id: iced::widget::Id, size: Size) -> String {
    let window = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap_or_else(iced::window::Id::unique);
    let program = app::application_with_presets(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        vec![],
    );
    let mut simulator = iced_test::Simulator::with_size(
        // The app adapter shows a blank placeholder until its first
        // Main window opens. Some entry tests target a fresh fixture.
        Program::settings(&program),
        size,
        ferrex_player_ui::view::view(state, window),
    );
    let bounds = simulator
        .find(iced_test::selector::id(id))
        .unwrap()
        .visible_bounds()
        .and_then(|r| r.intersection(&iced::Rectangle::with_size(size)))
        .expect("editable field in view");
    format!("click ({},{})", bounds.x + 6.0, bounds.center_y())
}

#[test]
#[ignore = "requires the native headless renderer; no live desktop or server"]
fn native_input_edits_survive_tasks_and_error_layout_changes() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let output = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_path_buf());
    std::fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(924.0, 700.0);
    let mut state = fixture(&config);
    state.domains.search.state.query = "abcd".into();
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    let click = start_click(
        &state,
        iced::widget::Id::from(
            ferrex_player_ui::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
        ),
        size,
    );
    let state = stage(
        state,
        &[
            Step::Input(&click),
            Step::Input("type \"X\""),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::MainWindowFocused.into(),
            )),
            Step::Input("type \"Y\""),
            Step::Input("type backspace"),
            Step::Input("type \"Z\""),
        ],
        &output.join("input-search.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "XZabcd");

    // A validation error used to remove siblings ahead of the secure input.
    let mut state = fixture(&config);
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        panic!("authenticated fixture")
    };
    state.domains.auth.state.auth_flow = AuthenticationFlow::SettingUpPin {
        purpose: None,
        loading: false,
        user: user.clone(),
        pin: "1234".into(),
        confirm_pin: "".into(),
        error: Some("PINs do not match".into()),
    };
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    let click = start_click(
        &state,
        ferrex_player_ui::common::focus::ids::auth_pin_setup_pin(),
        size,
    );
    let state = stage(
        state,
        &[
            Step::Input(&click),
            Step::Input("type \"8\""),
            Step::Input("type \"9\""),
        ],
        &output.join("input-pin-after-error.png"),
        size,
    );
    let AuthenticationFlow::SettingUpPin { pin, error, .. } =
        state.domains.auth.state.auth_flow
    else {
        panic!("PIN setup retained")
    };
    // A PIN only grows at its end, wherever it is pressed.
    assert_eq!(pin.as_str(), "123489");
    assert_eq!(error, None);

    let mut state = fixture(&config);
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        panic!("authenticated fixture")
    };
    state.domains.auth.state.auth_flow =
        AuthenticationFlow::EnteringCredentials {
            user: user.clone(),
            input_type: ferrex_player_auth::types::CredentialType::Password,
            input: "abcd".into(),
            show_password: false,
            remember_device: false,
            error: Some("Password did not match".into()),
            attempts_remaining: Some(2),
            loading: false,
        };
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    let click = start_click(
        &state,
        ferrex_player_ui::common::focus::ids::auth_password_entry(),
        size,
    );
    let state = stage(
        state,
        &[
            Step::Input(&click),
            Step::Input("type \"X\""),
            Step::Input("type \"Y\""),
        ],
        &output.join("input-password-after-error.png"),
        size,
    );
    let AuthenticationFlow::EnteringCredentials { input, error, .. } =
        state.domains.auth.state.auth_flow
    else {
        panic!("credentials retained")
    };
    assert_eq!(input.as_str(), "XYabcd");
    assert_eq!(error, None);

    // A delayed PIN-status result may reveal the current-PIN field ahead of
    // the edited field. The new PIN must keep the keyboard.
    let mut state = fixture(&config);
    // Settings opens as a frame over the root, as the host's openers do; a
    // view set without its frame is redrawn as the root (D17).
    let root = state.domains.ui.state.view.clone();
    ferrex_player_ui::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[
            root,
            ferrex_player_ui::domains::ui::types::ViewState::UserSettings,
        ],
    );
    state.domains.settings.current_section =
        ferrex_player_ui::domains::settings::state::SettingsSection::Security;
    state.domains.settings.security.showing_pin_change = true;
    state.domains.settings.security.has_pin = false;
    state.domains.settings.security.pin_new = "1234".into();
    // Settings chooses a sidebar or a compact section picker from the
    // measured window. Resolve the caret click only after that reflow.
    let state = stage(
        state,
        &[],
        &output.join("input-settings-security.png"),
        size,
    );
    let click = start_click(
        &state,
        iced::widget::Id::from("settings.security.pin.new"),
        size,
    );
    let state = stage(state, &[
        Step::Input(&click),
        Step::Input("type \"8\""),
        Step::Message(DomainMessage::Settings(ferrex_player_ui::domains::settings::messages::SettingsMessage::UserHasPinResult(true))),
        Step::Input("type \"9\""),
    ], &output.join("input-settings-pin-status.png"), size);
    assert_eq!(state.domains.settings.security.pin_new.as_str(), "123489");
}

#[test]
#[ignore = "native fresh-entry and results focus across real tasks"]
fn native_search_route_preserves_draft_caret_and_submit_focus() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(924.0, 700.0);
    let mut state = fixture(&config);
    let _ = ferrex_player_ui::domains::ui::search_sessions::fresh(
        &mut state,
        Some("abcd".into()),
    );
    let click = start_click(
        &state,
        iced::widget::Id::from(
            ferrex_player_ui::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
        ),
        size,
    );
    let state = stage(
        state,
        &[
            Step::Input(&click),
            Step::Input("type \"X\""),
            Step::Message(DomainMessage::Ui(
                UiShellMessage::MainWindowFocused.into(),
            )),
            Step::Input("type \"Y\""),
            Step::Input("type backspace"),
            Step::Input("type \"Z\""),
        ],
        &output.join("entry-caret.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "XZabcd");
    assert!(matches!(
        state.domains.ui.state.view,
        ferrex_player_ui::domains::ui::types::ViewState::Search(
            ferrex_player_ui::domains::ui::search_sessions::Route::Entry(_)
        )
    ));
    let state = stage(
        state,
        &[
            Step::Message(DomainMessage::Search(
                ferrex_player_ui::domains::search::SearchMessage::ExecuteSearch,
            )),
            Step::Input("type \"!\""),
        ],
        &output.join("submitted-search-focus.png"),
        size,
    );
    assert_eq!(state.domains.search.state.query, "XZabcd!");
    assert!(matches!(
        state.domains.ui.state.view,
        ferrex_player_ui::domains::ui::types::ViewState::Search(
            ferrex_player_ui::domains::ui::search_sessions::Route::Results(_)
        )
    ));
}

#[test]
#[ignore = "native ten-foot fresh/resume and delayed focus scope"]
fn native_tenfoot_fresh_search_rejects_old_focus_and_resumes_session() {
    use ferrex_player_ui::common::{focus::FocusMessage, input_focus};
    use ferrex_player_ui::domains::ui::{
        search_sessions::{Message as Session, Route},
        types::ViewState,
        windows::{WindowKind, focus::SEARCH_WINDOW_INPUT_ID},
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(1280.0, 900.0);
    let mut state = fixture(&config);
    state.interface_mode = ferrex_player_ui::state::InterfaceMode::TenFoot;
    let state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::OpenSearchOverlayWithSeed("retained draft".into())
                .into(),
        ))],
        &output.join("tenfoot-search-first.png"),
        size,
    );
    let old_session = state.domains.ui.state.search_sessions.active;
    let old_scope = input_focus::scope_id(
        state.windows.get(WindowKind::Main).unwrap(),
        state.focus.input_generation(),
    );
    let state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::OpenSearchOverlay.into(),
            )),
            Step::Message(DomainMessage::Focus(FocusMessage::Apply {
                scope: old_scope,
                action: input_focus::Action::Release {
                    target: iced::widget::Id::from(SEARCH_WINDOW_INPUT_ID),
                },
            })),
            Step::Input("type \"X\""),
        ],
        &output.join("tenfoot-search-fresh.png"),
        size,
    );
    let fresh_session = state.domains.ui.state.search_sessions.active;
    assert_ne!(fresh_session, old_session);
    assert_eq!(state.domains.search.state.query, "X");
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Overlay
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    let state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::SearchSession(
                Session::Resume(old_session),
            ),
        ))],
        &output.join("tenfoot-search-resumed.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.search_sessions.active, old_session);
    assert_eq!(state.domains.search.state.query, "retained draft");
    assert!(!matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::Entry(_))
    ));
    let state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            UiShellMessage::CloseSearch.into(),
        ))],
        &output.join("tenfoot-search-return.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.search_sessions.active, old_session);
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
}
