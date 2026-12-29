//! Explicit operator audition only. A checked input yields a short local
//! filmstrip and, when continuous, a voice-band waveform on the same clock.
//! No playback session, watch record, external URL or output file is involved.

use super::{Error, decode};
use crate::{editing::MAX_SOURCE_MS, tools::Tools};
use std::{fs::File, ops::Range, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

const BYTES: usize = 192 * 108 * 3;
const SIDE: u64 = 2_000;
static PREVIEW: Semaphore = Semaphore::const_new(1);

/// At most nine timestamped 192×108 RGB24 pictures and four seconds of
/// optional 8 kHz mono PCM in a canonical WAV header. For local review only.
pub struct Audition {
    pub from_ms: u64,
    pub to_ms: u64,
    pub frames: Vec<(u64, Vec<u8>)>,
    pub audio: Option<Vec<u8>>,
}

impl std::fmt::Debug for Audition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audition")
            .field("frames", &self.frames.len())
            .field("has_audio", &self.audio.is_some())
            .finish_non_exhaustive()
    }
}

fn waveform(
    interval: &Range<u64>,
    at: u32,
    mut pcm: Vec<u8>,
) -> Option<Vec<u8>> {
    let size = (interval.end - interval.start) as usize * 16;
    // Avoid presenting a shifted soundtrack as reliable evidence. A slight
    // encoder timestamp rounding error is the only permitted discrepancy.
    if interval.start.abs_diff(u64::from(at)) > 3 || pcm.len() < size {
        return None;
    }
    pcm.truncate(size);
    let mut wav = Vec::with_capacity(44 + size);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&8000u32.to_le_bytes());
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(size as u32).to_le_bytes());
    wav.extend(pcm);
    Some(wav)
}

fn strip(
    at_ms: u64,
    extent: &Range<u64>,
    times: &[u32],
    pictures: Vec<Vec<u8>>,
) -> Vec<(u64, Vec<u8>)> {
    let mut indices = Vec::new();
    for offset in [-2_000, -1_000, -500, -1, 0, 100, 500, 1_000, 2_000] {
        let target = at_ms
            .saturating_add_signed(offset)
            .clamp(extent.start, extent.end);
        // Never imply that the last frame before a cut is its first frame.
        let closest = times
            .iter()
            .enumerate()
            .filter(|&(_, &pts)| (u64::from(pts) < at_ms) == (target < at_ms))
            .min_by_key(|&(_, &pts)| u64::from(pts).abs_diff(target));
        if let Some((i, &pts)) = closest
            && u64::from(pts).abs_diff(target) <= 200
            && indices.last() != Some(&i)
        {
            indices.push(i);
        }
    }
    pictures
        .into_iter()
        .enumerate()
        .filter(|(i, _)| indices.binary_search(i).is_ok())
        .map(|(i, bytes)| (u64::from(times[i]), bytes))
        .collect()
}

/// The caller must authorize streaming and recheck file identity and the
/// selected revision before returning any pixels. Drop to cancel decoding.
pub async fn audition(
    tools: &Tools,
    file: &File,
    duration_ms: u64,
    at_ms: u64,
) -> Result<Audition, Error> {
    if at_ms > duration_ms || !(1..=MAX_SOURCE_MS).contains(&duration_ms) {
        return Err(Error::Invalid);
    }
    // Reject excess requests immediately instead of queuing descriptors
    // behind a long background scan or another review.
    let _slot = PREVIEW.try_acquire().map_err(|_| Error::Busy)?;
    let extent = at_ms.saturating_sub(SIDE)..(at_ms + SIDE).min(duration_ms);
    let work = async {
        let input = decode::inspect_input(tools, file).await?;
        let begin = decode::seconds(at_ms.saturating_sub(120));
        let end = decode::seconds(at_ms + 120);
        // Keep native frames around the actual edge. The sparse outer
        // samples retain their original presentation timestamps too.
        let filter = format!(
            "settb=AVTB,select='isnan(prev_selected_t)+gte(t-prev_selected_t,0.1)+between(t,{begin},{end})',\
            scale=192:108:flags=area:force_original_aspect_ratio=decrease:force_divisible_by=2,\
            pad=192:108:(ow-iw)/2:(oh-ih)/2,format=rgb24,sidedata=mode=delete"
        );
        let data = decode::run::<BYTES, _, _>(
            tools,
            file,
            input.tracks,
            &extent,
            &filter,
            |b| b.to_vec(),
            |b| *b,
        )
        .await?;
        let frames = strip(at_ms, &extent, &data.times, data.video);
        if frames.is_empty() {
            return Err(Error::Unsupported);
        }
        let audio =
            waveform(&extent, data.audio_start, data.sound.into_flattened());
        Ok(Audition {
            from_ms: extent.start,
            to_ms: extent.end,
            frames,
            audio,
        })
    };
    timeout(Duration::from_secs(12), work)
        .await
        .map_err(|_| Error::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_or_shifted_audio_stream_cannot_align_with_a_cut() {
        assert!(waveform(&(300..400), 310, vec![0; 1600]).is_none());
        assert!(waveform(&(300..400), 300, vec![0; 1500]).is_none());
        let audio = waveform(&(300..400), 300, vec![0; 1620]).unwrap();
        assert_eq!(audio.len(), 1644);
        assert_eq!(&audio[..4], b"RIFF");
        assert_eq!(&audio[36..40], b"data");
    }

    #[test]
    fn a_filmstrip_uses_actual_timestamps_and_shows_both_sides() {
        let times = [0, 498, 894, 998, 1_024, 1_064, 1_110, 1_910];
        let samples =
            strip(1_000, &(0..2000), &times, vec![vec![0]; times.len()]);
        let stamps = samples.into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(stamps, [0, 498, 998, 1_024, 1_110, 1_910]);
    }
}
