//! Bounded production-tree editor journey over explicit, isolated read models.
//!
//! The canonical TestApiService deliberately has no personal-channel API. The
//! two Boards/capabilities below are seeded presentation preconditions, not an
//! observed capability response or successful backend mutation. All entry,
//! editing, return and blocked-control interactions use the production program
//! and widget events through the existing Emulator stage helper.
//!
//! Pinned iced_test does not broadcast input to program subscriptions. This
//! case enters through the Channels rail action, then uses visible widget-owned
//! pointer/text actions. It makes no claim about
//! global Escape, physical D-pad/controller input, personal playback or Retry.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_model::SeriesID;
use ferrex_player_ui::{
    domains::ui::{
        channels::authoring::personal::{self, model::*},
        shell_ui::tenfoot::{self, EditorTarget},
        types::ViewState,
        windows::WindowKind,
    },
    infra::{services::api::ApiService, testing::stubs::TestApiService},
    state::InterfaceMode,
};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

fn fixture() -> (State, Arc<TestApiService>) {
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::TenFootHome.build(&config);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    state.api_service = api.clone();
    state.domains.media.state.api_service = Some(api.clone());
    (state, api)
}

/// Only authenticated, in-memory presentation inputs are seeded. The warm
/// production stage must already have bound the current API/account authority.
fn seed_boards(state: &mut State) -> (Uuid, Uuid) {
    let current = &mut state.domains.ui.state.channels.personal;
    assert!(
        current.authority.is_some(),
        "production authority must be bound"
    );
    current.capability_checked = true;
    current.error = None;
    current.limits = Some(Limits {
        max_sources: 12,
        max_turn_items: 6,
        max_forecast_items: 18,
        processing: vec![Processing::AfterTurn],
        source_orders: vec![SourceOrder::Ordered],
        turn_kinds: vec![TurnKind::OneItem],
        caught_up: vec![CaughtUp::Wait],
        refresh_seconds: 60,
        manual_watch: false,
        undo: false,
        follow: false,
    });
    let a = Uuid::from_u128(0x6491_0010_0000_7000_8000_0000_0000_0001);
    let b = Uuid::from_u128(0x6491_0010_0000_7000_8000_0000_0000_0002);
    // The existing generated catalogue's canonical Series identity. No media
    // or watch status is fabricated in the repository by this test.
    let series =
        SeriesID(Uuid::from_u128(0x3000_0000_0000_7000_8000_0000_0000_0000));
    for (id, title) in [(a, "Evening series"), (b, "Weekend series")] {
        current.channels.push(ChannelRow {
            id,
            title: title.into(),
            personal: true,
            archived: false,
        });
        current.boards.insert(
            id,
            Board {
                channel_id: id,
                definition_revision: 1,
                session_revision: 1,
                title: title.into(),
                sources: vec![DraftSource {
                    id: Uuid::new_v4(),
                    target: SourceTarget::Series(series),
                    title: "Signal Grove".into(),
                    progress: Progress::Ordinary,
                    start: None,
                    processing: Processing::AfterTurn,
                    caught_up: CaughtUp::Wait,
                }],
                source_order: SourceOrder::Ordered,
                turn_size: TurnSize::OneItem,
                status: PlaybackStatus::Ready,
                has_started: false,
                replaying: false,
                current: None,
                item_index: 0,
                future: ForecastView::default(),
            },
        );
    }
    (a, b)
}

fn draft_identity(state: &State) -> (DraftId, Uuid, String) {
    let draft = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_ref()
        .expect("the canonical controller draft must be retained");
    (draft.id, draft.generation, draft.title.clone())
}

/// Read-only layout query over the full production root; no focus operation,
/// fabricated widget event, private helper renderer or controller activation.
fn name_click(state: &State, size: Size) -> String {
    let draft = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_ref()
        .unwrap();
    let main = state
        .windows
        .get(WindowKind::Main)
        .expect("native main window");
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::view::view(state, main),
    );
    let target = ui
        .find(iced_test::selector::id(personal::focus_id(
            &FocusKey::Name(draft.id),
        )))
        .expect("the actual Desktop name input must exist");
    let bounds = target.bounds();
    let visible = target.visible_bounds().expect("name input must be visible");
    assert!(
        visible.width + 0.5 >= bounds.width
            && visible.height + 0.5 >= bounds.height,
        "do not force input into a clipped editor field"
    );
    format!("click ({},{})", bounds.x + 12.0, bounds.center_y())
}

fn checkpoint(
    state: State,
    steps: &[Step<'_>],
    output: &Path,
    name: &str,
    trace: &mut Vec<Value>,
) -> State {
    let state = stage(
        state,
        steps,
        &output.join(format!("{name}.png")),
        Size::new(1920.0, 1080.0),
    );
    let p = &state.domains.ui.state.channels.personal;
    trace.push(json!({
        "stage": name,
        "inputs": steps.iter().map(|step| match step {
            Step::Input(input) => json!({"widget_input":input}),
            Step::Message(message) => json!({"explicit_message":format!("{message:?}")}),
            Step::Frames(count) => json!({"frames":count}),
        }).collect::<Vec<_>>(),
        "mode":format!("{:?}",state.interface_mode),
        "view":format!("{:?}",state.domains.ui.state.view),
        "personal_route":format!("{:?}",p.presentation.route),
        "editor_target":tenfoot::editor_target(&state).map(|target|format!("{target:?}")),
        "draft":p.draft.as_ref().map(|draft|json!({
            "id":format!("{:?}",draft.id), "generation":draft.generation,
            "title":draft.title,"editing":draft.editing,
        })),
        "navigation_depth":(state.domains.ui.state.navigation.depth() as usize - 1),
        "playback_pending":p.playback_pending.map(|(id,intent)|json!({
            "id":id,"intent":format!("{intent:?}"),
        })),
    }));
    // Persist before assertions so a genuine failure retains its last native
    // frame and state/input trace. No pass receipt is written by this helper.
    fs::write(output.join("trace.json"), serde_json::to_vec_pretty(&json!({
        "logical_size":[1920,1080],
        "input_boundary":"widget-owned Emulator events; global subscription input unverified",
        "fixture_boundary":"canonical API and authority; personal capabilities/Boards directly seeded; no personal API",
        "stages":trace,
    })).unwrap()).unwrap();
    state
}

#[test]
#[ignore = "native WGPU and isolated XDG/capture directory required; no live services"]
fn native_tenfoot_channel_editor_retains_draft_and_blocks_conflicting_channel()
{
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("parent-scheduled isolated capture directory"),
    )
    .join("tenfoot-channel-editor");
    fs::create_dir_all(&output).unwrap();
    let (state, api) = fixture();
    assert!(
        api.personal_channel_api().is_err(),
        "this fixture must not silently authorize personal mutations"
    );
    let mut trace = vec![];
    use Step::Input as I;
    let mut state = checkpoint(
        state,
        // The collapsed rail shows an icon. Use the real remote activation,
        // then exercise the visible controls throughout the handoff.
        &[Step::Message(DomainMessage::Ui(
            ferrex_player_ui::domains::ui::shell_ui::UiShellMessage::TenFoot(
                tenfoot::Message::ActivateHeader(
                    tenfoot::HeaderTarget::Channels,
                ),
            )
            .into(),
        ))],
        &output,
        "01-authority-bound-directory",
        &mut trace,
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    let (a, b) = seed_boards(&mut state);
    state = checkpoint(
        state,
        &[I("click \"Evening series\"")],
        &output,
        "02-seeded-board-a",
        &mut trace,
    );
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        Route::Board(a)
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .playback_pending
            .is_none()
    );
    let caller_depth = (state.domains.ui.state.navigation.depth() as usize - 1);

    state = checkpoint(
        state,
        &[
            I("click \"Schedule\""),
            I("click \"Edit sources & schedule in Desktop mode\""),
        ],
        &output,
        "03-desktop-editor-a",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::Desktop);
    assert_eq!(
        tenfoot::editor_target(&state),
        Some(EditorTarget::Channel(a))
    );
    let original = draft_identity(&state);
    let click = name_click(&state, Size::new(1920.0, 1080.0));
    state = checkpoint(
        state,
        &[I(&click), I("type \" native edit\"")],
        &output,
        "04-actual-name-edit",
        &mut trace,
    );
    let edited = draft_identity(&state);
    assert_eq!(edited.0, original.0);
    assert_ne!(edited.1, original.1);
    assert_ne!(edited.2, original.2);
    assert!(edited.2.contains("native edit"));

    state = checkpoint(
        state,
        &[I("click \"Return to couch view\"")],
        &output,
        "05-exact-board-a-return",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::TenFoot);
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        Route::Board(a)
    );
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        caller_depth
    );
    assert_eq!(draft_identity(&state), edited);

    // Same-channel entry reuses the controller's edited draft.
    state = checkpoint(
        state,
        &[
            I("click \"Schedule\""),
            I("click \"Edit sources & schedule in Desktop mode\""),
        ],
        &output,
        "06-same-channel-reopen",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::Desktop);
    assert_eq!(draft_identity(&state), edited);
    state = checkpoint(
        state,
        &[I("click \"Return to couch view\"")],
        &output,
        "07-same-channel-second-return",
        &mut trace,
    );
    assert_eq!(draft_identity(&state), edited);
    state = checkpoint(
        state,
        &[I("click \"All channels\"")],
        &output,
        "08-visible-back-to-directory",
        &mut trace,
    );
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        Route::Directory,
        "visible Back must leave the board; do not add a second Back or force a route past a failed return"
    );
    state = checkpoint(
        state,
        &[I("click \"Weekend series\"")],
        &output,
        "09-conflicting-board-b",
        &mut trace,
    );
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        Route::Board(b)
    );
    assert!(
        tenfoot::editor_blocked_reason(&state, EditorTarget::Channel(b))
            .is_some()
    );
    let blocked_depth =
        (state.domains.ui.state.navigation.depth() as usize - 1);

    // A pointer attempt on the visible disabled control must not enter B or
    // replace A. Entry-level stale-action injection is covered by the existing
    // focused owner checks, not mislabeled as physical native input here.
    state = checkpoint(
        state,
        &[
            I("click \"Schedule\""),
            I("click \"Edit sources & schedule in Desktop mode\""),
        ],
        &output,
        "10-other-channel-control-blocked",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::TenFoot);
    assert!(!tenfoot::editor_active(&state));
    assert_eq!(draft_identity(&state), edited);
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        blocked_depth
    );

    state = checkpoint(
        state,
        &[I("click \"Continue channel draft in Desktop mode\"")],
        &output,
        "11-continue-retained-a-from-b",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::Desktop);
    assert_eq!(
        tenfoot::editor_target(&state),
        Some(EditorTarget::RetainedChannelDraft)
    );
    assert_eq!(draft_identity(&state), edited);
    state = checkpoint(
        state,
        &[I("click \"Return to couch view\"")],
        &output,
        "12-exact-board-b-return",
        &mut trace,
    );
    assert_eq!(state.interface_mode, InterfaceMode::TenFoot);
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        Route::Board(b)
    );
    assert_eq!(draft_identity(&state), edited);
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .playback_pending
            .is_none()
    );
    assert_eq!(api.collection_add_attempts(), 0);
    assert!(api.channel_fixture_requests().is_empty());
    fs::write(output.join("assertions-completed.json"), serde_json::to_vec_pretty(&json!({
        "assertions_completed":true,
        "claim":"native widget/reducer editor return, same-channel reuse, conflicting disabled control and retained continuation",
        "not_established":["backend personal capability or mutation","playback/Retry","Save","global Escape or physical remote","viewport/focus acceptance","visual approval"],
        "draft_id":format!("{:?}",edited.0),
    })).unwrap()).unwrap();
}

#[test]
#[ignore = "native WGPU and isolated XDG/capture directory required; no live services"]
fn native_collection_starter_returns_to_the_same_empty_lineup() {
    collection_starter(true);
}

#[test]
#[ignore = "native WGPU and isolated XDG/capture directory required; no live services"]
fn native_collection_starter_uses_the_desktop_picker() {
    collection_starter(false);
}

fn collection_starter(remote: bool) {
    use super::collection_save_tests::stage_live;
    use Step::Input as I;
    use ferrex_player_ui::common::focus::SpatialDirection::{Down, Right};

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = if remote {
        PlayerScenario::TenFootChannelsCreate
    } else {
        PlayerScenario::DesktopChannelsBrowse
    }
    .build(&config);
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap())
            .join("tenfoot-channel-editor");
    fs::create_dir_all(&output).unwrap();
    let (target, size, steps) = if remote {
        (
            "tv",
            Size::new(1280., 720.),
            vec![
                Step::move_focus(Right),
                Step::move_focus(Down),
                I("type enter"),
            ],
        )
    } else {
        (
            "desktop",
            Size::new(1440., 900.),
            vec![I("click \"Lineup from a collection\"")],
        )
    };
    let shot = |name: &str| output.join(format!("{target}-{name}.png"));
    state = stage_live(state, &[], &shot("choose-collection"), size);
    assert!(state.domains.ui.state.channels.draft.is_none());
    // This preset has collection support and no live catalogue. Opening
    // or backing out must never select, save or play anything.
    state = stage_live(state, &steps, &shot("private-collections"), size);
    let channels = &state.domains.ui.state.channels;
    assert_eq!(state.interface_mode.is_tenfoot(), remote);
    assert!(channels.draft.as_ref().unwrap().items.is_empty());
    let generation = channels.draft_generation;
    state = stage_live(
        state,
        &[I("click \"Back to lineup\"")],
        &shot("empty-lineup"),
        size,
    );
    let channels = &state.domains.ui.state.channels;
    assert_eq!(state.interface_mode.is_tenfoot(), remote);
    assert_eq!(channels.draft_generation, generation);
    assert!(channels.draft.as_ref().unwrap().items.is_empty());
    assert!(channels.preview.is_none() && channels.preview_request.is_none());
    assert!(
        channels.personal.writes.is_empty()
            && channels.personal.playback_pending.is_none()
    );
}

#[test]
#[ignore = "native WGPU and isolated XDG/capture directory required; no live services"]
fn native_tenfoot_adding_another_follow_stays_on_the_couch_and_waits_for_consent()
 {
    use Step::Input as I;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::TenFootChannelsCreate.build(&config);
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let size = Size::new(1280., 720.);
    state = stage(
        state,
        &[I("click \"Follow a series\"")],
        &output.join("follow-start.png"),
        size,
    );
    assert!(state.interface_mode.is_tenfoot());
    let s = &mut state.domains.ui.state.channels.personal;
    assert!(personal::standard::following_picker(s));
    // The isolated preset has no authenticated search or membership transport.
    // Supply a read result only; all subsequent inputs go to the real view.
    s.reads.leave_scene();
    s.error = None;
    let series =
        SeriesID(Uuid::from_u128(0x3000_0000_0000_7000_8000_0000_0000_0000));
    s.series_picker = PickerPage {
        loaded: true,
        items: vec![PickerItem {
            target: SourceTarget::Series(series),
            series_key: None,
            title: "Signal Grove".to_owned(),
            subtitle: Some("Mystery · 2024".to_owned()),
        }],
        ..Default::default()
    };
    assert!(s.following.replace(vec![]));
    state = stage(state, &[], &output.join("follow-series.png"), size);
    state = super::collection_save_tests::stage_live(
        state,
        &[
            Step::move_focus(
                ferrex_player_ui::common::focus::SpatialDirection::Down,
            ),
            I("type enter"),
        ],
        &output.join("follow-review.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .follow_choice
            .is_some()
    );
    // A repeated OK must land on Back, without writing or starting playback.
    state = super::collection_save_tests::stage_live(
        state,
        &[I("type enter")],
        &output.join("follow-back.png"),
        size,
    );
    let s = &state.domains.ui.state.channels.personal;
    assert!(
        s.guide.follow_choice.is_none()
            && s.writes.is_empty()
            && s.playback_pending.is_none()
    );
    state = stage(
        state,
        &[I("click \"Find a series\"")],
        &output.join("follow-search.png"),
        size,
    );
    let s = &state.domains.ui.state.channels.personal;
    assert!(s.guide.follow_choice.is_none() && s.guide.finding.is_some());
    assert!(s.writes.is_empty() && s.playback_pending.is_none());
    assert!(state.interface_mode.is_tenfoot());
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_tenfoot_channel_remote_editor_returns_to_cancel_before_archiving() {
    use super::collection_save_tests::stage_live;
    use Step::Input as I;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::TenFootChannelsBrowse.build(&config);
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let size = Size::new(1280., 720.);
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let s = &mut state.domains.ui.state.channels.personal;
    // This isolated guide has no transport to finish its initial refresh.
    // Archiving is deliberately disabled until the guide has settled.
    s.reads.leave_target(&ReadTarget::Directory);
    s.capability_checked = true;
    s.channels.retain(|row| row.title == "After hours");
    let original = s.channels.clone();
    assert_eq!(original.len(), 1);
    state = stage_live(
        state,
        &[
            I("click \"Archive\""),
            Step::move_focus(
                ferrex_player_ui::common::focus::SpatialDirection::Right,
            ),
        ],
        &output.join("channel-archive.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .confirm
            .is_some()
    );
    state = stage_live(
        state,
        &[I("type escape")],
        &output.join("channel-archive-back.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .guide
            .confirm
            .is_none()
    );
    state = stage_live(
        state,
        &[I("click \"Archive\""), I("type enter")],
        &output.join("channel-archive-kept.png"),
        size,
    );
    let s = &state.domains.ui.state.channels.personal;
    assert_eq!(s.channels.len(), 1);
    assert_eq!(s.channels[0].id, original[0].id);
    assert!(!s.channels[0].archived);
    assert!(
        s.guide.confirm.is_none()
            && s.guide.sending.is_none()
            && s.guide.feedback.is_none()
    );
    assert!(s.writes.is_empty() && s.playback_pending.is_none());
}

#[test]
#[ignore = "native WGPU and isolated XDG/capture directory required; no live services"]
fn native_tenfoot_channel_remote_editor_retains_name_and_cancels_schedule() {
    use super::collection_save_tests::stage_live;
    use Step::Input as I;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::TenFootChannelsCreate.build(&config);
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    let size = Size::new(1280., 720.);
    state = stage_live(
        state,
        &[I("click \"Personal channel\"")],
        &output.join("channel-form.png"),
        size,
    );
    assert!(state.interface_mode.is_tenfoot());
    let s = &state.domains.ui.state.channels.personal;
    let draft = s.draft.as_ref().unwrap().id;
    assert_eq!(s.presentation.route, Route::Sources(draft));
    state = stage_live(
        state,
        &[
            I("type enter"),
            Step::move_focus(
                ferrex_player_ui::common::focus::SpatialDirection::Right,
            ),
            I("type enter"),
        ],
        &output.join("channel-name.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .unwrap()
            .title
            .is_empty()
    );
    state = stage_live(
        state,
        &[I("click \"Use name\""), I("click \"Edit schedule\"")],
        &output.join("channel-schedule.png"),
        size,
    );
    let s = &state.domains.ui.state.channels.personal;
    assert_eq!(s.draft.as_ref().unwrap().title, "B");
    assert_eq!(s.presentation.route, Route::TurnSettings(draft));
    state = stage_live(
        state,
        &[I("click \"Cancel\""), I("click \"Add source\"")],
        &output.join("channel-pick.png"),
        size,
    );
    let s = &mut state.domains.ui.state.channels.personal;
    assert_eq!(s.presentation.route, Route::Picker(draft));
    s.reads.leave_scene();
    s.error = None;
    s.series_picker = PickerPage {
        loaded: true,
        items: vec![PickerItem {
            target: SourceTarget::Series(SeriesID(Uuid::from_u128(
                0x3000_0000_0000_7000_8000_0000_0000_0000,
            ))),
            series_key: None,
            title: "Signal Grove".to_owned(),
            subtitle: Some("Mystery · 2024".to_owned()),
        }],
        ..Default::default()
    };
    state = stage_live(
        state,
        &[I("click \"Add source\""), I("click \"Done\"")],
        &output.join("channel-form-picked.png"),
        size,
    );
    let s = &state.domains.ui.state.channels.personal;
    assert_eq!(s.draft.as_ref().unwrap().sources.len(), 1);
    assert_eq!(s.presentation.route, Route::Sources(draft));
    state = stage_live(
        state,
        &[
            I("click \"Discard…\""),
            Step::move_focus(
                ferrex_player_ui::common::focus::SpatialDirection::Right,
            ),
            I("type escape"),
        ],
        &output.join("channel-back.png"),
        size,
    );
    assert!(state.domains.ui.state.channels.personal.discard.is_none());
    state = stage_live(
        state,
        &[I("click \"Discard…\""), I("type enter")],
        &output.join("channel-kept.png"),
        Size::new(960., 540.),
    );
    let s = &state.domains.ui.state.channels.personal;
    assert_eq!(s.draft.as_ref().unwrap().title, "B");
    assert!(
        s.discard.is_none()
            && s.writes.is_empty()
            && s.playback_pending.is_none()
    );
    assert!(state.interface_mode.is_tenfoot());
}
