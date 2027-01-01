//! One hardware decoder, with a fresh token for every Load. A callback
//! arriving after a seek cannot modify the next player's clock.
use std::{
    ffi::{c_char, c_int, c_void},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering::*},
    },
    thread::{self, Thread},
};

static ACTIVE: Mutex<Option<(usize, Arc<Signals>)>> = Mutex::new(None);
static NEXT: AtomicUsize = AtomicUsize::new(1);

pub(super) struct Lease {
    pub key: usize,
    pub signals: Arc<Signals>,
}
impl Lease {
    pub fn acquire() -> Option<Self> {
        let mut active = ACTIVE.lock().ok()?;
        if active.is_some() {
            return None;
        }
        let key = NEXT
            .fetch_update(Relaxed, Relaxed, |n| n.checked_add(1))
            .ok()?;
        let signals = Arc::new(Signals::new());
        *active = Some((key, signals.clone()));
        Some(Self { key, signals })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            *active = None;
        }
    }
}

pub(super) struct Signals {
    owner: Thread,
    pub pts: AtomicI64,
    pub error: AtomicBool,
    pub video: AtomicBool,
    pub audio: AtomicBool,
    pub ready: AtomicBool,
    pub loaded: AtomicBool,
    pub playing: AtomicBool,
    pub ended: AtomicBool,
    pub released: AtomicBool,
    pub stalls: AtomicU32,
    pub dropped: AtomicU32,
}
impl Signals {
    fn new() -> Self {
        Self {
            owner: thread::current(),
            pts: AtomicI64::new(-1),
            error: false.into(),
            video: false.into(),
            audio: false.into(),
            ready: false.into(),
            loaded: false.into(),
            playing: false.into(),
            ended: false.into(),
            released: false.into(),
            stalls: 0.into(),
            dropped: 0.into(),
        }
    }
}

// Deliberately ignore the optional string, which can contain service IDs.
pub(super) extern "C" fn report(
    kind: c_int,
    value: i64,
    _: *const c_char,
    key: *mut c_void,
) {
    let Ok(active) = ACTIVE.lock() else { return };
    let Some((id, s)) = active.as_ref() else {
        return;
    };
    if *id != key.addr() {
        return;
    }
    match kind {
        0 if value >= 0 => s.pts.store(value, Release),
        4 => s.video.store(true, Release),
        7 => s.audio.store(true, Release),
        0x12 | 0x13 => s.error.store(true, Release),
        0x16 => {
            s.loaded.store(true, Release);
            s.ready.store(true, Release);
        }
        0x26 | 0x2c | 0x2e => s.ready.store(true, Release),
        0x17 => s.released.store(true, Release),
        0x1a => s.playing.store(true, Release),
        0x1b => s.playing.store(false, Release),
        0x1c => s.ended.store(true, Release),
        0x2d => {
            s.stalls.fetch_add(1, Relaxed);
        }
        0x30 => {
            s.dropped.fetch_add(1, Relaxed);
        }
        _ => return,
    }
    s.owner.unpark();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_errors_and_timestamps_cannot_cross_a_reload() {
        let first = Lease::acquire().unwrap();
        let key = std::ptr::without_provenance_mut(first.key);
        assert!(Lease::acquire().is_none());
        report(0, 300, std::ptr::null(), key);
        assert_eq!(first.signals.pts.load(Acquire), 300);
        drop(first);
        let next = Lease::acquire().unwrap();
        report(0x13, -1, std::ptr::null(), key);
        report(0, 400, std::ptr::null(), key);
        assert!(!next.signals.error.load(Acquire));
        assert_eq!(next.signals.pts.load(Acquire), -1);
    }
}
