//! Native chooser rendering and cancellation with controlled lookup completion.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_player_auth::messages::ServerRecoveryMessage as EditorMessage;
use ferrex_player_ui::domains::{
    auth::server_recovery as editor, ui::views::tenfoot::access,
};

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_connection_chooser_retains_cancel_with_long_links_and_lookup() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    for tenfoot in [false, true] {
        let mut state = PlayerScenario::FirstRunAuth.build(&config);
        state.interface_mode = if tenfoot {
            ferrex_player_ui::state::InterfaceMode::TenFoot
        } else {
            ferrex_player_ui::state::InterfaceMode::Desktop
        };
        ferrex_player_ui::connection::testing::signed_out(&mut state);
        let epoch = state.connection.epoch();
        let size = if tenfoot {
            Size::new(1920.0, 1080.0)
        } else {
            Size::new(960.0, 540.0)
        };
        let name = if tenfoot {
            "desktop-tenfoot"
        } else {
            "desktop"
        };
        if tenfoot {
            drop(access::update(&mut state, access::Message::OpenServer));
        } else {
            drop(editor::update(&mut state, EditorMessage::Open { epoch }));
        }
        // Real controller edits begin a lookup, whose Task is intentionally held by this fixture.
        let link = "https://directory.example/ferrex-connect/join/0123456789"
            .to_string();
        if tenfoot {
            drop(access::update(
                &mut state,
                access::Message::Typed {
                    field: access::Field::Server,
                    value: link,
                },
            ));
            drop(access::update(&mut state, access::Message::ConnectServer));
        } else {
            let visit = editor::current(&state).unwrap().visit;
            drop(editor::update(
                &mut state,
                EditorMessage::Edit {
                    visit,
                    value: format!("ferrex://connect/v1/{}", "a".repeat(600)),
                },
            ));
            state = stage(
                state,
                &[],
                &output.join(format!("{name}-long-link.png")),
                size,
            );
            let visit = editor::current(&state).unwrap().visit;
            drop(editor::update(
                &mut state,
                EditorMessage::Edit { visit, value: link },
            ));
            drop(editor::update(&mut state, EditorMessage::Connect { visit }));
        }
        state =
            stage(state, &[], &output.join(format!("{name}-lookup.png")), size);
        assert!(state.connection.picker_open());
        state = stage(
            state,
            &[Step::Input("click \"Cancel\"")],
            &output.join(format!("{name}-cancelled.png")),
            size,
        );
        assert!(!state.connection.picker_open());
        assert_eq!(state.selected_endpoint, "http://127.0.0.1:9");
    }
}
