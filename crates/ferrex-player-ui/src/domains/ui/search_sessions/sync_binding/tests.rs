//! Actual HTTP sessions, registered callbacks and durable source interleavings.
use super::*;
use ferrex_player_api::{
    ApiClient, adapters::ApiClientAdapter, services::api::ApiService,
    testing::TestApiService,
};
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{Semaphore, mpsc},
};
pub(crate) const ACCOUNT: Uuid = Uuid::from_u128(10);
pub(crate) const SERVER: Uuid = Uuid::from_u128(11);
pub(crate) struct Http {
    pub url: String,
    pub gate: Arc<Semaphore>,
    pub seen: mpsc::UnboundedReceiver<(String, Value)>,
    pub requests: Arc<Mutex<Vec<(String, Value)>>>,
    pub overrides: Arc<Mutex<std::collections::BTreeMap<String, Value>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Http {
    fn drop(&mut self) {
        self.gate.add_permits(100);
        self.task.abort();
    }
}
pub(crate) fn access() -> Value {
    let now = chrono::Utc::now();
    json!({"account_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1,"permitted_library_ids":[],"verified_at":now,"expires_at":now+chrono::Duration::hours(1)})
}
pub(crate) fn operation(id: Uuid) -> Value {
    json!({"request_id":id,"authority":{"owner_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1},"record":{"proposal_id":Uuid::from_u128(41),"run_id":Uuid::from_u128(42),"status":"running","proposal":null,"error":null},"proposal_revision":null,"rule":{"version":1,"pipeline":{},"prompt":"recorded","library_ids":[],"filters":{},"reference_media_ids":[],"target_count":8,"use_watch_history":false,"language":null,"steering":[]},"refinement":null,"comparison":null})
}
fn receipt(b: &Value) -> Value {
    let import = b.get("entries").is_some();
    json!({"receipt":{"schema_version":1,"mutation_id":b["mutation_id"],"epoch":1,"revision":1,"outcome":if import{"imported"}else{"saved"},"entry_id":if import{Value::Null}else{b["record"]["id"].clone()},"imports":if import{b["entries"].as_array().unwrap().iter().map(|e|json!({"source_entry_id":e["source_entry_id"],"outcome":"imported"})).collect::<Vec<_>>()}else{vec![]}},"entry":if import{Value::Null}else{let mut r=b["record"].clone();r["revision"]=json!(1);r["updated_at"]=json!(chrono::Utc::now());r}})
}
impl Http {
    pub(crate) async fn new(block: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let gate = Arc::new(Semaphore::new(0));
        let permits = gate.clone();
        let (tx, seen) = mpsc::unbounded_channel();
        let requests = Arc::new(Mutex::new(vec![]));
        let saved = requests.clone();
        let overrides = Arc::new(Mutex::new(std::collections::BTreeMap::<
            String,
            Value,
        >::new()));
        let responses = overrides.clone();
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let gate = permits.clone();
                let tx = tx.clone();
                let requests = saved.clone();
                let overrides = responses.clone();
                tokio::spawn(async move {
                    let mut bytes = vec![];
                    let mut buf = [0; 4096];
                    let (end, len) = loop {
                        let n = socket.read(&mut buf).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&buf[..n]);
                        if let Some(end) =
                            bytes.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let headers =
                                String::from_utf8_lossy(&bytes[..end]);
                            let len = headers
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| {
                                            v.trim().parse::<usize>().ok()
                                        })
                                })
                                .unwrap_or(0);
                            if bytes.len() >= end + 4 + len {
                                break (end, len);
                            }
                        }
                    };
                    let head =
                        String::from_utf8_lossy(&bytes[..end]).to_string();
                    let target = head.lines().next().unwrap().to_string();
                    let body = serde_json::from_slice::<Value>(
                        &bytes[end + 4..end + 4 + len],
                    )
                    .unwrap_or(Value::Null);
                    requests
                        .lock()
                        .unwrap()
                        .push((target.clone(), body.clone()));
                    let _ = tx.send((target.clone(), body.clone()));
                    if (!block.is_empty() && target.contains(block))
                        && (block != "history-list"
                            || target.starts_with("GET "))
                    {
                        let _permit = gate.acquire().await.unwrap();
                        _permit.forget();
                    }
                    let custom = overrides
                        .lock()
                        .unwrap()
                        .get(target.split_whitespace().nth(1).unwrap())
                        .cloned();
                    let data = if let Some(data) = custom {
                        data
                    } else if target.contains("native-capabilities") {
                        json!({"schema_version":1,"server_id":SERVER,"history":{"version":1,"import_version":1},"home":null,"discovery_progress":null})
                    } else if target.contains("content-access") {
                        access()
                    } else if target.contains("/profiles") {
                        json!([])
                    } else if target.starts_with("POST ")
                        && target.contains("/discovery/")
                    {
                        json!({"proposal_id":Uuid::from_u128(41),"run_id":Uuid::from_u128(42)})
                    } else if target.contains("/discovery/requests/") {
                        let id = target
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .rsplit('/')
                            .next()
                            .unwrap()
                            .parse()
                            .unwrap();
                        operation(id)
                    } else if target.starts_with("PUT ")
                        || target.starts_with("POST ")
                    {
                        receipt(&body)
                    } else {
                        json!({"schema_version":1,"server_id":SERVER,"epoch":1,"revision":1,"legacy_import_allowed":true,"entries":[],"next_cursor":null})
                    };
                    let reply =
                        ferrex_player_api::testing::stubs::api::with_lease(
                            json!({"status":"success","data":data}),
                            &head,
                        )
                        .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.len(),
                        reply
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        Self {
            url,
            gate,
            seen,
            requests,
            overrides,
            task,
        }
    }
    pub(crate) async fn until(&mut self, needle: &str) -> (String, Value) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let r = self.seen.recv().await.unwrap();
                if r.0.contains(needle) {
                    return r;
                }
            }
        })
        .await
        .unwrap()
    }
}
pub(crate) async fn fixture(http: &Http) -> (State, Arc<ApiClient>) {
    let stub = TestApiService::new(&http.url);
    let mut user = stub.fetch_current_user().await.unwrap();
    user.id = ACCOUNT;
    let client = Arc::new(ApiClient::new(http.url.clone()));
    client.set_token(Some(serde_json::from_value(json!({"access_token":"fixture","refresh_token":"fixture","expires_in":3600,"session_id":null,"device_session_id":null,"user_id":ACCOUNT})).unwrap())).await;
    let mut state = State::new(http.url.clone());
    state.api_service = Arc::new(ApiClientAdapter::new(client.clone()));
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            serde_json::from_value(access()).unwrap(),
        ));
    crate::connection::testing::bind(&mut state);
    state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    (state, client)
}
pub(crate) async fn outputs(task: Task<DomainMessage>) -> Vec<DomainMessage> {
    let mut result = vec![];
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(m) = action {
                result.push(m);
            }
        }
    }
    result
}
pub(crate) async fn bind_fixture(
    state: &mut State,
    client: &ApiClient,
    path: std::path::PathBuf,
) {
    let session = client.history_session(ACCOUNT, SERVER).await.unwrap();
    let authority = ContentTaskAuthority::capture(state).unwrap();
    let c = open(
        session,
        ContentAuthority {
            account_id: ACCOUNT,
            server_id: SERVER,
            policy_revision: 1,
            corpus_revision: 1,
        },
        path.clone(),
    )
    .await
    .unwrap();
    state.domains.ui.state.search_sessions.store = Some(
        super::super::history::Store::at(path.join("local-history")).unwrap(),
    );
    state.domains.ui.state.exploration.loading = true;
    let mut binding = Binding::default();
    binding.id = Uuid::new_v4();
    binding.authority = Some(authority);
    binding.controller = Some(c);
    binding.attempted = true;
    state.domains.ui.state.search_sessions.sync = binding;
}
#[tokio::test]
async fn history_b2_registered_search_accepts_only_explicit_current_first_page()
{
    use crate::domains::search::{SearchMessage, types::SearchRequestIdentity};
    use ferrex_player_search::update::SearchUpdateContext;
    let http = Http::new("").await;
    let (mut state, client) = fixture(&http).await;
    let temp = tempfile::tempdir().unwrap();
    bind_fixture(&mut state, &client, temp.path().into()).await;
    state.domains.search.state.query = "original".into();
    // Production dispatch allocates the request generation. The future itself
    // is not needed to manufacture an already decoded deterministic empty page.
    let _dispatch = crate::domains::search::update::update(
        &mut state,
        SearchMessage::ExecuteSearch,
    );
    let identity = SearchRequestIdentity {
        generation: state.domains.search.state.generation,
        scope: state.search_scope(),
        query: "original".into(),
        fields: state.domains.search.state.search_fields.clone(),
        library_id: None,
        fuzzy: state.domains.search.state.fuzzy_matching,
        filters_identity: format!("{:?}", state.domains.search.state.filters),
    };
    let result = SearchMessage::ResultsReceived {
        identity: identity.clone(),
        results: vec![],
        total_count: 0,
        next_cursor: None,
        append: false,
        group_count: 0,
    };
    let task =
        crate::domains::search::update::update(&mut state, result.clone()).task;
    let mut tasks = vec![task];
    let mut count = 0;
    while let Some(task) = tasks.pop() {
        for m in outputs(task).await {
            tasks.push(crate::update::update(&mut state, m));
        }
        count += 1;
        assert!(count < 100);
    }
    let c = state
        .domains
        .ui
        .state
        .search_sessions
        .sync
        .controller
        .as_ref()
        .unwrap();
    assert_eq!(c.snapshot().recorded.len(), 1);
    assert_eq!(
        c.snapshot()
            .admissions
            .values()
            .next()
            .unwrap()
            .search
            .query,
        "original"
    );
    let _ = crate::domains::search::update::update(&mut state, result);
    assert!(
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .pending
            .is_empty()
    );
    let _ = admissions::reopen(&mut state);
    assert!(
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .submissions
            .search
            .is_empty()
    );
}
pub(crate) async fn blocked(
    state: &mut State,
    http: &mut Http,
    needle: &str,
) -> tokio::task::JoinHandle<Vec<DomainMessage>> {
    let mut task = initialize(state);
    for _ in 0..100 {
        let mut work = tokio::spawn(outputs(task));
        tokio::select! {
            _=http.until(needle)=>{return work;}
            output=&mut work=>{task=Task::batch(output.unwrap().into_iter().map(|m|crate::update::update(state,m)));}
        }
    }
    panic!("expected blocked History request");
}
#[tokio::test]
async fn history_b2_root_rejects_expired_api_and_policy_completions() {
    for drift in 0..3 {
        let http = Http::new("").await;
        let (mut state, client) = fixture(&http).await;
        let temp = tempfile::tempdir().unwrap();
        bind_fixture(&mut state, &client, temp.path().into()).await;
        state.domains.search.state.query = "explicit".into();
        let (authority, fact) =
            admissions::capture(&state, Uuid::new_v4()).unwrap();
        let scoped_message = scoped(
            authority,
            Message::Recorded {
                authority: ContentTaskAuthority::capture(&state).unwrap(),
                fact,
            },
        );
        match drift {
            0 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| {
                    a.expires_at =
                        chrono::Utc::now() - chrono::Duration::seconds(1)
                },
            ),
            1 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.policy_revision += 1,
            ),
            _ => {
                state.api_service =
                    Arc::new(ApiClientAdapter::new(client.clone()))
            }
        }
        crate::connection::testing::bind(&mut state);
        let task = crate::update::update(&mut state, scoped_message);
        assert!(outputs(task).await.is_empty());
        assert!(
            state
                .domains
                .ui
                .state
                .search_sessions
                .sync
                .pending
                .is_empty()
        );
        assert!(
            state
                .domains
                .ui
                .state
                .search_sessions
                .sync
                .controller
                .as_ref()
                .unwrap()
                .snapshot()
                .admissions
                .is_empty()
        );
    }
}
pub(crate) fn uncertain_disk(
    state: &State,
    base: &std::path::Path,
) -> (std::path::PathBuf, Vec<u8>) {
    use sha2::{Digest, Sha256};
    let c = state
        .domains
        .ui
        .state
        .search_sessions
        .sync
        .controller
        .as_ref()
        .unwrap();
    let scope = &c.snapshot().scope;
    let path = base
        .join("v1")
        .join(format!("{:x}", Sha256::digest(scope.origin.as_bytes())))
        .join(scope.server_id.to_string())
        .join(scope.account_id.to_string())
        .join("state.json");
    let bytes = std::fs::read(&path).unwrap();
    let saved: sync::Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert!(
        saved
            .outbox
            .values()
            .any(|e| e.state == sync::OutboxState::InFlight)
    );
    assert!(
        saved.receipts.is_empty(),
        "blocked response cannot have a local receipt"
    );
    (path, bytes)
}
#[tokio::test]
async fn history_b2_portable_discovery_reopen_reads_exact_selection_without_journal_or_inference()
 {
    use ferrex_core::api::types::semantic_discovery::*;
    use ferrex_player_api::history::*;
    let http = Http::new("").await;
    let (mut state, client) = fixture(&http).await;
    let temp = tempfile::tempdir().unwrap();
    bind_fixture(&mut state, &client, temp.path().into()).await;
    let request_id = Uuid::new_v4();
    let entry_id = Uuid::new_v4();
    let request:DiscoveryRequest=serde_json::from_value(json!({"request_id":request_id,"prompt":"portable","library_ids":[],"filters":{},"reference_media_ids":[],"pinned_media_ids":[],"target_count":8,"pipeline":{}})).unwrap();
    let proposal = DiscoveryProposal {
        selection_contract_version: None,
        eligibility: None,
        query_plan: None,
        evaluation: None,
        id: Uuid::from_u128(41),
        run_id: Uuid::from_u128(42),
        owner_id: ACCOUNT,
        server_id: SERVER,
        policy_revision: 1,
        corpus_revision: 1,
        request,
        candidates: vec![],
        reference_context: vec![],
        coverage: Default::default(),
        choices: vec![],
        notices: vec![],
        model: "fixture".into(),
    };
    let mut operation = operation(request_id);
    operation["record"]["status"] = "succeeded".into();
    operation["record"]["proposal"] = serde_json::to_value(proposal).unwrap();
    operation["proposal_revision"] = "r1".into();
    let reference = HistoryDiscovery {
        request_id,
        proposal_id: Uuid::from_u128(41),
        run_id: Uuid::from_u128(42),
        proposal_revision: Some("r1".into()),
    };
    let record = HistoryRecord {
        schema_version: 1,
        id: entry_id,
        recorded_at: chrono::Utc::now(),
        kind: HistoryKind::Discovery,
        search: HistorySearch {
            query: "portable".into(),
            fields: vec![],
            filters: Default::default(),
            fuzzy: false,
            library: None,
            series: false,
        },
        discovery: Some(reference),
    };
    http.overrides.lock().unwrap().insert(
        format!("/api/v1/history/{entry_id}"),
        serde_json::to_value(HistoryReopen {
            schema_version: 1,
            entry: HistoryEntry {
                revision: 1,
                updated_at: chrono::Utc::now(),
                record,
            },
            discovery_availability: HistoryAvailability::Ready,
        })
        .unwrap(),
    );
    http.overrides.lock().unwrap().insert(
        format!("/api/v1/discovery/requests/{request_id}"),
        operation,
    );
    let task = update(&mut state, Message::Reopen(entry_id));
    let messages = outputs(task).await;
    assert_eq!(messages.len(), 1);
    for m in messages {
        let _ = crate::update::update(&mut state, m);
    }
    assert!(state.domains.ui.state.exploration.journal.is_none());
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
        request_id
    );
    assert_eq!(
        state.domains.search.state.discovery.as_ref().unwrap().id,
        Uuid::from_u128(41)
    );
    assert!(!state.domains.ui.state.exploration.can_edit());
    assert!(
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .pending
            .is_empty()
    );
    assert!(
        http.requests
            .lock()
            .unwrap()
            .iter()
            .all(|(p, _)| p.starts_with("GET ")),
        "reopen has no mutation/inference"
    );
}
