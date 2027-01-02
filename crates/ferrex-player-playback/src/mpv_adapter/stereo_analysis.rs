//! Reads the samples that are heard now from Ferrex's own libmpv.
//!
//! Its patch 0004 keeps a copy of the queued sound while this is on. Playback
//! never waits for it. Any other libmpv does not know the property, and then
//! there is no analysis. The sound is the same either way.
use super::*;
use crate::contract::{StereoAnalyzer, StereoSpectrum};
use std::time::Instant;

const SWITCH: &str = "ferrex-audio-tap";
const WINDOW: &str = "ferrex-audio-tap-window";
/// Older levels belong to a place that has passed.
const FRESH: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(super) struct StereoAnalysis {
    on: bool,
    /// Unknown until mpv has answered.
    supported: Option<bool>,
    probe: Option<MpvRequestId>,
    pending: Option<MpvRequestId>,
    analyzer: StereoAnalyzer,
    latest: Option<(Instant, StereoSpectrum)>,
}

impl StereoAnalysis {
    /// Forget the levels, and an answer that is still on its way.
    pub(super) fn reset(&mut self) {
        self.pending = None;
        self.latest = None;
    }

    pub(super) fn reply(&mut self, reply: &MpvAsyncReply, now: Instant) {
        if self.probe == Some(reply.id) {
            self.probe = None;
            self.supported = Some(reply.result.is_ok());
        }
        if self.pending != Some(reply.id) {
            return;
        }
        self.pending = None;
        let before = self.latest.take();
        let elapsed = before.map_or(Duration::ZERO, |(then, _)| now - then);
        let node = reply.result.as_ref().ok().and_then(Option::as_ref);
        self.latest = node.and_then(window).and_then(|window| {
            let elapsed = elapsed.max(Duration::from_millis(16));
            let levels = self.analyzer.analyze(
                window.epoch,
                window.at,
                window.rate,
                &window.frames,
                elapsed,
            )?;
            Some((now, levels))
        });
    }
}

struct Window {
    epoch: i64,
    at: Duration,
    rate: u32,
    frames: Vec<[f32; 2]>,
}

fn window(node: &MpvNode) -> Option<Window> {
    let fields = node_map(node)?;
    let Some(MpvNode::Bytes(bytes)) = map_value(fields, "stereo") else {
        return None;
    };
    let at = map_f64(fields, "pts")?.max(0.);
    let sample = |b: &[u8]| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
    Some(Window {
        epoch: map_i64(fields, "epoch")?,
        at: Duration::try_from_secs_f64(at).ok()?,
        rate: map_i64(fields, "samplerate")?.try_into().ok()?,
        frames: bytes
            .chunks_exact(8)
            .map(|b| [sample(&b[..4]), sample(&b[4..])])
            .collect(),
    })
}

impl MpvPlaybackAdapter {
    /// Ask once whether this libmpv can do it.
    pub(super) fn probe_stereo_analysis(
        &mut self,
    ) -> Result<(), PlaybackError> {
        let request =
            self.worker()?.get_property_async(SWITCH, MpvFormat::Flag);
        let id = self.track_request(request, PendingAction::StereoAnalysis)?;
        self.stereo.probe = Some(id);
        Ok(())
    }

    pub(crate) fn stereo_analysis_supported(&self) -> Option<bool> {
        if !self.snapshot.target.is_audio_only() {
            return Some(false);
        }
        self.stereo.supported
    }

    pub(crate) fn set_stereo_analysis(
        &mut self,
        on: bool,
    ) -> Result<(), PlaybackError> {
        if on && self.stereo_analysis_supported() == Some(false) {
            return Err(unsupported_mpv_extension(
                "This player cannot analyze the two sides of the sound.",
            ));
        }
        if on == self.stereo.on {
            return Ok(());
        }
        let request =
            self.worker()?.set_property_async(SWITCH, MpvNode::Bool(on));
        self.track_request(request, PendingAction::StereoAnalysis)?;
        self.stereo.on = on;
        self.stereo.reset();
        Ok(())
    }

    /// The newest levels, if they are of now. Also asks for the next ones, at
    /// most one request at a time.
    pub(crate) fn stereo_spectrum(&mut self) -> Option<StereoSpectrum> {
        if !self.stereo.on
            || self.stereo.supported != Some(true)
            || !self.snapshot.is_playing()
        {
            return None;
        }
        if self.stereo.pending.is_none()
            && let Some(worker) = self.worker.as_ref()
            && let Ok(id) = worker.get_property_async(WINDOW, MpvFormat::Node)
        {
            self.pending.insert(id, PendingAction::StereoAnalysis);
            self.stereo.pending = Some(id);
        }
        let (then, levels) = self.stereo.latest.as_ref()?;
        (then.elapsed() <= FRESH).then(|| levels.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: u64, result: Option<MpvNode>) -> MpvAsyncReply {
        MpvAsyncReply {
            id: MpvRequestId::new(id),
            kind: ferrex_player_mpv::MpvRequestKind::GetProperty,
            cancellation_requested: false,
            result: result.map(Some).ok_or(ferrex_player_mpv::MpvError {
                code: -8,
                description: "",
            }),
            received_at: std::time::Instant::now(),
        }
    }

    fn frame(epoch: i64) -> MpvNode {
        let bytes = (0..1024)
            .flat_map(|i| [(i as f32 * 0.3).sin(), 0.])
            .flat_map(f32::to_ne_bytes)
            .collect();
        MpvNode::Map(vec![
            ("epoch".into(), MpvNode::Int(epoch)),
            ("samplerate".into(), MpvNode::Int(48_000)),
            ("pts".into(), MpvNode::Double(1.5)),
            ("stereo".into(), MpvNode::Bytes(bytes)),
        ])
    }

    #[test]
    fn only_the_answer_that_is_waited_for_counts() {
        let now = Instant::now();
        let mut stereo = StereoAnalysis {
            pending: Some(MpvRequestId::new(1)),
            ..Default::default()
        };
        stereo.reply(&reply(1, Some(frame(4))), now);
        let levels = stereo.latest.as_ref().unwrap().1.clone();
        assert_eq!((levels.epoch, levels.at.as_millis()), (4, 1500));
        assert!(levels.left.iter().any(|v| *v == 1.));
        assert!(levels.right.iter().all(|v| *v == 0.));

        // A seek came while the next one was on its way.
        stereo.pending = Some(MpvRequestId::new(2));
        stereo.reset();
        stereo.reply(&reply(2, Some(frame(4))), now);
        assert!(stereo.latest.is_none());
    }

    #[test]
    fn another_libmpv_has_no_analysis() {
        let mut stereo = StereoAnalysis {
            probe: Some(MpvRequestId::new(1)),
            ..Default::default()
        };
        assert_eq!(stereo.supported, None);
        stereo.reply(&reply(1, None), Instant::now());
        assert_eq!(stereo.supported, Some(false));
    }
}
