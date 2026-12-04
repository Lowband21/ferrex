//! Grace period for media files that disappear from disk.
//!
//! A folder scan that finds a stored file missing records when it went
//! missing instead of tombstoning it, so a quality upgrade that deletes the
//! old file before writing its replacement keeps the title listed. The
//! settler runs periodically: a file back on disk is cleared, and a file still
//! missing after the grace period is tombstoned, unless its library root is
//! unreachable (an unmounted share must not empty the catalog).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use ferrex_model::{MediaID, MovieID};
use uuid::Uuid;

use crate::api::types::MarkSystemCollectionsStaleRequest;
use crate::database::repository_ports::{
    collections::CollectionRepository, intelligence::IntelligenceRepository,
};
use crate::error::Result;
use crate::types::ids::LibraryId;

/// Tombstone reason for a file still missing after its grace period.
pub const MISSING_AFTER_GRACE: &str = "missing_after_grace";

const SETTLE_BATCH: i64 = 256;

/// An available media file that a scan found missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingMediaFile {
    pub id: Uuid,
    pub library_id: LibraryId,
    pub media_id: MediaID,
    pub path_norm: String,
    pub missing_since: DateTime<Utc>,
    /// Root paths of the file's library.
    pub library_roots: Vec<String>,
    /// The movie whose current file this is, if any.
    pub current_file_of_movie: Option<MovieID>,
}

#[async_trait]
pub trait MissingMediaRepository: Send + Sync {
    /// Available files marked missing at or before `cutoff`, ordered by
    /// `(missing_since, id)`, starting after `after`.
    async fn list_missing_before(
        &self,
        cutoff: DateTime<Utc>,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<MissingMediaFile>>;

    /// Tombstone the given files that are still available and missing since
    /// at or before `cutoff`. Returns the IDs tombstoned.
    async fn tombstone_missing(
        &self,
        ids: &[Uuid],
        cutoff: DateTime<Utc>,
        reason: &str,
    ) -> Result<Vec<Uuid>>;

    /// Clear the missing mark of files found on disk again.
    async fn clear_missing(&self, ids: &[Uuid]) -> Result<u64>;
}

/// What one settle pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MissingSettlement {
    /// Files tombstoned after their grace period.
    pub tombstoned: usize,
    /// Files found on disk again.
    pub returned: usize,
    /// Files left pending because their library root or path could not be
    /// read.
    pub deferred: usize,
}

/// Settles missing media files once their grace period has passed.
pub struct MissingMediaSettler {
    files: Arc<dyn MissingMediaRepository>,
    intelligence: Option<Arc<dyn IntelligenceRepository>>,
    collections: Option<Arc<dyn CollectionRepository>>,
    grace: Duration,
}

impl std::fmt::Debug for MissingMediaSettler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MissingMediaSettler")
            .field("grace", &self.grace)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnDisk {
    Present,
    Gone,
    Unknown,
}

impl MissingMediaSettler {
    pub fn new(
        files: Arc<dyn MissingMediaRepository>,
        grace: std::time::Duration,
    ) -> Self {
        Self {
            files,
            intelligence: None,
            collections: None,
            grace: Duration::from_std(grace).unwrap_or(Duration::MAX),
        }
    }

    pub fn with_intelligence_repository(
        mut self,
        intelligence: Arc<dyn IntelligenceRepository>,
    ) -> Self {
        self.intelligence = Some(intelligence);
        self
    }

    pub fn with_collection_repository(
        mut self,
        collections: Arc<dyn CollectionRepository>,
    ) -> Self {
        self.collections = Some(collections);
        self
    }

    /// Clear files that are back and tombstone files missing since before
    /// `now` minus the grace period.
    pub async fn settle(
        &self,
        now: DateTime<Utc>,
    ) -> Result<MissingSettlement> {
        let cutoff = now.checked_sub_signed(self.grace).unwrap_or(now);
        let mut settlement = MissingSettlement::default();
        let mut roots = HashMap::new();
        let mut after = None;
        loop {
            let batch = self
                .files
                .list_missing_before(cutoff, after, SETTLE_BATCH)
                .await?;
            let Some(last) = batch.last() else { break };
            after = Some((last.missing_since, last.id));
            let complete = (batch.len() as i64) < SETTLE_BATCH;

            let mut returned = Vec::new();
            let mut expired = Vec::new();
            for file in batch {
                match on_disk(&file.path_norm).await {
                    OnDisk::Present => returned.push(file.id),
                    OnDisk::Gone if root_reachable(&file, &mut roots).await => {
                        expired.push(file)
                    }
                    OnDisk::Gone | OnDisk::Unknown => settlement.deferred += 1,
                }
            }

            if !returned.is_empty() {
                settlement.returned +=
                    self.files.clear_missing(&returned).await? as usize;
            }
            if !expired.is_empty() {
                let ids: Vec<Uuid> =
                    expired.iter().map(|file| file.id).collect();
                let tombstoned: HashSet<Uuid> = self
                    .files
                    .tombstone_missing(&ids, cutoff, MISSING_AFTER_GRACE)
                    .await?
                    .into_iter()
                    .collect();
                settlement.tombstoned += tombstoned.len();
                let removed: Vec<&MissingMediaFile> = expired
                    .iter()
                    .filter(|file| tombstoned.contains(&file.id))
                    .collect();
                self.publish_removals(&removed).await?;
            }

            if complete {
                break;
            }
        }
        Ok(settlement)
    }

    async fn publish_removals(
        &self,
        removed: &[&MissingMediaFile],
    ) -> Result<()> {
        if let Some(intelligence) = &self.intelligence {
            for file in removed {
                // A movie already re-pointed at its replacement is unchanged.
                if matches!(file.media_id, MediaID::Movie(_))
                    && file.current_file_of_movie.is_none()
                {
                    continue;
                }
                intelligence
                    .invalidate_media_catalog_change(
                        file.library_id,
                        file.media_id,
                        MISSING_AFTER_GRACE,
                    )
                    .await?;
            }
        }
        if let Some(collections) = &self.collections {
            let libraries: HashSet<LibraryId> =
                removed.iter().map(|file| file.library_id).collect();
            for library_id in libraries {
                collections
                    .mark_system_collections_stale(
                        MarkSystemCollectionsStaleRequest::catalog(Some(
                            library_id,
                        )),
                    )
                    .await?;
            }
        }
        Ok(())
    }
}

async fn on_disk(path: &str) -> OnDisk {
    match tokio::fs::try_exists(path).await {
        Ok(true) => OnDisk::Present,
        Ok(false) => OnDisk::Gone,
        Err(_) => OnDisk::Unknown,
    }
}

/// A file outside every library root may be tombstoned. A file under a root
/// that cannot be listed, or lists nothing, waits: the share may be unmounted.
async fn root_reachable(
    file: &MissingMediaFile,
    cache: &mut HashMap<String, bool>,
) -> bool {
    let path = Path::new(&file.path_norm);
    let Some(root) = file
        .library_roots
        .iter()
        .find(|root| path.starts_with(Path::new(root.as_str())))
    else {
        return true;
    };
    if let Some(reachable) = cache.get(root) {
        return *reachable;
    }
    let reachable = match tokio::fs::read_dir(root).await {
        Ok(mut entries) => matches!(entries.next_entry().await, Ok(Some(_))),
        Err(_) => false,
    };
    cache.insert(root.clone(), reachable);
    reachable
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::VideoMediaType;
    use tokio::sync::Mutex;

    #[derive(Default)]
    struct MemoryFiles {
        files: Mutex<Vec<(MissingMediaFile, bool)>>,
    }

    #[async_trait]
    impl MissingMediaRepository for MemoryFiles {
        async fn list_missing_before(
            &self,
            cutoff: DateTime<Utc>,
            after: Option<(DateTime<Utc>, Uuid)>,
            limit: i64,
        ) -> Result<Vec<MissingMediaFile>> {
            let mut listed: Vec<_> = self
                .files
                .lock()
                .await
                .iter()
                .filter(|(file, available)| {
                    *available
                        && file.missing_since <= cutoff
                        && after.is_none_or(|key| {
                            (file.missing_since, file.id) > key
                        })
                })
                .map(|(file, _)| file.clone())
                .collect();
            listed.sort_by_key(|file| (file.missing_since, file.id));
            listed.truncate(limit as usize);
            Ok(listed)
        }

        async fn tombstone_missing(
            &self,
            ids: &[Uuid],
            cutoff: DateTime<Utc>,
            _reason: &str,
        ) -> Result<Vec<Uuid>> {
            let mut tombstoned = Vec::new();
            for (file, available) in self.files.lock().await.iter_mut() {
                if ids.contains(&file.id)
                    && *available
                    && file.missing_since <= cutoff
                {
                    *available = false;
                    tombstoned.push(file.id);
                }
            }
            Ok(tombstoned)
        }

        async fn clear_missing(&self, ids: &[Uuid]) -> Result<u64> {
            let mut files = self.files.lock().await;
            let before = files.len();
            files.retain(|(file, _)| !ids.contains(&file.id));
            Ok((before - files.len()) as u64)
        }
    }

    fn missing(
        root: &Path,
        name: &str,
        since: DateTime<Utc>,
    ) -> MissingMediaFile {
        MissingMediaFile {
            id: Uuid::now_v7(),
            library_id: LibraryId(Uuid::nil()),
            media_id: MediaID::new(VideoMediaType::Movie),
            path_norm: root.join(name).to_string_lossy().into_owned(),
            missing_since: since,
            library_roots: vec![root.to_string_lossy().into_owned()],
            current_file_of_movie: None,
        }
    }

    #[tokio::test]
    async fn settles_returned_expired_and_unreachable_files() {
        let temp = tempfile::tempdir().unwrap();
        let mounted = temp.path().join("mounted");
        let unmounted = temp.path().join("unmounted");
        std::fs::create_dir_all(mounted.join("Movie")).unwrap();
        std::fs::write(mounted.join("Movie/back.mkv"), b"back").unwrap();

        let now = Utc::now();
        let long_ago = now - Duration::hours(1);
        let back = missing(&mounted, "Movie/back.mkv", long_ago);
        let gone = missing(&mounted, "Movie/gone.mkv", long_ago);
        let recent = missing(&mounted, "Movie/recent.mkv", now);
        let offline = missing(&unmounted, "Movie/offline.mkv", long_ago);
        let files = Arc::new(MemoryFiles::default());
        files.files.lock().await.extend(
            [&back, &gone, &recent, &offline]
                .into_iter()
                .map(|file| (file.clone(), true)),
        );

        let settler = MissingMediaSettler::new(
            files.clone(),
            std::time::Duration::from_secs(15 * 60),
        );
        let settlement = settler.settle(now).await.unwrap();

        assert_eq!(
            settlement,
            MissingSettlement {
                tombstoned: 1,
                returned: 1,
                deferred: 1,
            }
        );
        let state: HashMap<Uuid, bool> = files
            .files
            .lock()
            .await
            .iter()
            .map(|(file, available)| (file.id, *available))
            .collect();
        assert!(!state.contains_key(&back.id), "returned file is cleared");
        assert_eq!(state.get(&gone.id), Some(&false));
        assert_eq!(state.get(&recent.id), Some(&true), "still in grace");
        assert_eq!(state.get(&offline.id), Some(&true), "root unreachable");
    }
}
