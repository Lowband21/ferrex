use super::*;
use crate::infra::services::api::ApiService;
use ferrex_core::{
    api::types::lab::HardFilters, domain::users::rbac::UserPermissions,
};
use ferrex_model::MovieID;
use ferrex_player_api::testing::TestApiService;
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use futures::StreamExt;
use std::{path::Path, sync::Arc};

async fn fixture(path: &Path) -> (State, Arc<TestApiService>) {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api.clone();
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: user.id,
        ..Default::default()
    });
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    let now = chrono::Utc::now();
    let snapshot = ferrex_core::domain::content_access::ContentAccessSnapshot {
        account_id: state
            .domains
            .auth
            .state
            .user_permissions
            .as_ref()
            .unwrap()
            .user_id,
        server_id: Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(24),
    };
    api.set_content_access_snapshot(Some(snapshot.clone()));
    api.set_discovery_pipeline_capabilities(model_recovery::capabilities());
    state.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(snapshot),
    );
    crate::connection::testing::bind(&mut state);
    let (scope, grant) = authority(&state).unwrap();
    let task =
        restore_from_store(&mut state, scope, grant, Store::at(path.into()));
    drain(&mut state, task).await;
    assert!(!state.domains.ui.state.exploration.blocked);

    (state, api)
}

async fn outputs(task: Task<DomainMessage>) -> Vec<DomainMessage> {
    let mut output = vec![];
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                output.push(message);
            }
        }
    }
    output
}
async fn drain(state: &mut State, task: Task<DomainMessage>) {
    let mut tasks = vec![task];
    let mut count = 0;
    while let Some(task) = tasks.pop() {
        count += 1;
        assert!(
            count < 40,
            "fixture must not enter an unbounded polling loop"
        );
        for message in outputs(task).await {
            tasks.push(crate::update::update(state, message));
        }
    }
}
async fn act(state: &mut State, message: Message) {
    let task = update_task(state, message);
    drain(state, task).await;
}

#[tokio::test]
async fn completion_native_discover_and_cancel_shortcuts_use_the_current_journal_command()
 {
    use crate::domains::search::{
        SearchMessage, update::update as search_update,
    };
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("native-shortcut.json")).await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.query = "Current native shortcut intent".into();
    drop(search_update(&mut state, SearchMessage::Discover));
    assert!(state.domains.ui.state.exploration.pending().is_none());
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    drop(search_update(&mut state, SearchMessage::Discover));
    let pending = state.domains.ui.state.exploration.pending().unwrap();
    let Command::Discover(request) = &pending.command else {
        panic!()
    };
    assert_eq!(request.prompt, "Current native shortcut intent");
    let id = request.request_id;
    assert!(!pending.cancel_requested);
    drop(search_update(&mut state, SearchMessage::CancelDiscovery));
    let pending = state.domains.ui.state.exploration.pending().unwrap();
    assert_eq!(pending.command.id(), id);
    assert!(pending.cancel_requested);
    assert!(
        api.discovery_requests().is_empty(),
        "shortcut admission does not execute dropped task effects"
    );
}
#[tokio::test]
async fn completion_native_child_keyboard_edits_canonical_fields_closes_before_child_and_refuses_retired_visits()
 {
    use crate::domains::ui::{
        shell_ui::{remote_scope, search_keyboard as keyboard},
        views::tenfoot,
    };
    use keyboard::{Field, Message as K};
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("native-editor.json")).await;
    // This test seeds a completed run without navigating through Collections.
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    let _ = start(&mut state, &api).await;
    let query = state.domains.search.state.query.clone();
    let requests = api.discovery_requests().len();
    let mut opener = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1920.0, 1080.0),
        remote_scope::search(&state, tenfoot::search::view(&state)),
    );
    opener.click("Refine picks").unwrap();
    for message in opener.into_messages().collect::<Vec<_>>() {
        drop(crate::update::update(&mut state, message));
    }
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .remote
            .values()
            .any(|point| point.focus
                == Some(iced::widget::Id::from(
                    "exploration:refine-remaining"
                ))),
        "native pointer entry must remember the clicked Refine control before opening its child"
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .is_some()
    );
    crate::common::input_focus::synchronize(&mut state);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1920.0, 1080.0),
        remote_scope::search(&state, tenfoot::search::view(&state)),
    );
    ui.tap_key(iced::keyboard::key::Named::Enter);
    for message in ui.into_messages().collect::<Vec<_>>() {
        // Forward returns the session-bound keyboard action as a task.
        let task = crate::update::update(&mut state, message);
        drain(&mut state, task).await;
    }
    let binding = keyboard::token(&state)
        .expect("the actual child input opens its keyboard");
    assert_eq!(binding.field, Field::Instruction);
    let previous = keyboard::value(&state, Field::Instruction)
        .unwrap()
        .to_owned();
    drop(keyboard::update(
        &mut state,
        K::Apply(
            binding.clone(),
            crate::common::editable_input::EditOutcome {
                previous,
                value: "A quieter direction".into(),
            },
        ),
    ));
    assert_eq!(
        keyboard::value(&state, Field::Instruction),
        Some("A quieter direction")
    );
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(
        keyboard::key_label(
            &state,
            crate::domains::search::keyboard::TenFootKeyboardKey::Search
        ),
        "Done"
    );
    drop(keyboard::update(
        &mut state,
        K::Key(
            binding.clone(),
            crate::domains::search::keyboard::TenFootKeyboardKey::Search,
        ),
    ));
    assert!(!state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .is_some()
    );
    assert!(state.domains.ui.state.exploration.pending().is_none());
    let fresh = keyboard::capture(&state, Field::Instruction).unwrap();
    drop(keyboard::update(&mut state, K::Open(fresh)));
    drop(keyboard::update(
        &mut state,
        K::Apply(
            binding,
            crate::common::editable_input::EditOutcome {
                previous: "A quieter direction".into(),
                value: "retired edit".into(),
            },
        ),
    ));
    assert_eq!(
        keyboard::value(&state, Field::Instruction),
        Some("A quieter direction")
    );
    drop(crate::domains::ui::shell_ui::update_shell_ui(
        &mut state,
        crate::domains::ui::shell_ui::UiShellMessage::NavigateBack,
    ));
    assert!(!state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .is_some()
    );
    drop(update_task(
        &mut state,
        Message::Target(DiscoveryRefinementTarget::Quality {
            media_id: ids()[0],
            quality: "Initial quality".into(),
        }),
    ));
    let binding = keyboard::capture(&state, Field::Quality).unwrap();
    drop(keyboard::update(&mut state, K::Open(binding)));
    let binding = keyboard::token(&state).unwrap();
    drop(keyboard::update(
        &mut state,
        K::Apply(
            binding,
            crate::common::editable_input::EditOutcome {
                previous: "Initial quality".into(),
                value: "Character warmth".into(),
            },
        ),
    ));
    assert!(
        matches!(&state.domains.ui.state.exploration.journal.as_ref().unwrap().draft.as_ref().unwrap().target, DiscoveryRefinementTarget::Quality { media_id, quality } if *media_id == ids()[0] && quality == "Character warmth")
    );
    drop(keyboard::close(&mut state));
    drop(keyboard::back_child(&mut state));
    crate::common::input_focus::synchronize(&mut state);
    let mut restored = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1920.0, 1080.0),
        remote_scope::search(&state, tenfoot::search::view(&state)),
    );
    restored.tap_key(iced::keyboard::key::Named::Enter);
    let messages = restored.into_messages().collect::<Vec<_>>();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            DomainMessage::Ui(UiMessage::SearchSession(crate::domains::ui::search_sessions::Message::Forward { id, message }))
                if *id == state.domains.ui.state.search_sessions.active
                    && matches!(message.as_ref(), DomainMessage::Ui(UiMessage::Exploration(Message::Refine(None))))
        )),
        "closing the child restores its actual pointer opener; actual messages: {messages:?}"
    );
    for message in messages {
        drop(crate::update::update(&mut state, message));
    }
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .is_some(),
        "the real current-session Forward must reopen the canonical Refine child"
    );
    drop(update_task(&mut state, Message::CloseRefine));
    let retained_query = state.domains.search.state.query.clone();
    let retained_keeps = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .keeps
        .clone();
    let retained_evidence = state.domains.search.state.explanation_id.clone();
    let retained_scroll = state.domains.search.state.window_scroll_offset;
    let retained_cards = state.domains.search.state.card_scroll_offsets.clone();
    let mut review = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1440.0, 900.0),
        remote_scope::search(&state, tenfoot::search::view(&state)),
    );
    review.click("Review & save").unwrap();
    for message in review.into_messages().collect::<Vec<_>>() {
        drop(crate::update::update(&mut state, message));
    }
    for bounds in [
        iced::Size::new(1440.0, 900.0),
        iced::Size::new(480.0, 270.0),
    ] {
        let mut review = iced_test::Simulator::with_size(
            iced::Settings::default(),
            bounds,
            remote_scope::search(&state, tenfoot::search::view(&state)),
        );
        let editor = review
            .find(iced_test::selector::id(keyboard::Field::SaveTitle.id()))
            .unwrap();
        assert!(
            editor.visible_bounds().is_some(),
            "the actual Review action must expose its canonical Save form at {bounds:?}"
        );
    }
    crate::common::input_focus::synchronize(&mut state);
    let binding = keyboard::capture(&state, Field::SaveTitle).unwrap();
    drop(keyboard::update(&mut state, K::Open(binding)));
    let binding = keyboard::token(&state).unwrap();
    let previous = keyboard::value(&state, Field::SaveTitle)
        .unwrap()
        .to_owned();
    drop(keyboard::update(
        &mut state,
        K::Apply(
            binding.clone(),
            crate::common::editable_input::EditOutcome {
                previous,
                value: "Tonight's collection".into(),
            },
        ),
    ));
    drop(keyboard::update(
        &mut state,
        K::Key(
            binding,
            crate::domains::search::keyboard::TenFootKeyboardKey::Done,
        ),
    ));
    assert_eq!(
        keyboard::value(&state, Field::SaveTitle),
        Some("Tonight's collection")
    );
    assert!(state.domains.ui.state.exploration.pending().is_none());
    let mut cancel = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(480.0, 270.0),
        remote_scope::search(&state, tenfoot::search::view(&state)),
    );
    let region = cancel
        .find(iced_test::selector::id("exploration-inspector-scroll"))
        .unwrap();
    cancel.point_at(
        region
            .visible_bounds()
            .expect("current editor owns a visible scroll region")
            .center(),
    );
    cancel.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Lines { x: 0.0, y: -100.0 },
    })]);
    cancel
        .click("Cancel")
        .expect("native Cancel is reachable inside the bounded Save editor");
    for message in cancel.into_messages().collect::<Vec<_>>() {
        drop(crate::update::update(&mut state, message));
    }
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .is_none()
    );
    assert_eq!(state.domains.search.state.query, retained_query);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .keeps,
        retained_keeps
    );
    assert_eq!(state.domains.search.state.explanation_id, retained_evidence);
    assert_eq!(
        state.domains.search.state.window_scroll_offset,
        retained_scroll
    );
    assert_eq!(
        state.domains.search.state.card_scroll_offsets,
        retained_cards
    );
    assert_eq!(api.discovery_requests().len(), requests);
    assert!(api.live_create_requests().is_empty());
}

fn ids() -> Vec<MediaID> {
    (1..=4)
        .map(|i| MediaID::Movie(MovieID(Uuid::from_u128(i))))
        .collect()
}
fn operation(
    state: &State,
    request: DiscoveryRequest,
    members: &[MediaID],
) -> DiscoveryOperation {
    let (_, grant) = authority(state).unwrap();
    let filters = HardFilters {
        genres_all: vec!["Science Fiction".into(), "Mystery".into()],
        max_year: Some(1999),
        ..Default::default()
    };
    let rule = DiscoveryRule {
        original_filters: None,
        pipeline: request.pipeline.clone(),
        version: 1,
        prompt: request.prompt.clone(),
        library_ids: request.library_ids.clone(),
        filters: filters.clone(),
        reference_media_ids: vec![],
        target_count: request.target_count,
        use_watch_history: false,
        language: None,
        steering: vec![],
    };
    let plan = DiscoveryQueryPlan {
        version: 4,
        logic: None,
        explicit_filters: request.filters.clone(),
        hard_filters: filters.clone(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
            research_recipe: Some(DiscoveryResearchRecipe {
                kind: Some(DiscoveryResearchKind::Interpretive),
                version: 2,
                question: "Does exact-work evidence support the criterion?"
                    .into(),
                required_evidence: vec!["Relevant work evidence".into()],
                scope: "this exact work".into(),
                shared_targets: vec![],
                requires_external_evidence: false,
                obvious_gap_fields: vec![],
            }),
            id: "substance".into(),
            question:
                "Does the work have substantial reflective dramatic content?"
                    .into(),
            scope: "the individual work".into(),
            positive_criteria: vec![
                "Substantial reflective dramatic content".into(),
            ],
            ..Default::default()
        }],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    };
    let evaluation = DiscoveryEvaluationSnapshot {
        version: 2,
        revision: "complete-ui-fixture".into(),
        query_plan_revision:
            ferrex_core::application::lab_selection::canonical_hash(&plan)
                .unwrap(),
        evaluated_count: 10,
        classified_count: 10,
        inspected_count: members.len(),
        complete: true,
        partial_reason: None,
    };
    let proposal = DiscoveryProposal {
        query_plan: Some(plan),
        evaluation: Some(evaluation),
        id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        owner_id: grant.owner_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        request: request.clone(),
        candidates: vec![],
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            scanned_works: 24,
            eligible_works: 12,
            candidate_works: 10,
            complete: true,
        },
        choices: members
            .iter()
            .enumerate()
            .map(|(i, id)| DiscoveryChoice {
                selection_rationale: None,
                uncertain: None,
                media_id: *id,
                title: format!("Catalog title {i}"),
                evidence_reference: format!("m{i}"),
                facts: vec![],
                interpretation: String::new(),
                card: None,
            })
            .collect(),
        notices: vec![],
        model: NEMOTRON_MODEL.into(),
        selection_contract_version: Some(5),
        eligibility: Some(DiscoveryEligibility {
            version: 1,
            filters,
            recognized_clauses: vec![],
        }),
    };
    DiscoveryOperation {
        plan_edit: None,
        progress: None,
        request_id: request.request_id,
        authority: grant,
        record: DiscoveryRunRecord {
            proposal_id: proposal.id,
            run_id: proposal.run_id,
            status: ProposalStatus::Succeeded,
            proposal: Some(proposal),
            error: None,
            failure: None,
        },
        proposal_revision: Some(Uuid::new_v4().to_string()),
        rule,
        refinement: None,
        comparison: None,
    }
}
async fn start(state: &mut State, api: &TestApiService) -> DiscoveryOperation {
    state.domains.search.state.query =
        "science-fiction mysteries through 1999".into();
    let task = update_task(state, Message::Start);
    run_seeded_query(state, api, task).await
}

async fn run_seeded_query(
    state: &mut State,
    api: &TestApiService,
    task: Task<DomainMessage>,
) -> DiscoveryOperation {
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
    let result = operation(state, request, &ids()[..3]);
    api.set_reviewed_operation(result.clone());
    let mut empty = considered_page(&result, 0, 0, None);
    empty.total = 0;
    api.set_discovery_considered_page(
        result.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        empty,
    );
    drain(state, task).await;
    assert!(state.domains.ui.state.exploration.current.is_some());
    result
}
async fn restart(state: &mut State, path: &Path) {
    clear(state);
    state.domains.search.state = Default::default();
    let (scope, grant) = authority(state).unwrap();
    let task = restore_from_store(state, scope, grant, Store::at(path.into()));
    drain(state, task).await;
}

#[tokio::test]
async fn collection_builder_icons_keep_keyboard_focus_and_respect_locked_picks()
{
    use crate::testing::stage::Stage;
    use ferrex_player_kit::focus;
    use iced::keyboard::{Modifiers, key::Named};

    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("builder-tools.json")).await;
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    start(&mut state, &api).await;
    let first = ids()[0];
    let mut stage = Stage::new(460., 110.);
    fn controls(state: &State) -> iced::Element<'_, DomainMessage> {
        view::card_actions(state, ids()[0], 1.0)
    }
    let enter = |stage: &mut Stage, state: &State| {
        stage.key(controls(state), Named::Enter, Modifiers::empty())
    };
    stage.operate(
        controls(&state),
        focus::on::<()>(format!("exploration-keep:{first}")),
    );
    let kept = enter(&mut stage, &state);
    assert!(
        matches!(kept.as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::Keep(id)))] if *id == first)
    );
    act(&mut state, Message::Keep(first)).await;
    let unlocked = enter(&mut stage, &state);
    assert!(
        matches!(unlocked.as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::Keep(id)))] if *id == first)
    );
    stage.operate(controls(&state), focus::next::<()>());
    let refine = enter(&mut stage, &state);
    assert!(
        matches!(refine.as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::Refine(Some(id))))] if *id == first)
    );
    // Tab skips the disabled remove control and cycles back to the lock.
    stage.operate(controls(&state), focus::next::<()>());
    assert!(
        matches!(enter(&mut stage, &state).as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::Keep(id)))] if *id == first)
    );
    act(&mut state, Message::Keep(first)).await;
    stage.operate(
        controls(&state),
        focus::on::<()>(format!("exploration:exclude:{first}")),
    );
    let remove = enter(&mut stage, &state);
    assert!(
        matches!(remove.as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::Exclude(id)))] if *id == first)
    );
    act(&mut state, Message::ReviewSave).await;
    stage.operate(
        controls(&state),
        focus::on::<()>(format!("exploration:save-member:{first}")),
    );
    let toggle = enter(&mut stage, &state);
    assert!(
        matches!(toggle.as_slice(), [DomainMessage::Ui(UiMessage::Exploration(Message::SaveMember(id)))] if *id == first)
    );
}

#[tokio::test]
async fn channel_builder_reviews_picks_and_returns_after_verified_private_creation()
 {
    for visit in [
        SaveVisit::Embedded,
        SaveVisit::Detached,
        SaveVisit::OtherSearch,
        SaveVisit::Cleared,
    ] {
        collection_for_channel(visit).await;
    }
}

enum SaveVisit {
    Embedded,
    Detached,
    OtherSearch,
    Cleared,
}

async fn load_channel_source(
    state: &mut State,
    api: &TestApiService,
    path: &Path,
) -> DiscoveryOperation {
    // Complete the initial load with an isolated journal and the same
    // generation. The normal Loaded handler must start exactly one request.
    let (scope, grant) = authority(state).unwrap();
    let load = restore_from_store(state, scope, grant, Store::at(path.into()));
    let mut messages = outputs(load).await;
    assert_eq!(messages.len(), 1);
    let task = crate::update::update(state, messages.pop().unwrap());
    let calls = api.discovery_requests().len();
    let proposal = run_seeded_query(state, api, task).await;
    assert_eq!(api.discovery_requests().len(), calls + 1);
    assert_eq!(proposal.rule.target_count, 6);
    proposal
}

async fn collection_for_channel(visit: SaveVisit) {
    use crate::domains::ui::{
        channels::{self, ChannelsMessage, authoring::personal, personal_root},
        search_sessions,
        shell_ui::navigation,
        types::ViewState,
        windows::WindowKind,
    };
    use ferrex_presentation::navigation::NavDestination;

    let detached = matches!(visit, SaveVisit::Detached);
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("review.json")).await;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    drop(navigation::bind(&mut state));
    state.domains.ui.state.view = ViewState::Channels;
    drop(navigation::select_destination(
        &mut state,
        NavDestination::Channels,
        None,
    ));
    drop(personal_root::synchronize(&mut state));
    personal::builder::seed_collection_step(
        &mut state.domains.ui.state.channels.personal,
    );
    let parent = state.domains.ui.state.navigation.view().top.id;
    let other = state.domains.ui.state.search_sessions.active;
    // Replace the initial load with a temporary store before polling it.
    drop(channels::update(
        &mut state,
        ChannelsMessage::Personal(personal::Message::Builder(
            personal::builder::Action::BuildCollection,
        )),
    ));
    drop(personal_root::synchronize(&mut state));
    let ui = &state.domains.ui.state;
    assert!(!ui.channels.personal.visible);
    assert_ne!(ui.search_sessions.active, other);
    assert!(matches!(ui.view, ViewState::Search(route)
        if route.session() == Some(ui.search_sessions.active)));
    assert_eq!(ui.navigation.view().below.as_ref().unwrap().id, parent);
    assert_eq!(state.domains.search.state.query, "Quiet detective dramas");
    assert!(personal_root::returning_channel(&state).is_some());
    assert!(ui.exploration.start_after_load.is_some());
    assert!(api.live_create_requests().is_empty());
    if matches!(visit, SaveVisit::Embedded) {
        let mut stage = crate::testing::stage::Stage::new(960., 680.);
        // The new journal still has its defaults until the load finishes.
        let options = iced::widget::Id::new("discovery-pipeline-controls");
        assert!(
            stage
                .find(search_sessions::view::view(&state), options)
                .is_none()
        );
    }

    let proposal =
        load_channel_source(&mut state, &api, &dir.path().join("source.json"))
            .await;
    assert_eq!(proposal.rule.prompt, "Quiet detective dramas");
    if matches!(visit, SaveVisit::Embedded) {
        use iced::widget::Id;
        let mut stage = crate::testing::stage::Stage::new(960., 680.);
        let header = crate::domains::ui::views::header::view_header(&state);
        assert!(stage.find(header, Id::new("global-Back")).is_none());
        let page = search_sessions::view::view(&state);
        assert!(stage.find(page, Id::new("search-close-action")).is_some());
    }
    if matches!(visit, SaveVisit::Cleared) {
        let session = state.domains.ui.state.search_sessions.active;
        drop(search_sessions::update(
            &mut state,
            search_sessions::Message::Removed(Ok(vec![other])),
        ));
        assert!(personal_root::returning_channel(&state).is_some());
        drop(search_sessions::update(
            &mut state,
            search_sessions::Message::Removed(Ok(vec![session])),
        ));
        assert!(personal_root::returning_channel(&state).is_none());
        drop(navigation::return_to(&mut state, parent).unwrap());
        drop(search_sessions::reconcile(&mut state));
        drop(personal_root::synchronize(&mut state));
        let builder = &state.domains.ui.state.channels.personal.builder;
        assert!(builder.handoff().is_none());
        assert_eq!(builder.collection_prompt(), Some("Quiet detective dramas"));
        assert!(api.live_create_requests().is_empty());
        return;
    }
    if detached {
        // Editing an already generated idea changes the session identity.
        // An older draft must no longer be able to supply this source.
        let old = state.domains.ui.state.search_sessions.active;
        let query = "Detective dramas in the countryside";
        crate::domains::ui::search_sessions::before_query_edit(
            &mut state, query,
        );
        let ui = &state.domains.ui.state;
        assert_ne!(ui.search_sessions.active, old);
        assert!(
            ui.channels
                .personal
                .builder
                .collection_context(old)
                .is_none()
        );
        assert!(
            ui.channels
                .personal
                .builder
                .collection_context(ui.search_sessions.active)
                .is_some()
        );
        state.domains.search.state.query = query.into();
        drop(update(&mut state, Message::Start));
        let revised = load_channel_source(
            &mut state,
            &api,
            &dir.path().join("edited.json"),
        )
        .await;
        assert_eq!(revised.rule.prompt, query);
    }
    act(&mut state, Message::ReviewSave).await;
    let review = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .save
        .as_ref()
        .unwrap();
    assert_eq!(review.title, "Crime");
    act(
        &mut state,
        Message::SaveTitle("My reviewed mysteries".into()),
    )
    .await;
    act(&mut state, Message::SaveMember(ids()[1])).await;
    if detached {
        drop(crate::domains::ui::search_surface::pop_out(&mut state));
        assert!(state.search_window_id.is_some());
    }
    assert!(api.live_create_requests().is_empty());
    let selected_session = state.domains.ui.state.search_sessions.active;
    let task = update(&mut state, Message::Create).task;
    let collection_id = if matches!(visit, SaveVisit::OtherSearch) {
        // A late receipt must not close the search the viewer opened next.
        // The channel still picks up the confirmed source when they go back.
        drop(search_sessions::fresh(
            &mut state,
            Some("Another idea".into()),
        ));
        let foreground = state.domains.ui.state.search_sessions.active;
        assert_ne!(foreground, selected_session);
        assert!(personal_root::returning_channel(&state).is_none());
        drain(&mut state, task).await;
        let ui = &state.domains.ui.state;
        assert!(matches!(ui.view, ViewState::Search(route)
            if route.session() == Some(foreground)));
        assert_eq!(ui.search_sessions.active, foreground);
        assert!(ui.channels.personal.draft.is_none());
        assert!(ui.exploration.receipt.is_none());
        let handoff = ui.channels.personal.builder.handoff().unwrap();
        assert_eq!(handoff.session, selected_session);
        let id = handoff.saved.as_ref().unwrap().0;
        drop(navigation::return_to(&mut state, parent).unwrap());
        drop(search_sessions::reconcile(&mut state));
        drop(personal_root::synchronize(&mut state));
        id
    } else {
        drain(&mut state, task).await;
        state
            .domains
            .ui
            .state
            .exploration
            .receipt
            .as_ref()
            .unwrap()
            .collection_id
    };
    let submitted = api.live_create_requests();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].reviewed_media_ids, [ids()[0], ids()[2]]);
    assert!(!submitted[0].automatic);
    let ui = &state.domains.ui.state;
    assert_eq!(ui.navigation.view().top.id, parent);
    assert!(state.search_window_id.is_none());
    assert!(matches!(ui.view, ViewState::Channels));
    let draft = ui
        .channels
        .personal
        .draft
        .as_ref()
        .expect("return to channel editor");
    assert_eq!(draft.sources[0].title, "My reviewed mysteries");
    assert_eq!(
        draft.sources[0].target,
        personal::model::SourceTarget::Collection(collection_id)
    );
    assert_eq!(
        ui.channels.personal.presentation.route,
        personal::model::Route::Sources(draft.id)
    );
    assert!(
        ui.channels.personal.writes.is_empty()
            && ui.channels.personal.playback_pending.is_none()
    );
}

#[tokio::test]
async fn empty_draft_cannot_open_save_until_a_pick_is_restored() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("picks.json")).await;
    start(&mut state, &api).await;
    let ids = ids();
    for id in &ids[..3] {
        act(&mut state, Message::Exclude(*id)).await;
    }
    act(&mut state, Message::ReviewSave).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .is_none()
    );
    act(&mut state, Message::Exclude(ids[1])).await;
    act(&mut state, Message::ReviewSave).await;
    act(&mut state, Message::SaveTitle("One to watch".into())).await;
    act(&mut state, Message::SavePin(ids[1])).await;
    // A delayed second activation must not replace the review under the editor.
    act(&mut state, Message::ReviewSave).await;
    act(&mut state, Message::Refine(None)).await;
    let save = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .save
        .as_ref()
        .unwrap();
    assert_eq!(save.reviewed, [ids[1]]);
    assert_eq!(save.pinned, [ids[1]]);
    assert_eq!(save.title, "One to watch");
    assert!(api.live_create_requests().is_empty());
}

#[tokio::test]
async fn review_refine_apply_and_lost_save_ack_preserve_exact_rule_and_decisions()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journey.json");
    let (mut state, api) = fixture(&path).await;
    let first = start(&mut state, &api).await;
    let ids = ids();
    act(&mut state, Message::Keep(ids[0])).await;
    act(&mut state, Message::Exclude(ids[1])).await;
    state.domains.search.state.selected_index = Some(1);
    state.domains.search.state.window_scroll_offset = 80.0;
    state.domains.search.state.tab_scroll_offsets = [80.0, 15.0];
    let task = remember_view(&mut state);
    drain(&mut state, task).await;
    act(&mut state, Message::Refine(Some(ids[0]))).await;
    act(
        &mut state,
        Message::Instruction("More like this title".into()),
    )
    .await;
    restart(&mut state, &path).await;
    assert_eq!(state.domains.search.state.selected_index, Some(1));
    assert_eq!(state.domains.search.state.window_scroll_offset, 80.0);
    assert_eq!(state.domains.search.state.tab_scroll_offsets, [80.0, 15.0]);
    let journal = state.domains.ui.state.exploration.journal.as_ref().unwrap();
    assert_eq!(journal.keeps, [ids[0]]);
    assert_eq!(journal.excluded, [ids[1]]);
    assert_eq!(
        journal.draft.as_ref().unwrap().instruction,
        "More like this title"
    );
    assert_eq!(
        api.discovery_requests().len(),
        1,
        "restoration must only read"
    );
    let task = update_task(&mut state, Message::SubmitRefinement);
    let Command::Refine(request) = state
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
    assert_eq!(request.keep_media_ids, [ids[0]]);
    assert_eq!(request.exclude_media_ids, [ids[1]]);
    let mut refined_request =
        first.record.proposal.as_ref().unwrap().request.clone();
    refined_request.request_id = request.request_id;
    let mut refined =
        operation(&state, refined_request, &[ids[0], ids[2], ids[3]]);
    refined.rule.filters.exclude_media_ids = vec![ids[1]];
    refined.rule.steering = vec![request.steering.clone()];
    refined.refinement = Some(request.clone());
    let executable_prompt = serde_json::json!({
        "original_intent": refined.rule.prompt,
        "semantic_steering": refined.rule.steering,
    })
    .to_string();
    refined.record.proposal.as_mut().unwrap().request.prompt =
        executable_prompt.clone();
    api.set_reviewed_operation(refined.clone());
    drain(&mut state, task).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .current
            .as_ref()
            .unwrap()
            .request_id,
        first.request_id
    );
    assert!(state.domains.ui.state.exploration.preview.is_some());
    assert_eq!(state.domains.search.state.query, refined.rule.prompt);
    assert_eq!(
        state
            .domains
            .search
            .state
            .discovery
            .as_ref()
            .unwrap()
            .request
            .prompt,
        executable_prompt
    );
    act(&mut state, Message::Cancel).await;
    assert!(state.domains.ui.state.exploration.preview.is_none());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .keeps,
        [ids[0]]
    );
    // Re-present the same verified preview to test explicit Apply independently
    // of another inference. Cancel did not mutate its immutable server result.
    state.domains.ui.state.exploration.preview = Some(refined.clone());
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .preview_request = Some(refined.request_id);
    act(&mut state, Message::Apply).await;
    assert_eq!(state.domains.search.state.query, refined.rule.prompt);
    assert_eq!(
        state
            .domains
            .search
            .state
            .discovery
            .as_ref()
            .unwrap()
            .request
            .prompt,
        executable_prompt
    );
    restart(&mut state, &path).await;
    assert_eq!(state.domains.search.state.query, refined.rule.prompt);
    assert_eq!(
        state
            .domains
            .search
            .state
            .discovery
            .as_ref()
            .unwrap()
            .request
            .prompt,
        executable_prompt
    );
    act(&mut state, Message::ReviewSave).await;
    act(&mut state, Message::SaveTitle("Evening mysteries".into())).await;
    act(&mut state, Message::SaveMember(ids[3])).await;
    act(&mut state, Message::SavePin(ids[2])).await;
    api.lose_next_live_create_response();
    act(&mut state, Message::Create).await;
    assert!(state.domains.ui.state.exploration.pending().is_some());
    let submitted = api.live_create_requests();
    assert_eq!(submitted.len(), 1);
    let saved = &submitted[0];
    assert_eq!(saved.reviewed_media_ids, [ids[0], ids[2]]);
    assert_eq!(
        saved.pinned_media_ids,
        [ids[2]],
        "a Keep must not become a Pin"
    );
    assert_eq!(saved.excluded_media_ids, [ids[1]]);
    assert_eq!(
        serde_json::to_value(&saved.rule).unwrap(),
        serde_json::to_value(&refined.rule).unwrap()
    );
    assert!(!saved.automatic);
    restart(&mut state, &path).await;
    assert_eq!(
        api.live_create_requests().len(),
        1,
        "lost ack recovery must not submit again"
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .receipt
            .as_ref()
            .unwrap()
            .request_id,
        saved.request_id
    );
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert_eq!(api.discovery_requests().len(), 1);
    assert_eq!(api.refinement_requests().len(), 1);
    assert!(
        !std::fs::read_to_string(path)
            .unwrap()
            .contains("\"choices\""),
        "journal must not cache content cards"
    );
}

#[tokio::test]
async fn uncertain_discover_is_read_only_on_restart_and_explicit_retry_reuses_payload()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pending.json");
    let (mut state, api) = fixture(&path).await;
    state.domains.search.state.query = "a deliberate discovery".into();
    act(&mut state, Message::Start).await; // Script has no acknowledgement.
    let original = api.discovery_requests()[0].clone();
    restart(&mut state, &path).await;
    assert_eq!(api.discovery_requests().len(), 1);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .pending()
            .unwrap()
            .command
            .id(),
        original.request_id
    );
    api.set_reviewed_operation(operation(
        &state,
        original.clone(),
        &ids()[..2],
    ));
    act(&mut state, Message::Retry).await;
    let calls = api.discovery_requests();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        serde_json::to_value(&calls[0]).unwrap(),
        serde_json::to_value(&calls[1]).unwrap()
    );
    assert!(state.domains.ui.state.exploration.pending().is_none());
}

#[tokio::test]
async fn selected_refinement_rejects_changed_outside_order_and_excluded_choices()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("selection.json")).await;
    let parent = start(&mut state, &api).await;
    let ids = ids();
    let request = DiscoveryRefinementRequest {
        continue_evaluation: false,
        reviewed_media_ids: None,
        request_id: Uuid::new_v4(),
        base_proposal_id: parent.record.proposal_id,
        base_revision: parent.proposal_revision.clone().unwrap(),
        scope: DiscoveryRefinementScope::Selection {
            media_ids: vec![ids[0]],
        },
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Title { media_id: ids[0] },
            instruction: "Try another".into(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![ids[0]],
    };
    let source = parent.record.proposal.as_ref().unwrap().request.clone();
    let valid = operation(&state, source.clone(), &[ids[3], ids[1], ids[2]]);
    assert!(validate_retention(Some(&parent), &valid, &request).is_ok());
    for choices in [
        vec![ids[3], ids[2], ids[1]],
        vec![ids[3], ids[1]],
        vec![ids[0], ids[1], ids[2]],
    ] {
        let changed = operation(&state, source.clone(), &choices);
        assert!(validate_retention(Some(&parent), &changed, &request).is_err());
    }
}

#[tokio::test]
async fn cancel_before_dispatch_and_revoked_restore_never_publish_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cancel.json");
    let (mut state, api) = fixture(&path).await;
    state.domains.search.state.query = "cancel before dispatch".into();
    let first = update_task(&mut state, Message::Start);
    let cancel = update_task(&mut state, Message::Cancel);
    drain(&mut state, Task::batch([first, cancel])).await;
    assert!(api.discovery_requests().is_empty());
    assert!(state.domains.ui.state.exploration.pending().is_none());
    start(&mut state, &api).await;
    let mut revoked = state.content_access.clone().unwrap();
    ferrex_player_api::testing::stubs::api::edit_receipt(&mut revoked, |a| {
        a.policy_revision += 1
    });
    api.set_content_access_snapshot(Some(revoked.snapshot().clone()));
    restart(&mut state, &path).await;
    assert!(state.domains.ui.state.exploration.blocked);
    assert!(state.domains.ui.state.exploration.current.is_none());
    assert!(state.domains.search.state.results.is_empty());
    assert_eq!(api.discovery_requests().len(), 1);
}

#[path = "tests/luna_comparison.rs"]
mod luna_comparison;

#[tokio::test]
async fn late_scoped_completion_and_preview_that_drops_keep_cannot_replace_results()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("late.json");
    let (mut state, api) = fixture(&path).await;
    let first = start(&mut state, &api).await;
    act(&mut state, Message::Keep(ids()[0])).await;
    let request = first.record.proposal.as_ref().unwrap().request.clone();
    let replacement = operation(&state, request, &ids()[1..]);
    state.domains.ui.state.exploration.preview = Some(replacement);
    act(&mut state, Message::Apply).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .current
            .as_ref()
            .unwrap()
            .request_id,
        first.request_id
    );
    assert!(state.domains.ui.state.exploration.preview.is_some());
    assert!(state.domains.ui.state.exploration.error.is_some());
    clear(&mut state);
    state.domains.search.state = Default::default();
    let (scope, grant) = authority(&state).unwrap();
    let task = restore_from_store(&mut state, scope, grant, Store::at(path));
    let late = outputs(task).await;
    // A new corpus under the same session (D6): earlier results are fenced.
    let mut changed = state.content_access.as_deref().cloned().unwrap();
    changed.corpus_revision += 1;
    drop(crate::connection::testing::reverify(
        &mut state,
        Ok(changed),
    ));
    for message in late {
        let task = crate::update::update(&mut state, message);
        drain(&mut state, task).await;
    }
    assert!(state.domains.ui.state.exploration.current.is_none());
    assert!(state.domains.search.state.results.is_empty());
}

fn considered_page(
    op: &DiscoveryOperation,
    first: usize,
    count: usize,
    next: Option<String>,
) -> DiscoveryConsideredPage {
    DiscoveryConsideredPage {
        version: 1,
        proposal_id: op.record.proposal_id,
        proposal_revision: op.proposal_revision.clone().unwrap(),
        evidence_revision: op
            .record
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.evaluation.as_ref())
            .map(|snapshot| snapshot.revision.clone())
            .unwrap_or_else(|| "evaluation-fixture-v1".into()),
        total: 300,
        next_cursor: next,
        items: (first..first + count)
            .map(|i| DiscoveryConsideredCandidate {
                matched_filter_facts: Vec::new(),
                deterministic_match: false,
                media_id: MediaID::Movie(MovieID(Uuid::from_u128(
                    1000 + i as u128,
                ))),
                title: format!("Evaluated catalog film {i}"),
                year: Some(1984),
                card: None,
                evidence_hash: format!("identity-bound-evidence-{i}"),
                judgment: None,
                estimated_match_probability: None,
                classified: true,
                inspected: false,
                selected: false,
                uncertain: true,
                rank: i,
            })
            .collect(),
    }
}

#[tokio::test]
async fn considered_paging_bulk_additions_exact_save_and_restore_use_no_inference()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("considered.json");
    let (mut state, api) = fixture(&path).await;
    let mut op = start(&mut state, &api).await;
    let snapshot = DiscoveryEvaluationSnapshot {
        version: 2,
        revision: "evaluation-fixture-v1".into(),
        query_plan_revision:
            ferrex_core::application::lab_selection::canonical_hash(
                op.record
                    .proposal
                    .as_ref()
                    .unwrap()
                    .query_plan
                    .as_ref()
                    .unwrap(),
            )
            .unwrap(),
        evaluated_count: 300,
        classified_count: 300,
        inspected_count: 3,
        complete: true,
        partial_reason: None,
    };
    op.record.proposal.as_mut().unwrap().evaluation = Some(snapshot);
    op.record.proposal.as_mut().unwrap().request.pipeline = Default::default();
    op.rule.pipeline = Default::default();
    state.domains.ui.state.exploration.current = Some(op.clone());
    api.set_reviewed_operation(op.clone());
    let mut all = vec![];
    for page_index in 0..8 {
        let first = page_index * 40;
        let count = (300 - first).min(40);
        let cursor = (page_index > 0).then(|| format!("page-{page_index}"));
        let next =
            (first + count < 300).then(|| format!("page-{}", page_index + 1));
        let page = considered_page(&op, first, count, next);
        api.set_discovery_considered_page(
            op.record.proposal_id,
            cursor.clone(),
            DiscoveryConsideredSort::Relevance,
            page,
        );
        act(&mut state, Message::BrowseConsidered(cursor)).await;
        let page = state
            .domains
            .ui
            .state
            .exploration
            .considered
            .as_ref()
            .unwrap();
        all.extend(page.items.iter().map(|item| item.media_id));
        if page_index == 0 {
            act(&mut state, Message::AddConsideredPage).await;
        }
        if page_index == 7 {
            act(&mut state, Message::AddConsidered(all[299])).await;
        }
    }
    assert_eq!(all.len(), 300);
    assert_eq!(
        all.iter().collect::<std::collections::HashSet<_>>().len(),
        300
    );
    assert_eq!(api.discovery_requests().len(), 1);
    assert!(api.refinement_requests().is_empty());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .len(),
        41
    );
    assert!(
        state.domains.ui.state.exploration.considered_cards.len() <= 81,
        "page cache stays bounded except explicit additions"
    );
    let title_page = considered_page(&op, 260, 40, None);
    api.set_discovery_considered_page(
        op.record.proposal_id,
        None,
        DiscoveryConsideredSort::Title,
        title_page,
    );
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Title),
    )
    .await;
    assert_eq!(
        api.discovery_requests().len(),
        1,
        "sorting must only read stored results"
    );
    let added = all[299];
    act(&mut state, Message::Keep(added)).await;
    act(&mut state, Message::AddConsidered(added)).await;
    assert!(!state.domains.ui.state.exploration.is_kept(added));
    assert!(!current_ids(&state.domains.ui.state.exploration).contains(&added));
    act(&mut state, Message::AddConsidered(added)).await;
    act(&mut state, Message::Refine(Some(added))).await;
    act(&mut state, Message::SelectionScope(true)).await;
    act(&mut state, Message::Select(added)).await;
    act(&mut state, Message::AddConsidered(added)).await;
    let draft = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap();
    assert!(matches!(draft.target, DiscoveryRefinementTarget::Results));
    assert!(
        matches!(&draft.scope, DiscoveryRefinementScope::Selection { media_ids } if media_ids.is_empty())
    );
    act(&mut state, Message::AddConsidered(added)).await;
    act(&mut state, Message::CloseRefine).await;
    act(&mut state, Message::Exclude(added)).await;
    assert!(state.domains.ui.state.exploration.is_excluded(added));
    act(&mut state, Message::Refine(None)).await;
    act(&mut state, Message::SelectionScope(true)).await;
    act(&mut state, Message::Select(added)).await;
    let draft = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .draft
        .as_ref()
        .unwrap();
    assert!(
        matches!(&draft.scope, DiscoveryRefinementScope::Selection { media_ids } if media_ids == &[added]),
        "an excluded addition remains selectable for replacement"
    );
    act(&mut state, Message::CloseRefine).await;
    act(&mut state, Message::Exclude(added)).await;
    act(&mut state, Message::ReviewSave).await;
    act(&mut state, Message::Automatic(true)).await;
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .automatic
    );
    let order = current_ids(&state.domains.ui.state.exploration);
    let second = order[1];
    act(&mut state, Message::SavePin(second)).await;
    act(&mut state, Message::Exclude(second)).await;
    let save = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .save
        .as_ref()
        .unwrap();
    assert!(!save.reviewed.contains(&second));
    assert!(!save.pinned.contains(&second));
    act(&mut state, Message::Exclude(second)).await;
    act(&mut state, Message::SaveMember(second)).await;
    act(&mut state, Message::SaveMember(second)).await;
    act(&mut state, Message::SaveMember(second)).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .reviewed,
        order,
        "checkbox changes retain the displayed review order"
    );
    act(&mut state, Message::Create).await;
    let requests = api.live_create_requests();
    assert_eq!(requests[0].reviewed_media_ids, order);
    assert_eq!(requests[0].reviewed_media_ids.len(), 44);
    assert_eq!(
        requests[0].evidence_revision.as_deref(),
        Some("evaluation-fixture-v1")
    );
    assert!(
        requests[0].pinned_media_ids.is_empty(),
        "manual additions never become pins"
    );
    restart(&mut state, &path).await;
    assert!(!state.domains.ui.state.exploration.blocked);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .receipt
            .as_ref()
            .unwrap()
            .members,
        order
    );
    assert_eq!(
        api.live_create_requests().len(),
        1,
        "reopening performs readback only"
    );
    assert_eq!(api.discovery_requests().len(), 1);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .considered_cards
            .get(&all[0])
            .unwrap()
            .title,
        "Evaluated catalog film 0",
        "cross-page additions hydrate before review after restart"
    );
}

#[tokio::test]
async fn mismatched_considered_revision_and_late_pages_cannot_supply_save_members()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("stale-considered.json")).await;
    let mut op = start(&mut state, &api).await;
    op.record.proposal.as_mut().unwrap().evaluation =
        Some(DiscoveryEvaluationSnapshot {
            version: 2,
            revision: "evaluation-fixture-v1".into(),
            query_plan_revision:
                ferrex_core::application::lab_selection::canonical_hash(
                    op.record
                        .proposal
                        .as_ref()
                        .unwrap()
                        .query_plan
                        .as_ref()
                        .unwrap(),
                )
                .unwrap(),
            evaluated_count: 300,
            classified_count: 300,
            inspected_count: 3,
            complete: true,
            partial_reason: None,
        });
    api.set_reviewed_operation(op.clone());
    state.domains.ui.state.exploration.current = Some(op.clone());
    let mut page = considered_page(&op, 0, 40, None);
    page.evidence_revision = "superseded".into();
    let id = page.items[0].media_id;
    api.set_discovery_considered_page(
        op.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page.clone(),
    );
    // Clear the accepted baseline page through the real reload action before
    // proving a mismatched response cannot supply a fresh page or Save member.
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    )
    .await;
    assert!(state.domains.ui.state.exploration.considered.is_none());
    act(&mut state, Message::AddConsidered(id)).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .is_empty()
    );
    let epoch = state.domains.ui.state.exploration.epoch;
    act(
        &mut state,
        Message::ConsideredLoaded {
            epoch,
            request_id: Uuid::new_v4(),
            result: Ok(page),
        },
    )
    .await;
    assert!(state.domains.ui.state.exploration.considered.is_none());
    assert_eq!(api.discovery_requests().len(), 1);
}

mod inline_considered;
#[path = "tests/presentation_state.rs"]
mod presentation_state;
mod progress_state;
#[path = "tests/why_view.rs"]
mod why_view;

mod mandatory_pipeline;
#[path = "tests/model_recovery.rs"]
mod model_recovery;
#[path = "tests/page.rs"]
mod page;
#[path = "tests/terminal_failure.rs"]
mod terminal_failure;

#[tokio::test]
async fn input_drafts_survive_invalid_intermediate_values_and_journal_restore()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input-drafts.json");
    let (mut state, api) = fixture(&path).await;
    for raw in ["12x", "123456", ""] {
        act(&mut state, Message::RequestedCount(raw.into())).await;
        restart(&mut state, &path).await;
        assert_eq!(
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .requested_count,
            raw
        );
        state.domains.search.state.query = "a useful request".into();
        act(&mut state, Message::Start).await;
        assert!(api.discovery_requests().is_empty());
    }
    act(&mut state, Message::RequestedCount("12".into())).await;
    start(&mut state, &api).await;
    act(&mut state, Message::Refine(None)).await;
    let instruction = "é".repeat(300);
    act(&mut state, Message::Instruction(instruction.clone())).await;
    restart(&mut state, &path).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .instruction,
        instruction
    );
    act(&mut state, Message::SubmitRefinement).await;
    assert!(api.refinement_requests().is_empty());
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .error
            .as_ref()
            .unwrap()
            .contains("512")
    );
    act(&mut state, Message::CloseRefine).await;
    act(&mut state, Message::ReviewSave).await;
    let title = "x".repeat(513);
    act(&mut state, Message::SaveTitle(title.clone())).await;
    restart(&mut state, &path).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .title,
        title
    );
    act(&mut state, Message::Create).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .error
            .as_ref()
            .unwrap()
            .contains("512")
    );
}

#[cfg(feature = "discovery-diagnostics")]
mod diagnostic_controller;

#[tokio::test]
async fn history_repair_projects_saved_results_with_nonempty_query_without_resubmitting()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let (mut state, api) = fixture(&path).await;
    let first = start(&mut state, &api).await;
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::Exclude(ids()[1])).await;
    state.domains.search.state.window_scroll_offset = 80.0;
    let task = remember_view(&mut state);
    drain(&mut state, task).await;
    let journal = state.domains.ui.state.exploration.journal.clone().unwrap();
    let query = state.domains.search.state.query.clone();
    clear(&mut state);
    state.domains.search.state = Default::default();
    state.domains.search.state.query = query.clone();
    let (scope, _) = authority(&state).unwrap();
    let task = prepare_history(&mut state, scope, journal, Store::at(path));
    drain(&mut state, task).await;
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(state.domains.search.state.results.len(), 2);
    assert_eq!(
        state.domains.search.state.discovery_id,
        Some(first.record.proposal_id)
    );
    assert_eq!(state.domains.search.state.window_scroll_offset, 80.0);
    let journal = state.domains.ui.state.exploration.journal.as_ref().unwrap();
    assert_eq!(journal.keeps, [ids()[0]]);
    assert_eq!(journal.excluded, [ids()[1]]);
    assert_eq!(
        api.discovery_requests().len(),
        1,
        "history restoration only reads"
    );
    assert!(!state.domains.ui.state.exploration.restoring_history);
}

#[tokio::test]
async fn history_repair_unavailable_preserves_journal_and_retry_restores_results()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unavailable-history.json");
    let (mut state, api) = fixture(&path).await;
    start(&mut state, &api).await;
    let journal = state.domains.ui.state.exploration.journal.clone().unwrap();
    let original = std::fs::read(&path).unwrap();
    clear(&mut state);
    state.domains.search.state = Default::default();
    state.domains.search.state.query =
        "science-fiction mysteries through 1999".into();
    api.set_discovery_read_error(Some(503));
    let (scope, _) = authority(&state).unwrap();
    let task =
        prepare_history(&mut state, scope, journal, Store::at(path.clone()));
    drain(&mut state, task).await;
    let e = &state.domains.ui.state.exploration;
    assert!(e.blocked);
    assert!(e.error.as_ref().unwrap().contains("restore"));
    assert!(e.restoring_history, "retry must retain the history origin");
    assert!(state.domains.search.state.discovery.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    api.set_discovery_read_error(None);
    act(&mut state, Message::RetryRestore).await;
    assert!(!state.domains.ui.state.exploration.blocked);
    assert_eq!(state.domains.search.state.results.len(), 3);
    assert_eq!(api.discovery_requests().len(), 1, "retry only reads");
}

#[tokio::test]
async fn history_repair_legacy_selection_does_not_use_or_overwrite_account_recovery()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selected.json");
    let (mut state, api) = fixture(&path).await;
    let first = start(&mut state, &api).await;
    let selected = state.domains.ui.state.exploration.journal.clone().unwrap();
    let (_, grant) = authority(&state).unwrap();
    let account = Store::for_account(&state.server_url, &grant).unwrap();
    let mut unrelated = Journal::new(state.server_url.clone(), grant);
    unrelated.current_request = Some(Uuid::new_v4());
    account.write(account.ticket(), unrelated).await.unwrap();
    let account_path =
        account.history_record().await.unwrap().unwrap().namespace;
    let account_bytes = std::fs::read(&account_path).unwrap();
    state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    state.domains.ui.state.search_sessions.legacy = true;
    state.domains.search.state.results.clear();
    state.domains.search.state.discovery = None;
    let task = restore_history(&mut state, selected);
    drain(&mut state, task).await;
    assert_eq!(
        state.domains.search.state.discovery_id,
        Some(first.record.proposal_id)
    );
    assert_eq!(state.domains.search.state.results.len(), 3);
    assert_eq!(std::fs::read(&account_path).unwrap(), account_bytes);
    assert_eq!(api.discovery_requests().len(), 1);
    let session_path = state
        .domains
        .ui
        .state
        .exploration
        .store
        .as_ref()
        .unwrap()
        .history_record()
        .await
        .unwrap()
        .unwrap()
        .namespace;
    assert_ne!(session_path, account_path);
    std::fs::remove_file(account_path).unwrap();
    std::fs::remove_file(session_path).unwrap();
}

#[tokio::test]
async fn history_repair_retired_completed_results_stay_preserved_and_explicitly_unavailable()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retired.json");
    let (mut state, api) = fixture(&path).await;
    let first = start(&mut state, &api).await;
    let journal = state.domains.ui.state.exploration.journal.clone().unwrap();
    let original = std::fs::read(&path).unwrap();
    clear(&mut state);
    state.domains.search.state = Default::default();
    state.domains.search.state.query = "saved Discovery".into();
    api.set_discovery_request_read_error(first.request_id, 410);
    let (scope, _) = authority(&state).unwrap();
    let task =
        prepare_history(&mut state, scope, journal, Store::at(path.clone()));
    drain(&mut state, task).await;
    let e = &state.domains.ui.state.exploration;
    assert!(e.blocked);
    assert!(e.error.as_ref().unwrap().contains("format"));
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert!(state.domains.search.state.discovery.is_none());
    assert_eq!(api.discovery_requests().len(), 1);
}

#[tokio::test]
async fn history_repair_conflicting_recovery_cannot_substitute_the_selected_request()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conflicting.json");
    let (mut state, api) = fixture(&path).await;
    start(&mut state, &api).await;
    let mut selected =
        state.domains.ui.state.exploration.journal.clone().unwrap();
    selected.current_request = Some(Uuid::new_v4());
    let original = std::fs::read(&path).unwrap();
    clear(&mut state);
    state.domains.search.state = Default::default();
    state.domains.search.state.query = "selected Discovery".into();
    let (scope, _) = authority(&state).unwrap();
    let task =
        prepare_history(&mut state, scope, selected, Store::at(path.clone()));
    drain(&mut state, task).await;
    let e = &state.domains.ui.state.exploration;
    assert!(e.blocked);
    assert!(e.error.as_ref().unwrap().contains("differs"));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(state.domains.search.state.discovery.is_none());
    assert_eq!(api.discovery_requests().len(), 1);
    act(&mut state, Message::RetryRestore).await;
    assert!(state.domains.ui.state.exploration.blocked);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .error
            .as_ref()
            .unwrap()
            .contains("differs")
    );
    assert!(state.domains.search.state.discovery.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), original);
}
