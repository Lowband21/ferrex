//! Process-lifetime ownership of an existing desktop profile.
use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    path::Path,
};

/// Holds the kernel advisory lock until ordinary exit or process death.
/// Never unlink the lock file: replacement would create a second lock inode.
#[derive(Debug)]
pub struct ProfileInstance {
    _file: File,
}
impl ProfileInstance {
    pub fn acquire(directory: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("player-instance.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Ferrex is already running for this profile.",
            )),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}
