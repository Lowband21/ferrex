//! Retained production journey, with actual native keyboard and canonical isolated API.
use super::collection_save_tests::{Step, stage};
use super::*;
use crate::app::presets::collection_continuation as fixture;
use ferrex_core::api::types::collections::ListCollectionItemsRequest;
use ferrex_player_ui::{
    domains::ui::collection_save::{CollectionSaveFocus, SavePhase},
    infra::{
        design_preview::collection_continuation::*, services::api::ApiService,
    },
};
use uuid::Uuid;
fn session(s: &State) -> &Session {
    s.design_preview
        .as_ref()
        .unwrap()
        .continuation
        .as_ref()
        .unwrap()
}
fn occurrence(s: &State, reference: &str) -> Uuid {
    session(s)
        .pool
        .iter()
        .find(|o| o.media == fixture::media_id(reference))
        .unwrap()
        .id
}
fn keyboard(s: State, action: Action, out: &Path, size: Size) -> State {
    let controls = session(&s).controls();
    let target = controls.iter().position(|(_, a)| *a == action).unwrap();
    let current = session(&s).focus % controls.len();
    let mut steps: Vec<Step> =
        std::iter::repeat_with(|| Step::Input("type tab"))
            .take((target + controls.len() - current) % controls.len())
            .collect();
    steps.extend([Step::Input("type enter"), Step::Frames(20)]);
    stage(s, &steps, out, size)
}
fn focused_bounds(s: &State, size: Size) -> serde_json::Value {
    let session = session(s);
    let controls = session.controls();
    let action = &controls[session.focus % controls.len()].1;
    let tag = format!(
        "collection-control:{}:{}:{}:{action:?}",
        session.id, session.generation, session.pool_revision
    );
    let window = s
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
        .unwrap();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        crate::view::view(s, window),
    );
    let target = ui.find(iced_test::selector::id(tag)).unwrap();
    let viewport = ui
        .find(iced_test::selector::id(
            "collection-continuation-candidates",
        ))
        .unwrap();
    let visible = target
        .visible_bounds()
        .expect("focused action must be visible");
    let vp = viewport.visible_bounds().unwrap();
    assert!(
        visible.height + 0.5 >= target.bounds().height
            && visible.width + 0.5 >= target.bounds().width,
        "whole focused action must be visible"
    );
    assert!(
        visible.y >= vp.y - 0.5
            && visible.y + visible.height <= vp.y + vp.height + 0.5
    );
    let iced_test::selector::Target::Scrollable { translation, .. } = viewport
    else {
        panic!("real candidate scrollable")
    };
    assert!(
        (translation.y - session.scroll).abs() < 1.0,
        "model and actual candidate offset agree"
    );
    serde_json::json!({"action":format!("{action:?}"),"bounds":{"x":visible.x,"y":visible.y,"width":visible.width,"height":visible.height},"viewport":{"x":vp.x,"y":vp.y,"width":vp.width,"height":vp.height},"actual_scroll":translation.y})
}
fn save(
    s: State,
    reference: &str,
    out: &Path,
    prefix: &str,
    size: Size,
) -> State {
    let id = occurrence(&s, reference);
    let destination = session(&s).destination;
    let s = keyboard(
        s,
        Action::Save(id),
        &out.join(format!("{prefix}-chooser.png")),
        size,
    );
    assert!(s.domains.ui.state.collection_save.visible);
    assert_eq!(
        s.domains.ui.state.collection_save.media_id(),
        Some(fixture::media_id(reference))
    );
    let save = &s.domains.ui.state.collection_save;
    let targets = save.focus_targets();
    let current = targets
        .iter()
        .position(|t| save.focus.as_ref() == Some(t))
        .unwrap();
    let target = targets
        .iter()
        .position(|t| *t == CollectionSaveFocus::Destination(destination))
        .unwrap();
    let mut steps: Vec<Step> =
        std::iter::repeat_with(|| Step::Input("type tab"))
            .take((target + targets.len() - current) % targets.len())
            .collect();
    steps.extend([
        Step::Input("type enter"),
        Step::Input("type tab"),
        Step::Input("type enter"),
        Step::Frames(20),
    ]);
    let s = stage(s, &steps, &out.join(format!("{prefix}-added.png")), size);
    assert_eq!(
        s.domains.ui.state.collection_save.selected(),
        Some(destination)
    );
    assert_eq!(
        s.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert!(session(&s).is_member(fixture::media_id(reference)));
    stage(
        s,
        &[Step::Input("type escape")],
        &out.join(format!("{prefix}-returned.png")),
        size,
    )
}
#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_accumulated_collection_scope_reference_and_exact_resume() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _cx = runtime.enter();
    let tmp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let preview = crate::design_preview::DesignPreviewConfig {
        bundle: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../design/tokens.json"),
        scenario: PlayerScenario::DesktopCollectionContinuation,
        viewport: Size::new(1440., 1000.),
        capture_dir: evidence.clone(),
        auto_capture: false,
        session_checkpoint: None,
    };
    let (mut s, _) = crate::design_preview::boot(&config, &preview);
    let (_, api) = fixture::fixture(&config);
    s.api_service = api.clone();
    s.domains.search.service = std::sync::Arc::new(
        ferrex_player_ui::domains::search::SearchService::new(
            Some(api.clone()),
            Some(std::sync::Arc::new(
                s.domains.ui.state.repo_accessor.clone(),
            )),
        ),
    );
    let size = Size::new(1440., 1000.);
    s = stage(
        s,
        &[Step::Input("click \"Find more\"")],
        &evidence.join("01-initial-direction.png"),
        size,
    );
    assert!(session(&s).references.is_empty());
    assert_eq!(
        session(&s).pending_reference,
        Some(fixture::media_id("movie-09"))
    );
    s = keyboard(
        s,
        Action::ChooseReferenceAspect("world-rules".into()),
        &evidence.join("02-initial-pool.png"),
        size,
    );
    assert_eq!(session(&s).pool.len(), 8);
    if std::env::var_os("FERREX_CONTINUATION_ART_CAPTURE_ONLY").is_some() {
        return;
    }
    s = save(s, "series-12", &evidence, "03-community", size);
    s = save(s, "series-03", &evidence, "04-apbio", size);
    assert_eq!(
        session(&s)
            .membership
            .iter()
            .filter(|m| m.destination == session(&s).destination
                && m.presence == Presence::Present)
            .count(),
        4
    );
    let skip = occurrence(&s, "series-08");
    s = keyboard(
        s,
        Action::Skip(skip),
        &evidence.join("05-skipped.png"),
        size,
    );
    let ben = occurrence(&s, "series-07");
    s = keyboard(
        s,
        Action::SelectFeedback {
            occurrence: Some(ben),
            facet: "animation".into(),
            direction: Direction::Less,
        },
        &evidence.join("06-scope-animation.png"),
        size,
    );
    s = keyboard(
        s,
        Action::ChooseScope(Scope::ThisSuggestion(ben)),
        &evidence.join("07-casual.png"),
        size,
    );
    assert_eq!(
        session(&s).occurrence(ben).unwrap().media,
        fixture::media_id("series-11")
    );
    s = keyboard(
        s,
        Action::SelectFeedback {
            occurrence: Some(ben),
            facet: "dating".into(),
            direction: Direction::Less,
        },
        &evidence.join("08-scope-dating.png"),
        size,
    );
    s = keyboard(
        s,
        Action::ChooseScope(Scope::ThisSuggestion(ben)),
        &evidence.join("09-imperfect-inbetween.png"),
        size,
    );
    assert_eq!(
        session(&s).occurrence(ben).unwrap().media,
        fixture::media_id("movie-06")
    );
    s = keyboard(s, Action::Undo, &evidence.join("10-local-undo.png"), size);
    assert_eq!(
        session(&s).occurrence(ben).unwrap().media,
        fixture::media_id("series-11")
    );
    assert!(session(&s).seen.contains(&fixture::media_id("movie-06")));
    s = keyboard(
        s,
        Action::OpenReferenceSearch("Castle".into()),
        &evidence.join("11-ordinary-search.png"),
        size,
    );
    assert!(s.domains.search.state.presentation.is_open());
    assert_eq!(s.domains.search.state.query, "Castle");
    let castle = fixture::media_id("series-10");
    let result = s
        .domains
        .search
        .state
        .results
        .iter()
        .position(|r| {
            r.media_ref.as_ref().and_then(
                ferrex_player_ui::domains::ui::collection_save::search_media_id,
            ) == Some(castle)
        })
        .expect(
            "production Search request must return canonical fixture Castle",
        );
    assert_eq!(result, 0, "exact query has its canonical first result");
    s = stage(
        s,
        &[
            Step::Input("type tab"),
            Step::Input("type enter"),
            Step::Frames(20),
        ],
        &evidence.join("12-castle-detail.png"),
        size,
    );
    assert_eq!(
        session(&s).reference_search.as_ref().unwrap().selected,
        Some(castle)
    );
    assert!(!s.domains.search.state.presentation.is_open());
    s = stage(
        s,
        &[Step::Input("click \"Back to Search\"")],
        &evidence.join("13-search-back.png"),
        size,
    );
    assert!(s.domains.search.state.presentation.is_open());
    assert_eq!(s.domains.search.state.query, "Castle");
    s = stage(
        s,
        &[Step::Input("type enter"), Step::Frames(20)],
        &evidence.join("14-castle-reinspect.png"),
        size,
    );
    s = stage(
        s,
        &[Step::Input("click \"Use as reference\"")],
        &evidence.join("15-reference-aspect.png"),
        size,
    );
    assert_eq!(session(&s).pending_reference, Some(castle));
    s = keyboard(
        s,
        Action::ChooseReferenceAspect("investigations".into()),
        &evidence.join("16-reference-committed.png"),
        size,
    );
    assert!(!session(&s).is_member(castle));
    assert_eq!(session(&s).pool.len(), 8);
    s = keyboard(
        s,
        Action::Request(Operation::Append),
        &evidence.join("17-bones-ides-appended.png"),
        size,
    );
    assert_eq!(session(&s).pool.len(), 10);
    s = save(s, "series-09", &evidence, "18-bones", size);
    let destination = session(&s).destination;
    let membership = runtime
        .block_on(api.list_collection_items(
            destination,
            ListCollectionItemsRequest::default(),
        ))
        .unwrap();
    assert_eq!(membership.items.len(), 5);
    for reference in [
        "movie-11",
        "movie-09",
        "series-12",
        "series-03",
        "series-09",
    ] {
        assert!(
            membership
                .items
                .iter()
                .any(|m| m.media_id == fixture::media_id(reference))
        );
    }
    assert!(!membership.items.iter().any(|m| m.media_id == castle));
    let pool = session(&s).pool.clone();
    let references = session(&s).references.clone();
    let scroll = session(&s).scroll;
    let focus = session(&s).focus;
    s = stage(
        s,
        &[Step::Input("type escape")],
        &evidence.join("19-actual-collection.png"),
        size,
    );
    assert_eq!(session(&s).route, Route::Collection);
    assert_eq!(
        ferrex_player_ui::domains::ui::collections::collections_tab(&s)
            .unwrap()
            .item_states
            .get(&destination)
            .unwrap()
            .items
            .len(),
        5,
        "actual revisited collection cache must show current members"
    );
    s = stage(
        s,
        &[Step::Input("click \"Resume exploration\"")],
        &evidence.join("20-resumed.png"),
        size,
    );
    assert_eq!(session(&s).pool, pool);
    assert_eq!(session(&s).references, references);
    assert_eq!(session(&s).scroll, scroll);
    assert_eq!(session(&s).focus, focus);
    s = keyboard(
        s,
        Action::SelectFeedback {
            occurrence: None,
            facet: "unexpected".into(),
            direction: Direction::More,
        },
        &evidence.join("21-next-scope.png"),
        size,
    );
    s = keyboard(
        s,
        Action::ChooseScope(Scope::NextSuggestions),
        &evidence.join("22-next-steering.png"),
        size,
    );
    assert_eq!(session(&s).pool.len(), 10);
    s = keyboard(
        s,
        Action::Request(Operation::Append),
        &evidence.join("23-contractor-1883.png"),
        size,
    );
    assert_eq!(session(&s).pool.len(), 12);
    let controls = session(&s).controls();
    let target = controls
        .iter()
        .position(|(_, a)| *a == Action::Request(Operation::Append))
        .unwrap();
    let current = session(&s).focus % controls.len();
    let steps: Vec<Step> = std::iter::repeat_with(|| Step::Input("type tab"))
        .take((target + controls.len() - current) % controls.len())
        .collect();
    s = stage(s, &steps, &evidence.join("24-keyboard-reveal.png"), size);
    let bounds = focused_bounds(&s, size);
    assert!(
        session(&s).scroll > 0.0,
        "keyboard must reveal a below-fold action"
    );
    s = stage(
        s,
        &[Step::Input("type enter"), Step::Frames(20)],
        &evidence.join("25-no-alternative.png"),
        size,
    );
    assert_eq!(session(&s).status, Status::NoAlternative);
    assert_eq!(session(&s).pool.len(), 12);
    let membership = runtime
        .block_on(api.list_collection_items(
            destination,
            ListCollectionItemsRequest::default(),
        ))
        .unwrap();
    assert_eq!(membership.items.len(), 5);
    assert_eq!(api.collection_add_attempts(), 3);
    assert!(
        api.global_search_requests()
            .iter()
            .any(|q| q.text == "Castle")
    );
    let projection = serde_json::to_value(session(&s)).unwrap();
    fs::write(evidence.join("journey-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({"status":"bounded-native-journey-passed","viewport":[1440,1000],"membership":membership.items.iter().map(|m|m.media_id).collect::<Vec<_>>(),"collection_add_attempts":3,"focused_control":bounds,"session":projection,"native_input":["pointer Find more entry and detail Use as reference / Back to Search / Resume","Tab/Enter scoped selection, replacement, Undo, append and production Save destination/submit","Escape dismisses each Save"],"explicit_seams":["isolated API fixture replaces service before Begin","production SearchService issues a grouped global-search request to the isolated canonical-card fixture","real FrameTick delivered because Emulator does not broadcast subscriptions","renderer recreated between retained-state captures"],"not_verified":["model recommendation quality","live collection writes","durable sessions","mobile","playback"]})).unwrap()).unwrap();
}

/// Declared continuation checkpoint, independently seeded rather than a replay
/// of the retained main prefix. Validates the footer/reveal correction only.
#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_collection_continuation_checkpoint_keyboard_reveal_and_no_alternative()
 {
    use ferrex_core::api::types::collections::CollectionMember;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _cx = runtime.enter();
    let tmp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp.path().join("tail"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let preview = crate::design_preview::DesignPreviewConfig {
        bundle: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../design/tokens.json"),
        scenario: PlayerScenario::DesktopCollectionContinuation,
        viewport: Size::new(1440., 1000.),
        capture_dir: evidence.clone(),
        auto_capture: false,
        session_checkpoint: None,
    };
    let (mut s, _) = crate::design_preview::boot(&config, &preview);
    let (_, api) = fixture::fixture(&config);
    s.api_service = api.clone();
    drop(crate::collection_continuation_preview::update(
        &mut s,
        Action::Begin {
            reference: fixture::media_id("movie-09"),
            aspect: "world-rules".into(),
        },
    ));
    let member_refs = [
        "movie-11",
        "movie-09",
        "series-12",
        "series-03",
        "series-09",
    ];
    let pool_refs = [
        "series-12",
        "series-04",
        "series-08",
        "series-11",
        "series-03",
        "movie-10",
        "series-05",
        "movie-07",
        "series-09",
        "movie-05",
        "movie-02",
        "series-01",
    ];
    let checkpoint = s
        .design_preview
        .as_mut()
        .unwrap()
        .continuation
        .as_mut()
        .unwrap();
    checkpoint.pool = pool_refs
        .iter()
        .map(|r| Occurrence {
            id: Uuid::new_v4(),
            media: fixture::media_id(r),
            revision: 0,
            decision: if *r == "series-08" {
                Decision::Skipped
            } else {
                Decision::Undecided
            },
        })
        .collect();
    checkpoint.membership = member_refs
        .iter()
        .map(|r| Membership {
            media: fixture::media_id(r),
            destination: checkpoint.destination,
            presence: Presence::Present,
        })
        .collect();
    checkpoint.references = vec![
        Reference {
            media: fixture::media_id("movie-09"),
            aspect: "world-rules".into(),
        },
        Reference {
            media: fixture::media_id("series-10"),
            aspect: "investigations".into(),
        },
    ];
    checkpoint.feedback = vec![Feedback {
        occurrence: None,
        facet: "unexpected".into(),
        direction: Direction::More,
        scope: Scope::NextSuggestions,
    }];
    checkpoint.future_facet = Some("unexpected".into());
    checkpoint.pending = None;
    checkpoint.status = Status::Idle;
    checkpoint.pool_revision = 5;
    checkpoint.route = Route::Exploration;
    checkpoint.seen = checkpoint.pool.iter().map(|o| o.media).collect();
    checkpoint.focus = checkpoint
        .controls()
        .iter()
        .position(|(_, a)| *a == Action::Request(Operation::Append))
        .unwrap();
    let destination = checkpoint.destination;
    let members = member_refs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            CollectionMember::new(
                fixture::media_id(r),
                checkpoint.work(fixture::media_id(r)).unwrap().title.clone(),
                i as u32,
            )
        })
        .collect::<Vec<_>>();
    let mut detail = runtime
        .block_on(
            ferrex_player_ui::domains::ui::collections::load_collection_detail(
                api.clone(),
                destination,
            ),
        )
        .unwrap();
    detail.summary.item_count = 5;
    detail.summary.materialization.item_count = 5;
    detail.summary.version.revision = 4;
    detail.items_preview = members.clone();
    api.upsert_collection(detail, members);
    let size = Size::new(1440., 1000.);
    let controls = session(&s).controls();
    // A full real Tab cycle is necessary even when Find more is already selected.
    let steps = std::iter::repeat_with(|| Step::Input("type tab"))
        .take(controls.len())
        .chain([Step::Frames(2)])
        .collect::<Vec<_>>();
    s = stage(s, &steps, &evidence.join("24-keyboard-reveal.png"), size);
    assert_eq!(
        session(&s).controls()
            [session(&s).focus % session(&s).controls().len()]
        .1,
        Action::Request(Operation::Append)
    );
    assert!(
        session(&s).scroll > 0.,
        "actual retained keyboard model must reveal below-fold Find more"
    );
    let diagnostic = focused_bounds(&s, size);
    s = stage(
        s,
        &[Step::Input("type enter"), Step::Frames(20)],
        &evidence.join("25-no-alternative.png"),
        size,
    );
    assert_eq!(session(&s).status, Status::NoAlternative);
    assert_eq!(session(&s).pool.len(), 12);
    let membership = runtime
        .block_on(api.list_collection_items(
            destination,
            ListCollectionItemsRequest::default(),
        ))
        .unwrap();
    assert_eq!(membership.items.len(), 5);
    assert!(
        !membership
            .items
            .iter()
            .any(|m| m.media_id == fixture::media_id("series-10"))
    );
    assert_eq!(
        api.collection_add_attempts(),
        0,
        "checkpoint membership is explicitly seeded, not replayed writes"
    );
    fs::write(evidence.join("tail-proof.json"),serde_json::to_vec_pretty(&serde_json::json!({"status":"bounded-checkpoint-tail-passed","checkpoint":"authored-12-candidate-5-member-tail","checkpoint_seeded":true,"continuous_main_journey":false,"native_input":"full physical Tab cycle then Enter; production scoped request with Frames20","membership":membership.items.iter().map(|m|m.media_id).collect::<Vec<_>>(),"checkpoint_add_attempts":0,"actual_model_scroll":session(&s).scroll,"fresh_simulator_bounds_diagnostic_only":diagnostic,"actual_pixels_require_independent_review":["24-keyboard-reveal.png","25-no-alternative.png"],"session":serde_json::to_value(session(&s)).unwrap()})).unwrap()).unwrap();
}

/// Integration guard: authored previews have no exemption from the production
/// access screen. A missing, expired or mismatched grant must hide the content.
#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_preview_authority_blocks_missing_expired_and_wrong_account() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopMovieDetail.build(&config);
    let window = iced::window::Id::unique();
    state.windows.set(
        ferrex_player_ui::domains::ui::windows::WindowKind::Main,
        window,
    );
    let original = state.content_access.clone().unwrap();
    for invalid in 0..4 {
        state.content_access = Some(original.clone());
        match invalid {
            1 => state.content_access = None,
            2 => ferrex_player_ui::infra::preset_stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| {
                    a.expires_at =
                        chrono::Utc::now() - chrono::Duration::seconds(1)
                },
            ),
            3 => ferrex_player_ui::infra::preset_stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.account_id = Uuid::new_v4(),
            ),
            _ => {}
        }
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(1280., 900.),
            crate::view::view(&state, window),
        );
        assert_eq!(
            ui.find("Reconnecting to your library…").is_ok(),
            invalid != 0
        );
    }
}
