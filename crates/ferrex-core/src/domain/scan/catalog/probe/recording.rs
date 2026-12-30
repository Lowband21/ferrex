//! Identity across tag edits. A short acoustic sample, filename, duration
//! or an embedded ID cannot prove that the complete recording survived.
//! Compare only a prior binding in the same library, never merge items.
use super::*;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

// Disc images are routinely larger than an individual converted song.
// Limit time and resident memory without declaring a prefix a match.
fn budget(bytes: u64) -> Duration {
    Duration::from_secs(bytes.div_ceil(8 * 1024 * 1024).clamp(30, 600))
}

pub(super) async fn identify(
    tools: &MediaTools,
    root: &Path,
    relative: &Path,
    stamp: &Observation,
    facts: &StreamFacts,
) -> Option<String> {
    if stamp.byte_len <= 0 || !facts.duration_ms.is_some_and(|d| d > 0) {
        return None;
    }
    let mut file = open_checked(root, relative, stamp).await.ok()?;
    let timeout = budget(stamp.byte_len as u64);
    let digest = match (facts.media_type.as_str(), facts.audio_codec.as_deref())
    {
        ("audio/flac", Some("flac")) | ("audio/mpeg", Some("mp3")) => {
            let flac = facts.media_type == "audio/flac";
            tokio::time::timeout(
                timeout,
                frames(&mut file, stamp.byte_len as u64, flac),
            )
            .await
            .ok()??
        }
        _ => samples(tools, file, timeout).await?,
    };
    (super::super::path::observe(root, relative)
        .await
        .ok()?
        .eq(stamp))
    .then_some(digest)
}

async fn frames(
    file: &mut tokio::fs::File,
    size: u64,
    flac: bool,
) -> Option<String> {
    use std::io::SeekFrom;
    let mut digest = Sha256::new();
    let mut prelude = [0; 10];
    file.read_exact(&mut prelude).await.ok()?;
    let mut start = 0;
    let mut end = size;
    if prelude.starts_with(b"ID3") {
        if !matches!(prelude[3], 2..=4)
            || prelude[6..].iter().any(|&b| b >= 128)
        {
            return None;
        }
        let header = prelude[6..]
            .iter()
            .fold(0_u64, |n, b| (n << 7) + u64::from(*b));
        start = 10
            + header
            + if prelude[3] == 4 && prelude[5] & 0x10 != 0 {
                10
            } else {
                0
            };
        if start >= size {
            return None;
        }
    }
    if flac {
        file.seek(SeekFrom::Start(start)).await.ok()?;
        let mut block = [0; 4];
        file.read_exact(&mut block).await.ok()?;
        if &block != b"fLaC" {
            return None;
        }
        start += 4;
        // Include STREAMINFO, including the sample layout and total count.
        // Skip only metadata blocks ahead of the actual frame stream.
        let mut last = false;
        for n in 0..128 {
            file.read_exact(&mut block).await.ok()?;
            let kind = block[0] & 0x7f;
            if kind > 6 || (kind == 0) != (n == 0) {
                return None;
            }
            let len =
                u32::from_be_bytes([0, block[1], block[2], block[3]]) as u64;
            start = start.checked_add(4 + len)?;
            if start >= size {
                return None;
            }
            if n == 0 {
                if len != 34 {
                    return None;
                }
                let mut info = [0; 34];
                file.read_exact(&mut info).await.ok()?;
                digest.update(info);
            }
            if block[0] & 0x80 != 0 {
                last = true;
                break;
            }
            file.seek(SeekFrom::Start(start)).await.ok()?;
        }
        if !last {
            return None;
        }
    } else if size >= 128 {
        file.seek(SeekFrom::Start(size - 128)).await.ok()?;
        let mut tail = [0; 3];
        file.read_exact(&mut tail).await.ok()?;
        if &tail == b"TAG" {
            end -= 128;
        }
    }
    let mut left = end.checked_sub(start)?;
    if left < 4 {
        return None;
    }
    file.seek(SeekFrom::Start(start)).await.ok()?;
    let mut buf = vec![0; 128 * 1024];
    let mut first = true;
    while left > 0 {
        let read = usize::try_from(left).ok()?.min(buf.len());
        file.read_exact(&mut buf[..read]).await.ok()?;
        if first
            && (buf[0] != 0xff
                || (if flac {
                    buf[1] & 0xfe != 0xf8
                } else {
                    buf[1] & 0xe0 != 0xe0
                }))
        {
            return None;
        }
        first = false;
        digest.update(&buf[..read]);
        left -= read as u64;
    }
    Some(format!("frames-1:{:x}", digest.finalize()))
}

// Avoid structural assumptions about streaming or interleaved containers.
// Require a single complete decode on the already checked descriptor.
#[cfg(target_os = "linux")]
async fn samples(
    tools: &MediaTools,
    file: tokio::fs::File,
    timeout: Duration,
) -> Option<String> {
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        CONTAINERS,
        "-max_alloc",
        "67108864",
        "-i",
        "/proc/self/fd/0",
        "-map",
        "0:a",
        "-vn",
        "-sn",
        "-dn",
        "-c:a",
        "pcm_s32le",
        "-f",
        "streamhash",
        "-hash",
        "sha256",
        "pipe:1",
    ]
    .into_iter()
    .map(str::to_string)
    .collect::<Vec<_>>();
    let result = run_bounded_command(
        &tools.ffmpeg,
        Some(file.into_std().await),
        &args,
        timeout,
        256,
        256,
    )
    .await
    .ok()?;
    if !result.status.success() || result.stdout_truncated {
        return None;
    }
    let hash = std::str::from_utf8(&result.stdout)
        .ok()?
        .trim()
        .strip_prefix("0,a,SHA256=")?;
    if hash.len() != 64
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        || hash == format!("{:x}", Sha256::digest([]))
    {
        return None;
    }
    Some(format!("samples-1:{hash}"))
}

#[cfg(not(target_os = "linux"))]
async fn samples(
    _: &MediaTools,
    _: tokio::fs::File,
    _: Duration,
) -> Option<String> {
    None
}

impl StreamFacts {
    pub(crate) fn same_recording(&self, incoming: &Self) -> bool {
        self.same_audio(incoming)
            && self
                .notes
                .music
                .recording_id
                .zip(incoming.notes.music.recording_id)
                .is_none_or(|(first, last)| first == last)
    }

    pub(crate) fn same_audio(&self, incoming: &Self) -> bool {
        let (a, b) = (&self.notes.music, &incoming.notes.music);
        self.content == Content::Audio
            && incoming.content == Content::Audio
            && self.notes.audio_digest.is_some()
            && self.notes.audio_digest == incoming.notes.audio_digest
            && self.media_type == incoming.media_type
            && self.audio_codec == incoming.audio_codec
            && self.duration_ms.is_some()
            && self.duration_ms == incoming.duration_ms
            && a.sample_rate.is_some()
            && a.sample_rate == b.sample_rate
            && a.channels.is_some()
            && a.channels == b.channels
            && a.bits_per_sample == b.bits_per_sample
            && a.aac_frames
                .zip(b.aac_frames)
                .is_none_or(|(first, last)| first == last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change beyond the previous cutoff must be visible even on a
    /// silent disc. Use a sparse PCM fixture to keep disk usage small.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "two full 257 MiB verification passes with FFmpeg"]
    async fn catalog_verification_reads_the_last_sample_of_a_large_image() {
        use std::io::{Seek, SeekFrom, Write};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let name = Path::new("disc.wav");
        let bytes = 257_u32 * 1024 * 1024;
        let mut file = std::fs::File::create(root.join(name)).unwrap();
        let mut header = b"RIFF".to_vec();
        header.extend((36 + bytes).to_le_bytes());
        header.extend(b"WAVEfmt ");
        header.extend(16_u32.to_le_bytes());
        header.extend([1, 0, 2, 0]);
        header.extend(44100_u32.to_le_bytes());
        header.extend(176400_u32.to_le_bytes());
        header.extend([4, 0, 16, 0]);
        header.extend(b"data");
        header.extend(bytes.to_le_bytes());
        file.write_all(&header).unwrap();
        file.set_len(u64::from(bytes) + 44).unwrap();
        let tools = MediaTools::default();
        let probe = || async {
            let stamp =
                crate::domain::scan::catalog::path::observe(&root, name)
                    .await
                    .unwrap();
            tools.inspect(&root, name, &stamp, true).await.unwrap()
        };
        let first = probe().await;
        assert!(first.same_recording(&first));
        file.seek(SeekFrom::End(-2)).unwrap();
        file.write_all(&[1, 0]).unwrap();
        let last = probe().await;
        assert!(last.same_recording(&last));
        assert!(!first.same_recording(&last));
    }

    #[test]
    fn catalog_verification_gives_disc_images_room_without_unbounded_work() {
        let mib = 1024 * 1024;
        assert_eq!(budget(20 * mib).as_secs(), 30);
        assert_eq!(budget(700 * mib).as_secs(), 88);
        assert_eq!(budget(u64::MAX).as_secs(), 600);
    }
}
