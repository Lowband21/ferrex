use super::MetadataMessage;

use crate::domains::metadata::image_service::UnifiedImageService;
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
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::Semaphore;
use uuid::Uuid;

/// Creates a subscription for loading images from the server
pub(crate) fn image_loading(
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>>,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> Subscription<MetadataMessage> {
    // Subscription data that includes both ID and context
    #[derive(Debug, Clone)]
    struct ImageLoaderSubscription {
        id: u64,
        api_service: Arc<dyn ApiService>,
        server_url: String,
        receiver: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>>,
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
    wake_receiver_arc: Arc<
        Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    >,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> impl futures::Stream<Item = MetadataMessage> {
    enum ImageLoaderState {
        Running {
            last_spawn_time: Option<std::time::Instant>,
            receiver: Option<tokio::sync::mpsc::UnboundedReceiver<()>>,
            inflight:
                FuturesUnordered<tokio::task::JoinHandle<MetadataMessage>>,
        },
    }

    log::debug!("image_loader_stream (concurrent): Creating stream");

    stream::unfold(
        ImageLoaderState::Running {
            last_spawn_time: None,
            receiver: None,
            inflight: FuturesUnordered::new(),
        },
        move |state| {
            let server_url = server_url.clone();
            let api_service = Arc::clone(&api_service);
            let wake_receiver_arc = Arc::clone(&wake_receiver_arc);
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

                        // No tasks: wait for wake-up
                        if receiver.is_none()
                            && let Ok(mut guard) = wake_receiver_arc.lock()
                            && let Some(res) = guard.take()
                        {
                            receiver = Some(res);
                        }
                        // A subscription owns the receiver after taking it.
                        // Replacement subscriptions cannot reclaim a dropped
                        // receiver, and a closed channel cannot wake us again.
                        // End either stream instead of producing ready NoOps.
                        receiver.as_mut()?.recv().await?;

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
    async fn image_loader_terminates_without_a_live_wake_receiver() {
        let api: Arc<dyn ApiService> = Arc::new(TestApiService::default());
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        drop(sender);

        // Replacing the emulator leaves no receiver in retained State. A
        // disconnected receiver has the same terminal behavior; neither may
        // continuously produce NoOp events and prevent the UI from settling.
        for receiver in [None, Some(receiver)] {
            let stream = image_loader_stream_concurrent(
                Arc::clone(&api),
                String::new(),
                Arc::new(Mutex::new(receiver)),
                None,
            );
            futures::pin_mut!(stream);
            assert!(
                tokio::time::timeout(Duration::from_secs(1), stream.next())
                    .await
                    .expect("a terminal wake receiver must not block")
                    .is_none(),
                "a terminal wake receiver must not produce NoOp messages"
            );
        }

        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let stream = image_loader_stream_concurrent(
            api,
            String::new(),
            Arc::new(Mutex::new(Some(receiver))),
            None,
        );
        futures::pin_mut!(stream);
        assert!(stream.next().now_or_never().is_none());
        sender.send(()).unwrap();
        assert!(matches!(stream.next().await, Some(MetadataMessage::NoOp)));
        assert!(stream.next().now_or_never().is_none());
        drop(sender);
        assert!(stream.next().await.is_none());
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
