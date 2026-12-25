use super::*;
use crate::domains::ui::exploration::presentation::{
    self,
    activity::ActivityFact,
    why::{self, WhyAction as W, WhySurface as S},
};
use ferrex_core::api::types::intelligence::{
    IntelligenceRunEvent, IntelligenceRunEventKind as K, IntelligenceRunStatus,
};
use ferrex_player_api::discovery_events::{DiscoveryEventReplay, ReplayEnd};

fn event(run: Uuid, sequence: i32, kind: K) -> IntelligenceRunEvent {
    IntelligenceRunEvent {
        event_id: Uuid::new_v4(),
        run_id: run,
        sequence,
        event_kind: kind,
        status: None,
        tool_call_id: None,
        artifact_id: None,
        message: None,
        payload: serde_json::json!({"stage":"unsupported-stage","percent":99}),
        error: None,
        created_at_epoch_seconds: None,
    }
}
fn replay(
    run: Uuid,
    events: Vec<IntelligenceRunEvent>,
) -> DiscoveryEventReplay {
    DiscoveryEventReplay {
        run_id: run,
        last_sequence: events.last().map(|e| e.sequence),
        events,
        end: ReplayEnd::StreamClosed,
    }
}
fn present(
    state: &mut State,
    message: presentation::Message,
) -> Task<DomainMessage> {
    update(state, Message::Presentation(message)).task
}

#[tokio::test]
async fn couch_interpretation_disclosures_preserve_criteria_and_journal_and_refuse_retired_bindings()
 {
    use presentation::interpretation::{self as disclosure, Detail};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("couch-interpretation.json");
    let (mut state, api) = fixture(&path).await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    start(&mut state, &api).await;
    act(&mut state, Message::Keep(ids()[0])).await;
    let reason = "Fixture evaluation allowance reached; exact diagnostics remain inspectable.";
    let conflict =
        "Fixture conflict remains visible until the criteria are edited.";
    let proposal = state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_mut()
        .unwrap()
        .record
        .proposal
        .as_mut()
        .unwrap();
    let evaluation = proposal.evaluation.as_mut().unwrap();
    evaluation.complete = false;
    evaluation.partial_reason = Some(reason.into());
    let plan = proposal.query_plan.as_mut().unwrap();
    plan.conflicts.push(conflict.into());
    let question = plan.semantic_criteria[0].question.clone();
    let constraints = ferrex_player_search::types::describe_discovery_filters(
        &plan.hard_filters,
    )
    .join(" · ");
    show_results(&mut state, true);
    let binding = disclosure::binding(&state).unwrap();
    let original_current = state.domains.ui.state.exploration.current.clone();
    let original_journal = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    let journal_bytes = std::fs::read(&path).unwrap();
    let original_results =
        serde_json::to_value(&state.domains.search.state.discovery).unwrap();
    let query = state.domains.search.state.query.clone();
    let requests = api.discovery_requests().len();

    let mut component = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1440.0, 900.0),
        view::interpretation(&state, 1.5).unwrap(),
    );
    component.find("Partial results").unwrap();
    component.find(constraints.as_str()).unwrap();
    component.find(conflict).unwrap();
    assert!(component.find(question.as_str()).is_err());
    assert!(component.find(reason).is_err());
    component.click("Selection criteria").unwrap();
    for message in component.into_messages() {
        assert!(
            outputs(crate::update::update(&mut state, message))
                .await
                .is_empty()
        );
    }

    let mut component = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1440.0, 900.0),
        view::interpretation(&state, 1.5).unwrap(),
    );
    component.find(question.as_str()).unwrap();
    component.find(conflict).unwrap();
    assert!(component.find(reason).is_err());
    component.click("Evaluation details").unwrap();
    for message in component.into_messages() {
        assert!(
            outputs(crate::update::update(&mut state, message))
                .await
                .is_empty()
        );
    }

    let mut component = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1440.0, 900.0),
        view::interpretation(&state, 1.5).unwrap(),
    );
    component.find(reason).unwrap();
    component.find(question.as_str()).unwrap();
    component.click("Hide criteria").unwrap();
    for message in component.into_messages() {
        assert!(
            outputs(crate::update::update(&mut state, message))
                .await
                .is_empty()
        );
    }
    let details = &state
        .domains
        .ui
        .state
        .exploration
        .presentation
        .interpretation;
    assert!(!details.is_open(&binding, Detail::Criteria));
    assert!(details.is_open(&binding, Detail::Evaluation));

    let mut obsolete = Vec::new();
    let mut old = binding.clone();
    old.run.session.session_id = Uuid::new_v4();
    obsolete.push(old);
    let mut old = binding.clone();
    old.run.session.authority.policy_revision += 1;
    obsolete.push(old);
    let mut old = binding.clone();
    old.run.request_id = Uuid::new_v4();
    obsolete.push(old);
    let mut old = binding.clone();
    old.proposal_revision = "retired-proposal".into();
    obsolete.push(old);
    let mut old = binding.clone();
    old.evidence_revision = Some("retired-evidence".into());
    obsolete.push(old);
    for old in obsolete {
        assert!(
            outputs(present(
                &mut state,
                presentation::Message::Interpretation {
                    binding: old,
                    detail: Detail::Criteria,
                    open: true,
                }
            ))
            .await
            .is_empty()
        );
        assert!(
            !state
                .domains
                .ui
                .state
                .exploration
                .presentation
                .interpretation
                .is_open(&binding, Detail::Criteria)
        );
    }

    state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_mut()
        .unwrap()
        .proposal_revision = Some("replacement-proposal".into());
    let replacement = disclosure::binding(&state).unwrap();
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .interpretation
            .is_open(&replacement, Detail::Evaluation)
    );
    drop(present(
        &mut state,
        presentation::Message::Interpretation {
            binding: binding.clone(),
            detail: Detail::Criteria,
            open: true,
        },
    ));
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .interpretation
            .is_open(&replacement, Detail::Criteria)
    );
    state.domains.ui.state.exploration.current = original_current.clone();
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    drop(present(
        &mut state,
        presentation::Message::Interpretation {
            binding: binding.clone(),
            detail: Detail::Criteria,
            open: true,
        },
    ));
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .interpretation
            .is_open(&binding, Detail::Criteria)
    );

    assert_eq!(
        serde_json::to_value(&state.domains.ui.state.exploration.current)
            .unwrap(),
        serde_json::to_value(original_current).unwrap()
    );
    assert_eq!(
        serde_json::to_value(
            state.domains.ui.state.exploration.journal.as_ref().unwrap()
        )
        .unwrap(),
        original_journal
    );
    assert_eq!(std::fs::read(&path).unwrap(), journal_bytes);
    assert_eq!(
        serde_json::to_value(&state.domains.search.state.discovery).unwrap(),
        original_results
    );
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(api.discovery_requests().len(), requests);
    assert!(state.domains.ui.state.exploration.pending().is_none());
}

#[tokio::test]
async fn discovery_presentation_activity_rejects_wrong_run_cursor_session_and_authority_without_completing()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _) = fixture(&dir.path().join("activity.json")).await;
    state.domains.search.state.query = "Fixture discovery".into();
    drop(update_task(&mut state, Message::Start));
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
    let mut op = operation(&state, request, &ids()[..2]);
    op.record.status = ProposalStatus::Running;
    let epoch = state.domains.ui.state.exploration.epoch;
    drop(finish(
        &mut state,
        epoch,
        op.request_id,
        Ok(Outcome::Operation(op.clone())),
    ));
    let binding = state
        .domains
        .ui
        .state
        .exploration
        .presentation
        .activity
        .binding
        .clone()
        .unwrap();
    let journal = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    let deliver = |state: &mut State, binding, after, result| {
        drop(present(
            state,
            presentation::Message::ActivityLoaded {
                binding,
                after,
                result,
            },
        ));
    };
    deliver(
        &mut state,
        binding.clone(),
        None,
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 4, K::ToolCallStarted)],
        )),
    );
    let a = &state.domains.ui.state.exploration.presentation.activity;
    assert_eq!(a.last_sequence, Some(4));
    assert_eq!(a.fact, Some(ActivityFact::ToolStarted));
    assert!(a.readback_required);
    assert_eq!(a.confirmed_status, Some(ProposalStatus::Running));

    // A mixed valid/invalid batch is refused atomically, never partially installed.
    deliver(
        &mut state,
        binding.clone(),
        Some(4),
        Ok(replay(
            binding.run_id,
            vec![
                event(binding.run_id, 5, K::Started),
                event(binding.run_id, 5, K::Completed),
            ],
        )),
    );
    deliver(
        &mut state,
        binding.clone(),
        None,
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 6, K::Completed)],
        )),
    );
    deliver(
        &mut state,
        binding.clone(),
        Some(4),
        Ok(replay(
            binding.run_id,
            vec![event(Uuid::new_v4(), 7, K::Completed)],
        )),
    );
    let mut wrong = binding.clone();
    wrong.proposal_id = Uuid::new_v4();
    deliver(
        &mut state,
        wrong,
        Some(4),
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 8, K::Completed)],
        )),
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .activity
            .last_sequence,
        Some(4)
    );
    deliver(
        &mut state,
        binding.clone(),
        Some(4),
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 9, K::Heartbeat)],
        )),
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .activity
            .fact,
        None,
        "unknown payload is not a stage or percentage"
    );
    deliver(
        &mut state,
        binding.clone(),
        Some(9),
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 10, K::Completed)],
        )),
    );
    let a = &state.domains.ui.state.exploration.presentation.activity;
    assert_eq!(
        a.fact,
        Some(ActivityFact::TerminalObserved(
            IntelligenceRunStatus::Succeeded
        ))
    );
    assert_eq!(a.confirmed_status, Some(ProposalStatus::Running));
    assert!(a.readback_required);
    assert!(state.domains.ui.state.exploration.pending().is_some());
    assert!(state.domains.ui.state.exploration.current.is_none());
    assert_eq!(
        serde_json::to_value(
            state.domains.ui.state.exploration.journal.as_ref().unwrap()
        )
        .unwrap(),
        journal
    );

    let active = state.domains.ui.state.search_sessions.active;
    state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    deliver(
        &mut state,
        binding.clone(),
        Some(10),
        Ok(replay(
            binding.run_id,
            vec![event(binding.run_id, 11, K::Failed)],
        )),
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .activity(&state)
            .is_none()
    );
    state.domains.ui.state.search_sessions.active = active;
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    deliver(&mut state, binding.clone(), Some(10), Err(()));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .activity
            .last_sequence,
        Some(10)
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .activity(&state)
            .is_none()
    );
}

#[tokio::test]
async fn discovery_presentation_why_pointer_crossing_pin_focus_return_and_replacement_are_ephemeral()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("why.json");
    let (mut state, api) = fixture(&path).await;
    start(&mut state, &api).await;
    let journal = std::fs::read(&path).unwrap();
    let target = why::target(&state, ids()[0]).unwrap();
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Pointer {
                surface: S::Trigger,
                inside: true,
            },
        },
    ));
    let dismiss = present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Pointer {
                surface: S::Trigger,
                inside: false,
            },
        },
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Pointer {
                surface: S::Popover,
                inside: true,
            },
        },
    ));
    for message in outputs(dismiss).await {
        drop(crate::update::update(&mut state, message));
    }
    assert!(
        why::evidence(&state).is_some(),
        "crossing into the popover invalidates the delayed leave"
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::TogglePinned,
        },
    ));
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Pointer {
                surface: S::Popover,
                inside: false,
            },
        },
    ));
    let other = why::target(&state, ids()[1]).unwrap();
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: other,
            action: W::Pointer {
                surface: S::Trigger,
                inside: true,
            },
        },
    ));
    assert_eq!(
        why::evidence(&state).unwrap().target,
        &target,
        "pinned explanation keeps its exact title"
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Close,
        },
    ));
    assert!(why::evidence(&state).is_none());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .why
            .take_focus_return(),
        Some(target.clone())
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Focus {
                surface: S::Trigger,
                inside: true,
            },
        },
    ));
    assert!(
        why::evidence(&state).is_none(),
        "returning focus cannot reopen a dismissed preview"
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Focus {
                surface: S::Trigger,
                inside: false,
            },
        },
    ));
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Focus {
                surface: S::Trigger,
                inside: true,
            },
        },
    ));
    assert!(why::evidence(&state).is_some());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        journal,
        "presentation does not rewrite the journal"
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::Close,
        },
    ));
    state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_mut()
        .unwrap()
        .proposal_revision = Some("replacement".into());
    show_results(&mut state, true);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .why
            .take_focus_return()
            .is_none(),
        "replaced results cannot focus an old opening control"
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .why
            .target()
            .is_none()
    );
    drop(present(
        &mut state,
        presentation::Message::Why {
            target,
            action: W::TogglePinned,
        },
    ));
    assert!(
        why::evidence(&state).is_none(),
        "stale control cannot repin evidence"
    );
}

#[tokio::test]
async fn discovery_presentation_why_only_projects_matching_rationale_and_optional_judgment()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("evidence.json")).await;
    let mut op = start(&mut state, &api).await;
    let rationale = DiscoverySelectionRationale {
        version: 1,
        text: "Fixture reason for this exact title".into(),
        caveat: Some("Fixture caveat".into()),
        basis: vec![DiscoveryRationaleBasis::Catalog],
        evidence_handles: vec![],
    };
    op.record.proposal.as_mut().unwrap().choices[0].selection_rationale =
        Some(rationale.clone());
    state.domains.ui.state.exploration.current = Some(op.clone());
    show_results(&mut state, true);
    let mut page = considered_page(&op, 0, 1, None);
    let c = &mut page.items[0];
    c.media_id = ids()[0];
    c.estimated_match_probability = Some(0.72);
    c.judgment = Some(DiscoveryClassifierJudgment {
        version: 1,
        media_id: c.media_id,
        model_snapshot: "fixture".into(),
        rubric_revision: "fixture".into(),
        query_plan_version: 4,
        evidence_hash: c.evidence_hash.clone(),
        match_probability: Some(0.72),
        evidence_sufficient: None,
        raw: serde_json::json!({}),
        usage: serde_json::json!({}),
        calibrated: false,
    });
    let e = &mut state.domains.ui.state.exploration;
    e.considered_cards.insert(ids()[0], page.items[0].clone());
    e.considered = Some(page);
    let target = why::target(&state, ids()[0]).unwrap();
    drop(present(
        &mut state,
        presentation::Message::Why {
            target: target.clone(),
            action: W::TogglePinned,
        },
    ));
    let evidence = why::evidence(&state).unwrap();
    assert_eq!(evidence.rationale, Some(&rationale));
    assert_eq!(evidence.estimated_fit, Some(0.72));
    let inline_has = |state: &State, caption: &str| {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(620., 70.),
            crate::domains::ui::exploration::view::considered_confidence(
                state,
                ids()[0],
                1.0,
            ),
        );
        ui.find(caption).is_ok()
    };
    assert!(inline_has(&state, "Model estimate · 72% fit"));
    state
        .domains
        .ui
        .state
        .exploration
        .considered_cards
        .get_mut(&ids()[0])
        .unwrap()
        .estimated_match_probability = Some(0.91);
    assert!(inline_has(&state, "No fit estimate"));
    assert_eq!(why::evidence(&state).unwrap().estimated_fit, None);
    state
        .domains
        .ui
        .state
        .exploration
        .considered_cards
        .get_mut(&ids()[0])
        .unwrap()
        .estimated_match_probability = Some(0.72);
    state
        .domains
        .ui
        .state
        .exploration
        .considered_cards
        .get_mut(&ids()[0])
        .unwrap()
        .judgment
        .as_mut()
        .unwrap()
        .media_id = ids()[1];
    assert_eq!(why::evidence(&state).unwrap().estimated_fit, None);
    state
        .domains
        .ui
        .state
        .exploration
        .considered_cards
        .get_mut(&ids()[0])
        .unwrap()
        .judgment
        .as_mut()
        .unwrap()
        .media_id = ids()[0];
    state
        .domains
        .ui
        .state
        .exploration
        .considered_cards
        .get_mut(&ids()[0])
        .unwrap()
        .estimated_match_probability = Some(f64::NAN);
    assert_eq!(why::evidence(&state).unwrap().estimated_fit, None);
    state.domains.search.state.results[0]
        .discovery_selection_rationale
        .as_mut()
        .unwrap()
        .text = "Another proposal's reason".into();
    assert!(why::evidence(&state).unwrap().rationale.is_none());
    state
        .domains
        .ui
        .state
        .exploration
        .considered
        .as_mut()
        .unwrap()
        .evidence_revision = "other-evidence".into();
    assert_eq!(why::evidence(&state).unwrap().estimated_fit, None);
    state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_mut()
        .unwrap()
        .record
        .proposal
        .as_mut()
        .unwrap()
        .evaluation
        .as_mut()
        .unwrap()
        .revision = "replacement-evidence".into();
    show_results(&mut state, true);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .why
            .target()
            .is_none()
    );
    assert!(why::evidence(&state).is_none());
}

#[tokio::test]
async fn discovery_presentation_native_replay_closure_and_error_use_the_existing_operation_readback()
 {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    for (unavailable, returned_status) in [
        (false, ProposalStatus::Running),
        (true, ProposalStatus::Running),
        (false, ProposalStatus::Succeeded),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, _) =
            fixture(&dir.path().join("native-replay.json")).await;
        state.domains.search.state.query = "Disposable activity fixture".into();
        drop(update_task(&mut state, Message::Start));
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
        let mut op = operation(&state, request, &ids()[..2]);
        let mut running = op.clone();
        running.record.status = ProposalStatus::Running;
        op.record.status = returned_status;
        let grant = state.content_access.clone().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let wire = op.clone();
        let terminal = returned_status == ProposalStatus::Succeeded;
        let (published, publication) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut paths = Vec::new();
            // Receive both independent GETs. For the terminal case, leave
            // the event stream open until the UI publishes the picks.
            let mut operation = None;
            let mut deferred = None;
            for _ in 0..2 {
                let (mut socket, _) = loop {
                    match listener.accept() {
                        Ok(socket) => break socket,
                        Err(error)
                            if error.kind()
                                == std::io::ErrorKind::WouldBlock =>
                        {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "missing GET: {paths:?}"
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = vec![];
                let mut chunk = [0; 4096];
                while !request.windows(4).any(|b| b == b"\r\n\r\n") {
                    let count = socket.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8(request).unwrap();
                let mut first =
                    request.lines().next().unwrap().split_whitespace();
                assert_eq!(
                    first.next(),
                    Some("GET"),
                    "replay/readback cannot submit inference"
                );
                let path = first.next().unwrap().to_owned();
                let (status, content_type, body) = if path.contains("/events") {
                    assert!(path.contains(&wire.record.run_id.to_string()));
                    assert!(path.contains("after_sequence=7"));
                    assert!(path.contains("limit=64"));
                    if unavailable {
                        (
                            "503 Service Unavailable",
                            "application/json",
                            b"{}".to_vec(),
                        )
                    } else {
                        let event = event(wire.record.run_id, 8, K::Completed);
                        (
                            "200 OK",
                            "text/event-stream",
                            format!(
                                "event: completed\ndata: {}\n\n",
                                serde_json::to_string(&event).unwrap()
                            )
                            .into_bytes(),
                        )
                    }
                } else {
                    let data = if path.ends_with("/content-access") {
                        serde_json::to_value(grant.snapshot()).unwrap()
                    } else {
                        assert_eq!(
                            path,
                            format!(
                                "/api/v1/discovery/requests/{}",
                                wire.request_id
                            )
                        );
                        serde_json::to_value(&wire).unwrap()
                    };
                    (
                        "200 OK",
                        "application/json",
                        serde_json::to_vec(
                            &ferrex_core::api::types::ApiResponse::success(
                                data,
                            ),
                        )
                        .unwrap(),
                    )
                };
                let events = path.contains("/events");
                paths.push(path);
                if events && terminal {
                    deferred = Some(socket);
                    continue;
                }
                let mut response = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
                response.extend(body);
                if events {
                    socket.write_all(&response).unwrap();
                } else {
                    operation = Some((socket, response));
                }
            }
            let (mut socket, response) = operation.expect("operation read");
            socket.write_all(&response).unwrap();
            if terminal {
                assert!(deferred.is_some());
                publication
                    .recv_timeout(Duration::from_secs(5))
                    .expect("a stalled event stream blocked completion");
            }
            paths
        });
        let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "disposable-presentation-fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_mut()
            .unwrap()
            .server_url = url.clone();
        // This disposable fixture was initialized with a stub connection. Bind
        // its startup owner to the native connection before installing the run;
        // the root router correctly discards an old connection's journal.
        crate::domains::ui::views::library_surface::retained_mut(&mut state)
            .bootstrap = Default::default();
        state.server_url = url;
        state.api_service = Arc::new(ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(client));
        // Another server is a new session of the lifecycle, verified anew
        // on this connection (D6).
        crate::connection::testing::bind(&mut state);
        let epoch = state.domains.ui.state.exploration.epoch;
        // Install a verified running operation using the existing reducer; its
        // queued next poll is dropped so this test executes exactly one owner.
        drop(finish(
            &mut state,
            epoch,
            running.request_id,
            Ok(Outcome::Operation(running)),
        ));
        state
            .domains
            .ui
            .state
            .exploration
            .presentation
            .activity
            .last_sequence = Some(7);
        let messages = outputs(run_pending(&mut state, false, false)).await;
        assert_eq!(messages.len(), if terminal { 1 } else { 2 });
        let mut messages = messages.into_iter();
        if !terminal {
            drop(crate::update::update(&mut state, messages.next().unwrap()));
            let a = &state.domains.ui.state.exploration.presentation.activity;
            assert!(a.readback_required);
            assert_eq!(a.confirmed_status, Some(ProposalStatus::Running));
            assert_eq!(a.replay_unavailable, unavailable);
            assert!(state.domains.ui.state.exploration.pending().is_some());
            assert!(state.domains.ui.state.exploration.current.is_none());
        }
        drop(crate::update::update(&mut state, messages.next().unwrap()));
        let a = &state.domains.ui.state.exploration.presentation.activity;
        assert!(!a.readback_required);
        assert_eq!(a.confirmed_status, Some(returned_status));
        assert_eq!(
            state.domains.ui.state.exploration.current.is_some(),
            returned_status == ProposalStatus::Succeeded
        );
        if terminal {
            published.send(()).unwrap();
        }
        let paths = server.join().unwrap();
        assert!(paths.iter().any(|path| path.contains("/events")));
        assert!(
            paths
                .iter()
                .any(|path| path.contains("/discovery/requests/"))
        );
    }
}
