//! Full private-command/native-controller/production-HTTP boundary. The parent
//! subprocess supplies disposable XDG roots; no actual auth store is opened.
use super::*;
use ferrex_player_api::testing::stubs::api::access_receipt;
use ferrex_player_ui::domains::ui::search_sessions;
use iced::futures::StreamExt;
use std::{collections::HashMap, path::Path};

async fn drain(state: &mut State, task: iced::Task<DomainMessage>) {
    let mut tasks = vec![task];
    let mut count = 0;
    while let Some(task) = tasks.pop() {
        count += 1;
        assert!(count < 80, "unbounded native polling");
        if let Some(mut outputs) = iced_runtime::task::into_stream(task) {
            while let Some(action) = outputs.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    tasks.push(crate::update::update(state, message));
                }
            }
        }
    }
}
async fn run(
    state: &mut State,
    inbox: &Inbox,
    binding: &Binding,
    action: Action,
) -> Value {
    let mut command = super::command();
    command.expected_authority = Some(binding.clone());
    command.action = action;
    if let Action::DispatchPrepared {
        request_id,
        effective_request_sha256,
    } = &command.action
    {
        let p = state
            .domains
            .ui
            .state
            .exploration
            .pipeline_capabilities
            .as_ref()
            .unwrap();
        let pipeline = state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .pipeline
            .clone();
        inbox
            .write_new(
                "admissions",
                &format!("{}.json", command.command_id),
                &Admission {
                    version: 2,
                    command_id: command.command_id,
                    scenario: command.scenario.clone(),
                    stage: command.stage.clone(),
                    request_id: *request_id,
                    effective_request_sha256: effective_request_sha256.clone(),
                    expected_authority: binding.clone(),
                    pipeline,
                    capabilities_sha256: diagnostics::digest(&Some(p)),
                    expires_at: command.expires_at,
                },
            )
            .unwrap();
    }
    inbox
        .write_new("ready", &format!("{}.json", command.command_id), &command)
        .unwrap();
    let (command, _) = inbox.next().unwrap().unwrap();
    let api = state.api_service.clone();
    let scope = ContentTaskAuthority::capture(state).unwrap();
    let (mut tx, mut rx) = iced::futures::channel::mpsc::channel(1);
    let command_future = async {
        let result = process(
            &*api,
            inbox,
            &command,
            binding,
            None,
            || true,
            Some((&mut tx, &scope)),
        )
        .await;
        drop(tx);
        result
    };
    let native_future = async {
        while let Some(message) = rx.next().await {
            let task = crate::update::update(state, message);
            drain(state, task).await;
        }
    };
    let (result, ()) = tokio::join!(command_future, native_future);
    if matches!(command.action, Action::DispatchPrepared { .. }) {
        let controller = &state.domains.ui.state.exploration;
        assert_eq!(controller.error, None);
        assert!(!controller.busy && controller.pending().is_none());
    }
    result.unwrap()
}
fn pending_on_disk(root: &Path, request_id: Uuid) -> Option<Value> {
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if let Some(value) = pending_on_disk(&path, request_id) {
                return Some(value);
            }
        } else if path.extension().is_some_and(|s| s == "json") {
            if let Ok(value) =
                serde_json::from_slice::<Value>(&std::fs::read(path).ok()?)
            {
                let request = &value["pending"]["command"]["request"];
                if request["request_id"] == json!(request_id) {
                    return Some(request.clone());
                }
            }
        }
    }
    None
}
fn result(
    binding: &Binding,
    request: DiscoveryRequest,
    refinement: Option<DiscoveryRefinementRequest>,
) -> DiscoveryOperation {
    let plan = DiscoveryQueryPlan {
        version: 4,
        logic: None,
        explicit_filters: request.filters.clone(),
        hard_filters: request.filters.clone(),
        semantic_criteria: vec![],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    };
    let proposal = DiscoveryProposal {
        id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        owner_id: binding.authority.owner_id,
        server_id: binding.authority.server_id,
        policy_revision: binding.authority.policy_revision,
        corpus_revision: binding.authority.corpus_revision,
        request: request.clone(),
        candidates: vec![],
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            scanned_works: 40,
            eligible_works: 40,
            candidate_works: 32,
            complete: false,
        },
        choices: vec![],
        notices: vec![],
        model: LUNA_COMPARISON_MODEL.into(),
        selection_contract_version: Some(5),
        eligibility: Some(DiscoveryEligibility {
            version: 1,
            filters: request.filters.clone(),
            recognized_clauses: vec![],
        }),
        evaluation: Some(DiscoveryEvaluationSnapshot {
            version: 2,
            revision: "loopback-evidence".into(),
            query_plan_revision:
                ferrex_core::application::lab_selection::canonical_hash(&plan)
                    .unwrap(),
            evaluated_count: 32,
            classified_count: 32,
            inspected_count: 0,
            complete: false,
            partial_reason: Some("Pending eligible candidates".into()),
        }),
        query_plan: Some(plan),
    };
    DiscoveryOperation {
        plan_edit: None,
        progress: None,
        request_id: request.request_id,
        authority: binding.authority.clone(),
        proposal_revision: Some("loopback-proposal-revision".into()),
        rule: DiscoveryRule::from_request(&request),
        refinement,
        comparison: None,
        record: DiscoveryRunRecord {
            proposal_id: proposal.id,
            run_id: proposal.run_id,
            status: ProposalStatus::Succeeded,
            proposal: Some(proposal),
            error: None,
            failure: None,
        },
    }
}
#[tokio::test]
async fn admitted_native_discover_then_continue_cross_authenticated_http_with_exact_durable_requests()
 {
    if std::env::var_os("FERREX_DIAGNOSTIC_LOOPBACK_CHILD").is_none() {
        let temp = super::private_temp();
        let output=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","evaluation_transport::tests::native_loopback::admitted_native_discover_then_continue_cross_authenticated_http_with_exact_durable_requests","--nocapture"])
            .env("FERREX_DIAGNOSTIC_LOOPBACK_CHILD","1")
            .env("XDG_CONFIG_HOME",temp.path().join("config"))
            .env("XDG_DATA_HOME",temp.path().join("data"))
            .env("XDG_STATE_HOME",temp.path().join("state"))
            .env("XDG_CACHE_HOME",temp.path().join("cache"))
            .env("FERREX_EVALUATION_INBOX",temp.path())
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("NATIVE_DIAGNOSTIC_LOOPBACK_COMPLETED"),
            "child must execute the complete integration scenario"
        );
        return;
    }
    let root = std::env::var_os("FERREX_EVALUATION_INBOX").unwrap();
    let inbox = Inbox::open(root.into()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (_, mut snapshot) = super::binding();
    let fixture = ferrex_player_api::testing::TestApiService::default();
    let user = fixture.fetch_current_user().await.unwrap();
    snapshot.account_id = user.id;
    let binding = Binding::from_snapshot(url.clone(), &snapshot);
    let receipt = access_receipt(snapshot.clone());
    let caps = DiscoveryPipelineCapabilities {
        plan_edit_v1: false,
        version: 3,
        enabled: true,
        profiles: vec![DiscoveryPipelineProfile::Hosted],
        classifier_available: true,
        max_evaluated_candidates: 4096,
        max_requested_count: 10000,
    };
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorded = calls.clone();
    let server_binding = binding.clone();
    let state_root = PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap());
    let server = tokio::spawn(async move {
        let mut operations = HashMap::<Uuid, DiscoveryOperation>::new();
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut wire = vec![];
            let mut buffer = [0; 4096];
            let (head, end, size) = loop {
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                wire.extend_from_slice(&buffer[..n]);
                if let Some(end) =
                    wire.windows(4).position(|b| b == b"\r\n\r\n")
                {
                    let head = String::from_utf8(wire[..end].to_vec()).unwrap();
                    let size = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|s| s.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    break (head, end + 4, size);
                }
            };
            while wire.len() < end + size {
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                wire.extend_from_slice(&buffer[..n]);
            }
            assert!(
                head.to_ascii_lowercase()
                    .contains("authorization: bearer native-loopback-only")
            );
            let line = head.lines().next().unwrap();
            let path = line.split_whitespace().nth(1).unwrap();
            let method = line.split_whitespace().next().unwrap();
            let body: Value = if size == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&wire[end..end + size]).unwrap()
            };
            let value = if path.ends_with("/native-capabilities") {
                json!({"schema_version": 1, "server_id": snapshot.server_id})
            } else if path.ends_with("/libraries/indices/capabilities") {
                json!({
                    "schema_version": 1, "card_summaries_v1": false,
                    "supported_sorts": [], "supported_filter_modes": [], "max_members": 100
                })
            } else if path.ends_with("/content-access") {
                json!(snapshot)
            } else if path.ends_with("/profiles") {
                json!([DiscoveryProviderProfile {
                    id: "luna".into(),
                    model: LUNA_COMPARISON_MODEL.into(),
                    is_default: true
                }])
            } else if path.ends_with("/pipeline-capabilities") {
                json!(caps)
            } else if method == "POST" {
                let id: Uuid =
                    serde_json::from_value(body["request_id"].clone()).unwrap();
                assert_eq!(
                    pending_on_disk(&state_root, id),
                    Some(body.clone()),
                    "native journal must durably contain exact DTO before HTTP"
                );
                recorded.lock().unwrap().push(body.clone());
                let op = if path.ends_with("/runs") {
                    result(
                        &server_binding,
                        serde_json::from_value(body).unwrap(),
                        None,
                    )
                } else {
                    assert!(path.ends_with("/refinements"));
                    let refinement: DiscoveryRefinementRequest =
                        serde_json::from_value(body).unwrap();
                    let parent = operations
                        .values()
                        .find(|o| {
                            o.record.proposal_id == refinement.base_proposal_id
                        })
                        .unwrap();
                    let mut request = parent
                        .record
                        .proposal
                        .as_ref()
                        .unwrap()
                        .request
                        .clone();
                    request.request_id = refinement.request_id;
                    result(&server_binding, request, Some(refinement))
                };
                let ack = DiscoveryStartResponse {
                    proposal_id: op.record.proposal_id,
                    run_id: op.record.run_id,
                };
                operations.insert(id, op);
                json!(ack)
            } else if path.contains("/considered?") {
                let id: Uuid = path
                    .split("/proposals/")
                    .nth(1)
                    .unwrap()
                    .split('/')
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let op = operations
                    .values()
                    .find(|op| op.record.proposal_id == id)
                    .unwrap();
                json!(DiscoveryConsideredPage {
                    version: 1,
                    proposal_id: id,
                    proposal_revision: op.proposal_revision.clone().unwrap(),
                    evidence_revision: op
                        .record
                        .proposal
                        .as_ref()
                        .unwrap()
                        .evaluation
                        .as_ref()
                        .unwrap()
                        .revision
                        .clone(),
                    items: vec![],
                    next_cursor: None,
                    total: 0
                })
            } else if path.contains("/requests/") {
                let id: Uuid =
                    path.rsplit('/').next().unwrap().parse().unwrap();
                json!(operations.get(&id).unwrap())
            } else {
                panic!("unexpected native HTTP path {method} {path}");
            };
            let body = json!({"status":"success","data":value}).to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "native-loopback-only".into(),
            refresh_token: "unused-loopback-refresh".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(user.id),
            scope: Default::default(),
        }))
        .await;
    let mut state = State::new(url);
    state.api_service =
        Arc::new(ferrex_player_api::ApiClientAdapter::new(client));
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow =
        ferrex_player_auth::types::AuthenticationFlow::Authenticated {
            user,
            mode: ferrex_player_auth::types::AuthenticationMode::Online,
        };
    state.content_access = Some(receipt);
    ferrex_player_ui::connection::testing::bind(&mut state);
    ferrex_player_ui::testing::preloaded_catalogue(&mut state);
    // Bind commands and their replies to the same editor from the outset.
    drop(search_sessions::update(
        &mut state,
        search_sessions::Message::BuildCollection,
    ));
    run(&mut state, &inbox, &binding, Action::NativeState).await;
    assert!(state.domains.ui.state.exploration.journal.is_some());
    let prepare = run(
        &mut state,
        &inbox,
        &binding,
        Action::PrepareDiscover {
            prompt: "Serious acting in comedies".into(),
            target_count: 12,
        },
    )
    .await;
    assert!(calls.lock().unwrap().is_empty());
    let p = &prepare["response"]["prepared"];
    let id: Uuid = serde_json::from_value(p["request_id"].clone()).unwrap();
    run(
        &mut state,
        &inbox,
        &binding,
        Action::DispatchPrepared {
            request_id: id,
            effective_request_sha256: p["effective_request_sha256"]
                .as_str()
                .unwrap()
                .into(),
        },
    )
    .await;
    assert_eq!(calls.lock().unwrap()[0], p["effective_request"]);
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
        id
    );
    let prepare =
        run(&mut state, &inbox, &binding, Action::PrepareContinue).await;
    let p = &prepare["response"]["prepared"];
    assert_eq!(p["effective_request"]["continue_evaluation"], true);
    let continue_id: Uuid =
        serde_json::from_value(p["request_id"].clone()).unwrap();
    run(
        &mut state,
        &inbox,
        &binding,
        Action::DispatchPrepared {
            request_id: continue_id,
            effective_request_sha256: p["effective_request_sha256"]
                .as_str()
                .unwrap()
                .into(),
        },
    )
    .await;
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(calls.lock().unwrap()[1], p["effective_request"]);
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
        id
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .preview
            .as_ref()
            .unwrap()
            .request_id,
        continue_id
    );
    server.abort();
    println!("NATIVE_DIAGNOSTIC_LOOPBACK_COMPLETED");
}
