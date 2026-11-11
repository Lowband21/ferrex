use super::*;
use ferrex_core::domain::content_access::ContentAccessSnapshot;
use ferrex_core::{
    api::types::{
        ApiResponse,
        discovery::{DiscoveryWatchState, DiscoveryWatchSummary},
    },
    player_prelude::{AuthToken, EpisodeID, LibraryId, MovieID, SeriesID},
};
use std::io::{Read, Write};
use uuid::Uuid;

fn request() -> HomeRowsRequest {
    let now = chrono::Utc::now();
    let authority = ContentAccessSnapshot {
        account_id: Uuid::from_u128(1),
        server_id: Uuid::from_u128(2),
        policy_revision: 3,
        corpus_revision: 4,
        permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    HomeRowsRequest {
        wire: ReadHomeRowsRequest {
            schema_version: HOME_ROWS_VERSION,
            request_id: Uuid::new_v4(),
            expected: Some(AllLibraryIndexStamp {
                account_id: authority.account_id,
                server_id: authority.server_id,
                policy_revision: 3,
                corpus_revision: 4,
                catalog_sequence: 7,
                watch_sequence: 8,
            }),
            windows: vec![HomeRowWindowRequest {
                row_key: HomeRowKey::ContinueWatching,
                query: None,
                start: 0,
                limit: 2,
            }],
        },
        authority: crate::testing::stubs::api::access_receipt(authority),
    }
}
fn response(request: &HomeRowsRequest) -> HomeRowsResponse {
    let library_id = request.authority.permitted_library_ids[0];
    let shared = Uuid::from_u128(6);
    let members = [
        MediaID::Movie(MovieID(shared)),
        MediaID::Series(SeriesID(shared)),
    ]
    .into_iter()
    .map(|media_id| HomeRowMember {
        media_id,
        library_id,
        summary: None,
        watch: Some(DiscoveryWatchSummary {
            state: DiscoveryWatchState::InProgress,
            progress: Some(0.5),
            position_seconds: Some(50.0),
            duration_seconds: Some(100.0),
            last_watched_epoch_seconds: None,
        }),
        playback: Some(HomeRowPlaybackTarget {
            media_id: match media_id {
                MediaID::Series(_) => {
                    MediaID::Episode(EpisodeID(Uuid::from_u128(9)))
                }
                _ => media_id,
            },
            library_id,
            parent_series_id: match media_id {
                MediaID::Series(id) => Some(id),
                _ => None,
            },
            hint: DiscoveryPlaybackHint::Resume,
            resume_position_seconds: Some(50.0),
        }),
    })
    .collect();
    HomeRowsResponse {
        session_fence: None,
        wire: ReadHomeRowsResponse {
            schema_version: HOME_ROWS_VERSION,
            request_id: request.wire.request_id,
            stamp: request.wire.expected.clone().unwrap(),
            windows: vec![HomeRowWindowResponse {
                row_key: HomeRowKey::ContinueWatching,
                normalized_query: None,
                query_hash: "continue-order-1".into(),
                ordering_profile: HomeRowOrderingProfile::ContinueActivity,
                order_revision: HOME_ROWS_ORDER_REVISION,
                total: Some(2),
                start: 0,
                state: HomeRowWindowState::Ready,
                members,
                error: None,
            }],
        },
    }
}
fn token(value: &str) -> AuthToken {
    AuthToken {
        access_token: value.into(),
        refresh_token: "fixture".into(),
        expires_in: 900,
        session_id: None,
        device_session_id: None,
        user_id: None,
        scope: Default::default(),
    }
}
#[test]
fn continue_admission_keeps_typed_collisions_and_exact_episode_parent() {
    let request = request();
    let good = response(&request);
    request.validate_response(&good).unwrap();
    let mut bad = good.clone();
    bad.wire.windows[0].members[1]
        .playback
        .as_mut()
        .unwrap()
        .parent_series_id = Some(SeriesID(Uuid::from_u128(100)));
    assert!(request.validate_response(&bad).is_err());
    let mut bad = good.clone();
    bad.wire.windows[0].members[1]
        .playback
        .as_mut()
        .unwrap()
        .library_id = LibraryId(Uuid::from_u128(100));
    assert!(request.validate_response(&bad).is_err());
    let mut bad = good.clone();
    bad.wire.windows[0].members[0]
        .playback
        .as_mut()
        .unwrap()
        .resume_position_seconds = None;
    assert!(request.validate_response(&bad).is_err());
    let mut bad = good.clone();
    bad.wire.windows[0].members[0].watch = None;
    assert!(request.validate_response(&bad).is_err());
    let mut bad = good.clone();
    bad.wire.stamp.watch_sequence += 1;
    assert!(request.validate_response(&bad).is_err());
    let mut expired = request;
    crate::testing::stubs::api::edit_receipt(&mut expired.authority, |a| {
        a.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1)
    });
    assert!(expired.validate_response(&good).is_err());
}
#[test]
fn counts_only_empty_exhausted_and_preparing_have_distinct_admission() {
    let mut request = request();
    request.wire.windows[0].limit = 0;
    let mut good = response(&request);
    good.wire.windows[0].members.clear();
    request.validate_response(&good).unwrap(); // Known positive count without members.
    good.wire.windows[0].total = Some(0);
    assert!(request.validate_response(&good).is_err()); // Zero must be Empty.
    good.wire.windows[0].state = HomeRowWindowState::Empty;
    request.validate_response(&good).unwrap();
    request.wire.windows[0].start = 99;
    request.wire.windows[0].limit = 10;
    good.wire.windows[0].start = 99;
    good.wire.windows[0].total = Some(2);
    good.wire.windows[0].state = HomeRowWindowState::Ready;
    request.validate_response(&good).unwrap(); // Exhausted range is not empty membership.
    good.wire.windows[0].state = HomeRowWindowState::Preparing;
    good.wire.windows[0].total = None;
    good.wire.windows[0].error = Some(HomeRowWindowError {
        code: HOME_ROW_PREPARING.into(),
        retry_after_seconds: Some(1),
    });
    request.validate_response(&good).unwrap();
    good.wire.windows[0].total = Some(0);
    assert!(request.validate_response(&good).is_err());
    good.wire.windows[0].total = None;
    good.wire.windows[0]
        .error
        .as_mut()
        .unwrap()
        .retry_after_seconds = Some(2);
    assert!(request.validate_response(&good).is_err());
}
#[test]
fn library_query_scope_kind_and_normalized_duplicate_windows_are_fenced() {
    let mut request = request();
    request.wire.windows[0].row_key = HomeRowKey::Library {
        library_id: request.authority.permitted_library_ids[0],
        media_kind: HomeLibraryMediaKind::Movie,
    };
    let query = CollectionBrowseQuery {
        filters: MediaFilters::default(),
        search: None,
        expression: None,
        sort: SortCriteria::default(),
    };
    request.wire.windows[0].query = Some(query.clone());
    request.validate().unwrap();
    let mut duplicate = request.wire.windows[0].clone();
    duplicate.query = None;
    duplicate.start = 20;
    request.wire.windows.push(duplicate);
    assert!(request.validate().is_err()); // Default and explicit empty-scope query are the same row.
    request.wire.windows.pop();
    request.wire.windows[0]
        .query
        .as_mut()
        .unwrap()
        .filters
        .library_ids = vec![Uuid::from_u128(999)];
    assert!(request.validate().is_err());
    request.wire.windows[0]
        .query
        .as_mut()
        .unwrap()
        .filters
        .library_ids
        .clear();
    request.wire.windows[0]
        .query
        .as_mut()
        .unwrap()
        .filters
        .media_type = Some(MediaTypeFilter::Series);
    assert!(request.validate().is_err());
    request.wire.windows[0].query = Some(query);
    let mut unavailable = response(&request);
    let row = &mut unavailable.wire.windows[0];
    row.row_key = request.wire.windows[0].row_key;
    row.ordering_profile = HomeRowOrderingProfile::LibraryQuery;
    row.state = HomeRowWindowState::Unsupported;
    row.total = None;
    row.members.clear();
    row.error = Some(HomeRowWindowError {
        code: HOME_ROW_UNSUPPORTED.into(),
        retry_after_seconds: None,
    });
    request.validate_response(&unavailable).unwrap();
    unavailable.wire.windows[0].state = HomeRowWindowState::Ready;
    unavailable.wire.windows[0].total = Some(0);
    unavailable.wire.windows[0].error = None;
    assert!(
        request.validate_response(&unavailable).is_err(),
        "Ready cannot omit the normalized retained Library query"
    );
    request.wire.windows[0].limit = 51;
    assert!(request.validate().is_err());
}
fn server(
    body: Vec<u8>,
    expected: ReadHomeRowsRequest,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            let n = socket.read(&mut buffer).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buffer[..n]);
            let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n")
            else {
                continue;
            };
            let header = String::from_utf8_lossy(&bytes[..end]);
            let length = header
                .lines()
                .find_map(|s| {
                    s.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|s| s.trim().parse::<usize>().ok())
                })
                .unwrap();
            if bytes.len() < end + 4 + length {
                continue;
            }
            assert!(header.starts_with("POST /api/v1/home/rows:read "));
            let received: ReadHomeRowsRequest =
                serde_json::from_slice(&bytes[end + 4..end + 4 + length])
                    .unwrap();
            assert_eq!(
                serde_json::to_value(received).unwrap(),
                serde_json::to_value(expected).unwrap()
            );
            break;
        }
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        let _ = socket.write_all(&body);
    });
    (url, handle)
}
#[tokio::test]
async fn real_home_transport_posts_exact_wire_and_rejects_aggregate_byte_overflow()
 {
    for oversized in [false, true] {
        let request = request();
        let reply = response(&request).wire;
        let mut body =
            serde_json::to_vec(&ApiResponse::success(reply)).unwrap();
        if oversized {
            body.resize(HOME_ROWS_MAX_RESPONSE_BYTES + 1, b' ');
        }
        let (url, handle) = server(body, request.wire.clone());
        let client = ApiClient::new(url);
        client.set_token(Some(token("fixture"))).await;
        let result = client.read_home_rows(request.clone()).await;
        if oversized {
            assert!(result.is_err());
        } else {
            let response = result.unwrap();
            request.validate_response(&response).unwrap();
            assert!(response.session_fence.is_some());
            client.set_token(Some(token("replacement"))).await;
            assert!(request.validate_response(&response).is_err());
        }
        handle.join().unwrap();
    }
}
#[tokio::test]
async fn queued_home_read_rejects_replacement_login_before_network_dispatch() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let client =
        ApiClient::new(format!("http://{}", listener.local_addr().unwrap()));
    client.set_token(Some(token("original"))).await;
    let queued = client.read_home_rows(request());
    client.set_token(Some(token("replacement"))).await;
    assert!(
        tokio::time::timeout(Duration::from_secs(1), queued)
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "a stale captured request must fail before connecting to the server"
    );
}
