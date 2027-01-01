use dashmap::DashMap;
use ferrex_core::player_prelude::{
    ImageRequest, TheaterPlateAnalysis, TheaterPlateAnalysisCache,
    TheaterPlateColor,
};
use iced::widget::image::Handle;
use log::{info, warn};
use priority_queue::PriorityQueue;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

use crate::infra::runtime_config::image_ram;
use ferrex_player_foundation::units::ByteSize;
use ferrex_player_metadata::constants::{
    image::{IMAGE_MAX_RETRY_ATTEMPTS, IMAGE_RETRY_THROTTLE},
    memory_usage,
};

#[cfg(target_os = "linux")]
use libc;

#[derive(Debug, Clone, Copy)]
pub enum FirstDisplayHint {
    FlipOnce,
    FastThenSlow,
}

/// The recovery policy for an unsuccessful manifest or image transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageFailure {
    /// Retry a failed transfer under the ordinary cap.
    Transient,
    /// Wait at least this long before attempting the request again.
    Throttled(Duration),
    /// The manifest reports a missing image. Wait for an image-ready event.
    Missing,
    /// A bad token or unreadable image gets one manifest recheck.
    Invalid,
    /// Only verified session recovery can wake an authentication miss.
    AwaitingAccess,
    /// A non-retryable HTTP response, including forbidden access.
    Refused,
}

#[derive(Debug, Clone)]
pub enum LoadState {
    Loading,
    Loaded(Handle),
    Failed(ImageFailure),
    Pending { retry_after: Duration },
}

#[derive(Debug)]
pub struct ImageEntry {
    pub state: LoadState,
    pub last_accessed: Instant,
    pub loaded_at: Option<Instant>,
    pub requested_at: Option<Instant>,
    pub loading_started_at: Option<Instant>,
    pub first_displayed_at: Option<Instant>,
    pub retry_count: u8,
    pub last_failure: Option<Instant>,
    pub first_display_hint: Option<FirstDisplayHint>,
    pub estimated_bytes: ByteSize,
}

impl ImageEntry {
    /// The timer and queue admission must agree, including at the retry cap.
    fn retry_at(&self) -> Option<Instant> {
        let delay = match self.state {
            LoadState::Pending { retry_after } => retry_after,
            LoadState::Failed(ImageFailure::Transient)
                if self.retry_count < IMAGE_MAX_RETRY_ATTEMPTS =>
            {
                IMAGE_RETRY_THROTTLE
            }
            LoadState::Failed(ImageFailure::Throttled(delay))
                if self.retry_count < IMAGE_MAX_RETRY_ATTEMPTS =>
            {
                delay.max(IMAGE_RETRY_THROTTLE)
            }
            // One new manifest in case a blob was replaced or truncated.
            LoadState::Failed(ImageFailure::Invalid)
                if self.retry_count < 2 =>
            {
                IMAGE_RETRY_THROTTLE
            }
            _ => return None,
        };
        self.last_failure?.checked_add(delay)
    }
}

#[derive(Debug)]
struct ActiveDownload {
    started: Instant,
    ready: bool,
}

#[derive(Debug, Default)]
struct PendingImages {
    ordered: PriorityQueue<ImageRequest, u8>,
    /// Only queued Browse posters which have no other consumer. Protected
    /// by the admission lock, so a jump can never cancel an active download.
    browse_only: HashSet<ImageRequest>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Demand {
    Shared,
    BrowseCard,
    BrowseWindow,
}

#[derive(Debug, Clone)]
pub struct UnifiedImageService {
    // Single cache for all images
    cache: Arc<DashMap<ImageRequest, ImageEntry>>,
    authority_epoch: Arc<AtomicU64>,
    retries_paused: Arc<AtomicBool>,

    // Priority queue for pending loads (using u8 priority, higher is better)
    queue: Arc<Mutex<PendingImages>>,

    // Currently loading requests
    loading: Arc<DashMap<ImageRequest, ActiveDownload>>,

    // Channel for wake-up signals to notify loader of new requests
    load_sender: mpsc::UnboundedSender<()>,

    // Maximum concurrent loads
    max_concurrent: Arc<AtomicUsize>,
    concurrency_ceiling: usize,

    // Cancellation handles for in-flight downloads
    inflight_cancellers: Arc<DashMap<ImageRequest, oneshot::Sender<()>>>,

    // Rolling telemetry for latency and depth tracking
    telemetry: Arc<Telemetry>,

    // Counter for proportional retry scheduling
    // Every Nth request allows a retry slot to prevent starvation
    retry_slot_counter: Arc<AtomicUsize>,

    // Estimated resident bytes held by loaded image handles in this cache.
    last_known_ram_usage: Arc<AtomicU64>,

    // Hard cap for loaded images in RAM (best-effort, enforced via eviction).
    ram_max_bytes: Arc<AtomicU64>,

    // CPU analysis/downsample sidecars for Theater Plate detail backgrounds.
    theater_plate_analysis_cache: Arc<Mutex<TheaterPlateAnalysisCache>>,
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl UnifiedImageService {
    /// Direct ingress runs 64 handlers per peer. Keep 16 available for
    /// playback, navigation, control streams and session verification even
    /// on a fast LAN where the adaptive loader would climb back to 128.
    pub(crate) fn for_route(
        direct: bool,
    ) -> (Self, mpsc::UnboundedReceiver<()>) {
        let ceiling = if direct {
            48.min(Self::MAX_CONCURRENT)
        } else {
            Self::MAX_CONCURRENT
        };
        let (mut service, receiver) = Self::new(ceiling);
        service.concurrency_ceiling = ceiling;
        (service, receiver)
    }

    pub fn new(max_concurrent: usize) -> (Self, mpsc::UnboundedReceiver<()>) {
        let max_concurrent = if crate::WEBOS {
            max_concurrent.min(Self::MAX_CONCURRENT)
        } else {
            max_concurrent
        };
        let (load_sender, load_receiver) = mpsc::unbounded_channel();

        let service = Self {
            cache: Arc::new(DashMap::new()),
            authority_epoch: Arc::new(AtomicU64::new(0)),
            retries_paused: Arc::new(AtomicBool::new(false)),
            queue: Default::default(),
            loading: Arc::new(DashMap::new()),
            load_sender,
            max_concurrent: Arc::new(AtomicUsize::new(max_concurrent)),
            concurrency_ceiling: Self::MAX_CONCURRENT,
            inflight_cancellers: Arc::new(DashMap::new()),
            telemetry: Arc::new(Telemetry::default()),
            retry_slot_counter: Arc::new(AtomicUsize::new(0)),
            last_known_ram_usage: Arc::new(AtomicU64::new(0)),
            ram_max_bytes: Arc::new(AtomicU64::new(image_ram(
                memory_usage::MAX_RAM_BYTES,
            ))),
            theater_plate_analysis_cache: Arc::new(Mutex::new(
                TheaterPlateAnalysisCache::default(),
            )),
        };

        (service, load_receiver)
    }

    pub fn authority_epoch(&self) -> u64 {
        self.authority_epoch.load(Ordering::Acquire)
    }

    pub fn revoke_content_access(&self) {
        // Admission and revocation share this lock. A retired loader can
        // neither consume the next account's demand nor leave Loading
        // entries behind after we have cleared the old account.
        let mut queue =
            self.queue.lock().unwrap_or_else(|err| err.into_inner());
        self.authority_epoch.fetch_add(1, Ordering::AcqRel);
        let requests: Vec<_> = self
            .inflight_cancellers
            .iter()
            .map(|entry| entry.key().clone())
            .collect();
        for request in requests {
            self.cancel_inflight(&request);
        }
        self.cache.clear();
        self.loading.clear();
        queue.ordered.clear();
        queue.browse_only.clear();
        drop(queue);
        if let Ok(mut analysis) = self.theater_plate_analysis_cache.lock() {
            *analysis = TheaterPlateAnalysisCache::default();
        }
        self.last_known_ram_usage.store(0, Ordering::Release);
    }

    pub fn get_theater_plate_analysis(
        &self,
        request: &ImageRequest,
    ) -> Option<TheaterPlateAnalysis> {
        self.theater_plate_analysis_cache
            .lock()
            .ok()
            .and_then(|mut cache| cache.get(request).cloned())
    }

    /// Read one colour without cloning the downsample on each animation frame.
    pub(crate) fn theater_plate_accent(
        &self,
        request: &ImageRequest,
    ) -> Option<TheaterPlateColor> {
        let cache = self.theater_plate_analysis_cache.lock().ok()?;
        Some(cache.peek(request)?.palette.accent)
    }

    pub fn cache_theater_plate_analysis(
        &self,
        request: ImageRequest,
        analysis: TheaterPlateAnalysis,
        epoch: u64,
    ) {
        if let Ok(mut cache) = self.theater_plate_analysis_cache.lock() {
            if epoch == self.authority_epoch() {
                cache.insert(request, analysis);
            }
        }
    }

    /// Events cover the entire authorized catalog. Wake only requests the
    /// player made. An event may arrive before an older Pending response.
    pub fn image_ready(&self, request: ImageRequest) {
        if let Some(mut active) = self.loading.get_mut(&request) {
            active.ready = true;
            return;
        }
        let retry = self.cache.get_mut(&request).is_some_and(|mut entry| {
            match entry.state {
                LoadState::Pending { .. }
                | LoadState::Failed(
                    ImageFailure::Missing
                    | ImageFailure::Invalid
                    | ImageFailure::Transient,
                ) => {
                    entry.state = LoadState::Pending {
                        retry_after: Duration::ZERO,
                    };
                    entry.last_failure = Some(Instant::now());
                    entry.retry_count = 0;
                    true
                }
                _ => false,
            }
        });
        if retry {
            self.request_image(request);
        }
    }

    /// Maximum allowed concurrent loads for the unified image service.
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent.load(Ordering::SeqCst)
    }

    /// Hard cap for loaded image handles held in RAM (best-effort).
    pub fn set_ram_max_bytes(&self, byte_size: ByteSize) {
        self.ram_max_bytes
            .store(image_ram(byte_size.as_bytes()), Ordering::SeqCst);
        self.enforce_ram_budget();
    }

    pub fn ram_max_bytes(&self) -> u64 {
        self.ram_max_bytes.load(Ordering::Relaxed)
    }

    pub fn resident_bytes(&self) -> ByteSize {
        ByteSize::from_bytes(self.last_known_ram_usage.load(Ordering::Relaxed))
    }

    /// Touch a loaded entry to keep it warm for LRU eviction.
    ///
    /// This is throttled by `min_interval` to avoid excessive churn.
    pub fn touch_loaded(&self, request: &ImageRequest, min_interval: Duration) {
        let mut entry = match self.cache.get_mut(request) {
            Some(entry) => entry,
            None => return,
        };
        if !matches!(entry.state, LoadState::Loaded(_)) {
            return;
        }
        let now = Instant::now();
        if now.duration_since(entry.last_accessed) >= min_interval {
            entry.last_accessed = now;
        }
    }

    pub fn get(&self, request: &ImageRequest) -> Option<Handle> {
        #[cfg(any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ))]
        profiling::scope!("ImageService::get");

        self.cache
            .get(request)
            .and_then(|entry| match &entry.state {
                LoadState::Loaded(handle) => Some(handle.clone()),
                _ => None,
            })
    }

    /// Get image with load time for animation decisions
    /// Returns (Handle, Option<load_time>) where load_time is when the image was loaded from server
    pub fn get_with_load_time(
        &self,
        request: &ImageRequest,
    ) -> Option<(Handle, Option<std::time::Instant>)> {
        self.cache
            .get(request)
            .and_then(|entry| match &entry.state {
                LoadState::Loaded(handle) => {
                    Some((handle.clone(), entry.loaded_at))
                }
                _ => None,
            })
    }

    /// Get image with load time and consume any first-display hint.
    pub fn take_loaded_entry(
        &self,
        request: &ImageRequest,
    ) -> Option<(Handle, Option<std::time::Instant>, Option<FirstDisplayHint>)>
    {
        let mut entry = self.cache.get_mut(request)?;
        let handle = match &entry.state {
            LoadState::Loaded(handle) => handle.clone(),
            _ => return None,
        };

        let now = Instant::now();
        entry.last_accessed = now;

        // If this is the first time the UI consumes this texture,
        // record it and provide a one-time flip by default (unless set explicitly).
        let mut newly_displayed_duration = None;
        let default_first_hint = if entry.first_displayed_at.is_none() {
            entry.first_displayed_at = Some(now);
            if let Some(loaded_at) = entry.loaded_at {
                newly_displayed_duration =
                    Some(now.saturating_duration_since(loaded_at));
            }
            Some(FirstDisplayHint::FlipOnce)
        } else {
            None
        };
        let loaded_at = entry.loaded_at;
        let hint = entry.first_display_hint.take().or(default_first_hint);
        drop(entry);

        if let Some(duration) = newly_displayed_duration {
            self.telemetry.record_display_latency(duration);
        }

        Some((handle, loaded_at, hint))
    }

    pub fn request_image(&self, request: ImageRequest) {
        #[cfg(any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ))]
        profiling::scope!("ImageService::request_image");

        self.request_group([request], Demand::Shared);
    }

    /// Make a window of requests available together. The loader can take
    /// their common manifest immediately, without a timer on single loads.
    pub(crate) fn request_images(&self, requests: Vec<ImageRequest>) {
        if !requests.is_empty() {
            self.request_group(requests, Demand::Shared);
        }
    }

    /// A cache miss from a single widget may retry or upgrade a poster,
    /// without replacing the rest of the window.
    pub(crate) fn request_browse_poster(&self, request: ImageRequest) {
        self.request_group([request], Demand::BrowseCard);
    }

    pub(crate) fn replace_browse_posters(&self, window: Vec<ImageRequest>) {
        self.request_group(window, Demand::BrowseWindow);
    }

    fn request_group(
        &self,
        requests: impl IntoIterator<Item = ImageRequest>,
        demand: Demand,
    ) {
        let epoch = self.authority_epoch();
        let Ok(mut queue) = self.queue.lock() else {
            return;
        };
        if epoch != self.authority_epoch() {
            return;
        }
        let mut changed = false;
        let mut keep = HashSet::new();
        for request in requests {
            if demand == Demand::BrowseWindow {
                keep.insert(request.clone());
            }
            changed |= self.enqueue(&mut queue, request, demand);
        }
        if demand == Demand::BrowseWindow {
            let PendingImages {
                ordered,
                browse_only,
            } = &mut *queue;
            browse_only.retain(|key| {
                if keep.contains(key) {
                    return true;
                }
                ordered.remove(key);
                false
            });
        }
        drop(queue);
        if changed && let Err(error) = self.load_sender.send(()) {
            log::error!("Failed to wake image loader: {error}");
        }
    }

    pub(crate) fn pause_retries(&self, paused: bool) {
        self.retries_paused.store(paused, Ordering::Release);
    }

    /// The same grant was verified again. Wake authentication misses and
    /// reset the transport budget. Pending and throttled deadlines stay put.
    pub(crate) fn authority_restored(&self) {
        for mut entry in self.cache.iter_mut() {
            match entry.state {
                LoadState::Failed(ImageFailure::Transient) => {
                    entry.retry_count = 0
                }
                LoadState::Failed(ImageFailure::AwaitingAccess) => {
                    entry.state = LoadState::Pending {
                        retry_after: Duration::ZERO,
                    };
                    entry.retry_count = 0;
                }
                _ => {}
            }
        }
    }

    pub(crate) fn next_retry(
        &self,
        window: &[ImageRequest],
    ) -> Option<Instant> {
        if window.is_empty() || self.retries_paused.load(Ordering::Acquire) {
            return None;
        }
        let queue = self.queue.lock().ok()?;
        window
            .iter()
            .filter_map(|request| {
                if queue.ordered.get_priority(request).is_some()
                    || self.loading.contains_key(request)
                {
                    return None;
                }
                self.cache.get(request)?.retry_at()
            })
            .min()
    }

    fn enqueue(
        &self,
        pending: &mut PendingImages,
        request: ImageRequest,
        demand: Demand,
    ) -> bool {
        if self.loading.contains_key(&request) {
            return false;
        }
        // Check if already cached
        if let Some(mut entry) = self.cache.get_mut(&request) {
            let now = std::time::Instant::now();

            // Don't retry if already loaded
            if matches!(entry.state, LoadState::Loaded(_)) {
                entry.last_accessed = now;
                return false;
            }

            if matches!(
                entry.state,
                LoadState::Failed(_) | LoadState::Pending { .. }
            ) && (self.retries_paused.load(Ordering::Acquire)
                || entry.retry_at().is_none_or(|at| at > now))
            {
                entry.last_accessed = now;
                return false;
            }

            // Record first time we saw a request for this image
            if entry.requested_at.is_none() {
                entry.requested_at = Some(now);
            }
            entry.last_accessed = now;
        }

        let priority = request.priority.weight();
        let PendingImages {
            ordered: queue,
            browse_only,
        } = pending;
        if let Some(&existing) = queue.get_priority(&request) {
            // A shared demand in either order protects this exact IID
            // and size, even if it doesn't increase the queue weight.
            if demand == Demand::Shared {
                browse_only.remove(&request);
            }
            if existing >= priority {
                return false;
            }
            queue.change_priority(&request, priority);
        } else {
            if demand != Demand::Shared {
                browse_only.insert(request.clone());
            }
            queue.push(request, priority);
        }
        true
    }

    pub fn mark_loading(&self, request: &ImageRequest) {
        let now = std::time::Instant::now();
        self.loading.insert(
            request.clone(),
            ActiveDownload {
                started: now,
                ready: false,
            },
        );
        let (
            existing_hint,
            existing_retry_count,
            existing_last_failure,
            existing_requested_at,
            existing_first_displayed,
            existing_estimated_bytes,
        ) = self
            .cache
            .get(request)
            .map(|entry| {
                (
                    entry.first_display_hint,
                    entry.retry_count,
                    entry.last_failure,
                    entry.requested_at,
                    entry.first_displayed_at,
                    entry.estimated_bytes,
                )
            })
            .unwrap_or((None, 0, None, Some(now), None, ByteSize::ZERO));
        self.cache.insert(
            request.clone(),
            ImageEntry {
                state: LoadState::Loading,
                last_accessed: now,
                loaded_at: None,
                requested_at: existing_requested_at.or(Some(now)),
                loading_started_at: Some(now),
                first_displayed_at: existing_first_displayed,
                retry_count: existing_retry_count,
                last_failure: existing_last_failure,
                first_display_hint: existing_hint,
                estimated_bytes: existing_estimated_bytes,
            },
        );
    }

    pub fn mark_loaded(
        &self,
        request: &ImageRequest,
        handle: Handle,
        estimated_bytes: u64,
    ) {
        let now = std::time::Instant::now();

        let (
            existing_hint,
            prev_requested,
            prev_loading_started,
            prev_first_displayed,
            prev_estimated_bytes,
        ) = {
            if let Some(entry) = self.cache.get(request) {
                (
                    entry.first_display_hint,
                    entry.requested_at,
                    entry.loading_started_at,
                    entry.first_displayed_at,
                    entry.estimated_bytes,
                )
            } else {
                (None, None, None, None, ByteSize::ZERO)
            }
        };

        //log::debug!("mark_loaded called for {:?}", request.media_id);
        //log::debug!("  - Setting loaded_at to: {:?}", now);

        self.cache.insert(
            request.clone(),
            ImageEntry {
                state: LoadState::Loaded(handle),
                last_accessed: now,
                loaded_at: Some(now),
                requested_at: prev_requested,
                loading_started_at: prev_loading_started,
                first_displayed_at: prev_first_displayed,
                retry_count: 0,
                last_failure: None,
                first_display_hint: existing_hint,
                estimated_bytes: ByteSize::from_bytes(estimated_bytes),
            },
        );
        self.finish_request(request);

        self.adjust_resident_bytes(
            prev_estimated_bytes.as_bytes(),
            estimated_bytes,
        );
        self.enforce_ram_budget();

        if let Some(started) = prev_loading_started {
            let since = now.saturating_duration_since(started);

            // Treat quick loads as immediate display candidates for telemetry.
            if since < Duration::from_secs(1) {
                self.telemetry.record_load_duration(
                    now.saturating_duration_since(started),
                );
            }
        }
    }

    pub fn mark_failed(&self, request: &ImageRequest, error: ImageFailure) {
        let now = std::time::Instant::now();
        let retry_count = match self.cache.get_mut(request) {
            Some(mut entry) => {
                // If this entry previously held a loaded handle, drop it and
                // account for released bytes so RAM budgeting stays consistent.
                if matches!(entry.state, LoadState::Loaded(_))
                    && entry.estimated_bytes > ByteSize::ZERO
                {
                    self.last_known_ram_usage.fetch_sub(
                        entry.estimated_bytes.as_bytes(),
                        Ordering::Relaxed,
                    );
                    entry.estimated_bytes = ByteSize::ZERO;
                }
                entry.state = LoadState::Failed(error);
                entry.retry_count = entry.retry_count.saturating_add(1);
                entry.last_failure = Some(now);
                entry.retry_count
            }
            _ => {
                let retry_count = 1;
                self.cache.insert(
                    request.clone(),
                    ImageEntry {
                        state: LoadState::Failed(error),
                        last_accessed: now,
                        loaded_at: None,
                        requested_at: Some(now),
                        loading_started_at: Some(now),
                        first_displayed_at: None,
                        retry_count,
                        last_failure: Some(now),
                        first_display_hint: None,
                        estimated_bytes: ByteSize::ZERO,
                    },
                );
                retry_count
            }
        };

        log::debug!("Image failed on attempt {retry_count}: {error:?}");
        if self.finish_request(request) {
            self.image_ready(request.clone());
        }
    }

    pub fn mark_pending(&self, request: &ImageRequest, retry_after_ms: u64) {
        // A readiness event can still wake the request immediately.
        let retry_after =
            Duration::from_millis(retry_after_ms).max(IMAGE_RETRY_THROTTLE);

        let now = std::time::Instant::now();
        match self.cache.get_mut(request) {
            Some(mut entry) => {
                if matches!(entry.state, LoadState::Loaded(_))
                    && entry.estimated_bytes > ByteSize::ZERO
                {
                    self.last_known_ram_usage.fetch_sub(
                        entry.estimated_bytes.as_bytes(),
                        Ordering::Relaxed,
                    );
                    entry.estimated_bytes = ByteSize::ZERO;
                }
                entry.state = LoadState::Pending { retry_after };
                entry.last_accessed = now;
                entry.last_failure = Some(now);
            }
            None => {
                self.cache.insert(
                    request.clone(),
                    ImageEntry {
                        state: LoadState::Pending { retry_after },
                        last_accessed: now,
                        loaded_at: None,
                        requested_at: Some(now),
                        loading_started_at: Some(now),
                        first_displayed_at: None,
                        retry_count: 0,
                        last_failure: Some(now),
                        first_display_hint: None,
                        estimated_bytes: ByteSize::ZERO,
                    },
                );
            }
        }
        if self.finish_request(request) {
            self.image_ready(request.clone());
        }
    }

    pub fn flag_first_display_hint(
        &self,
        request: &ImageRequest,
        hint: FirstDisplayHint,
    ) {
        if let Some(mut entry) = self.cache.get_mut(request) {
            entry.first_display_hint = Some(hint);
            return;
        }

        self.cache.insert(
            request.clone(),
            ImageEntry {
                state: LoadState::Loading,
                last_accessed: Instant::now(),
                loaded_at: None,
                requested_at: Some(Instant::now()),
                loading_started_at: Some(Instant::now()),
                first_displayed_at: None,
                retry_count: 0,
                last_failure: None,
                first_display_hint: Some(hint),
                estimated_bytes: ByteSize::ZERO,
            },
        );
    }

    pub fn mark_cancelled(&self, request: &ImageRequest) {
        let _ = self.remove_entry_and_account(request);
        self.finish_request(request);
    }

    pub(super) fn start_download(
        &self,
        epoch: u64,
    ) -> Option<(ImageRequest, oneshot::Receiver<()>)> {
        let mut queue = self.queue.lock().ok()?;
        if epoch != self.authority_epoch() {
            return None;
        }
        let request = self.dequeue(&mut queue)?;
        self.mark_loading(&request);
        let (tx, rx) = oneshot::channel();
        self.register_inflight_cancel(&request, tx);
        Some((request, rx))
    }

    pub fn get_next_request(&self) -> Option<ImageRequest> {
        let mut queue = self.queue.lock().ok()?;
        self.dequeue(&mut queue)
    }

    fn dequeue(&self, pending: &mut PendingImages) -> Option<ImageRequest> {
        let request = self.take_next(&mut pending.ordered)?;
        pending.browse_only.remove(&request);
        Some(request)
    }

    fn take_next(
        &self,
        queue: &mut PriorityQueue<ImageRequest, u8>,
    ) -> Option<ImageRequest> {
        // Enforce concurrency cap strictly
        if self.loading.len() >= self.max_concurrent.load(Ordering::SeqCst) {
            return None;
        }

        // Optimized strategy using iter() instead of pop-all-reinsert:
        // 1) Fast path: check if top item is fresh and not loading (O(1))
        // 2) Slow path: scan with iter() to find candidates (O(n) scan, O(log n) remove)
        // 3) Proportional scheduling: allow 20% of slots for retries

        // Fast path: check if the highest-priority item is immediately usable
        if let Some((top_request, _prio)) = queue.peek()
            && !self.loading.contains_key(top_request)
        {
            let retry_count = self
                .cache
                .get(top_request)
                .map(|e| e.retry_count)
                .unwrap_or(0);
            if retry_count == 0 {
                // Top item is fresh and not loading - use it directly
                return queue.pop().map(|(req, _)| req);
            }
        }

        // Slow path: scan for candidates without removing items
        let mut fresh_candidate: Option<ImageRequest> = None;
        let mut retry_candidate: Option<ImageRequest> = None;

        for (request, _prio) in queue.iter() {
            let is_loading = self.loading.contains_key(request);
            if is_loading {
                continue;
            }

            let retry_count =
                self.cache.get(request).map(|e| e.retry_count).unwrap_or(0);
            let is_fresh = retry_count == 0;

            if is_fresh && fresh_candidate.is_none() {
                fresh_candidate = Some(request.clone());
            } else if !is_fresh && retry_candidate.is_none() {
                retry_candidate = Some(request.clone());
            }

            // Early exit if we have both candidates
            if fresh_candidate.is_some() && retry_candidate.is_some() {
                break;
            }
        }

        // Proportional scheduling: 20% of slots go to retries
        // This prevents retry starvation during continuous scrolling
        let use_retry_slot = self.should_use_retry_slot();

        // If we have both candidates and this is a retry slot, prefer retry
        if use_retry_slot && let Some(ref retry) = retry_candidate {
            queue.remove(retry);
            return Some(retry.clone());
        }

        // Otherwise, prefer fresh candidate
        if let Some(ref fresh) = fresh_candidate {
            queue.remove(fresh);
            return Some(fresh.clone());
        }

        // Fall back to retry if no fresh available
        if let Some(ref retry) = retry_candidate {
            queue.remove(retry);
            return Some(retry.clone());
        }

        None
    }

    /// Determines if the current request slot should be used for a retry.
    /// Returns true for ~20% of calls (every 5th request).
    fn should_use_retry_slot(&self) -> bool {
        let counter = self.retry_slot_counter.fetch_add(1, Ordering::Relaxed);
        counter.is_multiple_of(5)
    }

    pub fn cleanup_stale_entries(&self, max_age: std::time::Duration) {
        let now = std::time::Instant::now();
        let mut to_remove = Vec::new();

        for entry in self.cache.iter() {
            if now.duration_since(entry.last_accessed) > max_age
                && (matches!(entry.state, LoadState::Failed(_))
                    || matches!(entry.state, LoadState::Pending { .. })
                    || (matches!(entry.state, LoadState::Loading)
                        && self.loading.get(entry.key()).is_none_or(|start| {
                            now.duration_since(start.started)
                                > std::time::Duration::from_secs(30)
                        })))
            {
                to_remove.push(entry.key().clone());
            }
        }

        for key in to_remove {
            let _ = self.remove_entry_and_account(&key);
            self.loading.remove(&key);
        }

        self.enforce_ram_budget();
    }

    fn adjust_resident_bytes(&self, prev: u64, next: u64) {
        if next == prev {
            return;
        }
        if next > prev {
            self.last_known_ram_usage
                .fetch_add(next - prev, Ordering::Relaxed);
        } else {
            self.last_known_ram_usage
                .fetch_sub(prev - next, Ordering::Relaxed);
        }
    }

    fn remove_entry_and_account(&self, request: &ImageRequest) -> u64 {
        let removed = self.cache.remove(request);
        if let Some((_key, entry)) = removed
            && matches!(entry.state, LoadState::Loaded(_))
            && entry.estimated_bytes > ByteSize::ZERO
        {
            let bytes = entry.estimated_bytes.as_bytes();
            self.last_known_ram_usage
                .fetch_sub(bytes, Ordering::Relaxed);
            bytes
        } else {
            0
        }
    }

    /// Enforce `ram_max_bytes` by evicting least-recently-accessed loaded entries.
    ///
    /// This is best-effort and intentionally simple: it prioritizes stability
    /// (no unbounded growth) over perfect LRU fidelity.
    pub fn enforce_ram_budget(&self) {
        self.trim_to(self.ram_max_bytes());
    }

    /// Drop old image handles and sidecars immediately without overwriting
    /// the configured cap or cancelling the current library's requests.
    pub fn memory_pressure(&self) {
        self.set_max_concurrent(
            Self::MIN_CONCURRENT.min(self.max_concurrent()),
        );
        if let Ok(mut analysis) = self.theater_plate_analysis_cache.lock() {
            *analysis = TheaterPlateAnalysisCache::default();
        }
        self.trim_to(self.ram_max_bytes().min(8 * 1024 * 1024));
    }

    fn trim_to(&self, max: u64) {
        let mut resident = self.last_known_ram_usage.load(Ordering::Relaxed);
        if resident <= max {
            return;
        }

        // When we are over budget, evict down to a lower "water mark" to avoid
        // immediately bouncing back over the cap on the next couple loads.
        //
        // This also tends to be more effective at reducing *observed* RSS on
        // many allocators because it frees a larger contiguous amount at once.
        let target = max.saturating_sub(max / 10); // 90%

        #[derive(Debug)]
        struct Candidate {
            request: ImageRequest,
            last_accessed: Instant,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for entry in self.cache.iter() {
            if matches!(entry.state, LoadState::Loaded(_)) {
                candidates.push(Candidate {
                    request: entry.key().clone(),
                    last_accessed: entry.last_accessed,
                });
            }
        }

        candidates.sort_by_key(|c| c.last_accessed);

        let mut removed = 0usize;
        let mut freed = 0u64;
        for cand in candidates {
            if resident <= target {
                break;
            }

            // Evict from the cache (dropping the handle) and update resident accounting.
            let evicted_bytes = self.remove_entry_and_account(&cand.request);

            if evicted_bytes > 0 {
                resident = resident.saturating_sub(evicted_bytes);
                freed = freed.saturating_add(evicted_bytes);
                removed += 1;
            } else {
                // Even if the size estimate is zero, keep going to ensure we
                // don't get stuck above the cap.
                removed += 1;
            }
        }

        // Re-read the authoritative resident estimate after evictions.
        resident = self.last_known_ram_usage.load(Ordering::Relaxed);

        if freed > 0 {
            info!(
                "Image RAM cap: evicted {} images (~{:.1}MiB) => {:.1}MiB / {:.1}MiB",
                removed,
                ByteSize::from_bytes(freed).as_mib(),
                ByteSize::from_bytes(resident).as_mib(),
                ByteSize::from_bytes(max).as_mib(),
            );

            // Best-effort: try to encourage the allocator to return freed pages
            // back to the OS on Linux/glibc. This helps the *process RSS* match
            // the image cache budget more closely.
            //
            // This is intentionally coarse-grained to avoid performance cliffs.
            #[cfg(target_os = "linux")]
            {
                const TRIM_THRESHOLD_BYTES: u64 = 32 * 1024 * 1024; // 32MiB
                if freed >= TRIM_THRESHOLD_BYTES {
                    // SAFETY: malloc_trim is a C API; it is safe to call as a best-effort hint.
                    // It returns non-zero if it released memory.
                    let trimmed = unsafe { libc::malloc_trim(0) };
                    if trimmed != 0 {
                        log::debug!(
                            "Image RAM cap: malloc_trim freed pages back to OS (freed_est≈{:.1}MiB)",
                            ByteSize::from_bytes(freed).as_mib()
                        );
                    }
                }
            }
        } else {
            warn!(
                "Image RAM cap: attempted eviction of {} images but freed 0 bytes (resident {:.1}MiB / cap {:.1}MiB)",
                removed,
                ByteSize::from_bytes(resident).as_mib(),
                ByteSize::from_bytes(max).as_mib(),
            );
        }

        self.cache.shrink_to_fit();
    }

    /// Returns the current number of queued requests (not counting those already loading).
    /// Lock contention is reported as an empty queue so callers can keep rendering.
    pub fn queue_len(&self) -> usize {
        if let Ok(queue) = self.queue.lock() {
            queue.ordered.len()
        } else {
            0
        }
    }

    // === PR1 support APIs for Planner (snapshots and helpers) ===

    /// The loaded set the snapshot used to clone every tick (verbatim former
    /// loop), kept for equivalence tests and before/after timing.
    #[cfg(test)]
    pub(crate) fn loaded_requests_for_tests(
        &self,
    ) -> std::collections::HashSet<ImageRequest> {
        let mut loaded = std::collections::HashSet::new();
        for entry in self.cache.iter() {
            if matches!(entry.state, LoadState::Loaded(_)) {
                loaded.insert(entry.key().clone());
            }
        }
        loaded
    }

    /// Immutable snapshot of the service state for planning purposes.
    ///
    /// Loaded entries are deliberately not collected: the cache can hold
    /// thousands of them, and the planner only needs [`Self::is_loaded`] for
    /// its few desired requests.
    pub fn snapshot_state(&self) -> ServiceStateSnapshot {
        // Loading set
        let mut loading = std::collections::HashSet::new();
        for entry in self.loading.iter() {
            loading.insert(entry.key().clone());
        }

        // Queued set (best-effort)
        let mut queued = std::collections::HashSet::new();
        if let Ok(queue) = self.queue.lock() {
            // Iterate items; clone keys
            for (k, _p) in queue.ordered.iter() {
                queued.insert(k.clone());
            }
        }

        let in_flight = self.loading.len();
        let queue_depth = self.queue_len();
        self.telemetry.record_state(in_flight, queue_depth);

        ServiceStateSnapshot {
            loading,
            queued,
            in_flight,
            queue_depth,
        }
    }

    /// Helper: check if a request is already loaded.
    pub fn is_loaded(&self, request: &ImageRequest) -> bool {
        self.cache
            .get(request)
            .map(|e| matches!(e.state, LoadState::Loaded(_)))
            .unwrap_or(false)
    }

    /// Helper: check if a request is currently loading.
    pub fn is_loading(&self, request: &ImageRequest) -> bool {
        self.loading.contains_key(request)
    }

    /// Helper: get the timestamp when a request entered the loading state.
    pub fn loading_started_at(
        &self,
        request: &ImageRequest,
    ) -> Option<Instant> {
        self.loading.get(request).map(|entry| entry.started)
    }

    /// Helper: check if a request is queued.
    pub fn is_queued(&self, request: &ImageRequest) -> bool {
        if let Ok(queue) = self.queue.lock() {
            queue.ordered.get_priority(request).is_some()
        } else {
            false
        }
    }

    /// Adjust maximum concurrent loads.
    pub fn set_max_concurrent(&self, n: usize) {
        self.max_concurrent
            .store(n.clamp(1, self.concurrency_ceiling), Ordering::SeqCst);
    }

    /// Outer bounds for adaptive image loading concurrency.
    const MIN_CONCURRENT: usize = if crate::WEBOS { 2 } else { 8 };
    const MAX_CONCURRENT: usize = if crate::WEBOS { 4 } else { 128 };

    /// Adjusts concurrency based on observed load latency.
    /// Uses a target-relative approach: compares current latency to a learned baseline.
    /// Includes hysteresis to prevent oscillation and faster convergence when far from target.
    pub fn adapt_concurrency(&self) {
        let Some(median_ms) = self.telemetry.median_load_ms() else {
            return; // Not enough samples yet
        };

        log::trace!("median_ms: {}", median_ms);

        let current = self.max_concurrent.load(Ordering::Relaxed);
        let queue_depth = self.queue_len();

        // Safety: if queue is backing up significantly, reduce concurrency regardless of latency
        // This catches cases where high concurrency causes system-wide slowdown
        if queue_depth > 100 && current > Self::MIN_CONCURRENT {
            let reduced = (current / 2).max(Self::MIN_CONCURRENT);

            if reduced < (self.concurrency_ceiling - Self::MIN_CONCURRENT) / 4 {
                log::warn!(
                    "Setting poster concurrency below 25% maximum due to queue backup: {} → {} (queue backup: {} items)",
                    current,
                    reduced,
                    queue_depth
                );
            }
            self.max_concurrent.store(reduced, Ordering::SeqCst);
            return;
        }

        // Target latency: we want sub-200ms loads for good UX
        // - Below 80ms: definitely have headroom, can increase
        // - Above 400ms: definitely saturated, should decrease
        // - 120-400ms: stable zone with hysteresis
        const TARGET_LOW_MS: u64 = 40;
        const TARGET_HIGH_MS: u64 = 200;

        // Calculate adjustment magnitude based on how far we are from target
        // Faster convergence when clearly outside the stable zone
        let new_concurrent = if median_ms < TARGET_LOW_MS {
            // Well below target - increase, faster if very low latency
            let step = if median_ms < TARGET_LOW_MS / 2 { 2 } else { 1 };
            (current + step).min(self.concurrency_ceiling)
        } else if median_ms > TARGET_HIGH_MS {
            // Well above target - decrease, faster if very high latency
            let step = if median_ms > TARGET_HIGH_MS * 2 { 2 } else { 1 };
            current.saturating_sub(step).max(Self::MIN_CONCURRENT)
        } else {
            // In stable zone - no change (hysteresis)
            current
        };

        if new_concurrent != current {
            log::debug!(
                "Adaptive concurrency: {} → {} (median latency {}ms, queue {})",
                current,
                new_concurrent,
                median_ms,
                queue_depth
            );
            self.max_concurrent.store(new_concurrent, Ordering::SeqCst);
        }
    }

    /// Register a cancellation sender for an in-flight request.
    pub fn register_inflight_cancel(
        &self,
        request: &ImageRequest,
        sender: oneshot::Sender<()>,
    ) {
        self.inflight_cancellers.insert(request.clone(), sender);
    }

    /// The loader can drain the last wake before a UI result frees a
    /// slot. Signal again if more images are waiting to be admitted.
    fn finish_request(&self, request: &ImageRequest) -> bool {
        self.inflight_cancellers.remove(request);
        let active = self.loading.remove(request);
        if active.is_some() && self.queue_len() > 0 {
            let _ = self.load_sender.send(());
        }
        active.is_some_and(|(_, load)| load.ready)
    }

    /// Request cancellation of an in-flight download; returns true if a signal was sent.
    pub fn cancel_inflight(&self, request: &ImageRequest) -> bool {
        if let Some((_, sender)) = self.inflight_cancellers.remove(request) {
            let _ = sender.send(());
            true
        } else {
            false
        }
    }

    /// Remove a request from the pending queue.
    pub fn remove_from_queue(&self, request: &ImageRequest) -> bool {
        if let Ok(mut queue) = self.queue.lock() {
            queue.browse_only.remove(request);
            queue.ordered.remove(request).is_some()
        } else {
            false
        }
    }
}

/// Read-only snapshot of the unified image service state for planning/diffing.
#[derive(Debug, Clone)]
pub struct ServiceStateSnapshot {
    pub loading: std::collections::HashSet<ImageRequest>,
    pub queued: std::collections::HashSet<ImageRequest>,
    pub in_flight: usize,
    pub queue_depth: usize,
}

#[derive(Debug, Default)]
struct Telemetry {
    load_ms: Mutex<VecDeque<u64>>,
    display_ms: Mutex<VecDeque<u64>>,
    max_queue_depth: AtomicUsize,
    max_in_flight: AtomicUsize,
}

impl Telemetry {
    const WINDOW: usize = 128;

    fn push(data: &mut VecDeque<u64>, value: u64) {
        data.push_back(value);
        if data.len() > Self::WINDOW {
            data.pop_front();
        }
    }

    fn record_load_duration(&self, duration: std::time::Duration) {
        let value = duration.as_millis() as u64;
        if let Ok(mut data) = self.load_ms.lock() {
            Self::push(&mut data, value);
        }
    }

    fn record_display_latency(&self, duration: std::time::Duration) {
        let value = duration.as_millis() as u64;
        if let Ok(mut data) = self.display_ms.lock() {
            Self::push(&mut data, value);
        }
    }

    fn record_state(&self, in_flight: usize, queue_depth: usize) {
        self.max_in_flight.fetch_max(in_flight, Ordering::Relaxed);
        let previous = self
            .max_queue_depth
            .fetch_max(queue_depth, Ordering::Relaxed);
        if queue_depth > previous {
            log::info!(
                "Poster provider queue depth high watermark: {} (in-flight={})",
                queue_depth,
                in_flight
            );
        }
    }

    fn percentile(sorted: &[u64], pct: f64) -> u64 {
        if sorted.is_empty() {
            return 0;
        }
        let rank = ((sorted.len() as f64 - 1.0) * pct).round() as usize;
        sorted[rank.min(sorted.len() - 1)]
    }

    /// Returns the median load latency in ms, or None if insufficient samples.
    fn median_load_ms(&self) -> Option<u64> {
        let data = self.load_ms.lock().ok()?;
        if data.len() < 8 {
            return None;
        }
        let mut sorted: Vec<u64> = data.iter().copied().collect();
        sorted.sort_unstable();
        Some(Self::percentile(&sorted, 0.5))
    }
}

#[cfg(test)]
mod tests {
    use super::UnifiedImageService;
    use ferrex_core::player_prelude::ImageRequest;
    use ferrex_model::image::{ImageSize, PosterSize};
    use ferrex_player_foundation::units::ByteSize;
    use iced::widget::image::Handle;
    use std::time::Duration;
    use uuid::Uuid;

    #[test]
    fn replacing_browse_drops_only_unstarted_exclusive_demand() {
        use ferrex_core::player_prelude::Priority;
        let (service, _wake) = UnifiedImageService::new(1);
        let poster = || {
            ImageRequest::new(
                Uuid::new_v4(),
                ImageSize::Poster(PosterSize::W185),
            )
        };
        let [kept, old, shared_before, shared_after, active] =
            std::array::from_fn(|_| poster());
        let larger =
            ImageRequest::new(old.iid, ImageSize::Poster(PosterSize::W342));
        service.replace_browse_posters(vec![active.clone()]);
        let (admitted, mut token) =
            service.start_download(service.authority_epoch()).unwrap();
        assert_eq!(admitted, active);
        service.request_images(vec![shared_before.clone(), larger.clone()]);
        service.replace_browse_posters(vec![
            shared_before.clone(),
            shared_after.clone(),
            old.clone(),
            kept.clone(),
        ]);
        service.request_image(
            shared_after.clone().with_priority(Priority::Background),
        );
        service.request_browse_poster(old.clone());
        service.replace_browse_posters(vec![kept.clone()]);
        assert!(!service.is_queued(&old));
        assert!(service.is_queued(&kept));
        for _ in 0..20 {
            service.replace_browse_posters((0..25).map(|_| poster()).collect());
            assert_eq!(service.queue_len(), 28);
        }
        service.replace_browse_posters(vec![]);
        assert_eq!(
            service.snapshot_state().queued,
            std::collections::HashSet::from([
                shared_before,
                shared_after,
                larger
            ])
        );
        assert!(service.is_loading(&active));
        assert!(matches!(
            token.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        service.request_browse_poster(old.clone());
        service.revoke_content_access();
        service.request_image(old.clone());
        service.replace_browse_posters(vec![]);
        assert_eq!(service.get_next_request(), Some(old));
    }

    #[test]
    fn one_wake_for_a_window_including_duplicates_and_upgrades() {
        use ferrex_core::player_prelude::Priority;
        let (service, mut wake) = UnifiedImageService::new(4);
        let req = || {
            ImageRequest::new(
                Uuid::new_v4(),
                ImageSize::Poster(PosterSize::W185),
            )
        };
        let [front, back, pending, done, active] =
            std::array::from_fn(|_| req());
        service.mark_loaded(&done, rgba_handle(2, 2), 16);
        service.mark_pending(&pending, 5000);
        service.mark_loading(&active);
        let window = vec![
            back.clone().with_priority(Priority::Preload),
            front.clone().with_priority(Priority::Preload),
            front.clone().with_priority(Priority::Visible),
            front.clone().with_priority(Priority::Preload),
            pending,
            done,
            active,
        ];
        service.request_images(window.clone());
        service.request_images(window);
        assert!(wake.try_recv().is_ok());
        assert!(wake.try_recv().is_err());
        assert_eq!(service.queue_len(), 2);
        assert_eq!(service.get_next_request(), Some(front));
        assert_eq!(service.get_next_request(), Some(back));
    }

    fn rgba_handle(width: u32, height: u32) -> Handle {
        let bytes = vec![0u8; (width * height * 4) as usize];
        Handle::from_rgba(width, height, bytes)
    }

    #[test]
    fn a_fast_direct_library_keeps_capacity_for_playback_after_adaptation() {
        for direct in [true, false] {
            let (service, _receiver) = UnifiedImageService::for_route(direct);
            service.set_max_concurrent(8);
            for _ in 0..100 {
                service
                    .telemetry
                    .record_load_duration(Duration::from_millis(5));
                service.adapt_concurrency();
            }
            for _ in 0..128 {
                service.request_image(ImageRequest::new(
                    Uuid::new_v4(),
                    ImageSize::Poster(PosterSize::W185),
                ));
            }
            let mut admitted = 0;
            while let Some(next) = service.get_next_request() {
                service.mark_loading(&next);
                admitted += 1;
            }
            assert_eq!(
                admitted,
                if crate::WEBOS {
                    4
                } else if direct {
                    48
                } else {
                    128
                }
            );
            assert_eq!(service.queue_len(), 128 - admitted);
        }
    }

    #[test]
    fn only_verified_access_can_wake_an_authentication_miss() {
        use super::ImageFailure;
        let (service, _wake) = UnifiedImageService::new(2);
        let image = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let window = std::slice::from_ref(&image);
        service.mark_failed(&image, ImageFailure::AwaitingAccess);
        service.image_ready(image.clone());
        service.request_image(image.clone());
        assert_eq!(service.queue_len(), 0);
        assert_eq!(service.next_retry(window), None);
        service.authority_restored();
        assert!(service.next_retry(window).is_some());
        service.request_image(image.clone());
        assert_eq!(service.get_next_request(), Some(image));
    }

    #[test]
    fn recovery_reopens_only_the_current_transient_budget() {
        use super::{IMAGE_MAX_RETRY_ATTEMPTS, ImageFailure};
        use std::time::Instant;
        let (service, _wake) = UnifiedImageService::new(4);
        let [transient, missing, invalid, refused, pending, throttled] =
            std::array::from_fn(|_| {
                ImageRequest::new(
                    Uuid::new_v4(),
                    ImageSize::Poster(PosterSize::W185),
                )
            });
        let window = vec![
            transient.clone(),
            missing.clone(),
            invalid.clone(),
            refused.clone(),
        ];
        let old = Instant::now() - Duration::from_secs(12);
        for (request, failure) in window.iter().zip([
            ImageFailure::Transient,
            ImageFailure::Missing,
            ImageFailure::Invalid,
            ImageFailure::Refused,
        ]) {
            for _ in 0..IMAGE_MAX_RETRY_ATTEMPTS {
                service.mark_loading(request);
                service.mark_failed(request, failure);
            }
            service.cache.get_mut(request).unwrap().last_failure = Some(old);
        }
        service.mark_pending(&pending, 60_000);
        service.mark_failed(
            &throttled,
            ImageFailure::Throttled(Duration::from_secs(35)),
        );
        let waiting = [pending, throttled];
        let due = service.next_retry(&waiting).unwrap();
        assert_eq!(service.next_retry(&window), None);
        service.request_images(window.clone());
        assert_eq!(service.queue_len(), 0);
        service.pause_retries(true);
        service.authority_restored();
        assert_eq!(service.next_retry(&window), None);
        service.request_images(window.clone());
        assert_eq!(service.queue_len(), 0);
        service.pause_retries(false);
        assert_eq!(service.next_retry(&waiting), Some(due));
        assert!(service.next_retry(&window).unwrap() <= Instant::now());
        service.request_images(window.clone());
        assert_eq!(
            service.next_retry(&window),
            None,
            "no wake for queued work"
        );
        assert_eq!(service.get_next_request(), Some(transient.clone()));
        assert_eq!(service.queue_len(), 0);
        service.mark_loading(&transient);
        service.mark_loaded(&transient, rgba_handle(1, 1), 4);
        service.authority_restored();
        assert_eq!(service.next_retry(&window), None);
        service.image_ready(refused);
        assert_eq!(service.queue_len(), 0);
        service.image_ready(missing.clone());
        assert_eq!(service.get_next_request(), Some(missing));
        service.revoke_content_access();
        service.authority_restored();
        assert_eq!(service.next_retry(&waiting), None);
        assert!(service.get(&transient).is_none());
    }

    #[test]
    fn image_ready_wakes_a_probe_held_by_the_server_retry_interval() {
        let (service, _wake) = UnifiedImageService::new(2);
        let image = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        service.mark_loading(&image);
        service.mark_pending(&image, 10_000);
        service.cache.get_mut(&image).unwrap().last_failure =
            Some(std::time::Instant::now() - Duration::from_secs(2));
        service.request_image(image.clone());
        assert!(service.get_next_request().is_none());
        service.image_ready(image.clone());
        assert_eq!(service.get_next_request().as_ref(), Some(&image));
    }

    #[test]
    fn ready_events_only_wake_a_requested_image_even_when_the_probe_is_late() {
        let (service, _rx) = UnifiedImageService::new(2);
        let image = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        service.image_ready(image.clone());
        assert!(
            service.get_next_request().is_none(),
            "unrelated library activity"
        );
        service.mark_loading(&image);
        service.image_ready(image.clone());
        assert!(service.get_next_request().is_none(), "no double download");
        service.mark_pending(&image, 60_000);
        assert_eq!(service.get_next_request(), Some(image.clone()));
        service.mark_loading(&image);
        service.mark_loaded(&image, rgba_handle(1, 1), 4);
        service.image_ready(image);
        assert!(service.get_next_request().is_none(), "loaded art stays put");
    }

    #[test]
    fn retired_loader_cannot_take_a_new_accounts_request() {
        let (service, _wake) = UnifiedImageService::new(2);
        let image = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let old = service.authority_epoch();
        service.request_image(image.clone());
        let (_, mut first) = service.start_download(old).unwrap();
        service.revoke_content_access();
        assert_eq!(first.try_recv(), Ok(()));

        service.request_image(image.clone());
        assert!(service.start_download(old).is_none());
        let (admitted, _rx) =
            service.start_download(service.authority_epoch()).unwrap();
        assert_eq!(admitted, image);
        service.request_image(image.clone());
        assert!(!service.is_queued(&image));
        assert!(service.is_loading(&image));
    }

    #[test]
    fn account_revocation_drops_resident_art_and_pending_downloads() {
        let (service, _receiver) = UnifiedImageService::new(4);
        let request = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let epoch = service.authority_epoch();
        service.mark_loaded(&request, rgba_handle(1, 1), 4);
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        service.register_inflight_cancel(&request, sender);
        assert!(service.get(&request).is_some());
        service.revoke_content_access();
        assert_ne!(service.authority_epoch(), epoch);
        assert!(service.get(&request).is_none());
        assert!(receiver.try_recv().is_ok());
        assert!(service.get_next_request().is_none());
    }

    #[test]
    fn memory_pressure_returns_room_without_changing_the_budget() {
        let (svc, _rx) = UnifiedImageService::new(48);
        let mib = 1024 * 1024;
        svc.set_ram_max_bytes(ByteSize::from_bytes(512 * mib));
        let cap = svc.ram_max_bytes();
        assert_eq!(cap, if crate::WEBOS { 48 } else { 512 } * mib);
        for _ in 0..15 {
            let req = ImageRequest::new(
                Uuid::new_v4(),
                ImageSize::Poster(PosterSize::W185),
            );
            svc.mark_loaded(&req, rgba_handle(1, 1), 4 * mib);
        }
        assert!(svc.resident_bytes().as_bytes() <= cap);
        assert!(svc.resident_bytes().as_bytes() > 8 * mib);
        svc.memory_pressure();
        assert!(svc.resident_bytes().as_bytes() <= 8 * mib);
        assert_eq!(svc.ram_max_bytes(), cap);
        assert_eq!(svc.max_concurrent(), UnifiedImageService::MIN_CONCURRENT);
    }

    #[test]
    fn evicts_least_recently_accessed_until_under_cap() {
        let (svc, _rx) = UnifiedImageService::new(4);

        // Prevent eviction while loading so we can arrange access timestamps deterministically.
        svc.set_ram_max_bytes(ByteSize::from_bytes(10_000));

        let a = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let b = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let c = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );

        let per_image = 10u32 * 10u32 * 4u32; // RGBA
        let per_image = per_image as u64;

        svc.mark_loaded(&a, rgba_handle(10, 10), per_image);
        svc.mark_loaded(&b, rgba_handle(10, 10), per_image);
        svc.mark_loaded(&c, rgba_handle(10, 10), per_image);

        let now = std::time::Instant::now();
        if let Some(mut entry) = svc.cache.get_mut(&a) {
            entry.last_accessed = now - Duration::from_secs(30);
        }
        if let Some(mut entry) = svc.cache.get_mut(&b) {
            entry.last_accessed = now - Duration::from_secs(20);
        }
        if let Some(mut entry) = svc.cache.get_mut(&c) {
            entry.last_accessed = now - Duration::from_secs(10);
        }

        // Total = 3 * 400 = 1200 bytes. Cap at 500 => should evict A then B, keeping C.
        svc.set_ram_max_bytes(ByteSize::from_bytes(500));

        assert!(svc.get(&c).is_some());
        assert!(svc.get(&a).is_none());
        assert!(svc.get(&b).is_none());
        assert!(svc.resident_bytes().as_bytes() <= 500);
    }

    #[test]
    fn evicts_one_when_slightly_over_cap() {
        let (svc, _rx) = UnifiedImageService::new(4);

        svc.set_ram_max_bytes(ByteSize::from_bytes(10_000));

        let old = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );
        let new = ImageRequest::new(
            Uuid::new_v4(),
            ImageSize::Poster(PosterSize::W185),
        );

        let per_image = 10u32 * 10u32 * 4u32; // RGBA
        let per_image = per_image as u64;

        svc.mark_loaded(&old, rgba_handle(10, 10), per_image);
        svc.mark_loaded(&new, rgba_handle(10, 10), per_image);

        let now = std::time::Instant::now();
        if let Some(mut entry) = svc.cache.get_mut(&old) {
            entry.last_accessed = now - Duration::from_secs(30);
        }
        if let Some(mut entry) = svc.cache.get_mut(&new) {
            entry.last_accessed = now - Duration::from_secs(10);
        }

        // Total = 800 bytes; cap at 600 => should evict only the oldest entry.
        svc.set_ram_max_bytes(ByteSize::from_bytes(600));

        assert!(svc.get(&new).is_some());
        assert!(svc.get(&old).is_none());
        assert!(svc.resident_bytes().as_bytes() <= 600);
    }
}
