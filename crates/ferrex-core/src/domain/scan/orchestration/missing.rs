//! Grace period for media files that disappear from disk.
//!
//! A folder scan that finds a stored file missing records when it went
//! missing instead of tombstoning it, so a quality upgrade that deletes the
//! old file before writing its replacement keeps the title listed. The
//! settler runs periodically: a file back on disk is cleared, and a file still
//! missing after the grace period is tombstoned, unless its library root is
//! unreachable (an unmounted share must not empty the catalog).
//!
//! A file that is on the disk can be missing as well: somebody has moved it
//! into a recycle bin, or has made a rule that leaves it out.
//!
//! A program that manages the files can also say that it has deleted one for
//! good. Such a file needs no grace period.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use ferrex_model::{MediaID, MovieID};
use tokio::{task::AbortHandle, time::timeout};
use tracing::{info, warn};
use uuid::Uuid;

use crate::api::types::MarkSystemCollectionsStaleRequest;
use crate::database::repository_ports::{
    collections::CollectionRepository, intelligence::IntelligenceRepository,
};
use crate::domain::scan::actors::folder::ScannerFileFilterPolicy;
use crate::error::Result;
use crate::types::ids::LibraryId;

/// Tombstone reason for a file still missing after its grace period.
pub const MISSING_AFTER_GRACE: &str = "missing_after_grace";

const SETTLE_BATCH: i64 = 256;

/// How many of the files that leave in one pass the log names.
const NAMED: usize = 50;

/// A disk that takes longer to answer does not answer.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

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
    ///
    /// Unless this is `despite_scans`, a file waits until the scan of its
    /// library has ended, or that of another one that has its folder by now. If
    /// it was marked while that ran, the end has to be before `cutoff` as well.
    /// The file can have moved to a folder that nobody has read yet, and once it
    /// has left, nobody recognizes it there.
    async fn list_missing_before(
        &self,
        cutoff: DateTime<Utc>,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
        despite_scans: bool,
    ) -> Result<Vec<MissingMediaFile>>;

    /// Tombstone the given files that are still available and missing since
    /// at or before `cutoff`. Returns the IDs tombstoned. The next scan reads
    /// their folders again whatever it remembers of them, because a folder can
    /// come back as it was.
    async fn tombstone_missing(
        &self,
        files: &[MissingMediaFile],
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

    /// Mark the available files of a library that lie in none of these places
    /// as missing, and forget what scans noted about folders out there once no
    /// file of theirs is left. Nothing happens if somebody has given the
    /// library other folders than `library_roots` meanwhile.
    async fn miss_outside(
        &self,
        library_id: LibraryId,
        library_roots: &[String],
        places: &[String],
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
    filters: Arc<ScannerFileFilterPolicy>,
    grace: Duration,
    patience: std::time::Duration,
    /// The library folders that owe an answer. Each question holds a thread
    /// until then, be it for days.
    silent: Mutex<HashMap<String, AbortHandle>>,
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
            filters: Arc::default(),
            grace: Duration::from_std(grace).unwrap_or(Duration::MAX),
            patience: PATIENCE,
            silent: Mutex::default(),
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

    /// The settings about files that scans go by.
    pub fn with_file_filters(
        mut self,
        filters: ScannerFileFilterPolicy,
    ) -> Self {
        self.filters = Arc::new(filters);
        self
    }

    /// Mark what lies in those of these folders of a library that are gone, and
    /// say which they are. A full scan lists only what is there, so it does not
    /// come to them. Like every missing file, theirs wait for the grace period.
    /// While their share is off, nobody can say what is gone.
    pub async fn miss_gone_folders(
        &self,
        library_id: LibraryId,
        library_roots: &[String],
        folders: impl IntoIterator<Item = String>,
    ) -> Result<Vec<String>> {
        let mut gone: Vec<String> = folders.into_iter().collect();
        // A share can go away between two answers, so this looks twice.
        for _ in 0..2 {
            let mut roots = HashMap::new();
            for folder in std::mem::take(&mut gone) {
                let path = PathBuf::from(&folder);
                let around = self.around(&path, library_roots, &mut roots);
                let Ok((place, _)) = around.await else {
                    continue;
                };
                let there = self.ask(place, tokio::fs::try_exists(path)).await;
                if matches!(there, Some(Ok(false))) {
                    gone.push(folder);
                }
            }
        }
        let paths: Vec<_> = gone.iter().map(PathBuf::from).collect();
        self.files.mark_missing(library_id, &paths).await?;
        Ok(gone)
    }

    /// Mark what lies in none of the folders of a library, because somebody has
    /// left its folder out. Files have the name that a link leads to, so nobody
    /// can say that before each of the folders tells where it is. One that
    /// lists nothing can belong to a share that is off, and what seems to be
    /// gone may have moved there.
    pub async fn miss_outside(
        &self,
        library_id: LibraryId,
        library_roots: &[String],
    ) -> Result<u64> {
        let mut roots = HashMap::new();
        let mut places = library_roots.to_vec();
        for folder in library_roots {
            let root = self.ask_once(&mut roots, folder).await;
            let real = root.real.as_ref().filter(|_| root.filled);
            let Some(real) = real else {
                return Ok(0);
            };
            places.push(real.to_string_lossy().into_owned());
        }
        if places.is_empty() {
            return Ok(0);
        }
        let files = &self.files;
        let missed = files.miss_outside(library_id, library_roots, &places);
        let missed = missed.await?;
        if missed > 0 {
            info!(
                library = %library_id,
                files = missed,
                "files lie in none of the folders of their library, so they \
                 leave it after the usual time"
            );
        }
        Ok(missed)
    }

    /// Clear files that are back and tombstone files missing since before
    /// `now` minus the grace period.
    pub async fn settle(
        &self,
        now: DateTime<Utc>,
    ) -> Result<MissingSettlement> {
        let cutoff = now.checked_sub_signed(self.grace).unwrap_or(now);
        self.settle_before(cutoff, false, |_| true).await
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
        self.settle_before(cutoff, true, |file| {
            let path = Path::new(&file.path_norm);
            file.library_id == library_id
                && paths.iter().any(|deleted| path.starts_with(deleted))
        })
        .await
    }

    async fn settle_before(
        &self,
        cutoff: DateTime<Utc>,
        despite_scans: bool,
        concerns: impl Fn(&MissingMediaFile) -> bool,
    ) -> Result<MissingSettlement> {
        let mut settlement = MissingSettlement::default();
        let mut after = None;
        loop {
            let batch = self
                .files
                .list_missing_before(cutoff, after, SETTLE_BATCH, despite_scans)
                .await?;
            let Some(last) = batch.last() else { break };
            after = Some((last.missing_since, last.id));
            let complete = (batch.len() as i64) < SETTLE_BATCH;

            let mut returned = Vec::new();
            let concerned = batch.into_iter().filter(&concerns);
            let waits = &mut settlement.deferred;
            let gone = self.look_for(concerned, &mut returned, waits).await;
            // A share can go away between two answers, and then everything on
            // it seems to be gone. So this looks once more, beginning with
            // the folders of the libraries again.
            let expired = self.look_for(gone, &mut returned, waits).await;

            if !returned.is_empty() {
                settlement.returned +=
                    self.files.clear_missing(&returned).await? as usize;
            }
            if !expired.is_empty() {
                let tombstoned: HashSet<Uuid> = self
                    .files
                    .tombstone_missing(&expired, cutoff, MISSING_AFTER_GRACE)
                    .await?
                    .into_iter()
                    .collect();
                let removed: Vec<&MissingMediaFile> = expired
                    .iter()
                    .filter(|file| tombstoned.contains(&file.id))
                    .collect();
                let named = NAMED.saturating_sub(settlement.tombstoned);
                for file in removed.iter().take(named) {
                    info!(
                        path = %file.path_norm,
                        "a file that scans no longer find has left its library"
                    );
                }
                settlement.tombstoned += tombstoned.len();
                self.publish_removals(&removed).await?;
            }

            if complete {
                break;
            }
        }
        Ok(settlement)
    }

    /// Looks for files, and gives back those that are gone.
    async fn look_for(
        &self,
        files: impl IntoIterator<Item = MissingMediaFile>,
        returned: &mut Vec<Uuid>,
        waits: &mut usize,
    ) -> Vec<MissingMediaFile> {
        let mut roots = HashMap::new();
        let mut gone = Vec::new();
        for file in files {
            match self.on_disk(&file, &mut roots).await {
                OnDisk::Present => returned.push(file.id),
                OnDisk::Gone => gone.push(file),
                OnDisk::Unknown => *waits += 1,
            }
        }
        gone
    }

    /// Whether a file is back.
    async fn on_disk(
        &self,
        file: &MissingMediaFile,
        roots: &mut HashMap<String, Root>,
    ) -> OnDisk {
        let path = Path::new(&file.path_norm);
        match self.around(path, &file.library_roots, roots).await {
            Ok((place, names)) => {
                let filters = Arc::clone(&self.filters);
                let look = look(path.to_owned(), names, filters);
                self.ask(place, look).await.unwrap_or(OnDisk::Unknown)
            }
            Err(said) => said,
        }
    }

    /// The folder of a library that something lies in, with each name of a
    /// folder around it that its path begins with.
    ///
    /// Nobody can say anything about what is in one that cannot be listed, or
    /// lists nothing: the share may be unmounted. What is outside every folder
    /// of its library is gone, but not while one of them is like that. It could
    /// be from there, if that is a link, or could have moved there.
    async fn around<'a>(
        &self,
        path: &Path,
        library_roots: &'a [String],
        roots: &mut HashMap<String, Root>,
    ) -> std::result::Result<(&'a String, Vec<PathBuf>), OnDisk> {
        let mut folders: Vec<&String> = library_roots.iter().collect();
        // Links have to say where they lead. Mostly the path tells which
        // folder it is, and then the others, on other disks, do not matter.
        if folders.iter().any(|folder| path.starts_with(folder)) {
            folders.retain(|folder| path.starts_with(folder));
        }
        let (mut around, mut place) = (Vec::new(), None);
        let mut outside = OnDisk::Gone;
        for folder in folders {
            let root = self.ask_once(roots, folder).await;
            let entered = iter::once(Path::new(folder));
            let mut names = entered.chain(root.real.as_deref());
            match names.find(|name| path.starts_with(name)) {
                Some(_) if !root.filled => return Err(OnDisk::Unknown),
                Some(name) => {
                    around.push(name.to_owned());
                    place = Some(folder);
                }
                None if !root.filled => outside = OnDisk::Unknown,
                None => {}
            }
        }
        place.map(|place| (place, around)).ok_or(outside)
    }

    /// Every folder says only once in a look what is in it.
    async fn ask_once<'a>(
        &self,
        roots: &'a mut HashMap<String, Root>,
        folder: &str,
    ) -> &'a Root {
        match roots.entry(folder.to_owned()) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                let root = self.ask(folder, Root::ask(folder.into())).await;
                new.insert(root.unwrap_or_default())
            }
        }
    }

    /// Asks the disk something about what is in a library folder. A share that
    /// is off can be silent until it is back. Nobody waits for that, and nobody
    /// asks anything else about this folder before.
    async fn ask<T: Send + 'static>(
        &self,
        folder: &str,
        question: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        let silent =
            || self.silent.lock().unwrap_or_else(PoisonError::into_inner);
        if silent().get(folder).is_some_and(|open| !open.is_finished()) {
            return None;
        }
        let mut question = tokio::spawn(question);
        if let Ok(answer) = timeout(self.patience, &mut question).await {
            return answer.ok();
        }
        warn!(
            folder,
            "a library folder does not answer, so its files wait"
        );
        silent().insert(folder.to_owned(), question.abort_handle());
        None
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
                // Searches still find a title that is in another file as well.
                intelligence
                    .refresh_media_read_model(
                        file.library_id,
                        file.media_id,
                        None,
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

/// What the folder of a library says while files settle.
#[derive(Debug, Default)]
struct Root {
    /// The folder without links, which files are named after. Nobody knows it
    /// while a link leads nowhere.
    real: Option<PathBuf>,
    /// Whether it lists something.
    filled: bool,
}

impl Root {
    async fn ask(folder: PathBuf) -> Self {
        let filled = lists_something(&folder).await;
        let real = tokio::fs::canonicalize(folder).await.ok();
        Self { real, filled }
    }
}

/// Whether there is something in a folder. An unmounted share leaves an empty
/// one.
pub(super) async fn lists_something(folder: &Path) -> bool {
    match tokio::fs::read_dir(folder).await {
        Ok(mut entries) => matches!(entries.next_entry().await, Ok(Some(_))),
        Err(_) => false,
    }
}

/// Whether a file is on the disk. One that scans leave out by now, by the
/// rules of each library folder `around` it, is as good as gone.
async fn look(
    path: PathBuf,
    around: Vec<PathBuf>,
    filters: Arc<ScannerFileFilterPolicy>,
) -> OnDisk {
    match tokio::fs::try_exists(&path).await {
        Ok(true) => {}
        Ok(false) => return OnDisk::Gone,
        Err(_) => return OnDisk::Unknown,
    }
    let mut found = OnDisk::Present;
    for library in around {
        found = match filters.leaves_out(&library, &path).await {
            Ok(false) => return OnDisk::Present,
            Ok(true) => OnDisk::Gone,
            // There is a rule, but nobody can read it at the moment.
            Err(_) => OnDisk::Unknown,
        };
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::VideoMediaType;
    use tokio::sync::{Mutex, oneshot};

    #[derive(Default)]
    struct MemoryFiles {
        files: Mutex<Vec<(MissingMediaFile, bool)>>,
        /// The places that it was told of to miss everything outside.
        places: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl MissingMediaRepository for MemoryFiles {
        async fn list_missing_before(
            &self,
            cutoff: DateTime<Utc>,
            after: Option<(DateTime<Utc>, Uuid)>,
            limit: i64,
            _despite_scans: bool,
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
            files: &[MissingMediaFile],
            cutoff: DateTime<Utc>,
            _reason: &str,
        ) -> Result<Vec<Uuid>> {
            let mut tombstoned = Vec::new();
            for (file, available) in self.files.lock().await.iter_mut() {
                if files.iter().any(|gone| gone.id == file.id)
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

        async fn miss_outside(
            &self,
            _library_id: LibraryId,
            _library_roots: &[String],
            places: &[String],
        ) -> Result<u64> {
            self.places.lock().await.extend_from_slice(places);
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
        let (away, deleted) = (gone_from("unmounted"), gone_from("mounted"));
        let taken_out = MissingMediaFile {
            library_roots: deleted.library_roots.clone(),
            ..missing(&home.join("elsewhere"), "Movie/gone.mkv", long_ago)
        };
        // It can have moved to the folder that is away.
        let mut moved = MissingMediaFile {
            id: Uuid::now_v7(),
            ..taken_out.clone()
        };
        moved.library_roots.extend(away.library_roots.clone());
        let files = [away, gone_from("nowhere"), deleted, taken_out, moved];
        assert_eq!(leave(files).await, [false, false, true, true, false]);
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
    async fn a_film_that_a_rule_leaves_out_is_as_good_as_gone() {
        let temp = tempfile::tempdir().unwrap();
        let films = temp.path().join("films");
        let long_ago = Utc::now() - Duration::hours(1);
        let film = |name: &str| {
            let file = films.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"film").unwrap();
            missing(&films, name, long_ago)
        };
        let all = [
            film("Stays/film.mkv"),
            film("Ignored/film.mkv"),
            film("Plex/film.mkv"),
            film("Skipped/film.mkv"),
            film("No video/film.avi"),
            film("Unclear/film.mkv"),
        ];
        // The last one is too long, so nobody reads it.
        for (file, rule) in [
            ("Ignored/.ignore", String::new()),
            (".plexignore", "Plex/*".into()),
            ("Unclear/.ignore", "#".repeat(1024 * 1024 + 1)),
        ] {
            std::fs::write(films.join(file), rule).unwrap();
        }
        let videos = ["mkv", "avi"].map(String::from);
        let filters = ScannerFileFilterPolicy::new(videos, ["avi".to_string()])
            .with_ignored_path_patterns(vec!["**/Skipped/**".into()]);

        let files = Arc::new(MemoryFiles::default());
        let listed = all.iter().map(|file| (file.clone(), true));
        files.files.lock().await.extend(listed);
        let grace = std::time::Duration::from_secs(15 * 60);
        MissingMediaSettler::new(files.clone(), grace)
            .with_file_filters(filters)
            .settle(Utc::now())
            .await
            .unwrap();

        let left = files.files.lock().await;
        let state = all.map(|file| {
            let mut left = left.iter().filter(|(one, _)| one.id == file.id);
            left.next().map(|(_, waits)| *waits)
        });
        let (back, gone, waits) = (None, Some(false), Some(true));
        assert_eq!(state, [back, gone, gone, gone, gone, waits]);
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
    async fn no_film_leaves_because_its_share_goes_away_in_the_meantime() {
        let temp = tempfile::tempdir().unwrap();
        let (share, now) = (temp.path().join("share"), Utc::now());
        let film = share.join("Film/film.mkv");
        std::fs::create_dir_all(film.parent().unwrap()).unwrap();
        std::fs::write(&film, b"film").unwrap();
        let back = missing(&share, "Film/film.mkv", now - Duration::hours(2));
        let next = missing(&share, "Next/film.mkv", now - Duration::hours(1));
        let files = Arc::new(MemoryFiles::default());
        let all = [&back, &next].map(|file| (file.clone(), true));
        files.files.lock().await.extend(all);
        let grace = std::time::Duration::from_secs(15 * 60);
        let settler = MissingMediaSettler::new(files, grace);

        let unmounts = |file: &MissingMediaFile| {
            if file.id == next.id {
                std::fs::remove_dir_all(film.parent().unwrap()).unwrap();
            }
            true
        };
        let settled = settler.settle_before(now, true, unmounts).await;
        let settled = settled.unwrap();
        let expected = MissingSettlement {
            tombstoned: 0,
            returned: 1,
            deferred: 1,
        };
        assert_eq!(settled, expected);
    }

    #[tokio::test]
    async fn a_share_that_does_not_answer_holds_up_no_other_film() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let long_ago = Utc::now() - Duration::hours(1);
        for folder in ["share/Film", "films/Film"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let roots = ["share", "films"].map(|name| home.join(name));
        let roots = roots.map(|root| root.to_string_lossy().into_owned());
        // The last one could be on that share too, if that is a link.
        let gone =
            ["share", "films", "elsewhere"].map(|name| MissingMediaFile {
                library_roots: roots.to_vec(),
                ..missing(&home.join(name), "Gone/film.mkv", long_ago)
            });
        let files = Arc::new(MemoryFiles::default());
        let all = gone.each_ref().map(|file| (file.clone(), true));
        files.files.lock().await.extend(all);
        let left = async || {
            let files = files.files.lock().await;
            gone.each_ref().map(|gone| {
                files
                    .iter()
                    .any(|(file, stays)| file.id == gone.id && !stays)
            })
        };
        let grace = std::time::Duration::from_secs(15 * 60);
        let mut settler = MissingMediaSettler::new(files.clone(), grace);

        settler.patience = std::time::Duration::ZERO;
        let (answer, wait) = oneshot::channel();
        assert!(settler.ask(&roots[0], wait).await.is_none());
        settler.patience = PATIENCE;
        settler.settle(Utc::now()).await.unwrap();
        assert_eq!(left().await, [false, true, false]);

        answer.send(()).unwrap();
        while settler.ask(&roots[0], async {}).await.is_none() {
            tokio::task::yield_now().await;
        }
        settler.settle(Utc::now()).await.unwrap();
        assert_eq!(left().await, [true, true, true]);
    }

    #[tokio::test]
    async fn only_a_folder_whose_share_is_there_can_be_gone() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        for folder in ["films/Heat (1995)", "share"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let name = |place: &str| home.join(place).to_str().unwrap().to_owned();
        let folders = [
            "films",
            "films/Heat (1995)",
            "films/Rocky (1976)",
            "share/Ronin (1998)",
            "elsewhere/Alien (1979)",
        ];
        let settler = MissingMediaSettler::new(
            Arc::new(MemoryFiles::default()),
            std::time::Duration::ZERO,
        );
        let roots = ["films", "share"].map(name);
        let library = LibraryId(Uuid::nil());
        let gone = settler
            .miss_gone_folders(library, &roots, folders.map(name))
            .await
            .unwrap();
        assert_eq!(gone, [name("films/Rocky (1976)")]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_outside_while_a_folder_cannot_be_found() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let names = ["films", "link", "share"].map(|name| home.join(name));
        let [films, link, share] = &names;
        std::fs::create_dir_all(films.join("Heat (1995)")).unwrap();
        std::os::unix::fs::symlink(share, link).unwrap();
        let [films, link, share] = names
            .each_ref()
            .map(|one| one.to_string_lossy().into_owned());
        let roots = [films.clone(), link.clone()];
        let library = LibraryId(Uuid::nil());
        let files = Arc::new(MemoryFiles::default());
        let grace = std::time::Duration::from_secs(15 * 60);
        let mut settler = MissingMediaSettler::new(files.clone(), grace);

        // A film on the share has the name that it has there, and nobody
        // knows that yet.
        settler.miss_outside(library, &roots).await.unwrap();
        settler.miss_outside(library, &[]).await.unwrap();
        // The folder of a share that is off is empty. Its films may be there.
        std::fs::create_dir(&share).unwrap();
        settler.miss_outside(library, &roots).await.unwrap();
        std::fs::create_dir(Path::new(&share).join("Ronin (1998)")).unwrap();
        settler.patience = std::time::Duration::ZERO;
        let (answer, wait) = oneshot::channel();
        assert!(settler.ask(&link, wait).await.is_none());
        settler.patience = PATIENCE;
        settler.miss_outside(library, &roots).await.unwrap();
        assert!(files.places.lock().await.is_empty());

        answer.send(()).unwrap();
        while settler.ask(&link, async {}).await.is_none() {
            tokio::task::yield_now().await;
        }
        settler.miss_outside(library, &roots).await.unwrap();
        let known = files.places.lock().await.clone();
        assert!([films, link, share].iter().all(|one| known.contains(one)));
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
