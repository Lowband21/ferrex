//! An audio-only spectrum. A video stream in lavfi-complex makes mpv drain
//! and reopen even a compatible audio sink at each file boundary. Carry the
//! measurements as frame metadata instead. No PCM crosses the UI boundary.
use super::{
    MpvAsyncReply, MpvFormat, MpvNode, MpvPlaybackAdapter, MpvRequestId,
    PendingAction, PlaybackSource, node_map,
};
use std::{
    collections::VecDeque,
    fmt::Write,
    time::{Duration, Instant},
};

pub(super) const PROPERTY: &str = "af-metadata/bands";
const BANDS: usize = 24;
// The original audio, one copy for each frequency band and a timestamp.
const BRANCHES: usize = BANDS + 2;
// At most two channels per dry or bandpass branch. Time is mono even
// when the input is stereo.
const MAX_CHANNELS: usize = (BRANCHES - 1) * 2 + 1;

pub(super) fn layout(source: &PlaybackSource) -> Option<(u16, u32)> {
    if !source.audio_only() || source.spectrum.is_none() {
        return None;
    }
    source.music_format.filter(|(channels, rate)| {
        matches!(channels, 1 | 2) && (8_000..=384_000).contains(rate)
    })
}

/// Keep the first one or two channels dry and in their original order.
/// The other channels are bandpass copies. Measure before discarding
/// them so opposite phases in a stereo signal cannot cancel a band.
/// All parameters are numeric and bounded, including the tag-derived rate.
pub(super) fn graph((channels, rate): (u16, u32)) -> String {
    let high = (f64::from(rate) * 0.43).min(14_900.);
    let samples = (rate / 40).clamp(512, 8192);
    let branches = BRANCHES;
    // No padding. An album split within a window must keep its exact length.
    // Fix the width before splitting. If the source layout changes after
    // the scan, neither an analysis channel nor timing data must ever land
    // on the second speaker.
    let layout = if channels == 1 { "mono" } else { "stereo" };
    let mut graph = format!(
        "aformat=sample_fmts=dbl:channel_layouts={layout},asetnsamples=n={samples}:p=0,asplit={branches}[main][timestamp]"
    );
    for i in 0..BANDS {
        let _ = write!(graph, "[a{i}]");
    }
    for i in 0..BANDS {
        let center = 42. * (high / 42.).powf(i as f64 / (BANDS - 1) as f64);
        let _ = write!(
            graph,
            ";[a{i}]bandpass=f={center:.0}:width_type=q:w=3.5:precision=f64[b{i}]"
        );
    }
    // The audio filter runs ahead of the speakers by a device-dependent
    // amount. mpv exposes the latest frame's metadata without its timestamp.
    // Encode media time in a measurement-only branch. Keep it positive at
    // zero and scale it into the audio range. The final pan discards every
    // measurement channel, including this one.
    graph.push_str(";[timestamp]aeval=(t+1)/65536:c=mono,aformat=sample_fmts=dbl:channel_layouts=mono[pts];[main]");
    for i in 0..BANDS {
        let _ = write!(graph, "[b{i}]");
    }
    let dry = if channels == 1 {
        "mono|c0=c0"
    } else {
        "stereo|c0=c0|c1=c1"
    };
    let _ = write!(
        graph,
        "[pts]amerge=inputs={branches},astats=metadata=1:reset=1:measure_perchannel=RMS_level:measure_overall=none,pan={dry}"
    );
    format!("@bands:lavfi=%{}%{graph}", graph.len())
}

#[derive(Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) at: Duration,
    pub(super) bands: [f32; BANDS],
}

// The number of measured channels may change at a gapless transition.
// Validate the complete frame instead of keeping an earlier track layout.
pub(super) fn levels(value: Option<&MpvNode>) -> Option<Frame> {
    let fields = node_map(value?)?;
    let mut values = [0f64; MAX_CHANNELS];
    let mut seen = 0u64;
    for (key, node) in fields {
        let Some(index) = key
            .strip_prefix("lavfi.astats.")
            .and_then(|k| k.strip_suffix(".RMS_level"))
        else {
            continue;
        };
        let i = index.parse::<usize>().ok()?.checked_sub(1)?;
        let target = values.get_mut(i)?;
        if seen & (1 << i) != 0 {
            return None;
        }
        seen |= 1 << i;
        let MpvNode::String(db) = node else {
            return None;
        };
        let db = db.parse::<f64>().ok()?;
        if db.is_nan() || db == f64::INFINITY {
            return None;
        }
        // Negative infinity is a real reading for digital silence.
        *target = db;
    }
    let n = seen.count_ones() as usize;
    if !(n == BRANCHES || n == values.len()) || seen != (1u64 << n) - 1 {
        return None;
    }
    let channels = (n - 1) / (BRANCHES - 1);
    let stamp = values[n - 1];
    if !stamp.is_finite() {
        return None;
    }
    // RMS of a ramp in a short analysis window approximates the center
    // time to a fraction of a millisecond. Negative timestamps can occur
    // while a decoder discards its leading padding.
    let seconds = 10f64.powf(stamp / 20.) * 65536. - 1.;
    let at = Duration::try_from_secs_f64(seconds.max(0.)).ok()?;
    let mut bands = [0.; BANDS];
    for (level, band) in bands
        .iter_mut()
        .zip(values[channels..n - 1].chunks_exact(channels))
    {
        let db = band.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        *level = ((db + 78.) / 64.).clamp(0., 1.) as f32;
    }
    Some(Frame { at, bands })
}

#[derive(Default)]
pub(super) struct Meter {
    pending: Option<MpvRequestId>,
    frames: VecDeque<Frame>,
}

impl Meter {
    pub(super) fn update(&mut self, reply: &MpvAsyncReply) {
        if self.pending == Some(reply.id) {
            self.pending = None;
            if let Some(frame) =
                levels(reply.result.as_ref().ok().and_then(|v| v.as_ref()))
            {
                self.push(frame);
            }
        }
    }

    fn push(&mut self, frame: Frame) {
        if let Some(last) = self.frames.back() {
            if last.at == frame.at {
                return;
            }
            if last.at > frame.at {
                self.frames.clear();
            }
        }
        // A little over two seconds even at a full 30 fresh frames per
        // second. Memory is independent of the length of the track.
        if self.frames.len() == 64 {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    fn closest(&self, at: Duration) -> Option<&Frame> {
        self.frames
            .iter()
            .min_by_key(|f| f.at.abs_diff(at))
            .filter(|f| f.at.abs_diff(at) <= Duration::from_millis(130))
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

impl MpvPlaybackAdapter {
    // A passive observation only changes a few times per second. Read
    // asynchronously at the display rate and keep at most one outstanding.
    // A reply for a previous song or seek cannot update the new display.
    pub(crate) fn request_spectrum(&mut self) {
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        if meter.pending.is_none()
            && self.snapshot.is_playing()
            && let Some(worker) = self.worker.as_ref()
            && let Ok(id) = worker.get_property_async(PROPERTY, MpvFormat::Node)
        {
            self.pending.insert(id, PendingAction::Spectrum);
            meter.pending = Some(id);
        }
    }

    pub(crate) fn spectrum(&self) -> Option<&[f32]> {
        let meter = self.meter.as_ref()?;
        let at = self.snapshot.display_position(Instant::now());
        Some(
            meter
                .closest(at)
                .map_or(&[][..], |frame| frame.bands.as_slice()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_continuation_meter_rejects_incomplete_frames_and_keeps_either_channel()
     {
        for channels in [1, 2] {
            let mut data: Vec<_> = (1..=(BRANCHES - 1) * channels + 1)
                .map(|i| {
                    (
                        format!("lavfi.astats.{i}.RMS_level"),
                        MpvNode::String("-inf".to_owned()),
                    )
                })
                .collect();
            let read = |frame: &[(String, MpvNode)]| {
                levels(Some(&MpvNode::Map(frame.to_vec())))
            };
            assert!(read(&data).is_none());
            data.last_mut().unwrap().1 = MpvNode::String(
                (20. * (91.125f64 / 65536.).log10()).to_string(),
            );
            let silence = read(&data).unwrap();
            assert_eq!(silence.bands, [0.; BANDS]);
            assert!(
                silence.at.abs_diff(Duration::from_millis(90_125))
                    < Duration::from_micros(1)
            );
            data[0].1 = MpvNode::String("0".into());
            data[channels * 2 - 1].1 = MpvNode::String("-46".into());
            data[(BRANCHES - 1) * channels - 1].1 =
                MpvNode::String("-3".into());
            data.reverse();
            let levels = read(&data).unwrap().bands;
            assert_eq!(levels[0], 0.5);
            assert_eq!(levels[BANDS - 1], 1.);
            assert!(levels[1..BANDS - 1].iter().all(|v| *v == 0.));
            assert!(read(&data[1..]).is_none());
            data[3].1 = MpvNode::String("NaN".into());
            assert!(read(&data).is_none());
            data[3] = data[2].clone();
            assert!(read(&data).is_none());
        }
    }

    #[test]
    fn catalog_continuation_aligns_meter_to_playback_across_prefetch_and_seek()
    {
        let mut meter = Meter::default();
        let ms = Duration::from_millis;
        for i in 0..120 {
            for _ in 0..2 {
                meter.push(Frame {
                    at: ms(i * 50),
                    bands: [i as f32 / 120.; BANDS],
                });
            }
        }
        assert_eq!(meter.frames.len(), 64);
        assert_eq!(meter.closest(ms(5568)).unwrap().at, ms(5550));
        assert!(meter.closest(ms(0)).is_none());
        assert!(meter.closest(ms(6400)).is_none());
        meter.push(Frame {
            at: ms(20),
            bands: [0.; BANDS],
        });
        assert_eq!(meter.frames.len(), 1);
        assert!(meter.closest(ms(5568)).is_none());
        assert_eq!(meter.closest(ms(0)).unwrap().at, ms(20));
        meter.reset();
        assert!(meter.closest(ms(0)).is_none());
    }

    #[test]
    fn catalog_continuation_analyzes_only_known_audio_layouts() {
        let source = PlaybackSource::new(
            url::Url::parse("https://example.invalid/audio").unwrap(),
        )
        .with_audio_only(true)
        .with_listening(crate::contract::MusicGain::Off, Some([1, 2, 3]));
        assert_eq!(layout(&source), None);
        for (channels, rate) in
            [(6, 48_000), (0, 44_100), (2, 0), (2, u32::MAX)]
        {
            assert!(
                layout(
                    &source.clone().with_music_format(Some((channels, rate)))
                )
                .is_none()
            );
        }
        let source = source.with_music_format(Some((1, 8_000)));
        let spec = graph(layout(&source).unwrap());
        assert!(spec.contains("bandpass=f=3440:"));
        assert!(spec.contains(
            "aformat=sample_fmts=dbl:channel_layouts=mono,asetnsamples"
        ));
        assert!(spec.ends_with("pan=mono|c0=c0"));
        let stereo = graph((2, 48_000));
        assert!(stereo.contains(
            "aformat=sample_fmts=dbl:channel_layouts=stereo,asetnsamples"
        ));
        assert!(stereo.ends_with("pan=stereo|c0=c0|c1=c1"));
        assert_eq!(layout(&source.with_audio_only(false)), None);
    }
}
