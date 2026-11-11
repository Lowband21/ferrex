use super::*;
use crate::{ApiClient, testing::media_fixtures::movie_reference};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_core::{api::types::media_references::*, player_prelude::AuthToken};
use ferrex_model::MovieBatchId;
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn request() -> (ReferenceHydrationRequest, HydratedReference) {
    let library = LibraryId::new();
    let movie = movie_reference(library, MovieBatchId::new(1).unwrap(), 1);
    let media_id = MediaID::Movie(movie.id);
    let now = chrono::Utc::now();
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: crate::testing::stubs::api::access_receipt(
            ContentAccessSnapshot {
                account_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![library],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ),
        media_ids: vec![media_id],
    };
    (
        request,
        HydratedReference {
            media_id,
            library_id: Some(library),
            media: Some(Media::Movie(Box::new(movie))),
        },
    )
}
fn response(
    request: &ReferenceHydrationRequest,
    items: Vec<HydratedReference>,
) -> ReferenceHydrationResponse {
    ReferenceHydrationResponse {
        request_id: request.request_id,
        authority: request.authority.clone(),
        items,
        session_fence: None,
    }
}

#[test]
fn rejects_mismatched_authority_type_owner_order_and_expired_original_grant() {
    let (mut request, item) = request();
    let good = response(&request, vec![item.clone()]);
    request.validate_response(&good).unwrap();
    let mut wrong = good.clone();
    crate::testing::stubs::api::edit_receipt(&mut wrong.authority, |a| {
        a.policy_revision += 1
    });
    assert!(request.validate_response(&wrong).is_err());
    let mut wrong = good.clone();
    wrong.items[0].media_id =
        MediaID::Series(ferrex_model::SeriesID(item.media_id.to_uuid()));
    assert!(request.validate_response(&wrong).is_err());
    let mut wrong = good.clone();
    wrong.items[0].library_id = Some(LibraryId::new());
    assert!(request.validate_response(&wrong).is_err());
    let mut wrong = good.clone();
    wrong.items.clear();
    assert!(request.validate_response(&wrong).is_err());
    let second_id = MediaID::Movie(ferrex_model::MovieID(Uuid::new_v4()));
    request.media_ids.push(second_id);
    let absent = HydratedReference {
        media_id: second_id,
        library_id: None,
        media: None,
    };
    let good = response(&request, vec![item.clone(), absent.clone()]);
    request.validate_response(&good).unwrap();
    assert!(
        request
            .validate_response(&response(&request, vec![absent, item.clone()]))
            .is_err()
    );
    assert!(
        request
            .validate_response(&response(&request, vec![item.clone(), item]))
            .is_err()
    );
    crate::testing::stubs::api::edit_receipt(&mut request.authority, |a| {
        a.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1)
    });
    // A newly minted envelope must not renew the request's original grant.
    assert!(request.validate_response(&good).is_err());
}

async fn authenticated_client(url: String) -> ApiClient {
    let client = ApiClient::new(url);
    client
        .set_token(Some(AuthToken {
            access_token: "isolated-reference-fixture".into(),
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
fn serve_one(
    request: ReferenceHydrationRequest,
    bytes: Vec<u8>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut received = Vec::new();
        let split = loop {
            let mut buffer = [0; 4096];
            let n = stream.read(&mut buffer).unwrap();
            assert!(n > 0);
            received.extend_from_slice(&buffer[..n]);
            if let Some(i) = received.windows(4).position(|w| w == b"\r\n\r\n")
            {
                break i + 4;
            }
        };
        let headers = std::str::from_utf8(&received[..split]).unwrap();
        assert!(
            headers
                .starts_with("POST /api/v1/media/references:resolve HTTP/1.1")
        );
        let size = headers
            .lines()
            .find_map(|line| {
                line.to_lowercase()
                    .strip_prefix("content-length: ")
                    .and_then(|n| n.parse::<usize>().ok())
            })
            .unwrap();
        while received.len() < split + size {
            let mut buffer = [0; 4096];
            let n = stream.read(&mut buffer).unwrap();
            assert!(n > 0);
            received.extend_from_slice(&buffer[..n]);
        }
        let decoded: ResolveMediaReferencesRequest =
            serde_json::from_slice(&received[split..split + size]).unwrap();
        assert_eq!(decoded.request_id, request.request_id);
        assert_eq!(decoded.media_ids, request.media_ids);
        assert_eq!(
            decoded.expected.unwrap().account_id,
            request.authority.account_id
        );
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
        // The client deliberately closes an oversized response before its end.
        let _ = stream.write_all(&bytes);
    });
    (address, thread)
}
fn wire_bytes(
    request: &ReferenceHydrationRequest,
    items: Vec<HydratedReference>,
) -> Vec<u8> {
    let wire = ResolveMediaReferencesResponse {
        schema_version: 1,
        request_id: request.request_id,
        authority: MediaReferenceAuthority {
            account_id: request.authority.account_id,
            server_id: request.authority.server_id,
            policy_revision: request.authority.policy_revision,
            corpus_revision: request.authority.corpus_revision,
        },
        items: items
            .into_iter()
            .map(|item| ResolvedMediaReference {
                media_id: item.media_id,
                library_id: item.library_id,
                reference: item.media,
            })
            .collect(),
    };
    serde_json::to_vec(&serde_json::json!({"status":"success","data":wire}))
        .unwrap()
}

#[tokio::test]
async fn full_metadata_over_one_mib_succeeds_and_decoded_response_is_session_fenced()
 {
    let (mut request, item) = request();
    let library = item.library_id.unwrap();
    let items: Vec<_> = (1..=50)
        .map(|i| {
            let mut movie =
                movie_reference(library, MovieBatchId::new(1).unwrap(), i);
            movie.details.overview = Some("A complete reference includes provider credits and presentation metadata.".into());
            movie.details.cast = (0..100).map(|credit| serde_json::from_value(serde_json::json!({
                "id": credit + 1, "name": format!("Fixture performer {credit}"),
                "character": format!("Supporting role {credit}"), "order": credit,
                "original_name": format!("Fixture performer {credit}"),
                "credit_id": format!("isolated-metadata-credit-{credit}"),
                "known_for_department":"Acting", "profile_path":format!("/fixture-portrait-{credit}.jpg")
            })).unwrap()).collect();
            HydratedReference {
                media_id: MediaID::Movie(movie.id),
                library_id: Some(library),
                media: Some(Media::Movie(Box::new(movie))),
            }
        })
        .collect();
    request.media_ids = items.iter().map(|i| i.media_id).collect();
    let bytes = wire_bytes(&request, items);
    assert!(bytes.len() > 1024 * 1024);
    assert!(bytes.len() < 32 * 1024 * 1024);
    let (url, server) = serve_one(request.clone(), bytes);
    let client = authenticated_client(url).await;
    let response = client
        .hydrate_media_references(request.clone())
        .await
        .unwrap();
    server.join().unwrap();
    assert_eq!(response.items.len(), 50);
    assert!(response.session_fence.is_some());
    assert_eq!(response.authority.expires_at, request.authority.expires_at);
    request.validate_response(&response).unwrap();
    client.set_token(None).await;
    assert!(
        request.validate_response(&response).is_err(),
        "queued response cannot cross logout"
    );
}

#[tokio::test]
async fn oversized_metadata_is_rejected_without_installation() {
    let (request, mut item) = request();
    if let Some(Media::Movie(movie)) = &mut item.media {
        movie.details.overview = Some("x".repeat(32 * 1024 * 1024));
    }
    let bytes = wire_bytes(&request, vec![item]);
    assert!(bytes.len() > 32 * 1024 * 1024);
    let (url, server) = serve_one(request.clone(), bytes);
    let client = authenticated_client(url).await;
    assert!(client.hydrate_media_references(request).await.is_err());
    server.join().unwrap();
}

#[tokio::test]
async fn queued_read_cannot_capture_replacement_login_when_polled() {
    let (request, _) = request();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let client = authenticated_client(format!(
        "http://{}",
        listener.local_addr().unwrap()
    ))
    .await;
    let read = client.hydrate_media_references(request);
    client.set_token(None).await;
    client
        .set_token(Some(AuthToken {
            access_token: "replacement-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let error = tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("a stale queued read must fail before HTTP dispatch")
        .unwrap_err()
        .to_string();
    assert!(error.contains("Metadata read unavailable"));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "replacement login received no queued HTTP request"
    );
}
