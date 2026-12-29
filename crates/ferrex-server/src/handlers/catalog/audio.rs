//! Seekable audio derivatives. Every range still passes the original resource
//! and session checks. A cache key is never accepted as a playback credential.
use super::*;
use ferrex_core::{
    database::repositories::catalog::Resource,
    domain::scan::catalog::CONTAINERS,
};
use std::{
    collections::VecDeque,
    path::Path,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::sync::{Mutex, OnceCell, Semaphore};

const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ITEMS: usize = 8;
const IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    library: Uuid,
    item: Uuid,
    part: Uuid,
    manifest: i64,
    asset: i64,
    kbps: u16,
}

struct Output {
    dir: TempDir,
    len: u64,
}

impl Output {
    async fn resource(&self) -> Result<Resource, StatusCode> {
        // Reopening matters. Cloning the descriptor would share the seek
        // position between independent players and overlapping reads.
        let file = tokio::fs::File::open(self.dir.path().join("audio.m4a"))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(Resource {
            file,
            byte_len: self.len,
            media_type: "audio/mp4".into(),
            music: true,
        })
    }
}

type Slot = Arc<OnceCell<Output>>;

#[derive(Clone)]
pub(crate) struct Conversions {
    recent: Arc<Mutex<VecDeque<(Key, Instant, Slot)>>>,
    workers: Arc<Semaphore>,
}

impl Default for Conversions {
    fn default() -> Self {
        Self {
            recent: Default::default(),
            workers: Arc::new(Semaphore::new(2)),
        }
    }
}

impl Conversions {
    async fn reserve(&self, key: Key) -> Result<Slot, StatusCode> {
        let mut recent = self.recent.lock().await;
        recent.retain(|(_, used, slot)| {
            used.elapsed() < IDLE || Arc::strong_count(slot) > 1
        });
        if let Some(index) = recent.iter().position(|(k, _, _)| *k == key)
            && let Some((_, _, slot)) = recent.remove(index)
        {
            recent.push_back((key, Instant::now(), slot.clone()));
            return Ok(slot);
        }
        if recent.len() >= MAX_ITEMS {
            let index = recent
                .iter()
                .position(|(_, _, slot)| Arc::strong_count(slot) == 1)
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            recent.remove(index);
        }
        let slot = Arc::new(OnceCell::new());
        recent.push_back((key, Instant::now(), slot.clone()));
        Ok(slot)
    }

    pub(super) async fn listen(
        &self,
        state: &AppState,
        request: &ResourceRequest,
        kbps: u16,
        source: Resource,
    ) -> Result<Resource, StatusCode> {
        if !matches!(kbps, 128 | 256) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let slot = self
            .reserve(Key {
                library: request.target.library.0,
                item: request.target.item.0,
                part: request.part.0,
                manifest: request.manifest_revision,
                asset: request.asset_revision,
                kbps,
            })
            .await?;
        let audio = slot
            .get_or_try_init(|| async {
                let _permit = self
                    .workers
                    .try_acquire()
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                let cache = state.config().transcode_cache_dir();
                encode(
                    Path::new(&state.config().ffmpeg.ffmpeg_path),
                    &cache,
                    source.file,
                    kbps,
                )
                .await
            })
            .await?;
        audio.resource().await
    }
}

async fn encode(
    ffmpeg: &Path,
    cache: &Path,
    input: tokio::fs::File,
    kbps: u16,
) -> Result<Output, StatusCode> {
    let failed = |_| StatusCode::INTERNAL_SERVER_ERROR;
    tokio::fs::create_dir_all(cache).await.map_err(failed)?;
    let dir = tempfile::Builder::new()
        .prefix("listen-")
        .tempdir_in(cache)
        .map_err(failed)?;
    let path = dir.path().join("audio.m4a");
    let mut process = tokio::process::Command::new(ffmpeg);
    // Use the already-checked descriptor. Reject external manifests and
    // network protocols. The temporary result is published only after exit.
    let (address, protocol) = if cfg!(target_os = "linux") {
        ("/proc/self/fd/0", "file")
    } else {
        ("pipe:0", "pipe")
    };
    process
        .kill_on_drop(true)
        .stdin(Stdio::from(input.into_std().await))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "error",
            "-xerror",
            "-n",
            "-protocol_whitelist",
            protocol,
            "-format_whitelist",
            CONTAINERS,
            "-threads",
            "1",
            "-i",
            address,
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-vn",
            "-sn",
            "-dn",
            "-c:a",
            "aac",
            "-threads",
            "1",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-b:a",
            &format!("{kbps}k"),
            "-fs",
            &(MAX_BYTES + 1).to_string(),
            "-movflags",
            "+faststart",
            "-f",
            "ipod",
        ])
        .arg(&path);
    let status =
        tokio::time::timeout(Duration::from_secs(45), process.status())
            .await
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
            .map_err(failed)?;
    if !status.success() {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let len = tokio::fs::metadata(path).await.map_err(failed)?.len();
    if len == 0 || len >= MAX_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(Output { dir, len })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn catalog_conversion_can_seek_on_two_independent_reads() {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let dir = tempfile::tempdir().unwrap();
        // One second of silent mono PCM with a WAV header.
        let mut wav = b"RIFF".to_vec();
        wav.extend(16_036_u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(8_000_u32.to_le_bytes());
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(16_000_u32.to_le_bytes());
        wav.resize(16_044, 0);
        let path = dir.path().join("quiet.wav");
        tokio::fs::write(&path, wav).await.unwrap();
        let file = tokio::fs::File::open(&path).await.unwrap();
        let output = encode(Path::new("ffmpeg"), dir.path(), file, 128)
            .await
            .unwrap();
        let mut first = output.resource().await.unwrap();
        let mut second = output.resource().await.unwrap();
        assert_eq!(first.media_type, "audio/mp4");
        assert!(first.byte_len > 128);
        first.file.seek(std::io::SeekFrom::End(-12)).await.unwrap();
        let mut prefix = [0u8; 8];
        second.file.read_exact(&mut prefix).await.unwrap();
        assert_eq!(&prefix[4..], b"ftyp");
        assert_eq!(
            first.file.stream_position().await.unwrap(),
            first.byte_len - 12
        );
    }

    #[tokio::test]
    async fn catalog_conversions_are_revision_scoped_and_bounded() {
        let cache = Conversions::default();
        let mut key = Key {
            library: Uuid::new_v4(),
            item: Uuid::new_v4(),
            part: Uuid::new_v4(),
            manifest: 1,
            asset: 1,
            kbps: 128,
        };
        let first = cache.reserve(key).await.unwrap();
        assert!(Arc::ptr_eq(&first, &cache.reserve(key).await.unwrap()));
        key.asset += 1;
        assert!(!Arc::ptr_eq(&first, &cache.reserve(key).await.unwrap()));
        for n in 3..100 {
            key.asset = n;
            cache.reserve(key).await.unwrap();
        }
        assert_eq!(cache.recent.lock().await.len(), MAX_ITEMS);
        key.asset = 1;
        assert!(Arc::ptr_eq(&first, &cache.reserve(key).await.unwrap()));
    }
}
