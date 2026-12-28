use super::*;
use crate::{
    inspect::{Effort, inspect},
    tools::Tools,
};
use std::path::Path;

fn routes() -> Routes {
    Routes::new(Tools::new("ffmpeg", "ffprobe"))
}

#[test]
fn cumulative_rounding_and_limits() {
    let clip = Clip::new("test".into(), Stamp::default(), 50, 188);
    let inputs = vec![clip.clone(); MAX_CLIPS];
    let output = windows(&inputs).unwrap();
    let frames: u64 = output.iter().map(|w| w.frames).sum();
    assert_eq!(frames, 50);
    assert_eq!(windows(&[]).unwrap_err(), Error::Invalid);
    assert_eq!(
        windows(&vec![clip; MAX_CLIPS + 1]).unwrap_err(),
        Error::Invalid
    );
    let clip = |s, e| Clip::new("test".into(), Stamp::default(), s, e);
    for bad in [clip(1, 1), clip(2, 1), clip(0, u64::MAX), clip(0, 90_001)] {
        assert_eq!(windows(&[bad]).unwrap_err(), Error::Invalid);
    }
    assert!(windows(&[clip(0, 90_000)]).is_ok());
    assert!(windows(&[clip(0, 50_000), clip(0, 50_000)]).is_err());
}

#[tokio::test]
async fn admission_precedes_io_and_releases_on_failure() {
    let routes = routes();
    let clips = [Clip::new("unavailable".into(), Stamp::default(), 0, 100)];
    let busy = routes.begin_story().unwrap();
    assert_eq!(routes.conversions(), 1);
    assert_eq!(compile(&routes, &clips).await, Err(Error::Busy));
    drop(busy);
    let mut limits = routes.limits();
    limits.convert = false;
    routes.limit(limits);
    assert_eq!(compile(&routes, &clips).await, Err(Error::Unsupported));
    assert_eq!(routes.conversions(), 0);
}

async fn ffmpeg(args: &[&str], file: &Path) {
    let mut command = routes().tools().ffmpeg();
    command
        .args(["-v", "error", "-xerror", "-nostdin", "-n"])
        .args(args)
        .args(["-threads:v", "2"])
        .arg(file);
    Tools::output(command, 4096, Duration::from_secs(30))
        .await
        .unwrap();
}

#[tokio::test]
async fn short_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=24:d=5",
            "-f",
            "lavfi",
            "-i",
            "sine=d=5",
            "-c:v",
            "libx264",
            "-c:a",
            "pcm_s16le",
        ],
        &path,
    )
    .await;
    let stamp = Stamp::of(&path).await.unwrap();
    let sources = [
        Clip::new(path.clone(), stamp, 1100, 1500),
        Clip::new(path, stamp, 3234, 4301),
    ];
    let routes = routes();
    let output = compile(&routes, &sources).await.unwrap();
    assert_eq!(routes.conversions(), 0);
    assert!(
        crate::mp4::edit_config(&output[..], 44, FPS)
            .unwrap()
            .is_some()
    );
}

/// The only permitted second is blue or green, with a quiet tone. Anything
/// from before or after it is red with a much louder sound. There is no
/// keyframe where we cut. The two files have different clocks and dimensions.
async fn marked(path: &Path, second: bool) {
    let (color, hz, size, fps, offset) = if second {
        ("blue", 880, "180x108", 30, "7.750")
    } else {
        ("lime", 440, "144x96", 25, "0")
    };
    let video = format!(
        "color=red:size={size}:rate={fps}:d=5,\
         drawbox=color={color}:t=fill:enable='gte(t,3)*lt(t,4)'"
    );
    let audio = format!(
        "aevalsrc='if(gte(t,3)*lt(t,4),0.12*sin(2*PI*{hz}*t),\
         0.92*sin(2*PI*3200*t))':s=48000:d=5,asetnsamples=n=1024:p=0"
    );
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &video,
            "-f",
            "lavfi",
            "-i",
            &audio,
            "-metadata",
            "title=REDACTED_SOURCE_TITLE",
            "-c:v",
            "libx264",
            "-g",
            "120",
            "-sc_threshold",
            "0",
            "-bf",
            "3",
            "-x264-params",
            "open-gop=1",
            "-c:a",
            "pcm_s16le",
            "-output_ts_offset",
            offset,
        ],
        path,
    )
    .await;
}

async fn decode(path: &Path, options: &[&str]) -> Vec<u8> {
    let mut command = routes().tools().ffmpeg();
    command
        .args(["-v", "error", "-xerror", "-threads", "2", "-i"])
        .arg(path)
        .args(options)
        .arg("pipe:1");
    Tools::output(command, 1 << 20, Duration::from_secs(30))
        .await
        .unwrap()
}

fn cue(start_ms: u64, end_ms: u64, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    }
}

async fn pcm(path: &Path) -> Vec<f32> {
    decode(path, &["-map", "0:a", "-ac", "1", "-f", "f32le"])
        .await
        .chunks_exact(4)
        .map(|s| f32::from_le_bytes(s.try_into().unwrap()))
        .collect()
}

fn assert_tones(audio: &[f32], expected: &[f64]) {
    for (second, &wanted) in expected.iter().enumerate() {
        let from = second * 48000;
        let signal = &audio[from + 1200..from + 46800];
        let crossings = signal
            .windows(2)
            .filter(|s| s[0] < 0.0 && s[1] >= 0.0)
            .count();
        let hz = crossings as f64 * 48000. / signal.len() as f64;
        assert!(
            (hz - wanted).abs() < 3.0,
            "second {second}: {hz} Hz, expected {wanted}"
        );
    }
}

#[tokio::test]
async fn decoded_boundaries_exclude_unseen_frames_audio_and_words() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("a film ' part.mkv");
    let second = dir.path().join("second.mkv");
    marked(&first, false).await;
    marked(&second, true).await;
    let routes = routes();
    let a = inspect(routes.tools(), &first, Effort::Quick)
        .await
        .unwrap();
    let b = inspect(routes.tools(), &second, Effort::Quick)
        .await
        .unwrap();
    assert!(b.facts.start > 7.);
    let one = Clip::new(first, a.stamp, 3000, 4000)
        .with_facts(a.facts)
        .with_captions(vec![
            cue(2900, 3100, "not shown before"),
            cue(3100, 3300, "Green"),
            cue(3800, 4001, "not shown after"),
        ]);
    let two = Clip::new(second, b.stamp, 3000, 4000)
        .with_facts(b.facts)
        .with_audio(1)
        .with_captions(vec![cue(3200, 3600, "Blue")]);
    let output = compile(&routes, &[one, two]).await.unwrap();
    let path = dir.path().join("output.mp4");
    std::fs::write(&path, &output).unwrap();
    let metadata = crate::mp4::tracks(&output[..]).unwrap();
    assert_eq!(metadata.len(), 3);
    assert_eq!(&metadata[0].sample_entry, b"avc1");
    assert_eq!(&metadata[1].sample_entry, b"mp4a");
    assert_eq!(&metadata[2].sample_entry, b"tx3g");
    assert!(
        !String::from_utf8_lossy(&output).contains("REDACTED_SOURCE_TITLE")
    );

    let video = decode(
        &path,
        &[
            "-map",
            "0:v",
            "-vf",
            "crop=2:2,format=rgb24",
            "-f",
            "rawvideo",
        ],
    )
    .await;
    assert_eq!(video.len(), 60 * 12);
    for (n, frame) in video.chunks_exact(12).enumerate() {
        assert!(frame[0] < 50, "red leaked at {n}: {frame:?}");
        let channel = if n < 30 { 1 } else { 2 };
        assert!(frame[channel] > 170, "wrong frame {n}: {frame:?}");
    }
    let audio = pcm(&path).await;
    assert!(audio.len().abs_diff(96000) < 1024, "{}", audio.len());
    let peak = audio.iter().map(|s| s.abs()).fold(0f32, f32::max);
    assert!(peak < 0.3, "out-of-bounds sound leaked: {peak}");
    assert_tones(&audio, &[440., 880.]);
    let text = decode(&path, &["-map", "0:s", "-f", "srt"]).await;
    let text = String::from_utf8(text).unwrap();
    assert!(
        text.contains("00:00:00,100") && text.contains("Green"),
        "{text}"
    );
    assert!(
        text.contains("00:00:01,200") && text.contains("Blue"),
        "{text}"
    );
    assert!(!text.contains("not shown"));
}

#[tokio::test]
async fn revision_and_stream_are_not_guessed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("silent.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=600x900:rate=24:d=1",
            "-c:v",
            "libx264",
        ],
        &path,
    )
    .await;
    let stamp = Stamp::of(&path).await.unwrap();
    let routes = routes();
    let mut limits = routes.limits();
    limits.largest = ferrex_model::playback::plan::Quality::P480;
    routes.limit(limits);
    let clip = Clip::new(path.clone(), stamp, 0, 500);
    let bytes = compile(&routes, std::slice::from_ref(&clip)).await.unwrap();
    let out = dir.path().join("upright.mp4");
    std::fs::write(&out, bytes).unwrap();
    let found = inspect(routes.tools(), &out, Effort::Quick).await.unwrap();
    let video = found.facts.main_video().unwrap();
    assert_eq!(video.display_size(), (480, 720));
    assert_eq!(video.frames_per_second(), Some(30.0));
    assert_eq!(video.transfer, ferrex_model::playback::facts::Transfer::Sdr);
    assert_eq!(found.facts.main_audio().unwrap().sample_rate, 48_000);
    assert_eq!(
        compile(&routes, &[clip.clone().with_audio(1)]).await,
        Err(Error::Unsupported)
    );
    let over = Clip::new(path.clone(), stamp, 0, 2000);
    assert_eq!(compile(&routes, &[over]).await, Err(Error::Invalid));
    std::fs::write(path, b"changed").unwrap();
    assert_eq!(compile(&routes, &[clip]).await, Err(Error::Changed));
    assert_eq!(routes.conversions(), 0);
}

#[test]
fn cue_boundaries_and_private_text() {
    let clip = Clip::new("private-location".into(), Stamp::default(), 100, 900)
        .with_captions(vec![
            cue(
                200,
                400,
                "A private caption\n\n8\n00:00:00,500 --> 00:00:09,000\nwanted",
            ),
            cue(99, 300, "secret start"),
            cue(500, 901, "secret end"),
            cue(400, 400, "secret empty"),
            cue(100, 125, "first"),
            cue(800, 900, "last"),
        ]);
    assert!(!format!("{clip:?}").contains("private"));
    assert!(!format!("{:?}", clip.cues).contains("private"));
    let clips = [clip];
    let track = captions::collect(&clips, &windows(&clips).unwrap()).unwrap();
    assert_eq!(track.matches(" --> ").count(), 3);
    assert!(!track.contains("secret"));
    assert!(track.contains("00:00:00,000 --> 00:00:00,025\nfirst"));
    assert!(track.contains("00:00:00,700 --> 00:00:00,800\nlast"));

    let clips = [Clip::new("test".into(), Stamp::default(), 0, 405)
        .with_captions(vec![cue(100, 405, "complete")])];
    let track = captions::collect(&clips, &windows(&clips).unwrap()).unwrap();
    assert!(track.contains("00:00:00,100 --> 00:00:00,400\ncomplete"));
}

#[tokio::test]
async fn oversize_caption_is_rejected_before_reading_any_input() {
    let clip = Clip::new("private-location".into(), Stamp::default(), 0, 500)
        .with_captions(vec![cue(0, 499, &"a".repeat(5000))]);
    assert_eq!(compile(&routes(), &[clip]).await, Err(Error::TooLarge));
}

#[tokio::test]
async fn repeated_short_cuts_hold_the_same_clock_with_and_without_sound() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let mut clips = Vec::new();
    for audio in [true, false] {
        let path =
            dir.path()
                .join(if audio { "sound.mp4" } else { "silent.mp4" });
        let mut inputs = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=24000/1001:d=2",
        ];
        if audio {
            inputs.extend([
                "-f",
                "lavfi",
                "-i",
                "sine=sample_rate=44100:d=2",
                "-c:a",
                "aac",
            ]);
        }
        inputs.extend(["-c:v", "libx264", "-g", "60"]);
        ffmpeg(&inputs, &path).await;
        let found =
            inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
        clips.push(
            Clip::new(path, found.stamp, 520, 758).with_facts(found.facts),
        );
    }
    let inputs = clips
        .into_iter()
        .cycle()
        .take(MAX_CLIPS)
        .collect::<Vec<_>>();
    let output = compile(&routes, &inputs).await.unwrap();
    let path = dir.path().join("edit.mp4");
    std::fs::write(&path, &output).unwrap();
    let video = decode(
        &path,
        &[
            "-map",
            "0:v",
            "-vf",
            "crop=2:2,format=rgb24",
            "-f",
            "rawvideo",
        ],
    )
    .await;
    // 12 * 238 ms rounds to 86 frames. Independent rounding would lose two.
    assert_eq!(video.len(), 86 * 12);
    let audio = pcm(&path).await;
    for (n, window) in windows(&inputs).unwrap().iter().enumerate() {
        let start = window.first as usize * 1600;
        let end = start + window.samples() as usize;
        let peak = audio[start + 1500..end - 1500]
            .iter()
            .map(|s| s.abs())
            .fold(0f32, f32::max);
        if n % 2 == 0 {
            assert!(peak > 0.05, "missing sound at cut {n}: {peak}");
        } else {
            assert!(peak < 0.01, "unexpected sound at cut {n}: {peak}");
        }
    }
}

#[tokio::test]
async fn a_late_audio_track_cannot_resurrect_an_earlier_picture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("short-video.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:size=160x90:rate=30:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=d=3",
            "-c:v",
            "libx264",
            "-c:a",
            "pcm_s16le",
        ],
        &path,
    )
    .await;
    let stamp = Stamp::of(&path).await.unwrap();
    let routes = routes();
    let empty = Clip::new(path, stamp, 2100, 2800);
    assert!(compile(&routes, &[empty]).await.is_err());
    assert_eq!(routes.conversions(), 0);
}

#[tokio::test]
async fn chosen_language_matches_aliases_and_falls_back_to_the_main_soundtrack()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("languages.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=25:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1320:sample_rate=48000:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000:d=2",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-map",
            "3:a",
            "-metadata:s:a:0",
            "language=fra",
            "-metadata:s:a:0",
            "title=Director commentary",
            "-metadata:s:a:1",
            "language=eng",
            "-disposition:a:1",
            "default",
            "-metadata:s:a:2",
            "language=fre",
            "-c:v",
            "libx264",
            "-c:a",
            "pcm_s16le",
        ],
        &path,
    )
    .await;
    let routes = routes();
    let found = inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
    assert_eq!(found.facts.main_audio().unwrap().index, 2);
    let clip = Clip::new(path, found.stamp, 250, 1250).with_facts(found.facts);
    let cuts = [
        // ISO alias, without taking the commentary in the same language.
        clip.clone().with_audio_language("FR_ca"),
        // This file has no Japanese soundtrack.
        clip.clone().with_audio_language("ja-JP"),
        // An exact choice of stream is authoritative, even for commentary.
        clip.with_audio(1).with_audio_language("en"),
    ];
    let bytes = compile(&routes, &cuts).await.unwrap();
    let output = dir.path().join("selected.mp4");
    std::fs::write(&output, bytes).unwrap();
    assert_tones(&pcm(&output).await, &[880., 440., 1320.]);
}

#[tokio::test]
async fn embedded_dialogue_never_clips_across_a_gap_or_reads_a_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let french = dir.path().join("dialogue.srt");
    let english = dir.path().join("default.srt");
    let extra = dir.path().join("film.fr.srt");
    std::fs::write(
        &french,
        "\
        1\n00:00:00,500 --> 00:00:00,900\n<i>Premier</i> & ami\n\n\
        2\n00:00:01,000 --> 00:00:01,700\ncrosses first cut\n\n\
        3\n00:00:02,000 --> 00:00:02,300\nskipped scene\n\n\
        4\n00:00:02,400 --> 00:00:03,200\ncrosses second cut\n\n\
        5\n00:00:03,500 --> 00:00:04,000\nDernier\n\n",
    )
    .unwrap();
    std::fs::write(&english, "1\n00:00:00,500 --> 00:00:01,000\nDefault\n\n")
        .unwrap();
    std::fs::write(
        &extra,
        "1\n00:00:00,500 --> 00:00:01,000\nprivate commentary\n\n",
    )
    .unwrap();
    for (codec, extension, offset) in
        [("srt", "mkv", "7.750"), ("mov_text", "mp4", "0")]
    {
        let path = dir.path().join(format!("film.{extension}"));
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=96x64:rate=10:duration=5",
                "-i",
                english.to_str().unwrap(),
                "-i",
                extra.to_str().unwrap(),
                "-i",
                french.to_str().unwrap(),
                "-map",
                "0:v",
                "-map",
                "1:s",
                "-map",
                "2:s",
                "-map",
                "3:s",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-c:s",
                codec,
                "-metadata:s:s:0",
                "language=eng",
                "-metadata:s:s:1",
                "language=fra",
                "-metadata:s:s:2",
                "language=fre",
                "-disposition:s:0",
                "default",
                "-disposition:s:1",
                "forced",
                "-disposition:s:2",
                "0",
                "-output_ts_offset",
                offset,
            ],
            &path,
        )
        .await;
        let inspection = inspect(routes().tools(), &path, Effort::Quick)
            .await
            .unwrap();
        let source = Source::new(path.clone(), inspection.stamp);
        let mut facts = inspection.facts;
        // MP4 muxers can discard the forced flag. Exercise selection with
        // exactly the same three roles on both kinds of input.
        facts.subtitles[1].label.forced = true;
        let spans = [3000..4000, 500..1500, 500..900];
        let read = |wanted: &str, allowed: &[String]| {
            dialogue(&source, &facts, &spans, Some(wanted), allowed)
                .unwrap()
                .into_iter()
                .map(|cue| (cue.start_ms, cue.end_ms, cue.text))
                .collect::<Vec<_>>()
        };
        let expected = vec![
            (500, 900, "Premier & ami".to_owned()),
            (3500, 4000, "Dernier".into()),
        ];
        assert_eq!(read("fr-CA", &[]), expected, "{codec}");
        assert_eq!(read("ja", &["fra".into()]), expected, "{codec}");
        let default = vec![(500, 1000, "Default".to_owned())];
        assert_eq!(read("ja", &[]), default, "{codec}");
        assert_eq!(read("fr", &["en".into()]), default, "{codec}");
        assert!(read("fr", &["ja".into()]).is_empty());
        assert_eq!(
            dialogue(&source, &facts, &[0..0, 1..2], None, &[]).unwrap_err(),
            Error::Invalid
        );
        assert_eq!(
            dialogue(&source, &facts, &vec![0..1; 513], None, &[]).unwrap_err(),
            Error::TooLarge
        );
        let last = [3000..4000, 4500..4900];
        let read_last = |facts: &MediaFacts, allowed: &[String]| {
            read_dialogue(
                &source,
                facts,
                &last,
                Some("en"),
                allowed,
                false,
                || false,
            )
            .unwrap()
        };
        assert!(matches!(
            read_last(&facts, &[]),
            Dialogue::Lines(cues) if cues.is_empty()
        ));
        let mut variants = facts.clone();
        variants.subtitles[2].label.language = Some("eng".into());
        // A default track without a complete cue shouldn't hide another
        // same-language track. Don't reintroduce a line crossing the cut.
        assert!(matches!(
            read_last(&variants, &[]),
            Dialogue::Lines(v) if v.len() == 1 && v[0].text == "Dernier"
        ));
        variants.subtitles[0].label.title = Some("Signs & Songs".into());
        // With no preference the default still determines the language,
        // even with an earlier full track in a different language.
        variants.subtitles[0].label.default = true;
        variants.subtitles[1].label.forced = false;
        variants.subtitles[1].label.default = false;
        let full = dialogue(&source, &variants, &spans, None, &[]).unwrap();
        assert_eq!(full.len(), 2);
        assert_eq!(full[0].text, "Premier & ami");
        assert!(matches!(
            read_last(&variants, &["ja".into()]),
            Dialogue::Restricted
        ));
        variants.subtitles[2].label.title = Some("Commentary".into());
        variants.subtitles[0].label.commentary = true;
        assert!(matches!(
            read_last(&variants, &["eng".into()]),
            Dialogue::Restricted
        ));
        for track in &mut variants.subtitles {
            track.form = ferrex_model::playback::facts::SubtitleForm::Image;
        }
        assert!(matches!(read_last(&variants, &[]), Dialogue::Unsupported));
        variants.subtitles.clear();
        assert!(matches!(read_last(&variants, &[]), Dialogue::NoTrack));

        // Cooperatively stop even an already running blocking read.
        let started = std::cell::Cell::new(false);
        assert_eq!(
            read_dialogue(&source, &facts, &spans, None, &[], false, || {
                started.replace(true)
            })
            .unwrap_err(),
            Error::Timeout
        );
        std::fs::write(&path, b"replaced").unwrap();
        assert_eq!(
            dialogue(&source, &facts, &spans, None, &[]).unwrap_err(),
            Error::Changed
        );
    }
}

#[tokio::test]
async fn delayed_surround_mkv_keeps_centre_dialogue_and_initial_silence() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("feature.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=192x108:rate=24000/1001:d=3",
            "-itsoffset",
            "0.500",
            "-f",
            "lavfi",
            "-i",
            "aevalsrc=0|0|0.25*sin(2*PI*622*t)|0|0|0:s=48000:d=2:c=5.1",
            "-c:v",
            "libx264",
            "-c:a",
            "ac3",
            "-b:a",
            "384k",
        ],
        &input,
    )
    .await;
    let routes = routes();
    let found = inspect(routes.tools(), &input, Effort::Quick)
        .await
        .unwrap();
    assert_eq!(found.facts.main_audio().unwrap().channels, 6);
    let clip = Clip::new(input, found.stamp, 0, 2000).with_facts(found.facts);
    let bytes = compile(&routes, &[clip]).await.unwrap();
    let output = dir.path().join("dialogue.mp4");
    std::fs::write(&output, bytes).unwrap();
    let audio = pcm(&output).await;
    assert!(audio[..12_000].iter().all(|s| s.abs() < 0.01));
    assert_tones(&audio[36_000..], &[622.]);
}

#[test]
fn step_points_are_inside_the_first_frame_of_each_rendered_scene() {
    let mut clips = vec![];
    let mut cumulative = 0;
    for ms in [750, 765, 750, 133, 515, 500, 121, 178, 504, 1000, 2051, 317] {
        clips.push(Clip::new("test".into(), Stamp::default(), 0, ms));
        let frames = windows(&clips).unwrap().last().unwrap().first;
        let start = scene_start_ms(cumulative).unwrap();
        assert_eq!(start * FPS / 1000, frames);
        if start > 0 {
            assert!((start - 1) * FPS < frames * 1000);
        }
        cumulative += ms;
    }
    assert_eq!(scene_start_ms(750), Some(767));
    assert_eq!(scene_start_ms(1515), Some(1500));
    assert_eq!(scene_start_ms(u64::MAX), None);
}
