//! A small copy of the picture on the screen, for the cut between episodes.
//!
//! It goes from mpv to its owner in memory and never touches the disk. If it
//! cannot be had there is no picture, and nothing else happens: no event, no
//! error and no line in the log.

use ferrex_player_mpv::{
    MAX_FRAME_SOURCE_BYTES, MpvFrame, MpvFrameColor, MpvFrameReply,
    MpvFrameRequest,
};

use super::*;

#[cfg(test)]
mod tests;

/// What a copy has to fit in.
const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
/// For how long after the last picture a window counts as visible. mpv waits up
/// to 200 ms for each picture that a hidden window does not take. A copy waits
/// along with it, and meanwhile nothing feeds the sound.
#[cfg(feature = "mpv-vulkan-composited")]
const VISIBLE: Duration = Duration::from_millis(250);
/// How many pixels a film may show in a second for copies to be made while it
/// plays. mpv does nothing else until it has made one, so the next picture is
/// late. In Full HD that was 2 ms, and 11 at worst. In 4K, which the processor
/// had to decode as well, it was 50, and a picture is only shown for 42.
const PIXELS_A_SECOND: f64 = 125e6;

#[derive(Debug, Default)]
pub(super) struct CutFrames {
    last_token: u64,
    asked: Option<Asked>,
    done: Option<(u64, MpvFrame)>,
    picture: Option<Picture>,
    track: Track,
    /// How many pictures the window had shown when that number last changed.
    #[cfg(feature = "mpv-vulkan-composited")]
    shown: Option<(u64, std::time::Instant)>,
    #[cfg(feature = "mpv-vulkan-composited")]
    presented: Option<Presented>,
}

#[cfg(feature = "mpv-vulkan-composited")]
#[derive(Debug)]
struct Presented {
    token: u64,
    requested: std::time::Instant,
    result: tokio::sync::oneshot::Receiver<(u32, u32, Vec<u8>)>,
}

#[cfg(feature = "mpv-vulkan-composited")]
impl CutFrames {
    fn cancel_presented(&mut self) {
        if let Some(frame) = self.presented.take() {
            self.asked.take_if(|asked| asked.token == frame.token);
        }
    }

    /// A renderer reply travels independently of the mpv worker. Collect
    /// it before draining native events, then answer only after the drain.
    /// A seek or a change of file during the copy invalidates the same
    /// token as a reply arriving through mpv's own event queue.
    pub(super) fn presented_reply(&mut self) -> Option<MpvFrameReply> {
        use tokio::sync::oneshot::error::TryRecvError;

        let capture = self.presented.as_mut()?;
        let token = capture.token;
        let frame = if capture.requested.elapsed()
            > std::time::Duration::from_millis(750)
        {
            None
        } else {
            match capture.result.try_recv() {
                Ok((width, height, rgba)) => Some(MpvFrame {
                    width,
                    height,
                    rgba,
                }),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Closed) => None,
            }
        };
        self.presented = None;
        Some(MpvFrameReply { token, frame })
    }
}

#[derive(Debug)]
struct Asked {
    token: u64,
    /// None once playback has gone elsewhere. mpv still has to answer, but
    /// nobody can say what the picture shows.
    tag: Option<u64>,
}

/// A picture that mpv can copy the way it looks on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Picture {
    pixels: i64,
    #[cfg(feature = "mpv-vulkan-composited")]
    display: (i64, i64),
    /// It is still on the graphics card. To fetch it takes mpv about as long as
    /// to convert it.
    remote: bool,
    color: MpvFrameColor,
}

/// What mpv's list of tracks says about the picture.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Track {
    dolby_vision_profile: Option<i64>,
    /// How many pictures there are in a second.
    rate: Option<f64>,
}

impl Picture {
    /// mpv makes the copy from what its output is given, without the renderer
    /// that draws the film from the same. The copy of a picture that has yet to
    /// be turned lies on its side, and what should be cut off is squeezed in.
    fn new(fields: &[(String, MpvNode)]) -> Option<Self> {
        let number = |key| map_i64(fields, key);
        let (width, height) = (number("w")?, number("h")?);
        let whole = ["crop-x", "crop-y", "crop-w", "crop-h"]
            .map(number)
            .into_iter()
            .zip([0, 0, width, height])
            .all(|(cut, all)| cut.is_none_or(|cut| cut == all));
        let upright = number("rotate").is_none_or(|turned| turned == 0);
        let display = (number("dw")?, number("dh")?);
        if width <= 0 || height <= 0 || display.0 <= 0 || display.1 <= 0 {
            return None;
        }
        let pixels = display.0.checked_mul(display.1)?;
        let bytes = usize::try_from(pixels.checked_mul(4)?).ok()?;
        let named = |key, name| map_str(fields, key) == Some(name);
        (whole && upright && bytes <= MAX_FRAME_SOURCE_BYTES).then(|| Self {
            pixels,
            #[cfg(feature = "mpv-vulkan-composited")]
            display,
            remote: map_value(fields, "hw-pixelformat").is_some(),
            color: if named("colormatrix", "dolbyvision") {
                MpvFrameColor::DolbyVision
            } else if named("gamma", "pq") {
                MpvFrameColor::Hdr10
            } else if named("primaries", "bt.2020") {
                MpvFrameColor::Wide
            } else {
                MpvFrameColor::Sdr
            },
        })
    }
}

impl CutFrames {
    /// None while mpv has yet to answer, even if the answer will not be used.
    fn ask(&mut self, tag: u64) -> Option<MpvFrameRequest> {
        let color = self.picture?.color;
        if self.asked.is_some() {
            return None;
        }
        self.last_token += 1;
        self.asked = Some(Asked {
            token: self.last_token,
            tag: Some(tag),
        });
        Some(MpvFrameRequest {
            token: self.last_token,
            max_width: WIDTH,
            max_height: HEIGHT,
            color,
        })
    }

    pub(super) fn answer(&mut self, reply: MpvFrameReply) {
        let asked = self.asked.take_if(|asked| asked.token == reply.token);
        let tag = asked.and_then(|asked| asked.tag);
        if let Some(done) = tag.zip(reply.frame) {
            self.done = Some(done);
        }
    }

    /// Playback goes elsewhere, and a copy that is still to come may be of
    /// either place.
    pub(super) fn interrupt(&mut self) {
        #[cfg(feature = "mpv-vulkan-composited")]
        self.cancel_presented();
        if let Some(asked) = &mut self.asked {
            asked.tag = None;
        }
    }

    /// Playback goes on with something else.
    pub(super) fn forget(&mut self) {
        self.interrupt();
        self.done = None;
    }

    /// The end of a file is no reason to drop a copy. Until the next one starts
    /// mpv has only its last picture, or none.
    pub(super) fn follow(&mut self, event: &MpvEvent) {
        match event {
            MpvEvent::StartFile { .. } => self.forget(),
            MpvEvent::Seek | MpvEvent::VideoReconfigured => self.interrupt(),
            _ => {}
        }
    }

    pub(super) fn note_property(&mut self, change: &MpvPropertyChange) {
        let value = change.value.as_ref();
        match change.name.as_str() {
            "video-out-params" => {
                let next = value.and_then(node_map).and_then(Picture::new);
                if next != self.picture {
                    self.interrupt();
                    self.picture = next;
                }
            }
            "track-list" => self.track = Track::shown(value),
            _ => {}
        }
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    pub(super) fn note_shown(&mut self, shown: u64, now: std::time::Instant) {
        if self.shown.is_none_or(|(before, _)| before != shown) {
            self.shown = Some((shown, now));
        }
    }

    /// Only these profiles of Dolby Vision are HDR10 underneath. In the others
    /// green comes out red, unless the renderer puts it right.
    fn looks_right(&self) -> bool {
        self.picture.is_some_and(|picture| {
            picture.color != MpvFrameColor::DolbyVision
                || matches!(self.track.dolby_vision_profile, Some(7 | 8))
        })
    }

    /// Whether a copy goes unseen while the film plays.
    fn keeps_pace(&self, speed: f64) -> bool {
        // Few files keep their rate to themselves, and most are films.
        let rate = self.track.rate.unwrap_or(24.0) * speed;
        self.picture.is_some_and(|picture| {
            let steps = if picture.remote { 2.0 } else { 1.0 };
            picture.pixels as f64 * steps * rate <= PIXELS_A_SECOND
        })
    }
}

impl Track {
    fn shown(tracks: Option<&MpvNode>) -> Self {
        let Some(MpvNode::Array(tracks)) = tracks else {
            return Self::default();
        };
        let shown = tracks.iter().filter_map(node_map).find(|track| {
            map_str(track, "type") == Some("video")
                && map_bool(track, "selected") == Some(true)
        });
        shown.map_or_else(Self::default, |track| Self {
            dolby_vision_profile: map_i64(track, "dolby-vision-profile"),
            rate: map_f64(track, "demux-fps").filter(|rate| *rate > 0.0),
        })
    }
}

impl MpvPlaybackAdapter {
    pub(crate) fn started_for_cut(&self) -> bool {
        self.mapper.first_restart.is_some()
            && self.automatic_release_pause.is_none()
            && !self.film_interrupted()
    }

    /// Never waits for mpv. False if there is no picture to be had now.
    pub(crate) fn request_cut_frame(&mut self, tag: u64) -> bool {
        if !self.has_cut_frame() {
            return false;
        }
        // A deliberate pause gets priority over any earlier sample.
        #[cfg(feature = "mpv-vulkan-composited")]
        if self.snapshot.is_paused() {
            self.cut.cancel_presented();
        }
        let Some(request) = self.cut.ask(tag) else {
            return false;
        };
        if self.snapshot.is_playing()
            && !self.cut.keeps_pace(self.snapshot.speed)
        {
            // Avoid a full-size decoder readback when a frame costs too much
            // of the playback budget. The host scales the next presentation
            // before drawing the controls, without asking mpv to do more work.
            #[cfg(feature = "mpv-vulkan-composited")]
            if let Some(lease) = self.compositor_lease.as_ref() {
                let aspect = match self.snapshot.content_fit {
                    crate::contract::PlaybackContentFit::Contain => {
                        self.cut.picture.map(|picture| {
                            picture.display.0 as f32 / picture.display.1 as f32
                        })
                    }
                    _ => None,
                };
                if let Some(result) = lease.request_still(aspect) {
                    self.cut.presented = Some(Presented {
                        token: request.token,
                        requested: std::time::Instant::now(),
                        result,
                    });
                    return true;
                }
            }
            self.cut.asked = None;
            return false;
        }
        let worker = self.worker.as_ref();
        let sent = worker.is_some_and(|one| one.capture_frame(request).is_ok());
        if !sent {
            self.cut.asked = None;
        }
        sent
    }

    pub(crate) fn take_cut_frame(
        &mut self,
    ) -> Option<(u64, u32, u32, Vec<u8>)> {
        let (tag, frame) = self.cut.done.take()?;
        Some((tag, frame.width, frame.height, frame.rgba))
    }

    /// Whether what is on the screen is a picture of the film, and is there to
    /// stay for a moment.
    fn has_cut_frame(&self) -> bool {
        // TV pictures stay in the hardware plane. mpv holds timing frames.
        #[cfg(ferrex_webos)]
        if self.output.is_some() {
            return false;
        }
        let settled = match self.snapshot.state {
            PlaybackState::Playing => self.live_copy_available(),
            // Nothing is due, however long it takes.
            PlaybackState::Paused => true,
            _ => false,
        };
        settled
            // A copy would undo what a trusted user has set mpv to.
            && self.config_policy == MpvConfigPolicy::Deterministic
            && self.mapper.first_restart.is_some()
            && !self.mapper.seeking
            && self.absolute_seeks.active.is_none()
            && !self.film_interrupted()
            && self.film_takes_seeks()
            && self.cut.looks_right()
    }

    fn live_copy_available(&self) -> bool {
        #[cfg(feature = "mpv-vulkan-composited")]
        if self.compositor_lease.is_some() {
            // Both kinds of live copy need a window showing this film.
            return self.cut.shown.is_some_and(|(count, since)| {
                count > 0 && since.elapsed() < VISIBLE
            });
        }
        self.cut.keeps_pace(self.snapshot.speed)
    }
}
