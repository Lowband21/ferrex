use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use ferrex_connect::{
    SecretKey,
    discovery::{AddressRecord, SignedAddressRecord, unix_now},
};
use ferrex_connect_directory::{Store, router};
use std::net::SocketAddr;
use tower::ServiceExt;

fn private_tempdir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            directory.path(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    directory
}

fn signed(key: &SecretKey, sequence: u64, now: u64) -> SignedAddressRecord {
    SignedAddressRecord::sign(
        key,
        AddressRecord {
            version: 1,
            server_id: uuid::Uuid::from_u128(123),
            endpoint_key: String::new(),
            sequence,
            issued_at: now,
            expires_at: now + 300,
            addresses: vec!["8.8.8.8:33111".into()],
        },
    )
    .unwrap()
}

#[test]
fn durable_high_water_rejects_replays_and_codes_follow_only_fresh_same_server_records()
 {
    let temp = private_tempdir();
    let key = SecretKey::generate();
    let allowed = vec![key.public().to_string()];
    let now = 1000;
    let mut store = Store::open(temp.path(), &allowed).unwrap();
    assert!(Store::open(temp.path(), &allowed).is_err());
    let first = signed(&key, 1, now);
    let code = store.publish(first.clone(), now).unwrap();
    assert_eq!(store.publish(first.clone(), now).unwrap(), code);
    assert_eq!(store.join(&code.code, now), Some(first.clone()));
    let next = signed(&key, 2, now + 120);
    assert_eq!(store.publish(next.clone(), now + 120).unwrap(), code);
    assert_eq!(store.join(&code.code, now + 120), Some(next));
    assert!(store.publish(first.clone(), now + 120).is_err());
    assert!(
        store
            .publish(signed(&SecretKey::generate(), 3, now), now)
            .is_err()
    );
    let mut changed = signed(&key, 3, now).record;
    changed.server_id = uuid::Uuid::new_v4();
    assert!(
        store
            .publish(SignedAddressRecord::sign(&key, changed).unwrap(), now)
            .is_err()
    );
    assert!(store.join(&code.code, now + 420).is_none()); // Record expiry, before code expiry.
    store
        .publish(signed(&key, 3, now + 500), now + 500)
        .unwrap();
    assert!(store.join(&code.code, now + 600).is_none());
    drop(store);
    let mut resumed = Store::open(temp.path(), &allowed).unwrap();
    assert!(resumed.join(&code.code, now + 501).is_none()); // Restart retires codes.
    assert!(resumed.publish(first, now + 1).is_err()); // Durable high water, even with old wall clock.
    drop(resumed);
    std::fs::write(
        temp.path().join(format!("{}.json", allowed[0])),
        b"partial",
    )
    .unwrap();
    assert!(Store::open(temp.path(), &allowed).is_err());
}

fn request(path: &str) -> Request<Body> {
    let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:40000".parse::<SocketAddr>().unwrap(),
    ));
    request
}

#[test]
fn failed_storage_stops_reads_and_writes_until_a_reopen() {
    let temp = private_tempdir();
    let key = SecretKey::generate();
    let allowed = vec![key.public().to_string()];
    let now = 1000;
    let mut store = Store::open(temp.path(), &allowed).unwrap();
    store.publish(signed(&key, 1, now), now).unwrap();
    let path = temp.path().join(format!("{}.json", allowed[0]));
    let backup = temp.path().join("record.backup");
    std::fs::rename(&path, &backup).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(store.publish(signed(&key, 3, now), now).is_err());
    assert!(store.lookup(&allowed[0], now).is_none());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&backup, &path).unwrap();
    assert!(store.publish(signed(&key, 2, now), now).is_err());
    drop(store);
    let mut recovered = Store::open(temp.path(), &allowed).unwrap();
    // Only sequence one was ever acknowledged; re-read that durable state.
    recovered.publish(signed(&key, 2, now), now).unwrap();
}

#[tokio::test]
async fn concurrent_publications_cannot_roll_back_the_durable_record() {
    use http_body_util::BodyExt;
    let temp = private_tempdir();
    let key = SecretKey::generate();
    let allowed = vec![key.public().to_string()];
    let app = router(Store::open(temp.path(), &allowed).unwrap());
    let now = unix_now().unwrap();
    let publication = |sequence| {
        let mut request = request("/v1/records");
        *request.method_mut() = axum::http::Method::POST;
        request
            .headers_mut()
            .insert("content-type", "application/json".parse().unwrap());
        *request.body_mut() = Body::from(
            serde_json::to_vec(&signed(&key, sequence, now)).unwrap(),
        );
        request
    };
    let (older, newer) = tokio::join!(
        app.clone().oneshot(publication(2)),
        app.clone().oneshot(publication(3))
    );
    assert!(matches!(
        older.unwrap().status(),
        StatusCode::OK | StatusCode::BAD_REQUEST
    ));
    assert_eq!(newer.unwrap().status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(request(&format!("/v1/servers/{}", allowed[0])))
        .await
        .unwrap();
    let record: SignedAddressRecord = serde_json::from_slice(
        &response.into_body().collect().await.unwrap().to_bytes(),
    )
    .unwrap();
    assert_eq!(record.record.sequence, 3);
    drop(app);
    let mut resumed = Store::open(temp.path(), &allowed).unwrap();
    assert_eq!(resumed.lookup(&allowed[0], now).unwrap().record.sequence, 3);
    assert!(resumed.publish(signed(&key, 2, now), now).is_err());
}

#[tokio::test]
async fn directory_has_bounded_publication_code_guessing_and_no_media_or_proxy_route()
 {
    let temp = private_tempdir();
    let key = SecretKey::generate();
    let app =
        router(Store::open(temp.path(), &[key.public().to_string()]).unwrap());
    for path in [
        "/api/v1/stream/movie",
        "/proxy?url=http://127.0.0.1",
        "/v1/servers/missing",
    ] {
        assert_eq!(
            app.clone().oneshot(request(path)).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
    let mut connect = request("/");
    *connect.method_mut() = axum::http::Method::CONNECT;
    assert!(
        !app.clone()
            .oneshot(connect)
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let mut publication = request("/v1/records");
    *publication.method_mut() = axum::http::Method::POST;
    publication
        .headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    *publication.body_mut() = Body::from(
        serde_json::to_vec(&signed(&key, 1, unix_now().unwrap())).unwrap(),
    );
    let response = app.clone().oneshot(publication).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let mut oversized = request("/v1/records");
    *oversized.method_mut() = axum::http::Method::POST;
    oversized
        .headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    *oversized.body_mut() = Body::from(" ".repeat(16 * 1024 + 1));
    assert_eq!(
        app.clone().oneshot(oversized).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let mut limited = false;
    for _ in 0..21 {
        if app
            .clone()
            .oneshot(request("/v1/join/0000000000"))
            .await
            .unwrap()
            .status()
            == StatusCode::TOO_MANY_REQUESTS
        {
            limited = true;
            break;
        }
    }
    assert!(limited);
}
