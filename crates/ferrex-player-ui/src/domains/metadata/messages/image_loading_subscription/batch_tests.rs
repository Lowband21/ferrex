use super::*;
use crate::infra::testing::stubs::TestApiService;
use futures::FutureExt;
use std::time::Duration;

#[test]
fn image_failures_use_typed_status_and_server_delays() {
    use ferrex_player_foundation::repository::RepositoryError;
    let status = |status| {
        image_failure(RepositoryError::HttpStatus {
            status,
            detail: "unrelated 404 and 502 text".into(),
        })
    };
    assert_eq!(status(502), ImageFailure::Transient);
    assert_eq!(
        status(429),
        ImageFailure::Throttled(Duration::from_secs(30))
    );
    let delay = Duration::from_secs(76);
    assert_eq!(
        image_failure(RepositoryError::RetryAfter { status: 503, delay }),
        ImageFailure::Throttled(delay)
    );
    assert_eq!(status(404), ImageFailure::Invalid);
    assert_eq!(status(403), ImageFailure::Refused);
    assert_eq!(status(401), ImageFailure::AwaitingAccess);
    assert_eq!(
        image_failure(RepositoryError::DeserializationError(String::new())),
        ImageFailure::Invalid
    );
}

/// Time the real desktop image subscription against in-memory artwork.
/// The fixed delay is per HTTP response. Socket setup and decoding are real.
#[tokio::test]
#[ignore = "explicit cold visible artwork profile"]
async fn first_display_profile_poster_batch() {
    for delay_ms in [0, 60] {
        for run in 0..5 {
            let (manifests, items, blobs, first, all) =
                poster_batch(28, delay_ms, BatchScenario::Cold).await;
            println!(
                "FIRST_DISPLAY poster_batch run={run} delay_ms={delay_ms} manifests={manifests} items={items} blobs={blobs} first_ms={first:.2} all_ms={all:.2}"
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BatchScenario {
    Cold,
    Cancel,
    Interrupted,
}

#[tokio::test]
async fn a_truncated_successful_response_retries_only_the_affected_poster() {
    let (manifests, items, blobs, ..) =
        poster_batch(2, 0, BatchScenario::Interrupted).await;
    assert_eq!((manifests, items, blobs), (2, 3, 3));
}

async fn poster_batch(
    count: usize,
    delay_ms: u64,
    scenario: BatchScenario,
) -> (usize, usize, usize, f64, f64) {
    use crate::{
        connection::testing::sign_in,
        domains::metadata::update::update_metadata,
        infra::service_registry::init_registry, state::State,
    };
    use ferrex_core::player_prelude::{
        ImageManifestResponse, ImageManifestResult, PosterSize,
    };
    use image::ImageEncoder;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut state = Box::new(State::new(format!(
        "http://{}",
        listener.local_addr().unwrap()
    )));
    init_registry(state.image_service.clone());
    sign_in(&mut state);
    state.image_service.set_max_concurrent(48);
    let mut loader = Box::pin(image_loader_stream_concurrent(
        state.image_service.authority_epoch(),
        state.api_service.clone(),
        state.server_url.clone(),
        state.image_receiver.clone(),
        None,
    ));
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[80; 24], 2, 3, image::ExtendedColorType::Rgba8)
        .unwrap();
    let requests = (0..count)
        .map(|_| {
            ImageRequest::new(
                Uuid::new_v4(),
                ImageSize::Poster(PosterSize::W185),
            )
        })
        .collect::<Vec<_>>();
    let cancelled =
        (scenario == BatchScenario::Cancel).then(|| requests[0].clone());
    let cancellation = cancelled
        .clone()
        .map(|item| (state.image_service.clone(), item));
    let counts = Arc::new([
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ]);
    let stats = counts.clone();
    let http = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let stats = stats.clone();
            let png = png.clone();
            let cancellation = cancellation.clone();
            tokio::spawn(async move {
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let manifest =
                    line.starts_with("POST /api/v1/images/manifest ");
                assert!(
                    manifest || line.starts_with("GET /api/v1/images/blob/")
                );
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line
                        .to_ascii_lowercase()
                        .strip_prefix("content-length:")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body =
                    rkyv::util::AlignedVec::<16>::with_capacity(length);
                body.resize(length, 0);
                socket.read_exact(&mut body).await.unwrap();
                let mut truncate = false;
                let bytes = if manifest {
                    let batch = rkyv::from_bytes::<
                        ImageManifestRequest,
                        rkyv::rancor::Error,
                    >(&body)
                    .unwrap();
                    assert!((1..=16).contains(&batch.requests.len()));
                    if let Some((service, request)) = cancellation
                        && batch.requests.iter().any(|r| {
                            r.iid == request.iid && r.imz == request.size
                        })
                    {
                        assert!(service.cancel_inflight(&request));
                    }
                    stats[0].fetch_add(1, Relaxed);
                    stats[1].fetch_add(batch.requests.len(), Relaxed);
                    let results = batch
                        .requests
                        .into_iter()
                        .rev()
                        .map(|r| ImageManifestResult {
                            iid: r.iid,
                            imz: r.imz,
                            status: ImageManifestStatus::Ready {
                                token: r.iid.simple().to_string(),
                                byte_len: png.len() as u64,
                            },
                        })
                        .collect();
                    rkyv::to_bytes::<rkyv::rancor::Error>(
                        &ImageManifestResponse { results },
                    )
                    .unwrap()
                    .into_vec()
                } else {
                    let first = stats[2].fetch_add(1, Relaxed) == 0;
                    truncate = first && scenario == BatchScenario::Interrupted;
                    png
                };
                if delay_ms != 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                // Keep the 200 and the original Content-Length, then drop the socket.
                let body = if truncate {
                    &bytes[..bytes.len() / 2]
                } else {
                    &bytes[..]
                };
                socket.write_all(body).await.unwrap();
            });
        }
    });
    let started = std::time::Instant::now();
    for image in &requests {
        state.image_service.request_image(image.clone());
    }
    let mut first = None;
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut loaded = 0;
        while loaded < count {
            let msg = loader.next().await.expect("image loader closed");
            match msg {
                MetadataMessage::NoOp => continue,
                MetadataMessage::UnifiedImageLoaded(..) => {
                    drop(update_metadata(&mut state, msg));
                    first.get_or_insert_with(|| {
                        started.elapsed().as_secs_f64() * 1_000.
                    });
                    loaded += 1;
                }
                MetadataMessage::UnifiedImageLoadFailed(
                    _,
                    ImageFailure::Transient,
                    _,
                ) if scenario == BatchScenario::Interrupted => {
                    drop(update_metadata(&mut state, msg));
                    let deadline = state
                        .image_service
                        .next_retry(&requests)
                        .expect("visible retry");
                    tokio::time::sleep_until(deadline.into()).await;
                    state.image_service.request_images(requests.clone());
                }
                MetadataMessage::UnifiedImageCancelled(ref item, _)
                    if Some(item) == cancelled.as_ref() =>
                {
                    drop(update_metadata(&mut state, msg));
                    loaded += 1;
                }
                other => panic!("unexpected artwork result: {other:?}"),
            }
        }
    })
    .await
    .expect("grid did not fill");
    let all = started.elapsed().as_secs_f64() * 1_000.;
    http.abort();
    assert!(requests.iter().all(|r| state.image_service.get(r).is_some()
        == (Some(r) != cancelled.as_ref())));
    (
        counts[0].load(Relaxed),
        counts[1].load(Relaxed),
        counts[2].load(Relaxed),
        first.unwrap(),
        all,
    )
}

#[tokio::test]
async fn cancelled_poster_releases_only_its_own_interest_in_a_batch() {
    let (manifests, items, blobs, ..) =
        poster_batch(28, 0, BatchScenario::Cancel).await;
    assert_eq!((manifests, items, blobs), (2, 28, 27));
}

#[tokio::test]
async fn late_results_cannot_cancel_or_throttle_a_new_sign_in() {
    use crate::{domains::metadata::update::update_metadata, state::State};
    use ferrex_model::image::PosterSize;
    let mut state = Box::new(State::new("http://127.0.0.1:1".into()));
    let request =
        ImageRequest::new(Uuid::new_v4(), ImageSize::Poster(PosterSize::W185));
    let service = state.image_service.clone();
    let previous = service.authority_epoch();
    service.revoke_content_access();
    service.mark_loading(&request);
    for stale in [
        MetadataMessage::UnifiedImageCancelled(request.clone(), previous),
        MetadataMessage::UnifiedImagePending(request.clone(), 10_000, previous),
        MetadataMessage::UnifiedImageLoadFailed(
            request.clone(),
            ImageFailure::Refused,
            previous,
        ),
        MetadataMessage::UnifiedImageLoaded(
            request.clone(),
            iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
            4,
            previous,
        ),
    ] {
        drop(update_metadata(&mut state, stale));
        assert!(service.is_loading(&request));
        assert!(!service.is_loaded(&request));
    }
}

#[tokio::test]
async fn freeing_a_full_pool_after_the_loader_goes_idle_resumes_queued_work() {
    use crate::infra::service_registry::init_registry;
    use ferrex_model::image::PosterSize;
    let (service, receiver) = UnifiedImageService::new(1);
    let service = Arc::new(service);
    init_registry(service.clone());
    let request = || {
        ImageRequest::new(Uuid::new_v4(), ImageSize::Poster(PosterSize::W185))
    };
    let first = request();
    let next = request();
    let mut stream = Box::pin(image_loader_stream_concurrent(
        service.authority_epoch(),
        Arc::new(TestApiService::default()),
        String::new(),
        Arc::new(tokio::sync::Mutex::new(receiver)),
        None,
    ));
    service.mark_loading(&first);
    service.request_image(next.clone());
    // The request signal is consumed before the application handles
    // the result that will release the only slot.
    while let Some(message) = stream.next().now_or_never() {
        assert!(matches!(message, Some(MetadataMessage::NoOp)));
    }
    assert!(service.is_queued(&next));
    service.mark_cancelled(&first);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match stream.next().await.expect("loader ended") {
                MetadataMessage::NoOp => continue,
                MetadataMessage::UnifiedImageLoadFailed(image, ..) => {
                    // No server was configured. Reaching the attempted
                    // lookup without any new demand is what matters.
                    assert_eq!(image, next);
                    break;
                }
                _ => panic!("unexpected result"),
            }
        }
    })
    .await
    .expect("queued artwork never resumed");
}

#[tokio::test]
async fn a_disk_hit_still_needs_one_matching_authorized_manifest_item() {
    use crate::infra::cache::PlayerDiskImageCacheLimits;
    use ferrex_core::{
        infra::cache::ImageCacheRoot,
        player_prelude::{ImageManifestResult, PosterSize},
    };
    use image::ImageEncoder;
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(
        PlayerDiskImageCache::try_new_for_root(
            ImageCacheRoot::new(dir.path().join("images")),
            PlayerDiskImageCacheLimits::defaults(),
        )
        .unwrap(),
    );
    let source = ImageSource {
        epoch: 2,
        api: Arc::new(TestApiService::default()),
        server_url: "http://127.0.0.1:1".into(),
        disk_cache: Some(cache.clone()),
    };
    let request =
        ImageRequest::new(Uuid::new_v4(), ImageSize::Poster(PosterSize::W185));
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[44; 24], 2, 3, image::ExtendedColorType::Rgba8)
        .unwrap();
    cache.write_bytes(&request, &png).await;
    let ready = ImageManifestResult {
        iid: request.iid,
        imz: request.size,
        status: ImageManifestStatus::Ready {
            token: "ok".into(),
            byte_len: png.len() as u64,
        },
    };
    let other = ImageManifestResult {
        iid: Uuid::new_v4(),
        ..ready.clone()
    };
    let wrong_size = ImageManifestResult {
        imz: ImageSize::Poster(PosterSize::W92),
        ..ready.clone()
    };
    let denied = ImageManifestResult {
        status: ImageManifestStatus::Missing {
            reason: "denied".into(),
        },
        ..ready.clone()
    };
    for results in [
        vec![],
        vec![other.clone(), wrong_size],
        vec![ready.clone(), denied.clone()],
        vec![denied],
    ] {
        let response = Arc::new(ImageManifestResponse { results });
        assert!(matches!(
            source.resolve(request.clone(), Ok(response)).await,
            MetadataMessage::UnifiedImageLoadFailed(..)
        ));
    }
    let response = Arc::new(ImageManifestResponse {
        results: vec![other, ready],
    });
    assert!(matches!(
        source.resolve(request, Ok(response)).await,
        MetadataMessage::UnifiedImageLoaded(_, _, 24, 2)
    ));
}
