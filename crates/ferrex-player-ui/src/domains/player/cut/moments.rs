//! Only frames this decoder actually showed. Keep a bounded set of distinct
//! shots across the viewing, plus one candidate awaiting proof of playback.
use ferrex_player_playback::{
    contract::{EventSequence, PlaybackSnapshot, TrackPreferenceIntent},
    story::ExchangeWindow,
};
use iced::widget::image::Handle;
use std::time::{Duration, Instant};

const CAPACITY: usize = 6;
const MAX_REPLAY: Duration = Duration::from_secs(6);
const MIN_REPLAY: Duration = Duration::from_secs(2);

pub(super) struct Moment {
    pub image: Handle,
    pub start: Duration,
    pub end: Duration,
    signature: Signature,
}

impl Moment {
    #[cfg(test)]
    pub(super) fn for_test(image: Handle, seconds: u64) -> Self {
        Self {
            image,
            start: Duration::from_secs(seconds),
            end: Duration::from_secs(seconds + 5),
            signature: Signature {
                grid: [0; 144],
                detail: 10.,
            },
        }
    }
    pub fn length(&self) -> Duration {
        self.end - self.start
    }
}

enum Capture {
    Still(Duration),
    Verify(Duration),
    Pause {
        at: Duration,
        start: Duration,
        end: Duration,
    },
}

// Deliberately soft pictures can stay below the usual contrast threshold
// for the entire film. Require a run of them before lowering it. Neither
// a single fade nor repeated checks of the same shot should move the median.
#[derive(Default)]
struct Detail {
    samples: [f32; 9],
    next: usize,
    count: usize,
}

impl Detail {
    fn observe(&mut self, value: f32) {
        self.samples[self.next] = value;
        self.next = (self.next + 1) % self.samples.len();
        self.count = (self.count + 1).min(self.samples.len());
    }

    fn minimum(&self) -> f32 {
        if self.count < 3 {
            return 3.;
        }
        let mut values = self.samples;
        values[..self.count].sort_unstable_by(f32::total_cmp);
        (values[self.count / 2] * 0.6).clamp(1.2, 3.)
    }
}

#[derive(Default)]
pub(super) struct Reel {
    detail: Detail,
    pub pictures: Vec<Moment>,
    pub(super) tracks: Option<TrackPreferenceIntent>,
    window: ExchangeWindow,
    focus_after: Option<EventSequence>,
    pending: Option<(u64, Capture)>,
    can_pause: Option<EventSequence>,
    verify_after: Option<Duration>,
    steady: bool,
    candidate: Option<Moment>,
    last_request: Option<Duration>,
}

impl Reel {
    // mpv clears the track list when the file closes. Keep the actual
    // selections, including automatic choices, while we can still see them.
    // Prefer a matching track id for this same file. A converted presentation
    // can have different ids, so carry the language and subtitle switch too.
    pub(super) fn remember_tracks(&mut self, s: &PlaybackSnapshot) {
        use ferrex_core::api::types::playback_defaults::SubtitleMode;
        use ferrex_presentation::track_selection::normalize_language_tag;
        let catalog = &s.tracks;
        if !(s.is_playing() || s.is_paused())
            || catalog.audio.is_empty() && catalog.subtitles.is_empty()
            || self.tracks.as_ref().is_some_and(|t| {
                t.local_target == Some(s.target)
                    && t.local_audio_id == catalog.selected_audio
                    && t.local_subtitle_id == catalog.selected_subtitle
            })
        {
            return;
        }
        let language = |value: &str| {
            normalize_language_tag(value).filter(|name| name.len() <= 32)
        };
        self.tracks = Some(TrackPreferenceIntent {
            local_target: Some(s.target),
            local_audio_id: catalog.selected_audio.clone(),
            local_subtitle_id: catalog.selected_subtitle.clone(),
            audio_language: catalog
                .audio
                .iter()
                .find(|t| Some(&t.id) == catalog.selected_audio.as_ref())
                .and_then(|t| t.language.as_deref())
                .and_then(language),
            subtitle_language: catalog
                .subtitles
                .iter()
                .find(|t| Some(&t.id) == catalog.selected_subtitle.as_ref())
                .and_then(|t| t.language.as_deref())
                .and_then(language),
            subtitle_mode: if catalog.selected_subtitle.is_some() {
                SubtitleMode::On
            } else {
                SubtitleMode::Off
            },
        });
    }

    pub fn visibility_changed(&mut self, snapshot: Option<&PlaybackSnapshot>) {
        self.interrupt();
        self.focus_after = snapshot.and_then(|s| s.last_position_sequence);
    }

    pub fn interrupt(&mut self) {
        self.commit();
        self.window = ExchangeWindow::default();
        self.can_pause = None;
        self.pending = None;
        self.last_request = None;
    }

    pub fn finish(mut self) -> Vec<Moment> {
        self.interrupt();
        // Give the final shot first refusal. This also handles short
        // viewings that never filled the six slots and repeated cutaways.
        let mut kept: Vec<Moment> = Vec::with_capacity(self.pictures.len());
        for shot in self.pictures.into_iter().rev() {
            if !kept.iter().any(|later| {
                shot.end > later.start
                    || shot.signature.delta(&later.signature) < 8.
            }) {
                kept.push(shot);
            }
        }
        kept.reverse();
        kept
    }

    // On outputs where a live copy would hold up playback, a deliberate
    // pause is another chance. Only use a still at the exact end of a run
    // we witnessed. A seek, new file, background or clock change voids it.
    fn paused(&mut self, s: &PlaybackSnapshot, tag: u64) -> bool {
        if let Some((_, Capture::Pause { at, .. })) = &self.pending {
            if *at != s.position || self.can_pause != s.last_position_sequence {
                self.interrupt();
            }
            return false;
        }
        let allowed = self
            .can_pause
            .take()
            .is_some_and(|seq| Some(seq) == s.last_position_sequence);
        let run = self.window.at(s.position.as_millis() as u64);
        self.interrupt();
        let Some(run) = run.filter(|_| allowed && !s.buffer.buffering) else {
            return false;
        };
        let end = Duration::from_millis(run.end_ms);
        let start = Duration::from_millis(run.start_ms)
            .max(end.saturating_sub(MAX_REPLAY));
        if end.saturating_sub(start) < MIN_REPLAY
            || self
                .pictures
                .iter()
                .any(|p| p.end.abs_diff(end) < MAX_REPLAY)
        {
            return false;
        }
        self.can_pause = s.last_position_sequence;
        self.pending = Some((
            tag,
            Capture::Pause {
                at: s.position,
                start,
                end,
            },
        ));
        true
    }

    /// An image alone proves no interval. Extend only through positions from
    /// the very same uninterrupted run. Never infer a tail from duration or EOF.
    pub fn observe(
        &mut self,
        s: &PlaybackSnapshot,
        now: Instant,
        tag: u64,
    ) -> bool {
        if let Some(after) = self.focus_after {
            // A focus event can redraw the last position from the background.
            if s.last_position_sequence.is_none_or(|seq| seq <= after) {
                return false;
            }
            self.focus_after = None;
        }
        if s.is_paused() {
            return self.paused(s, tag);
        }
        self.can_pause = None;
        self.window.observe(s, now);
        let Some(range) = self
            .window
            .at(s.position.as_millis() as u64)
            .filter(|_| s.is_playing())
        else {
            self.commit();
            self.pending = None;
            self.last_request = None;
            return false;
        };
        let position = Duration::from_millis(range.end_ms);
        let start = Duration::from_millis(range.start_ms);
        let credits = s
            .chapters
            .iter()
            .rev()
            .find(|c| c.start <= position)
            .filter(|c| c.end.is_none_or(|end| position < end))
            .and_then(|c| c.title.as_deref())
            .is_some_and(|t| {
                [
                    "credits",
                    "end credits",
                    "closing credits",
                    "rolling credits",
                ]
                .iter()
                .any(|label| t.trim().eq_ignore_ascii_case(label))
            });
        if credits {
            self.interrupt();
            return false;
        }
        self.can_pause = s.last_position_sequence;
        if let Some(candidate) = &mut self.candidate {
            if candidate.start < start || position < candidate.end {
                self.interrupt();
                return false;
            }
            candidate.end = position.min(candidate.start + MAX_REPLAY);
            // A shot can be clear for half a second and cut away by the
            // next second. Measure from the reply so a slow copy cannot
            // immediately verify itself. The replay still needs two full
            // seconds of continuous viewing.
            if self.verify_after.is_some_and(|sample| {
                position.saturating_sub(sample) >= Duration::from_millis(500)
            }) {
                self.verify_after = None;
                self.pending = Some((tag, Capture::Verify(position)));
                return true;
            }
            if candidate.length() >= MAX_REPLAY {
                self.commit();
            }
        }
        // A failed native read may complete without a picture. The session
        // limits requests in flight, so never wait on the previous tag.
        let cadence = if s.duration.is_some_and(|d| {
            d.saturating_sub(position) <= Duration::from_secs(180)
        }) {
            MAX_REPLAY
        } else {
            Duration::from_secs(12)
        };
        if self
            .last_request
            .is_some_and(|at| position.saturating_sub(at) < cadence)
        {
            return false;
        }
        self.last_request = Some(position);
        self.pending = Some((tag, Capture::Still(position)));
        true
    }

    pub fn unavailable(&mut self) {
        self.pending = None;
    }

    pub fn accept(
        &mut self,
        (tag, width, height, pixels): (u64, u32, u32, Vec<u8>),
        at: Duration,
    ) {
        let Some((_, capture)) =
            self.pending.take_if(|(wanted, _)| *wanted == tag)
        else {
            return;
        };
        // A late native callback must not label a later scene with the
        // request's earlier time. There will be another sample.
        let then = match capture {
            Capture::Still(then) | Capture::Verify(then) => then,
            Capture::Pause { at: expected, .. } => {
                self.can_pause = None;
                if expected != at {
                    return;
                }
                expected
            }
        };
        if at < then || at - then > Duration::from_millis(750) {
            return;
        }
        let Some(signature) = Signature::read(width, height, &pixels) else {
            return;
        };
        if matches!(capture, Capture::Still(_)) {
            self.detail.observe(signature.detail);
        }
        if signature.detail <= self.detail.minimum() {
            return;
        }
        if let Capture::Pause { start, end, .. } = capture {
            self.steady = true;
            self.candidate = Some(Moment {
                start,
                end,
                signature,
                image: Handle::from_rgba(width, height, pixels),
            });
            self.commit();
            return;
        }
        if matches!(capture, Capture::Verify(_)) {
            let Some(previous) = &self.candidate else {
                return;
            };
            self.steady = previous.signature.delta(&signature) < 24.;
            // If we just crossed a cut, this frame may open the last shot.
            // Give it one check of its own within the same sampling period.
            // A rapid montage must never turn into continuous capture.
            if self.steady || Some(previous.start) != self.last_request {
                return;
            }
        }
        let start = then;
        self.commit();
        self.verify_after = Some(at);
        self.steady = false;
        self.candidate = Some(Moment {
            start,
            end: start,
            signature,
            image: Handle::from_rgba(width, height, pixels),
        });
    }

    fn commit(&mut self) {
        self.verify_after = None;
        let Some(pick) = self
            .candidate
            .take()
            .filter(|p| self.steady && p.length() >= MIN_REPLAY)
        else {
            return;
        };
        // On a seek back, an already-seen shot is still eligible. Order by
        // film time so Earlier and Later always go in the named direction.
        self.pictures
            .retain(|p| p.start.abs_diff(pick.start) >= MIN_REPLAY);
        let index = self.pictures.partition_point(|p| p.start < pick.start);
        self.pictures.insert(index, pick);
        let n = self.pictures.len();
        if n <= CAPACITY {
            return;
        }
        // Preserve the first and last picture. Choose among the middle ones
        // by spacing, visual difference and definition, in a fixed RAM budget.
        let span =
            (self.pictures[n - 1].start - self.pictures[0].start).as_secs_f32();
        let mut weakest = None;
        for i in 1..n - 1 {
            let p = &self.pictures[i];
            let mut seconds = span;
            let mut difference = 255.0_f32;
            // The moving last picture has a guaranteed slot. Including it
            // here would evict every new sample throughout a long film.
            for (j, other) in self.pictures[..n - 1].iter().enumerate() {
                if i == j {
                    continue;
                }
                seconds =
                    seconds.min(p.start.abs_diff(other.start).as_secs_f32());
                difference =
                    difference.min(p.signature.delta(&other.signature));
            }
            if seconds < (span * 0.053).max(6.) || difference < 8. {
                self.pictures.remove(i);
                return;
            }
            let score = 0.48 * (difference / 54.).min(1.)
                + 0.38 * (seconds / (span * 0.2)).min(1.)
                + 0.14 * (p.signature.detail / 14.).min(1.);
            if weakest.is_none_or(|(_, low)| score < low) {
                weakest = Some((i, score));
            }
        }
        if let Some((index, _)) = weakest {
            self.pictures.remove(index);
        }
    }
}

struct Signature {
    grid: [u8; 8 * 6 * 3],
    detail: f32,
}

// An outline can be sharp even when the two colors have identical green
// values. Retain that detail in highly saturated and animated scenes.
fn contrast(a: [u8; 3], b: [u8; 3]) -> u32 {
    u32::from(
        a[0].abs_diff(b[0])
            .max(a[1].abs_diff(b[1]))
            .max(a[2].abs_diff(b[2])),
    )
}

impl Signature {
    fn delta(&self, other: &Self) -> f32 {
        let total: u32 = self
            .grid
            .iter()
            .zip(other.grid)
            .map(|(a, b)| u32::from(a.abs_diff(b)))
            .sum();
        total as f32 / self.grid.len() as f32
    }

    // The 96 × 72 probe deliberately sees the edges, to reject centered
    // credits on black. Only this comparison is coarse. Display the original.
    fn read(w: u32, h: u32, pixels: &[u8]) -> Option<Self> {
        if !valid(w, h, pixels) {
            return None;
        }
        let mut cells = [0_u32; 8 * 6 * 3];
        let mut bright = 0;
        let mut edge = 0;
        // A close-up can fill the center and leave every edge dark.
        // Count 3 × 3 patches of midtones. Narrow lettering on black
        // rarely fills such a patch even when it reaches the edges.
        let mut heights = [0_u8; 96];
        let mut patches = 0;
        let mut detail = 0_u32;
        let mut previous = [[0_u8; 3]; 96];
        for y in 0..72 {
            let mut left = [0_u8; 3];
            let mut across = 0;
            for x in 0..96 {
                let i = (4 * ((y * h / 72) * w + x * w / 96)) as usize;
                let j = (3 * ((y / 12) * 8 + x / 12)) as usize;
                for c in 0..3 {
                    cells[j + c] += u32::from(pixels[i + c]);
                }
                let color = [pixels[i], pixels[i + 1], pixels[i + 2]];
                let light = luma(&pixels[i..]);
                let height = &mut heights[x as usize];
                *height = if (42..225).contains(&light) {
                    *height + 1
                } else {
                    0
                };
                across = if *height >= 3 { across + 1 } else { 0 };
                if across >= 3 {
                    patches += 1;
                }
                if light > 26 {
                    bright += 1;
                    if !(19..77).contains(&x) || !(14..58).contains(&y) {
                        edge += 1;
                    }
                }
                let above = &mut previous[x as usize];
                if x > 0 && y > 0 {
                    detail += contrast(color, left) + contrast(color, *above);
                }
                left = color;
                *above = color;
            }
        }
        let detail = detail as f32 / (2. * 96. * 72.);
        (bright * 100 > 96 * 72 * 14
            && (patches * 25 > 96 * 72
                || (bright * 3 > 96 * 72 && edge * 100 > 96 * 72 * 6))
            && detail > 1.2)
            .then(|| Self {
                grid: cells.map(|v| (v / 144) as u8),
                detail,
            })
    }
}

fn valid(w: u32, h: u32, pixels: &[u8]) -> bool {
    w > 0
        && h > 0
        && w <= 960
        && h <= 540
        && pixels.len() == (w * h * 4) as usize
}

fn luma(pixel: &[u8]) -> u32 {
    (u32::from(pixel[0]) + 2 * u32::from(pixel[1]) + u32::from(pixel[2])) / 4
}

/// The other side has no selection process. Show this exact paused frame or
/// its episode number, even when a better-looking picture is just ahead.
pub(super) fn still(
    (_, w, h, pixels): (u64, u32, u32, Vec<u8>),
) -> Option<Handle> {
    if !valid(w, h, &pixels) {
        return None;
    }
    let lit = (0..40)
        .flat_map(|y| (0..64).map(move |x| (x, y)))
        .filter(|(x, y)| {
            luma(&pixels[(4 * ((y * h / 40) * w + x * w / 64)) as usize..])
                >= 42
        })
        .count();
    (lit * 100 >= 2 * 64 * 40).then(|| Handle::from_rgba(w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_playback::contract::{
        PlaybackCapabilities, PlaybackEvent, PlaybackEventEnvelope,
        PlaybackState, PlaybackTarget, SessionGeneration, reduce_event,
    };

    fn emit(s: &mut PlaybackSnapshot, event: PlaybackEvent) {
        let generation = s.generation;
        let sequence = s
            .last_sequence
            .map_or(EventSequence::FIRST, |v| v.next().unwrap());
        reduce_event(
            s,
            PlaybackEventEnvelope {
                generation,
                sequence,
                event,
            },
        );
    }

    fn ready() -> PlaybackSnapshot {
        let mut s = PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        );
        s.duration = Some(Duration::from_secs(180));
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        s
    }

    #[test]
    fn replay_keeps_the_tracks_heard_before_the_decoder_cleared_its_list() {
        use ferrex_core::api::types::playback_defaults::SubtitleMode;
        use ferrex_player_playback::contract::{
            SubtitleKind, SubtitleTrack, TrackId,
        };
        let mut reel = Reel::default();
        let mut s = ready();
        let id = TrackId::new("es");
        s.tracks.subtitles.push(SubtitleTrack {
            id: id.clone(),
            language: Some("es".into()),
            title: None,
            codec: None,
            kind: SubtitleKind::Text,
            hearing_impaired: false,
            playable: true,
            is_default: false,
            is_forced: false,
            is_external: false,
        });
        s.tracks.selected_subtitle = Some(id.clone());
        reel.remember_tracks(&s);
        let chosen = reel.tracks.as_ref().unwrap();
        assert_eq!(chosen.local_target, Some(s.target));
        assert_eq!(chosen.local_subtitle_id.as_ref(), Some(&id));
        assert_eq!(chosen.subtitle_language.as_deref(), Some("es"));
        assert_eq!(chosen.subtitle_mode, SubtitleMode::On);
        s.tracks.selected_subtitle = None;
        reel.remember_tracks(&s);
        s.tracks.subtitles.clear();
        s.state = PlaybackState::Ended;
        reel.remember_tracks(&s);
        let tracks = reel.tracks.unwrap();
        assert_eq!(tracks.subtitle_mode, SubtitleMode::Off);
        assert!(
            tracks.local_subtitle_id.is_none()
                && tracks.subtitle_language.is_none()
        );
    }

    fn frame(tag: u64, bias: u8) -> (u64, u32, u32, Vec<u8>) {
        let pixels = (0..96 * 72)
            .flat_map(|i| {
                [bias, bias.saturating_add((i % 4 * 20) as u8), bias, 255]
            })
            .collect();
        (tag, 96, 72, pixels)
    }

    fn tick(
        s: &mut PlaybackSnapshot,
        reel: &mut Reel,
        now: Instant,
        second: u64,
        tag: u64,
    ) {
        emit(
            s,
            PlaybackEvent::PositionChanged(Duration::from_secs(second)),
        );
        if reel.observe(s, now, tag) {
            reel.accept(frame(tag, (second * 3 % 202) as u8 + 30), s.position);
        }
    }

    #[test]
    fn a_pause_can_supply_a_missing_still_but_never_invent_an_interval() {
        for changed in [false, true] {
            let mut s = ready();
            let mut reel = Reel::default();
            let now = Instant::now();
            for i in 0..=8 {
                let time = Duration::from_secs(i);
                emit(&mut s, PlaybackEvent::PositionChanged(time));
                if reel.observe(&s, now + time, i) {
                    reel.unavailable();
                }
            }
            if changed {
                emit(
                    &mut s,
                    PlaybackEvent::SeekCompleted {
                        position: Duration::from_secs(8),
                    },
                );
            }
            emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Paused));
            assert_eq!(reel.observe(&s, now + s.position, 9), !changed);
            assert!(!reel.observe(&s, now + s.position, 10));
            reel.accept(frame(9, 60), s.position);
            assert!(!reel.observe(&s, now + s.position, 11));
            let kept = reel.finish();
            if changed {
                assert!(kept.is_empty());
            } else {
                assert_eq!(kept.len(), 1);
                assert_eq!(kept[0].start.as_secs(), 2);
                assert_eq!(kept[0].end.as_secs(), 8);
            }
        }
    }

    #[test]
    fn refocus_discards_pending_images_and_waits_for_a_new_position() {
        let mut s = ready();
        let mut reel = Reel::default();
        let now = Instant::now();
        for i in 0..=1 {
            emit(
                &mut s,
                PlaybackEvent::PositionChanged(Duration::from_secs(i)),
            );
            assert_eq!(
                reel.observe(&s, now + Duration::from_secs(i), i),
                i == 1
            );
        }
        reel.visibility_changed(Some(&s));
        reel.accept(frame(1, 70), s.position);
        assert!(reel.candidate.is_none());
        assert!(!reel.observe(&s, now + Duration::from_secs(1), 2));
        for i in 2..=6 {
            tick(&mut s, &mut reel, now + Duration::from_secs(i), i, i);
        }
        let kept = reel.finish();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].start, Duration::from_secs(3));
    }

    #[test]
    fn a_short_shot_gets_a_second_look_without_shortening_the_viewed_run() {
        for delay in [0, 500] {
            for end in [2_250, 2_500] {
                let mut s = ready();
                let mut reel = Reel::default();
                let now = Instant::now();
                let mut samples = Vec::new();
                for ms in (0..=end).step_by(250) {
                    let at = Duration::from_millis(ms);
                    emit(&mut s, PlaybackEvent::PositionChanged(at));
                    if delay > 0 && ms == 500 + delay {
                        reel.accept(frame(500, 55), at);
                    }
                    if reel.observe(&s, now + at, ms) {
                        samples.push(ms);
                        if ms != 500 || delay == 0 {
                            // The shot cuts away just after its first half
                            // second. Both reads must show the same scene.
                            let same = ms <= 1_000 + delay;
                            reel.accept(
                                frame(ms, if same { 55 } else { 140 }),
                                at,
                            );
                        }
                    }
                }
                assert_eq!(samples, [500, 1_000 + delay]);
                let pictures = reel.finish();
                assert_eq!(pictures.len(), usize::from(end == 2_500));
                if let Some(shot) = pictures.first() {
                    assert_eq!(shot.start, Duration::from_millis(500));
                    assert_eq!(shot.length(), MIN_REPLAY);
                }
            }
        }
    }

    #[test]
    fn a_cut_can_open_the_last_shot_but_a_montage_cannot_force_more_reads() {
        for settles in [true, false] {
            let mut s = ready();
            let mut reel = Reel::default();
            let now = Instant::now();
            let mut samples = Vec::new();
            for i in 0..=5 {
                let at = Duration::from_secs(i);
                emit(&mut s, PlaybackEvent::PositionChanged(at));
                if reel.observe(&s, now + at, i) {
                    samples.push(i);
                    let bias =
                        if i == 2 || settles && i > 2 { 130 } else { 45 };
                    reel.accept(frame(i, bias), at);
                }
            }
            assert_eq!(samples, [1, 2, 3]);
            let kept = reel.finish();
            if settles {
                assert_eq!(kept.len(), 1);
                assert_eq!(
                    (kept[0].start.as_secs(), kept[0].end.as_secs()),
                    (2, 5)
                );
            } else {
                assert!(kept.is_empty());
            }
        }
    }

    #[test]
    fn skip_gaps_even_when_the_seek_finished_between_two_polls() {
        let mut s = ready();
        let mut reel = Reel::default();
        let start = Instant::now();
        for second in 0..=3 {
            tick(
                &mut s,
                &mut reel,
                start + Duration::from_secs(second),
                second,
                second,
            );
        }
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Seeking));
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for second in 4..=15 {
            tick(
                &mut s,
                &mut reel,
                start + Duration::from_secs(second),
                second + 55,
                second,
            );
        }
        reel.interrupt();
        let pictures = reel.finish();
        assert!(pictures.len() >= 2);
        assert!(
            pictures
                .iter()
                .all(|p| p.end.as_secs() <= 3 || p.start.as_secs() >= 59)
        );
        let first = &pictures[0];
        assert_eq!((first.start.as_secs(), first.end.as_secs()), (1, 3));
        let last = pictures.last().unwrap();
        assert!(last.start.as_secs() >= 59 && last.end.as_secs() <= 70);
        assert!(pictures.iter().all(|p| p.length() <= MAX_REPLAY));
    }

    #[test]
    fn late_frames_and_unconfirmed_tail_are_not_replayable() {
        let mut s = ready();
        let mut reel = Reel::default();
        let now = Instant::now();
        for i in 0..=1 {
            emit(
                &mut s,
                PlaybackEvent::PositionChanged(Duration::from_secs(i)),
            );
            assert_eq!(
                reel.observe(&s, now + Duration::from_secs(i), i),
                i == 1
            );
        }
        reel.accept(frame(0, 60), s.position);
        assert!(reel.candidate.is_none());
        reel.accept(frame(1, 70), s.position + Duration::from_secs(2));
        assert!(reel.candidate.is_none());
        reel.interrupt();
        reel.accept(frame(1, 70), s.position);
        assert!(reel.candidate.is_none());
        for i in 2..=4 {
            tick(&mut s, &mut reel, now + Duration::from_secs(i), i, i);
        }
        s.buffer.buffering = true;
        tick(&mut s, &mut reel, now + Duration::from_secs(5), 5, 5);
        reel.interrupt();
        assert!(reel.pictures.is_empty());
    }

    #[test]
    fn a_dark_close_up_has_contiguous_shading_unlike_lines_of_credits() {
        let mut pixels = [10, 10, 10, 255].repeat(96 * 72);
        for y in 19..53 {
            for x in 30..66 {
                let i = (x + y * 96) * 4;
                let shade = if (x / 2 + y / 3) % 2 == 0 { 74 } else { 166 };
                pixels[i..i + 3].fill(shade);
            }
        }
        assert!(Signature::read(96, 72, &pixels).is_some());
        for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
            px[..3].fill(if i / 96 % 6 < 2 && (10..86).contains(&(i % 96)) {
                192
            } else {
                10
            });
        }
        assert!(Signature::read(96, 72, &pixels).is_none());
    }

    #[test]
    fn a_single_fade_cannot_set_the_standard_for_a_soft_film() {
        let mut detail = Detail::default();
        detail.observe(2.);
        assert_eq!(detail.minimum(), 3.);
        detail.observe(2.);
        detail.observe(2.);
        assert_eq!(detail.minimum(), 1.2);
        for _ in 0..10 {
            detail.observe(8.);
        }
        detail.observe(1.5);
        assert_eq!(detail.minimum(), 3.);
    }

    #[test]
    fn a_colored_outline_counts_but_a_solid_fill_does_not() {
        let mut pixels = [66, 39, 120, 255].repeat(96 * 72);
        assert!(Signature::read(96, 72, &pixels).is_none());
        for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
            if (i / 12) % 2 == 0 {
                px[0] = 234;
            }
        }
        assert!(Signature::read(96, 72, &pixels).is_some());
    }

    #[test]
    fn never_seek_for_a_better_right_picture_or_fill_the_left_with_blank_cards()
    {
        let mut black = frame(1, 0);
        black.3.fill(0);
        assert!(still(black.clone()).is_none());
        assert!(Signature::read(96, 72, &black.3).is_none());
        for x in 27..68 {
            for y in 32..40 {
                let index = (x + 96 * y) * 4;
                black.3[index..index + 3].fill(240);
            }
        }
        assert!(Signature::read(96, 72, &black.3).is_none());
        assert!(still(black).is_some());
        assert!(still((1, u32::MAX, 1, vec![])).is_none());
    }

    #[test]
    fn a_whole_viewing_has_two_bookends_and_a_fixed_memory_budget() {
        let mut reel = Reel::default();
        let mut s = ready();
        let start = Instant::now();
        for i in 0..=180 {
            tick(&mut s, &mut reel, start + Duration::from_secs(i), i, i);
            assert!(reel.pictures.len() <= CAPACITY);
        }
        reel.interrupt();
        assert_eq!(reel.pictures.len(), CAPACITY);
        assert!(reel.pictures[4].start.as_secs() > 55);
        assert_eq!(reel.pictures[0].start.as_secs(), 1);
        assert_eq!(reel.pictures.last().unwrap().start.as_secs(), 175);
        assert!(
            reel.pictures
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start)
        );
    }
}
