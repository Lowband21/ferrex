//! Disk cache integration for player media repository snapshots.
//!
//! The cache serializes repository payloads into content-addressed storage and
//! reloads them with integrity metadata for offline/fast startup paths.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use base64::Engine;
use directories::ProjectDirs;
use ferrex_core::{
    infra::cache::{MediaRepoBlobStore, MediaRepoCacheRoot},
    player_prelude::{LibraryId, MovieBatchId, SeriesID},
};
use sha2::Digest;
use tokio::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Derive the player's stable 64-bit content hash from a `cacache` integrity value.
///
/// This matches the server-side `stable_hash_u64` implementation:
/// `u64::from_be_bytes(sha256(payload_bytes)[..8])`.
pub fn content_hash_u64_from_integrity(
    integrity: &cacache::Integrity,
) -> Option<u64> {
    let raw = integrity.to_string();
    let (alg, b64) = raw.split_once('-')?;
    if alg != "sha256" {
        return None;
    }
    let digest = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    if digest.len() != 32 {
        return None;
    }
    let first: [u8; 8] = digest.get(0..8)?.try_into().ok()?;
    Some(u64::from_be_bytes(first))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaRepoCacheNamespace(String);

impl MediaRepoCacheNamespace {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MovieBatchCacheKey {
    pub library_id: LibraryId,
    pub batch_id: MovieBatchId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeriesBundleCacheKey {
    pub library_id: LibraryId,
    pub series_id: SeriesID,
}

#[derive(Debug, Clone)]
pub struct CachedMediaRepoBlob {
    pub version: u64,
    pub integrity: cacache::Integrity,
    pub byte_len: u32,
}

#[derive(Debug, Clone)]
pub struct CachedMovieBatchEntry {
    pub batch_id: MovieBatchId,
    pub version: u64,
    pub integrity: cacache::Integrity,
    pub byte_len: u32,
}

#[derive(Debug, Clone)]
pub struct CachedSeriesBundleEntry {
    pub series_id: SeriesID,
    pub version: u64,
    pub integrity: cacache::Integrity,
    pub byte_len: u32,
}

#[derive(Debug, Clone)]
pub struct CachedRepoSnapshotEntry {
    pub integrity: cacache::Integrity,
    pub byte_len: u32,
}

#[derive(Debug, Default)]
struct MediaRepoCacheIndex {
    movie_batches: HashMap<MovieBatchCacheKey, CachedMediaRepoBlob>,
    series_bundles: HashMap<SeriesBundleCacheKey, CachedMediaRepoBlob>,
    repo_snapshot: Option<CachedRepoSnapshotEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MediaRepoCacheIndexFile {
    schema_version: u32,
    #[serde(default)]
    movie_batches: Vec<MovieBatchCacheEntryFile>,
    #[serde(default)]
    series_bundles: Vec<SeriesBundleCacheEntryFile>,
    #[serde(default)]
    repo_snapshot: Option<RepoSnapshotCacheEntryFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MovieBatchCacheEntryFile {
    library_id: LibraryId,
    batch_id: MovieBatchId,
    version: u64,
    integrity: String,
    byte_len: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct SeriesBundleCacheEntryFile {
    library_id: LibraryId,
    series_id: SeriesID,
    version: u64,
    integrity: String,
    byte_len: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct RepoSnapshotCacheEntryFile {
    integrity: String,
    byte_len: u32,
}

#[derive(Debug)]
pub struct PlayerDiskMediaRepoCache {
    blob_store: Arc<MediaRepoBlobStore>,
    namespace: MediaRepoCacheNamespace,
    index_path: PathBuf,
    index: Arc<Mutex<MediaRepoCacheIndex>>,
    authority_epoch: Arc<AtomicU64>,
    bound_epoch: Option<u64>,
    known_revisions:
        Arc<parking_lot::RwLock<HashMap<(uuid::Uuid, uuid::Uuid), (i64, i64)>>>,
    verification: Arc<
        parking_lot::RwLock<
            Option<ferrex_core::domain::content_access::ContentAccessSnapshot>,
        >,
    >,
}

impl PlayerDiskMediaRepoCache {
    pub fn try_new_for_server(server_url: &str) -> anyhow::Result<Self> {
        let namespace = namespace_for_server_url(server_url);
        let root = media_repo_cache_root_for_namespace(&namespace)?;
        let root_path = root.as_path();
        std::fs::create_dir_all(root_path)?;

        let index_path = root_path.join("media-repo-index-v1.json");
        // Legacy server-only indexes cannot establish account authority.
        let index = MediaRepoCacheIndex::default();

        Ok(Self {
            blob_store: Arc::new(MediaRepoBlobStore::new(root)),
            namespace,
            index_path,
            index: Arc::new(Mutex::new(index)),
            authority_epoch: Arc::new(AtomicU64::new(0)),
            bound_epoch: None,
            known_revisions: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            verification: Arc::new(parking_lot::RwLock::new(None)),
        })
    }

    /// Close cache access synchronously on logout or a known policy change.
    pub fn revoke(&self) {
        let mut verification = self.verification.write();
        self.authority_epoch.fetch_add(1, Ordering::AcqRel);
        *verification = None;
    }

    pub fn matches_identity(
        &self,
        account_id: uuid::Uuid,
        server_url: &str,
    ) -> bool {
        self.namespace == namespace_for_server_url(server_url)
            && self
                .verified()
                .is_some_and(|snapshot| snapshot.account_id == account_id)
    }

    pub fn authority_stamp(&self) -> Option<String> {
        let guard = self.verification.read();
        guard
            .as_ref()
            .filter(|s| s.is_current_at(ferrex_model::chrono::Utc::now()))
            .map(|s| {
                format!(
                    "{}:{}:{}:{}",
                    s.server_id,
                    s.account_id,
                    s.policy_revision,
                    s.corpus_revision
                )
            })
    }

    fn verified(
        &self,
    ) -> Option<ferrex_core::domain::content_access::ContentAccessSnapshot>
    {
        let verification = self.verification.read();
        if self.bound_epoch.is_some_and(|epoch| {
            self.authority_epoch.load(Ordering::Acquire) != epoch
        }) {
            return None;
        }
        verification
            .as_ref()
            .filter(|s| {
                s.is_current_at(ferrex_model::chrono::Utc::now())
                    && self.revision_is_known_current(s)
            })
            .cloned()
    }

    fn revision_is_known_current(
        &self,
        snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> bool {
        self.known_revisions
            .read()
            .get(&(snapshot.server_id, snapshot.account_id))
            .is_none_or(|&(policy, corpus)| {
                snapshot.policy_revision >= policy
                    && snapshot.corpus_revision >= corpus
            })
    }

    /// Remember a newly observed server revision even while browsing is revoked.
    /// Delayed responses cannot restore a generation already known to be stale.
    pub fn observe(
        &self,
        snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> bool {
        if !snapshot.is_current_at(ferrex_model::chrono::Utc::now()) {
            return false;
        }
        let mut known = self.known_revisions.write();
        let revision = known
            .entry((snapshot.server_id, snapshot.account_id))
            .or_insert((snapshot.policy_revision, snapshot.corpus_revision));
        if snapshot.policy_revision < revision.0
            || snapshot.corpus_revision < revision.1
        {
            return false;
        }
        *revision = (snapshot.policy_revision, snapshot.corpus_revision);
        true
    }

    fn unchanged(
        &self,
        snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> bool {
        self.verified().is_some_and(|current| {
            current.account_id == snapshot.account_id
                && current.server_id == snapshot.server_id
                && current.policy_revision == snapshot.policy_revision
                && current.corpus_revision == snapshot.corpus_revision
                && current.permitted_library_ids
                    == snapshot.permitted_library_ids
        })
    }

    /// Bind a background load to this exact authorization generation. The
    /// shared cache may be rebound later, but old work cannot read or populate
    /// the replacement account's index.
    pub fn for_current_authority(
        &self,
        snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> anyhow::Result<Self> {
        let verification = self.verification.read();
        let epoch = self.authority_epoch.load(Ordering::Acquire);
        let current = verification.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Content access verification required")
        })?;
        if self.bound_epoch.is_some_and(|bound| bound != epoch)
            || !current.is_current_at(ferrex_model::chrono::Utc::now())
            || !self.revision_is_known_current(current)
            || current.account_id != snapshot.account_id
            || current.server_id != snapshot.server_id
            || current.policy_revision != snapshot.policy_revision
            || current.corpus_revision != snapshot.corpus_revision
            || current.permitted_library_ids != snapshot.permitted_library_ids
        {
            anyhow::bail!("Content access changed before cache load");
        }
        Ok(Self {
            blob_store: self.blob_store.clone(),
            namespace: self.namespace.clone(),
            index_path: self.index_path.clone(),
            index: self.index.clone(),
            authority_epoch: self.authority_epoch.clone(),
            bound_epoch: Some(epoch),
            known_revisions: self.known_revisions.clone(),
            verification: self.verification.clone(),
        })
    }

    pub fn snapshot(
        &self,
    ) -> Option<ferrex_core::domain::content_access::ContentAccessSnapshot>
    {
        self.verified()
    }

    pub fn renew(
        &self,
        snapshot: ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> bool {
        if !self.observe(&snapshot) {
            return false;
        }
        let mut verification = self.verification.write();
        let Some(previous) = verification.as_ref() else {
            return false;
        };
        if previous.account_id != snapshot.account_id
            || previous.server_id != snapshot.server_id
            || previous.policy_revision != snapshot.policy_revision
            || previous.corpus_revision != snapshot.corpus_revision
            || previous.permitted_library_ids != snapshot.permitted_library_ids
            || !snapshot.is_current_at(ferrex_model::chrono::Utc::now())
        {
            return false;
        }
        *verification = Some(snapshot);
        true
    }

    fn scoped_index_path(
        &self,
        snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> PathBuf {
        self.index_path.with_file_name(format!(
            "media-repo-index-v2-{}-{}-{}-{}.json",
            snapshot.server_id,
            snapshot.account_id,
            snapshot.policy_revision,
            snapshot.corpus_revision
        ))
    }

    /// Only call with a fresh authenticated server response. Binding is account,
    /// stable server identity and policy/corpus revision; old cache generations
    /// cannot become the new account's browsing source.
    pub async fn authorize(
        &self,
        snapshot: ferrex_core::domain::content_access::ContentAccessSnapshot,
    ) -> anyhow::Result<()> {
        if !self.observe(&snapshot) {
            anyhow::bail!(
                "Content access verification is expired or superseded"
            );
        }
        self.revoke();
        let epoch = self.authority_epoch.load(Ordering::Acquire);
        if !snapshot.is_current_at(ferrex_model::chrono::Utc::now()) {
            anyhow::bail!("Content access verification has expired");
        }
        let mut index = load_index_file(&self.scoped_index_path(&snapshot))
            .unwrap_or_default();
        index.movie_batches.retain(|key, _| {
            snapshot.permitted_library_ids.contains(&key.library_id)
        });
        index.series_bundles.retain(|key, _| {
            snapshot.permitted_library_ids.contains(&key.library_id)
        });
        let mut current_index = self.index.lock().await;
        let mut verification = self.verification.write();
        if self.authority_epoch.load(Ordering::Acquire) != epoch
            || !self.revision_is_known_current(&snapshot)
        {
            anyhow::bail!("Content access changed during cache verification");
        }
        *current_index = index;
        *verification = Some(snapshot);
        Ok(())
    }

    pub fn root(&self) -> &MediaRepoCacheRoot {
        self.blob_store.root()
    }

    pub async fn list_movie_batches_for_library(
        &self,
        library_id: LibraryId,
    ) -> Vec<CachedMovieBatchEntry> {
        let Some(verification) = self.verified() else {
            return Vec::new();
        };
        if !verification.permitted_library_ids.contains(&library_id) {
            return Vec::new();
        }
        let guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (key, value) in guard.movie_batches.iter() {
            if key.library_id == library_id {
                out.push(CachedMovieBatchEntry {
                    batch_id: key.batch_id,
                    version: value.version,
                    integrity: value.integrity.clone(),
                    byte_len: value.byte_len,
                });
            }
        }
        out.sort_by_key(|e| e.batch_id.as_u32());
        out
    }

    pub async fn list_series_bundles_for_library(
        &self,
        library_id: LibraryId,
    ) -> Vec<CachedSeriesBundleEntry> {
        let Some(verification) = self.verified() else {
            return Vec::new();
        };
        if !verification.permitted_library_ids.contains(&library_id) {
            return Vec::new();
        }
        let guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (key, value) in guard.series_bundles.iter() {
            if key.library_id == library_id {
                out.push(CachedSeriesBundleEntry {
                    series_id: key.series_id,
                    version: value.version,
                    integrity: value.integrity.clone(),
                    byte_len: value.byte_len,
                });
            }
        }
        out.sort_by_key(|e| e.series_id.to_uuid());
        out
    }

    pub async fn read_hash(
        &self,
        integrity: &cacache::Integrity,
    ) -> ferrex_core::error::Result<Vec<u8>> {
        let verification = self.verified().ok_or_else(|| {
            ferrex_core::error::MediaError::NotFound(
                "Content access verification required".into(),
            )
        })?;
        let known = {
            let guard = self.index.lock().await;
            guard.movie_batches.iter().any(|(key, value)| {
                value.integrity == *integrity
                    && verification
                        .permitted_library_ids
                        .contains(&key.library_id)
            }) || guard.series_bundles.iter().any(|(key, value)| {
                value.integrity == *integrity
                    && verification
                        .permitted_library_ids
                        .contains(&key.library_id)
            }) || guard
                .repo_snapshot
                .as_ref()
                .is_some_and(|entry| entry.integrity == *integrity)
        };
        if !known {
            return Err(ferrex_core::error::MediaError::NotFound(
                "Cached payload is outside verified account scope".into(),
            ));
        }
        let bytes = self.blob_store.read_hash(integrity).await?;
        if !self.unchanged(&verification) {
            return Err(ferrex_core::error::MediaError::NotFound(
                "Content access changed during cache read".into(),
            ));
        }
        Ok(bytes)
    }

    pub async fn read_repo_snapshot(&self) -> Option<Vec<u8>> {
        let verification = self.verified()?;
        let integrity = {
            let guard = self.index.lock().await;
            guard
                .repo_snapshot
                .as_ref()
                .map(|entry| entry.integrity.clone())
        }?;

        match self.blob_store.read_hash(&integrity).await {
            Ok(bytes) if self.unchanged(&verification) => Some(bytes),
            Ok(_) => None,
            Err(err) => {
                log::warn!(
                    "[Library] media repo snapshot cache read failed; err={}",
                    err
                );
                {
                    let mut guard = self.index.lock().await;
                    if !self.unchanged(&verification) {
                        return None;
                    }
                    guard.repo_snapshot = None;
                }
                let _ = self.persist_index().await;
                let _ = self.blob_store.remove_hash(&integrity).await;
                None
            }
        }
    }

    pub async fn put_repo_snapshot(&self, bytes: &[u8]) -> anyhow::Result<()> {
        let verification = self.verified().ok_or_else(|| {
            anyhow::anyhow!("Content access verification required")
        })?;
        let old_integrity = {
            let guard = self.index.lock().await;
            guard
                .repo_snapshot
                .as_ref()
                .map(|entry| entry.integrity.clone())
        };

        let stored = self.blob_store.write_hash(bytes).await?;
        {
            let mut guard = self.index.lock().await;
            if !self.unchanged(&verification) {
                anyhow::bail!("Content access changed during cache write");
            }
            guard.repo_snapshot = Some(CachedRepoSnapshotEntry {
                integrity: stored.integrity.clone(),
                byte_len: stored.byte_len as u32,
            });
        }
        if let Some(old_integrity) = old_integrity
            && old_integrity != stored.integrity
        {
            let _ = self.blob_store.remove_hash(&old_integrity).await;
        }
        self.persist_index().await?;
        Ok(())
    }

    pub async fn invalidate_repo_snapshot(&self) {
        let Some(verification) = self.verified() else {
            return;
        };
        let old_integrity = {
            let mut guard = self.index.lock().await;
            if !self.unchanged(&verification) {
                return;
            }
            guard.repo_snapshot.take().map(|entry| entry.integrity)
        };

        if let Err(err) = self.persist_index().await {
            log::warn!(
                "[Library] media repo snapshot index persist failed; err={}",
                err
            );
        }

        if let Some(old_integrity) = old_integrity {
            let _ = self.blob_store.remove_hash(&old_integrity).await;
        }
    }

    pub async fn remove_movie_batches(
        &self,
        library_id: LibraryId,
        batch_ids: &[MovieBatchId],
    ) {
        let Some(verification) = self.verified() else {
            return;
        };
        let mut guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            return;
        }
        for batch_id in batch_ids {
            guard.movie_batches.remove(&MovieBatchCacheKey {
                library_id,
                batch_id: *batch_id,
            });
        }
    }

    /// Update the stored version for a movie batch without touching the blob bytes.
    ///
    /// This is used when the server reports a version bump but also provides a
    /// content hash that matches the client's cached bytes.
    pub async fn set_movie_batch_version(
        &self,
        library_id: LibraryId,
        batch_id: MovieBatchId,
        version: u64,
    ) -> bool {
        let Some(verification) = self.verified() else {
            return false;
        };
        let mut guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            return false;
        }
        let key = MovieBatchCacheKey {
            library_id,
            batch_id,
        };
        let Some(entry) = guard.movie_batches.get_mut(&key) else {
            return false;
        };
        if entry.version == version {
            return false;
        }
        entry.version = version;
        true
    }

    pub async fn remove_series_bundles(
        &self,
        library_id: LibraryId,
        series_ids: &[SeriesID],
    ) {
        let Some(verification) = self.verified() else {
            return;
        };
        let mut guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            return;
        }
        for series_id in series_ids {
            guard.series_bundles.remove(&SeriesBundleCacheKey {
                library_id,
                series_id: *series_id,
            });
        }
    }

    pub async fn put_movie_batch(
        &self,
        library_id: LibraryId,
        batch_id: MovieBatchId,
        version: u64,
        bytes: &[u8],
    ) -> anyhow::Result<cacache::Integrity> {
        let verification = self.verified().ok_or_else(|| {
            anyhow::anyhow!("Content access verification required")
        })?;
        if !verification.permitted_library_ids.contains(&library_id) {
            anyhow::bail!("Library is outside verified account scope");
        }

        let stored = self.blob_store.write_hash(bytes).await?;
        let mut guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            anyhow::bail!("Content access changed during cache write");
        }
        guard.movie_batches.insert(
            MovieBatchCacheKey {
                library_id,
                batch_id,
            },
            CachedMediaRepoBlob {
                version,
                integrity: stored.integrity.clone(),
                byte_len: stored.byte_len as u32,
            },
        );
        Ok(stored.integrity)
    }

    pub async fn put_series_bundle(
        &self,
        library_id: LibraryId,
        series_id: SeriesID,
        version: u64,
        bytes: &[u8],
    ) -> anyhow::Result<cacache::Integrity> {
        let verification = self.verified().ok_or_else(|| {
            anyhow::anyhow!("Content access verification required")
        })?;
        if !verification.permitted_library_ids.contains(&library_id) {
            anyhow::bail!("Library is outside verified account scope");
        }

        let stored = self.blob_store.write_hash(bytes).await?;
        let mut guard = self.index.lock().await;
        if !self.unchanged(&verification) {
            anyhow::bail!("Content access changed during cache write");
        }
        guard.series_bundles.insert(
            SeriesBundleCacheKey {
                library_id,
                series_id,
            },
            CachedMediaRepoBlob {
                version,
                integrity: stored.integrity.clone(),
                byte_len: stored.byte_len as u32,
            },
        );
        Ok(stored.integrity)
    }

    pub async fn persist_index(&self) -> anyhow::Result<()> {
        let Some(verification) = self.verified() else {
            return Ok(());
        };
        let snapshot = {
            let guard = self.index.lock().await;
            if !self.unchanged(&verification) {
                return Ok(());
            }
            snapshot_index(&guard)
        };

        if !self.unchanged(&verification) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&snapshot)?;
        write_atomic(&self.scoped_index_path(&verification), &bytes)?;
        Ok(())
    }
}

fn snapshot_index(index: &MediaRepoCacheIndex) -> MediaRepoCacheIndexFile {
    let mut movie_batches = Vec::with_capacity(index.movie_batches.len());
    for (key, value) in index.movie_batches.iter() {
        movie_batches.push(MovieBatchCacheEntryFile {
            library_id: key.library_id,
            batch_id: key.batch_id,
            version: value.version,
            integrity: value.integrity.to_string(),
            byte_len: value.byte_len,
        });
    }
    movie_batches
        .sort_by_key(|e| (e.library_id.to_uuid(), e.batch_id.as_u32()));

    let mut series_bundles = Vec::with_capacity(index.series_bundles.len());
    for (key, value) in index.series_bundles.iter() {
        series_bundles.push(SeriesBundleCacheEntryFile {
            library_id: key.library_id,
            series_id: key.series_id,
            version: value.version,
            integrity: value.integrity.to_string(),
            byte_len: value.byte_len,
        });
    }
    series_bundles
        .sort_by_key(|e| (e.library_id.to_uuid(), e.series_id.to_uuid()));

    let repo_snapshot =
        index
            .repo_snapshot
            .as_ref()
            .map(|entry| RepoSnapshotCacheEntryFile {
                integrity: entry.integrity.to_string(),
                byte_len: entry.byte_len,
            });

    MediaRepoCacheIndexFile {
        schema_version: 1,
        movie_batches,
        series_bundles,
        repo_snapshot,
    }
}

fn load_index_file(path: &Path) -> Option<MediaRepoCacheIndex> {
    let bytes = std::fs::read(path).ok()?;

    let parsed: Option<MediaRepoCacheIndexFile> =
        serde_json::from_slice(&bytes).ok();

    Some(index_from_file(parsed?))
}

fn index_from_file(parsed: MediaRepoCacheIndexFile) -> MediaRepoCacheIndex {
    let mut index = MediaRepoCacheIndex::default();

    for entry in parsed.movie_batches {
        let Ok(integrity) = entry.integrity.parse::<cacache::Integrity>()
        else {
            continue;
        };
        index.movie_batches.insert(
            MovieBatchCacheKey {
                library_id: entry.library_id,
                batch_id: entry.batch_id,
            },
            CachedMediaRepoBlob {
                version: entry.version,
                integrity,
                byte_len: entry.byte_len,
            },
        );
    }

    for entry in parsed.series_bundles {
        let Ok(integrity) = entry.integrity.parse::<cacache::Integrity>()
        else {
            continue;
        };
        index.series_bundles.insert(
            SeriesBundleCacheKey {
                library_id: entry.library_id,
                series_id: entry.series_id,
            },
            CachedMediaRepoBlob {
                version: entry.version,
                integrity,
                byte_len: entry.byte_len,
            },
        );
    }

    if let Some(entry) = parsed.repo_snapshot
        && let Ok(integrity) = entry.integrity.parse::<cacache::Integrity>()
    {
        index.repo_snapshot = Some(CachedRepoSnapshotEntry {
            integrity,
            byte_len: entry.byte_len,
        });
    }

    index
}

fn media_repo_cache_root_for_namespace(
    namespace: &MediaRepoCacheNamespace,
) -> anyhow::Result<MediaRepoCacheRoot> {
    let proj_dirs = ProjectDirs::from("", "ferrex", "ferrex-player")
        .ok_or_else(|| anyhow::anyhow!("Failed to resolve ProjectDirs"))?;
    let root: PathBuf = proj_dirs
        .cache_dir()
        .join("media-repo")
        .join(namespace.as_str());
    Ok(MediaRepoCacheRoot::new(root))
}

fn namespace_for_server_url(server_url: &str) -> MediaRepoCacheNamespace {
    let normalized = normalize_server_url(server_url);
    let digest = sha2::Sha256::digest(normalized.as_bytes());
    MediaRepoCacheNamespace(hex_encode(&digest[..16]))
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

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp_path = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|v| v.to_str()).unwrap_or("index"),
        nanos
    ));
    std::fs::write(&tmp_path, bytes)?;
    std::fs::rename(tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use sha2::Digest;

    fn fixture_cache(root: PathBuf) -> PlayerDiskMediaRepoCache {
        std::fs::create_dir_all(&root).unwrap();
        PlayerDiskMediaRepoCache {
            blob_store: Arc::new(MediaRepoBlobStore::new(
                MediaRepoCacheRoot::new(root.clone()),
            )),
            namespace: namespace_for_server_url("https://server.test"),
            index_path: root.join("media-repo-index-v1.json"),
            index: Arc::new(Mutex::new(MediaRepoCacheIndex::default())),
            authority_epoch: Arc::new(AtomicU64::new(0)),
            bound_epoch: None,
            known_revisions: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            verification: Arc::new(parking_lot::RwLock::new(None)),
        }
    }

    #[tokio::test]
    async fn cached_catalog_bytes_require_current_account_server_and_policy() {
        use ferrex_core::domain::content_access::ContentAccessSnapshot;
        use ferrex_model::chrono::{Duration, Utc};
        let root = std::env::temp_dir()
            .join(format!("ferrex-authority-{}", uuid::Uuid::new_v4()));
        let cache = fixture_cache(root.clone());
        let library = LibraryId(uuid::Uuid::new_v4());
        let now = Utc::now();
        let snapshot = ContentAccessSnapshot {
            account_id: uuid::Uuid::new_v4(),
            server_id: uuid::Uuid::new_v4(),
            policy_revision: 2,
            corpus_revision: 3,
            permitted_library_ids: vec![library],
            verified_at: now,
            expires_at: now + Duration::hours(24),
        };
        assert!(cache.put_repo_snapshot(b"private catalog").await.is_err());
        cache.authorize(snapshot.clone()).await.unwrap();
        let integrity = cache
            .put_movie_batch(
                library,
                MovieBatchId::new(1).unwrap(),
                1,
                b"private catalog",
            )
            .await
            .unwrap();
        cache.put_repo_snapshot(b"private snapshot").await.unwrap();
        cache.persist_index().await.unwrap();
        assert_eq!(
            cache.read_hash(&integrity).await.unwrap(),
            b"private catalog"
        );
        assert_eq!(
            cache.read_repo_snapshot().await.unwrap(),
            b"private snapshot"
        );
        assert!(
            cache.matches_identity(snapshot.account_id, "https://server.test/")
        );
        assert!(
            !cache.matches_identity(snapshot.account_id, "https://other.test")
        );
        let previous_load = cache.for_current_authority(&snapshot).unwrap();
        cache.revoke();
        assert!(cache.read_hash(&integrity).await.is_err());
        assert!(cache.read_repo_snapshot().await.is_none());
        assert!(
            cache
                .list_movie_batches_for_library(library)
                .await
                .is_empty()
        );
        cache.authorize(snapshot.clone()).await.unwrap();
        assert_eq!(
            cache.read_hash(&integrity).await.unwrap(),
            b"private catalog"
        );
        assert!(previous_load.read_hash(&integrity).await.is_err());
        assert!(
            previous_load
                .put_repo_snapshot(b"stale background write")
                .await
                .is_err()
        );
        assert_eq!(
            cache.read_repo_snapshot().await.unwrap(),
            b"private snapshot"
        );
        for variant in 0..3 {
            let mut changed = snapshot.clone();
            match variant {
                0 => changed.account_id = uuid::Uuid::new_v4(),
                1 => changed.server_id = uuid::Uuid::new_v4(),
                _ => changed.policy_revision += 1,
            }
            cache.authorize(changed).await.unwrap();
            assert!(cache.read_hash(&integrity).await.is_err());
            assert!(cache.read_repo_snapshot().await.is_none());
        }
        let mut revoked = snapshot.clone();
        revoked.policy_revision += 1;
        revoked.permitted_library_ids.clear();
        cache.authorize(revoked).await.unwrap();
        assert!(
            cache
                .list_movie_batches_for_library(library)
                .await
                .is_empty()
        );
        assert!(
            cache
                .put_movie_batch(
                    library,
                    MovieBatchId::new(2).unwrap(),
                    1,
                    b"denied"
                )
                .await
                .is_err()
        );
        assert!(
            cache.authorize(snapshot.clone()).await.is_err(),
            "known revocation cannot be downgraded by a delayed snapshot"
        );
        cache.revoke();
        let mut expired = snapshot;
        expired.verified_at -= Duration::hours(24);
        expired.expires_at -= Duration::hours(24);
        assert!(cache.authorize(expired).await.is_err());
        assert!(cache.read_hash(&integrity).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_hash_u64_from_integrity_matches_sha256_prefix() {
        let bytes = b"ferrex-media-repo-hash-test";
        let digest = sha2::Sha256::digest(bytes);
        let b64 = base64::engine::general_purpose::STANDARD.encode(digest);
        let integrity: cacache::Integrity =
            format!("sha256-{}", b64).parse().expect("integrity parse");

        let expected: [u8; 8] = digest[..8]
            .try_into()
            .expect("sha256 digest must be at least 8 bytes");
        let expected = u64::from_be_bytes(expected);

        assert_eq!(content_hash_u64_from_integrity(&integrity), Some(expected));
    }

    #[test]
    fn normalize_server_url_is_stable() {
        assert_eq!(
            normalize_server_url("HTTPS://localhost:3000/"),
            "https://localhost:3000"
        );
        assert_ne!(
            namespace_for_server_url("https://server.test/Ferrex"),
            namespace_for_server_url("https://server.test/ferrex")
        );
    }
}
