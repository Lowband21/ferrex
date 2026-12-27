//! Connected real-renderer gate: production flip, detail return and isolated Save.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::design_preview::{DesignPreviewConfig, boot};
use ferrex_player_ui::{
    domains::ui::{collection_save::SavePhase, types::ViewState},
    infra::design_preview::{DesignPreviewMessage, atmosphere::Action},
};
#[test]
#[ignore = "requires WGPU native renderer and isolated XDG directories"]
fn native_atmosphere_curated_art_flip_detail_save_return() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target/design-study/native-atmosphere-001")
        });
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let preview = DesignPreviewConfig {
        bundle: root.join("design/tokens.json"),
        scenario: PlayerScenario::DesktopAtmosphereLibrary,
        viewport: Size::new(1600., 1000.),
        capture_dir: evidence.clone(),
        auto_capture: false,
        session_checkpoint: None,
    };
    let (mut s, _) = boot(&config, &preview);
    let size = preview.viewport;
    use Step::{Frames as W, Input as I, Message as M};
    s = stage(s, &[], &evidence.join("01-browse-settled.png"), size);
    s = stage(
        s,
        &[I("click \"Explore\""), I("click \"Human connections\"")],
        &evidence.join("02-steering-settled.png"),
        size,
    );
    assert!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .exploring
    );
    assert_eq!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .direction,
        1
    );
    s = stage(
        s,
        &[I("move (112,240)"), I("click right"), W(64)],
        &evidence.join("03-production-flip.png"),
        size,
    );
    let key = s
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("right click real source poster must open flip menu");
    assert!(s.domains.ui.state.poster_menu_states[&key].angle.cos() < -0.95);
    // Click the real source poster menu Details action after its user-triggered flip.
    s = stage(
        s,
        &[I("click (112,230)")],
        &evidence.join("04-production-detail.png"),
        size,
    );
    assert!(
        matches!(s.domains.ui.state.view, ViewState::MovieDetail { .. }),
        "source poster menu details must navigate"
    );
    s = stage(
        s,
        &[I("click (75,25)")],
        &evidence.join("05-detail-return.png"),
        size,
    );
    assert!(matches!(s.domains.ui.state.view, ViewState::Library));
    assert!(s.domains.ui.state.poster_menu_open.is_none());
    assert!(
        s.domains
            .ui
            .state
            .poster_menu_states
            .get(&key)
            .is_none_or(|menu| menu.angle.cos() > 0.95),
        "Back must reveal the poster immediately, even without intervening animation frames"
    );
    assert_eq!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .direction,
        1
    );
    let arrival = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap()
        .works[1]
        .id;
    // Controller identity chooses exactly Arrival; subsequent chooser and save use real keyboard events.
    s = stage(
        s,
        &[
            M(DomainMessage::DesignPreview(
                DesignPreviewMessage::Atmosphere(Action::Save(arrival)),
            )),
            // The first collection already has the focus.
            I("type enter"),
            I("click \"Save Arrival → After the credits\""),
        ],
        &evidence.join("06-canonical-save.png"),
        size,
    );
    assert_eq!(
        s.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .saved
            .contains(&arrival)
    );
    s = stage(
        s,
        &[I("type escape")],
        &evidence.join("07-confirmed-tray.png"),
        size,
    );
    let small = Size::new(1280., 1000.);
    s = stage(s, &[], &evidence.join("08-narrow.png"), small);
    fs::write(evidence.join("interaction-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({"scenario":"DesktopAtmosphereLibrary","native_renderer":true,"inputs":{"explore_and_direction":"mouse text targets","flip":"mouse right click +64 production frames","detail":"mouse poster menu and Back icon","save_entry":"controller injection by exact fixture identity","canonical_save":"keyboard on the focused destination, then the named Save button in the actual isolated chooser","close":"physical Escape"},"confirmed_saved_count":s.design_preview.as_ref().unwrap().atmosphere.as_ref().unwrap().saved.len(),"remaining":"keyboard steering, full resize/focus/scroll restoration, model quality, persistence and performance"})).unwrap()).unwrap();
}

#[test]
#[ignore = "requires WGPU native renderer and isolated XDG directories"]
fn native_atmosphere_canonical_save_undo_readback() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target/design-study/native-atmosphere-001")
        });
    fs::create_dir_all(&evidence).unwrap();
    let preview = DesignPreviewConfig {
        bundle: root.join("design/tokens.json"),
        scenario: PlayerScenario::DesktopAtmosphereLibrary,
        viewport: Size::new(1600., 1000.),
        capture_dir: evidence.clone(),
        auto_capture: false,
        session_checkpoint: None,
    };
    let (mut s, _) = boot(
        &AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        &preview,
    );
    let arrival = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap()
        .works[1]
        .id;
    use Step::{Input as I, Message as M};
    s = stage(
        s,
        &[
            M(DomainMessage::DesignPreview(
                DesignPreviewMessage::Atmosphere(Action::Save(arrival)),
            )),
            // The first collection already has the focus.
            I("type enter"),
            I("click \"Save Arrival → After the credits\""),
        ],
        &evidence.join("09-save-readback.png"),
        preview.viewport,
    );
    let destination = crate::app::presets::atmosphere::collection_id();
    let page = executor::block_on(
        s.api_service
            .list_collection_items(destination, Default::default()),
    )
    .unwrap();
    assert_eq!(
        page.items.iter().filter(|m| m.media_id == arrival).count(),
        1
    );
    assert!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .saved
            .contains(&arrival)
    );
    s = stage(
        s,
        &[I("click \"Undo saving Arrival\""), I("type escape")],
        &evidence.join("10-undo-readback.png"),
        preview.viewport,
    );
    let page = executor::block_on(
        s.api_service
            .list_collection_items(destination, Default::default()),
    )
    .unwrap();
    assert_eq!(
        page.items.iter().filter(|m| m.media_id == arrival).count(),
        0
    );
    assert_eq!(page.items.len(), 2);
    assert!(
        !s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .saved
            .contains(&arrival)
    );
    fs::write(evidence.join("save-undo-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({"native_renderer":true,"save_entry":"exact identity controller injection","destination":"keyboard on the destination that has the focus","save_and_undo":"real mouse text targets","readback":"canonical isolated ApiService list_collection_items","added_arrival_count":1,"after_undo_arrival_count":0,"after_undo_member_count":2,"real_server_calls":false})).unwrap()).unwrap();
}

#[test]
#[ignore = "explicit native renderer aspect review"]
fn native_atmosphere_aspect_ratio_review() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target/design-study/native-atmosphere-001")
        });
    fs::create_dir_all(&evidence).unwrap();
    let prefix =
        std::env::var("FERREX_ASPECT_REVIEW_PREFIX").unwrap_or_default();
    for (name, size) in [
        ("11-wide", Size::new(3440., 1440.)),
        ("12-wide-short", Size::new(2560., 720.)),
        ("13-tall", Size::new(1280., 1440.)),
    ] {
        if let Ok(only) = std::env::var("FERREX_ASPECT_REVIEW_ONLY") {
            if only != name {
                continue;
            }
        }
        let preview = DesignPreviewConfig {
            bundle: root.join("design/tokens.json"),
            scenario: PlayerScenario::DesktopAtmosphereLibrary,
            viewport: size,
            capture_dir: evidence.clone(),
            auto_capture: false,
            session_checkpoint: None,
        };
        let (s, _) = boot(
            &AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
            &preview,
        );
        let captured =
            stage(s, &[], &evidence.join(format!("{prefix}{name}.png")), size);
        fs::write(
            evidence.join(format!("{prefix}{name}-layout.json")),
            serde_json::to_vec_pretty(
                &ferrex_player_ui::domains::ui::views::atmosphere::layout(
                    &captured,
                ),
            )
            .unwrap(),
        )
        .unwrap();
    }
}

#[test]
#[ignore = "explicit native renderer expandable region journey"]
fn native_atmosphere_expanded_region_journey() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target/design-study/native-atmosphere-001")
        });
    fs::create_dir_all(&evidence).unwrap();
    let preview = DesignPreviewConfig {
        bundle: root.join("design/tokens.json"),
        scenario: PlayerScenario::DesktopAtmosphereLibrary,
        viewport: Size::new(1600., 1000.),
        capture_dir: evidence.clone(),
        auto_capture: false,
        session_checkpoint: None,
    };
    let (mut s, _) = boot(
        &AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
        &preview,
    );
    use Step::{Input as I, Message as M};
    let action =
        |a| DomainMessage::DesignPreview(DesignPreviewMessage::Atmosphere(a));
    let arrival = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap()
        .works[1]
        .id;
    s = stage(
        s,
        &[
            M(action(Action::Save(arrival))),
            // The first collection already has the focus.
            I("type enter"),
            I("click \"Save Arrival → After the credits\""),
            I("type escape"),
        ],
        &evidence.join("expanded-save-precondition.png"),
        preview.viewport,
    );
    assert!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .saved
            .contains(&arrival)
    );
    s = stage(
        s,
        &[
            I("click \"Explore\""),
            I("click \"Human connections\""),
            I("click (659,95)"),
        ],
        &evidence.join("14-expanded.png"),
        preview.viewport,
    );
    assert_eq!(
        s.design_preview
            .as_ref()
            .unwrap()
            .atmosphere
            .as_ref()
            .unwrap()
            .expanded_region,
        Some(0)
    );
    s = stage(
        s,
        &[
            M(action(Action::ExpandRegion(0))),
            I("move (1558,300)"),
            I("press left"),
            I("move (1558,500)"),
            I("release left"),
        ],
        &evidence.join("15-expanded-scrolled.png"),
        preview.viewport,
    );
    let offset = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap()
        .expanded_offsets[0];
    assert!(
        offset > 50.,
        "real scrollbar pointer drag must change scroll offset, got {offset}"
    );
    // The first landscape is a real image inspection target at this measured scroll position.
    s = stage(
        s,
        &[M(action(Action::ExpandRegion(0))), I("click (400,260)")],
        &evidence.join("expanded-detail.png"),
        preview.viewport,
    );
    assert!(matches!(
        s.domains.ui.state.view,
        ViewState::MovieDetail { .. }
    ));
    s = stage(
        s,
        &[I("click (75,25)")],
        &evidence.join("16-expanded-return.png"),
        preview.viewport,
    );
    let session = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap();
    assert_eq!(session.expanded_region, Some(0));
    assert_eq!(session.direction, 1);
    assert!((session.expanded_offsets[0] - offset).abs() < 0.1);
    assert!(session.saved.contains(&arrival));
    s = stage(
        s,
        &[M(action(Action::ExpandRegion(0))), I("click (1550,134)")],
        &evidence.join("17-collapsed.png"),
        preview.viewport,
    );
    let session = s
        .design_preview
        .as_ref()
        .unwrap()
        .atmosphere
        .as_ref()
        .unwrap();
    assert_eq!(session.expanded_region, None);
    assert_eq!(session.direction, 1);
    assert!((session.expanded_offsets[0] - offset).abs() < 0.1);
    assert!(session.saved.contains(&arrival));
    let page = executor::block_on(s.api_service.list_collection_items(
        crate::app::presets::atmosphere::collection_id(),
        Default::default(),
    ))
    .unwrap();
    assert_eq!(
        page.items.iter().filter(|m| m.media_id == arrival).count(),
        1
    );
    fs::write(evidence.join("expanded-interaction-proof.json"), serde_json::to_vec_pretty(&serde_json::json!({"expanded_region":0,"direction":1,"pointer_scroll_offset":offset,"return_scroll_offset":session.expanded_offsets[0],"collapsed":session.expanded_region.is_none(),"confirmed_arrival_membership":1,"saved_count":session.saved.len(),"inputs":{"entry":"real mouse Explore/direction/expand glyph","scroll":"real pointer scrollbar drag","inspection":"real pointer landscape image","return":"real pointer production Back icon","collapse":"real pointer collapse glyph","cache_reconstruction":"controller ExpandRegion(0) reapplies saved offset only between harness renderer lifetimes","save":"exact identity controller chooser entry, keyboard destination and pointer confirm"},"native_renderer":true,"real_server_calls":false})).unwrap()).unwrap();
}
