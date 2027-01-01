//! Hardware playback in the ordinary webOS application sandbox.
//!
//! The mpv callbacks copy into bounded queues. A single owner thread invokes
//! the decoder. UI and mpv callers never wait for a decoder acknowledgement.
//! Keep the exported [Display] on the SDL thread for the life of the app.
mod caption;
pub use caption::Subtitle;
mod display;
mod events;
mod ffi;
mod hdr;
mod sequence;
mod wire;
mod worker;

use crate::packet::{Event, Format, Overlay, Packet, PacketSink, Stream};
pub use display::Display;
use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex, MutexGuard},
    thread::{self, Thread},
    time::{Duration, Instant},
};
use wire::{Picture, Sound};

/// Hardware maxima in H.264, HEVC, AV1, VP9 order. Read once, after SDL
/// startup. An explicit refusal is a zero triple. Unknown tables fall back
/// to the documented UHD envelope, restricted to H.264 and HEVC.
pub fn video_limits() -> [[u32; 3]; 4] {
    static CAPS: std::sync::OnceLock<[[u32; 3]; 4]> =
        std::sync::OnceLock::new();
    *CAPS.get_or_init(|| {
        let library = ffi::Api::get().ok();
        // The packet API's decoder is named H265. "HEVC" is a distinct
        // 1080p entry on the C6H.
        [
            (c"H264", [3840, 2160, 30]),
            (c"H265", [3840, 2160, 60]),
            (c"AV1", [0; 3]),
            (c"VP9", [0; 3]),
        ]
        .map(|(name, fallback)| {
            library.and_then(|api| api.limits(name)).unwrap_or(fallback)
        })
    })
}

/// A platform error. These messages never include stream, window or service IDs.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// The matching runtime bridge or system library is unavailable.
    #[error("TV media library unavailable")]
    Library,
    /// The exported video plane could not be created or positioned.
    #[error("TV video window unavailable")]
    Window,
    /// The selected codec or access unit is invalid or unsupported.
    #[error("Unsupported TV media format")]
    Format,
    /// The decoder did not accept a media description.
    #[error("TV decoder could not open the stream")]
    Load,
    /// The device did not accept an access unit.
    #[error("TV decoder refused a packet")]
    Feed,
    /// The decoder failed or was taken by another application.
    #[error("TV decoder interrupted")]
    Interrupted,
    /// A hardware operation or playback stopped making progress.
    #[error("TV decoder did not respond in time")]
    Timeout,
    /// Another decoder still owns the exported plane.
    #[error("TV decoder is busy")]
    Busy,
    /// Bounded queue limits were reached.
    #[error("TV playback buffer exhausted")]
    Capacity,
}

/// Playback status with no service or content identifiers.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Successfully loaded hardware streams, including seeks.
    pub loads: u32,
    /// Confirmed decoder releases.
    pub releases: u32,
    /// Pictures fed.
    pub video: u64,
    /// Sound packets fed.
    pub audio: u64,
    /// Backpressure responses.
    pub retries: u64,
    /// Picture metadata reported on the current load.
    pub picture_seen: bool,
    /// Signal declared for the current load. This cannot confirm panel mode.
    pub signal: Option<&'static str>,
    /// Sound metadata reported on the current load.
    pub sound_seen: bool,
    /// Hardware acknowledged end of stream.
    pub ended: bool,
    /// Position on the original media timeline.
    pub position: Option<f64>,
    /// The decoder is running.
    pub playing: bool,
    /// Current load's reported stalls.
    pub stalls: u32,
    /// Current load's dropped frames.
    pub dropped: u32,
    /// Maximum compressed bytes retained, including submitted buffers.
    pub peak_bytes: usize,
    /// Number of acknowledged hardware drains, across loads.
    pub drains: u32,
    /// Number of subtitle bitmap replacements in this session.
    pub subtitles: u32,
    /// Whether mpv currently has a visible subtitle.
    pub subtitle_visible: bool,
    /// First failure in this playback.
    pub error: Option<Error>,
}

/// The opaque name of an exported video plane. This is the only part of a
/// display that may be handed to playback workers.
#[derive(Clone)]
pub struct Endpoint(String);
impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Video endpoint")
    }
}

/// Compressed media output shared between an mpv handle and its presenter.
pub struct Output {
    shared: Arc<Shared>,
    owner: Thread,
}
impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("status", &self.status())
            .finish()
    }
}

struct Shared {
    app: String,
    id: String,
    queue: Mutex<Queue>,
}
impl Shared {
    fn get(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|x| x.into_inner())
    }
    fn fail(&self, error: Error) {
        self.get().status.error.get_or_insert(error);
    }
}

const MAX_BYTES: usize = 24 * 1024 * 1024;
const MAX_PACKETS: usize = 512;
const MAX_UNIT: usize = 12 * 1024 * 1024;
#[derive(Default)]
struct Queue {
    picture: Option<Picture>,
    sound: Option<Sound>,
    video: Track,
    audio: Track,
    epoch: u64,
    first: Option<Instant>,
    paused: bool,
    suspended: bool,
    background: bool,
    // Real application standby releases the decoder, unlike a hidden slot.
    // Returning to a paused screen must not claim it again until Play.
    parked: bool,
    closed: bool,
    // mpv can detach a drained track before the hardware consumes its
    // tail. Leave that generation live for a bounded final acknowledgement.
    retiring: Option<Instant>,
    in_flight: usize,
    plane: Option<(usize, (u32, u32))>,
    status: Status,
    heartbeat: Option<Instant>,
    switch: Option<SoundChange>,
    subtitle: Option<Subtitle>,
    wake: Option<std::sync::mpsc::SyncSender<()>>,
}

struct SoundChange {
    position: Duration,
    since: Instant,
    requested: bool,
}

#[derive(Default)]
struct Track {
    units: VecDeque<Unit>,
    bytes: usize,
    eof: bool,
    next: Option<f64>,
}
struct Unit {
    bytes: Vec<u8>,
    stream: Stream,
    pts: f64,
    duration: f64,
    key: bool,
}
impl Track {
    fn pop(&mut self) -> Option<Unit> {
        let u = self.units.pop_front()?;
        self.bytes -= u.bytes.len();
        Some(u)
    }
}
impl Queue {
    fn track(&mut self, stream: Stream) -> &mut Track {
        match stream {
            Stream::Video => &mut self.video,
            Stream::Audio => &mut self.audio,
        }
    }
    fn background(&mut self, hidden: bool) -> Option<Duration> {
        if self.background == hidden {
            return None;
        }
        self.background = hidden;
        // A system sleep is not a missed callback. Restart the observation
        // window in case the OS froze us while the worker was unloading.
        if let Some(at) = &mut self.heartbeat {
            *at = Instant::now();
        }
        if hidden {
            self.epoch = self.epoch.wrapping_add(1);
            self.plane = None;
            self.status.playing = false;
            self.switch = None;
            self.parked = self.status.loads > 0 && !self.status.ended;
            if self.status.subtitle_visible {
                self.replace_subtitle(Subtitle::Clear);
            }
            return None;
        }
        if self.parked && !self.status.ended && !self.closed {
            return Duration::try_from_secs_f64(self.status.position?).ok();
        }
        None
    }

    fn used(&self) -> usize {
        self.in_flight + self.video.bytes + self.audio.bytes
    }
    fn stop_requested(&self) -> bool {
        match self.retiring {
            Some(since) => {
                self.status.ended
                    || self.paused
                    || self.suspended
                    || since.elapsed() >= Duration::from_secs(4)
            }
            None => self.closed,
        }
    }
    fn replace_subtitle(&mut self, sub: Subtitle) {
        self.status.subtitle_visible = matches!(sub, Subtitle::Image { .. });
        if self.status.subtitle_visible {
            self.status.subtitles = self.status.subtitles.saturating_add(1);
        }
        self.subtitle = Some(sub);
        if let Some(sender) = &self.wake {
            let _ = sender.try_send(());
        }
    }
    fn audio_restart(&mut self, seekable: bool) -> Option<Duration> {
        if !seekable || self.closed || self.status.error.is_some() {
            self.switch = None;
            return None;
        }
        let change = self.switch.as_mut()?;
        // While paused AO may not receive anything until playback resumes.
        if change.requested
            || (self.audio.next.is_none()
                && !(self.paused
                    && self.sound.is_some()
                    && change.since.elapsed() >= Duration::from_millis(250)))
        {
            return None;
        }
        change.requested = true;
        Some(change.position)
    }

    fn reset(&mut self, stream: Stream) {
        if stream == Stream::Video {
            self.switch = None;
        }
        if stream == Stream::Video && self.status.subtitle_visible {
            self.replace_subtitle(Subtitle::Clear);
        }
        self.retiring = None;
        // Resets are per stream and can straddle the first new video unit.
        // Never discard the other stream's newly arrived keyframe here.
        *self.track(stream) = Track::default();
        self.epoch = self.epoch.wrapping_add(1);
        self.first =
            if self.video.units.is_empty() && self.audio.units.is_empty() {
                None
            } else {
                Some(Instant::now())
            };
        self.plane = None;
        self.status.ended = false;
        self.status.position = None;
        self.status.playing = false;
        self.status.picture_seen = false;
        self.status.signal = None;
        self.status.sound_seen = false;
    }

    fn push(
        &mut self,
        stream: Stream,
        packet: Packet<'_>,
    ) -> Result<(), Error> {
        if self.status.error.is_some() || self.closed {
            return Err(Error::Interrupted);
        }
        if packet.data.is_empty()
            || packet.data.len() > MAX_UNIT
            || self.used() + packet.data.len() + 7 > MAX_BYTES
            || self.video.units.len() + self.audio.units.len() >= MAX_PACKETS
        {
            return Err(Error::Capacity);
        }
        let bytes = match stream {
            Stream::Video => {
                let picture = self.picture.as_mut().ok_or(Error::Format)?;
                if packet.key {
                    picture.inspect(packet.data);
                }
                picture.signal.picture(packet.data)?
            }
            Stream::Audio => {
                self.sound.ok_or(Error::Format)?.frame(packet.data)?
            }
        };
        if bytes.len() > MAX_UNIT || self.used() + bytes.len() > MAX_BYTES {
            return Err(Error::Capacity);
        }
        let t = self.track(stream);
        let pts = packet
            .pts
            .or(packet.dts)
            .or(t.next)
            .filter(|v| v.is_finite())
            .ok_or(Error::Format)?;
        let duration = packet
            .duration
            .filter(|v| v.is_finite() && *v > 0. && *v <= 10.)
            .unwrap_or(0.);
        t.next = Some(pts + duration);
        t.bytes += bytes.len();
        t.units.push_back(Unit {
            bytes,
            stream,
            pts,
            duration,
            key: packet.key,
        });
        self.first.get_or_insert_with(Instant::now);
        self.status.peak_bytes = self.status.peak_bytes.max(self.used());
        Ok(())
    }
}

impl Output {
    /// Start one owner thread. No decoder is reserved until packets arrive.
    pub fn open(display: &Display, app_id: &str) -> Result<Arc<Self>, Error> {
        Self::connect(&display.endpoint(), app_id)
    }

    /// Open from an already exported plane on the playback owner thread.
    pub fn connect(
        endpoint: &Endpoint,
        app_id: &str,
    ) -> Result<Arc<Self>, Error> {
        let shared = Arc::new(Shared {
            app: app_id.to_owned(),
            id: endpoint.0.clone(),
            queue: Mutex::default(),
        });
        let session = shared.clone();
        let owner = thread::Builder::new()
            .name("tv-decoder".into())
            .spawn(move || worker::run(session))
            .map_err(|_| Error::Library)?;
        Ok(Arc::new(Self {
            shared,
            owner: owner.thread().clone(),
        }))
    }
    /// Schedule a UI refresh even when a paused subtitle changes.
    pub fn notify_on_subtitle(&self, wake: std::sync::mpsc::SyncSender<()>) {
        self.shared.get().wake = Some(wake);
    }

    /// Transfer at most one new image to the UI. Keep its previous image
    /// if nothing has changed. A clear is an explicit change.
    pub fn take_subtitle(&self) -> Option<Subtitle> {
        self.shared.get().subtitle.take()
    }

    /// A replacement audio track has supplied data. Request the matching
    /// video keyframe once. Live inputs wait for the next broadcast keyframe.
    pub fn audio_restart(&self, seekable: bool) -> Option<Duration> {
        self.shared.get().audio_restart(seekable)
    }

    /// Read the last observed position and any asynchronous failure.
    pub fn status(&self) -> Status {
        let mut q = self.shared.get();
        if !q.background
            && q.heartbeat
                .is_some_and(|at| at.elapsed() > Duration::from_secs(6))
        {
            q.status.error.get_or_insert(Error::Timeout);
        }
        q.status.clone()
    }
    fn plane(&self) -> Option<(usize, (u32, u32))> {
        self.shared.get().plane
    }

    /// Give the hardware back when webOS backgrounds the application. The
    /// returned position on foreground is the last decoder observation.
    pub fn set_backgrounded(&self, hidden: bool) -> Option<Duration> {
        let resume = self.shared.get().background(hidden);
        self.owner.unpark();
        resume
    }

    /// Hide playback with its host, independently of the user's pause state.
    pub fn set_suspended(&self, suspended: bool) {
        let mut q = self.shared.get();
        if q.suspended != suspended {
            q.suspended = suspended;
            self.owner.unpark();
        }
    }

    /// Stop feeding and request asynchronous decoder release.
    pub fn close(&self) {
        self.shared.get().closed = true;
        self.owner.unpark();
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        self.close()
    }
}
impl PacketSink for Output {
    fn configure(&self, stream: Stream, f: Format<'_>) -> bool {
        let mut q = self.shared.get();
        if q.closed || q.status.error.is_some() {
            return false;
        }
        if q.retiring.is_some() {
            q.reset(Stream::Audio);
            q.reset(Stream::Video);
            q.picture = None;
            q.sound = None;
        }
        if match stream {
            Stream::Video => q.picture.is_some(),
            Stream::Audio => q.sound.is_some(),
        } {
            q.reset(stream);
        }
        let r = match stream {
            Stream::Video => Picture::from(f).map(|p| q.picture = Some(p)),
            Stream::Audio => Sound::from(f).map(|a| q.sound = Some(a)),
        };
        if let Err(error) = r {
            q.status.error = Some(error);
        }
        self.owner.unpark();
        r.is_ok()
    }

    fn submit(&self, stream: Stream, packet: Packet<'_>) -> bool {
        let mut q = self.shared.get();
        let r = q.push(stream, packet);
        if let Err(error) = r {
            q.status.error.get_or_insert(error);
        }
        self.owner.unpark();
        r.is_ok()
    }
    fn event(&self, stream: Stream, event: Event) {
        let mut q = self.shared.get();
        match event {
            Event::Play => {
                q.paused = false;
                if !q.background && q.parked {
                    q.parked = false;
                    if q.first.is_some() {
                        q.first = Some(Instant::now());
                    }
                }
            }
            Event::Pause => q.paused = true,
            Event::Reset => q.reset(stream),
            Event::Eof => q.track(stream).eof = true,
            Event::Stop
                if (q.picture.is_none() || q.video.eof)
                    && (q.sound.is_none() || q.audio.eof)
                    && q.first.is_some() =>
            {
                q.retiring.get_or_insert_with(Instant::now);
            }
            Event::Stop => {
                if stream == Stream::Audio
                    && q.picture.is_some()
                    && let Some(seconds) = q.status.position
                    && let Ok(position) =
                        Duration::try_from_secs_f64(seconds.max(0.))
                {
                    q.switch = Some(SoundChange {
                        position,
                        since: Instant::now(),
                        requested: false,
                    });
                }
                q.reset(stream);
                match stream {
                    Stream::Video => q.picture = None,
                    Stream::Audio => q.sound = None,
                }
            }
            Event::Error => {
                q.status.error.get_or_insert(Error::Interrupted);
            }
        }
        self.owner.unpark();
    }
    fn clock(&self) -> Option<f64> {
        self.shared.get().status.position
    }
    fn overlay(&self, image: Option<Overlay<'_>>) {
        let update = Subtitle::copy(image);
        self.shared.get().replace_subtitle(update);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn video<'a>(data: &'a [u8], pts: f64) -> Packet<'a> {
        Packet {
            data,
            pts: Some(pts),
            duration: Some(1. / 24.),
            dts: None,
            key: true,
        }
    }
    fn queue() -> Queue {
        Queue {
            picture: Some(
                Picture::from(Format {
                    codec: "h264",
                    extra: &[],
                    size: (1920, 1080),
                    fps: 24.,
                    channels: 0,
                    rate: 0,
                    primaries: 2,
                    transfer: 2,
                    matrix: 2,
                    vision: (0, 0),
                    full_range: false,
                    mastering: Default::default(),
                })
                .unwrap(),
            ),
            ..Default::default()
        }
    }
    #[test]
    fn background_retires_the_active_decoder_once_and_preserves_the_clock() {
        let mut q = queue();
        q.status.loads = 1;
        q.status.position = Some(32.5);
        q.status.playing = true;
        q.status.subtitle_visible = true;
        q.heartbeat = Some(Instant::now() - Duration::from_secs(90));
        q.plane = Some((1, (1920, 1080)));
        assert_eq!(q.background(true), None);
        assert_eq!(q.background(true), None);
        assert_eq!(q.epoch, 1);
        assert!(q.parked && !q.status.playing && !q.status.subtitle_visible);
        assert!(q.plane.is_none());
        assert_eq!(q.background(false), Some(Duration::from_millis(32500)));
        assert!(q.heartbeat.unwrap().elapsed() < Duration::from_secs(5));
        assert!(q.parked);
        assert_eq!(q.background(false), None);
    }
    #[test]
    fn a_sound_change_waits_for_new_audio_and_requests_one_seek() {
        let mut q = queue();
        let position = Duration::from_secs(75);
        let switch = || SoundChange {
            position,
            since: Instant::now(),
            requested: false,
        };
        q.switch = Some(switch());
        assert_eq!(q.audio_restart(true), None);
        q.audio.next = Some(75.05);
        assert_eq!(q.audio_restart(true), Some(position));
        assert_eq!(q.audio_restart(true), None);
        q.reset(Stream::Video);
        assert!(q.switch.is_none());
        q.switch = Some(switch());
        assert_eq!(q.audio_restart(false), None);
        assert!(q.switch.is_none());
    }
    #[test]
    fn resetting_other_track_does_not_eat_new_keyframe() {
        let mut q = queue();
        q.push(Stream::Video, video(&[1], 0.)).unwrap();
        q.reset(Stream::Video);
        q.push(Stream::Video, video(&[2], 2.)).unwrap();
        q.reset(Stream::Audio);
        assert_eq!(q.used(), 1);
        assert_eq!(q.video.pop().unwrap().pts, 2.);
        assert_eq!(q.used(), 0);
    }

    #[test]
    fn packet_limits_cover_in_flight_bytes_and_input_count() {
        let mut q = queue();
        q.in_flight = MAX_BYTES - 3;
        assert_eq!(
            q.push(Stream::Video, video(&[1, 2, 3, 4], 0.)),
            Err(Error::Capacity)
        );
        assert_eq!(q.video.units.len(), 0);
        q.in_flight = 0;
        for i in 0..MAX_PACKETS {
            q.push(Stream::Video, video(&[4], i as f64)).unwrap();
        }
        assert_eq!(
            q.push(Stream::Video, video(&[7], 18.)),
            Err(Error::Capacity)
        );
        assert_eq!(q.used(), MAX_PACKETS);
    }
}
