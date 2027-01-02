//! The production audio-only session with a real libmpv and no display.
//!
//! Run with `FERREX_TEST_NULL_OUTPUT=1` and `--ignored`. The last test instead
//! needs a machine without any sound output, and that variable unset.
use super::*;
use crate::{
    contract::{MusicGain, StereoSpectrum},
    session::PlaybackSession,
    state::PlayerDomainState,
    video::{open_playback_session_impl, source_playback_availability},
};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

const RATE: u32 = 48_000;

struct Files(PathBuf);

impl Files {
    fn new() -> Self {
        let root = std::env::temp_dir()
            .join(format!("ferrex-audio-only-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn wav(&self, name: &str, channels: u16, millis: u32) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, wav(channels, millis)).unwrap();
        path
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A quiet square wave in every channel.
fn wav(channels: u16, millis: u32) -> Vec<u8> {
    waves(channels, millis, |_, _| 50)
}

/// The same with half a period, in frames, for each channel and frame.
fn waves(
    channels: u16,
    millis: u32,
    half: impl Fn(u16, u32) -> u32,
) -> Vec<u8> {
    let frames = RATE / 1000 * millis;
    let block = channels * 2;
    let size = frames * u32::from(block);
    let mut data = Vec::with_capacity(size as usize + 44);
    data.extend(b"RIFF");
    data.extend((36 + size).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16_u32.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(channels.to_le_bytes());
    data.extend(RATE.to_le_bytes());
    data.extend((RATE * u32::from(block)).to_le_bytes());
    data.extend(block.to_le_bytes());
    data.extend(16_u16.to_le_bytes());
    data.extend(b"data");
    data.extend(size.to_le_bytes());
    for frame in 0..frames {
        for channel in 0..channels {
            let up = match half(channel, frame) {
                0 => None,
                half => Some(frame / half % 2 == 0),
            };
            let value: i16 = up.map_or(0, |up| if up { 8000 } else { -8000 });
            data.extend(value.to_le_bytes());
        }
    }
    data
}

fn song(path: &Path) -> PlaybackSource {
    PlaybackSource::new(url::Url::from_file_path(path).unwrap())
        .with_audio_only(true)
}

/// The production opener, with whatever renderer `state` has.
fn open(
    state: &mut PlayerDomainState,
    source: &PlaybackSource,
) -> Result<PlaybackSession, PlaybackError> {
    state.playback_generation = state.playback_generation.next().unwrap();
    open_playback_session_impl(
        source,
        Duration::ZERO,
        state.playback_generation,
        BackendRequest::Auto,
        #[cfg(feature = "mpv-vulkan-composited")]
        state.mpv_vulkan_compositor.as_ref(),
    )
}

pub(super) fn until(
    session: &mut PlaybackSession,
    what: &str,
    mut done: impl FnMut(&mut PlaybackSession) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        session.synchronize_snapshot();
        if done(session) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "waited for {what}: {:?}",
            session.snapshot()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn plays(session: &mut PlaybackSession) -> bool {
    session.snapshot().state == PlaybackState::Playing
        && session.snapshot().first_playing_position.is_some()
}

pub(super) fn null_output() {
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
}

#[test]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_plays_beside_a_busy_renderer_and_again_after_stop() {
    null_output();
    let files = Files::new();
    let source = song(&files.wav("song.wav", 2, 3000));
    let mut state = PlayerDomainState::default();
    #[cfg(feature = "mpv-vulkan-composited")]
    let broker = Arc::new(MpvVulkanCompositorBroker::new());
    #[cfg(feature = "mpv-vulkan-composited")]
    let _device = broker
        .register_device(Arc::new(crate::vulkan_compositor::ReadyTestDevice))
        .unwrap();
    #[cfg(feature = "mpv-vulkan-composited")]
    {
        broker.hold_for_test(true);
        state.mpv_vulkan_compositor = Some(broker.clone());
    }

    for _ in 0..2 {
        assert_eq!(
            source_playback_availability(&state, BackendRequest::Auto, true),
            Ok(())
        );
        let mut session = open(&mut state, &source).unwrap();
        assert!(session.snapshot().target.is_audio_only());
        until(&mut session, "sound", plays);
        assert_eq!(session.snapshot().generation, state.playback_generation);
        assert!(session.snapshot().video.is_none());
        let output = session.diagnostics().output;
        assert_ne!(output.vo_configured, Some(true));

        session.set_paused(true);
        until(&mut session, "a pause", |s| s.snapshot().is_paused());
        let landing = seek(&mut session, 1000);
        assert!(session.snapshot().is_paused());
        assert!(landing <= Duration::from_millis(1050), "{landing:?}");
        session.set_paused(false);
        until(&mut session, "sound after the seek", |s| {
            s.snapshot().position > Duration::from_millis(1100)
        });

        // The production stop, which also joins the decoder.
        state.video_opt = Some(session);
        state.stop_native_playback();
        assert!(state.video_opt.is_none());
    }

    let mut session = open(&mut state, &source).unwrap();
    until(&mut session, "the end", |s| {
        s.snapshot().state == PlaybackState::Ended
    });
    assert_eq!(session.snapshot().end_reason, Some(EndReason::Eof));
}

/// Where mpv says that a seek landed.
fn seek(session: &mut PlaybackSession, millis: u64) -> Duration {
    let before = session.snapshot().last_seek_completion_sequence;
    session.seek(Duration::from_millis(millis), true).unwrap();
    until(session, "the seek", |s| {
        s.snapshot().last_seek_completion_sequence > before
            && s.snapshot().last_seek_landing.is_some()
    });
    session.snapshot().last_seek_landing.unwrap()
}

#[test]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_seeks_land_where_they_did_with_a_video_output() {
    null_output();
    let files = Files::new();
    let source = song(&files.wav("song.wav", 2, 6000));
    let landings = [BackendRequest::Auto, BackendRequest::NativeWindowProbe]
        .map(|request| {
            let mut session = crate::video::open_playback_session(
                &source,
                Duration::ZERO,
                SessionGeneration::INITIAL,
                request,
            )
            .unwrap();
            until(&mut session, "sound", |s| {
                plays(s) && s.snapshot().position > Duration::from_millis(400)
            });
            let playing = seek(&mut session, 3000);
            session.set_paused(true);
            until(&mut session, "a pause", |s| s.snapshot().is_paused());
            [playing, seek(&mut session, 1000)]
        });
    eprintln!("[playing, paused] landings, new then old: {landings:?}");
    let [new, old] = landings;
    assert!(
        new[0].abs_diff(Duration::from_secs(3)) < Duration::from_millis(50)
    );
    for (new, old) in new.into_iter().zip(old) {
        assert!(new.abs_diff(old) < Duration::from_millis(40));
    }
}

#[test]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_never_takes_a_video() {
    null_output();
    let files = Files::new();
    let path = files.wav("song.wav", 2, 1000);
    let mut state = PlayerDomainState::default();
    let mut session = open(&mut state, &song(&path)).unwrap();
    let video = PlaybackSource::new(url::Url::from_file_path(&path).unwrap());
    let error = session
        .apply_command(PlaybackCommand::Load(video.clone()))
        .unwrap_err();
    assert_eq!(error.kind, PlaybackErrorKind::UnsupportedOperation);
    for source in [Some(&video), None] {
        let refused = MpvPlaybackAdapter::open_for_target_impl(
            source,
            Duration::ZERO,
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_AUDIO_ONLY,
            #[cfg(feature = "mpv-vulkan-composited")]
            None,
        );
        assert_eq!(
            refused.err().unwrap().kind,
            PlaybackErrorKind::BackendUnavailable
        );
    }
}

#[test]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_keeps_every_channel_without_drawing_a_spectrum() {
    null_output();
    let files = Files::new();
    for (channels, analyzed) in [(6, false), (2, true)] {
        let source = song(&files.wav("song.wav", channels, 2000))
            .with_listening(MusicGain::Off, Some([1, 2, 3]))
            .with_music_format(Some((channels, RATE)));
        let mut state = PlayerDomainState::default();
        let mut session = open(&mut state, &source).unwrap();
        until(&mut session, "sound", plays);
        assert_eq!(session.spectrum().is_some(), analyzed);
        assert!(session.snapshot().video.is_none());
        assert_ne!(session.diagnostics().output.vo_configured, Some(true));
        let count = property(&mut session, "audio-params/channel-count");
        assert_eq!(count, MpvNode::Int(channels.into()));
        assert_eq!(
            property(&mut session, "lavfi-complex"),
            MpvNode::String(String::new())
        );
    }
}

fn loudest(levels: &[f32]) -> usize {
    (0..levels.len())
        .max_by(|a, b| levels[*a].total_cmp(&levels[*b]))
        .unwrap()
}

/// Levels of sound that has played for a while.
fn levels(session: &mut PlaybackSession) -> StereoSpectrum {
    let mut seen = None;
    let mut count = 0;
    until(session, "levels", |s| {
        if let Some(levels) = s.stereo_spectrum() {
            count += 1;
            seen = Some(levels);
        }
        count > 20
    });
    seen.unwrap()
}

#[test]
#[ignore = "requires Ferrex's own libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_analyzes_each_side_where_it_plays() {
    null_output();
    let files = Files::new();
    let path = files.0.join("song.wav");
    // Left is low and right high. From three seconds on it is the reverse.
    let halves = |channel: u16, frame: u32| {
        if (channel == 0) == (frame < 3 * RATE) {
            120
        } else {
            12
        }
    };
    std::fs::write(&path, waves(2, 6000, halves)).unwrap();
    let mut state = PlayerDomainState::default();
    let mut session = open(&mut state, &song(&path)).unwrap();
    until(&mut session, "sound", plays);
    assert_eq!(session.stereo_analysis_supported(), Some(true));
    assert_eq!(session.stereo_spectrum(), None, "it starts turned off");

    session.set_stereo_analysis(true).unwrap();
    let before = levels(&mut session);
    assert!(loudest(&before.left) + 10 < loudest(&before.right));
    let position = session.position();
    assert!(
        before.at.abs_diff(position) < Duration::from_millis(150),
        "{:?} at {position:?}",
        before.at
    );

    session.seek(Duration::from_secs(4), true).unwrap();
    assert_eq!(session.stereo_spectrum(), None, "of before the seek");
    let after = levels(&mut session);
    assert!(after.epoch > before.epoch);
    assert!(after.at >= Duration::from_secs(4));
    assert!(loudest(&after.right) + 10 < loudest(&after.left));

    session.set_paused(true);
    until(&mut session, "a pause", |s| s.snapshot().is_paused());
    assert_eq!(session.stereo_spectrum(), None);
    session.set_paused(false);
    levels(&mut session);
    session.set_stereo_analysis(false).unwrap();
    session.synchronize_snapshot();
    assert_eq!(session.stereo_spectrum(), None);
}

#[test]
#[ignore = "requires Ferrex's own libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_analyzes_mono_and_surround_and_keeps_their_channels() {
    null_output();
    let files = Files::new();
    // Of 5.1 only the left rear sounds. LFE is the fourth.
    for (channels, sounding) in [(1, 0), (6, 4)] {
        let path = files.0.join("song.wav");
        let halves = |c: u16, _: u32| if c == sounding { 50 } else { 0 };
        std::fs::write(&path, waves(channels, 4000, halves)).unwrap();
        let mut state = PlayerDomainState::default();
        let mut session = open(&mut state, &song(&path)).unwrap();
        session.set_stereo_analysis(true).unwrap();
        until(&mut session, "sound", plays);
        let seen = levels(&mut session);
        assert_eq!(seen.left[loudest(&seen.left)], 1.);
        if channels == 1 {
            for (left, right) in seen.left.iter().zip(&seen.right) {
                assert!((left - right).abs() < 1e-4, "{left} {right}");
            }
        } else {
            assert!(seen.right.iter().all(|level| *level == 0.));
        }
        let count = property(&mut session, "audio-params/channel-count");
        assert_eq!(count, MpvNode::Int(channels.into()));
    }
}

/// Read once, past the adapter. Other events of that moment are lost.
pub(super) fn property(session: &mut PlaybackSession, name: &str) -> MpvNode {
    let worker = session.test_adapter().worker.as_ref().unwrap();
    let id = worker.get_property_async(name, MpvFormat::Node).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        for event in worker.drain_events() {
            if let MpvEvent::AsyncReply(reply) = event
                && reply.id == id
            {
                return reply.result.unwrap().unwrap();
            }
        }
        assert!(Instant::now() < deadline, "no {name}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The local bridge of a library song or download, as mpv sees it.
fn bridge(body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = Arc::new(body);
    // Ends with the test process.
    std::thread::spawn(move || {
        for socket in listener.incoming().map_while(Result::ok) {
            let body = body.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(&socket).lines();
                while lines
                    .next()
                    .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                {
                }
                let mut socket = &socket;
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(&body);
            });
        }
    });
    format!("http://{address}/__ferrex_connect/")
}

#[test]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
fn audio_only_hands_over_to_the_staged_song_with_the_chosen_gain() {
    null_output();
    let base = bridge(wav(2, 1500));
    let source = |name: &str| {
        PlaybackSource::new(format!("{base}{name}").parse().unwrap())
            .with_audio_only(true)
    };
    let mut state = PlayerDomainState::default();
    let mut session = open(&mut state, &source("one")).unwrap();
    until(&mut session, "the first song", plays);

    // Another mode would be wrong for one of the two, until one is chosen.
    let album = source("two").with_listening(MusicGain::Album, None);
    assert!(!session.stage_recording(Uuid::new_v4(), &album));
    let ticket = Uuid::new_v4();
    assert!(session.stage_recording(ticket, &source("two")));
    session.set_music_gain(MusicGain::Track).unwrap();
    assert_eq!(session.take_recording(), None);

    let mut taken = None;
    until(&mut session, "the second song", |s| {
        assert_ne!(s.snapshot().state, PlaybackState::Ended);
        taken = taken.or_else(|| s.take_recording());
        taken.is_some()
    });
    assert_eq!(taken, Some(ticket));
    until(&mut session, "sound of the second song", plays);
    let first = session.snapshot().first_playing_position.clone().unwrap();
    assert!(first.position < Duration::from_millis(700), "{first:?}");

    // The choice also covers a song that asks for another mode.
    let next = Uuid::new_v4();
    assert!(session.stage_recording(next, &album));
    until(&mut session, "the third song", |s| {
        s.take_recording() == Some(next)
    });
    until(&mut session, "sound of the third song", plays);
    assert_eq!(
        property(&mut session, "replaygain"),
        MpvNode::String("track".into())
    );
    until(&mut session, "the end", |s| {
        s.snapshot().state == PlaybackState::Ended
    });
    assert_eq!(session.snapshot().end_reason, Some(EndReason::Eof));
    assert_eq!(session.take_recording(), None);
}

/// Change the mode while the output is already open, and hear it.
#[test]
#[ignore = "requires linked libmpv, and FFmpeg to write the tags"]
fn audio_only_gain_changes_an_open_song() {
    let files = Files::new();
    files.wav("song.wav", 2, 4000);
    let tagged = std::process::Command::new("ffmpeg")
        .current_dir(&files.0)
        .args(["-nostdin", "-v", "error", "-i", "song.wav"])
        .args(["-metadata", "REPLAYGAIN_TRACK_GAIN=-12.04 dB"])
        .args(["-metadata", "REPLAYGAIN_TRACK_PEAK=0.25", "song.flac"])
        .status()
        .unwrap();
    assert!(tagged.success());
    let peak = |gain: MusicGain| {
        let capture = files.0.join(music_gain::mode_name(gain));
        let config = MpvSessionConfig::audio_only()
            .with_option("idle", "yes")
            .with_option("pause", "yes")
            .with_option("ao", "pcm")
            .with_option("ao-pcm-waveheader", "no")
            .with_option("ao-pcm-file", capture.to_str().unwrap())
            .with_option("audio-format", "s16");
        let mut mpv = MpvWorker::spawn(
            MpvFunctionTable::linked(),
            config,
            MpvWorkerConfig::default(),
        )
        .unwrap();
        let source = song(&files.0.join("song.flac")).with_start_paused(true);
        let command = build_load_command_with_preferences(
            &source,
            Duration::ZERO,
            &crate::companion_receiver::selected_start::NativeStartPreferences {
                paused: true,
                ..Default::default()
            },
        )
        .unwrap();
        mpv.command_node_async(music_gain::without_file_gain(command))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut ended = false;
        while !ended {
            for event in mpv.drain_events() {
                match event {
                    MpvEvent::PlaybackRestart => {
                        let mode = music_gain::mode_name(gain);
                        mpv.command_async(["set", "replaygain", mode]).unwrap();
                        mpv.command_async(["set", "pause", "no"]).unwrap();
                    }
                    MpvEvent::EndFile(end) => {
                        assert_eq!(end.reason, MpvEndFileReason::Eof);
                        ended = true;
                    }
                    _ => {}
                }
            }
            assert!(Instant::now() < deadline, "the capture did not finish");
            std::thread::sleep(Duration::from_millis(3));
        }
        mpv.shutdown().unwrap();
        let pcm = std::fs::read(capture).unwrap();
        // The end was still to be decoded when the mode changed.
        pcm[pcm.len() - 9600..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
            .max()
            .unwrap()
    };
    assert_eq!(peak(MusicGain::Off), 8000);
    let quieter = peak(MusicGain::Track);
    assert!((1950..=2050).contains(&quieter), "{quieter}");
}

#[test]
#[ignore = "requires linked libmpv on a machine without any sound output"]
fn audio_only_says_that_there_is_no_sound_output() {
    assert!(std::env::var_os("FERREX_TEST_NULL_OUTPUT").is_none());
    let files = Files::new();
    let source = song(&files.wav("song.wav", 2, 1000));
    let mut state = PlayerDomainState::default();
    let mut session = open(&mut state, &source).unwrap();
    until(&mut session, "the failure", |s| {
        s.snapshot().state == PlaybackState::Failed
    });
    let error = session.snapshot().last_error.clone().unwrap();
    assert_eq!(error.kind, PlaybackErrorKind::BackendInitialization);
    assert!(error.message.contains("sound output"), "{}", error.message);
}
