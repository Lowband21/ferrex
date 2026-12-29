//! Four seconds at most, in a private audio-only libmpv core. Nothing
//! enters the main player, the watch ledger, a playlist on disk or a URL
//! chosen by the server.
use ferrex_console::review::markers::Edge;
use ferrex_player_mpv::{
    MpvEndFileReason, MpvEvent, MpvFunctionTable, MpvLogLevel, MpvSession,
    MpvSessionConfig, MpvSessionError,
};
use std::{
    fmt::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

// Rapid clicks cannot accumulate background native decoders, even while
// a previous audio device is still shutting down.
static ACTIVE: AtomicBool = AtomicBool::new(false);
struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
    }
}

#[derive(Debug)]
pub(crate) struct Audition {
    cancel: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl Drop for Audition {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Audition {
    pub(crate) fn start(edge: &Edge) -> Option<Self> {
        // Edge has already verified the exact WAV header. Pass only samples
        // to a forced raw decoder, preventing any container autodetection.
        let pcm = edge.wav()?.get(44..)?.to_vec();
        if ACTIVE.swap(true, Ordering::AcqRel) {
            return None;
        }
        let slot = Slot;
        let cancel = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let sample = Self {
            cancel: cancel.clone(),
            failed: failed.clone(),
        };
        thread::Builder::new()
            .name("review-audio".into())
            .spawn(move || {
                let _slot = slot;
                if !matches!(play(&pcm, &cancel), Ok(true)) {
                    failed.store(true, Ordering::Release);
                }
            })
            .ok()?;
        Some(sample)
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
}

fn play(pcm: &[u8], cancel: &AtomicBool) -> Result<bool, MpvSessionError> {
    if pcm.is_empty() || pcm.len() > 64_000 || pcm.len() % 2 != 0 {
        return Ok(false);
    }
    let mut input = String::with_capacity(6 + 2 * pcm.len());
    input.push_str("hex://");
    for byte in pcm {
        write!(&mut input, "{byte:02x}").expect("writing to a string");
    }
    let config = MpvSessionConfig::native_window()
        .with_log_level(MpvLogLevel::None)
        .with_option("force-window", "no")
        .with_option("force-media-title", "Boundary sample")
        .with_option("vo", "null")
        .with_option("vid", "no")
        .with_option("sid", "no")
        .with_option("sub-auto", "no")
        .with_option("audio-file-auto", "no")
        .with_option("cover-art-auto", "no")
        .with_option("cache", "no")
        .with_option("demuxer", "rawaudio")
        .with_option("demuxer-rawaudio-channels", "mono")
        .with_option("demuxer-rawaudio-rate", "8000")
        .with_option("demuxer-rawaudio-format", "s16le");
    #[cfg(test)]
    let config = config.with_option("ao", "null");
    if cancel.load(Ordering::Acquire) {
        return Ok(true);
    }
    let mut session = MpvSession::create(MpvFunctionTable::linked(), config)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(true);
    }
    session.command_async(["loadfile", &input, "replace"])?;
    let started = Instant::now();
    while !cancel.load(Ordering::Acquire)
        && started.elapsed() < Duration::from_secs(6)
    {
        session.wait_for_wakeup(Duration::from_millis(30));
        for event in session.drain_events()? {
            match event {
                MpvEvent::EndFile(end) => {
                    return Ok(end.reason == MpvEndFileReason::Eof);
                }
                MpvEvent::Shutdown => return Ok(false),
                _ => {}
            }
        }
    }
    Ok(cancel.load(Ordering::Acquire))
}

#[cfg(test)]
#[test]
fn playback_markers_audition_reaches_eof_without_a_device() {
    let cancel = AtomicBool::new(false);
    assert!(play(&[0u8; 1600], &cancel).unwrap());
    assert!(!play(&[0u8; 3], &cancel).unwrap());
}
