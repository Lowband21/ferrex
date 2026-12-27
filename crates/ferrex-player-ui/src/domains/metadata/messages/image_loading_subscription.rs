use super::MetadataMessage;

use crate::domains::metadata::{
    ImageWakeReceiver,
    image_service::{ImageFailure, UnifiedImageService},
};
use crate::infra::cache::handle_from_encoded_bytes;
use crate::infra::image_log::log_fetch_failure_once;
use crate::infra::service_registry::get_image_service;
use crate::infra::{cache::PlayerDiskImageCache, services::api::ApiService};

use ferrex_core::api::routes::{utils::replace_param, v1};
use ferrex_core::player_prelude::{
    ImageManifestItem, ImageManifestRequest, ImageManifestResponse,
    ImageManifestStatus, TheaterPlateAnalyzer, TheaterPlateImage,
    TheaterPlateSourceContext, TheaterPlateViewport,
};

use ferrex_model::ImageRequest;
use ferrex_model::{ImageSize, image::ImageQuery};

use futures::{
    StreamExt,
    stream::{self, FuturesUnordered},
};

use iced::Subscription;
use std::sync::{Arc, LazyLock};
use tokio::sync::{OwnedMutexGuard, Semaphore, mpsc::UnboundedReceiver};
#[cfg(test)]
use uuid::Uuid;

/// Creates a subscription for loading images from the server
pub(crate) fn image_loading(
    epoch: u64,
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: ImageWakeReceiver,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> Subscription<MetadataMessage> {
    // Subscription data that includes both ID and context
    #[derive(Debug, Clone)]
    struct ImageLoaderSubscription {
        epoch: u64,
        api_service: Arc<dyn ApiService>,
        server_url: String,
        receiver: ImageWakeReceiver,
        disk_cache: Option<Arc<PlayerDiskImageCache>>,
    }

    impl PartialEq for ImageLoaderSubscription {
        fn eq(&self, other: &Self) -> bool {
            self.epoch == other.epoch && self.server_url == other.server_url
        }
    }
    impl Eq for ImageLoaderSubscription {}

    impl std::hash::Hash for ImageLoaderSubscription {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            self.epoch.hash(state);
            self.server_url.hash(state);
        }
    }

    let subscription = ImageLoaderSubscription {
        epoch,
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
            sub.epoch,
            Arc::clone(&sub.api_service),
            sub.server_url.clone(),
            Arc::clone(&sub.receiver),
            sub.disk_cache.clone(),
        )
    })
}

pub(crate) fn cache_theater_plate_analysis_from_handle(
    image_service: &UnifiedImageService,
    request: &ImageRequest,
    handle: &iced::widget::image::Handle,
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

    use iced::widget::image::Handle;
    // Small images have already been decoded for repeated atlas uploads.
    // Only a backdrop needs a temporary analysis buffer. A failed eager
    // decode also yields Bytes, so do not retry that same decoder here.
    let backdrop;
    let (width, height, rgba) = match handle {
        Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } => (*width, *height, pixels.as_ref()),
        Handle::Bytes(_, bytes)
            if matches!(request.size, ImageSize::Backdrop(_)) =>
        {
            let decoded = match image::load_from_memory(bytes) {
                Ok(decoded) => decoded,
                Err(error) => {
                    log::debug!(
                        "Backdrop analysis failed to decode (iid={}, size={:?}, err={error})",
                        request.iid,
                        request.size
                    );
                    return;
                }
            };
            backdrop = decoded.into_rgba8();
            (
                backdrop.width(),
                backdrop.height(),
                backdrop.as_raw().as_slice(),
            )
        }
        _ => return,
    };
    let context = TheaterPlateSourceContext::backdrop(
        request.clone(),
        TheaterPlateViewport::new(width, height),
    );

    match TheaterPlateAnalyzer::default()
        .analyze(TheaterPlateImage::rgba8(width, height, rgba), context)
    {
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
) -> Result<(iced::widget::image::Handle, u64), ImageFailure> {
    // Resolve the service here: the registry is per thread in unit tests.
    let image_service = get_image_service();
    let permit = DECODE_SLOTS
        .acquire()
        .await
        .map_err(|_| ImageFailure::Invalid)?;

    tokio::task::spawn_blocking(move || {
        // Keep the slot until the decode ends, even if the fetch is cancelled.
        let _permit = permit;
        let (handle, estimated_bytes) =
            handle_from_encoded_bytes(&request, bytes);
        if let Some(image_service) = image_service {
            cache_theater_plate_analysis_from_handle(
                &image_service,
                &request,
                &handle,
                epoch,
            );
        }
        (handle, estimated_bytes)
    })
    .await
    .map_err(|_| ImageFailure::Invalid)
}

fn image_loader_stream_concurrent(
    epoch: u64,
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
            epoch,
            api_service.clone(),
            server_url.clone(),
            receiver,
            disk_cache.clone(),
        )
    })
}

// Only requests admitted to the pool share a manifest. A fresh response
// under this login is required even when the bytes are cached on disk.
const MANIFEST_BATCH: usize = 16;
type Downloads = FuturesUnordered<tokio::task::JoinHandle<MetadataMessage>>;

struct ImageSource {
    epoch: u64,
    api: Arc<dyn ApiService>,
    server_url: String,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
}

fn status_for<'a>(
    manifest: &'a ImageManifestResponse,
    request: &ImageRequest,
) -> Option<&'a ImageManifestStatus> {
    // Both fields must match exactly, independent of response order.
    // An absent or ambiguous result cannot authorize a disk read.
    let mut matches = manifest
        .results
        .iter()
        .filter(|item| item.iid == request.iid && item.imz == request.size);
    let status = &matches.next()?.status;
    matches.next().is_none().then_some(status)
}

fn image_failure(
    error: ferrex_player_foundation::repository::RepositoryError,
) -> ImageFailure {
    use ferrex_player_foundation::repository::RepositoryError as E;
    match error {
        E::RetryAfter { delay, .. } => ImageFailure::Throttled(delay),
        E::HttpStatus { status: 401, .. } => ImageFailure::AwaitingAccess,
        E::HttpStatus { status: 429, .. } => {
            ImageFailure::Throttled(std::time::Duration::from_secs(30))
        }
        E::HttpStatus {
            status: 408 | 425 | 500..=599,
            ..
        }
        | E::QueryFailed(_) => ImageFailure::Transient,
        E::HttpStatus {
            status: 404 | 410, ..
        } => ImageFailure::Invalid,
        E::HttpStatus { .. } => ImageFailure::Refused,
        _ => ImageFailure::Invalid,
    }
}

impl ImageSource {
    async fn manifest(
        self: Arc<Self>,
        requests: Vec<ImageManifestItem>,
    ) -> Result<Arc<ImageManifestResponse>, ImageFailure> {
        if self.server_url.is_empty() {
            return Err(ImageFailure::Refused);
        }
        self.api
            .post_image_manifest(ImageManifestRequest { requests })
            .await
            .map(Arc::new)
            .map_err(image_failure)
    }

    fn fill_slots(
        self: &Arc<Self>,
        service: &Arc<UnifiedImageService>,
        inflight: &mut Downloads,
        cap: usize,
    ) {
        use futures::FutureExt;
        while inflight.len() < cap {
            let slots = (cap - inflight.len()).min(MANIFEST_BATCH);
            let epoch = self.epoch;
            let mut batch = Vec::with_capacity(slots);
            for _ in 0..slots {
                let Some(item) = service.start_download(epoch) else {
                    break;
                };
                batch.push(item);
            }
            if batch.is_empty() {
                break;
            }

            let items = batch
                .iter()
                .map(|(r, _)| ImageManifestItem {
                    iid: r.iid,
                    imz: r.size,
                })
                .collect();
            let lookup = self.clone().manifest(items).shared();
            for (request, cancel) in batch {
                let source = self.clone();
                let service = service.clone();
                let lookup = lookup.clone();
                inflight.push(tokio::spawn(async move {
                    let fetch = async {
                        if service.authority_epoch() != epoch {
                            return MetadataMessage::NoOp;
                        }
                        let response = lookup.await;
                        if service.authority_epoch() != epoch {
                            return MetadataMessage::NoOp;
                        }
                        source.resolve(request.clone(), response).await
                    };
                    // Cancelling one poster drops only its interest in the
                    // lookup. The last consumer cancels the shared request.
                    tokio::select! {
                        biased;
                        _ = cancel => MetadataMessage::UnifiedImageCancelled(
                            request.clone(), epoch
                        ),
                        message = fetch => message,
                    }
                }));
            }
        }
    }

    async fn resolve(
        &self,
        request: ImageRequest,
        response: Result<Arc<ImageManifestResponse>, ImageFailure>,
    ) -> MetadataMessage {
        let epoch = self.epoch;
        let result = match response {
            Ok(page) => match status_for(&page, &request) {
                Some(ImageManifestStatus::Ready { token, .. })
                    if !token.is_empty() =>
                {
                    self.download(&request, token).await
                }
                Some(ImageManifestStatus::Pending { retry_after_ms }) => {
                    return MetadataMessage::UnifiedImagePending(
                        request,
                        *retry_after_ms,
                        epoch,
                    );
                }
                Some(ImageManifestStatus::Missing { .. }) => {
                    Err(ImageFailure::Missing)
                }
                _ => Err(ImageFailure::Invalid),
            },
            Err(error) => Err(error),
        };
        match result {
            Ok((handle, bytes)) => MetadataMessage::UnifiedImageLoaded(
                request, handle, bytes, epoch,
            ),
            Err(error) => {
                MetadataMessage::UnifiedImageLoadFailed(request, error, epoch)
            }
        }
    }

    async fn download(
        &self,
        request: &ImageRequest,
        token: &str,
    ) -> Result<(iced::widget::image::Handle, u64), ImageFailure> {
        if let Some(cache) = self.disk_cache.as_ref()
            && let Some(bytes) = cache.read_bytes(request).await
        {
            if encoded_image_is_readable(&bytes) {
                return decode_off_runtime(request.clone(), bytes, self.epoch)
                    .await;
            }
            log::warn!(
                "discarding unreadable cached image (iid={}, size={:?}, {} bytes)",
                request.iid,
                request.size,
                bytes.len()
            );
            cache.remove(request).await;
        }

        let blob_path = replace_param(v1::images::BLOB_ITEM, "{token}", token);
        let image_query = ImageQuery {
            iid: request.iid,
            imz: request.size,
        };
        let bytes =
            self.api.get_bytes(&blob_path, None).await.map_err(|e| {
                log_fetch_failure_once(image_query, v1::images::BLOB_ITEM);
                image_failure(e)
            })?;
        // Reject invalid responses before caching or decoding.
        if !encoded_image_is_readable(&bytes) {
            log_fetch_failure_once(image_query, v1::images::BLOB_ITEM);
            return Err(ImageFailure::Invalid);
        }
        if let Some(cache) = self.disk_cache.as_ref() {
            cache.write_bytes(request, &bytes).await;
        }
        decode_off_runtime(request.clone(), bytes, self.epoch).await
    }
}

fn run_image_loader(
    epoch: u64,
    api_service: Arc<dyn ApiService>,
    server_url: String,
    receiver: OwnedMutexGuard<UnboundedReceiver<()>>,
    disk_cache: Option<Arc<PlayerDiskImageCache>>,
) -> impl futures::Stream<Item = MetadataMessage> {
    let source = Arc::new(ImageSource {
        epoch,
        api: api_service,
        server_url,
        disk_cache,
    });
    stream::unfold(
        (receiver, Downloads::new(), 0_u8),
        move |(mut receiver, mut inflight, completed)| {
            let source = source.clone();
            async move {
                loop {
                    let service = get_image_service();
                    if service
                        .as_ref()
                        .is_some_and(|s| s.authority_epoch() != source.epoch)
                    {
                        return None;
                    }
                    let cap =
                        service.as_ref().map_or(0, |s| s.max_concurrent());
                    if let Some(s) = service.as_ref() {
                        source.fill_slots(s, &mut inflight, cap);
                    }
                    if inflight.is_empty() {
                        receiver.recv().await?;
                        while receiver.try_recv().is_ok() {}
                        return Some((
                            MetadataMessage::NoOp,
                            (receiver, inflight, completed),
                        ));
                    }
                    // Admit visible work into free slots while an unrelated
                    // slow request is still outstanding.
                    let result = tokio::select! {
                        biased;
                        next = inflight.next() => next?,
                        _ = receiver.recv(), if !receiver.is_closed()
                            && inflight.len() < cap => {
                            while receiver.try_recv().is_ok() {}
                            continue;
                        }
                    };
                    let message = result.unwrap_or_else(|error| {
                        log::error!("Image fetch task join error: {error}");
                        MetadataMessage::NoOp
                    });
                    if completed.is_multiple_of(8)
                        && let Some(service) = service
                    {
                        service.adapt_concurrency();
                    }
                    return Some((
                        message,
                        (receiver, inflight, completed.wrapping_add(1)),
                    ));
                }
            }
        },
    )
}

#[cfg(test)]
mod batch_tests;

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
                state.image_service.authority_epoch(),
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
                0,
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
        // Use a unique leading palette bin. Equal populations can select
        // different dominant colors in independent runs of the analyzer.
        let rgba: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                if i < width * height * 3 / 4 {
                    [40 + (i % 16) as u8, 96, 176, 255]
                } else {
                    [156, 158, 150, 255]
                }
            })
            .collect();
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .expect("encode png");

        use iced::widget::image::Handle;
        for size in [
            ImageSize::Poster(PosterSize::W185),
            ImageSize::thumbnail(),
            ImageSize::backdrop(),
        ] {
            let request = ImageRequest::new(Uuid::new_v4(), size);
            let (handle, estimated_bytes) = decode_off_runtime(
                request.clone(),
                encoded.clone(),
                service.authority_epoch(),
            )
            .await
            .expect("decode on the blocking pool");
            match handle {
                Handle::Rgba { pixels, .. }
                    if !matches!(size, ImageSize::Backdrop(_)) =>
                {
                    assert_eq!(pixels.as_ref(), rgba.as_slice());
                    assert_eq!(estimated_bytes, u64::from(width * height * 4));
                }
                Handle::Bytes(_, bytes)
                    if matches!(size, ImageSize::Backdrop(_)) =>
                {
                    assert_eq!(bytes.as_ref(), encoded.as_slice());
                    assert_eq!(estimated_bytes, encoded.len() as u64);
                }
                _ => panic!("unexpected image residency for {size:?}"),
            }
            let expected = TheaterPlateAnalyzer::default()
                .analyze(
                    TheaterPlateImage::rgba8(width, height, &rgba),
                    TheaterPlateSourceContext::backdrop(
                        request.clone(),
                        TheaterPlateViewport::new(width, height),
                    ),
                )
                .unwrap();
            assert_eq!(
                service.get_theater_plate_analysis(&request),
                Some(expected)
            );
        }
    }
}
