//! Identity across tag edits. A short acoustic sample, filename, duration
//! or an embedded ID cannot prove that the complete recording survived.
//! Compare only a prior binding in the same library, never merge items.
use super::*;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const MAX_BYTES: i64 = 256 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn identify(
    tools: &MediaTools,
    root: &Path,
    relative: &Path,
    stamp: &Observation,
    facts: &StreamFacts,
) -> Option<String> {
    if !(1..=MAX_BYTES).contains(&stamp.byte_len)
        || !facts.duration_ms.is_some_and(|d| d > 0)
    {
        return None;
    }
    let mut file = open_checked(root, relative, stamp).await.ok()?;
    let digest = match (facts.media_type.as_str(), facts.audio_codec.as_deref())
    {
        ("audio/flac", Some("flac")) | ("audio/mpeg", Some("mp3")) => {
            let flac = facts.media_type == "audio/flac";
            tokio::time::timeout(
                TIMEOUT,
                frames(&mut file, stamp.byte_len as u64, flac),
            )
            .await
            .ok()??
        }
        _ => samples(tools, file).await?,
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
async fn samples(tools: &MediaTools, file: tokio::fs::File) -> Option<String> {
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
        TIMEOUT,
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
async fn samples(_: &MediaTools, _: tokio::fs::File) -> Option<String> {
    None
}

impl StreamFacts {
    pub(crate) fn same_recording(&self, incoming: &Self) -> bool {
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
            && a.recording_id
                .zip(b.recording_id)
                .is_none_or(|(first, last)| first == last)
    }
}
