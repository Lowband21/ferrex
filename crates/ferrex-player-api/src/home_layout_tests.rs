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
        channels_config_v1: None,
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
            channels: None,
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

fn sources_v2_capability() -> HomeChannelsCapabilityV1 {
    HomeChannelsCapabilityV1 {
        version: 1,
        read_version: 2,
        layout_version: 2,
        summary_window_limit: 20,
    }
}
fn sources_v2_advertisement(request: &HomeLayoutReadRequest) -> HomeResponse {
    let mut response = wire(request);
    response.row_sources.as_mut().unwrap().channels =
        Some(sources_v2_capability());
    response
}
fn sources_v2_wire(request: &HomeLayoutReadRequest) -> HomeResponse {
    let mut response = sources_v2_advertisement(request);
    response.schema_version = 2;
    response.row_sources.as_mut().unwrap().max_rows =
        MAX_SOURCE_HOME_ROWS as u32;
    // KeepAll media occurrences remain ordered, independent of unique selected channel IDs.
    let repeated = response.rows[0].items[0].clone();
    response.rows[0].items.push(repeated);
    for position in 3..MAX_HOME_ROWS {
        let mut row = response.rows[1].clone();
        row.row_key = format!("source_fixture_{position}");
        row.position = position as u32;
        response.rows.push(row);
    }
    response.rows.push(HomeRow {
        row_key: CHANNELS_ROW.into(),
        kind: HomeRowKind::Channels,
        title: "Channels".into(),
        reason: None,
        collection_id: None,
        definition_revision: None,
        position: MAX_HOME_ROWS as u32,
        pinned: false,
        hidden: false,
        state: HomeRowState::Ready,
        items: vec![],
        evaluated_at: None,
        can_copy: false,
        unavailable_reason: None,
        source: Some(HomeRowSource::Channels {
            version: 1,
            channel_ids: (100..125).map(Uuid::from_u128).collect(),
        }),
    });
    response
}
fn sources_v2_server(
    replies: Vec<(Vec<u8>, bool)>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        for (body, v2) in replies {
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
                    other => panic!("negotiated Home read missing: {other:?}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.windows(4).any(|p| p == b"\r\n\r\n") {
                let mut buffer = [0; 1024];
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0 && bytes.len() + n < 8192);
                bytes.extend_from_slice(&buffer[..n]);
            }
            let request = String::from_utf8(bytes).unwrap();
            let suffix = if v2 { "&sources_version=2" } else { "" };
            assert!(request.starts_with(&format!("GET /api/v1/home?include_hidden=true&limit=20{suffix} HTTP/1.1\r\n")),"{request}");
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer captured\r\n")
            );
            assert!(!request.to_ascii_lowercase().contains("content-length:"));
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            let _ = socket.write_all(&body);
        }
        // Observe the listener after the response has had time to be admitted or rejected.
        // A third legacy GET would be an unauthorized automatic protocol downgrade.
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        while std::time::Instant::now() < deadline {
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "unexpected retry/downgrade"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    (url, thread)
}
#[tokio::test]
async fn sources_v2_explicit_get_admits_34_rows_25_channel_ids_and_preserves_occurrences()
 {
    let request = request();
    let expected = sources_v2_wire(&request);
    let (url, server) = sources_v2_server(vec![
        (body(sources_v2_advertisement(&request)), false),
        (body(expected.clone()), true),
    ]);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let advertisement = client.read_home_layout(request.clone()).await.unwrap();
    let negotiated = request.clone().with_sources_v2(&advertisement).unwrap();
    let response = client.read_home_layout(negotiated).await.unwrap();
    assert_eq!(
        serde_json::to_value(&response.wire).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(response.wire.rows.len(), 34);
    assert!(
        matches!(&response.wire.rows.last().unwrap().source,Some(HomeRowSource::Channels { channel_ids,.. }) if channel_ids.len()==25)
    );
    assert!(response.is_current(&request.authority));
    let mut changed = request.authority.clone();
    changed.policy_revision += 1;
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    changed.permitted_library_ids.clear();
    assert!(!response.is_current(&changed));
    client
        .set_token(Some(token(request.authority.account_id, "replacement")))
        .await;
    assert!(!response.is_current(&request.authority));
    assert!(
        request.with_sources_v2(&advertisement).is_err(),
        "capability proof cannot outlive its captured login"
    );
    server.join().unwrap();
}
#[tokio::test]
async fn sources_v2_unsupported_or_foreign_capability_never_enables_opt_in() {
    for case in 0..5 {
        let request = request();
        let mut advertised = sources_v2_advertisement(&request);
        match case {
            0 => advertised.row_sources.as_mut().unwrap().channels = None,
            1 => {
                advertised
                    .row_sources
                    .as_mut()
                    .unwrap()
                    .channels
                    .as_mut()
                    .unwrap()
                    .version = 9
            }
            2 => {
                advertised
                    .row_sources
                    .as_mut()
                    .unwrap()
                    .channels
                    .as_mut()
                    .unwrap()
                    .read_version = 3
            }
            3 => {
                advertised
                    .row_sources
                    .as_mut()
                    .unwrap()
                    .channels
                    .as_mut()
                    .unwrap()
                    .summary_window_limit = 21
            }
            _ => {}
        }
        let (url, server) = sources_v2_server(vec![(body(advertised), false)]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let response = client.read_home_layout(request.clone()).await.unwrap();
        let mut candidate = request;
        if case == 4 {
            candidate.authority.account_id = Uuid::new_v4();
        }
        assert!(candidate.with_sources_v2(&response).is_err(), "case {case}");
        server.join().unwrap();
    }
}
#[tokio::test]
async fn sources_v2_invalid_wire_or_downgrade_is_refused_without_legacy_retry()
{
    for case in 0..11 {
        let request = request();
        let mut response = sources_v2_wire(&request);
        let channel = response.rows.last_mut().unwrap();
        match case {
            0 => response.schema_version = 1,
            1 => channel.collection_id = Some(CollectionId(Uuid::new_v4())),
            2 => channel.can_copy = true,
            3 => channel.items.push(DiscoveryItem::new(
                MediaID::Movie(MovieID(Uuid::new_v4())),
                "counterfeit channel media",
            )),
            4 => {
                channel.source = Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![Uuid::from_u128(5); 2],
                })
            }
            5 => {
                channel.source = Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![Uuid::nil()],
                })
            }
            6 => {
                channel.source = Some(HomeRowSource::Channels {
                    version: 2,
                    channel_ids: vec![Uuid::new_v4()],
                })
            }
            7 => {
                channel.source = Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![],
                })
            }
            8 => response.row_sources.as_mut().unwrap().channels = None,
            9 => {
                let mut extra = response.rows[1].clone();
                extra.row_key = "excess_row".into();
                extra.position = 34;
                response.rows.push(extra);
            }
            _ => channel.kind = HomeRowKind::Collection,
        }
        let (url, server) = sources_v2_server(vec![
            (body(sources_v2_advertisement(&request)), false),
            (body(response), true),
        ]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let advertised =
            client.read_home_layout(request.clone()).await.unwrap();
        let negotiated = request.with_sources_v2(&advertised).unwrap();
        assert!(
            client.read_home_layout(negotiated).await.is_err(),
            "case {case}"
        );
        server.join().unwrap();
    }
}
#[tokio::test]
async fn sources_v2_hidden_empty_unavailable_are_distinct_from_media_row_counts()
 {
    for state in [
        HomeRowState::Hidden,
        HomeRowState::Empty,
        HomeRowState::Unavailable,
    ] {
        let request = request();
        let mut expected = sources_v2_wire(&request);
        let row = expected.rows.last_mut().unwrap();
        row.state = state;
        row.hidden = state == HomeRowState::Hidden;
        if state != HomeRowState::Hidden {
            row.source = Some(HomeRowSource::Channels {
                version: 1,
                channel_ids: vec![],
            });
        }
        let (url, server) = sources_v2_server(vec![
            (body(sources_v2_advertisement(&request)), false),
            (body(expected.clone()), true),
        ]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let advertisement =
            client.read_home_layout(request.clone()).await.unwrap();
        let response = client
            .read_home_layout(request.with_sources_v2(&advertisement).unwrap())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(response.wire).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn management_projection_complete_order_is_separate_from_display_and_requires_current_scope()
 {
    let request = request();
    let mut expected = sources_v2_wire(&request);
    let complete: Vec<_> = (100..130).rev().map(Uuid::from_u128).collect();
    if let Some(HomeRowSource::Channels { channel_ids, .. }) =
        &mut expected.rows.last_mut().unwrap().source
    {
        *channel_ids = complete
            .iter()
            .copied()
            .filter(|id| id.as_u128() < 125)
            .collect();
    }
    expected.channels_config_v1 = Some(HomeChannelsConfigStateV1::Configured {
        config: HomeChannelsConfigV1 {
            version: 1,
            channel_ids: complete.clone(),
        },
    });
    let (url, server) = sources_v2_server(vec![
        (body(sources_v2_advertisement(&request)), false),
        (body(expected), true),
    ]);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(request.authority.account_id, "captured")))
        .await;
    let advertised = client.read_home_layout(request.clone()).await.unwrap();
    let result = client
        .read_home_layout(request.clone().with_sources_v2(&advertised).unwrap())
        .await
        .unwrap();
    assert!(
        matches!(result.channels_config_for_editing(&request.authority),Some(HomeChannelsConfigStateV1::Configured {config}) if config.channel_ids==complete)
    );
    assert!(
        matches!(&result.wire.rows.last().unwrap().source,Some(HomeRowSource::Channels {channel_ids,..}) if channel_ids.len()==25)
    );
    let mut changed = request.authority.clone();
    changed.policy_revision += 1;
    assert!(result.channels_config_for_editing(&changed).is_none());
    client
        .set_token(Some(token(request.authority.account_id, "replacement")))
        .await;
    assert!(
        result
            .channels_config_for_editing(&request.authority)
            .is_none()
    );
    server.join().unwrap();
}
#[tokio::test]
async fn management_projection_absent_unknown_and_invalid_remain_readable_without_set_proof()
 {
    let id = Uuid::from_u128(100);
    let projections = vec![
        None,
        Some(serde_json::json!({"state":"future","label":"STALE_LABEL"})),
        Some(
            serde_json::json!({"state":"configured","config":{"version":2,"channel_ids":[id]}}),
        ),
        Some(
            serde_json::json!({"state":"configured","config":{"version":1,"channel_ids":[id,id]}}),
        ),
        Some(
            serde_json::json!({"state":"configured","config":{"version":1,"channel_ids":[Uuid::nil()]}}),
        ),
        Some(
            serde_json::json!({"state":"configured","config":{"version":1,"channel_ids":"invalid"}}),
        ),
        Some(serde_json::json!({"state":"not_configured"})),
        Some(
            serde_json::json!({"state":"configured","config":{"version":1,"channel_ids":[Uuid::from_u128(999)]}}),
        ),
        Some(
            serde_json::json!({"state":"configured","config":{"version":1,"channel_ids":(100..125).rev().map(Uuid::from_u128).collect::<Vec<_>>()}}),
        ),
    ];
    for projection in projections {
        let request = request();
        let mut legacy = serde_json::to_value(ApiResponse::success(
            sources_v2_advertisement(&request),
        ))
        .unwrap();
        let mut response = serde_json::to_value(ApiResponse::success(
            sources_v2_wire(&request),
        ))
        .unwrap();
        if let Some(projection) = projection {
            // A future descriptor on legacy reads must remain harmless as well.
            legacy["data"]["channels_config_v1"] = projection.clone();
            response["data"]["channels_config_v1"] = projection;
        }
        let (url, server) = sources_v2_server(vec![
            (serde_json::to_vec(&legacy).unwrap(), false),
            (serde_json::to_vec(&response).unwrap(), true),
        ]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let advertised =
            client.read_home_layout(request.clone()).await.unwrap();
        assert!(
            advertised
                .channels_config_for_editing(&request.authority)
                .is_none(),
            "legacy schema never grants source editing"
        );
        let result = client
            .read_home_layout(
                request.clone().with_sources_v2(&advertised).unwrap(),
            )
            .await
            .unwrap();
        assert!(result.is_current(&request.authority));
        assert!(
            result
                .channels_config_for_editing(&request.authority)
                .is_none()
        );
        assert!(
            !serde_json::to_string(&result.wire)
                .unwrap()
                .contains("STALE_LABEL")
        );
        server.join().unwrap();
    }
}
#[tokio::test]
async fn management_projection_not_configured_and_configured_empty_are_distinct()
 {
    for empty in [false, true] {
        let request = request();
        let mut expected = sources_v2_wire(&request);
        let management = if empty {
            let row = expected.rows.last_mut().unwrap();
            row.state = HomeRowState::Empty;
            row.source = Some(HomeRowSource::Channels {
                version: 1,
                channel_ids: vec![],
            });
            HomeChannelsConfigStateV1::Configured {
                config: HomeChannelsConfigV1 {
                    version: 1,
                    channel_ids: vec![],
                },
            }
        } else {
            expected.rows.pop();
            HomeChannelsConfigStateV1::NotConfigured
        };
        expected.channels_config_v1 = Some(management.clone());
        let (url, server) = sources_v2_server(vec![
            (body(sources_v2_advertisement(&request)), false),
            (body(expected), true),
        ]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let advertised =
            client.read_home_layout(request.clone()).await.unwrap();
        let result = client
            .read_home_layout(
                request.clone().with_sources_v2(&advertised).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            result.channels_config_for_editing(&request.authority),
            Some(&management)
        );
        server.join().unwrap();
    }
}
