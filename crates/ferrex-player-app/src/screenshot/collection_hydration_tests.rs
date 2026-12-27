//! A real captured-session HTTP adapter repairs an Available saved identity
//! absent from local metadata, then the native Details and Back controls run.
use super::collection_save_tests::{Step, click_control, stage};
use super::*;
use ferrex_core::{
    api::types::{collections::*, media_references::*},
    player_prelude::{AuthToken, MediaID, MediaOps},
};
use ferrex_player_api::ApiClient;
use ferrex_player_repository::{
    CatalogueOrigin, CatalogueReceipt, MediaRepo, QualifiedMediaQuery,
};
use ferrex_player_ui::domains::ui::{
    collections::{self, CollectionsMessage},
    types::ViewState,
};
use ferrex_player_ui::infra::{
    adapters::ApiClientAdapter, services::api::ApiService,
    testing::stubs::TestApiService,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

struct FixtureServer {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    requests: Arc<Mutex<Vec<String>>>,
}
impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            join.join().unwrap();
        }
        if let Some(path) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
            fs::write(
                PathBuf::from(path).join("requests.json"),
                serde_json::to_vec_pretty(&*self.requests.lock().unwrap())
                    .unwrap(),
            )
            .unwrap();
        }
    }
}
fn server(
    media: ferrex_model::Media,
    grant: ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> (String, FixtureServer) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(Mutex::new(vec![]));
    let stop_thread = stop.clone();
    let recorded = requests.clone();
    let join = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut hydrations = 0;
        while !stop_thread.load(Ordering::SeqCst) && Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("isolated fixture: {e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut received = vec![];
            let split = loop {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                received.extend_from_slice(&buf[..n]);
                if let Some(i) =
                    received.windows(4).position(|b| b == b"\r\n\r\n")
                {
                    break i + 4;
                }
            };
            let headers = std::str::from_utf8(&received[..split]).unwrap();
            let line = headers.lines().next().unwrap().to_owned();
            let length = headers
                .lines()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap_or(0);
            while received.len() < split + length {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                received.extend_from_slice(&buf[..n]);
            }
            recorded.lock().unwrap().push(line.clone());
            let (status, body) = if line
                .starts_with("POST /api/v1/media/references:resolve ")
            {
                let request: ResolveMediaReferencesRequest =
                    serde_json::from_slice(&received[split..split + length])
                        .unwrap();
                assert_eq!(request.media_ids, vec![media.media_id()]);
                assert_eq!(
                    request.expected.as_ref().unwrap().account_id,
                    grant.account_id
                );
                hydrations += 1;
                if hydrations == 1 {
                    (503, "{}".into())
                } else {
                    let library = match &media {
                        ferrex_model::Media::Movie(m) => m.library_id,
                        _ => unreachable!(),
                    };
                    let response = ResolveMediaReferencesResponse {
                        schema_version: 1,
                        request_id: request.request_id,
                        authority: MediaReferenceAuthority {
                            account_id: grant.account_id,
                            server_id: grant.server_id,
                            policy_revision: grant.policy_revision,
                            corpus_revision: grant.corpus_revision,
                        },
                        items: vec![ResolvedMediaReference {
                            media_id: media.media_id(),
                            library_id: Some(library),
                            reference: Some(media.clone()),
                        }],
                    };
                    (
                        200,
                        serde_json::json!({"status":"success","data":response})
                            .to_string(),
                    )
                }
            } else if line
                .starts_with("GET /api/v1/libraries/indices/capabilities ")
            {
                // Exercise the reference fallback on a pre-summary server.
                (200, serde_json::json!({"status":"success","data":{
                    "schema_version":1,"card_summaries_v1":false,
                    "supported_sorts":[],"supported_filter_modes":[],"max_members":100
                }}).to_string())
            } else if line.starts_with("GET /api/v1/users/me/content-access ") {
                (
                    200,
                    serde_json::json!({"status":"success","data":grant})
                        .to_string(),
                )
            } else {
                assert!(
                    line.starts_with("GET "),
                    "fixture allows no mutations: {line}"
                );
                (404, "{}".into())
            };
            // A client can finish a failed request as soon as it sees the
            // status line. Write the small fixture response in one buffer.
            let reply = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            );
            stream.write_all(reply.as_bytes()).unwrap_or_else(|error| {
                panic!("responding to {line}: {error}")
            });
        }
    });
    (
        url,
        FixtureServer {
            stop,
            join: Some(join),
            requests,
        },
    )
}

#[test]
#[ignore = "requires native renderer and isolated XDG directories"]
fn native_collection_missing_metadata_retry_details_and_back() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                CatalogueReceipt {
                    origin: CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts);
    let target = state
        .domains
        .ui
        .state
        .repo_accessor
        .local_catalogue_snapshot(&grant, None)
        .unwrap()
        .records
        .into_iter()
        .find(|r| matches!(r.media, ferrex_model::Media::Movie(_)))
        .unwrap();
    let media_id = target.key.media_id;
    let mut libraries = state.domains.library.state.libraries.clone();
    for library in &mut libraries {
        library.media = None;
    }
    let mut repo = MediaRepo::new(
        rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
    )
    .unwrap();
    repo.set_catalogue_receipts(
        libraries
            .iter()
            .map(|l| {
                (
                    l.id,
                    CatalogueReceipt {
                        origin: CatalogueOrigin::Online,
                        authority: Some(grant.snapshot().clone()),
                        ..Default::default()
                    },
                )
            })
            .collect(),
    );
    *state.media_repo.write() = Some(repo);
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                &grant,
                None,
                &[QualifiedMediaQuery {
                    media_id,
                    expected_library: None
                }]
            )
            .unwrap()
            .records[0]
            .is_none(),
        "native journey must begin without metadata"
    );
    let (url, server) = server(target.media, grant.snapshot().clone());
    // Send fixture reads to the loopback server without replacing
    // the active catalogue's connection and invalidating its grant.
    let client = ApiClient::new(url);
    executor::block_on(client.set_token(Some(AuthToken {
        access_token: "native-reference-fixture".into(),
        refresh_token: "fixture".into(),
        expires_in: 3600,
        session_id: None,
        device_session_id: None,
        user_id: Some(grant.account_id),
        scope: Default::default(),
    })));
    state.api_service = Arc::new(ApiClientAdapter::new(Arc::new(client)));
    let fixtures = TestApiService::new("http://127.0.0.1:9");
    let summary = executor::block_on(
        fixtures.list_collections(ListCollectionsRequest::default()),
    )
    .unwrap()
    .collections
    .remove(0);
    let mut detail = executor::block_on(fixtures.get_collection_detail(
        summary.identity.id,
        GetCollectionDetailRequest::default(),
    ))
    .unwrap()
    .collection;
    let collection = detail.summary.identity.id;
    detail.summary.media_scope = CollectionMediaScope::All;
    detail.summary.item_count = 1;
    detail.summary.materialization.item_count = 1;
    let mut member = CollectionMember::new(
        media_id,
        "Saved identity with missing metadata",
        0,
    );
    member.availability.status = CollectionMemberAvailabilityStatus::Available;
    let key = member.item_key.clone();
    detail.items_preview = vec![member];
    state.domains.ui.state.scope =
        ferrex_player_ui::domains::ui::shell_ui::Scope::Collections;
    state.tab_manager.set_active_tab(
        ferrex_player_ui::domains::ui::tabs::TabId::Collections,
    );
    drop(collections::open_collection_detail(&mut state, collection));
    let size = Size::new(1280.0, 900.0);
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            CollectionsMessage::DetailLoaded {
                collection_id: collection,
                result: Ok(detail),
            }
            .into(),
        ))],
        &evidence.join("01-missing-metadata-retry.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                &grant,
                None,
                &[QualifiedMediaQuery {
                    media_id,
                    expected_library: None
                }]
            )
            .unwrap()
            .records[0]
            .is_none()
    );
    let original = collections::collections_tab(&state).unwrap().workspaces
        [&collection]
        .published()
        .unwrap()
        .clone();
    state = stage(
        state,
        &[Step::Input("click \"Retry\"")],
        &evidence.join("02-hydrated-details.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail {movie_id,..} if MediaID::Movie(movie_id)==media_id),
        "Retry details must hydrate then enter exact production Details"
    );
    let resolved = state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            &grant,
            None,
            &[QualifiedMediaQuery {
                media_id,
                expected_library: None,
            }],
        )
        .unwrap()
        .records
        .remove(0)
        .unwrap();
    assert_eq!(resolved.key, target.key);
    let back = click_control(&state, size, "global-Back");
    state = stage(
        state,
        &[Step::Input(&back)],
        &evidence.join("03-returned-collection-artwork.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail {collection_id} if collection_id==collection)
    );
    assert_eq!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .published(),
        Some(&original)
    );
    let details = click_control(
        &state,
        size,
        collections::collection_action_focus_id(collection, &key, false),
    );
    state = stage(
        state,
        &[Step::Input(&details)],
        &evidence.join("04-restored-details-action.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail {movie_id,..} if MediaID::Movie(movie_id)==media_id)
    );
    let requests = server.requests.lock().unwrap().clone();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.starts_with("POST /api/v1/media/references:resolve "))
            .count(),
        2,
        "one failed read and one explicit retry; view construction must not send reads"
    );
    fs::write(
        evidence.join("requests.json"),
        serde_json::to_vec_pretty(&requests).unwrap(),
    )
    .unwrap();
    fs::write(evidence.join("acceptance.json"),serde_json::to_vec_pretty(&serde_json::json!({"initial_metadata_missing":true,"server_available":true,"failed_read_has_retry":true,"retry_enters_exact_details":true,"native_back_returns_collection":true,"membership_preserved":true,"restored_details_works":true,"occurrence_key":key.to_string(),"hydration_reads":2})).unwrap()).unwrap();
}
