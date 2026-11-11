//! Reproduce version reuse against the production HTTP adapter and disk cache.
use super::*;
use ferrex_core::{
    api::types::{
        ApiResponse, MovieBatchSyncResponse, MovieBatchVersionManifestEntry,
    },
    player_prelude::{
        AuthToken, MovieReferenceBatchBlob, MovieReferenceBatchResponse,
    },
};
use ferrex_model::LibraryLikeMut;
use ferrex_player_api::{
    ApiClient, adapters::api_client_adapter::ApiClientAdapter,
    testing::media_fixtures::movie_reference,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

struct Server {
    url: String,
    calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.take().unwrap().join();
    }
}
impl Server {
    fn new(
        library_id: LibraryId,
        current: Vec<MovieBatchInstallCart>,
        missing_hash: bool,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let ledger = calls.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let (path, body) = loop {
                    let mut chunk = [0; 4096];
                    let count = socket.read(&mut chunk).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) =
                        bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let headers =
                            std::str::from_utf8(&bytes[..end]).unwrap();
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| {
                                        value.trim().parse::<usize>().unwrap()
                                    })
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            let path = headers
                                .lines()
                                .next()
                                .unwrap()
                                .split_whitespace()
                                .nth(1)
                                .unwrap()
                                .to_string();
                            break (
                                path,
                                serde_json::from_slice::<serde_json::Value>(
                                    &bytes[end + 4..end + 4 + length],
                                )
                                .unwrap(),
                            );
                        }
                    }
                };
                ledger.lock().unwrap().push((path.clone(), body.clone()));
                let (mime, response) = if path.ends_with(":sync") {
                    let request: MovieBatchSyncRequest =
                        serde_json::from_value(body).unwrap();
                    // Preserve the activated server's version-only behavior.
                    let updates = current
                        .iter()
                        .filter(|entry| {
                            !request.batches.iter().any(|known| {
                                known.batch_id == entry.batch_id
                                    && known.version == entry.version
                            })
                        })
                        .map(|entry| MovieBatchVersionManifestEntry {
                            batch_id: entry.batch_id,
                            version: entry.version,
                            content_hash: (!missing_hash).then(|| {
                                content_hash_u64(entry.cart.as_slice())
                            }),
                        })
                        .collect();
                    let removals = request
                        .batches
                        .iter()
                        .filter(|known| {
                            !current
                                .iter()
                                .any(|entry| entry.batch_id == known.batch_id)
                        })
                        .map(|entry| entry.batch_id)
                        .collect();
                    (
                        "application/json",
                        serde_json::to_vec(&ApiResponse::success(
                            MovieBatchSyncResponse {
                                library_id,
                                updates,
                                removals,
                            },
                        ))
                        .unwrap(),
                    )
                } else {
                    assert!(
                        path.ends_with(":fetch"),
                        "no full bundle download: {path}"
                    );
                    let request: MovieBatchFetchRequest =
                        serde_json::from_value(body).unwrap();
                    let batches = current
                        .iter()
                        .filter(|entry| {
                            request.batch_ids.contains(&entry.batch_id)
                        })
                        .map(|entry| MovieReferenceBatchBlob {
                            batch_id: entry.batch_id,
                            bytes: entry.cart.as_slice().to_vec(),
                        })
                        .collect();
                    (
                        "application/octet-stream",
                        rkyv::to_bytes::<RkyvError>(
                            &MovieReferenceBatchBundleResponse {
                                library_id,
                                batches,
                            },
                        )
                        .unwrap()
                        .to_vec(),
                    )
                };
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
                socket.write_all(&response).unwrap();
            }
        });
        Self {
            url,
            calls,
            stop,
            thread: Some(thread),
        }
    }
}

fn batch(
    library_id: LibraryId,
    number: u32,
    movie: u64,
) -> MovieBatchInstallCart {
    let batch_id = MovieBatchId::new(number).unwrap();
    MovieBatchInstallCart {
        library_id,
        batch_id,
        version: 2,
        cart: rkyv::to_bytes::<RkyvError>(&MovieReferenceBatchResponse {
            library_id,
            batch_id,
            movies: vec![movie_reference(library_id, batch_id, movie)],
        })
        .unwrap(),
    }
}

async fn changed_payload_same_version(from_snapshot: bool, missing_hash: bool) {
    let library = Library::new("Movies".into(), LibraryType::Movies, vec![]);
    let now = chrono::Utc::now();
    let grant = ferrex_core::domain::content_access::ContentAccessSnapshot {
        account_id: uuid::Uuid::now_v7(),
        server_id: uuid::Uuid::now_v7(),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![library.id],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let unchanged = batch(library.id, 2, 22);
    let cached = vec![
        batch(library.id, 1, 11),
        unchanged.clone(),
        batch(library.id, 3, 33),
    ];
    let current = vec![
        batch(library.id, 1, 101),
        unchanged,
        batch(library.id, 4, 44),
    ];
    let server = Server::new(library.id, current, missing_hash);
    let client = ApiClient::new(server.url.clone());
    client
        .set_token(Some(AuthToken {
            access_token: "isolated-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(grant.account_id),
            scope: Default::default(),
        }))
        .await;
    let api: Arc<dyn ApiService> =
        Arc::new(ApiClientAdapter::new(Arc::new(client)));
    let cache = Arc::new(
        PlayerDiskMediaRepoCache::try_new_for_server(&server.url).unwrap(),
    );
    let root = cache.root().as_path().to_path_buf();
    cache
        .authorize(ferrex_player_api::testing::stubs::api::access_receipt(
            grant.clone(),
        ))
        .await
        .unwrap();
    for entry in &cached {
        cache
            .put_movie_batch(
                library.id,
                entry.batch_id,
                entry.version,
                entry.cart.as_slice(),
            )
            .await
            .unwrap();
    }
    cache.persist_index().await.unwrap();
    let evidence = BootstrapEvidence::default();
    let installed = if from_snapshot {
        let snapshot = encode_repo_snapshot(&cached, &[]);
        cache.put_repo_snapshot(&snapshot).await.unwrap();
        let decoded =
            decode_repo_snapshot(&cache.read_repo_snapshot().await.unwrap())
                .unwrap();
        sync_movie_batches_from_seed(
            api.clone(),
            cache.clone(),
            library.id,
            decoded.movie_batches,
            &evidence,
        )
        .await
        .unwrap()
    } else {
        bootstrap_movie_batches_with_cache(
            api.clone(),
            cache.clone(),
            library.id,
            &evidence,
        )
        .await
        .unwrap()
    };
    let receipts = evidence.receipts(
        std::slice::from_ref(&library),
        &grant,
        CatalogueOrigin::Online,
        &installed,
        &[],
    );
    let (repo, ready) = assemble_catalogue_repo_with_readiness(
        std::slice::from_ref(&library),
        &grant,
        receipts,
        installed.clone(),
        vec![],
    )
    .unwrap();
    assert!(ready);
    let snapshot = repo
        .local_catalogue_snapshot(
            &ferrex_player_api::testing::stubs::api::access_receipt(
                grant.clone(),
            ),
            None,
        )
        .unwrap();
    assert_eq!(
        snapshot.receipts[&library.id].status(),
        ferrex_player_repository::LocalCatalogueStatus::UnknownExhaustiveness
    );
    let ids = snapshot
        .records
        .iter()
        .map(|record| record.key.media_id)
        .collect::<Vec<_>>();
    assert!(
        ids.contains(&ferrex_core::player_prelude::MediaID::Movie(
            ferrex_core::player_prelude::MovieID(uuid::Uuid::from_u128(10_101))
        )),
        "same-version changed payload must contain the current canonical movie"
    );
    assert!(
        !ids.contains(&ferrex_core::player_prelude::MediaID::Movie(
            ferrex_core::player_prelude::MovieID(uuid::Uuid::from_u128(10_011))
        )),
        "stale canonical movie must be removed"
    );
    assert_eq!(
        installed
            .iter()
            .map(|entry| entry.batch_id.as_u32())
            .collect::<Vec<_>>(),
        vec![1, 2, 4]
    );
    let calls = server.calls.lock().unwrap();
    let fetches = calls
        .iter()
        .filter(|(path, _)| path.ends_with(":fetch"))
        .collect::<Vec<_>>();
    assert_eq!(fetches.len(), 1);
    let mut fetched: Vec<u32> =
        serde_json::from_value::<MovieBatchFetchRequest>(fetches[0].1.clone())
            .unwrap()
            .batch_ids
            .iter()
            .map(|id| id.as_u32())
            .collect();
    fetched.sort();
    assert_eq!(
        fetched,
        if missing_hash {
            vec![1, 2, 4]
        } else {
            vec![1, 4]
        }
    );
    drop(calls);
    let before = server.calls.lock().unwrap().len();
    if !missing_hash {
        let evidence = BootstrapEvidence::default();
        let again = sync_movie_batches_from_seed(
            api,
            cache.clone(),
            library.id,
            installed,
            &evidence,
        )
        .await
        .unwrap();
        assert_eq!(again.len(), 3);
        let calls = server.calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            before + 1,
            "unchanged restart needs only manifest metadata"
        );
        assert!(calls.last().unwrap().0.ends_with(":sync"));
    }
    drop(cache);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn movie_sync_snapshot_repairs_changed_payload_with_reused_version() {
    changed_payload_same_version(true, false).await;
}
#[tokio::test]
async fn movie_sync_blob_cache_repairs_changed_payload_with_reused_version() {
    changed_payload_same_version(false, false).await;
}
#[tokio::test]
async fn movie_sync_missing_hash_does_not_trust_equal_versions() {
    changed_payload_same_version(false, true).await;
}
