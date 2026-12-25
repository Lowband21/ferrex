use super::*;
use crate::domains::ui::{
    exploration::{
        presentation::{
            self, RunBinding, SessionBinding, progress::tests::readback,
        },
        view,
    },
    search_sessions::Route,
    types::ViewState,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryProgressOutcome, DiscoveryProgressState,
};

fn begin_observed(state: &mut State) -> (DiscoveryOperation, RunBinding) {
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    if state.domains.ui.state.search_sessions.active.is_nil() {
        state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    }
    state.domains.ui.state.view = ViewState::Search(Route::Results(
        state.domains.ui.state.search_sessions.active,
    ));
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Page;
    state.domains.search.state.query = "Disposable progress fixture".into();
    drop(update_task(state, Message::Start));
    let Command::Discover(request) = state
        .domains
        .ui
        .state
        .exploration
        .pending()
        .unwrap()
        .command
        .clone()
    else {
        panic!()
    };
    let mut op = operation(state, request, &ids()[..2]);
    op.record.status = ProposalStatus::Running;
    let binding =
        RunBinding::new(SessionBinding::capture(state).unwrap(), &op).unwrap();
    op.progress = Some(readback(&binding));
    (op, binding)
}
fn observe(state: &mut State, op: DiscoveryOperation) {
    let epoch = state.domains.ui.state.exploration.epoch;
    drop(finish(
        state,
        epoch,
        op.request_id,
        Ok(Outcome::Operation(op)),
    ));
}

#[tokio::test]
async fn active_run_recovers_a_missed_read_and_publishes_without_resubmission()
{
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("missed-read.json")).await;
    let (active, _) = begin_observed(&mut state);
    let id = active.request_id;
    let mut completed = active.clone();
    completed.record.status = ProposalStatus::Succeeded;
    completed.progress = None;
    api.set_reviewed_operation(completed);
    api.set_discovery_read_error(Some(503));
    let epoch = state.domains.ui.state.exploration.epoch;
    let poll = finish(&mut state, epoch, id, Ok(Outcome::Operation(active)));
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(drain(&mut state, poll), async {
            while api.reviewed_reads().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            api.set_discovery_read_error(None);
        });
    })
    .await
    .expect("poll should finish automatically");
    let review = &state.domains.ui.state.exploration;
    assert_eq!(review.current.as_ref().unwrap().request_id, id);
    assert!(review.pending().is_none());
    assert!(api.discovery_requests().is_empty());
}

#[tokio::test]
async fn completion_native_progress_accepts_current_overlay_and_refuses_hidden_history_modal_or_stale_session()
 {
    use crate::domains::search::types::SearchPresentation;
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _) =
        fixture(&dir.path().join("native-progress.json")).await;
    let (op, binding) = begin_observed(&mut state);
    observe(&mut state, op);
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Library;
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    assert!(view::progress_visible(&state));
    let task = update_task(
        &mut state,
        Message::Presentation(presentation::Message::StartDisplayClock {
            binding: binding.clone(),
        }),
    );
    assert_eq!(outputs(task).await.len(), 1);
    state.domains.ui.state.view = ViewState::Search(Route::History);
    assert!(!view::progress_visible(&state));
    state.domains.ui.state.view = ViewState::Library;
    state.domains.search.state.presentation = SearchPresentation::Hidden;
    assert!(!view::progress_visible(&state));
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    state.domains.ui.state.search_sessions.confirm_clear = true;
    assert!(!view::progress_visible(&state));
    state.domains.ui.state.search_sessions.confirm_clear = false;
    state.domains.ui.state.collection_save.visible = true;
    assert!(!view::progress_visible(&state));
    state.domains.ui.state.collection_save.visible = false;
    state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    drop(update_task(
        &mut state,
        Message::Presentation(presentation::Message::StopDisplayClock {
            binding: binding.clone(),
        }),
    ));
    let task = update_task(
        &mut state,
        Message::Presentation(presentation::Message::StartDisplayClock {
            binding,
        }),
    );
    assert!(outputs(task).await.is_empty());
}

#[tokio::test]
async fn discovery_progress_display_tick_is_single_fenced_and_ephemeral() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("clock.json")).await;
    let (op, binding) = begin_observed(&mut state);
    observe(&mut state, op);
    let journal = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    let task = update_task(
        &mut state,
        Message::Presentation(presentation::Message::StartDisplayClock {
            binding: binding.clone(),
        }),
    );
    let duplicate = update_task(
        &mut state,
        Message::Presentation(presentation::Message::StartDisplayClock {
            binding: binding.clone(),
        }),
    );
    assert!(
        outputs(duplicate).await.is_empty(),
        "one display timer per visible run"
    );
    drop(update_task(
        &mut state,
        Message::Presentation(presentation::Message::StopDisplayClock {
            binding: binding.clone(),
        }),
    ));
    let ticks = outputs(task).await;
    assert_eq!(
        ticks.len(),
        1,
        "visible active runtime schedules one display tick"
    );
    for message in ticks {
        assert!(
            outputs(crate::update::update(&mut state, message))
                .await
                .is_empty(),
            "hidden timer cannot rearm"
        );
    }
    state.domains.ui.state.view = ViewState::Library;
    let task = update_task(
        &mut state,
        Message::Presentation(presentation::Message::StartDisplayClock {
            binding,
        }),
    );
    assert!(
        outputs(task).await.is_empty(),
        "another route cannot start a clock"
    );
    assert_eq!(
        serde_json::to_value(
            state.domains.ui.state.exploration.journal.as_ref().unwrap()
        )
        .unwrap(),
        journal
    );
    assert!(
        api.discovery_requests().is_empty(),
        "display ticks dispatch no inference"
    );
}

#[tokio::test]
#[ignore = "native renderer; isolated XDG and explicit capture directory required"]
async fn discovery_progress_native_first_pending_active_retry_and_interrupted_compact()
 {
    use iced::advanced::renderer::Headless;
    use iced::{
        Size,
        widget::{container, scrollable},
    };
    use iced_test::{
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    let output = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(std::borrow::Cow::Borrowed(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../design/assets/fonts/Inter.ttf"
        ))));
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .unwrap();
    for (name, size, scale, reported, interrupted) in [
        (
            "progress-unreported",
            Size::new(740.0, 500.0),
            1.0,
            false,
            false,
        ),
        (
            "progress-active-retry",
            Size::new(740.0, 500.0),
            1.0,
            true,
            false,
        ),
        (
            "progress-interrupted150",
            Size::new(400.0, 700.0),
            1.5,
            true,
            true,
        ),
    ] {
        if std::env::var("FERREX_DESIGN_CAPTURE_PROFILE")
            .ok()
            .is_some_and(|profile| profile != name)
        {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut state, _) =
            fixture(&dir.path().join("progress-native.json")).await;
        let (mut op, _) = begin_observed(&mut state);
        if reported {
            if interrupted {
                op.rule = DiscoveryRule::from_request(
                    &op.record.proposal.as_ref().unwrap().request,
                );
                op.record.status = ProposalStatus::Failed;
                op.record.proposal = None;
                op.proposal_revision = None;
                op.record.error =
                    Some("Disposable restart interruption fixture".into());
                let snapshot = &mut op.progress.as_mut().unwrap().snapshot;
                snapshot.state = DiscoveryProgressState::Interrupted;
                snapshot.timing_complete = false;
                snapshot.stages[0].active.clear();
                snapshot.stages[0].interrupted_activities = 1;
                snapshot.stages[0].timing_complete = false;
                snapshot.stages[0].last_outcome =
                    Some(DiscoveryProgressOutcome::Interrupted);
            }
            let epoch = state.domains.ui.state.exploration.epoch;
            let task = finish(
                &mut state,
                epoch,
                op.request_id,
                Ok(Outcome::Operation(op)),
            );
            if interrupted {
                drain(&mut state, task).await;
            } else {
                drop(task);
            }
            if interrupted {
                assert!(
                    state.domains.ui.state.exploration.pending().is_none(),
                    "restart readback completes the stopped operation"
                );
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .exploration
                        .failed_attempt()
                        .is_some()
                );
            }
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .activity(&state)
                    .unwrap()
                    .progress
                    .is_some()
            );
        }
        assert!(
            view::progress_visible(&state),
            "{name}: first pending or interrupted route stays visible"
        );
        let content = view::status(&state, scale).unwrap();
        let mut ui = UserInterface::build(
            container(scrollable(content).height(iced::Length::Fill))
                .padding(16.0 * scale),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut rgba = vec![];
        for _ in 0..3 {
            let mut messages = vec![];
            ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            ui.draw(
                &mut renderer,
                &crate::domains::ui::theme::MediaServerTheme::theme(),
                &iced::advanced::renderer::Style {
                    text_color: iced::Color::from_rgb8(242, 242, 235),
                },
                mouse::Cursor::Unavailable,
            );
            rgba = <iced::Renderer as Headless>::screenshot(
                &mut renderer,
                Size::new(size.width as u32, size.height as u32),
                1.0,
                iced::Color::from_rgb8(10, 17, 23),
            );
        }
        ::image::save_buffer_with_format(
            output.join(format!("{name}.png")),
            &rgba,
            size.width as u32,
            size.height as u32,
            ::image::ColorType::Rgba8,
            ::image::ImageFormat::Png,
        )
        .unwrap();
    }
}
