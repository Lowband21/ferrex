//! The DVR owns exactly one marked subtree. The catalogue never supplies a
//! path to any deletion. Stable names allow recovery across the database /
//! filesystem commit boundary. Final files are installed without replacement.
use super::{Problem, Result, StoragePolicy, wire::Storage};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::fs as files;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(super) struct Disk {
    root: PathBuf,
    pub policy: StoragePolicy,
    lock: Arc<StorageLock>,
    /// Serialize the free-space check and temporary output per volume.
    pub(crate) remux: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Debug)]
struct StorageLock(File);

impl Drop for StorageLock {
    fn drop(&mut self) {
        // A concurrently spawning decoder can briefly inherit our open
        // description between fork and exec. Release on the last owner.
        let _ = self.0.unlock();
    }
}

fn is_directory(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("Expected private DVR directory"));
    }
    Ok(())
}

fn private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            is_directory(path)
        }
        r => r,
    }
}

fn writable_marker(path: &Path, server: Uuid) -> io::Result<File> {
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => {
            f.try_lock()?;
            writeln!(f, "{server}")?;
            f.sync_all()?;
            Ok(f)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(path)?.is_file()
                || fs::read_to_string(path)?.trim() != server.to_string()
            {
                return Err(io::Error::other(
                    "Recording storage belongs to another server",
                ));
            }
            let f = OpenOptions::new().read(true).write(true).open(path)?;
            f.try_lock()?;
            Ok(f)
        }
        Err(e) => Err(e),
    }
}

impl Disk {
    /// Keep the original filesystem lock and leave existing buffers alone.
    pub fn with_policy(mut self, policy: StoragePolicy) -> Option<Self> {
        let root = policy
            .directory
            .canonicalize()
            .ok()?
            .join(super::config::FOLDER);
        if self.root != root || !self.mounted() {
            return None;
        }
        self.policy = policy;
        Some(self)
    }

    pub fn mount(
        policy: StoragePolicy,
        server: Uuid,
        library_paths: impl IntoIterator<Item = PathBuf>,
        has_files: bool,
    ) -> io::Result<Self> {
        let root = policy.directory.canonicalize()?.join(super::config::FOLDER);
        for path in library_paths {
            let resolved = path.canonicalize().unwrap_or(path);
            if resolved.starts_with(&root) || root.starts_with(&resolved) {
                return Err(io::Error::other(
                    "Recording storage overlaps a scanned folder",
                ));
            }
        }
        if has_files && !root.join(".ferrex").is_file() {
            return Err(io::Error::other(
                "Recording drive is missing its ownership marker",
            ));
        }
        Self::open(policy, server)
    }

    fn open(policy: StoragePolicy, server: Uuid) -> io::Result<Self> {
        // Require a pre-existing mount. A missing disk must not silently
        // redirect a recorder into the server's system partition.
        let parent = policy.directory.canonicalize()?;
        let root = parent.join(super::config::FOLDER);
        private(&root)?;
        let marker = root.join(".ferrex");
        if !marker.try_exists()? && fs::read_dir(&root)?.next().is_some() {
            return Err(io::Error::other("Unowned DVR directory"));
        }
        let lock = Arc::new(StorageLock(writable_marker(&marker, server)?));
        for dir in ["buffer", "capture", "media"] {
            private(&root.join(dir))?;
        }
        // Fail during setup if a nested mount or the filesystem cannot
        // keep a closed buffer part and atomically install its recording.
        let probe = tempfile::NamedTempFile::new_in(root.join("buffer"))?;
        for area in ["capture", "media"] {
            let link =
                root.join(area).join(format!(".check-{}", Uuid::new_v4()));
            fs::hard_link(probe.path(), &link)?;
            fs::remove_file(link)?;
        }
        probe.close()?;
        let disk = Self {
            root,
            policy,
            lock,
            remux: Default::default(),
        };
        // Only ephemeral, randomly named buffer directories are disposable.
        // Durable capture links, trash and permanent files live separately.
        for entry in fs::read_dir(disk.root.join("buffer"))? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|s| Uuid::parse_str(s).is_ok())
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(disk)
    }

    pub fn capture(&self, id: Uuid) -> PathBuf {
        self.root.join("capture").join(id.to_string())
    }
    pub fn captures_available(&self) -> bool {
        self.mounted() && is_directory(&self.root.join("capture")).is_ok()
    }

    pub fn buffers_available(&self) -> bool {
        self.mounted() && is_directory(&self.root.join("buffer")).is_ok()
    }

    pub fn buffer(&self, id: Uuid) -> PathBuf {
        self.root.join("buffer").join(id.to_string())
    }
    pub fn final_path(&self, id: Uuid) -> PathBuf {
        self.root.join("media").join(format!("{id}.mkv"))
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    // A filename does not establish ownership. Keep a second hard link in
    // the private directory until filing or expiry. This also journals the
    // interval between a successful remux and publication to PostgreSQL.
    fn ready_path(&self, id: Uuid) -> PathBuf {
        self.root.join("media").join(format!(".managed-{id}"))
    }

    fn same_edition(&self, id: Uuid) -> bool {
        let (Ok(a), Ok(b)) = (
            rustix::fs::lstat(self.ready_path(id)),
            rustix::fs::lstat(self.final_path(id)),
        ) else {
            return false;
        };
        a.st_dev == b.st_dev
            && a.st_ino == b.st_ino
            && a.st_size > 0
            && rustix::fs::FileType::from_raw_mode(a.st_mode)
                == rustix::fs::FileType::RegularFile
    }

    /// The ready link is created first. Reopening either completes the
    /// install or refuses a collision, even when an old database was restored.
    pub async fn install(&self, id: Uuid, temp: Option<&Path>) -> Result<bool> {
        if !self.mounted()
            || !matches!(files::symlink_metadata(self.root.join("media")).await,Ok(m) if m.is_dir())
        {
            return Err(Problem::Storage);
        }
        let ready = self.ready_path(id);
        let path = self.final_path(id);
        if let Some(temp) = temp {
            files::hard_link(temp, &ready)
                .await
                .map_err(|_| Problem::Storage)?;
        }
        match files::symlink_metadata(&ready).await {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {}
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && matches!(files::symlink_metadata(&path).await, Err(e) if e.kind()==io::ErrorKind::NotFound) =>
            {
                return Ok(false);
            }
            _ => return Err(Problem::Storage),
        }
        match files::hard_link(&ready, &path).await {
            Ok(()) => {}
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    && self.same_edition(id) => {}
            _ => return Err(Problem::Storage),
        }
        #[cfg(unix)]
        files::File::open(self.root.join("media"))
            .await
            .map_err(|_| Problem::Storage)?
            .sync_all()
            .await
            .map_err(|_| Problem::Storage)?;
        Ok(true)
    }

    pub async fn filed(&self, id: Uuid) {
        if self.mounted()
            && self.same_edition(id)
            && matches!(files::symlink_metadata(self.seal_path(id)).await,Ok(m) if m.is_file())
        {
            let _ = files::remove_file(self.ready_path(id)).await;
        }
    }

    /// A remounted disk can leave the process holding a valid lock on
    /// the wrong filesystem. Never write or expire another volume's files.
    pub(super) fn mounted(&self) -> bool {
        if is_directory(&self.root).is_err() {
            return false;
        }
        let Ok(marker) = fs::symlink_metadata(self.root.join(".ferrex")) else {
            return false;
        };
        if !marker.is_file() {
            return false;
        }
        let Ok(held) = self.lock.0.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            marker.dev() == held.dev() && marker.ino() == held.ino()
        }
        #[cfg(not(unix))]
        {
            marker.len() == held.len()
        }
    }

    fn free(&self) -> Option<u64> {
        if !self.mounted() {
            return None;
        }
        rustix::fs::statvfs(&self.root)
            .ok()
            .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
    }

    fn near_reserve(&self, free: Option<u64>) -> bool {
        free.is_some_and(|bytes| bytes <= self.policy.reserve() + (16 << 20))
    }

    pub fn pressure(&self) -> bool {
        self.near_reserve(self.free())
    }

    pub fn writable(&self) -> u64 {
        self.free()
            .unwrap_or_default()
            .saturating_sub(self.policy.reserve())
    }

    pub fn status(&self, used: u64) -> Storage {
        let free = self.free();
        let available = free
            .unwrap_or(0)
            .saturating_sub(self.policy.reserve())
            .min(self.policy.quota().saturating_sub(used));
        let problem = if free.is_none() {
            Some("Recording disk is unavailable")
        } else if free.is_some_and(|bytes| bytes <= self.policy.reserve()) {
            Some(
                "Disk reserve reached. Free space on the recording disk. Trash still takes up space until it expires.",
            )
        } else if used >= self.policy.quota() {
            Some(
                "Recording quota reached. Increase the quota or wait for Trash to expire. Protected recordings still count.",
            )
        } else if self.policy.near_quota(used) || self.near_reserve(free) {
            Some(
                "Space is low. Older unprotected recordings may move to Trash. They still use space until the recovery period ends.",
            )
        } else {
            None
        };
        Storage {
            used,
            available,
            quota: self.policy.quota(),
            reserve: self.policy.reserve(),
            trash_hours: self.policy.trash_hours,
            problem: problem.map(str::to_owned),
        }
    }

    pub async fn ensure_capture(&self, id: Uuid) -> Result<PathBuf> {
        if !self.mounted() {
            return Err(Problem::Storage);
        }
        let dir = self.capture(id);
        if !matches!(files::symlink_metadata(self.root.join("capture")).await,Ok(m) if m.is_dir())
        {
            return Err(Problem::Storage);
        }
        match files::create_dir(&dir).await {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                return Err(Problem::Storage);
            }
            _ => {}
        }
        if !matches!(files::symlink_metadata(&dir).await,Ok(m) if m.is_dir()) {
            return Err(Problem::Storage);
        }
        Ok(dir)
    }

    /// Look at the actual journals when recovering from a restart. Avoid
    /// probing every file in a potentially large permanent collection.
    pub async fn journals(&self) -> Result<Vec<Uuid>> {
        if !self.captures_available() {
            return Err(Problem::Storage);
        }
        let mut entries = files::read_dir(self.root.join("capture"))
            .await
            .map_err(|_| Problem::Storage)?;
        let mut ids = Vec::new();
        while let Some(entry) =
            entries.next_entry().await.map_err(|_| Problem::Storage)?
        {
            if let Some(name) = entry.file_name().to_str()
                && let Ok(id) = Uuid::parse_str(name)
                && id.to_string() == name
                && entry.file_type().await.is_ok_and(|t| t.is_dir())
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// A stale database can list a recording as complete while the volume
    /// holds only its original segments. Keep those until publication is
    /// confirmed on disk too. Filing deliberately releases the ready link.
    pub async fn release_journal(
        &self,
        id: Uuid,
        bytes: u64,
        permanent: bool,
    ) -> Result<()> {
        if bytes == 0
            || !self.mounted()
            || is_directory(&self.root.join("media")).is_err()
            || !matches!(files::symlink_metadata(self.final_path(id)).await, Ok(m) if m.is_file() && m.len()==bytes)
        {
            return Err(Problem::Storage);
        }
        if permanent {
            if !matches!(files::symlink_metadata(self.seal_path(id)).await, Ok(m) if m.is_file() && m.len()==0)
            {
                return Err(Problem::Storage);
            }
        } else if !self.same_edition(id) {
            return Err(Problem::Storage);
        }
        self.purge_capture(id).await
    }

    async fn purge_capture(&self, id: Uuid) -> Result<()> {
        if !self.mounted() {
            return Err(Problem::Storage);
        }
        if !matches!(files::symlink_metadata(self.root.join("capture")).await,Ok(m) if m.is_dir())
        {
            return Err(Problem::Storage);
        }
        match files::remove_dir_all(self.capture(id)).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(Problem::Storage),
        }
    }

    // A database restore can predate a permanent filing. Leave a separate
    // durable, fail-closed fence in the managed directory before making the
    // new library reference visible. It is never removed by DVR cleanup.
    fn seal_path(&self, id: Uuid) -> PathBuf {
        self.root.join("media").join(format!(".retained-{id}"))
    }

    pub async fn seal(&self, id: Uuid) -> Result<()> {
        if !self.mounted() || !self.same_edition(id) {
            return Err(Problem::Storage);
        }
        if !matches!(files::symlink_metadata(self.root.join("media")).await,Ok(m) if m.is_dir())
        {
            return Err(Problem::Storage);
        }
        let path = self.seal_path(id);
        match files::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .await
        {
            Ok(file) => file.sync_all().await.map_err(|_| Problem::Storage)?,
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    && matches!(files::symlink_metadata(&path).await,Ok(m) if m.is_file() && m.len()==0) =>
                {}
            _ => return Err(Problem::Storage),
        }
        #[cfg(unix)]
        files::File::open(self.root.join("media"))
            .await
            .map_err(|_| Problem::Storage)?
            .sync_all()
            .await
            .map_err(|_| Problem::Storage)?;
        Ok(())
    }

    pub async fn reclaimable(&self, id: Uuid) -> bool {
        self.mounted()
            && matches!(files::symlink_metadata(self.root.join("media")).await,Ok(m) if m.is_dir())
            && (self.same_edition(id)
                || matches!(files::symlink_metadata(self.final_path(id)).await,
                       Err(e) if e.kind()==io::ErrorKind::NotFound))
            && matches!(files::symlink_metadata(self.seal_path(id)).await,
            Err(e) if e.kind()==io::ErrorKind::NotFound)
    }

    /// Called only for an expired, durably detached recording, under the
    /// same mutation lock used to retain and restore.
    pub async fn purge(&self, id: Uuid) -> Result<()> {
        if !self.reclaimable(id).await {
            return Err(Problem::Storage);
        }
        self.purge_capture(id).await?;
        if !matches!(files::symlink_metadata(self.root.join("media")).await,Ok(m) if m.is_dir())
        {
            return Err(Problem::Storage);
        }
        let path = self.final_path(id);
        match files::symlink_metadata(&path).await {
            Ok(m) if m.is_file() && self.same_edition(id) => {
                files::remove_file(path)
                    .await
                    .map_err(|_| Problem::Storage)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(Problem::Storage),
        }
        match files::remove_file(self.ready_path(id)).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(Problem::Storage),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Part {
    pub captions: Option<super::captions::Summary>,
    pub serial: u64,
    pub path: PathBuf,
    pub millis: u64,
    pub bytes: u64,
    pub gap: bool,
    pub discontinuity: bool,
    pub at: i64,
}

impl Part {
    pub fn usage(&self) -> u64 {
        self.bytes + self.captions.as_ref().map_or(0, |s| s.bytes)
    }
    /// A completed segment is a hard link to a closed buffer file. The
    /// filename is its journal record. The filesystem commits both at once.
    pub async fn keep(
        &self,
        dir: &Path,
        serial: u64,
        gap: bool,
    ) -> Result<Self> {
        let gap = self.gap || gap;
        let path = dir.join(format!(
            "{serial:010}-{}-{}-{}.ts",
            self.millis,
            if gap {
                1
            } else if self.discontinuity {
                2
            } else {
                0
            },
            self.at
        ));
        // Publish the cue file before the video. Only the video name
        // commits this part. Never replace an existing journal entry.
        let captions = if self.captions.is_some()
            && files::hard_link(
                self.path.with_extension("captions"),
                path.with_extension("captions"),
            )
            .await
            .is_ok()
        {
            self.captions.clone()
        } else {
            None
        };
        if files::hard_link(&self.path, &path).await.is_err() {
            if captions.is_some() {
                let _ =
                    files::remove_file(path.with_extension("captions")).await;
            }
            return Err(Problem::Storage);
        }
        Ok(Self {
            captions,
            serial,
            path,
            gap,
            ..self.clone()
        })
    }

    fn parse(path: PathBuf, bytes: u64) -> Option<Self> {
        if path.extension() != Some(OsStr::new("ts")) || bytes == 0 {
            return None;
        }
        let mut fields = path.file_stem()?.to_str()?.split('-');
        let serial = fields.next()?;
        if serial.len() != 10 || !serial.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let serial = serial.parse().ok()?;
        let millis = fields.next()?.parse().ok()?;
        let (gap, discontinuity) = match fields.next()? {
            "0" => (false, false),
            "1" => (true, false),
            "2" => (false, true),
            _ => return None,
        };
        let at = fields.next()?.parse().ok()?;
        if fields.next().is_some() || !(1..=120_000).contains(&millis) {
            return None;
        }
        Some(Self {
            captions: None,
            serial,
            path,
            millis,
            bytes,
            gap,
            discontinuity,
            at,
        })
    }

    pub async fn recover(dir: &Path) -> Result<Vec<Self>> {
        let mut parts = vec![];
        let mut captions = std::collections::HashSet::new();
        let mut entries =
            files::read_dir(dir).await.map_err(|_| Problem::Storage)?;
        while let Some(file) =
            entries.next_entry().await.map_err(|_| Problem::Storage)?
        {
            if !file.file_type().await.is_ok_and(|m| m.is_file()) {
                continue;
            }
            if file.path().extension() == Some(OsStr::new("captions")) {
                captions.insert(file.path().with_extension("ts"));
                continue;
            }
            let meta = file.metadata().await.map_err(|_| Problem::Storage)?;
            if meta.is_file()
                && let Some(part) = Self::parse(file.path(), meta.len())
            {
                parts.push(part);
            }
        }
        for part in &mut parts {
            if captions.contains(&part.path) {
                part.captions = super::captions::recover(&part.path).await;
            }
        }
        parts.sort_by_key(|p| p.serial);
        let mut expected = 0;
        for part in &mut parts {
            if part.serial < expected {
                // Two filenames must never compete for one playlist URL.
                return Err(Problem::Storage);
            }
            part.gap |= part.serial != expected;
            expected = part.serial + 1;
        }
        Ok(parts)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::infra::broadcast) fn temporary() -> (tempfile::TempDir, Disk)
    {
        let dir = tempfile::tempdir().unwrap();
        let policy = StoragePolicy {
            directory: dir.path().to_owned(),
            reserve_mib: 16,
            ..Default::default()
        };
        let disk = Disk::open(policy, Uuid::new_v4()).unwrap();
        (dir, disk)
    }

    #[test]
    fn a_fresh_disk_cannot_take_over_existing_files_or_a_scanner_path() {
        let dir = tempfile::tempdir().unwrap();
        let server = Uuid::new_v4();
        let policy = StoragePolicy {
            directory: dir.path().to_owned(),
            ..Default::default()
        };
        assert!(Disk::mount(policy.clone(), server, [], true).is_err());
        assert!(
            Disk::mount(policy.clone(), server, [dir.path().to_owned()], false)
                .is_err()
        );
        assert!(
            Disk::mount(
                policy.clone(),
                server,
                [policy.root().join("media")],
                false
            )
            .is_err()
        );
        assert!(!policy.root().exists());
        let disk = Disk::mount(policy.clone(), server, [], false).unwrap();
        drop(disk);
        assert!(Disk::mount(policy, server, [], true).is_ok());
    }

    #[test]
    fn explain_when_trash_still_counts_toward_the_recording_limit() {
        let (_tmp, mut disk) = temporary();
        disk.policy.reserve_mib = 0;
        disk.policy.quota_gib = 1;
        let quota = disk.policy.quota();
        let threshold = quota - quota / 50;
        assert!(!disk.policy.near_quota(threshold - 1));
        assert!(disk.policy.near_quota(threshold));
        let soon = disk.status(threshold);
        assert!(soon.available > 0);
        assert!(soon.problem.unwrap().contains("unprotected"));
        let full = disk.status(quota);
        assert_eq!(full.available, 0);
        assert!(full.problem.unwrap().contains("Trash"));
        assert!(disk.near_reserve(Some(16 << 20)));
        assert!(!disk.near_reserve(None));
    }

    #[tokio::test]
    async fn recovery_and_expiry_require_the_exact_installed_file() {
        let (_tmp, disk) = temporary();
        let id = Uuid::new_v4();
        let output = disk.final_path(id);
        let ready = disk.ready_path(id);
        assert!(!disk.install(id, None).await.unwrap());
        // A failed attempt never owns an existing file with this name.
        files::write(&output, b"unrelated").await.unwrap();
        assert!(disk.install(id, None).await.is_err());
        assert!(!disk.reclaimable(id).await);
        assert!(disk.seal(id).await.is_err());
        assert!(disk.purge(id).await.is_err());
        assert_eq!(files::read(&output).await.unwrap(), b"unrelated");
        files::remove_file(&output).await.unwrap();

        // Simulate interruption between installing the two links.
        files::write(&ready, b"recording").await.unwrap();
        assert!(disk.install(id, None).await.unwrap());
        assert_eq!(files::read(&output).await.unwrap(), b"recording");
        assert!(disk.reclaimable(id).await);
        files::remove_file(&output).await.unwrap();
        files::write(&output, b"different").await.unwrap();
        assert!(disk.install(id, None).await.is_err());
        assert!(disk.purge(id).await.is_err());
        assert!(disk.seal(id).await.is_err());
        assert_eq!(files::read(&output).await.unwrap(), b"different");
        files::remove_file(&output).await.unwrap();
        assert!(disk.install(id, None).await.unwrap());
        disk.purge(id).await.unwrap();
        assert!(!ready.exists() && !output.exists());
    }

    #[tokio::test]
    async fn release_only_journals_that_have_a_published_edition_on_this_disk()
    {
        let (_tmp, disk) = temporary();
        let id = Uuid::new_v4();
        let path = disk.ensure_capture(id).await.unwrap();
        files::write(path.join("part.ts"), b"closed part")
            .await
            .unwrap();
        let foreign = path.parent().unwrap().join("independent");
        files::create_dir(&foreign).await.unwrap();
        assert_eq!(disk.journals().await.unwrap(), vec![id]);
        assert!(disk.release_journal(id, 7, false).await.is_err());
        files::write(disk.ready_path(id), b"edition").await.unwrap();
        assert!(disk.install(id, None).await.unwrap());
        assert!(disk.release_journal(id, 100, false).await.is_err());
        assert!(disk.release_journal(id, 7, true).await.is_err());
        assert!(path.exists());
        disk.seal(id).await.unwrap();
        disk.filed(id).await;
        disk.release_journal(id, 7, true).await.unwrap();
        assert!(!path.exists());
        assert!(disk.journals().await.unwrap().is_empty());
        assert!(foreign.exists());
        assert_eq!(files::read(disk.final_path(id)).await.unwrap(), b"edition");

        let managed = Uuid::new_v4();
        let parts = disk.ensure_capture(managed).await.unwrap();
        files::write(disk.ready_path(managed), b"managed")
            .await
            .unwrap();
        assert!(disk.install(managed, None).await.unwrap());
        disk.release_journal(managed, 7, false).await.unwrap();
        assert!(!parts.exists() && disk.reclaimable(managed).await);
    }

    #[tokio::test]
    async fn changing_the_volume_stops_capture_and_expiry() {
        let (_tmp, disk) = temporary();
        let id = Uuid::new_v4();
        let path = disk.final_path(id);
        files::write(&path, b"kept").await.unwrap();
        let marker = disk.root.join(".ferrex");
        files::rename(&marker, disk.root.join(".old"))
            .await
            .unwrap();
        files::write(&marker, b"other").await.unwrap();
        assert_eq!(disk.status(0).available, 0);
        assert!(!disk.buffers_available());
        assert!(disk.ensure_capture(id).await.is_err());
        assert!(disk.purge(id).await.is_err());
        assert_eq!(files::read(&path).await.unwrap(), b"kept");
    }

    #[tokio::test]
    async fn an_older_database_cannot_expire_retained_media() {
        let (_tmp, disk) = temporary();
        let id = Uuid::new_v4();
        let path = disk.final_path(id);
        files::write(disk.ready_path(id), b"edition").await.unwrap();
        assert!(disk.install(id, None).await.unwrap());
        disk.seal(id).await.unwrap();
        disk.seal(id).await.unwrap();
        disk.filed(id).await;
        assert!(!disk.ready_path(id).exists());
        assert!(disk.purge(id).await.is_err());
        assert_eq!(files::read(&path).await.unwrap(), b"edition");
    }

    #[tokio::test]
    async fn disk_reopens_closed_parts_refuses_collisions_and_leaves_foreign_files_alone()
     {
        let dir = tempfile::tempdir().unwrap();
        let policy = StoragePolicy {
            directory: dir.path().to_owned(),
            ..Default::default()
        };
        let server = Uuid::new_v4();
        let disk = Disk::open(policy.clone(), server).unwrap();
        assert!(Disk::open(policy.clone(), server).is_err());
        let id = Uuid::new_v4();
        let buf = disk.buffer(id);
        fs::create_dir(&buf).unwrap();
        let path = buf.join("7.ts");
        fs::write(&path, b"sample").unwrap();
        let part = Part {
            captions: None,
            serial: 7,
            bytes: 6,
            path,
            millis: 4034,
            gap: false,
            discontinuity: false,
            at: 42,
        };
        let capture = disk.ensure_capture(id).await.unwrap();
        part.keep(&capture, 0, true).await.unwrap();
        assert!(part.keep(&capture, 0, true).await.is_err());
        let other = dir.path().join("family.mkv");
        fs::write(&other, b"original").unwrap();
        drop(disk);
        assert!(Disk::open(policy.clone(), Uuid::new_v4()).is_err());
        let disk = Disk::open(policy, server).unwrap();
        assert!(!buf.exists());
        let parts = Part::recover(&capture).await.unwrap();
        assert!(parts[0].gap);
        assert_eq!(parts[0].millis, 4034);
        assert_eq!(fs::read(&parts[0].path).unwrap(), b"sample");
        disk.purge(id).await.unwrap();
        assert_eq!(fs::read(other).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_managed_root() {
        let dir = tempfile::tempdir().unwrap();
        let policy = StoragePolicy {
            directory: dir.path().to_owned(),
            ..Default::default()
        };
        std::os::unix::fs::symlink(dir.path(), policy.root()).unwrap();
        assert!(Disk::open(policy, Uuid::new_v4()).is_err());
    }
}
