use super::MetadataMessage;

use crate::domains::metadata::{
    ImageWakeReceiver, image_service::UnifiedImageService,
};
use crate::infra::cache::handle_from_encoded_bytes;
use crate::infra::image_log::log_fetch_failure_once;
use crate::infra::service_registry::get_image_service;
use crate::infra::{cache::PlayerDiskImageCache, services::api::ApiService};

use ferrex_core::api::routes::{utils::replace_param, v1};
use ferrex_core::player_prelude::{
    ImageManifestItem, ImageManifestRequest, ImageManifestStatus,
    TheaterPlateAnalyzer, TheaterPlateImage, TheaterPlateSourceContext,
    TheaterPlateViewport,
};

use ferrex_model::ImageRequest;
use ferrex_model::{ImageSize, image::ImageQuery};

use futures::{
    StreamExt,
    stream::{self, FuturesUnordered},
};

use iced::Subscription;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use tokio::sync::{OwnedMutexGuard, Semaphore, mpsc::UnboundedReceiver};
use uuid::Uuid;

/// Creates a subscription for loading images from the server
pub(crate) fn image_loading(
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: ImageWakeReceiver,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> Subscription<MetadataMessage> {
    // Subscription data that includes both ID and context
    #[derive(Debug, Clone)]
    struct ImageLoaderSubscription {
        id: u64,
        api_service: Arc<dyn ApiService>,
        server_url: String,
        receiver: ImageWakeReceiver,
        disk_cache: Option<Arc<PlayerDiskImageCache>>,
    }

    impl PartialEq for ImageLoaderSubscription {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id && self.server_url == other.server_url
        }
    }
    impl Eq for ImageLoaderSubscription {}

    impl std::hash::Hash for ImageLoaderSubscription {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            self.id.hash(state);
            self.server_url.hash(state);
        }
    }

    let subscription = ImageLoaderSubscription {
        id: 1, // Static ID for singleton subscription
        api_service,
        server_url,
        receiver,
        disk_cache,
    };

    Subscription::run_with(subscription, |sub| {
        #[cfg(any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ))]
        profiling::register_thread!("Image Loader Stream");
        #[cfg(any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ))]
        profiling::scope!("ImageLoaderSubscription");
        image_loader_stream_concurrent(
            Arc::clone(&sub.api_service),
            sub.server_url.clone(),
            Arc::clone(&sub.receiver),
            sub.disk_cache.clone(),
        )
    })
}

fn cache_theater_plate_analysis_from_encoded_bytes(
    image_service: &UnifiedImageService,
    request: &ImageRequest,
    bytes: &[u8],
    epoch: u64,
) {
    if !matches!(
        request.size,
        ImageSize::Backdrop(_) | ImageSize::Poster(_) | ImageSize::Thumbnail(_)
    ) {
        return;
    }

    if image_service.get_theater_plate_analysis(request).is_some() {
        return;
    }

    let decoded = match image::load_from_memory(bytes) {
        Ok(decoded) => decoded,
        Err(err) => {
            log::debug!(
                "Theater Plate image analysis decode failed (iid={}, size={:?}, err={})",
                request.iid,
                request.size,
                err
            );
            return;
        }
    };
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    let context = TheaterPlateSourceContext::backdrop(
        request.clone(),
        TheaterPlateViewport::new(width, height),
    );

    match TheaterPlateAnalyzer::default().analyze(
        TheaterPlateImage::rgba8(width, height, rgba.as_raw()),
        context,
    ) {
        Ok(analysis) => {
            image_service.cache_theater_plate_analysis(
                request.clone(),
                analysis,
                epoch,
            );
        }
        Err(err) => {
            log::debug!(
                "Theater Plate image analysis failed (iid={}, size={:?}, err={})",
                request.iid,
                request.size,
                err
            );
        }
    }
}

/// Whether `bytes` are an image this player can show: a JPEG, PNG, WebP or AVIF signature and,
/// for the formats this build decodes (not AVIF), a header with a non-empty size. Cheap: it
/// parses the header only. Used for both network responses and disk-cache hits.
pub(crate) fn encoded_image_is_readable(bytes: &[u8]) -> bool {
    let jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    let png =
        bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    let webp = bytes.len() >= 12
        && &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP";
    let avif = bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis");
    if avif {
        // No AVIF decoder in this build; the renderer handles it as before.
        return true;
    }
    if !(jpeg || png || webp) {
        return false;
    }
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok())
        .is_some_and(|(width, height)| width > 0 && height > 0)
}

/// Bounds the decodes that run at once. Up to 128 fetches can be in flight,
/// and each decode holds a full RGBA buffer on its own blocking thread.
static DECODE_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| {
    Semaphore::new(std::thread::available_parallelism().map_or(4, |n| n.get()))
});

/// Decode fetched bytes into a display handle and cache their Theater Plate
/// analysis on the blocking pool, so the CPU work does not stall the API, SSE
/// and playback tasks that share the async runtime.
async fn decode_off_runtime(
    request: ImageRequest,
    bytes: Vec<u8>,
    epoch: u64,
) -> Result<(iced::widget::image::Handle, u64), String> {
    // Resolve the service here: the registry is per thread in unit tests.
    let image_service = get_image_service();
    let permit = DECODE_SLOTS
        .acquire()
        .await
        .map_err(|e| format!("Image decode gate closed: {e}"))?;

    tokio::task::spawn_blocking(move || {
        // Keep the slot until the decode ends, even if the fetch is cancelled.
        let _permit = permit;
        if let Some(image_service) = image_service {
            cache_theater_plate_analysis_from_encoded_bytes(
                &image_service,
                &request,
                &bytes,
                epoch,
            );
        }
        handle_from_encoded_bytes(&request, bytes)
    })
    .await
    .map_err(|e| format!("Image decode task failed: {e}"))
}

fn image_loader_stream_concurrent(
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: ImageWakeReceiver,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> impl futures::Stream<Item = MetadataMessage> {
    // Sign-in replaces the epoch-scoped subscription on the same State.
    // Dropping the old stream releases its guard, even during recv(). Acquire
    // before checking the queue so demand during the handoff is also seen.
    stream::once(receiver.lock_owned()).flat_map(move |receiver| {
        run_image_loader(
            api_service.clone(),
            server_url.clone(),
            receiver,
            disk_cache.clone(),
        )
    })
}

fn run_image_loader(
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: OwnedMutexGuard<UnboundedReceiver<()>>,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> impl futures::Stream<Item = MetadataMessage> {
    enum ImageLoaderState {
        Running {
            last_spawn_time: Option<std::time::Instant>,
            receiver: OwnedMutexGuard<UnboundedReceiver<()>>,
            inflight:
                FuturesUnordered<tokio::task::JoinHandle<MetadataMessage>>,
        },
    }

    log::debug!("image_loader_stream (concurrent): Creating stream");

    stream::unfold(
        ImageLoaderState::Running {
            last_spawn_time: None,
            receiver,
            inflight: FuturesUnordered::new(),
        },
        move |state| {
            let server_url = server_url.clone();
            let api_service = Arc::clone(&api_service);
            let disk_cache = disk_cache.clone();
            async move {
                match state {
                    ImageLoaderState::Running {
                        mut last_spawn_time,
                        mut receiver,
                        mut inflight,
                    } => {
                        // Keep a pool of concurrent fetch tasks. Tie to the
                        // UnifiedImageService cap so this stream respects the
                        // configured limit.
                        let desired_concurrency: usize = get_image_service()
                            .map(|svc| svc.max_concurrent())
                            .unwrap_or(8);

                        // Fill pool with new requests if available
                        loop {
                            if inflight.len() >= desired_concurrency {
                                break;
                            }

                            let request = match get_image_service() {
                                Some(image_service) => {
                                    image_service.get_next_request()
                                }
                                _ => None,
                            };
                            let Some(request) = request else { break };

                            if let Some(image_service) = get_image_service() {
                                image_service.mark_loading(&request);
                            }

                            let (cancel_tx, cancel_rx) =
                                tokio::sync::oneshot::channel::<()>();
                            if let Some(image_service) = get_image_service() {
                                image_service.register_inflight_cancel(
                                    &request, cancel_tx,
                                );
                            } else {
                                drop(cancel_tx);
                            }

                            let authority_epoch = get_image_service()
                                .map(|service| service.authority_epoch())
                                .unwrap_or(0);
                            let api = Arc::clone(&api_service);
                            let srv = server_url.clone();
                            let disk_cache = disk_cache.clone();
                            let request_for_fetch = request.clone();
                            let request_for_cancel = request.clone();
                            let task = tokio::spawn(async move {
                                let fetch = async move {
                                    if srv.is_empty() {
                                        return MetadataMessage::UnifiedImageLoadFailed(request_for_fetch, "Content access verification requires a server".to_string());
                                    }
                                    let image_query = ImageQuery {
                                        iid: request_for_fetch.iid,
                                        imz: request_for_fetch.size,
                                    };

                                    // A cached readiness token is not a content grant.
                                    // Always verify the IID under the current account
                                    // before using disk art or a remembered blob token.
                                    let mut token: Option<String> = None;
                                    if token.is_none() {
                                        let mut batch =
                                            vec![request_for_fetch.clone()];
                                        if let Some(svc) = get_image_service() {
                                            batch.extend(
                                                svc.take_manifest_batch(15),
                                            );
                                        }

                                        let mut request_map: HashMap<(Uuid, ImageSize), ferrex_core::player_prelude::ImageRequest> =
                                            HashMap::with_capacity(batch.len());
                                        for req in &batch {
                                            request_map.insert(
                                                (req.iid, req.size),
                                                req.clone(),
                                            );
                                        }

                                        let manifest_request =
                                            ImageManifestRequest {
                                                requests: batch
                                                    .iter()
                                                    .map(|r| {
                                                        ImageManifestItem {
                                                            iid: r.iid,
                                                            imz: r.size,
                                                        }
                                                    })
                                                    .collect(),
                                            };

                                        let manifest = api
                                            .as_ref()
                                            .post_image_manifest(
                                                manifest_request,
                                            )
                                            .await;

                                        match manifest {
                                            Ok(manifest) => {
                                                if get_image_service()
                                                    .is_none_or(|service| {
                                                        service
                                                            .authority_epoch()
                                                            != authority_epoch
                                                    })
                                                {
                                                    return MetadataMessage::NoOp;
                                                }
                                                if let Some(svc) =
                                                    get_image_service()
                                                {
                                                    for result in
                                                        manifest.results
                                                    {
                                                        let req = request_map
                                                            .get(&(result.iid, result.imz))
                                                            .cloned()
                                                            .unwrap_or_else(|| {
                                                                ImageRequest::new(
                                                                    result.iid,
                                                                    result.imz,
                                                                )
                                                            });

                                                        match result.status {
                                                            ImageManifestStatus::Ready { token, .. } => {
                                                                svc.set_ready_token(&req, token);
                                                                if req.iid != request_for_fetch.iid
                                                                    || req.size != request_for_fetch.size
                                                                {
                                                                    svc.request_image(req);
                                                                }
                                                            }
                                                            ImageManifestStatus::Pending { .. } => {
                                                                svc.mark_pending(&req);
                                                            }
                                                            ImageManifestStatus::Missing { reason } => {
                                                                if req.iid == request_for_fetch.iid
                                                                    && req.size == request_for_fetch.size
                                                                {
                                                                    return MetadataMessage::UnifiedImageLoadFailed(
                                                                        request_for_fetch,
                                                                        reason,
                                                                    );
                                                                }
                                                                svc.mark_failed(&req, reason);
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                return MetadataMessage::UnifiedImageLoadFailed(
                                                    request_for_fetch,
                                                    format!("Image manifest failed: {e}"),
                                                );
                                            }
                                        }

                                        token = get_image_service().and_then(
                                            |svc| {
                                                svc.ready_token(
                                                    &request_for_fetch,
                                                )
                                            },
                                        );
                                    }

                                    let Some(token) = token else {
                                        if let Some(svc) = get_image_service() {
                                            svc.mark_pending(
                                                &request_for_fetch,
                                            );
                                        }
                                        return MetadataMessage::NoOp;
                                    };

                                    if let Some(cache) = disk_cache.as_ref()
                                        && let Some(bytes) = cache
                                            .read_bytes(&request_for_fetch)
                                            .await
                                    {
                                        if encoded_image_is_readable(&bytes) {
                                            return match decode_off_runtime(request_for_fetch.clone(), bytes, authority_epoch).await {
                                                Ok((handle, estimated_bytes)) => MetadataMessage::UnifiedImageLoaded(request_for_fetch, handle, estimated_bytes, authority_epoch),
                                                Err(e) => MetadataMessage::UnifiedImageLoadFailed(request_for_fetch, e),
                                            };
                                        }
                                        // An entry that is not a readable image would otherwise be
                                        // served (blank) on every load. Drop it and fetch again.
                                        log::warn!(
                                            "discarding unreadable cached image (iid={}, size={:?}, {} bytes)",
                                            request_for_fetch.iid,
                                            request_for_fetch.size,
                                            bytes.len()
                                        );
                                        cache.remove(&request_for_fetch).await;
                                    }

                                    let blob_path = replace_param(
                                        v1::images::BLOB_ITEM,
                                        "{token}",
                                        &token,
                                    );
                                    let full_url =
                                        format!("{}{}", srv, blob_path);

                                    let bytes = match api
                                        .as_ref()
                                        .get_bytes(&blob_path, None)
                                        .await
                                    {
                                        Ok(bytes) => bytes,
                                        Err(e) => {
                                            let msg = format!(
                                                "Image download failed with url: {}\n Error: {}",
                                                full_url, e
                                            );
                                            log::error!("{}", msg);
                                            log_fetch_failure_once(
                                                image_query,
                                                &full_url,
                                            );
                                            return MetadataMessage::UnifiedImageLoadFailed(
                                                request_for_fetch,
                                                msg,
                                            );
                                        }
                                    };

                                    let byte_len = bytes.len();
                                    if byte_len == 0 {
                                        let msg = format!(
                                            "Image request failed with url {} and ImageQuery {:#?}",
                                            full_url, image_query
                                        );
                                        log_fetch_failure_once(
                                            image_query,
                                            &full_url,
                                        );
                                        return MetadataMessage::UnifiedImageLoadFailed(
                                            request_for_fetch,
                                            msg,
                                        );
                                    }

                                    // Reject bodies that are not readable images before they are cached
                                    // or decoded: a bad entry would otherwise be served on every load.
                                    if !encoded_image_is_readable(&bytes) {
                                        let msg = format!(
                                            "Response is not a readable image for url {} ({} bytes)",
                                            full_url, byte_len
                                        );
                                        log::error!("{}", msg);
                                        crate::infra::image_log::log_fetch_failure_once(
                                            image_query,
                                            &full_url,
                                        );
                                        return MetadataMessage::UnifiedImageLoadFailed(
                                            request_for_fetch,
                                            msg,
                                        );
                                    }

                                    if let Some(cache) = disk_cache.as_ref() {
                                        cache
                                            .write_bytes(
                                                &request_for_fetch,
                                                &bytes,
                                            )
                                            .await;
                                    }

                                    match decode_off_runtime(
                                        request_for_fetch.clone(),
                                        bytes,
                                        authority_epoch,
                                    )
                                    .await
                                    {
                                        Ok((handle, estimated_bytes)) => {
                                            MetadataMessage::UnifiedImageLoaded(
                                                request_for_fetch,
                                                handle,
                                                estimated_bytes,
                                                authority_epoch,
                                            )
                                        }
                                        Err(e) => {
                                            MetadataMessage::UnifiedImageLoadFailed(
                                                request_for_fetch,
                                                e,
                                            )
                                        }
                                    }
                                };

                                tokio::select! {
                                    _ = cancel_rx => {
                                        if let Some(image_service) = crate::infra::service_registry::get_image_service() {
                                            image_service.mark_cancelled(&request_for_cancel);
                                        }
                                        MetadataMessage::UnifiedImageCancelled(request_for_cancel)
                                    }
                                    msg = fetch => msg,
                                }
                            });

                            inflight.push(task);

                            // No artificial spawn gap - the concurrent limit already
                            // prevents overwhelming the server, and gaps add cumulative
                            // latency for large queues
                            last_spawn_time = Some(std::time::Instant::now());
                        }

                        // If any task finished, yield its message
                        if let Some(result) = inflight.next().await {
                            let msg = match result {
                                Ok(m) => m,
                                Err(e) => {
                                    log::error!(
                                        "Image fetch task join error: {}",
                                        e
                                    );
                                    MetadataMessage::NoOp
                                }
                            };

                            // Periodically adapt concurrency based on observed latency
                            // (runs roughly every 8 completions to avoid overhead)
                            static ADAPT_COUNTER: std::sync::atomic::AtomicU32 =
                                std::sync::atomic::AtomicU32::new(0);
                            if ADAPT_COUNTER.fetch_add(
                                1,
                                std::sync::atomic::Ordering::Relaxed,
                            ).is_multiple_of(8)
                                && let Some(svc) =
                                    crate::infra::service_registry::get_image_service()
                                {
                                    svc.adapt_concurrency();
                                }

                            return Some((
                                msg,
                                ImageLoaderState::Running {
                                    last_spawn_time,
                                    receiver,
                                    inflight,
                                },
                            ));
                        }

                        // A closed channel must end the stream without spinning.
                        receiver.recv().await?;

                        Some((
                            MetadataMessage::NoOp,
                            ImageLoaderState::Running {
                                last_spawn_time,
                                receiver,
                                inflight,
                            },
                        ))
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::testing::stubs::TestApiService;
    use futures::FutureExt;
    use std::time::Duration;

    #[tokio::test]
    async fn cold_home_poster_loads_after_interactive_sign_in() {
        use crate::connection::testing::{sign_in, signed_out};
        use crate::domains::metadata::update::update_metadata;
        use crate::infra::cache::PlayerDiskImageCacheLimits;
        use crate::infra::service_registry::init_registry;
        use crate::state::State;
        use ferrex_core::infra::cache::ImageCacheRoot;
        use ferrex_core::player_prelude::{
            ImageManifestResponse, ImageManifestResult, PosterSize,
        };
        use image::ImageEncoder;
        use tokio::io::{
            AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader,
        };

        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut state = Box::new(State::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        )));
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(
            PlayerDiskImageCache::try_new_for_root(
                ImageCacheRoot::new(dir.path().join("images")),
                PlayerDiskImageCacheLimits::defaults(),
            )
            .unwrap(),
        );
        state.disk_image_cache = Some(cache.clone());
        init_registry(state.image_service.clone());
        let loader = |state: &State| {
            Box::pin(image_loader_stream_concurrent(
                state.api_service.clone(),
                state.server_url.clone(),
                state.image_receiver.clone(),
                state.disk_image_cache.clone(),
            ))
        };

        // The app keys subscriptions by connection epoch. Let the signed-out
        // loader go idle, then replace it before Home has any image demand.
        signed_out(&mut state);
        let epoch = state.connection.epoch();
        let mut before = loader(&state);
        assert!(before.next().now_or_never().is_none());
        sign_in(&mut state);
        assert_ne!(epoch, state.connection.epoch());
        drop(before);
        let mut after = loader(&state);
        assert!(
            after.next().now_or_never().is_none(),
            "new loader stopped before Home arrived"
        );

        let request = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        assert!(cache.read_bytes(&request).await.is_none());
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[80; 24], 2, 3, image::ExtendedColorType::Rgba8)
            .unwrap();
        let manifest =
            rkyv::to_bytes::<rkyv::rancor::Error>(&ImageManifestResponse {
                results: vec![ImageManifestResult {
                    iid: request.iid,
                    imz: request.size,
                    status: ImageManifestStatus::Ready {
                        token: "abcd".into(),
                        byte_len: png.len() as u64,
                    },
                }],
            })
            .unwrap();
        let serve = async {
            for (expected, bytes) in [
                ("POST /api/v1/images/manifest ", manifest.as_slice()),
                ("GET /api/v1/images/blob/abcd ", png.as_slice()),
            ] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(expected), "{line}");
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
                socket.read_exact(&mut vec![0; length]).await.unwrap();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(bytes).await.unwrap();
            }
        };
        state.image_service.request_image(request.clone());
        let load = async {
            loop {
                let message = after.next().await.expect("loader ended");
                match message {
                    MetadataMessage::NoOp => continue,
                    MetadataMessage::UnifiedImageLoaded(..) => {
                        drop(update_metadata(&mut state, message));
                        break;
                    }
                    other => panic!("unexpected image result: {other:?}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(serve, load)
        })
        .await
        .expect("poster request stalled after sign-in");
        assert!(state.image_service.get(&request).is_some());
        assert_eq!(cache.read_bytes(&request).await.unwrap(), png);
        assert!(after.next().now_or_never().is_none());
    }

    #[test]
    fn only_readable_images_pass_the_cache_and_response_check() {
        use image::ImageEncoder;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[0u8; 4 * 2 * 3],
                2,
                3,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        assert!(encoded_image_is_readable(&png));

        assert!(!encoded_image_is_readable(b""));
        assert!(!encoded_image_is_readable(b"<html>502 Bad Gateway</html>"));
        assert!(!encoded_image_is_readable(b"{\"error\":\"unauthorized\"}"));
        // A right signature followed by garbage is not an image.
        let mut garbage = png[..8].to_vec();
        garbage.extend_from_slice(&[0u8; 64]);
        assert!(!encoded_image_is_readable(&garbage));
        // AVIF is accepted on its signature: this build cannot decode it.
        let mut avif = vec![0, 0, 0, 0x1c];
        avif.extend_from_slice(b"ftypavif");
        avif.extend_from_slice(&[0u8; 16]);
        assert!(encoded_image_is_readable(&avif));
    }

    #[tokio::test]
    async fn replacing_an_idle_loader_preserves_wakes_and_stops_on_close() {
        let api: Arc<dyn ApiService> = Arc::new(TestApiService::default());
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let loader = || {
            Box::pin(image_loader_stream_concurrent(
                api.clone(),
                String::new(),
                receiver.clone(),
                None,
            ))
        };
        let mut old = loader();
        assert!(old.next().now_or_never().is_none());
        let mut next = loader();
        assert!(next.next().now_or_never().is_none());
        sender.send(()).unwrap();
        drop(old);
        tokio::time::timeout(Duration::from_secs(1), async {
            assert!(matches!(next.next().await, Some(MetadataMessage::NoOp)));
            assert!(next.next().now_or_never().is_none());
            drop(sender);
            assert!(next.next().await.is_none());
            assert!(loader().next().await.is_none());
        })
        .await
        .expect("a replaced or disconnected image stream stalled");
    }

    #[tokio::test]
    async fn off_runtime_decode_keeps_the_rgba_handle_and_plate_analysis() {
        use crate::infra::service_registry::init_registry;
        use ferrex_model::image::PosterSize;
        use image::ImageEncoder;
        use image::codecs::png::PngEncoder;

        let (service, _wake) = UnifiedImageService::new(8);
        let service = Arc::new(service);
        init_registry(Arc::clone(&service));

        let (width, height) = (32u32, 18u32);
        let rgba: Vec<u8> = (0..width * height)
            .flat_map(|i| [(i % 256) as u8, 96, 160, 255])
            .collect();
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .expect("encode png");

        let request =
            ImageRequest::new(Uuid::nil(), ImageSize::Poster(PosterSize::W185));
        let (_handle, estimated_bytes) = decode_off_runtime(
            request.clone(),
            encoded,
            service.authority_epoch(),
        )
        .await
        .expect("decode on the blocking pool");

        assert_eq!(estimated_bytes, u64::from(width * height * 4));
        // The blocking thread has no test registry of its own, so this fails
        // if the service is looked up there instead of passed in.
        assert!(service.get_theater_plate_analysis(&request).is_some());
    }
}
