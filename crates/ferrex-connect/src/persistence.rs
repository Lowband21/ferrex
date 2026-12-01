//! Small crash-safe stores for publisher sequences and directory high-water marks.
//! Never reset a corrupt counter: restoring identity requires its state backup.
use anyhow::{Context, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// One process owns a private state directory until this handle drops.
#[derive(Debug)]
pub struct StateDirectory {
    path: PathBuf,
    _lock: File,
}
impl StateDirectory {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        ensure!(path.is_absolute(), "state directory must be absolute");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(path)?;
        let metadata = fs::symlink_metadata(path)?;
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "invalid state directory"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "state directory must have mode 700"
            );
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(path.join(".lock"))?;
        lock.try_lock()
            .context("state directory already has a writer")?;
        Ok(Self {
            path: path.to_owned(),
            _lock: lock,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn read<T: DeserializeOwned>(
        &self,
        name: &str,
        limit: usize,
    ) -> anyhow::Result<Option<T>> {
        read_json(&self.path.join(name), limit)
    }
    pub fn write<T: Serialize>(
        &self,
        name: &str,
        value: &T,
    ) -> anyhow::Result<()> {
        atomic_json(&self.path.join(name), value)
    }
}

pub fn read_json<T: DeserializeOwned>(
    path: &Path,
    limit: usize,
) -> anyhow::Result<Option<T>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && metadata.len() <= limit as u64,
        "invalid state file"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "state file too large");
    Ok(Some(
        serde_json::from_slice(&bytes)
            .context("corrupt persistent state; restore its backup")?,
    ))
}

pub fn atomic_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let parent = path.parent().context("state file has no parent")?;
    let temp = parent.join(format!(".write-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&serde_json::to_vec(value)?)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok::<_, anyhow::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
