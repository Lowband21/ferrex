//! Grace period for media files that disappear from disk.
//!
//! A folder scan that finds a stored file missing records when it went
//! missing instead of tombstoning it, so a quality upgrade that deletes the
//! old file before writing its replacement keeps the title listed. The
//! settler runs periodically: a file back on disk is cleared, and a file still
//! missing after the grace period is tombstoned, unless its library root is
//! unreachable (an unmounted share must not empty the catalog).
//!
//! A program that manages the files can also say that it has deleted one for
//! good. Such a file needs no grace period.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use ferrex_model::{MediaID, MovieID};
use uuid::Uuid;

use crate::api::types::MarkSystemCollectionsStaleRequest;
use crate::database::repository_ports::{
    collections::CollectionRepository, intelligence::IntelligenceRepository,
};
use crate::domain::scan::actors::folder::is_hidden_in;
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

    /// Mark the available files of a library at or below these paths as
    /// missing.
    async fn mark_missing(
        &self,
        library_id: LibraryId,
        paths: &[PathBuf],
    ) -> Result<u64>;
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
        self.settle_before(cutoff, |_| true).await
    }

    /// Settle the files at or below `paths` at once, because the program that
    /// manages them has deleted them. Files still on disk stay listed, and so
    /// does everything below a root that cannot be reached.
    pub async fn settle_deleted(
        &self,
        library_id: LibraryId,
        paths: &[PathBuf],
        now: DateTime<Utc>,
    ) -> Result<MissingSettlement> {
        self.files.mark_missing(library_id, paths).await?;
        // The database has a clock of its own, which may be ahead.
        let cutoff = now + Duration::days(1);
        self.settle_before(cutoff, |file| {
            let path = Path::new(&file.path_norm);
            file.library_id == library_id
                && paths.iter().any(|deleted| path.starts_with(deleted))
        })
        .await
    }

    async fn settle_before(
        &self,
        cutoff: DateTime<Utc>,
        concerns: impl Fn(&MissingMediaFile) -> bool,
    ) -> Result<MissingSettlement> {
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
            for file in batch.into_iter().filter(&concerns) {
                match on_disk(&file.path_norm).await {
                    OnDisk::Present if !in_hidden(&file, &mut roots).await => {
                        returned.push(file.id)
                    }
                    OnDisk::Present | OnDisk::Gone
                        if root_reachable(&file, &mut roots).await =>
                    {
                        expired.push(file)
                    }
                    OnDisk::Present | OnDisk::Gone | OnDisk::Unknown => {
                        settlement.deferred += 1
                    }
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

/// What the folder of a library says while files settle.
#[derive(Debug)]
struct Root {
    /// The folder as somebody entered it.
    entered: PathBuf,
    /// The folder without links, which files are named after. Nobody knows it
    /// while a link leads nowhere.
    real: Option<PathBuf>,
    /// Whether it lists something. An unmounted share leaves an empty folder.
    filled: bool,
}

impl Root {
    async fn ask(folder: &str) -> Self {
        let filled = match tokio::fs::read_dir(folder).await {
            Ok(mut entries) => {
                matches!(entries.next_entry().await, Ok(Some(_)))
            }
            Err(_) => false,
        };
        Self {
            entered: folder.into(),
            real: tokio::fs::canonicalize(folder).await.ok(),
            filled,
        }
    }

    /// The name of this folder that the path of a file begins with, if the
    /// file is from here.
    fn around(&self, file: &Path) -> Option<&Path> {
        let mut names = iter::once(&self.entered).chain(&self.real);
        names
            .find(|name| file.starts_with(name))
            .map(PathBuf::as_path)
    }
}

/// Every folder is asked only once while files settle.
async fn ask_once<'a>(
    roots: &'a mut HashMap<String, Root>,
    folder: &str,
) -> &'a Root {
    match roots.entry(folder.to_owned()) {
        Entry::Occupied(known) => known.into_mut(),
        Entry::Vacant(new) => new.insert(Root::ask(folder).await),
    }
}

/// Whether a file lies in a hidden folder of its library, such as a recycle
/// bin. It is as good as gone there.
async fn in_hidden(
    file: &MissingMediaFile,
    roots: &mut HashMap<String, Root>,
) -> bool {
    let path = Path::new(&file.path_norm);
    let mut hidden = false;
    for folder in &file.library_roots {
        match ask_once(roots, folder).await.around(path) {
            Some(library) if !is_hidden_in(library, path) => return false,
            Some(_) => hidden = true,
            None => {}
        }
    }
    hidden
}

/// A file under a root that cannot be listed, or lists nothing, waits: the
/// share may be unmounted. A file outside every library root may be tombstoned,
/// but not while one of them is a link that leads nowhere. The file could be
/// from there.
async fn root_reachable(
    file: &MissingMediaFile,
    roots: &mut HashMap<String, Root>,
) -> bool {
    let path = Path::new(&file.path_norm);
    let (mut inside, mut unknown) = (false, false);
    for folder in &file.library_roots {
        let root = ask_once(roots, folder).await;
        if root.around(path).is_some() {
            if !root.filled {
                return false;
            }
            inside = true;
        }
        unknown |= root.real.is_none();
    }
    inside || !unknown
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

        /// The files of the tests are missing from the beginning.
        async fn mark_missing(
            &self,
            _library_id: LibraryId,
            _paths: &[PathBuf],
        ) -> Result<u64> {
            Ok(0)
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

    /// Which of these files have left their library when the grace period is
    /// over.
    #[cfg(unix)]
    async fn leave<const N: usize>(all: [MissingMediaFile; N]) -> [bool; N] {
        let files = Arc::new(MemoryFiles::default());
        let listed = all.iter().map(|file| (file.clone(), true));
        files.files.lock().await.extend(listed);
        let grace = std::time::Duration::from_secs(15 * 60);
        let settler = MissingMediaSettler::new(files.clone(), grace);
        settler.settle(Utc::now()).await.unwrap();
        let left = files.files.lock().await;
        all.map(|file| {
            left.iter().any(|(one, stays)| one.id == file.id && !stays)
        })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_library_that_is_a_link_waits_for_its_share() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let long_ago = Utc::now() - Duration::hours(1);
        let gone_from = |place: &str| {
            let link = home.join(format!("Link to {place}"));
            std::os::unix::fs::symlink(home.join(place), &link).unwrap();
            MissingMediaFile {
                library_roots: vec![link.to_string_lossy().into_owned()],
                ..missing(&home.join(place), "Movie/gone.mkv", long_ago)
            }
        };
        std::fs::create_dir(home.join("unmounted")).unwrap();
        std::fs::create_dir_all(home.join("mounted/Other Movie")).unwrap();
        let deleted = gone_from("mounted");
        let taken_out = MissingMediaFile {
            library_roots: deleted.library_roots.clone(),
            ..missing(&home.join("elsewhere"), "Movie/gone.mkv", long_ago)
        };
        let files = [
            gone_from("unmounted"),
            gone_from("nowhere"),
            deleted,
            taken_out,
        ];
        assert_eq!(leave(files).await, [false, false, true, true]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_film_in_a_recycle_bin_is_gone_although_it_is_on_the_disk() {
        let temp = tempfile::tempdir().unwrap();
        // That the library itself is in a hidden folder says nothing.
        let home = temp.path().canonicalize().unwrap().join(".media");
        let (films, link) = (home.join("films"), home.join("link"));
        let long_ago = Utc::now() - Duration::hours(1);
        let film_in = |folder: &str| {
            std::fs::create_dir_all(films.join(folder)).unwrap();
            let film = films.join(folder).join("film.mkv");
            std::fs::write(film, b"film").unwrap();
            missing(&films, &format!("{folder}/film.mkv"), long_ago)
        };
        let deleted = film_in("#recycle");
        std::os::unix::fs::symlink(&films, &link).unwrap();
        let deleted_through_a_link = MissingMediaFile {
            id: Uuid::now_v7(),
            library_roots: vec![link.to_string_lossy().into_owned()],
            ..deleted.clone()
        };
        let files = [deleted, deleted_through_a_link, film_in("Film (2001)")];
        assert_eq!(leave(files).await, [true, true, false]);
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

    #[tokio::test]
    async fn an_announced_deletion_needs_no_grace_period() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("films");
        std::fs::create_dir_all(root.join("Stays")).unwrap();
        std::fs::write(root.join("Stays/film.mkv"), b"film").unwrap();
        // The clock of the database is a little ahead.
        let now = Utc::now();
        let since = now + Duration::seconds(3);
        let gone = missing(&root, "Gone/film.mkv", since);
        let other = missing(&root, "Gone 2/film.mkv", since);
        let stays = missing(&root, "Stays/film.mkv", since);
        let files = Arc::new(MemoryFiles::default());
        let all = [&gone, &other, &stays];
        let all = all.into_iter().map(|file| (file.clone(), true));
        files.files.lock().await.extend(all);

        let grace = std::time::Duration::from_secs(15 * 60);
        let settler = MissingMediaSettler::new(files.clone(), grace);
        let deleted = [root.join("Gone"), root.join("Stays/film.mkv")];
        let settlement = settler
            .settle_deleted(gone.library_id, &deleted, now)
            .await
            .unwrap();

        let expected = MissingSettlement {
            tombstoned: 1,
            returned: 1,
            deferred: 0,
        };
        assert_eq!(settlement, expected);
        let left = files.files.lock().await;
        let left: Vec<_> = left.iter().map(|(f, on)| (f.id, *on)).collect();
        assert_eq!(left, [(gone.id, false), (other.id, true)]);
    }

    /// The folder of the library has become a link since. Its files are named
    /// after the place that the link leads to.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_announced_deletion_waits_while_the_share_is_away() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let (share, films) = (home.join("share"), home.join("films"));
        std::fs::create_dir(&share).unwrap();
        std::os::unix::fs::symlink(&share, &films).unwrap();
        let now = Utc::now();
        let gone = MissingMediaFile {
            library_roots: vec![films.to_string_lossy().into_owned()],
            ..missing(&share, "Gone/film.mkv", now)
        };
        let library = gone.library_id;
        let files = Arc::new(MemoryFiles::default());
        files.files.lock().await.push((gone, true));
        let grace = std::time::Duration::from_secs(15 * 60);
        let settler = MissingMediaSettler::new(files, grace);
        let deleted = [share.join("Gone")];
        let settle = || settler.settle_deleted(library, &deleted, now);

        let away = settle().await.unwrap();
        assert_eq!((away.tombstoned, away.deferred), (0, 1));

        std::fs::create_dir(share.join("Stays")).unwrap();
        let back = settle().await.unwrap();
        assert_eq!((back.tombstoned, back.deferred), (1, 0));
    }
}
