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
        if self.gapless.pending.is_some()
            || self.gapless.accepted.is_some()
            || self.gapless.started.is_some()
            || self.gapless.ended.is_some()
            || self.playing.is_some()
            || self.snapshot.state != PlaybackState::Playing
            || self.snapshot.first_playing_position.is_none()
            || self.snapshot.video.is_some()
            || source.spectrum.is_some()
            || !source.audio_only()
            || !source.is_direct_bridge()
        {
            return false;
        }
        let Some(append) = append_command(source) else {
            return false;
        };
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
    use std::{fs, process::Command, time::Instant};
    const TRACKS: usize = 101;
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
    let capture = root.join("captured.pcm");
    let config = MpvSessionConfig::native_window()
        .with_option("vo", "null")
        .with_option("ao", "pcm")
        .with_option("ao-pcm-file", capture.to_str().unwrap())
        .with_option("ao-pcm-waveheader", "no")
        .with_option("ao-pcm-append", "no")
        .with_option("audio-format", "s16")
        .with_option("audio-channels", "stereo")
        .with_option("idle", "yes")
        .with_option("keep-open", "no")
        .with_option("force-window", "no");
    let mut mpv = MpvWorker::spawn(
        MpvFunctionTable::linked(),
        config,
        MpvWorkerConfig::default(),
    )
    .unwrap();
    let source = |i| {
        PlaybackSource::new(
            url::Url::from_file_path(root.join(format!("{i:03}.flac")))
                .unwrap(),
        )
        .with_audio_only(true)
    };
    let first = build_load_command_with_preferences(
        &source(0),
        Duration::ZERO,
        &crate::companion_receiver::selected_start::NativeStartPreferences {
            paused: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut pending = std::collections::HashSet::new();
    pending.insert(mpv.command_node_async(first).unwrap());
    for i in 1..TRACKS {
        let command = append_command(&source(i)).unwrap();
        pending.insert(mpv.command_node_async(command).unwrap());
    }
    let mut started = false;
    let mut loaded = false;
    let mut count = 0;
    let began = Instant::now();
    while count < TRACKS {
        for event in mpv.drain_events() {
            match event {
                MpvEvent::FileLoaded => loaded = true,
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
    let bytes = fs::read(&capture).unwrap();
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
        "Matched {} frames across {} FLAC boundaries at 48 kHz",
        bytes.len() / 4,
        count - 1
    );
}
