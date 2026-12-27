mod access_index;
mod eviction;
pub(crate) mod stats;

use ferrex_core::{
    error::MediaError,
    infra::cache::{
        ImageBlobStore, ImageCacheKey, ImageCacheRoot, image_cache_key_for,
    },
    player_prelude::ImageRequest,
};

use crate::infra::units::ByteSize;
use access_index::{AccessIndex, KeyDigest, write_snapshot_sync};
use eviction::{EvictionReason, plan_evictions};
use ferrex_player_metadata::constants::memory_usage;
use stats::{PlayerDiskImageCacheStats, PlayerDiskImageCacheStatsSnapshot};

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dashmap::{DashMap, try_result::TryResult};
use directories::ProjectDirs;
use sha2::Digest;
use tokio::sync::Mutex;

#[derive(Debug)]
struct IndexedUsageBytes(AtomicU64);

impl IndexedUsageBytes {
    fn new(initial: u64) -> Self {
        Self(AtomicU64::new(initial))
    }

    fn load(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    fn store(&self, value: u64) {
        self.0.store(value, Ordering::Relaxed);
    }

    fn add_saturating(&self, add: u64) {
        let mut current = self.load();
        loop {
            let next = current.saturating_add(add);
            match self.0.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(observed) => current = observed,
            }
        }
    }

    fn sub_saturating(&self, sub: u64) {
        let mut current = self.load();
        loop {
            let next = current.saturating_sub(sub);
            match self.0.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(observed) => current = observed,
            }
        }
    }
}

/// What the construction-time eviction pass would have seen, kept until the
/// deferred first pass runs so that pass decides exactly as it did when it ran
/// synchronously inside construction. The limits are not part of it: the pass
/// uses those in force when it runs, which are the ones that somebody chose.
#[derive(Debug)]
struct InitialPassInputs {
    /// Wall-clock time at construction; TTL ages are measured against it.
    now_ms: u64,
    /// Second, untouched load of the persisted access index. Reads served
    /// before the first pass touch the live index, which must not rescue an
    /// entry the construction-time pass would already have evicted.
    access_index: AccessIndex,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageCacheNamespace(String);

impl ImageCacheNamespace {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub struct PlayerDiskImageCacheLimits {
    pub max_bytes: ByteSize,
    pub ttl: Duration,
    pub touch_interval: Duration,
    pub access_index_flush_interval: Duration,
}

impl PlayerDiskImageCacheLimits {
    pub const fn defaults() -> Self {
        Self {
            max_bytes: ByteSize::from_bytes(
                memory_usage::MAX_IMAGE_CACHE_BYTES,
            ),
            ttl: Duration::from_secs(30 * 24 * 60 * 60),
            touch_interval: Duration::from_secs(3),
            access_index_flush_interval: Duration::from_secs(30),
        }
    }
}

#[derive(Debug)]
pub struct PlayerDiskImageCache {
    blob_store: ImageBlobStore,
    max_bytes: AtomicU64,
    ttl_ms: AtomicU64,
    touch_interval_ms: AtomicU64,
    access_index_flush_interval_ms: AtomicU64,
    last_touch: DashMap<ImageCacheKey, Instant>,
    cleanup_lock: Mutex<()>,
    current_usage_bytes: IndexedUsageBytes,
    access_index: Mutex<AccessIndex>,
    access_index_flush_lock: Mutex<()>,
    stats: PlayerDiskImageCacheStats,
    /// `Some` until the first cleanup pass has run; see [`InitialPassInputs`].
    initial_pass: std::sync::Mutex<Option<InitialPassInputs>>,
}

impl PlayerDiskImageCache {
    pub fn try_new_for_server(
        server_url: &str,
        limits: PlayerDiskImageCacheLimits,
    ) -> anyhow::Result<Self> {
        let namespace = namespace_for_server_url(server_url);
        let root = image_cache_root_for_namespace(&namespace)?;
        Self::try_new_for_root(root, limits)
    }

    pub fn try_new_for_root(
        root: ImageCacheRoot,
        limits: PlayerDiskImageCacheLimits,
    ) -> anyhow::Result<Self> {
        let root_path = root.as_path();
        std::fs::create_dir_all(root_path)?;

        // Construction stays cheap: no cacache index walk (one SHA-256 per
        // key) and no evictions here. Callers run the first pass off the UI
        // thread via `set_limits_and_enforce`; it scores entries against the
        // construction-time inputs captured below, so its eviction outcome is
        // the one this constructor used to produce synchronously.
        //
        // Until that pass stores the absolute total, usage counts only this
        // session's writes from 0. Consequences (timing only): `write_bytes`'
        // over-budget check cannot fire spuriously, the pressure-driven access
        // index flush cadence sees no pressure, and the debug overlay shows
        // this session's bytes. With a runtime the window is one index walk;
        // without one it lasts until the periodic cleanup subscription ticks.
        let now_ms = unix_ms_now();
        let access_index_path =
            root_path.join("player-image-access-index-v1.bin");
        let access_index =
            AccessIndex::load_or_default(access_index_path.clone(), now_ms);
        let initial_pass = InitialPassInputs {
            now_ms,
            access_index: AccessIndex::load_or_default(
                access_index_path,
                now_ms,
            ),
        };

        Ok(Self {
            blob_store: ImageBlobStore::new(root),
            max_bytes: AtomicU64::new(limits.max_bytes.as_bytes()),
            ttl_ms: AtomicU64::new(
                limits.ttl.as_millis().min(u128::from(u64::MAX)) as u64,
            ),
            touch_interval_ms: AtomicU64::new(
                limits.touch_interval.as_millis().min(u128::from(u64::MAX))
                    as u64,
            ),
            access_index_flush_interval_ms: AtomicU64::new(
                limits
                    .access_index_flush_interval
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64,
            ),
            last_touch: DashMap::new(),
            cleanup_lock: Mutex::new(()),
            current_usage_bytes: IndexedUsageBytes::new(0),
            access_index: Mutex::new(access_index),
            access_index_flush_lock: Mutex::new(()),
            stats: PlayerDiskImageCacheStats::default(),
            initial_pass: std::sync::Mutex::new(Some(initial_pass)),
        })
    }

    pub fn root(&self) -> &ImageCacheRoot {
        self.blob_store.root()
    }

    #[cfg(test)]
    pub(crate) fn limits(&self) -> (ByteSize, Duration) {
        (
            ByteSize::from_bytes(self.max_bytes.load(Ordering::Relaxed)),
            Duration::from_millis(self.ttl_ms.load(Ordering::Relaxed)),
        )
    }

    pub fn set_limits(&self, limits: PlayerDiskImageCacheLimits) {
        self.max_bytes
            .store(limits.max_bytes.as_bytes(), Ordering::SeqCst);
        self.ttl_ms.store(
            limits.ttl.as_millis().min(u128::from(u64::MAX)) as u64,
            Ordering::SeqCst,
        );
        self.touch_interval_ms.store(
            limits.touch_interval.as_millis().min(u128::from(u64::MAX)) as u64,
            Ordering::SeqCst,
        );
        self.access_index_flush_interval_ms.store(
            limits
                .access_index_flush_interval
                .as_millis()
                .min(u128::from(u64::MAX)) as u64,
            Ordering::SeqCst,
        );
    }

    /// Run a TTL/size eviction pass with new limits on the current Tokio
    /// runtime. Call it after construction too, once the chosen limits are
    /// known: the first pass also establishes the absolute indexed usage.
    ///
    /// Whichever [`Self::cleanup_once`] runs first performs that pass with
    /// the construction-time semantics and logs of the former synchronous
    /// pass (per-key `init eviction failed` warnings, no summary line, no
    /// cleanup stats). Without a runtime (plain unit tests) the spawn is
    /// skipped silently; the periodic cleanup subscription is the backstop.
    pub fn set_limits_and_enforce(
        self: &Arc<Self>,
        limits: PlayerDiskImageCacheLimits,
    ) {
        self.set_limits(limits);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let cache = Arc::clone(self);
            handle.spawn(async move {
                cache.cleanup_once().await;
            });
        }
    }

    pub async fn read_bytes(&self, request: &ImageRequest) -> Option<Vec<u8>> {
        let key = image_cache_key_for(request.iid, request.size);
        let res = self.blob_store.read(&key).await;

        match res {
            Ok(bytes) => {
                self.maybe_touch_key(&key).await;
                Some(bytes)
            }
            Err(MediaError::NotFound(_)) => None,
            Err(e) => {
                log::warn!(
                    "disk image cache read failed; key={}, err={}",
                    key.as_str(),
                    e
                );
                None
            }
        }
    }

    pub async fn write_bytes(&self, request: &ImageRequest, bytes: &[u8]) {
        let key = image_cache_key_for(request.iid, request.size);
        let digest = KeyDigest::from_key_str(key.as_str());
        let now_ms = unix_ms_now();

        let old_size_bytes = match cacache::metadata(
            self.root().as_path(),
            key.as_str(),
        )
        .await
        {
            Ok(Some(m)) => Some(m.size as u64),
            Ok(None) => None,
            Err(e) => {
                log::debug!(
                    "disk image cache write preflight metadata failed; key={}, err={}",
                    key.as_str(),
                    e
                );
                None
            }
        };

        let mut removed_old = false;
        let mut needs_usage_refresh = false;
        if old_size_bytes.is_some() {
            if let Err(e) = self.blob_store.remove(&key).await {
                log::warn!(
                    "disk image cache failed to remove stale entry before overwrite; key={}, err={}",
                    key.as_str(),
                    e
                );
                needs_usage_refresh = true;
            } else {
                removed_old = true;
            }
        }

        match self.blob_store.write(&key, bytes).await {
            Ok(_blob) => {
                if removed_old && let Some(old) = old_size_bytes {
                    self.current_usage_bytes.sub_saturating(old);
                }
                self.current_usage_bytes.add_saturating(bytes.len() as u64);

                {
                    let mut guard = self.access_index.lock().await;
                    guard.insert_on_write(digest, now_ms);
                }
            }
            Err(e) => {
                log::warn!(
                    "disk image cache write failed; key={}, err={}",
                    key.as_str(),
                    e
                );
                if removed_old {
                    needs_usage_refresh = true;
                }
            }
        }

        if needs_usage_refresh {
            let _ = self.refresh_indexed_usage_bytes().await;
        }

        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        if max_bytes > 0 && self.current_usage_bytes.load() > max_bytes {
            self.cleanup_once().await;
        } else {
            self.maybe_flush_access_index(now_ms).await;
        }
    }

    /// Drops one entry that turned out not to be a usable image, so the next load fetches it
    /// again instead of serving the same bytes forever.
    pub async fn remove(&self, request: &ImageRequest) {
        let key = image_cache_key_for(request.iid, request.size);
        let size = cacache::metadata(self.root().as_path(), key.as_str())
            .await
            .ok()
            .flatten()
            .map(|m| m.size as u64);
        match self.blob_store.remove(&key).await {
            Ok(()) => {
                if let Some(size) = size {
                    self.current_usage_bytes.sub_saturating(size);
                }
                self.last_touch.remove(&key);
                self.access_index
                    .lock()
                    .await
                    .remove(&KeyDigest::from_key_str(key.as_str()));
            }
            Err(e) => log::warn!(
                "disk image cache failed to remove an unusable entry; key={}, err={}",
                key.as_str(),
                e
            ),
        }
    }

    pub async fn cleanup_once(&self) {
        let _guard = self.cleanup_lock.lock().await;

        let initial = self
            .initial_pass
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(initial) = initial {
            self.initial_pass_locked(initial).await;
            // A write in the window may have pushed usage over the cap; the
            // write itself would have triggered a regular pass before.
            let max_bytes = self.max_bytes.load(Ordering::Relaxed);
            if !(max_bytes > 0 && self.current_usage_bytes.load() > max_bytes) {
                return;
            }
        }

        self.periodic_pass_locked().await;
    }

    /// The first pass, deferred from construction. Same algorithm, inputs and
    /// log lines as the former synchronous construction-time pass; entries
    /// written after construction are left to later passes, exactly as they
    /// were when that pass ran before any write. Caller holds `cleanup_lock`.
    async fn initial_pass_locked(&self, initial: InitialPassInputs) {
        let InitialPassInputs {
            now_ms,
            access_index: frozen_index,
        } = initial;
        let ttl_ms = self.ttl_ms.load(Ordering::Relaxed);
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);

        let root = self.root().as_path().to_path_buf();
        let root_for_ls = root.clone();
        let candidates: Vec<cacache::index::Metadata> =
            match tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                for entry in cacache::index::ls(&root_for_ls) {
                    match entry {
                        Ok(m) => out.push(m),
                        Err(e) => log::warn!(
                            "disk image cache index ls entry error: {e}"
                        ),
                    }
                }
                out
            })
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("disk image cache index ls join error: {e}");
                    return;
                }
            };

        if candidates.is_empty() {
            let maybe_snapshot = {
                let mut guard = self.access_index.lock().await;
                guard.prepare_flush(now_ms)
            };
            self.persist_initial_access_index(maybe_snapshot).await;
            self.current_usage_bytes.store(0);
            return;
        }

        let mut present_digests: HashSet<KeyDigest> =
            HashSet::with_capacity(candidates.len());
        let mut infos = Vec::with_capacity(candidates.len());
        let mut written_since_construction_bytes = 0u64;
        for e in candidates.iter() {
            let digest = KeyDigest::from_key_str(&e.key);
            present_digests.insert(digest);
            if u128_to_u64(e.time) > now_ms {
                // Written after construction: the synchronous pass never saw
                // it. Keep it (and its access record), count its bytes.
                written_since_construction_bytes =
                    written_since_construction_bytes
                        .saturating_add(e.size as u64);
                continue;
            }
            let last_access_ms = frozen_index
                .last_access_ms(&digest)
                .unwrap_or_else(|| u128_to_u64(e.time));
            infos.push(eviction::CacheEntryInfo {
                key: ImageCacheKey::new(e.key.clone()),
                digest,
                size_bytes: e.size as u64,
                last_access_ms,
            });
        }
        drop(frozen_index);

        let plan = plan_evictions(infos, now_ms, ttl_ms, max_bytes);
        let mut total_bytes = plan.total_bytes_before;
        let mut removed_digests: Vec<KeyDigest> =
            Vec::with_capacity(plan.planned.len());
        let remover = cacache::index::RemoveOpts::new().remove_fully(true);
        for e in plan.planned {
            if let Err(err) =
                remover.clone().remove(&root, e.key.as_str()).await
            {
                log::warn!(
                    "disk image cache init eviction failed; key={}, err={err}",
                    e.key.as_str()
                );
                continue;
            }
            total_bytes = total_bytes.saturating_sub(e.size_bytes);
            removed_digests.push(e.digest);
        }

        let maybe_snapshot = {
            let mut guard = self.access_index.lock().await;
            for d in removed_digests.iter() {
                let _ = guard.remove(d);
            }
            let _ = guard.prune_not_in_set(&present_digests);
            guard.prepare_flush(now_ms)
        };
        self.persist_initial_access_index(maybe_snapshot).await;

        // Writes completing between the listing and this store are not
        // counted until the next pass (timing only; the next pass stores the
        // absolute total again).
        self.current_usage_bytes.store(
            total_bytes.saturating_add(written_since_construction_bytes),
        );
    }

    /// Persist the first pass's access index snapshot with the former
    /// construction-time warning (no flush stats, as before).
    async fn persist_initial_access_index(
        &self,
        maybe_snapshot: Option<(PathBuf, Vec<u8>)>,
    ) {
        let Some((path, bytes)) = maybe_snapshot else {
            return;
        };
        let _flush_guard = self.access_index_flush_lock.lock().await;
        let path_for_write = path.clone();
        let result = tokio::task::spawn_blocking(move || {
            write_snapshot_sync(&path_for_write, &bytes)
        })
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!("join failed: {e}")));
        if let Err(err) = result {
            log::warn!(
                "disk image cache init access index persist failed; path={}, err={err}",
                path.display()
            );
            self.access_index.lock().await.mark_dirty();
        }
    }

    /// Regular TTL/size pass (periodic subscription, limit changes, writes
    /// over budget). Caller holds `cleanup_lock`.
    async fn periodic_pass_locked(&self) {
        let start = Instant::now();
        let ttl_ms = self.ttl_ms.load(Ordering::Relaxed);
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        let now_ms = unix_ms_now();

        let root = self.root().as_path().to_path_buf();
        let entries: Vec<cacache::index::Metadata> =
            match tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                for entry in cacache::index::ls(&root) {
                    match entry {
                        Ok(m) => out.push(m),
                        Err(e) => {
                            log::warn!(
                                "disk image cache index ls entry error: {e}"
                            );
                        }
                    }
                }
                out
            })
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("disk image cache index ls join error: {e}");
                    return;
                }
            };

        if entries.is_empty() {
            self.current_usage_bytes.store(0);
            return;
        }

        let mut present_digests: HashSet<KeyDigest> =
            HashSet::with_capacity(entries.len());
        let mut infos = Vec::with_capacity(entries.len());
        {
            let guard = self.access_index.lock().await;
            for e in entries.iter() {
                let digest = KeyDigest::from_key_str(&e.key);
                present_digests.insert(digest);
                let key = ImageCacheKey::new(e.key.clone());
                let last_access_ms = guard
                    .last_access_ms(&digest)
                    .unwrap_or_else(|| u128_to_u64(e.time));
                infos.push(eviction::CacheEntryInfo {
                    key,
                    digest,
                    size_bytes: e.size as u64,
                    last_access_ms,
                });
            }
        }

        let plan = plan_evictions(infos, now_ms, ttl_ms, max_bytes);
        let mut total_bytes = plan.total_bytes_before;
        let mut removed_ttl = 0u64;
        let mut removed_size = 0u64;
        let mut removed_digests: Vec<KeyDigest> =
            Vec::with_capacity(plan.planned.len());

        for eviction in plan.planned {
            if self.blob_store.remove(&eviction.key).await.is_ok() {
                total_bytes = total_bytes.saturating_sub(eviction.size_bytes);
                removed_digests.push(eviction.digest);
                match eviction.reason {
                    EvictionReason::TtlExpired => removed_ttl += 1,
                    EvictionReason::OverSizeCap => removed_size += 1,
                }
            }
        }

        let maybe_snapshot = {
            let mut guard = self.access_index.lock().await;
            for d in removed_digests.iter() {
                let _ = guard.remove(d);
            }
            let removed_pruned = guard.prune_not_in_set(&present_digests);
            if removed_pruned > 0 {
                log::debug!(
                    "disk image cache access index pruned {} stale entries",
                    removed_pruned
                );
            }
            guard.prepare_flush(now_ms)
        };
        if let Some((path, bytes)) = maybe_snapshot {
            self.flush_access_index_snapshot(path, bytes).await;
        }

        self.current_usage_bytes.store(total_bytes);
        let duration_ms =
            start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        self.stats.on_cleanup_finished(
            present_digests.len() as u64,
            removed_ttl,
            removed_size,
            duration_ms,
        );

        if removed_ttl + removed_size > 0 {
            log::info!(
                "disk image cache cleanup removed {} entries (ttl={}, size={}) in {}ms",
                removed_ttl + removed_size,
                removed_ttl,
                removed_size,
                duration_ms
            );
        }
    }

    pub async fn current_usage_bytes(&self) -> ByteSize {
        ByteSize::from_bytes(self.current_usage_bytes.load())
    }

    pub fn stats_snapshot(&self) -> PlayerDiskImageCacheStatsSnapshot {
        self.stats.snapshot()
    }

    async fn refresh_indexed_usage_bytes(&self) -> u64 {
        let root = self.root().as_path().to_path_buf();
        let root_display = root.display().to_string();
        match tokio::task::spawn_blocking(move || {
            compute_indexed_usage_bytes_sync(&root)
        })
        .await
        {
            Ok(Ok(total)) => {
                self.current_usage_bytes.store(total);
                total
            }
            Ok(Err(e)) => {
                log::warn!(
                    "disk image cache usage probe failed; root={}, err={e}",
                    root_display
                );
                self.current_usage_bytes.load()
            }
            Err(e) => {
                log::warn!("disk image cache usage probe join failed: {e}");
                self.current_usage_bytes.load()
            }
        }
    }

    async fn maybe_touch_key(&self, key: &ImageCacheKey) {
        let touch_interval = Duration::from_millis(
            self.touch_interval_ms.load(Ordering::Relaxed).max(1),
        );

        self.stats.on_touch_attempt();
        let now = std::time::Instant::now();
        if let TryResult::Present(last) = self.last_touch.try_get(key)
            && now.duration_since(*last) < touch_interval
        {
            return;
        }
        self.last_touch.insert(key.clone(), now);
        self.stats.on_touch_update();

        let now_ms = unix_ms_now();
        let digest = KeyDigest::from_key_str(key.as_str());
        let mut maybe_snapshot: Option<(PathBuf, Vec<u8>)> = None;
        {
            let mut guard = self.access_index.lock().await;
            guard.touch(digest, now_ms);

            let max_bytes = self.max_bytes.load(Ordering::Relaxed);
            let usage = self.current_usage_bytes.load();
            let under_pressure = is_under_pressure(usage, max_bytes);
            let flush_interval = Duration::from_millis(
                self.access_index_flush_interval_ms
                    .load(Ordering::Relaxed)
                    .max(1),
            );
            if guard.should_flush(now_ms, flush_interval, under_pressure) {
                maybe_snapshot = guard.prepare_flush(now_ms);
            }
        }
        if let Some((path, bytes)) = maybe_snapshot {
            self.flush_access_index_snapshot(path, bytes).await;
        }
    }

    async fn maybe_flush_access_index(&self, now_ms: u64) {
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        let usage = self.current_usage_bytes.load();
        let under_pressure = is_under_pressure(usage, max_bytes);

        let mut maybe_snapshot: Option<(PathBuf, Vec<u8>)> = None;
        {
            let mut guard = self.access_index.lock().await;
            let flush_interval = Duration::from_millis(
                self.access_index_flush_interval_ms
                    .load(Ordering::Relaxed)
                    .max(1),
            );
            if guard.should_flush(now_ms, flush_interval, under_pressure) {
                maybe_snapshot = guard.prepare_flush(now_ms);
            }
        }

        if let Some((path, bytes)) = maybe_snapshot {
            self.flush_access_index_snapshot(path, bytes).await;
        }
    }

    async fn flush_access_index_snapshot(&self, path: PathBuf, bytes: Vec<u8>) {
        let _guard = self.access_index_flush_lock.lock().await;
        let path_for_write = path.clone();
        let path_display = path.display().to_string();
        match tokio::task::spawn_blocking(move || {
            write_snapshot_sync(&path_for_write, &bytes)
        })
        .await
        {
            Ok(Ok(())) => self.stats.on_access_index_flush_ok(),
            Ok(Err(e)) => {
                self.stats.on_access_index_flush_err();
                log::warn!(
                    "disk image cache access index flush failed; path={}, err={e}",
                    path_display
                );
                let mut guard = self.access_index.lock().await;
                guard.mark_dirty();
            }
            Err(e) => {
                self.stats.on_access_index_flush_err();
                log::warn!(
                    "disk image cache access index flush join failed: {e}"
                );
                let mut guard = self.access_index.lock().await;
                guard.mark_dirty();
            }
        }
    }

    #[cfg(test)]
    async fn flush_access_index_for_tests(&self) {
        let now_ms = unix_ms_now();
        let maybe_snapshot = {
            let mut guard = self.access_index.lock().await;
            guard.prepare_flush(now_ms)
        };
        if let Some((path, bytes)) = maybe_snapshot {
            self.flush_access_index_snapshot(path, bytes).await;
        }
    }
}

fn image_cache_root_for_namespace(
    namespace: &ImageCacheNamespace,
) -> anyhow::Result<ImageCacheRoot> {
    let proj_dirs = ProjectDirs::from("", "ferrex", "ferrex-player")
        .ok_or_else(|| anyhow::anyhow!("Failed to resolve ProjectDirs"))?;
    let root: PathBuf = proj_dirs
        .cache_dir()
        .join("images")
        .join(namespace.as_str());
    Ok(ImageCacheRoot::new(root))
}

fn namespace_for_server_url(server_url: &str) -> ImageCacheNamespace {
    let normalized = normalize_server_url(server_url);
    let digest = sha2::Sha256::digest(normalized.as_bytes());
    ImageCacheNamespace(hex_encode(&digest[..16]))
}

fn normalize_server_url(server_url: &str) -> String {
    let trimmed = server_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    format!(
        "{}://{}{}",
        scheme.to_ascii_lowercase(),
        rest[..authority_end].to_ascii_lowercase(),
        &rest[authority_end..]
    )
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::from_secs(0))
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn u128_to_u64(v: u128) -> u64 {
    v.min(u128::from(u64::MAX)) as u64
}

fn is_under_pressure(usage_bytes: u64, max_bytes: u64) -> bool {
    max_bytes > 0
        && usage_bytes.saturating_mul(100) >= max_bytes.saturating_mul(80)
}

fn compute_indexed_usage_bytes_sync(
    root: &std::path::Path,
) -> anyhow::Result<u64> {
    let mut total: u64 = 0;
    for entry in cacache::index::ls(root) {
        match entry {
            Ok(m) => total = total.saturating_add(m.size as u64),
            Err(e) => log::warn!("disk image cache index ls entry error: {e}"),
        }
    }
    Ok(total)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        PlayerDiskImageCache, PlayerDiskImageCacheLimits, normalize_server_url,
    };
    use ferrex_core::infra::cache::ImageCacheRoot;
    use ferrex_model::image::{ImageSize, PosterSize};
    use tempfile::tempdir;
    use uuid::Uuid;

    #[test]
    fn normalize_server_url_is_stable() {
        assert_eq!(
            normalize_server_url("HTTPS://localhost:3000/"),
            "https://localhost:3000"
        );
        assert_ne!(
            super::namespace_for_server_url("https://server.test/Ferrex"),
            super::namespace_for_server_url("https://server.test/ferrex")
        );
    }

    #[tokio::test]
    async fn cache_eviction_works_across_restart_and_empty_last_touch() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));

        let mut limits = PlayerDiskImageCacheLimits::defaults();
        limits.touch_interval = std::time::Duration::from_secs(0);
        limits.ttl = std::time::Duration::from_secs(365 * 24 * 60 * 60);
        limits.max_bytes = crate::infra::units::ByteSize::from_bytes(0);

        let cache = PlayerDiskImageCache::try_new_for_root(
            root.clone(),
            limits.clone(),
        )
        .unwrap();

        let iid = Uuid::now_v7();
        let req_a = ferrex_model::ImageRequest::new(
            iid,
            ImageSize::Poster(PosterSize::W185),
        );
        let req_b = ferrex_model::ImageRequest::new(
            Uuid::now_v7(),
            ImageSize::Poster(PosterSize::W185),
        );

        let bytes_a = vec![1u8; 500];
        let bytes_b = vec![2u8; 700];
        cache.write_bytes(&req_a, &bytes_a).await;
        cache.write_bytes(&req_b, &bytes_b).await;

        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let _ = cache.read_bytes(&req_a).await;
        cache.flush_access_index_for_tests().await;

        drop(cache);

        let mut limits2 = limits.clone();
        limits2.max_bytes = crate::infra::units::ByteSize::from_bytes(600);
        let cache2 =
            PlayerDiskImageCache::try_new_for_root(root, limits2).unwrap();

        cache2.cleanup_once().await;

        assert!(cache2.current_usage_bytes().await.as_bytes() <= 600);
        assert!(cache2.read_bytes(&req_a).await.is_some());
    }

    #[tokio::test]
    async fn remove_drops_an_entry_and_its_usage() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));
        let cache = PlayerDiskImageCache::try_new_for_root(
            root.clone(),
            unbounded_limits(),
        )
        .unwrap();
        let request = poster_request();
        cache
            .write_bytes(&request, b"<html>not an image</html>")
            .await;
        assert!(cache.read_bytes(&request).await.is_some());

        cache.remove(&request).await;
        assert!(cache.read_bytes(&request).await.is_none());
        assert!(!present(&root, &request).await);
        assert_eq!(cache.current_usage_bytes().await.as_bytes(), 0);
    }

    fn poster_request() -> ferrex_model::ImageRequest {
        ferrex_model::ImageRequest::new(
            Uuid::now_v7(),
            ImageSize::Poster(PosterSize::W185),
        )
    }

    /// Writes `sizes` oldest-first (5 ms apart) into a fresh cache at `root`,
    /// persists the access index and drops the cache.
    async fn seed_entries(
        root: &ImageCacheRoot,
        limits: &PlayerDiskImageCacheLimits,
        sizes: &[usize],
    ) -> Vec<ferrex_model::ImageRequest> {
        let cache = PlayerDiskImageCache::try_new_for_root(
            root.clone(),
            limits.clone(),
        )
        .unwrap();
        let mut requests = Vec::new();
        for len in sizes {
            let request = poster_request();
            cache.write_bytes(&request, &vec![7u8; *len]).await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            requests.push(request);
        }
        cache.flush_access_index_for_tests().await;
        requests
    }

    fn unbounded_limits() -> PlayerDiskImageCacheLimits {
        let mut limits = PlayerDiskImageCacheLimits::defaults();
        limits.touch_interval = std::time::Duration::from_secs(0);
        limits.ttl = std::time::Duration::from_secs(365 * 24 * 60 * 60);
        limits.max_bytes = crate::infra::units::ByteSize::from_bytes(0);
        limits
    }

    async fn present(
        root: &ImageCacheRoot,
        request: &ferrex_model::ImageRequest,
    ) -> bool {
        let key = super::image_cache_key_for(request.iid, request.size);
        cacache::metadata(root.as_path(), key.as_str())
            .await
            .unwrap()
            .is_some()
    }

    #[tokio::test]
    async fn construction_defers_first_pass_and_awaited_cleanup_evicts_lru() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));
        let limits = unbounded_limits();
        let requests = seed_entries(&root, &limits, &[500, 700, 300]).await;

        let mut limits2 = limits.clone();
        limits2.max_bytes = crate::infra::units::ByteSize::from_bytes(1000);
        let cache2 =
            PlayerDiskImageCache::try_new_for_root(root.clone(), limits2)
                .unwrap();

        // Construction neither walks nor evicts: usage starts at 0 and every
        // entry is still present (checked without touching access times).
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 0);
        for request in &requests {
            assert!(present(&root, request).await);
        }

        // Reading the construction-time LRU victim before the deferred pass
        // must not rescue it: the synchronous pass evicted it before any read.
        assert!(cache2.read_bytes(&requests[0]).await.is_some());

        // The first pass evicts least-recently-used until under the cap,
        // with the construction-time semantics (no cleanup stats).
        cache2.cleanup_once().await;
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 1000);
        assert!(!present(&root, &requests[0]).await);
        assert!(present(&root, &requests[1]).await);
        assert!(present(&root, &requests[2]).await);
        assert_eq!(cache2.stats_snapshot().cleanup_runs, 0);

        // Later passes are regular passes.
        cache2.cleanup_once().await;
        assert_eq!(cache2.stats_snapshot().cleanup_runs, 1);
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 1000);
    }

    #[tokio::test]
    async fn the_first_pass_keeps_what_somebody_gave_more_room() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));
        let limits = unbounded_limits();
        let requests = seed_entries(&root, &limits, &[500, 700]).await;

        let mut usual = limits.clone();
        usual.max_bytes = crate::infra::units::ByteSize::from_bytes(600);
        let cache = PlayerDiskImageCache::try_new_for_root(root.clone(), usual)
            .unwrap();
        cache.set_limits(limits);
        cache.cleanup_once().await;
        for request in &requests {
            assert!(present(&root, request).await);
        }
    }

    #[tokio::test]
    async fn read_before_deferred_first_pass_does_not_rescue_ttl_expired_entry()
    {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));
        let mut limits = unbounded_limits();
        limits.ttl = std::time::Duration::from_millis(100);
        let requests = seed_entries(&root, &limits, &[128]).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let cache2 =
            PlayerDiskImageCache::try_new_for_root(root.clone(), limits)
                .unwrap();
        // Read (and touch) the expired entry before the first pass runs.
        assert!(cache2.read_bytes(&requests[0]).await.is_some());
        cache2.cleanup_once().await;

        assert!(!present(&root, &requests[0]).await);
        assert!(cache2.read_bytes(&requests[0]).await.is_none());
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 0);
    }

    #[tokio::test]
    async fn writes_after_construction_are_counted_and_left_to_regular_pass() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));
        let limits = unbounded_limits();
        let requests = seed_entries(&root, &limits, &[500, 500]).await;

        // Pre-existing entries fit the cap exactly; a write after
        // construction pushes usage over it.
        let mut limits2 = limits.clone();
        limits2.max_bytes = crate::infra::units::ByteSize::from_bytes(1000);
        let cache2 =
            PlayerDiskImageCache::try_new_for_root(root.clone(), limits2)
                .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let late = poster_request();
        cache2.write_bytes(&late, &[9u8; 300]).await;
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 300);

        // As before: the construction-time pass keeps both pre-existing
        // entries, then the over-budget write triggers a regular pass that
        // evicts the LRU entry.
        cache2.cleanup_once().await;
        assert!(!present(&root, &requests[0]).await);
        assert!(present(&root, &requests[1]).await);
        assert!(present(&root, &late).await);
        assert_eq!(cache2.current_usage_bytes().await.as_bytes(), 800);
        assert_eq!(cache2.stats_snapshot().cleanup_runs, 1);
    }

    #[tokio::test]
    async fn ttl_is_time_since_last_touch_across_restart() {
        let dir = tempdir().unwrap();
        let root = ImageCacheRoot::new(dir.path().join("images"));

        let mut limits = PlayerDiskImageCacheLimits::defaults();
        limits.touch_interval = std::time::Duration::from_secs(0);
        limits.max_bytes = crate::infra::units::ByteSize::from_bytes(0);
        limits.ttl = std::time::Duration::from_millis(100);

        let cache = PlayerDiskImageCache::try_new_for_root(
            root.clone(),
            limits.clone(),
        )
        .unwrap();

        let req_a = ferrex_model::ImageRequest::new(
            Uuid::now_v7(),
            ImageSize::Poster(PosterSize::W185),
        );
        let req_b = ferrex_model::ImageRequest::new(
            Uuid::now_v7(),
            ImageSize::Poster(PosterSize::W185),
        );

        cache.write_bytes(&req_a, &[1u8; 128]).await;
        cache.write_bytes(&req_b, &[2u8; 128]).await;

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let _ = cache.read_bytes(&req_a).await;
        cache.flush_access_index_for_tests().await;

        drop(cache);

        let cache2 =
            PlayerDiskImageCache::try_new_for_root(root, limits).unwrap();

        cache2.cleanup_once().await;

        assert!(cache2.read_bytes(&req_a).await.is_some());
        assert!(cache2.read_bytes(&req_b).await.is_none());
    }
}
