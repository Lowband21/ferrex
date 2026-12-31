//! Keep mpv's audio device open across a confirmed pair of recordings.
//! Only one upcoming occurrence can be armed, never the rest of a queue.
//! A playlist request or observed position alone cannot finish a recording.
use super::*;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Handoff {
    pending: Option<Uuid>,
    accepted: Option<Uuid>,
    ended: Option<Uuid>,
    started: Option<Uuid>,
}

impl Handoff {
    pub(super) fn reply(&mut self, id: Uuid, ok: bool) {
        if self.pending == Some(id) {
            self.pending = None;
            self.accepted = ok.then_some(id);
        }
    }

    fn eof(&mut self) -> bool {
        self.pending = None;
        self.ended = self.accepted.take();
        self.ended.is_some()
    }

    fn begins(&mut self) -> bool {
        let Some(ticket) = self.ended.take() else {
            return false;
        };
        self.started = Some(ticket);
        true
    }
}

fn append_command(source: &PlaybackSource) -> Option<MpvNode> {
    let MpvNode::Array(mut parts) = build_load_command_with_preferences(
        source,
        Duration::ZERO,
        &Default::default(),
    )
    .ok()?
    else {
        return None;
    };
    let MpvNode::Map(options) = parts.get_mut(4)? else {
        return None;
    };
    // A user pause racing this command still wins at the boundary.
    options.retain(|(key, _)| key != "pause");
    parts[2] = MpvNode::String("append".into());
    Some(MpvNode::Array(parts))
}

impl MpvPlaybackAdapter {
    pub(crate) fn stage_recording(
        &mut self,
        id: Uuid,
        source: &PlaybackSource,
    ) -> bool {
        let source = &*without_picture(self.snapshot.target, source);
        if self.gapless.pending.is_some()
            || self.gapless.accepted.is_some()
            || self.gapless.started.is_some()
            || self.gapless.ended.is_some()
            || self.playing.is_some()
            || self.snapshot.state != PlaybackState::Playing
            || self.snapshot.first_playing_position.is_none()
            || self.snapshot.video.is_some()
            || self.meter.is_some() != source.spectrum.is_some()
            || (source.spectrum.is_some() && meter::layout(source).is_none())
            || !source.audio_only()
            || !self.gain_admits(source)
            || !source.is_direct_bridge()
        {
            return false;
        }
        let Some(mut append) = append_command(source) else {
            return false;
        };
        if self.snapshot.target.is_audio_only() {
            append = music_gain::without_file_gain(append);
        }
        self.redactor.replace_source(source);
        let Ok(worker) = self.worker() else {
            return false;
        };
        let request = worker.command_node_async(append);
        if self
            .track_request(request, PendingAction::AppendRecording(id))
            .is_err()
        {
            return false;
        }
        self.gapless.pending = Some(id);
        true
    }

    pub(crate) fn clear_recording(&mut self) -> bool {
        if self.gapless.started.is_some() || self.gapless.ended.is_some() {
            // Already crossing. The caller needs to retire the decoder.
            return false;
        }
        let queued = self.gapless.pending.take().is_some()
            || self.gapless.accepted.take().is_some();
        if !queued {
            return true;
        }
        let Ok(worker) = self.worker() else {
            return false;
        };
        let request = worker.command_async(["playlist-clear"]);
        self.track_request(
            request,
            PendingAction::Control("clear next recording"),
        )
        .is_ok()
    }

    pub(crate) fn take_recording(&mut self) -> Option<Uuid> {
        self.gapless.started.take()
    }

    pub(super) fn audio_boundary(&mut self, event: &MpvEvent) -> bool {
        match event {
            MpvEvent::EndFile(end)
                if end.reason == MpvEndFileReason::Eof
                    && self.snapshot.first_playing_position.is_some()
                    && self.gapless.eof() =>
            {
                self.record(PlaybackEvent::StateChanged(
                    PlaybackState::Loading,
                ));
                return true;
            }
            MpvEvent::StartFile { .. } if self.gapless.begins() => {
                self.snapshot.native_sample = None;
                self.snapshot.position = Duration::ZERO;
                self.snapshot.first_playing_position = None;
                self.snapshot.last_position_sequence = None;
                self.snapshot.last_seek_completion_sequence = None;
                self.snapshot.last_seek_landing = None;
                self.snapshot.last_rejected_seek = None;
                self.snapshot.film_reload = None;
                // Never leave old capabilities on mpv's playlist.
                if let Ok(worker) = self.worker() {
                    let request = worker.command_async(["playlist-clear"]);
                    let _ = self.track_request(
                        request,
                        PendingAction::Control("retire recording"),
                    );
                }
            }
            MpvEvent::Idle if self.gapless.ended.take().is_some() => {
                self.record(PlaybackEvent::Ended(EndReason::Eof));
            }
            MpvEvent::EndFile(_) | MpvEvent::Shutdown => {
                self.gapless.pending = None;
                self.gapless.accepted = None;
                self.gapless.ended = None;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_continuation_requires_accepted_append_eof_and_next_start() {
        let one = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut next = Handoff {
            pending: Some(one),
            ..Default::default()
        };
        next.reply(other, true);
        assert!(!next.eof());
        next.reply(one, true);
        assert!(!next.begins());
        next.pending = Some(other);
        next.reply(other, false);
        assert!(!next.eof());
        next.pending = Some(one);
        next.reply(one, true);
        assert!(!next.begins());
        assert!(next.eof());
        assert!(next.begins());
        assert_eq!(next.started.take(), Some(one));
        assert!(!next.begins());
    }
}

/// Exercise the production load options against a raw, deterministic sink.
/// This isolates decoder and sink continuity from the two-item server test,
/// which exercises authorization, navigation and checkpoint ownership.
#[cfg(all(test, feature = "mpv", target_os = "linux"))]
#[test]
#[ignore = "writes a short synthetic FLAC sequence and captures the decoded output using libmpv"]
fn catalog_continuous_pcm() {
    compare_pcm::<101>(false)
}

/// Verify the production visualizer through mpv. Capture real meter
/// readings and every decoded stereo frame in one uninterrupted sink.
#[cfg(all(test, feature = "mpv", target_os = "linux"))]
#[test]
#[ignore = "requires libmpv with FFmpeg audio filters and a PCM sink"]
fn catalog_spectrum_continuous_pcm() {
    compare_pcm::<101>(true)
}

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
fn compare_pcm<const TRACKS: usize>(spectrum: bool) {
    use std::{fs, process::Command};
    const FRAMES: usize = 23_040;
    let root =
        std::env::temp_dir().join(format!("ferrex-pcm-{}", Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let mut signal = Vec::<u8>::with_capacity(TRACKS * FRAMES * 4);
    for i in 0..TRACKS * FRAMES {
        let offset = i % FRAMES;
        let impulse = offset == 0 || offset + 1 == FRAMES || i % 181 == 0;
        let value = if impulse {
            (i % 12_000 + 400) as i16
        } else {
            0
        };
        signal.extend(value.to_le_bytes());
        signal.extend((-value).to_le_bytes());
    }
    // Keep the encoder's terminal metadata packet in the last file.
    // A periodic segment duration can start an extra empty FLAC at EOF.
    let boundaries = (1..TRACKS)
        .map(|n| {
            let ms = n * FRAMES / 48;
            format!("{}.{:03}", ms / 1000, ms % 1000)
        })
        .collect::<Vec<_>>()
        .join(",");
    fs::write(root.join("signal.pcm"), &signal).unwrap();
    let output = Command::new("ffmpeg")
        .current_dir(&root)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
            "signal.pcm",
            "-c:a",
            "flac",
            "-frame_size",
            "4608",
            "-f",
            "segment",
            "-reset_timestamps",
            "1",
            "-segment_times",
            &boundaries,
            "%03d.flac",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|s| s == "flac"))
        .count();
    assert_eq!(files, TRACKS);
    let bytes =
        capture_pcm(&root, "flac", TRACKS, Duration::ZERO, &[], spectrum);
    assert_eq!(
        bytes.len(),
        signal.len(),
        "rendered a different number of samples"
    );
    assert!(
        bytes == signal,
        "first changed byte at {:?}",
        bytes.iter().zip(&signal).position(|(a, b)| a != b)
    );
    eprintln!(
        "Matched {} frames across {} FLAC boundaries at 48 kHz, spectrum={spectrum}",
        bytes.len() / 4,
        TRACKS - 1
    );
}

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
fn capture_pcm(
    root: &std::path::Path,
    extension: &str,
    tracks: usize,
    start: Duration,
    clocks: &[crate::contract::AacClock],
    spectrum: bool,
) -> Vec<u8> {
    use std::{fs, time::Instant};
    let capture =
        root.join(format!("captured-{}-{spectrum}.pcm", start.as_millis()));
    let config = MpvSessionConfig::audio_only()
        .with_option("ao", "pcm")
        .with_option("ao-pcm-file", capture.to_str().unwrap())
        .with_option("ao-pcm-waveheader", "no")
        .with_option("ao-pcm-append", "no")
        .with_option("audio-format", "s16")
        .with_option("audio-channels", "stereo")
        .with_option("idle", "yes")
        .with_option("keep-open", "no");
    let mut mpv = MpvWorker::spawn(
        MpvFunctionTable::linked(),
        config,
        MpvWorkerConfig::default(),
    )
    .unwrap();
    let mut observed = 0;
    if spectrum {
        mpv.observe_property(meter::PROPERTY, MpvFormat::Node)
            .unwrap();
    } else {
        // The stereo analysis must not change a sample either.
        mpv.set_property_async("ferrex-audio-tap", MpvNode::Bool(true))
            .unwrap();
    }
    let source = |i| {
        PlaybackSource::new(
            url::Url::from_file_path(root.join(format!("{i:03}.{extension}")))
                .unwrap(),
        )
        .with_audio_only(true)
        .with_listening(
            crate::contract::MusicGain::Off,
            spectrum.then_some([229, 93, 10]),
        )
        .with_music_format(Some((2, clocks.first().map_or(48_000, |c| c.rate))))
        .with_aac_clock(if clocks.is_empty() {
            None
        } else {
            Some(clocks[i % clocks.len()])
        })
    };
    let first = build_load_command_with_preferences(
        &source(0),
        start,
        &crate::companion_receiver::selected_start::NativeStartPreferences {
            paused: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut pending = std::collections::HashSet::new();
    pending.insert(mpv.command_node_async(first).unwrap());
    for i in 1..tracks {
        let command = append_command(&source(i)).unwrap();
        pending.insert(mpv.command_node_async(command).unwrap());
    }
    let mut started = false;
    let mut loaded = false;
    let mut count = 0;
    let began = Instant::now();
    while count < tracks {
        for event in mpv.drain_events() {
            match event {
                MpvEvent::FileLoaded => loaded = true,
                MpvEvent::PropertyChanged(change)
                    if change.name == meter::PROPERTY =>
                {
                    if meter::levels(change.value.as_ref())
                        .is_some_and(|v| v.bands.iter().any(|n| *n > 0.))
                    {
                        observed += 1;
                    }
                }
                MpvEvent::AsyncReply(reply) => {
                    assert!(
                        reply.result.is_ok(),
                        "libmpv rejected a playlist command"
                    );
                    pending.remove(&reply.id);
                }
                MpvEvent::EndFile(end) => {
                    assert_eq!(end.reason, MpvEndFileReason::Eof);
                    count += 1;
                }
                _ => {}
            }
        }
        if loaded && pending.is_empty() && !started {
            mpv.command_async(["set", "pause", "no"]).unwrap();
            started = true;
        }
        assert!(
            began.elapsed() < Duration::from_secs(75),
            "stalled after {count} files"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
    mpv.shutdown().unwrap();
    let bytes = fs::read(capture).unwrap();
    if spectrum {
        eprintln!(
            "Desktop spectrum reported {observed} frames, captured {} audio frames from {count} tracks",
            bytes.len() / 4
        );
        // A short resumed capture runs without a clock and may finish
        // before even one observation reaches the polling thread.
        if start.is_zero() {
            assert!(observed > 0, "no non-silent frequency readings");
        }
    }
    bytes
}

/// Check decoder delay and trailing padding on independent encodes, not
/// cuts from one bitstream. The short impulses contain no musical content.
/// Durations fall between both millisecond ticks and codec block boundaries.
/// Capturing PCM never opens a real sound card.
#[cfg(all(test, feature = "mpv", target_os = "linux"))]
#[test]
#[ignore = "requires libmpv and FFmpeg with libmp3lame, libopus and AAC"]
fn catalog_continuous_compressed() {
    use std::{fs, process::Command};
    const TRACKS: usize = 101;
    const LENGTHS: [usize; 3] = [11_913, 11_153, 12_279];
    let root = std::env::temp_dir()
        .join(format!("ferrex-compressed-{}", Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let mut probes = vec![];
    let mut length = 0;
    for index in 0..TRACKS {
        let n = LENGTHS[index % LENGTHS.len()];
        probes.extend([length + 85, length + n - 86]);
        length += n;
    }
    let mut failures = vec![];
    for (ext, rate) in [
        ("mp3", 48000usize),
        ("opus", 48000),
        ("m4a", 48000),
        ("m4a", 44100),
    ] {
        let hz = rate.to_string();
        let encoder: &[&str] = match ext {
            "mp3" => &["-c:a", "libmp3lame", "-q:a", "2"],
            "opus" => &["-c:a", "libopus", "-b:a", "128k"],
            _ => &[
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-ar",
                &hz,
                "-b:a",
                "128k",
                "-movie_timescale",
                &hz,
                "-movflags",
                "+faststart",
                "-f",
                "ipod",
            ],
        };
        let dir = root.join(format!("{ext}-{rate}"));
        let mut clocks = Vec::new();
        fs::create_dir(&dir).unwrap();
        for (i, &frames) in LENGTHS.iter().enumerate() {
            let mut raw = vec![0_u8; frames * 4];
            for at in [85, frames - 86] {
                let v = 22000_i16.to_le_bytes();
                raw[at * 4..at * 4 + 4]
                    .copy_from_slice(&[v[0], v[1], v[0], v[1]]);
            }
            fs::write(dir.join("source.pcm"), raw).unwrap();
            let output = Command::new("ffmpeg")
                .current_dir(&dir)
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "s16le",
                    "-ar",
                    &hz,
                    "-ac",
                    "2",
                    "-i",
                    "source.pcm",
                    "-vn",
                    "-threads",
                    "1",
                ])
                .args(encoder)
                .arg(format!("{i:03}.{ext}"))
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{ext} encoder: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if ext == "m4a" {
                use crate::contract::AacClock;
                let path = dir.join(format!("{i:03}.{ext}"));
                let clock = if rate == 48000 {
                    // The conversion reads the same small header as the
                    // desktop stream and encrypted download code.
                    AacClock::converted(&fs::read(&path).unwrap())
                        .expect("movie clock")
                } else {
                    let probe = Command::new("ffprobe")
                        .args([
                            "-v",
                            "error",
                            "-select_streams",
                            "a:0",
                            "-show_entries",
                            "stream=duration_ts",
                            "-of",
                            "default=nk=1:nw=1",
                        ])
                        .arg(&path)
                        .output()
                        .unwrap();
                    assert!(probe.status.success());
                    let count = std::str::from_utf8(&probe.stdout)
                        .unwrap()
                        .trim()
                        .parse::<u64>()
                        .unwrap();
                    let ms = ((frames * 1000 + rate / 2) / rate) as u64;
                    AacClock::source(count, rate as u32, Some(ms))
                        .expect("source clock")
                };
                assert_eq!(
                    (clock.frames, clock.rate),
                    (frames as u64, rate as u32)
                );
                clocks.push(clock);
            }
        }
        for n in LENGTHS.len()..TRACKS {
            let i = n % LENGTHS.len();
            fs::hard_link(
                dir.join(format!("{i:03}.{ext}")),
                dir.join(format!("{n:03}.{ext}")),
            )
            .unwrap();
        }
        for spectrum in [false, true] {
            let bytes = capture_pcm(
                &dir,
                ext,
                TRACKS,
                Duration::ZERO,
                &clocks,
                spectrum,
            );
            let frames = bytes.len() / 4;
            // Lossy coding changes amplitude. Check both sides of each join
            // against the source clock as well as the total number of frames.
            let aligned = aligned_impulses(&bytes, &probes, 0);
            eprintln!(
                "{ext} at {rate} Hz, spectrum={spectrum}: {frames}/{length} stereo frames, {aligned}/{} impulses on time across {} joins",
                probes.len(),
                TRACKS - 1
            );
            if bytes.len() != length * 4 || aligned != probes.len() {
                failures.push((ext, rate, spectrum, frames, aligned));
            }
            if ext == "m4a" {
                // A seek starts inside the first file. A filter that counted
                // emitted samples from zero would append the first tail again.
                let skipped = rate / 10;
                let resumed = capture_pcm(
                    &dir,
                    ext,
                    3,
                    Duration::from_millis(100),
                    &clocks,
                    spectrum,
                );
                let wanted = LENGTHS.iter().sum::<usize>() - skipped;
                let matched =
                    aligned_impulses(&resumed, &probes[1..6], skipped);
                eprintln!(
                    "resumed {ext} at {rate} Hz, spectrum={spectrum}: {}/{wanted} frames, {matched}/5 on time",
                    resumed.len() / 4
                );
                if resumed.len() != wanted * 4 || matched != 5 {
                    failures.push((
                        ext,
                        rate,
                        spectrum,
                        resumed.len() / 4,
                        matched,
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "lossy trim differs from the source clock: {failures:?}"
    );
}

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
fn aligned_impulses(pcm: &[u8], probes: &[usize], skipped: usize) -> usize {
    let mut aligned = 0;
    for (index, &at) in probes.iter().enumerate() {
        let expected = at - skipped;
        let peak = |radius: i32| {
            (-radius..=radius)
                .filter_map(|delta| {
                    let offset =
                        expected.checked_add_signed(delta as isize)? * 4;
                    let v = pcm.get(offset..offset + 4)?;
                    let left = i16::from_le_bytes([v[0], v[1]]).unsigned_abs();
                    let right = i16::from_le_bytes([v[2], v[3]]).unsigned_abs();
                    Some((left.min(right), delta))
                })
                .max()
                .unwrap_or((0, 0))
        };
        if peak(3).0 > 1200 {
            aligned += 1;
        } else if index - aligned < 5 {
            let (level, shift) = peak(80);
            eprintln!(
                "Missing impulse {index} at frame {expected}. Nearby stereo peak {level} at {shift:+} frames."
            );
        }
    }
    aligned
}
