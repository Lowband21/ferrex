//! Bounded native evidence for production desktop components with synthetic media.
//! This does not authenticate against a real server or create an account.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::domains::{
    auth::types::{AuthenticationFlow, SetupStep},
    ui::settings_ui::SettingsUiMessage,
};
use ferrex_core::player_prelude::UserScale;

fn scale(value: f32) -> Step<'static> {
    Step::Message(DomainMessage::Ui(
        SettingsUiMessage::SetUserScale(UserScale::Custom(value)).into(),
    ))
}

fn assert_form_navigation(state: &State, size: Size) {
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::auth::view_auth(
            state,
            &state.domains.auth.state.auth_flow,
            None,
        ),
    );
    for label in ["Back", "Continue"] {
        let bounds = simulator.find(label).unwrap().bounds();
        assert!(
            bounds.y >= 0.0 && bounds.y + bounds.height <= size.height,
            "{label} outside {size:?}: {bounds:?}"
        );
        assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= size.width);
    }
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_desktop_foundation_detail_and_guided_form_scale() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let baseline = Size::new(1280.0, 720.0);
    let short = Size::new(960.0, 540.0);

    let detail = PlayerScenario::DesktopMovieDetail.build(&config);
    let detail = stage(
        detail,
        &[scale(1.0)],
        &output.join("detail-baseline.png"),
        baseline,
    );
    let crate::domains::ui::types::ViewState::MovieDetail { movie_id, .. } =
        detail.domains.ui.state.view
    else {
        panic!("movie detail");
    };
    let detail = stage(
        detail,
        &[scale(1.5)],
        &output.join("detail-short-150.png"),
        short,
    );
    assert!(
        matches!(detail.domains.ui.state.view, crate::domains::ui::types::ViewState::MovieDetail { movie_id: retained, .. } if retained == movie_id)
    );

    let mut form = PlayerScenario::FirstRunAuth.build(&config);
    if let AuthenticationFlow::FirstRunSetup {
        current_step,
        username,
        display_name,
        ..
    } = &mut form.domains.auth.state.auth_flow
    {
        *current_step = SetupStep::Account;
        *username = "draftname".into();
        *display_name = "A retained display name".into();
    } else {
        panic!("first-run fixture");
    }
    let form = stage(
        form,
        &[scale(1.0)],
        &output.join("form-account-baseline.png"),
        baseline,
    );
    assert_form_navigation(&form, baseline);
    let form = stage(
        form,
        &[scale(1.5)],
        &output.join("form-account-short-150.png"),
        short,
    );
    assert_form_navigation(&form, short);
    if let AuthenticationFlow::FirstRunSetup {
        current_step,
        username,
        display_name,
        ..
    } = &form.domains.auth.state.auth_flow
    {
        assert_eq!(*current_step, SetupStep::Account);
        assert_eq!(username, "draftname");
        assert_eq!(display_name, "A retained display name");
    } else {
        panic!("draft survives resize and scale");
    }
    fs::write(output.join("evidence.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "classification": "production native components with synthetic media and isolated service stubs",
        "baseline": {"logical": [1280,720], "user_scale":1},
        "stress": {"logical": [960,540], "user_scale":1.5},
        "verified": ["detail identity retained", "guided form draft retained", "Back and Continue remain within available bounds"],
        "limits": ["stages recreate renderer; continuous input-focus/scroll retention not claimed", "no real-server authentication or account creation", "no physical monitor DPI transition"]
    })).unwrap()).unwrap();
}
