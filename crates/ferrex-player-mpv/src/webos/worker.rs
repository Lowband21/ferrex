//! Commands go through one worker. Every Load has an independent timestamp
//! origin and an exclusive lease that lasts through the unload callback.
use super::{
    Error, Queue, Shared, Stream, Unit,
    events::Lease,
    ffi::{Control, Player},
    wire::{self, Picture, Reply, Sound},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::Ordering::{Acquire, Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(10);
const LOAD_LIMIT: Duration = Duration::from_secs(3);
const RELEASE_LIMIT: Duration = Duration::from_secs(3);

// The position callback uses nanoseconds. For the synchronous query
// accept either unit only within the interval already fed to hardware.
// A fixed magnitude threshold confuses millisecond clocks after one minute.
fn queried_seconds(value: i64, last: f64, end: f64) -> Option<f64> {
    [value as f64 / 1000., value as f64 / 1e9]
        .into_iter()
        .find(|&seconds| (last..=end + 0.25).contains(&seconds))
}

#[test]
fn queried_time_keeps_its_unit_across_a_three_hour_film() {
    for elapsed in [1, 250, 59999, 60000, 60001, 10800000] {
        let t = elapsed as f64 / 1000.;
        let last = (t - 0.5).max(0.);
        for raw in [elapsed, elapsed * 1_000_000] {
            assert_eq!(queried_seconds(raw, last, t + 1.), Some(t));
        }
    }
    assert_eq!(queried_seconds(-1, 0., 1.), None);
    assert_eq!(queried_seconds(10000, 4., 5.), None);
}

struct Start {
    epoch: u64,
    video: Option<Picture>,
    audio: Option<Sound>,
    anchor: f64,
}
impl Start {
    fn ready(q: &mut Queue) -> Result<Option<Self>, Error> {
        let Some(first) = q.first else {
            return Ok(None);
        };
        let elapsed = first.elapsed();
        // Do not reserve the decoder for a transient generation between
        // switching sound and resetting video at the same media time.
        if q.switch
            .as_ref()
            .is_some_and(|s| s.since.elapsed() < Duration::from_secs(2))
        {
            return Ok(None);
        }
        // Give the other decoder time to announce its track. mpv sends only
        // a few initial pictures before it needs a running audio clock.
        if (q.picture.is_none() || q.sound.is_none())
            && elapsed < Duration::from_millis(120)
        {
            return Ok(None);
        }
        let anchor = if q.picture.is_some() {
            while q.video.units.front().is_some_and(|u| !u.key) {
                q.video.pop();
            }
            q.video.units.front().map(|u| u.pts)
        } else {
            q.audio.units.front().map(|u| u.pts)
        };
        if let Some(anchor) = anchor {
            Ok(Some(Self {
                epoch: q.epoch,
                video: q.picture,
                audio: q.sound,
                anchor,
            }))
        } else if elapsed > LOAD_LIMIT && !q.paused {
            Err(Error::Format)
        } else {
            Ok(None)
        }
    }
    fn drained(&self, q: &Queue) -> bool {
        (self.video.is_none() || (q.video.eof && q.video.units.is_empty()))
            && (self.audio.is_none()
                || (q.audio.eof && q.audio.units.is_empty()))
    }
}

struct Decoder {
    player: Player,
    lease: Lease,
    start: Start,
    loaded: Instant,
    changed: Instant,
    queried: Instant,
    last: f64,
    playhead: f64,
    end: f64,
    accepted: [bool; 2],
    playing: bool,
    started: bool,
    eos: Option<Instant>,
    blocked: Option<Instant>,
    pending: Option<Unit>,
    held: VecDeque<Unit>,
}

impl Decoder {
    fn load(shared: &Shared, start: Start) -> Result<Self, Error> {
        let payload =
            wire::load(&shared.app, &shared.id, start.video, start.audio)?;
        let begin = Instant::now();
        let lease = loop {
            if let Some(lease) = Lease::acquire() {
                break lease;
            }
            if begin.elapsed() > RELEASE_LIMIT {
                return Err(Error::Busy);
            }
            let q = shared.get();
            if q.closed || q.epoch != start.epoch {
                return Err(Error::Interrupted);
            }
            drop(q);
            thread::park_timeout(TICK);
        };
        let mut player = Player::new()?;
        if !player.load(&payload, lease.key) {
            return Err(Error::Load);
        }
        let now = Instant::now();
        {
            let mut q = shared.get();
            q.status.loads += 1;
            if q.epoch == start.epoch {
                q.plane = start.video.map(|v| (lease.key, v.size));
                q.status.signal = start.video.map(|v| v.signal.name());
                q.status.position = Some(start.anchor);
            }
        }
        Ok(Self {
            lease,
            player,
            start,
            loaded: now,
            changed: now,
            queried: now,
            last: 0.,
            playhead: 0.,
            end: 0.,
            accepted: [false; 2],
            playing: false,
            started: false,
            eos: None,
            blocked: None,
            pending: None,
            held: VecDeque::new(),
        })
    }

    fn check_owner(&self) -> Result<(), Error> {
        let s = &self.lease.signals;
        if s.error.load(Acquire) || s.released.load(Acquire) {
            return Err(Error::Interrupted);
        }
        Ok(())
    }

    fn control(&mut self, op: Control) -> Result<(), Error> {
        self.check_owner()?;
        self.player
            .control(op)
            .then_some(())
            .ok_or(Error::Interrupted)
    }

    fn pop(&self, q: &mut Queue) -> Option<Unit> {
        let audio = &mut q.audio;
        // A keyframe seek may supply AAC/AC3 preroll from before the
        // random-access point. Keep the packet which overlaps that point.
        while audio.units.front().is_some_and(|u| {
            u.pts + u.duration <= self.start.anchor && u.pts < self.start.anchor
        }) {
            audio.pop();
        }
        let v = q.video.units.front();
        let a = audio.units.front();
        let next = match (v, a) {
            (Some(v), Some(a))
                if self.accepted[0] && (!self.accepted[1] || a.pts < v.pts) =>
            {
                Stream::Audio
            }
            (Some(_), _) => Stream::Video,
            (None, Some(_)) => Stream::Audio,
            _ => return None,
        };
        let u = q.track(next).pop()?;
        q.in_flight += u.bytes.len();
        Some(u)
    }

    fn feed(&mut self, shared: &Shared) -> Result<(), Error> {
        if !self.lease.signals.ready.load(Acquire)
            && self.loaded.elapsed() < Duration::from_millis(80)
        {
            return Ok(());
        }
        for _ in 0..32 {
            self.check_owner()?;
            if self.pending.is_none() {
                let mut q = shared.get();
                if q.epoch != self.start.epoch || q.stop_requested() {
                    return Ok(());
                }
                self.pending = self.pop(&mut q);
            }
            let Some(unit) = self.pending.as_ref() else {
                break;
            };
            let time = (unit.pts - self.start.anchor).max(0.);
            if time > self.playhead + 1.5 {
                break;
            }
            let nanos = (time * 1e9).round() as u64;
            let message = wire::feed(unit.stream, nanos, &unit.bytes);
            match self.player.feed(message)? {
                Reply::Ok => {
                    let unit = self.pending.take().expect("packet being sent");
                    self.blocked = None;
                    self.end = self.end.max(time + unit.duration);
                    let mut q = shared.get();
                    match unit.stream {
                        Stream::Video => {
                            self.accepted[0] = true;
                            q.status.video += 1;
                        }
                        Stream::Audio => {
                            self.accepted[1] = true;
                            q.status.audio += 1;
                        }
                    }
                    self.held.push_back(unit);
                }
                reply => {
                    if reply == Reply::Starting {
                        if self.accepted.contains(&true) {
                            return Err(Error::Feed);
                        }
                        if self.loaded.elapsed() > LOAD_LIMIT {
                            return Err(Error::Timeout);
                        }
                    }
                    shared.get().status.retries += 1;
                    if self.blocked.get_or_insert_with(Instant::now).elapsed()
                        > LOAD_LIMIT
                    {
                        return Err(Error::Timeout);
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    fn update_time(&mut self, shared: &Shared) -> Result<(), Error> {
        self.check_owner()?;
        let s = &self.lease.signals;
        let mut ended = s.ended.load(Acquire);
        if ended && self.eos.is_none() {
            return Err(Error::Interrupted);
        }
        if self.playing && !ended {
            let mut pts = s.pts.load(Acquire) as f64 / 1e9;
            if self.queried.elapsed() >= Duration::from_millis(100) {
                let value = self.player.position();
                // A system preemption can be delivered inside this call.
                self.check_owner()?;
                if let Some(t) = queried_seconds(value, self.last, self.end) {
                    pts = pts.max(t);
                }
                self.queried = Instant::now();
                // getCurrentPlaytime may deliver an inline EOS callback.
                ended = s.ended.load(Acquire);
            }
            if pts > self.last && pts <= self.end + 0.25 {
                self.last = pts;
                self.changed = Instant::now();
            }
            let elapsed = self.changed.elapsed();
            if elapsed > Duration::from_secs(4)
                && (self.end > self.last + 0.25 || self.eos.is_some())
            {
                return Err(Error::Timeout);
            }
            // The C6H reports its time about five times a second. Smooth
            // only between reports and never run past submitted material.
            self.playhead = self.playhead.max(
                (self.last + elapsed.as_secs_f64().min(0.22)).min(self.end),
            );
        }
        if ended {
            self.playhead = self.end;
            self.playing = false;
        }
        let mut q = shared.get();
        if q.epoch != self.start.epoch {
            return Ok(());
        }
        // Keep the AO alive for the device's final acknowledgement. A
        // wall-clock estimate must not let mpv tear down the last frame.
        let mut position = self.start.anchor + self.playhead;
        if !ended
            && self.eos.is_some()
            && let Some(tail) = q.audio.next
        {
            position = position.min(tail - 0.010);
        }
        q.status.position = Some(position);
        q.status.picture_seen = s.video.load(Acquire);
        q.status.sound_seen = s.audio.load(Acquire);
        q.status.playing = self.playing;
        q.status.stalls = s.stalls.load(Relaxed);
        q.status.dropped = s.dropped.load(Relaxed);
        if ended && !q.status.ended {
            q.status.drains += 1;
        }
        q.status.ended = ended;
        // Retain buffers through their hardware presentation acknowledgement
        // and one extra second of reorder slack. Never free on wall time.
        while self.held.front().is_some_and(|u| {
            ended || u.pts + u.duration + 1.0 < self.start.anchor + self.last
        }) {
            let unit = self.held.pop_front().expect("held front");
            q.in_flight -= unit.bytes.len();
        }
        Ok(())
    }

    fn pump(&mut self, shared: &Shared) -> Result<(), Error> {
        self.control(Control::Foreground)?;
        let mut metadata = self.start.video.and_then(|v| v.signal.metadata());
        loop {
            let pause = {
                let mut q = shared.get();
                q.heartbeat = Some(Instant::now());
                if q.epoch != self.start.epoch || q.status.error.is_some() {
                    return Ok(());
                }
                if q.stop_requested() {
                    if q.retiring.is_some()
                        && !q.status.ended
                        && !q.paused
                        && !q.suspended
                    {
                        return Err(Error::Timeout);
                    }
                    return Ok(());
                }
                q.paused || q.suspended
            };
            self.update_time(shared)?;
            if shared.get().status.ended {
                return Ok(());
            }
            if pause {
                if self.playing {
                    self.control(Control::Pause)?;
                    self.playing = false;
                    shared.get().status.playing = false;
                }
                self.blocked = None;
                self.changed = Instant::now();
            } else {
                self.feed(shared)?;
                let playable = (self.accepted[0] || self.start.video.is_none())
                    && (self.accepted[1] || self.start.audio.is_none());
                if self.lease.signals.loaded.load(Acquire)
                    && let Some(message) = metadata.take()
                    && !self.player.hdr(&message)
                {
                    return Err(Error::Load);
                }
                if playable && !self.playing && metadata.is_none() {
                    self.control(Control::Play)?;
                    self.playing = true;
                    self.started = true;
                    self.changed = Instant::now();
                }
                if !self.started && self.changed.elapsed() > LOAD_LIMIT {
                    return Err(Error::Timeout);
                }
                if self.playing
                    && self.pending.is_none()
                    && self.eos.is_none()
                    && self.start.drained(&shared.get())
                {
                    self.control(Control::Eos)?;
                    self.eos = Some(Instant::now());
                }
            }
            thread::park_timeout(TICK);
        }
    }

    fn release(&mut self, shared: &Shared) {
        if !self.lease.signals.released.load(Acquire) {
            self.player.control(Control::Background);
        }
        if !self.lease.signals.released.load(Acquire) {
            self.player.control(Control::Unload);
        }
        let since = Instant::now();
        // A missing acknowledgement must not hang the UI or let a second
        // owner use the same hardware. Keep this single player, its buffers
        // and its lease alive until release, even after the waiter timed out.
        while !self.lease.signals.released.load(Acquire) {
            if since.elapsed() > RELEASE_LIMIT {
                shared.fail(Error::Timeout);
                thread::park();
            } else {
                thread::park_timeout(TICK);
            }
        }
        let mut q = shared.get();
        q.status.releases += 1;
        q.status.playing = false;
        q.heartbeat = None;
        q.in_flight = 0;
        q.plane = None;
    }
}

pub(super) fn run(shared: Arc<Shared>) {
    loop {
        let start = {
            let mut q = shared.get();
            if q.closed || q.status.error.is_some() {
                break;
            }
            if q.status.ended || q.background || q.parked {
                None
            } else {
                match Start::ready(&mut q) {
                    Ok(v) => v,
                    Err(error) => {
                        q.status.error = Some(error);
                        break;
                    }
                }
            }
        };
        let Some(start) = start else {
            thread::park_timeout(Duration::from_millis(40));
            continue;
        };
        let epoch = start.epoch;
        shared.get().heartbeat = Some(Instant::now());
        match Decoder::load(&shared, start) {
            Ok(mut active) => {
                if let Err(error) = active.pump(&shared) {
                    let mut q = shared.get();
                    if q.epoch == epoch {
                        q.status.error.get_or_insert(error);
                    }
                }
                active.release(&shared);
            }
            Err(error) => {
                let mut q = shared.get();
                q.heartbeat = None;
                if q.epoch == epoch {
                    q.status.error = Some(error);
                    break;
                }
            }
        }
    }
}
