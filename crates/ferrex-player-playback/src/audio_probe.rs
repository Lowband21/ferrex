//! Installed-package check for the Linux player. Run `ferrex-player --probe-audio`
//! before sign-in, including on a machine without a display. The default
//! runs entirely on the null sink. Only the explicit --speakers option
//! requests sound from the desktop's current output.
use crate::{
    contract::{BackendRequest, PlaybackSource, SessionGeneration},
    state::PlayerDomainState,
    video::{open_playback_session, source_playback_availability},
};
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;
const FRAMES: u32 = RATE * 5;

fn calibration(speakers: bool, following: bool) -> Vec<u8> {
    let mut wave = Vec::with_capacity(44 + 4 * FRAMES as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + FRAMES * 4).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&2u16.to_le_bytes());
    wave.extend_from_slice(&RATE.to_le_bytes());
    wave.extend_from_slice(&(RATE * 4).to_le_bytes());
    wave.extend_from_slice(&4u16.to_le_bytes());
    wave.extend_from_slice(&16u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&(FRAMES * 4).to_le_bytes());
    for i in 0..FRAMES {
        let phase = std::f64::consts::TAU * i as f64 / f64::from(RATE);
        // Speaker mode plays two short, softly faded tones at -36 dBFS,
        // separated by a seek and a recording boundary. Never change the volume of a user device.
        let t = f64::from(i) / f64::from(RATE);
        let scale = if speakers {
            512. * (t * 25.).min(1.) * ((0.44 - t) * 25.).clamp(0., 1.)
        } else {
            8192.
        };
        let tones = if speakers {
            [390., 680.]
        } else {
            [390., 3100.]
        };
        let mut tones = tones;
        if following {
            tones.reverse();
        }
        for hz in tones {
            wave.extend_from_slice(
                &(((phase * hz).sin() * scale) as i16).to_le_bytes(),
            );
        }
    }
    wave
}

fn peak(values: &[f32; 64]) -> Option<usize> {
    if !values
        .iter()
        .all(|n| n.is_finite() && (0.0..=1.0).contains(n))
    {
        return None;
    }
    values
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .and_then(|(i, n)| (*n > 0.02).then_some(i))
}

/// Check the normal source gate, packaged audio-only decoder, clock,
/// stereo analysis and shutdown with no compositor. No remote requests.
pub fn run<L>(
    speakers: bool,
    mount: impl Fn(Vec<u8>) -> Result<(L, PlaybackSource), &'static str>,
) -> Result<(), &'static str> {
    let (_one, mut source) = mount(calibration(speakers, false))?;
    let (_two, mut second) = mount(calibration(speakers, true))?;
    source.silent_probe = !speakers;
    second.silent_probe = !speakers;
    let request = BackendRequest::Auto;
    let state = PlayerDomainState::default();
    source_playback_availability(&state, request, true)
        .map_err(|_| "Audio startup check failed without a compositor")?;
    let generation = SessionGeneration::INITIAL;
    let mut session = open_playback_session(
        &source,
        Duration::ZERO,
        generation,
        request,
    )
    .map_err(
        |_| "The installed player could not open its sound-only decoder",
    )?;
    let limit = Instant::now() + Duration::from_secs(12);
    let mut first = None;
    let mut peaks = None;
    let elapsed = loop {
        if Instant::now() >= limit {
            return Err("No advancing playback clock and stereo signal");
        }
        std::thread::sleep(Duration::from_millis(20));
        session.request_position_sample();
        session.synchronize_snapshot();
        let sample = session.snapshot();
        if sample.last_error.is_some() {
            return Err("Decoder failed during the audio check");
        }
        if !sample.is_playing() || sample.first_playing_position.is_none() {
            continue;
        }
        if sample.generation != generation
            || !sample.target.is_audio_only()
            || sample.video.is_some()
        {
            return Err("Playback changed session or requested a picture");
        }
        let time = sample.position;
        let Some(started) = first else {
            first = Some(time);
            if speakers {
                continue;
            }
            session
                .set_stereo_analysis(true)
                .map_err(|_| "Unable to enable stereo analysis")?;
            continue;
        };
        let elapsed = time.saturating_sub(started);
        if speakers {
            if elapsed >= Duration::from_millis(750)
                && session.probe_driver().is_some()
            {
                break elapsed;
            }
            continue;
        }
        if session.stereo_analysis_supported() == Some(false) {
            return Err("This build lacks stereo analysis");
        }
        if let Some(frame) = session.stereo_spectrum()
            && frame.at.abs_diff(time) < Duration::from_millis(750)
            && let (Some(left), Some(right)) =
                (peak(&frame.left), peak(&frame.right))
            && right > left + 2
        {
            peaks = Some((left, right));
        }
        if peaks.is_some() && elapsed >= Duration::from_millis(900) {
            break elapsed;
        }
    };
    let driver = session.probe_driver().ok_or("No active audio output")?;
    if speakers == (driver == "null") {
        return Err("Audio did not reach the requested output");
    }
    if !speakers {
        session
            .set_stereo_analysis(false)
            .map_err(|_| "Unable to stop analysis")?;
    }
    let before = session.snapshot().last_seek_completion_sequence;
    let destination = Duration::from_secs(3);
    session
        .seek(destination, true)
        .map_err(|_| "Audio seek was refused")?;
    let landing = loop {
        if Instant::now() >= limit {
            return Err("Audio seek did not complete");
        }
        std::thread::sleep(Duration::from_millis(20));
        session.request_position_sample();
        session.synchronize_snapshot();
        let sample = session.snapshot();
        if sample.last_error.is_some() || sample.generation != generation {
            return Err("The decoder changed during seek");
        }
        if sample.last_seek_completion_sequence > before
            && let Some(at) = sample.last_seek_landing
            && sample.is_playing()
            && sample.position >= destination + Duration::from_millis(550)
        {
            if at.abs_diff(destination) > Duration::from_millis(120) {
                return Err("The calibration seek landed outside its interval");
            }
            break at;
        }
    };
    let ticket = uuid::Uuid::new_v4();
    if !session.stage_recording(ticket, &second) {
        return Err("The next audio item could not be prepared");
    }
    let mut changed = false;
    let resumed = loop {
        if Instant::now() >= limit {
            return Err(if changed {
                "Second recording did not start"
            } else {
                "The recording boundary was not observed"
            });
        }
        std::thread::sleep(Duration::from_millis(20));
        session.request_position_sample();
        session.synchronize_snapshot();
        if let Some(observed) = session.take_recording() {
            if changed || observed != ticket {
                return Err("Unexpected recording transition");
            }
            changed = true;
        }
        let sample = session.snapshot();
        if sample.generation != generation
            || !sample.target.is_audio_only()
            || sample.last_error.is_some()
            || sample.end_reason.is_some()
            || sample.video.is_some()
        {
            return Err(
                "The decoder stopped or changed target during the handoff",
            );
        }
        if changed
            && sample.is_playing()
            && let Some(first) = sample.first_playing_position.as_ref()
            && sample.position >= Duration::from_millis(650)
        {
            if first.position >= Duration::from_secs(1)
                || session.probe_driver() != Some(driver)
            {
                return Err(
                    "The second recording did not start on the original output",
                );
            }
            break first.position;
        }
    };
    session
        .begin_app_shutdown()
        .map_err(|_| "Unable to stop the decoder")?;
    while !session
        .poll_app_shutdown()
        .map_err(|_| "Audio shutdown failed")?
    {
        if Instant::now() >= limit {
            return Err("Audio shutdown timed out");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let bins = peaks
        .map(|(left, right)| format!(" left_bin={left} right_bin={right}"))
        .unwrap_or_default();
    println!(
        "FERREX_AUDIO_PROBE passed target=audio-only output={driver} clock_ms={} seek_ms={}{} next_start_ms={} same_decoder=true stopped=true",
        elapsed.as_millis(),
        landing.as_millis(),
        bins,
        resumed.as_millis()
    );
    Ok(())
}
