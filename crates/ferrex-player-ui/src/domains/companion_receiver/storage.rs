//! Copy a readable legacy store once, under its writer lock. Neither operation
//! identities nor journal bytes are transformed, interpreted as success, or replayed.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) async fn prepare(root: PathBuf) -> Result<PathBuf, io::Error> {
    tokio::task::spawn_blocking(move || {
        let Some(data) = dirs::data_local_dir() else {
            return Ok(root);
        };
        if root != data.join("ferrex-player/companion-receiver/v1")
            || root.exists()
        {
            return Ok(root);
        }
        migrate(&root, &data.join("ferrex/companion-receiver/v1"))?;
        Ok(root)
    })
    .await
    .map_err(io::Error::other)?
}
fn migrate(root: &Path, legacy: &Path) -> io::Result<()> {
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("journal root has no parent"))?;
    fs::create_dir_all(parent)?;
    let migration_lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join("migration.lock"))?;
    migration_lock.try_lock().map_err(io::Error::other)?;
    if root.exists() {
        return Ok(());
    }
    match fs::symlink_metadata(legacy.join("index.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => return Err(io::Error::other("legacy index invalid")),
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .open(legacy.join("writer.lock"))?;
    lock.try_lock().map_err(io::Error::other)?;
    let keys = super::journal::read_scope_index(&legacy.join("index.json"))?;
    let staging = parent.join(format!(".migration-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&staging)?;
    let copied = (|| {
        for key in keys {
            if !fs::symlink_metadata(legacy.join(&key))?
                .file_type()
                .is_dir()
            {
                return Err(io::Error::other(
                    "legacy scope is not a directory",
                ));
            }
            let source = legacy.join(&key).join("state.json");
            let metadata = fs::symlink_metadata(&source)?;
            if !metadata.file_type().is_file()
                || metadata.len() > 64 * 1024 * 1024
            {
                return Err(io::Error::other("legacy journal file invalid"));
            }
            fs::create_dir(staging.join(&key))?;
            let target = staging.join(key).join("state.json");
            fs::copy(source, &target)?;
            fs::File::open(&target)?.sync_all()?;
            fs::File::open(target.parent().unwrap())?.sync_all()?;
        }
        fs::copy(legacy.join("index.json"), staging.join("index.json"))?;
        fs::File::open(staging.join("index.json"))?.sync_all()?;
        fs::File::open(&staging)?.sync_all()?;
        // A different writer winning migration must be inspected, never overwritten.
        if root.exists() {
            return Err(io::Error::other(
                "journal migration destination exists",
            ));
        }
        fs::rename(&staging, &root)?;
        fs::File::open(parent)?.sync_all()
    })();
    if copied.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_keeps_original_bytes_and_never_overwrites_new_history() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy");
        let root = temp.path().join("new/v1");
        let key = "a".repeat(64);
        fs::create_dir_all(legacy.join(&key)).unwrap();
        fs::write(legacy.join("writer.lock"), []).unwrap();
        let index = format!("[\"{key}\"]");
        let bytes = b"{\"operation_id\":\"original\",\"outcome\":\"unknown\"}";
        fs::write(legacy.join("index.json"), &index).unwrap();
        fs::write(legacy.join(&key).join("state.json"), bytes).unwrap();
        migrate(&root, &legacy).unwrap();
        assert_eq!(
            fs::read(root.join(&key).join("state.json")).unwrap(),
            bytes
        );
        assert_eq!(
            fs::read(legacy.join(&key).join("state.json")).unwrap(),
            bytes
        );
        fs::write(root.join(&key).join("state.json"), b"new history").unwrap();
        migrate(&root, &legacy).unwrap();
        assert_eq!(
            fs::read(root.join(&key).join("state.json")).unwrap(),
            b"new history"
        );
    }
    #[test]
    fn migration_preserves_more_than_eight_incarnations_without_rewriting_history()
     {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy");
        let root = temp.path().join("new/v1");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("writer.lock"), []).unwrap();
        let keys: Vec<_> = (0..32).map(|n| format!("{n:064x}")).collect();
        let index = serde_json::to_vec_pretty(&keys).unwrap();
        fs::write(legacy.join("index.json"), &index).unwrap();
        for key in &keys {
            fs::create_dir(legacy.join(key)).unwrap();
            fs::write(legacy.join(key).join("state.json"), key.as_bytes())
                .unwrap();
        }
        migrate(&root, &legacy).unwrap();
        assert_eq!(fs::read(root.join("index.json")).unwrap(), index);
        for key in keys {
            assert_eq!(
                fs::read(root.join(&key).join("state.json")).unwrap(),
                key.as_bytes()
            );
            assert_eq!(
                fs::read(legacy.join(&key).join("state.json")).unwrap(),
                key.as_bytes()
            );
        }
    }
    #[test]
    fn migration_refuses_an_active_legacy_writer() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("index.json"), b"[]").unwrap();
        let lock = fs::File::create(legacy.join("writer.lock")).unwrap();
        lock.try_lock().unwrap();
        let target = temp.path().join("new/v1");
        assert!(migrate(&target, &legacy).is_err());
        assert!(!target.exists());
    }
}
