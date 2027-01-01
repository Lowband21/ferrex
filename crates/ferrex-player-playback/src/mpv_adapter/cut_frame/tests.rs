use std::time::Instant;

use ferrex_player_mpv::{MpvEndFile, MpvFrameColor, MpvObservationId};

use super::{super::companion_controls::tests::fixture, *};

fn frame(shade: u8) -> MpvFrame {
    MpvFrame {
        width: 1,
        height: 1,
        rgba: vec![shade; 4],
    }
}

fn reply(request: MpvFrameRequest, frame: Option<MpvFrame>) -> MpvFrameReply {
    MpvFrameReply {
        token: request.token,
        frame,
    }
}

fn says(name: &str, value: MpvNode) -> MpvEvent {
    MpvEvent::PropertyChanged(MpvPropertyChange {
        id: MpvObservationId::new(1),
        name: name.into(),
        value: Some(value),
        registered: true,
    })
}

fn map(fields: &[(&str, MpvNode)]) -> MpvNode {
    let fields = fields.iter();
    MpvNode::Map(fields.map(|(k, v)| ((*k).into(), v.clone())).collect())
}

/// An ordinary picture, apart from this.
fn picture(changes: &[(&str, MpvNode)]) -> MpvEvent {
    let mut fields = [
        ("w", 1920),
        ("h", 1080),
        ("dw", 1920),
        ("dh", 1080),
        ("crop-x", 0),
        ("crop-y", 0),
        ("crop-w", 1920),
        ("crop-h", 1080),
        ("rotate", 0),
    ]
    .map(|(key, value)| (key, MpvNode::Int(value)))
    .to_vec();
    for (key, value) in [
        ("colormatrix", "bt.709"),
        ("primaries", "bt.709"),
        ("gamma", "bt.1886"),
    ] {
        fields.push((key, value.into()));
    }
    for (key, value) in changes {
        fields.retain(|(name, _)| name != key);
        fields.push((*key, value.clone()));
    }
    says("video-out-params", map(&fields))
}

/// In the middle of a film, but without an mpv to ask.
fn playing() -> MpvPlaybackAdapter {
    let mut adapter = fixture();
    adapter.mapper.first_restart = Some((EventSequence::FIRST, Instant::now()));
    adapter.handle_event(picture(&[]));
    assert!(adapter.has_cut_frame());
    adapter
}

#[cfg(feature = "mpv-vulkan-composited")]
#[test]
fn a_presented_copy_yields_to_seek_replacement_and_timeout() {
    fn start(
        cut: &mut CutFrames,
        tag: u64,
    ) -> tokio::sync::oneshot::Sender<(u32, u32, Vec<u8>)> {
        let (reply, result) = tokio::sync::oneshot::channel();
        cut.presented = Some(Presented {
            token: cut.ask(tag).unwrap().token,
            requested: std::time::Instant::now(),
            result,
        });
        reply
    }
    let mut adapter = playing();
    let cut = &mut adapter.cut;
    let reply = start(cut, 10);
    assert!(cut.presented_reply().is_none());
    reply.send((1, 1, vec![1, 2, 3, 255])).unwrap();
    let frame = cut.presented_reply().unwrap();
    cut.follow(&MpvEvent::Seek);
    cut.answer(frame);
    assert!(cut.done.is_none());

    let reply = start(cut, 20);
    cut.forget();
    assert!(reply.is_closed());

    let reply = start(cut, 30);
    cut.presented.as_mut().unwrap().requested -=
        std::time::Duration::from_secs(1);
    let expired = cut.presented_reply().unwrap();
    cut.answer(expired);
    assert!(reply.is_closed());
    assert!(cut.done.is_none());

    drop(start(cut, 40));
    let closed = cut.presented_reply().unwrap();
    cut.answer(closed);
    assert!(cut.done.is_none());

    let reply = start(cut, 50);
    reply.send((1, 1, vec![3, 2, 1, 255])).unwrap();
    let frame = cut.presented_reply().unwrap();
    cut.answer(frame);
    let (tag, frame) = cut.done.take().unwrap();
    assert_eq!(tag, 50);
    assert_eq!(frame.rgba, [3, 2, 1, 255]);
}

#[test]
fn only_one_request_is_out_at_a_time() {
    let mut adapter = playing();
    let cut = &mut adapter.cut;
    let first = cut.ask(40).unwrap();
    assert_eq!((first.max_width, first.max_height), (960, 540));
    assert_eq!(cut.ask(41), None);
    // This answers something else.
    cut.answer(MpvFrameReply {
        token: first.token + 1,
        frame: Some(frame(1)),
    });
    assert_eq!(cut.ask(41), None);
    assert_eq!(cut.done, None);
    cut.answer(reply(first, Some(frame(2))));
    assert_eq!(cut.done, Some((40, frame(2))));

    // A failure ends a request as well. What was there before stays.
    let second = cut.ask(41).unwrap();
    assert_ne!(second.token, first.token);
    cut.answer(reply(second, None));
    assert_eq!(cut.done, Some((40, frame(2))));
    let third = cut.ask(42).unwrap();
    cut.answer(reply(third, Some(frame(3))));
    assert_eq!(cut.done, Some((42, frame(3))));
}

#[test]
fn a_copy_that_may_show_something_else_is_dropped() {
    let end = MpvEndFile {
        reason: MpvEndFileReason::Eof,
        error: None,
        playlist_entry_id: 1,
        playlist_insert_id: 0,
        playlist_insert_count: 0,
    };
    let start = MpvEvent::StartFile {
        playlist_entry_id: 2,
    };
    for (event, left) in [
        (start, None),
        // What was finished before is good until the next file.
        (MpvEvent::Seek, Some(1)),
        (MpvEvent::VideoReconfigured, Some(1)),
        // There is nothing else yet that this could be a picture of.
        (MpvEvent::EndFile(end), Some(2)),
        (MpvEvent::Idle, Some(2)),
    ] {
        let mut adapter = playing();
        let before = adapter.cut.ask(1).unwrap();
        adapter.handle_event(MpvEvent::Frame(reply(before, Some(frame(1)))));
        let out = adapter.cut.ask(2).unwrap();
        adapter.handle_event(event.clone());
        // mpv is still at it, so nothing else is asked of it.
        assert_eq!(adapter.cut.ask(3), None, "{event:?}");
        adapter.handle_event(MpvEvent::Frame(reply(out, Some(frame(2)))));
        let left = left.map(|tag: u8| (tag.into(), 1, 1, vec![tag; 4]));
        assert_eq!(adapter.take_cut_frame(), left, "{event:?}");
        assert_eq!(adapter.take_cut_frame(), None);
        assert!(adapter.cut.ask(3).is_some());
    }
}

#[test]
fn a_copy_changes_nothing_about_playback() {
    let mut adapter = playing();
    let state = |adapter: &MpvPlaybackAdapter| {
        (
            adapter.snapshot.clone(),
            adapter.next_sequence,
            adapter.backend_companion_revision(),
            adapter.pending.len(),
            adapter.companion_requests_quiescent(),
        )
    };
    let before = state(&adapter);
    // There is no mpv here. The next request is free to try again.
    assert!(!adapter.request_cut_frame(1));
    assert!(!adapter.request_cut_frame(2));
    for copy in [Some(frame(1)), None] {
        let request = adapter.cut.ask(3).unwrap();
        adapter.handle_event(MpvEvent::Frame(reply(request, copy)));
    }
    assert_eq!(adapter.take_cut_frame(), Some((3, 1, 1, vec![1; 4])));
    assert_eq!(state(&adapter), before);
}

#[test]
fn there_is_a_picture_only_while_playback_rests_on_one() {
    let mut adapter = playing();
    for state in [
        PlaybackState::Idle,
        PlaybackState::Loading,
        PlaybackState::Buffering,
        PlaybackState::Seeking,
        PlaybackState::Stopping,
        PlaybackState::Ended,
        PlaybackState::Failed,
        PlaybackState::Terminated,
    ] {
        adapter.snapshot.state = state;
        assert!(!adapter.has_cut_frame(), "{state:?}");
    }
    adapter.snapshot.state = PlaybackState::Paused;
    assert!(adapter.has_cut_frame());

    // The place that a seek was asked for is not on the screen yet.
    adapter.absolute_seeks.submitted(MpvRequestId::new(1));
    assert!(!adapter.has_cut_frame());
    adapter.absolute_seeks.clear();
    adapter.mapper.seeking = true;
    assert!(!adapter.has_cut_frame());
    adapter.mapper.seeking = false;
    assert!(adapter.has_cut_frame());
    adapter.automatic_release_pause = Some(false);
    assert!(!adapter.started_for_cut());
    adapter.automatic_release_pause = None;
    assert!(adapter.started_for_cut());
    // Nothing has come of the file yet.
    let restarted = adapter.mapper.first_restart.take();
    assert!(!adapter.started_for_cut());
    assert!(!adapter.has_cut_frame());
    adapter.mapper.first_restart = restarted;
    assert!(adapter.has_cut_frame());
    // Someone's own settings for mpv are not to be touched.
    adapter.config_policy = MpvConfigPolicy::TrustedUser;
    assert!(!adapter.has_cut_frame());
}

#[test]
fn a_picture_that_mpv_would_copy_wrong_is_left_alone() {
    let int = MpvNode::Int;
    for (change, fine) in [
        (vec![], true),
        // A narrow pixel is no trouble.
        (vec![("w", int(1440)), ("crop-w", int(1440))], true),
        (vec![("crop-y", int(140)), ("crop-h", int(800))], false),
        (vec![("rotate", int(90))], false),
        (vec![("dw", int(7680)), ("dh", int(4320))], false),
        (vec![("dw", int(i64::MAX))], false),
        (vec![("dh", int(0))], false),
        (vec![("dw", int(-1)), ("dh", int(-1))], false),
        (vec![("w", MpvNode::Null)], false),
    ] {
        let mut adapter = playing();
        adapter.handle_event(picture(&change));
        assert_eq!(adapter.has_cut_frame(), fine, "{change:?}");
    }
    let mut adapter = playing();
    adapter.handle_event(says("video-out-params", MpvNode::Null));
    assert!(!adapter.has_cut_frame());
}

#[test]
fn a_film_is_copied_as_it_plays_only_if_the_next_picture_can_wait() {
    let rate = |rate: f64| {
        let track = [
            ("type", "video".into()),
            ("selected", MpvNode::Bool(true)),
            ("demux-fps", MpvNode::Double(rate)),
        ];
        says("track-list", MpvNode::Array(vec![map(&track)]))
    };
    let film = 24_000.0 / 1001.0;
    for (width, height, fps, speed, here, on_the_graphics_card) in [
        (1920, 1080, film, 1.0, true, true),
        (1920, 1080, 30.0, 1.0, true, true),
        (1280, 720, 60.0, 1.0, true, true),
        (1920, 1080, 60.0, 1.0, true, false),
        (1920, 1080, film, 2.0, true, false),
        (3840, 1600, film, 1.0, false, false),
        (3840, 2160, film, 1.0, false, false),
    ] {
        for (remote, fits) in [(false, here), (true, on_the_graphics_card)] {
            let mut adapter = playing();
            let mut change =
                vec![("dw", MpvNode::Int(width)), ("dh", MpvNode::Int(height))];
            if remote {
                change.push(("hw-pixelformat", "p010".into()));
            }
            adapter.handle_event(picture(&change));
            adapter.handle_event(rate(fps));
            adapter.snapshot.speed = speed;
            let film = format!("{width}x{height}, {fps} x {speed}, {remote}");
            assert_eq!(adapter.has_cut_frame(), fits, "{film}");
            // A pause has room for all of them.
            adapter.snapshot.state = PlaybackState::Paused;
            assert!(adapter.has_cut_frame(), "{film}");
        }
    }
}

#[test]
fn a_picture_is_copied_in_its_own_colors() {
    use MpvFrameColor::*;
    for (matrix, primaries, gamma, color) in [
        ("bt.709", "bt.709", "bt.1886", Sdr),
        ("bt.601", "bt.601-525", "bt.1886", Sdr),
        ("bt.2020-ncl", "bt.2020", "bt.1886", Wide),
        ("bt.2020-ncl", "bt.2020", "hlg", Wide),
        ("bt.2020-ncl", "bt.2020", "pq", Hdr10),
        ("dolbyvision", "bt.2020", "pq", DolbyVision),
    ] {
        let mut adapter = playing();
        adapter.handle_event(picture(&[
            ("colormatrix", matrix.into()),
            ("primaries", primaries.into()),
            ("gamma", gamma.into()),
        ]));
        let request = adapter.cut.ask(1).unwrap();
        assert_eq!(request.color, color, "{matrix} {primaries} {gamma}");
    }
}

#[test]
fn dolby_vision_is_copied_only_if_its_colors_hold() {
    let track = |selected: bool, profile: Option<i64>| {
        let mut fields = vec![
            ("type", "video".into()),
            ("selected", MpvNode::Bool(selected)),
        ];
        fields.extend(
            profile.map(|one| ("dolby-vision-profile", MpvNode::Int(one))),
        );
        map(&fields)
    };
    let mut adapter = playing();
    adapter.handle_event(picture(&[("colormatrix", "dolbyvision".into())]));
    assert!(!adapter.has_cut_frame(), "nobody has said which one it is");
    for (profile, fine) in [(5, false), (7, true), (8, true), (10, false)] {
        let sound = map(&[("type", "audio".into())]);
        // The other picture is not the one that is shown.
        let tracks =
            vec![sound, track(false, Some(8)), track(true, profile.into())];
        adapter.handle_event(says("track-list", MpvNode::Array(tracks)));
        assert_eq!(adapter.has_cut_frame(), fine, "profile {profile}");
    }
    // mpv plays it as what it also is, HDR10 or SDR.
    adapter.handle_event(picture(&[("colormatrix", "bt.2020-ncl".into())]));
    assert!(adapter.has_cut_frame());
}

#[cfg(feature = "mpv-vulkan-composited")]
#[test]
fn a_window_counts_as_visible_while_pictures_come_onto_it() {
    let start = Instant::now();
    let mut cut = CutFrames::default();
    for (shown, at) in [(7, 0), (7, 40), (8, 80), (8, 400), (9, 440)] {
        cut.note_shown(shown, start + Duration::from_millis(at));
        let since = [(7, 0), (8, 80), (9, 440)];
        let since = since.into_iter().find(|(count, _)| *count == shown);
        let since = since.unwrap().1;
        let expected = (shown, start + Duration::from_millis(since));
        assert_eq!(cut.shown, Some(expected));
    }
}

/// The real thing, without a window. Like the player's own output, this one
/// leaves the copy to mpv's core.
// These cases require mpv's decoded images and a windowless null VO.
// The packet build has neither. Its integrated checks use the SDL plane.
#[cfg(all(feature = "mpv", not(ferrex_webos)))]
mod linked {
    use std::path::Path;

    use super::*;
    use crate::session::PlaybackSession;

    /// The first patch of each film, in the middle of a copy.
    const HD: u8 = 191;
    const UHD: u8 = 8;

    fn film(name: &str) -> PlaybackSource {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ferrex-transcode/src/hardware/films")
            .join(name)
            .canonicalize()
            .unwrap();
        PlaybackSource::new(url::Url::from_file_path(path).unwrap())
            .with_start_paused(true)
    }

    fn adapter(generation: u64) -> MpvPlaybackAdapter {
        let adapter = MpvPlaybackAdapter::open_empty_for_target(
            SessionGeneration::new(generation),
            PlaybackTarget::MPV_NATIVE_WINDOW,
            #[cfg(feature = "mpv-vulkan-composited")]
            None,
        )
        .unwrap();
        for (name, value) in [("vo", "null"), ("ao", "null"), ("hwdec", "no")] {
            let mpv = adapter.worker().unwrap();
            mpv.command_async(["set", name, value]).unwrap();
        }
        adapter
    }

    fn session(generation: u64) -> PlaybackSession {
        let adapter = adapter(generation);
        let plan = PlaybackSession::preflight_mpv_presentation(
            adapter.snapshot.target,
            adapter.snapshot.generation,
        );
        PlaybackSession::from_mpv(adapter, BackendRequest::Auto, plan.unwrap())
    }

    fn wait<T>(mut look: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < deadline, "mpv never got there");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn assert_shows(copy: &(u64, u32, u32, Vec<u8>), tag: u64, shade: u8) {
        let (got, width, height, rgba) = copy;
        assert_eq!((*got, *width, *height), (tag, 960, 540));
        assert_eq!(rgba.len(), 960 * 540 * 4);
        let at = (90 * 960 + 60) * 4;
        let here = rgba[at];
        assert!(here.abs_diff(shade) <= 4, "{here} is not {shade}");
        assert_eq!(rgba[at + 3], 255);
    }

    fn copy(playback: &mut PlaybackSession, tag: u64, shade: u8) {
        wait(|| {
            playback.synchronize_snapshot();
            playback.request_cut_frame(tag).then_some(())
        });
        let copy = wait(|| {
            playback.synchronize_snapshot();
            playback.take_cut_frame()
        });
        assert_shows(&copy, tag, shade);
    }

    /// mpv can be ahead of what the adapter has heard. A copy that it makes
    /// then is of the next film, but would go by the name of this one.
    #[test]
    fn a_film_that_mpv_has_left_never_lends_its_name_to_the_next() {
        let mut adapter = adapter(1);
        assert!(!adapter.request_cut_frame(1), "nothing plays yet");
        let next = film("uhd.mkv");
        let mut copies = 0;
        for (round, ahead) in [0, 2, 10, 40, 120].into_iter().enumerate() {
            let load = PlaybackCommand::Load(film("hd.mkv"));
            adapter.apply_command(load).unwrap();
            wait(|| {
                adapter.poll_events();
                adapter.has_cut_frame().then_some(())
            });
            let mpv = adapter.worker().unwrap();
            let go_on = ["loadfile", next.uri().as_str(), "replace", "-1"];
            mpv.command_async(go_on.into_iter().chain(["pause=yes"]))
                .unwrap();
            std::thread::sleep(Duration::from_millis(ahead));
            let tag = 100 + round as u64;
            assert!(adapter.request_cut_frame(tag));
            assert!(!adapter.request_cut_frame(0), "one at a time");
            wait(|| {
                adapter.poll_events();
                if let Some(copy) = adapter.take_cut_frame() {
                    assert_shows(&copy, tag, HD);
                    copies += 1;
                }
                let video = adapter.mapper.input_video.as_ref();
                let there = video.and_then(|video| video.width) == Some(3840);
                (there
                    && adapter.has_cut_frame()
                    && adapter.cut.asked.is_none())
                .then_some(())
            });
        }
        eprintln!("{copies} of 5 copies were made before mpv went on");
        // It was mpv that went on, and the adapter has caught up.
        assert!(adapter.request_cut_frame(200));
        let copy = wait(|| {
            adapter.poll_events();
            adapter.take_cut_frame()
        });
        assert_shows(&copy, 200, UHD);
    }

    #[test]
    fn a_replay_keeps_its_pictures_and_an_ended_file_can_be_parked() {
        let mut parent = session(1);
        let load = |film| PlaybackCommand::Load(film);
        parent.apply_command(load(film("hd.mkv"))).unwrap();
        copy(&mut parent, 1, HD);

        // A copy from just before the end can be taken after it.
        let near = Duration::from_millis(9_600);
        parent
            .apply_command(PlaybackCommand::SeekAbsolute(near))
            .unwrap();
        wait(|| {
            parent.synchronize_snapshot();
            parent.request_cut_frame(2).then_some(())
        });
        parent.set_paused(false);
        wait(|| {
            parent.synchronize_snapshot();
            let snapshot = parent.snapshot();
            (snapshot.state == PlaybackState::Ended).then_some(())
        });
        assert_eq!(parent.snapshot().end_reason, Some(EndReason::Eof));
        assert_shows(&parent.take_cut_frame().unwrap(), 2, HD);
        assert!(!parent.request_cut_frame(3), "there is no picture any more");

        let mut child = session(2);
        child.apply_command(load(film("uhd.mkv"))).unwrap();
        for tag in [4, 5] {
            // The second is only accepted once the first is there to be taken.
            wait(|| {
                child.synchronize_snapshot();
                child.request_cut_frame(tag).then_some(())
            });
        }
        assert!(!parent.park_for_story(), "a story starts from a pause");
        assert!(parent.park_for_cut());
        child.isolate_story(parent);
        for _ in 0..20 {
            child.synchronize_snapshot();
            assert!(!child.request_cut_frame(6));
            assert_eq!(child.take_cut_frame(), None);
            std::thread::sleep(Duration::from_millis(2));
        }

        let mut parent = child.take_story_parent().unwrap();
        // Only the replay has held it back.
        let held = child.take_cut_frame().unwrap();
        assert!([4, 5].contains(&held.0));
        assert_shows(&held, held.0, UHD);
        drop(child);
        assert!(!parent.resume_from_story());
        assert!(parent.resume_from_cut());
        assert_eq!(parent.snapshot().end_reason, Some(EndReason::Eof));
        parent.apply_command(load(film("hd.mkv"))).unwrap();
        copy(&mut parent, 7, HD);
        assert!(parent.park_for_cut(), "a pause will do as well");
        assert!(parent.resume_from_story());
    }
}
