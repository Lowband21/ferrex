//! Desktop presentation with isolated planning replies. Uses the real
//! directory action, guided form, and source-resolution reducer.
use super::{
    collection_save_tests::{Step, stage},
    *,
};
use ferrex_core::api::types::channels::{builder::*, *};
use ferrex_player_ui::domains::ui::channels::authoring::personal::{
    self, builder::Action, model::Route,
};
use uuid::Uuid;

// The guide presets already contain the directory and forecast. Render those
// initial frames before the offline API is asked to refresh their contents.
// Interactive steps below still use the live application and its normal input.
fn initial_frame(state: &mut State, output: &Path, size: Size) {
    use ferrex_player_ui::domains::ui::windows::WindowKind;
    let program = app::application(
        AppConfig::new("http://127.0.0.1:9").with_test_stubs(true),
    );
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in Program::settings(&program).fonts {
            fonts.load_font(font);
        }
    }
    let window = window::Id::unique();
    state.windows.set(WindowKind::Main, window);
    drop(Program::update(
        &program,
        state,
        DomainMessage::Ui(WindowUiMessage::WindowResized(size).into()),
    ));
    let pixels = collection_save_tests::settled_screenshot(
        &program, state, window, size,
    );
    write_png(output, &pixels).unwrap();
}

fn step(
    state: &mut State,
    action: Action,
    suggestion: ChannelSuggestion,
) -> Vec<personal::Effect> {
    let current = &mut state.domains.ui.state.channels.personal;
    let effects = personal::update(current, personal::Message::Builder(action));
    let [
        personal::Effect::Read {
            key,
            request: personal::ReadRequest::Build(request),
        },
    ] = effects.as_slice()
    else {
        panic!("expected a planning request")
    };
    personal::update(
        current,
        personal::Message::ReadCompleted {
            key: key.clone(),
            result: Ok(personal::ReadResponse::Built(Box::new(
                ChannelBuildResponse {
                    request_id: request.request_id,
                    suggestion,
                },
            ))),
        },
    )
}

#[test]
#[ignore = "native renderer and isolated XDG directories required"]
fn native_channel_builder_desktop_guided_review() {
    if let Err(problem) = std::panic::catch_unwind(render_journey) {
        eprintln!(
            "Desktop channel journey stopped at {}",
            panic_message(&problem)
        );
        std::panic::resume_unwind(problem);
    }
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_channel_saved_boards_separate_edits_from_playback() {
    use personal::programme::Section;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temporary = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().to_owned());
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let size = Size::new(1440., 900.);
    let mut turn = PlayerScenario::DesktopChannelsTurn.build(&config);
    initial_frame(&mut turn, &evidence.join("personal-board.png"), size);
    let Route::Board(id) =
        turn.domains.ui.state.channels.personal.presentation.route
    else {
        panic!("expected the personal channel");
    };
    let turn = stage(
        turn,
        &[Step::Input("click \"Schedule\"")],
        &evidence.join("personal-schedule.png"),
        Size::new(960., 680.),
    );
    let personal = &turn.domains.ui.state.channels.personal;
    assert_eq!(personal.section, Section::Schedule);
    assert_eq!(personal.presentation.route, Route::Board(id));
    assert!(personal.playback_pending.is_none() && personal.writes.is_empty());

    let lineup = PlayerScenario::DesktopChannelsManage.build(&config);
    let mode = lineup.domains.ui.state.channels.mode.clone();
    let lineup = stage(lineup, &[], &evidence.join("saved-lineup.png"), size);
    let lineup = stage(
        lineup,
        &[Step::Input("click \"Edit upcoming\"")],
        &evidence.join("edit-upcoming.png"),
        size,
    );
    let channels = &lineup.domains.ui.state.channels;
    assert!(channels.upcoming.is_some());
    assert!(channels.draft.is_none());
    assert_eq!(channels.mode.sessions, mode.sessions);
    assert_eq!(channels.mode.mode, mode.mode);
}

fn render_journey() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temporary = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.path().to_owned());
    fs::create_dir_all(&evidence).unwrap();
    let shot = |name: &str| {
        eprintln!("Rendering {name}");
        evidence.join(format!("{name}.png"))
    };
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopChannelsBrowse.build(&config);
    let size = Size::new(1440., 900.);
    state.domains.ui.state.channels.personal.builder_available = true;
    initial_frame(&mut state, &shot("01-channels"), size);
    let open = collection_save_tests::click_control(
        &state,
        size,
        personal::action_id(&personal::Message::Builder(Action::Open)),
    );
    state = stage(state, &[Step::Input(&open)], &shot("02-builder"), size);
    let current = &mut state.domains.ui.state.channels.personal;
    assert_eq!(current.presentation.route, Route::Builder);
    let _ = personal::update(
        current,
        personal::Message::Builder(Action::Input(
            "A relaxing rotation of cozy mysteries for the weekend".into(),
        )),
    );
    let _ = step(
        &mut state,
        Action::Submit,
        ChannelSuggestion::Question {
            question: "When you finish the last episode, what should happen?"
                .into(),
            choices: vec![
                "Wait for new episodes".into(),
                "Start the shows over".into(),
            ],
        },
    );
    state = stage(state, &[], &shot("03-question"), size);
    let current = &mut state.domains.ui.state.channels.personal;
    let _ = personal::update(
        current,
        personal::Message::Builder(Action::Input("Start over".into())),
    );
    // A second answer must remain reachable with the previous question
    // and answer on screen, even at the narrow desktop width.
    let _ = step(
        &mut state,
        Action::Submit,
        ChannelSuggestion::Question {
            question: "How long should each show play before switching?".into(),
            choices: vec!["One episode".into(), "Two episodes".into()],
        },
    );
    let narrow = Size::new(460., 780.);
    state = stage(state, &[], &shot("03-follow-up"), narrow);
    let _ = collection_save_tests::click_control(
        &state,
        narrow,
        personal::action_id(&personal::Message::Builder(Action::Input(
            String::new(),
        ))),
    );
    let current = &mut state.domains.ui.state.channels.personal;
    let _ = personal::update(
        current,
        personal::Message::Builder(Action::Input("One episode".into())),
    );
    let effects = step(&mut state, Action::Submit, ChannelSuggestion::Personal {
        title: "Weekend mysteries".into(), source_order: SourceOrder::Ordered,
        turn_length: TurnLength::OneItem,
        sources: vec![PlannedSource {
            idea: SourceIdea::BuildCollection {
                title: "Cozy mysteries".into(),
                target_count: None,
                prompt: "Find lighthearted detective series with small-town settings and gentle humor.".into(),
            },
            collection_processing: CollectionProcessing::AfterTurn,
            progress_policy: ChannelProgressPolicy::Independent,
            independent_start: Some(IndependentStart::Beginning),
            caught_up: CaughtUpBehavior::Repeat,
        }],
    });
    assert!(effects.is_empty());
    state = stage(state, &[], &shot("04-source"), size);
    state = stage(state, &[], &shot("05-compact"), Size::new(960., 620.));
    let current = &mut state.domains.ui.state.channels.personal;
    assert_eq!(current.presentation.route, Route::Builder);
    assert!(
        current.writes.is_empty()
            && current.playback_pending.is_none()
            && current.draft.is_none()
    );

    // Exercise the alternate picker without network I/O.
    let lookup = personal::update(
        current,
        personal::Message::Builder(Action::SavedInstead),
    );
    let [personal::Effect::Read { key, .. }] = lookup.as_slice() else {
        panic!("expected collection lookup")
    };
    let item = personal::model::PickerItem {
        title: "Gentle whodunits".into(),
        target: personal::model::SourceTarget::Collection(
            ferrex_core::api::types::collections::CollectionId(Uuid::new_v4()),
        ),
        series_key: None,
        subtitle: Some("14 series".into()),
    };
    personal::update(
        current,
        personal::Message::ReadCompleted {
            key: key.clone(),
            result: Ok(personal::ReadResponse::Picker {
                items: vec![item],
                append: false,
                next_cursor: None,
            }),
        },
    );
    state = stage(state, &[], &shot("06-picker"), size);
    state = stage(
        state,
        &[Step::Input("click \"Gentle whodunits\"")],
        &temporary.path().join("preview-unavailable.png"),
        size,
    );
    let current = &state.domains.ui.state.channels.personal;
    assert!(matches!(current.presentation.route, Route::Sources(_)));
    let draft = current.draft.as_ref().unwrap();
    assert_eq!(draft.sources[0].title, "Gentle whodunits");
    assert_eq!(
        draft.sources[0].caught_up,
        personal::model::CaughtUp::Repeat
    );
    assert!(current.writes.is_empty() && current.playback_pending.is_none());
    // The isolated API has no network preview. Exercise the editor’s retry
    // with fixture turns using the source and generation the editor requested.
    let current = &mut state.domains.ui.state.channels.personal;
    assert!(current.forecast_error.is_some());
    let effects = personal::update(current, personal::Message::Refresh);
    let [personal::Effect::Read { key, .. }] = effects.as_slice() else {
        panic!("expected a preview request");
    };
    let draft = current.draft.as_ref().unwrap();
    let source = &draft.sources[0];
    let mut forecast = current.boards.values().next().unwrap().future.clone();
    for turn in &mut forecast.turns {
        turn.source_id = source.id;
        turn.source_title = source.title.clone();
        turn.progress = source.progress;
        turn.items.truncate(1);
    }
    let preview = personal::model::Preview {
        id: Uuid::new_v4(),
        generation: draft.generation,
        draft_id: draft.id,
        expires_at: i64::MAX,
        content_hash: "source-preview".into(),
        initialization: Default::default(),
        forecast,
    };
    let _ = personal::update(
        current,
        personal::Message::ReadCompleted {
            key: key.clone(),
            result: Ok(personal::ReadResponse::Preview(preview)),
        },
    );
    state = stage(state, &[], &shot("07-review"), size);
    // Compared with the wallpaper alone, a page that covers it stands out.
    let painted = state.wallpapers.behind().unwrap();
    let share = ferrex_player_ui::infra::wallpaper::share(&state);
    let alone = wallpaper_tests::alone(painted, share, size);
    for name in [
        "01-channels",
        "02-builder",
        "03-question",
        "04-source",
        "07-review",
    ] {
        let path = evidence.join(format!("{name}.png"));
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            fs::File::open(path).unwrap(),
        ))
        .read_info()
        .unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(rgba.len(), alone.len());
        wallpaper_tests::is_seen(&rgba, &alone, size, name);
    }
    let current = &state.domains.ui.state.channels.personal;
    assert!(current.forecast_error.is_none());
    let draft = current.draft.as_ref().unwrap();
    assert!(current.preview.as_ref().unwrap().can_save(draft, 0));
    assert!(current.writes.is_empty() && current.playback_pending.is_none());
    let limits = current.limits.clone().unwrap();
    // Check the editor when reordering becomes relevant and on a narrow page.
    let current = &mut state.domains.ui.state.channels.personal;
    let draft = current.draft.as_mut().unwrap();
    let target = personal::model::SourceTarget::Series(ferrex_model::SeriesID(
        Uuid::new_v4(),
    ));
    let second = draft
        .add_source(target, "The Thursday Club".into())
        .unwrap();
    let source = draft.sources[0].id;
    let preview = current.preview.as_mut().unwrap();
    preview.generation = draft.generation;
    for turn in preview.forecast.turns.iter_mut().skip(1).step_by(2) {
        turn.source_id = second;
        turn.source_title.clone_from(&draft.sources[1].title);
        turn.progress = draft.sources[1].progress;
    }
    state = stage(state, &[], &shot("10-order"), Size::new(960., 680.));
    let _ = collection_save_tests::click_control(
        &state,
        Size::new(960., 680.),
        personal::action_id(&personal::Message::MoveSource(source, true)),
    );
    render_collection_review(limits, &evidence, size);
}

fn render_collection_review(
    limits: personal::model::Limits,
    evidence: &Path,
    size: Size,
) {
    use ferrex_core::api::types::semantic_discovery::{
        DISCOVERY_SELECTION_RATIONALE_VERSION, DiscoveryRationaleBasis,
        DiscoverySelectionRationale,
    };
    use ferrex_player_ui::domains::ui::{
        channels::{self, ChannelsMessage},
        exploration::{presentation::why, view::why as panel},
        search_sessions,
        shell_ui::{Destination, UiShellMessage, update_shell_ui},
        types::ViewState,
        windows::WindowKind,
    };

    // Replay an existing discovery fixture in the new source's
    // session. Keep the same account, media and content authority throughout.
    let mut state = super::search_workspace_tests::reviewed_fixture();
    let mut results = std::mem::take(&mut state.domains.search.state);
    let mut review = std::mem::take(&mut state.domains.ui.state.exploration);
    let current = review.current.as_mut().unwrap();
    let requested = current.rule.target_count;
    review.journal.as_mut().unwrap().requested_count = requested.to_string();
    // Use a rationale bound to this exact proposal and media item.
    let proposal = current.record.proposal.as_mut().unwrap();
    let pick = &mut proposal.choices[0];
    let media = pick.media_id;
    const REASON: &str = "A field expedition into a changing landscape gives this double feature a more unsettling opening.";
    pick.selection_rationale = Some(DiscoverySelectionRationale {
        version: DISCOVERY_SELECTION_RATIONALE_VERSION,
        text: REASON.into(),
        basis: vec![DiscoveryRationaleBasis::Catalog],
        caveat: None,
        evidence_handles: Vec::new(),
    });
    results.results =
        ferrex_player_ui::domains::search::SearchService::discovery_results(
            proposal,
        );
    results.discovery = Some(proposal.clone());
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Channels),
    ));
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    drop(channels::update(
        &mut state,
        ChannelsMessage::PersonalDirectory,
    ));
    let current = &mut state.domains.ui.state.channels.personal;
    current.reads.leave_scene();
    current.capability_checked = true;
    current.builder_available = true;
    current.collection_lineups = true;
    current.limits = Some(limits);
    let _ = personal::update(current, personal::Message::Builder(Action::Open));
    let _ = personal::update(
        current,
        personal::Message::Builder(Action::Input(
            "Three sci-fi movies, then stop.".into(),
        )),
    );
    let _ = step(
        &mut state,
        Action::Submit,
        ChannelSuggestion::Lineup {
            title: "Friday night at the movies".into(),
            max_entries: 3,
            collection: SourceIdea::BuildCollection {
                title: "Science fiction".into(),
                prompt: results.query.clone(),
                target_count: Some(3),
            },
        },
    );
    let previous = state.domains.ui.state.search_sessions.active;
    drop(channels::update(
        &mut state,
        ChannelsMessage::Personal(personal::Message::Builder(
            Action::BuildCollection,
        )),
    ));
    let session = state.domains.ui.state.search_sessions.active;
    assert_ne!(previous, session);
    assert_eq!(state.domains.search.state.query, results.query);
    state = collection_save_tests::stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("11-collection-idea.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.search_sessions.active, session);
    results.generation = state.domains.search.state.generation;
    results.presentation = state.domains.search.state.presentation;
    state.domains.search.state = results;
    state.domains.ui.state.exploration = review;
    drop(search_sessions::result_route(&mut state, true));
    state = collection_save_tests::stage(
        state,
        &[Step::Frames(6)],
        &evidence.join("08-collection.png"),
        size,
    );
    let target = why::target(&state, media).unwrap();
    let show = collection_save_tests::click_control(
        &state,
        size,
        panel::trigger_id(&target),
    );
    state = collection_save_tests::stage(
        state,
        &[Step::Input(&show), Step::Frames(4)],
        &evidence.join("08a-why.png"),
        size,
    );
    let reason =
        why::evidence(&state).expect("explanation for the channel pick");
    assert_eq!(reason.target, &target);
    assert_eq!(reason.rationale.unwrap().text, REASON);
    let close = collection_save_tests::click_control(
        &state,
        size,
        panel::close_id(&target),
    );
    let review = collection_save_tests::click_control(
        &state,
        size,
        "exploration:review-save",
    );
    state = collection_save_tests::stage(
        state,
        &[
            Step::Input(&close),
            Step::Frames(3),
            Step::Input(&review),
            Step::Frames(6),
        ],
        &evidence.join("09-collection-save.png"),
        size,
    );
    let ui = &state.domains.ui.state;
    assert_eq!(ui.search_sessions.active, session);
    assert!(why::evidence(&state).is_none());
    let save = ui
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .save
        .as_ref()
        .unwrap();
    assert_eq!(save.title, "Science fiction");
    assert_eq!(save.reviewed.len(), 2);
    assert!(!save.automatic);
    assert!(ui.exploration.receipt.is_none());
    let _ = collection_save_tests::click_control(
        &state,
        size,
        "exploration-create",
    );
}
