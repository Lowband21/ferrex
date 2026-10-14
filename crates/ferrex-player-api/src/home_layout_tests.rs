use super::*;
use ferrex_core::{
    api::types::{
        ApiResponse, collections::CollectionId, discovery::DiscoveryItem,
    },
    player_prelude::{AuthToken, LibraryId, MovieID},
};
use ferrex_model::MediaID;
use std::io::{Read, Write};
use uuid::Uuid;

fn request() -> HomeLayoutReadRequest {
    let now = chrono::Utc::now();
    HomeLayoutReadRequest::new(ContentAccessSnapshot {
        account_id: Uuid::from_u128(1),
        server_id: Uuid::from_u128(2),
        policy_revision: 3,
        corpus_revision: 4,
        permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    })
}
fn token(owner: Uuid, bearer: &str) -> AuthToken {
    AuthToken {
        access_token: bearer.into(),
        refresh_token: "fixture".into(),
        expires_in: 900,
        session_id: None,
        device_session_id: None,
        user_id: Some(owner),
        scope: Default::default(),
    }
}
fn wire(request: &HomeLayoutReadRequest) -> HomeResponse {
    let collection_id = CollectionId(Uuid::from_u128(6));
    let now = chrono::Utc::now();
    HomeResponse {
        schema_version: 1,
        server_id: request.authority.server_id,
        authority: HomeAuthority {
            policy_revision: 3,
            corpus_revision: 4,
        },
        catalog_status: HomeCatalogStatus::Ready,
        catalog_revision: "catalog-revision".into(),
        layout_revision: 9,
        taste: HomeTaste {
            supported: false,
            enabled: false,
        },
        rows: vec![
            HomeRow {
                row_key: "collection_00000000000000000000000000000006".into(),
                kind: HomeRowKind::Collection,
                title: "Enrolled collection".into(),
                reason: None,
                collection_id: Some(collection_id),
                definition_revision: Some("12".into()),
                position: 2,
                pinned: true,
                hidden: false,
                state: HomeRowState::Ready,
                items: vec![DiscoveryItem::new(
                    MediaID::Movie(MovieID(Uuid::from_u128(7))),
                    "Verified movie",
                )],
                evaluated_at: Some(now),
                can_copy: false,
                unavailable_reason: None,
                source: Some(HomeRowSource::Collection {
                    collection_id,
                    definition_revision: 12,
                    rule_hash: Some("accepted-rule".into()),
                    window_limit: Some(20),
                    membership_fingerprint: Some("membership".into()),
                    evaluated_at: now,
                }),
            },
            HomeRow {
                row_key: "hidden_catalog".into(),
                kind: HomeRowKind::Collection,
                title: "Hidden preference".into(),
                reason: Some("Server explanation".into()),
                collection_id: None,
                definition_revision: None,
                position: 0,
                pinned: false,
                hidden: true,
                state: HomeRowState::Hidden,
                items: vec![],
                evaluated_at: None,
                can_copy: true,
                unavailable_reason: None,
                source: None,
            },
            HomeRow {
                row_key: "continue_watching".into(),
                kind: HomeRowKind::ContinueWatching,
                title: "Continue watching".into(),
                reason: None,
                collection_id: None,
                definition_revision: None,
                position: 1,
                pinned: false,
                hidden: false,
                state: HomeRowState::Unavailable,
                items: vec![],
                evaluated_at: None,
                can_copy: false,
                unavailable_reason: Some("home_evaluation_timeout".into()),
                source: Some(HomeRowSource::Operational),
            },
        ],
        suggestions: Some(HomeSuggestions::new(
            HomeSuggestionEnrollment::Configured,
            vec![],
        )),
        row_sources: Some(HomeRowSourceSupport {
            version: 1,
            max_rows: 33,
            max_attached_collections: 16,
        }),
    }
}
fn body(wire: HomeResponse) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(wire)).unwrap()
}
fn serve(
    status: &str,
    body: Vec<u8>,
    headers: String,
    gate: Option<(
        tokio::sync::oneshot::Sender<()>,
        std::sync::mpsc::Receiver<()>,
    )>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let thread = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                other => panic!("Home read never arrived: {other:?}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut buffer).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buffer[..n]);
        }
        let request = String::from_utf8(bytes).unwrap();
        assert!(
            request.starts_with(
                "GET /api/v1/home?include_hidden=true&limit=20 HTTP/1.1\r\n"
            ),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer captured\r\n")
        );
        assert!(!request.to_ascii_lowercase().contains("content-length:"));
        if let Some((received, release)) = gate {
            received.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n", body.len()).unwrap();
        let _ = socket.write_all(&body);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "Home read must not retry"
        );
    });
    (url, thread)
}
#[tokio::test]
async fn personalized_get_preserves_enrollment_order_provenance_and_access_fence()
 {
    let request = request();
    let expected = wire(&request);
    let (url, server) =
        serve("200 OK", body(expected.clone()), String::new(), None);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let response = client.read_home_layout(request.clone()).await.unwrap();
    assert_eq!(
        serde_json::to_value(&response.wire).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert!(response.is_current(&request.authority));
    let mut changed = request.authority.clone();
    changed.policy_revision += 1;
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    changed.account_id = Uuid::new_v4();
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    changed.permitted_library_ids.clear();
    assert!(!response.is_current(&changed));
    client
        .set_token(Some(token(request.authority.account_id, "replacement")))
        .await;
    assert!(!response.is_current(&request.authority));
    server.join().unwrap();
}
#[tokio::test]
async fn stale_queued_or_wrong_account_and_invalid_demand_never_dispatch() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let client =
        ApiClient::new(format!("http://{}", listener.local_addr().unwrap()));
    let request = request();
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let queued = client.read_home_layout(request.clone());
    client
        .set_token(Some(token(request.authority.account_id, "replacement")))
        .await;
    assert!(queued.await.is_err());
    let mut bad = request.clone();
    bad.authority.account_id = Uuid::new_v4();
    assert!(client.read_home_layout(bad).await.is_err());
    let mut bad = request.clone();
    bad.limit = HOME_LAYOUT_MAX_LIMIT + 1;
    assert!(client.read_home_layout(bad).await.is_err());
    let mut bad = request;
    bad.authority.expires_at = chrono::Utc::now();
    assert!(client.read_home_layout(bad).await.is_err());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
#[tokio::test]
async fn in_flight_account_replacement_discards_home_response() {
    let request = request();
    let (received, wait) = tokio::sync::oneshot::channel();
    let (release, gate) = std::sync::mpsc::channel();
    let (url, server) = serve(
        "200 OK",
        body(wire(&request)),
        String::new(),
        Some((received, gate)),
    );
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let task = tokio::spawn(client.read_home_layout(request));
    wait.await.unwrap();
    client
        .set_token(Some(token(Uuid::new_v4(), "replacement")))
        .await;
    release.send(()).unwrap();
    assert!(task.await.unwrap().is_err());
    server.join().unwrap();
}
#[tokio::test]
async fn unauthorized_denied_and_redirect_responses_never_refresh_or_follow() {
    for status in ["401 Unauthorized", "403 Forbidden", "302 Found"] {
        let request = request();
        let redirect = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        redirect.set_nonblocking(true).unwrap();
        let headers = format!(
            "Location: http://{}/wrong\r\n",
            redirect.local_addr().unwrap()
        );
        let (url, server) = serve(status, b"{}".to_vec(), headers, None);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        client.initialize_refresh_callback(|_| async {
            panic!("Home read cannot refresh or retry");
        });
        let error = client.read_home_layout(request).await.unwrap_err();
        assert!(
            matches!(error, RepositoryError::HttpStatus { status: code, .. } if code.to_string() == &status[..3])
        );
        assert_eq!(
            redirect.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        server.join().unwrap();
    }
}
#[tokio::test]
async fn home_response_authority_schema_counts_and_aggregate_bytes_are_bounded()
{
    for case in 0..6 {
        let request = request();
        let mut response = wire(&request);
        match case {
            0 => response.authority.corpus_revision += 1,
            1 => response.server_id = Uuid::new_v4(),
            2 => response.schema_version = 2,
            3 => {
                response.rows[0].items = (0..21)
                    .map(|i| {
                        DiscoveryItem::new(
                            MediaID::Movie(MovieID(Uuid::from_u128(100 + i))),
                            "Movie",
                        )
                    })
                    .collect()
            }
            4 => {
                response.rows =
                    vec![response.rows[0].clone(); MAX_HOME_ROWS + 1]
            }
            _ => {}
        }
        let mut body = body(response);
        if case == 5 {
            body.resize(HOME_LAYOUT_MAX_RESPONSE_BYTES + 1, b' ');
        }
        let (url, server) = serve("200 OK", body, String::new(), None);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        assert!(
            client.read_home_layout(request).await.is_err(),
            "case {case}"
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn keep_all_collection_preserves_repeated_media_occurrences() {
    let request = request();
    let mut expected = wire(&request);
    let mut repeated = expected.rows[0].items[0].clone();
    repeated.reason = Some("Second ordered occurrence".into());
    expected.rows[0].items.push(repeated);
    let (url, server) =
        serve("200 OK", body(expected.clone()), String::new(), None);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let response = client.read_home_layout(request).await.unwrap();
    assert_eq!(
        serde_json::to_value(&response.wire).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(response.wire.rows[0].items.len(), 2);
    assert_eq!(
        response.wire.rows[0].items[0].media_id,
        response.wire.rows[0].items[1].media_id
    );
    assert_eq!(
        response.wire.rows[0].items[1].reason.as_deref(),
        Some("Second ordered occurrence")
    );
    server.join().unwrap();
}
