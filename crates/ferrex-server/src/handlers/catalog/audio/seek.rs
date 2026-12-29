//! Seek only inside native FLAC with a known sample clock. Other
//! containers can have encoder delay, edit lists or a non-zero origin.
//! Those still use the decoded sample count from the beginning.
use super::{CueWindow, Output};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamInfo {
    rate: u64,
    channels: u8,
    depth: u8,
    samples: u64,
}

impl StreamInfo {
    // STREAMINFO is the first metadata block in a native stream.
    // https://www.rfc-editor.org/rfc/rfc9639.html#section-8.2
    async fn read(file: &mut File) -> Option<Self> {
        let mut head = [0u8; 26];
        let result = file.read_exact(&mut head).await;
        file.rewind().await.ok()?;
        result.ok()?;
        if &head[..4] != b"fLaC"
            || head[4] & 0x7f != 0
            || head[5..8] != [0, 0, 34]
        {
            return None;
        }
        let packed = u64::from_be_bytes(head[18..26].try_into().ok()?);
        let info = Self {
            rate: packed >> 44,
            channels: ((packed >> 41) & 7) as u8 + 1,
            depth: ((packed >> 36) & 31) as u8 + 1,
            samples: packed & ((1 << 36) - 1),
        };
        (info.rate != 0 && info.samples != 0).then_some(info)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Seek {
    pub(super) seconds: u64,
    expected: StreamInfo,
}

impl Seek {
    pub(super) async fn plan(
        file: &mut File,
        window: CueWindow,
    ) -> Option<Self> {
        let info = StreamInfo::read(file).await?;
        let first = window.first;
        let after = window.after.unwrap_or(info.samples);
        let seconds = first / info.rate;
        if seconds < 10
            || after > info.samples
            || after <= first
            || !matches!(info.depth, 16 | 24)
        {
            return None;
        }
        Some(Self {
            // Use an integral seek before the cut, retaining the original
            // timestamps for the final sample-accurate trim.
            seconds: seconds - 2,
            expected: StreamInfo {
                samples: after - first,
                ..info
            },
        })
    }

    pub(super) async fn complete(self, output: &Output) -> bool {
        let Ok(mut file) = File::open(output.dir.path().join("listen")).await
        else {
            return false;
        };
        StreamInfo::read(&mut file).await == Some(self.expected)
    }
}

#[cfg(all(target_os = "linux", test))]
mod tests {
    use super::*;
    use std::path::Path;
    use tokio::process::Command;

    /// Test actual samples, including both sides of a boundary that is
    /// neither a whole second nor a native FLAC block boundary.
    #[tokio::test]
    async fn catalog_cue_seek_keeps_late_flac_samples_and_channel_order() {
        for (rate, format, width) in
            [(44_100u64, "s16le", 2), (48_000, "s24le", 3)]
        {
            let root = tempfile::tempdir().unwrap();
            let input = root.path().join("data");
            let disc = root.path().join("test.flac");
            let mut bytes = vec![0u8; (16 * rate) as usize * width * 2];
            // Distinct, reproducible PCM calibration data. No playback.
            let mut state = 1u32;
            for byte in &mut bytes {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                *byte = (state >> 24) as u8;
            }
            tokio::fs::write(&input, &bytes).await.unwrap();
            let status = Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-f", format, "-ar"])
                .arg(rate.to_string())
                .args(["-ac", "2", "-i"])
                .arg(&input)
                .args(["-c:a", "flac"])
                .arg(&disc)
                .status()
                .await
                .unwrap();
            assert!(status.success());
            let point = |frame: u64| (frame * rate + 37) / 75;
            let start = point(11 * 75 + 19);
            let split = point(14 * 75 + 7);
            for (first, after) in [(start, Some(split)), (split, None)] {
                let mut file = File::open(&disc).await.unwrap();
                let window = CueWindow { first, after };
                let seek = Seek::plan(&mut file, window).await.unwrap();
                assert_eq!(seek.seconds, first / rate - 2);
                let output = super::super::transcode(
                    Path::new("ffmpeg"),
                    root.path(),
                    file,
                    Some(window),
                    None,
                    Some(seek),
                )
                .await
                .unwrap();
                assert!(seek.complete(&output).await);
                let mut wrong = seek;
                wrong.expected.samples += 1;
                assert!(!wrong.complete(&output).await);
                let raw = Command::new("ffmpeg")
                    .args(["-v", "error", "-nostdin", "-i"])
                    .arg(output.dir.path().join("listen"))
                    .args(["-f", format, "pipe:1"])
                    .output()
                    .await
                    .unwrap();
                assert!(raw.status.success());
                let sample = |n: u64| (n as usize) * width * 2;
                let expected =
                    &bytes[sample(first)..after.map_or(bytes.len(), sample)];
                assert_eq!(raw.stdout.len(), expected.len());
                assert!(
                    raw.stdout == expected,
                    "sample mismatch at {rate} Hz, {first}"
                );
            }
        }
    }
}
