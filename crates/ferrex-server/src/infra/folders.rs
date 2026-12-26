//! What the folders of libraries and the disks under them say.
//!
//! A share that is gone can block whoever asks it for minutes. So nobody
//! waits long for a folder, none is asked twice at a time, and the console
//! reads what each of them said last.

use ferrex_console::libraries::{Disk, Place};
use ferrex_core::{
    database::repositories::library_facts::{self, FolderSize},
    domain::{
        content_access::AuthorizedCorpus, scan::actors::folder::is_hidden,
    },
    error::Result,
    types::{Library, LibraryId},
};
use futures::future::join_all;
use rustix::fs::{Access, access};
use sqlx::PgPool;
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    sync::watch,
    time::{timeout, timeout_at},
};

pub use ferrexctl::folders::SILENT;

/// A folder that takes longer does not answer.
pub const PATIENCE: Duration = Duration::from_secs(10);
/// What a folder said counts for so long. The server asks them all twice a
/// minute.
const FRESH: Duration = Duration::from_secs(90);
/// Adding up every file takes a moment in a large library.
const SIZES_FRESH: Duration = Duration::from_secs(15);
/// More folders than that are no use to choose from.
const NAMES: usize = 500;

/// What a folder says that has nothing in it.
pub const EMPTY: &str = "is empty";
/// What is said of a folder that is not there.
pub const MISSING: &str = "is missing";

/// Why a folder cannot be used, as in `is missing`.
pub type Wrong = &'static str;

/// What the folders of libraries said the last time.
#[derive(Debug, Clone, Default)]
pub struct Folders(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// Folders that were asked and have not answered yet.
    asked: Mutex<HashMap<PathBuf, Asked>>,
    said: Mutex<HashMap<PathBuf, (Said, Instant)>>,
    sizes: tokio::sync::Mutex<Option<(Instant, Arc<[FolderSize]>)>>,
}

/// A folder that was asked.
#[derive(Debug, Clone)]
struct Asked {
    since: tokio::time::Instant,
    answer: watch::Receiver<Option<Said>>,
}

/// What a folder said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// Why it cannot be used, as in `is missing`.
    pub wrong: Option<Wrong>,
    /// The disk it is on, with the number that the computer gives it.
    pub disk: Option<(u64, Disk)>,
    /// Why the server cannot keep anything in it. Libraries need no such
    /// right.
    pub shut: Option<Wrong>,
}

impl Folders {
    /// Asks the folder of a library how it is.
    pub async fn ask(&self, path: &Path) -> Said {
        let mut said = self.answer(path).await;
        if said.wrong.is_some() {
            // Of a share that is gone, only the empty place for it is left.
            said.disk = None;
        }
        let now = Instant::now();
        lock(&self.0.said).insert(path.to_owned(), (said.clone(), now));
        said
    }

    /// The disk of a folder that the server writes to, or why it cannot do
    /// so. The folder may well be empty. One that is only missing is made when
    /// there is something to put into it.
    pub async fn disk(
        &self,
        path: &Path,
    ) -> std::result::Result<(u64, Disk), Wrong> {
        let said = self.answer(path).await;
        match (said.wrong, said.shut) {
            (None | Some(EMPTY | MISSING), Some(why)) => Err(why),
            (None | Some(EMPTY), None) => said.disk.ok_or(SILENT),
            (Some(why), _) => Err(why),
        }
    }

    async fn answer(&self, path: &Path) -> Said {
        let mut asked = self.ask_once(path);
        let answer = asked.answer.wait_for(Option::is_some);
        let said = match timeout_at(asked.since + PATIENCE, answer).await {
            Ok(Ok(said)) => said.clone(),
            Ok(Err(_)) | Err(_) => None,
        };
        said.unwrap_or(Said {
            wrong: Some(SILENT),
            ..Said::default()
        })
    }

    /// Whoever asks a folder that was asked already gets the same answer.
    fn ask_once(&self, path: &Path) -> Asked {
        let mut all = lock(&self.0.asked);
        if let Some(asked) = all.get(path) {
            return asked.clone();
        }
        let (say, answer) = watch::channel(None);
        let asked = Asked {
            since: tokio::time::Instant::now(),
            answer,
        };
        all.insert(path.to_owned(), asked.clone());
        let (folders, place) = (self.clone(), path.to_owned());
        tokio::task::spawn_blocking(move || {
            let said = look(&place);
            lock(&folders.0.asked).remove(&place);
            say.send_replace(Some(said));
        });
        asked
    }

    /// What a folder said a moment ago, or says now.
    pub async fn recent(&self, path: &Path) -> Said {
        let known = lock(&self.0.said).get(path).cloned();
        match known {
            Some((said, at)) if at.elapsed() < FRESH => said,
            _ => self.ask(path).await,
        }
    }

    /// How large the files from each folder are.
    pub async fn sizes(&self, pool: &PgPool) -> Result<Arc<[FolderSize]>> {
        // Whoever comes meanwhile waits for the same answer.
        let mut sizes = self.0.sizes.lock().await;
        if let Some((at, known)) = &*sizes
            && at.elapsed() < SIZES_FRESH
        {
            return Ok(Arc::clone(known));
        }
        let known: Arc<[_]> = library_facts::sizes(pool).await?.into();
        *sizes = Some((Instant::now(), Arc::clone(&known)));
        Ok(known)
    }
}

fn look(path: &Path) -> Said {
    let read = fs::read_dir(path).and_then(|mut all| all.next().transpose());
    let wrong = match read {
        Ok(Some(_)) => None,
        // An empty folder is what a share that is not mounted looks like.
        Ok(None) => Some(EMPTY),
        Err(error) => Some(why(&error)),
    };
    Said {
        wrong,
        disk: disk(path).ok(),
        shut: shut(path),
    }
}

/// Only asks for the right to write. A disk may sleep on.
fn shut(path: &Path) -> Option<Wrong> {
    let there = path.ancestors().find(|one| one.exists())?;
    access(there, Access::WRITE_OK | Access::EXEC_OK).err()?;
    Some(if there == path {
        "cannot be written to"
    } else {
        "is missing and cannot be made"
    })
}

fn why(error: &io::Error) -> Wrong {
    match error.kind() {
        io::ErrorKind::NotFound => MISSING,
        io::ErrorKind::PermissionDenied => "may not be read",
        io::ErrorKind::NotADirectory => "is not a folder",
        _ => SILENT,
    }
}

fn disk(path: &Path) -> io::Result<(u64, Disk)> {
    let path = fs::canonicalize(path)?;
    let about = rustix::fs::statvfs(&path)?;
    // Only Linux says where disks are mounted.
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let place = mount_of(&path, &mounts);
    let disk = Disk {
        place: place.as_ref().unwrap_or(&path).display().to_string(),
        size: about.f_blocks.saturating_mul(about.f_frsize),
        free: about.f_bavail.saturating_mul(about.f_frsize),
    };
    Ok((fs::metadata(&path)?.dev(), disk))
}

/// Where the disk of a folder is mounted: the longest of all mount points
/// that the folder is in.
fn mount_of(path: &Path, mounts: &str) -> Option<PathBuf> {
    let points = mounts.lines().filter_map(|line| line.split(' ').nth(4));
    // The kernel writes the characters that separate the fields as octal
    // numbers.
    let points = points.map(|point| {
        let plain = point.replace("\\040", " ").replace("\\011", "\t");
        PathBuf::from(plain.replace("\\012", "\n").replace("\\134", "\\"))
    });
    points
        .filter(|point| path.starts_with(point))
        .max_by_key(|point| point.as_os_str().len())
}

/// Where libraries have their files, to keep back what belongs to one that a
/// reader may not see. Nothing is in here if they may see all of them.
#[derive(Debug, Clone, Default)]
pub struct LibraryFolders(Vec<(PathBuf, bool)>);

impl LibraryFolders {
    pub async fn load(
        pool: &PgPool,
        reader: &AuthorizedCorpus,
    ) -> Result<Self> {
        let libraries = sqlx::query!("SELECT id, paths FROM libraries")
            .fetch_all(pool)
            .await?;
        let sees = |id| reader.permits_library(LibraryId(id));
        if libraries.iter().all(|library| sees(library.id)) {
            return Ok(Self::default());
        }
        let mut folders = Vec::new();
        for library in libraries {
            for path in library.paths {
                let path = really(Path::new(&path)).await;
                folders.push((path, sees(library.id)));
            }
        }
        Ok(Self(folders))
    }

    /// Whether the reader may see all of them.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a place belongs to a library that the reader may not see. A
    /// link does not hide where it leads.
    pub async fn hide(&self, path: &Path) -> bool {
        !self.is_empty() && self.hide_real(&really(path).await)
    }

    /// The same for a folder that another program uses. It can also hold
    /// libraries, and belongs to them then.
    pub async fn hide_use(&self, path: &Path) -> bool {
        if self.is_empty() || path.as_os_str().is_empty() {
            return false;
        }
        let path = really(path).await;
        self.hide_real(&path) || self.knows_only_hidden(&path)
    }

    /// The innermost library around `path` decides. A folder on the way to
    /// one that may be seen stays, so that it can be reached.
    fn hide_real(&self, path: &Path) -> bool {
        let around = self.0.iter().filter(|(root, _)| path.starts_with(root));
        let innermost =
            around.max_by_key(|(root, _)| root.components().count());
        innermost.is_some_and(|(_, seen)| !seen)
            && !self
                .0
                .iter()
                .any(|(root, seen)| *seen && root.starts_with(path))
    }

    /// Whether libraries lie around a folder or in it, and the reader may see
    /// none of them.
    fn knows_only_hidden(&self, path: &Path) -> bool {
        let mut near = self
            .0
            .iter()
            .filter(|(root, _)| {
                path.starts_with(root) || root.starts_with(path)
            })
            .peekable();
        near.peek().is_some() && near.all(|(_, seen)| !seen)
    }
}

/// One of `mine` that another library has as well, or that lies around or in one
/// of its folders, and the name of that one there. A link does not hide where
/// it leads.
pub async fn shared<'a>(
    others: impl Iterator<Item = &'a Library>,
    mine: &'a [PathBuf],
) -> Option<(&'a Library, &'a Path, &'a Path)> {
    if mine.is_empty() {
        return None;
    }
    let all: Vec<_> = others
        .flat_map(|other| other.paths.iter().map(move |path| (other, path)))
        .collect();
    let real = join_all(all.iter().map(|(_, path)| really(path))).await;
    all.iter().zip(&real).find_map(|(&(other, theirs), real)| {
        let one = mine.iter().find(|one| {
            [theirs, real].iter().any(|theirs| {
                one.starts_with(theirs) || theirs.starts_with(one)
            })
        })?;
        Some((other, theirs.as_path(), one.as_path()))
    })
}

/// Where a path leads, or the path itself if nobody can tell.
async fn really(path: &Path) -> PathBuf {
    let real = timeout(PATIENCE, tokio::fs::canonicalize(path)).await;
    match real {
        Ok(Ok(real)) => real,
        Ok(Err(_)) | Err(_) => path.to_owned(),
    }
}

/// How many bytes are left on the disk of a folder.
pub fn free(path: &Path) -> Option<u64> {
    disk(path).ok().map(|(_, disk)| disk.free)
}

/// Why nobody can look into a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// It lies outside of what may be looked at.
    Outside,
    /// What it said, as in `is missing`.
    Said(Wrong),
}

/// The folders in a folder. Nothing outside of `root` can be looked at.
pub async fn inside(
    root: PathBuf,
    path: PathBuf,
) -> std::result::Result<Place, Closed> {
    let climbs = path.components().any(|one| one == Component::ParentDir);
    if climbs || !path.is_absolute() || !path.starts_with(&root) {
        return Err(Closed::Outside);
    }
    let read = tokio::task::spawn_blocking(move || list(&root, &path));
    match timeout(PATIENCE, read).await {
        Ok(Ok(Ok(place))) => Ok(place),
        Ok(Ok(Err(error))) => Err(Closed::Said(why(&error))),
        Ok(Err(_)) | Err(_) => Err(Closed::Said(SILENT)),
    }
}

fn list(root: &Path, path: &Path) -> io::Result<Place> {
    let (mut folders, mut files) = (Vec::new(), 0);
    for entry in fs::read_dir(path)?.flatten() {
        // A name that is not text could not be sent back.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_hidden(&name) {
            continue;
        }
        let kind = entry.file_type().and_then(|kind| {
            // A link counts as what it leads to.
            if kind.is_symlink() {
                fs::metadata(entry.path()).map(|to| to.file_type())
            } else {
                Ok(kind)
            }
        });
        match kind {
            Ok(kind) if kind.is_dir() => folders.push(name),
            Ok(kind) if kind.is_file() => files += 1,
            _ => {}
        }
    }
    folders.sort_by_cached_key(|name| name.to_lowercase());
    let more = folders.len().saturating_sub(NAMES) as u64;
    folders.truncate(NAMES);
    let above = path.parent().filter(|above| above.starts_with(root));
    Ok(Place {
        path: path.display().to_string(),
        above: above.map(|above| above.display().to_string()),
        folders,
        more,
        files,
    })
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw
30 22 0:26 / /mnt/media rw - zfs tank/media rw
31 22 0:27 / /mnt/media/old\\040films rw - nfs4 nas:/films rw
32 22 0:28 / /mnt/me rw - tmpfs tmpfs rw
";

    #[test]
    fn a_folder_is_on_the_disk_that_is_mounted_closest() {
        let mount = |path: &str| mount_of(Path::new(path), MOUNTS).unwrap();
        assert_eq!(mount("/mnt/media/films"), Path::new("/mnt/media"));
        assert_eq!(mount("/home/anna"), Path::new("/"));
        let share = Path::new("/mnt/media/old films");
        assert_eq!(mount("/mnt/media/old films/a"), share);
    }

    #[test]
    fn only_what_belongs_to_a_hidden_library_is_kept_back() {
        let folders = LibraryFolders(vec![
            ("/media/films".into(), true),
            ("/media/family".into(), false),
            ("/media/all".into(), false),
            ("/media/all/series".into(), true),
        ]);
        for (path, hidden) in [
            ("/media", false),
            ("/media/new", false),
            ("/media/films/a", false),
            ("/media/family", true),
            ("/media/family/videos/a.mkv", true),
            ("/media/familiar", false),
            ("/media/all", false),
            ("/media/all/series/one", false),
            ("/media/all/other", true),
        ] {
            assert_eq!(folders.hide_real(Path::new(path)), hidden, "{path}");
        }

        let folders = LibraryFolders(vec![
            ("/media/films".into(), true),
            ("/private/family".into(), false),
        ]);
        for (path, hidden) in [
            ("/media", false),
            ("/media/films/a", false),
            ("/private", true),
            ("/private/family/videos", true),
            ("/private/other", false),
        ] {
            let only = folders.knows_only_hidden(Path::new(path));
            assert_eq!(only, hidden, "{path}");
        }
    }

    #[tokio::test]
    async fn only_folders_to_choose_from_are_shown() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().to_path_buf();
        for name in ["Series", "films", ".hidden", "@eaDir", "films/a"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        fs::write(root.join("notes.txt"), "").unwrap();
        std::os::unix::fs::symlink("films", root.join("link")).unwrap();
        let all = inside(root.clone(), root.clone()).await.unwrap();
        assert_eq!(all.folders, ["films", "link", "Series"]);
        assert_eq!((all.files, all.more, all.above), (1, 0, None));
        let films = inside(root.clone(), root.join("films")).await.unwrap();
        assert_eq!(films.above.as_deref(), root.to_str());

        for outside in [root.join("films/../.."), "/".into(), "films".into()] {
            let refused = inside(root.clone(), outside).await;
            assert_eq!(refused, Err(Closed::Outside));
        }
        let gone = inside(root.clone(), root.join("gone")).await;
        assert_eq!(gone, Err(Closed::Said("is missing")));
    }

    #[tokio::test]
    async fn a_folder_says_what_is_wrong_with_it() {
        let home = tempfile::tempdir().unwrap();
        let folders = Folders::default();
        let wrong =
            async |name: &str| folders.ask(&home.path().join(name)).await.wrong;
        assert_eq!(wrong("").await, Some("is empty"));
        assert_eq!(wrong("films").await, Some("is missing"));
        fs::write(home.path().join("a.mkv"), "a film").unwrap();
        assert_eq!(wrong("a.mkv").await, Some("is not a folder"));
        let said = folders.ask(home.path()).await;
        assert_eq!(said.wrong, None);
        let (_, disk) = said.disk.unwrap();
        assert!(disk.size > disk.free, "{disk:?}");
        fs::remove_file(home.path().join("a.mkv")).unwrap();
        let recent = folders.recent(home.path()).await;
        assert_eq!(recent.wrong, None, "it was asked a moment ago");
        let said = folders.ask(home.path()).await;
        assert_eq!((said.wrong, said.disk), (Some(EMPTY), None));

        // The server may well use an empty folder.
        let own = folders.disk(home.path()).await;
        assert!(own.unwrap().1.free > 0);
        let gone = folders.disk(&home.path().join("films")).await;
        assert_eq!(gone.unwrap_err(), MISSING);
    }

    #[tokio::test]
    async fn a_folder_that_only_lets_the_server_read_is_no_place_for_it() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let allow = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(home.path(), mode).unwrap();
        };
        allow(0o500);
        // Nothing is closed to root.
        if access(home.path(), Access::WRITE_OK).is_err() {
            let folders = Folders::default();
            let read = folders.ask(home.path()).await;
            assert_eq!(read.wrong, Some(EMPTY), "a library may be in there");
            let kept = folders.disk(home.path()).await;
            assert_eq!(kept.unwrap_err(), "cannot be written to");
            let kept = folders.disk(&home.path().join("a/b")).await;
            assert_eq!(kept.unwrap_err(), "is missing and cannot be made");
        }
        allow(0o700);
    }

    #[tokio::test]
    async fn a_folder_that_thinks_is_not_asked_again() {
        let place = Path::new("/nowhere/films");
        let folders = Folders::default();
        let (say, answer) = watch::channel(None);
        let ask = |since| {
            let answer = answer.clone();
            let asked = Asked { since, answer };
            lock(&folders.0.asked).insert(place.to_owned(), asked);
        };
        let now = tokio::time::Instant::now();
        ask(now);
        let (one, other, _) =
            tokio::join!(folders.ask(place), folders.recent(place), async {
                say.send_replace(Some(Said::default()))
            },);
        assert_eq!((one.wrong, other.wrong), (None, None));

        let started = Instant::now();
        say.send_replace(None);
        ask(now - PATIENCE);
        assert_eq!(folders.ask(place).await.wrong, Some(SILENT));
        assert_eq!(folders.disk(place).await.unwrap_err(), SILENT);
        assert!(started.elapsed() < PATIENCE, "nobody waits longer for it");
    }
}
