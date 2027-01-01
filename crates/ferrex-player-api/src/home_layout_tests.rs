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
    HomeLayoutReadRequest::new(crate::testing::stubs::api::access_receipt(
        ContentAccessSnapshot {
            account_id: Uuid::from_u128(1),
            server_id: Uuid::from_u128(2),
            policy_revision: 3,
            corpus_revision: 4,
            permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        },
    ))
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
#[test]
fn mixed_collection_keeps_occurrences_and_rejects_unbound_cards() {
    use ferrex_core::api::types::catalog::{ItemId, ItemRef, Summary};
    let read = request();
    let mut row = wire(&read).rows.remove(0);
    let summary = Summary {
        target: ItemRef {
            library: LibraryId(Uuid::from_u128(5)),
            item: ItemId::generate(),
        },
        kind: "music.release".into(),
        title: "Album".into(),
        available: true,
        revision: 8,
        cover_revision: Some(3),
        byline: None,
        gap_from: None,
    };
    if let Some(HomeRowSource::Collection { catalog, .. }) = &mut row.source {
        for position in [0, 2] {
            catalog.push(HomeCatalogEntry {
                position,
                summary: summary.clone(),
            });
        }
    }
    assert_eq!(row.displayed_len(), 3);
    assert!(row.valid_catalog(3));
    assert!(!row.valid_catalog(2));
    assert_eq!(row.slot(0), Some(HomeSlot::Catalog(0)));
    assert_eq!(row.slot(1), Some(HomeSlot::Video(0)));
    assert_eq!(row.slot(2), Some(HomeSlot::Catalog(1)));
    assert_eq!(row.slot(3), None);
    let roundtrip: HomeRow =
        serde_json::from_value(serde_json::to_value(&row).unwrap()).unwrap();
    assert!(roundtrip.valid_catalog(3));
    row.definition_revision = Some("11".into());
    assert!(!row.valid_catalog(3));
    row.definition_revision = Some("12".into());
    if let Some(HomeRowSource::Collection { catalog, .. }) = &mut row.source {
        catalog[1].position = 0;
    }
    assert!(!row.valid_catalog(3));
}

fn wire(request: &HomeLayoutReadRequest) -> HomeResponse {
    let collection_id = CollectionId(Uuid::from_u128(6));
    let now = chrono::Utc::now();
    HomeResponse {
        channels_config_v1: None,
        continue_channel_ids: vec![],
        channel_slots: vec![],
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
                    catalog: Vec::new(),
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
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.policy_revision += 1
    });
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.account_id = Uuid::new_v4()
    });
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.permitted_library_ids.clear()
    });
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
    crate::testing::stubs::api::edit_receipt(&mut bad.authority, |a| {
        a.account_id = Uuid::new_v4()
    });
    assert!(client.read_home_layout(bad).await.is_err());
    let mut bad = request.clone();
    bad.limit = HOME_LAYOUT_MAX_LIMIT + 1;
    assert!(client.read_home_layout(bad).await.is_err());
    let mut bad = request;
    crate::testing::stubs::api::edit_receipt(&mut bad.authority, |a| {
        a.expires_at = chrono::Utc::now()
    });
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
    home_sequence_server(
        replies
            .into_iter()
            .map(|(body, v2)| {
                (
                    body,
                    format!(
                        "/api/v1/home?include_hidden=true&limit=20{}",
                        if v2 { "&sources_version=2" } else { "" }
                    ),
                )
            })
            .collect(),
    )
}
fn home_sequence_server(
    replies: Vec<(Vec<u8>, String)>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let mut verifying_login = true;
        for (body, path) in replies {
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
            assert!(
                request.starts_with(&format!("GET {path} HTTP/1.1\r\n")),
                "{request}"
            );
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer captured\r\n")
            );
            assert!(!request.to_ascii_lowercase().contains("content-length:"));
            if path == crate::content_access::CONTENT_ACCESS_PATH {
                let lower = request.to_ascii_lowercase();
                assert_eq!(
                    lower.contains("ferrex-first-home-v1: 1\r\n"),
                    verifying_login
                );
                verifying_login = false;
                assert!(lower.contains("x-ferrex-content-lease: 2\r\n"));
            }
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
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.policy_revision += 1
    });
    assert!(!response.is_current(&changed));
    let mut changed = request.authority.clone();
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.permitted_library_ids.clear()
    });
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
            crate::testing::stubs::api::edit_receipt(
                &mut candidate.authority,
                |a| a.account_id = Uuid::new_v4(),
            );
        }
        assert!(candidate.with_sources_v2(&response).is_err(), "case {case}");
        server.join().unwrap();
    }
}
#[tokio::test]
async fn sources_v2_invalid_wire_or_downgrade_is_refused_without_legacy_retry()
{
    for case in 0..14 {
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
            10 => channel.kind = HomeRowKind::Collection,
            11 => response.continue_channel_ids = vec![Uuid::nil()],
            12 => response.continue_channel_ids = vec![Uuid::from_u128(1); 2],
            _ => {
                response.continue_channel_ids =
                    (1..=11).map(Uuid::from_u128).collect()
            }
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
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.policy_revision += 1
    });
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

// Real HTTP assertions exercise dispatch/receipt boundaries rather than mirroring helpers.
struct HomeWriteStep {
    target: String,
    bearer: &'static str,
    body: Vec<u8>,
    status: u16,
    reply: Option<Vec<u8>>,
}
fn home_write_server(
    steps: Vec<HomeWriteStep>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        for step in steps {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    other => panic!(
                        "expected Home request {}: {other:?}",
                        step.target
                    ),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let header_end = loop {
                if let Some(i) = bytes.windows(4).position(|p| p == b"\r\n\r\n")
                {
                    break i + 4;
                }
                let mut buf = [0; 1024];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0 && bytes.len() + n < 40 * 1024);
                bytes.extend_from_slice(&buf[..n]);
            };
            let headers =
                String::from_utf8(bytes[..header_end].to_vec()).unwrap();
            assert!(
                headers.starts_with(&format!("{} HTTP/1.1\r\n", step.target)),
                "{headers}"
            );
            let lower = headers.to_ascii_lowercase();
            assert!(lower.contains(&format!(
                "authorization: bearer {}\r\n",
                step.bearer
            )));
            let length: usize = lower
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse()
                .unwrap();
            while bytes.len() - header_end < length {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
            }
            assert_eq!(&bytes[header_end..], step.body);
            if let Some(reply) = step.reply {
                write!(socket,"HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",step.status,reply.len()).unwrap();
                let _ = socket.write_all(&reply);
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        while std::time::Instant::now() < deadline {
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "unexpected automatic retry/downgrade or refused dispatch"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    (url, thread)
}
fn home_get(
    wire: HomeResponse,
    v2: bool,
    bearer: &'static str,
) -> HomeWriteStep {
    HomeWriteStep {
        target: format!(
            "GET /api/v1/home?include_hidden=true&limit=20{}",
            if v2 { "&sources_version=2" } else { "" }
        ),
        bearer,
        body: vec![],
        status: 200,
        reply: Some(body(wire)),
    }
}
fn home_put(
    request: &HomeLayoutRequestV2,
    bearer: &'static str,
    status: u16,
    reply: Option<Vec<u8>>,
) -> HomeWriteStep {
    HomeWriteStep {
        target: "PUT /api/v1/home/layout".into(),
        bearer,
        body: serde_json::to_vec(request).unwrap(),
        status,
        reply,
    }
}
fn write_command(
    wire: &HomeResponse,
    channels: HomeChannelsChangeV1,
) -> HomeLayoutRequestV2 {
    HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::from_u128(900),
        expected_revision: wire.layout_revision,
        expected_catalog_revision: wire.catalog_revision.clone(),
        rows: wire
            .rows
            .iter()
            .map(|r| HomePreference {
                row_key: r.row_key.clone(),
                hidden: r.hidden,
                pinned: r.pinned,
                position: r.position,
            })
            .collect(),
        suggestion_action: None,
        channels,
    }
}
fn write_ack(request: &HomeLayoutRequestV2) -> HomeLayoutResponse {
    HomeLayoutResponse {
        schema_version: 2,
        layout_revision: request.expected_revision + 1,
        catalog_revision: "new-catalog".into(),
        rows: request.rows.clone(),
        receipt: HomeLayoutReceipt {
            mutation_id: request.mutation_id,
            revision: request.expected_revision + 1,
            catalog_revision: "new-catalog".into(),
        },
        replayed: false,
        suggestion_enrollment: None,
        channels_config_v1: Some(HomeChannelsConfigStateV1::Unsupported),
    }
}
fn ack_body(wire: HomeLayoutResponse) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(wire)).unwrap()
}
fn managed_wire(read: &HomeLayoutReadRequest) -> HomeResponse {
    let mut wire = sources_v2_wire(read);
    wire.channels_config_v1 = Some(HomeChannelsConfigStateV1::Configured {
        config: HomeChannelsConfigV1 {
            version: 1,
            channel_ids: (100..126).map(Uuid::from_u128).collect(),
        },
    });
    wire
}
async fn captured_write_read(
    client: &ApiClient,
    request: &HomeLayoutReadRequest,
) -> HomeLayoutReadResponse {
    let legacy = client.read_home_layout(request.clone()).await.unwrap();
    client
        .read_home_layout(request.clone().with_sources_v2(&legacy).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn home_write_trait_exact_set_preserves_unavailable_ids_and_current_guard()
 {
    use crate::{
        adapters::api_client_adapter::ApiClientAdapter,
        services::api::ApiService,
    };
    use std::sync::Arc;
    let read = request();
    let expected = managed_wire(&read);
    // Twenty is a summary window; full Set preserves the undisclosed saved ID125.
    let command = write_command(
        &expected,
        HomeChannelsChangeV1::Set {
            channel_ids: (100..126).map(Uuid::from_u128).collect(),
        },
    );
    let (url, server) = home_write_server(vec![
        home_get(sources_v2_advertisement(&read), false, "captured"),
        home_get(expected, true, "captured"),
        home_put(
            &command,
            "captured",
            200,
            Some(ack_body(write_ack(&command))),
        ),
    ]);
    let client = Arc::new(ApiClient::new(url));
    client
        .set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    let current = captured_write_read(&client, &read).await;
    let service: &dyn ApiService = &ApiClientAdapter::new(client.clone());
    let prepared = service
        .prepare_home_layout_v2(&current, command.clone())
        .unwrap();
    assert_eq!(prepared.mutation_id(), command.mutation_id);
    let stored = prepared.stored_intent();
    assert!(!format!("{prepared:?} {stored:?}").contains("channel_ids"));
    assert!(!serde_json::to_string(&stored).unwrap().contains("captured"));
    let response = service.submit_home_layout_v2(prepared).await.unwrap();
    assert!(response.is_current(&read.authority));
    let mut changed = read.authority.clone();
    crate::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.policy_revision += 1
    });
    assert!(!response.is_current(&changed));
    client.retire_endpoint();
    assert!(!response.is_current(&read.authority));
    server.join().unwrap();
}

#[tokio::test]
async fn home_write_original_recovers_after_process_replacement_without_set_metadata()
 {
    use crate::channels::PersonalDelivery;
    let read = request();
    let expected = managed_wire(&read);
    let command = write_command(
        &expected,
        HomeChannelsChangeV1::Set {
            channel_ids: (100..126).map(Uuid::from_u128).collect(),
        },
    );
    let mut replay = write_ack(&command);
    replay.replayed = true;
    replay.layout_revision += 5;
    replay.catalog_revision = "later-catalog".into();
    replay.rows.reverse();
    // A replay carries current data, not necessarily the old submitted selection.
    replay.rows.retain(|r| r.row_key != CHANNELS_ROW);
    for (i, row) in replay.rows.iter_mut().enumerate() {
        row.position = i as u32;
    }
    let (url, server) = home_write_server(vec![
        home_get(sources_v2_advertisement(&read), false, "captured"),
        home_get(expected, true, "captured"),
        home_put(&command, "captured", 200, None),
        home_get(wire(&read), false, "restored"),
        home_put(
            &command,
            "restored",
            409,
            Some(
                br#"{"error":{"message":"home_layout_conflict","status":409}}"#
                    .to_vec(),
            ),
        ),
        home_put(&command, "restored", 200, Some(ack_body(replay))),
    ]);
    let old = ApiClient::new(url.clone());
    old.set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    let current = captured_write_read(&old, &read).await;
    let prepared = old
        .prepare_home_layout_v2(&current, command.clone())
        .unwrap();
    let original_error = old
        .submit_home_layout_v2(prepared.clone())
        .await
        .unwrap_err();
    assert_eq!(original_error.delivery, PersonalDelivery::Uncertain);
    old.retire_endpoint();
    // Export after retirement, serialize as caller pending state, then discard all old handles.
    let saved = serde_json::to_vec(&prepared.stored_intent()).unwrap();
    assert_eq!(
        old.submit_home_layout_v2(prepared)
            .await
            .unwrap_err()
            .delivery,
        PersonalDelivery::NotDispatched
    );
    drop(current);
    drop(old);
    let stored: StoredHomeLayoutV2 = serde_json::from_slice(&saved).unwrap();
    let fresh = ApiClient::new(url);
    fresh
        .set_token(Some(token(read.authority.account_id, "restored")))
        .await;
    let identity = fresh.read_home_layout(read.clone()).await.unwrap();
    assert!(
        identity
            .channels_config_for_editing(&read.authority)
            .is_none()
    );
    let recovered = fresh.restore_home_layout_v2(&identity, &stored).unwrap();
    let later_error = fresh
        .submit_home_layout_v2(recovered.clone())
        .await
        .unwrap_err();
    assert_eq!(
        later_error.delivery,
        PersonalDelivery::Uncertain,
        "generic409 cannot settle the earlier uncertain command"
    );
    let ack = fresh.submit_home_layout_v2(recovered).await.unwrap();
    assert!(ack.wire.replayed);
    assert_eq!(ack.wire.receipt.mutation_id, command.mutation_id);
    assert!(ack.is_current(&read.authority));
    assert_eq!(serde_json::to_vec(&stored).unwrap(), saved);
    server.join().unwrap();
}

#[tokio::test]
async fn home_write_fresh_admission_preserves_complete_rows_and_private_proof()
{
    use crate::channels::PersonalDelivery;
    let read = request();
    let expected = managed_wire(&read);
    let command = write_command(&expected, HomeChannelsChangeV1::Keep);
    let (url, server) = home_write_server(vec![
        home_get(sources_v2_advertisement(&read), false, "captured"),
        home_get(expected, true, "captured"),
    ]);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    let mut current = captured_write_read(&client, &read).await;
    for case in 0..10 {
        let mut bad = command.clone();
        match case {
            0 => bad.schema_version = 1,
            1 => bad.mutation_id = Uuid::nil(),
            2 => bad.expected_revision += 1,
            3 => bad.expected_catalog_revision = "another".into(),
            4 => {
                bad.rows.pop();
            }
            5 => bad.rows[1].position = bad.rows[0].position,
            6 => bad.rows[1].row_key = bad.rows[0].row_key.clone(),
            7 => {
                bad.channels = HomeChannelsChangeV1::Set {
                    channel_ids: vec![Uuid::nil()],
                }
            }
            8 => {
                bad.channels = HomeChannelsChangeV1::Set {
                    channel_ids: vec![Uuid::from_u128(100); 2],
                }
            }
            _ => {
                bad.channels = HomeChannelsChangeV1::Set {
                    channel_ids: (1000..2500).map(Uuid::from_u128).collect(),
                }
            }
        }
        assert_eq!(
            client
                .prepare_home_layout_v2(&current, bad)
                .unwrap_err()
                .delivery,
            PersonalDelivery::NotDispatched,
            "case {case}"
        );
    }
    let mut remove = command.clone();
    remove.channels = HomeChannelsChangeV1::Remove;
    assert!(
        client
            .prepare_home_layout_v2(&current, remove.clone())
            .is_err()
    );
    remove.rows.retain(|r| r.row_key != CHANNELS_ROW);
    assert!(client.prepare_home_layout_v2(&current, remove).is_ok());
    // Public data edits cannot grant fresh revision/key authority.
    current.wire.layout_revision += 1;
    current.wire.rows.pop();
    assert!(
        client
            .prepare_home_layout_v2(&current, command.clone())
            .is_ok()
    );
    let fabricated = write_command(&current.wire, HomeChannelsChangeV1::Keep);
    assert!(client.prepare_home_layout_v2(&current, fabricated).is_err());
    let prepared = client
        .prepare_home_layout_v2(&current, command.clone())
        .unwrap();
    let pending = client.submit_home_layout_v2(prepared.clone());
    let place = client.change_home_source(
        &current,
        HomeSourceAction::Place {
            id: CollectionId::new(),
            index: 1,
            mutation: Uuid::now_v7(),
        },
    );
    client
        .set_token(Some(token(Uuid::from_u128(77), "foreign")))
        .await;
    assert_eq!(
        pending.await.unwrap_err().delivery,
        PersonalDelivery::NotDispatched
    );
    assert_eq!(
        place.await.unwrap_err().delivery,
        PersonalDelivery::NotDispatched
    );
    assert!(client.prepare_home_layout_v2(&current, command).is_err());
    assert!(
        client
            .restore_home_layout_v2(&current, &prepared.stored_intent())
            .is_err()
    );
    server.join().unwrap();
}

#[tokio::test]
async fn home_write_bad_ack_or_http_failure_remains_uncertain_without_internal_retry()
 {
    use crate::channels::PersonalDelivery;
    let read = request();
    let expected = managed_wire(&read);
    let command = write_command(&expected, HomeChannelsChangeV1::Keep);
    let mut steps = vec![
        home_get(sources_v2_advertisement(&read), false, "captured"),
        home_get(expected, true, "captured"),
    ];
    for case in 0..8 {
        let mut ack = write_ack(&command);
        match case {
            0 => ack.receipt.mutation_id = Uuid::from_u128(901),
            1 => ack.receipt.revision += 1,
            2 => ack.schema_version = 1,
            3 => ack.rows[1].position = ack.rows[0].position,
            4 => ack.layout_revision += 1,
            5 => ack.catalog_revision = "wrong-fresh-catalog".into(),
            _ => {}
        }
        steps.push(home_put(
            &command,
            "captured",
            if case == 7 { 401 } else { 200 },
            Some(if case == 6 {
                vec![b'x'; HOME_LAYOUT_MAX_RESPONSE_BYTES + 1]
            } else {
                ack_body(ack)
            }),
        ));
    }
    let (url, server) = home_write_server(steps);
    let client = ApiClient::new(url);
    client
        .set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    let current = captured_write_read(&client, &read).await;
    let prepared = client.prepare_home_layout_v2(&current, command).unwrap();
    for case in 0..8 {
        assert_eq!(
            client
                .submit_home_layout_v2(prepared.clone())
                .await
                .unwrap_err()
                .delivery,
            PersonalDelivery::Uncertain,
            "case {case}"
        );
    }
    server.join().unwrap();
}

#[tokio::test]
async fn home_write_restore_refuses_foreign_scope_corruption_and_stale_identity()
 {
    use crate::channels::PersonalDelivery;
    let read = request();
    let expected = managed_wire(&read);
    let command = write_command(&expected, HomeChannelsChangeV1::Keep);
    let mut foreign_read = read.clone();
    crate::testing::stubs::api::edit_receipt(
        &mut foreign_read.authority,
        |a| a.account_id = Uuid::from_u128(77),
    );
    let (url, server) = home_write_server(vec![
        home_get(sources_v2_advertisement(&read), false, "captured"),
        home_get(expected, true, "captured"),
        home_get(wire(&foreign_read), false, "foreign"),
    ]);
    let client = ApiClient::new(url.clone());
    client
        .set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    let mut current = captured_write_read(&client, &read).await;
    let prepared = client.prepare_home_layout_v2(&current, command).unwrap();
    let stored = prepared.stored_intent();
    let saved = serde_json::to_value(&stored).unwrap();
    for case in 0..9 {
        let mut corrupt = saved.clone();
        match case {
            0 => corrupt["version"] = 2.into(),
            1 => corrupt["origin"] = "https://another.invalid".into(),
            2 => corrupt["server_id"] = Uuid::from_u128(70).to_string().into(),
            3 => corrupt["account_id"] = Uuid::from_u128(71).to_string().into(),
            4 => {
                corrupt["body"] =
                    format!("{} ", corrupt["body"].as_str().unwrap()).into()
            }
            5 => corrupt["body"] = "x".repeat(32 * 1024 + 1).into(),
            _ => {
                let mut body: serde_json::Value =
                    serde_json::from_str(corrupt["body"].as_str().unwrap())
                        .unwrap();
                match case {
                    6 => body["unknown"] = true.into(),
                    7 => body["mutation_id"] = Uuid::nil().to_string().into(),
                    _ => body["expected_revision"] = (-1).into(),
                };
                corrupt["body"] = serde_json::to_string(&body).unwrap().into();
            }
        }
        let corrupt: StoredHomeLayoutV2 =
            serde_json::from_value(corrupt).unwrap();
        assert_eq!(
            client
                .restore_home_layout_v2(&current, &corrupt)
                .unwrap_err()
                .delivery,
            PersonalDelivery::NotDispatched,
            "case {case}"
        );
    }
    let unbound = ApiClient::new(url.clone());
    unbound
        .set_token(Some(token(read.authority.account_id, "captured")))
        .await;
    assert!(
        unbound
            .prepare_home_layout_v2(
                &current,
                write_command(&current.wire, HomeChannelsChangeV1::Keep)
            )
            .is_err()
    );
    assert!(unbound.restore_home_layout_v2(&current, &stored).is_err());
    assert_eq!(
        unbound
            .submit_home_layout_v2(prepared)
            .await
            .unwrap_err()
            .delivery,
        PersonalDelivery::NotDispatched
    );
    crate::testing::stubs::api::edit_receipt(&mut current.authority, |a| {
        a.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1)
    });
    assert!(client.restore_home_layout_v2(&current, &stored).is_err());
    client.retire_endpoint();
    let foreign = ApiClient::new(url);
    foreign
        .set_token(Some(token(foreign_read.authority.account_id, "foreign")))
        .await;
    let foreign_identity =
        foreign.read_home_layout(foreign_read).await.unwrap();
    assert!(
        foreign
            .restore_home_layout_v2(&foreign_identity, &stored)
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        saved,
        "refusal must not rewrite/delete retained intent"
    );
    server.join().unwrap();
}

#[tokio::test]
async fn home_write_keep_without_management_and_complete_fresh_set_admission() {
    let read = request();
    // Unsupported/absent management permits unrelated Keep, never Set. A public
    // wire edit cannot manufacture support; partial reads cannot imply completeness.
    for case in 0..5 {
        let mut expected = managed_wire(&read);
        let mut partial = read.clone();
        match case {
            0 => expected.channels_config_v1 = None,
            1 => {
                expected.channels_config_v1 =
                    Some(HomeChannelsConfigStateV1::Unsupported)
            }
            2 => {
                expected.rows.retain(|r| r.row_key != CHANNELS_ROW);
                expected.channels_config_v1 =
                    Some(HomeChannelsConfigStateV1::NotConfigured);
            }
            3 => {
                let row = expected
                    .rows
                    .iter_mut()
                    .find(|r| r.row_key == CHANNELS_ROW)
                    .unwrap();
                row.source = Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![],
                });
                row.state = HomeRowState::Empty;
                expected.channels_config_v1 =
                    Some(HomeChannelsConfigStateV1::Configured {
                        config: HomeChannelsConfigV1 {
                            version: 1,
                            channel_ids: vec![],
                        },
                    });
            }
            _ => {
                partial.include_hidden = false;
                expected.rows.retain(|r| !r.hidden);
            }
        }
        let mut get = home_get(expected.clone(), true, "captured");
        if case == 4 {
            get.target = get
                .target
                .replace("include_hidden=true", "include_hidden=false");
        }
        let (url, server) = home_write_server(vec![
            home_get(sources_v2_advertisement(&read), false, "captured"),
            get,
        ]);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(read.authority.account_id, "captured")))
            .await;
        let legacy = client.read_home_layout(read.clone()).await.unwrap();
        let mut current = client
            .read_home_layout(partial.with_sources_v2(&legacy).unwrap())
            .await
            .unwrap();
        let keep = write_command(&expected, HomeChannelsChangeV1::Keep);
        assert_eq!(
            client
                .prepare_home_layout_v2(&current, keep.clone())
                .is_ok(),
            case != 4
        );
        current.wire.channels_config_v1 =
            Some(HomeChannelsConfigStateV1::Configured {
                config: HomeChannelsConfigV1 {
                    version: 1,
                    channel_ids: (100..126).map(Uuid::from_u128).collect(),
                },
            });
        let mut set = keep;
        set.channels = HomeChannelsChangeV1::Set {
            channel_ids: vec![],
        };
        if case == 2 {
            set.rows.push(HomePreference {
                row_key: CHANNELS_ROW.into(),
                hidden: false,
                pinned: false,
                position: set.rows.len() as u32,
            });
        }
        assert_eq!(
            client.prepare_home_layout_v2(&current, set.clone()).is_ok(),
            case == 3,
            "empty selection case {case}"
        );
        set.channels = HomeChannelsChangeV1::Set {
            channel_ids: vec![Uuid::from_u128(126)],
        };
        assert_eq!(
            client.prepare_home_layout_v2(&current, set).is_ok(),
            case == 2 || case == 3,
            "nonempty selection case {case}"
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn native_capabilities_choose_one_home_evaluation_for_new_and_legacy_servers()
 {
    for (source_aware, channel_resume_version) in [
        (false, None),
        (true, None),
        (true, Some(1)),
        (true, Some(99)),
    ] {
        let request = request().negotiate_sources();
        let capabilities = serde_json::json!({ "status": "success", "data": {
            "schema_version": 1, "server_id": request.authority.server_id,
            "home": { "version": 1, "channel_resume_version": channel_resume_version, "row_sources": source_aware.then(|| ferrex_core::domain::home::source_support(true)) }
        }});
        let mut expected = if source_aware {
            sources_v2_wire(&request)
        } else {
            wire(&request)
        };
        if channel_resume_version == Some(1) {
            expected.continue_channel_ids = vec![Uuid::from_u128(919)];
        }
        let home_path = format!(
            "/api/v1/home?include_hidden=true&limit=20{}",
            if !source_aware {
                ""
            } else if channel_resume_version == Some(1) {
                "&sources_version=2&channel_resume_version=1"
            } else {
                "&sources_version=2"
            }
        );
        let mut replies = vec![
            (
                serde_json::to_vec(&capabilities).unwrap(),
                "/api/v1/native-capabilities".into(),
            ),
            (body(expected.clone()), home_path.clone()),
        ];
        if channel_resume_version == Some(1) {
            replies.push((body(expected.clone()), home_path));
        }
        let (url, server) = home_sequence_server(replies);
        let client = ApiClient::new(url);
        client
            .set_token(Some(token(request.authority.account_id, "captured")))
            .await;
        let retained = HomeLayoutReadRequest::new(request.authority.clone());
        let response = client.read_home_layout(request).await.unwrap();
        if channel_resume_version == Some(1) {
            let refreshed = client
                .read_home_layout(retained.with_sources_v2(&response).unwrap())
                .await
                .unwrap();
            assert_eq!(
                refreshed.wire.continue_channel_ids,
                expected.continue_channel_ids
            );
        }
        assert_eq!(response.wire.schema_version, expected.schema_version);
        assert_eq!(
            response.wire.continue_channel_ids,
            expected.continue_channel_ids
        );
        assert_eq!(
            serde_json::to_value(response.wire.rows).unwrap(),
            serde_json::to_value(expected.rows).unwrap()
        );
        server.join().unwrap();
    }
}

/// Negotiate through real verification and Home requests. Only publication
/// of the exact accepted receipt can enable the single-use shortcut.
#[tokio::test]
async fn first_home_offer_requires_a_published_match_and_is_consumed_once() {
    const NONCE: &str = "0123456789abcdef0123456789abcdef";
    const RENEW: &str = "fedcba9876543210fedcba9876543210";
    for case in [
        "match",
        "legacy",
        "unknown",
        "malformed",
        "wrong_echo",
        "unpublished",
        "replaced",
        "new_login",
        "withdrawn",
        "restored",
        "no_lease",
        "future_resume",
    ] {
        let mut read = request().negotiate_sources();
        let mut access = serde_json::json!({
            "status":"success","data":read.authority.snapshot(),
            "lease":{"version":2,"request_nonce":NONCE,"server_now":read.authority.verified_at},
            "first_home_v1":{"version":1,"channel_resume_version":1,"row_sources":ferrex_core::domain::home::source_support(true)}
        });
        match case {
            "legacy" => {
                access.as_object_mut().unwrap().remove("first_home_v1");
            }
            "no_lease" => {
                access.as_object_mut().unwrap().remove("lease");
            }
            "future_resume" => {
                access["first_home_v1"]["channel_resume_version"] = 2.into()
            }
            "unknown" => access["first_home_v1"]["version"] = 88.into(),
            "malformed" => {
                access["first_home_v1"]["row_sources"] = false.into()
            }
            "wrong_echo" => {
                access["lease"]["request_nonce"] =
                    "1123456789abcdef0123456789abcdef".into()
            }
            _ => {}
        }
        let account = read.authority.account_id;
        let mut replies = vec![(
            serde_json::to_vec(&access).unwrap(),
            crate::content_access::CONTENT_ACCESS_PATH.into(),
        )];
        if case == "match" {
            let url = concat!(
                "/api/v1/home?include_hidden=true&limit=20",
                "&sources_version=2&channel_resume_version=1"
            );
            replies.push((body(sources_v2_wire(&read)), url.into()));
            // The next periodic verification must not request the offer
            // again, or trust a server that sends it anyway.
            let mut unsolicited = access.clone();
            unsolicited["lease"]["request_nonce"] = RENEW.into();
            replies.push((
                serde_json::to_vec(&unsolicited).unwrap(),
                crate::content_access::CONTENT_ACCESS_PATH.into(),
            ));
        }
        if case == "replaced" {
            let mut snapshot = read.authority.snapshot().clone();
            snapshot.policy_revision += 1;
            read.authority =
                crate::testing::stubs::api::access_receipt(snapshot);
        }
        let legacy = serde_json::json!({
            "status":"success",
            "data":{"schema_version":1, "server_id":read.authority.server_id, "home":{"version":1}}
        });
        replies.push((
            serde_json::to_vec(&legacy).unwrap(),
            "/api/v1/native-capabilities".into(),
        ));
        let mut fallback = wire(&read);
        fallback.authority.policy_revision = read.authority.policy_revision;
        replies.push((
            body(fallback),
            "/api/v1/home?include_hidden=true&limit=20".into(),
        ));
        let (url, server) = home_sequence_server(replies);
        let client = ApiClient::new(url);
        client.set_token(Some(token(account, "captured"))).await;
        let reply = client
            .verify_content_access(NONCE.to_owned())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(reply.snapshot).unwrap(),
            access["data"]
        );
        if case == "new_login" {
            client.set_token(Some(token(account, "captured"))).await;
        }
        if case == "withdrawn" {
            client.publish_content_access(None);
        }
        if case == "restored" {
            let mut changed = read.authority.snapshot().clone();
            changed.corpus_revision += 1;
            client.publish_content_access(Some(
                crate::testing::stubs::api::access_receipt(changed),
            ));
        }
        if case != "unpublished" {
            client.publish_content_access(Some(read.authority.clone()));
        }
        if case == "match" {
            let current = client.read_home_layout(read.clone()).await.unwrap();
            assert_eq!(current.wire.schema_version, 2);
            client
                .verify_content_access(RENEW.to_owned())
                .await
                .unwrap();
        }
        let reply = client
            .read_home_layout(read)
            .await
            .unwrap_or_else(|_| panic!("ordinary read after {case}"));
        assert_eq!(reply.wire.schema_version, 1);
        server.join().unwrap();
    }
}
