//! Demand-driven VOD sessions: bounded workers, memory and cache; no eager movie encode.
use super::{
    Job, WorkerConfig,
    probe::{Description, Fingerprint},
    timeline::{self, Segment},
};
use anyhow::{Context, Result, ensure};
use ferrex_model::playback_plan::{Capabilities, Operation, Plan};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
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
    segments: VecDeque<((Option<u32>, usize), u64)>,
}
pub struct Session {
    pub id: Uuid,
    pub media: Uuid,
    pub owner: Uuid,
    pub plan: Plan,
    pub description: Description,
    pub segments: Vec<Segment>,
    pub audio: Vec<super::renditions::Audio>,
    directory: PathBuf,
    source: PathBuf,
    fingerprint: Fingerprint,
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
        let (track, base) = audio_prefix(name);
        let audio = track
            .map(|id| {
                self.audio
                    .iter()
                    .find(|a| a.index == id)
                    .context("audio rendition not found")
            })
            .transpose()?;
        let (index, _init) = asset_index(base).context("invalid asset name")?;
        let key = (track, index);
        let asset_name = |index, init| rendition_asset(track, index, init);
        let segment = audio
            .map_or(&self.segments, |a| &a.segments)
            .get(index)
            .context("segment outside timeline")?;
        // Serialize per session, coalescing simultaneous init/media requests.
        let mut cache = self.cache.lock().await;
        ensure!(!self.cancel.is_cancelled(), "session closed");
        let path = self.directory.join(name);
        if !cache.segments.iter().any(|(i, _)| *i == key) {
            let _permit = tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!("session closed"),
                permit = self.workers.clone().acquire_owned() => permit?,
            };
            ensure!(
                Fingerprint::read(&self.source).await? == self.fingerprint,
                "source changed; renegotiation required"
            );
            let mut plan = self.plan.clone();
            if let Some(audio) = audio {
                plan.audio = audio.operation;
            }
            let mut worker = super::start(
                &self.config,
                &Job {
                    source_metadata: Some(&self.description),
                    source: &self.source,
                    video_index: audio
                        .is_none()
                        .then_some(self.description.video_index),
                    audio_index: audio.map(|a| a.index),
                    audio_channels: audio.map_or(0, |a| a.channels),
                    audio_sample_rate: audio.map_or(48000, |a| a.sample_rate),
                    audio_priming_seconds: audio
                        .map_or(0.0, |a| a.priming_seconds),
                    plan: &plan,
                    start_seconds: segment.start,
                    duration_seconds: segment.duration,
                    frames: if audio.is_none() {
                        segment.frames
                    } else {
                        None
                    },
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
                        for asset in [rendition_asset(old.0, old.1, true), rendition_asset(old.0, old.1, false)] { let _ = tokio::fs::remove_file(self.directory.join(asset)).await; }
                    }
                }
                tokio::fs::rename(init_path, self.directory.join(asset_name(index, true))).await?;
                tokio::fs::rename(media_path, self.directory.join(asset_name(index, false))).await?;
                cache.segments.push_back((key, bytes));
                Ok::<_, anyhow::Error>(())
            }.await;
            let _ = worker.cancel().await;
            let _ = tokio::fs::remove_dir_all(&worker.directory).await;
            outcome?;
        }
        if let Some(position) =
            cache.segments.iter().position(|(i, _)| *i == key)
        {
            let item = cache.segments.remove(position).unwrap();
            cache.segments.push_back(item);
        }
        let bytes = tokio::fs::read(path).await?;
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= ASSET_LIMIT,
            "invalid cached asset"
        );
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
    pub capabilities: Capabilities,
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
        ensure!(!new.plan.direct, "direct playback does not need a session");
        let mut audio =
            super::renditions::audio(&new.description, &new.capabilities);
        ensure!(
            new.description.audio_index.is_none()
                || audio
                    .iter()
                    .any(|a| a.default && a.operation == new.plan.audio),
            "selected audio rendition is not supported"
        );
        let lease = self.cache_lease(config).await?;
        let mut entries = self.entries.lock().await;
        ensure!(entries.len() < MAX_SESSIONS, "transcode capacity reached");
        let fingerprint = Fingerprint::read(&new.source).await?;
        ensure!(
            new.description.fingerprint.as_ref() == Some(&fingerprint),
            "source changed after planning"
        );
        let segments = timeline::build(
            config,
            &new.source,
            &new.description,
            new.plan.video == Operation::Copy,
        )
        .await?;
        ensure!(
            Fingerprint::read(&new.source).await? == fingerprint,
            "source changed during indexing"
        );
        let id = Uuid::new_v4();
        let directory = config.cache.join(format!("session-{id}"));
        for rendition in &mut audio {
            if rendition.operation == Operation::Copy {
                (rendition.segments, rendition.priming_seconds) =
                    timeline::packet_timeline(
                        config,
                        &new.source,
                        rendition.index,
                        new.description.duration_seconds,
                        false,
                    )
                    .await?;
            } else {
                rendition.priming_seconds =
                    1024.0 / f64::from(rendition.sample_rate);
                let step = (6.0 / rendition.priming_seconds).ceil()
                    * rendition.priming_seconds;
                rendition.segments =
                    timeline::grid(new.description.duration_seconds, step)?;
            }
        }
        ensure!(
            Fingerprint::read(&new.source).await? == fingerprint,
            "source changed during audio indexing"
        );
        tokio::fs::create_dir_all(&directory).await?;
        let active = Arc::new(Session {
            id,
            media: new.media,
            owner: new.owner,
            plan: new.plan,
            description: new.description,
            segments,
            audio,
            directory,
            source: new.source,
            fingerprint,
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
fn audio_prefix(name: &str) -> (Option<u32>, &str) {
    if let Some(rest) = name.strip_prefix("audio-") {
        if let Some((id, rest)) = rest.split_once('-') {
            if id.len() == 6 && id.bytes().all(|b| b.is_ascii_digit()) {
                return (id.parse().ok(), rest);
            }
        }
    }
    (None, name)
}
fn rendition_asset(track: Option<u32>, index: usize, init: bool) -> String {
    let asset = if init {
        format!("init-{index:06}.mp4")
    } else {
        format!("segment-{index:06}.m4s")
    };
    track.map_or(asset.clone(), |id| format!("audio-{id:06}-{asset}"))
}
pub fn valid_asset(name: &str) -> bool {
    let (_, base) = audio_prefix(name);
    matches!(base, "index.m3u8" | "video.m3u8") || asset_index(base).is_some()
}
impl Session {
    pub fn playlist(
        &self,
        name: &str,
        url: impl Fn(&str) -> String,
    ) -> Result<String> {
        if name == "index.m3u8" {
            let mut text = "#EXTM3U\n#EXT-X-VERSION:7\n".to_owned();
            for audio in &self.audio {
                let language = audio
                    .language
                    .as_ref()
                    .map(|s| {
                        format!(
                            ",LANGUAGE=\"{}\"",
                            super::renditions::quoted(s)
                        )
                    })
                    .unwrap_or_default();
                text.push_str(&format!("#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{} ({})\",DEFAULT={},AUTOSELECT=YES,CHANNELS=\"{}\"{},URI=\"{}\"\n", super::renditions::quoted(&audio.title), audio.index, if audio.default { "YES" } else { "NO" }, audio.channels, language, url(&format!("audio-{:06}-index.m3u8",audio.index))));
            }
            text.push_str(&format!("#EXT-X-STREAM-INF:BANDWIDTH=128000000,RESOLUTION={}x{}{}\n{}\n", self.plan.output_video.width, self.plan.output_video.height, if self.audio.is_empty() { "" } else { ",AUDIO=\"audio\"" }, url("video.m3u8")));
            return Ok(text);
        }
        let (track, base) = audio_prefix(name);
        ensure!(
            base == "video.m3u8" && track.is_none()
                || base == "index.m3u8"
                    && track.is_some_and(|id| self
                        .audio
                        .iter()
                        .any(|a| a.index == id)),
            "playlist not found"
        );
        let segments = track
            .and_then(|id| self.audio.iter().find(|a| a.index == id))
            .map_or(&self.segments, |a| &a.segments);
        Ok(timeline::playlist(segments, |asset| {
            url(&track.map_or(asset.to_owned(), |id| {
                format!("audio-{id:06}-{asset}")
            }))
        }))
    }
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
