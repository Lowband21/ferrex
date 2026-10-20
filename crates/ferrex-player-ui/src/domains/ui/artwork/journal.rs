//! Exact pending artwork commands, without credentials or local image bytes.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
const LIMIT: u64 = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    origin: String,
    server: Uuid,
    account: Uuid,
}
impl Scope {
    pub fn of(authority: &ContentTaskAuthority) -> Option<Self> {
        Some(Self {
            origin: authority.server_url.clone(),
            server: authority.snapshot.as_ref()?.server_id,
            account: authority.account_id,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    version: u16,
    scope: Scope,
    pub entity: Entity,
    pub title: String,
    pub base: ArtworkPresentation,
    pub command: UpdateArtworkRequest,
    pub uploads: Vec<ArtworkUpload>,
}
impl Record {
    pub(super) fn matches(
        &self,
        scope: &Scope,
        entity: Entity,
        command: &UpdateArtworkRequest,
    ) -> bool {
        &self.scope == scope
            && self.entity == entity
            && &self.command == command
    }
    pub fn new(
        scope: Scope,
        editor: &Editor,
        command: UpdateArtworkRequest,
    ) -> Self {
        Self {
            version: 1,
            scope,
            entity: editor.entity,
            title: editor.title.clone(),
            base: editor.base.without_image_sources(),
            command,
            uploads: editor.uploads.iter().map(|s| s.upload.clone()).collect(),
        }
    }
    fn validate(&self, scope: &Scope) -> Result<(), String> {
        let (_, id) = self.entity.parts();
        if self.version != 1
            || &self.scope != scope
            || id.is_nil()
            || self.command.command_id.is_nil()
            || self.title.len() > 4096
            || self.uploads.len() > 8
            || self.command.expected_revision != self.base.revision
        {
            return Err(error());
        }
        for selection in [
            &self.command.poster,
            &self.command.backdrop,
            &self.command.thumbnail,
        ]
        .into_iter()
        .flatten()
        {
            if !selection.crop.is_valid() {
                return Err(error());
            }
            match selection.source {
                ArtworkSelection::Existing { iid } if !iid.is_nil() => {}
                ArtworkSelection::Upload { upload_id }
                    if self.uploads.iter().any(|s| {
                        s.upload_id == upload_id && !s.iid.is_nil()
                    }) => {}
                _ => return Err(error()),
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct Journal(Arc<Inner>);
#[derive(Debug)]
struct Inner {
    scope: Scope,
    directory: PathBuf,
    _lock: File,
    writer: Mutex<()>,
    #[cfg(test)]
    fail_retirement_sync: std::sync::atomic::AtomicBool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    record: Record,
    integrity: String,
}
fn integrity(record: &Record) -> Result<String, String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(record).map_err(|_| error())?)
    ))
}
fn error() -> String {
    "Artwork recovery storage needs inspection. The original save is retained; no new save was sent.".into()
}
fn private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|_| error())?;
    if !fs::symlink_metadata(path)
        .map_err(|_| error())?
        .file_type()
        .is_dir()
    {
        return Err(error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| error())?;
    }
    for parent in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|_| error())?;
    }
    Ok(())
}
fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}
impl Journal {
    /// Filesystem methods run on a blocking worker, before any network dispatch.
    pub(super) fn open(scope: Scope) -> Result<Self, String> {
        let dirs =
            directories::ProjectDirs::from("", "ferrex", "ferrex-player")
                .ok_or_else(error)?;
        Self::at(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join("artwork-operations"),
            scope,
        )
    }
    pub(super) fn at(root: PathBuf, scope: Scope) -> Result<Self, String> {
        if scope.origin.is_empty()
            || scope.server.is_nil()
            || scope.account.is_nil()
        {
            return Err(error());
        }
        private_dir(&root)?;
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&scope).map_err(|_| error())?)
        );
        let directory = root.join(key);
        private_dir(&directory)?;
        let path = directory.join("writer.lock");
        let lock = match private_file().open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&path)
                    .map_err(|_| error())?
                    .file_type()
                    .is_file()
                {
                    return Err(error());
                }
                OpenOptions::new()
                    .write(true)
                    .open(path)
                    .map_err(|_| error())?
            }
            Err(_) => return Err(error()),
        };
        lock.try_lock().map_err(|_| "Another player is using artwork recovery storage. Close it before saving artwork.".to_owned())?;
        Ok(Self(Arc::new(Inner {
            scope,
            directory,
            _lock: lock,
            writer: Mutex::new(()),
            #[cfg(test)]
            fail_retirement_sync: std::sync::atomic::AtomicBool::new(false),
        })))
    }
    pub(super) fn scope(&self) -> Scope {
        self.0.scope.clone()
    }
    pub fn load(&self) -> Result<Option<Record>, String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        self.read()
    }
    fn read(&self) -> Result<Option<Record>, String> {
        let path = self.0.directory.join("pending.json");
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(_) => return Err(error()),
        };
        if !meta.file_type().is_file() || meta.len() > LIMIT {
            return Err(error());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|_| error())?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        if bytes.len() as u64 > LIMIT {
            return Err(error());
        }
        let stored: Stored =
            serde_json::from_slice(&bytes).map_err(|_| error())?;
        stored.record.validate(&self.0.scope)?;
        if integrity(&stored.record)? != stored.integrity {
            return Err(error());
        }
        Ok(Some(stored.record))
    }
    /// Existing pending bytes may only authorize the exact same command.
    pub fn prepare(&self, record: &Record) -> Result<(), String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        record.validate(&self.0.scope)?;
        if let Some(pending) = self.read()? {
            return if pending == *record {
                File::open(self.0.directory.join("pending.json"))
                    .and_then(|f| f.sync_all())
                    .and_then(|_| File::open(&self.0.directory)?.sync_all())
                    .map_err(|_| error())
            } else {
                Err(error())
            };
        }
        let bytes = serde_json::to_vec(&Stored {
            record: record.clone(),
            integrity: integrity(record)?,
        })
        .map_err(|_| error())?;
        if bytes.len() as u64 > LIMIT {
            return Err(error());
        }
        let temp = self.0.directory.join(format!(".{}.tmp", Uuid::new_v4()));
        let result = (|| {
            let mut file = private_file().open(&temp).map_err(|_| error())?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| error())?;
            fs::rename(&temp, self.0.directory.join("pending.json"))
                .map_err(|_| error())?;
            File::open(&self.0.directory)
                .and_then(|f| f.sync_all())
                .map_err(|_| error())
        })();
        let _ = fs::remove_file(temp);
        result
    }
    /// Only an authoritative command result can retire this exact pending ID.
    pub fn complete(&self, command: Uuid) -> Result<(), String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        let pending = self.read()?.ok_or_else(error)?;
        if pending.command.command_id != command {
            return Err(error());
        }
        fs::remove_file(self.0.directory.join("pending.json"))
            .map_err(|_| error())?;
        #[cfg(test)]
        if self
            .0
            .fail_retirement_sync
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(error());
        }
        File::open(&self.0.directory)
            .and_then(|f| f.sync_all())
            .map_err(|_| error())
    }
    #[cfg(test)]
    pub(super) fn fail_next_retirement_sync(&self) {
        self.0
            .fail_retirement_sync
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> Record {
        let upload = ArtworkUpload {
            upload_id: Uuid::new_v4(),
            iid: Uuid::new_v4(),
            width: 800,
            height: 1200,
            expires_at: chrono::Utc::now(),
        };
        Record {
            version: 1,
            scope: Scope {
                origin: "http://qa.invalid".into(),
                server: Uuid::new_v4(),
                account: Uuid::new_v4(),
            },
            entity: Entity::Collection(Uuid::new_v4()),
            title: "Disposable QA".into(),
            base: ArtworkPresentation::default(),
            command: UpdateArtworkRequest {
                command_id: Uuid::new_v4(),
                expected_revision: 0,
                poster: Some(ArtworkOverride {
                    source: ArtworkSelection::Upload {
                        upload_id: upload.upload_id,
                    },
                    crop: ArtworkCrop {
                        x: 500,
                        y: 1000,
                        width: 5000,
                        height: 6000,
                    },
                }),
                backdrop: None,
                thumbnail: None,
            },
            uploads: vec![upload],
        }
    }
    #[test]
    fn restart_retains_exact_command_upload_and_scope_before_reconciliation() {
        let root = tempfile::tempdir().unwrap();
        let r = record();
        let j = Journal::at(root.path().to_owned(), r.scope.clone()).unwrap();
        j.prepare(&r).unwrap();
        let bytes = fs::read(j.0.directory.join("pending.json")).unwrap();
        assert!(Journal::at(root.path().to_owned(), r.scope.clone()).is_err());
        drop(j);
        let j = Journal::at(root.path().to_owned(), r.scope.clone()).unwrap();
        assert_eq!(j.load().unwrap(), Some(r.clone()));
        j.prepare(&r).unwrap();
        assert_eq!(
            fs::read(j.0.directory.join("pending.json")).unwrap(),
            bytes
        );
        let mut changed = r.clone();
        changed.command.poster.as_mut().unwrap().crop.x += 1;
        assert!(j.prepare(&changed).is_err());
        let mut changed = r.clone();
        changed.command.command_id = Uuid::new_v4();
        assert!(j.prepare(&changed).is_err());
        assert!(j.complete(Uuid::new_v4()).is_err());
        assert_eq!(j.load().unwrap(), Some(r.clone()));
        j.complete(r.command.command_id).unwrap();
        assert!(j.load().unwrap().is_none());
        let other = Journal::at(
            root.path().to_owned(),
            Scope {
                account: Uuid::new_v4(),
                ..r.scope.clone()
            },
        )
        .unwrap();
        assert!(other.load().unwrap().is_none());
        assert!(other.prepare(&r).is_err());
    }
    #[test]
    fn corrupt_or_unwritable_storage_never_admits_a_new_attachment() {
        let root = tempfile::tempdir().unwrap();
        let r = record();
        let j = Journal::at(root.path().to_owned(), r.scope.clone()).unwrap();
        j.prepare(&r).unwrap();
        let mut stored: serde_json::Value = serde_json::from_slice(
            &fs::read(j.0.directory.join("pending.json")).unwrap(),
        )
        .unwrap();
        stored["record"]["command"]["poster"]["crop"]["x"] =
            serde_json::json!(501);
        fs::write(
            j.0.directory.join("pending.json"),
            serde_json::to_vec(&stored).unwrap(),
        )
        .unwrap();
        assert!(j.load().is_err());
        assert!(j.prepare(&r).is_err());
        fs::write(j.0.directory.join("pending.json"), b"truncated").unwrap();
        assert!(j.load().is_err());
        assert!(j.prepare(&r).is_err());
        fs::remove_file(j.0.directory.join("pending.json")).unwrap();
        fs::create_dir(j.0.directory.join("pending.json")).unwrap();
        assert!(j.prepare(&r).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&j.0.directory).unwrap().permissions().mode()
                    & 0o777,
                0o700
            );
        }
    }
}
