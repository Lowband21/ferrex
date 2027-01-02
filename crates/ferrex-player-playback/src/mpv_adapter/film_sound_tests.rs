//! Where a film is, by a real libmpv.
//!
//! Run with `FERREX_TEST_NULL_OUTPUT=1`, `--ignored` and, in
//! `FERREX_TRANSFER_SMOKE_MEDIA`, a film of 24 s at 24 pictures a second
//! whose sound ends after 14 s.
use super::{
    audio_only_tests::{null_output, plays, until},
    *,
};
use crate::{session::PlaybackSession, video::open_playback_session};
use std::time::Instant;

fn film() -> PlaybackSession {
    null_output();
    let path = std::env::var_os("FERREX_TRANSFER_SMOKE_MEDIA")
        .expect("a film of 24 s with 14 s of sound");
    let source =
        PlaybackSource::new(url::Url::from_file_path(path).expect("a path"));
    let mut session = open_playback_session(
        &source,
        Duration::ZERO,
        SessionGeneration::INITIAL,
        BackendRequest::NativeWindowProbe,
    )
    .expect("libmpv");
    until(&mut session, "the film", plays);
    session
}

/// One of mpv's own clocks, in seconds, and when it was read.
fn clock(session: &mut PlaybackSession, name: &str) -> (Instant, f64) {
    let worker = session.test_adapter().worker.as_ref().unwrap();
    let id = worker.get_property_async(name, MpvFormat::Double).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        for event in worker.drain_events() {
            if let MpvEvent::AsyncReply(reply) = event
                && reply.id == id
            {
                let node = reply.result.unwrap();
                return (reply.received_at, node_f64(node.as_ref()).unwrap());
            }
        }
        assert!(Instant::now() < deadline, "no {name}");
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn since(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64()
        - from.saturating_duration_since(to).as_secs_f64()
}

/// Reads the position as a party does, and then `name` from mpv. How far the
/// first is ahead of the second, in milliseconds.
fn ahead(session: &mut PlaybackSession, name: &str) -> f64 {
    let asked = Instant::now();
    session.request_position_sample();
    // Where the sound has ended, the picture is asked for next.
    let mut read = None;
    until(session, "a position", |s| {
        let sample = s.snapshot().native_sample.clone();
        read = sample.filter(|sample| sample.requested_at >= asked);
        read.is_some()
    });
    let read = read.unwrap();
    let (at, actual) = clock(session, name);
    (read.position.as_secs_f64() + since(read.sampled_at, at) - actual) * 1e3
}

fn sorted(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    values
}

#[test]
#[ignore = "requires linked libmpv, FERREX_TEST_NULL_OUTPUT=1 and a film with sound in FERREX_TRANSFER_SMOKE_MEDIA"]
fn a_film_is_read_by_its_sound_and_not_by_the_next_picture() {
    let mut session = film();
    let sound =
        sorted((0..150).map(|_| ahead(&mut session, "audio-pts")).collect());
    let (middle, worst) = (sound[75], sound[0].abs().max(sound[149].abs()));
    // What the sample was before, for comparison.
    let picture = sorted(
        (0..150)
            .map(|_| {
                let (at, sound) = clock(&mut session, "audio-pts");
                let (shown, picture) = clock(&mut session, "time-pos");
                std::thread::sleep(Duration::from_millis(7));
                (picture - sound - since(at, shown)) * 1e3
            })
            .collect(),
    );
    eprintln!(
        "ahead of the sound by {middle:.2} ms, at worst {worst:.2} ms; the picture by up to {:.1} ms",
        picture[142]
    );
    assert!(middle.abs() < 1.5 && worst < 12.0, "{sound:?}");
    assert!(picture[142] > 25.0, "{picture:?}");
}

#[test]
#[ignore = "requires linked libmpv, FERREX_TEST_NULL_OUTPUT=1 and a film with sound in FERREX_TRANSFER_SMOKE_MEDIA"]
fn a_film_is_still_read_where_it_has_no_sound() {
    let mut session = film();
    session.seek(Duration::from_secs(17), true).unwrap();
    until(&mut session, "the silent part", |s| {
        plays(s) && s.snapshot().position > Duration::from_millis(17_200)
    });
    let silent =
        sorted((0..40).map(|_| ahead(&mut session, "time-pos")).collect());
    // Two reads of the same picture, or of one and the next.
    assert!(silent[0] > -60.0 && silent[39] < 60.0, "{silent:?}");

    session.set_paused(true);
    until(&mut session, "the pause", |s| {
        s.snapshot().state == PlaybackState::Paused
    });
    let parked = ahead(&mut session, "time-pos");
    assert!((-1.0..80.0).contains(&parked), "{parked}");
}

#[test]
#[ignore = "requires linked libmpv, FERREX_TEST_NULL_OUTPUT=1 and a film with sound in FERREX_TRANSFER_SMOKE_MEDIA"]
fn a_pace_moves_the_sound_and_not_the_speed_that_a_viewer_sees() {
    let mut session = film();
    // How much the film gains on the wall clock in two seconds, in
    // milliseconds, by the sound itself.
    let gains = |session: &mut PlaybackSession| {
        let (from, start) = clock(session, "audio-pts");
        std::thread::sleep(Duration::from_secs(2));
        session.synchronize_snapshot();
        let (to, end) = clock(session, "audio-pts");
        (end - start - since(from, to)) * 1e3
    };
    let setting = |session: &mut PlaybackSession, name: &str| {
        super::audio_only_tests::property(session, name)
    };
    let before = gains(&mut session);
    session.set_pace(1_000);
    // Long enough for mpv to say that it plays at 1.001 times the speed.
    let asked = Instant::now();
    until(&mut session, "the pace", |s| {
        assert_eq!(s.snapshot().speed, 1.0);
        asked.elapsed() > Duration::from_millis(400)
    });
    let (_, native) = clock(&mut session, "speed");
    assert!((native - 1.001).abs() < 1e-9, "{native}");
    let faster = gains(&mut session) - before;
    assert!((1.4..2.6).contains(&faster), "{faster} ms of 2");
    assert_eq!(session.snapshot().speed, 1.0);
    assert_eq!(
        setting(&mut session, "audio-pitch-correction"),
        MpvNode::Bool(false)
    );

    // A speed of somebody's own keeps the pitch of voices again.
    session.set_pace(0);
    session.set_speed(1.25).unwrap();
    until(&mut session, "the speed", |s| s.snapshot().speed == 1.25);
    assert_eq!(
        setting(&mut session, "audio-pitch-correction"),
        MpvNode::Bool(true)
    );
}
