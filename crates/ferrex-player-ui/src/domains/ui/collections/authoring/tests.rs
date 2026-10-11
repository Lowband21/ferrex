use super::*;
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    player_prelude::AuthToken,
    query::types::{MediaFilters, SortCriteria},
};
use ferrex_player_api::{ApiClient, collection_authoring::*};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};
const ACCOUNT: Uuid = Uuid::from_u128(1);
const SERVER: Uuid = Uuid::from_u128(2);
fn fixture(
    enabled: bool,
    last: Option<Option<(u16, Value)>>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    fixture_many(enabled, last.into_iter().collect())
}
fn fixture_many(
    enabled: bool,
    last: Vec<Option<(u16, Value)>>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let now = chrono::Utc::now();
    let identity = ContentAccessSnapshot {
        account_id: ACCOUNT,
        server_id: SERVER,
        policy_revision: 1,
        corpus_revision: 2,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let capabilities = json!({"schema_version":1,"browse_query_v1":enabled,"atomic_edit_v1":false,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100,"max_batch_edits":0});
    let mut replies = vec![
        Some((200, json!({"status":"success","data":identity}))),
        Some((200, json!({"status":"success","data":capabilities}))),
    ];
    replies.extend(last);
    let join = thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in replies {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buf = [0; 4096];
                let count = stream.read(&mut buf).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buf[..count]);
                if let Some(end) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8(bytes).unwrap());
            if let Some((status, value)) = reply {
                let body = value.to_string();
                write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        }
        requests
    });
    (url, join)
}
async fn client(url: String) -> ApiClient {
    let client = ApiClient::new(url);
    client
        .set_token(Some(AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    client
}
fn request(
    session: &CollectionAuthoringSession,
) -> CreateBrowseCollectionRequest {
    CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::from_u128(3),
        title: "Applied query".into(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        },
        expected_observation: BrowseCollectionObservation {
            query_hash: "query".into(),
            authority: session.authority().clone(),
            ordered_membership_hash: "ordered".into(),
            member_count: 2,
        },
    }
}

#[tokio::test]
async fn lost_reply_survives_restart_as_one_exact_operation() {
    let (url, http) = fixture(true, Some(None));
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let root = tempfile::tempdir().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    let result = submit_to(journal, prepared, intent.clone()).await.unwrap();
    assert!(matches!(result.result, WriteResult::Unknown(_)));
    let requests = http.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].starts_with("POST /api/v1/collections/browse "));
    assert_eq!(
        requests[2].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    let reopened = Journal::at(root.path().into(), scope).unwrap();
    let records = reopened.records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].intent, intent);
    assert!(matches!(records[0].phase, Phase::Dispatching));
}
#[tokio::test]
async fn filesystem_failure_prevents_submit_and_account_switch_cannot_retarget_it()
 {
    let (url, http) = fixture(true, None);
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage = root.path().join("storage");
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let journal = Journal::at(storage.clone(), Scope::of(&intent)).unwrap();
    std::fs::remove_dir_all(&storage).unwrap();
    std::fs::write(&storage, b"blocked").unwrap();
    let original_request = request(&session);
    let BrowseCollectionInput::Expression { query } = original_request.input
    else {
        unreachable!()
    };
    let preview = BrowseCollectionPreview {
        schema_version: 1,
        normalized_query: query,
        observation: original_request.expected_observation,
        complete: true,
        sample: vec![],
        warnings: vec![],
    };
    let submitting = super::super::state::BrowseSavePhase::Submitting {
        session: session.clone(),
        operation_id: intent.operation_id(),
        intent: intent.clone(),
        preview: Some(preview.clone()),
    };
    let failure = submit_to(journal, prepared, intent.clone())
        .await
        .unwrap_err();
    assert!(matches!(failure, SubmitFailure::NotDispatched(_)));
    let (retry, error) = completed_browse_phase(
        &submitting,
        intent.operation_id(),
        Err(failure),
    )
    .unwrap();
    assert!(error.is_some());
    let super::super::state::BrowseSavePhase::Ready {
        preview: retained, ..
    } = retry
    else {
        panic!("pre-journal failure must remain retryable, not unknown")
    };
    assert_eq!(retained.observation, preview.observation);
    assert_eq!(
        serde_json::to_value(retained.normalized_query).unwrap(),
        serde_json::to_value(preview.normalized_query).unwrap()
    );
    std::fs::remove_file(&storage).unwrap();
    let prepared = session.prepare_create(request(&session)).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(storage.clone(), scope.clone()).unwrap();
    client.set_token(None).await;
    let outcome = submit_to(journal, prepared, intent.clone()).await.unwrap();
    assert_eq!(outcome.scope, scope);
    assert!(matches!(outcome.result, WriteResult::Rejected(_)));
    let reopened = Journal::at(storage, scope).unwrap();
    assert_eq!(reopened.records().unwrap()[0].intent, intent);
    assert_eq!(
        http.join().unwrap().len(),
        2,
        "only qualification reads; no POST"
    );
}

#[tokio::test]
async fn explicit_retry_checks_receipt_then_reuses_exact_bytes_and_never_recreates_deleted_result()
 {
    let root = tempfile::tempdir().unwrap();
    // Temporary XDG mutation is deliberately avoided: exercise the same consumed
    // lifecycle with an explicitly scoped real journal below.
    let expected = CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::from_u128(3),
        title: "Applied query".into(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        },
        expected_observation: BrowseCollectionObservation {
            query_hash: "query".into(),
            authority: CollectionAuthoringAuthority {
                server_id: SERVER,
                policy_revision: 1,
                corpus_revision: 2,
            },
            ordered_membership_hash: "ordered".into(),
            member_count: 2,
        },
    };
    let hash = ferrex_core::application::lab_selection::canonical_hash(&(
        "create_browse",
        &expected,
    ))
    .unwrap();
    let mut receipt = json!({"schema_version":1,"operation_id":expected.operation_id,"payload_hash":hash,"collection_id":Uuid::new_v4(),"base_revision":null,"result_revision":1,"definition_hash":"definition","membership_hash":"members","member_count":2,"outcomes":[],"available":true,"replayed":false});
    let saved = receipt.clone();
    receipt["available"] = json!(false);
    receipt["replayed"] = json!(true);
    let (url, http) = fixture_many(
        true,
        vec![
            None,
            Some((404, json!({"error":"missing"}))),
            Some((200, json!({"status":"success","data":saved}))),
            Some((200, json!({"status":"success","data":receipt}))),
        ],
    );
    let client = client(url).await;
    let session = client
        .collection_authoring_session(ACCOUNT, SERVER)
        .await
        .unwrap();
    let prepared = session.prepare_create(expected).unwrap();
    let intent = prepared.stored_intent().unwrap();
    let scope = Scope::of(&intent);
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    assert!(matches!(
        submit_to(journal, prepared, intent.clone())
            .await
            .unwrap()
            .result,
        WriteResult::Unknown(_)
    ));
    let journal = Journal::at(root.path().into(), scope.clone()).unwrap();
    let saved = retry_original_in(journal, session.clone(), intent.clone())
        .await
        .unwrap();
    assert!(matches!(saved.result, WriteResult::Saved(_)));
    let journal = Journal::at(root.path().into(), scope).unwrap();
    let deleted = retry_original_in(journal, session, intent.clone())
        .await
        .unwrap();
    assert!(matches!(deleted.result,WriteResult::Saved(r) if !r.available));
    let requests = http.join().unwrap();
    assert_eq!(requests.len(), 6);
    assert!(
        requests[3]
            .starts_with("GET /api/v1/collections/authoring-operations/")
            || requests[3]
                .starts_with("GET /api/v1/collections/authoring-operations/")
    );
    assert_eq!(
        requests[2].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    assert_eq!(
        requests[4].split_once("\r\n\r\n").unwrap().1.as_bytes(),
        intent.request_bytes()
    );
    assert!(
        requests[5].starts_with("GET "),
        "deleted receipt must not trigger POST"
    );
}
