//! Links to other folders. Scans follow none of them, and only say where some
//! are that somebody misses.

use std::{
    fs,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::{
    task::{JoinHandle, spawn_blocking},
    time::timeout,
};

use super::{ScannerFileFilterPolicy, ignore_rules::IgnoreRules};
use crate::{
    domain::scan::{
        fs_watch::decode_mountinfo_path,
        orchestration::scan_cursor::normalize_path_lexically,
    },
    types::LibraryType,
};

/// A link that takes longer does not answer. It can lead to a share that is
/// off, and whoever asks for that waits until it is back.
const PATIENCE: Duration = Duration::from_secs(3);

static QUESTIONS: Questions = Questions(Mutex::new(Vec::new()));

/// The links directly in a folder of a library.
#[derive(Debug)]
pub(in crate::domain::scan) struct LibraryLinks<'a> {
    root: &'a Path,
    /// Nothing if nobody has to look for one any more.
    rules: Option<IgnoreRules>,
}

impl<'a> LibraryLinks<'a> {
    pub async fn new(
        kind: LibraryType,
        root: &'a Path,
        file_filters: &ScannerFileFilterPolicy,
    ) -> Self {
        let patterns = &file_filters.ignored_path_patterns;
        let rules = match kind {
            // The folder of a film library has a scan of its own.
            LibraryType::Movies => None,
            LibraryType::Series => {
                let rules = IgnoreRules::load(root, root, patterns).await;
                // If nobody can read them, the scans of folders in it say so.
                Some(rules.unwrap_or_default())
            }
        };
        Self { root, rules }
    }

    /// Whether this is the first link to a folder that is missed.
    pub async fn finds(&mut self, link: &Path) -> bool {
        let Some(rules) = &self.rules else {
            return false;
        };
        let is_missed =
            !rules.names(self.root, link, true) && leads_to_folder(link).await;
        if is_missed {
            self.rules = None;
        }
        is_missed
    }
}

/// Whether a link leads to a folder. If nobody can tell, its name decides: a
/// container often lacks the disk with that folder.
pub(in crate::domain::scan) async fn leads_to_folder(link: &Path) -> bool {
    match QUESTIONS.ask(link, look, PATIENCE).await {
        Target::Folder => true,
        Target::File => false,
        Target::Gone | Target::Silent => {
            let name = link.file_name().unwrap_or_default().to_string_lossy();
            without_ending(&name) == name
        }
    }
}

/// What a link leads to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    Folder,
    File,
    /// It is not there, or nobody may look at it.
    Gone,
    /// It did not answer in time.
    Silent,
}

fn look(link: &Path) -> Target {
    match fs::metadata(link) {
        Ok(target) if target.is_dir() => Target::Folder,
        Ok(_) => Target::File,
        Err(_) => Target::Gone,
    }
}

/// The number that a disk has for as long as it is mounted.
type Disk = Option<u32>;

/// Questions that no disk has answered yet. Each of them holds a thread for as
/// long as its disk is silent, be it for days. So nobody asks the same disk
/// again before that, and the names of links to it decide. Links to all other
/// disks are asked as ever.
///
/// Nothing limits this time, because nobody could say more about a disk that
/// is silent. It ends when the disk answers, or when somebody mounts it again,
/// because then it has another number.
#[derive(Debug, Default)]
struct Questions(Mutex<Vec<(Disk, JoinHandle<Target>)>>);

impl Questions {
    async fn ask(
        &self,
        link: &Path,
        look: impl FnOnce(&Path) -> Target + Send + 'static,
        patience: Duration,
    ) -> Target {
        let (path, silent) = (link.to_owned(), self.silent());
        let mut question = spawn_blocking(move || {
            if !silent.is_empty() && silent.contains(&disk_of(&path)) {
                return Target::Silent;
            }
            look(&path)
        });
        if let Ok(answer) = timeout(patience, &mut question).await {
            return answer.unwrap_or(Target::Gone);
        }
        tracing::warn!(
            target: "scan::jobs",
            link = %link.display(),
            "a link does not answer, so its name decides"
        );
        let path = link.to_owned();
        let disk = spawn_blocking(move || disk_of(&path)).await;
        self.open().push((disk.unwrap_or_default(), question));
        Target::Silent
    }

    fn silent(&self) -> Vec<Disk> {
        let mut open = self.open();
        open.retain(|(_, question)| !question.is_finished());
        open.iter().map(|(disk, _)| *disk).collect()
    }

    fn open(&self) -> MutexGuard<'_, Vec<(Disk, JoinHandle<Target>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The disk that a link leads to. The list of what is mounted says that, so
/// nobody has to ask the disk. Only Linux has this list. Elsewhere all disks
/// count as one.
fn disk_of(link: &Path) -> Disk {
    let target = link.parent()?.join(fs::read_link(link).ok()?);
    let mounted = fs::read_to_string("/proc/self/mountinfo").ok()?;
    mount_of(&normalize_path_lexically(&target), &mounted)
}

fn mount_of(path: &Path, mounted: &str) -> Disk {
    let mounts = mounted.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let number = parts.next()?.parse().ok()?;
        let folder = decode_mountinfo_path(parts.nth(3)?);
        let depth = folder.components().count();
        path.starts_with(folder).then_some((depth, number))
    });
    // The last one that is mounted at a place hides the others.
    let nearest = mounts.max_by_key(|(depth, _)| *depth);
    nearest.map(|(_, number)| number)
}

/// A name without the ending of a file. Folders can have a dot in theirs, and
/// a number such as the year is no ending.
pub fn without_ending(name: &str) -> &str {
    let parts = name.rsplit_once('.').filter(|(stem, ending)| {
        !stem.is_empty()
            && (2..=4).contains(&ending.len())
            && ending.bytes().all(|one| one.is_ascii_alphanumeric())
            && ending.bytes().any(|one| one.is_ascii_alphabetic())
    });
    parts.map_or(name, |(stem, _)| stem)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::error::Result;
    use std::{os::unix::fs::symlink, sync::mpsc};
    use tokio::time::sleep;

    #[test]
    fn a_path_is_on_what_was_mounted_last_and_nearest() {
        let mounted = [
            r"20 1 0:1 / / rw - ext4 /dev/sda1 rw",
            r"21 20 0:2 / /mnt/Old\040Films rw - autofs systemd-1 rw",
            r"22 21 0:3 / /mnt/Old\040Films rw - nfs4 nas:/films rw",
            r"23 22 0:4 / /mnt/Old\040Films/Box rw - ext4 /dev/sdb1 rw",
        ]
        .join("\n");
        for (path, expected) in [
            ("/mnt/Dune (1984)", 20),
            ("/mnt/Old Films 2/Dune (1984)", 20),
            ("/mnt/Old Films/Dune (1984)", 22),
            ("/mnt/Old Films/Box/Dune (1984)", 23),
        ] {
            let mount = mount_of(Path::new(path), &mounted);
            assert_eq!(mount, Some(expected), "{path}");
        }
    }

    #[tokio::test]
    async fn a_silent_disk_is_left_alone_and_others_are_asked() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let link = |name: &str, target: &Path| -> Result<_> {
            let link = temp.path().join(name);
            symlink(target, &link)?;
            Ok(link)
        };
        let silent = link("Dune (2021)", Path::new("/proc/self"))?;
        let beside = link("Rocky (1976)", Path::new("/proc/version"))?;
        let elsewhere = link("Heat (1995)", temp.path())?;

        let questions = Questions::default();
        let (share_is_back, wait) = mpsc::channel();
        let hangs = move |_: &Path| {
            let _ = wait.recv();
            Target::Folder
        };
        let soon = Duration::from_millis(20);
        assert_eq!(questions.ask(&silent, hangs, soon).await, Target::Silent);
        // Until then nobody asks the same disk about anything.
        let another = questions.ask(&beside, |_| unreachable!(), PATIENCE);
        assert_eq!(another.await, Target::Silent);
        let another = questions.ask(&elsewhere, look, PATIENCE);
        assert_eq!(another.await, Target::Folder);

        share_is_back.send(()).unwrap();
        let answer = async {
            loop {
                match questions.ask(&beside, look, PATIENCE).await {
                    Target::Silent => sleep(soon).await,
                    answer => break answer,
                }
            }
        };
        let answer = timeout(Duration::from_secs(30), answer).await;
        assert_eq!(answer.unwrap(), Target::File);
        Ok(())
    }
}
