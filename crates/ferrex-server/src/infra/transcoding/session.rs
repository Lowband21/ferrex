//! Demand-driven VOD sessions: bounded workers, memory and cache; no eager movie encode.
use super::{
    Job, WorkerConfig,
    probe::Description,
    timeline::{self, Segment},
};
use anyhow::{Context, Result, ensure};
use ferrex_model::playback_plan::{Operation, Plan};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const MAX_SESSIONS: usize = 8;
const CACHE_LIMIT: u64 = 256 * 1024 * 1024;
const ASSET_LIMIT: u64 = 64 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct Cache {
    segments: VecDeque<(usize, u64)>,
}
pub struct Session {
    pub id: Uuid,
    pub media: Uuid,
    pub owner: Uuid,
    pub plan: Plan,
    pub description: Description,
    pub segments: Vec<Segment>,
    directory: PathBuf,
    source: PathBuf,
    source_size: u64,
    source_modified: SystemTime,
    config: WorkerConfig,
    workers: Arc<Semaphore>,
    _cache_lease: Arc<std::fs::File>,
    touched: Mutex<Instant>,
    cache: Mutex<Cache>,
    cancel: CancellationToken,
}
impl Session {
    pub async fn touch(&self) {
        *self.touched.lock().await = Instant::now();
    }
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    pub async fn asset(&self, name: &str) -> Result<Vec<u8>> {
        let (index, init) = asset_index(name).context("invalid asset name")?;
        let segment = self
            .segments
            .get(index)
            .context("segment outside timeline")?;
        // Serialize per session, coalescing simultaneous init/media requests.
        let mut cache = self.cache.lock().await;
        ensure!(!self.cancel.is_cancelled(), "session closed");
        let path = self.directory.join(name);
        if !cache.segments.iter().any(|(i, _)| *i == index) {
            let _permit = tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!("session closed"),
                permit = self.workers.clone().acquire_owned() => permit?,
            };
            let metadata = tokio::fs::metadata(&self.source).await?;
            ensure!(
                metadata.len() == self.source_size
                    && metadata.modified()? == self.source_modified,
                "source changed; renegotiation required"
            );
            let mut worker = super::start(
                &self.config,
                &Job {
                    source: &self.source,
                    video_index: self.description.video_index,
                    audio_index: self.description.audio_index,
                    plan: &self.plan,
                    start_seconds: segment.start,
                    duration_seconds: segment.duration,
                    frames: segment.frames,
                },
            )
            .await?;
            let deadline =
                tokio::time::Instant::now() + Duration::from_secs(60);
            let outcome = async {
                loop {
                    tokio::select! {
                        _ = self.cancel.cancelled() => anyhow::bail!("session closed"),
                        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
                    }
                    ensure!(tokio::time::Instant::now() < deadline, "segment encode timed out");
                    ensure!(directory_size(&worker.directory).await? <= ASSET_LIMIT, "segment exceeded size limit");
                    if let Some(status) = worker.child.try_wait()? {
                        ensure!(status.success(), "segment encoder failed");
                        break;
                    }
                }
                let init_path = worker.directory.join("init.mp4");
                let media_path = worker.directory.join("segment-000000.m4s");
                let bytes = tokio::fs::metadata(&init_path).await?.len() + tokio::fs::metadata(&media_path).await?.len();
                ensure!(bytes > 0 && bytes <= ASSET_LIMIT, "invalid segment size");
                while cache.segments.iter().map(|(_, n)| *n).sum::<u64>() + bytes > CACHE_LIMIT {
                    if let Some((old, _)) = cache.segments.pop_front() {
                        for asset in [format!("init-{old:06}.mp4"), format!("segment-{old:06}.m4s")] { let _ = tokio::fs::remove_file(self.directory.join(asset)).await; }
                    }
                }
                tokio::fs::rename(init_path, self.directory.join(format!("init-{index:06}.mp4"))).await?;
                tokio::fs::rename(media_path, self.directory.join(format!("segment-{index:06}.m4s"))).await?;
                cache.segments.push_back((index, bytes));
                Ok::<_, anyhow::Error>(())
            }.await;
            let _ = worker.cancel().await;
            let _ = tokio::fs::remove_dir_all(&worker.directory).await;
            outcome?;
        }
        if let Some(position) =
            cache.segments.iter().position(|(i, _)| *i == index)
        {
            let item = cache.segments.remove(position).unwrap();
            cache.segments.push_back(item);
        }
        let bytes = tokio::fs::read(path).await?;
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= ASSET_LIMIT,
            "invalid cached asset"
        );
        let _ = init;
        Ok(bytes)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct Sessions {
    cache_lease: tokio::sync::OnceCell<Arc<std::fs::File>>,
    capabilities: tokio::sync::OnceCell<Vec<Operation>>,
    entries: Arc<Mutex<HashMap<Uuid, Arc<Session>>>>,
    workers: Arc<Semaphore>,
}
impl Default for Sessions {
    fn default() -> Self {
        Self {
            cache_lease: Default::default(),
            capabilities: Default::default(),
            entries: Default::default(),
            workers: Arc::new(Semaphore::new(2)),
        }
    }
}
pub struct NewSession {
    pub source: PathBuf,
    pub media: Uuid,
    pub owner: Uuid,
    pub plan: Plan,
    pub description: Description,
}
impl Sessions {
    async fn cache_lease(
        &self,
        config: &WorkerConfig,
    ) -> Result<Arc<std::fs::File>> {
        Ok(self
            .cache_lease
            .get_or_try_init(|| async {
                tokio::fs::create_dir_all(&config.cache).await?;
                let lease = std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(config.cache.join(".transcode.lock"))?;
                lease
                    .try_lock()
                    .context("transcode cache is owned by another process")?;
                // The exclusive process lease makes these leftovers unambiguously
                // orphaned. Never traverse symlinks or remove unrelated cache data.
                let mut files = tokio::fs::read_dir(&config.cache).await?;
                while let Some(file) = files.next_entry().await? {
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if ["session-", "worker-", "probe-"].iter().any(|prefix| {
                        name.strip_prefix(prefix)
                            .is_some_and(|id| Uuid::parse_str(id).is_ok())
                    }) && file.file_type().await?.is_dir()
                    {
                        tokio::fs::remove_dir_all(file.path()).await?;
                    }
                }
                Ok::<_, anyhow::Error>(Arc::new(lease))
            })
            .await?
            .clone())
    }
    pub async fn capabilities(&self, config: &WorkerConfig) -> &[Operation] {
        self.capabilities
            .get_or_init(|| async {
                if self.cache_lease(config).await.is_err() {
                    return vec![];
                }
                super::capability::probe(config).await
            })
            .await
    }
    pub async fn create(
        &self,
        config: &WorkerConfig,
        new: NewSession,
        shutdown: CancellationToken,
    ) -> Result<Arc<Session>> {
        let lease = self.cache_lease(config).await?;
        let mut entries = self.entries.lock().await;
        ensure!(entries.len() < MAX_SESSIONS, "transcode capacity reached");
        let metadata = tokio::fs::metadata(&new.source).await?;
        let segments = timeline::build(
            config,
            &new.source,
            &new.description,
            new.plan.video == Operation::Copy,
        )
        .await?;
        let id = Uuid::new_v4();
        let directory = config.cache.join(format!("session-{id}"));
        tokio::fs::create_dir_all(&directory).await?;
        let active = Arc::new(Session {
            id,
            media: new.media,
            owner: new.owner,
            plan: new.plan,
            description: new.description,
            segments,
            directory,
            source: new.source,
            source_size: metadata.len(),
            source_modified: metadata.modified()?,
            config: config.clone(),
            workers: self.workers.clone(),
            _cache_lease: lease,
            touched: Mutex::new(Instant::now()),
            cache: Default::default(),
            cancel: shutdown.child_token(),
        });
        entries.insert(id, active.clone());
        let entries = self.entries.clone();
        let session = active.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! { _=session.cancel.cancelled()=>break, _=tokio::time::sleep(Duration::from_secs(5))=>{} }
                if session.touched.lock().await.elapsed() > IDLE {
                    session.cancel();
                    break;
                }
            }
            // Cancellation interrupts active workers before removing their outputs.
            let _cache = session.cache.lock().await;
            entries.lock().await.remove(&id);
            let _ = tokio::fs::remove_dir_all(&session.directory).await;
        });
        Ok(active)
    }
    pub async fn get(
        &self,
        id: Uuid,
        media: Uuid,
        owner: Uuid,
    ) -> Result<Arc<Session>> {
        let session = self
            .entries
            .lock()
            .await
            .get(&id)
            .filter(|s| {
                s.media == media && s.owner == owner && !s.cancel.is_cancelled()
            })
            .cloned()
            .context("transcode session not found")?;
        session.touch().await;
        Ok(session)
    }
    pub async fn cancel(
        &self,
        id: Uuid,
        media: Uuid,
        owner: Uuid,
    ) -> Result<()> {
        self.get(id, media, owner).await?.cancel();
        Ok(())
    }
}
async fn directory_size(path: &Path) -> Result<u64> {
    let mut total = 0u64;
    let mut files = tokio::fs::read_dir(path).await?;
    while let Some(file) = files.next_entry().await? {
        total = total.saturating_add(file.metadata().await?.len());
    }
    Ok(total)
}
pub fn asset_index(name: &str) -> Option<(usize, bool)> {
    let (digits, init) = if let Some(s) = name
        .strip_prefix("init-")
        .and_then(|s| s.strip_suffix(".mp4"))
    {
        (s, true)
    } else {
        (name.strip_prefix("segment-")?.strip_suffix(".m4s")?, false)
    };
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (digits.parse().unwrap(), init))
}
pub fn valid_asset(name: &str) -> bool {
    name == "index.m3u8" || asset_index(name).is_some()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cache_ownership_is_exclusive_and_cleanup_is_scoped() {
        let temp = tempfile::tempdir().unwrap();
        let stale = temp.path().join(format!("worker-{}", Uuid::new_v4()));
        let unrelated = temp.path().join("unrelated");
        tokio::fs::create_dir(&stale).await.unwrap();
        tokio::fs::create_dir(&unrelated).await.unwrap();
        let config = WorkerConfig {
            ffmpeg: "/absent".into(),
            ffprobe: "/absent".into(),
            device: "/absent".into(),
            cache: temp.path().into(),
        };
        let first = Sessions::default();
        let first_lease = first.cache_lease(&config).await.unwrap();
        assert!(!stale.exists());
        assert!(unrelated.exists());
        let second = Sessions::default();
        assert!(second.cache_lease(&config).await.is_err());
        drop(first);
        drop(first_lease);
        assert!(second.cache_lease(&config).await.is_ok());
    }
    #[test]
    fn asset_paths_cannot_escape_or_expose_logs() {
        for name in [
            "../index.m3u8",
            "/etc/passwd",
            "worker.log",
            "segment-1.m4s",
            "segment-000001.m4s.tmp",
        ] {
            assert!(!valid_asset(name), "{name}");
        }
        for name in ["index.m3u8", "init-000001.mp4", "segment-000001.m4s"] {
            assert!(valid_asset(name));
        }
    }
}
