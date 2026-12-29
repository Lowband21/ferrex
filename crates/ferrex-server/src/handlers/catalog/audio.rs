//! Seekable audio derivatives. Every range still passes the original resource
//! and session checks. A cache key is never accepted as a playback credential.
mod seek;

use super::*;
use ferrex_core::{
    database::repositories::catalog::{CueWindow, Resource},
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
    kbps: Option<u16>,
}

struct Output {
    dir: TempDir,
    len: u64,
    content_type: &'static str,
}

impl Output {
    async fn resource(&self) -> Result<Resource, StatusCode> {
        // Reopening matters. Cloning the descriptor would share the seek
        // position between independent players and overlapping reads.
        let file = tokio::fs::File::open(self.dir.path().join("listen"))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(Resource {
            file,
            byte_len: self.len,
            media_type: self.content_type.into(),
            cue: None,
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

    /// Untouched single files can be sent as-is. A disc descriptor never
    /// crosses this boundary, including for original quality or pinning.
    pub(super) async fn prepare(
        &self,
        state: &AppState,
        request: &ResourceRequest,
        kbps: Option<u16>,
        source: Resource,
    ) -> Result<Resource, StatusCode> {
        if kbps.is_none() && source.cue.is_none() {
            return Ok(source);
        }
        if !source.music || !source.media_type.starts_with("audio/") {
            return Err(StatusCode::NOT_FOUND);
        }
        if !matches!(kbps, None | Some(128 | 256)) {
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
                    source.cue,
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
    mut input: tokio::fs::File,
    cue: Option<CueWindow>,
    kbps: Option<u16>,
) -> Result<Output, StatusCode> {
    use tokio::io::AsyncSeekExt;

    // A cache miss late in a lossless disc image should not reread the
    // preceding tracks over the share. Keep the same deadline and worker
    // for the seek and a possible recovery pass.
    let run = async {
        if cfg!(target_os = "linux")
            && kbps.is_none()
            && let Some(window) = cue
            && let Some(plan) = seek::Seek::plan(&mut input, window).await
            && let Ok(copy) = input.try_clone().await
        {
            match transcode(ffmpeg, cache, copy, cue, kbps, Some(plan)).await {
                Ok(output) if plan.complete(&output).await => {
                    return Ok(output);
                }
                Err(status) if status != StatusCode::UNSUPPORTED_MEDIA_TYPE => {
                    return Err(status);
                }
                _ => {}
            }
            input
                .rewind()
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        transcode(ffmpeg, cache, input, cue, kbps, None).await
    };
    tokio::time::timeout(Duration::from_secs(45), run)
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

async fn transcode(
    ffmpeg: &Path,
    cache: &Path,
    input: tokio::fs::File,
    cue: Option<CueWindow>,
    kbps: Option<u16>,
    seek: Option<seek::Seek>,
) -> Result<Output, StatusCode> {
    let failed = |_| StatusCode::INTERNAL_SERVER_ERROR;
    tokio::fs::create_dir_all(cache).await.map_err(failed)?;
    let dir = tempfile::Builder::new()
        .prefix("listen-")
        .tempdir_in(cache)
        .map_err(failed)?;
    let path = dir.path().join("listen");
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
        ]);
    if let Some(plan) = seek {
        process.args(["-copyts", "-ss", &plan.seconds.to_string()]);
    }
    process.args([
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
        "-abort_on",
        "empty_output",
        "-threads",
        "1",
        "-fs",
        &(MAX_BYTES + 1).to_string(),
    ]);
    if let Some(window) = cue {
        // After a seek, trim in the original sample clock. Without
        // a verified clock count samples from the first decoded frame.
        let axis = if seek.is_some() { "pts" } else { "sample" };
        let mut filter = format!("atrim=start_{axis}={}", window.first);
        if let Some(after) = window.after {
            filter.push_str(&format!(":end_{axis}={after}"));
        }
        filter.push_str(",asetpts=PTS-STARTPTS");
        process.args(["-af", &filter]);
    }
    let content_type = if let Some(rate) = kbps {
        process.args([
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-b:a",
            &format!("{rate}k"),
            // The edit list uses the movie clock. One tick per output
            // frame avoids rounding the final AAC packet to milliseconds.
            "-movie_timescale",
            "48000",
            "-movflags",
            "+faststart",
            "-f",
            "ipod",
        ]);
        "audio/mp4"
    } else {
        process.args(["-c:a", "flac", "-f", "flac"]);
        "audio/flac"
    };
    process.arg(&path);
    let status = process.status().await.map_err(failed)?;
    if !status.success() {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let len = tokio::fs::metadata(path).await.map_err(failed)?.len();
    if len == 0 || len >= MAX_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(Output {
        dir,
        len,
        content_type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silent_second() -> Vec<u8> {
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
        wav
    }

    #[tokio::test]
    async fn catalog_cue_ranges_reassemble_sample_for_sample() {
        let dir = tempfile::tempdir().unwrap();
        let mut wav = silent_second();
        // Impulses straddle a CD-frame boundary at a non-integral rate.
        let boundary = (37 * 8_000 + 37) / 75;
        for (sample, value) in [
            (0, 11i16),
            (boundary - 1, 234),
            (boundary, -345),
            (7999, 12),
        ] {
            let byte = 44 + sample * 2;
            wav[byte..byte + 2].copy_from_slice(&value.to_le_bytes());
        }
        let path = dir.path().join("input.wav");
        tokio::fs::write(&path, &wav).await.unwrap();
        let mut joined = Vec::new();
        for (first, after, samples) in [
            (0, Some(boundary as u64), boundary),
            (boundary as u64, None, 8000 - boundary),
        ] {
            let input = tokio::fs::File::open(&path).await.unwrap();
            let output = encode(
                Path::new("ffmpeg"),
                dir.path(),
                input,
                Some(CueWindow { first, after }),
                None,
            )
            .await
            .unwrap();
            let track = output.resource().await.unwrap();
            assert_eq!(track.media_type, "audio/flac");
            assert!(track.cue.is_none());
            let decoded = tokio::process::Command::new("ffmpeg")
                .args([
                    "-v", "error", "-nostdin", "-i", "pipe:0", "-f", "s16le",
                    "pipe:1",
                ])
                .stdin(Stdio::from(track.file.into_std().await))
                .output()
                .await
                .unwrap();
            assert!(decoded.status.success());
            assert_eq!(decoded.stdout.len(), samples * 2);
            joined.extend(decoded.stdout);
        }
        assert_eq!(joined, &wav[44..]);
    }

    #[tokio::test]
    #[ignore = "requires FFmpeg and ffprobe"]
    async fn catalog_conversion_keeps_the_exact_last_sample_in_the_edit_list() {
        let dir = tempfile::tempdir().unwrap();
        // Neither a multiple of 48 (one millisecond) nor of 1024 (one AAC frame).
        let frames = 11_913u32;
        let bytes = frames * 2;
        let mut wav = silent_second();
        wav[4..8].copy_from_slice(&(bytes + 36).to_le_bytes());
        wav[24..28].copy_from_slice(&48_000u32.to_le_bytes());
        wav[28..32].copy_from_slice(&96_000u32.to_le_bytes());
        wav[40..44].copy_from_slice(&bytes.to_le_bytes());
        wav.resize(44 + bytes as usize, 0);
        let path = dir.path().join("short.wav");
        tokio::fs::write(&path, wav).await.unwrap();
        for rate in [128, 256] {
            let file = tokio::fs::File::open(&path).await.unwrap();
            let encoded =
                encode(Path::new("ffmpeg"), dir.path(), file, None, Some(rate))
                    .await
                    .unwrap();
            let probe = tokio::process::Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "stream=time_base,duration_ts",
                    "-of",
                    "json",
                ])
                .arg(encoded.dir.path().join("listen"))
                .output()
                .await
                .unwrap();
            assert!(
                probe.status.success(),
                "{}",
                String::from_utf8_lossy(&probe.stderr)
            );
            let info: serde_json::Value =
                serde_json::from_slice(&probe.stdout).unwrap();
            assert_eq!(info["streams"][0]["time_base"], "1/48000");
            assert_eq!(
                info["streams"][0]["duration_ts"], frames,
                "{rate} kbps"
            );
        }
    }

    #[tokio::test]
    async fn catalog_conversion_can_seek_on_two_independent_reads() {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let dir = tempfile::tempdir().unwrap();
        let wav = silent_second();
        let path = dir.path().join("quiet.wav");
        tokio::fs::write(&path, wav).await.unwrap();
        let file = tokio::fs::File::open(&path).await.unwrap();
        let output =
            encode(Path::new("ffmpeg"), dir.path(), file, None, Some(128))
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
            kbps: Some(128),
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
