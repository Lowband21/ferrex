//! Whether Ferrex can work in a folder.
//!
//! People choose folders on disks that can be missing, read-only or somebody
//! else's, and on shares that never answer once their server is gone.

use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};
use uuid::Uuid;

/// A disk that sleeps needs up to half a minute.
const PATIENCE: Duration = Duration::from_secs(30);

/// Does something with a folder, but does not wait forever for an answer.
pub fn patiently<T: Send + 'static>(
    ask: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    within(PATIENCE, ask)
}

fn within<T: Send + 'static>(
    patience: Duration,
    ask: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (say, answer) = mpsc::channel();
    thread::spawn(move || say.send(ask()));
    answer.recv_timeout(patience).ok()
}

/// What is wrong with a folder, if Ferrex cannot keep anything in it. One that
/// is missing is made.
pub fn trouble(folder: &Path) -> Option<String> {
    trouble_with(folder, vec![folder.to_owned()])
}

/// The same for a folder in which Ferrex only uses these others. It may well
/// belong to somebody else then.
pub fn trouble_with(folder: &Path, others: Vec<PathBuf>) -> Option<String> {
    let place = folder.to_owned();
    let tried = patiently(move || {
        let said = |folder: &Path, error| {
            format!("{} cannot be written to: {error}", folder.display())
        };
        fs::create_dir_all(&place).map_err(|error| said(&place, error))?;
        others.iter().try_for_each(|one| {
            let made = fs::create_dir_all(one).and_then(|()| put_into(one));
            made.map_err(|error| said(one, error))
        })
    });
    match tried {
        Some(tried) => tried.err(),
        None => Some(format!("{} does not answer", folder.display())),
    }
}

/// Puts something into a folder for a moment. Rights alone do not tell
/// whether that works on every share.
fn put_into(folder: &Path) -> io::Result<()> {
    let new = folder.join(format!(".ferrex-{}", Uuid::new_v4().simple()));
    match fs::create_dir(&new) {
        Ok(()) => fs::remove_dir(new),
        Err(error) => match error.kind() {
            // What is in there can still be used, and the console says when
            // a disk is full.
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Ok(()),
            _ => Err(error),
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Lets nobody write into a folder. Returns whether that works here, since
    /// nothing is closed to root.
    #[cfg(unix)]
    pub(crate) fn close(folder: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let closed = fs::Permissions::from_mode(0o500);
        fs::set_permissions(folder, closed).unwrap();
        put_into(folder).is_err()
    }

    #[cfg(unix)]
    pub(crate) fn open(folder: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let open = fs::Permissions::from_mode(0o700);
        fs::set_permissions(folder, open).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_does_not_work_says_why() {
        let disk = tempfile::tempdir().unwrap();
        let chosen = disk.path().join("ferrex/backups");
        assert_eq!(trouble(&chosen), None);
        assert_eq!(fs::read_dir(&chosen).unwrap().count(), 0);

        let new = chosen.join("new");
        if close(&chosen) {
            for folder in [&chosen, &new] {
                let why = format!("{} cannot be written to", folder.display());
                let said = trouble(folder).unwrap();
                assert!(said.starts_with(&why), "{said}");
            }
            // It is somebody else's, but one in it is ours.
            open(&chosen);
            fs::create_dir(&new).unwrap();
            close(&chosen);
            assert_eq!(trouble_with(&chosen, vec![new.clone()]), None);
        }
        open(&chosen);
        let file = chosen.join("a file");
        fs::write(&file, "").unwrap();
        assert!(trouble(&file).is_some());
    }

    #[test]
    fn nobody_waits_forever_for_a_share() {
        let (hold, held) = mpsc::channel::<()>();
        let silent = within(Duration::from_millis(20), move || held.recv());
        assert!(silent.is_none());
        drop(hold);
        assert_eq!(within(Duration::from_secs(20), || 7), Some(7));
    }
}
