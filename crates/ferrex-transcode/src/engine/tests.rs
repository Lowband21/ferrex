//! Streams made from real files by the FFmpeg that is installed, and read
//! back the way a player would.

use super::{
    dolby::tests::{DISCS, guidance, guided, joined},
    fragments::{Part, Reader, Sample},
    pieces::{Kind, chunk},
    *,
};
use crate::{
    hardware::{Now, Routes},
    input::tests::Elsewhere,
    inspect::{Effort, Inspection, inspect},
    plan::{
        AudioCodec, AudioForm, AudioTarget, Stream, VideoCodec, VideoForm,
        VideoTarget,
    },
    subtitles::{find, made},
    tools::Tools,
};
use bytes::Bytes;
use ferrex_model::playback::{
    facts::{DolbyVision, Ratio, Transfer},
    plan::SubtitleChoice,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

fn tools() -> Tools {
    Tools::new("ffmpeg", "ffprobe")
}

async fn now() -> Now {
    Routes::new(tools()).now(Path::new("film")).await
}

const SECONDS: u32 = 30;

/// Every frame carries its number; the sound beeps once a second.
fn film(path: &Path, picture: &[&str], sound: &[&str]) {
    let usual = Film::default();
    usual.make(path, &[picture, sound].concat());
}

/// A film made for a test.
struct Film<'a> {
    size: &'a str,
    rate: &'a str,
    hertz: u32,
    /// How long the picture and the sound are.
    seconds: [u32; 2],
}

impl Default for Film<'_> {
    fn default() -> Self {
        Self {
            size: "640x360",
            rate: "24000/1001",
            hertz: 48_000,
            seconds: [SECONDS; 2],
        }
    }
}

impl Film<'_> {
    fn make(&self, path: &Path, options: &[&str]) {
        let Self {
            size,
            rate,
            hertz,
            seconds: [picture, sound],
        } = self;
        let video = format!("testsrc2=s={size}:r={rate}:d={picture}");
        let audio = format!("sine=f=440:b=4:r={hertz}:d={sound}");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &video])
            .args(["-f", "lavfi", "-i", &audio])
            .args(options)
            .arg(path)
            .status()
            .unwrap();
        assert!(made.success());
    }
}

const H264: &[&str] = &[
    "-c:v", "libx264", "-preset", "veryfast", "-bf", "3", "-g", "60",
];
/// Pictures after a keyframe refer to those before it, as on most discs.
const OPEN_H264: &[&str] = &[
    "-c:v",
    "libx264",
    "-preset",
    "veryfast",
    "-x264-params",
    "open-gop=1:keyint=60:bframes=3:b-pyramid=normal",
];
const HEVC: &[&str] = &[
    "-c:v",
    "libx265",
    "-preset",
    "ultrafast",
    "-x265-params",
    "log-level=error:keyint=48:open-gop=1:bframes=4",
    "-pix_fmt",
    "yuv420p10le",
];
const AC3: &[&str] = &["-c:a", "ac3", "-ac", "6", "-b:a", "448k"];
const AAC: &[&str] = &["-c:a", "aac", "-b:a", "128k"];

fn source<'a>(path: &Path, found: &'a Inspection) -> Source<'a> {
    Source {
        film: path.into(),
        facts: &found.facts,
        keyframes: found.keyframes.as_ref(),
        files: Vec::new(),
    }
}

async fn session(
    path: &Path,
    video: VideoForm,
    audio: Option<AudioTarget>,
) -> (Inspection, Session) {
    let found = inspect(&tools(), path, Effort::Thorough).await.unwrap();
    let session = open(path, &found, &now().await, video, audio);
    (found, session)
}

fn open(
    path: &Path,
    found: &Inspection,
    now: &Now,
    video: VideoForm,
    audio: Option<AudioTarget>,
) -> Session {
    let track = found.facts.main_audio().unwrap().index;
    let stream = Stream {
        video: vec![video],
        first: 0,
        audio: vec![AudioForm {
            track,
            encode: audio,
        }],
        subtitles: Vec::new(),
        subtitle: None,
        one_variant: false,
    };
    Session::new(source(path, found), stream, now).unwrap()
}

async fn head(session: &Session, track: &str) -> Bytes {
    let name = format!("{track}.mp4");
    match session.asset(&name, &|_| String::new()).await {
        Ok(Asset::Head(bytes)) => bytes,
        other => panic!("{other:?}"),
    }
}

async fn piece(session: &Session, track: &str, n: usize) -> Vec<u8> {
    let name = format!("{track}-{n}.m4s");
    let asset = session.asset(&name, &|_| String::new()).await.unwrap();
    let Asset::Piece(piece) = asset else { panic!() };
    let whole = tokio::time::timeout(Duration::from_secs(60), piece.whole());
    whole.await.expect("made in time").unwrap().concat()
}

/// Presentation time and key flag of each packet, as FFprobe reads them.
fn packets(file: &Path) -> Vec<(f64, bool)> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "packet=pts_time,flags"])
        .args(["-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let (time, flags) = line.split_once(',')?;
            Some((time.parse().ok()?, flags.starts_with('K')))
        })
        .collect()
}

/// Checksums of the decoded frames, which fails when any cannot be decoded.
fn decoded(file: &Path, filter: &[&str]) -> Vec<String> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(filter)
        .args(["-f", "framemd5", "-"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.is_empty(), "{}: {said}", file.display());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.rsplit(',').next().unwrap().trim().to_owned())
        .collect()
}

fn write(directory: &Path, name: &str, parts: &[Vec<u8>]) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, parts.concat()).unwrap();
    path
}

/// All pieces in order, each fetched the way a player that never seeks does.
async fn all(session: &Session, track: &str) -> Vec<Vec<u8>> {
    let mut parts = vec![head(session, track).await.to_vec()];
    for n in 0..session.grid().len() {
        parts.push(piece(session, track, n).await);
    }
    parts
}

#[track_caller]
fn check_times(times: &[(f64, bool)], count: usize, step: f64) {
    let mut shown = times.iter().map(|one| one.0).collect::<Vec<_>>();
    shown.sort_by(f64::total_cmp);
    assert_eq!(shown.len(), count);
    assert!((shown[0] - 10.0).abs() < 0.03, "starts at {}", shown[0]);
    for pair in shown.windows(2) {
        let gap = pair[1] - pair[0];
        assert!((gap - step).abs() < 0.0021, "gap of {gap} at {}", pair[0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_has_every_frame_once_wherever_it_is_started() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    for (name, picture) in [
        ("h264.mkv", H264),
        ("open.mkv", OPEN_H264),
        ("h264.mp4", OPEN_H264),
        ("hevc.mkv", HEVC),
    ] {
        let path = directory.path().join(name);
        film(&path, picture, AC3);
        let (_, session) = session(&path, VideoForm::Copy, None).await;
        let whole = all(&session, "v0").await;
        let copy = write(directory.path(), "copy.mp4", &whole);
        let frames = SECONDS as usize * 24000 / 1001 + 1;
        check_times(&packets(&copy), frames, 1001.0 / 24000.0);
        assert_eq!(
            decoded(&copy, &["-an"]),
            decoded(&path, &["-map", "0:v", "-an"]),
            "{name}"
        );

        // A player that seeks gets the same pieces from a fresh start.
        let (_, seeking) = session_again(&path).await;
        let last = seeking.grid().len() - 1;
        seeking.prepare(20_000);
        assert!(head(&seeking, "v0").await == whole[0]);
        for n in [last, 1, last / 2, 2] {
            let again = samples(&piece(&seeking, "v0", n).await).await;
            let before = samples(&whole[n + 1]).await;
            assert_eq!(again.len(), before.len(), "{name} piece {n}");
            for (one, other) in again.iter().zip(&before) {
                assert_eq!(one.shown(), other.shown(), "{name} piece {n}");
                assert!(one.data == other.data);
                // Two milliseconds, for times the file had to round.
                let apart = one.decode.abs_diff(other.decode);
                assert!(apart <= 180, "{name} piece {n}: {apart}");
            }
        }
        // From the start again, past pieces that are there already.
        let again = all(&seeking, "v0").await;
        let again = write(directory.path(), "again.mp4", &again);
        assert_eq!(packets(&again).len(), frames, "{name}");

        let sound = all(&session, "a0").await;
        let sound = write(directory.path(), "sound.mp4", &sound);
        let blocks = (SECONDS as usize * 48_000).div_ceil(1536);
        check_times(&packets(&sound), blocks, 0.032);
    }
}

async fn samples(piece: &[u8]) -> Vec<Sample> {
    let mut reader = Reader::new(piece);
    let mut samples = Vec::new();
    while let Some(part) = reader.next().await.unwrap() {
        match part {
            Part::Samples(more) => samples.extend(more),
            Part::Head(_) => panic!("no head expected"),
        }
    }
    samples
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_that_is_elsewhere_gives_the_same_stream() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    for name in ["film.mkv", "film.mp4"] {
        let path = directory.path().join(name);
        film(&path, H264, AC3);
        let (found, here) = session(&path, VideoForm::Copy, Some(STEREO)).await;
        let (film, elsewhere) = Elsewhere::of(&path);
        let now = now().await;
        let there = || {
            let stream = Stream {
                video: vec![VideoForm::Copy],
                first: 0,
                audio: vec![AudioForm {
                    track: found.facts.main_audio().unwrap().index,
                    encode: Some(STEREO),
                }],
                subtitles: Vec::new(),
                subtitle: None,
                one_variant: false,
            };
            let film = film.clone();
            let source = Source {
                film,
                ..source(&path, &found)
            };
            Session::new(source, stream, &now).unwrap()
        };
        let session = there();
        for track in ["v0", "a0"] {
            let own = head(&here, track).await;
            assert_eq!(head(&session, track).await, own, "{name} {track}");
            // From the middle first, as after a jump.
            for n in [4, 5, 0, 1] {
                let own = piece(&here, track, n).await;
                let same = piece(&session, track, n).await == own;
                assert!(same, "{name} {track} {n}");
            }
        }
        elsewhere.gone.store(true, Ordering::SeqCst);
        let lost = there().asset("v0.mp4", &|_| String::new()).await;
        assert!(matches!(lost, Err(TrackError::Unreadable(_))), "{lost:?}");
    }
}

async fn session_again(path: &Path) -> (Inspection, Session) {
    session(path, VideoForm::Copy, None).await
}

const STEREO: AudioTarget = AudioTarget {
    codec: AudioCodec::Aac,
    channels: 2,
    bit_rate: 128_000,
};

fn small(codec: VideoCodec) -> VideoForm {
    VideoForm::Encode(VideoTarget {
        codec,
        width: 320,
        height: 180,
        transfer: Transfer::Sdr,
        bit_depth: 8,
        frame_rate: None,
        bit_rate: 1_000_000,
        steady: false,
        burn: None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_keeps_time_across_runs() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, HEVC, AAC);
    let form = small(VideoCodec::H264);
    let (found, session) = session(&path, form, Some(STEREO)).await;
    let count = session.grid().len();
    assert!(count > 5);
    // Jumping about makes each piece come from a run of its own.
    let mut parts = vec![Vec::new(); count + 1];
    let mut sounds = parts.clone();
    parts[0] = head(&session, "v0").await.to_vec();
    sounds[0] = head(&session, "a0").await.to_vec();
    let half = count / 2;
    for n in (half..count).rev() {
        parts[n + 1] = piece(&session, "v0", n).await;
        sounds[n + 1] = piece(&session, "a0", n).await;
    }
    // The server restarts, and the player goes on with what it has.
    let saved = serde_json::to_string(&session.saved()).unwrap();
    let saved = serde_json::from_str(&saved).unwrap();
    drop(session);
    let source = source(&path, &found);
    let session = Session::restore(source, saved, &now().await).unwrap();
    for n in (0..half).rev() {
        parts[n + 1] = piece(&session, "v0", n).await;
        sounds[n + 1] = piece(&session, "a0", n).await;
    }
    let picture = write(directory.path(), "picture.mp4", &parts);
    let times = packets(&picture);
    let frames = SECONDS as usize * 24000 / 1001 + 1;
    check_times(&times, frames, 1001.0 / 24000.0);
    assert_eq!(times.iter().filter(|one| one.1).count(), count);
    assert_eq!(decoded(&picture, &["-an"]).len(), frames);

    let sound = write(directory.path(), "sound.mp4", &sounds);
    let blocks = (SECONDS as usize * 48_000).div_ceil(1024);
    let times = packets(&sound);
    assert!(times.len().abs_diff(blocks) <= 1, "{} blocks", times.len());
    check_times(&times, times.len(), 1024.0 / 48_000.0);
    decoded(&sound, &["-vn"]);
}

/// Where FFmpeg, looking for `time` in a stream, finds the picture to start
/// with. Both count from the start of the film.
fn found_for(playlist: &Path, time: f64) -> f64 {
    let interval = format!("{}%+#1", time + 10.0);
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-read_intervals", &interval])
        .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(playlist)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    text.trim().trim_end_matches(',').parse::<f64>().unwrap() - 10.0
}

async fn write_vod(session: &Session, directory: &Path) {
    for name in ["main", "v0", "a0"].map(|name| format!("{name}.m3u8")) {
        let asset = session.asset(&name, &|name| name.to_owned()).await;
        let Ok(Asset::Playlist(text)) = asset else {
            panic!()
        };
        write(directory, &name, &[text.into_bytes()]);
    }
    for track in ["v0", "a0"] {
        let mut parts = all(session, track).await.into_iter();
        let head = parts.next().unwrap();
        write(directory, &format!("{track}.mp4"), &[head]);
        for (n, part) in parts.enumerate() {
            write(directory, &format!("{track}-{n}.m4s"), &[part]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Only scripts/qa/tv-packets supplies the generated local input"]
async fn packet_output_fixture() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = PathBuf::from(
        std::env::var_os("FERREX_PACKET_FIXTURES").expect("fixture directory"),
    );
    let input = directory.join("avc.mp4");
    let dest = directory.join("vod");
    std::fs::create_dir(&dest).unwrap();
    let (_, session) = session(&input, VideoForm::Copy, None).await;
    write_vod(&session, &dest).await;
}

/// mpv plays streams with the same reader.
#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_finds_every_place_in_a_stream() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, OPEN_H264, AAC);
    let found = inspect(&tools(), &path, Effort::Thorough).await.unwrap();
    for form in [VideoForm::Copy, small(VideoCodec::H264)] {
        let stream = Stream {
            video: vec![form],
            first: 0,
            audio: vec![AudioForm {
                track: found.facts.main_audio().unwrap().index,
                encode: Some(STEREO),
            }],
            subtitles: Vec::new(),
            subtitle: None,
            one_variant: true,
        };
        let source = source(&path, &found);
        let session = Session::new(source, stream, &now().await).unwrap();
        let place = tempfile::tempdir().unwrap();
        write_vod(&session, place.path()).await;
        let main = place.path().join("main.m3u8");
        let grid = session.grid();
        for n in 0..grid.len() {
            let start = grid.start_ms(n) as f64 / 1000.0;
            let middle = start + grid.duration_ms(n) as f64 / 2000.0;
            for time in [start, middle] {
                // The app has mpv look for a place this much before it.
                let found = found_for(&main, time - 0.4);
                assert!((found - start).abs() < 0.05, "{time}: {found}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_nobody_watches_stops_and_starts_again() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, H264, AAC);
    let (_, session) = session(&path, VideoForm::Copy, None).await;
    let first = piece(&session, "v0", 0).await;
    // This piece is still being made, or waits to be, when everything stops.
    let last = session.grid().len() - 1;
    let name = format!("v0-{last}.m4s");
    let open = session.asset(&name, &|_| String::new()).await.unwrap();
    session.rest(Duration::ZERO, Duration::from_secs(60));
    let Asset::Piece(open) = open else { panic!() };
    let ended = tokio::time::timeout(Duration::from_secs(5), open.whole());
    let _ = ended.await.expect("nobody waits for a stopped run");
    assert!(piece(&session, "v0", 0).await == first);
    assert!(session.rest(Duration::ZERO, Duration::from_secs(60)));
    assert!(!piece(&session, "v0", last).await.is_empty());
    assert!(!session.rest(Duration::ZERO, Duration::ZERO));

    // Without its session a run would wait for a player for ever.
    session.prepare(0);
    let track = Arc::downgrade(session.tracks().next().unwrap());
    drop(session);
    let gone = async {
        while track.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let gone = tokio::time::timeout(Duration::from_secs(5), gone);
    gone.await.expect("the run has ended");
}

/// An FFmpeg whose first conversion ends after so many bytes, and that lists
/// all of them in a file next to it.
fn dying(directory: &Path, after: usize) -> Tools {
    let path = directory.join("ffmpeg");
    let script = format!(
        "#!/bin/sh\nPATH='{}'\ncase \"$*\" in *pipe:1*)\n\
         echo \"$*\" >> \"$0.log\"\n\
         if [ $(wc -l < \"$0.log\") = 1 ]; then\n\
         ffmpeg \"$@\" | head -c {after}; exit 1\nfi;;\nesac\n\
         exec ffmpeg \"$@\"\n",
        std::env::var("PATH").unwrap()
    );
    // Written by a process of its own: one that another test starts now would
    // inherit the open file, and nothing can run what is open for writing.
    let written = Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$0\"; chmod +x \"$0\""])
        .args([path.as_os_str(), script.as_ref()])
        .status();
    assert!(written.unwrap().success());
    Tools::new(path, "ffprobe")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_the_beginning_costs_nothing() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    for (name, picture, form) in [
        ("copied", OPEN_H264, VideoForm::Copy),
        ("converted", HEVC, small(VideoCodec::Hevc)),
    ] {
        let path = directory.path().join(format!("{name}.mkv"));
        film(&path, picture, AAC);
        let found = inspect(&tools(), &path, Effort::Thorough).await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("ffmpeg.log");
        let runs = || std::fs::read_to_string(&log).unwrap().lines().count();
        let routes = Routes::new(dying(directory.path(), usize::MAX));
        let stream = Stream {
            video: vec![form],
            first: 0,
            audio: vec![AudioForm {
                track: found.facts.main_audio().unwrap().index,
                encode: Some(STEREO),
            }],
            subtitles: Vec::new(),
            subtitle: None,
            one_variant: true,
        };
        let now = routes.now(&path).await;
        let session = Session::new(source(&path, &found), stream, &now);
        let session = session.unwrap();
        session.prepare(20_000);
        let near = session.grid().piece_at(20_000);
        let mut looks = Vec::new();
        for (track, samples) in [("v0", 6), ("a0", 24)] {
            let look = piece(&session, track, 0).await;
            let head = head(&session, track).await.to_vec();
            let file = format!("{track}.mp4");
            let file = write(directory.path(), &file, &[head, look.clone()]);
            let times = packets(&file);
            assert_eq!(times.len(), samples, "{name}: {times:?}");
            assert!((times[0].0 - 10.0).abs() < 0.03, "{name}: {times:?}");
            assert_eq!(decoded(&file, &[]).len(), times.len());
            looks.push(look);
        }
        assert_eq!(runs(), 2, "{name}");
        for track in ["v0", "a0"] {
            assert!(!piece(&session, track, near).await.is_empty());
        }
        assert_eq!(runs(), 2, "{name}");
        // From now on it is the film's own.
        for (track, look) in ["v0", "a0"].into_iter().zip(looks) {
            assert!(piece(&session, track, 0).await != look, "{name}");
        }
        assert_eq!(runs(), 4, "{name}");
        // So it is for a viewer who goes there before anything plays.
        session.prepare(20_000);
        for track in ["v0", "a0"] {
            let look = piece(&session, track, 0).await;
            let shown = piece(&session, track, 0).await;
            assert!(look.len() < shown.len(), "{name}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_converter_that_dies_after_a_while_is_replaced() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    let film = Film {
        size: "160x90",
        rate: "24",
        seconds: [100; 2],
        ..Film::default()
    };
    film.make(&path, &[H264, AAC].concat());
    let form = small(VideoCodec::H264);
    let (found, healthy) = session(&path, form.clone(), None).await;
    let mut bytes = 0;
    for n in 0..healthy.grid().piece_at(80_000) {
        bytes += piece(&healthy, "v0", n).await.len();
    }
    // Once while the player keeps up with it, and once while the player is
    // still far behind.
    for behind in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("ffmpeg.log");
        let runs = || std::fs::read_to_string(&log).unwrap().lines().count();
        let routes = Routes::new(dying(directory.path(), bytes));
        let now = routes.now(&path).await;
        let session = open(&path, &found, &now, form.clone(), None);
        let mut parts = vec![head(&session, "v0").await.to_vec()];
        let ask = async |n: usize| {
            let name = format!("v0-{n}.m4s");
            match session.asset(&name, &|_| String::new()).await {
                Ok(Asset::Piece(piece)) => Some(piece),
                _ => None,
            }
        };
        let mut cut_off = 0;
        for n in 0..session.grid().len() {
            // Players ask for the next one early.
            let (own, _next) = (ask(n).await.unwrap(), ask(n + 1).await);
            parts.push(match own.whole().await {
                Ok(chunks) => chunks.concat(),
                Err(_) => {
                    cut_off += 1;
                    piece(&session, "v0", n).await
                }
            });
            while behind && n == 10 && runs() < 2 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        // Only whoever was reading at that moment notices anything.
        assert!(cut_off <= 1, "{cut_off} pieces were cut off");
        assert_eq!(runs(), 2);
        let whole = write(directory.path(), "whole.mp4", &parts);
        check_times(&packets(&whole), 2400, 1.0 / 24.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pieces_that_would_not_fit_are_refused() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, H264, AAC);
    let (found, before) = session(&path, VideoForm::Copy, None).await;
    head(&before, "v0").await;
    // Another film has taken this one's place.
    let smaller = ["-vf", "scale=320:180", "-c:v", "libx264", "-g", "60"];
    film(&path, &smaller, AAC);
    let saved = before.saved();
    let source = source(&path, &found);
    let after = Session::restore(source, saved, &now().await).unwrap();
    let name = "v0-1.m4s";
    let asset = after.asset(name, &|_| String::new()).await.unwrap();
    let Asset::Piece(piece) = asset else { panic!() };
    assert!(matches!(piece.whole().await, Err(TrackError::Changed)));
}

/// Makes each piece in a run of its own and compares it with that of a stream
/// watched from the start. Returns the samples of that stream, by piece, of
/// the picture and the sound.
async fn every_start(
    name: &str,
    open: impl Fn() -> Session,
) -> [Vec<Vec<Sample>>; 2] {
    let (whole, seeking) = (open(), open());
    let mut made = [Vec::new(), Vec::new()];
    for (track, made) in ["v0", "a0"].into_iter().zip(&mut made) {
        let last = whole.grid().len() - 1;
        let first = head(&whole, track).await;
        for n in 0..=last {
            made.push(samples(&piece(&whole, track, n).await).await);
        }
        // Backwards, because every step then needs a new run.
        for n in (0..=last).rev() {
            let again = samples(&piece(&seeking, track, n).await).await;
            let times = |samples: &[Sample]| {
                let mut times =
                    samples.iter().map(Sample::shown).collect::<Vec<_>>();
                times.sort_unstable();
                times
            };
            let (again_at, at) = (times(&again), times(&made[n]));
            // The end of a film may bring one more block of sound.
            if n < last || track == "v0" {
                assert_eq!(again_at.len(), at.len(), "{name} {track}-{n}");
            }
            for (one, other) in again_at.iter().zip(&at) {
                let apart = one.abs_diff(*other);
                assert!(apart <= 180, "{name} {track}-{n}: {apart}");
            }
            if track == "v0" {
                assert!(again.first().is_none_or(|one| one.key), "{name} {n}");
            }
        }
        assert!(head(&seeking, track).await == first, "{name} {track}");
    }
    for (n, samples) in made[0].iter().enumerate() {
        let Some(first) = samples.first() else {
            continue;
        };
        let edge = (whole.grid().start_ms(n) + 10_000) * 90;
        assert!(first.key && first.shown() < edge + 9_000, "{name} {n}");
    }
    made
}

fn count(pieces: &[Vec<Sample>]) -> usize {
    pieces.iter().map(Vec::len).sum()
}

/// Broadcasts and discs: no index, a clock that does not start at zero, and
/// seeks that end between keyframes.
#[tokio::test(flavor = "multi_thread")]
async fn a_recording_starts_where_it_is_told_to() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("long.ts");
    let film = Film {
        rate: "25",
        ..Film::default()
    };
    let late = ["-output_ts_offset", "3601.013"];
    let rare = ["-c:v", "libx264", "-g", "125", "-sc_threshold", "0"];
    film.make(&path, &[&rare, AAC, &late].concat());
    let now = now().await;
    let tools = tools();
    let mut found = inspect(&tools, &path, Effort::Thorough).await.unwrap();
    let copy = || open(&path, &found, &now, VideoForm::Copy, None);
    let [pictures, sound] = every_start("copy", copy).await;
    assert_eq!(count(&pictures), 750);
    assert!(count(&sound).abs_diff(30 * 48_000 / 1024) <= 2);
    let h264 =
        || open(&path, &found, &now, small(VideoCodec::H264), Some(STEREO));
    let [pictures, _] = every_start("indexed", h264).await;
    assert_eq!(count(&pictures), 750);
    // Someone watches before the file has been read to the end.
    found.keyframes = None;
    let h264 =
        || open(&path, &found, &now, small(VideoCodec::H264), Some(STEREO));
    let [pictures, _] = every_start("not indexed", h264).await;
    assert_eq!(count(&pictures), 750);
}

/// Old files: times counted in pictures, sound at other rates, and pictures
/// that begin a little after the film. And one with twice as many pictures as
/// are kept.
#[tokio::test(flavor = "multi_thread")]
async fn odd_rates_and_starts_do_not_move_anything() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let old = ["-c:v", "mpeg4", "-g", "240", "-c:a", "libmp3lame"];
    let late = ["-itsoffset", "0.015"];
    let plain = [H264, &["-c:a", "flac"]].concat();
    for (name, rate, hertz, options, pictures) in [
        ("old.avi", "24000/1001", 44_100, &old[..], 720),
        ("ntsc.avi", "30000/1001", 32_000, &old, 900),
        ("hires.mkv", "25", 96_000, &plain, 750),
        ("late.mkv", "24000/1001", 44_100, &plain, 720),
        ("fast.mkv", "96000/1001", 48_000, &plain, 1439),
    ] {
        let path = directory.path().join(name);
        let film = Film {
            rate,
            hertz,
            ..Film::default()
        };
        if name == "late.mkv" {
            let whole = directory.path().join("whole.mkv");
            film.make(&whole, options);
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&whole)
                .args(late)
                .arg("-i")
                .arg(&whole)
                .args(["-map", "1:v", "-map", "0:a", "-c", "copy"])
                .arg(&path)
                .status();
            assert!(made.unwrap().success());
        } else {
            film.make(&path, options);
        }
        let now = now().await;
        let tools = tools();
        let found = inspect(&tools, &path, Effort::Thorough).await.unwrap();
        let mut target = small(VideoCodec::H264);
        if let ("fast.mkv", VideoForm::Encode(one)) = (name, &mut target) {
            one.frame_rate = Ratio::new(48_000, 1001);
        }
        let h264 = || open(&path, &found, &now, target.clone(), Some(STEREO));
        let [seen, heard] = every_start(name, h264).await;
        assert!(count(&seen).abs_diff(pictures) <= 1, "{name}");
        // MP3 fills up its last block.
        let blocks = SECONDS as usize * 48_000 / 1024;
        assert!(count(&heard).abs_diff(blocks) <= 6, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_scene_does_not_hide_the_start_of_a_piece() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cuts.mkv");
    let cuts = "negate=enable='between(t,3.5,7.5)+between(t,11.6,19.3)'";
    let rare = ["-vf", cuts, "-c:v", "libx264", "-g", "600"];
    film(&path, &[&rare[..], &["-sc_threshold", "0"]].concat(), AAC);
    let now = now().await;
    let found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
    let hevc =
        || open(&path, &found, &now, small(VideoCodec::Hevc), Some(STEREO));
    let [pictures, _] = every_start("cuts", hevc).await;
    assert_eq!(count(&pictures), 720);
    assert!(pictures.len() > 5 && pictures.iter().all(|one| !one.is_empty()));
}

/// Players of streams stop at a piece with nothing in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_film_goes_on_without_its_sound_or_its_picture() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let now = now().await;
    let eac3 = ["-c:a", "eac3", "-ac", "2", "-b:a", "192k"];
    for (name, seconds, short, options) in [
        ("sound.mkv", [30, 14], "a0", [H264, AC3]),
        ("eac3.mkv", [30, 14], "a0", [H264, &eac3]),
        ("late.mp4", [30, 14], "a0", [H264, AAC]),
        ("picture.mkv", [14, 30], "v0", [H264, AC3]),
        ("open.mkv", [14, 30], "v0", [OPEN_H264, AC3]),
        ("hevc.mkv", [14, 30], "v0", [HEVC, AC3]),
    ] {
        let mut path = directory.path().join(name);
        let film = Film {
            seconds,
            ..Film::default()
        };
        film.make(&path, &options.concat());
        if name == "late.mp4" {
            // Heard from the 9th to the 23rd second.
            let late = directory.path().join("later.mp4");
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-itsoffset", "9", "-i"])
                .arg(&path)
                .args(["-map", "0:v", "-map", "1:a", "-c", "copy"])
                .arg(&late)
                .status();
            assert!(made.unwrap().success());
            path = late;
        }
        let found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
        for (video, audio) in [
            (VideoForm::Copy, None),
            (small(VideoCodec::H264), Some(STEREO)),
        ] {
            let name = format!("{name}, {:?}", audio.map(|_| "converted"));
            let session = open(&path, &found, &now, video, audio);
            let last = session.grid().len() - 1;
            assert!(last > 4, "{name}: {last}");
            // A player that opens the film near its end asks for this first.
            session.prepare(29_000);
            let late = samples(&piece(&session, short, last).await).await;
            assert!(late[0].key, "{name}");
            let mut whole = all(&session, short).await;
            let mut end = None;
            for part in &whole[1..] {
                let samples = samples(part).await;
                assert!(samples[0].key, "{name}");
                for one in samples {
                    let gap = one.decode.abs_diff(end.unwrap_or(one.decode));
                    // Less than a block of sound.
                    assert!(gap < 1536, "{name}: {gap} at {}", one.decode);
                    end = Some(one.decode + u64::from(one.duration));
                }
            }
            let scale = if short == "v0" { 90_000.0 } else { 48_000.0 };
            let end = end.unwrap() as f64 / scale - 10.0;
            assert!((29.95..30.1).contains(&end), "{name}: {end}");
            if audio.is_none() && short == "v0" {
                // FFmpeg leaves out the repetition of a keyframe that is no
                // start of its own, which looks the same. It shows the first.
                whole.drain(1..whole.len() - 1);
            }
            let whole = write(directory.path(), &format!("{name}.mp4"), &whole);
            assert!(!decoded(&whole, &[]).is_empty(), "{name}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hdr_with_labels_missing_can_be_shown_on_any_screen() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    for (transfer, name) in
        [(Transfer::Pq, "smpte2084"), (Transfer::Hlg, "arib-std-b67")]
    {
        let path = directory.path().join("hdr.mkv");
        let settings = format!("log-level=error:keyint=48:transfer={name}");
        let picture = ["-c:v", "libx265", "-preset", "ultrafast"];
        let labels = ["-x265-params", &settings, "-pix_fmt", "yuv420p10le"];
        let brief = Film {
            seconds: [6; 2],
            ..Film::default()
        };
        brief.make(&path, &[&picture[..], &labels, AAC].concat());
        let form = small(VideoCodec::H264);
        let (found, session) = session(&path, form, Some(STEREO)).await;
        let video = found.facts.main_video().unwrap();
        assert_eq!((video.transfer, &video.color.matrix), (transfer, &None));
        let whole = all(&session, "v0").await;
        let made = write(directory.path(), "sdr.mp4", &whole);
        assert!(decoded(&made, &["-an"]).len().abs_diff(144) <= 1);
        if transfer == Transfer::Hlg {
            // It was made to look right on an SDR screen as it is.
            let apart = brightness(&made).abs_diff(brightness(&path));
            assert!(apart < 15, "{apart}");
        }
        let made = inspect(&tools(), &made, Effort::Quick).await.unwrap();
        let color = &made.facts.main_video().unwrap().color;
        assert_eq!(color.transfer.as_deref(), Some("bt709"));
        assert_eq!(color.matrix.as_deref(), Some("bt709"));
    }
}

/// The average of the first picture.
fn brightness(file: &Path) -> u8 {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-vf", "scale=1:1:flags=area,format=gray", "-frames:v", "1"])
        .args(["-f", "rawvideo", "-"])
        .output();
    output.unwrap().stdout[0]
}

/// The channels of 7.1 by a tone of their own, in hertz.
const TONES: [f64; 8] =
    [400.0, 550.0, 700.0, 50.0, 1000.0, 1150.0, 1300.0, 1450.0];

/// How loud each tone is in each of the `channels` of a file, against the
/// film it was made from.
fn loudness(file: &Path, channels: usize) -> Vec<[f64; 8]> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", "2", "-t", "1", "-i"])
        .arg(file)
        .args(["-f", "f32le", "-"])
        .output();
    let bytes = output.unwrap().stdout;
    let (samples, _) = bytes.as_chunks::<4>();
    let samples = samples
        .iter()
        .map(|one| f64::from(f32::from_le_bytes(*one)));
    let samples = samples.collect::<Vec<_>>();
    let of = |channel: usize, tone: f64| {
        let own = samples.iter().skip(channel).step_by(channels);
        let turned = own.enumerate().map(|(n, value)| {
            let angle = std::f64::consts::TAU * tone * n as f64 / 48_000.0;
            (value * angle.cos(), value * angle.sin())
        });
        let (x, y) = turned.fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        x.hypot(y) * 2.0 / 48_000.0 / 0.1
    };
    let channels = 0..channels;
    channels
        .map(|one| TONES.map(|tone| of(one, tone)))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_channel_is_heard_where_it_belongs() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    let tones = TONES.map(|tone| format!("0.1*sin(2*PI*{tone}*t)"));
    let tones = format!("aeval={}:c=7.1", tones.join("|"));
    let brief = Film {
        seconds: [6; 2],
        ..Film::default()
    };
    brief.make(&path, &[H264, &["-af", &tones, "-c:a", "flac"]].concat());
    // Front left and right, centre, bass, back left and right, side left and
    // right.
    let stereo = [
        [0.31, 0.0, 0.31, 0.0, 0.19, 0.0, 0.19, 0.0],
        [0.0, 0.31, 0.31, 0.0, 0.0, 0.19, 0.0, 0.19],
    ];
    let surround = [
        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0, 0.71, 0.0, 0.71, 0.0],
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.71, 0.0, 0.71],
    ];
    for (codec, expected) in [
        (AudioCodec::Aac, &stereo[..]),
        (AudioCodec::Aac, &surround),
        (AudioCodec::Eac3, &surround),
    ] {
        let target = AudioTarget {
            codec,
            channels: expected.len() as u16,
            bit_rate: 512_000,
        };
        let (_, session) = session(&path, VideoForm::Copy, Some(target)).await;
        let sound = all(&session, "a0").await;
        let sound = write(directory.path(), "sound.mp4", &sound);
        let heard = loudness(&sound, expected.len());
        for (heard, expected) in heard.iter().zip(expected) {
            let mut both = heard.iter().zip(expected);
            assert!(
                both.all(|(one, other)| (one - other).abs() < 0.03),
                "{codec:?}: {heard:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sound_keeps_time_when_its_channels_change() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let place = |name: &str| directory.path().join(name);
    let part = |layout: &str| {
        let film = Film {
            seconds: [1, 6],
            ..Film::default()
        };
        let layout = format!("aformat=channel_layouts={layout}");
        film.make(&place("part.ac3"), &["-vn", "-af", &layout, "-c:a", "ac3"]);
        std::fs::read(place("part.ac3")).unwrap()
    };
    // As when a film in surround follows an advertisement.
    let sound = [part("stereo"), part("5.1(side)"), part("stereo")].concat();
    std::fs::write(place("sound.ac3"), sound).unwrap();
    let film = Film {
        seconds: [18; 2],
        ..Film::default()
    };
    let sound = place("sound.ac3");
    let sound = ["-i", sound.to_str().unwrap(), "-map", "0:v", "-map", "2:a"];
    let path = place("film.mkv");
    film.make(&path, &[&sound, H264, &["-c:a", "copy"]].concat());

    let (_, session) = session(&path, VideoForm::Copy, Some(STEREO)).await;
    let sound = all(&session, "a0").await;
    let times = packets(&write(directory.path(), "sound.mp4", &sound));
    // AC-3 has blocks of 1536 samples, and each part ends with a whole one.
    let blocks = 3 * (6 * 48_000_usize).div_ceil(1536) * 1536 / 1024;
    assert!(times.len().abs_diff(blocks) <= 1, "{}", times.len());
    for pair in times.windows(2) {
        let gap = pair[1].0 - pair[0].0;
        assert!((gap - 1024.0 / 48_000.0).abs() < 0.001, "{pair:?}");
    }
}

/// A film longer than one run can cover, and than 32-bit times can express.
#[tokio::test(flavor = "multi_thread")]
async fn a_very_long_film_goes_on_from_one_run_to_the_next() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("long.mkv");
    let film = Film {
        size: "64x64",
        rate: "1",
        hertz: 8000,
        seconds: [25_000, 1],
    };
    film.make(
        &path,
        &["-c:v", "libx264", "-preset", "ultrafast", "-g", "8"],
    );
    let form = small(VideoCodec::H264);
    let (_, session) = session(&path, form, Some(STEREO)).await;
    let pieces = session.grid().len();
    assert!(pieces > 6_200, "{pieces}");
    let first = 2_190;
    let mut next = session.grid().start_ms(first) / 1000;
    for n in first..pieces {
        let made = samples(&piece(&session, "v0", n).await).await;
        assert!(made[0].key, "{n}");
        let mut times = made.iter().map(Sample::shown).collect::<Vec<_>>();
        times.sort_unstable();
        for time in times {
            assert!(time.abs_diff((next + 10) * 90_000) < 900, "{n}: {time}");
            next += 1;
        }
    }
    assert_eq!(next, 25_000);
}

/// The header of a damaged file gives a third of its length.
#[tokio::test(flavor = "multi_thread")]
async fn a_piece_does_not_take_in_the_rest_of_a_film() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, H264, AAC);
    let now = now().await;
    let mut found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
    found.facts.duration = Some(10.0);
    let session =
        open(&path, &found, &now, small(VideoCodec::H264), Some(STEREO));
    let last = session.grid().len() - 1;
    assert!(last < 3);
    let end = samples(&piece(&session, "v0", last).await).await;
    let end = end.last().unwrap().shown() / 90_000 - 10;
    assert!((19..22).contains(&end), "{end}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jump_leaves_nothing_behind() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, H264, AAC);
    let (_, session) = session(&path, VideoForm::Copy, None).await;
    let last = session.grid().len() - 1;
    let piece_at = async |n: usize| {
        let name = format!("v0-{n}.m4s");
        match session.asset(&name, &|_| String::new()).await.unwrap() {
            Asset::Piece(piece) => piece,
            other => panic!("{other:?}"),
        }
    };
    // The head is asked for near the end while the player jumps back.
    session.prepare(29_000);
    let (head, start) = tokio::join!(head(&session, "v0"), piece_at(0));
    assert!(!head.is_empty());
    assert!(Arc::clone(&start).whole().await.is_ok());
    assert!(piece_at(last).await.whole().await.is_ok());
    assert!(!Arc::ptr_eq(&start, &piece_at(0).await));
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_travel_in_the_same_pieces_as_the_picture() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    let words = directory.path().join("film.en.srt");
    let text = "1\n00:00:01,000 --> 00:00:02,000\nShort\n\n\
        2\n00:00:03,000 --> 00:00:09,000\nLong\n\n";
    std::fs::write(&words, text).unwrap();
    let inside = ["-i", words.to_str().unwrap(), "-map", "0", "-map", "1"];
    let inside = [&inside[..], &["-map", "2", "-c:s", "ass"]].concat();
    film(&path, &[&inside, H264].concat(), AC3);
    let found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
    let source = Source {
        files: find(&path),
        ..source(&path, &found)
    };
    let stream = Stream {
        video: vec![VideoForm::Copy],
        first: 0,
        audio: Vec::new(),
        subtitles: vec![
            SubtitleChoice::Track(2),
            SubtitleChoice::File("film.en.srt".into()),
        ],
        subtitle: Some(1),
        one_variant: false,
    };
    let session = Session::new(source, stream, &now().await).unwrap();
    let main = session.main_playlist(&|name| format!("?{name}"));
    for (name, on, language) in
        [("Track 1", "NO", ""), ("en", "YES", ",LANGUAGE=\"en\"")]
    {
        let entry = format!(
            "NAME=\"{name}\",DEFAULT={on},AUTOSELECT={on},FORCED=NO{language},URI="
        );
        assert!(main.contains(&entry), "{main}");
    }
    assert!(main.contains(",SUBTITLES=\"text\"\n?v0.m3u8"), "{main}");

    let read = async |name: String| match session
        .asset(&name, &|name| format!("?{name}"))
        .await
    {
        Ok(Asset::Playlist(text)) => text,
        Ok(Asset::Text(text)) => String::from_utf8(text.into()).unwrap(),
        other => panic!("{name}: {other:?}"),
    };
    let edge = session.grid().start_ms(1);
    assert!((3000..9000).contains(&edge));
    let edge = format!("00:00:0{}.{:03}", edge / 1000, edge % 1000);
    let head = "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n";
    for track in ["s0", "s1"] {
        let pieces = read(format!("{track}.m3u8")).await;
        assert!(!pieces.contains("EXT-X-MAP"), "{pieces}");
        assert!(pieces.contains(&format!(",\n?{track}-1.vtt\n")), "{pieces}");
        assert_eq!(
            read(format!("{track}-0.vtt")).await,
            format!(
                "{head}\n00:00:01.000 --> 00:00:02.000\nShort\n\n\
                 00:00:03.000 --> {edge}\nLong\n"
            )
        );
        assert_eq!(
            read(format!("{track}-1.vtt")).await,
            format!("{head}\n{edge} --> 00:00:09.000\nLong\n")
        );
    }
    for name in ["s0-999.vtt", "s0-0.m4s", "s2.m3u8", "s0.mp4", "s0"] {
        let missing = session.asset(name, &|_| String::new()).await;
        assert!(matches!(missing, Err(TrackError::NoSuchPiece)), "{name}");
    }
}

/// How bright a part of each picture is, from black to the brightest a
/// signal can say.
fn levels(file: &Path, part: &str, deep: bool) -> Vec<f64> {
    let filter = format!("crop={part},extractplanes=y,scale=1:1:flags=area");
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-an", "-vf", &filter, "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    let bytes = output.stdout;
    if !deep {
        let share = |one: &u8| (f64::from(*one) - 16.0) / 219.0;
        return bytes.iter().map(share).collect();
    }
    let share =
        |one: &[u8; 2]| (f64::from(u16::from_le_bytes(*one)) - 64.0) / 876.0;
    bytes.as_chunks().0.iter().map(share).collect()
}

/// Where the box of the made subtitles is on a picture of 640 × 360.
const BOX: &str = "200:24:220:318";

async fn drawing(
    path: &Path,
    choice: SubtitleChoice,
    codec: VideoCodec,
    transfer: Transfer,
) -> Session {
    let found = inspect(&tools(), path, Effort::Thorough).await.unwrap();
    let source = Source {
        files: find(path),
        ..source(path, &found)
    };
    let stream = Stream {
        video: vec![VideoForm::Encode(VideoTarget {
            codec,
            width: 640,
            height: 360,
            transfer,
            bit_depth: if codec == VideoCodec::Hevc { 10 } else { 8 },
            frame_rate: None,
            bit_rate: 3_000_000,
            steady: false,
            burn: Some(choice),
        })],
        first: 0,
        audio: Vec::new(),
        subtitles: Vec::new(),
        subtitle: None,
        one_variant: false,
    };
    Session::new(source, stream, &now().await).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn picture_subtitles_are_drawn_where_and_when_they_belong() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let place = |name: &str| directory.path().join(name);
    let lines = [(2000, 4000), (7000, 14_000), (16_000, 17_000)];
    let disc = made::blu_ray(180, &lines);
    std::fs::write(place("words.sup"), &disc).unwrap();
    std::fs::write(place("disc.sup"), &disc).unwrap();
    let (index, pictures) = made::dvd(&lines);
    std::fs::write(place("dvd.idx"), index).unwrap();
    std::fs::write(place("dvd.sub"), pictures).unwrap();
    // Wider than the screens of discs, so that the words are below it.
    let wide = Film {
        size: "640x270",
        seconds: [20; 2],
        ..Film::default()
    };
    let words = place("words.sup");
    let words = ["-i", words.to_str().unwrap(), "-map", "0", "-map", "1"];
    let words = [&words[..], &["-map", "2", "-c:s", "copy"]].concat();
    wide.make(&place("film.mkv"), &[&words, H264, AC3].concat());
    // A film whose clock starts later than its subtitles'.
    let later = ["-output_ts_offset", "5"];
    wide.make(&place("disc.mkv"), &[H264, AC3, &later].concat());
    wide.make(&place("dvd.mkv"), &[H264, AC3].concat());

    let file = |name: &str| SubtitleChoice::File(name.into());
    for (film, choice, level) in [
        ("film.mkv", SubtitleChoice::Track(2), 0.75),
        ("disc.mkv", file("disc.sup"), 0.75),
        ("dvd.mkv", file("dvd.idx"), 1.0),
    ] {
        let session = async || {
            let choice = choice.clone();
            let codec = VideoCodec::H264;
            drawing(&place(film), choice, codec, Transfer::Sdr).await
        };
        let first = session().await;
        let whole = write(directory.path(), "a.mp4", &all(&first, "v0").await);
        let bars = levels(&whole, "200:24:220:8", false);
        // The last picture stays until the sound is over as well.
        assert!((480..=481).contains(&bars.len()), "{film}");
        assert!(bars.iter().all(|one| one.abs() < 0.02), "{film}");
        let picture = levels(&whole, "200:200:220:80", false);
        assert!(picture.iter().all(|one| *one > 0.2), "{film}");
        // Common builds of FFmpeg show and clear them a little late.
        const LATE: f64 = 350.0;
        for (n, one) in levels(&whole, BOX, false).iter().enumerate() {
            let time = n as f64 * 1001.0 / 24.0;
            let during = |late_start: f64, late_end: f64| {
                lines.iter().any(|(start, end)| {
                    let start = *start as f64 + late_start;
                    (start..*end as f64 + late_end).contains(&time)
                })
            };
            if during(LATE, -50.0) {
                assert!((one - level).abs() < 0.05, "{film} {time}: {one}");
            } else if !during(-50.0, LATE) {
                assert!(one.abs() < 0.05, "{film} {time}: {one}");
            }
        }

        // A run that starts while words are on the screen has them at once.
        let again = session().await;
        let starts = |n: &usize| again.grid().start_ms(*n);
        let mut pieces = 0..again.grid().len();
        let n = pieces
            .find(|n| (8000..12_000).contains(&starts(n)))
            .unwrap();
        let part = piece(&again, "v0", n).await;
        let parts = [head(&again, "v0").await.to_vec(), part];
        let part = write(directory.path(), "b.mp4", &parts);
        let early = &levels(&part, BOX, false)[..24];
        for one in early {
            assert!((one - level).abs() < 0.05, "{film}: {early:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn drawn_words_are_as_bright_in_hdr_as_a_disc_has_them() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    let brief = Film {
        seconds: [5; 2],
        ..Film::default()
    };
    let picture = ["-c:v", "libx265", "-preset", "ultrafast", "-x265-params"];
    let settings = "log-level=error:keyint=48:transfer=smpte2084:\
                    colorprim=bt2020:colormatrix=bt2020nc";
    let settings = [settings, "-pix_fmt", "yuv420p10le"];
    brief.make(&path, &[&picture[..], &settings, AAC].concat());
    for (white, codec, transfer, level) in [
        // Made for SDR, and drawn into HDR.
        (191, VideoCodec::Hevc, Transfer::Pq, 0.6),
        // The other way round.
        (147, VideoCodec::H264, Transfer::Sdr, 0.8),
    ] {
        let words = made::blu_ray(white, &[(1000, 4000)]);
        std::fs::write(directory.path().join("film.sup"), words).unwrap();
        let choice = SubtitleChoice::File("film.sup".into());
        let session = drawing(&path, choice, codec, transfer).await;
        let whole = all(&session, "v0").await;
        let made = write(directory.path(), "made.mp4", &whole);
        let deep = codec == VideoCodec::Hevc;
        for one in &levels(&made, BOX, deep)[48..84] {
            assert!((one - level).abs() < 0.04, "{transfer:?}: {one}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_playlist_says_what_each_track_needs() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.mkv");
    film(&path, H264, AC3);
    let mut found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
    let other = AudioForm {
        track: found.facts.audio[0].index,
        encode: Some(STEREO),
    };
    let stream = Stream {
        video: vec![VideoForm::Copy],
        first: 0,
        audio: vec![
            AudioForm {
                encode: None,
                ..other.clone()
            },
            other,
        ],
        subtitles: Vec::new(),
        subtitle: None,
        one_variant: false,
    };
    let now = now().await;
    let main = |found: &Inspection| {
        let source = source(&path, found);
        let session = Session::new(source, stream.clone(), &now).unwrap();
        session.main_playlist(&|name| format!("?{name}"))
    };
    let text = main(&found);
    // Each soundtrack belongs to variants that name its codec alone.
    for (group, codec, first) in
        [("sound0", "ac-3", "YES"), ("sound1", "mp4a.40.2", "NO")]
    {
        let mut lines = text.lines();
        let entry = format!("GROUP-ID=\"{group}\"");
        let entry = lines.find(|line| line.contains(&entry)).unwrap();
        assert!(entry.contains(&format!("DEFAULT={first}")), "{text}");
        let variant = format!("AUDIO=\"{group}\"");
        let variant = lines.find(|line| line.contains(&variant)).unwrap();
        assert!(variant.contains(&format!(",{codec}\"")), "{text}");
        assert_eq!(lines.next(), Some("?v0.m3u8"), "{text}");
    }
    // Dolby Vision that nothing else can show, without any other label.
    let video = &mut found.facts.video[0];
    video.codec = "hevc".into();
    video.dolby_vision = Some(DolbyVision {
        profile: 5,
        level: 6,
        compatibility: 0,
        enhancement_layer: false,
    });
    let text = main(&found);
    assert!(text.contains("CODECS=\"dvh1.05.06,ac-3"), "{text}");
    assert!(text.contains("VIDEO-RANGE=PQ"), "{text}");
}

/// A film with a record of its Dolby Vision, and `units` added to each picture.
async fn dolby_film(
    directory: &Path,
    picture: &[&str],
    record: [u8; 5],
    units: &[&[u8]],
) -> PathBuf {
    let plain = directory.join("plain.mp4");
    let options = ["-an", "-movflags", "+empty_moov+default_base_moof"];
    let options = [&options[..], &["-frag_duration", "500000"]].concat();
    let short = Film {
        seconds: [12; 2],
        ..Film::default()
    };
    short.make(&plain, &[picture, &options].concat());
    let plain = std::fs::read(plain).unwrap();
    let mut reader = Reader::new(&plain[..]);
    let mut parts = Vec::new();
    while let Some(part) = reader.next().await.unwrap() {
        match part {
            Part::Head(head) => parts.push(recorded(&head.bytes, record)),
            Part::Samples(mut samples) => {
                let added = joined(units);
                for one in &mut samples {
                    one.data = [&one.data[..], &added].concat().into();
                }
                let (number, from) = (parts.len() as u32, samples[0].decode);
                let whole = chunk(number, from, &samples, Kind::Picture);
                parts.push(whole.to_vec());
            }
        }
    }
    let layered = write(directory, "layered.mp4", &parts);
    let film = directory.join("film.mkv");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(layered)
        .args(["-f", "lavfi", "-i", "sine=d=12", "-c:v", "copy"])
        .args(["-c:a", "ac3", "-strict", "unofficial"])
        .arg(&film)
        .status();
    assert!(made.unwrap().success());
    film
}

/// `head` with a configuration record of Dolby Vision for its only track.
fn recorded(head: &[u8], record: [u8; 5]) -> Vec<u8> {
    const LENGTH: u32 = 32;
    let mut out = head.to_vec();
    let size = |out: &[u8], at: usize| {
        u32::from_be_bytes(out[at..at + 4].try_into().unwrap())
    };
    let grow = |out: &mut [u8], at: usize| {
        let grown = size(out, at) + LENGTH;
        out[at..at + 4].copy_from_slice(&grown.to_be_bytes());
    };
    let mut at = 0;
    for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"] {
        while &out[at + 4..at + 8] != name {
            at += size(&out, at) as usize;
        }
        grow(&mut out, at);
        at += 8;
    }
    // After the version and the number of entries.
    at += 8;
    let end = at + size(&out, at) as usize;
    grow(&mut out, at);
    let mut new = LENGTH.to_be_bytes().to_vec();
    new.extend(if record[2] >> 1 > 7 { b"dvvC" } else { b"dvcC" });
    new.extend(record);
    new.resize(LENGTH as usize, 0);
    out.splice(end..end, new);
    out
}

/// What FFprobe says about the Dolby Vision of a stream: profile, level,
/// second layer, what is underneath.
fn dolby_of(file: &Path) -> Vec<String> {
    let entries = "stream_side_data=dv_profile,dv_level,el_present_flag,\
                   dv_bl_signal_compatibility_id";
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args([entries, "-of", "default=nw=1"])
        .arg(file)
        .output()
        .unwrap();
    let lines = String::from_utf8(output.stdout).unwrap();
    let mut lines = lines.lines().map(str::to_owned).collect::<Vec<_>>();
    lines.sort();
    lines
}

const PQ: &[&str] = &[
    "-color_primaries",
    "bt2020",
    "-color_trc",
    "smpte2084",
    "-colorspace",
    "bt2020nc",
];

#[tokio::test(flavor = "multi_thread")]
async fn a_disc_keeps_its_dolby_vision_in_one_layer() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    // Profile 7, level 6, all three present, over HDR10 of a disc.
    let record = [1, 0, 7 << 1, 6 << 3 | 0b111, 6 << 4];
    let second_layer = [63 << 1, 1, 9, 9, 9];
    let guidance = guidance(DISCS[0]);
    let units = [&second_layer[..], &guidance];
    let picture = [HEVC, PQ].concat();
    let path = dolby_film(directory.path(), &picture, record, &units).await;
    let (found, session) = session(&path, VideoForm::Copy, None).await;
    let dolby = found.facts.video[0].dolby_vision.as_ref().unwrap();
    assert_eq!((dolby.profile, dolby.enhancement_layer), (7, true));

    let text = session.main_playlist(&|name| name.to_owned());
    assert!(text.contains("CODECS=\"hvc1."), "{text}");
    let supplemental = "SUPPLEMENTAL-CODECS=\"dvh1.08.06/db1p\"";
    assert!(text.contains(supplemental), "{text}");

    let parts = all(&session, "v0").await;
    let mut count = 0;
    for part in &parts[1..] {
        for sample in samples(part).await {
            assert_eq!(guided(&sample.data).unwrap().dovi_profile, 8);
            count += 1;
        }
    }
    let stream = write(directory.path(), "stream.mp4", &parts);
    let pictures = decoded(&stream, &["-map", "0:v"]);
    assert_eq!(pictures.len(), count);
    assert_eq!(pictures, decoded(&path, &["-map", "0:v"]));
    let expected = [
        "dv_bl_signal_compatibility_id=1",
        "dv_level=6",
        "dv_profile=8",
        "el_present_flag=0",
    ];
    assert_eq!(dolby_of(&stream), expected);

    // The same wherever a run starts.
    let (_, again) = session_again(&path).await;
    let last = parts.len() - 2;
    assert!(last > 0);
    // FFmpeg guesses the first decoding times of a run, and nothing else.
    let shown = |samples: Vec<Sample>| {
        let samples = samples.into_iter();
        let samples = samples.map(|one| (one.shown(), one.key, one.data));
        samples.collect::<Vec<_>>()
    };
    let own = shown(samples(&piece(&again, "v0", last).await).await);
    assert!(own == shown(samples(&parts[last + 1]).await));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_label_alone_makes_no_dolby_vision() {
    let _turn = crate::TRANSCODING.read().await;
    let directory = tempfile::tempdir().unwrap();
    let record = [1, 0, 7 << 1, 6 << 3 | 0b111, 6 << 4];
    let picture = [HEVC, PQ].concat();
    let path = dolby_film(directory.path(), &picture, record, &[]).await;
    let (found, session) = session(&path, VideoForm::Copy, None).await;
    let video = &found.facts.video[0];
    assert_eq!((&video.dolby_vision, video.transfer), (&None, Transfer::Pq));
    let text = session.main_playlist(&|name| name.to_owned());
    assert!(!text.contains("SUPPLEMENTAL-CODECS"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn av1_is_named_for_what_can_show_it() {
    const AV1: &[&str] = &[
        "-c:v",
        "libsvtav1",
        "-preset",
        "12",
        "-g",
        "48",
        "-pix_fmt",
        "yuv420p10le",
    ];
    let _turn = crate::TRANSCODING.read().await;
    // Nothing usable underneath, HDR10, HLG.
    for (compatibility, name) in [
        (0, "CODECS=\"dav1.10.06,"),
        (1, "SUPPLEMENTAL-CODECS=\"dav1.10.06/db1p\""),
        (4, "SUPPLEMENTAL-CODECS=\"dav1.10.06/db4h\""),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let record = [1, 0, 10 << 1, 6 << 3 | 0b101, compatibility << 4];
        let path = dolby_film(directory.path(), AV1, record, &[]).await;
        let (_, session) = session(&path, VideoForm::Copy, None).await;
        let text = session.main_playlist(&|name| name.to_owned());
        assert!(text.contains(name), "{text}");
        let parts = all(&session, "v0").await;
        let entry: &[u8] = if compatibility == 0 { b"dav1" } else { b"av01" };
        let has = |name: &[u8]| parts[0].windows(4).any(|at| at == name);
        // `av01` is also a brand of the whole file.
        assert!(has(entry) && has(b"av1C") && has(b"dvvC"));
        assert_eq!(has(b"dav1"), compatibility == 0);
        let stream = write(directory.path(), "stream.mp4", &parts);
        assert_eq!(
            dolby_of(&stream)[..3],
            [
                format!("dv_bl_signal_compatibility_id={compatibility}"),
                "dv_level=6".into(),
                "dv_profile=10".into(),
            ]
        );
    }
}
